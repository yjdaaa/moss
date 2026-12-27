/**
 * 前端全局未捕获异常上报器（仅在 Tauri 桌面/应用主窗口生效，普通浏览器与局域网远程访问静默不启用）。
 *
 * 只向后端 `report_frontend_error` 发送错误名、截断后消息、精简栈帧与去参路由，
 * 绝不附带表单值、localStorage 或请求体；自带 60 秒去重、每分钟 10 条限流，处理与上报逻辑全部由 try/catch 兜底防递归。
 */

const DEDUPE_WINDOW_MS = 60_000;
const RATE_WINDOW_MS = 60_000;
const MAX_REPORTS_PER_MINUTE = 10;
const MAX_NAME_CHARS = 80;
const MAX_MESSAGE_CHARS = 300;
const MAX_STACK_FRAMES = 10;
const MAX_ROUTE_CHARS = 200;

function getTauriInvoke(win) {
  const invoke = win?.__TAURI__?.core?.invoke;
  return typeof invoke === "function" ? invoke : null;
}

function clipText(raw, maxChars) {
  const text = String(raw ?? "").replace(/[\r\n\0]+/g, " ").trim();
  if (!text) return "";
  return text.length > maxChars ? `${text.slice(0, maxChars)}…` : text;
}

/** 仅保留 pathname 与 hash，去掉查询参数（防误带 token / 一次性票据）。 */
export function sanitizeRoute(loc) {
  if (!loc) return "";
  const pathname = typeof loc.pathname === "string" ? loc.pathname : "";
  const hash = typeof loc.hash === "string" ? loc.hash.split("?")[0] : "";
  return clipText(`${pathname}${hash}`, MAX_ROUTE_CHARS);
}

