import assert from "node:assert/strict";
import test from "node:test";
import { createHookHost, flushTick, withMockBrowser } from "./_hookHost.mjs";
import { ssrLoadModule } from "./_viteSsr.mjs";

const { useEngraveDraft } = await ssrLoadModule("/src/engrave/useEngraveDraft.js");
const { useEngravePreview, shouldRetryWithoutReplaceDraft } = await ssrLoadModule("/src/engrave/useEngravePreview.js");
const { useEngraveFraming } = await ssrLoadModule("/src/engrave/useEngraveFraming.js");
const { useEngraveSend } = await ssrLoadModule("/src/engrave/useEngraveSend.js");
const { useLiveOverride } = await ssrLoadModule("/src/engrave/useLiveOverride.js");
const { useEngraveFeedback } = await ssrLoadModule("/src/engrave/useEngraveFeedback.js");
const { useRecentWorks, filterEngravedWorks } = await ssrLoadModule("/src/engrave/useRecentWorks.js");
const { useGcodeExport } = await ssrLoadModule("/src/engrave/useGcodeExport.js");
const {
  buildMakeConfirmDialogOptions,
  buildMakeFramingDialogOptions,
  photoCenterOverscanNote,
} = await ssrLoadModule("/src/engrave/makeConfirmPrompt.js");

const appDialog = await ssrLoadModule("/src/ui/appDialog.js");
const estopBus = await ssrLoadModule("/src/shared/job/estopBus.js");
const { clearControllerOverridesForTest } = await ssrLoadModule("/src/shared/engrave/workbenchParams.js");

function fakeCalibration(overrides = {}) {
  let fill = {
    grouping: "all",
    angleDeg: 0,
    crossHatch: false,
    bidirectional: true,
    overscanAuto: true,
    overscanMm: 0,
    accelerationMmS2: "",
    scanOffsetMm: 0,
    scanOffsetTable: [],
    preferCorners: true,
    removeOverlaps: true,
    kerfMm: 0,
    tabMode: "off",
    tabCount: 2,
    tabSpacingMm: 50,
    tabWidthMm: 0.5,
    tabsSkipInner: true,
    leadInMm: 0,
    leadOutMm: 0,
    leadAngleDeg: 90,
    overcutMm: 0,
  };
  return {
    fillSettings: fill,
    setFillSettings: (next) => {
      fill = typeof next === "function" ? next(fill) : next;
    },
    updateFillSettings: (next) => {
      fill = next;
    },
    materialLayer: null,
    materialApplied: [],
    applyRecommendationLayer: () => {},
    clearRecommendationLayer: () => {},
    saveLayerOptionsToMaterial: async () => {},
    maxWidthMm: 200,
    maxHeightMm: 200,
    canEditProfiles: true,
    motionPayload: {},
    framingShape: "box",
    handleFramingShapeChange: () => {},
    ...overrides,
  };
}

function fakeAssets(overrides = {}) {
  return {
    materials: [
      { name: "椴木", thicknesses: [3, 5], surface: false },
      { name: "阳极氧化铝", thicknesses: [], surface: true },
    ],
    availableThicknesses: [3, 5],
    surfaceOnlyMaterial: false,
    textStyleEffective: "outline",
    powerPercent: 42,
    recommendedFeedRate: 1800,
    recommendedPasses: 1,
    recommendedPixelSizeMm: 0.1,
    hasRecommendation: true,
    paramSource: { kind: "library" },
    recommendedMidtoneGamma: null,
    connectedMachine: null,
    bumpRecRefresh: () => {},
    loadMaterials: async () => {},
    mcpStatus: null,
    previewUrl: "",
    gcodeText: "",
    gcodeLineCount: 120,
    gcodeLoading: false,
    ensureGcodeText: async () => "G21\nG90\nM5 S0\n",
    timeEstimate: { estimated_seconds: 164, estimated_minutes: 2.7 },
    dimensions: { width: 36, height: 12, originNote: "开刻前把激光头移到木牌中心" },
    fitNote: "",
    fillNote: "",
    routeNote: "",
    hydrateGeneratedWorkflowAssets: async () => {},
    hydrateDerivedWorkflowAssets: async () => {},
    ...overrides,
  };
}

function sampleWorkflow(id = "wf-1", extra = {}) {
  return {
    workflow_id: id,
    status: "preview_ready",
    source_type: "text",
    draft: true,
    confirmation_snapshot: { gcode_sha256: "a".repeat(64) },
    artifacts: {
      gcode_file: `${id}.gcode`,
      gcode_sha256: "a".repeat(64),
      gcode_lines: 120,
      image_file: `${id}.png`,
      width_mm: 36,
      height_mm: 12,
      origin: "center",
      origin_note: "开刻前把激光头移到木牌中心",
      frame_mm: { min_x: -18, max_x: 18, min_y: -6, max_y: 6 },
      actual_params: { laser_max_power: 420, power_scale: 1000, feed_rate: 1800, passes: 1 },
      time_estimate: { estimated_seconds: 164, estimated_minutes: 2.7 },
      ...(extra.artifacts || {}),
    },
    ...extra,
  };
}

test.beforeEach(async () => {
  const monitor = await ssrLoadModule("/src/shared/job/approvalJobMonitor.js");
  monitor.syncLaunchGeneration("a".repeat(32));
});

test("useEngraveDraft：无无限重渲染、屏蔽表面通用切下外框、回填关闭自定义并作废在途上传、卸载回收 blob URL", async () => {
  const revoked = [];
  const origRevoke = URL.revokeObjectURL;
  URL.revokeObjectURL = (u) => revoked.push(u);
  try {
    await withMockBrowser({}, async ({ storage }) => {
      storage.setItem("laser-forge-thick", "surface");
      const cal = fakeCalibration();
      const assets = fakeAssets({ surfaceOnlyMaterial: true });

      const host = createHookHost((props) =>
        useEngraveDraft({
          // 故意每次渲染传入全新对象，验证不会无限重渲染
          connectionTarget: {
            connection_mode: "network",
            port: "",
            baudrate: "115200",
            network_host: props.host || "192.0.2.10",
            network_telnet_port: "23",
          },
          calibrationOverride: cal,
          assetsOverride: assets,
        }),
      );
      try {
        host.render({ host: "192.0.2.10" });
        await flushTick(15);
        assert.equal(host.current().selectedThickness, "3", "surface 厚度应规整为默认数值厚度 3");

        // 表面通用材质必须屏蔽 cutBorder
        host.current().setTextBorder({ shape: "rect", double: true, cutBorder: true, boardWidthMm: "60", boardHeightMm: "30" });
        await flushTick(10);
        assert.equal(host.current().canCutBorder, false);
        assert.equal(host.current().effectiveTextBorder.cutBorder, false);

        // blob 缩略图替换与卸载时回收
        host.current().setUploadedImageThumb("blob:thumb-1");
        await flushTick(10);
        host.current().setUploadedImageThumb("blob:thumb-2");
        await flushTick(10);
        assert.deepEqual(revoked, ["blob:thumb-1"]);

        // 回填普通任务关闭自定义参数并递增上传序号
        host.current().setCustomParams(true);
        const seqBefore = host.current().imageUploadSeqRef.current;
        await flushTick(5);
        host.current().recallFromWorkflow(
          { tool: "image", imagePath: "uploads/a.png", imageName: "a.png", material: "椴木", thickness: "5" },
          { workflow_id: "wf-old", source_type: "image", input: { image_file: "uploads/a.png" } },
        );
        await flushTick(10);
        assert.equal(host.current().customParams, false, "无自定义参数的回填必须显式关闭 customParams");
        assert.equal(host.current().imageUploadSeqRef.current, seqBefore + 1, "回填图片必须递增上传序号作废迟到上传");
        assert.ok(host.renderCount() < 20, `渲染次数应受控，实际 ${host.renderCount()}`);
      } finally {
        host.unmount();
      }
      assert.ok(revoked.includes("blob:thumb-2"), "卸载时应回收最后的 blob 缩略图");
    });

    // 独立 storagePrefix 与旧工作台 laser-forge-* 本地草稿键互不覆盖
    await withMockBrowser({}, async ({ storage }) => {
      storage.setItem("laser-forge-text", "旧工作台文字");
      storage.setItem("laser-forge-mat", "椴木");
      storage.setItem("laser-forge-thick", "3");
      const cal = fakeCalibration();
      const assets = fakeAssets();
      const host = createHookHost(() =>
        useEngraveDraft({
          persist: true,
          storagePrefix: "moss-make-v3",
          calibrationOverride: cal,
          assetsOverride: assets,
        }),
      );
      try {
        host.render({});
        await flushTick(15);
        assert.equal(host.current().selectedMaterial, "椴木", "首次挂载可只读继承已选材料");
        host.current().setTextContent("新弹层文字");
        host.current().setSelectedMaterial("阳极氧化铝");
        await flushTick(15);
        assert.equal(storage.getItem("moss-make-v3-text"), "新弹层文字");
        assert.equal(storage.getItem("moss-make-v3-mat"), "阳极氧化铝");
        assert.equal(storage.getItem("laser-forge-text"), "旧工作台文字", "新弹层绝不能覆盖旧工作台文本草稿键");
        assert.equal(storage.getItem("laser-forge-mat"), "椴木", "新弹层绝不能覆盖旧工作台材料草稿键");
      } finally {
        host.unmount();
      }
    });
  } finally {
    URL.revokeObjectURL = origRevoke;
  }
});

