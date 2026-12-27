/**
 * 语音中心的 Tauri 命令封装（技术书 §9.4.6）。命令只存在于 MOSS 桌面端；
 * 错误统一抛出带 `code` 的 Error，页面用 voiceErrorText 显示。
 */
import { markVoiceLifecycle, markVoiceUserStop, signalAlertEvent } from "./shared/alerts/alertSignals.js";
import { hasDesktopSession, isRemoteMode } from "./authSession.js";
import { voiceCenterAvailable } from "./voiceState.js";

function tauriInvoke() {
  return typeof window !== "undefined" ? window.__TAURI__?.core?.invoke : undefined;
}

/**
 * @returns {boolean}
 */
export function isVoiceCenterAvailable() {
  return voiceCenterAvailable({
    hasInvoke: Boolean(tauriInvoke()),
    desktopSession: hasDesktopSession(),
    remote: isRemoteMode(),
  });
}

export const VOICE_BUILTIN_STATUS_EVENT = "moss:voice-builtin-status";
export const VOICE_STRICT_CHANGED_EVENT = "moss:voice-strict-changed";

const BUILTIN_STATUS_COMMANDS = new Set([
  "voice_builtin_status",
  "voice_builtin_start",
  "voice_builtin_stop",
  "voice_device_set_status",
  "voice_device_rename",
  "voice_device_remove",
  "voice_local_save",
  "voice_debug_camera_view_grant",
  "voice_local_model_download",
  "voice_local_model_cancel",
  "voice_local_model_delete",
  "voice_local_laya_setup",
]);

// 会让内置语音服务启动或重启的命令：之后一小段时间服务暂时不在运行不算意外（全局提示用，融合技术书 r89）
const LIFECYCLE_COMMANDS = new Set([
  "voice_builtin_start",
  "voice_set_mode",
  "voice_save_settings",
  "voice_local_save",
]);

let liteStatusInFlight = null;
let wakewordStatusInFlight = null;
let cloneCancelRequested = false;

/**
 * @param {string} command
 * @param {Record<string, *>=} args
 * @returns {Promise<*>}
 */
export async function invokeVoice(command, args = {}) {
  const invoke = tauriInvoke();
  if (!invoke) {
    const error = new Error("语音中心仅在 MOSS 桌面端可用");
    error.code = "voice_desktop_only";
    throw error;
  }
  if (LIFECYCLE_COMMANDS.has(command)) markVoiceLifecycle();
  try {
    const res = await invoke(command, args);
    if (LIFECYCLE_COMMANDS.has(command)) markVoiceLifecycle();
    // 用户主动停止成功后，服务不在运行是预期内的，不提示“意外停止”
    if (command === "voice_builtin_stop") markVoiceUserStop();
    if (
      BUILTIN_STATUS_COMMANDS.has(command) &&
      res &&
      typeof res === "object" &&
      (Array.isArray(res.devices) || Array.isArray(res.sessions)) &&
      typeof window !== "undefined" &&
      typeof window.dispatchEvent === "function"
    ) {
      try {
        window.dispatchEvent(
          new CustomEvent(VOICE_BUILTIN_STATUS_EVENT, {
            detail: { command, status: res },
          }),
        );
      } catch {
        // 非浏览器测试环境忽略事件广播
      }
    }
    return res;
  } catch (raw) {
    const error = new Error(typeof raw === "string" ? raw : raw?.message || "操作失败");
    error.code = raw?.code || "";
    throw error;
  }
}

