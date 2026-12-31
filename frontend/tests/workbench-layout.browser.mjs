// 版本三取消自由布局（总则 §6、测试地图 §4.9）。用真实功率滑块覆盖拖动期间的急停。
import { openApp, openAppEnv } from "./_appFixture.mjs";
// Run: node tests/workbench-layout.browser.mjs   (from frontend/; needs Playwright + Edge)
import assert from "node:assert/strict";
import { openTestPage } from "./_harness.mjs";


const env = await openAppEnv();
try {
  const { context, page, st, open } = await openApp(env, {
    kind: "desktop", connected: false, viewport: { width: 1600, height: 1000 },
  });
  // 与原拖动场景相同，未连接、无在途作业。清除整站夹具预填的目标，避免启动握手。
  await page.addInitScript(() => localStorage.removeItem("laser-forge-host"));
  await open("/material-lab");
  await page.locator("#nav-hardware-status").filter({ hasText: "未连接雕刻机" }).waitFor();
  await page.getByTestId("material-item").filter({ hasText: "椴木" }).click();
  await page.getByTestId("material-purpose-raster").click();
  const slider = page.getByTestId("recipe-power-range");
  await slider.scrollIntoViewIfNeeded();
  const stop = page.locator("#nav-estop:visible, #app-dialog-estop:visible");
  await page.evaluate(() => {
    window.pressEvents = [];
    window.addEventListener("moss:estop-pressed", () => window.pressEvents.push("moss:estop-pressed"));
  });
  const estops = () => st.posts.filter(({ path, body }) => path === "/api/safe-action" && body.action === "emergency_stop");
  const cdp = await context.newCDPSession(page);
  const tapEstopByTouch = async () => {
    const box = await stop.boundingBox();
    const point = { x: box.x + box.width / 2, y: box.y + box.height / 2, id: 7 };
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [point] });
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  };
  // 另一指针松手与点击落在同一任务里（最容易被误吞的时序）
  const tapEstopSameTask = () => page.evaluate(() => {
    const button = document.querySelector("#app-dialog-estop") || document.querySelector("#nav-estop");
    for (const type of ["pointerdown", "pointerup"]) {
      button.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, pointerId: 99, pointerType: "touch" }));
    }
    button.click();
  });

  for (const [name, tap] of [
    ["拖动中真实触摸", tapEstopByTouch],
    ["拖动中同任务点击", tapEstopSameTask],
    ["松手同一刻", async () => {
      await stop.evaluate((button) => window.addEventListener("pointerup", () => button.click(), { once: true }));
      await page.mouse.up();
    }],
  ]) {
    const box = await slider.boundingBox();
    await page.mouse.move(box.x + box.width / 4, box.y + box.height / 2);
    await page.mouse.down();
    const from = Number(await slider.inputValue());
    await page.mouse.move(box.x + box.width * 0.75, box.y + box.height / 2, { steps: 6 });
    assert.ok(Number(await slider.inputValue()) > from, "必须实际拖动滑块");
    const before = estops().length;
    const response = page.waitForResponse((res) => res.url().endsWith("/api/safe-action") &&
      res.request().postDataJSON()?.action === "emergency_stop", { timeout: 3000 });
    await Promise.all([response, tap()]);
    await page.mouse.up();
    const dialog = page.getByTestId("app-dialog");
    // 弹窗可见时 React 可能还没注册 Escape。等同一 effect 安排的默认聚焦完成再按键。
    await dialog.locator('[data-dialog-action="confirm"]:focus').waitFor({ timeout: 5000 });
    await page.keyboard.press("Escape");
    await dialog.waitFor({ state: "hidden", timeout: 5000 });
    assert.deepEqual(await page.evaluate(() => window.pressEvents.splice(0)), ["moss:estop-pressed"], name);
    assert.deepEqual(estops()[before].body, { action: "emergency_stop", confirmed: true }, "没有保存过地址就不带候选");
    assert.equal(estops().length, before + 1, name + "应恰好发送一次急停");
  }
  assert.deepEqual(st.errors, []);
  await context.close();
} finally {
  await env.close();
}

