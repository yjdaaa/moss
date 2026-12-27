import test from "node:test";
import assert from "node:assert/strict";
import * as monitor from "../src/shared/job/approvalJobMonitor.js";
const { applyJobPoll, markStopRequested, jobSafetyNotice, pollLaunchStatusAndVoid, startJobPolling } = monitor;

const job = () => ({ id: "wf1", kind: "workflow", status: "sending", progress: { sent: 1, total: 10, target: "" } });

test("poll failures preserve job and progress; a later successful reply recovers", () => {
  let state = job();
  for (let i = 0; i < 7; i++) state = applyJobPoll(state, "wf1", "workflow", { ok: false });
  assert.equal(state.status, "sending");
  assert.equal(state.pollFailures, 7);
  assert.deepEqual(state.progress, job().progress);
  assert.match(jobSafetyNotice(state), /状态未知/);
  state = applyJobPoll(state, "wf1", "workflow", {
    ok: true,
    data: {
      success: true,
      result: {
        status: "sending",
        send_result: {
          lines_sent: 4,
          total_lines: 10,
          warnings: ["固件未报告行程且软限位未开启，越界不会被拦截"],
        },
      },
    },
  });
  assert.equal(state.connectionLost, false);
  assert.equal(state.pollFailures, 0);
  assert.equal(state.progress.sent, 4);
  assert.match(jobSafetyNotice(state), /软限位未开启/);
});

test("successful HTTP without a real status remains unknown", () => {
  const state = applyJobPoll(job(), "wf1", "workflow", { ok: true, data: { success: true, result: {} } });
  assert.equal(state.status, "sending");
  assert.equal(state.connectionLost, true);
});

test("stop acknowledgement is not a terminal state and stale replies cannot replace a new job", () => {
  const state = markStopRequested(job(), "wf1");
  assert.equal(state.status, "sending");
  assert.match(jobSafetyNotice(state), /尚未确认/);
  assert.equal(applyJobPoll(state, "old", "workflow", { ok: false }), state);
  assert.equal(markStopRequested(state, "old"), state);
  const done = applyJobPoll(state, "wf1", "workflow", { ok: true, data: { success: true, result: { status: "completed" } } });
  assert.equal(done.status, "completed");
});

test("poller bounds timeout, does not overlap requests, and ignores replies after cleanup", async () => {
  let resolve;
  let calls = 0;
  let delivered = 0;
  let signal;
  const stop = startJobPolling(
    (s) => {
      calls++;
      signal = s;
      return new Promise((r) => {
        resolve = r;
      });
    },
    () => delivered++,
    { intervalMs: 5, timeoutMs: 200 },
  );
  await new Promise((r) => setTimeout(r, 35));
  assert.equal(calls, 1);
  stop();
  assert.equal(signal.aborted, true);
  resolve({ ok: true });
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(delivered, 0);
  assert.equal(calls, 1);
  let timeoutDelivered;
  const got = new Promise((r) => (timeoutDelivered = r));
  const cancel = startJobPolling(() => new Promise(() => {}), (r) => timeoutDelivered(r), {
    intervalMs: 100,
    timeoutMs: 15,
  });
  assert.equal((await got).ok, false);
  cancel();
});

