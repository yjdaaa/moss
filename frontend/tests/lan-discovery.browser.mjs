// 工作台“扫描局域网”（2026-11-09）：后端只返回按 GRBL / FluidNC 回应了只读查询的设备；
// 多台时不自动填入、给出选择框，选中后填入 IP 与端口；只有 1 台时直接填入；一台都没有时说明原因、不改已填的 IP。
// 全部为回环假数据：不连设备、不扫真实网络。
// Run: node tests/lan-discovery.browser.mjs   (from frontend/; needs Playwright chromium, macOS 加 PLAYWRIGHT_CHANNEL=chrome)
import assert from "node:assert/strict";
import { openTestPage } from "./_harness.mjs";

const { local, context, page, close } = await openTestPage({ viewport: { width: 1440, height: 1000 } });
try {
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));

  const fluidnc = { ip: "192.0.2.20", telnet_port: 23, hostname: "fluidnc", http_port: 80, source: "mdns+scan", firmware: "FluidNC v3.7.8", state: "Idle" };
  const grbl = { ip: "192.0.2.31", telnet_port: 2323, hostname: "", http_port: null, source: "scan", firmware: "Grbl 1.1h", state: "Alarm" };
  const state = { result: { controllers: [fluidnc, grbl], busy: [], checked: 5, not_controllers: 3, hint: "" }, scans: 0 };

  await context.addInitScript(() => {
    localStorage.setItem("laser-forge-conn-mode", "network");
    localStorage.setItem("laser-forge-host", "192.0.2.99");
    localStorage.setItem("laser-forge-telnet-port", "23");
  });
  await context.route("**/*", async (route) => {
    const target = new URL(route.request().url());
    if (target.origin === new URL(local).origin && !target.pathname.startsWith("/api/")) return route.continue();
    if (target.pathname === "/api/ui/discover-controllers") {
      state.scans += 1;
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: state.result }) });
    }
    if (target.hostname === "127.0.0.1" || target.origin === new URL(local).origin) {
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: { workflows: [], jobs: [], ports: [], mcp: {}, approvals: [] } }) });
    }
    return route.abort("blockedbyclient");
  });

  await page.goto(local, { waitUntil: "domcontentloaded" });
  await page.locator("#nav-hardware-status").waitFor({ timeout: 20_000 });
  await page.locator("#nav-hardware-status").click();
  const modal = page.locator("#device-connection-modal");
  await modal.waitFor({ timeout: 10_000 });
  const host = modal.locator("#conn-network-host");
  const portInput = modal.locator("#conn-telnet-port");
  const scan = modal.locator("#conn-discover-btn");
  const chooser = modal.locator("#wb-discovered-controllers");

  // 1. 找到 2 台：不替用户选第一个，给出 Picker 选择框；选中后填入 IP 与端口
  await scan.click();
  await chooser.waitFor();
  assert.equal(await host.inputValue(), "192.0.2.99", "多台时不自动改掉已填的 IP");
  await chooser.click();
  const picker = page.locator('[data-testid="wb-discovered-controllers-picker"]');
  await picker.waitFor();
  const options = await picker.locator('[role="option"]').allInnerTexts();
  assert.deepEqual(options.map((t) => t.trim()), ["192.0.2.20:23 · fluidnc.local · FluidNC v3.7.8 · 空闲", "192.0.2.31:2323 · Grbl 1.1h · 报警锁定"]);
  await picker.locator('[data-option-value="192.0.2.31:2323"]').click();
  assert.equal(await host.inputValue(), "192.0.2.31");
  await page.waitForFunction(() => document.querySelector("#conn-telnet-port")?.value === "2323");
  assert.equal(await portInput.inputValue(), "2323", "端口跟着填入");

  // 2. 只找到 1 台：直接填入，选择框消失
  state.result = { controllers: [fluidnc], busy: [], checked: 4, not_controllers: 3, hint: "" };
  await scan.click();
  await page.waitForFunction(() => document.querySelector("#conn-network-host")?.value === "192.0.2.20");
  assert.equal(await chooser.count(), 0);

  // 3. 一台都没有：说明原因，不改已填的 IP
  state.result = { controllers: [], busy: [], checked: 3, not_controllers: 3, hint: "检查了 3 个地址，没有设备按 GRBL / FluidNC 回应" };
  await scan.click();
  await modal.getByText("检查了 3 个地址，没有设备按 GRBL / FluidNC 回应").first().waitFor();
  assert.equal(await host.inputValue(), "192.0.2.20");
  assert.equal(state.scans, 3);

  // 4. 双通道并列切换：切到串口模式时仍同时显示已存网络 IP，并给出连接设备打开串口可能触发自动重启的提示
  await modal.locator("#conn-channel-serial").click();
  assert.match(await modal.locator("#conn-channel-network").innerText(), /192\.0\.2\.20:23/, "切换到串口模式时仍同时展示已保存的 Wi-Fi 地址");
  await modal.locator("#wb-serial-probe-hint").filter({ hasText: "自动重启" }).waitFor();

  assert.deepEqual(errors, [], "页面运行期无异常");
  console.log(`LAN_DISCOVERY_BROWSER_TEST=PASS scans=${state.scans}`);
} finally {
  await close();
}
