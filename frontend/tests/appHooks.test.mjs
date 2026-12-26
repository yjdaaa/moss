import assert from "node:assert/strict";
import test from "node:test";
import { ssrLoadModule } from "./_viteSsr.mjs";
import { createHookHost, flushTick, withMockBrowser } from "./_hookHost.mjs";

// ============================================================================
// 1. app/routes.js：新地址表、旧地址跳转、权限裁剪、parentOf 与旧外壳路由
// ============================================================================

test("routes.js：resolveRoute 覆盖新地址表、全部旧地址跳转、权限回退与 parentOf", async () => {
  const { TABS, resolveRoute, parentOf, legacyPathToRoute, canonicalRoutePath, routeLabel } = await ssrLoadModule("/src/app/routes.js");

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
    tab: "materials",
    page: "material-lab-fix",
    params: { view: "fix" },
  });
  assert.equal(canonicalRoutePath("/material-lab?mat=%E6%A4%B4%E6%9C%A8", desktop), "/material-lab?mat=%E6%A4%B4%E6%9C%A8");
  assert.equal(canonicalRoutePath("/material-lab?view=fix", desktop), "/material-lab?view=fix");
  assert.equal(parentOf("/material-lab?mat=%E6%A4%B4%E6%9C%A8"), "/material-lab");
  assert.equal(parentOf("/material-lab?view=fix"), "/material-lab");
  assert.equal(parentOf("material-lab-detail"), "/material-lab");
  assert.equal(parentOf("material-lab-fix"), "/material-lab");
  assert.equal(routeLabel("/material-lab?mat=%E6%A4%B4%E6%9C%A8"), "椴木");
  assert.equal(routeLabel("/material-lab?view=fix"), "让它刻得更准");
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
    page: "workbench",
    params: { p: "workbench", tool: "image" },
  });

  // parentOf 同时支持 page 名与多级路径
  assert.equal(parentOf("works"), "/");
  assert.equal(parentOf("/?p=works"), "/");
  assert.equal(parentOf("/?p=workbench&tool=text"), "/");
  assert.equal(parentOf("device-laser"), "/device");
  assert.equal(parentOf("device-voice"), "/device");
  assert.equal(parentOf("device-camera"), "/device");
  assert.equal(parentOf("device-voice-model"), "/device/voice");
  assert.equal(parentOf("/device/voice/model/asr"), "/device/voice/model");
  assert.equal(parentOf("/device/voice/model"), "/device/voice");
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

  // 旧外壳地址判定仍原样保留
  assert.equal(legacyPathToRoute("/voice", true, true), "/voice");
  assert.equal(legacyPathToRoute("/voice", false, true), "/");
  assert.equal(legacyPathToRoute("/camera", false, true), "/camera");
  assert.equal(legacyPathToRoute("/camera", false, false), "/");
  assert.equal(legacyPathToRoute("/twin", false, false), "/twin");
  assert.equal(legacyPathToRoute("/ai", false, false), "/ai");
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
  const { resolveMachineFeaturesForTarget } = await ssrLoadModule("/src/deviceConnection.js");
  const { ENGRAVE_ROUTE_EVENT } = await ssrLoadModule("/src/engraveRoute.js");
  const { TEXT_ORIGIN_EVENT } = await ssrLoadModule("/src/textOrigin.js");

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
  const { writeUnifiedConnection } = await ssrLoadModule("/src/deviceConnection.js");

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
// 6. app/useGlobalEstop.js【安全】：顺序红线、忙时重按与 9 个结果分支逐字检验
// ============================================================================

