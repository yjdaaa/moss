import assert from "node:assert/strict";
import test from "node:test";
import { ssrLoadModule } from "./_viteSsr.mjs";
import { createHookHost, flushTick, withMockBrowser } from "./_hookHost.mjs";

// ============================================================================
// 1. jobs/useActiveJobs.js：轮询、消失只说已结束、读失败不冒充旧进度、走边框/取消/气泵确认与稳定性
// ============================================================================

test("useActiveJobs：任务消失进 lingering、读失败报过期、空闲停止轮询且收敛后不重渲染", async () => {
  const { useActiveJobs } = await ssrLoadModule("/src/jobs/useActiveJobs.js");

  await withMockBrowser({}, async ({ win }) => {
    const { JOB_WAKEUP_EVENT } = await ssrLoadModule("/src/api/client.js");
    const responses = [
      { ok: true, data: { success: true, result: { jobs: [{ job_id: "wf-1", workflow_id: "wf-1", state: "running", lines_sent: 20, total_lines: 100 }] } } },
      { ok: true, data: { success: true, result: { jobs: [{ job_id: "wf-1", workflow_id: "wf-1", state: "running", lines_sent: 20, total_lines: 100 }] } } },
      { ok: true, data: { success: true, result: { jobs: [] } } },
      { ok: false, status: 500, data: null },
    ];
    let idx = 0;
    let pollCalls = 0;
    const host = createHookHost(() =>
      useActiveJobs({
        activeJobCount: 0,
        pollMs: 60_000,
        lingerMs: 30,
        getJsonFn: async () => {
          pollCalls += 1;
          return responses[Math.min(idx++, responses.length - 1)];
        },
        postJsonFn: async () => ({ ok: true, data: { success: true, result: { artifacts: { layers: [] } } } }),
      }),
    );

    try {
      host.render({});
      await flushTick(20);
      assert.equal(host.current().jobs.length, 1);
      assert.equal(host.current().jobs[0].percent, 20);
      const rendersStable = host.renderCount();

      // 相同任务快照再次回来：绝不触发额外重渲染
      win.dispatchEvent(new Event(JOB_WAKEUP_EVENT));
      await flushTick(20);
      assert.equal(pollCalls, 2);
      assert.equal(host.renderCount(), rendersStable, "相同任务进度响应不得触发多余重渲染");

      // 任务从运行列表消失：进入 lingering（只说已结束，不冒充刻成功），到期退出 lingering
      win.dispatchEvent(new Event(JOB_WAKEUP_EVENT));
      await flushTick(15);
      assert.equal(host.current().jobs.length, 0);
      assert.equal(host.current().lingering, true);
      await flushTick(50);
      assert.equal(host.current().lingering, false);

      // 读取失败：明说进度可能已过期
      win.dispatchEvent(new Event(JOB_WAKEUP_EVENT));
      await flushTick(20);
      assert.match(host.current().error, /可能已过期/);
    } finally {
      host.unmount();
    }
  });
});

