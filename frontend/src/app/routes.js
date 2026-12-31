import { isReadOnlyReferenceClient } from "../shared/api/authSession.js";
import { cameraPageAvailable } from "../features/camera/cameraState.js";
import { isModelPage } from "../shared/lib/voiceRoutePaths.js";

/** 新外壳顶层页签表（按 shell.md 3.1）。 */
export const TABS = Object.freeze([
  Object.freeze({ id: "home", path: "/", label: "首页" }),
  Object.freeze({ id: "draw", path: "/draw", label: "画板" }),
  Object.freeze({ id: "materials", path: "/material-lab", label: "材料" }),
  Object.freeze({ id: "device", path: "/device", label: "设备" }),
  Object.freeze({ id: "settings", path: "/settings", label: "设置" }),
]);

const DEVICE_SECTIONS = new Set(["laser", "voice", "camera", "twin"]);
const SETTINGS_SECTIONS = new Set(["phone", "ai", "out", "update", "advanced"]);
const MAKE_TOOLS = new Set(["text", "image", "gcode"]);
const WORKS_TABS = new Set(["completed", "incomplete", "ai"]);

const ROUTE_TITLES = Object.freeze({
  "/": "首页",
  "/?p=works": "全部作品",
  "/draw": "画板",
  "/material-lab": "材料",
  "/device": "设备",
  "/device/laser": "雕刻机",
  "/device/laser/jog": "雕刻机",
  "/device/laser/fix": "让它刻得更准",
  "/device/voice": "小智",
  "/device/voice/model": "用什么模型",
  "/device/voice/mode": "由谁来回答",
  "/device/voice/tools": "工具开关",
  "/device/voice/priv": "记忆和隐私",
  "/device/voice/more": "音乐、资料、联网、家居",
  "/device/voice/home": "控制家里的设备",
  "/device/voice/adv": "高级",
  "/device/voice/hw": "小智硬件",
  "/device/camera": "摄像头",
  "/device/twin": "立体看看",
  "/settings": "设置",
  "/settings/phone": "用手机控制",
  "/settings/ai": "AI 账号",
  "/settings/out": "导出到哪里",
  "/settings/update": "软件更新",
  "/settings/advanced": "高级",
  "/settings/advanced/checkup": "机器体检",
  "/settings/advanced/testing": "AI 测试与验收",
  "/settings/advanced/records": "AI 任务记录",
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

function splitSegments(pathname) {
  return normalizePathname(pathname)
    .split("/")
    .filter(Boolean);
}

export function buildLaserFixPath({ mat = "", thick = "", from = "" } = {}) {
  const qs = new URLSearchParams();
  if (mat) qs.set("mat", String(mat));
  if (thick) qs.set("thick", String(thick));
  if (from === "materials" || from === "laser") qs.set("from", from);
  const search = qs.toString();
  return search ? `/device/laser/fix?${search}` : "/device/laser/fix";
}

function resolveDevicePath(segments, { voiceEnabled, cameraEnabled }, searchParams = null) {
  if (segments.length === 1) {
    return { tab: "device", page: "device", params: {} };
  }
  const section = segments[1];
  if (!DEVICE_SECTIONS.has(section)) {
    return { tab: "home", page: "home", params: {}, redirect: "/" };
  }
  if (section === "voice" && !voiceEnabled) {
    return { tab: "home", page: "home", params: {}, redirect: "/" };
  }
  if (section === "camera" && !cameraEnabled) {
    return { tab: "home", page: "home", params: {}, redirect: "/" };
  }
  const rest = segments.slice(2);
  const page = ["device", section, ...rest].join("-");
  const params = rest.length > 0 ? { section, subpath: rest.join("/") } : {};
  if (section === "laser" && rest.length === 1 && rest[0] === "fix" && searchParams) {
    const mat = searchParams.get("mat") || "";
    const thick = searchParams.get("thick") || "";
    const from = searchParams.get("from") || "";
    if (mat) params.mat = mat;
    if (thick) params.thick = thick;
    if (from === "materials" || from === "laser") params.from = from;
  }
  return { tab: "device", page, params };
}

function resolveSettingsPath(segments) {
  if (segments.length === 1) {
    return { tab: "settings", page: "settings", params: {} };
  }
  const section = segments[1];
  if (!SETTINGS_SECTIONS.has(section)) {
    return { tab: "home", page: "home", params: {}, redirect: "/" };
  }
  const rest = segments.slice(2);
  if (section === "advanced" && rest.length === 1 && (rest[0] === "card" || rest[0] === "read")) {
    return {
      tab: "materials",
      page: "material-lab",
      params: { openTestBurn: rest[0] },
      redirect: "/material-lab",
    };
  }
  const page = ["settings", section, ...rest].join("-");
  const params = rest.length > 0 ? { section, subpath: rest.join("/") } : { section };
  return { tab: "settings", page, params };
}

/**
 * 新地址表、多级下级页与旧地址跳转解析（shell.md 3.1）。
 * 支持多级路径（如 `/device/voice/model`、`/settings/ai/add`、`/material-lab/basswood/edit`）。
 *
 * @param {string} input pathname 或带 query 的路径（如 "/?p=works"、"/voice"、"/device/voice/model"）
 * @param {{ voiceEnabled?: boolean, cameraEnabled?: boolean }} [caps]
 * @returns {{ tab: string, page: string, params: Record<string, any>, redirect?: string }}
 */
export function resolveRoute(input, caps = {}) {
  const voiceEnabled = Boolean(caps?.voiceEnabled);
  const cameraEnabled = caps?.cameraEnabled === undefined ? voiceEnabled : Boolean(caps.cameraEnabled);
  const url = parseInputUrl(input);
  const pathname = normalizePathname(url.pathname);
  const segments = splitSegments(pathname);

  // 旧地址跳转到新位置，书签和旧通知不失效
  if (matchesPrefix(pathname, "/twin")) {
    return { tab: "home", page: "home", params: { open3d: true }, redirect: "/" };
  }
  if (matchesPrefix(pathname, "/voice")) {
    if (!voiceEnabled) {
      return { tab: "home", page: "home", params: {}, redirect: "/" };
    }
    const rest = segments.slice(1);
    const targetPath = rest.length > 0 ? `/device/voice/${rest.join("/")}` : "/device/voice";
    const resolved = resolveDevicePath(["device", "voice", ...rest], { voiceEnabled, cameraEnabled });
    return { ...resolved, redirect: targetPath };
  }
  if (matchesPrefix(pathname, "/camera")) {
    if (!cameraEnabled) {
      return { tab: "home", page: "home", params: {}, redirect: "/" };
    }
    const rest = segments.slice(1);
    const targetPath = rest.length > 0 ? `/device/camera/${rest.join("/")}` : "/device/camera";
    const resolved = resolveDevicePath(["device", "camera", ...rest], { voiceEnabled, cameraEnabled });
    return { ...resolved, redirect: targetPath };
  }
  if (matchesPrefix(pathname, "/ai")) {
    return {
      tab: "settings",
      page: "settings-advanced",
      params: { section: "advanced" },
      redirect: "/settings/advanced",
    };
  }

  // 新地址表
  if (pathname === "/") {
    const p = url.searchParams.get("p");
    if (p === "works") {
      const rawTab = url.searchParams.get("tab") || "";
      const tab = WORKS_TABS.has(rawTab) ? rawTab : "";
      const q = (url.searchParams.get("q") || "").trim();
      const params = { p: "works" };
      if (tab) params.tab = tab;
      if (q) params.q = q;
      return { tab: "home", page: "works", params };
    }
    if (p === "workbench") {
      const rawTool = url.searchParams.get("tool");
      return { tab: "home", page: "home", params: MAKE_TOOLS.has(rawTool) ? { makeTool: rawTool } : {}, redirect: "/" };
    }
    return { tab: "home", page: "home", params: {} };
  }
  if (matchesPrefix(pathname, "/draw")) {
    const subpath = segments.slice(1).join("/");
    return { tab: "draw", page: "draw", params: subpath ? { subpath } : {} };
  }
  if (matchesPrefix(pathname, "/material-lab")) {
    const subpath = segments.slice(1).join("/");
    const view = url.searchParams.get("view");
    const mat = url.searchParams.get("mat") || "";
    const thick = url.searchParams.get("thick") || "";
    if (subpath === "fix" || (!subpath && view === "fix")) {
      const from = url.searchParams.get("from") || "materials";
      const params = { section: "laser", subpath: "fix" };
      if (mat) params.mat = mat;
      if (thick) params.thick = thick;
      if (from === "materials" || from === "laser") params.from = from;
      return {
        tab: "device",
        page: "device-laser-fix",
        params,
        redirect: buildLaserFixPath({ mat, thick, from }),
      };
    }
    if (subpath) {
      return { tab: "materials", page: "material-lab", params: { subpath } };
    }
    if (mat) {
      return {
        tab: "materials",
        page: "material-lab-detail",
        params: thick ? { mat, thick } : { mat },
      };
    }
    return { tab: "materials", page: "material-lab", params: thick ? { thick } : {} };
  }
  if (segments[0] === "device") {
    return resolveDevicePath(segments, { voiceEnabled, cameraEnabled }, url.searchParams);
  }
  if (segments[0] === "settings") {
    return resolveSettingsPath(segments);
  }

  return { tab: "home", page: "home", params: {}, redirect: "/" };
}

/** 规范化任意可进入的地址（旧地址会被替换成新地址）。 */
export function canonicalRoutePath(input, caps = {}) {
  const resolved = resolveRoute(input, caps);
  if (resolved.redirect) return resolved.redirect;
  const url = parseInputUrl(input);
  const pathname = normalizePathname(url.pathname);
  if (pathname === "/") {
    const p = url.searchParams.get("p");
    if (p === "works") {
      const rawTab = url.searchParams.get("tab") || "";
      const tab = WORKS_TABS.has(rawTab) ? rawTab : "";
      const q = (url.searchParams.get("q") || "").trim();
      const qs = new URLSearchParams({ p: "works" });
      if (tab) qs.set("tab", tab);
      if (q) qs.set("q", q);
      return `/?${qs.toString()}`;
    }
    return "/";
  }
  if (pathname === "/material-lab") {
    const mat = url.searchParams.get("mat");
    const thick = (url.searchParams.get("thick") || "").trim();
    if (mat) {
      return thick
        ? `/material-lab?mat=${encodeURIComponent(mat)}&thick=${encodeURIComponent(thick)}`
        : `/material-lab?mat=${encodeURIComponent(mat)}`;
    }
    return thick ? `/material-lab?thick=${encodeURIComponent(thick)}` : "/material-lab";
  }
  if (pathname === "/device/laser/fix") {
    return buildLaserFixPath({
      mat: url.searchParams.get("mat") || "",
      thick: url.searchParams.get("thick") || "",
      from: url.searchParams.get("from") || "",
    });
  }
  if (/^\/device\/voice\/(hw\/one|wake|face|fw)$/.test(pathname) && url.searchParams.get("device")) {
    return pathname + "?device=" + encodeURIComponent(url.searchParams.get("device"));
  }
  return pathname;
}

const VOICE_MORE_SECTIONS = new Set(["music", "docs", "web", "home"]);

/**
 * 小智页及其子页的上一层返回目标（唯一定义源，供外壳与页内共用）：
 * - 官方小智模式下 `/device/voice/model` 及其模型子页（`isModelPage`）统一回 `/device/voice`（小智）；
 * - `/device/voice/who` 回 `/device/voice/priv`（记忆和隐私）；
 * - `/device/voice/{music,docs,web,home}` 回 `/device/voice/more`（音乐、资料、联网、家居）；
 * - 其余按路径截断返回上一级。
 */
export function voiceParentOf(pathname, { voiceMode = "" } = {}) {
  const norm = normalizePathname(pathname);
  if (norm === "/device/voice") return "/device";
  if (!norm.startsWith("/device/voice/")) return null;
  const section = norm.slice("/device/voice/".length);
  if (voiceMode === "official" && isModelPage(norm)) {
    return "/device/voice";
  }
  if (section === "who") return "/device/voice/priv";
  if (VOICE_MORE_SECTIONS.has(section)) return "/device/voice/more";
  const segments = splitSegments(norm);
  if (segments.length <= 1) return null;
  return `/${segments.slice(0, -1).join("/")}`;
}

/**
 * 返回子页对应的上一层地址；顶层页返回 null。
 * 同时兼容 page 名（如 `"device-voice"`、`"device-voice-model"`、`"works"`）与完整路径（如 `"/device/voice/model"`、`"/device/voice"`、`"/?p=works"`）。
 */
export function parentOf(pageOrPath, options = {}) {
  if (!pageOrPath || typeof pageOrPath !== "string") return null;
  const raw = pageOrPath.trim();
  if (!raw) return null;

  if (raw.startsWith("/")) {
    const url = parseInputUrl(raw);
    const pathname = normalizePathname(url.pathname);
    if (pathname === "/") {
      const p = url.searchParams.get("p");
      return p === "works" || p === "workbench" ? "/" : null;
    }
    if (pathname === "/device/laser/fix") {
      if (url.searchParams.get("from") === "materials") {
        const mat = url.searchParams.get("mat") || "";
        const thick = url.searchParams.get("thick") || "";
        if (mat) {
          const qs = new URLSearchParams({ mat });
          if (thick) qs.set("thick", thick);
          return `/material-lab?${qs.toString()}`;
        }
        return "/material-lab";
      }
      return "/device/laser";
    }
    if (pathname === "/material-lab") {
      return url.searchParams.get("view") === "fix" || url.searchParams.get("mat") ? "/material-lab" : null;
    }
    if (pathname === "/device/voice" || pathname.startsWith("/device/voice/")) {
      return voiceParentOf(pathname, options);
    }
    const segments = splitSegments(pathname);
    if (segments.length <= 1) return null;
    return `/${segments.slice(0, -1).join("/")}`;
  }

  if (raw === "works") return "/";
  if (raw === "material-lab-detail" || raw === "material-lab-fix") return "/material-lab";
  if (raw === "home" || raw === "draw" || raw === "material-lab" || raw === "device" || raw === "settings") {
    return null;
  }
  if (raw === "device-voice" || raw.startsWith("device-voice-")) {
    const voicePath = `/${raw.split("-").filter(Boolean).join("/")}`;
    return voiceParentOf(voicePath, options);
  }
  if (raw.startsWith("device-") || raw.startsWith("settings-")) {
    const parts = raw.split("-").filter(Boolean);
    if (parts.length <= 1) return null;
    return `/${parts.slice(0, -1).join("/")}`;
  }
  return null;
}

/** 页面或路径的人话标题，用于顶部返回链接文案（如 `< 设备`、`< 小智`）。 */
export function routeLabel(path) {
  if (!path || typeof path !== "string") return "首页";
  const url = parseInputUrl(path);
  const pathname = normalizePathname(url.pathname);
  if (pathname === "/") {
    const p = url.searchParams.get("p");
    if (p === "works") return ROUTE_TITLES["/?p=works"];
    return ROUTE_TITLES["/"];
  }
  if (pathname === "/material-lab") {
    const view = url.searchParams.get("view");
    const mat = url.searchParams.get("mat");
    if (view === "fix") return "让它刻得更准";
    if (mat) return mat;
    return ROUTE_TITLES["/material-lab"];
  }
  if (ROUTE_TITLES[pathname]) return ROUTE_TITLES[pathname];
  const segments = splitSegments(pathname);
  if (segments.length >= 2) {
    const twoLevel = `/${segments[0]}/${segments[1]}`;
    if (ROUTE_TITLES[twoLevel]) return ROUTE_TITLES[twoLevel];
  }
  if (segments.length >= 1 && ROUTE_TITLES[`/${segments[0]}`]) {
    return ROUTE_TITLES[`/${segments[0]}`];
  }
  return "返回";
}