test("useEngravePreview：自动草稿预览 500ms 防抖、更新期间禁发、晚到旧响应丢弃、404/409 重建与 device_busy 不重试", async () => {
  assert.equal(shouldRetryWithoutReplaceDraft({ ok: false, status: 404, data: { detail: { error_code: "draft_not_found" } } }), true);
  assert.equal(shouldRetryWithoutReplaceDraft({ ok: false, status: 409, data: { detail: { error_code: "workflow_id_conflict" } } }), true);
  assert.equal(shouldRetryWithoutReplaceDraft({ ok: false, status: 409, data: { detail: { error_code: "device_busy" } } }), false);

  await withMockBrowser({}, async () => {
    const calls = [];
    const resolvers = [];
    const postJsonFn = (url, body, opts) => {
      calls.push({ url, body, aborted: () => Boolean(opts?.signal?.aborted) });
      return new Promise((resolve) => {
        resolvers.push(resolve);
      });
    };

    const cal = fakeCalibration();
    const assets = fakeAssets();
    const makeDraft = (text) => ({
      activeTool: "text",
      textContent: text,
      fontSizeMm: 12,
      effectiveTextBorder: { shape: "none", double: false, cutBorder: false, boardWidthMm: "", boardHeightMm: "" },
      canCutBorder: true,
      textStyleEffective: "outline",
      textOrigin: "center",
      engraveRoute: "vector",
      uploadedImagePath: "",
      imageWidthMm: "",
      imageHeightMm: "",
      imageEngravingMode: "raster",
      imageMode: "auto",
      imageExtras: {},
      midtoneTouched: false,
      uploadedGcodePath: "",
      selectedMaterial: "椴木",
      selectedThickness: "3",
      customParams: false,
      customPower: "50",
      customFeed: "1200",
      customPasses: "1",
      calibration: cal,
      assets,
      currentSignature: `sig:${text}`,
      signatureInputsRef: { current: { activeTool: "text", textContent: text } },
      hasDraftContent: Boolean(text.trim()),
      setCustomParams: () => {},
      setCustomPower: () => {},
      setCustomFeed: () => {},
      setCustomPasses: () => {},
    });

    const host = createHookHost((props) =>
      useEngravePreview({
        draft: props.draft,
        deviceConnection: { connectionMode: "network", serialPort: "", baudrate: 115200, networkHost: "192.0.2.10", telnetPort: 23 },
        autoPreview: { enabled: true, debounceMs: 30, useDraft: true },
        postJsonFn,
        showAlertFn: async () => {},
      }),
    );

    try {
      // 1) 初次渲染：进入防抖 pending，此时 canActOnPreview 为 false
      host.render({ draft: makeDraft("A") });
      await flushTick(10);
      assert.equal(host.current().previewStatus, "pending");
      assert.equal(host.current().canActOnPreview, false, "防抖期间必须禁用操作按钮");

      // 等待防抖触发第 1 次草稿请求
      await flushTick(45);
      assert.equal(calls.length, 1);
      assert.equal(calls[0].body.draft, true);
      assert.equal(calls[0].body.replace_draft_id, undefined);
      assert.equal(host.current().previewStatus, "updating");
      assert.equal(host.current().canActOnPreview, false, "更新中必须禁用操作按钮");

      // 在第 1 次请求未返回前改字为 "B"：第 1 次请求被中止，触发第 2 次请求
      host.render({ draft: makeDraft("B") });
      await flushTick(50);
      assert.equal(calls[0].aborted(), true, "输入变化后旧请求应收到中止信号");
      assert.equal(calls.length, 2);
      assert.equal(calls[1].body.text, "B");

      // 第 2 次响应先回来 -> 落地 B
      resolvers[1]({ ok: true, status: 200, data: { success: true, result: sampleWorkflow("wf-B") } });
      await flushTick(15);
      assert.equal(host.current().workflow?.workflow_id, "wf-B");
      assert.equal(host.current().canActOnPreview, true);

      // 第 1 次旧响应晚到 -> 必须被丢弃，绝不覆盖 wf-B
      resolvers[0]({ ok: true, status: 200, data: { success: true, result: sampleWorkflow("wf-A-late") } });
      await flushTick(15);
      assert.equal(host.current().workflow?.workflow_id, "wf-B", "晚到旧响应绝不能覆盖新预览");

      // 2) 再改成 "C"：携带 replace_draft_id="wf-B"，模拟 404 draft_not_found 自动丢旧草稿号重建
      host.render({ draft: makeDraft("C") });
      await flushTick(50);
      assert.equal(calls.length, 3);
      assert.equal(calls[2].body.replace_draft_id, "wf-B");
      resolvers[2]({ ok: false, status: 404, data: { success: false, detail: { error_code: "draft_not_found" }, result: "草稿不存在" } });
      await flushTick(15);
      assert.equal(calls.length, 4, "404 draft_not_found 应丢弃旧草稿号重建一次");
      assert.equal(calls[3].body.draft, true);
      assert.equal(calls[3].body.replace_draft_id, undefined);
      resolvers[3]({ ok: true, status: 200, data: { success: true, result: sampleWorkflow("wf-C") } });
      await flushTick(15);
      assert.equal(host.current().workflow?.workflow_id, "wf-C");

      // 3) 改成 "D"：模拟 409 device_busy -> 严禁重试，报错停在 error 态
      host.render({ draft: makeDraft("D") });
      await flushTick(50);
      assert.equal(calls.length, 5);
      resolvers[4]({ ok: false, status: 409, data: { success: false, detail: { error_code: "device_busy" }, result: "设备正忙" } });
      await flushTick(15);
      assert.equal(calls.length, 5, "409 device_busy 绝不能自动重试");
      assert.equal(host.current().previewStatus, "error");
      assert.match(host.current().previewError, /设备正忙/);
      assert.equal(host.current().canActOnPreview, false);

      // 4) 从刚落地的 "C" 改成 "E"（在途）后迅速改回 "C"：中止 "E"、复位 busy 并恢复 fresh，晚到 "E" 不覆盖 "C"
      host.render({ draft: makeDraft("C") });
      await flushTick(15);
      assert.equal(host.current().previewStatus, "fresh");
      host.render({ draft: makeDraft("E") });
      await flushTick(50);
      assert.equal(calls.length, 6);
      assert.equal(host.current().busy, true);
      host.render({ draft: makeDraft("C") });
      await flushTick(15);
      assert.equal(calls[5].aborted(), true, "改回原签名必须中止在途请求");
      assert.equal(host.current().busy, false, "改回原签名后 busy 必须复位");
      assert.equal(host.current().previewStatus, "fresh");
      resolvers[5]({ ok: true, status: 200, data: { success: true, result: sampleWorkflow("wf-E-late") } });
      await flushTick(15);
      assert.equal(host.current().workflow?.workflow_id, "wf-C", "晚到的 E 响应绝不能覆盖已恢复的 C");
    } finally {
      host.unmount();
    }
  });
});

test("useEngraveFraming：固定不出光、无边框数据拒走、确认框开着预览变则确认作废、确认后复查目标变化", async () => {
  await withMockBrowser({}, async () => {
    const posts = [];
    const alerts = [];
    const wfRef = { current: sampleWorkflow("wf-f1") };
    const staleRef = { current: false };
    const busyRef = { current: false };
    const connFormRef = {
      current: { connection_mode: "network", port: "", baudrate: "115200", network_host: "192.0.2.10", network_telnet_port: "23" },
    };
    const connStatusRef = { current: { connected: true, targetKey: "network:192.0.2.10:23" } };

    const unsub = appDialog.subscribe(() => {});
    const host = createHookHost((props) =>
      useEngraveFraming({
        workflowRef: wfRef,
        previewStaleRef: staleRef,
        previewBusyRef: busyRef,
        currentWorkflowId: props.wfId,
        currentSignature: props.sig,
        previewStale: props.stale,
        connectionFormRef: connFormRef,
        connectionStatusRef: connStatusRef,
        confirmStyle: "sheet",
        postJsonFn: async (url, body) => {
          posts.push({ url, body });
          return { ok: true, status: 200, data: { success: true, result: { ok: true } } };
        },
        showAlertFn: async (msg) => {
          alerts.push(msg);
        },
      }),
    );

    try {
      host.render({ wfId: "wf-f1", sig: "s1", stale: false });

      // 1) 无 frame_mm 的外部 G-code 不给走边框
      wfRef.current = sampleWorkflow("wf-gcode", { artifacts: { frame_mm: null } });
      await host.current().runFraming();
      assert.equal(posts.length, 0);
      assert.ok(alerts.some((m) => m.includes("边框")));

      // 2) 确认框开着时预览变了 -> 确认自动作废，零请求
      wfRef.current = sampleWorkflow("wf-f1");
      const p1 = host.current().runFraming();
      await flushTick(10);
      assert.ok(appDialog.getCurrentDialog(), "应打开走边框确认框");
      staleRef.current = true;
      host.render({ wfId: "wf-f1", sig: "s2", stale: true });
      await flushTick(10);
      await p1;
      assert.equal(appDialog.getCurrentDialog(), null, "预览变化时走边框确认框应自动关闭作废");
      assert.equal(posts.length, 0);

      // 3) 正常确认 -> 固定 power: 0, relative_to_head: true
      staleRef.current = false;
      host.render({ wfId: "wf-f1", sig: "s2", stale: false });
      const p2 = host.current().runFraming();
      await flushTick(10);
      const dlg = appDialog.getCurrentDialog();
      assert.ok(dlg);
      appDialog.resolveDialog(dlg.id, true);
      await p2;
      assert.equal(posts.length, 1);
      assert.equal(posts[0].url, "/api/device/framing");
      assert.equal(posts[0].body.power, 0, "走边框必须固定不出光");
      assert.equal(posts[0].body.relative_to_head, true);
    } finally {
      host.unmount();
      appDialog.resetDialogs();
      unsub();
    }
  });
});

