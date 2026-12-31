import assert from "node:assert/strict";
import test from "node:test";
import { ssrLoadModule } from "./_viteSsr.mjs";
import { createHookHost, flushTick, withMockBrowser } from "./_hookHost.mjs";

// ============================================================================
// 1. app/routes.js：新地址表、旧地址跳转、权限裁剪、parentOf 与旧外壳路由
// ============================================================================

test("routes.js：resolveRoute 覆盖新地址表、全部旧地址跳转、权限回退与 parentOf", async () => {
  const { TABS, resolveRoute, parentOf, voiceParentOf, canonicalRoutePath, routeLabel } = await ssrLoadModule("/src/app/routes.js");

  assert.deepEqual(
    TABS.map((t) => [t.id, t.path]),
    [
      ["home", "/"],
      ["draw", "/draw"],
      ["materials", "/material-lab"],
      ["device", "/device"],
      ["settings", "/settings"],
    ],
  );

  // 新地址表（桌面全能力）
  const desktop = { voiceEnabled: true, cameraEnabled: true };
  assert.deepEqual(resolveRoute("/", desktop), { tab: "home", page: "home", params: {} });
  assert.deepEqual(resolveRoute("/?p=works", desktop), { tab: "home", page: "works", params: { p: "works" } });
  assert.deepEqual(resolveRoute("/?p=works&tab=ai&q=%E6%9D%AF%E5%9E%AB", desktop), {
    tab: "home",
    page: "works",
    params: { p: "works", tab: "ai", q: "杯垫" },
  });
  assert.equal(canonicalRoutePath("/?p=works&tab=ai&q=%E6%9D%AF%E5%9E%AB", desktop), "/?p=works&tab=ai&q=%E6%9D%AF%E5%9E%AB");
  assert.equal(canonicalRoutePath("/?p=works&tab=all&q=", desktop), "/?p=works");
  assert.deepEqual(resolveRoute("/draw", desktop), { tab: "draw", page: "draw", params: {} });
  assert.deepEqual(resolveRoute("/material-lab", desktop), { tab: "materials", page: "material-lab", params: {} });
  assert.deepEqual(resolveRoute("/material-lab/basswood", desktop), {
    tab: "materials",
    page: "material-lab",
    params: { subpath: "basswood" },
  });
  assert.deepEqual(resolveRoute("/material-lab?mat=%E6%A4%B4%E6%9C%A8", desktop), {
    tab: "materials",
    page: "material-lab-detail",
    params: { mat: "椴木" },
  });
  assert.deepEqual(resolveRoute("/material-lab?view=fix", desktop), {
    tab: "device",
    page: "device-laser-fix",
    params: { section: "laser", subpath: "fix", from: "materials" },
    redirect: "/device/laser/fix?from=materials",
  });
  assert.deepEqual(resolveRoute("/material-lab?view=fix&mat=%E4%BA%9A%E5%85%8B%E5%8A%9B&thick=3", desktop), {
    tab: "device",
    page: "device-laser-fix",
    params: { section: "laser", subpath: "fix", mat: "亚克力", thick: "3", from: "materials" },
    redirect: "/device/laser/fix?mat=%E4%BA%9A%E5%85%8B%E5%8A%9B&thick=3&from=materials",
  });
  assert.deepEqual(resolveRoute("/device/laser/fix?mat=%E4%BA%9A%E5%85%8B%E5%8A%9B&thick=3&from=materials", desktop), {
    tab: "device",
    page: "device-laser-fix",
    params: { section: "laser", subpath: "fix", mat: "亚克力", thick: "3", from: "materials" },
  });
  assert.equal(canonicalRoutePath("/material-lab?mat=%E6%A4%B4%E6%9C%A8", desktop), "/material-lab?mat=%E6%A4%B4%E6%9C%A8");
  assert.equal(canonicalRoutePath("/material-lab?view=fix", desktop), "/device/laser/fix?from=materials");
  assert.equal(
    canonicalRoutePath("/device/laser/fix?mat=%E4%BA%9A%E5%85%8B%E5%8A%9B&thick=3&from=materials", desktop),
    "/device/laser/fix?mat=%E4%BA%9A%E5%85%8B%E5%8A%9B&thick=3&from=materials",
  );
  assert.equal(canonicalRoutePath("/material-lab?mat=%E6%A4%B4%E6%9C%A8&thick=3", desktop), "/material-lab?mat=%E6%A4%B4%E6%9C%A8&thick=3");
  assert.equal(canonicalRoutePath("/material-lab?thick=3", desktop), "/material-lab?thick=3");
  assert.equal(canonicalRoutePath("/material-lab?view=fix&mat=%E6%A4%B4%E6%9C%A8&thick=3", desktop), "/device/laser/fix?mat=%E6%A4%B4%E6%9C%A8&thick=3&from=materials");
  assert.deepEqual(resolveRoute("/material-lab?mat=%E6%A4%B4%E6%9C%A8&thick=3", desktop), {
    tab: "materials",
    page: "material-lab-detail",
    params: { mat: "椴木", thick: "3" },
  });
  assert.equal(parentOf("/material-lab?mat=%E6%A4%B4%E6%9C%A8"), "/material-lab");
  assert.equal(parentOf("/device/laser/fix"), "/device/laser");
  assert.equal(parentOf("/device/laser/fix?from=materials"), "/material-lab");
  assert.equal(parentOf("/device/laser/fix?mat=%E4%BA%9A%E5%85%8B%E5%8A%9B&thick=3&from=materials"), "/material-lab?mat=%E4%BA%9A%E5%85%8B%E5%8A%9B&thick=3");
  assert.equal(parentOf("material-lab-detail"), "/material-lab");
  assert.equal(routeLabel("/material-lab?mat=%E6%A4%B4%E6%9C%A8"), "椴木");
  assert.equal(routeLabel("/device/laser/fix"), "让它刻得更准");

  // 旧地址 /settings/advanced/card 与 /settings/advanced/read 跳转到材料页并分别弹出试刻/读历史卡
  assert.deepEqual(resolveRoute("/settings/advanced/card", desktop), {
    tab: "materials",
    page: "material-lab",
    params: { openTestBurn: "card" },
    redirect: "/material-lab",
  });
  assert.deepEqual(resolveRoute("/settings/advanced/read", desktop), {
    tab: "materials",
    page: "material-lab",
    params: { openTestBurn: "read" },
    redirect: "/material-lab",
  });
  assert.equal(canonicalRoutePath("/settings/advanced/card", desktop), "/material-lab");
  assert.equal(canonicalRoutePath("/settings/advanced/read", desktop), "/material-lab");
  assert.deepEqual(resolveRoute("/device", desktop), { tab: "device", page: "device", params: {} });
  assert.deepEqual(resolveRoute("/device/laser", desktop), { tab: "device", page: "device-laser", params: {} });
  assert.deepEqual(resolveRoute("/device/voice", desktop), { tab: "device", page: "device-voice", params: {} });
  assert.deepEqual(resolveRoute("/device/camera", desktop), { tab: "device", page: "device-camera", params: {} });
  assert.deepEqual(resolveRoute("/settings", desktop), { tab: "settings", page: "settings", params: {} });
  for (const section of ["phone", "ai", "out", "update", "advanced"]) {
    assert.deepEqual(resolveRoute(`/settings/${section}`, desktop), {
      tab: "settings",
      page: `settings-${section}`,
      params: { section },
    });
  }

  // 旧地址跳转
  assert.deepEqual(resolveRoute("/twin", desktop), {
    tab: "home",
    page: "home",
    params: { open3d: true },
    redirect: "/",
  });
  assert.deepEqual(resolveRoute("/voice", desktop), {
    tab: "device",
    page: "device-voice",
    params: {},
    redirect: "/device/voice",
  });
  assert.deepEqual(resolveRoute("/camera", desktop), {
    tab: "device",
    page: "device-camera",
    params: {},
    redirect: "/device/camera",
  });
  assert.deepEqual(resolveRoute("/ai", desktop), {
    tab: "settings",
    page: "settings-advanced",
    params: { section: "advanced" },
    redirect: "/settings/advanced",
  });

  // 权限不足时不可用页面一律回 /
  const webOnly = { voiceEnabled: false, cameraEnabled: false };
  assert.deepEqual(resolveRoute("/voice", webOnly), { tab: "home", page: "home", params: {}, redirect: "/" });
  assert.deepEqual(resolveRoute("/device/voice", webOnly), { tab: "home", page: "home", params: {}, redirect: "/" });
  assert.deepEqual(resolveRoute("/camera", webOnly), { tab: "home", page: "home", params: {}, redirect: "/" });
  assert.deepEqual(resolveRoute("/device/camera", webOnly), { tab: "home", page: "home", params: {}, redirect: "/" });
  // 浏览器开着 USB 摄像头但无语音
  assert.deepEqual(resolveRoute("/camera", { voiceEnabled: false, cameraEnabled: true }), {
    tab: "device",
    page: "device-camera",
    params: {},
    redirect: "/device/camera",
  });
  // 未知路径退回 /
  assert.deepEqual(resolveRoute("/nonexistent/sub", desktop), {
    tab: "home",
    page: "home",
    params: {},
    redirect: "/",
  });

  // 多级下级页解析与层级返回（如 /device/voice/model、/settings/ai/add）
  assert.deepEqual(resolveRoute("/device/voice/model", desktop), {
    tab: "device",
    page: "device-voice-model",
    params: { section: "voice", subpath: "model" },
  });
  assert.deepEqual(resolveRoute("/device/voice/model/asr", desktop), {
    tab: "device",
    page: "device-voice-model-asr",
    params: { section: "voice", subpath: "model/asr" },
  });
  assert.deepEqual(resolveRoute("/settings/ai/add", desktop), {
    tab: "settings",
    page: "settings-ai-add",
    params: { section: "ai", subpath: "add" },
  });
  assert.deepEqual(resolveRoute("/?p=workbench&tool=image", desktop), {
    tab: "home",
    page: "home",
    params: { makeTool: "image" },
    redirect: "/",
  });

  assert.deepEqual(resolveRoute("/?p=workbench", desktop), { tab: "home", page: "home", params: {}, redirect: "/" });
  // parentOf 同时支持 page 名与多级路径
  assert.equal(parentOf("works"), "/");
  assert.equal(parentOf("/?p=works"), "/");
  assert.equal(parentOf("/?p=workbench&tool=text"), "/");
  assert.equal(parentOf("device-laser"), "/device");
  assert.equal(parentOf("device-voice"), "/device");
  assert.equal(parentOf("device-camera"), "/device");
  assert.equal(parentOf("device-voice-model"), "/device/voice");
  assert.equal(parentOf("/device/voice/model/asr"), "/device/voice/model");
  assert.equal(parentOf("/device/voice/model/asr", { voiceMode: "builtin" }), "/device/voice/model");
  assert.equal(parentOf("/device/voice/model/more", { voiceMode: "official" }), "/device/voice");
  assert.equal(parentOf("/device/voice/model/asr", { voiceMode: "official" }), "/device/voice");
  assert.equal(parentOf("/device/voice/model", { voiceMode: "official" }), "/device/voice");
  assert.equal(parentOf("/device/voice/model"), "/device/voice");
  assert.equal(parentOf("/device/voice/who"), "/device/voice/priv");
  assert.equal(parentOf("device-voice-who"), "/device/voice/priv");
  assert.equal(routeLabel(parentOf("/device/voice/who")), "记忆和隐私");
  for (const sub of ["music", "docs", "web", "home"]) {
    assert.equal(parentOf(`/device/voice/${sub}`), "/device/voice/more", `/device/voice/${sub} 返回 more`);
    assert.equal(parentOf(`device-voice-${sub}`), "/device/voice/more");
    assert.equal(routeLabel(parentOf(`/device/voice/${sub}`)), "音乐、资料、联网、家居");
  }
  assert.equal(parentOf("/device/voice/home/connect"), "/device/voice/home");
  assert.equal(parentOf("/device/voice/priv/memory"), "/device/voice/priv");
  assert.equal(voiceParentOf("/device/voice/model/more", { voiceMode: "official" }), "/device/voice");
  assert.equal(voiceParentOf("/device/voice/tools/strict"), "/device/voice");
  assert.equal(voiceParentOf("/device/voice/tools/strict", { voiceMode: "official" }), "/device/voice");
  assert.equal(parentOf("/device/voice/tools"), "/device/voice");
  assert.equal(routeLabel(voiceParentOf("/device/voice/tools/strict")), "小智");
  assert.equal(parentOf("/device/voice"), "/device");
  assert.equal(parentOf("/device"), null);
  assert.equal(parentOf("settings-phone"), "/settings");
  assert.equal(parentOf("settings-advanced"), "/settings");
  assert.equal(parentOf("/settings/ai/add"), "/settings/ai");
  assert.equal(parentOf("/settings/ai"), "/settings");
  assert.equal(parentOf("/settings"), null);
  assert.equal(parentOf("home"), null);
  assert.equal(parentOf("device"), null);
  assert.equal(parentOf("settings"), null);
});

