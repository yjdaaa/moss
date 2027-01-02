// 设备 › 摄像头端到端浏览器实测（含 Phase 1 本机 USB 实时预览 + 小智抓拍回归）
// 验证：
// 1. 桌面端进入 /device/camera 默认显示「本机摄像头」，绝不自动调用 getUserMedia 或触发小智拍照/轮询。
// 2. USB 实时预览：启动模拟视频流、展示分辨率/状态、切设备先停旧轨再开新轨、镜像/旋转保存真 PNG、
//    垫入画板带临时标记且不落 localStorage、迟到授权取消自动停轨、拔出(onended)不悄悄换镜头、
//    桌面收进托盘(moss:window-hidden)立即停流并给出提示。
// 3. 切到「小智抓拍」回归：抓拍、保存真 PNG、镜像旋转、说话暂缓自动刷新、报错重试、语音问答、
//    清空画面、关闭报错不反弹、离线实时同步、能力同步自愈、垫入画板。
// 4. 官方小智链路下 /device/camera 仍可见且本机 USB 可正常预览，切到小智抓拍展示官方提示且 0 次轮询/直启。
// Run: PLAYWRIGHT_CHANNEL=chrome node tests/camera.browser.mjs (from frontend/)
import assert from "node:assert/strict";
import { openTestEnv } from "./_harness.mjs";

const ONE_PIXEL_PNG =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

const PNG_HEAD = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

