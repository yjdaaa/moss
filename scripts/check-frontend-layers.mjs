#!/usr/bin/env node
// 前端单向引用层级门禁：
//   允许方向：app -> features -> shared（以及各层内部互引）
//   禁止方向：
//     1. features/<A> 禁止引用 features/<B>（A !== B）
//     2. shared 禁止引用 features/** 或 app/**
//     3. features/** 禁止引用 app/**（含 pages/**、main.jsx）
//     4. 禁止在 frontend/src/ 顶层（除 main.jsx）或已清空的 frontend/src/components/ 放置新源码文件
//     5. 禁止非 ui/gallery/** 源码引用 ui/gallery/**（样张目录内部豁免向外引用，但不得被外部借道中转）
//   既有反向引用登记在 scripts/frontend-layers-allowlist.json（现已清零），清一条删一条、绝不允许新增一条；
//   扫描 frontend/src/**/*.{js,jsx,mjs,cjs,ts,tsx}（跳过 .d.ts），忽略第三方 npm 包。
// 用法：
//   node scripts/check-frontend-layers.mjs
//   node scripts/check-frontend-layers.mjs --update-allowlist
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, realpathSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, posix as posixPath, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const ALLOWLIST_REL_PATH = "scripts/frontend-layers-allowlist.json";
export const FRONTEND_SRC_PREFIX = "frontend/src/";
export const GALLERY_PREFIX = "frontend/src/ui/gallery/";

export const SHARED_DIRS = Object.freeze(
  new Set([
    "shared",
    "ui",
    "api",
    "state",
    "engrave",
    "jobs",
    "materials",
    "approvals",
    "twin",
    "voiceState",
  ]),
);

const FRONTEND_SOURCE_EXT_RE = /\.(?:js|jsx|mjs|cjs|ts|tsx)$/i;
const DTS_EXT_RE = /\.d\.[cm]?ts$/i;
const ASSET_EXT_RE = /\.(css|scss|less|svg|png|jpe?g|webp|gif|ico|json|woff2?|ttf|otf|html|mp3|wav|ogg)$/i;
const REGEX_PREV_PUNCTS = new Set(["(", "[", "{", ",", ";", ":", "=", "?", "!", "&", "|", "^", "~", "+", "-", "*", "%", ">"]);
const REGEX_PREV_KEYWORDS = new Set([
  "return",
  "case",
  "throw",
  "in",
  "of",
  "typeof",
  "void",
  "delete",
  "new",
  "yield",
  "await",
  "else",
  "do",
]);
const GIT_MAX_BUFFER = 64 * 1024 * 1024;

