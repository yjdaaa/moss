// 数字孪生与动态背景的渲染开销回归（2026-11-08）。
// - 反复进出孪生页只复用一个 WebGL 渲染器：此前每次进入都新建上下文，macOS WebKit 每次留下约 100 MB 不还；
// - 孪生画面静止时（推演暂停或播完）不重画（按需渲染），推演播放、拖动 / 滚轮缩放视角时才出帧；
// - 窗口失去焦点时动态背景与页面 CSS 循环动画一起暂停，回到前台继续。
// 全部为回环假数据：不连设备、不连真实后端。
// Run: node tests/twin-render.browser.mjs   (from frontend/; needs Playwright chromium, macOS 加 PLAYWRIGHT_CHANNEL=chrome)
import assert from "node:assert/strict";
import { openTestPage } from "./_harness.mjs";

const { local, context, page, close } = await openTestPage({ viewport: { width: 1440, height: 1000 } });
try {
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));

  await context.addInitScript(() => {
    // 统计新建的 WebGL 上下文个数与 clear 调用次数（three.js 每渲染一帧至少 clear 一次；背景着色器不调用 clear）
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
    if (target.origin === new URL(local).origin) return route.continue();
    if (target.hostname === "127.0.0.1") {
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: { workflows: [], jobs: [], mcp: {}, approvals: [] } }) });
    }
    return route.abort("blockedbyclient");
  });

  const go = (to) => page.evaluate((p) => { window.history.pushState({}, "", p); window.dispatchEvent(new PopStateEvent("popstate")); }, to);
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
  const stage = page.locator(".twin-webgl-canvas canvas");

  await page.goto(new URL("twin", local).href, { waitUntil: "domcontentloaded" });
  // Linux CI 无头 SwiftShader 并发下初次编译着色器较慢，放宽等待但不放宽渲染断言
  await stage.waitFor({ timeout: 45_000 });
  // 进入孪生页默认播放离线推演（激光头在动，每帧都要画）；先暂停，再检查静止画面
  const pausePlayback = async () => {
    const pause = page.getByRole("button", { name: "暂停推演" });
    if (await pause.count()) await pause.click();
  };
  await pausePlayback();
  await waitFramesQuiet(3, 1500);

  // 1. 静止时不重画：2 秒内最多偶发几帧（页面轮询引起的重新渲染），常驻 60 fps 时是数百次
  const idle = await clearsDuring(2000);
  assert.ok(idle <= 12, `孪生画面静止时不应持续重画（2 秒内 clear ${idle} 次）`);

  // 推演播放时照常逐帧画（SwiftShader 软件渲染单帧可达 500–900ms，改用条件等待避免固定时间窗口误报）
  const clearsBeforePlay = (await gl()).clears;
  await page.getByRole("button", { name: "播放推演" }).click();
  await page.waitForFunction(function playTriggersRedraws(before) {
    return window.__gl.clears - before >= 5;
  }, clearsBeforePlay, { timeout: 15_000 });
  const playing = (await gl()).clears - clearsBeforePlay;
  assert.ok(playing >= 5, `推演播放时应持续逐帧重画（clear ${playing} 次）`);
  await pausePlayback();
  await waitFramesQuiet(2, 500);

  // 2. 滚轮缩放视角时要出帧，且原生非 passive 监听须拦住整页滚动
  const box = await stage.boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  const scrollPosition = () => page.evaluate(() => ({
    window: window.scrollY,
    main: document.querySelector(".ob-main").scrollTop,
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

  // 4. 反复进出孪生页：WebGL 上下文最多两个（动态背景 1 个 + 孪生共享 1 个）
  for (let i = 0; i < 3; i += 1) {
    await go("/");
    await page.locator(".ob-canvas").waitFor({ timeout: 10_000 });
    await waitTwoFrames();
    await go("/twin");
    await stage.waitFor({ timeout: 45_000 });
    await waitTwoFrames();
  }
  await pausePlayback();
  const { contexts } = await gl();
  assert.ok(contexts <= 2, `反复进出孪生页应复用渲染器（新建了 ${contexts} 个 WebGL 上下文）`);
  await waitFramesQuiet(3, 1200);
  const idleAgain = await clearsDuring(1500);
  assert.ok(idleAgain <= 10, `重新进入后静止时也不应持续重画（1.5 秒内 clear ${idleAgain} 次）`);

  // 5. 动态背景：原版流动等离子与星点画布正常绘制（未退回 fallback）、失焦暂停回前台继续
  const bg = page.locator(".plasma-bg");
  const bgState = () => bg.getAttribute("data-state");
  const hasFallback = await bg.evaluate((el) => el.classList.contains("plasma-bg--fallback"));
  assert.equal(hasFallback, false, "动态背景 WebGL 着色器须正常编译生效，不能静默退回 CSS fallback");
  const bgLayers = await bg.evaluate((el) => {
    const fluid = el.querySelector(".plasma-bg__fluid");
    const stars = el.querySelector(".plasma-bg__stars");
    return {
      fluidW: fluid?.width ?? 0,
      fluidH: fluid?.height ?? 0,
      starsW: stars?.width ?? 0,
      starsH: stars?.height ?? 0,
    };
  });
  assert.ok(bgLayers.fluidW > 0 && bgLayers.fluidH > 0, `.plasma-bg__fluid 须具备非零像素尺寸: ${JSON.stringify(bgLayers)}`);
  assert.ok(bgLayers.starsW > 0 && bgLayers.starsH > 0, `.plasma-bg__stars 须具备非零像素尺寸: ${JSON.stringify(bgLayers)}`);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  assert.equal(await bgState(), "running");
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  assert.equal(await bgState(), "paused", "窗口不在前台时背景应暂停");
  const loopStates = () => page.evaluate(() => document.getAnimations()
    .filter((animation) => animation.effect.getTiming().iterations === Infinity)
    .map((animation) => animation.playState));
  assert.equal(await page.evaluate(() => document.documentElement.dataset.appActive), "false");
  const paused = await loopStates();
  assert.ok(paused.length > 0, "页面上应有可检查的循环动画（顶栏状态眼等）");
  assert.ok(paused.every((state) => state === "paused"), `后台时循环动画应暂停：${paused}`);
  // 入场动画停在第一帧就是全透明，后台时也必须播完
  const entrance = await page.evaluate(async () => {
    const probe = document.createElement("div");
    probe.style.animation = "obRise 0.2s both";
    document.body.append(probe);
    await new Promise((resolve) => setTimeout(resolve, 500));
    const opacity = getComputedStyle(probe).opacity;
    probe.remove();
    return opacity;
  });
  assert.equal(entrance, "1", "入场动画不被暂停");
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  assert.equal(await bgState(), "running", "回到前台后背景继续");
  assert.ok((await loopStates()).every((state) => state === "running"), "回到前台后循环动画继续");

  // 6. 安卓刚打开时页面还没有焦点：主内容照样显示出来
  await page.addInitScript(() => { document.hasFocus = () => false; });
  await page.reload({ waitUntil: "domcontentloaded" });
  await page.locator(".ob-main > .main-content-viewport").waitFor({ state: "attached", timeout: 20_000 });
  assert.equal(await bgState(), "paused", "没有焦点时背景不播");
  await page.waitForFunction(() => getComputedStyle(document.querySelector(".ob-main > .main-content-viewport")).opacity === "1", null, { timeout: 3_000 });

  assert.deepEqual(errors, [], "页面运行期无异常");
  console.log(`TWIN_RENDER_BROWSER_TEST=PASS idle_clears=${idle} contexts=${contexts} zoom_clears=${zoomed}`);
} finally {
  await close();
}