// ============================================================================
// 2. app/useAppRouter.js：导航、历史索引、滚动恢复、返回键与懒加载重试
// ============================================================================

test("useAppRouter：导航、popstate 补序号、滚动恢复、__mossHandleBack 与 loadRouteModule 失败重试", async () => {
  const { loadRouteModule, useAppRouter } = await ssrLoadModule("/src/app/useAppRouter.js");

  // loadRouteModule 失败清缓存允许下一次重试成功
  let attempts = 0;
  await assert.rejects(
    () =>
      loadRouteModule("/__test-retry__", async () => {
        attempts += 1;
        throw new Error("chunk failed");
      }),
    /chunk failed/,
  );
  const loaded = await loadRouteModule("/__test-retry__", async () => {
    attempts += 1;
    return { default: "ok" };
  });
  assert.equal(loaded.default, "ok");
  assert.equal(attempts, 2);

  await withMockBrowser({ pathname: "/" }, async ({ win, doc }) => {
    const mainEl = { scrollTop: 0, focused: 0, focus() { this.focused += 1; } };
    const mainRef = { current: mainEl };
    let topLayerResult = "none";
    const preloaded = [];

    const host = createHookHost(() =>
      useAppRouter({
        voiceEnabled: true,
        cameraEnabled: true,
        mainRef,
        preloadFn: (p) => {
          preloaded.push(p);
          return Promise.resolve();
        },
        closeTopLayerFn: () => topLayerResult,
      }),
    );

    try {
      host.render({});
      assert.equal(host.current().path, "/");
      assert.equal(win.history.state?.obIndex, 0, "首次挂载应补写 obIndex");

      // 在首页滚动后跳到 /draw
      doc.scrollingElement.scrollTop = 240;
      host.current().navigate("/draw");
      await flushTick(10);
      assert.equal(host.current().path, "/draw");
      assert.equal(win.location.pathname, "/draw");
      assert.equal(doc.scrollingElement.scrollTop, 0);
      assert.ok(preloaded.includes("/draw"));

      // 返回键先关最上层弹层；弹层返回 blocked 时不退页且返回 false
      topLayerResult = "closed";
      assert.equal(win.__mossHandleBack(), true);
      assert.equal(host.current().path, "/draw", "关弹层不退页");

      topLayerResult = "blocked";
      assert.equal(win.__mossHandleBack(), false);
      assert.equal(host.current().path, "/draw", "弹窗阻止关闭时不退页");

      // 无弹层时从 /draw 回退到 / 并恢复滚动位置
      topLayerResult = "none";
      assert.equal(win.__mossHandleBack(), true);
      await flushTick(20);
      assert.equal(host.current().path, "/");
      assert.equal(doc.scrollingElement.scrollTop, 240, "返回旧页应恢复原滚动位置");

      // 首页无弹层时返回键返 false（交安卓外壳退后台，不杀进程）
      assert.equal(win.__mossHandleBack(), false);

      // 模拟审批卡自行 pushState({}) 无 obIndex 再派发 popstate：旧地址 /voice 自动重定向到 /device/voice
      win.history.pushState({}, "", "/voice");
      win.dispatchEvent(new Event("popstate"));
      await flushTick(10);
      assert.equal(host.current().path, "/device/voice");
      assert.equal(win.location.pathname, "/device/voice");
      assert.equal(typeof win.history.state?.obIndex, "number");

      // 多级下级页按层级逐级回上一层
      host.current().navigate("/device/voice/model");
      await flushTick(10);
      assert.equal(host.current().path, "/device/voice/model");
      assert.equal(host.current().parentPath, "/device/voice");
      assert.equal(host.current().goUp(), true);
      await flushTick(10);
      assert.equal(host.current().path, "/device/voice");
      assert.equal(host.current().goUp(), true);
      await flushTick(10);
      assert.equal(host.current().path, "/device");

      // replace 原地换地址不涨 index，旧地址 /ai 自动重定向到 /settings/advanced
      const idxBeforeReplace = host.current().index;
      host.current().replace("/ai");
      await flushTick(10);
      assert.equal(host.current().path, "/settings/advanced");
      assert.equal(host.current().index, idxBeforeReplace);
    } finally {
      host.unmount();
    }
    assert.equal(win.__mossHandleBack, undefined, "卸载后清理 __mossHandleBack");
  });

  // 直接打开/刷新在多级深层页（无历史栈）：安卓返回键按层级逐级回上一层，不一步跳回首页
  await withMockBrowser({ pathname: "/device/voice/model" }, async ({ win }) => {
    const mainRef = { current: { scrollTop: 0, focus() {} } };
    const host = createHookHost(() =>
      useAppRouter({
        voiceEnabled: true,
        cameraEnabled: true,
        mainRef,
        preloadFn: () => Promise.resolve(),
        closeTopLayerFn: () => "none",
      }),
    );
    try {
      host.render({});
      assert.equal(host.current().path, "/device/voice/model", "刷新停在原页");
      assert.equal(win.__mossHandleBack(), true);
      await flushTick(10);
      assert.equal(host.current().path, "/device/voice", "深层页按层级回上一层");
    } finally {
      host.unmount();
    }
  });

  // 语音子页按 voiceMode 与真实层级返回，切材料不带旧材料的 thick
  await withMockBrowser({ pathname: "/device/voice/model/more" }, async () => {
    const mainRef = { current: { scrollTop: 0, focus() {} } };
    const host = createHookHost(({ voiceMode }) =>
      useAppRouter({
        voiceEnabled: true,
        cameraEnabled: true,
        voiceMode,
        mainRef,
        preloadFn: () => Promise.resolve(),
        closeTopLayerFn: () => "none",
      }),
    );
    try {
      host.render({ voiceMode: "official" });
      assert.equal(host.current().parentPath, "/device/voice", "官方模式模型子页返回小智");
      host.render({ voiceMode: "builtin" });
      assert.equal(host.current().parentPath, "/device/voice/model", "内置模式模型子页返回用什么模型");

      host.current().navigate("/device/voice/who");
      await flushTick(10);
      assert.equal(host.current().parentPath, "/device/voice/priv");
      host.current().goUp();
      await flushTick(10);
      assert.equal(host.current().path, "/device/voice/priv");

      host.current().navigate("/device/voice/home");
      await flushTick(10);
      assert.equal(host.current().parentPath, "/device/voice/more");
      host.current().goUp();
      await flushTick(10);
      assert.equal(host.current().path, "/device/voice/more");

      // 带 thick 打开椴木，切到胡桃木时不得带上旧 thick
      host.current().navigate("/material-lab?mat=%E6%A4%B4%E6%9C%A8&thick=5");
      await flushTick(10);
      assert.equal(host.current().path, "/material-lab?mat=%E6%A4%B4%E6%9C%A8&thick=5");
      host.current().navigate("/material-lab?mat=%E8%83%A1%E6%A1%83%E6%9C%A8");
      await flushTick(10);
      assert.equal(host.current().path, "/material-lab?mat=%E8%83%A1%E6%A1%83%E6%9C%A8");
    } finally {
      host.unmount();
    }
  });
});