test("useEngraveSend：三点复查、确认中预览变作废、重复刻强勾选、status===0 结果未知不报失败且保留急停目标", async () => {
  clearControllerOverridesForTest();
  await withMockBrowser({}, async ({ storage }) => {
    const wf = sampleWorkflow("wf-send-1");
    const wfRef = { current: wf };
    const staleRef = { current: false };
    const busyRef = { current: false };
    const connFormRef = {
      current: { connection_mode: "network", port: "", baudrate: "115200", network_host: "192.0.2.10", network_telnet_port: "23" },
    };
    const devConnRef = {
      current: { connectionMode: "network", serialPort: "", baudrate: 115200, networkHost: "192.0.2.10", telnetPort: 23 },
    };
    const connStatusRef = { current: { connected: false, targetKey: "" } };

    const posts = [];
    const alerts = [];
    let pollStarted = 0;
    let nextSendResp = { ok: true, status: 0, data: { success: false, result: "timeout" } };
    let verifyHook = async () => {
      connStatusRef.current = { connected: true, targetKey: "network:192.0.2.10:23" };
      return true;
    };

    const unsub = appDialog.subscribe(() => {});
    const host = createHookHost((props) =>
      useEngraveSend({
        workflowRef: wfRef,
        previewStaleRef: staleRef,
        previewBusyRef: busyRef,
        currentWorkflowId: props.wfId,
        currentSignature: props.sig,
        previewStale: props.stale,
        material: "椴木",
        thickness: "3",
        gcodeLineCount: 120,
        dimensions: { width: 36, height: 12, originNote: "开刻前把激光头移到木牌中心" },
        timeEstimate: { estimated_seconds: 164, estimated_minutes: 2.7 },
        connectionFormRef: connFormRef,
        deviceConnectionRef: devConnRef,
        connectionStatusRef: connStatusRef,
        verifyConnectionBeforeSend: () => verifyHook(),
        confirmStyle: "sheet",
        postJsonFn: async (url, body) => {
          posts.push({ url, body });
          return nextSendResp;
        },
        showAlertFn: async (msg, opts) => {
          alerts.push({ msg, title: opts?.title });
        },
        startJobPollingFn: () => {
          pollStarted += 1;
          return () => {};
        },
      }),
    );

    try {
      // 1) 确认框开着时预览变了 -> 自动作废，不发送
      host.render({ wfId: "wf-send-1", sig: "sig-1", stale: false });
      const run1 = host.current().startSend();
      await flushTick(10);
      const dlg1 = appDialog.getCurrentDialog();
      assert.ok(dlg1, "应弹出开刻确认框");
      assert.equal(dlg1.defaultFocus, "cancel");
      assert.ok(dlg1.items.some((r) => r.label === "材料"));
      assert.ok(dlg1.items.some((r) => r.label === "目标设备"));
      staleRef.current = true;
      host.render({ wfId: "wf-send-1", sig: "sig-2", stale: true });
      await flushTick(10);
      await run1;
      assert.equal(appDialog.getCurrentDialog(), null, "确认期间预览变动必须立即作废关闭确认框");
      assert.equal(posts.length, 0);

      // 2) 自动连接期间按下急停 -> 即使握手成功也绝不发送
      staleRef.current = false;
      host.render({ wfId: "wf-send-1", sig: "sig-2", stale: false });
      verifyHook = async () => {
        estopBus.announceEstopPressed();
        connStatusRef.current = { connected: true, targetKey: "network:192.0.2.10:23" };
        return true;
      };
      const run2 = host.current().startSend();
      await flushTick(10);
      appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
      await run2;
      assert.equal(posts.length, 0, "自动握手期间按过急停绝不能接着发");

      // 3) 确认发送返回 status === 0（请求无回音）：按结果未知处理，不报失败，保留急停目标并轮询
      connStatusRef.current = { connected: true, targetKey: "network:192.0.2.10:23" };
      nextSendResp = { ok: false, status: 0, data: { success: false, result: "网络连接失败" } };
      const run3 = host.current().startSend();
      await flushTick(10);
      appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
      await run3;
      await flushTick(10);
      assert.equal(posts.length, 1);
      assert.equal(host.current().overlayStatus, "running", "status===0 必须转 running 禁止重发，绝不标 failed");
      assert.match(host.current().pollSafetyNotice, /结果未知|断连或超时/);
      assert.equal(pollStarted, 1, "结果未知必须启动原任务状态轮询");

      // 4) 重复刻同一份 SHA：确认框必须强制勾选
      const repeatOpts = buildMakeConfirmDialogOptions({
        workflow: wf,
        material: "椴木",
        thickness: "3",
        targetLabel: "网络 192.0.2.10:23",
        dimensions: { width: 36, height: 12 },
        timeEstimate: { estimated_seconds: 164 },
        lastSentSha256: "a".repeat(64),
        safetyWarning: "固件未开启软限位",
        controllerOverride: { feed: 110, rapid: 100, spindle: 90 },
        dryRunStatus: { enabled: true, max_feed_mm_min: 2000 },
      });
      assert.equal(repeatOpts.isRepeat, true);
      assert.match(repeatOpts.requireCheck, /我已经换了料，或挪了位置/);
      assert.match(repeatOpts.warning.text, /空跑/);
      assert.match(repeatOpts.warning.text, /软限位/);
      assert.match(repeatOpts.warning.text, /倍率/);

      // 5) SHA 尚未冻结无法比对：明说无法比对
      const unreadyOpts = buildMakeConfirmDialogOptions({
        workflow: sampleWorkflow("wf-defer", {
          confirmation_snapshot: {},
          artifacts: { gcode_sha256: "", gcode_materializing: true, air_assist_notice: "文件含气泵指令 M8，固件未报告气泵", warnings: ["雕刻速度超速"] },
        }),
        material: "椴木",
        thickness: "3",
        lastSentSha256: "a".repeat(64),
      });
      assert.equal(unreadyOpts.repeatUnknown, true);
      assert.match(unreadyOpts.warning.text, /SHA-256/);
      assert.match(unreadyOpts.warning.text, /气泵/);
      assert.match(unreadyOpts.warning.text, /超速/);

      void storage;
    } finally {
      host.unmount();
      appDialog.resetDialogs();
      unsub();
    }
  });
});

test("useLiveOverride / useEngraveFeedback / useRecentWorks / useGcodeExport 行为校验", async () => {
  clearControllerOverridesForTest();
  await withMockBrowser({}, async () => {
    // 1) useLiveOverride 只走运行任务原通道
    const overridePosts = [];
    const loHost = createHookHost(() =>
      useLiveOverride({
        sendProgress: { sent: 10, total: 100, target: "192.0.2.99:23" },
        overlayStatus: "running",
        connectionTarget: { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23" },
        postJsonFn: async (url, body) => {
          overridePosts.push({ url, body });
          return { ok: true, status: 200, data: { success: true, result: "ok" } };
        },
      }),
    );
    loHost.render({});
    assert.equal(loHost.current().canOverride, true);
    await loHost.current().sendOverride("power_override_minus_10");
    assert.equal(overridePosts.length, 1);
    assert.equal(overridePosts[0].body.host, "192.0.2.99", "实时倍率必须走运行任务原通道，绝不跟连接表单走");
    loHost.unmount();

    // 2) useRecentWorks engravedOnly 过滤规则（00-总则 #18）
    const filtered = filterEngravedWorks([
      { workflow_id: "wf-1", status: "completed" },
      { workflow_id: "wf-2", status: "preview_ready" },
      { workflow_id: "wf-3", status: "cancelled", send_result: null },
      { workflow_id: "wf-4", status: "cancelled", send_result: { lines_completed: 20 } },
      { workflow_id: "wf-5", status: "failed" },
    ]);
    assert.deepEqual(
      filtered.map((w) => w.workflow_id),
      ["wf-1", "wf-4", "wf-5"],
      "cancelled 必须有 send_result 才算刻过，preview_ready 必须排除",
    );

    const recentCalls = [];
    const rwHost = createHookHost(() =>
      useRecentWorks({
        engravedOnly: true,
        recallableOnly: false,
        postJsonFn: async (url, body) => {
          recentCalls.push({ url, body });
          return {
            ok: true,
            status: 200,
            data: {
              success: true,
              result: {
                workflows: [
                  { workflow_id: "wf-ok", status: "completed" },
                  { workflow_id: "wf-cancel-no-send", status: "cancelled" },
                ],
              },
            },
          };
        },
      }),
    );
    rwHost.render({});
    const loaded = await rwHost.current().reload();
    assert.deepEqual(recentCalls[0].body.status_filter, ["sending", "completed", "cancelled", "failed"]);
    assert.deepEqual(loaded.map((w) => w.workflow_id), ["wf-ok"]);
    rwHost.unmount();

    // 3) useEngraveFeedback 切换任务丢旧响应，采用只生成新预览不发送
    const fbPosts = [];
    let adoptedWf = null;
    const unsub = appDialog.subscribe(() => {});
    const fbHost = createHookHost((props) =>
      useEngraveFeedback({
        workflowId: props.wfId,
        onAdopt: (wf) => {
          adoptedWf = wf;
        },
        getJsonFn: async () => ({ ok: true, status: 200, data: { success: true, result: { feedback_history: [] } } }),
        postJsonFn: async (url, body) => {
          fbPosts.push({ url, body });
          if (url === "/api/feedback") {
            return {
              ok: true,
              status: 200,
              data: {
                success: true,
                result: {
                  feedback_id: "fb-1",
                  workflow_id: body.workflow_id,
                  feedback_text: body.feedback_text,
                  can_adopt: true,
                  suggested_params: { laser_max_power: 480, power_scale: 1000, feed_rate: 1800, passes: 1 },
                },
              },
            };
          }
          if (url === "/api/feedback/accept") {
            return { ok: true, status: 200, data: { success: true, result: { feedback_id: "fb-1", adopted_workflow_id: "wf-new" } } };
          }
          return { ok: true, status: 200, data: { success: true, result: sampleWorkflow("wf-new") } };
        },
      }),
    );
    fbHost.render({ wfId: "wf-fb" });
    await flushTick(15);
    const entry = await fbHost.current().submit("刻太浅");
    assert.equal(entry?.feedback_id, "fb-1");
    const adoptP = fbHost.current().adopt(entry);
    await flushTick(10);
    appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
    await adoptP;
    assert.equal(adoptedWf?.workflow_id, "wf-new");
    assert.equal(fbPosts.some((p) => p.body?.action === "confirm_send"), false, "反馈采用绝不自动发送");
    fbHost.unmount();
    appDialog.resetDialogs();
    unsub();

    // 4) useGcodeExport 懒拉取并防连点重入
    let exportedCount = 0;
    let releaseExport;
    const expHost = createHookHost(() =>
      useGcodeExport({
        workflow: sampleWorkflow("wf-exp"),
        gcodeText: "",
        ensureGcodeText: async () => {
          await new Promise((r) => {
            releaseExport = r;
          });
          return "G21\nM5 S0\n";
        },
        exportFileFn: async (_blob, filename) => {
          exportedCount += 1;
          return { path: filename };
        },
      }),
    );
    expHost.render({});
    const e1 = expHost.current().exportGcode();
    const e2 = expHost.current().exportGcode();
    assert.equal(await e2, null, "连点导出应防重入");
    releaseExport();
    await e1;
    assert.equal(exportedCount, 1);
    expHost.unmount();
  });
});

test("【安全】回归 1 & 3：A 正在刻时生成 B 预览不丢 A 跟踪（取消发 A、急停含 A、B 禁发、A 终态结清），且结果未知时允许收起弹层", async () => {
  await withMockBrowser({}, async () => {
    const wfA = sampleWorkflow("wf-A");
    const wfB = sampleWorkflow("wf-B", {
      confirmation_snapshot: { gcode_sha256: "b".repeat(64) },
      artifacts: { gcode_sha256: "b".repeat(64), gcode_file: "wf-B.gcode", image_file: "wf-B.png" },
    });
    const wfRef = { current: wfA };
    const staleRef = { current: false };
    const busyRef = { current: false };
    const connFormRef = {
      current: { connection_mode: "network", port: "", baudrate: "115200", network_host: "192.0.2.10", network_telnet_port: "23" },
    };
    const devConnRef = {
      current: { connectionMode: "network", serialPort: "", baudrate: 115200, networkHost: "192.0.2.10", telnetPort: 23 },
    };
    const connStatusRef = { current: { connected: true, targetKey: "network:192.0.2.10:23" } };

    const posts = [];
    const alerts = [];
    let pollCallback = null;
    let pollStopped = false;
    let nowMs = 10_000;
    let nextSendResponse = {
      ok: true,
      status: 200,
      data: {
        success: true,
        result: {
          workflow_id: "wf-A",
          status: "sending",
          send_result: { success: true, running: true, target: "192.0.2.10:23", lines_sent: 5, total_lines: 120 },
        },
      },
    };

    const unsub = appDialog.subscribe(() => {});
    const host = createHookHost((props) =>
      useEngraveSend({
        workflowRef: wfRef,
        previewStaleRef: staleRef,
        previewBusyRef: busyRef,
        currentWorkflowId: props.wfId,
        currentSignature: props.sig,
        previewStale: false,
        material: "椴木",
        thickness: "3",
        gcodeLineCount: 120,
        connectionFormRef: connFormRef,
        deviceConnectionRef: devConnRef,
        connectionStatusRef: connStatusRef,
        confirmStyle: "sheet",
        nowFn: () => nowMs,
        postJsonFn: async (url, body) => {
          posts.push({ url, body });
          if (body?.action === "confirm_send") return nextSendResponse;
          return { ok: true, status: 200, data: { success: true, result: { ok: true } } };
        },
        showAlertFn: async (message, opts) => {
          alerts.push({ message, ...opts });
        },
        startJobPollingFn: (_fetcher, onRes) => {
          pollStopped = false;
          pollCallback = onRes;
          return () => {
            pollStopped = true;
          };
        },
      }),
    );

    try {
      // 1) A 开始雕刻
      host.render({ wfId: "wf-A", sig: "sig-A" });
      const sendA = host.current().startSend();
      await flushTick(10);
      appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
      await sendA;
      await flushTick(10);
      assert.equal(host.current().overlayStatus, "running");
      assert.equal(host.current().activeWorkflowId, "wf-A", "发送 hook 必须记住正在跑的任务编号 wf-A");
      assert.equal(host.current().isPreparing, false, "进入 running 后不再阻塞弹层关闭");
      assert.equal(pollStopped, false, "A 轮询应保持运行");

      // 2) A 正在刻期间生成新草稿 B 预览（触发 onResetRunState）
      wfRef.current = wfB;
      host.render({ wfId: "wf-B", sig: "sig-B" });
      host.current().resetRunState();
      await flushTick(10);

      assert.equal(pollStopped, false, "新预览 B 落地绝不能停掉在途任务 A 的轮询");
      assert.equal(host.current().activeWorkflowId, "wf-A", "新预览 B 落地后仍在跟踪 wf-A");

      // 3) 此时点取消（模拟 React onClick 传入事件对象），发出的必须是 A 的编号（绝不能发 wf-B 或把事件当编号）
      const cancelP = host.current().cancelJob({ type: "click", preventDefault() {} });
      await flushTick(10);
      appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
      await cancelP;
      const cancelReq = posts.find((p) => p.body?.action === "cancel");
      assert.equal(cancelReq?.body?.workflow_id, "wf-A", "取消必须指向正在跑的 wf-A，而非新草稿 wf-B");

      // 4) A 跑完前，B 不能开刻（零 confirm_send）
      const sendCountBeforeB = posts.filter((p) => p.body?.action === "confirm_send").length;
      await host.current().startSend();
      assert.equal(
        posts.filter((p) => p.body?.action === "confirm_send").length,
        sendCountBeforeB,
        "A 跑完前新草稿 B 绝不能开刻",
      );

      // 5) A 轮询返回 completed 终态 -> 轮询停止，急停目标结清，随后 B 可以开刻
      pollCallback({
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            workflow_id: "wf-A",
            status: "completed",
            send_result: { running: false, lines_sent: 120, total_lines: 120 },
          },
        },
      });
      await flushTick(10);
      assert.equal(pollStopped, true, "A 终态后轮询应停止");

      // 6) 随后 B 提交返回 status===0（结果未知）：isPreparing 必须为 false（弹层可收起），且跟踪照旧
      nextSendResponse = { ok: false, status: 0, data: { success: false, result: "timeout" } };
      const sendB = host.current().startSend();
      await flushTick(10);
      appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
      await sendB;
      await flushTick(10);
      assert.equal(host.current().overlayStatus, "running");
      assert.equal(host.current().activeWorkflowId, "wf-B");
      assert.equal(host.current().isPreparing, false, "结果未知时必须允许收起弹层，不得困住用户");

      // 7) A1：请求无回音时带 launch_id 查询——落盘/审批/建连期间即使反复返回 preview_ready 也不解锁；
      //    后端说不认识（unknown）时先调 /api/launches/void，只有后端确认 voided 才结清并解锁重试
      const confirmReqB = posts.filter((p) => p.body?.action === "confirm_send").at(-1);
      assert.match(confirmReqB?.body?.launch_id || "", /^lnch-[a-f0-9]{32}-[a-z0-9_-]+$/i, "开刻请求必须带 launch_id");
      const launchIdB = confirmReqB.body.launch_id;

      // 后端仍在落盘 / 等待审批：无论查多少次、过多久，绝不解锁
      for (const phase of ["materializing", "waiting_approval", "connecting"]) {
        nowMs += 15_000;
        pollCallback({
          ok: true,
          status: 200,
          data: {
            success: true,
            result: {
              workflow_id: "wf-B",
              status: "preview_ready",
              launch: { launch_id: launchIdB, state: phase, voided: false },
            },
          },
        });
        await flushTick(10);
        assert.equal(host.current().overlayStatus, "running", `${phase} 期间绝不能过早解锁`);
        assert.equal(pollStopped, false);
        assert.match(host.current().pollSafetyNotice, /状态未知/);
      }

      // 后端确认已作废 -> 停止轮询、结清急停目标、恢复可开刻并提示可重试
      pollCallback({
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            workflow_id: "wf-B",
            status: "preview_ready",
            launch: { launch_id: launchIdB, state: "voided", voided: true },
          },
        },
      });
      await flushTick(10);
      assert.equal(pollStopped, true, "确认作废后应停止轮询");
      assert.equal(host.current().overlayStatus, "pending", "确认作废后必须恢复可开刻");
      assert.equal(host.current().isJobActive, false);
      assert.equal(host.current().activeWorkflowId, "");
      assert.match(host.current().pollSafetyNotice, /没有发出去.*可以重试/);
      assert.ok(alerts.some((a) => /没有发出去.*可以重试/.test(a.message)));
    } finally {
      host.unmount();
      appDialog.resetDialogs();
      unsub();
    }
  });
});

