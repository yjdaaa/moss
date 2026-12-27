/**
 * 「摄像头」标签页纯状态、设备能力、错误映射与轮询门禁计算（无 DOM 依赖，供单测直接验证）。
 *
 * 原则：
 * 1. 打开页面绝不自动开本机摄像头、也绝不自动触发小智硬件拍照，必须由用户主动点击开始/抓拍。
 * 2. 本机 USB 摄像头直接走 WebView `getUserMedia` 实时预览，独立于内置语音服务与官方小智链路。
 * 3. 小智自动刷新为串行节拍（上一帧未回传前绝不叠发第二帧），且设备处于拾音/思考/播报时自动让路。
 */

export { CAMERA_WINDOW_HIDDEN_EVENT } from "../../shared/lib/windowHidden.js";
export const CAMERA_SOURCE_USB = "usb";
export const CAMERA_SOURCE_MJPEG = "mjpeg";
export const CAMERA_SOURCE_XIAOZHI = "xiaozhi";
export const MJPEG_MAX_FRAME_BYTES = 2 * 1024 * 1024;
export const USB_CAMERA_PREFS_KEY = "moss_camera_usb_prefs_v1";
export const CAMERA_VIEW_PREFS_V2_KEY = "moss_camera_view_prefs_v2";

export const USB_RESOLUTION_PRESETS = [
  { id: "480p", label: "640 × 480（流畅）", width: 640, height: 480 },
  { id: "720p", label: "1280 × 720（标准）", width: 1280, height: 720 },
  { id: "1080p", label: "1920 × 1080（高清）", width: 1920, height: 1080 },
];
export const USB_FPS_PRESETS = [15, 30];
export const DEFAULT_USB_CAMERA_PREFS = Object.freeze({
  deviceId: "",
  resolution: "720p",
  fps: 30,
});

export const MJPEG_QUICK_PRESETS = [
  { id: "ipwebcam-video", label: "IP Webcam", port: 8080, path: "/video" },
  { id: "ipwebcam-videofeed", label: "IP Webcam 备用", port: 8080, path: "/videofeed" },
  { id: "esp32-stream", label: "ESP32-CAM", port: 81, path: "/stream" },
  { id: "ios-live", label: "iOS 推流", port: 8080, path: "/live" },
];

const USB_RESOLUTION_MAP = Object.fromEntries(USB_RESOLUTION_PRESETS.map((p) => [p.id, p]));

/** 归一化持久化的 USB 摄像头偏好（设备 ID、分辨率与帧率档位）。 */
export function normalizeUsbCameraPrefs(raw) {
  const obj = raw && typeof raw === "object" ? raw : {};
  const deviceId = typeof obj.deviceId === "string" && obj.deviceId.trim().length <= 256
    ? obj.deviceId.trim()
    : "";
  const resolution = typeof obj.resolution === "string" && USB_RESOLUTION_MAP[obj.resolution]
    ? obj.resolution
    : DEFAULT_USB_CAMERA_PREFS.resolution;
  const rawFps = Number(obj.fps);
  const fps = USB_FPS_PRESETS.includes(rawFps) ? rawFps : DEFAULT_USB_CAMERA_PREFS.fps;
  return { deviceId, resolution, fps };
}

/** 构造 `getUserMedia` 视频约束：分辨率/帧率用 `ideal` 兼容廉价镜头，指定设备始终用 `exact` 不静默切回内置镜头。 */
export function resolveUsbVideoConstraints({
  deviceId = "",
  resolution = DEFAULT_USB_CAMERA_PREFS.resolution,
  fps = DEFAULT_USB_CAMERA_PREFS.fps,
  strict = true,
} = {}) {
  const prefs = normalizeUsbCameraPrefs({ deviceId, resolution, fps });
  const preset = USB_RESOLUTION_MAP[prefs.resolution] || USB_RESOLUTION_MAP["720p"];
  const video = strict
    ? {
        width: { ideal: preset.width },
        height: { ideal: preset.height },
        frameRate: { ideal: prefs.fps, max: prefs.fps },
      }
    : {};
  if (prefs.deviceId) {
    video.deviceId = { exact: prefs.deviceId };
  }
  return {
    audio: false,
    video: Object.keys(video).length > 0 ? video : true,
  };
}

