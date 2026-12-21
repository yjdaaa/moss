// 本地模型：下载状态、本地设置表单与载荷、视觉看图来源与 Colab T4 联动。

import { canonicalPersonaStyle, experienceSettingsError, normalizeWaitCueStyle, parseAsrCorrectionLine, parseCustomPersonas, parseTtsReadingLine } from "./experience.js";
import { canonicalLocalJevModel } from "./jev.js";

/** 字节数显示为 MB（保留 1 位小数，小于 1 MB 显示 KB）。 */
export function formatBytes(bytes) {
  const value = Number(bytes) || 0;
  if (value < 1024 * 1024) return `${Math.max(1, Math.round(value / 1024))} KB`;
  return `${(value / 1024 / 1024).toFixed(1)} MB`;
}

/** 本地模型一行的状态与可用操作（NV6）。 */
export function localModelView(model) {
  const progress = model?.progress;
  if (progress?.state === "downloading") {
    const percent = progress.total > 0 ? Math.min(100, Math.floor((progress.done / progress.total) * 100)) : 0;
    return { text: `下载中 ${percent}%`, tone: "info", percent, canDownload: false, canCancel: true, canDelete: false };
  }
  // 2026-11-07：OneJev 先准备三档共用的推理引擎；多档同时下载时后来的排队等待
  if (progress?.state === "preparing_runtime") {
    const percent = progress.total > 0 ? Math.min(100, Math.floor((progress.done / progress.total) * 100)) : 0;
    return { text: `准备推理引擎 ${percent}%`, tone: "info", percent, canDownload: false, canCancel: true, canDelete: false };
  }
  if (progress?.state === "waiting_runtime") return { text: "等待推理引擎", tone: "info", percent: 0, canDownload: false, canCancel: true, canDelete: false };
  if (progress?.state === "verifying") return { text: "校验中", tone: "info", percent: 100, canDownload: false, canCancel: true, canDelete: false };
  if (progress?.state === "installing") return { text: "安装中", tone: "info", percent: 100, canDownload: false, canCancel: true, canDelete: false };
  if (model?.runtime_missing) return { text: "缺少推理组件", detail: progress?.state === "failed" ? progress.message : "", tone: "bad", percent: null, canDownload: false, canCancel: false, canDelete: true };
  if (model?.installed) return { text: "已安装", tone: "ok", percent: null, canDownload: false, canCancel: false, canDelete: true };
  if (progress?.state === "failed") {
    return { text: "下载失败", detail: progress.message || "未知原因", tone: "bad", percent: null, canDownload: true, canCancel: false, canDelete: false };
  }
  if (progress?.state === "cancelled") return { text: "已取消", tone: "off", percent: null, canDownload: true, canCancel: false, canDelete: false };
  return { text: "未下载", tone: "off", percent: null, canDownload: true, canCancel: false, canDelete: false };
}

function formatElapsed(secs) {
  const total = Math.max(0, Math.floor(Number(secs) || 0));
  const m = Math.floor(total / 60);
  const sec = String(total % 60).padStart(2, "0");
  return `${m}:${sec}`;
}

/**
 * Laya 运行环境自动准备的显示（2026-11-07）：`setup` 为 `local.laya_setup`，`env` 为 `local.laya_env`。
 * 返回 null 表示无需显示；`canStart` 时显示“准备运行环境 / 重新准备环境”按钮。
 */
export function layaSetupView(setup, env) {
  const state = setup?.state || "idle";
  const ready = Boolean(env?.ready);
  const retryLabel = ready ? "重新准备环境" : "准备运行环境";
  if (state === "running") {
    const step = setup.steps ? `第 ${setup.step || 0}/${setup.steps} 步 · ` : "";
    return {
      tone: "info",
      text: `正在准备 Laya 运行环境：${step}${setup.stage || ""}（已用时 ${formatElapsed(setup.elapsed_secs)}）`,
      detail: setup.detail || "",
      canStart: false,
      canCancel: true,
      startLabel: retryLabel,
    };
  }
  if (state === "failed") {
    return { tone: "bad", text: `Laya 运行环境准备失败：${setup.message || "未知原因"}`, detail: (setup.log || []).slice(-3).join("\n"), canStart: true, canCancel: false, startLabel: "重试准备环境" };
  }
  if (state === "cancelled") return { tone: "off", text: "已取消准备 Laya 运行环境", detail: "", canStart: true, canCancel: false, startLabel: retryLabel };
  if (state === "done") return { tone: "ok", text: setup.summary || "Laya 运行环境已准备好", detail: "", canStart: ready && env?.accelerator === "cpu", canCancel: false, startLabel: retryLabel };
  if (!ready) return { tone: "warn", text: env?.summary || "尚未准备 Laya 运行环境", detail: "", canStart: true, canCancel: false, startLabel: retryLabel };
  // 已就绪但只能用 CPU（如装好显卡驱动之前准备的）：允许重新准备以换成 CUDA
  return env?.accelerator === "cpu" && env?.managed ? { tone: "ok", text: env.summary, detail: "", canStart: true, canCancel: false, startLabel: retryLabel } : null;
}