test("SplitTabView 材料右栏：加载中显示 Spinner，读取失败显示「暂时读不到材料库」与重试忙碌态", async () => {
  const React = (await import("react")).default;
  const { renderToStaticMarkup } = await import("react-dom/server");
  const { SplitTabView } = await ssrLoadModule("/src/app/SplitTabView.jsx");

  const baseProps = {
    tab: "materials",
    currentPath: "/material-lab",
    resolvedRoute: { tab: "materials", page: "material-lab", params: {} },
    phone: false,
    voiceEnabled: true,
    cameraEnabled: true,
    sys: {},
    connectionStatus: {},
    setConnectionStatus: () => {},
    dryRunStatus: null,
    mcpStatus: {},
    voiceStatus: {},
    activeJobs: [],
    airAlerts: [],
    hasInflightJob: false,
    homeData: {},
    engrave: {},
    laserProbe: {},
    run: {},
    approvalCount: 0,
    materialsMachine: { machineName: "", profiles: {} },
    shellTestBurn: {},
    navigateTo: () => {},
    replacePath: () => {},
    goUp: () => {},
    openMake: () => {},
    openTestBurn: () => {},
    handleUseMaterial: () => {},
    openConnectionModal: () => {},
    onOpenAuth: () => {},
  };

  const loadingHtml = renderToStaticMarkup(
    React.createElement(SplitTabView, {
      ...baseProps,
      materialsLibrary: {
        materials: {},
        filteredMaterials: [],
        ready: false,
        loaded: false,
        error: "",
        retrying: false,
        readOnly: false,
        searchQuery: "",
        setSearchQuery: () => {},
        retry: () => {},
      },
    }),
  );
  assert.match(loadingHtml, /m-spinner/, "材料右栏加载中应渲染 Spinner 而非空态");
  assert.match(loadingHtml, /正在读取材料库…/);

  const errorHtml = renderToStaticMarkup(
    React.createElement(SplitTabView, {
      ...baseProps,
      materialsLibrary: {
        materials: {},
        filteredMaterials: [],
        ready: false,
        loaded: false,
        error: "材料库读取失败：HTTP 503",
        retrying: true,
        readOnly: false,
        searchQuery: "",
        setSearchQuery: () => {},
        retry: () => {},
      },
    }),
  );
  assert.match(errorHtml, /暂时读不到材料库/);
  assert.match(errorHtml, /材料库读取失败：HTTP 503/);
  assert.match(errorHtml, /重试/);
  assert.match(errorHtml, /aria-busy="true"/, "重试中按钮显示忙碌态");
});