/** 按视频源归一化镜像与 180° 翻转偏好，向下兼容旧版单份全局偏好。 */
export function normalizeSourceViewPrefs(rawV2, legacyRaw = null) {
  const legacy = legacyRaw && typeof legacyRaw === "object"
    ? { mirror: Boolean(legacyRaw.mirror), flip180: Boolean(legacyRaw.flip180) }
    : { mirror: false, flip180: false };
  const map = rawV2 && typeof rawV2 === "object" ? rawV2 : {};
  const pick = (key) => {
    const item = map[key];
    if (item && typeof item === "object") {
      return { mirror: Boolean(item.mirror), flip180: Boolean(item.flip180) };
    }
    return { ...legacy };
  };
  return {
    [CAMERA_SOURCE_USB]: pick(CAMERA_SOURCE_USB),
    [CAMERA_SOURCE_MJPEG]: pick(CAMERA_SOURCE_MJPEG),
    [CAMERA_SOURCE_XIAOZHI]: pick(CAMERA_SOURCE_XIAOZHI),
  };
}

/** 套用常见局域网设备快捷预设：若当前输入含完整 URL 或裸 IPv4 / IPv4:port 则保留该主机，只替换端口与路径。 */
export function applyMjpegQuickPreset(currentUrl, preset) {
  if (!preset || !preset.path) return String(currentUrl || "");
  const trimmed = String(currentUrl || "").trim();
  const match = trimmed.match(/^(?:(https?):\/\/)?(\d{1,3}(?:\.\d{1,3}){3})(?::\d+)?(?:\/.*)?$/i);
  const validIpv4 = Boolean(match && match[2].split(".").every((part) => {
    const n = Number(part);
    return Number.isInteger(n) && n >= 0 && n <= 255;
  }));
  const host = validIpv4 ? match[2] : "<device-ip>";
  const scheme = validIpv4 && match[1] && preset.port !== 80 && preset.port !== 81 && preset.port !== 8080 && preset.port !== 8081
    ? match[1].toLowerCase()
    : "http";
  const defaultPort = scheme === "https" ? 443 : 80;
  const portPart = preset.port && preset.port !== defaultPort ? `:${preset.port}` : "";
  return `${scheme}://${host}${portPart}${preset.path}`;
}
export const MJPEG_ALLOWED_PORTS = [80, 81, 8080, 8081, 443, 8443];
export const MJPEG_ALLOWED_PATHS = ["/video", "/videofeed", "/stream", "/live", "/mjpeg", "/mjpeg/1", "/cam.mjpeg"];

// 2026-11-09 用户反馈“一卡一卡的”：官方小智固件只有拍照、没有视频流，连续刷新就是逐张抓拍。
// 原先固定 1.6 秒一张、0.32 秒取一次图，约 0.6 帧/秒；改为上一张回来后歇一小会儿就拍下一张（仍一次只拍一张），
// 等图时更勤地取，实际帧率由小智拍照 + 上传的耗时决定。
export const CAMERA_AUTO_INTERVAL_MS = 450;
/** 上一张回来后至少歇这么久再拍下一张，给小智留出处理语音与网络的空档。 */
export const CAMERA_AUTO_GAP_MS = 120;
export const CAMERA_STATUS_POLL_MS = 4000;
export const CAMERA_FRAME_POLL_MS = 150;
/** 估算帧率时取最近几张的到达时间。 */
export const CAMERA_FPS_WINDOW = 6;

const SESSION_PHASE_TEXT = {
  idle: "空闲待命",
  listening: "正在听你说话",
  thinking: "正在思考",
  speaking: "正在播报语音",
};

function parseJsonSafe(raw) {
  if (!raw || typeof raw !== "string") return null;
  try {
    return JSON.parse(raw);
  } catch {
    return null;
  }
}

