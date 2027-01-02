// 不稳定测试名单：nextest 重跑输出的解析、标注、CI 内汇总，以及最近几次的查询（规则见 packaging-install.md §7）。
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { SUMMARY_JOB, collectFlaky, formatRecent, recentFlaky, summarizeRun, summaryAnnotations } from "../flaky-tests.mjs";
import { flakyAnnotations, parseFlakyTests, parseRustTestFailures } from "../github-annotations.mjs";

const ROOT = fileURLToPath(new URL("../../", import.meta.url));
const read = (rel) => readFileSync(join(ROOT, rel), "utf8").replaceAll("\r\n", "\n");

// cargo-nextest 0.9.152 --profile ci --status-level=retry --final-status-level=slow 的真实输出（删去无关行）
const PLAIN = `    Starting 4 tests across 1 binary
  TRY 1 FAIL [   0.013s] (───) moss-voice tests::always
  stderr ───

    thread 'tests::always' (11) panicked at crates/moss-voice/src/lib.rs:4:23:
    总是失败

   DELAY 2/2 by   2.000s (───) moss-voice tests::always
  TRY 1 FAIL [   0.013s] (───) moss-voice tests::flaky
  stdout ───

    running 1 test
    test tests::flaky ... FAILED

  stderr ───

    thread 'tests::flaky' (12) panicked at crates/moss-voice/src/lib.rs:3:44:
    第一次故意失败
    note: run with \`RUST_BACKTRACE=1\` environment variable to display a backtrace

   DELAY 2/2 by   2.000s (───) moss-voice tests::flaky
  TRY 2 FAIL [   0.010s] (1/4) moss-voice tests::always
  stderr ───

    thread 'tests::always' (13) panicked at crates/moss-voice/src/lib.rs:4:23:
    第二次的输出

  TRY 2 PASS [   0.239s] (2/4) moss-voice tests::flaky
 TERMINATING [>  2.000s] (───) moss-voice tests::slow
   TRY 1 TMT [   2.011s] (───) moss-voice tests::slow
  stdout ───

    running 1 test

    (test timed out)

   DELAY 2/2 by   2.000s (───) moss-voice tests::slow
  TRY 2 PASS [   0.026s] (4/4) moss-voice tests::slow
────────────
     Summary [   3.040s] 4 tests run: 3 passed (2 flaky), 1 failed, 0 skipped
   FLAKY 2/2 [   0.239s] (2/4) moss-voice tests::flaky
   FLAKY 2/2 [   0.026s] (4/4) moss-voice tests::slow
  TRY 2 FAIL [   0.010s] (1/4) moss-voice tests::always
error: test run failed
`;
// 同一次运行加 --color always 时，状态、包名和用例名各自带颜色
const COLORED = PLAIN.replace(/^( *(?:TRY \d [A-Z]+|FLAKY 2\/2|DELAY 2\/2))(.*?)(moss-voice) tests::(\w+)$/gm,
  "\u001b[35;1m$1\u001b[0m$2\u001b[35;1m$3\u001b[0m \u001b[36mtests\u001b[0m\u001b[36m::\u001b[0m\u001b[34;1m$4\u001b[0m");

test("重跑后通过的用例带首次失败的原因，两次都失败的仍是失败；彩色与 Windows 换行结果相同", () => {
  assert.notEqual(COLORED, PLAIN);
  for (const output of [PLAIN, COLORED, COLORED.replaceAll("\n", "\r\n")]) {
    const flaky = parseFlakyTests(output);
    assert.deepEqual(flaky.map(({ title }) => title), ["moss-voice tests::flaky", "moss-voice tests::slow"]);
    assert.deepEqual([flaky[0].file, flaky[0].line], ["crates/moss-voice/src/lib.rs", 3]);
    assert.match(flaky[0].output, /第一次故意失败/);
    assert.doesNotMatch(flaky[0].output, /DELAY|TRY/);
    assert.match(flaky[1].output, /^TIMEOUT\n[\s\S]*test timed out/);

    const failed = parseRustTestFailures(output);
    assert.deepEqual(failed.map(({ title }) => title), ["moss-voice tests::always"]);
    assert.match(failed[0].output, /总是失败/);
  }
  // 中途取消时没有 Summary，靠 TRY 2 PASS 认出
  assert.equal(parseFlakyTests(PLAIN.split("─".repeat(12))[0]).length, 2);
  assert.deepEqual(parseFlakyTests("        PASS [   0.1s] (1/1) moss-voice tests::ok"), []);
});

