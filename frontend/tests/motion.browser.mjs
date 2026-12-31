// 动效回归与验收浏览器测试（v6 第一段）：
// 1. 步进器长按加速、防误触（手机滑屏不改值）、宽字体（Verdana Bold）留白 >=10px、手机 360/390 不溢出、输入同宽；
// 2. 分段选择器与电脑顶栏五页签选中块滑动（首次直达、切换精确重合、多行/禁用/动态/无选中隐藏，手机底栏不加）；
// 3. 弹层收起视觉影子（真弹层立刻卸载、影子穿透不可点/不可读/去 id/data-*/name/保滚位/0.6s 消失、同刻替换无影、
//    影子存在时急停可按且只发一次并立刻清影、密钥总管与密码框无影、空画布用静态底色不闪黑）；
// 4. 减少动态效果全部关闭；
// 5. RunJob 数字滚动（百分比往上、剩余时间往下、真实文字始终纯净、位数变化与过期/未知状态绝不滚出假进度）。
// Run: node tests/motion.browser.mjs (from frontend/)
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import path from "node:path";
import { openTestEnv, registerFixtureMount } from "./_harness.mjs";
import { openApp, openAppEnv } from "./_appFixture.mjs";

const ANDROID_UA =
  "Mozilla/5.0 (Linux; Android 15; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";

const SHOT_DIR = process.env.MOSS_MOTION_SHOT_DIR || "";
if (SHOT_DIR) mkdirSync(SHOT_DIR, { recursive: true });

async function saveShot(page, name, locator = null) {
  if (!SHOT_DIR) return;
  const out = path.join(SHOT_DIR, name);
  if (locator) {
    await locator.screenshot({ path: out });
  } else {
    await page.screenshot({ path: out });
  }
}

