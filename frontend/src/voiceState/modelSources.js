// 内置服务模型来源：混搭环节、推荐本地模型、模型搭配与来源切换。

import { localModelView, localSettingsForm, localSettingsPayload, selectLocalModel } from "./localModels.js";
import {
  DEFAULT_JEV_DECISIONS_URL,
  DEFAULT_JEV_MODEL,
  DEFAULT_TYPESAFE_JEV_MODEL,
  JEV_PRESET_MODELS,
  LOCAL_JEV_FALLBACK_MODELS,
  canonicalLocalJevModel,
  isSpecificLocalJevInstalled,
  jevCloudProfiles,
  jevModelError,
} from "./jev.js";
import { formatCloudProfileLabel, isOpenRouterHttpsUrl, isTypeSafeHttpsUrl } from "./sections.js";

/**
 * 顶部自由混搭栏按真实语音处理链路排序（从收音到播报）：
 * 拾音判停 (vad) → 语音识别 (asr) → Jev 前置粗筛 (jev，识别后·进大模型前) → 大模型 (llm) → 语音合成 (tts)
 */
export const MIX_SECTIONS = [
  { key: "vad", label: "拾音判停", hint: "检测说话开始与结束（本地模型可抗风扇/机器噪音）" },
  { key: "asr", label: "语音识别", hint: "将语音转为文字（可混搭云端或本地模型）" },
  { key: "jev", label: "Jev 前置粗筛", hint: "识别后·大模型前：半截话续听、快答分流、工具与记忆粗筛" },
  { key: "llm", label: "大模型", hint: "接收粗筛后的上下文与工具，生成对话回复与调用" },
  { key: "tts", label: "语音合成", hint: "将回复合成为语音播报（可混搭云端或本地模型）" },
];

/**
 * 内置服务单项（llm / asr / tts / vad / jev）的顶部下拉切换视图：
 * - `asr` / `tts` 可在“云端模型”与“本地模型”之间独立切换；
 * - `vad` 可在“内置能量判停（免下载）”与“本地判停模型（Silero VAD / TEN-VAD）”之间独立切换；
 * - `jev` 可在“关闭（仅本地规则）”、“开启 · typesafe/jev-1.14 / 1.13”与“本地 · OneJev 1.6 (0.8B/4B/9B) / Laya”之间直接切换；
 * - 切换时已保存的密钥与备用配置原样保留。
 */
/**
 * 每类本地模型的推荐项（本机实测，技术书 n95 / n99）：判停 Silero v6.2（敲击声与持续机器噪声都不误触发，
 * 机器噪声下识别最准）、识别 Qwen3-ASR（整链实测最准；n111 前推荐 SenseVoice 2024）、合成 Qwen3-TTS 1.7B（声音最自然、
 * 可调语速，Apple 芯片 Mac 合成约 3 倍实时；n128 前推荐 Kokoro v1.0）。
 * 只用于在界面上标“推荐”；与后端新安装默认组合 `BuiltinLocal::new_install` 一致（n111），老用户的设置不受影响。
 */
export const RECOMMENDED_LOCAL_MODELS = { vad: "silero_vad_v6", asr: "qwen3_asr_0_6b", tts: "qwen3_tts_1_7b" };

/** “当前语音链路”下拉框下方的一句推荐（短名 + 为什么），依据 n95 / n99 本机实测。 */
export const RECOMMENDED_LOCAL_NOTES = {
  vad: { name: "Silero v6.2", why: "噪声下不误触发、听得最准" },
  asr: { name: "Qwen3-ASR", why: "整链实测最准，机器噪声下错字少一半" },
  tts: { name: "Qwen3-TTS 1.7B", why: "声音最自然，可调语速" },
};

/**
 * “当前语音链路”每一栏下方的推荐（五栏都有，保证上下对齐）：
 * - 判停 / 识别 / 合成：推荐的本地模型，没选时可点切换；
 * - 大模型：云端（本机没有可推荐的本地大模型）；
 * - Jev：可选功能，只给中性提示，不提供切换（未实测它对速度的影响）。
 */
export function recommendationState(section, selectValue, status = null) {
  if (section === "llm") {
    const isCloud =
      selectValue === "cloud" ||
      selectValue === "colab" ||
      (typeof selectValue === "string" && selectValue.startsWith("cloud:") && selectValue !== "cloud:__new__");
    const firstPid = status?.models?.llm?.active_id || status?.models?.llm?.profiles?.[0]?.id || "";
    return {
      value: firstPid ? `cloud:${firstPid}` : "cloud",
      chosen: isCloud,
      name: "云端大模型",
      why: "首字快、工具调用稳",
    };
  }
  if (section === "jev") {
    return { value: null, chosen: false, neutral: true, name: "可选", why: "默认关闭即可" };
  }
  const id = RECOMMENDED_LOCAL_MODELS[section];
  if (!id) return null;
  return { value: `local:${id}`, chosen: selectValue === `local:${id}`, ...RECOMMENDED_LOCAL_NOTES[section] };
}

