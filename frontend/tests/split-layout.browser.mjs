// 电脑端左右两栏布局（设备、设置、材料）、位置图诚实度、键盘无障碍与多宽度急停浏览器回归。
// Run: node scripts/test-frontend-browser.mjs tests/split-layout.browser.mjs（仓库根目录）
import assert from "node:assert/strict";
import { PHONES, openApp, openAppEnv } from "./_appFixture.mjs";
import { trackApiRequests, waitUntil } from "./_harness.mjs";

async function assertCleanLayoutAndEstop(page, label) {
  const res = await page.evaluate(() => {
    const INSET = 5;
    const estop = document.getElementById("nav-estop");
    if (!estop) return { ok: false, reason: "缺少 #nav-estop" };
    const r = estop.getBoundingClientRect();
    const pts = [
      [r.left + r.width / 2, r.top + r.height / 2],
      [r.left + INSET, r.top + INSET],
      [r.right - INSET, r.top + INSET],
      [r.left + INSET, r.bottom - INSET],
      [r.right - INSET, r.bottom - INSET],
    ];
    const estopHit = pts.every(([x, y]) => {
      if (x <= 0 || y <= 0 || x >= window.innerWidth || y >= window.innerHeight) return false;
      const top = document.elementFromPoint(x, y);
      return Boolean(top && estop.contains(top));
    });
    return {
      ok: estopHit && document.documentElement.scrollWidth <= window.innerWidth + 1,
      estopHit,
      overflowX: document.documentElement.scrollWidth > window.innerWidth + 1,
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth,
    };
  });
  assert.equal(res.estopHit, true, `${label}：急停中心与四角必须全部可点`);
  assert.equal(res.overflowX, false, `${label}：不得横向溢出（${res.scrollWidth} > ${res.innerWidth}）`);
}

async function assertInFirstFold(page, locator, label) {
  await locator.waitFor({ state: "visible", timeout: 10_000 });
  const box = await locator.boundingBox();
  const vh = await page.evaluate(() => window.innerHeight);
  assert.ok(box && box.y >= 0 && box.y + Math.min(box.height, 40) <= vh, `${label}：应在首屏可见（y=${box?.y}, vh=${vh}）`);
}

