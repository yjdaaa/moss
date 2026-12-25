// 电脑端误导状态、遮挡与重复按钮（r136，2026-12-24 用户确认）真实浏览器实测：
// 1. 材料库读取失败：不冒充“0 种 / 为空”，写入入口停用，重试成功后恢复；真正为空时提示不变。
// 2. 创作画板抽屉（悬浮 / 固定）打开时，工具栏每个工具与「更多工具」菜单项都点得到。
// 3. 「刀路与发送」打开时底部药丸不重复生成 / 发送，手机宽度下按钮仍在抽屉里。
// 4. 语音状态胶囊：正常为绿，未连接 / 读取失败 / 待批准 / 等待连接都不是绿。
// Run: node scripts/test-frontend-browser.mjs tests/desktop-clarity.browser.mjs（仓库根目录）
import assert from "node:assert/strict";
import { FIXTURE_SHELL_PATH, openTestPage, registerFixtureMount } from "./_harness.mjs";

const { context, page, local, close } = await openTestPage({ viewport: { width: 1280, height: 760 } });
const errors = [];
page.on("pageerror", (error) => errors.push(String(error)));
const library = { mode: "fail" };
const manageCalls = [];

try {
  await context.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    const json = (body, status = 200) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) });
    if (url.pathname === "/v1/material-lab/bootstrap") {
      if (library.mode === "fail") return json({ success: false, result: "数据库被占用" }, 500);
      const materials = library.mode === "empty"
        ? {}
        : { 椴木: { aliases: [], thicknesses: { 3: { engrave: { raster: { laser_max_power: 777, feed_rate: 1234, passes: 1, pixel_size_mm: 0.1 } } } } } };
      return json({ success: true, result: { materials: { power_scale: 1000, materials } } });
    }
    if (url.pathname === "/api/material-lab/manage") manageCalls.push(route.request().postData());
    if (url.pathname.startsWith("/api/") || url.pathname.startsWith("/v1/")) {
      return json({ success: true, result: { approvals: [], items: [], workflows: [], materials: [], jobs: [] } });
    }
    if (url.origin === new URL(local).origin) return route.continue();
    return route.abort("blockedbyclient");
  });

  // ---- 1. 材料库读取失败 ----
  await page.goto(new URL("material-lab", local).href, { waitUntil: "domcontentloaded" });
  const alert = page.locator('.material-lab-page [role="alert"]');
  await alert.waitFor({ timeout: 20_000 });
  const lab = page.locator(".material-lab-page");
  assert.match(await alert.innerText(), /数据库被占用/);
  assert.doesNotMatch(await lab.innerText(), /共 0 种材料|材料库为空/, "读取失败不能说成材料库是空的");
  const newBtn = lab.getByRole("button", { name: "新建", exact: true });
  const saveBtn = page.locator("#lab-save-params");
  assert.equal(await newBtn.isDisabled(), true, "读取失败时停用新建");
  assert.equal(await saveBtn.isDisabled(), true, "读取失败时表单是默认值，停用保存以免盖掉真实参数");
  assert.equal(await lab.locator('input[type="file"]').isDisabled(), true, "读取失败时停用导入");
  await page.locator("#lab-load-retry").click();
  await alert.waitFor();
  assert.equal(await saveBtn.isDisabled(), true, "重试仍失败时保持停用");

  library.mode = "ok";
  await page.locator("#lab-load-retry").click();
  await alert.waitFor({ state: "detached" });
  assert.match(await lab.innerText(), /共 1 种材料/);
  assert.equal(await page.locator("#lab-max-power").inputValue(), "77.7", "重试成功后换成库里的真实参数");
  assert.equal(await newBtn.isEnabled(), true);
  assert.equal(await saveBtn.isEnabled(), true);
  assert.equal(await lab.locator('input[type="file"]').isEnabled(), true);
  assert.deepEqual(manageCalls, [], "全程没有写材料库");

  // 标定向导：六步标题同一行，点别的步骤仍能展开
  const headTops = await page.locator(".lab-wizard-step-head").evaluateAll((els) => els.map((el) => Math.round(el.getBoundingClientRect().top)));
  assert.equal(headTops.length, 6);
  assert.equal(new Set(headTops).size, 1, "1280 宽下六步标题并成一行");
  await page.locator('[aria-controls="lab-wizard-body-kerf"]').click();
  await page.locator("#lab-wizard-body-kerf").waitFor();
  assert.equal(await page.locator(".lab-wizard-body").count(), 1, "只展开一步");

  library.mode = "empty";
  await page.reload({ waitUntil: "domcontentloaded" });
  await lab.getByText("当前材料库为空，可点击右上角新建或导入").waitFor({ timeout: 20_000 });
  assert.match(await lab.innerText(), /共 0 种材料/);
  assert.equal(await newBtn.isEnabled(), true, "真正为空时可以新建");

  // ---- 2 / 3. 创作画板 ----
  await page.goto(new URL("draw", local).href, { waitUntil: "domcontentloaded" });
  await page.locator(".excalidraw canvas.interactive").waitFor({ timeout: 20_000 });
  const settle = () => page.waitForFunction(() => !document.getAnimations().some((a) => a.transitionProperty && a.effect?.target?.id === "draw-drawer"));
  const blocked = (selector) => page.locator(selector).evaluateAll((els) => els
    .filter((el) => el.checkVisibility())
    .filter((el) => {
      const r = el.getBoundingClientRect();
      const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      return !(hit && el.contains(hit));
    })
    .map((el) => el.title || el.getAttribute("aria-label") || el.id || el.className));
  const drawer = page.locator("#draw-drawer");
  const pin = page.locator("#draw-drawer-pin");
  const dockButtons = page.locator("#draw-dock-preview-btn, #draw-dock-send-btn");

  for (const [width, height] of [[1280, 760], [1366, 768], [1440, 900], [1920, 1080]]) {
    await page.setViewportSize({ width, height });
    for (const pinned of [false, true]) {
      const where = `${width} ${pinned ? "固定" : "悬浮"}`;
      await page.locator("#draw-tab-craft-btn").click();
      await page.locator("#draw-drawer.is-open").waitFor();
      if (((await pin.getAttribute("aria-pressed")) === "true") !== pinned) await pin.click();
      await settle();
      assert.equal(await dockButtons.count(), 2, `${where}：工艺抽屉没有生成 / 发送，底部要保留`);
      await page.locator("#draw-drawer-tab-send").click();
      assert.equal(await dockButtons.count(), 0, `${where}：发送抽屉已有同名按钮，底部不重复`);
      assert.equal(await page.locator("#draw-confirm-send-btn").isVisible(), true);
      assert.deepEqual(
        await blocked(".excalidraw .App-toolbar label.ToolIcon, .excalidraw .App-toolbar button, .excalidraw .sidebar-trigger, #draw-ai-generate-btn"),
        [],
        `${where}：工具栏不得被遮住`,
      );
      await page.locator(".excalidraw .App-toolbar__extra-tools-trigger").click();
      await page.locator(".excalidraw .dropdown-menu-item").first().waitFor();
      assert.deepEqual(await blocked(".excalidraw .dropdown-menu-item"), [], `${where}：「更多工具」菜单不得被遮住`);
      await page.locator(".excalidraw .App-toolbar__extra-tools-trigger").click();
      const dock = await page.locator("#draw-board-action-bar").boundingBox();
      assert.ok(dock.height <= 90, `${where}：底部药丸不得被挤成竖条（高 ${dock.height}）`);
      await page.locator("#draw-drawer-close").click();
      await page.locator("#draw-drawer:not(.is-open)").waitFor({ state: "attached" });
      await settle();
      assert.equal(await dockButtons.count(), 2, `${where}：收起后底部恢复`);
    }
  }

  await page.setViewportSize({ width: 390, height: 844 });
  await page.locator(".excalidraw.excalidraw--mobile #draw-tab-send-btn").evaluate((el) => el.click());
  await page.locator("#draw-drawer.is-open").waitFor();
  await settle();
  const footer = drawer.locator(".draw-send-footer button");
  assert.equal(await footer.count(), 2);
  for (const button of await footer.all()) assert.equal(await button.isVisible(), true, "手机宽度下生成与发送仍在抽屉里");

  // ---- 4. 语音状态胶囊 ----
  await registerFixtureMount(page, async ({ React, createRoot, rootEl }) => {
    const { MossVoiceTwin } = await import("/src/components/MossVoiceTwin.jsx");
    const session = (state) => ({ running: true, sessions: [{ device_id: "d", state }], events: [] });
    const cases = {
      idle: { mode: "builtin", builtinStatus: session("idle") },
      speaking: { mode: "builtin", builtinStatus: session("speaking") },
      cloud: { mode: "official", status: { mcp_endpoint: "wss://x", bridge: { connected: true } } },
      offline: { mode: "official", status: {} },
      stopped: { mode: "builtin", builtinStatus: { running: false } },
      failed: { mode: "builtin", builtinError: "IPC" },
      waiting: { mode: "builtin", builtinStatus: { running: true, sessions: [] } },
      alert: { mode: "builtin", builtinStatus: session("idle"), approvalCount: 1 },
    };
    createRoot(rootEl).render(Object.entries(cases).map(([id, props]) =>
      React.createElement("div", { key: id, "data-case": id }, React.createElement(MossVoiceTwin, props))));
  });
  await page.goto(new URL(FIXTURE_SHELL_PATH, local).href);
  await page.locator('[data-case="alert"] .moss-twin-dot').waitFor();
  const greens = await page.locator("[data-case]").evaluateAll((els) => els.filter((el) => {
    const isGreen = (value) => {
      const [r, g, b] = value.match(/[\d.]+/g).map(Number);
      return g > r + 40 && g > b;
    };
    const pill = el.querySelector(".moss-twin-state-pill");
    return isGreen(getComputedStyle(pill).color) && isGreen(getComputedStyle(pill.querySelector(".moss-twin-dot")).backgroundColor);
  }).map((el) => el.dataset.case));
  assert.deepEqual(greens, ["idle", "speaking", "cloud"], "只有正常状态是绿色");

  assert.deepEqual(errors, [], "页面运行期无异常");
  console.log("DESKTOP_CLARITY_BROWSER_TEST=PASS");
} finally {
  await close();
}
