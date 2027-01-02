// MOSS 新布局 · parts 路专项浏览器测试（材料详情、粗滑杆、AI 生图六种风格样图）：
// 1. 粗滑杆：鼠标拖动吸附（功率 ±2、速度 ±150）、键盘逐格调不受吸附、超范围速度照实显示、未试过不标推荐、只读不可拖、
//    触屏竖着滑页面不误改数值 & 横向拖动正常改值、保存请求体保持原契约。
// 2. 材料详情：椴木 / 亚克力 / 阳极氧化铝 / 用户自加材料（无图）/ 没有厚度 / 没试过 / 只读手机端 / embedded(720 & 900)，
//    覆盖 1440、1920、960、390、360、844×390 全宽无横向溢出且急停不被遮挡。
// 3. AI 生图：无模型、一个通道没配（改图失效/文字未配）、生成中（取消）、失败、成功、切换风格说明与落层、电脑约 820 宽三列与手机两列。
// 可传 MOSS_V7_SHOT_DIR=<dir> 输出全套视觉验收截图。
// Run: node scripts/test-frontend-browser.mjs tests/parts-v7.browser.mjs (from repo root)
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { openApp, openAppEnv, PHONES } from "./_appFixture.mjs";
import { FIXTURE_SHELL_PATH, openTestPage, registerFixtureMount, waitUntil } from "./_harness.mjs";

const SHOT_DIR = process.env.MOSS_V7_SHOT_DIR || "";
if (SHOT_DIR) fs.mkdirSync(SHOT_DIR, { recursive: true });

const PNG_16 =
  "data:image/svg+xml;utf8," + encodeURIComponent(
    '<svg xmlns="http://www.w3.org/2000/svg" width="240" height="180" viewBox="0 0 240 180"><rect width="240" height="180" fill="#ffffff"/><path d="M84 82 L90 42 L114 62 Q120 60 126 62 L150 42 L156 82 Q166 102 158 122 Q148 150 120 152 Q92 150 82 122 Q74 102 84 82 Z" fill="none" stroke="#111111" stroke-width="5" stroke-linejoin="round"/><circle cx="104" cy="102" r="4" fill="#111111"/><circle cx="136" cy="102" r="4" fill="#111111"/><path d="M116 114 L124 114 L120 120 Z" fill="#111111"/></svg>',
  );

async function snap(page, filename) {
  if (!SHOT_DIR) return;
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  await page.screenshot({ path: path.join(SHOT_DIR, filename) });
}

async function assertLayoutAndEstop(page, label) {
  const info = await page.evaluate(() => {
    const root = document.scrollingElement;
    const estop = document.querySelector("#app-dialog-estop") || document.querySelector("#nav-estop");
    if (!estop) return { overflow: root.scrollWidth - root.clientWidth, estopOk: false, reason: "no-estop" };
    const r = estop.getBoundingClientRect();
    const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
    const estopOk = r.width >= 30 && r.height >= 30 && r.left >= -1 && r.right <= window.innerWidth + 1 && Boolean(hit && estop.contains(hit));
    return {
      overflow: root.scrollWidth - root.clientWidth,
      estopOk,
      rect: { x: Math.round(r.left), y: Math.round(r.top), w: Math.round(r.width), h: Math.round(r.height) },
    };
  });
  assert.ok(info.overflow <= 1, `${label}：不得横向溢出（overflow=${info.overflow}）`);
  assert.ok(info.estopOk, `${label}：急停必须始终可按不被盖住（${JSON.stringify(info)}）`);
}

