#!/usr/bin/env node
// 本地统一验证入口：自动检测改动范围与并发构建进程，按受影响工作区执行检查、格式化与测试。
// 用法：
//   node scripts/verify.mjs                    # 按当前改动范围执行对应检查与测试
//   node scripts/verify.mjs --quick            # 只跑静态门禁、格式检查与 clippy / eslint
//   node scripts/verify.mjs --affected         # 迭代级：Rust 只对改动所在 crate 跑 clippy / test，前端跳过生产构建
//   node scripts/verify.mjs --finish           # 收尾级：默认检查 + 按改动路径自动追加浏览器测试 / E2E，通过后快更桌面程序（linked worktree 默认 --build-only）
//   node scripts/verify.mjs --finish --update  # 在 linked worktree 中显式允许覆盖本机正式版桌面程序
//   node scripts/verify.mjs --full             # 全量检查根工作区、moss-voice-local 与前端
//   node scripts/verify.mjs --browser          # 追加全部前端 Playwright 浏览器交互测试
//   node scripts/verify.mjs --e2e              # 追加前端 build、浏览器交互测试、release moss-host 与 E2E 测试
//   node scripts/verify.mjs --fmt-write        # 只对改动过的 .rs 执行 rustfmt，不碰其他文件
//   node scripts/verify.mjs --check-receipt    # 校验 target/verify-logs/last-verify.json 回执等级与实时工作区指纹（默认要求 --finish）
//   node scripts/verify.mjs --install-hooks    # 启用仓库 .githooks（core.hooksPath）
//   node scripts/verify.mjs --dry-run          # 只打印执行计划
//   node scripts/verify.mjs --force            # 忽略并发构建进程检查
//   node scripts/verify.mjs --serial           # 不并行 Rust / 前端两条线（排查并发问题时用）
// 执行顺序：pre（静态门禁、rustfmt，串行快速失败）→ 采集 preSnap → Rust 线 ∥ 前端线（并行，输出写 target/verify-logs/）
//          → post（前端生产构建、release moss-host、E2E、快更，串行）→ 采集 postSnap 并落盘验证回执。
// 前端生产构建放在 post：laser-api 编译期内嵌 frontend/dist，与 cargo 并行重写 dist 会产生竞争。
// 装有 cargo-nextest 时 Rust 测试默认改用 nextest（跨测试二进制并行，与浏览器测试同时跑时全量约 63 s，cargo test 约 130 s）；
// 设 MOSS_VERIFY_NEXTEST=0 或没装 nextest 时退回 cargo test。2026-12-11 修好满载下的 4 处测试时序问题后改为默认。
// 工作区目前没有可运行的 doctest，nextest 不跑 doctest 由 CI 的 cargo test --workspace 兜底。
// 结尾另打印跨平台提示：改动里本机不编译的平台分支、只改了一边的 .sh / .ps1、没跟着更新的 Tauri 平台 schema。
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import {
  chmodSync, closeSync, createWriteStream, existsSync, linkSync, lstatSync, mkdirSync, openSync,
  readdirSync, readFileSync, readlinkSync, realpathSync, renameSync, rmSync, unlinkSync, writeFileSync, writeSync,
} from "node:fs";
import { dirname, join, posix as posixPath, resolve, win32 as win32Path } from "node:path";
import { fileURLToPath } from "node:url";

export const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const LOCK_REL_PATH = join("target", ".verify.lock");
export const RECEIPT_REL_PATH = join("target", "verify-logs", "last-verify.json");

const HELPER_DIR = "apps/moss-voice-local";
const HELPER_TRIGGER_PREFIXES = ["apps/moss-voice-local/", "crates/moss-voice-local-proto/"];
const ROOT_RUST_PREFIXES = ["crates/", "apps/desktop/", "apps/moss-host/"];
const ROOT_RUST_FILES = new Set(["Cargo.toml", "Cargo.lock", "clippy.toml"]);
export const DESKTOP_INCLUDED_FRONTEND_FILES = new Set([
  "frontend/src/shared/alerts/alertsState.js",
  "frontend/src/features/voice/PrivacyPages.jsx",
  "frontend/src/features/voice/ExtensionPages.jsx",
  "frontend/src/features/voice/DisplayPages.jsx",
  "frontend/src/pages/VoicePage.jsx",
]);
const GIT_MAX_BUFFER = 64 * 1024 * 1024;
const SUBPROCESS_PROBE_TIMEOUT_MS = 15_000;

const LEVEL_RANK = {
  quick: 1,
  affected: 2,
  default: 3,
  finish: 4,
  full: 5,
};

function normalizeRelPath(p) {
  return p.replace(/\\/g, "/");
}

function normalizeFsPath(p, platform = process.platform) {
  let s = String(p ?? "").replace(/\\/g, "/");
  if (s.length > 1) s = s.replace(/\/+$/, "");
  return platform === "win32" ? s.toLowerCase() : s;
}

function isPathWithin(candidate, base, platform = process.platform) {
  const cand = normalizeFsPath(candidate, platform);
  const root = normalizeFsPath(base, platform);
  if (!cand || !root) return false;
  if (cand === root) return true;
  if (root === "/") return cand.startsWith("/");
  return cand.startsWith(`${root}/`);
}

function pathApiFor(samplePath, platform = process.platform) {
  if (process.platform === "win32") {
    return typeof samplePath === "string" && samplePath.startsWith("/") && platform !== "win32"
      ? posixPath
      : win32Path;
  }
  if (
    platform === "win32" &&
    typeof samplePath === "string" &&
    (/^[A-Za-z]:/.test(samplePath) || samplePath.startsWith("\\\\"))
  ) {
    return win32Path;
  }
  return posixPath;
}

function tryRealpath(p, platform = process.platform, realpathFn = realpathSync.native) {
  if (!p) return "";
  const api = pathApiFor(p, platform);
  if (platform === process.platform) {
    try {
      return realpathFn(p);
    } catch {
      const abs = resolve(p);
      const parent = dirname(abs);
      if (parent !== abs) {
        try {
          return join(realpathFn(parent), abs.slice(parent.length + 1));
        } catch {
          return abs;
        }
      }
      return abs;
    }
  }
  return api.resolve(p);
}

function isAbsoluteFsPath(p, platform = process.platform) {
  if (!p || typeof p !== "string") return false;
  if (platform === "win32") {
    return /^[A-Za-z]:[\\/]/.test(p) || /^\\\\[^\\]/.test(p);
  }
  return p.startsWith("/");
}

function isRootRustPath(p) {
  return ROOT_RUST_FILES.has(p) || DESKTOP_INCLUDED_FRONTEND_FILES.has(p) || ROOT_RUST_PREFIXES.some((prefix) => p.startsWith(prefix));
}

function isHelperPath(p) {
  return HELPER_TRIGGER_PREFIXES.some((prefix) => p.startsWith(prefix));
}

/**
 * 检测指定目录是否处于 git linked worktree。
 * 比较 realpathSync.native(resolve(root, gitDir)) 与 realpathSync.native(resolve(root, gitCommonDir))（win32 忽略大小写）；
 * 若 git 查询异常，按 fail-closed `isWorktree: true` 处理以防误覆盖本机正式安装目录。
 */
export function detectWorktreeInfo(root = REPO_ROOT, options = {}) {
  const {
    platform = process.platform,
    execGit = (args) =>
      execFileSync("git", args, {
        cwd: root,
        encoding: "utf8",
        stdio: ["ignore", "pipe", "pipe"],
        timeout: SUBPROCESS_PROBE_TIMEOUT_MS,
      }),
    realpath = (p) => realpathSync.native(p),
  } = options;
  try {
    const rawGitDir = execGit(["rev-parse", "--git-dir"]).trim();
    const rawCommonDir = execGit(["rev-parse", "--git-common-dir"]).trim();
    if (!rawGitDir || !rawCommonDir) {
      return {
        isWorktree: true,
        gitDir: null,
        commonDir: null,
        mainRoot: null,
        error: "git rev-parse 返回空路径",
      };
    }
    const pathApi = pathApiFor(root, platform);
    const realGitDir = realpath(pathApi.resolve(root, rawGitDir));
    const realCommonDir = realpath(pathApi.resolve(root, rawCommonDir));
    const isWorktree = normalizeFsPath(realGitDir, platform) !== normalizeFsPath(realCommonDir, platform);
    return {
      isWorktree,
      gitDir: realGitDir,
      commonDir: realCommonDir,
      mainRoot: pathApi.dirname(realCommonDir),
      error: null,
    };
  } catch (err) {
    return {
      isWorktree: true,
      gitDir: null,
      commonDir: null,
      mainRoot: null,
      error: err instanceof Error ? err.message : String(err),
    };
  }
}

// 本机快更与 E2E 用的 release 构建开启增量编译：只影响本机产物，安装包与 CI 不设此变量、仍按默认 release 配置构建。
export const LOCAL_RELEASE_ENV = { CARGO_PROFILE_RELEASE_INCREMENTAL: "true" };

/** 读取 tauri.conf.json 的 macOS 最低系统版本（cargo tauri build 会把它注入为 MACOSX_DEPLOYMENT_TARGET）。 */
export function readMacosMinimumSystemVersion(root = REPO_ROOT, readFile = (p) => readFileSync(p, "utf8")) {
  try {
    const conf = JSON.parse(readFile(join(root, "apps", "desktop", "src-tauri", "tauri.conf.json")));
    const ver = conf?.bundle?.macOS?.minimumSystemVersion;
    return typeof ver === "string" && ver.trim() ? ver.trim() : null;
  } catch {
    return null;
  }
}

/**
 * 本机 release 构建环境变量：macOS 下同时对齐 tauri.conf.json 的 MACOSX_DEPLOYMENT_TARGET，
 * 避免 moss-host 与 cargo tauri build 之间反复触发 ring / aws-lc-sys / libsqlite3-sys 重编。
 */
export function localReleaseEnv(platform = process.platform, options = {}) {
  const {
    macosMinVersion = platform === "darwin" ? readMacosMinimumSystemVersion() : null,
    baseEnv = process.env,
  } = options;
  if (platform === "darwin" && macosMinVersion && !baseEnv.MACOSX_DEPLOYMENT_TARGET) {
    return { ...LOCAL_RELEASE_ENV, MACOSX_DEPLOYMENT_TARGET: macosMinVersion };
  }
  return { ...LOCAL_RELEASE_ENV };
}

