import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { ssrLoadModule } from "./_viteSsr.mjs";
import { createHookHost, flushTick, withMockBrowser } from "./_hookHost.mjs";

test("S3【安全】对照：组件卸载后旧模式急停漏掉 SD 脱机设备，接入 inFlightTargets 后仍能精准停机", async () => {
  const [
    { trackInFlight, settleInFlight, clearInFlightTargets, useInFlightEstop },
    { usePageEmergencyStop },
    { triggerTopbarEmergencyStop },
    { requestEmergencyStop },
  ] = await Promise.all([
    ssrLoadModule("/src/app/inFlightTargets.js"),
    ssrLoadModule("/src/usePageEstop.js"),
    ssrLoadModule("/src/globalEstop.js"),
    ssrLoadModule("/src/estopBus.js"),
  ]);

  const sdTarget = { connection_mode: "network", host: "192.168.4.1", telnet_port: 23 };

  // 1. 对照（旧模式）：只有提交组件自己注册 usePageEmergencyStop，组件卸载后顶栏急停拿不到原目标
  await withMockBrowser({}, async ({ win }) => {
    clearInFlightTargets();
    const oldSubmitter = createHookHost(() => {
      usePageEmergencyStop(() => [{ jobId: "sd-offline-1", target: sdTarget }], () => {});
    });
    oldSubmitter.render({});
    // 弹层关闭 / 切页导致提交组件卸载
    oldSubmitter.unmount();

    const oldSent = [];
    const oldOutcome = await triggerTopbarEmergencyStop(
      async () => ({ ok: true, data: { success: true, result: { jobs: [] } } }),
      async (_path, body) => {
        oldSent.push(body);
        return { ok: false, data: { success: false, result: "no target" } };
      },
      (opts) => requestEmergencyStop(win, opts),
      { connectedTarget: null },
    );
    if (oldOutcome.untargeted) await oldOutcome.untargeted;
    assert.equal(
      oldSent.some((b) => b.host === "192.168.4.1" && b.telnet_port === 23),
      false,
      "对照组：仅靠组件本地急停监听时，卸载后确实拿不到原设备目标",
    );
  });

  // 2. 新机制（S3）：App 级挂一次 useInFlightEstop，提交者登记到 inFlightTargets 后卸载，
  //    即便后端 stop-targets 为空（SD 卡脱机加工脱离活动表）且未连接任何设备，按急停仍会先按 job_id 再回退按 target 写出 0x18
  await withMockBrowser({}, async ({ win }) => {
    clearInFlightTargets();
    const prevFetch = globalThis.fetch;
    const estopBodies = [];
    globalThis.fetch = async (_url, init) => {
      const body = init?.body ? JSON.parse(init.body) : {};
      estopBodies.push(body);
      // 模拟 SD 脱机已脱离后端活动表：带 job_id 的第一次失败，回退按裸 target 写出 0x18 成功
      const ok = !body.job_id && body.host === "192.168.4.1" && body.telnet_port === 23;
      return new Response(
        JSON.stringify({ success: ok, result: ok ? "0x18 已写出到 SD 脱机控制器" : "job not found" }),
        { status: ok ? 200 : 404 },
      );
    };

    const reported = [];
    const appHost = createHookHost(() =>
      useInFlightEstop({
        report: (outcome, run) => reported.push({ outcome, run }),
      }),
    );
    const submitter = createHookHost(() => {
      usePageEmergencyStop(() => [{ jobId: "sd-offline-1", target: sdTarget }], () => {});
    });

    try {
      appHost.render({});
      submitter.render({});
      // 提交时登记在途目标
      trackInFlight("sd-offline-1", sdTarget);
      // 弹层/工作台立刻卸载
      submitter.unmount();

      const outcome = await triggerTopbarEmergencyStop(
        async () => ({ ok: true, data: { success: true, result: { jobs: [] } } }),
        async (_path, body) => ({ ok: false, data: { success: false, result: JSON.stringify(body) } }),
        (opts) => requestEmergencyStop(win, opts),
        { connectedTarget: null },
      );
      await flushTick(30);

      assert.equal(outcome.pageHandled, true, "App 级在途兜底必须认领已卸载提交者的设备");
      assert.equal(outcome.untargeted, null, "已精准认领设备时不再退回盲发 untargeted");
      assert.deepEqual(estopBodies, [
        { action: "emergency_stop", confirmed: true, job_id: "sd-offline-1", ...sdTarget },
        { action: "emergency_stop", confirmed: true, ...sdTarget },
      ]);
      assert.equal(reported.length, 1);
      assert.equal(reported[0].outcome.kind, "sent");

      // 任务终态结清后，再次急停不再向已结清的旧机器补发
      estopBodies.length = 0;
      settleInFlight("sd-offline-1");
      const afterSettle = await triggerTopbarEmergencyStop(
        async () => ({ ok: true, data: { success: true, result: { jobs: [] } } }),
        async () => ({ ok: false, data: { success: false } }),
        (opts) => requestEmergencyStop(win, opts),
        { connectedTarget: null },
      );
      if (afterSettle.untargeted) await afterSettle.untargeted;
      await flushTick(20);
      assert.equal(estopBodies.length, 0, "settleInFlight 后不得再向已结清机器发急停");
    } finally {
      appHost.unmount();
      clearInFlightTargets();
      globalThis.fetch = prevFetch;
    }
  });
});

