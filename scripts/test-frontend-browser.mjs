#!/usr/bin/env node
// 统一运行 frontend/tests/ 下的全部 Playwright 浏览器交互测试（*.browser.mjs 与 *.smoke.mjs）。
// 用法：
//   node scripts/test-frontend-browser.mjs [--jobs N] [--filter <子串>] [测试文件名...]
// 环境变量：
//   MOSS_BROWSER_JOBS=N               并发数（默认 4；--jobs 优先）
//   PLAYWRIGHT_CHANNEL=chrome|msedge  显式指定浏览器通道；未设置时 Windows 用 msedge，
//                                     macOS 若未安装 Playwright 内置 Chromium 则自动回退本机 Chrome。
import { execFile, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const FRONTEND_DIR = join(REPO_ROOT, "frontend");
const TESTS_DIR = join(FRONTEND_DIR, "tests");
const BROWSER_TEST_TIMEOUT_MS = 300_000;
// voice-center.browser.mjs 是 4000+ 行全链路回归套件（500+ 次状态化 IPC、多段 5s+ 定时器与多次重载），
// 本机独占耗时约 156–182s；单独放宽其超时上限，避免放宽其他测试的 300s 门槛。
export const BROWSER_TEST_TIMEOUT_OVERRIDES = new Map([
  ["tests/voice-center.browser.mjs", 420_000],
]);
const BROWSER_CLEANUP_GRACE_MS = 2000;
const DEFAULT_BROWSER_JOBS = 4;
// 上次各测试耗时，用来让慢测试先起跑（最长任务优先），避免最慢的一项排在末尾拖长总时长。
const DURATIONS_FILE = join(REPO_ROOT, "target", "verify-logs", "browser-durations.json");
// 每条执行线独占一份 Vite 依赖缓存（frontend/vite.config.mjs 读 MOSS_VITE_CACHE_DIR）：线内串行不争用，跨次运行保持预热，
// 也不与共用 node_modules 的其他工作区 / 会话互相改写。
const VITE_CACHE_ROOT = join(REPO_ROOT, "target", "vite-cache");
// 打开 /twin（Three.js PBR + 2048² 软阴影 + 等离子背景 WebGL）的测试与长耗时全链路 voice-center 互斥运行，
// 避免无头软件 WebGL（SwiftShader）争抢 2-vCPU CI 资源拖慢帧率、急停交互计时或将 voice-center 推过超时上限。
export const EXCLUSIVE_BROWSER_TESTS = new Set([
  "tests/twin-render.browser.mjs",
  "tests/layered-s4.browser.mjs",
  "tests/twin-estop.browser.mjs",
  "tests/voice-center.browser.mjs",
]);

/** 按测试文件返回超时毫秒数：默认 300s，超长全链路套件按显式覆写表取值。 */
export function resolveBrowserTestTimeout(rel) {
  return BROWSER_TEST_TIMEOUT_OVERRIDES.get(rel) ?? BROWSER_TEST_TIMEOUT_MS;
}

/** 发现 frontend/tests 下按字母序排列的全部浏览器交互测试文件（返回相对 frontend/ 的路径）。 */
export function discoverBrowserTests(testsDir = TESTS_DIR, filters = []) {
  const all = readdirSync(testsDir)
    .filter((name) => name.endsWith(".browser.mjs") || name.endsWith(".smoke.mjs"))
    .sort()
    .map((name) => `tests/${name}`);
  if (filters.length === 0) return all;
  return all.filter((rel) => filters.some((f) => rel.includes(f)));
}

/** 决定 Playwright 浏览器通道：显式环境变量优先，其次按平台回退本机可用浏览器。 */
export function resolvePlaywrightChannel(
  env = process.env,
  platform = process.platform,
  { hasBundledChromium = null, hasMacChrome = null } = {},
) {
  if (env.PLAYWRIGHT_CHANNEL) return env.PLAYWRIGHT_CHANNEL;
  if (platform === "win32") return "msedge";
  if (platform === "darwin") {
    const bundledOk = hasBundledChromium ?? checkBundledChromium(env);
    if (!bundledOk) {
      const chromeOk = hasMacChrome ?? existsSync("/Applications/Google Chrome.app");
      if (chromeOk) return "chrome";
    }
  }
  return undefined;
}

function checkBundledChromium(env) {
  try {
    const probe = spawnSync(
      process.execPath,
      [
        "--input-type=module",
        "-e",
        'import { chromium } from "playwright"; import { existsSync } from "node:fs"; process.exit(existsSync(chromium.executablePath()) ? 0 : 1);',
      ],
      { cwd: FRONTEND_DIR, env, stdio: "ignore", timeout: 10_000, killSignal: "SIGKILL" },
    );
    return probe.status === 0;
  } catch {
    return false;
  }
}

/** 并发数：--jobs 优先，其次 MOSS_BROWSER_JOBS，默认 4（每个测试各起独立 Vite 端口 0 与浏览器上下文，互不共享状态）。 */
export function resolveJobs(cliJobs, env = process.env) {
  const raw = cliJobs ?? env.MOSS_BROWSER_JOBS;
  if (raw === undefined || raw === "") return DEFAULT_BROWSER_JOBS;
  const n = Number(raw);
  if (!Number.isInteger(n) || n < 1) throw new Error(`并发数必须是正整数: ${raw}`);
  return n;
}

export function parseArgs(argv) {
  const filters = [];
  let listOnly = false;
  let jobs;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--filter") {
      const val = argv[++i];
      if (!val) throw new Error("--filter 需要提供匹配子串");
      filters.push(val);
    } else if (arg === "--jobs" || arg === "-j") {
      const val = argv[++i];
      if (!val) throw new Error("--jobs 需要提供并发数");
      jobs = val;
    } else if (arg === "--list") {
      listOnly = true;
    } else if (arg === "-h" || arg === "--help") {
      return { help: true, filters, listOnly, jobs };
    } else if (arg.startsWith("-")) {
      throw new Error(`未知参数: ${arg}`);
    } else {
      filters.push(arg);
    }
  }
  return { help: false, filters, listOnly, jobs };
}

