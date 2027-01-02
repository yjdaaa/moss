// CI 重跑范围：急停、出光、权限相关的测试一次失败就拦，绝不能落进可重跑的一侧（规则见 packaging-install.md §7）。
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { BROWSER_RETRY_BUDGET_MS, NO_RETRY_BROWSER_TESTS, browserRetryBlock } from "../browser-retry.mjs";
import { discoverBrowserTests } from "../test-frontend-browser.mjs";

const ROOT = fileURLToPath(new URL("../../", import.meta.url));
const read = (rel) => readFileSync(join(ROOT, rel), "utf8").replaceAll("\r\n", "\n");

/** 扫描源码得到工作区全部 Rust 用例：包名、模块路径::用例名、函数体。 */
function rustTests() {
  const members = /members = \[([\s\S]*?)\]/.exec(read("Cargo.toml"))[1].match(/"[^"]+"/g).map((item) => item.slice(1, -1));
  return members.flatMap((dir) => {
    const pkg = /^name = "(.+)"/m.exec(read(`${dir}/Cargo.toml`))[1];
    return ["src", "tests"].flatMap((base) => {
      let files = [];
      try {
        files = readdirSync(join(ROOT, dir, base), { recursive: true }).filter((file) => file.endsWith(".rs"));
      } catch (error) {
        if (error.code !== "ENOENT") throw error;
      }
      return files.flatMap((file) => testsIn(read(join(dir, base, file)), base === "src" ? modulePath(file) : [], pkg));
    });
  });
}

const modulePath = (file) => file.replaceAll("\\", "/").replace(/(?:(?:^|\/)(?:lib|main|mod))?\.rs$/, "").split("/").filter(Boolean);