test("estopResultView：九个结果分支文案、标题、tone 与 interim 逐字不变", async () => {
  const { estopResultView } = await ssrLoadModule("/src/app/useGlobalEstop.js");
  const dummyPromise = Promise.resolve({ kind: "sent" });

  // 1a. untargeted + ambiguous (interim)
  assert.deepEqual(
    estopResultView({ kind: "ambiguous", jobs: [{}, {}], untargeted: dummyPromise }),
    [{
      message: "检测到 2 个可能仍在运行的任务。无法安全地猜测要停止哪台设备，请在对应任务中按急停；紧急情况使用实体急停。",
      title: "多个停止目标",
      tone: "warning",
      interim: true,
    }],
  );

  // 1b. untargeted + none (interim)
  assert.deepEqual(
    estopResultView({ kind: "none", untargeted: dummyPromise }),
    [{
      message: "没有找到正在下发的任务。如设备仍在运动或出光，请立即使用实体急停。",
      title: "停止状态未知",
      tone: "warning",
      interim: true,
    }],
  );

  // 1c. untargeted + lookup_failed (interim)：必须注明其他设备的任务状态未知
  assert.deepEqual(
    estopResultView({ kind: "lookup_failed", untargeted: dummyPromise }),
    [{
      message: "无法查询后端当前任务，其他设备的任务状态未知，不能确认软件急停能否发送。请立即使用实体急停。",
      title: "停止状态未知",
      tone: "warning",
      interim: true,
    }],
  );

  // 2. untargeted late sent (none & ambiguous)
  assert.deepEqual(
    estopResultView({ kind: "none", untargeted: dummyPromise }, { kind: "sent", message: "0x18 OK" }),
    [{
      message: "0x18 OK。停止尚未确认，请现场检查机床状态；必要时按实体急停。",
      title: "已发送急停",
      tone: "warning",
      interim: false,
    }],
  );
  assert.deepEqual(
    estopResultView({ kind: "ambiguous", jobs: [{}, {}], untargeted: dummyPromise }, { kind: "sent", message: "" }),
    [{
      message:
        "急停 0x18 已写出。停止尚未确认，请现场检查机床状态；必要时按实体急停。检测到 2 个可能仍在运行的任务。无法安全地猜测要停止哪台设备，请在对应任务中按急停；紧急情况使用实体急停。",
      title: "已发送急停",
      tone: "warning",
      interim: false,
    }],
  );

  // 3. untargeted late failed
  assert.deepEqual(
    estopResultView({ kind: "none", untargeted: dummyPromise }, { kind: "failed", message: "超时" }),
    [{
      message: "没有找到正在下发的任务。如设备仍在运动或出光，请立即使用实体急停。\n补发急停没有成功：超时",
      title: "停止状态未知",
      tone: "error",
      interim: false,
    }],
  );

  // 4. connectedFallback failed + pageHandled
  assert.deepEqual(
    estopResultView({
      kind: "none",
      pageHandled: true,
      connectedFallback: { kind: "failed", message: "串口断开" },
      untargeted: null,
    }),
    [{
      message: "当前已连接设备：串口断开。请立即使用实体急停，并检查设备连接。",
      title: "急停未确认",
      tone: "error",
      interim: false,
    }],
  );

  // 5. ambiguous：只有 connectedFallback 确实成功时才写“已补发急停 0x18”；仅 pageHandled 未证实成功不得谎称已补发
  assert.deepEqual(
    estopResultView({ kind: "ambiguous", jobs: [{}, {}, {}], pageHandled: true, untargeted: null }),
    [{
      message: "检测到 3 个可能仍在运行的任务。无法安全地猜测要停止哪台设备，请在对应任务中按急停；紧急情况使用实体急停。",
      title: "多个停止目标",
      tone: "warning",
      interim: false,
    }],
  );
  assert.deepEqual(
    estopResultView({
      kind: "ambiguous",
      jobs: [{}, {}],
      pageHandled: false,
      connectedFallback: { kind: "sent", message: "0x18 OK" },
      untargeted: null,
    }),
    [{
      message: "已向当前已连接设备补发急停 0x18；另检测到 2 个可能仍在运行的任务，无法安全地猜测其设备，请在对应任务中按急停；紧急情况使用实体急停。",
      title: "多个停止目标",
      tone: "warning",
      interim: false,
    }],
  );

  // 6. pageHandled（无补发失败）→ 页面自行报告，不额外弹窗
  assert.deepEqual(estopResultView({ kind: "none", pageHandled: true, untargeted: null }), []);

  // 7. outcome.kind === "sent" + connectedFallback sent
  assert.deepEqual(
    estopResultView({
      kind: "sent",
      message: "任务已停",
      connectedFallback: { kind: "sent", message: "串口已写出" },
      untargeted: null,
    }),
    [{
      message: "任务已停；另已向当前已连接设备补发：串口已写出。停止尚未确认，请现场检查机床状态；必要时按实体急停。",
      title: "已发送急停",
      tone: "warning",
      interim: false,
    }],
  );

  // 8. outcome.kind === "failed"
  assert.deepEqual(
    estopResultView({ kind: "failed", message: "写入失败", untargeted: null }),
    [{
      message: "写入失败。请立即使用实体急停，并检查设备连接。",
      title: "急停未确认",
      tone: "error",
      interim: false,
    }],
  );

  // 9. fallbackSent (none vs lookup_failed)
  assert.deepEqual(
    estopResultView({
      kind: "none",
      pageHandled: false,
      connectedFallback: { kind: "sent", message: "COM3 0x18" },
      untargeted: null,
    }),
    [{
      message: "COM3 0x18。停止尚未确认，请现场检查机床状态；必要时按实体急停。",
      title: "已发送急停",
      tone: "warning",
      interim: false,
    }],
  );
  assert.deepEqual(
    estopResultView({
      kind: "lookup_failed",
      pageHandled: false,
      connectedFallback: { kind: "sent", message: "COM3 0x18" },
      untargeted: null,
    }),
    [{
      message: "无法查询后端当前任务，其他设备的任务状态未知；已按当前已连接设备补发：COM3 0x18。停止尚未确认，请现场检查机床状态；必要时按实体急停。",
      title: "已发送急停",
      tone: "warning",
      interim: false,
    }],
  );
  // 10. connectedFallback 失败带 connectedTarget 时明确指明哪台已连接设备没停住
  assert.deepEqual(
    estopResultView({
      kind: "none",
      pageHandled: true,
      connectedTarget: { connection_mode: "network", host: "192.0.2.10", telnet_port: 23 },
      connectedFallback: { kind: "failed", message: "连接拒绝" },
      untargeted: null,
    }),
    [{
      message: "当前已连接设备（192.0.2.10:23）：连接拒绝。请立即使用实体急停，并检查设备连接。",
      title: "急停未确认",
      tone: "error",
      interim: false,
    }],
  );
});