test("【安全】回归 4：照片默认正中间显式传 origin 且进签名，走边框与开刻确认框按真实 overscan_mm 提示左右滑行", async () => {
  const { workbenchInputSignature } = await ssrLoadModule("/src/shared/engrave/workbenchParams.js");
  // 照片正中间 vs 左下角必须改变签名；旧工作台不传 imageOrigin 签名不受影响
  const sigLegacy = workbenchInputSignature({ activeTool: "image", uploadedImagePath: "uploads/a.jpg" });
  const sigLower = workbenchInputSignature({ activeTool: "image", uploadedImagePath: "uploads/a.jpg", imageOrigin: "lower_left" });
  const sigCenter = workbenchInputSignature({ activeTool: "image", uploadedImagePath: "uploads/a.jpg", imageOrigin: "center" });
  assert.equal(sigLegacy, sigLower, "旧工作台图片不传 imageOrigin 签名保持原样");
  assert.notEqual(sigCenter, sigLower, "照片切换正中间 / 左下角必须改变预览签名");

  // 走边框与开刻确认框：有真实 scan_options.overscan_mm 时写明毫米数，取不到时不编数字
  const photoCenterWithMm = sampleWorkflow("wf-photo-c", {
    source_type: "image",
    artifacts: {
      origin: "center",
      engraving_mode: "raster",
      width_mm: 60,
      height_mm: 45,
      frame_mm: { min_x: -30, max_x: 30, min_y: -22.5, max_y: 22.5 },
      scan_options: { overscan_mm: 2.5 },
    },
  });
  assert.match(photoCenterOverscanNote(photoCenterWithMm, { forFraming: true }), /2\.5 mm/);
  assert.match(photoCenterOverscanNote(photoCenterWithMm, { forFraming: false }), /2\.5 mm/);

  const frameDlg = buildMakeFramingDialogOptions({
    req: { min_x: -30, max_x: 30, min_y: -22.5, max_y: 22.5 },
    workflow: photoCenterWithMm,
    targetLabel: "192.0.2.10:23",
  });
  assert.match(frameDlg.warning.text, /走边框只走图案本身/);
  assert.match(frameDlg.warning.text, /2\.5 mm/);
  assert.equal(frameDlg.items.find((r) => r.label === "从哪里开始")?.value, "正中间");

  const sendDlg = buildMakeConfirmDialogOptions({
    workflow: photoCenterWithMm,
    material: "椴木",
    thickness: "3",
    targetLabel: "192.0.2.10:23",
  });
  assert.match(sendDlg.warning.text, /2\.5 mm/);
  assert.equal(sendDlg.items.find((r) => r.label === "激光头位置")?.value, "正中间");

  // 取不到真实 overscan_mm 时绝不编造数字
  const photoCenterNoMm = sampleWorkflow("wf-photo-nomm", {
    source_type: "image",
    artifacts: { origin: "center", engraving_mode: "raster", scan_options: {} },
  });
  const noMmNote = photoCenterOverscanNote(photoCenterNoMm, { forFraming: true });
  assert.match(noMmNote, /过扫描/);
  assert.doesNotMatch(noMmNote, /\d+\s*mm/);

  // 线稿图标（outline）与文字、左下角照片不加滑行提示
  const photoOutline = sampleWorkflow("wf-photo-out", {
    source_type: "image",
    artifacts: { origin: "center", engraving_mode: "outline" },
  });
  assert.equal(photoCenterOverscanNote(photoOutline, { forFraming: false }), "");
  assert.equal(photoCenterOverscanNote(sampleWorkflow("wf-txt"), { forFraming: false }), "");

  // useEngravePreview 显式传 origin: "center" 给图片预览；上传 G-code 绝不传 origin
  await withMockBrowser({}, async () => {
    const sentBodies = [];
    const host = createHookHost((props) =>
      useEngravePreview({
        draft: props.draft,
        deviceConnection: { connectionMode: "network", serialPort: "", baudrate: 115200, networkHost: "192.0.2.10", telnetPort: 23 },
        postJsonFn: async (_url, body) => {
          sentBodies.push(body);
          return { ok: true, status: 200, data: { success: true, result: photoCenterWithMm } };
        },
        showAlertFn: async () => {},
      }),
    );
    try {
      const baseCal = fakeCalibration();
      const baseAssets = fakeAssets();
      host.render({
        draft: {
          activeTool: "image",
          uploadedImagePath: "uploads/snow.jpg",
          imageWidthMm: "60",
          imageHeightMm: "",
          imageEngravingMode: "raster",
          imageMode: "auto",
          imageOrigin: "center",
          explicitImageOrigin: true,
          imageExtras: {},
          midtoneTouched: false,
          selectedMaterial: "椴木",
          selectedThickness: "3",
          customParams: false,
          calibration: baseCal,
          assets: baseAssets,
          currentSignature: "sig-img-c",
          hasDraftContent: true,
        },
      });
      await host.current().generatePreview({ skipUnchangedConfirm: true, useDraft: true, silentErrors: true });
      assert.equal(sentBodies[0].origin, "center", "照片预览必须显式带 origin: center");

      host.render({
        draft: {
          activeTool: "gcode",
          uploadedGcodePath: "uploads/part.gcode",
          selectedMaterial: "椴木",
          selectedThickness: "3",
          customParams: false,
          calibration: baseCal,
          assets: baseAssets,
          currentSignature: "sig-gc",
          hasDraftContent: true,
        },
      });
      await host.current().generatePreview({ skipUnchangedConfirm: true, useDraft: true, silentErrors: true });
      assert.equal("origin" in sentBodies[1], false, "上传 G-code 预览绝不得带 origin");
    } finally {
      host.unmount();
    }
  });
});