test("包装器：重跑后通过写警告且退出码为 0，同时有真失败时两种标注都写", () => {
  const run = (output, code) => spawnSync(process.execPath, [
    join(ROOT, "scripts/github-annotations.mjs"), "--rust", process.execPath, "-e",
    `process.stderr.write(${JSON.stringify(output)}); process.exitCode = ${code}`,
  ], { encoding: "utf8" });
  const passed = run(PLAIN.split("\n").filter((line) => !line.includes("always")).join("\n"), 0);
  assert.equal(passed.status, 0);
  assert.equal(passed.stdout.match(/^::warning /gm).length, 2);
  assert.match(passed.stdout, /^::warning file=crates\/moss-voice\/src\/lib\.rs,line=3,title=不稳定测试：moss-voice tests%3A%3Aflaky::.*第一次故意失败/m);
  assert.doesNotMatch(passed.stdout, /::error/);

  const mixed = run(PLAIN, 100);
  assert.equal(mixed.status, 100);
  assert.equal(mixed.stdout.match(/^::warning /gm).length, 2);
  assert.deepEqual(mixed.stdout.match(/^::error .*?title=[^:]+/gm), ["::error file=crates/moss-voice/src/lib.rs,line=4,title=moss-voice tests%3A%3Aalways"]);
});

/** 把标注命令还原成接口返回的样子。 */
const asApi = (lines) => lines.map((line) => {
  const [, level, props, message] = /^::(\w+) (.*?)::(.*)$/.exec(line);
  const decode = (text) => text.replaceAll("%3A", ":").replaceAll("%2C", ",").replaceAll("%0A", "\n").replaceAll("%0D", "\r").replaceAll("%25", "%");
  return { annotation_level: level === "error" ? "failure" : level, title: decode(/title=(.*)$/.exec(props)[1]), message: decode(message) };
});

test("超过 GitHub 每步 10 条的上限时，其余合并成一条，一个都不漏", () => {
  const items = Array.from({ length: 30 }, (_, i) => ({ file: "", title: `moss-voice tests::case_${i}`, output: "boom" }));
  assert.equal(flakyAnnotations(items.slice(0, 10)).length, 10);
  const lines = flakyAnnotations(items);
  assert.equal(lines.length, 10);
  const names = (count) => collectFlaky([{ name: "macos-workspace / test (1)", annotations: asApi(flakyAnnotations(count)) }]).map((item) => item.test);
  assert.deepEqual(names(items), items.map((item) => item.title));
  const huge = Array.from({ length: 200 }, (_, i) => ({ file: "", title: `moss-voice tests::${"long_".repeat(10)}${i}`, output: "boom" }));
  assert.match(names(huge).at(-1), /^还有 \d+ 个写不下/);
});

const LONG = "moss-voice-server tests::chat::turns::wake_word_gets_cached_greeting_then_listens";
const JOBS = [
  { id: 1, name: "macos-workspace / test (1)", status: "completed", conclusion: "success" },
  { id: 2, name: "windows-workspace / test (2)", status: "completed", conclusion: "failure" },
  { id: 3, name: "frontend-browser (3/8)", status: "completed", conclusion: "success" },
  { id: 4, name: "macos-workspace / test (1)", status: "completed", conclusion: "success" },
  { id: 5, name: "android-build (debug)", status: "completed", conclusion: "skipped" },
  { id: 6, name: SUMMARY_JOB, status: "in_progress", conclusion: null },
];
const ANNOTATIONS = {
  1: asApi(flakyAnnotations([{ file: "a.rs", title: LONG, output: "x" }])),
  2: [{ annotation_level: "failure", title: "moss-voice tests::always", message: "x" }, { annotation_level: "warning", title: null, message: "Node 20 deprecated" }],
  3: asApi(flakyAnnotations([{ file: "b.mjs", title: "tests/camera.browser.mjs", output: "x" }])),
  4: asApi(flakyAnnotations([{ file: "a.rs", title: LONG, output: "x" }])),
};

