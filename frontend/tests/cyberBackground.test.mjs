// 新外壳移除了动态背景与卡片聚光；仍保留渲染性能守门：小控件与滚动卡片不单独做毛玻璃，MossEye 分层结构不变。
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const TEST_DIR = path.dirname(fileURLToPath(import.meta.url));
const SRC_DIR = path.resolve(TEST_DIR, "../src");

test("新外壳不再挂载动态背景与卡片聚光，顶栏不设置会建立层叠上下文的滤镜或变换", () => {
  const mainSrc = fs.readFileSync(path.join(SRC_DIR, "main.jsx"), "utf8");
  const appShellSrc = fs.readFileSync(path.join(SRC_DIR, "app/AppShell.jsx"), "utf8");
  for (const src of [mainSrc, appShellSrc]) {
    assert.doesNotMatch(src, /CyberBackground|installCardSpotlight|SideNav|Navbar/, "旧侧栏、旧顶栏、动态背景与聚光已移除");
  }
  const shellCss = fs.readFileSync(path.join(SRC_DIR, "ui/shell.css"), "utf8");
  const topBlock = shellCss.match(/\.m-top\s*\{([^}]*)\}/)?.[1] || "";
  assert.ok(topBlock, "ui/shell.css 应定义 .m-top");
  assert.doesNotMatch(topBlock, /backdrop-filter|transform|filter\s*:|z-index/, "顶栏 .m-top 不得建立独立层叠上下文");
});

test("small controls and scrolling cards do not stack backdrop-filter layers and MossEye keeps HTML layers", () => {
  const ruleBody = (css, selector) => {
    const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const match = new RegExp(`(?:^|\\n)${escaped}\\s*\\{([^}]*)\\}`).exec(css);
    assert.ok(match, `应找到 ${selector} 规则`);
    return match[1];
  };
  const base = fs.readFileSync(path.join(SRC_DIR, "styles/01-base.css"), "utf8");
  const controls = fs.readFileSync(path.join(SRC_DIR, "styles/02-controls.css"), "utf8");
  const consoleCss = fs.readFileSync(path.join(SRC_DIR, "styles/05-console.css"), "utf8");
  const shell = fs.readFileSync(path.join(SRC_DIR, "styles/06-shell.css"), "utf8");
  const pages = fs.readFileSync(path.join(SRC_DIR, "styles/07-pages.css"), "utf8");
  const inlineCss = fs.readFileSync(path.join(SRC_DIR, "styles/10-component-inline.css"), "utf8");
  const twin = fs.readFileSync(path.join(SRC_DIR, "styles/11-twin.css"), "utf8");
  for (const [css, selector] of [
    [base, ".hud-card"],
    [shell, ".ob-side"],
    [consoleCss, ".bottom-drawer"],
    [pages, ".ob-rail .bottom-drawer"],
    [controls, ".btn"],
    [controls, ".ghost-button"],
    [controls, ".chamber-viewport"],
    [pages, ".ob-monitor .job-dispatch-card"],
    [pages, ".ob-tbl"],
    [pages, ".ob-tbl thead th"],
    [pages, ".ob-chip"],
    [inlineCss, ".voice-private-more"],
    [twin, ".twin-mode-tabs"],
    [twin, ".twin-metric-box"],
    [twin, ".twin-pins-box"],
  ]) {
    assert.doesNotMatch(ruleBody(css, selector), /backdrop-filter\s*:/, `${selector} 不再单独做毛玻璃`);
  }

  assert.doesNotMatch(ruleBody(base, ".cyber-noise-overlay"), /feTurbulence|mix-blend-mode/, "噪点层不得使用实时 SVG 滤镜或 overlay 混合模式");

  // MossEye 将呼吸光晕、离线 z 漂浮与逐帧切换挂在 HTML <span> 层上，避免 SVG 子节点变换触发主线程重排
  const eyeSrc = fs.readFileSync(path.join(SRC_DIR, "components/MossEye.jsx"), "utf8");
  assert.match(eyeSrc, /<span className="moss-eye-halo"\s*\/>/);
  assert.match(eyeSrc, /<span className="moss-eye-z-layer">/);
  assert.doesNotMatch(eyeSrc, /<circle className="moss-eye-halo"/);
});