// 收尾级自动追加规则：命中即必跑，模型仍可手动再加 --browser / --e2e。
const BROWSER_TRIGGER_RE = /^(frontend\/src\/|frontend\/index\.html$|frontend\/tests\/(?:[^/]+\.(?:browser|smoke)|_(?:harness|ai-registry-fixture|ai-source-switch|voice-center-fixture))\.mjs$|scripts\/test-frontend-browser\.mjs$)/;
// 发送链路、设备层、HTTP 宿主与前端调后端 / 急停 / 发送相关模块（对应 safety.md §2 高风险类别）
const E2E_TRIGGER_RE = /^(crates\/laser-[^/]+\/src\/|apps\/moss-host\/src\/|frontend\/src\/api\/|frontend\/src\/shared\/(device|job)\/|frontend\/tests\/e2e\/|scripts\/test_e2e\.mjs$|frontend\/src\/(?:engrave\/(?:useEngrave(?:Send|Framing)|engraveSend[^/]*)\.js|features\/draw\/useDraw(?:Job|Framing)\.js|features\/materials\/(?:use)?testBurn[^/]*\.js|app\/SendOverlay\.jsx)$|frontend\/src\/(?:app\/|shared\/(?:device|job|engrave)(?:\/components)?\/)?[^/]*(estop|deviceConnection|drawConnection|engraveRoute|repeatSend|approval|jobProgress|registration|safeAction|confirmSend|aiPreview)[^/]*$)/i;
const DESKTOP_RUNTIME_RE = /^(crates\/[^/]+\/(src|build\.rs|Cargo\.toml)|apps\/desktop\/src-tauri\/(src|build\.rs|Cargo\.toml|tauri\.conf\.json|Info\.plist|capabilities)|apps\/moss-host\/src\/|apps\/moss-voice-local\/src\/|frontend\/(src\/|index\.html$|package\.json$|vite\.config)|Cargo\.(toml|lock)$)/;

/** 收尾级：按改动路径判断要追加的浏览器测试 / E2E 与快更参数（纯函数）。 */
export function planFinish(changedFiles) {
  const files = changedFiles.map(normalizeRelPath);
  return {
    browser: files.some((p) => BROWSER_TRIGGER_RE.test(p)),
    e2e: files.some((p) => E2E_TRIGGER_RE.test(p)),
    quickUpdate: files.some((p) => DESKTOP_RUNTIME_RE.test(p)),
    withVoiceHelper: files.some(isHelperPath),
    withHost: files.some((p) => p.startsWith("apps/moss-host/") || p.startsWith("crates/laser-")),
  };
}

/** 快更命令：macOS 用 .sh，Windows 用 .ps1，其他平台不支持时返回 null；本次已跑 E2E 编过 moss-host 时自动跳过重复编译。 */
export function quickUpdateStep(finish, platform = process.platform, options = {}) {
  if (!finish.quickUpdate) return null;
  const { e2e = false, buildOnly = false } = options;
  const label = buildOnly
    ? "仅验证构建桌面程序（worktree 保护，不覆盖本机安装）"
    : "快更本机正式版桌面程序";
  if (platform === "darwin") {
    const args = ["scripts/quick-update-desktop.sh"];
    if (buildOnly) args.push("--build-only");
    if (finish.withVoiceHelper) args.push("--with-voice-helper");
    if (finish.withHost) {
      args.push("--with-host");
      if (e2e) args.push("--skip-host-build");
    }
    return { id: "quick-update", label, cmd: "bash", args, cwd: ".", locksBuild: true, stage: "post" };
  }
  if (platform === "win32") {
    const args = ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "scripts/quick-update-desktop.ps1"];
    if (buildOnly) args.push("-BuildOnly");
    if (finish.withVoiceHelper) args.push("-WithVoiceHelper");
    if (finish.withHost) {
      args.push("-WithHost");
      if (e2e) args.push("-SkipHostBuild");
    }
    return { id: "quick-update", label, cmd: "powershell.exe", args, cwd: ".", locksBuild: true, stage: "post" };
  }
  return null;
}

/**
 * 结合 worktree 状态与 CLI 参数决定收尾快更模式与执行步骤（纯函数）。
 * quickUpdateMode 取值："install" | "build-only" | "skipped" | "not-needed" | "unsupported-platform"。
 */
export function resolveQuickUpdatePlan(
  finish,
  opts = {},
  worktreeInfo = { isWorktree: false, error: null },
  platform = process.platform,
  e2e = false,
) {
  if (!finish || !finish.quickUpdate) {
    return { mode: "not-needed", buildOnly: false, step: null };
  }
  if (opts.noUpdate) {
    return { mode: "skipped", buildOnly: false, step: null };
  }
  const allowInstall = worktreeInfo.isWorktree === false || (Boolean(opts.update) && !worktreeInfo.error);
  const buildOnly = !allowInstall;
  const step = quickUpdateStep(finish, platform, { e2e, buildOnly });
  if (!step) {
    return { mode: "unsupported-platform", buildOnly, step: null };
  }
  return {
    mode: buildOnly ? "build-only" : "install",
    buildOnly,
    step,
  };
}

// 跨平台提示：本机编译 / 运行不到的平台分支只能靠 CI 对应平台任务验证。
// 交付平台只算 Windows / macOS / Android；Linux 不是桌面交付目标，不提示。
const HOST_PLATFORM = { darwin: "macos", win32: "windows" };
const PLATFORM_LABEL = { windows: "Windows", macos: "macOS", android: "Android" };
const PLATFORM_CODE_RE = /\.(rs|mjs|cjs|js|jsx)$/;
const TAURI_SCHEMA_DIR = "apps/desktop/src-tauri/gen/schemas/";
const TAURI_HOST_SCHEMA = { macos: "macOS-schema.json", windows: "windows-schema.json" };

