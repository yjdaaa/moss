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

/** backdrop-filter 规则上限。只给大块容器（侧栏、顶栏、卡片、弹窗、浮层）用；提高前先确认没有更便宜的写法。 */
export const BACKDROP_FILTER_RULE_BUDGET = 25;

/** 小控件或会成批重复出现的元素：不许单独做毛玻璃（每个实例一个模糊图层）。 */
const REPEATED_SMALL_ELEMENT = /(?:^|[\s>+~,.#])(?:btn|button|chip|pill|badge|tag|th|td|tr|li)\b|-(?:btn|button|chip|pill|badge|tag|item|row|cell|box)\b/;

/** 例外：单个实例、压在不透明的视频 / 3D 画布上，需要模糊才能看清文字。 */
const SMALL_ELEMENT_EXCEPTIONS = new Set([
  ".twin-hud-collapse-btn", // 孪生 3D 视口上唯一的收起按钮
  ".camera-meta-chip", // 摄像头画面上的几枚信息标签
]);

/** 循环动画只允许动这些属性：交给合成器，不触发逐帧布局 / 重绘。 */
const COMPOSITOR_ONLY = new Set(["transform", "opacity"]);

function readCssFiles() {
  const dir = path.join(SRC_DIR, "styles");
  const files = [path.join(SRC_DIR, "styles.css"), ...fs.readdirSync(dir).filter((f) => f.endsWith(".css")).map((f) => path.join(dir, f))];
  return files.map((file) => ({ file: path.relative(SRC_DIR, file), css: fs.readFileSync(file, "utf8").replace(/\/\*[\s\S]*?\*\//g, "") }));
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
  const list = blurRules.map((r) => `${r.file} ${r.selector}`).join("\n");
  assert.ok(
    blurRules.length <= BACKDROP_FILTER_RULE_BUDGET,
    `backdrop-filter 规则 ${blurRules.length} 条，超过预算 ${BACKDROP_FILTER_RULE_BUDGET}。每条都是一个随动态背景逐帧重算的模糊图层，` +
      `优先复用外层卡片 / 面板已有的模糊；确需新增再调高预算并写明原因：\n${list}`,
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

test("animated background stays cheap: ≤30 fps, half resolution, paused while scrolling", () => {
  const src = fs.readFileSync(path.join(SRC_DIR, "components/CyberBackground.jsx"), "utf8");
  const interval = Number(/const FRAME_INTERVAL_MS = (\d+)/.exec(src)?.[1]);
  assert.ok(interval >= 33, `背景限帧间隔 ${interval}ms，不得低于 33ms（约 30 fps）：背景每变一帧，上面所有毛玻璃都要重算`);
  assert.match(src, /const scale = lowPower \? 0\.33 : 0\.5;/, "等离子着色器以不高于 50% 分辨率渲染");
  assert.match(src, /if \(time < scrollUntil\)/, "滚动期间暂停背景重绘");
});
