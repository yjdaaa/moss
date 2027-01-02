// 内置模式下的权限、诊断、设备和窄屏布局。独立运行，不依赖模型配置分组先跑。
import assert from "node:assert/strict";
import path from "node:path";
import { openTestEnv, readPickerMenu } from "./_harness.mjs";
import { bindLocalLlm, openVoiceCenter } from "./_voice-center-fixture.mjs";

const env = await openTestEnv();
try {
  const { local } = env;
  const {
    context, page, calls, errors, exportedFiles, chatLogExportRequests, flushUi, waitUntil,
    state, handlers, last, confirmDialog, openVoice, openAdvanced, openGroup, surface,
    row, onPage, home, visit, back, cancel, shot,
  } = await openVoiceCenter(env, true);
  handlers.voice_set_mode({ mode: "builtin" });
  bindLocalLlm(state);
  await page.goto(new URL("voice", local).href, { waitUntil: "domcontentloaded" });
  await page.locator("#voice-mode-card").waitFor();
  await onPage("start");

  // 7. Agent（Claude Code / Codex）：默认关闭；开启要有工作目录与 CLI；严格模式没开时说清楚；运行中可以停止
  await visit("adv/developer", "高级", "外部工具和本机代理");
  await openGroup("agent");
  const agentGroup = page.locator("#voice-group-agent");
  assert.ok(/未开启|读取中/.test(await agentGroup.locator("[data-voice-group-summary]").innerText()), "默认未开启");
  assert.ok(await page.locator("#voice-agent-save").isDisabled(), "没改动不能保存");
  await page.locator("#voice-agent-enabled").check();
  assert.ok(await agentGroup.getByText("开启前必须填写工作目录").isVisible(), "缺工作目录时说明原因");
  assert.ok(await page.locator("#voice-agent-save").isDisabled(), "缺工作目录不能保存");
  const mode = page.locator("#voice-agent-mode");
  const options = page.locator(".m-agent-options [role=option]");
  assert.match(await mode.innerText(), /编辑前询问/);
  await mode.press("Enter");
  await options.first().waitFor();
  assert.equal(await options.count(), 5);
  assert.equal(await options.first().getAttribute("aria-selected"), "true");
  // Picker 在菜单挂载后异步聚焦当前项。先确认键盘焦点就绪，再验证 End 跳到完全访问。
  await page.locator('.m-agent-options [role=option][aria-selected="true"]:focus').waitFor();
  await page.keyboard.press("End");
  assert.equal(await options.last().evaluate(item => item === document.activeElement), true);
  await page.keyboard.press("Enter");
  await page.getByRole("alertdialog").getByText(/小智听错话/).waitFor();
  await cancel();
  assert.equal(calls.filter(c => c.command === "voice_agent_save").length, 0);
  await page.setViewportSize({ width: 360, height: 740 });
  await page.locator("html.is-phone #voice-agent-mode:enabled").waitFor();
  await page.locator("#voice-agent-enabled").check();
  await mode.tap();
  await options.last().waitFor();
  await page.waitForTimeout(350);
  assert.ok(await options.evaluateAll(rows => rows.every(row => {
    const rect = row.getBoundingClientRect();
    return rect.height >= 44 && rect.left >= 0 && rect.right <= innerWidth && row.scrollWidth <= row.clientWidth;
  })));
  if (process.env.VOICE_QA_DIR) await page.screenshot({ path: path.join(process.env.VOICE_QA_DIR, "agent-menu.png") });
  await options.last().tap();
  await confirmDialog("开启完全访问");
  await agentGroup.getByText(/完全访问已开启/).waitFor();
  assert.deepEqual(last("voice_agent_save").args.input, { permission_mode: "full_access", confirm_full_access: true });
  assert.ok(await page.locator("#voice-agent-enabled").isChecked());
  state.agent.failSave = true;
  await mode.tap();
  await options.nth(2).tap();
  await agentGroup.getByText(/保存权限模式失败/).waitFor();
  assert.match(await mode.innerText(), /完全访问/);
  state.agent.failSave = false;
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.locator("html:not(.is-phone) #voice-agent-mode:enabled").waitFor();
  await page.locator("#voice-agent-enabled").check();
  await mode.click();
  await options.first().waitFor();
  await page.waitForTimeout(350);
  if (process.env.VOICE_QA_DIR) await page.screenshot({ path: path.join(process.env.VOICE_QA_DIR, "agent-desktop.png") });
  await options.first().click();
  await mode.filter({ hasText: "编辑前询问" }).waitFor();
  await page.setViewportSize({ width: 820, height: 1000 });
  await page.evaluate(() => { document.documentElement.dataset.theme = "dark"; });
  await mode.click();
  await options.first().waitFor();
  await page.waitForTimeout(350);
  assert.ok(await options.evaluateAll(rows => rows.every(row => row.getBoundingClientRect().right <= innerWidth && row.scrollWidth <= row.clientWidth)));
  if (process.env.VOICE_QA_DIR) await page.screenshot({ path: path.join(process.env.VOICE_QA_DIR, "agent-tablet.png") });
  await page.keyboard.press("Escape");
  await page.evaluate(() => { document.documentElement.dataset.theme = "light"; });
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.locator("#voice-agent-enabled").check();
  await agentGroup.locator("summary").filter({ hasText: "工作目录" }).click();
  await agentGroup.locator("summary").filter({ hasText: "Codex 程序位置" }).click();
  await agentGroup.locator("input.m-field-input").nth(0).fill("C:\\agent-workspace");
  await agentGroup.locator("input.m-field-input").nth(1).fill("C:\\tools\\codex.exe");
  assert.equal(await page.locator("#voice-agent-save").isDisabled(), false, "填好工作目录与 CLI 后可以保存");
  await page.locator("#voice-agent-save").click();
  await agentGroup.locator("[role=status]").filter({ hasText: "已保存Agent 设置" }).waitFor();
  assert.deepEqual(last("voice_agent_save").args.input, { enabled: true, workspace: "C:\\agent-workspace", codex_executable: "C:\\tools\\codex.exe", claude_executable: "" }, "开启状态与路径一起提交");
  assert.ok(await agentGroup.getByText("严格模式当前未开启，Agent 不会运行").isVisible(), "严格模式没开时给出原因");
  assert.match(await agentGroup.locator("[data-voice-group-summary]").innerText(), /需要严格模式/);
  await shot("voice-agent");
  // 旁边的按钮走顶部同一套流程：先确认，取消就什么都不改
  const strictCalls = () => calls.filter((c) => c.command === "voice_strict_set");
  const strictBefore = strictCalls().length;
  await page.locator("#voice-agent-enable-strict").click();
  const strictDialog = page.getByRole("alertdialog").filter({ hasText: "开启严格模式？" });
  await strictDialog.locator('[data-dialog-action="cancel"]').click();
  await strictDialog.waitFor({ state: "detached" });
  assert.equal(strictCalls().length, strictBefore, "没确认不能开启");
  await page.locator("#voice-agent-enable-strict").click();
  await confirmDialog("开启");
  await page.locator('[data-testid="app-dialog"]').filter({ hasText: "严格模式已开启" }).locator(".app-dialog-foot button").click();
  assert.deepEqual(strictCalls().slice(strictBefore).map((c) => c.args.enabled), [true]);
  // 小智发起并经桌面批准或按模式放行后：全局可见运行提示只导航不写操作，桌面能停止运行中的任务
  state.agent.strict_mode = true;
  state.agent.runs = [{ id: "agentrun-1", approval_id: "a1", provider: "codex", permission_mode: "accept_edits", workspace_name: "agent-workspace", status: "running", stoppable: true, output: "正在读 README", error_code: null }];
  state.agentActivity = "running";
  await home();
  await page.clock.fastForward(5_100);
  const agentNotice = page.locator(".m-agent-notice");
  await agentNotice.waitFor({ timeout: 15_000 });
  assert.match(await agentNotice.innerText(), /本机 Agent 运行中/);
  const writesBeforeNotice = calls.filter(c => c.command === "voice_agent_save" || c.command === "voice_agent_stop").length;
  await agentNotice.click();
  await onPage("adv/developer");
  assert.equal(calls.filter(c => c.command === "voice_agent_save" || c.command === "voice_agent_stop").length, writesBeforeNotice, "全局运行提示只导航，不发写请求");
  const stopButton = agentGroup.getByRole("button", { name: /停止/ });
  await stopButton.waitFor({ timeout: 15_000 });
  assert.ok(await agentGroup.getByText(/接受编辑/).first().isVisible(), "任务记录显示当次权限模式");
  await stopButton.click();
  await confirmDialog("停止任务");
  await agentGroup.locator("[role=status]").filter({ hasText: "已请求停止" }).waitFor();
  assert.deepEqual(last("voice_agent_stop").args, { runId: "agentrun-1" }, "停止的是这条运行记录");
  state.agentActivity = null;
  await page.clock.fastForward(5_100);
  await agentNotice.waitFor({ state: "detached" });
  await agentGroup.getByText("已停止").first().waitFor();
  assert.equal(await agentGroup.getByRole("button", { name: /停止/ }).count(), 0, "已结束的任务不再提供停止");
  await page.locator("#voice-agent-enabled").uncheck();
  await page.locator("#voice-agent-save").click();
  await agentGroup.locator("[role=status]").filter({ hasText: "已保存Agent 设置" }).waitFor();
  assert.equal(last("voice_agent_save").args.input.enabled, false, "可以再关掉");
  await visit("tools", "刻东西、查材料、看图");
  assert.equal(await surface.locator("#voice-strict-state").count(), 1);
  await page.goto(new URL("/device/voice/tools/strict", local).href);
  await page.reload({ waitUntil: "domcontentloaded" });
  await onPage("tools/strict");
  await surface.locator("#voice-strict-state").waitFor();
  const strictToggle = surface.getByRole("switch", { name: "严格模式" });
  assert.equal(await strictToggle.isChecked(), true);
  await strictToggle.click();
  await page.getByRole("alertdialog").getByText(/没有桌面批准/).waitFor();
  await cancel();
  assert.equal(strictCalls().length, strictBefore + 1);
  for (const verb of ["关闭", "开启"]) {
    await strictToggle.click();
    await confirmDialog(verb);
    await page.getByTestId("app-dialog").getByRole("button", { name: "确定", exact: true }).click();
    await surface.locator('#voice-strict-state[aria-checked="' + (verb === "开启") + '"]').waitFor();
  }
  assert.deepEqual(strictCalls().slice(strictBefore).map(c => c.args.enabled), [true, false, true]);
  await visit("music", "音乐、资料、联网、家居", "本机音乐");
  await surface.getByText(/本次启动已跳过本地音乐/).waitFor();
  await visit("docs", "音乐、资料、联网、家居", "我的资料");
  await page.locator("#voice-knowledge-add").click();
  const kb = page.getByRole("switch", { name: "对话时启用 椴木工艺笔记" });
  for (const value of [true, false, true]) {
    await surface.locator('[role="switch"][aria-checked="' + value + '"]').waitFor();
    assert.equal(await kb.isChecked(), value);
    if (!value || !calls.some(c => c.args?.input?.action === "toggle_root")) await kb.click();
  }
  await visit("priv", "记忆和隐私");
  assert.equal(await surface.locator("#voice-live-debug, [aria-label=对话记忆]").count(), 0);
  assert.equal(await surface.locator("#context-memory-switch").isChecked(), false);
  await row("记住了什么").click();
  await onPage("priv/memory");
  await surface.locator('[aria-label="对话记忆"]').waitFor();
  await back();
  await onPage("priv");
  assert.equal(await surface.locator("[aria-label=对话记忆]").count(), 0);
  await row("分清是谁在说话").click();
  await onPage("who");
  await surface.getByText(/不能授权加工或家居/).first().waitFor();
  await visit("home/connect", "音乐、资料、联网、家居", "控制家里的设备", "连接 Home Assistant");
  await surface.locator('input[type="password"]').fill("synthetic-token");
  await back();
  const discard = page.getByRole("alertdialog");
  await discard.getByText("放弃没保存的修改？").waitFor();
  assert.doesNotMatch(await discard.innerText(), /synthetic-token/);
  await discard.locator('[data-dialog-action="cancel"]').click();
  await discard.waitFor({ state: "detached" });
  await onPage("home/connect");
  assert.equal(await surface.locator('input[type="password"]').inputValue(), "synthetic-token");
  await back();
  await confirmDialog("放弃并离开");
  await onPage("home");
  await row("连接 Home Assistant").click();
  assert.equal(await surface.locator('input[type="password"]').inputValue(), "");
  assert.equal(calls.filter(c => c.command === "voice_firmware_status" || c.command === "voice_usb_provision").length, 0);
  await visit("fw", "小智硬件", "导入固件");
  await waitUntil(() => calls.some(c => c.command === "voice_firmware_status"));
  await row("选择固件文件").waitFor();
  await visit("events", "最近发生了什么");
  assert.equal(await surface.locator("#voice-ai-bench-moved, #voice-group-ai-bench-hub, #voice-live-debug").count(), 0);
  console.log("voice agent and privacy passed");
  await openAdvanced("testing");
  await page.locator("#voice-ai-bench-checklist").waitFor();
  // UI 布局与防穿模回归断言：3 项状态行零溢出/零重叠、说明不截断、可选录音折叠栏默认折叠
  const benchLayout = await page.evaluate(() => {
    const hub = document.getElementById("voice-group-ai-testing");
    const items = Array.from(document.querySelectorAll('#voice-ai-bench-checklist [role="listitem"]'));
    const itemRects = items.map((item) => {
      const r = item.getBoundingClientRect();
      const pill = item.querySelector(".m-pill");
      const pr = pill ? pill.getBoundingClientRect() : null;
      const btn = item.querySelector("button, input");
      const br = btn ? btn.getBoundingClientRect() : null;
      const hint = item.querySelector("small");
      const hs = hint ? getComputedStyle(hint) : null;
      return {
        id: item.id,
        left: r.left,
        right: r.right,
        top: r.top,
        bottom: r.bottom,
        pillOverflow: pr ? pr.right > r.right + 1 || pr.left < r.left - 1 : false,
        btnOverflow: br ? br.right > r.right + 1 || br.left < r.left - 1 : false,
        hintNowrap: hs ? hs.whiteSpace === "nowrap" : false,
        hintClipped: hint ? hint.scrollWidth > hint.clientWidth + 1 : false,
      };
    });
    let overlapCount = 0;
    for (let i = 0; i < itemRects.length; i += 1) {
      for (let j = i + 1; j < itemRects.length; j += 1) {
        const a = itemRects[i];
        const b = itemRects[j];
        if (a.left < b.right - 1 && a.right > b.left + 1 && a.top < b.bottom - 1 && a.bottom > b.top + 1) {
          overlapCount += 1;
        }
      }
    }
    const foldBtn = document.getElementById("voice-ai-bench-advanced-fold-toggle");
    return {
      hubOverflow: hub ? hub.scrollWidth > hub.clientWidth + 1 : true,
      itemCount: itemRects.length,
      overlapCount,
      anyPillOverflow: itemRects.some((c) => c.pillOverflow),
      anyBtnOverflow: itemRects.some((c) => c.btnOverflow),
      anyHintNowrap: itemRects.some((c) => c.hintNowrap || c.hintClipped),
      foldClosedByDefault: Boolean(foldBtn && foldBtn.getAttribute("aria-expanded") === "false"),
    };
  });
  assert.equal(benchLayout.hubOverflow, false, "AI 联调与测试分组不得横向溢出");
  assert.equal(benchLayout.itemCount, 3, "n151 主区联调清单固定 3 项必要状态行（联调开关、小智在线、问题回归集）");
  assert.equal(benchLayout.overlapCount, 0, "3 项状态行彼此不得重叠");
  assert.equal(benchLayout.anyPillOverflow, false, "状态胶囊不得穿出边框");
  assert.equal(benchLayout.anyBtnOverflow, false, "操作按钮不得穿出边框");
  assert.equal(benchLayout.anyHintNowrap, false, "提示说明不得单行强制截断");
  assert.equal(benchLayout.foldClosedByDefault, true, "n151 高级分组默认折叠");
  assert.ok(await page.locator("#voice-ai-bench-issue-input").isVisible(), "主区显示手动问题说明输入框");
  assert.ok(await page.locator("#voice-ai-bench-copy-analyze").isVisible(), "主区显示“分析我标记的真实对话（推荐）”按钮");
  assert.ok(await page.locator("#voice-ai-bench-copy-audit").isVisible(), "主区显示“检查最近语音（只读）”按钮");
  assert.ok(await page.locator("#voice-ai-bench-copy-replay").isVisible(), "主区显示“回放回归集”按钮");
  if (process.env.VOICE_QA_DIR) {
    await page.locator(".m-main").evaluate((el) => el.scrollTo(0, 0));
    await page.locator("#voice-group-ai-testing").screenshot({
      path: path.join(process.env.VOICE_QA_DIR, "voice-ai-bench-hub.png"),
    });
    const foldToggle = page.locator("#voice-ai-bench-advanced-fold-toggle");
    await foldToggle.click();
    await page.locator("#voice-bench-recordings-box").waitFor({ state: "visible" });
    await page.locator("#voice-group-ai-testing").screenshot({
      path: path.join(process.env.VOICE_QA_DIR, "voice-ai-bench-hub-recorder-open.png"),
    });
    await foldToggle.click();
  }
  const origVpForBench = page.viewportSize();
  await page.setViewportSize({ width: 720, height: 1000 });
  await flushUi();
  await page.locator("#voice-group-ai-testing").waitFor({ state: "visible" });
  const narrowBench = await page.evaluate(() => {
    const hub = document.getElementById("voice-group-ai-testing");
    return {
      overflow: hub ? hub.scrollWidth > hub.clientWidth + 1 : true,
    };
  });
  assert.equal(narrowBench.overflow, false, "窄屏 720px 下 AI 联调与测试不得横向溢出");
  if (process.env.VOICE_QA_DIR) {
    await page.locator("#voice-group-ai-testing").screenshot({
      path: path.join(process.env.VOICE_QA_DIR, "voice-ai-bench-hub-narrow.png"),
    });
  }
  if (origVpForBench) {
    await page.setViewportSize(origVpForBench);
    await flushUi();
    await page.locator("#voice-group-ai-testing").waitFor({ state: "visible" });
  }
  const hubOrderOk = await page.evaluate(() => {
    const ids = [
      "voice-ai-bench-checklist",
      "voice-ai-bench-prompt-actions",
      "voice-ai-bench-advanced-fold",
      "voice-bench-recordings-box",
      "voice-laser-bench-box",
    ];
    const nodes = ids.map((id) => document.getElementById(id));
    if (nodes.some((n) => !n)) return false;
    for (let i = 0; i < nodes.length - 1; i += 1) {
      if (!(nodes[i].compareDocumentPosition(nodes[i + 1]) & Node.DOCUMENT_POSITION_FOLLOWING)) return false;
    }
    return true;
  });
  assert.equal(hubOrderOk, true, "VD6/LD/n151：AI 联调与测试内部顺序（状态清单 → 提示词复制 → 默认折叠高级分组［含外放与录音台］→ 激光空跑与测试说明）必须严格一致");
  assert.equal(await page.locator("#voice-debug-inject-box").count(), 0, "不再在底部重复渲染第二份调试注入开关卡片");
  assert.equal(await page.locator("#voice-asr-corpus-section").count(), 0, "识别语料已并入完整过程记录与对话记录与排障");
  // 验证调试注入开关与依附其下的「允许 AI 测试看照片」长期开关（置灰、首次打开确认、手动关、连带关、窄屏/深色/触屏 44px）
  const debugSwitch = page.locator("#voice-ai-bench-item-debug_inject #voice-debug-inject-switch");
  const camRow = page.locator("#voice-ai-bench-item-debug_inject #voice-debug-camera-view-row");
  const camSwitch = page.locator("#voice-ai-bench-item-debug_inject #voice-debug-camera-view-switch");
  assert.equal(await debugSwitch.isChecked(), false, "调试注入开关默认关闭");
  await camRow.waitFor({ state: "visible" });
  assert.match(await camRow.innerText(), /允许 AI 测试看照片[\s\S]*打开后一直有效，直到你关闭；只用你选定的摄像头/);
  assert.equal(await camRow.getAttribute("aria-disabled"), "true", "调试开关关闭时看照片行必须置灰");
  assert.equal(await camSwitch.isDisabled(), true, "调试开关关闭时看照片开关必须禁用");
  assert.equal(await camSwitch.isChecked(), false, "看照片开关默认关闭");
  assert.equal(await page.locator("#voice-debug-camera-view-grant-btn").count(), 0, "旧一次性许可按钮必须彻底移除");
  await debugSwitch.click();
  await confirmDialog("开启调试注入");
  await page.waitForFunction(() => document.querySelector("#voice-debug-inject-switch")?.getAttribute("aria-checked") === "true");
  await page.locator("#voice-ai-bench-item-debug_inject #voice-debug-inject-meta").waitFor({ state: "visible" });
  assert.equal(await camRow.getAttribute("aria-disabled"), null, "打开调试开关后看照片行解锁");
  assert.equal(await camSwitch.isDisabled(), false, "打开调试开关后看照片开关可用");
  assert.equal(await camSwitch.isChecked(), false, "打开调试开关不会自动打开看照片开关");
  // 首次打开需确认并说明可能发给绑定的云端识图模型；点取消保持关闭
  await camSwitch.click();
  assert.match(await page.getByTestId("app-dialog").innerText(), /云端识图模型/);
  await page.getByTestId("app-dialog").locator('[data-dialog-action="cancel"]').click();
  await page.getByTestId("app-dialog").waitFor({ state: "detached" });
  assert.equal(await camSwitch.isChecked(), false, "取消确认不得开启看照片开关");
  // 确认打开
  await camSwitch.click();
  await confirmDialog("开启看照片");
  await page.waitForFunction(() => document.querySelector("#voice-debug-camera-view-switch")?.getAttribute("aria-checked") === "true");
  assert.ok(
    calls.some((c) => c.command === "voice_local_save" && c.args?.settings?.debug_camera_view_enabled === true),
    "确认后必须调用主窗口命令 voice_local_save 保存 debug_camera_view_enabled: true",
  );
  assert.equal(calls.some((c) => c.command === "voice_debug_camera_view_grant"), false, "不得调用已移除的旧命令");
  if (process.env.VOICE_QA_DIR) {
    await page.clock.fastForward(400);
    await flushUi();
    await page.locator(".m-main").evaluate((el) => el.scrollTo(0, 0));
    await page.locator("#voice-group-ai-testing").screenshot({
      path: path.join(process.env.VOICE_QA_DIR, "voice-ai-bench-hub-switch-on.png"),
    });
    // 深色主题截图与校验
    const prevTheme = await page.evaluate(() => document.documentElement.getAttribute("data-theme") || "");
    await page.evaluate(() => document.documentElement.setAttribute("data-theme", "dark"));
    await page.clock.fastForward(400);
    await flushUi();
    await page.locator("#voice-group-ai-testing").screenshot({
      path: path.join(process.env.VOICE_QA_DIR, "voice-ai-bench-hub-dark.png"),
    });
    await page.evaluate((t) => {
      if (t) document.documentElement.setAttribute("data-theme", t);
      else document.documentElement.removeAttribute("data-theme");
    }, prevTheme);
    await flushUi();
  }
  // 窄屏与触屏（手机 375px、平板竖屏 768px、平板横屏 1024px）零溢出且触屏可点区 ≥ 44px
  for (const [label, vp, cls] of [
    ["手机 375px", { width: 375, height: 844 }, ["is-phone", "is-handset"]],
    ["平板竖屏 768px", { width: 768, height: 1024 }, ["is-phone", "is-tablet", "is-tablet-portrait"]],
    ["平板横屏 1024px", { width: 1024, height: 768 }, ["is-tablet", "is-tablet-landscape"]],
  ]) {
    await page.setViewportSize(vp);
    await page.clock.fastForward(200);
    await flushUi();
    await page.locator("#voice-debug-camera-view-switch").waitFor({ state: "visible" });
    await page.evaluate((classes) => {
      document.documentElement.classList.remove("is-phone", "is-handset", "is-tablet", "is-tablet-portrait", "is-tablet-landscape");
      for (const c of classes) document.documentElement.classList.add(c);
    }, cls);
    await page.clock.fastForward(400);
    await flushUi();
    const geom = await page.evaluate((classes) => {
      const root = document.documentElement;
      for (const c of classes) root.classList.add(c);
      const row = document.getElementById("voice-debug-camera-view-row");
      const sw = document.getElementById("voice-debug-camera-view-switch");
      const rr = row.getBoundingClientRect();
      const sr = sw.getBoundingClientRect();
      return {
        rowOverflow: row.scrollWidth > row.clientWidth + 1,
        swInside: sr.left >= rr.left - 1 && sr.right <= rr.right + 1,
        swW: sr.width,
        swH: sr.height,
      };
    }, cls);
    assert.equal(geom.rowOverflow, false, `${label} 下看照片行不得横向溢出`);
    assert.equal(geom.swInside, true, `${label} 下看照片开关不得穿出行边界`);
    assert.ok(geom.swW >= 44 && geom.swH >= 44, `${label} 触屏可点区须 ≥ 44px，实测 ${geom.swW}x${geom.swH}`);
    if (process.env.VOICE_QA_DIR) {
      await page.locator("#voice-group-ai-testing").screenshot({
        path: path.join(process.env.VOICE_QA_DIR, `voice-ai-bench-hub-${vp.width}.png`),
        animations: "disabled",
      });
    }
  }
  await page.evaluate(() => document.documentElement.classList.remove("is-phone", "is-handset", "is-tablet", "is-tablet-portrait", "is-tablet-landscape"));
  if (origVpForBench) {
    await page.setViewportSize(origVpForBench);
    await page.clock.fastForward(200);
    await flushUi();
    await page.locator("#voice-debug-camera-view-switch").waitFor({ state: "visible" });
  }
  // 手动关闭看照片开关：立即关闭无需弹窗，再开并关调试总开关验证连带关闭
  await camSwitch.click();
  await page.waitForFunction(() => document.querySelector("#voice-debug-camera-view-switch")?.getAttribute("aria-checked") === "false");
  assert.equal(await page.getByTestId("app-dialog").count(), 0, "手动关闭看照片开关不弹确认框");
  await camSwitch.click();
  await confirmDialog("开启看照片");
  await page.waitForFunction(() => document.querySelector("#voice-debug-camera-view-switch")?.getAttribute("aria-checked") === "true");
  await debugSwitch.click();
  await page.waitForFunction(() => document.querySelector("#voice-debug-inject-switch")?.getAttribute("aria-checked") === "false");
  assert.equal(await camSwitch.isChecked(), false, "关闭调试开关时必须连带关闭看照片开关");
  assert.equal(await camSwitch.isDisabled(), true, "关闭调试开关后看照片开关重新禁用");
  assert.equal(await camRow.getAttribute("aria-disabled"), "true", "关闭调试开关后看照片行重新置灰");
  // 测试时间窗：平铺警告条持续刷新；刷新失败或到期立刻停止宣称「已锁定」，警告色与窄屏可见
  const activeBanner = page.locator("#voice-ai-bench-active-banner");
  const statusCalls = () => calls.filter((c) => c.command === "voice_builtin_status").length;
  const pollOnce = async () => {
    const before = statusCalls();
    await page.clock.fastForward(4_100);
    await waitUntil(() => statusCalls() > before);
  };
  // 「立即结束测试」前发出的旧轮询最后才返回时，不得把“已锁定”写回来，并在它结束后立即补拉一次
  const assertStopDropsStalePoll = async ({ deviceId, stopButton, locked }) => {
    const sessions = state.builtin.sessions;
    const read = handlers.voice_builtin_status;
    const expiresAt = Math.floor((await page.evaluate(() => Date.now())) / 1000) + 600;
    state.builtin.sessions = sessions.map((s) => (s.device_id === deviceId ? { ...s, bench_window: { active: true, max_minutes: 30, expires_at: expiresAt } } : s));
    await pollOnce();
    await locked.filter({ hasText: "物理动作已锁定" }).waitFor();
    const stale = read();
    const held = [];
    handlers.voice_builtin_status = () => new Promise((resolve) => held.push(resolve));
    await pollOnce();
    state.builtin.sessions = sessions;
    await stopButton.click();
    await locked.waitFor({ state: "detached" });
    assert.equal(last("voice_device_request").args.request, "close_bench_window");
    handlers.voice_builtin_status = read;
    const before = statusCalls();
    for (const resolve of held) resolve(stale);
    await waitUntil(() => statusCalls() > before); // 时钟没动，这次请求只能是补拉
    await flushUi();
    assert.equal(await locked.count(), 0, "旧响应不得把锁定标记写回");
  };
  // 改窗口宽度会换布局并重建横幅；量到已移除的旧元素时颜色全为空，返回 null 由调用方重取
  const bannerColors = () => activeBanner.evaluate((el) => {
    if (!el.isConnected) return null;
    const probe = document.createElement("i");
    el.parentElement.append(probe);
    const resolve = (name) => {
      probe.style.color = `var(${name})`;
      return getComputedStyle(probe).color;
    };
    const colors = { actual: getComputedStyle(el).color, amber: resolve("--m-amber-ink"), gray: resolve("--m-muted") };
    probe.remove();
    return colors;
  });
  const assertAmber = async (label) => {
    const deadline = performance.now() + 10_000;
    let colors;
    while (!(colors = await bannerColors())) assert.ok(performance.now() < deadline, `${label}：警告条一直没有重建完成`);
    const { actual, amber, gray } = colors;
    assert.ok(actual && amber && gray, `${label}：必须读到实际颜色`);
    assert.equal(actual, amber, `${label}：警告条必须是琥珀警告色`);
    assert.notEqual(actual, gray, `${label}：不得被普通文字灰色盖掉`);
  };
  const LOCKED = "整体测试中（物理动作已锁定）";
  const idleSession = state.builtin.sessions[0];
  const readStatus = handlers.voice_builtin_status;
  const windowEnd = Math.floor((await page.evaluate(() => Date.now())) / 1000) + 120;
  state.builtin.sessions = [{ ...idleSession, bench_window: { active: true, max_minutes: 30, expires_at: windowEnd } }];
  await pollOnce();
  await activeBanner.filter({ hasText: LOCKED }).waitFor();
  await assertAmber("测试进行中");
  handlers.voice_builtin_status = () => { throw new Error("模拟刷新失败"); };
  await pollOnce();
  await activeBanner.filter({ hasText: /测试状态待确认：状态刷新失败（.*模拟刷新失败.*）/ }).waitFor();
  await assertAmber("刷新失败");
  await page.setViewportSize({ width: 375, height: 844 });
  assert.ok(await activeBanner.isVisible(), "窄屏必须保留警告横幅");
  await assertAmber("窄屏");
  const narrowBanner = await activeBanner.evaluate((el) => {
    const r = el.getBoundingClientRect();
    return { clipped: el.scrollWidth > el.clientWidth + 1, inside: r.left >= 0 && r.right <= 376 };
  });
  assert.deepEqual(narrowBanner, { clipped: false, inside: true }, "窄屏警告横幅完整显示不截断");
  assert.equal(await page.locator("#ai-link-check").count(), 0, "测试页不挂载机器体检");
  await page.setViewportSize(origVpForBench);
  assert.ok(await activeBanner.locator("button").filter({ hasText: "立即结束测试" }).isVisible());
  handlers.voice_builtin_status = readStatus;
  await pollOnce();
  await activeBanner.filter({ hasText: LOCKED }).waitFor();
  // 下一次刷新迟迟不返回时，到期当刻也要自行改口
  const pendingStatus = []; // 全局提示等后台也会读同一状态，全部挂起、稍后一并放行
  handlers.voice_builtin_status = () => new Promise((resolve) => pendingStatus.push(resolve));
  await pollOnce();
  await page.clock.fastForward(120_000);
  await activeBanner.filter({ hasText: /测试状态待确认：测试时间窗已到期/ }).waitFor();
  await assertAmber("到期当刻");
  state.builtin.sessions = [idleSession];
  handlers.voice_builtin_status = readStatus;
  for (const resolve of pendingStatus) resolve(readStatus());
  await activeBanner.waitFor({ state: "detached" });
  await assertStopDropsStalePoll({
    deviceId: idleSession.device_id,
    stopButton: page.locator(`[id="voice-ai-bench-stop-${idleSession.device_id}"]`),
    locked: activeBanner,
  });

  // 麦克风初始化（AudioContext.resume 未返回）时收起录音台折叠区：立即停掉媒体流，resume 迟到也不得开始录音
  await page.evaluate(() => {
    const mic = { stops: 0, closes: 0, sources: 0, resume: null };
    window.__benchMic = mic;
    window.__realAudioContext = window.AudioContext;
    Object.defineProperty(navigator, "mediaDevices", {
      configurable: true,
      value: { getUserMedia: async () => ({ getTracks: () => [{ stop: () => { mic.stops += 1; } }] }) },
    });
    window.AudioContext = class {
      state = "suspended";
      resume() { return new Promise((resolve) => { mic.resume = resolve; }); }
      async close() { mic.closes += 1; }
      createMediaStreamSource() { mic.sources += 1; throw new Error("收起后不得继续建立录音"); }
    };
  });
  const advFoldBtn = page.locator("#voice-ai-bench-advanced-fold-toggle");
  await advFoldBtn.click();
  await page.locator("#voice-bench-rec-start").click();
  await page.waitForFunction(() => typeof window.__benchMic.resume === "function");
  await advFoldBtn.click();
  await page.waitForFunction(() => window.__benchMic.stops > 0, null, { timeout: 3_000 });
  await page.evaluate(() => window.__benchMic.resume());
  await flushUi();
  assert.deepEqual(
    await page.evaluate(() => ({ stops: window.__benchMic.stops, closes: window.__benchMic.closes, sources: window.__benchMic.sources })),
    { stops: 1, closes: 1, sources: 0 },
    "收起时媒体流与音频上下文各释放一次，迟到的 resume 不再继续",
  );
  await advFoldBtn.click();
  assert.ok(await page.locator("#voice-bench-rec-start").isEnabled(), "重新展开后可再次开始录音");
  assert.equal(await page.locator("#voice-bench-rec-feedback").count(), 0, "收起取消不算录音失败");
  await advFoldBtn.click();
  await page.evaluate(() => {
    delete navigator.mediaDevices;
    window.AudioContext = window.__realAudioContext;
  });
  // 返回语音中心「记录与诊断」继续检查审批记录、事件记录与对话记录
  await openVoice();
  await page.locator("#voice-mode-card").waitFor();
  await visit("events", "最近发生了什么");
  await page.locator("#voice-approvals-card").getByText("控制器忙，未开始加工（错误码 controller_busy）").waitFor();
  assert.match(await page.locator("#voice-approvals-card").innerText(), /最近 1 条/);
  const eventsCard = surface;
  assert.equal(await eventsCard.locator(".m-voice-event").count(), 5, "全部保留的事件都显示，不再只截 20 条");
  // 每条前面标明来源；旧记录没有 source 时按小智显示
  assert.deepEqual(
    await eventsCard.locator(".m-voice-event-source").allInnerTexts(),
    ["激光雕刻", "MOSS 软件", "小智", "小智", "小智"],
  );
  assert.match(await page.locator("#voice-events-source-laser").innerText(), /激光雕刻 1 · 问题 1/);
  const beforeFilters = await page.evaluate(() => history.length);
  await page.locator("#voice-events-source-laser").click();
  assert.equal(new URL(page.url()).searchParams.get("source"), "laser");
  assert.equal(await eventsCard.locator(".m-voice-event").count(), 1, "只看激光雕刻");
  assert.match(await eventsCard.locator(".m-voice-event").innerText(), /激光雕刻[\s\S]*加工失败：wf-9，停在第 88\/400 行[\s\S]*怎么办：图形超出了机器行程/);
  await page.locator("#voice-events-source-moss").click();
  assert.match(await eventsCard.locator(".m-voice-event").innerText(), /MOSS 软件[\s\S]*本地视觉模型/);
  await page.locator("#voice-events-source-all").click();
  await eventsCard.getByText("有 12 条较早的日常记录已被覆盖（最多保留 300 条）").waitFor();
  await eventsCard.getByText(/本地音乐目录当前不可用/).waitFor();
  const errorEvent = eventsCard.locator('.m-voice-event[data-level="error"][data-source="xiaozhi"]');
  assert.match(await errorEvent.innerText(), /错误[\s\S]*密钥\/权限[\s\S]*怎么办：密钥填错/);
  await errorEvent.getByText("技术细节").click();
  await errorEvent.getByText("服务方原话：Incorrect API key provided").waitFor();
  assert.match(await eventsCard.locator('.m-voice-event[data-level="warn"][data-source="xiaozhi"]').innerText(), /怎么办：检查设备供电和 Wi-Fi/, "没有自带建议时用分类的大白话建议");
  await page.locator("#voice-events-only-problems").click();
  assert.equal(new URL(page.url()).searchParams.get("problems"), "1");
  assert.equal(await page.evaluate(() => history.length), beforeFilters);
  assert.equal(await eventsCard.locator(".m-voice-event").count(), 4, "只看错误和警告（三类来源都算）");
  await page.locator("#voice-events-only-problems").click();
  await page.locator("#voice-diagnostics-export").click();
  await page.locator("#voice-diagnostics-export-result").getByText(/诊断包已保存：moss-voice-diagnostics-1790000000\.json（5 条事件/).waitFor();
  assert.ok(last("voice_diagnostics_export"), "导出走后端命令");
  await visit("chat", "记忆和隐私", "查看对话记录");
  assert.match(await page.locator("#voice-turn-timings").innerText(), /第 2 轮 · 没识别出文字，已忽略 · fake-asr · 设备 aa:bb:cc:11:22:33/);
  assert.equal(await page.locator("#voice-live-debug").getByText(/0ms|100% 生效/).count(), 0, "不再出现未测量的 0ms / 100% 说法");
  // 8b. n51 / n81：记录与诊断 -> 持久化对话记录与排障（默认开启、重启保留，支持关键词筛选、划词追加纠偏与确认清空）
  const historySettings = async () => {
    await page.locator("#voice-chat-log-manage").click();
    await onPage("priv");
    await page.locator("#voice-history-settings").waitFor();
  };
  const historyList = async () => {
    await row("查看对话记录").click();
    await onPage("chat");
    await page.locator("#voice-live-debug").waitFor();
    assert.equal(await page.locator("#voice-debug-trace-switch").count(), 0);
  };
  const openExports = async () => {
    await page.getByText("导出和清空", { exact: true }).click();
    await page.locator("#voice-chat-log-export-json").waitFor();
  };
  await surface.locator("#voice-live-debug").waitFor(); await historySettings();
  assert.equal(await page.locator("#voice-debug-trace-switch").isChecked(), true, "语音对话记录默认开启");
  await historyList();
  await page.locator("#voice-live-debug").getByText("帮我切椴木书签").waitFor();
  await page.locator("#voice-live-debug").getByText("屏幕已播：").waitFor();
  await page.locator("#voice-chat-log-search").fill("不存在的关键词");
  await page.clock.fastForward(260);
  await page.locator("#voice-live-debug").getByText(/没有找到包含/).waitFor();
  await page.locator("#voice-chat-log-search").fill("");
  await page.clock.fastForward(260);
  await page.locator("#voice-live-debug").getByRole("button", { name: "纠偏此句" }).click();
  await page.locator("#voice-debug-right-word").fill("帮我切东北椴木书签");
  await page.locator("#voice-debug-add-correction").click();
  await page.locator("#voice-live-debug").getByText(/已添加同音纠偏/).waitFor();
  assert.ok(state.builtin.local.settings.custom_asr_corrections.includes("帮我切段木书签=帮我切东北椴木书签"));
  // 8b-2. n151：对话记录标记“这轮有问题”自动进回归集、状态卡联动更新、取消标记默认保留回归集
  // n213：标记表单收在“高级：标记问题”里，默认不出现在每条记录上
  assert.equal(await page.locator('#voice-live-debug button[data-action="mark-issue"]').count(), 0, "默认不显示“这轮有问题”按钮");
  await page.locator("#voice-live-debug #voice-trace-advanced > summary").click();
  await page.locator('#voice-live-debug button[data-action="mark-issue"]').first().click();
  // n152：问题类型不预选，未选类型时不能保存（此前默认“识别错了”，只写备注会被错记）
  assert.equal(await page.locator('#voice-live-debug [data-issue-types] button[aria-pressed="true"]').count(), 0, "问题类型不预选");
  assert.ok(await page.locator('#voice-live-debug button[data-action="save-issue"]').isDisabled(), "未选类型时保存置灰");
  await page.locator("#voice-live-debug [data-issue-type-hint]").waitFor();
  await page.locator("#voice-live-debug [data-issue-editor]").getByRole("button", { name: "回答或动作不对" }).click();
  await page.locator('#voice-live-debug [data-issue-editor] input[aria-label="期望说明"]').fill("应先询问材料厚度");
  await page.locator('#voice-live-debug [data-issue-editor] input[aria-label="应调用的工具名"]').fill("laser_workflow_tool");
  await page.locator('#voice-live-debug button[data-action="save-issue"]').click();
  await page.locator("#voice-live-debug").getByText(/问题：回答或动作不对 · 已入回归集/).waitFor();
  assert.equal(state.builtin.regression.total_cases, 1, "标记后自动收入本机回归集");
  await page.locator('#voice-live-debug button[data-action="unmark-issue"]').first().click();
  await page.getByTestId("app-dialog").getByRole("button", { name: "保留在回归集" }).click();
  await page.locator("#voice-live-debug").getByText(/回归集用例已保留/).waitFor();
  assert.equal(state.builtin.regression.total_cases, 1, "选择保留在回归集时计数不变");
  // n152 / n153：不选类型只写原话也能保存——“小智不出声”自动归到「没出声 / 没回应」并要求应答
  const editor = page.locator("#voice-live-debug [data-issue-editor]");
  const shouldReplySel = page.locator('#voice-live-debug [data-issue-editor] button[aria-label="这句是否应该回答"]');
  const latencyInput = page.locator('#voice-live-debug [data-issue-editor] input[aria-label="时延上限毫秒"]');
  await page.locator('#voice-live-debug button[data-action="mark-issue"]').first().click();
  await editor.locator('input[aria-label="期望说明"]').fill("小智不出声");
  assert.equal(await editor.getByRole("button", { name: "没出声 / 没回应" }).getAttribute("aria-pressed"), "true", "按原话自动归类");
  assert.equal(await shouldReplySel.inputValue(), "true", "没出声自动要求应答");
  assert.match(await page.locator("#voice-live-debug [data-issue-type-hint]").innerText(), /已按你的描述自动选了「没出声 \/ 没回应」/);
  // 手动换类型：撤回上一类型自动填的期望，再按新类型补默认
  await editor.getByRole("button", { name: "反应太慢" }).click();
  assert.equal(await shouldReplySel.inputValue(), "", "换类型撤回自动应答");
  assert.equal(await latencyInput.inputValue(), "3000", "反应太慢自动填时延上限");
  await editor.getByRole("button", { name: "没出声 / 没回应" }).click();
  assert.equal(await latencyInput.inputValue(), "", "换回没出声撤回自动时延");
  assert.equal(await shouldReplySel.inputValue(), "true");
  await page.locator('#voice-live-debug button[data-action="save-issue"]').click();
  await page.locator("#voice-live-debug").getByText(/问题：没出声 \/ 没回应 · 已入回归集/).waitFor();
  const markCalls = () => calls.filter((c) => c.command === "voice_asr_corpus_manage" && c.args?.input?.action === "trace_mark_issue");
  const noReplyCall = markCalls().at(-1);
  assert.equal(noReplyCall.args.input.issue_type, "no_reply");
  assert.equal(noReplyCall.args.input.should_reply, true);
  assert.equal(noReplyCall.args.input.note, "小智不出声");
  // 对不上预设的原话记为“其他”，标签直接显示原话摘要
  await page.locator('#voice-live-debug button[data-action="unmark-issue"]').first().click();
  await page.getByTestId("app-dialog").getByRole("button", { name: "保留在回归集" }).click();
  await page.locator("#voice-live-debug").getByText(/回归集用例已保留/).waitFor();
  await page.locator('#voice-live-debug button[data-action="mark-issue"]').first().click();
  await editor.locator('input[aria-label="期望说明"]').fill("材料库名字显示乱码");
  assert.equal(await editor.locator('[data-issue-types] button[aria-pressed="true"]').count(), 0);
  assert.match(await page.locator("#voice-live-debug [data-issue-type-hint]").innerText(), /将记为「其他」/);
  await page.locator('#voice-live-debug button[data-action="save-issue"]').click();
  await page.locator("#voice-live-debug").getByText(/问题：其他 · 材料库名字显示乱码 · 已入回归集/).waitFor();
  assert.equal(markCalls().at(-1).args.input.issue_type, "other");
  // 收起“高级：标记问题”只是藏起来：正在写的草稿保留，再展开还在（此前收起会悄悄丢掉）
  await page.locator('#voice-live-debug button[data-action="unmark-issue"]').first().click();
  await page.getByTestId("app-dialog").getByRole("button", { name: "保留在回归集" }).click();
  await page.locator("#voice-live-debug").getByText(/回归集用例已保留/).waitFor();
  await page.locator('#voice-live-debug button[data-action="mark-issue"]').first().click();
  await editor.locator('input[aria-label="期望说明"]').fill("草稿：收起再展开不能丢");
  await page.locator("#voice-live-debug #voice-trace-advanced > summary").click();
  await editor.waitFor({ state: "detached" });
  assert.equal(await page.locator('#voice-live-debug button[data-action="mark-issue"]').count(), 0, "收起后不显示标记按钮");
  await page.locator("#voice-live-debug #voice-trace-advanced > summary").click();
  await editor.waitFor();
  assert.equal(await editor.locator('input[aria-label="期望说明"]').inputValue(), "草稿：收起再展开不能丢", "草稿内容还在");
  await editor.getByRole("button", { name: /^取消$/ }).click();
  await editor.waitFor({ state: "detached" });
  // 跳到 AI 中心核对问题回归集状态卡同步显示已保留的回归用例数，再返回语音中心继续
  await openAdvanced("testing");
  await page.locator("#voice-ai-bench-item-regression").waitFor();
  assert.match(await page.locator("#voice-ai-bench-item-regression").innerText(), /共 1 条 · 尚未回放/);
  await openVoice();
  await page.locator("#voice-mode-card").waitFor();
  await visit("chat", "记忆和隐私", "查看对话记录");
  await surface.locator("#voice-live-debug").waitFor(); await historySettings();
  // 8b-3. n213：对话记录永久保存、保留时长、统计行、单条删除可撤销、缩短保留前确认并可先导出、导出 JSON / Markdown、清空二次确认
  const chatLogOldRow = (id, at_ms, text) => ({ id, at_ms, date: "2026-11-10", has_audio: false, device_id: "aa:bb:cc:11:22:33", session_id: `s-old-${id}`, turn: 1, at: Math.floor(at_ms / 1000), raw_asr: text, corrected_asr: text, tools: [], reply: "旧回复。", spoken: "旧回复。", outcome: "done" });
  state.builtin.debug_traces.push(chatLogOldRow(11, 1_789_000_000_000, "很久以前的一句"), chatLogOldRow(12, 1_788_000_000_000, "更早的一句"));
  // Switch 是 role=switch 按钮，CSS :checked 匹配不到；关、开都要等保存落定后再动下一次。
  const traceSwitch = page.locator("#voice-debug-trace-switch");
  await page.locator('#voice-debug-trace-switch:enabled[aria-checked="true"]').waitFor({ state: "attached" });
  const callsBefore = calls.length;
  const traceSaves = () => calls.slice(callsBefore).filter((c) => c.command === "voice_local_save");
  await traceSwitch.uncheck();
  await waitUntil(() => traceSaves().some((c) => c.args?.settings?.chat_log_enabled === false));
  await page.locator('#voice-debug-trace-switch:enabled[aria-checked="false"]').waitFor({ state: "attached" });
  await traceSwitch.check();
  await waitUntil(() => traceSaves().some((c) => c.args?.settings?.chat_log_enabled === true));
  await page.locator('#voice-debug-trace-switch:enabled[aria-checked="true"]').waitFor({ state: "attached" });
  await page.clock.fastForward(30_100);
  await page.locator("#voice-chat-log-stats").getByText(/共 3 条 · 占 .+ · 最早 20\d\d-\d\d-\d\d/).waitFor();
  assert.equal(await page.locator("#voice-chat-log-retention").inputValue(), "0", "保留时长默认永久");
  assert.ok(await page.locator('#voice-history-settings').evaluate((el) => parseFloat(getComputedStyle(el).marginTop) > 0), "分组标题与上一组留有间距");
  assert.match(await page.locator("#voice-chat-log-stats").innerText(), /最早 20\d\d-\d\d-\d\d。其中文字约 .+，过程记录与录音 .+（2 天）。$/);
  assert.deepEqual((await readPickerMenu(page.locator("#voice-chat-log-retention"))).map((item) => item.label), ["永久", "1 年", "90 天", "30 天"]);
  await historyList();
  await page.locator("#voice-live-debug").getByText("很久以前的一句").waitFor();
  assert.equal(await page.locator("#voice-live-debug").getByText(/本机最多保留最近 500 条/).count(), 0, "不再有 500 条上限的说法");
  assert.ok(calls.some((c) => c.command === "voice_asr_corpus_manage" && c.args?.input?.action === "chat_log_list"), "列表由后端分页读取");
  // 单条删除：先隐藏并显示“已删除 · 撤销”，5 秒后才调用删除接口；撤销的不调用
  const deleteCalls = () => calls.filter((c) => c.args?.input?.action === "chat_log_delete");
  await page.locator('#voice-live-debug [data-chat-trace-card] button[data-action="delete-trace"]').nth(0).click();
  await page.locator("#voice-live-debug [data-undo-for]").getByRole("button", { name: "撤销" }).click();
  assert.equal(await page.locator("#voice-live-debug [data-chat-trace-card]").count(), 3, "撤销后这条回到列表");
  await page.locator('#voice-live-debug [data-chat-trace-card] button[data-action="delete-trace"]').nth(1).click();
  await page.locator("#voice-live-debug [data-undo-for]").getByText(/已删除第 1 轮“很久以前的一句”/).waitFor();
  assert.equal(await page.locator("#voice-live-debug [data-chat-trace-card]").count(), 2, "删除先隐藏");
  assert.equal(deleteCalls().length, 0, "5 秒内还没有调用删除接口");
  await page.clock.fastForward(4_500);
  await flushUi();
  assert.equal(deleteCalls().length, 0, "未满 5 秒撤销窗口前仍不调用删除接口");
  await page.clock.fastForward(600);
  await waitUntil(() => deleteCalls().length > 0);
  assert.deepEqual(deleteCalls().map((c) => c.args.input.id), [11], "只提交没撤销的那一条");
  assert.equal(state.builtin.debug_traces.length, 2);
  // 缩短保留时长：先写明条数与大小，可先导出；取消不保存
  state.mockWouldDelete = { 30: { retention_days: 30, count: 1, approx_bytes: 2048, trace_days: 1, trace_bytes: 2 * 1024 * 1024 } };
  await historySettings();
  const retention = page.locator("#voice-chat-log-retention");
  await retention.selectOption("30");
  const appDialog = page.getByTestId("app-dialog");
  await appDialog.getByText(/只保留 30 天，将立即删除 1 条对话记录（约 2\.0 KB）和\s?1 天的过程记录与录音（约 2\.0 MB），删除后不能恢复/).waitFor();
  await page.waitForFunction(() => document.activeElement?.textContent?.trim() === "先导出", null, { timeout: 3000 });
  await appDialog.getByText(/导出只含对话文字，录音与过程记录不在导出文件里/).waitFor();
  await appDialog.getByRole("button", { name: "先导出" }).click();
  // 桌面端导出交给后端：页面只传格式与搜索条件，不传路径与内容，也不再弹“导出完成”框
  await appDialog.getByText(/已导出对话文字。现在按“30 天”删除旧记录并保存吗/).waitFor();
  assert.deepEqual(chatLogExportRequests.at(-1), { format: "json", query: "", device_ids: [] }, "先导出的是全部记录");
  assert.equal(exportedFiles.length, 0, "不再经 save_export_file 把整份内容搬过 IPC");
  await appDialog.getByText(/这 1 天的录音删除后不能恢复/).waitFor();
  await page.waitForFunction(() => document.activeElement?.textContent?.trim() === "取消", null, { timeout: 3000 });
  await appDialog.locator('[data-dialog-action="cancel"]').click();
  assert.equal(calls.some((c) => c.command === "voice_local_save" && "chat_log_retention_days" in (c.args?.settings || {})), false, "取消不保存");
  await page.waitForFunction(() => document.querySelector("#voice-chat-log-retention")?.value === "0");
  // 确认删除：带确认标记保存，旧记录立即消失
  await retention.selectOption("30");
  await appDialog.getByRole("button", { name: "删除 1 条并保存" }).click();
  await page.locator("#voice-history-settings").getByText(/已改为只保留最近 30 天，旧记录已删除/).waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { chat_log_retention_days: 30, chat_log_retention_confirmed: true });
  assert.equal(state.builtin.debug_traces.some((item) => item.id === 12), false);
  assert.equal(await retention.inputValue(), "30");
  // 放宽（改回永久）不删东西，不弹确认
  await retention.selectOption("0");
  await page.locator("#voice-history-settings").getByText(/已改为永久保存/).waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { chat_log_retention_days: 0, chat_log_retention_confirmed: false });
  // 只有录音与过程记录要删（没有对话文字）：导出里没有它们，不给“先导出”，文案也不暗示导出能留底
  state.mockWouldDelete = { 90: { retention_days: 90, count: 0, approx_bytes: 0, trace_days: 2, trace_bytes: 4 * 1024 * 1024 } };
  await retention.selectOption("90");
  await appDialog.getByText(/将立即删除 2 天的过程记录与录音（约 4\.0 MB）/).waitFor();
  await appDialog.getByText(/没有对话文字可导出/).waitFor();
  assert.equal(await appDialog.getByRole("button", { name: "先导出" }).count(), 0, "只删录音时不提供先导出");
  assert.equal(await appDialog.getByRole("button", { name: "删除旧录音并保存" }).count(), 1);
  // 回车：点一下说明文字（焦点掉出按钮）再按回车，不能确认删除
  await appDialog.getByText(/没有对话文字可导出/).click();
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.activeElement?.textContent?.trim() === "取消", null, { timeout: 3000 });
  assert.equal(await appDialog.count(), 1, "危险确认框里点了文字再按回车，弹窗还在");
  assert.equal(calls.some((c) => c.command === "voice_local_save" && c.args?.settings?.chat_log_retention_days === 90), false, "没有被回车确认");
  await appDialog.locator('[data-dialog-action="cancel"]').click();
  await page.waitForFunction(() => document.querySelector("#voice-chat-log-retention")?.value === "0");
  state.mockWouldDelete = {};
  // 导出 Markdown 与按搜索导出 JSON
  chatLogExportRequests.length = 0;
  await openExports();
  await page.locator("#voice-chat-log-export-md").click();
  await page.locator("#voice-history-settings").getByText(/已导出 1 条对话记录，文件名 moss-chat-log-20261205-090000\.md/).waitFor();
  assert.deepEqual(chatLogExportRequests[0], { format: "markdown", query: "", device_ids: [] });
  await historyList();
  await page.locator("#voice-chat-log-search").fill("椴木");
  await page.clock.fastForward(260);
  await page.locator("#voice-live-debug").getByText(/找到 1 条/).waitFor();
  await historySettings();
  await openExports();
  await page.locator("#voice-chat-log-export-json").click();
  await page.locator("#voice-history-settings").getByText(/已导出 1 条对话记录（当前搜索结果），文件名 moss-chat-log-20261205-090000\.json/).waitFor();
  assert.equal(chatLogExportRequests[1].format, "json");
  assert.equal(chatLogExportRequests[1].query, "椴木", "导出的是当前搜索结果");
  assert.equal(exportedFiles.length, 0);
  // 在“另存为”框里取消：不提示已导出
  state.mockExportCancel = true;
  await page.locator("#voice-chat-log-export-json").click();
  await page.waitForFunction(() => !document.querySelector("#voice-chat-log-export-json")?.disabled);
  assert.equal(chatLogExportRequests.length, 3);
  assert.equal(await page.locator("#voice-history-settings").getByText(/已导出 1 条对话记录（当前搜索结果），文件名/).count(), 0, "取消后不再显示已导出");
  state.mockExportCancel = false;
  await historyList();
  await page.locator("#voice-chat-log-search").fill("");
  await page.clock.fastForward(260);
  await page.locator("#voice-live-debug [data-chat-trace-card]").first().waitFor();
  // 清空：二次确认写明条数与“不删过程记录与录音”，默认焦点在取消
  await historySettings();
  await openExports();
  await page.locator("#voice-debug-trace-clear").click();
  await appDialog.getByText(/将删除本机全部 1 条对话记录，不能恢复/).waitFor();
  await appDialog.getByText(/不会删除过程记录与录音/).waitFor();
  await page.waitForFunction(() => document.activeElement?.textContent?.trim() === "取消", null, { timeout: 3000 });
  assert.equal(await appDialog.getByRole("button", { name: "清空 1 条记录" }).count(), 1, "按钮写明具体动作与数量");
  await appDialog.locator('[data-dialog-action="cancel"]').click();
  assert.equal(calls.some((c) => c.command === "voice_local_save" && c.args?.settings?.clear_debug_traces), false, "取消不清空");
  // 低磁盘提示与单独清空过程记录与录音
  state.builtin.process_trace_low_disk = true;
  state.mockTraceBytes = 3 * 1024 * 1024;
  await page.locator("#voice-process-trace-switch").click();
  await page.locator("#voice-process-trace-switch").click();
  await page.locator("#voice-trace-low-disk").getByText("磁盘剩余不足 5 GB，已暂停保存录音").waitFor();
  await page.locator("#voice-trace-clear").click();
  await appDialog.getByText(/将删除 2 天的过程记录与录音（约 3\.0 MB）.*对话文字记录不受影响/s).waitFor();
  await appDialog.getByRole("button", { name: "清空过程记录与录音" }).click();
  await page.locator("#voice-history-settings").getByText(/已清空过程记录与录音/).waitFor();
  assert.ok(calls.some((c) => c.args?.input?.action === "chat_log_clear_process_trace"));
  assert.equal(await page.locator("#voice-trace-clear").count(), 0, "清空后按钮消失");
  state.builtin.process_trace_low_disk = false;
  await page.locator("#voice-debug-trace-switch").click();
  assert.equal(state.builtin.debug_enabled, false, "关闭开关暂停记录新对话");
  assert.equal(state.builtin.debug_traces.length, 1, "关闭开关不误删已落盘历史记录");
  // n158 / n173：本应出声（audio_expected === true）但 0 帧播出（spoken 为空）时标出「实际播报：未播出声音」；
  // 静音待机（audio_expected: false）与缺该字段的旧记录不误标
  state.builtin.debug_traces = [
    {
      ...state.builtin.debug_traces[0],
      spoken: "",
      outcome: "tts_failed",
      audio_expected: true,
    },
    {
      id: 2,
      at_ms: 1_790_000_090_000,
      date: "2026-11-29",
      has_audio: false,
      device_id: "aa:bb:cc:11:22:33",
      session_id: "s-silent",
      turn: 1,
      at: 1_790_000_090,
      raw_asr: "待机文字测试",
      corrected_asr: "待机文字测试",
      tools: [],
      reply: "好的，已记录。",
      spoken: "",
      outcome: "done",
      simulated: true,
      audio_expected: false,
    },
    {
      id: 3,
      at_ms: 1_788_000_000_000,
      date: "2026-11-10",
      has_audio: false,
      device_id: "aa:bb:cc:11:22:33",
      session_id: "s-legacy",
      turn: 1,
      at: 1_788_000_000,
      raw_asr: "旧问题",
      corrected_asr: "旧问题",
      tools: [],
      reply: "旧记录未存 spoken",
      spoken: "",
      outcome: "done",
    },
  ];
  await page.locator("#voice-debug-trace-switch").click();
  await historyList();
  await page.locator("#voice-live-debug").getByText("合成失败未出声").waitFor();
  await page.locator("#voice-live-debug [data-unspoken-warning]").getByText("未播出声音").waitFor();
  assert.equal(await page.locator("#voice-live-debug [data-unspoken-warning]").count(), 1, "仅本应出声轮次标出未播出声音，静音待机与旧记录不误标");
  // n174：事件记录与对话记录超过 30 条时默认先渲染 30 条，按需展开 50 条或全部
  const savedEvents = structuredClone(state.builtin.events);
  const savedTraces = structuredClone(state.builtin.debug_traces);
  state.builtin.events = Array.from({ length: 95 }, (_, idx) => ({
    at: 1_790_001_000 - idx,
    level: "info",
    source: "xiaozhi",
    category: "session",
    message: `分页测试事件 #${idx + 1}`,
  }));
  state.builtin.debug_traces = Array.from({ length: 95 }, (_, idx) => ({
    id: 1000 + idx,
    at_ms: (1_790_001_000 - idx) * 1000,
    date: "2026-11-30",
    has_audio: false,
    device_id: "aa:bb:cc:11:22:33",
    session_id: `s-page-${idx + 1}`,
    turn: 1,
    at: 1_790_001_000 - idx,
    raw_asr: `分页测试对话 #${idx + 1}`,
    corrected_asr: `分页测试对话 #${idx + 1}`,
    tools: [],
    reply: "收到。",
    spoken: "收到。",
    outcome: "done",
    audio_expected: true,
  }));
  await historySettings();
  await page.locator("#voice-debug-trace-switch").click();
  await page.locator("#voice-debug-trace-switch").click();
  await visit("events", "最近发生了什么");
  await page.locator("#voice-events-show-more").waitFor();
  assert.equal(await eventsCard.locator(".m-voice-event").count(), 30, "事件超过 30 条时首屏先渲染 30 条");
  await page.locator("#voice-events-show-more").click();
  assert.equal(await eventsCard.locator(".m-voice-event").count(), 80, "点再显示每次多展开 50 条事件");
  await page.locator("#voice-events-show-more").click();
  assert.equal(await eventsCard.locator(".m-voice-event").count(), 95, "继续展开可查看全部事件");
  assert.equal(await page.locator("#voice-events-show-more").count(), 0, "全部展开后隐藏加载更多栏");
  await visit("chat", "记忆和隐私", "查看对话记录");
  // 整批换数据（测试专用）：用一次搜索与清空让列表从后端第一页重新读取
  await page.locator("#voice-chat-log-search").fill("分页测试");
  await page.clock.fastForward(260);
  await page.locator("#voice-live-debug").getByText("找到 30+ 条").waitFor();
  await page.locator("#voice-chat-log-search").fill("");
  await page.clock.fastForward(260);
  await page.locator("#voice-live-debug").getByText(/找到 \d+\+? 条/).waitFor({ state: "detached" });
  await page.waitForFunction(() => document.querySelectorAll("#voice-live-debug [data-chat-trace-card]").length === 30, null, { timeout: 5000 });
  assert.equal(await page.locator("#voice-live-debug [data-chat-trace-card]").count(), 30, "对话记录超过 30 条时首屏先渲染 30 条");
  await page.locator("#voice-traces-show-more").click();
  await page.waitForFunction((n) => document.querySelectorAll("#voice-live-debug [data-chat-trace-card]").length === n, 80, { timeout: 5000 });
  await page.locator("#voice-traces-show-more").click();
  await page.waitForFunction((n) => document.querySelectorAll("#voice-live-debug [data-chat-trace-card]").length === n, 95, { timeout: 5000 });
  state.builtin.events = savedEvents;
  state.builtin.debug_traces = savedTraces;
  await historySettings(); await page.locator("#voice-debug-trace-switch").click();
  await page.locator("#voice-debug-trace-switch").click();

  await visit("help", "没反应");
  assert.ok(await page.locator("#voice-builtin-card").isVisible());
  assert.equal(await surface.locator("#voice-debug-inject-switch, #voice-builtin-devices, #voice-live-debug").count(), 0);
  await visit("adv", "高级");
  const mqttGroup = surface;
  assert.equal(await mqttGroup.locator("#voice-builtin-ws-port").count(), 1, "展开后可见设备连接端口");
  const mqttSwitch = page.locator("#voice-builtin-mqtt-enabled");
  await mqttSwitch.waitFor();
  assert.equal(await mqttSwitch.isChecked(), false, "常连模式默认关");
  assert.equal(await page.locator("#voice-builtin-mqtt-port").count(), 0);
  await mqttSwitch.click();
  assert.ok(await page.locator("#voice-builtin-udp-port").isVisible());
  await page.locator("#voice-settings-save-builtinMqtt").click();
  await mqttGroup.getByText(/小智要再重启一次/).waitFor();
  assert.deepEqual(last("voice_save_settings").args.settings, { builtin_mqtt_enabled: true, builtin_mqtt_port: 1883, builtin_udp_port: 8888 });
  await visit("help", "没反应");
  // 服务页“USB 一键配网写地址”无弹窗跳转：自动切到“设备”标签、展开 USB 折叠栏、完成读取与内联两步确认写入
  assert.equal(await page.locator("#voice-devices-usb-provision").count(), 0, "已连接设备内不再重复放 USB 配网按钮");
  await page.locator("#voice-builtin-usb-provision").click();
  await page.locator("#xiaozhi-usb-card").waitFor();
  assert.equal(await page.locator('[role="dialog"], [role="alertdialog"], .modal-backdrop').count(), 0, "USB 配网卡片无模态弹窗");
  const usbTheme = await page.evaluate(() => {
    const card = document.querySelector("#xiaozhi-usb-card");
    const step1 = card?.querySelector('[data-usb-step-panel="board"]');
    const body = card?.parentElement;
    const bs = body ? getComputedStyle(body) : null;
    const innerW = body && bs ? body.clientWidth - parseFloat(bs.paddingLeft) - parseFloat(bs.paddingRight) : 0;
    return { step1Bg: step1 ? getComputedStyle(step1).backgroundColor : "", cardW: card ? Math.round(card.getBoundingClientRect().width) : 0, innerW: Math.round(innerW) };
  });
  assert.ok(usbTheme.step1Bg);
  assert.equal(await page.locator("#xiaozhi-usb-card").evaluate(el => el.scrollWidth <= el.clientWidth + 1), true);
  assert.ok(Math.abs(usbTheme.cardW - usbTheme.innerW) <= 4, `USB 配网卡片铺满分组宽度与上方卡片对齐 (${usbTheme.cardW} vs ${usbTheme.innerW})`);
  const waitUsbStep = (n) => page.locator(`#xiaozhi-usb-card[data-usb-step="${n}"]`).waitFor();
  await page.waitForFunction(() => document.querySelector("#xiaozhi-usb-port-select")?.value === "/dev/cu.usbmodem14201");
  await page.locator("#xiaozhi-usb-inspect").click();
  await waitUsbStep(1);
  await page.locator('#xiaozhi-usb-card [data-usb-board-chip]').getByText("esp32s3").waitFor();
  await page.locator("#xiaozhi-usb-card").getByText("HomeNet").waitFor();
  await page.locator("#xiaozhi-usb-next-write").click();
  await waitUsbStep(2);
  const staleOta = page.locator("#xiaozhi-ota-stale");
  await staleOta.getByText("http://192.0.2.99:8003/xiaozhi/ota/").waitFor();
  assert.equal(await page.locator('#xiaozhi-usb-card [data-usb-ota-preview] code').innerText(), "http://192.0.2.99:8003/xiaozhi/ota/", "默认保留板子原来的地址");
  await staleOta.getByRole("button", { name: "换成 MOSS 当前地址" }).click();
  await staleOta.waitFor({ state: "detached" });
  assert.equal(await page.locator('#xiaozhi-usb-card [data-usb-ota-preview] code').innerText(), state.builtin.ota_url);
  if (process.env.VOICE_QA_DIR) {
    await page.locator("#xiaozhi-usb-card").scrollIntoViewIfNeeded();
    await page.screenshot({ path: path.join(process.env.VOICE_QA_DIR, "voice-usb-inline-inspected.png") });
  }
  await page.locator("#xiaozhi-usb-step-1").click();
  await waitUsbStep(1);
  await page.getByRole("button", { name: "删除 HomeNet" }).click();
  await page.locator("#xiaozhi-usb-card").getByRole("button", { name: "恢复读取前顺序" }).waitFor();
  await page.locator("#xiaozhi-usb-port-select").selectOption("/dev/cu.usbserial-ALT2");
  await waitUsbStep(0);
  assert.equal(await page.locator('#xiaozhi-usb-card [data-usb-board-chip]').count(), 0, "切换串口后清空旧板子芯片信息");
  assert.equal(await page.locator('#xiaozhi-usb-card [data-usb-saved-item]').count(), 0, "切换串口后清空旧板子已存 Wi-Fi 列表");
  assert.equal(await page.locator("#xiaozhi-usb-card").getByRole("button", { name: "恢复读取前顺序" }).count(), 0, "切换串口后不再显示“恢复读取前顺序”死按钮");
  await page.locator("#xiaozhi-usb-port-select").selectOption("/dev/cu.usbmodem14201");
  await page.locator("#xiaozhi-usb-inspect").click();
  await waitUsbStep(1);
  await page.locator('#xiaozhi-usb-card [data-usb-board-chip]').getByText("esp32s3").waitFor();
  await page.locator("#xiaozhi-usb-next-write").click();
  await waitUsbStep(2);
  assert.equal(await page.locator("#xiaozhi-ota-stale").count(), 0, "板子里存的就是 MOSS 当前地址时不提醒");
  await page.locator("#xiaozhi-wifi-pass").fill("old-pass");
  await page.locator("#xiaozhi-usb-step-1").click();
  await waitUsbStep(1);
  const clientOs = await page.evaluate(() => (/Mac/i.test(navigator.userAgentData?.platform || navigator.platform || "") ? "macos" : /Win/i.test(navigator.userAgentData?.platform || navigator.platform || "") ? "windows" : "other"));
  await page.locator("#xiaozhi-wifi-use-current").click();
  if (clientOs === "macos" || clientOs === "windows") {
    const permDialog = page.locator('[data-testid="app-dialog"]');
    await permDialog.getByText("需要定位权限才能读取 Wi-Fi 名称").waitFor();
    await permDialog.getByText(/MOSS 不读取、不保存位置/).waitFor();
    await permDialog.getByRole("button", { name: "手动输入" }).click();
    await permDialog.waitFor({ state: "detached" });
    await page.waitForFunction(() => document.activeElement?.id === "xiaozhi-wifi-ssid");
    await page.locator("#xiaozhi-wifi-notice").getByText(/已改为手动输入/).waitFor();
    assert.deepEqual(state.wifiSettingsOpened, [], "选手动输入不打开系统设置");
    await page.locator("#xiaozhi-wifi-open-settings").click();
    await page.locator("#xiaozhi-wifi-notice").getByText(/已打开系统设置.*切回 MOSS，会自动重新检查/).waitFor();
    assert.deepEqual(state.wifiSettingsOpened, ["location"], "后来改主意可以从提示里去系统设置打开定位权限页");
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  } else {
    await page.waitForFunction(() => document.activeElement?.id === "xiaozhi-wifi-ssid");
    state.wifiPermission = "granted";
    await page.locator("#xiaozhi-wifi-recheck").click();
  }
  await page.locator("#xiaozhi-wifi-notice").getByText(/已填入电脑当前连接的“OfficeNet”.*这块板子（esp32s3）只支持 2\.4 GHz/).waitFor();
  assert.equal(await page.locator("#xiaozhi-wifi-ssid").inputValue(), "OfficeNet");
  await page.locator("#xiaozhi-wifi-scan").click();
  const scanList = page.locator("#xiaozhi-wifi-scan-list");
  await scanList.waitFor();
  assert.deepEqual(await scanList.locator("[data-usb-scan-ssid]").allInnerTexts(), ["CafeFree", "StudioNet", "StrictWpa3"], "只列板子能连的网络，按 2.4G 信号排序");
  await scanList.locator("#xiaozhi-wifi-scan-filter").getByText("按板子 esp32s3 只显示 2.4 GHz，已隐藏 1 个板子连不上的网络").waitFor();
  const wpa3Row = scanList.getByRole("button", { name: /StrictWpa3/ });
  await wpa3Row.getByText("仅 WPA3").waitFor();
  await wpa3Row.click();
  await page.locator("#xiaozhi-wifi-notice").getByText(/仅 WPA3.*WPA2/).waitFor();
  const studio = scanList.getByRole("button", { name: /StudioNet/ });
  assert.equal(await studio.getByText("5 GHz").count(), 0, "2.4G 芯片不显示 5 GHz 标签");
  await studio.getByText("信号 35%").waitFor();
  await studio.click();
  assert.equal(await page.locator("#xiaozhi-wifi-ssid").inputValue(), "StudioNet");
  await page.locator("#xiaozhi-wifi-notice").getByText(/已选“StudioNet”，请填写它的密码/).waitFor();
  await scanList.locator("#xiaozhi-wifi-rescan").click();
  await page.waitForFunction(() => document.querySelector("#xiaozhi-wifi-rescan")?.textContent.includes("重新扫描"));
  assert.equal(await scanList.locator("[data-usb-scan-item]").count(), 3);
  assert.equal(calls.filter((c) => c.command === "voice_usb_provision" && c.args?.input?.action === "wifi_scan").length, 2, "重新扫描再查询一次");
  assert.equal(calls.filter((c) => c.command === "voice_usb_provision" && String(c.args?.input?.action).startsWith("wifi_")).length, 4, "每次点击 / 切回重查各只查询一次本机 Wi-Fi");
  await page.locator("#xiaozhi-usb-next-write").click();
  await waitUsbStep(2);
  assert.equal(await page.locator("#xiaozhi-wifi-pass").inputValue(), "", "换了网络名就清掉之前填的密码");
  await page.locator("#xiaozhi-tab-advanced-toggle").click();
  await page.locator("#xiaozhi-ota-quick-fills").getByRole("button", { name: "填入 192.0.2.10（首选）" }).waitFor();
  await page.locator("#xiaozhi-ota-quick-fills").getByRole("button", { name: "填入 192.0.2.20" }).click();
  assert.equal(await page.locator("#xiaozhi-ota-url").inputValue(), "http://192.0.2.20:8003/xiaozhi/ota/");
  await page.locator("#xiaozhi-ota-quick-fills").getByRole("button", { name: "填入 192.0.2.10（首选）" }).click();
  await page.locator("#xiaozhi-wifi-pass").fill("pass-1234");
  const writeCountBefore = calls.filter((c) => c.command === "voice_usb_provision" && c.args?.input?.action === "write").length;
  await page.locator("#xiaozhi-usb-write-wifi").click();
  await page.locator("#xiaozhi-usb-confirm-box").waitFor();
  assert.equal(await page.locator('[role="dialog"], [role="alertdialog"], .modal-backdrop').count(), 0, "写入确认走卡片内联确认条，不弹框");
  assert.equal(calls.filter((c) => c.command === "voice_usb_provision" && c.args?.input?.action === "write").length, writeCountBefore, "展开内联确认前未直接写 Flash");
  await page.locator("#xiaozhi-usb-cancel-write").click();
  assert.equal(await page.locator("#xiaozhi-usb-confirm-box").count(), 0, "点击内联取消按钮可撤回待确认状态");
  await page.locator("#xiaozhi-usb-write-wifi").click();
  await page.locator("#xiaozhi-usb-confirm-box").waitFor();
  await page.locator("#xiaozhi-wifi-pass").fill("pass-12345");
  assert.equal(await page.locator("#xiaozhi-usb-confirm-box").count(), 0, "修改表单字段自动撤销待确认状态");
  await page.locator("#xiaozhi-usb-step-1").click();
  await page.locator("#xiaozhi-wifi-ssid").fill("StudioNet5G");
  await page.locator("#xiaozhi-usb-next-write").click();
  await page.locator("#xiaozhi-wifi-pass").fill("pass-1234");
  await page.locator("#xiaozhi-usb-write-wifi").click();
  await page.locator("#xiaozhi-usb-confirm-write").click();
  await waitUsbStep(3);
  await page.locator('#xiaozhi-usb-card [role="status"]').getByText(/已写入 NVS 并回读校验无误，小智板子正在重启/).waitFor();
  await page.locator("#xiaozhi-usb-service-stopped").waitFor();
  await page.locator("#xiaozhi-usb-checkin[data-phase=service_stopped]").waitFor();
  await page.locator("#xiaozhi-usb-start-service").click();
  await page.locator("#xiaozhi-usb-service-stopped").waitFor({ state: "detached" });
  await page.locator("#xiaozhi-usb-checkin[data-phase=waiting]").waitFor();
  await back();
  await page.getByTestId("app-dialog").getByText(/正在等这台小智报到/).waitFor();
  await page.getByTestId("app-dialog").locator('[data-dialog-action="confirm"]').click();
  await onPage("usb");
  state.builtin.sessions.push({ session_id: "s-usb-new", device_id: "dc:da:0c:11:22:33", ip: "192.0.2.88", protocol_version: 1, connected_at: 1_790_000_200, state: "idle" });
  await page.clock.fastForward(4_100);
  await page.locator("#xiaozhi-usb-checkin[data-phase=online]").waitFor({ timeout: 6000 });
  state.builtin.sessions = state.builtin.sessions.filter((s) => s.session_id !== "s-usb-new");
  state.builtin.running = false;
  const writeArgs = last("voice_usb_provision").args.input;
  assert.deepEqual([writeArgs.action, writeArgs.confirmed, writeArgs.expected_mac, writeArgs.patch.new_wifi.ssid], ["write", true, "dc:da:0c:11:22:33", "StudioNet5G"]);
  assert.equal(await page.locator('[role="dialog"], [role="alertdialog"], .modal-backdrop').count(), 0, "整个 USB 配网写入过程零弹窗");
  await page.locator("#xiaozhi-usb-step-1").click();
  await waitUsbStep(1);
  await page.locator("#xiaozhi-wifi-use-last").click();
  assert.equal(await page.locator("#xiaozhi-wifi-ssid").inputValue(), "StudioNet5G");
  await page.locator("#xiaozhi-usb-next-write").click();
  assert.equal(await page.locator("#xiaozhi-wifi-pass").inputValue(), "pass-1234", "复用上次成功写入的 Wi-Fi 与密码");
  await page.locator("#xiaozhi-usb-step-1").click();
  await page.locator("#xiaozhi-wifi-ssid").fill("");
  await page.locator("#xiaozhi-wifi-clear-last").click();
  assert.equal(await page.locator("#xiaozhi-wifi-use-last").count(), 0, "清除记忆后不再显示复用按钮");

  await back();
  await confirmDialog("放弃并离开");
  await onPage("start");
  state.builtin.local.settings.auto_allow_devices = false;
  await pollOnce();
  await visit("hw", "小智硬件");
  const askFirst = page.locator("#voice-ask-before-allow");
  assert.equal(await askFirst.isChecked(), true);
  const writesBefore = calls.filter(c => c.command === "voice_local_save").length;
  await askFirst.click();
  await cancel();
  assert.equal(calls.filter(c => c.command === "voice_local_save").length, writesBefore);
  await askFirst.click();
  await confirmDialog("开启自动允许");
  await page.locator('#voice-ask-before-allow[aria-checked=false]').waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { auto_allow_devices: true });
  const registered = state.builtin.devices;
  state.builtin.devices = [...registered, ...Array.from({ length: 64 }, (_, i) => ({
    device_id: `conflict-${i}`, client_id: "first", status: "revoked", identity_conflict: true,
  }))];
  await pollOnce();
  const paused = surface.getByText(/身份冲突记录已满，自动允许已暂停/);
  await paused.waitFor();
  await surface.getByText(/同一编号有两台设备在争用/).first().waitFor();
  state.builtin.devices = registered;
  await pollOnce();
  await paused.waitFor({ state: "detached" });
  await askFirst.click();
  await page.locator('#voice-ask-before-allow[aria-checked=true]').waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { auto_allow_devices: false });
  const openDevice = () => visit("hw/one", "小智硬件", "立创实战派小智");
  await openDevice();
  await row("撤销允许").click();
  await cancel();
  await row("移除设备").click();
  await cancel();
  assert.equal(calls.filter(c => ["voice_device_set_status", "voice_device_remove"].includes(c.command)).length, 0);
  const original = state.builtin.devices[0];
  state.builtin.devices[0] = { ...original, status: "revoked", identity_conflict: true, client_id: "reviewed" };
  await pollOnce();
  await row("重新允许").waitFor();
  assert.equal(await row("重新允许").isDisabled(), true);
  assert.equal(await row("移除设备").isEnabled(), true);
  await surface.getByText(/同一编号有两台设备在争用/).first().waitFor();
  state.builtin.devices[0].identity_conflict = false;
  await pollOnce();
  await row("重新允许").click();
  await page.getByTestId("app-dialog").waitFor();
  state.builtin.devices[0].client_id = "replacement";
  await pollOnce();
  await confirmDialog("允许");
  await waitUntil(() => calls.some(c => c.command === "voice_device_set_status"));
  assert.equal(last("voice_device_set_status").args.expectedClientId, "reviewed");
  state.builtin.devices[0] = original;
  await pollOnce();
  await row("撤销允许").waitFor();
  const ctrlBox = surface;
  await row("硬件与协议详情").click();
  await ctrlBox.getByText("320×240 彩屏").waitFor();
  await ctrlBox.getByRole("button", { name: "静音" }).click();
  await ctrlBox.getByText(/已静音/).waitFor();
  assert.deepEqual(last("voice_device_request").args, { deviceId: "aa:bb:cc:11:22:33", request: "set_volume", value: { volume: 0 } });
  await ctrlBox.getByLabel("设备音量").focus();
  await page.keyboard.press("ArrowRight");
  await ctrlBox.getByText("设备音量已设为 5%", { exact: true }).waitFor();
  assert.deepEqual(last("voice_device_request").args, { deviceId: "aa:bb:cc:11:22:33", request: "set_volume", value: { volume: 5 } }, "扬声器音量在快捷控制里调，仍走 set_volume");
  assert.equal(await page.locator('[id^="voice-volume-"]').count(), 0, "n69：不再另有一份“MOSS 说话音量”滑块");
  await ctrlBox.getByRole("switch", { name: "长按说话" }).click();
  await ctrlBox.getByText(/长按说话/).first().waitFor();
  assert.deepEqual(last("voice_device_request").args, { deviceId: "aa:bb:cc:11:22:33", request: "set_talk_mode", value: { mode: "press_to_talk" } });
  await ctrlBox.getByRole("button", { name: /把雕刻预览推到小智/ }).click();
  await ctrlBox.getByText(/已将.*预览.*推送到小智/).waitFor();
  assert.deepEqual(last("voice_device_request").args, { deviceId: "aa:bb:cc:11:22:33", request: "push_preview" });
  // n247：整体测试标记到期或刷新失败后，设备行立刻改说待确认，绝不再说「已锁定」；结束按钮仍在
  {
    const deviceId = "aa:bb:cc:11:22:33";
    const badge = page.locator(`[id="voice-device-bench-badge-${deviceId}"]`);
    const plainSessions = state.builtin.sessions;
    const readBuiltin = handlers.voice_builtin_status;
    const benchEnd = Math.floor((await page.evaluate(() => Date.now())) / 1000) + 60;
    state.builtin.sessions = plainSessions.map((s) => (s.device_id === deviceId ? { ...s, bench_window: { active: true, max_minutes: 30, expires_at: benchEnd } } : s));
    await pollOnce();
    await badge.filter({ hasText: LOCKED }).waitFor();
    handlers.voice_builtin_status = () => { throw new Error("模拟刷新失败"); };
    await pollOnce();
    await badge.filter({ hasText: "测试状态待确认（物理动作可能已恢复）" }).waitFor();
    assert.doesNotMatch(await badge.innerText(), /已锁定/, "刷新失败时不再宣称锁定");
    assert.ok(await page.locator(`[id="voice-device-bench-stop-${deviceId}"]`).isVisible(), "待确认时仍可手动结束测试");
    handlers.voice_builtin_status = readBuiltin;
    await pollOnce();
    await badge.filter({ hasText: LOCKED }).waitFor();
    const held = [];
    handlers.voice_builtin_status = () => new Promise((resolve) => held.push(resolve));
    await pollOnce();
    await page.clock.fastForward(60_000);
    await badge.filter({ hasText: "测试状态待确认（物理动作可能已恢复）" }).waitFor();
    assert.doesNotMatch(await badge.innerText(), /已锁定/, "到期后不再宣称锁定");
    state.builtin.sessions = plainSessions;
    handlers.voice_builtin_status = readBuiltin;
    for (const resolve of held) resolve(readBuiltin());
    await badge.waitFor({ state: "detached" });
    await assertStopDropsStalePoll({
      deviceId,
      stopButton: page.locator(`[id="voice-device-bench-stop-${deviceId}"]`),
      locked: badge,
    });
  }

  await visit("face", "小智硬件", "屏幕画风");
  const botCard = surface;
  await botCard.locator("[data-pose] img").first().waitFor();
  assert.equal(await botCard.locator("img").count(), 12, "展示 12 个全屏场景的缩小动图");
  await botCard.locator("#voice-push-bot-engrave").getByText("雕刻", { exact: true }).waitFor();
  assert.match(await botCard.locator('[data-pose="engrave"] img').getAttribute("src"), /#engrave-moss$/);
  await page.locator("#voice-card-style-goggle_bot").click();
  await botCard.getByText("戴护目镜雕刻").waitFor();
  assert.match(await botCard.locator('[data-pose="engrave"] img').getAttribute("src"), /#engrave-bot$/);
  await page.locator("#voice-bot-showcase-notice").getByText(/可爱像素小机器人/).waitFor();
  assert.deepEqual(last("voice_local_save").args, { settings: { screen_card_style: "goggle_bot" } });
  await page.locator("#voice-push-bot-engrave").click();
  await page.locator("#voice-bot-showcase-notice").getByText(/戴护目镜雕刻/).waitFor();
  assert.deepEqual(last("voice_device_request").args, { deviceId: "aa:bb:cc:11:22:33", request: "push_bot_pose", value: { pose: "engrave", style: "goggle_bot" } });
  await page.locator("#voice-card-style-moss_hud").click();
  await botCard.locator("#voice-push-bot-engrave").getByText("雕刻", { exact: true }).waitFor();
  assert.deepEqual(last("voice_device_request").args, { deviceId: "aa:bb:cc:11:22:33", request: "push_bot_pose", value: { pose: "engrave", style: "moss_hud" } });
  // 2026-11-09 自动保持全屏画风：默认关，开启时确认一次；没开常连模式时提示一起打开
  const autoKeep = botCard.locator("#voice-screen-pack-auto-keep");
  assert.equal(await autoKeep.isChecked(), false, "默认关");
  await autoKeep.click();
  await confirmDialog("开启并允许自动推送");
  await page.waitForFunction(() => document.querySelector("#voice-screen-pack-auto-keep")?.getAttribute("aria-checked") === "true");
  assert.deepEqual(last("voice_local_save").args, { settings: { screen_pack_auto_keep: true } });
  await botCard.getByText(/常连模式/).waitFor();
  await autoKeep.click();
  await page.waitForFunction(() => document.querySelector("#voice-screen-pack-auto-keep")?.getAttribute("aria-checked") === "false");
  assert.deepEqual(last("voice_local_save").args, { settings: { screen_pack_auto_keep: false } }, "关闭不用确认");
  assert.equal(await botCard.locator("#voice-screen-full-font-tip").count(), 0, "n111：补字库自动加载，副屏预览也不再提示");
  assert.equal(await page.locator("#voice-screen-preview-sync").count(), 0, "雕刻同步固定开启，不再给开关");
  // 全屏画风：开关与逐台一键刷入都在副屏预览（原在唤醒词卡）；没刷的彩屏小智可一键刷入（仍逐台确认），已刷的不显示按钮
  const packBox = surface;
  assert.equal(await packBox.locator("#voice-screen-pack-with-wake").isChecked(), true, "推唤醒词时同时刷入全屏画风默认开");
  const packRows = packBox.locator("[data-pack-device]");
  assert.equal(await packRows.count(), 4, "列出报了彩屏分辨率的在线设备");
  await packRows.nth(0).getByText(/还没刷全屏画风/).waitFor();
  await packRows.nth(1).getByText(/已刷全屏画风，上电就是全屏画面/).waitFor();
  assert.equal(await packBox.locator('[data-quick-pack="aa:bb:cc:44:55:66"]').count(), 0, "已刷的不再显示一键刷入");
  await packRows.nth(2).getByText(/重刷后开机待命画面才会换/).waitFor();
  assert.equal((await packBox.locator('[data-quick-pack="aa:bb:cc:77:88:99"]').innerText()).trim(), "一键重刷全屏画风", "换了画风要重刷");
  await packRows.nth(3).getByText(/底包或字库与设备当前不一致/).waitFor();
  assert.equal((await packBox.locator('[data-quick-pack="aa:bb:cc:aa:bb:cc"]').innerText()).trim(), "一键更新画风字库", "底包或字库指纹变化可一键更新");
  await packBox.locator('[data-quick-pack="aa:bb:cc:11:22:33"]').click();
  await confirmDialog("确认推送这一台");
  assert.deepEqual(last("voice_wakeword_manage").args.input, { action: "push", device_id: "aa:bb:cc:11:22:33", target: "default", confirmed: true, screen_pack: true }, "没推过自定义唤醒词时沿用“你好小智”");
  await packRows.nth(0).getByText(/已推送，等设备下载全屏画风/).waitFor();
  assert.equal(await packBox.locator('[data-quick-pack="aa:bb:cc:11:22:33"]').count(), 0, "等下载时不重复推送");
  await shot("voice-devices");

  await visit("wake", "唤醒词");
  const wakeGroup = surface;
  await wakeGroup.locator("#voice-wakeword-advanced").waitFor();
  assert.equal(await row("自己写一个与灵敏度").getAttribute("aria-expanded"), "false");
  await row("屏幕画风").getByText("同时刷入").waitFor();
  await row("自己写一个与灵敏度").click();
  assert.equal(await wakeGroup.locator("#voice-wakeword-text").inputValue(), "你好小智", "唤醒词卡在主窗口就地读取当前唤醒词");
  // 2026-11-23 改显示文字拼音自动跟随；手动改过不覆盖，可按文字重新生成
  const wakeText = wakeGroup.locator("#voice-wakeword-text");
  const wakeCommand = wakeGroup.locator("#voice-wakeword-command");
  // 输入框会先于拼音词库出现。先验证能从原文字重新生成，再测试自动跟随。
  assert.equal(await wakeCommand.inputValue(), "ni hao xiao zhi");
  await wakeCommand.clear();
  await wakeGroup.locator("#voice-wakeword-regenerate").click();
  assert.equal(await wakeCommand.inputValue(), "ni hao xiao zhi");
  await wakeText.fill("你好小乐");
  await page.waitForFunction(() => document.querySelector("#voice-wakeword-command")?.value === "ni hao xiao le");
  assert.equal(await wakeGroup.locator("#voice-wakeword-regenerate").count(), 0, "自动生成时不显示重新生成");
  await wakeCommand.fill("ni hao xiao yue");
  await wakeText.fill("你好小乐乐");
  assert.equal(await wakeCommand.inputValue(), "ni hao xiao yue", "手动改过的拼音不被覆盖");
  await wakeGroup.locator("#voice-wakeword-regenerate").click();
  assert.equal(await wakeCommand.inputValue(), "ni hao xiao le le");
  assert.equal((await wakeGroup.locator("#voice-wakeword-apply").innerText()).trim(), "保存并推送到小智");
  // n213 ⑤：「推送到小智」先保存，再对每台在线设备逐台确认；每台各问一次，取消只跳过这一台。
  // n161：带摄像头的设备推自定义唤醒词，确认框先说清内存代价
  const wakeCallsBefore = calls.filter((c) => c.command === "voice_wakeword_manage").length;
  await wakeGroup.locator("#voice-wakeword-apply").click();
  const camDialog = page.getByRole("alertdialog").filter({ hasText: "这台带摄像头" });
  await camDialog.getByText(/多占约 2\.5 MB 内存，可能拍不了照/).waitFor();
  assert.deepEqual(calls.filter((c) => c.command === "voice_wakeword_manage").slice(wakeCallsBefore).map((c) => c.args.input.action), ["save"], "先保存，确认前不推送");
  assert.deepEqual(last("voice_wakeword_manage").args.input, { action: "save", text: "你好小乐乐", command: "ni hao xiao le le", threshold: 0.2 });
  await camDialog.locator('[data-dialog-action="cancel"]').click();
  await camDialog.waitFor({ state: "detached" });
  // 第 2 台（书房小智）确认，第 3、4 台取消；每台一个独立确认框
  const answerPush = async (deviceName, confirm) => {
    const dialog = page.getByRole("alertdialog").filter({ hasText: deviceName }).filter({ has: page.getByRole("button", { name: "确认推送这一台", exact: true }) });
    await dialog.waitFor();
    const id = await dialog.getAttribute("aria-labelledby");
    await dialog.locator(confirm ? '[data-dialog-action="confirm"]' : '[data-dialog-action="cancel"]').click();
    await page.locator(`[aria-labelledby="${id}"]`).waitFor({ state: "detached" });
  };
  await answerPush("书房小智", true);
  await answerPush("客厅小智", false);
  await answerPush("工作台小智", false);
  await wakeGroup.getByText(/没确认，已跳过/).waitFor();
  const wakePushes = calls.filter((c) => c.command === "voice_wakeword_manage").slice(wakeCallsBefore).map((c) => c.args.input).filter((i) => i.action === "push");
  assert.deepEqual(wakePushes, [{ action: "push", device_id: "aa:bb:cc:44:55:66", target: "custom", confirmed: true, screen_pack: true }], "只有逐台确认过的那一台被推送，取消的不推");

  await row("屏幕画风").click();
  await page.locator("#voice-screen-pack-with-wake").click();
  await visit("wake", "唤醒词");
  await row("屏幕画风").getByText("不刷入").waitFor();
  await row("屏幕画风").click();
  await page.locator("#voice-screen-pack-with-wake").click();
  await openDevice();
  await row("唤醒词").click();
  await onPage("wake");
  const rowWakeBtn = page.locator("#voice-wakeword-apply");
  assert.equal(await row("自己写一个与灵敏度").getAttribute("aria-expanded"), "true");
  await wakeText.fill("你好小乐乐乐");
  await back();
  await cancel();
  assert.equal(await wakeText.inputValue(), "你好小乐乐乐");
  await wakeText.fill("你好小乐乐");
  await wakeCommand.fill("ni hao xiao le le");
  const rowPushCount = calls.filter((c) => c.command === "voice_wakeword_manage").length;
  assert.equal(await rowWakeBtn.isDisabled(), false, "改回已保存的内容后恢复");
  await rowWakeBtn.click();
  const rowCamDialog = page.getByRole("alertdialog").filter({ hasText: "这台带摄像头" });
  await rowCamDialog.getByText(/多占约 2\.5 MB 内存，可能拍不了照/).waitFor();
  await rowCamDialog.locator('[data-dialog-action="cancel"]').click();
  await rowCamDialog.waitFor({ state: "detached" });
  assert.equal(calls.filter((c) => c.command === "voice_wakeword_manage").length, rowPushCount, "取消后不推送");
  await surface.getByRole("button", { name: "恢复“你好小智”" }).click();
  await confirmDialog("确认推送这一台");
  assert.deepEqual(last("voice_wakeword_manage").args.input, { action: "push", device_id: "aa:bb:cc:11:22:33", target: "default", confirmed: true, screen_pack: true });
  // 固件：导入后每台设备的「推送固件」逐台确认；固件卡不再另列设备
  state.firmware = {
    artifacts: [{ sha256: "a".repeat(64), version: "2.5.1", project: "xiaozhi", size: 1_048_576 }],
    devices: [{ device_id: "aa:bb:cc:11:22:33", name: "工坊小智", model: "lichuang-dev", firmware_version: "2.5.0" }],
  };

  await openDevice();
  await row("更新固件").click();
  const fwBtn = surface.getByRole("button", { name: "推送固件" });
  await fwBtn.waitFor();
  await fwBtn.click();
  const fwDialog = page.getByRole("alertdialog").filter({ hasText: "推送固件" });
  await fwDialog.getByText(/当前 2\.5\.0/).waitFor();
  await fwDialog.locator('[data-dialog-action="cancel"]:focus').waitFor();
  assert.ok(await fwDialog.locator('[data-dialog-action="cancel"]').evaluate(el => el === document.activeElement));
  await fwDialog.locator('[data-dialog-action="cancel"]').click();
  await fwDialog.waitFor({ state: "detached" });
  assert.equal(calls.filter((c) => c.command === "voice_firmware_manage").length, 0, "取消后不推送固件");
  await fwBtn.click();
  await confirmDialog("确认推送这一台");
  assert.deepEqual(last("voice_firmware_manage").args.input, { action: "offer", device_id: "aa:bb:cc:11:22:33", sha256: "a".repeat(64), confirmed: true });
  await surface.getByText(/已推送/).waitFor();
  state.firmware = null;
  await page.evaluate(() => localStorage.setItem("moss_voice_tab", "wake"));
  await home();
  await page.reload({ waitUntil: "domcontentloaded" });
  await onPage("start");
  const wakePollBeforeHiddenTab = calls.filter((c) => c.command === "voice_wakeword_status").length;
  const fwPollBeforeHiddenTab = calls.filter((c) => c.command === "voice_firmware_status").length;
  await page.clock.fastForward(5_600);
  await flushUi();
  assert.equal(calls.filter((c) => c.command === "voice_wakeword_status").length, wakePollBeforeHiddenTab, "切到其他标签后 设备子页不再轮询唤醒词状态");
  assert.equal(calls.filter((c) => c.command === "voice_firmware_status").length, fwPollBeforeHiddenTab, "切到其他标签后 设备子页不再轮询固件状态");

  await home();
  for (const width of [820, 375]) {
    await page.setViewportSize({ width, height: 844 });
    await pollOnce();
    for (const [sub, title] of [["start", ""], ["mode", "由谁来回答"], ["hw", "小智硬件"]]) {
      await visit(sub, ...title ? [title] : []);
      assert.ok(await surface.evaluate(el => el.scrollWidth <= el.clientWidth + 1));
      if (sub === "hw") assert.ok(await page.locator("#voice-builtin-devices").isVisible());
      if (sub === "mode") assert.ok(await row("小智官方").evaluate(el => el.getBoundingClientRect().right <= innerWidth));
    }
  }
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  assert.ok(overflow <= 1, `窄屏横向溢出 ${overflow}px`);
  await shot("voice-narrow");

  // 10. 关闭主窗口时的退出选择（n102 起没有“同时停止语音服务端”）
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.evaluate(() => {
    localStorage.removeItem("moss_close_action");
    window.dispatchEvent(new Event("moss:close-requested"));
  });
  const closeDialog = page.getByRole("dialog", { name: "关闭主窗口" });
  await closeDialog.waitFor();
  assert.doesNotMatch(await closeDialog.innerText(), /语音服务端/, "退出选择里不再有停止语音服务端");
  await shot("voice-close-exit");

  assert.deepEqual(errors, [], "不应有前端未处理异常");

  console.log(`VOICE_CENTER_DEVICES_BROWSER_TEST=PASS calls=${calls.length}`);
  await context.close();
} finally {
  await env.close();
}
