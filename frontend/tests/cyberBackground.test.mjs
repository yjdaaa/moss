import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const TEST_DIR = path.dirname(fileURLToPath(import.meta.url));
const SRC_DIR = path.resolve(TEST_DIR, "../src");

test("CyberBackground restores flowing plasma + 2D stars fixed in space without mouse offset", () => {
  const bgSrc = fs.readFileSync(path.join(SRC_DIR, "components/CyberBackground.jsx"), "utf8");
  assert.match(bgSrc, /plasma-bg__fluid/, "必须保留 WebGL 等离子流体画布 .plasma-bg__fluid");
  assert.match(bgSrc, /plasma-bg__stars/, "必须保留 2D 星点画布 .plasma-bg__stars");
  assert.match(bgSrc, /plasma-bg__vignette/, "必须保留静态暗角 .plasma-bg__vignette");
  assert.match(bgSrc, /cyber-noise-overlay/, "必须保留细噪点层 .cyber-noise-overlay");
  assert.match(bgSrc, /float fbm\(vec2 p\)/, "必须使用原版域扭曲 fbm 等离子着色器");
  assert.doesNotMatch(bgSrc, /gl\.clear\s*\(/, "不得调用 gl.clear 以免干扰 twin-render 重绘检测");
  assert.doesNotMatch(
    bgSrc,
    /pointermove|mousemove|mouseleave|u_mouse|u_spot|uniform vec2 m\b|--bg-mx|--bg-spot|cyber-bg__grid/,
    "防眩晕规范：还原版流动等离子与星点必须固定空间锚点，不得响应鼠标偏移或手电筒",
  );
  for (const [, a, b] of bgSrc.matchAll(/smoothstep\(\s*(-?\d+(?:\.\d+)?)\s*,\s*(-?\d+(?:\.\d+)?)\s*,/g)) {
    assert.ok(Number(a) < Number(b), `GLSL ES 1.00 要求 smoothstep 下界(${a})严格小于上界(${b})`);
  }

  const mainSrc = fs.readFileSync(path.join(SRC_DIR, "main.jsx"), "utf8");
  assert.match(mainSrc, /<CyberBackground\s*\/>/, "main.jsx 应直接挂载无状态传参的 <CyberBackground />");

  const baseCss = fs.readFileSync(path.join(SRC_DIR, "styles/01-base.css"), "utf8");
  assert.match(baseCss, /\.cyber-background-container\b/, "CSS 必须定义 .cyber-background-container");
  assert.match(baseCss, /\.plasma-bg__fluid\b/, "CSS 必须定义 .plasma-bg__fluid");
  assert.match(baseCss, /\.plasma-bg__stars\b/, "CSS 必须定义 .plasma-bg__stars");
  assert.match(baseCss, /\.plasma-bg__vignette\b/, "CSS 必须定义 .plasma-bg__vignette");
  assert.match(baseCss, /\.cyber-noise-overlay\b/, "CSS 必须定义 .cyber-noise-overlay");
  assert.doesNotMatch(
    baseCss,
    /\.cyber-bg__grid\b|\.cyber-bg__grid-torch\b/,
    "还原等离子方案后应清理临时微点阵样式规则",
  );
});

test("CyberBackground pauses redraw while scrolling and resumes without skipping the clock", () => {
  const bgSrc = fs.readFileSync(path.join(SRC_DIR, "components/CyberBackground.jsx"), "utf8");
  assert.match(bgSrc, /const SCROLL_IDLE_MS = 150;/, "停止滚动约 150ms 后恢复重绘");
  assert.match(
    bgSrc,
    /window\.addEventListener\("scroll", onScroll, \{ capture: true, passive: true \}\)/,
    "scroll 不冒泡，须在 window 捕获阶段被动监听，内部滚动容器也能暂停背景",
  );
  assert.match(bgSrc, /window\.removeEventListener\("scroll", onScroll, \{ capture: true \}\)/, "卸载时移除滚动监听");
  assert.match(bgSrc, /drawFrame\(time - pausedTotal, true\)/, "动画时钟扣除暂停时长，恢复时不跳帧");
});

test("small controls do not stack their own backdrop-filter layers", () => {
  const ruleBody = (css, selector) => {
    const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const match = new RegExp(`(?:^|\\n)${escaped}\\s*\\{([^}]*)\\}`).exec(css);
    assert.ok(match, `应找到 ${selector} 规则`);
    return match[1];
  };
  const controls = fs.readFileSync(path.join(SRC_DIR, "styles/02-controls.css"), "utf8");
  const pages = fs.readFileSync(path.join(SRC_DIR, "styles/07-pages.css"), "utf8");
  const inlineCss = fs.readFileSync(path.join(SRC_DIR, "styles/10-component-inline.css"), "utf8");
  const twin = fs.readFileSync(path.join(SRC_DIR, "styles/11-twin.css"), "utf8");
  for (const [css, selector] of [
    [controls, ".btn"],
    [controls, ".ghost-button"],
    [controls, ".chamber-viewport"],
    [pages, ".ob-monitor .job-dispatch-card"],
    [pages, ".ob-tbl"],
    [pages, ".ob-tbl thead th"],
    [pages, ".ob-chip"],
    [inlineCss, ".voice-private-more"],
    [twin, ".twin-metric-box"],
    [twin, ".twin-pins-box"],
  ]) {
    assert.doesNotMatch(ruleBody(css, selector), /backdrop-filter\s*:/, `${selector} 不再单独做毛玻璃（每个实例一个模糊图层）`);
  }

  // 外层壳与主卡片保留曜石毛玻璃，噪点层改为静态平铺不走 feTurbulence / mix-blend-mode
  const base = fs.readFileSync(path.join(SRC_DIR, "styles/01-base.css"), "utf8");
  const shell = fs.readFileSync(path.join(SRC_DIR, "styles/06-shell.css"), "utf8");
  assert.match(ruleBody(base, ".hud-card"), /backdrop-filter:\s*blur\(11px\)/);
  assert.match(ruleBody(shell, ".ob-side"), /backdrop-filter:\s*blur\(12px\)/);
  assert.match(ruleBody(shell, ".ob-top"), /backdrop-filter:\s*blur\(12px\)/);
  assert.doesNotMatch(ruleBody(base, ".cyber-noise-overlay"), /feTurbulence|mix-blend-mode/, "噪点层不得使用实时 SVG 滤镜或 overlay 混合模式");

  // MossEye 将呼吸光晕、离线 z 漂浮与逐帧切换挂在 HTML <span> 层上，避免 SVG 子节点变换触发主线程重排
  const eyeSrc = fs.readFileSync(path.join(SRC_DIR, "components/MossEye.jsx"), "utf8");
  assert.match(eyeSrc, /<span className="moss-eye-halo"\s*\/>/);
  assert.match(eyeSrc, /<span className="moss-eye-z-layer">/);
  assert.doesNotMatch(eyeSrc, /<circle className="moss-eye-halo"/);
});