/** 一行代码涉及的交付平台：Rust 的 cfg / cfg_attr / cfg! 行，或脚本里与 platform 比较的行。 */
export function platformsInLine(line) {
  const found = new Set();
  if (/\bcfg(?:_attr)?!?\s*\(/.test(line)) {
    const rest = line.replace(/not\s*\(\s*unix\s*\)/g, "windows");
    if (/\bwindows\b/.test(rest)) found.add("windows");
    if (/target_os\s*=\s*"macos"|\bunix\b/.test(rest)) found.add("macos");
    if (/target_os\s*=\s*"android"/.test(rest)) found.add("android");
  } else if (/platform/i.test(line)) {
    if (/["'](win32|windows)["']/.test(line)) found.add("windows");
    if (/["'](darwin|macos)["']/.test(line)) found.add("macos");
    if (/["']android["']/.test(line)) found.add("android");
  }
  return found;
}

/**
 * 改动里本机没有编译或运行的平台分支，返回给人看的提示行（纯函数）。
 * 按文件粗判：文件里出现其他平台分支就列出，是否真改到了该分支由人判断。
 */
export function platformBranchHints(changedFiles, { platform = process.platform, readFile, fileExists = () => true } = {}) {
  const host = HOST_PLATFORM[platform] ?? null;
  const files = [...new Set(changedFiles.map(normalizeRelPath))];
  const changed = new Set(files);
  const byPlatform = new Map();
  const add = (p, file) => {
    if (p === host) return;
    if (!byPlatform.has(p)) byPlatform.set(p, []);
    byPlatform.get(p).push(file);
  };
  const hints = [];
  for (const file of files) {
    if (/\.(ps1|bat|cmd)$/i.test(file)) add("windows", file);
    else if (/\.sh$/.test(file)) add("macos", file);
    const pair = file.match(/^(scripts\/.+)\.(sh|ps1)$/);
    if (pair) {
      const other = `${pair[1]}.${pair[2] === "sh" ? "ps1" : "sh"}`;
      if (!changed.has(other) && fileExists(other)) hints.push(`成对脚本只改了一边：${file} 已改，${other} 未同步`);
    }
    // scripts/tests/ 把平台名当测试数据写，不是平台分支
    if (!PLATFORM_CODE_RE.test(file) || file.startsWith("scripts/tests/") || !fileExists(file)) continue;
    let text;
    try {
      text = readFile(file);
    } catch {
      continue;
    }
    const seen = new Set();
    for (const line of text.split("\n")) for (const p of platformsInLine(line)) seen.add(p);
    for (const p of seen) add(p, file);
  }
  const branchLines = [...byPlatform].map(([p, list]) => {
    const shown = list.slice(0, 5).join("、");
    return `${PLATFORM_LABEL[p]} 分支：${shown}${list.length > 5 ? ` 等 ${list.length} 个文件` : ""}`;
  });
  const schemaTouched = files.some((f) => f.startsWith(TAURI_SCHEMA_DIR) || f.startsWith("apps/desktop/src-tauri/capabilities/"));
  if (schemaTouched && host) {
    for (const [p, name] of Object.entries(TAURI_HOST_SCHEMA)) {
      if (p !== host && !changed.has(`${TAURI_SCHEMA_DIR}${name}`)) {
        hints.push(`Tauri 权限有变化，${TAURI_SCHEMA_DIR}${name} 只在 ${PLATFORM_LABEL[p]} 上构建时重新生成，本次没有更新`);
      }
    }
  }
  if (branchLines.length === 0) return hints;
  const where = PLATFORM_LABEL[host] ?? platform;
  return [
    `改动文件含本机（${where}）不编译或不运行的平台分支；改到这些分支时以 CI 对应平台任务为准，报告写 partial 并注明：`,
    ...branchLines.map((l) => `  ${l}`),
    ...hints,
  ];
}

/** 在结尾打印跨平台提示（不影响通过与否）。 */
function printPlatformHints(changedFiles) {
  const hints = platformBranchHints(changedFiles, {
    readFile: (p) => readFileSync(join(REPO_ROOT, p), "utf8"),
    fileExists: (p) => existsSync(join(REPO_ROOT, p)),
  });
  if (hints.length === 0) return;
  console.log(`\n跨平台提示：\n${hints.map((l) => (l.startsWith("  ") ? l : `- ${l}`)).join("\n")}`);
}

/** 读取根工作区成员目录与包名，返回 [{ dir, name }]（按目录长度降序，便于最长前缀匹配）。 */
export function loadWorkspaceCrates(root = REPO_ROOT, readFile = (p) => readFileSync(p, "utf8")) {
  const manifest = readFile(join(root, "Cargo.toml"));
  const block = manifest.match(/^members\s*=\s*\[([\s\S]*?)\]/m);
  if (!block) return [];
  const dirs = [...block[1].matchAll(/"([^"]+)"/g)].map((m) => normalizeRelPath(m[1]).replace(/\/$/, ""));
  const crates = [];
  for (const dir of dirs) {
    const member = readFile(join(root, dir, "Cargo.toml"));
    const name = member.match(/^\[package\][\s\S]*?^name\s*=\s*"([^"]+)"/m);
    if (name) crates.push({ dir, name: name[1] });
  }
  return crates.sort((a, b) => b.dir.length - a.dir.length);
}

/** 把改动路径映射到所属根工作区 crate；有任一根工作区 Rust 改动无法归属（如根 Cargo.toml）时返回 null 表示需全量。 */
export function affectedCrates(files, crates) {
  const names = new Set();
  for (const p of files.map(normalizeRelPath).filter(isRootRustPath)) {
    const hit = DESKTOP_INCLUDED_FRONTEND_FILES.has(p)
      ? crates.find((c) => c.name === "moss-desktop")
      : crates.find((c) => p.startsWith(`${c.dir}/`));
    if (!hit) return null;
    names.add(hit.name);
  }
  return [...names].sort();
}

/** 解析命令行参数。 */
export function parseArgs(argv) {
  const known = new Set([
    "--quick", "--affected", "--finish", "--update", "--no-update", "--check-receipt",
    "--full", "--browser", "--e2e", "--fmt-write", "--install-hooks", "--dry-run",
    "--force", "--serial", "--help", "-h",
  ]);
  for (const arg of argv) {
    if (!known.has(arg)) {
      throw new Error(`未知参数: ${arg}`);
    }
  }
  const update = argv.includes("--update");
  const noUpdate = argv.includes("--no-update");
  if (update && noUpdate) {
    throw new Error("--update 与 --no-update 不能同时使用");
  }
  const opts = {
    quick: argv.includes("--quick"),
    affected: argv.includes("--affected"),
    finish: argv.includes("--finish"),
    update,
    noUpdate,
    checkReceipt: argv.includes("--check-receipt"),
    full: argv.includes("--full"),
    browser: argv.includes("--browser"),
    e2e: argv.includes("--e2e"),
    fmtWrite: argv.includes("--fmt-write"),
    installHooks: argv.includes("--install-hooks"),
    dryRun: argv.includes("--dry-run"),
    force: argv.includes("--force"),
    serial: argv.includes("--serial"),
    help: argv.includes("--help") || argv.includes("-h"),
  };
  // 混用时保留更完整的验证，执行计划与回执使用同一组参数。
  opts.quick = isQuickOnly(opts);
  return opts;
}

function isQuickOnly({ quick, finish, affected, full, browser, e2e, update }) {
  return Boolean(quick && !finish && !affected && !full && !browser && !e2e && !update);
}

/** 计算本次实际运行对应的验证等级。 */
export function resolveVerifyLevel(opts = {}) {
  if (!opts.finish && opts.quick) return "quick";
  if (opts.full) return "full";
  if (opts.finish) return "finish";
  if (opts.affected) return "affected";
  return "default";
}

/** 按改动路径列表与运行选项生成验证步骤计划（纯函数）。 */
export function planVerification(changedFiles, options = {}) {
  const {
    affected = false,
    full = false,
    browser = false,
    e2e = false,
    fmtWrite = false,
    crates = [],
    nextest = false,
    platform = process.platform,
    macosMinVersion,
    baseEnv = process.env,
  } = options;
  const pureQuick = isQuickOnly(options);
  const files = [...new Set(changedFiles.map(normalizeRelPath).filter(Boolean))];
  const steps = [
    { id: "check-crate-layers", label: "crate 分层与清单检查", cmd: process.execPath, args: ["scripts/check-crate-layers.mjs"], cwd: ".", locksBuild: false, stage: "pre" },
    { id: "check-protocol-catalog", label: "AI 协议目录与受控域名检查", cmd: process.execPath, args: ["scripts/check-protocol-catalog.mjs"], cwd: ".", locksBuild: false, stage: "pre" },
    { id: "check-file-size", label: "文件大小基线检查", cmd: process.execPath, args: ["scripts/check-file-size.mjs"], cwd: ".", locksBuild: false, stage: "pre" },
    { id: "check-frontend-layers", label: "前端单向引用层级检查", cmd: process.execPath, args: ["scripts/check-frontend-layers.mjs"], cwd: ".", locksBuild: false, stage: "pre" },
    { id: "check-repo-hygiene", label: "仓库静态规范检查", cmd: process.execPath, args: ["scripts/check-repo-hygiene.mjs"], cwd: ".", locksBuild: false, stage: "pre" },
  ];
  if (!pureQuick) {
    steps.push({ id: "scripts-tests", label: "脚本单测", cmd: process.execPath, args: ["--test", "scripts/tests/crate-layers.test.mjs", "scripts/tests/file-size.test.mjs", "scripts/tests/frontend-layers.test.mjs", "scripts/tests/repo-hygiene.test.mjs", "scripts/tests/speaker-calibration.test.mjs", "scripts/tests/verify.test.mjs", "scripts/tests/worktree-setup.test.mjs"], cwd: ".", locksBuild: false, stage: "pre" });
  }

  const changedRootRs = files.filter((p) => p.endsWith(".rs") && !p.startsWith("apps/moss-voice-local/") && !p.startsWith("apps/desktop/src-tauri/gen/"));
  const changedHelperRs = files.filter((p) => p.endsWith(".rs") && p.startsWith("apps/moss-voice-local/"));
  const touchRootRust = full || files.some(isRootRustPath);
  const touchHelper = full || files.some(isHelperPath);
  const touchFrontend = full || e2e || files.some((p) => p.startsWith("frontend/"));
  const fallbackQuickRoot = !full && files.length === 0;
  // --affected：只对改动所在 crate 跑 clippy / test；无法归属时退回全量工作区
  const scopedCrates = affected && !full ? affectedCrates(files, crates) : null;
  const cargoScope = scopedCrates && scopedCrates.length > 0 ? scopedCrates.flatMap((name) => ["-p", name]) : ["--workspace"];
  const scopeLabel = cargoScope[0] === "--workspace" ? "根工作区" : `改动 crate（${scopedCrates.join("、")}）`;

  if (fmtWrite) {
    const rsFiles = files.filter((p) => p.endsWith(".rs") && !p.startsWith("apps/desktop/src-tauri/gen/"));
    if (rsFiles.length > 0) {
      steps.push({ id: "rustfmt-write", label: "格式化改动的 .rs 文件", cmd: "rustfmt", args: ["--edition", "2024", ...rsFiles], cwd: ".", locksBuild: false, stage: "pre" });
    }
  }

  if (touchRootRust || fallbackQuickRoot) {
    if (!full && changedRootRs.length > 0) {
      steps.push({ id: "root-fmt", label: "根工作区 rustfmt 检查（仅改动文件）", cmd: "rustfmt", args: ["--edition", "2024", "--check", ...changedRootRs], cwd: ".", locksBuild: false, stage: "pre" });
    } else {
      steps.push({ id: "root-fmt", label: "根工作区 rustfmt 检查", cmd: "cargo", args: ["fmt", "--all", "--", "--check"], cwd: ".", locksBuild: false, stage: "pre" });
    }
    steps.push({ id: "root-clippy", label: `${scopeLabel} clippy 检查`, cmd: "cargo", args: ["clippy", ...cargoScope, "--all-targets", "--", "-D", "warnings"], cwd: ".", locksBuild: true, stage: "rust" });
    if (!pureQuick && touchRootRust) {
      if (nextest) {
        steps.push({ id: "root-test", label: `${scopeLabel} Rust 测试（nextest）`, cmd: "cargo", args: ["nextest", "run", ...cargoScope, "--no-tests=pass", "--status-level=fail", "--final-status-level=slow"], cwd: ".", locksBuild: true, stage: "rust" });
      } else {
        steps.push({ id: "root-test", label: `${scopeLabel} Rust 测试`, cmd: "cargo", args: ["test", ...cargoScope], cwd: ".", locksBuild: true, stage: "rust" });
      }
    }
  }

  if (touchHelper) {
    if (!full && changedHelperRs.length > 0) {
      const relHelperRs = changedHelperRs.map((p) => p.slice(`${HELPER_DIR}/`.length));
      steps.push({ id: "helper-fmt", label: "moss-voice-local rustfmt 检查（仅改动文件）", cmd: "rustfmt", args: ["--edition", "2024", "--check", ...relHelperRs], cwd: HELPER_DIR, locksBuild: false, stage: "pre" });
    } else {
      steps.push({ id: "helper-fmt", label: "moss-voice-local rustfmt 检查", cmd: "cargo", args: ["fmt", "--all", "--", "--check"], cwd: HELPER_DIR, locksBuild: false, stage: "pre" });
    }
    steps.push({ id: "helper-clippy", label: "moss-voice-local clippy 检查", cmd: "cargo", args: ["clippy", "--all-targets", "--", "-D", "warnings"], cwd: HELPER_DIR, locksBuild: true, stage: "rust" });
    if (!pureQuick) {
      steps.push({ id: "helper-test", label: "moss-voice-local 测试", cmd: "cargo", args: ["test"], cwd: HELPER_DIR, locksBuild: true, stage: "rust" });
    }
  }

  const npmCmd = process.platform === "win32" ? "npm.cmd" : "npm";
  if (touchFrontend || fallbackQuickRoot) {
    steps.push({ id: "frontend-lint", label: "前端 ESLint 检查", cmd: npmCmd, args: ["--prefix", "frontend", "run", "lint"], cwd: ".", locksBuild: false, stage: "frontend" });
    if (!pureQuick && touchFrontend) {
      steps.push({ id: "frontend-test", label: "前端单元测试", cmd: npmCmd, args: ["--prefix", "frontend", "test"], cwd: ".", locksBuild: false, stage: "frontend" });
      if (!affected || full) {
        steps.push({ id: "frontend-build", label: "前端生产构建", cmd: npmCmd, args: ["--prefix", "frontend", "run", "build"], cwd: ".", locksBuild: true, stage: "post" });
      }
    }
  }

  if (browser || e2e) {
    steps.push({ id: "frontend-browser", label: "前端 Playwright 浏览器交互测试", cmd: process.execPath, args: ["scripts/test-frontend-browser.mjs"], cwd: ".", locksBuild: true, stage: "frontend", env: { MOSS_VERIFY_BROWSER: "1" } });
  }

  if (e2e) {
    if (!steps.some((s) => s.id === "frontend-build")) {
      steps.push({ id: "frontend-build", label: "前端生产构建", cmd: npmCmd, args: ["--prefix", "frontend", "run", "build"], cwd: ".", locksBuild: true, stage: "post" });
    }
    const releaseEnv = localReleaseEnv(platform, {
      macosMinVersion: macosMinVersion !== undefined ? macosMinVersion : (platform === "darwin" ? readMacosMinimumSystemVersion() : null),
      baseEnv,
    });
    steps.push({ id: "host-release-build", label: "构建 release moss-host（E2E 依赖）", cmd: "cargo", args: ["build", "--release", "-p", "moss-host"], cwd: ".", locksBuild: true, stage: "post", env: releaseEnv });
    steps.push({ id: "e2e", label: "回环 E2E 测试", cmd: process.execPath, args: ["scripts/test_e2e.mjs"], cwd: ".", locksBuild: true, stage: "post" });
  }

  return steps;
}

/** 把步骤按执行阶段分组：pre 串行 → rust ∥ frontend 并行 → post 串行；serial 时两条线依次执行。 */
export function groupStages(steps, { serial = false } = {}) {
  const of = (stage) => steps.filter((s) => (s.stage ?? "pre") === stage);
  const lanes = [of("rust"), of("frontend")].filter((lane) => lane.length > 0);
  const parallel = serial ? lanes.map((lane) => [lane]) : [lanes];
  return [[of("pre")], ...parallel, [of("post")]]
    .map((group) => group.filter((lane) => lane.length > 0))
    .filter((group) => group.length > 0);
}

/** 解析 ps 输出中的并发构建/测试进程，排除当前进程及常见父级 shell/检测命令。 */
export function detectActiveBuildProcesses(psOutput, selfPid = process.pid) {
  const hits = [];
  // Windows 命令行形如 `"C:\…\cargo.exe" test`：允许反斜杠 / 引号分隔与 `.exe` 后缀
  const toolRe = /(?:^|[\s/\\"])(cargo|rustc|vite|playwright|test_e2e\.mjs|test-frontend-browser\.mjs)(?:\.exe)?(?:["\s]|$)/i;
  for (const raw of psOutput.split(/\r?\n/)) {
    const line = raw.trim();
    if (!line) continue;
    const m = line.match(/^(\d+)\s+(.+)$/);
    if (!m) continue;
    const pid = Number(m[1]);
    const cmdline = m[2];
    if (pid === selfPid) continue;
    if (/\bverify\.mjs\b/.test(cmdline)) continue;
    if (toolRe.test(cmdline)) {
      hits.push({ pid, cmdline });
    }
  }
  return hits;
}

function tokenizeCmdline(cmdline, platform = process.platform) {
  const tokens = [];
  let cur = "";
  let hasToken = false;
  let inSingle = false;
  let inDouble = false;
  for (let i = 0; i < cmdline.length; i += 1) {
    const ch = cmdline[i];
    if (inSingle) {
      if (ch === "'") inSingle = false;
      else cur += ch;
      continue;
    }
    if (inDouble) {
      if (ch === "\\") {
        const next = cmdline[i + 1];
        if (next === '"' || (platform !== "win32" && next === "\\")) {
          cur += next;
          i += 1;
          continue;
        }
      }
      if (ch === '"') inDouble = false;
      else cur += ch;
      continue;
    }
    if (/\s/.test(ch)) {
      if (hasToken) {
        tokens.push(cur);
        cur = "";
        hasToken = false;
      }
      continue;
    }
    if (ch === "'") {
      inSingle = true;
      hasToken = true;
      continue;
    }
    if (ch === '"') {
      inDouble = true;
      hasToken = true;
      continue;
    }
    cur += ch;
    hasToken = true;
  }
  if (hasToken) tokens.push(cur);
  return tokens;
}

function extractPathsFromCmdline(tokens, platform = process.platform) {
  const found = [];
  for (const tok of tokens) {
    if (isAbsoluteFsPath(tok, platform)) {
      found.push(tok);
      continue;
    }
    const eqIdx = tok.indexOf("=");
    if (eqIdx > 0) {
      const rhs = tok.slice(eqIdx + 1);
      if (isAbsoluteFsPath(rhs, platform)) {
        found.push(rhs);
      }
      for (const part of rhs.split("=")) {
        if (isAbsoluteFsPath(part, platform)) found.push(part);
      }
    }
  }
  return found;
}

const EXPLICIT_PATH_FLAGS = new Set([
  "--out-dir",
  "--target-dir",
  "--manifest-path",
  "--prefix",
  "-C",
  "--cwd",
  "--config",
]);

const EXPLICIT_EQ_KEYS = new Set([
  "--out-dir",
  "--target-dir",
  "--manifest-path",
  "--prefix",
  "--cwd",
  "--config",
  "dependency",
  "native",
  "crate",
  "framework",
  "all",
  "-Ldependency",
  "-Lnative",
  "-Lall",
]);

function isToolchainCachePath(p) {
  return /[\\/]\.(cargo|rustup)[\\/]/i.test(p);
}

function hasExplicitExternalWorkPath(tokens, platform = process.platform) {
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i];
    if (EXPLICIT_PATH_FLAGS.has(tok) && i + 1 < tokens.length && isAbsoluteFsPath(tokens[i + 1], platform)) {
      return true;
    }
    if (tok === "-L" && i + 1 < tokens.length) {
      const next = tokens[i + 1];
      const val = next.includes("=") ? next.slice(next.indexOf("=") + 1) : next;
      if (isAbsoluteFsPath(val, platform) && !isToolchainCachePath(val)) return true;
    }
    const eqIdx = tok.indexOf("=");
    if (eqIdx > 0) {
      const key = tok.slice(0, eqIdx);
      const val = tok.slice(eqIdx + 1);
      if (EXPLICIT_EQ_KEYS.has(key) && isAbsoluteFsPath(val, platform) && !isToolchainCachePath(val)) {
        return true;
      }
    }
    if (isAbsoluteFsPath(tok, platform) && !isToolchainCachePath(tok)) {
      if (/[\\/]node_modules[\\/]/i.test(tok)) return true;
      if (/(?:^|[\\/])(test_e2e\.mjs|test-frontend-browser\.mjs|Cargo\.toml|vite\.config\.[mc]?[jt]s|playwright\.config\.[mc]?[jt]s)$/i.test(tok)) {
        return true;
      }
      if (/[\\/]scripts[\\/][^\\/]+\.mjs$/i.test(tok)) return true;
      if (/\.rs$/i.test(tok)) return true;
    }
  }
  return false;
}

/** 解析 `lsof -a -d cwd -p <pids> -Fn` 输出为 Map<pid, cwdPath>。 */
export function parseLsofCwdOutput(output) {
  const map = new Map();
  let currentPid = null;
  for (const raw of String(output ?? "").split(/\r?\n/)) {
    if (!raw) continue;
    const tag = raw[0];
    const rest = raw.slice(1);
    if (tag === "p" && /^\d+$/.test(rest)) {
      currentPid = Number(rest);
    } else if (tag === "n" && currentPid !== null && rest) {
      map.set(currentPid, rest);
    }
  }
  return map;
}

/** 批量读取一组 PID 的当前工作目录（macOS 用 lsof，Linux 优先读 /proc/<pid>/cwd 回退 lsof）。 */
export function readProcessCwds(pids, platform = process.platform, options = {}) {
  const uniquePids = [...new Set(pids.filter((p) => Number.isInteger(p) && p > 0))];
  const map = new Map();
  if (uniquePids.length === 0 || platform === "win32") return map;

  const {
    realpathFn = (p) => realpathSync.native(p),
    spawnLsof = (pidList) =>
      spawnSync("lsof", ["-a", "-d", "cwd", "-p", pidList.join(","), "-Fn"], {
        encoding: "utf8",
        stdio: ["ignore", "pipe", "ignore"],
        timeout: SUBPROCESS_PROBE_TIMEOUT_MS,
      }),
  } = options;

  let unresolved = uniquePids;
  if (platform === "linux") {
    const rest = [];
    for (const pid of uniquePids) {
      try {
        map.set(pid, realpathFn(`/proc/${pid}/cwd`));
      } catch {
        rest.push(pid);
      }
    }
    unresolved = rest;
  }

  if (unresolved.length > 0 && (platform === "darwin" || platform === "linux")) {
    try {
      const res = spawnLsof(unresolved);
      if (res && typeof res.stdout === "string" && res.stdout.length > 0) {
        for (const [pid, cwd] of parseLsofCwdOutput(res.stdout)) {
          if (!map.has(pid)) map.set(pid, cwd);
        }
      }
    } catch {
      // lsof 不可用或超时时退回未知 cwd 规则
    }
  }
  return map;
}

function getPidCwd(pidCwds, pid) {
  if (!pidCwds) return undefined;
  if (pidCwds instanceof Map) return pidCwds.get(pid);
  if (typeof pidCwds === "object") return pidCwds[pid];
  return undefined;
}

/**
 * 按工作树精确归属过滤并发构建/测试进程：
 * ① cmdline 含落在 realRepo / realTarget 边界内的路径 ➔ 拦截；
 * ② 已知进程 cwd：在 realRepo / realTarget 内 ➔ 拦截，在外部 ➔ 排除（放行其他 worktree 构建）；
 * ③ cwd 未知：cmdline 明确带指向其他目录的路径参数则排除，否则对裸构建命令保守拦截。
 */
export function filterProcessesForWorktree(hits, options = {}) {
  if (!Array.isArray(hits) || hits.length === 0) return [];
  const {
    repoRoot = REPO_ROOT,
    targetDir,
    platform = process.platform,
    pidCwds,
    realpathFn = realpathSync.native,
  } = options;

  const pathApi = pathApiFor(repoRoot, platform);
  const rawRepo = pathApi.resolve(repoRoot);
  const realRepo = tryRealpath(repoRoot, platform, realpathFn);
  const defaultTarget = pathApi.join(realRepo, "target");
  const rawTarget = targetDir ? pathApi.resolve(targetDir) : pathApi.join(rawRepo, "target");
  const realTarget = targetDir ? tryRealpath(targetDir, platform, realpathFn) : defaultTarget;

  const bases = [...new Set([realRepo, realTarget, rawRepo, rawTarget].filter(Boolean))];
  const matchesThisWorktree = (candidate) => {
    if (!candidate) return false;
    if (bases.some((b) => isPathWithin(candidate, b, platform))) return true;
    if (platform === process.platform && isAbsoluteFsPath(candidate, platform)) {
      const resolvedCand = tryRealpath(candidate, platform, realpathFn);
      if (resolvedCand !== candidate && bases.some((b) => isPathWithin(resolvedCand, b, platform))) {
        return true;
      }
    }
    return false;
  };

  const resolvedCwds = pidCwds !== undefined
    ? pidCwds
    : (platform === process.platform ? readProcessCwds(hits.map((h) => h.pid), platform, { realpathFn }) : new Map());

  const matched = [];
  for (const hit of hits) {
    const tokens = tokenizeCmdline(hit.cmdline, platform);
    const cmdPaths = extractPathsFromCmdline(tokens, platform);
    // 规则 ①：命令行显式引用当前工作树或其 target 目录（含 cwd 在 ~/.cargo/registry 的第三方依赖 rustc）
    if (cmdPaths.some(matchesThisWorktree)) {
      matched.push(hit);
      continue;
    }

    // 规则 ②：已知进程 cwd
    const rawCwd = getPidCwd(resolvedCwds, hit.pid);
    if (typeof rawCwd === "string" && rawCwd.length > 0) {
      if (matchesThisWorktree(rawCwd)) {
        matched.push(hit);
      }
      continue;
    }

    // 规则 ③：cwd 未知时，排除明确指向其他目录的进程，保守保留裸 cargo test 等命令
    if (hasExplicitExternalWorkPath(tokens, platform)) {
      continue;
    }
    matched.push(hit);
  }
  return matched;
}

/** 检查指定 PID 是否存活（EPERM 视为存活，ESRCH 视为已死）。 */
export function isPidAlive(pid, killFn = process.kill) {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    killFn(pid, 0);
    return true;
  } catch (err) {
    return Boolean(err && err.code === "EPERM");
  }
}

/** 读取指定工作树的 target/.verify.lock（不存在或无法解析时返回 null）。 */
export function readVerifyLock(root = REPO_ROOT) {
  const lockPath = join(root, LOCK_REL_PATH);
  if (!existsSync(lockPath)) return null;
  try {
    const parsed = JSON.parse(readFileSync(lockPath, "utf8"));
    return parsed && typeof parsed === "object" ? parsed : null;
  } catch {
    return null;
  }
}

// 锁文件内容为空或损坏、且修改时间在宽限期内时，视为对方正在建锁，不得回收
export const LOCK_INIT_GRACE_MS = 5000;
// linkSync 在这些错误码下表示文件系统不支持硬链接，回退 wx 建锁
const LINK_UNSUPPORTED_CODES = new Set(["EXDEV", "EPERM", "ENOSYS", "ENOTSUP", "EOPNOTSUPP"]);

function statIno(p) {
  try {
    return lstatSync(p).ino;
  } catch (err) {
    if (err && err.code === "ENOENT") return null;
    throw err;
  }
}

/** 先把完整 JSON 写入独有临时文件，再用硬链接原子发布：锁文件一旦可见就是完整内容。 */
function publishVerifyLock(lockPath, payload, { pid, linkFn }) {
  const tmpPath = join(dirname(lockPath), `.verify.lock.tmp-${pid}-${randomUUID().slice(0, 8)}`);
  try {
    writeFileSync(tmpPath, payload, { encoding: "utf8", flag: "wx" });
    try {
      linkFn(tmpPath, lockPath);
      return;
    } catch (err) {
      if (!err || !LINK_UNSUPPORTED_CODES.has(err.code)) throw err;
    }
    // 不支持硬链接时回退 wx：存在极短的空文件窗口，由读取方的 LOCK_INIT_GRACE_MS 宽限期兜底
    const fd = openSync(lockPath, "wx");
    try {
      writeSync(fd, payload, 0, "utf8");
    } finally {
      closeSync(fd);
    }
  } finally {
    rmSync(tmpPath, { force: true });
  }
}

/** 回收已死或损坏的锁：先改名到独有临时名再核对 inode，改走的不是原锁时把它还回去。 */
function reclaimStaleLock(lockPath, expectedIno, pid) {
  const stalePath = join(dirname(lockPath), `.verify.lock.stale-${pid}-${randomUUID().slice(0, 8)}`);
  try {
    renameSync(lockPath, stalePath);
  } catch (err) {
    if (err && err.code === "ENOENT") return;
    throw err;
  }
  if (statIno(stalePath) !== expectedIno) {
    // 改名前一刻锁已被别人回收并重建：还原这把新锁；EEXIST 说明已有更新的锁，放弃还原
    try {
      linkSync(stalePath, lockPath);
    } catch (err) {
      if (err && LINK_UNSUPPORTED_CODES.has(err.code)) {
        if (!existsSync(lockPath)) renameSync(stalePath, lockPath);
      } else if (!err || err.code !== "EEXIST") {
        throw err;
      }
    }
  }
  rmSync(stalePath, { force: true });
}

/**
 * 获取当前工作树构建互斥锁 `<root>/target/.verify.lock`。
 * 临时文件 + `linkSync` 原子发布（不支持硬链接时回退 `wx`）；锁已存在时：持锁 PID 存活则拒绝，
 * 内容未就绪且在宽限期内则拒绝且不删除，已死或超期损坏则按 inode 校验回收后重试一次。
 */
export function acquireVerifyLock(root = REPO_ROOT, options = {}) {
  const {
    pid = process.pid,
    argv = process.argv.slice(2),
    killFn = process.kill,
    now = () => new Date().toISOString(),
    nowMs = () => Date.now(),
    linkFn = linkSync,
  } = options;
  const lockPath = join(root, LOCK_REL_PATH);
  mkdirSync(dirname(lockPath), { recursive: true });

  const payload = `${JSON.stringify({ pid, startedAt: now(), argv })}\n`;
  let released = false;
  let ownIno = null;

  const release = () => {
    if (released) return;
    released = true;
    const current = readVerifyLock(root);
    if (!current || current.pid !== pid || statIno(lockPath) !== ownIno) return;
    try {
      unlinkSync(lockPath);
    } catch (err) {
      if (!err || err.code !== "ENOENT") throw err;
    }
  };
  const rejected = (holder, extra = {}) => ({ ok: false, lockPath, holder, release: () => {}, ...extra });

  for (let attempt = 0; attempt < 2; attempt += 1) {
    try {
      publishVerifyLock(lockPath, payload, { pid, linkFn });
      ownIno = statIno(lockPath);
      return { ok: true, lockPath, holder: null, release };
    } catch (err) {
      if (!err || err.code !== "EEXIST") throw err;
    }

    const inoBefore = statIno(lockPath);
    if (inoBefore === null) continue;
    const existing = readVerifyLock(root);
    if (existing && Number.isInteger(existing.pid)) {
      if (isPidAlive(existing.pid, killFn)) return rejected(existing);
    } else {
      let mtimeMs;
      try {
        mtimeMs = lstatSync(lockPath).mtimeMs;
      } catch (err) {
        if (err && err.code === "ENOENT") continue;
        throw err;
      }
      if (nowMs() - mtimeMs < LOCK_INIT_GRACE_MS) return rejected(null, { initializing: true });
    }
    if (attempt > 0) break;
    if (statIno(lockPath) !== inoBefore) continue;
    reclaimStaleLock(lockPath, inoBefore, pid);
  }
  return rejected(readVerifyLock(root));
}

/** 解析 Windows .cmd/.bat 命令的跨平台执行规格，避免 Node CVE-2024-27980 修复后直接 spawn .cmd 报 EINVAL。 */
export function buildSpawnSpec(cmd, args, platform = process.platform, comSpec = process.env.ComSpec) {
  if (platform === "win32" && /\.(cmd|bat)$/i.test(cmd)) {
    return { cmd: comSpec || "cmd.exe", args: ["/d", "/c", cmd, ...args] };
  }
  return { cmd, args };
}

function splitRustfmtArgs(args) {
  const firstFileIdx = args.findIndex((a, i) => !a.startsWith("-") && args[i - 1] !== "--edition");
  return firstFileIdx >= 0
    ? { prefix: args.slice(0, firstFileIdx), files: args.slice(firstFileIdx) }
    : { prefix: args, files: [] };
}

function rustfmtRepoFiles(step) {
  const { files } = splitRustfmtArgs(step.args);
  const base = step.cwd && step.cwd !== "." ? `${normalizeRelPath(step.cwd).replace(/\/$/, "")}/` : "";
  return files.map((f) => normalizeRelPath(`${base}${f}`));
}

/** rustfmt-write 已原地格式化同一批文件时，省掉紧随其后对相同文件列表的只读 rustfmt --check。 */
export function dedupeFmtSteps(steps) {
  const writeStep = steps.find((s) => s.id === "rustfmt-write" && s.cmd === "rustfmt");
  if (!writeStep) return steps;
  const formatted = new Set(rustfmtRepoFiles(writeStep));
  if (formatted.size === 0) return steps;
  return steps.filter((step) => {
    if ((step.id !== "root-fmt" && step.id !== "helper-fmt") || step.cmd !== "rustfmt") return true;
    const targets = rustfmtRepoFiles(step);
    return targets.length === 0 || targets.some((f) => !formatted.has(f));
  });
}

/** 解析单步命令在当前工作区的实际可执行参数；若无需执行则返回 null。 */
export function resolveStep(step, root = REPO_ROOT, fileExists = existsSync) {
  if (step.id === "scripts-tests") {
    const testDir = join(root, "scripts", "tests");
    const files = readdirSync(testDir)
      .filter((name) => name.endsWith(".test.mjs"))
      .sort()
      .map((name) => `scripts/tests/${name}`);
    return { ...step, args: ["--test", ...files] };
  }
  if (step.cmd === "rustfmt") {
    const baseCwd = join(root, step.cwd);
    const { prefix, files: candidates } = splitRustfmtArgs(step.args);
    const existing = candidates.filter((a) => fileExists(join(baseCwd, a)));
    if (existing.length === 0) {
      if (step.id === "rustfmt-write") return null;
      return { ...step, label: step.label.replace("（仅改动文件）", ""), cmd: "cargo", args: ["fmt", "--all", "--", "--check"] };
    }
    return { ...step, args: [...prefix, ...existing] };
  }
  return step;
}

function readChangedFilesInfo(root) {
  const statusOut = execFileSync("git", ["status", "--porcelain", "-z", "-uall"], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: GIT_MAX_BUFFER,
  });
  const dirty = [];
  const entries = statusOut.split("\0");
  for (let i = 0; i < entries.length; i += 1) {
    const entry = entries[i];
    if (!entry) continue;
    const xy = entry.slice(0, 2);
    const path = entry.slice(3);
    if (path) {
      dirty.push(path);
    }
    if ((xy.startsWith("R") || xy.startsWith("C")) && entries[i + 1]) {
      dirty.push(entries[i + 1]);
      i += 1;
    }
  }
  if (dirty.length > 0) {
    return { files: [...new Set(dirty)].map(normalizeRelPath), source: "working-tree" };
  }
  try {
    const diffOut = execFileSync("git", ["diff", "--name-only", "-z", "HEAD~1", "HEAD"], {
      cwd: root,
      encoding: "utf8",
      maxBuffer: GIT_MAX_BUFFER,
      stdio: ["ignore", "pipe", "ignore"],
    });
    const files = diffOut.split("\0").filter(Boolean).map(normalizeRelPath);
    return { files, source: files.length > 0 ? "head-commit" : "none" };
  } catch {
    return { files: [], source: "none" };
  }
}

function readChangedFiles(root) {
  return readChangedFilesInfo(root).files;
}

function readActiveProcesses(selfPid = process.pid) {
  try {
    // Windows 没有 ps：用 CIM 列出“PID 命令行”，格式与 ps 输出一致，交给同一个解析函数
    const psOut = process.platform === "win32"
      ? execFileSync(
        "powershell.exe",
        [
          "-NoProfile",
          "-NonInteractive",
          "-Command",
          "Get-CimInstance Win32_Process | Where-Object { $_.CommandLine } | ForEach-Object { \"$($_.ProcessId) $($_.CommandLine)\" }",
        ],
        { encoding: "utf8", windowsHide: true, timeout: SUBPROCESS_PROBE_TIMEOUT_MS },
      )
      : execFileSync("ps", ["-axo", "pid=,command="], { encoding: "utf8", timeout: SUBPROCESS_PROBE_TIMEOUT_MS });
    return detectActiveBuildProcesses(psOut, selfPid);
  } catch {
    return [];
  }
}

/**
 * 检测指定工作树是否有活跃构建或测试（结合 `.verify.lock` 存活 PID 与工作树归属进程过滤）。
 * 供 `verify.mjs` 与 `worktree-setup.mjs` 共用。
 */
export function detectWorktreeActiveBuilds(root = REPO_ROOT, options = {}) {
  const {
    selfPid = process.pid,
    platform = process.platform,
    targetDir,
    killFn = process.kill,
    listProcesses = () => readActiveProcesses(selfPid),
    pidCwds,
  } = options;
  const lock = readVerifyLock(root);
  const lockHolder = lock && Number.isInteger(lock.pid) && lock.pid !== selfPid && isPidAlive(lock.pid, killFn)
    ? lock
    : null;
  const allHits = listProcesses();
  const processes = filterProcessesForWorktree(allHits, {
    repoRoot: root,
    targetDir,
    platform,
    pidCwds,
  });
  return {
    busy: Boolean(lockHolder) || processes.length > 0,
    lockHolder,
    processes,
  };
}

/**
 * 计算工作区零 Git 对象污染的确定性 SHA-256 指纹（绝不使用 GIT_INDEX_FILE / git write-tree）。
 * `fingerprint` 只覆盖磁盘上实际存在的非忽略条目（F / L / G），不混入 headOid 与已删除条目 D：
 * 本地 `git commit` 前后磁盘内容不变时指纹恒等；验证后任何增删改或改权限都会改变指纹。
 * `entries` 仍保留 D 与 headOid，供 diffSnapshotsForTaint 检测运行中途删文件与切换 HEAD。
 * 返回 `{ headOid, fingerprint, entries }`。
 */
export function computeWorktreeFingerprint(root = REPO_ROOT) {
  const headOid = readHeadOid(root);

  const pathSet = new Set();
  const lsOut = execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard"], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: GIT_MAX_BUFFER,
  });
  for (const p of lsOut.split("\0")) {
    if (p) pathSet.add(normalizeRelPath(p));
  }

  if (headOid !== "UNBORN") {
    const diffOut = execFileSync("git", ["diff", "--name-only", "-z", "HEAD"], {
      cwd: root,
      encoding: "utf8",
      maxBuffer: GIT_MAX_BUFFER,
    });
    for (const p of diffOut.split("\0")) {
      if (p) pathSet.add(normalizeRelPath(p));
    }
  }

  const sortedPaths = [...pathSet].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  const overall = createHash("sha256");
  const entries = {};

  for (const relPath of sortedPaths) {
    const absPath = join(root, relPath);
    let st = null;
    try {
      st = lstatSync(absPath);
    } catch (err) {
      if (!err || (err.code !== "ENOENT" && err.code !== "ENOTDIR")) {
        throw err;
      }
      st = null;
    }

    let summary;
    if (!st) {
      summary = "D";
    } else if (st.isSymbolicLink()) {
      try {
        const targetBuf = readlinkSync(absPath, "buffer");
        const linkHash = createHash("sha256").update(targetBuf).digest("hex");
        summary = `L:${linkHash}`;
      } catch (err) {
        if (err && err.code === "ENOENT") summary = "D";
        else throw err;
      }
    } else if (st.isFile()) {
      try {
        const execBit = (st.mode & 0o111) !== 0 ? "755" : "644";
        const fileHash = createHash("sha256").update(readFileSync(absPath)).digest("hex");
        summary = `F:${execBit}:${fileHash}`;
      } catch (err) {
        if (err && err.code === "ENOENT") summary = "D";
        else throw err;
      }
    } else {
      summary = "G";
    }

    entries[relPath] = summary;
    if (summary !== "D") overall.update(`${relPath}\0${summary}\0`);
  }

  return {
    headOid,
    fingerprint: overall.digest("hex"),
    entries,
  };
}