const { local, context, page, close } = await openTestPage({ viewport: { width: 1600, height: 1000 } });
try {
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));

  await page.addInitScript(() => {
    window.__TAURI__ = {
      core: {
        invoke: async (command) => {
          if (command === "get_backend_origin") return "http://127.0.0.1:9666";
          if (command === "get_desktop_session") return "a".repeat(64);
          return null;
        },
      },
      event: { listen: async () => () => {} },
    };
  });
  await context.route("**/*", async (route) => {
    const target = new URL(route.request().url());
    if (target.origin === new URL(local).origin) return route.continue();
    if (target.hostname === "127.0.0.1" && target.port === "9666") {
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: {} }) });
    }
    return route.abort("blockedbyclient");
  });

  // 7. 全屏画板的工艺与任务弹层始终不改变画布尺寸和位置
  await page.goto(new URL("draw", local).href, { waitUntil: "domcontentloaded" });
  const stage = page.locator("[data-testid=draw-stage]");
  await stage.waitFor({ timeout: 20_000 });
  const fullStageBox = await stage.boundingBox();
  assert.ok(fullStageBox && fullStageBox.height >= 640);
  assert.equal(await page.locator("#draw-panel").count(), 0);
  for (const panel of ["craft", "send"]) {
    if (panel === "send") await page.click("#draw-more");
    await page.click(`#draw-tab-${panel}-btn`);
    await page.locator(`#draw-panel[data-panel="${panel}"]`).waitFor();
    assert.deepEqual(await stage.boundingBox(), fullStageBox);
    await page.keyboard.press("Escape");
    await page.locator("#draw-panel").waitFor({ state: "detached" });
    assert.deepEqual(await stage.boundingBox(), fullStageBox);
  }

  // 验证原生 Excalidraw 图形拖拽平移不受浮层遮挡或拦截
  await page.locator("#draw-import-scene-input").setInputFiles({
    name: "drag-move-check.excalidraw.json",
    mimeType: "application/json",
    buffer: Buffer.from(JSON.stringify({
      type: "excalidraw",
      version: 2,
      elements: [{
        id: "drag-rect-1",
        type: "rectangle",
        x: 240,
        y: 180,
        width: 120,
        height: 80,
        angle: 0,
        strokeColor: "#e2e8f0",
        backgroundColor: "#38bdf8",
        fillStyle: "solid",
        strokeWidth: 2,
        strokeStyle: "solid",
        roughness: 0,
        opacity: 100,
        groupIds: [],
        frameId: null,
        roundness: null,
        seed: 7,
        version: 1,
        versionNonce: 7,
        isDeleted: false,
        boundElements: null,
        updated: 1,
        link: null,
        locked: false,
      }],
      appState: { viewBackgroundColor: "#121212", scrollX: 0, scrollY: 0, zoom: { value: 1 } },
    }), "utf8"),
  });
  await page.getByText(/已导入场景：drag-move-check\.excalidraw\.json/).waitFor({ timeout: 10_000 });
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  const canvasBox = await page.locator("[data-testid=draw-stage] .excalidraw canvas.interactive").boundingBox();
  const cx = canvasBox.x + canvasBox.width / 2;
  const cy = canvasBox.y + canvasBox.height / 2;
  await page.mouse.move(cx, cy);
  await page.mouse.down();
  await page.mouse.move(cx + 120, cy + 80, { steps: 10 });
  await page.mouse.up();
  let movedEl = null;
  for (const deadline = Date.now() + 5_000; Date.now() < deadline;) {
    movedEl = await page.evaluate(() => {
      const s = JSON.parse(localStorage.getItem("moss.draw.scene.v1") || "{}");
      return (s.elements || []).find((el) => el.id === "drag-rect-1") || null;
    });
    if (movedEl && movedEl.x > 260 && movedEl.y > 200) break;
    await page.waitForTimeout(25);
  }
  assert.ok(movedEl && movedEl.x > 260 && movedEl.y > 200, `原生图形拖拽平移必须生效（实际 x=${movedEl?.x}, y=${movedEl?.y}）`);

  // 拖完后图形处于选中态：验证底部药丸就地归层 Picker 下拉（#draw-ai-bar-layer）与取消选中钮（#draw-ai-bar-clear-sel），以及空图层「设置」展开
  await page.locator("#draw-ai-bar-layer").waitFor({ state: "visible", timeout: 5_000 });
  await page.locator("#draw-ai-bar-layer").click();
  const layerPicker = page.locator('[data-testid="draw-ai-bar-layer-picker"]');
  await layerPicker.waitFor({ state: "visible", timeout: 5_000 });
  await layerPicker.locator('[data-option-value="cut"]').click();
  await layerPicker.waitFor({ state: "detached", timeout: 5_000 });
  await page.locator("#draw-ai-bar-clear-sel").click();
  await page.locator("#draw-ai-bar").waitFor({ state: "detached", timeout: 5_000 });
  await page.locator("#draw-tab-craft-btn").click();
  await page.locator("#draw-panel[data-panel=craft]").waitFor({ state: "visible", timeout: 5_000 });
  assert.equal((await page.locator("#draw-layer-count-cut").innerText()).trim(), "1 个", "就地归层下拉应把图形放入切割层");
  // 空图层图片雕刻默认折叠，点「设置」可展开输入
  const emptyPower = page.locator("#draw-layer-power-image");
  assert.equal((await page.locator("#draw-layer-count-image").innerText()).trim(), "0 个");
  assert.equal(await emptyPower.count(), 1, "空图层保留输入值");
  assert.equal(await emptyPower.evaluate((el) => Boolean(el.closest("[hidden]"))), true);
  assert.equal(await emptyPower.isVisible(), false, "空图层默认折叠不铺开空输入框");
  await page.locator("#draw-layer-expand-image").click();
  await page.locator("#draw-layer-power-image").waitFor({ state: "visible", timeout: 5_000 });
  await page.locator("#draw-panel-close").click();

  const noHorizontalOverflow = async (label) => {
    const widths = await page.evaluate(() => {
      const main = document.getElementById("draw-keepalive").parentElement;
      const root = document.scrollingElement;
      const result = [["文档", root.scrollWidth, root.clientWidth]];
      if (main) result.push(["主滚动区", main.scrollWidth, main.clientWidth]);
      return result;
    });
    for (const [name, sw, cw] of widths) {
      assert.ok(sw <= cw, `${label}：${name} 不应横向溢出（${sw} > ${cw}）`);
    }
  };
  for (const width of [1180, 960]) {
    await page.setViewportSize({ width, height: 760 });
    await page.goto(new URL("draw", local).href, { waitUntil: "domcontentloaded" });
    await page.locator("[data-testid=draw-stage]").waitFor({ timeout: 20_000 });
    const narrowStage = await page.locator("[data-testid=draw-stage]").boundingBox();
    assert.ok(narrowStage && narrowStage.height + (await page.locator("[data-testid=draw-bottom]").boundingBox()).height >= 640, `画板 ${width}px：画布应铺满视口高度（实际 ${narrowStage?.height}）`);
    await noHorizontalOverflow(`画板 ${width}px`);
  }
  await page.setViewportSize({ width: 700, height: 900 });
  await page.goto(new URL("draw", local).href, { waitUntil: "domcontentloaded" });
  await page.locator("[data-testid=draw-stage]").waitFor({ timeout: 20_000 });
  await noHorizontalOverflow("画板 700px");
  const mobileTools = page.locator('[aria-label="画板工具"] button');
  assert.equal(await mobileTools.count(), 8);
  for (const tool of await mobileTools.all()) {
    assert.ok(await tool.evaluate((el) => {
      const r = el.getBoundingClientRect();
      return r.left >= 0 && r.right <= 700 && el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
    }), "700px 下 AI 生图、更多和绘图工具完整露出且互不遮挡");
  }
  await page.click("#draw-tab-craft-btn");
  assert.ok((await page.locator("[data-testid=draw-stage]").boundingBox()).width >= 640);
  await page.click("#draw-panel-close");

  assert.deepEqual(errors, [], "不应有前端未处理异常");
  console.log("WORKBENCH_LAYOUT_BROWSER_TEST=PASS");
  await context.close();
} finally {
  await close();
}