test("A1/A2/A3 启动编号替代 3 次+8 秒计时：落盘/审批/建连绝不解锁，仅后端原子作废后解锁", async () => {
  assert.equal("NOT_STARTED_CONFIRM_COUNT" in monitor, false, "必须删掉 3 次计时规则");
  assert.equal("NOT_STARTED_MIN_ELAPSED_MS" in monitor, false, "必须删掉 8 秒计时规则");
  assert.equal(typeof monitor.createLaunchId, "function");
  assert.equal(typeof monitor.pollLaunchStatusAndVoid, "function");

  monitor.syncLaunchGeneration("a".repeat(32));
  const launchId = await monitor.createLaunchId();
  assert.match(launchId, /^lnch-a{32}-[a-z0-9_-]{8,64}$/i);

  // 1. 落盘/审批/建连期间即使连续查 10 次 preview_ready 或旧 cancelled，仍必须锁定并保留“状态未知”提示
  let wf = {
    id: "wf-a1",
    kind: "workflow",
    status: "sending",
    progress: null,
    launchId,
    awaitingLaunch: true,
    connectionLost: true,
  };
  for (const phase of ["materializing", "waiting_approval", "connecting"]) {
    for (let i = 0; i < 5; i += 1) {
      wf = applyJobPoll(wf, "wf-a1", "workflow", {
        ok: true,
        data: {
          success: true,
          result: {
            status: "preview_ready",
            launch: { launch_id: launchId, state: phase, voided: false },
          },
        },
      });
      assert.equal(wf.status, "sending", `${phase} 绝不能解锁`);
      assert.equal(wf.launchVoidConfirmed, false);
      assert.equal(wf.connectionLost, true, `${phase} 必须保持状态未知提醒`);
      assert.match(jobSafetyNotice(wf), /状态未知/);
    }
  }

  // 2. 接着刻（旧记录为 cancelled）仍在落盘/未知时绝不把旧 cancelled 当成本次结果
  let resWf = {
    id: "wf-a2",
    kind: "workflow",
    status: "sending",
    progress: null,
    launchId,
    awaitingLaunch: true,
    connectionLost: true,
  };
  resWf = applyJobPoll(resWf, "wf-a2", "workflow", {
    ok: true,
    data: {
      success: true,
      result: {
        status: "cancelled",
        launch: { launch_id: launchId, state: "materializing", voided: false },
      },
    },
  });
  assert.equal(resWf.status, "sending", "接着刻等待落盘时绝不能把旧 cancelled 当成本次结果");
  assert.equal(resWf.launchVoidConfirmed, false);

  // 3. 后端答 unknown -> pollLaunchStatusAndVoid 先请求后端作废：
  // 3a. 作废网络失败 -> 保持状态未知不解锁
  const voidCalls = [];
  const failedVoidRes = await monitor.pollLaunchStatusAndVoid({
    launchId,
    fetchStatus: async () => ({
      ok: true,
      data: {
        success: true,
        result: {
          status: "preview_ready",
          launch: { launch_id: launchId, state: "unknown", voided: false },
        },
      },
    }),
    voidLaunch: async (lid) => {
      voidCalls.push(lid);
      return { ok: false, status: 0, data: null };
    },
  });
  const afterFailVoid = applyJobPoll(wf, "wf-a1", "workflow", failedVoidRes);
  assert.deepEqual(voidCalls, [launchId]);
  assert.equal(afterFailVoid.launchVoidConfirmed, false, "作废未成功绝不能解锁");
  assert.equal(afterFailVoid.connectionLost, true);

  // 3b. 作废发现其实已在跑 -> 转为正常跟踪
  const racedStartedRes = await monitor.pollLaunchStatusAndVoid({
    launchId,
    fetchStatus: async () => ({
      ok: true,
      data: {
        success: true,
        result: {
          status: "preview_ready",
          launch: { launch_id: launchId, state: "unknown", voided: false },
        },
      },
    }),
    voidLaunch: async () => ({
      ok: true,
      data: {
        success: true,
        result: {
          launch_id: launchId,
          state: "started",
          voided: false,
          target: "127.0.0.1:23",
          send_result: { running: true, lines_sent: 3, total_lines: 50, target: "127.0.0.1:23" },
        },
      },
    }),
  });
  const afterRaced = applyJobPoll(wf, "wf-a1", "workflow", racedStartedRes);
  assert.equal(afterRaced.launchVoidConfirmed, false);
  assert.equal(afterRaced.awaitingLaunch, false);
  assert.equal(afterRaced.connectionLost, false);
  assert.equal(afterRaced.status, "sending");
  assert.equal(afterRaced.progress?.sent, 3);

  // 3c. 后端原子确认已作废 -> 才允许解锁
  const confirmedVoidRes = await monitor.pollLaunchStatusAndVoid({
    launchId,
    fetchStatus: async () => ({
      ok: true,
      data: {
        success: true,
        result: {
          status: "preview_ready",
          launch: { launch_id: launchId, state: "unknown", voided: false },
        },
      },
    }),
    voidLaunch: async () => ({
      ok: true,
      data: {
        success: true,
        result: { launch_id: launchId, state: "voided", voided: true },
      },
    }),
  });
  const afterVoided = applyJobPoll(wf, "wf-a1", "workflow", confirmedVoidRes);
  assert.equal(afterVoided.launchVoidConfirmed, true);
  assert.equal(afterVoided.launchState, "voided");
  assert.equal(afterVoided.status, "not_started");
});

