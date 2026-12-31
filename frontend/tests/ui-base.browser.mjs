// 新样式地基浏览器测试：深浅 × 电脑/手机四组，验证急停中心与四角在任何弹层上都可点、
// 焦点循环与关闭归还、Sheet 遮罩拖选/忙时不可关/急停收起、Picker 嵌套 Esc、Stepper 直接输入与 Segmented 键盘切换。
// Run: node tests/ui-base.browser.mjs (from frontend/)
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import path from "node:path";
import { openTestEnv } from "./_harness.mjs";

const ANDROID_UA =
  "Mozilla/5.0 (Linux; Android 15; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";

const shotDir = process.env.MOSS_BASE_SHOT_DIR || "";
if (shotDir) mkdirSync(shotDir, { recursive: true });

const MATRIX = [
  { name: "desk-light", theme: "light", phone: false, viewport: { width: 1440, height: 900 } },
  { name: "desk-dark", theme: "dark", phone: false, viewport: { width: 1440, height: 900 } },
  { name: "phone-light", theme: "light", phone: true, viewport: { width: 390, height: 844 } },
  { name: "phone-dark", theme: "dark", phone: true, viewport: { width: 390, height: 844 } },
];

/** 检查最上层唯一急停的中心与四角（内缩 6px）全部直接可点，且不与弹层本体重叠。 */
async function inspectEstopAndOverlay(page, overlaySelector) {
  return page.evaluate(({ selector }) => {
    const INSET = 6;
    const hitPoints = (el) => {
      const r = el.getBoundingClientRect();
      if (!r.width || !r.height) return { ok: false, points: [] };
      const pts = [
        [r.left + r.width / 2, r.top + r.height / 2],
        [r.left + INSET, r.top + INSET],
        [r.right - INSET, r.top + INSET],
        [r.left + INSET, r.bottom - INSET],
        [r.right - INSET, r.bottom - INSET],
      ];
      const results = pts.map(([x, y]) => {
        const inside = x > 0 && y > 0 && x < innerWidth && y < innerHeight;
        const top = inside ? document.elementFromPoint(x, y) : null;
        return Boolean(top && el.contains(top));
      });
      return { ok: results.every(Boolean), results, rect: { left: r.left, top: r.top, right: r.right, bottom: r.bottom, width: r.width, height: r.height } };
    };

    const candidates = [...document.querySelectorAll("#nav-estop, #app-dialog-estop")];
    const reachable = candidates
      .map((el) => ({ id: el.id, ...hitPoints(el) }))
      .filter((item) => item.ok);

    const boxEl = document.querySelector(selector);
    const boxRect = boxEl ? boxEl.getBoundingClientRect() : null;
    const estopRect = reachable[0]?.rect || null;
    const overlap = Boolean(
      boxRect && estopRect
      && boxRect.left < estopRect.right
      && boxRect.right > estopRect.left
      && boxRect.top < estopRect.bottom
      && boxRect.bottom > estopRect.top,
    );
    const inside = Boolean(
      boxRect
      && boxRect.left >= -1
      && boxRect.right <= innerWidth + 1
      && boxRect.top >= -1
      && boxRect.bottom <= innerHeight + 1,
    );
    return {
      reachableIds: reachable.map((r) => r.id),
      estopRect,
      overlap,
      inside,
      overflowX: document.documentElement.scrollWidth - innerWidth,
    };
  }, { selector: overlaySelector });
}

/** 等待应用内确认框中的指定元素成为当前焦点。 */
async function waitDialogFocus(page, selector) {
  await page.waitForFunction((sel) => {
    const el = document.querySelector(`[data-testid="app-dialog"] ${sel}`);
    return Boolean(el && document.activeElement === el);
  }, selector);
}

