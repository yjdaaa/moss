// 全局“小智 · 雕刻同步”悬浮小窗的浏览器测试（2026-11-16 用户要求）。
// 需求：语音让 MOSS 干什么，任何页面都能同步看到（只显示雕刻相关）；可收成小胶囊并记在本机；
// 不显示对话原文；待确认预览只给入口，不重复确认 / 发送；浏览器（无桌面端）模式隐藏语音部分。
// 全部为回环假数据：不连设备、不连真实后端。
// Run: node tests/voice-dock.browser.mjs   (from frontend/; needs Playwright + Edge, or PLAYWRIGHT_CHANNEL=chrome)
import assert from "node:assert/strict";
import { openTestEnv, waitUntil } from "./_harness.mjs";

const { local, newContext, close } = await openTestEnv();
try {

  const now = Math.floor(Date.now() / 1000);
  const secretTranscript = "帮我刻生日快乐给妈妈";
  const state = {
    voice: { mode: "builtin", device_sessions: 1, phase: "thinking", level: 0 },
    sessions: [{ session_id: "s1", device_id: "aa:bb:cc:11:22:33", state: "thinking", active_tool: "laser_workflow_tool" }],
    jobs: [{ job_id: "job-9", workflow_id: "wf-9", state: "running", phase: "streaming", mode: "network", target: "127.0.0.1:2301", lines_sent: 37, total_lines: 100, elapsed_ms: 62_000 }],
    workflows: [],
  };
  const posts = [];
  const invoked = [];
  let systemInfoHits = 0;

  const setup = async (context, { desktop }) => {
    if (desktop) {
      await context.exposeFunction("__fakeInvoke", async (command) => {
        invoked.push(command);
        if (command === "get_backend_origin") return "http://127.0.0.1:9666";
        if (command === "get_desktop_session") return "a".repeat(64);
        if (command === "voice_status") return { mode: "builtin", settings: {}, server: {}, device: {}, strict: { enabled: false }, mcp: { endpoints: [], tools: [] } };
        if (command === "voice_builtin_status") {
          // 真实状态里还带调试轨迹（识别原文与回复）；小窗绝不能显示这些
          return { running: true, mode: "chat", sessions: state.sessions, debug_traces: [{ raw_asr: secretTranscript, reply: "好的，正在生成预览" }], events: [{ text: secretTranscript }] };
        }
        throw new Error(`Synthetic Tauri command unavailable: ${command}`);
      });
      await context.addInitScript(() => {
        window.__TAURI__ = { core: { invoke: (command, args) => window.__fakeInvoke(command, args) }, event: { listen: async () => () => {} } };
        localStorage.setItem("laser-forge-conn-mode", "network");
        localStorage.setItem("laser-forge-host", "192.0.2.10");
        localStorage.setItem("laser-forge-telnet-port", "23");
      });
    }
    const json = (route, result) => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result }) });
    await context.route("**/*", async (route) => {
      const request = route.request();
      const target = new URL(request.url());
      if (target.origin === new URL(local).origin) {
        // 浏览器模式下前端直接打同源 /api：同样回假数据
        if (!target.pathname.startsWith("/api/") && !target.pathname.startsWith("/v1/")) return route.continue();
      } else if (!(target.hostname === "127.0.0.1" && target.port === "9666")) {
        return route.abort("blockedbyclient");
      }
      const body = request.postDataJSON?.() || {};
      if (request.method() === "POST") posts.push({ path: target.pathname, body });
      if (target.pathname === "/api/system/info") {
        systemInfoHits += 1;
        return json(route, { mcp: { connected: false }, voice: state.voice });
      }
      if (target.pathname === "/api/jobs/stop-targets") return json(route, { jobs: state.jobs });
      if (target.pathname === "/api/workflow" && body.action === "recent") return json(route, { workflows: state.workflows });
      if (target.pathname === "/v1/approvals") return json(route, { approvals: [], server_time: now, ttl_seconds: 120 });
      return json(route, { mcp: {}, approvals: [], jobs: [] });
    });
  };

  // ---------- 桌面端 ----------
  const context = await newContext({ viewport: { width: 1440, height: 1000 } });
  await setup(context, { desktop: true });
  const page = await context.newPage();
  await page.clock.install();
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto(local, { waitUntil: "domcontentloaded" });

  // 1. 小智在想、调用了雕刻工具、有任务在跑：任何页面右下角都能看到，且不显示对话原文
  const dock = page.locator("#voice-dock");
  await dock.waitFor({ timeout: 20_000 });
  await page.locator("#voice-dock-tool").filter({ hasText: "正在调用：雕刻任务" }).waitFor({ timeout: 10_000 });
  assert.equal(await page.locator("#voice-dock-phase").innerText(), "思考中");
  assert.match(await dock.innerText(), /1 台小智在线/);
  await page.locator("#voice-dock-job-text").filter({ hasText: "雕刻 37% · 正在发送 G-code" }).waitFor({ timeout: 10_000 });
  assert.ok(!(await page.locator("body").innerText()).includes(secretTranscript), "不得显示识别原文或回复");

  // 2. 任务收起后保留顶栏入口，小智活动条不遮挡入口，也能重新打开任务
  await page.locator("#job-progress-minimize").click();
  await page.locator("#job-progress-dock").waitFor({ state: "detached" });
  const voiceBox = await dock.boundingBox();
  const jobBox = await page.locator("#nav-hardware-status").boundingBox();
  assert.ok(jobBox.y + jobBox.height <= voiceBox.y + 0.5);
  await page.locator("#voice-dock-job").click();
  await page.locator("#job-progress-minimize").click();

  // 3. 收成小胶囊，折叠状态记在本机，刷新后仍是胶囊
  await page.locator("#voice-dock-collapse").click();
  await page.locator("#voice-dock-pill-text").filter({ hasText: "小智思考中 · 雕刻任务 · 37%" }).waitFor();
  assert.equal(await page.evaluate(() => localStorage.getItem("moss_voice_dock_collapsed")), "1");
  await page.reload({ waitUntil: "domcontentloaded" });
  await page.locator("#voice-dock-pill").waitFor({ timeout: 20_000 });
  assert.equal(await page.locator("#voice-dock").count(), 0);
  await page.locator("#voice-dock-pill-open").click();
  await dock.waitFor();
  assert.equal(await page.evaluate(() => localStorage.getItem("moss_voice_dock_collapsed")), "0");

  // 4. 一轮结束回到待命：工具名转成“刚才调用”，空闲时不再读语音会话
  await page.locator("#voice-dock-tool").filter({ hasText: "正在调用：雕刻任务" }).waitFor({ timeout: 10_000 });
  state.voice = { ...state.voice, phase: "idle" };
  state.sessions = [{ ...state.sessions[0], state: "idle", active_tool: null }];
  await page.clock.fastForward(300);
  await page.locator("#voice-dock-phase").filter({ hasText: "待命" }).waitFor({ timeout: 10_000 });
  await page.locator("#voice-dock-tool").filter({ hasText: "刚才调用：雕刻任务" }).waitFor({ timeout: 10_000 });
  // 空闲时“待允许设备”弹窗仍每 4 秒低频读一次状态，小窗自己的读取是每 1.5 秒。先停住时钟并跨过一次 4 秒节拍，
  // 后面 3.5 秒里就不会混进它那一次；runFor 会把到期的节拍逐个跑完，小窗若还在轮询至少多出两次。
  const statusCalls = () => invoked.filter((c) => c === "voice_builtin_status").length;
  const callsBeforeTick = statusCalls();
  await page.clock.pauseAt(await page.evaluate(() => Date.now()) + 6000);
  await waitUntil(() => statusCalls() > callsBeforeTick, "空闲后的 4 秒低频读取");
  await new Promise((resolve) => setTimeout(resolve, 200));
  const idleCalls = statusCalls();
  await page.clock.runFor(3500);
  await new Promise((resolve) => setTimeout(resolve, 200));
  assert.equal(statusCalls(), idleCalls, "空闲时不轮询语音会话");
  await page.clock.resume();

  // 5. AI 预览被“稍后再看”收起后，小窗给出入口；点击只把预览窗叫回来，不发送任何确认
  state.workflows = [{
    workflow_id: "wf-ai-1", status: "preview_ready", origin: "voice", source_type: "text", created_at: now,
    input: { text: "生日快乐", material: "椴木", thickness_mm: 3 },
    artifacts: { width_mm: 60, height_mm: 20, actual_params: { laser_max_power: 420, power_scale: 1000, feed_rate: 1800, passes: 1 } },
  }];
  await page.clock.fastForward(3100);
  await page.locator("#ai-preview-card").waitFor({ timeout: 15_000 });
  await page.locator("#ai-preview-later").click();
  await page.locator("#ai-preview-card").waitFor({ state: "detached" });
  await page.locator("#voice-dock-preview").filter({ hasText: "有待确认的预览" }).waitFor({ timeout: 10_000 });
  await page.locator("#voice-dock-preview").click();
  await page.locator("#ai-preview-card").waitFor({ timeout: 5_000 });
  assert.equal(await page.locator("#voice-dock-preview").count(), 0, "预览回到前台后入口消失");
  assert.ok(!posts.some((p) => p.body?.action === "confirm_send"), "小窗不得发送确认");
  await page.locator("#ai-preview-discard").click();
  await page.locator("#ai-preview-card").waitFor({ state: "detached", timeout: 5_000 });

  // 6. 小智全部下线、没有任务：整个小窗隐藏
  state.voice = { ...state.voice, device_sessions: 0, phase: null };
  state.sessions = [];
  state.jobs = [];
  await page.clock.fastForward(3100);
  await page.locator("#voice-dock").waitFor({ state: "detached", timeout: 10_000 });
  assert.equal(await page.locator("#voice-dock-pill").count(), 0);
  assert.deepEqual(errors, [], "桌面端页面运行期无异常");
  await context.close();

  // ---------- 浏览器 / 局域网模式：没有桌面端语音接口，语音部分隐藏 ----------
  state.voice = { mode: "builtin", device_sessions: 1, phase: "thinking", level: 0 };
  state.jobs = [{ job_id: "job-b", workflow_id: "wf-b", state: "running", phase: "streaming", mode: "network", target: "127.0.0.1:2301", lines_sent: 10, total_lines: 100, elapsed_ms: 5_000 }];
  const before = invoked.length;
  const browserContext = await newContext({ viewport: { width: 1440, height: 1000 } });
  await setup(browserContext, { desktop: false });
  const lan = await browserContext.newPage();
  await lan.clock.install();
  const lanErrors = [];
  lan.on("pageerror", (error) => lanErrors.push(error.message));
  const lanSysBefore = systemInfoHits;
  await lan.goto(local, { waitUntil: "domcontentloaded" });
  await lan.locator("#job-progress-dock").waitFor({ timeout: 20_000 });
  for (let i = 0; i < 40 && systemInfoHits === lanSysBefore; i += 1) {
    await lan.waitForTimeout(25);
  }
  assert.ok(systemInfoHits > lanSysBefore, "浏览器模式应完成首轮 /api/system/info 请求后再做负向断言");
  await lan.clock.fastForward(1500);
  await lan.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  assert.equal(await lan.locator("#voice-dock").count(), 0, "浏览器模式不显示语音小窗");
  assert.equal(await lan.locator("#voice-dock-pill").count(), 0);
  assert.equal(invoked.length, before, "浏览器模式不调用桌面端命令");
  assert.deepEqual(lanErrors, [], "浏览器模式页面运行期无异常");
  await browserContext.close();

  // ---------- G-01：390px 触屏手机配网第 2 步，小智浮条展开时滚到底仍须露出并点得到主按钮 ----------
  for (const [width, height] of [[1440, 900], [1024, 768], [850, 700], [640, 800], [390, 844]]) {
    const phone = width === 390;
    const ANDROID_UA =
      "Mozilla/5.0 (Linux; Android 15; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";
    state.voice = { mode: "builtin", device_sessions: 1, phase: "idle", level: 0 };
    state.sessions = [{ session_id: "s1", device_id: "aa:bb:cc:11:22:33", state: "idle", active_tool: null }];
    state.jobs = [];
    const mobileCtx = await newContext({
      viewport: { width, height },
      ...(phone ? { userAgent: ANDROID_UA } : {}),
      isMobile: phone,
      hasTouch: true,
    });
    await mobileCtx.exposeFunction("__fakeUsbInvoke", async (command, args) => {
      if (command === "get_backend_origin") return "http://127.0.0.1:9666";
      if (command === "get_desktop_session") return "a".repeat(64);
      if (command === "voice_status") {
        return {
          mode: "builtin",
          settings: {},
          server: { running: true },
          device: {},
          strict: { enabled: false },
          mcp: { endpoints: [], tools: [] },
        };
      }
      if (command === "voice_builtin_status") {
        return { running: true, mode: "chat", sessions: state.sessions, devices: [] };
      }
      if (command === "voice_usb_provision") {
        const act = args?.input?.action;
        if (act === "ports") {
          return {
            ports: [
              { port_name: "/dev/cu.usbmodem14201", description: "ESP32-S3 USB JTAG", vid: 0x303a, pid: 0x1001, serial_number: "XZ01", is_usb: true, is_laser_port: false, is_likely_esp: true },
            ],
            laser_busy: false,
          };
        }
        if (act === "inspect") {
          return {
            device: { chip: "esp32s3", flash_size: "16MB", mac_address: "aa:bb:cc:11:22:33" },
            partition: { label: "nvs", offset: "0x9000", size: "0x6000", has_xiaozhi_markers: true },
            recognized_xiaozhi: true,
            known_device: { device_id: "aa:bb:cc:11:22:33", name: "工坊小智", status: "allowed" },
            nvs: {
              namespaces: ["wifi", "board", "websocket"],
              ota_url: "http://192.0.2.9:8003/xiaozhi/ota/",
              wifi_slots: [{ slot: 0, ssid: "Workshop-2.4G", has_password: true }],
              max_tx_power: 78,
              remember_bssid: false,
              sleep_mode: true,
            },
          };
        }
        if (act === "wifi_scan") return { networks: [{ ssid: "Workshop-2.4G", current: true, secure: true, bands: ["2.4g"], signal: 92, wpa3_only: false }], permission: "granted" };
        if (act === "wifi_current") return { ssid: "Workshop-2.4G", permission: "granted" };
        return {};
      }
      return null;
    });
    await mobileCtx.addInitScript(() => {
      window.__TAURI__ = {
        core: { invoke: (command, args) => window.__fakeUsbInvoke(command, args) },
        event: { listen: async () => () => {} },
      };
      localStorage.setItem("moss_voice_dock_collapsed", "0");
    });
    await mobileCtx.route("**/*", async (route) => {
      const target = new URL(route.request().url());
      if (target.origin === new URL(local).origin) {
        if (!target.pathname.startsWith("/api/") && !target.pathname.startsWith("/v1/")) return route.continue();
      } else if (!(target.hostname === "127.0.0.1" && target.port === "9666")) {
        return route.abort("blockedbyclient");
      }
      const ok = (result) => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result }) });
      if (target.pathname === "/api/system/info") {
        return ok({ mcp: { connected: false }, voice: state.voice });
      }
      return ok({ mcp: {}, approvals: [], jobs: [] });
    });
    const mobilePage = await mobileCtx.newPage();
    const mobileErrors = [];
    mobilePage.on("pageerror", (error) => mobileErrors.push(error.message));
    await mobilePage.goto(`${local}/device/voice/usb`, { waitUntil: "domcontentloaded" });
    await mobilePage.locator("#voice-dock").waitFor({ state: "visible", timeout: 15_000 });
    await mobilePage.locator("#xiaozhi-usb-inspect").click();
    await mobilePage.locator("#xiaozhi-usb-next-write").waitFor({ state: "visible", timeout: 10_000 });
    // 滚到页面最底端后，主按钮中心必须落在小智浮条上方且可真实点击进入第 3 步（不加 force）
    await mobilePage.evaluate(() => {
      const main = document.querySelector(".m-main");
      if (main) main.scrollTop = main.scrollHeight;
    });
    await mobilePage.waitForTimeout(120);
    const [btnBox, dockBox] = await Promise.all([
      mobilePage.locator("#xiaozhi-usb-next-write").boundingBox(),
      mobilePage.locator("#voice-dock").boundingBox(),
    ]);
    assert.ok(btnBox && dockBox, "按钮与小智浮条均须可见");
    assert.ok(
      btnBox.y + btnBox.height <= dockBox.y + 1,
      `${width}×${height} 滚到底时“下一步”底部 (${Math.round(btnBox.y + btnBox.height)}) 必须位于小智浮条顶部 (${Math.round(dockBox.y)}) 之上`,
    );
    await mobilePage.locator("#xiaozhi-usb-next-write").click({ timeout: 5_000 });
    await mobilePage.locator("#xiaozhi-wifi-pass").waitFor({ state: "visible", timeout: 10_000 });
    assert.deepEqual(mobileErrors, [], `${width}×${height} 配网第 2 步避让验证期无异常`);
    await mobileCtx.close();
  }

  console.log(`VOICE_DOCK_BROWSER_TEST=PASS posts=${posts.length} invokes=${invoked.length}`);
} finally {
  await close();
}