test("useActiveJobs：取消先确认、走边框暂停/停止免确认而继续先确认且防连点、气泵确认移除提醒", async () => {
  const { useActiveJobs } = await ssrLoadModule("/src/jobs/useActiveJobs.js");

  await withMockBrowser({}, async () => {
    const posts = [];
    const confirms = [];
    let confirmAnswer = false;
    let resolveConfirm = null;

    const host = createHookHost(() =>
      useActiveJobs({
        activeJobCount: 0,
        pollMs: 60_000,
        getJsonFn: async () => ({
          ok: true,
          data: {
            success: true,
            result: {
              can_acknowledge_stop: true,
              jobs: [
                { job_id: "wf-cut", workflow_id: "wf-cut", state: "running", lines_sent: 10, total_lines: 50, can_cancel: true },
                { job_id: "framing-1", state: "running", framing: true, paused: true, target: "COM3" },
              ],
              manual_air_off_alerts: [{ job_id: "wf-air", target: "COM3", hint: "请关气泵", can_acknowledge: true }],
            },
          },
        }),
        postJsonFn: async (url, body) => {
          posts.push({ url, body });
          if (body?.action === "resume") {
            return { ok: true, status: 202, data: { success: false, detail: { error_code: "approval_required" } } };
          }
          return { ok: true, status: 200, data: { success: true, result: "ok" } };
        },
        showConfirmFn: (msg, opts) => {
          confirms.push({ msg, opts });
          if (resolveConfirm === "hold") {
            return new Promise((resolve) => {
              resolveConfirm = resolve;
            });
          }
          return Promise.resolve(confirmAnswer);
        },
      }),
    );

    try {
      host.render({});
      await flushTick(20);
      const cutJob = host.current().jobs.find((j) => j.jobId === "wf-cut");
      const frameJob = host.current().jobs.find((j) => j.jobId === "framing-1");
      const airAlert = host.current().airAlerts[0];

      // 1. 取消任务：拒绝确认时零写请求（仅排除此前 ensureWorkflowLayers 的只读 status 查询），确认后走 /api/workflow cancel
      const writePostsBefore = posts.filter((p) => p.body?.action !== "status").length;
      confirmAnswer = false;
      await host.current().cancel(cutJob);
      assert.equal(
        posts.filter((p) => p.body?.action !== "status").length,
        writePostsBefore,
        "取消加工点取消确认不得发写请求",
      );
      confirmAnswer = true;
      await host.current().cancel(cutJob);
      const writePosts = posts.filter((p) => p.body?.action !== "status");
      assert.equal(writePosts.length, writePostsBefore + 1);
      assert.equal(writePosts.at(-1).url, "/api/workflow");
      assert.equal(writePosts.at(-1).body.action, "cancel");

      // 2. 走边框暂停/停止：不弹确认框直接发 /api/safe-action
      const confirmsBefore = confirms.length;
      await host.current().controlFraming(frameJob, "pause");
      await host.current().controlFraming(frameJob, "stop_framing");
      assert.equal(confirms.length, confirmsBefore, "走边框暂停与停止不得弹确认框");
      assert.equal(posts.at(-2).body.action, "pause");
      assert.equal(posts.at(-1).body.action, "stop_framing");

      // 3. 走边框继续：必须先确认，确认框未关时连点只跑一条，严格模式 202 提示等待批准
      resolveConfirm = "hold";
      const p1 = host.current().controlFraming(frameJob, "resume");
      const p2 = host.current().controlFraming(frameJob, "resume");
      assert.equal(confirms.length, confirmsBefore + 1, "走边框继续防连点重入");
      resolveConfirm(true);
      await Promise.all([p1, p2]);
      await flushTick(10);
      assert.equal(posts.at(-1).body.action, "resume");
      assert.match(host.current().note, /批准/);

      // 4. 手动关气泵确认：发 /api/jobs/acknowledge-stop 并从列表清除
      await host.current().acknowledgeAirOff(airAlert);
      await flushTick(10);
      assert.equal(posts.at(-1).url, "/api/jobs/acknowledge-stop");
      assert.deepEqual(posts.at(-1).body, { job_id: "wf-air", confirmed: true });
      assert.equal(host.current().airAlerts.length, 0);
    } finally {
      host.unmount();
    }
  });
});

// ============================================================================
// 2. approvals/useApprovalQueue.js【安全】：桌面会话、勾选锁、E5 在途急停补发、失败锁卡、家居拒绝
// ============================================================================

