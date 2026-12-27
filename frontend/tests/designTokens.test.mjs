// 全站字号阶梯与圆角令牌（融合技术书 r132）。
// 说明 / 状态 / 正文只留 12 / 13 / 14，卡片 12、控件 8。
// 大于 14px 的标题和指标、胶囊、正圆、2–4px 细轨与小勾选框不在收口范围内。
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const SRC_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../src");
const UI_DIR = path.join(SRC_DIR, "ui");

const FONT_TOKEN = /^var\(\s*(?:--ob-text-(?:caption|sub|body)|--m-fs-[a-z0-9-]+)\s*\)$/;
const RADIUS_ATOM = /^(?:0|0px|2px|3px|4px|8px|12px|999px|9999px|50%|inherit|var\(\s*(?:--ob-radius(?:-card|-control)?|--m-r-[a-z0-9-]+)\s*\))$/;
const UI_FONT_TOKEN = /^(?:inherit|var\(\s*--m-fs-[a-z0-9-]+\s*\))$/;
const UI_RADIUS_ATOM = /^(?:0|0px|50%|999px|inherit|var\(\s*--m-r-[a-z0-9-]+\s*\))$/;
const UI_COLOR_LITERAL = /#[0-9a-fA-F]{3,8}\b|\b(?:rgba?|hsla?|oklch|oklab|lch|lab)\s*\(/g;
const FONT_PRELUDE = /^(?:normal|italic|oblique|small-caps|bold|bolder|lighter|[1-9]00|ultra-condensed|extra-condensed|condensed|semi-condensed|semi-expanded|expanded|extra-expanded|ultra-expanded)$/;
const FONT_ENTIRE = /^(?:inherit|initial|unset|revert|revert-layer)$/;

function skipQuoted(text, start) {
  const quote = text[start];
  let i = start + 1;
  while (i < text.length) {
    if (text[i] === "\\") {
      i += 2;
      continue;
    }
    if (text[i] === quote) return i + 1;
    i += 1;
  }
  return i;
}

// 模板插值里的 `}` 才结束；字符串、注释和嵌套模板里的括号不计。
function skipBalanced(text, start) {
  let depth = 1;
  let i = start;
  while (i < text.length && depth > 0) {
    const c = text[i];
    const next = text[i + 1];
    if (c === "/" && next === "/" && text[i - 1] !== ":" && text[i - 1] !== "\\") {
      const nl = text.indexOf("\n", i);
      i = nl === -1 ? text.length : nl;
      continue;
    }
    if (c === "/" && next === "*") {
      const close = text.indexOf("*/", i + 2);
      i = close === -1 ? text.length : close + 2;
      continue;
    }
    if (c === "'" || c === '"' || c === "`") {
      i = skipLiteral(text, i);
      continue;
    }
    if (c === "{") depth += 1;
    else if (c === "}") depth -= 1;
    i += 1;
  }
  return i;
}

function skipLiteral(text, start) {
  if (text[start] !== "`") return skipQuoted(text, start);
  let i = start + 1;
  while (i < text.length) {
    if (text[i] === "\\") {
      i += 2;
      continue;
    }
    if (text[i] === "`") return i + 1;
    if (text[i] === "$" && text[i + 1] === "{") {
      i = skipBalanced(text, i + 2);
      continue;
    }
    i += 1;
  }
  return i;
}

// 剥注释时整段跳过引号和模板字面量，避免字符串里的 `/*`（如 scripts/laser-bench/*）把后面的源码吞掉。
// 模板 ${} 里仍是代码，其中的注释照剥。
function copyLiteral(text, start) {
  if (text[start] !== "`") {
    const end = skipQuoted(text, start);
    return { chunk: text.slice(start, end), end };
  }
  let out = "`";
  let i = start + 1;
  while (i < text.length) {
    if (text[i] === "\\") {
      out += text.slice(i, i + 2);
      i += 2;
      continue;
    }
    if (text[i] === "`") {
      out += "`";
      return { chunk: out, end: i + 1 };
    }
    if (text[i] === "$" && text[i + 1] === "{") {
      const inner = stripCode(text, i + 2, true);
      out += `\${${inner.chunk}}`;
      i = inner.end;
      continue;
    }
    out += text[i];
    i += 1;
  }
  return { chunk: out, end: i };
}

