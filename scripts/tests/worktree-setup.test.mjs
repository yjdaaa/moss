// worktree-setup.mjs 跨平台工作树缓存初始化与容错契约单元测试。
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import os from "node:os";
import { join } from "node:path";
import { REPO_ROOT } from "../verify.mjs";
import {
  cleanClonedTargetDebug,
  parseWorktreeSetupArgs,
  probeCowSupport,
  resolveWorktreeRoots,
  runWorktreeSetup,
  sha256File,
} from "../worktree-setup.mjs";

function makeSilentLogger() {
  const infos = [];
  const warns = [];
  return {
    infos,
    warns,
    log: (msg) => infos.push(msg),
    warn: (msg) => warns.push(msg),
  };
}

test("parseWorktreeSetupArgs 支持 --dry-run 与 --help，拒绝未知参数", () => {
  assert.deepEqual(parseWorktreeSetupArgs([]), { dryRun: false, help: false });
  assert.deepEqual(parseWorktreeSetupArgs(["--dry-run"]), { dryRun: true, help: false });
  assert.deepEqual(parseWorktreeSetupArgs(["-h"]), { dryRun: false, help: true });
  assert.throws(() => parseWorktreeSetupArgs(["--unknown"]), /未知参数/);
});

test("resolveWorktreeRoots 识别主仓、KETTU_PROJECT_PATH 优先绑定与 git-common-dir 回退", () => {
  // 1. 当前就是主工作区（含 Windows 大小写不敏感）
  const winMain = resolveWorktreeRoots("D:\\Dev\\moss-rust", {
    platform: "win32",
    execGit: (args) => {
      if (args.includes("--show-toplevel")) return "D:\\Dev\\moss-rust";
      if (args.includes("--git-dir")) return ".git";
      return "d:\\dev\\moss-rust\\.git";
    },
    realpath: (p) => p,
    fileExists: () => true,
  });
  assert.equal(winMain.isWorktree, false);
  assert.equal(winMain.mainRootSource, "self");

  // 2. KETTU_PROJECT_PATH 合法且 .git 等于 realCommonDir 时优先采用
  const fromEnv = resolveWorktreeRoots("/repo/moss-rust-worktrees/wt-1", {
    platform: "darwin",
    env: { KETTU_PROJECT_PATH: "/repo/moss-rust" },
    execGit: (args) => {
      if (args.includes("--show-toplevel")) return "/repo/moss-rust-worktrees/wt-1";
      if (args.includes("--git-dir")) return "/repo/moss-rust/.git/worktrees/wt-1";
      return "/repo/moss-rust/.git";
    },
    realpath: (p) => p,
    fileExists: (p) =>
      p === "/repo/moss-rust" ||
      p === "/repo/moss-rust/.git" ||
      p === "/repo/moss-rust/Cargo.toml",
  });
  assert.equal(fromEnv.isWorktree, true);
  assert.equal(fromEnv.mainRoot, "/repo/moss-rust");
  assert.equal(fromEnv.mainRootSource, "KETTU_PROJECT_PATH");

  // 3. KETTU_PROJECT_PATH 指向无关仓库时自动拒绝并回退 dirname(realCommonDir)
  const fallback = resolveWorktreeRoots("/repo/moss-rust-worktrees/wt-1", {
    platform: "darwin",
    env: { KETTU_PROJECT_PATH: "/repo/unrelated-project" },
    execGit: (args) => {
      if (args.includes("--show-toplevel")) return "/repo/moss-rust-worktrees/wt-1";
      if (args.includes("--git-dir")) return "/repo/moss-rust/.git/worktrees/wt-1";
      return "/repo/moss-rust/.git";
    },
    realpath: (p) => p,
    fileExists: (p) =>
      p === "/repo/unrelated-project" ||
      p === "/repo/unrelated-project/.git" ||
      p === "/repo/moss-rust/Cargo.toml",
  });
  assert.equal(fallback.isWorktree, true);
  assert.equal(fallback.mainRoot, "/repo/moss-rust");
  assert.equal(fallback.mainRootSource, "git-common-dir");
});