test("useApprovalQueue：非桌面端零请求；勾选锁、换卡/急停清勾、E5 在途批准按急停补发、失败锁卡与家居拒绝", async () => {
  const { useApprovalQueue } = await ssrLoadModule("/src/approvals/useApprovalQueue.js");
  const { announceEstopPressed } = await ssrLoadModule("/src/estopBus.js");

  // 2a. 非桌面端（enabledOverride: false）不发任何请求
  await withMockBrowser({}, async () => {
    let calls = 0;
    const host = createHookHost(() =>
      useApprovalQueue({
        enabledOverride: false,
        getJsonFn: async () => {
          calls += 1;
          return { ok: true, data: { success: true, result: { approvals: [] } } };
        },
      }),
    );
    try {
      host.render({});
      await flushTick(20);
      assert.equal(calls, 0, "非桌面会话不得轮询待审批");
    } finally {
      host.unmount();
    }
  });

  // 2b. 完整安全链路：勾选门禁 + E5 批准在途急停补发 + 失败锁卡 + 家居拒绝 + 正在跟踪任务时不自动弹
  await withMockBrowser({}, async ({ win }) => {
    const nowSec = Math.floor(Date.now() / 1000);
    const estopCalls = [];
    const startedJobs = [];
    const openChanges = [];
    const homeCancels = [];
    let approveResolver = null;
    let approveMode = "hold_ok";
    const hasActiveJobRef = { current: false };
    let executedEvents = 0;
    win.addEventListener("moss:approval-executed", () => {
      executedEvents += 1;
    });

    const approvalsList = [
      {
        approval_id: "apr-wf-1",
        kind: "workflow_confirm_send",
        target_record: "wf-101",
        status: "pending",
        expires_at: nowSec + 120,
        digest: "c".repeat(64),
        summary: "雕刻木牌",
      },
      {
        approval_id: "apr-home-2",
        kind: "home_control",
        target_record: "home-req-2",
        status: "pending",
        expires_at: nowSec + 120,
        digest: "d".repeat(64),
        summary: "打开排风扇",
      },
    ];

    const host = createHookHost(() =>
      useApprovalQueue({
        open: true,
        enabledOverride: true,
        hasActiveJobRef,
        onOpenChange: (v) => openChanges.push(v),
        onStartJob: (job) => startedJobs.push(job),
        getJsonFn: async () => ({
          ok: true,
          data: {
            success: true,
            result: { server_time: nowSec, ttl_seconds: 120, approvals: approvalsList },
          },
        }),
        postJsonFn: (url, body) => {
          if (url === "/api/workflow") {
            return Promise.resolve({ ok: true, data: { success: true, result: { workflow_id: body.workflow_id } } });
          }
          if (url.endsWith("/approve")) {
            assert.equal(body.digest, "c".repeat(64), "批准请求必须携带 digest");
            if (approveMode === "hold_ok") {
              return new Promise((resolve) => {
                approveResolver = resolve;
              });
            }
            return Promise.resolve({
              ok: false,
              status: 409,
              data: { success: false, result: "参数已变", detail: { error_code: "approval_mismatch" } },
            });
          }
          return Promise.resolve({ ok: true, data: { success: true, result: {} } });
        },
        fetchPreviewFn: async () => "",
        sendEstopFn: async (path, body) => {
          estopCalls.push({ path, body });
          return { ok: true, data: { success: true, result: "0x18" } };
        },
        cancelHomeApprovalFn: async (payload) => {
          homeCancels.push(payload);
          return { status: "rejected" };
        },
      }),
    );

    try {
      host.render({});
      await flushTick(30);
      assert.equal(host.current().shown?.approval_id, "apr-wf-1");
      assert.equal(openChanges.at(-1), true, "无活动任务时新审批应自动弹出");

      // 未勾选现场确认：approve 直接拦截
      await host.current().approve();
      assert.equal(approveResolver, null, "未勾选现场确认不得发出批准请求");

      // 勾选后提交批准；请求在途期间按下急停 → E5 必须按 job_id 补发急停并清空勾选与收起弹窗
      host.current().setChecked(true);
      await flushTick(10);
      const approvePromise = host.current().approve();
      await flushTick(10);
      assert.equal(typeof approveResolver, "function", "勾选后批准请求应已发出");

      announceEstopPressed(win);
      await flushTick(10);
      assert.deepEqual(estopCalls, [
        { path: "/api/safe-action", body: { action: "emergency_stop", confirmed: true, job_id: "wf-101" } },
      ]);
      assert.equal(host.current().checked, false, "按急停后必须清空现场确认勾选");
      assert.equal(openChanges.at(-1), false, "按急停后必须收起审批卡");

      // 放行刚才的批准响应：进入跟踪任务并广播 moss:approval-executed
      approveResolver({
        ok: true,
        data: {
          success: true,
          result: { result: { status: "sending", send_result: { target: "COM3@115200" } } },
        },
      });
      await approvePromise;
      await flushTick(20);
      assert.equal(startedJobs.length, 1);
      assert.equal(startedJobs[0].id, "wf-101");
      assert.equal(executedEvents, 1);

      // 自动切到下一张家居控制审批卡，且勾选已被重置为 false；拒绝时走家居取消接口
      assert.equal(host.current().shown?.approval_id, "apr-home-2");
      assert.equal(host.current().checked, false);
      await host.current().reject();
      await flushTick(10);
      assert.deepEqual(
        homeCancels,
        [{ approval_id: "apr-home-2", digest: "d".repeat(64), confirmed: true }],
        "家居控制拒绝必须走家居审批取消接口",
      );
    } finally {
      host.unmount();
    }
  });
});

