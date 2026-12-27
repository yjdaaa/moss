#!/usr/bin/env node
// 文件大小基线门禁：
// 1. 生产代码文件上限 800 行（建议新文件控制在 500 行以内）；.rs 生产文件自动剔除顶层 #[cfg(test)] 测试项。
// 2. 测试文件（tests/ 目录、tests.rs、_tests.rs / _test.rs、.test/.browser/.smoke.mjs）上限 2000 行。
// 3. 既有超限老文件登记在 scripts/file-size-baseline.json，只许变小不许变大；已降回阈值内或缩小 >= 50 行必须执行棘轮收紧，已删除条目报错清理。
// 4. 模型数据目录或紧急安全修复可在基线 exemptions 中显式登记 reason 与 max_lines。
// 用法：
//   node scripts/check-file-size.mjs
//   node scripts/check-file-size.mjs --update-baseline              # 严格只降不升（仅降上限/移出降回阈值或已删条目）
//   node scripts/check-file-size.mjs --update-baseline --allow-grow # 仅首次建基线或明确授权时允许抬高/新增超限条目
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, realpathSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const BASELINE_REL_PATH = "scripts/file-size-baseline.json";
export const PROD_LIMIT = 800;
export const PROD_RECOMMENDED = 500;
export const TEST_LIMIT = 2000;
export const RATCHET_SHRINK_THRESHOLD = 50;

const SOURCE_EXT_RE = /\.(rs|js|jsx|mjs)$/;
const SKIP_PREFIXES = [
  "apps/desktop/src-tauri/gen/",
  "target/",
  "frontend/dist/",
  "node_modules/",
  "docs/",
];
const SKIP_SEGMENT_RE = /(?:^|\/)(?:target|node_modules)\//;
const CFG_TEST_LINE_RE = /^\s*#\[cfg\(\s*(?:all\([^)]*\btest\b[^)]*\)|test)\s*\)\](.*)$/;
const GIT_MAX_BUFFER = 64 * 1024 * 1024;