/** 按上次耗时降序排列（无记录的排最前，保证新测试不被饿着），耗时相同保持原顺序。 */
export function orderByDuration(files, durations = {}) {
  const cost = (f) => durations[f] ?? Number.POSITIVE_INFINITY;
  return files.map((f, i) => [f, i]).sort((a, b) => cost(b[0]) - cost(a[0]) || a[1] - b[1]).map(([f]) => f);
}

function loadDurations() {
  try {
    return JSON.parse(readFileSync(DURATIONS_FILE, "utf8"));
  } catch {
    return {};
  }
}

function saveDurations(durations) {
  try {
    mkdirSync(dirname(DURATIONS_FILE), { recursive: true });
    writeFileSync(DURATIONS_FILE, `${JSON.stringify(durations, null, 2)}\n`);
  } catch {
    // 记录失败只影响下次排序
  }
}

/** 以最多 limit 个并发执行 worker(item, idx, lane)，结果按输入顺序返回；同一 lane 内任务串行；isExclusive 为真的任务彼此互斥。 */
export async function runPool(items, limit, worker, { isExclusive = () => false } = {}) {
  const results = new Array(items.length);
  const pending = items.map((item, idx) => ({ item, idx, exclusive: Boolean(isExclusive(item)) }));
  let exclusiveRunning = false;
  const takeNext = () => {
    const pos = pending.findIndex((entry) => !(entry.exclusive && exclusiveRunning));
    if (pos === -1) return null;
    const [entry] = pending.splice(pos, 1);
    if (entry.exclusive) exclusiveRunning = true;
    return entry;
  };
  const lanes = Array.from({ length: Math.min(limit, items.length) }, async (_, lane) => {
    while (true) {
      const entry = takeNext();
      if (!entry) return;
      try {
        results[entry.idx] = await worker(entry.item, entry.idx, lane);
      } finally {
        if (entry.exclusive) exclusiveRunning = false;
      }
    }
  });
  await Promise.all(lanes);
  return results;
}

