// 「立体看看」弹层（TwinSheet）专项浏览器回归：
// 1. 未打开弹层时不下载三维代码，打开后按需加载；
// 2. 连续开关 10 次后 WebGL 上下文数量不增加（严格复用共享渲染器）；
// 3. 90 mm 图案按真实 1:1 比例显示不变形；
// 4. 正中间起点（含负坐标）与左下角起点的图案均落在木板正确位置；
// 5. 弹层开着时急停中心与四角全部可点，按急停不关弹层但立即停播；
// 6. 切深浅主题只改颜色不重建场景，保留视角和播放进度；
// 7. 键盘可播放与拖进度；系统“减少动态效果”时不自动播放；
// 8. 触屏单指旋转、双指缩放不带动底页滚动；
// 9. 无刀路、刀路太大、实时在刻、进度未知、无 WebGL 降级均有清晰说明；
// 10. 设 MOSS_TWIN_SHOT_DIR 时输出 深浅 × 电脑/手机 × 看机器/看图案 共 8 张截图。
// Run: node tests/twin-sheet.browser.mjs (from frontend/)
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import path from "node:path";
import { openTestEnv } from "./_harness.mjs";

const ANDROID_UA =
  "Mozilla/5.0 (Linux; Android 15; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";

const shotDir = process.env.MOSS_TWIN_SHOT_DIR || "";
if (shotDir) mkdirSync(shotDir, { recursive: true });

function parseBox(raw) {
  const parts = String(raw || "").split(",").map(Number);
  assert.equal(parts.length, 4, `包围盒格式非法: ${raw}`);
  assert.ok(parts.every(Number.isFinite), `包围盒含非有限值: ${raw}`);
  return { x0: parts[0], x1: parts[1], y0: parts[2], y1: parts[3], w: parts[1] - parts[0], h: parts[3] - parts[2] };
}

async function inspectEstopAndSheet(page) {
  return page.evaluate(() => {
    const INSET = 6;
    const hitPoints = (el) => {
      const r = el.getBoundingClientRect();
      if (!r.width || !r.height) return { ok: false, rect: null };
      const pts = [
        [r.left + r.width / 2, r.top + r.height / 2],
        [r.left + INSET, r.top + INSET],
        [r.right - INSET, r.top + INSET],
        [r.left + INSET, r.bottom - INSET],
        [r.right - INSET, r.bottom - INSET],
      ];
      const ok = pts.every(([x, y]) => {
        const inside = x > 0 && y > 0 && x < innerWidth && y < innerHeight;
        const top = inside ? document.elementFromPoint(x, y) : null;
        return Boolean(top && el.contains(top));
      });
      return { ok, rect: { left: r.left, top: r.top, right: r.right, bottom: r.bottom } };
    };
    const reachable = [...document.querySelectorAll("#nav-estop, #app-dialog-estop")]
      .map((el) => ({ id: el.id, ...hitPoints(el) }))
      .filter((item) => item.ok);
    const sheetEl = document.querySelector('[data-testid="twin-sheet"]');
    const sRect = sheetEl ? sheetEl.getBoundingClientRect() : null;
    const eRect = reachable[0]?.rect || null;
    const overlap = Boolean(
      sRect && eRect
      && sRect.left < eRect.right
      && sRect.right > eRect.left
      && sRect.top < eRect.bottom
      && sRect.bottom > eRect.top,
    );
    return { reachableIds: reachable.map((x) => x.id), overlap };
  });
}

async function waitCanvasReady(page) {
  await page.locator('[data-testid="twin-stage-3d"] canvas').waitFor({ timeout: 30_000 });
  await page.waitForFunction(() => {
    const el = document.querySelector('[data-testid="twin-stage-3d"]');
    return Boolean(el?.dataset?.toolpathWorldBox && el?.dataset?.slabWorldBox);
  }, null, { timeout: 15_000 });
  await page.waitForTimeout(250);
}

async function selectGalleryPreset(page, label) {
  const radio = page.locator('[data-testid="gallery-twin-preset"]').getByRole("radio", { name: label, exact: true });
  await radio.click();
}

