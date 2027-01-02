// 前端 Playwright 浏览器测试发现与跨平台通道选择测试。
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { BROWSER_TEST_TIMEOUT_OVERRIDES, CI_SHARD_WEIGHT_HINTS_MS, DEFAULT_BROWSER_JOBS, EXCLUSIVE_BROWSER_TESTS, ISOLATED_BROWSER_PROCESS_TESTS, LOW_CONCURRENCY_EXCLUSIVE_BROWSER_TESTS, MACOS_STANDALONE_BROWSER_JOBS, REPO_ROOT, SOLO_LOW_CONCURRENCY_BROWSER_TESTS, VERIFY_BROWSER_ENV_KEY, WEBGL_EXCLUSIVE_BROWSER_TESTS, discoverBrowserTests, isCiEnv, orderByDuration, parseArgs, resolveBrowserTestTimeout, resolveExclusiveBrowserTests, resolveJobs, resolvePlaywrightChannel, resolveShard, runBrowserTest, runPool, selectShard, wantsSharedBrowserServices } from "../test-frontend-browser.mjs";

test("发现仓库全部前端浏览器交互测试文件且无硬编码 Windows 路径", () => {
  const files = discoverBrowserTests();
  assert.ok(files.length >= 17, `预期至少 17 个前端浏览器测试，实际 ${files.length}`);
  assert.ok(files.includes("tests/voice-center.browser.mjs"));
  assert.ok(files.includes("tests/voice-center-devices.browser.mjs"));
  assert.ok(files.includes("tests/voice-center-render.smoke.mjs"));
  assert.ok(files.includes("tests/twin-render.browser.mjs"));
  assert.ok(!files.includes("tests/_harness.mjs"), "共用助手 _harness.mjs 不应被当成浏览器测试文件");
  assert.deepEqual(files, [...files].sort());

  const filtered = discoverBrowserTests(undefined, ["voice-center-render"]);
  assert.deepEqual(filtered, ["tests/voice-center-render.smoke.mjs"]);
  assert.deepEqual(discoverBrowserTests(undefined, ["ai-source-switch"]), [
    "tests/ai-source-switch-mix.browser.mjs",
    "tests/ai-source-switch-vision.browser.mjs",
    "tests/ai-source-switch.browser.mjs",
  ]);
});

test("浏览器通道选择遵循显式环境变量优先，按平台安全回退", () => {
  assert.equal(resolvePlaywrightChannel({ PLAYWRIGHT_CHANNEL: "chrome" }, "win32"), "chrome");
  assert.equal(resolvePlaywrightChannel({}, "win32"), "msedge");
  assert.equal(resolvePlaywrightChannel({}, "linux"), undefined);
  assert.equal(
    resolvePlaywrightChannel({}, "darwin", { hasBundledChromium: true, hasMacChrome: true }),
    undefined,
  );
  assert.equal(
    resolvePlaywrightChannel({}, "darwin", { hasBundledChromium: false, hasMacChrome: true }),
    "chrome",
  );
  assert.equal(
    resolvePlaywrightChannel({}, "darwin", { hasBundledChromium: false, hasMacChrome: false }),
    undefined,
  );
});

test("解析 --list、--filter、--jobs 与 --shard 参数（含等号形式）", () => {
  assert.deepEqual(parseArgs(["--list", "--filter", "twin"]), {
    help: false,
    filters: ["twin"],
    listOnly: true,
    jobs: undefined,
    shard: undefined,
    retry: true,
  });
  assert.equal(parseArgs(["--jobs", "2"]).jobs, "2");
  assert.equal(parseArgs(["-j", "6"]).jobs, "6");
  assert.equal(parseArgs(["--shard", "2/8"]).shard, "2/8");
  assert.deepEqual(parseArgs(["--jobs=6", "--shard=3/8", "--filter=tablet"]), {
    help: false,
    filters: ["tablet"],
    listOnly: false,
    jobs: "6",
    shard: "3/8",
    retry: true,
  });
  assert.throws(() => parseArgs(["--unknown"]), /未知参数/);
  assert.throws(() => parseArgs(["--jobs"]), /并发数/);
  assert.throws(() => parseArgs(["--jobs="]), /并发数/);
  assert.throws(() => parseArgs(["--shard"]), /分片/);
  assert.throws(() => parseArgs(["--shard="]), /分片/);
  assert.throws(() => parseArgs(["--filter="]), /匹配子串/);
});