export function normalizeRelPath(relPath) {
  return String(relPath).replace(/\\/g, "/").replace(/^\.\//, "");
}

/** 判断相对路径是否为受检前端源码文件（支持 js/jsx/mjs/cjs/ts/tsx，跳过 .d.ts 类型声明）。 */
export function isFrontendSourceFile(relPath) {
  const norm = normalizeRelPath(relPath);
  return FRONTEND_SOURCE_EXT_RE.test(norm) && !DTS_EXT_RE.test(norm);
}

/** 将 frontend/src/** 路径归类到前端分层；非 frontend/src/** 返回 null。 */
export function classifyFrontendLayer(relPath) {
  const norm = normalizeRelPath(relPath);
  if (!norm.startsWith(FRONTEND_SRC_PREFIX)) return null;
  if (norm === "frontend/src/ui/gallery" || norm.startsWith(GALLERY_PREFIX)) {
    return { layer: "gallery", exempt: true };
  }
  const sub = norm.slice(FRONTEND_SRC_PREFIX.length);
  if (sub === "main.jsx" || sub.startsWith("app/") || sub.startsWith("pages/")) {
    return { layer: "app" };
  }
  if (sub.startsWith("features/")) {
    const parts = sub.split("/");
    if (parts.length >= 3 && parts[1]) {
      return { layer: "feature", feature: parts[1] };
    }
    return { layer: "feature-root" };
  }
  const slashIdx = sub.indexOf("/");
  if (slashIdx === -1) {
    return { layer: "legacy-root" };
  }
  const topDir = sub.slice(0, slashIdx);
  if (SHARED_DIRS.has(topDir)) {
    return { layer: "shared" };
  }
  if (topDir === "components") {
    return { layer: "legacy-components" };
  }
  return { layer: "unknown", topDir };
}

function tryReadRegexEnd(code, start) {
  let i = start + 1;
  let inClass = false;
  while (i < code.length) {
    const ch = code[i];
    if (ch === "\n" || ch === "\r") return -1;
    if (ch === "\\") {
      i += 2;
      continue;
    }
    if (inClass) {
      if (ch === "]") inClass = false;
      i += 1;
      continue;
    }
    if (ch === "[") {
      inClass = true;
      i += 1;
      continue;
    }
    if (ch === "/") {
      i += 1;
      while (i < code.length && /[A-Za-z]/.test(code[i])) i += 1;
      return i;
    }
    i += 1;
  }
  return -1;
}

/** 将 JS/JSX 源码扫描为结构化 token 流（跳过注释、模板文本、正则与字面量内伪 import）。 */
function tokenizeJsForImports(code) {
  const tokens = [];
  let i = 0;
  const n = code.length;
  let line = 1;
  let braceDepth = 0;
  // 记录模板字符串 ${...} 外层进入时的 braceDepth，匹配到对应 } 后继续扫模板文本
  const templateBraceStack = [];

  const scanTemplateTail = (isHead) => {
    const startLine = line;
    let val = "";
    while (i < n) {
      const ch = code[i];
      if (ch === "\\") {
        if (code[i + 1] === "\n") {
          line += 1;
          i += 2;
          continue;
        }
        if (code[i + 1] === "\r" && code[i + 2] === "\n") {
          line += 1;
          i += 3;
          continue;
        }
        if (i + 1 < n) {
          if (isHead) val += code[i + 1];
          i += 2;
          continue;
        }
      }
      if (ch === "`") {
        i += 1;
        tokens.push(isHead ? { type: "template-literal", value: val, line: startLine } : { type: "template", line: startLine });
        return;
      }
      if (ch === "$" && code[i + 1] === "{") {
        tokens.push({ type: "template", line: startLine });
        i += 2;
        braceDepth += 1;
        templateBraceStack.push(braceDepth);
        tokens.push({ type: "punct", value: "{", line, depth: braceDepth });
        return;
      }
      if (ch === "\n") line += 1;
      if (isHead) val += ch;
      i += 1;
    }
    tokens.push({ type: "template", line: startLine });
  };

  while (i < n) {
    const ch = code[i];
    const next = code[i + 1];

    if (ch === "\n") {
      line += 1;
      i += 1;
      continue;
    }
    if (ch === " " || ch === "\t" || ch === "\r" || ch === "\f") {
      i += 1;
      continue;
    }
    if (ch === "/" && next === "/") {
      i += 2;
      while (i < n && code[i] !== "\n") i += 1;
      continue;
    }
    if (ch === "/" && next === "*") {
      i += 2;
      while (i < n && !(code[i] === "*" && code[i + 1] === "/")) {
        if (code[i] === "\n") line += 1;
        i += 1;
      }
      if (i < n) i += 2;
      continue;
    }
    if (ch === '"' || ch === "'") {
      const quote = ch;
      const startLine = line;
      i += 1;
      let val = "";
      let closed = false;
      while (i < n) {
        const c = code[i];
        if (c === "\n") {
          // JS 单双引号字面量不可跨裸换行；避免 JSX 文本撇号（如 Don't）跨行吞掉代码
          break;
        }
        if (c === "\\") {
          if (code[i + 1] === "\n") {
            line += 1;
            i += 2;
            continue;
          }
          if (i + 1 < n) {
            val += code[i + 1];
            i += 2;
            continue;
          }
        }
        if (c === quote) {
          closed = true;
          i += 1;
          break;
        }
        val += c;
        i += 1;
      }
      if (closed) {
        tokens.push({ type: "string", value: val, line: startLine });
      }
      continue;
    }
    if (ch === "`") {
      i += 1;
      scanTemplateTail(true);
      continue;
    }
    if (ch === "/") {
      const prev = tokens.at(-1) ?? null;
      const canBeRegex =
        next !== ">" &&
        !(prev && prev.type === "punct" && prev.value === "<") &&
        (prev === null ||
          (prev.type === "punct" && REGEX_PREV_PUNCTS.has(prev.value)) ||
          (prev.type === "ident" && REGEX_PREV_KEYWORDS.has(prev.value)));
      if (canBeRegex) {
        const end = tryReadRegexEnd(code, i);
        if (end > i) {
          tokens.push({ type: "regex", line });
          i = end;
          continue;
        }
      }
      tokens.push({ type: "punct", value: "/", line, depth: braceDepth });
      i += 1;
      continue;
    }
    if (/[A-Za-z_$]/.test(ch)) {
      const start = i;
      i += 1;
      while (i < n && /[A-Za-z0-9_$]/.test(code[i])) i += 1;
      tokens.push({ type: "ident", value: code.slice(start, i), line, depth: braceDepth });
      continue;
    }
    if (ch === "{") {
      braceDepth += 1;
      tokens.push({ type: "punct", value: "{", line, depth: braceDepth });
      i += 1;
      continue;
    }
    if (ch === "}") {
      const closingDepth = braceDepth;
      braceDepth = Math.max(0, braceDepth - 1);
      tokens.push({ type: "punct", value: "}", line, depth: braceDepth });
      i += 1;
      if (templateBraceStack.length > 0 && templateBraceStack.at(-1) === closingDepth) {
        templateBraceStack.pop();
        scanTemplateTail(false);
      }
      continue;
    }
    tokens.push({ type: "punct", value: ch, line, depth: braceDepth });
    i += 1;
  }
  return tokens;
}

/** 静态提取 ES import ... from '...'、export ... from '...'、副作用 import '...' 与动态 import('...')。 */
export function extractModuleSpecifiers(code) {
  const tokens = tokenizeJsForImports(code);
  const results = [];

  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i];
    if (tok.type !== "ident") continue;
    const prev = i > 0 ? tokens[i - 1] : null;
    if (prev && prev.type === "punct" && prev.value === ".") continue;

    if (tok.value === "import") {
      const next = tokens[i + 1];
      if (!next) continue;

      // 1. 动态 import('...')、import(`...`) 或带选项的第二参数
      if (next.type === "punct" && next.value === "(") {
        const arg = tokens[i + 2];
        const afterArg = tokens[i + 3];
        if (
          (arg?.type === "string" || arg?.type === "template-literal") &&
          afterArg?.type === "punct" &&
          (afterArg.value === ")" || afterArg.value === ",")
        ) {
          results.push({ specifier: arg.value, line: tok.line, kind: "dynamic-import" });
        }
        continue;
      }

      // 2. 顶层静态 import
      if (tok.depth !== 0) continue;
      if (next.type === "punct" && next.value === ".") continue; // import.meta
      if (next.type === "string") {
        results.push({ specifier: next.value, line: tok.line, kind: "import" });
        continue;
      }

      let j = i + 1;
      let clauseBrace = 0;
      while (j < tokens.length) {
        const t = tokens[j];
        if (t.type === "punct" && t.value === "{") {
          clauseBrace += 1;
        } else if (t.type === "punct" && t.value === "}") {
          clauseBrace = Math.max(0, clauseBrace - 1);
        } else if (clauseBrace === 0 && t.type === "ident" && t.value === "from") {
          const spec = tokens[j + 1];
          if (spec?.type === "string") {
            results.push({ specifier: spec.value, line: tok.line, kind: "import" });
            i = j + 1;
          }
          break;
        } else if (clauseBrace === 0 && t.type === "punct" && t.value === ";") {
          break;
        }
        j += 1;
      }
      continue;
    }

    if (tok.value === "export" && tok.depth === 0) {
      let startIdx = i + 1;
      if (tokens[startIdx]?.type === "ident" && tokens[startIdx].value === "type") {
        startIdx += 1;
      }
      const next = tokens[startIdx];
      if (!next || next.type !== "punct") continue;
      if (next.value === "*") {
        let j = startIdx + 1;
        if (tokens[j]?.type === "ident" && tokens[j].value === "as") {
          j += 2;
        }
        if (tokens[j]?.type === "ident" && tokens[j].value === "from" && tokens[j + 1]?.type === "string") {
          results.push({ specifier: tokens[j + 1].value, line: tok.line, kind: "export" });
          i = j + 1;
        }
        continue;
      }
      if (next.value === "{") {
        let j = startIdx + 1;
        let depth = 1;
        while (j < tokens.length && depth > 0) {
          if (tokens[j].type === "punct" && tokens[j].value === "{") depth += 1;
          else if (tokens[j].type === "punct" && tokens[j].value === "}") depth -= 1;
          else if (tokens[j].type === "punct" && tokens[j].value === ";") break;
          j += 1;
        }
        if (depth === 0 && tokens[j]?.type === "ident" && tokens[j].value === "from" && tokens[j + 1]?.type === "string") {
          results.push({ specifier: tokens[j + 1].value, line: tok.line, kind: "export" });
          i = j + 1;
        }
      }
    }
  }
  return results;
}