test("【安全】外部作品断点续雕（单轨流程）：断点在第 40 行写明第 40 行，确认期换目标/急停/机器被占拦截，发出前登记且终态结清", async () => {
  clearControllerOverridesForTest();
  await withMockBrowser({}, async () => {
    const wfRef = { current: null };
    const staleRef = { current: false };
    const busyRef = { current: false };
    const connFormRef = {
      current: { connection_mode: "network", port: "", baudrate: "115200", network_host: "192.0.2.10", network_telnet_port: "23" },
    };
    const devConnRef = {
      current: { connectionMode: "network", serialPort: "", baudrate: 115200, networkHost: "192.0.2.10", telnetPort: 23 },
    };
    const connStatusRef = {
      current: { connected: true, targetKey: "network:192.0.2.10:23", liveStatus: { state: "Idle" } },
    };

    const resumeWorkRecord = sampleWorkflow("wf-resume-40", {
      status: "cancelled",
      input: { text: "名牌", material: "椴木", thickness_mm: 3 },
      artifacts: {
        material: "椴木",
        thickness_mm: 3,
        gcode_lines: 100,
        actual_params: { laser_max_power: 420, power_scale: 1000, feed_rate: 1800, passes: 1 },
      },
      send_result: {
        can_resume: true,
        resume_boundary_source: "device_hold_ln",
        resumable_from_line: 39,
        lines_completed: 39,
        lines_sent: 40,
        total_lines: 100,
        mode: "network",
        target: "192.0.2.10:23",
      },
    });

    const posts = [];
    const alerts = [];
    let pollCallback = null;
    let pollStopped = false;

    const unsub = appDialog.subscribe(() => {});
    const host = createHookHost(() =>
      useEngraveSend({
        workflowRef: wfRef,
        previewStaleRef: staleRef,
        previewBusyRef: busyRef,
        currentWorkflowId: "",
        currentSignature: "",
        previewStale: false,
        material: "亚克力",
        thickness: "5",
        gcodeLineCount: 0,
        connectionFormRef: connFormRef,
        deviceConnectionRef: devConnRef,
        connectionStatusRef: connStatusRef,
        confirmStyle: "sheet",
        postJsonFn: async (url, body) => {
          posts.push({ url, body });
          return {
            ok: true,
            status: 200,
            data: {
              success: true,
              result: {
                workflow_id: body.workflow_id,
                status: "sending",
                send_result: { running: true, target: "192.0.2.10:23", lines_sent: 40, total_lines: 100 },
              },
            },
          };
        },
        showAlertFn: async (msg, opts) => {
          alerts.push({ msg, title: opts?.title });
        },
        startJobPollingFn: (_fetcher, onRes) => {
          pollStopped = false;
          pollCallback = onRes;
          return () => {
            pollStopped = true;
          };
        },
      }),
    );

    try {
      host.render({});

      // 1) 确认框必须写第 40 行且默认焦点在取消；确认期间换目标绝不发送
      const pTargetChanged = host.current().resumeSend({
        workflow: resumeWorkRecord,
        status: "cancelled",
      });
      await flushTick(15);
      const dlg1 = appDialog.getCurrentDialog();
      assert.ok(dlg1, "应弹出续刻确认框");
      assert.equal(dlg1.title, "接着刻？", `续刻确认框标题应为大白话，实际 ${dlg1.title}`);
      assert.match(dlg1.message, /解除报警/, `续刻确认框提示应说明解除报警，实际 ${dlg1.message}`);
      assert.doesNotMatch(dlg1.message, /\$X/, "续刻确认框面向用户文案不暴露 $X");
      assert.equal(dlg1.defaultFocus, "cancel", "续刻确认框默认焦点必须在取消");
      assert.equal(dlg1.confirmText, "从第 40 行接着刻", `确认按钮应写明从第 40 行接着刻，实际 ${dlg1.confirmText}`);
      const lineRow = dlg1.items?.find((r) => r.label === "从哪里接");
      assert.ok(lineRow && /第 40\s*\/\s*100 行/.test(lineRow.value), `清单应写明第 40 / 100 行，实际 ${lineRow?.value}`);
      assert.equal(dlg1.items?.find((r) => r.label === "材料")?.value, "椴木 3 mm", "材料应取自待续刻作品而非当前草稿");

      connFormRef.current = { ...connFormRef.current, network_host: "192.0.2.99" };
      devConnRef.current = { ...devConnRef.current, networkHost: "192.0.2.99" };
      appDialog.resolveDialog(dlg1.id, true);
      assert.equal(await pTargetChanged, false, "确认期间换目标必须拦截");
      assert.equal(posts.length, 0, "换目标后绝不发送 resume");

      // 恢复原目标
      connFormRef.current = { ...connFormRef.current, network_host: "192.0.2.10" };
      devConnRef.current = { ...devConnRef.current, networkHost: "192.0.2.10" };

      // 2) 确认期间按下急停绝不发送
      const pEstop = host.current().resumeSend({ workflow: resumeWorkRecord, status: "cancelled" });
      await flushTick(15);
      const dlg2 = appDialog.getCurrentDialog();
      assert.ok(dlg2);
      estopBus.announceEstopPressed();
      appDialog.resolveDialog(dlg2.id, true);
      assert.equal(await pEstop, false, "确认期间按急停必须拦截");
      assert.equal(posts.length, 0, "按急停后绝不发送 resume");

      // 3) 确认期间机器被外部占用绝不发送
      const pBusy = host.current().resumeSend({ workflow: resumeWorkRecord, status: "cancelled" });
      await flushTick(15);
      const dlg3 = appDialog.getCurrentDialog();
      assert.ok(dlg3);
      connStatusRef.current = {
        connected: true,
        targetKey: "network:192.0.2.10:23",
        liveStatus: { state: "Run", busy: true, local_active: false, label_zh: "正在运行" },
      };
      appDialog.resolveDialog(dlg3.id, true);
      assert.equal(await pBusy, false, "确认期间机器被外部占用必须拦截");
      assert.equal(posts.length, 0, "机器被占后绝不发送 resume");

      // 4) 通道失配拦截（连着串口但表单选网口）
      connStatusRef.current = { connected: true, targetKey: "serial:COM3:115200", liveStatus: { state: "Idle" } };
      assert.equal(await host.current().resumeSend({ workflow: resumeWorkRecord, status: "cancelled" }), false);
      assert.equal(posts.length, 0, "通道失配绝不发送");

      // 5) 正常确认：发出请求前即登记急停目标；轮询收到 completed 终态后自动结清
      connStatusRef.current = { connected: true, targetKey: "network:192.0.2.10:23", liveStatus: { state: "Idle" } };
      const pOk = host.current().resumeSend({ workflow: resumeWorkRecord, status: "cancelled" });
      await flushTick(15);
      const dlg4 = appDialog.getCurrentDialog();
      assert.ok(dlg4);
      appDialog.resolveDialog(dlg4.id, true);
      assert.equal(await pOk, true, "正常确认后应发出续刻请求");
      assert.equal(posts.length, 1);
      assert.equal(posts[0].body.action, "resume");
      assert.equal(posts[0].body.workflow_id, "wf-resume-40");
      assert.equal(posts[0].body.confirmed, true);
      assert.equal(typeof pollCallback, "function", "续刻启动后必须开始轮询");

      // 模拟轮询返回 completed 终态：停止轮询并结清在途急停目标
      pollCallback({
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            workflow_id: "wf-resume-40",
            status: "completed",
            send_result: { running: false, lines_sent: 100, total_lines: 100, target: "192.0.2.10:23" },
          },
        },
      });
      await flushTick(15);
      assert.equal(pollStopped, true, "完成后应停止轮询");
    } finally {
      host.unmount();
      appDialog.resetDialogs();
      unsub();
    }
  });
});