test("A4 useApprovalQueue：空跑变化清空现场确认勾选，批准请求携带卡片显示的 expected_dry_run", async () => {
  const { useApprovalQueue } = await ssrLoadModule("/src/approvals/useApprovalQueue.js");

  await withMockBrowser({}, async () => {
    const nowSec = Math.floor(Date.now() / 1000);
    const approveBodies = [];
    let currentDryRun = { enabled: true, max_feed_mm_min: 1500 };

    const host = createHookHost((props) =>
      useApprovalQueue({
        open: true,
        enabledOverride: true,
        dryRunStatus: props.dryRunStatus,
        getJsonFn: async () => ({
          ok: true,
          data: {
            success: true,
            result: {
              server_time: nowSec,
              ttl_seconds: 120,
              approvals: [
                {
                  approval_id: "apr-a4-1",
                  kind: "workflow_confirm_send",
                  target_record: "wf-a4-1",
                  status: "pending",
                  expires_at: nowSec + 120,
                  digest: "e".repeat(64),
                  summary: "雕刻木牌",
                },
              ],
            },
          },
        }),
        postJsonFn: async (url, body) => {
          if (url === "/api/workflow") {
            return { ok: true, data: { success: true, result: { workflow_id: body.workflow_id } } };
          }
          if (url.endsWith("/approve")) {
            approveBodies.push(body);
            return {
              ok: false,
              status: 409,
              data: {
                success: false,
                result: "空跑已关闭",
                detail: { error_code: "dry_run_required_but_disabled" },
              },
            };
          }
          return { ok: true, data: { success: true, result: {} } };
        },
        fetchPreviewFn: async () => "",
      }),
    );

    try {
      host.render({ dryRunStatus: currentDryRun });
      await flushTick(30);
      assert.equal(host.current().shown?.approval_id, "apr-a4-1");
      assert.match(host.current().dryRunNotice, /空跑/);

      // 1. 勾选现场确认后，空跑被关掉 -> 必须立即清掉勾选
      host.current().setChecked(true);
      await flushTick(10);
      assert.equal(host.current().checked, true);

      currentDryRun = { enabled: false };
      host.render({ dryRunStatus: currentDryRun });
      await flushTick(10);
      assert.equal(host.current().checked, false, "空跑状态变化必须清掉已勾选的现场确认");

      // 2. 空跑重新开启并重新勾选，点批准 -> 必须带 expected_dry_run: true；后端拒批显示明确原因
      currentDryRun = { enabled: true, max_feed_mm_min: 1500 };
      host.render({ dryRunStatus: currentDryRun });
      await flushTick(10);
      host.current().setChecked(true);
      await flushTick(10);
      await host.current().approve();
      await flushTick(10);
      assert.equal(approveBodies.length, 1);
      assert.equal(approveBodies[0].digest, "e".repeat(64));
      assert.equal(approveBodies[0].expected_dry_run, true, "批准时必须携带卡片显示的空跑状态");
      assert.match(host.current().failure?.text || "", /空跑/);
    } finally {
      host.unmount();
    }
  });
});

// ============================================================================
// 3. jobs/useTrackedJob.js：workflow/calibration 轮询、取消与顶栏急停认领
// ============================================================================

