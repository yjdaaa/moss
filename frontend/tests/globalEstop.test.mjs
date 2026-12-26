import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { readPageSource } from "./pageSource.mjs";
import { onEmergencyStop, requestEmergencyStop } from "../src/estopBus.js";
import {
  claimEstopContext,
  createPageEstopResponder,
  drawEstopContexts,
  estopTargetFromDescription,
  estopTargetArgs,
  isJobCoveringPageTarget,
  isSameEstopTarget,
  mergePageEstopOutcomes,
  stopKnownJob,
  stopPageTarget,
  triggerTopbarEmergencyStop,
  connectedEstopTarget,
  estopResultTargets,
  jobEstopContext,
  withConnectedEstopTarget,
} from "../src/globalEstop.js";

test("顶栏独立于页面，使用后端唯一任务的原 job_id 发实时急停", async () => {
  const calls = [];
  const result = await stopKnownJob(
    async (path) => {
      assert.equal(path, "/api/jobs/stop-targets");
      return { ok: true, data: { success: true, result: { jobs: [{ job_id: "wf-offpage", target: "fake", state: "running" }] } } };
    },
    async (path, data) => { calls.push({ path, data }); return { ok: true, data: { success: true, result: "0x18 已写出" } }; },
  );
  assert.equal(result.kind, "sent");
  assert.deepEqual(calls, [{ path: "/api/safe-action", data: { action: "emergency_stop", confirmed: true, job_id: "wf-offpage" } }]);
});

test("结果未知的任务仍能用原任务编号重试急停", async () => {
  const result = await stopKnownJob(
    async () => ({ ok: true, data: { success: true, result: { jobs: [{ job_id: "failed-job", state: "unknown" }] } } }),
    async (_, data) => ({ ok: data.job_id === "failed-job", data: { success: true } }),
  );
  assert.equal(result.kind, "sent");
});

test("多个设备任务不随机选择、不发送急停", async () => {
  let called = false;
  const result = await stopKnownJob(
    async () => ({ ok: true, data: { success: true, result: { jobs: [{ job_id: "1" }, { job_id: "2" }] } } }),
    async () => { called = true; },
  );
  assert.equal(result.kind, "ambiguous");
  assert.equal(called, false);
});

test("查询失败、无任务和停止失败分别报告，不谎称停机", async () => {
  assert.equal((await stopKnownJob(async () => ({ ok: false }), async () => { throw Error("no"); })).kind, "lookup_failed");
  assert.equal((await stopKnownJob(async () => ({ ok: true, data: { success: true, result: { jobs: [] } } }), async () => { throw Error("no"); })).kind, "none");
  assert.equal((await stopKnownJob(async () => ({ ok: true, data: { success: true, result: { jobs: [{ job_id: "1" }] } } }), async () => ({ ok: false, data: { result: "write failed" } }))).kind, "failed");
});

test("同一物理目标上新运行任务与旧未知记录并存时急停该目标；跨设备未知任务绝不静默跳过", async () => {
  // 跨设备（设备 A 处于 unknown 仍可能运动，设备 B 处于 running）：必须返回 ambiguous，绝不静默忽略 A
  let crossDeviceCalled = false;
  const crossDevice = await stopKnownJob(
    async () => ({
      ok: true,
      data: {
        success: true,
        result: {
          jobs: [
            { job_id: "device-a-unknown", target: "192.168.1.9:23", state: "unknown" },
            { job_id: "device-b-running", target: "COM3@115200", state: "running" },
          ],
        },
      },
    }),
    async () => {
      crossDeviceCalled = true;
    },
  );
  assert.equal(crossDevice.kind, "ambiguous");
  assert.equal(crossDeviceCalled, false);

  // 同一物理目标（COM3@115200）存在唯一 running 与残留同目标 unknown 时，向该目标发送急停
  const calls = [];
  const sameTarget = await stopKnownJob(
    async () => ({
      ok: true,
      data: {
        success: true,
        result: {
          jobs: [
            { job_id: "stale-unknown", target: "COM3@115200", state: "unknown" },
            { job_id: "active-running", target: "COM3@115200", state: "running" },
          ],
        },
      },
    }),
    async (path, data) => {
      calls.push({ path, data });
      return { ok: true, data: { success: true, result: "0x18 已写出" } };
    },
  );
  assert.equal(sameTarget.kind, "sent");
  assert.deepEqual(calls, [
    { path: "/api/safe-action", data: { action: "emergency_stop", confirmed: true, job_id: "active-running", connection_mode: "serial", port: "COM3", baudrate: 115200 } },
  ]);

  const twoUnknown = await stopKnownJob(
    async () => ({
      ok: true,
      data: {
        success: true,
        result: {
          jobs: [
            { job_id: "u1", target: "COM3@115200", state: "unknown" },
            { job_id: "u2", target: "COM3@115200", state: "unknown" },
          ],
        },
      },
    }),
    async () => {
      throw new Error("should not pick");
    },
  );
  assert.equal(twoUnknown.kind, "ambiguous");
});

test("页面急停：任务仍在登记时只走原任务通道", async () => {
  const calls = [];
  const result = await stopPageTarget(
    async (path, data) => { calls.push({ path, data }); return { ok: true, data: { success: true, result: "已发送" } }; },
    { jobId: "wf-1", target: { connection_mode: "network", host: "127.0.0.1", telnet_port: 23 } },
  );
  assert.equal(result.kind, "sent");
  assert.equal(result.via, "job");
  assert.deepEqual(calls, [{ path: "/api/safe-action", data: { action: "emergency_stop", confirmed: true, job_id: "wf-1", connection_mode: "network", host: "127.0.0.1", telnet_port: 23 } }]);
});

test("页面急停：任务已发送完（后端找不到任务）时仍按设备目标写 0x18，绝不改走 cancel", async () => {
  const calls = [];
  const result = await stopPageTarget(
    async (path, data) => {
      calls.push({ path, data });
      return data.job_id
        ? { ok: true, data: { success: false, result: "找不到此任务的设备连接" } }
        : { ok: true, data: { success: true, result: "急停 0x18 已发送到 127.0.0.1:23" } };
    },
    { jobId: "wf-done", target: estopTargetArgs({ connection_mode: "network", network_host: " 127.0.0.1 ", network_telnet_port: "23" }) },
  );
  assert.equal(result.kind, "sent");
  assert.equal(result.via, "target");
  assert.ok(calls.every((call) => call.path === "/api/safe-action"), "急停只能走 safe-action");
  assert.deepEqual(calls[1].data, { action: "emergency_stop", confirmed: true, connection_mode: "network", host: "127.0.0.1", telnet_port: 23 });
});

test("页面急停：没有任务也没有设备目标时不发送、如实返回", async () => {
  let called = false;
  const result = await stopPageTarget(async () => { called = true; }, { jobId: "", target: estopTargetArgs({ connection_mode: "network", network_host: "" }) });
  assert.equal(result.kind, "no_target");
  assert.equal(called, false);
});

test("页面急停：两条通道都失败时报告失败并带回后端原因", async () => {
  const result = await stopPageTarget(
    async (_, data) => ({ ok: false, data: { success: false, result: data.job_id ? "任务不存在" : "连接被拒绝" } }),
    { jobId: "wf-x", target: estopTargetArgs({ connection_mode: "serial", port: "COM9", baudrate: "115200" }) },
  );
  assert.equal(result.kind, "failed");
  assert.match(result.message, /任务不存在.*连接被拒绝/);
});

test("急停目标：串口模式未选串口时为 null，网口默认 23", () => {
  assert.equal(estopTargetArgs({ connection_mode: "serial", port: " " }), null);
  assert.deepEqual(estopTargetArgs({ connection_mode: "serial", port: "COM3", baudrate: "" }), { connection_mode: "serial", port: "COM3", baudrate: 115200 });
  assert.deepEqual(estopTargetArgs({ connection_mode: "network", network_host: "h", network_telnet_port: "" }), { connection_mode: "network", host: "h", telnet_port: 23 });
});