/** 当前 HEAD 的提交号；仓库还没有任何提交时 `rev-parse --verify HEAD` 失败，记为 "UNBORN"。 */
function readHeadOid(root) {
  try {
    return execFileSync("git", ["rev-parse", "--verify", "HEAD"], {
      cwd: root,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
      timeout: SUBPROCESS_PROBE_TIMEOUT_MS,
    }).trim() || "UNBORN";
  } catch {
    return "UNBORN";
  }
}

/**
 * 磁盘内容与回执一致时，再按整棵树检查暂存区与 HEAD 是否就是验证过的内容：
 * - HEAD 已不是回执里的 headOid（验证后提交过）：工作区必须干净，HEAD 的树才等于验证过的树；
 * - 有任何暂存内容：暂存区必须与工作区完全一致（无未暂存改动、无未跟踪文件）。
 * 不一致时返回给人看的原因，一致时返回 null。
 */
export function findUnverifiedTreeMismatch(root, receiptHeadOid) {
  const raw = (args) => execFileSync("git", args, { cwd: root, encoding: "utf8", maxBuffer: GIT_MAX_BUFFER, stdio: ["ignore", "pipe", "pipe"] });
  const list = (args) => raw(args).split("\0").filter(Boolean).map(normalizeRelPath);
  const preview = (paths) => `${paths.slice(0, 6).join("、")}${paths.length > 6 ? ` 等 ${paths.length} 个` : ""}`;

  if (readHeadOid(root) !== receiptHeadOid) {
    const dirty = raw(["status", "--porcelain", "-z", "-uall"]).split("\0").filter(Boolean);
    if (dirty.length > 0) {
      const paths = dirty.map((e) => normalizeRelPath(e.slice(3))).filter(Boolean);
      return `提交只覆盖了部分已验证改动，HEAD 树与验证内容不一致（验证后已提交，但工作区仍有未提交内容：${preview(paths)}）`;
    }
    return null;
  }

  if (list(["diff", "--cached", "--name-only", "-z"]).length === 0) return null;
  const unstaged = list(["diff", "--name-only", "-z"]);
  const untracked = list(["ls-files", "-z", "--others", "--exclude-standard"]);
  if (unstaged.length === 0 && untracked.length === 0) return null;
  return `暂存区与工作区不一致，暂存区快照未经验证（未暂存改动 ${unstaged.length} 个、未跟踪文件 ${untracked.length} 个：${preview([...unstaged, ...untracked])}）；请用 git add -A 全量暂存或撤销暂存后再校验`;
}

