// 一键套用方案卡片：方案定义、下载进度聚合、按钮状态与真机/试跑耗时记录（内置语音技术书 n165 / n199）。

import { formatVoiceSeconds } from "./diagnostics.js";
import { localModelView } from "./localModels.js";
import { RECOMMENDED_LOCAL_MODELS, comboActive, comboMissingModels, comboModelIds, comboPatch } from "./modelSources.js";
import { CHAIN_FIRST_AUDIO_HINT } from "./pipelineTest.js";

export const SCHEME_LATENCY_STORAGE_KEY = "moss_voice_scheme_latency_v1";
export const SCHEME_NEED_DOWNLOAD_TEXT = "请先点「一键下载并使用」下载";
/** 真机实测滑动窗口：保留最近 10 轮有效对话，取窗口内中位数作主显示（悬停看最快/最慢与试跑估算），随新对话动态更新。 */
export const SCHEME_REAL_WINDOW = 10;
/** 已处理轮次去重表容量（严格大于后端 `DiagnosticsLog::MAX_TIMINGS = 50`，防止旧轮次挤出后倒灌重复写盘）。 */
const MAX_SEEN_TURNS = 128;

/**
 * 语音中心「本地模型」顶部的 4 张一键套用方案卡片。
 * 全部映射自 `crates/moss-voice/src/local_models.rs` 现有本地模型 ID，大模型一律沿用上方当前配置；
 * 不写死任何固定秒数或外部异构参考延迟，耗时完全以本机实际试跑与小智真机对话记录为准。
 */
export const VOICE_SCHEME_CARDS = [
  {
    id: "moss_recommended",
    title: "抗噪最稳 · MOSS 推荐",
    modelSegments: ["听：Silero v6.2 + 命令词抗噪", "识别：Qwen3-ASR", "说：Qwen3-TTS 1.7B", "大模型：沿用当前"],
    modelsLine: "听：Silero v6.2 + 命令词抗噪 · 识别：Qwen3-ASR · 说：Qwen3-TTS 1.7B · 大模型：沿用当前",
    sceneNote: "车间风扇气泵响也听得准、声音最自然；合成包约 2.3 GB，适合独显或 Apple 芯片电脑",
    vad: "silero_vad_v6",
    kws: "kws_zipformer_zh",
    asr: "qwen3_asr_0_6b",
    tts: "qwen3_tts_1_7b",
  },
  {
    id: "echokit",
    title: "轻量省内存 · 老电脑友好",
    modelSegments: ["听：Silero v6.2", "识别：SenseVoice", "说：Kokoro", "大模型：沿用当前"],
    modelsLine: "听：Silero v6.2 · 识别：SenseVoice · 说：Kokoro · 大模型：沿用当前",
    sceneNote: "整套约 510 MB，核显或老电脑也能顺畅跑；持续机器大噪音下错字比 Qwen3-ASR 略多",
    vad: "silero_vad_v6",
    kws: null,
    asr: "sense_voice",
    tts: "kokoro",
  },
  {
    id: "pipecat",
    title: "边说边识别 · 快响应",
    modelSegments: ["听：Silero v6.2", "识别：X-ASR 流式", "说：Kokoro", "大模型：沿用当前"],
    modelsLine: "听：Silero v6.2 · 识别：X-ASR 流式 · 说：Kokoro · 大模型：沿用当前",
    sceneNote: "说话同时增量出字、说完收尾快，兼顾车间抗噪；仅支持中英文",
    vad: "silero_vad_v6",
    kws: null,
    asr: "x_asr_streaming",
    tts: "kokoro",
  },
  {
    id: "ten",
    title: "安静环境 · 超轻判停",
    modelSegments: ["听：TEN-VAD", "识别：X-ASR 流式", "说：Kokoro", "大模型：沿用当前"],
    modelsLine: "听：TEN-VAD · 识别：X-ASR 流式 · 说：Kokoro · 大模型：沿用当前",
    sceneNote: "判停体积极小、安静房间切句灵敏；环境有敲击或风扇声建议选前两套",
    vad: "ten_vad",
    kws: null,
    asr: "x_asr_streaming",
    tts: "kokoro",
  },
];

