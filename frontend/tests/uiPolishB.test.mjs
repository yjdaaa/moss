import { makeRenderer } from "./_makeRender.mjs";
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { readPageSource } from "./pageSource.mjs";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { getViteSsrServer } from "./_viteSsr.mjs";

const testDir = path.dirname(fileURLToPath(import.meta.url));
const frontendRoot = path.resolve(testDir, "..");
const srcRoot = path.resolve(frontendRoot, "src");

async function withSsrServer(fn) {
  const server = await getViteSsrServer();
  await fn(server);
}

async function renderJevAfterStatus(JevSettingsSection, props, statusPayload) {
  const prevFetch = globalThis.fetch;
  const internals = React.__SECRET_INTERNALS_DO_NOT_USE_OR_YOU_WILL_BE_FIRED;
  const slots = [];
  const effects = [];
  let cursor = 0;
  let tree = null;
  let unmounted = false;
  let scheduled = false;

  const depsSame = (a, b) =>
    Array.isArray(a) && Array.isArray(b) && a.length === b.length && a.every((v, i) => Object.is(v, b[i]));

  const runRender = () => {
    if (unmounted) return tree;
    const prevDisp = internals.ReactCurrentDispatcher.current;
    internals.ReactCurrentDispatcher.current = dispatcher;
    try {
      cursor = 0;
      tree = JevSettingsSection(props);
    } finally {
      internals.ReactCurrentDispatcher.current = prevDisp;
    }
    for (const eff of effects) {
      if (eff && eff.pending) {
        eff.pending = false;
        if (typeof eff.cleanup === "function") eff.cleanup();
        eff.cleanup = eff.create();
      }
    }
    return tree;
  };

  const scheduleRerender = () => {
    if (unmounted || scheduled) return;
    scheduled = true;
    queueMicrotask(() => {
      scheduled = false;
      if (!unmounted) runRender();
    });
  };

  const dispatcher = {
    useState(init) {
      const idx = cursor++;
      if (!(idx in slots)) slots[idx] = typeof init === "function" ? init() : init;
      const setState = (next) => {
        const prev = slots[idx];
        const value = typeof next === "function" ? next(prev) : next;
        if (!Object.is(prev, value)) {
          slots[idx] = value;
          scheduleRerender();
        }
      };
      return [slots[idx], setState];
    },
    useRef(init) {
      const idx = cursor++;
      if (!(idx in slots)) slots[idx] = { current: init };
      return slots[idx];
    },
    useCallback(fn, deps) {
      const idx = cursor++;
      const prev = slots[idx];
      if (prev && depsSame(prev.deps, deps)) return prev.fn;
      slots[idx] = { fn, deps };
      return fn;
    },
    useMemo(factory, deps) {
      const idx = cursor++;
      const prev = slots[idx];
      if (prev && depsSame(prev.deps, deps)) return prev.val;
      const val = factory();
      slots[idx] = { val, deps };
      return val;
    },
    useContext(ctx) {
      return ctx?._currentValue;
    },
    useEffect(create, deps) {
      const idx = cursor++;
      const prev = effects[idx];
      if (!prev || !depsSame(prev.deps, deps)) {
        effects[idx] = { create, deps, pending: true, cleanup: prev?.cleanup };
      }
    },
  };

  let statusFetched = false;
  globalThis.fetch = async (url) => {
    if (String(url).endsWith("/api/jev/status")) {
      statusFetched = true;
      return new Response(JSON.stringify({ success: true, result: statusPayload }), { status: 200 });
    }
    return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
  };
  try {
    runRender();
    const expectedMarker = statusPayload?.model || "";
    const deadline = Date.now() + 500;
    let html = renderToStaticMarkup(tree);
    while (Date.now() < deadline) {
      html = renderToStaticMarkup(tree);
      if (statusFetched && (!expectedMarker || html.includes(expectedMarker))) break;
      await new Promise((resolve) => setTimeout(resolve, 5));
    }
    return html;
  } finally {
    unmounted = true;
    for (const eff of effects) {
      if (typeof eff?.cleanup === "function") eff.cleanup();
    }
    globalThis.fetch = prevFetch;
  }
}