/** 汇总内置语音服务下的摄像头设备列表与默认选中项。 */
export function cameraDevicesView(builtinStatus) {
  const running = Boolean(builtinStatus?.running);
  const mode = builtinStatus?.mode === "chat" ? "chat" : "echo";
  const linkMode = builtinStatus?.link_mode === "official" ? "official" : "builtin";
  const httpPort = Number(builtinStatus?.http_port) || 8003;
  const wsPort = Number(builtinStatus?.ws_port) || 8000;
  const otaUrl = builtinStatus?.ota_ip_url || builtinStatus?.ota_url || "";
  const rawDevices = Array.isArray(builtinStatus?.devices) ? builtinStatus.devices : [];
  const sessions = Array.isArray(builtinStatus?.sessions) ? builtinStatus.sessions : [];
  const sessionByDevice = new Map();
  for (const s of sessions) {
    if (s?.device_id) {
      sessionByDevice.set(s.device_id, s);
    }
  }

  let pendingCount = 0;
  const devices = [];
  for (const d of rawDevices) {
    if (!d?.device_id) continue;
    if (d.status === "pending") {
      pendingCount += 1;
      continue;
    }
    if (d.status !== "allowed") {
      continue;
    }
    const session = sessionByDevice.get(d.device_id) || null;
    const helloObj = parseJsonSafe(d.hello_json);
    const tools = Array.isArray(session?.device_tools) ? session.device_tools : [];
    const toolListReady = typeof session?.device_tools_ready === "boolean"
      ? session.device_tools_ready
      : tools.length > 0;
    const online = Boolean(session);
    const mcpSupported = online && (
      typeof session?.device_mcp_enabled === "boolean"
        ? session.device_mcp_enabled
        : (toolListReady || helloObj?.mcp !== false)
    );
    const hasCameraTool = !mcpSupported
      ? false
      : toolListReady
        ? tools.includes("self.camera.take_photo")
        : null;
    // 后端在 device_tools_ready=false（hasCameraTool===null）时允许手动抓拍并自动重发 tools/list 自愈（device.rs），
    // 因此仅在确认不支持拍照（hasCameraTool===false）或未开启远程控制时禁用抓拍
    const canCapture = Boolean(
      linkMode !== "official" && running && online && mcpSupported && hasCameraTool !== false,
    );
    let disabledReason = "";
    if (linkMode === "official") {
      disabledReason = "当前运行方式是官方小智，小智抓拍要切到“MOSS 内置服务”才能用";
    } else if (!running) {
      disabledReason = "内置语音服务未运行";
    } else if (!online) {
      disabledReason = "设备当前离线";
    } else if (!mcpSupported) {
      disabledReason = "设备固件未开启远程控制能力";
    } else if (hasCameraTool === false) {
      disabledReason = "该设备固件不支持拍照功能（未上报 self.camera.take_photo）";
    }
    const sessionState = session?.state || null;
    devices.push({
      deviceId: d.device_id,
      title: (d.name || "").trim() || d.device_id,
      model: d.model || "",
      firmware: d.firmware_version || "",
      ip: session?.ip || d.ip || "",
      online,
      sessionState,
      sessionStateLabel: sessionState ? SESSION_PHASE_TEXT[sessionState] || sessionState : "离线",
      mcpSupported,
      toolListReady,
      hasCameraTool,
      canCapture,
      disabledReason,
      lastSeenAt: Number(d.last_seen_at) || 0,
    });
  }

  devices.sort((a, b) => {
    if (a.canCapture !== b.canCapture) return a.canCapture ? -1 : 1;
    if ((a.hasCameraTool === true) !== (b.hasCameraTool === true)) return a.hasCameraTool === true ? -1 : 1;
    if (a.online !== b.online) return a.online ? -1 : 1;
    return b.lastSeenAt - a.lastSeenAt;
  });

  const defaultDevice =
    devices.find((d) => d.canCapture)
    || devices.find((d) => d.online)
    || devices[0]
    || null;

  return {
    running,
    mode,
    linkMode,
    httpPort,
    wsPort,
    otaUrl,
    pendingCount,
    devices,
    defaultDeviceId: defaultDevice ? defaultDevice.deviceId : "",
  };
}

