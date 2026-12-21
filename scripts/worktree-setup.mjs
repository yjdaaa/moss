#!/usr/bin/env node
// 跨平台 Git linked worktree 缓存预热脚本（供 Kettu 工作树设置 `node scripts/worktree-setup.mjs` 调用）：
// 1. 识别 linked worktree 与主仓路径（主工作区直接 exit 0）；
// 2. 单文件实测同卷 CoW（macOS APFS `/bin/cp -c`、Linux `cp --reflink=always`，不支持 CoW 绝不深拷 target/debug）；
// 3. 主仓无活跃构建进程时 CoW 克隆 target/debug，并清理 .cargo-lock / incremental / CMakeCache.txt；
// 4. 按 frontend/package-lock.json SHA-256 CoW 克隆 frontend/node_modules（删 .vite）或回退 npm ci；
// 5. 准备 frontend/dist（优先从主仓克隆/复制，缺失时执行 npm --prefix frontend run build），确保 laser-api RustEmbed 开箱可测；
// 6. 除显式非法参数返回 2 外，所有预热异常均清理残余半成品、打印 `[worktree-setup] WARN:` 并 exit 0。
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
} from "node:fs";
import { dirname, join, posix as posixPath, resolve, win32 as win32Path } from "node:path";
import { fileURLToPath } from "node:url";
import { buildSpawnSpec, detectWorktreeActiveBuilds } from "./verify.mjs";

const GIT_TIMEOUT_MS = 15_000;
const COW_PROBE_TIMEOUT_MS = 15_000;
const COW_CLONE_TIMEOUT_MS = 5 * 60_000;
const NPM_CI_TIMEOUT_MS = 10 * 60_000;
const NPM_BUILD_TIMEOUT_MS = 5 * 60_000;
const CMAKE_SCAN_MAX_DEPTH = 16;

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

function normalizeFsPath(p, platform = process.platform) {
  let s = String(p ?? "").replace(/\\/g, "/");
  if (s.length > 1) s = s.replace(/\/+$/, "");
  return platform === "win32" ? s.toLowerCase() : s;
}

function logInfo(msg, logger = console) {
  logger.log(`[worktree-setup] ${msg}`);
}

function logWarn(msg, logger = console) {
  logger.warn(`[worktree-setup] WARN: ${msg}`);
}

/** 解析命令行参数；未知参数抛出异常（由 CLI 入口捕获并返回退出码 2）。 */
export function parseWorktreeSetupArgs(argv) {
  const known = new Set(["--dry-run", "--help", "-h"]);
  for (const arg of argv) {
    if (!known.has(arg)) {
      throw new Error(`未知参数: ${arg}`);
    }
  }
  return {
    dryRun: argv.includes("--dry-run"),
    help: argv.includes("--help") || argv.includes("-h"),
  };
}

/** 计算文件内容的 SHA-256 十六进制摘要。 */
export function sha256File(filePath) {
  return createHash("sha256").update(readFileSync(filePath)).digest("hex");
}

/**
 * 定位当前工作树根与主仓根：
 * - 若当前即主工作区（realGitDir === realCommonDir），返回 `{ isWorktree: false, wtRoot, mainRoot: wtRoot }`；
 * - 主仓根优先取 `env.KETTU_PROJECT_PATH`（存在且其 `.git` 解析后等于 `realCommonDir` 且含 `Cargo.toml`），
 *   否则取 `dirname(realCommonDir)`（需存在 `Cargo.toml`）。
 */