test("B1–B8：界面组件 SSR 渲染与状态交互契约全覆盖", async (t) => {
  await withSsrServer(async (server) => {
    const { MaterialRecipeSheet } = await server.ssrLoadModule("/src/features/materials/MaterialRecipeSheet.jsx");
    const { TestBurnSheet } = await server.ssrLoadModule("/src/features/materials/TestBurnSheet.jsx");
    const { TestBurnBoard } = await server.ssrLoadModule("/src/features/materials/TestBurnBoard.jsx");
    const { ShellTopBar } = await server.ssrLoadModule("/src/app/ShellChrome.jsx");
    const { FoldHeader } = await server.ssrLoadModule("/src/ui/FoldHeader.jsx");
    const { ConsoleDrawer } = await server.ssrLoadModule("/src/shared/workbench/ConsoleDrawer.jsx");
    const { JogSheet } = await server.ssrLoadModule("/src/features/device/JogSheet.jsx");
    const renderMake = await makeRenderer(server);
    const { default: DeviceTwin } = await server.ssrLoadModule("/src/features/twin/DeviceTwin.jsx");
    const { JevSettingsSection } = await server.ssrLoadModule("/src/shared/ai/components/JevSettingsSection.jsx");
    const { FEEDBACK_SYMPTOM_CHIPS, FeedbackPanel, applyFeedbackChip } = await server.ssrLoadModule("/src/shared/workbench/FeedbackPanel.jsx");
    const { OriginBadge, inferOriginKind } = await server.ssrLoadModule("/src/ui/OriginBadge.jsx");
    const { SendConfirmDialog } = await server.ssrLoadModule("/src/features/draw/SendConfirmDialog.jsx");
    const { AppDialogHost } = await server.ssrLoadModule("/src/ui/AppDialog.jsx");
    const { DEFAULT_IMAGE_EXTRAS, workbenchConfirmSendPrompt } = await server.ssrLoadModule("/src/shared/engrave/workbenchParams.js");
    const { getCurrentDialog, resetDialogs, showConfirm, subscribe } = await server.ssrLoadModule("/src/ui/appDialog.js");

    const drawSrc = readPageSource("pages/DrawPage.jsx");
    const twinSrc = readPageSource("features/twin/DeviceTwin.jsx");
    const homeSrc = readFileSync(path.join(srcRoot, "features/home/HomePageV3.jsx"), "utf8");

    const getParamsHtml = (props = {}) => renderToStaticMarkup(React.createElement(MaterialRecipeSheet, {
      open: true, materialName: "椴木", thicknessKey: "3", ...props,
    }));

    let navHtmlCache;
    const getNavHtml = () => (navHtmlCache ??= renderToStaticMarkup(
      React.createElement(ShellTopBar, { activeTab: "home", onNavigate: () => {}, onEmergencyStop: () => {} }),
    ));

    const getMonitorHtml = () => renderToStaticMarkup(React.createElement(JogSheet, { open: true }));

    let readyJogHtmlCache;
    const getReadyJogHtml = () => (readyJogHtmlCache ??= renderToStaticMarkup(
      React.createElement(JogSheet, { open: true,
        connectionForm: { connection_mode: "network", network_host: "<device-ip>", network_telnet_port: "23" },
        connectionStatus: { connected: true, checkedAt: 1700000000000, summary: "Idle ($32=1)" },
        busy: false,
        framingBusy: false,
        overlayStatus: "pending",
        activeJobs: [],
      }),
    ));

    let twinHtmlCache;
    const getTwinHtml = () => (twinHtmlCache ??= renderToStaticMarkup(
      React.createElement(DeviceTwin, {
        onNavigate: () => {},
        connectionStatus: { connected: true, checkedAt: 1700000000000, summary: "Idle ($32=1)" },
        setConnectionStatus: () => {},
        onOpenConnection: () => {},
      }),
    ));


    let twinPeripheralsHtmlCache;
    const getTwinPeripheralsHtml = () => (twinPeripheralsHtmlCache ??= renderToStaticMarkup(
      React.createElement(DeviceTwin, {
        onNavigate: () => {},
        connectionStatus: {
          connected: true,
          checkedAt: 1,
          isFluidnc: true,
          features: {
            axes: ["x", "y", "z"],
            has_air_assist: true,
            has_door: false,
            has_estop_or_fault_pin: true,
            speed_map: "0=0% 500=30% 1000=100%",
          },
        },
      }),
    ));

    // ---------- B1 & B2 ----------
    await t.test("B1 & B2：材料配方与试刻设置 SSR 契约", () => {
      const recipe = getParamsHtml();
      assert.match(recipe, /功率.*%/s);
      assert.match(recipe, /recipe-power-range/);
      assert.match(recipe, /recipe-speed-range/);
      assert.match(recipe, /recipe-interval-stepper/);
      const matrix = renderToStaticMarkup(React.createElement(TestBurnSheet, { open: true }));
      assert.match(matrix, /test-burn-jog-or-connect/);
      assert.match(matrix, /test-burn-start-btn/);
      assert.match(matrix, /test-burn-board/);
    });

    // ---------- B4 ----------
    await t.test("B4：侧栏、折叠标题、底部控制台与急停提示去冗余", () => {
    const navHtml = getNavHtml();
    assert.doesNotMatch(navHtml, /ob-nav-tag/);
    assert.doesNotMatch(navHtml, />(HOST|CAD|LAB|TWIN|CAM|VOICE)</);

    const foldHtml = renderToStaticMarkup(
      React.createElement(FoldHeader, { id: "test-card", title: "测试卡片", n: 1, k: "IGNORED" }),
    );
    assert.doesNotMatch(foldHtml, /ob-k/);
    assert.doesNotMatch(foldHtml, /IGNORED/);

    const drawerHtml = renderToStaticMarkup(React.createElement(ConsoleDrawer, { logs: [] }));
    assert.match(drawerHtml, /开始雕刻或探测设备后，这里显示与雕刻机的实时通信记录/);
    assert.doesNotMatch(drawerHtml, /JobWorker|CONSOLE FEED|RPC AUDIT LOG/);

    assert.match(getNavHtml(), /id="nav-estop"/);
    assert.match(getNavHtml(), /data-estop/);

    assert.doesNotMatch(drawSrc, /onClick=\{\(\) => onNavigate\("\/"\)\}/, "画板顶部工具栏去掉与侧栏重复的工作台跳转按钮");

    assert.doesNotMatch(twinSrc, /JobWorker 下发状态/);
    assert.match(twinSrc, /紧急停止（软件复位）/);
    assert.match(twinSrc, /发送 0x18 软件复位；紧急情况请按机器实体急停/);
    });

    // ---------- B3 ----------
    await t.test("B3：雕刻机现场移头点动与数字孪生连接摘要", () => {
    const monitorHtml = getMonitorHtml();
    assert.match(monitorHtml, /移动激光头/);
    assert.match(monitorHtml, /向右 1 mm/);
    assert.equal((monitorHtml.match(/role="radio"[^>]*disabled/g) || []).length, 5);
    for (const step of ["0.1", "0.5", "1", "5", "10"]) assert.ok(monitorHtml.includes("<span>" + step + "</span>"));
    for (const id of ["laser-jog-x-minus", "laser-jog-x-plus", "laser-jog-y-plus", "laser-jog-y-minus", "laser-jog-set-origin", "laser-jog-unlock"]) {
      assert.match(monitorHtml, new RegExp(`<button(?=[^>]*id="${id}")[^>]*disabled=""`), `未连接时 ${id} 必须禁用`);
    }
    assert.match(monitorHtml, /id="laser-jog-reason"[^>]*>尚未配置设备地址/);
    assert.doesNotMatch(monitorHtml, /laser-jog-pointer|pointer-fire|连续点动|出光按钮/);

    // 已连接且握手探测通过、无在途任务时，按钮恢复可用
    const readyJogHtml = getReadyJogHtml();
    assert.equal((readyJogHtml.match(/role="radio"/g) || []).length, 5);
    assert.doesNotMatch(readyJogHtml, /<button(?=[^>]*role="radio")[^>]*disabled/);
    for (const id of ["laser-jog-x-minus", "laser-jog-x-plus", "laser-jog-y-plus", "laser-jog-y-minus", "laser-jog-set-origin", "laser-jog-unlock", "laser-jog-home", "laser-jog-return-origin"]) {
      const button = readyJogHtml.match(new RegExp('<button[^>]*id="' + id + '"[^>]*>'));
      assert.ok(button, id);
      assert.doesNotMatch(button[0], /disabled/, id);
    }

    // 2. 数字孪生遥测卡顶部接入与工作台一致的连接摘要（方式 · 地址 · 状态）与「修改连接」按钮，main.jsx 传入 openConnectionModal
    const twinHtml = getTwinHtml();
    assert.match(twinHtml, /id="twin-conn-summary"/);
    assert.match(twinHtml, /id="twin-open-connection"[\s\S]*?修改连接/);
    assert.match(twinHtml, /已连接/);
    const shellSrc = readFileSync(path.join(srcRoot, "app/AppShell.jsx"), "utf8");
    assert.match(shellSrc, /<TwinSheet[\s\S]*?onOpenConnection=\{openConnectionModal\}/);
    });

    // ---------- B6 ----------
    await t.test("B6：设置分组折叠摘要与 JevSettingsSection SSR 渲染（账本摘要与开关）", async () => {
    const secHtml = renderToStaticMarkup(
      React.createElement(FoldHeader, {
        variant: "section",
        id: "settings-port",
        title: "服务监听端口 (Web Port)",
        summary: "端口 9666",
        defaultOpen: false,
      }),
    );
    assert.match(secHtml, /<span class="m-fold-summary" data-fold-summary="true">端口 9666<\/span>/);

    // Jev 一节抽成独立组件（2026-11-26），核对绑定状态与开关
    const jevInitialHtml = renderToStaticMarkup(
      React.createElement(JevSettingsSection, { frame: "settings" }),
    );
    assert.match(jevInitialHtml, /id="settings-jev"/, "偏好设置中的 Jev 折叠区必须带 settings-jev 锚点");
    assert.match(jevInitialHtml, /<span class="m-disclosure-sum">[^<]+<\/span>/, "settings-jev 必须向折叠头传入当前值摘要");
    assert.doesNotMatch(jevInitialHtml, /type="password"|保存并测试|删除 Jev API Key/);
    assert.match(jevInitialHtml, /settings-jev-enabled/);
    assert.match(jevInitialHtml, /data-slot-configurator="laser_feedback"/, "加工反馈原地嵌入 InlineSlotConfigurator");
    assert.doesNotMatch(jevInitialHtml, /去账本|账本/, "零账本黑话，不再跨页跳转");
    const configuredHtml = await renderJevAfterStatus(JevSettingsSection, { frame: "settings" }, {
      enabled: true, configured: true, model: "jev-latest", source: "registry_typesafe", provider: "TypeSafe", reason: "",
    });
    assert.match(configuredHtml, /已启用 · TypeSafe · jev-latest/);
    assert.doesNotMatch(configuredHtml, /type="password"/);
    const jevVoiceHtml = renderToStaticMarkup(
      React.createElement(JevSettingsSection, { frame: "voice" }),
    );
    assert.match(jevVoiceHtml, /Jev 加工反馈判断/);
    assert.doesNotMatch(jevVoiceHtml, /查看 Jev API Key|隐藏 Jev API Key|settings-btn-3/);

    for (const rel of ["features/settings/PhoneLinkSection.jsx", "features/settings/ExportSettingsSection.jsx"]) {
      const src = readFileSync(path.join(srcRoot, rel), "utf8");
      assert.doesNotMatch(src, /FoldHeader|m-fold/);
      assert.match(src, /m-settings-body/);
      if (rel.endsWith("ExportSettingsSection.jsx")) assert.match(src, /G 码下载/);
    }
    for (const rel of ["features/settings/ProcessTraceSection.jsx"]) {
      const src = readFileSync(path.join(srcRoot, rel), "utf8");
      assert.match(src, /<(?:FoldHeader|Disclosure)[^>]*summary=/, `${rel} 的折叠标题须带当前值摘要`);
    }
    });

    // ---------- B7 ----------
    await t.test("B7：加工反馈症状快捷胶囊与工作台自动展开", () => {
    assert.deepEqual(FEEDBACK_SYMPTOM_CHIPS, ["刻太浅", "发黑过焦", "没切透", "边缘断线", "毛边"]);
    assert.equal(applyFeedbackChip("", "刻太浅"), "刻太浅");
    assert.equal(applyFeedbackChip("刻太浅", "边缘断线"), "刻太浅，边缘断线");
    assert.equal(applyFeedbackChip("刻太浅，边缘断线", "刻太浅"), "刻太浅，边缘断线");

    const panelHtml = renderToStaticMarkup(
      React.createElement(FeedbackPanel, { workflowId: "wf-1", disabled: false, onAdopt: () => {} }),
    );
    for (const chip of FEEDBACK_SYMPTOM_CHIPS) {
      assert.ok(panelHtml.includes(`<span>${chip}</span>`));
    }
    const chipsPos = panelHtml.indexOf("常见症状快捷选择");
    const textareaPos = panelHtml.indexOf("<textarea");
    assert.ok(chipsPos > 0 && textareaPos > chipsPos, "症状快捷胶囊须排在反馈输入框上方");

    const records = readFileSync(path.join(srcRoot, "features/device/LaserRecords.jsx"), "utf8");
    assert.match(records, /activeTool !== "gcode" && workflow\?\.workflow_id && \([\s\S]*<FeedbackPanel/);
    assert.match(records, /disabled=\{!preview.canActOnPreview \|\| framing.framingBusy \|\| send.isJobActive\}/);
    });

    // ---------- B8 ----------
    await t.test("B8：对刀起点徽章、确认提示与弹窗结构", () => {
    assert.equal(inferOriginKind("center"), "center");
    assert.equal(inferOriginKind("lower_left"), "lower_left");
    assert.equal(inferOriginKind("开刻前把激光头移到木牌中心"), "center");
    assert.equal(inferOriginKind("开刻前把激光头对准作品左下角"), "lower_left");
    assert.equal(inferOriginKind("按两点对位：把激光头停在第 2 个对位标记上"), "point2");

    const centerSvg = renderToStaticMarkup(React.createElement(OriginBadge, { origin: "center" }));
    const lowerLeftSvg = renderToStaticMarkup(React.createElement(OriginBadge, { origin: "lower_left" }));
    assert.match(centerSvg, /data-origin="center"/);
    assert.match(centerSvg, /cx="10" cy="10" r="2\.2"/);
    assert.match(lowerLeftSvg, /data-origin="lower_left"/);
    assert.match(lowerLeftSvg, /cx="4\.5" cy="15\.5" r="2\.2"/);

    assert.match(renderMake("text"), /正中间/);
    assert.match(renderMake("image", { imageOrigin: "lower_left" }), /左下角/);
    assert.match(drawSrc, /id="draw-dock-origin"[\s\S]*?<OriginBadge/);

    const drawConfirmHtml = renderToStaticMarkup(
      React.createElement(SendConfirmDialog, {
        summary: { material: "椴木", thickness_mm: 3, mode: "vector", actual_width_mm: 40, actual_height_mm: 20, line_count: 10, estimated_seconds: 5 },
        originNote: "",
        target: "<device-ip>:23",
        sdAvailable: true,
        busy: false,
        sendAllowed: true,
        onCancel: () => {},
        onConfirm: () => {},
      }),
    );
    assert.match(drawConfirmHtml, /id="draw-confirm-origin"[\s\S]*?data-origin="lower_left"/);

    const promptCenter = workbenchConfirmSendPrompt({
      workflow: { artifacts: { origin: "center", origin_note: "开刻前把激光头移到木牌中心", gcode_sha256: "abc" } },
      material: "椴木",
      thickness: "3",
      targetLabel: "<device-ip>:23",
    });
    assert.equal(promptCenter.origin, "center");

    const promptLowerLeft = workbenchConfirmSendPrompt({
      workflow: { artifacts: { origin: "lower_left", origin_note: "开刻前把激光头移到图片左下角", gcode_sha256: "def" } },
      material: "椴木",
      thickness: "3",
      targetLabel: "<device-ip>:23",
    });
    assert.equal(promptLowerLeft.origin, "lower_left");

    const unsubscribe = subscribe(() => {});
    try {
      void showConfirm(promptCenter.message, { title: promptCenter.title, origin: promptCenter.origin });
      assert.equal(getCurrentDialog()?.origin, "center");
      assert.doesNotThrow(() => renderToStaticMarkup(React.createElement(AppDialogHost)));
      const appDialogSrc = readFileSync(path.join(srcRoot, "ui/AppDialog.jsx"), "utf8");
      assert.match(appDialogSrc, /app-dialog-origin-line[\s\S]*?<OriginBadge origin=\{dialog\.origin\}/);
      assert.doesNotMatch(appDialogSrc, /app-dialog-tag/, "提示框标题旁不再叠加重复的英文状态徽章");
    } finally {
      resetDialogs();
      unsubscribe();
    }
    });

    // ---------- 2026-11-24 界面细节与单位收口 ----------
    await t.test("回归 1–5：单位收口、3D 摆位折叠、退出弹窗、顶栏与底部抽屉", async () => {
    const paramsHtml = getParamsHtml();
    const navHtml = getNavHtml();
    const twinHtml = getTwinHtml();
    const { AddMaterialSheet } = await server.ssrLoadModule("/src/features/materials/AddMaterialSheet.jsx");
    const { CloseConfirmModal } = await server.ssrLoadModule("/src/app/CloseConfirmModal.jsx");
    const { ShellTopBar } = await server.ssrLoadModule("/src/app/ShellChrome.jsx");
    const { SendOverlay } = await server.ssrLoadModule("/src/app/SendOverlay.jsx");
    const { formatTwinWorkflowLabel } = await server.ssrLoadModule("/src/features/twin/DeviceTwin.jsx");

    const newMatHtml = renderToStaticMarkup(React.createElement(AddMaterialSheet, { open: true }));
    assert.match(newMatHtml, /data-testid="add-material-thickness"/);
    assert.match(paramsHtml, /mm\/min/);

    // 2. 数字孪生：3D 摆位默认收起并注明不影响实际 G-code；任务标签展示内容摘要且不裸露 workflow_id；无 $CD 与 LINE 残留
    assert.match(twinHtml, /<details class="m-twin-fold" id="twin-scene-layout">/);
    assert.doesNotMatch(twinHtml, /id="twin-scene-layout"[^>]*open/);
    assert.match(twinHtml, /3D 摆位预览（仅影响仿真画面）/);
    assert.match(twinHtml, /不改动实际 G-code 刀路/);
    assert.doesNotMatch(twinHtml, /翼宿 V1\.0 演示刀路|\$CD|LINE \d+/);
    assert.doesNotMatch(twinSrc, /\$CD/);
    assert.equal(
      formatTwinWorkflowLabel(
        { workflow_id: "wf_secret_uuid_123", status: "preview_ready", input: { text: "平安喜乐", material: "椴木", thickness_mm: 3 } },
        { includeStatus: true },
      ),
      "文字“平安喜乐” · 椴木 3mm · 预览就绪",
    );
    assert.equal(
      formatTwinWorkflowLabel({ workflow_id: "wf_secret_uuid_456", source_type: "draw", artifacts: { material: "亚克力", thickness_mm: 2 } }),
      "画板图形 · 亚克力 2mm",
    );

    // 3. 关闭窗口弹窗：去“杀死进程”黑话，指出新的设置入口
    const closeModalHtml = renderToStaticMarkup(
      React.createElement(CloseConfirmModal, { visible: true, onClose: () => {}, onConfirm: () => {} }),
    );
    assert.doesNotMatch(closeModalHtml, /杀死进程|右上角设置/);
    assert.match(closeModalHtml, /停止激光任务与语音服务并直接退出程序/);
    assert.match(closeModalHtml, /「设置 → 关窗口时」/);
    assert.doesNotMatch(navHtml, /窗口右上角/);

    // 4. 新外壳顶栏、实验室与发送覆盖层去掉重复英文小标，画板根节点不再嵌套 <main>
    const topHtml = renderToStaticMarkup(
      React.createElement(ShellTopBar, { activeTab: "device", onNavigate: () => {}, onEmergencyStop: () => {} }),
    );
    assert.match(topHtml, /id="nav-estop"/);
    assert.doesNotMatch(topHtml, /DIGITAL TWIN 3D|LASER FORGE/);
    assert.doesNotMatch(paramsHtml, />(Raster|Outline|Cut)<\/small>|Passes/);
    assert.match(paramsHtml, /走几遍/);
    const overlaySendingHtml = renderToStaticMarkup(
      React.createElement(SendOverlay, { visible: true, status: "sending", onCancel: () => {}, onClose: () => {} }),
    );
    assert.doesNotMatch(overlaySendingHtml, /STATUS SENDING/);
    assert.match(overlaySendingHtml, /正在与控制器通信，请勿关闭页面/);
    assert.doesNotMatch(drawSrc, /<main\s+className="app-shell/);

    // 5. 选择框、顶栏待审批提醒胶囊、底部抽屉可折叠与加工内容按钮对齐
    const localModelsSrc = readFileSync(path.join(srcRoot, "features/voice/builtin/LocalModelsGroup.jsx"), "utf8");
    const consoleSrc = readFileSync(path.join(srcRoot, "shared/workbench/ConsoleDrawer.jsx"), "utf8");

    assert.match(localModelsSrc, /<SchemeCardsSection/, "本地模型顶部统一由 SchemeCardsSection 提供整套方案切换");
    assert.doesNotMatch(localModelsSrc, /ModelPairingGuide/, "旧版重复的按场景选模型折叠条已收口至一键套用方案");

    const topBadgeHtml = renderToStaticMarkup(
      React.createElement(ShellTopBar, {
        activeTab: "home",
        onNavigate: () => {},
        onEmergencyStop: () => {},
        approvalsEnabled: true,
        approvalCount: 3,
      }),
    );
    assert.match(topBadgeHtml, /id="nav-approvals"/, "新顶栏在有待审批请求时展示醒目提醒胶囊");
    assert.match(topBadgeHtml, /3 个请求等你同意/, "待审批胶囊清晰显示数量");

    const drawerTabsHtml = renderToStaticMarkup(
      React.createElement(ConsoleDrawer, { logs: [], onClear: () => {}, mcpStatus: { configured: true, connected: true } }),
    );
    assert.match(drawerTabsHtml, /role="radiogroup" aria-label="查看记录"/);
    assert.match(drawerTabsHtml, /role="radio" aria-checked="true"[^>]*><span>终端/);
    assert.doesNotMatch(consoleSrc, /borderRadius:\s*"50%"|var\(--laser-green/, "网关状态点与文字颜色已迁入样式表");
    assert.match(homeSrc, /tool === "draw" \? onNavigate\("\/draw"\) : onOpenMake/);
    });

    // 6. 2026-11-26 校准矩阵网格响应式按钮、按钮基类补齐与后台隐藏标签轮询门禁
    await t.test("回归 6–7：校准矩阵状态与全站能力门禁", async () => {
    const twinHtml = getTwinHtml();
    const { matrixPollOutcome } = await server.ssrLoadModule("/src/features/materials/materialLabState.js");
    const cancelled = matrixPollOutcome(null, { status: "cancelled", progress: { sent: 10, total: 30 } });
    assert.match(cancelled.status, /已取消.*请确认设备状态/);
    assert.doesNotMatch(cancelled.status, /已停止/);
    assert.equal(cancelled.sendState.lines_sent, 10);
    assert.equal(cancelled.sendState.total_lines, 30);
    assert.match(matrixPollOutcome(null, { status: "failed" }).status, /发送失败/);
    assert.match(matrixPollOutcome(null, { connectionLost: true }).status, /状态未知/);
    const gridHtml = renderToStaticMarkup(React.createElement(TestBurnBoard, {
      mode: "pick", selectedCellNumber: 1, onSelectCell() {},
      preview: { rows: 1, columns: 1, cells: [{ cell_number: 1, speed: 1500, power: 400 }] },
    }));
    assert.match(gridHtml, /aria-pressed="true"[^>]*is-selected/);
    assert.match(gridHtml, /已选第 1 格/);

    for (const rel of [
      "shared/engrave/components/FillFields.jsx",
      "features/voice/VoiceAgentCard.jsx",
      "features/voice/VoiceHomeCard.jsx",
      "features/voice/VoiceHomeApprovalCard.jsx",
      "features/voice/VoiceContextCard.jsx",
    ]) {
      const src = readFileSync(path.join(srcRoot, rel), "utf8");
      assert.doesNotMatch(src, /className="btn-ghost"|className="btn-link"/, `${rel} 不得遗留缺 .btn 基类或未定义的 .btn-link 类名`);
    }
    const voicePageSrc = readFileSync(path.join(srcRoot, "features/voice/ExtensionPages.jsx"), "utf8");
    assert.match(voicePageSrc, /<VoiceMcpCard defaultOpen=\{false\} active \/>/);
    assert.match(voicePageSrc, /<VoiceAgentCard\s+active\s+strictEnabled=\{[^}]+\}\s+onEnableStrict=\{toggleStrict\}\s*\/>/);
    const agentSrc = readFileSync(path.join(srcRoot, "features/voice/VoiceAgentCard.jsx"), "utf8");
    assert.match(agentSrc, /if \(loadedRef\.current && !document\.hidden\) void refreshRef\.current\(true\);/, "切回扩展标签时立即刷新一次 Agent 状态");

    // 7. 2026-11-26 全站能力门禁：没有的功能不显示，有的才显示
    const cutParamsHtml = getParamsHtml({ mode: "cut" });
    assert.doesNotMatch(cutParamsHtml, /recipe-interval-stepper/, "非光栅模式隐藏线距");
    const { buildDetailPurposeRows } = await server.ssrLoadModule("/src/features/materials/materialHelpers.js");
    const { modeOptionsForThickness } = await server.ssrLoadModule("/src/features/materials/materialLabState.js");
    const surface = buildDetailPurposeRows({ thicknessKey: "surface", materialName: "椴木" });
    assert.deepEqual(surface.rows.map((item) => item.mode), ["outline", "raster", "photo"], "表面通用条目隐藏切断");
    assert.ok(!modeOptionsForThickness("surface").some((item) => item.id === "cut"), "表面通用试刻不列出切断模式");
    const intervalSheet = renderToStaticMarkup(React.createElement(TestBurnSheet, {
      open: true,
      material: "椴木",
      thickness: "3",
      library: { materials: { 椴木: { thicknesses: { 3: {} } } }, readOnly: false },
      machine: { connected: false, registeredMachine: null, target: "", limits: {} },
      testBurn: {
        running: false, matrixTestType: "interval", matrixMode: "raster",
        matrixRows: 5, matrixCols: 5, matrixIntervalCount: 9, matrixIntervalMin: 0.08, matrixIntervalMax: 0.16,
        estimate: { widthMm: 60, heightMm: 20 },
      },
    }));
    assert.match(intervalSheet, /线距测试/);
    assert.equal((intervalSheet.match(/data-testid="test-burn-cell"/g) || []).length, 9);
    assert.doesNotMatch(intervalSheet, /最小功率|最小速度|行数|列数/, "线距测试隐藏功率/速度区间与矩阵行列数");
    const interval = renderToStaticMarkup(React.createElement(TestBurnBoard, {
      testType: "interval", intervalCount: 9,
    }));
    assert.equal((interval.match(/data-testid="test-burn-cell"/g) || []).length, 9);

    const file = renderMake("file", { uploadedGcodePath: "sample.nc" });
    assert.match(file, /按 G 码文件内参数执行/);
    assert.doesNotMatch(file, /厚度规格|调整库内参数|make-row-power/);
    const pass = { imageExtras: { ...DEFAULT_IMAGE_EXTRAS, passThrough: true } };
    assert.doesNotMatch(renderMake("image", pass) + renderMake("image", pass, true), /照片精细程度|行间距倍数/);

    assert.doesNotMatch(twinHtml, />Z 轴<|规划缓冲/, "2 轴机台与未上报 Bf 的固件不显示假 Z 轴与假 0/15 缓冲");
    assert.match(twinHtml, /默认 100/);
    });

    // 8. 2026-11-26 创作画板行程动态联动、运行态取消与断点续雕门禁、实验室脏状态提示、弹窗 Tab 焦点循环
    await t.test("回归 8–9：画板行程联动、取消/续雕门禁、焦点循环与网格排版", async () => {
    const imgToolHtml = renderMake("image");
    const readyJogHtml = getReadyJogHtml();
    const { DrawMaterialCard } = await server.ssrLoadModule("/src/features/draw/DrawMaterialCard.jsx");
    const { DrawSendCard } = await server.ssrLoadModule("/src/features/draw/DrawSendCard.jsx");
    const { resolveModalTabWrap } = await server.ssrLoadModule("/src/ui/useModalFocusTrap.js");

    const drawMat220Html = renderToStaticMarkup(
      React.createElement(DrawMaterialCard, {
        panel: "size",
        form: {
          material: "椴木",
          thickness_mm: "3",
          width_mm: "",
          height_mm: "",
          image_strategy: "raster",
          vector_style: "outline",
          image_mode: "auto",
          line_interval_scale: "",
          halftone_cell_mm: "",
          halftone_angle_deg: "",
          gray_min_power_percent: "10",
          vector_simplify_factor: "3",
        },
        updateForm: () => {},
        drawMode: "vector",
        engraveRoute: "vector",
        setEngraveRoute: () => {},
        applyImageQualityPreset: () => {},
        materialLibrary: [],
        materialMode: "custom",
        materialSelectValue: "__custom__",
        handleMaterialSelectChange: () => {},
        handleThicknessSelectChange: () => {},
        handleReturnToLibrary: () => {},
        refreshMaterialLibrary: () => {},
        selectedOnly: false,
        setSelectedOnly: () => {},
        selectionKey: "",
        fillSettings: {},
        updateFillSettings: () => {},
        materialApplied: [],
        materialLayer: null,
        saveFillToMaterial: () => {},
        hasRec: false,
        customParams: false,
        setCustomParams: () => {},
        maxWidthMm: 220,
        maxHeightMm: 180,
      }),
    );
    assert.match(drawMat220Html, /<input(?=[^>]*id="draw-width-mm")(?=[^>]*max="220")[^>]*placeholder="自动 \(≤220\)"/);
    assert.match(drawMat220Html, /<input(?=[^>]*id="draw-height-mm")(?=[^>]*max="180")[^>]*placeholder="自动 \(≤180\)"/);

    const drawMatManualHtml = renderToStaticMarkup(
      React.createElement(DrawMaterialCard, {
        panel: "size",
        form: {
          material: "椴木",
          thickness_mm: "3",
          width_mm: "",
          height_mm: "",
          image_strategy: "raster",
          vector_style: "outline",
          image_mode: "auto",
          line_interval_scale: "",
          halftone_cell_mm: "",
          halftone_angle_deg: "",
          gray_min_power_percent: "10",
          vector_simplify_factor: "3",
        },
        updateForm: () => {},
        drawMode: "vector",
        engraveRoute: "vector",
        setEngraveRoute: () => {},
        applyImageQualityPreset: () => {},
        materialLibrary: [],
        materialMode: "custom",
        materialSelectValue: "__custom__",
        handleMaterialSelectChange: () => {},
        handleThicknessSelectChange: () => {},
        handleReturnToLibrary: () => {},
        refreshMaterialLibrary: () => {},
        selectedOnly: false,
        setSelectedOnly: () => {},
        selectionKey: "",
        fillSettings: {},
        updateFillSettings: () => {},
        materialApplied: [],
        materialLayer: null,
        saveFillToMaterial: () => {},
        hasRec: false,
        customParams: false,
        setCustomParams: () => {},
        maxWidthMm: 400,
        maxHeightMm: 300,
        workspaceLimits: {
          x_travel_mm: 400,
          y_travel_mm: 300,
          z_travel_mm: 20,
          sources: { x: "manual", y: "manual", z: "default" },
          hardware: { x: 300, y: 200, z: null },
          has_manual: true,
          has_hardware: true,
        },
        onResetManualLimits: () => {},
      }),
    );
    assert.match(drawMatManualHtml, /当前机器行程[\s\S]*?手填 400×300 mm/);
    assert.match(drawMatManualHtml, /id="draw-restore-hardware-limits"[\s\S]*?恢复为固件值/);
    assert.match(drawMatManualHtml, /大于固件报告的 300×200 mm，发送时仍按固件行程拦截/);

    const twinPeripheralsHtml = getTwinPeripheralsHtml();
    assert.match(twinPeripheralsHtml, /Z 轴/, "FluidNC features.axes 含 z 时渲染 Z 轴行");
    assert.match(twinPeripheralsHtml, /气泵：已接线/);
    assert.match(twinPeripheralsHtml, /0=0% 500=30% 1000=100%/);
    assert.match(twinPeripheralsHtml, /固件 speed_map 非线性，MOSS 按 \$30 线性换算的功率百分比与实际出光可能不一致/);

    const baseSendProps = {
      form: { connection_mode: "network", network_host: "<device-ip>", network_telnet_port: "23" },
      busy: false,
      excalidrawAPI: {},
      workflowId: "draw-1",
      web: { gcode_download_url: "/preview?path=draw-1.gcode" },
      jobSummary: { actual_width_mm: 40, actual_height_mm: 20, can_send: true },
      previewStale: false,
      hostReady: true,
      canActOnWorkflow: true,
      canConfirmSend: true,
      summaryAllowsSend: true,
      framingShape: "box",
      setFramingShape: () => {},
      motionPayload: {},
      setStatus: () => {},
      generatePreview: () => {},
      openSendConfirmation: () => {},
      resumeWorkflow: () => {},
      runFraming: () => {},
      cancelWorkflow: () => {},
      adoptRegistered: () => {},
      adoptFeedbackWorkflow: () => {},
      downloadFromUrl: () => {},
    };
    const previewReadySendHtml = renderToStaticMarkup(
      React.createElement(DrawSendCard, {
        ...baseSendProps,
        result: { result: { status: "preview_ready" } },
      }),
    );
    assert.doesNotMatch(previewReadySendHtml, /id="draw-cancel-job-btn"|取消任务/, "仅生成预览尚未发送时不显示取消任务按钮");
    assert.doesNotMatch(previewReadySendHtml, /id="draw-resume-send-btn"/);

    const runningSendHtml = renderToStaticMarkup(
      React.createElement(DrawSendCard, {
        ...baseSendProps,
        result: { result: { status: "running", send_result: { lines_sent: 12, total_lines: 100 } } },
      }),
    );
    assert.match(runningSendHtml, /id="draw-cancel-job-btn"[\s\S]*?取消任务/, "运行态显示取消任务按钮");
    assert.doesNotMatch(runningSendHtml, /id="draw-resume-send-btn"/);

    const { isDrawJobActive } = await server.ssrLoadModule("/src/features/draw/DrawSendCard.jsx");
    const cancelledSendHtml = renderToStaticMarkup(
      React.createElement(DrawSendCard, {
        ...baseSendProps,
        result: {
          result: {
            status: "cancelled",
            send_result: {
              can_resume: true,
              resumable_from_line: 25,
              lines_completed: 25,
              lines_sent: 28,
              total_lines: 100,
              resume_boundary_source: "device_hold_ln",
              mode: "stream",
            },
          },
        },
      }),
    );
    assert.doesNotMatch(cancelledSendHtml, /id="draw-cancel-job-btn"/, "已取消终态隐藏取消任务按钮");
    assert.match(
      cancelledSendHtml,
      /id="draw-resume-send-btn"[\s\S]*?从第 26 行继续加工 \(断点续雕\)/,
      "中断有精确完成边界时按 resumable_from_line + 1 显示第 26 行续雕（而非 lines_sent + 1 的第 29 行）",
    );

    const failedSendHtml = renderToStaticMarkup(
      React.createElement(DrawSendCard, {
        ...baseSendProps,
        result: {
          result: {
            status: "failed",
            send_result: {
              can_resume: true,
              resumable_from_line: 25,
              lines_completed: 25,
              lines_sent: 28,
              total_lines: 100,
              resume_boundary_source: "device_hold_ln",
            },
          },
        },
      }),
    );
    assert.doesNotMatch(failedSendHtml, /id="draw-resume-send-btn"/, "failed 状态隐藏续雕按钮");

    const unprovenCancelledHtml = renderToStaticMarkup(
      React.createElement(DrawSendCard, {
        ...baseSendProps,
        result: {
          result: {
            status: "cancelled",
            send_result: {
              can_resume: false,
              resumable_from_line: 0,
              lines_sent: 28,
              total_lines: 100,
              resume_boundary_source: "unproven",
            },
          },
        },
      }),
    );
    assert.doesNotMatch(unprovenCancelledHtml, /id="draw-resume-send-btn"/, "无设备 Hold Ln 边界时隐藏续雕按钮");

    // 严格模式审批与 HTTP 0 状态未知时取消任务按钮门禁（G4）
    assert.equal(
      isDrawJobActive({
        result: { result: { status: "preview_ready" } },
        workflowId: "draw-1",
        jobStatusUnknown: false,
        activeJobs: [],
      }),
      false,
      "严格模式尚未批准执行前不显示取消任务按钮",
    );
    assert.equal(
      isDrawJobActive({
        result: { result: { status: "preview_ready" } },
        workflowId: "draw-1",
        jobStatusUnknown: false,
        activeJobs: [{ job_id: "draw-1" }],
      }),
      true,
      "严格模式批准后 activeJobs 出现该任务即判定运行中",
    );
    const approvedActiveSendHtml = renderToStaticMarkup(
      React.createElement(DrawSendCard, {
        ...baseSendProps,
        result: { result: { status: "preview_ready" } },
        activeJobs: [{ job_id: "draw-1" }],
      }),
    );
    assert.match(approvedActiveSendHtml, /id="draw-cancel-job-btn"[\s\S]*?取消任务/, "严格模式批准开跑后显示取消任务按钮");

    const unknownSendHtml = renderToStaticMarkup(
      React.createElement(DrawSendCard, {
        ...baseSendProps,
        result: { result: { status: "preview_ready" } },
        jobStatusUnknown: true,
      }),
    );
    assert.match(unknownSendHtml, /id="draw-cancel-job-btn"[\s\S]*?取消任务/, "请求结果未知（HTTP 0 / 轮询失联）时保留取消任务按钮");
    assert.match(unknownSendHtml, /状态未知，请到设备旁确认/, "F6：jobStatusUnknown 时进度头显示状态未知提示");
    assert.doesNotMatch(unknownSendHtml, /<b>正在刻<\/b>/, "F6：状态未知时不得声称正在刻");

    const explicitUnknownSendHtml = renderToStaticMarkup(
      React.createElement(DrawSendCard, {
        ...baseSendProps,
        result: { result: { status: "unknown" } },
      }),
    );
    assert.match(explicitUnknownSendHtml, /状态未知，请到设备旁确认/, "F6：status=unknown 时显示状态未知提示");
    assert.doesNotMatch(explicitUnknownSendHtml, /<b>正在刻<\/b>/);
    assert.match(runningSendHtml, /<b>正在刻<\/b>/);

    const recipeSource = readFileSync(path.join(srcRoot, "features/materials/MaterialRecipeSheet.jsx"), "utf8");
    assert.match(recipeSource, /if \(!editedParams\)\s*\{\s*applyFromLibrary/, "切换保存位置不得覆盖已手调参数");

    const btnA = { id: "a" };
    const btnB = { id: "b" };
    const fakeDialog = {
      querySelectorAll: () => [btnA, btnB],
      contains: (el) => el === btnA || el === btnB,
    };
    assert.equal(resolveModalTabWrap({ dialogEl: fakeDialog, activeElement: btnB, shiftKey: false }), btnA);
    assert.equal(resolveModalTabWrap({ dialogEl: fakeDialog, activeElement: btnA, shiftKey: true }), btnB);
    assert.equal(resolveModalTabWrap({ dialogEl: fakeDialog, activeElement: btnA, shiftKey: false }), null);
    assert.equal(resolveModalTabWrap({ dialogEl: fakeDialog, activeElement: {}, shiftKey: false }), btnA);

    // 9. 2026-11-26 雕刻工作台与跨页各卡片选择框排列、两列网格、点动步长 select-input 类名与反馈卡去重标题契约
    assert.match(imgToolHtml, /成品宽度/);
    assert.match(readyJogHtml, /aria-label="每次移动多少毫米"/);
    const panelNoHeadHtml = renderToStaticMarkup(
      React.createElement(FeedbackPanel, { workflowId: "wf-1", showHeading: false, disabled: false, onAdopt: () => {} }),
    );
    assert.doesNotMatch(panelNoHeadHtml, /<h3>/, "工作台反馈卡内嵌 FeedbackPanel 时隐藏重复的二级加工反馈标题");
    const drawRasterHtml = renderToStaticMarkup(
      React.createElement(DrawMaterialCard, {
        form: {
          material: "椴木",
          thickness_mm: "3",
          width_mm: "",
          height_mm: "",
          image_strategy: "raster",
          vector_style: "outline",
          image_mode: "auto",
          line_interval_scale: "1",
          halftone_cell_mm: "",
          halftone_angle_deg: "",
          gray_min_power_percent: "10",
          vector_simplify_factor: "3",
        },
        updateForm: () => {},
        drawMode: "raster",
        engraveRoute: "image",
        setEngraveRoute: () => {},
        applyImageQualityPreset: () => {},
        materialLibrary: [],
        materialMode: "custom",
        materialSelectValue: "__custom__",
        handleMaterialSelectChange: () => {},
        handleThicknessSelectChange: () => {},
        handleReturnToLibrary: () => {},
        refreshMaterialLibrary: () => {},
        selectedOnly: false,
        setSelectedOnly: () => {},
        selectionKey: "",
        fillSettings: {},
        updateFillSettings: () => {},
        materialApplied: [],
        materialLayer: null,
        saveFillToMaterial: () => {},
        hasRec: false,
        customParams: false,
        setCustomParams: () => {},
        maxWidthMm: 100,
        maxHeightMm: 100,
      }),
    );
    assert.match(drawRasterHtml, /id="draw-image-options"[\s\S]*?id="draw-image-mode"[\s\S]*?id="draw-image-interval-scale"/, "转换方式与行间距倍数收在同一段里");
    });

    // 10. 2026-11-29 跨页排版修复：材料库三按钮换行防截断、内置语音地址双行拆分、吸顶遮挡间距、孪生指标标题全宽与窄窗徽章防竖排
    await t.test("回归 10–13：跨页排版、可见性上下文、F4/F7 护栏", async () => {
    const twinPeripheralsHtml = getTwinPeripheralsHtml();
    const { BuiltinServicePanel } = await server.ssrLoadModule("/src/features/voice/builtin/BuiltinServicePanel.jsx");
    const { voiceBindingSummary } = await server.ssrLoadModule("/src/voiceState/sections.js");
    const svcOtaHtml = renderToStaticMarkup(
      React.createElement(BuiltinServicePanel, {
        builtin: {
          status: {
            running: true,
            mode: "chat",
            ws_port: 8000,
            http_port: 8003,
            ota_url: "http://moss.local:8003/xiaozhi/ota/",
            ota_ip_url: "http://192.168.1.20:8003/xiaozhi/ota/",
            sessions: [],
          },
          busy: false,
          act: () => {},
        },
      }),
    );
    assert.match(svcOtaHtml, /data-ota-list="true"[\s\S]*?data-ota-row="primary"[\s\S]*?id="voice-builtin-ota"[\s\S]*?id="voice-builtin-usb-provision"[\s\S]*?data-ota-row="fallback"[\s\S]*?id="voice-builtin-ota-ip"/, "内置服务固定 OTA 地址与备用局域网 IP 拆分为上下独立行");

    assert.equal(voiceBindingSummary({ binding_mode: "registry_ref", protocol: "dashscope", model_id: "qwen3-tts-flash", valid: true }), "qwen3-tts-flash");

    const twinCss = readFileSync(path.join(srcRoot, "features/twin/TwinSheet.css"), "utf8");
    assert.match(twinCss, /label\.m-twin-metric-field\s*>\s*span\s*\{[\s\S]*?grid-column:\s*1\s*\/\s*-1/, "数字孪生参数标题独占首行全宽避免省略截断");

    // 11. 2026-12-02 前端交互打磨回归：可见性上下文、账本绑定、排障文案、功率映射与机械编号选择器清理
    const { VoiceSurfaceVisibleContext, VoiceGroup, useVoiceSurfaceVisible } = await server.ssrLoadModule("/src/ui/VoiceLayout.jsx");
    function SurfaceProbe() {
      const vis = useVoiceSurfaceVisible();
      return React.createElement("span", { "data-vis": String(vis) });
    }
    const openGroupHtml = renderToStaticMarkup(
      React.createElement(
        VoiceSurfaceVisibleContext.Provider,
        { value: true },
        React.createElement(VoiceGroup, { id: "probe-open", title: "展开分组", defaultOpen: true, persistFold: false }, React.createElement(SurfaceProbe)),
      ),
    );
    assert.match(openGroupHtml, /data-vis="true"/, "可见标签内展开的 VoiceGroup 向子树暴露 visible=true");
    const closedGroupHtml = renderToStaticMarkup(
      React.createElement(
        VoiceSurfaceVisibleContext.Provider,
        { value: true },
        React.createElement(VoiceGroup, { id: "probe-closed", title: "测试分组", defaultOpen: false, persistFold: false }, React.createElement(SurfaceProbe)),
      ),
    );
    assert.match(closedGroupHtml, /data-vis="false"/, "折叠的 VoiceGroup 向子树暴露 visible=false");

    const { BuiltinModelGroup } = await server.ssrLoadModule("/src/features/voice/builtin/BuiltinModelGroup.jsx");
    const renderBinding = (voice_llm) => renderToStaticMarkup(React.createElement(BuiltinModelGroup, {
      section: "llm", builtin: { status: { registry_bindings: { voice_llm } } },
    }));
    const empty = renderBinding({ binding_mode: "unbound" });
    assert.match(empty, /未绑定/);
    assert.match(empty, /aria-expanded="true"/);
    const active = renderBinding({ binding_mode: "registry_ref", valid: true, provider_name: "主账号", model_id: "deepseek-chat", fallback: { model_id: "backup" } });
    assert.match(active, /主账号 · deepseek-chat/);
    assert.match(active, /aria-expanded="false"/);
    // 备用模型名称显示在来源列表里正在绑定的那一行
    const registryStore = await server.ssrLoadModule("/src/shared/ai/aiRegistryStore.js");
    const seed = (registry_revision, data, slot) => registryStore.applyAiRegistryMutationResult({ registry_revision, data }, { sync: false, slot });
    try {
      await seed(1, {
        id: "p_main", name: "主账号", protocol: "openai_compat", enabled: true, base_url: "https://main.example/v1",
        key_requirement: "required", has_key: true, key_hint: null,
        models: ["deepseek-chat", "backup"].map((id) => ({ id, detected_capabilities: ["chat"], capability_overrides: null })),
      });
      await seed(2, {
        mode: "registry_ref", provider_id: "p_main", model_id: "deepseek-chat", extras: {},
        fallback: { provider_id: "p_main", model_id: "backup" },
      }, "voice_llm");
      const row = renderBinding({ binding_mode: "registry_ref", valid: true, provider_name: "主账号", model_id: "deepseek-chat" })
        .match(/data-source-row="p_main".*?<\/li>|data-source-row="p_main".*/s)[0];
      assert.match(row, /备用 backup/, "来源列表要写出备用模型");
    } finally {
      registryStore.resetAiRegistryStoreForTests();
    }
    const broken = renderBinding({ binding_mode: "corrupted", reason: "绑定损坏" });
    assert.match(broken, /绑定损坏/);
    for (const html of [empty, active, broken]) {
      assert.match(html, /data-slot-configurator="voice_llm"/, "大模型卡片原地嵌入 InlineSlotConfigurator");
      assert.match(html, /管理全部密钥/, "保留管理全部密钥抽屉入口");
      assert.doesNotMatch(html, /voice-registry-goto-llm|去账本|账本|type="password"|测试并使用|新增供应商/);
    }

    assert.match(twinPeripheralsHtml, /功率映射：<code>0=0% 500=30% 1000=100%<\/code>/, "固件 speed_map 标签改为直白中文「功率映射」");

    // 12. 体检审查补充：分组/折叠框收起停麦与不开播、材料矩阵确认后重查过期
    const benchRecSrc = readFileSync(path.join(srcRoot, "features/voice/builtin/useBenchRecordings.js"), "utf8");
    assert.match(benchRecSrc, /const surfaceVisible = useVoiceSurfaceVisible\(\);/);
    assert.match(benchRecSrc, /const visible = Boolean\(active && surfaceVisible\);/);
    const aiBenchSrc = readFileSync(path.join(srcRoot, "features/voice/builtin/AiBenchAssistantCard.jsx"), "utf8");
    assert.match(aiBenchSrc, /onOpenChange=\{setAdvancedOpen\}/);
    assert.match(aiBenchSrc, /<BenchRecordingsSection builtin=\{builtin\} active=\{Boolean\(active && advancedOpen\)\} \/>/);

    const tracesSrc = readFileSync(path.join(srcRoot, "features/voice/builtin/useTraceTools.js"), "utf8");
    assert.match(tracesSrc, /if \(!surfaceVisible\)\s*\{\s*pendingAutoPlayKeyRef\.current = "";\s*return;\s*\}/, "收起状态下禁止自动开播录音");

    const testBurnSrc = readFileSync(path.join(srcRoot, "features/materials/useTestBurn.js"), "utf8");
    const sendMatrixFn = testBurnSrc.slice(
      testBurnSrc.indexOf("const handleSendMatrix = useCallback("),
      testBurnSrc.indexOf("const generateAndSend = useCallback("),
    );
    assert.ok(
      sendMatrixFn.indexOf("await showConfirm(") > 0
        && sendMatrixFn.indexOf("if (matrixStaleRef.current || matrixIdRef.current !== activeId)") > sendMatrixFn.indexOf("await showConfirm("),
      "标定矩阵发送在确认弹窗返回后必须重查 matrixStaleRef",
    );

    // 13. F4 / F7：焦点陷阱不抢模态外输入控件、切到发送浮层聚焦容器本身（tabIndex=-1）、设置页关闭安全提示折叠外常驻
    const {
      isExternalTextEntry,
      resolveModalInitialFocus,
      resolveModalCleanupFocus,
    } = await server.ssrLoadModule("/src/ui/useModalFocusTrap.js");
    const closeBtn = { id: "dismiss", focus: () => {} };
    const modalDialog = {
      contains: (el) => el === closeBtn,
      querySelector: () => closeBtn,
    };
    const extInput = { tagName: "INPUT", type: "text", disabled: false, readOnly: false, focus: () => {} };
    const extTextarea = { tagName: "TEXTAREA", disabled: false, readOnly: false, focus: () => {} };
    const extCheckbox = { tagName: "INPUT", type: "checkbox", disabled: false, focus: () => {} };
    assert.equal(isExternalTextEntry(extInput, modalDialog), true);
    assert.equal(isExternalTextEntry(extTextarea, modalDialog), true);
    assert.equal(isExternalTextEntry(extCheckbox, modalDialog), false, "复选框不算正在打字的文本框");
    assert.equal(
      resolveModalInitialFocus({ dialogEl: modalDialog, activeElement: extInput, preserveInputFocus: true }),
      null,
      "preserveInputFocus=true 且用户在模态外文本框输入时不抢焦点",
    );
    assert.equal(
      resolveModalInitialFocus({ dialogEl: modalDialog, activeElement: extCheckbox, preserveInputFocus: true }),
      closeBtn,
      "焦点不在模态外输入控件时正常聚焦首个可聚焦元素",
    );

    const cancelSendBtn = { id: "send-cancel", focus: () => {} };
    const attrs = new Map();
    const sendOverlayEl = {
      id: "send-overlay",
      classList: { contains: (cls) => cls === "send-overlay" },
      contains: (el) => el === cancelSendBtn,
      querySelector: () => cancelSendBtn,
      getAttribute: (name) => (attrs.has(name) ? attrs.get(name) : null),
      setAttribute: (name, val) => attrs.set(name, String(val)),
      focus: () => {},
    };
    const cleanupTarget = resolveModalCleanupFocus({
      topModal: sendOverlayEl,
      previousFocus: extInput,
      activeElement: {},
    });
    assert.equal(cleanupTarget, sendOverlayEl, "转入 SendOverlay 时聚焦浮层容器本身而非取消按钮");
    assert.equal(attrs.get("tabindex"), "-1", "SendOverlay 容器自动补齐 tabindex=-1");

    // Sheet 版 SendOverlay 的外层遮罩为 .m-scrim[data-modal-layer="sheet"]、内层才是 #send-overlay，上层弹窗收起时仍须聚焦内层 #send-overlay 容器而非内部按钮
    const innerAttrs = new Map([["tabindex", "-1"]]);
    const innerSendDialog = {
      id: "send-overlay",
      classList: { contains: () => false },
      contains: (el) => el === cancelSendBtn,
      getAttribute: (name) => (innerAttrs.has(name) ? innerAttrs.get(name) : null),
      setAttribute: (name, val) => innerAttrs.set(name, String(val)),
      focus: () => {},
    };
    const sheetSendScrim = {
      id: "",
      classList: { contains: (cls) => cls === "m-scrim" },
      contains: (el) => el === innerSendDialog || el === cancelSendBtn,
      querySelector: (sel) => (sel.includes("#send-overlay") ? innerSendDialog : cancelSendBtn),
    };
    assert.equal(
      resolveModalCleanupFocus({
        topModal: sheetSendScrim,
        previousFocus: extInput,
        activeElement: {},
      }),
      innerSendDialog,
      "Sheet 包裹的 #send-overlay 作为栈顶时同样聚焦 #send-overlay 容器而非收起或取消按钮",
    );

    const { SettingsHome } = await server.ssrLoadModule("/src/features/settings/SettingsHome.jsx");
    const prevTauri = globalThis.window;
    Object.defineProperty(globalThis, "window", {
      configurable: true,
      value: {
        __TAURI__: { core: { invoke: async () => ({}) } },
        location: { protocol: "http:", hostname: "127.0.0.1", port: "9666" },
      },
    });
    try {
      const desktopSettingsHtml = renderToStaticMarkup(
        React.createElement(SettingsHome, { section: "" }),
      );
      assert.match(desktopSettingsHtml, /settings-entry-close-action/);
      assert.match(desktopSettingsHtml, /settings-desktop-notify/);
    } finally {
      if (prevTauri !== undefined) Object.defineProperty(globalThis, "window", { configurable: true, value: prevTauri });
      else delete globalThis.window;
    }
    });
  });
});
