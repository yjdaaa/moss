// CI 路径分流分类器回归测试（scripts/ci-changes.mjs）。
import test from "node:test";
import assert from "node:assert/strict";
import { classifyChangedFiles } from "../ci-changes.mjs";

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
    classifyChangedFiles(["scripts/check-file-size.mjs", "scripts/tests/release-gates.test.mjs", "scripts/build-macos-installer.sh"]),
    { browser: false, rust: false, windows_e2e: false, android: false, docs_only: false },
  );
});
