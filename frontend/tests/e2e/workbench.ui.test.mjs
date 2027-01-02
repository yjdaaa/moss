// 界面端到端：真实浏览器 + moss-host 内嵌的正式前端包 + 真实后端 + 回环 GRBL 模拟器。
// 由 scripts/test_e2e.mjs 调度（npm run test:e2e），只点界面控件，设备侧断言看模拟器实际收到的字节。
// moss-host 在编译时内嵌 frontend/dist，改前端后须先 npm run build 再重新构建 moss-host。
import test, { after, before, beforeEach } from "node:test";
import assert from "node:assert/strict";
import { chromium } from "playwright";
import { startRecordingGrbl } from "./recordingGrbl.mjs";

if (!process.env.TEST_API_BASE) {
  throw new Error("界面 E2E 必须由隔离调度器注入 TEST_API_BASE");
}

const API_BASE = process.env.TEST_API_BASE;
const GRBL_HOST = "127.0.0.1";
const STEP_TIMEOUT_MS = 20000;

let browser;

before(async () => {
  browser = await chromium.launch({
    headless: true,
    channel: process.env.PLAYWRIGHT_CHANNEL || (process.platform === "win32" ? "msedge" : undefined),
  });
});

after(async () => {
  await browser?.close();
});

// 前一用例取消后任务按设计留在“待确认停止”，顶栏急停会优先发给它。
// 每个用例开始前走真实的“已确认停稳”接口清掉，相当于操作者已到现场核实。
beforeEach(async () => {
  const targets = await (await fetch(`${API_BASE}/api/jobs/stop-targets`)).json();
  const ackIds = new Set([
    ...(targets.result?.jobs || []).map((job) => job.job_id),
    ...(targets.result?.manual_air_off_alerts || []).map((alert) => alert.job_id),
  ]);
  for (const jobId of ackIds) {
    if (!jobId) continue;
    const res = await fetch(`${API_BASE}/api/jobs/acknowledge-stop`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ job_id: jobId, confirmed: true }),
    });
    assert.equal(res.status, 200, `清理待确认停止/气泵任务失败: ${jobId}`);
  }
  // API 套件及前一个用例可能仍连着另一台回环模拟器。各用例独立握手。
  const disconnected = await fetch(API_BASE + "/api/connection/disconnect", {
    method: "POST", headers: { "Content-Type": "application/json" }, body: "{}",
  });
  assert.equal(disconnected.status, 200);
  assert.equal((await disconnected.json()).success, true);
});

