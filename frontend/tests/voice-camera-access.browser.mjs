// 摄像头页「允许小智用这个摄像头」与语音中心那一行说明的浏览器实测（真实页面组件 + 假后端，不碰真摄像头）。
// 验证：默认关；没插也能先打开，插上后问一次、拒绝后不反复问；换口要重新确认；打开只弹一个确认框；内置摄像头拒绝；认不准时让用户选；系统没授权不保存；
// 看不了图时说明原因；保存只带改动的字段；迟到的旧读取不能把刚关掉的开关改回去；
// 默认项与名单；手机和远程页看不到开关。
// Run: node tests/voice-camera-access.browser.mjs (from frontend/)；MOSS_TEST_ONLY=<名称片段> 只跑一部分，MOSS_TEST_SHOTS=<目录> 另存截图。
import assert from "node:assert/strict";
import path from "node:path";
import { openTestEnv, readPickerMenu, registerFixtureMount } from "./_harness.mjs";

const SHOTS = process.env.MOSS_TEST_SHOTS || "";
const DEFAULT_CAMERAS = {
  lan_enabled: false, usb_enabled: false, usb_device_id: "", usb_device_name: "",
  default_source: "ask", auto_fallback_unavailable: false, priority_order: [], allowed_devices: [],
};
const FACETIME = { id: "sys-facetime", name: "FaceTime HD Camera", is_external_usb: false };
const C920 = { id: "sys-c920", name: "Logitech C920", is_external_usb: true };
const DESK = { id: "sys-desk", name: "台面摄像头", is_external_usb: true };
const web = (deviceId, label) => ({ kind: "videoinput", deviceId, label });

const env = await openTestEnv();
const failures = [];

