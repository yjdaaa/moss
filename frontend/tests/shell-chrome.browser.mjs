// 新外壳浏览器测试（版本三）：五页签导航、多级路由层级返回与刷新驻留、旧地址重定向、
// 主区独立滚动与滚位恢复、960 宽窗口适配、主题切换、首页四卡与全部作品、连接弹层下拉键盘操作。
// Run: node tests/shell-chrome.browser.mjs   (from frontend/; needs Playwright + Edge/Chrome)
import assert from "node:assert/strict";
import { openApp, openAppEnv } from "./_appFixture.mjs";

const env = await openAppEnv();
try {
  const { context, page, st, open } = await openApp(env, {
    kind: "desktop",
    viewport: { width: 1440, height: 900 },
    theme: "light",
  });
  try {
    const waitFrames = () =>
      page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));

    // 1. 首页默认渲染：顶栏五页签、状态胶囊、急停按钮，无旧侧栏与动态背景
    await open("/");
    assert.equal(await page.locator("aside.ob-side, .cyber-background-container").count(), 0, "旧侧栏与动态背景已移除");
    const tabs = await page.locator('nav.m-ftabs[aria-label="主导航"] button').allInnerTexts();
    assert.deepEqual(tabs.map((t) => t.trim()), ["首页", "画板", "材料", "设备", "设置"]);
    assert.equal(await page.locator("nav.m-ftabs [aria-current='page']").innerText(), "首页");
    await page.locator("#nav-hardware-status", { hasText: "雕刻机已连接" }).waitFor({ timeout: 5_000 });
    assert.equal((await page.locator("#nav-estop").innerText()).trim(), "急停");

    // 顶栏不得形成独立层叠上下文（transform / filter / backdrop-filter / z-index）
    const topStyle = await page.locator("header.m-top").evaluate((el) => {
      const cs = getComputedStyle(el);
      return {
        transform: cs.transform,
        filter: cs.filter,
        backdropFilter: cs.backdropFilter,
        zIndex: cs.zIndex,
      };
    });
    assert.equal(topStyle.transform, "none", "顶栏不设 transform");
    assert.equal(topStyle.filter, "none", "顶栏不设 filter");
    assert.equal(topStyle.backdropFilter, "none", "顶栏不设 backdrop-filter");
    assert.equal(topStyle.zIndex, "auto", "顶栏不设 z-index");

    // 2. 首页四卡与「最近刻过」→「全部」进 /?p=works，点一件回填并打开新创作弹层，只出预览绝不直接重发
    for (const tool of ["text", "image", "draw", "gcode"]) {
      await page.locator(`[data-testid="home-make-${tool}"]`).waitFor({ state: "visible" });
    }
    await page.locator('[data-testid="home-recents-all"]').click();
    await page.locator('[data-page="works"]').waitFor();
    assert.equal(await page.evaluate(() => `${location.pathname}${location.search}`), "/?p=works");
    // 刷新停在 /?p=works
    await page.reload({ waitUntil: "domcontentloaded" });
    await page.locator('[data-page="works"]').waitFor();
    assert.equal(await page.evaluate(() => `${location.pathname}${location.search}`), "/?p=works");
    const postsBeforeRecall = st.posts.filter((p) => p.body?.action === "confirm_send").length;
    await page.locator('[data-testid="work-item"]').first().click();
    await page.locator('[data-testid="make-sheet"]').waitFor();
    await page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor();
    assert.equal(
      st.posts.filter((p) => p.body?.action === "confirm_send").length,
      postsBeforeRecall,
      "点历史作品只回填创作弹层出预览，绝不直接重发",
    );
    await page.keyboard.press("Escape");
    await page.locator('[data-testid="make-sheet"]').waitFor({ state: "detached" });

    // 3. 主区独立纵向滚动、PageDown 翻动、后退/前进恢复滚位（并验证新材料页列表/详情/校准刷新与返回）
    await open("/device/laser");
    await page.locator("[data-page=laser]").waitFor();
    await page.setViewportSize({ width: 960, height: 640 });
    await waitFrames();
    // 960 宽窗口下顶栏五个页签与急停全部留在单行视口内且不横向溢出
    const narrow = await page.evaluate(() => {
      const estop = document.getElementById("nav-estop").getBoundingClientRect();
      const top = document.querySelector("header.m-top").getBoundingClientRect();
      return {
        overflowX: document.documentElement.scrollWidth > window.innerWidth,
        estopInside: estop.right <= window.innerWidth + 1 && estop.bottom <= top.bottom + 2,
      };
    });
    assert.equal(narrow.overflowX, false, "960 宽窗口不横向溢出");
    assert.equal(narrow.estopInside, true, "960 宽窗口急停完整留在顶栏内");

    const main = page.locator(".m-main");
    const mainTop = () => main.evaluate((el) => el.scrollTop);
    const rootOverflow = await page.evaluate(() =>
      [document.documentElement, document.body].some((el) => el.scrollHeight > el.clientHeight),
    );
    assert.equal(rootOverflow, false, "桌面下 html/body 不出现纵向溢出");
    await main.evaluate((el) => { el.scrollTop = 180; });
    const savedLaserTop = await mainTop();
    assert.ok(savedLaserTop >= 100, `雕刻机主区可滚动（${savedLaserTop}）`);

    await page.locator("nav.m-ftabs button", { hasText: "材料" }).click();
    await page.locator('[data-testid="materials-page"]').waitFor();
    await waitFrames();
    assert.equal(await mainTop(), 0, "切到新页签应回顶");
    await main.evaluate((el) => { el.scrollTop = 140; });
    const savedMatTop = await mainTop();
    await page.goBack();
    await page.locator("[data-page=laser]").waitFor();
    await waitFrames();
    assert.equal(await mainTop(), savedLaserTop, "后退恢复上一页滚位");
    await page.goForward();
    await page.locator('[data-testid="materials-page"]').waitFor();
    await waitFrames();
    assert.equal(await mainTop(), savedMatTop, "前进恢复材料页滚位");

    // 材料详情刷新仍停在椴木；「让它刻得更准」属于雕刻机页，刷新后仍在本页并带着椴木，再从页内返回入口回到详情
    await page.locator('[data-testid="material-item"][data-material-name="椴木"]').click();
    await page.locator('[data-testid="material-detail-page"]').waitFor();
    await page.reload({ waitUntil: "domcontentloaded" });
    await page.locator('[data-testid="material-detail-page"][data-material-name="椴木"]').waitFor();
    await page.locator('[data-testid="materials-fine-cal-btn"]').click();
    await page.locator('[data-testid="fine-cal-page"]').waitFor();
    await page.reload({ waitUntil: "domcontentloaded" });
    const fixPage = page.locator('[data-testid="fine-cal-page"][data-cal-material="椴木"]');
    await fixPage.waitFor();
    const fixUrl = new URL(page.url());
    assert.equal(fixUrl.pathname, "/device/laser/fix", "刷新后仍停在让它刻得更准");
    assert.equal(fixUrl.searchParams.get("mat"), "椴木", "刷新后地址仍带着椴木");
    await page.waitForFunction(() => {
      const el = document.querySelector('[data-testid="fine-cal-page"][data-cal-material="椴木"]');
      return Boolean(el && el.innerText.includes("椴木"));
    });
    assert.match(await fixPage.innerText(), /椴木/);
    await page.locator('[data-testid="fine-cal-back"]').click();
    await page.locator('[data-testid="material-detail-page"][data-material-name="椴木"]').waitFor();

    // 4. 旧地址重定向（/voice、/camera、/ai、/twin）与多级路由层级返回、刷新驻留
    await open("/ai");
    await page.locator('[data-page="settings-sub"]').waitFor();
    assert.equal(new URL(page.url()).pathname, "/settings/advanced", "/ai 跳转到 /settings/advanced");
    await open("/camera");
    assert.equal(new URL(page.url()).pathname, "/device/camera", "/camera 跳转到 /device/camera");
    await open("/voice");
    assert.equal(new URL(page.url()).pathname, "/device/voice", "/voice 跳转到 /device/voice");
    await open("/device/voice/model");
    assert.equal(new URL(page.url()).pathname, "/device/voice/model", "多级地址 /device/voice/model 正常停留");
    await page.reload({ waitUntil: "domcontentloaded" });
    await page.locator("#nav-estop").waitFor();
    assert.equal(new URL(page.url()).pathname, "/device/voice/model", "刷新停在原多级页");
    // 点击顶部返回按层级回上一层 /device/voice；两栏下第二层不再显示返回设备，点左栏可切回雕刻机
    await page.locator('[data-voice-page="model"]').getByRole("button", { name: "小智", exact: true }).click();
    assert.equal(new URL(page.url()).pathname, "/device/voice", "按层级回上一层 /device/voice");
    assert.equal(await page.locator('[data-voice-page="start"] .m-link-back').count(), 0, "两栏下小智第二层不显示返回设备");
    await page.getByTestId("device-entry-laser").click();
    assert.equal(new URL(page.url()).pathname, "/device/laser", "左栏切回 /device/laser");

    // /twin 跳转到首页并打开立体看看弹层
    await open("/twin");
    await page.locator('[data-testid="twin-sheet"]').waitFor({ timeout: 10_000 });
    assert.equal(new URL(page.url()).pathname, "/", "/twin 跳转到首页并打开立体看看");
    await page.keyboard.press("Escape");
    await page.locator('[data-testid="twin-sheet"]').waitFor({ state: "detached" });

    // 5. 设置页切换外观主题即时生效并跨刷新保留
    await page.locator("nav.m-ftabs button", { hasText: "设置" }).click();
    await page.locator('[data-testid="settings-theme-segmented"]').getByRole("radio", { name: "深色" }).click();
    assert.equal(await page.evaluate(() => document.documentElement.dataset.theme), "dark");
    await page.reload({ waitUntil: "domcontentloaded" });
    await page.locator("#nav-estop").waitFor();
    assert.equal(await page.evaluate(() => document.documentElement.dataset.theme), "dark", "刷新后深色主题保留");

    // 6. 连接弹层内 PickerSelect 下拉浮层的键盘导航、弹窗内不被裁切与 Esc 仅关浮层
    await open("/");
    await page.locator("#nav-hardware-status").click();
    await page.locator("#conn-channel-serial").click();
    const baudSelect = page.locator("#conn-baudrate");
    await baudSelect.waitFor();
    await baudSelect.scrollIntoViewIfNeeded();
    await waitFrames();
    await baudSelect.focus();
    // 机器忙时初始聚焦会晚到：放慢 0 毫秒定时器，用户已按键移动后不得再把焦点抢回当前项
    await page.evaluate(() => {
      const raw = window.setTimeout.bind(window);
      window.setTimeout = (fn, ms, ...args) => raw(fn, ms ? ms : 300, ...args);
      window.__restoreTimeout = () => { window.setTimeout = raw; };
    });
    await page.keyboard.press(" ");
    const baudPicker = page.locator('[data-testid="conn-baudrate-picker"]');
    await baudPicker.waitFor({ timeout: 5_000 });
    const optCount = await baudPicker.locator('[role="option"]').count();
    assert.ok(optCount >= 2, "通信速率下拉至少有两个选项");
    await page.keyboard.press("End");
    const lastFocused = await baudPicker.locator('[role="option"]').last().evaluate((el) => el === document.activeElement);
    assert.equal(lastFocused, true, "End 应聚焦最后一个波特率选项");
    await page.keyboard.press("Home");
    const firstFocused = await baudPicker.locator('[role="option"]').first().evaluate((el) => el === document.activeElement);
    assert.equal(firstFocused, true, "Home 应聚焦第一个波特率选项");
    await page.waitForTimeout(400);
    assert.equal(await baudPicker.locator('[role="option"]').first().evaluate((el) => el === document.activeElement), true, "迟到的初始聚焦不得抢走键盘移动后的焦点");
    await page.evaluate(() => window.__restoreTimeout());
    await page.keyboard.press("Escape");
    await baudPicker.waitFor({ state: "detached", timeout: 5_000 });
    assert.equal(await page.locator("#device-connection-modal").count(), 1, "Esc 关 Picker 不得误关下层连接弹窗");

    assert.deepEqual(st.errors, [], "全程无页面异常");
    console.log("SHELL_CHROME_BROWSER_TEST=PASS");
  } finally {
    await context.close();
  }
} finally {
  await env.close();
}
