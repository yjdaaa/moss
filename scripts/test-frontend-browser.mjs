#!/usr/bin/env node
// 统一运行 frontend/tests/ 下的全部 Playwright 浏览器交互测试（*.browser.mjs 与 *.smoke.mjs）。
// 用法：
//   node scripts/test-frontend-browser.mjs [--jobs N] [--shard i/N] [--no-retry] [--filter <子串>] [测试文件名...]
// 在 GitHub Actions 上，与安全无关的失败文件最后各重跑一次，通过则放行并写不稳定标注（browser-retry.mjs）；--no-retry 关闭。
// 环境变量：
//   MOSS_BROWSER_JOBS=N               并发数（本地非 CI macOS 单独跑默认 6，verify/CI/非 Mac 默认 4；--jobs 优先）
//   MOSS_BROWSER_SHARD=i/N            分片编号/总分片数（1-based，按耗时均衡装箱，--shard 优先）
//   MOSS_BROWSER_SHARED=0             关闭共享 Vite+Chromium 服务（默认开启）
//   PLAYWRIGHT_CHANNEL=chrome|msedge  显式指定浏览器通道；未设置时 Windows 用 msedge，
//                                     macOS 若未安装 Playwright 内置 Chromium 则自动回退本机 Chrome。
import { execFile, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { browserRetryBlock } from "./browser-retry.mjs";
import { flakyAnnotations, githubErrorAnnotation } from "./github-annotations.mjs";

export const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const FRONTEND_DIR = join(REPO_ROOT, "frontend");
const TESTS_DIR = join(FRONTEND_DIR, "tests");
const BROWSER_TEST_TIMEOUT_MS = 300_000;
// 模型配置仍有多次重载和计时器，保留原超时上限。拆出的设备组使用普通测试的上限。
export const BROWSER_TEST_TIMEOUT_OVERRIDES = new Map([
  ["tests/voice-center.browser.mjs", 420_000],
]);
const BROWSER_CLEANUP_GRACE_MS = 2000;
export const DEFAULT_BROWSER_JOBS = 4;
export const MACOS_STANDALONE_BROWSER_JOBS = 6;
export const VERIFY_BROWSER_ENV_KEY = "MOSS_VERIFY_BROWSER";
// 上次各测试耗时，用来让慢测试先起跑（最长任务优先），避免最慢的一项排在末尾拖长总时长。
const DURATIONS_FILE = join(REPO_ROOT, "target", "verify-logs", "browser-durations.json");
// 共享 Vite 与每条执行线回退用的依赖缓存根目录（frontend/vite.config.mjs 读 MOSS_VITE_CACHE_DIR）：
// 共享模式下所有子测试复用 target/vite-cache/shared；未迁移或独立启 Vite 的测试仍按 lane 隔离缓存，互不改写。
const VITE_CACHE_ROOT = join(REPO_ROOT, "target", "vite-cache");
const SHARED_VITE_CACHE_DIR = join(VITE_CACHE_ROOT, "shared");
// 打开 /twin（Three.js PBR + 2048² 软阴影 + 等离子背景 WebGL）的测试始终彼此互斥，
// 避免无头软件 WebGL（SwiftShader）并发争抢渲染线程导致掉帧或急停计时抖动。
export const WEBGL_EXCLUSIVE_BROWSER_TESTS = new Set([
  "tests/twin-render.browser.mjs",
  "tests/layered-s4.browser.mjs",
  "tests/twin-estop.browser.mjs",
  "tests/phone-twin.browser.mjs",
  "tests/twin-sheet.browser.mjs",
  "tests/csp-headers.browser.mjs",
]);
// 在 2-vCPU CI（jobs <= 2）上，语音中心的两个分组都要避开 WebGL 渲染高峰。
export const LOW_CONCURRENCY_EXCLUSIVE_BROWSER_TESTS = new Set([
  "tests/voice-center.browser.mjs",
  "tests/voice-center-devices.browser.mjs",
]);
// 保留完整低并发互斥集合导出，维持既有测试契约。
export const EXCLUSIVE_BROWSER_TESTS = new Set([
  ...WEBGL_EXCLUSIVE_BROWSER_TESTS,
  ...LOW_CONCURRENCY_EXCLUSIVE_BROWSER_TESTS,
]);

// 使用 page.mouse 持续拖拽或含 1.5s 急停墙钟 / rAF 帧率断言的测试：
// 共享 Chromium 进程下并发上下文会互相抢占指针焦点、计时器与 IPC；仍复用共享 Vite，仅独立启动浏览器进程。
// WebGL 测试通过 isSolo（低并发）和共享 BrowserServer 的热 GPU 缓存运行，避免每次冷启动重编着色器与角度回读超时。
export const ISOLATED_BROWSER_PROCESS_TESTS = new Set([
  "tests/workbench-layout.browser.mjs",
  "tests/dialog-estop-press.browser.mjs",
]);

// 2-vCPU CI（jobs <= 2）上必须独占全部槽位运行的测试：软件 WebGL 3D 测试 + 含墙钟/rAF 严格断言的急停测试。
export const SOLO_LOW_CONCURRENCY_BROWSER_TESTS = new Set([
  ...WEBGL_EXCLUSIVE_BROWSER_TESTS,
  "tests/dialog-estop-press.browser.mjs",
]);

// 无头 Ubuntu CI 实测耗时参考（ms），用于 --shard i/N 的确定性 LPT 均衡装箱（所有分片机零状态达成严格互斥完备划分）。
export const DEFAULT_SHARD_WEIGHT_MS = 20_000;
export const CI_SHARD_WEIGHT_HINTS_MS = Object.freeze({
  "tests/twin-sheet.browser.mjs": 240_000,
  "tests/phone-layout.browser.mjs": 152_000,
  "tests/dialog-estop.browser.mjs": 150_000,
  "tests/tablet-layout.browser.mjs": 131_000,
  "tests/twin-render.browser.mjs": 127_000,
  "tests/dialog-estop-desktop.browser.mjs": 110_000,
  "tests/dialog-estop-press.browser.mjs": 73_000,
  "tests/twin-estop.browser.mjs": 72_000,
  "tests/run-panel.browser.mjs": 71_000,
  "tests/phone-twin.browser.mjs": 70_000,
  "tests/voice-center-devices.browser.mjs": 66_000,
  "tests/tablet-draw-slow.browser.mjs": 88_000,
  "tests/voice-center.browser.mjs": 62_000,
  "tests/usability-layout.browser.mjs": 61_000,
  "tests/ai-providers.browser.mjs": 59_000,
  "tests/camera.browser.mjs": 48_000,
  "tests/voice-camera-access.browser.mjs": 44_000,
  "tests/ai-config-honesty.browser.mjs": 43_000,
  "tests/open-drop-search.browser.mjs": 43_000,
  "tests/split-layout.browser.mjs": 42_000,
  "tests/parts-v7.browser.mjs": 41_000,
  "tests/ai-source-switch.browser.mjs": 39_000,
  "tests/draw-ai-bar.browser.mjs": 39_000,
  "tests/shell-chrome.browser.mjs": 39_000,
  "tests/run-capsule.browser.mjs": 38_000,
  "tests/layered-s4.browser.mjs": 35_000,
  "tests/csp-headers.browser.mjs": 45_000,
});

/** 按并发数返回当前运行应彼此互斥的测试集合：低并发（jobs <= 2，如 2-vCPU CI）含 voice-center，高并发仅 WebGL 互斥。 */
export function resolveExclusiveBrowserTests(jobs = DEFAULT_BROWSER_JOBS) {
  return jobs <= 2 ? EXCLUSIVE_BROWSER_TESTS : WEBGL_EXCLUSIVE_BROWSER_TESTS;
}

/** 是否启用共享 Vite dev server + 共享 Playwright BrowserServer（默认开启；设 MOSS_BROWSER_SHARED=0 可强制关闭）。 */
export function wantsSharedBrowserServices(env = process.env) {
  return env.MOSS_BROWSER_SHARED !== "0";
}

/**
 * 启动测试池共用的 1 个只读 Vite dev server（不读写 frontend/dist）与 1 个 Playwright BrowserServer，
 * 消除每个测试文件重复冷启动 Vite 与 Chromium 的开销。调用方须在 finally 中调用返回的 close()。
 */
export async function startSharedBrowserServices({
  channel = undefined,
  cacheDir = SHARED_VITE_CACHE_DIR,
  frontendDir = FRONTEND_DIR,
  env = process.env,
} = {}) {
  const frontendRequire = createRequire(join(frontendDir, "package.json"));
  const { createServer } = await import(pathToFileURL(frontendRequire.resolve("vite")).href);
  const { createFixtureShellPlugin } = await import(pathToFileURL(join(frontendDir, "tests", "_harness.mjs")).href);
  const pw = env.PLAYWRIGHT_MODULE
    ? await import(pathToFileURL(env.PLAYWRIGHT_MODULE).href)
    : frontendRequire("playwright");

  const vite = await createServer({
    root: frontendDir,
    cacheDir,
    server: { host: "127.0.0.1", port: 0, strictPort: false },
    logLevel: "error",
    plugins: [createFixtureShellPlugin()],
  });

  let browserServer = null;
  let browserServerNo3d = null;
  try {
    await vite.listen();
    const viteUrl = vite.resolvedUrls?.local?.[0];
    if (!viteUrl) throw new Error("共享 Vite 服务未返回本地回环地址");

    // 预热入口、React、Three.js（孪生页懒加载依赖）与共享单组件夹具壳，确保冷缓存下所有优化依赖在并发子测试起跑前一次性就绪，避免 504 Outdated Optimize Dep。
    for (const relPath of ["", "src/main.jsx", "@id/react", "__moss_fixture.html", "src/features/twin/DeviceTwin.jsx"]) {
      const resp = await fetch(new URL(relPath, viteUrl));
      await resp.arrayBuffer();
    }

    let browserWs = "";
    let browserWsNo3d = "";
    if (typeof pw.chromium?.launchServer === "function") {
      browserServer = await pw.chromium.launchServer({
        headless: true,
        host: "127.0.0.1",
        ...(channel ? { channel } : {}),
      });
      browserWs = browserServer.wsEndpoint();
      // 供 openAppEnv({ webgl: false }) 等显式传入 --disable-3d-apis 的测试复用，避免无意启动 SwiftShader WebGL。
      browserServerNo3d = await pw.chromium.launchServer({
        headless: true,
        host: "127.0.0.1",
        args: ["--disable-3d-apis"],
        ...(channel ? { channel } : {}),
      });
      browserWsNo3d = browserServerNo3d.wsEndpoint();
    }

    let closed = false;
    const close = async () => {
      if (closed) return;
      closed = true;
      await Promise.allSettled([
        browserServer ? browserServer.close() : Promise.resolve(),
        browserServerNo3d ? browserServerNo3d.close() : Promise.resolve(),
        vite.close(),
      ]);
    };

    return { viteUrl, browserWs, browserWsNo3d, close };
  } catch (err) {
    await Promise.allSettled([
      browserServer ? browserServer.close() : Promise.resolve(),
      browserServerNo3d ? browserServerNo3d.close() : Promise.resolve(),
      vite.close(),
    ]);
    throw err;
  }
}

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

function isTruthyFlag(val) {
  const s = String(val ?? "").trim().toLowerCase();
  return s !== "" && s !== "0" && s !== "false";
}

export function isCiEnv(env = process.env) {
  return isTruthyFlag(env.CI) || isTruthyFlag(env.GITHUB_ACTIONS);
}

/** 并发数：CLI --jobs > MOSS_BROWSER_JOBS > 默认（本地非 CI macOS 单独运行默认 6，verify 调起、非 Mac 与 CI 默认 4）。 */
export function resolveJobs(cliJobs, env = process.env, platform = process.platform) {
  const raw = cliJobs ?? env.MOSS_BROWSER_JOBS;
  if (raw === undefined || String(raw).trim() === "") {
    if (platform === "darwin" && !isCiEnv(env) && !isTruthyFlag(env[VERIFY_BROWSER_ENV_KEY])) {
      return MACOS_STANDALONE_BROWSER_JOBS;
    }
    return DEFAULT_BROWSER_JOBS;
  }
  const trimmed = String(raw).trim();
  const n = Number(trimmed);
  if (!/^\d+$/.test(trimmed) || !Number.isSafeInteger(n) || n < 1) {
    throw new Error(`并发数必须是正整数: ${raw}`);
  }
  return n;
}

/** 解析分片规格（CLI --shard > MOSS_BROWSER_SHARD；格式 1-based `i/N`）。未配置时返回 null。 */
export function resolveShard(cliShard, env = process.env) {
  const raw = cliShard ?? env.MOSS_BROWSER_SHARD;
  if (raw === undefined || String(raw).trim() === "") return null;
  const trimmed = String(raw).trim();
  const match = /^(\d+)\/(\d+)$/.exec(trimmed);
  if (!match) {
    throw new Error(`分片格式必须为 i/N（如 1/8）: ${raw}`);
  }
  const index = Number(match[1]);
  const total = Number(match[2]);
  if (!Number.isSafeInteger(index) || !Number.isSafeInteger(total) || total < 1 || index < 1 || index > total) {
    throw new Error(`分片范围非法（须满足 1 <= i <= N）: ${raw}`);
  }
  return { index, total };
}

/**
 * 按确定性 LPT（最长耗时优先）装箱将测试文件均衡切分到 total 个分片，返回第 index（1-based）片的文件列表。
 * 独占槽位测试按 soloMultiplier 倍权重计入，使高耗时 WebGL / 急停计时用例优先分散到不同分片。
 */
export function selectShard(
  files,
  shard,
  { weights = CI_SHARD_WEIGHT_HINTS_MS, soloMultiplier = 2 } = {},
) {
  if (!shard || shard.total <= 1) return [...files];
  const weightOf = (rel) => {
    const base = weights[rel] ?? DEFAULT_SHARD_WEIGHT_MS;
    return SOLO_LOW_CONCURRENCY_BROWSER_TESTS.has(rel) ? base * soloMultiplier : base;
  };
  const ranked = [...files].sort((a, b) => weightOf(b) - weightOf(a) || (a < b ? -1 : a > b ? 1 : 0));
  const buckets = Array.from({ length: shard.total }, () => ({ load: 0, files: [] }));
  for (const rel of ranked) {
    let target = buckets[0];
    for (let i = 1; i < buckets.length; i += 1) {
      if (buckets[i].load < target.load) target = buckets[i];
    }
    target.files.push(rel);
    target.load += weightOf(rel);
  }
  return buckets[shard.index - 1].files;
}

export function parseArgs(argv) {
  const filters = [];
  let listOnly = false;
  let jobs;
  let shard;
  let retry = true;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--filter") {
      const val = argv[++i];
      if (!val) throw new Error("--filter 需要提供匹配子串");
      filters.push(val);
    } else if (arg.startsWith("--filter=")) {
      const val = arg.slice("--filter=".length);
      if (!val) throw new Error("--filter 需要提供匹配子串");
      filters.push(val);
    } else if (arg === "--jobs" || arg === "-j") {
      const val = argv[++i];
      if (!val) throw new Error("--jobs 需要提供并发数");
      jobs = val;
    } else if (arg.startsWith("--jobs=")) {
      const val = arg.slice("--jobs=".length);
      if (!val) throw new Error("--jobs 需要提供并发数");
      jobs = val;
    } else if (arg === "--shard") {
      const val = argv[++i];
      if (!val) throw new Error("--shard 需要提供分片参数 i/N");
      shard = val;
    } else if (arg.startsWith("--shard=")) {
      const val = arg.slice("--shard=".length);
      if (!val) throw new Error("--shard 需要提供分片参数 i/N");
      shard = val;
    } else if (arg === "--no-retry") {
      retry = false;
    } else if (arg === "--list") {
      listOnly = true;
    } else if (arg === "-h" || arg === "--help") {
      return { help: true, filters, listOnly, jobs, shard, retry };
    } else if (arg.startsWith("-")) {
      throw new Error(`未知参数: ${arg}`);
    } else {
      filters.push(arg);
    }
  }
  return { help: false, filters, listOnly, jobs, shard, retry };
}

