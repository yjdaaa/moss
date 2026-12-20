import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { readPageSource } from "./pageSource.mjs";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

const testDir = path.dirname(fileURLToPath(import.meta.url));
const frontendRoot = path.resolve(testDir, "..");
const srcRoot = path.resolve(frontendRoot, "src");

async function withSsrServer(fn) {
  const server = await createServer({
    root: frontendRoot,
    configFile: false,
    appType: "custom",
    logLevel: "silent",
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, hmr: false, watch: null },
  });
  try {
    await fn(server);
  } finally {
    await server.close();
  }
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
    const expectedMarker = statusPayload?.masked_key || "";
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
    const { LabParamsPanel } = await server.ssrLoadModule("/src/components/material-lab/LabParamsPanel.jsx");
    const { LabMatrixSettings } = await server.ssrLoadModule("/src/components/material-lab/LabMatrixSettings.jsx");
    const { resolveMatrixModeParams } = await server.ssrLoadModule("/src/materialLabState.js");
    const { SideNav } = await server.ssrLoadModule("/src/components/SideNav.jsx");
    const { FoldHeader } = await server.ssrLoadModule("/src/components/FoldHeader.jsx");
    const { ConsoleDrawer } = await server.ssrLoadModule("/src/components/ConsoleDrawer.jsx");
    const { WorkbenchMonitorCard } = await server.ssrLoadModule("/src/components/workbench/WorkbenchMonitorCard.jsx");
    const { WorkbenchHeadJogPanel } = await server.ssrLoadModule("/src/components/workbench/WorkbenchHeadJogPanel.jsx");
    const { TwinPage } = await server.ssrLoadModule("/src/pages/TwinPage.jsx");
    const { MossVoiceTwin } = await server.ssrLoadModule("/src/components/MossVoiceTwin.jsx");
    const { JevSettingsSection } = await server.ssrLoadModule("/src/components/JevSettingsSection.jsx");
    const { FEEDBACK_SYMPTOM_CHIPS, FeedbackPanel, applyFeedbackChip } = await server.ssrLoadModule("/src/components/FeedbackPanel.jsx");
    const { OriginBadge, inferOriginKind } = await server.ssrLoadModule("/src/components/OriginBadge.jsx");
    const { WorkbenchTextTool } = await server.ssrLoadModule("/src/components/workbench/WorkbenchTextTool.jsx");
    const { WorkbenchImageTool } = await server.ssrLoadModule("/src/components/workbench/WorkbenchImageTool.jsx");
    const { SendConfirmDialog } = await server.ssrLoadModule("/src/components/draw/SendConfirmDialog.jsx");
    const { AppDialogHost } = await server.ssrLoadModule("/src/components/AppDialog.jsx");
    const { DEFAULT_IMAGE_EXTRAS, workbenchConfirmSendPrompt } = await server.ssrLoadModule("/src/workbenchParams.js");
    const { getCurrentDialog, resetDialogs, showConfirm, subscribe } = await server.ssrLoadModule("/src/appDialog.js");

    const drawSrc = readPageSource("pages/DrawPage.jsx");
    const twinSrc = readFileSync(path.join(srcRoot, "pages/TwinPage.jsx"), "utf8");
    const homeSrc = readFileSync(path.join(srcRoot, "pages/HomePage.jsx"), "utf8");
    const labCss = readFileSync(path.join(srcRoot, "styles/10-component-inline.css"), "utf8");

    let paramsHtmlCache;
    const getParamsHtml = () => (paramsHtmlCache ??= renderToStaticMarkup(
      React.createElement(LabParamsPanel, {
        materials: { 椴木: { thicknesses: { "3": {} } } },
        readOnly: false,
        selectedMaterial: "椴木",
        selectedThickness: "3",
        currentMatThicknesses: ["3"],
        hasSavedCell: true,
        editorStatus: "",
        activeMode: "raster",
        handleModeChange: () => {},
        handleDeleteCurrentThickness: () => {},
        handleSaveParams: () => {},
        setMaterialModalData: () => {},
        setShowMaterialModal: () => {},
        minPower: 0,
        setMinPower: () => {},
        maxPower: 425,
        setMaxPower: () => {},
        feedRate: 1800,
        setFeedRate: () => {},
        travelRate: 3000,
        setTravelRate: () => {},
        passes: 1,
        setPasses: () => {},
        pixelSize: 0.1,
        setPixelSize: () => {},
        threshold: -1,
        setThreshold: () => {},
        aliases: "木牌, basswood",
        setAliases: () => {},
        entryTitle: "",
        setEntryTitle: () => {},
        notes: "",
        setNotes: () => {},
      }),
    ));

    let navHtmlCache;
    const getNavHtml = () => (navHtmlCache ??= renderToStaticMarkup(
      React.createElement(SideNav, { currentPath: "/", onNavigate: () => {}, showVoice: true }),
    ));

    let monitorHtmlCache;
    const getMonitorHtml = () => (monitorHtmlCache ??= renderToStaticMarkup(
      React.createElement(WorkbenchMonitorCard, {
        onNavigate: () => {},
        previewUrl: "",
        previewStale: false,
        currentWorkflow: null,
        dimensions: null,
        sendProgress: null,
        gcodeText: "",
        timeEstimate: null,
        fitNote: "",
        routeNote: "",
        fillNote: "",
        busy: false,
        framingBusy: false,
        overlayStatus: "idle",
        framingShape: "box",
        setFramingShape: () => {},
        connectionForm: {},
        motionPayload: {},
        addLog: () => {},
        adoptDerivedWorkflow: () => {},
        handleGeneratePreview: () => {},
        handleConfirmSend: () => {},
        handleResumeSend: () => {},
        handleFraming: () => {},
        handleExportGcode: () => {},
        handleCancelJob: () => {},
        handleEStop: () => {},
      }),
    ));

    let readyJogHtmlCache;
    const getReadyJogHtml = () => (readyJogHtmlCache ??= renderToStaticMarkup(
      React.createElement(WorkbenchHeadJogPanel, {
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
      React.createElement(TwinPage, {
        onNavigate: () => {},
        connectionStatus: { connected: true, checkedAt: 1700000000000, summary: "Idle ($32=1)" },
        setConnectionStatus: () => {},
        onOpenConnection: () => {},
      }),
    ));

    let imgToolHtmlCache;
    const getImgToolHtml = () => (imgToolHtmlCache ??= renderToStaticMarkup(
      React.createElement(WorkbenchImageTool, {
        addLog: () => {},
        uploadedImagePath: "",
        setUploadedImagePath: () => {},
        uploadedImageName: "",
        setUploadedImageName: () => {},
        uploadedImageThumb: "",
        setUploadedImageThumb: () => {},
        imageMode: "auto",
        setImageMode: () => {},
        imageExtras: DEFAULT_IMAGE_EXTRAS,
        setImageExtra: () => {},
        imageFields: { halftone: false, grayscale: false },
        applyImageQualityPreset: () => {},
        imageWidthMm: "",
        setImageWidthMm: () => {},
        imageHeightMm: "",
        setImageHeightMm: () => {},
        fillSettings: null,
        updateFillSettings: null,
      }),
    ));

    let twinPeripheralsHtmlCache;
    const getTwinPeripheralsHtml = () => (twinPeripheralsHtmlCache ??= renderToStaticMarkup(
      React.createElement(TwinPage, {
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
    await t.test("B1 & B2：材料实验室参数面板与矩阵设置 SSR 契约", () => {
    const paramsHtml = getParamsHtml();
    assert.doesNotMatch(paramsHtml, /最小激光功率|空移速度|二值阈值/);
    assert.match(paramsHtml, /最大激光功率 \(0–100%\)/);
    assert.doesNotMatch(paramsHtml, /0-1000/);
    assert.match(paramsHtml, /id="lab-max-power"[^>]*value="42\.5"/);
    assert.match(paramsHtml, /对应 S425 \/ 1000/);
    assert.match(paramsHtml, /线距 \/ 点距 \(mm\)/, "光栅模式显示线距 / 点距");
    assert.match(paramsHtml, /<div class="lab-box-3"><label class="lab-label-2">材料别名 \(逗号分隔\)<\/label>/);
    assert.doesNotMatch(paramsHtml, /class="ob-k"/);

    const matrixHtml = renderToStaticMarkup(
      React.createElement(LabMatrixSettings, {
        selectedMaterial: "椴木",
        selectedThickness: "3",
        matrixMode: "raster",
        matrixModeInfo: resolveMatrixModeParams("raster"),
        changeMatrixMode: () => {},
        matrixStatus: "",
        matrixPowerMin: 100,
        setMatrixPowerMin: () => {},
        matrixPowerMax: 600,
        setMatrixPowerMax: () => {},
        matrixSpeedMin: 500,
        setMatrixSpeedMin: () => {},
        matrixSpeedMax: 2500,
        setMatrixSpeedMax: () => {},
        matrixRows: 5,
        setMatrixRows: () => {},
        matrixCols: 5,
        setMatrixCols: () => {},
        matrixTestType: "matrix",
        setMatrixTestType: () => {},
        matrixIntervalMin: 0.08,
        setMatrixIntervalMin: () => {},
        matrixIntervalMax: 0.16,
        setMatrixIntervalMax: () => {},
        matrixIntervalCount: 9,
        setMatrixIntervalCount: () => {},
        matrixXAxis: "power",
        setMatrixXAxis: () => {},
        matrixYAxis: "speed",
        setMatrixYAxis: () => {},
        matrixPassesMin: 1,
        setMatrixPassesMin: () => {},
        matrixPassesMax: 3,
        setMatrixPassesMax: () => {},
        matrixLabels: true,
        setMatrixLabels: () => {},
      }),
    );
    assert.match(matrixHtml, /功率区间 \(0–100%\)/);
    assert.match(matrixHtml, /对应 S100~S600/);
    assert.match(matrixHtml, /aria-label="最小功率百分比"[^>]*value="10"/);
    assert.match(matrixHtml, /aria-label="最大功率百分比"[^>]*value="60"/);
    assert.doesNotMatch(matrixHtml, /<label[^>]*class="lab-label-3"[^>]*>[^<]*<select/);
    assert.match(matrixHtml, /<div class="lab-axis-field"><label class="lab-label-3" for="lab-test-type">测试类型<\/label><select id="lab-test-type"/);
    assert.match(matrixHtml, /<div class="lab-axis-field"><label class="lab-label-3" for="lab-x-axis">列参数<\/label><select id="lab-x-axis"/);
    assert.match(matrixHtml, /<div class="lab-axis-field"><label class="lab-label-3" for="lab-y-axis">行参数<\/label><select id="lab-y-axis"/);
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

    const monitorHtml = getMonitorHtml();
    assert.match(monitorHtml, /id="btn-estop-trigger"[^>]*>.*紧急停止（软件复位）<\/span><\/button>/);
    assert.match(monitorHtml, /title="发送 0x18 软件复位；紧急情况请按机器实体急停"/);

    assert.doesNotMatch(drawSrc, /onClick=\{\(\) => onNavigate\("\/"\)\}/, "画板顶部工具栏去掉与侧栏重复的工作台跳转按钮");

    assert.doesNotMatch(twinSrc, /JobWorker 下发状态/);
    assert.match(twinSrc, /紧急停止（软件复位）/);
    assert.match(twinSrc, /发送 0x18 软件复位；紧急情况请按机器实体急停/);
    });

    // ---------- B3 ----------
    await t.test("B3：工作台现场移头点动与数字孪生连接摘要", () => {
    const monitorHtml = getMonitorHtml();
    // 1. 工作台加工监视舱包含默认收起的「现场移头与对刀原点」面板，仅含 1/5/10 mm 步长、四向点动、设为工作原点、解锁 $X，无连续点动与出光按钮
    assert.match(monitorHtml, /<details class="fill-options wb-jog-panel" id="wb-head-jog">/);
    assert.doesNotMatch(monitorHtml, /id="wb-head-jog"[^>]*open/);
    assert.match(monitorHtml, />现场移头与对刀原点</);
    assert.match(monitorHtml, /id="wb-jog-step"[^>]*disabled=""/);
    assert.deepEqual(
      Array.from(monitorHtml.matchAll(/<option value="(\d+)"[^>]*>\d+ mm<\/option>/g), (m) => Number(m[1])),
      [1, 5, 10],
    );
    for (const id of ["wb-jog-x-minus", "wb-jog-x-plus", "wb-jog-y-plus", "wb-jog-y-minus", "wb-jog-set-origin", "wb-jog-unlock"]) {
      assert.match(monitorHtml, new RegExp(`id="${id}"[^>]*disabled=""`), `未连接时 ${id} 必须禁用`);
    }
    assert.match(monitorHtml, /id="wb-jog-reason"[^>]*>尚未配置设备地址/);
    assert.doesNotMatch(monitorHtml, /wb-jog-pointer|pointer-fire|连续点动|出光按钮/);

    // 已连接且握手探测通过、无在途任务时，按钮恢复可用
    const readyJogHtml = getReadyJogHtml();
    for (const id of ["wb-jog-step", "wb-jog-x-minus", "wb-jog-x-plus", "wb-jog-y-plus", "wb-jog-y-minus", "wb-jog-set-origin", "wb-jog-unlock"]) {
      assert.doesNotMatch(readyJogHtml, new RegExp(`id="${id}"[^>]*disabled`), `握手通过且空闲时 ${id} 应可点`);
    }

    // 2. 数字孪生遥测卡顶部接入与工作台一致的连接摘要（方式 · 地址 · 状态）与「修改连接」按钮，main.jsx 传入 openConnectionModal
    const twinHtml = getTwinHtml();
    assert.match(twinHtml, /id="twin-conn-summary"/);
    assert.match(twinHtml, /id="twin-open-connection"[\s\S]*?修改连接/);
    assert.match(twinHtml, /已连接/);
    const mainSrc = readFileSync(path.join(srcRoot, "main.jsx"), "utf8");
    assert.match(mainSrc, /<TwinPage[\s\S]*?onOpenConnection=\{openConnectionModal\}/);
    });

    // ---------- B5 ----------
    await t.test("B5：MOSS 语音数字孪生三态渲染", () => {
    const idleHtml = renderToStaticMarkup(
      React.createElement(MossVoiceTwin, {
        mode: "official",
        status: { mcp_endpoint: "wss://example.test/mcp", bridge: { connected: true } },
        mcpStatus: { configured: true, connected: true },
      }),
    );
    assert.match(idleHtml, /data-expanded="false"/);
    assert.match(idleHtml, /moss-twin--compact/);
    assert.match(idleHtml, /小智云端连接正常 · 等待语音指令/);
    assert.match(idleHtml, /官方小智/);
    assert.doesNotMatch(idleHtml, /id="voice-moss-twin-metrics"/);
    assert.doesNotMatch(idleHtml, /OPTIC|CLOUD MCP TELEMETRY|REALTIME AUDIO TWIN/);

    const waitingHtml = renderToStaticMarkup(
      React.createElement(MossVoiceTwin, {
        mode: "builtin",
        builtinStatus: { running: true, mode: "chat", sessions: [], events: [] },
      }),
    );
    assert.match(waitingHtml, /data-visual-state="waiting"/);
    assert.match(waitingHtml, /<b>待连小智<\/b>/);
    assert.match(waitingHtml, /内置服务运行中 · 等待小智连接/);

    const speakingHtml = renderToStaticMarkup(
      React.createElement(MossVoiceTwin, {
        mode: "builtin",
        builtinStatus: {
          running: true,
          mode: "chat",
          sessions: [{ session_id: "s1", state: "speaking", level: 65, spoken_sentences: 2 }],
          events: [],
        },
      }),
    );
    assert.match(speakingHtml, /data-expanded="true"/);
    assert.doesNotMatch(speakingHtml, /moss-twin--compact/);
    assert.match(speakingHtml, /id="voice-moss-twin-wave"/);
    assert.match(speakingHtml, /id="voice-moss-twin-metrics"/);
    assert.match(speakingHtml, /内置语音/);
    });

    // ---------- B6 ----------
    await t.test("B6：设置分组折叠摘要与 JevSettingsSection SSR 渲染（无明文回看、保留保存/删除/测连/掩码）", async () => {
    const secHtml = renderToStaticMarkup(
      React.createElement(FoldHeader, {
        variant: "section",
        id: "settings-port",
        title: "服务监听端口 (Web Port)",
        summary: "端口 9666",
        defaultOpen: false,
      }),
    );
    assert.match(secHtml, /<span class="ob-fold-summary">端口 9666<\/span>/);

    const settingsSrc = readFileSync(path.join(srcRoot, "components/SettingsModal.jsx"), "utf8");
    for (const id of ["settings-port", "settings-mcp", "settings-update", "settings-close", "settings-top-pills"]) {
      assert.match(settingsSrc, new RegExp(`id="${id}"[^>]*summary=`), `${id} 必须向 FoldHeader 传入当前值摘要`);
    }
    // Jev 一节抽成独立组件（2026-11-26），2026-12-20 起改用真实 SSR 渲染核实下线明文回看并保留保存/删除/测连/掩码
    const jevInitialHtml = renderToStaticMarkup(
      React.createElement(JevSettingsSection, { frame: "settings" }),
    );
    assert.match(jevInitialHtml, /id="settings-jev"/, "偏好设置中的 Jev 折叠区必须带 settings-jev 锚点");
    assert.match(jevInitialHtml, /<span class="ob-fold-summary">[^<]+<\/span>/, "settings-jev 必须向 FoldHeader 传入当前值摘要");
    assert.match(jevInitialHtml, /<input[^>]*type="password"[^>]*aria-label="Jev API Key"/, "Jev 密钥框固定为密码重填输入框");
    assert.match(jevInitialHtml, /aria-label="删除 Jev API Key"/, "Jev 自有密钥保留删除按钮");
    assert.match(jevInitialHtml, />保存 Jev 设置<\/button>/, "Jev 保留保存按钮");
    assert.match(jevInitialHtml, /id="settings-jev-test"[^>]*>保存并测试<\/button>/, "Jev 保留保存并测试按钮");
    assert.doesNotMatch(
      jevInitialHtml,
      /查看 Jev API Key|隐藏 Jev API Key|settings-btn-3/,
      "已下线 /api/jev/reveal，不得渲染任何明文回看按钮",
    );

    const jevMaskedHtml = await renderJevAfterStatus(
      JevSettingsSection,
      { frame: "settings" },
      {
        enabled: true,
        configured: true,
        masked_key: "sk-or-...89ab",
        model: "typesafe/jev-1.14",
        source: "openrouter",
        key_owner: "jev",
        reason: "",
      },
    );
    assert.match(jevMaskedHtml, /<span class="ob-fold-summary">已启用 · sk-or-\.\.\.89ab<\/span>/, "折叠摘要应展示脱敏掩码");
    assert.match(jevMaskedHtml, /<input[^>]*type="password"[^>]*placeholder="sk-or-\.\.\.89ab"[^>]*aria-label="Jev API Key"/, "已配置密钥时输入框应以掩码占位并保持密码输入");
    assert.match(jevMaskedHtml, /aria-label="删除 Jev API Key"/, "已配置自有密钥时保留删除按钮");
    assert.match(jevMaskedHtml, /id="settings-jev-test"[^>]*>保存并测试<\/button>/, "已配置自有密钥时保留保存并测试按钮");
    assert.doesNotMatch(
      jevMaskedHtml,
      /查看 Jev API Key|隐藏 Jev API Key|settings-btn-3/,
      "已配置自有密钥时同样不得渲染明文回看按钮",
    );

    const jevVoiceHtml = renderToStaticMarkup(
      React.createElement(JevSettingsSection, { frame: "voice" }),
    );
    assert.match(jevVoiceHtml, /OpenRouter · Jev 判断服务/);
    assert.doesNotMatch(jevVoiceHtml, /查看 Jev API Key|隐藏 Jev API Key|settings-btn-3/);

    for (const rel of ["components/PhoneLinkSection.jsx", "components/ExportSettingsSection.jsx", "components/ProcessTraceSection.jsx"]) {
      const src = readFileSync(path.join(srcRoot, rel), "utf8");
      assert.match(src, /<FoldHeader[^>]*summary=/, `${rel} 的折叠标题须带当前值摘要`);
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
      assert.match(panelHtml, new RegExp(`class="ob-chip feedback-chip"[^>]*>${chip}<\\/button>`));
    }
    const chipsPos = panelHtml.indexOf("feedback-chips");
    const textareaPos = panelHtml.indexOf("<textarea");
    assert.ok(chipsPos > 0 && textareaPos > chipsPos, "症状快捷胶囊须排在反馈输入框上方");

    assert.match(homeSrc, /id="wb-feedback"[\s\S]*?defaultOpen=\{Boolean\(currentWorkflow\?\.workflow_id \|\| currentWorkflow\?\.feedback_origin\)\}/);
    assert.match(homeSrc, /autoExpandKey=\{[\s\S]*?overlayStatus === "completed"/);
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

    const textToolHtml = renderToStaticMarkup(
      React.createElement(WorkbenchTextTool, {
        textContent: "MOSS",
        setTextContent: () => {},
        fontSizeMm: 12,
        setFontSizeMm: () => {},
        textStyle: "outline",
        setTextStyle: () => {},
        textOrigin: "center",
        setTextOrigin: () => {},
        fillSettings: {},
        updateFillSettings: () => {},
        textUsesFill: false,
        textIsCut: false,
        materialApplied: false,
        materialLayer: null,
        saveFillToMaterial: null,
      }),
    );
    assert.match(textToolHtml, /wb-origin-label-row[\s\S]*?data-origin="center"/);

    const imgToolHtml = getImgToolHtml();
    assert.match(imgToolHtml, /id="wb-image-origin-hint"[\s\S]*?data-origin="lower_left"/);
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
      const appDialogSrc = readFileSync(path.join(srcRoot, "components/AppDialog.jsx"), "utf8");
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
    const { MaterialModal } = await server.ssrLoadModule("/src/components/MaterialModal.jsx");
    const { CloseConfirmModal } = await server.ssrLoadModule("/src/components/CloseConfirmModal.jsx");
    const { Navbar } = await server.ssrLoadModule("/src/components/Navbar.jsx");
    const { SendOverlay } = await server.ssrLoadModule("/src/components/SendOverlay.jsx");
    const { formatTwinWorkflowLabel } = await server.ssrLoadModule("/src/pages/TwinPage.jsx");

    // 1. MaterialModal 统一使用 mm/min，默认 1500 mm/min，附 mm/s 旁注
    const newMatHtml = renderToStaticMarkup(
      React.createElement(MaterialModal, { visible: true, initialData: null, onClose: () => {} }),
    );
    assert.match(newMatHtml, /推荐速度（mm\/min）/);
    assert.doesNotMatch(newMatHtml, /推荐速度（mm\/s）/);
    assert.match(newMatHtml, /id="mat-f-speed"[^>]*value="1500"/);
    assert.match(newMatHtml, /id="mat-f-speed-hint"[^>]*>约 25 mm\/s</);

    const editMatHtml = renderToStaticMarkup(
      React.createElement(MaterialModal, {
        visible: true,
        initialData: { name: "椴木", thicknesses: ["3"], power_percent: 42, feed_rate: 1000 },
        onClose: () => {},
      }),
    );
    assert.match(editMatHtml, /id="mat-f-speed"[^>]*value="1000"/, "非 60 整倍数的进给速度直接无损回显");
    assert.match(editMatHtml, /约 16\.7 mm\/s/);

    // 2. 数字孪生：3D 摆位默认收起并注明不影响实际 G-code；任务标签展示内容摘要且不裸露 workflow_id；无 $CD 与 LINE 残留
    assert.match(twinHtml, /<details class="fill-options twin-layout-fold" id="twin-scene-layout">/);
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

    // 3. 关闭窗口弹窗：去“杀死进程”黑话，偏好设置位置指明左侧栏底部
    const closeModalHtml = renderToStaticMarkup(
      React.createElement(CloseConfirmModal, { visible: true, onClose: () => {}, onConfirm: () => {} }),
    );
    assert.doesNotMatch(closeModalHtml, /杀死进程|右上角设置/);
    assert.match(closeModalHtml, /停止激光任务与语音服务并直接退出程序/);
    assert.match(closeModalHtml, /左侧栏底部的「偏好设置」/);
    assert.doesNotMatch(navHtml, /窗口右上角/);

    // 4. 顶栏、实验室与发送覆盖层去掉重复英文小标，画板根节点不再嵌套 <main>
    const topHtml = renderToStaticMarkup(
      React.createElement(Navbar, { currentPath: "/twin", onNavigate: () => {}, onEmergencyStop: () => {} }),
    );
    assert.match(topHtml, /<h1 class="ob-title">数字孪生舱<\/h1>/);
    assert.doesNotMatch(topHtml, /DIGITAL TWIN 3D|LASER FORGE/);
    assert.doesNotMatch(paramsHtml, />(Raster|Outline|Cut)<\/small>|Passes/);
    assert.match(paramsHtml, /加工遍数/);
    const overlaySendingHtml = renderToStaticMarkup(
      React.createElement(SendOverlay, { visible: true, status: "sending", onCancel: () => {}, onClose: () => {} }),
    );
    assert.doesNotMatch(overlaySendingHtml, /STATUS SENDING/);
    assert.match(overlaySendingHtml, /正在与控制器通信，请勿关闭页面/);
    assert.doesNotMatch(drawSrc, /<main\s+className="app-shell/);

    // 5. 选择框、侧栏待审批徽标、底部抽屉可折叠与加工内容按钮对齐
    const localModelsSrc = readFileSync(path.join(srcRoot, "components/voice-builtin/LocalModelsGroup.jsx"), "utf8");
    const consoleSrc = readFileSync(path.join(srcRoot, "components/ConsoleDrawer.jsx"), "utf8");

    assert.match(localModelsSrc, /<SchemeCardsSection/, "本地模型顶部统一由 SchemeCardsSection 提供整套方案切换");
    assert.doesNotMatch(localModelsSrc, /ModelPairingGuide/, "旧版重复的按场景选模型折叠条已收口至一键套用方案");

    const sideBadgeHtml = renderToStaticMarkup(
      React.createElement(SideNav, {
        currentPath: "/",
        onNavigate: () => {},
        showVoice: true,
        approvalCount: 3,
        collapsed: true,
      }),
    );
    assert.match(sideBadgeHtml, /class="ob-nav-badge"[^>]*>3</, "侧栏语音中心展示待审批徽标");
    assert.match(sideBadgeHtml, /语音中心（3 项待审批）/, "收起侧栏时悬停标题附带待审批数量");

    const drawerTabsHtml = renderToStaticMarkup(
      React.createElement(ConsoleDrawer, { logs: [], onClear: () => {}, mcpStatus: { configured: true, connected: true } }),
    );
    assert.match(drawerTabsHtml, /role="tablist"[\s\S]*?<button[^>]*role="tab"[^>]*id="tab-console-feed"/);
    assert.match(drawerTabsHtml, /id="drawer-fold-toggle"[^>]*aria-expanded="true"/);
    assert.doesNotMatch(consoleSrc, /borderRadius:\s*"50%"|var\(--laser-green/, "网关状态点与文字颜色已迁入样式表");
    assert.doesNotMatch(homeSrc, /hud-tool-sub/, "工作台加工内容四个按钮统一两元素结构");
    assert.match(homeSrc, /hud-tool-jump-icon/, "创意画板按钮保留内联外跳箭头提示");
    });

    // 6. 2026-11-26 校准矩阵网格响应式按钮、按钮基类补齐与后台隐藏标签轮询门禁
    await t.test("回归 6–7：校准矩阵状态与全站能力门禁", async () => {
    const twinHtml = getTwinHtml();
    const { LabMatrixGrid, matrixStatusLabel } = await server.ssrLoadModule("/src/components/material-lab/LabMatrixGrid.jsx");
    assert.equal(matrixStatusLabel("cancelled"), "已取消", "F3：cancelled 仅显示已取消，不宣称硬件已停止");
    assert.equal(matrixStatusLabel("canceled"), "已取消");
    assert.equal(matrixStatusLabel("failed"), "未完成 / 失败", "F3：failed 显示未完成 / 失败");
    assert.equal(matrixStatusLabel("unknown"), "状态未知");
    const cancelledMatrixHtml = renderToStaticMarkup(
      React.createElement(LabMatrixGrid, {
        matrixPreview: { material: "椴木", thickness_mm: 3, columns: 1, cells: [{ id: "A1", power: 200, speed: 1200, passes: 1 }] },
        matrixCols: 1,
        readOnly: false,
        selectedMaterial: "椴木",
        selectedThickness: "3",
        selectedCellNum: null,
        handleSaveBestCell: () => {},
        matrixSendState: { status: "cancelled", lines_sent: 10, total_lines: 30 },
      }),
    );
    assert.match(cancelledMatrixHtml, /发送状态：已取消 · 10\/30 行/);
    assert.doesNotMatch(cancelledMatrixHtml, /发送状态：已停止/);
    const gridHtml = renderToStaticMarkup(
      React.createElement(LabMatrixGrid, {
        matrixPreview: {
          material: "椴木",
          thickness_mm: 3,
          columns: 2,
          x_axis: "power",
          y_axis: "speed",
          cells: [
            { id: "A1", power: 200, speed: 1200, passes: 1 },
            { id: "A2", power: 400, speed: 1200, passes: 1 },
          ],
        },
        matrixCols: 2,
        readOnly: false,
        selectedMaterial: "椴木",
        selectedThickness: "3",
        selectedCellNum: 2,
        handleSaveBestCell: () => {},
        matrixSendState: null,
      }),
    );
    assert.match(gridHtml, /class="lab-matrix-grid-scroll"/);
    assert.match(gridHtml, /<button type="button"[^>]*aria-pressed="true"[^>]*class="lab-matrix-cell is-selected"/);

    for (const rel of [
      "components/FillOptionsPanel.jsx",
      "components/VoiceAgentCard.jsx",
      "components/VoiceHomeCard.jsx",
      "components/VoiceHomeApprovalCard.jsx",
      "components/VoiceContextCard.jsx",
    ]) {
      const src = readFileSync(path.join(srcRoot, rel), "utf8");
      assert.doesNotMatch(src, /className="btn-ghost"|className="btn-link"/, `${rel} 不得遗留缺 .btn 基类或未定义的 .btn-link 类名`);
    }
    const voicePageSrc = readFileSync(path.join(srcRoot, "pages/VoicePage.jsx"), "utf8");
    assert.match(voicePageSrc, /<VoiceMcpCard defaultOpen=\{false\} active=\{activeTab === "features"\} \/>/);
    assert.match(voicePageSrc, /<VoiceAgentCard\s+active=\{activeTab === "features"\}\s+strictEnabled=\{[^}]+\}\s*\/>/);
    const agentSrc = readFileSync(path.join(srcRoot, "components/VoiceAgentCard.jsx"), "utf8");
    assert.match(agentSrc, /if \(loadedRef\.current && !document\.hidden\) void refreshRef\.current\(true\);/, "切回扩展标签时立即刷新一次 Agent 状态");

    // 7. 2026-11-26 全站能力门禁：没有的功能不显示，有的才显示
    const { WorkbenchMaterialCard } = await server.ssrLoadModule("/src/components/workbench/WorkbenchMaterialCard.jsx");
    const cutParamsHtml = renderToStaticMarkup(
      React.createElement(LabParamsPanel, {
        materials: { 椴木: { thicknesses: { surface: {} } } },
        readOnly: false,
        selectedMaterial: "椴木",
        selectedThickness: "surface",
        currentMatThicknesses: ["surface"],
        hasSavedCell: false,
        editorStatus: "",
        activeMode: "outline",
        handleModeChange: () => {},
        handleDeleteCurrentThickness: () => {},
        handleSaveParams: () => {},
        setMaterialModalData: () => {},
        setShowMaterialModal: () => {},
        maxPower: 300,
        setMaxPower: () => {},
        feedRate: 1200,
        setFeedRate: () => {},
        passes: 1,
        setPasses: () => {},
        pixelSize: 0.1,
        setPixelSize: () => {},
        aliases: "",
        setAliases: () => {},
        entryTitle: "",
        setEntryTitle: () => {},
        notes: "",
        setNotes: () => {},
      }),
    );
    assert.doesNotMatch(cutParamsHtml, /线距 \/ 点距/, "非光栅模式隐藏线距 / 点距");
    assert.doesNotMatch(cutParamsHtml, /边缘切割/, "表面通用条目隐藏边缘切割页签");

    const intervalMatrixHtml = renderToStaticMarkup(
      React.createElement(LabMatrixSettings, {
        selectedMaterial: "椴木",
        selectedThickness: "3",
        matrixMode: "raster",
        matrixModeInfo: resolveMatrixModeParams("raster"),
        changeMatrixMode: () => {},
        matrixStatus: "",
        matrixPowerMin: 100,
        setMatrixPowerMin: () => {},
        matrixPowerMax: 600,
        setMatrixPowerMax: () => {},
        matrixSpeedMin: 500,
        setMatrixSpeedMin: () => {},
        matrixSpeedMax: 2500,
        setMatrixSpeedMax: () => {},
        matrixRows: 5,
        setMatrixRows: () => {},
        matrixCols: 5,
        setMatrixCols: () => {},
        matrixTestType: "interval",
        setMatrixTestType: () => {},
        matrixIntervalMin: 0.08,
        setMatrixIntervalMin: () => {},
        matrixIntervalMax: 0.16,
        setMatrixIntervalMax: () => {},
        matrixIntervalCount: 9,
        setMatrixIntervalCount: () => {},
        matrixXAxis: "power",
        setMatrixXAxis: () => {},
        matrixYAxis: "speed",
        setMatrixYAxis: () => {},
        matrixPassesMin: 1,
        setMatrixPassesMin: () => {},
        matrixPassesMax: 3,
        setMatrixPassesMax: () => {},
        matrixLabels: true,
        setMatrixLabels: () => {},
      }),
    );
    assert.doesNotMatch(intervalMatrixHtml, /功率区间|速度区间|矩阵行数|矩阵列数/, "线距测试隐藏功率/速度区间与矩阵行列数");

    const wbGcodeMatHtml = renderToStaticMarkup(
      React.createElement(WorkbenchMaterialCard, {
        activeTool: "gcode",
        textStyle: "outline",
        materials: [{ name: "椴木", thicknesses: [3], surface: false }],
        selectedMaterial: "椴木",
        setSelectedMaterial: () => {},
        selectedThickness: "3",
        setSelectedThickness: () => {},
        availableThicknesses: [3],
        powerPercent: 40,
        recommendedFeedRate: 1500,
        recommendedPasses: 1,
        hasRecommendation: true,
        setMaterialModalData: () => {},
        setShowMaterialModal: () => {},
        customParams: false,
        setCustomParams: () => {},
        customPower: "40",
        setCustomPower: () => {},
        customFeed: "1500",
        setCustomFeed: () => {},
        customPasses: "1",
        setCustomPasses: () => {},
      }),
    );
    assert.doesNotMatch(wbGcodeMatHtml, /厚度规格|调整库内参数|wb-params/, "已有 G 码模式隐藏不参与生成的厚度、调参与功率速度面板");

    const passThroughImgHtml = renderToStaticMarkup(
      React.createElement(WorkbenchImageTool, {
        addLog: () => {},
        uploadedImagePath: "demo.png",
        setUploadedImagePath: () => {},
        uploadedImageName: "demo.png",
        setUploadedImageName: () => {},
        uploadedImageThumb: "",
        setUploadedImageThumb: () => {},
        imageMode: "dither",
        setImageMode: () => {},
        imageExtras: { ...DEFAULT_IMAGE_EXTRAS, passThrough: true },
        setImageExtra: () => {},
        imageFields: { halftone: false, grayscale: false },
        applyImageQualityPreset: () => {},
        imageWidthMm: "40",
        setImageWidthMm: () => {},
        imageHeightMm: "",
        setImageHeightMm: () => {},
        fillSettings: null,
        updateFillSettings: null,
      }),
    );
    assert.doesNotMatch(passThroughImgHtml, /wb-image-preset|wb-image-interval-scale/, "直通模式隐藏不生效的质量预设与行间距倍数");

    assert.doesNotMatch(twinHtml, />Z 轴<|规划缓冲/, "2 轴机台与未上报 Bf 的固件不显示假 Z 轴与假 0/15 缓冲");
    assert.match(twinHtml, /默认 100/);
    });

    // 8. 2026-11-26 创作画板行程动态联动、运行态取消与断点续雕门禁、实验室脏状态提示、弹窗 Tab 焦点循环
    await t.test("回归 8–9：画板行程联动、取消/续雕门禁、焦点循环与网格排版", async () => {
    const imgToolHtml = getImgToolHtml();
    const readyJogHtml = getReadyJogHtml();
    const { DrawMaterialCard } = await server.ssrLoadModule("/src/components/draw/DrawMaterialCard.jsx");
    const { DrawSendCard } = await server.ssrLoadModule("/src/components/draw/DrawSendCard.jsx");
    const { resolveModalTabWrap } = await server.ssrLoadModule("/src/components/useModalFocusTrap.js");

    const drawMat220Html = renderToStaticMarkup(
      React.createElement(DrawMaterialCard, {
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
    assert.match(drawMat220Html, /id="draw-width-mm"[^>]*max="220"[^>]*placeholder="自动 \(≤220\)"/);
    assert.match(drawMat220Html, /id="draw-height-mm"[^>]*max="180"[^>]*placeholder="自动 \(≤180\)"/);

    const drawMatManualHtml = renderToStaticMarkup(
      React.createElement(DrawMaterialCard, {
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
    assert.match(drawMatManualHtml, /当前机器行程：手填 400×300 mm/);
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

    const { isDrawJobActive } = await server.ssrLoadModule("/src/components/draw/DrawSendCard.jsx");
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
    assert.doesNotMatch(unknownSendHtml, /正在流式下发刀路/, "F6：状态未知时不得声称正在流式下发刀路");

    const explicitUnknownSendHtml = renderToStaticMarkup(
      React.createElement(DrawSendCard, {
        ...baseSendProps,
        result: { result: { status: "unknown" } },
      }),
    );
    assert.match(explicitUnknownSendHtml, /状态未知，请到设备旁确认/, "F6：status=unknown 时显示状态未知提示");
    assert.doesNotMatch(explicitUnknownSendHtml, /正在流式下发刀路/);

    const dirtyParamsHtml = renderToStaticMarkup(
      React.createElement(LabParamsPanel, {
        materials: { 椴木: { thicknesses: { "3": {} } } },
        readOnly: false,
        selectedMaterial: "椴木",
        selectedThickness: "3",
        currentMatThicknesses: ["3"],
        hasSavedCell: true,
        isDirty: true,
        handleResetParams: () => {},
        editorStatus: "",
        activeMode: "raster",
        handleModeChange: () => {},
        handleDeleteCurrentThickness: () => {},
        handleSaveParams: () => {},
        setMaterialModalData: () => {},
        setShowMaterialModal: () => {},
        maxPower: 500,
        setMaxPower: () => {},
        feedRate: 1800,
        setFeedRate: () => {},
        passes: 1,
        setPasses: () => {},
        pixelSize: 0.1,
        setPixelSize: () => {},
        aliases: "",
        setAliases: () => {},
        entryTitle: "",
        setEntryTitle: () => {},
        notes: "",
        setNotes: () => {},
      }),
    );
    assert.match(dirtyParamsHtml, /id="lab-params-state-tag"[^>]*>● 未保存修改</);
    assert.match(dirtyParamsHtml, /id="lab-reset-params"[\s\S]*?还原修改/);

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
    assert.match(imgToolHtml, /wb-params-grid wb-params-grid--2[\s\S]*?id="wb-image-width"/, "图片成品尺寸与高级设置使用 2 列网格消除右侧 1/3 空洞");
    assert.match(readyJogHtml, /id="wb-jog-step"[^>]*class="select-input wb-compact-select"/, "点动步长下拉框挂齐 select-input 与 wb-compact-select");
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
    assert.match(drawRasterHtml, /class="dimension-grid"[\s\S]*?id="draw-image-mode"[\s\S]*?id="draw-image-interval-scale"/, "画板光栅模式转换方式与行间距倍数并排 2 列对齐");
    });

    // 10. 2026-11-29 跨页排版修复：材料库三按钮换行防截断、内置语音地址双行拆分、吸顶遮挡间距、孪生指标标题全宽与窄窗徽章防竖排
    await t.test("回归 10–13：跨页排版、可见性上下文、端口脏检查与 F4/F7 护栏", async () => {
    const twinPeripheralsHtml = getTwinPeripheralsHtml();
    const { BuiltinServicePanel } = await server.ssrLoadModule("/src/components/voice-builtin/BuiltinServicePanel.jsx");
    const { findPeerCloudSource } = await server.ssrLoadModule("/src/voiceState/sections.js");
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
    assert.match(svcOtaHtml, /class="voice-ota-list"[\s\S]*?class="voice-ota-row"[\s\S]*?id="voice-builtin-ota"[\s\S]*?id="voice-builtin-usb-provision"[\s\S]*?class="voice-ota-row"[\s\S]*?id="voice-builtin-ota-ip"/, "内置服务固定 OTA 地址与备用局域网 IP 拆分为上下独立行");

    // dashscope 节点缺失 url 时不抛异常
    assert.doesNotThrow(() =>
      findPeerCloudSource("llm", "https://openrouter.ai/api/v1", {
        tts: { configured: true, kind: "dashscope", model: "qwen3-tts-flash", key_set: true },
      }),
    );

    assert.match(labCss, /\.lab-row-8\s*\{[^}]*flex-wrap:\s*wrap/, "材料参数底部操作栏允许换行，防止三列布局下截断还原按钮");

    const voiceCss = readFileSync(path.join(srcRoot, "styles/09-voice-center.css"), "utf8");
    assert.match(voiceCss, /\.voice-pagetabs\s*\{[\s\S]*?background:\s*rgba\(12,\s*12,\s*18,\s*0\.92\)/, "吸顶子标签栏提高底色不透明度防止滚动透字");
    assert.match(voiceCss, /\.voice-page \[id\]\s*\{[\s\S]*?scroll-margin-top:\s*calc\(var\(--ob-top-h,\s*64px\)\s*\+\s*64px\)/, "语音中心锚点预留吸顶子标签栏高度");

    const twinCss = readFileSync(path.join(srcRoot, "styles/11-twin.css"), "utf8");
    assert.match(twinCss, /label\.twin-metric-box\s*>\s*span\s*\{[\s\S]*?grid-column:\s*1\s*\/\s*-1/, "数字孪生参数标题独占首行全宽避免省略截断");

    const eyeCss = readFileSync(path.join(srcRoot, "styles/12-job-dock-moss-eye.css"), "utf8");
    assert.match(eyeCss, /\.moss-twin-state-pill\s*\{[\s\S]*?white-space:\s*nowrap/, "语音状态条胶囊禁止窄窗竖向折字");

    // 11. 2026-12-02 前端交互打磨回归：可见性上下文、一键测试并保存、排障文案、功率映射与机械编号选择器清理
    const { VoiceTabPanel, VoiceGroup, useVoiceSurfaceVisible } = await server.ssrLoadModule("/src/components/VoiceLayout.jsx");
    function SurfaceProbe() {
      const vis = useVoiceSurfaceVisible();
      return React.createElement("span", { "data-vis": String(vis) });
    }
    const openGroupHtml = renderToStaticMarkup(
      React.createElement(
        VoiceTabPanel,
        { tab: "models", active: true },
        React.createElement(VoiceGroup, { id: "probe-open", title: "展开分组", defaultOpen: true, persistFold: false }, React.createElement(SurfaceProbe)),
      ),
    );
    assert.match(openGroupHtml, /data-vis="true"/, "可见标签内展开的 VoiceGroup 向子树暴露 visible=true");
    const closedGroupHtml = renderToStaticMarkup(
      React.createElement(
        VoiceTabPanel,
        { tab: "models", active: true },
        React.createElement(VoiceGroup, { id: "probe-closed", title: "测试分组", defaultOpen: false, persistFold: false }, React.createElement(SurfaceProbe)),
      ),
    );
    assert.match(closedGroupHtml, /data-vis="false"/, "折叠的 VoiceGroup 向子树暴露 visible=false");

    const { BuiltinModelGroup } = await server.ssrLoadModule("/src/components/voice-builtin/BuiltinModelGroup.jsx");
    const unconfiguredLlmHtml = renderToStaticMarkup(
      React.createElement(BuiltinModelGroup, {
        section: "llm",
        builtin: {
          status: {
            running: true,
            models: { llm: { configured: false, url: "https://api.deepseek.com/v1", model: "deepseek-chat", key_set: false } },
            local: { settings: {} },
          },
          busy: "",
          setStatus: () => {},
        },
      }),
    );
    assert.doesNotMatch(unconfiguredLlmHtml, /<p class="voice-muted">先测试连接，通过后才能保存/, "未修改时不重复堆叠阻塞提示语");
    const builtinGroupSrc = readFileSync(path.join(srcRoot, "components/voice-builtin/BuiltinModelGroup.jsx"), "utf8");
    assert.match(builtinGroupSrc, /id=\{n\("model-test-and-use"\)\}/, "改过的草稿提供一键「测试并使用」主按钮（n213 ⑤）");
    assert.doesNotMatch(builtinGroupSrc, /model-test-and-save/, "旧的「测试并保存」按钮已被「测试并使用」+「只保存」取代");
    assert.match(unconfiguredLlmHtml, /id="voice-builtin-advanced-llm"[^>]*\sopen=""/, "没选预设（自定义）时“高级”自动展开");
    const savedPresetLlmHtml = renderToStaticMarkup(
      React.createElement(BuiltinModelGroup, {
        section: "llm",
        builtin: {
          status: {
            running: true,
            models: {
              llm: {
                configured: true,
                active_id: "ds",
                profiles: [{ id: "ds", name: "DeepSeek", url: "https://api.deepseek.com/v1", model: "deepseek-chat", key_set: true }],
              },
            },
            local: { settings: {} },
          },
          busy: "",
          setStatus: () => {},
        },
      }),
    );
    assert.match(savedPresetLlmHtml, /id="voice-builtin-advanced-llm"/, "已存的预设供应商也有“高级”折叠");
    assert.doesNotMatch(savedPresetLlmHtml, /id="voice-builtin-advanced-llm"[^>]*\sopen=""/, "与预设默认一致的已存供应商，“高级”默认收起");
    const savedCustomLlmHtml = renderToStaticMarkup(
      React.createElement(BuiltinModelGroup, {
        section: "llm",
        builtin: {
          status: {
            running: true,
            models: {
              llm: {
                configured: true,
                active_id: "ds",
                profiles: [{ id: "ds", name: "DeepSeek", url: "https://api.deepseek.com/v1", model: "deepseek-reasoner", key_set: true }],
              },
            },
            local: { settings: {} },
          },
          busy: "",
          setStatus: () => {},
        },
      }),
    );
    assert.match(savedCustomLlmHtml, /id="voice-builtin-advanced-llm"[^>]*\sopen=""/, "模型改成非预设默认时“高级”自动展开");

    assert.match(twinPeripheralsHtml, /功率映射：<code>0=0% 500=30% 1000=100%<\/code>/, "固件 speed_map 标签改为直白中文「功率映射」");
    assert.doesNotMatch(labCss, /\.settings-btn-2\.settings-btn-2/, "清理三重重复类名机械提权选择器");

    // 12. 体检审查补充：设置端口按数值比较、分组/折叠框收起停麦与不开播、材料矩阵确认后重查过期
    const { isPortDraftDirty } = await server.ssrLoadModule("/src/components/SettingsModal.jsx");
    assert.equal(isPortDraftDirty("9666", 9666), false);
    assert.equal(isPortDraftDirty("09666", 9666), false, "前导零等价端口与已保存值视为相同");
    assert.equal(isPortDraftDirty(" 09666 ", 9666), false);
    assert.equal(isPortDraftDirty("9667", 9666), true);
    assert.equal(isPortDraftDirty("", 9666), true);
    assert.equal(isPortDraftDirty("9666.5", 9666), true);

    const benchRecSrc = readFileSync(path.join(srcRoot, "components/voice-builtin/BenchRecordingsSection.jsx"), "utf8");
    assert.match(benchRecSrc, /const surfaceVisible = useVoiceSurfaceVisible\(\);/);
    assert.match(benchRecSrc, /const visible = Boolean\(active && surfaceVisible\);/);
    const aiBenchSrc = readFileSync(path.join(srcRoot, "components/voice-builtin/AiBenchAssistantCard.jsx"), "utf8");
    assert.match(aiBenchSrc, /onToggle=\{\(e\)\s*=>\s*setAdvancedOpen\(Boolean\(e\.currentTarget\.open\)\)\}/);
    assert.match(aiBenchSrc, /<BenchRecordingsSection builtin=\{builtin\} active=\{Boolean\(active && advancedOpen\)\} \/>/);

    const tracesSrc = readFileSync(path.join(srcRoot, "components/voice-builtin/LiveDebugTraces.jsx"), "utf8");
    assert.match(tracesSrc, /if \(!surfaceVisible\)\s*\{\s*pendingAutoPlayKeyRef\.current = "";\s*return;\s*\}/, "收起状态下禁止自动开播录音");

    const labPageSrc = readFileSync(path.join(srcRoot, "pages/MaterialLabPage.jsx"), "utf8");
    const sendMatrixFn = labPageSrc.slice(
      labPageSrc.indexOf("const handleSendMatrix = async () =>"),
      labPageSrc.indexOf("const startMatrixPolling ="),
    );
    assert.ok(
      sendMatrixFn.indexOf("await showConfirm(") > 0
        && sendMatrixFn.indexOf("if (matrixStaleRef.current || matrixIdRef.current !== matrixId)") > sendMatrixFn.indexOf("await showConfirm("),
      "标定矩阵发送在确认弹窗返回后必须重查 matrixStaleRef",
    );

    // 13. F4 / F7：焦点陷阱不抢模态外输入控件、切到发送浮层聚焦容器本身（tabIndex=-1）、设置页关闭安全提示折叠外常驻
    const {
      isExternalTextEntry,
      resolveModalInitialFocus,
      resolveModalCleanupFocus,
    } = await server.ssrLoadModule("/src/components/useModalFocusTrap.js");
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

    const { SettingsModal } = await server.ssrLoadModule("/src/components/SettingsModal.jsx");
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
        React.createElement(SettingsModal, { visible: true, onClose: () => {} }),
      );
      const closeFoldIdx = desktopSettingsHtml.indexOf("窗口关闭行为");
      const safetyNoteIdx = desktopSettingsHtml.indexOf('id="settings-close-safety-note"');
      const topPillsIdx = desktopSettingsHtml.indexOf('id="settings-top-pills-section"');
      assert.ok(closeFoldIdx > 0 && safetyNoteIdx > closeFoldIdx && topPillsIdx > safetyNoteIdx);
      const between = desktopSettingsHtml.slice(closeFoldIdx, safetyNoteIdx);
      const closeFoldCloseDivs = (between.match(/<\/div>/g) || []).length;
      const closeFoldOpenDivs = (between.match(/<div\b/g) || []).length;
      assert.ok(closeFoldCloseDivs > closeFoldOpenDivs, "F7：完全退出的硬件急停安全提示须位于关闭行为 .ob-fold 容器外部");
    } finally {
      if (prevTauri !== undefined) Object.defineProperty(globalThis, "window", { configurable: true, value: prevTauri });
      else delete globalThis.window;
    }
    });
  });
});
