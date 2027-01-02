import test from "node:test";
import assert from "node:assert/strict";
import {
  CAMERA_SOURCE_MJPEG,
  CAMERA_SOURCE_USB,
  CAMERA_SOURCE_XIAOZHI,
  MJPEG_ALLOWED_PATHS,
  MJPEG_ALLOWED_PORTS,
  MJPEG_QUICK_PRESETS,
  applyMjpegQuickPreset,
  availableCameraSources,
  cameraDevicesView,
  cameraDownloadFilename,
  cameraEffectiveCaptureState,
  cameraFrameSourceView,
  cameraPageAvailable,
  cameraTransformValue,
  createBinaryJpegFrameReader,
  dataUrlToBlob,
  isPngBytes,
  mjpegCapabilitiesView,
  mjpegErrorText,
  normalizeSourceViewPrefs,
  normalizeUsbCameraPrefs,
  normalizeVideoInputDevices,
  parseBinaryJpegFrames,
  resolveInitialCameraSource,
  resolveUsbVideoConstraints,
  shouldAutoCaptureNext,
  usbCameraErrorText,
  usbCameraSupportView,
} from "../src/features/camera/cameraState.js";
import { orientPixelCoords } from "../src/features/camera/cameraFrame.js";
import { isReadOnlyReferenceClient } from "../src/shared/api/authSession.js";

test("cameraDevicesView 按在线与拍照能力排序，并跳过未允许设备", () => {
  const view = cameraDevicesView({
    running: true,
    mode: "chat",
    http_port: 8003,
    ws_port: 8000,
    devices: [
      { device_id: "pending-01", status: "pending", name: "新设备" },
      { device_id: "revoked-01", status: "revoked", name: "已撤销设备" },
      { device_id: "offline-01", status: "allowed", name: "卧室小智", last_seen_at: 100 },
      { device_id: "no-cam-01", status: "allowed", name: "纯语音小智", last_seen_at: 200 },
      { device_id: "cam-01", status: "allowed", name: "实战派S3", model: "lichuang-dev", last_seen_at: 150 },
    ],
    sessions: [
      {
        device_id: "no-cam-01",
        ip: "192.168.1.21",
        state: "idle",
        device_tools: ["self.get_device_status"],
      },
      {
        device_id: "cam-01",
        ip: "192.168.1.22",
        state: "idle",
        device_tools: ["self.get_device_status", "self.camera.take_photo"],
      },
    ],
  });

  assert.equal(view.running, true);
  assert.equal(view.pendingCount, 1);
  assert.deepEqual(
    view.devices.map((d) => d.deviceId),
    ["cam-01", "no-cam-01", "offline-01"],
  );
  assert.equal(view.defaultDeviceId, "cam-01");
  assert.equal(view.devices[0].canCapture, true);
  assert.equal(view.devices[1].canCapture, false);
  assert.match(view.devices[1].disabledReason, /不支持拍照/);
  assert.doesNotMatch(view.devices[1].disabledReason, /self\.camera\.take_photo/, "界面错误提示不得裸露内部工具名");
  assert.equal(view.devices[2].canCapture, false);
  assert.equal(view.devices[2].hasCameraTool, null, "离线小智不应误报为不支持拍照");
  assert.match(view.devices[2].disabledReason, /离线/);
});

