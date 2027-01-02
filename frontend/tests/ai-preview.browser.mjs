// AI 生成任务的桌面预览窗浏览器测试（2026-11-06 用户决定：不管语音还是打字，AI 生成后必须在界面上
// 弹出预览，点同意才开刻；严格模式关闭时也可以口头确认，开启时只能在界面同意）。
// 全部为回环假数据：不连设备、不连真实后端。
// Run: node tests/ai-preview.browser.mjs   (from frontend/; needs Playwright)
import assert from "node:assert/strict";
import { openTestEnv, trackApiRequests, waitUntil } from "./_harness.mjs";

// 1×1 透明 PNG
const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "base64");

const { local, newContext, close } = await openTestEnv();
try {
  const context = await newContext({ viewport: { width: 1440, height: 1000 } });
  await context.clock.install();
  const page = await context.newPage();
  const settled = trackApiRequests(page);
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));

  const now = Math.floor(Date.now() / 1000);
  const aiRecord = (id, overrides = {}) => ({
    workflow_id: id,
    status: "preview_ready",
    origin: "mcp_bridge",
    source_type: "text",
    created_at: now,
    input: { text: "生日快乐", material: "椴木", thickness_mm: 3 },
    artifacts: {
      gcode_sha256: ["wf-ai-1", "wf-ai-2"].includes(id) ? "f".repeat(64) : "",
      image_file: `${id}.png`,
      width_mm: 60,
      height_mm: 20,
      actual_params: { laser_max_power: 420, power_scale: 1000, feed_rate: 1800, passes: 1 },
      time_estimate: { estimated_seconds: 150 },
      text_fill: "outline",
      origin: "center",
      origin_note: "开刻前把激光头移到木牌中心",
      frame_mm: { min_x: -30, max_x: 30, min_y: -10, max_y: 10 },
    },
    ...overrides,
  });

  // ---------- 有状态的假后端 ----------
  const posts = [];
  const state = {
    strict: false,
    workflows: [
      aiRecord("wf-ai-1"),
      // 桌面自己生成的预览、旧版没有来源的记录都不弹
      aiRecord("wf-desktop", { origin: "desktop" }),
      aiRecord("wf-legacy", { origin: undefined }),
    ],
    approvals: [],
    generation: "a".repeat(32),
    infoGate: null,
  };
  const setStatus = (id, status) => {
    state.workflows = state.workflows.map((item) => (item.workflow_id === id ? { ...item, status } : item));
  };
  await page.exposeFunction("__fakeInvoke", async (command) => {
    if (command === "get_backend_origin") return "http://127.0.0.1:9666";
    if (command === "get_desktop_session") return "a".repeat(64);
    if (command === "desktop_notify") return { shown: false, reason: "focused" };
    if (command === "voice_status") return { mode: "official", settings: {}, server: {}, device: {}, strict: { enabled: state.strict }, mcp: { endpoints: [], tools: [] } };
    throw new Error(`Synthetic Tauri command unavailable: ${command}`);
  });
  await context.addInitScript(() => {
    window.__TAURI__ = { core: { invoke: (command, args) => window.__fakeInvoke(command, args) }, event: { listen: async () => () => {} } };
    // 雕刻工作台保存的设备目标（文档占位地址，回环假后端不会真的连接）
    localStorage.setItem("laser-forge-conn-mode", "network");
    localStorage.setItem("laser-forge-host", "192.0.2.10");
    localStorage.setItem("laser-forge-telnet-port", "23");
  });
  const json = (route, result) => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result }) });
  await context.route("**/*", async (route) => {
    const request = route.request();
    const target = new URL(request.url());
    if (target.origin === new URL(local).origin) {
      if (!target.pathname.startsWith("/api/") && !target.pathname.startsWith("/v1/") && !target.pathname.startsWith("/preview")) {
        return route.continue();
      }
    } else if (!(target.hostname === "127.0.0.1" && target.port === "9666")) {
      return route.abort("blockedbyclient");
    }
    const body = request.postDataJSON?.() || {};
    if (request.method() === "POST") posts.push({ path: target.pathname, body });
    if (target.pathname === "/api/system/info") {
      if (state.infoGate) {
        state.infoGate.reached();
        await state.infoGate.opened;
      }
      return json(route, {
        launch_generation: state.generation, mcp: { connected: false },
        voice: { mode: "official", phase: "idle", level: 0 },
        pending_approval_sig: state.approvals.map((item) => item.approval_id).join(","),
        ai_preview_sig: state.workflows.map((item) => `${item.workflow_id}:${item.status}`).join(","),
      });
    }
    if (target.pathname === "/api/workflow" && body.action === "recent") return json(route, { workflows: state.workflows });
    if (target.pathname === "/v1/approvals") return json(route, { approvals: state.approvals, server_time: now, ttl_seconds: 120 });
    if (target.pathname === "/api/workflow" && body.action === "confirm_send") {
      setStatus(body.workflow_id, "sending");
      return json(route, { workflow_id: body.workflow_id, status: "sending" });
    }
    if (target.pathname === "/api/workflow" && body.action === "cancel") {
      setStatus(body.workflow_id, "cancelled");
      return json(route, { workflow_id: body.workflow_id, status: "cancelled" });
    }
    if (target.pathname === "/api/workflow" && body.action === "status") {
      const record = state.workflows.find((item) => item.workflow_id === body.workflow_id);
      return json(route, record || { workflow_id: body.workflow_id, status: "sending" });
    }
    if (target.pathname.endsWith("/material-lab/bootstrap")) {
      const raster = (power, feed) => ({
        engrave: { raster: { laser_min_power: 0, laser_max_power: power, feed_rate: feed, travel_rate: 3000, threshold: 128, passes: 1, pixel_size_mm: 0.1 } },
      });
      return json(route, {
        source_path: "materials.json",
        materials: {
          power_scale: 1000,
          materials: {
            椴木: { aliases: ["木板"], thicknesses: { 3: raster(500, 1800), 5: raster(620, 1500) } },
            亚克力: { aliases: [], thicknesses: { 3: raster(600, 1200) } },
          },
        },
      });
    }
    if (target.pathname === "/preview") return route.fulfill({ status: 200, contentType: "image/png", body: PNG });
    if (target.pathname === "/api/device/framing") return json(route, { laser_on: false });
    if (target.pathname === "/v1/material-lab/bootstrap") {
      return json(route, { materials: { power_scale: 1000, materials: { 椴木: { display_name: "椴木", thicknesses: { 3: {} } } } } });
    }
    return json(route, { mcp: {}, approvals: [], jobs: [] });
  });

  await page.goto(`${local}`, { waitUntil: "domcontentloaded" });

  // 1. AI 生成的预览在任何页面自动弹出，显示内容、材料、参数、尺寸、时长与工作台保存的设备
  const card = page.locator("#ai-preview-card");
  await card.waitFor({ timeout: 20_000 });
  const text = await card.innerText();
  assert.match(text, /小智生成了雕刻预览/);
  assert.match(text, /文字“生日快乐”/);
  assert.match(text, /椴木 · 3 mm/);
  assert.match(text, /功率 42%/);
  assert.doesNotMatch(text, /420\/1000（42%）/);
  assert.match(text, /60 × 20 mm/);
  assert.match(text, /约 3 分钟/);
  assert.equal((await page.locator("#ai-preview-frame").innerText()).trim(), "走边框");
  await page.locator("#ai-preview-more-details-toggle").click();
  assert.match(await page.locator("#ai-preview-more-details").innerText(), /420\/1000/);
  await page.locator("#ai-preview-more-details-toggle").click();
  assert.equal(await page.locator("#ai-preview-target").innerText(), "192.0.2.10:23");
  await page.locator("#ai-preview-strict-hint").filter({ hasText: "也可以直接对小智说「确认开刻」" }).waitFor();
  assert.doesNotMatch(text, /wf-desktop|wf-legacy/);

  // 1b. 起点提示醒目显示；“先走边框”确认后以激光头当前位置为原点、不出光地绕预览范围一圈
  assert.equal(await page.locator("#ai-preview-origin").innerText(), "开刻前把激光头移到木牌中心");
  assert.match(await page.locator("#ai-preview-notes").innerText(), /刻法：只描轮廓/);
  await page.locator("#ai-preview-frame").click();
  const frameDialog = page.getByRole("alertdialog").filter({ has: page.getByRole("button", { name: "开始走边框", exact: true }) });
  await frameDialog.waitFor();
  assert.match(await frameDialog.innerText(), /60 × 20 mm/);
  await frameDialog.getByRole("button", { name: "开始走边框", exact: true }).click();
  await page.locator("#ai-preview-framing-status").filter({ hasText: "走边框完成" }).waitFor();
  assert.deepEqual(posts.find((item) => item.path === "/api/device/framing").body, {
    connection_mode: "network",
    network_host: "192.0.2.10",
    network_telnet_port: 23,
    relative_to_head: true,
    min_x: -30,
    max_x: 30,
    min_y: -10,
    max_y: 10,
    feed_rate: 2000,
    power: 0,
  });

  // 2. 不勾现场确认不能开刻；勾选后同意 → confirm_send 只带本任务与设备目标，随后显示发送进度
  assert.equal(await page.locator("#ai-preview-start").isDisabled(), true);
  await page.locator("#ai-preview-site-check").check();
  await page.locator("#ai-preview-start").click();
  await page.locator("#send-overlay.show").waitFor();
  assert.deepEqual(
    await page.evaluate(() => ({ id: document.activeElement?.id, tabIndex: document.activeElement?.getAttribute("tabindex") })),
    { id: "send-overlay", tabIndex: "-1" },
    "同意开刻转入发送浮层时聚焦浮层容器本身而非取消按钮（F4）",
  );
  await page.keyboard.press("Enter");
  assert.equal(posts.filter((item) => item.body.action === "cancel").length, 0, "在发送浮层容器上误按回车不会取消刚开刻的任务（F4）");
  assert.match(await page.locator("#send-title").innerText(), /AI 任务/);
  const send = posts.find((item) => item.body.action === "confirm_send");
  const { launch_id: launchId, ...sendRest } = send.body;
  assert.match(launchId || "", /^lnch-[a-f0-9]{32}-[a-z0-9_-]{8,64}$/i, "AI 预览开刻必须带合法 launch_id");
  assert.deepEqual(sendRest, {
    action: "confirm_send",
    workflow_id: "wf-ai-1",
    confirmed: true,
    connection_mode: "network",
    network_host: "192.0.2.10",
    network_telnet_port: 23,
  });
  const waitFocusTrapSettled = () =>
    page.evaluate(() => new Promise((resolve) => setTimeout(() => requestAnimationFrame(resolve), 0)));
  const waitSendCompletedAndClose = async () => {
    await page.waitForFunction(
      () =>
        !document.querySelector("#send-overlay.show")
        || document.querySelector("#send-status-desc")?.getAttribute("data-status") === "completed",
      null,
      { timeout: 15_000 },
    );
    const closeBtn = page.locator("#send-overlay.show button", { hasText: "关闭" });
    if (await closeBtn.count()) {
      await closeBtn.first().click();
      await page.locator("#send-overlay.show").waitFor({ state: "detached", timeout: 5_000 });
    }
  };

  setStatus("wf-ai-1", "completed");
  await page.clock.fastForward(1_100);
  await waitSendCompletedAndClose();

  // 3. 严格模式开启：提示只能在界面同意；“取消这个任务”走 workflow cancel；用户正在输入框打字时自动弹窗不抢焦（F4）
  await page.locator("nav.m-ftabs button", { hasText: "材料" }).click();
  await page.getByTestId("materials-search-input").waitFor();
  await page.getByTestId("materials-search-input").focus();
  state.strict = true;
  state.workflows = [aiRecord("wf-ai-2", { origin: "voice", created_at: now + 1 }), ...state.workflows];
  await page.clock.fastForward(3_100);
  await page.locator("#ai-preview-card").filter({ hasText: "MOSS 语音生成了雕刻预览" }).waitFor({ timeout: 10_000 });
  await waitFocusTrapSettled();
  assert.equal(await page.evaluate(() => document.activeElement?.dataset.testid), "materials-search-input", "用户在模态外输入框时 AI 预览窗不抢焦点（F4）");
  await page.keyboard.press(" ");
  assert.equal(await page.locator("#ai-preview-card").count(), 1, "继续输入空格不会误点关闭按钮收起 AI 预览窗（F4）");
  await page.locator("#ai-preview-strict-hint").filter({ hasText: "口头确认不会直接开刻" }).waitFor();
  await page.locator("#ai-preview-site-check").check();
  assert.equal(await page.locator("#ai-preview-repeat-check").count(), 1, "新编号同刀路也需勾选换料");
  assert.equal(await page.locator("#ai-preview-start").isDisabled(), true);
  await page.locator("#ai-preview-discard").click();
  await card.waitFor({ state: "detached", timeout: 10_000 });
  assert.deepEqual(posts.filter((item) => item.body.action === "cancel").map((item) => item.body), [{ action: "cancel", workflow_id: "wf-ai-2" }]);

  // 4. 严格模式下 AI 口头确认生成了审批：交给审批卡，本窗口不重复弹出；审批卡弹出同样不抢模态外输入框焦点（F4）
  await page.getByTestId("materials-search-input").waitFor();
  await page.getByTestId("materials-search-input").focus();
  state.workflows = [aiRecord("wf-ai-3", { origin: "gateway", created_at: now + 2 }), ...state.workflows];
  state.approvals = [{ approval_id: "ap-1", status: "pending", created_at: now, kind: "workflow_confirm_send", target_record: "wf-ai-3", source: "gateway", digest: "d".repeat(64), summary: "开始加工", expires_at: now + 120, target: {} }];
  await page.clock.fastForward(3_100);
  await page.locator("#approval-card").waitFor({ timeout: 10_000 });
  await waitFocusTrapSettled();
  assert.equal(await page.evaluate(() => document.activeElement?.dataset.testid), "materials-search-input", "用户在模态外输入框时审批卡不抢焦点（F4）");
  await page.keyboard.press(" ");
  assert.equal(await page.locator("#approval-card").count(), 1, "继续输入空格不会误关审批卡（F4）");
  assert.equal(await page.locator("#ai-preview-card").count(), 0, "进入审批的任务不再弹 AI 预览窗");
  await page.locator("#approval-later").click();
  state.approvals = [];
  setStatus("wf-ai-3", "cancelled");

  // 5. 严格模式关闭：用户对小智口头确认、AI 开始发送后，预览窗自动切到发送进度（可取消 / 急停）
  state.strict = false;
  state.workflows = [aiRecord("wf-ai-4", { origin: "voice", created_at: now + 3 }), ...state.workflows];
  await page.clock.fastForward(3_100);
  await page.locator("#ai-preview-card").filter({ hasText: "MOSS 语音生成了雕刻预览" }).waitFor({ timeout: 10_000 });
  setStatus("wf-ai-4", "sending");
  await page.clock.fastForward(3_100);
  await page.locator("#send-overlay.show").waitFor({ timeout: 10_000 });
  assert.equal(await page.locator("#ai-preview-card").count(), 0);
  assert.equal(posts.filter((item) => item.body.action === "confirm_send").length, 1, "口头确认路径不由桌面再发一次");
  setStatus("wf-ai-4", "completed");
  await page.clock.fastForward(1_100);
  await waitSendCompletedAndClose();

  // 6. 未配置设备地址时，AI 预览窗就地提供「配置设备连接」入口且 DeviceConnectionModal (z-index 126) 浮在预览窗 (125) 之上
  await page.evaluate(() => {
    localStorage.setItem("laser-forge-host", "");
    window.dispatchEvent(new Event("storage"));
  });
  state.workflows = [aiRecord("wf-ai-5", { origin: "voice", created_at: now + 4 }), ...state.workflows];
  await page.clock.fastForward(3_100);
  await page.locator("#ai-preview-card").filter({ hasText: "还没有配置设备地址" }).waitFor({ timeout: 10_000 });
  await page.locator("#ai-preview-alert-open-conn").click();
  const connModal = page.locator("#device-connection-modal");
  await connModal.waitFor({ timeout: 5_000 });
  const modalBox = await connModal.boundingBox();
  const topHit = await page.evaluate(([x, y]) => Boolean(document.elementFromPoint(x, y)?.closest("#device-connection-modal")), [
    modalBox.x + modalBox.width / 2,
    modalBox.y + modalBox.height / 2,
  ]);
  assert.equal(topHit, true, "连接配置弹窗层级必须高于 AI 预览窗，不被预览窗遮住");
  await connModal.locator("#conn-network-host").fill("192.0.2.55");
  await page.keyboard.press("Escape");
  await connModal.waitFor({ state: "detached", timeout: 5_000 });
  assert.equal(await page.locator("#ai-preview-card").count(), 1, "按 Escape 只关闭栈顶连接弹窗，AI 预览窗保持打开");
  assert.equal(await page.locator("#ai-preview-target").innerText(), "192.0.2.55:23", "配置完成后 AI 预览窗目标设备即时同步");
  // 再按一次 Escape：AI 预览窗作为当前栈顶模态框按“稍后再看”收起（不取消任务），来新预览或重开后可逐条处理完
  await page.keyboard.press("Escape");
  await page.locator("#ai-preview-card").waitFor({ state: "detached", timeout: 5_000 });
  assert.equal(posts.filter((item) => item.body.action === "cancel" && item.body.workflow_id === "wf-ai-5").length, 0, "Escape 仅收起预览窗，不直接取消任务");
  state.workflows = [aiRecord("wf-ai-6", { origin: "voice", created_at: now + 5 }), ...state.workflows];
  await page.clock.fastForward(3_100);
  await page.locator("#ai-preview-card").waitFor({ timeout: 10_000 });
  await page.locator("#ai-preview-discard").click();
  await page.locator("#ai-preview-card").filter({ hasText: "还有" }).waitFor({ state: "detached", timeout: 5_000 });
  await page.locator("#ai-preview-discard").click();
  await page.locator("#ai-preview-card").waitFor({ state: "detached", timeout: 10_000 });

  // 7. 点了同意开刻、还在等服务代次时按急停：代次随后回来也不能接着开刻
  state.generation = "";
  state.workflows = [aiRecord("wf-ai-7", { origin: "voice", created_at: now + 6 }), ...state.workflows];
  await page.clock.fastForward(3_100);
  await page.locator("#ai-preview-card").waitFor({ timeout: 10_000 });
  await page.locator("#ai-preview-site-check").check();
  const gate = {};
  gate.opened = new Promise((resolve) => { gate.open = resolve; });
  const waiting = new Promise((resolve) => { gate.reached = resolve; });
  state.infoGate = gate;
  await page.locator("#ai-preview-start:enabled").click();
  await waiting;
  await page.locator("#nav-estop, #app-dialog-estop").last().click();
  await page.locator('[data-testid="app-dialog"]').filter({ hasText: /急停/ }).waitFor({ timeout: 5_000 });
  state.generation = "a".repeat(32);
  const answered = page.waitForResponse((res) => new URL(res.url()).pathname === "/api/system/info");
  gate.open();
  await (await answered).finished();
  await waitFocusTrapSettled();
  await settled();
  assert.deepEqual(
    posts.filter((item) => item.body.action === "confirm_send" && item.body.workflow_id === "wf-ai-7"),
    [],
    "急停之后不得再开刻",
  );

  // 8. 慢速设备（8 倍 CPU 限速）同意开刻转入 #send-overlay.show：挂载首帧与上层弹窗收起后焦点均立即落在 #send-overlay，回车不误触背景按钮也不取消任务
  state.infoGate = null;
  const cdp = await context.newCDPSession(page);
  await cdp.send("Emulation.setCPUThrottlingRate", { rate: 8 });
  try {
    // 关闭上一节急停留下的回执对话框并回到首页，模拟弹窗弹出前用户焦点在首页按钮（及默认 .m-main）上的真实场景
    const estopDlg = page.locator('[data-testid="app-dialog"]');
    if (await estopDlg.count()) {
      await page.keyboard.press("Escape");
      await estopDlg.waitFor({ state: "detached", timeout: 10_000 });
    }
    await page.locator("#ai-preview-card").waitFor({ state: "detached", timeout: 10_000 }).catch(() => {});
    await page.locator("nav.m-ftabs button", { hasText: "首页" }).click();
    await page.getByTestId("home-make-text").waitFor({ timeout: 10_000 });

    for (const [wid, focusBgButton] of [["wf-ai-8", false], ["wf-ai-9", true]]) {
      if (focusBgButton) {
        await page.getByTestId("home-make-text").focus();
      } else {
        await page.locator(".m-main").focus();
      }
      state.workflows = [
        aiRecord(wid, {
          origin: "voice",
          created_at: now + (focusBgButton ? 8 : 7),
          input: { text: `慢速 ${wid}`, material: "椴木", thickness_mm: 3 },
          artifacts: { ...aiRecord(wid).artifacts, gcode_sha256: (focusBgButton ? "9" : "8").repeat(64) },
        }),
        ...state.workflows,
      ];
      await page.clock.fastForward(3_100);
      // 上一节急停过的旧预览仍待处理，可能先弹出来：等到显示这一条再勾选
      await page.locator("#ai-preview-card").filter({ hasText: `慢速 ${wid}` }).waitFor({ timeout: 15_000 });
      await page.evaluate(() => {
        window.__sendOverlayFocusTrace = { atMount: null, atFirstFrame: null };
        const snap = () => ({
          id: document.activeElement?.id ?? "",
          tabIndex: document.activeElement?.getAttribute?.("tabindex") ?? null,
        });
        const obs = new MutationObserver(() => {
          const el = document.querySelector("#send-overlay.show");
          if (!el || window.__sendOverlayFocusTrace.atMount) return;
          obs.disconnect();
          window.__sendOverlayFocusTrace.atMount = snap();
          requestAnimationFrame(() => {
            window.__sendOverlayFocusTrace.atFirstFrame = snap();
          });
        });
        obs.observe(document.body, { childList: true, subtree: true });
      });
      await page.locator("#ai-preview-site-check").check();
      await page.locator("#ai-preview-start").click();
      await page.locator("#send-overlay.show").waitFor({ timeout: 15_000 });
      const immediateFocus = await page.evaluate(() => ({
        id: document.activeElement?.id ?? "",
        tabIndex: document.activeElement?.getAttribute?.("tabindex") ?? null,
      }));
      const trace = await page.evaluate(
        () => new Promise((resolve) => requestAnimationFrame(() => resolve(window.__sendOverlayFocusTrace))),
      );
      assert.deepEqual(
        trace.atMount,
        { id: "send-overlay", tabIndex: "-1" },
        `${wid}：慢速设备下 #send-overlay.show 挂载瞬间焦点须立即落在浮层容器本身，不得滞留在背景容器或按钮上`,
      );
      assert.deepEqual(
        trace.atFirstFrame,
        { id: "send-overlay", tabIndex: "-1" },
        `${wid}：慢速设备下 #send-overlay.show 首帧绘制时焦点须已在浮层容器上`,
      );
      assert.deepEqual(immediateFocus, { id: "send-overlay", tabIndex: "-1" });
      await page.keyboard.press("Enter");
      assert.equal(
        posts.filter((item) => item.body.action === "cancel" && item.body.workflow_id === wid).length,
        0,
        `${wid}：在发送浮层按回车不得取消刚开刻的任务`,
      );
      assert.equal(await page.getByTestId("make-sheet").count(), 0, `${wid}：按回车不得误触背后首页按钮打开创作弹层`);

      if (focusBgButton) {
        // 发送浮层上叠出更高层审批卡并点“稍后处理”收起后，焦点同样须回到 #send-overlay 容器而非“收起/取消”按钮
        state.approvals = [{
          approval_id: "ap-over-send",
          status: "pending",
          created_at: now + 9,
          kind: "framing",
          source: "gateway",
          digest: "e".repeat(64),
          summary: "走边框",
          expires_at: now + 120,
          target: {},
        }];
        await page.clock.fastForward(4_100);
        await page.locator("#approval-card").waitFor({ timeout: 15_000 });
        await page.locator("#approval-later").click();
        await page.locator("#approval-card").waitFor({ state: "detached", timeout: 10_000 });
        assert.deepEqual(
          await page.evaluate(() => ({
            id: document.activeElement?.id ?? "",
            tabIndex: document.activeElement?.getAttribute?.("tabindex") ?? null,
          })),
          { id: "send-overlay", tabIndex: "-1" },
          "上层弹窗收起退回发送浮层时，焦点须回到 #send-overlay 容器而非内部按钮",
        );
        await page.keyboard.press("Enter");
        assert.equal(await page.locator("#send-overlay.show").count(), 1, "上层弹窗收起后按回车不得误收起发送浮层");
        assert.equal(
          posts.filter((item) => item.body.action === "cancel" && item.body.workflow_id === wid).length,
          0,
          "上层弹窗收起后按回车不得误取消正在发送的任务",
        );
        state.approvals = [];
      }

      // 假后端收到确认才记成“发送中”，先等它到达，否则会盖掉下面设的“已完成”
      await waitUntil(
        () => posts.some((item) => item.body.action === "confirm_send" && item.body.workflow_id === wid),
        `${wid} 的开刻确认请求`,
      );
      setStatus(wid, "completed");
      await page.clock.fastForward(1_100);
      await waitSendCompletedAndClose();
    }
  } finally {
    await cdp.send("Emulation.setCPUThrottlingRate", { rate: 1 });
  }

  assert.deepEqual(errors, [], "页面运行期无异常");
  console.log(`AI_PREVIEW_BROWSER_TEST=PASS posts=${posts.length}`);
} finally {
  await close();
}
