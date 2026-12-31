// CI 失败复验：从固定标注样本提取用例、校验输入、生成 nextest 参数，以及旧缓存清理。全部离线。
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { pruneCaches, selectStaleCaches } from "../ci-cache-prune.mjs";
import {
  collectFailures, describeApiError, formatTrailers, isEmptyPlan, nextestSteps, parseTrailers, planFromChanges,
  planFromInputs, rustMatrix, stressSummary, validatePlan,
} from "../ci-fix-plan.mjs";
import { fetchFailedRun } from "../ci-fix.mjs";
import { parseRustTestFailures } from "../github-annotations.mjs";

const repo = (path) => fileURLToPath(new URL(`../../${path}`, import.meta.url));
const PLAYBACK = "tests::chat::playback::fast_synthesis_plays_without_a_single_gap_on_the_device";
const failure = (title, path = ".github") => ({ annotation_level: "failure", title, path, message: "x" });
const exitCode = failure("");
// 取自运行 52739434709 的任务 163230895456。
const REAL_JOB = {
  name: "macos-workspace / test (1)",
  annotations: [
    { annotation_level: "warning", title: "", path: ".github", message: "Node.js 20 is deprecated." },
    exitCode,
    failure(`moss-voice-server ${PLAYBACK}`, "crates/moss-voice-server/src/tests/chat/playback.rs"),
    { annotation_level: "notice", title: "", path: ".github", message: "Due to capacity constraints" },
  ],
};

test("真实失败运行提取出准确的平台、测试程序和用例，忽略警告与退出码标注", () => {
  const { plan, node, manual, truncated } = collectFailures([REAL_JOB]);
  assert.deepEqual(plan.macos.tests, [{ binary: "moss-voice-server", name: PLAYBACK }]);
  assert.deepEqual([plan.windows.tests, plan.browser, node, manual, truncated], [[], [], [], [], []]);
  assert.deepEqual(formatTrailers(plan), [`CI-Fix-Test: macos moss-voice-server ${PLAYBACK}`]);
});

test("多平台、超时、集成测试程序、浏览器与前端单测各归其位", () => {
  const { plan, node, manual } = collectFailures([
    { name: "windows-workspace / test (2)", annotations: [failure("laser-api tests::a::slow (TIMEOUT)"), failure("laser-api tests::a::slow")] },
    { name: "macos-workspace / test (3)", annotations: [failure("moss-desktop::macos_supervisor mac::reaps")] },
    { name: "frontend-browser (2/8)", annotations: [failure("tests/workbench-layout.browser.mjs exit=1", "frontend/tests/workbench-layout.browser.mjs"),
      failure("tests/ai-config-honesty.browser.mjs 超时，上限 300 秒", "frontend/tests/ai-config-honesty.browser.mjs")] },
    { name: "frontend-checks (1/2)", annotations: [failure("按钮 文案", "frontend/tests/designTokens.test.mjs")] },
  ]);
  assert.deepEqual(plan.windows.tests, [{ binary: "laser-api", name: "tests::a::slow" }]);
  assert.deepEqual(plan.macos.tests, [{ binary: "moss-desktop::macos_supervisor", name: "mac::reaps" }]);
  assert.deepEqual(plan.browser, ["workbench-layout.browser.mjs", "ai-config-honesty.browser.mjs"]);
  assert.deepEqual(node, ["frontend/tests/designTokens.test.mjs"]);
  assert.deepEqual(manual, []);
});

test("编译失败、文档测试和没有标注的任务列为需手动处理，不冒充用例", () => {
  const { plan, manual } = collectFailures([
    { name: "macos-archive / archive", annotations: [exitCode, failure("error[E0308]: mismatched types", "crates/laser-api/src/lib.rs")] },
    { name: "rust-lint", annotations: [failure("crates/laser-core/src/lib.rs - parse (line 12)"), failure("cargo test --doc failed (exit 101)")] },
    { name: "windows-test", annotations: [exitCode, failure("apps/moss-voice-local tests::proto")] },
    { name: "android-build (debug)", annotations: [exitCode] },
  ]);
  assert.ok(isEmptyPlan(plan));
  assert.deepEqual(manual.map((m) => m.job), ["macos-archive / archive", "rust-lint", "rust-lint", "windows-test", "android-build (debug)"]);
});

test("标注达到 GitHub 每步上限时提示可能没列全", () => {
  const annotations = Array.from({ length: 10 }, (_, i) => failure(`laser-api tests::t${i}`));
  assert.deepEqual(collectFailures([{ name: "macos-workspace / test (1)", annotations }]).truncated, ["macos-workspace / test (1)"]);
});

