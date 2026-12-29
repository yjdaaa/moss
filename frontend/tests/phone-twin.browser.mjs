// 数字孪生触屏（2026-12-24，融合技术书 r135）：单指旋转、双指缩放只作用于 3D 画面，不带动整页；画面以外仍能滚动页面。
// Run: node tests/phone-twin.browser.mjs   (from frontend/; needs Playwright + Edge/Chrome)
import assert from "node:assert/strict";
import { PHONES, openApp, openAppEnv } from "./_appFixture.mjs";

// 截图只用 Buffer.equals 比：deepEqual / notDeepEqual 失败时会给整张图逐字节生成差异文本，内存能涨到上百 GB。
// 暂停时激光可能正好在出光段，「出光」状态灯会一直闪：截图停掉动画，并先确认不操作时画面不变，否则“画面变了”不可信。
const isCi = Boolean(process.env.CI || process.env.GITHUB_ACTIONS);
// Linux CI 无头软件 WebGL 首帧与截图回读耗时较长，仅调整等待上限，不放宽任何手势或画面断言
const canvasTimeout = isCi ? 45_000 : 20_000;
const shotTimeout = isCi ? 30_000 : 15_000;

const env = await openAppEnv({ webgl: true });
try {
  for (const vp of ["small", "landscape"]) {
    const { page, st, context, open } = await openApp(env, { viewport: PHONES[vp] });
    await open("/device/twin");
    await page.locator("[data-testid=twin-stage-box] canvas").waitFor({ timeout: canvasTimeout });
    await page.waitForTimeout(800);
    // 测试环境开启了减少动态效果，画面只随手势变化
    assert.equal(await page.getByTestId("twin-play-btn").getAttribute("aria-label"), "播放", "减少动态效果时不自动播放");
    await page.waitForTimeout(500);
    assert.ok((await page.evaluate(() => document.documentElement.scrollWidth)) <= PHONES[vp].width, `${vp}：页面不比屏幕宽`);

    await page.getByTestId("twin-sheet").getByRole("button", { name: "更多", exact: true }).click();
    const tabs = await page.getByTestId("twin-tools").getByRole("radio").evaluateAll((els) => els.map((el) => [el.getBoundingClientRect().top, el.scrollWidth <= el.clientWidth + 1]));
    assert.ok(tabs.every(([top, fits]) => top === tabs[0][0] && fits), `${vp}：三个模式一行放得下 ${JSON.stringify(tabs)}`);

    const wrap = await page.getByTestId("twin-stage-box").boundingBox();
    const nav = await page.locator('[data-testid="phone-tabbar"]').boundingBox();
    const top = await page.locator("header.m-top").boundingBox();
    assert.ok(
      wrap.height <= nav.y - (top.y + top.height) - 40,
      `${vp}：画面之外留有可滚动的位置 ${JSON.stringify({ wrapH: wrap.height, navY: nav.y, topBottom: top.y + top.height })}`,
    );
    assert.equal(tabs.length, 3);
    await page.getByRole("switch", { name: "更多视角和读数" }).dispatchEvent("click");
    const rail = await page.getByRole("toolbar", { name: "三维视角控制" }).evaluate((el) => {
      const r = el.getBoundingClientRect();
      return [...el.querySelectorAll("button")].every((b) => { const x = b.getBoundingClientRect(); return x.top >= r.top - 1 && x.bottom <= r.bottom + 1; });
    });
    assert.ok(rail, `${vp}：右侧按钮栏全部露出`);

    await page.getByRole("switch", { name: "更多视角和读数" }).dispatchEvent("click");
    await page.getByTestId("twin-stage-box").locator("canvas").waitFor({ timeout: canvasTimeout });
    await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
    const cdp = await context.newCDPSession(page);
    const send = (type, points) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: points.map(([x, y], id) => ({ x, y, id })) });
    // 按视口截图：元素截图会先把画面滚进可见区，干扰滚动断言
    const view = () => page.screenshot({
      animations: "disabled",
      timeout: shotTimeout,
      clip: { x: wrap.x, y: wrap.y, width: wrap.width, height: Math.min(wrap.height, nav.y - wrap.y) },
    });
    const cx = wrap.x + 100;
    const cy = wrap.y + Math.min(150, wrap.height / 2);
    // 机器忙时 3D 画面要多等一会才画完：等到连续两张一样为止，一直在变就算失败
    let still = await view();
    let settled = false;
    for (let i = 0; i < 12 && !settled; i += 1) {
      await page.waitForTimeout(300);
      const next = await view();
      settled = next.equals(still);
      still = next;
    }
    assert.ok(settled, `${vp}：不操作时画面不变`);
    await send("touchStart", [[cx, cy]]);
    for (let i = 1; i <= 8; i += 1) await send("touchMove", [[cx + i * 3, cy - i * 9]]);
    await send("touchEnd", []);
    await page.waitForTimeout(250);
    const rotated = await view();
    assert.ok(!rotated.equals(still), `${vp}：单指旋转了画面`);
    assert.equal(await page.evaluate(() => document.querySelector(".m-twin-device")?.scrollTop ?? scrollY), 0, `${vp}：单指没有带动整页`);

    await send("touchStart", [[cx, cy], [cx + 40, cy]]);
    for (let i = 1; i <= 8; i += 1) await send("touchMove", [[cx - i * 4, cy], [cx + 40 + i * 4, cy]]);
    await send("touchEnd", []);
    await page.waitForTimeout(250);
    assert.ok(!(await view()).equals(rotated), `${vp}：双指缩放了画面`);
    assert.deepEqual(
      await page.evaluate(() => [document.querySelector(".m-twin-device")?.scrollTop ?? scrollY, visualViewport.scale]),
      [0, 1],
      `${vp}：双指没有滚动或放大整页`,
    );

    // 画面旁边的留白照样滚动页面
    const start = [wrap.x + 6, Math.min(wrap.y + wrap.height + 8, PHONES[vp].height - 10)];
    await send("touchStart", [start]);
    for (let i = 1; i <= 8; i += 1) await send("touchMove", [[start[0], start[1] - i * 15]]);
    await send("touchEnd", []);
    await page.waitForTimeout(400);
    assert.ok((await page.evaluate(() => document.querySelector(".m-twin-device")?.scrollTop ?? scrollY)) > 20, `${vp}：画面以外能滚动页面`);
    assert.deepEqual(st.errors, []);
    await context.close();
  }

  // 鼠标操作不变：拖动旋转、滚轮缩放
  const { page, open } = await openApp(env, { kind: "desktop", viewport: { width: 1280, height: 760 } });
  await open("/device/twin");
  await page.locator("[data-testid=twin-stage-box] canvas").waitFor({ timeout: canvasTimeout });
  await page.waitForTimeout(800);
  assert.equal(await page.getByTestId("twin-play-btn").getAttribute("aria-label"), "播放", "减少动态效果时不自动播放");
  await page.waitForTimeout(500);
  const canvas = page.locator("[data-testid=twin-stage-box] canvas");
  const r = await canvas.boundingBox();
  const view = () => canvas.screenshot({ animations: "disabled", timeout: shotTimeout });
  let a = await view();
  let desktopSettled = false;
  for (let i = 0; i < 12 && !desktopSettled; i += 1) {
    await page.waitForTimeout(300);
    const next = await view();
    desktopSettled = next.equals(a);
    a = next;
  }
  assert.ok(desktopSettled, "不操作时画面不变");
  const orbit = () => page.getByTestId("twin-stage-3d").evaluate(({ dataset }) => [dataset.cameraTheta, dataset.cameraPhi, dataset.cameraDistance]);
  const initial = await orbit();
  assert.ok(Number(initial[2]) >= 110 * 4.05, `首次打开应按整机预设取景，实际距离 ${initial[2]}`);
  await page.mouse.move(r.x + 150, r.y + 150);
  await page.mouse.down();
  await page.mouse.move(r.x + 230, r.y + 190, { steps: 5 });
  await page.mouse.up();
  await page.waitForTimeout(250);
  // 软件渲染器可能还在提交最后一帧，等松开后的画面稳定再检查悬停。
  let b = await view();
  let stable = false;
  for (let i = 0; i < 12 && !stable; i += 1) {
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    const frame = await view();
    stable = frame.equals(b);
    b = frame;
  }
  assert.ok(stable, "松开后停止绘制");
  assert.ok(!b.equals(a), "鼠标拖动旋转");
  const dragged = await orbit();
  assert.notDeepEqual(dragged.slice(0, 2), initial.slice(0, 2));
  await page.mouse.move(r.x + 300, r.y + 100);
  await page.waitForTimeout(200);
  assert.deepEqual(await orbit(), dragged, "松开后移动鼠标不再旋转");
  await page.mouse.wheel(0, 300);
  await page.waitForTimeout(250);
  assert.notEqual((await orbit())[2], dragged[2]);
  assert.ok(!(await view()).equals(b), "滚轮缩放");
  console.log("PHONE_TWIN_BROWSER_TEST=PASS");
} finally {
  await env.close();
}