/** 合并 4 秒设备列表与高频 frameMeta，立即反映设备断线、模式切换与拍照能力同步结果。 */
export function cameraEffectiveCaptureState({ linkMode = "builtin", running = false, device = null, frameView = null } = {}) {
  const isOfficial = linkMode === "official";
  const effectiveRunning = !isOfficial && Boolean(running) && frameView?.running !== false;
  const effectiveOnline = Boolean(
    effectiveRunning && device && (frameView ? frameView.online !== false : device.online),
  );
  const effectiveSessionState = effectiveOnline
    ? (frameView?.session_state || device?.sessionState || null)
    : null;
  const effectiveSessionStateLabel = effectiveOnline
    ? (effectiveSessionState ? SESSION_PHASE_TEXT[effectiveSessionState] || effectiveSessionState : "在线")
    : "离线";
  const effectiveHasCameraTool = frameView?.online === true
    ? (frameView.has_camera_tool ?? null)
    : (frameView && typeof frameView.has_camera_tool === "boolean"
      ? frameView.has_camera_tool
      : (device?.hasCameraTool ?? null));

  if (isOfficial) {
    return {
      online: false,
      sessionState: null,
      sessionStateLabel: "离线",
      hasCameraTool: null,
      canCapture: false,
      disabledReason: "当前运行方式是官方小智，小智抓拍要切到“MOSS 内置服务”才能用",
    };
  }
  if (!device) {
    return {
      online: false,
      sessionState: null,
      sessionStateLabel: "离线",
      hasCameraTool: null,
      canCapture: false,
      disabledReason: "请先选择在线且支持拍照的小智设备",
    };
  }
  if (!effectiveRunning) {
    return {
      online: false,
      sessionState: null,
      sessionStateLabel: "离线",
      hasCameraTool: effectiveHasCameraTool,
      canCapture: false,
      disabledReason: "内置语音服务未运行",
    };
  }
  if (!effectiveOnline) {
    return {
      online: false,
      sessionState: null,
      sessionStateLabel: "离线",
      hasCameraTool: effectiveHasCameraTool,
      canCapture: false,
      disabledReason: "设备当前离线",
    };
  }
  if (device.online && device.mcpSupported === false && effectiveHasCameraTool !== true) {
    return {
      online: true,
      sessionState: effectiveSessionState,
      sessionStateLabel: effectiveSessionStateLabel,
      hasCameraTool: false,
      canCapture: false,
      disabledReason: "设备固件未开启远程控制能力",
    };
  }
  if (effectiveHasCameraTool === false) {
    return {
      online: true,
      sessionState: effectiveSessionState,
      sessionStateLabel: effectiveSessionStateLabel,
      hasCameraTool: false,
      canCapture: false,
      disabledReason: "该设备固件不支持拍照功能（未上报 self.camera.take_photo）",
    };
  }
  return {
    online: true,
    sessionState: effectiveSessionState,
    sessionStateLabel: effectiveSessionStateLabel,
    hasCameraTool: effectiveHasCameraTool,
    canCapture: true,
    disabledReason: "",
  };
}