export function isRecommendedLocalModel(kind, id) {
  return Boolean(id) && RECOMMENDED_LOCAL_MODELS[kind] === id;
}

/**
 * 按使用场景推荐的整套本地模型（2026-11-15 整条链路连起来实测，技术书 n99）。大模型一律用云端。
 * `vad: null` 表示内置能量判停（不用本地判停模型）；`kws` 为 null 或不写表示不开
 * （命令词抗噪经小智上行 Opus 后认不出的正好也是通用识别听错的那几句，只多救回一两条、普通说话 0 次误执行，
 * n101 起只放进“车间噪声大”）。
 * 2026-11-24 n111：第一套（`noisy`）即新安装默认组合（`BuiltinLocal::new_install`），标题改为“推荐”；
 * 原“推荐”（`balanced`，SenseVoice）改为“要回得更快”。
 * 2026-11-25 n128：第一套合成改为 Qwen3-TTS 1.7B（与新安装默认一致）。
 * 2026-11-30：补入小智真机（独显 Vulkan + 云端大模型）10 轮真实对话实测速度——关 Jev 说完约 1.7 秒开口、开本地 OneJev 约 2.4 秒。
 */
export const MODEL_COMBOS = [
  {
    id: "noisy",
    title: "推荐（新安装默认）",
    fit: "大多数情况，车间里风扇、气泵一直响也听得准",
    result: "真机实测说完约 1.7 秒开口（开本地 Jev 约 2.4 秒），机器噪声下错字少一半，声音最自然；合成模型约 2.3 GB",
    vad: "silero_vad_v6",
    kws: "kws_zipformer_zh",
    asr: "qwen3_asr_0_6b",
    tts: "qwen3_tts_1_7b",
  },
  {
    id: "balanced",
    title: "要回得更快",
    fit: "环境较安静，或电脑较慢",
    result: "说完约 1.4 秒听到回答，持续机器噪声下错字多一些",
    vad: "silero_vad_v6",
    asr: "sense_voice",
    tts: "kokoro",
  },
  {
    id: "fast",
    title: "要回得最快",
    fit: "电脑较慢，或想更快听到回答",
    result: "快约 0.5 秒，音色偏平",
    vad: "silero_vad_v6",
    asr: "sense_voice",
    tts: "matcha_zh_en",
  },
  {
    id: "voice",
    title: "音色更好",
    fit: "更在意声音好不好听",
    result: "中文音色更多更自然，回答慢约 0.9 秒",
    vad: "silero_vad_v6",
    asr: "sense_voice",
    tts: "kokoro_v11",
  },
  {
    id: "quiet",
    title: "房间很安静",
    fit: "没有机器噪声",
    result: "快约 0.2 秒；有敲击声、机器声会误触发",
    vad: null,
    asr: "sense_voice",
    tts: "kokoro",
  },
];

const COMBO_SHORT_NAMES = {
  silero_vad_v6: "Silero v6.2",
  silero_vad: "Silero",
  ten_vad: "TEN-VAD",
  sense_voice: "SenseVoice",
  paraformer_streaming: "Paraformer 流式",
  qwen3_asr_0_6b: "Qwen3-ASR",
  firered_asr2_ctc: "FireRedASR2",
  kokoro: "Kokoro v1.0",
  kokoro_v11: "Kokoro v1.1",
  matcha_zh_en: "Matcha",
  melo_tts_zh_en: "MeloTTS",
  qwen3_tts_0_6b: "Qwen3-TTS 0.6B",
  qwen3_tts_1_7b: "Qwen3-TTS 1.7B",
  qwen3_tts_1_7b_clone: "Qwen3-TTS 1.7B 声音克隆",
  kws_zipformer_zh: "命令词抗噪",
};

/** 一套组合的简写：“Silero v6.2 + SenseVoice + Kokoro v1.0”（不用本地判停模型时写“能量判停”）。 */
export function comboSummary(combo) {
  const name = (id) => COMBO_SHORT_NAMES[id] || id;
  return [combo.vad ? name(combo.vad) : "能量判停", combo.kws, combo.asr, combo.tts]
    .filter(Boolean)
    .map((id, index) => (index === 0 ? id : name(id)))
    .join(" + ");
}

