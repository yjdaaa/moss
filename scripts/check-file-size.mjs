#!/usr/bin/env node
// 文件大小基线门禁：
// 1. 生产代码文件上限 800 行（建议新文件控制在 500 行以内）；.rs 生产文件自动剔除顶层 #[cfg(test)] 测试项。
// 2. 测试文件（tests/ 目录、tests.rs、_tests.rs / _test.rs、.test/.browser/.smoke.mjs）上限 2000 行。
// 3. 开发者文档（docs/developer/**/*.md，不含流水账 build-receipts.md）上限 60 KB（按 UTF-8 字节）。
// 4. 既有超限老文件统一登记在 scripts/file-size-baseline.json，只许变小不许变大；达到棘轮收紧阈值或降回上限内须执行收紧。
// 5. 模型数据目录或紧急安全修复可在基线 exemptions 中显式登记 reason 与 max_lines / max_bytes。
// 用法：
//   node scripts/check-file-size.mjs
//   node scripts/check-file-size.mjs --update-baseline              # 严格只降不升（仅降上限/移出降回阈值或已删条目）
//   node scripts/check-file-size.mjs --update-baseline --allow-grow # 仅首次建基线或明确授权时允许抬高/新增超限条目
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, realpathSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { countDocBytes, countSourceCodeLines, stripRustNonCode } from "./file-size-metrics.mjs";

export { countDocBytes, stripRustNonCode };

export const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const BASELINE_REL_PATH = "scripts/file-size-baseline.json";
export const PROD_LIMIT = 800;
export const PROD_RECOMMENDED = 500;
export const TEST_LIMIT = 2000;
export const RATCHET_SHRINK_THRESHOLD = 50;
export const DOC_LIMIT_BYTES = 60 * 1024;
export const DOC_RATCHET_SHRINK_BYTES = 4 * 1024;
export const DOC_SPLIT_GUIDANCE = "把新内容写到新的分片，并在总入口加链接";
export const DOC_EXCLUDED_PATHS = new Set(["docs/developer/build-receipts.md"]);

const SOURCE_EXT_RE = /\.(rs|js|jsx|mjs)$/;
const WALK_SKIP_PREFIXES = [
  "apps/desktop/src-tauri/gen/",
  "target/",
  "frontend/dist/",
  "node_modules/",
];
const SOURCE_SKIP_PREFIXES = [...WALK_SKIP_PREFIXES, "docs/"];
const SKIP_SEGMENT_RE = /(?:^|\/)(?:target|node_modules)\//;
const GIT_MAX_BUFFER = 64 * 1024 * 1024;