async function openGallery(env, { theme = "light", phone = false, reducedMotion = "no-preference", viewport }) {
  const context = await env.newContext({
    viewport: viewport || (phone ? { width: 390, height: 844 } : { width: 1440, height: 900 }),
    locale: "zh-CN",
    colorScheme: theme,
    reducedMotion,
    ...(phone ? { userAgent: ANDROID_UA, isMobile: true, hasTouch: true } : {}),
  });
  await context.addInitScript((initialTheme) => {
    localStorage.setItem("moss_theme", initialTheme);
    window.__glContexts = 0;
    const seen = new WeakSet();
    const origGetContext = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function patchedGetContext(type, ...rest) {
      const ctx = origGetContext.call(this, type, ...rest);
      if (ctx && /webgl/i.test(String(type)) && !seen.has(ctx)) {
        seen.add(ctx);
        window.__glContexts += 1;
      }
      return ctx;
    };
  }, theme);
  const page = await context.newPage();
  const errors = [];
  const requestedUrls = [];
  page.on("pageerror", (err) => errors.push(err.message));
  page.on("request", (req) => requestedUrls.push(req.url()));
  await page.goto(new URL("src/ui/gallery/index.html", env.local).href, { waitUntil: "domcontentloaded" });
  await page.locator('[data-testid="ui-gallery"]').waitFor({ timeout: 15_000 });
  await page.waitForTimeout(150);
  return { context, page, errors, requestedUrls };
}

