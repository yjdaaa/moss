// 左侧导航「摄像头」标签页端到端浏览器实测（含 Phase 1 本机 USB 实时预览 + 小智抓拍回归）
// 验证：
// 1. 桌面端进入 /camera 默认显示「本机摄像头」，绝不自动调用 getUserMedia 或触发小智拍照/轮询。
// 2. USB 实时预览：启动模拟视频流、展示分辨率/状态、切设备先停旧轨再开新轨、镜像/旋转保存真 PNG、
//    垫入画板带临时标记且不落 localStorage、迟到授权取消自动停轨、拔出(onended)不悄悄换镜头、
//    桌面收进托盘(moss:window-hidden)立即停流并给出提示。
// 3. 切到「小智抓拍」回归：抓拍、保存真 PNG、镜像旋转、说话暂缓自动刷新、报错重试、语音问答、
//    清空画面、关闭报错不反弹、离线实时同步、能力同步自愈、垫入画板。
// 4. 官方小智链路下 /camera 仍可见且本机 USB 可正常预览，切到小智抓拍展示官方提示且 0 次轮询/直启。
// Run: PLAYWRIGHT_CHANNEL=chrome node tests/camera.browser.mjs (from frontend/)
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { createServer } from "vite";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
const root = path.dirname(fileURLToPath(new URL("../package.json", import.meta.url)));

const ONE_PIXEL_PNG =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

const PNG_HEAD = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

