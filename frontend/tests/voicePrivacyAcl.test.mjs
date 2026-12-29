import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { getViteSsrServer } from "./_viteSsr.mjs";

const frontend = (file) => readFileSync(new URL(`../${file}`, import.meta.url), "utf8");
const desktop = (file) => readFileSync(new URL(`../../apps/desktop/src-tauri/${file}`, import.meta.url), "utf8");
const desktopExists = (file) => existsSync(new URL(`../../apps/desktop/src-tauri/${file}`, import.meta.url));
const frontendExists = (file) => existsSync(new URL(`../${file}`, import.meta.url));
function rustSourceFiles(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const file = join(dir, entry.name);
    if (entry.isDirectory()) return rustSourceFiles(file);
    return entry.isFile() && entry.name.endsWith(".rs") ? [file] : [];
  });
}
const fnBody = (source, command) => {
  const found = source.match(new RegExp(`pub async fn ${command}\\b[\\s\\S]*?(?=\\n}\\n)`));
  assert.ok(found, command);
  return found[0];
};

// 敏感语音设置的全部权限：n26（2026-10-18）四项就地展开 + n67（2026-11-07）唤醒词与固件放进语音中心
const SENSITIVE_COMMANDS = [
  "voice_managed_clone", "voice_speaker_manage", "voice_plugins_status", "voice_plugins_save",
  "voice_home_status", "voice_home_save", "voice_home_backup_export", "voice_home_backup_audit",
  "voice_home_backup_restore", "voice_home_token_save", "voice_home_voice_consent", "voice_home_discover",
  "voice_home_approvals", "voice_home_approval_cancel", "voice_home_control_consent", "voice_home_approval_approve",
  "voice_context_manage", "voice_context_pick_folder",
  "voice_firmware_status", "voice_firmware_import", "voice_firmware_manage",
  "voice_wakeword_status", "voice_wakeword_import_base", "voice_wakeword_manage",
  "voice_usb_provision",
  "voice_asr_corpus_manage",
  "voice_chat_log_export",
  "voice_bench_recordings_manage",
];

test("n67：独立安全窗口已取消，页面、入口与打开窗口的命令都不存在", () => {
  assert.equal(frontendExists("voice-private.html"), false);
  assert.equal(frontendExists("src/voicePrivate.jsx"), false);
  assert.doesNotMatch(frontend("vite.config.mjs"), /voice-private\.html/);
  assert.doesNotMatch(frontend("src/shared/voice/voiceApi.js"), /open_voice_private|openPrivateSettings/);
  const lib = desktop("src/lib.rs");
  assert.doesNotMatch(lib, /fn open_voice_private|WebviewUrl::App\("voice-private\.html"/);
  assert.doesNotMatch(desktop("build.rs"), /"open_voice_private"/);
  assert.equal(JSON.parse(desktop("capabilities/default.json")).permissions.includes("allow-open-voice-private"), false);
  for (const name of ["voice-memory", "voice-plugins", "voice-home", "voice-context"]) {
    assert.equal(desktopExists(`capabilities/${name}.json`), false, `${name}.json 只授给已取消的窗口，应删除`);
  }
  assert.doesNotMatch(desktop("src/voice_builtin.rs"), /is_voice_private_asset|require_voice_private_asset/);
  const voiceHostSrc = fileURLToPath(new URL("../../crates/moss-voice-host/src/", import.meta.url));
  const rustFiles = rustSourceFiles(voiceHostSrc);
  assert.ok(rustFiles.length > 0, "语音宿主源码必须参与扫描");
  for (const file of rustFiles) {
    assert.doesNotMatch(readFileSync(file, "utf8"), /is_voice_private_asset|require_voice_private_asset/, file);
  }
  // 主窗口仍导航到本进程回环后端（来源判定依赖它）
  assert.match(lib, /window\.navigate\(parsed\)/);
});

test("n67：敏感语音设置只授权给主窗口，通配 / 远程 default capability 不含任何一项", () => {
  const fallback = JSON.parse(desktop("capabilities/default.json"));
  const main = JSON.parse(desktop("capabilities/voice-private-main.json"));
  assert.deepEqual(main.windows, ["main"]);
  assert.deepEqual(main.remote?.urls, ["http://127.0.0.1:*"]);
  assert.equal(Object.hasOwn(main, "webviews"), false);
  assert.equal(main.permissions.length, SENSITIVE_COMMANDS.length);
  const native = desktop("src/voice_builtin.rs") + desktop("src/voice_context.rs");
  for (const command of SENSITIVE_COMMANDS) {
    const permission = `allow-${command.replaceAll("_", "-")}`;
    assert.ok(main.permissions.includes(permission), permission);
    assert.equal(fallback.permissions.includes(permission), false, permission);
    assert.match(desktop("build.rs"), new RegExp(`"${command}"`), command);
    assert.match(fnBody(native, command), /require_private_settings_window\(&window\)\?/, `${command} 须固定主窗口来源`);
  }
  const guard = desktop("src/voice_builtin.rs").match(/fn require_private_settings_window\b[\s\S]*?(?=\n}\n)/)[0];
  assert.match(guard, /crate::window_is_trusted_main\(window\)/);
  assert.ok(fallback.remote?.urls?.some((url) => url.includes("127.0.0.1")));
});

