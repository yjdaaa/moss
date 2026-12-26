// 电脑端误导状态、遮挡与重复按钮（r136，2026-12-24 用户确认）真实浏览器实测：
// 1. 材料库读取失败：不冒充“0 种 / 为空”，写入入口停用，重试成功后恢复；真正为空时提示不变。
// 2. 六项精细校准分入口，切缝补偿单独打开。
// 3. 版本三无悬浮/固定抽屉，工具遮挡及预览层防穿透分别由 workbench-layout、usability-layout 守护。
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
  const lab = page.getByTestId("materials-page");
  const alert = lab.getByTestId("materials-load-error");
  const retry = lab.getByTestId("materials-load-retry");
  const add = lab.getByTestId("materials-add-btn");
  const material = lab.getByTestId("material-item");
  const save = page.getByTestId("recipe-save-btn");
  const checkImport = async (disabled) => {
    await lab.getByTestId("materials-io-btn").click();
    for (const id of ["material-import-pick-btn", "material-import-file-input"]) {
      assert.equal(await page.getByTestId(id).isDisabled(), disabled, id);
    }
    await page.keyboard.press("Escape");
    await page.getByTestId("material-import-file-input").waitFor({ state: "detached" });
  };
  for (let attempt = 0; attempt < 2; attempt++) {
    if (attempt) {
      await Promise.all([
        page.waitForResponse((r) => r.url().endsWith("/v1/material-lab/bootstrap") && r.status() === 500),
        retry.click(),
      ]);
    }
    await alert.waitFor({ timeout: 20_000 });
    assert.match(await alert.innerText(), /数据库被占用/);
    assert.doesNotMatch(await lab.innerText(), /0 种材料|材料库为空|还没有材料/);
    assert.equal(await lab.getAttribute("data-library-ready"), "false");
    assert.equal(await add.isDisabled(), true);
    assert.equal(await material.count(), 0, "读失败不能打开默认配方");
    assert.equal(await save.count(), 0, "没有可覆盖真实参数的保存入口");
    await checkImport(true);
  }

  library.mode = "ok";
  await retry.click();
  await alert.waitFor({ state: "detached" });
  await material.filter({ hasText: "椴木" }).waitFor();
  assert.equal(await material.count(), 1);
  assert.equal(await add.isEnabled(), true);
  await checkImport(false);
  await material.click();
  await page.getByTestId("material-purpose-raster").click();
  await page.getByTestId("material-recipe-sheet").getByText("77.7%", { exact: true }).waitFor();
  assert.equal(await save.isEnabled(), true);
  await page.keyboard.press("Escape");
  await page.getByTestId("material-detail-back").click();
  await lab.getByTestId("materials-fine-cal-btn").click();
  await page.getByTestId("fine-cal-page").waitFor();
  assert.equal(await page.locator('[data-testid^="fine-cal-item-"]').count(), 6);
  await page.getByTestId("fine-cal-item-kerf").click();
  await page.getByTestId("fine-cal-sheet").filter({ hasText: "切缝" }).waitFor();
  assert.equal(await page.getByRole("dialog").count(), 1, "只展开一项校准");
  assert.deepEqual(manageCalls, [], "查看和重试均未写材料库");

  library.mode = "empty";
  await page.goto(new URL("material-lab", local).href, { waitUntil: "domcontentloaded" });
  await lab.getByText("还没有材料", { exact: true }).waitFor();
  assert.equal(await material.count(), 0);
  assert.equal(await lab.getAttribute("data-library-ready"), "true");
  assert.equal(await add.isEnabled(), true, "真正为空时可以新建");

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
