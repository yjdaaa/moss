// CI 失败复验的数据与校验：解析失败标注、提交尾注、手动输入，生成 nextest 参数。只做纯计算，不联网、不启动进程。
import { posix } from "node:path";

import { stripAnsi } from "./github-annotations.mjs";

export const PLATFORMS = Object.freeze(["macos", "windows"]);
// 每个平台同时用几台机器重复跑。免费账户最多并行 5 个 macOS 任务。
export const TARGETED_RUNNERS = 3;
export const WORKSPACE_SHARDS = Object.freeze({ macos: 3, windows: 2 });
export const DEFAULT_CI_SECONDS = 120;
const WORKSPACE_ROUNDS = 3;
const MAX_ENTRIES = 50;
const GITHUB_ANNOTATIONS_PER_STEP = 10;

// 名称只收 Rust 标识符能用的字符，开头不能是 -，因此既不会被当成命令行选项，也不需要在过滤条件里转义。
const PACKAGE_RE = /^[A-Za-z0-9_][\w-]*$/;
const BINARY_ID_RE = /^[A-Za-z0-9_][\w-]*(?:::(?:(?:bin|example|bench)\/)?[A-Za-z0-9_][\w-]*)?$/;
const TEST_NAME_RE = /^[\p{L}\p{N}_]+(?:::[\p{L}\p{N}_]+)*$/u;
const BROWSER_FILE_RE = /^[A-Za-z0-9_][\w-]*\.(?:browser|smoke)\.mjs$/;
const NODE_TEST_RE = /^(?:frontend|scripts)\/tests\/[A-Za-z0-9_][\w.-]*\.test\.mjs$/;
const NEXTEST_TITLE_RE = /^(\S+) (\S+?)(?: \([A-Z][A-Z0-9-]*\))?$/;

export const emptyPlan = () => ({
  macos: { tests: [], packages: [], all: false },
  windows: { tests: [], packages: [], all: false },
  browser: [],
  count: null,
  seconds: null,
});

function check(value, pattern, label) {
  if (typeof value !== "string" || !pattern.test(value)) throw new Error(`${label}格式不合法：${JSON.stringify(value)}`);
  return value;
}

function boundedInt(raw, min, max, label) {
  const text = String(raw).trim();
  const value = Number(text);
  if (!/^\d+$/.test(text) || value < min || value > max) throw new Error(`${label}须为 ${min}～${max} 的整数：${JSON.stringify(raw)}`);
  return value;
}

/** 校验并去重整份计划。工作流各任务之间传递后要再过一次，不信任上游输出。 */
export function validatePlan(raw) {
  const plan = emptyPlan();
  for (const platform of PLATFORMS) {
    const source = raw[platform];
    const tests = new Map();
    for (const item of source.tests) {
      const binary = check(item.binary, BINARY_ID_RE, "测试程序名");
      const name = check(item.name, TEST_NAME_RE, "测试名");
      tests.set(`${binary} ${name}`, { binary, name });
    }
    plan[platform] = {
      tests: [...tests.values()],
      packages: [...new Set(source.packages.map((name) => check(name, PACKAGE_RE, "包名")))],
      all: source.all === true,
    };
  }
  plan.browser = [...new Set(raw.browser.map((file) => check(file, BROWSER_FILE_RE, "浏览器测试文件名")))];
  if (raw.count !== null) plan.count = boundedInt(raw.count, 1, 2000, "次数");
  if (raw.seconds !== null) plan.seconds = boundedInt(raw.seconds, 5, 1800, "秒数");
  for (const list of [...PLATFORMS.flatMap((p) => [plan[p].tests, plan[p].packages]), plan.browser]) {
    if (list.length > MAX_ENTRIES) throw new Error(`单类条目最多 ${MAX_ENTRIES} 个，收到 ${list.length} 个`);
  }
  return plan;
}

export function hasRust(target) {
  return target.all || target.tests.length > 0 || target.packages.length > 0;
}

export function isEmptyPlan(plan) {
  return !PLATFORMS.some((p) => hasRust(plan[p])) && plan.browser.length === 0;
}

function jobPlatform(name) {
  if (/^windows\b/.test(name)) return "windows";
  if (/^(?:macos\b|rust-lint\b)/.test(name)) return "macos";
  return null;
}

/**
 * 从失败任务与标注提取复验内容。
 * plan 是能按用例重复跑的部分；node 是前端单测文件；manual 是编译失败、文档测试等没有 nextest 用例名的失败。
 */