test("私密设置只在对应的内置服务页面挂载", () => {
  const main = frontend("src/features/voice/PrivacyPages.jsx") + frontend("src/features/voice/ExtensionPages.jsx") + frontend("src/features/voice/VoiceHomeCard.jsx");
  for (const card of ["<VoiceContextCard", "<VoicePluginsCard", "<VoiceSpeakerCard", "<VoiceHomeCard", "<VoiceHomeApprovalCard"]) {
    assert.match(main, new RegExp(card), card);
  }
  const page = frontend("src/pages/VoicePage.jsx");
  assert.match(page, /blocked = mode === "official" && !officialPages\.has\(section\)/);
  assert.doesNotMatch(page.match(/const officialPages = .*/)[0], /priv|home|chat|who/);
  assert.match(page, /blocked[\s\S]*?需要切换[\s\S]+?: <Page /);
  assert.match(frontend("src/features/voice/VoiceFirmwareCard.jsx"), /useVoiceSurfaceVisible\(\)/, "固件卡收起或切走标签时暂停后台轮询");
  assert.doesNotMatch(frontend("src/features/voice/ExtensionPages.jsx"), /VoiceContextCard|VoiceHomeApprovalCard|VoiceSpeakerCard/);
  assert.equal(frontendExists("src/components/VoiceMemoryCard.jsx"), false, "薄壳 VoiceMemoryCard 已删除");
  assert.doesNotMatch(frontend("src/pages/VoicePage.jsx"), /VoiceContextCard|contextManage|contextPickFolder/, "长期记忆不挂到整页顶层");
});

