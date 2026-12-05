// 全局醒目提示与桌面通知的浏览器测试（融合技术书 r89，2026-12-05）。
// 要点：提示只展示与导航——按钮只把人带到现有界面，页面从不因此发出批准 / 取消 / 停止等写请求；
// 红 / 黄 / 绿分级、黄红粘住绿色淡出、不抢焦点、Esc 可关；窗口不在前台才请求系统通知，且只传类别与数量；
// 「桌面通知」开关默认开启并记在本机。全部为回环假数据：不连设备、不连真实后端、不发真实系统通知。
// Run: node tests/alerts.browser.mjs   (from frontend/; needs Playwright + Edge, or PLAYWRIGHT_CHANNEL=chrome)
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { createServer } from "vite";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
const root = path.dirname(fileURLToPath(new URL("../package.json", import.meta.url)));

const vite = await createServer({ root, server: { host: "127.0.0.1", port: 0, strictPort: false }, logLevel: "error" });
let browser;
try {
  await vite.listen();
  const local = vite.resolvedUrls?.local?.[0];
  if (!local) throw new Error("Vite loopback server URL unavailable");
  browser = await chromium.launch({ headless: true, channel: process.env.PLAYWRIGHT_CHANNEL || (process.platform === "win32" ? "msedge" : undefined) });

  const now = Math.floor(Date.now() / 1000);
  const secretSummary = "给妈妈刻生日快乐 secret.gcode";
  const state = {
    voice: { mode: "official", phase: "idle", level: 0 },
    jobs: [],
    approvalSig: null,
    approvals: [],
    workflowStatus: {},
  };
  const posts = [];
  const invoked = [];
  const notified = [];

  const context = await browser.newContext({ serviceWorkers: "block", viewport: { width: 1440, height: 1000 } });
  await context.exposeFunction("__fakeInvoke", async (command, args) => {
    invoked.push(command);
    if (command === "get_backend_origin") return "http://127.0.0.1:9666";
    if (command === "get_desktop_session") return "a".repeat(64);
    if (command === "desktop_notify") {
      notified.push(args?.input);
      return { shown: true };
    }
    if (command === "get_export_settings") return { directory: "", default_directory: "<path>", ask_each_time: false, supported: true };
    if (command === "voice_status") return { mode: "official", settings: {}, server: {}, device: {}, strict: { enabled: false }, mcp: { endpoints: [], tools: [] } };
    if (command === "voice_builtin_status") return { running: false, mode: "chat", sessions: [], devices: [] };
    throw new Error(`Synthetic Tauri command unavailable: ${command}`);
  });
  await context.addInitScript(() => {
    // 窗口是否在前台由测试控制：Rust 端另会再核对一次，这里只模拟页面判断
    window.__focused = true;
    document.hasFocus = () => window.__focused;
    const listeners = new Map();
    window.__emitTauri = (event, payload) => (listeners.get(event) || []).forEach((handler) => handler({ event, payload }));
    window.__TAURI__ = {
      core: { invoke: (command, args) => window.__fakeInvoke(command, args) },
      event: {
        listen: async (event, handler) => {
          listeners.set(event, [...(listeners.get(event) || []), handler]);
          return () => listeners.set(event, (listeners.get(event) || []).filter((item) => item !== handler));
        },
      },
    };
    localStorage.setItem("laser-forge-conn-mode", "network");
    localStorage.setItem("laser-forge-host", "192.0.2.10");
    localStorage.setItem("laser-forge-telnet-port", "23");
  });
  const json = (route, result) => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result }) });
  await context.route("**/*", async (route) => {
    const request = route.request();
    const target = new URL(request.url());
    if (target.origin === new URL(local).origin) {
      if (!target.pathname.startsWith("/api/") && !target.pathname.startsWith("/v1/")) return route.continue();
    } else if (!(target.hostname === "127.0.0.1" && target.port === "9666")) {
      return route.abort("blockedbyclient");
    }
    const body = request.postDataJSON?.() || {};
    if (request.method() === "POST") posts.push({ path: target.pathname, body });
    if (target.pathname === "/api/system/info") return json(route, { mcp: { connected: false }, voice: state.voice, pending_approval_sig: state.approvalSig });
    if (target.pathname === "/api/jobs/stop-targets") return json(route, { jobs: state.jobs });
    if (target.pathname === "/api/workflow" && body.action === "recent") return json(route, { workflows: [] });
    if (target.pathname === "/api/workflow" && body.action === "status") {
      return json(route, { workflow_id: body.workflow_id, status: state.workflowStatus[body.workflow_id] || "sending", input: { text: secretSummary } });
    }
    if (target.pathname === "/v1/approvals") return json(route, { approvals: state.approvals, server_time: now, ttl_seconds: 120 });
    return json(route, { mcp: {}, approvals: [], jobs: [] });
  });

  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto(local, { waitUntil: "domcontentloaded" });
  await page.locator(".ob-main").waitFor({ timeout: 20_000 });
  await page.waitForTimeout(800);
  // 空的 live 区域要一直在（屏幕阅读器才会播报第一条），但没有卡片、不占位、不拦截点击
  assert.equal(await page.locator("#alert-stack").count(), 1, "提示栈容器始终存在");
  assert.equal(await page.locator("#alert-stack").getAttribute("aria-live"), "polite", "容器是 live 区域");
  assert.equal(await page.locator("#alert-stack .alert-card").count(), 0, "没有事情时没有任何提示卡");
  assert.equal(await page.locator("#alert-stack").evaluate((el) => el.getBoundingClientRect().height), 0, "空容器不占位");

  const focusInsideStack = () => page.evaluate(() => Boolean(document.activeElement?.closest("#alert-stack")));
  const approvalAlert = page.locator("#alert-stack .alert-card[data-category='approvals']");
  const writes = () =>
    posts.filter((item) => /\/approve|\/reject/.test(item.path) || ["cancel", "confirm_send", "emergency_stop", "stop"].includes(item.body?.action));

  // 1. 有请求等待批准：审批卡自己弹出时，不再叠一条重复提示；收起审批卡后出现黄色、粘住、带「去批准」的提示
  state.approvals = [{ approval_id: "ap-1", status: "pending", created_at: now, kind: "workflow_confirm_send", target_record: "wf-ap", source: "gateway", digest: "d".repeat(64), summary: secretSummary, expires_at: now + 120, target: {} }];
  state.approvalSig = "ap-1";
  await page.locator("#approval-card").waitFor({ timeout: 15_000 });
  assert.equal(await approvalAlert.count(), 0, "审批卡已打开时不重复提示");
  assert.equal(notified.length, 0, "窗口在前台时不请求系统通知");
  await page.locator("#approval-later").click();
  await approvalAlert.waitFor({ timeout: 5_000 });
  assert.equal(await approvalAlert.getAttribute("data-severity"), "action");
  assert.equal(await approvalAlert.getAttribute("role"), "status");
  assert.match(await approvalAlert.innerText(), /有 1 个请求等待批准/);
  assert.equal(await focusInsideStack(), false, "提示出现时不抢焦点");
  assert.ok(!(await page.locator("#alert-stack").innerText()).includes(secretSummary), "提示不含审批内容");

  // 2. 粘住：远超淡出时间也还在；点「去批准」只是把审批卡叫回来，不批准、不拒绝
  await page.waitForTimeout(9_500);
  assert.equal(await approvalAlert.count(), 1, "需要处理的提示不会自己消失");
  await approvalAlert.locator("button.alert-action").filter({ hasText: "去批准" }).click();
  await page.locator("#approval-card").waitFor({ timeout: 5_000 });
  assert.equal(await approvalAlert.count(), 0, "审批卡再次打开后提示收起");
  assert.deepEqual(writes(), [], "点提示不发批准 / 拒绝 / 取消等写请求");
  await page.locator("#approval-later").click();
  await approvalAlert.waitFor({ timeout: 5_000 });

  // 3. 窗口不在前台时才请求系统通知，且只传类别与数量；点通知（Rust 发回的事件）只导航到审批卡
  await page.evaluate(() => {
    window.__focused = false;
  });
  state.approvals = [
    ...state.approvals,
    { approval_id: "ap-2", status: "pending", created_at: now, kind: "workflow_confirm_send", target_record: "wf-ap2", source: "gateway", digest: "e".repeat(64), summary: secretSummary, expires_at: now + 120, target: {} },
  ];
  state.approvalSig = "ap-1,ap-2";
  for (let i = 0; i < 100 && notified.length === 0; i += 1) await page.waitForTimeout(100);
  assert.deepEqual(notified, [{ category: "approvals", count: 2 }], "只传类别和数量");
  assert.ok(!JSON.stringify(notified).includes("secret"), "通知里没有任何内容");
  // 新请求到来时审批卡可能自己弹出（此时提示收起），先收起审批卡，提示应显示 2 个请求；再用“点通知”叫回审批卡
  await page.locator("#approval-card").waitFor({ timeout: 4_000 }).then(() => page.locator("#approval-later").click()).catch(() => {});
  await page.locator("#approval-card").waitFor({ state: "detached", timeout: 5_000 });
  await page.waitForFunction(() => document.querySelector("#alert-stack .alert-card[data-category='approvals']")?.textContent?.includes("2 个请求"), null, { timeout: 10_000 });
  await page.evaluate(() => window.__emitTauri("moss:notification-click", { category: "approvals" }));
  await page.locator("#approval-card").waitFor({ timeout: 5_000 });
  assert.deepEqual(writes(), [], "点系统通知同样只导航");
  await page.locator("#approval-later").click();

  // 4. 请求处理完：提示随条件解除消失
  state.approvals = [];
  state.approvalSig = ""; // 真实后端无待批准时返回空串（null 表示查询出错或非主窗口，视为未知）
  await approvalAlert.waitFor({ state: "detached", timeout: 10_000 });
  await page.evaluate(() => {
    window.__focused = true;
  });

  // 5. 雕刻完成：绿色、约 8 秒后淡出、只弹一次
  state.jobs = [{ job_id: "job-1", workflow_id: "wf-1", state: "running", phase: "streaming", mode: "network", target: "127.0.0.1:2301", lines_sent: 50, total_lines: 100, elapsed_ms: 30_000 }];
  await page.locator("#job-progress-dock").waitFor({ timeout: 15_000 });
  state.jobs = [];
  state.workflowStatus["wf-1"] = "completed";
  const doneAlert = page.locator("#alert-stack .alert-card[data-category='job-done']");
  await doneAlert.waitFor({ timeout: 15_000 });
  assert.equal(await doneAlert.getAttribute("data-severity"), "done");
  assert.match(await doneAlert.innerText(), /雕刻已完成/);
  assert.equal(await focusInsideStack(), false);
  await doneAlert.waitFor({ state: "detached", timeout: 15_000 });
  await page.waitForTimeout(2_500);
  assert.equal(await page.locator("#alert-stack .alert-card[data-category='job-done']").count(), 0, "淡出后不会再弹");

  // 6. 雕刻异常停止：红色 role=alert、粘住；Esc 关掉后同一件事不再弹
  state.jobs = [{ job_id: "job-2", workflow_id: "wf-2", state: "running", phase: "streaming", mode: "network", target: "127.0.0.1:2301", lines_sent: 10, total_lines: 100, elapsed_ms: 5_000 }];
  await page.locator("#job-progress-dock").waitFor({ timeout: 15_000 });
  await page.waitForTimeout(1_500);
  state.jobs = [];
  state.workflowStatus["wf-2"] = "failed";
  const abnormal = page.locator("#alert-stack .alert-card[data-category='job-abnormal']");
  await abnormal.waitFor({ timeout: 15_000 });
  assert.equal(await abnormal.getAttribute("data-severity"), "safety");
  assert.equal(await abnormal.getAttribute("role"), "alert");
  assert.equal(await focusInsideStack(), false);
  await abnormal.locator("button.alert-action").focus();
  await page.keyboard.press("Escape");
  await abnormal.waitFor({ state: "detached", timeout: 5_000 });
  await page.waitForTimeout(3_500);
  assert.equal(await page.locator("#alert-stack .alert-card[data-category='job-abnormal']").count(), 0, "关掉的提示不会因下一次轮询又弹出");
  assert.deepEqual(writes(), [], "整个过程没有任何写请求");

  // 7. 「桌面通知」开关：默认开启，关掉后记在本机，刷新仍是关闭，且不再请求系统通知
  assert.equal(await page.evaluate(() => localStorage.getItem("moss_desktop_notify")), null, "没动过开关时不写存储");
  await page.locator(".ob-nav-item", { hasText: "偏好设置" }).click();
  await page.locator("#settings-desktop-notify-section").waitFor({ timeout: 10_000 });
  await page.locator("#settings-desktop-notify-section .ob-fold-toggle").click();
  const toggle = page.locator("#settings-desktop-notify");
  assert.equal(await toggle.isChecked(), true, "默认开启");
  await toggle.uncheck();
  assert.equal(await page.evaluate(() => localStorage.getItem("moss_desktop_notify")), "0");
  await page.reload({ waitUntil: "domcontentloaded" });
  await page.locator(".ob-nav-item", { hasText: "偏好设置" }).click();
  await page.locator("#settings-desktop-notify-section").waitFor({ timeout: 10_000 });
  await page.locator("#settings-desktop-notify-section .ob-fold-toggle").click();
  assert.equal(await page.locator("#settings-desktop-notify").isChecked(), false, "刷新后仍是关闭");
  await page.keyboard.press("Escape");

  const before = notified.length;
  await page.evaluate(() => {
    window.__focused = false;
  });
  state.approvals = [{ approval_id: "ap-9", status: "pending", created_at: now, kind: "workflow_confirm_send", target_record: "wf-ap9", source: "gateway", digest: "f".repeat(64), summary: secretSummary, expires_at: now + 120, target: {} }];
  state.approvalSig = "ap-9";
  await page.locator("#approval-card").waitFor({ timeout: 15_000 });
  await page.locator("#approval-later").click();
  await approvalAlert.waitFor({ timeout: 5_000 });
  assert.equal(notified.length, before, "开关关闭后不再请求系统通知，应用内提示照常显示");

  assert.ok(!invoked.some((command) => /approve|reject|stop|start|send|reboot|flash/i.test(command)), `提示不调用任何执行类桌面命令：${invoked.join(",")}`);
  assert.deepEqual(errors, [], "页面运行期无异常");
  await context.close();

  console.log(`ALERTS_BROWSER_TEST=PASS posts=${posts.length} notified=${notified.length}`);
} finally {
  await browser?.close();
  await vite.close();
}