test("默认取最近一次失败的运行，只请求失败任务的标注；没有失败时不再请求", async () => {
  const requests = [];
  const replies = (runs) => async (path) => {
    requests.push(path);
    if (path.includes("/workflows/")) return { workflow_runs: runs };
    if (path.includes("/jobs")) return { jobs: [{ id: 1, name: "changes", conclusion: "success" }, { id: 2, name: REAL_JOB.name, conclusion: "failure" }] };
    return REAL_JOB.annotations;
  };
  const found = await fetchFailedRun("o/r", undefined, replies([{ id: 9, conclusion: "success" }, { id: 8, conclusion: "failure" }]));
  assert.deepEqual(found, { id: 8, jobs: [REAL_JOB], newerSuccess: true });
  assert.equal(requests.length, 3);
  requests.length = 0;
  assert.equal((await fetchFailedRun("o/r", undefined, replies([{ id: 9, conclusion: "success" }]))).id, null);
  assert.equal(requests.length, 1);
});

test("接口超限说明恢复时间，普通 403 不误报为超限", () => {
  const now = 1_798_637_000_000;
  assert.match(describeApiError(403, new Headers({ "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1798637600" }), now), /约 10 分钟后恢复/);
  assert.match(describeApiError(429, new Headers({ "retry-after": "61" }), now), /约 2 分钟后恢复/);
  assert.equal(describeApiError(403, new Headers({ "x-ratelimit-remaining": "9" }), now), "GitHub 接口返回 403");
  assert.match(describeApiError(404, new Headers(), now), /运行编号不存在/);
});

test("尾注往返一致；没有尾注返回空，拼错的键报错", () => {
  const message = ["test: 复验 CI 失败用例", "", `CI-Fix-Test: macos moss-voice-server ${PLAYBACK}`, "CI-Fix-Package: windows laser-api",
    "CI-Fix-Browser: workbench-layout.browser.mjs", "CI-Fix-Count: 20"].join("\r\n");
  const plan = parseTrailers(message);
  assert.deepEqual(parseTrailers(formatTrailers(plan).join("\n")), plan);
  assert.equal(plan.count, 20);
  assert.equal(parseTrailers("fix: 普通提交"), null);
  assert.throws(() => parseTrailers("CI-Fix-Tests: macos a b"), /不认识的尾注/);
  assert.throws(() => parseTrailers("CI-Fix-Count: 3"), /没有写明/);
});

test("恶意的平台、过滤条件、包名、文件名和次数一律拒绝", () => {
  for (const line of [
    "CI-Fix-Test: linux laser-api tests::a",
    "CI-Fix-Test: macos laser-api tests::a) | all(",
    "CI-Fix-Test: macos laser-api tests::a)|all(",
    "CI-Fix-Test: macos laser-api $(id)",
    "CI-Fix-Test: macos --config=evil tests::a",
    "CI-Fix-Test: macos laser-api;id tests::a",
    "CI-Fix-Package: macos --release",
    "CI-Fix-Package: macos laser-api`id`",
    "CI-Fix-Browser: ../../evil.browser.mjs",
    "CI-Fix-Browser: --filter=x.browser.mjs",
    "CI-Fix-Package: macos laser-api\nCI-Fix-Count: 1;id",
    "CI-Fix-Package: macos laser-api\nCI-Fix-Seconds: 99999",
  ]) assert.throws(() => parseTrailers(line), Error, line);
  const plan = parseTrailers("CI-Fix-Package: macos laser-api");
  plan.macos.packages = ["-Zevil"];
  assert.throws(() => validatePlan(plan), /包名格式不合法/, "任务之间传递后仍要校验");
});

test("nextest 参数只编译相关包、精确匹配、不重试，并把同模块一起重复", () => {
  const { plan } = collectFailures([REAL_JOB]);
  const [exact, module] = nextestSteps(plan.macos, { count: null, seconds: 40 });
  assert.deepEqual(exact.args.slice(0, 6), ["nextest", "run", "-p", "moss-voice-server", "--retries", "0"]);
  assert.ok(exact.args.includes(`(binary_id(=moss-voice-server) & test(=${PLAYBACK}))`));
  assert.equal(exact.args[exact.args.indexOf("--stress-duration") + 1], "40s");
  assert.ok(module.args.includes("(binary_id(=moss-voice-server) & test(/^tests::chat::playback::/))"));
  const [all] = nextestSteps({ tests: [], packages: [], all: true }, { count: 3, seconds: 40, shard: { index: 2, total: 3 } });
  for (const arg of ["--workspace", "all()", "slice:2/3", "--stress-count", "3", "--no-fail-fast"]) assert.ok(all.args.includes(arg), arg);
});