// 2026-11-07：本地 Jev（OneJev / Laya）实际运行情况。后台启动失败、推理进程意外退出时说明原因，
// 不再出现“看着开着、实际每轮都被跳过”；云端模型与未下载时不显示。
export function localJevRuntimeView(runtime) {
  if (!runtime || runtime.state === "cloud" || runtime.state === "not_installed") return null;
  const accel = runtime.accelerator ? `（${runtime.accelerator}）` : "";
  const notice = runtime.notice || "";
  switch (runtime.state) {
    case "ready":
      return { tone: notice ? "warn" : "ok", text: `本地 Jev 已就绪${accel}`, detail: notice };
    case "starting":
      return { tone: "info", text: "本地 Jev 正在加载模型，加载完成前语音筛选会先跳过", detail: notice };
    case "failed":
      return { tone: "bad", text: `本地 Jev 启动失败：${runtime.error || "未知原因"}`, detail: notice };
    case "stopped":
      return { tone: "warn", text: "本地 Jev 未在运行：重新保存设置或重启语音服务即可拉起", detail: notice };
    case "idle":
      return notice ? { tone: "off", text: "本地 Jev 未启用（语音筛选与加工反馈都关闭时不占内存）", detail: notice } : null;
    default:
      return null;
  }
}

const LOCAL_BUSY_STATES = new Set(["downloading", "preparing_runtime", "waiting_runtime", "verifying", "installing"]);

/**
 * 叠加功能缺前提时的提示（n130 / n181）：命令词抗噪跑在本地判停上；
 * 传入 `models` 时若已开启某插件但对应模型尚未下载，也提前写明需下载后生效。前提满足或不是这类功能时返回空串。
 */
export function localAddonPrereqNote(kind, form, models = null) {
  if (kind === "kws" && !form?.vad) return "当前“拾音判停”没用本地模型，勾上也不生效：请先在上方切换一个本地判停引擎";
  if (form?.[kind] && Array.isArray(models)) {
    const selectedId = form?.[`${kind}_model`];
    const target = models.find((m) => m.kind === kind && m.id === selectedId) || models.find((m) => m.kind === kind);
    if (target && !target.installed) {
      return `“${target.label}”尚未下载，当前暂不生效：请先在下方表格点「下载」，安装完成后重新勾选或重启服务生效`;
    }
  }
  return "";
}

/** 跑在 audio.cpp 上的 Qwen3-TTS 1.7B Base 离线声音克隆模型（n131）。 */
export function isAudioCppTtsModel(model) {
  return model?.engine === "audio_cpp_tts" || model?.id === "qwen3_tts_1_7b_clone";
}

/** 跑在 speech.cpp 上的 Qwen3-TTS（0.6B / 1.7B 共用同一运行时，n126）。 */
export function isSpeechTtsModel(model) {
  if (isAudioCppTtsModel(model)) return false;
  return model?.engine === "speech_cpp_tts" || /^qwen3_tts_/.test(String(model?.id || ""));
}

const IN_USE_KIND_LABEL = { vad: "拾音判停", kws: "命令词抗噪", asr: "语音识别", tts: "语音合成" };

/** 这个本地模型是否正被已保存的设置选用（判停 / 命令词 / 识别 / 合成开着且选的就是它）；返回类别名，没在用返回空串。 */
export function localModelInUseLabel(model, savedForm) {
  const kind = model?.kind;
  if (!savedForm || !IN_USE_KIND_LABEL[kind]) return "";
  return savedForm[kind] && savedForm[`${kind}_model`] === model.id ? IN_USE_KIND_LABEL[kind] : "";
}

/**
 * 删除本地模型前的确认文字：说明正在使用与会一并删除的附带文件（2026-11-07）。
 * `savedForm` 为已保存的本地设置（localSettingsForm 的结果），传入后会提示“正在使用”。
 */