/** 每个场景一个全新页面；`backend` 就是假后端的全部状态。 */
async function open({ cameras = {}, webDevices = [web("w-c920", "Logitech C920")], sysDevices = [FACETIME, C920],
  permission = "authorized", grant = "authorized", lan = null, unavailable = null, targetKind = "cloud", props = {}, viewport = { width: 1280, height: 900 } } = {}) {
  const backend = {
    vision: {
      settings: { source: "auto", local_model: "", use_dialog_llm: false, keep_in_history: false, voice_cameras: { ...DEFAULT_CAMERAS, ...cameras } },
      registry_binding: { binding_mode: "unbound" }, ready: !unavailable, unavailable_reason: unavailable, resolved_target: { kind: targetKind, model: "fake-vision", label: "fake-vision" },
      dialog_llm: { configured: false, url: "", model: "" }, local_models: [],
      local_runtime: { state: "idle", model: null, accelerator: null, error: null },
      lan_status: { configured: Boolean(lan), ready: Boolean(lan), reason: null }, usb_permission: permission, last_host_frame: null,
    },
    sysDevices, permission, grant, saveError: null, calls: [], holdStatus: null,
  };
  const saves = () => backend.calls.filter((c) => c.command === "voice_vision_save").map((c) => c.args.input);
  const count = (command) => backend.calls.filter((c) => c.command === command).length;
  const invoke = async (command, args) => {
    backend.calls.push({ command, args });
    if (command === "voice_vision_status") {
      const snapshot = structuredClone(backend.vision);
      if (backend.holdStatus) await backend.holdStatus;
      return { value: snapshot };
    }
    if (command === "voice_camera_devices") return { value: { permission: backend.permission, devices: backend.sysDevices } };
    if (command === "voice_camera_request_permission") {
      backend.permission = backend.grant;
      return { value: { permission: backend.permission } };
    }
    if (command === "voice_vision_save") {
      if (backend.saveError) return { error: backend.saveError };
      // 与后端「只改摄像头」一致：只认这一个字段，其余设置不动
      assert.deepEqual(Object.keys(args.input), ["voice_cameras"]);
      Object.assign(backend.vision.settings.voice_cameras, args.input.voice_cameras);
      return { value: structuredClone(backend.vision) };
    }
    if (command === "voice_builtin_status") {
      return { value: { running: true, mode: "chat", link_mode: "builtin", models: {}, local: { settings: {}, models: [], ready: {} }, sessions: [], events: [], timings: [],
        devices: [
          { device_id: "aa:01", name: "书房小智", status: "allowed", last_seen_at: 1790000000 },
          { device_id: "aa:02", name: "客厅小智", status: "allowed", last_seen_at: 1790000000 },
        ] } };
    }
    return { value: {} };
  };

  const context = await env.newContext({ viewport, serviceWorkers: "block" });
  const page = await context.newPage();
  page.setDefaultTimeout(process.env.CI || process.env.GITHUB_ACTIONS || process.env.MOSS_VERIFY_BROWSER ? 15_000 : 6_000);
  const pageErrors = [];
  page.on("pageerror", (err) => pageErrors.push(err.message));
  await context.route((url) => url.pathname.startsWith("/api/"), (route) => {
    const pathname = new URL(route.request().url()).pathname;
    const result = pathname === "/api/camera/mjpeg/settings"
      ? { configured: Boolean(lan), url: lan, auth: "none", has_credentials: false, corrupted: false, warning: null, revision: 1 }
      : {};
    return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result }) });
  });
  await page.exposeFunction("__voiceInvoke", invoke);
  await page.addInitScript((devices) => {
    window.__WEB_DEVICES__ = devices;
    window.__GUM_CALLS__ = 0;
    Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: {
      getUserMedia: async () => { window.__GUM_CALLS__ += 1; throw new DOMException("测试里没有真摄像头", "NotFoundError"); },
      enumerateDevices: async () => window.__WEB_DEVICES__.map((item) => ({ ...item })),
      addEventListener() {}, removeEventListener() {},
    } });
    const listeners = new Set();
    window.__EMIT_TAURI_EVENT__ = (name) => [...listeners].filter((item) => item.name === name).forEach((item) => item.cb({ event: name }));
    window.__TAURI__ = {
      core: { invoke: async (command, args) => {
        if (command === "get_backend_origin") return window.location.origin;
        if (command === "get_desktop_session") return "a".repeat(64);
        const { value, error } = await window.__voiceInvoke(command, args || {});
        if (error) throw error;
        return value;
      } },
      event: { listen: async (name, cb) => {
        const entry = { name, cb };
        listeners.add(entry);
        return () => listeners.delete(entry);
      } },
    };
  }, webDevices);
  await registerFixtureMount(page, async ({ React, createRoot, rootEl }, pageProps) => {
    const { refreshDesktopSession } = await import("/src/shared/api/authSession.js");
    await refreshDesktopSession();
    const h = React.createElement;
    const { default: CameraPage } = await import("/src/pages/CameraPage.jsx").then((m) => ({ default: m.default || m.CameraPage }));
    const { default: VoiceVisionCard } = await import("/src/features/voice/VoiceVisionCard.jsx");
    const { AppDialogHost } = await import("/src/ui/AppDialog.jsx");
    const { useVoiceNavigation } = await import("/src/features/voice/useVoiceNavigation.js");
    function App() {
      const [route, setRoute] = React.useState("/camera");
      useVoiceNavigation(route, setRoute);
      window.__GOTO__ = setRoute;
      return h("div", { "data-route": route, style: { height: "100vh", overflow: "auto" } },
        route === "/camera"
          ? h(CameraPage, { onNavigate: setRoute, voiceMode: "builtin", isDesktop: true, hasXiaozhi: true, isRemote: false, isAndroid: false, ...pageProps })
          : h(VoiceVisionCard, { status: null, onNavigate: setRoute }),
        h(AppDialogHost));
    }
    createRoot(rootEl).render(h(App));
  }, props);
  await page.goto(env.fixtureUrl, { waitUntil: "domcontentloaded" });
  const dialog = page.locator('[data-testid="app-dialog"]');
  const answer = async (text) => {
    await dialog.waitFor();
    const message = await dialog.innerText();
    await dialog.locator(".app-dialog-foot button", { hasText: text }).click();
    await dialog.waitFor({ state: "detached" });
    return message;
  };
  const note = (tone) => page.locator(`[data-voice-camera-note="${tone}"]`);
  const shot = (name) => (SHOTS ? page.screenshot({ path: path.join(SHOTS, `${name}.png`) }) : undefined);
  return { page, context, backend, saves, count, dialog, answer, note, shot, pageErrors };
}