test("--no-retry 关闭 CI 上的重跑", () => {
  assert.equal(parseArgs(["--no-retry", "camera"]).retry, false);
});

test("分片解析与 LPT 均衡装箱：严格互斥完备且头部慢测/WebGL 分散在不同分片", () => {
  assert.equal(resolveShard(undefined, {}), null);
  assert.equal(resolveShard(undefined, { MOSS_BROWSER_SHARD: "" }), null);
  assert.deepEqual(resolveShard(undefined, { MOSS_BROWSER_SHARD: "2/8" }), { index: 2, total: 8 });
  assert.deepEqual(resolveShard("1/4", { MOSS_BROWSER_SHARD: "2/8" }), { index: 1, total: 4 });
  for (const bad of ["0/4", "5/4", "1/0", "abc", "1/", "/4", "1/2/3"]) {
    assert.throws(() => resolveShard(bad, {}), /分片/);
  }

  const all = discoverBrowserTests();
  for (const total of [1, 2, 4, 6, 8]) {
    const seen = [];
    for (let index = 1; index <= total; index += 1) {
      const part = selectShard(all, { index, total });
      seen.push(...part);
    }
    assert.equal(seen.length, all.length, `total=${total} 分片总数必须与发现总数一致`);
    assert.deepEqual([...seen].sort(), all, `total=${total} 分片并集必须严格覆盖全部测试且无重复`);
  }

  // 8 分片时最重 5 项（含 twin-sheet 与 twin-render）必须落在彼此不同的分片中
  const topHeavy = [
    "tests/twin-sheet.browser.mjs",
    "tests/twin-render.browser.mjs",
    "tests/phone-layout.browser.mjs",
    "tests/dialog-estop.browser.mjs",
    "tests/tablet-layout.browser.mjs",
  ];
  const assignedShard = new Map();
  for (let index = 1; index <= 8; index += 1) {
    for (const rel of selectShard(all, { index, total: 8 })) {
      assignedShard.set(rel, index);
    }
  }
  const uniqueShards = new Set(topHeavy.map((rel) => assignedShard.get(rel)));
  assert.equal(uniqueShards.size, topHeavy.length, "最重的 5 个测试应分散在 5 个不同分片");
  assert.ok(CI_SHARD_WEIGHT_HINTS_MS["tests/twin-sheet.browser.mjs"] >= 200_000);
});

test("并发数：本地非 CI 的 macOS 单独跑默认 6，verify/CI/非 Mac 默认 4，CLI --jobs > MOSS_BROWSER_JOBS > 默认", () => {
  assert.equal(DEFAULT_BROWSER_JOBS, 4);
  assert.equal(MACOS_STANDALONE_BROWSER_JOBS, 6);
  assert.equal(isCiEnv({}), false);
  assert.equal(isCiEnv({ CI: "0", GITHUB_ACTIONS: "false" }), false);
  assert.equal(isCiEnv({ CI: "true" }), true);
  assert.equal(isCiEnv({ CI: "1" }), true);
  assert.equal(isCiEnv({ GITHUB_ACTIONS: "true" }), true);

  // 非 Mac 默认 4
  assert.equal(resolveJobs(undefined, {}, "linux"), 4);
  assert.equal(resolveJobs(undefined, {}, "win32"), 4);
  // 本地非 CI macOS 单独跑（含 ai-test ui.browser 继承环境）自动 6 路
  assert.equal(resolveJobs(undefined, {}, "darwin"), 6);
  assert.equal(resolveJobs(undefined, { CI: "", MOSS_BROWSER_JOBS: "" }, "darwin"), 6);
  assert.equal(resolveJobs(undefined, { CI: "0", [VERIFY_BROWSER_ENV_KEY]: "0" }, "darwin"), 6);
  // CI 或 verify 调起默认回退 4
  assert.equal(resolveJobs(undefined, { CI: "true" }, "darwin"), 4);
  assert.equal(resolveJobs(undefined, { CI: "1" }, "darwin"), 4);
  assert.equal(resolveJobs(undefined, { GITHUB_ACTIONS: "true" }, "darwin"), 4);
  assert.equal(resolveJobs(undefined, { [VERIFY_BROWSER_ENV_KEY]: "1" }, "darwin"), 4);

  // 显式配置优先级：CLI --jobs > MOSS_BROWSER_JOBS > 默认（verify/CI 均不覆盖用户显式配置）
  assert.equal(resolveJobs(undefined, { MOSS_BROWSER_JOBS: "6" }, "linux"), 6);
  assert.equal(resolveJobs(undefined, { [VERIFY_BROWSER_ENV_KEY]: "1", MOSS_BROWSER_JOBS: "8" }, "darwin"), 8);
  assert.equal(resolveJobs(undefined, { CI: "true", MOSS_BROWSER_JOBS: "5" }, "darwin"), 5);
  assert.equal(resolveJobs("1", { MOSS_BROWSER_JOBS: "6" }, "darwin"), 1);
  assert.equal(resolveJobs("3", { [VERIFY_BROWSER_ENV_KEY]: "1", MOSS_BROWSER_JOBS: "8" }, "darwin"), 3);

  // 非法值报错
  assert.throws(() => resolveJobs("0", {}), /正整数/);
  assert.throws(() => resolveJobs("-2", {}), /正整数/);
  assert.throws(() => resolveJobs("1.5", {}), /正整数/);
  assert.throws(() => resolveJobs("abc", {}), /正整数/);
});