// ============================================================================
// 3. app/connectionReducer.js：纯函数覆盖掉线、上线、增量保引与顶栏降级
// ============================================================================

test("connectionReducer：历史掉线消化、真掉线、旧请求不覆盖、上线同步、增量保引与顶栏在途降级", async () => {
  const { reduceConnection, derivePillStatus } = await ssrLoadModule("/src/app/connectionReducer.js");

  // 1. 首次挂载遇到历史掉线：只消化时间戳，不误亮红灯、不记日志
  const init = { connected: false, summary: "未连接" };
  const hist = reduceConnection(
    init,
    {
      laser_connected: false,
      laser_disconnect_at_ms: 5000,
      laser_disconnect_reason: "旧掉线",
      laser_disconnect_target_key: "serial:COM3:115200",
    },
    { reqStartedAt: 6000, localTargetKey: "serial:COM3:115200", lastDisconnectAt: 0, now: 6100 },
  );
  assert.equal(hist.next, init);
  assert.equal(hist.log, null);
  assert.equal(hist.lastDisconnectAt, 5000);

  // 2. 在线会话遇到目标匹配的掉线：置为未连接、记录 reason 与 warn 日志
  const online = { connected: true, checkedAt: 4000, targetKey: "serial:COM3:115200", summary: "已连接" };
  const drop = reduceConnection(
    online,
    {
      laser_connected: false,
      laser_disconnect_at_ms: 7000,
      laser_disconnect_reason: "串口拔出",
      laser_disconnect_target_key: "serial:COM3:115200",
    },
    { reqStartedAt: 7100, localTargetKey: "serial:COM3:115200", lastDisconnectAt: 5000, now: 7200 },
  );
  assert.equal(drop.next.connected, false);
  assert.equal(drop.next.summary, "串口拔出");
  assert.deepEqual(drop.log, { tag: "DEVICE", message: "串口拔出", level: "warn" });
  assert.equal(drop.lastDisconnectAt, 7000);

  // 3. 旧请求晚到（reqStartedAt <= checkedAt）：绝不覆盖刚连上的状态
  const stale = reduceConnection(
    { connected: true, checkedAt: 9000, targetKey: "serial:COM3:115200", summary: "已连接" },
    { laser_connected: false, laser_disconnect_at_ms: 8500, laser_disconnect_reason: "过时掉线" },
    { reqStartedAt: 8800, localTargetKey: "serial:COM3:115200", lastDisconnectAt: 7000, now: 9100 },
  );
  assert.equal(stale.next.connected, true);

  // 4. 后端已连且目标匹配：从未连接同步上线并带出核实过的气泵
  const up = reduceConnection(
    init,
    {
      laser_connected: true,
      laser_connected_target_key: "network:10.0.0.8:23",
      laser_live_status: { state: "Idle", raw: "<Idle|MPos:0,0,0>" },
      verified_connection_capabilities: {
        target_key: "network:10.0.0.8:23",
        air_assist: { state: "present", command: "M8" },
      },
    },
    { reqStartedAt: 10000, localTargetKey: "network:10.0.0.8:23", lastDisconnectAt: 7000, now: 10050 },
  );
  assert.equal(up.next.connected, true);
  assert.equal(up.next.mode, "network");
  assert.deepEqual(up.next.airAssist, { state: "present", command: "M8" });

  // 5. 实时状态与气泵未变：原引用返回，避免多余重渲染
  const unchanged = reduceConnection(
    up.next,
    {
      laser_connected: true,
      laser_connected_target_key: "network:10.0.0.8:23",
      laser_live_status: { state: "Idle", raw: "<Idle|MPos:0,0,0>" },
      verified_connection_capabilities: {
        target_key: "network:10.0.0.8:23",
        air_assist: { state: "present", command: "M8" },
      },
    },
    { reqStartedAt: 11000, localTargetKey: "network:10.0.0.8:23", lastDisconnectAt: 7000, now: 11050 },
  );
  assert.equal(unchanged.next, up.next);

  // 6. 顶栏状态降级：有在途任务时 connected 降级为 null（状态未知）
  const degraded = derivePillStatus(up.next, { activeJobCount: 1, activeJobsCount: 0 });
  assert.equal(degraded.hasInflightJob, true);
  assert.equal(degraded.pillStatus.connected, null);
  assert.match(degraded.pillStatus.summary, /暂停空闲在线检测/);

  const idlePill = derivePillStatus(up.next, { activeJobCount: 0, activeJobsCount: 0 });
  assert.equal(idlePill.hasInflightJob, false);
  assert.equal(idlePill.pillStatus, up.next);

  // 7. 别的客户端切换了连接的设备：后端报告已连着另一台设备 B，本机必须改为以后端 target_key 为准并清除旧设备 A 的能力
  const switched = reduceConnection(
    {
      ...up.next,
      checkedAt: 10050,
      airAssist: { state: "present", command: "M8" },
      deferredHandshake: true,
    },
    {
      laser_connected: true,
      laser_connected_target_key: "serial:COM7:115200",
      laser_live_status: { state: "Idle", raw: "<Idle|MPos:0,0,0>", target_key: "serial:COM7:115200" },
      verified_connection_capabilities: {
        target_key: "serial:COM7:115200",
        air_assist: { state: "absent", command: null },
      },
    },
    { reqStartedAt: 12000, localTargetKey: "network:10.0.0.8:23", lastDisconnectAt: 7000, now: 12050 },
  );
  assert.equal(switched.next.connected, true);
  assert.equal(switched.next.mode, "serial");
  assert.equal(switched.next.targetKey, "serial:COM7:115200");
  assert.deepEqual(switched.next.airAssist, { state: "absent", command: null });
  assert.equal(switched.next.deferredHandshake, undefined, "切换设备后不得残留旧设备的延迟握手标志");

  // 8. 本机未连接且表单指向旧设备 A，后端已由另一客户端连上设备 B：以后端报告的 target_key 为准上线
  const remoteUp = reduceConnection(
    init,
    {
      laser_connected: true,
      laser_connected_target_key: "network:10.0.0.99:23",
      laser_live_status: { state: "Run", raw: "<Run|MPos:1,2,0>", target_key: "network:10.0.0.99:23" },
    },
    { reqStartedAt: 13000, localTargetKey: "network:10.0.0.8:23", lastDisconnectAt: 7000, now: 13050 },
  );
  assert.equal(remoteUp.next.connected, true);
  assert.equal(remoteUp.next.mode, "network");
  assert.equal(remoteUp.next.targetKey, "network:10.0.0.99:23");
});