const queue = [];
const only = process.env.MOSS_TEST_ONLY || "";
function scenario(name, options, run) {
  if (name.includes(only)) queue.push(() => runScenario(name, options, run));
}

async function runScenario(name, options, run) {
  const ctx = await open(options);
  try {
    await run(ctx);
    assert.deepEqual(ctx.pageErrors, [], "页面不能有未捕获异常");
    assert.equal(await ctx.page.evaluate(() => window.__GUM_CALLS__), 0, "开关绝不能自己打开摄像头画面");
    console.log(`✓ ${name}`);
  } catch (error) {
    failures.push(name);
    console.error(`✗ ${name}\n  ${String(error.stack || error).split("\n").slice(0, 10).join("\n  ")}\n  页面异常：${ctx.pageErrors.join("；") || "无"}`);
  } finally {
    await ctx.context.close();
  }
}

const usbSwitch = "#camera-usb-voice-enabled";
const lanSwitch = "#camera-mjpeg-voice-enabled";

scenario("USB：默认关；取消不保存；允许后只保存这一台；再关掉也只带一个字段", {}, async ({ page, saves, answer, note, shot }) => {
  await page.locator(usbSwitch).waitFor();
  assert.equal(await page.locator(usbSwitch).isChecked(), false);
  assert.equal(await page.locator("#camera-voice-preferences").count(), 0, "没有可用的主机摄像头时不显示默认项");
  await shot("usb-off");
  await page.locator(usbSwitch).click();
  const message = await answer("取消");
  assert.match(message, /Logitech C920/);
  assert.match(message, /不存盘/);
  assert.doesNotMatch(message, /接下来系统会问/);
  assert.deepEqual(saves(), []);
  assert.equal(await page.locator(usbSwitch).isChecked(), false);

  await page.locator(usbSwitch).click();
  await answer("允许");
  await note("ok").waitFor();
  assert.deepEqual(saves(), [{ voice_cameras: { usb_enabled: true, usb_device_id: "sys-c920", usb_device_name: "Logitech C920" } }]);
  assert.equal(await page.locator(usbSwitch).isChecked(), true);
  assert.match(await page.locator("#camera-usb-voice-device").innerText(), /Logitech C920/);
  assert.equal(await page.locator("#camera-usb-voice-replace").count(), 0, "就是当前这台，不给「改用」");
  await shot("usb-on");

  await page.locator(usbSwitch).click();
  await note("ok").filter({ hasText: "已关闭" }).waitFor();
  assert.deepEqual(saves().at(-1), { voice_cameras: { usb_enabled: false } });
  assert.equal(await page.locator(usbSwitch).isChecked(), false);
});

scenario("USB：选着电脑内置摄像头时不能打开", { webDevices: [web("w-ft", "FaceTime HD Camera")] }, async ({ page, saves, dialog, note }) => {
  await page.locator(usbSwitch).click();
  await note("warn").filter({ hasText: "内置" }).waitFor();
  assert.equal(await dialog.count(), 0);
  assert.equal(await page.locator("#camera-usb-voice-choice").count(), 0);
  assert.deepEqual(saves(), []);
});

scenario("USB：两台同名时让用户选，选完才确认并保存", { sysDevices: [FACETIME, C920, { ...C920, id: "sys-c920-b" }] }, async ({ page, saves, dialog, answer, note }) => {
  await page.locator(usbSwitch).click();
  await note("warn").filter({ hasText: "认不准" }).waitFor();
  assert.equal(await dialog.count(), 0);
  const options = (await readPickerMenu(page.locator("#camera-usb-voice-choice"))).map((item) => item.label);
  assert.ok(!options.some((text) => text.includes("FaceTime")), "待选列表里不能有内置摄像头");
  await page.locator("#camera-usb-voice-choice").selectOption("sys-c920-b");
  await answer("允许");
  await note("ok").waitFor();
  assert.equal(saves().at(-1).voice_cameras.usb_device_id, "sys-c920-b");
  assert.equal(await page.locator("#camera-usb-voice-choice").count(), 0);
});

const pendingLine = "#camera-usb-voice-pending";
const ON = { voice_cameras: { usb_enabled: true } };
const BOUND = { voice_cameras: { usb_enabled: true, usb_device_id: "sys-c920", usb_device_name: "Logitech C920" } };

