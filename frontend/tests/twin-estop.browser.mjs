// 数字孪生页急停与 3D 场景回归（2026-11-05）。
// - 页面急停复用 usePageEmergencyStop：无运行任务时只发给实际连着的设备（表单里填的另一台不收），只走 /api/safe-action；
// - 顶栏急停在任务查询挂起时也会立刻发给连着的设备，不无限等待；
// - 拖动板材 / 雕刻起点滑块不报错，离开页面卸载 3D 场景不报错。
// 全部为回环假数据：不连设备、不连真实后端。
// Run: node tests/twin-estop.browser.mjs   (from frontend/; needs Playwright chromium)
import assert from "node:assert/strict";
import { openTestPage } from "./_harness.mjs";

const { local, context, page, close } = await openTestPage({ viewport: { width: 1440, height: 1000 } });
try {
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));

  const posts = [];
  const state = { hangLookup: false, releaseLookups: [], online: false };
  await page.exposeFunction("__fakeInvoke", async (command) => {
    if (command === "get_backend_origin") return "http://127.0.0.1:9666";
    if (command === "get_desktop_session") return "a".repeat(64);
    if (command === "voice_status") return { mode: "official", settings: {}, server: {}, device: {}, strict: {}, mcp: { endpoints: [], tools: [] } };
    throw new Error(`Synthetic Tauri command unavailable: ${command}`);
  });
  await context.addInitScript(() => {
    window.__TAURI__ = { core: { invoke: (command, args) => window.__fakeInvoke(command, args) }, event: { listen: async () => () => {} } };
    // 工作台保存的连接参数（数字孪生页读取）；占位回环地址，不连真实设备
    localStorage.setItem("laser-forge-conn-mode", "network");
    localStorage.setItem("laser-forge-host", "127.0.0.1");
    localStorage.setItem("laser-forge-telnet-port", "2302");
  });
  await context.route("**/*", async (route) => {
    const request = route.request();
    const target = new URL(request.url());
    if (target.origin === new URL(local).origin) return route.continue();
    if (target.hostname === "127.0.0.1" && target.port === "9666") {
      const body = request.postDataJSON?.() || {};
      if (request.method() === "POST") posts.push({ path: target.pathname, body, at: Date.now() });
      if (target.pathname === "/api/jobs/stop-targets") {
        if (state.hangLookup) {
          await new Promise((resolve) => { state.releaseLookups.push(resolve); });
        }
        return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: { jobs: [] } }) }).catch(() => {});
      }
      if (target.pathname === "/api/workflow" && body.action === "recent") {
        return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: { workflows: [] } }) });
      }
      if (target.pathname === "/api/connection/check" && state.connected) {
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({
            success: true,
            result: { network_connected: true, summary: "Idle ($32=1)", features: { has_door: true, has_estop_or_fault_pin: true } },
          }),
        });
      }
      if (target.pathname === "/api/system/info" && state.online) {
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({
            success: true,
            result: { mcp: {}, laser_connected: true, laser_connected_target_key: "network:127.0.0.1:2302" },
          }),
        });
      }
      if (target.pathname === "/api/safe-action") {
        const result = body.action === "emergency_stop" ? "急停 0x18 已发送到 127.0.0.1:2302" : "<Idle|MPos:0.000,0.000,0.000|FS:0,0>";
        return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result }) });
      }
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: { mcp: {}, approvals: [] } }) });
    }
    return route.abort("blockedbyclient");
  });

  const dismissAlert = async (title) => {
    // 提示框（alert）为 role="dialog"；确认框才是 alertdialog
    const dialog = page.getByRole("dialog").filter({ hasText: title });
    await dialog.waitFor({ timeout: 10_000 }).catch(async (error) => {
      const visible = await page.getByRole("dialog").allInnerTexts().catch(() => []);
      throw new Error(`${error.message}\n当前对话框: ${JSON.stringify(visible)}\n请求: ${JSON.stringify(posts.map((p) => [p.path, p.body]))}\n页面错误: ${JSON.stringify(errors)}`);
    });
    await dialog.getByRole("button", { name: "确定", exact: true }).click();
    await dialog.waitFor({ state: "detached" });
  };
  const estopPosts = () => posts.filter((item) => item.path === "/api/safe-action" && item.body.action === "emergency_stop");
  const expectedTarget = { action: "emergency_stop", confirmed: true, connection_mode: "network", host: "127.0.0.1", telnet_port: 2302 };

  await page.goto(new URL("device/twin", local).href, { waitUntil: "domcontentloaded" });
  const pageEstop = page.locator(".btn-estop-large");
  await pageEstop.waitFor({ timeout: 20_000 });

  // 0. 还没读到控制器状态：限位与安全开关只能是灰色中性图标，不得绿字绿勾（r136）
  const safetySwitch = page.locator("[data-switch-state]");
  const greenChannelLeads = (el) => {
    const [r, g, b] = getComputedStyle(el).color.match(/\d+/g).map(Number);
    return g > r + 40 && g > b;
  };
  assert.match(await safetySwitch.innerText(), /尚未读取控制器状态/);
  assert.equal(await safetySwitch.evaluate(greenChannelLeads), false, "未读到状态不得用绿色");
  assert.equal(await safetySwitch.locator(".lucide-circle-help").count(), 1);
  assert.equal(await page.locator("#twin-pose-source").count(), 0, "离线推演下不重复显示信号源");
  assert.equal(await page.getByRole("button", { name: "返回工作台" }).count(), 0);

  // 1a. 这次打开后还没连上过：页面急停也“连上再发”，带启动要连的那台地址并标明 startup_target，只发一次
  await pageEstop.click();
  await dismissAlert("已发送急停");
  assert.deepEqual(estopPosts().map((item) => item.body), [{ ...expectedTarget, startup_target: true }]);

  // 1b. 连着机器：无运行任务时不带旧 job_id，直接发给连着的那台
  state.online = true;
  await page.reload({ waitUntil: "domcontentloaded" });
  await page.getByText("雕刻机已连接").first().waitFor({ timeout: 20_000 });
  await pageEstop.waitFor({ timeout: 20_000 });
  posts.length = 0;
  await pageEstop.click();
  await dismissAlert("已发送 0x18 急停");
  assert.deepEqual(estopPosts().map((item) => item.body), [expectedTarget]);

  // 2. 顶栏急停：任务查询挂起时，立刻发给连着的设备，不等查询返回
  // 在按钮捕获阶段记录实际 click 到达页面主线程的时刻：排除软件 WebGL（SwiftShader）下 Playwright 点击稳定检查的耗时，
  // 同时完整保留 React 点击处理、顶栏编排与页面补发链路在 < 3000 ms 预算内的严格校验。
  await page.evaluate(() => {
    const btn = document.querySelector("#nav-estop");
    btn.addEventListener("click", () => { window.__estopClickedAt = Date.now(); }, { once: true, capture: true });
  });
  state.hangLookup = true;
  await page.locator("#nav-estop").click();
  await dismissAlert("已发送 0x18 急停");
  const clickedAt = await page.evaluate(() => window.__estopClickedAt);
  const second = estopPosts()[1];
  assert.ok(second, "查询挂起时急停必须已经发出");
  assert.ok(Number.isFinite(clickedAt), "顶栏急停点击事件必须已送达");
  assert.deepEqual(second.body, expectedTarget);
  assert.ok(second.at - clickedAt < 3000, `页面补发不得排在挂起的查询之后（耗时 ${second.at - clickedAt} ms）`);
  state.hangLookup = false;
  for (const release of state.releaseLookups.splice(0)) release();
  // 若挂起期间查询已超过 ESTOP_LOOKUP_TIMEOUT_MS（1500 ms），顶栏会按安全规则补弹“停止状态未知”说明其他设备状态未知
  await page.waitForTimeout(250);
  const lookupUnknownDialog = page.getByRole("dialog").filter({ hasText: "停止状态未知" });
  if (await lookupUnknownDialog.count()) {
    assert.match(await lookupUnknownDialog.innerText(), /其他设备的任务状态未知/);
    await lookupUnknownDialog.getByRole("button", { name: "确定", exact: true }).click();
    await lookupUnknownDialog.waitFor({ state: "detached" });
  }

  // 2b. B3（2026-11-23 r60）：控制器实时遥测卡顶部展示与工作台一致的连接摘要，「修改连接」打开统一 DeviceConnectionModal
  const twinConnSummary = page.locator("#twin-conn-summary");
  await twinConnSummary.waitFor({ timeout: 5_000 });
  assert.match(await twinConnSummary.innerText(), /网络[\s\S]*127\.0\.0\.1:2302/);
  await page.locator("#twin-open-connection").focus();
  await page.locator("#twin-open-connection").click();
  const connModal = page.locator("#device-connection-modal");
  await connModal.waitFor({ timeout: 5_000 });
  assert.equal(await connModal.locator("#conn-network-host").inputValue(), "127.0.0.1");
  await page.keyboard.press("Escape");
  await connModal.waitFor({ state: "detached", timeout: 5_000 });
  assert.equal(await page.evaluate(() => document.activeElement?.id || ""), "twin-open-connection");

  // 3. 3D 摆位面板默认收起以免挤出遥测与安全卡，点开后拖动板材起点滑块照常平移对象且不报错
  const layoutFold = page.locator("#twin-scene-layout");
  assert.equal(await layoutFold.evaluate((el) => el.open), false, "3D 摆位预览默认收起");
  await layoutFold.locator("summary").click();
  assert.equal(await layoutFold.evaluate((el) => el.open), true, "点击标题可展开 3D 摆位预览");
  for (const label of ["拖动调节 X0 坐标", "拖动调节 Y0 坐标"]) {
    const slider = page.getByLabel(label);
    assert.equal(await slider.count(), 1, `${label} 滑块应存在`);
    for (const value of ["5", "10", "15", "0"]) await slider.fill(value);
  }

  // 3b. 真正读到“正常”后才变绿勾
  state.connected = true;
  await page.locator("#twin-open-connection").click();
  await connModal.locator("#conn-probe-btn").click();
  await connModal.locator("#conn-probe-status").filter({ hasText: /Idle/ }).waitFor({ timeout: 10_000 });
  await page.keyboard.press("Escape");
  await connModal.waitFor({ state: "detached", timeout: 5_000 });
  await page.locator("#btn-twin-sample-status").click();
  await safetySwitch.filter({ hasText: "安全门、急停/故障输入正常" }).waitFor({ timeout: 10_000 });
  assert.equal(await safetySwitch.evaluate(greenChannelLeads), true, "读到正常才用绿色");

  const webgl = await page.evaluate(() => Boolean(document.querySelector("canvas")?.getContext?.("webgl2") || document.querySelector("canvas")?.getContext?.("webgl")));

  // 4. 离开页面：卸载 3D 场景（释放资源、丢弃 WebGL 上下文）不报错
  await page.evaluate(() => { window.history.pushState({}, "", "/"); window.dispatchEvent(new PopStateEvent("popstate")); });
  await page.waitForTimeout(500);

  assert.deepEqual(errors, [], "页面运行期无异常");
  assert.ok(posts.every((item) => item.path !== "/api/workflow" || item.body.action !== "cancel"), "急停绝不退化为 workflow cancel");
  console.log(`TWIN_ESTOP_BROWSER_TEST=PASS estops=${estopPosts().length} webgl=${webgl}`);
} finally {
  await close();
}
