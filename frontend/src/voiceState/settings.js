// 语音中心设置：接入点与工具开关、标签页、设置分组的脏检查与保存载荷。

import { builtinModeView } from "./devices.js";
import { localSettingsPayload } from "./localModels.js";

// ---------- NV8 接入点与工具 ----------

const ENDPOINT_LABELS = { primary: "主接入点" };

/** 接入点编号的中文名：primary → 主接入点，extra-2 → 附加接入点 2。 */
export function endpointLabel(id) {
  if (ENDPOINT_LABELS[id]) return ENDPOINT_LABELS[id];
  const match = /^extra-(\d+)$/.exec(String(id || ""));
  return match ? `附加接入点 ${match[1]}` : String(id || "接入点");
}

/** 一个接入点的状态显示：`{tone, text, detail}`。 */
export function endpointView(endpoint) {
  if (!endpoint) return { tone: "off", text: "未配置", detail: "" };
  const reconnects = Math.max(0, Number(endpoint.connections || 0) - 1);
  if (endpoint.connected) {
    const parts = [];
    if (endpoint.client) parts.push(`对方：${endpoint.client}`);
    if (reconnects > 0) parts.push(`已自动重连 ${reconnects} 次`);
    return { tone: "ok", text: "已连接", detail: parts.join(" · ") };
  }
  if (endpoint.last_error) return { tone: "bad", text: "重连中", detail: `上次断开：${endpoint.last_error}` };
  return { tone: "warn", text: "连接中", detail: "" };
}

/** 接入点 token 里的身份：`{text, expired}`；不是 JWT 时 text 为空。 */
export function identityView(identity, nowSeconds = Date.now() / 1000) {
  if (!identity || typeof identity !== "object") return { text: "", expired: false };
  const fields = identity.fields && typeof identity.fields === "object" ? identity.fields : {};
  const parts = Object.entries(fields).map(([key, value]) => `${key} ${value}`);
  const exp = Number(identity.expires_at);
  let expired = false;
  if (Number.isFinite(exp) && exp > 0) {
    expired = exp < nowSeconds;
    const date = new Date(exp * 1000).toLocaleDateString("zh-CN");
    parts.push(expired ? `已于 ${date} 过期` : `有效期至 ${date}`);
  }
  return { text: parts.join(" · "), expired };
}

/** 切换一个工具后的“关闭名单”（排序、去重）；不能关闭的工具不会进入名单。 */
export function toolSwitchPayload(tools, name, enabled) {
  const list = Array.isArray(tools) ? tools : [];
  const disabled = new Set(list.filter((tool) => tool && tool.enabled === false && tool.can_disable !== false).map((tool) => tool.name));
  const target = list.find((tool) => tool?.name === name);
  if (target && target.can_disable !== false) {
    if (enabled) disabled.delete(name);
    else disabled.add(name);
  }
  return [...disabled].sort();
}

/**
 * 内置工具卡片给人看的名字、分组和风险标签。
 * `risk`：read 只读 / file 只生成预览或文件 / confirm 会让机器动、要你确认 / stop 停止与调速（不用确认）/ desktop 控制电脑。
 */
export const TOOL_GROUPS = [
  { id: "safety", title: "检查与安全" },
  { id: "job", title: "刻字与发送" },
  { id: "tuning", title: "材料与调参" },
  { id: "voice", title: "内置语音（只在 MOSS 内置服务生效）" },
  { id: "desktop", title: "电脑控制（内置语音和严格模式下不开放）" },
  { id: "other", title: "其他" },
];

export const TOOL_RISK_LABELS = {
  read: "只读",
  file: "只生成预览",
  stop: "停止与调速",
  confirm: "会让机器动 · 要你确认",
  voice: "内置语音",
  desktop: "控制电脑",
};