scenario("USB：没插也能先打开，插上后问一次，允许才绑定", { sysDevices: [FACETIME], webDevices: [web("w-ft", "FaceTime HD Camera")] }, async ({ page, backend, saves, dialog, answer, note, shot }) => {
  await page.locator(usbSwitch).click();
  await page.locator(pendingLine).filter({ hasText: "已打开，等待插入 USB 摄像头" }).waitFor();
  assert.equal(await dialog.count(), 0);
  assert.deepEqual(saves(), [ON]);
  assert.equal(await page.locator(usbSwitch).isChecked(), true);
  assert.equal(await page.locator("#camera-usb-voice-device").count(), 0, "没选定时不说小智用的是哪台");
  assert.equal(await page.locator("#camera-voice-preferences").count(), 0, "还用不了时不显示默认项");
  await shot("usb-waiting");
  await page.locator("#camera-source-xiaozhi").click();
  backend.sysDevices = [FACETIME, C920];
  await dialog.waitFor();
  await shot("usb-detected");
  assert.match(await answer("允许"), /检测到「Logitech C920」，给小智用吗？/);
  await page.waitForFunction(() => !document.querySelector('[data-testid="app-dialog"]'));
  await page.locator("#camera-voice-preferences").waitFor();
  assert.deepEqual(saves(), [ON, BOUND]);
  await page.locator("#camera-source-usb").click();
  await page.locator("#camera-usb-voice-device").filter({ hasText: "Logitech C920" }).waitFor();
  assert.equal(await page.locator(pendingLine).count(), 0);
  assert.equal(await note("bad").count(), 0);
});

scenario("USB：拒绝后不绑定，重插和重进页面都不再问，仍能手动选", { cameras: { usb_enabled: true } }, async ({ page, backend, saves, count, dialog, answer, shot }) => {
  const readAgain = async () => {
    const before = count("voice_camera_devices");
    const deadline = Date.now() + 9_000;
    while (count("voice_camera_devices") < before + 2) {
      assert.ok(Date.now() < deadline, "没有继续看有没有插上");
      await page.waitForTimeout(50);
    }
  };
  assert.match(await answer("取消"), /检测到「Logitech C920」/);
  await page.locator(pendingLine).filter({ hasText: "还没给小智用" }).waitFor();
  backend.sysDevices = [FACETIME];
  await page.locator(pendingLine).filter({ hasText: "等待插入" }).waitFor();
  backend.sysDevices = [FACETIME, C920];
  await page.locator(pendingLine).filter({ hasText: "还没给小智用" }).waitFor();
  await readAgain();
  assert.equal(await dialog.count(), 0, "同一台重插不再问");
  await page.evaluate(() => window.__GOTO__("/voice"));
  await page.locator("#voice-group-vision > [data-voice-group-header]").click();
  assert.doesNotMatch(await page.locator("#voice-vision-cameras").innerText(), /USB/, "没确认的不算小智可用");
  await page.evaluate(() => window.__GOTO__("/camera"));
  await page.locator("#camera-usb-voice-choice").waitFor();
  await page.waitForTimeout(200);
  assert.equal(await dialog.count(), 0, "重进页面不再问");
  assert.deepEqual(saves(), []);
  await shot("usb-declined");
  await page.locator("#camera-usb-voice-choice").selectOption("sys-c920");
  await answer("允许");
  await page.locator("#camera-usb-voice-device").waitFor();
  assert.deepEqual(saves(), [BOUND]);
});

scenario("USB：等待时插了多台，让用户选，不猜", { cameras: { usb_enabled: true }, sysDevices: [FACETIME, C920, DESK] }, async ({ page, saves, dialog, answer }) => {
  await page.locator(pendingLine).filter({ hasText: "插了多台" }).waitFor();
  assert.equal(await dialog.count(), 0);
  const options = (await readPickerMenu(page.locator("#camera-usb-voice-choice"))).map((item) => item.label);
  assert.deepEqual(options, ["请选择", "Logitech C920", "台面摄像头"]);
  await page.locator("#camera-usb-voice-choice").selectOption("sys-desk");
  await answer("允许");
  await page.locator("#camera-usb-voice-device").filter({ hasText: "台面摄像头" }).waitFor();
  assert.equal(saves().at(-1).voice_cameras.usb_device_id, "sys-desk");
});