test("useGlobalEstop.press：严格顺序（广播作废→未返回提示→忙时记重按返回后再发）与 untargeted 先弹 interim 再等结果", async () => {
  const { useGlobalEstop } = await ssrLoadModule("/src/app/useGlobalEstop.js");

  const order = [];
  const shownDialogs = [];
  const resolvers = [];
  let runSeq = 0;

  const host = createHookHost(() =>
    useGlobalEstop({
      connectionStatusRef: { current: { connected: false } },
      readConnectionFn: () => null,
      announceFn: () => order.push("announce"),
      warnUnansweredFn: () => order.push("warn"),
      beginRunFn: () => {
        runSeq += 1;
        order.push(`begin:${runSeq}`);
        return runSeq;
      },
      trackFn: (fn) => fn(),
      showResultFn: async (message, opts) => {
        shownDialogs.push({ message, ...opts });
      },
      triggerFn: () =>
        new Promise((resolve) => {
          order.push(`trigger:${runSeq}`);
          resolvers.push(resolve);
        }),
    }),
  );

  try {
    host.render({});
    // 第一次按下
    host.current().press();
    assert.deepEqual(order, ["announce", "warn", "begin:1", "trigger:1"]);

    // 仍在途时第二次按下：照常广播作废与提示上一轮未返回，不并发第二轮，记下重按
    host.current().press();
    assert.deepEqual(order, ["announce", "warn", "begin:1", "trigger:1", "announce", "warn"]);
    assert.equal(resolvers.length, 1);

    // 第一轮返回 untargeted Promise：先立刻弹 interim，且因为记过重按，自动触发第二轮
    let resolveLate;
    const latePromise = new Promise((resolve) => {
      resolveLate = resolve;
    });
    resolvers[0]({ kind: "none", untargeted: latePromise });
    await flushTick(15);

    assert.equal(resolvers.length, 2, "忙时按过急停，第一轮结束后必须自动再发一轮");
    assert.equal(shownDialogs.length, 1, "untargeted 必须不等 late 返回就先弹 interim 提示");
    assert.equal(shownDialogs[0].interim, true);
    assert.equal(shownDialogs[0].run, 1);

    // late 返回后顶替弹窗
    resolveLate({ kind: "sent", message: "0x18 已发" });
    await flushTick(15);
    assert.equal(shownDialogs.length, 2);
    assert.equal(shownDialogs[1].title, "已发送急停");
    assert.equal(shownDialogs[1].run, 1);

    // 结束第二轮
    resolvers[1]({ kind: "sent", message: "第二轮 0x18", untargeted: null });
    await flushTick(15);
    assert.equal(shownDialogs.length, 3);
    assert.equal(shownDialogs[2].run, 2);
  } finally {
    host.unmount();
  }
});

