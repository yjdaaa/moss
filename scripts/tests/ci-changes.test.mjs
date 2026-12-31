// CI 路径分流分类器回归测试（scripts/ci-changes.mjs）。
import test from "node:test";
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { classifyChangedFiles, rustTestFilter } from "../ci-changes.mjs";

test("空改动或未知顶层配置一律 fail-closed 触发全量 CI", () => {
  const all = { browser: true, rust: true, windows_e2e: true, android: true, docs_only: false };
  assert.deepEqual(classifyChangedFiles([]), all);
  assert.deepEqual(classifyChangedFiles(null), all);
  assert.deepEqual(classifyChangedFiles(["unknown-root-config.toml"]), all);
  assert.deepEqual(classifyChangedFiles([".github/workflows/ci.yml"]), all);
  assert.deepEqual(classifyChangedFiles(["Cargo.toml"]), all);
  assert.deepEqual(classifyChangedFiles(["Cargo.lock"]), all);
  assert.deepEqual(classifyChangedFiles([".config/nextest.toml"]), all);
  assert.deepEqual(classifyChangedFiles(["scripts/ci-changes.mjs"]), all);
});

test("推送按最近一次通过的提交累计选测：变红后只改别处也会重跑，查不到或不是祖先时跑全量", async (t) => {
  const repo = mkdtempSync(join(tmpdir(), "moss-ci-changes-"));
  t.after(() => rmSync(repo, { recursive: true, force: true }));
  const git = (...args) => {
    const result = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "core.hooksPath=/dev/null", ...args], { cwd: repo, encoding: "utf8" });
    assert.equal(result.status, 0, result.stderr);
    return result.stdout.trim();
  };
  const commit = (file) => {
    mkdirSync(dirname(join(repo, file)), { recursive: true });
    writeFileSync(join(repo, file), file);
    git("add", "-A");
    git("commit", "-qm", file);
    return git("rev-parse", "HEAD");
  };
  git("init", "-q", "-b", "main");
  const green = commit("README.md");
  const red = commit("frontend/src/App.jsx");
  const head = commit("docs/guide.md");

  const classify = async (status, sha, headSha = head) => {
    const server = createServer((_, res) => {
      res.writeHead(status);
      res.end(JSON.stringify({ workflow_runs: sha ? [{ head_sha: sha }] : [] }));
    });
    await new Promise((done) => server.listen(0, "127.0.0.1", done));
    const child = spawn(process.execPath, [fileURLToPath(new URL("../ci-changes.mjs", import.meta.url))], {
      cwd: repo,
      env: { ...process.env, GITHUB_EVENT_NAME: "push", GITHUB_HEAD_SHA: headSha, GITHUB_REPOSITORY: "owner/moss",
        GITHUB_API_URL: `http://127.0.0.1:${server.address().port}`, GH_TOKEN: "test", GITHUB_OUTPUT: "" },
    });
    let out = "";
    child.stdout.on("data", (chunk) => { out += chunk; });
    await new Promise((done) => child.on("close", done));
    server.close();
    const { browser, android, docs_only: docsOnly } = JSON.parse(out.slice(out.indexOf("{")));
    return { browser, android, docsOnly };
  };
  const all = { browser: true, android: true, docsOnly: false };
  const [afterRed, afterGreen, none, broken, older] = await Promise.all([
    classify(200, green), classify(200, red), classify(200, ""), classify(500, green), classify(200, head, red),
  ]);
  assert.deepEqual(afterRed, { browser: true, android: false, docsOnly: false }, "上次变红的前端改动要一起重跑");
  assert.deepEqual(afterGreen, { browser: false, android: false, docsOnly: true });
  for (const result of [none, broken, older]) assert.deepEqual(result, all);
});

test("独立测试文件只触发所属检查，混合改动取并集，未知文件仍全跑", () => {
  const unit = "frontend/tests/designTokens.test.mjs";
  const rust = "crates/moss-voice-server/src/tests/chat/follow.rs";
  const base = { browser: false, rust: false, windows_e2e: false, android: false, docs_only: false };
  assert.deepEqual(classifyChangedFiles([unit]), base);
  for (const file of [rust, "crates/laser-api/src/tests.rs", "crates/moss-home/src/tests.rs",
    "crates/laser-mcp/src/tests.rs", "crates/moss-lan-camera/src/tests.rs"]) {
    assert.deepEqual(classifyChangedFiles([file, unit]), { ...base, rust: true });
  }
  assert.deepEqual(classifyChangedFiles([unit, "frontend/tests/_appFixture.mjs"]), { ...base, browser: true });
  assert.deepEqual(classifyChangedFiles([rust, "frontend/tests/e2e/api.test.mjs"]),
    { ...base, rust: true, browser: true, windows_e2e: true });
  for (const file of ["crates/new/src/tests.rs", "crates/laser-api/src/tests.json",
    "crates/moss-voice-server/src/speaker_enrollment.rs"]) {
    assert.deepEqual(classifyChangedFiles([file, rust]), { ...base, rust: true, windows_e2e: true, android: true });
  }
  assert.deepEqual(classifyChangedFiles([unit, rust, "unknown"]), classifyChangedFiles([]));
});

