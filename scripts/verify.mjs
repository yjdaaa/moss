#!/usr/bin/env node
// 本地统一验证入口：自动检测改动范围与并发构建进程，按受影响工作区执行检查、格式化与测试。
// 用法：
//   node scripts/verify.mjs              # 按当前改动范围执行对应检查与测试
//   node scripts/verify.mjs --quick      # 只跑静态门禁、格式检查与 clippy / eslint
//   node scripts/verify.mjs --affected   # 迭代级：Rust 只对改动所在 crate 跑 clippy / test，前端跳过生产构建
//   node scripts/verify.mjs --finish     # 收尾级：默认检查 + 按改动路径自动追加浏览器测试 / E2E，通过后快更桌面程序
//   node scripts/verify.mjs --full       # 全量检查根工作区、moss-voice-local 与前端
//   node scripts/verify.mjs --browser    # 追加全部前端 Playwright 浏览器交互测试
//   node scripts/verify.mjs --e2e        # 追加前端 build、浏览器交互测试、release moss-host 与 E2E 测试
//   node scripts/verify.mjs --fmt-write  # 只对改动过的 .rs 执行 rustfmt，不碰其他文件
//   node scripts/verify.mjs --install-hooks  # 启用仓库 .githooks（core.hooksPath）
//   node scripts/verify.mjs --dry-run    # 只打印执行计划
//   node scripts/verify.mjs --force      # 忽略并发构建进程检查
//   node scripts/verify.mjs --serial     # 不并行 Rust / 前端两条线（排查并发问题时用）
// 执行顺序：pre（静态门禁、rustfmt，串行快速失败）→ Rust 线 ∥ 前端线（并行，输出写 target/verify-logs/）
//          → post（前端生产构建、release moss-host、E2E、快更，串行）。前端生产构建放在 post：
//          laser-api 编译期内嵌 frontend/dist，与 cargo 并行重写 dist 会产生竞争。
// 装有 cargo-nextest 时 Rust 测试默认改用 nextest（跨测试二进制并行，与浏览器测试同时跑时全量约 63 s，cargo test 约 130 s）；
// 设 MOSS_VERIFY_NEXTEST=0 或没装 nextest 时退回 cargo test。2026-12-11 修好满载下的 4 处测试时序问题后改为默认。
// 工作区目前没有可运行的 doctest，nextest 不跑 doctest 由 CI 的 cargo test --workspace 兜底。
// 结尾另打印跨平台提示：改动里本机不编译的平台分支、只改了一边的 .sh / .ps1、没跟着更新的 Tauri 平台 schema。
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { chmodSync, createWriteStream, existsSync, mkdirSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const HELPER_DIR = "apps/moss-voice-local";
const HELPER_TRIGGER_PREFIXES = ["apps/moss-voice-local/", "crates/moss-voice-local-proto/"];
const ROOT_RUST_PREFIXES = ["crates/", "apps/desktop/", "apps/moss-host/"];
const ROOT_RUST_FILES = new Set(["Cargo.toml", "Cargo.lock", "clippy.toml"]);

function normalizeRelPath(p) {
  return p.replace(/\\/g, "/");
}

function isRootRustPath(p) {
  return ROOT_RUST_FILES.has(p) || ROOT_RUST_PREFIXES.some((prefix) => p.startsWith(prefix));
}

function isHelperPath(p) {
  return HELPER_TRIGGER_PREFIXES.some((prefix) => p.startsWith(prefix));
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
const BROWSER_TRIGGER_RE = /^(frontend\/src\/|frontend\/index\.html$|frontend\/tests\/[^/]+\.browser\.mjs$|scripts\/test-frontend-browser\.mjs$)/;
// 发送链路、设备层、HTTP 宿主与前端调后端 / 急停 / 发送相关模块（对应 safety.md §2 高风险类别）
const E2E_TRIGGER_RE = /^(crates\/laser-[^/]+\/src\/|apps\/moss-host\/src\/|frontend\/src\/api\/|frontend\/tests\/e2e\/|scripts\/test_e2e\.mjs$|frontend\/src\/[^/]*(estop|deviceConnection|drawConnection|engraveRoute|repeatSend|approval|jobProgress|registration|safeAction)[^/]*$)/i;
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
  const { e2e = false } = options;
  if (platform === "darwin") {
    const args = ["scripts/quick-update-desktop.sh"];
    if (finish.withVoiceHelper) args.push("--with-voice-helper");
    if (finish.withHost) {
      args.push("--with-host");
      if (e2e) args.push("--skip-host-build");
    }
    return { id: "quick-update", label: "快更本机正式版桌面程序", cmd: "bash", args, cwd: ".", locksBuild: true, stage: "post" };
  }
  if (platform === "win32") {
    const args = ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "scripts/quick-update-desktop.ps1"];
    if (finish.withVoiceHelper) args.push("-WithVoiceHelper");
    if (finish.withHost) {
      args.push("-WithHost");
      if (e2e) args.push("-SkipHostBuild");
    }
    return { id: "quick-update", label: "快更本机正式版桌面程序", cmd: "powershell.exe", args, cwd: ".", locksBuild: true, stage: "post" };
  }
  return null;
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
  for (const p of files.filter(isRootRustPath)) {
    const hit = crates.find((c) => p.startsWith(`${c.dir}/`));
    if (!hit) return null;
    names.add(hit.name);
  }
  return [...names].sort();
}

