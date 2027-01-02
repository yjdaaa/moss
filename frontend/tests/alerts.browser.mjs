// 全局醒目提示与桌面通知的浏览器测试（融合技术书 r89，2026-12-05）。
// 要点：提示只展示与导航——按钮只把人带到现有界面，页面从不因此发出批准 / 取消 / 停止等写请求；
// 红 / 黄 / 绿分级、黄红粘住绿色淡出、不抢焦点、Esc 可关；窗口不在前台才请求系统通知，且只传类别与数量；
// 「桌面通知」开关默认开启并记在本机。全部为回环假数据：不连设备、不连真实后端、不发真实系统通知。
// Run: node tests/alerts.browser.mjs   (from frontend/; needs Playwright + Edge, or PLAYWRIGHT_CHANNEL=chrome)
import assert from "node:assert/strict";
import { openTestEnv } from "./_harness.mjs";

const { local, newContext, close } = await openTestEnv();
try {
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
  let systemInfoHits = 0;
  let stopTargetsHits = 0;

  const context = await newContext({ viewport: { width: 1440, height: 1000 } });
  await context.clock.install();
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
    if (target.pathname === "/api/system/info") {
      systemInfoHits += 1;
      return json(route, { mcp: { connected: false }, voice: state.voice, pending_approval_sig: state.approvalSig });
    }
    if (target.pathname === "/api/jobs/stop-targets") {
      stopTargetsHits += 1;
      return json(route, { jobs: state.jobs });
    }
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
  const flushUi = () =>
    page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(resolve, 0)))));
  const waitUntil = async (predicate, timeoutMs = 10_000) => {
    const deadline = performance.now() + timeoutMs;
    while (!predicate()) {
      if (performance.now() > deadline) throw new Error(`waitUntil timed out after ${timeoutMs}ms`);
      await new Promise((resolve) => setTimeout(resolve, 15));
    }
  };
  const advanceClock = async (totalMs) => {
    let remaining = totalMs;
    while (remaining > 0) {
      const step = Math.min(remaining, 4_000);
      await page.clock.fastForward(step);
      await flushUi();
      remaining -= step;
    }
  };
  const waitJobSeen = async (taskId) => {
    await page.clock.fastForward(1_100);
    await page.locator(`#job-progress-dock [title="任务标识：${taskId}"]`).waitFor({ timeout: 15_000 });
    await page.locator("#job-progress-minimize").click();
    await flushUi();
  };

  await page.goto(local, { waitUntil: "domcontentloaded" });
  await page.locator(".m-main").waitFor({ timeout: 20_000 });
  await waitUntil(() => systemInfoHits >= 1 && stopTargetsHits >= 1);
  await flushUi();
  // 空的 live 区域要一直在（屏幕阅读器才会播报第一条），但没有卡片、不占位、不拦截点击
  assert.equal(await page.locator("#alert-stack").count(), 1, "提示栈容器始终存在");
  assert.equal(await page.locator("#alert-stack").getAttribute("aria-live"), "polite", "容器是 live 区域");
  assert.equal(await page.locator("#alert-stack [data-category]").count(), 0, "没有事情时没有任何提示卡");
  assert.equal(await page.locator("#alert-stack").evaluate((el) => el.getBoundingClientRect().height), 0, "空容器不占位");

  const focusInsideStack = () => page.evaluate(() => Boolean(document.activeElement?.closest("#alert-stack")));
  const approvalAlert = page.locator("#alert-stack [data-category='approvals']");
  const writes = () =>
    posts.filter((item) => /\/approve|\/reject/.test(item.path) || ["cancel", "confirm_send", "emergency_stop", "stop"].includes(item.body?.action));

  // 1. 有请求等待批准：审批卡自己弹出时，不再叠一条重复提示；收起审批卡后出现黄色、粘住、带「去批准」的提示
  state.approvals = [{ approval_id: "ap-1", status: "pending", created_at: now, kind: "workflow_confirm_send", target_record: "wf-ap", source: "gateway", digest: "d".repeat(64), summary: secretSummary, expires_at: now + 120, target: {} }];
  state.approvalSig = "ap-1";
  await page.clock.fastForward(3_100);
  await page.locator("#approval-card").waitFor({ timeout: 15_000 });
  assert.equal(await approvalAlert.count(), 0, "审批卡已打开时不重复提示");
  assert.equal(notified.length, 0, "窗口在前台时不请求系统通知");
  await page.locator("#approval-later").click();
  await approvalAlert.waitFor({ timeout: 5_000 });
  assert.equal(await approvalAlert.getAttribute("data-severity"), "action");
  assert.equal(await approvalAlert.getAttribute("role"), "status");
  assert.match(await approvalAlert.innerText(), /有 1 个请求等待批准/);
  const centerDelta = await approvalAlert.evaluate((el) => {
    const rect = el.getBoundingClientRect();
    return Math.abs(rect.left + rect.width / 2 - window.innerWidth / 2);
  });
  assert.ok(centerDelta <= 2, `醒目提示横幅应在屏幕顶部水平居中（偏差 ${centerDelta}px）`);
  // 宽屏（960px）与窄屏（800px / 400px）下，顶部居中横幅位于顶栏下方且绝不与 #nav-estop 相交
  for (const vp of [
    { width: 960, height: 900 },
    { width: 800, height: 900 },
    { width: 400, height: 800 },
  ]) {
    await page.setViewportSize(vp);
    await page.waitForFunction(
      (expectedWidth) => {
        const topEl = document.querySelector("header.m-top");
        const alertEl = document.querySelector("#alert-stack [data-category]");
        if (!topEl || !alertEl || window.innerWidth !== expectedWidth) return false;
        const runningAnims = alertEl
          .getAnimations()
          .some((anim) => anim.playState === "running");
        if (runningAnims) return false;
        const statusEl = document.querySelector(".m-phone-status");
        const bottom = Math.max(
          Math.ceil(topEl.getBoundingClientRect().bottom),
          statusEl ? Math.ceil(statusEl.getBoundingClientRect().bottom) : 0,
        );
        return document.documentElement.style.getPropertyValue("--ob-top-bottom") === `${bottom}px`;
      },
      vp.width,
      { timeout: 5_000 },
    );
    const narrowCheck = await page.evaluate(() => {
      const topEl = document.querySelector("header.m-top");
      const alertRect = document.querySelector("#alert-stack [data-category]")?.getBoundingClientRect();
      const estopRect = document.getElementById("nav-estop")?.getBoundingClientRect();
      const topRect = topEl?.getBoundingClientRect();
      const overlap =
        alertRect && estopRect
          ? alertRect.left < estopRect.right
            && alertRect.right > estopRect.left
            && alertRect.top < estopRect.bottom
            && alertRect.bottom > estopRect.top
          : true;
      return {
        overlap,
        alertTop: alertRect?.top ?? 0,
        alertWidth: alertRect?.width ?? 0,
        estopBottom: estopRect?.bottom ?? 0,
        topBottom: topRect?.bottom ?? 0,
      };
    });
    assert.equal(narrowCheck.overlap, false, `${vp.width}x${vp.height} 醒目横幅不得与 #nav-estop 相交`);
    assert.ok(
      narrowCheck.alertTop >= narrowCheck.estopBottom,
      `${vp.width}x${vp.height} 醒目横幅应位于急停下方（alertTop=${narrowCheck.alertTop}, estopBottom=${narrowCheck.estopBottom}）`,
    );
    if (vp.width <= 720) {
      assert.ok(
        Math.abs(narrowCheck.alertWidth - (vp.width - 16)) <= 1,
        `<=720px 横幅宽度应为 100vw - 16px（实测 ${narrowCheck.alertWidth}px）`,
      );
    }
  }
  await page.setViewportSize({ width: 1280, height: 900 });
  assert.equal(await focusInsideStack(), false, "提示出现时不抢焦点");
  assert.ok(!(await page.locator("#alert-stack").innerText()).includes(secretSummary), "提示不含审批内容");

  // 2. 粘住：远超淡出时间也还在；点「去批准」只是把审批卡叫回来，不批准、不拒绝
  await advanceClock(9_500);
  assert.equal(await approvalAlert.count(), 1, "需要处理的提示不会自己消失");
  await approvalAlert.locator("button[data-testid=alert-action]").filter({ hasText: "去批准" }).click();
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
  await page.clock.fastForward(3_100);
  await waitUntil(() => notified.length > 0);
  assert.deepEqual(notified, [{ category: "approvals", count: 2 }], "只传类别和数量");
  assert.ok(!JSON.stringify(notified).includes("secret"), "通知里没有任何内容");
  // 新请求到来时审批卡可能自己弹出（此时提示收起），先收起审批卡，提示应显示 2 个请求；再用“点通知”叫回审批卡
  await page.locator("#approval-card").waitFor({ timeout: 4_000 });
  await page.locator("#approval-later").click();
  await page.locator("#approval-card").waitFor({ state: "detached", timeout: 5_000 });
  await page.waitForFunction(() => document.querySelector("#alert-stack [data-category='approvals']")?.textContent?.includes("2 个请求"), null, { timeout: 10_000 });
  await page.evaluate(() => window.__emitTauri("moss:notification-click", { category: "approvals" }));
  await page.locator("#approval-card").waitFor({ timeout: 5_000 });
  assert.deepEqual(writes(), [], "点系统通知同样只导航");
  await page.locator("#approval-later").click();

  // 4. 请求处理完：提示随条件解除消失
  state.approvals = [];
  state.approvalSig = ""; // 真实后端无待批准时返回空串（null 表示查询出错或非主窗口，视为未知）
  await page.clock.fastForward(3_100);
  await approvalAlert.waitFor({ state: "detached", timeout: 10_000 });
  await page.evaluate(() => {
    window.__focused = true;
  });

  // 5. 雕刻完成：绿色、约 8 秒后淡出、只弹一次
  state.jobs = [{ job_id: "job-1", workflow_id: "wf-1", state: "running", phase: "streaming", mode: "network", target: "127.0.0.1:2301", lines_sent: 50, total_lines: 100, elapsed_ms: 30_000 }];
  await waitJobSeen("wf-1");
  state.jobs = [];
  state.workflowStatus["wf-1"] = "completed";
  await page.clock.fastForward(1_100);
  const doneAlert = page.locator("#alert-stack [data-category='job-done']");
  await doneAlert.waitFor({ timeout: 15_000 });
  assert.equal(await doneAlert.getAttribute("data-severity"), "done");
  assert.match(await doneAlert.innerText(), /雕刻已完成/);
  assert.equal(
    await doneAlert.locator("[data-testid=alert-progress]").evaluate((el) => getComputedStyle(el).animationPlayState),
    "running",
    "窗口可见时完成进度条正常播放",
  );
  await page.clock.fastForward(1_200);
  await page.evaluate(() => {
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
    Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  const pausedProgress = await doneAlert.locator("[data-testid=alert-progress]").evaluate((el) => {
    const cs = getComputedStyle(el);
    return { playState: cs.animationPlayState, delaySec: parseFloat(cs.animationDelay) };
  });
  assert.equal(pausedProgress.playState, "paused", "窗口隐藏暂停计时期间同步暂停进度条动画");
  assert.ok(
    pausedProgress.delaySec <= -0.8 && pausedProgress.delaySec >= -4,
    `暂停时进度条负延迟反映已流逝时长（animationDelay=${pausedProgress.delaySec}s）`,
  );
  await page.evaluate(() => {
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "visible" });
    Object.defineProperty(document, "hidden", { configurable: true, get: () => false });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  const resumedProgress = await doneAlert.locator("[data-testid=alert-progress]").evaluate((el) => {
    const cs = getComputedStyle(el);
    return { playState: cs.animationPlayState, delaySec: parseFloat(cs.animationDelay) };
  });
  assert.equal(resumedProgress.playState, "running", "窗口恢复可见后恢复进度条动画");
  assert.ok(
    resumedProgress.delaySec <= -0.8 && resumedProgress.delaySec >= -4,
    `恢复可见后进度条从剩余时长继续而非重置为满 8 秒（animationDelay=${resumedProgress.delaySec}s）`,
  );
  assert.equal(await focusInsideStack(), false);
  await advanceClock(5_000);
  assert.equal(await doneAlert.count(), 1, "剩余时长未走完前完成提示保持展示");
  await advanceClock(2_000);
  await doneAlert.waitFor({ state: "detached", timeout: 5_000 });
  const stopHitsBeforeFadeCheck = stopTargetsHits;
  const sysHitsBeforeFadeCheck = systemInfoHits;
  await advanceClock(3_200);
  await waitUntil(() => stopTargetsHits > stopHitsBeforeFadeCheck && systemInfoHits > sysHitsBeforeFadeCheck);
  await flushUi();
  await new Promise((resolve) => setTimeout(resolve, 300));
  assert.equal(await page.locator("#alert-stack [data-category='job-done']").count(), 0, "淡出后不会再弹");

  // 5b. 排在前 4 条粘性提示后（折叠在 [data-testid=alert-more] 中）延迟挂载的完成提示：露出时进度条按 expiresAt 剩余时间负延迟对齐，不重算满 8 秒
  state.approvalSig = "ap-fill-5b";
  state.jobs = [
    { job_id: "job-late", workflow_id: "wf-late", state: "running", phase: "streaming", mode: "network", target: "127.0.0.1:2301", lines_sent: 80, total_lines: 100, elapsed_ms: 10_000 },
  ];
  await page.evaluate(() => {
    window.dispatchEvent(
      new CustomEvent("moss:voice-builtin-status", {
        detail: {
          command: "voice_builtin_status",
          status: {
            running: true,
            devices: [],
            process_trace_low_disk: true,
            local: {
              models: [{ id: "m-5b", label: "占位模型", installed: false, progress: { state: "downloading" } }],
              laya_setup: { state: "running" },
            },
          },
        },
      }),
    );
    window.dispatchEvent(
      new CustomEvent("moss:voice-builtin-status", {
        detail: {
          command: "voice_builtin_status",
          status: {
            running: true,
            devices: [],
            process_trace_low_disk: true,
            local: {
              models: [{ id: "m-5b", label: "占位模型", installed: false, progress: { state: "failed" } }],
              laya_setup: { state: "failed" },
            },
          },
        },
      }),
    );
  });
  await page.clock.fastForward(3_100);
  await page.waitForFunction(() => document.querySelectorAll("#alert-stack [data-category]").length === 4, null, { timeout: 15_000 });
  await page.locator('#job-progress-dock [title="任务标识：wf-late"]').waitFor({ timeout: 5_000 });
  await flushUi();
  state.workflowStatus["wf-late"] = "completed";
  state.jobs = [];
  await page.clock.fastForward(1_100);
  await page.locator("#alert-stack [data-testid=alert-more]").waitFor({ timeout: 15_000 });
  assert.equal(await doneAlert.count(), 0, "前 4 条满额时完成提示暂在折叠区尚未挂载");
  await page.clock.fastForward(2_200);
  // 解除占位审批让延迟挂载的完成提示露出
  state.approvalSig = "";
  await page.clock.fastForward(3_100);
  await doneAlert.waitFor({ timeout: 10_000 });
  const lateMountDelaySec = await doneAlert.locator("[data-testid=alert-progress]").evaluate((el) => parseFloat(getComputedStyle(el).animationDelay));
  assert.ok(
    lateMountDelaySec <= -1.8 && lateMountDelaySec >= -6.5,
    `延迟挂载的完成提示进度条应跳过已等待秒数（animationDelay=${lateMountDelaySec}s）`,
  );
  const lateShownClock = await page.evaluate(() => Date.now());
  // 慢 CI 上等待挂载期间真实时钟也在走，按实际剩余时长切分到期前/到期后推进，避免在允许范围内误推过 expiresAt
  const remainingMs = Math.max(1_000, Math.round((8 + lateMountDelaySec) * 1000));
  const beforeExpireStepMs = Math.min(3_000, Math.max(400, remainingMs - 1_200));
  await advanceClock(beforeExpireStepMs);
  assert.equal(
    await doneAlert.count(),
    1,
    `剩余时长未到点前延迟挂载提示仍在（animationDelay=${lateMountDelaySec}s, step=${beforeExpireStepMs}ms）`,
  );
  const elapsedBeforeDetach = (await page.evaluate(() => Date.now())) - lateShownClock;
  const afterExpireStepMs = Math.max(400, remainingMs - elapsedBeforeDetach + 500);
  await advanceClock(afterExpireStepMs);
  await doneAlert.waitFor({ state: "detached", timeout: 2_000 });
  const lateElapsedClock = (await page.evaluate(() => Date.now())) - lateShownClock;
  assert.ok(
    lateElapsedClock < 6_800,
    `延迟挂载的完成提示按原 expiresAt 到点消失，不会再多留整 8 秒（elapsed=${lateElapsedClock}ms）`,
  );
  // 还原 5b 占位提示，保持后续步骤 6 干净
  await page.evaluate(() => {
    window.dispatchEvent(
      new CustomEvent("moss:voice-builtin-status", {
        detail: {
          command: "voice_builtin_status",
          status: {
            running: true,
            devices: [],
            process_trace_low_disk: false,
            local: {
              models: [{ id: "m-5b", label: "占位模型", installed: true, progress: { state: "idle" } }],
              laya_setup: { state: "cancelled" },
            },
          },
        },
      }),
    );
  });
  await page.waitForFunction(() => document.querySelectorAll("#alert-stack [data-category]").length === 0, null, { timeout: 5_000 });

  // 6. 雕刻异常停止：红色 role=alert、粘住；Esc 关掉后同一件事不再弹
  state.jobs = [{ job_id: "job-2", workflow_id: "wf-2", state: "running", phase: "streaming", mode: "network", target: "127.0.0.1:2301", lines_sent: 10, total_lines: 100, elapsed_ms: 5_000 }];
  await waitJobSeen("wf-2");
  state.jobs = [];
  state.workflowStatus["wf-2"] = "failed";
  await page.clock.fastForward(1_100);
  const abnormal = page.locator("#alert-stack [data-category='job-abnormal']");
  await abnormal.waitFor({ timeout: 15_000 });
  assert.equal(await abnormal.getAttribute("data-severity"), "safety");
  assert.equal(await abnormal.getAttribute("role"), "alert");
  assert.equal(await focusInsideStack(), false);
  await abnormal.locator("button[data-testid=alert-action]").focus();
  await page.keyboard.press("Escape");
  await abnormal.waitFor({ state: "detached", timeout: 5_000 });
  const stopHitsBeforeEscCheck = stopTargetsHits;
  const sysHitsBeforeEscCheck = systemInfoHits;
  await advanceClock(3_500);
  await waitUntil(() => stopTargetsHits > stopHitsBeforeEscCheck && systemInfoHits > sysHitsBeforeEscCheck);
  await flushUi();
  await new Promise((resolve) => setTimeout(resolve, 300));
  assert.equal(await page.locator("#alert-stack [data-category='job-abnormal']").count(), 0, "关掉的提示不会因下一次轮询又弹出");
  assert.deepEqual(writes(), [], "整个过程没有任何写请求");

  // 6b. 真实取消流程：后端把取消 / 失败任务以同一 id 移入 unknown 列表（不带 workflow_id），
  // 全站统一由顶部红条（#emergency-alert-bar）显示与确认，不重复在首页横条或 AlertStack 叠卡，
  // 同时系统通知仍按原口径触发一次并去重；两台同时未停稳时在红条里全部保留（主条 + “还有 1 条”），一条不吞。
  await page.evaluate(() => {
    window.__focused = false;
  });
  const notifiedBeforeCancel = notified.length;
  const emergencyBar = page.locator("#emergency-alert-bar");
  state.workflowStatus["wf-3"] = "sending";
  state.jobs = [{ job_id: "wf-3", workflow_id: "wf-3", state: "running", phase: "streaming", mode: "network", target: "127.0.0.1:2301", lines_sent: 20, total_lines: 100, elapsed_ms: 6_000 }];
  await waitJobSeen("wf-3");
  state.jobs = [{ job_id: "wf-3", state: "unknown", mode: "network", target: "127.0.0.1:2301" }];
  await page.clock.fastForward(1_100);
  await emergencyBar.waitFor({ timeout: 15_000 });
  assert.match(await emergencyBar.innerText(), /连接可能中断.*已确认停稳/s, "顶部红条展示停机未确认原因与下一步");
  assert.equal(await page.locator('[data-banner-kind="halt"]').count(), 0, "首页不再渲染旧停稳横幅");
  assert.equal(await abnormal.count(), 0, "AlertStack 不再重复叠放停机未确认红卡");
  await waitUntil(() => notified.length > notifiedBeforeCancel);
  assert.equal(notified.length, notifiedBeforeCancel + 1, "转入状态未知时发一次系统通知");
  assert.deepEqual(notified.at(-1), { category: "job-abnormal", count: 1 });

  // 切到其他页时顶部红条始终保留，AlertStack 仍不叠卡，也不发第二条通知
  await page.locator("nav.m-ftabs button", { hasText: "材料" }).click();
  await flushUi();
  assert.equal(await emergencyBar.isVisible(), true);
  assert.equal(await abnormal.count(), 0);

  const stopHitsBeforeCancelCheck = stopTargetsHits;
  const sysHitsBeforeCancelCheck = systemInfoHits;
  await advanceClock(3_200);
  await waitUntil(() => stopTargetsHits > stopHitsBeforeCancelCheck && systemInfoHits > sysHitsBeforeCancelCheck);
  await flushUi();
  assert.equal(notified.length, notifiedBeforeCancel + 1, "停机未确认保持期间不再发第二条系统通知");
  assert.deepEqual(writes(), [], "只读轮询期间不发任何写请求");

  state.jobs = [];
  await page.clock.fastForward(1_100);
  await emergencyBar.waitFor({ state: "detached", timeout: 10_000 });

  // 两台同时没停稳：顶部红条全部保留（主条 + “还有 1 条”），展开可见两台地址，不吞第二台
  const two = ["wf-5", "wf-6"].map((id, i) => ({ job_id: id, workflow_id: id, mode: "network", target: `127.0.0.${i + 1}:2301` }));
  for (const job of two) state.workflowStatus[job.job_id] = "sending";
  state.jobs = two.map((job) => ({ ...job, state: "running", phase: "streaming", lines_sent: 20, total_lines: 100, elapsed_ms: 6_000 }));
  await waitJobSeen("wf-5");
  state.jobs = two.map((job) => ({ ...job, state: "unknown" }));
  await page.clock.fastForward(1_100);
  await emergencyBar.waitFor({ timeout: 15_000 });
  await page.getByTestId("emergency-more-toggle").filter({ hasText: "还有 1 条" }).waitFor({ timeout: 5_000 });
  assert.equal(await abnormal.count(), 0, "两台均由顶部红条统一展示，AlertStack 不叠卡");
  state.jobs = [];
  await page.clock.fastForward(1_100);
  await emergencyBar.waitFor({ state: "detached", timeout: 10_000 });
  await page.evaluate(() => {
    window.__focused = true;
  });

  // 6c. 已离开列表的历史失败/取消红卡：同页点击「去查看」只滚回顶部不关闭粘滞红卡（F1），在发起新一单正常雕刻任务时自动退场；一次性准备失败黄卡点击「去语音中心」跳过去后自动收起
  state.jobs = [{ job_id: "job-old", workflow_id: "wf-old", state: "running", phase: "streaming", mode: "network", target: "127.0.0.1:2301", lines_sent: 15, total_lines: 100, elapsed_ms: 4_000 }];
  await waitJobSeen("wf-old");
  state.jobs = [];
  state.workflowStatus["wf-old"] = "failed";
  await page.clock.fastForward(1_100);
  await abnormal.waitFor({ timeout: 15_000 });
  assert.match(await abnormal.innerText(), /雕刻异常停止/);
  const scrolled = await page.locator(".m-main").evaluate((el) => {
    const spacer = document.createElement("div");
    spacer.id = "alerts-scroll-spacer";
    spacer.style.height = "1600px";
    el.firstElementChild?.append(spacer);
    el.scrollTop = 200;
    return el.scrollTop;
  });
  assert.ok(scrolled > 0, "点击前主区已滚离顶部");
  await abnormal.locator("button[data-testid=alert-action]").filter({ hasText: "去查看" }).click();
  await page.waitForFunction(() => document.querySelector(".m-main").scrollTop === 0, null, { timeout: 5_000 });
  await page.evaluate(() => document.getElementById("alerts-scroll-spacer")?.remove());
  await flushUi();
  assert.equal(await abnormal.count(), 1, "同页点击去查看只滚回顶部，不关闭粘滞红色安全提示（F1）");
  state.jobs = [{ job_id: "job-next", workflow_id: "wf-next", state: "running", phase: "streaming", mode: "network", target: "127.0.0.1:2301", lines_sent: 5, total_lines: 100, elapsed_ms: 1_000 }];
  await waitJobSeen("wf-next");
  await abnormal.waitFor({ state: "detached", timeout: 10_000 });
  state.workflowStatus["wf-next"] = "completed";
  state.jobs = [];
  await page.clock.fastForward(1_100);
  await doneAlert.waitFor({ timeout: 15_000 });
  await doneAlert.locator("button[data-testid=alert-close]").click();
  await doneAlert.waitFor({ state: "detached", timeout: 5_000 });

  await page.evaluate(() => {
    window.dispatchEvent(
      new CustomEvent("moss:voice-builtin-status", {
        detail: {
          command: "voice_builtin_status",
          status: { running: true, devices: [], local: { models: [{ id: "m-dl", label: "测试模型", installed: false, progress: { state: "downloading" } }] } },
        },
      }),
    );
    window.dispatchEvent(
      new CustomEvent("moss:voice-builtin-status", {
        detail: {
          command: "voice_builtin_status",
          status: { running: true, devices: [], local: { models: [{ id: "m-dl", label: "测试模型", installed: false, progress: { state: "failed" } }] } },
        },
      }),
    );
  });
  const prepFailedAlert = page.locator("#alert-stack [data-category='prep-failed']");
  await prepFailedAlert.waitFor({ timeout: 5_000 });
  await prepFailedAlert.locator("button[data-testid=alert-action]").filter({ hasText: "打开小智" }).click();
  await prepFailedAlert.waitFor({ state: "detached", timeout: 5_000 });
  await page.locator("nav.m-ftabs button", { hasText: "首页" }).click();
  assert.deepEqual(writes(), [], "点击打开小智收起失败通知后同样零写请求");

  // 7. 「桌面通知」开关：默认开启，关掉后记在本机，刷新仍是关闭，且不再请求系统通知
  assert.equal(await page.evaluate(() => localStorage.getItem("moss_desktop_notify")), null, "没动过开关时不写存储");
  await page.locator("nav.m-ftabs button", { hasText: "设置" }).click();
  const toggle = page.locator("#settings-desktop-notify");
  await toggle.waitFor({ timeout: 10_000 });
  assert.equal(await toggle.getAttribute("aria-checked"), "true", "默认开启");
  await toggle.click();
  assert.equal(await page.evaluate(() => localStorage.getItem("moss_desktop_notify")), "0");
  await page.reload({ waitUntil: "domcontentloaded" });
  await page.locator("#settings-desktop-notify").waitFor({ timeout: 10_000 });
  assert.equal(await page.locator("#settings-desktop-notify").getAttribute("aria-checked"), "false", "刷新后仍是关闭");
  await page.locator("nav.m-ftabs button", { hasText: "首页" }).click();

  const before = notified.length;
  await page.evaluate(() => {
    window.__focused = false;
  });
  state.approvals = [{ approval_id: "ap-9", status: "pending", created_at: now, kind: "workflow_confirm_send", target_record: "wf-ap9", source: "gateway", digest: "f".repeat(64), summary: secretSummary, expires_at: now + 120, target: {} }];
  state.approvalSig = "ap-9";
  await page.clock.fastForward(3_100);
  await page.locator("#approval-card").waitFor({ timeout: 15_000 });
  await page.locator("#approval-later").click();
  await approvalAlert.waitFor({ timeout: 5_000 });
  await flushUi();
  assert.equal(notified.length, before, "开关关闭后不再请求系统通知，应用内提示照常显示");

  assert.ok(!invoked.some((command) => /approve|reject|stop|start|send|reboot|flash/i.test(command)), `提示不调用任何执行类桌面命令：${invoked.join(",")}`);
  assert.deepEqual(errors, [], "页面运行期无异常");
  await context.close();

  console.log(`ALERTS_BROWSER_TEST=PASS posts=${posts.length} notified=${notified.length}`);
} finally {
  await close();
}