test("S3【安全】：inFlightContexts consume:false 不抢占当前可见页面的另一台设备，同设备只写一次，且 appEstopContexts 合并弹层与已连接目标", async () => {
  const [
    { trackInFlight, clearInFlightTargets, inFlightContexts, appEstopContexts },
    { createPageEstopResponder },
    { onEmergencyStop, requestEmergencyStop },
  ] = await Promise.all([
    ssrLoadModule("/src/app/inFlightTargets.js"),
    ssrLoadModule("/src/globalEstop.js"),
    ssrLoadModule("/src/estopBus.js"),
  ]);

  clearInFlightTargets();
  try {
    const targetA = { connection_mode: "network", host: "10.0.1.1", telnet_port: 23 };
    const targetB = { connection_mode: "serial", port: "COM5", baudrate: 115200 };
    trackInFlight("wf-a", targetA);
    // 同一 jobId 再传 null 目标不覆盖已有有效目标
    trackInFlight("wf-a", null);
    assert.deepEqual(inFlightContexts(), [{ jobId: "wf-a", target: targetA, consume: false }]);

    // 1. App 级认领 targetA（consume: false），当前可见页面同时认领 targetB，互不抢占
    const bus = new EventTarget();
    const calls = [];
    const offApp = onEmergencyStop(
      createPageEstopResponder(() => inFlightContexts(), (ctx) => calls.push(["app", ctx])),
      bus,
      { byTarget: true },
    );
    const offPage = onEmergencyStop(
      createPageEstopResponder(() => [{ jobId: "wf-b", target: targetB }, { jobId: "wf-a", target: targetA }], (ctx) =>
        calls.push(["page", ctx]),
      ),
      bus,
      { byTarget: true },
    );
    try {
      assert.equal(requestEmergencyStop(bus), true);
      // targetA 被 app 认领一次，targetB 被 page 认领一次，同一 targetA 绝不重复写出
      assert.equal(calls.length, 2);
      assert.deepEqual(calls.map(([, c]) => c.jobId).sort(), ["wf-a", "wf-b"]);
    } finally {
      offApp();
      offPage();
    }

    // 2. appEstopContexts 组合：在途目标 + 当前弹层目标 + 实际已连接设备（去重）
    const combined = appEstopContexts({
      overlayContext: { jobId: "wf-overlay", target: targetB },
      connectionStatus: { connected: true, targetKey: "network:10.0.1.99:23" },
    });
    assert.deepEqual(combined, [
      { jobId: "wf-a", target: targetA, consume: false },
      { jobId: "wf-overlay", target: targetB },
      { target: { connection_mode: "network", host: "10.0.1.99", telnet_port: 23 } },
    ]);
  } finally {
    clearInFlightTargets();
  }
});

test("S3 接线核对：DrawPage 与 HomePage（经 useEngraveSend）在提交/续雕均登记 trackInFlight 并在终态 settleInFlight", () => {
  const drawSrc = readFileSync(new URL("../src/pages/DrawPage.jsx", import.meta.url), "utf8");
  const homeSrc = readFileSync(new URL("../src/pages/HomePage.jsx", import.meta.url), "utf8");
  const shellSrc = readFileSync(new URL("../src/app/AppShell.jsx", import.meta.url), "utf8");
  const engraveSendSrc = readFileSync(new URL("../src/engrave/useEngraveSend.js", import.meta.url), "utf8");

  assert.match(shellSrc, /useInFlightEstop\(/, "AppShell.jsx 应挂载 App 级在途急停兜底");
  assert.ok((drawSrc.match(/trackInFlight\(/g) || []).length >= 4, "DrawPage 提交、续雕、审批接管与活动作业接管均须登记");
  assert.ok((drawSrc.match(/settleInFlight\(/g) || []).length >= 4, "DrawPage 终态、审批过期与同步被拒须结清");
  assert.match(homeSrc, /useEngraveSend\(/, "HomePage 须经 useEngraveSend 提交与续雕");
  assert.ok((engraveSendSrc.match(/trackInFlightRef\.current\(/g) || []).length >= 2, "useEngraveSend 开刻与续雕提交须登记");
  assert.ok((engraveSendSrc.match(/settleInFlightRef\.current\(/g) || []).length >= 3, "useEngraveSend 拒绝、转审批与轮询终态须结清");
});