export function localModelDeleteText(model, models, local, savedForm = null) {
  const label = model?.label || model?.id || "";
  const inUse = localModelInUseLabel(model, savedForm);
  let extra = inUse ? `它正在用于${inUse}，删除后这项功能无法使用，直到重新下载或换用别的模型。` : "";
  if (model?.id === "laya_multilingual" && local?.laya_env?.managed) {
    extra += "会同时删除 MOSS 自动创建的 Laya Python 运行环境（含 PyTorch，可能有几 GB），下次使用时重新准备。";
  } else if (isAudioCppTtsModel(model)) {
    const otherAudioCpp = (Array.isArray(models) ? models : []).some(
      (item) => isAudioCppTtsModel(item) && item.id !== model.id && (item.installed || LOCAL_BUSY_STATES.has(item.progress?.state)),
    );
    if (!otherAudioCpp) extra += "会同时删除 MOSS 自动下载的声音克隆推理引擎 audio.cpp（已上传的参考录音会保留）。";
  } else if (isSpeechTtsModel(model)) {
    const otherSpeech = (Array.isArray(models) ? models : []).some(
      (item) => isSpeechTtsModel(item) && item.id !== model.id && (item.installed || LOCAL_BUSY_STATES.has(item.progress?.state)),
    );
    if (!otherSpeech) extra += "会同时删除 MOSS 自动下载的语音推理引擎 speech。";
  } else if (model?.kind === "jev" && model?.id !== "laya_multilingual") {
    const otherOneJev = (Array.isArray(models) ? models : []).some(
      (item) => item.kind === "jev" && item.id !== "laya_multilingual" && item.id !== model.id && (item.installed || LOCAL_BUSY_STATES.has(item.progress?.state)),
    );
    if (!otherOneJev) extra += "这是最后一档 OneJev，会同时删除 MOSS 下载的推理引擎 llama-server。";
  } else if (model?.kind === "font") {
    extra += "删除后已装日常字库的小智遇到生僻字、繁体字或日韩泰阿文字将不再动态补字（基础界面仍由内置 6,845 字常用字库兜底）。";
  }
  return `删除本地模型“${label}”？${extra}需要时可以重新下载。`;
}

/** 本地模型的五个类别与默认模型（判停 / 识别 / 合成由顶部下拉框控制；命令词抗噪在本地模型表按需开启）。 */
export const LOCAL_KINDS = [
  { kind: "vad", title: "拾音判停", fallback: "silero_vad" },
  { kind: "kws", title: "命令词抗噪", fallback: "kws_zipformer_zh" },
  { kind: "asr", title: "语音识别", fallback: "sense_voice" },
  { kind: "tts", title: "语音合成", fallback: "kokoro" },
  { kind: "vision", title: "视觉理解", fallback: "qwen3_vl_2b" },
];

/** 按类别分组的本地模型（保持后端清单顺序）。 */
export function localModelGroups(models) {
  const list = Array.isArray(models) ? models : [];
  return LOCAL_KINDS.map((item) => ({ ...item, models: list.filter((model) => model.kind === item.kind) }));
}

/**
 * 本地模型页的版面（2026-11-23 n109 / n185）：
 * 命令词抗噪是给本地判停用的增强，不再单独成一张顶级“模型包”表，并入“拾音判停”；
 * 整链实测（n99 / n101）没有提升的备选主判停——老版 Silero、TEN-VAD——收进默认收起的备选折叠框。
 */
export const VAD_EXTRA_MODELS = ["silero_vad", "ten_vad"];
const VAD_ADDON_KINDS = ["kws"];
const VAD_FAMILY = new Set(["vad", ...VAD_ADDON_KINDS]);

/** 这个模型是否放在备选折叠框里（顶部下拉选了它但还没下载时，要先展开再定位）。 */
export function isFoldedLocalModel(id) {
  return VAD_EXTRA_MODELS.includes(id);
}

/**
 * 把 `localModelGroups` 的结果排成页面版面（n109 / n181 / n185）：
 * - `vadAltOpen`：备选主判停引擎折叠框（正使用老版 Silero / TEN-VAD 或正在下载时自动展开）；
 * - `moreOpen`：与 `vadAltOpen` 同步（保留向后兼容）。
 */