function isFiniteNonNeg(v) {
  return typeof v === "number" && Number.isFinite(v) && v >= 0;
}

function sanitizeModelTag(raw, collapseWhitespace = false) {
  const trimmed = String(raw || "").trim();
  if (!trimmed || trimmed.length > 120) return "";
  if (/[\u0000-\u001f\u007f]/.test(trimmed)) return "";
  if (!collapseWhitespace && /\s/.test(trimmed)) return "";
  if (/\b(?:bearer|token|api_key|secret|password)\b\s+\S/i.test(trimmed)) return "";
  const s = collapseWhitespace ? trimmed.replace(/\s+/g, "_") : trimmed;
  if (!s || s.length > 120) return "";
  if (
    s.includes("://") ||
    s.includes("..") ||
    /[?&=#\\@|]/.test(s) ||
    s.startsWith("/") ||
    s.startsWith("~") ||
    /^[A-Za-z]:(?:$|[/\\])/.test(s)
  ) {
    return "";
  }
  const lower = s.toLowerCase();
  if (
    lower === "fallback" ||
    lower === "unknown" ||
    lower.startsWith("sk-") ||
    lower.startsWith("bearer") ||
    lower.includes("api_key")
  ) {
    return "";
  }
  if (/\b(?:\d{1,3}\.){3}\d{1,3}\b/.test(s)) {
    return "";
  }
  return s;
}

function sanitizeSchemeLlmId(raw) {
  return sanitizeModelTag(raw, false);
}

function isComboStructuredKey(key) {
  if (typeof key !== "string" || !key.includes("|")) return false;
  const atIdx = key.indexOf("@");
  const base = atIdx >= 0 ? key.slice(0, atIdx) : key;
  const llm = atIdx >= 0 ? key.slice(atIdx + 1) : "";
  if (base.split("|").length !== 4) return false;
  if (atIdx >= 0 && !sanitizeSchemeLlmId(llm)) return false;
  return true;
}

function stripLegacyBareKeys(map) {
  if (!map || typeof map !== "object") return {};
  const clean = {};
  for (const [k, v] of Object.entries(map)) {
    if (!isComboStructuredKey(k)) continue;
    const rec = normalizeRecord(v);
    if (rec) clean[k] = rec;
  }
  return clean;
}

function normalizeSamples(raw) {
  if (!Array.isArray(raw)) return [];
  return raw
    .filter(isFiniteNonNeg)
    .map((v) => Math.round(v))
    .slice(-SCHEME_REAL_WINDOW);
}

function normalizeRecord(entry) {
  if (isFiniteNonNeg(entry)) {
    return { realSamplesMs: [], realUpdatedAtMs: null, estimateMs: Math.round(entry), estimateUpdatedAtMs: null, seenTurns: [] };
  }
  if (!entry || typeof entry !== "object") return null;
  const realSamplesMs = normalizeSamples(entry.realSamplesMs ?? entry.real_samples_ms);
  const rawEst = entry.estimateMs ?? entry.estimate_ms ?? entry.firstAudioMs;
  const estimateMs = isFiniteNonNeg(rawEst) ? Math.round(rawEst) : null;
  const rawRealAt = entry.realUpdatedAtMs ?? entry.real_updated_at_ms;
  const rawEstAt = entry.estimateUpdatedAtMs ?? entry.estimate_updated_at_ms;
  const seenTurns = Array.isArray(entry.seenTurns) ? entry.seenTurns.map(String).slice(-MAX_SEEN_TURNS) : [];
  if (realSamplesMs.length === 0 && estimateMs === null) return null;
  return {
    realSamplesMs,
    realUpdatedAtMs: isFiniteNonNeg(rawRealAt) ? Math.round(rawRealAt) : null,
    estimateMs,
    estimateUpdatedAtMs: isFiniteNonNeg(rawEstAt) ? Math.round(rawEstAt) : null,
    seenTurns,
  };
}

export function activeSchemeLlmId(status) {
  if (status?.local?.colab?.active) {
    const colabModel = sanitizeSchemeLlmId(status?.local?.colab?.llm_model);
    return colabModel ? `colab/${colabModel}` : "";
  }
  return sanitizeSchemeLlmId(status?.models?.llm?.model);
}

export function schemeBaseComboKey(scheme) {
  const vad = scheme?.vad || "energy";
  const kws = scheme?.vad && scheme?.kws ? scheme.kws : "-";
  return `${vad}|${kws}|${scheme?.asr || ""}|${scheme?.tts || ""}`;
}

export function schemeComboKey(scheme, status = null) {
  const base = schemeBaseComboKey(scheme);
  const llm = activeSchemeLlmId(status);
  return llm ? `${base}@${llm}` : base;
}

export function readSchemeLatencies(storage = globalThis.localStorage) {
  try {
    const raw = storage?.getItem?.(SCHEME_LATENCY_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object") return {};
    return stripLegacyBareKeys(parsed);
  } catch {
    return {};
  }
}

function persistLatencyMap(map, storage = globalThis.localStorage) {
  try {
    storage?.setItem?.(SCHEME_LATENCY_STORAGE_KEY, JSON.stringify(map));
  } catch {
    // 浏览器存储不可用时仍保留内存态显示
  }
  return map;
}

export function writeSchemeLatency(schemeKey, firstAudioMs, storage = globalThis.localStorage, prevMap = null) {
  const rawPrev = prevMap && typeof prevMap === "object" ? prevMap : readSchemeLatencies(storage);
  if (!isComboStructuredKey(schemeKey) || !isFiniteNonNeg(firstAudioMs)) return rawPrev;
  const prev = stripLegacyBareKeys(rawPrev);
  const existing = normalizeRecord(prev[schemeKey]) || {
    realSamplesMs: [],
    realUpdatedAtMs: null,
    estimateMs: null,
    estimateUpdatedAtMs: null,
    seenTurns: [],
  };
  const nowMs = Date.now();
  const next = {
    ...prev,
    [schemeKey]: {
      ...existing,
      estimateMs: Math.round(firstAudioMs),
      estimateUpdatedAtMs: Math.max(existing.estimateUpdatedAtMs || 0, nowMs),
    },
  };
  return persistLatencyMap(next, storage);
}

export function writeSchemeRealSample(schemeKey, voiceToVoiceMs, storage = globalThis.localStorage, opts = {}) {
  const rawPrev = opts.prevMap && typeof opts.prevMap === "object" ? opts.prevMap : readSchemeLatencies(storage);
  if (!isComboStructuredKey(schemeKey) || !isFiniteNonNeg(voiceToVoiceMs)) return rawPrev;
  const turnKey = opts.turnKey ? String(opts.turnKey) : "";
  const rawExisting = normalizeRecord(rawPrev[schemeKey]);
  if (turnKey && rawExisting?.seenTurns.includes(turnKey)) return rawPrev;
  const prev = stripLegacyBareKeys(rawPrev);
  const existing = rawExisting || {
    realSamplesMs: [],
    realUpdatedAtMs: null,
    estimateMs: null,
    estimateUpdatedAtMs: null,
    seenTurns: [],
  };
  const realSamplesMs = [...existing.realSamplesMs, Math.round(voiceToVoiceMs)].slice(-SCHEME_REAL_WINDOW);
  const seenTurns = turnKey ? [...existing.seenTurns, turnKey].slice(-MAX_SEEN_TURNS) : existing.seenTurns;
  const rawAt = isFiniteNonNeg(opts.atMs) ? Math.round(opts.atMs) : Date.now();
  const next = {
    ...prev,
    [schemeKey]: {
      ...existing,
      realSamplesMs,
      realUpdatedAtMs: Math.max(existing.realUpdatedAtMs || 0, rawAt),
      seenTurns,
    },
  };
  return persistLatencyMap(next, storage);
}

function parseTimingComboKey(item) {
  if (!item || item.simulated) return null;
  const ms = item.voice_to_voice_ms;
  if (!isFiniteNonNeg(ms)) return null;
  const models = Array.isArray(item.models) ? item.models : [];
  let vad = "";
  let kws = "-";
  let rawAsr = "";
  let rawTts = "";
  let rawLlm = "";
  let hasLlmTag = false;
  for (const raw of models) {
    const s = String(raw || "");
    if (s.startsWith("VAD:")) vad = s.slice(4).trim();
    else if (s.startsWith("Kws:")) kws = s.slice(4).trim() || "-";
    else if (s.startsWith("ASR:")) rawAsr = s.slice(4).trim();
    else if (s.startsWith("TTS:")) rawTts = s.slice(4).trim();
    else if (s.startsWith("LLM:")) {
      hasLlmTag = true;
      rawLlm = s.slice(4).trim();
    }
  }
  const asr = sanitizeModelTag(rawAsr, true);
  const tts = sanitizeModelTag(rawTts, true);
  if (!vad || !asr || !tts) return null;
  const llm = sanitizeSchemeLlmId(rawLlm);
  if (hasLlmTag && !llm) return null;
  const base = `${vad}|${kws}|${asr}|${tts}`;
  return {
    base,
    fullKey: llm ? `${base}@${llm}` : base,
    llm,
    ms: Math.round(ms),
    atMs: isFiniteNonNeg(item.at_ms) ? Math.round(item.at_ms) : 0,
    turnKey: `${item.session_id || ""}:${item.turn ?? ""}:${item.at_ms ?? ""}`,
  };
}

/**
 * 将 `status.timings` 中新增的真机有效对话轮次同步进前端本地记录表（无变化时原样返回原引用，避免重渲染）。
 */
export function syncSchemeLatenciesFromStatus(prevMap, status, storage = globalThis.localStorage) {
  const current = prevMap && typeof prevMap === "object" ? prevMap : {};
  const timings = Array.isArray(status?.timings) ? status.timings : [];
  if (timings.length === 0) return current;
  const validBaseSet = new Set(VOICE_SCHEME_CARDS.map((s) => schemeBaseComboKey(s)));
  // timings 在后端按新 → 旧排列：每组 fullKey 仅取最新前 SCHEME_REAL_WINDOW 条，再按旧 → 新写入
  const newestPerKey = new Map();
  for (let i = 0; i < timings.length; i += 1) {
    const parsed = parseTimingComboKey(timings[i]);
    if (!parsed || !validBaseSet.has(parsed.base)) continue;
    let bucket = newestPerKey.get(parsed.fullKey);
    if (!bucket) {
      bucket = [];
      newestPerKey.set(parsed.fullKey, bucket);
    }
    if (bucket.length < SCHEME_REAL_WINDOW) {
      bucket.push(parsed);
    }
  }
  let next = current;
  for (const [fullKey, newestFirst] of newestPerKey.entries()) {
    for (let i = newestFirst.length - 1; i >= 0; i -= 1) {
      const parsed = newestFirst[i];
      next = writeSchemeRealSample(fullKey, parsed.ms, storage, {
        prevMap: next,
        turnKey: parsed.turnKey,
        atMs: parsed.atMs || Date.now(),
      });
    }
  }
  return next;
}

function resolveSchemeLatencyRecord(scheme, status, localMap) {
  const base = schemeBaseComboKey(scheme);
  const llm = activeSchemeLlmId(status);
  const fullKey = llm ? `${base}@${llm}` : base;

  const backendMap = status?.scheme_latencies && typeof status.scheme_latencies === "object"
    ? status.scheme_latencies
    : null;
  let backendRec = backendMap ? normalizeRecord(backendMap[fullKey]) : null;
  if (!backendRec && backendMap && !llm) {
    let bestAt = -1;
    for (const [k, v] of Object.entries(backendMap)) {
      if (k === base || k.startsWith(`${base}@`)) {
        const cand = normalizeRecord(v);
        const at = Math.max(cand?.realUpdatedAtMs || 0, cand?.estimateUpdatedAtMs || 0);
        if (cand && at > bestAt) {
          bestAt = at;
          backendRec = cand;
        }
      }
    }
  }

  let localRec = null;
  if (localMap && typeof localMap === "object") {
    if (llm) {
      // 已明确配置大模型时严格按当前大模型隔离读取，不回退无 @llm 的裸键或旧版 scheme.id
      localRec = normalizeRecord(localMap[fullKey]);
    } else {
      localRec = normalizeRecord(localMap[base]);
      if (!localRec) {
        let bestAt = -1;
        for (const [k, v] of Object.entries(localMap)) {
          if (k.startsWith(`${base}@`)) {
            const cand = normalizeRecord(v);
            const at = Math.max(cand?.realUpdatedAtMs || 0, cand?.estimateUpdatedAtMs || 0);
            if (cand && at > bestAt) {
              bestAt = at;
              localRec = cand;
            }
          }
        }
      }
    }
  }

  let realSamplesMs;
  if (backendRec?.realSamplesMs?.length) {
    // 后端 timing_observer 先于 status.timings 同步落入内存表，已是严格超集，无需二次叠加
    realSamplesMs = [...backendRec.realSamplesMs].slice(-SCHEME_REAL_WINDOW);
  } else {
    realSamplesMs = localRec?.realSamplesMs?.length ? [...localRec.realSamplesMs] : [];
    const seenSet = new Set(localRec?.seenTurns || []);
    const timings = Array.isArray(status?.timings) ? status.timings : [];
    const unmatchedNewestFirst = [];
    let matchedCount = 0;
    for (let i = 0; i < timings.length; i += 1) {
      const parsed = parseTimingComboKey(timings[i]);
      if (!parsed || parsed.base !== base) continue;
      if (llm && parsed.llm !== llm) continue;
      // status.timings 严格按新 → 旧排列：命中已入库轮次或已集满最近窗口条数即刻停止，避免把第 11～50 条历史旧轮次倒灌进末尾
      if (seenSet.has(parsed.turnKey)) break;
      seenSet.add(parsed.turnKey);
      unmatchedNewestFirst.push(parsed.ms);
      matchedCount += 1;
      if (matchedCount >= SCHEME_REAL_WINDOW) break;
    }
    for (let i = unmatchedNewestFirst.length - 1; i >= 0; i -= 1) {
      realSamplesMs.push(unmatchedNewestFirst[i]);
    }
    realSamplesMs = realSamplesMs.slice(-SCHEME_REAL_WINDOW);
  }

  let estimateMs = null;
  const bEst = backendRec?.estimateMs ?? null;
  const lEst = localRec?.estimateMs ?? null;
  if (bEst !== null && lEst !== null) {
    estimateMs = (localRec?.estimateUpdatedAtMs || 0) > (backendRec?.estimateUpdatedAtMs || 0) ? lEst : bEst;
  } else {
    estimateMs = bEst ?? lEst;
  }

  return { realSamplesMs, estimateMs };
}

function medianMs(samples) {
  const sorted = [...samples].sort((a, b) => a - b);
  const n = sorted.length;
  const mid = Math.floor(n / 2);
  return n % 2 === 0 ? Math.floor((sorted[mid - 1] + sorted[mid]) / 2) : sorted[mid];
}

/**
 * 统一的组合耗时统计与文案视图（4 张本地预设方案卡与顶部对话流程栏共用，确保口径一致）：
 * - 有真机对话样本时优先展示真机实测中位数（自动顶掉试跑估算；悬停保留最快/最慢与试跑估算）；
 * - 尚无真机样本但有试跑估算时展示估算；
 * - 均无记录时卡片显示「本机耗时：还没测」，顶部链路栏不展示胶囊。
 */
export function comboLatencyView(recordOrEstimateMs) {
  const rec = isFiniteNonNeg(recordOrEstimateMs)
    ? { realSamplesMs: [], estimateMs: Math.round(recordOrEstimateMs) }
    : normalizeRecord(recordOrEstimateMs);
  const realSamplesMs = rec?.realSamplesMs || [];
  const estimateMs = rec && isFiniteNonNeg(rec.estimateMs) ? rec.estimateMs : null;

  if (realSamplesMs.length > 0) {
    const med = medianMs(realSamplesMs);
    const min = Math.min(...realSamplesMs);
    const max = Math.max(...realSamplesMs);
    const count = realSamplesMs.length;
    const medSec = formatVoiceSeconds(med);
    const cardText = count === 1
      ? `真机实测：约 ${medSec} 秒开口（最近 1 轮）`
      : `真机实测：约 ${medSec} 秒开口（最近 ${count} 轮中位数）`;
    const mixPillText = count === 1
      ? `这套组合真机约 ${medSec} 秒（最近 1 轮）`
      : `这套组合真机约 ${medSec} 秒（最近 ${count} 轮）`;
    const baseHint = count === 1
      ? "最近 1 轮小智真机对话从说完到出声的实际用时"
      : `最近 ${count} 轮小智真机对话中位数（最快约 ${formatVoiceSeconds(min)} 秒 · 最慢约 ${formatVoiceSeconds(max)} 秒，随新对话动态更新）`;
    const hintText = estimateMs !== null
      ? `${baseHint}；本机试跑估算约 ${formatVoiceSeconds(estimateMs)} 秒`
      : baseHint;
    return {
      source: "real",
      measured: true,
      measuredMs: med,
      sampleCount: count,
      minMs: min,
      maxMs: max,
      estimateMs,
      cardText,
      mixPillText,
      hintText,
    };
  }

  if (estimateMs !== null) {
    const estSec = formatVoiceSeconds(estimateMs);
    return {
      source: "estimate",
      measured: true,
      measuredMs: estimateMs,
      sampleCount: 0,
      minMs: null,
      maxMs: null,
      estimateMs,
      cardText: `本机试跑：约 ${estSec} 秒（估算，不含小智收发音）`,
      mixPillText: `本机试跑约 ${estSec} 秒（估算）`,
      hintText: `${CHAIN_FIRST_AUDIO_HINT}；用这套组合跟小智真机对话后会自动替换为真机实测`,
    };
  }

  return {
    source: "none",
    measured: false,
    measuredMs: null,
    sampleCount: 0,
    minMs: null,
    maxMs: null,
    estimateMs: null,
    cardText: "本机耗时：还没测",
    mixPillText: "",
    hintText: "点「测一下」先估算，套用后跟小智真机对话自动记录真实耗时",
  };
}

/** 方案卡片耗时文案（复用 `comboLatencyView`）。 */
export function schemeMeasuredText(recordOrEstimateMs) {
  return comboLatencyView(recordOrEstimateMs).cardText;
}

/**
 * 读取顶部「对话流程（5 步）」生效组合的开口耗时视图（n231）：
 * 严格以后端下发的 `status.current_combo_key` 为键读取 `status.scheme_latencies`（后端在 `finish_timing` 内同步更新，已是完整数据源），
 * 仅保留旧版 `localMap` 的只读兼容回退。
 */
export function currentComboLatencyView(status, localMap = null) {
  const key = typeof status?.current_combo_key === "string" ? status.current_combo_key.trim() : "";
  if (!key) return comboLatencyView(null);

  const backendMap = status?.scheme_latencies && typeof status.scheme_latencies === "object"
    ? status.scheme_latencies
    : null;
  const backendRec = backendMap ? normalizeRecord(backendMap[key]) : null;
  const localRec = localMap && typeof localMap === "object" ? normalizeRecord(localMap[key]) : null;

  const realSamplesMs = backendRec?.realSamplesMs?.length
    ? [...backendRec.realSamplesMs].slice(-SCHEME_REAL_WINDOW)
    : localRec?.realSamplesMs?.length
      ? [...localRec.realSamplesMs].slice(-SCHEME_REAL_WINDOW)
      : [];

  let estimateMs = null;
  const bEst = backendRec?.estimateMs ?? null;
  const lEst = localRec?.estimateMs ?? null;
  if (bEst !== null && lEst !== null) {
    estimateMs = (localRec?.estimateUpdatedAtMs || 0) > (backendRec?.estimateUpdatedAtMs || 0) ? lEst : bEst;
  } else {
    estimateMs = bEst ?? lEst;
  }

  return comboLatencyView({ realSamplesMs, estimateMs });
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
    // n213：缺模型时直接写明缺几个，点了就是下载（与本地模型表里的下载是同一个动作）
    const label = missingModels.length > 0 ? `缺 ${missingModels.length} 个模型 · 一键下载并使用` : "一键使用";
    primaryButton = { state: "ready", label, disabled: Boolean(opts.busy || isTesting), percent: null };
  }

  const testButton = isTesting
    ? { label: "测速中…", disabled: true }
    : {
        label: "测一下",
        disabled: Boolean(opts.busy || opts.testingId || dl.downloading || isStartingDownload || isApplying),
      };

  const { realSamplesMs, estimateMs } = resolveSchemeLatencyRecord(scheme, status, opts.latencies);
  const latency = comboLatencyView({ realSamplesMs, estimateMs });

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
    sceneNote: scheme.sceneNote || null,
    active,
    missingModels,
    patch: comboPatch(scheme),
    measured: latency.measured,
    measuredSource: latency.source,
    measuredMs: latency.measuredMs,
    realSampleCount: latency.sampleCount,
    estimateMs: latency.estimateMs,
    measuredText: latency.cardText,
    measuredHint: latency.hintText,
    primaryButton,
    testButton,
    errorText,
    noteText,
  };
}

