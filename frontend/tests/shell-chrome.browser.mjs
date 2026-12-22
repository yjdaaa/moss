// 外壳浏览器测试（2026-11-09）：左侧导航可收起为图标栏、顶栏可精简，两者记在本机；
// 精简顶栏时急停按钮保持完整；侧栏与顶栏为半透明。真 React 页面 + 隔离 Vite 回环 + 假桌面端。
// Run: node tests/shell-chrome.browser.mjs   (from frontend/; needs Playwright + Edge/Chrome)
import assert from "node:assert/strict";
import path from "node:path";
import { openTestPage } from "./_harness.mjs";

const shotDir = process.env.SHELL_SHOT_DIR || "";

const { local, context, page, close } = await openTestPage({ viewport: { width: 1440, height: 900 } });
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
  const side = page.locator("aside.ob-side");
  const top = page.locator("header.ob-top");
  await side.waitFor({ timeout: 20_000 });
  const waitFrames = () =>
    page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  const waitTransitionsDone = (selector) =>
    page.evaluate((sel) => new Promise((resolve) => {
      const el = document.querySelector(sel);
      const running = el ? el.getAnimations().filter((a) => a instanceof CSSTransition && a.playState === "running") : [];
      if (running.length === 0) {
        requestAnimationFrame(() => requestAnimationFrame(resolve));
        return;
      }
      Promise.allSettled(running.map((a) => a.finished)).then(() => {
        requestAnimationFrame(() => requestAnimationFrame(resolve));
      });
    }), selector);
  const sideWidth = async () => Math.round((await side.boundingBox()).width);
  const alphaOf = (locator) =>
    locator.evaluate((el) => {
      const style = getComputedStyle(el);
      const color = style.backgroundColor !== "rgba(0, 0, 0, 0)" ? style.backgroundColor : style.backgroundImage;
      const alphas = [...color.matchAll(/rgba\([^)]*,\s*([\d.]+)\)/g)].map((m) => Number(m[1]));
      return alphas.length ? Math.max(...alphas) : 1;
    });

  // 默认：侧栏展开、顶栏完整，且都是半透明；左侧当前页指示条不被侧栏左边界裁切，展开过渡中段文字不竖排折行
  assert.ok((await sideWidth()) >= 200, "默认侧栏展开");
  assert.equal(await side.getAttribute("data-collapsed"), "false");
  assert.equal(await top.getAttribute("data-compact"), "false");
  assert.ok((await alphaOf(side)) <= 0.55, "侧栏半透明");
  assert.ok((await alphaOf(top)) <= 0.55, "顶栏半透明");
  assert.match(await page.locator("#nav-hardware-status").innerText(), /\S/, "顶栏状态胶囊带文字");
  const activeBarGeometry = await page.evaluate(() => {
    const sideEl = document.querySelector("aside.ob-side");
    const activeEl = document.querySelector(".ob-nav-item.on");
    const sideLeft = sideEl.getBoundingClientRect().left;
    const barLeft = activeEl.getBoundingClientRect().left + parseFloat(getComputedStyle(activeEl, "::before").left);
    const shell = document.querySelector(".ob-shell");
    shell.style.transition = "none";
    shell.style.gridTemplateColumns = "95px minmax(0, 1fr)";
    const maxMidHeight = Math.max(...[...document.querySelectorAll(".ob-nav .ob-nav-item")].map((el) => el.getBoundingClientRect().height));
    shell.style.gridTemplateColumns = "";
    shell.style.transition = "";
    return { sideLeft, barLeft, maxMidHeight };
  });
  assert.ok(activeBarGeometry.barLeft >= activeBarGeometry.sideLeft, `当前页指示条不应越过侧栏左边界被裁切 (${activeBarGeometry.barLeft} < ${activeBarGeometry.sideLeft})`);
  assert.ok(activeBarGeometry.maxMidHeight <= 48, `侧栏宽度过渡中段导航文字不应竖排折成多行，实测最大高度 ${activeBarGeometry.maxMidHeight}px`);

  // 在断点两侧用同一张长工作台实滚，避免只检查 overflow 声明却漏掉根视口被撑开。
  await page.locator(".ob-canvas").waitFor();
  await page.setViewportSize({ width: 901, height: 540 });
  await waitFrames();
  const main = page.locator(".ob-main");
  const mainTop = () => main.evaluate((el) => el.scrollTop);
  const checkPageDown = async (label) => {
    const before = await mainTop();
    // 等键盘滚动动画结束再设置历史滚位，避免后续帧覆盖测试写入的 scrollTop。
    const scrolled = page.evaluate(() => new Promise((resolve) => {
      const el = document.querySelector(".ob-main");
      const timeout = setTimeout(() => resolve(el.scrollTop), 5_000);
      el.addEventListener("scrollend", () => {
        clearTimeout(timeout);
        resolve(el.scrollTop);
      }, { once: true });
    }));
    await page.keyboard.press("PageDown");
    const after = await scrolled;
    assert.ok(after > before + 100, `${label}直接按 PageDown 应翻动主区（${before} → ${after}）`);
  };
  await checkPageDown("首屏工作台");
  const desktop = await main.evaluate((el) => {
    el.scrollTop = 100;
    const style = getComputedStyle(el);
    const thumb = getComputedStyle(el, "::-webkit-scrollbar-thumb");
    return {
      overflow: style.overflowY,
      scrollTop: el.scrollTop,
      rootOverflow: [document.documentElement, document.body].some((root) => root.scrollHeight > root.clientHeight),
      backgroundRight: document.querySelector(".cyber-background-container").getBoundingClientRect().right,
      top: el.querySelector(".ob-top").getBoundingClientRect().top,
      padding: style.scrollPaddingTop,
      expectedPadding: `${el.querySelector(".ob-top").offsetHeight + 12}px`,
      hitWidth: getComputedStyle(el, "::-webkit-scrollbar").width,
      border: thumb.borderWidth,
      clip: thumb.backgroundClip,
    };
  });
  assert.equal(desktop.overflow, "auto", "桌面主区独立纵向滚动");
  assert.equal(desktop.scrollTop, 100);
  assert.equal(desktop.rootOverflow, false, "html/body 不得出现纵向溢出");
  assert.equal(desktop.backgroundRight, 901, "等离子背景须铺满窗口右缘");
  assert.equal(desktop.top, 0, "主区滚动时顶栏吸顶");
  assert.equal(desktop.padding, desktop.expectedPadding);
  assert.equal(desktop.hitWidth, "10px");
  assert.equal(desktop.border, "3px");
  assert.equal(desktop.clip, "content-box");

  await side.getByRole("button", { name: "材料实验室" }).click();
  await page.locator(".material-lab-page").waitFor();
  await waitFrames();
  assert.equal(await mainTop(), 0, "侧栏打开新页面应回顶");
  await checkPageDown("侧栏切到材料实验室后");
  await main.evaluate((el) => { el.scrollTop = 315; });
  await page.goBack();
  await page.locator(".ob-canvas").waitFor();
  await waitFrames();
  assert.equal(await mainTop(), desktop.scrollTop, "后退恢复工作台滚位");
  await page.goForward();
  await page.locator(".material-lab-page").waitFor();
  await waitFrames();
  assert.equal(await mainTop(), 315, "前进恢复材料实验室滚位");
  await page.goBack();
  await page.locator(".ob-canvas").waitFor();

  await page.setViewportSize({ width: 900, height: 540 });
  await waitFrames();
  await page.evaluate(() => window.scrollTo(0, 100));
  assert.equal(await page.evaluate(() => window.scrollY), 100, "900px 窄屏仍由文档滚动");
  assert.equal(await main.evaluate((el) => el.scrollTop), 0);
  await page.evaluate(() => window.scrollTo(0, 0));
  await page.setViewportSize({ width: 1440, height: 900 });
  await waitFrames();

  // 工作台底部控制台抽屉：支持收起成单行并跨刷新记忆，点击任一 role="tab" 标签自动重新展开
  assert.equal(await page.locator("#bottomDrawer").getAttribute("data-collapsed"), "false");
  await page.locator("#drawer-fold-toggle").click();
  assert.equal(await page.locator("#bottomDrawer").getAttribute("data-collapsed"), "true", "点击收起后底部抽屉收成单行顶栏");
  assert.equal(await page.locator("#consoleFeed").count(), 0, "收起后隐藏终端内容区");
  await page.locator("#tab-mcp-bridge").click();
  assert.equal(await page.locator("#bottomDrawer").getAttribute("data-collapsed"), "false", "收起态点击标签自动重新展开");
  await page.locator("#tab-console-feed").click();

  if (shotDir) await page.screenshot({ path: path.join(shotDir, "shell-default.png") });

  // 收起侧栏：只留图标，名称放到悬停提示，内容区跟着变宽
  await page.locator("#side-collapse-toggle").click();
  await page.waitForFunction(() => {
    const el = document.querySelector("aside.ob-side");
    return el?.getAttribute("data-collapsed") === "true" && el.getBoundingClientRect().width <= 80;
  }, null, { timeout: 5_000 });
  await waitTransitionsDone(".ob-shell");
  assert.equal(await side.getAttribute("data-collapsed"), "true");
  assert.ok((await sideWidth()) <= 80, `收起后侧栏只留图标宽度，实际 ${await sideWidth()}`);
  const firstItem = side.locator(".ob-nav .ob-nav-item").first();
  assert.equal(await firstItem.getAttribute("title"), "雕刻工作台", "收起后悬停显示名称");
  assert.equal(await firstItem.locator("span").first().isVisible(), false, "收起后不显示文字");
  assert.equal(await page.locator("#side-collapse-toggle").getAttribute("aria-expanded"), "false");

  // 精简顶栏：化为右上角悬浮胶囊，释放顶部全宽高度，状态只留图标，急停按钮文字不变，切换按钮固定在右侧不跳位
  const toggleXBefore = (await page.locator("#top-compact-toggle").boundingBox()).x;
  await page.locator("#top-compact-toggle").click();
  await page.waitForFunction(() => {
    const el = document.querySelector("header.ob-top");
    return el?.getAttribute("data-compact") === "true"
      && el.getBoundingClientRect().width < 420
      && document.documentElement.style.getPropertyValue("--ob-top-h") === "0px";
  }, null, { timeout: 5_000 });
  await waitTransitionsDone("header.ob-top");
  assert.equal(await top.getAttribute("data-compact"), "true");
  assert.equal(await main.evaluate((el) => getComputedStyle(el).scrollPaddingTop), "56px", "精简顶栏保留滚动避让");
  assert.equal(await top.locator(".ob-title").isVisible(), false, "收起后隐藏左侧大标题，释放全宽顶栏");
  const topBox = await top.boundingBox();
  assert.ok(topBox.width < 420, `收起后化为右上角紧凑悬浮胶囊，实际宽度 ${topBox.width}`);
  const toggleXAfter = (await page.locator("#top-compact-toggle").boundingBox()).x;
  assert.ok(Math.abs(toggleXAfter - toggleXBefore) <= 24, `收起按钮固定在右侧不跳位 (${toggleXBefore} -> ${toggleXAfter})`);
  assert.equal(await page.evaluate(() => document.documentElement.style.getPropertyValue("--ob-top-h")), "0px");
  assert.match(await page.evaluate(() => document.documentElement.style.getPropertyValue("--ob-compact-top-w")), /^\d+px$/, "收起后写入实测胶囊避让宽度");
  assert.equal(await page.locator("#nav-hardware-status span").isVisible(), false, "精简后状态胶囊只留图标");
  assert.equal(await page.locator("#nav-hardware-status svg").isVisible(), true);
  assert.equal((await page.locator("#nav-estop").innerText()).trim(), "急停 0x18", "急停按钮保持完整");
  assert.ok(await page.locator("#nav-estop").isVisible());
  if (shotDir) await page.screenshot({ path: path.join(shotDir, "shell-collapsed.png") });

  // 键盘聚焦 <select> 按空格弹出曜石毛玻璃浮层，Home / End 切换首尾项，按 Escape 收起；点击外层 <label> 文字同样弹出浮层
  const firstSelect = page.locator("select").first();
  if (await firstSelect.count()) {
    await firstSelect.focus();
    await page.keyboard.press(" ");
    await page.locator(".ob-select-popover").waitFor({ timeout: 5_000 });
    await page.keyboard.press("End");
    const lastIdx = await page.locator(".ob-select-option").count() - 1;
    assert.equal(await page.locator(".ob-select-option.is-active").getAttribute("data-ob-idx"), String(lastIdx), "End 键跳至末项");
    await page.keyboard.press("Home");
    assert.equal(await page.locator(".ob-select-option.is-active").getAttribute("data-ob-idx"), "0", "Home 键跳至首项");
    await page.keyboard.press("Escape");
    await page.locator(".ob-select-popover").waitFor({ state: "detached", timeout: 5_000 });
  }
  await page.locator('.ob-nav-item[title="创作画板"], .ob-nav-item:has-text("创作画板")').first().click();
  await page.locator("#draw-tab-craft-btn").waitFor({ state: "visible", timeout: 15_000 });
  await page.locator(".ob-board-stage .excalidraw .App-toolbar").waitFor({ state: "visible", timeout: 15_000 });
  await waitFrames();
  // 精简顶栏下，右上抽屉开关下移避开顶栏且不得与 Excalidraw 中央图形工具栏重叠
  const craftTabBox = await page.locator("#draw-tab-craft-btn").boundingBox();
  const exToolbarBox = await page.locator(".ob-board-stage .excalidraw .App-toolbar").boundingBox();
  assert.ok(craftTabBox, "画板右上「工艺与图层」抽屉入口必须可见");
  assert.ok(exToolbarBox, "Excalidraw 中央图形工具栏必须可见");
  const collides = !(
    craftTabBox.x + craftTabBox.width <= exToolbarBox.x + 1
    || craftTabBox.x >= exToolbarBox.x + exToolbarBox.width - 1
    || craftTabBox.y + craftTabBox.height <= exToolbarBox.y + 1
    || craftTabBox.y >= exToolbarBox.y + exToolbarBox.height - 1
  );
  assert.equal(collides, false, "精简顶栏下画板右上抽屉入口不得叠压 Excalidraw 中央工具栏");
  await page.locator("#draw-tab-craft-btn").click();
  await page.locator("#draw-drawer.is-open").waitFor({ timeout: 5_000 });
  await waitTransitionsDone("#draw-drawer");
  const drawLabel = page.locator("#draw-material-pane label").filter({ has: page.locator("select") }).first();
  await drawLabel.scrollIntoViewIfNeeded();
  // 滚动事件在下一帧才派发，而下拉框收到滚动即关闭：等两帧让滚动事件先派发完再点，避免刚弹出就被迟到的 scroll 关掉
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const drawLabelBox = await drawLabel.boundingBox();
  await page.mouse.click(drawLabelBox.x + 8, drawLabelBox.y + 6);
  await page.locator(".ob-select-popover").waitFor({ timeout: 5_000 });
  await page.keyboard.press("Escape");
  await page.locator(".ob-select-popover").waitFor({ state: "detached", timeout: 5_000 });
  // 精简顶栏下固定并排抽屉时，抽屉关闭钮仍不得被右上精简顶栏遮挡；缩窄到 901–1120px 退回悬浮态后内容区不坍塌、顶栏不遮挡且隐藏重复底栏
  await page.locator("#draw-drawer-pin").click();
  await waitTransitionsDone("#draw-drawer");
  await page.setViewportSize({ width: 1040, height: 760 });
  await page.waitForFunction(() => window.innerWidth === 1040, null, { timeout: 5_000 });
  await waitTransitionsDone("#draw-drawer");
  const compactTopBox = await top.boundingBox();
  const narrowDrawerBox = await page.locator("#draw-drawer.is-open").boundingBox();
  const narrowPaneBox = await page.locator("#draw-drawer.is-open .draw-drawer-pane-host:not([hidden])").boundingBox();
  const narrowCloseBox = await page.locator("#draw-drawer-close").boundingBox();
  const narrowCraftTabBox = await page.locator("#draw-tab-craft-btn").boundingBox();
  assert.ok(compactTopBox, "精简顶栏必须可见");
  assert.ok(narrowDrawerBox && narrowDrawerBox.height >= 400, `901–1120px 精简顶栏+图钉态抽屉不得坍塌（height=${narrowDrawerBox?.height}）`);
  assert.ok(narrowPaneBox && narrowPaneBox.height >= 200, `901–1120px 精简顶栏+图钉态抽屉内容区不得为 0（height=${narrowPaneBox?.height}）`);
  assert.ok(narrowCloseBox && narrowCraftTabBox, "901–1120px 下关闭钮与右上抽屉入口必须可见");
  assert.ok(narrowCloseBox.y >= compactTopBox.y + compactTopBox.height - 2, "901–1120px 退回悬浮抽屉后关闭钮须位于精简顶栏下方");
  assert.ok(narrowCraftTabBox.y >= compactTopBox.y + compactTopBox.height - 2, "901–1120px 精简顶栏下右上抽屉开关须回到下移避让位");
  assert.equal(await page.locator("#draw-board-action-bar").isVisible(), false, "901–1120px 悬浮抽屉展开时须隐藏底部重复药丸避免右半截被压住");
  await page.setViewportSize({ width: 1280, height: 760 });
  await page.waitForFunction(() => window.innerWidth === 1280, null, { timeout: 5_000 });
  await waitFrames();
  // 在抽屉内按 Escape 收起抽屉，校验 inert 生效且焦点归还至对应触发按钮
  await page.locator("#draw-drawer-tab-craft").focus();
  await page.keyboard.press("Escape");
  await page.locator("#draw-drawer:not(.is-open)").waitFor({ timeout: 5_000 });
  assert.equal(await page.evaluate(() => Boolean(document.getElementById("draw-drawer")?.inert)), true, "抽屉收起后须设置 inert 防止隐藏焦点滞留");
  await page.waitForFunction(() => document.activeElement?.id === "draw-tab-craft-btn", null, { timeout: 5_000 });
  await page.locator('.ob-nav-item[title="雕刻工作台"], .ob-nav-item:has-text("雕刻工作台")').first().click();
  await page.locator(".ob-canvas").waitFor({ state: "visible", timeout: 10_000 });
  await main.evaluate((el) => el.scrollTo(0, 0));
  await waitFrames();

  // 点击顶栏小智状态胶囊可直达语音中心，再点硬件状态胶囊打开统一设备连接面板（按 Escape 关闭）
  await page.locator("#nav-mcp-status").click();
  await page.waitForFunction(() => window.location.pathname === "/voice", null, { timeout: 5_000 });
  await waitFrames();
  assert.equal(new URL(page.url()).pathname, "/voice", "点击小智胶囊跳转语音中心");
  await page.locator("#nav-hardware-status").click();
  await page.locator("#device-connection-modal").waitFor({ timeout: 5_000 });
  assert.equal(new URL(page.url()).pathname, "/voice", "点击硬件胶囊在当前页打开统一连接面板");
  await page.keyboard.press("Escape");
  await page.locator("#device-connection-modal").waitFor({ state: "detached", timeout: 5_000 });

  // 记在本机：刷新后保持
  await page.reload({ waitUntil: "domcontentloaded" });
  await side.waitFor();
  await waitFrames();
  assert.equal(await side.getAttribute("data-collapsed"), "true", "刷新后侧栏仍收起");
  assert.equal(await top.getAttribute("data-compact"), "true", "刷新后顶栏仍精简");

  // 再点一次恢复
  await page.locator("#side-collapse-toggle").click();
  await page.locator("#top-compact-toggle").click();
  await page.waitForFunction(() => {
    const el = document.querySelector("aside.ob-side");
    return el && el.getBoundingClientRect().width >= 200;
  }, null, { timeout: 5_000 });
  await waitTransitionsDone(".ob-shell");
  assert.ok((await sideWidth()) >= 200, "展开后恢复原宽度");
  assert.equal(await page.locator("#nav-hardware-status span").isVisible(), true);

  // 窄屏：侧栏收成单行紧凑横排（不再折成多行），不显示收起按钮，更窄屏内层横滑时不挤压重叠且不产生整页横向溢出
  await page.setViewportSize({ width: 820, height: 900 });
  await page.waitForFunction(() => window.innerWidth === 820, null, { timeout: 5_000 });
  await waitFrames();
  assert.equal(await page.locator("#side-collapse-toggle").isVisible(), false, "窄屏不显示收起按钮");
  const narrowSideBox = await side.boundingBox();
  assert.ok(narrowSideBox.height <= 64, `窄屏顶部导航应保持单行紧凑高度，实测 ${narrowSideBox.height}px`);
  await page.setViewportSize({ width: 600, height: 900 });
  await page.waitForFunction(() => window.innerWidth === 600, null, { timeout: 5_000 });
  await waitFrames();
  const mobileNavMetrics = await page.evaluate(() => {
    const navEl = document.querySelector(".ob-nav");
    const footEl = document.querySelector(".ob-side-foot");
    return {
      navShrunk: navEl.scrollWidth > navEl.clientWidth + 1,
      footOverlap: navEl.offsetLeft + navEl.offsetWidth > footEl.offsetLeft + 1,
      docOverflow: document.scrollingElement.scrollWidth > document.documentElement.clientWidth,
    };
  });
  assert.equal(mobileNavMetrics.navShrunk, false, "极窄屏下 .ob-nav 不被压缩截断，整体交给 .ob-side 横向滚动");
  assert.equal(mobileNavMetrics.footOverlap, false, "极窄屏下导航项与右侧偏好设置按钮不重叠");
  assert.equal(mobileNavMetrics.docOverflow, false, "极窄屏导航不撑出整页横向滚动");

  assert.deepEqual(errors, [], "页面无脚本错误");
  console.log("SHELL_CHROME_BROWSER_TEST=PASS");
} finally {
  await close();
}