function stripCode(text, start, stopAtBrace) {
  let out = "";
  let i = start;
  let depth = 0;
  while (i < text.length) {
    const c = text[i];
    const next = text[i + 1];
    if (c === "/" && next === "/" && text[i - 1] !== ":" && text[i - 1] !== "\\") {
      const nl = text.indexOf("\n", i);
      i = nl === -1 ? text.length : nl;
      continue;
    }
    if (c === "/" && next === "*") {
      const close = text.indexOf("*/", i + 2);
      out += " ";
      i = close === -1 ? text.length : close + 2;
      continue;
    }
    if (c === "'" || c === '"' || c === "`") {
      const lit = copyLiteral(text, i);
      out += lit.chunk;
      i = lit.end;
      continue;
    }
    if (stopAtBrace && c === "{") {
      depth += 1;
      out += c;
      i += 1;
      continue;
    }
    if (stopAtBrace && c === "}") {
      if (depth === 0) return { chunk: out, end: i + 1 };
      depth -= 1;
    }
    out += c;
    i += 1;
  }
  return { chunk: out, end: i };
}

function stripComments(text) {
  return stripCode(text, 0, false).chunk;
}

function literalSpans(text) {
  const spans = [];
  let i = 0;
  while (i < text.length) {
    if (text[i] === "'" || text[i] === '"' || text[i] === "`") {
      const end = skipLiteral(text, i);
      spans.push([i, end]);
      i = Math.max(end, i + 1);
      continue;
    }
    i += 1;
  }
  return spans;
}

function inLiteral(spans, index) {
  for (const [start, end] of spans) {
    if (index < start) return false;
    if (index < end) return true;
  }
  return false;
}

function matchesOutsideLiterals(text, regex) {
  const spans = literalSpans(text);
  const hits = [];
  for (const match of text.matchAll(regex)) {
    if (!inLiteral(spans, match.index)) hits.push(match);
  }
  return hits;
}

function declaredFontViolations(rel, raw) {
  const value = raw.replace(/\s*!important\s*$/, "").trim().replace(/^["']|["']$/g, "");
  if (FONT_TOKEN.test(value)) return [];
  const size = value.match(/^(-?\d+(?:\.\d+)?)px$/);
  if (!size) return [`${rel}: 无法识别的字号 ${value}`];
  const px = Number(size[1]);
  if (px === 12 || px === 13 || px === 14 || px >= 15) return [];
  return [`${rel}: 字号 ${value} 不在 12/13/14 阶梯内`];
}

function shorthandFontViolations(rel, raw) {
  const value = raw.replace(/\s*!important\s*$/, "").trim();
  if (FONT_ENTIRE.test(value) || FONT_TOKEN.test(value)) return [];
  const tokens = value.match(/"[^"]*"|'[^']*'|\S+/g) || [];
  let i = 0;
  while (i < tokens.length && FONT_PRELUDE.test(tokens[i])) i += 1;
  const sizeToken = tokens[i];
  if (!sizeToken) return [`${rel}: 无法识别的字号 ${value}`];
  return declaredFontViolations(rel, sizeToken.split("/")[0]);
}

function fontViolations(rel, text) {
  const css = stripComments(text);
  const out = [];
  for (const match of matchesOutsideLiterals(css, /(?:font-size|fontSize)\s*:\s*([^;}\n]+)/g)) {
    out.push(...declaredFontViolations(rel, match[1]));
  }
  for (const match of matchesOutsideLiterals(css, /(^|[^\w-])font\s*:\s*([^;}\n]+)/g)) {
    out.push(...shorthandFontViolations(rel, match[2]));
  }
  return out;
}

function radiusAtomsRejected(raw) {
  const atoms = raw.split(/[\s/]+/).filter(Boolean);
  return atoms.length === 0 || atoms.some((atom) => !RADIUS_ATOM.test(atom));
}

function radiusViolations(rel, text) {
  const css = stripComments(text);
  const out = [];
  for (const match of matchesOutsideLiterals(css, /border(?:-[a-z]+)*-radius\s*:\s*([^;}\n]+)/g)) {
    const raw = match[1].replace(/\s*!important\s*$/, "").trim();
    if (radiusAtomsRejected(raw)) out.push(`${rel}: 圆角 ${raw}`);
  }
  return out;
}