export function collectFailures(jobs) {
  const plan = emptyPlan();
  const node = new Set();
  const manual = [];
  const truncated = [];
  for (const { name: job, annotations } of jobs) {
    const failures = annotations.filter((a) => a.annotation_level === "failure" && a.title);
    if (failures.length >= GITHUB_ANNOTATIONS_PER_STEP) truncated.push(job);
    if (failures.length === 0) manual.push({ job, title: "没有失败标注，需打开运行页面看日志", path: "" });
    const platform = jobPlatform(job);
    for (const { title, path } of failures) {
      const browser = /^tests\/(\S+) /.exec(title);
      if (browser && BROWSER_FILE_RE.test(browser[1])) {
        plan.browser.push(browser[1]);
        continue;
      }
      if (NODE_TEST_RE.test(path)) {
        node.add(path);
        continue;
      }
      const rust = NEXTEST_TITLE_RE.exec(title);
      if (platform && rust && BINARY_ID_RE.test(rust[1]) && TEST_NAME_RE.test(rust[2])) {
        plan[platform].tests.push({ binary: rust[1], name: rust[2] });
      } else {
        manual.push({ job, title, path: path === ".github" ? "" : path });
      }
    }
  }
  return { plan: validatePlan(plan), node: [...node], manual, truncated };
}

const TRAILER_RE = /^CI-Fix-([A-Za-z]+):\s*(.*?)\s*$/;

function platformsOf(word) {
  if (word === "all") return PLATFORMS;
  if (PLATFORMS.includes(word)) return [word];
  throw new Error(`平台只能是 macos、windows 或 all：${JSON.stringify(word)}`);
}

function addRust(plan, kind, value) {
  const words = value.split(/\s+/);
  if (words.length !== (kind === "tests" ? 3 : 2)) throw new Error(`复验条目字段数不对：${JSON.stringify(value)}`);
  for (const platform of platformsOf(words[0])) {
    if (kind === "tests") plan[platform].tests.push({ binary: words[1], name: words[2] });
    else if (words[1] === "*") plan[platform].all = true;
    else plan[platform].packages.push(words[1]);
  }
}

/** 解析提交信息里的 CI-Fix-* 尾注。没有任何尾注时返回 null，拼错的键直接报错，避免悄悄漏跑。 */
export function parseTrailers(message) {
  const plan = emptyPlan();
  let found = false;
  for (const line of message.split(/\r?\n/)) {
    const match = TRAILER_RE.exec(line);
    if (!match) continue;
    found = true;
    const [, key, value] = match;
    if (key === "Test") addRust(plan, "tests", value);
    else if (key === "Package") addRust(plan, "packages", value);
    else if (key === "Browser") plan.browser.push(value);
    else if (key === "Count") plan.count = value;
    else if (key === "Seconds") plan.seconds = value;
    else throw new Error(`不认识的尾注 CI-Fix-${key}`);
  }
  if (!found) return null;
  const valid = validatePlan(plan);
  if (isEmptyPlan(valid)) throw new Error("尾注没有写明要复验的用例、包或浏览器文件");
  return valid;
}

export function formatTrailers(plan) {
  const lines = [];
  for (const platform of PLATFORMS) {
    const { tests, packages, all } = plan[platform];
    for (const { binary, name } of tests) lines.push(`CI-Fix-Test: ${platform} ${binary} ${name}`);
    for (const name of packages) lines.push(`CI-Fix-Package: ${platform} ${name}`);
    if (all) lines.push(`CI-Fix-Package: ${platform} *`);
  }
  for (const file of plan.browser) lines.push(`CI-Fix-Browser: ${file}`);
  if (plan.count !== null) lines.push(`CI-Fix-Count: ${plan.count}`);
  if (plan.seconds !== null) lines.push(`CI-Fix-Seconds: ${plan.seconds}`);
  return lines;
}

/** 手动触发：条目用逗号分隔。用例、包、浏览器文件都不填时压测整个工作区。 */
export function planFromInputs({ platform, tests, packages, browser, count, seconds }) {
  const split = (text) => text.split(",").map((item) => item.trim()).filter(Boolean);
  const plan = emptyPlan();
  const rust = [...split(tests).map((v) => ["tests", v]), ...split(packages).map((v) => ["packages", v])];
  for (const [kind, value] of rust) addRust(plan, kind, `${platform} ${value}`);
  plan.browser = split(browser);
  if (count.trim()) plan.count = count;
  if (seconds.trim()) plan.seconds = seconds;
  if (rust.length === 0 && plan.browser.length === 0) {
    addRust(plan, "packages", `${platform} *`);
    // 整个工作区一轮就超过默认秒数，按时间停会只跑一轮。
    if (plan.count === null && plan.seconds === null) plan.count = WORKSPACE_ROUNDS;
  }
  return validatePlan(plan);
}

/**
 * 没写尾注时按改动推导，两个平台都跑改动包的测试。
 * packageDirs 把仓库内目录映射到包名；认不出归属的 Rust 改动退回整个工作区。
 */