test("useTrackedJob：跟踪 workflow 与 calibration、响应顶栏急停认领并忽略已完成任务", async () => {
  const { useTrackedJob } = await ssrLoadModule("/src/jobs/useTrackedJob.js");
  const { requestEmergencyStop } = await ssrLoadModule("/src/estopBus.js");

  await withMockBrowser({}, async ({ win }) => {
    const polledUrls = [];
    const cancelPosts = [];
    const estopCalls = [];
    const estopResults = [];
    let pollCb = null;

    const host = createHookHost(() =>
      useTrackedJob({
        eventTarget: win,
        postJsonFn: async (url, body) => {
          if (body?.action === "cancel") {
            cancelPosts.push({ url, body });
            return { ok: true, data: { success: true } };
          }
          polledUrls.push({ url, body });
          return { ok: true, data: { success: true, result: { status: "sending" } } };
        },
        sendEstopFn: async (path, body) => {
          estopCalls.push({ path, body });
          return { ok: true, data: { success: true, result: "0x18 已写出" } };
        },
        trackEstopFn: (fn) => fn(),
        showEstopResultFn: async (msg, opts) => {
          estopResults.push({ msg, opts });
        },
        startPollingFn: (fetchFn, onResult) => {
          pollCb = { fetchFn, onResult };
          void fetchFn();
          return () => {};
        },
      }),
    );

    try {
      host.render({});

      // 1. 启动 workflow 跟踪
      host.current().start({ kind: "workflow", id: "wf-track-1", status: "sending", target: "127.0.0.1:2301" });
      await flushTick(15);
      assert.equal(polledUrls.at(-1)?.url, "/api/workflow");
      assert.equal(polledUrls.at(-1)?.body?.workflow_id, "wf-track-1");

      // 顶栏急停广播：认领该任务并写出 0x18
      requestEmergencyStop(win);
      await flushTick(15);
      assert.equal(estopCalls.length, 1);
      assert.equal(estopCalls[0].body.job_id, "wf-track-1");
      assert.equal(estopCalls[0].body.host, "127.0.0.1");
      assert.equal(estopResults.at(-1)?.opts?.title, "已发送急停 0x18");

      // workflow 取消走 /api/workflow { cancel }
      await host.current().cancel();
      assert.deepEqual(cancelPosts, [{ url: "/api/workflow", body: { action: "cancel", workflow_id: "wf-track-1" } }]);

      // 任务进入 completed 终态后，不再认领顶栏急停
      pollCb.onResult({ ok: true, data: { success: true, result: { status: "completed" } } });
      await flushTick(15);
      assert.equal(host.current().job?.status, "completed");
      requestEmergencyStop(win);
      await flushTick(10);
      assert.equal(estopCalls.length, 1, "已完成的任务不得再认领急停");

      // 2. 启动 calibration 跟踪：轮询走 /api/material-lab/status，cancel 退化为急停
      host.current().start({ kind: "calibration", id: "cal-1", status: "sending", target: "COM4@115200" });
      await flushTick(15);
      assert.equal(polledUrls.at(-1)?.url, "/api/material-lab/status");
      assert.equal(polledUrls.at(-1)?.body?.calibration_id, "cal-1");

      await host.current().cancel();
      await flushTick(10);
      assert.equal(estopCalls.length, 2, "标定任务取消走急停");
      assert.equal(estopCalls[1].body.job_id, "cal-1");
      assert.equal(estopCalls[1].body.port, "COM4");

      // clear 清空
      host.current().clear();
      await flushTick(10);
      assert.equal(host.current().job, null);
    } finally {
      host.unmount();
    }
  });
});

