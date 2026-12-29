#!/usr/bin/env node
// n147 离线语音合成横评脚本（与 asr-bench.mjs 同类，供 AI 与开发者在本机直接执行）：
// - 不经过小智，直接通过本机 127.0.0.1 调试入口的只读接口 `GET /debug/v1/tts/models` 与
//   `POST /debug/v1/tts/synthesize` 对同一批典型回复句逐个模型合成；
// - 默认只跑本机已安装且就绪的本地合成模型，绝不默认调用云端（云端会产生费用）；
//   如需对比当前云端主合成，须先征得用户同意并显式传入 `--models cloud`（或列表含 `cloud`）；
// - 不修改用户设置、不影响正在进行的对话、不向小智设备下发任何音频；
// - 归档到 `<runtime>/voice-bench/tts-<run-id>/`：
//   - `audio/<model-id>/<sentence-id>.wav`（按模型分目录保存供用户试听）
//   - `results.jsonl`（每模型每句一行详细指标）
//   - `summary.json`（按“与当前主合成语速差、首块等待”排序的汇总 + 当前主合成 vs 当前兜底对比）
//   - `report.md`（脱敏诊断报告）

import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { isPreOutboundDebugReject } from "../ai-test/stats.mjs";
import {
  formatRunId, listDebugTtsModels, mdCell,
  percentile,
  redactText,
  redactValue,
  resolveDebugConnection,
  synthesizeDebugTts,
  ttsFailureCategoryLabel,
} from "./bench-common.mjs";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
export const DEFAULT_TTS_CORPUS_PATH = join(SCRIPT_DIR, "tts-corpus.json");
export const DEFAULT_SYNTH_TIMEOUT_MS = 120_000;
export const CLOUD_COST_NOTICE =
  "云端合成调用会产生服务商费用，默认不运行；如需对比当前云端主合成，请先征得用户同意后再显式传入 --models cloud（或包含 cloud 的列表）。";

function safeSlug(raw, fallback = "item") {
  const cleaned = String(raw || "")
    .trim()
    .replace(/[^A-Za-z0-9._-]+/g, "_")
    .replace(/^_+|_+$/g, "");
  return cleaned || fallback;
}

/**
 * 统计可发声字词数：每个中文/CJK 汉字计 1，每段连续英文或数字（含小数点）计 1，忽略标点与空白。
 * 用于计算跨模型的有效语速（字/秒）。
 */
export function countSpeakableChars(text) {
  const s = String(text || "").trim();
  if (!s) return 0;
  const matches = s.match(/[\u3400-\u9fff\uf900-\ufaff]|[A-Za-z0-9]+(?:[./-][A-Za-z0-9]+)*/g);
  return matches ? matches.length : 0;
}

/** 读取横评语料（支持 `{ sentences: [...] }`、`{ turns: [...] }` 或顶层数组）。 */
export function loadTtsCorpus(corpusPath = DEFAULT_TTS_CORPUS_PATH) {
  const resolved = resolve(corpusPath);
  const raw = JSON.parse(readFileSync(resolved, "utf8"));
  const name = String(raw?.name || "custom");
  const list = Array.isArray(raw)
    ? raw
    : Array.isArray(raw?.sentences)
      ? raw.sentences
      : Array.isArray(raw?.turns)
        ? raw.turns
        : [];
  const sentences = list
    .map((item, idx) => {
      const text = String(item?.text ?? "").trim();
      if (!text) return null;
      return {
        id: String(item?.id || `s${String(idx + 1).padStart(2, "0")}`).trim(),
        label: String(item?.label || item?.id || `句子 ${idx + 1}`).trim(),
        category: String(item?.category || "general").trim(),
        text,
        speakable_chars: countSpeakableChars(text),
      };
    })
    .filter(Boolean);
  return { name, corpusPath: resolved, sentences };
}

/** 解析命令行参数。 */
export function parseTtsBenchArgs(argv = []) {
  const opts = {
    models: null, // null = 默认只跑本机已安装且就绪的本地模型
    corpus: DEFAULT_TTS_CORPUS_PATH,
    speed: undefined,
    runtimeDir: undefined,
    url: undefined,
    tokenFile: undefined,
    outDir: undefined,
    timeoutMs: DEFAULT_SYNTH_TIMEOUT_MS,
    help: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "-h" || arg === "--help") {
      opts.help = true;
    } else if (arg === "--models") {
      const val = argv[++i];
      if (!val) throw new Error("--models 需要传入逗号分隔的模型 ID（例如 kokoro,matcha_zh_en 或 cloud）");
      opts.models = val
        .split(",")
        .map((x) => x.trim())
        .filter(Boolean);
    } else if (arg === "--corpus") {
      opts.corpus = argv[++i];
      if (!opts.corpus) throw new Error("--corpus 需要提供语料文件路径");
    } else if (arg === "--speed") {
      const n = Number(argv[++i]);
      if (!Number.isFinite(n) || n < 0.5 || n > 2.0) {
        throw new Error("--speed 必须是 0.5 到 2.0 之间的数值");
      }
      opts.speed = n;
    } else if (arg === "--runtime-dir") {
      opts.runtimeDir = argv[++i];
    } else if (arg === "--url") {
      opts.url = argv[++i];
    } else if (arg === "--token-file") {
      opts.tokenFile = argv[++i];
    } else if (arg === "--out-dir") {
      opts.outDir = argv[++i];
    } else if (arg === "--timeout-ms") {
      const n = Number(argv[++i]);
      if (!Number.isFinite(n) || n < 1000) throw new Error("--timeout-ms 必须 >= 1000");
      opts.timeoutMs = Math.round(n);
    } else {
      throw new Error(`未知参数：${arg}`);
    }
  }
  return opts;
}