test("shouldAutoCaptureNext 在等待回传或小智说话期间自动暂缓，空闲时恢复", () => {
  const camDevice = {
    deviceId: "cam-01",
    canCapture: true,
    sessionState: "idle",
    disabledReason: "",
  };

  assert.deepEqual(
    shouldAutoCaptureNext({
      autoEnabled: false,
      device: camDevice,
      frameView: { online: true, pending: false, session_state: "idle" },
    }),
    { allow: false, pausedReason: "" },
  );

  assert.deepEqual(
    shouldAutoCaptureNext({
      autoEnabled: true,
      device: camDevice,
      frameView: { online: true, pending: false, session_state: "idle" },
    }),
    { allow: true, pausedReason: "" },
  );

  const pendingGate = shouldAutoCaptureNext({
    autoEnabled: true,
    device: camDevice,
    frameView: { online: true, pending: true, session_state: "idle" },
  });
  assert.equal(pendingGate.allow, false);
  assert.match(pendingGate.pausedReason, /上一帧/);

  for (const busyState of ["listening", "thinking", "speaking"]) {
    const busyGate = shouldAutoCaptureNext({
      autoEnabled: true,
      device: camDevice,
      frameView: { online: true, pending: false, session_state: busyState },
    });
    assert.equal(busyGate.allow, false, `${busyState} 期间必须让路`);
    assert.match(busyGate.pausedReason, /自动刷新已暂缓/);
  }

  const errGate = shouldAutoCaptureNext({
    autoEnabled: true,
    device: camDevice,
    frameView: { online: true, pending: false, last_error: "等待设备回传画面超时", session_state: "idle" },
  });
  assert.equal(errGate.allow, false, "最近抓拍报错时必须暂停自动刷新，禁止死循环重试");
  assert.match(errGate.pausedReason, /暂停/);
});

test("cameraTransformValue 与 cameraFrameSourceView 输出准确", () => {
  assert.equal(cameraTransformValue({ mirror: false, flip180: false }), "");
  assert.equal(cameraTransformValue({ mirror: true, flip180: false }), "scaleX(-1)");
  assert.equal(cameraTransformValue({ mirror: false, flip180: true }), "rotate(180deg)");
  assert.equal(cameraTransformValue({ mirror: true, flip180: true }), "scaleX(-1) rotate(180deg)");

  assert.deepEqual(cameraFrameSourceView(null), { label: "暂无画面", tone: "off" });
  assert.deepEqual(cameraFrameSourceView({ source: "preview" }), { label: "桌面抓拍", tone: "ok" });
  assert.deepEqual(cameraFrameSourceView({ source: "voice" }), { label: "语音拍照问答", tone: "info" });
});

test("连续刷新按到达时间估算帧率，不足两张不显示（2026-11-09）", async () => {
  const { cameraFpsView, CAMERA_AUTO_GAP_MS, CAMERA_AUTO_INTERVAL_MS, CAMERA_FRAME_POLL_MS } = await import("../src/features/camera/cameraState.js");
  assert.equal(cameraFpsView([]), null);
  assert.equal(cameraFpsView([1000]), null);
  assert.equal(cameraFpsView([1000, 1000]), null);
  assert.equal(cameraFpsView([0, 500, 1000, 1500]).text, "约 2.0 帧/秒");
  assert.equal(cameraFpsView([0, 2500, 5000]).text, "约 2.5 秒一张");
  // 只看最近 6 张：早先慢的不拖低现在的帧率
  assert.equal(cameraFpsView([0, 10_000, 10_500, 11_000, 11_500, 12_000, 12_500]).text, "约 2.0 帧/秒");
  assert.ok(CAMERA_AUTO_INTERVAL_MS < 1600 && CAMERA_FRAME_POLL_MS < 320, "比原先 1.6 秒一张、0.32 秒取一次更勤");
  assert.ok(CAMERA_AUTO_GAP_MS >= 100, "上一张回来后仍留空档，不叠发");
});