test("纯文档与规则改动跳过重型浏览器、Rust 与 Android 任务", () => {
  assert.deepEqual(
    classifyChangedFiles(["docs/README.md", "CHANGELOG.md", "AGENTS.md", "README.md", "THIRD_PARTY_NOTICES.md"]),
    { browser: false, rust: false, windows_e2e: false, android: false, docs_only: true },
  );
});

test("纯前端界面源码改动触发浏览器分片与 Windows UI E2E，跳过 Rust 单元测试与 Android 编译", () => {
  assert.deepEqual(
    classifyChangedFiles(["frontend/src/app/AppShell.jsx"]),
    { browser: true, rust: false, windows_e2e: true, android: false, docs_only: false },
  );
  assert.deepEqual(
    classifyChangedFiles(["frontend/public/theme-boot.js"]),
    { browser: true, rust: false, windows_e2e: true, android: false, docs_only: false },
  );
  // 被 moss-desktop 单元测试 include_str! 静态引用的前端契约文件须同时触发 Rust 单测
  for (const coupled of [
    "frontend/src/features/voice/PrivacyPages.jsx",
    "frontend/src/features/voice/ExtensionPages.jsx",
    "frontend/src/features/voice/DisplayPages.jsx",
    "frontend/src/pages/VoicePage.jsx",
    "frontend/src/shared/alerts/alertsState.js",
  ]) {
    assert.deepEqual(
      classifyChangedFiles([coupled]),
      { browser: true, rust: true, windows_e2e: true, android: false, docs_only: false },
      `${coupled} 须触发 Rust 测试`,
    );
  }
  // 仅改浏览器测试本身无需触发 Windows E2E 或 Rust/Android
  assert.deepEqual(
    classifyChangedFiles(["frontend/tests/twin-sheet.browser.mjs", "scripts/test-frontend-browser.mjs"]),
    { browser: true, rust: false, windows_e2e: false, android: false, docs_only: false },
  );
});

test("后端与桌面 Rust 改动触发三端 Rust/E2E/Android，纯辅助程序不触发 Android", () => {
  assert.deepEqual(
    classifyChangedFiles(["crates/laser-api/src/send.rs"]),
    { browser: false, rust: true, windows_e2e: true, android: true, docs_only: false },
  );
  assert.deepEqual(
    classifyChangedFiles(["apps/moss-voice-local/src/main.rs"]),
    { browser: false, rust: true, windows_e2e: true, android: false, docs_only: false },
  );
  assert.deepEqual(
    classifyChangedFiles(["scripts/test_e2e.mjs"]),
    { browser: false, rust: true, windows_e2e: true, android: true, docs_only: false },
  );
});

test("仅改静态检查或打包脚本时只跑始终执行的前端构建和检查", () => {
  assert.deepEqual(
    classifyChangedFiles(["scripts/check-file-size.mjs", "scripts/tests/release-gates.test.mjs", "scripts/build-macos-installer.sh",
      "scripts/release-prebuilt.mjs", "scripts/publish-release.mjs", "scripts/sign-release-assets.sh", "scripts/bump-version.mjs"]),
    { browser: false, rust: false, windows_e2e: false, android: false, docs_only: false },
  );
});

test("仅 Rust 源码改动覆盖反向依赖、跨平台依赖和设备安全回归", () => {
  const desktop = "apps/desktop/src-tauri/src/lib.rs";
  const voice = "crates/moss-xiaozhi-display/src/lib.rs";
  const filter = rustTestFilter([voice, "README.md"]);
  for (const name of ["moss-xiaozhi-display", "moss-voice-server", "moss-voice-host", "moss-desktop", "laser-device"]) {
    assert.ok(filter.includes(`package(=${name})`), filter);
  }
  assert.ok(!filter.includes("laser-core"));
  assert.equal(rustTestFilter([desktop]), "package(=laser-device) | package(=moss-desktop)");
  const mixed = rustTestFilter([voice, "crates/laser-core/src/font.rs"]);
  for (const name of ["moss-voice-server", "laser-core", "laser-api", "laser-mcp", "laser-device"]) {
    assert.ok(mixed.includes(`package(=${name})`), mixed);
  }
  // 保底执行设备测试不等于设备源码改动。只有后者才沿依赖选中 laser-tools。
  assert.ok(!mixed.includes("package(=laser-tools)"), mixed);
  const device = rustTestFilter([voice, "crates/laser-device/src/lib.rs"]);
  assert.ok(device.includes("package(=laser-tools)"), device);
});

test("手动、未知包、独立工作区、清单或混合改动保持全量", () => {
  const rust = "crates/laser-api/src/lib.rs";
  for (const files of [null, [], ["crates/unknown/src/main.rs"], ["apps/moss-voice-local/src/main.rs"],
    [rust, "Cargo.lock"], [rust, "frontend/src/App.jsx"], [rust, "crates/laser-core/Cargo.toml"],
    [rust, "scripts/ci-changes.mjs"], [rust, "apps/desktop/src-tauri/build.rs"]]) {
    assert.equal(rustTestFilter(files), "all()");
  }
});
