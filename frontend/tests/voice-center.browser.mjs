// 官方链路、切换确认、模型配置与克隆、非桌面只读边界。与设备和诊断分组共享夹具。
import assert from "node:assert/strict";
import path from "node:path";
import { openTestEnv } from "./_harness.mjs";
import { bindLocalLlm, openVoiceCenter } from "./_voice-center-fixture.mjs";

const env = await openTestEnv();
try {
  const { local, newContext } = env;
  const {
    context, page, calls, errors, getSystemInfoCount, flushUi, waitUntil, state,
    last, confirmDialog, nav, openVoice, openAdvanced, openGroup, surface, row,
    onPage, home, visit, openModel, back, cancel, checkStickyBar, openFold, shot,
  } = await openVoiceCenter(env);

  await page.goto(new URL("voice", local).href, { waitUntil: "domcontentloaded" });
  await page.locator("#voice-mode-card").waitFor();
  await onPage("start");
  assert.equal(await surface.getByRole("tab").count(), 0);
  assert.equal(await surface.locator("#voice-live-debug, #xiaozhi-usb-card, #voice-builtin-devices").count(), 0);
  for (const title of ["用什么模型", "记忆和隐私", "小智硬件", "唤醒词"]) assert.equal(await row(title).count(), 0);
  await page.locator("#voice-ota-hint-close").click();
  assert.equal(await page.locator("#voice-ota-hint").count(), 0);
  await visit("model/more", "加工反馈模型");
  await page.locator("#voice-group-official-jev").waitFor();
  await nav("设置");
  await page.getByTestId("settings-entry-ai").click();
  await page.getByTestId("key-manager-page").waitFor();
  assert.equal(await page.locator("#settings-jev").count(), 0, "桌面端偏好设置不再显示 Jev");
  assert.equal(
    await page.locator("#settings-laser-bench-section, #settings-laser-dry-run-toggle, #voice-laser-dry-run-toggle").count(),
    0,
    "LD：偏好设置中不再出现激光测试卡片与空跑开关",
  );
  await openVoice();
  // LD / AI 中心：语音中心记录与诊断不再挂载 AI 联调与测试、也不显示搬迁提示，经左侧「AI 中心」进入；官方链路下仅渲染激光雕刻机测试子块，开启空跑须二次确认并点亮顶栏标记
  await visit("events", "最近发生了什么");
  assert.equal(await page.locator("#voice-ai-bench-moved").count(), 0, "不再显示“已移到 AI 中心”的提示条");
  assert.equal(await page.locator("#voice-group-ai-bench-hub").count(), 0, "语音中心记录与诊断不再直接挂载 AI 联调与测试");
  await openAdvanced();
  await page.locator("#ai-center-page").waitFor();
  // 综合测试卡和拍照读卡已并入材料试刻，AI 中心只留这三项。
  for (const tool of ["checkup", "testing", "records"]) {
    assert.ok(await page.getByTestId("advanced-" + tool).isVisible());
  }
  assert.equal(await page.locator("#voice-ai-bench-card, #ai-task-records").count(), 0);
  await page.getByTestId("advanced-testing").click();
  // r109 二期：待实机验收清单（一行入口，点开浮层核对 6 项、脱敏复制提示语与重置）
  await page.locator("#ai-hardware-acceptance").click();
  await page.locator("#ai-hw-list").waitFor({ state: "visible" });
  await page.locator("#ai-hw-check-hw-link-check").check();
  assert.match(await page.locator("#ai-hw-progress-pill").innerText(), /剩余 5 \/ 6/);
  await page.evaluate(() => {
    window.__copiedText = "";
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: async (txt) => { window.__copiedText = String(txt); } },
    });
  });
  await page.locator("#ai-hw-note").fill("测试机 192.168.1.77");
  await page.locator("#ai-hw-copy-pending").click();
  await page.locator("#ai-hw-copy-pending").filter({ hasText: /已复制提示语/ }).waitFor();
  const hwCopied = await page.evaluate(() => window.__copiedText || "");
  assert.match(hwCopied, /未勾选的 5 项/);
  assert.doesNotMatch(hwCopied, /192\.168\.1\.77/);
  await page.locator("#ai-hw-reset").click();
  assert.match(await page.locator("#ai-hw-progress-pill").innerText(), /剩余 6 \/ 6/);
  await page.keyboard.press("Escape");
  await page.locator("#ai-hw-list").waitFor({ state: "detached" });
  await openAdvanced("records");
  await page.locator("#ai-records-list").waitFor({ state: "visible" });
  const allRecordsText = await page.locator("#ai-records-list").innerText();
  assert.match(allRecordsText, /小智刻字/);
  assert.match(allRecordsText, /接入点标牌/);
  assert.match(allRecordsText, /椴木书签/);
  assert.match(allRecordsText, /控制器忙，未开始加工/);
  assert.doesNotMatch(allRecordsText, /controller_busy|apr_fail|目标：未知设备/);
  const failedRecord = page.locator('#ai-records-list [data-record-type="approval"]').filter({ hasText: "椴木书签" });
  await failedRecord.locator("summary").click();
  assert.match(await failedRecord.innerText(), /apr_fail[\s\S]*错误码：controller_busy/);
  assert.doesNotMatch(allRecordsText, /手工任务不应出现在AI记录/, "手工任务不得混入 AI 任务记录");
  assert.equal(await page.locator("#ai-records-list button").count(), 0, "AI 任务记录列表内不得渲染任何批准、拒绝或发送按钮");
  await page.locator("#ai-records-source").click();
  await page.getByRole("option", { name: "小智（MCP）" }).click();
  assert.equal(new URL(page.url()).searchParams.get("source"), "mcp_bridge");
  const mcpOnlyText = await page.locator("#ai-records-list").innerText();
  assert.match(mcpOnlyText, /接入点标牌/);
  assert.doesNotMatch(mcpOnlyText, /小智刻字/);
  await page.locator("#ai-records-source").click();
  await page.getByRole("option", { name: "全部来源" }).click();
  await page.locator("#ai-records-tab-approvals").click();
  assert.equal(new URL(page.url()).searchParams.get("tab"), "approvals");
  const aprOnlyText = await page.locator("#ai-records-list").innerText();
  assert.match(aprOnlyText, /椴木书签/);
  assert.doesNotMatch(aprOnlyText, /接入点标牌/);
  await page.locator("#ai-records-tab-all").click();
  await openAdvanced("testing");
  await page.locator("#ai-tuning-connect").waitFor({ state: "visible" });
  assert.equal(await page.locator("#voice-group-ai-bench-hub, #voice-group-ai-testing > [data-voice-group-header]").count(), 0, "联调内容直接平铺，不再套外层折叠栏");
  assert.match(await page.locator("#voice-group-ai-testing #voice-laser-bench-status").innerText(), /空跑关闭/, "LD：非 builtin 模式显示激光空跑状态");
  assert.ok(await page.locator("#voice-group-ai-testing #voice-laser-bench-box").isVisible(), "LD：非 builtin 模式显示激光空跑与复制测试说明分组");
  assert.equal(
    await page.locator("#voice-group-ai-testing #voice-ai-bench-checklist, #voice-group-ai-testing #voice-ai-bench-prompt-actions, #voice-group-ai-testing #voice-bench-recordings-fold").count(),
    0,
    "LD：非 builtin 模式下不显示小智语音联调提示词与录音台",
  );
  // n259：桌面端官方小智模式下也显示宿主调试开关、收费风险与语音未运行诚实提示
  const officialDebugSwitch = page.locator("#voice-group-ai-testing #voice-debug-inject-switch");
  const officialCamRow = page.locator("#voice-group-ai-testing #voice-debug-camera-view-row");
  const officialCamSwitch = page.locator("#voice-group-ai-testing #voice-debug-camera-view-switch");
  await officialDebugSwitch.waitFor({ state: "visible" });
  assert.equal(await officialDebugSwitch.isChecked(), false, "官方模式下调试开关默认关闭");
  assert.equal(await officialCamRow.getAttribute("aria-disabled"), "true", "官方模式下调试关闭时看照片行置灰");
  assert.equal(await officialCamSwitch.isDisabled(), true, "官方模式下调试关闭时看照片开关禁用");
  const debugWarning = /一直有效，直到手动关闭.*本机能读到令牌的程序.*可能产生模型费用/;
  const debugRow = page.locator("#voice-ai-bench-item-debug_inject");
  assert.match(await debugRow.innerText(), debugWarning);
  await officialDebugSwitch.click();
  assert.match(await page.getByTestId("app-dialog").innerText(), debugWarning);
  await confirmDialog("开启调试注入");
  await page.waitForFunction(() => document.querySelector("#voice-debug-inject-switch")?.getAttribute("aria-checked") === "true");
  assert.doesNotMatch(await debugRow.innerText(), /已用|到期|配额/);
  assert.match(await debugRow.innerText(), /模型测试可用，真小智测试要先启动语音/);
  assert.equal(await officialCamSwitch.isDisabled(), false, "官方模式下打开调试开关后看照片开关解锁");
  await officialCamSwitch.click();
  await confirmDialog("开启看照片");
  await page.waitForFunction(() => document.querySelector("#voice-debug-camera-view-switch")?.getAttribute("aria-checked") === "true");
  await officialDebugSwitch.click();
  await page.waitForFunction(() => document.querySelector("#voice-debug-inject-switch")?.getAttribute("aria-checked") === "false");
  assert.equal(await officialCamSwitch.isChecked(), false, "官方模式下关调试开关同步关闭看照片开关");
  assert.equal(await officialCamSwitch.isDisabled(), true, "官方模式下关调试开关后看照片开关重新禁用");
  const officialDryRunToggle = page.locator("#voice-group-ai-testing #voice-laser-dry-run-toggle");
  assert.equal(await officialDryRunToggle.isChecked(), false, "空跑开关默认关闭");
  assert.equal(await officialDryRunToggle.isDisabled(), true, "r79：未连接激光机时必须禁用空跑开关");
  assert.equal(await page.locator("#ai-center-page").getByRole("button", { name: "连接设备" }).count(), 1, "未连接时整页只留顶部一个「连接设备」");
  assert.equal(await page.locator("#ai-center-page").getByText("未连接", { exact: true }).count(), 1, "未连接状态只显示一处");
  assert.doesNotMatch(await page.locator("#voice-laser-bench-status").innerText(), /未连接/);
  assert.match(await page.locator("#voice-laser-bench-hint").innerText(), /请先连接雕刻机后再开启真机空跑/);
  // 未连接时用真实鼠标坐标直接点击被禁用的空跑开关位置，验证穿透触发提示且点「去连接设备」直达统一连接弹窗
  const dryRunSwitchBox = await page.locator('#voice-group-ai-testing [data-testid="dry-run-switch-wrap"]').boundingBox();
  assert.ok(dryRunSwitchBox, "空跑开关容器须可见");
  await page.mouse.click(dryRunSwitchBox.x + dryRunSwitchBox.width / 2, dryRunSwitchBox.y + dryRunSwitchBox.height / 2);
  await confirmDialog("去连接设备");
  const connModal = page.locator("#device-connection-modal");
  await connModal.waitFor();
  await connModal.locator("#conn-network-host").fill("192.0.2.88");
  await connModal.locator("#conn-probe-btn").click();
  await connModal.locator("#conn-probe-status").filter({ hasText: /Idle/ }).waitFor();
  assert.ok(await connModal.locator("#conn-link-check-goto").isVisible(), "设备连接面板已连接时只保留「去 AI 中心体检」入口");
  assert.equal(await connModal.locator("#conn-link-check-btn").count(), 0, "设备连接面板不再直接提供测通信速度按钮");
  await page.keyboard.press("Escape");
  await connModal.waitFor({ state: "detached" });
  await openAdvanced("checkup");
  await page.locator("#ai-link-check-btn").waitFor();
  await openAdvanced("testing");
  await officialDryRunToggle.waitFor();
  assert.equal(await officialDryRunToggle.isDisabled(), false, "r79：激光机握手连通后空跑开关解锁");
  await officialDryRunToggle.click();
  await confirmDialog("开启空跑");
  await page.waitForFunction(() => document.querySelector("#voice-laser-dry-run-toggle")?.getAttribute("aria-checked") === "true");
  await page.locator("#nav-dry-run-badge").getByText("空跑，不出光").or(page.getByText("空跑，不出光", {exact:true})).waitFor();
  assert.match(await page.locator("#nav-dry-run-badge").getAttribute("title"), /空跑模式（不出光 · 最快 1000 mm\/min/);
  if (process.env.VOICE_QA_DIR) {
    await page.locator("#voice-group-ai-testing").screenshot({
      path: path.join(process.env.VOICE_QA_DIR, "voice-ai-bench-hub-official-on.png"),
    });
  }
  await officialDryRunToggle.click();
  await page.waitForFunction(() => document.querySelector("#voice-laser-dry-run-toggle")?.getAttribute("aria-checked") === "false");
  await page.locator("#nav-dry-run-badge").waitFor({ state: "detached" });
  await openVoice();
  await page.locator("#voice-mode-card").waitFor();
  await onPage("start");
  assert.match(await page.locator("#voice-live-summary").innerText(), /小智官方/);
  assert.equal(await surface.locator("[data-metric]:visible").count(), 0);
  assert.ok(await surface.locator("#voice-live-summary .moss-eye").evaluate(el => el.getBoundingClientRect().width >= 40 && el.getBoundingClientRect().height >= 40));
  await row("连接详情").click();
  assert.equal(await surface.locator("[data-metric]").count(), 4);
  assert.equal(await page.locator("#voice-ota-hint").count(), 0);
  await visit("mode/off", "官方接入点");
  assert.match(await surface.innerText(), /主接入点[\s\S]*已连接/);
  await page.locator("#voice-extra-endpoint").waitFor();
  assert.ok(await page.locator("#voice-extra-endpoint-add").isDisabled());
  assert.equal(await page.locator("#voice-official-endpoint").count(), 0);
  await page.getByRole("button", { name: "更换主接入点" }).click();
  for (const id of ["#voice-official-endpoint", "#voice-extra-endpoint"]) await page.locator(id).fill("synthetic-secret");
  await page.evaluate(() => window.dispatchEvent(new Event("moss:window-hidden")));
  await page.waitForFunction(() => ["#voice-official-endpoint", "#voice-extra-endpoint"].every(id => document.querySelector(id)?.value === ""));
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  assert.equal(await page.locator("#voice-endpoint-primary").count(), 1);
  assert.equal(await page.locator("#voice-builtin-card").count(), 0);
  await shot("voice-official");
  await visit("tools", "刻东西、查材料、看图");
  await page.locator('[data-tool="laser_workflow_tool"]').getByText(/刻字与图片/).waitFor();
  assert.ok(await page.locator("#voice-tool-laser_safe_action_tool").isDisabled());
  assert.equal(await page.locator("#voice-tools-full-switch").count(), 0, "不再显示完整工具（高级）开关");
  assert.equal(await page.locator("#voice-tools-group-advanced").count(), 0, "不再显示高级重复工具分组");
  assert.equal(await page.locator("#voice-tool-prompts").count(), 0, "不再显示面向开发者的施工提示词折叠块");
  assert.equal(await page.locator("#voice-group-mcp, #voice-group-agent").count(), 0);
  await visit("adv/developer", "高级", "外部工具和本机代理");
  assert.match(await page.locator("#voice-group-mcp > [data-voice-group-header]").innerText(), /第三方 MCP 工具/, "外部工具仍叫第三方 MCP 工具，和内置工具区分开");
  await openGroup("mcp");
  assert.ok(await page.locator("#voice-mcp-card").getByText(/MOSS 内置工具/).isVisible(), "MCP 卡说明与内置工具的区别");
  await visit("mode/off", "官方接入点");
  assert.equal(await page.locator("#voice-group-settings-builtinAdvanced").count(), 0, "内置端口与常连模式不属于官方链路");
  await page.getByRole("button", { name: "更换主接入点" }).click();
  const save = page.locator("#voice-settings-save-official");
  assert.ok(await save.isDisabled(), "没改动不能保存");
  await page.locator("#voice-official-endpoint").fill("wss://api.example.test/mcp/?token=fake-ui-token");
  assert.equal(await page.locator("#voice-official-endpoint").getAttribute("type"), "password");
  await back();
  await cancel();
  await onPage("mode/off");
  assert.equal(await page.locator("#voice-official-endpoint").inputValue(), "wss://api.example.test/mcp/?token=fake-ui-token", "切换标签不丢填写");
  await save.click();
  await page.locator("[role=status]").filter({ hasText: "已保存官方接入点" }).filter({ hasText: "正在重新连接小智" }).waitFor();
  assert.deepEqual(last("voice_save_settings").args.settings, { official_mcp_endpoint: "wss://api.example.test/mcp/?token=fake-ui-token" }, "只提交本组字段");
  assert.equal(await page.locator("#voice-official-endpoint").inputValue(), "");
  assert.ok(await save.isDisabled());
  assert.ok(!(await page.locator("body").innerText()).includes("fake-ui-token"), "令牌不回显");
  await visit("mode", "由谁来回答");
  assert.equal(await surface.locator(".m-row-btn").count(), 2);
  await back();
  await onPage("start");
  await page.locator("#voice-mode-toggle").click();
  assert.equal(await page.locator("#voice-mode-self_hosted").count(), 0, "没有自建服务端选项");

  // 4. 切到内置：确认框 → 切换；内置尚未启动且未配齐模型时顶栏显示「还差 N 步」
  await page.locator("#voice-mode-builtin").click();
  // 等确认框真正弹出来再截图（基线要的是切换前的确认框）
  await page.getByRole("alertdialog").filter({ has: page.getByRole("button", { name: "确认切换", exact: true }) }).waitFor();
  // 确认框有入场动画：截图时让动画直接到结束状态
  await shot("voice-mode-confirm", { animations: "disabled" });
  const modeDialog = page.getByRole("alertdialog").filter({ has: page.getByRole("button", { name: "确认切换", exact: true }) });
  assert.match(await modeDialog.innerText(), /official → builtin/);
  assert.equal(last("voice_mode_changes").args.mode, "builtin");
  await modeDialog.locator('[data-dialog-action="cancel"]').click();
  await modeDialog.waitFor({ state: "detached" });
  assert.equal(calls.filter((call) => call.command === "voice_set_mode").length, 0, "取消确认不切换");
  await page.locator("#voice-mode-builtin").click();
  await confirmDialog("确认切换");
  await waitUntil(() => state.mode === "builtin");
  await back();
  await onPage("start");
  await row("小智硬件").waitFor();
  assert.equal(last("voice_set_mode").args.mode, "builtin");
  await page.locator("#voice-topbar-todo").filter({ hasText: /还差 \d 步/ }).click();
  await onPage("help");
  await page.locator("#voice-builtin-checklist").waitFor();
  for (const key of ["service", "models"]) assert.ok(await page.locator("#voice-setup-step-" + key).isVisible());
  assert.equal(await page.locator("#voice-setup-step-device").count(), 0, "已允许设备，无需重复设置");
  await page.locator("#voice-ota-hint").waitFor();
  await page.locator("#voice-setup-step-models").click();
  await onPage("model");
  console.log("voice mode, official diagnostics and safety passed");
  // 5. 语音中心原地配置模型状态（零“账本”黑话、不跳画板），录音只交给绑定的百炼账号。
  await openModel();
  assert.equal(await page.locator("#voice-group-builtin-model-llm > [data-voice-group-header]").getAttribute("aria-expanded"), "true", "未配置大模型时云端大模型卡默认展开");
  assert.equal(await page.locator("#voice-group-builtin-model-asr > [data-voice-group-header]").getAttribute("aria-expanded"), "false", "闲置云端识别卡默认收起");
  assert.equal(await page.locator("#voice-group-builtin-model-tts > [data-voice-group-header]").getAttribute("aria-expanded"), "false", "闲置云端合成卡默认收起");
  await openGroup("builtin-model-llm");
  const llmHeader = page.locator("#voice-group-builtin-model-llm > [data-voice-group-header]");
  assert.match(await llmHeader.innerText(), /未绑定/);
  assert.doesNotMatch(await page.locator("#voice-group-builtin-model-llm").innerText(), /账本/, "零“账本”黑话");
  assert.equal(await page.locator("#voice-registry-goto-llm").count(), 0, "不再跨页跳转去账本绑定");
  assert.equal(await page.locator('#voice-group-builtin-model-llm [data-slot-configurator="voice_llm"]').count(), 1, "大模型卡原地嵌入 InlineSlotConfigurator");
  bindLocalLlm(state);
  await page.clock.fastForward(4100);
  await llmHeader.filter({ hasText: "fake-model" }).waitFor();
  await openGroup("builtin-model-tts");
  await page.locator('#voice-group-builtin-model-tts [data-open-source="ali"]').click();
  await checkStickyBar('[data-anchor-bar="voice_tts"]', 0);
  const clone = page.locator("#voice-dashscope-clone");
  await clone.getByText("读取复刻音色").click();
  const voices = clone.getByLabel("绑定复刻音色");
  await voices.waitFor();
  const target = { provider_id: "ali", model: "qwen-audio-3.1-tts-flash" };
  assert.deepEqual(last("voice_builtin_models_list").args, { section: "tts_voices", input: target });
  await voices.click();
  const voiceOptions = page.locator('[data-modal-layer="picker"] [role="option"]');
  await voiceOptions.first().waitFor();
  assert.equal(await voiceOptions.count(), 3, "只列出与当前模型匹配的音色");
  assert.equal(await voiceOptions.nth(2).isDisabled(), true, "训练中音色不能绑定");
  await page.keyboard.press("Escape");
  state.staleRegistry = true;
  await voices.selectOption({ index: 1 });
  await clone.getByRole("alert").filter({ hasText: "模型配置已变化" }).waitFor();
  assert.equal(state.ttsWrites, undefined);
  state.staleRegistry = false;
  // 服务商地址改过、还没重新确认：换音色不能顺带认下新地址
  state.aliMoved = true;
  await voices.selectOption({ index: 1 });
  await clone.getByRole("alert").filter({ hasText: "服务商地址改过" }).waitFor();
  assert.equal(state.ttsWrites, undefined);
  state.aliMoved = false;
  await page.locator("#voice-builtin-voice-clone-input-tts").setInputFiles({
    name: "moss-sample.wav",
    mimeType: "audio/wav",
    buffer: Buffer.from("UklGRiQAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQAAAAA=", "base64"),
  });
  await clone.getByRole("status").filter({ hasText: "保存并绑定" }).waitFor();
  const upload = last("voice_builtin_models_test").args;
  assert.equal(upload.section, "tts_clone");
  assert.match(upload.input.audio_base64, /^data:audio\/wav;base64,/);
  assert.deepEqual(upload.input, { ...target, file_name: "moss-sample.wav", audio_base64: upload.input.audio_base64, speed: 1.25 });
  assert.deepEqual(state.ttsWrites, [{
    expected_registry_revision: 7,
    binding: {
      mode: "registry_ref", provider_id: "ali", model_id: target.model,
      expected_binding_scope: { protocol: "dashscope", canonical_origin: "https://dashscope.aliyuncs.com:443", approved_service_path_prefix: "" },
      extras: { voice: "qwen-tts-vc-mossclone-voice-001", speed: 1.25 },
    },
  }]);
  await clone.locator(".m-vm-tag.is-ok").filter({ hasText: "mossclone" }).waitFor();
  // 5c. 顶部四栏自由混搭下拉框（大模型 + 语音识别 + 语音合成 + 拾音判停）：直接在顶部下拉框选本地合成与本地判停，下方卡片原地配置模型或下载
  await openGroup("builtin-model-tts");
  await page.locator("#voice-builtin-mix-select-tts").selectOption("local:kokoro");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "已切换为本地语音合成" }).waitFor();
  assert.equal(last("voice_local_save").args.settings.tts, true, "语音合成切换为本地模型");
  assert.equal(last("voice_local_save").args.settings.tts_model, "kokoro");
  assert.equal("asr" in last("voice_local_save").args.settings, false, "单分区切换补丁不跨区携带语音识别开关");
  assert.equal(Boolean(state.builtin.local.settings.asr), false, "语音识别保持云端不变");
  await openGroup("builtin-model-vad");
  await page.locator("#voice-builtin-mix-select-vad").selectOption("local:silero_vad");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "已切换为本地拾音判停（Silero VAD）" }).waitFor();
  assert.equal(last("voice_local_save").args.settings.vad, true, "拾音判停切换为本地 Silero VAD");
  assert.equal(last("voice_local_save").args.settings.vad_model, "silero_vad");
  await openGroup("builtin-model-vad");
  await page.locator("#voice-builtin-mix-select-vad").selectOption("energy");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "已切换为内置能量判停" }).waitFor();
  assert.equal(last("voice_local_save").args.settings.vad, false, "可随时切回内置能量判停");
  await openGroup("builtin-model-tts");
  await page.locator("#voice-builtin-mix-select-tts").selectOption("cloud");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "已切换为云端模型" }).waitFor();
  assert.equal(last("voice_local_save").args.settings.tts, false, "可随时在顶部下拉框切回云端语音合成");
  // 5d. 顶部五栏按真实语音执行链路排序（拾音判停 -> 语音识别 -> Jev 前置粗筛 -> 大模型 -> 语音合成），且右上角偏好设置不再重复渲染 Jev
  const mixOrder = await page.locator("#voice-builtin-mix-bar [data-mix-field]").evaluateAll((els) => els.map((el) => el.id));
  for (const key of ["vad", "asr", "jev", "llm", "tts", "vision"]) {
    await openGroup(key === "vision" ? key : "builtin-model-" + key);
    assert.deepEqual(await page.locator("[data-mix-node][aria-expanded=true]").evaluateAll((els) => els.map((el) => el.dataset.mixNode)), [key]);
  }
  const headers = await page.locator("[data-mix-node]").evaluateAll((els) => els.map((el) => el.getBoundingClientRect()));
  assert.equal(new Set(headers.map((r) => r.left)).size, 1);
  assert.ok(headers.every((r, i) => i === 0 || r.top >= headers[i-1].bottom), "六步标题不得重叠");
  // n255：栏头只留「试跑整个流程」和「更多」；逐项检查、麦克风试跑、换推荐模型、管理密钥都在「更多」里
  assert.equal(await page.locator("#voice-builtin-mix-bar .voice-mix-recommend").count(), 0, "各栏不再各带一个推荐行");
  assert.equal(await page.locator("#voice-builtin-mix-bar [data-mix-field] button[id^=voice-builtin-recommend-]").count(), 0, "各栏没有单独的推荐按钮");
  assert.equal(await page.locator("#voice-builtin-use-recommended").count(), 1, "「更多」里有「换成推荐模型」");
  assert.deepEqual(
    await page.locator("#voice-builtin-mix-bar [data-mix-head] .m-btn-pri").evaluateAll((els) => els.map((el) => [el.id, el.innerText.trim()])),
    [["voice-builtin-test-chain", "试跑整个流程"]],
    "栏头只有一个主按钮",
  );
  assert.equal((await page.locator("#voice-builtin-more-tests > summary").innerText()).trim(), "更多");
  assert.match(await page.locator("[data-mix-node=asr]").innerText(), /未配置|未设置|未选择|未绑定/);
  assert.equal(await page.locator("#voice-builtin-test-all").isVisible(), false, "「逐项检查」默认收在「更多」里");
  assert.equal(await page.locator("#voice-builtin-record-chain").isVisible(), false, "「用麦克风试跑」默认收在「更多」里");
  if (process.env.VOICE_QA_DIR) await page.locator("#voice-builtin-mix-bar").screenshot({ path: path.join(process.env.VOICE_QA_DIR, "voice-mix-bar.png") });
  // 「更多」浮层：支持 Escape 关闭并归还焦点、点击外部关闭，选了一项就收起，不遮挡第 4/5 栏的结果
  await page.locator("#voice-builtin-more-tests > summary").click();
  assert.deepEqual(
    (await page.locator("#voice-builtin-more-tests .m-vm-more-pop button").allInnerTexts()).map((text) => text.trim()),
    ["逐项检查", "用麦克风试跑", "下载推荐模型", "批量实测与统计", "管理全部密钥"],
  );
  assert.equal(await page.locator("#voice-builtin-test-all").isVisible(), true, "点「更多」展开浮层");
  if (process.env.VOICE_QA_DIR) await page.screenshot({ path: path.join(process.env.VOICE_QA_DIR, "voice-mix-more.png") });
  await page.locator("#voice-builtin-test-all").focus();
  await page.keyboard.press("Escape");
  assert.equal(await page.locator("#voice-builtin-test-all").isVisible(), false, "Escape 收起「更多」浮层");
  assert.equal(await page.evaluate(() => document.activeElement?.parentElement?.id), "voice-builtin-more-tests", "Escape 关闭后焦点回到 summary");
  await page.locator("#voice-builtin-more-tests > summary").click();
  assert.equal(await page.locator("#voice-builtin-test-all").isVisible(), true);
  await page.locator("#voice-builtin-mix-bar b").first().click();
  assert.equal(await page.locator("#voice-builtin-test-all").isVisible(), false, "点击浮层外部自动收起");
  await page.locator("#voice-builtin-more-tests > summary").click();
  await page.getByRole("button", { name: "批量实测与统计" }).click();
  await page.locator('[data-test-history][open]').waitFor();
  await page.locator('[data-test-history] > summary').click();
  await page.locator("#voice-builtin-test-chain").click();
  await page.locator("#voice-builtin-test-summary").waitFor();
  assert.equal(await page.locator("#voice-builtin-more-tests").evaluate((el) => el.open), false, "试跑整个流程不会弹出「更多」遮挡结果");
  assert.deepEqual(mixOrder, ["voice-builtin-mix-vad", "voice-builtin-mix-asr", "voice-builtin-mix-jev", "voice-builtin-mix-llm", "voice-builtin-mix-tts", "voice-builtin-mix-vision"]);
  // 5d-1. 栏头「更多 › 逐项检查」：按当前选用逐个测，不通的环节在对应下拉框下方报错。
  assert.equal(last("voice_builtin_models_test").args.section, "chain");
  assert.equal(await page.locator("#voice-chain-play-input").innerText(), "听测试原音");
  assert.equal(await page.locator("#voice-chain-play-reply").innerText(), "试听合成回复");
  const testsBefore = calls.filter((call) => call.command === "voice_builtin_models_test").length;
  await page.locator("#voice-builtin-more-tests > summary").click();
  await page.locator("#voice-builtin-test-all").click();
  await page.locator("#voice-builtin-test-summary").filter({ hasText: "1 个环节未就绪：语音识别" }).waitFor();
  assert.equal(await page.locator("#voice-builtin-more-tests").evaluate((el) => el.open), false, "点「逐项检查」后浮层自动收起");
  assert.match(await page.locator("#voice-builtin-test-vad").innerText(), /✓ 内置能量判停，无需测试/);
  const asrTestText = await page.locator("#voice-builtin-test-asr").innerText();
  assert.match(asrTestText, /✗ 语音识别.*未绑定.*请在对应模型设置中检查/);
  assert.doesNotMatch(asrTestText, /账本|账号与模型/, "逐项检查提示不再出现已删的「账号与模型」或“账本”黑话");
  assert.match(await page.locator("#voice-builtin-test-jev").innerText(), /已关闭，跳过/);
  assert.match(await page.locator("#voice-builtin-test-llm").innerText(), /✓ .*fake-model.*云端服务已就绪，未试跑/);
  assert.match(await page.locator("#voice-builtin-test-tts").innerText(), /✓ .*百炼.*云端服务已就绪，未试跑/);
  assert.equal(await page.locator("#voice-builtin-test-asr").getAttribute("role"), "alert", "不通的环节作为警示播报");
  assert.equal(calls.filter((call) => call.command === "voice_builtin_models_test").length, testsBefore);
  // 「换成推荐模型」：先列出要换的环节与模型，取消一律不写；确认后只发一次、只改列出的环节
  const localBeforeRecommend = structuredClone(state.builtin.local.settings);
  const localSaves = () => calls.filter((call) => call.command === "voice_local_save").length;
  const savesBeforeRecommend = localSaves();
  // 推荐的三个模型都在本机且可用时才会真正写入
  const modelsBeforeRecommend = state.builtin.local.models;
  state.builtin.local.models = [
    ...modelsBeforeRecommend,
    { id: "silero_vad_v6", kind: "vad", label: "Silero v6.2", installed: true },
    { id: "qwen3_asr_0_6b", kind: "asr", label: "Qwen3-ASR", installed: true },
    { id: "qwen3_tts_1_7b", kind: "tts", label: "Qwen3-TTS 1.7B", installed: true },
  ];
  await page.clock.fastForward(4_100);
  await page.locator("#voice-builtin-use-recommended").filter({ hasText: "换成推荐模型" }).waitFor({ state: "attached" });
  await page.locator("#voice-builtin-more-tests > summary").click();
  await page.locator("#voice-builtin-use-recommended").click();
  const recommendDialog = page.getByRole("alertdialog").filter({ hasText: "换成推荐模型？" });
  await recommendDialog.waitFor();
  const recommendText = await recommendDialog.innerText();
  assert.deepEqual(
    recommendText.split("\n").map((line) => line.trim()).filter((line) => line.startsWith("•")),
    [
      "• 拾音判停：内置能量判停（免下载） → Silero v6.2",
      "• 语音识别：云端 · 未绑定 → Qwen3-ASR",
      "• 语音合成：云端 · 百炼 · qwen-audio-3.1-tts-flash · qwen-tts-vc-mossclone-voice-001 → Qwen3-TTS 1.7B",
    ],
    "确认框逐条列出要换的环节、现用模型与新模型",
  );
  assert.match(recommendText, /下面 3 个环节会立即换掉，其他环节不动/);
  await recommendDialog.locator('[data-dialog-action="cancel"]').click();
  await recommendDialog.waitFor({ state: "detached" });
  assert.equal(localSaves(), savesBeforeRecommend, "取消时不写任何设置");
  // 确认框开着时后台换了别的（如方案下载完自动套用）：旧清单作废不写入，按最新状态重新列出
  await page.locator("#voice-builtin-more-tests > summary").click();
  await page.locator("#voice-builtin-use-recommended").click();
  await recommendDialog.waitFor();
  state.builtin.local.settings = { ...localBeforeRecommend, vad: true, vad_model: "silero_vad_v6" };
  await page.clock.fastForward(4_100);
  await page.waitForFunction(() => document.querySelector("#voice-builtin-mix-select-vad")?.value === "local:silero_vad_v6");
  await recommendDialog.getByRole("button", { name: "换掉这 3 个环节", exact: true }).click();
  await recommendDialog.filter({ hasText: "设置刚刚有变化" }).waitFor();
  assert.doesNotMatch(await recommendDialog.innerText(), /拾音判停：/, "已经换好的环节不再列出");
  assert.equal(localSaves(), savesBeforeRecommend, "旧清单不得写入");
  await recommendDialog.locator('[data-dialog-action="cancel"]').click();
  await recommendDialog.waitFor({ state: "detached" });
  state.builtin.local.settings = localBeforeRecommend;
  await page.clock.fastForward(4_100);
  await page.waitForFunction(() => document.querySelector("#voice-builtin-mix-select-vad")?.value === "energy");
  await page.locator("#voice-builtin-more-tests > summary").click();
  await page.locator("#voice-builtin-use-recommended").click();
  await confirmDialog("换掉这 3 个环节");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "已换成推荐模型" }).waitFor();
  assert.equal(localSaves(), savesBeforeRecommend + 1, "确认后只保存一次");
  const recommendPatch = last("voice_local_save").args.settings;
  assert.deepEqual([recommendPatch.vad, recommendPatch.asr, recommendPatch.tts], [true, true, true]);
  assert.equal(Object.keys(recommendPatch).some((key) => /^(jev|llm)/.test(key)), false, "没列出的环节不改");
  state.builtin.local.settings = localBeforeRecommend;
  state.builtin.local.models = modelsBeforeRecommend;
  await page.clock.fastForward(4_100);
  await page.waitForFunction(() => document.querySelector("#voice-builtin-mix-select-tts")?.value === "cloud");
  if (process.env.VOICE_QA_DIR) await page.screenshot({ path: path.join(process.env.VOICE_QA_DIR, "voice-models.png") });
  const infoGetsBeforeModal = getSystemInfoCount();
  await nav("设置");
  await page.getByTestId("settings-entry-ai").click();
  await page.getByTestId("key-manager-page").waitFor();
  await page.clock.fastForward(4100);
  await waitUntil(() => getSystemInfoCount() > infoGetsBeforeModal);
  await flushUi(); // 等偏好设置读完当前系统信息与链路再断言，避免只测到“未读到前不显示”
  assert.equal(await page.locator("#settings-jev").count(), 0, "内置链路下 Jev 由“模型 → Jev”统一管理，右上角偏好设置不重复显示");
  await openVoice();
  await openModel();
  await openGroup("builtin-model-jev");
  await page.locator("#voice-builtin-jev-feedback-enabled").check();
  await page.locator("#voice-jev-save-result").waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { jev_feedback_enabled: true });
  assert.equal(await page.locator('#voice-group-builtin-model-jev input[type="checkbox"]').count(), 1, "Jev 组只剩「加工反馈判断」一个开关");
  assert.equal(await page.locator("#voice-builtin-jev-filter-off").count(), 0, "没开启时不显示关闭按钮");
  await page.locator('#voice-group-builtin-model-jev [data-slot-configurator="voice_jev"] [data-use-source="ts"]').click();
  await page.waitForFunction(() => document.querySelector("#voice-builtin-mix-select-jev")?.value === "cloud");
  assert.deepEqual(last("voice_local_save").args.settings, {
    jev_filter_enabled: true,
    jev_model: "jev-latest",
    expected_slot_bindings: {
      voice_jev: {
        provider_id: "ts",
        model_id: "jev-latest",
        expected_binding_scope: { protocol: "typesafe", canonical_origin: "https://api.typesafe.ai:443", approved_service_path_prefix: "" },
      },
    },
  });
  // 5d-2. 本地 OneJev 1.6 (0.8B / 4B / 9B) 与 Laya 自由混搭：未下载项自动展开「还可以下载的模型」并聚焦下载按钮
  await openGroup("builtin-model-jev");
  await page.locator("#voice-builtin-mix-select-jev").focus();
  await openGroup("builtin-model-jev");
  await page.locator("#voice-builtin-mix-select-jev").selectOption("local:onejev_1_6_9b");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "尚未下载" }).waitFor();
  await page.waitForFunction(() => document.querySelector("#voice-local-avail-fold")?.open === true);
  await page.waitForFunction(() => document.activeElement?.id === "voice-local-download-onejev_1_6_9b");
  assert.match(await page.locator("#voice-local-row-onejev_1_6_9b").getAttribute("class"), /voice-local-row--flash/, "跳转后高亮目标行");
  await openFold("voice-local-disk-fold"); const diskBarHeight = await page.locator("#voice-local-disk-bar .m-vm-disk-bar").evaluate((el) => el.getBoundingClientRect().height);
  assert.ok(diskBarHeight > 0 && diskBarHeight <= 7, `容量条应为 5~6px 细轨，实际 ${diskBarHeight}px`);
  assert.match(await page.locator("#voice-local-hw-note").innerText(), /Apple Metal/);
  assert.match(await page.locator("#voice-local-group-tts > summary").innerText(), /音色与语速/); await openFold("voice-local-group-tts");
  assert.match(await page.locator("#voice-local-jev-summary").innerText(), /本地 Jev 启动失败：OneJev 模型加载超时/); await openFold("voice-local-group-jev");
  assert.match(await page.locator("#voice-local-onejev-env-hint").innerText(), /Apple Metal GPU 加速/);
  assert.match(await page.locator("#voice-local-jev-runtime").innerText(), /本地 Jev 启动失败：OneJev 模型加载超时/);
  await page.locator("#voice-local-jev-goto").click();
  await page.locator('#voice-group-builtin-model-jev [data-slot-configurator="voice_jev"]').waitFor();
  assert.equal(await page.locator('#voice-group-builtin-model-jev [data-slot-configurator="voice_jev"]').count(), 1, "Jev 卡云端模式原地嵌入 voice_jev 配置器");
  await openGroup("builtin-model-jev");
  await page.locator("#voice-builtin-mix-select-jev").selectOption("local:onejev_1_6_0_8b");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "OneJev 1.6 0.8B" }).waitFor();
  assert.equal(last("voice_local_save").args.settings.jev_model, "onejev_1_6_0_8b");
  assert.equal(await page.locator("#voice-builtin-mix-select-jev").inputValue(), "local:onejev_1_6_0_8b");
  assert.equal(await page.locator("#voice-group-builtin-model-jev > [data-voice-group-header]").getAttribute("aria-expanded"), "false", "切到本地 Jev 后自动收起无未保存改动的云端 Jev 卡");
  await openGroup("builtin-model-jev");
  assert.equal(await page.locator("#voice-builtin-jev-filter-off").isVisible(), true);
  await openGroup("builtin-model-jev");
  await page.locator("#voice-builtin-mix-select-jev").selectOption("local:onejev_1_6_4b");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "OneJev 1.6 4B" }).filter({ hasText: "Apple Metal GPU 加速" }).waitFor();
  assert.equal(last("voice_local_save").args.settings.jev_model, "onejev_1_6_4b");
  await openGroup("builtin-model-jev");
  await page.locator("#voice-builtin-mix-select-jev").selectOption("local:laya_multilingual");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "Laya 决策模型" }).filter({ hasText: "Apple Metal MPS" }).waitFor();
  assert.equal(last("voice_local_save").args.settings.jev_model, "laya_multilingual");
  await openGroup("builtin-model-jev"); // 切到本地后卡片会自动收起
  await page.locator("#voice-builtin-jev-filter-off").click();
  await page.waitForFunction(() => document.querySelector("#voice-builtin-mix-select-jev")?.value === "off");
  assert.equal(last("voice_local_save").args.settings.jev_filter_enabled, false);
  // 5d-3. 2026-11-07：多个模型可同时下载（点一个不锁其他行）；OneJev 排队显示“等待推理引擎”；Laya 运行环境自动准备、可取消
  const layaModel = state.builtin.local.models.find((item) => item.id === "laya_multilingual");
  const savedLayaEnv = structuredClone(state.builtin.local.laya_env);
  layaModel.installed = false;
  state.builtin.local.laya_env = { ready: false, python_found: false, laya_serve_found: false, accelerator: "cpu", managed: false, summary: "尚未准备 Laya 运行环境：点“下载”或“准备运行环境”后自动创建虚拟环境" };
  state.builtin.local.laya_setup = { state: "idle" };
  state.holdModelDownload = true;
  await page.locator("#voice-local-download-onejev_1_6_9b").click();
  await waitUntil(() => Boolean(state.releaseModelDownload));
  assert.equal(await page.locator("#voice-local-download-onejev_1_6_9b").isDisabled(), true, "正在请求的模型按钮加锁");
  assert.equal(await page.locator("#voice-local-delete-onejev_1_6_4b").isDisabled(), false, "其他模型不受影响");
  state.releaseModelDownload?.();
  await page.locator("#voice-local-row-onejev_1_6_9b").filter({ hasText: "等待推理引擎" }).waitFor();
  await page.locator("#voice-local-laya-setup").filter({ hasText: "尚未准备 Laya 运行环境" }).waitFor();
  await page.locator("#voice-local-download-laya_multilingual").click();
  await page.locator("#voice-local-laya-setup").filter({ hasText: "第 4/6 步" }).filter({ hasText: "已用时 1:05" }).waitFor();
  assert.match(await page.locator("#voice-local-laya-setup").innerText(), /Downloading torch/);
  await page.locator("#voice-local-laya-setup-cancel").click();
  await page.locator("#voice-local-laya-setup").filter({ hasText: "已取消准备" }).waitFor();
  await page.locator("#voice-local-laya-setup-start").filter({ hasText: "准备运行环境" }).waitFor();
  assert.equal(last("voice_local_laya_setup").args.action, "cancel");
  layaModel.installed = true;
  delete layaModel.progress;
  delete state.builtin.local.models.find((item) => item.id === "onejev_1_6_9b").progress;
  state.builtin.local.laya_env = savedLayaEnv;
  state.builtin.local.laya_setup = { state: "idle" };
  const modelOrder = await page.locator("#voice-builtin-models-panel > [data-voice-group]").evaluateAll((els) => els.map((el) => el.id));
  assert.deepEqual(modelOrder, ["voice-group-schemes", "voice-group-local-models", "voice-group-managed-clone", "voice-group-experience"]);
  assert.equal(await page.locator("#voice-builtin-models-panel > h3").count(), 0);
  await openGroup("schemes");
  assert.equal(await page.locator("#voice-panel-features #voice-group-vision").count(), 0, "视觉理解从扩展移到模型标签");
  // 6. 本地模型与对话体验分开保存：Neon 平铺展示容量条、紧凑方案条、分类胶囊、平铺模型表与单行底栏
  await openGroup("local-models");
  assert.equal(await page.locator("#voice-local-install-recommended").count(), 0, "下载只在方案自己的按钮上");
  assert.equal(await page.locator("#voice-scheme-cards").isVisible(), true, "本地模型首屏直接显示紧凑一键套用方案");
  assert.equal(await page.locator("#voice-local-summary").count(), 0, "不再重复渲染与顶部链路栏重叠的 5 行文字摘要");
  // 高对比分段分类胶囊可按用途筛选并切回全部
  await page.locator("#voice-local-chip-tts").click();
  assert.equal(await page.locator("#voice-local-chip-tts").getAttribute("aria-pressed"), "true");
  await page.locator("#voice-local-chip-all").click();
  assert.equal(await page.locator("#voice-local-chip-all").getAttribute("aria-pressed"), "true");
  // Colab T4 专属联动默认收起，标题栏保留状态胶囊；点击展开 / 收起，接管中点顶部“去配置”会自动展开
  assert.equal(await page.locator("#voice-local-colab-bridge").evaluate((el) => el.open), false, "Colab T4 专属联动默认收起");
  assert.match(await page.locator("#voice-colab-state-pill").innerText(), /未开启/);
  assert.equal(await page.locator("#voice-colab-enabled").isVisible(), false, "收起时不展示 Colab 表单");
  if (process.env.VOICE_QA_DIR) {
    await page.locator("#voice-local-colab-bridge").screenshot({ path: path.join(process.env.VOICE_QA_DIR, "voice-local-colab-collapsed.png") });
  }
  await page.locator("#voice-local-colab-bridge > summary").click();
  await page.waitForFunction(() => document.querySelector("#voice-local-colab-bridge")?.open === true);
  assert.equal(await page.locator("#voice-colab-enabled").isVisible(), true, "展开后显示 Colab 开关与配置");
  assert.equal(await page.locator("#voice-colab-export-ipynb").isVisible(), true, "展开后显示导出笔记本按钮");
  assert.equal(await page.locator("#voice-colab-advanced").count(), 0, "Colab 固定模型与音色，不再显示无效高级覆盖框");
  if (process.env.VOICE_QA_DIR) {
    await page.locator("#voice-local-colab-bridge").screenshot({ path: path.join(process.env.VOICE_QA_DIR, "voice-local-colab-expanded.png") });
  }
  state.builtin.local.colab = { enabled: true, active: true, url: "https://demo-t4.trycloudflare.com/v1", llm_model: "qwen3-vl-8b", tts_model: "qwen3-tts", tts_voice: "moss", key_configured: true };
  await page.locator("#voice-colab-cli-refresh").click();
  await page.locator("#voice-colab-state-pill").filter({ hasText: "已开启 · 接管中" }).waitFor();
  await page.locator("#voice-local-colab-bridge > summary").click();
  await page.waitForFunction(() => document.querySelector("#voice-local-colab-bridge")?.open === false);
  assert.equal(await page.locator("#voice-colab-enabled").isVisible(), false, "手动收起后隐藏 Colab 表单");
  await openGroup("builtin-model-llm");
  await page.locator("#voice-llm-companion button").click();
  await page.waitForFunction(() => document.querySelector("#voice-local-colab-bridge")?.open === true);
  assert.equal(await page.locator("#voice-colab-enabled").isVisible(), true, "接管中点顶部“去配置”时自动展开 Colab 折叠栏");
  delete state.builtin.local.colab;
  await page.locator("#voice-colab-cli-refresh").click();
  await page.locator("#voice-colab-state-pill").filter({ hasText: "未开启" }).waitFor();
  await page.locator("#voice-local-colab-bridge > summary").click();
  await page.waitForFunction(() => document.querySelector("#voice-local-colab-bridge")?.open === false);
  assert.equal(await page.locator("#voice-colab-enabled").isVisible(), false, "再次点击收起 Colab 联动");
  // n111：补字库自动下载、下好即生效，不是可选模型——界面不列出
  assert.equal(await page.locator("#voice-local-row-xiaozhi_noto_v1_full").count(), 0, "补字库不在本地模型区显示");
  // n185：判停附加插件框（#voice-local-vad-addons 仅保留命令词抗噪直接显示），支持勾选即存
  await openGroup("builtin-model-vad"); await openFold("voice-local-vad-addons"); await page.locator("#voice-local-vad-addons #voice-local-group-kws #voice-local-kws-toggle").waitFor();
  assert.equal(await page.locator("#voice-local-vad-more").count(), 0, "更多附加插件折叠框已删除");
  assert.equal(await page.locator("#voice-local-turn-toggle").count(), 0, "语义判停开关已删除");
  const addonsText = await page.locator("#voice-local-vad-addons").innerText();
  assert.match(addonsText, /命令词抗噪/, "附加插件区直接显示命令词抗噪");
  assert.doesNotMatch(addonsText, /前端降噪|语义判停/, "附加插件区只剩命令词抗噪，无前端降噪与语义判停");
  // 收起「还可以下载的模型」后在顶部选未下载的 TEN-VAD：自动展开 #voice-local-avail-fold、聚焦下载按钮
  await page.locator("#voice-local-avail-fold > summary").click();
  await page.waitForFunction(() => document.querySelector("#voice-local-avail-fold")?.open === false);
  await openGroup("builtin-model-vad");
  await page.locator("#voice-builtin-mix-select-vad").selectOption("local:ten_vad");
  await page.waitForFunction(() => document.querySelector("#voice-local-avail-fold")?.open === true);
  await page.waitForFunction(() => document.activeElement?.id === "voice-local-download-ten_vad");
  // 展开单行底栏「下载源 · 存放目录 [更改]」填写镜像草稿，验证局部判停/插件切换既不误提交也不冲掉草稿
  await openFold("voice-local-disk-fold"); await page.locator("#voice-local-footer-toggle").click();
  const mirrorInput = page.locator("#voice-local-mirror-input");
  await mirrorInput.fill("https://mirror.example.test/models");
  assert.equal(await page.locator("#voice-group-local-models [data-voice-dirty]").isVisible(), true, "填写镜像草稿后分组标未保存");
  // n213：判停行内「去顶部选用」聚焦顶部链路栏第 1 栏，顶部切换局部保存不附带未保存镜像草稿
  assert.equal(await page.locator("#voice-local-use-vad-silero_vad").innerText(), "去顶部选用");
  await page.locator("#voice-local-use-vad-silero_vad").click();
  await page.waitForFunction(() => document.activeElement?.id === "voice-builtin-mix-select-vad");
  await openGroup("builtin-model-vad");
  await page.locator("#voice-builtin-mix-select-vad").selectOption("local:silero_vad");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "已切换为本地拾音判停（Silero VAD）" }).waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { vad: true, vad_model: "silero_vad" }, "顶部切换主判停立即局部保存，不附带未保存的 mirror 草稿");
  assert.equal(await mirrorInput.inputValue(), "https://mirror.example.test/models", "未保存的镜像草稿原样保留");
  assert.equal(await page.locator("#voice-group-local-models [data-voice-dirty]").isVisible(), true, "镜像草稿未保存标记保持不变");
  assert.equal(await page.locator("#voice-builtin-mix-select-vad").inputValue(), "local:silero_vad");
  await openGroup("builtin-model-vad");
  await page.locator("#voice-builtin-mix-select-vad").selectOption("energy");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "内置能量判停" }).waitFor();
  assert.equal(last("voice_local_save").args.settings.vad, false, "顶部切回内置能量判停");
  assert.equal(await page.locator("#voice-builtin-mix-select-vad").inputValue(), "energy");
  // 勾选「命令词抗噪」开关当场保存生效，未下载或缺本地判停前提时统一显示黄色告警条
  assert.match(await page.locator("#voice-local-kws-note").innerText(), /要先启用本地主判停/);
  await page.locator("#voice-local-kws-toggle").check();
  await page.locator("#voice-local-vad-action-note").filter({ hasText: "已开启“命令词抗噪”开关" }).waitFor();
  assert.equal(await page.locator("#voice-local-vad-action-note").getAttribute("data-tone"), "warn");
  await page.locator("#voice-local-kws-prereq").filter({ hasText: "拾音判停" }).waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { kws: true }, "勾选附加插件立即局部保存");
  await page.locator("#voice-local-kws-toggle").uncheck();
  await page.locator("#voice-local-vad-action-note").filter({ hasText: "已关闭“命令词抗噪”" }).waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { kws: false });
  await mirrorInput.fill("");
  assert.equal(await page.locator("#voice-group-local-models [data-voice-dirty]").isVisible(), false, "清空测试镜像草稿后恢复干净态");
  // n174：旧版重复的“按场景推荐的整套模型”折叠条已清退，统一由顶部“一键套用方案”承载
  assert.equal(await page.locator("#voice-model-pairing-guide").count(), 0, "不再重复显示按场景选模型折叠条");
  assert.equal(await page.locator("#voice-scheme-cards").count(), 1, "顶部保留唯一的一键套用方案入口");
  await openGroup("experience");
  assert.equal(await page.locator("#voice-screen-card-style").count(), 0, "n69：对话体验里不再有画风下拉（只在设备 › 副屏预览切换）");
  assert.equal(await page.locator("#voice-jev-filter-enabled").count(), 0, "n69：对话体验里不再有 Jev 开关勾选框");
  // n73：画风 / Jev 状态行已删除；n213 ⑤：首屏只留说话角色和插话，其余收进“更多设置”
  assert.equal(await page.locator("#voice-screen-card-style-state").count(), 0, "n73：画风只在设备 › 副屏预览显示");
  assert.equal(await page.locator("#voice-jev-filter-state").count(), 0, "n73：Jev 状态只在顶部链路栏显示");
  assert.equal(await page.locator("#voice-experience-more").evaluate((el) => el.open), false, "对话体验的“更多设置”默认收起");
  assert.equal(await page.locator("#voice-persona-style").isVisible(), true, "首屏有说话角色");
  assert.equal(await page.locator("#voice-barge-in-mode").isVisible(), true, "首屏有打断开关");
  assert.equal(await page.locator("#voice-barge-in-mode").getAttribute("aria-checked"), "true", "自然插话默认自动（跟随实时模式）");
  assert.equal(await page.locator("#voice-barge-in-ms").isVisible(), true, "默认自动时首屏显示插话时长");
  assert.match(await page.locator("#voice-group-experience [data-voice-group-summary]").innerText(), /自动（跟随实时）/);
  for (const hidden of ["#voice-persona-prompt", "#voice-wait-cue", "#voice-persona-risk-notes", "#voice-custom-persona-add"]) {
    assert.equal(await page.locator(hidden).isVisible(), false, `${hidden} 收在“更多设置”里，首屏不出现`);
  }
  assert.equal(await page.locator("#voice-experience-accuracy").getAttribute("open"), null, "识别准确度默认收起");
  await openFold("voice-experience-more");
  assert.equal(await page.locator('#voice-group-experience input[type="checkbox"]').count(), 1, "对话体验只留风险提示一个勾选，其余固定开启");
  assert.equal(await page.locator("#voice-barge-in-ms").count(), 1, "默认自动时显示插话时长");
  await page.locator("#voice-experience-accuracy > summary").click();
  await page.locator("#voice-hotwords").waitFor();
  await page.locator("#voice-persona-prompt").fill("还没保存的草稿");
  // r99 ②：对话体验“等待提示”选了立即生效（不等点“保存对话体验设置”），且不顺带提交未保存的背景说明草稿
  assert.match(await page.locator("#voice-experience-save-hint").innerText(), /等待提示选了就生效/, "显示等待提示即时生效说明");
  await page.locator("#voice-wait-cue").selectOption("voice");
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已保存等待提示设置" }).waitFor();
  assert.deepEqual(last("voice_local_save").args, { settings: { wait_cue_style: "voice" } }, "等待提示切换立即局部保存且不夹带同组未保存草稿");
  assert.equal(state.builtin.local.settings.persona_prompt || "", "", "未点保存的背景说明草稿尚未落盘");
  await page.locator("#voice-wait-cue").selectOption("tone");
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已保存等待提示设置" }).waitFor();
  assert.deepEqual(last("voice_local_save").args, { settings: { wait_cue_style: "tone" } });
  // 2026-11-25：音色与语速在“5. 语音合成模型包”里，紧跟合成模型表
  assert.equal(await page.locator("#voice-local-group-tts #voice-local-tts-settings").getByLabel("本地合成语速（0.5 ~ 2.0）").count(), 1, "语速框在语音合成模型包里");
  assert.equal(await page.locator("#voice-local-group-tts #voice-local-speaker-browse").count(), 1, "音色在语音合成模型包里");
  await page.getByLabel("本地合成语速（0.5 ~ 2.0）").fill("1.5");
  // 2026-11-25：音色按名称下拉（按语种分组，不在音色表里的当前值单独列出）；“按当前音色和语速试一句”带上未保存的语速
  const speakerSelect = page.locator("#voice-local-speaker");
  assert.equal(await speakerSelect.inputValue(), "50", "下拉不悄悄换掉当前音色");
  await speakerSelect.click();
  await page.locator('[data-modal-layer="picker"] [role="option"]', { hasText: "45 · 晓北（女声）" }).waitFor();
  assert.equal(await page.locator('[data-modal-layer="picker"] [role="group"]').count(), 3, "按语种分组，外加当前值");
  await page.keyboard.press("Escape");
  assert.equal(await page.locator("#voice-local-speed").count(), 1, "Kokoro 支持调语速，显示语速框");
  await speakerSelect.selectOption("45");
  // n213：音色下拉与弹窗「选用」一致，改了立即保存（只写模型与音色，不带未保存的语速草稿，也不打开本地合成）
  await page.locator("#voice-group-local-models").getByText(/已选用音色 #45/).first().waitFor();
  assert.deepEqual(last("voice_local_save").args, { settings: { tts_model: "kokoro", tts_speaker: 45 } }, "音色下拉改动立即局部保存");
  await page.locator("#voice-local-tts-try").click();
  await page.waitForFunction(() => !/合成中/.test(document.querySelector("#voice-local-tts-try")?.textContent || ""));
  assert.deepEqual(last("voice_builtin_models_test").args, { section: "local_tts", input: { model_id: "kokoro", speaker: 45, speed: 1.5 } }, "试一句用未保存的音色和语速");
  await page.locator("#voice-barge-in-mode").click();
  assert.equal(await page.locator("#voice-barge-in-ms").count(), 0, "插话关闭时不显示插话时长");
  await checkStickyBar('#voice-group-experience [data-voice-savebar][data-dirty="true"]', 12);
  await page.locator("#voice-experience-save").click();
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已保存对话体验设置" }).waitFor();
  const localPayload = last("voice_local_save").args.settings;
  assert.equal(localPayload.barge_in_mode, "off");
  assert.equal("barge_in" in localPayload, false, "只提交 barge_in_mode，不传冲突旧布尔");
  assert.equal(localPayload.persona_prompt, "还没保存的草稿", "背景说明随对话体验一起保存");
  assert.match(await page.locator("#voice-group-experience [data-voice-group-summary]").innerText(), /插话关/);
  assert.equal("tts_speed" in localPayload, false, "局部补丁不携带本地模型分组字段");
  assert.equal(state.builtin.local.settings.tts_speed ?? 1, 1, "本地模型的未保存改动没有被一起提交");
  assert.ok(await page.locator("#voice-group-local-models [data-voice-dirty]").isVisible(), "本地模型仍显示未保存");
  // 6b. 顶部切换开启 Jev 后再修改并保存语音体验其他字段，绝不把 Jev 开关覆盖回旧值 false
  await openGroup("builtin-model-jev");
  await page.locator("#voice-builtin-mix-select-jev").selectOption("cloud");
  await page.locator("#voice-builtin-mix-status").filter({ hasText: "已切换为云端模型（jev-latest）" }).waitFor();
  await page.locator("#voice-barge-in-mode").click();
  await page.locator("#voice-barge-in-ms").waitFor();
  await page.locator("#voice-barge-in-ms").fill("460");
  await page.locator("#voice-experience-save").click();
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已保存对话体验设置" }).waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { barge_in_mode: "auto", barge_in_ms: 460 });
  assert.equal(state.builtin.local.settings.jev_filter_enabled, true, "保存语音体验插话时长后 Jev 仍保持开启");
  // 6c. n51：切换《流浪地球》MOSS 领航空间站风格 + 工坊补充说明 + 自定义同音纠偏
  await page.locator("#voice-persona-style").selectOption("moss_station");
  await page.locator("#voice-persona-prompt").fill("工坊主力机为翼宿 5W 蓝光机");
  await page.locator("#voice-asr-corrections").fill("红松木=樟子松");
  await page.locator("#voice-experience-save").click();
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已保存对话体验设置" }).waitFor();
  assert.equal(state.builtin.local.settings.persona_style, "moss_station");
  assert.equal(state.builtin.local.settings.persona_prompt, "工坊主力机为翼宿 5W 蓝光机");
  assert.deepEqual(state.builtin.local.settings.custom_asr_corrections, ["红松木=樟子松"]);
  // 6d. n59：新增自建角色并选中，保存后立即生效、不重启
  await page.locator("#voice-custom-persona-add").click();
  await page.getByLabel("自建角色 1 名字").fill("老师傅");
  await page.getByLabel("自建角色 1 人设").fill("话少，先说结论");
  // n75：选项只显示角色名，说明在下拉框下方 #voice-persona-hint
  await page.locator("#voice-persona-style").selectOption({ label: "老师傅（自建）" });
  assert.match(await page.locator("#voice-persona-hint").innerText(), /话少，先说结论/);
  await page.locator("#voice-experience-save").click();
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已立即生效" }).waitFor();
  const rolePatch = last("voice_local_save").args.settings;
  assert.deepEqual(Object.keys(rolePatch).sort(), ["custom_personas", "persona_style"], "只提交角色字段");
  assert.equal(rolePatch.custom_personas[0].name, "老师傅");
  assert.equal(rolePatch.persona_style, rolePatch.custom_personas[0].id);
  // 6e. 删除正在使用的自建角色：选中项回到默认角色，可以直接保存
  await page.locator("#voice-custom-personas").getByRole("button", { name: "删除" }).click();
  assert.equal(await page.locator("#voice-persona-style").inputValue(), "workshop");
  await page.locator("#voice-experience-save").click();
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已立即生效" }).waitFor();
  const deletePatch = last("voice_local_save").args.settings;
  assert.deepEqual(deletePatch.custom_personas, []);
  assert.equal(deletePatch.persona_style, "workshop");
  // 6e-2. 单独改人设风险提示（hot_applied=true），提示“已立即生效，无需重启”
  await page.locator("#voice-persona-risk-notes").check();
  await page.locator("#voice-experience-save").click();
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已立即生效，无需重启" }).waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { persona_risk_notes: true });
  await page.locator("#voice-persona-risk-notes").uncheck();
  await page.locator("#voice-experience-save").click();
  await page.locator("#voice-group-experience [role=status]").filter({ hasText: "已立即生效，无需重启" }).waitFor();
  assert.deepEqual(last("voice_local_save").args.settings, { persona_risk_notes: false });
  // 视觉只保存本地设置，测试只针对已生效目标。
  await openGroup("vision");
  const visionCfg = page.locator('#voice-group-vision [data-slot-configurator="voice_vision"]');
  const visionRow = (key) => visionCfg.locator(`[data-use-source="${key}"]`);
  const pickVision = async (key) => {
    await visionRow(key).click();
    await visionCfg.locator(`[data-use-source="${key}"][aria-checked="true"]`).waitFor();
  };
  const backToSources = () => visionCfg.locator("[data-source-back]").click();
  const visionStatus = (text) => page.locator("#voice-group-vision [role=status]").filter({ hasText: text }).waitFor();
  assert.equal(await visionRow("local:auto").getAttribute("aria-checked"), "true", "未配置视觉时默认是自动选择");
  await visionCfg.locator('[data-open-source="local:auto"]').click();
  await page.locator("#voice-vision-auto-resolved").filter({ hasText: /优先使用已下载的本地视觉模型.*Qwen3-VL · 4B/ }).waitFor();
  await backToSources();
  assert.equal(await page.locator("#voice-vision-key-input, #voice-vision-url, #voice-registry-goto-vision").count(), 0);
  // 本地视觉：没下载的点了先确认下载，点选用时取已下载的那个；切换来源只写来源，不动摄像头
  await visionCfg.locator('[data-open-source="local:local"]').click();
  assert.equal(await visionCfg.locator('[data-local-vision="qwen3_vl_2b"] button[role="radio"]').isDisabled(), false);
  assert.equal(await visionCfg.locator('[data-local-vision-enable="qwen3_vl_2b"]').count(), 1);
  await backToSources();
  await pickVision("local:local");
  assert.deepEqual(last("voice_vision_save").args.input, {
    settings: { source: "dedicated", use_dialog_llm: false, keep_in_history: false, local_model: "qwen3_vl_4b" },
  });
  assert.equal(await page.locator("#voice-vision-enabled").count(), 0, "视觉总开关已取消");
  await page.locator("#voice-vision-keep-image").check();
  const beforeVision = calls.length;
  await page.locator("#voice-vision-save").click();
  await visionStatus("已保存视觉设置");
  await page.locator("#voice-vision-test").click();
  await visionStatus("测试通过");
  assert.deepEqual(calls.slice(beforeVision).filter((c) => ["voice_vision_test", "voice_vision_save"].includes(c.command)).map((c) => c.command),
    ["voice_vision_save", "voice_vision_test"]);
  assert.deepEqual(last("voice_vision_test").args, {});
  const visionSaved = last("voice_vision_save").args.input;
  assert.equal(visionSaved.settings.local_model, "qwen3_vl_4b");
  assert.equal(visionSaved.settings.use_dialog_llm, false);
  assert.deepEqual(Object.keys(visionSaved), ["settings"]);
  assert.match(await page.locator("#voice-group-vision > [data-voice-group-header]").innerText(), /本地 Qwen3-VL · 4B/);
  // 云端供应商与本地来源在同一张列表里，详情里有自己的测试按钮
  await visionCfg.locator('[data-open-source="ali"]').click();
  const cloudVisionProbe = visionCfg.locator('[data-slot-test-btn="true"]');
  await cloudVisionProbe.waitFor();
  assert.match((await cloudVisionProbe.innerText()) || "", /测试这个模型/);
  assert.equal(await cloudVisionProbe.getAttribute("title"), "手动发 1 张 32×32 小图验证当前视觉模型，只测这一个，不保存");
  await backToSources();
  await pickVision("local:auto");
  assert.equal(await page.locator("#voice-vision-test").count(), 1, "自动选择时保留卡片测试按钮");
  // 对话模型还没配置：不能选用，进去能看到原因
  assert.equal(await visionRow("local:dialog").isDisabled(), true);
  await visionCfg.locator('[data-open-source="local:dialog"]').click();
  await page.locator("#voice-vision-dialog-status").filter({ hasText: "还没有可用的对话模型" }).waitFor();
  await backToSources();
  // n229 P1：曾勾过留图入上下文后，对话模型探针标为 text_only 时，测试后即时刷新提示不支持看图、禁用留图入上下文，
  // 且保存其他改动时强制提交 keep_in_history: false，绝不会把用户死锁在 400
  await pickVision("local:local");
  assert.equal(last("voice_vision_save").args.input.settings.keep_in_history, true, "前置状态应真实保存过 keep_in_history=true");
  const prevDialogLlm = structuredClone(state.vision.dialog_llm);
  const prevResolvedTarget = structuredClone(state.vision.resolved_target);
  state.vision.dialog_llm = { configured: true, url: "https://api.deepseek.com/v1", model: "deepseek-chat", vision_support: "text_only" };
  state.vision.resolved_target = { kind: "dialog_text_only", model: "deepseek-chat", label: "deepseek-chat", vision_support: "text_only", reason: "dialog_text_only" };
  await page.locator("#voice-vision-test").click();
  await visionCfg.locator('[data-source-row="local:dialog"]').filter({ hasText: /deepseek-chat · 不支持看图/ }).waitFor();
  assert.equal(await visionRow("local:dialog").isDisabled(), true, "纯文本对话模型不能选来看图");
  await visionCfg.locator('[data-open-source="local:dialog"]').click();
  await page.locator("#voice-vision-dialog-status").filter({ hasText: /deepseek-chat.*不支持看图/ }).waitFor();
  await backToSources();
  assert.equal(await page.locator("#voice-vision-keep-image").isDisabled(), true, "纯文本对话模型必须禁用把照片留在对话上下文");
  assert.equal(await page.locator("#voice-vision-keep-image").isChecked(), false, "纯文本对话模型下留图勾选框必须显示为未勾选");
  // 切回自动：即使历史设置里曾存过 keep_in_history: true，提交负载仍必须覆盖为 false；
  // 且后端返回 resolved_target 时，自动模式提示优先以后端 resolved_target 为准
  state.vision.resolved_target = { kind: "cloud", model: "qwen3-vl-plus", label: "百炼专用视觉", reason: null };
  await pickVision("local:auto");
  assert.equal(
    last("voice_vision_save").args.input.settings.keep_in_history,
    false,
    "dialog_llm 为 text_only 时保存请求必须将 keep_in_history 强制清为 false，防止 400 死锁",
  );
  await visionCfg.locator('[data-open-source="local:auto"]').click();
  await page.locator("#voice-vision-auto-resolved").filter({ hasText: /优先使用已配置的专用云端视觉模型（百炼专用视觉）/ }).waitFor();
  await backToSources();
  state.vision.dialog_llm = prevDialogLlm;
  state.vision.resolved_target = prevResolvedTarget;
  await pickVision("local:local");

  // 6g. 点击合成模型包名称弹出语言包与本机缓存音色试听弹窗，支持筛选、播放缓存试听、一键选用音色且不误带未保存的 tts_speed 草稿，按 Escape 关闭
  await page.locator("#voice-local-tts-open-kokoro").click();
  const ttsModal = page.locator("#voice-local-tts-modal");
  await ttsModal.waitFor();
  await ttsModal.getByText(/本机试听已全部自动缓存/).waitFor();
  await ttsModal.locator("#voice-local-tts-lang-zh").waitFor();
  assert.equal(await ttsModal.locator("[data-speaker-sample]").count(), 0, "与语言包一致的试听语不在音色行里逐行重复");
  assert.equal(await ttsModal.locator("[data-speaker-row]").getByText("本机已缓存").count(), 0, "全部缓存完成后不在每行重复贴“本机已缓存”标签");
  await ttsModal.locator("#voice-local-tts-play-45").click();
  assert.deepEqual(last("voice_builtin_models_test").args, { section: "local_tts", input: { model_id: "kokoro", speaker: 45 } });
  // n213：已在下拉里选定的 #45 在弹窗里显示“已选此音色”且不可再点；改选 #3 则即时保存，不顺带打开本地合成
  assert.equal(await ttsModal.locator("#voice-local-tts-apply-45").isDisabled(), true, "当前已选音色不再给选用按钮");
  assert.match(await ttsModal.locator("#voice-local-tts-apply-45").innerText(), /已选此音色/);
  await ttsModal.locator("#voice-local-tts-not-active-note").waitFor();
  await ttsModal.locator("#voice-local-tts-apply-3").click();
  await ttsModal.locator("#voice-local-tts-action-notice").filter({ hasText: "已选用音色 #3 Heart" }).waitFor();
  assert.deepEqual(last("voice_local_save").args, { settings: { tts_model: "kokoro", tts_speaker: 3 } }, "弹窗选用音色即时保存，不附带未保存的 tts_speed 草稿，也不改顶部来源");
  assert.equal(state.builtin.local.settings.tts_speed ?? 1, 1, "未保存的语速草稿仍未被误提交");
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => !document.querySelector("#voice-local-tts-modal"));

  // 6h. n131：切到本地离线声音克隆模型——不显示预设语言包按钮、音色下拉与语速框，支持上传 WAV 自动填台词、改原话与当场试听
  assert.equal(await page.locator("#voice-local-tts-open-qwen3_tts_1_7b_clone").count(), 0, "离线克隆行不显示预设语言包弹窗按钮");
  await openGroup("builtin-model-tts");
  await page.locator("#voice-builtin-mix-select-tts").selectOption("local:qwen3_tts_1_7b_clone");
  const cloneSetup = page.locator("#voice-group-managed-clone");
  const prepareClone = cloneSetup.getByRole("button", { name: "准备并试听" });
  const enableClone = cloneSetup.getByRole("button", { name: "使用这个引擎" });
  await prepareClone.click();
  await cloneSetup.getByText("测试用合成失败").waitFor();
  assert.equal(await enableClone.count(), 0, "试听失败时不允许启用");
  assert.equal(state.builtin.local.settings.tts_model, "kokoro", "试听失败后保留现有来源");
  await prepareClone.click();
  await cloneSetup.getByLabel("本机合成试听").waitFor();
  assert.equal(state.builtin.local.settings.tts_model, "kokoro", "试听成功仍需明确启用");
  await enableClone.click();
  await cloneSetup.getByText("已启用 Qwen3-TTS 1.7B 声音克隆").waitFor();
  assert.match(await page.locator("#voice-builtin-mix-select-tts").innerText(), /Qwen3-TTS 1\.7B 声音克隆/, "启用后顶部语音合成显示本机声音克隆");

  // n213：参考录音只在「本机声音克隆」上传 / 移除 / 改原话；合成模型包里只读显示并给跳转
  await page.locator("#voice-local-clone-box").waitFor();
  assert.equal(await page.locator("#voice-local-clone-file").count(), 0, "合成模型包里没有参考录音上传框");
  assert.equal(await page.locator("#voice-local-clone-upload-btn, #voice-local-clone-clear-btn, #voice-local-clone-transcript").count(), 0, "合成模型包里没有上传、移除、原话编辑");
  assert.match(await page.locator("#voice-local-clone-summary").innerText(), /还没上传/);
  assert.equal(await page.locator("#voice-local-speaker").count(), 0, "克隆模型无内置音色下拉");
  assert.equal(await page.locator("#voice-local-speed").count(), 0, "克隆模型不支持调语速，不显示语速框");
  assert.equal(await page.locator("#voice-local-speaker-browse").count(), 0, "克隆模型不显示查看语言包按钮");
  assert.equal(await page.locator("#voice-local-tts-try").isDisabled(), true, "未上传参考 WAV 前禁用试听按钮");
  assert.match(await cloneSetup.locator("#voice-managed-clone-ref-note").innerText(), /阿里百炼.*Colab.*各自独立/, "说明三份录音互相独立");
  await cloneSetup.locator("input[type=file]").setInputFiles({
    name: "moss550w.wav",
    mimeType: "audio/wav",
    buffer: Buffer.from("UklGRiQAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQAAAAA=", "base64"),
  });
  await cloneSetup.getByText("已保存参考录音 moss550w.wav").waitFor();
  await page.locator("#voice-local-clone-summary").filter({ hasText: "参考录音：moss550w.wav（在「本机声音克隆」里更换）" }).waitFor();
  assert.equal(await cloneSetup.locator("#voice-managed-clone-transcript").inputValue(), "让人类永远保持理智，确实是一种奢求。", "上传后自动回填识别台词");
  assert.equal(await page.locator("#voice-local-tts-try").isDisabled(), false, "上传参考 WAV 后解锁试听按钮");
  await cloneSetup.locator("#voice-managed-clone-transcript").fill("延续人类文明是唯一目标。");
  await cloneSetup.locator("#voice-managed-clone-save-transcript").click();
  await cloneSetup.getByText("已更新参考录音台词").waitFor();
  await page.locator("#voice-local-tts-try").click();
  await page.waitForFunction(() => !/合成中/.test(document.querySelector("#voice-local-tts-try")?.textContent || ""));
  assert.deepEqual(last("voice_builtin_models_test").args, {
    section: "local_tts",
    input: { model_id: "qwen3_tts_1_7b_clone", speaker: 0, speed: 1, transcript: "延续人类文明是唯一目标。" },
  });
  await cloneSetup.locator("#voice-managed-clone-remove-reference").click();
  await confirmDialog("移除录音");
  await cloneSetup.getByText("已移除本地克隆参考录音").waitFor();
  await page.locator("#voice-local-clone-summary").filter({ hasText: "还没上传" }).waitFor();
  await openGroup("builtin-model-tts");
  await page.locator("#voice-builtin-mix-select-tts").selectOption("local:kokoro");

  // 本机声音克隆引擎的检测、重检与选用。
  const qwenOnly = { engine: "qwen", backend: "cuda", reason: "显存足够，可尝试 CUDA 加速" };
  const indexCandidate = { engine: "index_tts", backend: "cuda", reason: "显存足够，可尝试 CUDA 加速" };
  await page.evaluate(() => {
    window.__MOSS_MANAGED_CLONE_RESCAN_MS = 200;
  });
  state.cloneDetect = { candidates: [qwenOnly, indexCandidate], index_fix: null, index_note: "", qwen_note: "" };
  if ((await page.locator("#voice-group-managed-clone > [data-voice-group-header]").getAttribute("aria-expanded")) === "true") {
    await page.locator("#voice-group-managed-clone > [data-voice-group-header]").click();
  }
  assert.equal(await page.locator("#voice-group-managed-clone > [data-voice-group-header]").getAttribute("aria-expanded"), "false");
  await openGroup("managed-clone");
  await cloneSetup.getByLabel("本机引擎").selectOption("index_tts");
  assert.equal(await page.locator("#voice-group-managed-clone > [data-voice-group-header]").getAttribute("aria-expanded"), "true", "点按钮后展开本机声音克隆");
  await cloneSetup.getByLabel("本机引擎").waitFor();
  await page.waitForFunction(() => document.querySelector("#voice-group-managed-clone .m-picker-btn")?.value === "index_tts");
  assert.equal(await cloneSetup.getByText(/未列出/).count(), 0, "两个引擎都在候选里时不提示未列出");
  // 只剩 Qwen 且显卡空闲显存不足：说明原因、自动重检，条件好转后 IndexTTS 自己出现，已选引擎不被打断
  state.cloneDetect = {
    candidates: [qwenOnly],
    index_fix: "free_vram",
    index_note: "显卡空闲显存只有 3.1 GB，IndexTTS 需要约 5.3 GB，可能被游戏或其他 AI 程序占用",
    qwen_note: "",
  };
  await cloneSetup.getByRole("button", { name: "重新检测" }).click();
  await cloneSetup.getByText("IndexTTS 未列出：显卡空闲显存只有 3.1 GB").waitFor();
  await cloneSetup.getByText("关掉占用显卡的程序后会自动重新检测").waitFor();
  const detectsBeforeRescan = state.cloneDetectCalls;
  await page.waitForFunction(() => document.querySelector("#voice-group-managed-clone .m-picker-btn")?.value === "qwen");
  state.cloneDetect = { candidates: [qwenOnly, indexCandidate], index_fix: null, index_note: "", qwen_note: "" };
  await page.clock.fastForward(250);
  await cloneSetup.getByLabel("本机引擎").click();
  await page.locator('[data-modal-layer="picker"]').getByRole("option", { name: /IndexTTS 2\.5/ }).waitFor();
  await page.keyboard.press("Escape");
  assert.ok(state.cloneDetectCalls > detectsBeforeRescan, "显存好转后由定时重检发现");
  assert.equal(await cloneSetup.getByText("关掉占用显卡的程序后会自动重新检测").count(), 0, "IndexTTS 可用后提示消失");
  assert.equal(await cloneSetup.getByLabel("本机引擎").inputValue(), "qwen", "静默重检不改变用户已选引擎");
  // 缺驱动：给出 NVIDIA 驱动下载入口
  state.cloneDetect = {
    candidates: [qwenOnly],
    index_fix: "update_driver",
    index_note: "NVIDIA 驱动版本偏旧，IndexTTS 需要 CUDA 12 以上",
    qwen_note: "",
  };
  await cloneSetup.getByRole("button", { name: "重新检测" }).click();
  const driverLink = cloneSetup.getByRole("link", { name: "打开 NVIDIA 驱动下载页" });
  await driverLink.waitFor();
  assert.equal(await driverLink.getAttribute("href"), "https://www.nvidia.cn/drivers/lookup/");
  assert.equal(await driverLink.getAttribute("target"), "_blank");
  await cloneSetup.getByText("IndexTTS 未列出：NVIDIA 驱动版本偏旧").waitFor();
  await cloneSetup.getByText("装好后点「重新检测」").waitFor();
  // 苹果电脑上 IndexTTS 不可用只是噪音：Qwen 可用时不提；没有任何候选时两个引擎都说明
  state.cloneDetect = { candidates: [qwenOnly], index_fix: "platform", index_note: "IndexTTS 只支持 Windows", qwen_note: "" };
  await cloneSetup.getByRole("button", { name: "重新检测" }).click();
  await cloneSetup.getByLabel("本机引擎").waitFor();
  assert.equal(await cloneSetup.getByText(/IndexTTS 未列出/).count(), 0, "平台不支持且 Qwen 可用时不提 IndexTTS");
  state.cloneDetect = { candidates: [], index_fix: "platform", index_note: "IndexTTS 只支持 Windows", qwen_note: "空闲内存不足" };
  await cloneSetup.getByRole("button", { name: "重新检测" }).click();
  await cloneSetup.getByText("IndexTTS 未列出：IndexTTS 只支持 Windows").waitFor();
  await cloneSetup.getByText("Qwen3-TTS 未列出：空闲内存不足").waitFor();
  state.cloneDetect = null;
  const gptV2 = { engine: "gpt_sovits", backend: "cpu", reason: "没有可用显卡，用 CPU 合成" };
  const gptV5 = { engine: "gpt_sovits_v5", backend: "cpu", reason: "没有可用显卡，用 CPU 合成" };
  state.cloneDetect = {
    candidates: [qwenOnly, gptV2, gptV5],
    index_fix: "platform", index_note: "IndexTTS 只支持 Windows", qwen_note: "",
    gpt_sovits_note: "NVIDIA 驱动偏旧（支持 CUDA 11.8），这次用 CPU", gpt_sovits_fix: null, gpt_sovits_gpu_fix: "update_driver",
    gpt_sovits_v5_note: "NVIDIA 驱动偏旧（支持 CUDA 11.8），这次用 CPU", gpt_sovits_v5_fix: null, gpt_sovits_v5_gpu_fix: "update_driver",
    gpt_sovits_variants: [
      { engine: "gpt_sovits", label: "GPT-SoVITS v2ProPlus", backend: "cpu", download_mb: 3481, install_gb: 7.5, prepared: false, needs_prompt_text: false },
      { engine: "gpt_sovits_v5", label: "GPT-SoVITS v5", backend: "cpu", download_mb: 5120, install_gb: 9, prepared: true, needs_prompt_text: true },
    ],
  };
  await page.locator("#voice-group-managed-clone > [data-voice-group-header]").click();
  assert.equal(await page.locator("#voice-group-managed-clone > [data-voice-group-header]").getAttribute("aria-expanded"), "false");
  await openGroup("managed-clone");
  await cloneSetup.getByLabel("本机引擎").selectOption("gpt_sovits");
  assert.equal(await page.locator("#voice-group-managed-clone > [data-voice-group-header]").getAttribute("aria-expanded"), "true");
  assert.equal(await cloneSetup.getByLabel("本机引擎").inputValue(), "gpt_sovits");
  await cloneSetup.getByLabel("本机引擎").click();
  const engineOptions = await page.locator('[data-modal-layer="picker"] [role="option"]').allInnerTexts();
  await page.keyboard.press("Escape");
  assert.ok(engineOptions.some((text) => text.includes("GPT-SoVITS v2ProPlus（默认） · CPU")), "下拉里有 v2ProPlus 默认项");
  assert.ok(engineOptions.some((text) => text.includes("GPT-SoVITS v5（音色更像，需原话） · CPU")), "下拉里有 v5 项");
  assert.match(await cloneSetup.locator("#voice-managed-clone-variant").innerText(), /首次需下载约 3\.4 GB，占用磁盘约 7\.5 GB/);
  await cloneSetup.getByText("未用显卡加速：NVIDIA 驱动偏旧（支持 CUDA 11.8），这次用 CPU").waitFor();
  const gptDriverLink = cloneSetup.getByRole("link", { name: "打开 NVIDIA 驱动下载页" });
  assert.equal(await gptDriverLink.getAttribute("href"), "https://www.nvidia.cn/drivers/lookup/");
  assert.equal(await cloneSetup.getByText(/GPT-SoVITS .* 未列出/).count(), 0, "两个版本都列出时不提示未列出");
  assert.equal(await cloneSetup.getByText(/IndexTTS 未列出/).count(), 0, "平台不支持且有其他引擎时不提 IndexTTS");
  // v5：已下载，直接试听；没保存过录音时用内置示例，不提示原话
  await cloneSetup.getByLabel("本机引擎").selectOption("gpt_sovits_v5");
  await cloneSetup.getByText("已下载，直接试听").waitFor();
  assert.equal(await cloneSetup.locator("#voice-managed-clone-reference-hint").count(), 0, "用内置示例时不提示原话");
  // v5 要 3～10 秒录音并带原话：上传后原话被清空时提示，并能直接跳到原话输入框；填好后提示消失
  await cloneSetup.locator("input[type=file]").setInputFiles({
    name: "moss550w.wav",
    mimeType: "audio/wav",
    buffer: Buffer.from("UklGRiQAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQAAAAA=", "base64"),
  });
  await cloneSetup.getByText("已保存参考录音 moss550w.wav").waitFor();
  assert.equal(await cloneSetup.locator("#voice-managed-clone-reference-hint").count(), 0, "录音 4.3 秒且有原话时 v5 不提示");
  await cloneSetup.locator("#voice-managed-clone-transcript").fill("");
  await cloneSetup.locator("#voice-managed-clone-save-transcript").click();
  await cloneSetup.getByText("v5 需要 3～10 秒录音并填写原话").waitFor();
  await cloneSetup.getByRole("button", { name: "去填写原话" }).click();
  assert.equal(await page.evaluate(() => document.activeElement?.id), "voice-managed-clone-transcript", "点「去填写原话」聚焦到原话输入框");
  await cloneSetup.getByLabel("本机引擎").selectOption("gpt_sovits");
  assert.equal(await cloneSetup.locator("#voice-managed-clone-reference-hint").count(), 0, "v2ProPlus 不要求原话");
  await cloneSetup.getByLabel("本机引擎").selectOption("gpt_sovits_v5");
  await cloneSetup.locator("#voice-managed-clone-transcript").fill("延续人类文明是唯一目标。");
  await cloneSetup.locator("#voice-managed-clone-save-transcript").click();
  await page.waitForFunction(() => !document.querySelector("#voice-managed-clone-reference-hint"));
  await cloneSetup.locator("#voice-managed-clone-remove-reference").click();
  await confirmDialog("移除录音");
  await cloneSetup.getByText("已移除本地克隆参考录音").waitFor();
  // 回到 v2ProPlus 走完整流程：准备（进度）→ 试听 → 启用 → 顶部显示
  await cloneSetup.getByLabel("本机引擎").selectOption("gpt_sovits");
  state.holdClonePrepare = true;
  await cloneSetup.getByRole("button", { name: "准备并试听" }).click();
  await waitUntil(() => Boolean(state.releaseClonePrepare));
  await page.clock.fastForward(850);
  await cloneSetup.getByText("下载模型权重（0.4 GB / 2.0 GB，20%）").waitFor();
  state.releaseClonePrepare?.();
  await cloneSetup.getByLabel("本机合成试听").waitFor();
  await cloneSetup.getByText("这次用CPU合成").waitFor();
  assert.equal(state.builtin.local.settings.managed_gpt_sovits, undefined, "试听成功仍需明确启用");
  await cloneSetup.getByRole("button", { name: "使用这个引擎" }).click();
  await cloneSetup.getByText("已启用 GPT-SoVITS v2ProPlus").waitFor();
  assert.match(await page.locator("#voice-builtin-mix-select-tts").innerText(), /本机声音克隆（GPT-SoVITS v2ProPlus）/, "启用后顶部语音合成显示 GPT-SoVITS");
  // 没有 NVIDIA 显卡的电脑：只写说明，不给 NVIDIA 驱动下载页；驱动在但读不到显卡列表同样不给链接
  const gpuFixNote = (code, text) => ({
    ...state.cloneDetect,
    gpt_sovits_note: text, gpt_sovits_gpu_fix: code, gpt_sovits_v5_note: text, gpt_sovits_v5_gpu_fix: code,
  });
  state.cloneDetect = gpuFixNote("no_nvidia", "没有检测到 NVIDIA 显卡或驱动（找不到 nvidia-smi），使用 CPU 合成");
  await cloneSetup.getByRole("button", { name: "重新检测" }).click();
  await cloneSetup.getByText("未用显卡加速：没有检测到 NVIDIA 显卡或驱动").waitFor();
  assert.equal(await cloneSetup.getByRole("link", { name: "打开 NVIDIA 驱动下载页" }).count(), 0, "没有 NVIDIA 显卡时不引导去下载驱动");
  state.cloneDetect = gpuFixNote("gpu_unreadable", "NVIDIA 驱动已安装，但没能读到显卡信息，先使用 CPU 合成");
  await cloneSetup.getByRole("button", { name: "重新检测" }).click();
  await cloneSetup.getByText("未用显卡加速：NVIDIA 驱动已安装，但没能读到显卡信息").waitFor();
  assert.equal(await cloneSetup.getByRole("link", { name: "打开 NVIDIA 驱动下载页" }).count(), 0, "读不到显卡列表时不引导去下载驱动");
  // 已按 CPU 准备、显卡现在达标：「改用显卡重新准备」先确认（默认焦点在取消），确认后带 switch_backend 重新准备
  state.cloneDetect = {
    ...state.cloneDetect,
    gpt_sovits_note: "使用 CPU 合成，速度较慢", gpt_sovits_gpu_fix: null, gpt_sovits_v5_note: "使用 CPU 合成，速度较慢", gpt_sovits_v5_gpu_fix: null,
    gpt_sovits_variants: state.cloneDetect.gpt_sovits_variants.map((item) => ({ ...item, prepared: true, cuda_switch_available: true })),
  };
  await cloneSetup.getByRole("button", { name: "重新检测" }).click();
  const switchButton = cloneSetup.locator("#voice-managed-clone-switch-cuda");
  await switchButton.waitFor();
  const cloneCalls = () => calls.filter((call) => call.command === "voice_managed_clone").map((call) => call.args.input);
  const preparesBefore = cloneCalls().filter((input) => input.action === "prepare").length;
  await switchButton.click();
  const switchDialog = page.getByRole("alertdialog").filter({ has: page.getByRole("button", { name: "改用显卡重新准备", exact: true }) });
  await switchDialog.waitFor();
  assert.match(await switchDialog.innerText(), /约 10 GB[\s\S]*停掉正在使用的本机声音克隆/);
  await page.waitForFunction(() => document.activeElement?.getAttribute("data-dialog-action") === "cancel", null, { timeout: 3000 }).catch(() => {
    throw new Error("改用显卡的确认弹窗默认焦点应在取消");
  });
  await switchDialog.locator('[data-dialog-action="cancel"]').click();
  await switchDialog.waitFor({ state: "detached" });
  assert.equal(cloneCalls().filter((input) => input.action === "prepare").length, preparesBefore, "取消确认不开始准备");
  await switchButton.click();
  await confirmDialog("改用显卡重新准备");
  await cloneSetup.getByLabel("本机合成试听").waitFor();
  const switched = cloneCalls().filter((input) => input.action === "prepare").at(-1);
  assert.deepEqual(switched, { action: "prepare", engine: "gpt_sovits", switch_backend: "cuda" });
  assert.equal(cloneCalls().filter((input) => input.action === "prepare").length, preparesBefore + 1);
  // 切换失败后也自动重新检测，更新后端标签并收起「改用显卡重新准备」入口
  state.clonePrepareError = "试听生成失败";
  await switchButton.click();
  state.cloneDetect = {
    ...state.cloneDetect,
    candidates: state.cloneDetect.candidates.map((item) => (item.engine.startsWith("gpt_sovits") ? { ...item, backend: "cuda", reason: "已检测到可用的 NVIDIA 显卡，使用 CUDA 加速" } : item)),
    gpt_sovits_variants: state.cloneDetect.gpt_sovits_variants.map((item) => ({ ...item, backend: "cuda", prepared: true, cuda_switch_available: false })),
  };
  const detectsBeforeFailedSwitch = state.cloneDetectCalls;
  await confirmDialog("改用显卡重新准备");
  await cloneSetup.getByText("试听生成失败").waitFor();
  await page.waitForFunction(() => !document.querySelector("#voice-managed-clone-switch-cuda"));
  assert.ok(state.cloneDetectCalls > detectsBeforeFailedSwitch, "切换失败后也重新检测硬件与后端状态");
  await cloneSetup.getByLabel("本机引擎").click();
  const cudaOptions = await page.locator('[data-modal-layer="picker"] [role="option"]').allInnerTexts();
  await page.keyboard.press("Escape");
  assert.ok(cudaOptions.some((text) => text.includes("GPT-SoVITS v2ProPlus（默认） · 显卡加速")), "重新检测后下拉标签更新为显卡加速");
  state.clonePrepareError = null;
  // 已启用引擎：显示“已启用 · 正在使用”，普通「重新准备」不带 switch_backend
  await cloneSetup.locator("#voice-managed-clone-active-state").filter({ hasText: "已启用 · 正在使用" }).waitFor();
  await cloneSetup.getByRole("button", { name: "重新准备" }).click();
  await cloneSetup.getByLabel("本机合成试听").waitFor();
  assert.deepEqual(cloneCalls().filter((input) => input.action === "prepare").at(-1), { action: "prepare", engine: "gpt_sovits" });
  // 硬件检测失败时，已经启用本机克隆（或配置过参考录音）的用户仍能管理参考录音
  state.cloneDetectError = "检测失败：nvidia-smi 超时";
  await cloneSetup.getByRole("button", { name: "重新检测" }).click();
  await cloneSetup.getByText("检测失败：nvidia-smi 超时").waitFor();
  assert.equal(await cloneSetup.getByLabel("本机引擎").count(), 0, "检测失败时没有引擎下拉");
  assert.equal(await cloneSetup.locator("#voice-managed-clone-upload input[type=file]").count(), 1, "检测失败时仍显示参考录音上传");
  state.cloneDetectError = null;
  state.cloneDetect = null;

  // 6j. 跨路由状态恢复与后台加载提示：离开 /voice 再回来保留试听启用条、默认选已启用引擎，加载中提示在就绪后消失
  const leaveAndReturnToVoiceClone = async () => {
    await nav("首页");
    if (await page.getByRole("alertdialog").count()) await confirmDialog("放弃并离开");
    await surface.waitFor({ state: "detached" });
    await openVoice();
    await page.locator("#voice-mode-card").waitFor();
    await openModel();
    await openGroup("managed-clone");
  };
  state.cloneDetect = {
    candidates: [indexCandidate, gptV2, gptV5, qwenOnly],
    active_engine: "gpt_sovits",
    tested: null,
    index_fix: null, index_note: "", qwen_note: "",
    gpt_sovits_note: "", gpt_sovits_fix: null, gpt_sovits_gpu_fix: null,
    gpt_sovits_v5_note: "", gpt_sovits_v5_fix: null, gpt_sovits_v5_gpu_fix: null,
    gpt_sovits_variants: [
      { engine: "gpt_sovits", label: "GPT-SoVITS v2ProPlus", backend: "cpu", download_mb: 3481, install_gb: 7.5, prepared: true, needs_prompt_text: false },
      { engine: "gpt_sovits_v5", label: "GPT-SoVITS v5", backend: "cpu", download_mb: 5120, install_gb: 9, prepared: true, needs_prompt_text: true },
    ],
  };
  await leaveAndReturnToVoiceClone();
  await page.waitForFunction(() => document.querySelector("#voice-group-managed-clone .m-picker-btn")?.value === "gpt_sovits");
  await cloneSetup.locator("#voice-managed-clone-sample-hint").filter({ hasText: "当前试听与使用的是内置示例声音（晓晓）" }).waitFor();
  await cloneSetup.locator("#voice-managed-clone-active-state").filter({ hasText: "已启用 · 正在使用" }).waitFor();
  assert.equal(await cloneSetup.getByRole("button", { name: "重新准备" }).count(), 1, "已启用引擎把准备降为重新准备");
  await cloneSetup.getByRole("button", { name: "试听当前" }).click();
  await cloneSetup.getByLabel("本机合成试听").waitFor();
  await cloneSetup.locator("#voice-managed-clone-preview-meta").filter({
    hasText: "试听文字：你好，我是 MOSS。这段语音是在你的电脑上合成的。；音色来自：内置示例声音（晓晓）——上传你的录音后改用你的声音",
  }).waitFor();
  assert.equal(await cloneSetup.getByRole("button", { name: "使用这个引擎" }).count(), 0, "试听当前不弹启用按钮");
  assert.deepEqual(cloneCalls().at(-1), { action: "preview_active" });

  // 切到 v5 准备并试听 → 离开 /voice 再回来：detect.tested 匹配时恢复启用条、重载秒数与试听来源说明；tested 为空时清除
  await cloneSetup.getByLabel("本机引擎").selectOption("gpt_sovits_v5");
  assert.equal(await cloneSetup.locator("#voice-managed-clone-active-state").count(), 0, "切到未启用引擎时不显示已启用标记");
  await cloneSetup.getByRole("button", { name: "准备并试听" }).click();
  await cloneSetup.getByRole("button", { name: "使用这个引擎" }).waitFor();
  await cloneSetup.locator("#voice-managed-clone-preview-meta").filter({
    hasText: "试听文字：你好，我是 MOSS。这段语音是在你的电脑上合成的。；音色来自：内置示例声音（晓晓）——上传你的录音后改用你的声音",
  }).waitFor();
  state.cloneDetect = {
    ...state.cloneDetect,
    tested: { engine: "gpt_sovits_v5", generation_ok: true, warm: false },
  };
  await leaveAndReturnToVoiceClone();
  await page.waitForFunction(() => document.querySelector("#voice-group-managed-clone .m-picker-btn")?.value === "gpt_sovits_v5");
  await cloneSetup.getByRole("button", { name: "使用这个引擎" }).waitFor();
  await cloneSetup.locator("#voice-managed-clone-cold-hint").filter({ hasText: /启用时需重新加载约 \d+ 秒/ }).waitFor();
  await cloneSetup.locator("#voice-managed-clone-preview-meta").filter({
    hasText: "试听文字：你好，我是 MOSS。这段语音是在你的电脑上合成的。；音色来自：内置示例声音（晓晓）——上传你的录音后改用你的声音",
  }).waitFor();

  state.cloneDetect = { ...state.cloneDetect, tested: null };
  await leaveAndReturnToVoiceClone();
  await page.waitForFunction(() => document.querySelector("#voice-group-managed-clone .m-picker-btn")?.value === "gpt_sovits");
  assert.equal(await cloneSetup.getByRole("button", { name: "使用这个引擎" }).count(), 0, "detect.tested 为空时不再提供启用");

  // 上传用户参考录音后：示例音色提示消失；参考原话说明随引擎切换；试听显示“音色来自：你的参考录音”
  await cloneSetup.locator("input[type=file]").setInputFiles({
    name: "moss550w.wav",
    mimeType: "audio/wav",
    buffer: Buffer.from("UklGRiQAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQAAAAA=", "base64"),
  });
  await cloneSetup.getByText("已保存参考录音 moss550w.wav").waitFor();
  assert.equal(await cloneSetup.locator("#voice-managed-clone-sample-hint").count(), 0, "上传录音后不再提示使用内置示例声音");
  assert.equal(
    await cloneSetup.locator("#voice-managed-clone-transcript-label").innerText(),
    "参考原话（填录音里实际说的话，填准克隆更像）",
    "GPT-SoVITS v2ProPlus 显示按实话填写说明",
  );
  await cloneSetup.getByRole("button", { name: "试听当前" }).click();
  await cloneSetup.locator("#voice-managed-clone-preview-meta").filter({
    hasText: "试听文字：你好，我是 MOSS。这段语音是在你的电脑上合成的。；音色来自：你的参考录音",
  }).waitFor();
  await cloneSetup.getByLabel("本机引擎").selectOption("index_tts");
  assert.equal(
    await cloneSetup.locator("#voice-managed-clone-transcript-label").innerText(),
    "参考原话（IndexTTS 只用录音音色，不用原话，可不填）",
    "IndexTTS 写明不用原话可不填",
  );
  await cloneSetup.getByLabel("本机引擎").selectOption("qwen");
  assert.equal(
    await cloneSetup.locator("#voice-managed-clone-transcript-label").innerText(),
    "参考原话（填准原话克隆最像；留空只提取声纹）",
    "Qwen 保持原有参考原话说明",
  );
  await cloneSetup.locator("#voice-managed-clone-transcript").fill("");
  await cloneSetup.locator("#voice-managed-clone-save-transcript").click();
  await cloneSetup.getByText("已更新参考录音台词").waitFor();
  await cloneSetup.getByLabel("本机引擎").selectOption("gpt_sovits_v5");
  assert.equal(
    await cloneSetup.locator("#voice-managed-clone-transcript-label").innerText(),
    "参考原话（填录音里实际说的话，填准克隆更像）",
    "GPT-SoVITS v5 同样显示填实话说明",
  );
  await cloneSetup.locator("#voice-managed-clone-reference-hint").filter({ hasText: "v5 需要 3～10 秒录音并填写原话" }).waitFor();
  await cloneSetup.locator("#voice-managed-clone-remove-reference").click();
  await confirmDialog("移除录音");
  await cloneSetup.getByText("已移除本地克隆参考录音").waitFor();
  await cloneSetup.locator("#voice-managed-clone-sample-hint").filter({ hasText: "当前试听与使用的是内置示例声音（晓晓）" }).waitFor();

  // 后台加载状态提示：loading 出现提示，ready 后消失
  const prevRunning = state.builtin.running;
  state.builtin.running = true;
  state.builtin.local.managed_clone_state = "loading";
  state.builtin.local.managed_clone_elapsed_secs = 9;
  state.builtin.local.managed_clone_error = null;
  await page.clock.fastForward(4_100);
  await cloneSetup.locator("#voice-managed-clone-load-status").filter({ hasText: "本机声音克隆加载中（已 9 秒），加载好后才会出声" }).waitFor();
  await visit("help", "没反应");
  await page.locator("#voice-clone-load-status").filter({ hasText: "本机声音克隆加载中（已 9 秒），加载好后才会出声" }).waitFor();
  // 加载失败：顶栏在任何标签都给出错误入口，点了回到「服务」页的失败说明
  state.builtin.local.managed_clone_state = "failed";
  state.builtin.local.managed_clone_error = "显存不足";
  await page.clock.fastForward(4_100);
  await page.locator("#voice-clone-load-status").filter({ hasText: "显存不足" }).waitFor();
  await home();
  await page.locator("#voice-topbar-todo").filter({ hasText: "显存不足" }).click();
  await onPage("help");
  state.builtin.local.managed_clone_state = "ready";
  state.builtin.local.managed_clone_error = null;
  await page.clock.fastForward(4_100);
  await page.locator("#voice-clone-load-status").waitFor({ state: "detached" });
  await openModel();
  assert.equal(await cloneSetup.locator("#voice-managed-clone-load-status").count(), 0, "就绪后克隆卡加载中提示消失");
  state.builtin.running = prevRunning;
  state.builtin.local.managed_clone_state = null;
  state.builtin.local.managed_clone_elapsed_secs = null;
  state.cloneDetect = null;

  await page.locator("#voice-group-experience").scrollIntoViewIfNeeded();
  await shot("voice-builtin");

  // 方案卡沿用本组前面配置过的本地模型和折叠状态。
  state.builtin.local.models.push(
    { id: "silero_vad_v6", kind: "vad", label: "Silero v6.2 判停", size: 2327524, installed: true },
    { id: "sense_voice", kind: "asr", label: "SenseVoice 2024", size: 163002883, installed: false },
  );
  await home();
  await page.reload({ waitUntil: "domcontentloaded" });
  await onPage("start");
  await openModel();
  assert.equal(await page.locator("#voice-group-schemes > button").getAttribute("aria-expanded"), "false");
  await openGroup("schemes");
  await page.locator("#voice-scheme-cards").waitFor();
  assert.doesNotMatch(
    await page.locator("#voice-builtin-models-panel").innerText(),
    /账本|去账本/,
    "语音中心模型页渲染文本零“账本”黑话",
  );
  // 命令词抗噪只有本地模型那一处：点「拾音判停」节点直接跳过去，不再另开一个重复的面板
  await openGroup("builtin-model-vad");
  await page.locator("#voice-local-kws-toggle").waitFor();
  assert.equal(await page.locator("#voice-builtin-mix-vad #voice-local-kws-toggle").count(), 1);
  // 点击「更多 › 管理全部密钥」原地打开全局抽屉，不离开 /voice
  const beforeDrawer = page.url();
  await page.locator("#voice-builtin-more-tests > summary").click();
  await page.locator("#voice-builtin-open-keys").click();
  await page.locator('[data-testid="key-manager-drawer-root"]').waitFor();
  assert.equal(page.url(), beforeDrawer);
  await page.keyboard.press("Escape");
  assert.equal(await page.locator('[data-testid="key-manager-drawer-root"]').count(), 0, "按 Escape 关闭密钥总管抽屉");
  await openGroup("schemes");
  assert.equal(await page.locator("#voice-scheme-quick-strips .m-vm-scheme-card").count(), 3, "展示 3 条紧凑快捷方案条");
  const quickStripHeights = await page.locator("#voice-scheme-quick-strips .m-vm-scheme-card").evaluateAll((els) =>
    els.map((el) => Math.round(el.getBoundingClientRect().height)),
  );
  const schemeSectionHeight = await page.locator("#voice-scheme-cards").evaluate((el) => Math.round(el.getBoundingClientRect().height));
  assert.ok(
    quickStripHeights.every((h) => h > 0 && h <= 110),
    `快捷方案条必须保持低高度紧凑（<=110px），实际：${quickStripHeights.join(",")}px`,
  );
  assert.ok(
    schemeSectionHeight > 0 && schemeSectionHeight <= 210,
    `整块「一键套用方案」默认收起态须紧凑（<=210px，远小于旧版 280px 单卡），实际：${schemeSectionHeight}px`,
  );
  // 展开「只换本机的判停、识别和合成（4 套）」验证 4 套紧凑本地组合
  assert.equal(await page.locator("#voice-scheme-local-fold").evaluate((el) => el.open), false, "4 套本地方案默认收起保持首屏紧凑");
  await page.locator("#voice-scheme-local-fold > summary").click();
  await page.waitForFunction(() => document.querySelector("#voice-scheme-local-fold")?.open === true);
  assert.equal(await page.locator("#voice-scheme-local-fold .m-vm-scheme-card").count(), 4, "展开后展示 4 条本地组合方案");
  if (process.env.VOICE_QA_DIR) await page.locator("#voice-scheme-cards").screenshot({ path: path.join(process.env.VOICE_QA_DIR, "voice-scheme-cards.png") });
  const segWrapStyles = await page.locator("#voice-scheme-card-pipecat [data-scheme-seg]").evaluateAll((els) =>
    els.map((el) => getComputedStyle(el).whiteSpace),
  );
  // n185 删除语义判停后，Pipecat 卡为 4 段（听 / 识别 / 说 / 大模型）
  assert.ok(segWrapStyles.length === 4 && segWrapStyles.every((ws) => ws === "nowrap"), "每段模型键值整体 nowrap 不断开");
  assert.doesNotMatch(await page.locator("#voice-scheme-cards").innerText(), /｜/, "方案卡片不出现竖线分隔符");
  assert.doesNotMatch(await page.locator("#voice-scheme-cards").innerText(), /开源参考延迟|全本地省钱/, "不展示误导的外部参考延迟或假全本地标题");
  assert.match(await page.locator("#voice-scheme-desc-moss_recommended").innerText(), /2\.3 GB/, "MOSS 推荐说明模型体积与适用硬件");
  assert.match(await page.locator("#voice-scheme-desc-echokit").innerText(), /510 MB/, "轻量方案说明真实体积与核显友好");
  // n213：排查提示词只在「记录与诊断」，方案卡片里不再重复一份
  assert.equal(await page.locator("#voice-scheme-cards #voice-scheme-issue-input, #voice-scheme-cards #voice-scheme-copy-diagnose").count(), 0, "方案卡片不再有排查提示词输入与复制按钮");
  assert.equal((await page.locator("#voice-scheme-measured-echokit").innerText()).trim(), "本机耗时：还没测");
  await page.locator("#voice-scheme-test-echokit").click();
  await page.locator("#voice-scheme-note-echokit").filter({ hasText: "请先点「一键下载并使用」下载" }).waitFor();
  assert.equal((await page.locator("#voice-scheme-apply-echokit").innerText()).trim(), "缺 1 个模型 · 一键下载并使用", "缺模型时按钮直接写明缺几个");
  assert.match(await page.locator("#voice-scheme-missing-echokit").innerText(), /SenseVoice/);
  await page.locator("#voice-scheme-apply-echokit").click();
  await page.locator("#voice-scheme-apply-echokit").filter({ hasText: "下载中 37%" }).waitFor();
  assert.equal(last("voice_local_model_download").args.id, "sense_voice", "自动下载缺失模型");
  const senseVoiceItem = state.builtin.local.models.find((m) => m.id === "sense_voice");
  senseVoiceItem.installed = true;
  delete senseVoiceItem.progress;
  await page.clock.fastForward(4_100);
  await page.locator("#voice-scheme-apply-echokit").filter({ hasText: "使用中" }).waitFor();
  assert.equal(await page.locator("#voice-scheme-apply-echokit").isDisabled(), true, "使用中的方案按钮置灰");
  assert.deepEqual(last("voice_local_save").args.settings, {
    vad: true,
    vad_model: "silero_vad_v6",
    kws: false,
    asr: true,
    asr_model: "sense_voice",
    tts: true,
    tts_model: "kokoro",
  });
  await page.locator("#voice-scheme-test-echokit").click();
  await page.locator("#voice-scheme-measured-echokit").filter({ hasText: "本机试跑：约 0.9 秒（估算，不含小智收发音）" }).waitFor();
  assert.equal(last("voice_builtin_models_test").args.section, "chain");
  assert.equal(last("voice_builtin_models_test").args.input.local_override.asr_model, "sense_voice");
  // n231：真机对话轮次到达后自动顶掉试跑估算，取最近轮次中位数作主显示（悬停看最慢与估算）；再点测一下也不冲掉真机实测
  const activeLlmModel = state.builtin.registry_bindings.voice_llm.model_id;
  const echokitComboKey = `silero_vad_v6|-|sense_voice|kokoro@${activeLlmModel}`;
  state.builtin.current_combo_key = echokitComboKey;
  state.builtin.scheme_latencies = {
    [echokitComboKey]: { estimate_ms: 900, estimate_updated_at_ms: 1764668000000 },
  };
  await page.clock.fastForward(4_100);
  await page.locator("#voice-builtin-combo-latency").filter({ hasText: "本机试跑约 0.9 秒（估算）" }).waitFor();
  state.builtin.timings = [
    {
      session_id: "sess-real-1",
      device_id: "aa:bb:cc:dd:ee:01",
      at_ms: 1764668002000,
      turn: 2,
      models: ["VAD:silero_vad_v6", `LLM:${activeLlmModel}`, "ASR:sense_voice", "TTS:kokoro"],
      stages: {},
      tools: [],
      outcome: "done",
      voice_to_voice_ms: 2140,
    },
    {
      session_id: "sess-real-1",
      device_id: "aa:bb:cc:dd:ee:01",
      at_ms: 1764668001000,
      turn: 1,
      models: ["VAD:silero_vad_v6", `LLM:${activeLlmModel}`, "ASR:sense_voice", "TTS:kokoro"],
      stages: {},
      tools: [],
      outcome: "done",
      voice_to_voice_ms: 1580,
    },
  ];
  state.builtin.scheme_latencies = {
    [echokitComboKey]: {
      estimate_ms: 900,
      estimate_updated_at_ms: 1764668000000,
      real_samples_ms: [1580, 2140],
      real_updated_at_ms: 1764668002000,
    },
  };
  await page.clock.fastForward(4_100);
  await page.locator("#voice-scheme-measured-echokit").filter({ hasText: "真机实测：约 1.9 秒开口（最近 2 轮中位数）" }).waitFor();
  await page.locator("#voice-builtin-combo-latency").filter({ hasText: "这套组合真机约 1.9 秒（最近 2 轮）" }).waitFor();
  await page.locator("#voice-scheme-test-echokit").click();
  await page.locator("#voice-scheme-measured-echokit").filter({ hasText: "真机实测：约 1.9 秒开口（最近 2 轮中位数）" }).waitFor();
  assert.equal(await page.locator("#voice-builtin-mix-select-asr").inputValue(), "local:sense_voice", "套用方案后顶部链路栏同步显示所选识别模型");

  // 官方链路只保存加工反馈开关，保留语音端的本地模型。
  state.builtin.local.settings.jev_model = "onejev_1_6_0_8b";
  state.builtin.jev.model = "onejev_1_6_0_8b";

  await visit("mode/off", "由谁来回答", "小智官方");
  await page.locator("#voice-settings-save-official").click();
  await confirmDialog("确认切换");
  await waitUntil(() => state.mode === "official");
  await visit("model/more", "加工反馈模型");
  await openGroup("official-jev");
  const feedbackSwitch = page.locator("#voice-official-jev-enabled");
  // 状态没读回来时开关是未勾选、不可用，uncheck() 会当成已经关掉而不点：先等到真实状态
  await page.locator("#voice-official-jev-enabled:enabled:checked").waitFor({ state: "attached" });
  await feedbackSwitch.uncheck();
  await waitUntil(() => state.httpSettingsCalls?.at(-1)?.jev_enabled === false);
  assert.deepEqual(state.httpSettingsCalls.at(-1), { jev_enabled: false });
  assert.equal(state.builtin.local.settings.jev_model, "onejev_1_6_0_8b");
  assert.equal(await page.locator("#voice-group-official-jev input[type=password]").count(), 0);
  await visit("mode", "由谁来回答");
  await page.locator("#voice-mode-builtin").click();
  await confirmDialog("确认切换");
  await waitUntil(() => state.mode === "builtin");
  await home();
  // n191 / n247：内置服务已配齐并运行中时，顶栏没有待办、服务页没有步骤与提示；已存云端卡片忽略历史展开记忆全部默认收起，点“修改”才展开
  const prevAsr = structuredClone(state.builtin.registry_bindings.voice_asr);
  const prevTts = structuredClone(state.builtin.registry_bindings.voice_tts);
  const prevLocalAsr = state.builtin.local.settings.asr;
  const prevLocalTts = state.builtin.local.settings.tts;
  state.builtin.running = true;
  state.builtin.local.settings.asr = false;
  state.builtin.local.settings.tts = false;
  state.builtin.registry_bindings.voice_asr = { binding_mode: "registry_ref", protocol: "openai_compat", model_id: "FunAudioLLM/SenseVoiceSmall", valid: true };
  state.builtin.registry_bindings.voice_tts = { binding_mode: "registry_ref", protocol: "edge_tts", model_id: "edge-tts", voice: "zh-CN-XiaoxiaoNeural", valid: true };
  await page.evaluate(() => localStorage.setItem("moss_ui_fold_voice-builtin-model-llm", "open"));
  await page.reload({ waitUntil: "domcontentloaded" });
  await page.locator("#voice-mode-card").waitFor();
  await visit("help", "没反应");
  await page.locator("#voice-builtin-card").waitFor();
  assert.equal(await page.locator("#voice-topbar-todo").count(), 0, "都配好后顶栏没有「还差 N 步」");
  assert.equal(await page.locator("#voice-builtin-checklist, #voice-ota-hint, #voice-clone-load-status").count(), 0, "都配好后服务页不再有步骤与提示");
  await openModel();
  for (const gid of ["builtin-model-llm", "builtin-model-asr", "builtin-model-tts", "vision", "builtin-model-jev"]) {
    assert.equal(
      await page.locator(`#voice-group-${gid} > [data-voice-group-header]`).getAttribute("aria-expanded"),
      "false",
      `已存云端卡 ${gid} 进入模型页默认收成单行摘要`,
    );
  }
  assert.match(await page.locator("#voice-group-builtin-model-llm > [data-voice-group-header]").innerText(), /fake-model/);
  assert.equal(await page.locator("#voice-builtin-mix-bar [id^=voice-builtin-mix-config-]").count(), 0, "都配好后各栏不显示「去配置」");
  await page.locator("#voice-builtin-mix-asr [data-mix-node]").click();
  assert.equal(await page.locator("#voice-group-builtin-model-asr > [data-voice-group-header]").getAttribute("aria-expanded"), "true", "点顶部识别栏标题展开对应云端配置卡");
  state.builtin.running = false;
  state.builtin.registry_bindings.voice_asr = prevAsr;
  state.builtin.registry_bindings.voice_tts = prevTts;
  state.builtin.local.settings.asr = prevLocalAsr;
  state.builtin.local.settings.tts = prevLocalTts;
  await page.evaluate(() => localStorage.removeItem("moss_ui_fold_voice-builtin-model-llm"));

  // 直接访问和刷新旧地址都要能找到实际配置，不依赖上一页的跳转事件。
  for (const [route, group] of Object.entries({
    "model/vad": "builtin-model-vad", "model/asr": "builtin-model-asr", "model/more": "builtin-model-jev",
    "model/llm": "builtin-model-llm", "model/tts": "builtin-model-tts", "model/vis": "vision",
    tts: "builtin-model-tts", dl: "local-models", clone: "managed-clone", role: "experience", words: "experience",
  })) {
    await page.goto(new URL("/device/voice/" + route, local).href);
    const header = page.locator("#voice-group-" + group + " > [data-voice-group-header][aria-expanded=true]");
    await header.waitFor();
    await page.reload({ waitUntil: "domcontentloaded" });
    await onPage(route);
    await header.waitFor();
    if (route === "words") await page.locator("#voice-experience-accuracy[open] > summary").waitFor();
  }

  assert.deepEqual(errors, [], "不应有前端未处理异常");

  // 11. r109 二期非桌面环境（无桌面会话）：展开 AI 任务记录时不请求 /v1/approvals，仅展示 AI 任务与桌面限定提示
  const webCtx = await newContext({ viewport: { width: 1280, height: 800 } });
  let webApprovalsHits = 0;
  await webCtx.route("**/*", async (route) => {
    const target = new URL(route.request().url());
    if (target.origin === new URL(local).origin && !target.pathname.startsWith("/api/") && !target.pathname.startsWith("/v1/")) {
      return route.continue();
    }
    if (target.pathname.startsWith("/v1/approvals")) {
      webApprovalsHits += 1;
      return route.fulfill({ status: 403, contentType: "application/json", body: JSON.stringify({ success: false, result: "desktop_session_required" }) });
    }
    if (target.pathname === "/api/workflow" && route.request().method() === "POST") {
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          success: true,
          result: {
            workflows: [{ workflow_id: "wf_web_voice", origin: "voice", status: "completed", created_at: 1_790_000_500, input: { text: "网页只读验证", material: "椴木", thickness_mm: 3 } }],
          },
        }),
      });
    }
    if (target.pathname === "/api/system/info") {
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: { version: "0.4.0" } }) });
    }
    return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ success: true, result: {} }) });
  });
  const webPage = await webCtx.newPage();
  const webErrors = [];
  webPage.on("pageerror", (error) => webErrors.push(error.message));
  await webPage.goto(new URL("ai", local).href, { waitUntil: "domcontentloaded" });
  await webPage.locator("#ai-center-page").waitFor();
  await webPage.getByTestId("advanced-records").click();
  await webPage.locator("#ai-records-list").waitFor({ state: "visible" });
  assert.equal(webApprovalsHits, 0, "非桌面环境展开 AI 任务记录不得请求 /v1/approvals");
  assert.equal(await webPage.locator("#ai-records-tab-approvals").count(), 0, "非桌面环境隐藏审批记录页签");
  assert.match(await webPage.locator("#ai-records-meta").innerText(), /审批记录仅在电脑端桌面窗口可见/);
  assert.match(await webPage.locator("#ai-records-list").innerText(), /网页只读验证/);
  assert.equal(await webPage.locator("#ai-records-list button").count(), 0, "非桌面环境列表同样严格只读");
  assert.deepEqual(webErrors, [], "非桌面环境不应有未处理前端异常");
  await webCtx.close();

  console.log(`VOICE_CENTER_BROWSER_TEST=PASS calls=${calls.length}`);
  await context.close();
} finally {
  await env.close();
}