/** 验证 Tab 与 Shift+Tab 焦点循环始终留在弹层容器内部。 */
async function assertFocusTrap(page, overlaySelector, label) {
  await page.waitForFunction((sel) => {
    const el = document.querySelector(sel);
    return Boolean(el && el.contains(document.activeElement));
  }, overlaySelector);
  const insideInitially = await page.evaluate((sel) => {
    const el = document.querySelector(sel);
    return Boolean(el && el.contains(document.activeElement));
  }, overlaySelector);
  assert.equal(insideInitially, true, `${label}：打开后焦点应进入弹层内`);

  // 正向 Tab 若干次，焦点必须一直留在弹层内
  for (let i = 0; i < 8; i += 1) {
    await page.keyboard.press("Tab");
    const stillInside = await page.evaluate((sel) => {
      const el = document.querySelector(sel);
      return Boolean(el && el.contains(document.activeElement));
    }, overlaySelector);
    assert.equal(stillInside, true, `${label}：第 ${i + 1} 次 Tab 不得跑出弹层`);
  }

  // 反向 Shift+Tab 若干次，焦点同样必须留在弹层内
  for (let i = 0; i < 6; i += 1) {
    await page.keyboard.press("Shift+Tab");
    const stillInside = await page.evaluate((sel) => {
      const el = document.querySelector(sel);
      return Boolean(el && el.contains(document.activeElement));
    }, overlaySelector);
    assert.equal(stillInside, true, `${label}：第 ${i + 1} 次 Shift+Tab 不得跑出弹层`);
  }
}

async function openGalleryContext(env, cfg) {
  const context = await env.newContext({
    viewport: cfg.viewport,
    locale: "zh-CN",
    colorScheme: cfg.theme,
    reducedMotion: "reduce",
    ...(cfg.phone ? { userAgent: ANDROID_UA, isMobile: true, hasTouch: true } : {}),
  });
  await context.addInitScript((theme) => {
    localStorage.setItem("moss_theme", theme);
  }, cfg.theme);
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (err) => errors.push(err.message));
  await page.goto(new URL("src/ui/gallery/index.html", env.local).href, { waitUntil: "domcontentloaded" });
  await page.locator('[data-testid="ui-gallery"]').waitFor({ timeout: 15_000 });
  await page.waitForTimeout(150);
  return { context, page, errors };
}

const env = await openTestEnv({
  launchOptions: { args: ["--disable-3d-apis"] },
});