test("能力同步自愈、空工具清单禁拍、frameMeta 实时状态同步与官方链路阻断（2026-12-15）", () => {
  // 1. device_tools_ready=false 时保留手动抓拍以触发后端重拉 tools/list 自愈，不永久锁死
  const syncing = cameraDevicesView({
    running: true,
    mode: "chat",
    link_mode: "builtin",
    devices: [{ device_id: "sync-01", status: "allowed", name: "同步中小智" }],
    sessions: [{ device_id: "sync-01", state: "idle", device_mcp_enabled: true, device_tools_ready: false, device_tools: [] }],
  });
  assert.equal(syncing.devices[0].hasCameraTool, null);
  assert.equal(syncing.devices[0].canCapture, true, "能力同步中允许手动抓拍以触发后端 tools/list 自愈");

  // 2. device_tools_ready=true 且设备工具清单为空时必须识别为不支持拍照并禁用
  const noTools = cameraDevicesView({
    running: true,
    mode: "chat",
    link_mode: "builtin",
    devices: [{ device_id: "empty-01", status: "allowed", name: "无工具小智" }],
    sessions: [{ device_id: "empty-01", state: "idle", device_mcp_enabled: true, device_tools_ready: true, device_tools: [] }],
  });
  assert.equal(noTools.devices[0].hasCameraTool, false);
  assert.equal(noTools.devices[0].canCapture, false);

  // 3. frameMeta 率先报离线立即禁用，不等 4 秒 builtinStatus 轮询
  const readyDev = {
    deviceId: "cam-01",
    online: true,
    canCapture: true,
    hasCameraTool: true,
    mcpSupported: true,
    sessionState: "idle",
    disabledReason: "",
  };
  const dropped = cameraEffectiveCaptureState({
    linkMode: "builtin",
    running: true,
    device: readyDev,
    frameView: { running: true, online: false, has_camera_tool: true, session_state: null },
  });
  assert.equal(dropped.online, false);
  assert.equal(dropped.canCapture, false, "frameMeta 发现离线后必须立即禁用抓拍，不等 4 秒状态轮询");
  assert.match(dropped.disabledReason, /离线/);

  // 4. 设备刚重连时 builtinStatus 仍滞后显示离线，frameMeta 率先报在线且按钮与自动刷新共用 captureState
  const staleOfflineDev = {
    deviceId: "cam-01",
    online: false,
    canCapture: false,
    hasCameraTool: false,
    mcpSupported: false,
    sessionState: null,
    disabledReason: "设备当前离线",
  };
  const reconnectedFrame = { running: true, online: true, has_camera_tool: null, pending: false, session_state: "idle" };
  const reconnected = cameraEffectiveCaptureState({
    linkMode: "builtin",
    running: true,
    device: staleOfflineDev,
    frameView: reconnectedFrame,
  });
  assert.equal(reconnected.online, true);
  assert.equal(reconnected.canCapture, true, "设备重连且工具同步中不应被旧离线快照里的 mcpSupported=false 误伤");
  assert.deepEqual(
    shouldAutoCaptureNext({
      autoEnabled: true,
      device: staleOfflineDev,
      frameView: reconnectedFrame,
      captureState: reconnected,
    }),
    { allow: true, pausedReason: "" },
  );

  // 5. 官方小智链路始终阻断抓拍
  const official = cameraEffectiveCaptureState({
    linkMode: "official",
    running: false,
    device: readyDev,
    frameView: null,
  });
  assert.equal(official.canCapture, false);
  assert.match(official.disabledReason, /官方小智/);

  // 6. 文件名清理含控制字符，且按实际导出 MIME 决定扩展名
  assert.match(
    cameraDownloadFilename({ mime: "image/webp", captured_at: 1790000123 }, "桌边/\u0007小智:S3\n", "image/png"),
    /^moss-camera-桌边-小智-S3-\d{8}-\d{6}\.png$/,
  );
  assert.match(
    cameraDownloadFilename({ mime: "image/jpeg", captured_at: 1790000123 }, ""),
    /^moss-camera-\d{8}-\d{6}\.jpg$/,
  );
});