/** 一套组合要用到的本地模型（按判停、命令词、识别、合成的顺序）。 */
export function comboModelIds(combo) {
  return [combo?.vad, combo?.kws, combo?.asr, combo?.tts].filter(Boolean);
}

/** 这套组合里还没下载的模型（`{id, label, downloading}`；清单里没有的也算缺）。 */
export function comboMissingModels(combo, models) {
  const list = Array.isArray(models) ? models : [];
  return comboModelIds(combo)
    .map((id) => list.find((model) => model.id === id) || { id, label: id, installed: false })
    .filter((model) => !model.installed)
    .map((model) => ({
      id: model.id,
      label: model.label || model.id,
      downloading: localModelView(model).canCancel,
    }));
}

/** 这套组合里还没下载的模型名称。 */
export function comboMissing(combo, models) {
  return comboMissingModels(combo, models).map((model) => model.label);
}

/** 一次保存整套组合的本地模型设置（合成音色由后端随模型换成该模型的默认音色）。 */
export function comboPatch(combo) {
  return {
    vad: Boolean(combo.vad),
    ...(combo.vad ? { vad_model: combo.vad } : {}),
    kws: Boolean(combo.kws),
    ...(combo.kws ? { kws_model: combo.kws } : {}),
    asr: true,
    asr_model: combo.asr,
    tts: true,
    tts_model: combo.tts,
  };
}

/** 本机声音克隆（受管引擎）显示名；键是状态里的 `managed_clone_engine`（IndexTTS 在状态里叫 indextts，准备时叫 index_tts）。 */
export const MANAGED_CLONE_NAMES = {
  indextts: "IndexTTS 2.5",
  gpt_sovits: "GPT-SoVITS v2ProPlus",
  gpt_sovits_v5: "GPT-SoVITS v5",
};

/** 当前选用的受管引擎：优先读后端的 `managed_clone_engine`，老后端只有设置里的标记。没选用时返回 null。 */
export function managedCloneActive(status) {
  const local = status?.local;
  const settings = local?.settings;
  let engine = String(local?.managed_clone_engine || "");
  if (!MANAGED_CLONE_NAMES[engine]) {
    const gpt = String(settings?.managed_gpt_sovits || "");
    engine = gpt === "gpt_sovits" || gpt === "gpt_sovits_v5" ? gpt : settings?.managed_indextts ? "indextts" : "";
  }
  if (!engine) return null;
  const ready = engine === "indextts"
    ? Boolean(local?.managed_indextts_ready)
    : Boolean(local?.managed_gpt_sovits_ready?.[engine]);
  return { engine, name: MANAGED_CLONE_NAMES[engine], ready };
}

/** 将后端状态或配置里的克隆引擎标识统一映射为前端候选引擎 ID（indextts → index_tts）。 */
export function managedCloneEngineId(raw) {
  const value = String(raw || "").trim();
  if (value === "indextts" || value === "index_tts") return "index_tts";
  if (value === "gpt_sovits" || value === "gpt_sovits_v5" || value === "qwen") return value;
  return "";
}

/** 当前已启用且未被 Colab 接管的受管克隆引擎前端 ID；未启用时返回空串。 */
export function activeManagedCloneEngine(status, hardware = null) {
  if (status?.local?.colab?.active) return "";
  const active = managedCloneActive(status);
  if (active) return managedCloneEngineId(active.engine);
  return managedCloneEngineId(hardware?.active_engine);
}

/**
 * 计算本机声音克隆下拉框应选中的引擎：
 * - 有待处理跳转请求时优先满足请求；
 * - 已挂载重检时保持当前已选引擎；
 * - 首次挂载时依次按待恢复试听引擎 → 当前已启用引擎 → 首个候选引擎。
 */
export function pickManagedCloneEngine({
  previous = "",
  pending = "",
  activeEngine = "",
  restoredEngine = "",
  candidates = [],
} = {}) {
  const list = Array.isArray(candidates) ? candidates : [];
  const has = (id) => Boolean(id && list.some((item) => item?.engine === id));
  if (has(pending)) return pending;
  if (has(previous)) return previous;
  if (!previous && has(restoredEngine)) return restoredEngine;
  const activeId = managedCloneEngineId(activeEngine);
  if (has(activeId)) return activeId;
  return list[0]?.engine || "";
}