export function normalizeRelPath(relPath) {
  return String(relPath).replace(/\\/g, "/").replace(/^\.\//, "");
}

/** 判断相对路径是否属于本门禁扫描范围。 */
export function isTrackedSourcePath(relPath) {
  const norm = normalizeRelPath(relPath);
  if (!SOURCE_EXT_RE.test(norm)) return false;
  if (SKIP_PREFIXES.some((prefix) => norm.startsWith(prefix))) return false;
  if (SKIP_SEGMENT_RE.test(norm)) return false;
  return true;
}

/** 将文件归类为 "test" 或 "prod"。 */
export function classifyFileKind(relPath) {
  const norm = normalizeRelPath(relPath);
  if (
    norm.startsWith("tests/") ||
    norm.includes("/tests/") ||
    /(?:^|\/)tests?\.rs$/.test(norm) ||
    /_tests?\.rs$/.test(norm) ||
    /\.(?:test|browser|smoke)\.(?:mjs|js|jsx)$/.test(norm)
  ) {
    return "test";
  }
  return "prod";
}

function splitLines(text) {
  if (!text) return [];
  const normalized = text.replace(/\r\n/g, "\n");
  const lines = normalized.split("\n");
  if (lines.length > 0 && lines[lines.length - 1] === "") {
    lines.pop();
  }
  return lines;
}

/**
 * 剔除 Rust 注释（// 与可嵌套块注释）以及字符串/字符字面量内容，保留换行符使行号一一对应。
 * 用于准确跟踪顶层括号/花括号深度与识别真实 #[cfg(test)] 属性，避免注释或原始字符串误触。
 */
export function stripRustNonCode(text) {
  const out = [];
  let i = 0;
  const n = text.length;
  let blockDepth = 0;
  while (i < n) {
    const ch = text[i];
    const next = text[i + 1];
    if (blockDepth > 0) {
      if (ch === "/" && next === "*") {
        blockDepth += 1;
        out.push("  ");
        i += 2;
        continue;
      }
      if (ch === "*" && next === "/") {
        blockDepth -= 1;
        out.push("  ");
        i += 2;
        continue;
      }
      out.push(ch === "\n" ? "\n" : " ");
      i += 1;
      continue;
    }
    if (ch === "/" && next === "/") {
      while (i < n && text[i] !== "\n") {
        out.push(" ");
        i += 1;
      }
      continue;
    }
    if (ch === "/" && next === "*") {
      blockDepth = 1;
      out.push("  ");
      i += 2;
      continue;
    }
    // 原始字符串 r#"..."# / br#"..."# / cr#"..."#（排除 r#ident 原始标识符）
    if (
      (ch === "r" || ((ch === "b" || ch === "c") && next === "r")) &&
      (i === 0 || !/[A-Za-z0-9_]/.test(text[i - 1]))
    ) {
      const start = i;
      const hashStart = ch === "r" ? i + 1 : i + 2;
      let j = hashStart;
      while (j < n && text[j] === "#") j += 1;
      if (j < n && text[j] === '"') {
        const hashes = j - hashStart;
        while (i <= j) {
          out.push(" ");
          i += 1;
        }
        while (i < n) {
          if (text[i] === '"') {
            let h = 0;
            while (h < hashes && text[i + 1 + h] === "#") h += 1;
            if (h === hashes) {
              for (let k = 0; k <= hashes; k += 1) {
                out.push(" ");
                i += 1;
              }
              break;
            }
          }
          out.push(text[i] === "\n" ? "\n" : " ");
          i += 1;
        }
        continue;
      }
      i = start;
    }
    if (ch === '"') {
      out.push(" ");
      i += 1;
      while (i < n) {
        if (text[i] === "\\") {
          out.push(text[i + 1] === "\n" ? " \n" : "  ");
          i += 2;
          continue;
        }
        if (text[i] === '"') {
          out.push(" ");
          i += 1;
          break;
        }
        out.push(text[i] === "\n" ? "\n" : " ");
        i += 1;
      }
      continue;
    }
    // 字符字面量（与生命周期 'a 区分；跳过转义字符如 '\'' / '\u{...}'）
    if (ch === "'") {
      if (next === "\\") {
        let j = i + 3;
        while (j < n && text[j] !== "'" && text[j] !== "\n" && j - i < 16) j += 1;
        if (j < n && text[j] === "'") {
          while (i <= j) {
            out.push(" ");
            i += 1;
          }
          continue;
        }
      } else if (i + 2 < n && text[i + 2] === "'" && next !== "\n") {
        out.push("   ");
        i += 3;
        continue;
      }
    }
    out.push(ch);
    i += 1;
  }
  return out.join("");
}

/** 统计单个文件的受检行数；对 .rs 生产文件排除所有顶层 #[cfg(test)] 项（含文件底部 mod tests）。 */
export function countCodeLines(relPath, text, { kind } = {}) {
  const norm = normalizeRelPath(relPath);
  const resolvedKind = kind ?? classifyFileKind(norm);
  if (resolvedKind !== "prod" || !norm.endsWith(".rs")) {
    return splitLines(text).length;
  }

  const cleanLines = splitLines(stripRustNonCode(text));
  let braceDepth = 0;
  let parenDepth = 0;
  let bracketDepth = 0;
  let pendingCfgTest = false;
  let inCfgTest = false;
  let cfgStartDepth = 0;
  let count = 0;

  const updateDelims = (s) => {
    let openedTopBlock = false;
    for (let k = 0; k < s.length; k += 1) {
      const c = s[k];
      if (c === "{") {
        if (braceDepth === 0 && parenDepth === 0 && bracketDepth === 0) {
          openedTopBlock = true;
        }
        braceDepth += 1;
      } else if (c === "}") {
        braceDepth = Math.max(0, braceDepth - 1);
      } else if (c === "(") {
        parenDepth += 1;
      } else if (c === ")") {
        parenDepth = Math.max(0, parenDepth - 1);
      } else if (c === "[") {
        bracketDepth += 1;
      } else if (c === "]") {
        bracketDepth = Math.max(0, bracketDepth - 1);
      }
    }
    return openedTopBlock;
  };

  for (let i = 0; i < cleanLines.length; i += 1) {
    const code = cleanLines[i];
    const trimmed = code.trim();

    if (inCfgTest) {
      updateDelims(code);
      if (braceDepth <= cfgStartDepth) {
        inCfgTest = false;
      }
      continue;
    }

    if (pendingCfgTest) {
      const beforeBrace = braceDepth;
      const openedTopBlock = updateDelims(code);
      if (openedTopBlock) {
        cfgStartDepth = beforeBrace;
        if (braceDepth > cfgStartDepth) inCfgTest = true;
        pendingCfgTest = false;
      } else if (parenDepth === 0 && bracketDepth === 0 && trimmed.endsWith(";")) {
        pendingCfgTest = false;
      }
      continue;
    }

    if (braceDepth === 0 && parenDepth === 0 && bracketDepth === 0) {
      const m = code.match(CFG_TEST_LINE_RE);
      if (m) {
        const rest = m[1].trim();
        if (!rest) {
          pendingCfgTest = true;
        } else {
          const beforeBrace = braceDepth;
          const openedTopBlock = updateDelims(rest);
          if (openedTopBlock) {
            cfgStartDepth = beforeBrace;
            if (braceDepth > cfgStartDepth) inCfgTest = true;
          } else if (!(parenDepth === 0 && bracketDepth === 0 && rest.endsWith(";"))) {
            pendingCfgTest = true;
          }
        }
        continue;
      }
    }

    count += 1;
    updateDelims(code);
  }
  return count;
}

function walkSourceFiles(root, relDir = "") {
  const absDir = relDir ? join(root, relDir) : root;
  const out = [];
  for (const entry of readdirSync(absDir, { withFileTypes: true })) {
    if (entry.name === ".git") continue;
    const rel = relDir ? `${relDir}/${entry.name}` : entry.name;
    if (entry.isDirectory()) {
      if (SKIP_PREFIXES.some((prefix) => `${rel}/`.startsWith(prefix)) || SKIP_SEGMENT_RE.test(`${rel}/`)) {
        continue;
      }
      out.push(...walkSourceFiles(root, rel));
    } else if (entry.isFile() && isTrackedSourcePath(rel)) {
      out.push(rel);
    }
  }
  return out;
}

function listCandidateFiles(root) {
  try {
    const raw = execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard"], {
      cwd: root,
      encoding: "utf8",
      maxBuffer: GIT_MAX_BUFFER,
      stdio: ["ignore", "pipe", "ignore"],
    });
    return raw.split("\0").filter(Boolean).map(normalizeRelPath).filter(isTrackedSourcePath);
  } catch {
    return walkSourceFiles(root);
  }
}