test("手动触发可指定用例，全部留空时分片压测整个工作区", () => {
  const blank = { platform: "all", tests: "", packages: "", browser: "", count: "", seconds: "" };
  const stress = planFromInputs(blank);
  assert.equal(stress.count, 3);
  assert.deepEqual(rustMatrix(stress).map((m) => `${m.platform}${m.runner}/${m.total}`), ["macos1/3", "macos2/3", "macos3/3", "windows1/2", "windows2/2"]);
  const picked = planFromInputs({ ...blank, platform: "windows", tests: "laser-api tests::a, laser-core b::c" });
  assert.deepEqual(rustMatrix(picked).map((m) => [m.platform, m.frontend]), Array(3).fill(["windows", true]));
  assert.deepEqual(picked.macos.tests, []);
});

test("没有尾注时按改动推导，认不出归属的文件明确列出", () => {
  const dirs = new Map([["crates/laser-api", "laser-api"], ["crates/laser-core", "laser-core"]]);
  const { plan, skipped } = planFromChanges(["crates/laser-core/src/a.rs", "frontend/tests/x.browser.mjs", "frontend/src/App.jsx"], dirs);
  assert.deepEqual([plan.macos.packages, plan.windows.packages, plan.browser], [["laser-core"], ["laser-core"], ["x.browser.mjs"]]);
  assert.deepEqual(skipped, ["frontend/src/App.jsx"]);
  assert.ok(planFromChanges(["Cargo.lock"], dirs).plan.windows.all);
  assert.ok(isEmptyPlan(planFromChanges(["docs/a.md"], dirs).plan));
});

