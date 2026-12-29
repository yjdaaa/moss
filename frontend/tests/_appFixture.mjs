// 手机布局与弹窗急停浏览器测试共用的整站假后端：不连真实设备，只记录前端发出的写请求。
import { openTestEnv } from "./_harness.mjs";

export const PHONES = {
  small: { width: 360, height: 740 },
  portrait: { width: 390, height: 844 },
  landscape: { width: 844, height: 390 },
  wide: { width: 915, height: 364 },
  widest: { width: 960, height: 400 },
  tablet: { width: 820, height: 1180 },
};
const ANDROID_UA = "Mozilla/5.0 (Linux; Android 15; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";
const PNG_SVG = `<svg xmlns="http://www.w3.org/2000/svg" width="600" height="400"><rect width="600" height="400" fill="#fff"/><path d="M60 330 L300 60 L540 330 Z" fill="none" stroke="#111" stroke-width="6"/><text x="190" y="280" font-size="70">MOSS</text></svg>`;
const LAYERS = [
  { index: 1, kind: "image", label: "图片雕刻", mode: "raster", power: 300, power_scale: 1000, power_percent: 30, feed_rate: 2400, passes: 1, air: false, air_command: null, lines: [6, 9] },
  { index: 2, kind: "engrave", label: "矢量雕刻", mode: "vector", vector_style: "outline", power: 450, power_scale: 1000, power_percent: 45, feed_rate: 1600, passes: 1, air: true, air_command: "M7", lines: [9, 14] },
  { index: 3, kind: "cut", label: "切割", mode: "cut", power: 850, power_scale: 1000, power_percent: 85, feed_rate: 360, passes: 2, air: true, air_command: "M8", lines: [14, 19] },
];
const SCENE = JSON.stringify({ version: 1, elements: [{ id: "rect-1", type: "rectangle", x: 100, y: 200, width: 140, height: 90, angle: 0, strokeColor: "#1971c2", backgroundColor: "#1971c2", fillStyle: "solid", strokeWidth: 2, strokeStyle: "solid", roughness: 0, opacity: 100, groupIds: [], frameId: null, roundness: null, seed: 11, version: 1, versionNonce: 1, isDeleted: false, boundElements: null, updated: 1, link: null, locked: false }], appState: { viewBackgroundColor: "#ffffff", scrollX: 0, scrollY: 0, zoom: { value: 1 } }, files: {}, filesDropped: false });
const raster = (p, f) => ({ engrave: { raster: { laser_min_power: 0, laser_max_power: p, feed_rate: f, travel_rate: 3000, threshold: 128, passes: 1, pixel_size_mm: 0.1 } } });
const GCODE = ["G21","G90","M4 S0","G0 X0 Y0","G1 X30 Y0 S300 F2400","G1 X30 Y20","G1 X0 Y20","G1 X0 Y0","M5 S0","M2"].join("\n");