function readJsValue(text, i) {
  const c = text[i];
  if (c === "`") return { kind: "template" };
  if (c === '"' || c === "'") {
    const end = skipQuoted(text, i);
    return { kind: "string", raw: text.slice(i + 1, Math.max(i + 1, end - 1)) };
  }
  const num = /^-?\d+(?:\.\d+)?/.exec(text.slice(i));
  if (!num) return null;
  const next = text[i + num[0].length] ?? "";
  if (/[A-Za-z_$]/.test(next)) return null;
  return { kind: "number", raw: num[0] };
}

function judgeJsxFont(value) {
  if (value.kind === "template") return "内联字号无法静态校验";
  const raw = value.kind === "number" ? `${value.raw}px` : value.raw.trim();
  if (FONT_TOKEN.test(raw)) return null;
  const size = raw.match(/^(-?\d+(?:\.\d+)?)px$/);
  if (!size) return `内联字号 ${raw}`;
  const px = Number(size[1]);
  if (px === 12 || px === 13 || px === 14 || px >= 15) return null;
  return `内联字号 ${raw}`;
}

function judgeJsxRadius(value) {
  if (value.kind === "template") return "内联圆角无法静态校验";
  const raw = value.kind === "number" ? `${value.raw}px` : value.raw.trim();
  if (radiusAtomsRejected(raw)) return `内联圆角 ${raw}`;
  return null;
}

function jsxPropViolations(rel, source, prop, judge) {
  const text = stripComments(source);
  const out = [];
  for (const match of matchesOutsideLiterals(text, new RegExp(`(?:^|[^\\w-])${prop}\\s*:`, "g"))) {
    let i = match.index + match[0].length;
    while (i < text.length && /\s/.test(text[i])) i += 1;
    const value = readJsValue(text, i);
    if (!value) continue;
    const reason = judge(value);
    if (reason) out.push(`${rel}: ${reason}`);
  }
  return out;
}

function jsxFontViolations(rel, source) {
  return jsxPropViolations(rel, source, "fontSize", judgeJsxFont);
}

function jsxRadiusViolations(rel, source) {
  return jsxPropViolations(rel, source, "borderRadius", judgeJsxRadius);
}

function walk(dir, acc = []) {
  for (const name of fs.readdirSync(dir)) {
    const full = path.join(dir, name);
    if (fs.statSync(full).isDirectory()) walk(full, acc);
    else if (/\.(js|jsx)$/.test(name)) acc.push(full);
  }
  return acc;
}

function walkCss(dir, acc = []) {
  if (!fs.existsSync(dir)) return acc;
  for (const name of fs.readdirSync(dir)) {
    const full = path.join(dir, name);
    if (fs.statSync(full).isDirectory()) walkCss(full, acc);
    else if (name.endsWith(".css")) acc.push(full);
  }
  return acc;
}

function uiFontViolations(rel, text) {
  const css = stripComments(text);
  const out = [];
  for (const match of matchesOutsideLiterals(css, /(?:^|[^\w-])font-size\s*:\s*([^;}\n]+)/g)) {
    const val = match[1].replace(/\s*!important\s*$/, "").trim();
    if (!UI_FONT_TOKEN.test(val)) out.push(`${rel}: 新样式字号只准用 var(--m-fs-*)，发现 ${val}`);
  }
  for (const match of matchesOutsideLiterals(css, /(^|[^\w-])font\s*:\s*([^;}\n]+)/g)) {
    const val = match[2].replace(/\s*!important\s*$/, "").trim();
    if (FONT_ENTIRE.test(val)) continue;
    const tokens = val.match(/"[^"]*"|'[^']*'|\S+/g) || [];
    let i = 0;
    while (i < tokens.length && FONT_PRELUDE.test(tokens[i])) i += 1;
    const sizeToken = (tokens[i] || "").split("/")[0];
    if (!UI_FONT_TOKEN.test(sizeToken)) out.push(`${rel}: 新样式 font 简写字号只准用 var(--m-fs-*)，发现 ${val}`);
  }
  return out;
}