test("dataUrlToBlob 纯本地解码 base64 与非 base64 data URL，不依赖 fetch（2026-12-15）", async () => {
  const b64Blob = dataUrlToBlob("data:image/png;base64,iVBORw0KGgo=");
  assert.equal(b64Blob.type, "image/png");
  assert.deepEqual(Array.from(new Uint8Array(await b64Blob.arrayBuffer())), [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

  const rawBlob = dataUrlToBlob("data:image/svg+xml;charset=utf-8,%3Csvg%2F%3E");
  assert.equal(rawBlob.type, "image/svg+xml");
  assert.equal(await rawBlob.text(), "<svg/>");

  assert.throws(() => dataUrlToBlob("https://example.com/a.jpg"), /无效的图片数据格式/);
});

test("本机 USB 摄像头可用性矩阵、初始来源解析、设备清洗与错误映射（2026-12-16 Phase 1）", () => {
  assert.deepEqual(
    usbCameraSupportView({ remote: false, isAndroid: false, isSecureContext: true, hasMediaDevices: true }),
    { supported: true, reason: "" },
  );
  assert.equal(
    usbCameraSupportView({ remote: false, isAndroid: true, isSecureContext: true, hasMediaDevices: true }).supported,
    false,
  );
  assert.equal(
    usbCameraSupportView({ remote: true, isAndroid: false, isSecureContext: true, hasMediaDevices: true }).supported,
    false,
  );
  assert.equal(
    usbCameraSupportView({ remote: false, isAndroid: false, isSecureContext: false, hasMediaDevices: true }).supported,
    false,
  );
  assert.equal(
    usbCameraSupportView({ remote: false, isAndroid: false, isSecureContext: true, hasMediaDevices: false }).supported,
    false,
  );

  assert.equal(cameraPageAvailable({ desktop: true, remote: false, isAndroid: false, isSecureContext: false, hasMediaDevices: false }), true);
  assert.equal(cameraPageAvailable({ desktop: false, remote: false, isAndroid: false, isSecureContext: true, hasMediaDevices: true }), true);
  // Phase 2：已配对远程/局域网端开放 /camera（只读观看电脑分享的局域网视频），但仍禁止本机 USB 采集；独立 Android 继续隐藏
  assert.equal(cameraPageAvailable({ desktop: false, remote: true, isAndroid: false, isSecureContext: true, hasMediaDevices: true }), true);
  assert.equal(cameraPageAvailable({ desktop: false, remote: true, isAndroid: true, isSecureContext: false, hasMediaDevices: false }), true);
  assert.equal(cameraPageAvailable({ desktop: false, remote: false, isAndroid: true, isSecureContext: true, hasMediaDevices: true }), false);
  // HTTPS 局域网/非回环浏览器经 isReadOnlyReferenceClient() 识别为远程只读端：禁止本机 USB 采集，可进入远程观看页
  const lanHttpsWin = { location: { protocol: "https:", hostname: "moss.lan" } };
  const lanIpHttpsWin = { location: { protocol: "https:", hostname: "192.168.31.10" } };
  const localLoopbackWin = { location: { protocol: "http:", hostname: "127.0.0.1" } };
  const tauriWin = { location: { protocol: "tauri:", hostname: "localhost" } };
  assert.equal(
    usbCameraSupportView({ remote: isReadOnlyReferenceClient(lanHttpsWin), isAndroid: false, isSecureContext: true, hasMediaDevices: true }).supported,
    false,
  );
  assert.equal(
    usbCameraSupportView({ remote: isReadOnlyReferenceClient(lanIpHttpsWin), isAndroid: false, isSecureContext: true, hasMediaDevices: true }).supported,
    false,
  );
  assert.equal(
    cameraPageAvailable({ desktop: false, remote: isReadOnlyReferenceClient(lanHttpsWin), isAndroid: false, isSecureContext: true, hasMediaDevices: true }),
    true,
  );
  assert.equal(
    cameraPageAvailable({ desktop: false, remote: isReadOnlyReferenceClient(lanIpHttpsWin), isAndroid: false, isSecureContext: true, hasMediaDevices: true }),
    true,
  );
  assert.equal(
    cameraPageAvailable({ desktop: false, remote: isReadOnlyReferenceClient(localLoopbackWin), isAndroid: false, isSecureContext: true, hasMediaDevices: true }),
    true,
  );
  assert.equal(
    cameraPageAvailable({ desktop: false, remote: isReadOnlyReferenceClient(tauriWin), isAndroid: false, isSecureContext: true, hasMediaDevices: true }),
    true,
  );

  assert.equal(resolveInitialCameraSource({ savedSource: "", hasXiaozhi: true, usbSupported: true }), CAMERA_SOURCE_USB);
  assert.equal(resolveInitialCameraSource({ savedSource: CAMERA_SOURCE_XIAOZHI, hasXiaozhi: true, usbSupported: true }), CAMERA_SOURCE_XIAOZHI);
  assert.equal(resolveInitialCameraSource({ savedSource: CAMERA_SOURCE_XIAOZHI, hasXiaozhi: false, usbSupported: true }), CAMERA_SOURCE_USB);
  assert.equal(resolveInitialCameraSource({ savedSource: "", hasXiaozhi: true, usbSupported: false }), CAMERA_SOURCE_XIAOZHI);

  assert.deepEqual(
    normalizeVideoInputDevices([
      { kind: "audioinput", deviceId: "mic-1", label: "麦克风" },
      { kind: "videoinput", deviceId: "cam-1", label: "USB 台面镜头" },
      { kind: "videoinput", deviceId: "cam-1", label: "重复项" },
      { kind: "videoinput", deviceId: "cam-2", label: "" },
      { kind: "videoinput", deviceId: "   ", label: "空ID" },
    ]),
    [
      { deviceId: "cam-1", label: "USB 台面镜头" },
      { deviceId: "cam-2", label: "本机摄像头 2" },
    ],
  );

  assert.match(usbCameraErrorText({ name: "NotAllowedError" }), /权限被拒绝/);
  assert.match(usbCameraErrorText({ name: "NotFoundError" }), /未检测到/);
  assert.match(usbCameraErrorText({ name: "NotReadableError" }), /被其他软件占用/);
  assert.match(usbCameraErrorText({ name: "OverconstrainedError", constraint: "deviceId" }), /所选摄像头已断开/);
  assert.match(usbCameraErrorText({ name: "OverconstrainedError", constraint: "frameRate" }), /不支持当前视频参数/);
  assert.match(usbCameraErrorText({ name: "AbortError" }), /被中断/);

  assert.equal(isPngBytes(new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00])), true);
  assert.equal(isPngBytes(new Uint8Array([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46])), false);
  assert.equal(isPngBytes(new Uint8Array([0x89, 0x50])), false);
});