test("顶栏急停：后端残留 unknown 旧记录且返回成功时，仍同时向当前页面的设备发送 0x18", async () => {
  const calls = [];
  const pageTarget = estopTargetArgs({
    connection_mode: "network",
    network_host: "127.0.0.1",
    network_telnet_port: "2302",
  });
  const outcome = await triggerTopbarEmergencyStop(
    async () => ({
      ok: true,
      data: {
        success: true,
        result: {
          jobs: [{ job_id: "stale-old-job", target: "127.0.0.1:2301", state: "unknown" }],
        },
      },
    }),
    async (path, data) => {
      calls.push({ path, data });
      return { ok: true, data: { success: true, result: "0x18 已写出" } };
    },
    ({ stoppedJob }) => {
      if (isJobCoveringPageTarget(stoppedJob, { jobId: "", target: pageTarget })) {
        return false;
      }
      void stopPageTarget(
        async (path, data) => {
          calls.push({ path, data });
          return { ok: true, data: { success: true, result: "页面设备已急停" } };
        },
        { jobId: "", target: pageTarget },
      );
      return true;
    },
  );
  assert.equal(outcome.kind, "sent");
  assert.equal(outcome.pageHandled, true);
  assert.deepEqual(calls, [
    { path: "/api/safe-action", data: { action: "emergency_stop", confirmed: true, job_id: "stale-old-job", connection_mode: "network", host: "127.0.0.1", telnet_port: 2301 } },
    {
      path: "/api/safe-action",
      data: { action: "emergency_stop", confirmed: true, connection_mode: "network", host: "127.0.0.1", telnet_port: 2302 },
    },
  ]);
});

test("顶栏急停：后端已停掉当前页面同一 running 设备时不重复发第二次，不同设备时双发", () => {
  const netTarget = estopTargetArgs({
    connection_mode: "network",
    network_host: "127.0.0.1",
    network_telnet_port: "23",
  });
  assert.equal(isSameEstopTarget(netTarget, "127.0.0.1:23"), true);
  assert.equal(isSameEstopTarget(netTarget, "tcp://127.0.0.1:23"), true);
  assert.equal(isSameEstopTarget(netTarget, "127.0.0.1:2301"), false);

  // running 且同目标 → 已覆盖
  assert.equal(
    isJobCoveringPageTarget(
      { job_id: "wf-1", target: "127.0.0.1:23", state: "running" },
      { jobId: "", target: netTarget },
    ),
    true,
  );
  // unknown 状态哪怕同端口也不视为已覆盖（旧模拟实例可能已关，需对当前页面连接补发）
  assert.equal(
    isJobCoveringPageTarget(
      { job_id: "wf-old", target: "127.0.0.1:23", state: "unknown" },
      { jobId: "wf-old", target: netTarget },
    ),
    false,
  );
});

test("顶栏急停：任务查询挂起时到时限即让页面按本页目标补发 0x18，不无限等待", async () => {
  const calls = [];
  const pageTarget = estopTargetArgs({ connection_mode: "network", network_host: "127.0.0.1", network_telnet_port: "2302" });
  let releaseLookup;
  const hungLookup = new Promise((resolve) => { releaseLookup = resolve; });
  let notifiedWith = "never";
  const pending = triggerTopbarEmergencyStop(
    () => hungLookup,
    async (path, data) => { calls.push({ path, data }); return { ok: true, data: { success: true } }; },
    ({ stoppedJob }) => {
      notifiedWith = stoppedJob;
      void stopPageTarget(async (path, data) => {
        calls.push({ path, data });
        return { ok: true, data: { success: true, result: "页面设备已急停" } };
      }, { jobId: "", target: pageTarget });
      return true;
    },
    { pageDeadlineMs: 20 },
  );
  await new Promise((resolve) => setTimeout(resolve, 60));
  assert.equal(notifiedWith, null, "查询仍挂起时必须已通知页面（不带 stoppedJob）");
  assert.deepEqual(calls, [
    { path: "/api/safe-action", data: { action: "emergency_stop", confirmed: true, connection_mode: "network", host: "127.0.0.1", telnet_port: 2302 } },
  ]);
  // 查询最终以超时失败返回：结果如实报告，页面不会被第二次通知
  releaseLookup({ ok: false, status: 0, timedOut: true, data: { success: false, result: "请求超时" } });
  const outcome = await pending;
  assert.equal(outcome.kind, "lookup_failed");
  assert.equal(outcome.pageHandled, true);
  assert.equal(outcome.pageNotifiedEarly, true);
  assert.equal(calls.length, 1);
});

test("顶栏急停：按任务写 0x18 挂起时同样到时限通知页面；后续结果不重复通知", async () => {
  let notifications = 0;
  let releaseStop;
  const pending = triggerTopbarEmergencyStop(
    async () => ({ ok: true, data: { success: true, result: { jobs: [{ job_id: "wf-1", target: "127.0.0.1:23", state: "running" }] } } }),
    () => new Promise((resolve) => { releaseStop = resolve; }),
    () => { notifications += 1; return true; },
    { pageDeadlineMs: 20 },
  );
  await new Promise((resolve) => setTimeout(resolve, 60));
  assert.equal(notifications, 1);
  releaseStop({ ok: true, data: { success: true, result: "0x18 已写出" } });
  const outcome = await pending;
  assert.equal(outcome.kind, "sent");
  assert.equal(notifications, 1, "已提前通知过页面，不得再通知第二次");
});

test("顶栏急停：多任务无法确定（ambiguous）时不猜设备，但仍通知当前页面按本页目标补发", async () => {
  let backendStopCalled = false;
  const pageCalls = [];
  const outcome = await triggerTopbarEmergencyStop(
    async () => ({ ok: true, data: { success: true, result: { jobs: [
      { job_id: "a", target: "192.168.1.9:23", state: "running" },
      { job_id: "b", target: "COM3@115200", state: "running" },
    ] } } }),
    async () => { backendStopCalled = true; return { ok: true, data: { success: true } }; },
    ({ stoppedJob }) => { pageCalls.push(stoppedJob); return true; },
  );
  assert.equal(outcome.kind, "ambiguous");
  assert.equal(backendStopCalled, false, "多任务时顶栏绝不随机挑选任务");
  assert.deepEqual(pageCalls, [null]);
  assert.equal(outcome.pageHandled, true);
});

test("顶栏急停：后端任务正常返回时不提前通知页面，保持先任务后页面的顺序", async () => {
  const order = [];
  const outcome = await triggerTopbarEmergencyStop(
    async () => ({ ok: true, data: { success: true, result: { jobs: [] } } }),
    async () => ({ ok: true, data: { success: true } }),
    ({ stoppedJob }) => { order.push(["page", stoppedJob]); return false; },
    { pageDeadlineMs: 1000 },
  );
  assert.equal(outcome.kind, "none");
  assert.equal(outcome.pageNotifiedEarly, false);
  assert.deepEqual(order, [["page", null]]);
});