test("A3 useTrackedJob：接入 launch_id 轮询——未启动时保留状态未知提示，unknown 先作废确认后才解锁", async () => {
  const { useTrackedJob } = await ssrLoadModule("/src/jobs/useTrackedJob.js");
  const { jobSafetyNotice } = await ssrLoadModule("/src/approvalJobMonitor.js");

  await withMockBrowser({}, async ({ win }) => {
    const calls = [];
    const alerts = [];
    const notStartedCalls = [];
    let statusPhase = "materializing";
    let pollFetch = null;
    let pollOnRes = null;

    const host = createHookHost(() =>
      useTrackedJob({
        eventTarget: win,
        onNotStarted: (j) => notStartedCalls.push(j),
        postJsonFn: async (url, body) => {
          calls.push({ url, body });
          if (url === "/api/launches/void") {
            return {
              ok: true,
              data: {
                success: true,
                result: { launch_id: body.launch_id, state: "voided", voided: true },
              },
            };
          }
          return {
            ok: true,
            data: {
              success: true,
              result: {
                workflow_id: body.workflow_id,
                status: "preview_ready",
                launch: { launch_id: body.launch_id, state: statusPhase, voided: false },
              },
            },
          };
        },
        showAlertFn: async (msg, opts) => {
          alerts.push({ msg, opts });
        },
        startPollingFn: (fetchFn, onResult) => {
          pollFetch = fetchFn;
          pollOnRes = onResult;
          return () => {};
        },
      }),
    );

    try {
      host.render({});
      const launchId = `lnch-${Date.now()}-a3track01`;
      host.current().start({
        kind: "workflow",
        id: "wf-a3-1",
        status: "sending",
        target: "127.0.0.1:2301",
        connectionLost: true,
        launchId,
        awaitingLaunch: true,
      });
      await flushTick(10);

      // 1. 后端仍在落盘（返回 preview_ready + materializing）：绝不丢“状态未知”警告、绝不解锁
      const r1 = await pollFetch();
      pollOnRes(r1);
      await flushTick(10);
      assert.equal(host.current().job?.id, "wf-a3-1");
      assert.equal(host.current().job?.connectionLost, true, "A3：必须保留状态未知警告");
      assert.match(jobSafetyNotice(host.current().job), /状态未知/);
      assert.equal(calls.at(-1)?.body?.launch_id, launchId);

      // 2. 后端说不认识该启动编号（unknown）：必须先请求 /api/launches/void，确认 voided 后才解锁并回调 onNotStarted
      statusPhase = "unknown";
      const r2 = await pollFetch();
      pollOnRes(r2);
      await flushTick(10);
      assert.ok(
        calls.some((c) => c.url === "/api/launches/void" && c.body.launch_id === launchId),
        "A3：后端返回 unknown 时必须先请求原子作废",
      );
      assert.equal(host.current().job, null, "A3：确认作废后必须解锁关闭进度层");
      assert.equal(notStartedCalls.length, 1);
      assert.equal(notStartedCalls[0].id, "wf-a3-1");
      assert.ok(alerts.some((a) => /没有发出去.*可以重试/.test(a.msg)));
      assert.ok(
        calls.some((c) => c.url === "/api/launches/void" && c.body.record_id === "wf-a3-1"),
        "作废请求必须携带 record_id 供后端对照持久化记录核对",
      );
    } finally {
      host.unmount();
    }
  });
});

test("useTrackedJob：AI 预览窗的开刻按冻结的图案登记，直接成功立即登记，回包丢失等轮询确认", async () => {
  const { useTrackedJob } = await ssrLoadModule("/src/jobs/useTrackedJob.js");
  const { LAST_SENT_SHA_KEY, freezeLaunchedDesign } = await ssrLoadModule("/src/repeatSendGuard.js");
  const sha = "5".repeat(64);
  for (const direct of [true, false]) {
    await withMockBrowser({}, async ({ win, storage }) => {
      let poll = null;
      const host = createHookHost(() =>
        useTrackedJob({
          eventTarget: win,
          postJsonFn: async () => ({
            ok: true,
            data: { success: true, result: { workflow_id: "wf-ai", status: "sending", launch: { launch_id: "L", state: "started" } } },
          }),
          showAlertFn: async () => {},
          startPollingFn: (fetchFn, onResult) => {
            poll = async () => onResult(await fetchFn());
            return () => {};
          },
        }),
      );
      try {
        host.render({});
        host.current().start({
          kind: "workflow",
          id: "wf-ai",
          status: "sending",
          launchId: "L",
          design: freezeLaunchedDesign({ launchId: "L", workflowId: "wf-ai", record: { artifacts: { gcode_sha256: sha } } }),
          awaitingLaunch: !direct,
          ...(direct ? { launchConfirmedStarted: true } : {}),
        });
        await flushTick(5);
        assert.equal(storage.getItem(LAST_SENT_SHA_KEY), direct ? sha : null);
        await poll();
        assert.equal(storage.getItem(LAST_SENT_SHA_KEY), sha);
      } finally {
        host.unmount();
      }
    });
  }
});