export function localModelLayout(groups, settings) {
  const list = Array.isArray(groups) ? groups : [];
  const value = settings || {};
  const byKind = Object.fromEntries(list.map((group) => [group.kind, group]));
  const vad = byKind.vad || { kind: "vad", title: "拾音判停", models: [] };
  const vadMain = { ...vad, models: vad.models.filter((model) => !isFoldedLocalModel(model.id)) };
  const vadMore = { ...vad, models: vad.models.filter((model) => isFoldedLocalModel(model.id)) };
  const addons = VAD_ADDON_KINDS.map((kind) => byKind[kind]).filter(Boolean);
  const vadAltOpen = Boolean(
    (value.vad && isFoldedLocalModel(value.vad_model)) ||
      vadMore.models.some((model) => localModelView(model).canCancel),
  );
  return {
    vadMain,
    vadMore,
    addons,
    others: list.filter((group) => !VAD_FAMILY.has(group.kind)),
    vadAltOpen,
    moreOpen: vadAltOpen,
  };
}

/** 本地模型设置表单（数字以字符串保存，便于输入）。 */
export function localSettingsForm(settings) {
  const value = settings || {};
  const waitCueStyle = normalizeWaitCueStyle(value);
  return {
    asr: Boolean(value.asr),
    barge_in_mode: value.barge_in_mode === "off" ? "off" : "auto",
    barge_in_ms: String(value.barge_in_ms ?? 400),
    read_only_shortcuts: value.read_only_shortcuts !== false,
    asr_beam_search: value.asr_beam_search !== false,
    job_done_announce: value.job_done_announce !== false,
    ignore_bystanders: value.ignore_bystanders !== false,
    llm_fast_reply: value.llm_fast_reply !== false,
    wait_cue: waitCueStyle !== "off",
    wait_cue_style: waitCueStyle,
    jev_filter_enabled: Boolean(value.jev_filter_enabled),
    jev_model: value.jev_model || "typesafe/jev-1.14",
    jev_unfinished_hold: value.jev_unfinished_hold !== false,
    jev_fast_route: value.jev_fast_route !== false,
    jev_tool_prune: value.jev_tool_prune !== false,
    jev_memory_filter: value.jev_memory_filter !== false,
    custom_hotwords: (Array.isArray(value.custom_hotwords) ? value.custom_hotwords : []).join("\n"),
    asr_homophone_fix: value.asr_homophone_fix !== false,
    custom_asr_corrections: (Array.isArray(value.custom_asr_corrections) ? value.custom_asr_corrections : []).join("\n"),
    custom_tts_readings: (Array.isArray(value.custom_tts_readings) ? value.custom_tts_readings : []).join("\n"),
    persona_style: canonicalPersonaStyle(value.persona_style || "workshop"),
    persona_risk_notes: value.persona_risk_notes === true,
    persona_prompt: value.persona_prompt || "",
    custom_personas: JSON.stringify(parseCustomPersonas(value.custom_personas)),
    screen_preview_sync: value.screen_preview_sync !== false,
    screen_card_style: value.screen_card_style === "goggle_bot" ? "goggle_bot" : "moss_hud",
    tts: Boolean(value.tts),
    vad: Boolean(value.vad),
    kws: Boolean(value.kws),
    kws_model: value.kws_model || "kws_zipformer_zh",
    vad_model: value.vad_model || "silero_vad",
    asr_model: value.asr_model || "sense_voice",
    tts_model: value.tts_model || "kokoro",
    tts_speaker: String(value.tts_speaker ?? 50),
    tts_speed: String(value.tts_speed ?? 1),
    mirror: value.mirror || "",
  };
}

/** 改选某类模型；改选多音色合成模型或原音色落在非中文区间 / 超出上限时，音色编号自动换成该模型的默认中文音色。 */
export function selectLocalModel(form, models, kind, id) {
  const next = { ...form, [`${kind}_model`]: id };
  const model = (Array.isArray(models) ? models : []).find((item) => item.id === id);
  if (kind === "tts") {
    const spk = Number(form?.tts_speaker);
    const outOfChineseRange =
      (id === "kokoro" && !(Number.isInteger(spk) && spk >= 45 && spk <= 52)) ||
      (id === "kokoro_v11" && !(Number.isInteger(spk) && spk >= 3 && spk <= 102)) ||
      (Boolean(model?.voices) && (!Number.isInteger(spk) || spk < 0 || spk > model.voices.max));
    if ((id !== form.tts_model || outOfChineseRange) && model?.voices) {
      next.tts_speaker = String(model.voices.default);
    } else if (outOfChineseRange) {
      next.tts_speaker = id === "kokoro" ? "50" : id === "kokoro_v11" ? "3" : "0";
    }
    if (id === "qwen3_tts_1_7b") {
      next.tts_speed = normalizeQwen3Tts17bSpeed(form?.tts_speed);
    }
  }
  return next;
}