test("B1 useGlobalEstop：切机器连按急停时每按一次立即向当时连着的设备直发（A/B/C 一台都不漏），任务查询仍合并", async () => {
  const { useGlobalEstop } = await ssrLoadModule("/src/app/useGlobalEstop.js");

  const connStatusRef = {
    current: { connected: true, targetKey: "network:192.0.2.1:23" },
  };
  const directSent = [];
  let lookupCount = 0;
  let releaseFirstLookup;
  let lookupRound = 0;
  const shownDialogs = [];

  const host = createHookHost(() =>
    useGlobalEstop({
      connectionStatusRef: connStatusRef,
      readConnectionFn: () => null,
      announceFn: () => {},
      warnUnansweredFn: () => {},
      beginRunFn: (() => {
        let r = 0;
        return () => ++r;
      })(),
      trackFn: (fn) => fn(),
      showResultFn: async (message, opts) => {
        shownDialogs.push({ message, ...opts });
      },
      getTargetsFn: async () => {
        lookupCount += 1;
        lookupRound += 1;
        if (lookupRound === 1) {
          return new Promise((resolve) => {
            releaseFirstLookup = resolve;
          });
        }
        return { ok: true, data: { success: true, result: { jobs: [] } } };
      },
      sendStopFn: async (_path, body) => {
        directSent.push(body.host || body.port || "untargeted");
        return { ok: true, data: { success: true, result: `0x18 -> ${body.host || body.port || "untargeted"}` } };
      },
      notifyPageFn: () => false,
    }),
  );

  try {
    host.render({});

    // 1. 连着设备 A 按急停（任务查询挂起，A 已直发）
    host.current().press();
    await flushTick(10);
    assert.deepEqual(directSent, ["192.0.2.1"]);
    assert.equal(lookupCount, 1);

    // 2. 第一轮还没回来时，切到设备 B 再按急停 -> 必须立刻直发给 B，不等第一轮返回！
    connStatusRef.current = { connected: true, targetKey: "network:192.0.2.2:23" };
    host.current().press();
    await flushTick(10);
    assert.deepEqual(
      directSent,
      ["192.0.2.1", "192.0.2.2"],
      "B1：切到设备 B 按急停时必须立刻直发给 B，绝不能等上一轮返回后被覆盖漏停",
    );
    assert.equal(lookupCount, 1, "任务查询部分仍可合并等待上一轮结束");

    // 3. 随后切到设备 C 再按一次急停 -> 立即直发给 C；第一轮返回后合并任务查询复用 C 的直发结果，不漏 B 也不重复多发
    connStatusRef.current = { connected: true, targetKey: "network:192.0.2.3:23" };
    host.current().press();
    await flushTick(10);
    assert.deepEqual(directSent, ["192.0.2.1", "192.0.2.2", "192.0.2.3"]);
    assert.equal(lookupCount, 1, "连续三次按下期间任务查询仍合并为一次后续补查");

    releaseFirstLookup({ ok: true, data: { success: true, result: { jobs: [] } } });
    await flushTick(30);
    assert.deepEqual(directSent, ["192.0.2.1", "192.0.2.2", "192.0.2.3"], "A/B/C 各精确收到一次急停，一台不漏、不重复多发");
    assert.equal(lookupCount, 2, "合并后的任务查询在第一轮结束后补查一次");
    assert.ok(shownDialogs.length > 0);
  } finally {
    host.unmount();
  }
});

