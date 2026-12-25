// 渲染预算（2026-11-29 用户要求“像这种性能问题之后不要出现了”，融合技术书 r83）：
// 滚动卡顿来自逐次提交累积的渲染开销——backdrop-filter 规则从 46 条涨到 87 条（每个按钮、标签、表头格各一个
// 模糊图层，动态背景每变一帧全部重算），外加逐帧重绘的 box-shadow 循环动画、全屏实时 SVG 噪点混合。
// 这里把这几类开销变成硬门禁：新增前先想清楚，确实需要再调预算并写明原因。
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const SRC_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../src");
const REPO_DIR = path.resolve(SRC_DIR, "../..");

/** backdrop-filter 规则上限（r85 起收紧至 19）。只给吸顶顶栏、弹窗、下拉菜单、固定浮层用；随页面滚动的大卡片与全高侧栏不得使用。 */
export const BACKDROP_FILTER_RULE_BUDGET = 19;

/** 新样式（src/ui/**）backdrop-filter 规则上限：遮罩、顶栏、底部导航、面板底栏、迷你条、.m-glass。 */
export const NEW_UI_BACKDROP_FILTER_BUDGET = 6;

/** 随页面滚动的大块流式容器与全高侧栏：不得挂 backdrop-filter（滚轮每动 1px 都会相对固定背景失效并重算数百万像素模糊）。 */
const FORBIDDEN_SCROLL_FLOW_BLUR = new Set([
  ".hud-card",
  ".ob-side",
  ".bottom-drawer",
  ".ob-rail .bottom-drawer",
  ".control-panel",
  ".result-panel",
  ".ob-draw-page .control-panel",
  ".ob-draw-page .result-panel",
  ".twin-mode-tabs",
]);

/** 小控件或会成批重复出现的元素：不许单独做毛玻璃（每个实例一个模糊图层）。 */
const REPEATED_SMALL_ELEMENT = /(?:^|[\s>+~,.#])(?:btn|button|chip|pill|badge|tag|th|td|tr|li)\b|-(?:btn|button|chip|pill|badge|tag|item|row|cell|box)\b/;

/** 例外：单个实例、压在不透明的视频 / 3D 画布上，需要模糊才能看清文字。 */
const SMALL_ELEMENT_EXCEPTIONS = new Set([
  ".twin-hud-collapse-btn", // 孪生 3D 视口上唯一的收起按钮
  ".camera-meta-chip", // 摄像头画面上的几枚信息标签
]);

/** 循环动画只允许动这些属性：交给合成器，不触发逐帧布局 / 重绘。 */
const COMPOSITOR_ONLY = new Set(["transform", "opacity"]);

function walkCss(dir, acc = []) {
  if (!fs.existsSync(dir)) return acc;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) walkCss(full, acc);
    else if (entry.isFile() && entry.name.endsWith(".css")) acc.push(full);
  }
  return acc;
}

function readCssFiles() {
  const files = [
    path.join(SRC_DIR, "styles.css"),
    ...walkCss(path.join(SRC_DIR, "styles")),
    ...walkCss(path.join(SRC_DIR, "ui")),
  ];
  return files.map((file) => ({
    file: path.relative(SRC_DIR, file).replace(/\\/g, "/"),
    css: fs.readFileSync(file, "utf8").replace(/\/\*[\s\S]*?\*\//g, ""),
  }));
}

const KEYFRAMES = /@keyframes\s+([\w-]+)\s*\{((?:[^{}]*\{[^}]*\})*)\s*\}/g;

function parseCss() {
  const keyframes = new Map();
  const rules = [];
  for (const { file, css } of readCssFiles()) {
    for (const [, name, body] of css.matchAll(KEYFRAMES)) {
      keyframes.set(name, new Set([...body.matchAll(/([a-z-]+)\s*:/g)].map((m) => m[1])));
    }
    const flat = css.replace(KEYFRAMES, "");
    for (const [, selector, body] of flat.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
      rules.push({ file, selector: selector.trim().replace(/\s+/g, " "), body });
    }
  }
  return { keyframes, rules };
}

const { keyframes, rules } = parseCss();
const blurRules = rules.filter(({ body }) => {
  const m = /(?:^|[;\s])(?:-webkit-)?backdrop-filter\s*:\s*([^;]+)/.exec(body);
  return m && !/^none\b/.test(m[1].trim());
});