function buildRichMaterials() {
  return {
    椴木: {
      aliases: ["木板", "basswood"],
      thicknesses: {
        3: {
          engrave: {
            outline: { laser_min_power: 0, laser_max_power: 420, feed_rate: 1800, travel_rate: 3000, threshold: -1, passes: 1, pixel_size_mm: 0.1 },
            raster: { laser_min_power: 0, laser_max_power: 500, feed_rate: 1800, travel_rate: 3000, threshold: -1, passes: 1, pixel_size_mm: 0.1 },
          },
        },
        5: {
          engrave: {
            raster: { laser_min_power: 0, laser_max_power: 620, feed_rate: 1500, travel_rate: 3000, threshold: -1, passes: 1, pixel_size_mm: 0.1 },
          },
        },
      },
    },
    亚克力: {
      aliases: ["有机玻璃"],
      thicknesses: {
        3: {
          engrave: {
            outline: { laser_min_power: 0, laser_max_power: 380, feed_rate: 1600, travel_rate: 3000, threshold: -1, passes: 1, pixel_size_mm: 0.1 },
            raster: { laser_min_power: 0, laser_max_power: 450, feed_rate: 1500, travel_rate: 3000, threshold: -1, passes: 1, pixel_size_mm: 0.1 },
          },
        },
      },
    },
    阳极氧化铝: {
      aliases: ["氧化铝"],
      thicknesses: {
        surface: {
          engrave: {
            outline: { laser_min_power: 0, laser_max_power: 600, feed_rate: 1500, travel_rate: 3000, threshold: -1, passes: 1, pixel_size_mm: 0.1 },
            raster: { laser_min_power: 0, laser_max_power: 650, feed_rate: 1500, travel_rate: 3000, threshold: -1, passes: 1, pixel_size_mm: 0.1 },
          },
        },
      },
    },
    硅胶垫: {
      aliases: ["用户自加"],
      thicknesses: {
        2: {
          engrave: {
            raster: {
              laser_min_power: 0,
              laser_max_power: 350,
              feed_rate: 7800,
              travel_rate: 3200,
              threshold: 120,
              passes: 1,
              pixel_size_mm: 0.12,
              notes: "借用「椴木」参考参数，还没试过",
            },
          },
        },
      },
    },
    空白石板: {
      aliases: [],
      thicknesses: {},
    },
  };
}

const REGISTERED_MACHINES = {
  machines: [
    {
      id: "m-studio",
      display_name: "客厅 10W",
      target: "192.0.2.10:23",
      addresses: [{ target: "192.0.2.10:23" }],
      laser_class: "diode_low",
      materials: {
        "椴木|3|outline": { laser_max_power: 420, feed_rate: 1800, passes: 1, source: "test_card", updated_at: 1766500000 },
      },
    },
  ],
};

// ========== 1. 粗滑杆全交互 + 材料详情全场景（电脑 1440/1920/960 & 深色 & 手机 390/360/横屏/只读） ==========
/** 弹层打开后焦点会先落到弹层自身；等它落定再按键，免得按键丢在切换焦点的瞬间。 */
const waitSheetFocused = (page) =>
  page.waitForFunction(() => document.querySelector('[data-testid="material-recipe-sheet"]')?.contains(document.activeElement));

