// 仓库静态规范检查测试：真实仓库零违规，规则函数覆盖正反用例。
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  CHANGELOG_ITEM_LIMIT,
  LEGACY_MODULE_AGENTS_LINE_LIMIT,
  MODULE_AGENTS_LINE_LIMIT,
  checkChangelogEntries,
  checkCommitMessage,
  checkModuleAgentDocs,
  checkPromptBudget,
  checkPs1Ascii,
  checkRepoHygiene,
  checkRustInnerAllow,
  checkRustNoEprintln,
  checkSensitiveContent,
  checkTrackedPathPolicy,
  listRequiredAgentModules,
} from "../check-repo-hygiene.mjs";

test("当前仓库通过静态规范检查", () => {
  assert.deepEqual(checkRepoHygiene(), []);
});

test("PowerShell 脚本只允许纯 ASCII", () => {
  assert.deepEqual(checkPs1Ascii("scripts/ok.ps1", "$ErrorActionPreference = 'Stop'\r\nWrite-Host 'ok'\r\n"), []);
  const bad = checkPs1Ascii("scripts/bad.ps1", "Write-Host '中文提示'\r\n");
  assert.equal(bad.length, 1);
  assert.equal(bad[0].line, 1);
});

test("禁止 Rust 源码整文件 #![allow(clippy::...)]", () => {
  const allowPrefix = "#![allow(" + "clippy::";
  assert.deepEqual(
    checkRustInnerAllow("crates/laser-core/src/lib.rs", `#[expect(clippy::too_many_arguments, reason = "ok")]\n`),
    [],
  );
  assert.deepEqual(
    checkRustInnerAllow("crates/laser-core/src/lib.rs", `// 注释里的 ${allowPrefix}foo)]\n`),
    [],
  );
  const hits = checkRustInnerAllow("crates/laser-core/src/lib.rs", `${allowPrefix}too_many_arguments)]\n`);
  assert.equal(hits.length, 1);
  assert.equal(hits[0].line, 1);

  const buildHit = checkRustInnerAllow("apps/desktop/src-tauri/build.rs", `${allowPrefix}unused_imports)]\n`);
  assert.equal(buildHit.length, 1);

  const multiLineHit = checkRustInnerAllow(
    "crates/laser-core/benches/bench.rs",
    `// ok\n${"#![allow("}\n  dead_code,\n  clippy::too_many_arguments\n)]\n`,
  );
  assert.equal(multiLineHit.length, 1);
  assert.equal(multiLineHit[0].line, 2);
});

test("禁止 crates/ 与 apps/ 生产 Rust 代码直接调用 eprintln!，放行 app_log 与测试代码", () => {
  const ep = "eprint" + "ln!";
  assert.equal(
    checkRustNoEprintln("crates/laser-api/src/lib.rs", `fn run() { ${ep}("oops"); }\n`).length,
    1,
  );
  assert.deepEqual(
    checkRustNoEprintln("crates/laser-runtime/src/app_log.rs", `fn log() { ${ep}("ok"); }\n`),
    [],
  );
  assert.deepEqual(
    checkRustNoEprintln("apps/moss-voice-local/src/main.rs", `fn main() { ${ep}("ok"); }\n`),
    [],
  );
  assert.deepEqual(
    checkRustNoEprintln("crates/laser-core/src/tests.rs", `fn t() { ${ep}("ok"); }\n`),
    [],
  );
  const withCfgTest = [
    "fn prod() {}",
    "#[cfg(test)]",
    "mod tests {",
    `    fn t() { ${ep}("ok in test"); }`,
    "}",
  ].join("\n");
  assert.deepEqual(checkRustNoEprintln("crates/laser-core/src/demo.rs", withCfgTest), []);

  // 单行 #[cfg(test)] use ...; 不得吞掉紧随其后的生产代码块
  const singleLineCfg = [
    "#[cfg(test)] use std::fmt;",
    "fn prod() {",
    `    ${ep}("must catch");`,
    "}",
  ].join("\n");
  const singleLineHits = checkRustNoEprintln("crates/laser-core/src/demo.rs", singleLineCfg);
  assert.equal(singleLineHits.length, 1);
  assert.equal(singleLineHits[0].line, 3);

  // 字符串字面量中的 http:// 不得当作行注释截断同一行后续的 eprintln!
  const urlLine = `fn prod() { let u = "http://127.0.0.1"; ${ep}("after url {u}"); }\n`;
  assert.equal(checkRustNoEprintln("crates/laser-core/src/demo.rs", urlLine).length, 1);

  // 注释里的 eprintln! 放行
  assert.deepEqual(
    checkRustNoEprintln("crates/laser-core/src/demo.rs", `fn prod() { // ${ep}("comment");\n}\n`),
    [],
  );
});