test("按上次耗时降序起跑，无记录的新测试排最前，同耗时保持原顺序", () => {
  const files = ["tests/a.browser.mjs", "tests/b.browser.mjs", "tests/c.browser.mjs", "tests/d.browser.mjs"];
  const durations = { "tests/a.browser.mjs": 10, "tests/b.browser.mjs": 130, "tests/d.browser.mjs": 10 };
  assert.deepEqual(orderByDuration(files, durations), ["tests/c.browser.mjs", "tests/b.browser.mjs", "tests/a.browser.mjs", "tests/d.browser.mjs"]);
  assert.deepEqual(orderByDuration(files), files);
  // 冷 CI 传入有限默认权重时，已知头部慢测排在未列出快测之前
  assert.deepEqual(
    orderByDuration(["tests/fast.browser.mjs", "tests/twin-render.browser.mjs"], CI_SHARD_WEIGHT_HINTS_MS, 20_000),
    ["tests/twin-render.browser.mjs", "tests/fast.browser.mjs"],
  );
});

test("runPool 不超过并发上限且按输入顺序返回结果", async () => {
  let active = 0;
  let peak = 0;
  const out = await runPool([30, 10, 20, 5, 15], 2, async (ms, idx) => {
    active += 1;
    peak = Math.max(peak, active);
    await new Promise((r) => setTimeout(r, ms));
    active -= 1;
    return idx;
  });
  assert.equal(peak, 2);
  assert.deepEqual(out, [0, 1, 2, 3, 4]);
  // 同一 lane 内串行：每条线独占的 Vite 缓存目录不会被并发改写
  const busy = new Set();
  await runPool([5, 5, 5, 5, 5, 5], 3, async (ms, _idx, lane) => {
    assert.ok(lane >= 0 && lane < 3);
    assert.ok(!busy.has(lane), `lane ${lane} 被并发占用`);
    busy.add(lane);
    await new Promise((r) => setTimeout(r, ms));
    busy.delete(lane);
  });
  assert.deepEqual(await runPool([], 4, async () => 1), []);
});