function sortObjectKeys(obj) {
  const sorted = {};
  for (const key of Object.keys(obj).sort((a, b) => (a < b ? -1 : a > b ? 1 : 0))) {
    sorted[key] = obj[key];
  }
  return sorted;
}

export function loadBaseline(baselinePath = join(REPO_ROOT, BASELINE_REL_PATH)) {
  if (!existsSync(baselinePath)) {
    throw new Error(`缺少基线文件 ${BASELINE_REL_PATH}（可运行 node scripts/check-file-size.mjs --update-baseline 生成）`);
  }
  const parsed = JSON.parse(readFileSync(baselinePath, "utf8"));
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error(`${BASELINE_REL_PATH} 顶层必须为 JSON 对象`);
  }
  return parsed;
}

function limitForKind(kind) {
  return kind === "test" ? TEST_LIMIT : PROD_LIMIT;
}

function parseMaxLines(entry) {
  if (Number.isInteger(entry) && entry > 0) return entry;
  if (entry && typeof entry === "object" && Number.isInteger(entry.max_lines) && entry.max_lines > 0) {
    return entry.max_lines;
  }
  return null;
}

function measureFiles({ root = REPO_ROOT, files = null, readFile = null } = {}) {
  const candidates = (files ?? listCandidateFiles(root)).map(normalizeRelPath).filter(isTrackedSourcePath);
  const unique = [...new Set(candidates)].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  const measurements = new Map();
  for (const relPath of unique) {
    let text;
    if (readFile) {
      text = readFile(relPath);
      if (text === null || text === undefined) continue;
    } else {
      const absPath = join(root, relPath);
      if (!existsSync(absPath)) continue;
      try {
        if (!statSync(absPath).isFile()) continue;
      } catch {
        continue;
      }
      text = readFileSync(absPath, "utf8");
    }
    const kind = classifyFileKind(relPath);
    const lines = countCodeLines(relPath, text, { kind });
    measurements.set(relPath, { kind, lines, limit: limitForKind(kind) });
  }
  return measurements;
}