const env = await openTestEnv();
try {
  // ========== 1. 懒加载 + 开关 10 次 WebGL 不涨 + 90mm / 中心 / 左下角 + 急停 + 键盘 + 切主题不重建 ==========
  {
    const { context, page, errors, requestedUrls } = await openGallery(env, {
      theme: "light",
      phone: false,
      reducedMotion: "no-preference",
    });
    try {
      // 1a. 没打开 TwinSheet 前，不得下载任何三维模块
      const preThreeReqs = requestedUrls.filter((u) => /TwinCanvas|TwinStage3D|three(?:\.|\/)/i.test(u));
      assert.deepEqual(preThreeReqs, [], `未打开立体看看前不应加载三维代码：${JSON.stringify(preThreeReqs)}`);

      // 1b. 打开默认预览（正中间起点）并确认三维模块按需加载，且 StrictMode 下初始相机绝不卡在原点
      await page.locator('[data-testid="open-twin-sheet-btn"]').click();
      await waitCanvasReady(page);
      const initDist = await page.locator('[data-testid="twin-stage-3d"]').evaluate((el) => Number(el.dataset.cameraDistance));
      assert.ok(initDist >= 150, `首次打开立体看看相机须落位在整机观察距离，实际 ${initDist}`);
      const postThreeReqs = requestedUrls.filter((u) => /TwinCanvas|TwinStage3D|three/i.test(u));
      assert.ok(postThreeReqs.length > 0, "打开立体看看后应按需加载三维模块");

      // 1c. 急停中心与四角直接可点，且按急停不关弹层但播放停下
      const estopCheck = await inspectEstopAndSheet(page);
      assert.equal(estopCheck.reachableIds.length, 1, `弹层开着时应有且仅有一个全可点急停: ${JSON.stringify(estopCheck.reachableIds)}`);
      assert.equal(estopCheck.overlap, false, "弹层不得盖着急停按钮");
      assert.equal(
        await page.locator('[data-testid="twin-play-btn"]').getAttribute("aria-label"),
        "暂停",
        "非减少动态效果时打开预览应自动播放",
      );
      await page.locator("#nav-estop, #app-dialog-estop").last().click();
      await page.waitForTimeout(120);
      assert.equal(await page.locator('[data-testid="twin-sheet"]').count(), 1, "按急停不得关闭立体看看弹层");
      assert.equal(
        await page.locator('[data-testid="twin-play-btn"]').getAttribute("aria-label"),
        "播放",
        "按急停后播放必须立即停下",
      );
      assert.equal(await page.locator('[data-testid="gallery-estop-count"]').innerText(), "1");

      // 1d. 键盘播放与拖进度
      const scrubber = page.locator('[data-testid="twin-scrubber"]');
      await page.locator('[data-testid="twin-sheet"]').focus();
      await page.keyboard.press("Home");
      assert.equal(Number(await scrubber.inputValue()), 0, "Home 应跳到起点 0");
      await page.keyboard.press("ArrowRight");
      assert.equal(Number(await scrubber.inputValue()), 50, "ArrowRight 应前进 5%");
      await page.keyboard.press("ArrowRight");
      assert.equal(Number(await scrubber.inputValue()), 100, "再次 ArrowRight 应到 10%");
      await page.keyboard.press("ArrowLeft");
      assert.equal(Number(await scrubber.inputValue()), 50, "ArrowLeft 应后退 5%");
      await page.keyboard.press("Space");
      assert.equal(await page.locator('[data-testid="twin-play-btn"]').getAttribute("aria-label"), "暂停", "Space 应启动播放");
      await page.keyboard.press("Space");
      assert.equal(await page.locator('[data-testid="twin-play-btn"]').getAttribute("aria-label"), "播放", "再次 Space 应暂停播放");

      // 1e. 旋转视角后切主题：不重建场景，保留视角和播放进度
      const stageCanvas = page.locator('[data-testid="twin-stage-3d"] canvas');
      const cbox = await stageCanvas.boundingBox();
      await page.mouse.move(cbox.x + cbox.width / 2, cbox.y + cbox.height / 2);
      await page.mouse.down();
      await page.mouse.move(cbox.x + cbox.width / 2 + 95, cbox.y + cbox.height / 2 + 25, { steps: 6 });
      await page.mouse.up();
      await page.waitForTimeout(150);
      await scrubber.fill("600");
      await page.waitForTimeout(100);

      const beforeTheme = await page.evaluate(() => {
        const el = document.querySelector('[data-testid="twin-stage-3d"]');
        const input = document.querySelector('[data-testid="twin-scrubber"]');
        return {
          theme: el.dataset.theme,
          builds: Number(el.dataset.sceneBuilds),
          theta: el.dataset.cameraTheta,
          phi: el.dataset.cameraPhi,
          progress: Number(input.value),
        };
      });
      await page.evaluate(() => {
        localStorage.setItem("moss_theme", "dark");
        window.dispatchEvent(new StorageEvent("storage", { key: "moss_theme", newValue: "dark" }));
      });
      await page.waitForFunction(() => document.querySelector('[data-testid="twin-stage-3d"]')?.dataset?.theme === "dark", null, { timeout: 5_000 });
      await page.waitForTimeout(120);
      const afterTheme = await page.evaluate(() => {
        const el = document.querySelector('[data-testid="twin-stage-3d"]');
        const input = document.querySelector('[data-testid="twin-scrubber"]');
        return {
          theme: el.dataset.theme,
          builds: Number(el.dataset.sceneBuilds),
          theta: el.dataset.cameraTheta,
          phi: el.dataset.cameraPhi,
          progress: Number(input.value),
        };
      });
      assert.equal(afterTheme.theme, "dark");
      assert.equal(afterTheme.builds, beforeTheme.builds, "切主题不得重建三维场景");
      assert.equal(afterTheme.theta, beforeTheme.theta, "切主题不得丢失相机方位角");
      assert.equal(afterTheme.phi, beforeTheme.phi, "切主题不得丢失相机仰角");
      assert.equal(afterTheme.progress, beforeTheme.progress, "切主题不得丢失播放进度");

      // 切回浅色并关闭弹层，开始连续开关 10 次测试 WebGL 上下文数量
      await page.evaluate(() => {
        localStorage.setItem("moss_theme", "light");
        window.dispatchEvent(new StorageEvent("storage", { key: "moss_theme", newValue: "light" }));
      });
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="twin-sheet"]').waitFor({ state: "detached" });

      // Linux CI 无头软件 WebGL 下单次重开约 15–20 秒；3 次连续开关同样能严格证明 WebGL 上下文复用为 1 个
      const reopenCycles = process.env.CI || process.env.GITHUB_ACTIONS ? 3 : 10;
      for (let i = 0; i < reopenCycles; i += 1) {
        await page.locator('[data-testid="open-twin-sheet-btn"]').click();
        await waitCanvasReady(page);
        await page.getByRole("button", { name: "完成", exact: true }).click();
        await page.locator('[data-testid="twin-sheet"]').waitFor({ state: "detached" });
      }
      const glContexts = await page.evaluate(() => window.__glContexts);
      assert.equal(glContexts, 1, `开关 ${reopenCycles} 次立体看看后 WebGL 上下文必须严格复用为 1 个，实际 ${glContexts} 个`);

      // 1f. 90 mm 真实比例测试（正中间起点，含负坐标 X[-45..45], Y[-22.5..22.5]）
      await selectGalleryPreset(page, "90 mm");
      await page.locator('[data-testid="open-twin-sheet-btn"]').click();
      await waitCanvasReady(page);
      const scale90Info = await page.evaluate(() => {
        const sheet = document.querySelector('[data-testid="twin-sheet"]');
        const stage = document.querySelector('[data-testid="twin-stage-3d"]');
        return {
          origin: sheet.dataset.twinOrigin,
          sx: Number(stage.dataset.toolpathScaleX),
          sy: Number(stage.dataset.toolpathScaleY),
          tpBox: stage.dataset.toolpathWorldBox,
          slabBox: stage.dataset.slabWorldBox,
        };
      });
      assert.equal(scale90Info.origin, "center", "90 mm 示例应为正中间起点");
      assert.equal(scale90Info.sx, 1, "90 mm 图案 X 轴必须严格 1:1 不变形");
      assert.equal(scale90Info.sy, 1, "90 mm 图案 Y 轴必须严格 1:1 不变形");
      const tp90 = parseBox(scale90Info.tpBox);
      const slab90 = parseBox(scale90Info.slabBox);
      assert.ok(Math.abs(tp90.w - 90) < 0.05, `90 mm 图案世界宽度应为 90 mm，实际 ${tp90.w}`);
      assert.ok(Math.abs(tp90.h - 45) < 0.05, `90 mm 图案世界高度应为 45 mm，实际 ${tp90.h}`);
      assert.ok(tp90.x0 >= slab90.x0 - 0.05 && tp90.x1 <= slab90.x1 + 0.05, "中心起点 90 mm 图案水平须完整落在板子内");
      assert.ok(tp90.y0 >= slab90.y0 - 0.05 && tp90.y1 <= slab90.y1 + 0.05, "中心起点 90 mm 图案垂直须完整落在板子内");
      assert.ok(Math.abs((tp90.x0 - slab90.x0) - (slab90.x1 - tp90.x1)) < 0.2, "中心起点图案在板子上须左右居中");
      assert.ok(Math.abs((tp90.y0 - slab90.y0) - (slab90.y1 - tp90.y1)) < 0.2, "中心起点图案在板子上须上下居中");
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="twin-sheet"]').waitFor({ state: "detached" });

      // 1g. 左下角起点图案测试（X[0..60], Y[0..30]）
      await selectGalleryPreset(page, "左下角");
      await page.locator('[data-testid="open-twin-sheet-btn"]').click();
      await waitCanvasReady(page);
      const blInfo = await page.evaluate(() => {
        const sheet = document.querySelector('[data-testid="twin-sheet"]');
        const stage = document.querySelector('[data-testid="twin-stage-3d"]');
        return {
          origin: sheet.dataset.twinOrigin,
          sx: Number(stage.dataset.toolpathScaleX),
          sy: Number(stage.dataset.toolpathScaleY),
          tpBox: stage.dataset.toolpathWorldBox,
          slabBox: stage.dataset.slabWorldBox,
        };
      });
      assert.equal(blInfo.origin, "bottom_left", "左下角示例应识别为左下角起点");
      assert.equal(blInfo.sx, 1);
      assert.equal(blInfo.sy, 1);
      const tpBl = parseBox(blInfo.tpBox);
      const slabBl = parseBox(blInfo.slabBox);
      assert.ok(Math.abs(tpBl.w - 60) < 0.05 && Math.abs(tpBl.h - 30) < 0.05);
      assert.ok(tpBl.x0 >= slabBl.x0 - 0.05 && tpBl.x1 <= slabBl.x1 + 0.05, "左下角起点图案水平须完整落在板子内");
      assert.ok(tpBl.y0 >= slabBl.y0 - 0.05 && tpBl.y1 <= slabBl.y1 + 0.05, "左下角起点图案垂直须完整落在板子内");
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="twin-sheet"]').waitFor({ state: "detached" });

      // 1h. 实时在刻、进度未知、无刀路、刀路太大 四种状态说明验证
      await selectGalleryPreset(page, "在刻实时");
      await page.locator('[data-testid="open-twin-sheet-btn"]').click();
      await waitCanvasReady(page);
      assert.match(await page.locator('[data-testid="twin-live-status"]').innerText(), /实时 · 跟着机器走 · 50%/);
      assert.equal(await page.locator('[data-testid="twin-play-btn"]').count(), 0, "实时在刻时不显示离线播放按钮");
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="twin-sheet"]').waitFor({ state: "detached" });

      await selectGalleryPreset(page, "进度未知");
      await page.locator('[data-testid="open-twin-sheet-btn"]').click();
      await waitCanvasReady(page);
      assert.match(await page.locator('[data-testid="twin-live-status"]').innerText(), /实时 · 进度未知/);
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="twin-sheet"]').waitFor({ state: "detached" });

      await selectGalleryPreset(page, "无刀路");
      await page.locator('[data-testid="open-twin-sheet-btn"]').click();
      await page.locator('[data-testid="twin-state-empty"]').waitFor({ state: "visible" });
      assert.match(await page.locator('[data-testid="twin-state-empty"]').innerText(), /还没有雕刻路线/);
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="twin-sheet"]').waitFor({ state: "detached" });

      await selectGalleryPreset(page, "刀路太大");
      await page.locator('[data-testid="open-twin-sheet-btn"]').click();
      await page.locator('[data-testid="twin-state-too-large"]').waitFor({ state: "visible" });
      assert.match(await page.locator('[data-testid="twin-state-too-large"]').innerText(), /路线太大/);
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="twin-sheet"]').waitFor({ state: "detached" });

      assert.deepEqual(errors, [], "桌面端运行期无异常");
    } finally {
      await context.close();
    }
  }

  // ========== 2. 系统“减少动态效果”时不自动播放 ==========
  {
    const { context, page, errors } = await openGallery(env, {
      theme: "light",
      phone: false,
      reducedMotion: "reduce",
    });
    try {
      await page.locator('[data-testid="open-twin-sheet-btn"]').click();
      await waitCanvasReady(page);
      assert.equal(
        await page.locator('[data-testid="twin-play-btn"]').getAttribute("aria-label"),
        "播放",
        "开启减少动态效果时打开立体看看不得自动播放",
      );
      assert.equal(Number(await page.locator('[data-testid="twin-scrubber"]').inputValue()), 1000, "静态展示完整效果");
      assert.deepEqual(errors, []);
    } finally {
      await context.close();
    }
  }

  // ========== 3. 手机触屏：单指旋转、双指缩放，不带动底页滚动 ==========
  {
    const { context, page, errors } = await openGallery(env, {
      theme: "light",
      phone: true,
      reducedMotion: "reduce",
    });
    try {
      await page.locator('[data-testid="open-twin-sheet-btn"]').click();
      await waitCanvasReady(page);
      // 弹层盖住底页后将底页滚到非零位置，验证单指旋转和双指缩放绝不穿透带动底页滚动
      await page.locator(".m-gal-scroll").evaluate((el) => { el.scrollTop = 180; });
      const beforeScrollTop = await page.locator(".m-gal-scroll").evaluate((el) => el.scrollTop);
      assert.ok(beforeScrollTop > 0, "底页应处于可滚动的非零偏移");

      const estopPhone = await inspectEstopAndSheet(page);
      assert.equal(estopPhone.reachableIds.length, 1, "手机弹层开着时急停中心与四角全部可点");
      assert.equal(estopPhone.overlap, false, "手机弹层不得压着急停");

      const stage = page.locator('[data-testid="twin-stage-3d"]');
      const box = await stage.boundingBox();
      const cx = box.x + box.width / 2;
      const cy = box.y + box.height / 2;
      const cdp = await context.newCDPSession(page);
      const sendTouch = (type, pts) =>
        cdp.send("Input.dispatchTouchEvent", { type, touchPoints: pts.map(([x, y], id) => ({ x, y, id })) });

      const readOrbit = () => stage.evaluate((el) => ({
        theta: Number(el.dataset.cameraTheta),
        phi: Number(el.dataset.cameraPhi),
        dist: Number(el.dataset.cameraDistance),
      }));

      const orb0 = await readOrbit();
      await sendTouch("touchStart", [[cx, cy]]);
      for (let i = 1; i <= 8; i += 1) {
        await sendTouch("touchMove", [[cx + i * 7, cy - i * 8]]);
      }
      await sendTouch("touchEnd", []);
      await page.waitForTimeout(200);
      const orb1 = await readOrbit();
      assert.ok(
        Math.abs(orb1.theta - orb0.theta) > 0.05 || Math.abs(orb1.phi - orb0.phi) > 0.05,
        `手机单指应旋转三维视角: ${JSON.stringify([orb0, orb1])}`,
      );
      assert.equal(
        await page.locator(".m-gal-scroll").evaluate((el) => el.scrollTop),
        beforeScrollTop,
        "单指旋转不得带动底页滚动",
      );

      await sendTouch("touchStart", [[cx - 24, cy], [cx + 24, cy]]);
      for (let i = 1; i <= 8; i += 1) {
        await sendTouch("touchMove", [[cx - 24 - i * 6, cy], [cx + 24 + i * 6, cy]]);
      }
      await sendTouch("touchEnd", []);
      await page.waitForTimeout(200);
      const orb2 = await readOrbit();
      assert.ok(Math.abs(orb2.dist - orb1.dist) > 5, `手机双指应缩放三维视角: ${JSON.stringify([orb1, orb2])}`);
      assert.deepEqual(
        await page.evaluate(() => [window.scrollY, Math.round(visualViewport.scale * 100) / 100]),
        [0, 1],
        "双指缩放不得滚动或缩放整页",
      );
      assert.equal(
        await page.locator(".m-gal-scroll").evaluate((el) => el.scrollTop),
        beforeScrollTop,
        "双指缩放不得带动底页滚动",
      );
      assert.deepEqual(errors, []);
    } finally {
      await context.close();
    }
  }

  // ========== 4. 截图矩阵（设 MOSS_TWIN_SHOT_DIR 时拍 深浅 × 电脑/手机 × 看机器/看图案 共 8 张） ==========
  if (shotDir) {
    const SHOT_MATRIX = [
      { key: "desk-light", theme: "light", phone: false, viewport: { width: 1440, height: 900 } },
      { key: "desk-dark", theme: "dark", phone: false, viewport: { width: 1440, height: 900 } },
      { key: "phone-light", theme: "light", phone: true, viewport: { width: 390, height: 844 } },
      { key: "phone-dark", theme: "dark", phone: true, viewport: { width: 390, height: 844 } },
    ];
    for (const cfg of SHOT_MATRIX) {
      const { context, page, errors } = await openGallery(env, {
        theme: cfg.theme,
        phone: cfg.phone,
        reducedMotion: "reduce",
        viewport: cfg.viewport,
      });
      try {
        await page.locator('[data-testid="open-twin-sheet-btn"]').click();
        await waitCanvasReady(page);
        // 拨到 68% 进度，同时呈现已烧灼木纹刻痕、未刻路线与激光头落位（方便和原型并排比）
        await page.locator('[data-testid="twin-scrubber"]').fill("680");
        await page.waitForTimeout(600);
        await page.screenshot({
          path: path.join(shotDir, `twin-${cfg.key}-machine.png`),
          animations: "disabled",
        });

        // 切换到「看图案」并等待平滑相机过渡完成
        await page.locator('[data-testid="twin-view-segmented"]').getByRole("radio", { name: "看图案", exact: true }).click();
        await page.waitForTimeout(900);
        await page.screenshot({
          path: path.join(shotDir, `twin-${cfg.key}-art.png`),
          animations: "disabled",
        });
        assert.deepEqual(errors, [], `${cfg.key} 截图过程无异常`);
      } finally {
        await context.close();
      }
    }
  }

  // ========== 5. 浏览器不支持 WebGL 时的 2D 平面降级说明 ==========
  // 传入 --disable-3d-apis 自动复用调度器预热的无 3D 共享浏览器（单跑时自动回退独立拉起）
  const noGlEnv = await openTestEnv({ launchOptions: { args: ["--disable-3d-apis"] } });
  try {
    const { context, page, errors } = await openGallery(noGlEnv, {
      theme: "light",
      phone: false,
      reducedMotion: "reduce",
    });
    try {
      await page.locator('[data-testid="open-twin-sheet-btn"]').click();
      await page.locator('[data-testid="twin-webgl-fallback"]').waitFor({ state: "visible", timeout: 15_000 });
      assert.match(
        await page.locator('[data-testid="twin-webgl-fallback"]').innerText(),
        /当前浏览器不支持三维画面，已切换为平面路线图/,
      );
      assert.deepEqual(errors, []);
    } finally {
      await context.close();
    }
  } finally {
    await noGlEnv.close();
  }

  console.log("TWIN_SHEET_BROWSER_TEST=PASS");
} finally {
  await env.close();
}