/** 按上次耗时降序排列（无记录的按 fallbackMs 取值，默认 Infinity 保证新测试不被饿着），耗时相同保持原顺序。 */
export function orderByDuration(files, durations = {}, fallbackMs = Number.POSITIVE_INFINITY) {
  const cost = (f) => durations[f] ?? fallbackMs;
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

/**
 * 以最多 limit 个并发执行 worker(item, idx, lane)，结果按输入顺序返回；同一 lane 内任务串行；
 * isExclusive 为真的任务彼此互斥（可与普通任务并发）；isSolo 为真的任务独占全部并发槽位（适用于 2-vCPU CI 上的 SwiftShader 3D 测试）。
 */
export async function runPool(items, limit, worker, { isExclusive = () => false, isSolo = () => false } = {}) {
  const results = new Array(items.length);
  const pending = items.map((item, idx) => {
    const solo = Boolean(isSolo(item));
    return { item, idx, solo, exclusive: solo || Boolean(isExclusive(item)) };
  });
  let activeCount = 0;
  let exclusiveRunning = false;
  let soloRunning = false;
  const waiters = [];
  const notifyWaiters = () => {
    while (waiters.length > 0) waiters.shift()();
  };
  const waitForChange = () => new Promise((resolve) => waiters.push(resolve));
  const takeNext = () => {
    if (soloRunning) return null;
    const pos = pending.findIndex((entry) => {
      if (entry.solo) return activeCount === 0;
      if (entry.exclusive && exclusiveRunning) return false;
      return true;
    });
    if (pos === -1) return null;
    const [entry] = pending.splice(pos, 1);
    activeCount += 1;
    if (entry.exclusive) exclusiveRunning = true;
    if (entry.solo) soloRunning = true;
    return entry;
  };
  const lanes = Array.from({ length: Math.min(limit, items.length) }, async (_, lane) => {
    while (pending.length > 0) {
      const entry = takeNext();
      if (!entry) {
        if (pending.length === 0) return;
        await waitForChange();
        continue;
      }
      try {
        results[entry.idx] = await worker(entry.item, entry.idx, lane);
      } finally {
        activeCount -= 1;
        if (entry.exclusive) exclusiveRunning = false;
        if (entry.solo) soloRunning = false;
        notifyWaiters();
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
    console.log("用法：node scripts/test-frontend-browser.mjs [--list] [--jobs N] [--shard i/N] [--no-retry] [--filter <子串>] [文件名...]");
    return;
  }
  let jobs;
  let shard;
  try {
    jobs = resolveJobs(opts.jobs, process.env, process.platform);
    shard = resolveShard(opts.shard, process.env);
  } catch (err) {
    console.error(err.message);
    process.exitCode = 2;
    return;
  }

  const discovered = discoverBrowserTests(TESTS_DIR, opts.filters);
  if (discovered.length === 0) {
    console.error("未匹配到任何前端浏览器测试文件");
    process.exitCode = 1;
    return;
  }
  const files = selectShard(discovered, shard);
  if (files.length === 0) {
    console.log(`分片 ${shard.index}/${shard.total} 无待执行测试（总匹配 ${discovered.length} 项）`);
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
  const useShared = wantsSharedBrowserServices(process.env);
  const exclusiveTests = resolveExclusiveBrowserTests(jobs);
  let shared = null;
  let signalCleanupInstalled = false;
  const onSignal = async (signal) => {
    await shared?.close().catch(() => {});
    process.exit(signal === "SIGINT" ? 130 : 143);
  };

  const onActions = process.env.GITHUB_ACTIONS === "true";
  const failures = [];
  const flaky = [];
  const durations = loadDurations();
  const startedAll = Date.now();
  try {
    if (useShared) {
      shared = await startSharedBrowserServices({ channel });
      process.once("SIGINT", onSignal);
      process.once("SIGTERM", onSignal);
      signalCleanupInstalled = true;
      childEnv.MOSS_TEST_VITE_URL = shared.viteUrl;
      if (shared.browserWs) {
        childEnv.MOSS_TEST_BROWSER_WS = shared.browserWs;
      }
      if (shared.browserWsNo3d) {
        childEnv.MOSS_TEST_BROWSER_NO3D_WS = shared.browserWsNo3d;
      }
    }
    const modeNote = shared
      ? `，共享 Vite${shared.browserWs ? "+Chromium" : ""}`
      : "";
    const shardNote = shard ? `，分片 ${shard.index}/${shard.total}（共 ${discovered.length} 项）` : "";
    console.log(`==> 前端浏览器测试（${files.length} 项，并发 ${jobs}${shardNote}${channel ? `，channel=${channel}` : ""}${modeNote}）`);

    const scheduleDurations = { ...CI_SHARD_WEIGHT_HINTS_MS, ...durations };
    // 冷缓存（尚无本地 browser-durations.json，如 CI）用默认权重避免未列出的快测拿到 Infinity 挤在头部慢测前面；
    // 有本地实测记录时，新增未记录的测试仍按 Infinity 优先起跑。
    const fallbackMs = Object.keys(durations).length > 0 ? Number.POSITIVE_INFINITY : DEFAULT_SHARD_WEIGHT_MS;
    const runFile = async (rel, lane) => {
      const t0 = Date.now();
      const timeoutMs = resolveBrowserTestTimeout(rel);
      const testEnv = { ...childEnv, MOSS_VITE_CACHE_DIR: join(VITE_CACHE_ROOT, `lane-${lane}`) };
      if (ISOLATED_BROWSER_PROCESS_TESTS.has(rel)) {
        delete testEnv.MOSS_TEST_BROWSER_WS;
        delete testEnv.MOSS_TEST_BROWSER_NO3D_WS;
      }
      const res = await runBrowserTest(rel, testEnv, timeoutMs);
      const elapsedMs = Date.now() - t0;
      durations[rel] = elapsedMs;
      if (!res.timedOut && !res.error) {
        console.log(`  PASS ${rel} (${elapsedMs} ms)`);
        return null;
      }
      const reason = res.timedOut
        ? `超时，上限 ${timeoutMs / 1000} 秒`
        : `exit=${res.error.code ?? res.error.signal ?? "err"}`;
      console.error(`  FAIL ${rel} (${reason}, ${elapsedMs} ms)`);
      if (res.stdout?.trim()) console.error(res.stdout.trim());
      if (res.stderr?.trim()) console.error(res.stderr.trim());
      else if (res.error) console.error(res.error.message);
      return {
        rel, reason, timedOut: res.timedOut, timeoutMs,
        output: res.stderr || res.stdout || res.error?.message || "",
        allOutput: `${res.stdout}\n${res.stderr}`,
      };
    };
    const fail = ({ rel, reason, output }) => {
      if (onActions) console.log(githubErrorAnnotation(`frontend/${rel}`, `${rel} ${reason}`, output));
      failures.push(rel);
    };
    const retryable = [];
    const canRetry = (failure) => {
      if (!onActions || !opts.retry) return false;
      const run = { ...failure, output: failure.allOutput, elapsedMs: Date.now() - startedAll };
      const block = browserRetryBlock(failure.rel, run, { frontendDir: FRONTEND_DIR });
      if (block) console.log(`==> 不重跑 ${failure.rel}：${block}`);
      return !block;
    };
    await runPool(orderByDuration(files, scheduleDurations, fallbackMs), jobs, async (rel, _idx, lane) => {
      const failure = await runFile(rel, lane);
      if (!failure) return;
      if (canRetry(failure)) retryable.push(failure);
      else fail(failure);
    }, {
      isExclusive: (rel) => exclusiveTests.has(rel),
      // 2-vCPU CI（jobs <= 2）上软件 WebGL 与墙钟/rAF 严格断言测试必须独占槽位，避免与并行用例争抢双核
      isSolo: (rel) => jobs <= 2 && SOLO_LOW_CONCURRENCY_BROWSER_TESTS.has(rel),
    });
    for (const first of retryable) {
      // 前面的重跑可能已用掉时间，再确认一次
      if (!canRetry(first)) {
        fail(first);
        continue;
      }
      console.log(`==> 重跑一次 ${first.rel}`);
      const second = await runFile(first.rel, 0);
      if (second) fail(second);
      else flaky.push({ file: `frontend/${first.rel}`, title: first.rel, output: `${first.reason}\n${first.output}` });
    }
    for (const line of flakyAnnotations(flaky)) console.log(line);
  } finally {
    if (signalCleanupInstalled) {
      process.off("SIGINT", onSignal);
      process.off("SIGTERM", onSignal);
    }
    await shared?.close();
  }

  saveDurations(durations);
  const totalSec = ((Date.now() - startedAll) / 1000).toFixed(1);
  if (failures.length > 0) {
    console.error(`\n前端浏览器测试失败 ${failures.length}/${files.length}（${totalSec}s）：${failures.join(", ")}`);
    process.exitCode = 1;
    return;
  }
  const flakyNote = flaky.length > 0 ? `，其中 ${flaky.length} 个重跑后才通过：${flaky.map((item) => item.title).join(", ")}` : "";
  console.log(`\n前端浏览器测试全部通过（${files.length}/${files.length}，${totalSec}s${flakyNote}）`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main();
}