test("拒绝 .env、运行目录、私钥文件与 Python 字节码缓存被跟踪，且跳过 .pyc/.pyo/.pyd 文本扫描", () => {
  assert.deepEqual(checkTrackedPathPolicy(".env.example"), []);
  assert.deepEqual(checkTrackedPathPolicy("crates/laser-api/.env.example"), []);
  assert.equal(checkTrackedPathPolicy(".env").length, 1);
  assert.equal(checkTrackedPathPolicy(".env.local").length, 1);
  assert.equal(checkTrackedPathPolicy(".runtime/moss.db").length, 1);
  assert.equal(checkTrackedPathPolicy("certs/dev.pem").length, 1);

  assert.deepEqual(checkTrackedPathPolicy("scripts/voice-bench/chain_clips.py"), []);
  assert.equal(checkTrackedPathPolicy("scripts/voice-bench/__pycache__/chain_clips.cpython-312.pyc").length, 1);
  assert.equal(checkTrackedPathPolicy("__pycache__/mod.pyc").length, 1);
  assert.equal(checkTrackedPathPolicy("scripts/foo.pyo").length, 1);
  assert.equal(checkTrackedPathPolicy("scripts/foo.pyd").length, 1);

  const demoHome = ["", "Users", "mycustomhome"].join("/");
  assert.deepEqual(checkSensitiveContent("scripts/foo.pyc", `dir=${demoHome}`, { homeDir: demoHome }), []);
  assert.deepEqual(checkSensitiveContent("scripts/foo.pyo", `dir=${demoHome}`, { homeDir: demoHome }), []);

  const tmpRoot = mkdtempSync(join(tmpdir(), "moss-hygiene-pyc-"));
  try {
    const cacheDir = join(tmpRoot, "scripts", "__pycache__");
    mkdirSync(cacheDir, { recursive: true });
    const relPyc = "scripts/__pycache__/demo.cpython-312.pyc";
    // 写入含非法 UTF-8 字节与伪造主目录路径的二进制内容，确保仅触发路径策略而非文本扫描
    writeFileSync(
      join(tmpRoot, relPyc),
      Buffer.concat([Buffer.from([0x0d, 0x0a, 0xff, 0xfe]), Buffer.from(`dir=${demoHome}`)]),
    );
    const hits = checkRepoHygiene({ root: tmpRoot, files: [relPyc], homeDir: demoHome });
    assert.equal(hits.length, 1);
    assert.equal(hits[0].file, relPyc);
    assert.match(hits[0].reason, /Python 字节码缓存/);
  } finally {
    rmSync(tmpRoot, { recursive: true, force: true });
  }
});