test("【安全】空跑确认框防真出光：确认后/自动连接后空跑关闭均拦截不发，保持空跑则带 require_dry_run: true", async () => {
  await withMockBrowser({}, async () => {
    const wf = sampleWorkflow("wf-dry-guard");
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
    const posts = [];
    const alerts = [];
    let verifyHook = null;

    const unsub = appDialog.subscribe(() => {});
    const host = createHookHost((props) =>
      useEngraveSend({
        workflowRef: wfRef,
        previewStaleRef: staleRef,
        previewBusyRef: busyRef,
        currentWorkflowId: "wf-dry-guard",
        currentSignature: "sig-dry",
        previewStale: false,
        material: "椴木",
        thickness: "3",
        gcodeLineCount: 80,
        connectionFormRef: connFormRef,
        deviceConnectionRef: devConnRef,
        connectionStatusRef: connStatusRef,
        dryRunStatus: props.dryRunStatus,
        verifyConnectionBeforeSend: async () => {
          if (verifyHook) await verifyHook();
          connStatusRef.current = { connected: true, targetKey: "network:192.0.2.10:23" };
          return true;
        },
        confirmStyle: "sheet",
        postJsonFn: async (url, body) => {
          posts.push({ url, body });
          return {
            ok: true,
            status: 200,
            data: {
              success: true,
              result: {
                workflow_id: body.workflow_id,
                status: "sending",
                send_result: { running: true, target: "192.0.2.10:23", lines_sent: 1, total_lines: 80, dry_run: true },
              },
            },
          };
        },
        showAlertFn: async (message, opts) => {
          alerts.push({ message, ...opts });
        },
        startJobPollingFn: () => () => {},
      }),
    );

    try {
      // 1) 空跑开着点开刻；确认框开着期间空跑到期/被别的客户端关掉 -> 点确认必须作废，零 confirm_send
      host.render({ dryRunStatus: { enabled: true, remaining_seconds: 10 } });
      const p1 = host.current().startSend();
      await flushTick(15);
      const dlg1 = appDialog.getCurrentDialog();
      assert.ok(dlg1, "应弹出空跑确认框");
      // 空跑状态变为关闭
      host.render({ dryRunStatus: { enabled: false, remaining_seconds: 0 } });
      appDialog.resolveDialog(dlg1.id, true);
      assert.equal(await p1, false, "确认期间空跑关闭必须作废本次发送");
      assert.equal(posts.length, 0, "空跑关闭后绝不得发出 confirm_send");
      assert.ok(alerts.some((a) => /空跑/.test(a.message)), `必须弹窗说明空跑已变化: ${JSON.stringify(alerts)}`);

      // 2) 自动连接期间空跑被关闭 -> 连接后复查同样拦截，零 confirm_send
      alerts.length = 0;
      connStatusRef.current = { connected: false, targetKey: "" };
      host.render({ dryRunStatus: { enabled: true, remaining_seconds: 5 } });
      verifyHook = async () => {
        host.render({ dryRunStatus: { enabled: false, remaining_seconds: 0 } });
      };
      const p2 = host.current().startSend();
      await flushTick(15);
      const dlg2 = appDialog.getCurrentDialog();
      assert.ok(dlg2);
      appDialog.resolveDialog(dlg2.id, true);
      assert.equal(await p2, false, "自动连接期间空跑关闭必须作废本次发送");
      assert.equal(posts.length, 0, "自动连接后空跑关闭绝不得发出 confirm_send");
      assert.ok(alerts.some((a) => /空跑/.test(a.message)));

      // 3) 空跑保持开启 -> 发出 confirm_send 必须带 require_dry_run: true
      verifyHook = null;
      connStatusRef.current = { connected: true, targetKey: "network:192.0.2.10:23" };
      host.render({ dryRunStatus: { enabled: true, remaining_seconds: 300 } });
      const p3 = host.current().startSend();
      await flushTick(15);
      appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
      assert.equal(await p3, true);
      assert.equal(posts.length, 1);
      assert.equal(posts[0].body.require_dry_run, true, "确认空跑发出 confirm_send 必须携带 require_dry_run: true");

      // 4) 正常非空跑发出 -> 不带 require_dry_run 字段
      host.current().setOverlayStatus("pending");
      await flushTick(10);
      host.render({ dryRunStatus: { enabled: false, remaining_seconds: 0 } });
      const p4 = host.current().startSend();
      await flushTick(15);
      appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
      assert.equal(await p4, true);
      assert.equal(posts.length, 2);
      assert.equal("require_dry_run" in posts[1].body, false, "非空跑时不得带 require_dry_run");
    } finally {
      host.unmount();
      appDialog.resetDialogs();
      unsub();
    }
  });
});

test("【安全】开刻新任务前清空上一件的进度和断点（不串断点），且外壳 activeJobs 有其他任务时拦截开刻", async () => {
  await withMockBrowser({}, async () => {
    const wfA = sampleWorkflow("wf-old-a");
    const wfB = sampleWorkflow("wf-new-b", {
      confirmation_snapshot: { gcode_sha256: "b".repeat(64) },
      artifacts: { gcode_sha256: "b".repeat(64), gcode_file: "wf-new-b.gcode", image_file: "wf-new-b.png" },
    });
    const wfRef = { current: wfA };
    const staleRef = { current: false };
    const busyRef = { current: false };
    const connFormRef = {
      current: { connection_mode: "network", port: "", baudrate: "115200", network_host: "192.0.2.10", network_telnet_port: "23" },
    };
    const devConnRef = {
      current: { connectionMode: "network", serialPort: "", baudrate: 115200, networkHost: "192.0.2.10", telnetPort: 23 },
    };
    const connStatusRef = {
      current: {
        connected: true,
        targetKey: "network:192.0.2.10:23",
        // 语音或试刻等本机任务运行时 local_active=true，isExternalMachineBusy 为 false
        liveStatus: { state: "Idle", busy: false, local_active: false },
      },
    };
    const posts = [];
    const alerts = [];
    let sendResp = { ok: false, status: 400, data: { success: false, result: "设备校验未通过" } };
    const unsub = appDialog.subscribe(() => {});
    const host = createHookHost((props) =>
      useEngraveSend({
        workflowRef: wfRef,
        previewStaleRef: staleRef,
        previewBusyRef: busyRef,
        currentWorkflowId: props.wfId,
        currentSignature: props.sig,
        previewStale: false,
        material: "椴木",
        thickness: "3",
        gcodeLineCount: 100,
        connectionFormRef: connFormRef,
        deviceConnectionRef: devConnRef,
        connectionStatusRef: connStatusRef,
        activeJobs: props.activeJobs,
        confirmStyle: "sheet",
        postJsonFn: async (url, body) => {
          posts.push({ url, body });
          return sendResp;
        },
        showAlertFn: async (message, opts) => {
          alerts.push({ message, ...opts });
        },
        startJobPollingFn: () => () => {},
      }),
    );

    try {
      // 1) 上一件任务 A 留下可续刻断点（第 40 行）
      host.render({ wfId: "wf-old-a", sig: "sig-a", activeJobs: [] });
      host.current().setOverlayStatus("cancelled");
      host.current().setSendProgress({
        sent: 40,
        total: 100,
        target: "192.0.2.10:23",
        can_resume: true,
        resumable_from_line: 39,
        resume_boundary_source: "device_hold_ln",
      });
      await flushTick(10);

      // 2) 直接切到新任务 B 开刻（未调用 resetRunState），且 B 被后端拒绝：绝不能把 A 的断点串给 B
      wfRef.current = wfB;
      host.render({ wfId: "wf-new-b", sig: "sig-b", activeJobs: [] });
      const pFail = host.current().startSend();
      await flushTick(15);
      appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
      assert.equal(await pFail, false);
      await flushTick(10);
      assert.equal(host.current().sendProgress, null, "开刻新任务 B 失败后绝不能残留上一件 A 的进度与断点");
      assert.equal(host.current().canResume, false, "新任务 B 不得继承上一件 A 的可续刻状态");
      assert.equal(host.current().canResumeCurrentDraft, false);

      // 3) 即使新任务 B 遇到 status===0（结果未知），也不得继承上一件 A 的 sent:40 或 can_resume:true
      host.current().setOverlayStatus("cancelled");
      host.current().setSendProgress({
        sent: 40,
        total: 100,
        target: "192.0.2.10:23",
        can_resume: true,
        resumable_from_line: 39,
        resume_boundary_source: "device_hold_ln",
      });
      await flushTick(10);
      sendResp = { ok: false, status: 0, data: null };
      const pUnknown = host.current().startSend();
      await flushTick(15);
      appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
      await pUnknown;
      await flushTick(10);
      assert.equal(Boolean(host.current().sendProgress?.can_resume), false, "新任务结果未知时绝不能继承旧断点 can_resume");
      assert.equal(host.current().sendProgress?.resumable_from_line ?? null, null, "新任务结果未知时绝不能继承旧断点行号");
      assert.equal(host.current().sendProgress?.sent, 0, "新任务结果未知时绝不能继承旧任务已发 40 行");
      assert.equal(host.current().canResume, false);

      // 4) 外壳 activeJobs 有语音/试刻/重启前任务在跑时，直接拦住 startSend（零 confirm_send）
      host.current().setOverlayStatus("pending");
      await flushTick(10);
      const countBefore = posts.length;
      host.render({
        wfId: "wf-new-b",
        sig: "sig-b",
        activeJobs: [{ jobId: "cal-voice-1", workflowId: "wf-voice-1", stateUnknown: false, framing: false }],
      });
      const blocked = await host.current().startSend();
      assert.equal(blocked, false, "外壳 activeJobs 有其他运行中任务时必须拦截开刻");
      assert.equal(posts.length, countBefore, "有其他运行中任务时绝不发 confirm_send");
      assert.ok(alerts.some((a) => /任务|运行/.test(a.message)));
    } finally {
      host.unmount();
      appDialog.resetDialogs();
      unsub();
    }
  });
});

test("A2 & A5 接着刻无回音时：不把旧 cancelled 当本次结果，不串上一件 A 的断点，仅作废后解锁", async () => {
  await withMockBrowser({}, async () => {
    const wfA = sampleWorkflow("wf-prev-a");
    const wfB = sampleWorkflow("wf-resume-b", {
      status: "cancelled",
      send_result: {
        running: false,
        cancelled: true,
        can_resume: true,
        resumable_from_line: 15,
        resume_boundary_source: "device_hold_ln",
        lines_sent: 15,
        total_lines: 200,
        target: "192.0.2.10:23",
      },
    });
    const wfRef = { current: wfA };
    const staleRef = { current: false };
    const busyRef = { current: false };
    const connFormRef = {
      current: { connection_mode: "network", port: "", baudrate: "115200", network_host: "192.0.2.10", network_telnet_port: "23" },
    };
    const devConnRef = {
      current: { connectionMode: "network", serialPort: "", baudrate: 115200, networkHost: "192.0.2.10", telnetPort: 23 },
    };
    const connStatusRef = { current: { connected: true, targetKey: "network:192.0.2.10:23" } };
    const posts = [];
    const alerts = [];
    let pollCallback = null;
    let pollStopped = false;

    const unsub = appDialog.subscribe(() => {});
    const host = createHookHost(() =>
      useEngraveSend({
        workflowRef: wfRef,
        previewStaleRef: staleRef,
        previewBusyRef: busyRef,
        currentWorkflowId: "wf-prev-a",
        currentSignature: "sig-a",
        previewStale: false,
        material: "椴木",
        thickness: "3",
        gcodeLineCount: 100,
        connectionFormRef: connFormRef,
        deviceConnectionRef: devConnRef,
        connectionStatusRef: connStatusRef,
        confirmStyle: "sheet",
        postJsonFn: async (url, body) => {
          posts.push({ url, body });
          if (body?.action === "resume") {
            return { ok: false, status: 0, data: null };
          }
          return { ok: true, status: 200, data: { success: true, result: {} } };
        },
        showAlertFn: async (message, opts) => {
          alerts.push({ message, ...opts });
        },
        startJobPollingFn: (_fetcher, onRes) => {
          pollStopped = false;
          pollCallback = onRes;
          return () => {
            pollStopped = true;
          };
        },
      }),
    );

    try {
      // 上一件任务 A 留下断点（第 88 / 100 行）
      host.render({});
      host.current().setOverlayStatus("cancelled");
      host.current().setSendProgress({
        sent: 88,
        total: 100,
        target: "192.0.2.10:23",
        can_resume: true,
        resumable_from_line: 88,
        resume_boundary_source: "device_hold_ln",
      });
      await flushTick(10);

      // 首页点“接着刻”另一件任务 B（断点第 15 / 200 行），请求断连返回 status === 0
      const pResume = host.current().resumeSend({ workflow: wfB, status: "cancelled" });
      await flushTick(15);
      appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
      await pResume;
      await flushTick(10);

      const resumeReq = posts.find((p) => p.body?.action === "resume");
      assert.ok(resumeReq, "应发出 resume 请求");
      assert.match(resumeReq.body.launch_id || "", /^lnch-[a-f0-9]{32}-[a-z0-9_-]+$/i, "resume 必须携带 launch_id");
      const lid = resumeReq.body.launch_id;

      // A5：结果未知时进度必须取目标任务 B（15 / 200），绝不能串上一件 A 的 88 / 100！
      assert.equal(host.current().sendProgress?.total, 200, "A5：换任务续刻 status 0 必须使用 targetProgress，不得串用上一件 A 的 prev");
      assert.equal(host.current().sendProgress?.sent, 15, "A5：断点行数必须属于任务 B");
      assert.equal(host.current().overlayStatus, "running");

      // A2：后端仍在落盘/建连，记录里的 status 仍是旧的 cancelled -> 绝不能第一次查询就解锁！
      pollCallback({
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            workflow_id: "wf-resume-b",
            status: "cancelled",
            launch: { launch_id: lid, state: "materializing", voided: false },
          },
        },
      });
      await flushTick(10);
      assert.equal(host.current().overlayStatus, "running", "A2：后端记录的旧 cancelled 绝不能提前解锁接着刻");
      assert.equal(pollStopped, false);

      // 后端原子确认作废 -> 解锁并恢复 B 的可续刻断点
      pollCallback({
        ok: true,
        status: 200,
        data: {
          success: true,
          result: {
            workflow_id: "wf-resume-b",
            status: "cancelled",
            launch: { launch_id: lid, state: "voided", voided: true },
          },
        },
      });
      await flushTick(10);
      assert.equal(pollStopped, true);
      assert.equal(host.current().overlayStatus, "cancelled");
      assert.equal(host.current().sendProgress?.resumable_from_line, 15);
      assert.ok(alerts.some((a) => /没有发出去.*可以重试/.test(a.message)));
    } finally {
      host.unmount();
      appDialog.resetDialogs();
      unsub();
    }
  });
});