/** 构造最新的基线 JSON 对象（保留现有 exemptions 中仍存在的文件条目）。 */
export function buildBaseline({ root = REPO_ROOT, files = null, existingBaseline = null, readFile = null } = {}) {
  const measurements = measureFiles({ root, files, readFile });
  const exemptions = {};
  if (existingBaseline?.exemptions && typeof existingBaseline.exemptions === "object") {
    for (const [rawPath, entry] of Object.entries(existingBaseline.exemptions)) {
      const relPath = normalizeRelPath(rawPath);
      if (measurements.has(relPath)) {
        exemptions[relPath] = entry;
      }
    }
  }
  const baselineFiles = {};
  for (const [relPath, info] of measurements) {
    if (exemptions[relPath]) continue;
    if (info.lines > info.limit) {
      baselineFiles[relPath] = { kind: info.kind, max_lines: info.lines };
    }
  }
  return {
    schema_version: 1,
    limits: {
      prod: PROD_LIMIT,
      prod_recommended: PROD_RECOMMENDED,
      test: TEST_LIMIT,
    },
    exemptions: sortObjectKeys(exemptions),
    files: sortObjectKeys(baselineFiles),
  };
}

/**
 * 计算基线更新结果；默认严格只降不升（allowGrow=false）：
 * - 缺少既有基线时拒绝自动新建，提示首次建基线需加 --allow-grow；
 * - 拒绝抬高既有条目 max_lines，也拒绝新增超限文件进入基线；
 * - 仅允许调低既有条目 max_lines 或删除已降回阈值内/已删除文件的条目。
 */