const env = await openAppEnv();
try {
  const materials = buildRichMaterials();
  const makeHandler = (extra = {}) => (pathname, body) => {
    if (pathname.endsWith("/material-lab/bootstrap")) {
      return { materials: { power_scale: 1000, materials } };
    }
    if (pathname === "/api/machines") {
      if (body?.action === "set_material_params") {
        return { machines: REGISTERED_MACHINES.machines };
      }
      return REGISTERED_MACHINES;
    }
    if (pathname === "/api/material-lab/manage") {
      return { saved: true };
    }
    return extra[pathname] ? extra[pathname](body) : null;
  };

  // 1A) 电脑端 1440 浅色：材料详情各材质 + 粗滑杆鼠标吸附/键盘不吸附/超范围/保存请求体
  // 参数面板开着时机器列表才读回来：已调的数值不得被冲回推荐值
  {
    const { context, page, open } = await openApp(env, {
      kind: "desktop", connected: true, theme: "light", viewport: { width: 1440, height: 900 }, handler: makeHandler(),
    });
    let releaseMachines;
    const held = new Promise((resolve) => { releaseMachines = resolve; });
    await page.route("**/api/machines", async (route) => { await held; await route.fallback(); });
    try {
      await open("/material-lab?mat=%E6%A4%B4%E6%9C%A8");
      await page.getByTestId("material-purpose-outline").click();
      const power = page.getByTestId("recipe-power-range");
      await waitSheetFocused(page);
      await power.focus();
      const before = Number(await power.inputValue());
      await page.keyboard.press("ArrowRight");
      await page.keyboard.press("ArrowRight");
      assert.equal(Number(await power.inputValue()), before + 2);
      const arrived = page.waitForResponse("**/api/machines");
      releaseMachines();
      await arrived;
      await page.locator('[data-testid="material-purpose-outline"][data-source-kind="machine"]').waitFor({ state: "attached" });
      assert.equal(Number(await power.inputValue()), before + 2, "后台读回机器列表时不得冲掉刚调的功率");
    } finally {
      releaseMachines();
      await context.close();
    }
  }
  {
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      connected: true,
      theme: "light",
      viewport: { width: 1440, height: 900 },
      handler: makeHandler(),
    });
    try {
      // 椴木（这台机器试过 + 通用推荐 + 没试过）
      await open("/material-lab?mat=%E6%A4%B4%E6%9C%A8");
      await page.getByTestId("material-detail-page").waitFor();
      await page.locator('[data-testid="material-purpose-outline"][data-source-kind="machine"]').waitFor();
      assert.equal(await page.getByTestId("material-purpose-raster").getAttribute("data-source-kind"), "library");
      assert.equal(await page.getByTestId("material-purpose-cut").getAttribute("data-source-kind"), "untested");
      await assertLayoutAndEstop(page, "电脑 1440 椴木详情");
      await snap(page, "01-matd-basswood-1440-light.png");

      // 点开「描边」：测试粗滑杆鼠标拖动吸附（推荐 42%，±2 吸附）+ 键盘逐格调不吸附 + 保存请求体
      await page.getByTestId("material-purpose-outline").click();
      await page.getByTestId("material-recipe-sheet").waitFor();
      await waitSheetFocused(page);
      const powerInput = page.getByTestId("recipe-power-range");
      const speedInput = page.getByTestId("recipe-speed-range");
      const powerWrap = page.locator("[data-recipe-slider]").first();
      const speedWrap = page.locator("[data-recipe-slider]").nth(1);
      assert.equal(await powerWrap.getAttribute("data-recommended"), "42");
      assert.equal(await speedWrap.getAttribute("data-recommended"), "1800");
      assert.equal(await powerWrap.getAttribute("data-at-recommended"), "true");
      await snap(page, "02-recipe-slider-1440-light.png");

      // 键盘调节不受吸附影响：从 42 按右箭头 → 43（绝不被吸回 42），再按右箭头 → 44
      await powerInput.focus();
      await page.keyboard.press("ArrowRight");
      assert.equal(await powerInput.inputValue(), "43", "键盘按右箭头必须精确到 43，不受 ±2 吸附影响");
      await page.keyboard.press("ArrowRight");
      assert.equal(await powerInput.inputValue(), "44");
      assert.equal(await powerWrap.getAttribute("data-at-recommended"), "false");

      // 键盘调速度不受 ±150 吸附影响：1800 → 1850 → 1900
      await speedInput.focus();
      await page.keyboard.press("ArrowRight");
      assert.equal(await speedInput.inputValue(), "1850", "速度键盘调节必须精确 +50，不受 ±150 吸附影响");

      // 鼠标拖到推荐值 42 附近（约 41% 的位置）→ 轻轻吸住 42%
      const pBox = await powerInput.boundingBox();
      const target41X = pBox.x + pBox.width * ((41 - 1) / 99);
      await page.mouse.move(pBox.x + pBox.width * 0.72, pBox.y + pBox.height / 2);
      await page.mouse.down();
      await page.mouse.move(target41X, pBox.y + pBox.height / 2, { steps: 6 });
      await page.mouse.up();
      assert.equal(await powerInput.inputValue(), "42", "鼠标拖到推荐值 ±2 内应轻轻吸住 42");
      assert.equal(await powerWrap.getAttribute("data-at-recommended"), "true");

      // 鼠标拖速度到推荐值 1800 附近（约 1720 位置）→ 轻轻吸住 1800
      const sBox = await speedInput.boundingBox();
      const target1720X = sBox.x + sBox.width * ((1720 - 100) / 5900);
      await page.mouse.move(sBox.x + sBox.width * 0.55, sBox.y + sBox.height / 2);
      await page.mouse.down();
      await page.mouse.move(target1720X, sBox.y + sBox.height / 2, { steps: 6 });
      await page.mouse.up();
      assert.equal(await speedInput.inputValue(), "1800", "鼠标拖速度到推荐值 ±150 内应轻轻吸住 1800");

      // 再用键盘把功率调成 48%，选「只给这台机器」保存，核验请求体与原契约一致
      await powerInput.focus();
      for (let i = 0; i < 6; i += 1) await page.keyboard.press("ArrowRight");
      assert.equal(await powerInput.inputValue(), "48");
      await page.getByTestId("recipe-target-machine").click();
      await page.getByTestId("recipe-save-btn").click();
      await page.getByTestId("material-recipe-sheet").waitFor({ state: "detached" });
      const machinePost = st.posts.find((p) => p.path === "/api/machines" && p.body?.action === "set_material_params");
      assert.ok(machinePost, "应提交 set_material_params");
      assert.deepEqual(machinePost.body.params, { laser_max_power: 480, feed_rate: 1800, passes: 1 });
      assert.equal(machinePost.body.mode, "outline");
      assert.equal(machinePost.body.material, "椴木");
      assert.equal(machinePost.body.thickness_mm, 3);

      // 点开未试过的「切断」：绝不显示推荐值刻度
      await page.getByTestId("material-purpose-cut").click();
      await page.getByTestId("material-recipe-sheet").waitFor();
      assert.equal(await page.locator("[data-slider-rec-marker]").count(), 0, "未试过用途绝不得编造推荐刻度");
      await page.keyboard.press("Escape");
      await page.getByTestId("material-recipe-sheet").waitFor({ state: "detached" });

      // 亚克力
      await open("/material-lab?mat=%E4%BA%9A%E5%85%8B%E5%8A%9B");
      await page.getByTestId("material-detail-page").waitFor();
      await page.getByTestId("material-purpose-outline").filter({ hasText: "38%" }).waitFor();
      await assertLayoutAndEstop(page, "电脑 1440 亚克力");
      await snap(page, "03-matd-acrylic-1440-light.png");

      // 阳极氧化铝（表面通用，不含切断）
      await open("/material-lab?mat=%E9%98%B3%E6%9E%81%E6%B0%A7%E5%8C%96%E9%93%9D");
      await page.getByTestId("material-detail-page").waitFor();
      await page.getByTestId("material-purpose-outline").filter({ hasText: "60%" }).waitFor();
      assert.equal(await page.getByTestId("material-purpose-cut").count(), 0, "表面通用材料不含切断");
      await assertLayoutAndEstop(page, "电脑 1440 阳极氧化铝");
      await snap(page, "04-matd-anodized-1440-light.png");

      // 用户自加材料（无材质图）+ 借用参考未试过 + 速度超范围（7800 mm/min）照实显示 + 保存通用库保留原字段
      await open("/material-lab?mat=%E7%A1%85%E8%83%B6%E5%9E%AB");
      await page.getByTestId("material-detail-page").waitFor();
      await page.getByTestId("material-purpose-raster").filter({ hasText: "7800" }).waitFor();
      assert.equal(await page.locator('[data-sample-texture="none"]').count(), 4, "无材质图材料不得冒充椴木贴图");
      await assertLayoutAndEstop(page, "电脑 1440 用户自加无材质图");
      await snap(page, "05-matd-custom-notex-1440-light.png");

      await page.getByTestId("material-purpose-raster").click();
      await page.getByTestId("material-recipe-sheet").waitFor();
      assert.equal(await page.locator("[data-slider-rec-marker]").count(), 0, "借用未试过条目不标推荐值");
      assert.equal(
        (await page.locator("[data-recipe-slider]").nth(1).locator("[data-slider-output]").innerText()).trim(),
        "7800 mm/min",
        "速度超出滑杆范围 6000 时必须照实显示 7800 mm/min",
      );
      await snap(page, "06-recipe-overrange-1440-light.png");
      await page.getByTestId("recipe-target-library").click();
      await page.getByTestId("recipe-save-btn").click();
      await page.getByTestId("material-recipe-sheet").waitFor({ state: "detached" });
      const libPost = st.posts.find((p) => p.path === "/api/material-lab/manage" && p.body?.material === "硅胶垫");
      assert.ok(libPost, "应提交通用库保存");
      assert.equal(libPost.body.feed_rate, 7800, "未拖速度滑杆直接保存必须保留真实超范围速度 7800");
      assert.equal(libPost.body.travel_rate, 3200, "必须原样保留原有 travel_rate");
      assert.equal(libPost.body.pixel_size_mm, 0.12, "必须原样保留原有 pixel_size_mm");
      assert.equal(libPost.body.threshold, 120, "必须原样保留原有 threshold");

      // 没有厚度 + 没试过
      await open("/material-lab?mat=%E7%A9%BA%E7%99%BD%E7%9F%B3%E6%9D%BF");
      await page.getByTestId("material-detail-page").waitFor();
      assert.match(await page.getByTestId("material-thickness-seg").innerText(), /未设厚度/);
      await assertLayoutAndEstop(page, "电脑 1440 没有厚度");
      await snap(page, "07-matd-no-thickness-1440-light.png");

      // 1920 与 960 宽度不溢出且急停可达
      await page.setViewportSize({ width: 1920, height: 1080 });
      await open("/material-lab?mat=%E6%A4%B4%E6%9C%A8");
      await page.getByTestId("material-detail-page").waitFor();
      await assertLayoutAndEstop(page, "电脑 1920 椴木详情");

      await page.setViewportSize({ width: 960, height: 760 });
      await assertLayoutAndEstop(page, "电脑 960 椴木详情");
      await snap(page, "08-matd-basswood-960-light.png");

      assert.deepEqual(st.errors, [], `1440 浅色无异常: ${st.errors.join(" | ")}`);
    } finally {
      await context.close();
    }
  }

  // 1B) 电脑深色 1440：材料详情 + 粗滑杆弹层
  {
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      connected: true,
      theme: "dark",
      viewport: { width: 1440, height: 900 },
      handler: makeHandler(),
    });
    try {
      // 电脑深色 1440
      await open("/material-lab?mat=%E6%A4%B4%E6%9C%A8");
      await page.locator('[data-testid="material-purpose-outline"][data-source-kind="machine"]').waitFor();
      await assertLayoutAndEstop(page, "电脑 1440 深色椴木");
      await snap(page, "09-matd-basswood-1440-dark.png");

      await page.getByTestId("material-purpose-outline").click();
      await page.getByTestId("material-recipe-sheet").waitFor();
      await assertLayoutAndEstop(page, "电脑 1440 深色粗滑杆");
      await snap(page, "10-recipe-slider-1440-dark.png");
      await page.keyboard.press("Escape");

      await open("/material-lab?mat=%E7%A1%85%E8%83%B6%E5%9E%AB");
      await page.getByTestId("material-purpose-raster").filter({ hasText: "7800" }).waitFor();
      await snap(page, "11-matd-custom-notex-1440-dark.png");

      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // 1C) 手机端触屏（390、360、844×390 横屏）：竖滑不误改滑杆、横拖可改、只读手机端不溢且禁用拖动
  {
    const { context, page, st, open } = await openApp(env, {
      kind: "local",
      connected: true,
      theme: "light",
      viewport: PHONES.portrait,
      touch: true,
      handler: makeHandler(),
    });
    try {
      await open("/material-lab?mat=%E6%A4%B4%E6%9C%A8");
      await page.locator('[data-testid="material-purpose-outline"][data-source-kind="machine"]').waitFor();
      await assertLayoutAndEstop(page, "手机 390 椴木详情");
      await snap(page, "12-matd-basswood-phone-390.png");

      await page.getByTestId("material-purpose-outline").click();
      await page.getByTestId("material-recipe-sheet").waitFor();
      const powerInput = page.getByTestId("recipe-power-range");
      // 等弹层动画结束且滑杆能接收触摸，再取坐标。trial 不会点击或改值。
      await powerInput.tap({ trial: true });
      const beforeTouch = await powerInput.inputValue();
      const pBox = await powerInput.boundingBox();
      const cdp = await context.newCDPSession(page);

      // 触屏在滑杆上竖向滑动：页面/弹层可滚动，但绝对不得误改功率数值！
      const sx = Math.round(pBox.x + pBox.width * 0.72);
      const sy = Math.round(pBox.y + pBox.height / 2);
      await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: sx, y: sy, id: 1 }] });
      for (let i = 1; i <= 6; i += 1) {
        await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: sx + 1, y: sy - i * 18, id: 1 }] });
      }
      // 停稳后抬手，避免竖向惯性滚动吞掉下一次横拖。
      await page.waitForTimeout(150);
      await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
      assert.equal(await powerInput.inputValue(), beforeTouch, "触屏竖着滑页面绝不能误改滑杆数值");

      // 滚回顶部露出滑杆后，触屏横向拖动到约 75% → 正确改值
      await page.locator('[data-testid="material-recipe-sheet"] .m-sheet-body').evaluate((el) => { el.scrollTop = 0; });
      await powerInput.tap({ trial: true });
      const pBox2 = await powerInput.boundingBox();
      const hx = Math.round(pBox2.x + pBox2.width * 0.42);
      const hy = Math.round(pBox2.y + pBox2.height / 2);
      await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: hx, y: hy, id: 2 }] });
      for (let i = 1; i <= 6; i += 1) {
        await cdp.send("Input.dispatchTouchEvent", {
          type: "touchMove",
          touchPoints: [{ x: Math.round(hx + i * (pBox2.width * 0.06)), y: hy + 1, id: 2 }],
        });
      }
      await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
      assert.ok(Number(await powerInput.inputValue()) >= 70, `触屏横向拖动滑杆应改值（实际 ${await powerInput.inputValue()}）`);
      await snap(page, "13-recipe-slider-phone-390.png");

      await page.keyboard.press("Escape");
      await page.setViewportSize(PHONES.small);
      await assertLayoutAndEstop(page, "手机 360 椴木详情");

      await page.setViewportSize(PHONES.landscape);
      await assertLayoutAndEstop(page, "手机横屏 844x390 椴木详情");
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // 1D) 只读手机端（remote）：隐藏加厚度、配方滑杆禁用不可拖
  {
    const { context, page, st, open } = await openApp(env, {
      kind: "remote",
      connected: true,
      theme: "light",
      viewport: PHONES.portrait,
      touch: true,
      handler: makeHandler(),
    });
    try {
      await open("/material-lab?mat=%E6%A4%B4%E6%9C%A8");
      await page.locator('[data-testid="material-purpose-outline"][data-source-kind="machine"]').waitFor();
      assert.equal(await page.getByTestId("material-add-thickness-btn").count(), 0, "只读手机端不得显示加厚度按钮");
      await assertLayoutAndEstop(page, "只读手机 390 材料详情");
      await snap(page, "14-matd-readonly-phone-390.png");

      await page.getByTestId("material-purpose-outline").click();
      await page.getByTestId("material-recipe-sheet").waitFor();
      assert.equal(await page.getByTestId("recipe-power-range").isDisabled(), true, "只读端功率滑杆必须禁用");
      assert.equal(await page.getByTestId("recipe-speed-range").isDisabled(), true, "只读端速度滑杆必须禁用");
      assert.equal(await page.getByTestId("recipe-save-btn").isDisabled(), true, "只读端保存按钮必须禁用");
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // ========== 2. AI 生图五态实测（无模型 / 单通道没配 / 生成中 / 失败 / 成功 + 手机两列 + 深色） ==========
  {
    const unbound = { binding_mode: "unbound", readiness: "unconfigured" };
    const readyImg = {
      binding_mode: "registry_ref",
      readiness: "ready",
      provider_id: "ali",
      provider_name: "百炼",
      protocol: "dashscope",
      model: "qwen-image",
      binding_scope: { protocol: "dashscope", canonical_origin: "https://dashscope.aliyuncs.com:443", approved_service_path_prefix: "" },
    };
    let aiMode = "none"; // none | partial | all
    let genMode = "ok"; // ok | fail | hold
    let releaseHold = null;
    const cancelCalls = [];

    const aiHandler = (pathname, body) => {
      if (pathname === "/api/draw/ai-settings") {
        if (aiMode === "none") {
          return { can_edit: true, registry_revision: 1, draw_image: unbound, draw_edit: unbound, draw_text: unbound };
        }
        if (aiMode === "partial") {
          return {
            can_edit: true,
            registry_revision: 2,
            draw_image: readyImg,
            draw_edit: { ...readyImg, readiness: "invalid", model: "z-image-turbo", reason: "仅支持文生图" },
            draw_text: unbound,
          };
        }
        return {
          can_edit: true,
          registry_revision: 3,
          draw_image: readyImg,
          draw_edit: readyImg,
          draw_text: { ...readyImg, model: "qwen-plus" },
        };
      }
      if (pathname === "/api/draw/ai-cancel") {
        cancelCalls.push(body);
        return { cancelled: true };
      }
      if (pathname === "/api/draw/ai-generate") {
        if (genMode === "fail") {
          return { httpStatus: 502, body: { success: false, result: "上游模型服务暂时不可用（502）" } };
        }
        if (genMode === "hold") {
          return new Promise((resolve) => {
            releaseHold = () => resolve({ preset: body.preset, layer: "image", size: { width_mm: 50, height_mm: 50 }, output: { kind: "bitmap", image_data_url: PNG_16, original_data_url: PNG_16, width_px: 8, height_px: 8 }, warnings: [] });
          });
        }
        return {
          preset: body.preset || "line_art",
          layer: "image",
          size: { width_mm: 50, height_mm: 40 },
          output: { kind: "bitmap", image_data_url: PNG_16, original_data_url: PNG_16, width_px: 8, height_px: 8 },
          warnings: [],
        };
      }
      return null;
    };

    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      connected: true,
      theme: "light",
      viewport: { width: 1440, height: 900 },
      handler: aiHandler,
    });
    try {
      await open("/draw");
      await page.locator("#draw-keepalive canvas.interactive").waitFor({ state: "visible", timeout: 15_000 });

      // 2A) 没有模型：首屏展示 6 张样图（3 列）+ 宽度约 820 + 未配置告警与一键「去配置」+ 费用提示
      await page.locator("#draw-ai-generate-btn").click();
      await page.locator("#draw-ai-modal").waitFor({ state: "visible" });
      await page.locator("#draw-ai-not-ready").waitFor({ state: "visible" });
      await page.locator("#draw-ai-setup-btn").waitFor({ state: "visible" });
      const modalW = (await page.locator("#draw-ai-modal").boundingBox()).width;
      assert.ok(modalW >= 780 && modalW <= 840, `电脑端 AI 生图弹窗应约 820 宽（实际 ${modalW}）`);
      const colLefts = await page.locator("[data-draw-ai-preset]").evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().left)));
      assert.equal(new Set(colLefts).size, 3, "电脑端六种风格卡应为 3 列");
      assert.match(await page.locator("#draw-ai-footer-model").innerText(), /描述会发送给绑定的模型，可能产生费用/);
      await assertLayoutAndEstop(page, "AI 生图无模型 1440");
      await snap(page, "15-ai-no-model-1440-light.png");

      // 切换风格卡：下方说明与落层同步变化
      await page.locator("#draw-ai-preset-cut_silhouette").click();
      assert.match(await page.locator("#draw-ai-style-hint").innerText(), /切割层/);
      await page.locator("#draw-ai-preset-line_art").click();
      assert.match(await page.locator("#draw-ai-style-hint").innerText(), /图片雕刻层/);
      await page.locator("#draw-ai-centerline").click();
      assert.match(await page.locator("#draw-ai-style-hint").innerText(), /线条雕刻层/);

      // 2B) 一个通道没配（生图就绪、改图失效、文字未配）：底栏只报当前生图通道，三通道状态在「换模型」里
      aiMode = "partial";
      await page.locator('#draw-ai-modal button[aria-label="关闭 AI 生图"]').click();
      await page.locator("#draw-ai-generate-btn").click();
      await page.locator("#draw-ai-footer-model").filter({ hasText: "百炼" }).waitFor();
      const partialFoot = await page.locator("#draw-ai-footer-model").innerText();
      assert.match(partialFoot, /用百炼（qwen-image）生图/);
      assert.match(partialFoot, /描述会发送给绑定的模型，可能产生费用/);
      assert.doesNotMatch(partialFoot, /改图配置失效/);
      assert.doesNotMatch(partialFoot, /文字未设置/);
      await snap(page, "16-ai-partial-channel-1440-light.png");

      await page.locator("#draw-ai-switch-model-btn").click();
      await page.locator("#draw-ai-model-bar").waitFor({ state: "visible" });
      assert.equal(await page.locator("#draw-ai-channel-draw_image").getAttribute("data-channel-ready"), "true");
      assert.equal(await page.locator("#draw-ai-channel-draw_edit").getAttribute("data-channel-ready"), "false");
      assert.equal(await page.locator("#draw-ai-channel-draw_text").getAttribute("data-channel-ready"), "false");
      assert.match(await page.locator("#draw-ai-channel-draw_edit").innerText(), /z-image-turbo · 配置失效/);
      assert.match(await page.locator("#draw-ai-channel-draw_text").innerText(), /未设置/);
      await snap(page, "17-ai-channels-expanded-1440-light.png");
      await page.locator("#draw-ai-config-collapse").click();

      // 2C) 生成中 + 取消
      aiMode = "all";
      await page.locator('#draw-ai-modal button[aria-label="关闭 AI 生图"]').click();
      await page.locator("#draw-ai-generate-btn").click();
      await page.waitForFunction(() => {
        const t = document.querySelector("#draw-ai-footer-model")?.textContent || "";
        return t.includes("用百炼（qwen-image）生图") && !t.includes("改图配置失效");
      });
      await snap(page, "18-ai-ready-1440-light.png");

      genMode = "hold";
      await page.locator("#draw-ai-prompt").fill("一只坐着的柴犬");
      await page.locator("#draw-ai-generate").click();
      await page.locator("#draw-ai-cancel").waitFor({ state: "visible" });
      assert.equal(await page.locator("#draw-ai-switch-model-btn").isDisabled(), true, "生成中不得切换模型");
      await page.locator("#draw-ai-cancel").click();
      await page.locator("#draw-ai-message").filter({ hasText: "已取消等待" }).waitFor();
      releaseHold?.();
      await waitUntil(() => cancelCalls.length > 0, "点取消应通知后端取消生图");
      assert.equal(cancelCalls.length, 1, "点一次取消只通知一次");

      // 2D) 失败态
      genMode = "fail";
      await page.locator("#draw-ai-generate").click();
      await page.locator("#draw-ai-message").filter({ hasText: "生成失败" }).waitFor();
      assert.match(await page.locator("#draw-ai-message").innerText(), /502/);

      // 2E) 成功态
      genMode = "ok";
      await page.locator("#draw-ai-generate").click();
      await page.locator("[data-result-id]").first().waitFor({ state: "visible" });
      assert.match(await page.locator("#draw-ai-generate").innerText(), /再来一张/);
      await page.locator("#draw-ai-results").scrollIntoViewIfNeeded();
      await snap(page, "19-ai-success-1440-light.png");

      // 960 最小桌面宽度验证
      await page.setViewportSize({ width: 960, height: 760 });
      await assertLayoutAndEstop(page, "AI 生图 960 宽");

      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // 2F) AI 生图深色 1440 & 手机 390 两列截图
  for (const cfg of [
    { kind: "desktop", theme: "dark", viewport: { width: 1440, height: 900 }, touch: false, shot: "20-ai-ready-1440-dark.png", expectCols: 3 },
    { kind: "local", theme: "light", viewport: PHONES.portrait, touch: true, shot: "21-ai-ready-phone-390.png", expectCols: 2 },
  ]) {
    const { context, page, st, open } = await openApp(env, cfg);
    try {
      await open("/draw");
      await page.locator("#draw-keepalive canvas.interactive").waitFor({ state: "visible", timeout: 15_000 });
      await page.locator("#draw-ai-generate-btn").click();
      await page.locator("#draw-ai-modal").waitFor({ state: "visible" });
      const cols = await page.locator("[data-draw-ai-preset]").evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().left)));
      assert.equal(new Set(cols).size, cfg.expectCols, `${cfg.shot} 风格卡列数`);
      await assertLayoutAndEstop(page, cfg.shot);
      await snap(page, cfg.shot);
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }
} finally {
  await env.close();
}