export const TOOL_META = {
  check_laser_connection_tool: { label: "检查机器连接与能力", group: "safety", risk: "read", summary: "看激光机连没连上、状态，以及有效行程、能否回零、软限位和功率上限。" },
  laser_safe_action_tool: { label: "停止与机器控制", group: "safety", risk: "confirm", summary: "急停、边刻边调速度和功率不用确认；回零、设原点、移动激光头要你确认。不能关闭。" },
  laser_workflow_tool: { label: "刻字与图片：预览、发送、进度", group: "job", risk: "confirm", summary: "刻文字、图形或最近上传的图片：先生成预览弹到电脑，确认后开刻；也能查进度和预计剩余时间、取消、续刻。" },
  regenerate_text_laser_task_tool: { label: "按建议重新生成预览", group: "job", risk: "file", summary: "采用调参建议或改文字、材料后重新出预览；发送仍要你确认。" },
  material_params_tool: { label: "材料参数库", group: "tuning", risk: "read", summary: "查某种材料该用多大功率、多快速度；保存和删除只能在电脑上做。" },
  refine_laser_params_from_feedback_tool: { label: "按效果给调参建议", group: "tuning", risk: "file", summary: "你说“太焦”“太浅”后给出调整建议，不改参数、不动机器。" },
  run_calibration_grid_tool: { label: "测试矩阵", group: "tuning", risk: "confirm", summary: "刻一块不同功率×速度的小方格找最佳参数；开始刻前要你确认。" },
  select_calibration_cell_tool: { label: "保存最佳格子", group: "tuning", risk: "file", summary: "你说第几格最好，就把它的参数存进材料库。" },
  voice_timer_tool: { label: "计时提醒", group: "voice", risk: "voice", summary: "倒计时 10 秒到 3 小时，每台设备最多 5 个，到点对发起提醒的小智播报；仅存内存，重启 MOSS 或内置语音服务后清空。" },
  camera_look_tool: { label: "多源语音看图（小智 / 局域网 / 外置 USB）", group: "voice", risk: "voice", summary: "按语音指令从小智自带、局域网或选定的外置 USB 摄像头按需拍 1 帧并交给视觉模型；主机画面仅内存不存盘，绝不调用电脑内置摄像头。" },
  open_app_tool: { label: "打开电脑应用", group: "desktop", risk: "desktop", summary: "打开浏览器、微信等应用或网址。" },
  command_execution_tool: { label: "执行终端命令（开发者）", group: "desktop", risk: "desktop", summary: "只在开发者模式出现。" },
};

/** 工具按分组排好，未登记的工具放进“其他”，用后端给的说明；内置语音与严格模式下隐藏永不开放的电脑控制组，非内置链路隐藏仅内置语音工具。 */
export function groupedTools(tools, { hideDesktop = false, hideBuiltinOnly = false } = {}) {
  const list = Array.isArray(tools) ? tools : [];
  return TOOL_GROUPS.map((group) => ({
    ...group,
    tools: list
      .map((tool) => {
        const meta = TOOL_META[tool.name];
        return {
          ...tool,
          label: meta?.label || tool.name,
          group: meta?.group || "other",
          risk: meta?.risk || "",
          summary: meta?.summary || tool.description || "",
        };
      })
      .filter((tool) => !hideDesktop || (tool.group !== "desktop" && !tool.voice_hidden))
      .filter((tool) => !hideBuiltinOnly || !tool.builtin_only)
      .filter((tool) => tool.group === group.id),
  })).filter((group) => group.tools.length > 0);
}

/** 工具调用统计的简短文字。 */
export function toolStatText(tool) {
  const calls = Number(tool?.calls || 0);
  if (!calls) return "本次运行未调用";
  const parts = [`调用 ${calls} 次`];
  if (tool.failures) parts.push(`失败 ${tool.failures}`);
  if (tool.denied) parts.push(`拒绝 ${tool.denied}`);
  return parts.join(" · ");
}

