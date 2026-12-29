// GitHub Actions 失败标注：转义规则、node:test 报告器与 Rust (nextest/cargo test) 包装器的真实输出。
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  formatRustTestAnnotations,
  githubErrorAnnotation,
  parseRustCliArgs,
  parseRustTestFailures,
} from "../github-annotations.mjs";

const SCRIPT_PATH = fileURLToPath(new URL("../github-annotations.mjs", import.meta.url));
const REPORTER = pathToFileURL(SCRIPT_PATH).href;

test("标注转义换行与分隔符，没有输出时用标题", () => {
  assert.equal(
    githubErrorAnnotation("frontend/tests/a.mjs", "a:b,c", "AssertionError: 50%\n  at x:1\n"),
    "::error file=frontend/tests/a.mjs,title=a%3Ab%2Cc::AssertionError: 50%25%0A  at x:1",
  );
  assert.equal(
    githubErrorAnnotation("crates/laser-api/src/lib.rs", "laser-api foo", "boom", 42),
    "::error file=crates/laser-api/src/lib.rs,line=42,title=laser-api foo::boom",
  );
  assert.ok(githubErrorAnnotation("a", "标题", "").endsWith("::标题"));
});

test("报告器只标注失败的用例，外层不重复，退出码仍为失败", () => {
  const dir = mkdtempSync(join(tmpdir(), "moss-annotations-"));
  try {
    const file = join(dir, "sample.test.mjs");
    writeFileSync(file, `import test from "node:test";
test("好的", () => {});
test("外层", async (t) => { await t.test("坏的", () => { throw new Error("第一行"); }); });
`);
    const env = { ...process.env };
    delete env.NODE_TEST_CONTEXT;
    const result = spawnSync(process.execPath, ["--test", `--test-reporter=${REPORTER}`, "--test-reporter-destination=stdout", file], { encoding: "utf8", env });
    assert.equal(result.status, 1, result.stderr);
    const lines = result.stdout.trim().split("\n");
    assert.equal(lines.length, 1, result.stdout);
    assert.match(lines[0], /^::error file=.*title=坏的::Error: 第一行/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("解析 cargo nextest 失败与超时（含 ANSI 颜色与 Windows 路径），不重复标注 Summary", () => {
  const sample = [
    "\u001b[31;1m        FAIL\u001b[0m [   5.104s] ( 655/3023) \u001b[35;1mlaser-api\u001b[0m \u001b[36mtests::origin_support\u001b[0m::\u001b[34;1mfake_resume\u001b[0m",
    "  stdout ───",
    "    test tests::origin_support::fake_resume ... FAILED",
    "  stderr ───",
    "    \u001b[31;1mthread 'tests::origin_support::fake_resume' (6836) panicked at crates\\laser-api\\src\\tests\\origin_support.rs:1775:17:\u001b[0m",
    "    未进入可续雕状态",
    "    note: run with `RUST_BACKTRACE=1`",
    "────────────",
    "     Summary [  92.601s] 658/3023 tests run: 656 passed, 2 failed",
    "        FAIL [   5.104s] ( 655/3023) laser-api tests::origin_support::fake_resume",
    "     TIMEOUT [ 120.001s] ( 656/3023) moss-voice-server tests::chat::barge::slow_hang",
  ].join("\n");

  const items = parseRustTestFailures(sample);
  assert.equal(items.length, 2);
  assert.equal(items[0].file, "crates/laser-api/src/tests/origin_support.rs");
  assert.equal(items[0].line, 1775);
  assert.equal(items[0].title, "laser-api tests::origin_support::fake_resume");
  assert.match(items[0].output, /未进入可续雕状态/);
  assert.equal(items[1].title, "moss-voice-server tests::chat::barge::slow_hang (TIMEOUT)");

  const annotations = formatRustTestAnnotations(sample);
  assert.equal(annotations.length, 2);
  assert.match(
    annotations[0],
    /^::error file=crates\/laser-api\/src\/tests\/origin_support\.rs,line=1775,title=laser-api tests%3A%3Aorigin_support%3A%3Afake_resume::/,
  );
  assert.match(annotations[1], /^::error title=moss-voice-server tests%3A%3Achat%3A%3Abarge%3A%3Aslow_hang \(TIMEOUT\)::/);
});

test("解析 cargo test 与 doctest 失败并补全 --cwd 相对路径", () => {
  const helperOutput = [
    "running 2 tests",
    "test engine::ok_case ... ok",
    "test engine::bad_case ... FAILED",
    "",
    "failures:",
    "",
    "---- engine::bad_case stdout ----",
    "thread 'engine::bad_case' panicked at src/engine.rs:88:5:",
    "assertion left == right failed",
    "",
    "failures:",
    "    engine::bad_case",
    "test result: FAILED. 1 passed; 1 failed",
  ].join("\n");

  const helperItems = parseRustTestFailures(helperOutput, { cwd: "apps/moss-voice-local" });
  assert.equal(helperItems.length, 1);
  assert.equal(helperItems[0].file, "apps/moss-voice-local/src/engine.rs");
  assert.equal(helperItems[0].line, 88);
  assert.equal(helperItems[0].title, "apps/moss-voice-local engine::bad_case");

  const docOutput = [
    "test crates/laser-core/src/lib.rs - sample_doc (line 42) ... FAILED",
    "failures:",
    "---- crates/laser-core/src/lib.rs - sample_doc (line 42) stdout ----",
    "error[E0425]: cannot find value `missing` in this scope",
    "test result: FAILED. 0 passed; 1 failed",
  ].join("\n");
  const docItems = parseRustTestFailures(docOutput);
  assert.equal(docItems.length, 1);
  assert.equal(docItems[0].file, "crates/laser-core/src/lib.rs");
  assert.equal(docItems[0].line, 42);
});

test("编译错误或未识别失败也有兜底标注，CLI 包装器保留真实退出码", () => {
  const compileOut = [
    "error: constant `CLAUDE_HELP` is never used",
    "  --> crates\\moss-agent\\src\\engine\\review_tests.rs:87:7",
    "   |",
    "87 | const CLAUDE_HELP: &str = \"...\";",
  ].join("\n");
  const compileLines = formatRustTestAnnotations(compileOut, { commandLabel: "cargo nextest", exitCode: 101 });
  assert.equal(compileLines.length, 1);
  assert.match(compileLines[0], /^::error file=crates\/moss-agent\/src\/engine\/review_tests\.rs,line=87,/);

  assert.deepEqual(parseRustCliArgs(["--rust", "--cwd", "apps/moss-voice-local", "cargo", "test"]), {
    cwd: "apps/moss-voice-local",
    command: "cargo",
    args: ["test"],
  });
  assert.deepEqual(parseRustCliArgs(["--rust", "--", "cargo", "nextest", "run"]), {
    cwd: "",
    command: "cargo",
    args: ["nextest", "run"],
  });

  // 端到端通过 CLI 运行一个模拟失败的子进程，验证透传输出、写入 ::error 且保留原退出码 100
  const fakeScript = [
    'console.error("        FAIL [   0.500s] ( 1/10) moss-desktop app_update::tests::bad_sig");',
    'console.error("  stderr ───");',
    'console.error("    thread \'app_update::tests::bad_sig\' panicked at apps/desktop/src-tauri/src/app_update.rs:1326:9:");',
    'console.error("    生成测试签名密钥失败");',
    "process.exit(100);",
  ].join("\n");
  const runFail = spawnSync(
    process.execPath,
    [SCRIPT_PATH, "--rust", process.execPath, "-e", fakeScript],
    { encoding: "utf8" },
  );
  assert.equal(runFail.status, 100);
  assert.match(
    runFail.stdout,
    /::error file=apps\/desktop\/src-tauri\/src\/app_update\.rs,line=1326,title=moss-desktop app_update%3A%3Atests%3A%3Abad_sig::/,
  );

  // 通过时不输出任何 ::error 标注
  const runOk = spawnSync(
    process.execPath,
    [SCRIPT_PATH, "--rust", process.execPath, "-e", 'console.log("all ok");'],
    { encoding: "utf8" },
  );
  assert.equal(runOk.status, 0);
  assert.doesNotMatch(runOk.stdout, /::error/);
});