export function planBaselineUpdate({
  root = REPO_ROOT,
  files = null,
  existingBaseline = null,
  readFile = null,
  allowGrow = false,
} = {}) {
  const emptyChanges = { lowered: [], removed: [], added: [], grown: [] };
  if (!existingBaseline) {
    if (!allowGrow) {
      return {
        ok: false,
        baseline: null,
        rejected: [
          {
            file: BASELINE_REL_PATH,
            kind: "missing-baseline",
            reason: `缺少既有基线文件 ${BASELINE_REL_PATH}；默认只降不升，首次建基线请加 --allow-grow`,
          },
        ],
        changes: emptyChanges,
      };
    }
    const next = buildBaseline({ root, files, existingBaseline: null, readFile });
    const added = Object.entries(next.files).map(([file, entry]) => ({
      file,
      lines: entry.max_lines,
      limit: limitForKind(entry.kind),
    }));
    return {
      ok: true,
      baseline: next,
      rejected: [],
      changes: { lowered: [], removed: [], added, grown: [] },
    };
  }

  const rawFiles = existingBaseline.files ?? {};
  const rawExemptions = existingBaseline.exemptions ?? {};
  if (typeof rawFiles !== "object" || Array.isArray(rawFiles) || typeof rawExemptions !== "object" || Array.isArray(rawExemptions)) {
    return {
      ok: false,
      baseline: null,
      rejected: [{ file: BASELINE_REL_PATH, kind: "invalid-baseline", reason: `${BASELINE_REL_PATH} 的 files/exemptions 必须为对象` }],
      changes: emptyChanges,
    };
  }

  const next = buildBaseline({ root, files, existingBaseline, readFile });
  const prevFiles = new Map();
  for (const [rawPath, entry] of Object.entries(rawFiles)) {
    prevFiles.set(normalizeRelPath(rawPath), entry);
  }

  const lowered = [];
  const removed = [];
  const added = [];
  const grown = [];
  const rejected = [];

  for (const [relPath, entry] of Object.entries(next.files)) {
    const limit = limitForKind(entry.kind);
    if (!prevFiles.has(relPath)) {
      added.push({ file: relPath, lines: entry.max_lines, limit });
      if (!allowGrow) {
        rejected.push({
          file: relPath,
          kind: "added",
          lines: entry.max_lines,
          limit,
          reason: `拒绝新增超限文件进入基线（当前 ${entry.max_lines} 行 > 上限 ${limit} 行）；默认只降不升，仅首次建基线或明确授权时加 --allow-grow`,
        });
      }
      continue;
    }
    const prevMax = parseMaxLines(prevFiles.get(relPath));
    if (!prevMax || entry.max_lines > prevMax) {
      grown.push({ file: relPath, lines: entry.max_lines, prevMax });
      if (!allowGrow) {
        rejected.push({
          file: relPath,
          kind: "grown",
          lines: entry.max_lines,
          prevMax,
          reason: `拒绝抬高既有基线上限（当前 ${entry.max_lines} 行 > 基线 ${prevMax ?? "非法"} 行）；默认只降不升，仅明确授权时加 --allow-grow`,
        });
      }
      continue;
    }
    if (entry.max_lines < prevMax) {
      lowered.push({ file: relPath, lines: entry.max_lines, prevMax });
    }
  }

  for (const [relPath, prevEntry] of prevFiles) {
    if (!Object.hasOwn(next.files, relPath)) {
      removed.push({ file: relPath, prevMax: parseMaxLines(prevEntry) });
    }
  }

  if (rejected.length > 0) {
    return {
      ok: false,
      baseline: null,
      rejected,
      changes: { lowered, removed, added, grown },
    };
  }

  return {
    ok: true,
    baseline: next,
    rejected: [],
    changes: { lowered, removed, added, grown },
  };
}