/** 将相对路径（./、../）或 /src/ 指向解析为仓库相对路径；第三方包或非 frontend/src 资产返回 null。 */
export function resolveFrontendImport(fromRelPath, specifier, existingFiles = null) {
  const cleanSpec = String(specifier).split(/[?#]/)[0];
  let base;
  if (cleanSpec.startsWith("./") || cleanSpec.startsWith("../")) {
    const normFrom = normalizeRelPath(fromRelPath);
    base = posixPath.normalize(posixPath.join(posixPath.dirname(normFrom), cleanSpec));
  } else if (cleanSpec.startsWith("/src/")) {
    base = posixPath.normalize(`frontend${cleanSpec}`);
  } else {
    return null;
  }

  if (!base.startsWith(FRONTEND_SRC_PREFIX)) return null;
  if (ASSET_EXT_RE.test(base)) return null;

  if (existingFiles && existingFiles.size > 0) {
    const candidates = [
      base,
      `${base}.js`,
      `${base}.jsx`,
      `${base}.mjs`,
      `${base}.cjs`,
      `${base}.ts`,
      `${base}.tsx`,
      `${base}/index.js`,
      `${base}/index.jsx`,
      `${base}/index.mjs`,
      `${base}/index.cjs`,
      `${base}/index.ts`,
      `${base}/index.tsx`,
    ];
    for (const candidate of candidates) {
      if (existingFiles.has(candidate)) {
        return ASSET_EXT_RE.test(candidate) ? null : candidate;
      }
    }
  }
  return base;
}

/** 判定单条 frontend/src 引用边是否违规；合规则返回 null，违规则返回 { rule, reason }。 */
export function evaluateEdgeViolation(fromRelPath, toRelPath) {
  const fromLayer = classifyFrontendLayer(fromRelPath);
  const toLayer = classifyFrontendLayer(toRelPath);
  if (!fromLayer || !toLayer) return null;
  if (fromLayer.layer === "gallery") return null;
  if (toLayer.layer === "gallery") {
    return {
      rule: "import-gallery",
      reason: "禁止非样张源码引用 ui/gallery/**（防止借样张目录中转绕过分层约束）；共用组件请放到 ui/ 或 shared/",
    };
  }
  if (fromLayer.exempt || toLayer.exempt) return null;

  if (fromLayer.layer === "feature" && toLayer.layer === "feature" && fromLayer.feature !== toLayer.feature) {
    return {
      rule: "cross-feature",
      reason: `禁止跨功能互引（features/${fromLayer.feature} → features/${toLayer.feature}）；共用逻辑请下沉到 shared/`,
    };
  }
  if (fromLayer.layer === "shared" && (toLayer.layer === "feature" || toLayer.layer === "app")) {
    const targetDesc = toLayer.layer === "feature" ? `features/${toLayer.feature}` : "app";
    return {
      rule: "shared-upward",
      reason: `禁止公共层反向引用上层（shared → ${targetDesc}）；只允许 app → features → shared`,
    };
  }
  if (fromLayer.layer === "feature" && toLayer.layer === "app") {
    return {
      rule: "feature-to-app",
      reason: `禁止功能域反向引用应用外壳（features/${fromLayer.feature} → app）；请通过 props / 回调或 shared/ 解耦`,
    };
  }
  return null;
}

function walkFrontendFiles(root, relDir = "frontend/src") {
  const absDir = join(root, relDir);
  if (!existsSync(absDir)) return [];
  const out = [];
  for (const entry of readdirSync(absDir, { withFileTypes: true })) {
    const rel = `${relDir}/${entry.name}`;
    if (entry.isDirectory()) {
      out.push(...walkFrontendFiles(root, rel));
    } else if (entry.isFile()) {
      out.push(rel);
    }
  }
  return out;
}

function listFrontendFiles(root) {
  try {
    const raw = execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "frontend/src"], {
      cwd: root,
      encoding: "utf8",
      maxBuffer: GIT_MAX_BUFFER,
      stdio: ["ignore", "pipe", "ignore"],
    });
    return raw.split("\0").filter(Boolean).map(normalizeRelPath);
  } catch {
    return walkFrontendFiles(root);
  }
}