/** `webgl` 只有数字孪生用得到；其余页面关掉 WebGL，动态背景自动停用，测试快得多。 */
export const openAppEnv = ({ webgl = false } = {}) =>
  openTestEnv({
    launchOptions: { args: webgl ? ["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] : ["--disable-3d-apis"] },
  });

/** 后端对“不指明机器的急停”的回执：整体结论加逐台结果。 */
export function estopReply(sent, detail, target = "192.0.2.10:23") {
  const message = `${target}：${detail}`;
  return { httpStatus: sent ? 200 : 400, body: { success: sent, result: message, targets: [{ target, sent, message }] } };
}

/**
 * 打开整站。`kind`：local（手机 App 本机）| remote（手机连电脑）| desktop（桌面主窗口）。
 * `touch` 决定触屏与手机布局；`handler(path, body, state)` 可接管单个接口，返回值即 result；
 * 返回 `{ httpStatus, body }` 时按原样回复（模拟失败响应）。
 */
export async function openApp(
  env,
  {
    kind = "local",
    viewport,
    touch = kind !== "desktop",
    connected = true,
    jobs = [],
    approvals = [],
    recent = null,
    theme = null,
    live = null,
    homing = null,
    airOff = [],
    handler = null,
  } = {},
) {
  const base = env.base;
  const context = await env.newContext({
    viewport,
    locale: "zh-CN",
    ...(theme ? { colorScheme: theme } : {}),
    // 禁用多余动效，测试只关心布局与交互
    reducedMotion: "reduce",
    ...(touch ? { userAgent: ANDROID_UA, isMobile: true, hasTouch: true } : {}),
  });
  const st = { connected, jobs, approvals, recent, live, homing, airOff, posts: [], errors: [] };
  const origin = kind === "remote" ? "http://192.0.2.20:9666" : "http://127.0.0.1:9666";
  await context.addInitScript(({ mode, prefTheme }) => {
    window.__TAURI__ = {
      core: {
        invoke: async (command) => {
          if (command === "get_backend_origin") return "http://127.0.0.1:9666";
          if (command === "get_desktop_session" && mode === "desktop") return "a".repeat(64);
          if (mode === "desktop") return null;
          throw new Error(`unavailable: ${command}`);
        },
      },
      event: { listen: async () => () => {} },
    };
    if (prefTheme && !localStorage.getItem("moss_theme")) {
      localStorage.setItem("moss_theme", prefTheme);
    }
    if (mode === "remote") {
      localStorage.setItem("moss.remoteHost", "192.0.2.20:9666");
      localStorage.setItem("laserLab.authToken", "t".repeat(32));
    }
    localStorage.setItem("laser-forge-conn-mode", "network");
    localStorage.setItem("laser-forge-host", "192.0.2.10");
    localStorage.setItem("laser-forge-telnet-port", "23");
  }, { mode: kind, prefTheme: theme });
  const wf = (id, extra = {}) => ({ workflow_id: id, status: "preview_ready", source_type: "text", origin: "desktop", created_at: 1766500000, updated_at: 1766500000, next_actions: ["status", "cancel", "confirm_send"], input: { text: "张三", material: "椴木", thickness_mm: 3, origin: "center" },
    artifacts: { mode: "vector", gcode_file: id + ".gcode", gcode_sha256: "a".repeat(64), path_preview_file: id + ".path.png", image_file: id + ".png", width_mm: 40, height_mm: 15, origin: "center", origin_note: "开刻前把激光头移到木牌中心", frame_mm: { min_x: -20, max_x: 20, min_y: -7.5, max_y: 7.5 }, actual_params: { laser_max_power: 420, power_scale: 1000, feed_rate: 1800, passes: 1 }, time_estimate: { estimated_seconds: 318, estimated_minutes: 5.3 } },
    web: { gcode_preview_url: "/preview?path=" + id + ".path.png", image_preview_url: "/preview?path=" + id + ".png", gcode_download_url: "/preview?path=" + id + ".gcode&download=1" }, ...extra });
  st.workflow = wf;
  await context.route("**/*", async (route) => {
    const req = route.request(); const url = new URL(req.url()); const p = url.pathname;
    if (url.origin === base && !/^\/(api|v1|preview)(\/|$|\?)/.test(p)) return route.continue();
    if (url.protocol === "data:" || url.protocol === "blob:") return route.continue();
    if (url.origin !== base && url.origin !== origin) return route.abort("blockedbyclient");
    const headers = { "access-control-allow-origin": "*", "access-control-allow-headers": "*", "access-control-allow-methods": "*" };
    if (req.method() === "OPTIONS") return route.fulfill({ status: 204, headers });
    const json = (result, status = 200) => route.fulfill({ status, headers, contentType: "application/json", body: JSON.stringify({ success: status < 400, result }) });
    let body = {}; try { body = JSON.parse(req.postData() || "{}"); } catch {}
    if (req.method() !== "GET") st.posts.push({ path: p, body });
    const custom = await handler?.(p, body, st)
      ?? (p === "/api/safe-action" && body.action === "emergency_stop" && !body.job_id && !body.host
        ? estopReply(true, "急停 0x18 已写出")
        : null);
    if (custom?.httpStatus) return route.fulfill({ status: custom.httpStatus, headers, contentType: "application/json", body: JSON.stringify(custom.body) });
    if (custom) return json(custom);
    switch (p) {
      case "/api/health": return json({ ok: true });
      case "/api/system/info": return json({ launch_generation: "a".repeat(32), version: "0.6.0", mcp: { connected: false }, voice: { mode: "official", phase: "idle", level: 0 }, active_job_count: st.jobs.length, pending_approval_sig: st.approvals.map((item) => item.approval_id).join(), ai_preview_sig: "", can_edit_operator_settings: kind !== "remote", can_write_reference_data: kind !== "remote", can_acknowledge_stop: true, machine_profiles: { targets: {} }, laser_framing_shape: "box", laser_engrave_route: "vector", laser_text_origin: "center", ...(st.connected ? { laser_connected: true, laser_connected_target_key: "network:192.0.2.10:23", laser_live_status: st.live || { state: "Idle", raw: "<Idle>" }, verified_connection_capabilities: { target_key: "network:192.0.2.10:23", verified_at: 1766500000, machine_limits: { x_travel_mm: 200, y_travel_mm: 200, ...(st.homing == null ? {} : { homing_enabled: st.homing }) } } } : {}) });
      case "/api/connection/check": st.connected = true; return json({ connected: true, network_connected: true, serial_connected: false, summary: "控制器已连接", machine_limits: { x_travel_mm: 200, y_travel_mm: 200 }, features: { has_air_assist: true }, capabilities: {} });
      case "/api/connection/disconnect": st.connected = false; return json({ connected: false });
      case "/api/engrave-route": return json({ route: "vector" });
      case "/api/text-origin": return json({ origin: "center" });
      case "/api/ui/serial-ports": return json({ ports: [] });
      case "/api/ui/discover-controllers": return json({ controllers: [{ host: "192.0.2.10", port: 23, name: "FluidNC", identity: "FluidNC v3.9.1" }], busy: [], checked: 254, not_controllers: 0, hint: "" });
      case "/api/ui/material-options": return json({ power_scale: 1000, materials: [{ name: "椴木", thicknesses: [3, 5], surface: false }, { name: "亚克力", thicknesses: [3], surface: false }, { name: "阳极氧化铝", thicknesses: [], surface: true }] });
      case "/api/ui/material-recommendation": return json({ laser_max_power: 420, feed_rate: 1800, passes: 1, pixel_size_mm: 0.1 });
      case "/api/text-task/generate": return json(wf("wf-text-1"));
      case "/api/draw/state": return json({ exists: true, scene: SCENE, last_preview: null, form: { material: "椴木", thickness_mm: "3" } });
      case "/api/draw/ai-settings": { const ready = { binding_mode: "registry_ref", readiness: "ready", provider_id: "ali", provider_name: "百炼", protocol: "dashscope", model: "qwen-image", binding_scope: { protocol: "dashscope", canonical_origin: "https://dashscope.aliyuncs.com:443", approved_service_path_prefix: "" } }; return json({ can_edit: kind !== "remote", registry_revision: 1, draw_image: ready, draw_edit: ready, draw_text: ready }); }
      case "/api/draw/preview": return json(wf("wf-draw-1", { source_type: "draw", artifacts: { ...wf("x").artifacts, mode: "layers", gcode_file: "wf-draw-1.gcode", width_mm: 60, height_mm: 40, layers: LAYERS }, draw_lab: { content_fingerprint: "c".repeat(64), job_summary: { can_send: true, material: "椴木", thickness_mm: 3, mode: "layers", actual_width_mm: 60, actual_height_mm: 40, estimated_seconds: 318, estimated_display: "5 分 18 秒", layers: LAYERS, parameter_source: "library" } } }));
      case "/api/workflow":
        if (body.action === "recent") return json({ workflows: st.recent || [wf("wf-recent-1", { status: "completed" })] });
        if (body.action === "status") return json(wf(body.workflow_id));
        if (body.action === "confirm_send") return json({ workflow_id: body.workflow_id, status: "sending", send_result: { running: true, target: "192.0.2.10:23", lines_sent: 10, total_lines: 100 } });
        return json({ workflow_id: body.workflow_id, status: "cancelled", workflows: [] });
      case "/api/jobs/stop-targets": return json({ jobs: st.jobs, manual_air_off_alerts: st.airOff || [], can_acknowledge_stop: true });
      case "/api/safe-action": return json({ ok: true, message: "急停 0x18 已写出" });
      case "/v1/approvals": return json({ approvals: st.approvals, server_time: Math.floor(Date.now() / 1000), ttl_seconds: 120 });
      case "/api/ai/providers": return json({ initialized: true, lifecycle: "registry_active", registry_revision: 1, providers: [{ id: "ali", name: "百炼", protocol: "dashscope", enabled: true, has_key: true, key_hint: "sk-ab••••9f2c", models: [{ id: "qwen-plus", display_name: "Qwen Plus", detected_capabilities: ["chat", "tool_use"], capability_overrides: null, provenance: "heuristic_rule" }], binding_scope: { protocol: "dashscope", canonical_origin: "https://dashscope.aliyuncs.com:443", approved_service_path_prefix: "" } }], slots: {} });
      case "/api/material-lab/calibrations": return json({ calibrations: [] });
      case "/api/material-lab/preview": {
        const cells = Array.from({ length: 25 }, (_, i) => ({
          cell_number: i + 1,
          row: Math.floor(i / 5) + 1,
          column: (i % 5) + 1,
          power: 150 + (i % 5) * 140,
          speed: 600 + Math.floor(i / 5) * 450,
          passes: 1,
          line_interval_mm: 0.1,
        }));
        return json({
          calibration_id: "cal-fixture-1",
          material: body.material || "椴木",
          thickness_mm: body.thickness_mm ?? 3,
          surface_entry: body.surface === true,
          test_type: body.test_type || "card",
          laser_mode: body.laser_mode || "engrave",
          engraving_mode: body.engraving_mode || "raster",
          laser_class: body.laser_class || "diode_low",
          rows: 5,
          columns: 5,
          width_mm: 82,
          height_mm: 86,
          cell_count: cells.length,
          power_min: 150,
          power_max: 710,
          speed_min: 600,
          speed_max: 2400,
          time_estimate: { estimated_seconds: 150, estimated_minutes: 2.5 },
          cells,
          status: "prepared",
        });
      }
      case "/api/material-lab/send":
        return json({ send_result: { running: true, lines_sent: 0, total_lines: 100, target: "192.0.2.10:23" } });
      case "/api/material-lab/status":
        return json({
          calibration_id: body.calibration_id || "cal-fixture-1",
          material: "椴木",
          thickness_mm: 3,
          test_type: "card",
          status: "sending",
          send_result: { status: "sending", running: true, lines_sent: 42, total_lines: 100, target: "192.0.2.10:23" },
        });
      case "/preview": return (url.searchParams.get("path") || "").endsWith(".gcode") ? route.fulfill({ status: 200, headers, contentType: "text/plain", body: GCODE }) : route.fulfill({ status: 200, headers, contentType: "image/svg+xml", body: PNG_SVG });
    }
    if (p.endsWith("/material-lab/bootstrap")) return json({ materials: { power_scale: 1000, materials: { 椴木: { aliases: ["木板"], thicknesses: { 3: raster(500, 1800), 5: raster(620, 1500) } }, 亚克力: { aliases: [], thicknesses: { 3: raster(600, 1200) } }, 阳极氧化铝: { aliases: [], thicknesses: { surface: raster(800, 900) } } } } });
    return json({ workflows: [], jobs: [], ports: [], approvals: [], items: [], calibrations: [], mcp: {} });
  });
  const page = await context.newPage();
  page.setDefaultTimeout(10_000);
  page.on("pageerror", (error) => st.errors.push(error.message));
  const open = async (path) => {
    await page.goto(base + path, { waitUntil: "domcontentloaded", timeout: 20_000 });
    await page.locator("#nav-estop").waitFor({ timeout: 20_000 });
  };
  return { context, page, st, open };
}
