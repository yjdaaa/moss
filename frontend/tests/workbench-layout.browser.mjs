// 工作台自由画布浏览器测试：真 React 页面 + 隔离 Vite 回环 + 假桌面端。
// 覆盖：五张卡按栅格定位、每次进入默认锁定、解锁后拖动落盘、刷新后位置保持且重新锁定、还原默认布局。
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

  // 0. 每次进入默认锁定：没有任何把手、没有抓取光标、拖不动，也不显示「还原默认布局」
  const lockButton = page.locator("#wb-layout-lock");
  const assertLocked = async (label) => {
    assert.equal(await lockButton.getAttribute("aria-pressed"), "true", `${label}：应为锁定态`);
    assert.equal((await lockButton.innerText()).trim(), "布局已锁定");
    assert.equal(await page.locator("[data-wb-resize]").count(), 0, `${label}：锁定时不得有拖拽或缩放把手`);
    assert.equal(await page.locator("#wb-layout-reset").count(), 0, `${label}：锁定时不显示还原默认布局`);
    const cursors = await page.locator("[data-wb-card] .ob-card-h, [data-wb-card] .ob-fold-toggle")
      .evaluateAll((els) => els.map((el) => getComputedStyle(el).cursor));
    assert.ok(cursors.length > 0 && cursors.every((c) => !c.includes("grab") && !c.includes("resize")), `${label}：锁定时不得出现抓取光标 ${cursors}`);
  };
  const unlockLayout = async () => {
    await lockButton.click();
    assert.equal(await lockButton.getAttribute("aria-pressed"), "false", "点击后应进入调整布局");
  };
  await assertLocked("首次进入");
  await drag("link", 0, 320);
  assert.equal(await gridOf("link"), initialLinkRow, "默认锁定时拖动不应改变布局");
  assert.equal(await page.evaluate(() => globalThis.localStorage.getItem("moss_wb_layout_v3")), null, "锁定时拖动不应写记忆");
  await unlockLayout();
  assert.equal((await lockButton.innerText()).trim(), "调整布局中 · 完成锁定");
  assert.ok(await page.locator("#wb-layout-reset").isVisible(), "解锁后显示还原默认布局");
  assert.ok(await page.locator("[data-wb-resize]").count() > 0, "解锁后出现缩放把手");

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
  await assertLocked("刷新后");
  // 切到别的页面再回来同样重新锁定，位置仍保持
  await unlockLayout();
  await page.locator(".ob-nav .nav-tab").filter({ hasText: "AI 中心" }).click();
  await page.locator("#ai-center-page").waitFor();
  assert.equal(await lockButton.count(), 0, "离开工作台后顶栏不留锁定按钮");
  await page.locator(".ob-nav .nav-tab").filter({ hasText: "工作台" }).click();
  await page.locator(".ob-canvas").waitFor();
  assert.equal(await gridOf("link"), movedRow, "切页返回后位置保持");
  await assertLocked("切页返回");
  // 旧版本存下的「未锁定」记录：位置照用，仍以锁定态进入
  await page.evaluate(() => {
    const saved = JSON.parse(localStorage.getItem("moss_wb_layout_v3"));
    localStorage.setItem("moss_wb_layout_v3", JSON.stringify({ ...saved, locked: false }));
  });
  await page.reload({ waitUntil: "domcontentloaded" });
  await page.locator(".ob-canvas").waitFor();
  assert.equal(await gridOf("link"), movedRow, "旧记录的位置照旧恢复");
  await assertLocked("旧版未锁定记录");
  await unlockLayout();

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
  const widenedCols = await colOf("material");
  assert.notEqual(widenedCols, beforeCols, "拖右边框应改变宽度");
  // 刷新与切页返回后宽度照旧恢复
  await page.reload({ waitUntil: "domcontentloaded" });
  await page.locator(".ob-canvas").waitFor();
  await page.waitForTimeout(300);
  assert.equal(await colOf("material"), widenedCols, "刷新后保持手动宽度");
  await assertLocked("手动改宽后刷新");
  await page.locator(".ob-nav .nav-tab").filter({ hasText: "AI 中心" }).click();
  await page.locator("#ai-center-page").waitFor();
  await page.locator(".ob-nav .nav-tab").filter({ hasText: "工作台" }).click();
  await page.locator(".ob-canvas").waitFor();
  await page.waitForTimeout(300);
  assert.equal(await colOf("material"), widenedCols, "切页返回后保持手动宽度");
  await assertLocked("手动改宽后切页返回");
  await unlockLayout();

  // 5. 还原默认布局（解锁后顶栏直接触发，仍停在调整态）
  await page.locator("#wb-layout-reset").click();
  assert.equal(await gridOf("link"), initialLinkRow, "还原后回到默认位置");
  assert.equal(await page.evaluate(() => globalThis.localStorage.getItem("moss_wb_layout_v3")), null, "还原应清掉记忆");
  assert.equal(await lockButton.getAttribute("aria-pressed"), "false", "还原后仍可继续调整");

  // 5a. 拖拽 / 缩放进行中用键盘重新锁定：立即放弃这次操作，继续移动与松手都不改布局、不落盘、不触发折叠
  const storedLayout = () => page.evaluate(() => globalThis.localStorage.getItem("moss_wb_layout_v3"));
  const inlineStyle = () => card("link").evaluate((el) => [el.style.transform, el.style.width, el.style.height, el.classList.contains("wb-dragging")]);
  const waitTwoFrames = () => page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  const scrollTop = () => page.locator(".ob-main").evaluate((el) => el.scrollTo(0, 0));
  for (const [label, selector, dx, dy] of [
    ["拖动", '[data-wb-card="link"] .ob-card-h', 120, 240],
    ["改宽", '[data-wb-card="link"] [data-wb-resize="e"]', 220, 0],
    ["改高", '[data-wb-card="link"] [data-wb-resize="s"]', 0, 160],
    ["按住折叠标题小幅拖动", '[data-wb-card="link"] .ob-card-h button', 6, 0],
  ]) {
    const before = [await gridOf("link"), await colOf("link"), await storedLayout()];
    await scrollTop();
    const box = await page.locator(selector).boundingBox();
    const [x, y] = [box.x + Math.min(60, box.width / 2), box.y + box.height / 2];
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x + dx, y + dy, { steps: 6 });
    assert.equal((await inlineStyle())[3], true, `${label}：应已进入拖拽`);
    await lockButton.focus();
    await page.keyboard.press("Enter");
    await assertLocked(`${label}中途锁定`);
    assert.deepEqual(await inlineStyle(), ["", "", "", false], `${label}：锁定后立即撤掉临时位移与尺寸`);
    await page.mouse.move(x + dx + 5, y + dy, { steps: 3 });
    assert.deepEqual(await inlineStyle(), ["", "", "", false], `${label}：锁定后继续移动不得再跟手`);
    await page.mouse.up();
    await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
    assert.deepEqual([await gridOf("link"), await colOf("link"), await storedLayout()], before, `${label}：松手后布局与记忆都不变`);
    assert.notEqual(await card("link").getAttribute("data-wb-collapsed"), "true", `${label}：松手不得触发折叠`);
    await unlockLayout();
  }

  // 5a-1. 解锁拖拽途中窗口失焦：立即放弃这次拖拽、不落盘，之后移动与松手无效，重新拖拽正常
  {
    const before = [await gridOf("link"), await colOf("link"), await storedLayout()];
    await scrollTop();
    const box = await card("link").boundingBox();
    const [x, y] = [box.x + 60, box.y + 20];
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x + 120, y + 240, { steps: 6 });
    const dragging = await inlineStyle();
    assert.ok(dragging[0] && dragging[3], "失焦前应已进入拖拽并有临时位移");
    await page.evaluate(() => window.dispatchEvent(new Event("blur")));
    assert.deepEqual(await inlineStyle(), ["", "", "", false], "失焦后立即撤掉临时位移与尺寸");
    await page.mouse.move(x + 140, y + 260, { steps: 3 });
    assert.deepEqual(await inlineStyle(), ["", "", "", false], "失焦后继续移动不得再跟手");
    await page.mouse.up();
    await waitTwoFrames();
    assert.deepEqual([await gridOf("link"), await colOf("link"), await storedLayout()], before, "失焦后卡片回到原位且不落盘");
    assert.equal(await lockButton.getAttribute("aria-pressed"), "false", "失焦不改变解锁状态");
    await drag("link", 0, 320);
    await waitTwoFrames();
    assert.notEqual(await gridOf("link"), before[0], "失焦后重新拖拽应正常移动");
    assert.ok(await storedLayout(), "失焦后重新拖拽应正常落盘");
    await page.locator("#wb-layout-reset").click();
  }

  // 5a-2. 拖拽未松手时另一指针点急停：无论是否已重新锁定、是否正赶上原指针松手，急停都必须真实触发；
  //       只有落回原卡片折叠标题的那一次松手点击被忽略。
  await page.evaluate(() => {
    window.__estopRequests = 0;
    window.addEventListener("moss:estop-request", () => { window.__estopRequests += 1; });
  });
  const estopRequests = () => page.evaluate(() => window.__estopRequests);
  const isFolded = async () => (await card("link").getAttribute("data-wb-collapsed")) === "true";
  const cdp = await context.newCDPSession(page);
  const tapEstopByTouch = async () => {
    const box = await page.locator("#nav-estop").boundingBox();
    const point = { x: box.x + box.width / 2, y: box.y + box.height / 2, id: 7 };
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [point] });
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  };
  // 另一指针松手与点击落在同一任务里（最容易被误吞的时序）
  const tapEstopSameTask = () => page.evaluate(() => {
    const button = document.querySelector("#nav-estop");
    for (const type of ["pointerdown", "pointerup"]) {
      button.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, pointerId: 99, pointerType: "touch" }));
    }
    button.click();
  });
  // 原指针松手的同一任务里点击指定按钮
  const clickOnRelease = (selector) => page.evaluate((sel) => {
    window.addEventListener("pointerup", () => document.querySelector(sel).click(), { once: true });
  }, selector);
  const grabFoldTitle = async () => {
    await scrollTop();
    const box = await foldButton.boundingBox();
    const [x, y] = [box.x + 60, box.y + box.height / 2];
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x + 6, y, { steps: 3 });
    assert.equal((await inlineStyle())[3], true, "应已进入拖拽");
  };
  const relockByKeyboard = async () => {
    await lockButton.focus();
    await page.keyboard.press("Enter");
    await assertLocked("拖拽中途锁定");
  };
  const expectEstop = async (label, action) => {
    const before = await estopRequests();
    await action();
    await page.waitForFunction((n) => window.__estopRequests > n, before, { timeout: 3_000 })
      .catch(() => assert.fail(`${label}：急停点击被吞，没有触发急停`));
    assert.equal(await estopRequests(), before + 1, `${label}：急停应恰好触发一次`);
    // 没有连接设备时急停会弹提示框，关掉再继续
    const dialog = page.getByTestId("app-dialog");
    await dialog.waitFor({ timeout: 5_000 });
    await page.keyboard.press("Escape");
    await dialog.waitFor({ state: "hidden", timeout: 5_000 });
  };
  for (const [name, tap] of [["真实触摸", tapEstopByTouch], ["同任务点击", tapEstopSameTask]]) {
    await grabFoldTitle();
    await expectEstop(`拖拽中（未锁定）${name}`, tap);
    assert.equal((await inlineStyle())[3], true, `${name}：另一指针松手不得结束原拖拽`);
    await relockByKeyboard();
    await expectEstop(`重新锁定后原指针未松手 ${name}`, tap);
    await page.mouse.up();
    await waitTwoFrames();
    assert.equal(await isFolded(), false, `${name}：点过急停后原指针松手仍不得触发折叠`);
    await unlockLayout();
  }
  await grabFoldTitle();
  await relockByKeyboard();
  await clickOnRelease("#nav-estop");
  await expectEstop("重新锁定后原指针松手的同一刻", () => page.mouse.up());
  await waitTwoFrames();
  assert.equal(await isFolded(), false, "松手同一刻点急停：折叠仍不得被触发");
  await unlockLayout();
  await grabFoldTitle();
  await clickOnRelease("#nav-estop");
  await expectEstop("正常拖完松手的同一刻", () => page.mouse.up());
  await waitTwoFrames();
  assert.equal(await isFolded(), false, "正常拖完松手不得触发折叠");
  // 窗口失焦或原指针被系统取消后，不再残留任何点击拦截
  for (const [label, abort] of [
    ["窗口失焦", () => window.dispatchEvent(new Event("blur"))],
    ["指针取消", () => window.dispatchEvent(new PointerEvent("pointercancel", { pointerId: window.__dragPointerId }))],
  ]) {
    await page.evaluate(() => window.addEventListener("pointerdown", (e) => { window.__dragPointerId = e.pointerId; }, { once: true, capture: true }));
    await grabFoldTitle();
    await relockByKeyboard();
    await page.evaluate(abort);
    await page.mouse.move(700, 5);
    await clickOnRelease('[data-wb-card="link"] .ob-fold-toggle');
    await page.mouse.up();
    await waitTwoFrames();
    assert.equal(await isFolded(), true, `${label}后折叠标题的点击应照常生效`);
    await foldButton.click();
    assert.equal(await isFolded(), false);
    await unlockLayout();
  }
  // 松手点击只忽略原指针的那一次：别的指针点原标题条、或同一刻的第二次点击都照常生效
  for (const [label, clickTitle] of [
    ["另一指针点原标题条", (el) => el.dispatchEvent(new PointerEvent("click", { bubbles: true, cancelable: true, pointerId: 99, pointerType: "touch" }))],
    ["第二次点原标题条", (el) => { el.click(); el.click(); }],
  ]) {
    await grabFoldTitle();
    await foldButton.evaluate((el, source) => {
      const run = new Function(`return (${source})`)();
      window.addEventListener("pointerup", () => run(el), { once: true });
    }, clickTitle.toString());
    await page.mouse.move(700, 5); // 松手点移出标题条，排除真实 click 的干扰
    await page.mouse.up();
    await waitTwoFrames();
    assert.equal(await isFolded(), true, `${label}应照常折叠`);
    await foldButton.click();
    assert.equal(await isFolded(), false);
    await page.locator("#wb-layout-reset").click();
  }
  await cdp.detach();
  await page.locator("#wb-layout-reset").click();

  // 5b. 手动拉高的高度：刷新、切页、收起后再存盘都保持；双击把手或还原默认布局才回到自动高度
  const settleFit = () => page.waitForTimeout(300); // 等挂载后的内容自适应跑完，确认它没有覆写手动高度
  const spanOf = async (id) => Number((await gridOf(id)).match(/span (\d+)$/)[1]);
  const autoSpan = await spanOf("link");
  const southHandle = page.locator('[data-wb-card="link"] [data-wb-resize="s"]');
  const pullTaller = async () => {
    await scrollTop();
    const box = await southHandle.boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2 + 180, { steps: 8 });
    await page.mouse.up();
  };
  const reloadHome = async () => {
    await page.reload({ waitUntil: "domcontentloaded" });
    await page.locator(".ob-canvas").waitFor();
    await settleFit();
  };
  await pullTaller();
  const manualSpan = await spanOf("link");
  assert.ok(manualSpan >= autoSpan + 10, `拖下边框应拉高（${autoSpan} → ${manualSpan}）`);
  await reloadHome();
  assert.equal(await spanOf("link"), manualSpan, "刷新后保持手动高度");
  await assertLocked("手动改高后刷新");
  await page.locator(".ob-nav .nav-tab").filter({ hasText: "AI 中心" }).click();
  await page.locator("#ai-center-page").waitFor();
  await page.locator(".ob-nav .nav-tab").filter({ hasText: "工作台" }).click();
  await page.locator(".ob-canvas").waitFor();
  await settleFit();
  assert.equal(await spanOf("link"), manualSpan, "切页返回后保持手动高度");
  await assertLocked("手动改高后切页返回");
  // 收起这张卡后再拖别的卡片落盘，刷新后展开仍是手动高度
  await unlockLayout();
  await foldButton.click();
  assert.equal(await spanOf("link"), 8);
  await drag("material", 0, 160);
  const materialSpot = async () => [await gridOf("material"), await colOf("material")];
  const savedMaterial = await materialSpot();
  for (let round = 1; round <= 3; round += 1) {
    await reloadHome();
    assert.equal(await spanOf("link"), 8, "刷新后仍是收起状态");
    assert.deepEqual(await materialSpot(), savedMaterial, `第 ${round} 次存盘刷新后材质卡片不得漂移`);
    // 原地小幅拖动：位置不变但会再存一次盘
    await unlockLayout();
    await scrollTop();
    await drag("material", 6, 0);
    assert.deepEqual(await materialSpot(), savedMaterial, `第 ${round} 次原地存盘不改位置`);
  }
  await reloadHome();
  await foldButton.click();
  await settleFit();
  assert.equal(await spanOf("link"), manualSpan, "收起时存过盘，展开仍回到手动高度");
  await foldButton.click();
  assert.deepEqual(await materialSpot(), savedMaterial, "展开再收起后材质卡片回到原位");
  await foldButton.click();
  await settleFit();
  // 没有手动高度的卡片收起时存盘，刷新后展开仍能恢复到内容高度
  const sourceFold = page.locator('[data-wb-card="source"] .ob-fold-toggle');
  const sourceAuto = await spanOf("source");
  await unlockLayout();
  await sourceFold.click();
  await scrollTop();
  await drag("source", 6, 0);
  await reloadHome();
  assert.equal(await spanOf("source"), 8, "自动高度卡片刷新后仍是收起状态");
  await sourceFold.click();
  await settleFit();
  assert.equal(await spanOf("source"), sourceAuto, "自动高度卡片展开后贴合内容");
  // 双击下边框恢复自动高度，刷新后不再回到手动高度
  await unlockLayout();
  await southHandle.dblclick();
  assert.equal(await spanOf("link"), autoSpan, "双击把手恢复自动高度");
  await reloadHome();
  assert.equal(await spanOf("link"), autoSpan, "双击恢复后刷新不再套用旧的手动高度");
  // 还原默认布局同样清掉手动高度
  await unlockLayout();
  await pullTaller();
  assert.ok(await spanOf("link") >= autoSpan + 10);
  await page.locator("#wb-layout-reset").click();
  assert.equal(await gridOf("link"), initialLinkRow, "还原后回到默认高度");
  await reloadHome();
  assert.equal(await gridOf("link"), initialLinkRow, "还原后刷新仍是默认高度");
  assert.equal(await storedLayout(), null);
  await unlockLayout();

  // 6. 点「完成锁定」后收起把手并拖不动
  await lockButton.click();
  await assertLocked("完成锁定后");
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
  // 清掉工作台记忆回到默认布局；每次进入都是锁定态，检查把手前先解锁
  await page.evaluate(() => globalThis.localStorage.removeItem("moss_wb_layout_v3"));
  for (const width of [1180, 960]) {
    await page.setViewportSize({ width, height: 760 });
    await page.goto(new URL("index.html", local).href, { waitUntil: "domcontentloaded" });
    await page.locator(".ob-canvas.ob-canvas--two").waitFor({ timeout: 20_000 });
    await sideBySide("link", "monitor", `工作台 ${width}px`);
    const source = await card("source").boundingBox();
    const link = await card("link").boundingBox();
    assert.ok(source.y > link.y && Math.abs(source.x - link.x) <= 2, `工作台 ${width}px：左栏上下堆叠`);
    assert.equal(await page.locator("[data-wb-resize]").count(), 0, `工作台 ${width}px：默认锁定时没有把手`);
    await unlockLayout();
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
