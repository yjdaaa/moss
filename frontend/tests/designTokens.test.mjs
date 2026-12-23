// 全站字号阶梯与圆角令牌（融合技术书 r132）。
// 说明 / 状态 / 正文只留 12 / 13 / 14，卡片 12、控件 8。
// 大于 14px 的标题和指标、胶囊、正圆、2–4px 细轨与小勾选框不在收口范围内。
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const SRC_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../src");
const STYLES_DIR = path.join(SRC_DIR, "styles");

const FONT_TOKEN = /^var\(\s*--ob-text-(?:caption|sub|body)\s*\)$/;
const RADIUS_ATOM = /^(?:0|0px|2px|3px|4px|8px|12px|999px|9999px|50%|inherit|var\(\s*--ob-radius(?:-card|-control)?\s*\))$/;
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

test("字号与圆角令牌定义在基础样式里", () => {
  const css = fs.readFileSync(path.join(STYLES_DIR, "01-base.css"), "utf8");
  assert.match(css, /--ob-text-caption:\s*12px;/);
  assert.match(css, /--ob-text-sub:\s*13px;/);
  assert.match(css, /--ob-text-body:\s*14px;/);
  assert.match(css, /--ob-radius-card:\s*12px;/);
  assert.match(css, /--ob-radius-control:\s*8px;/);
  assert.match(css, /--ob-radius:\s*var\(--ob-radius-card\);/);
});

test("样式分片不再出现碎字号和中间圆角", () => {
  const violations = [];
  for (const name of fs.readdirSync(STYLES_DIR).filter((file) => file.endsWith(".css"))) {
    const css = fs.readFileSync(path.join(STYLES_DIR, name), "utf8");
    violations.push(...fontViolations(`styles/${name}`, css), ...radiusViolations(`styles/${name}`, css));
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
