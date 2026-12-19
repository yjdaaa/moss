// 激光任务进度浮层的浏览器测试（2026-11-02 用户决定）。
// 需求：任何页面都能看见正在雕刻的进度；「取消（记断点）」与「急停」各自走既有接口，绝不猜 job。
// 全部为回环假数据：不连设备、不连真实后端。
// Run: node tests/job-dock.browser.mjs   (from frontend/; needs Playwright + Edge)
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
  const context = await browser.newContext({ serviceWorkers: "block", viewport: { width: 1440, height: 1000 } });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));

  // ---------- 有状态的假后端 ----------
  const posts = [];
  const savedExports = [];
  const previewAuthHeaders = [];
  const state = {
    jobs: [
      { job_id: "job-9", workflow_id: "wf-9", state: "running", phase: "streaming", mode: "network", target: "127.0.0.1:2301", lines_sent: 37, total_lines: 100, elapsed_ms: 62_000 },
    ],
  };
  await page.exposeFunction("__fakeInvoke", async (command, args = {}) => {
    if (command === "get_backend_origin") return "http://127.0.0.1:9666";
    if (command === "get_desktop_session") return "a".repeat(64);
    if (command === "voice_status") return { mode: "official", settings: {}, server: {}, device: {}, strict: {}, mcp: { endpoints: [], tools: [] } };
    if (command === "save_export_file") {
      savedExports.push({ filename: args.filename, size: Array.isArray(args.bytes) ? args.bytes.length : 0 });
      return `C:/Downloads/${args.filename}`;
    }
    if (command === "reveal_exported_file") return null;
    throw new Error(`Synthetic Tauri command unavailable: ${command}`);
  });
  await context.addInitScript(() => {
    window.__TAURI__ = { core: { invoke: (command, args) => window.__fakeInvoke(command, args) }, event: { listen: async () => () => {} } };
  });
  await context.route("**/*", async (route) => {
    const request = route.request();
    const target = new URL(request.url());
    if (target.origin === new URL(local).origin) return route.continue();
    if (target.hostname === "127.0.0.1" && target.port === "9666") {
      const body = request.postDataJSON?.() || {};
      if (request.method() === "POST") posts.push({ path: target.pathname, body });
      if (target.pathname === "/api/jobs/stop-targets") {
        return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: { jobs: state.jobs } }) });
      }
      if (target.pathname === "/api/workflow" && body.action === "cancel") {
        if (state.hangCancel) {
          // 模拟取消请求挂起（后端卡住 / 网络无响应）：直到测试显式放行才返回
          await new Promise((resolve) => { state.releaseCancel = resolve; });
        }
        state.jobs = [];
        return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: { workflow_id: body.workflow_id, status: "cancelled" } }) });
      }
      if (target.pathname === "/api/workflow" && body.action === "status") {
        return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: { workflow_id: body.workflow_id, status: "sending", artifacts: { gcode_file: `${body.workflow_id}.gcode` } } }) });
      }
      if (target.pathname === "/preview") {
        previewAuthHeaders.push(request.headers()["x-moss-desktop-session"] || "");
        return route.fulfill({ status: 200, contentType: "text/plain", body: "G90\nG1 X10 Y10 F600\n" });
      }
      if (target.pathname === "/api/safe-action") {
        return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: { job_id: body.job_id } }) });
      }
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: { mcp: {}, approvals: [] } }) });
    }
    return route.abort("blockedbyclient");
  });

  const confirmDialog = async (button) => {
    const dialog = page.getByRole("alertdialog").filter({ has: page.getByRole("button", { name: button, exact: true }) });
    await dialog.waitFor();
    await dialog.getByRole("button", { name: button, exact: true }).click();
  };

  await page.goto(local, { waitUntil: "domcontentloaded" });

  // 1. 有活动任务时，浮层在任何页面都自动出现，并显示真实进度而不是编造的数字
  const dock = page.locator("#job-progress-dock");
  await dock.waitFor({ timeout: 20_000 });
  assert.equal(await page.locator("#job-progress-percent-0").innerText(), "37%");
  assert.match(await dock.innerText(), /已发 37 \/ 100 行/);
  assert.match(await dock.innerText(), /127\.0\.0\.1:2301/);
  assert.match(await dock.innerText(), /wf-9/);

  // 2. 「取消（记断点）」走 workflow cancel，只带当前 workflow_id
  await page.locator("#job-progress-cancel-0").click();
  await confirmDialog("取消加工");
  await page.locator("#job-progress-note").filter({ hasText: "已请求取消" }).waitFor();
  const cancel = posts.find((item) => item.path === "/api/workflow" && item.body.action === "cancel");
  assert.deepEqual(cancel.body, { action: "cancel", workflow_id: "wf-9" }, "取消只提交当前 workflow_id");

  // 3. 任务消失后只说“已结束”，不冒充雕刻成功
  await page.locator(".job-dock-note").filter({ hasText: /已完成、已取消或已失败/ }).waitFor({ timeout: 10_000 });

  // 4. 新任务出现时改走急停：必须带 confirmed 与原 job_id
  state.jobs = [{ job_id: "job-10", workflow_id: "wf-10", state: "running", phase: "awaiting_completion", mode: "serial", target: "COM3", lines_sent: 100, total_lines: 100, elapsed_ms: 90_000 }];
  await page.locator("#job-progress-estop-0").click({ timeout: 15_000 });
  await confirmDialog("急停");
  await page.locator("#job-progress-note").filter({ hasText: "已发出急停指令" }).waitFor();
  const estop = posts.find((item) => item.path === "/api/safe-action");
  assert.deepEqual(estop.body, { action: "emergency_stop", confirmed: true, job_id: "job-10" }, "急停带 confirmed 与原 job_id");

  // 5. G-code 下载走鉴权 apiFetch + saveFile，不走裸 window.open；下载弹窗打开期间绝不禁用急停与取消
  await page.locator("#job-progress-gcode-0").click();
  await page.getByRole("alertdialog").waitFor();
  assert.equal(await page.locator("#job-progress-gcode-0").isDisabled(), true);
  assert.equal(await page.locator("#job-progress-estop-0").isDisabled(), false, "下载未结束时急停按钮必须保持可用");
  assert.equal(await page.locator("#job-progress-cancel-0").isDisabled(), false, "下载未结束时取消按钮必须保持可用");
  await confirmDialog("关闭");
  await page.locator("#job-progress-note").filter({ hasText: "G-code 已保存到：C:/Downloads/wf-10.gcode" }).waitFor();
  assert.deepEqual(savedExports, [{ filename: "wf-10.gcode", size: 20 }]);
  assert.deepEqual(previewAuthHeaders, ["a".repeat(64)], "下载携带桌面会话头");

  // 6. 收成胶囊后仍显示进度，可再展开；未知态仍允许重试 0x18 急停
  await page.locator("#job-progress-minimize").click();
  await page.locator("#job-progress-pill").waitFor();
  assert.equal(await page.locator("#job-progress-pill-text").innerText(), "100%");
  await page.locator("#job-progress-pill-open").click();
  await page.locator("#job-progress-dock").waitFor();

  state.jobs = [{ job_id: "job-unknown", workflow_id: "wf-unknown", state: "unknown", mode: "network", target: "127.0.0.1:2301" }];
  await page.locator("#job-progress-percent-0").filter({ hasText: "进度未知" }).waitFor({ timeout: 10_000 });
  await page.locator("#job-progress-estop-0").click();
  await confirmDialog("急停");
  const unknownEstop = posts.find((item) => item.path === "/api/safe-action" && item.body.job_id === "job-unknown");
  assert.deepEqual(unknownEstop.body, { action: "emergency_stop", confirmed: true, job_id: "job-unknown" }, "未知态仍可发 0x18 急停");

  // 7. 取消请求挂起期间急停必须仍可点击并立即发出 0x18，不能被 busy 锁住
  state.jobs = [{ job_id: "job-hang", workflow_id: "wf-hang", state: "running", phase: "streaming", mode: "network", target: "127.0.0.1:2301", lines_sent: 10, total_lines: 100, elapsed_ms: 5_000 }];
  state.hangCancel = true;
  await page.locator("#job-progress-percent-0").filter({ hasText: "10%" }).waitFor({ timeout: 10_000 });
  await page.locator("#job-progress-cancel-0").click();
  await confirmDialog("取消加工");
  await page.waitForFunction(() => document.querySelector("#job-progress-cancel-0")?.disabled === true);
  assert.equal(await page.locator("#job-progress-estop-0").isDisabled(), false, "取消挂起时急停按钮必须保持可用");
  await page.locator("#job-progress-estop-0").click();
  await confirmDialog("急停");
  await page.locator("#job-progress-note").filter({ hasText: "已发出急停指令" }).waitFor();
  const hangEstop = posts.find((item) => item.path === "/api/safe-action" && item.body.job_id === "job-hang");
  assert.deepEqual(hangEstop.body, { action: "emergency_stop", confirmed: true, job_id: "job-hang" }, "取消挂起时急停照常发出");
  state.hangCancel = false;
  state.releaseCancel?.();

  // 8. 走边框（2026-11-18）：没有 G-code 与“取消（记断点）”，改为暂停 / 继续 / 停止走边框；继续先确认
  await page.locator("#job-progress-note").filter({ hasText: "已请求取消" }).waitFor();
  state.jobs = [{ job_id: "framing-7", workflow_id: "framing-7", state: "running", phase: "streaming", mode: "network", target: "127.0.0.1:2301", lines_sent: 3, total_lines: 8, elapsed_ms: 2_000, paused: false }];
  await page.locator("#job-progress-pause-0").waitFor({ timeout: 10_000 });
  assert.match(await dock.innerText(), /正在走边框（不出光）/);
  assert.equal(await page.locator("#job-progress-cancel-0").count(), 0, "走边框没有记断点取消");
  assert.equal(await page.locator("#job-progress-gcode-0").count(), 0, "走边框没有 G-code 下载");
  await page.locator("#job-progress-pause-0").click();
  await page.locator("#job-progress-note").filter({ hasText: "走边框已暂停" }).waitFor();
  // 醒目提示会对离开列表的任务做只读状态查询（r90），AiPreviewCenter 也会周期性拉取最近任务列表（recent），
  // 这些只读轮询可能穿插在操作请求之间；这里只看最近一次操作请求。
  const lastAction = () =>
    posts
      .filter((item) => !(item.path === "/api/workflow" && (item.body.action === "status" || item.body.action === "recent")))
      .at(-1);
  assert.deepEqual(lastAction(), { path: "/api/safe-action", body: { action: "pause", job_id: "framing-7" } }, "暂停不弹确认");
  state.jobs = [{ ...state.jobs[0], paused: true }];
  await page.locator("#job-progress-resume-0").waitFor({ timeout: 10_000 });
  assert.match(await dock.innerText(), /走边框已暂停（不出光）/);
  await page.locator("#job-progress-resume-0").click();
  await confirmDialog("继续");
  await page.locator("#job-progress-note").filter({ hasText: "走边框继续" }).waitFor();
  assert.deepEqual(lastAction().body, { action: "resume", job_id: "framing-7", confirmed: true }, "继续须确认并带 confirmed");
  await page.locator("#job-progress-stop-framing-0").click();
  await page.locator("#job-progress-note").filter({ hasText: "已停止走边框" }).waitFor();
  assert.deepEqual(lastAction().body, { action: "stop_framing", job_id: "framing-7" });

  // 9. 多任务触发作业坞限高滚动时，每个任务的急停按钮都固定在滚动区外、始终在可见视野内（C6）
  state.jobs = [
    { job_id: "job-m1", workflow_id: "wf-m1", state: "running", phase: "streaming", mode: "network", target: "127.0.0.1:2301", lines_sent: 12, total_lines: 100, elapsed_ms: 10_000 },
    { job_id: "job-m2", workflow_id: "wf-m2", state: "running", phase: "streaming", mode: "network", target: "127.0.0.1:2302", lines_sent: 25, total_lines: 100, elapsed_ms: 20_000 },
    { job_id: "job-m3", workflow_id: "wf-m3", state: "running", phase: "streaming", mode: "serial", target: "COM3", lines_sent: 48, total_lines: 100, elapsed_ms: 30_000 },
    { job_id: "job-m4", workflow_id: "wf-m4", state: "running", phase: "streaming", mode: "serial", target: "COM4", lines_sent: 75, total_lines: 100, elapsed_ms: 40_000 },
    { job_id: "job-m5", workflow_id: "wf-m5", state: "unknown", mode: "network", target: "127.0.0.1:2305" },
  ];
  await page.locator("#job-progress-estop-4").waitFor({ timeout: 10_000 });
  const assertAllEstopsVisibleInDock = async (phaseLabel) => {
    const metrics = await page.evaluate(() => {
      const dockEl = document.getElementById("job-progress-dock");
      const scrollEl = document.getElementById("job-progress-scroll");
      const dockRect = dockEl.getBoundingClientRect();
      const buttons = [0, 1, 2, 3, 4].map((idx) => {
        const btn = document.getElementById(`job-progress-estop-${idx}`);
        const r = btn.getBoundingClientRect();
        return {
          idx,
          insideScroll: scrollEl.contains(btn),
          visibleInDock:
            r.width > 0
            && r.height > 0
            && r.top >= dockRect.top - 1
            && r.bottom <= dockRect.bottom + 1
            && r.left >= dockRect.left - 1
            && r.right <= dockRect.right + 1,
          inViewport: r.top >= 0 && r.bottom <= window.innerHeight && r.left >= 0 && r.right <= window.innerWidth,
        };
      });
      return {
        overflows: scrollEl.scrollHeight > scrollEl.clientHeight,
        buttons,
      };
    });
    assert.equal(metrics.overflows, true, `${phaseLabel}：5 个并发任务应触发滚动区限高溢出`);
    for (const b of metrics.buttons) {
      assert.equal(b.insideScroll, false, `${phaseLabel}：急停 #${b.idx} 须位于滚动区外`);
      assert.equal(b.visibleInDock, true, `${phaseLabel}：急停 #${b.idx} 须完整可见且不被作业坞裁切`);
      assert.equal(b.inViewport, true, `${phaseLabel}：急停 #${b.idx} 须位于浏览器视口内`);
    }
  };
  await assertAllEstopsVisibleInDock("滚动在顶部");
  await page.evaluate(() => {
    const scrollEl = document.getElementById("job-progress-scroll");
    scrollEl.scrollTop = scrollEl.scrollHeight;
  });
  await assertAllEstopsVisibleInDock("滚到底部");

  assert.deepEqual(errors, [], "页面运行期无异常");
  console.log(`JOB_DOCK_BROWSER_TEST=PASS posts=${posts.length}`);
} finally {
  await browser?.close();
  await vite.close();
}