test("useEngraveSend：回包丢失、转桌面审批后，确认开刻即登记点开刻时那份刀路，再刻必须勾选换料", async () => {
  const { LAST_SENT_SHA_KEY } = await ssrLoadModule("/src/shared/job/repeatSendGuard.js");
  const SHA_X = "7".repeat(64);
  for (const mode of ["lost", "restarted", "approval"]) {
    (await ssrLoadModule("/src/shared/job/approvalJobMonitor.js")).syncLaunchGeneration("a".repeat(32));
    await withMockBrowser({}, async ({ storage }) => {
      const wf = sampleWorkflow("wf-x", {
        status: "preview_ready",
        confirmation_snapshot: { gcode_sha256: SHA_X },
        artifacts: { gcode_sha256: SHA_X, gcode_lines: 5 },
      });
      const wfRef = { current: wf };
      const polls = [];
      let statusLaunch = { state: "waiting_approval" };
      const unsub = appDialog.subscribe(() => {});
      const host = createHookHost(() => useEngraveSend({
        workflowRef: wfRef,
        previewStaleRef: { current: false },
        previewBusyRef: { current: false },
        currentWorkflowId: wfRef.current.workflow_id,
        currentSignature: "sig",
        material: "椴木",
        thickness: "3",
        gcodeLineCount: 5,
        connectionFormRef: { current: { connection_mode: "network", port: "", baudrate: "115200", network_host: "192.0.2.10", network_telnet_port: "23" } },
        deviceConnectionRef: { current: { connectionMode: "network", serialPort: "", baudrate: 115200, networkHost: "192.0.2.10", telnetPort: 23 } },
        connectionStatusRef: { current: { connected: true, targetKey: "network:192.0.2.10:23" } },
        confirmStyle: "sheet",
        postJsonFn: async (_url, body) => {
          if (body.action !== "confirm_send") {
            return { ok: true, status: 200, data: { success: true, result: { workflow_id: "wf-x", status: "completed", launch: statusLaunch } } };
          }
          if (mode === "restarted") {
            return { ok: false, status: 409, data: { success: false, result: "MOSS 重启过", detail: { error_code: "launch_before_restart" } } };
          }
          return mode === "lost"
            ? { ok: false, status: 0, data: null }
            : { ok: true, status: 202, data: { success: true, result: { status: "approval_required", approval_id: "apr-1", expires_at: Date.now() / 1000 + 60 } } };
        },
        showAlertFn: async () => {},
        startJobPollingFn: (fetchFn, onRes) => {
          const poll = { stopped: false, tick: async () => onRes(await fetchFn()) };
          polls.push(poll);
          return () => { poll.stopped = true; };
        },
      }));
      try {
        host.render({});
        const pending = host.current().startSend();
        await flushTick(10);
        appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
        await pending;
        await flushTick(5);
        assert.equal(polls.length, 1, `${mode}：必须继续核实有没有开刻`);
        await polls[0].tick();
        await flushTick(5);
        assert.equal(storage.getItem(LAST_SENT_SHA_KEY), null, `${mode}：没确认开刻前不登记`);

        // 用户已经换成下一件
        wfRef.current = sampleWorkflow("wf-next", { confirmation_snapshot: { gcode_sha256: "8".repeat(64) } });
        if (mode === "approval") {
          host.render({});
          const next = host.current().startSend();
          await flushTick(10);
          appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
          await next;
          assert.equal(polls.length, 2);
          assert.equal(polls[0].stopped, false, "第二张卡不能取消第一张监听");
          statusLaunch = { state: "rejected" };
          await polls[1].tick();
          assert.equal(polls[1].stopped, true);
        }
        statusLaunch = { state: "finished", terminal_status: "completed", send_result: { success: true, lines_sent: 5, total_lines: 5 } };
        await polls[0].tick();
        await flushTick(5);
        assert.equal(polls[0].stopped, true, mode);
        assert.equal(storage.getItem(LAST_SENT_SHA_KEY), SHA_X, `${mode}：登记原来那份`);
        host.render({});
        assert.equal(host.current().lastSentSha256, SHA_X, mode);
        if (mode === "approval") {
          const guard = await ssrLoadModule("/src/shared/job/repeatSendGuard.js");
          const sending = host.current().startSend();
          await flushTick(10);
          const dialog = appDialog.getCurrentDialog();
          guard.registerLaunchedDesign({ workflowId: "wf-other", gcodeSha: "8".repeat(64) });
          appDialog.resolveDialog(dialog.id, true);
          await sending;
          assert.equal(polls.length, 2, "确认期间刚刻过相同刀路，必须拦截并重新确认");
        }
      } finally {
        host.unmount();
        unsub();
        appDialog.resetDialogs();
      }
    });
  }
});

test("useEngraveSend：50% 后 unknown 不变 not_started；indeterminate 结清并强制工作台/创作弹层/接着刻勾选换料", async () => {
  for (const confirmStyle of ["legacy", "sheet"]) {
    await withMockBrowser({}, async () => {
      const wf = sampleWorkflow(`wf-indet-${confirmStyle}`, {
        status: "preview_ready",
        confirmation_snapshot: { gcode_sha256: "c".repeat(64) },
        artifacts: { gcode_sha256: "c".repeat(64), gcode_lines: 100 },
      });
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
      const posts = [];
      const alerts = [];
      let pollFetch = null;
      let pollOnRes = null;
      let pollStopped = false;
      let nextStatusResp = null;

      const unsub = appDialog.subscribe(() => {});
      const host = createHookHost(() =>
        useEngraveSend({
          workflowRef: wfRef,
          previewStaleRef: staleRef,
          previewBusyRef: busyRef,
          currentWorkflowId: wf.workflow_id,
          currentSignature: "sig-indet",
          previewStale: false,
          material: "椴木",
          thickness: "3",
          gcodeLineCount: 100,
          connectionFormRef: connFormRef,
          deviceConnectionRef: devConnRef,
          connectionStatusRef: connStatusRef,
          confirmStyle,
          postJsonFn: async (url, body) => {
            posts.push({ url, body });
            if (body?.action === "confirm_send" || body?.action === "resume") {
              return { ok: false, status: 0, data: null };
            }
            if (url === "/api/launches/void") {
              return { ok: true, status: 200, data: { success: true, result: { launch_id: body.launch_id, state: "voided", voided: true } } };
            }
            return nextStatusResp;
          },
          showAlertFn: async (message, opts) => {
            alerts.push({ message, ...opts });
          },
          startJobPollingFn: (fetchFn, onRes) => {
            pollStopped = false;
            pollFetch = fetchFn;
            pollOnRes = onRes;
            return () => {
              pollStopped = true;
            };
          },
        }),
      );

      try {
        host.render({});

        // 1. 开刻断连进入 awaitingLaunch -> 收到 indeterminate：停轮询、结清跟踪、弹出核实提示
        const p1 = host.current().startSend();
        await flushTick(10);
        appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
        await p1;
        await flushTick(10);
        const lid1 = posts.find((p) => p.body?.action === "confirm_send")?.body?.launch_id;
        assert.ok(lid1);

        nextStatusResp = {
          ok: true,
          status: 200,
          data: {
            success: true,
            result: {
              workflow_id: wf.workflow_id,
              status: "preview_ready",
              launch: { launch_id: lid1, state: "indeterminate", voided: false },
            },
          },
        };
        pollOnRes(await pollFetch());
        await flushTick(10);
        assert.equal(pollStopped, true, `${confirmStyle}: indeterminate 必须停止自动重试`);
        assert.equal(host.current().overlayStatus, "pending", `${confirmStyle}: indeterminate 必须结清跟踪`);
        assert.ok(
          alerts.some((a) => a.message.includes("无法确认这次有没有开始过，请先到机器旁看看，再决定要不要重刻")),
          `${confirmStyle}: 必须给出核实提示`,
        );

        // 2. 再次开刻：必须按重复刻要求勾选“我已经换了料，或挪了位置”
        const p2 = host.current().startSend();
        await flushTick(10);
        const dlg2 = appDialog.getCurrentDialog();
        assert.ok(dlg2, `${confirmStyle}: 再次开刻应弹确认框`);
        assert.match(
          dlg2.requireCheck?.label || "",
          /我已经换了料，或挪了位置/,
          `${confirmStyle}: indeterminate 后再次开刻必须要求勾选“我已经换了料，或挪了位置”`,
        );
        appDialog.resolveDialog(dlg2.id, true);
        await p2;
        await flushTick(10);
        const lid2 = posts.filter((p) => p.body?.action === "confirm_send").at(-1)?.body?.launch_id;

        // 3. 50% 进度后收到 unknown：不得调作废，不得变成 not_started，按记录收尾为 completed
        nextStatusResp = {
          ok: true,
          status: 200,
          data: {
            success: true,
            result: {
              workflow_id: wf.workflow_id,
              status: "sending",
              send_result: { running: true, lines_sent: 50, total_lines: 100, target: "192.0.2.10:23" },
              launch: {
                launch_id: lid2,
                state: "started",
                voided: false,
                send_result: { running: true, lines_sent: 50, total_lines: 100, target: "192.0.2.10:23" },
              },
            },
          },
        };
        pollOnRes(await pollFetch());
        await flushTick(10);
        assert.equal(host.current().sendProgress?.sent, 50);

        nextStatusResp = {
          ok: true,
          status: 200,
          data: {
            success: true,
            result: {
              workflow_id: wf.workflow_id,
              status: "completed",
              send_result: { running: false, lines_sent: 100, total_lines: 100, target: "192.0.2.10:23" },
              launch: { launch_id: lid2, state: "unknown", voided: false },
            },
          },
        };
        pollOnRes(await pollFetch());
        await flushTick(10);
        assert.equal(posts.some((p) => p.url === "/api/launches/void"), false, `${confirmStyle}: 已到 50% 后收到 unknown 不得作废`);
        assert.equal(host.current().overlayStatus, "completed", `${confirmStyle}: 50% 后收到 unknown 不得变成 not_started`);

        // 4. 接着刻收到 indeterminate：再次接着刻必须要求勾选“我已经换了料，或挪了位置”
        const wfRes = sampleWorkflow(`wf-res-indet-${confirmStyle}`, {
          status: "cancelled",
          send_result: {
            can_resume: true,
            resumable_from_line: 30,
            resume_boundary_source: "device_hold_ln",
            lines_sent: 30,
            lines_completed: 30,
            total_lines: 100,
            target: "192.0.2.10:23",
          },
        });
        const pr1 = host.current().resumeSend({ workflow: wfRes, status: "cancelled" });
        await flushTick(10);
        appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
        await pr1;
        await flushTick(10);
        const rLid = posts.find((p) => p.body?.action === "resume")?.body?.launch_id;
        nextStatusResp = {
          ok: true,
          status: 200,
          data: {
            success: true,
            result: {
              workflow_id: wfRes.workflow_id,
              status: "cancelled",
              launch: { launch_id: rLid, state: "indeterminate", voided: false },
            },
          },
        };
        pollOnRes(await pollFetch());
        await flushTick(10);
        assert.equal(pollStopped, true);

        const pr2 = host.current().resumeSend({ workflow: wfRes, status: "cancelled" });
        await flushTick(10);
        const rDlg2 = appDialog.getCurrentDialog();
        assert.ok(rDlg2);
        assert.match(
          rDlg2.requireCheck?.label || "",
          /我已经换了料，或挪了位置/,
          `${confirmStyle}: 接着刻 indeterminate 后再次接着刻也必须要求勾选“我已经换了料，或挪了位置”`,
        );
        appDialog.resolveDialog(rDlg2.id, false);
        await pr2;
      } finally {
        host.unmount();
        appDialog.resetDialogs();
        unsub();
      }
    });
  }
});