/** 本机声音克隆后台加载或加载失败时的提示；就绪或未启用受管克隆时返回 null。 */
export function managedCloneLoadNotice(builtinStatus) {
  if (!builtinStatus?.running || builtinStatus?.local?.colab?.active) return null;
  if (!managedCloneActive(builtinStatus)) return null;
  const local = builtinStatus?.local;
  const state = local?.managed_clone_state;
  if (state === "loading") {
    const secs = Math.max(0, Math.floor(Number(local?.managed_clone_elapsed_secs) || 0));
    return {
      state: "loading",
      text: `本机声音克隆加载中（已 ${secs} 秒），加载好后才会出声`,
    };
  }
  if (state === "failed") {
    const reason = String(local?.managed_clone_error || "").trim();
    return {
      state: "failed",
      text: reason ? `本机声音克隆加载失败：${reason}` : "本机声音克隆加载失败",
    };
  }
  return null;
}

/** 试听播放器下方展示本次合成文字与音色来源说明。 */
export function managedClonePreviewMetaText(preview) {
  if (!preview || typeof preview !== "object") return "";
  const text = String(preview.preview_text || "").trim();
  const sourceLabel =
    preview.voice_source === "reference"
      ? "你的参考录音"
      : preview.voice_source === "sample"
        ? "内置示例声音（晓晓）——上传你的录音后改用你的声音"
        : "";
  const parts = [];
  if (text) parts.push(`试听文字：${text}`);
  if (sourceLabel) parts.push(`音色来自：${sourceLabel}`);
  return parts.join("；");
}

/** 「参考原话」输入框括号内的说明，按当前所选引擎区分。 */
export function managedCloneTranscriptHint(engine) {
  if (engine === "gpt_sovits" || engine === "gpt_sovits_v5") {
    return "填录音里实际说的话，填准克隆更像";
  }
  if (engine === "index_tts") {
    return "IndexTTS 只用录音音色，不用原话，可不填";
  }
  return "填准原话克隆最像；留空只提取声纹";
}

/** 检测结果里某个 GPT-SoVITS 引擎（含后端）对应的版本信息；后端对不上时退回同引擎的第一项。 */
export function managedCloneVariant(hardware, engine, backend) {
  const list = Array.isArray(hardware?.gpt_sovits_variants) ? hardware.gpt_sovits_variants : [];
  return list.find((item) => item.engine === engine && (item.backend ?? null) === (backend ?? null))
    || list.find((item) => item.engine === engine)
    || null;
}

function sizeText(megabytes, gigabytes) {
  const mb = Number(megabytes);
  const gb = Number(gigabytes);
  const download = mb >= 1024 ? `${(mb / 1024).toFixed(1)} GB` : `${Math.round(mb)} MB`;
  const disk = `${Math.round(gb * 10) / 10} GB`;
  return { download, disk, ok: mb > 0 && gb > 0 };
}

/** GPT-SoVITS 某个版本的下载与磁盘说明：已下载就直接试听，否则写首次要下载多少、占多少磁盘。 */
export function managedCloneVariantText(variant) {
  if (!variant) return "";
  if (variant.prepared) return "已下载，直接试听";
  const size = sizeText(variant.download_mb, variant.install_gb);
  return size.ok ? `首次需下载约 ${size.download}，占用磁盘约 ${size.disk}` : "首次需要下载程序、依赖和模型";
}

/**
 * 参考录音对 GPT-SoVITS v5 够不够用：要 3～10 秒并带原话。
 * 没保存过录音时用内置示例，没问题；返回需要用户处理的一句话，没问题返回空串。
 */
export function gptSovitsV5ReferenceHint(cloneRef) {
  if (!cloneRef?.configured) return "";
  const seconds = Number(cloneRef.duration_secs);
  const lengthOk = Number.isFinite(seconds) && seconds >= 3 && seconds <= 10;
  const hasText = String(cloneRef.transcript || "").trim() !== "";
  return lengthOk && hasText ? "" : "v5 需要 3～10 秒录音并填写原话";
}

/** 当前设置是否正是这套组合。 */
export function comboActive(combo, settings) {
  const value = settings || {};
  const same = (on, model, want) => (want ? Boolean(on) && model === want : !on);
  return (
    same(value.vad, value.vad_model, combo.vad) &&
    same(value.kws, value.kws_model, combo.kws) &&
    same(value.asr, value.asr_model, combo.asr) &&
    same(value.tts, value.tts_model, combo.tts)
  );
}