async function mountPlayground(page, { theme = "light", phone = false, reducedMotion = false } = {}) {
  await registerFixtureMount(page, async ({ React, createRoot, rootEl }, opts) => {
    const { useState } = React;
    const {
      Button,
      Field,
      Group,
      RollingNumber,
      Row,
      Segmented,
      Sheet,
      Stepper,
    } = await import("/src/ui/index.js");
    const { AppDialogHost } = await import("/src/ui/AppDialog.jsx");
    const { showConfirm } = await import("/src/ui/appDialog.js");

    document.documentElement.dataset.theme = opts.theme;
    document.documentElement.classList.toggle("is-phone", Boolean(opts.phone));
    document.documentElement.classList.toggle("is-handset", Boolean(opts.phone));

    function Playground() {
      const [speed, setSpeed] = useState(1900);
      const [power, setPower] = useState(42);
      const [thick, setThick] = useState(3);
      const [interval, setIntervalMm] = useState(0.1);
      const [passes, setPasses] = useState(1);

      const [seg, setSeg] = useState("a");
      const [multiSeg, setMultiSeg] = useState("m1");
      const [dynOpts, setDynOpts] = useState([
        { value: "d1", label: "描边" },
        { value: "d2", label: "填实" },
        { value: "d3", label: "先雕后切", disabled: true },
      ]);
      const [dynVal, setDynVal] = useState("d1");

      const [sheetOpen, setSheetOpen] = useState(false);
      const [sheetBOpen, setSheetBOpen] = useState(false);
      const [pwdSheetOpen, setPwdSheetOpen] = useState(false);
      const [pwdVal, setPwdVal] = useState("sk-live-super-secret");
      const [canvasSheetOpen, setCanvasSheetOpen] = useState(false);
      const [rollText, setRollText] = useState("37%");
      const [rollAnimate, setRollAnimate] = useState(true);
      const [behindClicks, setBehindClicks] = useState(0);

      return React.createElement(
        "div",
        { className: "m-ui", style: { padding: opts.phone ? "16px" : "24px", maxWidth: "760px", margin: "0 auto" } },
        React.createElement(
          "div",
          { "data-testid": "stepper-card" },
          React.createElement(
            Group,
            { label: "步进器实测" },
            React.createElement(Row, {
              title: "速度",
              trailing: React.createElement(Stepper, {
                label: "速度",
                value: speed,
                onChange: setSpeed,
                min: 100,
                max: 6000,
                step: 50,
                unit: "mm/min",
                "data-testid": "stp-speed",
              }),
            }),
            React.createElement(Row, {
              title: "功率",
              trailing: React.createElement(Stepper, {
                label: "功率",
                value: power,
                onChange: setPower,
                min: 1,
                max: 100,
                step: 1,
                formatValue: (v) => `${v}%`,
                "data-testid": "stp-power",
              }),
            }),
            React.createElement(Row, {
              title: "厚度",
              trailing: React.createElement(Stepper, {
                label: "厚度",
                value: thick,
                onChange: setThick,
                min: 0.1,
                max: 30,
                step: 0.5,
                unit: "mm",
                "data-testid": "stp-thick",
              }),
            }),
            React.createElement(Row, {
              title: "线距",
              trailing: React.createElement(Stepper, {
                label: "线距",
                value: interval,
                onChange: setIntervalMm,
                min: 0.02,
                max: 1,
                step: 0.01,
                unit: "mm",
                "data-testid": "stp-interval",
              }),
            }),
            React.createElement(Row, {
              title: "遍数",
              trailing: React.createElement(Stepper, {
                label: "遍数",
                value: passes,
                onChange: setPasses,
                min: 1,
                max: 5,
                step: 1,
                unit: "遍",
                "data-testid": "stp-passes",
              }),
            }),
          ),
        ),

        React.createElement(
          "div",
          { "data-testid": "sliding-card", style: { marginTop: "18px", display: "flex", flexDirection: "column", gap: "12px" } },
          React.createElement(Segmented, {
            label: "常规分段",
            value: seg,
            onChange: setSeg,
            options: [
              { value: "a", label: "首页" },
              { value: "b", label: "很长的选项名" },
              { value: "c", label: "设置" },
            ],
            "data-testid": "seg-normal",
          }),
          React.createElement(Segmented, {
            label: "多行分段",
            value: multiSeg,
            onChange: setMultiSeg,
            style: { flexWrap: "wrap", width: "220px" },
            options: [
              { value: "m1", label: "第一行左" },
              { value: "m2", label: "第一行右" },
              { value: "m3", label: "第二行左" },
              { value: "m4", label: "第二行右" },
            ],
            "data-testid": "seg-multi",
          }),
          React.createElement(Segmented, {
            label: "动态与禁用分段",
            value: dynVal,
            onChange: setDynVal,
            options: dynOpts,
            "data-testid": "seg-dynamic",
          }),
          React.createElement(
            "div",
            { style: { display: "flex", gap: "8px", flexWrap: "wrap" } },
            React.createElement(Button, {
              size: "sm",
              "data-testid": "btn-seg-clear",
              onClick: () => setSeg("none-match"),
            }, "清空选中"),
            React.createElement(Button, {
              size: "sm",
              "data-testid": "btn-seg-add",
              onClick: () => setDynOpts((prev) => [{ value: "d0", label: "新增前缀" }, ...prev]),
            }, "前置新增选项"),
          ),
        ),

        React.createElement(
          "div",
          { style: { marginTop: "18px", display: "flex", gap: "8px", flexWrap: "wrap", alignItems: "center" } },
          React.createElement(Button, { "data-testid": "btn-open-sheet", onClick: () => setSheetOpen(true) }, "打开普通弹层"),
          React.createElement(Button, { "data-testid": "btn-open-pwd-sheet", onClick: () => setPwdSheetOpen(true) }, "打开密码弹层"),
          React.createElement(Button, { "data-testid": "btn-open-canvas-sheet", onClick: () => setCanvasSheetOpen(true) }, "打开画布弹层"),
          React.createElement(Button, {
            "data-testid": "btn-open-appdialog",
            onClick: () => void showConfirm("确认这一步？", { title: "测试对话框" }),
          }, "打开确认框"),
          React.createElement(Button, {
            "data-testid": "btn-behind",
            onClick: () => setBehindClicks((c) => c + 1),
          }, `背后按钮 ${behindClicks}`),
        ),

        React.createElement(
          "div",
          { style: { marginTop: "18px", display: "flex", gap: "12px", alignItems: "center" } },
          React.createElement(RollingNumber, {
            as: "b",
            "data-testid": "roll-sample",
            text: rollText,
            direction: "up",
            animate: rollAnimate,
          }),
          React.createElement(Button, { size: "sm", "data-testid": "btn-roll-next", onClick: () => setRollText("38%") }, "38%"),
          React.createElement(Button, { size: "sm", "data-testid": "btn-roll-digit", onClick: () => setRollText("100%") }, "100%"),
          React.createElement(Button, {
            size: "sm",
            "data-testid": "btn-roll-stale",
            onClick: () => { setRollAnimate(false); setRollText("进度未知"); },
          }, "过期"),
        ),

        // 填充足够纵向高度，方便测手机从步进器按钮起手滑动页面
        React.createElement("div", { style: { height: "900px" }, "aria-hidden": "true" }),

        sheetOpen
          ? React.createElement(
            Sheet,
            {
              open: true,
              title: "普通可滚动弹层",
              size: "sm",
              id: "test-normal-sheet",
              "data-testid": "normal-sheet",
              onClose: () => setSheetOpen(false),
              footer: React.createElement(
                React.Fragment,
                null,
                React.createElement(Button, {
                  "data-testid": "btn-swap-sheet",
                  onClick: () => { setSheetOpen(false); setSheetBOpen(true); },
                }, "同刻换弹层"),
                React.createElement(Button, {
                  variant: "pri",
                  "data-testid": "btn-close-sheet",
                  onClick: () => setSheetOpen(false),
                }, "关闭"),
              ),
            },
            React.createElement(
              "div",
              { style: { display: "flex", flexDirection: "column", gap: "12px" } },
              Array.from({ length: 18 }, (_, i) =>
                React.createElement("div", {
                  key: i,
                  id: `sheet-row-${i}`,
                  "data-row-idx": String(i),
                  style: { padding: "14px 12px", background: "var(--m-surface)", borderRadius: "var(--m-r-in)" },
                }, `第 ${i + 1} 行参数内容`),
              ),
            ),
          )
          : null,

        sheetBOpen
          ? React.createElement(
            Sheet,
            {
              open: true,
              title: "替换后的弹层 B",
              size: "sm",
              "data-testid": "sheet-b",
              onClose: () => setSheetBOpen(false),
            },
            React.createElement("p", null, "这是同一刻切过来的新弹层"),
          )
          : null,

        pwdSheetOpen
          ? React.createElement(
            Sheet,
            {
              open: true,
              title: "含密码输入弹层",
              size: "sm",
              "data-testid": "pwd-sheet",
              onClose: () => setPwdSheetOpen(false),
            },
            React.createElement(Field, {
              type: "password",
              label: "访问密钥",
              value: pwdVal,
              onChange: setPwdVal,
              "data-testid": "pwd-field",
            }),
          )
          : null,

        canvasSheetOpen
          ? React.createElement(
            Sheet,
            {
              open: true,
              title: "含空画布弹层",
              size: "sm",
              "data-testid": "canvas-sheet",
              onClose: () => setCanvasSheetOpen(false),
            },
            React.createElement("canvas", {
              width: 240,
              height: 120,
              style: { width: "240px", height: "120px", display: "block" },
              "data-testid": "empty-canvas",
            }),
          )
          : null,

        React.createElement(AppDialogHost),
      );
    }

    createRoot(rootEl).render(React.createElement(Playground));
  }, { theme, phone, reducedMotion });
}