test("页面急停响应：无目标不处理；顶栏已停掉覆盖本页的 running 任务不重复；否则异步执行并返回 true", async () => {
  const runs = [];
  const target = estopTargetArgs({ connection_mode: "network", network_host: "127.0.0.1", network_telnet_port: "23" });
  const none = createPageEstopResponder(() => ({ jobId: " ", target: null }), (ctx) => runs.push(ctx));
  assert.equal(none({ stoppedJob: null }), false);

  const responder = createPageEstopResponder(() => ({ jobId: " wf-1 ", target }), (ctx) => runs.push(ctx));
  assert.equal(responder({ stoppedJob: { job_id: "wf-1", target: "x", state: "running" } }), false);
  assert.equal(responder({ stoppedJob: { job_id: "other", target: "127.0.0.1:23", state: "running" } }), false);
  assert.equal(runs.length, 0);
  // unknown 旧记录不算覆盖
  assert.equal(responder({ stoppedJob: { job_id: "wf-1", target: "127.0.0.1:23", state: "unknown" } }), true);
  assert.equal(responder({ stoppedJob: null }), true);
  assert.deepEqual(runs, [{ jobId: "wf-1", target }, { jobId: "wf-1", target }]);
});

test("页面急停：任务通道请求超时后仍按设备目标补发", async () => {
  const calls = [];
  const result = await stopPageTarget(
    async (path, data) => {
      calls.push(data);
      return data.job_id
        ? { ok: false, status: 0, timedOut: true, data: { success: false, result: "请求超时（4000 ms 未响应）" } }
        : { ok: true, data: { success: true, result: "急停 0x18 已发送" } };
    },
    { jobId: "wf-hung", target: estopTargetArgs({ connection_mode: "serial", port: "COM4", baudrate: "115200" }) },
  );
  assert.equal(result.kind, "sent");
  assert.equal(result.via, "target");
  assert.equal(calls.length, 2);
});

test("双设备切页急停：隐藏画板有在途任务时补发，空闲时让出", async () => {
  const bus = new EventTarget();
  const targetDraw = estopTargetArgs({ connection_mode: "network", network_host: "127.0.0.1", network_telnet_port: "2301" });
  const targetHome = estopTargetArgs({ connection_mode: "network", network_host: "127.0.0.1", network_telnet_port: "2302" });
  let drawActive = true;
  let inFlight = [];
  let backendJobs = [];
  const calls = [];
  const alerts = [];

  const getTargets = async () => ({ ok: true, data: { success: true, result: { jobs: backendJobs } } });
  const sendStop = async (path, data) => {
    calls.push({ path, data });
    return { ok: true, data: { success: true, result: "0x18 已写出" } };
  };
  const notifyPage = (opts) => requestEmergencyStop(bus, opts);
  const flushAsync = () => new Promise((resolve) => setTimeout(resolve, 0));

  // 模拟 main.jsx 挂载顺序：#draw-keepalive 的 DrawPage 先挂并常驻，切走后 HomePage 才后挂
  let offHome = null;
  const offDraw = onEmergencyStop(
    createPageEstopResponder(
      () => drawEstopContexts({ active: drawActive, connectedTarget: targetDraw, inFlight }),
      async (ctx) => {
        const outcome = await stopPageTarget(sendStop, ctx);
        alerts.push({ page: "draw", outcome });
        return outcome;
      },
    ),
    bus,
  );

  try {
    // 1. 画板激活时（active=true）：无后台任务时停画板设备 A
    const onDraw = await triggerTopbarEmergencyStop(getTargets, sendStop, notifyPage);
    await flushAsync();
    assert.equal(onDraw.pageHandled, true);
    assert.deepEqual(calls, [
      { path: "/api/safe-action", data: { action: "emergency_stop", confirmed: true, ...targetDraw } },
    ]);
    assert.deepEqual(alerts.map((a) => a.page), ["draw"]);

    // 2. 切到工作台设备 B（drawActive=false，HomePage 后注册监听）：隐藏画板返回 null 让位，只停设备 B
    calls.length = 0;
    alerts.length = 0;
    drawActive = false;
    offHome = onEmergencyStop(
      createPageEstopResponder(
        () => ({ jobId: "", target: targetHome }),
        async (ctx) => {
          const outcome = await stopPageTarget(sendStop, ctx);
          alerts.push({ page: "home", outcome });
          return outcome;
        },
      ),
      bus,
    );

    const onHome = await triggerTopbarEmergencyStop(getTargets, sendStop, notifyPage);
    await flushAsync();
    assert.equal(onHome.pageHandled, true);
    assert.deepEqual(calls, [
      { path: "/api/safe-action", data: { action: "emergency_stop", confirmed: true, ...targetHome } },
    ]);
    assert.deepEqual(alerts.map((a) => a.page), ["home"]);

    // 3. 画板隐藏且后端登记了后台作业时：全局通道仍停后台作业，且当前工作台设备 B 照常补发、不被隐藏画板截流
    calls.length = 0;
    alerts.length = 0;
    inFlight = [{ jobId: "wf-draw-bg", target: targetDraw }];
    backendJobs = [{ job_id: "wf-draw-bg", target: "127.0.0.1:2301", state: "running" }];
    const withBgJob = await triggerTopbarEmergencyStop(getTargets, sendStop, notifyPage);
    await flushAsync();
    assert.equal(withBgJob.kind, "sent");
    assert.equal(withBgJob.pageHandled, true);
    assert.deepEqual(calls, [
      { path: "/api/safe-action", data: { action: "emergency_stop", confirmed: true, job_id: "wf-draw-bg", ...targetDraw } },
      { path: "/api/safe-action", data: { action: "emergency_stop", confirmed: true, ...targetHome } },
    ]);
    assert.deepEqual(alerts.map((a) => a.page), ["home"]);

    // 4. 无页面急停的语音页：先由后端停已登记作业。登记消失时仍由画板按原目标补发。
    offHome();
    offHome = null;
    calls.length = 0;
    alerts.length = 0;
    const voiceWithBg = await triggerTopbarEmergencyStop(getTargets, sendStop, notifyPage);
    await flushAsync();
    assert.equal(voiceWithBg.kind, "sent");
    assert.equal(voiceWithBg.pageHandled, false);
    assert.deepEqual(calls, [
      { path: "/api/safe-action", data: { action: "emergency_stop", confirmed: true, job_id: "wf-draw-bg", ...targetDraw } },
    ]);
    assert.equal(alerts.length, 0);

    calls.length = 0;
    backendJobs = [];
    const voiceInFlight = await triggerTopbarEmergencyStop(getTargets, async () => assert.fail("无后台记录"), notifyPage);
    await flushAsync();
    assert.equal(voiceInFlight.kind, "none");
    assert.equal(voiceInFlight.pageHandled, true, "隐藏画板补发后顶栏知道已有响应");
    assert.deepEqual(calls, [
      { path: "/api/safe-action", data: { action: "emergency_stop", confirmed: true, job_id: "wf-draw-bg", ...targetDraw } },
    ]);
    assert.deepEqual(alerts.map((a) => a.page), ["draw"]);
    calls.length = 0;
    alerts.length = 0;
    inFlight = [];
    const voiceNoJob = await triggerTopbarEmergencyStop(getTargets, sendStop, notifyPage);
    await flushAsync();
    assert.equal(voiceNoJob.kind, "none");
    assert.equal(voiceNoJob.pageHandled, false);
    assert.deepEqual(
      calls,
      [{ path: "/api/safe-action", data: { action: "emergency_stop", confirmed: true } }],
      "隐藏画板不得在无目标页面下拦截并触发设备 A 急停；只告诉后端按过急停，不带任何设备地址",
    );

    // 5. 切回画板（drawActive=true）：画板恢复响应顶栏急停
    drawActive = true;
    calls.length = 0;
    const backToDraw = await triggerTopbarEmergencyStop(getTargets, sendStop, notifyPage);
    await flushAsync();
    assert.equal(backToDraw.pageHandled, true);
    assert.deepEqual(calls, [
      { path: "/api/safe-action", data: { action: "emergency_stop", confirmed: true, ...targetDraw } },
    ]);
    assert.deepEqual(alerts.map((a) => a.page), ["draw"]);
  } finally {
    offHome?.();
    offDraw();
  }
});