async function waitFor(predicate, message, timeoutMs = STEP_TIMEOUT_MS) {
  const start = Date.now();
  while (Date.now() - start < timeoutMs) {
    if (predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
  assert.fail(message);
}

/** 失败时打印界面弹窗与最近的接口响应，便于定位是界面、门禁还是设备侧的问题。 */
function traceApi(page) {
  page.setDefaultTimeout(STEP_TIMEOUT_MS);
  const traffic = [];
  page.on("response", async (response) => {
    if (!response.url().includes("/api/") || response.request().method() !== "POST") return;
    const body = await response.text().catch(() => "");
    traffic.push(`${response.request().method()} ${response.url().replace(API_BASE, "")} ${response.status()} ${body.slice(0, 300)}`);
  });
  return async (error) => {
    const dialog = await page.getByTestId("app-dialog").allInnerTexts().catch(() => []);
    console.error(`[UI-E2E] 弹窗: ${JSON.stringify(dialog)}`);
    for (const line of traffic.slice(-12)) console.error(`[UI-E2E] ${line}`);
    throw error;
  };
}

const nav = (page, name) => page.getByRole("navigation", { name: "主导航" }).getByRole("button", { name, exact: true });
const dialog = (page) => page.getByTestId("app-dialog");
const fresh = (page) => page.locator('[data-testid="make-preview"][data-preview-state="fresh"]').waitFor({ timeout: STEP_TIMEOUT_MS });

async function connect(page, port, { probe = true, escape = false } = {}) {
  await page.locator("#nav-hardware-status").click();
  await page.locator("#conn-channel-network").click();
  await page.locator("#conn-network-host").fill(GRBL_HOST);
  await page.locator("#conn-telnet-port").fill(String(port));
  await page.locator("#conn-telnet-port").blur();
  if (probe) {
    await page.locator("#conn-probe-btn").click();
    await page.locator("#conn-channel-network").filter({ hasText: "已连接" }).waitFor();
  }
  if (escape) await page.keyboard.press("Escape");
  else await page.locator("#device-conn-close").click();
  await page.locator("#device-connection-modal").waitFor({ state: "detached", timeout: STEP_TIMEOUT_MS });
  if (probe) {
    await page.locator("#nav-hardware-status").filter({ hasText: "雕刻机已连接" }).waitFor();
    const info = await (await page.request.get(API_BASE + "/api/system/info")).json();
    assert.equal(info.result.laser_connected_target_key, "network:" + GRBL_HOST + ":" + port);
  }
}

async function setStepper(page, label, value) {
  await page.getByRole("button", { name: new RegExp("^" + label + " .*点击可直接输入") }).click();
  const input = page.getByLabel(label + "数值", { exact: true });
  await input.fill(String(value));
  await input.press("Enter");
}

async function makeText(page, rec, text, fontSizeMm) {
  await page.goto(API_BASE + "/");
  await connect(page, rec.port);
  await page.getByTestId("home-make-text").click();
  await setStepper(page, "字高", fontSizeMm);
  await page.getByTestId("make-text-input").fill(text);
  await fresh(page);
}

async function generateAndSend(page, rec, { text, fontSizeMm }) {
  await makeText(page, rec, text, fontSizeMm);
  await page.getByTestId("make-primary-btn").filter({ hasText: "开始雕刻" }).click();
  const confirm = dialog(page).getByRole("button", { name: "确认开刻", exact: true });
  await confirm.waitFor();
  assert.equal(rec.events.includes("line"), false, "确认前不得发送刀路");
  const sent = page.waitForRequest((req) => req.url().endsWith("/api/workflow") && req.postDataJSON()?.action === "confirm_send");
  await confirm.click();
  const payload = (await sent).postDataJSON();
  assert.ok(payload.workflow_id);
  return payload.workflow_id;
}

test("[UI-01] 首页写字: 生成 → 发送 → 发送中在任务浮层点「取消」，设备依次收到 ! ? 0x18 且不再收到刀路", async () => {
  const rec = await startRecordingGrbl({ ackDelayMs: 100 });
  const context = await browser.newContext({ viewport: { width: 1440, height: 1000 } });
  const page = await context.newPage();
  const diagnose = traceApi(page);
  try {
    await generateAndSend(page, rec, { text: "MOSS-UI-E2E", fontSizeMm: 11 }); // 约 80 mm 宽，须在 100 mm 幅面内
    await waitFor(() => rec.events.includes("line"), "设备必须先收到刀路行，取消才算发生在发送中");

    await page.locator("#job-progress-cancel-0").click({ timeout: STEP_TIMEOUT_MS });
    await page.getByTestId("app-dialog").getByRole("button", { name: "取消加工" }).click();
    await waitFor(() => rec.events.includes("0x18"), "取消后设备必须收到 0x18 软复位");

    const hold = rec.events.indexOf("!");
    assert.ok(hold >= 0, `必须收到 ! 进给保持: ${rec.events.slice(-20).join(" ")}`);
    const query = rec.events.indexOf("?", hold);
    assert.ok(query > hold, "! 之后必须轮询 ? 确认保持状态");
    const reset = rec.events.indexOf("0x18", query);
    assert.ok(reset > query, "确认保持后必须发送 0x18 软复位");
    assert.equal(rec.events.indexOf("line", reset), -1, "0x18 软复位后不得再下发刀路行");
  } catch (error) {
    await diagnose(error);
  } finally {
    await context.close();
    rec.close();
  }
});

test("[UI-02] 首页写字: 任务全量发送完后按顶栏急停，仍向设备写出 0x18", async () => {
  const rec = await startRecordingGrbl({ ackDelayMs: 0 });
  const context = await browser.newContext({ viewport: { width: 1440, height: 1000 } });
  const page = await context.newPage();
  const diagnose = traceApi(page);
  try {
    const id = await generateAndSend(page, rec, { text: "E2E", fontSizeMm: 5 });
    await page.locator('[data-testid="home-banner"][data-banner-kind="done"]').filter({ hasText: "刻好了" }).waitFor({ timeout: STEP_TIMEOUT_MS });
    const record = await (await page.request.post(API_BASE + "/api/workflow", { data: { action: "status", workflow_id: id } })).json();
    assert.equal(record.result.status, "completed", "控制器完成状态须已核验");
    assert.ok(rec.events.includes("line"), "任务必须真实下发过刀路");
    const before = rec.events.length;

    await page.locator("#nav-estop").click();
    await waitFor(() => rec.events.slice(before).includes("0x18"), "任务结束后顶栏急停必须真实写出 0x18");
    await page.getByTestId("app-dialog").getByText("已发送急停", { exact: true }).waitFor({ timeout: STEP_TIMEOUT_MS });
  } catch (error) {
    await diagnose(error);
  } finally {
    await context.close();
    rec.close();
  }
});

test("[UI-03] 画板: 没有活动任务时按顶栏急停，向本页设备目标写出 0x18（不再退化为取消）", async () => {
  const rec = await startRecordingGrbl();
  const context = await browser.newContext({ viewport: { width: 1440, height: 1000 } });
  await context.addInitScript(([host, port]) => {
    localStorage.setItem("laserLab.connection_mode", "network");
    localStorage.setItem("laserLab.network_host", host);
    localStorage.setItem("laserLab.network_telnet_port", port);
  }, [GRBL_HOST, String(rec.port)]);
  const page = await context.newPage();
  const cancels = [];
  page.on("request", (request) => {
    if (request.url().endsWith("/api/workflow") && (request.postData() || "").includes('"cancel"')) cancels.push(request.url());
  });
  const diagnose = traceApi(page);
  try {
    await page.goto(`${API_BASE}/draw`);
    await page.locator("#nav-estop").click();
    await waitFor(() => rec.events.includes("0x18"), "画板顶栏急停必须真实写出 0x18", 5000);
    await page.getByTestId("app-dialog").getByText("已发送急停", { exact: true }).waitFor({ timeout: STEP_TIMEOUT_MS });
    assert.deepEqual(cancels, [], "急停不得走 workflow cancel");
  } catch (error) {
    await diagnose(error);
  } finally {
    await context.close();
    rec.close();
  }
});

test("[UI-04] 首页写字: 实心扫描填充真实生效 + 先走边框二次确认 + 改参数立即标过期禁用开刻", async () => {
  const rec = await startRecordingGrbl({ ackDelayMs: 0 });
  const context = await browser.newContext({ viewport: { width: 1440, height: 1000 } });
  const page = await context.newPage();
  const diagnose = traceApi(page);
  try {
    await makeText(page, rec, "OK", 8);
    const preview = page.waitForResponse((r) => r.url().endsWith("/api/text-task/generate") && r.request().postDataJSON()?.text_fill === "fill");
    await page.getByRole("radio", { name: "填满", exact: true }).click();
    const generated = await (await preview).json();
    await fresh(page);
    const fill = generated.result.artifacts.fill_options;
    assert.equal(fill.grouping, "all");
    assert.equal(fill.bidirectional, true);
    assert.equal(fill.overscan_auto, true);
    assert.ok(fill.overscan_mm > 0, "实心扫描过扫描距离必须按速度计算");
    const framingBtn = page.getByTestId("make-framing-btn");

    // 先点取消，确认机器不收任何刀路行
    const beforeCancel = rec.events.length;
    await framingBtn.click();
    await page.getByTestId("app-dialog").locator('[data-dialog-action="cancel"]').click();
    assert.equal(rec.events.slice(beforeCancel).includes("line"), false, "取消走边框不得驱动机器移动");

    // 再次点走边框并确认，机器真实收到移动指令；这次勾选“沿外轮廓”（橡皮筋，2026-11-16）
    await page.getByTestId("make-row-more").click();
    await page.getByTestId("make-more-notes").filter({ hasText: /一次填完，双向，过扫描 \d+\.\d mm（按速度自动）/ }).waitFor();
    const hull = page.getByRole("switch", { name: "走边框时贴着图案走" });
    await hull.click();
    assert.equal(await hull.getAttribute("aria-checked"), "true");
    await page.keyboard.press("Escape");
    const framed = page.waitForResponse((r) => r.url().endsWith("/api/device/framing"));
    await framingBtn.click();
    await page.getByTestId("app-dialog").filter({ hasText: /沿图形外轮廓（\d+ 个点）/ }).waitFor({ timeout: 5000 });
    await page.getByTestId("app-dialog").getByRole("button", { name: "开始走边框", exact: true }).click();
    await waitFor(() => rec.events.slice(beforeCancel).includes("line"), "确认走边框后设备必须收到移动指令");
    assert.equal((await (await framed).json()).success, true, "走边框完成");

    const assertStale = async () => {
      assert.equal(await page.getByTestId("make-primary-btn").isDisabled(), true, "改参立即禁止旧刀路开刻");
      assert.equal(await framingBtn.isDisabled(), true, "改参立即禁止旧边框对位");
      await page.locator('[data-testid="make-preview"][data-preview-state="updating"]').waitFor({ timeout: 5000 });
    };
    await page.getByTestId("make-row-more").click();
    await page.getByRole("button", { name: /^走刀与填充细项/, expanded: false }).click();
    const cross = page.getByRole("switch", { name: "交叉排线" });
    const updated = page.waitForResponse((r) => r.url().endsWith("/api/text-task/generate"));
    await cross.click();
    await assertStale();
    const crossed = (await (await updated).json()).result;
    assert.equal(crossed.artifacts.fill_options.cross_hatch, true);
    assert.notEqual(crossed.workflow_id, generated.result.workflow_id);
    await page.keyboard.press("Escape");
    await fresh(page);
    await page.getByTestId("make-text-input").fill("NEW");
    await assertStale();
    await fresh(page);
    assert.equal(await framingBtn.isEnabled(), true);
    assert.equal(await page.getByTestId("make-primary-btn").isEnabled(), true);
  } catch (error) {
    await diagnose(error);
  } finally {
    await context.close();
    rec.close();
  }
});

test("[UI-05] 画板: 自动继承工作台设备 + 导入场景与自定义参数生成预览 + relative_to_head 走边框 + 默认在线发送 + 改参数标过期拦截", async () => {
  const rec = await startRecordingGrbl({ ackDelayMs: 0 });
  const context = await browser.newContext({ viewport: { width: 1440, height: 1000 } });
  // 只写工作台连接键，验证创作画板首次进入时自动互通带入 IP 与端口
  await context.addInitScript(([host, port]) => {
    localStorage.setItem("laser-forge-conn-mode", "network");
    localStorage.setItem("laser-forge-host", host);
    localStorage.setItem("laser-forge-telnet-port", port);
  }, [GRBL_HOST, String(rec.port)]);
  const page = await context.newPage();
  let framingPayload = null;
  page.on("request", (request) => {
    if (request.url().endsWith("/api/device/framing") && request.method() === "POST") {
      framingPayload = JSON.parse(request.postData() || "{}");
    }
  });
  const diagnose = traceApi(page);
  try {
    await page.goto(API_BASE + "/draw");
    await page.locator("#nav-hardware-status").filter({ hasText: "雕刻机已连接" }).waitFor();
    await page.locator("#draw-more:enabled").click({ timeout: STEP_TIMEOUT_MS });
    const summaryCard = page.locator("#draw-dock-connection");
    await summaryCard.waitFor({ timeout: STEP_TIMEOUT_MS });
    assert.match(await summaryCard.innerText(), new RegExp(`${GRBL_HOST}:${rec.port}`), "画板应与工作台共用同一份设备连接设置");
    await page.locator("#draw-panel-close").click();

    // 导入一份包含单个实心深色矩形的 Excalidraw 场景 JSON
    const scenePayload = JSON.stringify({
      type: "excalidraw",
      version: 2,
      elements: [
        {
          id: "e2e-rect-1",
          type: "rectangle",
          x: 10,
          y: 10,
          width: 120,
          height: 80,
          angle: 0,
          strokeColor: "#1e1e1e",
          backgroundColor: "#1e1e1e",
          fillStyle: "solid",
          strokeWidth: 2,
          strokeStyle: "solid",
          roughness: 0,
          opacity: 100,
          groupIds: [],
          frameId: null,
          roundness: null,
          seed: 1,
          version: 1,
          versionNonce: 1,
          isDeleted: false,
          boundElements: null,
          updated: 1,
          link: null,
          locked: false,
        },
      ],
      appState: { viewBackgroundColor: "#ffffff" },
    });
    await page.locator("#draw-import-scene-input").setInputFiles({
      name: "e2e-box.excalidraw.json",
      mimeType: "application/json",
      buffer: Buffer.from(scenePayload, "utf8"),
    });
    await page.getByText(/已导入场景：e2e-box\.excalidraw\.json/).waitFor({ timeout: STEP_TIMEOUT_MS });

    // 打开「怎么刻」，开启这次自定义功率和速度；停手后自动出预览，再打开「预览与任务」
    await page.locator("#draw-tab-craft-btn").click();
    await page.locator("#draw-custom-params").check();
    await page.locator("#draw-custom-power").fill("45");
    await page.locator("#draw-custom-feed").fill("1400");
    await page.locator("#draw-panel-close").click();
    await page.locator("#draw-dock-send-btn:enabled").filter({ hasText: "开始雕刻" }).waitFor({ timeout: STEP_TIMEOUT_MS });
    await page.locator("#draw-dock-preview-summary").click();
    await page.locator("#draw-origin-note").waitFor({ timeout: STEP_TIMEOUT_MS });

    // 先走边框：确认后请求必须带 relative_to_head: true 且模拟器收到 G92 移动行
    const beforeFrame = rec.events.length;
    const frameLines = rec.lines.length;
    const framed = page.waitForResponse((r) => r.url().endsWith("/api/device/framing"));
    await page.locator("#draw-framing-btn").click();
    await page.getByTestId("app-dialog").getByRole("button", { name: "开始走边框", exact: true }).click();
    await waitFor(() => rec.events.slice(beforeFrame).includes("line"), "画板走边框必须驱动设备");
    assert.equal(framingPayload?.relative_to_head, true, "画板走边框必须携带 relative_to_head: true");

    assert.equal((await (await framed).json()).success, true);
    assert.ok(rec.lines.slice(frameLines).some((line) => /^G92\s/.test(line)), "画板走边框须按当前激光头设原点");

    const linesAfterFrame = rec.lines.length;
    // 打开开刻确认：默认边传边刻，按钮写「确认开刻」（不默认存 SD 卡）
    await page.locator("#draw-confirm-send-btn").click();
    await page.getByRole("dialog", { name: "开始雕刻？" }).getByRole("button", { name: "确认开刻" }).waitFor({ timeout: 5000 });
    await page.getByRole("dialog", { name: "开始雕刻？" }).getByRole("button", { name: "取消" }).click();

    assert.deepEqual(rec.lines.slice(linesAfterFrame), [], "取消开刻不得发送");
    const resized = page.waitForResponse((r) => r.url().endsWith("/api/draw/preview"));
    // 改成品宽度：新预览出来前，底栏的开刻和走边框立即禁用
    await page.locator("#draw-panel-close").click();
    await page.locator("#draw-size").click();
    await page.locator("#draw-width-mm").fill("40");
    assert.equal(await page.locator("#draw-dock-send-btn").isDisabled(), true, "改尺寸后必须禁用旧预览发送");
    assert.equal(await page.locator("#draw-frame").isDisabled(), true, "改尺寸后必须禁用旧边框对位");
    assert.equal((await (await resized).json()).success, true);
    await page.locator("#draw-dock-send-btn:enabled").waitFor();
    await page.locator("#draw-frame:enabled").waitFor();
    assert.deepEqual(rec.lines.slice(linesAfterFrame), [], "新预览不得自动发送");
  } catch (error) {
    await diagnose(error);
  } finally {
    await context.close();
    rec.close();
  }
});

test("[UI-06] 材料实验室: 合并导入确认框 + 保存不跳首项 + 标定矩阵改参过期拦截 + 开刻确认下发 + 联动写字页推荐遍数", async () => {
  const rec = await startRecordingGrbl({ ackDelayMs: 0 });
  const context = await browser.newContext({ viewport: { width: 1440, height: 1000 } });
  await context.addInitScript(([host, port]) => {
    localStorage.setItem("laser-forge-conn-mode", "network");
    localStorage.setItem("laser-forge-host", host);
    localStorage.setItem("laser-forge-telnet-port", port);
  }, [GRBL_HOST, String(rec.port)]);
  const page = await context.newPage();
  const diagnose = traceApi(page);
  try {
    await page.goto(`${API_BASE}/material-lab`);
    await page.locator("#nav-hardware-status").filter({ hasText: "雕刻机已连接" }).waitFor();
    await page.getByTestId("materials-io-btn").click();

    // 核对导入预览与默认合并策略，确认后应保留原有椴木。
    const externalLib = JSON.stringify({
      version: 1,
      power_scale: 1000,
      materials: {
        UI联动竹板: {
          aliases: ["ui-bamboo"],
          thicknesses: {
            "4": {
              cut: {
                laser_min_power: 0,
                laser_max_power: 800,
                feed_rate: 360,
                travel_rate: 3000,
                threshold: 128,
                passes: 3,
                pixel_size_mm: 0.1,
              },
            },
          },
        },
      },
    });
    await page.getByTestId("material-import-file-input").setInputFiles({
      name: "external-materials.json",
      mimeType: "application/json",
      buffer: Buffer.from(externalLib, "utf8"),
    });
    await page.getByTestId("material-import-added").filter({ hasText: "UI联动竹板" }).waitFor();
    assert.equal(await page.getByRole("radio", { name: "合并到现有库（推荐）" }).getAttribute("aria-checked"), "true");
    await page.getByTestId("material-import-confirm-btn").click();
    await page.getByTestId("material-import-preview").waitFor({ state: "detached" });
    await page.keyboard.press("Escape");
    const material = (name) => page.getByTestId("material-item").filter({ hasText: name });
    await material("椴木").waitFor();
    await material("UI联动竹板").click();
    const detail = page.locator('[data-testid="material-detail-page"][data-material-name="UI联动竹板"]');
    await detail.getByTestId("material-purpose-cut").click();
    await page.getByTestId("recipe-save-btn").click();
    await page.getByTestId("material-recipe-sheet").waitFor({ state: "detached" });
    assert.match(await detail.innerText(), /4 mm/);

    // 改参后原「确认并开始试刻」不再可用。下一次点击必须重新生成且重新确认。
    await detail.getByTestId("material-detail-test-btn").click();
    await page.getByText(/更多：测试类型/).click();
    await page.getByRole("radio", { name: "参数网格", exact: true }).click();
    await page.getByRole("radio", { name: "切断", exact: true }).click();
    await setStepper(page, "行数", 2);
    await setStepper(page, "列数", 2);
    const preview = () => page.waitForResponse((r) => r.url().endsWith("/api/material-lab/preview"));
    const start = page.getByTestId("test-burn-start-btn");
    const original = preview();
    await page.getByTestId("test-burn-preview-only-btn").click();
    const first = (await (await original).json()).result;
    assert.ok(first.calibration_id);
    await start.filter({ hasText: "确认并开始试刻" }).waitFor();
    await page.getByLabel("最大功率").fill("85");
    assert.equal((await start.innerText()).trim(), "开始试刻", "旧矩阵不可直接发送");
    const sends = [];
    page.on("request", (r) => {
      if (r.url().endsWith("/api/material-lab/send")) sends.push(r.postDataJSON());
    });
    const regenerated = preview();
    await start.click();
    const next = (await (await regenerated).json()).result;
    assert.ok(next.calibration_id && next.calibration_id !== first.calibration_id);
    const prompt = dialog(page);
    await prompt.filter({ hasText: "UI联动竹板" }).waitFor();
    assert.match(await prompt.innerText(), /切割.*4 格/);
    assert.match(await prompt.innerText(), /85%/);
    assert.deepEqual(sends, []);
    assert.equal(rec.events.includes("line"), false, "重新确认前不能试刻");
    await prompt.locator('[data-dialog-action="cancel"]').click();
    await prompt.waitFor({ state: "detached" });
    assert.deepEqual(sends, [], "取消确认不能发送");
    assert.equal(rec.events.includes("line"), false);
    await start.filter({ hasText: "确认并开始试刻" }).click();
    await prompt.getByRole("button", { name: "确认开始试刻", exact: true }).click();
    await page.getByTestId("test-burn-status").filter({ hasText: "刻好了" }).waitFor({ timeout: STEP_TIMEOUT_MS });
    assert.deepEqual(sends.map((req) => req.calibration_id), [next.calibration_id]);
    assert.ok(rec.events.includes("line"));
    // 任务面板显示约 5 秒「已结束」后自动收起，收起后 Esc 关的才是试刻弹层
    await page.locator("#job-progress-dock").waitFor({ state: "detached" });
    await page.keyboard.press("Escape");
    await page.getByTestId("test-burn-sheet").waitFor({ state: "detached" });
    await detail.getByTestId("material-detail-use-btn").click();
    await page.getByTestId("make-text-input").fill("竹");
    await page.getByTestId("make-row-more").click();
    await page.getByRole("switch", { name: "纯文字整件切穿" }).click();
    await page.keyboard.press("Escape");
    await page.getByTestId("make-row-material").filter({ hasText: "UI联动竹板" }).filter({ hasText: "4 mm" }).waitFor();
    await page.getByTestId("make-row-power").filter({ hasText: /80% · 360 mm\/min · 3 遍/ }).waitFor();
  } catch (error) {
    await diagnose(error);
  } finally {
    await context.close();
    rec.close();
  }
});

test("[UI-07] 统一连接与常驻画板切页: 切到首页改连接后按顶栏急停只由首页发给新设备，隐藏画板不抢急停；切回画板同步新连接", async () => {
  const recDraw = await startRecordingGrbl({ ackDelayMs: 0 });
  const recHome = await startRecordingGrbl({ ackDelayMs: 0 });
  const context = await browser.newContext({ viewport: { width: 1440, height: 1000 } });
  await context.addInitScript(([host, drawPort]) => {
    localStorage.setItem("laser-forge-conn-mode", "network");
    localStorage.setItem("laser-forge-host", host);
    localStorage.setItem("laser-forge-telnet-port", drawPort);
  }, [GRBL_HOST, String(recDraw.port)]);
  const page = await context.newPage();
  const diagnose = traceApi(page);
  try {
    // 尝试给画板存档写入连接字段，后端丢弃连接字段
    const saved = await page.request.post(`${API_BASE}/api/draw/state`, {
      data: { form: { connection_mode: "network", network_host: GRBL_HOST, network_telnet_port: String(recHome.port) } },
    });
    assert.equal(saved.status(), 200);
    const savedForm = (await saved.json()).result.form;
    for (const key of ["connection_mode", "network_host", "network_telnet_port"]) {
      assert.equal(Object.hasOwn(savedForm, key), false, `后端必须丢弃 ${key}`);
    }

    // 1. 先打开创作画板，让 #draw-keepalive 常驻挂载（当前连接为 recDraw）
    await page.goto(`${API_BASE}/draw`);
    const keepAlive = page.locator("#draw-keepalive");
    await keepAlive.waitFor({ state: "visible", timeout: STEP_TIMEOUT_MS });
    const original = await keepAlive.elementHandle();
    const checkDrawTarget = async (port) => {
      await page.locator("#draw-more:enabled").click();
      assert.ok((await page.locator("#draw-dock-connection").innerText()).includes(GRBL_HOST + ":" + port));
      await page.locator("#draw-panel-close").click();
    };
    await checkDrawTarget(recDraw.port);
    await page.locator("#nav-hardware-status").filter({ hasText: "雕刻机已连接" }).waitFor();
    // 2. 切到首页，画板保留原节点但不可见，改连另一台模拟器。
    await nav(page, "首页").click();
    await page.getByTestId("home-make-text").waitFor();
    await keepAlive.waitFor({ state: "hidden" });
    assert.equal(await original.evaluate((el) => el.isConnected && el.ariaHidden === "true"), true);
    await connect(page, recHome.port);

    // 3. 在首页按顶栏急停：必须只由首页向设备 B 写出 0x18，隐藏画板（无在途任务）不得重复弹框或误停设备 A
    const homeBefore = recHome.events.length;
    await page.locator("#nav-estop").click();
    await waitFor(() => recHome.events.slice(homeBefore).includes("0x18"), "切到首页后顶栏急停必须向当前设备写出 0x18", 5000);
    await page.getByTestId("app-dialog").getByText("已发送急停", { exact: true }).waitFor({ timeout: STEP_TIMEOUT_MS });
    assert.equal(recDraw.events.includes("0x18"), false, "切换目标后不得向旧设备发急停");
    await page.getByTestId("app-dialog").getByRole("button", { name: "确定", exact: true }).click();
    await page.getByTestId("app-dialog").waitFor({ state: "detached", timeout: STEP_TIMEOUT_MS });

    // 4. 切回创作画板：自动同步显示设备 B，再通过顶栏硬件胶囊切回设备 A 后按顶栏急停，向设备 A 写出 0x18
    await nav(page, "画板").click();
    await keepAlive.waitFor({ state: "visible" });
    assert.equal(await original.evaluate((el) => el === document.getElementById("draw-keepalive")), true);
    await checkDrawTarget(recHome.port);
    await connect(page, recDraw.port, { escape: true });
    await checkDrawTarget(recDraw.port);

    const drawBeforeBack = recDraw.events.length;
    const homeBeforeBack = recHome.events.length;
    await page.locator("#nav-estop").click();
    await waitFor(() => recDraw.events.slice(drawBeforeBack).includes("0x18"), "切回画板后顶栏急停必须向当前统一目标写出 0x18", 5000);
    await page.getByTestId("app-dialog").getByText("已发送急停", { exact: true }).waitFor({ timeout: STEP_TIMEOUT_MS });
    assert.equal(recHome.events.slice(homeBeforeBack).includes("0x18"), false, "不得向非当前目标设备发急停");
  } catch (error) {
    await diagnose(error);
  } finally {
    await context.close();
    recDraw.close();
    recHome.close();
  }
});

test("[UI-08] 设备页现场移头与对刀原点: 未探测时按钮禁用，握手通过后回起点取消零发送、单击标明距离的方向后经 /api/safe-action 到达模拟器", async () => {
  const rec = await startRecordingGrbl({ ackDelayMs: 0 });
  const context = await browser.newContext({ viewport: { width: 1440, height: 1000 } });
  const page = await context.newPage();
  const diagnose = traceApi(page);
  try {
    await page.goto(API_BASE + "/");
    await connect(page, rec.port, { probe: false });
    await nav(page, "设备").click();
    await page.getByTestId("device-entry-laser").click();
    // 1. 面板默认收起；展开后因尚未握手探测，点动与设原点按钮禁用
    assert.equal(await page.locator("#laser-jog").count(), 0);
    await page.locator("#laser-open-jog").click();
    assert.equal(await page.locator("#laser-jog-x-plus").isDisabled(), true, "未连接时点动按钮必须禁用");
    assert.match(await page.locator("#laser-jog-reason").innerText(), /尚未连接|连接设备/);

    // 2. 在统一连接弹窗完成握手探测后，移头面板按钮解锁可用
    assert.equal(await page.locator("#laser-jog-set-origin").isDisabled(), true);
    await page.keyboard.press("Escape");
    await connect(page, rec.port);
    await page.locator("#laser-open-jog").click();
    assert.equal(await page.locator("#laser-jog-x-plus").isDisabled(), false, "握手通过后点动按钮可用");

    // 3. 选 5 mm 步长：回起点取消确认时模拟器不收任何运动指令；确认后经 /api/safe-action 收到 M5 / G91 / G0 X5.000 Y0.000 F1000 / G90
    await page.locator("#laser-jog-step").getByRole("radio", { name: "5", exact: true }).click();
    const linesBefore = rec.lines.length;
    await page.locator("#laser-jog-return-origin").click();
    // 弹窗右上角关闭钮的 aria-label 也是“取消”，点底部的取消按钮
    await page.getByTestId("app-dialog").locator('[data-dialog-action="cancel"]').click();
    await page.getByTestId("app-dialog").waitFor({ state: "detached", timeout: STEP_TIMEOUT_MS });
    assert.deepEqual(rec.lines.slice(linesBefore), [], "取消回起点确认不得向模拟器发送任何指令");

    const jog = page.waitForRequest((req) => req.url().endsWith("/api/safe-action"));
    await page.getByRole("button", { name: /向右 5 mm/ }).click();
    await waitFor(
      () => {
        const lines = rec.lines.slice(linesBefore);
        return lines.includes("G0 X5.000 Y0.000 F1000") && lines.includes("G90");
      },
      "确认点动后模拟器必须收到 5mm 相对移动指令与 G90 恢复",
    );
    assert.equal((await jog).postDataJSON().confirmed, true);
    const jogLines = rec.lines.slice(linesBefore);
    assert.ok(jogLines.includes("M5") && jogLines.includes("G91") && jogLines.includes("G90"), `点动须包含关光与 G91/G90 恢复: ${jogLines.join(" | ")}`);
  } catch (error) {
    await diagnose(error);
  } finally {
    await context.close();
    rec.close();
  }
});

test("[UI-09] 统一两点对位全流程（FakeGrbl）：开刻弹层单次点击展开、点动确认移动、点射确认出光、记录两点并生成对位预览", async () => {
  const rec = await startRecordingGrbl({ ackDelayMs: 0, trackPosition: true });
  const context = await browser.newContext({ viewport: { width: 1440, height: 1000 } });
  const page = await context.newPage();
  const diagnose = traceApi(page);
  try {
    await makeText(page, rec, "MOSS", 12);
    await page.getByTestId("make-row-more").click();
    await page.getByTestId("make-more-sheet").waitFor();

    // 1. 单次点击即展开（无套娃折叠），未开启点动前不显示十字方向键
    await page.locator("#wb-registration-toggle").click();
    await page.locator("#wb-reg-arm-jog").waitFor();
    assert.equal(await page.getByRole("group", { name: "十字点动方向" }).count(), 0);
    assert.equal(await page.locator("#wb-reg-preview").isDisabled(), true);

    // 2. 选自定义设计点 (0, 0) 与 (20, 0)，确保距离确定且与点动一致
    await page.locator("#wb-reg-anchor-1").click();
    await page.getByTestId("wb-reg-anchor-1-picker").getByRole("option", { name: /自定义/ }).click();
    await page.locator("#wb-reg-custom-1-x").fill("0");
    await page.locator("#wb-reg-custom-1-y").fill("0");

    await page.locator("#wb-reg-anchor-2").click();
    await page.getByTestId("wb-reg-anchor-2-picker").getByRole("option", { name: /自定义/ }).click();
    await page.locator("#wb-reg-custom-2-x").fill("20");
    await page.locator("#wb-reg-custom-2-y").fill("0");

    // 3. 记录第 1 个标记点（MPOS 0, 0）
    await page.locator("#wb-reg-record-1").click();
    await page.locator("#wb-registration").filter({ hasText: /已记下 0\.00, 0\.00（MPOS）/ }).waitFor();

    // 4. 开启点动（先安全确认），选 10 mm 步长向右移动两次到 (20, 0)
    await page.locator("#wb-reg-arm-jog").click();
    const armConfirm = dialog(page).getByRole("button", { name: "开启点动", exact: true });
    await armConfirm.waitFor();
    await armConfirm.click();
    await dialog(page).waitFor({ state: "detached" });

    await page.locator("#wb-reg-step").getByRole("radio", { name: "10 mm", exact: true }).click();
    await page.locator("#wb-reg-jog-x\\+").click();
    await waitFor(() => Math.abs(rec.getPosition().x - 10) < 0.01, "第一次点动应使 FakeGrbl 移至 X=10");
    await page.locator("#wb-reg-jog-x\\+").click();
    await waitFor(() => Math.abs(rec.getPosition().x - 20) < 0.01, "第二次点动应使 FakeGrbl 移至 X=20");

    // 5. 低功率点射：默认关闭，打开后点「照一下」必须先弹含护目镜提醒的确认框，确认后才发 M3/M5
    const linesBeforeFire = rec.lines.length;
    await page.locator("#wb-reg-pointer-enable").click();
    await page.locator("#wb-reg-pointer-fire").click();
    const fireDlg = dialog(page);
    await fireDlg.waitFor();
    assert.match(await fireDlg.innerText(), /护目镜/);
    await fireDlg.locator('[data-dialog-action="confirm"]').click();
    await fireDlg.waitFor({ state: "detached" });
    await waitFor(
      () => rec.lines.slice(linesBeforeFire).some((l) => /^M3\s+S/i.test(l)) && rec.lines.slice(linesBeforeFire).some((l) => /^M5\b/i.test(l)),
      "确认点射后模拟器必须收到 M3 出光与 M5 关光",
    );

    // 6. 记录第 2 个标记点（MPOS 20, 0）并生成对位预览
    await page.locator("#wb-reg-record-2").click();
    await page.locator("#wb-registration").filter({ hasText: /已记下 20\.00, 0\.00（MPOS）/ }).waitFor();
    assert.equal(await page.locator("#wb-reg-preview").isDisabled(), false);

    const previewReq = page.waitForResponse((res) => res.url().endsWith("/api/registration/preview") && res.status() === 200);
    await page.locator("#wb-reg-preview").click();
    const previewJson = await (await previewReq).json();
    assert.equal(previewJson.success, true, "对位预览接口应成功返回");
    await page.locator("#wb-reg-result").waitFor();
    assert.match(await page.locator("#wb-reg-result").innerText(), /旋转/);

    // 7. 「重新来」清空两点并自动关闭点动与点射
    await page.locator("#wb-reg-reset").click();
    assert.equal(await page.getByRole("group", { name: "十字点动方向" }).count(), 0);
    assert.equal(await page.locator("#wb-reg-pointer-fire").count(), 0);
    assert.equal(await page.locator("#wb-reg-preview").isDisabled(), true);
  } catch (error) {
    await diagnose(error);
  } finally {
    await context.close();
    rec.close();
  }
});

test("[UI-10] 紧急红条同任务停稳+气泵合一（真实 moss-host + FakeGrbl 断线）：单条第 1 档展示与一次确认同时清除两端记录", async () => {
  const rec = await startRecordingGrbl({
    ackDelayMs: 25,
    dropAfterPattern: /^M8\b/i,
    dropAfterLinesFollowingMatch: 2,
  });
  const context = await browser.newContext({ viewport: { width: 1440, height: 1000 } });
  const page = await context.newPage();
  const diagnose = traceApi(page);
  try {
    await page.goto(API_BASE + "/");
    await connect(page, rec.port);

    // 1. 通过真实首页「打开文件」上传含 M8 气泵指令的 G-code，开刻途中由模拟器主动断开 TCP 触发断线
    const gcodeLines = [
      "G21",
      "G90",
      "M8",
      "M4 S120",
      ...Array.from({ length: 30 }, (_, i) => `G1 X${(i + 1).toFixed(1)} Y0.0 F1200`),
      "M5",
      "M9",
    ];
    const [chooser] = await Promise.all([
      page.waitForEvent("filechooser"),
      page.getByTestId("home-make-gcode").click(),
    ]);
    await chooser.setFiles({
      name: "e2e_air_drop.gcode",
      mimeType: "text/plain",
      buffer: Buffer.from(`${gcodeLines.join("\n")}\n`, "utf8"),
    });
    await fresh(page);

    await page.getByTestId("make-primary-btn").filter({ hasText: "开始雕刻" }).click();
    const confirmSend = dialog(page).getByRole("button", { name: "确认开刻", exact: true });
    await confirmSend.waitFor();
    await confirmSend.click();
    await dialog(page).waitFor({ state: "detached" });

    // 2. 等待真实后端在断线后把同一 job_id 同时写入 uncertain_jobs 与 manual_air_off_alerts
    let matchedJobId = "";
    let confirmToken;
    const deadline = Date.now() + STEP_TIMEOUT_MS;
    while (Date.now() < deadline) {
      const res = await (await fetch(`${API_BASE}/api/jobs/stop-targets`)).json();
      const jobs = res.result?.jobs || [];
      const airs = res.result?.manual_air_off_alerts || [];
      const hit = jobs.find((j) => j.state === "unknown" && airs.some((a) => a.job_id === j.job_id));
      if (hit) {
        matchedJobId = hit.job_id;
        confirmToken = hit.confirm_token;
        assert.ok(typeof confirmToken === "string" && confirmToken.length > 0);
        assert.equal(hit.clears_stop, true);
        assert.equal(hit.clears_air, true);
        assert.equal(airs.find((a) => a.job_id === matchedJobId).confirm_token, confirmToken);
        break;
      }
      await new Promise((r) => setTimeout(r, 80));
    }
    assert.ok(matchedJobId, "真实 moss-host 在含 M8 断线后必须对同一 job_id 同时产生停机未确认与气泵提醒");

    // 3. 真实前端红条必须将同任务两类合为 1 条（第 1 档，无“还有 1 条”），单按钮写明「已确认停稳并关气泵」
    const bar = page.locator("#emergency-alert-bar");
    await bar.waitFor({ state: "visible", timeout: STEP_TIMEOUT_MS });
    assert.equal(await bar.getAttribute("data-emergency-count"), "1", "同 job_id 两类提醒必须合为 1 条展示");
    assert.equal(await page.getByTestId("emergency-more-toggle").count(), 0, "合一后不得再拆成“还有 1 条”");
    const barText = await bar.innerText();
    assert.match(barText, /停机结果未确认，且请手动关闭气泵/);
    assert.match(barText, /激光已熄灭.*激光头已停稳.*气泵已手动关闭/);
    assert.equal((await page.getByTestId("emergency-primary-action").innerText()).trim(), "已确认停稳并关气泵");

    // 4. 点红条主按钮弹出确认框，确认框逐项写全三项，确认后发一次 /api/jobs/acknowledge-stop 并同时清空后端两端记录
    await page.getByTestId("emergency-primary-action").click();
    const ackDlg = dialog(page);
    await ackDlg.waitFor();
    const ackDlgText = await ackDlg.innerText();
    assert.match(ackDlgText, /激光已熄灭/);
    assert.match(ackDlgText, /激光头已完全停稳/);
    assert.match(ackDlgText, /气泵已手动关闭/);

    const ackResponsePromise = page.waitForResponse(
      (res) => res.url().endsWith("/api/jobs/acknowledge-stop") && res.request().method() === "POST",
    );
    await ackDlg.locator('[data-dialog-action="confirm"]').click();
    const ackResponse = await ackResponsePromise;
    assert.equal(ackResponse.status(), 200);
    const ackReqBody = ackResponse.request().postDataJSON();
    assert.deepEqual(ackReqBody, { job_id: matchedJobId, confirmed: true, confirm_token: confirmToken });
    const ackJson = await ackResponse.json();
    assert.equal(ackJson.success, true);
    assert.equal(ackJson.result?.acknowledged, true);
    assert.equal(ackJson.result?.air_off_acknowledged, true);

    await bar.waitFor({ state: "detached", timeout: STEP_TIMEOUT_MS });
    const afterTargets = await (await fetch(`${API_BASE}/api/jobs/stop-targets`)).json();
    assert.deepEqual(afterTargets.result?.jobs || [], [], "确认后后端 uncertain_jobs 应清空");
    assert.deepEqual(afterTargets.result?.manual_air_off_alerts || [], [], "确认后后端 manual_air_off_alerts 应同步清空");
  } catch (error) {
    await diagnose(error);
  } finally {
    await context.close();
    rec.close();
  }
});