/** 执行文件大小基线检查，返回 { violations, notices, stats }。 */
export function checkFileSizes({
  root = REPO_ROOT,
  files = null,
  baseline = null,
  baselinePath = join(root, BASELINE_REL_PATH),
  readFile = null,
} = {}) {
  let resolvedBaseline = baseline;
  if (!resolvedBaseline) {
    try {
      resolvedBaseline = loadBaseline(baselinePath);
    } catch (err) {
      return {
        violations: [{ file: BASELINE_REL_PATH, reason: err instanceof Error ? err.message : String(err) }],
        notices: [],
        stats: { scanned: 0, prodOverLimit: 0, testOverLimit: 0, baselineCount: 0, exemptionCount: 0 },
      };
    }
  }

  const measurements = measureFiles({ root, files, readFile });
  const violations = [];
  const notices = [];

  const rawFiles = resolvedBaseline.files ?? {};
  const rawExemptions = resolvedBaseline.exemptions ?? {};
  if (typeof rawFiles !== "object" || Array.isArray(rawFiles)) {
    violations.push({ file: BASELINE_REL_PATH, reason: "基线字段 files 必须为对象" });
  }
  if (typeof rawExemptions !== "object" || Array.isArray(rawExemptions)) {
    violations.push({ file: BASELINE_REL_PATH, reason: "基线字段 exemptions 必须为对象" });
  }
  if (violations.length > 0) {
    return {
      violations,
      notices,
      stats: { scanned: measurements.size, prodOverLimit: 0, testOverLimit: 0, baselineCount: 0, exemptionCount: 0 },
    };
  }

  const baselineMap = new Map();
  for (const [rawPath, entry] of Object.entries(rawFiles)) {
    baselineMap.set(normalizeRelPath(rawPath), entry);
  }
  const exemptionMap = new Map();
  for (const [rawPath, entry] of Object.entries(rawExemptions)) {
    exemptionMap.set(normalizeRelPath(rawPath), entry);
  }

  // 1. 校验 exemptions 条目合法性与过期状态
  for (const [relPath, entry] of exemptionMap) {
    if (baselineMap.has(relPath)) {
      violations.push({
        file: relPath,
        reason: "文件同时出现在基线 files 与 exemptions 中，请只保留一处",
      });
    }
    const maxLines = parseMaxLines(entry);
    const reason = typeof entry?.reason === "string" ? entry.reason.trim() : "";
    if (!maxLines || !reason) {
      violations.push({
        file: relPath,
        reason: "exemptions 条目必须包含正整数 max_lines 与非空 reason 说明",
      });
      continue;
    }
    if (!measurements.has(relPath)) {
      violations.push({
        file: relPath,
        reason: `exemptions 中记录的文件已不存在或不再受检，请清理过期条目（${BASELINE_REL_PATH}）`,
      });
    }
  }

  // 2. 校验 baseline files 条目合法性与过期状态
  for (const [relPath, entry] of baselineMap) {
    const maxLines = parseMaxLines(entry);
    if (!maxLines) {
      violations.push({
        file: relPath,
        reason: `基线条目 max_lines 非法（必须为正整数，${BASELINE_REL_PATH}）`,
      });
      continue;
    }
    if (!measurements.has(relPath)) {
      violations.push({
        file: relPath,
        reason: `基线中记录的文件已不存在，请清理过期条目或运行 node scripts/check-file-size.mjs --update-baseline`,
      });
    }
  }

  // 3. 逐个核对实测行数
  let prodOverLimit = 0;
  let testOverLimit = 0;
  for (const [relPath, info] of measurements) {
    if (info.lines > info.limit) {
      if (info.kind === "test") testOverLimit += 1;
      else prodOverLimit += 1;
    }

    if (exemptionMap.has(relPath)) {
      const entry = exemptionMap.get(relPath);
      const maxLines = parseMaxLines(entry);
      if (maxLines && info.lines > maxLines) {
        violations.push({
          file: relPath,
          lines: info.lines,
          limit: maxLines,
          reason: `豁免文件 ${info.lines} 行超过登记上限 ${maxLines} 行（原因：${entry.reason}）`,
        });
      }
      continue;
    }

    if (baselineMap.has(relPath)) {
      const maxLines = parseMaxLines(baselineMap.get(relPath));
      if (!maxLines) continue;
      if (info.lines > maxLines) {
        violations.push({
          file: relPath,
          lines: info.lines,
          limit: maxLines,
          reason: `老文件行数增长超过基线上限（当前 ${info.lines} 行 > 基线 ${maxLines} 行，只许变小不许变大；建议拆分模块）`,
        });
      } else if (info.lines <= info.limit) {
        violations.push({
          file: relPath,
          lines: info.lines,
          limit: info.limit,
          reason: `老文件已降回阈值 ${info.limit} 行以内（当前 ${info.lines} 行，基线 ${maxLines} 行），请运行 node scripts/check-file-size.mjs --update-baseline 移出基线，防止后续涨回`,
        });
      } else if (maxLines - info.lines >= RATCHET_SHRINK_THRESHOLD) {
        violations.push({
          file: relPath,
          lines: info.lines,
          limit: maxLines,
          reason: `老文件较基线已缩小 ${maxLines - info.lines} 行（当前 ${info.lines} 行，基线 ${maxLines} 行，达到 ${RATCHET_SHRINK_THRESHOLD} 行棘轮收紧阈值），请运行 node scripts/check-file-size.mjs --update-baseline 收紧基线上限`,
        });
      }
      continue;
    }

    if (info.lines > info.limit) {
      const advice =
        info.kind === "prod"
          ? `生产文件 ${info.lines} 行，超过上限 ${PROD_LIMIT} 行（建议新文件控制在 ${PROD_RECOMMENDED} 行以内）；请拆分模块`
          : `测试文件 ${info.lines} 行，超过上限 ${TEST_LIMIT} 行；请按场景拆分测试文件`;
      violations.push({ file: relPath, lines: info.lines, limit: info.limit, reason: advice });
    }
  }

  return {
    violations,
    notices,
    stats: {
      scanned: measurements.size,
      prodOverLimit,
      testOverLimit,
      baselineCount: baselineMap.size,
      exemptionCount: exemptionMap.size,
    },
  };
}