scenario("USB：以前选过的没插着也能重新打开，插回即恢复，不再问", {
  cameras: { usb_device_id: "sys-c920", usb_device_name: "Logitech C920" }, sysDevices: [FACETIME], webDevices: [],
}, async ({ page, backend, saves, dialog }) => {
  await page.locator(usbSwitch).click();
  await page.locator(pendingLine).filter({ hasText: "「Logitech C920」没插着，插回就能用" }).waitFor();
  assert.deepEqual(saves(), [ON], "沿用保存的那台，不改编号");
  backend.sysDevices = [FACETIME, C920];
  await page.locator(pendingLine).waitFor({ state: "detached" });
  assert.match(await page.locator("#camera-usb-voice-device").innerText(), /Logitech C920/);
  assert.equal(await dialog.count(), 0);
  assert.equal(saves().length, 1);
});

const SAVED_A = { usb_device_id: "sys-a", usb_device_name: "旧摄像头 A" };

scenario("USB：以前选过 A，现在插着 B：打开时只问 B，不会直接启用 A", { cameras: SAVED_A }, async ({ page, saves, answer }) => {
  await page.locator(usbSwitch).click();
  assert.match(await answer("取消"), /Logitech C920/);
  assert.deepEqual(saves(), [], "没允许就什么都不保存");
  await page.locator(usbSwitch).click();
  await answer("允许");
  await page.locator("#camera-usb-voice-device").filter({ hasText: "Logitech C920" }).waitFor();
  assert.deepEqual(saves(), [BOUND]);
});

scenario("USB：以前选过 A，现在插着认不准的外置：让用户选", { cameras: SAVED_A, sysDevices: [FACETIME, C920, { ...C920, id: "sys-c920-b" }] }, async ({ page, saves, dialog, answer, note }) => {
  await page.locator(usbSwitch).click();
  await note("warn").filter({ hasText: "认不准" }).waitFor();
  assert.equal(await dialog.count(), 0);
  assert.deepEqual(saves(), []);
  await page.locator("#camera-usb-voice-choice").selectOption("sys-c920-b");
  await answer("允许");
  await note("ok").waitFor();
  assert.equal(saves().at(-1).voice_cameras.usb_device_id, "sys-c920-b");
});

scenario("USB：已打开的 A 不在、插着 B：不追问，但能手动改选 B", { cameras: { ...SAVED_A, usb_enabled: true } }, async ({ page, saves, dialog, answer }) => {
  await page.locator(pendingLine).filter({ hasText: "「旧摄像头 A」没插着" }).waitFor();
  assert.deepEqual((await readPickerMenu(page.locator("#camera-usb-voice-choice"))).map((item) => item.label), ["请选择", "Logitech C920"]);
  await page.waitForTimeout(300);
  assert.equal(await dialog.count(), 0, "用户选的是 A，不能一插 B 就问");
  assert.deepEqual(saves(), []);
  await page.locator("#camera-usb-voice-choice").selectOption("sys-c920");
  await answer("允许");
  await page.locator(pendingLine).waitFor({ state: "detached" });
  assert.deepEqual(saves(), [BOUND]);
});

scenario("USB：收进托盘后不再读设备列表，重新显示时马上再查", { cameras: { usb_enabled: true }, sysDevices: [FACETIME], webDevices: [] }, async ({ page, backend, count }) => {
  await page.locator(pendingLine).filter({ hasText: "等待插入" }).waitFor();
  await page.evaluate(() => window.__EMIT_TAURI_EVENT__("moss:window-hidden"));
  await page.waitForTimeout(200);
  const before = count("voice_camera_devices");
  backend.sysDevices = [FACETIME, C920, DESK];
  await page.waitForTimeout(5_500);
  assert.equal(count("voice_camera_devices"), before, "收进托盘后还在读设备列表");
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.locator(pendingLine).filter({ hasText: "插了多台" }).waitFor({ timeout: 1_500 });
  const shown = count("voice_camera_devices");
  assert.equal(shown, before + 1, "重新显示时只查一次");
  const deadline = Date.now() + 6_000;
  while (count("voice_camera_devices") === shown) {
    assert.ok(Date.now() < deadline, "重新显示后没有继续盯着");
    await page.waitForTimeout(50);
  }
});