/** 当前选中的合成模型的音色范围（单音色模型或未知模型为空）。 */
export function selectedVoices(form, models) {
  const model = (Array.isArray(models) ? models : []).find((item) => item.id === form.tts_model);
  return model?.voices || null;
}

/**
 * 所选本地合成模型是否不支持调语速（2026-11-25 n126）：以后端 `speed_adjustable` 为准，
 * 没有该字段的旧状态只把 Qwen3-TTS 0.6B 当作不能调（它拒收语速也不接受说话指令；1.7B 靠指令粗调）。
 */
export function localTtsSpeedFixed(model) {
  if (!model) return false;
  if (typeof model.speed_adjustable === "boolean") return !model.speed_adjustable;
  return model.id === "qwen3_tts_0_6b";
}

/** 本地 `qwen3_tts_1_7b` 的 5 档说话指令语速选项（严格对齐 `tts_voices.rs::speech_tts_instructions`）。 */
export const QWEN3_TTS_1_7B_SPEED_OPTIONS = [
  { value: "0.6", label: "很慢（一字一句）" },
  { value: "0.8", label: "稍慢" },
  { value: "1", label: "标准语速（默认）" },
  { value: "1.2", label: "稍快" },
  { value: "1.4", label: "较快（约 1.2x 上限）" },
];

export function normalizeQwen3Tts17bSpeed(rawSpeed) {
  const s = Number(rawSpeed);
  if (!Number.isFinite(s)) return "1";
  if (s <= 0.65) return "0.6";
  if (s <= 0.9) return "0.8";
  if (s < 1.1) return "1";
  if (s < 1.35) return "1.2";
  return "1.4";
}

/** 当前生效的语音识别链路是否真正消费 `custom_hotwords` 热词。 */
export function isAsrHotwordsSupported(localSettings, status = null) {
  const s = localSettings || {};
  if (s.asr) {
    const model = String(s.asr_model || "");
    if (model.startsWith("sense_voice") || model === "firered_asr2_ctc" || model === "paraformer_streaming") return false;
    if (model.startsWith("x_asr")) return s.asr_beam_search !== false;
    return true;
  }
  const cloudAsr = status?.models?.asr;
  if (cloudAsr?.configured && cloudAsr.kind !== "doubao") {
    const cloudModel = String(cloudAsr.model || "").trim();
    if (/sensevoice|telespeech/i.test(cloudModel)) return false;
  }
  return true;
}

/** 当前选用的 Jev 决策模型是否支持“半截话不抢话”（`onejev_1_6_9b` 与无显卡加速的 `onejev_1_6_4b` 后端强制关闭）。 */
export function isJevUnfinishedHoldSupported(form, status = null) {
  const raw = form?.jev_model || status?.local?.settings?.jev_model || status?.jev?.model || "";
  const localId = canonicalLocalJevModel(raw);
  if (!localId) return true;
  if (localId === "onejev_1_6_9b") return false;
  if (localId === "onejev_1_6_4b") {
    const runtimeAccel = status?.local?.jev_runtime?.model === "onejev_1_6_4b"
      ? status?.local?.jev_runtime?.accelerator
      : null;
    const envAccel = status?.local?.onejev_env?.accelerator;
    const accel = String(runtimeAccel || envAccel || "").toLowerCase();
    if (accel && !["metal", "cuda", "vulkan"].includes(accel)) return false;
  }
  return true;
}

/**
 * 音色表按语种分组成下拉选项（`编号 · 名称（性别）`，2026-11-25）。
 * 当前值不在音色表里时单独列一项，避免下拉悄悄把它换成别的音色。
 */
export function localTtsSpeakerGroups(speakers, current) {
  const groups = [];
  const byLabel = new Map();
  for (const sp of Array.isArray(speakers) ? speakers : []) {
    const label = sp.lang_label || "其他";
    let group = byLabel.get(label);
    if (!group) {
      group = { label, options: [] };
      byLabel.set(label, group);
      groups.push(group);
    }
    group.options.push({ value: String(sp.id), label: `${sp.id} · ${sp.name}${sp.gender_label ? `（${sp.gender_label}）` : ""}` });
  }
  const value = String(current ?? "").trim();
  if (value && !groups.some((group) => group.options.some((option) => option.value === value))) {
    groups.push({ label: "当前值", options: [{ value, label: `${value}（不在该模型的音色表里）` }] });
  }
  return groups;
}