test("工作流入口写出矩阵，非法输入不产生任何输出", () => {
  const dir = mkdtempSync(join(tmpdir(), "moss-ci-fix-"));
  const run = (name, tests) => {
    const output = join(dir, name);
    const inputs = { platform: "macos", tests, packages: "", browser: "", count: "", seconds: "" };
    const result = spawnSync(process.execPath, [repo("scripts/ci-fix.mjs"), "plan"], {
      encoding: "utf8", env: { ...process.env, GITHUB_EVENT_NAME: "workflow_dispatch", CI_FIX_INPUTS: JSON.stringify(inputs), GITHUB_OUTPUT: output },
    });
    return { result, output };
  };
  try {
    const good = run("good", "laser-core a::b");
    assert.equal(good.result.status, 0, good.result.stderr);
    const text = readFileSync(good.output, "utf8");
    assert.match(text, /^rust=true$/m);
    assert.equal(JSON.parse(/^matrix=(.+)$/m.exec(text)[1]).include.length, 3);
    const bad = run("bad", "laser-core a)|all(");
    assert.equal(bad.result.status, 2);
    assert.throws(() => readFileSync(bad.output));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("nextest 重复运行的输出能解析出用例和轮数，同一用例只标注一次", () => {
  const block = (round) => [
    ` Stress test iteration ${round}/6 (00:00:00 elapsed so far)`,
    `        FAIL [   0.005s] [ ${round}/6] (1/2) nxt tests::flaky`,
    "  stderr ───", "    panicked at src/lib.rs:3:124:", `    boom ${round}`,
    ` Stress test [   0.005s] iteration ${round}/6: 2 tests run: 1 passed, 1 failed, 0 skipped`,
  ];
  const summary = "     Summary [   0.035s] 6/6 stress run iterations: 4 passed, 2 failed";
  const items = parseRustTestFailures([...block(1), ...block(2), summary, "        FAIL [   0.006s] [2/6] (2/2) nxt tests::flaky"].join("\n"));
  assert.deepEqual(items.map((i) => i.title), ["nxt tests::flaky"]);
  assert.match(items[0].output, /boom 1$/);
  assert.equal(parseRustTestFailures("        FAIL [   0.1s] [12] (1/1) nxt tests::timed")[0].title, "nxt tests::timed");
  assert.deepEqual(stressSummary(summary), { iterations: 6, result: "4 passed, 2 failed" });
  assert.deepEqual(stressSummary("     Summary [  14.584s] 1 stress run iteration: 1 passed"), { iterations: 1, result: "1 passed" });
  // GitHub 上强制彩色输出，颜色码会夹在数字和文字之间
  assert.deepEqual(stressSummary("\u001b[32;1m     Summary\u001b[0m [  14.584s] \u001b[1m3\u001b[0m stress run iterations: \u001b[1m3\u001b[0m \u001b[32;1mpassed\u001b[0m"),
    { iterations: 3, result: "3 passed" });
});

test("复验工作流只读缓存、不拼接输入、不重试，镜像与 CI 一致", () => {
  const workflow = readFileSync(repo(".github/workflows/ci-fix.yml"), "utf8");
  const ci = readFileSync(repo(".github/workflows/ci.yml"), "utf8");
  assert.match(workflow, /branches: \['ci-fix\/\*\*'\]/);
  assert.match(workflow, /save-if: 'false'/);
  assert.doesNotMatch(workflow, /actions\/cache|cache: npm|contents: write|actions: write|secrets\.|--retries|continue-on-error/);
  for (const [, command] of workflow.matchAll(/^\s+run: (?!\|)(.+)$/gm)) assert.doesNotMatch(command, /\$\{\{/);
  for (const [, block] of workflow.matchAll(/^\s+run: \|\n((?: {10}.*\n)+)/gm)) assert.doesNotMatch(block, /\$\{\{/);
  const image = /image: (mcr\.microsoft\.com\/playwright:\S+)/;
  assert.equal(image.exec(workflow)[1], image.exec(ci)[1]);
});

const hash = (c) => c.repeat(64);
const cache = (id, key, day, ref = "refs/heads/main") => ({ id, key, ref, size_in_bytes: 1e6, created_at: `2026-12-${day}T00:00:00Z` });
const CACHES = [
  cache(1, "v1-rust-windows-test-Windows_NT-x64-af116336-52afe01f", 28),
  cache(2, "v1-rust-windows-test-Windows_NT-x64-af116336-953796b1", 30),
  cache(3, "v1-rust-android-aarch64-Linux-x64-15d7adf4-9625ee6c", 28),
  cache(4, "v1-rust-android-aarch64-Linux-x64-15d7adf4-0d42b278", 30),
  cache(5, "v1-rust-android-aarch64-debug-Linux-x64-15d7adf4-0d42b278", 27),
  cache(6, `inc-v1-macOS-ARM64-debug-202612224fe8-${hash("a")}-${hash("b")}`, 28),
  cache(7, `inc-v1-macOS-ARM64-debug-202612224fe8-${hash("a")}-${hash("c")}`, 29),
  cache(8, `inc-v1-Windows-X64-debug-202612224fe8-${hash("a")}-${hash("b")}`, 20),
  cache(9, "v1-rust-windows-test-Windows_NT-x64-af116336-00000000", 1, "refs/pull/1/merge"),
  cache(10, "node-cache-Windows-x64-npm-1", 1),
  cache(11, "node-cache-Windows-x64-npm-2", 2),
  cache(12, "v1-rust-someone-else-Linux-x64-15d7adf4-0d42b278", 1),
  cache(13, "v1-rust-someone-else-Linux-x64-15d7adf4-9625ee6c", 2),
];

test("缓存清理只删 main 上已知键的旧版本，debug 与 release 互不顶替，每组留最新", () => {
  assert.deepEqual(selectStaleCaches(CACHES).map((c) => c.id).sort(), [1, 3, 6]);
  assert.deepEqual(selectStaleCaches([CACHES[0]]), []);
});

test("缓存清理容忍并发删除，其他接口错误报出来；任务失败不影响 CI", async () => {
  const calls = [];
  const request = (deleteStatus) => async (url, { method }) => {
    calls.push(`${method} ${url.split("/actions/caches")[1]}`);
    if (method === "GET") return Response.json({ actions_caches: CACHES });
    return new Response(null, { status: deleteStatus });
  };
  await pruneCaches({ repository: "o/r", token: "t", request: request(404) });
  assert.equal(calls[0], "GET ?ref=refs%2Fheads%2Fmain&per_page=100&page=1");
  assert.deepEqual(calls.slice(1).sort(), ["DELETE /1", "DELETE /3", "DELETE /6"]);
  await assert.rejects(pruneCaches({ repository: "o/r", token: "t", request: request(500) }), /HTTP 500/);

  const ci = readFileSync(repo(".github/workflows/ci.yml"), "utf8");
  const [before, job] = ci.split("  cache-prune:\n");
  assert.match(job, /continue-on-error: true\s+permissions:\s+actions: write\s+contents: read/);
  assert.match(job, /if: always\(\) && github\.event_name != 'pull_request' && github\.ref == 'refs\/heads\/main'/);
  assert.doesNotMatch(before, /actions: write/);
});