test("DrawPage 只停在途任务提交时的设备和按下时连着的设备，不用当前表单地址", () => {
  const drawSource = readPageSource("pages/DrawPage.jsx");
  const shellSource = readFileSync(new URL("../src/app/AppShell.jsx", import.meta.url), "utf8");
  assert.match(shellSource, /<DrawPage[^>]*\bactive=\{drawActive\}/);
  assert.match(drawSource, /drawEstopContexts\(\{ active, connectedTarget, inFlight: inFlightJobsRef\.current\.values\(\) \}\)/);
  assert.match(drawSource, /const inFlight = \{ jobId: workflowId, target: estopTargetArgs\(form\) \}/);
});

test("审批设备和当前页都收到急停，同一作业和同一设备只认领一次", async () => {
  for (const pageFirst of [true, false]) {
    const bus = new EventTarget();
    const calls = [];
    const sendStop = async (path, body) => {
      calls.push([path, body]);
      return { ok: true, data: { success: true, result: "0x18 已写出" } };
    };
    const approval = { jobId: "approved-a", target: estopTargetFromDescription("[2001:db8::1]:2301") };
    const pageTarget = estopTargetFromDescription("127.0.0.1:2302");
    const page = { target: pageTarget };
    assert.equal(isJobCoveringPageTarget({ job_id: approval.jobId, target: "[2001:db8::1]:2301", state: "running" },
      { jobId: approval.jobId, target: pageTarget }), false, "共同编号不能覆盖其他设备");
    const respond = (ctx) => onEmergencyStop(createPageEstopResponder(() => ctx, (data) => stopPageTarget(sendStop, data)), bus, { byTarget: true });
    if (pageFirst) respond(page);
    // 审批窗和 AI 预览窗即使都跟踪到同一作业，也只有第一个触发写出。
    for (const ctx of [approval, { jobId: approval.jobId }, { target: approval.target }]) {
      onEmergencyStop((detail) => {
        if (claimEstopContext(detail, ctx)) void stopPageTarget(sendStop, ctx);
        return false;
      }, bus, { byTarget: true });
    }
    if (!pageFirst) respond(page);
    assert.equal(requestEmergencyStop(bus), true);
    assert.deepEqual(calls.map(([path]) => path), ["/api/safe-action", "/api/safe-action"]);
    assert.deepEqual(calls.map(([, body]) => body.job_id || body.telnet_port).sort(), [2302, "approved-a"]);
  }
});

test("隐藏画板的 SD 作业脱离登记时，在语音页按原设备补发 0x18", async () => {
  const bus = new EventTarget();
  const calls = [];
  const target = estopTargetFromDescription("127.0.0.1:2301");
  const context = () => drawEstopContexts({ active: false, inFlight: [{ jobId: "sd-a", target }] });
  const respond = createPageEstopResponder(context, (ctx) => stopPageTarget(async (path, body) => {
    calls.push([path, body]);
    const ok = !body.job_id && body.telnet_port === 2301;
    return { ok, data: { success: ok } };
  }, ctx));
  onEmergencyStop(respond, bus);
  assert.equal(requestEmergencyStop(bus), true);
  await Promise.resolve();
  assert.deepEqual(calls, [
    ["/api/safe-action", { action: "emergency_stop", confirmed: true, job_id: "sd-a", ...target }],
    ["/api/safe-action", { action: "emergency_stop", confirmed: true, ...target }],
  ]);
});

test("换了新预览的隐藏画板仍认领旧作业，区分两个仅串口大小写不同的设备", () => {
  const oldTarget = estopTargetFromDescription("/dev/cu.Moss@115200");
  const nextTarget = estopTargetFromDescription("/dev/cu.moss@115200");
  const inFlight = new Map([["old", { jobId: "old", target: oldTarget }]]);
  const bus = new EventTarget();
  const calls = [];
  const respond = createPageEstopResponder(() => drawEstopContexts({
    active: false, connectedTarget: nextTarget, inFlight: inFlight.values(),
  }), (ctx) => calls.push(ctx));
  onEmergencyStop(respond, bus);
  assert.equal(requestEmergencyStop(bus), true);
  assert.deepEqual(calls, [{ jobId: "old", target: oldTarget }]);
  inFlight.set("new", { jobId: "new", target: nextTarget });
  calls.length = 0;
  requestEmergencyStop(bus);
  assert.deepEqual(calls.map(({ jobId }) => jobId), ["old", "new"]);
});

test("同一作业编号和两个明确目标时，各只向匹配的设备写出一次", async () => {
  for (const order of [[2301, 2302], [2302, 2301]]) {
    const bus = new EventTarget();
    const requests = [];
    const writes = [];
    const pending = [];
    for (const port of order) {
      const context = { jobId: "shared", target: estopTargetFromDescription(`127.0.0.1:${port}`) };
      onEmergencyStop(createPageEstopResponder(() => context, (params) => {
        pending.push(stopPageTarget(async (path, body) => {
          requests.push({ path, body });
          // 原任务在设备 B。带编号的请求指定其他设备时，后端拒绝写出。
          const ok = !body.job_id || body.telnet_port === 2302;
          if (ok) writes.push(body.telnet_port);
          return { ok, data: { success: ok } };
        }, params));
      }), bus, { byTarget: true });
    }
    assert.equal(requestEmergencyStop(bus), true);
    await Promise.all(pending);
    assert.deepEqual(writes.sort(), [2301, 2302]);
    assert.deepEqual(requests.filter(({ body }) => body.job_id).map(({ body }) => body.telnet_port), order);
    assert.ok(requests.every(({ path }) => path === "/api/safe-action"));
  }
});

test("确认发送的响应丢失时，画板继续轮询原任务并保留急停目标", () => {
  const source = readPageSource("pages/DrawPage.jsx");
  assert.match(source, /else if \(isLaunchResultUnsure\(res\)\) \{[^}]*startDrawJobPolling\(workflowId, inFlight\);/);
  assert.match(
    source,
    /if \(!inFlight\.stop\)\s*\{\s*inFlightJobsRef\.current\.delete\(workflowId\);\s*settleInFlight\(workflowId\);\s*\}/,
  );
});

test("后端已连接 target_key 解析急停参数与无任务页已连接兜底目标", () => {
  assert.deepEqual(estopTargetFromDescription("serial:COM3:115200"), {
    connection_mode: "serial",
    port: "COM3",
    baudrate: 115200,
  });
  assert.deepEqual(estopTargetFromDescription("serial:/dev/cu.usbserial-1410:115200"), {
    connection_mode: "serial",
    port: "/dev/cu.usbserial-1410",
    baudrate: 115200,
  });
  assert.deepEqual(estopTargetFromDescription("network:127.0.0.1:23"), {
    connection_mode: "network",
    host: "127.0.0.1",
    telnet_port: 23,
  });
  assert.deepEqual(estopTargetFromDescription("network:[::1]:2323"), {
    connection_mode: "network",
    host: "::1",
    telnet_port: 2323,
  });
  // 未连接时绝不猜设备；已连接时只认后端报告的 target_key
  assert.equal(connectedEstopTarget({ connected: false, targetKey: "network:127.0.0.1:23" }), null);
  assert.deepEqual(
    connectedEstopTarget({ connected: true, targetKey: "", liveStatus: { target_key: "serial:COM3:115200" } }),
    { connection_mode: "serial", port: "COM3", baudrate: 115200 },
  );
});

test("serial:: 空串口目标解析为 null，后端没报出可用地址时不改用表单", () => {
  assert.equal(estopTargetFromDescription("serial::115200"), null);
  assert.equal(estopTargetFromDescription("serial:"), null);
  assert.equal(estopTargetFromDescription("serial://:115200"), null);
  assert.equal(estopTargetFromDescription("serial:@115200"), null);
  assert.deepEqual(
    connectedEstopTarget({ connected: true, targetKey: "serial::115200", liveStatus: { target_key: "serial:COM3:115200" } }),
    { connection_mode: "serial", port: "COM3", baudrate: 115200 },
  );
  assert.equal(connectedEstopTarget({ connected: true, targetKey: "serial::115200" }), null);
});