const vite = await createServer({
  root,
  server: { host: "127.0.0.1", port: 0, strictPort: false },
  logLevel: "error",
});
let browser;
try {
  await vite.listen();
  const local = vite.resolvedUrls?.local?.[0];
  if (!local) throw new Error("Vite loopback server URL unavailable");
  browser = await chromium.launch({
    headless: true,
    channel: process.env.PLAYWRIGHT_CHANNEL || (process.platform === "win32" ? "msedge" : undefined),
  });

  const context = await browser.newContext({
    serviceWorkers: "block",
    viewport: { width: 1380, height: 900 },
  });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (err) => errors.push(err.message));

  await page.addInitScript(({ loopbackOrigin }) => {
    const tauriListeners = new Map();
    window.__EMIT_TAURI_EVENT__ = (eventName, payload = null) => {
      const list = tauriListeners.get(eventName) || [];
      for (const cb of [...list]) cb({ event: eventName, payload });
    };

    // 四角纯色非正方形标定图：左上红(R) / 右上绿(G) / 左下蓝(B) / 右下黄(Y)，
    // 用于解码导出 PNG 的四角像素，实证镜像/180°变换与 JPEG→PNG 重编码完全准确
    const makeFourCornerCanvas = (width, height) => {
      const canvas = document.createElement("canvas");
      canvas.width = width;
      canvas.height = height;
      const ctx = canvas.getContext("2d");
      const hw = Math.floor(width / 2);
      const hh = Math.floor(height / 2);
      ctx.fillStyle = "#ff0000";
      ctx.fillRect(0, 0, hw, hh);
      ctx.fillStyle = "#00ff00";
      ctx.fillRect(hw, 0, width - hw, hh);
      ctx.fillStyle = "#0000ff";
      ctx.fillRect(0, hh, hw, height - hh);
      ctx.fillStyle = "#ffff00";
      ctx.fillRect(hw, hh, width - hw, height - hh);
      return canvas;
    };

    const classifyRgb = (r, g, b) => {
      if (r > 180 && g < 80 && b < 80) return "R";
      if (r < 80 && g > 180 && b < 80) return "G";
      if (r < 80 && g < 80 && b > 180) return "B";
      if (r > 180 && g > 180 && b < 80) return "Y";
      return `rgb(${r},${g},${b})`;
    };

    window.__DECODE_EXPORT_CORNERS__ = async (exportIndex) => {
      const item = window.__CAM_STATE__.exports[exportIndex];
      if (!item || !Array.isArray(item.bytes)) throw new Error(`missing export #${exportIndex}`);
      const blob = new Blob([new Uint8Array(item.bytes)], { type: "image/png" });
      const bitmap = await createImageBitmap(blob);
      const canvas = document.createElement("canvas");
      canvas.width = bitmap.width;
      canvas.height = bitmap.height;
      const ctx = canvas.getContext("2d");
      ctx.drawImage(bitmap, 0, 0);
      bitmap.close?.();
      const sample = (x, y) => {
        const d = ctx.getImageData(x, y, 1, 1).data;
        return classifyRgb(d[0], d[1], d[2]);
      };
      const w = canvas.width;
      const h = canvas.height;
      return {
        width: w,
        height: h,
        tl: sample(Math.floor(w * 0.25), Math.floor(h * 0.25)),
        tr: sample(Math.floor(w * 0.75), Math.floor(h * 0.25)),
        bl: sample(Math.floor(w * 0.25), Math.floor(h * 0.75)),
        br: sample(Math.floor(w * 0.75), Math.floor(h * 0.75)),
      };
    };

    // 模拟双路 USB 摄像头（真 Canvas captureStream，可验证真实视频尺寸、轨道停止顺序、拔出与 PNG 像素导出）
    const usbEvents = [];
    const activeTracks = [];
    let pendingResolver = null;
    let pendingRejecter = null;
    window.__USB_MOCK__ = {
      gumCalls: 0,
      delayNextGum: false,
      delayNextGumError: null,
      events: usbEvents,
      activeTracks,
      devices: [
        { kind: "videoinput", deviceId: "cam-usb-1", label: "USB 激光台面镜头" },
        { kind: "videoinput", deviceId: "cam-usb-2", label: "备用 USB 镜头" },
      ],
      resolveDelayedGum: () => {
        const fn = pendingResolver;
        pendingResolver = null;
        pendingRejecter = null;
        if (fn) fn();
      },
      rejectDelayedGum: (err) => {
        const fn = pendingRejecter;
        pendingResolver = null;
        pendingRejecter = null;
        if (fn) fn(err);
      },
      triggerUnplug: (removeDeviceId = "") => {
        if (removeDeviceId) {
          window.__USB_MOCK__.devices = window.__USB_MOCK__.devices.filter((d) => d.deviceId !== removeDeviceId);
        }
        const track = activeTracks[activeTracks.length - 1];
        if (track && typeof track.onended === "function") {
          track.onended();
        }
      },
    };

    const makeMockStream = (deviceId) => {
      const canvas = makeFourCornerCanvas(320, 240);
      const stream = canvas.captureStream(30);
      const track = stream.getVideoTracks()[0];
      const origStop = track.stop.bind(track);
      track.stop = () => {
        track.__stopped = true;
        usbEvents.push(`stop:${deviceId}`);
        origStop();
      };
      track.getSettings = () => ({ deviceId, width: 320, height: 240, frameRate: 30 });
      Object.defineProperty(track, "label", { value: deviceId === "cam-usb-2" ? "备用 USB 镜头" : "USB 激光台面镜头", configurable: true });
      activeTracks.push(track);
      return stream;
    };

    const mockMediaDevices = {
      getUserMedia: async (constraints) => {
        window.__USB_MOCK__.gumCalls += 1;
        const requestedId = constraints?.video?.deviceId?.exact || "cam-usb-1";
        usbEvents.push(`gum:${requestedId}`);
        if (window.__USB_MOCK__.delayNextGum) {
          window.__USB_MOCK__.delayNextGum = false;
          await new Promise((resolve, reject) => {
            pendingResolver = resolve;
            pendingRejecter = reject;
          });
        }
        return makeMockStream(requestedId);
      },
      enumerateDevices: async () => window.__USB_MOCK__.devices.map((d) => ({ ...d })),
      addEventListener: () => {},
      removeEventListener: () => {},
    };
    Object.defineProperty(navigator, "mediaDevices", {
      value: mockMediaDevices,
      configurable: true,
    });

    window.__CAM_STATE__ = {
      captureCount: 0,
      clearCount: 0,
      framePollCount: 0,
      builtinStatusCount: 0,
      builtinStartCount: 0,
      exports: [],
      online: true,
      toolsReady: true,
      hasCameraTool: true,
      linkMode: sessionStorage.getItem("__cam_test_link_mode") || "builtin",
      sessionState: "idle",
      frame: null,
      lastError: null,
      errorSeq: null,
      seq: 0,
    };
    window.__TAURI__ = {
      core: {
        invoke: async (cmd, args) => {
          if (cmd === "get_backend_origin") return loopbackOrigin;
          if (cmd === "get_desktop_session") return "b".repeat(64);
          if (cmd === "check_app_update") {
            return { current_version: "0.4.0", latest_version: "0.4.0", has_update: false };
          }
          if (cmd === "voice_status") {
            return {
              mode: window.__CAM_STATE__.linkMode,
              strict: { enabled: true, from_env: false },
              mcp: { endpoints: [], tools: [], max_extra_endpoints: 4 },
            };
          }
          if (cmd === "save_export_file") {
            const bytes = Array.isArray(args?.bytes) ? args.bytes : [];
            window.__CAM_STATE__.exports.push({
              filename: args?.filename || "",
              byteLen: bytes.length,
              head: bytes.slice(0, 8),
              bytes,
            });
            return `/tmp/${args?.filename || "photo.png"}`;
          }
          if (cmd === "voice_builtin_start") {
            window.__CAM_STATE__.builtinStartCount += 1;
            return { running: true };
          }
          if (cmd === "voice_builtin_status") {
            window.__CAM_STATE__.builtinStatusCount += 1;
            return {
              running: window.__CAM_STATE__.linkMode === "builtin",
              mode: "chat",
              link_mode: window.__CAM_STATE__.linkMode,
              ws_port: 8000,
              http_port: 8003,
              models: {},
              local: { settings: {}, models: [], ready: {} },
              sessions: [
                {
                  session_id: "sess-1",
                  device_id: "aa:bb:cc:11:22:33",
                  ip: "192.168.31.88",
                  state: window.__CAM_STATE__.sessionState,
                  level: 0,
                  device_mcp_enabled: true,
                  device_tools_ready: window.__CAM_STATE__.toolsReady,
                  device_tools: window.__CAM_STATE__.toolsReady
                    ? ["self.get_device_status", "self.camera.take_photo"]
                    : [],
                },
              ],
              events: [],
              timings: [],
              devices: [
                {
                  device_id: "aa:bb:cc:11:22:33",
                  name: "实战派小智S3",
                  model: "lichuang-dev",
                  firmware_version: "2.5.0",
                  ip: "192.168.31.88",
                  status: "allowed",
                  last_seen_at: 1790000000,
                },
              ],
              memory_enabled: false,
            };
          }
          if (cmd === "voice_device_request") {
            const req = args?.request;
            if (req === "capture_photo") {
              window.__CAM_STATE__.captureCount += 1;
              window.__CAM_STATE__.seq += 1;
              window.__CAM_STATE__.lastError = null;
              window.__CAM_STATE__.errorSeq = null;
              const realJpegUrl = makeFourCornerCanvas(320, 240).toDataURL("image/jpeg", 0.96);
              window.__CAM_STATE__.frame = {
                seq: window.__CAM_STATE__.seq,
                captured_at: 1790000123,
                source: "preview",
                question: "",
                summary: "",
                mime: "image/jpeg",
                width: 320,
                height: 240,
                size_bytes: realJpegUrl.length,
                data_url: realJpegUrl,
              };
              return { requested: "capture_photo", ticket_seq: window.__CAM_STATE__.seq };
            }
            if (req === "camera_frame") {
              window.__CAM_STATE__.framePollCount += 1;
              const afterSeq = args?.value?.after_seq ?? null;
              const current = window.__CAM_STATE__.frame;
              const unchanged = Boolean(current && afterSeq === current.seq);
              return {
                running: window.__CAM_STATE__.linkMode === "builtin",
                online: window.__CAM_STATE__.online,
                session_state: window.__CAM_STATE__.online ? window.__CAM_STATE__.sessionState : null,
                has_camera_tool: window.__CAM_STATE__.toolsReady ? window.__CAM_STATE__.hasCameraTool : null,
                unchanged,
                pending: false,
                last_error: window.__CAM_STATE__.lastError,
                error_seq: window.__CAM_STATE__.errorSeq,
                frame_seq: current ? current.seq : null,
                frame: unchanged ? null : current,
              };
            }
            if (req === "clear_camera_frame") {
              window.__CAM_STATE__.clearCount += 1;
              window.__CAM_STATE__.frame = null;
              window.__CAM_STATE__.lastError = null;
              window.__CAM_STATE__.errorSeq = null;
              return { requested: "clear_camera_frame" };
            }
          }
          return {};
        },
      },
      event: {
        listen: async (eventName, cb) => {
          if (sessionStorage.getItem("__cam_test_fail_listen") === "1" && eventName === "moss:window-hidden") {
            throw new Error("simulated tauri listen failure");
          }
          const list = tauriListeners.get(eventName) || [];
          list.push(cb);
          tauriListeners.set(eventName, list);
          return () => {
            const cur = tauriListeners.get(eventName) || [];
            tauriListeners.set(eventName, cur.filter((fn) => fn !== cb));
          };
        },
      },
    };
  }, { loopbackOrigin: local.replace(/\/$/, "") });

  await context.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    if (url.pathname.startsWith("/api/") || url.pathname.startsWith("/v1/")) {
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          success: true,
          result: { mcp: {}, voice: { mode: "builtin" }, approvals: [], items: [] },
        }),
      });
    }
    if (url.origin === new URL(local).origin) {
      return route.continue();
    }
    return route.abort("blockedbyclient");
  });

  await page.goto(local, { waitUntil: "domcontentloaded" });
  const navBtn = page.getByRole("navigation").getByRole("button", { name: /摄像头/ });
  await navBtn.waitFor({ state: "visible", timeout: 8000 });
  await navBtn.click();
  assert.equal(new URL(page.url()).pathname, "/camera", "点击左侧栏摄像头标签应切换到 /camera");

  await page.locator("#camera-page").waitFor({ state: "visible", timeout: 5000 });
  const topTitle = await page.locator("header.ob-top h1.ob-title").textContent();
  assert.match(topTitle || "", /摄像头/, "顶栏标题应切换为摄像头而不是工作台");
  await page.waitForTimeout(400);

  // =========================================================================
  // Phase 1：本机 USB 摄像头实时预览端到端验证
  // =========================================================================
  assert.equal(
    await page.locator("#camera-source-usb").getAttribute("aria-selected"),
    "true",
    "默认应选中「本机摄像头」视频源",
  );
  assert.equal(await page.locator("#camera-source-usb").getAttribute("aria-controls"), "camera-source-panel-usb");
  assert.equal(await page.locator("#camera-source-usb").getAttribute("tabindex"), "0");
  assert.equal(await page.locator("#camera-source-xiaozhi").getAttribute("tabindex"), "-1");
  assert.equal(await page.locator("#camera-source-panel-usb").getAttribute("role"), "tabpanel");
  assert.equal(await page.locator("#camera-source-panel-usb").getAttribute("aria-labelledby"), "camera-source-usb");
  // WAI-ARIA Tabs 键盘导航：左右方向键移动焦点但不自动切换（需回车/空格或点击确认）
  await page.locator("#camera-source-usb").focus();
  await page.keyboard.press("ArrowRight");
  assert.equal(await page.evaluate(() => document.activeElement?.id), "camera-source-xiaozhi");
  assert.equal(await page.locator("#camera-source-usb").getAttribute("aria-selected"), "true");
  await page.keyboard.press("ArrowLeft");
  assert.equal(await page.evaluate(() => document.activeElement?.id), "camera-source-usb");

  const initialStats = await page.evaluate(() => ({
    gumCalls: window.__USB_MOCK__.gumCalls,
    captureCount: window.__CAM_STATE__.captureCount,
    framePollCount: window.__CAM_STATE__.framePollCount,
  }));
  assert.equal(initialStats.gumCalls, 0, "打开页面严禁自动调用 getUserMedia");
  assert.equal(initialStats.captureCount, 0, "打开页面严禁自动触发小智拍照");
  assert.equal(initialStats.framePollCount, 0, "在本机摄像头源下不得轮询小智 camera_frame");
  assert.equal(await page.locator("#camera-download-btn").isDisabled(), true, "未预览时保存禁用");
  assert.equal(await page.locator("#camera-to-draw-btn").isDisabled(), true, "未预览时垫入画板禁用");

  // 1a. 点击「开始预览」→ 播放视频流并显示分辨率与设备列表
  await page.locator("#camera-usb-toggle-btn").click();
  await page.locator("#camera-usb-video").waitFor({ state: "visible", timeout: 5000 });
  await page.locator("#camera-resolution").waitFor({ state: "visible", timeout: 5000 });
  assert.equal((await page.locator("#camera-resolution").innerText()).trim(), "320 × 240");
  assert.equal((await page.locator("#camera-source-pill").innerText()).trim(), "本机摄像头");
  assert.match((await page.locator("#camera-live-pill").innerText()).trim(), /实时预览中/);
  const usbOptions = await page.locator("#camera-usb-device-select option").allTextContents();
  assert.deepEqual(usbOptions, ["USB 激光台面镜头", "备用 USB 镜头"]);

  // 1b. 切换 USB 摄像头：必须先 stop 旧轨道再调用新设备 getUserMedia
  await page.locator("#camera-usb-device-select").selectOption("cam-usb-2");
  await page.waitForFunction(
    () => window.__USB_MOCK__.events.includes("gum:cam-usb-2") && window.__USB_MOCK__.events.includes("stop:cam-usb-1"),
    null,
    { timeout: 5000 },
  );
  const switchEvents = await page.evaluate(() => [...window.__USB_MOCK__.events]);
  assert.ok(
    switchEvents.indexOf("stop:cam-usb-1") < switchEvents.indexOf("gum:cam-usb-2"),
    `切设备必须先停旧流再开新流（实测 ${JSON.stringify(switchEvents)}）`,
  );

  // 1c. 完整校验四种方向组合（原图 / 水平镜像 / 旋转 180° / 镜像+180°）的真实导出 PNG 尺寸与四角像素
  const exportUsbAndCheck = async (expectedIndex, expectedCorners, label) => {
    await page.locator("#camera-download-btn").click();
    await page.waitForFunction((n) => window.__CAM_STATE__.exports.length === n, expectedIndex + 1, { timeout: 5000 });
    const exp = await page.evaluate((idx) => {
      const item = window.__CAM_STATE__.exports[idx];
      return { filename: item.filename, byteLen: item.byteLen, head: item.head };
    }, expectedIndex);
    assert.match(exp.filename, /^moss-camera-备用-USB-镜头-\d{8}-\d{6}\.png$/, `${label} 文件名须为 .png`);
    assert.deepEqual(exp.head, PNG_HEAD, `${label} 必须为合法 PNG 字节签名`);
    const corners = await page.evaluate((idx) => window.__DECODE_EXPORT_CORNERS__(idx), expectedIndex);
    assert.deepEqual(corners, { width: 320, height: 240, ...expectedCorners }, `${label} 四角像素方向必须准确`);
    const closeModal = page.getByRole("button", { name: "关闭" });
    if (await closeModal.isVisible().catch(() => false)) {
      await closeModal.click();
    }
  };
  await exportUsbAndCheck(0, { tl: "R", tr: "G", bl: "B", br: "Y" }, "USB 原图");
  await page.locator("#camera-mirror-btn").click();
  await exportUsbAndCheck(1, { tl: "G", tr: "R", bl: "Y", br: "B" }, "USB 镜像");
  await page.locator("#camera-flip-btn").click();
  const usbTransform = await page.locator("#camera-usb-video").evaluate((el) => el.style.transform);
  assert.equal(usbTransform, "scaleX(-1) rotate(180deg)");
  await exportUsbAndCheck(2, { tl: "B", tr: "Y", bl: "R", br: "G" }, "USB 镜像+180°");
  await page.locator("#camera-mirror-btn").click();
  await exportUsbAndCheck(3, { tl: "Y", tr: "B", bl: "G", br: "R" }, "USB 旋转 180°");
  await page.locator("#camera-flip-btn").click();

  // 1d. 桌面收进托盘（moss:window-hidden）必须立即停流释放轨道并提示重新开始
  await page.evaluate(() => window.__EMIT_TAURI_EVENT__("moss:window-hidden"));
  await page.locator("#camera-usb-notice").waitFor({ state: "visible", timeout: 5000 });
  assert.equal(await page.locator("#camera-usb-video").isHidden(), true, "托盘隐藏后视频元素必须隐藏");
  const allStoppedAfterHide = await page.evaluate(() => window.__USB_MOCK__.activeTracks.every((t) => t.__stopped));
  assert.equal(allStoppedAfterHide, true, "托盘隐藏后必须释放全部摄像头轨道");

  // 1e. 重启预览并模拟 USB 摄像头真实拔出（从设备列表中移除 cam-usb-2 并触发 track.onended）：
  //     停止预览并报断连、绝不静默切回 cam-usb-1、下拉展示禁用的已断开占位，用户仍可显式改选 cam-usb-1
  await page.locator("#camera-usb-toggle-btn").click();
  await page.locator("#camera-usb-video").waitFor({ state: "visible", timeout: 5000 });
  const gumCountBeforeUnplug = await page.evaluate(() => window.__USB_MOCK__.gumCalls);
  await page.evaluate(() => window.__USB_MOCK__.triggerUnplug("cam-usb-2"));
  await page.locator("#camera-error-box").waitFor({ state: "visible", timeout: 5000 });
  assert.match(await page.locator("#camera-error-box").innerText(), /断开连接/);
  assert.equal(
    await page.evaluate(() => window.__USB_MOCK__.gumCalls),
    gumCountBeforeUnplug,
    "USB 拔出后不得静默重开其他摄像头",
  );
  await page.waitForFunction(
    () => Array.from(document.querySelectorAll("#camera-usb-device-select option")).some((opt) => opt.disabled && /已断开/.test(opt.textContent || "")),
    null,
    { timeout: 5000 },
  );
  assert.equal(await page.locator("#camera-usb-device-select").inputValue(), "cam-usb-2", "拔出后不得静默改选为 cam-usb-1");
  await page.locator("#camera-usb-device-select").selectOption("cam-usb-1");
  assert.equal(await page.locator("#camera-usb-device-select").inputValue(), "cam-usb-1", "用户显式改选剩余镜头 cam-usb-1 必须生效");
  await page.locator("#camera-error-dismiss").click();
  await page.locator("#camera-error-box").waitFor({ state: "hidden", timeout: 5000 });

  // 1f. 垫入创作画板（临时参考底图，绝不写入 localStorage 存档，且即时刷新“移除底图”按钮），再返回摄像头页
  await page.locator("#camera-usb-toggle-btn").click();
  await page.locator("#camera-usb-video").waitFor({ state: "visible", timeout: 5000 });
  await page.locator("#camera-to-draw-btn").click();
  await page.waitForFunction(() => location.pathname === "/draw", null, { timeout: 5000 });
  await page.getByText(/已放入摄像头临时参考底图（锁定、半透明、不参与雕刻，也不会自动存盘）/).waitFor({ timeout: 20_000 });
  await page.locator("#draw-clear-reference-chip").waitFor({ state: "visible", timeout: 5000 });
  await page.waitForTimeout(900);
  const storedDrawScene = await page.evaluate(() => localStorage.getItem("moss.draw.scene.v1"));
  assert.equal(storedDrawScene, null, "仅放置 USB 临时参考底图不得写入 localStorage 存档");
  // 移除临时底图应立即隐藏“移除底图”按钮且仍不触发存盘
  await page.locator("#draw-clear-reference-chip").click();
  await page.locator("#draw-clear-reference-chip").waitFor({ state: "hidden", timeout: 5000 });
  // 离开 /camera 页面后所有 USB 轨道必须已释放
  assert.equal(
    await page.evaluate(() => window.__USB_MOCK__.activeTracks.every((t) => t.__stopped)),
    true,
    "离开摄像头页后必须释放全部 USB 摄像头轨道",
  );

  // 1g. 返回摄像头页：验证启动阶段可点「取消打开」且迟到 OverconstrainedError 不会触发第二次降级请求
  await page.getByRole("navigation").getByRole("button", { name: /摄像头/ }).click();
  await page.locator("#camera-page").waitFor({ state: "visible", timeout: 5000 });
  await page.evaluate(() => {
    window.__USB_MOCK__.delayNextGum = true;
  });
  const gumBeforeCancel = await page.evaluate(() => window.__USB_MOCK__.gumCalls);
  await page.locator("#camera-usb-toggle-btn").click();
  await page.locator("#camera-usb-toggle-btn").getByText("取消打开").waitFor({ state: "visible", timeout: 5000 });
  await page.locator("#camera-usb-toggle-btn").click();
  await page.evaluate(() => {
    const err = new Error("frameRate unsupported");
    err.name = "OverconstrainedError";
    err.constraint = "frameRate";
    window.__USB_MOCK__.rejectDelayedGum(err);
  });
  await page.waitForTimeout(150);
  assert.equal(
    await page.evaluate(() => window.__USB_MOCK__.gumCalls),
    gumBeforeCancel + 1,
    "取消启动后迟到的 OverconstrainedError 绝不得发起第二次降级 getUserMedia",
  );

  // 1g-2. video.play() 被 WebView 拒绝时必须进入报错并立即停止轨道，绝不假装 live 黑屏
  await page.evaluate(() => {
    const origPlay = HTMLMediaElement.prototype.play;
    window.__ORIG_PLAY__ = origPlay;
    HTMLMediaElement.prototype.play = function () {
      HTMLMediaElement.prototype.play = origPlay;
      return Promise.reject(new DOMException("autoplay blocked", "NotAllowedError"));
    };
  });
  await page.locator("#camera-usb-toggle-btn").click();
  await page.locator("#camera-error-box").waitFor({ state: "visible", timeout: 5000 });
  assert.equal(await page.locator("#camera-usb-video").isHidden(), true, "play() 失败时不得显示实时预览画面");
  assert.equal(
    await page.evaluate(() => window.__USB_MOCK__.activeTracks.every((t) => t.__stopped)),
    true,
    "play() 失败时必须立即停止已获取的视频轨",
  );
  await page.locator("#camera-error-dismiss").click();
  await page.locator("#camera-error-box").waitFor({ state: "hidden", timeout: 5000 });

  // 1h. 验证迟到成功的 getUserMedia 授权在切源后立即释放
  await page.evaluate(() => {
    window.__USB_MOCK__.delayNextGum = true;
  });
  await page.locator("#camera-usb-toggle-btn").click();
  await page.locator("#camera-source-xiaozhi").click();
  await page.evaluate(() => window.__USB_MOCK__.resolveDelayedGum());
  await page.waitForTimeout(150);
  assert.equal(
    await page.evaluate(() => window.__USB_MOCK__.activeTracks.every((t) => t.__stopped)),
    true,
    "切到小智抓拍后迟到返回的 USB 流必须立即停止释放",
  );

  // =========================================================================
  // 小智抓拍完整回归（全部既有场景保留）
  // =========================================================================
  await page.waitForTimeout(300);
  assert.equal(await page.evaluate(() => window.__CAM_STATE__.captureCount), 0, "切到小智标签时严禁自动触发硬件拍照");
  assert.equal(await page.locator("#camera-placeholder").count(), 1);
  assert.equal(await page.locator("#camera-download-btn").isDisabled(), true, "没有画面时保存按钮禁用");

  // 2. 点击「抓拍」（真实 JPEG 数据）并验证无变换保存会真实转码为合法 PNG 且像素方向正确
  await page.locator("#camera-capture-btn").click();
  await page.locator("#camera-frame-img").waitFor({ state: "visible", timeout: 5000 });
  assert.equal((await page.locator("#camera-resolution").innerText()).trim(), "320 × 240");
  assert.equal((await page.locator("#camera-source-pill").innerText()).trim(), "桌面抓拍");
  assert.equal(await page.locator("#camera-download-btn").isDisabled(), false, "有画面后保存按钮启用");
  const frameBox = await page.locator("#camera-frame-img").boundingBox();
  assert.ok(frameBox && frameBox.width >= 400 && frameBox.height >= 360, `小分辨率画面应等比放大充满视口（实测 ${JSON.stringify(frameBox)}）`);

  const xzExportIdx1 = await page.evaluate(() => window.__CAM_STATE__.exports.length);
  await page.locator("#camera-download-btn").click();
  await page.waitForFunction((n) => window.__CAM_STATE__.exports.length === n, xzExportIdx1 + 1, { timeout: 5000 });
  const rawExported = await page.evaluate((idx) => {
    const item = window.__CAM_STATE__.exports[idx];
    return { filename: item.filename, head: item.head };
  }, xzExportIdx1);
  assert.match(rawExported.filename, /^moss-camera-实战派小智S3-\d{8}-\d{6}\.png$/);
  assert.deepEqual(rawExported.head, PNG_HEAD, "小智无变换 JPEG 保存必须真实重编码为合法 PNG 字节");
  assert.deepEqual(
    await page.evaluate((idx) => window.__DECODE_EXPORT_CORNERS__(idx), xzExportIdx1),
    { width: 320, height: 240, tl: "R", tr: "G", bl: "B", br: "Y" },
    "小智原图 JPEG→PNG 像素方向必须准确",
  );
  const closeRawExportModal = page.getByRole("button", { name: "关闭" });
  if (await closeRawExportModal.isVisible().catch(() => false)) {
    await closeRawExportModal.click();
  }

  // 3. 镜像与旋转 180° 切换，并实测「保存」统一输出 .png 合法字节及真实像素方向
  await page.locator("#camera-mirror-btn").click();
  await page.locator("#camera-flip-btn").click();
  const transformStyle = await page.locator("#camera-frame-img").evaluate((el) => el.style.transform);
  assert.equal(transformStyle, "scaleX(-1) rotate(180deg)");
  const xzExportIdx2 = await page.evaluate(() => window.__CAM_STATE__.exports.length);
  await page.locator("#camera-download-btn").click();
  await page.waitForFunction((n) => window.__CAM_STATE__.exports.length === n, xzExportIdx2 + 1, { timeout: 5000 });
  const exported = await page.evaluate((idx) => {
    const item = window.__CAM_STATE__.exports[idx];
    return { filename: item.filename, head: item.head };
  }, xzExportIdx2);
  assert.match(exported.filename, /^moss-camera-实战派小智S3-\d{8}-\d{6}\.png$/);
  assert.deepEqual(exported.head, PNG_HEAD, "镜像旋转后保存也必须为合法 PNG 字节");
  assert.deepEqual(
    await page.evaluate((idx) => window.__DECODE_EXPORT_CORNERS__(idx), xzExportIdx2),
    { width: 320, height: 240, tl: "B", tr: "Y", bl: "R", br: "G" },
    "小智镜像+180° 导出 PNG 像素方向必须准确",
  );
  const closeExportModal = page.getByRole("button", { name: "关闭" });
  if (await closeExportModal.isVisible().catch(() => false)) {
    await closeExportModal.click();
  }

  // 4. 自动刷新在小智 speaking 时自动让路暂缓
  await page.evaluate(() => {
    window.__CAM_STATE__.sessionState = "speaking";
  });
  await page.locator("#camera-auto-toggle").click();
  await page.locator("#camera-auto-paused-reason").waitFor({ state: "visible", timeout: 5000 });
  assert.match(await page.locator("#camera-auto-paused-reason").innerText(), /自动刷新已暂缓/);

  // 4b. 抓拍报错时自动停止自动刷新；重开不被旧 error_seq 反弹关掉
  await page.evaluate(() => {
    window.__CAM_STATE__.sessionState = "idle";
    window.__CAM_STATE__.seq += 1;
    window.__CAM_STATE__.errorSeq = window.__CAM_STATE__.seq;
    window.__CAM_STATE__.lastError = "设备摄像头抓拍失败，请检查排线";
  });
  await page.waitForFunction(
    () => document.querySelector("#camera-auto-toggle")?.getAttribute("aria-pressed") === "false",
    null,
    { timeout: 5000 },
  );
  const countBeforeRetry = await page.evaluate(() => window.__CAM_STATE__.captureCount);
  await page.locator("#camera-auto-toggle").click();
  await page.waitForFunction((prev) => window.__CAM_STATE__.captureCount > prev, countBeforeRetry, { timeout: 5000 });
  assert.equal(await page.locator("#camera-auto-toggle").getAttribute("aria-pressed"), "true");
  const countAtAuto = await page.evaluate(() => window.__CAM_STATE__.captureCount);
  const autoStarted = Date.now();
  await page.waitForFunction((prev) => window.__CAM_STATE__.captureCount >= prev + 3, countAtAuto, { timeout: 5000 });
  assert.ok(Date.now() - autoStarted < 3000, "连拍三张应在 3 秒内");
  await page.locator("#camera-live-pill").getByText(/帧\/秒|秒一张/).waitFor({ timeout: 3000 });
  await page.locator("#camera-auto-toggle").click();

  // 5. 语音拍照问答展示与清空
  await page.evaluate((pngDataUrl) => {
    window.__CAM_STATE__.sessionState = "idle";
    window.__CAM_STATE__.seq += 1;
    window.__CAM_STATE__.frame = {
      seq: window.__CAM_STATE__.seq,
      captured_at: 1790000200,
      source: "voice",
      question: "拍一下看看桌面上是什么",
      summary: "桌面上有一块椴木板和激光头。",
      mime: "image/jpeg",
      width: 640,
      height: 480,
      size_bytes: 28400,
      data_url: pngDataUrl,
    };
  }, ONE_PIXEL_PNG);
  await page.locator("#camera-voice-qa").waitFor({ state: "visible", timeout: 5000 });
  const qaText = await page.locator("#camera-voice-qa").innerText();
  assert.match(qaText, /拍一下看看桌面上是什么/);
  assert.match(qaText, /椴木板和激光头/);

  await page.locator("#camera-clear-btn").click();
  await page.locator("#camera-placeholder").waitFor({ state: "visible", timeout: 5000 });
  assert.equal(await page.evaluate(() => window.__CAM_STATE__.clearCount), 1);

  // 5b. 无画面仅报错时清空禁用；关闭报错条跨轮询不反弹，新 error_seq 仍正常展示
  await page.evaluate(() => {
    window.__CAM_STATE__.seq += 1;
    window.__CAM_STATE__.errorSeq = window.__CAM_STATE__.seq;
    window.__CAM_STATE__.lastError = "等待设备回传画面超时";
  });
  await page.locator("#camera-error-box").waitFor({ state: "visible", timeout: 5000 });
  assert.equal(await page.locator("#camera-clear-btn").isDisabled(), true);
  await page.locator("#camera-error-dismiss").click();
  await page.locator("#camera-error-box").waitFor({ state: "hidden", timeout: 5000 });
  assert.equal(await page.evaluate(() => window.__CAM_STATE__.clearCount), 1);
  const pollsAtDismiss = await page.evaluate(() => window.__CAM_STATE__.framePollCount);
  await page.waitForFunction((prev) => window.__CAM_STATE__.framePollCount > prev + 1, pollsAtDismiss, { timeout: 6000 });
  assert.equal(await page.locator("#camera-error-box").count(), 0);
  await page.evaluate(() => {
    window.__CAM_STATE__.seq += 1;
    window.__CAM_STATE__.errorSeq = window.__CAM_STATE__.seq;
    window.__CAM_STATE__.lastError = "摄像头排线接触不良";
  });
  await page.locator("#camera-error-box").waitFor({ state: "visible", timeout: 5000 });
  assert.match(await page.locator("#camera-error-box").innerText(), /排线接触不良/);
  await page.locator("#camera-error-dismiss").click();
  await page.locator("#camera-error-box").waitFor({ state: "hidden", timeout: 5000 });

  // 5c. frameMeta 率先报离线立即禁用抓拍；恢复在线重新可用
  await page.evaluate(() => {
    window.__CAM_STATE__.online = false;
  });
  await page.waitForFunction(() => document.querySelector("#camera-capture-btn")?.disabled === true, null, { timeout: 5000 });
  await page.evaluate(() => {
    window.__CAM_STATE__.online = true;
  });
  await page.waitForFunction(() => document.querySelector("#camera-capture-btn")?.disabled === false, null, { timeout: 5000 });

  // 5d. 能力清单同步卡住时保留手动抓拍自愈入口
  await page.evaluate(() => {
    window.__CAM_STATE__.toolsReady = false;
  });
  const pollsBeforeSyncCheck = await page.evaluate(() => window.__CAM_STATE__.framePollCount);
  await page.waitForFunction((prev) => window.__CAM_STATE__.framePollCount > prev, pollsBeforeSyncCheck, { timeout: 5000 });
  assert.equal(await page.locator("#camera-capture-btn").isDisabled(), false);
  await page.evaluate(() => {
    window.__CAM_STATE__.toolsReady = true;
  });

  // 6. 小智照片垫入创作画板（非临时兼容语义不变）
  assert.equal(await page.locator("#camera-to-draw-btn").isDisabled(), true);
  await page.locator("#camera-capture-btn").click();
  await page.locator("#camera-frame-img").waitFor({ state: "visible", timeout: 5000 });
  await page.locator("#camera-to-draw-btn").click();
  await page.waitForFunction(() => location.pathname === "/draw", null, { timeout: 5000 });
  await page.getByText(/已放入摄像头参考底图（锁定、半透明、不参与雕刻）/).waitFor({ timeout: 20_000 });

  // 7. 官方小智链路下：/camera 仍可进入且本机 USB 可正常启动预览；切到小智抓拍展示官方提示且 0 次轮询/直启
  await page.evaluate(() => {
    sessionStorage.setItem("__cam_test_link_mode", "official");
    localStorage.setItem("moss_camera_source_v1", "usb");
  });
  await page.goto(`${local}camera`, { waitUntil: "domcontentloaded" });
  await page.locator("#camera-page").waitFor({ state: "visible", timeout: 5000 });
  assert.equal(await page.locator("#camera-official-banner").count(), 0, "官方链路下切在本机 USB 源时不应弹小智官方横幅");
  await page.locator("#camera-usb-toggle-btn").click();
  await page.locator("#camera-usb-video").waitFor({ state: "visible", timeout: 5000 });
  await page.locator("#camera-source-xiaozhi").click();
  await page.locator("#camera-official-banner").waitFor({ state: "visible", timeout: 5000 });
  await page.waitForTimeout(500);
  assert.equal(await page.locator("#camera-start-builtin-btn").count(), 0, "官方链路下不得提供绕过模式直启内置语音服务按钮");
  assert.equal(await page.locator("#camera-capture-btn").isDisabled(), true, "官方链路下抓拍按钮禁用");
  const officialStats = await page.evaluate(() => ({
    framePollCount: window.__CAM_STATE__.framePollCount,
    builtinStartCount: window.__CAM_STATE__.builtinStartCount,
  }));
  assert.equal(officialStats.framePollCount, 0, "官方链路下不得轮询 camera_frame");
  assert.equal(officialStats.builtinStartCount, 0, "官方链路下不得触发 voice_builtin_start");

  // 8. 桌面 Tauri 托盘隐藏事件监听注册失败时，必须 fail-closed 阻断 USB 采集并给出清晰隐私报错
  await page.evaluate(() => {
    sessionStorage.setItem("__cam_test_link_mode", "builtin");
    sessionStorage.setItem("__cam_test_fail_listen", "1");
    localStorage.setItem("moss_camera_source_v1", "usb");
  });
  await page.goto(`${local}camera`, { waitUntil: "domcontentloaded" });
  await page.locator("#camera-page").waitFor({ state: "visible", timeout: 5000 });
  await page.locator("#camera-usb-toggle-btn").click();
  await page.locator("#camera-error-box").waitFor({ state: "visible", timeout: 5000 });
  assert.match(await page.locator("#camera-error-box").innerText(), /托盘停流监听初始化失败/);
  assert.equal(await page.evaluate(() => window.__USB_MOCK__.gumCalls), 0, "托盘监听失败时严禁调用 getUserMedia");

  assert.deepEqual(errors, [], "摄像头页不应产生前端异常");
  console.log("CAMERA_BROWSER_TEST=PASS");
  await context.close();
} finally {
  if (browser) await browser.close();
  await vite.close();
}