// ============================================================================
// 4. app/useSystemInfo.js：一次响应喂齐全部 11/12 件事 + 空跑事件 + 首次更新检查
// ============================================================================

test("useSystemInfo：单次 system/info 完整喂齐全部同步项、空跑事件实时更新、更新检查只跑一次", async () => {
  const { useSystemInfo } = await ssrLoadModule("/src/app/useSystemInfo.js");
  const { JOB_WAKEUP_EVENT } = await ssrLoadModule("/src/api/client.js");
  const { resolveMachineFeaturesForTarget } = await ssrLoadModule("/src/shared/device/deviceConnection.js");
  const { ENGRAVE_ROUTE_EVENT } = await ssrLoadModule("/src/shared/engrave/engraveRoute.js");
  const { TEXT_ORIGIN_EVENT } = await ssrLoadModule("/src/shared/engrave/textOrigin.js");

  await withMockBrowser({}, async ({ win, storage }) => {
    const syncedRoutes = [];
    const syncedOrigins = [];
    win.addEventListener(ENGRAVE_ROUTE_EVENT, (ev) => syncedRoutes.push(ev?.detail?.route));
    win.addEventListener(TEXT_ORIGIN_EVENT, (ev) => syncedOrigins.push(ev?.detail?.origin));
    let updateCheckCalls = 0;
    let pollRound = 0;
    const host = createHookHost(() =>
      useSystemInfo({
        targetKeyRef: { current: "network:10.0.0.21:23" },
        getJsonFn: async () => {
          pollRound += 1;
          // 第一轮保持未连接以完成首次更新检查，第二轮同步上线并触发顶栏在途降级
          const connected = pollRound >= 2;
          return {
            ok: true,
            data: {
              success: true,
              result: {
                mcp: { configured: true, connected: true },
                voice: { mode: "builtin", phase: "idle", device_sessions: 1 },
                laser_connected: connected,
                laser_connected_target_key: connected ? "network:10.0.0.21:23" : "",
                laser_live_status: connected ? { state: "Idle", raw: "<Idle|MPos:0,0,0>" } : null,
                verified_connection_capabilities: {
                  target_key: "network:10.0.0.21:23",
                  verified_at: 1700001000,
                  air_assist: { state: "present", command: "M7" },
                  machine_limits: { x_travel_mm: 280, y_travel_mm: 210 },
                },
                can_edit_operator_settings: false,
                laser_dry_run_enabled: true,
                dry_run_max_feed_mm_min: 1800,
                laser_dry_run_effective_max_feed_mm_min: 900,
                laser_dry_run_remaining_seconds: 120,
                active_job_count: 1,
                agent_activity: "running",
                pending_approval_sig: "apr-1,apr-2",
                ai_preview_sig: "ai-9",
                process_trace_low_disk: true,
                laser_engrave_route: "image",
                laser_text_origin: "lower_left",
                material_write_generation: 3,
                auto_check_update: true,
                check_prerelease: false,
              },
            },
          };
        },
        postJsonFn: async (url) => {
          if (url === "/api/system/check-update") {
            updateCheckCalls += 1;
            return { ok: true, data: { success: true, result: { has_update: true, latest_version: "0.9.0" } } };
          }
          return { ok: true, data: { success: true, result: {} } };
        },
      }),
    );

    try {
      host.render({});
      await flushTick(30);
      assert.equal(host.current().startupUpdate?.latest_version, "0.9.0");
      assert.equal(updateCheckCalls, 1);

      // 第二轮同步上线与顶栏在途降级，且自动更新检查绝不重复发
      win.dispatchEvent(new Event(JOB_WAKEUP_EVENT));
      await flushTick(30);
      const state = host.current();
      assert.equal(state.connectionStatus.connected, true);
      assert.equal(state.pillStatus.connected, null, "active_job_count=1 时顶栏胶囊降级为状态未知");
      assert.equal(state.canEditOperatorSettings, false);
      assert.equal(state.canEditOperatorSettingsRef.current, false);
      assert.deepEqual(state.mcpStatus, { configured: true, connected: true });
      assert.equal(state.voiceStatus.mode, "builtin");
      assert.equal(state.dryRunStatus.enabled, true);
      assert.equal(state.dryRunStatus.effective_max_feed_mm_min, 900);
      assert.deepEqual(state.hints, {
        activeJobCount: 1,
        agentActivity: "running",
        pendingApprovalSig: "apr-1,apr-2",
        aiPreviewSig: "ai-9",
        processTraceLowDisk: true,
      });
      assert.equal(updateCheckCalls, 1, "自动更新检查一次启动只做一次");

      // 核实能力、雕刻路线、文字起点均已落地
      const feat = resolveMachineFeaturesForTarget(storage, {
        connection_mode: "network",
        network_host: "10.0.0.21",
        network_telnet_port: "23",
      });
      assert.deepEqual(feat.air_assist, { state: "present", command: "M7" });
      assert.equal(syncedRoutes.at(-1), "image");
      assert.equal(syncedOrigins.at(-1), "lower_left");

      // moss:dry-run-changed 立即刷新空跑状态
      win.dispatchEvent(new CustomEvent("moss:dry-run-changed", { detail: { enabled: false, remaining_seconds: 0 } }));
      await flushTick(10);
      assert.equal(host.current().dryRunStatus.enabled, false);
    } finally {
      host.unmount();
    }
  });
});