test("忙时再按急停：当时没连着就记成没连着，之后才连上的设备不得收到急停", async () => {
  const { useGlobalEstop } = await ssrLoadModule("/src/app/useGlobalEstop.js");
  for (const connectedAtSecondPress of [false, true]) {
    const connStatusRef = { current: { connected: true, targetKey: "network:192.0.2.1:23" } };
    const sent = [];
    const pageTargets = [];
    let releaseLookup;
    let lookups = 0;
    const host = createHookHost(() =>
      useGlobalEstop({
        connectionStatusRef: connStatusRef,
        announceFn: () => {},
        warnUnansweredFn: () => {},
        trackFn: (fn) => fn(),
        showResultFn: async () => {},
        getTargetsFn: async () => {
          lookups += 1;
          if (lookups === 1) await new Promise((resolve) => { releaseLookup = resolve; });
          return { ok: true, data: { success: true, result: { jobs: [] } } };
        },
        sendStopFn: async (_path, body) => {
          sent.push(body);
          return { ok: true, data: { success: true, result: "0x18 已写出" } };
        },
        notifyPageFn: (opts) => { pageTargets.push(opts.connectedTarget); return false; },
      }),
    );
    try {
      host.render({});
      host.current().press();
      await flushTick(5);
      // 断开 A 后再按；随后才连上 B
      if (!connectedAtSecondPress) connStatusRef.current = { connected: false, targetKey: "network:192.0.2.1:23" };
      host.current().press();
      connStatusRef.current = { connected: true, targetKey: "network:192.0.2.2:23" };
      releaseLookup();
      await flushTick(30);
      assert.equal(lookups, 2, "再按一次要补做任务查询");
      assert.deepEqual(
        sent.filter((body) => body.host === "192.0.2.2"),
        [],
        `B 是后来才连上的：${JSON.stringify(sent)}`,
      );
      assert.equal(sent.filter((body) => body.host === "192.0.2.1").length, connectedAtSecondPress ? 2 : 1);
      assert.equal(pageTargets.at(-1)?.host ?? null, connectedAtSecondPress ? "192.0.2.1" : null, "交给页面的也是当时的快照");
    } finally {
      host.unmount();
    }
  }
});

test("换机连按急停：A 失败、B 成功、C 成功连按，A 的失败提示仍在且成功提示写明设备地址", async () => {
  const { useGlobalEstop } = await ssrLoadModule("/src/app/useGlobalEstop.js");
  const appDialog = await ssrLoadModule("/src/appDialog.js");

  appDialog.resetDialogs();
  const unsub = appDialog.subscribe(() => {});
  const connStatusRef = {
    current: { connected: true, targetKey: "network:192.0.2.1:23" },
  };
  let releaseFirstLookup;
  let lookupRound = 0;

  const host = createHookHost(() =>
    useGlobalEstop({
      connectionStatusRef: connStatusRef,
      readConnectionFn: () => null,
      announceFn: () => {},
      warnUnansweredFn: () => {},
      beginRunFn: (() => {
        let r = 0;
        return () => ++r;
      })(),
      trackFn: (fn) => fn(),
      showResultFn: appDialog.showEstopResult,
      getTargetsFn: async () => {
        lookupRound += 1;
        if (lookupRound === 1) {
          return new Promise((resolve) => {
            releaseFirstLookup = resolve;
          });
        }
        return { ok: true, data: { success: true, result: { jobs: [] } } };
      },
      sendStopFn: async (_path, body) => {
        if (body.host === "192.0.2.1") {
          return { ok: false, status: 500, data: { success: false, result: "连接超时" } };
        }
        return { ok: true, status: 200, data: { success: true, result: "急停 0x18 已写出" } };
      },
      notifyPageFn: () => false,
    }),
  );

  try {
    host.render({});

    // A 失败（任务查询挂起）、换机 B 成功、换机 C 成功连按
    host.current().press();
    await flushTick(10);
    connStatusRef.current = { connected: true, targetKey: "network:192.0.2.2:23" };
    host.current().press();
    await flushTick(10);
    connStatusRef.current = { connected: true, targetKey: "network:192.0.2.3:23" };
    host.current().press();
    await flushTick(10);

    releaseFirstLookup({ ok: true, data: { success: true, result: { jobs: [] } } });
    await flushTick(30);

    // 队头必须仍是 A 的失败提示，绝不能被 B/C 的成功顶掉
    const head = appDialog.getCurrentDialog();
    assert.ok(head, "应存在急停结果弹窗");
    assert.equal(head.tone, "error", `A 失败提示不得被 B/C 成功顶掉，当前队头：${head.message}`);
    assert.match(head.message, /192\.0\.2\.1:23/, `队头必须是 A 的失败提示，实际：${head.message}`);

    // 确认掉 A 的失败提示后，能看到带设备地址的成功提示（C）
    appDialog.resolveDialog(head.id, true);
    const next = appDialog.getCurrentDialog();
    assert.ok(next, "应保留后续成功提示");
    assert.equal(next.tone, "warning");
    assert.match(next.message, /192\.0\.2\.[23]:23/, `成功提示必须写明设备地址，实际：${next.message}`);
  } finally {
    host.unmount();
    appDialog.resetDialogs();
    unsub();
  }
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
    let settingsOpen = false;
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
        setShowSettingsModal: (v) => { settingsOpen = v; },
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
      assert.equal(settingsOpen, false);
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
        setShowSettingsModal: () => {},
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
