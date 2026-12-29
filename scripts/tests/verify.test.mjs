// verify.mjs 计划生成与并发构建进程识别测试。
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, symlinkSync, unlinkSync, utimesSync, writeFileSync } from "node:fs";
import os from "node:os";
import { join } from "node:path";
import {
  DESKTOP_INCLUDED_FRONTEND_FILES,
  LOCAL_RELEASE_ENV,
  LOCK_INIT_GRACE_MS,
  LOCK_REL_PATH,
  RECEIPT_REL_PATH,
  REPO_ROOT,
  acquireVerifyLock,
  affectedCrates,
  buildSpawnSpec,
  checkVerifyReceipt,
  computeWorktreeFingerprint,
  dedupeFmtSteps,
  detectActiveBuildProcesses,
  detectWorktreeActiveBuilds,
  detectWorktreeInfo,
  diffSnapshotsForTaint,
  filterProcessesForWorktree,
  groupStages,
  isPidAlive,
  loadWorkspaceCrates,
  localReleaseEnv,
  parseArgs,
  parseLsofCwdOutput,
  planFinish,
  planVerification,
  platformBranchHints,
  platformsInLine,
  quickUpdateStep,
  readMacosMinimumSystemVersion,
  readProcessCwds,
  findUnverifiedTreeMismatch,
  resolveQuickUpdatePlan,
  resolveStep,
  resolveVerifyLevel,
  wantsNextest,
  writeReceiptAtomic,
} from "../verify.mjs";

test("仅改动前端时只跑静态门禁与前端检查测试构建", () => {
  const ids = planVerification(["frontend/src/pages/HomePage.jsx"]).map((s) => s.id);
  assert.deepEqual(ids, [
    "check-crate-layers",
    "check-protocol-catalog",
    "check-file-size",
    "check-frontend-layers",
    "check-repo-hygiene",
    "scripts-tests",
    "frontend-lint",
    "frontend-test",
    "frontend-build",
  ]);
});

test("改动 moss-voice-local-proto 时同时触发根工作区与独立 voice-local 检查", () => {
  const ids = planVerification(["crates/moss-voice-local-proto/src/lib.rs"]).map((s) => s.id);
  assert.ok(ids.includes("root-fmt"));
  assert.ok(ids.includes("root-clippy"));
  assert.ok(ids.includes("root-test"));
  assert.ok(ids.includes("helper-fmt"));
  assert.ok(ids.includes("helper-clippy"));
  assert.ok(ids.includes("helper-test"));
  assert.ok(!ids.includes("frontend-build"));
});

test("仅改动 moss-voice-local 时只检查独立工作区，不跑根工作区 cargo test", () => {
  const steps = planVerification(["apps/moss-voice-local/src/main.rs"]);
  const ids = steps.map((s) => s.id);
  assert.ok(!ids.includes("root-test"));
  assert.ok(ids.includes("helper-fmt"));
  assert.ok(ids.includes("helper-clippy"));
  assert.ok(ids.includes("helper-test"));
  const helperFmt = steps.find((s) => s.id === "helper-fmt");
  assert.equal(helperFmt.cmd, "rustfmt");
  assert.deepEqual(helperFmt.args, ["--edition", "2024", "--check", "src/main.rs"]);
});

test("--quick 跳过测试与构建，--fmt-write 只格式化改动的 .rs 文件", () => {
  const quickIds = planVerification(["crates/laser-core/src/lib.rs", "frontend/src/main.jsx"], {
    quick: true,
    fmtWrite: true,
  }).map((s) => s.id);
  assert.ok(quickIds.includes("rustfmt-write"));
  assert.ok(quickIds.includes("root-clippy"));
  assert.ok(quickIds.includes("frontend-lint"));
  assert.ok(!quickIds.includes("root-test"));
  assert.ok(!quickIds.includes("frontend-test"));
  assert.ok(!quickIds.includes("frontend-build"));
});

test("--full 覆盖根工作区、moss-voice-local 与前端全量检查", () => {
  const ids = planVerification([], { full: true }).map((s) => s.id);
  assert.ok(ids.includes("root-test"));
  assert.ok(ids.includes("helper-test"));
  assert.ok(ids.includes("frontend-build"));
});

test("识别并发构建进程并忽略自身", () => {
  const ps = [
    "1001 /usr/local/bin/node scripts/verify.mjs --full",
    "1002 cargo clippy --workspace --all-targets",
    "1003 node scripts/test_e2e.mjs",
    "1004 /Applications/Moss.app/Contents/MacOS/moss-desktop",
  ].join("\n");
  const hits = detectActiveBuildProcesses(ps, 1001);
  assert.deepEqual(hits.map((h) => h.pid), [1002, 1003]);
});

test("识别 Windows 风格的带路径、.exe 后缀与引号的构建进程命令行", () => {
  const ps = [
    "2001 node scripts/verify.mjs",
    "2002 \"D:\\toolchain\\.cargo\\bin\\cargo.exe\" test --workspace",
    "2003 C:\\Windows\\system32\\cmd.exe /d /s /c vite build",
    "2004 \"C:\\Program Files\\MOSS\\moss-desktop.exe\"",
    "2005 C:\\tools\\cargo-sweep.exe sweep --time 3",
  ].join("\r\n");
  assert.deepEqual(detectActiveBuildProcesses(ps, 2001).map((h) => h.pid), [2002, 2003]);
});

test("Windows 下将 .cmd 包装为 cmd.exe /d /c，防止 EINVAL", () => {
  assert.deepEqual(buildSpawnSpec("npm.cmd", ["--prefix", "frontend", "run", "lint"], "win32", "C:\\Windows\\System32\\cmd.exe"), {
    cmd: "C:\\Windows\\System32\\cmd.exe",
    args: ["/d", "/c", "npm.cmd", "--prefix", "frontend", "run", "lint"],
  });
  assert.deepEqual(buildSpawnSpec("cargo", ["test"], "win32", "cmd.exe"), {
    cmd: "cargo",
    args: ["test"],
  });
});

test("--browser 与 --e2e 计划包含前端 Playwright 浏览器交互测试", () => {
  const browserIds = planVerification([], { browser: true }).map((s) => s.id);
  assert.ok(browserIds.includes("frontend-browser"));
  assert.ok(!browserIds.includes("e2e"));

  const e2eIds = planVerification([], { e2e: true }).map((s) => s.id);
  assert.ok(e2eIds.includes("frontend-browser"));
  assert.ok(e2eIds.includes("e2e"));
});

test("已删除 .rs 文件在 resolveStep 中不向 rustfmt 传空列表，fmt-write 跳过且检查回退 cargo fmt；存在文件时保留 --check", () => {
  const steps = planVerification(["crates/laser-core/src/deleted.rs"], { fmtWrite: true });
  const writeStep = resolveStep(steps.find((s) => s.id === "rustfmt-write"), "/repo", () => false);
  assert.equal(writeStep, null);

  const checkStep = resolveStep(steps.find((s) => s.id === "root-fmt"), "/repo", () => false);
  assert.equal(checkStep.cmd, "cargo");
  assert.deepEqual(checkStep.args, ["fmt", "--all", "--", "--check"]);

  const existingCheck = resolveStep(steps.find((s) => s.id === "root-fmt"), "/repo", () => true);
  assert.equal(existingCheck.cmd, "rustfmt");
  assert.deepEqual(existingCheck.args, ["--edition", "2024", "--check", "crates/laser-core/src/deleted.rs"]);
});

test("dedupeFmtSteps 在 rustfmt-write 覆盖同一批文件时省掉重复的 rustfmt --check，保留 cargo fmt --all", () => {
  const changed = ["crates/laser-core/src/lib.rs", "apps/moss-voice-local/src/main.rs"];
  const resolved = planVerification(changed, { fmtWrite: true })
    .map((s) => resolveStep(s, REPO_ROOT, () => true))
    .filter(Boolean);
  const deduped = dedupeFmtSteps(resolved).map((s) => s.id);
  assert.ok(deduped.includes("rustfmt-write"));
  assert.ok(!deduped.includes("root-fmt"));
  assert.ok(!deduped.includes("helper-fmt"));

  // 所有改动 .rs 已删除时 rustfmt-write 为 null，root-fmt 回退 cargo fmt --all -- --check 必须保留
  const deleted = planVerification(["crates/laser-core/src/deleted.rs"], { fmtWrite: true })
    .map((s) => resolveStep(s, REPO_ROOT, () => false))
    .filter(Boolean);
  const deletedIds = dedupeFmtSteps(deleted).map((s) => s.id);
  assert.ok(!deletedIds.includes("rustfmt-write"));
  assert.ok(deletedIds.includes("root-fmt"));

  // --full 下 root-fmt 扫全仓，即使带 --fmt-write 也不能省
  const full = planVerification(["crates/laser-core/src/lib.rs"], { full: true, fmtWrite: true })
    .map((s) => resolveStep(s, REPO_ROOT, () => true))
    .filter(Boolean);
  assert.ok(dedupeFmtSteps(full).some((s) => s.id === "root-fmt"));
});

const CRATES = [
  { dir: "apps/desktop/src-tauri", name: "moss-desktop" },
  { dir: "crates/laser-core", name: "laser-core" },
  { dir: "crates/laser-api", name: "laser-api" },
];

test("--affected 只对改动所在 crate 跑 clippy 与 test，前端跳过生产构建", () => {
  const steps = planVerification(
    ["crates/laser-core/src/lib.rs", "crates/laser-api/Cargo.toml", "crates/laser-core/src/cut/mod.rs", "frontend/src/main.jsx"],
    { affected: true, crates: CRATES },
  );
  const byId = Object.fromEntries(steps.map((s) => [s.id, s]));
  assert.deepEqual(byId["root-clippy"].args, ["clippy", "-p", "laser-api", "-p", "laser-core", "--all-targets", "--", "-D", "warnings"]);
  assert.deepEqual(byId["root-test"].args, ["test", "-p", "laser-api", "-p", "laser-core"]);
  assert.ok(byId["frontend-lint"]);
  assert.ok(byId["frontend-test"]);
  assert.ok(!byId["frontend-build"]);
});