const { local, newContext, close } = await openTestEnv();
try {
  const context = await newContext({
    viewport: { width: 1380, height: 900 },
  });
  await context.clock.install();
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (err) => errors.push(err.message));
  const flushUi = () =>
    page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve, 0))));
  const waitUntil = async (predicate, timeoutMs = 5000) => {
    const deadline = performance.now() + timeoutMs;
    while (!predicate()) {
      if (performance.now() > deadline) throw new Error(`waitUntil timed out after ${timeoutMs}ms`);
      await new Promise((resolve) => setTimeout(resolve, 15));
    }
  };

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
      enumerateCalls: 0,
      lastConstraints: null,
      appliedConstraints: [],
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

    const makeMockStream = (deviceId, initialVideoConstraints = {}) => {
      const canvas = makeFourCornerCanvas(320, 240);
      const stream = canvas.captureStream(30);
      const track = stream.getVideoTracks()[0];
      const origStop = track.stop.bind(track);
      let curFocusMode = "continuous";
      let curExposureMode = "continuous";
      let curConstraints = { ...initialVideoConstraints };
      track.stop = () => {
        track.__stopped = true;
        usbEvents.push(`stop:${deviceId}`);
        origStop();
      };
      track.getSettings = () => ({
        deviceId,
        width: 320,
        height: 240,
        frameRate: 30,
        focusMode: curFocusMode,
        exposureMode: curExposureMode,
      });
      track.getConstraints = () => ({ ...curConstraints });
      track.getCapabilities = () => ({ focusMode: ["continuous", "manual"], exposureMode: ["continuous", "manual"] });
      track.applyConstraints = async (c) => {
        window.__USB_MOCK__.appliedConstraints.push(c);
        curConstraints = { ...(c || {}) };
        const adv = Array.isArray(c?.advanced) && c.advanced[0] ? c.advanced[0] : {};
        curFocusMode = adv.focusMode || "continuous";
        curExposureMode = adv.exposureMode || "continuous";
      };
      Object.defineProperty(track, "label", { value: deviceId === "cam-usb-2" ? "备用 USB 镜头" : "USB 激光台面镜头", configurable: true });
      activeTracks.push(track);
      return stream;
    };

    const mockMediaDevices = {
      getUserMedia: async (constraints) => {
        window.__USB_MOCK__.gumCalls += 1;
        window.__USB_MOCK__.lastConstraints = constraints;
        const requestedId = constraints?.video?.deviceId?.exact || "cam-usb-1";
        usbEvents.push(`gum:${requestedId}`);
        if (window.__USB_MOCK__.delayNextGum) {
          window.__USB_MOCK__.delayNextGum = false;
          await new Promise((resolve, reject) => {
            pendingResolver = resolve;
            pendingRejecter = reject;
          });
        }
        return makeMockStream(requestedId, constraints?.video || {});
      },
      enumerateDevices: async () => {
        window.__USB_MOCK__.enumerateCalls += 1;
        return window.__USB_MOCK__.devices.map((d) => ({ ...d }));
      },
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
                pending: Boolean(window.__CAM_STATE__.pending),
                last_error: window.__CAM_STATE__.lastError,
                error_seq: window.__CAM_STATE__.errorSeq,
                frame_seq: current ? current.seq : null,
                frame: unchanged ? null : current,
              };
            }
            if (req === "clear_camera_frame") {
              window.__CAM_STATE__.clearCount += 1;
              window.__CAM_STATE__.pending = false;
              window.__CAM_STATE__.frame = null;
              window.__CAM_STATE__.lastError = null;
              window.__CAM_STATE__.errorSeq = null;
              return { requested: "clear_camera_frame" };
            }
          }
          return {};
        },
      },
      ...(sessionStorage.getItem("__cam_test_no_event_listen") === "1"
        ? {}
        : {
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
          }),
    };

    // Phase 2：局域网 MJPEG 代理可控流式桩（返回真实 4 角标定 JPEG 帧，支持主动断流/托盘停流验证）
    const makeFourCornerJpegBytes = async (width, height) => {
      const canvas = makeFourCornerCanvas(width, height);
      const blob = await new Promise((resolve) => canvas.toBlob(resolve, "image/jpeg", 0.92));
      return new Uint8Array(await blob.arrayBuffer());
    };
    const packBinaryFrame = (jpegBytes) => {
      const out = new Uint8Array(4 + jpegBytes.length);
      out[0] = (jpegBytes.length >>> 24) & 0xff;
      out[1] = (jpegBytes.length >>> 16) & 0xff;
      out[2] = (jpegBytes.length >>> 8) & 0xff;
      out[3] = jpegBytes.length & 0xff;
      out.set(jpegBytes, 4);
      return out;
    };
    const mjpegMock = {
      settingsGets: 0,
      settingsSaves: 0,
      sessionCalls: [],
      streamCalls: [],
      stopCalls: [],
      activeControllers: [],
      closeActiveStreams: () => {
        for (const c of mjpegMock.activeControllers.splice(0)) {
          try {
            c.close();
          } catch {
            // 忽略已关闭流
          }
        }
      },
    };
    window.__MJPEG_MOCK__ = mjpegMock;
    const origFetch = window.fetch.bind(window);
    window.fetch = async (input, init = {}) => {
      const urlStr = typeof input === "string" ? input : input?.url || "";
      let pathname = "";
      try {
        pathname = new URL(urlStr, window.location.origin).pathname;
      } catch {
        pathname = "";
      }
      if (pathname === "/api/camera/mjpeg/stream") {
        const method = String(init?.method || "GET").toUpperCase();
        mjpegMock.streamCalls.push({ method, body: init?.body || null });
        if (mjpegMock.nextStreamError) {
          const errSpec = mjpegMock.nextStreamError;
          mjpegMock.nextStreamError = null;
          return new Response(
            JSON.stringify({
              success: false,
              result: errSpec.message || "认证失败",
              detail: { error_code: errSpec.code || "camera_auth_failed" },
            }),
            {
              status: errSpec.status || 502,
              headers: { "Content-Type": "application/json; charset=utf-8" },
            },
          );
        }
        const jpeg = await makeFourCornerJpegBytes(320, 240);
        const packet = packBinaryFrame(jpeg);
        const signal = init?.signal;
        let timer = null;
        const body = new ReadableStream({
          start(controller) {
            mjpegMock.activeControllers.push(controller);
            // 分两次入队测试前端半包重装能力
            controller.enqueue(packet.slice(0, 11));
            controller.enqueue(packet.slice(11));
            timer = setInterval(() => {
              if (signal?.aborted) {
                clearInterval(timer);
                return;
              }
              try {
                controller.enqueue(packet);
              } catch {
                clearInterval(timer);
              }
            }, 90);
            if (signal) {
              signal.addEventListener(
                "abort",
                () => {
                  clearInterval(timer);
                  try {
                    controller.close();
                  } catch {
                    // 已关闭
                  }
                },
                { once: true },
              );
            }
          },
          cancel() {
            clearInterval(timer);
          },
        });
        return new Response(body, {
          status: 200,
          headers: {
            "Content-Type": "application/octet-stream",
            "Cache-Control": "no-store",
            "X-Content-Type-Options": "nosniff",
          },
        });
      }
      return origFetch(input, init);
    };
  }, { loopbackOrigin: local.replace(/\/$/, "") });

  const mjpegServerState = {
    configured: false,
    url: null,
    auth: "none",
    has_credentials: false,
    corrupted: false,
    warning: null,
    revision: 0,
    settingsGets: 0,
    savePayloads: [],
    sessionCalls: [],
    stopCalls: [],
    nextStopError: null,
    holdNextStop: false,
    releaseHeldStop: null,
  };

  await context.route("**/*", async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    if (url.pathname === "/api/camera/mjpeg/settings") {
      if (req.method() === "GET") {
        mjpegServerState.settingsGets += 1;
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({
            success: true,
            result: {
              configured: mjpegServerState.configured,
              url: mjpegServerState.url,
              auth: mjpegServerState.auth,
              has_credentials: mjpegServerState.has_credentials,
              corrupted: mjpegServerState.corrupted,
              warning: mjpegServerState.warning,
              revision: mjpegServerState.revision,
            },
          }),
        });
      }
      if (req.method() === "POST") {
        const body = JSON.parse(req.postData() || "{}");
        mjpegServerState.savePayloads.push(body);
        if (body.expected_revision !== mjpegServerState.revision) {
          return route.fulfill({
            status: 409,
            contentType: "application/json",
            body: JSON.stringify({
              success: false,
              result: "配置版本冲突",
              detail: { error_code: "camera_config_changed" },
            }),
          });
        }
        mjpegServerState.revision += 1;
        mjpegServerState.corrupted = false;
        mjpegServerState.warning = null;
        if (body.action === "forget") {
          mjpegServerState.configured = false;
          mjpegServerState.url = null;
          mjpegServerState.auth = "none";
          mjpegServerState.has_credentials = false;
        } else {
          mjpegServerState.configured = true;
          mjpegServerState.url = body.url;
          mjpegServerState.auth = body.credentials?.action === "set" ? "basic" : "none";
          mjpegServerState.has_credentials = body.credentials?.action === "set";
        }
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({
            success: true,
            result: {
              configured: mjpegServerState.configured,
              url: mjpegServerState.url,
              auth: mjpegServerState.auth,
              has_credentials: mjpegServerState.has_credentials,
              corrupted: false,
              revision: mjpegServerState.revision,
            },
          }),
        });
      }
    }
    if (url.pathname === "/api/camera/mjpeg/session" && req.method() === "POST") {
      const body = JSON.parse(req.postData() || "{}");
      const sid = `mjpeg-sess-${mjpegServerState.sessionCalls.length + 1}`;
      mjpegServerState.sessionCalls.push({ ...body, session_id: sid });
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          success: true,
          result: { session_id: sid, expires_in_ms: 5000 },
        }),
      });
    }
    if (url.pathname === "/api/camera/mjpeg/stop" && req.method() === "POST") {
      const body = JSON.parse(req.postData() || "{}");
      mjpegServerState.stopCalls.push(body.session_id || "");
      const payload = { stopped: true };
      if (mjpegServerState.nextStopError) {
        payload.last_error = mjpegServerState.nextStopError;
        mjpegServerState.nextStopError = null;
      }
      if (mjpegServerState.holdNextStop) {
        mjpegServerState.holdNextStop = false;
        await new Promise((resolve) => {
          mjpegServerState.releaseHeldStop = resolve;
        });
        mjpegServerState.releaseHeldStop = null;
      }
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ success: true, result: payload }),
      });
    }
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
  async function openCamera() {
    await page.getByRole("navigation", { name: "主导航" }).getByRole("button", { name: "设备", exact: true }).click();
    await page.getByTestId("device-entry-camera").click();
    await page.locator("#camera-page").waitFor({ state: "visible", timeout: 5000 });
    assert.equal(new URL(page.url()).pathname, "/device/camera");
    await page.getByRole("main").getByText("摄像头", { exact: true }).waitFor();
  }
  async function checkBackdrop(message) {
    await page.locator("#draw-clear-reference-chip").waitFor({ timeout: 20_000 });
    // 状态栏优先显示「移除底图」。标定警告在「预览与任务」，工艺弹层不再重复这段。
    await page.locator("#draw-more").click();
    await page.locator("#draw-tab-send-btn").click();
    await page.locator("#draw-panel").getByRole("status").filter({ hasText: message }).waitFor();
    await page.locator("#draw-panel-close").click();
  }
  await openCamera();
  await page.waitForFunction(
    () => window.__USB_MOCK__.enumerateCalls >= 1 && document.querySelector("#camera-usb-device-select")?.value === "cam-usb-1",
    null,
    { timeout: 5000 },
  );
  await page.locator("#camera-usb-device-select").click();
  await page.waitForFunction(
    () => document.querySelectorAll('[data-modal-layer="picker"] [role="option"]').length === 2,
    null,
    { timeout: 5000 },
  );
  await page.keyboard.press("Escape");
  await flushUi();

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
  assert.equal(await page.locator("#camera-source-mjpeg").getAttribute("tabindex"), "-1");
  assert.equal(await page.locator("#camera-source-xiaozhi").getAttribute("tabindex"), "-1");
  assert.equal(await page.locator("#camera-source-panel-usb").getAttribute("role"), "tabpanel");
  assert.equal(await page.locator("#camera-source-panel-usb").getAttribute("aria-labelledby"), "camera-source-usb");
  // WAI-ARIA 三视频源 Tabs 键盘导航：左右方向键循环移动焦点但不自动切换（需回车/空格或点击确认）
  await page.locator("#camera-source-usb").focus();
  await page.keyboard.press("ArrowRight");
  assert.equal(await page.evaluate(() => document.activeElement?.id), "camera-source-mjpeg");
  assert.equal(await page.locator("#camera-source-usb").getAttribute("aria-selected"), "true");
  await page.keyboard.press("ArrowRight");
  assert.equal(await page.evaluate(() => document.activeElement?.id), "camera-source-xiaozhi");
  await page.keyboard.press("ArrowLeft");
  assert.equal(await page.evaluate(() => document.activeElement?.id), "camera-source-mjpeg");
  await page.keyboard.press("Home");
  assert.equal(await page.evaluate(() => document.activeElement?.id), "camera-source-usb");
  await page.keyboard.press("End");
  assert.equal(await page.evaluate(() => document.activeElement?.id), "camera-source-xiaozhi");
  await page.keyboard.press("Home");
  assert.equal(await page.evaluate(() => document.activeElement?.id), "camera-source-usb");

  const initialStats = await page.evaluate(() => ({
    gumCalls: window.__USB_MOCK__.gumCalls,
    enumerateCalls: window.__USB_MOCK__.enumerateCalls,
    captureCount: window.__CAM_STATE__.captureCount,
    framePollCount: window.__CAM_STATE__.framePollCount,
  }));
  assert.equal(initialStats.gumCalls, 0, "打开页面严禁自动调用 getUserMedia");
  assert.ok(initialStats.enumerateCalls >= 1, "回归 I11：进入 USB 标签应主动 enumerateDevices 列出已授权镜头");
  assert.equal(initialStats.captureCount, 0, "打开页面严禁自动触发小智拍照");
  assert.equal(initialStats.framePollCount, 0, "在本机摄像头源下不得轮询小智 camera_frame");
  assert.equal(await page.locator("#camera-download-btn").count(), 0, "未预览时不显示拍照保存按钮");
  assert.equal(await page.locator("#camera-to-draw-btn").count(), 0, "未预览时不显示放进画板按钮");
  assert.equal(await page.locator("#camera-zoom-in").count(), 0, "未预览时不显示放大按钮");
  assert.equal((await page.locator("#camera-usb-toggle-btn").innerText()).trim(), "打开摄像头", "未预览时居中主按钮为打开摄像头");
  await page.locator("#camera-usb-device-select").click();
  const preStartUsbOptions = await page.locator('[data-modal-layer="picker"] [role="option"]').allTextContents();
  await page.keyboard.press("Escape");
  assert.deepEqual(preStartUsbOptions, ["USB 激光台面镜头", "备用 USB 镜头"], "I11：启动前即应可选已授权 USB 镜头");
  assert.equal(await page.locator("#camera-usb-device-select").inputValue(), "cam-usb-1", "预枚举后受控下拉应自动对齐首项 deviceId");

  // 1a. 调整分辨率 1080p 与帧率 15 FPS，点击「开始预览」→ 校验约束与硬件对焦/曝光锁（并验证双锁叠加不清空宽高/帧率）
  await page.locator("#camera-usb-resolution-select").selectOption("1080p");
  await page.locator("#camera-usb-fps-select").selectOption("15");
  await page.locator("#camera-usb-toggle-btn").click();
  await page.locator("#camera-usb-video").waitFor({ state: "visible", timeout: 5000 });
  await page.locator("#camera-resolution").waitFor({ state: "visible", timeout: 5000 });
  const appliedUsbReq = await page.evaluate(() => window.__USB_MOCK__.lastConstraints);
  assert.deepEqual(appliedUsbReq?.video?.width, { ideal: 1920 }, "USB 分辨率选择 1080p 必须下发到 getUserMedia");
  assert.deepEqual(appliedUsbReq?.video?.frameRate, { ideal: 15, max: 15 }, "USB 帧率选择 15 FPS 必须下发到 getUserMedia");
  await page.locator("#camera-usb-focus-lock").click();
  await page.waitForFunction(
    () => document.querySelector("#camera-usb-focus-lock")?.getAttribute("aria-pressed") === "true",
    null,
    { timeout: 3000 },
  );
  await page.locator("#camera-usb-exposure-lock").click();
  await page.waitForFunction(
    () => document.querySelector("#camera-usb-exposure-lock")?.getAttribute("aria-pressed") === "true",
    null,
    { timeout: 3000 },
  );
  assert.equal(await page.locator("#camera-usb-focus-lock").getAttribute("aria-pressed"), "true", "开启曝光锁不得解除已开启的对焦锁");
  const hwApplied = await page.evaluate(() => [...window.__USB_MOCK__.appliedConstraints]);
  const lastHwApplied = hwApplied.at(-1);
  assert.deepEqual(lastHwApplied?.width, { ideal: 1920 }, "applyConstraints 必须保留既有分辨率约束");
  assert.deepEqual(lastHwApplied?.frameRate, { ideal: 15, max: 15 }, "applyConstraints 必须保留既有帧率约束");
  assert.equal(lastHwApplied?.advanced?.[0]?.focusMode, "manual", "第二次 applyConstraints 必须合并保留 focusMode: manual");
  assert.equal(lastHwApplied?.advanced?.[0]?.exposureMode, "manual", "第二次 applyConstraints 必须带入 exposureMode: manual");
  assert.equal((await page.locator("#camera-resolution").innerText()).trim(), "320 × 240");
  assert.equal((await page.locator("#camera-source-pill").innerText()).trim(), "本机摄像头");
  assert.match((await page.locator("#camera-live-pill").innerText()).trim(), /实时预览中/);
  await page.locator("#camera-usb-device-select").click();
  const usbOptions = await page.locator('[data-modal-layer="picker"] [role="option"]').allTextContents();
  await page.keyboard.press("Escape");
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
  // 切换设备后等待新视频流首帧就绪且导出按钮恢复可点击，避免慢 CI 抢在出帧前触发导出超时
  await page.waitForFunction(
    () => {
      const video = document.querySelector("#camera-usb-video");
      const btn = document.querySelector("#camera-download-btn");
      return Boolean(video && video.readyState >= 2 && video.videoWidth > 0 && btn && !btn.disabled);
    },
    null,
    { timeout: 10000 },
  );

  // 1c. 完整校验四种方向组合（原图 / 水平镜像 / 旋转 180° / 镜像+180°）的真实导出 PNG 尺寸与四角像素
  const exportUsbAndCheck = async (expectedIndex, expectedCorners, label) => {
    await page.locator("#camera-download-btn").click();
    await page.waitForFunction((n) => window.__CAM_STATE__.exports.length === n, expectedIndex + 1, { timeout: 10000 });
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
  // 静态测试画布在慢 CI 上可能先触发 3s 冻帧提示（视频仍显示），必须等托盘隐藏提示落盘后再核对视频隐藏
  await page.locator("#camera-usb-notice").filter({ hasText: /窗口已隐藏/ }).waitFor({ state: "visible", timeout: 5000 });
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
  await page.locator("#camera-usb-device-select").click();
  await page.locator('[data-modal-layer="picker"] [role="option"][aria-disabled="true"]').filter({ hasText: "已断开" }).waitFor({ timeout: 5000 });
  await page.keyboard.press("Escape");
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
  await checkBackdrop(/已放入摄像头临时参考底图（可选中拖动、半透明、不参与雕刻，也不会自动存盘）/);
  await page.locator("#draw-clear-reference-chip").waitFor({ state: "visible", timeout: 5000 });
  await page.clock.fastForward(900);
  await flushUi();
  const storedDrawScene = await page.evaluate(() => localStorage.getItem("moss.draw.scene.v1"));
  assert.equal(storedDrawScene, null, "仅放置 USB 临时参考底图不得写入 localStorage 存档");
  // 移除临时底图应立即隐藏“移除底图”按钮且仍不触发存盘
  await page.locator("#draw-clear-reference-chip").click();
  await page.locator("#draw-clear-reference-chip").waitFor({ state: "hidden", timeout: 5000 });
  // 离开 /device/camera 页面后所有 USB 轨道必须已释放
  assert.equal(
    await page.evaluate(() => window.__USB_MOCK__.activeTracks.every((t) => t.__stopped)),
    true,
    "离开摄像头页后必须释放全部 USB 摄像头轨道",
  );

  // 1g. 返回摄像头页：验证启动阶段可点「取消打开」且迟到 OverconstrainedError 不会触发第二次降级请求
  await openCamera();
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
  await flushUi();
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
  await page.waitForFunction(
    () => window.__USB_MOCK__.activeTracks.length > 0 && window.__USB_MOCK__.activeTracks.every((t) => t.__stopped),
    null,
    { timeout: 3000 },
  );
  assert.equal(
    await page.evaluate(() => window.__USB_MOCK__.activeTracks.every((t) => t.__stopped)),
    true,
    "切到小智抓拍后迟到返回的 USB 流必须立即停止释放",
  );

  // 1i. P2 回归：USB getUserMedia 尚未返回时收到 moss:window-hidden，之后迟到成功也必须当场停掉所有新轨
  await page.locator("#camera-source-usb").click();
  await page.locator("#camera-usb-toggle-btn").waitFor({ state: "visible", timeout: 5000 });
  await page.evaluate(() => {
    window.__USB_MOCK__.delayNextGum = true;
  });
  await page.locator("#camera-usb-toggle-btn").click();
  await page.locator("#camera-usb-toggle-btn").getByText("取消打开").waitFor({ state: "visible", timeout: 5000 });
  await page.evaluate(() => window.__EMIT_TAURI_EVENT__("moss:window-hidden"));
  await page.evaluate(() => window.__USB_MOCK__.resolveDelayedGum());
  await page.waitForFunction(
    () => window.__USB_MOCK__.activeTracks.every((t) => t.__stopped),
    null,
    { timeout: 3000 },
  );
  await flushUi();
  assert.equal(
    await page.evaluate(() => window.__USB_MOCK__.activeTracks.every((t) => t.__stopped)),
    true,
    "P2 回归：隐藏窗口后迟到成功的 USB getUserMedia 轨道必须全部 stop",
  );
  assert.equal(await page.locator("#camera-usb-video").isHidden(), true, "隐藏后迟到成功不得重新显示预览视频");

  // 切回小智抓拍标签，继续小智完整回归
  await page.locator("#camera-source-xiaozhi").click();
  await page.locator("#camera-capture-btn").waitFor({ state: "visible", timeout: 5000 });

  // =========================================================================
  // 小智抓拍完整回归（全部既有场景保留）
  // =========================================================================
  await page.waitForFunction(() => window.__CAM_STATE__.framePollCount >= 1, null, { timeout: 5000 });
  await flushUi();
  assert.equal(await page.evaluate(() => window.__CAM_STATE__.captureCount), 0, "切到小智标签时严禁自动触发硬件拍照");
  assert.equal(await page.locator("#camera-placeholder").count(), 1);
  assert.equal(await page.locator("#camera-download-btn").count(), 0, "没有画面时不显示保存按钮");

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
  await page.clock.fastForward(4_100);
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
  await page.clock.fastForward(1_600);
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
  const autoStarted = await page.evaluate(() => Date.now());
  await page.clock.fastForward(600);
  await page.waitForFunction((prev) => window.__CAM_STATE__.captureCount >= prev + 3, countAtAuto, { timeout: 5000 });
  const autoElapsed = (await page.evaluate(() => Date.now())) - autoStarted;
  assert.ok(autoElapsed < 3000, "连拍三张应在 3 秒内");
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
  await page.clock.fastForward(1_600);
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
  await page.clock.fastForward(1_600);
  await page.locator("#camera-error-box").waitFor({ state: "visible", timeout: 5000 });
  assert.equal(await page.locator("#camera-clear-btn").count(), 0, "无画面时不显示清空按钮");
  await page.locator("#camera-error-dismiss").click();
  await page.locator("#camera-error-box").waitFor({ state: "hidden", timeout: 5000 });
  assert.equal(await page.evaluate(() => window.__CAM_STATE__.clearCount), 1);
  const pollsAtDismiss = await page.evaluate(() => window.__CAM_STATE__.framePollCount);
  await page.clock.fastForward(1_600);
  await flushUi();
  await page.clock.fastForward(1_600);
  await page.waitForFunction((prev) => window.__CAM_STATE__.framePollCount > prev + 1, pollsAtDismiss, { timeout: 6000 });
  assert.equal(await page.locator("#camera-error-box").count(), 0);
  await page.evaluate(() => {
    window.__CAM_STATE__.seq += 1;
    window.__CAM_STATE__.errorSeq = window.__CAM_STATE__.seq;
    window.__CAM_STATE__.lastError = "摄像头排线接触不良";
  });
  await page.clock.fastForward(1_600);
  await page.locator("#camera-error-box").waitFor({ state: "visible", timeout: 5000 });
  assert.match(await page.locator("#camera-error-box").innerText(), /排线接触不良/);
  await page.locator("#camera-error-dismiss").click();
  await page.locator("#camera-error-box").waitFor({ state: "hidden", timeout: 5000 });

  // 5c. frameMeta 率先报离线立即移除不可点抓拍按钮并显示离线原因；恢复在线重新可用
  await page.evaluate(() => {
    window.__CAM_STATE__.online = false;
  });
  await page.clock.fastForward(1_600);
  await page.waitForFunction(() => document.querySelector("#camera-capture-btn") === null, null, { timeout: 5000 });
  assert.match(await page.locator("#camera-placeholder").innerText(), /离线/);
  await page.evaluate(() => {
    window.__CAM_STATE__.online = true;
  });
  await page.clock.fastForward(1_600);
  await page.waitForFunction(() => document.querySelector("#camera-capture-btn")?.disabled === false, null, { timeout: 5000 });

  // 5d. 能力清单同步卡住时保留手动抓拍自愈入口
  await page.evaluate(() => {
    window.__CAM_STATE__.toolsReady = false;
  });
  const pollsBeforeSyncCheck = await page.evaluate(() => window.__CAM_STATE__.framePollCount);
  await page.clock.fastForward(4_100);
  await page.waitForFunction((prev) => window.__CAM_STATE__.framePollCount > prev, pollsBeforeSyncCheck, { timeout: 5000 });
  assert.equal(await page.locator("#camera-capture-btn").isDisabled(), false);
  await page.evaluate(() => {
    window.__CAM_STATE__.toolsReady = true;
  });
  await page.clock.fastForward(4_100);

  // 6. 小智照片垫入创作画板（非临时兼容语义不变）
  assert.equal(await page.locator("#camera-to-draw-btn").count(), 0, "无画面时不显示放进画板按钮");
  await page.locator("#camera-capture-btn").click();
  await page.locator("#camera-frame-img").waitFor({ state: "visible", timeout: 5000 });
  await page.locator("#camera-to-draw-btn").click();
  await page.waitForFunction(() => location.pathname === "/draw", null, { timeout: 5000 });
  // 跨过 useAutoDrawDraft 500ms 延迟，确保画布仅含非临时摄像头参考底图时不会误触发自动预览报错覆盖底图提示
  await page.locator("#draw-clear-reference-chip").waitFor({ timeout: 20_000 });
  await page.clock.fastForward(600);
  await flushUi();
  await checkBackdrop(/已放入摄像头参考底图（可选中拖动、半透明、不参与雕刻）/);

  // 7. 官方小智链路下：/device/camera 仍可进入且本机 USB 可正常启动预览；切到小智抓拍展示官方提示且 0 次轮询/直启
  await page.evaluate(() => {
    sessionStorage.setItem("__cam_test_link_mode", "official");
    localStorage.setItem("moss_camera_source_v1", "usb");
  });
  await page.goto(`${local}device/camera`, { waitUntil: "domcontentloaded" });
  await page.locator("#camera-page").waitFor({ state: "visible", timeout: 5000 });
  assert.equal(await page.locator("#camera-official-banner").count(), 0, "官方链路下切在本机 USB 源时不应弹小智官方横幅");
  await page.locator("#camera-usb-toggle-btn").click();
  await page.locator("#camera-usb-video").waitFor({ state: "visible", timeout: 5000 });
  await page.locator("#camera-source-xiaozhi").click();
  await page.locator("#camera-official-banner").waitFor({ state: "visible", timeout: 5000 });
  await page.clock.fastForward(1_600);
  await flushUi();
  assert.equal(await page.locator("#camera-start-builtin-btn").count(), 0, "官方链路下不得提供绕过模式直启内置语音服务按钮");
  assert.equal(await page.locator("#camera-switch-builtin-btn").count(), 1, "官方链路下空画面提供前往切换操作");
  assert.equal(await page.locator("#camera-capture-btn").count(), 0, "官方链路下空画面不渲染不可点的抓拍死按钮");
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
  await page.goto(`${local}device/camera`, { waitUntil: "domcontentloaded" });
  await page.locator("#camera-page").waitFor({ state: "visible", timeout: 5000 });
  await page.locator("#camera-usb-toggle-btn").click();
  await page.locator("#camera-error-box").waitFor({ state: "visible", timeout: 5000 });
  assert.match(await page.locator("#camera-error-box").innerText(), /托盘停流监听初始化失败/);
  assert.equal(await page.evaluate(() => window.__USB_MOCK__.gumCalls), 0, "托盘监听失败时严禁调用 getUserMedia");

  // 8b. 回归 I12：桌面 Tauri 宿主保留 core.invoke 但缺失 event.listen 时，USB 必须 fail-closed 禁止启动
  await page.evaluate(() => {
    sessionStorage.removeItem("__cam_test_fail_listen");
    sessionStorage.setItem("__cam_test_no_event_listen", "1");
    localStorage.setItem("moss_camera_source_v1", "usb");
  });
  await page.goto(`${local}device/camera`, { waitUntil: "domcontentloaded" });
  await page.locator("#camera-page").waitFor({ state: "visible", timeout: 5000 });
  await page.locator("#camera-usb-toggle-btn").click();
  await page.locator("#camera-error-box").waitFor({ state: "visible", timeout: 5000 });
  assert.match(await page.locator("#camera-error-box").innerText(), /托盘停流监听初始化失败/);
  assert.equal(await page.evaluate(() => window.__USB_MOCK__.gumCalls), 0, "I12：缺失 event.listen 时严禁调用 getUserMedia");

  // =========================================================================
  // Phase 2：桌面端局域网 MJPEG 代理流端到端验证
  // =========================================================================
  await page.evaluate(() => {
    sessionStorage.removeItem("__cam_test_fail_listen");
    sessionStorage.removeItem("__cam_test_no_event_listen");
    localStorage.setItem("moss_camera_source_v1", "mjpeg");
    localStorage.removeItem("moss_camera_view_prefs");
    localStorage.removeItem("moss_camera_view_prefs_v2");
  });
  const mjpegGetsBeforeEnter = mjpegServerState.settingsGets;
  await page.goto(`${local}device/camera`, { waitUntil: "domcontentloaded" });
  await page.locator("#camera-mjpeg-panel").waitFor({ state: "visible", timeout: 5000 });
  await waitUntil(() => mjpegServerState.settingsGets > mjpegGetsBeforeEnter);
  await flushUi();

  // 9a. 进入「网络摄像头」只读配置，绝不自动创建会话或连接；空画面缩矮且不渲染不可点的连接死按钮，保存按钮落进 900px 首屏
  assert.equal(mjpegServerState.sessionCalls.length, 0, "进入网络摄像头页绝不自动创建会话");
  assert.equal(await page.evaluate(() => window.__MJPEG_MOCK__.streamCalls.length), 0, "进入网络摄像头页绝不自动拉流");
  assert.equal(await page.locator("#camera-mjpeg-toggle-btn").count(), 0, "未保存地址前空画面不渲染不可点的连接死按钮");
  assert.equal(await page.locator("#camera-mjpeg-save-btn").isDisabled(), true, "未填地址前保存按钮禁用");
  const saveBox9a = await page.locator("#camera-mjpeg-save-btn").boundingBox();
  assert.ok(saveBox9a && saveBox9a.y + saveBox9a.height <= 900, `未配地址时保存按钮应在 900px 首屏可见（实测 bottom=${saveBox9a ? saveBox9a.y + saveBox9a.height : "null"}）`);
  assert.equal(await page.locator("#camera-mjpeg-share-lan").isChecked(), false, "手机分享默认关闭");

  // 9b. 保存局域网视频地址、勾选本次分享并连接
  await page.locator("#camera-mjpeg-url").fill("http://192.168.1.23:81/stream");
  await page.locator("#camera-mjpeg-save-btn").click();
  await page.locator("#camera-mjpeg-notice").waitFor({ state: "visible", timeout: 5000 });
  assert.equal(mjpegServerState.url, "http://192.168.1.23:81/stream");
  assert.equal(await page.locator("#camera-mjpeg-toggle-btn").isDisabled(), false, "保存后连接按钮可用");

  await page.locator("#camera-mjpeg-share-lan").check();
  await page.locator("#camera-mjpeg-share-note").waitFor({ state: "visible", timeout: 5000 });
  await page.locator("#camera-mjpeg-toggle-btn").click();
  await page.locator("#camera-mjpeg-canvas").waitFor({ state: "visible", timeout: 5000 });
  await page.locator("#camera-resolution").waitFor({ state: "visible", timeout: 5000 });
  assert.equal((await page.locator("#camera-resolution").innerText()).trim(), "320 × 240");
  assert.equal((await page.locator("#camera-source-pill").innerText()).trim(), "网络摄像头");
  assert.match((await page.locator("#camera-live-pill").innerText()).trim(), /已分享给手机/);
  assert.equal(mjpegServerState.sessionCalls.length, 1);
  assert.equal(mjpegServerState.sessionCalls[0].share_lan, true);
  assert.equal(await page.locator("#camera-mjpeg-share-lan").isDisabled(), true, "播放中锁定本次分享开关");
  assert.equal(await page.locator("#camera-mjpeg-share-lan").isChecked(), false, "回归 B2：创建会话时一次性消费分享勾选，下次默认未勾选");

  // 9b2. 回归 B2：断开后不重新勾选直接再连，第二次会话 share_lan 必须为 false
  await page.locator("#camera-mjpeg-toggle-btn").click();
  await page.locator("#camera-mjpeg-canvas").waitFor({ state: "hidden", timeout: 5000 });
  assert.equal(await page.locator("#camera-mjpeg-share-lan").isChecked(), false);
  await page.locator("#camera-mjpeg-toggle-btn").click();
  await page.locator("#camera-mjpeg-canvas").waitFor({ state: "visible", timeout: 5000 });
  assert.equal(mjpegServerState.sessionCalls.length, 2);
  assert.equal(mjpegServerState.sessionCalls[1].share_lan, false, "回归 B2：第二次未重新勾选时绝不得沿用上次分享授权");

  // 9c. 镜像 + 旋转 180° 后导出真实 PNG，解码验证四角像素方向（原始 R/G/B/Y -> 镜像+180° 后为 B/Y/R/G）
  await page.locator("#camera-mirror-btn").click();
  await page.locator("#camera-flip-btn").click();
  const mjpegExportIdx = await page.evaluate(() => window.__CAM_STATE__.exports.length);
  await page.locator("#camera-download-btn").click();
  await page.waitForFunction(
    (prev) => window.__CAM_STATE__.exports.length > prev,
    mjpegExportIdx,
    { timeout: 5000 },
  );
  const mjpegExport = await page.evaluate((idx) => window.__CAM_STATE__.exports[idx], mjpegExportIdx);
  assert.match(mjpegExport.filename, /\.png$/i);
  assert.deepEqual(mjpegExport.head, PNG_HEAD, "局域网视频保存必须导出真 PNG 字节");
  const mjpegCorners = await page.evaluate((idx) => window.__DECODE_EXPORT_CORNERS__(idx), mjpegExportIdx);
  assert.deepEqual(
    { tl: mjpegCorners.tl, tr: mjpegCorners.tr, bl: mjpegCorners.bl, br: mjpegCorners.br },
    { tl: "B", tr: "Y", bl: "R", br: "G" },
    "局域网视频镜像+旋转 180° 后导出的 PNG 四角像素必须精确对应",
  );
  const closeMjpegModal = page.getByRole("button", { name: "关闭" });
  if (await closeMjpegModal.isVisible().catch(() => false)) {
    await closeMjpegModal.click();
  }

  // 9d. 垫入创作画板：先清空旧存档，等待超过 600 ms 存档防抖后确认真实存档键 moss.draw.scene.v1 为空（临时底图绝不落盘）
  await page.evaluate(() => localStorage.removeItem("moss.draw.scene.v1"));
  await page.locator("#camera-to-draw-btn").click();
  await page.waitForFunction(() => location.pathname === "/draw", null, { timeout: 5000 });
  await checkBackdrop(/已放入摄像头临时参考底图（可选中拖动、半透明、不参与雕刻，也不会自动存盘）/);
  await page.locator("#draw-clear-reference-chip").waitFor({ state: "visible", timeout: 5000 });
  await page.clock.fastForward(950);
  await flushUi();
  const savedDrawSceneRaw = await page.evaluate(() => localStorage.getItem("moss.draw.scene.v1"));
  assert.equal(savedDrawSceneRaw, null, "仅放置局域网视频临时参考底图绝不得写入 moss.draw.scene.v1");
  await page.locator("#draw-clear-reference-chip").click();
  await page.locator("#draw-clear-reference-chip").waitFor({ state: "hidden", timeout: 5000 });

  // 9e. 返回摄像头页重连，收进托盘（moss:window-hidden）立刻停流并发送 /stop，绝不自动重连
  await openCamera();
  await page.locator("#camera-mjpeg-panel").waitFor({ state: "visible", timeout: 5000 });
  await page.locator("#camera-mjpeg-toggle-btn").click();
  await page.locator("#camera-mjpeg-canvas").waitFor({ state: "visible", timeout: 5000 });
  const stopsBeforeTray = mjpegServerState.stopCalls.length;
  const streamsBeforeTray = await page.evaluate(() => window.__MJPEG_MOCK__.streamCalls.length);
  await page.evaluate(() => window.__EMIT_TAURI_EVENT__("moss:window-hidden"));
  await page.locator("#camera-mjpeg-notice").waitFor({ state: "visible", timeout: 5000 });
  assert.match(await page.locator("#camera-mjpeg-notice").innerText(), /系统托盘/);
  assert.equal(await page.locator("#camera-mjpeg-canvas").isVisible(), false, "收进托盘后必须立刻隐藏并清理视频画布");
  await waitUntil(() => mjpegServerState.stopCalls.length > stopsBeforeTray);
  await flushUi();
  assert.ok(mjpegServerState.stopCalls.length > stopsBeforeTray, "收进托盘必须通知后端 /api/camera/mjpeg/stop");
  assert.equal(
    await page.evaluate(() => window.__MJPEG_MOCK__.streamCalls.length),
    streamsBeforeTray,
    "停流后严禁自动重连",
  );

  // 9f. 服务端意外断开 -> 进入 interrupted 报错提示且绝不自动重连
  await page.locator("#camera-mjpeg-toggle-btn").click();
  await page.locator("#camera-mjpeg-canvas").waitFor({ state: "visible", timeout: 5000 });
  const streamsBeforeDrop = await page.evaluate(() => window.__MJPEG_MOCK__.streamCalls.length);
  await page.evaluate(() => window.__MJPEG_MOCK__.closeActiveStreams());
  await page.locator("#camera-error-box").waitFor({ state: "visible", timeout: 5000 });
  assert.match(await page.locator("#camera-error-box").innerText(), /已中断/);
  await page.clock.fastForward(300);
  await flushUi();
  assert.equal(
    await page.evaluate(() => window.__MJPEG_MOCK__.streamCalls.length),
    streamsBeforeDrop,
    "断流后严禁自动重连，必须等待人工点击重新连接",
  );

  // 9g. R1 Important #4 + B3：
  //     (a) 未保存的 HTTPS 账号密码在收起面板并更换地址为 B 时必须清空且不得错发给 B（回归 B3）
  await page.locator("#camera-mjpeg-url").fill("https://192.168.1.23:8443/stream");
  await page.locator("#camera-mjpeg-auth-toggle").click();
  await page.locator("#camera-mjpeg-username").fill("leaked_user_a");
  await page.locator("#camera-mjpeg-password").fill("leaked_pass_a");
  await page.locator("#camera-mjpeg-auth-toggle").click();
  await page.locator("#camera-mjpeg-url").fill("https://192.168.1.99:8443/stream");
  const savesBeforeB3 = mjpegServerState.savePayloads.length;
  await page.locator("#camera-mjpeg-save-btn").click();
  await page.waitForFunction(() => !document.querySelector("#camera-mjpeg-dirty-hint"), null, { timeout: 5000 });
  assert.equal(mjpegServerState.savePayloads[savesBeforeB3]?.credentials?.action, "clear", "回归 B3：切换地址后严禁把摄像头 A 未保存凭据发给摄像头 B");
  assert.equal(mjpegServerState.has_credentials, false);

  //     (b) 快捷预设按钮保留当前 IPv4 主机，切到 /videofeed
  await page.locator("#camera-mjpeg-preset-ipwebcam-videofeed").click();
  assert.equal(await page.locator("#camera-mjpeg-url").inputValue(), "http://192.168.1.99:8080/videofeed");

  //     (c) 已存 HTTPS Basic Auth 凭据后更换为另一 HTTPS 匿名地址，清除「已保存」徽章并允许留空保存为匿名
  await page.locator("#camera-mjpeg-url").fill("https://192.168.1.23:8443/stream");
  await page.locator("#camera-mjpeg-auth-toggle").click();
  await page.locator("#camera-mjpeg-username").fill("cam_admin");
  await page.locator("#camera-mjpeg-password").fill("cam_pass_123");
  await page.locator("#camera-mjpeg-save-btn").click();
  await page.locator("#camera-mjpeg-cred-badge").waitFor({ state: "visible", timeout: 5000 });
  assert.equal(mjpegServerState.has_credentials, true);
  // 展开凭据点「更换凭据」必须绑定当前地址，直接提交不误报「地址已变更」也不静默降级匿名
  await page.locator("#camera-mjpeg-auth-toggle").click();
  await page.locator("#camera-mjpeg-cred-replace").click();
  await page.locator("#camera-mjpeg-username").fill("cam_admin_v2");
  await page.locator("#camera-mjpeg-password").fill("cam_pass_v2");
  await page.locator("#camera-mjpeg-save-btn").click();
  await page.waitForFunction(() => !document.querySelector("#camera-mjpeg-dirty-hint"), null, { timeout: 5000 });
  assert.equal(mjpegServerState.has_credentials, true);
  await page.locator("#camera-mjpeg-url").fill("https://192.168.1.24:8443/stream");
  assert.equal(await page.locator("#camera-mjpeg-cred-badge").count(), 0, "更换 HTTPS 地址后必须立即隐藏旧凭据「已保存」徽章");
  await page.locator("#camera-mjpeg-save-btn").click();
  await page.waitForFunction(() => !document.querySelector("#camera-mjpeg-dirty-hint"), null, { timeout: 5000 });
  assert.equal(mjpegServerState.url, "https://192.168.1.24:8443/stream");
  assert.equal(mjpegServerState.has_credentials, false, "更换 HTTPS 地址留空保存应按匿名 clear 保存");

  // 9g2. 回归 I6：凭据损坏时普通保存按钮禁用，须显式点击「改用匿名保存」才可保存
  mjpegServerState.url = "https://192.168.1.24:8443/stream";
  mjpegServerState.auth = "basic";
  mjpegServerState.has_credentials = false;
  mjpegServerState.corrupted = true;
  mjpegServerState.warning = "已保存的摄像头凭据已损坏";
  mjpegServerState.revision += 1;
  await page.locator("#camera-source-usb").click();
  await page.locator("#camera-source-mjpeg").click();
  await page.locator("#camera-mjpeg-corrupt-actions").waitFor({ state: "visible", timeout: 5000 });
  assert.equal(await page.locator("#camera-mjpeg-save-btn").isDisabled(), true, "回归 I6：凭据损坏态不得直接点保存静默降级匿名");
  await page.locator("#camera-mjpeg-corrupt-clear").click();
  assert.equal(await page.locator("#camera-mjpeg-save-btn").isDisabled(), false);
  await page.locator("#camera-mjpeg-save-btn").click();
  await page.locator("#camera-mjpeg-corrupt-actions").waitFor({ state: "hidden", timeout: 5000 });

  // 9g3. 回归 I10：连续 5 帧 createImageBitmap 解码失败时不得显绿灯「实时流中」，须断流并报解码错误
  await page.evaluate(() => {
    window.__ORIG_CREATE_BITMAP__ = window.createImageBitmap;
    window.createImageBitmap = async () => {
      throw new Error("simulated corrupt bitmap");
    };
  });
  await page.locator("#camera-mjpeg-toggle-btn").click();
  await page.locator("#camera-error-box").waitFor({ state: "visible", timeout: 5000 });
  assert.match(await page.locator("#camera-error-box").innerText(), /解码失败/);
  assert.equal(await page.locator("#camera-mjpeg-canvas").isVisible(), false, "回归 I10：解码失败不得显示实时流画布");
  await page.evaluate(() => {
    window.createImageBitmap = window.__ORIG_CREATE_BITMAP__;
  });

  // 9g4. 开启「断流自动重连」且本次手动勾选手机分享 -> 首次会话 share_lan=true，意外断流自动重连后必须 share_lan=false 且勾选框保持未勾选
  await page.locator("#camera-mjpeg-auto-reconnect").check();
  await page.locator("#camera-mjpeg-share-lan").check();
  await page.locator("#camera-mjpeg-toggle-btn").click();
  await page.locator("#camera-mjpeg-canvas").waitFor({ state: "visible", timeout: 5000 });
  const sessionsBeforeAutoRec = mjpegServerState.sessionCalls.length;
  assert.equal(
    mjpegServerState.sessionCalls.at(-1)?.share_lan,
    true,
    "9g4 前置：手动勾选手机分享后首次会话必须真正携带 share_lan: true",
  );
  assert.equal(await page.locator("#camera-mjpeg-share-lan").isChecked(), false, "发起连接后一次性分享勾选应立即复位");
  await page.evaluate(() => window.__MJPEG_MOCK__.closeActiveStreams());
  await page.waitForFunction(
    () => /等待重连/.test(document.querySelector("#camera-mjpeg-status-pill")?.textContent || ""),
    null,
    { timeout: 3000 },
  );
  await page.clock.fastForward(2_100);
  await page.waitForFunction(
    () => document.querySelector("#camera-mjpeg-canvas") && !document.querySelector("#camera-mjpeg-canvas").hidden,
    null,
    { timeout: 6000 },
  );
  assert.ok(mjpegServerState.sessionCalls.length > sessionsBeforeAutoRec, "开启自动重连后应在退避后重建会话");
  assert.equal(mjpegServerState.sessionCalls.at(-1)?.share_lan, false, "自动重连绝不得静默沿用上次的手机分享授权");
  assert.equal(await page.locator("#camera-mjpeg-share-lan").isChecked(), false, "自动重连后分享勾选框仍须保持未勾选");

  // 9g4b. 回归真实托盘隐藏顺序：开启自动重连并勾选分享 -> Rust 先断流 -> 确认前端真正排上 2s 退避重连计时器 -> 再发 moss:window-hidden -> 等待 >2.6s 严禁自动重连且 share_lan 复位
  await page.locator("#camera-mjpeg-toggle-btn").click();
  await page.locator("#camera-mjpeg-canvas").waitFor({ state: "hidden", timeout: 5000 });
  await page.locator("#camera-mjpeg-share-lan").check();
  await page.locator("#camera-mjpeg-toggle-btn").click();
  await page.locator("#camera-mjpeg-canvas").waitFor({ state: "visible", timeout: 5000 });
  assert.equal(mjpegServerState.sessionCalls.at(-1)?.share_lan, true, "9g4b 前置：重连测试前先建立带分享的会话");
  const sessionsBeforeTrayRace = mjpegServerState.sessionCalls.length;
  const streamsBeforeTrayRace = await page.evaluate(() => window.__MJPEG_MOCK__.streamCalls.length);
  await page.evaluate(() => window.__MJPEG_MOCK__.closeActiveStreams());
  await page.waitForFunction(
    () => /将在\s*2\s*秒后自动重连/.test(document.querySelector("#camera-mjpeg-notice")?.textContent || "")
      || /等待重连/.test(document.querySelector("#camera-mjpeg-status-pill")?.textContent || ""),
    null,
    { timeout: 3000 },
  );
  assert.match(await page.locator("#camera-mjpeg-status-pill").innerText(), /等待重连/, "9g4b 前置：隐藏事件到达前必须已排定退避重连计时器");
  await page.evaluate(() => window.__EMIT_TAURI_EVENT__("moss:window-hidden"));
  await page.locator("#camera-mjpeg-notice").waitFor({ state: "visible", timeout: 5000 });
  await page.clock.fastForward(2_600);
  await flushUi();
  await new Promise((resolve) => setTimeout(resolve, 300));
  assert.equal(
    mjpegServerState.sessionCalls.length,
    sessionsBeforeTrayRace,
    "9g4b：隐藏窗口后即使此前已排定退避重连计时器，超过退避时长仍绝不得新建会话",
  );
  assert.equal(
    await page.evaluate(() => window.__MJPEG_MOCK__.streamCalls.length),
    streamsBeforeTrayRace,
    "9g4b：隐藏窗口后超过退避时长绝不得再次发起推流",
  );
  assert.equal(await page.locator("#camera-mjpeg-share-lan").isChecked(), false, "9g4b：隐藏后分享勾选必须复位");
  assert.equal(await page.locator("#camera-mjpeg-canvas").isVisible(), false, "9g4b：隐藏后不得恢复显示视频画布");

  // 9g5. 重新连接并在自动重连期间命中不可重连错误（camera_auth_failed）必须立刻归零重连计数，严禁卡死在幽灵「等待重连」态
  await page.locator("#camera-mjpeg-toggle-btn").click();
  await page.locator("#camera-mjpeg-canvas").waitFor({ state: "visible", timeout: 5000 });
  await page.evaluate(() => {
    window.__MJPEG_MOCK__.nextStreamError = { status: 502, code: "camera_auth_failed", message: "认证失败" };
    window.__MJPEG_MOCK__.closeActiveStreams();
  });
  await page.waitForFunction(
    () => /等待重连/.test(document.querySelector("#camera-mjpeg-status-pill")?.textContent || ""),
    null,
    { timeout: 3000 },
  );
  await page.clock.fastForward(2_100);
  await page.waitForFunction(
    () => (document.querySelector("#camera-error-box")?.textContent || "").includes("认证失败"),
    null,
    { timeout: 6000 },
  );
  assert.doesNotMatch(
    (await page.locator("#camera-mjpeg-status-pill").innerText()).trim(),
    /等待重连/,
    "不可重连错误后状态胶囊不得卡在「等待重连」",
  );
  assert.doesNotMatch(
    (await page.locator("#camera-mjpeg-toggle-btn").innerText()).trim(),
    /取消重连/,
    "不可重连错误后主按钮不得卡在「取消重连」",
  );
  assert.equal(await page.locator("#camera-mjpeg-share-lan").isDisabled(), false, "不可重连错误后分享勾选应恢复可用");
  await page.locator("#camera-mjpeg-auto-reconnect").uncheck();

  // 9h. 清除配置后连接按钮隐藏、保存按钮重新禁用
  await page.locator("#camera-mjpeg-forget-btn").click();
  await page.waitForFunction(() => document.querySelector("#camera-mjpeg-url")?.value === "", null, { timeout: 5000 });
  assert.equal(await page.locator("#camera-mjpeg-toggle-btn").count(), 0, "清除配置后空画面不渲染不可点的连接死按钮");
  assert.equal(await page.locator("#camera-mjpeg-save-btn").isDisabled(), true, "清除配置后保存按钮重新禁用");

  // 9i. 轻量化优化回归（#2 / #4 / #5 / #7）：裸 IPv4 预设、保存并连接、断流真实原因、辅助线/缩放与小智取消等待
  await page.locator("#camera-mjpeg-url").fill("192.168.1.77");
  await page.locator("#camera-mjpeg-preset-esp32-stream").click();
  assert.equal(await page.locator("#camera-mjpeg-url").inputValue(), "http://192.168.1.77:81/stream");
  const sessionsBeforeSaveConnect = mjpegServerState.sessionCalls.length;
  await page.locator("#camera-mjpeg-save-connect-btn").click();
  await page.locator("#camera-mjpeg-canvas").waitFor({ state: "visible", timeout: 5000 });
  assert.equal(mjpegServerState.sessionCalls.length, sessionsBeforeSaveConnect + 1, "保存并连接应一步完成保存与建连");

  // #7 辅助线循环与 1×～4× 缩放重置（仅显示层）
  await page.locator("#camera-overlay-btn").click();
  assert.equal(await page.locator("#camera-guide-overlay").getAttribute("data-mode"), "crosshair");
  await page.locator("#camera-overlay-btn").click();
  assert.equal(await page.locator("#camera-guide-overlay").getAttribute("data-mode"), "grid");
  await page.locator("#camera-overlay-btn").click();
  assert.equal(await page.locator("#camera-guide-overlay").count(), 0);
  await page.locator("#camera-zoom-in").click();
  assert.equal((await page.locator("#camera-zoom-reset").innerText()).trim(), "125%");
  await page.locator("#camera-zoom-reset").click();
  assert.equal((await page.locator("#camera-zoom-reset").innerText()).trim(), "100%");

  // #2 异常断流后从 /stop 读取真实 last_error 原因
  mjpegServerState.nextStopError = {
    code: "camera_timeout",
    message: "长时间未收到新画面，已自动断开局域网视频",
  };
  await page.evaluate(() => window.__MJPEG_MOCK__.closeActiveStreams());
  await page.waitForFunction(
    () => (document.querySelector("#camera-error-box")?.textContent || "").includes("长时间未收到新画面"),
    null,
    { timeout: 5000 },
  );

  // #2 回归：开着自动重连遇不可重连 last_error（camera_tls_untrusted）不得自动重连
  await page.locator("#camera-mjpeg-auto-reconnect").check();
  await page.locator("#camera-mjpeg-toggle-btn").click();
  await page.locator("#camera-mjpeg-canvas").waitFor({ state: "visible", timeout: 5000 });
  const sessionsBeforeTlsErr = mjpegServerState.sessionCalls.length;
  mjpegServerState.nextStopError = {
    code: "camera_tls_untrusted",
    message: "摄像头 HTTPS 证书不受本机信任",
  };
  await page.evaluate(() => window.__MJPEG_MOCK__.closeActiveStreams());
  await page.waitForFunction(
    () => (document.querySelector("#camera-error-box")?.textContent || "").includes("证书不受本机信任"),
    null,
    { timeout: 5000 },
  );
  await page.clock.fastForward(2_300);
  await flushUi();
  assert.equal(mjpegServerState.sessionCalls.length, sessionsBeforeTlsErr, "不可重连 last_error 禁止自动重连");
  assert.doesNotMatch((await page.locator("#camera-mjpeg-status-pill").innerText()).trim(), /等待重连/);

  // #2 回归（R1 Important）：确认已进入 onClose 等待 /stop 窗口后，再收进托盘绝不得自动重连
  await page.locator("#camera-mjpeg-toggle-btn").click();
  await page.locator("#camera-mjpeg-canvas").waitFor({ state: "visible", timeout: 5000 });
  const sessionsBeforeTrayRace2 = mjpegServerState.sessionCalls.length;
  const stopsBeforeTrayRace2 = mjpegServerState.stopCalls.length;
  mjpegServerState.holdNextStop = true;
  await page.evaluate(() => window.__MJPEG_MOCK__.closeActiveStreams());
  // 必须先等 /stop 请求到达且 UI 进入「连接已中断」，确保确实命中 awaitingStopCloseRef 窗口
  await waitUntil(() => mjpegServerState.stopCalls.length > stopsBeforeTrayRace2 && Boolean(mjpegServerState.releaseHeldStop), 3000);
  assert.equal(
    (await page.locator("#camera-mjpeg-status-pill").innerText()).trim(),
    "连接已中断",
    "发托盘事件前必须确实处于 onClose 等待 /stop 的 interrupted 窗口",
  );
  await page.evaluate(() => window.__EMIT_TAURI_EVENT__("moss:window-hidden"));
  await page.locator("#camera-mjpeg-notice").waitFor({ state: "visible", timeout: 5000 });
  assert.match(await page.locator("#camera-mjpeg-notice").innerText(), /系统托盘/);
  const stopDone = page.waitForResponse(
    (res) => new URL(res.url()).pathname === "/api/camera/mjpeg/stop" && res.request().method() === "POST",
    { timeout: 5000 },
  );
  mjpegServerState.releaseHeldStop?.();
  await stopDone;
  await flushUi();
  await page.clock.fastForward(2_500);
  await flushUi();
  await new Promise((resolve) => setTimeout(resolve, 300));
  assert.equal(
    mjpegServerState.sessionCalls.length,
    sessionsBeforeTrayRace2,
    "onClose 等待 /stop 期间收进托盘绝不得触发自动重连",
  );
  await page.locator("#camera-mjpeg-auto-reconnect").uncheck();

  // #5 小智等待抓拍期间主按钮变为可点的「取消等待」，点击后清空票据回到「抓拍」
  await page.locator("#camera-source-xiaozhi").click();
  await page.locator("#camera-capture-btn").waitFor({ state: "visible", timeout: 5000 });
  await page.evaluate(() => {
    window.__CAM_STATE__.pending = true;
    window.__CAM_STATE__.frame = null;
  });
  await page.clock.fastForward(1_600);
  await page.waitForFunction(
    () => (document.querySelector("#camera-capture-btn")?.textContent || "").includes("取消等待"),
    null,
    { timeout: 5000 },
  );
  assert.equal(await page.locator("#camera-capture-btn").isDisabled(), false, "等待回传期间主按钮应可点击取消");
  const clearBeforeCancel = await page.evaluate(() => window.__CAM_STATE__.clearCount);
  await page.locator("#camera-capture-btn").click();
  await page.waitForFunction(
    () => (document.querySelector("#camera-capture-btn")?.textContent || "").includes("抓拍"),
    null,
    { timeout: 5000 },
  );
  assert.equal(
    await page.evaluate(() => window.__CAM_STATE__.clearCount),
    clearBeforeCancel + 1,
    "取消等待必须调用 clear_camera_frame 清除后端票据",
  );

  // =========================================================================
  // Phase 2：已配对远程/手机端只读观看模式端到端验证
  // =========================================================================
  const remoteContext = await newContext({
    viewport: { width: 430, height: 860 },
  });
  const remotePage = await remoteContext.newPage();
  const remoteErrors = [];
  remotePage.on("pageerror", (err) => remoteErrors.push(err.message));

  await remotePage.addInitScript(({ remoteOrigin }) => {
    localStorage.setItem("moss.remoteHost", remoteOrigin);
    // 回归 M4：使用真实配对令牌存储键 laserLab.authToken（而非错误键名 laser_lan_token）
    localStorage.setItem("laserLab.authToken", "paired-phone-token");
    window.__TAURI__ = {
      core: {
        invoke: async (cmd) => {
          if (cmd === "get_backend_origin") return remoteOrigin;
          if (cmd === "get_desktop_session") return null;
          return {};
        },
      },
    };
    window.__REMOTE_MJPEG__ = {
      shareEnabled: false,
      calls: [],
      authHeaders: [],
      desktopSessionHeaders: [],
    };
    const makeTinyJpeg = async () => {
      const c = document.createElement("canvas");
      c.width = 160;
      c.height = 120;
      const ctx = c.getContext("2d");
      ctx.fillStyle = "#22cc66";
      ctx.fillRect(0, 0, 160, 120);
      const b = await new Promise((r) => c.toBlob(r, "image/jpeg", 0.9));
      const bytes = new Uint8Array(await b.arrayBuffer());
      const out = new Uint8Array(4 + bytes.length);
      out[0] = (bytes.length >>> 24) & 0xff;
      out[1] = (bytes.length >>> 16) & 0xff;
      out[2] = (bytes.length >>> 8) & 0xff;
      out[3] = bytes.length & 0xff;
      out.set(bytes, 4);
      return out;
    };
    const origFetch = window.fetch.bind(window);
    window.fetch = async (input, init = {}) => {
      const urlStr = typeof input === "string" ? input : input?.url || "";
      let pathname = "";
      try {
        pathname = new URL(urlStr, window.location.origin).pathname;
      } catch {
        pathname = "";
      }
      if (pathname.startsWith("/api/camera/mjpeg/")) {
        const hdrs = new Headers(init?.headers || {});
        window.__REMOTE_MJPEG__.calls.push(`${String(init?.method || "GET").toUpperCase()} ${pathname}`);
        window.__REMOTE_MJPEG__.authHeaders.push(hdrs.get("authorization") || "");
        window.__REMOTE_MJPEG__.desktopSessionHeaders.push(hdrs.get("x-moss-desktop-session") || "");
      }
      if (pathname === "/api/camera/mjpeg/stream") {
        const hdrs = new Headers(init?.headers || {});
        if (hdrs.get("authorization") !== "Bearer paired-phone-token") {
          return new Response(
            JSON.stringify({ success: false, result: "Bearer 鉴权失败" }),
            { status: 401, headers: { "Content-Type": "application/json" } },
          );
        }
        if (!window.__REMOTE_MJPEG__.shareEnabled) {
          return new Response(
            JSON.stringify({
              success: false,
              result: "电脑端未开启「本次允许已配对手机观看」",
              detail: { error_code: "camera_sharing_disabled" },
            }),
            { status: 403, headers: { "Content-Type": "application/json" } },
          );
        }
        const packet = await makeTinyJpeg();
        const signal = init?.signal;
        let timer = null;
        const body = new ReadableStream({
          start(controller) {
            controller.enqueue(packet);
            timer = setInterval(() => {
              if (signal?.aborted) {
                clearInterval(timer);
                return;
              }
              try {
                controller.enqueue(packet);
              } catch {
                clearInterval(timer);
              }
            }, 120);
            signal?.addEventListener("abort", () => {
              clearInterval(timer);
              try {
                controller.close();
              } catch {
                // ignore
              }
            }, { once: true });
          },
          cancel() {
            clearInterval(timer);
          },
        });
        return new Response(body, {
          status: 200,
          headers: { "Content-Type": "application/octet-stream", "Cache-Control": "no-store" },
        });
      }
      return origFetch(input, init);
    };
  }, { remoteOrigin: "http://moss.lan:9666" });

  await remoteContext.route("**/*", async (route) => {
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

  await remotePage.goto(`${local}device/camera`, { waitUntil: "domcontentloaded" });
  await remotePage.locator("#camera-mjpeg-remote-card").waitFor({ state: "visible", timeout: 8000 });
  assert.equal(await remotePage.locator("#camera-source-tabs").count(), 0, "远程手机端只保留分享观看单源，不显示切源标签");
  assert.equal(await remotePage.locator("#camera-mjpeg-url").count(), 0, "远程手机端绝不显示摄像头地址输入框");
  assert.equal(await remotePage.locator("#camera-mjpeg-auth-toggle").count(), 0, "远程手机端绝不显示凭据入口");
  assert.deepEqual(
    await remotePage.evaluate(() => window.__REMOTE_MJPEG__.calls),
    [],
    "远程端进入页面绝不请求配置或自动拉流",
  );

  // 未开启分享 -> 清晰提示 403
  await remotePage.locator("#camera-mjpeg-toggle-btn").click();
  await remotePage.locator("#camera-error-box").waitFor({ state: "visible", timeout: 5000 });
  assert.match(await remotePage.locator("#camera-error-box").innerText(), /未开启/);

  // 电脑端开启分享后 -> 点击观看分享成功渲染画面，且全程只调用 GET /stream
  await remotePage.evaluate(() => {
    window.__REMOTE_MJPEG__.shareEnabled = true;
  });
  await remotePage.locator("#camera-mjpeg-toggle-btn").click();
  await remotePage.locator("#camera-mjpeg-canvas").waitFor({ state: "visible", timeout: 5000 });
  assert.equal((await remotePage.locator("#camera-resolution").innerText()).trim(), "160 × 120");
  assert.equal((await remotePage.locator("#camera-source-pill").innerText()).trim(), "电脑分享画面");
  const remoteMeta = await remotePage.evaluate(() => ({
    calls: [...window.__REMOTE_MJPEG__.calls],
    authHeaders: [...window.__REMOTE_MJPEG__.authHeaders],
    desktopSessionHeaders: [...window.__REMOTE_MJPEG__.desktopSessionHeaders],
  }));
  assert.ok(remoteMeta.calls.every((c) => c === "GET /api/camera/mjpeg/stream"), `远程端只允许 GET /stream，实际：${remoteMeta.calls}`);
  assert.ok(
    remoteMeta.authHeaders.every((h) => h === "Bearer paired-phone-token"),
    `回归 M4：远程手机端必须真实携带 Bearer 配对令牌，实际：${JSON.stringify(remoteMeta.authHeaders)}`,
  );
  assert.ok(
    remoteMeta.desktopSessionHeaders.every((h) => h === ""),
    `回归 M4：远程手机端不得携带桌面会话头，实际：${JSON.stringify(remoteMeta.desktopSessionHeaders)}`,
  );
  await remotePage.locator("#camera-mjpeg-toggle-btn").click();
  assert.equal(await remotePage.locator("#camera-mjpeg-canvas").isVisible(), false);

  // 回归 M4：清除配对令牌后点击观看必须收到 401 鉴权失败
  await remotePage.evaluate(() => localStorage.removeItem("laserLab.authToken"));
  await remotePage.locator("#camera-mjpeg-toggle-btn").click();
  await remotePage.locator("#camera-error-box").waitFor({ state: "visible", timeout: 5000 });
  assert.match(await remotePage.locator("#camera-error-box").innerText(), /Bearer 鉴权失败/);
  assert.deepEqual(remoteErrors, [], "远程观看端不应产生前端异常");
  await remoteContext.close();

  assert.deepEqual(errors, [], "摄像头页不应产生前端异常");
  console.log("CAMERA_BROWSER_TEST=PASS");
  await context.close();
} finally {
  await close();
}
