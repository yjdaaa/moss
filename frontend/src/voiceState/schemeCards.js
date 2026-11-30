// 一键套用方案卡片：方案定义、下载进度聚合、按钮状态与本机实测缓存（内置语音技术书 n165）。

import { formatVoiceSeconds } from "./diagnostics.js";
import { localModelView } from "./localModels.js";
import { comboActive, comboMissingModels, comboModelIds, comboPatch } from "./modelSources.js";
import { CHAIN_FIRST_AUDIO_HINT } from "./pipelineTest.js";

export const SCHEME_LATENCY_STORAGE_KEY = "moss_voice_scheme_latency_v1";
export const SCHEME_NEED_DOWNLOAD_TEXT = "请先点一键使用下载";

/**
 * 语音中心「本地模型」顶部的 4 张一键套用方案卡片。
 * 全部映射自 `crates/moss-voice/src/local_models.rs` 现有模型 ID，不改动用户当前选用的大模型。
 */
export const VOICE_SCHEME_CARDS = [
  {
    id: "moss_recommended",
    title: "当前最稳 · MOSS 推荐",
    modelSegments: ["听：Silero v6.2 + 命令词抗噪", "识别：Qwen3-ASR", "说：Qwen3-TTS 1.7B", "大模型：沿用当前"],
    modelsLine: "听：Silero v6.2 + 命令词抗噪 · 识别：Qwen3-ASR · 说：Qwen3-TTS 1.7B · 大模型：沿用当前",
    publishedSpeed: null,
    realWorldNote: "小智真机实测（独显 + 云端大模型）：说完约 1.7 秒开口，开本地 Jev 约 2.4 秒",
    vad: "silero_vad_v6",
    kws: "kws_zipformer_zh",
    denoise: null,
    turn: null,
    asr: "qwen3_asr_0_6b",
    tts: "qwen3_tts_1_7b",
  },
  {
    id: "echokit",
    title: "全本地省钱 · 参考 EchoKit",
    modelSegments: ["听：Silero v6.2", "识别：SenseVoice", "说：Kokoro", "大模型：沿用当前"],
    modelsLine: "听：Silero v6.2 · 识别：SenseVoice · 说：Kokoro · 大模型：沿用当前",
    publishedSpeed: "用户反馈本机全本地约 0.7 秒开口（个例，非统一测试）",
    vad: "silero_vad_v6",
    kws: null,
    denoise: null,
    turn: null,
    asr: "sense_voice",
    tts: "kokoro",
  },
  {
    id: "pipecat",
    title: "判停优先 · 参考 Pipecat",
    modelSegments: ["听：Silero v6.2", "判断说完：Smart Turn", "识别：流式 Zipformer", "说：Kokoro", "大模型：沿用当前"],
    modelsLine: "听：Silero v6.2 · 判断说完：Smart Turn · 识别：流式 Zipformer · 说：Kokoro · 大模型：沿用当前",
    publishedSpeed: "第三方测：云端组合约 0.41 秒开口（Deepgram+Claude+Cartesia，未公开测试方法）",
    vad: "silero_vad_v6",
    kws: null,
    denoise: null,
    turn: "smart_turn_v3",
    asr: "x_asr_streaming",
    tts: "kokoro",
  },
  {
    id: "ten",
    title: "TEN 风格 · 参考声网 TEN",
    modelSegments: ["听：TEN VAD", "判断说完：Smart Turn", "识别：流式 Zipformer", "说：Kokoro", "大模型：沿用当前"],
    modelsLine: "听：TEN VAD · 判断说完：Smart Turn · 识别：流式 Zipformer · 说：Kokoro · 大模型：沿用当前",
    publishedSpeed: "声网建议：识别 0.4～0.7 秒 + 大模型首字 0.25～1 秒（预算，非实测）",
    vad: "ten_vad",
    kws: null,
    denoise: null,
    turn: "smart_turn_v3",
    asr: "x_asr_streaming",
    tts: "kokoro",
  },
];