scenario("USB：换口后编号变了、名字没变，要确认一次才改绑", {
  cameras: { usb_enabled: true, usb_device_id: "sys-old-port", usb_device_name: "Logitech C920" },
}, async ({ page, saves, dialog, answer }) => {
  await dialog.waitFor();
  assert.deepEqual(saves(), [], "不按名字自动绑定");
  assert.match(await answer("允许"), /检测到「Logitech C920」/);
  await page.locator(pendingLine).waitFor({ state: "detached" });
  assert.deepEqual(saves(), [BOUND]);
});

for (const [permission, text] of [["denied", "系统隐私设置"], ["restricted", "系统策略"], ["unsupported", "仅 macOS 与 Windows"]]) {
  scenario(`USB：系统权限是 ${permission} 时不能打开，已打开的也不说等待插入`, { permission, sysDevices: [FACETIME], webDevices: [] }, async ({ page, backend, saves, count, dialog, note }) => {
    await page.locator(usbSwitch).click();
    await note("bad").filter({ hasText: text }).waitFor();
    assert.deepEqual(saves(), []);
    assert.equal(await page.locator(usbSwitch).isChecked(), false);
    backend.vision.settings.voice_cameras.usb_enabled = true;
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await page.locator(pendingLine).filter({ hasText: text }).waitFor();
    assert.equal(await dialog.count(), 0);
    assert.equal(count("voice_camera_request_permission"), 0);
  });
}

scenario("USB：插上后点了允许但系统没授权，不绑定也不连着弹", { cameras: { usb_enabled: true }, permission: "not_determined", grant: "denied" }, async ({ page, saves, count, dialog, answer, note }) => {
  await dialog.waitFor();
  assert.equal(count("voice_camera_request_permission"), 0, "用户点允许之前不能弹系统授权");
  assert.match(await answer("允许"), /接下来系统会问/);
  await note("bad").waitFor();
  await page.locator(pendingLine).filter({ hasText: "系统隐私设置" }).waitFor();
  assert.equal(await dialog.count(), 0);
  assert.deepEqual(saves(), []);
});

scenario("USB：系统授权被拒绝时不保存", { permission: "not_determined", grant: "denied" }, async ({ page, saves, count, answer, note }) => {
  await page.locator(usbSwitch).click();
  await page.locator('[data-testid="app-dialog"]').waitFor();
  assert.equal(count("voice_camera_request_permission"), 0, "用户点允许之前不能弹系统授权");
  assert.match(await answer("允许"), /接下来系统会问/);
  await note("bad").filter({ hasText: "没有打开" }).waitFor();
  assert.equal(count("voice_camera_request_permission"), 1);
  assert.deepEqual(saves(), []);
  assert.equal(await page.locator(usbSwitch).isChecked(), false);
});

scenario("USB：换了另一台外置摄像头时可以改用", {
  cameras: { usb_enabled: true, usb_device_id: "sys-desk", usb_device_name: "台面摄像头" }, sysDevices: [FACETIME, C920, DESK],
}, async ({ page, saves, answer, note }) => {
  await page.locator("#camera-usb-voice-replace").click();
  assert.match(await answer("允许"), /Logitech C920/);
  await note("ok").waitFor();
  assert.equal(saves().at(-1).voice_cameras.usb_device_id, "sys-c920");
  await page.locator("#camera-usb-voice-replace").waitFor({ state: "detached" });
});

scenario("没有看图模型：摄像头照样能允许，旁边说明原因，点一下去语音中心选", {
  unavailable: "现在看不了图：还没有可用的看图模型", targetKind: "unconfigured",
}, async ({ page, saves, answer, note, shot }) => {
  await page.locator(usbSwitch).waitFor();
  assert.equal(await page.locator("#camera-usb-voice-unavailable").count(), 0, "没打开时不提前打扰");
  await page.locator(usbSwitch).click();
  await answer("允许");
  await note("ok").waitFor();
  assert.equal(saves().length, 1);
  assert.match(await page.locator("#camera-usb-voice-unavailable").innerText(), /还没有可用的看图模型/);
  await shot("vision-missing");
  await page.locator("[data-voice-camera-goto-vision]").click();
  await page.locator('[data-route="/device/voice/model/vis"] #voice-group-vision > [aria-expanded=true]').waitFor();
});