test("【安全】说不准的任务重新开刻成功后，取消再接着刻不得要求换料或挪位置", async () => {
  const { syncLaunchGeneration } = await ssrLoadModule("/src/shared/job/approvalJobMonitor.js");
  for (const mode of ["direct", "lost", "approval"]) {
    syncLaunchGeneration("a".repeat(32));
    await withMockBrowser({}, async () => {
      const id = `wf-reburn-${mode}`;
      const sha = "5".repeat(64);
      const wf = sampleWorkflow(id, { status: "preview_ready", confirmation_snapshot: { gcode_sha256: sha }, artifacts: { gcode_sha256: sha, gcode_lines: 100 } });
      const halted = {
        can_resume: true, resumable_from_line: 30, resume_boundary_source: "device_hold_ln",
        lines_sent: 30, lines_completed: 30, total_lines: 100, target: "192.0.2.10:23",
      };
      const ok = (result, status = 200) => ({ ok: true, status, data: { success: true, result } });
      const replies = {
        direct: ok({ ...wf, status: "sending", send_result: { success: true, running: true, total_lines: 100, target: "192.0.2.10:23" } }),
        lost: { ok: false, status: 0, data: null },
        approval: ok({ status: "approval_required", approval_id: "apr-1", expires_at: Date.now() / 1000 + 60 }, 202),
      };
      let sendReply = { ok: false, status: 409, data: { success: false, detail: { error_code: "launch_before_restart" } } };
      let launch = { state: "indeterminate" };
      const polls = [];
      const unsub = appDialog.subscribe(() => {});
      const host = createHookHost(() => useEngraveSend({
        workflowRef: { current: wf },
        previewStaleRef: { current: false },
        previewBusyRef: { current: false },
        currentWorkflowId: id,
        currentSignature: "sig",
        material: "椴木",
        thickness: "3",
        gcodeLineCount: 100,
        connectionFormRef: { current: { connection_mode: "network", port: "", baudrate: "115200", network_host: "192.0.2.10", network_telnet_port: "23" } },
        deviceConnectionRef: { current: { connectionMode: "network", serialPort: "", baudrate: 115200, networkHost: "192.0.2.10", telnetPort: 23 } },
        connectionStatusRef: { current: { connected: true, targetKey: "network:192.0.2.10:23" } },
        confirmStyle: "sheet",
        postJsonFn: async (_url, body) => (body.action === "confirm_send" ? sendReply : ok({ workflow_id: id, status: "cancelled", launch })),
        showAlertFn: async () => {},
        startJobPollingFn: (fetchFn, onRes) => {
          polls.push(async () => onRes(await fetchFn()));
          return () => {};
        },
      }));
      const send = async () => {
        const pending = host.current().startSend();
        await flushTick(10);
        const dialog = appDialog.getCurrentDialog();
        appDialog.resolveDialog(dialog.id, true);
        await pending;
        await polls.at(-1)();
        await flushTick(5);
        return dialog;
      };
      try {
        host.render({});
        await send();
        syncLaunchGeneration("b".repeat(32));
        sendReply = replies[mode];
        launch = { state: "finished", terminal_status: "cancelled", send_result: halted };
        assert.ok((await send()).requireCheck, `${mode}：说不准时重新开刻必须勾选`);

        const resume = host.current().resumeSend({ workflow: { ...wf, status: "cancelled", send_result: halted }, status: "cancelled" });
        await flushTick(10);
        const dialog = appDialog.getCurrentDialog();
        assert.ok(dialog, `${mode}：应弹出接着刻确认框`);
        assert.equal(dialog.requireCheck || null, null, `${mode}：接着刻必须保持原位，不能让用户挪料`);
        appDialog.resolveDialog(dialog.id, false);
        await resume;
      } finally {
        host.unmount();
        unsub();
        appDialog.resetDialogs();
      }
    });
  }
});

test("启动编号使用服务代次", async () => {
  const monitor = await ssrLoadModule("/src/shared/job/approvalJobMonitor.js");

  await withMockBrowser({}, async () => {
    const wf = sampleWorkflow("wf-clock-1", {
      status: "preview_ready",
      confirmation_snapshot: { gcode_sha256: "e".repeat(64) },
      artifacts: { gcode_sha256: "e".repeat(64), gcode_lines: 50 },
    });
    const wfRes = sampleWorkflow("wf-clock-res", {
      status: "cancelled",
      send_result: {
        can_resume: true,
        resumable_from_line: 10,
        resume_boundary_source: "device_hold_ln",
        lines_sent: 10,
        lines_completed: 10,
        total_lines: 50,
        target: "192.0.2.10:23",
      },
    });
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
    const posts = [];
    const unsub = appDialog.subscribe(() => {});

    const host = createHookHost(() =>
      useEngraveSend({
        workflowRef: wfRef,
        previewStaleRef: staleRef,
        previewBusyRef: busyRef,
        currentWorkflowId: wf.workflow_id,
        currentSignature: "sig-clock",
        previewStale: false,
        material: "椴木",
        thickness: "3",
        gcodeLineCount: 50,
        connectionFormRef: connFormRef,
        deviceConnectionRef: devConnRef,
        connectionStatusRef: connStatusRef,
        confirmStyle: "sheet",
        postJsonFn: async (url, body) => {
          posts.push({ url, body });
          return { ok: false, status: 400, data: { success: false, result: "stop" } };
        },
        showAlertFn: async () => {},
        startJobPollingFn: () => () => {},
      }),
    );

    try {
      monitor.syncLaunchGeneration("b".repeat(32));
      host.render({});
      const p1 = host.current().startSend();
      await flushTick(10);
      appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
      await p1;
      await flushTick(10);
      const sendLid = posts.find((p) => p.body?.action === "confirm_send")?.body?.launch_id;
      assert.match(sendLid, /^lnch-b{32}-/);
      const p2 = host.current().resumeSend({ workflow: wfRes, status: "cancelled" });
      await flushTick(10);
      appDialog.resolveDialog(appDialog.getCurrentDialog().id, true);
      await p2;
      await flushTick(10);
      const resumeLid = posts.find((p) => p.body?.action === "resume")?.body?.launch_id;
      assert.match(resumeLid, /^lnch-b{32}-/);
      assert.notEqual(sendLid, resumeLid);
    } finally {
      host.unmount();
      appDialog.resetDialogs();
      unsub();
    }
  });
});

test("多图层确认清单列出实际功率、速度、遍数和吹气，缺失值不显示", () => {
  const layers = [
    { label: "图案", kind: "image", power: 350, feed_rate: 2400, passes: 2, air: true, air_command: "M8" },
    { label: "外框", kind: "cut", feed_rate: 430 },
    { label: "空层" },
  ];
  const { items } = buildMakeConfirmDialogOptions({ workflow: { source_type: "draw", artifacts: { layers } } });
  const value = (label) => items.find((item) => item.label.includes(label))?.value;
  assert.equal(value("图案"), "光栅扫描 · 功率 35% · 2400 mm/min · 2 遍 · 吹气 开");
  assert.match(value("外框"), /430 mm\/min/);
  assert.doesNotMatch(value("外框"), /—|undefined|功率|遍|吹气/);
  assert.equal(value("空层"), undefined);
});