// ============================================================================
// 5. app/useConnectionLifecycle.js：启动静默握手、取消与中途换目标丢弃
// ============================================================================

test("useConnectionLifecycle：启动静默握手、打开连接弹窗即取消、探测中途换目标丢弃结果", async () => {
  const { useConnectionLifecycle } = await ssrLoadModule("/src/app/useConnectionLifecycle.js");
  const { writeUnifiedConnection } = await ssrLoadModule("/src/shared/device/deviceConnection.js");

  // 5a. 打开弹窗调用 cancelStartupProbe 后不再探测
  await withMockBrowser({}, async ({ storage }) => {
    writeUnifiedConnection({ connection_mode: "network", network_host: "10.0.0.30", network_telnet_port: "23" }, storage);
    let probeCalls = 0;
    const statusRef = { current: { connected: false, summary: "未连接" } };
    const host = createHookHost(() =>
      useConnectionLifecycle({
        connectionStatusRef: statusRef,
        setConnectionStatus: (s) => { statusRef.current = s; },
        canEditOperatorSettingsRef: { current: true },
        probeDelayMs: 15,
        postJsonFn: async () => {
          probeCalls += 1;
          return { ok: true, data: { success: true, result: {} } };
        },
      }),
    );
    try {
      host.render({});
      host.current().cancelStartupProbe();
      await flushTick(40);
      assert.equal(probeCalls, 0, "cancelStartupProbe 必须阻止静默握手抢串口");
    } finally {
      host.unmount();
    }
  });

  // 5b. 静默握手期间用户改了目标，迟到结果被丢弃
  await withMockBrowser({}, async ({ storage }) => {
    writeUnifiedConnection({ connection_mode: "network", network_host: "10.0.0.31", network_telnet_port: "23" }, storage);
    let resolveProbe;
    let statusUpdates = 0;
    const statusRef = { current: { connected: false, summary: "未连接" } };
    const host = createHookHost(() =>
      useConnectionLifecycle({
        connectionStatusRef: statusRef,
        setConnectionStatus: (s) => {
          statusUpdates += 1;
          statusRef.current = s;
        },
        canEditOperatorSettingsRef: { current: true },
        probeDelayMs: 5,
        postJsonFn: () =>
          new Promise((resolve) => {
            resolveProbe = resolve;
          }),
      }),
    );
    try {
      host.render({});
      await flushTick(20);
      assert.equal(typeof resolveProbe, "function", "静默握手应已发出");
      // 探测期间切换目标 IP（写入统一存储，模拟用户已改目标）
      writeUnifiedConnection({ connection_mode: "network", network_host: "10.0.0.99", network_telnet_port: "23" }, storage);
      resolveProbe({
        ok: true,
        data: { success: true, result: { connected: true, target_key: "network:10.0.0.31:23" } },
      });
      await flushTick(20);
      assert.equal(statusUpdates, 0, "探测期间换了目标必须丢弃旧结果");
    } finally {
      host.unmount();
    }
  });
});