test("backdrop-filter rules stay within the render budget", () => {
  const legacyBlur = blurRules.filter((r) => !r.file.startsWith("ui/"));
  const newUiBlur = blurRules.filter((r) => r.file.startsWith("ui/"));
  const legacyList = legacyBlur.map((r) => `${r.file} ${r.selector}`).join("\n");
  assert.ok(
    legacyBlur.length <= BACKDROP_FILTER_RULE_BUDGET,
    `旧样式 backdrop-filter 规则 ${legacyBlur.length} 条，超过预算 ${BACKDROP_FILTER_RULE_BUDGET}。每条都是一个随动态背景逐帧重算的模糊图层，` +
      `优先复用外层卡片 / 面板已有的模糊；确需新增再调高预算并写明原因：\n${legacyList}`,
  );
  const newUiList = newUiBlur.map((r) => `${r.file} ${r.selector}`).join("\n");
  assert.ok(
    newUiBlur.length <= NEW_UI_BACKDROP_FILTER_BUDGET,
    `新样式 src/ui backdrop-filter 规则 ${newUiBlur.length} 条，超过预算 ${NEW_UI_BACKDROP_FILTER_BUDGET}：\n${newUiList}`,
  );
});

test("small or repeated elements do not get their own backdrop-filter", () => {
  const offenders = [];
  for (const rule of blurRules) {
    for (const selector of rule.selector.split(",").map((s) => s.trim())) {
      if (SMALL_ELEMENT_EXCEPTIONS.has(selector)) continue;
      const last = selector.split(/[\s>+~]+/).pop();
      if (REPEATED_SMALL_ELEMENT.test(` ${last}`)) offenders.push(`${rule.file} ${selector}`);
    }
  }
  assert.deepEqual(offenders, [], "按钮、标签、表头格、列表项这类元素一页几十个，单独毛玻璃会成倍增加模糊图层；靠外层容器的模糊即可");
});

test("scrolling flow cards and full-height side rail do not carry backdrop-filter", () => {
  const offenders = [];
  for (const rule of blurRules) {
    for (const selector of rule.selector.split(",").map((s) => s.trim())) {
      if (FORBIDDEN_SCROLL_FLOW_BLUR.has(selector)) offenders.push(`${rule.file} ${selector}`);
    }
  }
  assert.deepEqual(
    offenders,
    [],
    "随页面滚动的大卡片与全高侧栏直压柔和等离子底，挂 backdrop-filter 会在 2.5K/高刷屏上每滚 1px 重算整屏高斯模糊；毛玻璃仅保留给顶栏与浮层/弹窗",
  );
});