test("probeCowSupport 按平台实测单文件 CoW 并始终在 finally 清理探针文件", () => {
  const removed = [];
  const macOk = probeCowSupport("/repo/main", "/repo/wt", {
    platform: "darwin",
    pid: 4242,
    fileExists: () => true,
    runCmd: (cmd, args) => {
      assert.equal(cmd, "/bin/cp");
      assert.deepEqual(args, ["-c", "/repo/main/Cargo.toml", "/repo/wt/.cow-probe-4242"]);
      return { status: 0 };
    },
    removeFile: (p) => removed.push(p),
  });
  assert.deepEqual(macOk, { supported: true, method: "apfs-clonefile" });
  assert.ok(removed.includes("/repo/wt/.cow-probe-4242"));

  const linuxFailRemoved = [];
  const linuxFail = probeCowSupport("/repo/main", "/repo/wt", {
    platform: "linux",
    pid: 7777,
    fileExists: () => true,
    runCmd: (cmd, args) => {
      assert.equal(cmd, "cp");
      assert.deepEqual(args, ["--reflink=always", "/repo/main/Cargo.toml", "/repo/wt/.cow-probe-7777"]);
      throw new Error("EXDEV cross-device link");
    },
    removeFile: (p) => linuxFailRemoved.push(p),
  });
  assert.equal(linuxFail.supported, false);
  assert.ok(linuxFailRemoved.includes("/repo/wt/.cow-probe-7777"));

  let winSpawned = false;
  const winRes = probeCowSupport("D:\\Dev\\main", "D:\\Dev\\wt", {
    platform: "win32",
    fileExists: () => true,
    runCmd: () => {
      winSpawned = true;
      return { status: 0 };
    },
  });
  assert.equal(winRes.supported, false);
  assert.equal(winSpawned, false);
});

test("cleanClonedTargetDebug 清理 .cargo-lock、incremental 与全部嵌套 CMakeCache.txt 并保留编译产物", (t) => {
  const tmpDir = mkdtempSync(join(os.tmpdir(), "moss-wt-clean-"));
  t.after(() => rmSync(tmpDir, { recursive: true, force: true }));

  const debugDir = join(tmpDir, "debug");
  mkdirSync(join(debugDir, "incremental", "crate-a"), { recursive: true });
  mkdirSync(join(debugDir, "deps"), { recursive: true });
  mkdirSync(join(debugDir, "build", "opus-sys-123", "out", "build"), { recursive: true });
  writeFileSync(join(debugDir, ".cargo-lock"), "", "utf8");
  writeFileSync(join(debugDir, "incremental", "crate-a", "lock"), "x", "utf8");
  writeFileSync(join(debugDir, "deps", "liblaser_core.rlib"), "compiled", "utf8");
  writeFileSync(join(debugDir, "build", "opus-sys-123", "out", "build", "CMakeCache.txt"), "CMAKE_SOURCE_DIR=/repo/main", "utf8");
  writeFileSync(join(debugDir, "build", "opus-sys-123", "output"), "cargo:rustc-link-lib=opus", "utf8");

  const res = cleanClonedTargetDebug(debugDir);
  assert.equal(res.cmakeRemoved, 1);
  assert.equal(existsSync(join(debugDir, ".cargo-lock")), false);
  assert.equal(existsSync(join(debugDir, "incremental")), false);
  assert.equal(existsSync(join(debugDir, "build", "opus-sys-123", "out", "build", "CMakeCache.txt")), false);
  assert.equal(existsSync(join(debugDir, "deps", "liblaser_core.rlib")), true);
  assert.equal(existsSync(join(debugDir, "build", "opus-sys-123", "output")), true);
});