export function runCli(
  argv = process.argv.slice(2),
  { root = REPO_ROOT, baselinePath = join(root, BASELINE_REL_PATH), log = console.log, error = console.error } = {},
) {
  const allowedFlags = new Set(["--update-baseline", "--allow-grow"]);
  const unknown = argv.filter((a) => !allowedFlags.has(a));
  if (unknown.length > 0) {
    error(`未知参数：${unknown.join(" ")}；用法：node scripts/check-file-size.mjs [--update-baseline [--allow-grow]]`);
    return 2;
  }

  const updateBaseline = argv.includes("--update-baseline");
  const allowGrow = argv.includes("--allow-grow");
  if (allowGrow && !updateBaseline) {
    error("--allow-grow 仅可与 --update-baseline 联合使用");
    return 2;
  }

  if (updateBaseline) {
    let existingBaseline = null;
    if (existsSync(baselinePath)) {
      try {
        existingBaseline = loadBaseline(baselinePath);
      } catch (err) {
        error(`无法读取既有基线文件：${err instanceof Error ? err.message : String(err)}`);
        return 1;
      }
    }
    const plan = planBaselineUpdate({ root, existingBaseline, allowGrow });
    if (!plan.ok) {
      for (const item of plan.rejected) {
        error(`✗ ${item.file}：${item.reason}`);
      }
      error("提示：--update-baseline 默认严格只降不升；仅在首次建基线或明确授权时追加 --allow-grow。");
      return 1;
    }
    const next = plan.baseline;
    writeFileSync(baselinePath, `${JSON.stringify(next, null, 2)}\n`, "utf8");
    const prodCount = Object.values(next.files).filter((e) => e.kind === "prod").length;
    const testCount = Object.values(next.files).filter((e) => e.kind === "test").length;
    log(
      `已更新 ${BASELINE_REL_PATH}：共 ${Object.keys(next.files).length} 个超限文件（生产 ${prodCount}、测试 ${testCount}），豁免 ${Object.keys(next.exemptions).length} 个（收紧 ${plan.changes.lowered.length}、移出 ${plan.changes.removed.length}）`,
    );
    return 0;
  }

  const result = checkFileSizes({ root, baselinePath });
  for (const notice of result.notices) {
    log(`ℹ ${notice.message}`);
  }
  if (result.violations.length === 0) {
    log(
      `文件大小基线检查通过（扫描 ${result.stats.scanned} 个文件；基线老文件 ${result.stats.baselineCount} 个，豁免 ${result.stats.exemptionCount} 个）`,
    );
    return 0;
  }
  for (const v of result.violations) {
    error(`✗ ${v.file}：${v.reason}`);
  }
  return 1;
}

if (
  process.argv[1] &&
  existsSync(process.argv[1]) &&
  realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))
) {
  const code = runCli();
  if (code !== 0) process.exitCode = code;
}