test("单台硬件页带设备标识进入唤醒词、画风与固件，推送前仍逐台确认", () => {
  assert.match(frontend("src/features/voice/VoiceWakeWordCard.jsx"), /useVoiceSurfaceVisible\(\)/, "收起或切走标签时暂停后台轮询");
  const page = frontend("src/pages/VoicePage.jsx");
  const display = frontend("src/features/voice/DisplayPages.jsx");
  const devices = frontend("src/features/voice/HardwarePages.jsx");
  assert.match(page, /wake: \["唤醒词", WakePage\]/);
  assert.match(page, /fw: \["更新固件", FirmwarePage\]/);
  assert.match(display, /useWakeWord\(deviceId\)/);
  assert.match(display, /useFirmware\(\)/);
  for (const name of ["wake", "fw", "face"]) assert.ok(devices.includes('go("' + name + '", id)'));
  assert.match(devices, /<DeviceRange device=\{device\}[^>]*field="volume"/);
  assert.match(devices, /state\.sendDeviceControl\(device, "set_" \+ field/);
  assert.match(frontend("src/features/voice/VoiceBuiltinCard.jsx"), /export \{ BuiltinDevicesPanel \} from "\.\/builtin\/BuiltinDevicesPanel\.jsx"/);
  const builtinCard = frontend("src/features/voice/builtin/BuiltinDevicesPanel.jsx");
  const deviceHook = frontend("src/features/voice/builtin/useVoiceDevice.js");
  assert.match(builtinCard, /sendDeviceControl\(device, "set_volume", \{ volume: volVal \}/);
  assert.match(builtinCard, /useVoiceDevice\(\{ builtin \}\)/);
  assert.match(deviceHook, /voiceApi\.deviceRequest\(device\.device_id, request, value\)/);
  // n213 ④：推送入口收拢到 voice-builtin/devicePush.js：每台设备先弹自己的确认框，确认后才带 confirmed: true 调后端；
  // 唤醒词卡的“应用到设备”、行内“推送…”、副屏预览一键刷入、固件推送都只经这两个函数，不另写不确认的推送路径
  const push = frontend("src/features/voice/builtin/devicePush.js");
  const wakePush = push.split("export async function pushWakeWordToDevice")[1].split("export function firmwareOfferText")[0];
  assert.ok(wakePush.indexOf("showConfirm(") >= 0 && wakePush.indexOf("showConfirm(") < wakePush.indexOf("wakewordManage("), "唤醒词推送前逐台确认");
  assert.match(wakePush, /if \(!ok\) return null;/);
  assert.match(wakePush, /confirmed: true/);
  const fwPush = push.split("export async function offerFirmwareToDevice")[1];
  assert.ok(fwPush.indexOf("showConfirm(") >= 0 && fwPush.indexOf("showConfirm(") < fwPush.indexOf("firmwareManage("), "固件推送前逐台确认");
  assert.match(fwPush, /defaultFocus: "cancel"/);
  assert.match(fwPush, /confirmed: true/);
  for (const rel of ["src/features/voice/VoiceWakeWordCard.jsx", "src/features/voice/builtin/DevicePushPanel.jsx", "src/features/voice/builtin/BuiltinScreenPreview.jsx"]) {
    assert.doesNotMatch(frontend(rel), /wakewordManage\(\{[^}]*action: "push"/, `${rel} 不直接调推送，必须经 pushWakeWordToDevice`);
  }
  assert.doesNotMatch(frontend("src/features/voice/builtin/DevicePushPanel.jsx"), /firmwareManage\(/, "固件推送只经 offerFirmwareToDevice");
  assert.match(frontend("src/features/voice/VoiceWakeWordCard.jsx"), /pushWakeWordToDevice\(/);
  assert.doesNotMatch(frontend("src/features/voice/VoiceFirmwareCard.jsx"), /action: "offer"/, "固件卡不再自带推送路径");
  const wakeCard = frontend("src/features/voice/VoiceWakeWordCard.jsx");
  assert.doesNotMatch(wakeCard, /Promise\.all\([^)]*pushWakeWordToDevice/, "唤醒词多台推送必须串行逐台等确认，不能并发");
  const native = desktop("src/voice_builtin.rs");
  const firmwareImport = fnBody(native, "voice_firmware_import");
  assert.match(firmwareImport, /blocking_pick_file\(\)/, "固件文件只能由本机文件框选择");
  assert.match(firmwareImport, /add_filter\("固件",\s*&\["bin"\]\)/, "只接受 .bin 固件文件");
  assert.doesNotMatch(fnBody(native, "voice_firmware_manage"), /std::fs::remove_file|std::fs::write/, "写入与删除只由内部按 SHA-256 处理");
  assert.match(fnBody(native, "voice_wakeword_import_base"), /blocking_pick_file\(\)/, "资源包只能由本机文件框选择");
});

test("n67：全局审批卡的家居控制改为跳到语音中心家居审批，不再打开窗口", () => {
  const center = frontend("src/app/ApprovalCenter.jsx");
  assert.match(center, /requestVoiceGoto\(\{ group: "home-approvals" \}\)/);
  assert.doesNotMatch(center, /openPrivateSettings/);
  assert.match(frontend("src/shared/lib/voiceRoutePaths.js"), /"home-approvals": "home"/);
  assert.match(frontend("src/features/voice/VoiceHomeCard.jsx"), /id="home-approvals"[\s\S]*<VoiceHomeApprovalCard/);
});

test("NV15 historical file picker is native read-only", () => {
  const native = desktop("src/voice_builtin.rs");
  assert.match(desktop("src/lib.rs"), /voice_builtin::voice_home_backup_audit/);
  assert.match(frontend("src/shared/voice/voiceApi.js"), /homeBackupAudit: \(\) => invokeVoice\("voice_home_backup_audit"\)/);
  assert.match(frontend("src/features/voice/VoiceHomeCard.jsx"), /选择历史备份文件并审计/);
  const fn = fnBody(native, "voice_home_backup_audit");
  assert.match(fn, /blocking_pick_file\(\)/);
  assert.match(fn, /audit_selected_file\(&path\)/);
  assert.doesNotMatch(fn, /std::fs::write|remove_file|remove_dir|set_len/);
  assert.match(fnBody(native, "voice_speaker_manage"), /desktop_only/);
});

test("NV13 agent stop is main-window-only and saving keeps the enable switch", () => {
  const agent = JSON.parse(desktop("capabilities/voice-agent.json"));
  const fallback = JSON.parse(desktop("capabilities/default.json"));
  const native = desktop("src/voice_builtin.rs");
  assert.deepEqual(agent.windows, ["main"]);
  assert.ok(agent.permissions.includes("allow-voice-agent-save"));
  assert.ok(agent.permissions.includes("allow-voice-agent-stop"));
  assert.equal(fallback.permissions.includes("allow-voice-agent-save"), false);
  assert.equal(fallback.permissions.includes("allow-voice-agent-stop"), false);
  assert.match(desktop("build.rs"), /"voice_agent_save"/);
  assert.match(desktop("build.rs"), /"voice_agent_stop"/);
  assert.match(frontend("src/shared/voice/voiceApi.js"), /agentStop: \(runId\) => invokeVoice\("voice_agent_stop", \{ runId \}\)/);
  assert.match(fnBody(native, "voice_agent_save"), /require_main_window\(&window\)\?/);
  const stop = fnBody(native, "voice_agent_stop");
  assert.match(stop, /require_main_window\(&window\)\?/);
  const voiceHostBuiltin = readFileSync(
    new URL("../../crates/moss-voice-host/src/builtin.rs", import.meta.url),
    "utf8",
  );
  const save = voiceHostBuiltin.match(/pub fn agent_save\b[\s\S]*?(?=\n {4}\}\n)/)[0];
  const normalize = voiceHostBuiltin.match(/fn normalize_agent_save\b[\s\S]*?(?=\n\}\n)/)[0];
  assert.match(save, /confirm_full_access/, "开启完全访问必须在后端二次确认");
  assert.doesNotMatch(save, /config\.enabled\s*=\s*false/, "不再把开关强制改回关闭");
  assert.doesNotMatch(normalize, /config\.enabled\s*=\s*false/, "不再把开关强制改回关闭");
  assert.match(save, /normalize_agent_save\(/);
  assert.match(normalize, /if\s+!config\.enabled\s*\{[\s\S]*?if\s+config\.workspace\.trim\(\)\.is_empty\(\)/);
});

test("2026-11-07 应用内更新命令只认主窗口，更新插件的前端命令不授权给页面", () => {
  const fallback = JSON.parse(desktop("capabilities/default.json"));
  for (const command of ["app_update_status", "app_update_install"]) {
    assert.match(desktop("build.rs"), new RegExp(`"${command}"`));
    assert.ok(fallback.permissions.includes(`allow-${command.replaceAll("_", "-")}`), command);
  }
  const files = ["default", "voice-private-main", "voice-agent", "voice-mcp", "voice-music", "voice-vision"];
  for (const name of files) {
    assert.doesNotMatch(desktop(`capabilities/${name}.json`), /updater:/, `${name} 不能授权 updater 插件命令`);
  }
  const native = desktop("src/app_update.rs");
  for (const command of ["app_update_status", "app_update_install"]) {
    const body = native.match(new RegExp(`pub async fn ${command}\\b[\\s\\S]*?require_main\\(&window\\)\\?`));
    assert.ok(body, `${command} 先校验主窗口`);
  }
  assert.match(native, /device_work_in_progress\(\)/, "加工中拒绝更新");
  assert.match(native, /on_before_exit\(move \|\| crate::shutdown_desktop_services/, "Windows 安装器结束进程前走急停收尾");
});

test("VD2/VD6：测试录音主窗口 ACL、macOS 麦克风权限说明与 AI 联调与测试集中放置在记录与诊断页", () => {
  const plist = desktop("Info.plist");
  assert.match(plist, /<key>NSMicrophoneUsageDescription<\/key>/, "macOS Info.plist 必须声明麦克风权限说明");
  assert.match(plist, /用于录制本机语音测试语料/);

  assert.match(frontend("src/shared/voice/voiceApi.js"), /benchRecordingsManage: \(input\) => invokeVoice\("voice_bench_recordings_manage", \{ input \}\)/);

  const servicePanel = frontend("src/features/voice/builtin/BuiltinServicePanel.jsx");
  assert.doesNotMatch(servicePanel, /voice-debug-inject-switch/, "VD6：调试注入开关不再显示在服务页");

  const aiHub = frontend("src/features/voice/builtin/AiBenchAssistantCard.jsx");
  assert.match(aiHub, /id="ai-bench-hub"/);
  assert.match(aiHub, /title="AI 联调与测试"/);
  assert.match(aiHub, /const isBuiltin = mode === "builtin"/, "LD：语音联调子块仅在 builtin 模式下展示");
  assert.match(aiHub, /voice-debug-inject-switch/, "VD6：调试注入开关挪入 AI 联调与测试分组并保留原 id");
  assert.match(aiHub, /showConfirm\(\s*DEBUG_TEXT_INJECT_CONFIRM_TEXT/, "VD6：挪动后保留原确认弹窗");
  assert.match(aiHub, /<BenchRecordingsSection/);
  assert.match(aiHub, /<LaserBenchSection/, "LD：激光雕刻机测试子块接入 AI 联调与测试分组");
  assert.doesNotMatch(aiHub, /<VoiceAsrCorpusCard/, "识别语料已合并进完整过程记录与对话记录与排障，不在 AI 联调与测试单独展示");

  const liveTraces = frontend("src/features/voice/builtin/useChatLog.js")
    + frontend("src/features/voice/builtin/useTraceTools.js")
    + frontend("src/features/voice/builtin/ChatTraceItem.jsx")
    + frontend("src/features/voice/builtin/LiveDebugTraces.jsx");
  assert.match(liveTraces, /voiceApi\.asrCorpusManage\(/, "对话记录与排障复用主窗口受控命令读写过程记录真值、问题标记与录音");
  assert.match(liveTraces, /action:\s*"trace_mark_issue"/, "n151：标问题经主窗口 ACL 命令 voice_asr_corpus_manage 落盘");
  assert.match(liveTraces, /action:\s*"trace_unmark_issue"/, "n151：取消标记经主窗口 ACL 命令 voice_asr_corpus_manage 处理");
  assert.match(liveTraces, /showConfirm\([\s\S]*保留在回归集/, "n151：取消标记前经应用内确认框询问是否移出回归集");
  assert.match(liveTraces, /data-input-source=/);

  const page = frontend("src/pages/VoicePage.jsx");
  const serviceTab = page + frontend("src/features/voice/DiagnosticPages.jsx");
  assert.doesNotMatch(serviceTab, /AiBenchAssistantCard/, "VD6：AI 联调卡片不再放在服务标签");
  const recordsTab = serviceTab;
  assert.doesNotMatch(recordsTab, /<AiBenchAssistantCard/, "AI 联调与测试已移至 AI 中心，语音中心记录与诊断不再直接挂载");
  assert.doesNotMatch(recordsTab, /voice-ai-bench-moved/, "用户决定（2026-12-14）：不再保留“已移到 AI 中心”的提示条");
  assert.doesNotMatch(recordsTab, /key:\s*"asr-corpus"/, "VD6：识别语料不再在记录与诊断单独列一组");

  const aiCenterPage = frontend("src/pages/AiCenterPage.jsx");
  assert.match(aiCenterPage, /id="ai-tuning"/, "AI 中心包含 AI 调机分组");
  assert.match(aiCenterPage, /id="voice-group-ai-testing"/, "AI 中心包含 AI 测试与验收分组");
  assert.match(aiCenterPage, /<MachineCheckupCard/, "AI 调机挂载机器体检卡片");
  assert.match(aiCenterPage, /<AiBenchAssistantCard/, "AI 测试与验收挂载原 AI 联调与测试卡片");
  assert.match(aiCenterPage, /const builtin = useVoiceBuiltin\(\)/);
  assert.doesNotMatch(aiCenterPage, /useBuiltinStatus\(/);
  const runtime = frontend("src/features/voice/VoiceRuntimeProvider.jsx");
  assert.match(runtime, /active = enabled &&/);
  assert.match(runtime, /active && \(settings.mode === "builtin" \|\| onAdvanced\)/, "官方小智模式下只在高级页轮询本机 AI 测试状态");
  assert.match(frontend("src/features/voice/builtin/useBuiltinStatus.js"), /if \(!document.hidden\) void pollTick\(\)/);
});

test("n235：多源语音摄像头命令仅授主窗口 voice-vision capability 且固定后端来源，通知与 Info.plist 对齐", async () => {
  const vision = JSON.parse(desktop("capabilities/voice-vision.json"));
  const fallback = JSON.parse(desktop("capabilities/default.json"));
  assert.deepEqual(vision.windows, ["main"]);
  assert.deepEqual(vision.remote?.urls, ["http://127.0.0.1:*"]);
  assert.equal(Object.hasOwn(vision, "webviews"), false);

  const buildRs = desktop("build.rs");
  const libRs = desktop("src/lib.rs");
  const native = desktop("src/voice_builtin.rs");
  for (const command of [
    "voice_camera_devices",
    "voice_camera_request_permission",
    "voice_camera_test",
  ]) {
    const permission = `allow-${command.replaceAll("_", "-")}`;
    assert.ok(vision.permissions.includes(permission), `${permission} 须在 voice-vision.json 授权`);
    assert.equal(fallback.permissions.includes(permission), false, `${permission} 严禁进入 default.json`);
    assert.match(buildRs, new RegExp(`"${command}"`), `build.rs 须登记 ${command}`);
    assert.match(libRs, new RegExp(`voice_builtin::${command}\\b`), `invoke_handler 须注册 ${command}`);
    const body = fnBody(native, command);
    const guardAt = body.indexOf("require_main_window(&window)?;");
    const runAt = body.indexOf("imp::run(");
    assert.ok(guardAt > 0 && runAt > guardAt, `${command} 须在入口首行固定主窗口来源后再调用 imp::run`);
    assert.match(body, /#\[cfg\(mobile\)\]\s*let result = desktop_only\(/, `${command} 须显式处理 mobile 分支`);
  }
  // n270：旧一次性看图许可命令整套删除，长期开关通过受主窗口来源校验的 voice_local_save 保存
  assert.equal(vision.permissions.includes("allow-voice-debug-camera-view-grant"), false);
  assert.equal(fallback.permissions.includes("allow-voice-debug-camera-view-grant"), false);
  assert.doesNotMatch(buildRs, /voice_debug_camera_view_grant/);
  assert.doesNotMatch(native, /voice_debug_camera_view_grant/);
  const localSaveBody = fnBody(native, "voice_local_save");
  assert.ok(
    localSaveBody.indexOf("require_main_window(&window)?;") > 0 &&
      localSaveBody.indexOf("imp::run(") > localSaveBody.indexOf("require_main_window(&window)?;"),
    "voice_local_save 须在入口首行固定主窗口来源",
  );
  const aiBenchCard = frontend("src/features/voice/builtin/AiBenchAssistantCard.jsx");
  assert.match(aiBenchCard, /voice-debug-camera-view-switch/, "桌面主窗口卡片须提供「允许 AI 测试看照片」开关");
  assert.match(aiBenchCard, /允许 AI 测试看照片/);
  assert.match(aiBenchCard, /debug_camera_view_enabled:\s*on/);
  assert.doesNotMatch(aiBenchCard, /voice-debug-camera-view-grant-btn|debugCameraViewGrant|允许 AI 看下一张照片/);

  const plist = desktop("Info.plist");
  assert.match(plist, /用于预览连接到电脑的摄像头/);
  assert.match(plist, /；仅在你明确开启外置 USB 摄像头语音授权后，才会按语音指令临时拍一帧并立即关闭/);

  const notifyRs = desktop("src/notify.rs");
  assert.match(notifyRs, /Category::VoiceCamera\s*=>\s*"voice-camera"/);
  assert.match(notifyRs, /Category::VoiceCamera\s*=>\s*"已按语音指令用摄像头拍了一张"\.to_owned\(\)/);
  const alertsMod = await import("../src/shared/alerts/alertsState.js");
  const bodyText = alertsMod.notifyBody("voice-camera", 1);
  assert.equal(bodyText, "已按语音指令用摄像头拍了一张");
  assert.ok(bodyText.length > 0 && bodyText.length <= 24);
  assert.deepEqual(alertsMod.TARGETS.camera, { kind: "path", path: "/device/camera" });
  assert.deepEqual(alertsMod.notifyTarget("voice-camera"), alertsMod.TARGETS.camera);
});

test("C9：唤醒词卡与固件卡在不可见（收起分组或离开标签仍保持挂载）时实际清除轮询定时器、恢复可见后重开轮询", async () => {
  const [server, { default: React }] = await Promise.all([
    getViteSsrServer(),
    import("react"),
  ]);

  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;
  const prevSetInterval = globalThis.setInterval;
  const prevClearInterval = globalThis.clearInterval;

  const invoked = [];
  const activeIntervals = new Map();
  let nextTimerId = 1;

  globalThis.document = { hidden: false };
  globalThis.window = {
    __TAURI__: {
      core: {
        invoke: async (cmd) => {
          invoked.push(cmd);
          if (cmd === "voice_wakeword_status") {
            return {
              word: { text: "你好小智", command: "ni hao xiao zhi", threshold: 0.2 },
              eligible_devices: [],
              ineligible_devices: [],
            };
          }
          if (cmd === "voice_firmware_status") {
            return { firmwares: [], deliveries: [] };
          }
          return {};
        },
      },
    },
    dispatchEvent() {},
    addEventListener() {},
    removeEventListener() {},
  };
  globalThis.setInterval = (fn, ms) => {
    const id = nextTimerId++;
    activeIntervals.set(id, { fn, ms });
    return id;
  };
  globalThis.clearInterval = (id) => {
    activeIntervals.delete(id);
  };

  function createHookInstance(Component, getVisible) {
    const internals = React.__SECRET_INTERNALS_DO_NOT_USE_OR_YOU_WILL_BE_FIRED;
    const slots = [];
    const effects = [];
    let cursor = 0;

    function depsSame(a, b) {
      if (!a || !b || a.length !== b.length) return false;
      for (let i = 0; i < a.length; i += 1) {
        if (!Object.is(a[i], b[i])) return false;
      }
      return true;
    }

    const dispatcher = {
      useState(init) {
        const idx = cursor++;
        if (!(idx in slots)) slots[idx] = typeof init === "function" ? init() : init;
        const set = (up) => {
          slots[idx] = typeof up === "function" ? up(slots[idx]) : up;
        };
        return [slots[idx], set];
      },
      useRef(init) {
        const idx = cursor++;
        if (!(idx in slots)) slots[idx] = { current: init };
        return slots[idx];
      },
      useId() {
        const idx = cursor++;
        if (!(idx in slots)) slots[idx] = `:r${idx}:`;
        return slots[idx];
      },
      useCallback(fn, deps) {
        const idx = cursor++;
        const prev = slots[idx];
        if (prev && depsSame(prev.deps, deps)) return prev.fn;
        slots[idx] = { fn, deps };
        return fn;
      },
      useMemo(factory, deps) {
        const idx = cursor++;
        const prev = slots[idx];
        if (prev && depsSame(prev.deps, deps)) return prev.val;
        const val = factory();
        slots[idx] = { val, deps };
        return val;
      },
      useContext(ctx) {
        if (typeof ctx?._currentValue === "boolean") return getVisible();
        return ctx?._currentValue;
      },
      useEffect(create, deps) {
        const idx = cursor++;
        const prev = effects[idx];
        if (!prev || !depsSame(prev.deps, deps)) {
          effects[idx] = { create, deps, cleanup: prev?.cleanup, pending: true };
        }
      },
    };

    return {
      render(props = {}) {
        const prevDisp = internals.ReactCurrentDispatcher.current;
        internals.ReactCurrentDispatcher.current = dispatcher;
        try {
          cursor = 0;
          Component(props);
        } finally {
          internals.ReactCurrentDispatcher.current = prevDisp;
        }
        for (const eff of effects) {
          if (eff && eff.pending) {
            eff.pending = false;
            if (typeof eff.cleanup === "function") eff.cleanup();
            eff.cleanup = eff.create();
          }
        }
      },
      unmount() {
        for (const eff of effects) {
          if (typeof eff?.cleanup === "function") eff.cleanup();
        }
      },
    };
  }

  try {
    const [{ default: VoiceWakeWordCard }, { default: VoiceFirmwareCard }] = await Promise.all([
      server.ssrLoadModule("/src/features/voice/VoiceWakeWordCard.jsx"),
      server.ssrLoadModule("/src/features/voice/VoiceFirmwareCard.jsx"),
    ]);

    let surfaceVisible = true;
    const wakeInst = createHookInstance(VoiceWakeWordCard, () => surfaceVisible);
    const fwInst = createHookInstance(VoiceFirmwareCard, () => surfaceVisible);

    // 1. 可见态挂载：两张卡片均注册 5000ms 轮询定时器，触发节拍会实际请求状态
    wakeInst.render({});
    fwInst.render({ active: true, mode: "builtin" });
    await new Promise((r) => setTimeout(r, 10));
    assert.equal(activeIntervals.size, 2, "可见时唤醒词卡与固件卡各注册 1 个 5 秒轮询定时器");
    const countBeforeTick = invoked.length;
    for (const timer of [...activeIntervals.values()]) timer.fn();
    await new Promise((r) => setTimeout(r, 10));
    assert.equal(invoked.length, countBeforeTick + 2, "可见时定时器节拍触发唤醒词与固件状态重读");

    // 2. 切换标签或收起分组（保持组件挂载，仅 surfaceVisible 变 false）：定时器被全部清除，后台零轮询
    surfaceVisible = false;
    wakeInst.render({});
    fwInst.render({ active: false, mode: "builtin" });
    await new Promise((r) => setTimeout(r, 10));
    assert.equal(activeIntervals.size, 0, "不可见但保持挂载时必须清除全部轮询定时器");
    const countWhileHidden = invoked.length;
    for (const timer of [...activeIntervals.values()]) timer.fn();
    await new Promise((r) => setTimeout(r, 10));
    assert.equal(invoked.length, countWhileHidden, "不可见期间零后台轮询请求");

    // 3. 重新切回可见：恢复轮询定时器
    surfaceVisible = true;
    wakeInst.render({});
    fwInst.render({ active: true, mode: "builtin" });
    await new Promise((r) => setTimeout(r, 10));
    assert.equal(activeIntervals.size, 2, "重新可见后恢复两个轮询定时器");

    wakeInst.unmount();
    fwInst.unmount();
    assert.equal(activeIntervals.size, 0);
  } finally {
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
    globalThis.setInterval = prevSetInterval;
    globalThis.clearInterval = prevClearInterval;
  }
});