export function loadAllowlist(allowlistPath = join(REPO_ROOT, ALLOWLIST_REL_PATH)) {
  if (!existsSync(allowlistPath)) {
    throw new Error(`缺少白名单文件 ${ALLOWLIST_REL_PATH}（可运行 node scripts/check-frontend-layers.mjs --update-allowlist 生成）`);
  }
  const parsed = JSON.parse(readFileSync(allowlistPath, "utf8"));
  if (!parsed || typeof parsed !== "object" || !Array.isArray(parsed.entries)) {
    throw new Error(`${ALLOWLIST_REL_PATH} 必须包含 entries 数组`);
  }
  return parsed;
}

function edgeKey(from, to) {
  return `${from} -> ${to}`;
}

function scanFrontendEdges({ root = REPO_ROOT, files = null, readFile = null } = {}) {
  const rawPaths = (files ?? listFrontendFiles(root)).map(normalizeRelPath);
  const existingSet = new Set();
  const jsFiles = [];

  for (const relPath of [...new Set(rawPaths)].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0))) {
    if (!relPath.startsWith(FRONTEND_SRC_PREFIX)) continue;
    if (!readFile) {
      const absPath = join(root, relPath);
      if (!existsSync(absPath)) continue;
      try {
        if (!statSync(absPath).isFile()) continue;
      } catch {
        continue;
      }
    }
    existingSet.add(relPath);
    if (isFrontendSourceFile(relPath)) {
      jsFiles.push(relPath);
    }
  }

  const unknownLayerViolations = [];
  const forbiddenEdges = [];
  for (const fromPath of jsFiles) {
    const fromLayer = classifyFrontendLayer(fromPath);
    if (!fromLayer || fromLayer.exempt) continue;
    if (fromLayer.layer === "unknown") {
      unknownLayerViolations.push({
        from: fromPath,
        rule: "unknown-layer",
        reason: `未知前端顶层目录 frontend/src/${fromLayer.topDir}/，请归入 app/、features/<域>/ 或 shared/，或在门禁中登记分层`,
      });
      continue;
    }
    if (fromLayer.layer === "feature-root") {
      unknownLayerViolations.push({
        from: fromPath,
        rule: "unknown-layer",
        reason: "frontend/src/features/ 下禁止散放顶层文件，请归入具体功能域子目录 frontend/src/features/<域>/",
      });
      continue;
    }
    if (fromLayer.layer === "legacy-root" || fromLayer.layer === "legacy-components") {
      unknownLayerViolations.push({
        from: fromPath,
        rule: "legacy-placement",
        reason:
          fromLayer.layer === "legacy-root"
            ? "禁止在 frontend/src/ 顶层散放源码文件（仅保留 main.jsx），请归入 app/、features/<域>/、shared/ 或 ui/"
            : "frontend/src/components/ 已清空废弃，禁止再放回文件；请归入 app/、features/<域>/、shared/ 或 ui/",
      });
      continue;
    }
    const text = readFile ? readFile(fromPath) : readFileSync(join(root, fromPath), "utf8");
    if (text === null || text === undefined) continue;
    const seenTargets = new Set();
    for (const { specifier, line } of extractModuleSpecifiers(text)) {
      const toPath = resolveFrontendImport(fromPath, specifier, existingSet);
      if (!toPath || seenTargets.has(toPath)) continue;
      seenTargets.add(toPath);
      const hit = evaluateEdgeViolation(fromPath, toPath);
      if (hit) {
        forbiddenEdges.push({ from: fromPath, to: toPath, line, rule: hit.rule, reason: hit.reason });
      }
    }
  }

  return { scannedFiles: jsFiles.length, unknownLayerViolations, forbiddenEdges };
}