// ========== 3. embedded={true} 在 720px 与 900px 宽右栏内实测与截图 ==========
{
  const { local, page, close } = await openTestPage({ viewport: { width: 1200, height: 860 } });
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  try {
    await registerFixtureMount(page, async ({ React, createRoot, rootEl }, { materials, machine }) => {
      document.documentElement.setAttribute("data-theme", "light");
      document.body.className = "m-ui";
      const { MaterialDetailPage } = await import("/src/features/materials/MaterialDetailPage.jsx");
      const lib = {
        materials,
        ready: true,
        loaded: true,
        error: "",
        retrying: false,
        readOnly: false,
        retry: async () => {},
        reload: async () => {},
        deleteMaterial: async () => ({ ok: true }),
      };
      const mach = {
        registeredMachine: machine,
        target: machine.target,
        machineLabel: machine.display_name,
        refreshMachines: async () => {},
        setMachines: () => {},
      };
      createRoot(rootEl).render(
        React.createElement(
          "div",
          { style: { padding: "24px", background: "var(--m-bg)", minHeight: "100vh" } },
          React.createElement(
            "div",
            { id: "embed-host", style: { width: "720px", margin: "0 auto" } },
            React.createElement(MaterialDetailPage, {
              name: "椴木",
              embedded: true,
              onBack: () => {},
              library: lib,
              machine: mach,
            }),
          ),
        ),
      );
    }, { materials: buildRichMaterials(), machine: REGISTERED_MACHINES.machines[0] });

    await page.goto(new URL(FIXTURE_SHELL_PATH, local).href, { waitUntil: "domcontentloaded" });
    await page.getByTestId("material-detail-page").waitFor();
    assert.equal(await page.getByTestId("material-detail-back").count(), 0, "embedded 模式不显示返回链接");
    assert.equal(await page.locator("h1").count(), 0, "embedded 模式不显示外层 h1");

    for (const width of [720, 900]) {
      await page.locator("#embed-host").evaluate((el, w) => { el.style.width = `${w}px`; }, width);
      const overflow = await page.locator("#embed-host").evaluate((el) => el.scrollWidth - el.clientWidth);
      assert.ok(overflow <= 1, `embedded ${width}px 宽不得横向溢出（overflow=${overflow}）`);
      const cardLefts = await page.locator('[data-testid^="material-purpose-"]').evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().left)));
      assert.equal(new Set(cardLefts).size, 2, `embedded ${width}px 宽保持两列刻法卡片`);
      await snap(page, `22-matd-embedded-${width}.png`);
    }
    assert.deepEqual(errors, []);
  } finally {
    await close();
  }
}

console.log("PARTS_V7_BROWSER_TEST=PASS");
