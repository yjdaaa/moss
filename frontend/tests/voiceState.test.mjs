// Voice settings and diagnostics are exercised with synthetic values only.
import test from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { getViteSsrServer } from "./_viteSsr.mjs";

test("NV8a 热词规范化、Unicode 长度、数量和字节上限", () => {
  const form = localSettingsForm({ custom_hotwords: ["椴木", "亚克力"] });
  assert.equal(form.custom_hotwords, "椴木\n亚克力");
  assert.equal(form.read_only_shortcuts, true);
  assert.equal(form.asr_beam_search, true);
  const input = { ...form, custom_hotwords: "  椴木  \r\n\r\n亚克力\n椴木", read_only_shortcuts: false, asr_beam_search: false };
  assert.equal(localSettingsError(input), "");
  const payload = localSettingsPayload(input);
  assert.deepEqual(payload.custom_hotwords, ["椴木", "亚克力"]);
  assert.equal(payload.read_only_shortcuts, false);
  assert.equal(payload.asr_beam_search, false);
  assert.equal(localSettingsError({ ...form, custom_hotwords: "木".repeat(32) }), "");
  assert.match(localSettingsError({ ...form, custom_hotwords: "木".repeat(33) }), /32/);
  assert.match(localSettingsError({ ...form, custom_hotwords: "bad\tword" }), /控制字符/);
  assert.match(localSettingsError({ ...form, custom_hotwords: Array.from({ length: 65 }, (_, i) => `材料${i}`).join("\n") }), /64/);
  assert.match(localSettingsError({ ...form, custom_hotwords: Array.from({ length: 64 }, (_, i) => `${"椴".repeat(30)}${i}`).join("\n") }), /4096/);
  assert.equal(localSettingsError({ ...form, custom_hotwords: Array(65).fill("椴木").join("\n") }), "");
});

test("NV8a 复制诊断仅保留允许字段，不复制对话、音频、凭据和地址；n68 带会话号与设备编号", () => {
  const sensitive = "never-copy-this-value";
  const item = {
    session_id: "s-1", device_id: "aa:bb:cc:11:22:33", at_ms: 1_790_000_000_123,
    turn: 3, outcome: "interrupted", models: ["fake-asr"],
    transcript: sensitive, audio: sensitive, authorization: sensitive, url: sensitive, ip: sensitive,
    stages: { recording_start: 0, barge_in: 430, first_audio_frame: 750, unknown: sensitive, final_asr: Infinity, new_stage: 12 },
    tools: Array.from({ length: 70 }, () => ({ name: "fake_status", ms: 15, arguments: sensitive, result: sensitive })),
  };
  const report = voiceTimingReport(Array(60).fill(item));
  assert.equal(report.length, 50, "后端最多保留 50 轮，复制时全部带上");
  assert.equal(report[0].tools.length, 50);
  assert.deepEqual(report[0].stages, { barge_in: 430, recording_start: 0, first_audio_frame: 750, new_stage: 12 }, "未登记的数字阶段原样保留，非数字丢弃");
  assert.deepEqual(report[0].tools[0], { name: "fake_status", ms: 15 });
  assert.equal(report[0].session_id, "s-1");
  assert.equal(report[0].device_id, "aa:bb:cc:11:22:33");
  assert.equal(report[0].at_ms, 1_790_000_000_123);
  assert.equal(JSON.stringify(report).includes(sensitive), false);
  assert.deepEqual(voiceTimingReport(null), []);
});
import {
  approvalHistoryStatus,
  canSaveSection,
  deviceView,
  builtinDeviceControlsView,
  parseAsrCorrectionLine,
  parseTtsReadingLine,
  emptyForm,
  finalUrl,
  isSectionBlank,
  isLoopbackServiceUrl,
  serviceUrlPort,
  activeManagedCloneEngine,
  managedCloneActive,
  managedCloneEngineId,
  managedCloneLoadNotice,
  managedClonePreviewMetaText,
  managedCloneTranscriptHint,
  managedCloneVariant,
  managedCloneVariantText,
  pickManagedCloneEngine,
  gptSovitsV5ReferenceHint,
  builtinSectionSourceView,
  maskLogLine,
  modeConfirmText,
  sectionFingerprint,
  sectionInputError,
  sectionPayload,
  voiceCenterAvailable,
  voiceErrorText,
  builtinDeviceView,
  partitionBuiltinDevices,
  hasBuiltinDeviceHistory,
  shouldPromoteUsbProvision,
  allowDeviceConfirmText,
  removeDeviceConfirmText,
  builtinModeView,
  builtinModelForm,
  builtinKeyPlaceholder,
  DOUBAO_DEFAULTS,
  switchKind,
  formatBytes,
  localModelGroups,
  localModelLayout,
  isFoldedLocalModel,
  localModelView,
  layaSetupView,
  localJevRuntimeView,
  localModelDeleteText,
  selectLocalModel,
  selectedVoices,
  localTtsSpeakerGroups,
  localAddonPrereqNote,
  localTtsSpeedFixed,
  VOICE_TIMING_STAGES,
  voiceTimingReport,
  pipelineTestPlan,
  localSettingsForm,
  localSettingsError,
  localSettingsPayload,
  MAX_CUSTOM_PERSONAS,
  newCustomPersonaId,
  parseCustomPersonas,
  personaOptions,
  endpointLabel,
  endpointView,
  identityView,
  toolSwitchPayload,
  toolStatText,
  extraEndpointError,
  SETTINGS_GROUPS,
  LOCAL_MODEL_KEYS,
  EXPERIENCE_KEYS,
  formDirty,
  settingsGroupDirty,
  groupedTools,
  TOOL_META,
  settingsGroupPayload,
  settingsSaveEffect,
  experienceSettingsError,
  localModelSettingsError,
  mergeGroup,
  localGroupPatch,
  savedNoteText,
  dirtyTabs,
  builtinModelSummary,
  builtinJevForm,
  builtinJevSavePayload,
  preferencesShowJev,
  jevSettingsSummary,
  restartEffect,
} from "../src/voiceState.js";

test("语音中心只在桌面端（有 invoke、有桌面会话、非手机远程模式）可用（A-69）", () => {
  assert.equal(voiceCenterAvailable({ hasInvoke: true, desktopSession: true, remote: false }), true);
  assert.equal(voiceCenterAvailable({ hasInvoke: false, desktopSession: true, remote: false }), false);
  assert.equal(voiceCenterAvailable({ hasInvoke: true, desktopSession: false, remote: false }), false);
  assert.equal(voiceCenterAvailable({ hasInvoke: true, desktopSession: true, remote: true }), false);
});

test("最终地址与桌面端规则一致", () => {
  assert.equal(finalUrl("llm", " https://h/v1/ "), "https://h/v1");
  assert.equal(finalUrl("llm", "https://h/v1/chat/completions"), "https://h/v1");
  assert.equal(finalUrl("asr", "https://h/v1"), "https://h/v1/audio/transcriptions");
  assert.equal(finalUrl("asr", "https://h/v1/audio/transcriptions/"), "https://h/v1/audio/transcriptions");
  assert.equal(finalUrl("tts", "https://h/v1"), "https://h/v1/audio/speech");
  assert.equal(finalUrl("tts", ""), "");
});

test("必填检查与留空分区", () => {
  assert.equal(isSectionBlank(emptyForm("llm")), true);
  assert.equal(sectionInputError("llm", { url: "", model: "m" }), "请填写地址");
  assert.equal(sectionInputError("llm", { url: "ftp://h", model: "m" }), "地址必须以 http:// 或 https:// 开头");
  assert.equal(sectionInputError("llm", { url: "https://<host>/v1", model: "m" }), "地址包含空白或占位符");
  assert.equal(sectionInputError("llm", { url: "https://h/v1", model: "" }), "请填写模型名");
  assert.equal(sectionInputError("tts", { url: "https://h", model: "tts-1", voice: "", speed: "1" }), "请填写音色");
  assert.equal(sectionInputError("tts", { url: "https://h", model: "tts-1", voice: "alloy", speed: "9" }), "语速须在 0.25 ~ 4.0 之间");
  assert.equal(sectionInputError("tts", { url: "https://h", model: "tts-1", voice: "alloy", speed: "1.2" }), "");
  assert.deepEqual(sectionPayload("tts", { url: " https://h ", api_key: " k ", model: "m", voice: "v", speed: "1.5" }), {
    url: "https://h",
    api_key: "k",
    model: "m",
    voice: "v",
    speed: 1.5,
  });
});

test("先测试后保存：测试成功且内容未改动才可保存（A-78）", () => {
  const form = { url: "https://h/v1", api_key: "sk-demo", model: "m" };
  assert.equal(canSaveSection("llm", form, null), false);
  const ok = { ok: true, fingerprint: sectionFingerprint("llm", form) };
  assert.equal(canSaveSection("llm", form, ok), true);
  assert.equal(canSaveSection("llm", { ...form, model: "m2" }, ok), false, "测试后改了模型");
  assert.equal(canSaveSection("llm", { ...form, api_key: "sk-other" }, ok), false, "测试后改了密钥");
  // 只是多写了结尾斜杠：最终地址相同，仍可保存
  assert.equal(canSaveSection("llm", { ...form, url: "https://h/v1/" }, ok), true);
  assert.equal(canSaveSection("llm", form, { ok: false, fingerprint: ok.fingerprint }), false);
});

test("设备状态：官方链路无法判断时显示未知，不猜（§9.4.2）", () => {
  const official = deviceView("official");
  assert.equal(official.text, "未知");
  assert.match(official.hint, /OTA/);
  // 2026-11-17 删除自建链路：其他取值都按官方链路提示
  assert.equal(deviceView("self_hosted").text, "未知");
});

test("审批记录状态", () => {
  assert.equal(approvalHistoryStatus({ status: "pending" }).text, "待批准");
  assert.equal(approvalHistoryStatus({ status: "approved", outcome: { phase: "running" } }).text, "执行中");
  assert.equal(approvalHistoryStatus({ status: "rejected" }).text, "已拒绝");
  assert.equal(approvalHistoryStatus({ status: "expired" }).text, "已过期");
  assert.equal(approvalHistoryStatus({ status: "failed", outcome: { error_code: "approval_mismatch" } }).text, "摘要不一致");
  assert.equal(approvalHistoryStatus({ status: "executed", outcome: { phase: "completed" } }).text, "已完成");
  assert.equal(approvalHistoryStatus({ status: "executed", outcome: { phase: "cancelled", message: "用户急停" } }).text, "急停");
  assert.equal(approvalHistoryStatus({ status: "executed", outcome: { phase: "cancelled", message: "取消后续发送" } }).text, "已取消");
  assert.equal(approvalHistoryStatus({ status: "executed", outcome: { phase: "unknown" } }).text, "结果未知");
  assert.equal(approvalHistoryStatus({ status: "failed", outcome: { phase: "unknown", error_code: "result_unknown" } }).text, "结果未知");
  assert.equal(approvalHistoryStatus({ status: "failed", outcome: { phase: "unknown", error_code: "result_unknown" } }).tone, "warn");
  assert.equal(approvalHistoryStatus({ status: "failed", outcome: { message: "设备未连接" } }).text, "失败");
});

test("切换确认框列出改动项；错误文字；日志兜底脱敏（A-66）", () => {
  const confirm = modeConfirmText("builtin", ["启动 MOSS 内置语音服务", "设备的 OTA 地址需要你自行改为本机"]);
  assert.equal(confirm.title, "切换到 MOSS 内置服务？");
  assert.match(confirm.message, /• 启动 MOSS 内置语音服务/);
  assert.equal(modeConfirmText("official", []).title, "切换回官方小智？");
  assert.equal(voiceErrorText({ code: "voice_acl_denied", message: "" }), "这个操作只能在 MOSS 主窗口里做。");
  assert.equal(voiceErrorText({ code: "x", message: "具体原因" }), "具体原因");
  assert.equal(voiceErrorText("文字"), "文字");
  assert.equal(maskLogLine("api_key: sk-123 ok"), "api_key: *** ok");
  assert.equal(maskLogLine("Authorization: Bearer abc.def"), "Authorization: ***");
  assert.equal(maskLogLine("url ws://h/mcp/?token=abc&x=1"), "url ws://h/mcp/?token=***&x=1");
  assert.equal(maskLogLine("tokens_used=12"), "tokens_used=12");
});

test("内置服务设备：状态、显示名与可用操作（内置语音技术书 §6）", () => {
  const pending = builtinDeviceView({ device_id: "aa:bb", status: "pending" });
  assert.equal(pending.text, "待允许");
  assert.equal(pending.title, "aa:bb");
  assert.equal(pending.canAllow, true);
  assert.equal(pending.canRevoke, true);
  assert.equal(pending.canRemove, true, "待允许设备支持移除");
  const allowed = builtinDeviceView({ device_id: "aa:bb", status: "allowed", name: " 工作台小智 " });
  assert.equal(allowed.title, "工作台小智");
  assert.equal(allowed.canAllow, false);
  assert.equal(allowed.canRemove, true, "已允许设备支持移除");
  const revoked = builtinDeviceView({ device_id: "aa:bb", status: "revoked" });
  assert.equal(revoked.canRevoke, false);
  assert.equal(revoked.canAllow, true);
  assert.equal(revoked.canRemove, false, "已撤销设备禁止移除，避免绕过撤销");
  assert.equal(builtinDeviceView(null).status, "pending");
  const split = partitionBuiltinDevices([
    { device_id: "d1", status: "allowed" },
    { device_id: "d2", status: "revoked" },
    { device_id: "d3", status: "pending" },
    { device_id: "d4", status: "revoked" },
  ]);
  assert.deepEqual(split.activeDevices.map((d) => d.device_id), ["d1", "d3"]);
  assert.deepEqual(split.revokedDevices.map((d) => d.device_id), ["d2", "d4"]);
  const text = allowDeviceConfirmText({ device_id: "aa:bb", model: "lichuang-dev", firmware_version: "" });
  assert.match(text, /设备：aa:bb/);
  assert.match(text, /型号：lichuang-dev/);
  assert.doesNotMatch(text, /固件：/);
  assert.match(text, /重启设备/);
  const removeOff = removeDeviceConfirmText(
    { device_id: "aa:bb", name: "书桌小智", model: "lichuang-dev", firmware_version: "2.2.0" },
    false,
  );
  assert.match(removeOff, /设备：书桌小智/);
  assert.match(removeOff, /立即断开当前连接/);
  assert.match(removeOff, /删除这台设备的登记记录与快捷控制偏好/);
  assert.match(removeOff, /不会删除对话记录/);
  assert.match(removeOff, /重新弹窗确认/);
  assert.match(removeOff, /自动允许局域网新设备连接.*直接放行/);
  const removeOn = removeDeviceConfirmText({ device_id: "aa:bb", status: "allowed" }, true);
  assert.match(removeOn, /当前已开启「自动允许局域网新设备连接」.*直接放行/);
});

test("NV5: 内置服务的模式、表单预填与密钥占位（不回显密钥）", () => {
  assert.equal(builtinModeView({ mode: "chat", link_mode: "builtin" }).text, "对话");
  assert.match(builtinModeView({ mode: "chat", link_mode: "builtin" }).autostart, /随 MOSS 自动启动/);
  assert.equal(builtinModeView({ mode: "echo", link_mode: "official" }).text, "回声测试");
  assert.match(builtinModeView({ mode: "echo" }).hint, /配齐后自动切换为对话/);
  assert.deepEqual(builtinModelForm("llm", { configured: true, url: "https://h/v1", model: "m", key_set: true }), {
    url: "https://h/v1",
    api_key: "",
    model: "m",
  });
  assert.deepEqual(builtinModelForm("tts", { configured: true, url: "https://h/v1/audio/speech", model: "t", voice: "alloy", speed: 1.2 }), {
    url: "https://h/v1/audio/speech",
    api_key: "",
    model: "t",
    voice: "alloy",
    speed: "1.2",
  });
  assert.deepEqual(builtinModelForm("asr", { configured: false }), emptyForm("asr"));
  assert.match(builtinKeyPlaceholder({ key_set: true }), /留空则沿用/);
  assert.match(builtinKeyPlaceholder({ key_set: false }), /未设置/);
  assert.equal(modeConfirmText("builtin", ["a"]).title, "切换到 MOSS 内置服务？");
  assert.equal(deviceView("builtin").text, "见内置服务");
});

test("2026-11-07: OneJev 推理引擎准备进度、Laya 运行环境自动准备与删除提示", () => {
  const preparing = localModelView({ installed: false, progress: { state: "preparing_runtime", done: 5, total: 20 } });
  assert.deepEqual([preparing.text, preparing.percent, preparing.canCancel, preparing.canDelete], ["准备推理引擎 25%", 25, true, false]);
  const waiting = localModelView({ installed: false, progress: { state: "waiting_runtime" } });
  assert.deepEqual([waiting.text, waiting.canCancel, waiting.canDownload], ["等待推理引擎", true, false]);

  const missing = layaSetupView({ state: "idle" }, { ready: false, summary: "尚未准备 Laya 运行环境" });
  assert.deepEqual([missing.tone, missing.canStart, missing.startLabel], ["warn", true, "准备运行环境"]);
  const running = layaSetupView({ state: "running", stage: "安装 PyTorch（CUDA 12.4）", step: 4, steps: 6, detail: "Downloading torch", elapsed_secs: 75 }, { ready: false });
  assert.equal(running.text, "正在准备 Laya 运行环境：第 4/6 步 · 安装 PyTorch（CUDA 12.4）（已用时 1:15）");
  assert.deepEqual([running.canCancel, running.canStart, running.detail], [true, false, "Downloading torch"]);
  const failed = layaSetupView({ state: "failed", message: "未检测到可用的 Python", log: ["a", "b", "c", "d"] }, { ready: false });
  assert.deepEqual([failed.tone, failed.canStart, failed.detail, failed.startLabel], ["bad", true, "b\nc\nd", "重试准备环境"]);
  assert.equal(layaSetupView({ state: "done", summary: "已准备好" }, { ready: true, accelerator: "cuda" }).canStart, false);
  assert.equal(layaSetupView({ state: "done", summary: "已准备好" }, { ready: true, accelerator: "cpu" }).startLabel, "重新准备环境");
  assert.equal(layaSetupView({ state: "idle" }, { ready: true, accelerator: "mps", managed: true }), null);
  assert.equal(layaSetupView({ state: "idle" }, { ready: true, accelerator: "cpu", managed: false }), null, "用户自建环境不提示重装");

  const models = [
    { id: "onejev_1_6_0_8b", kind: "jev", label: "0.8B", installed: true },
    { id: "onejev_1_6_4b", kind: "jev", label: "4B", installed: false, progress: { state: "failed" } },
    { id: "laya_multilingual", kind: "jev", label: "Laya", installed: true },
  ];
  assert.match(localModelDeleteText(models[0], models, {}), /最后一档 OneJev/);
  assert.doesNotMatch(
    localModelDeleteText(models[0], [...models, { id: "onejev_1_6_9b", kind: "jev", progress: { state: "waiting_runtime" } }], {}),
    /最后一档/,
  );
  assert.match(localModelDeleteText(models[2], models, { laya_env: { managed: true } }), /Python 运行环境/);
  assert.doesNotMatch(localModelDeleteText(models[2], models, { laya_env: { managed: false } }), /Python 运行环境/);
  assert.equal(localModelDeleteText({ id: "kokoro", kind: "tts", label: "Kokoro" }, models, {}), "删除本地模型“Kokoro”？需要时可以重新下载。");
  // 正被已保存设置选用时先说明；没在用（开关关着或选了别的模型）不提
  const kokoro = { id: "kokoro", kind: "tts", label: "Kokoro" };
  assert.match(localModelDeleteText(kokoro, models, {}, { tts: true, tts_model: "kokoro" }), /正在用于语音合成.*需要时可以重新下载/);
  assert.doesNotMatch(localModelDeleteText(kokoro, models, {}, { tts: false, tts_model: "kokoro" }), /正在用于/);
  assert.doesNotMatch(localModelDeleteText(kokoro, models, {}, { tts: true, tts_model: "other" }), /正在用于/);
  assert.match(
    localModelDeleteText({ id: "xiaozhi_noto_v1_full", kind: "font", label: "小智全量补字库" }, models, {}),
    /生僻字.*6,845/,
  );
});

test("NV6: 本地模型状态、设置表单与校验", () => {
  assert.equal(formatBytes(643854), "629 KB");
  assert.equal(formatBytes(163002883), "155.5 MB");
  const downloading = localModelView({ installed: false, progress: { state: "downloading", done: 50, total: 200 } });
  assert.deepEqual([downloading.text, downloading.percent, downloading.canCancel, downloading.canDownload], ["下载中 25%", 25, true, false]);
  assert.equal(localModelView({ installed: true }).text, "已安装");
  assert.equal(localModelView({ installed: true }).canDelete, true);
  const failed = localModelView({ installed: false, progress: { state: "failed", message: "SHA-256 校验不一致" } });
  assert.deepEqual([failed.text, failed.detail], ["下载失败", "SHA-256 校验不一致"]);
  assert.equal(failed.canDownload, true);
  assert.equal(localModelView({ installed: false, progress: { state: "cancelled" } }).text, "已取消");
  assert.equal(localModelView({ installed: false, progress: { state: "verifying" } }).text, "校验中");
  assert.equal(localModelView(null).text, "未下载");
  const form = localSettingsForm({ asr: true, tts_speaker: 3, tts_speed: 1.2 });
  assert.deepEqual(form, {
    asr: true, tts: false, vad: false, kws: false,
    vad_model: "silero_vad", kws_model: "kws_zipformer_zh", asr_model: "sense_voice", tts_model: "kokoro",
    read_only_shortcuts: true, asr_beam_search: true, job_done_announce: true, ignore_bystanders: true, llm_fast_reply: true, wait_cue: true, wait_cue_style: "tone", custom_hotwords: "",
    asr_homophone_fix: true, custom_asr_corrections: "", custom_tts_readings: "", persona_style: "workshop", persona_risk_notes: false, persona_prompt: "", custom_personas: "[]", screen_preview_sync: true, screen_card_style: "moss_hud",
    jev_filter_enabled: false, jev_model: "typesafe/jev-1.14", jev_unfinished_hold: true, jev_fast_route: true, jev_tool_prune: true, jev_memory_filter: true,
    barge_in_mode: "auto", barge_in_ms: "400",
    tts_speaker: "3", tts_speed: "1.2", mirror: "",
  });
  assert.equal(localSettingsError(form), "");
  assert.match(localSettingsError({ ...form, tts_speaker: "1.5" }), /整数/);
  assert.match(localSettingsError({ ...form, tts_speed: "3" }), /0.5/);
  assert.match(localSettingsError({ ...form, mirror: "ftp://x" }), /http/);
  assert.deepEqual(localSettingsPayload({ ...form, mirror: " https://m.test/x " }), {
    asr: true, tts: false, vad: false, kws: false,
    vad_model: "silero_vad", kws_model: "kws_zipformer_zh", asr_model: "sense_voice", tts_model: "kokoro",
    read_only_shortcuts: true, asr_beam_search: true, job_done_announce: true, ignore_bystanders: true, llm_fast_reply: true, wait_cue: true, wait_cue_style: "tone", custom_hotwords: [],
    asr_homophone_fix: true, custom_asr_corrections: [], custom_tts_readings: [], persona_style: "workshop", persona_risk_notes: false, persona_prompt: "", custom_personas: [], screen_preview_sync: true, screen_card_style: "moss_hud",
    jev_filter_enabled: false, jev_model: "typesafe/jev-1.14", jev_unfinished_hold: true, jev_fast_route: true, jev_tool_prune: true, jev_memory_filter: true,
    barge_in_mode: "auto", barge_in_ms: 400,
    tts_speaker: 3, tts_speed: 1.2, mirror: "https://m.test/x",
  });
});

test("自然插话默认自动（跟随实时模式），旧响应缺字段迁为 auto，切 off 保存不带旧布尔且时长限定 300~600ms", () => {
  const form = localSettingsForm();
  assert.equal(form.barge_in_mode, "auto");
  assert.equal("barge_in" in form, false);
  assert.equal(form.barge_in_ms, "400");
  // 旧响应缺 barge_in_mode 且 barge_in: false 时前端默认解析为 "auto"
  assert.equal(localSettingsForm({ barge_in: false }).barge_in_mode, "auto");
  assert.equal(localSettingsForm({ barge_in_mode: "unexpected", barge_in: false }).barge_in_mode, "auto");
  assert.equal(localSettingsForm({ barge_in_mode: "off", barge_in: true }).barge_in_mode, "off");
  assert.equal(EXPERIENCE_KEYS.includes("barge_in_mode"), true);
  assert.equal(EXPERIENCE_KEYS.includes("barge_in"), false);
  const offPayload = localSettingsPayload({ ...form, barge_in_mode: "off" });
  assert.equal(offPayload.barge_in_mode, "off");
  assert.equal("barge_in" in offPayload, false, "保存载荷只发 barge_in_mode，避免双字段冲突");
  assert.deepEqual(localGroupPatch(form, { ...form, barge_in_mode: "off" }, EXPERIENCE_KEYS), { barge_in_mode: "off" });
  for (const value of [300, 400, 600]) {
    const next = { ...form, barge_in_mode: "auto", barge_in_ms: String(value) };
    assert.equal(localSettingsError(next), "");
    const payload = localSettingsPayload(next);
    assert.equal(payload.barge_in_ms, value);
    assert.equal(payload.barge_in_mode, "auto");
    assert.equal("barge_in" in payload, false);
  }
  for (const value of ["", "299", "601", "400.5", "NaN", "Infinity"]) {
    assert.match(localSettingsError({ ...form, barge_in_ms: value }), /插话时长/);
  }
});

test("Jev 语音筛选默认关闭，四个子开关独立往返且耗时阶段可导出", () => {
  const form = localSettingsForm();
  assert.equal(form.jev_filter_enabled, false);
  assert.equal(form.jev_unfinished_hold, true);
  assert.equal(form.jev_fast_route, true);
  assert.equal(form.jev_tool_prune, true);
  assert.equal(form.jev_memory_filter, true);
  const payload = localSettingsPayload({ ...form, jev_filter_enabled: true, jev_memory_filter: false });
  assert.equal(payload.jev_filter_enabled, true);
  assert.equal(payload.jev_tool_prune, true);
  assert.equal(payload.jev_memory_filter, false);
});

test("本地模型可选：分组、改选合成模型换默认音色、按模型检查音色范围", () => {
  const models = [
    { id: "silero_vad", kind: "vad" },
    { id: "ten_vad", kind: "vad" },
    { id: "kws_zipformer_zh", kind: "kws" },
    { id: "sense_voice", kind: "asr" },
    { id: "x_asr_streaming", kind: "asr", streaming: true },
    { id: "kokoro", kind: "tts", voices: { default: 50, max: 53, hint: "45–48 中文女声" } },
    { id: "kokoro_v11", kind: "tts", voices: { default: 3, max: 102, hint: "3–57 中文女声" } },
    { id: "matcha_zh_en", kind: "tts" },
    { id: "qwen3_tts_0_6b", kind: "tts", voices: { default: 0, max: 8, hint: "0 Vivian" } },
    { id: "zipvoice_distill", kind: "tts", voices: { default: 0, max: 1, hint: "0 标准" } },
    { id: "qwen3_vl_2b", kind: "vision" },
  ];
  const groups = localModelGroups(models);
  assert.deepEqual(groups.map((group) => [group.kind, group.models.map((model) => model.id)]), [
    ["vad", ["silero_vad", "ten_vad"]],
    ["kws", ["kws_zipformer_zh"]],
    ["asr", ["sense_voice", "x_asr_streaming"]],
    ["tts", ["kokoro", "kokoro_v11", "matcha_zh_en", "qwen3_tts_0_6b", "zipvoice_distill"]],
    ["vision", ["qwen3_vl_2b"]],
  ]);
  assert.deepEqual(localModelGroups(null).map((group) => group.models.length), [0, 0, 0, 0, 0], "判停 / 命令词 / 识别 / 合成 / 视觉理解五组");
  // n109 / n185：页面版面——备选主判停引擎折叠（vadAltOpen），附加插件仅保留命令词抗噪直接显示
  const layout = localModelLayout([...groups.slice(0, 1).map((group) => ({ ...group, models: [...group.models, { id: "silero_vad_v6", kind: "vad" }] })), ...groups.slice(1)], {});
  assert.deepEqual(layout.vadMain.models.map((model) => model.id), ["silero_vad_v6"]);
  assert.deepEqual(layout.vadMore.models.map((model) => model.id), ["silero_vad", "ten_vad"]);
  assert.deepEqual(layout.addons.map((group) => group.kind), ["kws"]);
  assert.equal("experiments" in layout, false, "更多附加插件折叠框已删除");
  assert.equal("addonMoreOpen" in layout, false, "addonMoreOpen 已删除");
  assert.deepEqual(layout.others.map((group) => group.kind), ["asr", "tts", "vision"]);
  assert.equal(layout.vadAltOpen, false, "备选主判停默认收起");
  assert.equal(layout.moreOpen, false, "默认收起");
  const tenVadLayout = localModelLayout(groups, { vad: true, vad_model: "ten_vad" });
  assert.equal(tenVadLayout.vadAltOpen, true, "正在用备选判停模型时展开备选主判停");
  assert.equal(localModelLayout(groups, { vad: false, vad_model: "ten_vad" }).vadAltOpen, false, "没开本地判停不算在用");
  assert.equal(localModelLayout(groups, { vad: true, vad_model: "silero_vad_v6" }).vadAltOpen, false);
  const downloadingAltVad = groups.map((group) => (group.kind === "vad" ? { ...group, models: group.models.map((model) => (model.id === "ten_vad" ? { ...model, progress: { state: "downloading", done: 1, total: 2 } } : model)) } : group));
  assert.equal(localModelLayout(downloadingAltVad, {}).vadAltOpen, true, "备选判停在下载时展开备选主判停");
  assert.equal(isFoldedLocalModel("ten_vad"), true);
  assert.equal(isFoldedLocalModel("silero_vad_v6"), false);
  assert.equal(localModelLayout(null, null).vadMain.models.length, 0);

  const form = localSettingsForm({ tts: true, tts_speaker: 50 });
  // 识别、判停改选不动音色
  assert.equal(selectLocalModel(form, models, "asr", "x_asr_streaming").asr_model, "x_asr_streaming");
  assert.equal(selectLocalModel(form, models, "vad", "ten_vad").tts_speaker, "50");
  // 改选 Kokoro v1.1：音色换成它的默认值 3；再选回原模型不改
  const v11 = selectLocalModel(form, models, "tts", "kokoro_v11");
  assert.deepEqual([v11.tts_model, v11.tts_speaker], ["kokoro_v11", "3"]);
  assert.equal(selectLocalModel(v11, models, "tts", "kokoro_v11").tts_speaker, "3");
  // 切到 Qwen3-TTS / ZipVoice 且原音色超限时自动归位默认音色 0
  const qwenTts = selectLocalModel(form, models, "tts", "qwen3_tts_0_6b");
  assert.deepEqual([qwenTts.tts_model, qwenTts.tts_speaker], ["qwen3_tts_0_6b", "0"]);
  const qwenOutOfRange = selectLocalModel({ ...qwenTts, tts_speaker: "50" }, models, "tts", "qwen3_tts_0_6b");
  assert.equal(qwenOutOfRange.tts_speaker, "0");
  const zipTts = selectLocalModel({ ...qwenTts, tts_speaker: "8" }, models, "tts", "zipvoice_distill");
  assert.deepEqual([zipTts.tts_model, zipTts.tts_speaker], ["zipvoice_distill", "0"]);
  assert.equal(localSettingsError({ ...zipTts, tts_speaker: "1" }, models), "");
  assert.match(localSettingsError({ ...zipTts, tts_speaker: "2" }, models), /0 ~ 1/);
  // 单音色模型：保留编号（后端忽略），不检查范围
  const matcha = selectLocalModel(v11, models, "tts", "matcha_zh_en");
  assert.deepEqual([matcha.tts_model, matcha.tts_speaker], ["matcha_zh_en", "3"]);
  assert.equal(selectedVoices(matcha, models), null);
  assert.equal(localSettingsError({ ...matcha, tts_speaker: "500" }, models), "");
  // 多音色模型按各自上限检查
  assert.equal(localSettingsError({ ...v11, tts_speaker: "102" }, models), "");
  assert.match(localSettingsError({ ...v11, tts_speaker: "103" }, models), /0 ~ 102/);
  assert.match(localSettingsError({ ...form, tts_speaker: "54" }, models), /0 ~ 53/);
  assert.equal(selectedVoices(form, models).default, 50);

  // 删除文案与 Qwen3-TTS 自带引擎自检放行
  assert.equal(LOCAL_MODEL_KEYS.includes("turn"), false);
  assert.equal( Object.keys(VOICE_TIMING_STAGES).length, 17);
  assert.match(localModelDeleteText({ id: "qwen3_tts_0_6b", label: "Qwen3-TTS" }, models, {}), /speech/);

  const testSteps = pipelineTestPlan({
    models: { asr: { configured: true }, llm: { configured: true }, tts: { configured: true } },
    local: {
      helper_found: false,
      settings: { vad: false, asr: false, tts: true, tts_model: "qwen3_tts_0_6b" },
      models: [{ id: "qwen3_tts_0_6b", kind: "tts", label: "Qwen3-TTS", installed: true }],
    },
  });
  const ttsStep = testSteps.find((s) => s.key === "tts");
  assert.equal(ttsStep.ok, true, "Qwen3-TTS 使用独立 speech 运行时，不因缺 moss-voice-local 报错");
});

test("NV7: 豆包流式的表单、校验与指纹", () => {
  // 切到豆包：填入默认地址与资源 ID，保留音色；地址换了来源，手填未保存的密钥清空，不发给另一家；再切回清掉豆包地址
  const tts = { url: "https://h/v1", api_key: "k", model: "tts-1", voice: "v", speed: "1.2" };
  const doubao = switchKind("tts", tts, "doubao");
  assert.deepEqual(doubao, { ...tts, api_key: "", kind: "doubao", url: DOUBAO_DEFAULTS.tts.url, model: DOUBAO_DEFAULTS.tts.model });
  // 同一来源（已是豆包 wss 地址）切换时保留密钥
  const sameOrigin = { ...tts, url: DOUBAO_DEFAULTS.tts.url };
  assert.equal(switchKind("tts", sameOrigin, "doubao").api_key, "k");
  const back = switchKind("tts", doubao, "openai");
  assert.equal(back.kind, undefined);
  assert.equal(back.url, "");
  assert.equal(back.model, "");
  assert.equal(back.voice, "v");
  // 提交内容带 kind；OpenAI 兼容不带（外部服务端向导不受影响）
  assert.equal(sectionPayload("tts", doubao).kind, "doubao");
  assert.equal("kind" in sectionPayload("tts", tts), false);
  // 地址留空用默认地址；资源 ID 可留空
  assert.equal(finalUrl("asr", "", "doubao"), DOUBAO_DEFAULTS.asr.url);
  assert.equal(finalUrl("asr", "wss://x/y/", "doubao"), "wss://x/y");
  assert.equal(sectionInputError("asr", { kind: "doubao", url: "", model: "", api_key: "k" }), "");
  assert.equal(sectionInputError("asr", { kind: "doubao", url: "https://h", model: "" }), "豆包地址必须以 wss:// 开头");
  assert.equal(sectionInputError("tts", { ...doubao, voice: "" }), "请填写豆包音色");
  assert.equal(sectionInputError("tts", { ...doubao, speed: "3" }), "豆包语速须在 0.5 ~ 2.0 之间");
  assert.equal(sectionInputError("llm", { kind: "doubao", url: "", model: "" }), "大模型只支持 OpenAI 兼容接口");
  // 接口类型参与指纹：换类型后必须重新测试
  assert.notEqual(sectionFingerprint("tts", doubao), sectionFingerprint("tts", { ...doubao, kind: undefined }));
  // 已保存的豆包设置预填表单
  assert.equal(builtinModelForm("asr", { configured: true, kind: "doubao", url: DOUBAO_DEFAULTS.asr.url, model: "r" }).kind, "doubao");
  assert.equal(builtinModelForm("asr", { configured: true, kind: "openai", url: "https://h", model: "m" }).kind, undefined);
});