export function builtinSectionSourceView(section, status) {
  if (section === "jev") {
    const jevOn = Boolean(status?.local?.settings?.jev_filter_enabled ?? status?.jev?.voice_enabled);
    const jevProfiles = jevCloudProfiles(status);
    const activeJevPid = status?.jev?.active_id || jevProfiles[0]?.id || "";
    const activeJevProf = jevProfiles.find((p) => p.id === activeJevPid) || jevProfiles[0] || null;
    const activeJevUrl = activeJevProf?.url || status?.jev?.url || DEFAULT_JEV_DECISIONS_URL;
    const defaultCloudModel = isTypeSafeHttpsUrl(activeJevUrl) ? DEFAULT_TYPESAFE_JEV_MODEL : DEFAULT_JEV_MODEL;
    const rawJevModel = status?.local?.settings?.jev_model || status?.jev?.model || defaultCloudModel;
    const activeLocalId = canonicalLocalJevModel(rawJevModel);
    const isCurrentLocal = Boolean(activeLocalId);
    const cloudModel = isCurrentLocal ? defaultCloudModel : rawJevModel;
    const allLocal = Array.isArray(status?.local?.models) ? status.local.models : [];
    const catalogJevItems = allLocal.filter((m) => m && m.kind === "jev");
    const localSpecs = catalogJevItems.length > 0 ? catalogJevItems : LOCAL_JEV_FALLBACK_MODELS;
    const localOptions = localSpecs.map((item) => {
      const installed = catalogJevItems.length > 0 ? Boolean(item.installed && !item.runtime_missing) : isSpecificLocalJevInstalled(status, item.id);
      return {
        value: `local:${item.id}`,
        id: item.id,
        modelLabel: item.label,
        isLocal: true,
        installed,
        runtimeMissing: Boolean(item.runtime_missing),
        label: `本地 · ${item.label}${installed ? "" : item.runtime_missing ? "（缺少推理组件）" : "（未下载）"}`,
      };
    });
    const selectedLocalOption = isCurrentLocal
      ? localOptions.find((item) => item.id === activeLocalId) || null
      : null;
    const selectedLocalModel = isCurrentLocal
      ? catalogJevItems.find((item) => item.id === activeLocalId) ||
        (selectedLocalOption
          ? { id: selectedLocalOption.id, label: selectedLocalOption.modelLabel, installed: selectedLocalOption.installed }
          : null)
      : null;
    const installedLocalModel =
      (selectedLocalModel && selectedLocalModel.installed ? selectedLocalModel : null) ||
      catalogJevItems.find((item) => item.installed) ||
      (localOptions.find((item) => item.installed)
        ? {
            id: localOptions.find((item) => item.installed).id,
            label: localOptions.find((item) => item.installed).modelLabel,
            installed: true,
          }
        : null);
    const activeLocalInstalled = Boolean(selectedLocalOption?.installed);
    const voiceJevRegistryReady = Boolean(
      status?.registry_bindings?.voice_jev?.binding_mode === "registry_ref" &&
        status?.registry_bindings?.voice_jev?.valid,
    );
    const activeOwnKeySet = activeJevProf ? Boolean(activeJevProf.key_set) : Boolean(status?.jev?.key_set);
    const isActiveOpenRouter = isOpenRouterHttpsUrl(activeJevUrl);
    const cloudKeyReady = Boolean(
      voiceJevRegistryReady ||
        activeOwnKeySet ||
        (isActiveOpenRouter && status?.jev?.openrouter_llm_key_set) ||
        (!isCurrentLocal && !activeJevProf && isActiveOpenRouter && status?.local?.jev_key_configured),
    );
    const currentReady = isCurrentLocal ? activeLocalInstalled : cloudKeyReady;
    const useProfileItems =
      jevProfiles.length > 1 ||
      jevProfiles.some((p) => p.name || (p.url && p.url !== DEFAULT_JEV_DECISIONS_URL));
    const presets = JEV_PRESET_MODELS.some((item) => item.id === cloudModel)
      ? JEV_PRESET_MODELS
      : [{ id: cloudModel, hint: "当前选用" }, ...JEV_PRESET_MODELS];
    const cloudJevOptions = useProfileItems
      ? jevProfiles.map((p) => {
          const pUrl = p.url || DEFAULT_JEV_DECISIONS_URL;
          const ready = Boolean(
            p.key_set ||
              (isOpenRouterHttpsUrl(pUrl) && status?.jev?.openrouter_llm_key_set),
          );
          const pDefaultModel = isTypeSafeHttpsUrl(pUrl) ? DEFAULT_TYPESAFE_JEV_MODEL : DEFAULT_JEV_MODEL;
          return {
            value: `jev_profile:${p.id}`,
            id: p.id,
            profileId: p.id,
            modelLabel: p.model || pDefaultModel,
            isLocal: false,
            installed: ready,
            label: `云端 · ${formatCloudProfileLabel(p, "jev")}${ready ? "" : "（需配密钥）"}`,
          };
        })
      : presets.map((item) => ({
          value: `jev:${item.id}`,
          id: item.id,
          modelLabel: item.id,
          isLocal: false,
          installed: cloudKeyReady,
          label: `开启 · ${item.id}${item.id === DEFAULT_JEV_MODEL ? "（推荐）" : ""}${cloudKeyReady ? "" : "（需配密钥）"}`,
        }));
    const addNewJevOpt =
      Array.isArray(status?.jev?.profiles) && jevProfiles.length < 16
        ? [{ value: "jev:__new__", isNewCloud: true, installed: true, label: "+ 新增云端 Jev…" }]
        : [];
    const options = [
      { value: "off", label: "关闭（仅本地 0ms 规则）", installed: true },
      ...cloudJevOptions,
      ...localOptions,
      ...addNewJevOpt,
    ];
    const activeLocalLabel = selectedLocalModel?.label || activeLocalId || "本地决策模型";
    const activeCloudLabel = useProfileItems && activeJevProf ? formatCloudProfileLabel(activeJevProf, "jev") : cloudModel;
    return {
      section: "jev",
      canUseLocal: true,
      source: jevOn ? (isCurrentLocal ? "local" : "jev") : "off",
      localOn: Boolean(jevOn && isCurrentLocal),
      localReady: currentReady,
      cloudConfigured: cloudKeyReady,
      cloudModel,
      activeText: jevOn
        ? isCurrentLocal
          ? activeLocalInstalled
            ? `本地（${activeLocalLabel}）`
            : `本地（${activeLocalLabel} · 未下载）`
          : currentReady
            ? `开启（${activeCloudLabel}）`
            : `开启（${activeCloudLabel} · 未配密钥）`
        : "关闭（仅本地 0ms 规则）",
      selectValue: jevOn
        ? isCurrentLocal
          ? `local:${activeLocalId}`
          : useProfileItems && activeJevPid
            ? `jev_profile:${activeJevPid}`
            : `jev:${cloudModel}`
        : "off",
      options,
      installedLocalModel,
      selectedLocalModel,
    };
  }
  const isVad = section === "vad";
  const entry = !isVad ? status?.models?.[section] : null;
  const hasProfiles = Array.isArray(entry?.profiles) && entry.profiles.length > 0;
  const activeProfileId = hasProfiles ? entry.active_id || entry.profiles[0].id : "";
  const activeProfile = hasProfiles
    ? entry.profiles.find((p) => p.id === activeProfileId) || entry.profiles[0]
    : null;
  const cloudConfigured = Boolean(entry?.configured);
  const cloudModel = entry?.model || "";
  const defaultValue = isVad ? "energy" : "cloud";
  const defaultOptionLabel = isVad
    ? "内置能量判停（免下载）"
    : cloudConfigured
      ? `云端（${entry?.kind === "doubao" ? `豆包 · ${cloudModel}` : entry?.kind === "dashscope" ? `千问 · ${cloudModel}` : entry?.kind === "edge" ? `微软 Edge · ${entry.voice || cloudModel}` : entry?.kind === "gpt_sovits" ? `自建克隆 · ${cloudModel}` : cloudModel}）`
      : "云端（未配置）";
  const cloudProfileOptions = hasProfiles
    ? entry.profiles.map((p) => {
        const isKeylessKind =
          p.kind === "edge" ||
          p.kind === "gpt_sovits" ||
          /^http:\/\/(?:127\.0\.0\.1|localhost|\[::1\])(?::\d+)?(?:\/|$)/i.test(String(p.url || "").trim());
        const needsKey = (section === "asr" || section === "tts") && !isKeylessKind && !p.key_set;
        return {
          value: `cloud:${p.id}`,
          profileId: p.id,
          installed: true,
          needsKey,
          label: `云端 · ${formatCloudProfileLabel(p, section)}${needsKey ? "（需配密钥）" : ""}`,
        };
      })
    : [{ value: defaultValue, label: defaultOptionLabel, installed: true }];
  const addNewCloudOption =
    hasProfiles && entry.profiles.length < 16
      ? [{ value: "cloud:__new__", isNewCloud: true, installed: true, label: "+ 新增云端供应商…" }]
      : [];
  const colab = status?.local?.colab;
  const colabActive = Boolean(colab?.active);
  if (section === "llm") {
    if (colabActive) {
      return {
        section,
        canUseLocal: false,
        source: "colab",
        localOn: false,
        localReady: true,
        cloudConfigured: true,
        cloudModel: "qwen3-vl-8b",
        activeText: "Colab T4 联动（qwen3-vl-8b）",
        selectValue: "colab",
        options: [{ value: "colab", label: "Colab T4 联动（qwen3-vl-8b · 多模态+看图）", installed: true }],
        installedLocalModel: null,
        selectedLocalModel: null,
      };
    }
    return {
      section,
      canUseLocal: false,
      source: "cloud",
      localOn: false,
      localReady: false,
      cloudConfigured,
      cloudModel,
      activeText: hasProfiles && activeProfile
        ? `云端（${formatCloudProfileLabel(activeProfile, "llm")}）`
        : cloudConfigured
          ? `云端（${cloudModel}）`
          : "未配置",
      selectValue: hasProfiles ? `cloud:${activeProfileId}` : "cloud",
      options: [...cloudProfileOptions, ...addNewCloudOption],
      installedLocalModel: null,
      selectedLocalModel: null,
    };
  }
  const localSettings = localSettingsForm(status?.local?.settings);
  const localOn = Boolean(status?.local?.settings?.[section]);
  const allLocal = Array.isArray(status?.local?.models) ? status.local.models : [];
  const kindModels = allLocal.filter((item) => item && item.kind === section);
  const selectedId = localSettings[`${section}_model`];
  const selectedLocalModel = kindModels.find((item) => item.id === selectedId) || kindModels[0] || null;
  const installedLocalModel =
    selectedLocalModel && selectedLocalModel.installed
      ? selectedLocalModel
      : kindModels.find((item) => item.installed) || null;
  if (section === "tts" && colabActive) {
    return {
      section,
      canUseLocal: true,
      source: "colab",
      localOn: false,
      localReady: true,
      cloudConfigured: true,
      cloudModel: "qwen3-tts",
      activeText: "Colab T4 联动（qwen3-tts · 550W 克隆声）",
      selectValue: "colab",
      options: [{ value: "colab", label: "Colab T4 联动（qwen3-tts · 550W 克隆声）", installed: true }],
      installedLocalModel,
      selectedLocalModel,
    };
  }
  const managedClone = section === "tts" ? managedCloneActive(status) : null;
  const managedIndex = Boolean(managedClone);
  const localReady = managedIndex ? managedClone.ready : Boolean(localOn && selectedLocalModel?.installed && !selectedLocalModel?.runtime_missing);
  const source = managedIndex ? "managed_index" : localOn ? "local" : defaultValue;
  const activeText = managedIndex ? (localReady ? `本机声音克隆（${managedClone.name}）` : `本机声音克隆（${managedClone.name} · 需重新准备）`) : localOn
    ? selectedLocalModel?.installed
      ? `本地（${selectedLocalModel.label}${selectedLocalModel.runtime_missing ? " · 缺少推理组件" : ""}）`
      : `本地（${selectedLocalModel?.label || "未下载"} · 未安装）`
    : hasProfiles && activeProfile
      ? `云端（${formatCloudProfileLabel(activeProfile, section)}）`
      : defaultOptionLabel;
  const localOptions =
    kindModels.length > 0
      ? kindModels.map((item) => ({
          value: `local:${item.id}`,
          id: item.id,
          modelLabel: item.label,
          installed: Boolean(item.installed && !item.runtime_missing),
          runtimeMissing: Boolean(item.runtime_missing),
          label: `本地 · ${item.label}${item.runtime_missing ? "（缺少推理组件）" : ""}${isRecommendedLocalModel(section, item.id) ? " · 推荐" : ""}${item.installed ? "" : "（未下载）"}`,
        }))
      : [
          {
            value: "local",
            id: selectedId,
            modelLabel: "本地模型",
            installed: false,
            label: "本地模型（未下载）",
          },
        ];
  const selectValue = managedIndex ? "managed_index" : localOn
    ? selectedLocalModel
      ? `local:${selectedLocalModel.id}`
      : "local"
    : hasProfiles
      ? `cloud:${activeProfileId}`
      : defaultValue;
  return {
    section,
    canUseLocal: true,
    source,
    localOn,
    localReady,
    cloudConfigured,
    cloudModel,
    activeText,
    selectValue,
    options: isVad
      ? [{ value: defaultValue, label: defaultOptionLabel, installed: true }, ...localOptions]
      : [...(managedIndex ? [{ value: "managed_index", installed: localReady, label: activeText }] : []),
          ...cloudProfileOptions, ...localOptions, ...addNewCloudOption],
    installedLocalModel,
    selectedLocalModel,
  };
}