/** 解析命令行参数。 */
export function parseArgs(argv) {
  const known = new Set(["--quick", "--affected", "--finish", "--no-update", "--full", "--browser", "--e2e", "--fmt-write", "--install-hooks", "--dry-run", "--force", "--serial", "--help", "-h"]);
  for (const arg of argv) {
    if (!known.has(arg)) {
      throw new Error(`未知参数: ${arg}`);
    }
  }
  return {
    quick: argv.includes("--quick"),
    affected: argv.includes("--affected"),
    finish: argv.includes("--finish"),
    noUpdate: argv.includes("--no-update"),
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
}

/** 按改动路径列表与运行选项生成验证步骤计划（纯函数）。 */
export function planVerification(changedFiles, options = {}) {
  const {
    quick = false,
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
  const files = [...new Set(changedFiles.map(normalizeRelPath).filter(Boolean))];
  const steps = [
    { id: "check-crate-layers", label: "crate 分层与清单检查", cmd: process.execPath, args: ["scripts/check-crate-layers.mjs"], cwd: ".", locksBuild: false, stage: "pre" },
    { id: "check-protocol-catalog", label: "AI 协议目录与受控域名检查", cmd: process.execPath, args: ["scripts/check-protocol-catalog.mjs"], cwd: ".", locksBuild: false, stage: "pre" },
    { id: "check-repo-hygiene", label: "仓库静态规范检查", cmd: process.execPath, args: ["scripts/check-repo-hygiene.mjs"], cwd: ".", locksBuild: false, stage: "pre" },
    { id: "scripts-tests", label: "脚本单测", cmd: process.execPath, args: ["--test", "scripts/tests/crate-layers.test.mjs", "scripts/tests/repo-hygiene.test.mjs", "scripts/tests/speaker-calibration.test.mjs", "scripts/tests/verify.test.mjs"], cwd: ".", locksBuild: false, stage: "pre" },
  ];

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
    if (!quick && touchRootRust) {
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
    if (!quick) {
      steps.push({ id: "helper-test", label: "moss-voice-local 测试", cmd: "cargo", args: ["test"], cwd: HELPER_DIR, locksBuild: true, stage: "rust" });
    }
  }

  const npmCmd = process.platform === "win32" ? "npm.cmd" : "npm";
  if (touchFrontend || fallbackQuickRoot) {
    steps.push({ id: "frontend-lint", label: "前端 ESLint 检查", cmd: npmCmd, args: ["--prefix", "frontend", "run", "lint"], cwd: ".", locksBuild: false, stage: "frontend" });
    if (!quick && touchFrontend) {
      steps.push({ id: "frontend-test", label: "前端单元测试", cmd: npmCmd, args: ["--prefix", "frontend", "test"], cwd: ".", locksBuild: false, stage: "frontend" });
      if (!affected || full) {
        steps.push({ id: "frontend-build", label: "前端生产构建", cmd: npmCmd, args: ["--prefix", "frontend", "run", "build"], cwd: ".", locksBuild: true, stage: "post" });
      }
    }
  }

  if (browser || e2e) {
    steps.push({ id: "frontend-browser", label: "前端 Playwright 浏览器交互测试", cmd: process.execPath, args: ["scripts/test-frontend-browser.mjs"], cwd: ".", locksBuild: true, stage: "frontend" });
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

function readChangedFiles(root) {
  const statusOut = execFileSync("git", ["status", "--porcelain", "-z", "-uall"], { cwd: root, encoding: "utf8" });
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
    return [...new Set(dirty)];
  }
  try {
    const diffOut = execFileSync("git", ["diff", "--name-only", "-z", "HEAD~1", "HEAD"], { cwd: root, encoding: "utf8" });
    return diffOut.split("\0").filter(Boolean);
  } catch {
    return [];
  }
}

function readActiveProcesses() {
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
        { encoding: "utf8", windowsHide: true },
      )
      : execFileSync("ps", ["-axo", "pid=,command="], { encoding: "utf8" });
    return detectActiveBuildProcesses(psOut, process.pid);
  } catch {
    return [];
  }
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

function main() {
  let opts;
  try {
    opts = parseArgs(process.argv.slice(2));
  } catch (err) {
    console.error(err.message);
    process.exitCode = 2;
    return;
  }

  if (opts.help) {
    console.log("用法：node scripts/verify.mjs [--quick|--affected|--finish [--no-update]|--full|--browser|--e2e|--fmt-write|--install-hooks|--dry-run|--force|--serial]");
    return;
  }
  if (opts.installHooks) {
    installHooks(REPO_ROOT);
    return;
  }

  const gitChanged = readChangedFiles(REPO_ROOT);
  const changedFiles = opts.full ? [] : gitChanged;
  const crates = opts.affected && !opts.full ? loadWorkspaceCrates(REPO_ROOT) : [];
  let planOpts = { ...opts, crates, nextest: hasNextest() };
  let finish = null;
  if (opts.finish) {
    finish = planFinish(gitChanged);
    planOpts = { ...planOpts, affected: false, quick: false, fmtWrite: true, browser: opts.browser || finish.browser, e2e: opts.e2e || finish.e2e };
  }
  const steps = dedupeFmtSteps(planVerification(changedFiles, planOpts).map((s) => resolveStep(s, REPO_ROOT)).filter(Boolean));
  if (finish && !opts.noUpdate) {
    const update = quickUpdateStep(finish, process.platform, { e2e: planOpts.e2e });
    if (update) steps.push(update);
    else if (finish.quickUpdate) console.log("当前平台没有快更脚本，跳过快更");
  }

  if (opts.dryRun) {
    console.log(`改动文件数：${changedFiles.length}`);
    if (finish) {
      console.log(`收尾级自动追加：浏览器测试=${planOpts.browser ? "是" : "否"}，E2E=${planOpts.e2e ? "是" : "否"}，快更=${finish.quickUpdate && !opts.noUpdate ? "是" : "否"}`);
    }
    for (const step of steps) {
      console.log(`- {${step.stage ?? "pre"}} [${step.cwd}] ${step.cmd} ${step.args.join(" ")}  # ${step.label}`);
    }
    printPlatformHints(gitChanged);
    return;
  }

  const needsLock = steps.some((s) => s.locksBuild);
  if (needsLock && !opts.force) {
    const active = readActiveProcesses();
    if (active.length > 0) {
      console.error("检测到并发构建或测试进程正在运行，请等待结束后重试（或传 --force 跳过）：");
      for (const proc of active) {
        console.error(`  PID ${proc.pid}: ${proc.cmdline}`);
      }
      process.exitCode = 1;
      return;
    }
  }

  runPlan(steps, { serial: opts.serial }).then((ok) => {
    printPlatformHints(gitChanged);
    if (!ok) process.exitCode = 1;
  });
}

/** 是否想用 nextest：默认要，`MOSS_VERIFY_NEXTEST=0` 显式退回 cargo test。 */
export function wantsNextest(env = process.env) {
  return env.MOSS_VERIFY_NEXTEST !== "0";
}

function hasNextest() {
  if (!wantsNextest()) return false;
  try {
    return spawnSync("cargo", ["nextest", "--version"], { stdio: "ignore" }).status === 0;
  } catch {
    return false;
  }
}

function fmtSec(ms) {
  return `${(ms / 1000).toFixed(1)}s`;
}

/** 运行单步；logPath 为空时直接继承终端输出，否则写入日志文件。 */
function runStep(step, logPath) {
  return new Promise((resolveStep) => {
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
      resolveStep({ ok: false, ms: 0, reason: err.message });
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
      const done = () => resolveStep({ ...result, ms: Date.now() - started });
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
async function runPlan(steps, { serial = false } = {}) {
  const passed = [];
  const timings = [];
  const startedAll = Date.now();
  const logDir = join(REPO_ROOT, "target", "verify-logs");
  for (const group of groupStages(steps, { serial })) {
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
      return false;
    }
  }
  console.log(`\n各步耗时：${timings.join("、")}；总计 ${fmtSec(Date.now() - startedAll)}`);
  // 摘要可直接用于 CHANGELOG “验证”一项
  console.log(`\n验证全部通过：${passed.join("、")}`);
  return true;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