test("runPool 的互斥集合保证 /twin WebGL 与 voice-center 测试不并发执行，同时不阻塞普通测试并行", async () => {
  for (const rel of [
    "tests/twin-render.browser.mjs",
    "tests/layered-s4.browser.mjs",
    "tests/twin-estop.browser.mjs",
    "tests/voice-center.browser.mjs",
  ]) {
    assert.ok(EXCLUSIVE_BROWSER_TESTS.has(rel), `${rel} 必须纳入互斥集合`);
  }
  assert.equal(resolveBrowserTestTimeout("tests/voice-center.browser.mjs"), BROWSER_TEST_TIMEOUT_OVERRIDES.get("tests/voice-center.browser.mjs"));
  assert.equal(resolveBrowserTestTimeout("tests/voice-center.browser.mjs"), 420_000);
  assert.equal(resolveBrowserTestTimeout("tests/job-dock.browser.mjs"), 300_000);
  const items = [
    { name: "e1", exclusive: true, ms: 40 },
    { name: "e2", exclusive: true, ms: 20 },
    { name: "n1", exclusive: false, ms: 30 },
    { name: "e3", exclusive: true, ms: 10 },
    { name: "n2", exclusive: false, ms: 15 },
  ];
  let activeExclusive = 0;
  let peakExclusive = 0;
  let overlapWithNormal = false;
  let activeNormal = 0;
  const out = await runPool(
    items,
    2,
    async (item) => {
      if (item.exclusive) {
        activeExclusive += 1;
        peakExclusive = Math.max(peakExclusive, activeExclusive);
        if (activeNormal > 0) overlapWithNormal = true;
      } else {
        activeNormal += 1;
        if (activeExclusive > 0) overlapWithNormal = true;
      }
      await new Promise((r) => setTimeout(r, item.ms));
      if (item.exclusive) activeExclusive -= 1;
      else activeNormal -= 1;
      return item.name;
    },
    { isExclusive: (item) => item.exclusive },
  );
  assert.equal(peakExclusive, 1, "互斥任务任何时刻最多运行 1 个");
  assert.equal(overlapWithNormal, true, "普通测试应与互斥任务并行执行");
  assert.deepEqual(out, ["e1", "e2", "n1", "e3", "n2"]);

  // 全部为互斥任务时依然依次跑完，不死锁、不丢项
  let seqActive = 0;
  let seqPeak = 0;
  const seqOut = await runPool(
    ["a", "b", "c"],
    3,
    async (item) => {
      seqActive += 1;
      seqPeak = Math.max(seqPeak, seqActive);
      await new Promise((r) => setTimeout(r, 10));
      seqActive -= 1;
      return item;
    },
    { isExclusive: () => true },
  );
  assert.equal(seqPeak, 1);
  assert.deepEqual(seqOut, ["a", "b", "c"]);
});

test("resolveExclusiveBrowserTests 在低并发（jobs <= 2）包含语音中心两组，高并发仅保持 WebGL 测试互斥", () => {
  for (const rel of [
    "tests/twin-render.browser.mjs",
    "tests/layered-s4.browser.mjs",
    "tests/twin-estop.browser.mjs",
  ]) {
    assert.ok(WEBGL_EXCLUSIVE_BROWSER_TESTS.has(rel), `${rel} 必须纳入 WebGL 互斥集合`);
  }
  assert.ok(LOW_CONCURRENCY_EXCLUSIVE_BROWSER_TESTS.has("tests/voice-center.browser.mjs"));

  for (const lowJobs of [1, 2]) {
    const low = resolveExclusiveBrowserTests(lowJobs);
    assert.deepEqual(low, EXCLUSIVE_BROWSER_TESTS);
    assert.ok(low.has("tests/voice-center-devices.browser.mjs"));
    assert.ok(low.has("tests/voice-center.browser.mjs"), `jobs=${lowJobs} 时 voice-center 须保持互斥`);
    assert.ok(low.has("tests/twin-estop.browser.mjs"));
  }
  for (const highJobs of [3, 4, 6, 8]) {
    const high = resolveExclusiveBrowserTests(highJobs);
    assert.deepEqual(high, WEBGL_EXCLUSIVE_BROWSER_TESTS);
    assert.ok(!high.has("tests/voice-center-devices.browser.mjs"));
    assert.ok(!high.has("tests/voice-center.browser.mjs"), `jobs=${highJobs} 时 voice-center 应允许与 WebGL 并行`);
    assert.ok(high.has("tests/twin-render.browser.mjs"));
    assert.ok(high.has("tests/layered-s4.browser.mjs"));
    assert.ok(high.has("tests/twin-estop.browser.mjs"));
  }
});

test("runPool 的 isSolo 独占全部槽位不与任何任务并发，且低并发独占集合覆盖全部 WebGL 与急停计时测试", async () => {
  for (const rel of WEBGL_EXCLUSIVE_BROWSER_TESTS) {
    assert.ok(SOLO_LOW_CONCURRENCY_BROWSER_TESTS.has(rel), `${rel} 必须在低并发 CI 独占槽位运行`);
  }
  assert.ok(SOLO_LOW_CONCURRENCY_BROWSER_TESTS.has("tests/dialog-estop-press.browser.mjs"));
  assert.ok(ISOLATED_BROWSER_PROCESS_TESTS.has("tests/dialog-estop-press.browser.mjs"));
  assert.ok(ISOLATED_BROWSER_PROCESS_TESTS.has("tests/workbench-layout.browser.mjs"));
  const items = [
    { name: "n1", solo: false, ms: 25 },
    { name: "s1", solo: true, ms: 30 },
    { name: "n2", solo: false, ms: 20 },
    { name: "s2", solo: true, ms: 20 },
    { name: "n3", solo: false, ms: 15 },
  ];
  let active = 0;
  let soloOverlap = false;
  let normalParallel = false;
  const out = await runPool(
    items,
    2,
    async (item) => {
      active += 1;
      if (item.solo && active > 1) soloOverlap = true;
      if (!item.solo && active > 1) normalParallel = true;
      await new Promise((r) => setTimeout(r, item.ms));
      if (item.solo && active > 1) soloOverlap = true;
      active -= 1;
      return item.name;
    },
    { isSolo: (item) => item.solo },
  );
  assert.equal(soloOverlap, false, "solo 任务运行期间不得与其他任务并发");
  assert.equal(normalParallel, true, "非 solo 任务仍应并发执行");
  assert.deepEqual(out, ["n1", "s1", "n2", "s2", "n3"]);
});