try {
  // 1. 四组矩阵：深浅 × 电脑/手机，验证样式主题、急停中心与四角可达、三类弹层焦点循环与归还
  for (const cfg of MATRIX) {
    const { context, page, errors } = await openGalleryContext(env, cfg);
    try {
      const state = await page.evaluate(() => ({
        theme: document.documentElement.dataset.theme,
        isPhone: document.documentElement.classList.contains("is-phone"),
        overflowX: document.documentElement.scrollWidth - innerWidth,
        estopStyle: (() => {
          const el = document.getElementById("nav-estop");
          const cs = getComputedStyle(el);
          const r = el.getBoundingClientRect();
          return { userSelect: cs.userSelect, touchAction: cs.touchAction, height: r.height, width: r.width };
        })(),
      }));
      assert.equal(state.theme, cfg.theme, `${cfg.name}：主题应匹配`);
      assert.equal(state.isPhone, cfg.phone, `${cfg.name}：手机类名应匹配`);
      assert.ok(state.overflowX <= 1, `${cfg.name}：不得横向溢出 (${state.overflowX})`);
      assert.equal(state.estopStyle.userSelect, "none", `${cfg.name}：急停禁选字`);
      assert.equal(state.estopStyle.touchAction, "none", `${cfg.name}：急停禁手势`);
      if (cfg.phone) {
        assert.ok(state.estopStyle.height >= 44, `${cfg.name}：手机急停高度须 ≥44 (${state.estopStyle.height})`);
      }

      if (shotDir) {
        await page.screenshot({ path: path.join(shotDir, `gallery-${cfg.name}.png`), fullPage: false, animations: "disabled" });
        // 向下滚到输入框与状态区再留一张，完整检视全部控件
        await page.locator(".m-gal-scroll").evaluate((el) => { el.scrollTop = 760; });
        await page.waitForTimeout(80);
        await page.screenshot({ path: path.join(shotDir, `gallery-${cfg.name}-mid.png`), fullPage: false, animations: "disabled" });
        await page.locator(".m-gal-scroll").evaluate((el) => { el.scrollTop = 0; });
        await page.waitForTimeout(80);
      }

      // 弹层 1：Sheet（面板）
      const sheetBtn = page.locator('[data-testid="open-sheet-btn"]');
      await sheetBtn.focus();
      await sheetBtn.click();
      await page.locator('[data-testid="gallery-sheet"]').waitFor({ state: "visible" });
      await page.waitForTimeout(150);
      const headerCloseBtns = await page.locator('[data-testid="gallery-sheet"] .m-sb button').count();
      assert.equal(headerCloseBtns, 1, `${cfg.name} Sheet：默认顶栏只保留右上角 1 个关闭入口`);
      const sheetCheck = await inspectEstopAndOverlay(page, '[data-testid="gallery-sheet"]');
      assert.equal(sheetCheck.reachableIds.length, 1, `${cfg.name} Sheet：最上层有且仅有一个中心+四角可点的急停 (${JSON.stringify(sheetCheck.reachableIds)})`);
      assert.equal(sheetCheck.overlap, false, `${cfg.name} Sheet：面板不得压着急停`);
      assert.equal(sheetCheck.inside, true, `${cfg.name} Sheet：面板完整留在视口内`);
      if (shotDir) {
        await page.screenshot({ path: path.join(shotDir, `sheet-${cfg.name}.png`), animations: "disabled" });
      }
      await assertFocusTrap(page, '[data-testid="gallery-sheet"]', `${cfg.name} Sheet`);

      // Sheet 内打开嵌套 Picker：Esc 先关 Picker，不关 Sheet
      await page.locator('[data-testid="sheet-open-picker-btn"]').click();
      await page.locator('[data-testid="nested-picker"]').waitFor({ state: "visible" });
      await page.waitForTimeout(120);
      const nestedCheck = await inspectEstopAndOverlay(page, '[data-testid="nested-picker"]');
      assert.equal(nestedCheck.reachableIds.length, 1, `${cfg.name} 嵌套 Picker：急停中心与四角全部可点`);
      assert.equal(nestedCheck.overlap, false, `${cfg.name} 嵌套 Picker：不得压着急停`);
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="nested-picker"]').waitFor({ state: "detached" });
      assert.equal(await page.locator('[data-testid="gallery-sheet"]').count(), 1, `${cfg.name}：Esc 关闭嵌套 Picker 时不得关闭下层 Sheet`);

      // 再按 Esc 关闭 Sheet，焦点应归还触发按钮
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="gallery-sheet"]').waitFor({ state: "detached" });
      const sheetFocusRestored = await page.evaluate(() => document.activeElement?.getAttribute("data-testid") === "open-sheet-btn");
      assert.equal(sheetFocusRestored, true, `${cfg.name} Sheet：关闭后焦点应归还触发按钮`);

      // 弹层 2：AppDialog（带清单、警告条、勾选锁）
      const dlgBtn = page.locator('[data-testid="open-dialog-btn"]');
      await dlgBtn.focus();
      await dlgBtn.click();
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
      await page.waitForTimeout(150);
      const dlgCheck = await inspectEstopAndOverlay(page, '[data-testid="app-dialog"]');
      assert.equal(dlgCheck.reachableIds.length, 1, `${cfg.name} AppDialog：急停中心与四角全部可点`);
      assert.equal(dlgCheck.overlap, false, `${cfg.name} AppDialog：确认框不得压着急停`);
      assert.equal(dlgCheck.inside, true, `${cfg.name} AppDialog：确认框完整留在视口内`);
      if (shotDir) {
        await page.screenshot({ path: path.join(shotDir, `dialog-${cfg.name}.png`), animations: "disabled" });
      }
      await assertFocusTrap(page, '[data-testid="app-dialog"]', `${cfg.name} AppDialog`);
      assert.equal(await page.locator('[data-dialog-action="confirm"]').isDisabled(), true, `${cfg.name} AppDialog：未勾选前确认按钮须禁用`);
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "detached" });
      const dlgFocusRestored = await page.evaluate(() => document.activeElement?.getAttribute("data-testid") === "open-dialog-btn");
      assert.equal(dlgFocusRestored, true, `${cfg.name} AppDialog：关闭后焦点应归还触发按钮`);

      // 弹层 3：Picker（挑选浮层）
      const pickBtn = page.locator('[data-testid="open-picker-btn"]');
      await pickBtn.focus();
      await pickBtn.click();
      await page.locator('[data-testid="gallery-picker"]').waitFor({ state: "visible" });
      await page.waitForTimeout(120);
      const pickCheck = await inspectEstopAndOverlay(page, '[data-testid="gallery-picker"]');
      assert.equal(pickCheck.reachableIds.length, 1, `${cfg.name} Picker：急停中心与四角全部可点`);
      assert.equal(pickCheck.overlap, false, `${cfg.name} Picker：浮层不得压着急停`);
      assert.equal(pickCheck.inside, true, `${cfg.name} Picker：浮层完整留在视口内`);
      if (shotDir) {
        await page.screenshot({ path: path.join(shotDir, `picker-${cfg.name}.png`), animations: "disabled" });
      }
      await assertFocusTrap(page, '[data-testid="gallery-picker"]', `${cfg.name} Picker`);
      await page.keyboard.press("Escape");
      await page.locator('[data-testid="gallery-picker"]').waitFor({ state: "detached" });
      const pickFocusRestored = await page.evaluate(() => document.activeElement?.getAttribute("data-testid") === "open-picker-btn");
      assert.equal(pickFocusRestored, true, `${cfg.name} Picker：关闭后焦点应归还触发按钮`);

      assert.deepEqual(errors, [], `${cfg.name}：页面无运行时异常`);
    } finally {
      await context.close();
    }
  }

  // 2. 交互行为专项测试（桌面端）：拖选防误关、忙时不可关、急停收起 vs 保留、勾选确认、步进直输、分段键盘
  {
    const { context, page, errors } = await openGalleryContext(env, MATRIX[0]);
    try {
      // 2a. Sheet 遮罩拖选不误关，点击遮罩正常关
      await page.locator('[data-testid="open-sheet-btn"]').click();
      await page.locator('[data-testid="gallery-sheet"]').waitFor({ state: "visible" });
      const sheetBox = await page.locator('[data-testid="gallery-sheet"]').boundingBox();
      await page.mouse.move(10, 200);
      await page.mouse.down();
      await page.mouse.move(sheetBox.x + 40, sheetBox.y + 40);
      await page.mouse.up();
      await page.waitForTimeout(80);
      assert.equal(await page.locator('[data-testid="gallery-sheet"]').count(), 1, "从遮罩拖进面板再松手不得误关");
      await page.mouse.move(10, 200);
      await page.mouse.down();
      await page.mouse.up();
      await page.locator('[data-testid="gallery-sheet"]').waitFor({ state: "detached" });

      // 2b. Sheet 忙时不可关（Esc 和点遮罩均拦下）
      await page.getByRole("switch", { name: "面板忙时不可关" }).click();
      await page.locator('[data-testid="open-sheet-btn"]').click();
      await page.locator('[data-testid="gallery-sheet"]').waitFor({ state: "visible" });
      await page.keyboard.press("Escape");
      await page.mouse.click(10, 200);
      await page.waitForTimeout(80);
      assert.equal(await page.locator('[data-testid="gallery-sheet"]').count(), 1, "忙时按 Esc 和点遮罩都不能关闭 Sheet");
      // 急停仍可点击且不关闭非 abandonOnEstop 面板，填表内容保留
      await page.locator('[data-testid="sheet-input"]').fill("保留的草稿");
      await page.locator("#nav-estop, #app-dialog-estop").last().click();
      await page.waitForTimeout(80);
      assert.equal(await page.locator('[data-testid="gallery-estop-count"]').innerText(), "1");
      assert.equal(await page.locator('[data-testid="sheet-input"]').inputValue(), "保留的草稿", "未设 abandonOnEstop 时急停后保留输入");

      // 解除忙状态后关闭，改开 abandonOnEstop 再测按急停自动收起
      await page.reload({ waitUntil: "domcontentloaded" });
      await page.locator('[data-testid="ui-gallery"]').waitFor();
      await page.locator('[data-testid="toggle-abandon-estop"]').click();
      await page.locator('[data-testid="open-sheet-btn"]').click();
      await page.locator('[data-testid="gallery-sheet"]').waitFor({ state: "visible" });
      await page.locator("#nav-estop, #app-dialog-estop").last().click();
      await page.locator('[data-testid="gallery-sheet"]').waitFor({ state: "detached" });
      assert.equal(await page.locator('[data-testid="gallery-estop-count"]').innerText(), "1");

      // 2c. AppDialog 勾选解锁与确认：拆成两个确定的焦点回车场景
      // 场景 1：等“取消”获得焦点后按回车，弹窗关闭且没有确认
      await page.locator('[data-testid="open-dialog-btn"]').click();
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
      await waitDialogFocus(page, '[data-dialog-action="cancel"]');
      assert.equal(await page.locator('[data-dialog-action="confirm"]').isDisabled(), true);
      await page.keyboard.press("Enter");
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "detached" });
      assert.doesNotMatch(
        await page.locator('[data-testid="gallery-outcome"]').innerText(),
        /已确认开刻/,
        "焦点在取消键时按回车不得确认开刻",
      );

      // 场景 2：重新打开，等“取消”获得焦点后再把焦点移到勾选框按回车，弹窗仍在且确认按钮仍禁用
      await page.locator('[data-testid="open-dialog-btn"]').click();
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
      await waitDialogFocus(page, '[data-dialog-action="cancel"]');
      await page.locator('[data-testid="app-dialog-check"]').focus();
      await waitDialogFocus(page, '[data-testid="app-dialog-check"]');
      await page.keyboard.press("Enter");
      assert.equal(await page.locator('[data-testid="app-dialog"]').count(), 1, "未勾选时在勾选框上按回车不得关闭弹窗");
      assert.equal(await page.locator('[data-dialog-action="confirm"]').isDisabled(), true, "未勾选时在勾选框上按回车确认按钮仍须禁用");
      assert.doesNotMatch(
        await page.locator('[data-testid="gallery-outcome"]').innerText(),
        /已确认开刻/,
        "未勾选时在勾选框上按回车不得确认开刻",
      );
      await page.locator('[data-testid="app-dialog-check"]').check();
      assert.equal(await page.locator('[data-dialog-action="confirm"]').isDisabled(), false);
      await page.locator('[data-dialog-action="confirm"]').click();
      await page.locator('[data-testid="app-dialog"]').waitFor({ state: "detached" });
      assert.match(await page.locator('[data-testid="gallery-outcome"]').innerText(), /已确认开刻/);

      // 2d. Stepper 点击数字直接输入并夹紧到上限 30
      const stepperVal = page.locator('[data-testid="gallery-stepper"] .m-stepper-val');
      await stepperVal.click();
      const stepperInput = page.locator('[data-testid="gallery-stepper"] .m-stepper-input');
      await stepperInput.fill("99");
      await stepperInput.press("Enter");
      assert.equal(await stepperVal.innerText(), "30 mm", "超上限输入应夹紧为 30 mm");

      // 2e. Segmented 键盘左右键切换并跳过禁用项
      const firstRadio = page.locator('[data-testid="gallery-segmented"] [role="radio"]').first();
      await firstRadio.focus();
      await page.keyboard.press("ArrowRight");
      assert.equal(await page.locator('[data-testid="gallery-segmented"] [aria-checked="true"]').innerText(), "涂满实心");
      await page.keyboard.press("ArrowRight");
      assert.equal(await page.locator('[data-testid="gallery-segmented"] [aria-checked="true"]').innerText(), "先雕后切", "应跳过禁用项");

      assert.deepEqual(errors, []);
    } finally {
      await context.close();
    }
  }

  console.log("UI_BASE_BROWSER_TEST=PASS");
} finally {
  await env.close();
}
