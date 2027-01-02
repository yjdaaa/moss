#!/usr/bin/env node
// CI 失败快速复验：读取失败用例，在本机重复跑，再给出推送 ci-fix/** 复验分支的命令（不自动推送）。
// 用法：
//   node scripts/ci-fix.mjs [--run <运行编号>] [--seconds N | --count N] [--list]
//     --run      指定运行，默认取 ci.yml 最近一次失败的运行
//     --seconds  每组用例重复多少秒，默认 30；--count 改为固定次数
//     --list     只列出失败和下一步命令，不跑测试
// 工作流 ci-fix.yml 使用的子命令：plan 生成矩阵，run 执行一台机器的 Rust 复验，browser 执行浏览器复验。
import { spawnSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { runRustWithAnnotations } from "./github-annotations.mjs";
import {
  DEFAULT_CI_SECONDS, PLATFORMS, collectFailures, describeApiError, formatTrailers, hasRust, isEmptyPlan, nextestSteps,
  parseTrailers, planFromChanges, planFromInputs, rustMatrix, stressSummary, validatePlan,
} from "./ci-fix-plan.mjs";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const LOCAL_SECONDS = 30;

function capture(command, args) {
  const result = spawnSync(command, args, { cwd: REPO_ROOT, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (result.status !== 0) throw new Error(`${command} ${args[0]} 失败：${result.stderr || result.error}`);
  return result.stdout.trim();
}

async function api(path) {
  const token = process.env.GITHUB_TOKEN;
  const response = await fetch(`https://api.github.com/repos/${path}`, {
    headers: { Accept: "application/vnd.github+json", ...(token ? { Authorization: `Bearer ${token}` } : {}) },
  });
  if (!response.ok) throw new Error(describeApiError(response.status, response.headers));
  return response.json();
}

/** 每次约用 3 个请求：找运行、取任务，再对每个失败任务取一次标注。 */
export async function fetchFailedRun(slug, runId, request = api) {
  let id = runId;
  let newerSuccess = false;
  if (!id) {
    const { workflow_runs: runs } = await request(`${slug}/actions/workflows/ci.yml/runs?status=completed&per_page=20`);
    const run = runs.find((item) => item.conclusion === "failure");
    if (!run) return { id: null, jobs: [], newerSuccess: false };
    id = run.id;
    newerSuccess = runs.slice(0, runs.indexOf(run)).some((item) => item.conclusion === "success");
  }
  const { jobs } = await request(`${slug}/actions/runs/${id}/jobs?per_page=100`);
  const failed = jobs.filter((job) => ["failure", "timed_out"].includes(job.conclusion));
  const annotated = await Promise.all(failed.map(async (job) => ({
    name: job.name,
    annotations: await request(`${slug}/check-runs/${job.id}/annotations?per_page=100`),
  })));
  return { id, jobs: annotated, newerSuccess };
}

async function runSteps(target, options, annotate) {
  let failed = false;
  for (const { label, args } of nextestSteps(target, options)) {
    console.log(`\n==> ${label}\n    cargo ${args.map((a) => (/[^\w=:.-]/.test(a) ? `'${a}'` : a)).join(" ")}`);
    let output = "";
    const code = await runRustWithAnnotations(["cargo", ...args], { annotate, onOutput: (text) => { output += text; } });
    const summary = stressSummary(output);
    const text = summary ? `重复 ${summary.iterations} 轮：${summary.result}` : "没有跑起来，见上方输出";
    // 运行日志要登录才能看，次数写成标注后在运行页面直接可见。
    console.log(annotate ? `::notice title=${label}::${text}` : `    ${label}：${text}`);
    if (code !== 0) failed = true;
  }
  return !failed;
}

function runBrowser(files, { count, seconds }) {
  const deadline = Date.now() + seconds * 1000;
  let round = 0;
  while (count === null ? round < 2 || Date.now() < deadline : round < count) {
    round += 1;
    console.log(`\n==> 浏览器测试第 ${round} 轮`);
    const { status } = spawnSync(process.execPath, ["scripts/test-frontend-browser.mjs", "--no-retry", ...files], { cwd: REPO_ROOT, stdio: "inherit" });
    if (status !== 0) return false;
  }
  console.log(`浏览器测试连续 ${round} 轮通过`);
  return true;
}

function printNextStep(plan, id) {
  const quote = (line) => `-m "${line}"`;
  // 复验条目写在一次性提交里，不进当前分支的历史。
  console.log(`
下一步：把当前提交推到复验分支，只在出问题的平台重复跑这些用例（需你确认后自行执行）：

  git push origin "+$(git commit-tree "HEAD^{tree}" -p HEAD ${quote("test: 复验 CI 失败用例")} ${quote(formatTrailers(plan).join("\n"))}):refs/heads/ci-fix/${id}"

全绿后再推 main 跑全量，并清理：git push origin --delete ci-fix/${id}`);
  if (capture("git", ["status", "--porcelain"])) console.log("注意：工作区有未提交改动，上面的命令只会带上已提交的内容。");
}

async function local(argv) {
  const { values } = parseArgs({
    args: argv,
    options: {
      run: { type: "string" }, seconds: { type: "string" }, count: { type: "string" },
      list: { type: "boolean" }, help: { type: "boolean", short: "h" },
    },
  });
  if (values.help) {
    console.log("用法：node scripts/ci-fix.mjs [--run <运行编号>] [--seconds N | --count N] [--list]");
    return true;
  }
  if (values.run && !/^\d+$/.test(values.run)) throw new Error("--run 只接受数字运行编号");
  const remote = /github\.com[/:]([\w.-]+\/[\w.-]+?)(?:\.git)?$/.exec(capture("git", ["remote", "get-url", "origin"]));
  if (!remote) throw new Error("origin 不是 GitHub 仓库地址");

  const { id, jobs, newerSuccess } = await fetchFailedRun(remote[1], values.run);
  if (!id || jobs.length === 0) {
    console.log(id ? `运行 ${id} 没有失败任务。` : "最近 20 次完成的 CI 没有失败。");
    return true;
  }
  const { plan: found, node, manual, truncated } = collectFailures(jobs);
  const plan = validatePlan({ ...found, count: values.count ?? null, seconds: values.seconds ?? null });
  console.log(`运行 ${id}：https://github.com/${remote[1]}/actions/runs/${id}`);
  if (newerSuccess) console.log("注意：这次失败之后已有成功的运行，问题可能已修好。");
  for (const platform of PLATFORMS) {
    for (const { binary, name } of plan[platform].tests) console.log(`  [${platform}] ${binary} ${name}`);
  }
  for (const file of plan.browser) console.log(`  [浏览器] ${file}`);
  for (const file of node) console.log(`  [前端单测] ${file}`);
  for (const { job, title, path } of manual) console.log(`  [需手动处理] ${job}：${title}${path ? `（${path}）` : ""}`);
  for (const job of truncated) console.log(`注意：GitHub 每步最多保留 10 条标注，${job} 的失败可能没有列全。`);
  if (manual.length > 0) {
    console.log("需手动处理的失败没有可重复跑的用例名。编译错误修好后，可用尾注 CI-Fix-Package: <平台> <包名> 复验整包。");
  }

  let ok = true;
  if (!values.list) {
    const options = { count: plan.count, seconds: plan.seconds ?? LOCAL_SECONDS };
    const here = { darwin: "macos", win32: "windows" }[process.platform];
    if (PLATFORMS.some((p) => p !== here && hasRust(plan[p]))) console.log("\n部分失败来自其他平台，本机通过不能代表该平台通过。");
    const target = { tests: PLATFORMS.flatMap((p) => plan[p].tests), packages: [], all: false };
    if (hasRust(target)) ok = await runSteps(target, options, false);
    if (plan.browser.length > 0) ok = runBrowser(plan.browser, options) && ok;
    if (node.length > 0) ok = spawnSync(process.execPath, ["--test", ...node], { cwd: REPO_ROOT, stdio: "inherit" }).status === 0 && ok;
  }
  if (!ok) console.log("\n本机已复现失败，先修好再推复验分支。");
  else if (!isEmptyPlan(plan)) printNextStep(plan, id);
  return ok && (values.list || manual.length === 0);
}

function changedPlan() {
  const files = capture("git", ["-c", "core.quotePath=false", "diff", "--name-only", "--no-renames", "origin/main...HEAD"]).split("\n").filter(Boolean);
  const { packages, workspace_root: root } = JSON.parse(capture("cargo", ["metadata", "--locked", "--no-deps", "--format-version", "1"]));
  const dirs = new Map(packages.map((pkg) => [dirname(pkg.manifest_path).slice(root.length + 1), pkg.name]));
  const { plan, skipped } = planFromChanges(files, dirs);
  if (skipped.length > 0) console.log(`::warning title=未复验的改动::${skipped.length} 个改动文件不对应 Rust 包或浏览器测试，留给 main 全量检查`);
  return plan;
}

function planForWorkflow() {
  const plan = process.env.GITHUB_EVENT_NAME === "workflow_dispatch"
    ? planFromInputs(JSON.parse(process.env.CI_FIX_INPUTS))
    : parseTrailers(capture("git", ["log", "-1", "--format=%B"])) ?? changedPlan();
  if (isEmptyPlan(plan)) throw new Error("没有可复验的内容。请运行 node scripts/ci-fix.mjs，按打印的命令推送");
  console.log(formatTrailers(plan).join("\n"));
  const rust = rustMatrix(plan);
  appendFileSync(process.env.GITHUB_OUTPUT, `plan=${JSON.stringify(plan)}\nrust=${rust.length > 0}\nmatrix=${JSON.stringify({ include: rust })}\nbrowser=${plan.browser.length > 0}\n`);
  return true;
}

async function runForWorkflow(command) {
  const plan = validatePlan(JSON.parse(process.env.CI_FIX_PLAN));
  const options = { count: plan.count, seconds: plan.seconds ?? DEFAULT_CI_SECONDS };
  if (command === "browser") return runBrowser(plan.browser, options);
  const { platform, runner, total } = JSON.parse(process.env.CI_FIX_TARGET);
  return runSteps(plan[platform], { ...options, shard: { index: runner, total } }, true);
}

async function main(argv) {
  if (argv[0] === "plan") return planForWorkflow();
  if (argv[0] === "run" || argv[0] === "browser") return runForWorkflow(argv[0]);
  return local(argv);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    if (!(await main(process.argv.slice(2)))) process.exitCode = 1;
  } catch (error) {
    console.error(error.message);
    process.exitCode = 2;
  }
}