export const voiceApi = {
  speakerManage: (input) => invokeVoice("voice_speaker_manage", { input }),
  // NV19 长期记忆（仅私有窗口）：按 action 分发；选资料文件夹后在本机直接建立索引，路径不回传
  contextManage: (input) => invokeVoice("voice_context_manage", { input }),
  contextPickFolder: () => invokeVoice("voice_context_pick_folder"),
  firmwareStatus: () => invokeVoice("voice_firmware_status"),
  firmwareImport: () => invokeVoice("voice_firmware_import"),
  firmwareManage: async (input) => {
    // 用户自己取消推送：后端会把到期时间设为当下，先告诉提示逻辑别把随后的“到期”当成没有确认结果；
    // 若后端拒绝取消（如 409 已完成），撤回取消标记以便恢复“推送完成”或真实超时提醒
    const cancelId =
      input?.action === "cancel" && typeof input?.delivery_id === "string" && input.delivery_id ? input.delivery_id : "";
    if (cancelId) {
      signalAlertEvent({ type: "push", kind: "firmware-cancel", deliveryId: cancelId });
    }
    try {
      const result = await invokeVoice("voice_firmware_manage", { input });
      if (input?.action === "offer") {
        signalAlertEvent({ type: "push", kind: "firmware-offer", deviceId: String(input.device_id || "") });
        signalAlertEvent({ type: "watch", what: "firmware" });
      }
      return result;
    } catch (error) {
      if (cancelId) {
        signalAlertEvent({ type: "push", kind: "firmware-uncancel", deliveryId: cancelId });
      }
      throw error;
    }
  },
  // n61 设备唤醒词（仅打包私密窗口；并发请求合并为一趟 IPC）
  wakewordStatus: () => {
    if (wakewordStatusInFlight) return wakewordStatusInFlight;
    wakewordStatusInFlight = invokeVoice("voice_wakeword_status").finally(() => {
      wakewordStatusInFlight = null;
    });
    return wakewordStatusInFlight;
  },
  wakewordImportBase: () => invokeVoice("voice_wakeword_import_base"),
  wakewordManage: async (input) => {
    const result = await invokeVoice("voice_wakeword_manage", { input });
    if (input?.action === "push") {
      signalAlertEvent({ type: "push", kind: "wake", deviceId: String(input.device_id || "") });
      signalAlertEvent({ type: "watch", what: "wake" });
    }
    return result;
  },
  // USB 串口一键给小智配网写地址（仅打包私密窗口）
  usbProvision: (input) => invokeVoice("voice_usb_provision", { input }),
  // VB1/VB2 识别（ASR）录音语料采集、试听、标注与删除（仅受信任主窗口，voice-private-main.json）
  asrCorpusManage: (input) => invokeVoice("voice_asr_corpus_manage", { input }),
  // n213 对话记录（同属敏感命令 voice_asr_corpus_manage，仅主窗口）：后端搜索与翻页、统计、删单条、清空过程记录
  /** `{query, device_ids, before: {at_ms, id}, limit, plain}` → `{items, has_more, next_cursor}`；`plain` 只要文字内容（导出用）。 */
  chatLogList: (params = {}) => invokeVoice("voice_asr_corpus_manage", { input: { action: "chat_log_list", ...params } }),
  /**
   * 条数、占用、最早时间与过程记录占用；给 `retentionDays` 时附上改成这一档将删除的数量（`would_delete`）；
   * `{labels: true}` 另附全部历史的已标注真值 / 已标记问题轮数（`labels: {labeled, issues}`，要遍历标注文件，只在需要时才要）。
   */
  chatLogStats: (retentionDays, { labels = false } = {}) =>
    invokeVoice("voice_asr_corpus_manage", {
      input: {
        action: "chat_log_stats",
        ...(retentionDays === undefined || retentionDays === null ? {} : { retention_days: retentionDays }),
        ...(labels ? { labels: true } : {}),
      },
    }),
  /**
   * 桌面端导出对话记录：`{format: "json" | "markdown", query, device_ids}`。后端弹系统“另存为”框、分页读库并流式写文件，
   * 页面传不进路径也不经 IPC 搬内容；→ `{saved, count, file_name?, bytes?, cancelled?}`（没有可导出的记录时 `{saved: false, count: 0}`）。
   */
  chatLogExport: (input) => invokeVoice("voice_chat_log_export", { input }),
  chatLogDelete: (id) => invokeVoice("voice_asr_corpus_manage", { input: { action: "chat_log_delete", id } }),
  chatLogClearProcessTrace: () => invokeVoice("voice_asr_corpus_manage", { input: { action: "chat_log_clear_process_trace" } }),
  // VD2 整体测试真人录音语料保存、试听、列出与删除（仅受信任主窗口，voice-private-main.json）
  benchRecordingsManage: (input) => invokeVoice("voice_bench_recordings_manage", { input }),
  mcpStatus: () => invokeVoice("voice_mcp_status"),
  mcpSave: (input) => invokeVoice("voice_mcp_save", { input }),
  mcpDelete: (name, revision, confirmed) => invokeVoice("voice_mcp_delete", { name, revision, confirmed }),
  mcpReconnect: (name, confirmed) => invokeVoice("voice_mcp_reconnect", { name, confirmed }),
  status: () => invokeVoice("voice_status"),
  saveSettings: (settings) => invokeVoice("voice_save_settings", { settings }),
  modeChanges: (mode) => invokeVoice("voice_mode_changes", { mode }),
  setMode: (mode) => invokeVoice("voice_set_mode", { mode }),
  musicPickDirectory: () => invokeVoice("voice_music_pick_directory"),
  musicStatus: () => invokeVoice("voice_music_status"),
  musicSave: (input) => invokeVoice("voice_music_save", { input }),
  homeStatus: () => invokeVoice("voice_home_status"),
  homeSave: (input) => invokeVoice("voice_home_save", { input }),
  homeBackupExport: () => invokeVoice("voice_home_backup_export"),
  homeBackupAudit: () => invokeVoice("voice_home_backup_audit"),
  homeBackupRestore: (input) => invokeVoice("voice_home_backup_restore", { input }),
  homeTokenSave: (input) => invokeVoice("voice_home_token_save", { input }),
  homeVoiceConsent: (input) => invokeVoice("voice_home_voice_consent", { input }),
  homeApprovals: () => invokeVoice("voice_home_approvals"),
  homeApprovalCancel: (input) => invokeVoice("voice_home_approval_cancel", { input }),
  homeControlConsent: (input) => invokeVoice("voice_home_control_consent", { input }),
  homeApprovalApprove: (input) => invokeVoice("voice_home_approval_approve", { input }),
  homeDiscover: () => invokeVoice("voice_home_discover"),
  // 同一命令的另一档只读：设备清单（实体 ID、名称、分类，不含状态），只在用户点击时调用
  homeListEntities: () => invokeVoice("voice_home_discover", { input: { scope: "entities" } }),
  agentStatus: () => invokeVoice("voice_agent_status"),
  agentStop: (runId) => invokeVoice("voice_agent_stop", { runId }),
  agentSave: (input) => invokeVoice("voice_agent_save", { input }),
  visionStatus: () => invokeVoice("voice_vision_status"),
  visionSave: (input) => invokeVoice("voice_vision_save", { input }),
  visionTest: () => invokeVoice("voice_vision_test"),
  // n235 多源语音看图（仅桌面主窗口，voice-vision.json）：枚举仅外置 USB 摄像头、显式请求权限与本机试拍
  voiceCameraDevices: () => invokeVoice("voice_camera_devices"),
  voiceCameraRequestPermission: () => invokeVoice("voice_camera_request_permission"),
  voiceCameraTest: (input) => invokeVoice("voice_camera_test", { input }),
  debugCameraViewGrant: () => invokeVoice("voice_debug_camera_view_grant"),
  pluginsStatus: () => invokeVoice("voice_plugins_status"),
  pluginsSave: (input) => invokeVoice("voice_plugins_save", { input }),
  // 内置语音服务（内置语音技术书 NV1；lite=true 时跳过大体积静态 GIF 并复用环境探测短缓存）
  builtinStatus: (opts) => invokeVoice("voice_builtin_status", opts?.lite ? { lite: true } : undefined),
  /** 合并多个后台浮层的并发 lite 轮询，同一时刻只发一趟 IPC 并经 VOICE_BUILTIN_STATUS_EVENT 共享。 */
  builtinStatusLiteShared: () => {
    if (liteStatusInFlight) return liteStatusInFlight;
    liteStatusInFlight = invokeVoice("voice_builtin_status", { lite: true }).finally(() => {
      liteStatusInFlight = null;
    });
    return liteStatusInFlight;
  },
  // n68：导出语音诊断包（后端生成并脱敏，弹出系统保存框；取消时返回 {saved:false}）
  diagnosticsExport: () => invokeVoice("voice_diagnostics_export"),
  // n80：导出 Colab T4 专属联动笔记本（.ipynb）
  colabExportNotebook: () => invokeVoice("voice_colab_export_notebook"),
  builtinStart: () => invokeVoice("voice_builtin_start"),
  builtinStop: () => invokeVoice("voice_builtin_stop"),
  deviceSetStatus: (deviceId, status) => invokeVoice("voice_device_set_status", { deviceId, status }),
  deviceRename: (deviceId, name) => invokeVoice("voice_device_rename", { deviceId, name }),
  deviceRemove: (deviceId) => invokeVoice("voice_device_remove", { deviceId }),
  /** 直接向一台在线设备发即时请求（`refresh_info` / `reboot` / `set_volume` / `set_brightness` / `set_theme` / `push_preview` / `capture_photo` / `camera_frame` / `clear_camera_frame`）。 */
  deviceRequest: (deviceId, request, value = undefined) =>
    invokeVoice("voice_device_request", value === undefined ? { deviceId, request } : { deviceId, request, value }),
  /** @param {"colab" | "chain"} section */
  builtinModelsTest: (section, input) => invokeVoice("voice_builtin_models_test", { section, input }),
  // 本地模型（NV6）：下载进度在 builtinStatus().local.models 中
  // 准备并试听要跑很久（下载、安装、生成试听音频）：最终结果告诉全局提示，用户离开语音中心也能知道；用户自己取消不算失败
  managedClone: async (input) => {
    const action = input?.action;
    if (action === "cancel") cloneCancelRequested = true;
    if (action === "prepare") {
      cloneCancelRequested = false;
      signalAlertEvent({ type: "clone", outcome: "started" });
    }
    if (action === "enable") markVoiceLifecycle();
    try {
      const result = await invokeVoice("voice_managed_clone", { input });
      if (action === "enable") {
        markVoiceLifecycle();
        if (
          result &&
          typeof result === "object" &&
          (Array.isArray(result.devices) || Array.isArray(result.sessions)) &&
          typeof window !== "undefined" &&
          typeof window.dispatchEvent === "function"
        ) {
          try {
            window.dispatchEvent(new CustomEvent(VOICE_BUILTIN_STATUS_EVENT, { detail: { command: "voice_managed_clone", status: result } }));
          } catch {
            // 非浏览器测试环境忽略事件广播
          }
        }
      }
      if (action === "prepare") signalAlertEvent({ type: "clone", outcome: "done" });
      return result;
    } catch (error) {
      if (action === "enable") markVoiceLifecycle();
      if (action === "prepare" && !cloneCancelRequested && !/已取消|已有本机克隆引擎正在准备/.test(String(error?.message || ""))) {
        signalAlertEvent({ type: "clone", outcome: "failed" });
      }
      throw error;
    }
  },
  localSave: (settings) => invokeVoice("voice_local_save", { settings }),
  // `enable`：下完自动启用（n254），`speaker` 只对合成模型有意义；不传就只下载
  localDownload: async (id, { enable = false, speaker } = {}) => {
    const result = await invokeVoice("voice_local_model_download", {
      id,
      ...(enable ? { enable: true, ...(speaker === undefined ? {} : { speaker }) } : {}),
    });
    signalAlertEvent({ type: "watch", what: "models" });
    return result;
  },
  localCancel: (id) => invokeVoice("voice_local_model_cancel", { id }),
  localDelete: (id) => invokeVoice("voice_local_model_delete", { id }),
  // 本地合成模型支持的语言包、全部音色列表及本机缓存试听
  localTtsVoices: (modelId) => invokeVoice("voice_builtin_models_list", { section: "local_tts", input: { model_id: modelId } }),
  // speed / transcript 可选（2026-11-25）：设置页按未保存的语速或参考原话试一句；不传即 1.0x 并走本机缓存
  localTtsPreview: (modelId, speaker, speed, transcript) =>
    invokeVoice("voice_builtin_models_test", {
      section: "local_tts",
      input: {
        model_id: modelId,
        speaker,
        ...(speed === undefined ? {} : { speed }),
        ...(transcript === undefined ? {} : { transcript }),
      },
    }),
  // 本地离线声音克隆（Qwen3-TTS 1.7B Base）：上传参考 WAV、更新参考台词、清空参考录音
  localTtsCloneManage: (input) => invokeVoice("voice_builtin_models_test", { section: "local_tts_clone", input }),
  // 千问 / 百炼原生语音合成：上传本机录音创建复刻音色并生成试听、读取账号已复刻音色列表
  ttsVoiceClone: (input) => invokeVoice("voice_builtin_models_test", { section: "tts_clone", input }),
  ttsClonedVoices: (input) => invokeVoice("voice_builtin_models_list", { section: "tts_voices", input }),
  // 2026-11-07：自动准备 Laya 的 Python 运行环境（action: start / cancel），进度在 builtinStatus().local.laya_setup
  localLayaSetup: async (action) => {
    const result = await invokeVoice("voice_local_laya_setup", { action });
    if (action === "start") signalAlertEvent({ type: "watch", what: "models" });
    return result;
  },
  // 严格模式开关：写运行目录 .env，开与关都立即生效（n27），同步广播给常驻卡片与预览弹窗
  strictSet: async (enabled, confirmed) => {
    const res = await invokeVoice("voice_strict_set", { enabled, confirmed });
    if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
      try {
        window.dispatchEvent(
          new CustomEvent(VOICE_STRICT_CHANGED_EVENT, {
            detail: { enabled: Boolean(res?.enabled ?? enabled) },
          }),
        );
      } catch {
        // 非浏览器环境忽略
      }
    }
    return res;
  },
};