/**
 * 按参数与服务端模型目录选择本次要测的模型，并确保云端付费模型必须显式请求 `cloud`。
 */
export function selectBenchModels(overview, requestedModels = null) {
  const allModels = Array.isArray(overview?.models) ? overview.models : [];
  const byId = new Map(allModels.map((m) => [m.id, m]));
  const selected = [];
  const skipped = [];
  let cloudIncluded = false;
  let cloudExcludedByDefault = false;

  if (!requestedModels || requestedModels.length === 0) {
    for (const m of allModels) {
      if (m.paid || m.kind !== "local") {
        cloudExcludedByDefault = true;
        skipped.push({
          id: m.id,
          label: m.label,
          kind: m.kind,
          paid: Boolean(m.paid),
          reason: "默认不运行云端付费模型（需先征得用户同意后显式传入 --models cloud）",
        });
        continue;
      }
      if (!m.installed || !m.ready) {
        skipped.push({
          id: m.id,
          label: m.label,
          kind: m.kind,
          paid: false,
          reason: m.reason || (m.installed ? "未就绪" : "未安装"),
        });
        continue;
      }
      selected.push(m);
    }
    return { selected, skipped, cloudIncluded, cloudExcludedByDefault };
  }

  const expandedIds = [];
  const explicitCloudRequested = requestedModels.some((id) => id.toLowerCase() === "cloud");
  for (const rawId of requestedModels) {
    const key = rawId.trim();
    if (!key) continue;
    if (key === "primary") {
      const p = overview?.primary;
      if (!p) {
        throw new Error("当前未配置主合成模型，无法解析 --models primary");
      }
      if ((p.kind === "cloud" || p.kind === "colab") && !explicitCloudRequested) {
        throw new Error(
          `当前主合成为付费云端模型（${p.label}），为避免意外产生费用，请先征得用户同意后再显式传入 --models cloud`,
        );
      }
      expandedIds.push(p.id);
    } else if (key === "fallback") {
      const fb = overview?.fallback;
      if (!fb) {
        throw new Error("当前没有可用的本地兜底合成模型，无法解析 --models fallback");
      }
      expandedIds.push(fb.id);
    } else if (key === "local") {
      for (const m of allModels) {
        if (m.kind === "local" && !m.paid && m.installed && m.ready) {
          expandedIds.push(m.id);
        }
      }
    } else {
      expandedIds.push(key);
    }
  }

  const seen = new Set();
  for (const id of expandedIds) {
    if (seen.has(id)) continue;
    seen.add(id);
    const found = byId.get(id);
    if (!found) {
      throw new Error(
        `未找到合成模型「${id}」（可选：${allModels.map((m) => m.id).join(", ") || "无"}）`,
      );
    }
    if (!found.installed || !found.ready) {
      skipped.push({
        id: found.id,
        label: found.label,
        kind: found.kind,
        paid: Boolean(found.paid),
        reason: found.reason || (found.installed ? "未就绪" : "未安装"),
      });
      continue;
    }
    if (found.paid || found.kind !== "local") {
      cloudIncluded = true;
    }
    selected.push(found);
  }
  return { selected, skipped, cloudIncluded, cloudExcludedByDefault };
}

function round2(n) {
  return typeof n === "number" && Number.isFinite(n) ? Number(n.toFixed(2)) : null;
}

function avg(nums) {
  const valid = nums.filter((v) => typeof v === "number" && Number.isFinite(v));
  if (valid.length === 0) return null;
  return valid.reduce((a, b) => a + b, 0) / valid.length;
}