test("NV8: 接入点状态、身份、工具开关名单与新增校验", () => {
  assert.equal(endpointLabel("primary"), "主接入点");
  assert.equal(endpointLabel("extra-3"), "附加接入点 3");

  assert.deepEqual(endpointView({ active: true, connected: true, connections: 3, client: "xiaozhi v2" }), {
    tone: "ok",
    text: "已连接",
    detail: "对方：xiaozhi v2 · 已自动重连 2 次",
  });
  assert.equal(endpointView({ active: true, connected: true, connections: 1 }).detail, "");
  const failing = endpointView({ active: true, connected: false, connections: 1, last_error: "连接被拒绝" });
  assert.equal(failing.tone, "bad");
  assert.match(failing.detail, /连接被拒绝/);
  assert.equal(endpointView({ active: true, connected: false }).text, "连接中");
  // 2026-11-17 删除自建链路后没有“暂停”的附加接入点：后端不再给 active 字段
  assert.equal(endpointView({ connected: false }).text, "连接中");
  assert.equal(endpointView({ connected: true, connections: 1 }).text, "已连接");
  assert.equal(endpointView(null).text, "未配置");

  const identity = identityView({ fields: { agentId: "agent-7" }, expires_at: 1000 }, 2000);
  assert.equal(identity.expired, true);
  assert.match(identity.text, /agentId agent-7/);
  assert.match(identity.text, /过期/);
  assert.match(identityView({ fields: {}, expires_at: 3000 }, 2000).text, /有效期至/);
  assert.deepEqual(identityView(null), { text: "", expired: false });

  const tools = [
    { name: "b_tool", enabled: true, can_disable: true },
    { name: "a_tool", enabled: false, can_disable: true },
    { name: "laser_safe_action_tool", enabled: true, can_disable: false },
  ];
  assert.deepEqual(toolSwitchPayload(tools, "b_tool", false), ["a_tool", "b_tool"]);
  assert.deepEqual(toolSwitchPayload(tools, "a_tool", true), []);
  assert.deepEqual(toolSwitchPayload(tools, "laser_safe_action_tool", false), ["a_tool"], "停止类工具不进入关闭名单");
  assert.deepEqual(toolSwitchPayload(tools, "unknown_tool", false), ["a_tool"]);

  assert.equal(toolStatText({ calls: 0 }), "本次运行未调用");
  assert.equal(toolStatText({ calls: 5, failures: 1, denied: 2 }), "调用 5 次 · 失败 1 · 拒绝 2");

  assert.equal(extraEndpointError(""), "请填写接入点地址");
  assert.match(extraEndpointError("http://x/"), /ws:\/\//);
  assert.match(extraEndpointError("wss://x/?token=<your-token>"), /占位符/);
  const full = [1, 2, 3, 4].map((n) => ({ id: `extra-${n}` })).concat([{ id: "primary" }]);
  assert.match(extraEndpointError("wss://x/mcp/?token=t", full, 4), /最多 4 个/);
  assert.equal(extraEndpointError("wss://x/mcp/?token=t", [{ id: "primary" }], 4), "");
});

test("UI-3 设置分组：只提交本组字段，带令牌的字段留空不提交，端口转数字", () => {
  const form = {
    builtin_ws_port: "8100", builtin_http_port: "8103",
    official_mcp_endpoint: " wss://example.test/mcp/?token=t ",
  };
  assert.deepEqual(settingsGroupPayload("official", form), { official_mcp_endpoint: "wss://example.test/mcp/?token=t" });
  assert.deepEqual(settingsGroupPayload("official", { ...form, official_mcp_endpoint: "  " }), {}, "令牌字段留空不提交");
  assert.deepEqual(settingsGroupPayload("builtinPorts", form), { builtin_ws_port: 8100, builtin_http_port: 8103 });
  // n71 常连模式：开关按布尔值提交，端口转数字
  assert.deepEqual(
    settingsGroupPayload("builtinMqtt", { builtin_mqtt_enabled: "true", builtin_mqtt_port: "1884", builtin_udp_port: " 8890 " }),
    { builtin_mqtt_enabled: true, builtin_mqtt_port: 1884, builtin_udp_port: 8890 },
  );
  assert.equal(settingsGroupPayload("builtinMqtt", { builtin_mqtt_enabled: "false", builtin_mqtt_port: "1883", builtin_udp_port: "8888" }).builtin_mqtt_enabled, false);
  assert.ok(settingsGroupDirty("builtinMqtt", { builtin_mqtt_enabled: "true", builtin_mqtt_port: "1883", builtin_udp_port: "8888" }, { builtin_mqtt_enabled: "false", builtin_mqtt_port: "1883", builtin_udp_port: "8888" }));
  assert.match(settingsSaveEffect("builtinMqtt", false), /小智要再重启一次/);
  // 各组字段互不重叠：保存一组不会顺带提交另一组
  const keys = Object.values(SETTINGS_GROUPS).flatMap((group) => group.keys);
  assert.equal(new Set(keys).size, keys.length);
  // 2026-11-17 删除自建链路：只剩官方接入点与内置服务的分组，不再有自建字段
  assert.deepEqual(Object.keys(SETTINGS_GROUPS).sort(), ["builtinMqtt", "builtinPorts", "official"]);
  for (const removed of ["server_dir", "python", "args", "server_port", "self_hosted_mcp_endpoint", "endpoint_health_url"]) {
    assert.equal(keys.includes(removed), false, removed);
  }
});

test("UI-3 设置分组改动判断：普通字段与已保存值比较，令牌字段填了才算改动", () => {
  const saved = { builtin_ws_port: "8000", builtin_http_port: "8003", builtin_mqtt_enabled: "false", builtin_mqtt_port: "1883", builtin_udp_port: "8888", official_mcp_endpoint: "" };
  assert.equal(settingsGroupDirty("builtinPorts", { ...saved, builtin_ws_port: " 8000 " }, saved), false);
  assert.equal(settingsGroupDirty("builtinPorts", { ...saved, builtin_ws_port: "8001" }, saved), true);
  assert.equal(settingsGroupDirty("builtinPorts", { ...saved, builtin_mqtt_port: "1884" }, saved), false, "别组字段不算本组改动");
  assert.equal(settingsGroupDirty("official", { ...saved, official_mcp_endpoint: "wss://x" }, saved), true);
  assert.equal(settingsGroupDirty("official", saved, saved), false);
});

test("UI-3 本地模型与语音体验分开保存：合并时只取本组草稿", () => {
  assert.equal(LOCAL_MODEL_KEYS.filter((key) => EXPERIENCE_KEYS.includes(key)).length, 0);
  const saved = localSettingsForm({});
  const draft = { ...saved, tts_speed: "1.5", barge_in_mode: "off" };
  const local = mergeGroup(saved, draft, LOCAL_MODEL_KEYS);
  assert.equal(local.tts_speed, "1.5");
  assert.equal(local.barge_in_mode, "auto", "保存本地模型时不带上未保存的体验改动");
  const experience = mergeGroup(saved, draft, EXPERIENCE_KEYS);
  assert.equal(experience.barge_in_mode, "off");
  assert.equal(experience.tts_speed, saved.tts_speed);
  assert.equal(formDirty(saved, draft, LOCAL_MODEL_KEYS), true);
  assert.equal(formDirty(saved, { ...saved }, EXPERIENCE_KEYS), false);
  assert.equal(formDirty(null, draft), false);
  // 只出现在表单里的字段（如切到豆包时加上的 kind）也算改动
  assert.equal(formDirty({ url: "u", model: "m" }, { url: "u", model: "m", kind: "doubao" }), true);
  // n69：画风只在“设备 › 副屏预览”、Jev 开关只在顶部混搭栏编辑，对话体验组的草稿和保存载荷都不含这两个键
  for (const key of ["screen_card_style", "jev_filter_enabled"]) {
    assert.equal(EXPERIENCE_KEYS.includes(key), false, `${key} 不属于对话体验组`);
    assert.equal(LOCAL_MODEL_KEYS.includes(key), false, `${key} 不属于本地模型组`);
  }
  const otherEdits = { ...saved, screen_card_style: "goggle_bot", jev_filter_enabled: true };
  assert.equal(formDirty(saved, otherEdits, EXPERIENCE_KEYS), false, "外部改了画风或 Jev 开关不会让对话体验组显示未保存");
  assert.deepEqual(localGroupPatch(saved, { ...otherEdits, barge_in_mode: "off" }, EXPERIENCE_KEYS), { barge_in_mode: "off" }, "对话体验保存不回写画风与 Jev 开关");
  assert.equal(formDirty({ url: "u", kind: "doubao" }, { url: "u" }), true);
});

test("UI-3 两组本地设置各自只检查本组字段", () => {
  const saved = localSettingsForm({});
  const badHotword = { ...saved, custom_hotwords: "木".repeat(33) };
  assert.match(experienceSettingsError(badHotword), /32/);
  assert.equal(localModelSettingsError(badHotword), "", "体验组的错误不挡本地模型组保存");
  const badSpeed = { ...saved, tts_speed: "3" };
  assert.match(localModelSettingsError(badSpeed), /0.5/);
  assert.equal(experienceSettingsError(badSpeed), "", "本地模型组的错误不挡体验组保存");
});

test("UI-3 连接设置保存后，只有后端真的重新发起连接才说正在重新连接", () => {
  assert.equal(settingsSaveEffect("official", true), "正在重新连接小智");
  assert.equal(settingsSaveEffect("official", false), "接入点未变，没有重新连接");
  assert.equal(settingsSaveEffect("builtinPorts", false), "重启内置服务后生效");
  assert.equal(settingsSaveEffect("builtinPorts", true), "重启内置服务后生效");
});

test("UI-3 保存结果、未保存标签与分组摘要", () => {
  const at = new Date(2026, 9, 14, 9, 5, 7);
  assert.equal(savedNoteText("大模型设置", "下次启动内置服务时生效", at), "已保存大模型设置 · 09:05:07 · 下次启动内置服务时生效");
  assert.equal(savedNoteText("路径", "", at), "已保存路径 · 09:05:07");
  assert.deepEqual([...dirtyTabs({ a: "models", b: "", c: "models", d: "connect" })].sort(), ["connect", "models"]);
  assert.equal(dirtyTabs(null).size, 0);
  assert.equal(builtinModelSummary("llm", null), "未配置");
  assert.equal(builtinModelSummary("llm", { configured: true, model: "m1" }), "已配置 · m1");
  assert.equal(builtinModelSummary("tts", { configured: true, kind: "doubao", model: "r" }), "已配置 · 豆包流式 · r");
  assert.equal(builtinModelSummary("asr", null, true), "使用本地模型");
  assert.equal(builtinModelSummary("llm", null, true), "未配置", "大模型没有本地选项");
});

test("声纹简易标定：至少两人且每人三段测试音才能计算；名单变化提示重新标定", async () => {
  const { speakerCalibrationView } = await import("../src/voiceState.js");
  const speakers = [{ id: "a" }, { id: "b" }];
  const none = speakerCalibrationView({ speakers: [{ id: "a" }], test_clips: { a: 3 }, calibration: { state: "none" } });
  assert.equal(none.ready, false);
  assert.equal(none.blocked, "至少需要两个已登记的人");
  assert.match(none.status, /未标定/);
  const partial = speakerCalibrationView({ speakers, test_clips: { a: 3, b: 2 } });
  assert.equal(partial.ready, false);
  assert.deepEqual(partial.counts, { a: 3, b: 2 });
  const ready = speakerCalibrationView({ speakers, test_clips: { a: 3, b: 3 } });
  assert.equal(ready.ready, true);
  const report = { threshold: 0.6123, people: 2, genuine_accepted: 6, genuine_trials: 6, false_accepts: 0, impostor_trials: 6 };
  const valid = speakerCalibrationView({ speakers, calibration: { state: "valid", report } });
  assert.match(valid.status, /阈值 0\.61 · 本人认对 6\/6 · 认成别人 0\/6/);
  assert.match(speakerCalibrationView({ speakers, calibration: { state: "stale", report } }).status, /需要重新标定/);
});

test("固件推送记录：只有设备上报新版本才算升级；到期或取消后不能再取消", async () => {
  const { firmwareDeliveryView } = await import("../src/voiceState.js");
  const base = { device_report_status: "not_reported", download_status: "pending", expires_at: 200 };
  assert.deepEqual(firmwareDeliveryView(base, 100), { text: "等待设备检查更新（重启设备即可）", cancellable: true });
  assert.match(firmwareDeliveryView({ ...base, download_status: "downloading" }, 100).text, /已开始下载/);
  assert.equal(firmwareDeliveryView({ ...base, download_status: "downloading" }, 100).cancellable, true);
  assert.match(firmwareDeliveryView({ ...base, download_status: "unknown" }, 100).text, /结果未知/);
  assert.match(firmwareDeliveryView(base, 300).text, /已失效/);
  assert.equal(firmwareDeliveryView(base, 300).cancellable, false);
  assert.match(firmwareDeliveryView({ ...base, download_status: "downloading" }, 300).text, /核对设备当前版本/);
  assert.match(firmwareDeliveryView({ ...base, device_report_status: "reported", download_status: "downloaded" }, 300).text, /已升级/);
  assert.match(firmwareDeliveryView({ device_report_status: "not_reported", download_status: "pending", expires_at: 0 }, 1).text, /已失效/, "旧记录没有到期时间");
});

test("Agent 卡：严格模式未开时提示；CLI 不可用时给原因；运行记录可读", async () => {
  const { agentView } = await import("../src/voiceState.js");
  assert.equal(agentView({ configured: false }).summary, "未开启");
  const noStrict = agentView({ configured: true, strict_mode: false, providers: [{ provider: "codex", ready: false, error_code: "agent_strict_mode_required" }] });
  assert.equal(noStrict.summary, "已开启 · 需要严格模式");
  assert.equal(noStrict.strictMissing, true);
  assert.equal(noStrict.providers[0].text, "需要先开启严格模式");
  const ready = agentView({ configured: true, strict_mode: true, providers: [
    { provider: "claude_code", ready: true, version: "2.1.283 (Claude Code)" },
    { provider: "codex", ready: true, version: "codex-cli 0.157.1", source: "auto" },
  ],
    runs: [{ id: "r", status: "cancelled", error_code: "agent_stopped", output: "" }, { id: "s", status: "running", stoppable: true }] });
  assert.equal(ready.summary, "可用");
  assert.equal(ready.providers[0].text, "可用（2.1.283 (Claude Code)）");
  assert.equal(ready.providers[1].text, "可用（codex-cli 0.157.1） · 自动读取");
  const fallback = agentView({ configured: true, strict_mode: true, providers: [{ provider: "codex", ready: true, version: "codex-cli 0.157.1", source: "auto_fallback" }] });
  assert.equal(fallback.providers[0].text, "可用（codex-cli 0.157.1） · 已自动适配当前设备");
  assert.equal(ready.runs[0].statusText, "已停止");
  assert.equal(ready.runs[0].detail, "已手动停止");
  assert.equal(ready.runs[1].stoppable, true);
});

test("内置云端模型：全量模型列表地址推导、自动拉取条件与下拉多词查询过滤", async () => {
  const {
    DOUBAO_MODEL_OPTIONS,
    canAutoFetchModels,
    filterModelOptions,
    modelsListError,
    modelsListKey,
    modelsListUrl,
  } = await import("../src/voiceState.js");
  assert.equal(modelsListUrl(" https://api.example.test/v1/ "), "https://api.example.test/v1/models");
  assert.equal(modelsListUrl("https://api.example.test/v1/chat/completions"), "https://api.example.test/v1/models");
  assert.equal(modelsListUrl("https://api.example.test/v1/audio/transcriptions/"), "https://api.example.test/v1/models");
  assert.equal(modelsListUrl("https://api.example.test/v1/audio/speech"), "https://api.example.test/v1/models");
  assert.equal(modelsListUrl("https://api.example.test/v1/models"), "https://api.example.test/v1/models");

  assert.equal(modelsListError({ url: "" }), "请先填写地址");
  assert.equal(modelsListError({ url: "wss://x" }), "地址必须以 http:// 或 https:// 开头");
  assert.equal(modelsListError({ kind: "doubao", url: "" }), "");

  assert.equal(canAutoFetchModels({ url: "https://api.example.test/v1", api_key: "" }, { key_set: false }), false, "公有云未填密钥时不自动盲发");
  assert.equal(canAutoFetchModels({ url: "https://api.example.test/v1", api_key: "sk-x" }, { key_set: false }), true);
  assert.equal(canAutoFetchModels({ url: "https://api.example.test/v1", api_key: "" }, { key_set: true }), true, "本机已存密钥可直接自动拉取");
  assert.equal(canAutoFetchModels({ url: "http://127.0.0.1:11434/v1", api_key: "" }, { key_set: false }), true, "本机回环服务免密钥可自动拉取");
  assert.equal(canAutoFetchModels({ kind: "doubao", url: "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async", api_key: "k" }, {}), false);
  assert.notEqual(
    modelsListKey({ url: "https://a.example.test/v1", api_key: "k1" }, {}),
    modelsListKey({ url: "https://a.example.test/v1", api_key: "k2" }, {}),
  );

  const remote = [
    "cline-pass/deepseek-v4.1-flash",
    "Qwen/Qwen2.5-7B-Instruct",
    "FunAudioLLM/SenseVoiceSmall",
    "MOSS/CosyVoice2-0.5B",
    "Qwen/Qwen2.5-Omni-7B",
    "Qwen/Qwen2-Audio-7B-Instruct",
    "BAAI/bge-m3",
  ];
  const all = filterModelOptions(remote, "Qwen/Qwen2.5-7B-Instruct", false);
  assert.equal(all.length, 7, "未开启分区过滤时返回全部模型");
  assert.equal(all[0].hint, "ClinePass 订阅");
  assert.equal(all[0].displayHint, "ClinePass 订阅 · 大模型");
  assert.equal(all[2].displayHint, "语音识别");
  assert.equal(all[3].displayHint, "语音合成");
  assert.equal(all[4].displayHint, "大模型 · 语音识别 · 语音合成", "Omni 全能模型标注三项用途");
  assert.equal(all[5].displayHint, "大模型 · 语音识别", "Audio-Instruct 标注两项用途");

  // 按分区自动筛选：多能力模型同时出现在它支持的多个分区里，向量模型不污染任何分区
  assert.deepEqual(
    filterModelOptions(remote, "", false, { section: "llm", onlyMatched: true }).map((item) => item.id),
    ["cline-pass/deepseek-v4.1-flash", "Qwen/Qwen2.5-7B-Instruct", "Qwen/Qwen2.5-Omni-7B", "Qwen/Qwen2-Audio-7B-Instruct"],
  );
  assert.deepEqual(
    filterModelOptions(remote, "", false, { section: "asr", onlyMatched: true }).map((item) => item.id),
    ["FunAudioLLM/SenseVoiceSmall", "Qwen/Qwen2.5-Omni-7B", "Qwen/Qwen2-Audio-7B-Instruct"],
  );
  assert.deepEqual(
    filterModelOptions(remote, "", false, { section: "tts", onlyMatched: true }).map((item) => item.id),
    ["MOSS/CosyVoice2-0.5B", "Qwen/Qwen2.5-Omni-7B"],
  );
  assert.deepEqual(
    filterModelOptions(remote, "订阅 flash", true).map((item) => item.id),
    ["cline-pass/deepseek-v4.1-flash"],
  );
  assert.deepEqual(
    filterModelOptions(remote, "sense small", true).map((item) => item.id),
    ["FunAudioLLM/SenseVoiceSmall"],
  );
  assert.ok(DOUBAO_MODEL_OPTIONS.asr.length >= 2 && DOUBAO_MODEL_OPTIONS.tts.length >= 2);
});

test("内置模型自由混搭视图与一键切换云端/本地载荷（云端配置保留备用）", async () => {
  const { builtinSectionSourceView, builtinSourceSwitchPayload, recommendationState } = await import("../src/voiceState.js");
  const status = {
    models: {
      llm: { configured: true, url: "https://llm.test/v1", model: "qwen-max", key_set: true },
      asr: { configured: true, url: "https://asr.test/v1/audio/transcriptions", model: "FunAudioLLM/SenseVoiceSmall", key_set: true },
      tts: { configured: true, url: "https://tts.test/v1/audio/speech", model: "MOSS/TTS-1", voice: "alloy", speed: 1, key_set: true },
    },
    local: {
      settings: { asr: false, tts: false, vad: false, asr_model: "sense_voice", tts_model: "kokoro", tts_speaker: 50, tts_speed: 1 },
      models: [
        { id: "silero_vad", kind: "vad", label: "Silero VAD", installed: true },
        { id: "silero_vad_v6", kind: "vad", label: "Silero v6.2", installed: false },
        { id: "ten_vad", kind: "vad", label: "TEN-VAD", installed: false },
        { id: "sense_voice", kind: "asr", label: "SenseVoice 2024", installed: false },
        { id: "kokoro", kind: "tts", label: "Kokoro v1.0", installed: false, voices: { default: 50, max: 53 } },
        { id: "kokoro_v11", kind: "tts", label: "Kokoro v1.1", installed: true, voices: { default: 3, max: 102 } },
      ],
    },
  };
  // 默认三项均走云端、判停走内置能量判停；tts 虽然当前选中的 kokoro 未安装，但同类别 kokoro_v11 已安装
  assert.equal(builtinSectionSourceView("llm", status).activeText, "云端（qwen-max）");
  assert.equal(builtinSectionSourceView("asr", status).activeText, "云端（FunAudioLLM/SenseVoiceSmall）");
  const vadEnergyView = builtinSectionSourceView("vad", status);
  assert.equal(vadEnergyView.source, "energy");
  assert.equal(vadEnergyView.selectValue, "energy");
  assert.equal(vadEnergyView.activeText, "内置能量判停（免下载）");
  assert.deepEqual(
    vadEnergyView.options.map((opt) => [opt.value, opt.label, opt.installed]),
    [
      ["energy", "内置能量判停（免下载）", true],
      ["local:silero_vad", "本地 · Silero VAD", true],
      ["local:silero_vad_v6", "本地 · Silero v6.2 · 推荐（未下载）", false],
      ["local:ten_vad", "本地 · TEN-VAD（未下载）", false],
    ],
  );
  // “当前语音链路”下拉框下方的推荐：没选推荐时给出可点的推荐项，已选时显示已是推荐，没有推荐项的环节为 null
  assert.deepEqual(recommendationState("vad", "energy"), {
    value: "local:silero_vad_v6",
    chosen: false,
    name: "Silero v6.2",
    why: "噪声下不误触发、听得最准",
  });
  // n111：推荐识别与新安装默认组合一致，改为 Qwen3-ASR
  assert.equal(recommendationState("asr", "local:qwen3_asr_0_6b").chosen, true);
  assert.equal(recommendationState("asr", "local:sense_voice").chosen, false);
  assert.equal(recommendationState("tts", "local:kokoro_v11").chosen, false);
  // n128：推荐合成与新安装默认一致，改为 Qwen3-TTS 1.7B
  assert.equal(recommendationState("tts", "local:qwen3_tts_1_7b").chosen, true);
  assert.equal(recommendationState("tts", "local:kokoro").chosen, false);
  // 五栏都有推荐行（上下对齐）：大模型推荐云端，Jev 只给中性提示
  assert.equal(recommendationState("llm", "cloud").chosen, true);
  assert.equal(recommendationState("jev", "off").neutral, true);
  const toLocalVad = builtinSourceSwitchPayload(status, "vad", "local:silero_vad");
  assert.equal(toLocalVad.vad, true);
  assert.equal(toLocalVad.vad_model, "silero_vad");
  const backToEnergyVad = builtinSourceSwitchPayload({ ...status, local: { ...status.local, settings: toLocalVad } }, "vad", "energy");
  assert.equal(backToEnergyVad.vad, false);
  assert.equal(builtinSectionSourceView("llm", status).activeText, "云端（qwen-max）");
  assert.equal(builtinSectionSourceView("asr", status).activeText, "云端（FunAudioLLM/SenseVoiceSmall）");
  const ttsCloudView = builtinSectionSourceView("tts", status);
  assert.equal(ttsCloudView.source, "cloud");
  assert.equal(ttsCloudView.selectValue, "cloud");
  assert.equal(ttsCloudView.installedLocalModel?.id, "kokoro_v11");
  assert.deepEqual(
    ttsCloudView.options.map((opt) => [opt.value, opt.label, opt.installed]),
    [
      ["cloud", "云端（MOSS/TTS-1）", true],
      ["local:kokoro", "本地 · Kokoro v1.0（未下载）", false],
      ["local:kokoro_v11", "本地 · Kokoro v1.1", true],
    ],
  );

  // 从顶部下拉框直接选择 local:kokoro_v11：自动改选 kokoro_v11 与默认音色 3，且不动识别开关
  const toLocalTts = builtinSourceSwitchPayload(status, "tts", "local:kokoro_v11");
  assert.equal(toLocalTts.tts, true);
  assert.equal(toLocalTts.asr, false);
  assert.equal(toLocalTts.tts_model, "kokoro_v11");
  assert.equal(toLocalTts.tts_speaker, 3);

  // 切换后：语音识别走云端、语音合成走本地、大模型走云端，且云端 TTS 配置仍保留在 status.models.tts
  const mixedStatus = {
    ...status,
    local: { ...status.local, settings: toLocalTts },
  };
  const ttsLocalView = builtinSectionSourceView("tts", mixedStatus);
  assert.equal(ttsLocalView.source, "local");
  assert.equal(ttsLocalView.selectValue, "local:kokoro_v11");
  assert.equal(ttsLocalView.localReady, true);
  assert.equal(ttsLocalView.cloudConfigured, true);
  assert.equal(ttsLocalView.activeText, "本地（Kokoro v1.1）");

  // 从顶部下拉框选回 cloud
  const backToCloud = builtinSourceSwitchPayload(mixedStatus, "tts", "cloud");
  assert.equal(backToCloud.tts, false);
  assert.equal(backToCloud.tts_model, "kokoro_v11");

  // 按真实语音执行链路排序：拾音判停(vad) -> 语音识别(asr) -> Jev 前置粗筛(jev) -> 大模型(llm) -> 语音合成(tts)
  const { MIX_SECTIONS, builtinJevSummary, jevModelError } = await import("../src/voiceState.js");
  assert.deepEqual(MIX_SECTIONS.map((s) => s.key), ["vad", "asr", "jev", "llm", "tts"]);
  const jevUnconfigured = builtinSectionSourceView("jev", status);
  assert.equal(jevUnconfigured.selectValue, "off");
  assert.equal(jevUnconfigured.options[1].installed, false);
  assert.match(jevUnconfigured.options[1].label, /需配密钥/);
  const readyJevStatus = {
    ...status,
    jev: { key_set: true, model: "typesafe/jev-1.14", voice_enabled: false, feedback_enabled: true },
    local: { ...status.local, jev_key_configured: true },
  };
  assert.equal(builtinJevSummary(readyJevStatus), "加工反馈开（typesafe/jev-1.14） · 语音待用 typesafe/jev-1.14");
  const switchTo113 = builtinSourceSwitchPayload(readyJevStatus, "jev", "jev:typesafe/jev-1.13");
  assert.equal(switchTo113.jev_filter_enabled, true);
  assert.equal(switchTo113.jev_model, "typesafe/jev-1.13");
  const switchOff = builtinSourceSwitchPayload({ ...readyJevStatus, local: { ...readyJevStatus.local, settings: switchTo113 } }, "jev", "off");
  assert.equal(switchOff.jev_filter_enabled, false);
  assert.equal(switchOff.jev_model, "typesafe/jev-1.13", "关闭 Jev 筛选时保留已选模型版本作备用");
  assert.equal(jevModelError("typesafe/jev-1.14"), "");
  assert.match(jevModelError("laya_multilingual"), /typesafe\/jev-/);
  assert.match(jevModelError("gpt-4o"), /typesafe\/jev-/);
  const switchToLocalLaya = builtinSourceSwitchPayload(readyJevStatus, "jev", "local:laya_multilingual");
  assert.equal(switchToLocalLaya.jev_filter_enabled, true);
  assert.equal(switchToLocalLaya.jev_model, "laya_multilingual");
  const localLayaReadyStatus = {
    ...status,
    jev: { key_set: false, local_installed: true, model: "laya_multilingual", voice_enabled: true, feedback_enabled: false },
    local: {
      ...status.local,
      jev_key_configured: true,
      settings: { ...status.local.settings, jev_filter_enabled: true, jev_model: "laya_multilingual" },
    },
  };
  assert.equal(builtinJevSummary(localLayaReadyStatus), "使用本地模型");
  assert.equal(builtinSectionSourceView("jev", localLayaReadyStatus).selectValue, "local:laya_multilingual");
});
test("同源服务商地址/密钥复用、服务端 model_sections 融合与 TTS 常用音色预设", async () => {
  const {
    applyDefaultTtsVoice,
    canAutoFetchModels,
    chatOnlyGatewayName,
    filterModelOptions,
    finalUrl,
    findPeerCloudSource,
    sectionInputError,
    ttsVoiceOptionsFor,
  } = await import("../src/voiceState.js");
  const status = {
    models: {
      llm: { configured: true, url: "https://api.siliconflow.cn/v1", model: "Qwen/Qwen2.5-7B-Instruct", key_set: true },
    },
  };
  // 未填地址时可一键复用大模型地址与密钥；填入同一基础地址后识别为同源并可免重填密钥自动拉取
  const emptyPeer = findPeerCloudSource("asr", status, "");
  assert.equal(emptyPeer.reusable?.baseUrl, "https://api.siliconflow.cn/v1");
  assert.equal(emptyPeer.reusable?.keySet, true);
  assert.equal(emptyPeer.sameOrigin, null);

  const samePeer = findPeerCloudSource("asr", status, "https://api.siliconflow.cn/v1/audio/transcriptions");
  assert.equal(samePeer.sameOrigin?.section, "llm");
  assert.equal(
    canAutoFetchModels({ url: "https://api.siliconflow.cn/v1", api_key: "" }, { key_set: false }, status, "asr"),
    true,
    "同源地址直接复用已配置分区的密钥自动拉取模型列表",
  );
  // Cline / OpenRouter / DeepSeek 等仅对话网关：不对语音识别/合成暴露“一键复用”，手动填入时报错且不拼凑 /audio/transcriptions
  const clineStatus = {
    models: {
      llm: { configured: true, url: "https://api.cline.bot/api/v1", model: "cline-pass/deepseek-v4.1-flash", key_set: true },
    },
  };
  assert.equal(chatOnlyGatewayName("https://api.cline.bot/api/v1"), "Cline (api.cline.bot)");
  assert.equal(findPeerCloudSource("asr", clineStatus, "").reusable, null, "Cline 仅支持大模型，不在 ASR 提供复用按钮");
  assert.equal(findPeerCloudSource("tts", clineStatus, "").reusable, null, "Cline 仅支持大模型，不在 TTS 提供复用按钮");
  assert.equal(finalUrl("asr", "https://api.cline.bot/api/v1", "openai"), "", "仅对话网关在 ASR 不拼凑虚假 /audio/transcriptions");
  assert.match(
    sectionInputError("asr", { url: "https://api.cline.bot/api/v1", api_key: "", model: "whisper-1" }),
    /仅提供大模型对话接口/,
  );
  // 当服务商返回的全部是纯文本大模型时，ASR/TTS 的 onlyMatched 筛选返回空数组，绝不把纯文本大模型静默冒充语音模型列出
  assert.deepEqual(
    filterModelOptions(["cline-pass/deepseek-v4.1-flash", "Qwen/Qwen2.5-7B-Instruct"], "", false, {
      section: "asr",
      onlyMatched: true,
    }),
    [],
  );
  // 服务端返回原生 model_sections 时，即使模型名字不带 tts/asr 也能零误差筛出
  const customModels = ["vendor/custom-voice-v1", "vendor/custom-embed-v1"];
  const modelSections = {
    "vendor/custom-voice-v1": ["tts"],
    "vendor/custom-embed-v1": [],
  };
  assert.deepEqual(
    filterModelOptions(customModels, "", false, { section: "tts", onlyMatched: true, modelSections }).map((m) => m.id),
    ["vendor/custom-voice-v1"],
  );

  // TTS 常用音色预设与选模型自动填默认音色（CosyVoice 动态带模型名前缀）
  const cosyForm = applyDefaultTtsVoice({ url: "https://api.siliconflow.cn/v1", model: "", voice: "", speed: "1" }, "FunAudioLLM/CosyVoice2-0.5B");
  assert.equal(cosyForm.voice, "FunAudioLLM/CosyVoice2-0.5B:anna");
  assert.ok(ttsVoiceOptionsFor(cosyForm).some((opt) => opt.id === "FunAudioLLM/CosyVoice2-0.5B:alex"));
  const switchedCosy = applyDefaultTtsVoice(cosyForm, "FunAudioLLM/CosyVoice-300M");
  assert.equal(switchedCosy.voice, "FunAudioLLM/CosyVoice-300M:anna", "切换 CosyVoice 模型时同步更新音色前缀");
  const openaiForm = applyDefaultTtsVoice(switchedCosy, "tts-1");
  assert.equal(openaiForm.voice, "alloy", "切回 OpenAI 合成模型时换成 alloy 默认音色");
});

test("schema 14 设备信息快照：缺字段显示破折号，AEC 只认设备上报", async () => {
  const { builtinDeviceInfoView } = await import("../src/voiceState.js");
  const value = (view, label) => view.rows.find(([name]) => name === label)[1];

  const empty = builtinDeviceInfoView({});
  assert.equal(empty.hasInfo, false);
  assert.equal(value(empty, "固件版本"), "—");
  assert.equal(value(empty, "服务端 AEC 声明"), "未上报", "没有 hello 就不猜");

  const device = {
    firmware_version: "2.4.0",
    info_json: JSON.stringify({
      language: "zh-CN",
      flash_size: 16 * 1024 * 1024,
      minimum_free_heap_size: "81920",
      chip_model_name: "esp32s3",
      mac_address: "aa:bb:cc:dd:ee:ff",
      uuid: "uuid-1",
      application: { name: "xiaozhi", version: "2.5.0", idf_version: "v6.1.0", compile_time: "Nov  1 2026" },
    }),
    hello_json: JSON.stringify({
      protocol_version: 1,
      transport: "websocket",
      aec: true,
      mcp: true,
      audio: { format: "opus", sample_rate: 24000, channels: 1, frame_duration: 60 },
    }),
    info_at: 12,
  };
  const view = builtinDeviceInfoView(device);
  assert.equal(value(view, "固件版本"), "2.5.0", "以上报的 application.version 为准");
  assert.equal(value(view, "服务端 AEC 声明"), "已声明");
  assert.equal(value(view, "Flash"), "16 MB");
  assert.equal(value(view, "最低剩余内存"), "80 KB（开机以来最低）", "固件把最低剩余内存报成字符串");
  assert.equal(value(empty, "最低剩余内存"), "—", "没上报就不猜");
  assert.equal(value(view, "上行音频"), "24000 Hz · opus · 60 ms");
  assert.equal(value(view, "MAC"), "aa:bb:cc:dd:ee:ff");
  assert.equal(view.updatedAt, 12);

  const off = builtinDeviceInfoView({ hello_json: JSON.stringify({ aec: false }) });
  assert.equal(value(off, "服务端 AEC 声明"), "未声明", "只有设备明确上报 false 才显示未声明");
  assert.equal(value(off, "固件版本"), "—", "没有版本就不猜");
  // 真实固件是设备端 AEC（CONFIG_USE_DEVICE_AEC），hello 里根本没有 aec 字段
  const none = builtinDeviceInfoView({ hello_json: JSON.stringify({ mcp: true }) });
  assert.equal(
    value(none, "服务端 AEC 声明"),
    "未上报",
    "设备没上报就不能显示成未声明，更不能当成设备端 AEC 已开启",
  );
  assert.equal(value(none, "设备端回声消除").includes("不推断"), true);
  // 实际拾音模式：判断设备端 AEC 的行为证据，只显示设备真的用过的模式
  const mode = (json) => value(builtinDeviceInfoView({ listen_json: JSON.stringify(json) }), "实际拾音模式");
  assert.equal(builtinDeviceInfoView({}).rows.find(([l]) => l === "实际拾音模式")[1], "未上报");
  assert.match(mode({ mode: "realtime" }), /设备端 AEC 开启/);
  assert.match(mode({ mode: "auto" }), /关闭或未启用/);
  assert.match(mode({ mode: "manual" }), /无法判断/);
  assert.equal(mode({ mode: "unknown-mode" }), "未上报", "不认识的模式不猜");
  assert.equal(builtinDeviceInfoView({ listen_json: "{oops" }).rows.length > 0, true);
  assert.equal(value(off, "固件版本"), "—", "没有版本就不猜");
  assert.equal(builtinDeviceInfoView({ info_json: "{oops" }).hasInfo, false, "坏 JSON 不抛异常");
});

test("顶部切换 Jev 开关后编辑并保存语音体验，不会把未手改的 Jev 开关覆盖回旧值", async () => {
  const {
    EXPERIENCE_KEYS,
    builtinJevForm,
    builtinSourceSwitchPatch,
    localGroupPatch,
    localSettingsForm,
    syncJevDraft,
    syncLocalDraft,
  } = await import("../src/voiceState.js");
  const initialBaseline = localSettingsForm({ jev_filter_enabled: false, barge_in_ms: 400 });
  // 顶部切换仅生成最小增量补丁，不携带无关字段
  assert.deepEqual(
    builtinSourceSwitchPatch({ local: { settings: initialBaseline } }, "jev", "jev:typesafe/jev-1.14"),
    { jev_filter_enabled: true, jev_model: "typesafe/jev-1.14" },
  );
  assert.deepEqual(
    builtinSourceSwitchPatch({ local: { settings: initialBaseline } }, "jev", "off"),
    { jev_filter_enabled: false },
  );

  // 用户尚未编辑体验卡片，通过顶部第 5 栏下拉框将 jev_filter_enabled 开启为 true
  const nextBaseline = localSettingsForm({ jev_filter_enabled: true, barge_in_ms: 400 });
  const syncedDraft = syncLocalDraft(initialBaseline, nextBaseline, initialBaseline, EXPERIENCE_KEYS);
  assert.equal(syncedDraft.jev_filter_enabled, true, "未手动编辑过的字段应跟随新 baseline 更新");

  // 随后用户仅修改插话时长并保存“语音体验”
  const editedDraft = { ...syncedDraft, barge_in_ms: "500" };
  const patch = localGroupPatch(nextBaseline, editedDraft, EXPERIENCE_KEYS);
  assert.deepEqual(patch, { barge_in_ms: 500 }, "局部保存只提交实际改动字段，绝不回写旧 jev_filter_enabled=false");

  // 反向场景：即使草稿里原本已手改了插话时长，外部关闭 Jev 后保存体验仍保持 Jev 关闭
  const preEdited = { ...nextBaseline, barge_in_ms: "520" };
  const closedBaseline = localSettingsForm({ jev_filter_enabled: false, barge_in_ms: 400 });
  const syncedAfterClose = syncLocalDraft(nextBaseline, closedBaseline, preEdited, EXPERIENCE_KEYS);
  assert.equal(syncedAfterClose.jev_filter_enabled, false, "外部关闭 Jev 必须同步到草稿，防止重新打开外传");
  assert.equal(syncedAfterClose.barge_in_ms, "520", "用户已手改的插话时长继续保留");
  assert.deepEqual(localGroupPatch(closedBaseline, syncedAfterClose, EXPERIENCE_KEYS), { barge_in_ms: 520 });

  // Jev 卡片在用户手填备用密钥或勾选反馈开关未保存时，顶部切换语音开关不会冲掉未保存草稿
  const jevPrev = builtinJevForm({ jev: { model: "typesafe/jev-1.14", voice_enabled: false, feedback_enabled: false } });
  const jevEdited = { ...jevPrev, api_key: "sk-or-draft", feedback_enabled: true };
  const jevNext = builtinJevForm({ jev: { model: "typesafe/jev-1.13", voice_enabled: true, feedback_enabled: false } });
  assert.deepEqual(syncJevDraft(jevPrev, jevNext, jevEdited), {
    api_key: "sk-or-draft",
    model: "typesafe/jev-1.13",
    voice_enabled: true,
    feedback_enabled: true,
  });
});

test("MOSS 全息语音孪生与全局机械眼：三链路自适应且绝不伪造音频振幅或泄漏密钥", async () => {
  const { buildTwinWaveBars, globalEyeSensorView, isMossTwinConversing, mossEyeCorePalette, mossEyeTwinView } = await import("../src/voiceState.js");

  // 1. 内置服务链路：随真实 60ms 音频振幅驱动声波，记录识别字数、已播句数与工具名
  const builtinIdle = mossEyeTwinView({
    mode: "builtin",
    builtinStatus: { running: false, sessions: [], events: [] },
  });
  assert.equal(builtinIdle.visualState, "offline");
  assert.equal(builtinIdle.sourceBadge, "内置语音");
  assert.equal(isMossTwinConversing(builtinIdle.visualState), false);
  assert.equal(builtinIdle.level, 0);
  assert.equal(builtinIdle.bars.length, 12);

  const builtinWaiting = mossEyeTwinView({
    mode: "builtin",
    builtinStatus: { running: true, mode: "chat", sessions: [], events: [] },
  });
  assert.equal(builtinWaiting.visualState, "waiting", "内置服务已启动但无设备连接时显示待设备态而非已连待命");
  assert.equal(isMossTwinConversing(builtinWaiting.visualState), false);
  assert.equal(builtinWaiting.headline, "内置服务运行中 · 等待小智连接");
  assert.equal(builtinWaiting.metrics.find((m) => m.label === "播报/路由").value, "等待连接");
  assert.notDeepEqual(builtinWaiting.bars, builtinIdle.bars);

  const builtinSpeaking = mossEyeTwinView({
    mode: "builtin",
    builtinStatus: {
      running: true,
      mode: "chat",
      sessions: [
        { session_id: "s1", state: "idle", level: 0 },
        {
          session_id: "s2",
          state: "speaking",
          level: 78,
          utterance_chars: 12,
          spoken_sentences: 3,
          active_tool: "laser_workflow_tool",
          emotion: "happy",
        },
      ],
      events: [{ at: 1, text: "首句延迟：420 ms（说完到首句音频就绪）" }],
    },
  });
  assert.equal(builtinSpeaking.visualState, "speaking");
  assert.equal(isMossTwinConversing(builtinSpeaking.visualState), true);
  assert.equal(builtinSpeaking.level, 78);
  assert.equal(builtinSpeaking.activePolling, true);
  assert.ok(builtinSpeaking.bars[5] > builtinSpeaking.bars[0], "中央声波柱按对称权重高于边缘");
  assert.deepEqual(builtinSpeaking.bars, buildTwinWaveBars("speaking", 78));
  assert.equal(builtinSpeaking.metrics.find((m) => m.label === "实时振幅").value, "78%");
  assert.equal(builtinSpeaking.metrics.find((m) => m.label === "本轮识别").value, "12 字");
  assert.equal(builtinSpeaking.metrics.find((m) => m.label === "播报/路由").value, "已播 3 句");

  // 2. 2026-11-17 删除自建链路：遗留的 self_hosted 取值按官方链路显示；云端事件同样兜底脱敏
  const legacy = mossEyeTwinView({
    mode: "self_hosted",
    status: { mcp_endpoint: "wss://api.example.test/mcp/?token=***", bridge: { connected: true } },
    mcpStatus: { configured: true, connected: true, recent_events: ["[info] connected api_key=sk-secret-value-123"] },
  });
  assert.equal(legacy.mode, "official");
  assert.equal(legacy.sourceBadge, "官方小智");
  assert.equal(legacy.headline, "小智云端连接正常 · 等待语音指令");
  assert.equal(legacy.level, 0, "非内置链路不伪造音频振幅");
  assert.equal(legacy.subline.includes("sk-secret-value-123"), false, "事件文字必须脱敏");

  // 3. 官方云端链路：同步云端 MCP 握手、消息帧数、最近工具调用与审批警戒
  const official = mossEyeTwinView({
    mode: "official",
    status: { mcp_endpoint: "wss://api.example.test/mcp/?token=***", bridge: { connected: true } },
    mcpStatus: {
      configured: true,
      connected: true,
      messages_count: 19,
      last_request: "tools/call: get_status_tool",
      last_request_time: "14:20:08",
      tools_count: 19,
    },
  });
  assert.equal(official.visualState, "pulse");
  assert.equal(official.sourceBadge, "官方小智");
  assert.equal(isMossTwinConversing(official.visualState), false, "单次工具回包不视为持续语音对话态");
  assert.equal(official.level, 0);
  assert.equal(official.metrics.find((m) => m.label === "指令帧数").value, "19 帧");

  // 4. 全局左侧栏机械眼（globalEyeSensorView）：跨页面跟随语音、MCP、待审批数、激光硬件握手与雕刻加工任务
  assert.equal(
    globalEyeSensorView({ voiceStatus: { mode: "builtin", phase: "listening", level: 64, device_sessions: 1 } }).visualState,
    "listening",
  );
  assert.equal(
    globalEyeSensorView({ voiceStatus: { mode: "builtin", phase: "speaking", level: 85, device_sessions: 1 }, approvalCount: 2 }).visualState,
    "alert",
    "待审批告警优先提示",
  );
  const hwOnlineEye = globalEyeSensorView({
    voiceStatus: { mode: "official" },
    mcpStatus: { connected: false },
    connectionStatus: { connected: true, checkedAt: 1700000000000 },
  });
  assert.equal(hwOnlineEye.hardwareState, "online", "雕刻机握手通过后外环点亮 online");
  assert.equal(hwOnlineEye.visualState, "idle", "即使语音未连接，雕刻机就绪时也不显示死寂 offline");
  assert.equal(hwOnlineEye.shortBadge, "雕刻机已连");
  assert.match(hwOnlineEye.label, /雕刻机已连接/);

  const offlineEye = globalEyeSensorView({
    voiceStatus: { mode: "official" },
    mcpStatus: { connected: false },
  });
  assert.equal(offlineEye.visualState, "offline");
  assert.equal(offlineEye.shortBadge, "未连接 · 待机");

  const officialCloudEye = globalEyeSensorView({
    voiceStatus: { mode: "official" },
    mcpStatus: { connected: true },
  });
  assert.equal(officialCloudEye.visualState, "idle");
  assert.equal(officialCloudEye.shortBadge, "官方小智已连");

  const officialBothEye = globalEyeSensorView({
    voiceStatus: { mode: "official" },
    mcpStatus: { connected: true },
    connectionStatus: { connected: true, checkedAt: 1700000000000 },
  });
  assert.equal(officialBothEye.shortBadge, "雕刻机·官方小智");

  const builtinStoppedLaserEye = globalEyeSensorView({
    voiceStatus: { mode: "builtin", device_sessions: null },
    connectionStatus: { connected: true, checkedAt: 1700000000000 },
  });
  assert.equal(builtinStoppedLaserEye.shortBadge, "雕刻机已连");

  const builtinStoppedFaultEye = globalEyeSensorView({
    voiceStatus: { mode: "builtin", device_sessions: null },
    connectionStatus: { connected: false, checkedAt: 1700000000000 },
  });
  assert.equal(builtinStoppedFaultEye.shortBadge, "雕刻机未连接");

  const builtinWaitingEye = globalEyeSensorView({
    voiceStatus: { mode: "builtin", device_sessions: 0 },
  });
  assert.equal(builtinWaitingEye.visualState, "waiting", "仅内置服务启动、小智与雕刻机未连时为 waiting 态");
  assert.equal(builtinWaitingEye.shortBadge, "内置服务已启");
  assert.match(builtinWaitingEye.label, /内置服务已启动 · 小智未连接/);

  const builtinWaitingWithLaserEye = globalEyeSensorView({
    voiceStatus: { mode: "builtin", device_sessions: 0 },
    connectionStatus: { connected: true, checkedAt: 1700000000000 },
  });
  assert.equal(builtinWaitingWithLaserEye.visualState, "idle");
  assert.equal(builtinWaitingWithLaserEye.hardwareState, "online");
  assert.equal(builtinWaitingWithLaserEye.shortBadge, "雕刻机·服务已启");

  const builtinOneXiaozhiEye = globalEyeSensorView({
    voiceStatus: { mode: "builtin", device_sessions: 1 },
  });
  assert.equal(builtinOneXiaozhiEye.visualState, "idle");
  assert.equal(builtinOneXiaozhiEye.shortBadge, "小智已连");

  const builtinConnectedEye = globalEyeSensorView({
    voiceStatus: { mode: "builtin", device_sessions: 2 },
  });
  assert.equal(builtinConnectedEye.visualState, "idle");
  assert.equal(builtinConnectedEye.shortBadge, "小智已连 (2台)");

  const builtinBothConnectedEye = globalEyeSensorView({
    voiceStatus: { mode: "builtin", device_sessions: 1 },
    connectionStatus: { connected: true, checkedAt: 1700000000000 },
  });
  assert.equal(builtinBothConnectedEye.visualState, "idle");
  assert.equal(builtinBothConnectedEye.shortBadge, "雕刻机·小智已连");

  const engravingEye = globalEyeSensorView({
    voiceStatus: { mode: "builtin", device_sessions: 1 },
    connectionStatus: { connected: true, checkedAt: 1700000000000 },
    activeJobs: [{ jobId: "job-1", percent: 62, unknown: false }],
  });
  assert.equal(engravingEye.visualState, "engraving", "激光雕刻进行中切换为 engraving 激光态");
  assert.equal(engravingEye.hardwareState, "engraving");
  assert.equal(engravingEye.jobProgress, 62);
  assert.equal(engravingEye.shortBadge, "正在发送 62%");
  assert.match(engravingEye.label, /雕刻机加工中 62%/);

  const engravingWhileSpeaking = globalEyeSensorView({
    voiceStatus: { mode: "builtin", phase: "speaking", level: 74, device_sessions: 1 },
    activeJobs: [{ jobId: "job-1", percent: 45, unknown: false }],
  });
  assert.equal(engravingWhileSpeaking.visualState, "speaking", "边雕刻边说话时内核跟随语音播报振幅");
  assert.equal(engravingWhileSpeaking.hardwareState, "engraving", "边雕刻边说话时外环同步保持激光加工高速旋转");
  assert.equal(engravingWhileSpeaking.shortBadge, "播报中 · 正在发送 45%");

  const uncertainJobEye = globalEyeSensorView({
    voiceStatus: { mode: "official" },
    activeJobs: [{ jobId: "job-2", unknown: true }],
  });
  assert.equal(uncertainJobEye.visualState, "alert", "连接异常的未知状态加工任务触发 alert 警戒");
  assert.equal(uncertainJobEye.hardwareState, "fault");
  assert.equal(uncertainJobEye.shortBadge, "雕刻机连接异常");

  // 在线小智设备行：区分 MQTT 常连待唤醒 vs 已开麦在听 / 思考 / 调工具 / 正在回答
  const { builtinDeviceLivePhaseView } = await import("../src/voiceState/devices.js");
  assert.equal(builtinDeviceLivePhaseView(null), null);
  assert.deepEqual(builtinDeviceLivePhaseView({ state: "idle", transport: "mqtt" }), {
    text: "常连在线 · 待唤醒",
    active: false,
  });
  assert.deepEqual(builtinDeviceLivePhaseView({ state: "idle", transport: "ws" }), {
    text: "在线 · 待命",
    active: false,
  });
  assert.deepEqual(builtinDeviceLivePhaseView({ state: "listening", transport: "mqtt" }), {
    text: "在听你说",
    active: true,
  });
  assert.deepEqual(builtinDeviceLivePhaseView({ state: "thinking", active_tool: "laser_workflow_tool" }), {
    text: "正在调用工具",
    active: true,
  });
  assert.deepEqual(builtinDeviceLivePhaseView({ state: "speaking" }), {
    text: "正在回答",
    active: true,
  });

  // 5. 异常数值（Infinity / NaN / 负数）与急停事件短语脱敏边界
  const edgeBuiltin = mossEyeTwinView({
    mode: "builtin",
    approvalCount: Infinity,
    builtinStatus: {
      running: true,
      sessions: [{ session_id: "s1", state: "listening", level: NaN, utterance_chars: -5, spoken_sentences: Infinity }],
      events: [{ at: 2, text: "流式中间结果整句命中急停词（马上停下）：立即请求急停" }],
    },
  });
  assert.equal(edgeBuiltin.approvalAlert, false, "Infinity 不得当作有效审批数");
  assert.equal(edgeBuiltin.level, 0);
  assert.equal(edgeBuiltin.subline.includes("马上停下"), false, "急停事件括号内口语文本不回显到全息舱");
  assert.equal(edgeBuiltin.metrics.find((m) => m.label === "本轮识别").value, "—");

  // 6. 多态球核色盘与节奏映射（mossEyeCorePalette）：各状态核心渐变与未知状态回退
  assert.equal(mossEyeCorePalette("listening").tempo, "acoustic");
  assert.equal(mossEyeCorePalette("listening").accent, "#38bdf8");
  assert.equal(mossEyeCorePalette("thinking").tempo, "neural");
  assert.equal(mossEyeCorePalette("alert").tempo, "alert");
  assert.equal(mossEyeCorePalette("waiting").tempo, "standby");
  assert.equal(mossEyeCorePalette("waiting").accent, "#fbbf24");
  assert.equal(mossEyeCorePalette("offline").tempo, "dormant");
  assert.equal(mossEyeCorePalette("unknown_state").tempo, "cruise");
  assert.equal(mossEyeCorePalette("speaking").coreStops.length, 5);
  assert.equal(mossEyeCorePalette("engraving").tempo, "laser");
  assert.equal(mossEyeCorePalette("engraving").accent, "#10b981");

  // 7. 内置语音三步配通清单（builtinSetupChecklist）：按真实状态勾选，三步全绿自动隐藏
  const { builtinSetupChecklist } = await import("../src/voiceState.js");
  assert.equal(builtinSetupChecklist("official", { running: false }), null, "官方链路不显示内置三步清单");
  assert.equal(builtinSetupChecklist("builtin", null), null, "状态未就绪时不抢先假显");

  const unready = builtinSetupChecklist("builtin", {
    running: false,
    mode: "echo",
    models: {},
    local: { settings: {}, models: [] },
    devices: [],
  });
  assert.equal(unready.visible, true);
  assert.deepEqual(unready.steps.map((s) => [s.key, s.done, s.tab]), [
    ["service", false, "service"],
    ["models", false, "models"],
    ["device", false, "devices"],
  ]);
  assert.equal(unready.steps[2].group, "device-usb-provision", "尚无设备时第 3 步直达 USB 配网");

  const pendingDev = builtinSetupChecklist("builtin", {
    running: true,
    mode: "chat",
    models: { llm: { configured: true } },
    local: {
      settings: { asr: true, asr_model: "sense_voice", tts: true, tts_model: "kokoro" },
      models: [
        { id: "sense_voice", kind: "asr", label: "SenseVoice", installed: true },
        { id: "kokoro", kind: "tts", label: "Kokoro", installed: true },
      ],
    },
    devices: [{ device_id: "aa:bb", status: "pending" }],
  });
  assert.equal(pendingDev.visible, true);
  assert.deepEqual(pendingDev.steps.map((s) => s.done), [true, true, false]);
  assert.equal(pendingDev.steps[2].group, "builtin-devices", "已有待允许设备时第 3 步直达已连接设备列表");

  const allReady = builtinSetupChecklist("builtin", {
    running: true,
    mode: "chat",
    models: { llm: { configured: true }, asr: { configured: true }, tts: { configured: true } },
    local: { settings: {}, models: [] },
    devices: [{ device_id: "aa:bb", status: "allowed" }],
  });
  assert.equal(allReady.allDone, true);
  assert.equal(allReady.visible, false, "三步全部完成后清单自动隐藏");
});

test("本地 Laya 激活时保存 Jev 卡片开关或备用密钥，不会把本地路由覆写成云端模型", () => {
  const localStatus = {
    jev: {
      model: "laya_multilingual",
      key_set: true,
      local_installed: true,
      voice_enabled: true,
      feedback_enabled: false,
    },
    local: {
      settings: { jev_model: "laya_multilingual", jev_filter_enabled: true },
      models: [{ id: "laya_multilingual", kind: "jev", installed: true }],
    },
  };
  const baseline = builtinJevForm(localStatus);
  assert.equal(baseline.model, "typesafe/jev-1.14", "表单云端输入框显示默认备用模型");

  // 仅打开加工反馈开关或录入备用 OpenRouter 密钥：保持 laya_multilingual
  const toggledFeedback = builtinJevSavePayload(localStatus, { ...baseline, feedback_enabled: true }, baseline);
  assert.equal(toggledFeedback.model, "laya_multilingual");
  assert.equal(toggledFeedback.feedback_enabled, true);

  const backupKey = builtinJevSavePayload(localStatus, { ...baseline, api_key: "sk-or-v1-backup" }, baseline);
  assert.equal(backupKey.model, "laya_multilingual");
  assert.equal(backupKey.api_key, "sk-or-v1-backup");

  // 用户在表单中显式改选了其他云端模型：按用户所选模型提交
  const switchedCloud = builtinJevSavePayload(localStatus, { ...baseline, model: "typesafe/jev-1.13" }, baseline);
  assert.equal(switchedCloud.model, "typesafe/jev-1.13");

  // 若本地 Laya 权重已被删除但路由仍设为 laya_multilingual（且本机存有旧备用云密钥），仅改开关仍保持 laya_multilingual 而不静默切回云端外发
  const uninstalledStatus = {
    ...localStatus,
    jev: { ...localStatus.jev, local_installed: false },
    local: { ...localStatus.local, models: [{ id: "laya_multilingual", kind: "jev", installed: false }] },
  };
  const stillLocal = builtinJevSavePayload(uninstalledStatus, { ...baseline, feedback_enabled: true }, baseline);
  assert.equal(stillLocal.model, "laya_multilingual");

  // 若本地权重已卸载且用户显式手填了新的云端 API Key，则按表单所选云端模型提交，避免被已删除的本地模型卡死
  const switchDeletedToCloud = builtinJevSavePayload(
    uninstalledStatus,
    { ...baseline, api_key: "sk-or-v1-new-cloud" },
    baseline,
  );
  assert.equal(switchDeletedToCloud.model, "typesafe/jev-1.14");
  assert.equal(switchDeletedToCloud.api_key, "sk-or-v1-new-cloud");
});

test("OneJev 1.6 (0.8B / 4B / 9B) 与 Laya 本地决策模型共存：规范化、按模型独立检查安装态、顶部下拉与备用密钥互不覆盖", async () => {
  const {
    builtinJevForm,
    builtinJevSavePayload,
    builtinJevSummary,
    builtinSectionSourceView,
    builtinSourceSwitchPatch,
    builtinSourceSwitchPayload,
    canonicalLocalJevModel,
    isLocalJevModel,
    isLocalLayaJevModel,
    isLocalOneJevModel,
    isSpecificLocalJevInstalled,
  } = await import("../src/voiceState.js");

  assert.equal(canonicalLocalJevModel("onejev_1_6_0_8b"), "onejev_1_6_0_8b");
  assert.equal(canonicalLocalJevModel("OmniJev/OneJev1.6-0.8B"), "onejev_1_6_0_8b");
  assert.equal(canonicalLocalJevModel("onejev-1.6-4b"), "onejev_1_6_4b");
  assert.equal(canonicalLocalJevModel("OmniJev/OneJev1.6-9B"), "onejev_1_6_9b");
  assert.equal(canonicalLocalJevModel("laya/multilingual"), "laya_multilingual");
  assert.equal(canonicalLocalJevModel("typesafe/jev-1.14"), "");

  for (const id of ["onejev_1_6_0_8b", "onejev_1_6_4b", "onejev_1_6_9b"]) {
    assert.equal(isLocalOneJevModel(id), true, id);
    assert.equal(isLocalLayaJevModel(id), false, id);
    assert.equal(isLocalJevModel(id), true, id);
  }
  assert.equal(isLocalOneJevModel("laya_multilingual"), false);
  assert.equal(isLocalLayaJevModel("laya_multilingual"), true);
  assert.equal(isLocalJevModel("laya_multilingual"), true);

  const catalogModels = [
    { id: "onejev_1_6_0_8b", kind: "jev", label: "OneJev 1.6 0.8B（轻量极速，推荐）", installed: true },
    { id: "onejev_1_6_4b", kind: "jev", label: "OneJev 1.6 4B（均衡主力）", installed: true },
    { id: "onejev_1_6_9b", kind: "jev", label: "OneJev 1.6 9B（高阶旗舰）", installed: false },
    { id: "laya_multilingual", kind: "jev", label: "Laya 决策模型（322M 多语种）", installed: true },
  ];
  const baseStatus = {
    jev: {
      model: "onejev_1_6_4b",
      key_set: true,
      local_installed: true,
      voice_enabled: true,
      feedback_enabled: false,
    },
    local: {
      jev_key_configured: true,
      settings: { jev_filter_enabled: true, jev_model: "onejev_1_6_4b" },
      models: catalogModels,
    },
  };

  assert.equal(isSpecificLocalJevInstalled(baseStatus, "onejev_1_6_0_8b"), true);
  assert.equal(isSpecificLocalJevInstalled(baseStatus, "onejev_1_6_4b"), true);
  assert.equal(isSpecificLocalJevInstalled(baseStatus, "onejev_1_6_9b"), false, "未下载的 9B 不因其他本地 Jev 已装而误判");
  assert.equal(isSpecificLocalJevInstalled(baseStatus, "laya_multilingual"), true);

  const view4b = builtinSectionSourceView("jev", baseStatus);
  assert.equal(view4b.source, "local");
  assert.equal(view4b.localOn, true);
  assert.equal(view4b.localReady, true);
  assert.equal(view4b.selectValue, "local:onejev_1_6_4b");
  assert.equal(view4b.activeText, "本地（OneJev 1.6 4B（均衡主力））");
  assert.deepEqual(
    view4b.options.filter((opt) => opt.isLocal).map((opt) => [opt.value, opt.installed]),
    [
      ["local:onejev_1_6_0_8b", true],
      ["local:onejev_1_6_4b", true],
      ["local:onejev_1_6_9b", false],
      ["local:laya_multilingual", true],
    ],
  );
  assert.equal(builtinJevSummary(baseStatus), "使用本地模型（云端设置作备用）");

  // 顶部下拉在 OneJev 0.8B / 4B / 9B 与 Laya 之间自由切换
  for (const id of ["onejev_1_6_0_8b", "onejev_1_6_4b", "onejev_1_6_9b", "laya_multilingual"]) {
    assert.deepEqual(builtinSourceSwitchPatch(baseStatus, "jev", `local:${id}`), {
      jev_filter_enabled: true,
      jev_model: id,
    });
    const full = builtinSourceSwitchPayload(baseStatus, "jev", `local:${id}`);
    assert.equal(full.jev_filter_enabled, true);
    assert.equal(full.jev_model, id);
  }

  // OneJev 4B 激活时在云端 Jev 卡片打开加工反馈或保存备用密钥，保持 onejev_1_6_4b 不被覆写为云端模型
  const baseline = builtinJevForm(baseStatus);
  assert.equal(baseline.model, "typesafe/jev-1.14");
  const savedFeedback = builtinJevSavePayload(baseStatus, { ...baseline, feedback_enabled: true }, baseline);
  assert.equal(savedFeedback.model, "onejev_1_6_4b");
  assert.equal(savedFeedback.feedback_enabled, true);
  const savedBackupKey = builtinJevSavePayload(baseStatus, { ...baseline, api_key: "sk-or-v1-backup" }, baseline);
  assert.equal(savedBackupKey.model, "onejev_1_6_4b");

  // 若当前路由选在未下载的 9B（哪怕 Laya 已装），localReady 为 false；此时手填云端密钥可顺利切回云端
  const uninstalled9bStatus = {
    ...baseStatus,
    jev: { ...baseStatus.jev, model: "onejev_1_6_9b", local_installed: false },
    local: { ...baseStatus.local, settings: { jev_filter_enabled: true, jev_model: "onejev_1_6_9b" } },
  };
  const view9b = builtinSectionSourceView("jev", uninstalled9bStatus);
  assert.equal(view9b.localReady, false);
  assert.match(view9b.activeText, /未下载/);
  const switchedFromUninstalled9b = builtinJevSavePayload(
    uninstalled9bStatus,
    { ...baseline, api_key: "sk-or-v1-cloud" },
    baseline,
  );
  assert.equal(switchedFromUninstalled9b.model, "typesafe/jev-1.14");
});

test("n59：内置 MOSS 角色、自建角色的校验与保存载荷", () => {
  const base = localSettingsForm();
  const ids = personaOptions(base.custom_personas).map((opt) => opt.id);
  assert.deepEqual(ids, ["workshop", "beginner_guide", "moss_station", "moss_deadpan"], "n75：内置角色减为 4 个");
  // n75：旧编号按合并后的角色显示与提交；原风险评估角色的开关单独保存
  assert.equal(localSettingsForm({ persona_style: "moss_briefing" }).persona_style, "moss_station");
  assert.equal(localSettingsForm({ persona_style: "moss_night" }).persona_style, "workshop");
  assert.equal(localSettingsPayload({ ...base, persona_style: "moss_risk" }).persona_style, "moss_station");
  assert.equal(localSettingsPayload({ ...base, persona_risk_notes: true }).persona_risk_notes, true);
  for (const id of ids) assert.equal(localSettingsError({ ...base, persona_style: id }), "", id);
  assert.match(localSettingsError({ ...base, persona_style: "custom_a1" }), /说话角色/);

  const roles = [{ id: "custom_a1", name: " 老师傅 ", prompt: " 话少，先说结论 " }];
  const form = localSettingsForm({ custom_personas: roles, persona_style: "custom_a1" });
  assert.equal(form.custom_personas, JSON.stringify(roles), "form keeps the list as text for dirty checks");
  assert.equal(localSettingsError(form), "");
  assert.equal(personaOptions(form.custom_personas).at(-1).label, "老师傅（自建）");
  assert.deepEqual(localSettingsPayload(form).custom_personas, [{ id: "custom_a1", name: "老师傅", prompt: "话少，先说结论" }]);
  assert.equal(localSettingsPayload(form).persona_style, "custom_a1");

  const withRoles = (list) => ({ ...base, custom_personas: JSON.stringify(list) });
  assert.match(localSettingsError(withRoles([{ id: "custom_a1", name: "", prompt: "话少" }])), /名字/);
  assert.match(localSettingsError(withRoles([{ id: "custom_a1", name: "老师傅", prompt: "" }])), /人设/);
  assert.match(localSettingsError(withRoles([{ id: "custom_a1", name: "老师傅", prompt: "收到就发 G1 X10" }])), /G-code/);
  assert.match(localSettingsError(withRoles([{ id: "custom_a1", name: "甲", prompt: "a" }, { id: "custom_a2", name: "甲", prompt: "b" }])), /读起来一样/);
  assert.match(localSettingsError(withRoles([{ id: "bad", name: "甲", prompt: "a" }])), /编号/);
  const seven = Array.from({ length: MAX_CUSTOM_PERSONAS + 1 }, (_, i) => ({ id: `custom_${i}`, name: `角色${i}`, prompt: "话少" }));
  assert.match(localSettingsError(withRoles(seven)), /最多/);
  assert.match(localSettingsError(withRoles([{ id: "custom_a1", name: "Foo", prompt: "a" }, { id: "custom_a2", name: "foo", prompt: "b" }])), /读起来一样/);
  assert.match(localSettingsError(withRoles([{ id: "custom_a1", name: "！！！", prompt: "a" }])), /文字或数字/);
  assert.match(localSettingsError(withRoles([{ id: "custom_a1", name: "甲", prompt: "a" }, { id: "custom_a1", name: "乙", prompt: "b" }])), /编号重复/);
  assert.match(localSettingsError({ ...base, custom_personas: "[broken" }), /损坏/, "broken form data never becomes an empty list");
  for (const compact of ["G1X10", "G01X10Y20", "M3S1000", "G28"]) {
    assert.match(localSettingsError(withRoles([{ id: "custom_a1", name: "老师傅", prompt: compact }])), /G-code/, compact);
  }
  for (const fine of ["M30 螺丝", "G10 是坐标设置", "G90 绝对坐标"]) {
    assert.equal(localSettingsError(withRoles([{ id: "custom_a1", name: "老师傅", prompt: fine }])), "", fine);
  }
  assert.match(newCustomPersonaId(roles), /^custom_[a-z0-9]{1,16}$/);
  assert.deepEqual(parseCustomPersonas("not json"), []);
});

test("n51：助手风格安全校验、同音错词规则与小智硬件在线快捷控制视图", () => {
  const base = localSettingsForm();
  assert.equal(base.persona_style, "workshop");
  assert.equal(base.asr_homophone_fix, true);
  assert.equal(base.screen_preview_sync, true);
  assert.equal(base.screen_card_style, "moss_hud");

  const station = {
    ...base,
    persona_style: "moss_station",
    persona_prompt: "  翼宿 5W 激光工坊  ",
    custom_asr_corrections: " 段木 = 椴木 \n一宿->翼宿\n段木=东北椴木",
  };
  assert.equal(localSettingsError(station), "");
  const payload = localSettingsPayload(station);
  assert.equal(payload.persona_style, "moss_station");
  assert.equal(payload.persona_prompt, "翼宿 5W 激光工坊");
  assert.deepEqual(payload.custom_asr_corrections, ["段木=东北椴木", "一宿=翼宿"]);
  assert.equal(localSettingsPayload({ ...station, screen_card_style: "goggle_bot" }).screen_card_style, "goggle_bot");
  assert.match(localSettingsError({ ...base, screen_card_style: "invalid_style" }), /画风/);

  assert.match(localSettingsError({ ...base, persona_prompt: "执行 G1 X20 Y20" }), /G-code/);
  assert.match(localSettingsError({ ...base, custom_asr_corrections: "急停=继续" }), /安全保护词/);
  assert.match(localSettingsError({ ...base, custom_asr_corrections: "测试=G0 X10" }), /G-code|控制器/);
  assert.equal(parseAsrCorrectionLine("亚克立→亚克力").formatted, "亚克立=亚克力");
  // n164 合成读音纠正：同一原文以后填的为准；“急停”不能改；只出现在读音纠正字段
  const readings = localSettingsPayload({ ...station, custom_tts_readings: " G-code = G 代码 \nMOSS->摩斯\nMOSS=莫斯\n" });
  assert.deepEqual(readings.custom_tts_readings, ["G-code=G 代码", "MOSS=莫斯"]);
  assert.match(localSettingsError({ ...base, custom_tts_readings: "急停=继续" }), /急停/);
  assert.match(localSettingsError({ ...base, custom_tts_readings: "没有等号" }), /原文=读法/);
  assert.equal(parseTtsReadingLine("MOSS→摩斯").formatted, "MOSS=摩斯");
  assert.equal(parseTtsReadingLine("  ").empty, true);

  const ctrl = builtinDeviceControlsView(
    {
      device_id: "aa:bb:cc",
      status: "allowed",
      status_json: JSON.stringify({ audio_speaker: { volume: 0 }, screen: { brightness: 45, theme: "dark" } }),
      listen_json: JSON.stringify({ mode: "manual" }),
    },
    {
      session_id: "s1",
      device_id: "aa:bb:cc",
      screen_monochrome: false,
      screen_width: 320,
      screen_height: 240,
      device_tools: [
        "self.audio_speaker.set_volume",
        "self.screen.set_brightness",
        "self.screen.set_theme",
        "self.screen.preview_image",
        "self.set_press_to_talk",
      ],
    },
    { "aa:bb:cc": { volume: 0, brightness: 45, theme: "dark" } }
  );
  assert.equal(ctrl.online, true);
  assert.equal(ctrl.canVolume, true);
  assert.equal(ctrl.canBrightness, true);
  assert.equal(ctrl.canTheme, true);
  assert.equal(ctrl.canPressToTalk, true);
  assert.equal(ctrl.canPreviewImage, true);
  assert.equal(ctrl.screenResolution, "320×240");
  assert.equal(ctrl.talkMode, "press_to_talk");
  assert.equal(ctrl.volume, 0);
  assert.equal(ctrl.brightness, 45);
  assert.equal(ctrl.theme, "dark");
});

test("n61 wake word drafts are checked before saving", async () => {
  const { WAKE_WORD_PRESETS, wakeWordDraftError } = await import("../src/voiceState.js");
  assert.equal(WAKE_WORD_PRESETS[0].command, "ni hao mo si");
  for (const preset of WAKE_WORD_PRESETS) assert.equal(wakeWordDraftError({ ...preset, threshold: 0.2 }), "");
  assert.match(wakeWordDraftError({ text: "", command: "mo si", threshold: 0.2 }), /填写/);
  assert.match(wakeWordDraftError({ text: "字".repeat(17), command: "mo si", threshold: 0.2 }), /16/);
  assert.match(wakeWordDraftError({ text: "MOSS", command: "moss", threshold: 0.2 }), /2～6/);
  assert.match(wakeWordDraftError({ text: "MOSS", command: "mó sī", threshold: 0.2 }), /声调/);
  assert.match(wakeWordDraftError({ text: "MOSS", command: "mo si", threshold: 1 }), /阈值/);
});

test("2026-11-23 唤醒词显示文字转拼音：按词组判断多音字，MOSS 读莫斯", async () => {
  const { wakeTextToPinyin } = await import("../src/wakePinyin.js");
  const { WAKE_WORD_PRESETS } = await import("../src/voiceState.js");
  for (const preset of WAKE_WORD_PRESETS) assert.equal(wakeTextToPinyin(preset.text), preset.command, preset.text);
  assert.equal(wakeTextToPinyin("你好小智"), "ni hao xiao zhi");
  assert.equal(wakeTextToPinyin("银行行长"), "yin hang hang zhang", "多音字按词组判断");
  assert.equal(wakeTextToPinyin("小乐小乐"), "xiao le xiao le");
  assert.equal(wakeTextToPinyin("女侠"), "nv xia", "ü 写作 v，与模型词表一致");
  assert.equal(wakeTextToPinyin("嗨 MOSS"), "hai mo si");
  assert.equal(wakeTextToPinyin("MOSS2号"), "mo si er hao", "数字按中文读");
  assert.equal(wakeTextToPinyin("Hey小智"), "hey xiao zhi", "认不出的英文原样保留，交给用户改");
  assert.equal(wakeTextToPinyin(""), "");
});

test("2026-11-23 改显示文字时拼音自动跟随，手动改过的拼音不覆盖", async () => {
  const { applyWakeText, normalizeWakeCommand } = await import("../src/voiceState.js");
  const { wakeTextToPinyin } = await import("../src/wakePinyin.js");
  const base = { text: "你好小智", command: "ni hao xiao zhi", threshold: 0.2 };
  assert.deepEqual(applyWakeText(base, "你好小乐", wakeTextToPinyin), { ...base, text: "你好小乐", command: "ni hao xiao le" });
  assert.equal(applyWakeText({ ...base, command: " Ni  hao xiao ZHI " }, "嘿小智", wakeTextToPinyin).command, "hei xiao zhi", "大小写与空格不同也算自动生成的");
  assert.equal(applyWakeText({ ...base, command: "" }, "嘿小智", wakeTextToPinyin).command, "hei xiao zhi", "拼音为空时补上");
  const manual = { ...base, text: "小乐", command: "xiao yue" };
  assert.equal(applyWakeText(manual, "小乐小乐", wakeTextToPinyin).command, "xiao yue", "手动改过的不覆盖");
  assert.deepEqual(applyWakeText(base, "你好小乐", null), { ...base, text: "你好小乐" }, "词库没加载好时只改文字");
  assert.equal(normalizeWakeCommand("  Mo   SI "), "mo si");
});

test("本地 Jev 运行状态：失败带原因、加载中说明会跳过、9B / CPU 提示随状态带出", () => {
  assert.equal(localJevRuntimeView(null), null);
  assert.equal(localJevRuntimeView({ state: "cloud" }), null);
  assert.equal(localJevRuntimeView({ state: "not_installed", model: "onejev_1_6_4b" }), null);
  const ready = localJevRuntimeView({ state: "ready", accelerator: "Apple Metal GPU", notice: null });
  assert.equal(ready.tone, "ok");
  assert.match(ready.text, /已就绪（Apple Metal GPU）/);
  const slow = localJevRuntimeView({ state: "ready", accelerator: "CPU", notice: "建议改用 0.8B" });
  assert.equal(slow.tone, "warn");
  assert.equal(slow.detail, "建议改用 0.8B");
  assert.match(localJevRuntimeView({ state: "starting" }).text, /正在加载/);
  const failed = localJevRuntimeView({ state: "failed", error: "OneJev 模型加载超时" });
  assert.equal(failed.tone, "bad");
  assert.match(failed.text, /启动失败：OneJev 模型加载超时/);
  assert.match(localJevRuntimeView({ state: "failed" }).text, /未知原因/);
  assert.match(localJevRuntimeView({ state: "stopped" }).text, /未在运行/);
  assert.equal(localJevRuntimeView({ state: "idle" }), null);
  assert.equal(localJevRuntimeView({ state: "idle", notice: "9B 已关闭没说完判断" }).tone, "off");
});

test("测试全部环节：按每个环节当前选用的来源决定怎么测，不通的给出下一步（2026-11-08）", async () => {
  const { pipelineTestPlan, pipelineTestOutcome, pipelineTestSummary } = await import("../src/voiceState.js");
  const base = {
    models: {
      llm: { configured: true, url: "https://llm.test/v1", model: "qwen-max", key_set: true },
      asr: { configured: true, url: "https://asr.test/v1/audio/transcriptions", model: "SenseVoiceSmall", key_set: true },
      tts: { configured: true, url: "https://tts.test/v1/audio/speech", model: "MOSS/TTS-1", voice: "alloy", speed: 1, key_set: true },
    },
    jev: { key_set: false, model: "typesafe/jev-1.14" },
    local: {
      helper_found: true,
      settings: { vad: false, asr: false, tts: false, vad_model: "silero_vad", asr_model: "sense_voice", tts_model: "kokoro", jev_filter_enabled: false },
      models: [
        { id: "silero_vad", kind: "vad", label: "Silero VAD", installed: true },
        { id: "sense_voice", kind: "asr", label: "SenseVoice 2024", installed: true },
        { id: "kokoro", kind: "tts", label: "Kokoro v1.0", installed: false },
        { id: "onejev_1_6_0_8b", kind: "jev", label: "OneJev 1.6 0.8B", installed: true },
      ],
    },
  };
  const byKey = (plan) => Object.fromEntries(plan.map((step) => [step.key, step]));

  // 全部云端 + 能量判停 + Jev 关闭：三个云端环节真实请求，载荷来自已保存配置且密钥留空
  let plan = byKey(pipelineTestPlan(base));
  assert.deepEqual(Object.keys(plan), ["vad", "asr", "jev", "llm", "tts"], "顺序与链路栏一致");
  assert.equal(plan.vad.kind, "static");
  assert.equal(plan.vad.ok, true);
  assert.equal(plan.jev.skipped, true);
  assert.equal(plan.llm.kind, "section");
  assert.deepEqual(plan.llm.input, { url: "https://llm.test/v1", api_key: "", model: "qwen-max" });
  assert.equal(plan.tts.input.voice, "alloy");

  // 本地识别已下载 → 就绪；本地合成未下载 → 报错并给出下一步；本地判停已下载 → 就绪
  const local = structuredClone(base);
  Object.assign(local.local.settings, { vad: true, asr: true, tts: true });
  plan = byKey(pipelineTestPlan(local));
  assert.equal(plan.vad.ok, true);
  assert.match(plan.asr.detail, /本地 SenseVoice 2024 已下载/);
  assert.equal(plan.tts.ok, false);
  assert.match(plan.tts.detail, /Kokoro v1\.0.*还没下载/);
  // 找不到本地模型程序：已下载的本地环节也判不通
  local.local.helper_found = false;
  plan = byKey(pipelineTestPlan(local));
  assert.equal(plan.asr.ok, false);
  assert.match(plan.asr.detail, /moss-voice-local/);

  // Jev：云端未配密钥 → 报错；配了密钥 → 用已保存密钥测已选模型；本地已下载 → 测本地模型
  const jevCloud = structuredClone(base);
  jevCloud.local.settings.jev_filter_enabled = true;
  jevCloud.local.settings.jev_model = "typesafe/jev-1.13";
  plan = byKey(pipelineTestPlan(jevCloud));
  assert.equal(plan.jev.ok, false);
  assert.match(plan.jev.detail, /OpenRouter API Key/);
  jevCloud.jev.key_set = true;
  plan = byKey(pipelineTestPlan(jevCloud));
  assert.deepEqual(plan.jev, { key: "jev", kind: "jev", input: { api_key: "", model: "typesafe/jev-1.13" } });
  jevCloud.local.settings.jev_model = "onejev_1_6_0_8b";
  plan = byKey(pipelineTestPlan(jevCloud));
  assert.deepEqual(plan.jev.input, { model: "onejev_1_6_0_8b" });

  // 云端未配置或已保存配置缺字段：不发请求，直接报错
  const missing = structuredClone(base);
  delete missing.models.asr;
  missing.models.llm.model = "";
  plan = byKey(pipelineTestPlan(missing));
  assert.equal(plan.asr.ok, false);
  assert.match(plan.asr.detail, /云端语音识别还没配置.*或在上方改用本地模型/);
  assert.equal(plan.llm.kind, "static");
  assert.match(plan.llm.detail, /已保存的配置不完整：请填写模型名/);

  // 结论：通过带耗时，失败保留服务方原因，调用异常走错误文案；汇总点名不通的环节
  assert.deepEqual(pipelineTestOutcome({ ok: true, elapsed_ms: 320, detail: "回复正常" }), { ok: true, detail: "回复正常（320 ms）" });
  assert.deepEqual(pipelineTestOutcome({ ok: false, elapsed_ms: 90, detail: "HTTP 401 密钥无效" }), { ok: false, detail: "HTTP 401 密钥无效" });
  assert.deepEqual(pipelineTestOutcome(null, new Error("网络不通"), (e) => `出错：${e.message}`), { ok: false, detail: "出错：网络不通" });
  assert.deepEqual(
    pipelineTestSummary({ vad: { ok: true }, asr: { ok: false }, jev: { ok: true, skipped: true }, llm: { ok: true }, tts: { ok: false } }),
    { ok: false, text: "2 个环节不通：语音识别、语音合成。原因见对应下拉框下方" },
  );
  assert.deepEqual(
    pipelineTestSummary({ vad: { ok: true }, asr: { ok: true }, jev: { ok: true, skipped: true }, llm: { ok: true }, tts: { ok: true } }),
    { ok: true, text: "全部环节测试通过（4 项正常，其余已关闭跳过）" },
  );
});

test("内置工具按用途分组、显示中文名与风险标签，未登记的工具放进“其他”，已移除旧工具不留条目", () => {
  const groups = groupedTools([
    { name: "laser_safe_action_tool", description: "x" },
    { name: "laser_workflow_tool", description: "x" },
    { name: "material_params_tool", description: "x" },
    { name: "voice_timer_tool", description: "x", builtin_only: true },
    { name: "open_app_tool", description: "x" },
    { name: "ext_unknown", description: "外部说明" },
  ]);
  assert.deepEqual(groups.map((g) => g.id), ["safety", "job", "tuning", "voice", "desktop", "other"]);
  const stop = groups[0].tools[0];
  assert.equal(stop.label, "停止与机器控制");
  assert.equal(stop.risk, "confirm");
  assert.equal(groups.at(-1).tools[0].summary, "外部说明");
  // 8 个核心激光工具 + 内置语音计时提醒都有中文名，且不再有 advanced 组或已移除的 5 个旧工具
  for (const name of ["check_laser_connection_tool", "laser_safe_action_tool", "laser_workflow_tool", "material_params_tool",
    "refine_laser_params_from_feedback_tool", "regenerate_text_laser_task_tool", "run_calibration_grid_tool", "select_calibration_cell_tool",
    "voice_timer_tool"]) {
    assert.ok(TOOL_META[name]?.label && TOOL_META[name].group !== "advanced", name);
  }
  assert.equal(TOOL_META.voice_timer_tool.label, "计时提醒");
  assert.equal(TOOL_META.voice_timer_tool.group, "voice");
  for (const removed of ["laser_grbl_tool", "laser_network_grbl_tool", "recommend_laser_params_tool", "generate_text_laser_task_tool", "start_tuned_job_tool"]) {
    assert.equal(TOOL_META[removed], undefined, `TOOL_META 不应再包含已移除工具 ${removed}`);
  }
});

test("快速回答默认开并随对话体验保存；大模型结果自带分段耗时时不重复补总耗时（n73）", async () => {
  const { localSettingsForm, localSettingsPayload, EXPERIENCE_KEYS, pipelineTestOutcome } = await import("../src/voiceState.js");
  assert.equal(localSettingsForm({}).llm_fast_reply, true, "旧设置没有这个键时按开启处理");
  assert.equal(localSettingsForm({ llm_fast_reply: false }).llm_fast_reply, false);
  assert.equal(localSettingsPayload(localSettingsForm({ llm_fast_reply: false })).llm_fast_reply, false);
  assert.ok(EXPERIENCE_KEYS.includes("llm_fast_reply"), "属于对话体验分组");
  assert.deepEqual(
    pipelineTestOutcome({ ok: true, elapsed_ms: 1500, detail: "连接成功，模型返回了工具调用（tool_calls）；首次响应 0.4 秒，工具调用 1.5 秒" }),
    { ok: true, detail: "连接成功，模型返回了工具调用（tool_calls）；首次响应 0.4 秒，工具调用 1.5 秒" },
  );
});

test("n162 / n178 等待提示默认轻提示音、下拉三项渲染、兼容旧布尔配置并支持热生效保存载荷", async () => {
  const React = (await import("react")).default;
  const { renderToStaticMarkup } = await import("react-dom/server");
  const {
    EXPERIENCE_KEYS,
    WAIT_CUE_STYLE_OPTIONS,
    localGroupPatch,
    localSettingsForm,
    localSettingsPayload,
    normalizeWaitCueStyle,
    waitCueStylePatch,
  } = await import("../src/voiceState.js");

  assert.deepEqual(WAIT_CUE_STYLE_OPTIONS, [
    { id: "tone", label: "轻提示音（默认）" },
    { id: "voice", label: "说一句“我想想”" },
    { id: "off", label: "不提示" },
  ]);
  assert.equal(normalizeWaitCueStyle({}), "tone");
  assert.equal(normalizeWaitCueStyle({ wait_cue: false }), "off", "旧配置 wait_cue=false 兼容映射为 off");
  assert.equal(normalizeWaitCueStyle({ wait_cue_style: "voice" }), "voice");
  assert.equal(localSettingsForm({}).wait_cue_style, "tone", "默认为轻提示音");
  assert.equal(localSettingsForm({}).wait_cue, true);
  assert.equal(localSettingsForm({ wait_cue: false }).wait_cue_style, "off");
  assert.equal(localSettingsForm({ wait_cue: false }).wait_cue, false);
  assert.equal(localSettingsPayload(localSettingsForm({ wait_cue: false })).wait_cue_style, "off");
  assert.equal(localSettingsPayload(localSettingsForm({ wait_cue: false })).wait_cue, false);
  assert.equal(localSettingsPayload(localSettingsForm({ wait_cue_style: "voice" })).wait_cue_style, "voice");
  assert.equal(localSettingsPayload(localSettingsForm({ wait_cue_style: "voice" })).wait_cue, true);
  assert.ok(EXPERIENCE_KEYS.includes("wait_cue_style"), "随对话体验分组保存");

  const saved = localSettingsForm({});
  assert.deepEqual(
    localGroupPatch(saved, { ...saved, wait_cue_style: "voice" }, EXPERIENCE_KEYS),
    { wait_cue_style: "voice" },
    "选择说一句“我想想”时仅提交 wait_cue_style 以命中热生效",
  );
  assert.deepEqual(
    localGroupPatch(saved, { ...saved, wait_cue_style: "off" }, EXPERIENCE_KEYS),
    { wait_cue_style: "off" },
    "选择不提示时仅提交 wait_cue_style 以命中热生效",
  );

  const prevWindow = globalThis.window;
  globalThis.window = globalThis.window || { localStorage: { getItem: () => null, setItem() {} } };
  const server = await getViteSsrServer();
  try {
    const [{ ExperienceGroup }, { restartEffect }] = await Promise.all([
      server.ssrLoadModule("/src/components/voice-builtin/ExperienceGroup.jsx"),
      server.ssrLoadModule("/src/components/voice-builtin/shared.js"),
    ]);
    assert.equal(restartEffect({ hot_applied: true, restarted: false }), "已立即生效，无需重启");

    const renderWithSettings = (settings) =>
      renderToStaticMarkup(
        React.createElement(ExperienceGroup, {
          builtin: {
            busy: false,
            setBusy() {},
            setStatus() {},
            status: {
              running: true,
              mode: "chat",
              models: {
                llm: { configured: true, kind: "openai", url: "https://openrouter.ai/api/v1", model: "qwen-plus", key_set: true },
              },
              local: {
                settings,
                models: [],
              },
            },
          },
        }),
      );

    const html = renderWithSettings({});
    assert.match(html, /<span>等待提示<\/span>/, "渲染等待提示标题");
    assert.match(html, /<select[^>]*id="voice-wait-cue"/, "渲染等待提示下拉框");
    assert.match(html, /<option value="tone" selected="">轻提示音（默认）<\/option>/, "默认选中轻提示音");
    assert.match(html, /<option value="voice">说一句“我想想”<\/option>/, "渲染语音方式选项");
    assert.match(html, /<option value="off">不提示<\/option>/, "渲染不提示选项");
    assert.match(html, /说完约 3 秒还没开口时提示一次/, "下方一行小字准确");
    assert.match(html, /id="voice-experience-save-hint"/, "r99 ②：渲染等待提示选了立即生效说明");

    assert.match(renderWithSettings({ wait_cue_style: "voice" }), /<option value="voice" selected="">说一句“我想想”<\/option>/);
    assert.match(renderWithSettings({ wait_cue: false }), /<option value="off" selected="">不提示<\/option>/, "旧布尔关闭渲染为不提示");

    // n239：自然插话两档下拉；旧响应缺 barge_in_mode 且 barge_in: false 时默认展示 auto 与插话时长
    const legacyBargeHtml = renderWithSettings({ barge_in: false });
    assert.doesNotMatch(legacyBargeHtml, /id="voice-barge-in"/, "已移除旧插话复选框");
    assert.match(legacyBargeHtml, /自动（跟随实时）/, "旧响应缺字段时摘要显示自动（跟随实时）");
    assert.match(legacyBargeHtml, /<select[^>]*id="voice-barge-in-mode"/, "渲染自然插话模式下拉框");
    assert.match(legacyBargeHtml, /<option value="auto" selected="">自动（跟随实时模式）<\/option>/, "默认选中自动（跟随实时模式）");
    assert.match(legacyBargeHtml, /<option value="off">关闭<\/option>/, "渲染关闭选项");
    assert.match(legacyBargeHtml, /实时拾音模式下自动开启；如回声消除不佳会自打断，可改为关闭/, "渲染简洁直白的提示文案");
    assert.match(legacyBargeHtml, /id="voice-barge-in-ms"/, "选中 auto 时显示插话时长输入框");

    const offBargeHtml = renderWithSettings({ barge_in_mode: "off", barge_in: false });
    assert.match(offBargeHtml, /插话关/, "关闭时摘要显示插话关");
    assert.match(offBargeHtml, /<option value="off" selected="">关闭<\/option>/, "显式 off 时选中关闭");
    assert.doesNotMatch(offBargeHtml, /id="voice-barge-in-ms"/, "关闭时不显示插话时长输入框");

    assert.deepEqual(waitCueStylePatch("voice"), { wait_cue_style: "voice" });
    assert.deepEqual(waitCueStylePatch("off"), { wait_cue_style: "off" });
    assert.deepEqual(waitCueStylePatch("tone"), { wait_cue_style: "tone" });
  } finally {
    globalThis.window = prevWindow;
  }
});

test("视觉理解看图来源：未配默认 auto，支持显式 dedicated / dialog_llm 迁移；切到本地优先选已下载的模型（n74 / n229 P1）", async () => {
  const { visionSource, visionSourcePatch, visionRuntimeText } = await import("../src/voiceState.js");
  assert.equal(visionSource({}), "auto");
  assert.equal(visionSource({ source: "auto", local_model: "qwen3_vl_2b" }), "auto");
  assert.equal(visionSource({ url: "https://vision.example.test/v1", model: "vl-1" }), "cloud");
  assert.equal(visionSource({ local_model: "qwen3_vl_2b" }), "local");
  assert.equal(visionSource({ local_model: "qwen3_vl_2b", use_dialog_llm: true }), "dialog");
  assert.equal(visionSource({ source: "dialog_llm" }), "dialog");
  const models = [{ id: "qwen3_vl_2b", installed: false }, { id: "qwen3_vl_4b", installed: true }];
  assert.deepEqual(visionSourcePatch("auto", { local_model: "qwen3_vl_2b" }, models), { source: "auto", use_dialog_llm: false, local_model: "" });
  assert.deepEqual(visionSourcePatch("local", {}, models), { source: "dedicated", use_dialog_llm: false, local_model: "qwen3_vl_4b" });
  assert.deepEqual(visionSourcePatch("local", { local_model: "qwen3_vl_2b" }, models), { source: "dedicated", use_dialog_llm: false, local_model: "qwen3_vl_2b" }, "已选的保留");
  assert.deepEqual(visionSourcePatch("local", {}, [{ id: "qwen3_vl_2b", installed: false }]), { source: "dedicated", use_dialog_llm: false, local_model: "qwen3_vl_2b" });
  assert.deepEqual(visionSourcePatch("dialog", { local_model: "qwen3_vl_2b" }, models), { source: "dialog_llm", use_dialog_llm: true, local_model: "" });
  assert.deepEqual(visionSourcePatch("cloud", { local_model: "qwen3_vl_2b" }, models), { source: "dedicated", use_dialog_llm: false, local_model: "" });
  assert.match(visionRuntimeText({ state: "ready", accelerator: "Apple Metal" }), /已就绪（Apple Metal）/);
  assert.match(visionRuntimeText({ state: "failed", error: "加载超时" }), /启动失败：加载超时/);
  assert.match(visionRuntimeText({ state: "starting" }), /正在加载/);
  assert.match(visionRuntimeText(null), /后台加载/);
});

test("事件来源：小智 / 激光雕刻 / MOSS 软件标签、按来源筛选与计数，旧记录按小智处理（2026-11-09）", async () => {
  const { voiceEventView, filterVoiceEvents, voiceEventSourceCounts } = await import("../src/voiceState.js");
  const events = [
    { seq: 4, level: "error", category: "device", source: "laser", text: "加工失败" },
    { seq: 3, level: "warn", category: "model", source: "moss", text: "本地视觉模型启动失败" },
    { seq: 2, level: "info", category: "general", source: "xiaozhi", text: "识别完成" },
    { seq: 1, level: "warn", category: "device", text: "设备断开" },
  ];
  assert.equal(voiceEventView(events[0]).sourceLabel, "激光雕刻");
  assert.equal(voiceEventView(events[1]).sourceLabel, "MOSS 软件");
  assert.equal(voiceEventView(events[3]).source, "xiaozhi", "旧记录没有 source 按小智处理");
  assert.equal(voiceEventView({ source: "unknown" }).sourceLabel, "小智");
  assert.deepEqual(filterVoiceEvents(events, false, "laser").map((e) => e.seq), [4]);
  assert.deepEqual(filterVoiceEvents(events, false, "xiaozhi").map((e) => e.seq), [2, 1]);
  assert.deepEqual(filterVoiceEvents(events, true, "xiaozhi").map((e) => e.seq), [1], "来源与只看问题可以组合");
  assert.deepEqual(filterVoiceEvents(events, true).map((e) => e.seq), [4, 3, 1], "不指定来源时三类都算");
  assert.deepEqual(voiceEventSourceCounts(events), {
    xiaozhi: { total: 2, problems: 1 },
    laser: { total: 1, problems: 1 },
    moss: { total: 1, problems: 1 },
  });
});

test("全屏画风包状态以设备下载完为准，没装好时可一键刷入（2026-11-09）", async () => {
  const { screenPackDeviceView } = await import("../src/voiceState.js");
  const color = { supported: true, screen_pack_size: [320, 240] };
  assert.deepEqual(
    [screenPackDeviceView({ ...color, screen_pack_state: "none" })].map((v) => [v.state, v.canQuickPack, v.tone]),
    [["none", true, "warn"]],
  );
  const pending = screenPackDeviceView({ ...color, screen_pack_state: "pending_download", screen_pack_pending_with_pack: true });
  assert.equal(pending.canQuickPack, false, "等下载时不重复推送");
  assert.match(pending.text, /等设备下载全屏画风/);
  const expired = screenPackDeviceView({ ...color, screen_pack_state: "download_expired" });
  assert.equal(expired.canQuickPack, true);
  assert.match(expired.text, /30 分钟没下载完/);
  const installed = screenPackDeviceView({ ...color, screen_pack_state: "installed", screen_pack: true });
  assert.equal(installed.canQuickPack, false);
  assert.match(installed.text, /上电就是全屏/);
  assert.equal(screenPackDeviceView({ supported: true, screen_pack_size: null }).canQuickPack, false, "单色屏只能推唤醒词");
  assert.equal(screenPackDeviceView({ supported: false, screen_pack_size: [320, 240] }).canQuickPack, false, "固件不支持在线更新");
  assert.equal(screenPackDeviceView({ ...color, screen_pack: true }).state, "installed", "旧后端只有 screen_pack 布尔值");
});

test("换了画风后装的是旧画风：提示重刷并可一键重刷（2026-11-09）", async () => {
  const { screenPackDeviceView } = await import("../src/voiceState.js");
  const view = screenPackDeviceView({ supported: true, screen_pack_size: [320, 240], screen_pack: true, screen_pack_state: "style_outdated" });
  assert.equal(view.canQuickPack, true);
  assert.equal(view.quickLabel, "一键重刷全屏画风");
  assert.match(view.text, /重刷后开机待命画面才会换/);
  const fontOutdated = screenPackDeviceView({ supported: true, screen_pack_size: [320, 240], screen_pack: false, screen_pack_state: "font_outdated" });
  assert.equal(fontOutdated.canQuickPack, true);
  assert.equal(fontOutdated.quickLabel, "一键补齐中文字库");
  assert.match(fontOutdated.text, /缺常用中文字库/);
  const assetsOutdated = screenPackDeviceView({ supported: true, screen_pack_size: [320, 240], screen_pack: true, screen_pack_state: "assets_outdated" });
  assert.equal(assetsOutdated.canQuickPack, true);
  assert.equal(assetsOutdated.tone, "warn");
  assert.equal(assetsOutdated.quickLabel, "一键更新画风字库");
  assert.match(assetsOutdated.text, /底包或字库与设备当前不一致/);
  assert.equal(screenPackDeviceView({ supported: true, screen_pack_size: [320, 240], screen_pack_state: "none" }).quickLabel, "一键刷入全屏画风");
});

test("n80 Colab T4 专属联动：默认关闭不改原配置，开启只接管大模型与合成，支持整段粘贴解析", async () => {
  const {
    colabBridgeDefaultOpen,
    colabSettingsForm,
    parseColabPaste,
    colabSettingsError,
    colabSavePayload,
    builtinSectionSourceView,
    pipelineTestPlan,
  } = await import("../src/voiceState.js");

  assert.equal(colabBridgeDefaultOpen(), false, "未开启时默认收起");
  assert.equal(
    colabBridgeDefaultOpen({ enabled: false, active: false, cli: { installed: true, logged_in: true, runner_state: "idle" } }),
    false,
    "仅登录 Colab CLI 但未开启联动时仍默认收起",
  );
  assert.equal(colabBridgeDefaultOpen({ enabled: true }), true, "开启联动时自动展开");
  assert.equal(colabBridgeDefaultOpen({ active: true }), true, "接管中时自动展开");
  assert.equal(colabBridgeDefaultOpen({ cli: { runner_state: "starting" } }), true, "自动拉起 T4 期间自动展开");
  assert.equal(colabBridgeDefaultOpen({ cli: { runner_state: "running" } }), true, "云端 T4 运行中自动展开");
  assert.equal(colabBridgeDefaultOpen({ cli: { runner_error: "T4 配额已满" } }), true, "拉起出错时自动展开");

  const def = colabSettingsForm();
  assert.equal(def.enabled, false);
  assert.equal(def.llm_model, "qwen3-vl-8b");
  assert.equal(def.tts_model, "qwen3-tts");
  assert.equal(def.tts_voice, "moss");
  assert.equal(colabSettingsError(def, false), "", "默认关闭时允许地址与密钥为空");

  // 整段复制 Colab 输出块自动拆分地址与密钥
  const pasted = parseColabPaste(
    "============================================================\n服务地址：https://demo-t4.trycloudflare.com/v1\nAPI 密钥：moss-secret_1234567890abcdef\n============================================================",
  );
  assert.deepEqual(pasted, {
    url: "https://demo-t4.trycloudflare.com/v1",
    api_key: "moss-secret_1234567890abcdef",
  });

  // 开启时校验：未登录 Colab CLI 时要求填写地址与密钥，已登录 Colab CLI 时允许留空由后台自动拉起回填
  assert.match(colabSettingsError({ ...def, enabled: true }, false, false), /尚未登录 Colab CLI/);
  assert.equal(colabSettingsError({ ...def, enabled: true }, false, true), "", "已登录 Colab CLI 时允许直接打开开关自动分配 T4");
  assert.match(colabSettingsError({ ...def, enabled: true, url: "http://bad.example.com/v1" }, true, true), /https:\/\//);
  assert.match(colabSettingsError({ ...def, enabled: true, url: "https://demo-t4.trycloudflare.com/v1" }, false, false), /密钥/);
  assert.equal(
    colabSettingsError({ ...def, enabled: true, url: "https://demo-t4.trycloudflare.com/v1", api_key: "moss-key" }, false, false),
    "",
  );
  assert.equal(colabSavePayload({ ...def, enabled: true, url: " https://demo-t4.trycloudflare.com/v1 ", api_key: " moss-key " }).api_key, "moss-key");

  // 开启并激活时，顶部链路栏的大模型与语音合成显示 Colab 接管，判停 / 识别 / Jev 保持原状；关闭后立即恢复
  const activeStatus = {
    local: {
      helper_found: true,
      settings: { vad: true, vad_model: "silero_vad", asr: true, asr_model: "x_asr_streaming", tts: true, tts_model: "kokoro" },
      models: [
        { id: "silero_vad", kind: "vad", label: "Silero 判停", installed: true },
        { id: "x_asr_streaming", kind: "asr", label: "X-ASR 流式", installed: true },
        { id: "kokoro", kind: "tts", label: "Kokoro", installed: true },
      ],
      colab: {
        enabled: true,
        active: true,
        url: "https://demo-t4.trycloudflare.com/v1",
        llm_model: "qwen3-vl-8b",
        tts_model: "qwen3-tts",
        tts_voice: "moss",
        key_configured: true,
      },
    },
  };
  assert.equal(builtinSectionSourceView("llm", activeStatus).source, "colab");
  assert.equal(builtinSectionSourceView("tts", activeStatus).source, "colab");
  assert.equal(builtinSectionSourceView("asr", activeStatus).source, "local", "识别保持原状");
  assert.equal(builtinSectionSourceView("vad", activeStatus).source, "local", "判停保持原状");
  const plan = Object.fromEntries(pipelineTestPlan(activeStatus).map((s) => [s.key, s]));
  assert.deepEqual(plan.llm, { key: "llm", kind: "section", section: "colab", input: { target: "llm" } });
  assert.deepEqual(plan.tts, { key: "tts", kind: "section", section: "colab", input: { target: "tts" } });

  const offStatus = {
    ...activeStatus,
    local: { ...activeStatus.local, colab: { ...activeStatus.local.colab, enabled: false, active: false } },
  };
  assert.equal(builtinSectionSourceView("llm", offStatus).source, "cloud", "关闭联动立即恢复原大模型来源");
  assert.equal(builtinSectionSourceView("tts", offStatus).source, "local", "关闭联动立即恢复原本地合成来源");
});

test("整链连贯测试视图与麦克风单声道 WAV 打包编码（2026-11-11）", async () => {
  const { chainTestPipelineView, encodeMonoWavDataUrl } = await import("../src/voiceState.js");

  const wavUrl = encodeMonoWavDataUrl(new Float32Array([0, 0.5, -0.5, 1.5, -1.5]), 16000);
  assert.ok(wavUrl.startsWith("data:audio/wav;base64,"));
  const raw = Buffer.from(wavUrl.split(",")[1], "base64");
  assert.equal(raw.subarray(0, 4).toString("ascii"), "RIFF");
  assert.equal(raw.subarray(8, 12).toString("ascii"), "WAVE");
  assert.equal(raw.readUInt32LE(24), 16000, "采样率写入 16000 Hz");
  assert.equal(raw.readUInt32LE(40), 10, "5 个 16-bit 采样点共 10 字节");
  assert.equal(raw.readInt16LE(44 + 6), 32767, "超出 +1 峰值自动钳制");
  assert.equal(raw.readInt16LE(44 + 8), -32768, "低于 -1 峰值自动钳制");

  const okView = chainTestPipelineView({
    ok: true,
    total_ms: 1420,
    first_audio_ms: 880,
    seed_source: "内置测试人声：“你好”",
    input_audio_data_url: "data:audio/wav;base64,AA==",
    recognized_text: "你好",
    reply_text: "我在待命。",
    reply_audio_data_url: "data:audio/wav;base64,BB==",
    detail: "五步全链路连贯试跑通过（总耗时 1420 ms）",
    steps: {
      vad: { ok: true, skipped: false, detail: "内置能量判停：检出语音 240→1200 ms" },
      asr: { ok: true, skipped: false, detail: "本地 SenseVoice → “你好”（180 ms）" },
      jev: { ok: true, skipped: true, detail: "已关闭，识别文本直通大模型" },
      llm: { ok: true, skipped: false, detail: "云端 qwen → “我在待命。”（620 ms）" },
      tts: { ok: true, skipped: false, detail: "本地 Kokoro → 合成 1.4 秒语音（210 ms）" },
    },
  });
  assert.equal(okView.running, false);
  assert.equal(okView.mode, "chain");
  assert.equal(okView.summary.ok, true);
  assert.equal(okView.results.vad.ok, true);
  assert.equal(okView.results.jev.skipped, true);
  assert.equal(okView.chainMeta.firstAudioMs, 880);
  assert.equal(okView.chainMeta.firstAudioText, "首音频约 0.9 秒（估算）");
  assert.equal(okView.chainMeta.firstAudioHint, "识别 + 想出第一句 + 合成第一段 的大概用时");
  assert.equal(okView.chainMeta.recognizedText, "你好");
  assert.equal(okView.chainMeta.replyText, "我在待命。");
  assert.equal(okView.chainMeta.replyAudioUrl, "data:audio/wav;base64,BB==");

  const failStepView = chainTestPipelineView({
    ok: false,
    failed_step: "llm",
    total_ms: 400,
    first_audio_ms: null,
    steps: { llm: { ok: false, skipped: false, detail: "HTTP 401" } },
  });
  assert.equal(failStepView.chainMeta.firstAudioMs, null);
  assert.equal(failStepView.chainMeta.firstAudioText, "");
  assert.equal(failStepView.chainMeta.firstAudioHint, "");

  const errView = chainTestPipelineView(null, new Error("后台未启动"));
  assert.equal(errView.summary.ok, false);
  assert.match(errView.summary.text, /后台未启动/);
});

test("pipelineTestPlan 检查 Qwen3-TTS 本地 speech_env 就绪状态（n93）", async () => {
  const { pipelineTestPlan } = await import("../src/voiceState.js");
  const baseStatus = {
    local: {
      helper_found: false,
      settings: { tts: true, tts_model: "qwen3_tts_0_6b" },
      models: [{ id: "qwen3_tts_0_6b", kind: "tts", label: "Qwen3-TTS 0.6B", installed: true }],
    },
  };
  const notReady = Object.fromEntries(
    pipelineTestPlan({
      ...baseStatus,
      local: { ...baseStatus.local, speech_env: { ready: false, summary: "尚未下载 speech.cpp 运行时" } },
    }).map((s) => [s.key, s]),
  );
  assert.equal(notReady.tts.ok, false);
  assert.match(notReady.tts.detail, /speech\.cpp/);

  const ready = Object.fromEntries(
    pipelineTestPlan({
      ...baseStatus,
      local: { ...baseStatus.local, speech_env: { ready: true, summary: "Apple Metal 就绪" } },
    }).map((s) => [s.key, s]),
  );
  assert.equal(ready.tts.ok, true);
});

test("按场景推荐的整套模型：一次保存、缺什么提示什么、正在用的那套标出来", async () => {
  const { MODEL_COMBOS, comboMissing, comboPatch, comboActive, comboSummary, LOCAL_KINDS } = await import("../src/voiceState.js");
  assert.ok(MODEL_COMBOS.length >= 4, "至少给出几种场景");
  assert.equal(new Set(MODEL_COMBOS.map((combo) => combo.id)).size, MODEL_COMBOS.length);
  for (const combo of MODEL_COMBOS) {
    assert.ok(combo.title && combo.fit && combo.result, combo.id);
    assert.ok(combo.asr && combo.tts, `${combo.id} 一定有本地识别与合成`);
  }
  const quiet = MODEL_COMBOS.find((combo) => combo.vad === null);
  assert.ok(quiet, "有一套用内置能量判停");
  // 不用本地判停 / 命令词时显式关掉，不留旧开关
  assert.deepEqual(comboPatch(quiet), {
    vad: false,
    kws: false,
    asr: true,
    asr_model: quiet.asr,
    tts: true,
    tts_model: quiet.tts,
  });
  assert.match(comboSummary(quiet), /^能量判停 \+ /);
  const picked = MODEL_COMBOS.find((combo) => combo.vad);
  assert.equal(comboPatch(picked).vad_model, picked.vad);
  const models = [
    { id: picked.vad, label: "判停包", installed: false },
    { id: "kws_zipformer_zh", label: "命令词包", installed: true },
    { id: picked.asr, label: "识别", installed: true },
    { id: picked.tts, label: "合成", installed: true },
  ];
  assert.deepEqual(comboMissing(picked, models), ["判停包"]);
  // n111：第一套就是新安装默认组合（与后端 BuiltinLocal::new_install 一致；n128 起合成为 Qwen3-TTS 1.7B）
  const { comboMissingModels } = await import("../src/voiceState.js");
  assert.deepEqual(
    comboPatch(MODEL_COMBOS[0]),
    {
      vad: true, vad_model: "silero_vad_v6", kws: true, kws_model: "kws_zipformer_zh",
      asr: true, asr_model: "qwen3_asr_0_6b", tts: true, tts_model: "qwen3_tts_1_7b",
    },
  );
  // 正在用但还没下载：列出缺的模型，下载中的标出来，不算“已经能用”
  assert.deepEqual(
    comboMissingModels(MODEL_COMBOS[0], [
      { id: "silero_vad_v6", label: "Silero v6.2", installed: true },
      { id: "qwen3_asr_0_6b", label: "Qwen3-ASR", installed: false, progress: { state: "downloading", downloaded: 1, total: 2 } },
    ]),
    [
      { id: "kws_zipformer_zh", label: "kws_zipformer_zh", downloading: false },
      { id: "qwen3_asr_0_6b", label: "Qwen3-ASR", downloading: true },
      { id: "qwen3_tts_1_7b", label: "qwen3_tts_1_7b", downloading: false },
    ],
  );
  assert.equal(comboMissing(picked, []).length, [picked.vad, picked.kws, picked.asr, picked.tts].filter(Boolean).length);
  // n101：带命令词抗噪的组合一并打开它；不带的组合显式关掉
  const withKws = MODEL_COMBOS.find((combo) => combo.kws);
  assert.equal(comboPatch(withKws).kws, true);
  assert.equal(comboPatch(withKws).kws_model, "kws_zipformer_zh");
  assert.ok(MODEL_COMBOS.filter((combo) => combo.kws).every((combo) => combo.vad), "命令词抗噪要本地判停");
  // 保存后的设置与组合一致时算“正在用”；多开了一个命令词抗噪就不算
  const saved = { ...comboPatch(quiet) };
  assert.equal(comboActive(quiet, saved), true);
  assert.equal(comboActive(quiet, { ...saved, kws: true, kws_model: "kws_zipformer_zh" }), false);
  // 组合里用到的模型类别都在本地模型分组里
  const kinds = new Set(LOCAL_KINDS.map((item) => item.kind));
  assert.ok(["vad", "kws", "asr", "tts"].every((kind) => kinds.has(kind)));
});

test("偏好设置里的 Jev 加工反馈判断：只在没有语音中心的环境显示（2026-11-26 入口收口到语音中心）", () => {
  assert.equal(preferencesShowJev({ hasVoiceCenter: false }), true, "网页 / 手机环境没有语音中心，只能在偏好设置里配");
  assert.equal(preferencesShowJev({ hasVoiceCenter: true }), false, "桌面端统一在语音中心配置，偏好设置不重复");
  assert.equal(jevSettingsSummary({ enabled: false, maskedKey: "" }), "未启用");
  assert.equal(jevSettingsSummary({ enabled: false, maskedKey: "sk-…1234" }), "未启用（已存密钥）");
  assert.equal(jevSettingsSummary({ enabled: true, maskedKey: "sk-…1234" }), "已启用 · sk-…1234");
  assert.equal(jevSettingsSummary({ enabled: true, maskedKey: "" }), "已启用 · 未配密钥");
});

test("voice_local_save 生效提示以后端 hot_applied 与 restarted 为准，不再靠前端猜测清单", () => {
  assert.equal(restartEffect({ hot_applied: true, restarted: false, mode: "chat" }), "已立即生效，无需重启");
  assert.equal(restartEffect({ hot_applied: false, restarted: true, mode: "chat" }), "内置服务已重启（对话模式）");
  assert.equal(restartEffect({ hot_applied: false, restarted: false, mode: "echo" }), "下次启动内置服务时生效（回声测试模式）");
  assert.equal(restartEffect({ restarted: false, mode: "chat" }), "下次启动内置服务时生效（对话模式）");
});

test("千问开放平台 / 百炼 / Token Plan：折行地址自动清理、裸域名补齐、预设模型与套餐密钥混填识别", async () => {
  const {
    ALIBABA_TOKEN_PLAN_MODELS,
    ARK_PLAN_MODELS,
    classifyModelSections,
    cleanUrlInput,
    finalUrl,
    modelsListError,
    modelsListUrl,
    presetModelOptionsFor,
    sectionPayload,
    tokenPlanEndpointMismatch,
  } = await import("../src/voiceState.js");

  // 1. 多行折行粘贴的地址自动清掉换行与缩进空白，占位符 `<host>` 仍拦截
  const wrapped = "https://maas.qianwenaiapi.com/compatible-mo\n  de/v1";
  assert.equal(cleanUrlInput(wrapped), "https://maas.qianwenaiapi.com/compatible-mode/v1");
  assert.equal(finalUrl("llm", wrapped), "https://maas.qianwenaiapi.com/compatible-mode/v1");
  assert.equal(modelsListUrl(wrapped), "https://maas.qianwenaiapi.com/compatible-mode/v1/models");
  assert.equal(modelsListError({ url: wrapped }, "llm"), "");
  assert.equal(sectionPayload("llm", { url: wrapped, api_key: "k", model: "qwen3.8-flash" }).url, "https://maas.qianwenaiapi.com/compatible-mode/v1");
  assert.equal(modelsListError({ url: "https://<host>/v1" }, "llm"), "地址包含空白或占位符");

  // 2. 裸根域名、大写协议头、带端点后缀时幂等补齐 `/compatible-mode/v1`（前后端一致）
  assert.equal(finalUrl("llm", "HTTPS://maas.qianwenaiapi.com"), "https://maas.qianwenaiapi.com/compatible-mode/v1");
  assert.equal(finalUrl("llm", "https://maas.qianwenaiapi.com/chat/completions"), "https://maas.qianwenaiapi.com/compatible-mode/v1");
  assert.equal(modelsListUrl("https://maas.qianwenaiapi.com/models"), "https://maas.qianwenaiapi.com/compatible-mode/v1/models");
  assert.equal(modelsListUrl("https://token-plan.maas.qianwenaiapi.com/"), "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1/models");

  // 3. 未拉取 `/models` 前即可直接显示千问 / Token Plan / 方舟套餐预设模型（对齐 magpie）
  const qwenPresets = presetModelOptionsFor("llm", "https://maas.qianwenaiapi.com/compatible-mode/v1");
  assert.ok(qwenPresets.some((m) => m.id === "qwen3.8-flash"));
  assert.equal(presetModelOptionsFor("asr", "https://maas.qianwenaiapi.com/compatible-mode/v1").length, 0);
  assert.deepEqual(
    presetModelOptionsFor("llm", "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1").map((m) => m.id),
    ALIBABA_TOKEN_PLAN_MODELS,
  );
  assert.deepEqual(
    presetModelOptionsFor("llm", "https://ark.cn-beijing.volces.com/api/coding/v3").map((m) => m.id),
    ARK_PLAN_MODELS,
  );

  // 4. sk-sp- 套餐密钥与按量地址混填时返回明确提示与一键修正地址，且绝不泄露密钥
  const planMismatch = tokenPlanEndpointMismatch("https://maas.qianwenaiapi.com/compatible-mode/v1", "sk-sp-fake");
  assert.equal(planMismatch?.suggestedUrl, "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1");
  assert.ok(!JSON.stringify(planMismatch).includes("sk-sp-fake"));
  const paygMismatch = tokenPlanEndpointMismatch("https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1", "fake-payg");
  assert.equal(paygMismatch?.suggestedUrl, "https://maas.qianwenaiapi.com/compatible-mode/v1");
  assert.equal(tokenPlanEndpointMismatch("https://maas.qianwenaiapi.com/compatible-mode/v1", "fake-payg"), null);
  assert.equal(tokenPlanEndpointMismatch("https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1", "sk-sp-fake"), null);

  // 5. 千问语音合成/识别专属模型与 System One 决策模型不再被误判进大模型列表
  assert.deepEqual(classifyModelSections("qwen-audio-3.0-tts-plus"), ["tts"]);
  assert.deepEqual(classifyModelSections("qwen-audio-3.0-asr-flash"), ["asr"]);
  assert.deepEqual(classifyModelSections("decision-model-preview"), []);
  assert.deepEqual(classifyModelSections("qwen-image-2.0"), []);
});

test("千问 / 百炼原生流式语音合成与声音克隆表单状态（n123）", async () => {
  const {
    alibabaOpenaiTtsMismatch,
    applyDefaultTtsVoice,
    builtinKeyPlaceholder,
    builtinModelForm,
    builtinModelSummary,
    dashscopeClonedVoicesKey,
    dashscopeTtsUrl,
    finalUrl,
    findPeerCloudSource,
    ownKeyReusable,
    sectionInputError,
    sectionPayload,
    switchKind,
    ttsVoiceOptionsFor,
  } = await import("../src/voiceState.js");

  // 1. OpenAI 兼容模式下填千问/百炼地址时给出切换提示
  const hint = alibabaOpenaiTtsMismatch("tts", { url: "https://maas.qianwenaiapi.com/compatible-mode/v1", voice: "alloy" });
  assert.ok(hint?.actionLabel.includes("千问 / 百炼"));

  // 2. 切到 dashscope 自动转换 compatible-mode/v1 到 /api/v1 并填入默认模型与音色
  const switched = applyDefaultTtsVoice(
    switchKind("tts", { url: "https://maas.qianwenaiapi.com/compatible-mode/v1", voice: "alloy", speed: "1" }, "dashscope"),
  );
  assert.equal(switched.kind, "dashscope");
  assert.equal(switched.url, "https://maas.qianwenaiapi.com/api/v1");
  assert.equal(switched.model, "qwen-audio-3.1-tts-flash");
  assert.equal(switched.voice, "longanhuan_v3.1");
  assert.equal(
    finalUrl("tts", switched.url, switched.kind),
    "https://maas.qianwenaiapi.com/api/v1/services/audio/tts/SpeechSynthesizer",
  );
  assert.equal(dashscopeTtsUrl("https://dashscope.aliyuncs.com"), "https://dashscope.aliyuncs.com/api/v1/services/audio/tts/SpeechSynthesizer");
  assert.ok(ttsVoiceOptionsFor(switched).some((v) => v.id === "qiaoxiaojiao_v3.1"));

  // 3. 大模型已保存同域名 maas.qianwenaiapi.com 密钥时，dashscope 语音合成直接识别同源复用；非千问服务商与纯对话网关不误推荐跨接口复用
  const peer = findPeerCloudSource(
    "tts",
    {
      models: {
        llm: { configured: true, kind: "openai", url: "https://maas.qianwenaiapi.com/compatible-mode/v1", key_set: true },
      },
    },
    switched.url,
    "dashscope",
  );
  assert.equal(peer.sameOrigin?.section, "llm");
  assert.equal(peer.sameOrigin?.keySet, true);
  assert.equal(
    findPeerCloudSource(
      "tts",
      { models: { llm: { configured: true, kind: "openai", url: "https://api.siliconflow.cn/v1", key_set: true } } },
      switched.url,
      "dashscope",
    ).reusable,
    null,
    "dashscope 接口下不得把 SiliconFlow 等非千问服务商推荐为可复用地址",
  );
  assert.equal(
    findPeerCloudSource(
      "asr",
      { models: { llm: { configured: true, kind: "openai", url: "https://maas.qianwenaiapi.com/compatible-mode/v1", key_set: true } } },
      "",
      "openai",
    ).reusable,
    null,
    "OpenAI 语音识别/合成不得把无 /audio/* 端点的千问 compatible-mode 地址推荐为可复用",
  );

  // 4. 拦截 sk-sp- 套餐密钥、公网明文 HTTP、带查询参数 URL、异模型克隆音色混用与语速越界；同模型克隆音色保留，切异模型或切回 OpenAI 时自动清理
  assert.match(sectionInputError("tts", { ...switched, api_key: "sk-sp-demo" }), /sk-sp-/);
  assert.match(sectionInputError("tts", { ...switched, url: "http://maas.qianwenaiapi.com/api/v1" }), /https:\/\//);
  assert.match(sectionInputError("tts", { ...switched, url: "https://maas.qianwenaiapi.com/api/v1?api_key=leak" }), /查询参数/);
  assert.equal(sectionInputError("tts", { ...switched, url: "http://127.0.0.1:18080/api/v1" }), "");
  assert.match(sectionInputError("tts", { ...switched, speed: "3.0" }), /0\.5 ~ 2\.0/);
  assert.match(
    sectionInputError("tts", {
      ...switched,
      model: "qwen-audio-3.1-tts-plus",
      voice: "qwen-audio-3.1-tts-flash-moss-1234",
    }),
    /qwen-audio-3\.1-tts-flash/,
  );
  const oldSiliconEntry = { configured: true, kind: "openai", url: "https://api.siliconflow.cn/v1/audio/speech", key_set: true };
  assert.equal(ownKeyReusable(oldSiliconEntry, switched, "tts"), false, "切换服务商后不得把旧服务商已存密钥当作当前服务商可用密钥");
  assert.match(builtinKeyPlaceholder(oldSiliconEntry, peer.sameOrigin, switched, "tts"), /自动复用“大模型”/);
  assert.notEqual(
    dashscopeClonedVoicesKey({ ...switched, api_key: "sk-a" }, oldSiliconEntry, false),
    dashscopeClonedVoicesKey({ ...switched, api_key: "sk-b" }, oldSiliconEntry, false),
    "切换密钥或目标模型时刷新克隆音色缓存键防跨账号串台",
  );
  const sameModelClone = applyDefaultTtsVoice(
    { ...switched, voice: "qwen-audio-3.1-tts-flash-moss-1234" },
    "qwen-audio-3.1-tts-flash",
  );
  assert.equal(sameModelClone.voice, "qwen-audio-3.1-tts-flash-moss-1234", "同模型专属克隆音色保留不覆盖");
  const crossModelReset = applyDefaultTtsVoice(sameModelClone, "qwen-audio-3.1-tts-plus");
  assert.equal(crossModelReset.voice, "longanhuan_v3.1", "切换到另一模型时自动清理绑死旧模型的克隆音色");
  const cosyClear = applyDefaultTtsVoice(switched, "cosyvoice-v3.5-flash");
  assert.equal(cosyClear.voice, "", "切到无 _v3.1 系统音色的 CosyVoice 时清空不兼容预设");
  const backToOpenai = applyDefaultTtsVoice(switchKind("tts", sameModelClone, "openai"));
  assert.equal(backToOpenai.url, "", "从千问默认地址切回 OpenAI 时清空千问地址避免空卡变脏");
  assert.equal(backToOpenai.voice, "alloy", "切回 OpenAI 时清理千问克隆音色");

  const payload = sectionPayload("tts", sameModelClone);
  assert.equal(payload.kind, "dashscope");
  assert.equal(payload.url, "https://maas.qianwenaiapi.com/api/v1");
  const restored = builtinModelForm("tts", {
    configured: true,
    kind: "dashscope",
    url: "https://maas.qianwenaiapi.com/api/v1/services/audio/tts/SpeechSynthesizer",
    model: "qwen-audio-3.1-tts-flash",
    voice: "qwen-audio-3.1-tts-flash-moss-1234",
    speed: 1,
  });
  assert.equal(restored.kind, "dashscope");
  assert.equal(restored.url, "https://maas.qianwenaiapi.com/api/v1");
  assert.match(
    builtinModelSummary("tts", { configured: true, kind: "dashscope", model: "qwen-audio-3.1-tts-flash" }, false),
    /千问 \/ 百炼/,
  );
});

test("本地合成音色下拉按语种分组，当前值不在音色表里时单独列出；Qwen3-TTS 固定语速（2026-11-25）", () => {
  const speakers = [
    { id: 45, name: "晓北", gender_label: "女声", lang_label: "中文普通话" },
    { id: 46, name: "晓妮", gender_label: "女声", lang_label: "中文普通话" },
    { id: 3, name: "Heart", gender_label: "女声", lang_label: "美式英语" },
  ];
  const groups = localTtsSpeakerGroups(speakers, "46");
  assert.deepEqual(groups.map((g) => g.label), ["中文普通话", "美式英语"]);
  assert.deepEqual(groups[0].options[1], { value: "46", label: "46 · 晓妮（女声）" });
  const stray = localTtsSpeakerGroups(speakers, "50");
  assert.deepEqual(stray.at(-1), { label: "当前值", options: [{ value: "50", label: "50（不在该模型的音色表里）" }] });
  assert.equal(localTtsSpeedFixed({ id: "qwen3_tts_0_6b", engine: "speech_cpp_tts" }), true);
  assert.equal(localTtsSpeedFixed({ id: "moss_vits", engine: "vits" }), false);
  assert.equal(localTtsSpeedFixed(null), false);
  assert.equal(localTtsSpeedFixed({ id: "qwen3_tts_1_7b", engine: "speech_cpp_tts", speed_adjustable: true }), false, "以后端 speed_adjustable 为准");
  assert.equal(localTtsSpeedFixed({ id: "kokoro", engine: "kokoro", speed_adjustable: false }), true);
  // n126：0.6B 与 1.7B 共用 speech 运行时，另一档还在时删除不提“会删推理引擎”
  const small = { id: "qwen3_tts_0_6b", kind: "tts", engine: "speech_cpp_tts", label: "Qwen3-TTS 0.6B", installed: true };
  const big = { id: "qwen3_tts_1_7b", kind: "tts", engine: "speech_cpp_tts", label: "Qwen3-TTS 1.7B", installed: true };
  assert.doesNotMatch(localModelDeleteText(small, [small, big], {}), /speech/);
  assert.match(localModelDeleteText(big, [small, { ...big }].map((m) => (m.id === small.id ? { ...m, installed: false } : m)), {}), /speech/);
});

test("没有的功能不显示：设备没有的控制项隐藏，叠加功能缺前提时给提示（n130）", () => {
  const session = (tools) => ({ session_id: "s1", device_id: "d1", device_tools: tools });
  const device = { device_id: "d1" };
  const full = builtinDeviceControlsView(device, session(["self.audio_speaker.set_volume", "self.screen.set_brightness", "self.screen.set_theme", "self.set_press_to_talk"]), {});
  assert.deepEqual([full.showVolume, full.showBrightness, full.showTheme, full.showPressToTalk], [true, true, true, true]);
  const bare = builtinDeviceControlsView(device, session(["self.get_device_status", "self.audio_speaker.set_volume"]), {});
  assert.deepEqual([bare.showVolume, bare.showBrightness, bare.showTheme, bare.showPressToTalk], [true, false, false, false], "在线且已上报工具清单：没有的控制项不显示");
  const loading = builtinDeviceControlsView(device, session([]), {});
  assert.deepEqual([loading.showBrightness, loading.showPressToTalk], [true, true], "工具清单还没读到：照旧显示（置灰）");
  const offline = builtinDeviceControlsView(device, null, {});
  assert.deepEqual([offline.showVolume, offline.showPressToTalk], [true, true], "离线：照旧显示（置灰）");

  assert.match(localAddonPrereqNote("kws", { vad: false }), /拾音判停/);
  assert.equal(localAddonPrereqNote("kws", { vad: true }), "");
  assert.match(
    localAddonPrereqNote("kws", { vad: true, kws: true, kws_model: "kws_zipformer_zh" }, [{ id: "kws_zipformer_zh", kind: "kws", label: "命令词抗噪", installed: false }]),
    /命令词抗噪.*尚未下载/,
  );
  assert.equal(
    localAddonPrereqNote("kws", { vad: true, kws: true, kws_model: "kws_zipformer_zh" }, [{ id: "kws_zipformer_zh", kind: "kws", label: "命令词抗噪", installed: true }]),
    "",
  );
});

test("本地离线声音克隆模型（qwen3_tts_1_7b_clone）：运行时区分、兜底门禁与一键测试计划校验（n131）", async () => {
  const { isAudioCppTtsModel, isSpeechTtsModel, resolveFallbackTtsModel, pipelineTestPlan } = await import("../src/voiceState.js");
  const cloneModel = {
    id: "qwen3_tts_1_7b_clone",
    kind: "tts",
    engine: "audio_cpp_tts",
    label: "Qwen3-TTS 1.7B 声音克隆（离线复刻）",
    speed_adjustable: false,
    installed: true,
  };
  const customVoice = {
    id: "qwen3_tts_1_7b",
    kind: "tts",
    engine: "speech_cpp_tts",
    label: "Qwen3-TTS 1.7B（中文最自然 · 可调语速）",
    speed_adjustable: true,
    installed: true,
  };
  assert.equal(isAudioCppTtsModel(cloneModel), true);
  assert.equal(isSpeechTtsModel(cloneModel), false, "克隆模型走 audio.cpp，不得误判为 speech.cpp");
  assert.equal(isSpeechTtsModel(customVoice), true);
  assert.equal(localTtsSpeedFixed(cloneModel), true, "克隆模型不支持调语速");
  assert.match(localModelDeleteText(cloneModel, [cloneModel, customVoice], {}), /audio\.cpp/);
  assert.doesNotMatch(localModelDeleteText(customVoice, [cloneModel, customVoice], {}), /audio\.cpp/);

  // 未上传参考录音时，克隆模型不作为云端异常自动兜底候选
  assert.equal(
    resolveFallbackTtsModel({ tts: false, tts_model: "qwen3_tts_1_7b_clone" }, [cloneModel], { tts_clone_ref: { configured: false } }),
    null,
  );
  assert.equal(
    resolveFallbackTtsModel({ tts: false, tts_model: "qwen3_tts_1_7b_clone" }, [cloneModel, customVoice], { tts_clone_ref: { configured: false } })?.id,
    "qwen3_tts_1_7b",
  );
  assert.equal(
    resolveFallbackTtsModel({ tts: false, tts_model: "qwen3_tts_1_7b_clone" }, [cloneModel, customVoice], { tts_clone_ref: { configured: true } })?.id,
    "qwen3_tts_1_7b_clone",
  );

  // 一键测试全部环节：未上传参考 WAV 时报错，上传后即使无 moss-voice-local 仍静态就绪
  const baseStatus = {
    models: {
      llm: { configured: true, kind: "openai", url: "https://api.example.com/v1/chat/completions", model: "gpt-4o-mini", key_set: true },
      asr: { configured: true, kind: "openai", url: "https://api.example.com/v1/audio/transcriptions", model: "whisper-1", key_set: true },
    },
    local: {
      helper_found: false,
      audiocpp_env: { ready: true, summary: "就绪" },
      tts_clone_ref: { configured: false, file_name: "", transcript: "" },
      settings: { vad: false, asr: false, tts: true, tts_model: "qwen3_tts_1_7b_clone", jev_filter_enabled: false },
      models: [cloneModel],
    },
  };
  const missingRefStep = pipelineTestPlan(baseStatus).find((s) => s.key === "tts");
  assert.equal(missingRefStep.ok, false);
  assert.match(missingRefStep.detail, /参考录音/);

  const readyStatus = {
    ...baseStatus,
    local: {
      ...baseStatus.local,
      tts_clone_ref: { configured: true, file_name: "moss550w.wav", transcript: "让人类永远保持理智" },
    },
  };
  const okStep = pipelineTestPlan(readyStatus).find((s) => s.key === "tts");
  assert.equal(okStep.ok, true);
  assert.match(okStep.detail, /moss550w\.wav/);
});

test("n132 全站语音能力门禁：千问克隆/系统音色、快速回答、热词、Jev 半截话、小智屏幕与 1.7B 指令语速档位", async () => {
  const {
    canCloneDashscopeModel,
    ttsVoiceOptionsFor,
    isLlmFastReplySupported,
    isAsrHotwordsSupported,
    isJevUnfinishedHoldSupported,
    normalizeQwen3Tts17bSpeed,
    QWEN3_TTS_1_7B_SPEED_OPTIONS,
    builtinDeviceControlsView,
    hasColorScreenPreviewTarget,
    groupedTools,
  } = await import("../src/voiceState.js");

  // 1. 千问 / 百炼：qwen3-tts* 无克隆、给系统音色；qwen-audio-3.0 / cosyvoice 支持克隆、无 _v3.1 系统音色
  assert.equal(canCloneDashscopeModel({ kind: "dashscope", model: "qwen-audio-3.1-tts-flash" }), true);
  assert.equal(canCloneDashscopeModel({ kind: "dashscope", model: "cosyvoice-v3.5-plus" }), true);
  assert.equal(canCloneDashscopeModel({ kind: "dashscope", model: "qwen3-tts-flash" }), false);
  assert.equal(canCloneDashscopeModel({ kind: "openai", model: "gpt-4o-mini-tts" }), false);
  assert.deepEqual(
    ttsVoiceOptionsFor({ kind: "dashscope", model: "qwen3-tts-flash" }).map((v) => v.id),
    ["Cherry", "Serena", "Ethan", "Chelsie"],
  );
  assert.deepEqual(ttsVoiceOptionsFor({ kind: "dashscope", model: "cosyvoice-v3.5-flash" }), []);

  // 2. 快速回答门禁对齐 openai.rs::thinking_off_params
  assert.equal(isLlmFastReplySupported({ models: { llm: { configured: false } } }), true, "未配置时保留供预填");
  assert.equal(isLlmFastReplySupported({ local: { colab: { active: true } }, models: { llm: { configured: true, url: "https://openrouter.ai/api/v1", model: "qwen/qwen3-32b" } } }), false, "Colab 接管时不显示");
  assert.equal(isLlmFastReplySupported({ models: { llm: { configured: true, url: "https://openrouter.ai/api/v1", model: "qwen/qwen3-32b" } } }), true);
  assert.equal(isLlmFastReplySupported({ models: { llm: { configured: true, url: "https://api.openai.com/v1", model: "gpt-5-mini" } } }), true);
  assert.equal(isLlmFastReplySupported({ models: { llm: { configured: true, url: "https://api.openai.com/v1", model: "gpt-4o" } } }), false);
  assert.equal(isLlmFastReplySupported({ models: { llm: { configured: true, url: "https://api.siliconflow.cn/v1", model: "deepseek-ai/DeepSeek-R1" } } }), false, "纯推理模型不支持关闭思考");
  assert.equal(isLlmFastReplySupported({ models: { llm: { configured: true, url: "http://127.0.0.1:11434/v1", model: "qwen3" } } }), false);

  // 3. 热词门禁覆盖本地 X-ASR 束搜索关闭与云端 SenseVoice / TeleSpeech
  assert.equal(isAsrHotwordsSupported({ asr: true, asr_model: "x_asr_int8", asr_beam_search: true }, null), true);
  assert.equal(isAsrHotwordsSupported({ asr: true, asr_model: "x_asr_int8", asr_beam_search: false }, null), false);
  assert.equal(isAsrHotwordsSupported({ asr: true, asr_model: "sense_voice" }, null), false);
  assert.equal(
    isAsrHotwordsSupported({ asr: false }, { models: { asr: { configured: true, kind: "openai", model: "FunAudioLLM/SenseVoiceSmall" } } }),
    false,
  );
  assert.equal(
    isAsrHotwordsSupported({ asr: false }, { models: { asr: { configured: true, kind: "doubao", model: "volc.bigasr.sauc.duration" } } }),
    true,
  );

  // 4. Jev 半截话不抢话门禁：9B 与 CPU 下的 4B 隐藏
  assert.equal(isJevUnfinishedHoldSupported({ jev_model: "typesafe/jev-1.14" }, {}), true);
  assert.equal(isJevUnfinishedHoldSupported({ jev_model: "onejev_1_6_9b" }, {}), false);
  assert.equal(isJevUnfinishedHoldSupported({ jev_model: "onejev_1_6_4b" }, { local: { onejev_env: { accelerator: "cpu" } } }), false);
  assert.equal(isJevUnfinishedHoldSupported({ jev_model: "onejev_1_6_4b" }, { local: { onejev_env: { accelerator: "metal" } } }), true);

  // 5. 本地 qwen3_tts_1_7b 5 档说话指令语速归一化
  assert.equal(QWEN3_TTS_1_7B_SPEED_OPTIONS.length, 5);
  assert.equal(normalizeQwen3Tts17bSpeed("0.55"), "0.6");
  assert.equal(normalizeQwen3Tts17bSpeed("0.85"), "0.8");
  assert.equal(normalizeQwen3Tts17bSpeed("1"), "1");
  assert.equal(normalizeQwen3Tts17bSpeed("1.25"), "1.2");
  assert.equal(normalizeQwen3Tts17bSpeed("1.8"), "1.4");
  const qwen17bLegacySpeed = { ...localSettingsForm({}), tts_model: "qwen3_tts_1_7b", tts_speed: "2.5" };
  assert.equal(localModelSettingsError(qwen17bLegacySpeed), "");
  assert.equal(localSettingsPayload(qwen17bLegacySpeed).tts_speed, 1.4);

  // 6. 无屏/单色屏小智控制项与副屏画风分组门禁，以及内置链路/严格模式隐藏电脑控制工具组
  const screenlessOnline = builtinDeviceControlsView(
    { device_id: "d-headless", status: "allowed" },
    { session_id: "s1", device_id: "d-headless", device_tools: ["self.get_device_status", "self.audio_speaker.set_volume"] },
    {},
  );
  assert.equal(screenlessOnline.showPreview, false, "无屏幕固件不显示投送雕刻预览按钮");
  assert.equal(screenlessOnline.volumeKnown, false, "既无实时状态也无偏好记忆时默认 60% 不锁定应用按钮");
  assert.equal(screenlessOnline.brightnessKnown, false);
  const oledOffline = builtinDeviceControlsView(
    {
      device_id: "d-oled",
      status: "allowed",
      hello_json: JSON.stringify({ mcp: true }),
      status_json: JSON.stringify({ audio_speaker: { volume: 70 } }),
    },
    null,
    {},
  );
  assert.equal(oledOffline.volumeKnown, true);
  assert.equal(oledOffline.liveVolumeKnown, true);
  assert.equal(oledOffline.brightnessKnown, false);
  assert.equal(oledOffline.showTheme, true, "离线且支持 MCP 时保留置灰控制项，避免误判省略 screen 字段的 OLED/AMOLED");
  assert.equal(oledOffline.showPreview, true);
  const noMcpOffline = builtinDeviceControlsView(
    {
      device_id: "d-nomcp",
      status: "allowed",
      hello_json: JSON.stringify({ mcp: false }),
    },
    null,
    {},
  );
  assert.equal(noMcpOffline.showVolume, false);
  assert.equal(noMcpOffline.showTheme, false);
  assert.equal(noMcpOffline.showPreview, false, "离线且 hello 明确 mcp=false 时隐藏全部快捷控制");
  assert.equal(
    hasColorScreenPreviewTarget({
      devices: [
        { device_id: "d-oled", status: "allowed", hello_json: JSON.stringify({ mcp: true }) },
        { device_id: "d-nomcp", status: "allowed", hello_json: JSON.stringify({ mcp: false }) },
      ],
      sessions: [
        {
          session_id: "s-oled",
          device_id: "d-oled",
          device_tools: ["self.get_device_status", "self.screen.get_info"],
          screen_info: { width: 128, height: 64, monochrome: true },
        },
      ],
    }),
    false,
    "全部已允许设备确认为在线单色/无屏或离线 mcp=false 时隐藏彩屏画风预览分组",
  );
  assert.equal(
    hasColorScreenPreviewTarget({
      devices: [{ device_id: "d-offline-mcp", status: "allowed", hello_json: JSON.stringify({ mcp: true }) }],
      sessions: [],
    }),
    true,
    "离线但支持 MCP 的设备未确认屏幕类型时保留彩屏预览分组",
  );
  assert.equal(hasColorScreenPreviewTarget({ devices: [], sessions: [] }), true, "尚未绑定设备时保留预览分组");

  const tools = [
    { name: "laser_safe_action_tool", enabled: true, can_disable: false },
    { name: "voice_timer_tool", enabled: true, can_disable: true, builtin_only: true },
    { name: "open_app_tool", enabled: true, can_disable: true },
  ];
  assert.equal(groupedTools(tools).some((g) => g.id === "desktop"), true);
  assert.equal(groupedTools(tools, { hideDesktop: true }).some((g) => g.id === "desktop"), false);
  assert.equal(groupedTools(tools, { hideBuiltinOnly: false }).some((g) => g.id === "voice"), true);
  assert.equal(groupedTools(tools, { hideBuiltinOnly: true }).some((g) => g.id === "voice"), false);
});

test("Colab T4 固定模型归一：笔记本忽略请求模型字段，表单与保存载荷固定写入标准常量", async () => {
  const { readFileSync } = await import("node:fs");
  const {
    COLAB_FIXED_LLM_MODEL,
    COLAB_FIXED_TTS_MODEL,
    COLAB_FIXED_TTS_VOICE,
    colabSavePayload,
    colabSettingsError,
    colabSettingsForm,
  } = await import("../src/voiceState.js");

  const form = colabSettingsForm({
    enabled: true,
    url: "https://demo-colab.trycloudflare.com/v1",
    llm_model: "legacy-custom-llm",
    tts_model: "legacy-custom-tts",
    tts_voice: "legacy-custom-voice",
    tts_speed: 1.25,
  });
  assert.equal(form.llm_model, COLAB_FIXED_LLM_MODEL);
  assert.equal(form.tts_model, COLAB_FIXED_TTS_MODEL);
  assert.equal(form.tts_voice, COLAB_FIXED_TTS_VOICE);
  assert.equal(form.llm_model, "qwen3-vl-8b");
  assert.equal(form.tts_model, "qwen3-tts");
  assert.equal(form.tts_voice, "moss");
  assert.equal(form.tts_speed, "1.25");
  assert.equal(colabSettingsError(form, true, false), "");

  const payload = colabSavePayload({
    ...form,
    llm_model: "tampered-llm",
    tts_model: "tampered-tts",
    tts_voice: "tampered-voice",
    api_key: " moss-secret-key-123456 ",
  });
  assert.deepEqual(payload, {
    enabled: true,
    url: "https://demo-colab.trycloudflare.com/v1",
    llm_model: "qwen3-vl-8b",
    tts_model: "qwen3-tts",
    tts_voice: "moss",
    tts_speed: 1.25,
    api_key: "moss-secret-key-123456",
  });

  const colabSectionSrc = readFileSync(
    new URL("../src/components/voice-builtin/ColabBridgeSection.jsx", import.meta.url),
    "utf8",
  );
  assert.match(colabSectionSrc, /hasLegacyModelOverride/, "已存有历史自定义模型值时允许直接点保存归一");
});

test("VA5 本机 AI 调试注入开关与设备发送测试文字输入框：默认关闭、开启前须确认、关闭时不显示输入框且不泄露令牌", async () => {
  const { readFileSync } = await import("node:fs");
  const {
    DEBUG_TEXT_INJECT_CONFIRM_OPTIONS,
    DEBUG_TEXT_INJECT_CONFIRM_TEXT,
    debugInjectStateView,
  } = await import("../src/voiceState.js");

  // 1. 开启确认文案必须写明本机令牌、24 小时自动作废与禁止物理动作
  assert.match(DEBUG_TEXT_INJECT_CONFIRM_TEXT, /debug\/voice-debug\.token/);
  assert.match(DEBUG_TEXT_INJECT_CONFIRM_TEXT, /24 小时/);
  assert.match(DEBUG_TEXT_INJECT_CONFIRM_TEXT, /不能触发.*物理动作/);
  assert.equal(DEBUG_TEXT_INJECT_CONFIRM_OPTIONS.tone, "warning");

  // 2. 默认关闭时，即使设备在线且已允许也不显示输入框
  const offView = debugInjectStateView({
    local: { settings: { debug_text_inject_enabled: false } },
    debug_inject: { enabled: false, active: false, token_file_rel: "debug/voice-debug.token" },
  });
  assert.equal(offView.enabled, false);
  assert.equal(offView.showDeviceInput({ device_id: "d1", status: "allowed" }, true), false);

  // 3. 开启后仅对在线且已允许设备显示输入框；离线/待允许/已撤销不显示；只暴露相对路径
  const onView = debugInjectStateView({
    debug_inject: {
      enabled: true,
      active: true,
      port: 18009,
      expires_at: 1_900_000_000,
      token_file_rel: "debug/voice-debug.token",
    },
  });
  assert.equal(onView.enabled, true);
  assert.equal(onView.active, true);
  assert.equal(onView.port, 18009);
  assert.equal(onView.tokenFileRel, "debug/voice-debug.token");
  assert.equal(onView.showDeviceInput({ device_id: "d1", status: "allowed" }, true), true);
  assert.equal(onView.showDeviceInput({ device_id: "d1", status: "allowed" }, false), false);
  assert.equal(onView.showDeviceInput({ device_id: "d1", status: "pending" }, true), false);
  assert.equal(onView.showDeviceInput({ device_id: "d1", status: "revoked" }, true), false);

  // 4. 组件源码核验：开关已挪到“记录与诊断 › AI 联调与测试”（保留确认弹窗与原 id），服务页不再显示；输入框只在开启时渲染
  const servicePanelSrc = readFileSync(
    new URL("../src/components/voice-builtin/BuiltinServicePanel.jsx", import.meta.url),
    "utf8",
  );
  assert.doesNotMatch(servicePanelSrc, /voice-debug-inject-switch/);

  const aiHubSrc = readFileSync(
    new URL("../src/components/voice-builtin/AiBenchAssistantCard.jsx", import.meta.url),
    "utf8",
  );
  assert.match(aiHubSrc, /voice-debug-inject-switch/);
  assert.match(aiHubSrc, /showConfirm\(\s*DEBUG_TEXT_INJECT_CONFIRM_TEXT/);
  assert.match(aiHubSrc, /debug_text_inject_enabled:\s*on/);

  const devicesPanelSrc = readFileSync(
    new URL("../src/components/voice-builtin/BuiltinDevicesPanel.jsx", import.meta.url),
    "utf8",
  );
  assert.match(devicesPanelSrc, /debugInject\.showDeviceInput\(device,\s*online\)/);
  assert.match(devicesPanelSrc, /voiceApi\.deviceRequest\(device\.device_id,\s*"inject_text"/);

  const tracesSrc = readFileSync(
    new URL("../src/components/voice-builtin/LiveDebugTraces.jsx", import.meta.url),
    "utf8",
  );
  assert.match(tracesSrc, /trace\.simulated/);
  assert.match(tracesSrc, /模拟门禁已拒绝/);
});

test("VC4/VD4/VD6 AI 联调与测试状态清单、真人录音前提提示词脱敏与测试时间窗界面标记", async () => {
  const { readFileSync } = await import("node:fs");
  const { aiBenchChecklistView, buildAiBenchPrompt, voiceInputSourceView } = await import("../src/voiceState.js");

  const fakeSecret = ["sk", "LeakTestKey0123456789ABCDEF"].join("-");
  const fakeToken = "debugtoken0123456789abcdef0123456789abcdef";

  // 1. n151 未就绪态：主区聚焦 3 项必要状态（联调开关、小智在线、问题回归集），外放素材统计收归高级分组
  const coldStatus = {
    debug_inject: { enabled: false, active: false, token: fakeToken },
    sessions: [],
    bench_recordings: { corpus_count: 13, total_recordings: 0, speaker_count: 0, complete_speaker_count: 0 },
    regression: { dir_rel: "voice-bench/regression", total_cases: 0, passed_count: 0, failed_count: 0, untested_count: 0 },
  };
  const coldView = aiBenchChecklistView(coldStatus);
  assert.equal(coldView.items.length, 3);
  assert.deepEqual(
    coldView.items.map((i) => i.key),
    ["debug_inject", "online_device", "regression"],
  );
  assert.equal(coldView.items.find((i) => i.key === "debug_inject").ok, false);
  assert.equal(coldView.items.find((i) => i.key === "online_device").ok, false);
  const coldRegItem = coldView.items.find((i) => i.key === "regression");
  assert.equal(coldRegItem.ok, false);
  assert.equal(coldRegItem.statusText, "暂无用例");
  const coldRecItem = coldView.recordingsSummaryItem;
  assert.equal(coldRecItem.ok, false);
  assert.equal(coldRecItem.warn, false);
  assert.match(coldRecItem.statusText, /唤醒词未录/);
  assert.doesNotMatch(coldRecItem.fixHint, /无需你开口说话/);
  assert.match(coldRecItem.fixHint, /网上能找到就不用你录；唤醒词找不到时请录一次，长期复用/);
  assert.equal(coldView.items.some((i) => i.key === "local_tts"), false);
  assert.equal(coldView.items.some((i) => i.key === "asr_corpus"), false);

  // 1b. 唤醒词已录 / 网上已有匹配唤醒词样本 / 有需重录句时的状态清单与提示文案
  const wakeRecordedView = aiBenchChecklistView({
    ...coldStatus,
    bench_recordings: {
      corpus_count: 13,
      total_recordings: 1,
      wake_word_recorded: true,
      speaker_count: 1,
      complete_speaker_count: 0,
    },
  });
  const wakeRecordedItem = wakeRecordedView.recordingsSummaryItem;
  assert.equal(wakeRecordedView.wakeWordReady, true);
  assert.match(wakeRecordedItem.statusText, /唤醒词已就绪/);
  assert.match(wakeRecordedItem.fixHint, /唤醒词录音已就绪/);

  const wakeOnlineView = aiBenchChecklistView({
    ...coldStatus,
    bench_recordings: {
      corpus_count: 13,
      total_recordings: 3,
      online_count: 3,
      wake_word_recorded: false,
      wake_word_online_matched: true,
      speaker_count: 1,
      complete_speaker_count: 0,
    },
  });
  const wakeOnlineItem = wakeOnlineView.recordingsSummaryItem;
  assert.equal(wakeOnlineView.wakeWordReady, true);
  assert.equal(wakeOnlineView.wakeWordOnlineMatched, true);
  assert.match(wakeOnlineItem.statusText, /唤醒词已就绪/);
  assert.match(wakeOnlineItem.fixHint, /网上样本已匹配当前唤醒词/);

  const staleView = aiBenchChecklistView({
    ...coldStatus,
    bench_recordings: {
      corpus_count: 13,
      total_recordings: 13,
      wake_word_recorded: false,
      speaker_count: 1,
      complete_speaker_count: 0,
      speakers: [{ speaker: "我", recorded_count: 11, stale_count: 2, corpus_count: 13, complete: false }],
    },
  });
  const staleRecItem = staleView.recordingsSummaryItem;
  assert.equal(staleView.staleRecordingsCount, 2);
  assert.equal(staleRecItem.warn, true);
  assert.match(staleRecItem.statusText, /唤醒词未录/);
  assert.match(staleRecItem.statusText, /2 句需重录/);
  assert.match(staleRecItem.fixHint, /有 2 句句子已更新，请重录/);
  assert.match(staleRecItem.fixHint, /网上能找到就不用你录；唤醒词找不到时请录一次，长期复用/);
  const staleE2ePrompt = buildAiBenchPrompt(
    {
      ...coldStatus,
      bench_recordings: {
        corpus_count: 13,
        total_recordings: 13,
        online_count: 0,
        wake_word_recorded: false,
        stale_recordings_count: 2,
        speaker_count: 1,
        complete_speaker_count: 0,
        speakers: [{ speaker: "我", recorded_count: 11, stale_count: 2, corpus_count: 13, complete: false }],
      },
    },
    "e2e",
  );
  assert.match(staleE2ePrompt, /标准语料已录 11 \/ 13 句，网上样本 0 条，唤醒词未录，2 句需重录/);

  // 2. 全就绪 + 测试时间窗打开态
  const readyStatus = {
    debug_inject: { enabled: true, active: true, port: 18009, token: fakeToken },
    sessions: [
      {
        device_id: "aa:bb:cc:11:22:33",
        session_id: "sess-1",
        state: "listening",
        bench_window: { active: true, max_minutes: 30, expires_at: 1_900_000_000 },
      },
    ],
    bench_recordings: { corpus_count: 13, total_recordings: 26, speaker_count: 2, complete_speaker_count: 2 },
    regression: { dir_rel: "voice-bench/regression", total_cases: 4, passed_count: 3, failed_count: 1, untested_count: 0 },
    process_trace_enabled: true,
    debug_traces: [
      ...Array.from({ length: 12 }, (_, idx) => ({
        id: idx + 1,
        has_audio: true,
        reference_text: idx < 8 ? `标准句${idx + 1}` : null,
      })),
      { id: 99, has_audio: false, reference_text: "无录音轮次不计入离线识别测评语料" },
    ],
  };
  const readyView = aiBenchChecklistView(readyStatus);
  assert.equal(readyView.items.length, 3);
  assert.equal(readyView.activeBenchWindows.length, 1);
  assert.match(readyView.recordingsSummaryItem.statusText, /2 位说话人已录齐/);
  const readyRegItem = readyView.items.find((i) => i.key === "regression");
  assert.equal(readyRegItem.statusText, "共 4 条 · 最近通过 3 / 4");
  assert.equal(readyRegItem.warn, true);

  // 2a. n151 两份核心提示词（分析我标记的真实对话 / 回放回归集）
  const analyzePrompt = buildAiBenchPrompt({ ...readyStatus, extra: fakeSecret }, "analyze_issues");
  assert.match(analyzePrompt, /分析我标记的真实对话并回放验证/);
  assert.match(analyzePrompt, /AGENTS\.md/);
  assert.match(analyzePrompt, /docs\/developer\/safety\.md.*§4\.6 \/ §4\.7/);
  assert.match(analyzePrompt, /回归集 4 条（最近通过 3 \/ 4/);
  assert.match(analyzePrompt, /regression-replay\.mjs --device aa:bb:cc:11:22:33/);
  assert.match(analyzePrompt, /regression-replay\.mjs --asr-only/);
  assert.match(analyzePrompt, /1\. 诊断（只测不改）/);
  assert.match(analyzePrompt, /2\. 对症修复/);
  assert.match(analyzePrompt, /3\. 独立复测[\s\S]*verify\.mjs --finish[\s\S]*重启 MOSS/);
  assert.match(analyzePrompt, /最多 3 轮/);
  assert.match(analyzePrompt, /报告修好几条、还剩几条/);
  assert.match(analyzePrompt, /不要测试激光雕刻机/);
  assert.ok(!analyzePrompt.includes(fakeToken));
  assert.ok(!analyzePrompt.includes(fakeSecret));
  assert.ok(!/\/Users\/|\/home\/|[A-Z]:\\Users\\/i.test(analyzePrompt));

  const analyzePromptWithNote = buildAiBenchPrompt(readyStatus, "analyze_issues", {
    issueNote: "刚换了方案觉得反应偏慢",
  });
  assert.match(analyzePromptWithNote, /## 我补充的问题说明\n- 刚换了方案觉得反应偏慢/);

  const auditPromptDefault = buildAiBenchPrompt(
    {
      ...readyStatus,
      extra: fakeSecret,
      models: {
        llm: { configured: true, model: "deepseek-v4.1-flash-1017" },
      },
      local: {
        settings: {
          vad: true,
          vad_model: "silero_vad_v6",
          kws: true,
          kws_model: "kws_zipformer_zh",
          asr: true,
          asr_model: "qwen3_asr_0_6b",
          jev_filter_enabled: true,
          jev_model: "typesafe/jev-1.14",
          tts: true,
          tts_model: "qwen3_tts_1_7b",
        },
      },
    },
    "audit_recent",
  );
  assert.match(auditPromptDefault, /检查最近语音表现与优化点（只读）/);
  assert.match(auditPromptDefault, /全程严格只读/);
  assert.match(auditPromptDefault, /禁止修改任何代码、配置文件、数据库或模型/);
  assert.match(auditPromptDefault, /scripts\/laser-bench\/\*/);
  assert.match(auditPromptDefault, /未填具体症状/);
  assert.match(auditPromptDefault, /已有 1 台小智在线；/);
  assert.doesNotMatch(auditPromptDefault, /aa:bb:cc:11:22:33/, "只读排查提示词不应写入设备真实 MAC");
  assert.doesNotMatch(auditPromptDefault, /判停 true|识别 true|合成 true/);
  assert.match(
    auditPromptDefault,
    /当前语音链路：判停 silero_vad_v6\+kws_zipformer_zh ｜ 识别 qwen3_asr_0_6b ｜ Jev typesafe\/jev-1\.14 ｜ 大模型 deepseek-v4\.1-flash-1017 ｜ 合成 qwen3_tts_1_7b。/,
  );
  assert.ok(!auditPromptDefault.includes(fakeToken));
  assert.ok(!auditPromptDefault.includes(fakeSecret));
  assert.ok(!/\/Users\/|\/home\/|[A-Z]:\\Users\\/i.test(auditPromptDefault));

  const syntheticKey = `${"sk"}-${"k".repeat(20)}`;
  const auditPromptWithNote = buildAiBenchPrompt(readyStatus, "audit_recent", {
    issueNote: `觉得有点 AI 味\u2028老插嘴 wss://host/mcp/?token=tok987654 aa:bb:cc:dd:ee:ff 192.168.1.50 COM6 "C:\\\\Users\\\\demo\\\\secret.txt" ${syntheticKey}`,
  });
  assert.match(auditPromptWithNote, /## 我感受到的问题（优先核查）/);
  assert.match(
    auditPromptWithNote,
    /觉得有点 AI 味 老插嘴 wss:\/\/host\/mcp\/\?token=\[REDACTED\] <device-id> <device-ip> <serial-port> "<path>" \[REDACTED\]/,
  );
  assert.ok(!auditPromptWithNote.includes("tok987654"));
  assert.ok(!auditPromptWithNote.includes("aa:bb:cc:dd:ee:ff"));
  assert.ok(!auditPromptWithNote.includes("192.168.1.50"));
  assert.ok(!auditPromptWithNote.includes("COM6"));
  assert.ok(!auditPromptWithNote.includes(syntheticKey));
  assert.ok(!auditPromptWithNote.includes("demo"));

  const boundaryNote = `${"甲".repeat(232)} ${"sk"}-boundary${"z".repeat(16)}`;
  const boundaryPrompt = buildAiBenchPrompt(readyStatus, "audit_recent", { issueNote: boundaryNote });
  assert.ok(!boundaryPrompt.includes("sk-boundary"), "跨 240 字边界的密钥也必须先脱敏再截断，绝不漏出密钥前缀");

  const replayPrompt = buildAiBenchPrompt({ ...readyStatus, extra: fakeSecret }, "replay_regression");
  assert.match(replayPrompt, /回放小智语音回归集（只测不改）/);
  assert.match(replayPrompt, /禁止修改任何代码/);
  assert.match(replayPrompt, /regression-replay\.mjs --device aa:bb:cc:11:22:33/);
  assert.match(replayPrompt, /regression-replay\.mjs --asr-only/);
  assert.match(replayPrompt, /不要测试激光雕刻机/);
  assert.ok(!replayPrompt.includes(fakeToken));
  assert.ok(!replayPrompt.includes(fakeSecret));
  assert.ok(!/\/Users\/|\/home\/|[A-Z]:\\Users\\/i.test(replayPrompt));

  // 2b. 4 种音源分类视图
  assert.equal(voiceInputSourceView({ simulated: false, bench_window: false }).key, "live_mic");
  assert.equal(voiceInputSourceView({ simulated: false, bench_window: false }).text, "小智实时说话");
  assert.equal(voiceInputSourceView({ simulated: true, bench_window: true }).key, "e2e_playback");
  assert.equal(voiceInputSourceView({ simulated: true, bench_window: true }).text, "整体测试外放录音");
  assert.equal(voiceInputSourceView({ input_source: "digital_inject" }).key, "digital_inject");
  assert.equal(voiceInputSourceView({ input_source: "digital_inject" }).text, "数字录音直通");
  assert.equal(voiceInputSourceView({ simulated: true, bench_window: false }).key, "text_inject");
  assert.equal(voiceInputSourceView({ simulated: true, bench_window: false }).text, "文字直通（无音频）");

  // 3. VG 精简提示词：引用项目规范不重复堆限制、含子代理 4 角色分工与单代理回退、真机串行、最多 3 轮、覆盖率与收尾，篇幅大幅收敛且绝不含令牌/密钥/本机绝对路径
  const e2ePromptCold = buildAiBenchPrompt(coldStatus, "e2e");
  assert.match(e2ePromptCold, /标准语料已录 0 \/ 13 句，网上样本 0 条/);
  assert.match(e2ePromptCold, /录制测试语料/);

  const e2ePrompt = buildAiBenchPrompt({ ...readyStatus, extra: fakeSecret }, "e2e");
  assert.ok(e2ePrompt.length < 1800, `VG 主提示词须明显短于旧版（旧版 5687 字符），当前 ${e2ePrompt.length} 字符`);
  // 引用项目规范，不重复堆砌具体门禁文件名或内部参数名
  assert.match(e2ePrompt, /AGENTS\.md/);
  assert.match(e2ePrompt, /docs\/developer\/safety\.md.*§4\.6 \/ §4\.7/);
  assert.doesNotMatch(e2ePrompt, /sim_guard\.rs|PREROLL_MS|System\.Speech|或同名.*\.txt|<id>\.txt/);
  // 前提由用户完成、预检不满足暂停、自动唤醒（不要求用户手动喊）、仅到生成预览、git pull + --finish
  assert.match(e2ePrompt, /git pull/);
  assert.match(e2ePrompt, /node scripts\/verify\.mjs --finish/);
  assert.match(e2ePrompt, /由用户完成/);
  assert.match(e2ePrompt, /暂停/);
  assert.match(e2ePrompt, /脚本会用唤醒词录音自动唤醒/);
  assert.match(e2ePrompt, /缺唤醒录音时先找网上真人语音.*录一次/);
  assert.doesNotMatch(e2ePrompt, /请先唤醒小智|与唤醒由用户完成|需用户唤醒/);
  assert.match(e2ePrompt, /30–50 cm/);
  assert.match(e2ePrompt, /生成预览/);
  assert.match(e2ePrompt, /不要测试激光雕刻机/);
  assert.match(e2ePrompt, /不运行 `scripts\/laser-bench\/\*`/);
  assert.match(e2ePrompt, /激光空跑模式/);
  // 网上素材 4 字段 + 动态覆盖率状态与汇报要求
  assert.match(e2ePrompt, /`text`、`dataset`、`license`、`source_url`/);
  assert.match(e2ePrompt, /recordings\/online\//);
  assert.match(e2ePrompt, /标准语料已录 13 \/ 13 句.*网上样本 0 条/);
  assert.match(e2ePrompt, /素材覆盖率/);
  assert.match(e2ePrompt, /标准语料 X \/ 13 句有真人录音/);
  assert.match(e2ePrompt, /工作室术语识别是否覆盖/);
  // 三个脚本命令与参数（本地优先 + 云端费用提醒）
  assert.match(e2ePrompt, /live-xiaozhi-debug\.mjs --device aa:bb:cc:11:22:33/);
  assert.match(e2ePrompt, /xiaozhi-e2e\.mjs --device aa:bb:cc:11:22:33 --max-online 20 --max-minutes 30/);
  assert.match(
    e2ePrompt,
    /asr-bench\.mjs --models sense_voice,sense_voice_2025,x_asr_streaming,paraformer_streaming,qwen3_asr_0_6b,firered_asr2_ctc --noise-levels clean,fan,pump/,
  );
  assert.match(e2ePrompt, /离线合成横评.*默认本地.*--models cloud.*同意.*tts-bench\.mjs/);
  assert.match(e2ePrompt, /云端.*费用/);
  assert.match(e2ePrompt, /scripts\/voice-bench\/README\.md/);
  // 子代理 4 角色分工 + 无子代理回退 + 真机串行 + 最多 3 轮 + 收尾关闭开关
  assert.match(e2ePrompt, /如果你支持子代理，按以下角色分工；不支持就由你自己按同样的阶段顺序执行/);
  assert.match(e2ePrompt, /1\. 诊断（只测不改）/);
  assert.match(e2ePrompt, /2\. 对症修复/);
  assert.match(e2ePrompt, /3\. 独立复测[\s\S]*verify\.mjs --finish[\s\S]*重启 MOSS[\s\S]*调试注入开关[\s\S]*纯脚本或测试改动免快更重启/);
  assert.match(e2ePrompt, /4\. 提交前审查/);
  assert.match(e2ePrompt, /真机测试一次只能跑一个/);
  assert.match(e2ePrompt, /最多 3 轮/);
  assert.match(e2ePrompt, /关闭“允许本机 AI 调试注入”开关/);
  // 零凭据与绝对路径泄露
  assert.ok(!e2ePrompt.includes(fakeToken), "提示词绝不能包含调试令牌");
  assert.ok(!e2ePrompt.includes(fakeSecret), "提示词绝不能包含密钥");
  assert.ok(!/\/Users\/|\/home\/|[A-Z]:\\Users\\/i.test(e2ePrompt), "提示词绝不能包含本机绝对路径");

  const partialUnknownPrompt = buildAiBenchPrompt(
    {
      debug_inject: { enabled: true },
      sessions: [{ device_id: "aa:bb:cc:11:22:33" }],
      bench_recordings: {
        corpus_count: 13,
        total_recordings: 9,
        speaker_count: 1,
        complete_speaker_count: 0,
        speakers: [{ speaker: "我", recorded_count: 5, corpus_count: 13, complete: false }],
      },
    },
    "e2e",
  );
  assert.match(partialUnknownPrompt, /标准语料已录 5 \/ 13 句，网上样本 未知/);

  const installedLocalPrompt = buildAiBenchPrompt(
    {
      ...readyStatus,
      local: {
        models: [
          { id: "sense_voice", kind: "asr", installed: true },
          { id: "qwen3_asr_0_6b", kind: "asr", installed: true },
          { id: "firered_asr2_ctc", kind: "asr", installed: false },
        ],
      },
    },
    "e2e",
  );
  assert.match(installedLocalPrompt, /asr-bench\.mjs --models sense_voice,qwen3_asr_0_6b --noise-levels clean,fan,pump/);

  const e2ePromptWithOpts = buildAiBenchPrompt(readyStatus, "e2e", {
    compareDigital: true,
    noise: "fan",
    speaker: "家人 A",
  });
  assert.match(e2ePromptWithOpts, /--speaker "家人 A"/);
  assert.match(e2ePromptWithOpts, /--compare-digital/);
  assert.match(e2ePromptWithOpts, /--noise fan --noise-gain 0\.22/);

  const textPrompt = buildAiBenchPrompt(readyStatus, "text");
  assert.match(textPrompt, /live-xiaozhi-debug\.mjs/);
  assert.match(textPrompt, /唤醒词录音自动唤醒/);
  assert.match(textPrompt, /唤醒词未录/);
  assert.match(textPrompt, /合成降级/);
  assert.doesNotMatch(textPrompt, /请先唤醒小智|开关与设备唤醒由用户完成/);
  assert.match(textPrompt, /不要测试激光雕刻机/);
  assert.ok(textPrompt.length < 500, `精简后的文字直通提示词应明显缩短，当前 ${textPrompt.length} 字符`);
  assert.ok(!textPrompt.includes(fakeToken));

  const asrPrompt = buildAiBenchPrompt(readyStatus, "asr");
  assert.match(asrPrompt, /asr-bench\.mjs/);
  assert.match(asrPrompt, /不要测试激光雕刻机/);
  assert.match(asrPrompt, /8 条已标注/);
  assert.ok(asrPrompt.length < 600, `精简后的识别测评提示词应明显缩短，当前 ${asrPrompt.length} 字符`);
  assert.ok(!asrPrompt.includes(fakeToken));

  // 4. VD6 组件源码守卫：测试时间窗标记与“立即结束测试”按钮、AI 联调与测试四块顺序与唯一主按钮、对话记录“模拟（整体测试）”
  const devicesPanelSrc = readFileSync(
    new URL("../src/components/voice-builtin/BuiltinDevicesPanel.jsx", import.meta.url),
    "utf8",
  );
  assert.match(devicesPanelSrc, /整体测试中（物理动作已锁定）/);
  assert.match(devicesPanelSrc, /立即结束测试/);
  assert.match(devicesPanelSrc, /voiceApi\.deviceRequest\(device\.device_id,\s*"close_bench_window"\)/);

  const assistantSrc = readFileSync(
    new URL("../src/components/voice-builtin/AiBenchAssistantCard.jsx", import.meta.url),
    "utf8",
  );
  assert.match(assistantSrc, /分析我标记的真实对话（推荐）/);
  assert.match(assistantSrc, /检查最近语音（只读）/);
  assert.match(assistantSrc, /回放回归集/);
  assert.match(assistantSrc, /id="voice-ai-bench-issue-input"/);
  assert.match(assistantSrc, /id="voice-ai-bench-copy-analyze"/);
  assert.match(assistantSrc, /id="voice-ai-bench-copy-audit"/);
  assert.match(assistantSrc, /id="voice-ai-bench-copy-replay"/);
  assert.match(assistantSrc, /id="voice-ai-bench-advanced-fold"/);
  assert.match(assistantSrc, /一键复制 AI 全自动调试提示词/);
  assert.match(assistantSrc, /id="voice-bench-recordings-fold"/);
  assert.match(assistantSrc, /13 句标准语料录音台/);
  assert.match(assistantSrc, /句需重录/);
  assert.doesNotMatch(assistantSrc, /默认不用录|无需你开口说话/);
  assert.match(assistantSrc, /buildAiBenchPrompt\(/);
  assert.match(assistantSrc, /aiBenchChecklistView\(/);
  const idxChecklist = assistantSrc.indexOf('id="voice-ai-bench-checklist"');
  const idxSwitch = assistantSrc.indexOf('id="voice-debug-inject-switch"');
  const idxCopy = assistantSrc.indexOf('id="voice-ai-bench-prompt-actions"');
  const idxAdvanced = assistantSrc.indexOf('id="voice-ai-bench-advanced-fold"');
  const idxRecorder = assistantSrc.indexOf("<BenchRecordingsSection");
  const idxLaser = assistantSrc.indexOf("<LaserBenchSection");
  assert.ok(
    idxChecklist > 0 &&
      idxChecklist < idxSwitch &&
      idxSwitch < idxCopy &&
      idxCopy < idxAdvanced &&
      idxAdvanced < idxRecorder &&
      idxRecorder < idxLaser,
    "VD6/LD/n151：AI 联调与测试分组内必须按 状态清单［含联调开关］→ 双核心复制按钮 → 默认折叠高级分组［含外放与录音台］→ 激光雕刻机测试 排列",
  );
  assert.match(assistantSrc, /const isBuiltin = mode === "builtin"/, "LD：语音子块仅在 builtin 下展示，激光子块始终展示");
  assert.doesNotMatch(assistantSrc, /<VoiceAsrCorpusCard/, "识别语料已合并进完整过程记录与对话记录与排障");

  const tracesSrc = readFileSync(
    new URL("../src/components/voice-builtin/LiveDebugTraces.jsx", import.meta.url),
    "utf8",
  );
  assert.match(tracesSrc, /模拟（整体测试）/);
  assert.match(tracesSrc, /trace\.bench_window/);
  assert.match(tracesSrc, /这轮有问题/);
  assert.match(tracesSrc, /trace_mark_issue/);
  assert.match(tracesSrc, /trace_unmark_issue/);
  assert.match(tracesSrc, /取消标记/);

  const pageSrc = readFileSync(new URL("../src/pages/VoicePage.jsx", import.meta.url), "utf8");
  assert.doesNotMatch(pageSrc, /<AiBenchAssistantCard/);
  assert.doesNotMatch(pageSrc, /voice-ai-bench-moved/);

  const aiCenterSrc = readFileSync(new URL("../src/pages/AiCenterPage.jsx", import.meta.url), "utf8");
  assert.match(aiCenterSrc, /<AiBenchAssistantCard/);
  assert.match(aiCenterSrc, /id="ai-testing"/);
});

test("VD2/VD5 录制测试语料：状态切换、16k 重采样、时长/电平/削顶校验、权限指引与删除前确认", async () => {
  const { readFileSync } = await import("node:fs");
  const {
    BENCH_RECORDINGS_CLEAR_ALL_CONFIRM_TEXT,
    BENCH_RECORDINGS_DELETE_ITEM_CONFIRM_TEXT,
    BENCH_RECORDING_STALE_TEXT,
    analyzeRecordingQuality,
    benchRecordingGuideState,
    findNextUnrecordedIndex,
    formatCorpusExpectBadges,
    formatCorpusPromptSegments,
    liveMicLevelView,
    micPermissionErrorHint,
    normalizeCorpusCompareText,
    resampleFloatTo16k,
    validateSpeakerLabel,
  } = await import("../src/voiceState.js");

  // 1. 说话人标签校验（拒绝空值与路径穿越）
  assert.equal(validateSpeakerLabel("我").ok, true);
  assert.equal(validateSpeakerLabel("家人 A").ok, true);
  assert.equal(validateSpeakerLabel("").ok, false);
  assert.equal(validateSpeakerLabel("../escape").ok, false);
  assert.equal(validateSpeakerLabel("a/b").ok, false);

  // 2. 48 kHz -> 16 kHz 重采样长度准确
  const src48k = new Float32Array(48_000).fill(0.25);
  const dst16k = resampleFloatTo16k(src48k, 48_000, 16_000);
  assert.equal(dst16k.length, 16_000);

  // 3. 时长（0.5–15 秒）、电平过低与削顶校验
  const makeTone = (ms, amp) => {
    const n = Math.round((16_000 * ms) / 1000);
    const out = new Float32Array(n);
    for (let i = 0; i < n; i += 1) out[i] = Math.sin((2 * Math.PI * 440 * i) / 16_000) * amp;
    return out;
  };
  assert.equal(analyzeRecordingQuality(makeTone(300, 0.35), 16_000).ok, false, "<0.5s 拒绝");
  assert.equal(analyzeRecordingQuality(makeTone(16_000, 0.35), 16_000).ok, false, ">15s 拒绝");
  assert.equal(analyzeRecordingQuality(makeTone(1500, 0.002), 16_000).ok, false, "音量过低拒绝");
  assert.equal(analyzeRecordingQuality(new Float32Array(16_000).fill(1.0), 16_000).ok, false, "削顶拒绝");
  const good = analyzeRecordingQuality(makeTone(1800, 0.35), 16_000);
  assert.equal(good.ok, true, "正常 1.8s 语音通过校验");
  assert.ok(good.peakLevel >= 30 && good.peakLevel <= 40);

  // 4. 句中停顿说明渲染
  const segs = formatCorpusPromptSegments({
    text: "前半句，后半句",
    segments: [
      { text: "前半句", pause_ms_after: 700 },
      { text: "后半句", pause_ms_after: 0 },
    ],
  });
  assert.equal(segs.some((s) => s.type === "pause" && s.label.includes("0.7 秒")), true);

  // 5. 录制引导状态切换（进度、开始/停止/重录/试听/保存/下一句按钮门控）
  const corpus = [
    { id: "c1", label: "句1", text: "第一句" },
    { id: "c2", label: "句2", text: "第二句" },
  ];
  const idleGuide = benchRecordingGuideState({ corpusItems: corpus, recordings: [], speaker: "我", currentIndex: 0 });
  assert.equal(idleGuide.progressText, "已录 0 / 2");
  assert.equal(idleGuide.canStart, true);
  assert.equal(idleGuide.canStop, false);
  assert.equal(idleGuide.canSave, false);
  assert.equal(idleGuide.canNext, true);

  const recordingGuide = benchRecordingGuideState({
    corpusItems: corpus,
    recordings: [],
    speaker: "我",
    currentIndex: 0,
    recording: true,
  });
  assert.equal(recordingGuide.canStart, false);
  assert.equal(recordingGuide.canStop, true);
  assert.equal(recordingGuide.canSave, false);

  const badDraftGuide = benchRecordingGuideState({
    corpusItems: corpus,
    recordings: [],
    speaker: "我",
    currentIndex: 0,
    draft: { wavDataUrl: "data:audio/wav;base64,AA==", quality: { ok: false, error: "音量过低" } },
  });
  assert.equal(badDraftGuide.canSave, false, "质量校验未通过不得允许保存");
  assert.equal(badDraftGuide.canRetry, true);

  const okDraftGuide = benchRecordingGuideState({
    corpusItems: corpus,
    recordings: [{ speaker: "我", corpus_id: "c1", text: "第一句。", duration_ms: 1200, peak_level: 40 }],
    speaker: "我",
    currentIndex: 0,
    draft: { wavDataUrl: "data:audio/wav;base64,AA==", quality: good },
  });
  assert.equal(okDraftGuide.progressText, "已录 1 / 2");
  assert.equal(okDraftGuide.canSave, true);
  assert.equal(okDraftGuide.canPreview, true);

  // 5a. n148/n150 语料句子更新与跨端统一规范化（全角 ASCII 转半角 + 小写 + Unicode 字母数字，不用 NFKC）
  assert.equal(normalizeCorpusCompareText("把你的音量调到五十！"), normalizeCorpusCompareText("把你的音量调到五十"));
  for (const [input, expected] of [
    ["３ＭＭ　椴木，ＧＣｏｄｅ！", "3mm椴木gcode"],
    ["把你的音量调到五十。", "把你的音量调到五十"],
    ["3㎜", "3"],
    ["10²", "10²"],
    ["①", "①"],
    ["Ⅲ", "ⅲ"],
    ["İ", "i"],
    ["Hello—World 50%", "helloworld50"],
    ["你好，小智！", "你好小智"],
  ]) {
    assert.equal(
      normalizeCorpusCompareText(input),
      expected,
      `前端 normalizeCorpusCompareText(${JSON.stringify(input)}) 必须与后端/脚本黄金用例一致`,
    );
  }
  const staleStandardGuide = benchRecordingGuideState({
    corpusItems: corpus,
    recordings: [
      { speaker: "我", corpus_id: "c1", text: "第一句", duration_ms: 1200, peak_level: 40 },
      { speaker: "我", corpus_id: "c2", text: "旧版第二句", duration_ms: 1100, peak_level: 38 },
    ],
    speaker: "我",
    currentIndex: 1,
  });
  assert.equal(staleStandardGuide.recordedCount, 1);
  assert.equal(staleStandardGuide.staleCount, 1);
  assert.equal(staleStandardGuide.complete, false);
  assert.equal(staleStandardGuide.progressText, "已录 1 / 2");
  assert.equal(staleStandardGuide.recordedMap.has("c2"), false, "过期句在导航里按未录处理");
  assert.equal(staleStandardGuide.staleMap.has("c2"), true);
  assert.equal(staleStandardGuide.currentSaved, null);
  assert.equal(staleStandardGuide.currentStale?.stale, true);
  assert.equal(staleStandardGuide.currentStale?.stale_reason, BENCH_RECORDING_STALE_TEXT);
  assert.equal(staleStandardGuide.canRetry, true);
  assert.equal(staleStandardGuide.canPreview, true);
  assert.equal(
    benchRecordingGuideState({
      corpusItems: corpus,
      recordings: [
        { speaker: "我", corpus_id: "c1", text: "第一句", duration_ms: 1200, peak_level: 40 },
        { speaker: "我", corpus_id: "c2", text: "旧版第二句", duration_ms: 1100, peak_level: 38 },
      ],
      speaker: "我",
      currentIndex: 0,
    }).nextUnrecordedIndex,
    1,
    "保存当前句后应自动跳向过期未重录句",
  );

  // 5b. n146 唤醒词条目独立标注、动态匹配当前唤醒词文本，不计入 13 句标准语料进度
  const corpusWithWake = [
    { id: "wake_word", purpose: "wake", label: "唤醒词（自动唤醒用）", text: "你好大白" },
    ...corpus,
  ];
  const wakeOnlyGuide = benchRecordingGuideState({
    corpusItems: corpusWithWake,
    recordings: [{ speaker: "我", corpus_id: "wake_word", text: "你好大白", duration_ms: 900, peak_level: 35 }],
    speaker: "我",
    currentIndex: 0,
  });
  assert.equal(wakeOnlyGuide.totalCount, 2, "唤醒词条目不计入标准语料总数");
  assert.equal(wakeOnlyGuide.itemCount, 3);
  assert.equal(wakeOnlyGuide.recordedCount, 0, "只录唤醒词时标准语料已录数仍为 0");
  assert.equal(wakeOnlyGuide.progressText, "已录 0 / 2");
  assert.equal(wakeOnlyGuide.hasWakeItem, true);
  assert.equal(wakeOnlyGuide.wakeRecorded, true);
  assert.equal(wakeOnlyGuide.isCurrentWakeWord, true);
  assert.equal(
    wakeOnlyGuide.expectBadges.some((b) => b.key === "wake" && b.text.includes("不计入 13 句标准语料")),
    true,
  );
  const staleWakeGuide = benchRecordingGuideState({
    corpusItems: corpusWithWake,
    recordings: [{ speaker: "我", corpus_id: "wake_word", text: "你好小智", duration_ms: 900, peak_level: 35 }],
    speaker: "我",
    currentIndex: 0,
  });
  assert.equal(staleWakeGuide.wakeRecorded, false, "唤醒词变更后旧文本录音不再视为已录");
  assert.equal(staleWakeGuide.wakeStale, true, "唤醒词变更后旧文本录音应标为过期需重录");

  // 6. 权限拒绝提示覆盖 macOS / Windows / Linux
  const deniedErr = Object.assign(new Error("Permission denied"), { name: "NotAllowedError" });
  assert.match(micPermissionErrorHint(deniedErr, "MacIntel"), /隐私与安全性 › 麦克风/);
  assert.match(micPermissionErrorHint(deniedErr, "Win32"), /隐私和安全性 › 麦克风/);
  assert.match(micPermissionErrorHint(deniedErr, "Linux x86_64"), /允许 MOSS 访问麦克风/);

  // 7. 删除前确认守卫
  assert.match(BENCH_RECORDINGS_DELETE_ITEM_CONFIRM_TEXT, /删除/);
  assert.match(BENCH_RECORDINGS_CLEAR_ALL_CONFIRM_TEXT, /删除全部/);
  const recSrc = readFileSync(
    new URL("../src/components/voice-builtin/BenchRecordingsSection.jsx", import.meta.url),
    "utf8",
  );
  assert.match(recSrc, /showConfirm\(\s*BENCH_RECORDINGS_CLEAR_ALL_CONFIRM_TEXT/);
  assert.match(recSrc, /showConfirm\(\s*BENCH_RECORDINGS_DELETE_ITEM_CONFIRM_TEXT/);
  assert.match(recSrc, /voiceApi\.benchRecordingsManage\(/);
  assert.match(recSrc, /不用于声纹/);
  assert.match(recSrc, /13 句标准语料 \+ 1 条唤醒词（给测试自动唤醒用，不计入 13 句覆盖率）/);
  assert.match(recSrc, /网上能找到就不用你录；唤醒词找不到时请录一次，长期复用/);
  assert.match(recSrc, /句子更新后旧录音会标“请重录”/);
  assert.doesNotMatch(recSrc, /默认不录也可用|无需你开口说话/);
  assert.match(recSrc, /const visible = Boolean\(active && surfaceVisible\);/);
  assert.match(recSrc, /if\s*\(!visible\)/);
  assert.match(recSrc, /stopPreviewAudio/);
  assert.match(recSrc, /BENCH_RECORDING_STALE_TEXT/);
  assert.match(recSrc, /is-unrecorded is-stale/);
  assert.match(recSrc, /id="voice-bench-rec-stale-badge"/);
  assert.match(recSrc, /id="voice-bench-rec-stale-hint"/);
  assert.match(recSrc, /id="voice-bench-recordings-stale-count"/);

  // 8. 预期考核点胶囊、自动跳下一未录句、实时麦克风电平视图与识别语料来源/错字对比视图
  const badges = formatCorpusExpectBadges({
    id: "homophone_basswood",
    key_terms: ["椴木", "切割", "功率"],
    expect_route: "fast_read",
    expect_tool: "laser_workflow_tool",
    expect_simulation_gate: true,
    require_idle_laser: true,
  });
  assert.equal(badges.some((b) => b.key === "terms" && b.text.includes("椴木 · 切割 · 功率")), true);
  assert.equal(badges.some((b) => b.key === "route" && b.text.includes("状态快查")), true);
  assert.equal(badges.some((b) => b.key === "tool" && b.text.includes("雕刻任务 / 生成预览")), true);
  assert.equal(badges.some((b) => b.key === "gate" && b.text.includes("安全门禁")), true);
  assert.equal(badges.some((b) => b.key === "idle" && b.text.includes("仅激光空闲时运行")), true);

  const items3 = [{ id: "c1" }, { id: "c2" }, { id: "c3" }];
  assert.equal(findNextUnrecordedIndex(items3, new Map([["c1", true]]), 0), 1, "从第 1 句跳到未录的第 2 句");
  assert.equal(findNextUnrecordedIndex(items3, new Map([["c2", true]]), 0), 2, "跳过已录的第 2 句直达第 3 句");
  assert.equal(findNextUnrecordedIndex(items3, new Map([["c2", true], ["c3", true]]), 1), 0, "末尾已录时回绕到开头未录句");

  assert.equal(liveMicLevelView(1).tone, "low");
  assert.equal(liveMicLevelView(42).tone, "ok");
  assert.equal(liveMicLevelView(92).tone, "high");
});

test("n166 云端大模型预设同步与小智测速报告首字参考小字（在表里显示、不在表里不显示）", async () => {
  const {
    ALIBABA_TOKEN_PLAN_MODELS,
    ARK_PLAN_MODELS,
    ARK_PRESET_MODELS,
    DASHSCOPE_DEFAULTS,
    DOUBAO_DEFAULTS,
    QWEN_MAAS_PRESET_MODELS,
    XIAOZHI_LLM_FIRST_TOKEN_SECONDS,
    classifyModelSections,
    emptyForm,
    llmBenchmarkHintFor,
    presetModelOptionsFor,
  } = await import("../src/voiceState.js");

  // 1. 阿里百炼与火山方舟预设包含测速报告对应模型，原有预设与默认模型不变；未建预设的服务商不新增
  for (const id of ["qwen3-8b", "qwen3.6-flash", "qwen-flash-2025-07-28"]) {
    assert.ok(QWEN_MAAS_PRESET_MODELS.includes(id), `QWEN_MAAS_PRESET_MODELS 应包含 ${id}`);
    assert.ok(ALIBABA_TOKEN_PLAN_MODELS.includes(id), `ALIBABA_TOKEN_PLAN_MODELS 应包含 ${id}`);
  }
  assert.ok(ARK_PRESET_MODELS.includes("doubao-seed-2-0-mini-260215"));
  assert.ok(ARK_PLAN_MODELS.includes("doubao-seed-2-0-mini-260215"));
  assert.ok(ARK_PLAN_MODELS.includes("doubao-seed-2.0-mini"));
  assert.ok(ARK_PLAN_MODELS.includes("deepseek-v4-flash"));

  assert.deepEqual(
    presetModelOptionsFor("llm", "https://dashscope.aliyuncs.com/compatible-mode/v1").map((m) => m.id),
    QWEN_MAAS_PRESET_MODELS,
  );
  assert.deepEqual(
    presetModelOptionsFor("llm", "https://ark.cn-beijing.volces.com/api/v3").map((m) => m.id),
    ARK_PRESET_MODELS,
  );
  for (const otherUrl of [
    "https://api.moonshot.cn/v1",
    "https://api.deepseek.com/v1",
    "https://open.bigmodel.cn/api/paas/v4",
  ]) {
    assert.deepEqual(presetModelOptionsFor("llm", otherUrl), [], `${otherUrl} 不新增服务商预设`);
  }
  assert.equal(emptyForm("llm").model, "", "大模型默认表单仍为空");
  assert.equal(DASHSCOPE_DEFAULTS.tts.model, "qwen-audio-3.1-tts-flash");
  assert.equal(DOUBAO_DEFAULTS.asr.model, "volc.bigasr.sauc.duration");
  assert.equal(DOUBAO_DEFAULTS.tts.model, "seed-tts-2.0");

  // 2. 测速表常量与文案格式校验（在表里显示，不在表里返回空串）
  assert.deepEqual(Object.keys(XIAOZHI_LLM_FIRST_TOKEN_SECONDS), [
    "qwen3-8b",
    "qwen3.6-flash",
    "qwen-flash-2025-07-28",
    "doubao-seed-2-0-mini-260215",
    "kimi-k2",
    "deepseek-v4-flash",
    "glm-4-flash",
  ]);
  for (const id of Object.keys(XIAOZHI_LLM_FIRST_TOKEN_SECONDS)) {
    assert.deepEqual(classifyModelSections(id), ["llm"], `${id} 应归入大模型分区`);
  }
  assert.equal(
    llmBenchmarkHintFor("qwen-flash-2025-07-28"),
    "参考：小智测速报告首字约 0.67 秒（广州联通 · 长提示词 · 非本机）",
  );
  assert.equal(
    llmBenchmarkHintFor("qwen3-8b"),
    "参考：小智测速报告首字约 0.59 秒（广州联通 · 长提示词 · 非本机）",
  );
  assert.equal(
    llmBenchmarkHintFor("qwen3.6-flash"),
    "参考：小智测速报告首字约 0.60 秒（广州联通 · 长提示词 · 非本机）",
  );
  assert.equal(
    llmBenchmarkHintFor("doubao-seed-2-0-mini-260215"),
    "参考：小智测速报告首字约 0.70 秒（广州联通 · 长提示词 · 非本机）",
  );
  assert.equal(
    llmBenchmarkHintFor("kimi-k2"),
    "参考：小智测速报告首字约 0.77 秒（广州联通 · 长提示词 · 非本机）",
  );
  assert.equal(
    llmBenchmarkHintFor("deepseek-v4-flash"),
    "参考：小智测速报告首字约 0.90 秒（广州联通 · 长提示词 · 非本机）",
  );
  assert.equal(
    llmBenchmarkHintFor("glm-4-flash"),
    "参考：小智测速报告首字约 1.11 秒（广州联通 · 长提示词 · 非本机）",
  );
  assert.equal(
    llmBenchmarkHintFor("  Qwen-Flash-2025-07-28 "),
    "参考：小智测速报告首字约 0.67 秒（广州联通 · 长提示词 · 非本机）",
  );
  for (const unlisted of ["", "qwen-plus", "gpt-4o", "deepseek-chat", "toString", "constructor"]) {
    assert.equal(llmBenchmarkHintFor(unlisted), "", `不在表内的 ${unlisted} 不显示参考小字`);
  }

  // 3. BuiltinModelGroup 组件渲染：云端大模型选中表内型号在下拉框下方显示灰色小字，不在表内或非大模型分区不显示
  const [server, { default: React }, { renderToStaticMarkup }] = await Promise.all([
    getViteSsrServer(),
    import("react"),
    import("react-dom/server"),
  ]);
  const prevWindow = globalThis.window;
  globalThis.window = {
    location: { origin: "http://127.0.0.1:18888" },
    addEventListener() {},
    removeEventListener() {},
  };
  try {
    const { BuiltinModelGroup } = await server.ssrLoadModule(
      "/src/components/voice-builtin/BuiltinModelGroup.jsx",
    );
    const makeStatus = (llmModel) => ({
      running: false,
      mode: "chat",
      models: {
        llm: {
          configured: true,
          kind: "openai",
          url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
          model: llmModel,
          key_set: true,
        },
        asr: {
          configured: true,
          kind: "openai",
          url: "https://example.invalid/v1/audio/transcriptions",
          model: "qwen3-8b",
          key_set: true,
        },
      },
      local: { settings: { vad: false, asr: false, tts: false }, models: [] },
    });

    const hitHtml = renderToStaticMarkup(
      React.createElement(BuiltinModelGroup, {
        section: "llm",
        builtin: { status: makeStatus("qwen-flash-2025-07-28"), busy: false, setBusy() {}, setStatus() {} },
      }),
    );
    assert.match(
      hitHtml,
      /<small class="voice-muted" id="voice-builtin-model-bench-hint-llm">参考：小智测速报告首字约 0\.67 秒（广州联通 · 长提示词 · 非本机）<\/small>/,
    );

    const missHtml = renderToStaticMarkup(
      React.createElement(BuiltinModelGroup, {
        section: "llm",
        builtin: { status: makeStatus("qwen-plus"), busy: false, setBusy() {}, setStatus() {} },
      }),
    );
    assert.doesNotMatch(missHtml, /voice-builtin-model-bench-hint-llm|小智测速报告/);

    const asrHtml = renderToStaticMarkup(
      React.createElement(BuiltinModelGroup, {
        section: "asr",
        builtin: { status: makeStatus("qwen-flash-2025-07-28"), busy: false, setBusy() {}, setStatus() {} },
      }),
    );
    assert.doesNotMatch(asrHtml, /model-bench-hint|小智测速报告/);
  } finally {
    globalThis.window = prevWindow;
  }
});

test("n167 微软 Edge 免费合成：服务商选项文案、免密钥表单校验、隐藏密钥框与音色下拉渲染", async () => {
  const {
    EDGE_DEFAULTS,
    EDGE_VOICE_PRESETS,
    applyDefaultTtsVoice,
    builtinModelForm,
    builtinModelSummary,
    emptyForm,
    finalUrl,
    formDirty,
    isEdge,
    isSectionBlank,
    sectionFingerprint,
    sectionInputError,
    sectionPayload,
    switchKind,
    ttsVoiceOptionsFor,
  } = await import("../src/voiceState.js");

  // 1. 常用中文音色列表与切换默认音色、免密钥表单校验、保存前后指纹一致
  assert.ok(EDGE_VOICE_PRESETS.length >= 4 && EDGE_VOICE_PRESETS.length <= 6);
  for (const required of [
    "zh-CN-XiaoxiaoNeural",
    "zh-CN-YunxiNeural",
    "zh-CN-XiaoyiNeural",
    "zh-CN-YunjianNeural",
  ]) {
    assert.ok(EDGE_VOICE_PRESETS.some((v) => v.id === required), `应内置 ${required}`);
  }

  const switched = applyDefaultTtsVoice(
    switchKind("tts", { ...emptyForm("tts"), url: "https://old.test/v1", api_key: "sk-old", voice: "alloy" }, "edge"),
  );
  assert.equal(isEdge(switched), true);
  assert.equal(switched.url, "");
  assert.equal(switched.api_key, "");
  assert.equal(switched.voice, "zh-CN-XiaoxiaoNeural");
  assert.equal(isSectionBlank(switched), false);
  assert.equal(sectionInputError("tts", switched), "");
  assert.equal(sectionInputError("tts", { ...switched, speed: "2.5" }), "微软 Edge 语速须在 0.5 ~ 2.0 之间");
  assert.equal(sectionInputError("asr", switched), "微软 Edge 免费接口仅用于语音合成");
  assert.deepEqual(ttsVoiceOptionsFor(switched), EDGE_VOICE_PRESETS);

  const payload = sectionPayload("tts", switched);
  assert.deepEqual(payload, {
    kind: "edge",
    url: "",
    api_key: "",
    model: EDGE_DEFAULTS.tts.model,
    voice: "zh-CN-XiaoxiaoNeural",
    speed: 1,
  });
  assert.equal(finalUrl("tts", payload.url, payload.kind), EDGE_DEFAULTS.tts.url);

  const savedEntry = {
    configured: true,
    kind: "edge",
    url: EDGE_DEFAULTS.tts.url,
    model: EDGE_DEFAULTS.tts.model,
    voice: "zh-CN-YunxiNeural",
    speed: 1.15,
    key_set: false,
  };
  const restored = builtinModelForm("tts", savedEntry);
  assert.equal(formDirty(restored, restored), false, "保存后回填不误判脏状态");
  assert.equal(formDirty(restored, { ...restored, voice: "zh-CN-XiaoxiaoNeural" }), true, "切换音色后正确识别脏状态");
  assert.equal(
    sectionFingerprint("tts", restored),
    sectionFingerprint("tts", { ...restored, url: EDGE_DEFAULTS.tts.url }),
  );
  assert.equal(builtinModelSummary("tts", savedEntry, false), "已配置 · 微软 Edge（免费） · zh-CN-YunxiNeural");

  // 切回 OpenAI 兼容时自动换回 OpenAI 默认音色
  const backToOpenai = applyDefaultTtsVoice(switchKind("tts", restored, "openai"));
  assert.equal(isEdge(backToOpenai), false);
  assert.equal(backToOpenai.voice, "alloy");

  // 2. BuiltinModelGroup 渲染：显示“微软 Edge（免费 · 非官方接口，可能随时失效）”，选中后隐藏密钥框/地址框/模型框，只显示音色下拉与语速
  const [server, { default: React }, { renderToStaticMarkup }] = await Promise.all([
    getViteSsrServer(),
    import("react"),
    import("react-dom/server"),
  ]);
  const prevWindow = globalThis.window;
  globalThis.window = {
    location: { origin: "http://127.0.0.1:18888" },
    addEventListener() {},
    removeEventListener() {},
  };
  try {
    const { BuiltinModelGroup } = await server.ssrLoadModule(
      "/src/components/voice-builtin/BuiltinModelGroup.jsx",
    );
    const edgeStatus = {
      running: false,
      mode: "chat",
      models: { tts: savedEntry },
      local: { settings: { vad: false, asr: false, tts: false }, models: [] },
    };
    const html = renderToStaticMarkup(
      React.createElement(BuiltinModelGroup, {
        section: "tts",
        builtin: { status: edgeStatus, busy: false, setBusy() {}, setStatus() {} },
      }),
    );
    assert.match(
      html,
      /<option value="edge"[^>]*>微软 Edge（免费 · 非官方接口，可能随时失效）<\/option>/,
    );
    assert.doesNotMatch(html, /voice-builtin-model-key-tts|type="password"/, "选中 Edge 后隐藏密钥输入框");
    assert.doesNotMatch(html, /voice-builtin-model-url-tts/, "选中 Edge 后隐藏地址输入框");
    assert.doesNotMatch(html, /voice-builtin-model-name-tts/, "选中 Edge 后隐藏模型输入框");
    assert.match(
      html,
      /<select class="text-input" id="voice-builtin-model-voice-tts">/,
      "选中 Edge 后显示音色下拉框",
    );
    assert.match(
      html,
      /<option value="zh-CN-YunxiNeural" selected="">/,
      "音色下拉框正确选中当前音色",
    );
    for (const voiceId of [
      "zh-CN-XiaoxiaoNeural",
      "zh-CN-YunxiNeural",
      "zh-CN-XiaoyiNeural",
      "zh-CN-YunjianNeural",
    ]) {
      assert.match(html, new RegExp(`value="${voiceId}"`), `音色下拉包含 ${voiceId}`);
    }
  } finally {
    globalThis.window = prevWindow;
  }
});

test("n168 本地流式 Paraformer 识别：本地模型分组、混搭来源选择与热词门禁对齐", async () => {
  const { builtinSectionSourceView, isAsrHotwordsSupported } = await import("../src/voiceState.js");
  const models = [
    { id: "sense_voice", kind: "asr", engine: "sense_voice", label: "SenseVoice 2024", installed: false, streaming: true },
    { id: "x_asr_streaming", kind: "asr", engine: "streaming_transducer", label: "X-ASR 流式识别", installed: false, streaming: true },
    {
      id: "paraformer_streaming",
      kind: "asr",
      engine: "streaming_paraformer",
      label: "Paraformer 流式识别（中英双语）",
      note: "小智官方免费配置同款思路：阿里 Paraformer 中英双语流式识别，边说边出字。",
      size: 237_202_501,
      installed: true,
      streaming: true,
    },
  ];
  const groups = localModelGroups(models);
  const asrGroup = groups.find((g) => g.kind === "asr");
  assert.deepEqual(
    asrGroup.models.map((m) => m.id),
    ["sense_voice", "x_asr_streaming", "paraformer_streaming"],
  );
  const form = localSettingsForm({ asr: true, asr_model: "sense_voice" });
  const selected = selectLocalModel(form, models, "asr", "paraformer_streaming");
  assert.equal(selected.asr_model, "paraformer_streaming");
  assert.equal(
    isAsrHotwordsSupported({ asr: true, asr_model: "paraformer_streaming" }, null),
    false,
    "Paraformer 使用 greedy_search，不消费自定义热词",
  );
  const sourceView = builtinSectionSourceView("asr", {
    local: { settings: { asr: true, asr_model: "paraformer_streaming" }, models },
  });
  assert.equal(sourceView.selectValue, "local:paraformer_streaming");
  assert.equal(sourceView.localReady, true);
  assert.equal(sourceView.activeText, "本地（Paraformer 流式识别（中英双语））");
});

test("n169 本地 MeloTTS 中英合成：出现在本地合成列表、按单音色可调语速且不改方案卡片", async () => {
  const { builtinSectionSourceView, localTtsSpeedFixed, selectedVoices, VOICE_SCHEME_CARDS } =
    await import("../src/voiceState.js");
  const models = [
    { id: "kokoro", kind: "tts", engine: "kokoro", label: "Kokoro 合成 v1.0", installed: false, voices: { default: 50, max: 53, hint: "" } },
    {
      id: "melo_tts_zh_en",
      kind: "tts",
      engine: "vits",
      label: "MeloTTS 中英合成（单女声）",
      note: "中英混着说更自然，适合念英文单词和型号。",
      size: 167_006_755,
      voices: null,
      speed_adjustable: true,
      installed: true,
    },
  ];
  const groups = localModelGroups(models);
  const ttsGroup = groups.find((g) => g.kind === "tts");
  assert.deepEqual(
    ttsGroup.models.map((m) => m.id),
    ["kokoro", "melo_tts_zh_en"],
  );
  const form = localSettingsForm({ tts: true, tts_model: "kokoro", tts_speaker: 50, tts_speed: 1 });
  const selected = selectLocalModel(form, models, "tts", "melo_tts_zh_en");
  assert.equal(selected.tts_model, "melo_tts_zh_en");
  assert.equal(selectedVoices(selected, models), null, "单音色模型不展示多音色输入");
  assert.equal(localTtsSpeedFixed(models[1]), false, "MeloTTS 支持语速调节");
  const sourceView = builtinSectionSourceView("tts", {
    local: { settings: { tts: true, tts_model: "melo_tts_zh_en" }, models },
  });
  assert.equal(sourceView.selectValue, "local:melo_tts_zh_en");
  assert.equal(sourceView.localReady, true);
  assert.equal(sourceView.activeText, "本地（MeloTTS 中英合成（单女声））");
  for (const card of VOICE_SCHEME_CARDS) {
    assert.notEqual(card.tts, "melo_tts_zh_en", "方案卡片保持不变");
  }
});

test("n185 本地模型附加插件区只剩命令词抗噪，不再出现前端降噪、语义判停与更多附加插件折叠框", async () => {
  const [{ default: React }, { renderToStaticMarkup }, server] = await Promise.all([
    import("react"),
    import("react-dom/server"),
    getViteSsrServer(),
  ]);
  const prevWindow = globalThis.window;
  globalThis.window = globalThis.window || { localStorage: { getItem: () => null, setItem() {} } };
  try {
    const { LocalModelsGroup } = await server.ssrLoadModule("/src/components/voice-builtin/LocalModelsGroup.jsx");
    const html = renderToStaticMarkup(
      React.createElement(LocalModelsGroup, {
        builtin: {
          busy: "",
          setBusy() {},
          setStatus() {},
          status: {
            running: false,
            mode: "chat",
            models: {},
            local: {
              settings: { vad: true, vad_model: "silero_vad_v6", kws: false },
              models: [
                { id: "silero_vad_v6", kind: "vad", label: "Silero VAD v6.2", size: 2_300_000, installed: true },
                { id: "kws_zipformer_zh", kind: "kws", label: "命令词抗噪", size: 4_000_000, installed: false },
              ],
            },
          },
        },
      }),
    );
    assert.match(html, /id="voice-local-vad-addons"/, "渲染判停附加插件区域");
    assert.match(html, /id="voice-local-kws-toggle"/, "直接显示命令词抗噪开关");
    assert.doesNotMatch(html, /前端降噪|语义判停|voice-local-vad-more|voice-local-turn-toggle/, "附加插件区只剩命令词抗噪，无前端降噪、语义判停或多余折叠框");
  } finally {
    globalThis.window = prevWindow;
  }
});

test("n189 五模块云端多供应商：厂商预设、自动命名、顶部下拉逐项直选、同源复用与改备注免重测", async () => {
  const {
    CLOUD_VENDOR_PRESETS,
    builtinJevForm,
    builtinJevSavePayload,
    builtinJevSummary,
    builtinModelForm,
    builtinModelSummary,
    builtinSectionSourceView,
    builtinSourceSwitchPatch,
    canSaveSection,
    findPeerCloudSource,
    formatCloudProfileLabel,
    inferVendorShortName,
    recommendationState,
    sectionFingerprint,
    visionSource,
    visionSourcePatch,
  } = await import("../src/voiceState.js");

  for (const key of ["llm", "asr", "tts", "vision", "jev"]) {
    assert.ok(Array.isArray(CLOUD_VENDOR_PRESETS[key]) && CLOUD_VENDOR_PRESETS[key].length >= 3, `${key} 应有常用预设`);
  }
  assert.equal(inferVendorShortName("openai", "https://api.deepseek.com/v1"), "DeepSeek");
  assert.equal(inferVendorShortName("openai", "https://dashscope.aliyuncs.com/compatible-mode/v1"), "阿里百炼");
  assert.equal(inferVendorShortName("openai", "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1"), "百炼套餐");
  assert.equal(inferVendorShortName("doubao", "wss://openspeech.bytedance.com/api/v3/tts/bidirection"), "豆包流式");
  assert.equal(inferVendorShortName("edge", ""), "微软 Edge");
  assert.equal(
    formatCloudProfileLabel({ id: "p1", name: "", kind: "openai", url: "https://api.deepseek.com/v1", model: "deepseek-v4.1-flash" }, "llm"),
    "DeepSeek · deepseek-v4.1-flash",
  );
  assert.equal(
    formatCloudProfileLabel({ id: "p2", name: "主力千问", kind: "openai", url: "https://dashscope.aliyuncs.com/compatible-mode/v1", model: "qwen3.6-flash" }, "llm"),
    "主力千问 · qwen3.6-flash",
  );

  const multiStatus = {
    models: {
      llm: {
        configured: true,
        active_id: "bailian",
        kind: "openai",
        url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        model: "qwen3.6-flash",
        key_set: true,
        profiles: [
          { id: "default", name: "", kind: "openai", url: "https://api.deepseek.com/v1", model: "deepseek-v4.1-flash", key_set: true },
          { id: "bailian", name: "主力千问", kind: "openai", url: "https://dashscope.aliyuncs.com/compatible-mode/v1", model: "qwen3.6-flash", key_set: true },
        ],
      },
      tts: {
        configured: true,
        active_id: "doubao",
        kind: "doubao",
        url: "wss://openspeech.bytedance.com/api/v3/tts/bidirection",
        model: "seed-tts-2.0",
        voice: "zh_female_vv_uranus_bigtts",
        speed: 1,
        key_set: true,
        profiles: [
          { id: "doubao", name: "", kind: "doubao", url: "wss://openspeech.bytedance.com/api/v3/tts/bidirection", model: "seed-tts-2.0", voice: "zh_female_vv_uranus_bigtts", speed: 1, key_set: true },
          { id: "edge-free", name: "", kind: "edge", url: "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1", model: "edge-tts", voice: "zh-CN-XiaoxiaoNeural", speed: 1, key_set: false },
        ],
      },
    },
    jev: {
      active_id: "jev-b",
      url: "https://jev-relay.example.test/api/alpha/decisions",
      model: "typesafe/jev-1.13",
      key_set: true,
      voice_enabled: true,
      feedback_enabled: false,
      profiles: [
        { id: "default", name: "主号", url: "https://openrouter.ai/api/alpha/decisions", model: "typesafe/jev-1.14", key_set: true },
        { id: "jev-b", name: "备用中转", url: "https://jev-relay.example.test/api/alpha/decisions", model: "typesafe/jev-1.13", key_set: true },
      ],
    },
    local: {
      settings: { tts: false, jev_filter_enabled: true, jev_model: "typesafe/jev-1.13" },
      models: [{ id: "kokoro", kind: "tts", label: "Kokoro v1.0", installed: true }],
    },
  };

  const llmView = builtinSectionSourceView("llm", multiStatus);
  assert.equal(llmView.selectValue, "cloud:bailian");
  assert.deepEqual(
    llmView.options.map((o) => [o.value, o.label]),
    [
      ["cloud:default", "云端 · DeepSeek · deepseek-v4.1-flash"],
      ["cloud:bailian", "云端 · 主力千问 · qwen3.6-flash"],
      ["cloud:__new__", "+ 新增云端供应商…"],
    ],
  );
  assert.equal(recommendationState("llm", llmView.selectValue, multiStatus).chosen, true);
  assert.deepEqual(builtinSourceSwitchPatch(multiStatus, "llm", "cloud:default"), { llm_active_profile: "default" });
  assert.match(builtinModelSummary("llm", multiStatus.models.llm, false), /已存 2 套/);

  const ttsView = builtinSectionSourceView("tts", multiStatus);
  assert.equal(ttsView.selectValue, "cloud:doubao");
  assert.deepEqual(
    ttsView.options.map((o) => o.value),
    ["cloud:doubao", "cloud:edge-free", "local:kokoro", "cloud:__new__"],
  );
  assert.deepEqual(builtinSourceSwitchPatch(multiStatus, "tts", "cloud:edge-free"), {
    tts: false,
    tts_active_profile: "edge-free",
  });

  const jevView = builtinSectionSourceView("jev", multiStatus);
  assert.equal(jevView.selectValue, "jev_profile:jev-b");
  assert.deepEqual(builtinSourceSwitchPatch(multiStatus, "jev", "jev_profile:default"), {
    jev_filter_enabled: true,
    jev_active_profile: "default",
  });
  assert.match(builtinJevSummary(multiStatus), /已存 2 套/);
  const jevFormDefault = builtinJevForm(multiStatus, "default");
  assert.equal(jevFormDefault.name, "主号");
  assert.equal(builtinJevSavePayload(multiStatus, { ...jevFormDefault, name: "新主号" }, jevFormDefault).profile_id, "default");

  const peerForDashscopeTts = findPeerCloudSource("tts", multiStatus, "https://dashscope.aliyuncs.com/api/v1", "dashscope", "new-tts");
  assert.equal(peerForDashscopeTts.sameOrigin?.keySet, true, "即使百炼只是大模型多条目之一也能自动复用同源按量密钥");
  const llmBase = builtinModelForm("llm", multiStatus.models.llm, "bailian");
  const renamed = { ...llmBase, name: "百炼快答" };
  assert.equal(
    canSaveSection("llm", renamed, null, llmBase, multiStatus.models.llm.profiles[1]),
    true,
    "已存密钥且只改备注名时允许直接保存免重测",
  );
  assert.equal(
    canSaveSection("llm", { ...renamed, model: "qwen3.8-max" }, null, llmBase, multiStatus.models.llm.profiles[1]),
    false,
    "改了模型名仍须先通过连接测试",
  );
  assert.notEqual(sectionFingerprint("llm", llmBase), sectionFingerprint("llm", { ...llmBase, model: "qwen3.8-max" }));

  const visionProfiles = [
    { id: "default", name: "百炼视觉", url: "https://dashscope.aliyuncs.com/compatible-mode/v1", model: "qwen3-vl-plus", key_set: true },
    { id: "ark-vl", name: "方舟视觉", url: "https://ark.cn-beijing.volces.com/api/v3", model: "doubao-seed-2-0-mini-260215", key_set: true },
  ];
  assert.equal(visionSource({ active_profile: "ark-vl" }, visionProfiles, false), "cloud:ark-vl");
  assert.equal(visionSource({ active_profile: "ark-vl" }, visionProfiles, true), "cloud:__new__");
  assert.deepEqual(visionSourcePatch("cloud:default", { active_profile: "ark-vl" }, [], visionProfiles), {
    source: "dedicated",
    use_dialog_llm: false,
    local_model: "",
    active_profile: "default",
    url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
    model: "qwen3-vl-plus",
  });

  const { dashscopeClonedVoicesKey, isOpenRouterHttpsUrl, modelsListKey } = await import("../src/voiceState.js");
  assert.equal(isOpenRouterHttpsUrl("https://openrouter.ai/api/alpha/decisions"), true);
  assert.equal(isOpenRouterHttpsUrl("https://sub.openrouter.ai/api/alpha/decisions"), false);
  assert.equal(isOpenRouterHttpsUrl("https://openrouter.ai:8443/api/alpha/decisions"), false);
  const relayNoKeyView = builtinSectionSourceView("jev", {
    ...multiStatus,
    jev: {
      ...multiStatus.jev,
      openrouter_llm_key_set: true,
      profiles: [
        { id: "default", name: "主号", url: "https://openrouter.ai/api/alpha/decisions", model: "typesafe/jev-1.14", key_set: false },
        { id: "relay", name: "未配中转", url: "https://jev-relay.example.test/api/alpha/decisions", model: "typesafe/jev-1.14", key_set: false },
      ],
    },
  });
  assert.equal(relayNoKeyView.options.find((o) => o.value === "jev_profile:default")?.installed, true, "官方 OpenRouter 可复用大模型 OpenRouter 密钥");
  assert.equal(relayNoKeyView.options.find((o) => o.value === "jev_profile:relay")?.installed, false, "非 OpenRouter 自定义中转绝不误判已配密钥");
  assert.notEqual(
    modelsListKey({ profile_id: "a", url: "https://api.deepseek.com/v1", api_key: "" }, { key_set: true, url: "https://api.deepseek.com/v1" }, false, "llm"),
    modelsListKey({ profile_id: "b", url: "https://api.deepseek.com/v1", api_key: "" }, { key_set: true, url: "https://api.deepseek.com/v1" }, false, "llm"),
    "同服务商多账号缓存键按 profile_id 隔离",
  );
  assert.notEqual(
    dashscopeClonedVoicesKey({ profile_id: "a", kind: "dashscope", url: "https://maas.qianwenaiapi.com/api/v1", api_key: "", model: "qwen-audio-3.1-tts-flash" }, { kind: "dashscope", key_set: true, url: "https://maas.qianwenaiapi.com/api/v1" }),
    dashscopeClonedVoicesKey({ profile_id: "b", kind: "dashscope", url: "https://maas.qianwenaiapi.com/api/v1", api_key: "", model: "qwen-audio-3.1-tts-flash" }, { kind: "dashscope", key_set: true, url: "https://maas.qianwenaiapi.com/api/v1" }),
    "千问克隆音色缓存键按 profile_id 隔离",
  );
});

test("n190 多供应商前端修复：Jev 跨供应商清空未存密钥、新建显式传 active_profile、满 16 隐藏新增与识别/合成需配密钥提示", async () => {
  const {
    builtinJevForm,
    builtinJevSavePayload,
    builtinSectionSourceView,
    sectionPayload,
    syncJevDraft,
  } = await import("../src/voiceState.js");

  // 1) 【安全】Jev 供应商 B 填了密钥未保存 -> 切换到供应商 C 时清空 api_key，绝不带进 C 的提交载荷；同一供应商刷新仍保留未存密钥
  const jevStatus = {
    jev: {
      active_id: "jev-b",
      url: "https://jev-b.example.test/v1/decisions",
      model: "typesafe/jev-1.14",
      key_set: true,
      voice_enabled: true,
      feedback_enabled: false,
      profiles: [
        { id: "jev-b", name: "中转 B", url: "https://jev-b.example.test/v1/decisions", model: "typesafe/jev-1.14", key_set: true },
        { id: "jev-c", name: "中转 C", url: "https://jev-c.example.test/v1/decisions", model: "typesafe/jev-1.13", key_set: true },
      ],
    },
    local: { settings: { jev_filter_enabled: true, jev_model: "typesafe/jev-1.14" }, models: [] },
  };
  const baseB = builtinJevForm(jevStatus, "jev-b");
  const dirtyFormB = { ...baseB, api_key: "fake-unsaved-key-for-b", name: "B 改名未存" };
  const refreshedSameB = syncJevDraft(baseB, { ...baseB, feedback_enabled: true }, dirtyFormB);
  assert.equal(refreshedSameB.api_key, "fake-unsaved-key-for-b", "同一供应商后台状态刷新时保留正在输入的密钥");
  assert.equal(refreshedSameB.name, "B 改名未存");

  const baseC = builtinJevForm({ ...jevStatus, jev: { ...jevStatus.jev, active_id: "jev-c" } }, "jev-c");
  const switchedToC = syncJevDraft(baseB, baseC, dirtyFormB);
  assert.equal(switchedToC.profile_id, "jev-c");
  assert.equal(switchedToC.api_key, "", "切换到不同供应商 C 时必须清空 api_key");
  assert.equal(switchedToC.name, "中转 C");
  assert.equal(switchedToC.url, "https://jev-c.example.test/v1/decisions");
  assert.equal(switchedToC.model, "typesafe/jev-1.13");
  const payloadC = builtinJevSavePayload(jevStatus, switchedToC, baseC);
  assert.equal(payloadC.api_key, "", "提交给 C 的保存载荷绝不携带 B 的未保存密钥");

  // 2) 显式给 active_profile 时原样提交（只有首个供应商会这样），编辑/改名备用供应商不带 active_profile
  const llmNewPayload = sectionPayload("llm", {
    profile_id: "llm_new",
    active_profile: "llm_new",
    name: "新建百炼",
    url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
    api_key: "fake-key",
    model: "qwen3.6-flash",
  });
  assert.equal(llmNewPayload.active_profile, "llm_new");
  const llmEditBackupPayload = sectionPayload("llm", {
    profile_id: "llm_backup",
    name: "备用百炼改名",
    url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
    api_key: "",
    model: "qwen3.6-flash",
  });
  assert.equal("active_profile" in llmEditBackupPayload, false, "编辑备用大模型供应商时不传 active_profile");

  const jevNewPayload = builtinJevSavePayload(
    jevStatus,
    { ...baseC, profile_id: "jev_new", is_creating_new: true, api_key: "fake-new" },
    baseC,
  );
  assert.equal(jevNewPayload.active_profile, "jev_new", "新建 Jev 供应商显式携带 active_profile");
  const jevEditBackupPayload = builtinJevSavePayload(
    jevStatus,
    { ...baseC, name: "中转 C 改名" },
    baseC,
  );
  assert.equal("active_profile" in jevEditBackupPayload, false, "编辑备用 Jev 供应商不携带 active_profile");

  // 3) 顶部下拉：没配密钥的识别 / 合成云端供应商显示“（需配密钥）”，免密钥 Edge 与本地回环不显示；满 16 个隐藏新增项
  const sixteenLlm = Array.from({ length: 16 }, (_, i) => ({
    id: `p${i + 1}`,
    name: `厂商${i + 1}`,
    kind: "openai",
    url: "https://api.deepseek.com/v1",
    model: "deepseek-chat",
    key_set: true,
  }));
  const sixteenJev = Array.from({ length: 16 }, (_, i) => ({
    id: `j${i + 1}`,
    name: `Jev${i + 1}`,
    url: "https://openrouter.ai/api/alpha/decisions",
    model: "typesafe/jev-1.14",
    key_set: true,
  }));
  const status16AndNoKey = {
    models: {
      llm: { configured: true, active_id: "p1", kind: "openai", url: "https://api.deepseek.com/v1", model: "deepseek-chat", key_set: true, profiles: sixteenLlm },
      asr: {
        configured: true,
        active_id: "asr-no-key",
        kind: "openai",
        url: "https://api.siliconflow.cn/v1",
        model: "FunAudioLLM/SenseVoiceSmall",
        key_set: false,
        profiles: [
          { id: "asr-no-key", name: "", kind: "openai", url: "https://api.siliconflow.cn/v1", model: "FunAudioLLM/SenseVoiceSmall", key_set: false },
          { id: "asr-local-http", name: "本机 Whisper", kind: "openai", url: "http://127.0.0.1:8080/v1", model: "whisper-1", key_set: false },
        ],
      },
      tts: {
        configured: true,
        active_id: "tts-no-key",
        kind: "doubao",
        url: "wss://openspeech.bytedance.com/api/v3/tts/bidirection",
        model: "seed-tts-2.0",
        voice: "zh_female_vv_uranus_bigtts",
        key_set: false,
        profiles: [
          { id: "tts-no-key", name: "", kind: "doubao", url: "wss://openspeech.bytedance.com/api/v3/tts/bidirection", model: "seed-tts-2.0", voice: "zh_female_vv_uranus_bigtts", key_set: false },
          { id: "tts-edge", name: "", kind: "edge", url: "", model: "edge-tts", voice: "zh-CN-XiaoxiaoNeural", key_set: false },
        ],
      },
    },
    jev: {
      active_id: "j1",
      url: "https://openrouter.ai/api/alpha/decisions",
      model: "typesafe/jev-1.14",
      key_set: true,
      voice_enabled: true,
      feedback_enabled: false,
      profiles: sixteenJev,
    },
    local: { settings: { asr: false, tts: false, jev_filter_enabled: true, jev_model: "typesafe/jev-1.14" }, models: [] },
  };

  const llm16View = builtinSectionSourceView("llm", status16AndNoKey);
  assert.equal(llm16View.options.some((o) => o.value === "cloud:__new__"), false, "满 16 个大模型供应商时顶部下拉隐藏新增入口");
  const jev16View = builtinSectionSourceView("jev", status16AndNoKey);
  assert.equal(jev16View.options.some((o) => o.value === "jev:__new__"), false, "满 16 个 Jev 供应商时顶部下拉隐藏新增入口");

  const asrView = builtinSectionSourceView("asr", status16AndNoKey);
  assert.match(asrView.options.find((o) => o.value === "cloud:asr-no-key")?.label || "", /（需配密钥）$/);
  assert.doesNotMatch(asrView.options.find((o) => o.value === "cloud:asr-local-http")?.label || "", /需配密钥/);

  const ttsView = builtinSectionSourceView("tts", status16AndNoKey);
  assert.match(ttsView.options.find((o) => o.value === "cloud:tts-no-key")?.label || "", /（需配密钥）$/);
  assert.doesNotMatch(ttsView.options.find((o) => o.value === "cloud:tts-edge")?.label || "", /需配密钥/);
});

test("n191 语音中心首屏减负：链路就绪判定与已存云端卡片默认收起（忽略历史 localStorage 展开记忆）", async () => {
  const { isVoiceLinkReady } = await import("../src/voiceState.js");

  // 1) official：接入点与小智桥同时就绪才收起
  assert.equal(isVoiceLinkReady("official", { bridge: { connected: true }, mcp_endpoint: "wss://api.example.test/mcp/***" }, null), true);
  assert.equal(isVoiceLinkReady("official", { bridge: { connected: false }, mcp_endpoint: "wss://api.example.test/mcp/***" }, null), false);
  assert.equal(isVoiceLinkReady("official", { bridge: { connected: true }, mcp_endpoint: "" }, null), false);

  // 2) builtin：运行中且识别 / 大模型 / 合成三项齐备才收起
  const readyBuiltin = {
    running: true,
    models: {
      llm: { configured: true, url: "https://api.deepseek.com/v1", model: "deepseek-chat", key_set: true },
      asr: { configured: true, url: "https://api.siliconflow.cn/v1", model: "FunAudioLLM/SenseVoiceSmall", key_set: true },
      tts: { configured: true, kind: "edge", url: "", model: "edge-tts", voice: "zh-CN-XiaoxiaoNeural", key_set: false },
    },
    local: { settings: { asr: false, tts: false }, models: [] },
  };
  assert.equal(isVoiceLinkReady("builtin", null, readyBuiltin), true);
  assert.equal(isVoiceLinkReady("builtin", null, { ...readyBuiltin, running: false }), false, "未启动内置服务时保持展开");
  assert.equal(
    isVoiceLinkReady("builtin", null, {
      ...readyBuiltin,
      models: { ...readyBuiltin.models, llm: { configured: false, url: "", model: "", key_set: false } },
    }),
    false,
    "缺任一关键模型时保持展开",
  );

  // 3) VoiceGroup persistFold={false} + actionLabel：即使 localStorage 残留 open，收起态仍默认折叠并渲染右侧操作提示
  const [{ default: React }, { renderToStaticMarkup }, server] = await Promise.all([
    import("react"),
    import("react-dom/server"),
    getViteSsrServer(),
  ]);
  const prevWindow = globalThis.window;
  globalThis.window = {
    localStorage: {
      getItem: (k) => (k === "moss_ui_fold_voice-builtin-model-llm" ? "open" : null),
      setItem() {},
    },
  };
  try {
    const { VoiceGroup } = await server.ssrLoadModule("/src/components/VoiceLayout.jsx");
    const html = renderToStaticMarkup(
      React.createElement(
        VoiceGroup,
        {
          id: "builtin-model-llm",
          title: "大模型",
          summary: "云端 · DeepSeek",
          defaultOpen: false,
          persistFold: false,
          actionLabel: "新增 / 修改",
        },
        React.createElement("div", { id: "inner-llm-form" }, "form"),
      ),
    );
    assert.match(html, /aria-expanded="false"/, "persistFold=false 忽略历史 localStorage open 记忆");
    assert.match(html, /class="voice-group-action"[^>]*>新增 \/ 修改</, "收起态标题右侧展示新增 / 修改入口提示");
    assert.match(html, /class="voice-group-body" hidden=""/, "收起态隐藏内部表单且保留草稿容器");
  } finally {
    globalThis.window = prevWindow;
  }
});

test("n194: 自建声音克隆（gpt_sovits / indextts）局域网流式地址规范化、参考原话指纹与免密下拉显示", async () => {
  const mod = await import("../src/voiceState.js");
  // 从含未保存云端草稿密钥与公网地址切入 gpt_sovits 时清空草稿密钥、重置地址，且 gpt-sovits 不误填 default 音色
  const fromCloudDraft = {
    ...mod.emptyForm("tts"),
    url: "https://api.openai.com/v1",
    api_key: "sk-test-draft",
    model: "gpt-4o-mini-tts",
    voice: "alloy",
  };
  const switched = mod.applyDefaultTtsVoice(mod.switchKind("tts", fromCloudDraft, "gpt_sovits"), "gpt-sovits");
  assert.equal(switched.kind, "gpt_sovits");
  assert.equal(switched.url, "http://127.0.0.1:9880");
  assert.equal(switched.api_key, "", "跨协议切入自建克隆必须清空未保存草稿密钥");
  assert.equal(switched.model, "gpt-sovits");
  assert.equal(switched.voice, "voices/xiaoxiao.wav", "gpt-sovits 默认自动填入随仓库预置的晓晓参考干声路径");
  assert.equal(switched.prompt_text, mod.bundledSovitsPromptFor("voices/xiaoxiao.wav"), "自动联动填入对应的参考音频原话");
  assert.equal(mod.sectionInputError("tts", switched), "");
  assert.match(
    mod.sectionInputError("tts", { ...switched, voice: "" }),
    /GPT-SoVITS 需填服务端参考 \.wav 路径.*角色包/,
  );
  assert.match(
    mod.sectionInputError("tts", { ...switched, voice: "default" }),
    /GPT-SoVITS 不支持填 default/,
  );

  // 切换到 indextts 保留已选预置干声（或从空给 default）并清空内置参考原话、联动端口 9881
  const asIndexTts = mod.applyDefaultTtsVoice({ ...switched, voice: "" }, "indextts");
  assert.equal(asIndexTts.voice, "default");
  assert.equal(asIndexTts.prompt_text, "");
  assert.equal(asIndexTts.url, "http://127.0.0.1:9881");
  assert.equal(mod.ttsVoiceOptionsFor(asIndexTts).length, 5, "IndexTTS 下拉包含 default 与 4 套随附干声");
  assert.equal(mod.ttsVoiceOptionsFor(switched).length, 4, "GPT-SoVITS 下拉列出 4 套随附配对干声");
  assert.equal(mod.canSaveSection("tts", asIndexTts, null), true, "IndexTTS 必填项合法时无需强绑联网测试即可直接预存");
  assert.equal(mod.canSaveSection("tts", { ...switched, voice: "" }, null), false, "GPT-SoVITS 清空参考音频路径后不可保存");
  assert.equal(
    mod.canSaveSection("tts", switched, null),
    true,
    "GPT-SoVITS 预置参考 .wav 路径就绪时无需服务端开机即可直接预存",
  );
  const edgeForm = mod.applyDefaultTtsVoice(mod.switchKind("tts", switched, "edge"), "edge-tts");
  assert.equal(edgeForm.voice, "zh-CN-XiaoxiaoNeural", "从自建预置路径切到 Edge 时自动换为 Edge 默认音色");
  assert.equal(mod.canSaveSection("tts", edgeForm, null), true, "免密钥 Edge 选好音色即可直接保存");
  assert.match(
    mod.sectionInputError("tts", { ...asIndexTts, voice: "" }),
    /IndexTTS 需参考音频.*--ref-audio.*default/,
  );
  const backToSovits = mod.applyDefaultTtsVoice(asIndexTts, "gpt-sovits");
  assert.equal(backToSovits.voice, "voices/xiaoxiao.wav");
  assert.equal(backToSovits.prompt_text, mod.bundledSovitsPromptFor("voices/xiaoxiao.wav"));
  assert.equal(backToSovits.url, "http://127.0.0.1:9880");

  const lanForm = {
    ...switched,
    url: "http://192.168.0.2:9880",
    voice: "voices/moss.wav",
    prompt_text: "你好，我是 MOSS。",
  };
  assert.equal(mod.sectionInputError("tts", lanForm), "");
  assert.equal(mod.finalUrl("tts", lanForm.url, lanForm.kind), "http://192.168.0.2:9880/tts");
  const fpA = mod.sectionFingerprint("tts", lanForm);
  const fpB = mod.sectionFingerprint("tts", { ...lanForm, prompt_text: "换一句参考台词" });
  assert.notEqual(fpA, fpB, "修改参考音频原话后须触发重新测试指纹");

  // 公网明文 HTTP、fc 开头域名、非 ULA IPv6 与裸 "/tts" 一律拦截；Tailscale 与 fd00::1 放行
  assert.match(
    mod.sectionInputError("tts", { ...lanForm, url: "http://public.example.com:9880" }),
    /https:\/\//,
  );
  assert.match(
    mod.sectionInputError("tts", { ...lanForm, url: "http://fcloud.example.com:9880" }),
    /https:\/\//,
  );
  assert.match(
    mod.sectionInputError("tts", { ...lanForm, url: "http://[fc::1]:9880" }),
    /https:\/\//,
  );
  assert.match(
    mod.sectionInputError("tts", { ...lanForm, url: "/tts" }),
    /http:\/\/ 或 https:\/\//,
  );
  assert.equal(
    mod.sectionInputError("tts", { ...lanForm, url: "http://100.64.0.2:9881", model: "indextts", voice: "default", prompt_text: "" }),
    "",
  );
  assert.equal(
    mod.sectionInputError("tts", { ...lanForm, url: "http://[fd12:3456::1]:9881", model: "indextts", voice: "default", prompt_text: "" }),
    "",
  );

  // 状态回填与顶部混搭栏免密识别（局域网 N 卡免密不标“需配密钥”）
  const savedStatus = {
    models: {
      tts: {
        configured: true,
        key_set: false,
        active_id: "ncard",
        kind: "gpt_sovits",
        url: "http://192.168.0.2:9880/tts",
        model: "indextts",
        voice: "default",
        prompt_text: "参考原话",
        speed: 1,
        profiles: [
          {
            id: "ncard",
            name: "N卡 IndexTTS",
            kind: "gpt_sovits",
            url: "http://192.168.0.2:9880/tts",
            model: "indextts",
            voice: "default",
            prompt_text: "参考原话",
            speed: 1,
            key_set: false,
          },
        ],
      },
    },
    local: { tts: false, models: [] },
  };
  const hydrated = mod.builtinModelForm("tts", savedStatus.models.tts, "ncard");
  assert.equal(hydrated.url, "http://192.168.0.2:9880");
  assert.equal(hydrated.prompt_text, "参考原话");
  const srcView = mod.builtinSectionSourceView("tts", savedStatus);
  const opt = srcView.options.find((o) => o.value === "cloud:ncard");
  assert.ok(opt);
  assert.equal(opt.needsKey, false, "局域网自建克隆默认免密，不应提示需配密钥");
});

test("推屏与副屏试看回执按固件能力区分设备已确认、已发送与对话中暂存", async () => {
  const { formatPreviewDeliveryNotice, formatSceneDeliveryNotice } = await import("../src/voiceState.js");

  assert.match(
    formatPreviewDeliveryNotice("confirmed", { mcpSupported: true, screenMonochrome: false }),
    /设备已确认/,
  );
  assert.match(
    formatPreviewDeliveryNotice("sent", { mcpSupported: false, screenMonochrome: true }),
    /已发送，固件无回执/,
  );
  assert.match(
    formatPreviewDeliveryNotice("queued", { mcpSupported: true, screenMonochrome: true }),
    /正在对话.*已暂存/,
  );

  assert.match(
    formatSceneDeliveryNotice("confirmed", {
      deviceTitle: "工坊小智",
      sceneTitle: "戴护目镜雕刻",
      onlinePackReady: true,
      mcpSupported: true,
    }),
    /设备已确认/,
  );
  assert.match(
    formatSceneDeliveryNotice("sent", {
      deviceTitle: "工坊小智",
      sceneTitle: "戴护目镜雕刻",
      onlinePackReady: false,
      mcpSupported: false,
    }),
    /已发送，固件无回执/,
  );
  assert.match(
    formatSceneDeliveryNotice("queued", {
      deviceTitle: "工坊小智",
      sceneTitle: "戴护目镜雕刻",
      onlinePackReady: false,
      mcpSupported: true,
    }),
    /正在对话.*已暂存/,
  );
  assert.match(
    formatPreviewDeliveryNotice(undefined, { mcpSupported: true, screenMonochrome: true }),
    /已发送，固件无回执/,
  );
  assert.match(
    formatSceneDeliveryNotice(undefined, {
      deviceTitle: "工坊小智",
      sceneTitle: "戴护目镜雕刻",
      onlinePackReady: true,
      mcpSupported: true,
    }),
    /已发送，固件无回执/,
  );
});

test("GPT-SoVITS 手改参考音频路径、切 default 或切换到 IndexTTS 自动清理旧预置路径与原话", async () => {
  const {
    CLOUD_VENDOR_PRESETS,
    GPT_SOVITS_BUNDLED_VOICES,
    applyDefaultTtsVoice,
    applyTtsVoiceChange,
    sectionPayload,
  } = await import("../src/voiceState.js");

  const preset = CLOUD_VENDOR_PRESETS.tts.find((p) => p.id === "gpt-sovits-tts");
  let form = {
    kind: "gpt_sovits",
    url: preset.url,
    api_key: "",
    model: preset.model,
    voice: preset.voice,
    prompt_text: preset.prompt_text,
    speed: "1",
  };
  assert.equal(sectionPayload("tts", form).prompt_text, GPT_SOVITS_BUNDLED_VOICES[0].promptText);

  // 从 GPT-SoVITS 切换到 IndexTTS：预置音色路径 voices/xiaoxiao.wav 自动切回 default，预置原话清空，端口切至 9881
  const switchedIdx = applyDefaultTtsVoice(form, "indextts");
  assert.equal(switchedIdx.url, "http://127.0.0.1:9881");
  assert.equal(switchedIdx.voice, "default");
  assert.equal(switchedIdx.prompt_text, "");
  assert.equal(sectionPayload("tts", switchedIdx).voice, "default");
  assert.equal(sectionPayload("tts", switchedIdx).prompt_text, undefined);

  // 已处于 IndexTTS 时选了 voices/yunxi.wav，再重选同一个 indextts 模型：必须保留 voices/yunxi.wav，绝不能重置回 default
  const yunxiPreset = GPT_SOVITS_BUNDLED_VOICES.find((v) => v.id === "voices/yunxi.wav");
  const idxWithYunxi = applyTtsVoiceChange(switchedIdx, yunxiPreset.id, yunxiPreset);
  assert.equal(idxWithYunxi.voice, "voices/yunxi.wav");
  assert.equal(idxWithYunxi.prompt_text, "");
  const reselectedIdx = applyDefaultTtsVoice(idxWithYunxi, "indextts");
  assert.equal(reselectedIdx.voice, "voices/yunxi.wav");
  assert.equal(sectionPayload("tts", reselectedIdx).voice, "voices/yunxi.wav");
  // 即使历史配置或组合框清空时 model 暂时为空串，只要已在 :9881 IndexTTS 端口下选了 voices/yunxi.wav，重选 indextts 仍保留
  assert.equal(applyDefaultTtsVoice({ ...idxWithYunxi, model: "" }, "indextts").voice, "voices/yunxi.wav");

  // 再从 IndexTTS 切回 GPT-SoVITS：恢复首个内置预置干声与对应原话
  const switchedBack = applyDefaultTtsVoice(switchedIdx, "gpt-sovits");
  assert.equal(switchedBack.url, "http://127.0.0.1:9880");
  assert.equal(switchedBack.voice, GPT_SOVITS_BUNDLED_VOICES[0].id);
  assert.equal(switchedBack.prompt_text, GPT_SOVITS_BUNDLED_VOICES[0].promptText);

  // 手填自己的 WAV 路径（含逐字编辑）：立即清掉晓晓预置台词，且切到 IndexTTS 时保留用户自定义 WAV 路径
  form = applyTtsVoiceChange(form, "m");
  form = applyTtsVoiceChange(form, "my_role/ref.wav");
  assert.equal(form.prompt_text, "");
  assert.equal(sectionPayload("tts", form).prompt_text, undefined);
  assert.equal(applyDefaultTtsVoice(form, "indextts").voice, "my_role/ref.wav");

  // 下拉切到云希预置 -> 自动带入云希台词；再点选无台词的 default -> 自动清掉云希台词
  const yunxi = GPT_SOVITS_BUNDLED_VOICES.find((v) => v.id === "voices/yunxi.wav");
  form = applyTtsVoiceChange(form, yunxi.id, yunxi);
  assert.equal(form.prompt_text, yunxi.promptText);
  form = applyTtsVoiceChange(form, "default", { id: "default" });
  assert.equal(form.prompt_text, "");

  // 用户自己手填了专属原话后，再修改参考音频路径 -> 保留用户自填内容
  form = { ...form, voice: "role_a/v1.wav", prompt_text: "这是我自己录制的角色台词。" };
  form = applyTtsVoiceChange(form, "role_a/v2.wav");
  assert.equal(form.prompt_text, "这是我自己录制的角色台词。");
  assert.equal(sectionPayload("tts", form).prompt_text, "这是我自己录制的角色台词。");

  // 即使直接将模型手改为 indextts 且表单残留内置预置台词，sectionPayload 也绝不向 indextts 发送 GPT-SoVITS 内置台词
  const staleIdxForm = {
    kind: "gpt_sovits",
    url: "http://127.0.0.1:9881",
    api_key: "",
    model: "indextts",
    voice: "voices/xiaoxiao.wav",
    prompt_text: GPT_SOVITS_BUNDLED_VOICES[0].promptText,
    speed: "1",
  };
  assert.equal(sectionPayload("tts", staleIdxForm).prompt_text, undefined);
});




test("自建流式合成地址：识别本机回环地址并取出端口", () => {
  for (const url of ["http://127.0.0.1:9881", "https://localhost/tts", "http://127.0.0.2:9880/v1", "http://[::1]:9880", "127.0.0.1:9881", "localhost", "HTTP://LocalHost:9880/"]) {
    assert.equal(isLoopbackServiceUrl(url), true, url);
  }
  for (const url of ["", "   ", "http://192.168.1.20:9880", "http://example.com:9880", "http://127.0.0.1.evil.com", "http://10.0.0.1", "ftp://127.0.0.1", "http://<device-ip>:9880", "ws://127.0.0.1:9880"]) {
    assert.equal(isLoopbackServiceUrl(url), false, url || "(空)");
  }
  assert.equal(serviceUrlPort("http://127.0.0.1:9881"), "9881");
  assert.equal(serviceUrlPort("localhost:9000/tts"), "9000");
  assert.equal(serviceUrlPort("http://127.0.0.1"), "");
  assert.equal(serviceUrlPort(""), "");
});

test("本机声音克隆：读取当前受管引擎，新旧后端都能认", () => {
  assert.equal(managedCloneActive(null), null);
  assert.equal(managedCloneActive({ local: { settings: {} } }), null);
  assert.deepEqual(managedCloneActive({ local: { settings: { managed_indextts: true }, managed_indextts_ready: true } }), { engine: "indextts", name: "IndexTTS 2.5", ready: true }, "老后端只有设置标记");
  const gpt = (engine, ready) => ({
    local: { settings: { managed_gpt_sovits: engine }, managed_clone_engine: engine, managed_gpt_sovits_ready: { gpt_sovits: ready, gpt_sovits_v5: false } },
  });
  assert.deepEqual(managedCloneActive(gpt("gpt_sovits", true)), { engine: "gpt_sovits", name: "GPT-SoVITS v2ProPlus", ready: true });
  assert.deepEqual(managedCloneActive(gpt("gpt_sovits_v5", true)), { engine: "gpt_sovits_v5", name: "GPT-SoVITS v5", ready: false }, "v5 就绪看自己的标记");
  assert.equal(managedCloneActive({ local: { settings: { managed_gpt_sovits: "gpt_sovits" } } }).engine, "gpt_sovits", "缺 managed_clone_engine 时按设置推断");
  assert.equal(managedCloneActive({ local: { settings: {}, managed_clone_engine: null } }), null);
});

test("本机声音克隆：顶部语音合成显示当前受管引擎并按就绪状态提示", () => {
  const status = (local) => ({ local: { settings: { tts: true }, models: [], ...local } });
  const ready = builtinSectionSourceView("tts", status({ settings: { tts: true, managed_gpt_sovits: "gpt_sovits" }, managed_clone_engine: "gpt_sovits", managed_gpt_sovits_ready: { gpt_sovits: true, gpt_sovits_v5: false } }));
  assert.equal(ready.source, "managed_index");
  assert.equal(ready.activeText, "本机声音克隆（GPT-SoVITS v2ProPlus）");
  assert.equal(ready.localReady, true);
  const stale = builtinSectionSourceView("tts", status({ settings: { tts: true, managed_gpt_sovits: "gpt_sovits_v5" }, managed_clone_engine: "gpt_sovits_v5", managed_gpt_sovits_ready: { gpt_sovits: true, gpt_sovits_v5: false } }));
  assert.equal(stale.activeText, "本机声音克隆（GPT-SoVITS v5 · 需重新准备）");
  assert.equal(stale.localReady, false);
  const index = builtinSectionSourceView("tts", status({ settings: { tts: true, managed_indextts: true }, managed_indextts_ready: true }));
  assert.equal(index.activeText, "本机声音克隆（IndexTTS 2.5）");
  assert.equal(builtinSectionSourceView("asr", status({ settings: { managed_gpt_sovits: "gpt_sovits" }, managed_clone_engine: "gpt_sovits" })).source !== "managed_index", true, "只影响语音合成");
});

test("本机声音克隆：GPT-SoVITS 版本信息与下载说明", () => {
  const hardware = {
    gpt_sovits_variants: [
      { engine: "gpt_sovits", backend: "cuda", download_mb: 3481, install_gb: 7.46, prepared: false, needs_prompt_text: false },
      { engine: "gpt_sovits", backend: "cpu", download_mb: 900, install_gb: 5, prepared: false, needs_prompt_text: false },
      { engine: "gpt_sovits_v5", backend: "cpu", download_mb: 5120, install_gb: 9, prepared: true, needs_prompt_text: true },
    ],
  };
  assert.equal(managedCloneVariant(hardware, "gpt_sovits", "cpu").download_mb, 900);
  assert.equal(managedCloneVariant(hardware, "gpt_sovits", "cuda").download_mb, 3481);
  assert.equal(managedCloneVariant(hardware, "gpt_sovits", "vulkan").download_mb, 3481, "后端对不上退回同引擎第一项");
  assert.equal(managedCloneVariant(hardware, "qwen", "cpu"), null);
  assert.equal(managedCloneVariant({}, "gpt_sovits", "cpu"), null);
  assert.equal(managedCloneVariantText(managedCloneVariant(hardware, "gpt_sovits", "cuda")), "首次需下载约 3.4 GB，占用磁盘约 7.5 GB");
  assert.equal(managedCloneVariantText(managedCloneVariant(hardware, "gpt_sovits", "cpu")), "首次需下载约 900 MB，占用磁盘约 5 GB");
  assert.equal(managedCloneVariantText(managedCloneVariant(hardware, "gpt_sovits_v5", "cpu")), "已下载，直接试听");
  assert.equal(managedCloneVariantText({ engine: "gpt_sovits", prepared: false }), "首次需要下载程序、依赖和模型");
  assert.equal(managedCloneVariantText(null), "");
});

test("本机声音克隆：v5 参考录音须 3～10 秒并带原话", () => {
  const hint = "v5 需要 3～10 秒录音并填写原话";
  assert.equal(gptSovitsV5ReferenceHint(null), "", "没保存录音时用内置示例");
  assert.equal(gptSovitsV5ReferenceHint({ configured: false }), "");
  assert.equal(gptSovitsV5ReferenceHint({ configured: true, duration_secs: 5, transcript: "你好" }), "");
  assert.equal(gptSovitsV5ReferenceHint({ configured: true, duration_secs: 3, transcript: "你好" }), "");
  assert.equal(gptSovitsV5ReferenceHint({ configured: true, duration_secs: 10, transcript: "你好" }), "");
  assert.equal(gptSovitsV5ReferenceHint({ configured: true, duration_secs: 5, transcript: "  " }), hint, "没原话");
  assert.equal(gptSovitsV5ReferenceHint({ configured: true, duration_secs: 2.9, transcript: "你好" }), hint, "太短");
  assert.equal(gptSovitsV5ReferenceHint({ configured: true, duration_secs: 10.1, transcript: "你好" }), hint, "太长");
  assert.equal(gptSovitsV5ReferenceHint({ configured: true, transcript: "你好" }), hint, "读不到时长按不合格处理");
});

test("识别准确度折叠只认自己字段的错误", async () => {
  const { experienceAccuracyError } = await import("../src/voiceState.js");
  assert.equal(experienceAccuracyError({ custom_hotwords: "", custom_asr_corrections: "", custom_tts_readings: "" }), "");
  assert.equal(experienceAccuracyError({}), "");
  assert.match(experienceAccuracyError({ custom_asr_corrections: "没有等号" }), /错词=正词/);
  assert.match(experienceAccuracyError({ custom_tts_readings: "a=a" }), /不能相同/);
  assert.match(experienceAccuracyError({ custom_hotwords: "x".repeat(40) }), /最多 32 个字符/);
  // 别处的错误（如插话时长）不算
  assert.equal(experienceAccuracyError({ barge_in_ms: 5000, custom_hotwords: "" }), "");
});

test("设备是否连过：已撤销的也算，与设备列表的“还没有设备连接过”同一判断", () => {
  assert.equal(hasBuiltinDeviceHistory({ devices: [] }), false, "设备表为空 = 没连过");
  assert.equal(hasBuiltinDeviceHistory({ devices: [{ device_id: "d1", status: "revoked" }] }), true, "只有已撤销设备也算连过");
  assert.equal(hasBuiltinDeviceHistory({ devices: [{ device_id: "d1", status: "pending" }] }), true);
  assert.equal(hasBuiltinDeviceHistory({}), false, "没有 devices 字段按没连过");
  assert.equal(hasBuiltinDeviceHistory(null), false);
  assert.equal(hasBuiltinDeviceHistory({ devices: "x" }), false, "devices 不是数组时不当作有设备");
});

test("本机声音克隆：indextts / index_tts 映射、初始引擎选择与加载状态提示", () => {
  assert.equal(managedCloneEngineId("indextts"), "index_tts");
  assert.equal(managedCloneEngineId("index_tts"), "index_tts");
  assert.equal(managedCloneEngineId("gpt_sovits"), "gpt_sovits");
  assert.equal(managedCloneEngineId("gpt_sovits_v5"), "gpt_sovits_v5");
  assert.equal(managedCloneEngineId("qwen"), "qwen");
  assert.equal(managedCloneEngineId("unknown"), "");
  assert.equal(managedCloneEngineId(""), "");

  assert.equal(
    activeManagedCloneEngine({ local: { managed_clone_engine: "indextts", settings: { managed_indextts: true } } }),
    "index_tts",
    "状态里的 indextts 映射为前端 index_tts",
  );
  assert.equal(
    activeManagedCloneEngine({ local: { settings: {} } }, { active_engine: "gpt_sovits" }),
    "gpt_sovits",
    "状态未带时回退 detect.active_engine",
  );
  assert.equal(
    activeManagedCloneEngine({ local: { colab: { active: true }, managed_clone_engine: "indextts" } }, { active_engine: "index_tts" }),
    "",
    "Colab 接管时不视为本机受管克隆正在启用",
  );

  const candidates = [{ engine: "index_tts" }, { engine: "gpt_sovits" }, { engine: "gpt_sovits_v5" }];
  assert.equal(
    pickManagedCloneEngine({ previous: "", pending: "", activeEngine: "gpt_sovits", candidates }),
    "gpt_sovits",
    "重新挂载优先选当前已启用引擎而非 candidates[0]",
  );
  assert.equal(
    pickManagedCloneEngine({ previous: "", pending: "", activeEngine: "indextts", candidates: [{ engine: "qwen" }, { engine: "index_tts" }] }),
    "index_tts",
    "状态 indextts 经映射后命中 index_tts 候选",
  );
  assert.equal(
    pickManagedCloneEngine({ previous: "", pending: "gpt_sovits_v5", activeEngine: "gpt_sovits", candidates }),
    "gpt_sovits_v5",
    "待处理跳转请求优先于已启用引擎",
  );
  assert.equal(
    pickManagedCloneEngine({ previous: "", pending: "", activeEngine: "index_tts", restoredEngine: "gpt_sovits_v5", candidates }),
    "gpt_sovits_v5",
    "重新挂载且有待启用试听缓存时保持对应试听引擎",
  );
  assert.equal(
    pickManagedCloneEngine({ previous: "gpt_sovits_v5", pending: "", activeEngine: "gpt_sovits", candidates }),
    "gpt_sovits_v5",
    "页内重检保持用户当前选择",
  );
  assert.equal(
    pickManagedCloneEngine({ previous: "", pending: "", activeEngine: "", candidates }),
    "index_tts",
    "无请求且未启用时取 candidates[0]",
  );

  const loadingStatus = {
    running: true,
    local: { managed_clone_engine: "indextts", managed_clone_state: "loading", managed_clone_elapsed_secs: 12 },
  };
  assert.deepEqual(managedCloneLoadNotice(loadingStatus), {
    state: "loading",
    text: "本机声音克隆加载中（已 12 秒），加载好后才会出声",
  });
  assert.deepEqual(
    managedCloneLoadNotice({
      running: true,
      local: { managed_clone_engine: "gpt_sovits", managed_clone_state: "failed", managed_clone_error: "显存不足" },
    }),
    { state: "failed", text: "本机声音克隆加载失败：显存不足" },
  );
  assert.equal(
    managedCloneLoadNotice({ running: true, local: { managed_clone_engine: "indextts", managed_clone_state: "ready" } }),
    null,
  );
  assert.equal(
    managedCloneLoadNotice({ running: false, local: { managed_clone_engine: "indextts", managed_clone_state: "loading", managed_clone_elapsed_secs: 5 } }),
    null,
  );

  assert.equal(
    managedClonePreviewMetaText({
      preview_text: "你好，我是 MOSS。这段语音是在你的电脑上合成的。",
      voice_source: "reference",
    }),
    "试听文字：你好，我是 MOSS。这段语音是在你的电脑上合成的。；音色来自：你的参考录音",
  );
  assert.equal(
    managedClonePreviewMetaText({
      preview_text: "你好，我是 MOSS。这段语音是在你的电脑上合成的。",
      voice_source: "sample",
    }),
    "试听文字：你好，我是 MOSS。这段语音是在你的电脑上合成的。；音色来自：内置示例声音（晓晓）——上传你的录音后改用你的声音",
  );
  assert.equal(managedClonePreviewMetaText(null), "");

  assert.equal(managedCloneTranscriptHint("gpt_sovits"), "填录音里实际说的话，填准克隆更像");
  assert.equal(managedCloneTranscriptHint("gpt_sovits_v5"), "填录音里实际说的话，填准克隆更像");
  assert.equal(managedCloneTranscriptHint("index_tts"), "IndexTTS 只用录音音色，不用原话，可不填");
  assert.equal(managedCloneTranscriptHint("qwen"), "填准原话克隆最像；留空只提取声纹");
  assert.equal(managedCloneTranscriptHint(""), "填准原话克隆最像；留空只提取声纹");
});

test("设备标签提前 USB 一键配网：只在状态已读到且没有任何设备连过时", () => {
  assert.equal(shouldPromoteUsbProvision({ devices: [] }), true);
  assert.equal(shouldPromoteUsbProvision({ devices: [{ device_id: "d1", status: "allowed" }] }), false);
  assert.equal(shouldPromoteUsbProvision({ devices: [{ device_id: "d1", status: "revoked" }] }), false, "已撤销的设备也说明连过");
  assert.equal(shouldPromoteUsbProvision(null), false, "状态还没读到时不当作没连过");
  assert.equal(shouldPromoteUsbProvision({ error: "读取失败" }), false, "读取出错时不当作没连过");
});

test("C2-1：Jev 加工反馈文案显示实际模型名，自定义中转无官方 OpenRouter 密钥时不显示就绪", async () => {
  const { readFileSync } = await import("node:fs");
  const path = await import("node:path");
  const { builtinJevSummary, jevFeedbackView } = await import("../src/voiceState.js");

  assert.equal(typeof jevFeedbackView, "function", "须提供统一的加工反馈视图解析函数");

  // 1) 官方 OpenRouter + typesafe/jev-1.14：显示实际模型名，不得写死“固定 1.13”
  const or114 = {
    jev: {
      url: "https://openrouter.ai/api/alpha/decisions",
      model: "typesafe/jev-1.14",
      key_set: true,
      openrouter_llm_key_set: false,
      voice_enabled: false,
      feedback_enabled: true,
      feedback_ready: true,
      feedback_model: "typesafe/jev-1.14",
      feedback_source: "openrouter",
      feedback_reason: null,
    },
    local: { settings: { jev_model: "typesafe/jev-1.14", jev_filter_enabled: false }, jev_key_configured: true },
  };
  const orSummary = builtinJevSummary(or114);
  assert.doesNotMatch(orSummary, /固定\s*1\.13/, `不得写死 1.13：${orSummary}`);
  assert.match(orSummary, /typesafe\/jev-1\.14/, `须显示实际模型名：${orSummary}`);

  // 2) 仅配自定义中转且无官方 OpenRouter 密钥：开启加工反馈时不得显示就绪，须明确提示只支持官方 OpenRouter / 本地 Jev
  const relayOnly = {
    jev: {
      active_id: "relay",
      url: "https://jev-relay.example.test/v1/decisions",
      model: "typesafe/jev-1.14",
      key_set: true,
      openrouter_llm_key_set: false,
      voice_enabled: true,
      feedback_enabled: true,
      feedback_ready: false,
      feedback_model: "typesafe/jev-1.14",
      feedback_source: "unconfigured",
      feedback_reason: "加工反馈只支持官方 OpenRouter / 本地 Jev",
      profiles: [
        { id: "relay", name: "自建中转", url: "https://jev-relay.example.test/v1/decisions", model: "typesafe/jev-1.14", key_set: true },
      ],
    },
    local: { settings: { jev_model: "typesafe/jev-1.14", jev_filter_enabled: true }, jev_key_configured: true },
  };
  const relaySummary = builtinJevSummary(relayOnly);
  assert.match(relaySummary, /只支持官方 OpenRouter(?: \/ TypeSafe)? \/ 本地 Jev/, `自定义中转必须明确提示不支持加工反馈：${relaySummary}`);
  assert.doesNotMatch(relaySummary, /加工反馈开/, `自定义中转不可用时不得报“加工反馈开”：${relaySummary}`);

  // 3) 源码护栏：BuiltinJevGroup 与 JevSettingsSection 不得写死“固定 1.13”或硬编码初始 1.13
  const dir = path.dirname(fileURLToPath(import.meta.url));
  const jevGroupSrc = readFileSync(path.join(dir, "../src/components/voice-builtin/BuiltinJevGroup.jsx"), "utf8");
  const jevSectionSrc = readFileSync(path.join(dir, "../src/components/JevSettingsSection.jsx"), "utf8");
  assert.match(jevGroupSrc, /只支持官方 OpenRouter/, "BuiltinJevGroup 须明确提示自定义中转不支持加工反馈");
  assert.doesNotMatch(jevSectionSrc, /useState\("typesafe\/jev-1\.13"\)/, "JevSettingsSection 不得写死初始 1.13 模型");
});

test("n235 多源语音看图：工具开关、BuiltinVoiceCameras 字段对齐、仅外置 USB 过滤与最近抓拍文案", async () => {
  const { readFileSync } = await import("node:fs");
  const path = await import("node:path");
  const {
    TOOL_META,
    groupedTools,
    extractVoiceCameraStatus,
    extractVoiceCamerasConfig,
    moveVoiceCameraPriority,
    normalizeVoiceCameraDefault,
    normalizeVoiceCameraPriority,
    parseVoiceCameraAllowedDevices,
    partitionExternalUsbDevices,
    voiceCameraAllowedDevicesError,
    voiceCameraLanStatusView,
    voiceCameraLastFrameText,
    voiceCameraPermissionView,
    voiceCamerasDirty,
    voiceCamerasForm,
    voiceCamerasPayload,
  } = await import("../src/voiceState.js");
  const { voiceApi } = await import("../src/voiceApi.js");

  // 1) voiceApi 导出 3 个多源摄像头命令封装
  assert.equal(typeof voiceApi.voiceCameraDevices, "function");
  assert.equal(typeof voiceApi.voiceCameraRequestPermission, "function");
  assert.equal(typeof voiceApi.voiceCameraTest, "function");

  // 2) camera_look_tool 归属内置语音工具组并可开关
  assert.equal(TOOL_META.camera_look_tool?.label, "多源语音看图（小智 / 局域网 / 外置 USB）");
  assert.equal(TOOL_META.camera_look_tool?.group, "voice");
  assert.equal(TOOL_META.camera_look_tool?.risk, "voice");
  const voiceGroup = groupedTools([{ name: "camera_look_tool", enabled: true, can_disable: true, builtin_only: true }]).find((g) => g.id === "voice");
  assert.equal(voiceGroup?.tools?.[0]?.label, "多源语音看图（小智 / 局域网 / 外置 USB）");
  assert.equal(
    groupedTools([{ name: "camera_look_tool", enabled: true, can_disable: true, builtin_only: true }], { hideBuiltinOnly: true }).length,
    0,
  );

  // 3) BuiltinVoiceCameras 默认值与精确键名往返
  const defaultForm = voiceCamerasForm({});
  const defaultPayload = voiceCamerasPayload(defaultForm);
  assert.deepEqual(
    Object.keys(defaultPayload).sort(),
    [
      "allowed_devices",
      "auto_fallback_unavailable",
      "default_source",
      "lan_enabled",
      "priority_order",
      "usb_device_id",
      "usb_device_name",
      "usb_enabled",
    ],
    "保存载荷键名必须与 Rust BuiltinVoiceCameras 100% 一致",
  );
  assert.deepEqual(defaultPayload, {
    lan_enabled: false,
    usb_enabled: false,
    usb_device_id: "",
    usb_device_name: "",
    default_source: "ask",
    auto_fallback_unavailable: false,
    priority_order: [],
    allowed_devices: [],
  });
  assert.equal(voiceCamerasDirty(defaultForm, voiceCamerasForm()), false);
  assert.equal(voiceCamerasDirty(defaultForm, { ...defaultForm, lan_enabled: true }), true);

  // 4) 枚举归一化、优先级上下移、白名单解析（不静默截断，超 32 台显式报错）
  assert.equal(normalizeVoiceCameraDefault("usb"), "usb");
  assert.equal(normalizeVoiceCameraDefault("invalid"), "ask");
  assert.deepEqual(normalizeVoiceCameraPriority(["usb", "usb", "bad", "lan"]), ["usb", "lan", "xiaozhi"]);
  assert.deepEqual(moveVoiceCameraPriority(["xiaozhi", "lan", "usb"], 2, -1), ["xiaozhi", "usb", "lan"]);
  assert.deepEqual(moveVoiceCameraPriority(["xiaozhi", "lan", "usb"], 0, -1), ["xiaozhi", "lan", "usb"]);
  assert.deepEqual(parseVoiceCameraAllowedDevices(" dev-1, dev-2，\n dev-1 \n , "), ["dev-1", "dev-2"]);
  const fortyDevices = Array.from({ length: 40 }, (_, i) => `dev-${i}`);
  assert.equal(parseVoiceCameraAllowedDevices(fortyDevices).length, 40, "超过 32 台不再静默截断");
  assert.equal(voiceCameraAllowedDevicesError(fortyDevices.slice(0, 32)), "");
  assert.match(voiceCameraAllowedDevicesError(fortyDevices), /最多填写 32 台/);
  assert.match(voiceCameraAllowedDevicesError("bad\u0007id"), /格式无效/);
  const customPayload = voiceCamerasPayload({
    lan_enabled: true,
    usb_enabled: true,
    usb_device_id: " usb-ext-1 ",
    usb_device_name: " 外置 USB 摄像头 ",
    default_source: "lan",
    auto_fallback_unavailable: true,
    priority_order: ["usb", "lan", "xiaozhi"],
    allowed_devices: "aa:bb, cc:dd, aa:bb",
  });
  assert.deepEqual(customPayload, {
    lan_enabled: true,
    usb_enabled: true,
    usb_device_id: "usb-ext-1",
    usb_device_name: "外置 USB 摄像头",
    default_source: "lan",
    auto_fallback_unavailable: true,
    priority_order: ["usb", "lan", "xiaozhi"],
    allowed_devices: ["aa:bb", "cc:dd"],
  });

  // 5) 严格仅允许 is_external_usb === true 进入下拉，内置/虚拟/未知全部归入排除列表
  const parted = partitionExternalUsbDevices([
    { id: "facetime", name: "FaceTime HD Camera", kind: "builtin_or_virtual", is_external_usb: false },
    { id: "obs-virt", name: "OBS Virtual Camera", kind: "builtin_or_virtual", is_external_usb: false },
    { id: "ambiguous", name: "USB Camera", kind: "unknown" },
    { id: "logi-ext", name: "Logitech C920", kind: "external_usb", is_external_usb: true, transport_detail: "usb" },
  ]);
  assert.deepEqual(parted.external.map((d) => d.id), ["logi-ext"]);
  assert.deepEqual(parted.excluded.map((d) => d.id), ["facetime", "obs-virt", "ambiguous"]);

  // 6) vision_status 安全可选字段抽取 + 权限/局域网状态/最近抓拍文案
  const extractedCfg = extractVoiceCamerasConfig({ settings: { voice_cameras: { lan_enabled: true, default_source: "usb" } } });
  assert.equal(extractedCfg.lan_enabled, true);
  assert.equal(extractedCfg.default_source, "usb");
  assert.deepEqual(extractVoiceCamerasConfig({}), {});
  const extractedStatus = extractVoiceCameraStatus({
    lan_status: { configured: true, ready: true, reason: null },
    usb_permission: "not_determined",
    last_host_frame: { source_tag: "voice_usb", at_ms: 1_790_000_000_000, width: 1280, height: 720, device_name: "Logi C920" },
  });
  assert.equal(voiceCameraLanStatusView(extractedStatus.lanStatus).text, "已就绪");
  assert.equal(voiceCameraLanStatusView({ configured: false, ready: false }).text, "未配置");
  assert.match(voiceCameraLanStatusView({ configured: true, ready: false, reason: "认证失败" }).detail, /认证失败/);
  assert.match(voiceCameraPermissionView("not_determined").guide, /授权并测试拍一张/);
  assert.match(voiceCameraPermissionView("denied").guide, /隐私/);
  assert.match(voiceCameraPermissionView("restricted").guide, /受限|限制/);
  const lastFrameLine = voiceCameraLastFrameText(extractedStatus.lastHostFrame);
  assert.match(lastFrameLine, /最近一次语音抓拍：来自外置 USB 摄像头 · Logi C920/);
  assert.match(lastFrameLine, /1280 × 720/);
  assert.match(
    voiceCameraLastFrameText({ source_tag: "voice_lan", at_ms: 1_790_000_000_000, width: 640, height: 480 }),
    /最近一次语音抓拍：来自局域网摄像头.*640 × 480/,
  );
  assert.equal(voiceCameraLastFrameText({ source_tag: "unknown" }), "");
  assert.equal(voiceCameraLastFrameText(null), "");

  // 7) 源码红线护栏：开新源强制 showConfirm、下拉只遍历 externalUsbDevices、零新增 backdrop-filter
  const dir = path.dirname(fileURLToPath(import.meta.url));
  const visionCardSrc = readFileSync(path.join(dir, "../src/components/VoiceVisionCard.jsx"), "utf8");
  assert.match(visionCardSrc, /toggleLanEnabled[\s\S]*await showConfirm\(/, "开启局域网摄像头必须先弹 showConfirm");
  assert.match(visionCardSrc, /toggleUsbEnabled[\s\S]*await showConfirm\(/, "开启外置 USB 摄像头必须先弹 showConfirm");
  assert.match(visionCardSrc, /externalUsbDevices\.map/, "外置 USB 下拉只能遍历 externalUsbDevices");
  assert.doesNotMatch(visionCardSrc, /usbDevices\.map/, "外置 USB 下拉严禁直接遍历未过滤的 usbDevices");
});

test("TypeSafe 官方直连 Jev：源站 URL 门禁、按源站校验模型格式、预设并列呈现与严禁误复用 OpenRouter 密钥", async () => {
  const {
    CLOUD_VENDOR_PRESETS,
    DEFAULT_JEV_DECISIONS_URL,
    DEFAULT_TYPESAFE_JEV_MODEL,
    TYPESAFE_SYSTEMONE_URL,
    applyJevFormFieldUpdate,
    builtinJevKeyPlaceholder,
    builtinJevSummary,
    builtinSectionSourceView,
    builtinSourceSwitchPayload,
    inferVendorShortName,
    isOfficialCloudJevUrl,
    isOpenRouterHttpsUrl,
    isTypeSafeHttpsUrl,
    jevFeedbackView,
    jevModelError,
    jevPresetModelsForUrl,
    jevUrlError,
    pipelineTestPlan,
  } = await import("../src/voiceState.js");

  assert.equal(TYPESAFE_SYSTEMONE_URL, "https://api.typesafe.ai/v1/systemone");
  assert.equal(DEFAULT_TYPESAFE_JEV_MODEL, "jev-latest");
  assert.equal(inferVendorShortName("openai", TYPESAFE_SYSTEMONE_URL), "TypeSafe");

  // 1) URL 校验：仅允许 https://api.typesafe.ai:443，拒绝 http、自定义端口、子域/裸域/伪域名与内嵌账号密码
  assert.equal(isTypeSafeHttpsUrl("https://api.typesafe.ai/v1/systemone"), true);
  assert.equal(isTypeSafeHttpsUrl("https://api.typesafe.ai:443/v1/systemone"), true);
  assert.equal(isTypeSafeHttpsUrl("https://API.TYPESAFE.AI/v1"), true);
  assert.equal(isTypeSafeHttpsUrl("http://api.typesafe.ai/v1/systemone"), false);
  assert.equal(isTypeSafeHttpsUrl("https://api.typesafe.ai:8443/v1/systemone"), false);
  assert.equal(isTypeSafeHttpsUrl("https://typesafe.ai/v1/systemone"), false);
  assert.equal(isTypeSafeHttpsUrl("https://sub.api.typesafe.ai/v1/systemone"), false);
  assert.equal(isTypeSafeHttpsUrl("https://api.typesafe.ai.evil.test/v1/systemone"), false);
  assert.equal(isTypeSafeHttpsUrl("https://fake-typesafe.ai/v1/systemone"), false);
  assert.equal(isTypeSafeHttpsUrl("https://user:pass@api.typesafe.ai/v1/systemone"), false);
  assert.equal(isOfficialCloudJevUrl(TYPESAFE_SYSTEMONE_URL), true);
  assert.equal(isOfficialCloudJevUrl(DEFAULT_JEV_DECISIONS_URL), true);
  assert.equal(isOfficialCloudJevUrl("https://jev-relay.example.test/v1/systemone"), false);
  assert.equal(isOpenRouterHttpsUrl(TYPESAFE_SYSTEMONE_URL), false);

  assert.equal(jevUrlError(TYPESAFE_SYSTEMONE_URL), "");
  assert.match(jevUrlError("http://api.typesafe.ai/v1/systemone"), /https:\/\//);
  assert.match(jevUrlError("https://api.typesafe.ai:8443/v1/systemone"), /443/);
  assert.match(jevUrlError("https://typesafe.ai/v1/systemone"), /api\.typesafe\.ai/);
  assert.match(jevUrlError("https://sub.api.typesafe.ai/v1/systemone"), /api\.typesafe\.ai/);
  assert.match(jevUrlError("https://user:pass@api.typesafe.ai/v1/systemone"), /账号密码/);

  // 2) 模型校验：按源站严格匹配（api.typesafe.ai 校验 jev-*，openrouter.ai 校验 typesafe/jev-*，留空/中转兼容两类格式）
  assert.equal(jevModelError("jev-latest", TYPESAFE_SYSTEMONE_URL), "");
  assert.equal(jevModelError("jev-1.14", TYPESAFE_SYSTEMONE_URL), "");
  assert.match(jevModelError("typesafe/jev-1.14", TYPESAFE_SYSTEMONE_URL), /jev-/);
  assert.match(jevModelError("jev-../x", TYPESAFE_SYSTEMONE_URL), /jev-/);
  assert.match(jevModelError("", TYPESAFE_SYSTEMONE_URL), /jev-latest/);

  assert.equal(jevModelError("typesafe/jev-1.14", DEFAULT_JEV_DECISIONS_URL), "");
  assert.match(jevModelError("jev-latest", DEFAULT_JEV_DECISIONS_URL), /typesafe\/jev-/);
  assert.match(jevModelError("", DEFAULT_JEV_DECISIONS_URL), /typesafe\/jev-1\.14/);

  assert.equal(jevModelError("typesafe/jev-1.14", ""), "");
  assert.equal(jevModelError("jev-latest", ""), "");
  assert.equal(jevModelError("jev-latest", "https://jev-relay.example.test/v1/systemone"), "");
  assert.match(jevModelError("gpt-4o", ""), /typesafe\/jev-.*jev-/);

  assert.deepEqual(jevPresetModelsForUrl(TYPESAFE_SYSTEMONE_URL).map((m) => m.id), ["jev-latest"]);
  assert.deepEqual(jevPresetModelsForUrl(DEFAULT_JEV_DECISIONS_URL).map((m) => m.id), ["typesafe/jev-1.14", "typesafe/jev-1.13"]);
  assert.ok(CLOUD_VENDOR_PRESETS.jev.some((p) => p.id === "typesafe-latest" && p.url === TYPESAFE_SYSTEMONE_URL && p.model === "jev-latest"));

  // 3) 源站密钥隔离：已有大模型 OpenRouter 密钥时，切到 TypeSafe 官方直连绝不误标“复用大模型密钥”或误判已配密钥
  const unkeyedTypeSafeStatus = {
    jev: {
      active_id: "ts-main",
      url: TYPESAFE_SYSTEMONE_URL,
      model: "jev-latest",
      key_set: false,
      openrouter_llm_key_set: true,
      voice_enabled: true,
      feedback_enabled: true,
      profiles: [
        { id: "or-main", name: "OpenRouter 1.14", url: DEFAULT_JEV_DECISIONS_URL, model: "typesafe/jev-1.14", key_set: false },
        { id: "ts-main", name: "TypeSafe Jev", url: TYPESAFE_SYSTEMONE_URL, model: "jev-latest", key_set: false },
      ],
    },
    local: {
      helper_found: true,
      jev_key_configured: true,
      settings: { jev_filter_enabled: true, jev_model: "jev-latest" },
      models: [],
    },
  };

  assert.equal(
    builtinJevKeyPlaceholder(unkeyedTypeSafeStatus, unkeyedTypeSafeStatus.jev.profiles[1], TYPESAFE_SYSTEMONE_URL),
    "未设置（请输入 TypeSafe API Key）",
    "TypeSafe 未设自有密钥时绝不提示复用 OpenRouter 大模型密钥",
  );
  assert.match(
    builtinJevKeyPlaceholder(unkeyedTypeSafeStatus, unkeyedTypeSafeStatus.jev.profiles[0], DEFAULT_JEV_DECISIONS_URL),
    /复用“大模型”已保存的 OpenRouter 密钥/,
  );
  // 同一条目原本已存 OpenRouter 密钥，但草稿把地址改成 TypeSafe 时也不得提示“沿用已保存的密钥”
  assert.equal(
    builtinJevKeyPlaceholder(
      unkeyedTypeSafeStatus,
      { id: "or-saved", url: DEFAULT_JEV_DECISIONS_URL, key_set: true },
      TYPESAFE_SYSTEMONE_URL,
    ),
    "未设置（请输入 TypeSafe API Key）",
  );

  const mixView = builtinSectionSourceView("jev", unkeyedTypeSafeStatus);
  assert.equal(mixView.cloudConfigured, false, "TypeSafe 缺自有密钥时不可借用 OpenRouter 密钥算就绪");
  assert.equal(mixView.options.find((o) => o.value === "jev_profile:or-main")?.installed, true);
  assert.equal(mixView.options.find((o) => o.value === "jev_profile:ts-main")?.installed, false);
  assert.match(mixView.options.find((o) => o.value === "jev_profile:ts-main")?.label || "", /（需配密钥）$/);

  const jevPlanStep = pipelineTestPlan(unkeyedTypeSafeStatus).find((s) => s.key === "jev");
  assert.equal(jevPlanStep?.ok, false);
  assert.match(jevPlanStep?.detail || "", /TypeSafe API Key/);

  const unkeyedFb = jevFeedbackView(unkeyedTypeSafeStatus);
  assert.equal(unkeyedFb.ready, false);
  assert.equal(unkeyedFb.isOfficialTs, true);
  assert.equal(unkeyedFb.isOfficialCloud, true);
  assert.match(unkeyedFb.reason, /TypeSafe API Key/);

  // 配好 TypeSafe 自有密钥后：语音与加工反馈均就绪，顶部切换携带 jev-latest
  const keyedTypeSafeStatus = {
    ...unkeyedTypeSafeStatus,
    jev: {
      ...unkeyedTypeSafeStatus.jev,
      key_set: true,
      profiles: [
        unkeyedTypeSafeStatus.jev.profiles[0],
        { ...unkeyedTypeSafeStatus.jev.profiles[1], key_set: true },
      ],
    },
  };
  const keyedFb = jevFeedbackView(keyedTypeSafeStatus);
  assert.equal(keyedFb.ready, true);
  assert.equal(keyedFb.source, "typesafe");
  assert.equal(keyedFb.model, "jev-latest");
  assert.match(builtinJevSummary(keyedTypeSafeStatus), /语音筛选开 \+ 加工反馈开（jev-latest） · TypeSafe Jev · jev-latest/);
  const switchedPayload = builtinSourceSwitchPayload(keyedTypeSafeStatus, "jev", "jev_profile:ts-main");
  assert.equal(switchedPayload.jev_model, "jev-latest");
  assert.equal(switchedPayload.jev_active_profile, "ts-main");

  // 4) Nit #3：草稿 url 为空（默认 OpenRouter）时先输入 OpenRouter Key，再粘贴 TypeSafe 地址（或从 TypeSafe 清空回默认 OpenRouter），必须立即清空未保存草稿密钥
  const emptyUrlWithOrKey = {
    url: "",
    api_key: "fake-or-draft",
    model: "typesafe/jev-1.14",
  };
  const pastedTypeSafe = applyJevFormFieldUpdate(emptyUrlWithOrKey, "url", TYPESAFE_SYSTEMONE_URL);
  assert.equal(pastedTypeSafe.api_key, "", "默认空地址切往 TypeSafe 时必须清空未保存的 OpenRouter 草稿密钥");
  assert.equal(pastedTypeSafe.model, "jev-latest", "切往 TypeSafe 时默认模型自动对齐为 jev-latest");

  const clearedBackToDefaultOr = applyJevFormFieldUpdate(
    { ...pastedTypeSafe, api_key: "fake-ts-draft" },
    "url",
    "",
  );
  assert.equal(clearedBackToDefaultOr.api_key, "", "从 TypeSafe 清空地址回退默认 OpenRouter 时必须清空未保存的 TypeSafe 草稿密钥");
  assert.equal(clearedBackToDefaultOr.model, "typesafe/jev-1.14");

  const sameOriginOrPathEdit = applyJevFormFieldUpdate(
    emptyUrlWithOrKey,
    "url",
    "https://openrouter.ai/api/alpha/decisions",
  );
  assert.equal(sameOriginOrPathEdit.api_key, "fake-or-draft", "同为官方 OpenRouter 源站时保留正在输入的草稿密钥");
});