function createSyntheticMainAndWorktree(baseDir) {
  const mainRoot = join(baseDir, "main");
  const wtRoot = join(baseDir, "wt");
  mkdirSync(join(mainRoot, ".git", "worktrees", "wt"), { recursive: true });
  writeFileSync(join(mainRoot, "Cargo.toml"), '[workspace]\nmembers = []\n', "utf8");

  // 主仓 target：包含 debug（含闲置空 .cargo-lock、incremental、CMakeCache.txt），以及绝不该克隆的 verify-logs / .verify.lock / release
  mkdirSync(join(mainRoot, "target", "debug", "deps"), { recursive: true });
  mkdirSync(join(mainRoot, "target", "debug", "incremental", "old"), { recursive: true });
  mkdirSync(join(mainRoot, "target", "debug", "build", "libopus-1", "out"), { recursive: true });
  writeFileSync(join(mainRoot, "target", "debug", ".cargo-lock"), "", "utf8");
  writeFileSync(join(mainRoot, "target", "debug", "deps", "libfoo.rlib"), "rlib-bytes", "utf8");
  writeFileSync(join(mainRoot, "target", "debug", "build", "libopus-1", "out", "CMakeCache.txt"), "cached", "utf8");
  mkdirSync(join(mainRoot, "target", "verify-logs"), { recursive: true });
  writeFileSync(join(mainRoot, "target", "verify-logs", "last-verify.json"), '{"ok":true}', "utf8");
  writeFileSync(join(mainRoot, "target", ".verify.lock"), '{"pid":1}', "utf8");
  mkdirSync(join(mainRoot, "target", "release"), { recursive: true });
  writeFileSync(join(mainRoot, "target", "release", "moss-host"), "bin", "utf8");

  // 主仓与 worktree frontend
  mkdirSync(join(mainRoot, "frontend", "node_modules", ".vite"), { recursive: true });
  mkdirSync(join(mainRoot, "frontend", "node_modules", "react"), { recursive: true });
  writeFileSync(join(mainRoot, "frontend", "package.json"), '{"name":"moss-frontend"}', "utf8");
  writeFileSync(join(mainRoot, "frontend", "package-lock.json"), '{"lockfileVersion":3,"packages":{}}', "utf8");
  writeFileSync(join(mainRoot, "frontend", "node_modules", ".vite", "deps.json"), "stale-vite", "utf8");
  writeFileSync(join(mainRoot, "frontend", "node_modules", "react", "index.js"), "export default {};", "utf8");
  mkdirSync(join(mainRoot, "frontend", "dist"), { recursive: true });
  writeFileSync(join(mainRoot, "frontend", "dist", "index.html"), "<!doctype html><title>MOSS</title>", "utf8");

  mkdirSync(join(wtRoot, "frontend"), { recursive: true });
  writeFileSync(join(wtRoot, "Cargo.toml"), '[workspace]\nmembers = []\n', "utf8");
  writeFileSync(join(wtRoot, "frontend", "package.json"), '{"name":"moss-frontend"}', "utf8");
  writeFileSync(join(wtRoot, "frontend", "package-lock.json"), '{"lockfileVersion":3,"packages":{}}', "utf8");

  const execGit = (args) => {
    if (args.includes("--show-toplevel")) return wtRoot;
    if (args.includes("--git-dir")) return join(mainRoot, ".git", "worktrees", "wt");
    return join(mainRoot, ".git");
  };
  return { mainRoot, wtRoot, execGit };
}