/** 汇总所有模型与句子结果：按“与当前主合成的语速差、首块等待”排序，并生成“当前主合成 vs 当前兜底”对比。 */
export function buildTtsBenchSummary({
  runId,
  corpusName,
  sentenceCount,
  startedAtMs,
  finishedAtMs,
  speedOverride = null,
  cloudIncluded = false,
  cloudExcludedByDefault = false,
  overview = {},
  selectedModels = [],
  skippedModels = [],
  results = [],
}) {
  const primaryRole = overview?.primary || null;
  const fallbackRole = overview?.fallback || null;

  const grouped = new Map();
  for (const m of selectedModels) {
    grouped.set(m.id, { meta: m, rows: [] });
  }
  for (const r of results) {
    if (!grouped.has(r.model_id)) {
      grouped.set(r.model_id, {
        meta: {
          id: r.model_id,
          label: r.label || r.model_id,
          kind: r.kind || "local",
          provider: r.provider || r.kind || "local",
          voice: r.voice || "",
          speed: r.speed ?? 1.0,
          speed_adjustable: true,
          is_primary: primaryRole?.id === r.model_id,
          is_fallback: fallbackRole?.id === r.model_id,
          paid: r.kind !== "local",
        },
        rows: [],
      });
    }
    grouped.get(r.model_id).rows.push(r);
  }

  const rawSummaries = [];
  for (const { meta, rows } of grouped.values()) {
    const okRows = rows.filter((r) => r.ok);
    const failRows = rows.filter((r) => !r.ok);
    const firstChunks = okRows.map((r) => r.first_chunk_ms).filter((v) => typeof v === "number");
    const totals = okRows.map((r) => r.total_ms).filter((v) => typeof v === "number");
    const durations = okRows.map((r) => r.duration_ms).filter((v) => typeof v === "number");
    const cpsList = okRows.map((r) => r.chars_per_sec).filter((v) => typeof v === "number");
    const totalChars = okRows.reduce((s, r) => s + (Number(r.speakable_chars) || 0), 0);
    const totalDurMs = durations.reduce((s, v) => s + v, 0);
    const effectiveCps = totalDurMs > 0 ? round2(totalChars / (totalDurMs / 1000)) : null;
    const sampleRates = [...new Set(okRows.map((r) => r.sample_rate).filter((v) => typeof v === "number" && v > 0))].sort(
      (a, b) => a - b,
    );
    const rateChangedCount = okRows.filter((r) => r.rate_changed === true).length;
    const failureCategories = {};
    for (const f of failRows) {
      const cat = f.failure_category || "other";
      failureCategories[cat] = (failureCategories[cat] || 0) + 1;
    }
    const configuredSpeed = round2(
      typeof speedOverride === "number" && meta.speed_adjustable !== false
        ? speedOverride
        : Number(okRows[0]?.speed ?? meta.speed ?? 1.0),
    );
    rawSummaries.push({
      model_id: meta.id,
      label: meta.label,
      kind: meta.kind,
      provider: meta.provider || meta.kind,
      voice: okRows[0]?.voice || meta.voice || "—",
      configured_speed: configuredSpeed,
      speed_adjustable: meta.speed_adjustable !== false,
      is_primary: Boolean(meta.is_primary || primaryRole?.id === meta.id),
      is_fallback: Boolean(meta.is_fallback || fallbackRole?.id === meta.id),
      paid: Boolean(meta.paid),
      audio_dir: `audio/${safeSlug(meta.id, "model")}`,
      total: rows.length,
      succeeded: okRows.length,
      failed: failRows.length,
      success_rate: rows.length > 0 ? Number((okRows.length / rows.length).toFixed(4)) : 0,
      first_chunk_p50_ms: percentile(firstChunks, 50),
      first_chunk_p90_ms: percentile(firstChunks, 90),
      first_chunk_avg_ms: round2(avg(firstChunks)),
      total_synth_p50_ms: percentile(totals, 50),
      total_synth_avg_ms: round2(avg(totals)),
      total_audio_duration_ms: totalDurMs,
      avg_audio_duration_ms: round2(avg(durations)),
      effective_chars_per_sec: effectiveCps,
      chars_per_sec_p50: round2(percentile(cpsList, 50)),
      sample_rates: sampleRates,
      rate_changed_count: rateChangedCount,
      failure_categories: failureCategories,
    });
  }

  const primaryMeasured = rawSummaries.find((m) => m.is_primary && m.effective_chars_per_sec !== null) || null;
  const primaryRefCps = primaryMeasured?.effective_chars_per_sec ?? null;
  const primaryConfiguredSpeed =
    typeof primaryRole?.speed === "number" && Number.isFinite(primaryRole.speed)
      ? primaryRole.speed
      : primaryMeasured?.configured_speed ?? null;

  for (const m of rawSummaries) {
    if (primaryRefCps !== null && m.effective_chars_per_sec !== null) {
      const diff = Number((m.effective_chars_per_sec - primaryRefCps).toFixed(2));
      m.speed_diff_vs_primary_cps = diff;
      m.abs_speed_diff_vs_primary_cps = Number(Math.abs(diff).toFixed(2));
      m.speed_ratio_vs_primary = primaryRefCps > 0 ? Number((m.effective_chars_per_sec / primaryRefCps).toFixed(3)) : null;
    } else {
      m.speed_diff_vs_primary_cps = null;
      m.abs_speed_diff_vs_primary_cps = null;
      m.speed_ratio_vs_primary = null;
    }
    m.configured_speed_diff_vs_primary =
      primaryConfiguredSpeed !== null && m.configured_speed !== null
        ? Number(Math.abs(m.configured_speed - primaryConfiguredSpeed).toFixed(2))
        : null;
  }

  // 排序规则：有效模型在前，其次按“与当前主合成的语速差”升序，再按“首块等待 P50”升序
  const modelsSorted = [...rawSummaries].sort((a, b) => {
    const aHasOk = a.succeeded > 0 ? 0 : 1;
    const bHasOk = b.succeeded > 0 ? 0 : 1;
    if (aHasOk !== bHasOk) return aHasOk - bHasOk;
    if (primaryRefCps !== null) {
      const da = a.abs_speed_diff_vs_primary_cps ?? Number.POSITIVE_INFINITY;
      const db = b.abs_speed_diff_vs_primary_cps ?? Number.POSITIVE_INFINITY;
      if (da !== db) return da - db;
    } else if (primaryConfiguredSpeed !== null) {
      const ca = a.configured_speed_diff_vs_primary ?? Number.POSITIVE_INFINITY;
      const cb = b.configured_speed_diff_vs_primary ?? Number.POSITIVE_INFINITY;
      if (ca !== cb) return ca - cb;
    }
    const fa = a.first_chunk_p50_ms ?? Number.POSITIVE_INFINITY;
    const fb = b.first_chunk_p50_ms ?? Number.POSITIVE_INFINITY;
    if (fa !== fb) return fa - fb;
    return a.model_id.localeCompare(b.model_id);
  });

  const fallbackMeasured = modelsSorted.find((m) => m.is_fallback) || null;
  const primaryVsFallback = buildPrimaryVsFallbackComparison(
    primaryRole,
    primaryMeasured,
    fallbackRole,
    fallbackMeasured,
  );

  const totalTasks = results.length;
  const totalSucceeded = results.filter((r) => r.ok).length;
  const totalFailed = totalTasks - totalSucceeded;

  return {
    run_id: runId,
    corpus: corpusName,
    sentence_count: sentenceCount,
    started_at: new Date(startedAtMs).toISOString(),
    finished_at: new Date(finishedAtMs).toISOString(),
    duration_ms: Math.max(0, finishedAtMs - startedAtMs),
    speed_override: speedOverride,
    cloud_included: cloudIncluded,
    cloud_excluded_by_default: cloudExcludedByDefault,
    cloud_cost_notice: CLOUD_COST_NOTICE,
    sort_basis:
      primaryRefCps !== null
        ? "实测有效语速差（|字/秒 - 主合成字/秒|）优先，其次首块等待 P50"
        : "配置语速与主合成语速差优先（本次未实测云端主合成），其次首块等待 P50",
    counts: {
      models_tested: modelsSorted.length,
      models_skipped: skippedModels.length,
      total_tasks: totalTasks,
      succeeded: totalSucceeded,
      failed: totalFailed,
    },
    primary: primaryRole,
    fallback: fallbackRole,
    primary_vs_fallback: primaryVsFallback,
    models: modelsSorted,
    skipped_models: skippedModels,
  };
}