export function planFromChanges(files, packageDirs) {
  const plan = emptyPlan();
  const skipped = [];
  let all = false;
  const packages = new Set();
  for (const file of files) {
    const dir = [...packageDirs.keys()].find((d) => file.startsWith(`${d}/`));
    if (dir) packages.add(packageDirs.get(dir));
    else if (/^(?:Cargo\.(?:toml|lock)|rust-toolchain|\.config\/|\.cargo\/)/.test(file)) all = true;
    else if (posix.dirname(file) === "frontend/tests" && BROWSER_FILE_RE.test(posix.basename(file))) plan.browser.push(posix.basename(file));
    else skipped.push(file);
  }
  for (const platform of PLATFORMS) {
    plan[platform].all = all;
    if (!all) plan[platform].packages = [...packages];
  }
  return { plan: validatePlan(plan), skipped };
}

/** 工作流矩阵。指定用例时多台机器各自重复，整个工作区时改为分片。 */
export function rustMatrix(plan) {
  return PLATFORMS.filter((p) => hasRust(plan[p])).flatMap((platform) => {
    const { all, tests, packages } = plan[platform];
    const total = all ? WORKSPACE_SHARDS[platform] : TARGETED_RUNNERS;
    const names = [...packages, ...tests.map((t) => t.binary.split("::")[0])];
    // 只有这几个包的测试读取真实前端产物，其余只要求目录存在。
    const frontend = all || names.some((name) => ["laser-api", "moss-desktop", "moss-host"].includes(name));
    return Array.from({ length: total }, (_, i) => ({ platform, runner: i + 1, total, frontend }));
  });
}

function buildArgs({ all, tests, packages }) {
  if (all) return ["--workspace"];
  const names = new Set([...packages, ...tests.map((t) => t.binary.split("::")[0])]);
  return [...names].flatMap((name) => ["-p", name]);
}

export function exactFilter(tests) {
  return tests.map((t) => `(binary_id(=${t.binary}) & test(=${t.name}))`).join(" | ");
}

/** 失败用例所在模块，让它和同伴按仓库的 nextest 并发配置一起跑，复现完整 CI 里的抢核。 */
export function moduleFilter(tests) {
  const parts = tests.map(({ binary, name }) => {
    const cut = name.lastIndexOf("::");
    return cut < 0 ? `binary_id(=${binary})` : `(binary_id(=${binary}) & test(/^${name.slice(0, cut)}::/))`;
  });
  return [...new Set(parts)].join(" | ");
}

/**
 * 生成 nextest 的参数数组，调用方必须原样传给子进程，不经过 shell。
 * 固定 --retries 0：重试后通过也是不稳定。
 */
export function nextestSteps(target, { count, seconds, shard = null }) {
  const base = ["nextest", "run", ...buildArgs(target), "--retries", "0"];
  const quiet = ["--status-level=fail", "--final-status-level=slow"];
  const forSeconds = (value) => ["--stress-duration", `${value}s`];
  const repeat = count === null ? forSeconds(seconds) : ["--stress-count", String(count)];
  const steps = [];
  if (target.tests.length > 0) {
    steps.push({ label: "失败用例单独重复", args: [...base, "-E", exactFilter(target.tests), ...repeat, ...quiet] });
    steps.push({
      label: "同模块用例一起重复",
      args: [...base, "-E", moduleFilter(target.tests), ...forSeconds(Math.ceil(seconds / 2)), "--no-fail-fast", ...quiet],
    });
  }
  if (target.all || target.packages.length > 0) {
    const filter = target.all ? "all()" : target.packages.map((name) => `package(=${name})`).join(" | ");
    const partition = target.all && shard ? ["--partition", `slice:${shard.index}/${shard.total}`] : [];
    steps.push({ label: target.all ? "整个工作区重复" : "整包重复", args: [...base, "-E", filter, ...partition, ...repeat, "--no-fail-fast", ...quiet] });
  }
  return steps;
}

/** 从 nextest 输出取重复轮数，用来说明这次通过能证明到什么程度。 */
export function stressSummary(output) {
  const match = /Summary \[[^\]]*\]\s+(\d+)(?:\/\d+)? stress run iterations?: (.+)/.exec(stripAnsi(output));
  return match && { iterations: Number(match[1]), result: match[2].trim() };
}

/** 接口超限时说明恢复时间；其他错误给出状态码。 */
export function describeApiError(status, headers, now = Date.now()) {
  const retryAfter = Number(headers.get("retry-after"));
  const exhausted = headers.get("x-ratelimit-remaining") === "0";
  if ((status === 403 || status === 429) && (exhausted || retryAfter > 0)) {
    const waitMs = retryAfter > 0 ? retryAfter * 1000 : Number(headers.get("x-ratelimit-reset")) * 1000 - now;
    const minutes = Math.max(1, Math.ceil(waitMs / 60_000));
    return `GitHub 接口请求次数已用完，约 ${minutes} 分钟后恢复。匿名每小时 60 次，可设置 GITHUB_TOKEN 提高额度。`;
  }
  if (status === 404) return "GitHub 接口返回 404：运行编号不存在，或仓库不可匿名读取。";
  return `GitHub 接口返回 ${status}`;
}