export function resolveWorktreeRoots(cwd = process.cwd(), options = {}) {
  const {
    platform = process.platform,
    env = process.env,
    execGit = (args) =>
      execFileSync("git", args, {
        cwd,
        encoding: "utf8",
        stdio: ["ignore", "pipe", "pipe"],
        timeout: GIT_TIMEOUT_MS,
      }),
    realpath = (p) => realpathSync.native(p),
    fileExists = existsSync,
  } = options;

  const pathApi = pathApiFor(cwd, platform);
  const resolvePath = (base, rel) => pathApi.resolve(base, rel);
  const joinPath = (...parts) => pathApi.join(...parts);
  const dirnamePath = (p) => pathApi.dirname(p);

  const rawTopLevel = execGit(["rev-parse", "--show-toplevel"]).trim();
  const rawGitDir = execGit(["rev-parse", "--git-dir"]).trim();
  const rawCommonDir = execGit(["rev-parse", "--git-common-dir"]).trim();
  if (!rawTopLevel || !rawGitDir || !rawCommonDir) {
    throw new Error("git rev-parse 返回空路径");
  }

  const wtRoot = realpath(resolvePath(cwd, rawTopLevel));
  const realGitDir = realpath(resolvePath(cwd, rawGitDir));
  const realCommonDir = realpath(resolvePath(cwd, rawCommonDir));
  const isWorktree = normalizeFsPath(realGitDir, platform) !== normalizeFsPath(realCommonDir, platform);

  if (!isWorktree) {
    return {
      isWorktree: false,
      wtRoot,
      mainRoot: wtRoot,
      gitDir: realGitDir,
      commonDir: realCommonDir,
      mainRootSource: "self",
    };
  }

  const kettuPath = typeof env.KETTU_PROJECT_PATH === "string" ? env.KETTU_PROJECT_PATH.trim() : "";
  if (kettuPath && fileExists(kettuPath)) {
    const kettuDotGit = joinPath(kettuPath, ".git");
    if (fileExists(kettuDotGit)) {
      try {
        const realKettuGit = realpath(kettuDotGit);
        if (
          normalizeFsPath(realKettuGit, platform) === normalizeFsPath(realCommonDir, platform) &&
          fileExists(joinPath(kettuPath, "Cargo.toml"))
        ) {
          return {
            isWorktree: true,
            wtRoot,
            mainRoot: realpath(kettuPath),
            gitDir: realGitDir,
            commonDir: realCommonDir,
            mainRootSource: "KETTU_PROJECT_PATH",
          };
        }
      } catch {
        // 回退至 dirname(realCommonDir)
      }
    }
  }

  const fallbackMain = dirnamePath(realCommonDir);
  if (fileExists(joinPath(fallbackMain, "Cargo.toml"))) {
    return {
      isWorktree: true,
      wtRoot,
      mainRoot: realpath(fallbackMain),
      gitDir: realGitDir,
      commonDir: realCommonDir,
      mainRootSource: "git-common-dir",
    };
  }

  return {
    isWorktree: true,
    wtRoot,
    mainRoot: null,
    gitDir: realGitDir,
    commonDir: realCommonDir,
    mainRootSource: null,
  };
}

/**
 * 单文件实测同卷 CoW 能力：
 * - macOS: `/bin/cp -c <mainRoot>/Cargo.toml <wtRoot>/.cow-probe-<pid>`
 * - Linux: `cp --reflink=always <mainRoot>/Cargo.toml <wtRoot>/.cow-probe-<pid>`
 * - Windows / 其他: 直接返回 `{ supported: false }`
 * 探针临时文件在 `finally` 中必删。
 */
export function probeCowSupport(mainRoot, wtRoot, options = {}) {
  const {
    platform = process.platform,
    pid = process.pid,
    runCmd = (cmd, args) =>
      spawnSync(cmd, args, {
        stdio: ["ignore", "ignore", "pipe"],
        encoding: "utf8",
        timeout: COW_PROBE_TIMEOUT_MS,
      }),
    removeFile = (p) => rmSync(p, { force: true }),
    fileExists = existsSync,
  } = options;

  if (!mainRoot || !wtRoot || platform === "win32" || (platform !== "darwin" && platform !== "linux")) {
    return { supported: false, method: null };
  }

  const pathApi = pathApiFor(mainRoot, platform);
  const probeSrc = pathApi.join(mainRoot, "Cargo.toml");
  if (!fileExists(probeSrc)) {
    return { supported: false, method: null };
  }
  const probeDest = pathApi.join(wtRoot, `.cow-probe-${pid}`);
  try {
    try {
      removeFile(probeDest);
    } catch {
      // 忽略预清理异常
    }
    if (platform === "darwin") {
      const res = runCmd("/bin/cp", ["-c", probeSrc, probeDest]);
      return { supported: res?.status === 0, method: res?.status === 0 ? "apfs-clonefile" : null };
    }
    const res = runCmd("cp", ["--reflink=always", probeSrc, probeDest]);
    return { supported: res?.status === 0, method: res?.status === 0 ? "reflink" : null };
  } catch {
    return { supported: false, method: null };
  } finally {
    try {
      removeFile(probeDest);
    } catch {
      // 确保绝不因清理抛错中断
    }
  }
}