/** 判断自动刷新下一拍是否允许发起抓拍，或在对话占线/等待回传时自动让路。 */
export function shouldAutoCaptureNext({
  autoEnabled,
  device,
  frameView,
  linkMode = "builtin",
  captureState = null,
}) {
  if (!autoEnabled) {
    return { allow: false, pausedReason: "" };
  }
  if (linkMode === "official") {
    return { allow: false, pausedReason: "当前运行方式是官方小智，小智抓拍要切到“MOSS 内置服务”才能用" };
  }
  if (!device) {
    return { allow: false, pausedReason: "未选择小智设备" };
  }
  if (frameView?.online === false) {
    return { allow: false, pausedReason: "设备刚刚离线，等待重连…" };
  }
  if (frameView?.has_camera_tool === false) {
    return { allow: false, pausedReason: "该设备固件不支持拍照功能（未上报 self.camera.take_photo）" };
  }
  if (captureState) {
    if (!captureState.canCapture) {
      return { allow: false, pausedReason: captureState.disabledReason || "当前设备暂不可抓拍" };
    }
  } else if (!device.canCapture) {
    return { allow: false, pausedReason: device.disabledReason || "当前设备暂不可抓拍" };
  }
  if (frameView?.pending) {
    return { allow: false, pausedReason: "等待上一帧画面回传…" };
  }
  if (frameView?.last_error) {
    return { allow: false, pausedReason: "最近一次抓拍未成功，自动刷新已暂停" };
  }
  const liveState = captureState?.sessionState || frameView?.session_state || device.sessionState || "idle";
  if (liveState !== "idle") {
    return {
      allow: false,
      pausedReason: `小智${SESSION_PHASE_TEXT[liveState] || "对话中"}，自动刷新已暂缓（说完了自动恢复）`,
    };
  }
  return { allow: true, pausedReason: "" };
}

/** 生成画面镜像/倒置旋转的 CSS transform（倒装支架查看激光台面时一键扶正）。 */
export function cameraTransformValue({ mirror = false, flip180 = false } = {}) {
  const parts = [];
  if (mirror) parts.push("scaleX(-1)");
  if (flip180) parts.push("rotate(180deg)");
  return parts.join(" ");
}

/** 画面来源文案与状态徽章色调。 */
export function cameraFrameSourceView(frame) {
  if (!frame) {
    return { label: "暂无画面", tone: "off" };
  }
  if (frame.source === "voice") {
    return { label: "语音拍照问答", tone: "info" };
  }
  return { label: "桌面抓拍", tone: "ok" };
}

/** 按最近几张画面的到达时间（毫秒）估算连续刷新的实际帧率；不足两张时返回 null。 */
export function cameraFpsView(arrivals) {
  const list = (Array.isArray(arrivals) ? arrivals : []).filter((t) => Number.isFinite(t)).slice(-CAMERA_FPS_WINDOW);
  if (list.length < 2) return null;
  const span = list[list.length - 1] - list[0];
  if (span <= 0) return null;
  const fps = ((list.length - 1) * 1000) / span;
  return { fps, text: fps >= 1 ? `约 ${fps.toFixed(1)} 帧/秒` : `约 ${(1 / fps).toFixed(1)} 秒一张` };
}