// ============================================================================
// 7. app/useAlertNavigation.js：提示目标跳转、槽位跳转与 onAction
// ============================================================================

test("useAlertNavigation：go、jumpToSlot 与 onAction 按目标导航且持续性提示不误收", async () => {
  const { useAlertNavigation } = await ssrLoadModule("/src/app/useAlertNavigation.js");
  const { useVoiceNavigation } = await ssrLoadModule("/src/features/voice/useVoiceNavigation.js");
  const { VOICE_GOTO_EVENT, voicePathFor } = await ssrLoadModule("/src/features/voice/voiceRoutes.js");
  await withMockBrowser({ pathname: "/" }, async ({ win }) => {
    const navigated = [];
    const destinations = [];
    win.addEventListener(VOICE_GOTO_EVENT, ({ detail }) => destinations.push(voicePathFor(detail)));
    const posted = [];
    let approvalsOpened = 0;
    let slotJump = null;

    const host = createHookHost(() => {
      useVoiceNavigation("/", (path) => navigated.push(path));
      return useAlertNavigation({
        currentPath: "/",
        mainRef: { current: { scrollTo() {} } },
        voiceEnabled: true,
        voiceStatusRef: { current: { mode: "builtin" } },
        navigate: (p) => navigated.push(p),
        openApprovals: () => { approvalsOpened += 1; },
        setDrawAiSlotJump: (v) => { slotJump = v; },
        approvalOpen: false,
        approvalSig: null,
        activeJobs: [],
        manualAirOffAlerts: [],
        voiceStatus: null,
        lowDisk: null,
        postJsonFn: async (url, body) => {
          posted.push({ url, body });
          return { ok: true, data: { success: true } };
        },
      });
    });

    try {
      host.render({});
      host.current().go({ kind: "approvals" });
      assert.equal(approvalsOpened, 1);

      host.current().go({ kind: "path", path: "/draw" });
      assert.deepEqual(navigated, ["/draw"]);

      host.current().go({ kind: "voice", tab: "models", group: "local-models" });
      assert.equal(navigated.at(-1), "/device/voice/dl");
      assert.equal(destinations.at(-1).anchor, "voice-group-local-models");

      host.current().go({ kind: "ack-air-off", jobIds: ["job-1", "  "] });
      await flushTick(10);
      assert.deepEqual(posted, [{ url: "/api/jobs/acknowledge-stop", body: { job_id: "job-1", confirmed: true } }]);

      host.current().jumpToSlot("draw_image");
      assert.equal(slotJump?.slotId, "draw_image");
      assert.equal(navigated.at(-1), "/draw");

      host.current().jumpToSlot("voice_llm");
      assert.equal(navigated.at(-1), "/device/voice/model/llm");
      assert.equal(destinations.at(-1).anchor, "voice-group-builtin-model-llm");
    } finally {
      host.unmount();
    }
  });
});

// ============================================================================
// 8. app/useWindowClose.js：偏好三态、确认写盘与 Tauri 异步监听早卸载清理
// ============================================================================