function uiRadiusViolations(rel, text) {
  const css = stripComments(text);
  const out = [];
  for (const match of matchesOutsideLiterals(css, /border(?:-[a-z]+)*-radius\s*:\s*([^;}\n]+)/g)) {
    const raw = match[1].replace(/\s*!important\s*$/, "").trim();
    const atoms = raw.split(/[\s/]+/).filter(Boolean);
    if (atoms.length === 0 || atoms.some((atom) => !UI_RADIUS_ATOM.test(atom))) {
      out.push(`${rel}: 新样式圆角只准用 var(--m-r-*)/0/50%/999px/inherit，发现 ${raw}`);
    }
  }
  return out;
}

function uiColorLiteralViolations(rel, text) {
  if (rel === "ui/tokens.css") return [];
  const css = stripComments(text);
  const out = [];
  for (const match of css.matchAll(UI_COLOR_LITERAL)) {
    out.push(`${rel}: 颜色字面量只准出现在 ui/tokens.css，发现 ${match[0]}`);
  }
  return out;
}

function parseTokenBlocks(css) {
  const clean = stripComments(css).replace(/@font-face\s*\{[^}]*\}/g, "");
  const blocks = [];
  for (const match of clean.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    const selector = match[1].trim().replace(/\s+/g, " ");
    const vars = new Map();
    for (const decl of match[2].matchAll(/(--m-[a-z0-9-]+)\s*:\s*([^;]+);/g)) {
      vars.set(decl[1], decl[2].trim());
    }
    if (vars.size > 0) blocks.push({ selector, vars });
  }
  return blocks;
}

function parseColor(raw) {
  const s = String(raw || "").trim();
  const hex = s.match(/^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6})$/);
  if (hex) {
    const h = hex[1].length === 3
      ? hex[1].split("").map((c) => c + c).join("")
      : hex[1];
    return {
      r: Number.parseInt(h.slice(0, 2), 16),
      g: Number.parseInt(h.slice(2, 4), 16),
      b: Number.parseInt(h.slice(4, 6), 16),
      a: 1,
    };
  }
  const rgba = s.match(/^rgba?\(\s*(\d+(?:\.\d+)?)\s*,\s*(\d+(?:\.\d+)?)\s*,\s*(\d+(?:\.\d+)?)(?:\s*,\s*(\d*(?:\.\d+)?))?\s*\)$/);
  if (rgba) {
    return {
      r: Number(rgba[1]),
      g: Number(rgba[2]),
      b: Number(rgba[3]),
      a: rgba[4] === undefined ? 1 : Number(rgba[4]),
    };
  }
  return null;
}

function compositeOver(fg, bg) {
  const a = fg.a;
  return {
    r: fg.r * a + bg.r * (1 - a),
    g: fg.g * a + bg.g * (1 - a),
    b: fg.b * a + bg.b * (1 - a),
    a: 1,
  };
}