scenario("局域网：没配地址时不能打开", {}, async ({ page }) => {
  await page.locator("#camera-source-mjpeg").click();
  await page.locator(lanSwitch).waitFor();
  assert.equal(await page.locator(lanSwitch).isDisabled(), true);
  assert.match(await page.locator("#camera-mjpeg-voice-row").innerText(), /先在上面填写并保存视频地址/);
});

scenario("局域网：配好地址后打开，只改自己那一项", { lan: "http://camera.test/stream" }, async ({ page, saves, count, answer, note, shot }) => {
  await page.locator("#camera-source-mjpeg").click();
  await page.locator(`${lanSwitch}:not([disabled])`).click();
  await answer("允许");
  await note("ok").waitFor();
  assert.deepEqual(saves(), [{ voice_cameras: { lan_enabled: true } }]);
  assert.equal(count("voice_camera_devices"), 0, "局域网开关不碰 USB 设备");
  await shot("lan-on");
});

scenario("已允许但看图工具被停用时说明原因", { cameras: { usb_enabled: true, usb_device_id: "sys-c920", usb_device_name: "Logitech C920" }, unavailable: "看摄像头的工具已关闭", targetKind: "disabled" }, async ({ page }) => {
  await page.locator("#camera-usb-voice-unavailable").filter({ hasText: "工具已关闭" }).waitFor();
  assert.equal(await page.locator("[data-voice-camera-goto-vision]").count(), 0, "不是模型的问题，不引去选模型");
});

scenario("关掉时后端失败：开关保持打开并报原因", { cameras: { usb_enabled: true, usb_device_id: "sys-c920", usb_device_name: "Logitech C920" } }, async ({ page, backend, note }) => {
  await page.locator(usbSwitch).waitFor();
  backend.saveError = { status: 500, code: "storage", message: "磁盘写不进去" };
  await page.locator(usbSwitch).click();
  await note("bad").filter({ hasText: "没有关掉" }).waitFor();
  assert.equal(await page.locator(usbSwitch).isChecked(), true, "没关成不能显示成已关");
});

scenario("保存失败后重读：别处已改的状态要显示出来", { cameras: { usb_enabled: true, usb_device_id: "sys-c920", usb_device_name: "Logitech C920" } }, async ({ page, backend, note }) => {
  await page.locator(usbSwitch).waitFor();
  backend.saveError = { status: 409, code: "conflict", message: "设置已在别处改过" };
  backend.vision.settings.voice_cameras.usb_enabled = false;
  await page.locator(usbSwitch).click();
  await note("bad").waitFor();
  await page.waitForFunction((id) => !document.querySelector(id).checked, usbSwitch);
});

