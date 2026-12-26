import test from "node:test";
import assert from "node:assert/strict";
import * as monitor from "../src/approvalJobMonitor.js";
const { applyJobPoll, markStopRequested, jobSafetyNotice, startJobPolling } = monitor;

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

  const launchId = monitor.createLaunchId();
  assert.match(launchId, /^lnch-\d{10,16}-[a-z0-9_-]{8,64}$/i);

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