test("急停不按表单地址补发：急停相关源码里不再出现表单兜底", () => {
  const dock = readFileSync(new URL("../src/components/JobProgressDock.jsx", import.meta.url), "utf8");
  assert.match(dock, /estopTargetFromDescription\(liveMachineStatus\?\.target_key\)/);
  assert.doesNotMatch(dock, /connectionForm/);
  for (const rel of ["pages/HomePage.jsx", "pages/DrawPage.jsx", "pages/TwinPage.jsx", "app/useGlobalEstop.js", "app/inFlightTargets.js", "components/JobProgressDock.jsx", "twinState.js"]) {
    const source = readFileSync(new URL(`../src/${rel}`, import.meta.url), "utf8");
    assert.ok(!/estopTargetArgs/.test(source), rel);
  }
});

test("正在刻的任务只按自己记下的设备停；没记下时只带任务编号", () => {
  const target = { connection_mode: "network", host: "192.0.2.10", telnet_port: 23 };
  assert.deepEqual(jobEstopContext(" wf-1 ", "192.0.2.10:23"), { jobId: "wf-1", target });
  assert.deepEqual(jobEstopContext("wf-1", ""), { jobId: "wf-1", target: null });
  assert.equal(jobEstopContext("", ""), null);
  assert.deepEqual(
    estopResultTargets([{ target }, { jobId: "wf-2", target: null }, {}]),
    ["tcp:192.0.2.10:23", "job:wf-2", ""],
  );
});

test("页面晚收到急停通知时，只发给按下那一刻连着的设备和在途设备，不发给后来才连上的", async () => {
  const targetA = estopTargetFromDescription("192.0.2.1:23");
  const targetJob = estopTargetFromDescription("192.0.2.9:23");
  for (const atPress of [targetA, null]) {
    const bus = new EventTarget();
    const sent = [];
    const sendStop = async (_path, body) => {
      sent.push(body);
      return { ok: true, data: { success: true, result: "0x18 已写出" } };
    };
    let live = { connected: Boolean(atPress), targetKey: "network:192.0.2.1:23" };
    const off = onEmergencyStop(
      createPageEstopResponder(
        ({ connectedTarget = connectedEstopTarget(live) }) =>
          drawEstopContexts({ active: true, connectedTarget, inFlight: [{ jobId: "wf-9", target: targetJob }] }),
        (context) => stopPageTarget(sendStop, context),
      ),
      bus,
      { byTarget: true },
    );
    let release;
    const pending = triggerTopbarEmergencyStop(
      () => new Promise((resolve) => { release = resolve; }),
      sendStop,
      (opts) => requestEmergencyStop(bus, opts),
      { connectedTarget: atPress, pageDeadlineMs: 5_000 },
    );
    await new Promise((resolve) => setTimeout(resolve, 0));
    live = { connected: true, targetKey: "network:192.0.2.2:23" };
    release({ ok: true, data: { success: true, result: { jobs: [] } } });
    await pending;
    off();
    const hosts = new Set(sent.map((body) => body.host));
    assert.equal(hosts.has("192.0.2.2"), false, `后来连上的 B 不得收到急停：${JSON.stringify(sent)}`);
    assert.equal(hosts.has("192.0.2.1"), Boolean(atPress));
    assert.ok(hosts.has("192.0.2.9"), "在途设备一台都不能漏");
  }
});