test("拦截真实本机路径与凭据字符串，放行合成测试用户与 JSON Pointer", () => {
  const realMacPath = ["", "Users", "zhangsan", "repo"].join("/");
  const realWinPath = ["C:", "Users", "zhangsan", "repo"].join("\\");
  const realEscapedWinPath = ["C:", "Users", "zhangsan", "repo"].join("\\\\");
  const legacyGoldenPath = ["C:", "Users", "19454", "Desktop"].join("\\\\");
  const fakeKey = "sk-" + "aB3dE5fG7hJ9kL1mN3pQ5rS7tU";
  const fakeDpapi = "dpapi-" + "user-v1:" + "A".repeat(28);
  const demoHome = ["", "Users", "mycustomhome"].join("/");

  assert.equal(checkSensitiveContent("docs/developer/safety.md", `path=${realMacPath}`, { homeDir: demoHome }).length, 1);
  assert.equal(checkSensitiveContent("scripts/foo.mjs", `const p = "${realWinPath}";`, { homeDir: demoHome }).length, 1);
  assert.equal(checkSensitiveContent("scripts/foo.mjs", `const p = "${realEscapedWinPath}";`, { homeDir: demoHome }).length, 1);
  assert.equal(checkSensitiveContent("docs/developer/standards.md", `dir=${demoHome}`, { homeDir: demoHome }).length, 1);
  assert.equal(checkSensitiveContent("crates/laser-api/src/lib.rs", `const K: &str = "${fakeKey}";`).length, 1);
  assert.equal(checkSensitiveContent("docs/user/quick-start.md", fakeDpapi).length, 1);

  const syntheticMac = ["", "Users", "alice", "Library"].join("/");
  const syntheticWinMe = ["C:", "Users", "me", "Downloads"].join("\\\\");
  assert.deepEqual(checkSensitiveContent("crates/laser-runtime/src/root.rs", `Path::new("${syntheticMac}")`, { homeDir: demoHome }), []);
  assert.deepEqual(checkSensitiveContent("frontend/tests/saveFile.test.mjs", `"${syntheticWinMe}"`, { homeDir: demoHome }), []);
  assert.deepEqual(checkSensitiveContent("tests/golden/sample.json", `"${legacyGoldenPath}"`, { homeDir: demoHome }), []);
  assert.deepEqual(checkSensitiveContent("crates/moss-voice/src/settings/home_transfer.rs", `"/home/entities/0/enabled"`), []);
  assert.deepEqual(checkSensitiveContent("docs/developer/standards.md", "模型路径 `<path>` 与 `<device-ip>`"), []);
});

test("校验提示词字数预算", () => {
  const okDoc = [
    "## Console Prompt",
    "```text",
    "a".repeat(2000),
    "```",
    "## Knowledge Base Text",
    "```text",
    "b".repeat(200),
    "```",
  ].join("\n");
  assert.deepEqual(checkPromptBudget(okDoc), []);

  const overDoc = [
    "## Console Prompt",
    "```text",
    "测".repeat(2001),
    "```",
    "## Knowledge Base Text",
    "```text",
    "b".repeat(201),
    "```",
  ].join("\n");
  const errs = checkPromptBudget(overDoc);
  assert.equal(errs.length, 2);
  assert.match(errs[0].reason, /2001/);
  assert.match(errs[1].reason, /201/);
});

test("校验提交信息格式", () => {
  assert.equal(checkCommitMessage("fix: 修复串口重连状态同步\n\n# comment\n"), null);
  assert.equal(checkCommitMessage("feat!: 更新协议校验规则"), null);
  assert.equal(checkCommitMessage("Merge branch 'master' into feat/x"), null);
  assert.match(checkCommitMessage(""), /不能为空/);
  assert.match(checkCommitMessage("update docs"), /<类型>: <中文结论>/);
  assert.match(checkCommitMessage("feat: add new feature"), /中文结论/);
});

const changelog = (entries) => `# Changelog\n\n## [Unreleased]\n\n${entries}\n## [0.1.0] - 2026-01-01\n\n### 旧版本条目\n\n- **现象**：${"长".repeat(CHANGELOG_ITEM_LIMIT + 50)}\n`;
const entry = (title, items) => `### ${title}\n\n${items.map(([label, body]) => `- **${label}**：${body}`).join("\n")}\n\n`;
const FOUR = [["现象", "a"], ["根因与修复", "b"], ["验证", "c"], ["关联", "d"]];

test("CHANGELOG 新条目须依次为现象、根因与修复、验证、关联四项", () => {
  assert.deepEqual(checkChangelogEntries(changelog(entry("合规", FOUR))), []);
  const missing = checkChangelogEntries(changelog(entry("缺项", FOUR.slice(0, 3))));
  assert.equal(missing.length, 1);
  assert.match(missing[0].reason, /四项/);
  const reordered = checkChangelogEntries(changelog(entry("乱序", [FOUR[1], FOUR[0], FOUR[2], FOUR[3]])));
  assert.equal(reordered.length, 1);
});