test("wantsSharedBrowserServices 默认开启共享 Vite+Chromium，MOSS_BROWSER_SHARED=0 显式关闭", () => {
  assert.equal(wantsSharedBrowserServices({}), true);
  assert.equal(wantsSharedBrowserServices({ MOSS_BROWSER_SHARED: "1" }), true);
  assert.equal(wantsSharedBrowserServices({ MOSS_BROWSER_SHARED: "" }), true);
  assert.equal(wantsSharedBrowserServices({ MOSS_BROWSER_SHARED: "0" }), false);
});

test("浏览器子测试超时后先允许退出清理，失去响应时强制结束", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "moss-browser-test-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const cleanup = join(dir, "cleanup.mjs");
  const hanging = join(dir, "hanging.mjs");
  await Promise.all([
    writeFile(cleanup, 'import { writeSync } from "node:fs"; process.on("SIGTERM", () => { writeSync(1, "已清理"); process.exit(0); }); setInterval(() => {}, 1000);'),
    writeFile(hanging, 'process.on("SIGTERM", () => {}); setInterval(() => {}, 1000);'),
  ]);

  const [cleaned, killed] = await Promise.all([
    runBrowserTest(cleanup, process.env, 1000),
    runBrowserTest(hanging, process.env, 1000),
  ]);
  assert.equal(cleaned.timedOut, true, "即使清理后正常退出，仍应报告超时");
  assert.equal(killed.timedOut, true);
  if (process.platform !== "win32") {
    assert.equal(cleaned.stdout, "已清理");
    assert.equal(cleaned.error, null);
    assert.equal(killed.error.signal, "SIGKILL");
  }
});

test("浏览器测试的 Vite 服务都允许端口顺延，vite.config 读取每条执行线独占的缓存目录", () => {
  for (const rel of discoverBrowserTests()) {
    const src = readFileSync(join(REPO_ROOT, "frontend", rel), "utf8");
    if (!src.includes("createServer(")) continue;
    // vite.config.mjs 为开发服务设了 strictPort: true；测试只传 port: 0 会继承它并在 5173 被占用时直接失败
    assert.match(src, /strictPort:\s*false/, `${rel} 的 createServer 必须带 strictPort: false 才能并发运行`);
  }
  for (const rel of discoverBrowserTests()) {
    const src = readFileSync(join(REPO_ROOT, "frontend", rel), "utf8");
    // 依赖缓存按执行线放在 target/vite-cache 下，写死默认目录会读到别的进程正在改写的分片；用 /@id/<包名> 交给 Vite 解析
    assert.doesNotMatch(src, /node_modules\/\.vite\//, `${rel} 不应写死 node_modules/.vite 依赖路径`);
  }
  const config = readFileSync(join(REPO_ROOT, "frontend", "vite.config.mjs"), "utf8");
  assert.match(config, /cacheDir:\s*process\.env\.MOSS_VITE_CACHE_DIR/);
});

test("Playwright 内置 Chromium 探测脚本显式声明 --input-type=module 以兼容 Node 20", () => {
  for (const rel of ["scripts/test-frontend-browser.mjs", "scripts/test_e2e.mjs"]) {
    const src = readFileSync(join(REPO_ROOT, rel), "utf8");
    assert.match(src, /"--input-type=module",\s*"-e"/, `${rel} 的 ESM 探测命令必须携带 --input-type=module`);
  }
  const res = spawnSync(
    process.execPath,
    ["--no-experimental-detect-module", "--input-type=module", "-e", 'import { existsSync } from "node:fs"; process.exit(existsSync(".") ? 0 : 1);'],
    { stdio: "ignore" },
  );
  assert.equal(res.status, 0);
});
