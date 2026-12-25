import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import {
  THEME_STORAGE_KEY,
  applyTheme,
  getThemePref,
  normalizeThemePref,
  resolveTheme,
  themeBackgroundColor,
} from "../src/ui/theme.js";

const BOOT_SCRIPT = readFileSync(new URL("../public/theme-boot.js", import.meta.url), "utf8");

function runBootScript({ stored = null, storageThrows = false, systemDark = false, touch = false, width = 1440, height = 900 } = {}) {
  let metaContent = "#09090B";
  const root = { dataset: {}, style: {} };
  const doc = {
    documentElement: root,
    querySelector: (sel) =>
      sel === 'meta[name="theme-color"]'
        ? { setAttribute: (_name, value) => { metaContent = value; } }
        : null,
  };
  const win = {
    innerWidth: width,
    innerHeight: height,
    localStorage: {
      getItem: (key) => {
        if (storageThrows) throw new Error("SecurityError");
        return key === THEME_STORAGE_KEY ? stored : null;
      },
    },
    matchMedia: (query) => ({
      matches:
        query === "(prefers-color-scheme: dark)"
          ? systemDark
          : query === "(pointer: coarse)"
            ? touch
            : false,
    }),
  };
  vm.runInNewContext(BOOT_SCRIPT, { window: win, document: doc });
  return { theme: root.dataset.theme, bg: root.style.backgroundColor, metaContent };
}

test("normalizeThemePref 与 resolveTheme 严格处理 auto/light/dark 与非法值", () => {
  assert.equal(normalizeThemePref("auto"), "auto");
  assert.equal(normalizeThemePref("light"), "light");
  assert.equal(normalizeThemePref("dark"), "dark");
  assert.equal(normalizeThemePref(""), "auto");
  assert.equal(normalizeThemePref("sepia"), "auto");
  assert.equal(normalizeThemePref(null), "auto");

  assert.equal(resolveTheme("light", true), "light");
  assert.equal(resolveTheme("light", false), "light");
  assert.equal(resolveTheme("dark", false), "dark");
  assert.equal(resolveTheme("dark", true), "dark");
  assert.equal(resolveTheme("auto", false), "light");
  assert.equal(resolveTheme("auto", true), "dark");
  assert.equal(resolveTheme("bogus", true), "dark");
  assert.equal(resolveTheme(undefined, false), "light");
});

test("themeBackgroundColor 按浅色、电脑深色、手机深色三套返回准确底色", () => {
  assert.equal(themeBackgroundColor("light", false), "#F2F2F7");
  assert.equal(themeBackgroundColor("light", true), "#F2F2F7");
  assert.equal(themeBackgroundColor("dark", false), "#09090B");
  assert.equal(themeBackgroundColor("dark", true), "#000000");
});

test("getThemePref 在存储缺失或抛错时安全回退 auto", () => {
  const map = new Map([[THEME_STORAGE_KEY, "dark"]]);
  assert.equal(getThemePref({ getItem: (k) => map.get(k) ?? null }), "dark");
  assert.equal(getThemePref({ getItem: () => "invalid" }), "auto");
  assert.equal(
    getThemePref({
      getItem: () => {
        throw new Error("denied");
      },
    }),
    "auto",
  );
  assert.equal(getThemePref(null), "auto");
});

test("applyTheme 同步写 data-theme、theme-color 与首帧背景色", () => {
  let metaValue = "";
  const doc = {
    documentElement: {
      dataset: {},
      style: {},
      classList: { contains: (c) => c === "is-phone" },
    },
    querySelector: (sel) =>
      sel === 'meta[name="theme-color"]'
        ? { setAttribute: (_n, v) => { metaValue = v; } }
        : null,
  };
  applyTheme("dark", { doc, win: {} });
  assert.equal(doc.documentElement.dataset.theme, "dark");
  assert.equal(doc.documentElement.style.backgroundColor, "#09090B" === metaValue ? "" : "#000000");
  assert.equal(metaValue, "#000000");

  applyTheme("light", { doc, win: {}, isPhone: false });
  assert.equal(doc.documentElement.dataset.theme, "light");
  assert.equal(doc.documentElement.style.backgroundColor, "#F2F2F7");
  assert.equal(metaValue, "#F2F2F7");
});

test("public/theme-boot.js 首帧脚本按存储、系统偏好与手机判定同步设主题与底色", () => {
  assert.deepEqual(runBootScript({ stored: null, systemDark: false }), {
    theme: "light",
    bg: "#F2F2F7",
    metaContent: "#F2F2F7",
  });
  assert.deepEqual(runBootScript({ stored: null, systemDark: true }), {
    theme: "dark",
    bg: "#09090B",
    metaContent: "#09090B",
  });
  assert.deepEqual(runBootScript({ stored: "dark", systemDark: false, touch: true, width: 390, height: 844 }), {
    theme: "dark",
    bg: "#000000",
    metaContent: "#000000",
  });
  assert.deepEqual(runBootScript({ stored: "light", systemDark: true, touch: true, width: 390, height: 844 }), {
    theme: "light",
    bg: "#F2F2F7",
    metaContent: "#F2F2F7",
  });
  assert.deepEqual(runBootScript({ storageThrows: true, systemDark: true }), {
    theme: "dark",
    bg: "#09090B",
    metaContent: "#09090B",
  });
});