function isAllowedBuildDerivedMutation(relPath, normalizedChangedFiles) {
  if (relPath.startsWith("apps/desktop/src-tauri/gen/")) {
    return normalizedChangedFiles.some((f) => f.startsWith("apps/desktop/src-tauri/"));
  }
  if (relPath === "Cargo.lock" || relPath === "apps/moss-voice-local/Cargo.lock") {
    return normalizedChangedFiles.some((f) => f === "Cargo.toml" || f.endsWith("/Cargo.toml"));
  }
  return false;
}

/**
 * 对比 preSnap 与 postSnap：仅放行构建期合法派生变更，其余中途变动一律标脏（tainted）。
 */
export function diffSnapshotsForTaint(preSnap, postSnap, changedFiles = []) {
  const normalizedChanged = changedFiles.map(normalizeRelPath);
  const allPaths = new Set([
    ...Object.keys(preSnap?.entries ?? {}),
    ...Object.keys(postSnap?.entries ?? {}),
  ]);
  const sorted = [...allPaths].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  const mutatedPaths = [];
  const taintedPaths = [];
  const allowedDerivedPaths = [];

  if (preSnap.headOid !== postSnap.headOid) {
    taintedPaths.push("HEAD");
  }

  for (const p of sorted) {
    if (preSnap.entries[p] !== postSnap.entries[p]) {
      mutatedPaths.push(p);
      if (isAllowedBuildDerivedMutation(p, normalizedChanged)) {
        allowedDerivedPaths.push(p);
      } else {
        taintedPaths.push(p);
      }
    }
  }

  return {
    tainted: taintedPaths.length > 0,
    taintedPaths,
    mutatedPaths,
    allowedDerivedPaths,
  };
}