test("runWorktreeSetup 在 CoW 可用且主仓空闲时仅克隆 target/debug、清理专属状态并就绪 node_modules 与 dist", (t) => {
  const tmpDir = mkdtempSync(join(os.tmpdir(), "moss-wt-happy-"));
  t.after(() => rmSync(tmpDir, { recursive: true, force: true }));
  const { mainRoot, wtRoot, execGit } = createSyntheticMainAndWorktree(tmpDir);
  const logger = makeSilentLogger();

  assert.equal(sha256File(join(mainRoot, "frontend", "package-lock.json")), sha256File(join(wtRoot, "frontend", "package-lock.json")));

  const res = runWorktreeSetup({
    cwd: wtRoot,
    platform: "darwin",
    logger,
    execGit,
    realpath: (p) => p,
    checkMainActiveBuilds: () => ({ busy: false, lockHolder: null, processes: [] }),
    probeCow: () => ({ supported: true, method: "apfs-clonefile" }),
    cloneCow: (src, dest) => cpSync(src, dest, { recursive: true }),
    runNpm: () => {
      throw new Error("lock 一致且 CoW 成功时不应回退 npm");
    },
  });

  assert.equal(res.isWorktree, true);
  assert.equal(res.targetDebug, "cloned");
  assert.equal(res.nodeModules, "cloned");
  assert.equal(res.frontendDist, "cloned");
  assert.deepEqual(res.warnings, []);

  // 即使主仓残留空 .cargo-lock 文件，只要无活跃进程就能克隆，并在新 worktree 中清干净专属缓存
  assert.equal(existsSync(join(wtRoot, "target", "debug", "deps", "libfoo.rlib")), true);
  assert.equal(existsSync(join(wtRoot, "target", "debug", ".cargo-lock")), false);
  assert.equal(existsSync(join(wtRoot, "target", "debug", "incremental")), false);
  assert.equal(existsSync(join(wtRoot, "target", "debug", "build", "libopus-1", "out", "CMakeCache.txt")), false);

  // 严禁克隆主仓的 verify-logs、.verify.lock 或 release
  assert.equal(existsSync(join(wtRoot, "target", "verify-logs")), false);
  assert.equal(existsSync(join(wtRoot, "target", ".verify.lock")), false);
  assert.equal(existsSync(join(wtRoot, "target", "release")), false);

  // node_modules 保留依赖但清掉 .vite；frontend/dist/index.html 就位
  assert.equal(existsSync(join(wtRoot, "frontend", "node_modules", "react", "index.js")), true);
  assert.equal(existsSync(join(wtRoot, "frontend", "node_modules", ".vite")), false);
  assert.match(readFileSync(join(wtRoot, "frontend", "dist", "index.html"), "utf8"), /MOSS/);
});

test("runWorktreeSetup 在主仓正在构建时跳过 target/debug 克隆，仍完成前端依赖与 dist 预热", (t) => {
  const tmpDir = mkdtempSync(join(os.tmpdir(), "moss-wt-busy-"));
  t.after(() => rmSync(tmpDir, { recursive: true, force: true }));
  const { wtRoot, execGit } = createSyntheticMainAndWorktree(tmpDir);
  const logger = makeSilentLogger();

  const res = runWorktreeSetup({
    cwd: wtRoot,
    platform: "darwin",
    logger,
    execGit,
    realpath: (p) => p,
    checkMainActiveBuilds: () => ({ busy: true, lockHolder: { pid: 8888 }, processes: [] }),
    probeCow: () => ({ supported: true, method: "apfs-clonefile" }),
    cloneCow: (src, dest) => cpSync(src, dest, { recursive: true }),
  });

  assert.equal(res.targetDebug, "skipped-main-busy");
  assert.equal(existsSync(join(wtRoot, "target", "debug")), false);
  assert.equal(res.nodeModules, "cloned");
  assert.equal(res.frontendDist, "cloned");
  assert.equal(res.warnings.length, 1);
  assert.match(res.warnings[0], /PID 8888/);
});

test("runWorktreeSetup 在不支持 CoW、lock 不一致或主仓缺 dist 时永不深拷 target/debug 并正确回退 npm ci / build", (t) => {
  const tmpDir = mkdtempSync(join(os.tmpdir(), "moss-wt-nocow-"));
  t.after(() => rmSync(tmpDir, { recursive: true, force: true }));
  const { mainRoot, wtRoot, execGit } = createSyntheticMainAndWorktree(tmpDir);
  rmSync(join(mainRoot, "frontend", "dist"), { recursive: true, force: true });
  const logger = makeSilentLogger();
  const npmCalls = [];

  const res = runWorktreeSetup({
    cwd: wtRoot,
    platform: "win32",
    logger,
    execGit,
    realpath: (p) => p,
    probeCow: () => ({ supported: false, method: null }),
    runNpm: (cwdArg, args) => {
      npmCalls.push(args);
      if (args.includes("ci")) {
        mkdirSync(join(cwdArg, "frontend", "node_modules", "react"), { recursive: true });
      } else if (args.includes("build")) {
        mkdirSync(join(cwdArg, "frontend", "dist"), { recursive: true });
        writeFileSync(join(cwdArg, "frontend", "dist", "index.html"), "<html>built</html>", "utf8");
      }
    },
  });

  assert.equal(res.cowSupported, false);
  assert.equal(res.targetDebug, "skipped");
  assert.equal(existsSync(join(wtRoot, "target", "debug")), false, "无 CoW 时严禁物理深拷 target/debug");
  assert.equal(res.nodeModules, "npm-ci");
  assert.equal(res.frontendDist, "built");
  assert.deepEqual(npmCalls, [
    ["--prefix", "frontend", "ci", "--prefer-offline", "--no-audit", "--no-fund"],
    ["--prefix", "frontend", "run", "build"],
  ]);
});