test("orientPixelCoords 四种镜像/180°组合映射准确（2026-12-16 Phase 1）", () => {
  assert.deepEqual(orientPixelCoords(0, 0, 10, 8, { mirror: false, flip180: false }), { x: 0, y: 0 });
  assert.deepEqual(orientPixelCoords(0, 0, 10, 8, { mirror: true, flip180: false }), { x: 9, y: 0 });
  assert.deepEqual(orientPixelCoords(0, 0, 10, 8, { mirror: false, flip180: true }), { x: 9, y: 7 });
  assert.deepEqual(orientPixelCoords(0, 0, 10, 8, { mirror: true, flip180: true }), { x: 0, y: 7 });
});

test("局域网 MJPEG 能力矩阵、三视频源选择、二进制分帧与错误映射（2026-12-16 Phase 2）", () => {
  assert.deepEqual(mjpegCapabilitiesView({ desktop: true, remote: false }), {
    available: true,
    canConfigure: true,
    canWatchShare: false,
  });
  assert.deepEqual(mjpegCapabilitiesView({ desktop: false, remote: true }), {
    available: true,
    canConfigure: false,
    canWatchShare: true,
  });
  assert.deepEqual(mjpegCapabilitiesView({ desktop: false, remote: false }), {
    available: false,
    canConfigure: false,
    canWatchShare: false,
  });

  assert.deepEqual(
    availableCameraSources({ usbSupported: true, mjpegAvailable: true, hasXiaozhi: true }),
    [CAMERA_SOURCE_USB, CAMERA_SOURCE_MJPEG, CAMERA_SOURCE_XIAOZHI],
  );
  assert.deepEqual(
    availableCameraSources({ usbSupported: false, mjpegAvailable: true, hasXiaozhi: false }),
    [CAMERA_SOURCE_MJPEG],
  );
  assert.equal(
    resolveInitialCameraSource({ savedSource: CAMERA_SOURCE_MJPEG, hasXiaozhi: true, usbSupported: true, mjpegAvailable: true }),
    CAMERA_SOURCE_MJPEG,
  );
  assert.equal(
    resolveInitialCameraSource({ savedSource: CAMERA_SOURCE_USB, hasXiaozhi: false, usbSupported: false, mjpegAvailable: true }),
    CAMERA_SOURCE_MJPEG,
  );

  // 二进制分帧：半包拼接 + 连续多帧 + 异常长度拦截
  const f1 = new Uint8Array([0xff, 0xd8, 0x01, 0x02, 0xff, 0xd9]);
  const f2 = new Uint8Array([0xff, 0xd8, 0xaa, 0xff, 0xd9]);
  const pack = (arr) => {
    const out = new Uint8Array(4 + arr.length);
    out[0] = (arr.length >>> 24) & 0xff;
    out[1] = (arr.length >>> 16) & 0xff;
    out[2] = (arr.length >>> 8) & 0xff;
    out[3] = arr.length & 0xff;
    out.set(arr, 4);
    return out;
  };
  const combined = new Uint8Array([...pack(f1), ...pack(f2)]);
  const splitAt = 7; // 落在第 1 帧中间
  const part1 = parseBinaryJpegFrames(combined.slice(0, splitAt));
  assert.equal(part1.frames.length, 0);
  assert.equal(part1.remainder.length, splitAt);
  const part2 = parseBinaryJpegFrames(new Uint8Array([...part1.remainder, ...combined.slice(splitAt)]));
  assert.equal(part2.frames.length, 2);
  assert.deepEqual(Array.from(part2.frames[0]), Array.from(f1));
  assert.deepEqual(Array.from(part2.frames[1]), Array.from(f2));
  assert.equal(part2.remainder.length, 0);

  assert.throws(() => parseBinaryJpegFrames(new Uint8Array([0, 0, 0, 0])), /帧长度异常/);
  assert.throws(() => parseBinaryJpegFrames(new Uint8Array([0x01, 0x00, 0x00, 0x00]), 1024), /帧长度异常/);

  // R1 Important #2：两帧合法 1.2 MiB JPEG 经 TCP 合包超过 2 MiB 时必须完整拆出两帧而不误报错
  const bigLen = 1_200_000;
  const bigFrame = new Uint8Array(bigLen);
  bigFrame[0] = 0xff;
  bigFrame[1] = 0xd8;
  bigFrame[bigLen - 2] = 0xff;
  bigFrame[bigLen - 1] = 0xd9;
  const coalesced = new Uint8Array([...pack(bigFrame), ...pack(bigFrame)]);
  assert.ok(coalesced.length > 2 * 1024 * 1024);
  const parsedCoalesced = parseBinaryJpegFrames(coalesced);
  assert.equal(parsedCoalesced.frames.length, 2);
  assert.equal(parsedCoalesced.frames[0].length, bigLen);
  assert.equal(parsedCoalesced.frames[1].length, bigLen);
  assert.equal(parsedCoalesced.remainder.length, 0);

  assert.match(mjpegErrorText("camera_sharing_disabled"), /本次允许已配对手机观看/);
  assert.equal(mjpegErrorText("camera_busy", "自定义错误原文"), "自定义错误原文");
});