function relativeLuminance(rgb) {
  const toLinear = (c) => {
    const v = c / 255;
    return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * toLinear(rgb.r) + 0.7152 * toLinear(rgb.g) + 0.0722 * toLinear(rgb.b);
}

function contrastRatio(fgRaw, bgRaw, baseRaw) {
  const base = parseColor(baseRaw);
  let bg = parseColor(bgRaw);
  let fg = parseColor(fgRaw);
  assert.ok(base && bg && fg, `无法解析颜色组合 fg=${fgRaw} bg=${bgRaw} base=${baseRaw}`);
  if (bg.a < 1) bg = compositeOver(bg, base);
  if (fg.a < 1) fg = compositeOver(fg, bg);
  const l1 = relativeLuminance(fg);
  const l2 = relativeLuminance(bg);
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

test("字号与圆角令牌定义在 src/ui/tokens.css 里，旧 src/styles 分片已删除", () => {
  assert.equal(fs.existsSync(path.join(SRC_DIR, "styles")), false, "旧样式分片目录 src/styles 已全部清理");
  assert.equal(fs.existsSync(path.join(SRC_DIR, "styles.css")), false, "旧样式入口 src/styles.css 已删除");
  const css = fs.readFileSync(path.join(UI_DIR, "tokens.css"), "utf8");
  assert.match(css, /--m-fs-12:\s*12px;/);
  assert.match(css, /--m-fs-13:\s*13px;/);
  assert.match(css, /--m-fs-14:\s*14px;/);
  assert.match(css, /--m-r-card:\s*13px;/);
  assert.match(css, /--m-r-ctl:\s*12px;/);
  assert.match(css, /--m-r-in:\s*8px;/);
});

test("功能域与共享样式不再出现碎字号或小于 12px 的可读文字", () => {
  const violations = [];
  for (const dir of ["features", "shared"]) {
    for (const file of walkCss(path.join(SRC_DIR, dir))) {
      const rel = path.relative(SRC_DIR, file).replace(/\\/g, "/");
      const css = fs.readFileSync(file, "utf8");
      violations.push(...fontViolations(rel, css));
    }
  }
  assert.deepEqual(violations, [], violations.join("\n"));
});

test("JSX 内联字号与圆角不再越出白名单", () => {
  const violations = [];
  for (const file of walk(SRC_DIR)) {
    const rel = path.relative(SRC_DIR, file);
    const text = fs.readFileSync(file, "utf8");
    violations.push(...jsxFontViolations(rel, text), ...jsxRadiusViolations(rel, text));
  }
  assert.deepEqual(violations, [], violations.join("\n"));
});

test("数字、模板字符串、JSX 圆角、font 简写和字符串里的注释都能被拦住", () => {
  const jsx = [
    'const path = "scripts/laser-bench/*";',
    "const styles = {",
    "  fontSize: 10,",
    "  fontSize: `${n}px`,",
    "  fontSize: \"12px\",",
    "  borderRadius: 6,",
    "  borderRadius: \"6px\",",
    "  borderRadius: \"8px\",",
    "  fontSize: \"10px\",",
    "};",
    'const closer = "*/";',
  ].join("\n");
  assert.deepEqual(jsxFontViolations("sample.jsx", jsx), [
    "sample.jsx: 内联字号 10px",
    "sample.jsx: 内联字号无法静态校验",
    "sample.jsx: 内联字号 10px",
  ]);
  assert.deepEqual(jsxRadiusViolations("sample.jsx", jsx), [
    "sample.jsx: 内联圆角 6px",
    "sample.jsx: 内联圆角 6px",
  ]);
  assert.deepEqual(jsxRadiusViolations("radius.jsx", "const styles = { borderRadius: `${n}px` };"), [
    "radius.jsx: 内联圆角无法静态校验",
  ]);
  assert.deepEqual(fontViolations("sample.css", ".a { font: 600 10px/1.2 sans-serif; }"), [
    "sample.css: 字号 10px 不在 12/13/14 阶梯内",
  ]);
  assert.deepEqual(fontViolations("half.css", ".a { font: 600 10.5px/1.2 sans-serif; }"), [
    "half.css: 字号 10.5px 不在 12/13/14 阶梯内",
  ]);
  assert.deepEqual(fontViolations("eye.css", ".moss-eye-z { font: 700 18px var(--ob-font); fill: #cbd5e1; }"), []);
  assert.deepEqual(fontViolations("ok.css", ".a { font: inherit; font-size: var(--ob-text-body); }"), []);
  assert.deepEqual(radiusViolations("r.css", ".a { border-radius: 12px; }"), []);
  assert.deepEqual(radiusViolations("bad.css", ".a { border-radius: 6px; }"), ["bad.css: 圆角 6px"]);
});

test("新样式目录 src/ui 严格遵守字号令牌、圆角令牌与颜色集中声明规则", () => {
  const cssFiles = walkCss(UI_DIR);
  assert.ok(cssFiles.length >= 2, "src/ui 下应包含新样式文件");
  const violations = [];
  for (const file of cssFiles) {
    const rel = path.relative(SRC_DIR, file).replace(/\\/g, "/");
    const css = fs.readFileSync(file, "utf8");
    violations.push(
      ...uiFontViolations(rel, css),
      ...uiRadiusViolations(rel, css),
      ...uiColorLiteralViolations(rel, css),
    );
  }
  assert.deepEqual(violations, [], violations.join("\n"));

  const tokensCss = fs.readFileSync(path.join(UI_DIR, "tokens.css"), "utf8");
  for (const match of stripComments(tokensCss).matchAll(/(--m-fs-[a-z0-9-]+)\s*:\s*([^;]+);/g)) {
    const px = match[2].trim().match(/^(\d+)px$/);
    assert.ok(px && Number(px[1]) >= 12, `新字号令牌 ${match[1]} 必须为 ≥12 的整数 px，发现 ${match[2]}`);
  }
});

test("新样式五套颜色令牌集合一致，且正文/说明/主按钮/急停对比度均 ≥4.5", () => {
  const tokensCss = fs.readFileSync(path.join(UI_DIR, "tokens.css"), "utf8");
  const blocks = parseTokenBlocks(tokensCss);
  const bySelector = (sel) => {
    const found = blocks.find((b) => b.selector === sel);
    assert.ok(found, `tokens.css 缺少主题块 ${sel}`);
    return found.vars;
  };

  const light = bySelector(':root, html[data-theme="light"]');
  const deskDark = bySelector('html[data-theme="dark"]');
  const phoneDark = bySelector('html[data-theme="dark"].is-phone');
  const deskRaised = bySelector('html[data-theme="dark"] .m-raised');
  const phoneRaised = bySelector('html[data-theme="dark"].is-phone .m-raised');

  const lightKeys = [...light.keys()].sort();
  assert.deepEqual([...deskDark.keys()].sort(), lightKeys, "电脑深色颜色变量集合须与浅色一致");
  assert.deepEqual([...phoneDark.keys()].sort(), lightKeys, "手机深色颜色变量集合须与浅色一致");
  for (const [label, raised] of [["电脑深色弹层", deskRaised], ["手机深色弹层", phoneRaised]]) {
    const extra = [...raised.keys()].filter((k) => !light.has(k));
    assert.deepEqual(extra, [], `${label} 出现基础主题未定义的变量：${extra.join(", ")}`);
  }

  const effectiveThemes = [
    ["浅色", new Map(light)],
    ["电脑深色", new Map(deskDark)],
    ["手机深色", new Map(phoneDark)],
    ["电脑深色·弹层", new Map([...deskDark, ...deskRaised])],
    ["手机深色·弹层", new Map([...phoneDark, ...phoneRaised])],
  ];
  const pairs = [
    ["正文/页底", "--m-ink", "--m-bg"],
    ["正文/卡片", "--m-ink", "--m-surface"],
    ["正文/次表面", "--m-ink", "--m-surface-2"],
    ["次正文/卡片", "--m-ink-2", "--m-surface"],
    ["次正文/填充", "--m-ink-2", "--m-fill"],
    ["说明/页底", "--m-muted", "--m-bg"],
    ["说明/卡片", "--m-muted", "--m-surface"],
    ["说明/次表面", "--m-muted", "--m-surface-2"],
    ["主按钮", "--m-primary-ink", "--m-primary"],
    ["急停", "--m-on-red", "--m-red"],
    ["急停悬停", "--m-on-red", "--m-red-h"],
    ["成功字/成功底", "--m-green-ink", "--m-green-soft"],
    ["成功字/卡片", "--m-green-ink", "--m-surface"],
    ["提醒字/提醒底", "--m-amber-ink", "--m-amber-soft"],
    ["提醒字/卡片", "--m-amber-ink", "--m-surface"],
    ["错误字/错误底", "--m-red-ink", "--m-red-soft"],
    ["错误字/卡片", "--m-red-ink", "--m-surface"],
    ["强调色/卡片", "--m-acc", "--m-surface"],
    ["强调色/页底", "--m-acc", "--m-bg"],
  ];

  const failures = [];
  for (const [themeName, map] of effectiveThemes) {
    const baseBg = map.get("--m-bg");
    for (const [label, fgKey, bgKey] of pairs) {
      const ratio = contrastRatio(map.get(fgKey), map.get(bgKey), baseBg);
      if (ratio < 4.5) {
        failures.push(`${themeName} ${label} (${fgKey}=${map.get(fgKey)} on ${bgKey}=${map.get(bgKey)}): ${ratio.toFixed(2)} < 4.5`);
      }
    }
  }
  assert.deepEqual(failures, [], `对比度不足：\n${failures.join("\n")}`);
});
