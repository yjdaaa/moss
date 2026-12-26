import assert from "node:assert/strict";
import test from "node:test";
import { ssrLoadModule } from "./_viteSsr.mjs";
import { createHookHost, flushTick, withMockBrowser } from "./_hookHost.mjs";

test.beforeEach(async () => {
  const monitor = await ssrLoadModule("/src/approvalJobMonitor.js");
  monitor.syncLaunchGeneration("a".repeat(32));
});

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

test("S3 真实行为核对：useEngraveSend 与 useTestBurn 发出前登记急停目标，拒绝/转审批/终态/确认未启动均自动结清", async () => {
  const [
    { inFlightContexts, clearInFlightTargets },
    { useEngraveSend },
    { useTestBurn },
    appDialog,
  ] = await Promise.all([
    ssrLoadModule("/src/app/inFlightTargets.js"),
    ssrLoadModule("/src/engrave/useEngraveSend.js"),
    ssrLoadModule("/src/features/materials/useTestBurn.js"),
    ssrLoadModule("/src/appDialog.js"),
  ]);

  const targetA = { connection_mode: "network", host: "192.0.2.10", telnet_port: 23 };
  await withMockBrowser({}, async () => {
    clearInFlightTargets();
    const unsub = appDialog.subscribe(() => {});

    // 1) useEngraveSend：提交前登记，拒绝/审批/终态各自结清；续雕同样先登记、终态结清
    const wf = {
      workflow_id: "wf-beh-1",
      status: "preview_ready",
      source_type: "text",
      input: { text: "MOSS", material: "椴木", thickness_mm: 3 },
      artifacts: { gcode_sha256: "a".repeat(64), gcode_file: "wf-beh-1.gcode", gcode_lines: 60 },
      confirmation_snapshot: { gcode_sha256: "a".repeat(64), gcode_file: "wf-beh-1.gcode" },
    };
    const wfRef = { current: wf };
    const staleRef = { current: false };
    const busyRef = { current: false };
    const connFormRef = {
      current: { connection_mode: "network", port: "", baudrate: "115200", network_host: "192.0.2.10", network_telnet_port: "23" },
    };
    const devConnRef = {
      current: { connectionMode: "network", serialPort: "", baudrate: 115200, networkHost: "192.0.2.10", telnetPort: 23 },
    };
    const connStatusRef = { current: { connected: true, targetKey: "network:192.0.2.10:23" } };

    let inFlightDuringPost = [];
    let sendResponse = { ok: false, status: 400, data: { success: false, result: "拒绝" } };
    let pollCb = null;

    const sendHost = createHookHost(() =>
      useEngraveSend({
        workflowRef: wfRef,
        previewStaleRef: staleRef,
        previewBusyRef: busyRef,
        currentWorkflowId: "wf-beh-1",
        currentSignature: "sig-1",
        previewStale: false,
        material: "椴木",
        thickness: "3",
        gcodeLineCount: 60,
        connectionFormRef: connFormRef,
        deviceConnectionRef: devConnRef,
        connectionStatusRef: connStatusRef,
        confirmStyle: "sheet",
        postJsonFn: async () => {
          inFlightDuringPost = inFlightContexts().map((x) => ({ jobId: x.jobId, target: x.target }));
          return sendResponse;
        },
        showAlertFn: async () => {},
        startJobPollingFn: (_req, onRes) => {
          pollCb = onRes;
          return () => {};
        },
      }),
    );

    try {
      sendHost.render({});
      // 1a) 同步拒绝：发出前已登记，被拒后立刻结清
      const pRej = sendHost.current().startSend();
      await flushTick(15);
      appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
      await pRej;
      assert.deepEqual(inFlightDuringPost, [{ jobId: "wf-beh-1", target: targetA }]);
      assert.deepEqual(inFlightContexts(), [], "confirm_send 被拒后必须结清登记");

      // 1b) 严格模式 202 转审批：发出前已登记，转审批后结清
      sendResponse = { ok: true, status: 202, data: { success: true, result: { status: "approval_required", approval_id: "ap-1" } } };
      const pAp = sendHost.current().startSend();
      await flushTick(15);
      appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
      await pAp;
      assert.deepEqual(inFlightDuringPost, [{ jobId: "wf-beh-1", target: targetA }]);
      assert.deepEqual(inFlightContexts(), [], "转桌面审批后必须结清登记");

      // 1c) 正常开刻 -> 轮询终态 completed 结清
      sendResponse = {
        ok: true,
        status: 200,
        data: { success: true, result: { workflow_id: "wf-beh-1", status: "sending", send_result: { running: true, lines_sent: 1, total_lines: 60, target: "192.0.2.10:23" } } },
      };
      const pRun = sendHost.current().startSend();
      await flushTick(15);
      appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
      await pRun;
      assert.deepEqual(inFlightContexts().map((x) => x.jobId), ["wf-beh-1"]);
      pollCb({ ok: true, status: 200, data: { success: true, result: { workflow_id: "wf-beh-1", status: "completed", send_result: { running: false, lines_sent: 60, total_lines: 60 } } } });
      await flushTick(10);
      assert.deepEqual(inFlightContexts(), [], "轮询终态 completed 后必须结清登记");

      // 2) useTestBurn：试刻提交前登记，被拒立即结清；成功发送后轮询终态结清
      let calInFlightDuringSend = [];
      let calSendResp = { ok: false, status: 400, data: { success: false, result: "预检失败" } };
      let calPollCb = null;
      const machine = {
        form: { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23", port: "", baudrate: "115200" },
        connectionMode: "network",
        networkHost: "192.0.2.10",
        telnetPort: 23,
        serialPort: "",
        baudrate: 115200,
        target: "192.0.2.10:23",
        targetKey: "network:192.0.2.10:23",
        connected: true,
        registeredMachine: null,
        limits: { x_travel_mm: 200, y_travel_mm: 200 },
        motionPayload: {},
        workAreaSig: "200x200",
        motionSig: "{}",
        fillSig: "fill",
      };
      const burnHost = createHookHost(() =>
        useTestBurn({
          machine,
          connectionStatus: { connected: true, targetKey: "network:192.0.2.10:23" },
          materials: { 椴木: { thicknesses: { 3: { engrave: { raster: { laser_max_power: 400, feed_rate: 1800, passes: 1 } } } } } },
          material: "椴木",
          thickness: "3",
          defaultTestType: "card",
          restoreActive: false,
          postJsonFn: async (url) => {
            if (url === "/api/material-lab/preview") {
              return {
                ok: true,
                status: 200,
                data: {
                  success: true,
                  result: {
                    calibration_id: "cal-beh-1",
                    material: "椴木",
                    thickness_mm: 3,
                    test_type: "card",
                    laser_mode: "engrave",
                    engraving_mode: "raster",
                    width_mm: 82,
                    height_mm: 86,
                    rows: 2,
                    columns: 2,
                    cell_count: 4,
                    power_min: 150,
                    power_max: 700,
                    speed_min: 600,
                    speed_max: 2400,
                    cells: [{ cell_number: 1, row: 1, column: 1, power: 200, speed: 600, passes: 1 }],
                  },
                },
              };
            }
            if (url === "/api/material-lab/send") {
              calInFlightDuringSend = inFlightContexts().map((x) => ({ jobId: x.jobId, target: x.target }));
              return calSendResp;
            }
            return { ok: true, status: 200, data: { success: true, result: {} } };
          },
          startJobPollingFn: (_req, onRes) => {
            calPollCb = onRes;
            return () => {};
          },
        }),
      );
      try {
        burnHost.render({});
        await flushTick(15);
        await burnHost.current().generate();
        await flushTick(15);

        const pCalRej = burnHost.current().confirmAndSend();
        await flushTick(15);
        appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
        await pCalRej;
        assert.deepEqual(calInFlightDuringSend, [{ jobId: "cal-beh-1", target: targetA }]);
        assert.deepEqual(inFlightContexts(), [], "试刻发送被拒后必须结清登记");

        calSendResp = {
          ok: true,
          status: 200,
          data: { success: true, result: { calibration_id: "cal-beh-1", status: "sending", send_result: { running: true, lines_sent: 0, total_lines: 50, target: "192.0.2.10:23" } } },
        };
        const pCalOk = burnHost.current().confirmAndSend();
        await flushTick(15);
        appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
        await pCalOk;
        assert.deepEqual(inFlightContexts(), [{ jobId: "cal-beh-1", target: targetA, consume: false }]);
        calPollCb({ ok: true, status: 200, data: { success: true, result: { calibration_id: "cal-beh-1", status: "cancelled", send_result: { running: false, lines_sent: 10, total_lines: 50 } } } });
        await flushTick(10);
        assert.deepEqual(inFlightContexts(), [], "试刻终态 cancelled 后必须结清登记");
      } finally {
        burnHost.unmount();
      }
    } finally {
      sendHost.unmount();
      appDialog.resetDialogs();
      unsub();
      clearInFlightTargets();
    }
  });
});