test("【安全】接着刻：查询时记录还是上一次的 cancelled，作废却得知本次已启动，必须按正在刻跟踪", async () => {
  const stale = { workflow_id: "wf-1", status: "cancelled", send_result: { running: false, can_resume: true, lines_sent: 40, total_lines: 100 } };
  const poll = (launch) => pollLaunchStatusAndVoid({
    launchId: "lnch-1",
    fetchStatus: async () => ({ ok: true, status: 200, data: { success: true, result: { ...stale, launch: { state: "unknown" } } } }),
    voidLaunch: async () => ({ ok: true, status: 200, data: { success: true, result: launch } }),
  });
  const waiting = { id: "wf-1", kind: "workflow", status: "sending", awaitingLaunch: true, connectionLost: true, progress: { sent: 40, total: 100, target: "" } };

  const started = applyJobPoll(waiting, "wf-1", "workflow", await poll({ state: "started" }));
  assert.equal(started.status, "sending", "旧的 cancelled 不能当成本次已结束");
  assert.equal(started.launchVoidConfirmed, false);

  // 直接查到 started 而记录还没来得及改写，同样不能按旧终态收尾；真正结束由 finished 给出
  const direct = applyJobPoll(waiting, "wf-1", "workflow", { ok: true, data: { success: true, result: { ...stale, launch: { state: "started" } } } });
  assert.equal(direct.status, "sending");
  const finished = applyJobPoll(waiting, "wf-1", "workflow", await poll({ state: "finished", terminal_status: "completed" }));
  assert.equal(finished.status, "completed");
});

test("【安全】50% 进度后收到 unknown 不得作废也不得变成 not_started；收到 indeterminate 结清并提示到机器旁查看", async () => {
  monitor.syncLaunchGeneration("a".repeat(32));
  const launchId = await monitor.createLaunchId();
  let state = {
    id: "wf-mid",
    kind: "workflow",
    status: "sending",
    awaitingLaunch: true,
    connectionLost: true,
    launchId,
    progress: null,
  };

  // 1. 后端确认已启动并走到 50% 进度
  state = applyJobPoll(state, "wf-mid", "workflow", {
    ok: true,
    status: 200,
    data: {
      success: true,
      result: {
        workflow_id: "wf-mid",
        status: "sending",
        send_result: { running: true, lines_sent: 50, total_lines: 100, target: "127.0.0.1:23" },
        launch: {
          launch_id: launchId,
          state: "started",
          voided: false,
          send_result: { running: true, lines_sent: 50, total_lines: 100, target: "127.0.0.1:23" },
        },
      },
    },
  });
  assert.equal(state.status, "sending");
  assert.equal(state.progress?.sent, 50);
  assert.equal(state.awaitingLaunch, false);

  // 2. 50% 进度后后端登记过期返回 unknown：pollLaunchStatusAndVoid 在已启动后不得再调 voidLaunch
  const voidCalls = [];
  const midUnknownRes = await pollLaunchStatusAndVoid({
    launchId,
    allowVoid: Boolean(state.awaitingLaunch),
    fetchStatus: async () => ({
      ok: true,
      status: 200,
      data: {
        success: true,
        result: {
          workflow_id: "wf-mid",
          status: "completed",
          send_result: { running: false, lines_sent: 100, total_lines: 100, target: "127.0.0.1:23" },
          launch: { launch_id: launchId, state: "unknown", voided: false },
        },
      },
    }),
    voidLaunch: async (lid) => {
      voidCalls.push(lid);
      return { ok: true, status: 200, data: { success: true, result: { state: "voided", voided: true } } };
    },
  });
  assert.deepEqual(voidCalls, [], "已确认启动后收到 unknown 不得再带编号作废");
  const afterUnknown = applyJobPoll(state, "wf-mid", "workflow", midUnknownRes);
  assert.notEqual(afterUnknown.status, "not_started", "50% 进度后收到 unknown 绝不能变成 not_started");
  assert.equal(afterUnknown.launchVoidConfirmed, false);
  assert.equal(afterUnknown.status, "completed", "已确认启动后 unknown 必须按任务记录显示真实结果");
  assert.equal(afterUnknown.progress?.sent, 100);

  // 3. 尚未确认启动时收到 indeterminate：不得当成 not_started，必须标 launchIndeterminate 并给出现场核实提示
  const waiting = {
    id: "wf-indet",
    kind: "workflow",
    status: "sending",
    awaitingLaunch: true,
    connectionLost: true,
    launchId,
    progress: null,
  };
  const indetState = applyJobPoll(waiting, "wf-indet", "workflow", {
    ok: true,
    status: 200,
    data: {
      success: true,
      result: {
        workflow_id: "wf-indet",
        status: "preview_ready",
        launch: { launch_id: launchId, state: "indeterminate", voided: false },
      },
    },
  });
  assert.equal(indetState.launchVoidConfirmed, false);
  assert.equal(indetState.launchIndeterminate, true);
  assert.equal(indetState.launchState, "indeterminate");
  assert.equal(indetState.awaitingLaunch, false);
  assert.equal(
    monitor.launchIndeterminateMessage(indetState),
    "无法确认这次有没有开始过，请先到机器旁看看，再决定要不要重刻",
  );
});