function testsIn(source, path, pkg) {
  const lines = source.split("\n");
  const mods = [];
  const found = [];
  for (let i = 0; i < lines.length; i += 1) {
    const open = /^(\s*)(?:pub(?:\([^)]*\))? )?mod (\w+) \{$/.exec(lines[i]);
    if (open) mods.push({ indent: open[1], name: open[2] });
    else if (mods.length > 0 && lines[i] === `${mods.at(-1).indent}}`) mods.pop();
    if (!/^\s*#\[(?:tokio::)?test\b/.test(lines[i])) continue;
    while (!/\bfn \w+/.test(lines[i])) i += 1;
    const [, indent, name] = /^(\s*).*\bfn (\w+)/.exec(lines[i]);
    const start = i;
    while (i < lines.length && lines[i] !== `${indent}}`) i += 1;
    found.push({ pkg, name: [...path, ...mods.map((mod) => mod.name), name].join("::"), body: lines.slice(start, i).join("\n") });
  }
  return found;
}

/** 读出 profile.ci 的两条不重跑规则，返回判断函数。规则写法变了这里会直接报错，不会悄悄放过。 */
function retryRule() {
  const ci = read(".config/nextest.toml").split("[profile.ci]")[1];
  const filters = [...ci.matchAll(/^filter = '''\n([\s\S]*?)'''\nretries = 0$/gm)].map((match) => match[1]);
  assert.equal(filters.length, 2, "profile.ci 应有两条不重跑规则");
  const [general, laser] = filters;
  const packages = [...general.matchAll(/package\(([\w-]+)\)/g)].map((match) => match[1]);
  const patterns = [...general.matchAll(/test\(\/(\(\?i\))?(.+)\/\)$/gm)].map((match) => new RegExp(match[2], match[1] ? "i" : ""));
  assert.equal(general.replace(/package\([\w-]+\)|test\(\/.+\/\)$/gm, "").replace(/[\s|]/g, ""), "", "只能用“或”连接，不能有排除项");
  assert.match(laser, /^package\(\/\^laser-\/\) - \(package\(laser-api\) & \(\n/);
  const allowed = [...laser.matchAll(/test\(=([\w:]+)\)/g)].map((match) => match[1]);
  return {
    allowed,
    canRetry: ({ pkg, name }) => !packages.includes(pkg) && !patterns.some((re) => re.test(name))
      && (!pkg.startsWith("laser-") || (pkg === "laser-api" && allowed.includes(name))),
  };
}

// 与配置里的正则分开维护：按下划线拆词核对，配置漏掉一类就会失败。
const SAFETY_WORDS = new Set(`estop emergency 0x18 stop stops stopped
  laser engrave engraving engraves gcode motion machine launch burn gate gates gated
  approval approvals approve approved confirm confirms confirmed permission permissions consent authorize authorized authorization unauthorized
  auth token tokens secret secrets credential credentials password key keys
  agent codex claude sandbox origin loopback ssrf privacy private firmware ota`.split(/\s+/));

test("真实测试清单里，名字带安全词的用例没有一个可以重跑", () => {
  const { canRetry } = retryRule();
  const tests = rustTests();
  assert.ok(tests.length > 2500, `源码里只扫到 ${tests.length} 个用例，扫描可能失效`);
  const retryable = tests.filter(canRetry);
  assert.ok(retryable.length > 700, `只剩 ${retryable.length} 个可重跑，规则可能写得过宽`);
  const wrong = retryable.filter(({ name }) => name.toLowerCase().split(/_|::/).some((word) => SAFETY_WORDS.has(word)));
  assert.deepEqual(wrong.map(({ pkg, name }) => `${pkg} ${name}`), []);
});

test("激光域默认不重跑，只放行逐个核对过的用例，且它们不碰急停、发送和审批", () => {
  const { allowed, canRetry } = retryRule();
  const laser = rustTests().filter(({ pkg }) => pkg.startsWith("laser-"));
  const retryable = laser.filter(canRetry);
  assert.deepEqual(retryable.map(({ name }) => name).sort(), [...allowed].sort(), "放行名单里有已改名或被安全规则拦下的用例");
  for (const { name, body } of retryable) {
    assert.doesNotMatch(body, /emergency_stop|estop|0x18|confirm_send|FakeGrbl|\/send|approv|急停|审批/i, name);
  }
});

test("新增用例的去向：激光域和安全名称不重跑，其余可重跑", () => {
  const { canRetry } = retryRule();
  for (const [pkg, name, expected] of [
    ["laser-device", "connection::tests::brand_new_case", false],
    ["laser-api", "tests::camera::snapshot::brand_new_case", false],
    ["laser-new", "tests::anything", false],
    ["moss-agent", "engine::tests::anything", false],
    ["moss-home", "tests::anything", false],
    ["moss-mcp-client", "tests::anything", false],
    ["moss-voice-server", "tests::chat::turns::stop_word_triggers_estop", false],
    ["moss-voice-server", "tests::estop::anything", false],
    ["moss-voice-server", "sends_0x18_first", false],
    ["moss-voice-host", "builtin::api_key_is_hidden", false],
    ["moss-voice-server", "tests::chat::turns::wake_word_gets_cached_greeting_then_listens", true],
    ["moss-voice", "tests::keyword_model_loads", true],
  ]) assert.equal(canRetry({ pkg, name }), expected, `${pkg} ${name}`);
});

test("只有 CI 的测试分片用 ci 配置；default、本机验证和复验都不重试", () => {
  const config = read(".config/nextest.toml");
  const [base, ci] = config.split("[profile.ci]");
  assert.doesNotMatch(base, /retries/);
  assert.match(ci, /^\nretries = \{ backoff = "fixed", count = 1, delay = "2s" \}\n/);
  const run = read(".github/workflows/rust-tests.yml");
  assert.match(run, /cargo nextest run\n\s+--archive-file [^\n]+\n\s+--profile ci\n/);
  assert.match(run, /--status-level=retry --final-status-level=slow/, "级别低于 retry 时拿不到首次失败的原因");
  for (const rel of ["scripts/verify.mjs", "scripts/ci-fix.mjs", "scripts/ci-fix-plan.mjs", ".github/workflows/ci-fix.yml", ".github/workflows/ci.yml"]) {
    assert.doesNotMatch(read(rel), /--profile[ "',=]+ci\b|NEXTEST_PROFILE/, rel);
  }
  assert.match(read("scripts/ci-fix.mjs"), /"scripts\/test-frontend-browser\.mjs", "--no-retry"/, "复验在 Actions 上跑，必须显式关掉重跑");
});

test("浏览器专项名单都存在，文件名涉及急停、审批或权限的都在名单里", () => {
  const files = discoverBrowserTests();
  assert.deepEqual([...NO_RETRY_BROWSER_TESTS].filter((rel) => !files.includes(rel)), []);
  const named = files.filter((rel) => /estop|emergency|stop|approv|permission|allow|access|auth|mcp|run-/i.test(rel));
  assert.ok(named.length >= 8);
  assert.deepEqual(named.filter((rel) => !NO_RETRY_BROWSER_TESTS.has(rel)), []);
});

test("浏览器重跑判断：看输出、失败位置和剩余时间，判断不了就不重跑", (t) => {
  const frontendDir = mkdtempSync(join(tmpdir(), "moss-browser-retry-"));
  t.after(() => rmSync(frontendDir, { recursive: true, force: true }));
  mkdirSync(join(frontendDir, "tests"));
  const plain = Array.from({ length: 60 }, (_, i) => `await step(${i});`);
  writeFileSync(join(frontendDir, "tests/plain.browser.mjs"), plain.join("\n"));
  writeFileSync(join(frontendDir, "tests/mixed.browser.mjs"), plain.with(39, 'await page.locator("#nav-estop").click();').join("\n"));
  const block = (rel, over = {}) => browserRetryBlock(rel, { output: "", timedOut: false, elapsedMs: 0, timeoutMs: 300_000, ...over }, { frontendDir });
  const at = (name, line, sep = "/") => `TimeoutError: waiting for locator\n    at file:///w${sep}frontend${sep}tests${sep}${name}:${line}:9\n`;

  assert.equal(block("tests/plain.browser.mjs", { output: at("plain.browser.mjs", 40) }), null);
  assert.equal(block("tests/mixed.browser.mjs", { output: at("mixed.browser.mjs", 10) }), null);
  assert.match(block("tests/mixed.browser.mjs", { output: at("mixed.browser.mjs", 45) }), /失败位置.*estop/);
  assert.match(block("tests/mixed.browser.mjs", { output: at("mixed.browser.mjs", 45, "\\") }), /失败位置/);
  assert.match(block("tests/dialog-estop.browser.mjs", { output: at("plain.browser.mjs", 40) }), /专项/);
  for (const word of ["急停没有发出", "0x18", "emergency_stop", "出光", "confirm_send", "等待审批", "没有权限", "鉴权失败", "API key"]) {
    assert.match(block("tests/plain.browser.mjs", { output: `${word}\n${at("plain.browser.mjs", 40)}` }), /失败输出/, word);
  }
  assert.match(block("tests/plain.browser.mjs", { output: "Error: boom" }), /无法判断/);
  assert.match(block("tests/plain.browser.mjs", { output: at("missing.mjs", 3) }), /无法判断/);

  assert.equal(block("tests/plain.browser.mjs", { timedOut: true }), null, "与安全无关的超时重跑一次");
  assert.match(block("tests/mixed.browser.mjs", { timedOut: true }), /失败位置/, "超时不知道停在哪，按整个文件判断");
  assert.match(block("tests/plain.browser.mjs", { timedOut: true, elapsedMs: BROWSER_RETRY_BUDGET_MS - 1000 }), /时间不够/);
});