/** 构造最新的既有反向引用待清白名单（保留仍存在条目的既有 reason）。 */
export function buildAllowlist({ root = REPO_ROOT, files = null, existingAllowlist = null, readFile = null } = {}) {
  const { forbiddenEdges } = scanFrontendEdges({ root, files, readFile });
  const prevReason = new Map();
  if (Array.isArray(existingAllowlist?.entries)) {
    for (const entry of existingAllowlist.entries) {
      if (entry?.from && entry?.to && typeof entry.reason === "string" && entry.reason.trim()) {
        prevReason.set(edgeKey(normalizeRelPath(entry.from), normalizeRelPath(entry.to)), entry.reason.trim());
      }
    }
  }
  const entries = forbiddenEdges
    .map((e) => ({
      from: e.from,
      to: e.to,
      rule: e.rule,
      reason: prevReason.get(edgeKey(e.from, e.to)) ?? "既有反向引用（待按瘦身方案清理）",
    }))
    .sort((a, b) => (a.from !== b.from ? (a.from < b.from ? -1 : 1) : a.to < b.to ? -1 : a.to > b.to ? 1 : 0));

  return {
    schema_version: 1,
    rules: [
      "features/<A> 禁止引用 features/<B>（A !== B）",
      "shared 禁止引用 features/** 或 app/**",
      "features/** 禁止引用 app/**（含 pages/**、main.jsx）",
    ],
    entries,
  };
}

