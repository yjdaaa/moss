// 工作台自由画布浏览器测试：真 React 页面 + 隔离 Vite 回环 + 假桌面端。
// 覆盖：五张卡按栅格定位、拖动后落盘、刷新后保持、还原默认布局、锁定后不能再拖。
// Run: node tests/workbench-layout.browser.mjs   (from frontend/; needs Playwright + Edge)
import assert from "node:assert/strict";
import { openTestPage } from "./_harness.mjs";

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

  await page.goto(new URL("index.html", local).href, { waitUntil: "domcontentloaded" });
  await page.locator(".ob-canvas").waitFor({ timeout: 20_000 });

  const card = (id) => page.locator(`[data-wb-card="${id}"]`);
  for (const id of ["link", "source", "material", "monitor", "feedback"]) {
    assert.equal(await card(id).count(), 1, `${id} 应在画布里`);
  }
  const gridOf = async (id) => (await card(id).evaluate((el) => el.style.gridRow)) || "";
  const colOf = async (id) => (await card(id).evaluate((el) => el.style.gridColumn)) || "";
  const initialLinkRow = await gridOf("link");
  assert.match(initialLinkRow, /^1 \/ span \d+$/, "默认第一张卡在第 1 行");
  const initialSpanMatch = initialLinkRow.match(/span (\d+)$/);
  assert.ok(initialSpanMatch, "默认应带有效 span 行数");

  // 验证左窄（16 列）右宽（32 列）双栏排布，且左右两栏底边对齐不留大截空位
  assert.equal(await colOf("link"), "1 / span 16", "左栏卡片占 16 列");
  assert.equal(await colOf("monitor"), "17 / span 32", "右栏加工监视舱占 32 列");
  assert.equal(await colOf("feedback"), "17 / span 32", "右栏加工反馈紧贴监视舱下方占 32 列");
  const matBox = await card("material").boundingBox();
  const fbBox = await card("feedback").boundingBox();
  assert.ok(
    Math.abs((matBox.y + matBox.height) - (fbBox.y + fbBox.height)) <= 16,
    `双栏左右底边应齐平，实际左底 ${matBox.y + matBox.height}px vs 右底 ${fbBox.y + fbBox.height}px`,
  );

  // 切换左栏加工内容模式（矢量文字 -> 图片处理 -> 矢量文字）时，右栏监视舱高度自动跟随对齐
  const waitDualAligned = (expectedLabel) =>
    page.waitForFunction((label) => {
      if (window.__wbAlignLabel !== label) {
        window.__wbAlignLabel = label;
        window.__wbAlignStable = 0;
      }
      const activeBtn = document.querySelector(".hud-tool-card.active");
      if (!activeBtn || !activeBtn.textContent?.includes(label)) {
        window.__wbAlignStable = 0;
        return false;
      }
      const m = document.querySelector('[data-wb-card="material"]')?.getBoundingClientRect();
      const f = document.querySelector('[data-wb-card="feedback"]')?.getBoundingClientRect();
      const src = document.querySelector('[data-wb-card="source"]');
      const content = src?.querySelector(".wb-card-content");
      const aligned = Boolean(
        m && f && src && content
        && Math.abs((m.y + m.height) - (f.y + f.height)) <= 16
        && src.clientHeight - (content.offsetHeight + 36) <= 24,
      );
      window.__wbAlignStable = aligned ? (window.__wbAlignStable || 0) + 1 : 0;
      return window.__wbAlignStable >= 3;
    }, expectedLabel, { timeout: 3_000 });
  await page.locator('.hud-tool-card:has-text("图片处理")').click();
  await waitDualAligned("图片处理");
  const matBoxImg = await card("material").boundingBox();
  const fbBoxImg = await card("feedback").boundingBox();
  assert.ok(
    Math.abs((matBoxImg.y + matBoxImg.height) - (fbBoxImg.y + fbBoxImg.height)) <= 16,
    `切换到图片处理后双栏左右底边仍应齐平，实际左底 ${matBoxImg.y + matBoxImg.height}px vs 右底 ${fbBoxImg.y + fbBoxImg.height}px`,
  );
  await page.locator('.hud-tool-card:has-text("矢量文字")').click();
  await waitDualAligned("矢量文字");

  // 验证卡片高度紧贴内部内容，底部不留大片空白框
  for (const id of ["link", "source", "material", "feedback"]) {
    const gapPx = await card(id).evaluate((el) => {
      const content = el.querySelector(".wb-card-content");
      return el.clientHeight - (content ? content.offsetHeight + 36 : 0);
    });
    assert.ok(gapPx <= 24, `${id} 卡片底部不应出现大片空白，实际多余高度 ${gapPx}px`);
  }
  const monitorGapPx = await card("monitor").evaluate((el) => {
    const dispatch = el.querySelector(".job-dispatch-card");
    if (!dispatch) return 0;
    const cardRect = el.getBoundingClientRect();
    const dispatchRect = dispatch.getBoundingClientRect();
    return cardRect.bottom - dispatchRect.bottom;
  });
  assert.ok(monitorGapPx <= 32, `加工监视舱底部进度栏下方不应出现大片空白，实际距离底边 ${monitorGapPx}px`);

  const drag = async (id, dx, dy) => {
    const box = await card(id).boundingBox();
    const startX = box.x + Math.min(60, box.width / 2);
    const startY = box.y + 20; // 卡片头部
    await page.mouse.move(startX, startY);
    await page.mouse.down();
    await page.mouse.move(startX + dx / 2, startY + dy / 2, { steps: 4 });
    await page.mouse.move(startX + dx, startY + dy, { steps: 6 });
    await page.mouse.up();
  };

  // 1. 往下拖「通信链路」，位置要变且写进 localStorage
  await drag("link", 0, 320);
  await page.waitForFunction(
    (prev) => document.querySelector('[data-wb-card="link"]')?.style.gridRow !== prev,
    initialLinkRow,
    { timeout: 3_000 },
  ).catch(() => {});
  const movedRow = await gridOf("link");
  assert.notEqual(movedRow, initialLinkRow, `拖动后应换行，实际 ${movedRow}`);
  const stored = await page.evaluate(() => globalThis.localStorage.getItem("moss_wb_layout_v3"));
  assert.ok(stored && stored.includes("version"), "布局应写进 localStorage");

  // 2. 刷新后保持
  await page.reload({ waitUntil: "domcontentloaded" });
  await page.locator(".ob-canvas").waitFor();
  assert.equal(await gridOf("link"), movedRow, "刷新后应保持用户拖过的高度");

  // 3. 折叠只留标题条，内容隐藏且移除纵向缩放把手，展开恢复原来的高度
  const foldButton = page.locator('[data-wb-card="link"] .ob-card-h button');
  // 展开要还原的是折叠前那一刻的高度（首屏读到的 initialSpan 可能早于内容自适应贴合）
  const preCollapseSpan = (await gridOf("link")).match(/span (\d+)$/)?.[1];
  assert.ok(preCollapseSpan, "折叠前应带有效 span 行数");
  await foldButton.click();
  assert.match(await gridOf("link"), /span 8$/, "折叠后高度应收到标题条");
  assert.equal(await card("link").getAttribute("data-wb-collapsed"), "true", "折叠后标记 data-wb-collapsed=true");
  assert.equal(await page.locator('[data-wb-card="link"] [data-wb-resize="s"]').count(), 0, "折叠后移除底部高度缩放把手");
  assert.equal(await page.locator('[data-wb-card="link"] .wb-btn').isVisible(), false, "折叠后卡片主体内容彻底隐藏");
  await foldButton.click();
  // 展开后内容自适应会再贴合一次，等布局稳定（最多 3 秒）再比对，最终高度必须等于折叠前
  const expandedPattern = new RegExp(`span ${preCollapseSpan}$`);
  for (let i = 0; i < 120 && !expandedPattern.test(await gridOf("link")); i += 1) await page.waitForTimeout(25);
  assert.match(await gridOf("link"), expandedPattern, "展开应恢复折叠前的高度");
  assert.equal(await page.locator('[data-wb-card="link"] .wb-btn').isVisible(), true, "展开后卡片主体内容重新显示");

  // 4. 拖右边框可以改宽度
  const beforeCols = await colOf("material");
  const handle = page.locator('[data-wb-card="material"] [data-wb-resize="e"]');
  await handle.scrollIntoViewIfNeeded();
  const handleBox = await handle.boundingBox();
  await page.mouse.move(handleBox.x + handleBox.width / 2, handleBox.y + handleBox.height / 2);
  await page.mouse.down();
  await page.mouse.move(handleBox.x + 220, handleBox.y + handleBox.height / 2, { steps: 8 });
  await page.mouse.up();
  assert.notEqual(await colOf("material"), beforeCols, "拖右边框应改变宽度");

  // 5. 还原默认布局（从右上角「布局」菜单触发）
  await page.locator("#wb-layout-menu-btn").click();
  await page.locator("#wb-layout-reset").click();
  assert.equal(await gridOf("link"), initialLinkRow, "还原后回到默认位置");
  assert.equal(await page.evaluate(() => globalThis.localStorage.getItem("moss_wb_layout_v3")), null, "还原应清掉记忆");

  // 6. 锁定后拖不动
  await page.locator("#wb-layout-menu-btn").click();
  await page.locator("#wb-layout-lock").click();
  assert.equal(await page.locator("#wb-layout-lock").getAttribute("title"), "解锁后可以拖动卡片");
  await page.keyboard.press("Escape");
  await drag("link", 0, 320);
  assert.equal(await gridOf("link"), initialLinkRow, "锁定时拖动不应改变布局");

  // 7. 创作画板（/draw）2026-12-14 v4 全屏纯画布 + 右侧滑出可固定双抽屉 + 原生图形拖拽平移
  await page.goto(new URL("draw", local).href, { waitUntil: "domcontentloaded" });
  await page.locator(".ob-draw-page .ob-board-stage").waitFor({ timeout: 20_000 });
  const fullStageBox = await page.locator(".ob-draw-page .ob-board-stage").boundingBox();
  assert.ok(fullStageBox && fullStageBox.height >= 640, `全屏画板应铺满剩余视口高度（实际 ${fullStageBox?.height}）`);
  assert.equal(await page.locator("#draw-drawer.is-open").count(), 0, "默认打开画板右侧抽屉应收起，画布零挤占");

  // 打开抽屉、切页、固定并排（画布自动让宽）、取消固定并收起恢复全宽
  await page.locator("#draw-tab-craft-btn").click();
  await page.locator("#draw-drawer.is-open").waitFor({ state: "visible", timeout: 5_000 });
  assert.equal(await page.locator("#draw-drawer-tab-craft").getAttribute("aria-selected"), "true");
  await page.locator("#draw-drawer-tab-send").click();
  assert.equal(await page.locator("#draw-drawer-tab-send").getAttribute("aria-selected"), "true");
  await page.locator("#draw-drawer-pin").click();
  await page.waitForFunction((fullW) => {
    const el = document.querySelector(".ob-draw-page .ob-board-stage");
    return Boolean(el && el.getBoundingClientRect().width < fullW - 200);
  }, fullStageBox.width, { timeout: 5_000 });
  const pinnedStageBox = await page.locator(".ob-draw-page .ob-board-stage").boundingBox();
  assert.ok(pinnedStageBox.width < fullStageBox.width - 200, "固定并排后画布应自动让出右侧抽屉宽度");
  await page.locator("#draw-drawer-pin").click();
  await page.locator("#draw-drawer-close").click();
  await page.waitForFunction((fullW) => {
    const el = document.querySelector(".ob-draw-page .ob-board-stage");
    return Boolean(el && Math.abs(el.getBoundingClientRect().width - fullW) <= 4);
  }, fullStageBox.width, { timeout: 5_000 });
  const restoredStageBox = await page.locator(".ob-draw-page .ob-board-stage").boundingBox();
  assert.ok(Math.abs(restoredStageBox.width - fullStageBox.width) <= 4, "收起抽屉后画布应恢复全宽");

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
  const canvasBox = await page.locator(".ob-board-stage .excalidraw canvas.interactive").boundingBox();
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

  // 拖完后图形处于选中态：验证底部药丸就地归层下拉（#draw-ai-bar-layer）与取消选中钮（#draw-ai-bar-clear-sel），以及空图层「+ 参数」展开
  await page.locator("#draw-ai-bar-layer").waitFor({ state: "visible", timeout: 5_000 });
  await page.locator("#draw-ai-bar-layer").selectOption("cut");
  await page.locator("#draw-ai-bar-clear-sel").click();
  await page.locator("#draw-ai-bar").waitFor({ state: "detached", timeout: 5_000 });
  await page.locator("#draw-tab-craft-btn").click();
  await page.locator("#draw-drawer.is-open").waitFor({ state: "visible", timeout: 5_000 });
  assert.equal((await page.locator("#draw-layer-count-cut").innerText()).trim(), "1 个", "就地归层下拉应把图形放入切割层");
  // 空图层图片雕刻默认折叠，点「+ 参数」可展开输入
  assert.equal(await page.locator("#draw-layer-power-image").count(), 0, "空图层默认折叠不铺开空输入框");
  await page.locator("#draw-layer-expand-image").click();
  await page.locator("#draw-layer-power-image").waitFor({ state: "visible", timeout: 5_000 });
  await page.locator("#draw-drawer-close").click();

  // 8. 窄窗口（761–1200px）自动两栏并排，不再整页竖排；手机宽度才单列；拉宽后回到自由布局（2026-11-07 用户决定）
  const sideBySide = async (leftId, rightId, label) => {
    // 卡片内容异步加载时布局还会变：最多等 5 秒到两栏稳定（阈值不变），机器负载高时不在半渲染帧上取样
    let left;
    let right;
    for (const deadline = Date.now() + 5_000; ;) {
      left = await card(leftId).boundingBox();
      right = await card(rightId).boundingBox();
      if ((right.x >= left.x + left.width && Math.abs(right.y - left.y) <= 2) || Date.now() > deadline) break;
      await page.waitForTimeout(25);
    }
    assert.ok(right.x >= left.x + left.width, `${label}：${rightId} 应在 ${leftId} 右侧`);
    assert.ok(Math.abs(right.y - left.y) <= 2, `${label}：两栏顶部对齐`);
  };
  const noHorizontalOverflow = async (label) => {
    const widths = await page.evaluate(() => {
      const main = document.querySelector(".ob-main");
      const root = document.scrollingElement;
      const result = [["文档", root.scrollWidth, root.clientWidth]];
      if (main) result.push([".ob-main", main.scrollWidth, main.clientWidth]);
      return result;
    });
    for (const [name, sw, cw] of widths) {
      assert.ok(sw <= cw, `${label}：${name} 不应横向溢出（${sw} > ${cw}）`);
    }
  };
  // 第 6 段把工作台锁定了（锁定时本来就没有把手），这里清掉工作台记忆回到未锁定的默认布局
  await page.evaluate(() => globalThis.localStorage.removeItem("moss_wb_layout_v3"));
  for (const width of [1180, 960]) {
    await page.setViewportSize({ width, height: 760 });
    await page.goto(new URL("index.html", local).href, { waitUntil: "domcontentloaded" });
    await page.locator(".ob-canvas.ob-canvas--two").waitFor({ timeout: 20_000 });
    await sideBySide("link", "monitor", `工作台 ${width}px`);
    const source = await card("source").boundingBox();
    const link = await card("link").boundingBox();
    assert.ok(source.y > link.y && Math.abs(source.x - link.x) <= 2, `工作台 ${width}px：左栏上下堆叠`);
    // 两栏模式只保留上下边框把手：不能移动、不能改宽，但能调高度
    assert.equal(await page.locator(".wb-handle--e, .wb-handle--w, .wb-handle--se").count(), 0, "两栏模式没有左右与角把手");
    // 无刀路时“加工反馈”默认收起成标题条（2026-11-23 B7），收起的卡本来就没有纵向把手；其余每张展开的卡都要有下边框把手
    const handleReport = await page.evaluate(() =>
      [...document.querySelectorAll("[data-wb-card]")].map((el) => ({
        id: el.dataset.wbCard,
        collapsed: el.dataset.wbCollapsed === "true",
        south: el.querySelectorAll(".wb-handle--s").length,
      })),
    );
    const expandedCards = handleReport.filter((c) => !c.collapsed);
    assert.ok(expandedCards.length >= 4, `两栏模式至少 4 张展开的卡：${JSON.stringify(handleReport)}`);
    assert.ok(expandedCards.every((c) => c.south === 1), `两栏模式每张展开的卡都有下边框把手：${JSON.stringify(handleReport)}`);
    await noHorizontalOverflow(`工作台 ${width}px`);
    await page.goto(new URL("draw", local).href, { waitUntil: "domcontentloaded" });
    await page.locator(".ob-draw-page .ob-board-stage").waitFor({ timeout: 20_000 });
    const narrowStage = await page.locator(".ob-draw-page .ob-board-stage").boundingBox();
    assert.ok(narrowStage && narrowStage.height >= 640, `画板 ${width}px：画布应铺满视口高度（实际 ${narrowStage?.height}）`);
    await noHorizontalOverflow(`画板 ${width}px`);
  }
  await page.setViewportSize({ width: 700, height: 900 });
  await page.goto(new URL("draw", local).href, { waitUntil: "domcontentloaded" });
  await page.locator(".ob-draw-page .ob-board-stage").waitFor({ timeout: 20_000 });
  await noHorizontalOverflow("画板 700px");
  assert.equal(await page.locator("#draw-drawer-pin").isVisible(), false, "窄屏 <= 760px 隐藏图钉按钮防画布归零");
  const mobileExToolbar = page.locator(".ob-board-stage .excalidraw--mobile .App-toolbar").first();
  await mobileExToolbar.waitFor({ state: "visible", timeout: 5_000 });
  await page.waitForFunction(() => {
    const ai = document.querySelector("#draw-ai-generate-btn")?.getBoundingClientRect();
    const tb = document.querySelector(".ob-board-stage .excalidraw--mobile .App-toolbar")?.getBoundingClientRect();
    return Boolean(ai && tb && ai.y >= tb.y + tb.height - 2);
  }, null, { timeout: 5_000 }).catch(() => {});
  const mobileAiBox = await page.locator("#draw-ai-generate-btn").boundingBox();
  assert.ok(mobileAiBox, "700px 窄屏下 AI 生图按钮必须可见");
  const tbBox = await mobileExToolbar.boundingBox();
  assert.ok(tbBox, "700px 窄屏下 Excalidraw 顶部图形栏必须可见");
  assert.ok(
    mobileAiBox.y >= tbBox.y + tbBox.height - 2,
    `窄屏 mobile 模式下 AI 生图按钮须位于 Excalidraw 顶部图形栏下方（ai=${JSON.stringify(mobileAiBox)} toolbar=${JSON.stringify(tbBox)}）`,
  );
  const mobileTabsBox = await page.locator(".ob-board-stage .draw-top-right-tabs").boundingBox();
  assert.ok(mobileTabsBox, "700px 窄屏下右侧抽屉切换按钮必须可见");
  const overlapX = mobileAiBox.x < mobileTabsBox.x + mobileTabsBox.width && mobileAiBox.x + mobileAiBox.width > mobileTabsBox.x;
  const overlapY = mobileAiBox.y < mobileTabsBox.y + mobileTabsBox.height && mobileAiBox.y + mobileAiBox.height > mobileTabsBox.y;
  assert.ok(
    !(overlapX && overlapY),
    `窄屏 mobile 模式下 AI 生图按钮不得与右侧抽屉切换按钮重叠（ai=${JSON.stringify(mobileAiBox)} tabs=${JSON.stringify(mobileTabsBox)}）`,
  );
  await page.goto(new URL("index.html", local).href, { waitUntil: "domcontentloaded" });
  await page.locator(".ob-canvas").waitFor({ timeout: 20_000 });
  assert.equal(await page.locator(".ob-canvas--two").count(), 0, "手机宽度不进两栏");
  const narrowMonitor = await card("monitor").boundingBox();
  const narrowLink = await card("link").boundingBox();
  assert.ok(narrowMonitor.y > narrowLink.y && Math.abs(narrowMonitor.x - narrowLink.x) <= 2, "手机宽度单列堆叠");
  await page.setViewportSize({ width: 1600, height: 1000 });
  await page.locator(".ob-canvas:not(.ob-canvas--two)").waitFor({ timeout: 5_000 });
  assert.equal(await colOf("monitor"), "17 / span 32", "拉宽后回到默认自由布局");

  assert.deepEqual(errors, [], "不应有前端未处理异常");
  console.log("WORKBENCH_LAYOUT_BROWSER_TEST=PASS");
  await context.close();
} finally {
  await close();
}