test("useWindowClose：moss_close_action 三态、confirm 记偏好与 Tauri 异步 listen 早卸载立刻注销", async () => {
  const { useWindowClose } = await ssrLoadModule("/src/app/useWindowClose.js");

  const invoked = [];
  let resolveListen;
  let unlistenCalls = 0;

  await withMockBrowser(
    {
      tauri: {
        core: {
          invoke: async (cmd) => {
            invoked.push(cmd);
          },
        },
        event: {
          listen: () =>
            new Promise((resolve) => {
              resolveListen = resolve;
            }),
        },
      },
    },
    async ({ win, storage }) => {
      const host = createHookHost(() => useWindowClose());
      host.render({});

      // 默认 ask：收到 moss:close-requested 打开询问弹窗
      win.dispatchEvent(new Event("moss:close-requested"));
      await flushTick(10);
      assert.equal(host.current().open, true);

      // confirm("tray", true) 调用 minimize_to_tray、写存储并关闭弹窗
      await host.current().confirm("tray", true);
      await flushTick(10);
      assert.deepEqual(invoked, ["minimize_to_tray"]);
      assert.equal(storage.getItem("moss_close_action"), "tray");
      assert.equal(host.current().open, false);

      // 已记住 tray 时再次收到关闭请求直接执行而不弹窗
      win.dispatchEvent(new Event("moss:close-requested"));
      await flushTick(10);
      assert.deepEqual(invoked, ["minimize_to_tray", "minimize_to_tray"]);
      assert.equal(host.current().open, false);

      // 卸载早于 Tauri listen resolve：resolve 后立即调用 unlisten()
      host.unmount();
      resolveListen(() => {
        unlistenCalls += 1;
      });
      await flushTick(10);
      assert.equal(unlistenCalls, 1, "卸载早于 listen 完成时必须立刻注销监听");
    },
  );
});

// ============================================================================
// 9. 稳定性护栏：收敛后不再重渲染、不再多发请求（防空转死循环回归）
// ============================================================================

test("S1 稳定性：useAlertNavigation 与 useSystemInfo 收到等价新数组或相同响应后不再重渲染、不再多发请求", async () => {
  const { useAlertNavigation } = await ssrLoadModule("/src/app/useAlertNavigation.js");
  const { useSystemInfo } = await ssrLoadModule("/src/app/useSystemInfo.js");
  const { JOB_WAKEUP_EVENT } = await ssrLoadModule("/src/api/client.js");

  await withMockBrowser({ pathname: "/" }, async ({ win }) => {
    // 9a. 每次渲染传入新引用的等价空数组与等价非空数组，useAlertNavigation 必须收敛，不得反复重渲染
    let airAlertsPayload = [];
    const alertHost = createHookHost(() =>
      useAlertNavigation({
        currentPath: "/",
        mainRef: { current: { scrollTo() {} } },
        voiceEnabled: true,
        voiceStatusRef: { current: null },
        navigate: () => {},
        openApprovals: () => {},
        setDrawAiSlotJump: () => {},
        approvalOpen: false,
        approvalSig: null,
        activeJobs: [],
        manualAirOffAlerts: [...airAlertsPayload],
        voiceStatus: null,
        lowDisk: null,
      }),
    );
    try {
      alertHost.render({});
      await flushTick(30);
      const settledEmpty = alertHost.renderCount();
      assert.ok(settledEmpty <= 3, `空数组挂载后应立即收敛（实际渲染 ${settledEmpty} 次）`);
      await flushTick(40);
      assert.equal(alertHost.renderCount(), settledEmpty, "空数组稳定后不得继续重渲染");

      // 切换为非空手动关气泵提醒，随后每次渲染传新拷贝数组，收敛后同样不得重渲染
      airAlertsPayload = [{ jobId: "job-air-1", target: "COM3", hint: "请关气泵", canAcknowledge: true }];
      alertHost.rerender();
      await flushTick(30);
      const settledNonEmpty = alertHost.renderCount();
      assert.ok(settledNonEmpty - settledEmpty <= 3, `非空数组更新后应快速收敛（增量 ${settledNonEmpty - settledEmpty} 次）`);
      await flushTick(40);
      assert.equal(alertHost.renderCount(), settledNonEmpty, "非空数组稳定后不得继续重渲染");
    } finally {
      alertHost.unmount();
    }

    // 9b. useSystemInfo 连续收到完全相同的响应：稳定后不再触发重渲染，也不会额外多发请求
    let systemFetchCalls = 0;
    const stablePayload = {
      ok: true,
      data: {
        success: true,
        result: {
          mcp: { configured: true, connected: true },
          voice: { mode: "official", phase: "idle" },
          laser_connected: false,
          active_job_count: 0,
          pending_approval_sig: "",
          ai_preview_sig: "",
          process_trace_low_disk: false,
          auto_check_update: false,
        },
      },
    };
    const sysHost = createHookHost(() =>
      useSystemInfo({
        getJsonFn: async () => {
          systemFetchCalls += 1;
          return stablePayload;
        },
        postJsonFn: async () => ({ ok: true, data: { success: true, result: {} } }),
      }),
    );
    try {
      sysHost.render({});
      await flushTick(30);
      assert.equal(systemFetchCalls, 1, "首次挂载只发 1 次 system/info");
      const rendersAfterFirst = sysHost.renderCount();

      // 手动唤醒拉一次完全相同的响应：请求 +1，但状态内容未变，不得引发额外重渲染
      win.dispatchEvent(new Event(JOB_WAKEUP_EVENT));
      await flushTick(30);
      assert.equal(systemFetchCalls, 2);
      assert.equal(sysHost.renderCount(), rendersAfterFirst, "相同响应不得触发多余重渲染");

      // 静置等待短窗口：未到 3000ms 节拍不得自动多发请求或重渲染
      await flushTick(80);
      assert.equal(systemFetchCalls, 2);
      assert.equal(sysHost.renderCount(), rendersAfterFirst);
    } finally {
      sysHost.unmount();
    }
  });
});