test("--affected 遇到无法归属 crate 的根工作区改动时退回全量工作区", () => {
  const steps = planVerification(["Cargo.lock", "crates/laser-core/src/lib.rs"], { affected: true, crates: CRATES });
  assert.deepEqual(steps.find((s) => s.id === "root-test").args, ["test", "--workspace"]);
  assert.deepEqual(affectedCrates(["Cargo.toml"], CRATES), null);
  assert.deepEqual(affectedCrates(["frontend/src/main.jsx"], CRATES), []);
});

test("--affected 与 --full 或 --e2e 同用时不削减全量检查与 E2E 所需构建", () => {
  const fullSteps = planVerification([], { affected: true, full: true, crates: CRATES });
  assert.deepEqual(fullSteps.find((s) => s.id === "root-test").args, ["test", "--workspace"]);
  assert.ok(fullSteps.some((s) => s.id === "frontend-build"));

  const e2eIds = planVerification(["frontend/src/main.jsx"], { affected: true, e2e: true, crates: CRATES }).map((s) => s.id);
  assert.ok(e2eIds.includes("frontend-build"));
  assert.ok(e2eIds.includes("e2e"));
});

test("loadWorkspaceCrates 读取成员目录与 [package] 包名并按目录长度降序", () => {
  const files = {
    "/repo/Cargo.toml": '[workspace]\nmembers = [\n    "crates/laser-core",\n    "apps/desktop/src-tauri",\n]\n',
    "/repo/crates/laser-core/Cargo.toml": '[package]\nname = "laser-core"\n\n[[bench]]\nname = "raster_2000"\n',
    "/repo/apps/desktop/src-tauri/Cargo.toml": '[package]\nname = "moss-desktop"\n\n[lib]\nname = "moss_desktop_lib"\n',
  };
  const crates = loadWorkspaceCrates("/repo", (p) => files[p.replace(/\\/g, "/")]);
  assert.deepEqual(crates, [
    { dir: "apps/desktop/src-tauri", name: "moss-desktop" },
    { dir: "crates/laser-core", name: "laser-core" },
  ]);
});

test("真实根工作区每个成员都能解析出包名", () => {
  const crates = loadWorkspaceCrates();
  assert.ok(crates.length >= 20);
  assert.ok(crates.some((c) => c.dir === "apps/desktop/src-tauri" && c.name === "moss-desktop"));
  assert.ok(crates.every((c) => /^[a-z0-9_-]+$/.test(c.name)));
});

test("--finish 按改动路径决定浏览器测试、E2E 与快更", () => {
  assert.deepEqual(planFinish(["docs/user/quick-start.md", "CHANGELOG.md"]), {
    browser: false, e2e: false, quickUpdate: false, withVoiceHelper: false, withHost: false,
  });
  assert.deepEqual(planFinish(["frontend/src/styles/06-shell.css"]), {
    browser: true, e2e: false, quickUpdate: true, withVoiceHelper: false, withHost: false,
  });
  // 前端发送 / 急停相关模块（含迁入 shared/device、shared/job、shared/engrave 后路径及历史顶层路径）与后端发送链路必跑 E2E
  assert.equal(planFinish(["frontend/src/shared/job/globalEstop.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/shared/job/usePageEstop.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/shared/job/repeatSendGuard.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/shared/device/deviceConnection.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/shared/device/useRegistration.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/shared/engrave/drawConnection.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/shared/engrave/engraveRoute.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/shared/engrave/components/RegistrationPanel.jsx"]).e2e, true);
  assert.equal(planFinish(["frontend/src/app/ApprovalCenter.jsx"]).e2e, true);
  assert.equal(planFinish(["frontend/src/app/JobProgressDock.jsx"]).e2e, true);
  assert.equal(planFinish(["frontend/src/app/SendOverlay.jsx"]).e2e, true);
  assert.equal(planFinish(["frontend/src/engrave/useEngraveSend.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/engrave/engraveSendHelpers.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/engrave/engraveSendPolling.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/engrave/engraveSendResume.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/engrave/useEngraveFraming.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/features/draw/useDrawJob.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/features/draw/useDrawFraming.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/features/materials/useTestBurn.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/features/materials/testBurnDialog.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/features/materials/testBurnSession.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/features/materials/testBurnPreview.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/features/materials/testBurnPolling.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/features/materials/testBurnCellSave.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/app/AppShell.jsx"]).e2e, false);
  assert.equal(planFinish(["frontend/src/engrave/useEngraveDraft.js"]).e2e, false);
  assert.equal(planFinish(["frontend/src/features/draw/DrawTools.jsx"]).e2e, false);
  assert.equal(planFinish(["frontend/src/features/materials/MaterialsPage.jsx"]).e2e, false);
  assert.equal(planFinish(["frontend/src/globalEstop.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/deviceConnection.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/api/client.js"]).e2e, true);
  assert.equal(planFinish(["frontend/src/shared/engrave/workbenchLayout.js"]).e2e, false);
  const laser = planFinish(["crates/laser-device/src/worker.rs"]);
  assert.equal(laser.e2e, true);
  assert.equal(laser.withHost, true);
  assert.equal(laser.browser, false);
  // 只改测试不快更
  for (const name of ["_voice-center-fixture", "_ai-source-switch", "_ai-registry-fixture", "_harness", "voice-center-render.smoke"]) {
    const plan = planFinish([`frontend/tests/${name}.mjs`]);
    assert.equal(plan.browser, true, name);
    assert.equal(plan.quickUpdate, false, name);
  }
  assert.equal(planFinish(["frontend/tests/workbenchParams.test.mjs"]).browser, false);
  assert.equal(planFinish(["frontend/tests/workbenchParams.test.mjs", "crates/laser-core/tests/gcode.rs"]).quickUpdate, false);
  const helper = planFinish(["apps/moss-voice-local/src/main.rs"]);
  assert.equal(helper.withVoiceHelper, true);
  assert.equal(helper.quickUpdate, true);
  assert.equal(planFinish(["crates/moss-voice-server/src/lib.rs"]).e2e, false);
});