/** 同目录临时文件 + renameSync 原子写入验证回执。 */
export function writeReceiptAtomic(root, receipt) {
  const dir = join(root, "target", "verify-logs");
  mkdirSync(dir, { recursive: true });
  const finalPath = join(dir, "last-verify.json");
  const tmpPath = join(dir, `.last-verify.${process.pid}.${Date.now()}.${randomUUID().slice(0, 8)}.tmp`);
  try {
    writeFileSync(tmpPath, `${JSON.stringify(receipt, null, 2)}\n`, "utf8");
    renameSync(tmpPath, finalPath);
  } catch (err) {
    try {
      rmSync(tmpPath, { force: true });
    } catch {
      // 忽略清理失败
    }
    throw err;
  }
  return finalPath;
}

function hasPassedStep(receipt, stepId) {
  if (!Array.isArray(receipt?.steps)) return false;
  return receipt.steps.some((s) => {
    if (typeof s === "string") return s === stepId;
    return s && s.id === stepId && s.status === "passed";
  });
}

function resolveRequiredReceiptLevel(opts = {}) {
  if (opts.full) return "full";
  if (opts.finish) return "finish";
  if (opts.affected) return "affected";
  if (opts.browser || opts.e2e) return "finish";
  if (opts.quick) return "quick";
  return "finish";
}

