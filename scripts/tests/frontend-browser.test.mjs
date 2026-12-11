// 前端 Playwright 浏览器测试发现与跨平台通道选择测试。
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { REPO_ROOT, discoverBrowserTests, orderByDuration, parseArgs, resolveJobs, resolvePlaywrightChannel, runBrowserTest, runPool } from "../test-frontend-browser.mjs";

test("发现仓库全部前端浏览器交互测试文件且无硬编码 Windows 路径", () => {
  const files = discoverBrowserTests();
  assert.ok(files.length >= 17, `预期至少 17 个前端浏览器测试，实际 ${files.length}`);
  assert.ok(files.includes("tests/voice-center.browser.mjs"));
  assert.ok(files.includes("tests/voice-center-render.smoke.mjs"));
  assert.ok(files.includes("tests/twin-render.browser.mjs"));
  assert.deepEqual(files, [...files].sort());

  const filtered = discoverBrowserTests(undefined, ["voice-center-render"]);
  assert.deepEqual(filtered, ["tests/voice-center-render.smoke.mjs"]);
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

test("解析 --list、--filter 与 --jobs 参数", () => {
  assert.deepEqual(parseArgs(["--list", "--filter", "twin"]), {
    help: false,
    filters: ["twin"],
    listOnly: true,
    jobs: undefined,
  });
  assert.equal(parseArgs(["--jobs", "2"]).jobs, "2");
  assert.throws(() => parseArgs(["--unknown"]), /未知参数/);
  assert.throws(() => parseArgs(["--jobs"]), /并发数/);
});

test("并发数默认 4，--jobs 优先于 MOSS_BROWSER_JOBS，非法值报错", () => {
  assert.equal(resolveJobs(undefined, {}), 4);
  assert.equal(resolveJobs(undefined, { MOSS_BROWSER_JOBS: "6" }), 6);
  assert.equal(resolveJobs("1", { MOSS_BROWSER_JOBS: "6" }), 1);
  assert.throws(() => resolveJobs("0", {}), /正整数/);
  assert.throws(() => resolveJobs("abc", {}), /正整数/);
});

test("按上次耗时降序起跑，无记录的新测试排最前，同耗时保持原顺序", () => {
  const files = ["tests/a.browser.mjs", "tests/b.browser.mjs", "tests/c.browser.mjs", "tests/d.browser.mjs"];
  const durations = { "tests/a.browser.mjs": 10, "tests/b.browser.mjs": 130, "tests/d.browser.mjs": 10 };
  assert.deepEqual(orderByDuration(files, durations), ["tests/c.browser.mjs", "tests/b.browser.mjs", "tests/a.browser.mjs", "tests/d.browser.mjs"]);
  assert.deepEqual(orderByDuration(files), files);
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