/** 执行前端单向引用层级检查，返回 { violations, allowed, stats }。 */
export function checkFrontendLayers({
  root = REPO_ROOT,
  files = null,
  allowlist = null,
  allowlistPath = join(root, ALLOWLIST_REL_PATH),
  readFile = null,
} = {}) {
  let resolvedAllowlist = allowlist;
  if (!resolvedAllowlist) {
    try {
      resolvedAllowlist = loadAllowlist(allowlistPath);
    } catch (err) {
      return {
        violations: [{ from: ALLOWLIST_REL_PATH, rule: "invalid-allowlist", reason: err instanceof Error ? err.message : String(err) }],
        allowed: [],
        stats: { scannedFiles: 0, allowlistedCount: 0, violationCount: 1 },
      };
    }
  }

  if (!resolvedAllowlist || typeof resolvedAllowlist !== "object" || !Array.isArray(resolvedAllowlist.entries)) {
    return {
      violations: [{ from: ALLOWLIST_REL_PATH, rule: "invalid-allowlist", reason: `${ALLOWLIST_REL_PATH} 必须包含 entries 数组` }],
      allowed: [],
      stats: { scannedFiles: 0, allowlistedCount: 0, violationCount: 1 },
    };
  }

  const { scannedFiles, unknownLayerViolations, forbiddenEdges } = scanFrontendEdges({ root, files, readFile });
  const violations = [...unknownLayerViolations];
  const allowed = [];
  const allowMap = new Map();

  for (const rawEntry of resolvedAllowlist.entries ?? []) {
    if (!rawEntry || typeof rawEntry.from !== "string" || typeof rawEntry.to !== "string" || !rawEntry.from.trim() || !rawEntry.to.trim()) {
      violations.push({
        from: ALLOWLIST_REL_PATH,
        rule: "invalid-allowlist",
        reason: "白名单条目缺少有效的 from / to 相对路径",
      });
      continue;
    }
    const from = normalizeRelPath(rawEntry.from);
    const to = normalizeRelPath(rawEntry.to);
    const key = edgeKey(from, to);
    if (allowMap.has(key)) {
      violations.push({
        from,
        to,
        rule: "duplicate-allowlist",
        reason: `白名单存在重复条目（${key}），请清理`,
      });
      continue;
    }
    allowMap.set(key, { from, to, rule: rawEntry.rule ?? null, matched: false });
  }

  for (const edge of forbiddenEdges) {
    const key = edgeKey(edge.from, edge.to);
    const entry = allowMap.get(key);
    if (entry && (!entry.rule || entry.rule === edge.rule)) {
      entry.matched = true;
      allowed.push(edge);
    } else {
      violations.push(edge);
    }
  }

  // 自动收敛：白名单里已消失的过期反向引用必须报错提醒删除
  for (const entry of allowMap.values()) {
    if (!entry.matched) {
      violations.push({
        from: entry.from,
        to: entry.to,
        rule: "stale-allowlist",
        reason: `白名单中该反向引用已不存在，请删除过期条目（或运行 node scripts/check-frontend-layers.mjs --update-allowlist 收紧）`,
      });
    }
  }

  return {
    violations,
    allowed,
    stats: {
      scannedFiles,
      allowlistedCount: allowed.length,
      violationCount: violations.length,
    },
  };
}