export function normalizeRelPath(relPath) {
  return String(relPath).replace(/\\/g, "/").replace(/^\.\//, "");
}

/** 判断相对路径是否属于受检源码范围。 */
export function isTrackedSourcePath(relPath) {
  const norm = normalizeRelPath(relPath);
  if (!SOURCE_EXT_RE.test(norm)) return false;
  if (SOURCE_SKIP_PREFIXES.some((prefix) => norm.startsWith(prefix))) return false;
  if (SKIP_SEGMENT_RE.test(norm)) return false;
  return true;
}

/** 判断相对路径是否属于受检开发者文档范围（docs/developer/ 及其子目录下全部 .md，排除 build-receipts.md）。 */
export function isTrackedDeveloperDocPath(relPath) {
  const norm = normalizeRelPath(relPath);
  if (!norm.startsWith("docs/developer/") || !norm.endsWith(".md")) return false;
  if (DOC_EXCLUDED_PATHS.has(norm)) return false;
  return true;
}

/** 判断相对路径是否属于本门禁受检文件（源码或开发者文档）。 */
export function isTrackedPath(relPath) {
  return isTrackedSourcePath(relPath) || isTrackedDeveloperDocPath(relPath);
}

/** 将文件归类为 "doc"、"test" 或 "prod"。 */
export function classifyFileKind(relPath) {
  const norm = normalizeRelPath(relPath);
  if (isTrackedDeveloperDocPath(norm)) {
    return "doc";
  }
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

/** 统计单个源码文件的受检行数；对 .rs 生产文件排除所有顶层 #[cfg(test)] 项。 */
export function countCodeLines(relPath, text, { kind } = {}) {
  const norm = normalizeRelPath(relPath);
  const resolvedKind = kind ?? classifyFileKind(norm);
  return countSourceCodeLines(norm, text, resolvedKind);
}

function walkTrackedFiles(root, relDir = "") {
  const absDir = relDir ? join(root, relDir) : root;
  const out = [];
  for (const entry of readdirSync(absDir, { withFileTypes: true })) {
    if (entry.name === ".git") continue;
    const rel = relDir ? `${relDir}/${entry.name}` : entry.name;
    if (entry.isDirectory()) {
      if (WALK_SKIP_PREFIXES.some((prefix) => `${rel}/`.startsWith(prefix)) || SKIP_SEGMENT_RE.test(`${rel}/`)) {
        continue;
      }
      out.push(...walkTrackedFiles(root, rel));
    } else if (entry.isFile() && isTrackedPath(rel)) {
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
    return raw.split("\0").filter(Boolean).map(normalizeRelPath).filter(isTrackedPath);
  } catch {
    return walkTrackedFiles(root);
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
  if (kind === "doc") return DOC_LIMIT_BYTES;
  return kind === "test" ? TEST_LIMIT : PROD_LIMIT;
}

function shrinkThresholdForKind(kind) {
  return kind === "doc" ? DOC_RATCHET_SHRINK_BYTES : RATCHET_SHRINK_THRESHOLD;
}

function unitForKind(kind) {
  return kind === "doc" ? "字节" : "行";
}

function parseMaxMetric(entry, fallbackKind = null) {
  if (Number.isInteger(entry) && entry > 0) return entry;
  if (!entry || typeof entry !== "object") return null;
  const kind = entry.kind ?? fallbackKind;
  if (kind === "doc") {
    return Number.isInteger(entry.max_bytes) && entry.max_bytes > 0 ? entry.max_bytes : null;
  }
  if (kind === "prod" || kind === "test") {
    return Number.isInteger(entry.max_lines) && entry.max_lines > 0 ? entry.max_lines : null;
  }
  if (Number.isInteger(entry.max_lines) && entry.max_lines > 0) return entry.max_lines;
  if (Number.isInteger(entry.max_bytes) && entry.max_bytes > 0) return entry.max_bytes;
  return null;
}

function makeBaselineFileEntry(kind, metric) {
  return kind === "doc" ? { kind: "doc", max_bytes: metric } : { kind, max_lines: metric };
}

function measureFiles({ root = REPO_ROOT, files = null, readFile = null } = {}) {
  const candidates = (files ?? listCandidateFiles(root)).map(normalizeRelPath).filter(isTrackedPath);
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
    const metric = kind === "doc" ? countDocBytes(text) : countCodeLines(relPath, text, { kind });
    measurements.set(relPath, { kind, metric, limit: limitForKind(kind) });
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
    if (info.metric > info.limit) {
      baselineFiles[relPath] = makeBaselineFileEntry(info.kind, info.metric);
    }
  }
  return {
    schema_version: 1,
    limits: {
      prod: PROD_LIMIT,
      prod_recommended: PROD_RECOMMENDED,
      test: TEST_LIMIT,
      doc_bytes: DOC_LIMIT_BYTES,
    },
    exemptions: sortObjectKeys(exemptions),
    files: sortObjectKeys(baselineFiles),
  };
}

/**
 * 计算基线更新结果；默认严格只降不升（allowGrow=false）：
 * - 缺少既有基线时拒绝自动新建，提示首次建基线需加 --allow-grow；
 * - 拒绝抬高既有条目 max_lines / max_bytes，也拒绝新增超限文件进入基线；
 * - 仅允许调低既有条目上限或删除已降回阈值内/已删除文件的条目。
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
      metric: parseMaxMetric(entry),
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
    const unit = unitForKind(entry.kind);
    const curMax = parseMaxMetric(entry, entry.kind);
    if (!prevFiles.has(relPath)) {
      added.push({ file: relPath, metric: curMax, limit });
      if (!allowGrow) {
        rejected.push({
          file: relPath,
          kind: "added",
          metric: curMax,
          limit,
          reason: `拒绝新增超限文件进入基线（当前 ${curMax} ${unit} > 上限 ${limit} ${unit}）；默认只降不升，仅首次建基线或明确授权时加 --allow-grow`,
        });
      }
      continue;
    }
    const prevMax = parseMaxMetric(prevFiles.get(relPath), entry.kind);
    if (!prevMax || curMax > prevMax) {
      grown.push({ file: relPath, metric: curMax, prevMax });
      if (!allowGrow) {
        rejected.push({
          file: relPath,
          kind: "grown",
          metric: curMax,
          prevMax,
          reason: `拒绝抬高既有基线上限（当前 ${curMax} ${unit} > 基线 ${prevMax ?? "非法"} ${unit}）；默认只降不升，仅明确授权时加 --allow-grow`,
        });
      }
      continue;
    }
    if (curMax < prevMax) {
      lowered.push({ file: relPath, metric: curMax, prevMax });
    }
  }

  for (const [relPath, prevEntry] of prevFiles) {
    if (!Object.hasOwn(next.files, relPath)) {
      removed.push({ file: relPath, prevMax: parseMaxMetric(prevEntry, classifyFileKind(relPath)) });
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
        stats: {
          scanned: 0,
          prodOverLimit: 0,
          testOverLimit: 0,
          docOverLimit: 0,
          baselineCount: 0,
          exemptionCount: 0,
        },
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
      stats: {
        scanned: measurements.size,
        prodOverLimit: 0,
        testOverLimit: 0,
        docOverLimit: 0,
        baselineCount: 0,
        exemptionCount: 0,
      },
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
    const kind = classifyFileKind(relPath);
    const maxVal = parseMaxMetric(entry, kind);
    const reason = typeof entry?.reason === "string" ? entry.reason.trim() : "";
    if (!maxVal || !reason) {
      const keyName = kind === "doc" ? "max_bytes" : "max_lines";
      violations.push({
        file: relPath,
        reason: `exemptions 条目必须包含正整数 ${keyName} 与非空 reason 说明`,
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
    const kind = classifyFileKind(relPath);
    const maxVal = parseMaxMetric(entry, kind);
    if (!maxVal) {
      const keyName = kind === "doc" ? "max_bytes" : "max_lines";
      violations.push({
        file: relPath,
        reason: `基线条目 ${keyName} 非法（必须为正整数，${BASELINE_REL_PATH}）`,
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

  // 3. 逐个核对实测行数 / 字节数
  let prodOverLimit = 0;
  let testOverLimit = 0;
  let docOverLimit = 0;
  for (const [relPath, info] of measurements) {
    const unit = unitForKind(info.kind);
    const shrinkThreshold = shrinkThresholdForKind(info.kind);
    if (info.metric > info.limit) {
      if (info.kind === "doc") docOverLimit += 1;
      else if (info.kind === "test") testOverLimit += 1;
      else prodOverLimit += 1;
    }

    if (exemptionMap.has(relPath)) {
      const entry = exemptionMap.get(relPath);
      const maxVal = parseMaxMetric(entry, info.kind);
      if (maxVal && info.metric > maxVal) {
        violations.push({
          file: relPath,
          limit: maxVal,
          reason: `豁免文件 ${info.metric} ${unit}超过登记上限 ${maxVal} ${unit}（原因：${entry.reason}）`,
        });
      }
      continue;
    }

    if (baselineMap.has(relPath)) {
      const maxVal = parseMaxMetric(baselineMap.get(relPath), info.kind);
      if (!maxVal) continue;
      if (info.metric > maxVal) {
        const reason =
          info.kind === "doc"
            ? `老文档大小增长超过基线上限（当前 ${info.metric} 字节 > 基线 ${maxVal} 字节，只许变小不许变大）；请${DOC_SPLIT_GUIDANCE}`
            : `老文件行数增长超过基线上限（当前 ${info.metric} 行 > 基线 ${maxVal} 行，只许变小不许变大；建议拆分模块）`;
        violations.push({ file: relPath, limit: maxVal, reason });
      } else if (info.metric <= info.limit) {
        const label = info.kind === "doc" ? "老文档" : "老文件";
        violations.push({
          file: relPath,
          limit: info.limit,
          reason: `${label}已降回阈值 ${info.limit} ${unit}以内（当前 ${info.metric} ${unit}，基线 ${maxVal} ${unit}），请运行 node scripts/check-file-size.mjs --update-baseline 移出基线，防止后续涨回`,
        });
      } else if (maxVal - info.metric >= shrinkThreshold) {
        const label = info.kind === "doc" ? "老文档" : "老文件";
        violations.push({
          file: relPath,
          limit: maxVal,
          reason: `${label}较基线已缩小 ${maxVal - info.metric} ${unit}（当前 ${info.metric} ${unit}，基线 ${maxVal} ${unit}，达到 ${shrinkThreshold} ${unit}棘轮收紧阈值），请运行 node scripts/check-file-size.mjs --update-baseline 收紧基线上限`,
        });
      }
      continue;
    }

    if (info.metric > info.limit) {
      let advice;
      if (info.kind === "doc") {
        advice = `开发者文档 ${info.metric} 字节，超过上限 60 KB（${DOC_LIMIT_BYTES} 字节）；请${DOC_SPLIT_GUIDANCE}`;
      } else if (info.kind === "prod") {
        advice = `生产文件 ${info.metric} 行，超过上限 ${PROD_LIMIT} 行（建议新文件控制在 ${PROD_RECOMMENDED} 行以内）；请拆分模块`;
      } else {
        advice = `测试文件 ${info.metric} 行，超过上限 ${TEST_LIMIT} 行；请按场景拆分测试文件`;
      }
      violations.push({ file: relPath, limit: info.limit, reason: advice });
    }
  }

  return {
    violations,
    notices,
    stats: {
      scanned: measurements.size,
      prodOverLimit,
      testOverLimit,
      docOverLimit,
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
    const docCount = Object.values(next.files).filter((e) => e.kind === "doc").length;
    log(
      `已更新 ${BASELINE_REL_PATH}：共 ${Object.keys(next.files).length} 个超限文件（生产 ${prodCount}、测试 ${testCount}、文档 ${docCount}），豁免 ${Object.keys(next.exemptions).length} 个（收紧 ${plan.changes.lowered.length}、移出 ${plan.changes.removed.length}）`,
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
