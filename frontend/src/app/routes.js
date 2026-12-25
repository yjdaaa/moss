import { isReadOnlyReferenceClient } from "../authSession.js";
import { cameraPageAvailable } from "../cameraState.js";

/** 新外壳顶层页签表（按 shell.md 3.1；旧外壳暂仍用 legacyPathToRoute）。 */
export const TABS = Object.freeze([
  Object.freeze({ id: "home", path: "/", label: "首页" }),
  Object.freeze({ id: "draw", path: "/draw", label: "画板" }),
  Object.freeze({ id: "materials", path: "/material-lab", label: "材料" }),
  Object.freeze({ id: "device", path: "/device", label: "设备" }),
  Object.freeze({ id: "settings", path: "/settings", label: "设置" }),
]);

const SETTINGS_SECTIONS = new Set(["phone", "ai", "out", "update", "advanced"]);

const PAGE_PARENTS = Object.freeze({
  works: "/",
  "device-laser": "/device",
  "device-voice": "/device",
  "device-camera": "/device",
  "settings-phone": "/settings",
  "settings-ai": "/settings",
  "settings-out": "/settings",
  "settings-update": "/settings",
  "settings-advanced": "/settings",
});

export function isAndroidClient() {
  return typeof navigator !== "undefined" && /Android/i.test(navigator.userAgent || "");
}

export function detectCameraEnabled(voiceEnabled) {
  return cameraPageAvailable({
    desktop: voiceEnabled,
    remote: isReadOnlyReferenceClient(),
    isAndroid: isAndroidClient(),
    isSecureContext: typeof window !== "undefined" && Boolean(window.isSecureContext),
    hasMediaDevices: Boolean(
      typeof navigator !== "undefined"
      && navigator.mediaDevices
      && typeof navigator.mediaDevices.getUserMedia === "function",
    ),
  });
}

/** 旧外壳路由判定（原 main.jsx pathToRoute），保持旧地址行为不变。 */
export function legacyPathToRoute(pathname, voiceEnabled, cameraEnabled = voiceEnabled) {
  if (pathname.startsWith("/material-lab")) return "/material-lab";
  if (pathname.startsWith("/draw")) return "/draw";
  if (pathname.startsWith("/twin")) return "/twin";
  if (pathname.startsWith("/ai")) return "/ai";
  // 摄像头支持桌面端全链路与本机安全浏览器 USB 实时预览；语音中心只在桌面端可用
  if (pathname.startsWith("/camera") && cameraEnabled) return "/camera";
  if (pathname.startsWith("/voice") && voiceEnabled) return "/voice";
  return "/";
}

function parseInputUrl(input) {
  const raw = typeof input === "string" && input.trim() ? input.trim() : "/";
  const normalized = raw.startsWith("/") || /^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(raw) ? raw : `/${raw}`;
  try {
    return new URL(normalized, "http://moss.local");
  } catch {
    return new URL("/", "http://moss.local");
  }
}

function normalizePathname(pathname) {
  if (!pathname || pathname === "/") return "/";
  return pathname.replace(/\/+$/, "") || "/";
}

function matchesPrefix(pathname, prefix) {
  return pathname === prefix || pathname.startsWith(`${prefix}/`);
}

/**
 * 新地址表与旧地址跳转解析（shell.md 3.1）。
 * @param {string} input pathname 或带 query 的路径（如 "/?p=works"、"/voice"）
 * @param {{ voiceEnabled?: boolean, cameraEnabled?: boolean }} [caps]
 * @returns {{ tab: string, page: string, params: Record<string, any>, redirect?: string }}
 */
export function resolveRoute(input, caps = {}) {
  const voiceEnabled = Boolean(caps?.voiceEnabled);
  const cameraEnabled = caps?.cameraEnabled === undefined ? voiceEnabled : Boolean(caps.cameraEnabled);
  const url = parseInputUrl(input);
  const pathname = normalizePathname(url.pathname);

  // 旧地址跳转到新位置，书签和旧通知不失效
  if (matchesPrefix(pathname, "/twin")) {
    return { tab: "home", page: "home", params: { open3d: true }, redirect: "/" };
  }
  if (matchesPrefix(pathname, "/voice")) {
    if (voiceEnabled) {
      return { tab: "device", page: "device-voice", params: {}, redirect: "/device/voice" };
    }
    return { tab: "home", page: "home", params: {}, redirect: "/" };
  }
  if (matchesPrefix(pathname, "/camera")) {
    if (cameraEnabled) {
      return { tab: "device", page: "device-camera", params: {}, redirect: "/device/camera" };
    }
    return { tab: "home", page: "home", params: {}, redirect: "/" };
  }
  if (matchesPrefix(pathname, "/ai")) {
    return { tab: "settings", page: "settings-advanced", params: { section: "advanced" }, redirect: "/settings/advanced" };
  }

  // 新地址表
  if (pathname === "/") {
    if (url.searchParams.get("p") === "works") {
      return { tab: "home", page: "works", params: { p: "works" } };
    }
    return { tab: "home", page: "home", params: {} };
  }
  if (matchesPrefix(pathname, "/draw")) {
    const subpath = pathname.length > 5 ? pathname.slice(6) : "";
    return { tab: "draw", page: "draw", params: subpath ? { subpath } : {} };
  }
  if (matchesPrefix(pathname, "/material-lab")) {
    const subpath = pathname.length > 13 ? pathname.slice(14) : "";
    return { tab: "materials", page: "material-lab", params: subpath ? { subpath } : {} };
  }
  if (pathname === "/device") {
    return { tab: "device", page: "device", params: {} };
  }
  if (pathname === "/device/laser") {
    return { tab: "device", page: "device-laser", params: {} };
  }
  if (pathname === "/device/voice") {
    if (voiceEnabled) {
      return { tab: "device", page: "device-voice", params: {} };
    }
    return { tab: "home", page: "home", params: {}, redirect: "/" };
  }
  if (pathname === "/device/camera") {
    if (cameraEnabled) {
      return { tab: "device", page: "device-camera", params: {} };
    }
    return { tab: "home", page: "home", params: {}, redirect: "/" };
  }
  if (pathname === "/settings") {
    return { tab: "settings", page: "settings", params: {} };
  }
  if (pathname.startsWith("/settings/")) {
    const section = pathname.slice("/settings/".length);
    if (SETTINGS_SECTIONS.has(section)) {
      return { tab: "settings", page: `settings-${section}`, params: { section } };
    }
  }

  return { tab: "home", page: "home", params: {}, redirect: "/" };
}

/** 返回子页对应的父级地址；顶层页返回 null。 */
export function parentOf(page) {
  return PAGE_PARENTS[page] ?? null;
}