test("CHANGELOG 新条目每项超过长度上限时报出行号，已发布段与已提交条目不检查", () => {
  const long = [["现象", "长".repeat(CHANGELOG_ITEM_LIMIT)], ...FOUR.slice(1)];
  const text = changelog(entry("超长", long));
  const violations = checkChangelogEntries(text);
  assert.equal(violations.length, 1);
  assert.match(violations[0].reason, /现象/);
  assert.equal(text.split("\n")[violations[0].line - 1].startsWith("- **现象**"), true);
  // 已提交（HEAD 里已有同名标题）的旧条目不再追溯
  assert.deepEqual(checkChangelogEntries(text, { knownHeadings: new Set(["### 超长"]) }), []);
});

test("CHANGELOG 根文件留有多个已发布版本段时提示运行归档脚本", () => {
  const one = changelog(entry("合规", FOUR));
  assert.deepEqual(checkChangelogEntries(one), []);
  const two = `${one}\n## [0.0.9] - 2025-12-01\n\n### 更旧\n`;
  const violations = checkChangelogEntries(two);
  assert.equal(violations.length, 1);
  assert.match(violations[0].reason, /archive-changelog\.mjs/);
});

test("模块 AGENTS.md / CLAUDE.md 防过期检查：正常通过，缺文件、失效路径与超行数均可精确拦截", (t) => {
  const realModules = listRequiredAgentModules();
  assert.ok(realModules.includes("apps/moss-voice-local"));
  assert.ok(realModules.includes("frontend"));
  assert.deepEqual(checkModuleAgentDocs(), []);

  const tmpRoot = mkdtempSync(join(tmpdir(), "moss-agent-docs-"));
  t.after(() => rmSync(tmpRoot, { recursive: true, force: true }));

  const writeFile = (rel, content) => {
    const abs = join(tmpRoot, rel);
    mkdirSync(join(abs, ".."), { recursive: true });
    writeFileSync(abs, content, "utf8");
  };

  writeFile(
    "Cargo.toml",
    ['[workspace]', 'resolver = "2"', 'members = ["crates/new-mod", "crates/laser-api"]'].join("\n") + "\n",
  );
  writeFile("AGENTS.md", "# Root\n");
  writeFile("docs/developer/safety.md", "# Safety\n");
  writeFile("scripts/verify.mjs", "// verify\n");
  writeFile("crates/new-mod/src/lib.rs", "pub fn run() {}\n");
  writeFile("crates/laser-api/src/server.rs", "pub fn serve() {}\n");
  writeFile("apps/moss-voice-local/src/main.rs", "fn main() {}\n");
  writeFile("frontend/src/main.jsx", "// ui\n");

  const validAgents = (modPath, srcFile) =>
    [
      `# ${modPath} 规则`,
      "",
      "全局规则见 [`AGENTS.md`](../../AGENTS.md)。",
      "",
      "## 1. 职责与核心入口",
      `- 入口：\`${srcFile}::run\`、\`src/{a,b}.rs\`、\`frontend/tests/*.mjs\`、\`docs/developer/<模块>.md\``,
      "",
      "## 2. 改前必读",
      "- 安全见 [`docs/developer/safety.md`](../../docs/developer/safety.md#s1)。",
      "",
      "## 3. 改后必跑",
      "- `node scripts/verify.mjs --affected` 与 `scripts/verify.mjs`",
      "",
      "## 4. 红线",
      "- 只有分层约束。",
    ].join("\n") + "\n";

  const claudeStub = "# Claude Code 入口\n\n@AGENTS.md\n";

  for (const [mod, src] of [
    ["crates/new-mod", "src/lib.rs"],
    ["crates/laser-api", "src/server.rs"],
    ["apps/moss-voice-local", "src/main.rs"],
  ]) {
    writeFile(`${mod}/AGENTS.md`, validAgents(mod, src));
    writeFile(`${mod}/CLAUDE.md`, claudeStub);
  }
  writeFile(
    "frontend/AGENTS.md",
    [
      "# frontend 规则",
      "全局规则见 [`AGENTS.md`](../AGENTS.md)，安全见 [`safety.md`](../docs/developer/safety.md)。",
      "- 入口：`src/main.jsx`、`scripts/verify.mjs`",
    ].join("\n") + "\n",
  );
  writeFile("frontend/CLAUDE.md", claudeStub);

  // 1. 正常情况全部通过（含 ::符号 剥离、#锚点 剥离与 * / { / < 通配占位跳过）
  assert.deepEqual(checkModuleAgentDocs({ root: tmpRoot }), []);

  // 2. 缺文件：移走 CLAUDE.md 与新增未建规则文件的成员均可拦住并提示补齐清单
  rmSync(join(tmpRoot, "crates/new-mod/CLAUDE.md"));
  rmSync(join(tmpRoot, "apps/moss-voice-local/AGENTS.md"));
  const missingHits = checkModuleAgentDocs({ root: tmpRoot });
  assert.equal(missingHits.length, 2);
  assert.ok(missingHits.some((v) => v.file === "crates/new-mod/CLAUDE.md" && /check-crate-layers\.mjs/.test(v.reason)));
  assert.ok(
    missingHits.some((v) => v.file === "apps/moss-voice-local/AGENTS.md" && /architecture\.md/.test(v.reason)),
  );
  writeFile("crates/new-mod/CLAUDE.md", claudeStub);
  writeFile("apps/moss-voice-local/AGENTS.md", validAgents("apps/moss-voice-local", "src/main.rs"));

  // 3. 失效路径：反引号 src/ 路径、反引号 docs/ 路径、相对 Markdown 链接失效均精确报出行号与路径
  writeFile(
    "crates/new-mod/AGENTS.md",
    [
      "# new-mod",
      "- 失效源码：`src/ghost.rs::missing_fn`",
      "- 失效文档：`docs/developer/no-such-doc.md`",
      "- 失效链接：[坏链接](../../docs/developer/broken-link.md#top)",
    ].join("\n") + "\n",
  );
  const brokenHits = checkModuleAgentDocs({ root: tmpRoot });
  assert.equal(brokenHits.length, 3);
  assert.deepEqual(
    brokenHits.map((v) => ({ file: v.file, line: v.line })),
    [
      { file: "crates/new-mod/AGENTS.md", line: 2 },
      { file: "crates/new-mod/AGENTS.md", line: 3 },
      { file: "crates/new-mod/AGENTS.md", line: 4 },
    ],
  );
  assert.match(brokenHits[0].reason, /src\/ghost\.rs/);
  assert.match(brokenHits[1].reason, /docs\/developer\/no-such-doc\.md/);
  assert.match(brokenHits[2].reason, /broken-link\.md/);

  // 4. 超行数：新增/常规模块 > 20 行拦截，既有 8 个模块 <= 40 行放行、> 40 行拦截
  const lines21 = Array.from({ length: MODULE_AGENTS_LINE_LIMIT + 1 }, (_, i) => `- 行 ${i + 1}`).join("\n") + "\n";
  writeFile("crates/new-mod/AGENTS.md", lines21);
  const over20 = checkModuleAgentDocs({ root: tmpRoot });
  assert.equal(over20.length, 1);
  assert.equal(over20[0].file, "crates/new-mod/AGENTS.md");
  assert.equal(over20[0].line, MODULE_AGENTS_LINE_LIMIT + 1);
  assert.match(over20[0].reason, /超过上限 20 行/);

  writeFile("crates/new-mod/AGENTS.md", validAgents("crates/new-mod", "src/lib.rs"));
  const lines35 = Array.from({ length: 35 }, (_, i) => `- 既有模块行 ${i + 1}`).join("\n") + "\n";
  writeFile("crates/laser-api/AGENTS.md", lines35);
  assert.deepEqual(checkModuleAgentDocs({ root: tmpRoot }), []);

  const lines41 =
    Array.from({ length: LEGACY_MODULE_AGENTS_LINE_LIMIT + 1 }, (_, i) => `- 既有模块行 ${i + 1}`).join("\n") + "\n";
  writeFile("crates/laser-api/AGENTS.md", lines41);
  const over40 = checkModuleAgentDocs({ root: tmpRoot });
  assert.equal(over40.length, 1);
  assert.equal(over40[0].file, "crates/laser-api/AGENTS.md");
  assert.equal(over40[0].line, LEGACY_MODULE_AGENTS_LINE_LIMIT + 1);
  assert.match(over40[0].reason, /超过上限 40 行/);
});