export function runBrowserTest(file, env, timeoutMs = BROWSER_TEST_TIMEOUT_MS) {
  return new Promise((resolve) => {
    let timedOut = false;
    let forceKill;
    const child = execFile(process.execPath, [file], { cwd: FRONTEND_DIR, env, encoding: "utf8" }, (error, stdout, stderr) => {
      clearTimeout(deadline);
      clearTimeout(forceKill);
      resolve({ error, stdout, stderr, timedOut });
    });
    const deadline = setTimeout(() => {
      timedOut = true;
      // Unix 上先让 Playwright 的退出处理关闭浏览器，失去响应时再强制结束子测试。
      child.kill("SIGTERM");
      forceKill = setTimeout(() => child.kill("SIGKILL"), BROWSER_CLEANUP_GRACE_MS);
    }, timeoutMs);
  });
}

async function main() {
  let opts;
  try {
    opts = parseArgs(process.argv.slice(2));
  } catch (err) {
    console.error(err.message);
    process.exitCode = 2;
    return;
  }
  if (opts.help) {
    console.log("用法：node scripts/test-frontend-browser.mjs [--list] [--jobs N] [--filter <子串>] [文件名...]");
    return;
  }
  let jobs;
  try {
    jobs = resolveJobs(opts.jobs);
  } catch (err) {
    console.error(err.message);
    process.exitCode = 2;
    return;
  }

  const files = discoverBrowserTests(TESTS_DIR, opts.filters);
  if (files.length === 0) {
    console.error("未匹配到任何前端浏览器测试文件");
    process.exitCode = 1;
    return;
  }
  if (opts.listOnly) {
    for (const f of files) console.log(f);
    return;
  }

  const channel = resolvePlaywrightChannel(process.env, process.platform);
  const childEnv = { ...process.env };
  if (channel) {
    childEnv.PLAYWRIGHT_CHANNEL = channel;
  }
  console.log(`==> 前端浏览器测试（${files.length} 项，并发 ${jobs}${channel ? `，channel=${channel}` : ""}）`);

  const failures = [];
  const durations = loadDurations();
  const startedAll = Date.now();
  await runPool(orderByDuration(files, durations), jobs, async (rel, _idx, lane) => {
    const t0 = Date.now();
    const timeoutMs = resolveBrowserTestTimeout(rel);
    const res = await runBrowserTest(rel, { ...childEnv, MOSS_VITE_CACHE_DIR: join(VITE_CACHE_ROOT, `lane-${lane}`) }, timeoutMs);
    const elapsedMs = Date.now() - t0;
    durations[rel] = elapsedMs;
    if (!res.timedOut && !res.error) {
      console.log(`  PASS ${rel} (${elapsedMs} ms)`);
    } else {
      const reason = res.timedOut
        ? `超时，上限 ${timeoutMs / 1000} 秒`
        : `exit=${res.error.code ?? res.error.signal ?? "err"}`;
      console.error(`  FAIL ${rel} (${reason}, ${elapsedMs} ms)`);
      if (res.stdout?.trim()) console.error(res.stdout.trim());
      if (res.stderr?.trim()) console.error(res.stderr.trim());
      else if (res.error) console.error(res.error.message);
      failures.push(rel);
    }
  }, { isExclusive: (rel) => EXCLUSIVE_BROWSER_TESTS.has(rel) });

  saveDurations(durations);
  const totalSec = ((Date.now() - startedAll) / 1000).toFixed(1);
  if (failures.length > 0) {
    console.error(`\n前端浏览器测试失败 ${failures.length}/${files.length}（${totalSec}s）：${failures.join(", ")}`);
    process.exitCode = 1;
    return;
  }
  console.log(`\n前端浏览器测试全部通过（${files.length}/${files.length}，${totalSec}s）`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main();
}