test("顶栏急停：页面接手的是在途任务的另一台设备时，顶栏仍向已连接设备补发 0x18（2026-12-11）", async () => {
  const bus = new EventTarget();
  const calls = [];
  const sendStop = async (path, data) => {
    calls.push(data);
    return { ok: true, data: { success: true, result: "0x18 已写出" } };
  };
  // 在途任务在 Wi-Fi 那台，实际连着的是串口
  const formTarget = estopTargetArgs({ connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23" });
  const connectedTarget = estopTargetFromDescription("serial:COM3:115200");
  const off = onEmergencyStop(
    createPageEstopResponder(() => ({ jobId: "", target: formTarget }), (context) => stopPageTarget(sendStop, context)),
    bus,
    { byTarget: true },
  );
  const outcome = await triggerTopbarEmergencyStop(
    async () => ({ ok: true, data: { success: true, result: { jobs: [] } } }),
    sendStop,
    (opts) => requestEmergencyStop(bus, opts),
    { connectedTarget },
  );
  off();
  assert.equal(outcome.kind, "none");
  assert.equal(outcome.pageHandled, true);
  assert.deepEqual(outcome.connectedFallback, { kind: "sent", message: "0x18 已写出" });
  assert.ok(calls.some((body) => body.connection_mode === "serial" && body.port === "COM3" && !body.job_id));
  assert.ok(calls.some((body) => body.connection_mode === "network" && body.host === "192.0.2.10"));
});

test("顶栏急停：页面已认领或后端已停下同一已连接设备时不重复补发；查询失败时照样补发", async () => {
  const connectedTarget = estopTargetFromDescription("serial:COM3:115200");
  const serialStop = { action: "emergency_stop", confirmed: true, connection_mode: "serial", port: "COM3", baudrate: 115200 };
  const sendCalls = [];
  const sendStop = async (path, data) => {
    sendCalls.push(data);
    return { ok: true, data: { success: true, result: "0x18 已写出" } };
  };
  // 页面认领了同一台设备
  const bus = new EventTarget();
  const off = onEmergencyStop(
    createPageEstopResponder(() => ({ jobId: "", target: connectedTarget }), () => {}),
    bus,
    { byTarget: true },
  );
  let outcome = await triggerTopbarEmergencyStop(
    async () => ({ ok: true, data: { success: true, result: { jobs: [] } } }),
    sendStop,
    (opts) => requestEmergencyStop(bus, opts),
    { connectedTarget },
  );
  off();
  assert.equal(outcome.connectedFallback, null, "页面认领后由页面报告，顶栏不再多报一份");
  assert.deepEqual(sendCalls, [serialStop], "按下时已直接发给连着的设备");

  // 后端登记的任务就在这台设备上：直发成功即停下，不再按任务编号重发
  sendCalls.length = 0;
  outcome = await triggerTopbarEmergencyStop(
    async () => ({ ok: true, data: { success: true, result: { jobs: [{ job_id: "wf-1", target: "serial:COM3:115200", state: "running" }] } } }),
    sendStop,
    () => false,
    { connectedTarget },
  );
  assert.equal(outcome.kind, "sent");
  assert.equal(outcome.connectedFallback, null);
  assert.deepEqual(sendCalls, [serialStop]);

  // 查询失败：不只提示，按已连接设备补发
  sendCalls.length = 0;
  outcome = await triggerTopbarEmergencyStop(
    async () => ({ ok: false, status: 0, data: { success: false } }),
    sendStop,
    () => false,
    { connectedTarget },
  );
  assert.equal(outcome.kind, "lookup_failed");
  assert.equal(outcome.connectedFallback.kind, "sent");
  assert.deepEqual(sendCalls, [serialStop]);
});

const NET_A = "192.0.2.10:23";
const connectedA = estopTargetFromDescription(NET_A);
const jobsReply = (...jobs) => async () => ({ ok: true, data: { success: true, result: { jobs } } });

test("顶栏急停：连着哪台就立刻发给哪台，不等任务查询", async () => {
  const sent = [];
  let releaseLookup;
  const pending = triggerTopbarEmergencyStop(
    () => new Promise((resolve) => { releaseLookup = resolve; }),
    async (path, data) => { sent.push(data); return { ok: true, data: { success: true, result: "0x18 已写出" } }; },
    () => false,
    { connectedTarget: connectedA, pageDeadlineMs: 5_000 },
  );
  await Promise.resolve();
  assert.deepEqual(sent, [{ action: "emergency_stop", confirmed: true, ...connectedA }], "查询还挂着，急停必须已经发出");
  await new Promise((resolve) => setTimeout(resolve, 0));
  releaseLookup({ ok: false, status: 0, data: { success: false } });
  const outcome = await pending;
  assert.equal(outcome.connectedFallback.kind, "sent");
  assert.equal(sent.length, 1);
});

test("顶栏急停：几条任务记录都在连着的这台上时不说“多个停止目标”；别的设备上还有任务才提示", async () => {
  const sent = [];
  const sendStop = async (path, data) => { sent.push(data); return { ok: true, data: { success: true, result: "0x18 已写出" } }; };
  const same = await triggerTopbarEmergencyStop(
    jobsReply({ job_id: "a", target: NET_A, state: "running" }, { job_id: "b", target: NET_A, state: "running" }),
    sendStop, () => false, { connectedTarget: connectedA },
  );
  assert.equal(same.kind, "sent");
  assert.equal(same.connectedFallback, null, "同一台只报一次");
  assert.equal(sent.length, 1);

  const mixed = await triggerTopbarEmergencyStop(
    jobsReply({ job_id: "a", target: NET_A, state: "running" }, { job_id: "b", target: "192.0.2.11:23", state: "running" }),
    sendStop, () => false, { connectedTarget: connectedA },
  );
  assert.equal(mixed.kind, "ambiguous");
  assert.deepEqual(mixed.jobs.map((job) => job.job_id), ["b"], "只提示没停到的那台");
  assert.equal(mixed.connectedFallback.kind, "sent");
});

test("顶栏急停：直发没成功时改按任务编号再试，任一成功即报已发送，都失败只报一次失败", async () => {
  for (const jobRouteOk of [true, false]) {
    const sent = [];
    const outcome = await triggerTopbarEmergencyStop(
      jobsReply({ job_id: "wf-1", target: NET_A, state: "unknown" }),
      async (path, data) => {
        sent.push(data);
        const ok = Boolean(data.job_id) && jobRouteOk;
        return { ok, data: { success: ok, result: ok ? "0x18 已写出" : "连接失败" } };
      },
      () => false,
      { connectedTarget: connectedA },
    );
    assert.deepEqual(sent.map((body) => body.job_id || ""), ["", "wf-1"]);
    assert.equal(outcome.kind, jobRouteOk ? "sent" : "failed");
    assert.equal(outcome.connectedFallback, null);
    assert.equal(outcome.untargeted, null);
  }
});

test("页面急停目标补上实际已连接设备，同一设备不重复；多目标结果任一失败按失败报告", () => {
  const formTarget = estopTargetArgs({ connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23" });
  const serialTarget = connectedEstopTarget({ connected: true, targetKey: "serial:COM3:115200" });
  assert.deepEqual(withConnectedEstopTarget({ jobId: "wf-1", target: formTarget }, serialTarget), [
    { jobId: "wf-1", target: formTarget },
    { target: { connection_mode: "serial", port: "COM3", baudrate: 115200 } },
  ]);
  assert.deepEqual(
    withConnectedEstopTarget({ jobId: "", target: formTarget }, connectedEstopTarget({ connected: true, targetKey: "network:192.0.2.10:23" })),
    [{ jobId: "", target: formTarget }],
  );
  // 未明确连接时绝不按表单以外的东西猜设备
  assert.deepEqual(withConnectedEstopTarget({ jobId: "", target: formTarget }, connectedEstopTarget({ connected: null, targetKey: "serial:COM3:115200" })), [
    { jobId: "", target: formTarget },
  ]);
  assert.deepEqual(mergePageEstopOutcomes([{ kind: "sent", message: "a" }, { kind: "failed", message: "b" }]), { kind: "failed", message: "a；b" });
  assert.deepEqual(mergePageEstopOutcomes([{ kind: "sent", message: "a" }]), { kind: "sent", message: "a" });
  for (const rel of ["pages/HomePage.jsx", "features/materials/useTestBurn.js", "pages/TwinPage.jsx"]) {
    const source = readFileSync(new URL(`../src/${rel}`, import.meta.url), "utf8");
    assert.match(source, /usePageEmergencyStop\(\s*\(\{ connectedTarget = connectedEstopTarget\([^)]*\) \}\) => withConnectedEstopTarget\(/, rel);
  }
  // DrawPage 可见时补上按下时连着的那台，隐藏时只向在途提交目标发急停而不抢占当前页
  assert.deepEqual(drawEstopContexts({ active: true, connectedTarget: serialTarget }), [{ target: serialTarget }]);
  assert.deepEqual(drawEstopContexts({ active: true, connectedTarget: null }), [], "没连着、没在刻就不猜设备");
  assert.deepEqual(drawEstopContexts({ active: false, connectedTarget: serialTarget }), []);
});

test("【安全】多设备急停失败与未知组合：页面/在途认领另一台时绝不吞掉失败或 lookup_failed，同一台不重复报", async () => {
  const { estopResultView } = await import("../src/app/useGlobalEstop.js");
  const targetA = estopTargetFromDescription("192.0.2.10:23");
  const targetB = estopTargetFromDescription("192.0.2.11:23");

  // 1. 连着 A、任务在 B，B 写出失败，页面认领了 A（pageHandled=true）：必须明确报告 B 没停住、请用实体急停
  {
    const bus = new EventTarget();
    const offPageA = onEmergencyStop(
      createPageEstopResponder(() => ({ jobId: "", target: targetA }), () => {}),
      bus,
      { byTarget: true },
    );
    try {
      const outcome = await triggerTopbarEmergencyStop(
        jobsReply({ job_id: "wf-b", target: "192.0.2.11:23", state: "running" }),
        async (_path, body) => {
          const isA = body.host === "192.0.2.10";
          return {
            ok: isA,
            data: { success: isA, result: isA ? "0x18 已写出到 A" : "写入超时" },
          };
        },
        (opts) => requestEmergencyStop(bus, opts),
        { connectedTarget: targetA },
      );
      assert.equal(outcome.kind, "failed");
      assert.equal(outcome.pageHandled, true);
      const dialogs = estopResultView(outcome);
      assert.equal(dialogs.length, 1, `必须弹出 B 失败提示，实际 ${JSON.stringify(dialogs)}`);
      assert.equal(outcome.outcomeTargetClaimed, false, "B 未被页面认领，绝不能被 pageHandled 吞掉");
      assert.equal(dialogs[0].tone, "error");
      assert.match(dialogs[0].message, /192\.0\.2\.11:23/, "必须明确说出是哪台设备没停住");
      assert.match(dialogs[0].message, /实体急停/);
    } finally {
      offPageA();
    }
  }

  // 2. 连着 A，A 的直发和按任务编号都失败，另一在途目标 B 成功：绝不丢掉 A 的失败
  {
    const bus = new EventTarget();
    const offInFlightB = onEmergencyStop(
      createPageEstopResponder(() => ({ jobId: "wf-b", target: targetB, consume: false }), () => {}),
      bus,
      { byTarget: true },
    );
    try {
      const outcome = await triggerTopbarEmergencyStop(
        jobsReply({ job_id: "wf-a", target: "192.0.2.10:23", state: "running" }),
        async (_path, body) => {
          const isB = body.host === "192.0.2.11";
          return {
            ok: isB,
            data: { success: isB, result: isB ? "0x18 已写出到 B" : "连接拒绝" },
          };
        },
        (opts) => requestEmergencyStop(bus, opts),
        { connectedTarget: targetA },
      );
      assert.equal(outcome.kind, "failed");
      assert.equal(outcome.pageHandled, true);
      assert.equal(outcome.outcomeTargetClaimed, false, "A 未被页面认领，绝不能丢掉 A 的失败");
      const dialogs = estopResultView(outcome);
      assert.equal(dialogs.length, 1, `必须弹出 A 失败提示，实际 ${JSON.stringify(dialogs)}`);
      assert.equal(dialogs[0].tone, "error");
      assert.match(dialogs[0].message, /192\.0\.2\.10:23/, "必须明确说出是 A 没停住");
      assert.match(dialogs[0].message, /实体急停/);
    } finally {
      offInFlightB();
    }
  }

  // 3. lookup_failed 且页面认领了 A（pageHandled=true）：必须明确说明其他设备的任务状态未知
  {
    const bus = new EventTarget();
    const offPageA = onEmergencyStop(
      createPageEstopResponder(() => ({ jobId: "", target: targetA }), () => {}),
      bus,
      { byTarget: true },
    );
    try {
      const outcome = await triggerTopbarEmergencyStop(
        async () => ({ ok: false, status: 500, data: { success: false } }),
        async () => ({ ok: true, data: { success: true, result: "0x18 已写出到 A" } }),
        (opts) => requestEmergencyStop(bus, opts),
        { connectedTarget: targetA },
      );
      assert.equal(outcome.kind, "lookup_failed");
      assert.equal(outcome.pageHandled, true);
      const dialogs = estopResultView(outcome);
      assert.equal(dialogs.length, 1, `lookup_failed 必须提示其他设备状态未知，实际 ${JSON.stringify(dialogs)}`);
      assert.match(dialogs[0].message, /其他设备的任务状态未知/);
      assert.match(dialogs[0].message, /实体急停/);
    } finally {
      offPageA();
    }
  }

  // 4. 同一台设备 A 失败但已被页面认领接手重试报告：顶栏不重复报同一台
  {
    const bus = new EventTarget();
    const offPageA = onEmergencyStop(
      createPageEstopResponder(() => ({ jobId: "wf-a", target: targetA }), () => {}),
      bus,
      { byTarget: true },
    );
    try {
      const outcome = await triggerTopbarEmergencyStop(
        jobsReply({ job_id: "wf-a", target: "192.0.2.10:23", state: "running" }),
        async () => ({ ok: false, data: { success: false, result: "连接拒绝" } }),
        (opts) => requestEmergencyStop(bus, opts),
        { connectedTarget: targetA },
      );
      assert.equal(outcome.kind, "failed");
      assert.equal(outcome.outcomeTargetClaimed, true, "同一台 A 已被页面认领");
      assert.deepEqual(estopResultView(outcome), [], "同一台已由页面接手报告，顶栏不重复报");
    } finally {
      offPageA();
    }
  }
});

test("B2 顶栏急停：连着 A 且 A 直发失败、同时别的设备 B 上也有任务记录时，必须先按任务编号给 A 补发再报告 B", async () => {
  const { estopResultView } = await import("../src/app/useGlobalEstop.js");
  const targetA = estopTargetFromDescription("192.0.2.10:23");

  // 1. A 直发失败，但按 job_id 补发 A 成功 -> 必须发出 job_id: "wf-a"，最终报 A 已补发 + 提示 B
  {
    const calls = [];
    const outcome = await triggerTopbarEmergencyStop(
      jobsReply(
        { job_id: "wf-a", target: "192.0.2.10:23", state: "running" },
        { job_id: "wf-b", target: "192.0.2.11:23", state: "unknown" },
      ),
      async (_path, body) => {
        calls.push(body);
        const ok = body.job_id === "wf-a";
        return { ok, data: { success: ok, result: ok ? "0x18 已经原任务通道写出" : "直连打开失败" } };
      },
      () => false,
      { connectedTarget: targetA },
    );
    assert.ok(
      calls.some((c) => c.job_id === "wf-a"),
      `B2：直发失败后即使 B 上有任务也必须按 wf-a 给 A 补发，实际 calls=${JSON.stringify(calls)}`,
    );
    assert.equal(outcome.kind, "ambiguous");
    assert.deepEqual(outcome.jobs.map((j) => j.job_id), ["wf-b"]);
    assert.equal(outcome.connectedFallback?.kind, "sent");
    const dialogs = estopResultView(outcome);
    assert.equal(dialogs.length, 1);
    assert.match(dialogs[0].message, /已向当前已连接设备补发急停 0x18/);
    assert.match(dialogs[0].message, /1 个可能仍在运行的任务/);
  }

  // 2. A 直发与按 job_id 补发都失败，且 B 上有任务 -> 先报 A 失败（含地址），再报 B 多个停止目标且绝不写“已补发急停 0x18”
  {
    const calls = [];
    const outcome = await triggerTopbarEmergencyStop(
      jobsReply(
        { job_id: "wf-a", target: "192.0.2.10:23", state: "running" },
        { job_id: "wf-b", target: "192.0.2.11:23", state: "running" },
      ),
      async (_path, body) => {
        calls.push(body);
        return { ok: false, data: { success: false, result: "连接被拒绝" } };
      },
      () => false,
      { connectedTarget: targetA },
    );
    assert.ok(calls.some((c) => c.job_id === "wf-a"), "B2：必须尝试按 job_id 给 A 补发");
    assert.equal(outcome.connectedFallback?.kind, "failed");
    const dialogs = estopResultView(outcome);
    assert.equal(dialogs.length, 2, `应同时报告 A 失败和 B 未知: ${JSON.stringify(dialogs)}`);
    assert.equal(dialogs[0].tone, "error");
    assert.match(dialogs[0].message, /192\.0\.2\.10:23/);
    assert.doesNotMatch(dialogs[1].message, /已.*补发急停 0x18/, "A7：未证实成功绝不能写已补发急停 0x18");
  }
});

test("A7 表驱动全组合矩阵：连着 A/没连 × 任务在 A/B/两台/没有/查询失败 × 成功/失败 × 页面认领与否（40 格每格断言最终显示）", async () => {
  const { estopResultView } = await import("../src/app/useGlobalEstop.js");
  const targetA = estopTargetFromDescription("192.0.2.10:23");

  const connectedModes = [
    { key: "connA", connectedTarget: targetA },
    { key: "noConn", connectedTarget: null },
  ];
  const jobModes = [
    { key: "jobA", getTargets: jobsReply({ job_id: "wf-a", target: "192.0.2.10:23", state: "running" }) },
    { key: "jobB", getTargets: jobsReply({ job_id: "wf-b", target: "192.0.2.11:23", state: "running" }) },
    {
      key: "bothAB",
      getTargets: jobsReply(
        { job_id: "wf-a", target: "192.0.2.10:23", state: "running" },
        { job_id: "wf-b", target: "192.0.2.11:23", state: "running" },
      ),
    },
    { key: "none", getTargets: jobsReply() },
    { key: "lookupFailed", getTargets: async () => ({ ok: false, status: 500, data: { success: false } }) },
  ];
  const sendModes = [
    { key: "ok", ok: true, msg: "0x18 已写出" },
    { key: "fail", ok: false, msg: "写入失败" },
  ];
  const pageModes = [
    { key: "noClaim", claimed: false },
    { key: "claimA", claimed: true },
  ];

  let checkedCells = 0;
  for (const conn of connectedModes) {
    for (const jm of jobModes) {
      for (const sm of sendModes) {
        for (const pm of pageModes) {
          checkedCells += 1;
          const label = `${conn.key} | ${jm.key} | ${sm.key} | ${pm.key}`;
          const bus = new EventTarget();
          const off = pm.claimed
            ? onEmergencyStop(
                createPageEstopResponder(() => ({ jobId: "", target: targetA }), () => {}),
                bus,
                { byTarget: true },
              )
            : () => {};
          try {
            const outcome = await triggerTopbarEmergencyStop(
              jm.getTargets,
              async () => ({ ok: sm.ok, data: { success: sm.ok, result: sm.msg } }),
              (opts) => requestEmergencyStop(bus, opts),
              { connectedTarget: conn.connectedTarget },
            );
            const late = outcome.untargeted ? await outcome.untargeted : undefined;
            const dialogs = estopResultView(outcome, late);
            const joined = dialogs.map((d) => `${d.title}:${d.tone}:${d.message}`).join("\n");

            // 全局铁律 1：任务查询失败时，最终弹窗一律包含“其他设备的任务状态未知”
            if (jm.key === "lookupFailed") {
              assert.ok(dialogs.length >= 1, `[${label}] lookupFailed 必须有弹窗`);
              assert.match(joined, /其他设备的任务状态未知/, `[${label}] 必须提示其他设备的任务状态未知: ${joined}`);
            }

            // 全局铁律 2：任何时候若发送失败（sm.key === "fail"），绝不能出现“已补发急停 0x18”或“已向当前已连接设备补发”
            if (sm.key === "fail") {
              assert.doesNotMatch(joined, /已.*补发急停 0x18/, `[${label}] 失败时不得谎称已补发: ${joined}`);
              assert.doesNotMatch(joined, /已按当前已连接设备补发/, `[${label}] 失败时不得谎称已补发: ${joined}`);
            }

            // 全局铁律 3：按单元格精确验证最终显示内容
            if (jm.key === "bothAB") {
              assert.ok(dialogs.length >= 1, `[${label}] bothAB 必须有提示`);
              assert.match(joined, /检测到 \d+ 个可能仍在运行的任务/, `[${label}] 必须提示检测到多个任务: ${joined}`);
              if (conn.key === "noConn" && !pm.claimed && sm.key === "ok") {
                assert.equal(dialogs[0].title, "已发送急停", `[${label}]: ${joined}`);
              } else {
                assert.match(joined, /多个停止目标/, `[${label}] 必须提示多个停止目标: ${joined}`);
              }
              const expectFallbackSent = conn.key === "connA" && !pm.claimed && sm.key === "ok";
              if (expectFallbackSent) {
                assert.match(joined, /已向当前已连接设备补发急停 0x18/, `[${label}]: ${joined}`);
              } else {
                assert.doesNotMatch(joined, /已.*补发急停 0x18/, `[${label}] 未证实补发成功不得写已补发: ${joined}`);
              }
              if (conn.key === "connA" && !pm.claimed && sm.key === "fail") {
                assert.match(joined, /192\.0\.2\.10:23/, `[${label}] 必须点名 A 失败: ${joined}`);
                assert.ok(dialogs.some((d) => d.tone === "error"), `[${label}]: ${joined}`);
              }
            } else if (jm.key === "jobB") {
              if (sm.key === "ok") {
                if (pm.claimed && conn.key === "noConn") {
                  // 页面认领了 A，但任务在 B 且 B 成功：由页面报 A；顶栏仅在未 pageHandled 时报 B，Wait: outcome.pageHandled=true
                  assert.equal(dialogs.length, 0, `[${label}]: ${joined}`);
                } else if (pm.claimed && conn.key === "connA") {
                  assert.equal(dialogs.length, 0, `[${label}]: ${joined}`);
                } else {
                  assert.equal(dialogs.length, 1, `[${label}]: ${joined}`);
                  assert.equal(dialogs[0].title, "已发送急停", `[${label}]: ${joined}`);
                  if (conn.key === "connA") {
                    assert.match(dialogs[0].message, /另已向当前已连接设备补发/, `[${label}]: ${joined}`);
                  }
                }
              } else {
                // B 失败绝不能被页面认领 A 吞掉
                assert.ok(dialogs.some((d) => d.tone === "error" && /192\.0\.2\.11:23/.test(d.message)), `[${label}] B 失败必须点名 B: ${joined}`);
                if (conn.key === "connA" && !pm.claimed) {
                  assert.ok(dialogs.some((d) => d.tone === "error" && /192\.0\.2\.10:23/.test(d.message)), `[${label}] A 也失败必须点名 A: ${joined}`);
                }
              }
            } else if (jm.key === "jobA") {
              if (sm.key === "ok") {
                // connA + jobA 成功时：页面不重复认领（stoppedJob 已覆盖 A），顶栏报告“已发送急停”
                assert.equal(dialogs.length, 1, `[${label}]: ${joined}`);
                assert.equal(dialogs[0].title, "已发送急停", `[${label}]: ${joined}`);
              } else {
                if (pm.claimed) {
                  // 同一台 A 已被页面认领接手重试报告
                  assert.equal(dialogs.length, 0, `[${label}]: ${joined}`);
                } else {
                  assert.equal(dialogs.length, 1, `[${label}]: ${joined}`);
                  assert.equal(dialogs[0].tone, "error", `[${label}]: ${joined}`);
                  assert.match(dialogs[0].message, /192\.0\.2\.10:23/, `[${label}]: ${joined}`);
                }
              }
            } else if (jm.key === "none") {
              if (pm.claimed) {
                assert.equal(dialogs.length, 0, `[${label}] 页面已认领 A 且无任务，由页面自行报告: ${joined}`);
              } else if (conn.key === "connA") {
                assert.equal(dialogs.length, 1, `[${label}]: ${joined}`);
                if (sm.key === "ok") {
                  assert.equal(dialogs[0].title, "已发送急停", `[${label}]: ${joined}`);
                } else {
                  assert.equal(dialogs[0].tone, "error", `[${label}]: ${joined}`);
                  assert.match(dialogs[0].message, /192\.0\.2\.10:23/, `[${label}]: ${joined}`);
                }
              } else {
                // 没连也没认领没任务 -> untargeted 补发结果
                assert.equal(dialogs.length, 1, `[${label}]: ${joined}`);
                if (sm.key === "ok") {
                  assert.equal(dialogs[0].title, "已发送急停", `[${label}]: ${joined}`);
                } else {
                  assert.equal(dialogs[0].tone, "error", `[${label}]: ${joined}`);
                  assert.match(dialogs[0].message, /实体急停/, `[${label}]: ${joined}`);
                }
              }
            } else if (jm.key === "lookupFailed") {
              if (conn.key === "connA" && !pm.claimed && sm.key === "fail") {
                assert.equal(dialogs.length, 2, `[${label}] 应同时报 A 失败和查询失败状态未知: ${joined}`);
                assert.equal(dialogs[0].tone, "error");
                assert.match(dialogs[0].message, /192\.0\.2\.10:23/);
                assert.match(dialogs[1].message, /其他设备的任务状态未知/);
              } else if (conn.key === "connA" && !pm.claimed && sm.key === "ok") {
                assert.equal(dialogs.length, 1, `[${label}]: ${joined}`);
                assert.match(dialogs[0].message, /其他设备的任务状态未知/);
                assert.match(dialogs[0].message, /已按当前已连接设备补发/);
              } else if (pm.claimed) {
                assert.equal(dialogs.length, 1, `[${label}]: ${joined}`);
                assert.match(dialogs[0].message, /其他设备的任务状态未知/);
              } else {
                // noConn + noClaim + lookupFailed -> untargeted
                assert.equal(dialogs.length, 1, `[${label}]: ${joined}`);
                assert.match(dialogs[0].message, /其他设备的任务状态未知/);
                if (sm.key === "fail") {
                  assert.equal(dialogs[0].tone, "error", `[${label}]: ${joined}`);
                }
              }
            }
          } finally {
            off();
          }
        }
      }
    }
  }
  assert.equal(checkedCells, 40, "表驱动矩阵必须覆盖全部 2×5×2×2 = 40 格");
});