scenario("刚关掉时，迟到的旧读取不能把开关改回去", { cameras: { usb_enabled: true, usb_device_id: "sys-c920", usb_device_name: "Logitech C920" } }, async ({ page, backend, count, note }) => {
  await page.locator(usbSwitch).waitFor();
  const before = count("voice_vision_status");
  let release;
  backend.holdStatus = new Promise((resolve) => { release = resolve; });
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  const deadline = Date.now() + 5_000;
  while (count("voice_vision_status") === before) {
    assert.ok(Date.now() < deadline, "没有发起重读");
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
  await page.locator(usbSwitch).click();
  await note("ok").filter({ hasText: "已关闭" }).waitFor();
  release();
  await page.waitForTimeout(150);
  assert.equal(await page.locator(usbSwitch).isChecked(), false);
});

scenario("默认项与更多选项：每次只存改动的那项，名单最后一台不能取消", {
  cameras: { usb_enabled: true, usb_device_id: "sys-c920", usb_device_name: "Logitech C920" },
}, async ({ page, saves, count, shot }) => {
  const saved = async (length) => {
    const deadline = Date.now() + 5_000;
    while (saves().length < length) {
      assert.ok(Date.now() < deadline, `只保存了 ${saves().length} 次`);
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
    await page.locator("#camera-voice-default:not([disabled])").waitFor();
    return saves().at(-1);
  };
  await page.locator("#camera-voice-default").waitFor();
  const choices = (await readPickerMenu(page.locator("#camera-voice-default"))).map((item) => item.value);
  assert.deepEqual(choices, ["ask", "xiaozhi", "usb"], "没允许的局域网不列出来");
  await page.locator("#camera-voice-default").selectOption("usb");
  assert.deepEqual(await saved(1), { voice_cameras: { default_source: "usb" } });

  assert.equal(count("voice_builtin_status"), 0, "没展开时不读小智列表");
  await page.locator("#camera-voice-more").click();
  await page.locator("#camera-voice-fallback").click();
  assert.deepEqual(await saved(2), { voice_cameras: { auto_fallback_unavailable: true, priority_order: ["xiaozhi", "lan", "usb"] } });
  await page.locator('#camera-voice-order [data-source="usb"] button').first().click();
  assert.deepEqual(await saved(3), { voice_cameras: { priority_order: ["xiaozhi", "usb", "lan"] } });

  await page.locator("#camera-voice-allowed:not([disabled])").selectOption("some");
  assert.deepEqual(await saved(4), { voice_cameras: { allowed_devices: ["aa:01", "aa:02"] } });
  await shot("preferences");
  await page.locator('[data-voice-camera-device="aa:01"]').click();
  assert.deepEqual(await saved(5), { voice_cameras: { allowed_devices: ["aa:02"] } });
  assert.equal(await page.locator('[data-voice-camera-device="aa:02"]').isDisabled(), true, "清空名单等于全部放行，最后一台不能取消");
});

scenario("语音中心只剩一行，点了去摄像头页", { cameras: { usb_enabled: true, usb_device_id: "sys-c920", usb_device_name: "Logitech C920" } }, async ({ page, shot }) => {
  await page.locator(usbSwitch).waitFor();
  await page.evaluate(() => window.__GOTO__("/voice"));
  await page.locator("#voice-group-vision > [data-voice-group-header]").click();
  const line = page.locator("#voice-vision-cameras");
  await line.waitFor();
  assert.match(await line.innerText(), /小智可用的摄像头：.*USB/);
  assert.doesNotMatch(await line.innerText(), /局域网/);
  await shot("voice-line");
  await page.locator("#voice-vision-goto-camera").click();
  await page.locator('[data-route="/camera"]').waitFor();
});

scenario("窄窗口不横向溢出", { viewport: { width: 420, height: 860 }, cameras: { usb_enabled: true, usb_device_id: "sys-c920", usb_device_name: "Logitech C920" } }, async ({ page, shot }) => {
  await page.locator("#camera-voice-more").click();
  await page.locator("#camera-voice-allowed").scrollIntoViewIfNeeded();
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  assert.ok(overflow <= 0, `横向多出 ${overflow}px`);
  await shot("narrow");
});

for (const [name, props] of [["手机", { isDesktop: false, hasXiaozhi: false, isAndroid: true }], ["远程页", { isRemote: true }]]) {
  scenario(`${name}看不到开关，也不去读设置`, { props, cameras: { usb_enabled: true, lan_enabled: true } }, async ({ page, count }) => {
    await page.locator("#camera-viewport").waitFor();
    await page.waitForTimeout(200);
    assert.equal(await page.locator(".camera-voice-access").count(), 0);
    assert.equal(count("voice_vision_status"), 0);
  });
}

// 场景互不共享状态；CI 2-vCPU 机器按 2 路并发避免上下文互抢，本地保持 4 路
const workers = process.env.CI || process.env.GITHUB_ACTIONS ? 2 : 4;
await Promise.all(Array.from({ length: workers }, async () => {
  while (queue.length > 0) await queue.shift()();
}));
await env.close();
if (failures.length > 0) {
  console.error(`\n${failures.length} 个场景失败：\n- ${failures.join("\n- ")}`);
  process.exitCode = 1;
} else {
  console.log("VOICE_CAMERA_ACCESS_BROWSER_TEST=PASS");
}