/** 从堆栈提取前 10 帧，每帧只保留 `文件名:行:列`，避免泄露完整本机路径、主机端口或查询参数。 */
export function formatCompactStack(rawStack) {
  if (!rawStack) return "";
  const lines = String(rawStack).split(/\r?\n/);
  const frames = [];
  for (const rawLine of lines) {
    if (frames.length >= MAX_STACK_FRAMES) break;
    const line = rawLine.trim();
    if (!line) continue;
    const match = line.match(/([^/\\()\s?#:@]+)(?:\?[^:\s)]*)?:(\d+)(?::(\d+))?\)?$/);
    if (!match) continue;
    const [, file, row, col] = match;
    frames.push(col ? `${file}:${row}:${col}` : `${file}:${row}`);
  }
  return frames.join(" <- ");
}

/** 开发态快速过滤本模块文件名（正式打包后靠各事件处理器的 try/catch 与 invoke.catch 兜底防递归）。 */
function stackFromSelf(rawStack) {
  return typeof rawStack === "string" && rawStack.includes("errorReport.js");
}

function buildPayload(kind, err, fallbackMessage, loc) {
  const isErrObj = err && typeof err === "object";
  const name = clipText(isErrObj && err.name ? err.name : kind === "unhandledrejection" ? "UnhandledRejection" : "Error", MAX_NAME_CHARS) || "Error";
  const message = clipText(isErrObj && typeof err.message === "string" && err.message ? err.message : fallbackMessage, MAX_MESSAGE_CHARS);
  const rawStack = isErrObj && typeof err.stack === "string" ? err.stack : "";
  if (stackFromSelf(rawStack)) return null;
  const stack = formatCompactStack(rawStack);
  const route = sanitizeRoute(loc);
  const payload = { kind, name };
  if (message) payload.message = message;
  if (stack) payload.stack = stack;
  if (route) payload.route = route;
  return payload;
}

/** 创建带去重与限流的上报控制器（供全局安装与单测复用）。 */
export function createErrorReporter(win = typeof window !== "undefined" ? window : null, { now = () => Date.now() } = {}) {
  const recent = new Map();
  let windowStart = 0;
  let sentInWindow = 0;

  const send = (payload) => {
    const invoke = getTauriInvoke(win);
    if (!invoke || !payload) return false;
    const ts = now();
    if (ts - windowStart >= RATE_WINDOW_MS) {
      windowStart = ts;
      sentInWindow = 0;
    }
    if (sentInWindow >= MAX_REPORTS_PER_MINUTE) {
      return false;
    }
    const topFrame = (payload.stack || "").split(" <- ")[0] || "";
    const dedupeKey = `${payload.name}|${payload.message || ""}|${topFrame}`;
    const lastSeen = recent.get(dedupeKey);
    if (lastSeen !== undefined && ts - lastSeen < DEDUPE_WINDOW_MS) {
      return false;
    }
    recent.set(dedupeKey, ts);
    if (recent.size > 128) {
      for (const [key, seenAt] of recent.entries()) {
        if (ts - seenAt >= DEDUPE_WINDOW_MS) recent.delete(key);
      }
    }
    sentInWindow += 1;
    try {
      const res = invoke("report_frontend_error", { payload });
      if (res && typeof res.catch === "function") {
        res.catch(() => {});
      }
    } catch {
      // 上报自身失败一律静默吞掉，绝不触发二次异常
    }
    return true;
  };

  const handleWindowError = (event) => {
    try {
      const filename = typeof event?.filename === "string" ? event.filename : "";
      if (filename.includes("errorReport.js")) return;
      const err = event?.error;
      const fallbackLoc = filename
        ? `${filename}:${event?.lineno || 0}:${event?.colno || 0}`
        : "";
      const payload = buildPayload(
        "error",
        err,
        event?.message || (typeof err === "string" ? err : ""),
        win?.location,
      );
      if (!payload) return;
      if (!payload.stack && fallbackLoc) {
        const frame = formatCompactStack(fallbackLoc);
        if (frame) payload.stack = frame;
      }
      send(payload);
    } catch {
      // 忽略
    }
  };

  const handleUnhandledRejection = (event) => {
    try {
      const reason = event?.reason;
      const fallback = typeof reason === "string"
        ? reason
        : reason && typeof reason === "object" && typeof reason.message === "string"
          ? reason.message
          : reason != null
            ? String(reason)
            : "Unhandled promise rejection";
      const payload = buildPayload("unhandledrejection", reason, fallback, win?.location);
      if (!payload) return;
      send(payload);
    } catch {
      // 忽略
    }
  };

  const reportBoundary = (error) => {
    try {
      const name = clipText(error?.name || "RenderError", MAX_NAME_CHARS) || "RenderError";
      return send({ kind: "boundary", name });
    } catch {
      return false;
    }
  };

  return { send, handleWindowError, handleUnhandledRejection, reportBoundary };
}

let activeReporter = null;
let installedWindow = null;

/** 安装全局前端异常监听（仅在 Tauri 环境挂载一次）。 */
export function installErrorReporter(win = typeof window !== "undefined" ? window : null) {
  if (!win || !getTauriInvoke(win)) return () => {};
  if (installedWindow === win && activeReporter) return () => {};
  const reporter = createErrorReporter(win);
  activeReporter = reporter;
  installedWindow = win;
  win.addEventListener("error", reporter.handleWindowError);
  win.addEventListener("unhandledrejection", reporter.handleUnhandledRejection);
  return () => {
    win.removeEventListener("error", reporter.handleWindowError);
    win.removeEventListener("unhandledrejection", reporter.handleUnhandledRejection);
    if (installedWindow === win) {
      installedWindow = null;
      activeReporter = null;
    }
  };
}

/** 供 VoiceErrorBoundary 等错误边界仅上报错误类型名（不暴露原始消息与栈）。 */
export function reportBoundaryError(error, win = typeof window !== "undefined" ? window : null) {
  if (activeReporter && installedWindow === win) {
    return activeReporter.reportBoundary(error);
  }
  return createErrorReporter(win).reportBoundary(error);
}