function runCli() {
  const args = process.argv.slice(2);
  const unknown = args.filter((a) => a !== "--update-allowlist");
  if (unknown.length > 0) {
    console.error(`未知参数：${unknown.join(" ")}；用法：node scripts/check-frontend-layers.mjs [--update-allowlist]`);
    process.exitCode = 2;
    return;
  }

  const allowlistAbs = join(REPO_ROOT, ALLOWLIST_REL_PATH);
  if (args.includes("--update-allowlist")) {
    let existingAllowlist = null;
    if (existsSync(allowlistAbs)) {
      try {
        existingAllowlist = loadAllowlist(allowlistAbs);
      } catch {
        existingAllowlist = null;
      }
    }
    const next = buildAllowlist({ root: REPO_ROOT, existingAllowlist });
    writeFileSync(allowlistAbs, `${JSON.stringify(next, null, 2)}\n`, "utf8");
    console.log(`已更新 ${ALLOWLIST_REL_PATH}：共记录 ${next.entries.length} 条既有待清反向引用`);
    return;
  }

  const result = checkFrontendLayers({ root: REPO_ROOT, allowlistPath: allowlistAbs });
  if (result.violations.length === 0) {
    console.log(
      `前端单向引用层级检查通过（扫描 ${result.stats.scannedFiles} 个文件；待清白名单 ${result.stats.allowlistedCount} 条）`,
    );
    return;
  }
  for (const v of result.violations) {
    const loc = v.line ? `${v.from}:${v.line}` : v.from;
    const edge = v.to ? `${loc} → ${v.to}` : loc;
    console.error(`✗ [${v.rule}] ${edge}：${v.reason}`);
  }
  process.exitCode = 1;
}

if (
  process.argv[1] &&
  existsSync(process.argv[1]) &&
  realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))
) {
  runCli();
}