/** 生成保存当前摄像头照片的安全文件名（mimeOverride 优先，匹配实际导出字节格式）。 */
export function cameraDownloadFilename(frame, deviceTitle = "", mimeOverride = "") {
  const mime = String(mimeOverride || frame?.mime || "").toLowerCase();
  const ext = mime.includes("png") ? "png" : mime.includes("webp") ? "webp" : "jpg";
  const cleaned = Array.from(String(deviceTitle || "").trim(), (ch) => {
    const code = ch.charCodeAt(0);
    return code < 32 || code === 127 ? "-" : ch;
  }).join("");
  const safeDevice = cleaned
    .replace(/[\\/:*?"<>|\s-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 24);
  const ts = frame?.captured_at ? new Date(frame.captured_at * 1000) : new Date();
  const pad = (n) => String(n).padStart(2, "0");
  const stamp = `${ts.getFullYear()}${pad(ts.getMonth() + 1)}${pad(ts.getDate())}-${pad(ts.getHours())}${pad(ts.getMinutes())}${pad(ts.getSeconds())}`;
  return safeDevice ? `moss-camera-${safeDevice}-${stamp}.${ext}` : `moss-camera-${stamp}.${ext}`;
}

/** 纯本地解码 data URL 为 Blob，不走 fetch（桌面端 Tauri CSP connect-src 不放行 data:）。 */
export function dataUrlToBlob(dataUrl) {
  if (typeof dataUrl !== "string" || !dataUrl.startsWith("data:")) {
    throw new Error("无效的图片数据格式");
  }
  const comma = dataUrl.indexOf(",");
  if (comma === -1) {
    throw new Error("无效的图片数据格式");
  }
  const meta = dataUrl.slice(5, comma);
  const payload = dataUrl.slice(comma + 1);
  const parts = meta
    .split(";")
    .map((p) => p.trim())
    .filter(Boolean);
  const isBase64 = parts.some((p) => p.toLowerCase() === "base64");
  const mimePart = parts.find((p) => !p.includes("=") && p.toLowerCase() !== "base64");
  const type = mimePart || "application/octet-stream";
  if (isBase64) {
    const bin = atob(payload.replace(/\s+/g, ""));
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i += 1) {
      bytes[i] = bin.charCodeAt(i);
    }
    return new Blob([bytes], { type });
  }
  return new Blob([decodeURIComponent(payload)], { type });
}

const PNG_SIGNATURE = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

/** 判断字节序列头部是否为合法 PNG 文件签名。 */
export function isPngBytes(bytes) {
  if (!bytes || bytes.length < PNG_SIGNATURE.length) return false;
  for (let i = 0; i < PNG_SIGNATURE.length; i += 1) {
    if (bytes[i] !== PNG_SIGNATURE[i]) return false;
  }
  return true;
}

/** 当前环境是否支持通过 WebView / 浏览器采集本机 USB 摄像头。 */
export function usbCameraSupportView({
  remote = false,
  isAndroid = false,
  isSecureContext = true,
  hasMediaDevices = false,
} = {}) {
  if (isAndroid) {
    return { supported: false, reason: "Android 端首版暂不开启本机摄像头采集，请在电脑桌面端使用。" };
  }
  if (remote) {
    return { supported: false, reason: "当前处于远程访问模式，不支持打开本机摄像头。" };
  }
  if (!isSecureContext) {
    return {
      supported: false,
      reason: "当前页面不是安全上下文（需通过桌面端或本机 localhost / HTTPS 打开），浏览器禁止访问摄像头。",
    };
  }
  if (!hasMediaDevices) {
    return { supported: false, reason: "当前浏览器或运行环境不支持摄像头视频采集（缺少 mediaDevices.getUserMedia）。" };
  }
  return { supported: true, reason: "" };
}

/** 局域网 MJPEG 视频流在不同运行环境的能力边界：桌面主窗口可配置/开流/分享，已配对远程端仅可观看分享画面。 */
export function mjpegCapabilitiesView({ desktop = false, remote = false } = {}) {
  const canConfigure = Boolean(desktop && !remote);
  const canWatchShare = Boolean(remote && !desktop);
  return {
    available: canConfigure || canWatchShare,
    canConfigure,
    canWatchShare,
  };
}

/** 左侧导航与 `/camera` 路由在当前环境是否可见：桌面端全链路可见、已配对远程端可看分享画面、本机安全浏览器满足 USB 采集条件可见；独立 Android 隐藏。 */
export function cameraPageAvailable({
  desktop = false,
  remote = false,
  isAndroid = false,
  isSecureContext = false,
  hasMediaDevices = false,
} = {}) {
  if (desktop) return true;
  if (remote) return true;
  return usbCameraSupportView({ remote, isAndroid, isSecureContext, hasMediaDevices }).supported;
}

/** 当前环境下「摄像头」页可用的视频源标签顺序。 */
export function availableCameraSources({
  usbSupported = false,
  mjpegAvailable = false,
  hasXiaozhi = false,
} = {}) {
  const list = [];
  if (usbSupported) list.push(CAMERA_SOURCE_USB);
  if (mjpegAvailable) list.push(CAMERA_SOURCE_MJPEG);
  if (hasXiaozhi) list.push(CAMERA_SOURCE_XIAOZHI);
  return list;
}

/** 决定摄像头页默认展示的视频源（不持久化具体摄像头设备 ID，仅记住上次选中的来源标签）。 */
export function resolveInitialCameraSource({
  savedSource = "",
  hasXiaozhi = false,
  usbSupported = true,
  mjpegAvailable = false,
} = {}) {
  const available = availableCameraSources({ usbSupported, mjpegAvailable, hasXiaozhi });
  if (savedSource && available.includes(savedSource)) {
    return savedSource;
  }
  if (available.length > 0) {
    return available[0];
  }
  return CAMERA_SOURCE_USB;
}

/**
 * O(n) 增量二进制帧读取器（修复 I8 二次方复制）：
 * 读完 4 字节大端长度头后一次性按精确长度预分配目标缓冲，每个分块只拷贝 1 次。
 */
export function createBinaryJpegFrameReader(maxFrameBytes = MJPEG_MAX_FRAME_BYTES) {
  const headerBuf = new Uint8Array(4);
  let headerFilled = 0;
  let frameBuf = null;
  let frameFilled = 0;

  return {
    push(chunk, onFrame) {
      const bytes = chunk instanceof Uint8Array ? chunk : new Uint8Array(chunk || 0);
      let offset = 0;
      while (offset < bytes.length) {
        if (!frameBuf) {
          const needHeader = 4 - headerFilled;
          const takeHeader = Math.min(needHeader, bytes.length - offset);
          headerBuf.set(bytes.subarray(offset, offset + takeHeader), headerFilled);
          headerFilled += takeHeader;
          offset += takeHeader;
          if (headerFilled < 4) {
            break;
          }
          const len =
            ((headerBuf[0] << 24) >>> 0)
            + (headerBuf[1] << 16)
            + (headerBuf[2] << 8)
            + headerBuf[3];
          headerFilled = 0;
          if (len === 0 || len > maxFrameBytes) {
            throw new Error("收到的视频帧长度异常，已断开连接");
          }
          frameBuf = new Uint8Array(len);
          frameFilled = 0;
        }
        const needBody = frameBuf.length - frameFilled;
        const takeBody = Math.min(needBody, bytes.length - offset);
        frameBuf.set(bytes.subarray(offset, offset + takeBody), frameFilled);
        frameFilled += takeBody;
        offset += takeBody;
        if (frameFilled === frameBuf.length) {
          const completed = frameBuf;
          frameBuf = null;
          frameFilled = 0;
          onFrame?.(completed);
        }
      }
    },
    hasPartial() {
      return headerFilled > 0 || frameBuf !== null;
    },
  };
}

/** 解析后端 `[4 字节大端无符号长度][JPEG 字节]` 二进制流分帧，返回全部完整帧与剩余未满字节。 */
export function parseBinaryJpegFrames(buffer, maxFrameBytes = MJPEG_MAX_FRAME_BYTES) {
  const bytes = buffer instanceof Uint8Array ? buffer : new Uint8Array(buffer || 0);
  const frames = [];
  let offset = 0;
  while (bytes.length - offset >= 4) {
    const len =
      ((bytes[offset] << 24) >>> 0)
      + (bytes[offset + 1] << 16)
      + (bytes[offset + 2] << 8)
      + bytes[offset + 3];
    if (len === 0 || len > maxFrameBytes) {
      throw new Error("收到的视频帧长度异常，已断开连接");
    }
    if (bytes.length - offset - 4 < len) {
      break;
    }
    frames.push(bytes.slice(offset + 4, offset + 4 + len));
    offset += 4 + len;
  }
  return {
    frames,
    remainder: offset === 0 ? bytes : bytes.slice(offset),
  };
}

const MJPEG_ERROR_FALLBACK = {
  camera_address_blocked: "视频地址不在局域网白名单内（仅支持同子网私网 IPv4、指定端口与路径 /video、/videofeed、/stream、/live、/mjpeg、/mjpeg/1、/cam.mjpeg）。",
  camera_credentials_require_https: "明文 HTTP 视频流不允许保存账号密码，请改用 HTTPS 或匿名访问。",
  camera_not_configured: "尚未保存局域网视频地址，请先填写并保存设置。",
  camera_config_changed: "配置已更新，请重新核对设置后再操作。",
  camera_session_expired: "本次预览会话已过期，请重新点击连接。",
  camera_busy: "已有其他观看连接正在占用，请稍后再试。",
  camera_not_streaming: "电脑端当前未开启局域网视频流，请先在电脑桌面端点击连接。",
  camera_sharing_disabled: "电脑端未开启「本次允许已配对手机观看」。",
  camera_auth_failed: "局域网摄像头拒绝访问；明文 HTTP 仅支持匿名，需登录认证请改用受信任的 HTTPS 端点。",
  camera_tls_untrusted: "摄像头 HTTPS 证书不受本机信任（自签证书或未包含该 IP）；请将设备证书加入系统信任库且确保证书包含该 IP，或改用匿名 HTTP 流。",
  camera_timeout: "连接摄像头或等待画面超时，请检查推流设备是否在线（ESP32-CAM 同时只允许一个观看端，请关闭浏览器中打开的视频页）。",
  camera_frame_too_large: "摄像头单帧超过 2 MiB 安全上限，已自动断开。",
  camera_invalid_stream: "目标地址返回的不是有效的 MJPEG 视频流（或触发了跳转/压缩），已拒绝。",
  camera_unreachable: "无法连接局域网摄像头，请确认设备在线且与电脑在同一局域网。",
  desktop_session_required: "局域网视频配置与推流仅允许在 MOSS 桌面主窗口操作。",
  lan_read_only: "手机端仅可观看电脑主动分享的画面，不能查看或修改摄像头配置。",
  host_shutting_down: "MOSS 正在退出，视频连接已关闭。",
};

/** 将后端局域网 MJPEG 错误码与文案整理为面向用户的清晰中文提示。 */
export function mjpegErrorText(code, fallbackMessage = "") {
  const msg = String(fallbackMessage || "").trim();
  if (msg) return msg;
  const key = String(code || "").trim();
  return MJPEG_ERROR_FALLBACK[key] || "局域网视频操作失败，请检查设备状态后重试。";
}

/** 清洗 `enumerateDevices()` 返回的摄像头列表，仅保留 `videoinput` 并补齐友好名称。 */
export function normalizeVideoInputDevices(rawDevices) {
  const list = Array.isArray(rawDevices) ? rawDevices : [];
  const seen = new Set();
  const result = [];
  for (const item of list) {
    if (!item || item.kind !== "videoinput") continue;
    const deviceId = String(item.deviceId || "").trim();
    if (!deviceId || seen.has(deviceId)) continue;
    seen.add(deviceId);
    const rawLabel = String(item.label || "").trim();
    result.push({
      deviceId,
      label: rawLabel || `本机摄像头 ${result.length + 1}`,
    });
  }
  return result;
}

/** 将 `getUserMedia` 标准 DOMException 转成面向用户的清晰中文提示。 */
export function usbCameraErrorText(err) {
  const name = String(err?.name || "");
  const constraint = String(err?.constraint || "");
  if (name === "NotAllowedError" || name === "PermissionDeniedError" || name === "SecurityError") {
    return "摄像头权限被拒绝，请在系统隐私设置（macOS 隐私与安全性 / Windows 摄像头权限）或浏览器地址栏允许 MOSS 访问摄像头后重试。";
  }
  if (name === "NotFoundError" || name === "DevicesNotFoundError") {
    return "未检测到可用的本机摄像头，请检查 USB 摄像头是否已插稳。";
  }
  if (name === "NotReadableError" || name === "TrackStartError") {
    return "摄像头正被其他软件占用或硬件打开失败，请关闭占用摄像头的程序后重试。";
  }
  if (name === "OverconstrainedError" || name === "ConstraintNotSatisfiedError") {
    if (constraint === "deviceId") {
      return "所选摄像头已断开或不可用，请重新选择设备后再试。";
    }
    return "摄像头不支持当前视频参数，请重试或切换其他摄像头。";
  }
  if (name === "AbortError") {
    return "打开摄像头过程被中断，请重新点击「开始预览」。";
  }
  const msg = String(err?.message || "").trim();
  return msg ? `打开本机摄像头失败：${msg}` : "打开本机摄像头失败，请检查设备连接后重试。";
}