function buildPrimaryVsFallbackComparison(primaryRole, primaryMeasured, fallbackRole, fallbackMeasured) {
  if (!primaryRole && !fallbackRole) {
    return {
      available: false,
      diagnosis: "当前未配置主合成也未检测到可用本地兜底模型。",
    };
  }
  const pInfo = primaryRole
    ? {
        id: primaryRole.id,
        label: primaryRole.label,
        kind: primaryRole.kind,
        voice: primaryMeasured?.voice || primaryRole.voice || "—",
        configured_speed: primaryMeasured?.configured_speed ?? round2(primaryRole.speed),
        speed_adjustable: primaryRole.speed_adjustable !== false,
        measured: Boolean(primaryMeasured && primaryMeasured.succeeded > 0),
        effective_chars_per_sec: primaryMeasured?.effective_chars_per_sec ?? null,
        first_chunk_p50_ms: primaryMeasured?.first_chunk_p50_ms ?? null,
        sample_rates: primaryMeasured?.sample_rates ?? [],
        audio_dir: primaryMeasured?.audio_dir ?? null,
      }
    : null;
  const fInfo = fallbackRole
    ? {
        id: fallbackRole.id,
        label: fallbackRole.label,
        kind: fallbackRole.kind,
        voice: fallbackMeasured?.voice || fallbackRole.voice || "—",
        configured_speed: fallbackMeasured?.configured_speed ?? round2(fallbackRole.speed),
        speed_adjustable: fallbackRole.speed_adjustable !== false,
        measured: Boolean(fallbackMeasured && fallbackMeasured.succeeded > 0),
        effective_chars_per_sec: fallbackMeasured?.effective_chars_per_sec ?? null,
        first_chunk_p50_ms: fallbackMeasured?.first_chunk_p50_ms ?? null,
        sample_rates: fallbackMeasured?.sample_rates ?? [],
        audio_dir: fallbackMeasured?.audio_dir ?? null,
      }
    : null;

  const notes = [];
  let configuredSpeedDelta = null;
  let effectiveCpsDelta = null;
  let effectiveCpsRatio = null;

  if (!fInfo) {
    notes.push("当前主合成已是本地模型或无可用本地兜底模型，不存在云端→本地切换音色/语速差异。");
  } else if (pInfo) {
    if (typeof pInfo.configured_speed === "number" && typeof fInfo.configured_speed === "number") {
      configuredSpeedDelta = Number((fInfo.configured_speed - pInfo.configured_speed).toFixed(2));
      if (!fInfo.speed_adjustable && Math.abs(pInfo.configured_speed - 1.0) >= 0.05) {
        notes.push(
          `当前兜底模型 ${fInfo.label} 不支持调语速（固定 1.0×），而主合成设为 ${pInfo.configured_speed}×，降级时会出现明显语速变化；建议改选支持调语速的本地模型（如 Kokoro / Matcha / Qwen3-TTS）作为首选本地合成。`,
        );
      } else if (Math.abs(configuredSpeedDelta) >= 0.05) {
        notes.push(
          `配置语速差 ${configuredSpeedDelta > 0 ? "+" : ""}${configuredSpeedDelta}×（主 ${pInfo.configured_speed}× vs 兜底 ${fInfo.configured_speed}×）。`,
        );
      } else {
        notes.push(`两者配置语速已对齐（均为 ${fInfo.configured_speed}×）。`);
      }
    }
    if (pInfo.effective_chars_per_sec !== null && fInfo.effective_chars_per_sec !== null) {
      effectiveCpsDelta = Number((fInfo.effective_chars_per_sec - pInfo.effective_chars_per_sec).toFixed(2));
      effectiveCpsRatio =
        pInfo.effective_chars_per_sec > 0
          ? Number((fInfo.effective_chars_per_sec / pInfo.effective_chars_per_sec).toFixed(3))
          : null;
      const pctDiff = effectiveCpsRatio !== null ? Math.round((effectiveCpsRatio - 1) * 100) : 0;
      if (Math.abs(pctDiff) >= 15) {
        notes.push(
          `实测有效语速差异显著（主 ${pInfo.effective_chars_per_sec} 字/秒 vs 兜底 ${fInfo.effective_chars_per_sec} 字/秒，相差 ${pctDiff > 0 ? "+" : ""}${pctDiff}%），这是降级时听感忽快忽慢的直接原因。`,
        );
      } else {
        notes.push(
          `实测有效语速接近（主 ${pInfo.effective_chars_per_sec} 字/秒 vs 兜底 ${fInfo.effective_chars_per_sec} 字/秒，相差 ${pctDiff > 0 ? "+" : ""}${pctDiff}%）。`,
        );
      }
    } else if (!pInfo.measured && (pInfo.kind === "cloud" || pInfo.kind === "colab")) {
      notes.push(
        "本次默认未运行付费云端主合成，尚无主合成实测字/秒；如需量化主合成与兜底的实际听感语速差，请在征得用户同意后追加 `--models cloud` 重跑并对比试听目录。",
      );
    }
    notes.push(`音色对比：主合成「${pInfo.voice}」vs 兜底「${fInfo.voice}」（可到归档 \`audio/\` 目录直接对比试听）。`);
  }

  return {
    available: true,
    primary: pInfo,
    fallback: fInfo,
    configured_speed_delta: configuredSpeedDelta,
    effective_cps_delta: effectiveCpsDelta,
    effective_cps_ratio: effectiveCpsRatio,
    diagnosis: notes.join(" "),
  };
}