/**
 * 生成将某个分区（asr / tts / vad / jev）在顶部下拉框切换后的 localSave 载荷。
 */
export function builtinSourceSwitchPayload(status, section, targetSource) {
  if (section === "jev") {
    let form = localSettingsForm(status?.local?.settings);
    const target = String(targetSource || "");
    if (target === "off") {
      form = { ...form, jev_filter_enabled: false };
    } else if (target.startsWith("local:")) {
      const localId = canonicalLocalJevModel(target.slice("local:".length));
      if (!localId) return null;
      form = { ...form, jev_filter_enabled: true, jev_model: localId };
    } else if (target.startsWith("jev_profile:")) {
      const pid = target.slice("jev_profile:".length).trim();
      if (!pid) return null;
      const prof = jevCloudProfiles(status).find((p) => p.id === pid);
      const defaultProfModel = isTypeSafeHttpsUrl(prof?.url) ? DEFAULT_TYPESAFE_JEV_MODEL : DEFAULT_JEV_MODEL;
      form = {
        ...form,
        jev_filter_enabled: true,
        jev_model: prof?.model || defaultProfModel,
      };
      const payload = localSettingsPayload(form);
      return { ...payload, jev_active_profile: pid };
    } else if (target.startsWith("jev:")) {
      const rawId = target.slice("jev:".length).trim() || DEFAULT_JEV_MODEL;
      const maybeLocal = canonicalLocalJevModel(rawId);
      if (maybeLocal) {
        form = { ...form, jev_filter_enabled: true, jev_model: maybeLocal };
      } else {
        if (jevModelError(rawId, status?.jev?.url || "")) return null;
        form = { ...form, jev_filter_enabled: true, jev_model: rawId };
      }
    } else {
      return null;
    }
    return localSettingsPayload(form);
  }
  if (section !== "asr" && section !== "tts" && section !== "vad") return null;
  const allLocal = Array.isArray(status?.local?.models) ? status.local.models : [];
  let form = localSettingsForm(status?.local?.settings);
  const target = String(targetSource || "");
  if (target.startsWith("local:")) {
    const modelId = target.slice("local:").length ? target.slice("local:".length).trim() : "";
    if (modelId) {
      form = selectLocalModel(form, allLocal, section, modelId);
    }
    form = { ...form, [section]: true };
  } else if (target === "local") {
    const view = builtinSectionSourceView(section, status);
    if (view.installedLocalModel && view.installedLocalModel.id !== form[`${section}_model`]) {
      form = selectLocalModel(form, allLocal, section, view.installedLocalModel.id);
    }
    form = { ...form, [section]: true };
  } else {
    form = { ...form, [section]: false };
  }
  const payload = localSettingsPayload(form);
  if (target.startsWith("cloud:") && target !== "cloud:__new__" && (section === "asr" || section === "tts")) {
    const pid = target.slice("cloud:".length).trim();
    if (pid) payload[`${section}_active_profile`] = pid;
  }
  return payload;
}