/**
 * 校验 `target/verify-logs/last-verify.json` 验证回执：
 * - 回执缺失或 JSON 损坏 -> exitCode = 2
 * - 状态非 passed / ok !== true / tainted / 等级或必跑步骤不足 / 部分暂存（PARTIAL_STAGE）/ 指纹失配（STALE）-> exitCode = 1
 * - 全部通过 -> exitCode = 0
 * headOid 只留作审计参考：验证后本地 git commit 不改变磁盘内容，回执仍有效。
 */
export function checkVerifyReceipt(root = REPO_ROOT, opts = {}, deps = {}) {
  const {
    platform = process.platform,
    computeFingerprint = () => computeWorktreeFingerprint(root),
    getChangedFiles = () => readChangedFiles(root),
    getTreeMismatch = (receiptHeadOid) => findUnverifiedTreeMismatch(root, receiptHeadOid),
  } = deps;
  const receiptPath = join(root, RECEIPT_REL_PATH);
  if (!existsSync(receiptPath)) {
    return {
      ok: false,
      exitCode: 2,
      status: "MISSING",
      message: `验证回执不存在：${RECEIPT_REL_PATH}（请先运行 node scripts/verify.mjs --finish）`,
    };
  }

  let receipt;
  try {
    receipt = JSON.parse(readFileSync(receiptPath, "utf8"));
  } catch (err) {
    return {
      ok: false,
      exitCode: 2,
      status: "CORRUPT",
      message: `验证回执 JSON 损坏（${RECEIPT_REL_PATH}）：${err instanceof Error ? err.message : String(err)}`,
    };
  }
  if (!receipt || typeof receipt !== "object" || Array.isArray(receipt)) {
    return {
      ok: false,
      exitCode: 2,
      status: "CORRUPT",
      message: `验证回执格式非法（${RECEIPT_REL_PATH}）：顶层不是 JSON 对象`,
    };
  }

  if (!receipt.ok || receipt.tainted || receipt.status !== "passed") {
    const taintNote = Array.isArray(receipt.taintedPaths) && receipt.taintedPaths.length > 0
      ? `，taintedPaths=${receipt.taintedPaths.join("、")}`
      : "";
    return {
      ok: false,
      exitCode: 1,
      status: "FAILED_RECEIPT",
      message: `验证回执未通过（status=${receipt.status ?? "unknown"}, ok=${Boolean(receipt.ok)}, tainted=${Boolean(receipt.tainted)}${taintNote}）`,
    };
  }

  if (
    receipt.schemaVersion !== 1 ||
    typeof receipt.fingerprint !== "string" ||
    !receipt.fingerprint ||
    typeof receipt.headOid !== "string" ||
    !receipt.headOid ||
    !Array.isArray(receipt.steps)
  ) {
    return {
      ok: false,
      exitCode: 2,
      status: "CORRUPT",
      message: `验证回执缺少必要字段或 schemaVersion 不匹配（schemaVersion=${receipt.schemaVersion}）`,
    };
  }

  if (typeof receipt.worktreePath === "string" && receipt.worktreePath.length > 0) {
    const expectedRoot = normalizeFsPath(tryRealpath(root, platform), platform);
    const actualRoot = normalizeFsPath(tryRealpath(receipt.worktreePath, platform), platform);
    if (expectedRoot !== actualRoot) {
      return {
        ok: false,
        exitCode: 1,
        status: "WRONG_WORKTREE",
        message: "验证回执所属工作树路径与当前工作树不一致，拒绝跨目录复用回执",
      };
    }
  }

  const requiredLevel = resolveRequiredReceiptLevel(opts);
  const actualRank = LEVEL_RANK[receipt.level] ?? 0;
  const requiredRank = LEVEL_RANK[requiredLevel];

  if (requiredLevel === "full" && receipt.level !== "full") {
    return {
      ok: false,
      exitCode: 1,
      status: "INSUFFICIENT_LEVEL",
      message: `验证回执等级不足：要求 full，当前回执为 ${receipt.level ?? "unknown"}`,
    };
  }
  if (actualRank < requiredRank) {
    return {
      ok: false,
      exitCode: 1,
      status: "INSUFFICIENT_LEVEL",
      message: `验证回执等级不足：要求至少 ${requiredLevel}，当前回执为 ${receipt.level ?? "unknown"}`,
    };
  }

  if (requiredRank >= LEVEL_RANK.finish) {
    if (receipt.forceUsed) {
      return {
        ok: false,
        exitCode: 1,
        status: "POLICY_REJECTED",
        message: `验证回执无效：${requiredLevel} 级门禁拒绝使用 --force 的回执`,
      };
    }
    if (receipt.e2eApiOnly) {
      return {
        ok: false,
        exitCode: 1,
        status: "POLICY_REJECTED",
        message: `验证回执无效：${requiredLevel} 级门禁拒绝 MOSS_E2E_API_ONLY=1 的缩水回执`,
      };
    }
  }

  if (opts.browser && !hasPassedStep(receipt, "frontend-browser")) {
    return {
      ok: false,
      exitCode: 1,
      status: "MISSING_STEP",
      message: "验证回执缺少已通过的前端浏览器交互测试（frontend-browser）",
    };
  }
  if (opts.e2e && !hasPassedStep(receipt, "e2e")) {
    return {
      ok: false,
      exitCode: 1,
      status: "MISSING_STEP",
      message: "验证回执缺少已通过的回环 E2E 测试（e2e）",
    };
  }

  const gitChanged = getChangedFiles();
  if (requiredLevel === "finish") {
    const finishNeed = planFinish(gitChanged);
    if (finishNeed.browser && !hasPassedStep(receipt, "frontend-browser")) {
      return {
        ok: false,
        exitCode: 1,
        status: "MISSING_STEP",
        message: "当前改动命中浏览器测试触发路径，但回执未包含已通过的 frontend-browser 步骤",
      };
    }
    if (finishNeed.e2e && !hasPassedStep(receipt, "e2e")) {
      return {
        ok: false,
        exitCode: 1,
        status: "MISSING_STEP",
        message: "当前改动命中 E2E 触发路径，但回执未包含已通过的 e2e 步骤",
      };
    }
    const quickUpdateDone = hasPassedStep(receipt, "quick-update") || receipt.quickUpdateMode === "unsupported-platform";
    if (finishNeed.quickUpdate && !opts.noUpdate && !quickUpdateDone) {
      return {
        ok: false,
        exitCode: 1,
        status: "MISSING_QUICK_UPDATE",
        message: `当前改动涉及桌面运行时代码，但回执没有已通过的 quick-update 步骤（quickUpdateMode=${receipt.quickUpdateMode ?? "unknown"}）；请运行 --finish，如需跳过快更校验请显式传 --check-receipt --no-update`,
      };
    }
  }

  const currentSnap = computeFingerprint();
  if (currentSnap.fingerprint !== receipt.fingerprint) {
    const reasons = [
      `工作区指纹变化（回执 ${receipt.fingerprint.slice(0, 12)}… != 当前 ${currentSnap.fingerprint.slice(0, 12)}…）`,
    ];
    if (gitChanged.length > 0) {
      const preview = gitChanged.slice(0, 6).join("、");
      reasons.push(`当前改动文件 ${gitChanged.length} 个：${preview}${gitChanged.length > 6 ? " 等" : ""}`);
    }
    return {
      ok: false,
      exitCode: 1,
      status: "STALE",
      message: `STALE：验证回执已过期，验证完成后工作区又发生了改动——${reasons.join("；")}`,
    };
  }

  // 磁盘与回执一致后再查整棵树：部分暂存或只提交了一部分时，要提交或已提交的树是未经验证的组合
  const treeMismatch = getTreeMismatch(receipt.headOid);
  if (treeMismatch) {
    return {
      ok: false,
      exitCode: 1,
      status: "PARTIAL_STAGE",
      message: `PARTIAL_STAGE：${treeMismatch}`,
    };
  }

  const passedSteps = receipt.steps.filter((s) => (typeof s === "string" ? true : s?.status === "passed")).length;
  return {
    ok: true,
    exitCode: 0,
    status: "PASS",
    message: `PASS：验证回执有效（level=${receipt.level}, head=${receipt.headOid.slice(0, 8)}, fingerprint=${receipt.fingerprint.slice(0, 12)}…, quickUpdate=${receipt.quickUpdateMode ?? "unknown"}, 通过步骤=${passedSteps}）`,
  };
}

function installHooks(root) {
  const hooksDir = join(root, ".githooks");
  if (!existsSync(hooksDir)) {
    throw new Error("缺少 .githooks 目录");
  }
  if (process.platform !== "win32") {
    for (const name of readdirSync(hooksDir)) {
      chmodSync(join(hooksDir, name), 0o755);
    }
  }
  execFileSync("git", ["config", "core.hooksPath", ".githooks"], { cwd: root, stdio: "inherit" });
  console.log("已启用仓库 Git 钩子（core.hooksPath = .githooks）");
}