test("快更命令按平台与参数生成，E2E 已编过 moss-host 时自动跳过重复编译，无需快更或不支持的平台返回 null", () => {
  const finish = { quickUpdate: true, withVoiceHelper: true, withHost: true };
  // 向后兼容：省略 options 或 e2e=false 时仍正常构建 moss-host
  assert.deepEqual(quickUpdateStep(finish, "darwin").args, ["scripts/quick-update-desktop.sh", "--with-voice-helper", "--with-host"]);
  assert.deepEqual(quickUpdateStep(finish, "darwin", { e2e: false }).args, ["scripts/quick-update-desktop.sh", "--with-voice-helper", "--with-host"]);
  const win = quickUpdateStep(finish, "win32");
  assert.equal(win.cmd, "powershell.exe");
  assert.deepEqual(win.args.slice(-3), ["scripts/quick-update-desktop.ps1", "-WithVoiceHelper", "-WithHost"]);
  assert.deepEqual(quickUpdateStep(finish, "win32", { e2e: false }).args.slice(-3), ["scripts/quick-update-desktop.ps1", "-WithVoiceHelper", "-WithHost"]);

  // withHost && e2e：保留 --with-host/-WithHost（Windows 仍同步已安装的 moss-host.exe）并追加跳过编译开关
  assert.deepEqual(quickUpdateStep(finish, "darwin", { e2e: true }).args, [
    "scripts/quick-update-desktop.sh", "--with-voice-helper", "--with-host", "--skip-host-build",
  ]);
  assert.deepEqual(quickUpdateStep(finish, "win32", { e2e: true }).args.slice(-4), [
    "scripts/quick-update-desktop.ps1", "-WithVoiceHelper", "-WithHost", "-SkipHostBuild",
  ]);

  // withHost=false 且 e2e=true：不传 --with-host 也不传 --skip-host-build
  const noHost = { quickUpdate: true, withVoiceHelper: false, withHost: false };
  assert.deepEqual(quickUpdateStep(noHost, "darwin", { e2e: true }).args, ["scripts/quick-update-desktop.sh"]);
  assert.deepEqual(quickUpdateStep(noHost, "win32", { e2e: true }).args.slice(-1), ["scripts/quick-update-desktop.ps1"]);

  assert.equal(quickUpdateStep(finish, "linux"), null);
  assert.equal(quickUpdateStep({ ...finish, quickUpdate: false }, "darwin", { e2e: true }), null);

  // 成对脚本均支持跳过 moss-host 重复编译（仅当发布版本与工作区版本一致时跳过），版本一致时清理外部残留 MOSS_RELEASE_VERSION，且 Windows 仍保留安装目录同步 moss-host.exe 逻辑
  const sh = readFileSync(join(REPO_ROOT, "scripts", "quick-update-desktop.sh"), "utf8");
  assert.match(sh, /--skip-host-build\)/);
  assert.match(sh, /unset MOSS_RELEASE_VERSION/);
  assert.match(sh, /"\$SKIP_HOST_BUILD" -eq 1 && "\$EFFECTIVE_VERSION" == "\$CONF_VERSION"/);
  const ps1 = readFileSync(join(REPO_ROOT, "scripts", "quick-update-desktop.ps1"), "utf8");
  assert.match(ps1, /\[switch\]\$SkipHostBuild/);
  assert.match(ps1, /Remove-Item Env:MOSS_RELEASE_VERSION -ErrorAction SilentlyContinue/);
  assert.match(ps1, /\$SkipHostBuild -and \(\$effectiveVersion -eq \$confVersion\)/);
  assert.match(ps1, /if \(\$WithHost -and \(Test-Path -LiteralPath \(Join-Path \$syncTargetDir 'moss-host\.exe'\)/);
});

test("nextest 默认开启，MOSS_VERIFY_NEXTEST=0 退回 cargo test", () => {
  assert.equal(wantsNextest({}), true);
  assert.equal(wantsNextest({ MOSS_VERIFY_NEXTEST: "1" }), true);
  assert.equal(wantsNextest({ MOSS_VERIFY_NEXTEST: "0" }), false);
});

test("开启 nextest 时 Rust 测试改用 nextest，范围与 cargo test 一致；关闭时用 cargo test", () => {
  const crates = [{ dir: "crates/laser-core", name: "laser-core" }];
  const scoped = planVerification(["crates/laser-core/src/lib.rs"], { affected: true, crates, nextest: true });
  const test = scoped.find((s) => s.id === "root-test");
  assert.deepEqual(test.args.slice(0, 4), ["nextest", "run", "-p", "laser-core"]);
  assert.ok(test.args.includes("--no-tests=pass"), "只选中无测试的 crate 时 nextest 不能报错退出");
  const plain = planVerification(["crates/laser-core/src/lib.rs"], {});
  assert.deepEqual(plain.find((s) => s.id === "root-test").args, ["test", "--workspace"]);
});

test("分阶段执行：静态门禁先行，Rust 与前端两条线并行，前端生产构建与 E2E 在其后串行", () => {
  const steps = planVerification(["crates/laser-core/src/lib.rs", "frontend/src/App.jsx"], { e2e: true, nextest: true });
  steps.push(quickUpdateStep({ quickUpdate: true, withVoiceHelper: false, withHost: true }, "darwin"));
  const groups = groupStages(steps).map((group) => group.map((lane) => lane.map((s) => s.id)));
  assert.equal(groups.length, 3);
  assert.ok(groups[0][0].includes("check-file-size"));
  assert.ok(groups[0][0].includes("check-frontend-layers"));
  assert.ok(groups[0][0].includes("check-repo-hygiene"));
  assert.deepEqual(groups[1], [
    ["root-clippy", "root-test"],
    ["frontend-lint", "frontend-test", "frontend-browser"],
  ]);
  // laser-api 编译期内嵌 frontend/dist：生产构建不得与 cargo 并行
  assert.deepEqual(groups[2], [["frontend-build", "host-release-build", "e2e", "quick-update"]]);
  const serial = groupStages(steps, { serial: true });
  assert.ok(serial.every((group) => group.length === 1), "--serial 时每组只有一条线");
  assert.equal(serial.length, 4);
});

test("E2E 用的 release moss-host 带本机增量编译变量并在 macOS 对齐 MACOSX_DEPLOYMENT_TARGET，与快更脚本复用同一份产物", () => {
  assert.deepEqual(LOCAL_RELEASE_ENV, { CARGO_PROFILE_RELEASE_INCREMENTAL: "true" });
  const minVer = readMacosMinimumSystemVersion();
  assert.equal(minVer, "11.0");

  const macSteps = planVerification(["crates/laser-core/src/lib.rs"], { e2e: true, platform: "darwin", baseEnv: {} });
  assert.deepEqual(macSteps.find((s) => s.id === "host-release-build").env, {
    CARGO_PROFILE_RELEASE_INCREMENTAL: "true",
    MACOSX_DEPLOYMENT_TARGET: minVer,
  });
  // 调用方已显式设 MACOSX_DEPLOYMENT_TARGET 时不覆盖
  assert.deepEqual(localReleaseEnv("darwin", { macosMinVersion: "11.0", baseEnv: { MACOSX_DEPLOYMENT_TARGET: "13.0" } }), LOCAL_RELEASE_ENV);

  const winSteps = planVerification(["crates/laser-core/src/lib.rs"], { e2e: true, platform: "win32", baseEnv: {} });
  assert.deepEqual(winSteps.find((s) => s.id === "host-release-build").env, LOCAL_RELEASE_ENV);

  const quickSh = readFileSync(join(REPO_ROOT, "scripts", "quick-update-desktop.sh"), "utf8");
  assert.match(quickSh, /CARGO_PROFILE_RELEASE_INCREMENTAL="\$\{CARGO_PROFILE_RELEASE_INCREMENTAL:-true\}"/);
  assert.match(quickSh, /MACOSX_DEPLOYMENT_TARGET="\$\{MACOSX_DEPLOYMENT_TARGET:-\$MACOS_MIN_VER\}"/);

  const quickPs1 = readFileSync(join(REPO_ROOT, "scripts", "quick-update-desktop.ps1"), "utf8");
  assert.match(quickPs1, /\$env:CARGO_PROFILE_RELEASE_INCREMENTAL = 'true'/);
});

test("平台分支识别：Rust cfg 行与脚本里的 platform 比较", () => {
  assert.deepEqual([...platformsInLine("#[cfg(windows)]")], ["windows"]);
  assert.deepEqual([...platformsInLine('#[cfg(target_os = "windows")]')], ["windows"]);
  assert.deepEqual([...platformsInLine("#[cfg(not(unix))]")], ["windows"]);
  assert.deepEqual([...platformsInLine("if cfg!(unix) {")], ["macos"]);
  assert.deepEqual([...platformsInLine('#[cfg(any(target_os = "macos", target_os = "android"))]')], ["macos", "android"]);
  assert.deepEqual([...platformsInLine('if (process.platform === "win32") {')], ["windows"]);
  assert.deepEqual([...platformsInLine("#[cfg(test)]")], []);
  assert.deepEqual([...platformsInLine('const label = "windows";')], [], "不含 cfg 也不含 platform 的行不算");
  assert.deepEqual([...platformsInLine('#[cfg(target_os = "linux")]')], [], "Linux 不是交付平台");
});

test("跨平台提示：只列本机不编译的分支，宿主平台本身不提示", () => {
  const files = {
    "crates/a/src/win.rs": "#[cfg(windows)]\nfn a() {}\n#[cfg(unix)]\nfn b() {}\n",
    "crates/a/src/plain.rs": "fn c() {}\n",
    "crates/a/src/droid.rs": '#[cfg(target_os = "android")]\nfn d() {}\n',
  };
  const opts = { readFile: (p) => files[p] };
  const mac = platformBranchHints(Object.keys(files), { ...opts, platform: "darwin" });
  assert.match(mac[0], /本机（macOS）/);
  assert.ok(mac.some((l) => l.includes("Windows 分支：crates/a/src/win.rs")));
  assert.ok(mac.some((l) => l.includes("Android 分支：crates/a/src/droid.rs")));
  assert.ok(!mac.some((l) => l.includes("macOS 分支")));
  assert.ok(!mac.join("\n").includes("plain.rs"));
  const win = platformBranchHints(Object.keys(files), { ...opts, platform: "win32" });
  assert.ok(win.some((l) => l.includes("macOS 分支：crates/a/src/win.rs")));
  assert.ok(!win.some((l) => l.includes("Windows 分支")));
  assert.deepEqual(platformBranchHints(["crates/a/src/plain.rs"], { ...opts, platform: "darwin" }), []);
});

test("跨平台提示：成对脚本只改一边、平台脚本、Tauri 平台 schema 未更新", () => {
  const exists = new Set(["scripts/quick-update-desktop.sh", "scripts/quick-update-desktop.ps1", "scripts/dev-desktop.ps1"]);
  const opts = { platform: "darwin", readFile: () => "", fileExists: (p) => exists.has(p) };
  const one = platformBranchHints(["scripts/quick-update-desktop.sh"], opts);
  assert.ok(one.some((l) => l.includes("scripts/quick-update-desktop.sh 已改，scripts/quick-update-desktop.ps1 未同步")));
  assert.deepEqual(platformBranchHints(["scripts/quick-update-desktop.sh", "scripts/quick-update-desktop.ps1"], opts).filter((l) => l.includes("成对脚本")), []);
  const ps1 = platformBranchHints(["scripts/dev-desktop.ps1"], opts);
  assert.ok(ps1.some((l) => l.includes("Windows 分支：scripts/dev-desktop.ps1")), "没有对应 .sh 的 .ps1 不算成对，但仍是本机不运行的 Windows 脚本");
  assert.ok(!ps1.some((l) => l.includes("成对脚本")));
  const schema = platformBranchHints(["apps/desktop/src-tauri/gen/schemas/macOS-schema.json"], opts);
  assert.ok(schema.some((l) => l.includes("windows-schema.json 只在 Windows 上构建时重新生成")));
  const both = platformBranchHints(["apps/desktop/src-tauri/capabilities/default.json", "apps/desktop/src-tauri/gen/schemas/windows-schema.json"], opts);
  assert.deepEqual(both, []);
});

test("parseArgs 支持 --update 与 --check-receipt，拒绝 --update 与 --no-update 同时传入", () => {
  const parsed = parseArgs(["--finish", "--update"]);
  assert.equal(parsed.finish, true);
  assert.equal(parsed.update, true);
  assert.equal(parsed.noUpdate, false);

  const check = parseArgs(["--check-receipt", "--full", "--e2e"]);
  assert.equal(check.checkReceipt, true);
  assert.equal(check.full, true);
  assert.equal(check.e2e, true);

  assert.throws(() => parseArgs(["--finish", "--update", "--no-update"]), /--update 与 --no-update 不能同时使用/);
  assert.equal(resolveVerifyLevel({ full: true, quick: true }), "quick", "--full 与 --quick 同传时实际未跑测试，等级须为 quick");
  assert.equal(resolveVerifyLevel({ full: true }), "full");
  assert.equal(resolveVerifyLevel({ finish: true, quick: true }), "finish");
  assert.equal(resolveVerifyLevel({ affected: true }), "affected");
  assert.equal(resolveVerifyLevel({}), "default");
});

test("detectWorktreeInfo 区分主仓、linked worktree、Windows 大小写，并在 git 异常时 fail-closed", () => {
  const main = detectWorktreeInfo("/repo/moss-rust", {
    platform: "darwin",
    execGit: () => ".git\n",
    realpath: (p) => p,
  });
  assert.equal(main.isWorktree, false);
  assert.equal(main.error, null);

  const winMain = detectWorktreeInfo("D:\\Dev\\moss-rust", {
    platform: "win32",
    execGit: (args) => (args.includes("--git-dir") ? ".git" : "d:\\dev\\moss-rust\\.git"),
    realpath: (p) => p,
  });
  assert.equal(winMain.isWorktree, false);

  const linked = detectWorktreeInfo("/repo/moss-rust-worktrees/wt-1", {
    platform: "darwin",
    execGit: (args) => (args.includes("--git-dir") ? "/repo/moss-rust/.git/worktrees/wt-1" : "/repo/moss-rust/.git"),
    realpath: (p) => p,
  });
  assert.equal(linked.isWorktree, true);
  assert.equal(linked.mainRoot, "/repo/moss-rust");
  assert.equal(linked.error, null);

  const failed = detectWorktreeInfo("/repo/broken", {
    execGit: () => {
      throw new Error("not a git repository");
    },
  });
  assert.equal(failed.isWorktree, true);
  assert.match(failed.error, /not a git repository/);
});

test("linked worktree 下 --finish 默认降级为 buildOnly，仅主仓或显式 --update（无探测错误）才允许覆盖本机安装", () => {
  const finish = { quickUpdate: true, withVoiceHelper: true, withHost: true };

  const macBuildOnly = quickUpdateStep(finish, "darwin", { e2e: true, buildOnly: true });
  assert.match(macBuildOnly.label, /不覆盖本机安装/);
  assert.deepEqual(macBuildOnly.args, [
    "scripts/quick-update-desktop.sh",
    "--build-only",
    "--with-voice-helper",
    "--with-host",
    "--skip-host-build",
  ]);

  const winBuildOnly = quickUpdateStep(finish, "win32", { e2e: false, buildOnly: true });
  assert.match(winBuildOnly.label, /不覆盖本机安装/);
  assert.deepEqual(winBuildOnly.args.slice(-4), [
    "scripts/quick-update-desktop.ps1",
    "-BuildOnly",
    "-WithVoiceHelper",
    "-WithHost",
  ]);

  // 主仓默认完整覆盖安装
  const mainPlan = resolveQuickUpdatePlan(finish, {}, { isWorktree: false, error: null }, "darwin", false);
  assert.equal(mainPlan.mode, "install");
  assert.equal(mainPlan.buildOnly, false);

  // linked worktree 默认 build-only
  const wtPlan = resolveQuickUpdatePlan(finish, {}, { isWorktree: true, error: null }, "darwin", false);
  assert.equal(wtPlan.mode, "build-only");
  assert.equal(wtPlan.buildOnly, true);
  assert.ok(wtPlan.step.args.includes("--build-only"));

  // linked worktree 显式 --update 且无探测异常时允许 install
  const wtForceInstall = resolveQuickUpdatePlan(finish, { update: true }, { isWorktree: true, error: null }, "darwin", false);
  assert.equal(wtForceInstall.mode, "install");
  assert.equal(wtForceInstall.buildOnly, false);

  // git 探测异常 fail-closed 时，即便传了 --update 也保持 build-only 防误覆盖
  const wtErrorPlan = resolveQuickUpdatePlan(finish, { update: true }, { isWorktree: true, error: "git rev-parse failed" }, "darwin", false);
  assert.equal(wtErrorPlan.mode, "build-only");
  assert.equal(wtErrorPlan.buildOnly, true);

  assert.equal(resolveQuickUpdatePlan(finish, { noUpdate: true }, { isWorktree: false, error: null }, "darwin", false).mode, "skipped");
  assert.equal(resolveQuickUpdatePlan({ ...finish, quickUpdate: false }, {}, { isWorktree: false, error: null }, "darwin", false).mode, "not-needed");
  assert.equal(resolveQuickUpdatePlan(finish, {}, { isWorktree: false, error: null }, "linux", false).mode, "unsupported-platform");
});

test("filterProcessesForWorktree 严格遵守目录边界并执行三规则进程归属判定", () => {
  const hits = [
    // 1. 另一 worktree 下的裸 cargo test（cwd 在前缀相似的兄弟目录，严禁误命中）
    { pid: 101, cmdline: "cargo test --workspace" },
    // 2. 当前主仓子目录下的 cargo clippy（cwd 在本树内 -> 拦截）
    { pid: 102, cmdline: "cargo clippy --workspace" },
    // 3. 第三方依赖 rustc（cwd 在 ~/.cargo/registry，但 --out-dir 指向本树 target -> 规则 ① 拦截）
    {
      pid: 103,
      cmdline: "rustc --crate-name ring /Users/alice/.cargo/registry/src/ring/src/lib.rs --out-dir /Users/alice/moss-rust/target/debug/deps -L dependency=/Users/alice/moss-rust/target/debug/deps",
    },
    // 4. 另一 worktree 的第三方依赖 rustc（cwd 在 ~/.cargo/registry，--out-dir 指向 moss-rust-dot-1 -> 放行）
    {
      pid: 104,
      cmdline: "rustc --crate-name ring /Users/alice/.cargo/registry/src/ring/src/lib.rs --out-dir /Users/alice/moss-rust-dot-1/target/debug/deps",
    },
    // 5. 另一 worktree 的 E2E 脚本（命令行显式指向 moss-rust-worktrees）
    { pid: 105, cmdline: "node /Users/alice/moss-rust-worktrees/wt-a/scripts/test_e2e.mjs" },
    // 6. 本树的 E2E 脚本
    { pid: 106, cmdline: "node /Users/alice/moss-rust/scripts/test_e2e.mjs" },
  ];
  const pidCwds = {
    101: "/Users/alice/moss-rust-worktrees/wt-a",
    102: "/Users/alice/moss-rust/crates/laser-core",
    103: "/Users/alice/.cargo/registry/src/ring",
    104: "/Users/alice/.cargo/registry/src/ring",
    105: "/Users/alice/moss-rust-worktrees/wt-a",
    106: "/tmp",
  };
  const matched = filterProcessesForWorktree(hits, {
    repoRoot: "/Users/alice/moss-rust",
    platform: "darwin",
    pidCwds,
    realpathFn: (p) => p,
  });
  assert.deepEqual(matched.map((h) => h.pid), [102, 103, 106]);
});

test("filterProcessesForWorktree 在 Windows 未知 cwd 场景排除显式外部目录进程并保守拦截裸构建进程", () => {
  const winHits = [
    { pid: 201, cmdline: '"D:\\toolchain\\.cargo\\bin\\cargo.exe" test --workspace' },
    { pid: 202, cmdline: '"D:\\toolchain\\.cargo\\bin\\cargo.exe" test --manifest-path "D:\\Dev\\moss-rust-worktrees\\wt-1\\Cargo.toml"' },
    { pid: 203, cmdline: '"D:\\toolchain\\.cargo\\bin\\rustc.exe" --crate-name serde --out-dir "d:\\dev\\moss-rust\\target\\debug\\deps"' },
    { pid: 204, cmdline: '"D:\\toolchain\\.cargo\\bin\\rustc.exe" --crate-name serde --out-dir "D:\\Dev\\moss-rust-dot-2\\target\\debug\\deps"' },
    { pid: 205, cmdline: 'C:\\Windows\\system32\\cmd.exe /d /s /c "D:\\Dev\\moss-rust-worktrees\\wt-1\\frontend\\node_modules\\.bin\\vite.cmd" build' },
    { pid: 206, cmdline: "C:\\Windows\\system32\\cmd.exe /d /s /c vite build" },
  ];
  const matched = filterProcessesForWorktree(winHits, {
    repoRoot: "D:\\Dev\\moss-rust",
    platform: "win32",
    pidCwds: {},
  });
  assert.deepEqual(matched.map((h) => h.pid), [201, 203, 206]);
});

test("parseLsofCwdOutput 与 readProcessCwds 支持 macOS lsof 批量解析及 Linux /proc 回退", () => {
  const lsofText = ["p301", "fcwd", "n/repo/moss-rust", "p302", "n/repo/moss-rust-worktrees/wt-1"].join("\n");
  const parsed = parseLsofCwdOutput(lsofText);
  assert.equal(parsed.get(301), "/repo/moss-rust");
  assert.equal(parsed.get(302), "/repo/moss-rust-worktrees/wt-1");

  const linuxMap = readProcessCwds([401, 402], "linux", {
    realpathFn: (p) => {
      if (p === "/proc/401/cwd") return "/repo/from-proc";
      throw new Error("EACCES");
    },
    spawnLsof: (pids) => {
      assert.deepEqual(pids, [402]);
      // 模拟 lsof 部分 PID 已退出返回 status=1 但 stdout 仍含存活 PID 结果
      return { status: 1, stdout: "p402\nn/repo/from-lsof\n" };
    },
  });
  assert.equal(linuxMap.get(401), "/repo/from-proc");
  assert.equal(linuxMap.get(402), "/repo/from-lsof");
});

test("acquireVerifyLock 原子互斥、识别 EPERM/ESRCH 存活状态、自动清理死锁并仅释放自身持有的锁", (t) => {
  const tmpDir = mkdtempSync(join(os.tmpdir(), "moss-verify-lock-"));
  t.after(() => rmSync(tmpDir, { recursive: true, force: true }));

  assert.equal(
    isPidAlive(999, () => {
      const err = new Error("operation not permitted");
      err.code = "EPERM";
      throw err;
    }),
    true,
  );
  assert.equal(
    isPidAlive(999, () => {
      const err = new Error("no such process");
      err.code = "ESRCH";
      throw err;
    }),
    false,
  );

  // 1. 首次成功加锁
  const lockA = acquireVerifyLock(tmpDir, { pid: 5001, argv: ["--finish"], killFn: () => true });
  assert.equal(lockA.ok, true);
  assert.equal(existsSync(join(tmpDir, LOCK_REL_PATH)), true);

  // 2. 持锁 PID 存活时第二个进程立即被拒
  const lockB = acquireVerifyLock(tmpDir, { pid: 5002, argv: ["--affected"], killFn: () => true });
  assert.equal(lockB.ok, false);
  assert.equal(lockB.holder.pid, 5001);

  // 3. detectWorktreeActiveBuilds 能感知其他存活 PID 的 .verify.lock
  const busyState = detectWorktreeActiveBuilds(tmpDir, {
    selfPid: 5002,
    killFn: () => true,
    listProcesses: () => [],
  });
  assert.equal(busyState.busy, true);
  assert.equal(busyState.lockHolder.pid, 5001);

  // 4. 持锁 PID 已死（ESRCH）时自动清理陈旧锁并重试成功
  const deadKill = (pid) => {
    if (pid === 5001) {
      const err = new Error("ESRCH");
      err.code = "ESRCH";
      throw err;
    }
    return true;
  };
  const lockC = acquireVerifyLock(tmpDir, { pid: 5003, argv: ["--quick"], killFn: deadKill });
  assert.equal(lockC.ok, true);

  // 5. 旧 lockA.release() 发现当前锁属于 5003，绝不误删 5003 的锁
  lockA.release();
  assert.equal(existsSync(join(tmpDir, LOCK_REL_PATH)), true);

  // 6. 5003 自己释放后锁文件被删除
  lockC.release();
  assert.equal(existsSync(join(tmpDir, LOCK_REL_PATH)), false);
});

function initTempGitRepo(dir) {
  execFileSync("git", ["init"], { cwd: dir, stdio: "ignore" });
  execFileSync("git", ["config", "user.email", "alice@example.com"], { cwd: dir, stdio: "ignore" });
  execFileSync("git", ["config", "user.name", "Alice"], { cwd: dir, stdio: "ignore" });
  writeFileSync(join(dir, ".gitignore"), "/target/\n", "utf8");
}

function countGitLooseObjects(dir) {
  const objRoot = join(dir, ".git", "objects");
  if (!existsSync(objRoot)) return 0;
  let total = 0;
  for (const entry of readdirSync(objRoot, { withFileTypes: true })) {
    if (!entry.isDirectory() || entry.name === "info" || entry.name === "pack") continue;
    total += readdirSync(join(objRoot, entry.name)).length;
  }
  return total;
}

test("computeWorktreeFingerprint 覆盖 UNBORN/修改/可执行位/未跟踪/删除/软链且零 Git 对象写入", (t) => {
  const tmpDir = mkdtempSync(join(os.tmpdir(), "moss-fp-test-"));
  t.after(() => rmSync(tmpDir, { recursive: true, force: true }));
  initTempGitRepo(tmpDir);

  writeFileSync(join(tmpDir, "hello.txt"), "v1\n", "utf8");
  const unbornSnap = computeWorktreeFingerprint(tmpDir);
  assert.equal(unbornSnap.headOid, "UNBORN");
  assert.equal(countGitLooseObjects(tmpDir), 0, "严禁向 .git/objects 写入临时 blob/tree 对象");

  execFileSync("git", ["add", ".gitignore", "hello.txt"], { cwd: tmpDir, stdio: "ignore" });
  execFileSync("git", ["commit", "-m", "chore: 初始化测试仓库"], { cwd: tmpDir, stdio: "ignore" });
  const objectsAfterCommit = countGitLooseObjects(tmpDir);

  const baseSnap = computeWorktreeFingerprint(tmpDir);
  assert.notEqual(baseSnap.headOid, "UNBORN");
  assert.equal(baseSnap.fingerprint, computeWorktreeFingerprint(tmpDir).fingerprint, "相同状态指纹必须确定性一致");
  assert.equal(countGitLooseObjects(tmpDir), objectsAfterCommit, "计算指纹后 .git/objects 数量不得增加");

  // 1. 修改已跟踪文件内容
  writeFileSync(join(tmpDir, "hello.txt"), "v2\n", "utf8");
  const editedSnap = computeWorktreeFingerprint(tmpDir);
  assert.notEqual(editedSnap.fingerprint, baseSnap.fingerprint);

  // 2. POSIX 可执行位变化
  if (process.platform !== "win32") {
    chmodSync(join(tmpDir, "hello.txt"), 0o755);
    const execSnap = computeWorktreeFingerprint(tmpDir);
    assert.notEqual(execSnap.fingerprint, editedSnap.fingerprint);
    assert.match(execSnap.entries["hello.txt"], /^F:755:/);
  }

  // 3. 新增未跟踪文件
  writeFileSync(join(tmpDir, "untracked.rs"), "pub fn demo() {}\n", "utf8");
  const untrackedSnap = computeWorktreeFingerprint(tmpDir);
  assert.notEqual(untrackedSnap.fingerprint, editedSnap.fingerprint);
  assert.ok(untrackedSnap.entries["untracked.rs"]);

  // 4. 软链与软链目标变更
  if (process.platform !== "win32") {
    symlinkSync("hello.txt", join(tmpDir, "link.txt"));
    const linkSnap1 = computeWorktreeFingerprint(tmpDir);
    assert.match(linkSnap1.entries["link.txt"], /^L:/);
    unlinkSync(join(tmpDir, "link.txt"));
    symlinkSync("untracked.rs", join(tmpDir, "link.txt"));
    const linkSnap2 = computeWorktreeFingerprint(tmpDir);
    assert.notEqual(linkSnap2.fingerprint, linkSnap1.fingerprint);
    unlinkSync(join(tmpDir, "link.txt"));
  }

  // 5. 删除已跟踪文件（含 git rm 从暂存区移除）仍被 git diff HEAD 捕获为 D
  execFileSync("git", ["rm", "-f", "hello.txt"], { cwd: tmpDir, stdio: "ignore" });
  const deletedSnap = computeWorktreeFingerprint(tmpDir);
  assert.equal(deletedSnap.entries["hello.txt"], "D");
  assert.equal(countGitLooseObjects(tmpDir), objectsAfterCommit);

  // 6. Git 后台维护在 .git/objects 下放置临时锁文件（如 maintenance.lock）时只统计目录，不抛 ENOTDIR，仍能检测新增松散对象
  writeFileSync(join(tmpDir, ".git", "objects", "maintenance.lock"), "", "utf8");
  assert.equal(countGitLooseObjects(tmpDir), objectsAfterCommit, "应忽略 .git/objects 下的非目录临时文件");
  execFileSync("git", ["hash-object", "-w", "--stdin"], { cwd: tmpDir, input: "extra-loose-object\n", stdio: ["pipe", "ignore", "ignore"] });
  assert.equal(countGitLooseObjects(tmpDir), objectsAfterCommit + 1, "写入真实松散对象仍必须被统计到");
});

test("diffSnapshotsForTaint 精确放行合法构建派生文件并拦截中途偷改文件", () => {
  const preSnap = {
    headOid: "aaaa1111",
    entries: {
      "Cargo.lock": "F:644:111",
      "apps/moss-voice-local/Cargo.lock": "F:644:222",
      "apps/desktop/src-tauri/gen/schemas/macOS-schema.json": "F:644:333",
      "crates/laser-core/src/lib.rs": "F:644:444",
    },
  };

  // 1. 合法派生：apps/desktop/src-tauri/ 与 Cargo.toml 有改动时，gen/** 与 Cargo.lock 更新不标脏
  const postAllowed = {
    headOid: "aaaa1111",
    entries: {
      ...preSnap.entries,
      "Cargo.lock": "F:644:111-new",
      "apps/moss-voice-local/Cargo.lock": "F:644:222-new",
      "apps/desktop/src-tauri/gen/schemas/macOS-schema.json": "F:644:333-new",
    },
  };
  const okDiff = diffSnapshotsForTaint(preSnap, postAllowed, [
    "crates/laser-core/Cargo.toml",
    "apps/desktop/src-tauri/capabilities/default.json",
  ]);
  assert.equal(okDiff.tainted, false);
  assert.deepEqual(okDiff.taintedPaths, []);

  // 2. 未改 Cargo.toml 或 src-tauri 时，Cargo.lock / gen/** 突变同样视为异常污染
  const unprovokedDiff = diffSnapshotsForTaint(preSnap, postAllowed, ["crates/laser-core/src/lib.rs"]);
  assert.equal(unprovokedDiff.tainted, true);
  assert.deepEqual(unprovokedDiff.taintedPaths, [
    "Cargo.lock",
    "apps/desktop/src-tauri/gen/schemas/macOS-schema.json",
    "apps/moss-voice-local/Cargo.lock",
  ]);

  // 3. 合法派生夹带业务源码中途偷改 -> 必须标脏并精准列出偷改文件
  const postTampered = {
    headOid: "aaaa1111",
    entries: {
      ...postAllowed.entries,
      "crates/laser-core/src/lib.rs": "F:644:tampered",
    },
  };
  const mixedDiff = diffSnapshotsForTaint(preSnap, postTampered, ["Cargo.toml", "apps/desktop/src-tauri/Cargo.toml"]);
  assert.equal(mixedDiff.tainted, true);
  assert.deepEqual(mixedDiff.taintedPaths, ["crates/laser-core/src/lib.rs"]);

  // 4. 验证中途切换或提交了 HEAD -> 必须标脏
  const headTampered = diffSnapshotsForTaint(preSnap, { ...preSnap, headOid: "bbbb2222" }, []);
  assert.equal(headTampered.tainted, true);
  assert.deepEqual(headTampered.taintedPaths, ["HEAD"]);
});

test("checkVerifyReceipt 校验缺失/损坏/未通过/等级/门禁策略/必跑步骤与实时 STALE 指纹", (t) => {
  const tmpDir = mkdtempSync(join(os.tmpdir(), "moss-receipt-test-"));
  t.after(() => rmSync(tmpDir, { recursive: true, force: true }));
  initTempGitRepo(tmpDir);
  mkdirSync(join(tmpDir, "crates", "laser-core", "src"), { recursive: true });
  writeFileSync(join(tmpDir, "crates", "laser-core", "src", "lib.rs"), "pub fn ok() {}\n", "utf8");
  execFileSync("git", ["add", "."], { cwd: tmpDir, stdio: "ignore" });
  execFileSync("git", ["commit", "-m", "feat: 初始代码"], { cwd: tmpDir, stdio: "ignore" });

  // 1. 缺失回执 -> exitCode 2
  assert.equal(checkVerifyReceipt(tmpDir, { finish: true }).exitCode, 2);

  // 2. 损坏 JSON -> exitCode 2
  mkdirSync(join(tmpDir, "target", "verify-logs"), { recursive: true });
  writeFileSync(join(tmpDir, RECEIPT_REL_PATH), "{not-json", "utf8");
  assert.equal(checkVerifyReceipt(tmpDir, { finish: true }).exitCode, 2);

  // 制造工作区改动（命中 E2E + quickUpdate）
  writeFileSync(join(tmpDir, "crates", "laser-core", "src", "lib.rs"), "pub fn updated() {}\n", "utf8");
  const snap = computeWorktreeFingerprint(tmpDir);

  const makeBaseReceipt = (overrides = {}) => ({
    schemaVersion: 1,
    runId: "test-run-1",
    status: "passed",
    ok: true,
    tainted: false,
    taintedPaths: [],
    level: "finish",
    headOid: snap.headOid,
    worktreePath: tmpDir,
    isWorktree: true,
    quickUpdateMode: "build-only",
    noUpdate: false,
    forceUsed: false,
    e2eApiOnly: false,
    browserIncluded: true,
    e2eIncluded: true,
    changedSource: "working-tree",
    changedFiles: ["crates/laser-core/src/lib.rs"],
    fingerprint: snap.fingerprint,
    steps: [
      { id: "root-clippy", status: "passed" },
      { id: "root-test", status: "passed" },
      { id: "frontend-browser", status: "passed" },
      { id: "e2e", status: "passed" },
      { id: "quick-update", status: "passed" },
    ],
    startedAt: "2026-12-21T00:00:00.000Z",
    finishedAt: "2026-12-21T00:01:00.000Z",
    ...overrides,
  });

  // 3. running / tainted / failed 回执 -> exitCode 1
  writeReceiptAtomic(tmpDir, makeBaseReceipt({ status: "running", ok: false, fingerprint: null }));
  assert.equal(checkVerifyReceipt(tmpDir, {}).exitCode, 1);
  writeReceiptAtomic(tmpDir, makeBaseReceipt({ status: "tainted", ok: false, tainted: true, taintedPaths: ["a.rs"] }));
  assert.equal(checkVerifyReceipt(tmpDir, {}).exitCode, 1);

  // 4. 等级不足（affected < 默认要求的 finish）-> exitCode 1；显式要求 --affected 则通过
  writeReceiptAtomic(tmpDir, makeBaseReceipt({ level: "affected" }));
  assert.equal(checkVerifyReceipt(tmpDir, {}).exitCode, 1);
  assert.equal(checkVerifyReceipt(tmpDir, { affected: true }).exitCode, 0);

  // 5. finish 级拒绝 forceUsed、e2eApiOnly、缺少必跑 e2e 步骤、以及未授权的 noUpdate
  writeReceiptAtomic(tmpDir, makeBaseReceipt({ forceUsed: true }));
  assert.equal(checkVerifyReceipt(tmpDir, { finish: true }).exitCode, 1);

  writeReceiptAtomic(tmpDir, makeBaseReceipt({ e2eApiOnly: true }));
  assert.equal(checkVerifyReceipt(tmpDir, { finish: true }).exitCode, 1);

  writeReceiptAtomic(tmpDir, makeBaseReceipt({ steps: [{ id: "root-test", status: "passed" }] }));
  assert.equal(checkVerifyReceipt(tmpDir, { finish: true }).exitCode, 1);

  writeReceiptAtomic(tmpDir, makeBaseReceipt({
    noUpdate: true,
    quickUpdateMode: "skipped",
    steps: [
      { id: "root-test", status: "passed" },
      { id: "e2e", status: "passed" },
    ],
  }));
  assert.equal(checkVerifyReceipt(tmpDir, { finish: true }).exitCode, 1);
  assert.equal(checkVerifyReceipt(tmpDir, { finish: true }).status, "MISSING_QUICK_UPDATE");
  assert.equal(checkVerifyReceipt(tmpDir, { finish: true, noUpdate: true }).exitCode, 0);

  // 6. 完整合规的 finish 回执 -> PASS (exitCode 0)，但对 --full 仍等级不足 (exitCode 1)
  writeReceiptAtomic(tmpDir, makeBaseReceipt());
  const passRes = checkVerifyReceipt(tmpDir, {});
  assert.equal(passRes.exitCode, 0);
  assert.equal(passRes.status, "PASS");
  assert.equal(checkVerifyReceipt(tmpDir, { full: true }).exitCode, 1);

  // 7. full 回执既可满足 --full --e2e，也可向下满足 --finish
  writeReceiptAtomic(tmpDir, makeBaseReceipt({ level: "full" }));
  assert.equal(checkVerifyReceipt(tmpDir, { full: true, e2e: true }).exitCode, 0);
  assert.equal(checkVerifyReceipt(tmpDir, { finish: true }).exitCode, 0);

  // 8. 验证后工作区被改动 -> STALE (exitCode 1)；恢复原状后重新 PASS
  writeFileSync(join(tmpDir, "crates", "laser-core", "src", "lib.rs"), "pub fn sneaky_edit() {}\n", "utf8");
  const staleRes = checkVerifyReceipt(tmpDir, { finish: true });
  assert.equal(staleRes.exitCode, 1);
  assert.equal(staleRes.status, "STALE");
  assert.match(staleRes.message, /STALE/);

  writeFileSync(join(tmpDir, "crates", "laser-core", "src", "lib.rs"), "pub fn updated() {}\n", "utf8");
  assert.equal(checkVerifyReceipt(tmpDir, { finish: true }).exitCode, 0);
});

test("verify.mjs 通过软链路径直接执行 CLI 时能正常触发 main()", (t) => {
  if (process.platform === "win32") return;
  const tmpDir = mkdtempSync(join(os.tmpdir(), "moss-verify-cli-"));
  t.after(() => rmSync(tmpDir, { recursive: true, force: true }));
  const linkScript = join(tmpDir, "verify-link.mjs");
  symlinkSync(join(REPO_ROOT, "scripts", "verify.mjs"), linkScript);

  const helpRes = spawnSync(process.execPath, [linkScript, "--help"], { encoding: "utf8" });
  assert.equal(helpRes.status, 0);
  assert.match(helpRes.stdout, /--check-receipt/);

  const badArgRes = spawnSync(process.execPath, [linkScript, "--update", "--no-update"], { encoding: "utf8" });
  assert.equal(badArgRes.status, 2);
});

function finishReceiptFor(dir, snap, overrides = {}) {
  return {
    schemaVersion: 1,
    runId: "test-run-r1",
    status: "passed",
    ok: true,
    tainted: false,
    taintedPaths: [],
    level: "finish",
    headOid: snap.headOid,
    worktreePath: dir,
    isWorktree: false,
    quickUpdateMode: "install",
    noUpdate: false,
    forceUsed: false,
    e2eApiOnly: false,
    browserIncluded: false,
    e2eIncluded: true,
    changedSource: "working-tree",
    changedFiles: [],
    fingerprint: snap.fingerprint,
    steps: [
      { id: "root-test", status: "passed" },
      { id: "e2e", status: "passed" },
      { id: "quick-update", status: "passed" },
    ],
    startedAt: "2026-12-21T00:00:00.000Z",
    finishedAt: "2026-12-21T00:01:00.000Z",
    ...overrides,
  };
}

test("回执指纹只看磁盘现存条目：验证后本地 git commit 仍 PASS，删文件报 STALE，git add -p 部分暂存报 PARTIAL_STAGE", (t) => {
  const tmpDir = mkdtempSync(join(os.tmpdir(), "moss-receipt-commit-"));
  t.after(() => rmSync(tmpDir, { recursive: true, force: true }));
  initTempGitRepo(tmpDir);
  const src = join(tmpDir, "crates", "laser-core", "src");
  mkdirSync(src, { recursive: true });
  writeFileSync(join(src, "lib.rs"), "pub fn a() {}\n", "utf8");
  writeFileSync(join(src, "old.rs"), "pub fn old() {}\n", "utf8");
  execFileSync("git", ["add", "."], { cwd: tmpDir, stdio: "ignore" });
  execFileSync("git", ["commit", "-m", "feat: 初始代码"], { cwd: tmpDir, stdio: "ignore" });

  // 改动：修改、新增未跟踪、磁盘删除（都不暂存，避免混合态），均命中 E2E 与快更触发路径
  writeFileSync(join(src, "lib.rs"), "pub fn b() {}\n", "utf8");
  writeFileSync(join(src, "new.rs"), "pub fn new() {}\n", "utf8");
  unlinkSync(join(src, "old.rs"));
  const snap = computeWorktreeFingerprint(tmpDir);
  assert.equal(snap.entries["crates/laser-core/src/old.rs"], "D", "entries 仍保留 D 供运行中途删文件检测");
  writeReceiptAtomic(tmpDir, finishReceiptFor(tmpDir, snap));
  assert.equal(checkVerifyReceipt(tmpDir, { finish: true }).status, "PASS");

  // 1. 验证后本地提交：HEAD 推进、D 条目消失，但磁盘内容不变 -> 指纹恒等、仍 PASS
  execFileSync("git", ["add", "-A"], { cwd: tmpDir, stdio: "ignore" });
  execFileSync("git", ["commit", "-m", "feat: 提交已验证改动"], { cwd: tmpDir, stdio: "ignore" });
  const afterCommit = computeWorktreeFingerprint(tmpDir);
  assert.notEqual(afterCommit.headOid, snap.headOid);
  assert.equal(afterCommit.fingerprint, snap.fingerprint);
  const committedRes = checkVerifyReceipt(tmpDir, { finish: true });
  assert.equal(committedRes.status, "PASS", committedRes.message);

  // 2. 提交后再删文件 -> STALE
  unlinkSync(join(src, "new.rs"));
  const staleRes = checkVerifyReceipt(tmpDir, { finish: true });
  assert.equal(staleRes.status, "STALE");
  assert.equal(staleRes.exitCode, 1);
  writeFileSync(join(src, "new.rs"), "pub fn new() {}\n", "utf8");
  assert.equal(checkVerifyReceipt(tmpDir, { finish: true }).status, "PASS");

  // 3. 部分暂存：同一文件既有已暂存又有未暂存改动；即便回执指纹与当前磁盘一致也必须拒绝
  writeFileSync(join(src, "lib.rs"), "pub fn c() {}\n", "utf8");
  execFileSync("git", ["add", "crates/laser-core/src/lib.rs"], { cwd: tmpDir, stdio: "ignore" });
  writeFileSync(join(src, "lib.rs"), "pub fn d() {}\n", "utf8");
  assert.match(findUnverifiedTreeMismatch(tmpDir, computeWorktreeFingerprint(tmpDir).headOid), /暂存区与工作区不一致/);
  writeReceiptAtomic(tmpDir, finishReceiptFor(tmpDir, computeWorktreeFingerprint(tmpDir)));
  const partialRes = checkVerifyReceipt(tmpDir, { finish: true });
  assert.equal(partialRes.status, "PARTIAL_STAGE");
  assert.equal(partialRes.exitCode, 1);

  // 全量暂存后不再是混合态
  execFileSync("git", ["add", "crates/laser-core/src/lib.rs"], { cwd: tmpDir, stdio: "ignore" });
  assert.equal(findUnverifiedTreeMismatch(tmpDir, computeWorktreeFingerprint(tmpDir).headOid), null);
  assert.equal(checkVerifyReceipt(tmpDir, { finish: true }).status, "PASS");
});

test("PARTIAL_STAGE 按整棵树判断：只暂存或只提交一部分文件、拆块提交、git rm --cached 均拒绝，全量暂存或全量提交仍 PASS", (t) => {
  const tmpDir = mkdtempSync(join(os.tmpdir(), "moss-receipt-tree-"));
  t.after(() => rmSync(tmpDir, { recursive: true, force: true }));
  initTempGitRepo(tmpDir);
  const git = (...args) => execFileSync("git", args, { cwd: tmpDir, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
  const src = join(tmpDir, "crates", "laser-core", "src");
  const fRel = "crates/laser-core/src/f.rs";
  const gRel = "crates/laser-core/src/g.rs";
  const lines = (first, last) => [first, ...Array.from({ length: 8 }, (_, i) => `// line ${i + 2}`), last, ""].join("\n");
  mkdirSync(src, { recursive: true });
  writeFileSync(join(tmpDir, fRel), lines("// f1", "// f10"), "utf8");
  writeFileSync(join(tmpDir, gRel), "pub fn g() {}\n", "utf8");
  git("add", ".");
  git("commit", "-m", "feat: 初始代码");
  const base = git("rev-parse", "HEAD").trim();

  // f 首尾两处改动（两个 hunk），g 也改；回执基于这份工作区
  writeFileSync(join(tmpDir, fRel), lines("// F1 changed", "// F10 changed"), "utf8");
  writeFileSync(join(tmpDir, gRel), "pub fn g_changed() {}\n", "utf8");
  const snap = computeWorktreeFingerprint(tmpDir);
  writeReceiptAtomic(tmpDir, finishReceiptFor(tmpDir, snap));
  const check = () => checkVerifyReceipt(tmpDir, { finish: true });
  // 回到「HEAD=base、无暂存、f/g 都改过」，磁盘内容始终不动
  const resetToBase = () => git("reset", "-q", base);
  assert.equal(check().status, "PASS");

  // ① 只暂存 f，g 未暂存
  git("add", fRel);
  assert.equal(check().status, "PARTIAL_STAGE");
  resetToBase();

  // ② 提交 f，g 留在工作区：磁盘未变（不是 STALE），但 HEAD 树是 f 新 g 旧的未验证组合
  git("add", fRel);
  git("commit", "-m", "feat: 只提交 f");
  const committedPart = check();
  assert.equal(committedPart.status, "PARTIAL_STAGE");
  assert.match(committedPart.message, /提交只覆盖了部分已验证改动，HEAD 树与验证内容不一致/);
  assert.match(committedPart.message, /g\.rs/);
  resetToBase();

  // ③ 同一文件拆块提交：只把 f 的第一个 hunk 用 git apply --cached 放进暂存区并提交，g 也一起全量提交
  const patch = git("diff", "-U0", "--", fRel);
  const hunkStarts = patch.split("\n").flatMap((l, i) => (l.startsWith("@@") ? [i] : []));
  assert.equal(hunkStarts.length, 2, "f 应有两个独立 hunk");
  const firstHunk = `${patch.split("\n").slice(0, hunkStarts[1]).join("\n")}\n`;
  writeFileSync(join(tmpDir, "target-first-hunk.patch"), firstHunk, "utf8");
  execFileSync("git", ["apply", "--cached", "--unidiff-zero", "target-first-hunk.patch"], { cwd: tmpDir, stdio: "ignore" });
  rmSync(join(tmpDir, "target-first-hunk.patch"));
  git("add", gRel);
  git("commit", "-m", "feat: 拆块提交");
  const committedF = git("show", `HEAD:${fRel}`);
  assert.match(committedF, /F1 changed/);
  assert.doesNotMatch(committedF, /F10 changed/, "HEAD 里的 f 只含第一个 hunk");
  assert.equal(check().status, "PARTIAL_STAGE");
  resetToBase();

  // ④ git rm --cached：g 从索引删除但仍在磁盘（变成未跟踪）
  git("rm", "-q", "--cached", gRel);
  assert.equal(check().status, "PARTIAL_STAGE");
  resetToBase();

  // ⑥ 全量 git add -A 但未提交：暂存区就是验证过的树
  git("add", "-A");
  assert.equal(check().status, "PASS");

  // ⑤ 全量提交且工作区干净：HEAD 已推进但其树就是验证过的树
  git("commit", "-m", "feat: 全量提交");
  assert.equal(git("status", "--porcelain"), "");
  assert.notEqual(git("rev-parse", "HEAD").trim(), base);
  assert.equal(check().status, "PASS");
});

test("改桌面运行时代码后只跑 --full（未跑快更）的回执被 --check-receipt --finish 拒绝", (t) => {
  const tmpDir = mkdtempSync(join(os.tmpdir(), "moss-receipt-full-"));
  t.after(() => rmSync(tmpDir, { recursive: true, force: true }));
  initTempGitRepo(tmpDir);
  const src = join(tmpDir, "crates", "laser-core", "src");
  mkdirSync(src, { recursive: true });
  writeFileSync(join(src, "lib.rs"), "pub fn a() {}\n", "utf8");
  execFileSync("git", ["add", "."], { cwd: tmpDir, stdio: "ignore" });
  execFileSync("git", ["commit", "-m", "feat: 初始代码"], { cwd: tmpDir, stdio: "ignore" });
  writeFileSync(join(src, "lib.rs"), "pub fn b() {}\n", "utf8");
  const snap = computeWorktreeFingerprint(tmpDir);
  const fullSteps = [
    { id: "root-test", status: "passed" },
    { id: "frontend-browser", status: "passed" },
    { id: "e2e", status: "passed" },
  ];

  writeReceiptAtomic(tmpDir, finishReceiptFor(tmpDir, snap, { level: "full", noUpdate: false, quickUpdateMode: "not-needed", steps: fullSteps }));
  const res = checkVerifyReceipt(tmpDir, { finish: true });
  assert.equal(res.status, "MISSING_QUICK_UPDATE");
  assert.equal(res.exitCode, 1);
  assert.equal(checkVerifyReceipt(tmpDir, {}).status, "MISSING_QUICK_UPDATE", "默认要求 finish 时同样拒绝");
  assert.equal(checkVerifyReceipt(tmpDir, { full: true, e2e: true }).status, "PASS", "--full 门禁本身不要求快更");
  assert.equal(checkVerifyReceipt(tmpDir, { finish: true, noUpdate: true }).status, "PASS", "显式 --no-update 时跳过快更校验");

  // 平台没有快更脚本时如实放行
  writeReceiptAtomic(tmpDir, finishReceiptFor(tmpDir, snap, { level: "full", quickUpdateMode: "unsupported-platform", steps: fullSteps }));
  assert.equal(checkVerifyReceipt(tmpDir, { finish: true }).status, "PASS");

  // 快更步骤存在但失败不算
  writeReceiptAtomic(tmpDir, finishReceiptFor(tmpDir, snap, { steps: [...fullSteps, { id: "quick-update", status: "failed" }] }));
  assert.equal(checkVerifyReceipt(tmpDir, { finish: true }).status, "MISSING_QUICK_UPDATE");
});

test(".verify.lock 原子发布完整 JSON、不留临时文件，新近未就绪锁不被误删，超期损坏锁可回收，硬链接不可用时回退 wx", (t) => {
  const tmpDir = mkdtempSync(join(os.tmpdir(), "moss-verify-lock-r1-"));
  t.after(() => rmSync(tmpDir, { recursive: true, force: true }));
  const lockPath = join(tmpDir, LOCK_REL_PATH);
  const lockDir = join(tmpDir, "target");
  const leftovers = () => readdirSync(lockDir).filter((n) => n.startsWith(".verify.lock."));

  // 1. 正常发布：锁一出现就是完整 JSON，临时文件已删
  const first = acquireVerifyLock(tmpDir, { pid: 6001, argv: ["--finish"], killFn: () => true });
  assert.equal(first.ok, true);
  assert.deepEqual(JSON.parse(readFileSync(lockPath, "utf8")).argv, ["--finish"]);
  assert.deepEqual(leftovers(), []);
  first.release();
  assert.equal(existsSync(lockPath), false);

  // 2. 空文件（对方刚 wx 建锁还没写完）且在宽限期内：拒绝，且绝不删除
  writeFileSync(lockPath, "", "utf8");
  const fresh = acquireVerifyLock(tmpDir, { pid: 6002, killFn: () => true });
  assert.equal(fresh.ok, false);
  assert.equal(fresh.initializing, true);
  assert.equal(existsSync(lockPath), true);
  assert.equal(readFileSync(lockPath, "utf8"), "");

  // 3. 同一个空文件超过宽限期仍未写完：视为崩溃残留，回收后成功加锁
  const old = new Date(Date.now() - LOCK_INIT_GRACE_MS - 1000);
  utimesSync(lockPath, old, old);
  const reclaimed = acquireVerifyLock(tmpDir, { pid: 6003, killFn: () => true });
  assert.equal(reclaimed.ok, true);
  assert.equal(JSON.parse(readFileSync(lockPath, "utf8")).pid, 6003);
  assert.deepEqual(leftovers(), [], "回收用的 stale 临时文件也要删干净");
  reclaimed.release();

  // 4. 文件系统不支持硬链接（EXDEV）时回退 wx，仍写入完整 JSON 且不留临时文件
  const exdev = () => {
    const err = new Error("cross-device link");
    err.code = "EXDEV";
    throw err;
  };
  const fallback = acquireVerifyLock(tmpDir, { pid: 6004, argv: ["--quick"], killFn: () => true, linkFn: exdev });
  assert.equal(fallback.ok, true);
  assert.equal(JSON.parse(readFileSync(lockPath, "utf8")).pid, 6004);
  assert.deepEqual(leftovers(), []);

  // 5. 其他人替换了锁文件（inode 变化）后，旧持有者 release 不得删除新锁
  rmSync(lockPath);
  writeFileSync(lockPath, `${JSON.stringify({ pid: 6004, startedAt: "x", argv: [] })}\n`, "utf8");
  fallback.release();
  assert.equal(existsSync(lockPath), true, "inode 不一致时不删除");
});

test("planVerification 脚本单测占位清单与 resolveStep 实际展开一致，包含新增门禁与 worktree-setup 单测", () => {
  const planned = planVerification([]).find((s) => s.id === "scripts-tests");
  assert.ok(planned.args.includes("scripts/tests/file-size.test.mjs"));
  assert.ok(planned.args.includes("scripts/tests/frontend-layers.test.mjs"));
  assert.ok(planned.args.includes("scripts/tests/worktree-setup.test.mjs"));
  const resolved = resolveStep(planned, REPO_ROOT);
  for (const file of planned.args.slice(1)) {
    assert.ok(resolved.args.includes(file), `${file} 必须真实存在于 scripts/tests/`);
  }
  assert.ok(existsSync(join(REPO_ROOT, "scripts", "tests", "file-size.test.mjs")));
  assert.ok(existsSync(join(REPO_ROOT, "scripts", "tests", "frontend-layers.test.mjs")));
  assert.ok(existsSync(join(REPO_ROOT, "scripts", "tests", "worktree-setup.test.mjs")));
  assert.ok(statSync(join(REPO_ROOT, "scripts", "tests", "worktree-setup.test.mjs")).isFile());
});

test("改动桌面端 Rust 测试 include_str! 读取的 5 个前端文件时触发根工作区 Rust 检查与 moss-desktop 测试，其余前端文件不误触发", () => {
  const included = [
    "frontend/src/shared/alerts/alertsState.js",
    "frontend/src/features/voice/PrivacyPages.jsx",
    "frontend/src/features/voice/ExtensionPages.jsx",
    "frontend/src/features/voice/DisplayPages.jsx",
    "frontend/src/pages/VoicePage.jsx",
  ];
  assert.deepEqual([...DESKTOP_INCLUDED_FRONTEND_FILES].sort(), [...included].sort());

  for (const file of included) {
    assert.ok(existsSync(join(REPO_ROOT, file)), `${file} 必须真实存在`);
    const fullIds = planVerification([file]).map((s) => s.id);
    assert.ok(fullIds.includes("root-fmt"), `${file} 应触发 root-fmt`);
    assert.ok(fullIds.includes("root-clippy"), `${file} 应触发 root-clippy`);
    assert.ok(fullIds.includes("root-test"), `${file} 应触发 root-test`);
    assert.ok(fullIds.includes("frontend-test"), `${file} 仍应触发 frontend-test`);

    const affectedSteps = planVerification([file], { affected: true, crates: CRATES });
    assert.deepEqual(
      affectedSteps.find((s) => s.id === "root-clippy")?.args,
      ["clippy", "-p", "moss-desktop", "--all-targets", "--", "-D", "warnings"],
    );
    assert.deepEqual(
      affectedSteps.find((s) => s.id === "root-test")?.args,
      ["test", "-p", "moss-desktop"],
    );
    // crates 清单不含 moss-desktop 时 fail-closed 退回全工作区
    assert.equal(affectedCrates([file], [{ dir: "crates/laser-core", name: "laser-core" }]), null);
  }

  for (const ordinary of [
    "frontend/src/pages/HomePage.jsx",
    "frontend/src/features/voice/VoiceTabBar.jsx",
    "frontend/src/shared/alerts/alertSignals.js",
  ]) {
    const ids = planVerification([ordinary]).map((s) => s.id);
    assert.ok(!ids.includes("root-fmt"), `${ordinary} 不应触发 root-fmt`);
    assert.ok(!ids.includes("root-clippy"), `${ordinary} 不应触发 root-clippy`);
    assert.ok(!ids.includes("root-test"), `${ordinary} 不应触发 root-test`);
    assert.deepEqual(affectedCrates([ordinary], CRATES), []);
  }
});

test("纯 --quick 跳过 scripts-tests，保留静态门禁、格式检查与 lint；其他级别均保留 scripts-tests", () => {
  const staticGates = [
    "check-crate-layers",
    "check-protocol-catalog",
    "check-file-size",
    "check-frontend-layers",
    "check-repo-hygiene",
  ];
  const quickIds = planVerification(
    ["crates/laser-core/src/lib.rs", "apps/moss-voice-local/src/main.rs", "frontend/src/main.jsx"],
    { quick: true, fmtWrite: true },
  ).map((s) => s.id);
  for (const gate of staticGates) {
    assert.ok(quickIds.includes(gate), `--quick 必须保留静态门禁 ${gate}`);
  }
  assert.ok(quickIds.includes("rustfmt-write"));
  assert.ok(quickIds.includes("root-clippy"));
  assert.ok(quickIds.includes("helper-clippy"));
  assert.ok(quickIds.includes("frontend-lint"));
  assert.ok(!quickIds.includes("scripts-tests"), "纯 --quick 不得跑 scripts-tests");
  assert.ok(!quickIds.includes("root-test"));
  assert.ok(!quickIds.includes("helper-test"));
  assert.ok(!quickIds.includes("frontend-test"));
  assert.ok(!quickIds.includes("frontend-build"));

  for (const modeOpts of [
    {},
    { affected: true, crates: CRATES },
    { finish: true },
    { full: true },
    { browser: true },
    { e2e: true },
  ]) {
    const ids = planVerification(["crates/laser-core/src/lib.rs"], modeOpts).map((s) => s.id);
    assert.ok(ids.includes("scripts-tests"), `${JSON.stringify(modeOpts)} 必须包含 scripts-tests`);
  }
});

test("--quick 可与格式化同用，混用其他级别时按更完整的验证执行和校验回执", () => {
  const compat = parseArgs(["--quick", "--fmt-write", "--dry-run", "--serial", "--force", "--no-update"]);
  assert.equal(compat.quick, true);
  assert.equal(compat.fmtWrite, true);
  assert.equal(compat.noUpdate, true);
  assert.equal(parseArgs(["--check-receipt", "--quick"]).quick, true);

  for (const conflict of ["--finish", "--affected", "--full", "--browser", "--e2e", "--update"]) {
    assert.deepEqual(parseArgs(["--quick", conflict]), parseArgs([conflict]));
    assert.deepEqual(parseArgs(["--check-receipt", "--quick", conflict]), parseArgs(["--check-receipt", conflict]));
  }

  // 编程调用 planVerification 混传 quick 时，决不绕过更高模式的单测/构建/浏览器/E2E
  for (const mixed of [
    { quick: true, affected: true, crates: CRATES },
    { quick: true, finish: true },
    { quick: true, full: true },
    { quick: true, browser: true },
    { quick: true, e2e: true },
  ]) {
    const ids = planVerification(["crates/laser-core/src/lib.rs", "frontend/src/main.jsx"], mixed).map((s) => s.id);
    assert.ok(ids.includes("scripts-tests"), `混传 ${JSON.stringify(mixed)} 不得跳过 scripts-tests`);
    assert.ok(ids.includes("root-test"), `混传 ${JSON.stringify(mixed)} 不得跳过 root-test`);
    assert.ok(ids.includes("frontend-test"), `混传 ${JSON.stringify(mixed)} 不得跳过 frontend-test`);
  }

});

test("quick 回执只能满足显式 --check-receipt --quick", (t) => {
  const tmpDir = mkdtempSync(join(os.tmpdir(), "moss-receipt-quick-"));
  t.after(() => rmSync(tmpDir, { recursive: true, force: true }));
  initTempGitRepo(tmpDir);
  writeFileSync(join(tmpDir, "README.md"), "ok\n", "utf8");
  execFileSync("git", ["add", "."], { cwd: tmpDir, stdio: "ignore" });
  execFileSync("git", ["commit", "-m", "chore: init"], { cwd: tmpDir, stdio: "ignore" });
  const snap = computeWorktreeFingerprint(tmpDir);
  writeReceiptAtomic(tmpDir, finishReceiptFor(tmpDir, snap, {
    level: "quick",
    quickUpdateMode: "not-needed",
    e2eIncluded: false,
    steps: [{ id: "check-repo-hygiene", status: "passed" }],
  }));
  assert.equal(checkVerifyReceipt(tmpDir, { quick: true }).status, "PASS");
  for (const req of [
    {},
    { affected: true },
    { finish: true },
    { full: true },
    { browser: true },
    { e2e: true },
    { quick: true, affected: true },
    { quick: true, finish: true },
    { quick: true, full: true },
    { quick: true, browser: true },
    { quick: true, e2e: true },
  ]) {
    const res = checkVerifyReceipt(tmpDir, req);
    assert.equal(res.ok, false, `quick 回执不得通过 ${JSON.stringify(req)}`);
    assert.equal(res.status, "INSUFFICIENT_LEVEL");
  }

});

test("verify 调起浏览器测试时不覆盖用户指定的并发数", () => {
  const browserStep = planVerification([], { browser: true }).find((s) => s.id === "frontend-browser");
  assert.deepEqual(browserStep.args, ["scripts/test-frontend-browser.mjs"]);
  assert.deepEqual(browserStep.env, { MOSS_VERIFY_BROWSER: "1" });
});