/** 云端 TTS 启用时（`!form.tts`），返回当前作为云端异常优先兜底的已安装本地 TTS 模型；未安装任何本地 TTS 或已启用本地主 TTS 时返回 `null`。 */
export function resolveFallbackTtsModel(form, models = [], local = null) {
  if (!form || Boolean(form.tts)) return null;
  const cloneReady = local ? Boolean(local.tts_clone_ref?.configured) : true;
  const ttsModels = (Array.isArray(models) ? models : []).filter(
    (item) => (!item.kind || item.kind === "tts") && item.installed && (!isAudioCppTtsModel(item) || cloneReady)
  );
  if (ttsModels.length === 0) return null;
  return ttsModels.find((item) => item.id === form.tts_model) || ttsModels[0] || null;
}

/** 本地模型分组（音色、语速、下载地址）。`models` 为状态里的模型列表，用于按所选合成模型检查音色编号。 */
export function localModelSettingsError(form, models = []) {
  const voices = selectedVoices(form, models);
  const max = voices ? voices.max : 999;
  const speaker = Number(form.tts_speaker);
  if (!Number.isInteger(speaker) || speaker < 0 || speaker > max) return `音色编号须为 0 ~ ${max} 的整数`;
  const speed = Number(
    form?.tts_model === "qwen3_tts_1_7b" ? normalizeQwen3Tts17bSpeed(form.tts_speed) : form.tts_speed,
  );
  if (!(speed >= 0.5 && speed <= 2)) return "本地合成语速须在 0.5 ~ 2.0 之间";
  const mirror = String(form.mirror || "").trim();
  if (mirror && (!/^https?:\/\//i.test(mirror) || /\s/.test(mirror))) return "下载地址必须以 http:// 或 https:// 开头";
  return "";
}

/** 两组合起来的检查。 */
export function localSettingsError(form, models = []) {
  return experienceSettingsError(form) || localModelSettingsError(form, models);
}

export function localSettingsPayload(form) {
  const waitCueStyle = normalizeWaitCueStyle(form);
  return {
    asr: Boolean(form.asr),
    barge_in_mode: form.barge_in_mode === "off" ? "off" : "auto",
    barge_in_ms: Number(form.barge_in_ms ?? 400),
    read_only_shortcuts: form.read_only_shortcuts !== false,
    asr_beam_search: form.asr_beam_search !== false,
    job_done_announce: form.job_done_announce !== false,
    ignore_bystanders: form.ignore_bystanders !== false,
    llm_fast_reply: form.llm_fast_reply !== false,
    wait_cue: waitCueStyle !== "off",
    wait_cue_style: waitCueStyle,
    jev_filter_enabled: Boolean(form.jev_filter_enabled),
    jev_model: String(form.jev_model || "typesafe/jev-1.14").trim() || "typesafe/jev-1.14",
    jev_unfinished_hold: form.jev_unfinished_hold !== false,
    jev_fast_route: form.jev_fast_route !== false,
    jev_tool_prune: form.jev_tool_prune !== false,
    jev_memory_filter: form.jev_memory_filter !== false,
    custom_hotwords: [...new Set(String(form.custom_hotwords || "").split(/\r?\n/).map((word) => word.trim()).filter(Boolean))],
    asr_homophone_fix: form.asr_homophone_fix !== false,
    custom_asr_corrections: (() => {
      const map = new Map();
      for (const line of String(form.custom_asr_corrections || "").split(/\r?\n/)) {
        const parsed = parseAsrCorrectionLine(line);
        if (!parsed.empty && !parsed.error) map.set(parsed.wrong, parsed.formatted);
      }
      return [...map.values()];
    })(),
    custom_tts_readings: (() => {
      const map = new Map();
      for (const line of String(form.custom_tts_readings || "").split(/\r?\n/)) {
        const parsed = parseTtsReadingLine(line);
        if (!parsed.empty && !parsed.error) map.set(parsed.text, parsed.formatted);
      }
      return [...map.values()];
    })(),
    persona_style: canonicalPersonaStyle(String(form.persona_style || "workshop").trim() || "workshop"),
    persona_risk_notes: form.persona_risk_notes === true,
    persona_prompt: String(form.persona_prompt || "").replace(/\r\n?/g, "\n").trim(),
    custom_personas: parseCustomPersonas(form.custom_personas).map((role) => ({
      id: role.id,
      name: role.name.trim(),
      prompt: role.prompt.replace(/\r\n?/g, "\n").trim(),
    })),
    screen_preview_sync: form.screen_preview_sync !== false,
    screen_card_style: form.screen_card_style === "goggle_bot" ? "goggle_bot" : "moss_hud",
    tts: Boolean(form.tts),
    vad: Boolean(form.vad),
    kws: Boolean(form.kws),
    kws_model: form.kws_model || "kws_zipformer_zh",
    vad_model: form.vad_model,
    asr_model: form.asr_model,
    tts_model: form.tts_model,
    tts_speaker: Number(form.tts_speaker),
    tts_speed: Number(
      form?.tts_model === "qwen3_tts_1_7b" ? normalizeQwen3Tts17bSpeed(form.tts_speed) : form.tts_speed,
    ),
    mirror: String(form.mirror || "").trim(),
  };
}

/**
 * 视觉理解的看图来源（n74 / n229 P1）：
 * - `auto`（新配置打开总开关后的默认）：优先专用视觉模型（本地 → 云端），均未配时继承当前对话大模型；
 * - `local`：专用本地视觉模型；
 * - `cloud` / `cloud:<id>`：专用云端视觉模型；
 * - `dialog`：明确使用当前对话大模型。
 */
export function visionSource(config, profiles = null, creatingNew = false) {
  if (creatingNew) return "cloud:__new__";
  const explicit = String(config?.source || "").trim();
  if (explicit === "auto") return "auto";
  if (explicit === "dialog_llm") return "dialog";
  if (explicit === "dedicated") {
    if (config?.local_model) return "local";
    if (Array.isArray(profiles) && profiles.length > 0) {
      const aid = config?.active_profile || profiles[0]?.id;
      return aid ? `cloud:${aid}` : "cloud";
    }
    return "cloud";
  }
  if (config?.use_dialog_llm) return "dialog";
  if (config?.local_model) return "local";
  if (Array.isArray(profiles) && profiles.length > 0) {
    const aid = config?.active_profile || profiles[0]?.id;
    return aid ? `cloud:${aid}` : "cloud";
  }
  if (String(config?.url || "").trim() || String(config?.model || "").trim()) {
    return "cloud";
  }
  return "auto";
}

/** 切换看图来源时要改的字段；切到本地时优先选已下载的模型，切到已保存云端供应商时同步地址与模型名。 */
export function visionSourcePatch(source, config, localModels = [], profiles = []) {
  if (source === "auto") {
    return { source: "auto", use_dialog_llm: false, local_model: "" };
  }
  if (source === "dialog") {
    return { source: "dialog_llm", use_dialog_llm: true, local_model: "" };
  }
  if (source === "local") {
    const list = Array.isArray(localModels) ? localModels : [];
    const keep = list.find((item) => item.id === config?.local_model);
    const pick = keep || list.find((item) => item.installed) || list[0];
    return { source: "dedicated", use_dialog_llm: false, local_model: pick?.id || "" };
  }
  const s = String(source || "");
  if (s === "cloud:__new__") {
    return { source: "dedicated", use_dialog_llm: false, local_model: "", url: "", model: "" };
  }
  if (s.startsWith("cloud:")) {
    const pid = s.slice("cloud:".length).trim();
    const chosen = (Array.isArray(profiles) ? profiles : []).find((item) => item.id === pid);
    if (chosen) {
      return {
        source: "dedicated",
        use_dialog_llm: false,
        local_model: "",
        active_profile: chosen.id,
        url: chosen.url || "",
        model: chosen.model || "",
      };
    }
    return { source: "dedicated", use_dialog_llm: false, local_model: "", active_profile: pid };
  }
  return { source: "dedicated", use_dialog_llm: false, local_model: "" };
}

/** 本地视觉推理进程的状态说明。 */
export function visionRuntimeText(runtime) {
  switch (runtime?.state) {
    case "ready":
      return `本地视觉模型已就绪${runtime.accelerator ? `（${runtime.accelerator}）` : ""}，照片只在这台电脑上处理。`;
    case "starting":
      return "正在加载本地视觉模型（首次把权重读进内存约十几秒到一分钟）…";
    case "failed":
      return `本地视觉模型启动失败：${runtime.error || "未知原因"}`;
    default:
      return "内置服务启动后会在后台加载本地视觉模型；点“测试模型”会等它加载完再测。";
  }
}

export const COLAB_FIXED_LLM_MODEL = "qwen3-vl-8b";
export const COLAB_FIXED_TTS_MODEL = "qwen3-tts";
export const COLAB_FIXED_TTS_VOICE = "moss";

/**
 * n80 Colab T4 专属联动表单（默认关闭；开启后只临时接管大模型、摄像头看图与 550W 克隆语音合成，关闭即恢复原配置）。
 * Colab 笔记本固定使用 `qwen3-vl-8b` 与 `qwen3-tts` 克隆音色，忽略请求模型字段，因此表单与保存载荷统一归一为固定常量。
 */
export function colabSettingsForm(colab) {
  const c = colab || {};
  return {
    enabled: Boolean(c.enabled),
    url: String(c.url || ""),
    llm_model: COLAB_FIXED_LLM_MODEL,
    tts_model: COLAB_FIXED_TTS_MODEL,
    tts_voice: COLAB_FIXED_TTS_VOICE,
    tts_speed: String(c.tts_speed ?? 1),
    api_key: "",
  };
}

/**
 * Colab T4 专属联动折叠栏是否默认展开：开启、接管中、正在拉起 / 运行或有拉起报错时自动展开，未开启时默认收起。
 */
export function colabBridgeDefaultOpen(colab) {
  const c = colab || {};
  const cli = c.cli || {};
  const runnerState = cli.runner_state || "idle";
  return Boolean(
    c.enabled ||
      c.active ||
      runnerState === "starting" ||
      runnerState === "running" ||
      cli.runner_error,
  );
}

/**
 * 支持把 Colab 单元格 3 打印的整段配置块直接粘贴进地址框，自动拆出隧道地址与 API 密钥。
 */
export function parseColabPaste(raw) {
  const text = String(raw || "");
  const urlMatch = text.match(/https?:\/\/[a-zA-Z0-9._:-]+(?:\/[^\s"']*)?/);
  const keyMatch = text.match(/(?:API\s*密钥|API_KEY|密钥)\s*[:：=]\s*([^\s"']+)/i) || text.match(/\b(moss-[A-Za-z0-9_-]{12,})\b/);
  if (urlMatch && keyMatch && text.includes("\n")) {
    return {
      url: urlMatch[0].trim(),
      api_key: keyMatch[1].trim(),
    };
  }
  return { url: text, api_key: "" };
}

/** Colab T4 联动表单前端校验：关闭时允许留空；已登录 Colab CLI 时允许留空隧道地址与密钥（开启后由 CLI 自动拉起并回填）。 */
export function colabSettingsError(form, keyConfigured = false, cliLoggedIn = false) {
  const f = form || {};
  const enabled = Boolean(f.enabled);
  const url = String(f.url || "").trim();
  const hasKey = Boolean(String(f.api_key || "").trim()) || Boolean(keyConfigured);
  if (url) {
    if (/\s|<|>/.test(url)) return "Colab 隧道地址不能包含空格或尖括号占位符";
    if (!/^https:\/\/|^http:\/\/(127\.0\.0\.1|localhost)(:\d+)?(\/|$)/i.test(url)) {
      return "Colab 隧道地址须以 https:// 开头（如 https://xxx.trycloudflare.com/v1）";
    }
  } else if (enabled && !cliLoggedIn) {
    return "尚未登录 Colab CLI：请先点击「登录 Colab CLI」授权（或手动填写隧道地址与 API 密钥）";
  }
  if (enabled && !hasKey && !cliLoggedIn) {
    return "开启 Colab 联动前请先登录 Colab CLI，或手动填写 API 密钥";
  }
  const speed = Number(f.tts_speed ?? 1);
  if (!Number.isFinite(speed) || speed < 0.25 || speed > 4.0) {
    return "Colab 合成语速须在 0.25 ~ 4.0 之间";
  }
  return "";
}

/** 构造提交给 `voice_local_save({ colab })` 的载荷（固定写入 Colab 笔记本模型与音色常量，使历史自定义遗留值在保存时归一）。 */
export function colabSavePayload(form) {
  const f = form || {};
  const payload = {
    enabled: Boolean(f.enabled),
    url: String(f.url || "").trim(),
    llm_model: COLAB_FIXED_LLM_MODEL,
    tts_model: COLAB_FIXED_TTS_MODEL,
    tts_voice: COLAB_FIXED_TTS_VOICE,
    tts_speed: Number(f.tts_speed ?? 1),
  };
  const key = String(f.api_key || "").trim();
  if (key) payload.api_key = key;
  return payload;
}