function cloneDirectoryCow(srcDir, destDir, { platform = process.platform, runCmd } = {}) {
  const execClone = runCmd ?? ((cmd, args) =>
    spawnSync(cmd, args, {
      stdio: ["ignore", "ignore", "pipe"],
      encoding: "utf8",
      timeout: COW_CLONE_TIMEOUT_MS,
    }));
  mkdirSync(dirname(destDir), { recursive: true });
  const res = platform === "darwin"
    ? execClone("/bin/cp", ["-cpR", srcDir, destDir])
    : execClone("cp", ["--reflink=always", "-a", srcDir, destDir]);
  if (!res || res.status !== 0) {
    const stderr = typeof res?.stderr === "string" ? res.stderr.trim() : "";
    const errMsg = res?.error ? res.error.message : (stderr || `exit=${res?.status ?? "unknown"}`);
    throw new Error(errMsg);
  }
}

function removeCMakeCachesRecursive(dir, depth = 0) {
  if (depth > CMAKE_SCAN_MAX_DEPTH || !existsSync(dir)) return 0;
  let removed = 0;
  const entries = readdirSync(dir, { withFileTypes: true });
  for (const entry of entries) {
    if (entry.isSymbolicLink()) continue;
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      removed += removeCMakeCachesRecursive(full, depth + 1);
    } else if (entry.isFile() && entry.name === "CMakeCache.txt") {
      rmSync(full, { force: true });
      removed += 1;
    }
  }
  return removed;
}

/**
 * 清理克隆后 `target/debug` 中的工作树专属状态：
 * 删除 `.cargo-lock`、`incremental` 及 `build/**` 下的所有 `CMakeCache.txt`。
 */
export function cleanClonedTargetDebug(debugDir) {
  rmSync(join(debugDir, ".cargo-lock"), { force: true });
  rmSync(join(debugDir, "incremental"), { recursive: true, force: true });
  const cmakeRemoved = removeCMakeCachesRecursive(join(debugDir, "build"), 0);
  return { cmakeRemoved };
}

function runNpmCommand(wtRoot, npmArgs, { platform = process.platform, timeoutMs, runCmd } = {}) {
  const npmBin = platform === "win32" ? "npm.cmd" : "npm";
  const spec = buildSpawnSpec(npmBin, npmArgs, platform);
  const execNpm = runCmd ?? ((cmd, args, opts) =>
    spawnSync(cmd, args, {
      cwd: opts.cwd,
      stdio: ["ignore", "pipe", "pipe"],
      encoding: "utf8",
      timeout: opts.timeoutMs,
      windowsHide: true,
    }));
  const res = execNpm(spec.cmd, spec.args, { cwd: wtRoot, timeoutMs });
  if (!res || res.status !== 0) {
    const detail = res?.error
      ? res.error.message
      : ((typeof res?.stderr === "string" && res.stderr.trim()) || `exit=${res?.status ?? "unknown"}`);
    throw new Error(detail);
  }
}

/**
 * 执行 linked worktree 缓存预热主流程（非致命契约：内部异常清理残余并记录 warnings）。
 */