test("历史编号查不到终态时清空后一次的进度", () => {
  const launch = { state: "finished", error_code: "launch_terminal_unavailable", error: "查不到", send_result: null };
  const data = { success: true, result: { status: "completed", send_result: { lines_sent: 88 }, launch } };
  const state = applyJobPoll(job(), "wf1", "workflow", { ok: true, data });
  assert.equal(monitor.pollDisplayData(data, state).result.send_result, null);
  assert.equal(state.progress, null);
  assert.equal(state.launchError, "查不到");
  launch.state = "indeterminate";
  const unsure = applyJobPoll(job(), "wf1", "workflow", { ok: true, data });
  assert.equal(unsure.progress, null);
  assert.equal(monitor.pollDisplayData(data, unsure).result.send_result, null);
});

test("等待审批断网到期登记冻结的指纹与刀路", async () => {
  const design = { launchId: "offline", workflowId: "x", fingerprint: "1".repeat(64), gcodeSha: "2".repeat(64) };
  let tick, stopped = false, now = 0;
  monitor.watchApprovedLaunch({ design, expiresAt: 10, nowMs: () => now,
    startPollingFn: (_, notify) => { tick = notify; return () => { stopped = true; }; } });
  now = 41000;
  tick({ ok: false });
  assert.equal(stopped, true);
  assert.equal(design.registered, true);
});


test("后端仍答等待审批时不按本机时钟判到期：等后端给终态，查不到才用本机到期时间，且有上限", () => {
  const watch = (launchId) => {
    const design = { launchId, workflowId: launchId, fingerprint: "", gcodeSha: "3".repeat(64) };
    const w = { design, now: 0, stopped: false, states: [] };
    monitor.watchApprovedLaunch({ design, expiresAt: 10, nowMs: () => w.now,
      onResolved: (res) => w.states.push(res.data.result.launch.state),
      startPollingFn: (_, notify) => { w.tick = notify; return () => { w.stopped = true; }; } });
    w.reply = (state) => w.tick({ ok: true, data: { success: true, result: { launch: { launch_id: launchId, state } } } });
    return w;
  };
  // 手机时钟偏快：本机已过期，后端还在等
  const fast = watch("fast-clock");
  fast.now = 60_000;
  fast.reply("waiting_approval");
  assert.equal(fast.stopped, false);
  fast.reply("rejected");
  assert.equal(fast.stopped, true);
  assert.deepEqual(fast.states, ["rejected"]);
  assert.equal(Boolean(fast.design.registered), false, "过期没刻过的不登记");

  const offline = watch("then-offline");
  offline.now = 60_000;
  offline.reply("waiting_approval");
  offline.tick({ ok: false });
  assert.deepEqual(offline.states, ["indeterminate"]);

  // 后端审批库一直读不出来，会一直答 waiting_approval
  const stuck = watch("stuck");
  stuck.now = 15 * 60_000;
  stuck.reply("waiting_approval");
  assert.equal(stuck.stopped, true);
  assert.deepEqual(stuck.states, ["indeterminate"]);
});

test("首次确认补取代次，重启响应使旧代次失效，绝不自动重发", async () => {
  monitor.syncLaunchGeneration("");
  const fetchGeneration = async () => ({ ok: true, data: { success: true, result: { launch_generation: "c".repeat(32) } } });
  assert.equal(await monitor.createLaunchId(async () => ({ ok: false })), "");
  assert.match(await monitor.createLaunchId(fetchGeneration), /^lnch-c{32}-/);
  monitor.isLaunchResultUnsure({ status: 409, data: { detail: { error_code: "launch_before_restart" } } });
  assert.equal(await monitor.createLaunchId(async () => ({ ok: false })), "");
});