function fmtMs(v) {
  return typeof v === "number" && Number.isFinite(v) ? `${v} ms` : "—";
}

function fmtNum(v, suffix = "") {
  return typeof v === "number" && Number.isFinite(v) ? `${v}${suffix}` : "—";
}

/** 生成离线合成横评 Markdown 报告（`report.md`）。 */
export function buildTtsBenchReportMarkdown(summary, results = []) {
  const lines = [
    `# 离线语音合成横评报告（${summary.run_id}）`,
    "",
    "## 总览",
    "",
    `- **语料集**：${summary.corpus}（共 ${summary.sentence_count} 句）`,
    `- **时间**：${summary.started_at} → ${summary.finished_at}（共 ${summary.duration_ms} ms）`,
    `- **模型统计**：实测 ${summary.counts.models_tested} 个 · 跳过 ${summary.counts.models_skipped} 个 · 句子任务成功 ${summary.counts.succeeded}/${summary.counts.total_tasks}`,
    `- **语速参数**：${summary.speed_override !== null ? `统一覆盖为 ${summary.speed_override}×` : "沿用各模型真实运行语速（本地兜底已对齐主合成语速）"}`,
    `- **云端费用说明**：${
      summary.cloud_included
        ? "本次已按显式参数包含云端合成（会产生服务商费用）。"
        : "本次仅测本地模型，未调用付费云端。"
    } ${summary.cloud_cost_notice}`,
    `- **排序依据**：${summary.sort_basis}`,
    "- **试听目录**：每个模型的合成录音按 `audio/<model-id>/<sentence-id>.wav` 分目录保存，可直接试听对比音色与节奏。",
  ];

  // 专门对比：当前主合成 vs 当前兜底
  const pvf = summary.primary_vs_fallback;
  lines.push("", "## 当前主合成 vs 当前兜底（语速与音色差异）", "");
  if (!pvf || !pvf.available) {
    lines.push(pvf?.diagnosis || "暂无对比信息。");
  } else {
    lines.push(
      "| 角色 | 模型 | 音色 | 配置语速 | 支持调速 | 实测有效语速 (字/秒) | 首块等待 P50 | 采样率 (Hz) | 试听目录 |",
      "| --- | --- | --- | ---: | --- | ---: | ---: | --- | --- |",
    );
    for (const [roleName, item] of [
      ["当前主合成", pvf.primary],
      ["当前兜底", pvf.fallback],
    ]) {
      if (!item) {
        lines.push(`| ${roleName} | — | — | — | — | — | — | — | — |`);
      } else {
        const srText = Array.isArray(item.sample_rates) && item.sample_rates.length > 0
          ? item.sample_rates.join(", ")
          : item.measured
            ? "—"
            : "未实测";
        lines.push(
          `| ${roleName} | ${mdCell(`${item.label} (\`${item.id}\`)`, 36)} | ${mdCell(item.voice, 24)} | ${fmtNum(item.configured_speed, "×")} | ${item.speed_adjustable ? "是" : "否（固定 1.0×）"} | ${fmtNum(item.effective_chars_per_sec)} | ${fmtMs(item.first_chunk_p50_ms)} | ${srText} | ${item.audio_dir ? `\`${item.audio_dir}\`` : "—"} |`,
        );
      }
    }
    if (pvf.diagnosis) {
      lines.push("", `> **差异研判**：${pvf.diagnosis}`);
    }
  }

  // 模型汇总表
  lines.push(
    "",
    "## 模型汇总表（按与当前主合成语速差、首块等待排序）",
    "",
    "| 模型 | 角色 | 音色 | 配置语速 | 有效语速 (字/秒) | 与主合成语速差 | 首块等待 P50 / P90 | 整句合成 P50 | 采样率 (Hz) | 成功/总数 | 试听目录 |",
    "| --- | --- | --- | ---: | ---: | ---: | --- | ---: | --- | ---: | --- |",
  );
  for (const m of summary.models || []) {
    const roleTags = [m.is_primary ? "主合成" : "", m.is_fallback ? "兜底" : "", m.paid ? "云端付费" : "本地"]
      .filter(Boolean)
      .join(" / ");
    const diffText =
      m.speed_diff_vs_primary_cps !== null
        ? `${m.speed_diff_vs_primary_cps > 0 ? "+" : ""}${m.speed_diff_vs_primary_cps} 字/秒`
        : m.configured_speed_diff_vs_primary !== null
          ? `配置差 ${m.configured_speed_diff_vs_primary}×`
          : "—";
    const srText = m.sample_rates?.length ? m.sample_rates.join(", ") : "—";
    lines.push(
      `| ${mdCell(`${m.label} (\`${m.model_id}\`)`, 34)} | ${roleTags} | ${mdCell(m.voice, 22)} | ${fmtNum(m.configured_speed, "×")} | ${fmtNum(m.effective_chars_per_sec)} | ${diffText} | ${fmtMs(m.first_chunk_p50_ms)} / ${fmtMs(m.first_chunk_p90_ms)} | ${fmtMs(m.total_synth_p50_ms)} | ${srText} | ${m.succeeded}/${m.total} | \`${m.audio_dir}\` |`,
    );
  }

  if (Array.isArray(summary.skipped_models) && summary.skipped_models.length > 0) {
    lines.push(
      "",
      "## 未运行模型说明",
      "",
      "| 模型 | 类型 | 原因 |",
      "| --- | --- | --- |",
    );
    for (const s of summary.skipped_models) {
      lines.push(`| ${mdCell(`${s.label} (\`${s.id}\`)`, 36)} | ${s.paid ? "云端（付费）" : s.kind} | ${mdCell(s.reason, 72)} |`);
    }
  }

  // 逐句明细表
  lines.push(
    "",
    "## 逐句明细",
    "",
    "| 模型 | 句号 | 场景 | 首块等待 | 整句合成 | 音频时长 | 有效语速 (字/秒) | 采样率 | 结果 / 失败原因 | 音频文件 |",
    "| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | --- | --- |",
  );
  for (const r of results) {
    const statusCell = r.ok
      ? r.rate_changed
        ? "通过（流内采样率变化）"
        : "通过"
      : `失败（${ttsFailureCategoryLabel(r.failure_category)}：${mdCell(r.error || "未知错误", 40)}）`;
    lines.push(
      `| \`${r.model_id}\` | \`${r.sentence_id}\` | ${mdCell(r.sentence_label || r.sentence_id, 18)} | ${fmtMs(r.first_chunk_ms)} | ${fmtMs(r.total_ms)} | ${fmtMs(r.duration_ms)} | ${fmtNum(r.chars_per_sec)} | ${r.sample_rate ? `${r.sample_rate} Hz` : "—"} | ${statusCell} | ${r.audio_file ? `\`${r.audio_file}\`` : "—"} |`,
    );
  }
  lines.push("");
  return lines.join("\n");
}

/**
 * 执行完整离线语音合成横评并写入脱敏归档。
 * 返回 `{ exitCode, archiveDir, summary, results, errorMessage }`。
 */
export async function runTtsBench(opts = {}) {
  const { name: corpusName, corpusPath, sentences } = loadTtsCorpus(opts.corpus || DEFAULT_TTS_CORPUS_PATH);
  const { runtimeDir, token, baseUrl } = resolveDebugConnection(opts);
  const runId = opts.runId || formatRunId("tts");
  const archiveDir = opts.outDir ? resolve(opts.outDir) : join(runtimeDir, "voice-bench", runId);
  const timeoutMs = Number(opts.timeoutMs ?? DEFAULT_SYNTH_TIMEOUT_MS);
  const redactOpts = {
    secrets: [token],
    paths: [
      runtimeDir,
      homedir(),
      process.cwd(),
      dirname(corpusPath),
      archiveDir,
      opts.tokenFile ? dirname(resolve(opts.tokenFile)) : "",
    ].filter(Boolean),
  };

  if (sentences.length === 0) {
    throw new Error(`横评语料不含有效句子：${redactText(corpusPath, redactOpts)}`);
  }

  const listFn = opts.listModelsFn || ((u, t) => listDebugTtsModels(u, t));
  const synthFn = opts.synthesizeFn || ((u, t, body) => synthesizeDebugTts(u, t, body, { timeoutMs }));

  const modelsRes = await listFn(baseUrl, token);
  if (!modelsRes.ok) {
    const msg =
      modelsRes.data?.message ||
      `查询合成模型目录失败（HTTP ${modelsRes.status}）；请确认桌面端已开启“允许本机 AI 调试注入”且内置语音服务运行中`;
    return { exitCode: 1, archiveDir: null, summary: null, results: [], errorMessage: redactText(msg, redactOpts) };
  }

  const overview = modelsRes.data || {};
  const { selected, skipped, cloudIncluded, cloudExcludedByDefault } = selectBenchModels(overview, opts.models);
  if (selected.length === 0) {
    const reasonHint = skipped.length
      ? skipped.map((s) => `${s.id}（${s.reason}）`).join("；")
      : "未检测到任何已安装且就绪的本地合成模型";
    return {
      exitCode: 1,
      archiveDir: null,
      summary: null,
      results: [],
      errorMessage: `没有可执行的合成模型：${reasonHint}`,
    };
  }

  mkdirSync(archiveDir, { recursive: true });
  const startedAtMs = Date.now();
  const results = [];

  const explicitCloudRequested =
    Array.isArray(opts.models) &&
    opts.models.some((id) => String(id).trim().toLowerCase() === "cloud");

  let possible = 0, confirmed = 0, stopReason = null;
  models: for (const model of selected) {
    const modelSlug = safeSlug(model.id, "model");
    const modelAudioDir = join(archiveDir, "audio", modelSlug);
    mkdirSync(modelAudioDir, { recursive: true });

    for (const sentence of sentences) {
      const sentSlug = safeSlug(sentence.id, "sentence");
      const reqBody = {
        modelId: model.id,
        text: sentence.text,
        format: "wav",
        ...(typeof opts.speed === "number" ? { speed: opts.speed } : {}),
        ...(explicitCloudRequested && model.id === "cloud" ? { acceptCost: true } : {}),
      };
      const t0 = Date.now();
      let res;
      try {
        res = await synthFn(baseUrl, token, reqBody);
      } catch (err) {
        res = {
          ok: false,
          status: 0,
          data: { error: "request_error", message: String(err?.message || err), failure_category: "network" },
        };
      }
      if (model.paid && (res.ok || !isPreOutboundDebugReject(res.status, res.data?.error))) possible++;
      const wallMs = Math.max(0, Date.now() - t0);

      const sample = {
        model_id: model.id, provider: model.provider || model.kind, wall_ms: wallMs,
        sentence_id: sentence.id, sentence_label: sentence.label, category: sentence.category,
        text: sentence.text, speakable_chars: sentence.speakable_chars,
      };
      if (res.ok && res.data && typeof res.data.audio_base64 === "string" && res.data.audio_base64.length > 0) {
        if (model.paid) confirmed++;
        const audioRel = `audio/${modelSlug}/${sentSlug}.wav`;
        const wavBuf = Buffer.from(res.data.audio_base64, "base64");
        writeFileSync(join(archiveDir, audioRel), wavBuf);
        const durationMs = Number(res.data.duration_ms) || 0;
        const cps =
          durationMs > 0 ? Number((sentence.speakable_chars / (durationMs / 1000)).toFixed(2)) : null;
        results.push({
          ...sample,
          label: res.data.label || model.label,
          kind: res.data.kind || model.kind,
          voice: res.data.voice || model.voice || "",
          speed: res.data.speed ?? model.speed ?? 1.0,
          ok: true,
          first_chunk_ms: Number(res.data.first_chunk_ms ?? 0),
          total_ms: Number(res.data.total_ms ?? wallMs),
          duration_ms: durationMs,
          chars_per_sec: cps,
          sample_rate: Number(res.data.sample_rate) || 0,
          rate_changed: Boolean(res.data.rate_changed),
          audio_file: audioRel,
          audio_bytes: wavBuf.length,
          error: null,
          failure_category: null,
        });
      } else {
        results.push({
          ...sample,
          label: model.label,
          kind: model.kind,
          voice: model.voice || "",
          speed: opts.speed ?? model.speed ?? 1.0,
          ok: false,
          first_chunk_ms: null,
          total_ms: wallMs,
          duration_ms: null,
          chars_per_sec: null,
          sample_rate: null,
          rate_changed: false,
          audio_file: null,
          audio_bytes: 0,
          error: redactText(res.data?.message || `合成失败（HTTP ${res.status}）`, redactOpts),
          failure_category: res.data?.failure_category || (res.status === 401 || res.status === 403 ? "auth" : "other"),
          http_status: res.status,
        });
        if ([401, 402, 403, 429].includes(res.status) || ["auth", "quota", "rate_limit"].includes(res.data?.failure_category)) {
          stopReason = res.status === 429 && res.data?.error === "quota_exhausted"
            ? "旧版桌面拒绝请求（HTTP 429 quota_exhausted），请更新 MOSS 后再试"
            : results.at(-1).error;
          break models;
        }
      }
    }
  }

  const finishedAtMs = Date.now();
  const safeResults = results.map((r) => redactValue(r, redactOpts));
  const summary = redactValue(
    buildTtsBenchSummary({
      runId, corpusName, sentenceCount: sentences.length, startedAtMs, finishedAtMs,
      speedOverride: typeof opts.speed === "number" ? opts.speed : null,
      cloudIncluded,
      cloudExcludedByDefault,
      overview,
      selectedModels: selected,
      skippedModels: skipped,
      results: safeResults,
    }),
    redactOpts,
  );
  summary.billable_requests = { kind: possible === confirmed ? "actual" : "upper_bound", count: possible };
  summary.stop_reason = stopReason;
  const reportMd = redactText(buildTtsBenchReportMarkdown(summary, safeResults), redactOpts);

  writeFileSync(
    join(archiveDir, "results.jsonl"),
    safeResults.map((r) => JSON.stringify(r)).join("\n") + (safeResults.length ? "\n" : ""),
    "utf8",
  );
  writeFileSync(join(archiveDir, "summary.json"), `${JSON.stringify(summary, null, 2)}\n`, "utf8");
  writeFileSync(join(archiveDir, "report.md"), reportMd, "utf8");

  const exitCode = summary.counts.failed > 0 ? 1 : 0;
  return { exitCode, archiveDir, summary, results: safeResults, errorMessage: null };
}

function printHelp() {
  console.log(`用法：node scripts/voice-bench/tts-bench.mjs [选项]

离线语音合成横评（不经过小智，通过本机 127.0.0.1 调试只读接口逐模型合成并保存试听 WAV）。
${CLOUD_COST_NOTICE}

选项：
  --models <列表>       逗号分隔模型 ID（如 kokoro,matcha_zh_en 或 kokoro,cloud）；
                        默认只跑已安装且就绪的本地模型，绝不默认调用云端
  --corpus <路径>       语料 JSON 路径（默认 scripts/voice-bench/tts-corpus.json）
  --speed <0.5..2.0>    覆盖全部可调速模型的语速（默认沿用各模型真实运行语速）
  --runtime-dir <目录>  自定义 MOSS 运行目录
  --url <回环地址>      自定义 127.0.0.1 调试地址
  --token-file <路径>   自定义调试令牌文件
  --out-dir <目录>      自定义归档输出目录
  --timeout-ms <毫秒>   单句合成超时（默认 ${DEFAULT_SYNTH_TIMEOUT_MS}）
  -h, --help            显示帮助`);
}

async function main() {
  let opts;
  try {
    opts = parseTtsBenchArgs(process.argv.slice(2));
  } catch (err) {
    console.error(`[tts-bench] 参数错误：${err.message}`);
    process.exit(2);
  }
  if (opts.help) {
    printHelp();
    process.exit(0);
  }
  try {
    const res = await runTtsBench(opts);
    if (res.errorMessage) {
      console.error(`[tts-bench] ${res.errorMessage}`);
    }
    if (res.archiveDir) {
      console.log(res.archiveDir);
    }
    process.exit(res.exitCode);
  } catch (err) {
    console.error(`[tts-bench] 执行失败：${err.message}`);
    process.exit(1);
  }
}

const isMain =
  process.argv[1] && resolve(process.argv[1]) === resolve(fileURLToPath(import.meta.url));
if (isMain) {
  main();
}