/**
 * 生成顶部混搭栏单分区切换的最小增量补丁（仅提交本次切换涉及的字段，避免覆盖其他分组在途或刚保存的改动）。
 */
export function builtinSourceSwitchPatch(status, section, targetSource) {
  const target = String(targetSource || "");
  if (section === "llm") {
    if (target.startsWith("cloud:") && target !== "cloud:__new__") {
      const pid = target.slice("cloud:".length).trim();
      return pid ? { llm_active_profile: pid } : null;
    }
    return null;
  }
  if (section === "jev") {
    if (target === "off") {
      return { jev_filter_enabled: false };
    }
    if (target.startsWith("local:")) {
      const localId = canonicalLocalJevModel(target.slice("local:".length));
      if (!localId) return null;
      return { jev_filter_enabled: true, jev_model: localId };
    }
    if (target.startsWith("jev_profile:")) {
      const pid = target.slice("jev_profile:".length).trim();
      return pid ? { jev_filter_enabled: true, jev_active_profile: pid } : null;
    }
    if (target.startsWith("jev:")) {
      const rawId = target.slice("jev:".length).trim() || DEFAULT_JEV_MODEL;
      const maybeLocal = canonicalLocalJevModel(rawId);
      if (maybeLocal) {
        return { jev_filter_enabled: true, jev_model: maybeLocal };
      }
      if (jevModelError(rawId, status?.jev?.url || "")) return null;
      return { jev_filter_enabled: true, jev_model: rawId };
    }
    return null;
  }
  if ((section === "asr" || section === "tts") && target.startsWith("cloud:") && target !== "cloud:__new__") {
    const pid = target.slice("cloud:".length).trim();
    if (!pid) return null;
    return { [section]: false, [`${section}_active_profile`]: pid };
  }
  const full = builtinSourceSwitchPayload(status, section, targetSource);
  if (!full) return null;
  const keys =
    section === "tts"
      ? ["tts", "tts_model", "tts_speaker"]
      : [section, `${section}_model`];
  return Object.fromEntries(keys.map((key) => [key, full[key]]));
}