/** 新增附加接入点前的校验；通过时返回空字符串。 */
export function extraEndpointError(url, endpoints = [], max = 4) {
  const value = String(url || "").trim();
  if (!value) return "请填写接入点地址";
  if (!/^wss?:\/\//.test(value) || value.includes("<") || /\s/.test(value)) return "接入点必须以 ws:// 或 wss:// 开头，且不含占位符";
  const extras = (Array.isArray(endpoints) ? endpoints : []).filter((endpoint) => String(endpoint?.id || "").startsWith("extra-"));
  if (extras.length >= max) return `附加接入点最多 ${max} 个`;
  return "";
}

// ---------- 语音中心分组与保存（UI-3，技术书 §9.5.1 r15） ----------

/**
 * 页面标签。**当前链路用不到的部分不渲染**（2026-10-18 用户决定）；切标签不会丢失未保存的填写。
 * n69（2026-11-07 用户决定“完整整理”）：“唤醒词与音量”并入“设备”，“设备与工具”改名“设备”，内置工具移到“扩展”。
 */
export const VOICE_TABS = [
  { key: "service", label: "服务" },
  { key: "devices", label: "设备" },
  { key: "models", label: "模型" },
  { key: "features", label: "扩展" },
  { key: "privacy", label: "隐私与家居" },
  { key: "records", label: "记录与诊断" },
];

/** 已取消的旧标签 → 新位置（记住的标签或跳转目标仍指向旧标签时使用）。 */
const LEGACY_VOICE_TABS = { wake: "devices" };

/** 把记住的 / 外部传来的标签 key 换成现有标签；不认识的返回空串。 */
export function normalizeVoiceTab(key) {
  const value = LEGACY_VOICE_TABS[key] || key;
  return VOICE_TABS.some((item) => item.key === value) ? value : "";
}

/**
 * 当前链路要显示的标签（2026-10-18 / 2026-11-02 用户决定）：
 * - 官方链路的模型在小智控制台配置，不显示“模型”标签（2026-11-17 删除自建链路后，“模型”只属于内置链路）；
 * - “隐私与家居”四项（对话记忆、信息服务、声纹、家居）均挂在 MOSS 内置语音会话上，只在 `builtin` 链路显示。
 */
export function voiceTabsFor(mode) {
  return VOICE_TABS.filter((item) => {
    if (item.key === "models" && mode !== "builtin") return false;
    if (item.key === "privacy" && mode !== "builtin") return false;
    return true;
  });
}

/**
 * 右上角偏好设置是否显示“OpenRouter · Jev 判断服务”（加工反馈判断，`/api/jev`）。
 * 2026-11-26 用户决定（取代 2026-11-15 的 r32）：桌面端的语音与 AI 配置只留「语音中心」一个入口——
 * 内置链路在“模型 → Jev”，官方链路在“服务”标签的 Jev 卡片；偏好设置只在没有语音中心的网页 / 手机环境显示。
 */
export function preferencesShowJev({ hasVoiceCenter }) {
  return !hasVoiceCenter;
}

/** Jev 判断服务折叠标题上的当前值摘要。 */
export function jevSettingsSummary({ enabled, maskedKey }) {
  if (!enabled) return maskedKey ? "未启用（已存密钥）" : "未启用";
  return maskedKey ? `已启用 · ${maskedKey}` : "已启用 · 未配密钥";
}

/** 语音链路名称（2026-11-17 删除自建服务端链路，只剩这两条）。 */
export const VOICE_MODE_LABEL = { official: "官方小智", builtin: "MOSS 内置服务" };

/**
 * 链路与服务端设置拆成独立保存的分组：每组只提交自己的字段（后端按字段合并，见 center.rs save_settings）。
 * `secret` 字段带令牌，不回填；填了才算改动，留空表示不改。
 */
export const SETTINGS_GROUPS = {
  official: { mode: "official", title: "官方接入点", keys: ["official_mcp_endpoint"], secret: ["official_mcp_endpoint"] },
  builtinPorts: { mode: "builtin", title: "内置服务端口", keys: ["builtin_ws_port", "builtin_http_port"], secret: [] },
  // n71（2026-11-08）：常连模式（MQTT + 加密 UDP），默认关
  builtinMqtt: { mode: "builtin", title: "常连模式（实验）", keys: ["builtin_mqtt_enabled", "builtin_mqtt_port", "builtin_udp_port"], secret: [] },
};

const PORT_KEYS = new Set(["builtin_ws_port", "builtin_http_port", "builtin_mqtt_port", "builtin_udp_port"]);
const BOOL_KEYS = new Set(["builtin_mqtt_enabled"]);

/** 表单值与已保存值逐项比较（都按去首尾空白的字符串比较）；`keys` 缺省为两边字段的并集。 */
export function formDirty(baseline, form, keys) {
  if (!baseline || !form) return false;
  return (keys || [...new Set([...Object.keys(baseline), ...Object.keys(form)])]).some((key) => String(form[key] ?? "").trim() !== String(baseline[key] ?? "").trim());
}

/**
 * 设置分组保存后按钮旁的生效说明。`reconnected` 取自后端返回（center.rs save_settings），
 * 只在真的重新发起了连接时才说“正在重新连接”；是否连上看页面顶部的连接状态。
 */
export function settingsSaveEffect(group, reconnected) {
  if (group === "builtinPorts") return "重启内置服务后生效";
  if (group === "builtinMqtt") return "重启内置服务后生效；小智要再重启一次才会换连接方式";
  return reconnected ? "正在重新连接小智" : "接入点未变，没有重新连接";
}

/** 某个设置分组是否有未保存的改动。 */
export function settingsGroupDirty(group, form, baseline) {
  const spec = SETTINGS_GROUPS[group];
  if (!spec || !form) return false;
  const plain = spec.keys.filter((key) => !spec.secret.includes(key));
  return spec.secret.some((key) => String(form[key] || "").trim() !== "") || formDirty(baseline, form, plain);
}

/** 某个设置分组的保存内容：只含本组字段，端口转为数字，带令牌的字段留空时不提交。 */
export function settingsGroupPayload(group, form) {
  const spec = SETTINGS_GROUPS[group];
  const payload = {};
  for (const key of spec.keys) {
    const value = String(form[key] ?? "").trim();
    if (spec.secret.includes(key)) {
      if (value) payload[key] = value;
    } else if (BOOL_KEYS.has(key)) {
      payload[key] = value === "true";
    } else if (PORT_KEYS.has(key)) {
      const port = Number(value);
      payload[key] = Number.isFinite(port) ? port : 0;
    } else {
      payload[key] = value;
    }
  }
  return payload;
}

/**
 * 本地模型设置拆成两组分别保存：模型选择与对话体验。
 * n69（2026-11-07）：`screen_card_style` 只在“设备 › 副屏预览”点选即存，`jev_filter_enabled` 只由“模型”标签顶部第 3 栏切换，
 * 两者都不再属于对话体验组的草稿与保存载荷（避免两处编辑同一个键）。
 */
export const LOCAL_MODEL_KEYS = ["vad", "vad_model", "kws", "kws_model", "asr", "asr_model", "tts", "tts_model", "tts_speaker", "tts_speed", "mirror"];
export const EXPERIENCE_KEYS = [
  "read_only_shortcuts",
  "asr_beam_search",
  "job_done_announce",
  "ignore_bystanders",
  "llm_fast_reply",
  "wait_cue_style",
  "screen_preview_sync",
  "persona_style",
  "persona_prompt",
  "custom_personas",
  "persona_risk_notes",
  "asr_homophone_fix",
  "custom_asr_corrections",
  "custom_tts_readings",
  "barge_in_mode",
  "barge_in_ms",
  "custom_hotwords",
];

/**
 * Jev 细项（n213 ④：并进“模型”标签的 Jev 组，勾选即生效，不再随对话体验保存）。
 * “快捷查询”`read_only_shortcuts` 仍在对话体验，口语快答只在它开着时有用。
 */
export const JEV_DETAIL_KEYS = ["jev_unfinished_hold", "jev_fast_route", "jev_tool_prune", "jev_memory_filter"];

/** 只取草稿中本组字段，其余用已保存的值，避免保存一组时顺带提交另一组未保存的改动。 */
export function mergeGroup(baseline, draft, keys) {
  const next = { ...baseline };
  for (const key of keys) next[key] = draft[key];
  return next;
}

/**
 * 外部渠道（如顶部 5 栏下拉框或 Jev 模型卡片）保存后刷新 baseline 时：
 * 仅保留用户在当前分组草稿中相对上一次 baseline 真实手动改动过的字段，其余未改动字段自动跟随新 baseline。
 */
export function syncLocalDraft(prevBaseline, nextBaseline, currentDraft, keys) {
  const prev = prevBaseline || nextBaseline;
  const next = { ...nextBaseline };
  for (const key of keys) {
    if (currentDraft && currentDraft[key] !== prev[key]) {
      next[key] = currentDraft[key];
    }
  }
  return next;
}

/** 仅提取本分组相对当前已保存 baseline 真正改动的键值作为局部保存载荷，防止跨组旧草稿覆盖外部刚切换的开关。 */
export function localGroupPatch(baseline, draft, keys) {
  const basePayload = localSettingsPayload(baseline);
  const mergedPayload = localSettingsPayload(mergeGroup(baseline, draft, keys));
  const patch = {};
  for (const key of keys) {
    if (JSON.stringify(mergedPayload[key]) !== JSON.stringify(basePayload[key])) {
      patch[key] = mergedPayload[key];
    }
  }
  return Object.keys(patch).length > 0 ? patch : Object.fromEntries(keys.map((k) => [k, mergedPayload[k]]));
}

function clock(at) {
  return at.toLocaleTimeString("zh-CN", { hour12: false });
}

/** 保存成功后按钮旁的一行结果：保存了什么、几点、什么时候生效。 */
export function savedNoteText(target, effect, at = new Date()) {
  return [`已保存${target}`, clock(at), effect].filter(Boolean).join(" · ");
}

/** 保存成功后按钮旁的生效说明：后端热应用即写“已立即生效”，否则按是否重启给出提示。 */
export function restartEffect(next) {
  if (next?.hot_applied) return "已立即生效，无需重启";
  const mode = builtinModeView(next);
  return next?.restarted ? `内置服务已重启（${mode.text}模式）` : `下次启动内置服务时生效（${mode.text}模式）`;
}

/** 有未保存改动的分组所在的标签（显示标签上的提示点）。`dirty` 为 {分组 id: 标签 key}。 */
export function dirtyTabs(dirty) {
  return new Set(Object.values(dirty || {}).filter(Boolean));
}

// ---------- n235 语音多源看图（BuiltinVoiceCameras） ----------

export const VOICE_CAMERA_SOURCES = Object.freeze(["xiaozhi", "lan", "usb"]);

export const VOICE_CAMERA_SOURCE_LABELS = Object.freeze({
  xiaozhi: "小智自带摄像头",
  lan: "局域网摄像头",
  usb: "外置 USB 摄像头",
});

export const VOICE_CAMERA_DEFAULT_OPTIONS = Object.freeze([
  { value: "ask", label: "每次口头询问（推荐）" },
  { value: "xiaozhi", label: "小智自带摄像头" },
  { value: "lan", label: "局域网摄像头" },
  { value: "usb", label: "外置 USB 摄像头" },
]);

const VALID_VOICE_CAMERA_SOURCES = new Set(VOICE_CAMERA_SOURCES);
const VALID_VOICE_CAMERA_DEFAULTS = new Set(["ask", ...VOICE_CAMERA_SOURCES]);
export const MAX_VOICE_CAMERA_ALLOWED_DEVICES = 32;

export const VOICE_CAMERA_DEFAULTS = Object.freeze({
  lan_enabled: false,
  usb_enabled: false,
  usb_device_id: "",
  usb_device_name: "",
  default_source: "ask",
  auto_fallback_unavailable: false,
  priority_order: [...VOICE_CAMERA_SOURCES],
  allowed_devices: "",
});

/** 归一化 `default_source` 枚举（对齐 Rust `VoiceCameraDefault`）。 */
export function normalizeVoiceCameraDefault(raw) {
  const value = String(raw || "").trim();
  return VALID_VOICE_CAMERA_DEFAULTS.has(value) ? value : "ask";
}

/** 归一化 3 项镜头优先级顺序（去重并补齐缺省来源，保持原序）。 */
export function normalizeVoiceCameraPriority(raw) {
  const list = Array.isArray(raw) ? raw : [];
  const out = [];
  for (const item of list) {
    const key = String(item || "").trim();
    if (VALID_VOICE_CAMERA_SOURCES.has(key) && !out.includes(key)) {
      out.push(key);
    }
  }
  for (const fallback of VOICE_CAMERA_SOURCES) {
    if (!out.includes(fallback)) out.push(fallback);
  }
  return out;
}

/** 上移或下移某项镜头优先级。 */
export function moveVoiceCameraPriority(order, index, delta) {
  const list = normalizeVoiceCameraPriority(order);
  const target = index + delta;
  if (index < 0 || index >= list.length || target < 0 || target >= list.length) return list;
  const next = [...list];
  [next[index], next[target]] = [next[target], next[index]];
  return next;
}

/** 解析允许调用主机摄像头的小智设备白名单（支持数组或逗号/换行分隔文本；去空、去重，不静默截断，超限时由校验函数报错）。 */
export function parseVoiceCameraAllowedDevices(raw) {
  const tokens = Array.isArray(raw)
    ? raw.map((item) => String(item ?? ""))
    : String(raw ?? "").split(/[,，\r\n]+/);
  const out = [];
  const seen = new Set();
  for (const item of tokens) {
    const trimmed = item.trim();
    if (!trimmed || seen.has(trimmed)) continue;
    seen.add(trimmed);
    out.push(trimmed);
  }
  return out;
}

/** 校验多源摄像头表单的设备白名单（超过上限 32 台或含控制字符时返回明确中文错误，不静默截断）。 */
export function voiceCameraAllowedDevicesError(raw) {
  const list = parseVoiceCameraAllowedDevices(raw);
  if (list.length > MAX_VOICE_CAMERA_ALLOWED_DEVICES) {
    return `允许调用摄像头的小智设备白名单最多填写 ${MAX_VOICE_CAMERA_ALLOWED_DEVICES} 台（当前已填 ${list.length} 台），请精简后再保存`;
  }
  for (const item of list) {
    if (item.length > 128 || [...item].some((ch) => {
      const code = ch.charCodeAt(0);
      return code < 32 || code === 127;
    })) {
      return "允许调用摄像头的设备编号格式无效或过长";
    }
  }
  return "";
}

/** 从 `vision_status` 响应中安全提取 `voice_cameras` 配置对象（缺省返回空对象）。 */
export function extractVoiceCamerasConfig(visionStatus) {
  const fromSettings = visionStatus?.settings?.voice_cameras;
  if (fromSettings && typeof fromSettings === "object") return fromSettings;
  const top = visionStatus?.voice_cameras;
  if (top && typeof top === "object") {
    if (top.settings && typeof top.settings === "object") return top.settings;
    if ("lan_enabled" in top || "usb_enabled" in top || "default_source" in top) return top;
  }
  return {};
}

/** 从 `vision_status` 响应中安全提取主机摄像头只读状态（`lan_status` / `usb_permission` / `last_host_frame`）。 */
export function extractVoiceCameraStatus(visionStatus) {
  const top = visionStatus && typeof visionStatus === "object" ? visionStatus : {};
  const nested = top.voice_cameras && typeof top.voice_cameras === "object" ? top.voice_cameras : {};
  const rawLan = top.lan_status ?? nested.lan_status ?? null;
  const rawPerm = top.usb_permission ?? nested.usb_permission ?? "";
  const rawFrame = top.last_host_frame ?? nested.last_host_frame ?? null;
  return {
    lanStatus: rawLan && typeof rawLan === "object" ? rawLan : null,
    usbPermission: typeof rawPerm === "string" ? rawPerm : "",
    lastHostFrame: rawFrame && typeof rawFrame === "object" ? rawFrame : null,
  };
}

/** 将后端 `BuiltinVoiceCameras` 转为受控表单状态。 */
export function voiceCamerasForm(raw) {
  const src = raw && typeof raw === "object" ? raw : {};
  const allowedList = parseVoiceCameraAllowedDevices(src.allowed_devices);
  return {
    lan_enabled: Boolean(src.lan_enabled),
    usb_enabled: Boolean(src.usb_enabled),
    usb_device_id: String(src.usb_device_id || "").trim(),
    usb_device_name: String(src.usb_device_name || "").trim(),
    default_source: normalizeVoiceCameraDefault(src.default_source),
    auto_fallback_unavailable: Boolean(src.auto_fallback_unavailable),
    priority_order: normalizeVoiceCameraPriority(src.priority_order),
    allowed_devices: typeof src.allowed_devices === "string" ? src.allowed_devices : allowedList.join(", "),
  };
}

/** 将表单状态转为严格对齐 Rust `BuiltinVoiceCameras` 的保存载荷。 */
export function voiceCamerasPayload(form) {
  const src = form && typeof form === "object" ? form : {};
  const autoFallback = Boolean(src.auto_fallback_unavailable);
  return {
    lan_enabled: Boolean(src.lan_enabled),
    usb_enabled: Boolean(src.usb_enabled),
    usb_device_id: String(src.usb_device_id || "").trim(),
    usb_device_name: String(src.usb_device_name || "").trim(),
    default_source: normalizeVoiceCameraDefault(src.default_source),
    auto_fallback_unavailable: autoFallback,
    priority_order: autoFallback ? normalizeVoiceCameraPriority(src.priority_order) : [],
    allowed_devices: parseVoiceCameraAllowedDevices(src.allowed_devices),
  };
}

/** 比较两份多源摄像头表单是否有实际保存差异。 */
export function voiceCamerasDirty(savedForm, draftForm) {
  if (!savedForm || !draftForm) return false;
  return JSON.stringify(voiceCamerasPayload(savedForm)) !== JSON.stringify(voiceCamerasPayload(draftForm));
}

/**
 * 严格按 `is_external_usb === true` 拆分本机摄像头设备：
 * 仅明确确认为外置 USB 的设备允许进入可选下拉；内置/虚拟/未知归属全部归入只读排除说明。
 */
export function partitionExternalUsbDevices(devices) {
  const list = Array.isArray(devices) ? devices : [];
  const external = [];
  const excluded = [];
  for (const dev of list) {
    if (!dev || typeof dev !== "object") continue;
    const id = String(dev.id || "").trim();
    if (!id) continue;
    const name = String(dev.name || "").trim() || id;
    const kind = String(dev.kind || "").trim();
    const transportDetail = typeof dev.transport_detail === "string" ? dev.transport_detail.trim() : "";
    const item = {
      id,
      name,
      kind,
      is_external_usb: dev.is_external_usb === true,
      transport_detail: transportDetail,
    };
    if (item.is_external_usb === true) external.push(item);
    else excluded.push(item);
  }
  return { external, excluded };
}

/** 系统摄像头权限状态的中文提示与引导。 */
export function voiceCameraPermissionView(permission) {
  switch (String(permission || "").trim()) {
    case "authorized":
      return { tone: "ok", text: "已授予系统摄像头权限", guide: "" };
    case "not_determined":
      return {
        tone: "warn",
        text: "尚未授予系统摄像头权限",
        guide: "语音调用绝不主动弹系统授权框；请点「授权并测试拍一张」，在系统弹窗中允许访问。",
      };
    case "denied":
      return {
        tone: "bad",
        text: "系统摄像头权限已被拒绝",
        guide: "请到系统隐私设置中允许 MOSS 访问摄像头（macOS：系统设置 › 隐私与安全性 › 摄像头；Windows：设置 › 隐私和安全性 › 摄像头），完成后再点刷新。",
      };
    case "restricted":
      return {
        tone: "bad",
        text: "系统摄像头权限受限",
        guide: "当前系统策略限制了摄像头访问，请在系统限制中放行后再试。",
      };
    case "unsupported":
      return {
        tone: "off",
        text: "当前系统不支持原生外置 USB 抓拍",
        guide: "仅 macOS 与 Windows 桌面端支持外置 USB 摄像头后台抓拍。",
      };
    default:
      return { tone: "off", text: "", guide: "" };
  }
}

/** 局域网 MJPEG 摄像头当前就绪状态展示。 */
export function voiceCameraLanStatusView(lanStatus) {
  if (!lanStatus || typeof lanStatus !== "object") {
    return { tone: "off", text: "未读取状态", detail: "" };
  }
  if (!lanStatus.configured) {
    return {
      tone: "off",
      text: "未配置",
      detail: "请先在左侧「摄像头 → 局域网视频」填写并保存 MJPEG 视频流地址。",
    };
  }
  if (lanStatus.ready) {
    return { tone: "ok", text: "已就绪", detail: "" };
  }
  return {
    tone: "warn",
    text: "暂不可用",
    detail: String(lanStatus.reason || "局域网摄像头当前不可用，请检查地址与局域网连接。"),
  };
}

/** 将 `vision_status.last_host_frame` 格式化为直白单行回显文案；无合法来源时返回空串。 */
export function voiceCameraLastFrameText(lastHostFrame) {
  if (!lastHostFrame || typeof lastHostFrame !== "object") return "";
  const sourceTag = String(lastHostFrame.source_tag || "").trim();
  const sourceLabel =
    sourceTag === "voice_usb"
      ? "外置 USB 摄像头"
      : sourceTag === "voice_lan"
        ? "局域网摄像头"
        : "";
  if (!sourceLabel) return "";
  const deviceName = String(lastHostFrame.device_name || "").trim();
  const atMs = Number(lastHostFrame.at_ms);
  const timeText =
    Number.isFinite(atMs) && atMs > 0
      ? new Date(atMs).toLocaleTimeString("zh-CN", {
          hour12: false,
          hour: "2-digit",
          minute: "2-digit",
          second: "2-digit",
        })
      : "";
  const width = Number(lastHostFrame.width);
  const height = Number(lastHostFrame.height);
  const sizeText = Number.isFinite(width) && width > 0 && Number.isFinite(height) && height > 0 ? `${width} × ${height}` : "";
  const details = [timeText, sizeText].filter(Boolean).join("，");
  const fromPart = deviceName && deviceName !== sourceLabel ? `${sourceLabel} · ${deviceName}` : sourceLabel;
  return `最近一次语音抓拍：来自${fromPart}${details ? `（${details}）` : ""}`;
}
