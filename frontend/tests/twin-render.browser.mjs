// 设备 › 数字孪生的渲染开销回归（2026-11-08）。
// - 反复进出孪生页只复用一个 WebGL 渲染器：此前每次进入都新建上下文，macOS WebKit 每次留下约 100 MB 不还；
// - 孪生画面静止时（推演暂停或播完）不重画（按需渲染），推演播放、拖动 / 滚轮缩放视角时才出帧；
// - 页面进入后台时推演暂停，回到前台继续。
// 全部为回环假数据：不连设备、不连真实后端。
// Run: node tests/twin-render.browser.mjs   (from frontend/; needs Playwright chromium, macOS 加 PLAYWRIGHT_CHANNEL=chrome)
import assert from "node:assert/strict";
import { openTestPage } from "./_harness.mjs";

const { local, context, page, close } = await openTestPage({ viewport: { width: 1440, height: 1000 } });
try {
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));

  await context.addInitScript(() => {
    // 统计新建的 WebGL 上下文个数与 clear 调用次数（three.js 每渲染一帧至少 clear 一次）
    window.__gl = { contexts: 0, clears: 0 };
    const seen = new WeakSet();
    const getContext = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function patchedGetContext(type, ...rest) {
      const ctx = getContext.call(this, type, ...rest);
      if (ctx && /webgl/.test(String(type)) && !seen.has(ctx)) {
        seen.add(ctx);
        window.__gl.contexts += 1;
      }
      return ctx;
    };
    for (const proto of [window.WebGLRenderingContext?.prototype, window.WebGL2RenderingContext?.prototype]) {
      if (!proto) continue;
      const clear = proto.clear;
      proto.clear = function patchedClear(...args) {
        window.__gl.clears += 1;
        return clear.apply(this, args);
      };
    }
  });
  await context.route("**/*", async (route) => {
    const target = new URL(route.request().url());
    if (target.origin === new URL(local).origin && !/^\/(api|v1|preview)\b/.test(target.pathname)) return route.continue();
    if (target.hostname === "127.0.0.1") {
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: { workflows: [], jobs: [], mcp: {}, approvals: [] } }) });
    }
    return route.abort("blockedbyclient");
  });

  const sheet = page.getByTestId("twin-sheet");
  const gl = () => page.evaluate(() => ({ ...window.__gl }));
  const waitTwoFrames = () =>
    page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  const waitFramesQuiet = (quietFrames = 3, maxMs = 1500) =>
    page.evaluate(({ qf, limit }) => new Promise((resolve) => {
      const start = performance.now();
      let last = window.__gl.clears;
      let stable = 0;
      const step = () => {
        const cur = window.__gl.clears;
        if (cur === last) {
          stable += 1;
          if (stable >= qf || performance.now() - start >= limit) {
            resolve();
            return;
          }
        } else {
          last = cur;
          stable = 0;
          if (performance.now() - start >= limit) {
            resolve();
            return;
          }
        }
        requestAnimationFrame(step);
      };
      requestAnimationFrame(step);
    }), { qf: quietFrames, limit: maxMs });
  const clearsDuring = async (ms, action) => {
    const before = (await gl()).clears;
    if (action) await action();
    await page.waitForTimeout(ms);
    return (await gl()).clears - before;
  };
  const stage = sheet.locator("canvas");

  await page.goto(new URL("device/twin", local).href, { waitUntil: "domcontentloaded" });
  // Linux CI 无头 SwiftShader 并发下初次编译着色器较慢，放宽等待但不放宽渲染断言
  await stage.waitFor({ timeout: 45_000 });
  await waitTwoFrames();
  assert.match(await sheet.locator(".m-twin-caption").innerText(), /内置演示刀路/);
  assert.ok(await sheet.getByTestId("twin-play-btn").isEnabled(), "空历史仍能播放内置演示刀路");
  // 先暂停推演，再检查静止画面
  const pausePlayback = async () => {
    const pause = sheet.getByRole("button", { name: "暂停" });
    if (await pause.count()) await pause.click();
  };
  await pausePlayback();
  await waitFramesQuiet(3, 1500);

  // 1. 静止时不重画：2 秒内最多偶发几帧（页面轮询引起的重新渲染），常驻 60 fps 时是数百次
  const idle = await clearsDuring(2000);
  assert.ok(idle <= 12, `孪生画面静止时不应持续重画（2 秒内 clear ${idle} 次）`);

  // 推演播放时照常逐帧画（SwiftShader 软件渲染单帧可达 500–900ms，改用条件等待避免固定时间窗口误报）
  const clearsBeforePlay = (await gl()).clears;
  await sheet.getByRole("button", { name: "播放" }).click();
  await page.waitForFunction(function playTriggersRedraws(before) {
    return window.__gl.clears - before >= 5;
  }, clearsBeforePlay, { timeout: 15_000 });
  const setHidden = (hidden) => page.evaluate((value) => {
    Object.defineProperty(document, "hidden", { configurable: true, value });
    document.dispatchEvent(new Event("visibilitychange"));
  }, hidden);
  await setHidden(true);
  await waitFramesQuiet();
  assert.ok(await clearsDuring(1500) <= 2, "后台推演不应持续重画");
  const pausedAt = (await gl()).clears;
  await setHidden(false);
  await page.waitForFunction((n) => window.__gl.clears >= n + 3, pausedAt, { timeout: 10_000 });
  const playing = (await gl()).clears - clearsBeforePlay;
  assert.ok(playing >= 5, `推演播放时应持续逐帧重画（clear ${playing} 次）`);
  await pausePlayback();
  await waitFramesQuiet(2, 500);

  // 2. 滚轮缩放视角时要出帧，且原生非 passive 监听须拦住整页滚动
  const box = await stage.boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  const scrollPosition = () => page.evaluate(() => ({
    sheet: document.querySelector(".m-twin-device").scrollTop,
    window: window.scrollY,
    main: document.querySelector("main").parentElement.scrollTop,
  }));
  const scrollBeforeZoom = await scrollPosition();
  const clearsBeforeZoom = (await gl()).clears;
  await page.mouse.wheel(0, 240);
  await page.waitForFunction(function zoomTriggersRedraw(before) {
    return window.__gl.clears > before;
  }, clearsBeforeZoom, { timeout: 5000 });
  assert.deepEqual(await scrollPosition(), scrollBeforeZoom, "滚轮缩放 3D 视口不得连带滚动整页或主区");
  const zoomed = (await gl()).clears - clearsBeforeZoom;

  // 3. 拖动旋转视角时要出帧
  const clearsBeforeDrag = (await gl()).clears;
  await page.mouse.down();
  await page.mouse.move(box.x + box.width / 2 + 80, box.y + box.height / 2 + 20, { steps: 6 });
  await page.mouse.up();
  await page.waitForFunction(function dragTriggersRedraw(before) {
    return window.__gl.clears > before;
  }, clearsBeforeDrag, { timeout: 5_000 });
  const dragged = (await gl()).clears - clearsBeforeDrag;
  assert.ok(dragged > 0, "拖动视角后应重画");

  // 总则 §6 去掉了动态背景，反复切页只能创建一个三维上下文。
  // Linux CI 无头软件 WebGL 下单次重进约 15–20 秒；3 次反复切页同样能严格证明上下文复用（contexts === 1）。
  const reopenCycles = process.env.CI || process.env.GITHUB_ACTIONS ? 3 : 10;
  for (let i = 0; i < reopenCycles; i += 1) {
    await page.getByTestId("device-entry-laser").click();
    await stage.waitFor({ state: "detached" });
    await waitTwoFrames();
    await page.getByTestId("device-entry-twin").click();
    await stage.waitFor({ timeout: 45_000 });
    await waitTwoFrames();
  }
  await pausePlayback();
  const { contexts } = await gl();
  assert.equal(contexts, 1, `反复进出孪生页 ${reopenCycles} 次应复用渲染器（新建了 ${contexts} 个 WebGL 上下文）`);
  await waitFramesQuiet(3, 1200);
  const idleAgain = await clearsDuring(1500);
  assert.ok(idleAgain <= 10, `重新进入后静止时也不应持续重画（1.5 秒内 clear ${idleAgain} 次）`);

  // 安卓无焦点启动也必须完整显示内容（先等软件 WebGL 完成首帧渲染，避免首帧编译挤爆可见性等待）。
  await page.addInitScript(() => { document.hasFocus = () => false; });
  await page.goto(new URL("device/twin", local).href, { waitUntil: "domcontentloaded" });
  await stage.waitFor({ timeout: 45_000 });
  await page.waitForFunction(() => window.__gl.clears > 0, null, { timeout: 45_000 });
  await waitTwoFrames();
  await page.waitForFunction(
    () => document.querySelector('[data-testid="twin-sheet"] canvas')?.checkVisibility({ opacityProperty: true })
      && getComputedStyle(document.querySelector("main")).opacity === "1",
    null,
    { timeout: process.env.CI || process.env.GITHUB_ACTIONS ? 10_000 : 3_000 },
  );

  assert.deepEqual(errors, [], "页面运行期无异常");
  console.log(`TWIN_RENDER_BROWSER_TEST=PASS idle_clears=${idle} contexts=${contexts} zoom_clears=${zoomed}`);
} finally {
  await close();
}