const env = await openAppEnv();
try {
  // ========== 1. 电脑 1440：三页签两栏、地址不改写、高亮、返回不打转、刷新、深层、左栏常驻与键盘 ==========
  {
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "light",
      homing: true,
      live: { state: "Idle", mpos: [40, 80, 0], wpos: [12.5, 34, 0], raw: "<Idle|MPos:40,80,0|WPos:12.5,34,0>" },
      handler: (p) => {
        if (p === "/api/device/link-check") return { targets: {} };
        return null;
      },
    });
    try {
      const settled = trackApiRequests(page);
      // --- 1a. 设备页签：/device 不改地址，右栏直接显示雕刻机 + 真实落点位置图 ---
      await open("/device");
      await page.locator('[data-split="true"]').waitFor();
      assert.equal(new URL(page.url()).pathname, "/device", "/device 不得自动改写地址");
      await page.locator('[data-page="laser"]').waitFor();
      assert.equal(await page.getByTestId("device-entry-laser").getAttribute("aria-current"), "page");
      assert.equal(await page.locator('[data-page="laser"] .m-link-back').count(), 0, "第二层雕刻机不显示返回设备");
      await assertCleanLayoutAndEstop(page, "1440 设备雕刻机");

      // 位置图：真行程 + 真 mpos 才画十字落点；点图不触发任何安全动作
      const bed = page.getByTestId("laser-bed-map");
      await bed.waitFor();
      await waitUntil(async () => await bed.getAttribute("data-bed-has-marker") === "true", "真行程与真机器坐标应画落点");
      await page.getByTestId("laser-bed-marker").waitFor();
      await page.getByTestId("laser-bed-origin").waitFor();
      await settled();
      const safeBefore = st.posts.filter((p) => p.path === "/api/safe-action").length;
      await bed.click({ position: { x: 80, y: 80 } });
      assert.equal(st.posts.filter((p) => p.path === "/api/safe-action").length, safeBefore, "位置图只看不能点着移动");

      // 点击左栏每一项：小智 → 摄像头 → 立体看看 → 雕刻机
      await page.getByTestId("device-entry-voice").click();
      await page.locator('[data-page="voice"]').waitFor();
      assert.equal(new URL(page.url()).pathname, "/device/voice");
      assert.equal(await page.getByTestId("device-entry-voice").getAttribute("aria-current"), "page");
      assert.equal(await page.locator('[data-page="voice"] .m-link-back').count(), 0, "第二层小智不显示返回设备");
      await assertCleanLayoutAndEstop(page, "1440 设备小智");

      await page.getByTestId("device-entry-camera").click();
      await page.locator("#camera-page").waitFor();
      assert.equal(new URL(page.url()).pathname, "/device/camera");
      assert.equal(await page.getByTestId("device-entry-camera").getAttribute("aria-current"), "page");
      assert.equal(await page.locator("#camera-page .m-link-back").count(), 0, "第二层摄像头不显示返回设备");
      await assertCleanLayoutAndEstop(page, "1440 设备摄像头");

      await page.getByTestId("device-entry-twin").click();
      await page.getByTestId("twin-sheet").waitFor({ timeout: 20_000 });
      assert.equal(new URL(page.url()).pathname, "/device/twin");
      assert.equal(await page.getByTestId("device-entry-twin").getAttribute("aria-current"), "page");
      await assertCleanLayoutAndEstop(page, "1440 设备立体看看");

      // 浏览器返回键逐步后退，不来回打转
      await page.goBack();
      await page.locator("#camera-page").waitFor();
      assert.equal(new URL(page.url()).pathname, "/device/camera");
      await page.goBack();
      await page.locator('[data-page="voice"]').waitFor();
      assert.equal(new URL(page.url()).pathname, "/device/voice");
      await page.goBack();
      await page.locator('[data-page="laser"]').waitFor();
      assert.equal(new URL(page.url()).pathname, "/device");

      // 直接打开深层地址 /device/voice/model、/device/laser/fix
      // 通用布局夹具对小智命令返回 null，补齐模型页渲染所需的只读状态。
      await page.addInitScript(() => {
        const core = window.__TAURI__.core;
        const invoke = core.invoke;
        core.invoke = async (command, ...args) => {
          if (command === "voice_status") return { mode: "builtin", settings: {} };
          if (command === "voice_builtin_status") return { local: { settings: {}, models: [] }, registry_bindings: {} };
          return invoke(command, ...args);
        };
      });
      await open("/device/voice/model");
      await page.locator('[data-voice-page="model"]').waitFor();
      await page.locator("#voice-group-schemes").waitFor();
      assert.ok(await page.locator("#voice-group-schemes").evaluate((el) =>
        el.clientWidth === el.closest(".m-page-in").clientWidth), "模型页填满小智右栏");
      assert.equal(await page.getByTestId("device-entry-voice").getAttribute("aria-current"), "page", "深层页左栏仍亮小智");
      assert.equal(await page.locator('[data-page="voice"] .m-link-back').count(), 1, "第三层保留返回链接");
      await page.reload({ waitUntil: "domcontentloaded" });
      await page.locator('[data-voice-page="model"]').waitFor();
      assert.equal(await page.getByTestId("device-entry-voice").getAttribute("aria-current"), "page");

      await open("/device/laser/fix");
      await page.getByTestId("fine-cal-page").waitFor();
      assert.equal(await page.getByTestId("device-entry-laser").getAttribute("aria-current"), "page");
      assert.equal(await page.getByTestId("fine-cal-back").count(), 1, "/device/laser/fix 保留返回雕刻机");

      // 键盘走设备左栏（ArrowDown / Enter 不丢焦点，aria-current 同步更新）
      const laserNav = page.getByTestId("device-entry-laser");
      await laserNav.focus();
      await page.keyboard.press("ArrowDown");
      assert.equal(await page.evaluate(() => document.activeElement?.dataset?.testid), "device-entry-voice");
      await page.keyboard.press("Enter");
      await page.locator('[data-page="voice"]').waitFor();
      assert.equal(await page.getByTestId("device-entry-voice").getAttribute("aria-current"), "page");
      assert.equal(await page.evaluate(() => document.activeElement?.dataset?.testid), "device-entry-voice", "键盘切右栏不抢左栏焦点");

      // --- 1b. 设置页签：/settings 右栏直接显示“常用”，旧地址 /settings/out 与深层 /settings/advanced/checkup 都通 ---
      await open("/settings");
      await page.locator('[data-split="true"]').waitFor();
      assert.equal(new URL(page.url()).pathname, "/settings", "/settings 不改写地址");
      await page.getByTestId("settings-theme-segmented").waitFor();
      assert.equal(await page.getByTestId("settings-entry-general").getAttribute("aria-current"), "page");
      await assertCleanLayoutAndEstop(page, "1440 设置常用");

      // 列表说明字号 ≥ 14px，普通列表行图标浅灰底深色图标
      const fontAndTile = await page.evaluate(() => {
        const sub = document.querySelector(".m-row-t small");
        return { subPx: sub ? parseFloat(getComputedStyle(sub).fontSize) : 0 };
      });
      assert.ok(fontAndTile.subPx >= 14, `说明字号应调大到 14px，实际 ${fontAndTile.subPx}`);

      for (const [testId, expectedPath] of [
        ["settings-entry-phone", "/settings/phone"],
        ["settings-entry-ai", "/settings/ai"],
        ["settings-entry-update", "/settings/update"],
        ["settings-entry-advanced", "/settings/advanced"],
      ]) {
        await page.getByTestId(testId).click();
        assert.equal(new URL(page.url()).pathname, expectedPath);
        assert.equal(await page.getByTestId(testId).getAttribute("aria-current"), "page");
        assert.equal(await page.locator('[data-page="settings-sub"] .m-link-back').count(), 0, `${expectedPath} 第二层不显示返回设置`);
        await assertCleanLayoutAndEstop(page, `1440 ${expectedPath}`);
      }
      await page.reload({ waitUntil: "domcontentloaded" });
      assert.equal(new URL(page.url()).pathname, "/settings/advanced");
      assert.equal(await page.getByTestId("settings-entry-advanced").getAttribute("aria-current"), "page");

      await open("/settings/out");
      assert.equal(await page.getByTestId("settings-entry-general").getAttribute("aria-current"), "page", "/settings/out 左栏高亮常用");
      await page.reload({ waitUntil: "domcontentloaded" });
      await page.getByTestId("settings-export-location").waitFor();
      assert.ok(await page.locator('[data-testid="settings-export-location"]').evaluate((el) => parseFloat(getComputedStyle(el).marginTop) > 0), "分组标题与上一组留有间距");
      assert.equal(await page.getByTestId("settings-entry-out").count(), 0);
      assert.equal(await page.locator('[data-page="settings"] .m-link-back').count(), 0, "导出位置并入常用");

      await open("/settings/advanced/checkup");
      assert.equal(await page.getByTestId("settings-entry-advanced").getAttribute("aria-current"), "page", "深层工具左栏高亮高级");
      assert.equal(await page.locator('[data-page="settings-sub"] .m-link-back').count(), 1, "深层工具保留返回高级");

      // --- 1c. 材料页签：/material-lab 右栏直接显示第一个材料，左栏切换不重建，搜索词跨切换与切宽均保留 ---
      await open("/material-lab");
      await page.getByTestId("material-detail-page").waitFor();
      assert.equal(await page.evaluate(() => `${location.pathname}${location.search}`), "/material-lab", "/material-lab 不改写地址");
      assert.equal(await page.getByTestId("material-detail-page").getAttribute("data-material-name"), "椴木");
      assert.equal(await page.locator('[data-testid="material-item"][data-material-name="椴木"]').getAttribute("aria-current"), "page");
      await assertCleanLayoutAndEstop(page, "1440 材料");

      // 标记左栏搜索框 DOM 引用，切材料后确认同一个节点未重建、搜索词保留
      const search = page.getByTestId("materials-search-input");
      await search.fill("亚");
      await page.evaluate(() => {
        window.__matSearchEl = document.querySelector('[data-testid="materials-search-input"]');
      });
      await page.locator('[data-testid="material-item"][data-material-name="亚克力"]').click();
      await page.locator('[data-testid="material-detail-page"][data-material-name="亚克力"]').waitFor();
      assert.equal(await search.inputValue(), "亚", "切材料后搜索词保留");
      assert.equal(
        await page.evaluate(() => window.__matSearchEl === document.querySelector('[data-testid="materials-search-input"]')),
        true,
        "切换右栏时左栏绝不重建",
      );

      // 刷新停在亚克力，再切宽 820（单列）→ 1440（两栏）不丢搜索词
      await page.reload({ waitUntil: "domcontentloaded" });
      await page.locator('[data-testid="material-detail-page"][data-material-name="亚克力"]').waitFor();
      assert.equal(await page.locator('[data-testid="material-item"][data-material-name="亚克力"]').getAttribute("aria-current"), "page");

      await search.fill("椴");
      await page.setViewportSize({ width: 820, height: 760 });
      await page.locator('[data-split="true"]').waitFor({ state: "detached" });
      await page.setViewportSize({ width: 1440, height: 900 });
      await page.locator('[data-split="true"]').waitFor();
      assert.equal(await page.getByTestId("materials-search-input").inputValue(), "椴", "切宽回两栏搜索词仍保留");

      // 960 窄桌面与 1920 宽屏：两栏不溢出，急停可点，960 左栏缩至约 232px
      await search.fill("");
      await open("/device/laser");
      for (const [w, h, expectSideMax] of [[960, 640, 250], [1920, 1080, 310]]) {
        await page.setViewportSize({ width: w, height: h });
        await page.locator('[data-split="true"]').waitFor();
        const sideW = await page.locator(".m-split-side").evaluate((el) => el.getBoundingClientRect().width);
        assert.ok(sideW >= 220 && sideW <= expectSideMax, `${w}px 左栏宽应在合理范围，实际 ${sideW}`);
        await assertCleanLayoutAndEstop(page, `${w}×${h} 雕刻机`);
      }

      assert.deepEqual(st.errors, [], "场景 1 全程无异常");
    } finally {
      await context.close();
    }
  }

  // ========== 2. 告警、待确认停稳、气泵未关、断线：首屏红卡 + 左栏红图标 + 位置图不猜落点 ==========
  {
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      theme: "dark",
      live: { state: "Alarm", wpos: [12, 34, 0], raw: "<Alarm|WPos:12,34,0>" },
      jobs: [{
        job_id: "job-halt-1",
        workflow_id: "wf-halt-1",
        state: "unknown",
        target: "192.0.2.10:23",
        can_acknowledge_stop: true,
      }],
      airOff: [{
        job_id: "job-air-1",
        target: "192.0.2.10:23",
        manual_air_off_hint: "任务已结束，请到机器旁手动关闭外接气泵。",
      }],
    });
    try {
      await open("/device");
      const laserNav = page.getByTestId("device-entry-laser");
      await laserNav.waitFor();
      await waitUntil(() => laserNav.evaluate((el) => el.classList.contains("is-bad")), "异常态左栏雕刻机圆图标必须为红");
      const emergencyBar = page.locator("#emergency-alert-bar");
      await assertInFirstFold(page, emergencyBar, "顶部唯一紧急红条");
      assert.match(await emergencyBar.innerText(), /停机结果未确认|已经按了急停/);
      await page.getByTestId("emergency-more-toggle").filter({ hasText: "还有 2 条" }).waitFor();
      assert.equal(await page.locator('[data-testid="device-alert-air"], [data-testid="device-alert-halt"], [data-testid="device-alert-alarm"]').count(), 0, "设备页不再重复渲染旧三类红卡");
      assert.equal(await page.locator("#job-progress-dock").count(), 0, "仅停稳/气泵/报警态不自动弹开任务面板遮住设备页");
      // 只给 wpos 无 mpos，位置图绝不画十字落点
      assert.equal(await page.getByTestId("laser-bed-map").getAttribute("data-bed-has-marker"), "false", "只有 wpos 不得画落点");
      assert.equal(await page.getByTestId("laser-bed-marker").count(), 0);
      await assertCleanLayoutAndEstop(page, "深色告警态首屏");
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // ========== 3. 断线与空材料库：不画旧位置、空材料库显示添加引导 ==========
  {
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      connected: false,
      handler: (p) => {
        if (p.endsWith("/material-lab/bootstrap")) {
          return { materials: { power_scale: 1000, materials: {} } };
        }
        return null;
      },
    });
    try {
      await open("/device");
      assert.equal(await page.getByTestId("laser-bed-map").getAttribute("data-bed-has-marker"), "false", "断线绝不画落点");
      await page.getByRole("button", { name: "自动找机器", exact: true }).waitFor();

      await open("/material-lab");
      assert.equal(new URL(page.url()).pathname, "/material-lab");
      await page.locator(".m-split-pane").getByRole("button", { name: "添加一种材料", exact: true }).waitFor();
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // ========== 4. 手机竖屏 390/360 与横屏 844×390：必须保持单列，绝不进入两栏 ==========
  for (const vpName of ["portrait", "small", "landscape"]) {
    const { context, page, st, open } = await openApp(env, {
      kind: "local",
      viewport: PHONES[vpName],
      touch: true,
    });
    try {
      for (const routePath of ["/device", "/settings", "/material-lab"]) {
        await open(routePath);
        assert.equal(await page.locator('[data-split="true"]').count(), 0, `${vpName} ${routePath} 必须保持单列`);
        await assertCleanLayoutAndEstop(page, `${vpName} ${routePath}`);
      }
      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  // ========== 5. 旧地址跳转（测试卡/读卡/校准归口）与 24 种材料左栏固定底栏验证 ==========
  {
    const manyMaterials = {
      椴木: { thicknesses: { 3: { engrave: { raster: { laser_max_power: 400, feed_rate: 1500, passes: 1 } } }, 5: { engrave: { raster: { laser_max_power: 500, feed_rate: 1300, passes: 1 } } } } },
      亚克力: { thicknesses: { 3: { engrave: { raster: { laser_max_power: 520, feed_rate: 1400, passes: 1 } } }, 5: { engrave: { raster: { laser_max_power: 620, feed_rate: 1100, passes: 1 } } } } },
    };
    for (let i = 3; i <= 24; i += 1) {
      manyMaterials[`测试木板 ${String(i).padStart(2, "0")}`] = {
        thicknesses: { 3: { engrave: { raster: { laser_max_power: 400, feed_rate: 1500, passes: 1 } } } },
      };
    }
    const { context, page, st, open } = await openApp(env, {
      kind: "desktop",
      viewport: { width: 1440, height: 900 },
      handler: (p) => {
        if (p.endsWith("/material-lab/bootstrap")) {
          return { materials: { power_scale: 1000, materials: manyMaterials } };
        }
        if (p.includes("/material-lab/calibrations")) {
          return { calibrations: [] };
        }
        return null;
      },
    });
    try {
      // 5a. 旧地址 /settings/advanced/card → /material-lab 并弹出综合测试卡试刻（不自动生成发机），刷新不重复弹
      await open("/settings/advanced/card");
      await page.locator('[data-testid="test-burn-sheet"][data-test-step="0"][data-history-mode="false"]').waitFor({ timeout: 10_000 });
      assert.equal(new URL(page.url()).pathname, "/material-lab", "旧测试卡地址必须替换跳转到 /material-lab");
      assert.equal(await page.getByTestId("test-burn-laser-class").count(), 1);
      await page.reload({ waitUntil: "domcontentloaded" });
      await page.getByTestId("material-detail-page").waitFor();
      assert.equal(await page.getByTestId("test-burn-sheet").count(), 0, "刷新后不得反复弹出试刻");

      // 5b. 旧地址 /settings/advanced/read → /material-lab 并直接进入读以前刻过的卡，刷新不重复弹
      await open("/settings/advanced/read");
      await page.locator('[data-testid="test-burn-sheet"][data-history-mode="true"]').waitFor({ timeout: 10_000 });
      assert.equal(new URL(page.url()).pathname, "/material-lab", "旧读卡地址必须替换跳转到 /material-lab");
      await page.getByTestId("card-read-empty").waitFor();
      await page.reload({ waitUntil: "domcontentloaded" });
      await page.getByTestId("material-detail-page").waitFor();
      assert.equal(await page.getByTestId("test-burn-sheet").count(), 0, "刷新后不得反复弹出读卡");

      // 5c. 24 种材料左栏：底部操作固定在首屏可见，滚动到底最后一项不被底栏遮挡
      const sideCheck = await page.evaluate(() => {
        const scroll = document.querySelector('[data-testid="materials-side-scroll"]');
        const foot = document.querySelector('[data-testid="materials-side-actions"]');
        const items = [...document.querySelectorAll('[data-testid="material-item"]')];
        const last = items[items.length - 1];
        scroll.scrollTop = scroll.scrollHeight;
        const scrollRect = scroll.getBoundingClientRect();
        const footRect = foot.getBoundingClientRect();
        const lastRect = last.getBoundingClientRect();
        return {
          count: items.length,
          scrollable: scroll.scrollHeight > scroll.clientHeight,
          footBottom: footRect.bottom,
          footTop: footRect.top,
          scrollBottom: scrollRect.bottom,
          lastBottom: lastRect.bottom,
          innerHeight: window.innerHeight,
        };
      });
      assert.equal(sideCheck.count, 24);
      assert.equal(sideCheck.scrollable, true, "24 种材料列表应可独立滚动");
      assert.ok(sideCheck.footBottom <= sideCheck.innerHeight, `底部操作应留在首屏（bottom=${sideCheck.footBottom}, vh=${sideCheck.innerHeight}）`);
      assert.ok(sideCheck.lastBottom <= sideCheck.footTop + 1, `列表最后一项不得被固定底栏遮挡（last=${sideCheck.lastBottom}, footTop=${sideCheck.footTop}）`);

      // 5d. 材料页点「让它刻得更准」带上当前材料与厚度跳到 /device/laser/fix，返回回到材料
      await page.locator('[data-testid="material-item"][data-material-name="亚克力"]').click();
      await page.locator('[data-testid="material-detail-page"][data-material-name="亚克力"]').waitFor();
      await page.getByTestId("materials-fine-cal-btn").click();
      await page.getByTestId("fine-cal-page").waitFor();
      const fixUrl = new URL(page.url());
      assert.equal(fixUrl.pathname, "/device/laser/fix");
      assert.equal(fixUrl.searchParams.get("mat"), "亚克力");
      assert.equal(fixUrl.searchParams.get("thick"), "3");
      assert.equal(fixUrl.searchParams.get("from"), "materials");
      assert.equal(await page.getByTestId("fine-cal-page").getAttribute("data-cal-material"), "亚克力");
      assert.match(await page.getByTestId("fine-cal-back").innerText(), /材料/);
      await page.getByTestId("fine-cal-back").click();
      await page.locator('[data-testid="material-detail-page"][data-material-name="亚克力"]').waitFor();
      assert.equal(new URL(page.url()).pathname, "/material-lab");

      // 5e. 旧地址 /material-lab?view=fix&mat=亚克力&thick=5 跳转到 /device/laser/fix 且保留参数
      await open("/material-lab?view=fix&mat=%E4%BA%9A%E5%85%8B%E5%8A%9B&thick=5");
      await page.getByTestId("fine-cal-page").waitFor();
      const redirectedUrl = new URL(page.url());
      assert.equal(redirectedUrl.pathname, "/device/laser/fix");
      assert.equal(redirectedUrl.searchParams.get("mat"), "亚克力");
      assert.equal(redirectedUrl.searchParams.get("thick"), "5");
      assert.equal(await page.getByTestId("fine-cal-page").getAttribute("data-cal-thickness"), "5");

      assert.deepEqual(st.errors, []);
    } finally {
      await context.close();
    }
  }

  console.log("SPLIT_LAYOUT_BROWSER_TEST=PASS");
} finally {
  await env.close();
}