/**
 * 「本地模型」默认视图的一行：推荐搭配（判停 / 识别 / 合成，与顶部「换成推荐模型」同一套）装好了没有。
 * 只管下载——启用在顶部链路栏；下载走本地模型表同一个动作。目录还没读到时 `ready` 为假（不显示“已装好”）。
 */
export function recommendedInstallView(models = []) {
  const list = Array.isArray(models) ? models : [];
  const combo = { vad: RECOMMENDED_LOCAL_MODELS.vad, asr: RECOMMENDED_LOCAL_MODELS.asr, tts: RECOMMENDED_LOCAL_MODELS.tts };
  if (list.length === 0) return { ready: false, installed: false, missing: [], toStart: [], downloading: false, percent: null, failedText: "", text: "正在读取本地模型清单…", buttonLabel: "" };
  const missing = comboMissingModels(combo, list);
  const dl = schemeDownloadProgress(combo, list);
  const ids = comboModelIds(combo);
  const failed = list.find((m) => ids.includes(m?.id) && !m?.installed && m?.progress?.state === "failed");
  const installed = missing.length === 0;
  return {
    ready: true,
    installed,
    missing,
    toStart: missing.filter((m) => !m.downloading),
    downloading: dl.downloading,
    percent: dl.percent,
    failedText: failed ? String(failed.progress?.message || `${failed.label || failed.id} 下载失败`).trim() : "",
    text: installed
      ? "推荐方案已装好"
      : dl.downloading
        ? `推荐方案下载中 ${dl.percent}%`
        : `推荐方案还缺 ${missing.length} 个模型：${missing.map((m) => m.label).join("、")}`,
    buttonLabel: installed ? "" : dl.downloading ? `下载中 ${dl.percent}%` : "一键安装推荐方案",
  };
}
