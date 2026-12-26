import { useSyncExternalStore } from "react";

export const THEME_STORAGE_KEY = "moss_theme";
export const THEME_PREFS = Object.freeze(["auto", "light", "dark"]);

const DARK_MEDIA_QUERY = "(prefers-color-scheme: dark)";
const TOUCH_MEDIA_QUERY = "(pointer: coarse)";

export function normalizeThemePref(raw) {
  return raw === "light" || raw === "dark" || raw === "auto" ? raw : "auto";
}

export function resolveTheme(pref, systemDark) {
  const normalized = normalizeThemePref(pref);
  if (normalized === "light" || normalized === "dark") return normalized;
  return systemDark ? "dark" : "light";
}

export function themeBackgroundColor(theme, isPhone = false) {
  if (theme !== "dark") return "#F2F2F7";
  return isPhone ? "#000000" : "#09090B";
}

function readStoragePref(storage) {
  if (!storage) return "auto";
  try {
    return normalizeThemePref(storage.getItem(THEME_STORAGE_KEY));
  } catch {
    // 隐私模式或受限沙箱里访问 localStorage 可能抛 SecurityError，回退自动
    return "auto";
  }
}

function readSystemDark(win) {
  if (!win || typeof win.matchMedia !== "function") return false;
  return Boolean(win.matchMedia(DARK_MEDIA_QUERY).matches);
}

function detectPhone(doc, win) {
  if (doc?.documentElement?.classList?.contains("is-phone")) return true;
  if (!win || typeof win.matchMedia !== "function") return false;
  const touch = win.matchMedia(TOUCH_MEDIA_QUERY).matches;
  const width = doc?.documentElement?.clientWidth || win.innerWidth || 0;
  const height = doc?.documentElement?.clientHeight || win.innerHeight || 0;
  return touch && (width <= 900 || height <= 500);
}

export function getThemePref(storage = typeof localStorage !== "undefined" ? localStorage : null) {
  return readStoragePref(storage);
}

export function applyTheme(theme, options = {}) {
  const doc = options.doc ?? (typeof document !== "undefined" ? document : null);
  const win = options.win ?? (typeof window !== "undefined" ? window : null);
  if (!doc?.documentElement) return;
  const resolved = theme === "dark" ? "dark" : "light";
  const isPhone = options.isPhone ?? detectPhone(doc, win);
  const bg = themeBackgroundColor(resolved, isPhone);
  doc.documentElement.dataset.theme = resolved;
  if (doc.documentElement.style) {
    doc.documentElement.style.backgroundColor = bg;
  }
  const meta = doc.querySelector?.('meta[name="theme-color"]');
  if (meta) {
    meta.setAttribute("content", bg);
  }
}

const listeners = new Set();
let snapshot = { pref: "auto", theme: "light" };
let installed = false;

function computeSnapshot() {
  const win = typeof window !== "undefined" ? window : null;
  const pref = readStoragePref(typeof localStorage !== "undefined" ? localStorage : null);
  const theme = resolveTheme(pref, readSystemDark(win));
  return { pref, theme };
}

function syncFromEnvironment(forceApply = false) {
  const next = computeSnapshot();
  const changed = next.pref !== snapshot.pref || next.theme !== snapshot.theme;
  if (changed) {
    snapshot = next;
  }
  if (changed || forceApply) {
    applyTheme(snapshot.theme);
  }
  if (changed) {
    for (const listener of listeners) listener();
  }
  return snapshot;
}

function ensureInstalled() {
  if (installed || typeof window === "undefined") return;
  installed = true;
  syncFromEnvironment(true);

  if (typeof window.matchMedia === "function") {
    const media = window.matchMedia(DARK_MEDIA_QUERY);
    const onMedia = () => syncFromEnvironment(false);
    if (typeof media.addEventListener === "function") {
      media.addEventListener("change", onMedia);
    } else if (typeof media.addListener === "function") {
      media.addListener(onMedia);
    }
  }

  window.addEventListener("storage", (event) => {
    if (event.key === null || event.key === THEME_STORAGE_KEY) {
      syncFromEnvironment(false);
    }
  });
}

export function setThemePref(pref) {
  const normalized = normalizeThemePref(pref);
  if (typeof localStorage !== "undefined") {
    try {
      localStorage.setItem(THEME_STORAGE_KEY, normalized);
    } catch {
      // 存储配额满或隐私模式禁止写入时仍即时更新本次会话显示
    }
  }
  const win = typeof window !== "undefined" ? window : null;
  const theme = resolveTheme(normalized, readSystemDark(win));
  const changed = snapshot.pref !== normalized || snapshot.theme !== theme;
  snapshot = { pref: normalized, theme };
  applyTheme(theme);
  if (changed) {
    for (const listener of listeners) listener();
  }
  return snapshot;
}

export function subscribeTheme(listener) {
  ensureInstalled();
  listeners.add(listener);
  return () => listeners.delete(listener);
}

const SERVER_SNAPSHOT = Object.freeze({ pref: "auto", theme: "light" });

function getSnapshot() {
  ensureInstalled();
  return snapshot;
}

export function useTheme() {
  const current = useSyncExternalStore(subscribeTheme, getSnapshot, () => SERVER_SNAPSHOT);
  return { pref: current.pref, theme: current.theme, setPref: setThemePref };
}