export function readSchemeLatencies(storage = globalThis.localStorage) {
  try {
    const raw = storage?.getItem?.(SCHEME_LATENCY_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object") return {};
    const clean = {};
    for (const [id, entry] of Object.entries(parsed)) {
      const ms = typeof entry === "number" ? entry : entry?.firstAudioMs;
      if (typeof ms === "number" && Number.isFinite(ms) && ms >= 0) {
        clean[id] = ms;
      }
    }
    return clean;
  } catch {
    return {};
  }
}

export function writeSchemeLatency(schemeId, firstAudioMs, storage = globalThis.localStorage) {
  const prev = readSchemeLatencies(storage);
  if (!(typeof firstAudioMs === "number" && Number.isFinite(firstAudioMs) && firstAudioMs >= 0)) {
    return prev;
  }
  const next = { ...prev, [schemeId]: Math.round(firstAudioMs) };
  try {
    storage?.setItem?.(SCHEME_LATENCY_STORAGE_KEY, JSON.stringify(next));
  } catch {
    // 浏览器存储不可用时仍保留内存态显示
  }
  return next;
}

export function schemeMeasuredText(firstAudioMs) {
  if (typeof firstAudioMs === "number" && Number.isFinite(firstAudioMs) && firstAudioMs >= 0) {
    return `这台电脑实测：约 ${formatVoiceSeconds(firstAudioMs)} 秒（估算）`;
  }
  return "这台电脑实测：还没测";
}

export function schemeDownloadProgress(scheme, models = [], batchIds = null) {
  const list = Array.isArray(models) ? models : [];
  const requiredIds = comboModelIds(scheme);
  const items = requiredIds.map((id) => list.find((m) => m?.id === id) || { id, label: id, installed: false });
  const anyDownloading = items.some((m) => !m.installed && localModelView(m).canCancel);
  if (!anyDownloading) {
    return { downloading: false, percent: null, label: "" };
  }
  const scopeSet = Array.isArray(batchIds) && batchIds.length > 0
    ? new Set(batchIds)
    : new Set(items.filter((m) => !m.installed).map((m) => m.id));
  const tracked = items.filter((m) => scopeSet.has(m.id));
  let sumDone = 0;
  let sumTotal = 0;
  for (const m of tracked.length > 0 ? tracked : items) {
    const progress = m.progress;
    const weight = Math.max(1, Number(m.size || progress?.total || 100));
    sumTotal += weight;
    if (m.installed) {
      sumDone += weight;
    } else if (progress?.state === "verifying" || progress?.state === "installing") {
      sumDone += weight * 0.99;
    } else if (
      (progress?.state === "downloading" || progress?.state === "preparing_runtime") &&
      Number(progress?.total) > 0
    ) {
      const ratio = Math.max(0, Math.min(1, (Number(progress.done) || 0) / Number(progress.total)));
      sumDone += weight * ratio;
    }
  }
  const percent = sumTotal > 0 ? Math.min(99, Math.max(0, Math.floor((sumDone / sumTotal) * 100))) : 0;
  return { downloading: true, percent, label: `下载中 ${percent}%` };
}

export function schemeCardView(scheme, status, opts = {}) {
  const models = Array.isArray(status?.local?.models) ? status.local.models : [];
  const settings = status?.local?.settings || {};
  const catalogReady = models.length > 0;
  const missingModels = comboMissingModels(scheme, models);
  const active = catalogReady && missingModels.length === 0 && comboActive(scheme, settings);
  const batchIds = opts.activeBatch?.id === scheme.id ? opts.activeBatch.batchIds : null;
  const dl = schemeDownloadProgress(scheme, models, batchIds);
  const isStartingDownload = opts.startingId === scheme.id;
  const isApplying = opts.applyingId === scheme.id;
  const isTesting = opts.testingId === scheme.id;

  const requiredIds = comboModelIds(scheme);
  const failedModel = models.find(
    (m) => requiredIds.includes(m?.id) && !m?.installed && m?.progress?.state === "failed",
  );
  const errorText = String(
    opts.errors?.[scheme.id] ||
      (failedModel ? failedModel.progress?.message || `${failedModel.label || failedModel.id} 下载失败` : ""),
  ).trim();
  const noteText = String(opts.notes?.[scheme.id] || "").trim();

  let primaryButton;
  if (active) {
    primaryButton = { state: "active", label: "使用中", disabled: true, percent: null };
  } else if (dl.downloading || isStartingDownload) {
    const percent = dl.downloading ? dl.percent : 0;
    primaryButton = {
      state: "downloading",
      label: dl.downloading ? dl.label : "下载中 0%",
      disabled: true,
      percent,
    };
  } else if (isApplying) {
    primaryButton = { state: "applying", label: "套用中…", disabled: true, percent: null };
  } else if (errorText) {
    primaryButton = { state: "retry", label: "重试", disabled: Boolean(opts.busy || isTesting), percent: null };
  } else {
    primaryButton = { state: "ready", label: "一键使用", disabled: Boolean(opts.busy || isTesting), percent: null };
  }

  const testButton = isTesting
    ? { label: "测速中…", disabled: true }
    : {
        label: "测一下",
        disabled: Boolean(opts.busy || opts.testingId || dl.downloading || isStartingDownload || isApplying),
      };

  const cachedMs = opts.latencies?.[scheme.id];
  const measured = typeof cachedMs === "number" && Number.isFinite(cachedMs) && cachedMs >= 0;

  const modelSegments = Array.isArray(scheme.modelSegments)
    ? scheme.modelSegments.filter(Boolean)
    : String(scheme.modelsLine || "")
        .split(/\s*(?:｜|·)\s*/)
        .filter(Boolean);

  return {
    id: scheme.id,
    title: scheme.title,
    modelsLine: scheme.modelsLine,
    modelSegments,
    publishedSpeed: scheme.publishedSpeed,
    realWorldNote: scheme.realWorldNote || null,
    active,
    missingModels,
    patch: comboPatch(scheme),
    measured,
    measuredMs: measured ? cachedMs : null,
    measuredText: schemeMeasuredText(cachedMs),
    measuredHint: measured ? CHAIN_FIRST_AUDIO_HINT : "",
    primaryButton,
    testButton,
    errorText,
    noteText,
  };
}
