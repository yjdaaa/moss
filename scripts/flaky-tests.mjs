#!/usr/bin/env node
// 不稳定测试名单：CI 上第一次失败、重跑后才通过的测试（规则见 docs/developer/packaging-install.md §7）。
//   node scripts/flaky-tests.mjs [--runs N] [--repo 所有者/仓库]   列出 main 最近 N 次（默认 10）CI 的名单，查询失败退出码 1
//   node scripts/flaky-tests.mjs summarize                        ci.yml 的 flaky-summary 任务用：合成本次运行的名单
// 匿名接口每小时 60 次，查 N 次运行最多用 1 + 2N 次；设置 GH_TOKEN 可提高额度。
import { spawnSync } from "node:child_process";
import { appendFileSync, realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { describeApiError } from "./ci-fix-plan.mjs";
import { FLAKY_TITLE, githubAnnotation } from "./github-annotations.mjs";
import { githubJson } from "./release-prebuilt.mjs";

// ci.yml 里汇总任务的名字，查询时按它找名单。
export const SUMMARY_JOB = "flaky-summary";
const LIST_TITLE = "不稳定测试名单";
const INCOMPLETE_TITLE = "不稳定测试名单不完整";
const NONE = "没有";
const PAGE = 100;
const CHUNK_CHARS = 2800;
const OVERFLOW_RE = /^另有 \d+ 个$/;

/** 从各任务的标注取出不稳定测试，按平台和名称去重。 */
export function collectFlaky(jobs) {
  const found = new Map();
  for (const { name, annotations } of jobs) {
    // “macos-workspace / test (2)”“frontend-browser (3/8)” → 去掉分片
    const job = name.replace(/ [(/].*$/, "");
    for (const { title, message } of annotations) {
      if (!title?.startsWith(FLAKY_TITLE)) continue;
      const test = title.slice(FLAKY_TITLE.length);
      for (const entry of OVERFLOW_RE.test(test) ? message.split("\n") : [test]) found.set(`[${job}] ${entry}`, { job, test: entry });
    }
  }
  return [...found.values()];
}

async function pages(path, pick, getJson) {
  const all = [];
  for (let page = 1; ; page += 1) {
    const batch = pick(await getJson(`${path}${path.includes("?") ? "&" : "?"}per_page=${PAGE}&page=${page}`));
    all.push(...batch);
    if (batch.length < PAGE) return all;
  }
}

/** 本次运行的名单。包含之前的尝试：只重跑失败任务时，先前那次记下的也不能丢。 */
export async function summarizeRun({ repo, runId }, getJson) {
  const jobs = await pages(`/repos/${repo}/actions/runs/${runId}/jobs?filter=all`, (body) => body.jobs, getJson);
  const done = jobs.filter((job) => job.status === "completed" && job.conclusion !== "skipped" && job.name !== SUMMARY_JOB);
  return collectFlaky(await Promise.all(done.map(async ({ id, name }) => (
    { name, annotations: await pages(`/repos/${repo}/check-runs/${id}/annotations`, (body) => body, getJson) }))));
}

/** 名单写成标注，每行一个“[任务] 测试名”，过长时分成几条。 */
export function summaryAnnotations(flaky) {
  if (flaky.length === 0) return [githubAnnotation("notice", "", LIST_TITLE, NONE)];
  const chunks = [""];
  for (const { job, test } of flaky) {
    const line = `[${job}] ${test}\n`;
    if (chunks.at(-1) && chunks.at(-1).length + line.length > CHUNK_CHARS) chunks.push("");
    chunks[chunks.length - 1] += line;
  }
  return chunks.map((chunk) => githubAnnotation("warning", "", LIST_TITLE, chunk));
}

/** 最近几次 CI 的名单。没有名单或名单不完整的运行单独列出，不当作“没有”。 */
export async function recentFlaky({ repo, runs: count }, getJson) {
  const query = new URLSearchParams({ branch: "main", event: "push", status: "completed", per_page: String(count) });
  const { workflow_runs: runs } = await getJson(`/repos/${repo}/actions/workflows/ci.yml/runs?${query}`);
  const results = await Promise.all(runs.map(async (run) => {
    const { check_runs: [job] } = await getJson(`/repos/${repo}/check-suites/${run.check_suite_id}/check-runs?check_name=${SUMMARY_JOB}`);
    const annotations = job?.output.annotations_count > 0 ? await getJson(`/repos/${repo}/check-runs/${job.id}/annotations?per_page=${PAGE}`) : [];
    const lists = annotations.filter((item) => item.title === LIST_TITLE);
    const entries = lists.flatMap((item) => item.message.split("\n")).map((line) => /^\[([^\]]+)\] (.+)$/.exec(line)).filter(Boolean);
    return { run, known: lists.length > 0, entries };
  }));
  const tests = new Map();
  // 接口按时间从新到旧返回，第一次遇到的就是最近一次
  for (const { run, entries } of results) {
    for (const [, job, test] of entries) {
      const item = tests.get(test) ?? { test, runs: new Set(), jobs: new Set(), latest: run.html_url };
      item.runs.add(run.id);
      item.jobs.add(job);
      tests.set(test, item);
    }
  }
  return {
    checked: results.filter((item) => item.known).length,
    unknown: results.filter((item) => !item.known).map((item) => item.run.html_url),
    tests: [...tests.values()]
      .map((item) => ({ ...item, runs: item.runs.size, jobs: [...item.jobs] }))
      .sort((a, b) => b.runs - a.runs),
  };
}

export function formatRecent({ checked, unknown, tests }) {
  const lines = [];
  if (checked > 0) {
    lines.push(`main 最近 ${checked} 次有名单的 CI，重跑后才通过的测试：${tests.length === 0 ? NONE : `${tests.length} 个`}`);
  }
  for (const { test, runs, jobs, latest } of tests) lines.push(`  ${runs} 次  ${test}（${jobs.join("、")}） 最近：${latest}`);
  if (unknown.length > 0) {
    lines.push(`另有 ${unknown.length} 次 CI 没有名单（早于此功能，或汇总任务没有完成），不代表没有不稳定测试。最近：${unknown[0]}`);
  }
  if (lines.length === 0) lines.push("main 上没有已完成的 CI 记录");
  return lines.join("\n");
}

function explain(error) {
  return error.cause instanceof Response ? describeApiError(error.cause.status, error.cause.headers) : error.message;
}

function writeSummary(text) {
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `### ${LIST_TITLE}\n\n${text}\n`);
}