export function runWorktreeSetup(options = {}) {
  const {
    cwd = process.cwd(),
    dryRun = false,
    platform = process.platform,
    env = process.env,
    logger = console,
    execGit,
    realpath,
    checkMainActiveBuilds = (mainRoot) => detectWorktreeActiveBuilds(mainRoot, { platform }),
    probeCow,
    cloneCow,
    runNpm,
  } = options;

  const summary = {
    isWorktree: false,
    dryRun,
    wtRoot: null,
    mainRoot: null,
    cowSupported: false,
    targetDebug: "skipped",
    nodeModules: "skipped",
    frontendDist: "skipped",
    warnings: [],
  };
  const warn = (msg) => {
    summary.warnings.push(msg);
    logWarn(msg, logger);
  };

  let roots;
  try {
    roots = resolveWorktreeRoots(cwd, { platform, env, execGit, realpath });
  } catch (err) {
    warn(`无法解析 Git 工作树信息，跳过缓存预热：${err instanceof Error ? err.message : String(err)}`);
    return summary;
  }

  summary.isWorktree = roots.isWorktree;
  summary.wtRoot = roots.wtRoot;
  summary.mainRoot = roots.mainRoot;

  if (!roots.isWorktree) {
    logInfo("当前目录为主工作区，跳过 linked worktree 缓存预热。", logger);
    return summary;
  }

  const { wtRoot, mainRoot } = roots;
  if (!mainRoot) {
    warn(`未找到含 Cargo.toml 的主工作区（commonDir=${roots.commonDir}），将跳过从主仓克隆缓存。`);
  }

  if (dryRun) {
    const cowHint = platform === "darwin" ? "/bin/cp -c" : platform === "linux" ? "cp --reflink=always" : "unsupported";
    logInfo(
      `[dry-run] linked worktree=${wtRoot}, main=${mainRoot ?? "none"}, cowProbe=${cowHint}`,
      logger,
    );
    summary.targetDebug = mainRoot && existsSync(join(mainRoot, "target", "debug")) && !existsSync(join(wtRoot, "target", "debug"))
      ? "would-clone-if-cow"
      : "not-needed";
    summary.nodeModules = !existsSync(join(wtRoot, "frontend", "node_modules"))
      ? "would-prepare"
      : "already-present";
    summary.frontendDist = !existsSync(join(wtRoot, "frontend", "dist", "index.html"))
      ? "would-prepare"
      : "already-present";
    logInfo(
      `[dry-run] 计划：target/debug=${summary.targetDebug}, frontend/node_modules=${summary.nodeModules}, frontend/dist=${summary.frontendDist}`,
      logger,
    );
    return summary;
  }

  // 2. 单文件 CoW 探针（不支持 CoW 时绝不深拷 target/debug）
  const cowResult = mainRoot
    ? (probeCow ? probeCow(mainRoot, wtRoot) : probeCowSupport(mainRoot, wtRoot, { platform }))
    : { supported: false, method: null };
  summary.cowSupported = Boolean(cowResult?.supported);
  if (mainRoot) {
    logInfo(
      summary.cowSupported
        ? `同卷 CoW 探针通过（${cowResult.method ?? platform}）。`
        : "当前文件系统或平台不支持同卷 CoW，将跳过 target/debug 物理拷贝。",
      logger,
    );
  }

  // 3. 克隆 target/debug（仅 CoW 成功、主仓存在且当前工作树不存在时）
  const mainTargetDebug = mainRoot ? join(mainRoot, "target", "debug") : null;
  const wtTargetDebug = join(wtRoot, "target", "debug");
  if (existsSync(wtTargetDebug)) {
    summary.targetDebug = "already-present";
  } else if (summary.cowSupported && mainTargetDebug && existsSync(mainTargetDebug)) {
    let mainBusy = false;
    try {
      const buildState = checkMainActiveBuilds(mainRoot);
      if (buildState?.busy) {
        mainBusy = true;
        const detail = buildState.lockHolder
          ? `.verify.lock PID ${buildState.lockHolder.pid}`
          : buildState.processes.map((p) => `PID ${p.pid}`).join(", ");
        warn(`主仓正在执行构建或测试（${detail}），跳过 target/debug 克隆以避免拷贝半成品。`);
        summary.targetDebug = "skipped-main-busy";
      }
    } catch (err) {
      warn(`检查主仓构建状态异常，保守跳过 target/debug 克隆：${err instanceof Error ? err.message : String(err)}`);
      mainBusy = true;
      summary.targetDebug = "skipped-check-error";
    }

    if (!mainBusy) {
      try {
        const started = Date.now();
        if (cloneCow) cloneCow(mainTargetDebug, wtTargetDebug);
        else cloneDirectoryCow(mainTargetDebug, wtTargetDebug, { platform });
        const { cmakeRemoved } = cleanClonedTargetDebug(wtTargetDebug);
        summary.targetDebug = "cloned";
        logInfo(
          `已 CoW 克隆 target/debug（${((Date.now() - started) / 1000).toFixed(1)}s，清理 CMakeCache.txt ${cmakeRemoved} 处）。`,
          logger,
        );
      } catch (err) {
        try {
          rmSync(wtTargetDebug, { recursive: true, force: true });
        } catch {
          // 忽略清理异常
        }
        summary.targetDebug = "failed-cleaned";
        warn(`CoW 克隆 target/debug 失败（已清理残余目录）：${err instanceof Error ? err.message : String(err)}`);
      }
    }
  }

  // 4. 准备 frontend/node_modules
  const wtFrontendDir = join(wtRoot, "frontend");
  const wtNodeModules = join(wtFrontendDir, "node_modules");
  const wtPkgLock = join(wtFrontendDir, "package-lock.json");
  if (existsSync(wtNodeModules)) {
    summary.nodeModules = "already-present";
  } else if (existsSync(join(wtFrontendDir, "package.json"))) {
    let clonedModules = false;
    const mainNodeModules = mainRoot ? join(mainRoot, "frontend", "node_modules") : null;
    const mainPkgLock = mainRoot ? join(mainRoot, "frontend", "package-lock.json") : null;
    if (
      summary.cowSupported &&
      mainNodeModules &&
      mainPkgLock &&
      existsSync(mainNodeModules) &&
      existsSync(mainPkgLock) &&
      existsSync(wtPkgLock)
    ) {
      try {
        if (sha256File(mainPkgLock) === sha256File(wtPkgLock)) {
          const started = Date.now();
          if (cloneCow) cloneCow(mainNodeModules, wtNodeModules);
          else cloneDirectoryCow(mainNodeModules, wtNodeModules, { platform });
          rmSync(join(wtNodeModules, ".vite"), { recursive: true, force: true });
          clonedModules = true;
          summary.nodeModules = "cloned";
          logInfo(`已 CoW 克隆 frontend/node_modules（${((Date.now() - started) / 1000).toFixed(1)}s，已清理 .vite 缓存）。`, logger);
        }
      } catch (err) {
        try {
          rmSync(wtNodeModules, { recursive: true, force: true });
        } catch {
          // 忽略清理异常
        }
        warn(`CoW 克隆 frontend/node_modules 失败，将回退至 npm ci：${err instanceof Error ? err.message : String(err)}`);
      }
    }

    if (!clonedModules) {
      try {
        const started = Date.now();
        const ciArgs = ["--prefix", "frontend", "ci", "--prefer-offline", "--no-audit", "--no-fund"];
        if (runNpm) runNpm(wtRoot, ciArgs, NPM_CI_TIMEOUT_MS);
        else runNpmCommand(wtRoot, ciArgs, { platform, timeoutMs: NPM_CI_TIMEOUT_MS });
        summary.nodeModules = "npm-ci";
        logInfo(`已通过 npm ci 安装 frontend/node_modules（${((Date.now() - started) / 1000).toFixed(1)}s）。`, logger);
      } catch (err) {
        try {
          rmSync(wtNodeModules, { recursive: true, force: true });
        } catch {
          // 忽略清理异常
        }
        summary.nodeModules = "failed-cleaned";
        warn(`执行 npm ci 失败（已清理残余 frontend/node_modules）：${err instanceof Error ? err.message : String(err)}`);
      }
    }
  }

  // 5. 准备 frontend/dist（保障 laser-api RustEmbed 开箱可编译与单测）
  const wtDist = join(wtFrontendDir, "dist");
  const wtDistIndex = join(wtDist, "index.html");
  const mainDist = mainRoot ? join(mainRoot, "frontend", "dist") : null;
  const mainDistIndex = mainDist ? join(mainDist, "index.html") : null;

  if (existsSync(wtDistIndex)) {
    summary.frontendDist = "already-present";
  } else {
    let distReady = false;
    if (mainDist && mainDistIndex && existsSync(mainDistIndex)) {
      try {
        rmSync(wtDist, { recursive: true, force: true });
        if (summary.cowSupported) {
          if (cloneCow) cloneCow(mainDist, wtDist);
          else cloneDirectoryCow(mainDist, wtDist, { platform });
          summary.frontendDist = "cloned";
        } else {
          // 保留原始构建时间戳：新时间戳会让 quick-update-desktop.sh 误判 dist 比源码新而跳过前端重编
          cpSync(mainDist, wtDist, { recursive: true, preserveTimestamps: true });
          summary.frontendDist = "copied";
        }
        distReady = existsSync(wtDistIndex);
        if (!distReady) {
          throw new Error("复制后缺少 frontend/dist/index.html");
        }
        logInfo(`已从主仓同步 frontend/dist（${summary.frontendDist}）。`, logger);
      } catch (err) {
        try {
          rmSync(wtDist, { recursive: true, force: true });
        } catch {
          // 忽略清理异常
        }
        if (summary.cowSupported) {
          try {
            cpSync(mainDist, wtDist, { recursive: true, preserveTimestamps: true });
            distReady = existsSync(wtDistIndex);
            if (distReady) {
              summary.frontendDist = "copied";
              logInfo("已通过文件复制从主仓同步 frontend/dist。", logger);
            }
          } catch (copyErr) {
            try {
              rmSync(wtDist, { recursive: true, force: true });
            } catch {
              // 忽略清理异常
            }
            warn(`复制主仓 frontend/dist 失败：${copyErr instanceof Error ? copyErr.message : String(copyErr)}`);
          }
        } else {
          warn(`同步主仓 frontend/dist 失败：${err instanceof Error ? err.message : String(err)}`);
        }
      }
    }

    if (!distReady) {
      if (existsSync(wtNodeModules)) {
        try {
          rmSync(wtDist, { recursive: true, force: true });
          const buildArgs = ["--prefix", "frontend", "run", "build"];
          if (runNpm) runNpm(wtRoot, buildArgs, NPM_BUILD_TIMEOUT_MS);
          else runNpmCommand(wtRoot, buildArgs, { platform, timeoutMs: NPM_BUILD_TIMEOUT_MS });
          if (!existsSync(wtDistIndex)) {
            throw new Error("构建完成后未生成 frontend/dist/index.html");
          }
          summary.frontendDist = "built";
          logInfo("已通过 npm --prefix frontend run build 生成 frontend/dist。", logger);
        } catch (err) {
          try {
            rmSync(wtDist, { recursive: true, force: true });
          } catch {
            // 忽略清理异常
          }
          summary.frontendDist = "failed-cleaned";
          warn(`构建 frontend/dist 失败（已清理残余目录）：${err instanceof Error ? err.message : String(err)}`);
        }
      } else {
        warn("主仓缺少 frontend/dist 且当前工作树 frontend/node_modules 未就绪，跳过 frontend/dist 准备。");
      }
    }
  }

  return summary;
}

function main() {
  let opts;
  try {
    opts = parseWorktreeSetupArgs(process.argv.slice(2));
  } catch (err) {
    console.error(`[worktree-setup] ERROR: ${err instanceof Error ? err.message : String(err)}`);
    process.exitCode = 2;
    return;
  }

  if (opts.help) {
    console.log("用法：node scripts/worktree-setup.mjs [--dry-run]");
    return;
  }

  try {
    runWorktreeSetup({ cwd: process.cwd(), dryRun: opts.dryRun });
  } catch (err) {
    logWarn(`未预期异常（已按非致命退出处理）：${err instanceof Error ? err.message : String(err)}`);
  }
  process.exitCode = 0;
}

if (
  process.argv[1] &&
  existsSync(process.argv[1]) &&
  realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))
) {
  main();
}