async function main() {
  let opts;
  try {
    opts = parseArgs(process.argv.slice(2));
  } catch (err) {
    console.error(err.message);
    process.exitCode = 2;
    return;
  }

  if (opts.help) {
    console.log(
      "用法：node scripts/verify.mjs [--quick|--affected|--finish [--update|--no-update]|--full|--browser|--e2e|--fmt-write|--check-receipt|--install-hooks|--dry-run|--force|--serial]",
    );
    return;
  }
  if (opts.installHooks) {
    installHooks(REPO_ROOT);
    return;
  }
  if (opts.checkReceipt) {
    const res = checkVerifyReceipt(REPO_ROOT, opts);
    if (res.ok) {
      console.log(`✓ ${res.message}`);
    } else {
      console.error(`✗ ${res.message}`);
    }
    process.exitCode = res.exitCode;
    return;
  }

  const worktreeInfo = detectWorktreeInfo(REPO_ROOT);
  const { files: gitChanged, source: changedSource } = readChangedFilesInfo(REPO_ROOT);
  const changedFiles = opts.full ? [] : gitChanged;
  const crates = opts.affected && !opts.full ? loadWorkspaceCrates(REPO_ROOT) : [];
  let planOpts = { ...opts, crates, nextest: hasNextest() };
  let finish = null;
  if (opts.finish) {
    finish = planFinish(gitChanged);
    planOpts = {
      ...planOpts,
      affected: false,
      quick: false,
      fmtWrite: true,
      browser: opts.browser || finish.browser,
      e2e: opts.e2e || finish.e2e,
    };
  }
  const steps = dedupeFmtSteps(planVerification(changedFiles, planOpts).map((s) => resolveStep(s, REPO_ROOT)).filter(Boolean));
  const quickPlan = resolveQuickUpdatePlan(finish, opts, worktreeInfo, process.platform, planOpts.e2e);
  if (quickPlan.step) {
    steps.push(quickPlan.step);
  } else if (quickPlan.mode === "unsupported-platform") {
    console.log("当前平台没有快更脚本，跳过快更");
  }

  if (opts.dryRun) {
    console.log(`改动文件数：${changedFiles.length}`);
    if (finish) {
      const quickDesc = quickPlan.mode === "install"
        ? "是（install）"
        : quickPlan.mode === "build-only"
          ? "仅构建（build-only，linked worktree 保护）"
          : quickPlan.mode === "skipped"
            ? "跳过（skipped）"
            : quickPlan.mode === "unsupported-platform"
              ? "不支持（unsupported-platform）"
              : "否（not-needed）";
      console.log(`收尾级自动追加：浏览器测试=${planOpts.browser ? "是" : "否"}，E2E=${planOpts.e2e ? "是" : "否"}，快更=${quickDesc}`);
    }
    for (const step of steps) {
      console.log(`- {${step.stage ?? "pre"}} [${step.cwd}] ${step.cmd} ${step.args.join(" ")}  # ${step.label}`);
    }
    printPlatformHints(gitChanged);
    return;
  }

  const needsLock = steps.some((s) => s.locksBuild);
  let lockGuard = { release: () => {} };
  if (needsLock) {
    const acquired = acquireVerifyLock(REPO_ROOT);
    if (!acquired.ok) {
      const holderDesc = acquired.holder
        ? `PID ${acquired.holder.pid}（启动于 ${acquired.holder.startedAt ?? "未知时间"}）`
        : LOCK_REL_PATH;
      console.error(`检测到当前工作树已有正在运行的验证锁（${holderDesc}），请等待结束后重试。`);
      process.exitCode = 1;
      return;
    }
    lockGuard = acquired;
  }

  const onSigint = () => {
    lockGuard.release();
    process.exit(130);
  };
  const onSigterm = () => {
    lockGuard.release();
    process.exit(143);
  };
  process.on("SIGINT", onSigint);
  process.on("SIGTERM", onSigterm);

  try {
    if (needsLock && !opts.force) {
      const active = filterProcessesForWorktree(readActiveProcesses(), { repoRoot: REPO_ROOT });
      if (active.length > 0) {
        console.error("检测到当前工作树有并发构建或测试进程正在运行，请等待结束后重试（或传 --force 跳过）：");
        for (const proc of active) {
          console.error(`  PID ${proc.pid}: ${proc.cmdline}`);
        }
        process.exitCode = 1;
        return;
      }
    }

    const runId = `${Date.now()}-${process.pid}-${randomUUID().slice(0, 8)}`;
    const startedAt = new Date().toISOString();
    const level = resolveVerifyLevel(opts);
    const worktreePath = tryRealpath(REPO_ROOT);
    const e2eApiOnly = process.env.MOSS_E2E_API_ONLY === "1";
    const browserIncluded = steps.some((s) => s.id === "frontend-browser");
    const e2eIncluded = steps.some((s) => s.id === "e2e");

    const initialHeadOid = readHeadOid(REPO_ROOT);

    const baseReceipt = {
      schemaVersion: 1,
      runId,
      status: "running",
      ok: false,
      tainted: false,
      taintedPaths: [],
      level,
      headOid: initialHeadOid,
      worktreePath,
      isWorktree: worktreeInfo.isWorktree,
      quickUpdateMode: quickPlan.mode,
      noUpdate: Boolean(opts.noUpdate),
      forceUsed: Boolean(opts.force),
      e2eApiOnly,
      browserIncluded,
      e2eIncluded,
      changedSource,
      changedFiles: gitChanged,
      fingerprint: null,
      steps: steps.map((s) => ({ id: s.id, label: s.label, stage: s.stage ?? "pre", status: "pending", durationMs: null })),
      startedAt,
      finishedAt: null,
    };
    writeReceiptAtomic(REPO_ROOT, baseReceipt);

    const runResult = await runPlan(steps, {
      serial: opts.serial,
      capturePreSnap: () => computeWorktreeFingerprint(REPO_ROOT),
    });
    const postSnap = computeWorktreeFingerprint(REPO_ROOT);
    const taint = runResult.preSnap
      ? diffSnapshotsForTaint(runResult.preSnap, postSnap, gitChanged)
      : { tainted: false, taintedPaths: [] };

    let finalStatus = "passed";
    let finalOk = true;
    if (taint.tainted) {
      finalStatus = "tainted";
      finalOk = false;
      console.error(`\n✗ 验证期间检测到工作区发生非预期文件改动（tainted）：${taint.taintedPaths.join("、")}`);
    } else if (!runResult.ok) {
      finalStatus = "failed";
      finalOk = false;
    }

    writeReceiptAtomic(REPO_ROOT, {
      ...baseReceipt,
      status: finalStatus,
      ok: finalOk,
      tainted: taint.tainted,
      taintedPaths: taint.taintedPaths,
      headOid: postSnap.headOid,
      fingerprint: postSnap.fingerprint,
      steps: runResult.stepRecords,
      finishedAt: new Date().toISOString(),
    });

    printPlatformHints(gitChanged);
    if (!finalOk) process.exitCode = 1;
  } finally {
    process.off("SIGINT", onSigint);
    process.off("SIGTERM", onSigterm);
    lockGuard.release();
  }
}

/** 是否想用 nextest：默认要，`MOSS_VERIFY_NEXTEST=0` 显式退回 cargo test。 */
export function wantsNextest(env = process.env) {
  return env.MOSS_VERIFY_NEXTEST !== "0";
}

function hasNextest() {
  if (!wantsNextest()) return false;
  try {
    return spawnSync("cargo", ["nextest", "--version"], { stdio: "ignore", timeout: SUBPROCESS_PROBE_TIMEOUT_MS }).status === 0;
  } catch {
    return false;
  }
}

function fmtSec(ms) {
  return `${(ms / 1000).toFixed(1)}s`;
}

/** 运行单步；logPath 为空时直接继承终端输出，否则写入日志文件。 */
function runStep(step, logPath) {
  return new Promise((resolveStepPromise) => {
    const spec = buildSpawnSpec(step.cmd, step.args);
    const started = Date.now();
    const out = logPath ? createWriteStream(logPath) : null;
    let child;
    try {
      child = spawn(spec.cmd, spec.args, {
        cwd: join(REPO_ROOT, step.cwd),
        env: { ...process.env, ...(step.env ?? {}) },
        stdio: out ? ["ignore", "pipe", "pipe"] : "inherit",
      });
    } catch (err) {
      resolveStepPromise({ ok: false, ms: 0, reason: err.message });
      return;
    }
    if (out) {
      child.stdout.pipe(out, { end: false });
      child.stderr.pipe(out, { end: false });
    }
    let settled = false;
    const finish = (result) => {
      if (settled) return;
      settled = true;
      const done = () => resolveStepPromise({ ...result, ms: Date.now() - started });
      if (out) out.end(done);
      else done();
    };
    child.on("error", (err) => finish({ ok: false, reason: `执行失败（${step.cmd}）：${err.message}` }));
    child.on("close", (code, signal) => finish({ ok: code === 0, reason: code === 0 ? null : `exit=${code ?? signal}` }));
  });
}

function tailFile(path, lines = 150) {
  try {
    const all = readFileSync(path, "utf8").split(/\r?\n/);
    return all.slice(-lines).join("\n");
  } catch {
    return "";
  }
}

/** 按阶段执行：并行组里每条线串行跑、输出写日志；一条线失败不打断另一条，但不再进入后续阶段。 */
async function runPlan(steps, { serial = false, capturePreSnap = null } = {}) {
  const passed = [];
  const timings = [];
  const recordById = new Map(
    steps.map((s) => [s.id, { id: s.id, label: s.label, stage: s.stage ?? "pre", status: "skipped", durationMs: null }]),
  );
  const startedAll = Date.now();
  const logDir = join(REPO_ROOT, "target", "verify-logs");
  const groups = groupStages(steps, { serial });
  const hasPreStage = steps.some((s) => (s.stage ?? "pre") === "pre");
  let preSnap = !hasPreStage && capturePreSnap ? capturePreSnap() : null;

  for (let groupIdx = 0; groupIdx < groups.length; groupIdx += 1) {
    const group = groups[groupIdx];
    const isPreGroup = group.every((lane) => lane.every((s) => (s.stage ?? "pre") === "pre"));
    const captured = group.length > 1;
    if (captured) {
      mkdirSync(logDir, { recursive: true });
      const names = group.map((lane) => lane.map((s) => s.label).join(" → "));
      console.log(`\n==> 并行执行 ${group.length} 条线（输出写入 ${join("target", "verify-logs")}/）：\n  - ${names.join("\n  - ")}`);
    }
    const laneResults = await Promise.all(group.map(async (lane) => {
      for (const step of lane) {
        const logPath = captured ? join(logDir, `${step.id}.log`) : null;
        if (!captured) console.log(`\n==> ${step.label}`);
        const res = await runStep(step, logPath);
        timings.push(`${step.label} ${fmtSec(res.ms)}`);
        recordById.set(step.id, {
          id: step.id,
          label: step.label,
          stage: step.stage ?? "pre",
          status: res.ok ? "passed" : "failed",
          durationMs: res.ms,
        });
        if (!res.ok) {
          if (captured) {
            console.error(`\n✗ ${step.label}（${fmtSec(res.ms)}，${res.reason}），日志 ${logPath} 末尾：\n${tailFile(logPath)}`);
          }
          console.error(`\n✗ 失败：${step.label}${passed.length ? `（此前已通过：${passed.join("、")}）` : ""}`);
          return false;
        }
        if (captured) console.log(`  ✓ ${step.label}（${fmtSec(res.ms)}）`);
        passed.push(step.label);
      }
      return true;
    }));
    if (laneResults.some((ok) => !ok)) {
      console.error(`\n各步耗时：${timings.join("、")}`);
      return { ok: false, preSnap, stepRecords: steps.map((s) => recordById.get(s.id)) };
    }
    if (isPreGroup && !preSnap && capturePreSnap) {
      preSnap = capturePreSnap();
    }
  }
  console.log(`\n各步耗时：${timings.join("、")}；总计 ${fmtSec(Date.now() - startedAll)}`);
  // 摘要可直接用于 CHANGELOG “验证”一项
  console.log(`\n验证全部通过：${passed.join("、")}`);
  return { ok: true, preSnap, stepRecords: steps.map((s) => recordById.get(s.id)) };
}

if (
  process.argv[1] &&
  existsSync(process.argv[1]) &&
  realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))
) {
  main().catch((err) => {
    console.error(err instanceof Error ? err.message : String(err));
    if (!process.exitCode) process.exitCode = 1;
  });
}