// 不能让 CI 变红，所以失败时也正常退出，但明写没有收集到。
async function summarize() {
  try {
    const flaky = await summarizeRun({ repo: process.env.GITHUB_REPOSITORY, runId: process.env.GITHUB_RUN_ID }, githubJson);
    for (const line of summaryAnnotations(flaky)) console.log(line);
    writeSummary(flaky.map(({ job, test }) => `- \`${test}\`（${job}）`).join("\n") || NONE);
  } catch (error) {
    const text = `没有收集到本次的名单：${explain(error)}`;
    console.log(githubAnnotation("warning", "", INCOMPLETE_TITLE, text));
    writeSummary(text);
  }
}

function originRepo() {
  const { stdout } = spawnSync("git", ["config", "--get", "remote.origin.url"], { encoding: "utf8" });
  const match = /github\.com[/:]([\w.-]+\/[\w.-]+?)(?:\.git)?\s*$/.exec(stdout);
  if (!match) throw new Error("origin 不是 GitHub 仓库地址，请用 --repo 指定");
  return match[1];
}

async function list(values) {
  try {
    const runs = Number(values.runs);
    if (!Number.isInteger(runs) || runs < 1 || runs > 50) throw new Error(`--runs 须为 1～50 的整数：${values.runs}`);
    const text = formatRecent(await recentFlaky({ repo: values.repo ?? originRepo(), runs }, githubJson));
    console.log(text);
    writeSummary(text);
  } catch (error) {
    const text = `查询失败，不知道有没有不稳定测试：${explain(error)}`;
    console.log(process.env.GITHUB_ACTIONS === "true" ? githubAnnotation("warning", "", LIST_TITLE, text) : text);
    process.exitCode = 1;
  }
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const { positionals, values } = parseArgs({
    allowPositionals: true,
    options: { runs: { type: "string", default: "10" }, repo: { type: "string" } },
  });
  if (positionals[0] === "summarize") await summarize();
  else await list(values);
}