async function github(t, respond) {
  const requests = [];
  const server = createServer((req, res) => {
    requests.push(req.url);
    const { status = 200, headers = {}, body } = respond(new URL(req.url, "http://x"));
    res.writeHead(status, { "Content-Type": "application/json", ...headers });
    res.end(JSON.stringify(body ?? {}));
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => server.close());
  return { url: `http://127.0.0.1:${server.address().port}`, requests };
}

function cli(args, env) {
  return new Promise((done) => {
    const child = spawn(process.execPath, [join(ROOT, "scripts/flaky-tests.mjs"), ...args], {
      env: { ...process.env, GH_TOKEN: "", GITHUB_ACTIONS: "", GITHUB_STEP_SUMMARY: "", ...env },
    });
    let out = "";
    child.stdout.on("data", (chunk) => { out += chunk; });
    child.stderr.on("data", (chunk) => { out += chunk; });
    child.on("close", (status) => done({ status, out }));
  });
}

test("汇总任务：合并各任务和之前的尝试，写进摘要和标注；没有就写没有；接口失败时说明没收集到且不报错退出", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "moss-flaky-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const run = async (name, annotations, status = 200) => {
    const { url, requests } = await github(t, ({ pathname }) => {
      if (pathname.endsWith("/jobs")) return { status, body: { jobs: JOBS } };
      return { body: annotations[/check-runs\/(\d+)\//.exec(pathname)[1]] ?? [] };
    });
    const summary = join(dir, name);
    const result = await cli(["summarize"], {
      GITHUB_API_URL: url, GITHUB_REPOSITORY: "o/r", GITHUB_RUN_ID: "77", GITHUB_STEP_SUMMARY: summary,
    });
    return { ...result, requests, summary: readFileSync(summary, "utf8") };
  };

  const found = await run("found", ANNOTATIONS);
  assert.equal(found.status, 0, found.out);
  assert.equal(found.out.trim(), `::warning title=不稳定测试名单::[macos-workspace] ${LONG}%0A[frontend-browser] tests/camera.browser.mjs`);
  assert.match(found.summary, /- `tests\/camera\.browser\.mjs`（frontend-browser）/);
  assert.ok(found.requests.some((url) => url.includes("/runs/77/jobs?filter=all")), "只重跑失败任务时，先前那次的名单不能丢");
  assert.equal(found.requests.filter((url) => url.includes("annotations")).length, 4, "跳过的任务和汇总任务自己不查");

  const none = await run("none", {});
  assert.equal(none.out.trim(), "::notice title=不稳定测试名单::没有");
  assert.match(none.summary, /没有/);

  const broken = await run("broken", {}, 500);
  assert.equal(broken.status, 0, "不能让 CI 变红");
  assert.match(broken.out, /^::warning title=不稳定测试名单不完整::没有收集到.*500/);
  assert.match(broken.summary, /没有收集到/);
});

test("名单过长时分成几条标注，每条都能还原", () => {
  const flaky = Array.from({ length: 100 }, (_, i) => ({ job: "macos-workspace", test: `${LONG}_${i}` }));
  const api = asApi(summaryAnnotations(flaky));
  assert.ok(api.length > 1 && api.length <= 10);
  assert.equal(api.flatMap((item) => item.message.split("\n")).length, 100);
});

const RUNS = [
  { id: 103, check_suite_id: 3, html_url: "https://x/runs/103" },
  { id: 102, check_suite_id: 2, html_url: "https://x/runs/102" },
  { id: 101, check_suite_id: 1, html_url: "https://x/runs/101" },
];
const listOf = (...flaky) => asApi(summaryAnnotations(flaky));

test("查询最近几次：合计次数、平台和最近一次的链接；没有名单的运行单独说明，不算作没有", async () => {
  const lists = {
    3: listOf({ job: "windows-workspace", test: LONG }),
    2: listOf({ job: "macos-workspace", test: LONG }, { job: "frontend-browser", test: "tests/camera.browser.mjs" }),
  };
  const requests = [];
  const getJson = async (path) => {
    requests.push(path);
    if (path.includes("/runs?")) return { workflow_runs: RUNS };
    const suite = /check-suites\/(\d+)\//.exec(path)?.[1];
    if (suite) return { check_runs: lists[suite] ? [{ id: Number(suite), output: { annotations_count: 1 } }] : [] };
    return lists[/check-runs\/(\d+)\//.exec(path)[1]];
  };
  const recent = await recentFlaky({ repo: "o/r", runs: 3 }, getJson);
  assert.ok(requests.length <= 1 + 2 * RUNS.length, `匿名额度有限，用了 ${requests.length} 次`);
  assert.deepEqual(recent.tests, [
    { test: LONG, runs: 2, jobs: ["windows-workspace", "macos-workspace"], latest: "https://x/runs/103" },
    { test: "tests/camera.browser.mjs", runs: 1, jobs: ["frontend-browser"], latest: "https://x/runs/102" },
  ]);
  const text = formatRecent(recent);
  assert.match(text, /最近 2 次有名单.*2 个/);
  assert.match(text, /2 次 {2}moss-voice-server .*（windows-workspace、macos-workspace） 最近：https:\/\/x\/runs\/103/);
  assert.match(text, /另有 1 次 CI 没有名单.*不代表没有/);

  assert.match(formatRecent({ checked: 3, unknown: [], tests: [] }), /最近 3 次有名单.*没有$/);
  assert.doesNotMatch(formatRecent({ checked: 0, unknown: ["https://x/1"], tests: [] }), /重跑后才通过的测试：没有/);

  // 收集失败的那次写的是“不完整”，同样不能当作没有
  const incomplete = await recentFlaky({ repo: "o/r", runs: 1 }, async (path) => {
    if (path.includes("/runs?")) return { workflow_runs: RUNS.slice(0, 1) };
    if (path.includes("check-suites")) return { check_runs: [{ id: 3, output: { annotations_count: 1 } }] };
    return [{ title: "不稳定测试名单不完整", message: "没有收集到" }];
  });
  assert.deepEqual([incomplete.checked, incomplete.unknown.length], [0, 1]);
});

test("查询失败要明说：匿名额度用完给出恢复时间，其他错误给出状态码，都不显示成没有", async (t) => {
  const limited = await github(t, () => ({
    status: 403, headers: { "x-ratelimit-remaining": "0", "x-ratelimit-reset": String(Math.floor(Date.now() / 1000) + 1200) },
  }));
  const broken = await github(t, () => ({ status: 502 }));
  // 运行列表查得到，名单查不到
  const halfway = await github(t, ({ pathname }) => (pathname.endsWith("/runs") ? { body: { workflow_runs: RUNS } } : { status: 500 }));
  const args = ["--repo", "o/r", "--runs", "3"];
  const [a, b, c, d, e] = await Promise.all([
    cli(args, { GITHUB_API_URL: limited.url }),
    cli(args, { GITHUB_API_URL: broken.url, GITHUB_ACTIONS: "true" }),
    cli(args, { GITHUB_API_URL: halfway.url }),
    cli(args, { GITHUB_API_URL: "http://127.0.0.1:1" }),
    cli(["--repo", "o/r", "--runs", "0"], {}),
  ]);
  assert.match(a.out, /查询失败.*次数已用完，约 \d+ 分钟后恢复/);
  assert.match(b.out, /^::warning title=不稳定测试名单::查询失败.*502/);
  assert.match(c.out, /查询失败.*500/);
  assert.match(d.out, /查询失败/);
  assert.match(e.out, /--runs 须为/);
  for (const { status, out } of [a, b, c, d, e]) {
    assert.equal(status, 1, out);
    assert.doesNotMatch(out, /测试：没有/);
  }
});

test("工作流：汇总任务只读、不影响结论，发版提示不拦截", () => {
  const ci = read(".github/workflows/ci.yml");
  const job = ci.split(`  ${SUMMARY_JOB}:\n`)[1].split("\n\n")[0];
  assert.match(job, /needs: \[frontend-browser, macos-workspace, windows-workspace\]\n {4}if: always\(\)\n {4}continue-on-error: true\n/);
  assert.match(job, /permissions:\n {6}actions: read\n {6}checks: read\n {6}contents: read\n {4}runs-on/);
  assert.match(job, /run: node scripts\/flaky-tests\.mjs summarize/);
  assert.doesNotMatch(ci.split("  cache-prune:\n")[1], new RegExp(SUMMARY_JOB));

  const steps = read(".github/workflows/release.yml").split("\n  build:\n")[0].split("\n      - ");
  const gate = steps.findIndex((step) => step.includes("release-prebuilt.mjs check-ci"));
  const show = steps.findIndex((step) => step.includes("flaky-tests.mjs"));
  assert.equal(show, gate + 1);
  assert.match(steps[show], /continue-on-error: true/);
});