test("useTrackedJob：50% 进度后收到 unknown 不作废也不变 not_started；indeterminate 结清并回调 onIndeterminate", async () => {
  const { useTrackedJob } = await ssrLoadModule("/src/jobs/useTrackedJob.js");

  await withMockBrowser({}, async ({ win }) => {
    const calls = [];
    const alerts = [];
    const indeterminateCalls = [];
    let pollFetch = null;
    let pollOnRes = null;
    let pollResponse = null;

    const host = createHookHost(() =>
      useTrackedJob({
        eventTarget: win,
        onIndeterminate: (j) => indeterminateCalls.push(j),
        postJsonFn: async (url, body) => {
          calls.push({ url, body });
          if (url === "/api/launches/void") {
            return {
              ok: true,
              data: { success: true, result: { launch_id: body.launch_id, state: "voided", voided: true } },
            };
          }
          return pollResponse;
        },
        showAlertFn: async (msg, opts) => {
          alerts.push({ msg, opts });
        },
        startPollingFn: (fetchFn, onResult) => {
          pollFetch = fetchFn;
          pollOnRes = onResult;
          return () => {};
        },
      }),
    );

    try {
      host.render({});
      const launchId = `lnch-${Date.now()}-track50pct`;
      host.current().start({
        kind: "workflow",
        id: "wf-mid-1",
        status: "sending",
        target: "127.0.0.1:2301",
        connectionLost: true,
        launchId,
        awaitingLaunch: true,
      });
      await flushTick(10);

      // 1. 收到 started 50% 进度
      pollResponse = {
        ok: true,
        data: {
          success: true,
          result: {
            workflow_id: "wf-mid-1",
            status: "sending",
            send_result: { running: true, lines_sent: 50, total_lines: 100, target: "127.0.0.1:2301" },
            launch: {
              launch_id: launchId,
              state: "started",
              voided: false,
              send_result: { running: true, lines_sent: 50, total_lines: 100, target: "127.0.0.1:2301" },
            },
          },
        },
      };
      pollOnRes(await pollFetch());
      await flushTick(10);
      assert.equal(host.current().job?.progress?.sent, 50);

      // 2. 随后收到 unknown（模拟 15 分钟登记过期）：绝不能调 /api/launches/void，按任务记录显示 completed
      pollResponse = {
        ok: true,
        data: {
          success: true,
          result: {
            workflow_id: "wf-mid-1",
            status: "completed",
            send_result: { running: false, lines_sent: 100, total_lines: 100, target: "127.0.0.1:2301" },
            launch: { launch_id: launchId, state: "unknown", voided: false },
          },
        },
      };
      pollOnRes(await pollFetch());
      await flushTick(10);
      assert.equal(calls.some((c) => c.url === "/api/launches/void"), false, "已确认启动后绝不再调用作废");
      assert.equal(host.current().job?.status, "completed");

      // 3. 新任务等待确认启动时收到 indeterminate：停轮询、清跟踪、回调 onIndeterminate 并提示到机器旁看看
      const indetId = `lnch-${Date.now()}-indet0001`;
      host.current().start({
        kind: "workflow",
        id: "wf-indet-1",
        status: "sending",
        target: "127.0.0.1:2301",
        connectionLost: true,
        launchId: indetId,
        awaitingLaunch: true,
      });
      await flushTick(10);
      pollResponse = {
        ok: true,
        data: {
          success: true,
          result: {
            workflow_id: "wf-indet-1",
            status: "preview_ready",
            launch: { launch_id: indetId, state: "indeterminate", voided: false },
          },
        },
      };
      pollOnRes(await pollFetch());
      await flushTick(10);
      assert.equal(host.current().job, null, "indeterminate 必须结清跟踪");
      assert.equal(indeterminateCalls.length, 1);
      assert.equal(indeterminateCalls[0].id, "wf-indet-1");
      assert.ok(
        alerts.some((a) => a.msg.includes("无法确认这次有没有开始过，请先到机器旁看看，再决定要不要重刻")),
      );
    } finally {
      host.unmount();
    }
  });
});