test("runWorktreeSetup 在主工作区直接跳过，且 --dry-run 零落盘副作用", (t) => {
  const tmpDir = mkdtempSync(join(os.tmpdir(), "moss-wt-dry-"));
  t.after(() => rmSync(tmpDir, { recursive: true, force: true }));
  const { mainRoot, wtRoot, execGit } = createSyntheticMainAndWorktree(tmpDir);
  const logger = makeSilentLogger();

  // 1. 主工作区直接返回 isWorktree=false
  const mainRes = runWorktreeSetup({
    cwd: mainRoot,
    platform: "darwin",
    logger,
    execGit: (args) => {
      if (args.includes("--show-toplevel")) return mainRoot;
      return join(mainRoot, ".git");
    },
    realpath: (p) => p,
  });
  assert.equal(mainRes.isWorktree, false);
  assert.equal(mainRes.targetDebug, "skipped");

  // 2. linked worktree 下 --dry-run 仅输出计划，绝不创建 target 或 node_modules
  const dryRes = runWorktreeSetup({
    cwd: wtRoot,
    dryRun: true,
    platform: "darwin",
    logger,
    execGit,
    realpath: (p) => p,
  });
  assert.equal(dryRes.isWorktree, true);
  assert.equal(dryRes.dryRun, true);
  assert.equal(dryRes.targetDebug, "would-clone-if-cow");
  assert.equal(dryRes.nodeModules, "would-prepare");
  assert.equal(dryRes.frontendDist, "would-prepare");
  assert.equal(existsSync(join(wtRoot, "target")), false);
  assert.equal(existsSync(join(wtRoot, "frontend", "node_modules")), false);
  assert.equal(existsSync(join(wtRoot, "frontend", "dist")), false);
});

test("runWorktreeSetup 在克隆中途失败时立即清理残余半成品目录且 CLI 按非致命 exit 0 退出（非法参数除外返 2）", (t) => {
  const tmpDir = mkdtempSync(join(os.tmpdir(), "moss-wt-fail-"));
  t.after(() => rmSync(tmpDir, { recursive: true, force: true }));
  const { wtRoot, execGit } = createSyntheticMainAndWorktree(tmpDir);
  writeFileSync(join(wtRoot, "frontend", "package-lock.json"), '{"lockfileVersion":3,"changed":true}', "utf8");
  const logger = makeSilentLogger();

  const res = runWorktreeSetup({
    cwd: wtRoot,
    platform: "darwin",
    logger,
    execGit,
    realpath: (p) => p,
    checkMainActiveBuilds: () => ({ busy: false, lockHolder: null, processes: [] }),
    probeCow: () => ({ supported: true, method: "apfs-clonefile" }),
    cloneCow: (src, dest) => {
      if (dest.endsWith(join("target", "debug"))) {
        mkdirSync(join(dest, "partial"), { recursive: true });
        throw new Error("ENOSPC simulated clone failure");
      }
      cpSync(src, dest, { recursive: true });
    },
    runNpm: (cwdArg) => {
      mkdirSync(join(cwdArg, "frontend", "node_modules", "partial"), { recursive: true });
      throw new Error("network offline");
    },
  });

  assert.equal(res.targetDebug, "failed-cleaned");
  assert.equal(existsSync(join(wtRoot, "target", "debug")), false, "半成品 target/debug 必须被彻底删除");
  assert.equal(res.nodeModules, "failed-cleaned");
  assert.equal(existsSync(join(wtRoot, "frontend", "node_modules")), false, "半成品 node_modules 必须被彻底删除");
  // 主仓有 frontend/dist 时，即使 node_modules 安装失败仍能把 dist 拷过去保障 RustEmbed 单测
  assert.equal(res.frontendDist, "cloned");
  assert.equal(existsSync(join(wtRoot, "frontend", "dist", "index.html")), true);
  assert.ok(res.warnings.length >= 2);

  // CLI 非致命退出契约与软链入口验证
  const scriptPath = join(REPO_ROOT, "scripts", "worktree-setup.mjs");
  const nonGitDir = mkdtempSync(join(os.tmpdir(), "moss-wt-nongit-"));
  t.after(() => rmSync(nonGitDir, { recursive: true, force: true }));

  const nonGitRun = spawnSync(process.execPath, [scriptPath], { cwd: nonGitDir, encoding: "utf8" });
  assert.equal(nonGitRun.status, 0);
  assert.match(nonGitRun.stderr, /\[worktree-setup\] WARN:/);

  const badArgRun = spawnSync(process.execPath, [scriptPath, "--bad-flag"], { cwd: nonGitDir, encoding: "utf8" });
  assert.equal(badArgRun.status, 2);

  if (process.platform !== "win32") {
    const linkPath = join(nonGitDir, "wt-setup-link.mjs");
    symlinkSync(scriptPath, linkPath);
    const linkHelp = spawnSync(process.execPath, [linkPath, "--help"], { encoding: "utf8" });
    assert.equal(linkHelp.status, 0);
    assert.match(linkHelp.stdout, /worktree-setup\.mjs/);
  }
});