/** 测量步进器文本到两侧分隔线内边缘的精确间隙（px）。 */
async function measureStepperGaps(page, testId) {
  return page.locator(`[data-testid="${testId}"]`).evaluate((root) => {
    const val = root.querySelector(".m-stepper-val");
    const cs = getComputedStyle(val);
    const valRect = val.getBoundingClientRect();
    const borderL = parseFloat(cs.borderLeftWidth) || 0;
    const borderR = parseFloat(cs.borderRightWidth) || 0;
    const range = document.createRange();
    range.selectNodeContents(val);
    const textRect = range.getBoundingClientRect();
    const btns = root.querySelectorAll(".m-stepper-btn");
    const r0 = btns[0].getBoundingClientRect();
    const r1 = btns[1].getBoundingClientRect();
    return {
      text: val.textContent,
      paddingLeft: parseFloat(cs.paddingLeft),
      paddingRight: parseFloat(cs.paddingRight),
      leftGap: textRect.left - (valRect.left + borderL),
      rightGap: valRect.right - borderR - textRect.right,
      textHeight: textRect.height,
      valWidth: valRect.width,
      minusCenterX: r0.left + r0.width / 2,
      plusCenterX: r1.left + r1.width / 2,
    };
  });
}

/** 检查滑块与当前选中按钮的几何重合误差。 */
/** 弹簧会冲过头再回来，经过目标的一瞬间不算到位：连续 4 帧不动且重合才算。 */
const waitIndicatorSettled = (page, container, active) => page.evaluate(([c, a]) => new Promise((resolve, reject) => {
  const started = performance.now();
  let still = 0;
  const tick = () => {
    const root = document.querySelector(c);
    const ind = root?.querySelector(".m-slide-ind")?.getBoundingClientRect();
    const act = root?.querySelector(a)?.getBoundingClientRect();
    still = ind && act && Math.abs(ind.left - act.left) < 0.1 && Math.abs(ind.width - act.width) < 0.1 ? still + 1 : 0;
    if (still >= 4) return resolve();
    if (performance.now() - started > 3000) return reject(new Error(`${c} 选中块 3 秒内没有停稳`));
    return requestAnimationFrame(tick);
  };
  tick();
}), [container, active]);

async function measureIndicatorDelta(page, containerSel, activeSel) {
  return page.evaluate(({ cSel, aSel }) => {
    const container = document.querySelector(cSel);
    const ind = container?.querySelector(".m-slide-ind");
    const active = container?.querySelector(aSel);
    if (!container || !ind || !active) return null;
    const ir = ind.getBoundingClientRect();
    const ar = active.getBoundingClientRect();
    const cs = getComputedStyle(ind);
    return {
      ready: container.getAttribute("data-sliding-ready") === "true",
      opacity: cs.opacity,
      visibility: cs.visibility,
      dx: Math.abs(ir.left - ar.left),
      dy: Math.abs(ir.top - ar.top),
      dw: Math.abs(ir.width - ar.width),
      dh: Math.abs(ir.height - ar.height),
    };
  }, { cSel: containerSel, aSel: activeSel });
}

const env = await openTestEnv({ launchOptions: { args: ["--disable-3d-apis"] } });
const appEnv = await openAppEnv();