test("I8 增量二进制帧读取器在 1 KiB 小块下 O(n) 零二次方复制，且支持 USB 清晰度/帧率/分源翻转与局域网预设（2026-12-16）", () => {
  // 1) I8：1 MiB 帧按 1 KiB 切片喂入，统计 Uint8Array.prototype.set 累计复制字节必须为 O(n)（约 1 MiB，绝非 513 MiB）
  const frameLen = 1024 * 1024;
  const rawFrame = new Uint8Array(frameLen);
  rawFrame[0] = 0xff;
  rawFrame[1] = 0xd8;
  for (let i = 2; i < frameLen - 2; i += 1) rawFrame[i] = i & 0xff;
  rawFrame[frameLen - 2] = 0xff;
  rawFrame[frameLen - 1] = 0xd9;

  const wire = new Uint8Array(4 + frameLen);
  wire[0] = (frameLen >>> 24) & 0xff;
  wire[1] = (frameLen >>> 16) & 0xff;
  wire[2] = (frameLen >>> 8) & 0xff;
  wire[3] = frameLen & 0xff;
  wire.set(rawFrame, 4);

  const origSet = Uint8Array.prototype.set;
  let copiedBytes = 0;
  Uint8Array.prototype.set = function patchedSet(src, offset) {
    copiedBytes += src?.length || 0;
    return origSet.call(this, src, offset);
  };
  const frames = [];
  try {
    const reader = createBinaryJpegFrameReader();
    for (let off = 0; off < wire.length; off += 1024) {
      reader.push(wire.subarray(off, Math.min(wire.length, off + 1024)), (f) => frames.push(f));
    }
    assert.equal(reader.hasPartial(), false);
  } finally {
    Uint8Array.prototype.set = origSet;
  }
  assert.equal(frames.length, 1);
  assert.equal(frames[0].length, frameLen);
  assert.equal(frames[0][0], 0xff);
  assert.equal(frames[0][frameLen - 1], 0xd9);
  assert.ok(
    copiedBytes <= frameLen + 16,
    `1 MiB 帧小块解析累计复制应为 O(n)（<= 1 MiB），实际 ${copiedBytes}`,
  );

  // 2) USB 分辨率/帧率偏好与约束解析（默认 720p/30，用户选 1080p/15 生效，降级保留精确 deviceId）
  assert.deepEqual(normalizeUsbCameraPrefs(null), { deviceId: "", resolution: "720p", fps: 30 });
  assert.deepEqual(
    normalizeUsbCameraPrefs({ deviceId: "cam-usb-2", resolution: "1080p", fps: 15 }),
    { deviceId: "cam-usb-2", resolution: "1080p", fps: 15 },
  );
  assert.deepEqual(
    resolveUsbVideoConstraints({ deviceId: "cam-usb-2", resolution: "1080p", fps: 15, strict: true }),
    {
      audio: false,
      video: {
        width: { ideal: 1920 },
        height: { ideal: 1080 },
        frameRate: { ideal: 15, max: 15 },
        deviceId: { exact: "cam-usb-2" },
      },
    },
  );
  assert.deepEqual(
    resolveUsbVideoConstraints({ deviceId: "cam-usb-2", resolution: "1080p", fps: 15, strict: false }),
    {
      audio: false,
      video: { deviceId: { exact: "cam-usb-2" } },
    },
  );

  // 3) 分源镜像与 180° 翻转偏好独立且兼容旧版全局键迁移
  const migrated = normalizeSourceViewPrefs(null, { mirror: true, flip180: false });
  assert.deepEqual(migrated, {
    [CAMERA_SOURCE_USB]: { mirror: true, flip180: false },
    [CAMERA_SOURCE_MJPEG]: { mirror: true, flip180: false },
    [CAMERA_SOURCE_XIAOZHI]: { mirror: true, flip180: false },
  });
  const perSource = normalizeSourceViewPrefs(
    { usb: { mirror: true, flip180: true }, mjpeg: { mirror: false, flip180: false } },
    { mirror: false, flip180: true },
  );
  assert.deepEqual(perSource.usb, { mirror: true, flip180: true });
  assert.deepEqual(perSource.mjpeg, { mirror: false, flip180: false });
  assert.deepEqual(perSource.xiaozhi, { mirror: false, flip180: true });

  // 4) 局域网设备快捷预设与前端允许白名单保持一致，保留已填 IPv4 主机，空白时填安全占位符
  for (const preset of MJPEG_QUICK_PRESETS) {
    assert.ok(MJPEG_ALLOWED_PORTS.includes(preset.port), `预设端口应在白名单内：${preset.port}`);
    assert.ok(MJPEG_ALLOWED_PATHS.includes(preset.path), `预设路径应在白名单内：${preset.path}`);
  }
  const videofeedPreset = MJPEG_QUICK_PRESETS.find((p) => p.id === "ipwebcam-videofeed");
  const espPreset = MJPEG_QUICK_PRESETS.find((p) => p.id === "esp32-stream");
  assert.equal(applyMjpegQuickPreset("", espPreset), "http://<device-ip>:81/stream");
  assert.equal(
    applyMjpegQuickPreset("http://192.168.1.55:81/stream", videofeedPreset),
    "http://192.168.1.55:8080/videofeed",
  );
  assert.equal(applyMjpegQuickPreset("192.168.1.77", espPreset), "http://192.168.1.77:81/stream");
  assert.equal(
    applyMjpegQuickPreset("192.168.1.77:8080/video", espPreset),
    "http://192.168.1.77:81/stream",
  );
  assert.equal(applyMjpegQuickPreset("999.1.2.3", espPreset), "http://<device-ip>:81/stream");
  assert.match(mjpegErrorText("camera_timeout"), /ESP32-CAM/);
});