test("runWorktreeSetup 复制 frontend/dist 时保留原始构建时间戳（无 CoW 直接复制与 CoW 失败回退复制两条路径）", (t) => {
  const oldTime = new Date("2026-01-02T03:04:05.000Z");
  const assertDistKeepsTime = (wtRoot) => {
    const copied = statSync(join(wtRoot, "frontend", "dist", "index.html"));
    assert.equal(Math.floor(copied.mtimeMs / 1000), Math.floor(oldTime.getTime() / 1000), "dist 时间戳必须保持主仓原值，不能变成复制时刻");
  };

  // 1. 不支持 CoW：直接 cpSync 复制
  const noCowDir = mkdtempSync(join(os.tmpdir(), "moss-wt-dist-ts-"));
  t.after(() => rmSync(noCowDir, { recursive: true, force: true }));
  const noCow = createSyntheticMainAndWorktree(noCowDir);
  utimesSync(join(noCow.mainRoot, "frontend", "dist", "index.html"), oldTime, oldTime);
  const noCowRes = runWorktreeSetup({
    cwd: noCow.wtRoot,
    platform: "darwin",
    logger: makeSilentLogger(),
    execGit: noCow.execGit,
    realpath: (p) => p,
    probeCow: () => ({ supported: false, method: null }),
    runNpm: (cwdArg) => mkdirSync(join(cwdArg, "frontend", "node_modules"), { recursive: true }),
  });
  assert.equal(noCowRes.frontendDist, "copied");
  assertDistKeepsTime(noCow.wtRoot);

  // 2. CoW 克隆 dist 失败：回退 cpSync 复制
  const fallbackDir = mkdtempSync(join(os.tmpdir(), "moss-wt-dist-ts-fb-"));
  t.after(() => rmSync(fallbackDir, { recursive: true, force: true }));
  const fb = createSyntheticMainAndWorktree(fallbackDir);
  utimesSync(join(fb.mainRoot, "frontend", "dist", "index.html"), oldTime, oldTime);
  const fbRes = runWorktreeSetup({
    cwd: fb.wtRoot,
    platform: "darwin",
    logger: makeSilentLogger(),
    execGit: fb.execGit,
    realpath: (p) => p,
    checkMainActiveBuilds: () => ({ busy: false, lockHolder: null, processes: [] }),
    probeCow: () => ({ supported: true, method: "apfs-clonefile" }),
    cloneCow: (src, dest) => {
      if (dest.endsWith(join("frontend", "dist"))) throw new Error("clonefile failed");
      cpSync(src, dest, { recursive: true });
    },
  });
  assert.equal(fbRes.frontendDist, "copied");
  assertDistKeepsTime(fb.wtRoot);
});