test("card spotlight custom properties block subtree inheritance, forward to pseudo-elements, and pause during scroll", () => {
  const baseCss = fs.readFileSync(path.join(SRC_DIR, "styles/01-base.css"), "utf8");
  assert.match(baseCss, /@property\s+--mx\s*\{[^}]*inherits:\s*false\s*;/, "--mx 必须声明 inherits: false，避免鼠标移动级联重算整卡子节点样式");
  assert.match(baseCss, /@property\s+--my\s*\{[^}]*inherits:\s*false\s*;/, "--my 必须声明 inherits: false，避免鼠标移动级联重算整卡子节点样式");
  assert.match(
    baseCss,
    /\.hud-card::before\s*,\s*\.hud-card::after\s*\{[^}]*--mx:\s*inherit\s*;[^}]*--my:\s*inherit\s*;/,
    "inherits: false 下伪元素需显式声明 --mx/--my: inherit 才能读取卡片内联聚光坐标",
  );
  assert.match(baseCss, /\[data-scrolling="true"\]\s*\.hud-card::before/, "滚动期间须关闭卡片聚光伪元素过渡与遮罩重绘");
  const spotlightSrc = fs.readFileSync(path.join(SRC_DIR, "spotlight.js"), "utf8");
  assert.match(spotlightSrc, /dataset\?\.scrolling\s*===\s*["']true["']/, "spotlight.js 在滚动期间须跳过布局读取与属性写入");
});

test("Windows desktop WebView2 enables high-performance GPU while keeping wry default disabled features", () => {
  const tauriConf = JSON.parse(fs.readFileSync(path.join(REPO_DIR, "apps/desktop/src-tauri/tauri.conf.json"), "utf8"));
  const mainWin = tauriConf?.app?.windows?.find((w) => w.label === "main");
  assert.ok(mainWin, "tauri.conf.json 必须包含 main 窗口配置");
  const args = String(mainWin.additionalBrowserArgs || "");
  assert.match(args, /--force-high-performance-gpu\b/, "Windows 双显卡机型须启用 --force-high-performance-gpu 避免落在共享显存核显上");
  for (const feat of ["msWebOOUI", "msPdfOOUI", "msSmartScreenProtection"]) {
    assert.match(args, new RegExp(`\\b${feat}\\b`), `自定义 additionalBrowserArgs 时须显式保留 wry 默认禁用的 ${feat}`);
  }
});

test("infinite animations only animate compositor-friendly properties", () => {
  const offenders = [];
  for (const { file, selector, body } of rules) {
    for (const [, value] of body.matchAll(/(?:^|[;\s])animation\s*:\s*([^;]+)/g)) {
      if (!/\binfinite\b/.test(value)) continue;
      for (const name of value.split(",").map((part) => part.trim().split(/\s+/)[0])) {
        if (name === "none") continue;
        const props = keyframes.get(name);
        assert.ok(props, `${file} ${selector} 引用了不存在的 @keyframes ${name}`);
        const bad = [...props].filter((p) => !COMPOSITOR_ONLY.has(p));
        if (bad.length) offenders.push(`${file} ${selector} → ${name}: ${bad.join(", ")}`);
      }
    }
  }
  assert.deepEqual(
    offenders,
    [],
    "无限循环动画只能动 transform / opacity；box-shadow、filter、尺寸、位置等每帧都要重绘。发光呼吸改成伪元素上静态 box-shadow + opacity 动画",
  );
});

test("no live SVG filters or blend modes on full-screen decoration layers", () => {
  for (const { file, css } of readCssFiles()) {
    assert.doesNotMatch(css, /feTurbulence/, `${file}：实时 SVG 噪点滤镜在全屏层上每帧重算，改用静态平铺图`);
  }
  const fullScreen = rules.filter(({ body }) => /position\s*:\s*fixed/.test(body) && /inset\s*:\s*0/.test(body));
  for (const { file, selector, body } of fullScreen) {
    assert.doesNotMatch(body, /mix-blend-mode\s*:\s*(?!normal)/, `${file} ${selector}：全屏固定层不要用混合模式`);
  }
});

test("wheel and touch listeners on window/document never block scrolling", () => {
  const offenders = [];
  const walk = (dir) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) walk(full);
      else if (/\.(jsx?|mjs)$/.test(entry.name)) {
        const src = fs.readFileSync(full, "utf8");
        for (const m of src.matchAll(/\b(?:window|document(?:\.body|\.documentElement)?)\.addEventListener\(\s*["'](wheel|mousewheel|touchstart|touchmove)["'][^)]*\)/g)) {
          if (!/passive\s*:\s*true/.test(m[0])) offenders.push(`${path.relative(SRC_DIR, full)}: ${m[0]}`);
        }
      }
    }
  };
  walk(SRC_DIR);
  assert.deepEqual(offenders, [], "全局非 passive 的滚轮 / 触摸监听会让每次滚动都等主线程；需要拦截时只挂在具体元素上（如 TwinStage3D 视口）");
});

test("animated background stays cheap: ≤30 fps, half resolution, paused without rAF spin while scrolling", () => {
  const src = fs.readFileSync(path.join(SRC_DIR, "components/CyberBackground.jsx"), "utf8");
  const interval = Number(/const FRAME_INTERVAL_MS = (\d+)/.exec(src)?.[1]);
  assert.ok(interval >= 33, `背景限帧间隔 ${interval}ms，不得低于 33ms（约 30 fps）：背景每变一帧，上面所有毛玻璃都要重算`);
  assert.match(src, /const scale = lowPower \? 0\.33 : 0\.5;/, "等离子着色器以不高于 50% 分辨率渲染");
  assert.match(src, /if \(time < scrollUntil\)/, "滚动期间暂停背景重绘");
  assert.match(src, /cancelAnimationFrame\(animId\)/, "滚动暂停期间应取消 rAF 空转，避免 240Hz 屏每秒空转唤醒主线程");
  assert.doesNotMatch(src, /powerPreference:\s*["']low-power["']/, "WebGL 不得强制绑定 low-power 核显");
});

test("vite config stubs unused Excalidraw mermaid/katex diagram bundle", () => {
  const viteCfg = fs.readFileSync(path.join(SRC_DIR, "../vite.config.mjs"), "utf8");
  assert.match(viteCfg, /@excalidraw\/mermaid-to-excalidraw/, "vite.config.mjs 须替换未使用的 @excalidraw/mermaid-to-excalidraw，避免打包约 3.4MB 的 mermaid/cytoscape/katex 分片");
  assert.match(viteCfg, /enforce:\s*["']pre["']/, "空桩插件须设 enforce: 'pre' 以拦截 node_modules 内部动态导入");
});