try {
  // ========================================================================
  // 1. 步进器：留白 >= 10px（含 Verdana 加粗宽字体）、长按加速不晃动、输入同宽、手机 390/360 不溢出与滑屏不改值
  // ========================================================================
  {
    const ctx = await env.newContext({ viewport: { width: 1280, height: 900 }, locale: "zh-CN", colorScheme: "light" });
    const page = await ctx.newPage();
    const errors = [];
    page.on("pageerror", (e) => errors.push(e.message));
    await mountPlayground(page, { theme: "light", phone: false });
    await page.goto(env.fixtureUrl, { waitUntil: "domcontentloaded" });
    await page.locator('[data-testid="stp-speed"]').waitFor();
    await page.evaluate(() => document.fonts.ready);

    // 1a. 默认字体留白与不换行
    for (const id of ["stp-speed", "stp-power", "stp-thick", "stp-interval", "stp-passes"]) {
      const m = await measureStepperGaps(page, id);
      assert.ok(m.paddingLeft >= 12 && m.paddingRight >= 12, `${id} 左右内边距须 >=12px (${JSON.stringify(m)})`);
      assert.ok(m.leftGap >= 10 && m.rightGap >= 10, `${id} 文字两侧到分隔线须 >=10px (${JSON.stringify(m)})`);
      assert.ok(m.textHeight <= 28, `${id} 数字不得换行 (${m.textHeight})`);
    }
    await saveShot(page, "stepper-desk-light.png", page.locator('[data-testid="stepper-card"]'));

    // 1b. 单击加一格 + 长按加速 + 按钮位置不晃动 + 松手不多加
    const speedVal = page.locator('[data-testid="stp-speed"] .m-stepper-val');
    const speedPlus = page.locator('[data-testid="stp-speed"] .m-stepper-btn').nth(1);
    const beforeMetrics = await measureStepperGaps(page, "stp-speed");
    await speedPlus.click();
    assert.equal(await speedVal.innerText(), "1950 mm/min", "单击精确加一格");

    const plusBox = await speedPlus.boundingBox();
    await page.mouse.move(plusBox.x + plusBox.width / 2, plusBox.y + plusBox.height / 2);
    await page.mouse.down();
    await page.waitForFunction(() => {
      const txt = document.querySelector('[data-testid="stp-speed"] .m-stepper-val')?.textContent || "";
      return Number.parseInt(txt, 10) >= 2200;
    }, null, { timeout: 3000 });
    const duringMetrics = await measureStepperGaps(page, "stp-speed");
    await page.mouse.up();
    const afterUpText = await speedVal.innerText();
    await page.waitForTimeout(80);
    const afterMetrics = await measureStepperGaps(page, "stp-speed");
    assert.equal(await speedVal.innerText(), afterUpText, "长按松手后的 click 不得多加一格");
    assert.ok(
      Math.abs(duringMetrics.valWidth - beforeMetrics.valWidth) < 0.5
      && Math.abs(duringMetrics.minusCenterX - beforeMetrics.minusCenterX) < 0.5
      && Math.abs(duringMetrics.plusCenterX - beforeMetrics.plusCenterX) < 0.5
      && Math.abs(afterMetrics.plusCenterX - beforeMetrics.plusCenterX) < 0.5,
      `长按期间加减按钮不得左右晃动 (before=${JSON.stringify(beforeMetrics)}, during=${JSON.stringify(duringMetrics)})`,
    );

    // 位数变化（1% -> 100%）时功率步进器宽度和按钮位置同样完全不晃动
    const powerBefore = await measureStepperGaps(page, "stp-power");
    await page.locator('[data-testid="stp-power"] .m-stepper-val').click();
    await page.locator('[data-testid="stp-power"] .m-stepper-input').fill("1");
    await page.locator('[data-testid="stp-power"] .m-stepper-input').press("Enter");
    const powerOne = await measureStepperGaps(page, "stp-power");
    await page.locator('[data-testid="stp-power"] .m-stepper-val').click();
    await page.locator('[data-testid="stp-power"] .m-stepper-input').fill("100");
    await page.locator('[data-testid="stp-power"] .m-stepper-input').press("Enter");
    const powerHundred = await measureStepperGaps(page, "stp-power");
    assert.ok(
      Math.abs(powerOne.valWidth - powerBefore.valWidth) < 0.5
      && Math.abs(powerHundred.valWidth - powerBefore.valWidth) < 0.5,
      `1% / 42% / 100% 宽度应保持恒定防晃动 (${powerOne.valWidth}, ${powerBefore.valWidth}, ${powerHundred.valWidth})`,
    );

    // 1c. 直接输入状态与展示状态同宽
    const displayW = beforeMetrics.valWidth;
    await speedVal.click();
    const inputEl = page.locator('[data-testid="stp-speed"] .m-stepper-input');
    await inputEl.waitFor({ state: "visible" });
    const inputW = (await inputEl.boundingBox()).width;
    assert.ok(Math.abs(inputW - displayW) <= 1, `直接输入态宽度(${inputW})应与显示态(${displayW})一致`);
    await inputEl.fill("6000");
    await inputEl.press("Enter");
    assert.equal(await speedVal.innerText(), "6000 mm/min");

    // 1d. 更宽字体（Verdana 加粗）实测：6000 mm/min 两侧距离分隔线仍 >= 10px
    await page.evaluate(() => document.activeElement?.blur?.());
    await page.addStyleTag({
      content: `.m-stepper-sizer, .m-stepper-val, .m-stepper-input { font-family: Verdana, sans-serif !important; font-weight: 700 !important; }`,
    });
    const verdanaMetrics = await measureStepperGaps(page, "stp-speed");
    assert.ok(
      verdanaMetrics.leftGap >= 10 && verdanaMetrics.rightGap >= 10,
      `Verdana 加粗下 6000 mm/min 两侧距分隔线仍须 >=10px (${JSON.stringify(verdanaMetrics)})`,
    );
    await saveShot(page, "stepper-desk-verdana.png", page.locator('[data-testid="stepper-card"]'));

    // 1e. 电脑深色特写截图
    await page.evaluate(() => { document.documentElement.dataset.theme = "dark"; });
    await page.addStyleTag({ content: `.m-stepper-sizer, .m-stepper-val, .m-stepper-input { font-family: var(--m-font) !important; font-weight: 600 !important; }` });
    await saveShot(page, "stepper-desk-dark.png", page.locator('[data-testid="stepper-card"]'));

    // ========================================================================
    // 2. 选中块滑动：首次直接到位、切换滑到完全重合、多行、动态增删、无选中隐藏
    // ========================================================================
    const initDelta = await measureIndicatorDelta(page, '[data-testid="seg-normal"]', '[aria-checked="true"]');
    assert.equal(initDelta.ready, true);
    assert.ok(initDelta.dx < 1 && initDelta.dw < 1, `首次出现应直接到位 (${JSON.stringify(initDelta)})`);

    await page.evaluate(() => { document.documentElement.dataset.theme = "light"; });
    await page.locator('[data-testid="seg-normal"] [role="radio"]').nth(1).click();
    await page.waitForFunction(() => {
      const c = document.querySelector('[data-testid="seg-normal"]');
      const ind = c.querySelector(".m-slide-ind").getBoundingClientRect();
      const act = c.querySelector('[aria-checked="true"]').getBoundingClientRect();
      return Math.abs(ind.left - act.left) < 0.8 && Math.abs(ind.width - act.width) < 0.8;
    }, null, { timeout: 2000 });
    await waitIndicatorSettled(page, '[data-testid="seg-normal"]', '[aria-checked="true"]');
    const afterSeg = await measureIndicatorDelta(page, '[data-testid="seg-normal"]', '[aria-checked="true"]');
    assert.ok(afterSeg.dx < 0.8 && afterSeg.dw < 0.8, `切换后选中块须完全重合 (${JSON.stringify(afterSeg)})`);

    // 多行跨行切换
    await page.locator('[data-testid="seg-multi"] [role="radio"]').nth(3).click();
    await page.waitForFunction(() => {
      const c = document.querySelector('[data-testid="seg-multi"]');
      const ind = c.querySelector(".m-slide-ind").getBoundingClientRect();
      const act = c.querySelector('[aria-checked="true"]').getBoundingClientRect();
      return Math.abs(ind.left - act.left) < 0.8 && Math.abs(ind.top - act.top) < 0.8;
    }, null, { timeout: 2000 });
    await waitIndicatorSettled(page, '[data-testid="seg-multi"]', '[aria-checked="true"]');
    const multiDelta = await measureIndicatorDelta(page, '[data-testid="seg-multi"]', '[aria-checked="true"]');
    assert.ok(multiDelta.dx < 0.8 && multiDelta.dy < 0.8 && multiDelta.dw < 0.8 && multiDelta.dh < 0.8, `多行重合 (${JSON.stringify(multiDelta)})`);

    await saveShot(page, "sliding-desk-light.png", page.locator('[data-testid="sliding-card"]'));
    await page.evaluate(() => { document.documentElement.dataset.theme = "dark"; });
    await saveShot(page, "sliding-desk-dark.png", page.locator('[data-testid="sliding-card"]'));
    await page.evaluate(() => { document.documentElement.dataset.theme = "light"; });

    // 动态前置新增选项：选中块跟着移位并直接重合
    await page.locator('[data-testid="btn-seg-add"]').click();
    await page.waitForFunction(() => {
      const c = document.querySelector('[data-testid="seg-dynamic"]');
      const ind = c.querySelector(".m-slide-ind").getBoundingClientRect();
      const act = c.querySelector('[aria-checked="true"]').getBoundingClientRect();
      return Math.abs(ind.left - act.left) < 0.8 && Math.abs(ind.width - act.width) < 0.8;
    }, null, { timeout: 1500 });

    // 无选中项时隐藏滑块
    await page.locator('[data-testid="btn-seg-clear"]').click();
    const hiddenInd = await page.evaluate(() => {
      const c = document.querySelector('[data-testid="seg-normal"]');
      const ind = c.querySelector(".m-slide-ind");
      return {
        ready: c.hasAttribute("data-sliding-ready"),
        opacity: getComputedStyle(ind).opacity,
        visibility: getComputedStyle(ind).visibility,
      };
    });
    assert.equal(hiddenInd.ready, false, "无选中项时取消 data-sliding-ready");
    assert.equal(hiddenInd.opacity, "0", "无选中项时隐藏滑块");

    // ========================================================================
    // 3. 弹层收起视觉影子（真弹层立刻不在、影子不可点/不可读/去属性/保滚位/0.6s 消失、同刻替换、密码/空画布）
    // ========================================================================
    await page.locator('[data-testid="btn-open-sheet"]').click();
    await page.locator('[data-testid="normal-sheet"]').waitFor({ state: "visible" });
    await page.locator('[data-testid="normal-sheet"] .m-sheet-body').evaluate((el) => { el.scrollTop = 200; });

    // 关闭弹层并立刻检查 DOM：真弹层马上不在、影子立刻在且彻底脱敏隔离
    const ghostInspect = await page.evaluate(() => {
      document.querySelector('[data-testid="btn-close-sheet"]').click();
      // 同步下一微任务后 React 18 已提交卸载
      return new Promise((resolve) => {
        queueMicrotask(() => {
          const realDialog = document.querySelector('[data-testid="normal-sheet"]');
          const modalLayers = document.querySelectorAll("[data-modal-layer]").length;
          const ghost = document.querySelector(".m-ghost-layer");
          if (!ghost) {
            resolve({ hasReal: Boolean(realDialog), modalLayers, hasGhost: false });
            return;
          }
          const badAttrs = [];
          const walk = (node) => {
            if (node.nodeType !== 1) return;
            if (node.hasAttribute("id")) badAttrs.push(`id=${node.getAttribute("id")}`);
            if (node.hasAttribute("name")) badAttrs.push(`name=${node.getAttribute("name")}`);
            if (node.hasAttribute("role")) badAttrs.push(`role=${node.getAttribute("role")}`);
            for (const a of node.attributes) {
              if (a.name.startsWith("data-")) badAttrs.push(a.name);
            }
            for (const ch of node.children) walk(ch);
          };
          walk(ghost);
          const behindBtn = document.querySelector('[data-testid="btn-behind"]');
          const br = behindBtn.getBoundingClientRect();
          const hit = document.elementFromPoint(br.left + br.width / 2, br.top + br.height / 2);
          const ghostBody = ghost.querySelector(".m-sheet-body");
          resolve({
            hasReal: Boolean(realDialog),
            modalLayers,
            hasGhost: true,
            ariaHidden: ghost.getAttribute("aria-hidden"),
            inert: Boolean(ghost.inert),
            pointerEvents: getComputedStyle(ghost).pointerEvents,
            zIndex: Number(getComputedStyle(ghost).zIndex),
            badAttrs,
            hitBehind: Boolean(hit && behindBtn.contains(hit)),
            ghostScrollTop: ghostBody ? ghostBody.scrollTop : -1,
          });
        });
      });
    });
    assert.equal(ghostInspect.hasReal, false, "关闭后真弹层必须马上卸载");
    assert.equal(ghostInspect.modalLayers, 0, "关闭后 modalStack 看不到任何弹层");
    assert.equal(ghostInspect.hasGhost, true, "普通弹层关闭应产生视觉影子");
    assert.equal(ghostInspect.ariaHidden, "true", "影子必须 aria-hidden=true");
    assert.equal(ghostInspect.inert, true, "影子必须 inert");
    assert.equal(ghostInspect.pointerEvents, "none", "影子必须 pointer-events: none");
    assert.ok(ghostInspect.zIndex <= 115 && ghostInspect.zIndex < 200, `影子层级不高于原弹层且低于急停 (${ghostInspect.zIndex})`);
    assert.deepEqual(ghostInspect.badAttrs, [], `影子不得残留 id/data-*/name/role: ${ghostInspect.badAttrs.join(", ")}`);
    assert.equal(ghostInspect.hitBehind, true, "影子不能挡住点击（点不到影子，穿透到背后按钮）");
    assert.ok(ghostInspect.ghostScrollTop >= 150, `影子必须保留原滚动位置 (${ghostInspect.ghostScrollTop})`);

    // 影子存在时立刻点背后按钮也能直接点到
    await page.locator('[data-testid="btn-behind"]').click();
    assert.match(await page.locator('[data-testid="btn-behind"]').innerText(), /背后按钮 1/);

    // 影子必须在 0.6 秒内消失
    const t0 = Date.now();
    await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length === 0, null, { timeout: 600 });
    assert.ok(Date.now() - t0 <= 600, "影子应在 0.6 秒内彻底移除");

    // 拍一张桌面弹层收起中途截图
    if (SHOT_DIR) {
      await page.locator('[data-testid="btn-open-sheet"]').click();
      await page.locator('[data-testid="normal-sheet"]').waitFor({ state: "visible" });
      await page.locator('[data-testid="normal-sheet"] .m-sheet-body').evaluate((el) => { el.scrollTop = 180; });
      await page.waitForTimeout(480);
      await page.locator('[data-testid="btn-close-sheet"]').click();
      await page.waitForTimeout(70);
      await saveShot(page, "ghost-close-desk.png");
      await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length === 0, null, { timeout: 800 });
    }

    // 3b. 同一刻换成另一个弹层：不得出现 A 的影子
    await page.locator('[data-testid="btn-open-sheet"]').click();
    await page.locator('[data-testid="normal-sheet"]').waitFor({ state: "visible" });
    await page.locator('[data-testid="btn-swap-sheet"]').click();
    await page.locator('[data-testid="sheet-b"]').waitFor({ state: "visible" });
    assert.equal(await page.locator(".m-ghost-layer").count(), 0, "同一刻切换弹层不应保留旧弹层影子");
    await page.keyboard.press("Escape");
    await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length === 0, null, { timeout: 800 });

    // 3c. 含密码输入框（含点眼睛显示明文密码后！）的弹层绝不做影子
    await page.locator('[data-testid="btn-open-pwd-sheet"]').click();
    await page.locator('[data-testid="pwd-sheet"]').waitFor({ state: "visible" });
    await page.getByRole("button", { name: "显示密码" }).click();
    assert.equal(await page.locator('[data-testid="pwd-field"]').getAttribute("type"), "text", "已切换为明文显示");
    await page.keyboard.press("Escape");
    await page.locator('[data-testid="pwd-sheet"]').waitFor({ state: "detached" });
    assert.equal(await page.locator(".m-ghost-layer").count(), 0, "含密码框（哪怕已显明文）关闭不得产生影子");

    // 3d. 含空画布的弹层关闭时用静态底色块替换，不能闪黑
    await page.locator('[data-testid="btn-open-canvas-sheet"]').click();
    await page.locator('[data-testid="canvas-sheet"]').waitFor({ state: "visible" });
    const canvasFallback = await page.evaluate(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      return new Promise((resolve) => {
        queueMicrotask(() => {
          const ghost = document.querySelector(".m-ghost-layer");
          const fallback = ghost?.querySelector(".m-ghost-media-fallback");
          resolve({
            hasGhost: Boolean(ghost),
            canvasCount: ghost?.querySelectorAll("canvas").length ?? -1,
            hasFallback: Boolean(fallback),
            bg: fallback ? getComputedStyle(fallback).backgroundColor : "",
          });
        });
      });
    });
    assert.equal(canvasFallback.hasGhost, true);
    assert.equal(canvasFallback.canvasCount, 0, "空画布不应裸留在影子里");
    assert.equal(canvasFallback.hasFallback, true, "空画布应替换为静态底色块");
    assert.notEqual(canvasFallback.bg, "rgb(0, 0, 0)", "浅色主题底色块不得闪黑");
    await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length === 0, null, { timeout: 800 });

    // 3e. AppDialog 关闭也走收起影子并 0.6s 内消失
    await page.locator('[data-testid="btn-open-appdialog"]').click();
    await page.locator('[data-testid="app-dialog"]').waitFor({ state: "visible" });
    const dlgGhost = await page.evaluate(() => {
      document.querySelector('[data-dialog-action="cancel"]').click();
      return new Promise((resolve) => {
        queueMicrotask(() => resolve({
          hasReal: Boolean(document.querySelector('[data-testid="app-dialog"]')),
          hasGhost: Boolean(document.querySelector(".m-ghost-layer")),
        }));
      });
    });
    assert.equal(dlgGhost.hasReal, false);
    assert.equal(dlgGhost.hasGhost, true, "AppDialog 关闭也应产生视觉影子");
    await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length === 0, null, { timeout: 600 });

    assert.deepEqual(errors, [], "桌面游乐场无异常");
    await ctx.close();
  }

  // ========================================================================
  // 4. 手机 390 与 360 宽：步进器不溢出、从按钮起手滑动页面不改数值、底部弹层向下收
  // ========================================================================
  for (const cfg of [
    { width: 390, height: 844, theme: "light", shot: "stepper-phone-390-light.png", testSwipe: true },
    { width: 360, height: 780, theme: "dark", shot: "stepper-phone-360-dark.png", testSwipe: false },
  ]) {
    const ctx = await env.newContext({
      viewport: { width: cfg.width, height: cfg.height },
      locale: "zh-CN",
      colorScheme: cfg.theme,
      userAgent: ANDROID_UA,
      isMobile: true,
      hasTouch: true,
    });
    const page = await ctx.newPage();
    const errors = [];
    page.on("pageerror", (e) => errors.push(e.message));
    await mountPlayground(page, { theme: cfg.theme, phone: true });
    await page.goto(env.fixtureUrl, { waitUntil: "domcontentloaded" });
    await page.locator('[data-testid="stp-speed"]').waitFor();
    await page.evaluate(() => document.fonts.ready);

    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    assert.ok(overflow <= 1, `手机 ${cfg.width}px 不得横向溢出 (overflow=${overflow})`);
    const m = await measureStepperGaps(page, "stp-speed");
    assert.ok(m.leftGap >= 10 && m.rightGap >= 10, `手机 ${cfg.width}px 步进器两侧留白 >=10px (${JSON.stringify(m)})`);
    await saveShot(page, cfg.shot, page.locator('[data-testid="stepper-card"]'));

    if (cfg.testSwipe) {
      // 从加号按钮起手模拟触摸滑动页面（移动 > 8px 且触发滚动）：页面滚动、数值完全不变
      const beforeText = await page.locator('[data-testid="stp-speed"] .m-stepper-val').innerText();
      const plusBtn = page.locator('[data-testid="stp-speed"] .m-stepper-btn').nth(1);
      const box = await plusBtn.boundingBox();
      const cx = box.x + box.width / 2;
      const cy = box.y + box.height / 2;

      // 用 CDP Touch 手势真实从按钮起手向上滑屏，验证页面真实滚动且数值纹丝不动
      const client = await ctx.newCDPSession(page);
      await client.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: cx, y: cy, id: 1 }] });
      for (let step = 1; step <= 8; step += 1) {
        await client.send("Input.dispatchTouchEvent", {
          type: "touchMove",
          touchPoints: [{ x: cx, y: Math.max(10, cy - step * 18), id: 1 }],
        });
        await page.waitForTimeout(16);
      }
      await client.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
      await page.waitForTimeout(120);

      const afterText = await page.locator('[data-testid="stp-speed"] .m-stepper-val').innerText();
      const scrollY = await page.evaluate(() => window.scrollY);
      assert.equal(afterText, beforeText, `手机从步进器按钮起手滑屏不得改数值 (${beforeText} -> ${afterText})`);
      assert.ok(scrollY > 20, `手机从步进器按钮起手滑屏应正常滚动页面 (scrollY=${scrollY})`);

      // 手机底部弹层收起向下移动
      await page.evaluate(() => window.scrollTo(0, 0));
      await page.locator('[data-testid="btn-open-sheet"]').click();
      await page.locator('[data-testid="normal-sheet"]').waitFor({ state: "visible" });
      await page.waitForTimeout(480);
      await page.locator('[data-testid="btn-close-sheet"]').click();
      await page.waitForTimeout(70);
      const phoneDrop = await page.evaluate(() => {
        const panel = document.querySelector(".m-ghost-layer .m-ghost-panel");
        if (!panel) return null;
        return new DOMMatrixReadOnly(getComputedStyle(panel).transform).m42;
      });
      assert.ok(phoneDrop !== null && phoneDrop > 5, `手机底部弹层收起应向下移动 (ty=${phoneDrop})`);
      await saveShot(page, "ghost-close-phone.png");
      await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length === 0, null, { timeout: 800 });
    }

    assert.deepEqual(errors, []);
    await ctx.close();
  }

  // ========================================================================
  // 5. 系统“减少动态效果”：弹层无影子、滑块直接到位、数字滚动关闭
  // ========================================================================
  {
    const ctx = await env.newContext({
      viewport: { width: 1280, height: 900 },
      locale: "zh-CN",
      colorScheme: "light",
      reducedMotion: "reduce",
    });
    const page = await ctx.newPage();
    await mountPlayground(page, { theme: "light", phone: false, reducedMotion: true });
    await page.goto(env.fixtureUrl, { waitUntil: "domcontentloaded" });
    await page.locator('[data-testid="seg-normal"]').waitFor();

    // 5a. 弹层关闭无影子
    await page.locator('[data-testid="btn-open-sheet"]').click();
    await page.locator('[data-testid="normal-sheet"]').waitFor({ state: "visible" });
    await page.locator('[data-testid="btn-close-sheet"]').click();
    await page.locator('[data-testid="normal-sheet"]').waitFor({ state: "detached" });
    assert.equal(await page.locator(".m-ghost-layer").count(), 0, "减少动态效果下关闭弹层不得生成影子");

    // 5b. 分段切换立刻到位（同步检查零延迟）
    await page.locator('[data-testid="seg-normal"] [role="radio"]').nth(2).click();
    const reducedDelta = await measureIndicatorDelta(page, '[data-testid="seg-normal"]', '[aria-checked="true"]');
    assert.ok(reducedDelta.dx < 0.8 && reducedDelta.dw < 0.8, `减少动态效果下切换应立刻到位 (${JSON.stringify(reducedDelta)})`);

    // 5c. 数字变化直接换、不进入滚动轨道
    await page.locator('[data-testid="btn-roll-next"]').click();
    assert.equal(await page.locator('[data-testid="roll-sample"]').innerText(), "38%");
    assert.equal(await page.locator('[data-testid="roll-sample"] .m-roll-track').count(), 0, "减少动态效果不得创建滚动轨道");
    await ctx.close();
  }

  // ========================================================================
  // 6. 完整应用集成：顶栏五页签滑块、影子存在时急停只发一次、密钥总管无影子、RunJob 数字滚动与防假进度
  // ========================================================================
  {
    const baseJob = {
      job_id: "job-m1",
      workflow_id: "wf-m1",
      mode: "network",
      target: "192.0.2.10:23",
      state: "running",
      phase: "streaming",
      lines_sent: 37,
      total_lines: 100,
      elapsed_ms: 62000,
    };
    let failStopTargets = false;
    const { context, page, st, open } = await openApp(appEnv, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "light",
      jobs: [baseJob],
      handler(reqPath) {
        if (reqPath === "/api/jobs/stop-targets" && failStopTargets) {
          return { httpStatus: 503, body: { success: false } };
        }
        return null;
      },
    });
    const wake = () => page.evaluate(() => window.dispatchEvent(new Event("moss:job-wakeup")));
    try {
      // _appFixture 默认开启 reducedMotion:"reduce"，本段显式恢复正常动效以验收滚动/滑块/影子
      await page.emulateMedia({ reducedMotion: "no-preference" });
      st.recent = [st.workflow("wf-m1", { status: "sending", display_name: "动效木牌", send_result: baseJob })];
      await open("/");

      // 6a. RunJob 数字滚动（百分比往上、剩余时间往下、真实文字始终纯净、位数变化与过期不滚）
      const panel = page.locator("#job-progress-dock");
      const pctEl = page.locator("#job-progress-percent-0");
      await pctEl.waitFor({ state: "visible" });
      assert.equal((await pctEl.innerText()).trim(), "37%");

      // 推进到 38%，核验滚动轨道出现且真实 textContent 始终是纯净 "38%"
      st.jobs = [{ ...baseJob, lines_sent: 38, elapsed_ms: 64000 }];
      await wake();
      await page.waitForFunction(() => document.getElementById("job-progress-percent-0")?.textContent === "38%");
      const rollInfo = await page.evaluate(() => {
        const pct = document.getElementById("job-progress-percent-0");
        const times = document.querySelector(".m-run-times");
        const rem = times?.lastElementChild;
        return {
          pctText: pct?.textContent,
          pctUpCount: pct?.querySelectorAll(".m-roll-ch.is-up").length ?? 0,
          pctStillCount: pct ? pct.querySelectorAll(".m-roll-ch:not(.is-up):not(.is-down)").length : 0,
          remText: rem?.textContent,
          remDownCount: rem?.querySelectorAll(".m-roll-ch.is-down").length ?? 0,
        };
      });
      assert.equal(rollInfo.pctText, "38%", "滚动期间真实文本必须始终纯净，无旧数字混入");
      assert.equal(rollInfo.pctUpCount, 1, "37% -> 38% 只有个位 1 位向上滚");
      assert.equal(rollInfo.pctStillCount, 2, "十位与百分号必须静止");
      assert.ok(rollInfo.remDownCount >= 1, `剩余时间变化位应向下滚 (${JSON.stringify(rollInfo)})`);
      await saveShot(page, "rolling-runjob.png", panel);

      // 等滚完后恢复纯净静止态
      await page.waitForFunction(() => !document.getElementById("job-progress-percent-0")?.classList.contains("is-rolling"), null, { timeout: 1000 });
      assert.equal((await pctEl.innerText()).trim(), "38%");

      // 位数变化（9% -> 10%）：直接换，不进入滚动态
      st.jobs = [{ ...baseJob, lines_sent: 9, elapsed_ms: 15000 }];
      await wake();
      await page.waitForFunction(() => document.getElementById("job-progress-percent-0")?.textContent === "9%");
      st.jobs = [{ ...baseJob, lines_sent: 10, elapsed_ms: 17000 }];
      await wake();
      await page.waitForFunction(() => document.getElementById("job-progress-percent-0")?.textContent === "10%");
      assert.equal(await pctEl.locator(".m-roll-track").count(), 0, "位数变化 9% -> 10% 应直接换不滚动");

      // 轮询失败（过期状态）：显示“进度未知”，绝不滚出假进度
      failStopTargets = true;
      await wake();
      await page.waitForFunction(() => document.getElementById("job-progress-percent-0")?.textContent === "进度未知");
      assert.equal(await pctEl.locator(".m-roll-track").count(), 0, "过期状态不得滚动");

      // 从过期恢复：也不得从过期前旧数字滚过来，直接换新值
      failStopTargets = false;
      st.jobs = [{ ...baseJob, lines_sent: 45, elapsed_ms: 72000 }];
      await wake();
      await page.waitForFunction(() => document.getElementById("job-progress-percent-0")?.textContent === "45%");
      assert.equal(await pctEl.locator(".m-roll-track").count(), 0, "从过期态恢复必须直接换，不得从旧值滚出假进度");

      // 收起任务面板，进入顶栏五页签与影子急停测试
      await page.locator("#job-progress-minimize").click();
      await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length === 0, null, { timeout: 800 });

      // 6b. 电脑顶栏 .m-ftabs 滑块重合
      await page.locator("nav.m-ftabs button", { hasText: "材料" }).click();
      await page.waitForFunction(() => {
        const nav = document.querySelector("nav.m-ftabs");
        const ind = nav?.querySelector(".m-slide-ind")?.getBoundingClientRect();
        const act = nav?.querySelector('[aria-current="page"]')?.getBoundingClientRect();
        return Boolean(ind && act && Math.abs(ind.left - act.left) < 0.8 && Math.abs(ind.width - act.width) < 0.8);
      }, null, { timeout: 2000 });
      await waitIndicatorSettled(page, "nav.m-ftabs", '[aria-current="page"]');
      const tabDelta = await measureIndicatorDelta(page, "nav.m-ftabs", '[aria-current="page"]');
      assert.ok(tabDelta.dx < 0.8 && tabDelta.dw < 0.8, `顶栏页签选中块应完全重合 (${JSON.stringify(tabDelta)})`);
      await saveShot(page, "sliding-ftabs-light.png", page.locator("header.m-top"));

      // 6c. 影子存在时按急停：急停能按、立刻清掉影子且后端只发一次 emergency_stop
      const estopBefore = st.posts.filter((p) => p.body?.action === "emergency_stop").length;
      await page.locator("#nav-hardware-status").click();
      await page.locator("#job-progress-dock").waitFor({ state: "visible" });
      await page.locator("#job-progress-minimize").click();
      // 影子刚挂上屏幕的瞬间直接按急停
      await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length > 0, null, { timeout: 500 });
      await page.locator("#nav-estop").click();
      await page.getByTestId("app-dialog").filter({ hasText: "已发送急停" }).waitFor({ timeout: 5000 });
      assert.equal(await page.locator(".m-ghost-layer").count(), 0, "按下急停时已有影子必须立刻清掉");
      assert.equal(
        st.posts.filter((p) => p.body?.action === "emergency_stop").length,
        estopBefore + 1,
        "影子存在时按急停必须只发一次 emergency_stop",
      );
      await page.keyboard.press("Escape");
      await page.waitForFunction(() => document.querySelectorAll(".m-ghost-layer").length === 0, null, { timeout: 800 });

      // 6d. 真实密钥总管弹层（KeyManagerDrawer）：关闭时绝不生成影子
      await open("/settings/ai");
      await page.evaluate(async () => (await import("/src/shared/ai/aiRegistryStore.js")).openKeyManagerDrawer());
      const kmRoot = page.locator('[data-testid="key-manager-drawer-root"]');
      await kmRoot.waitFor({ state: "visible", timeout: 5000 });
      await page.keyboard.press("Escape");
      await kmRoot.waitFor({ state: "detached" });
      assert.equal(await page.locator(".m-ghost-layer").count(), 0, "密钥总管关闭不得产生影子");

      assert.deepEqual(st.errors, [], "完整应用集成无异常");
    } finally {
      await context.close();
    }
  }

  // 6e. 手机端底部五格导航不加滑块
  {
    const { context, page, open } = await openApp(appEnv, {
      kind: "desktop",
      viewport: { width: 390, height: 844 },
      theme: "light",
      touch: true,
    });
    try {
      await open("/");
      await page.locator('[data-testid="phone-tabbar"]').waitFor({ state: "visible" });
      assert.equal(await page.locator('[data-testid="phone-tabbar"] .m-slide-ind').count(), 0, "手机底部五格导航不加滑块");
    } finally {
      await context.close();
    }
  }

  console.log("MOTION_BROWSER_TEST=PASS");
} finally {
  await env.close();
  await appEnv.close();
}
