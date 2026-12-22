#!/usr/bin/env node
// 从 anomalyco/models.dev（MIT）api.json 生成精简、确定性排序的内置模型能力快照：
//   node scripts/sync-model-catalog-snapshot.mjs
//   node scripts/sync-model-catalog-snapshot.mjs --input <local.json> --output <out.json> --generated-at 2026-12-22
//
// 安全与契约约定（与 crates/moss-ai-protocol/src/model_catalog.rs::parse_models_dev_api_json 严格同口径）：
// - 仅开发者手动执行此脚本时联网拉取 https://models.dev/api.json，运行期永不自动调用；
// - 快照绝不包含任何 ModelEndpointKind、真实 API URL 或密钥；
// - context_window（ctx）仅在所有来源一致时写顶层，存在冲突时省略顶层并仅在单厂商无冲突时写 p[vendor].ctx。
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const DEFAULT_MODELS_DEV_URL = "https://models.dev/api.json";
export const DEFAULT_OUTPUT_PATH = resolve(
  REPO_ROOT,
  "crates/moss-ai-protocol/data/model_catalog_snapshot.json",
);
export const MAX_MODELS_DEV_API_BYTES = 32 * 1024 * 1024;
export const MAX_CATALOG_MODELS = 10_000;
export const SNAPSHOT_SOURCE = "models.dev";

/**
 * models.dev 供应商键 -> [规范 vendor_id, 优先级（数值越小越优先）]。
 * 顺序：主力直连官方 > 套餐/编码端点 > 多厂商聚合平台。
 */
export const MODELS_DEV_PROVIDER_MAP = Object.freeze({
  "alibaba-cn": Object.freeze(["dashscope", 1]),
  dashscope: Object.freeze(["dashscope", 1]),
  alibaba: Object.freeze(["dashscope", 2]),
  "alibaba-token-plan-cn": Object.freeze(["dashscope", 3]),
  "alibaba-token-plan": Object.freeze(["dashscope", 4]),
  "alibaba-coding-plan-cn": Object.freeze(["dashscope", 5]),
  "alibaba-coding-plan": Object.freeze(["dashscope", 6]),
  deepseek: Object.freeze(["deepseek", 1]),
  zhipuai: Object.freeze(["zhipu", 1]),
  zhipu: Object.freeze(["zhipu", 1]),
  "zhipuai-coding-plan": Object.freeze(["zhipu", 3]),
  "moonshotai-cn": Object.freeze(["moonshot", 1]),
  moonshot: Object.freeze(["moonshot", 1]),
  moonshotai: Object.freeze(["moonshot", 2]),
  "kimi-code-plan-cn": Object.freeze(["moonshot", 3]),
  "kimi-code-plan-global": Object.freeze(["moonshot", 4]),
  "minimax-cn": Object.freeze(["minimax", 1]),
  minimax: Object.freeze(["minimax", 2]),
  "minimax-cn-coding-plan": Object.freeze(["minimax", 3]),
  "minimax-coding-plan": Object.freeze(["minimax", 4]),
  volcengine: Object.freeze(["volcengine", 1]),
  ark: Object.freeze(["volcengine", 1]),
  "volcengine-coding-plan": Object.freeze(["volcengine", 3]),
  openai: Object.freeze(["openai", 1]),
  anthropic: Object.freeze(["anthropic", 1]),
  google: Object.freeze(["google", 1]),
  gemini: Object.freeze(["google", 1]),
  xai: Object.freeze(["xai", 1]),
  groq: Object.freeze(["groq", 1]),
  stepfun: Object.freeze(["stepfun", 1]),
  "stepfun-ai": Object.freeze(["stepfun", 2]),
  mistral: Object.freeze(["mistral", 1]),
  meta: Object.freeze(["meta", 1]),
  "siliconflow-cn": Object.freeze(["siliconflow", 7]),
  siliconflow: Object.freeze(["siliconflow", 8]),
  openrouter: Object.freeze(["openrouter", 9]),
});

const TAG_SUFFIXES = [":free", ":online", ":latest", ":beta", ":extended", ":thinking"];
const SKIPPED_TAG_TOKENS = [":tee", ":exacto", ":nitro", ":floor"];

function hasControlChars(str) {
  for (let i = 0; i < str.length; i += 1) {
    const code = str.charCodeAt(i);
    // 与 Rust `char::is_control` 对齐：同时拦截 C0（0x00..=0x1F）、DEL（0x7F）与 C1（0x80..=0x9F）
    if (code < 0x20 || (code >= 0x7f && code <= 0x9f)) return true;
  }
  return false;
}

function sanitizeText(raw, maxLen) {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (!trimmed || trimmed.length > maxLen || hasControlChars(trimmed)) return null;
  return trimmed;
}

export function normalizeReleaseDate(raw) {
  const s = sanitizeText(raw, 32);
  if (!s) return null;
  const full = s.match(/^(\d{4})-(\d{2})-(\d{2})$/);
  if (full) {
    const m = Number(full[2]);
    const d = Number(full[3]);
    if (m >= 1 && m <= 12 && d >= 1 && d <= 31) return s;
    return null;
  }
  const ym = s.match(/^(\d{4})-(\d{2})$/);
  if (ym) {
    const m = Number(ym[2]);
    if (m >= 1 && m <= 12) return `${s}-01`;
  }
  return null;
}

export function normalizeModelsDevProvider(rawProviderKey) {
  if (typeof rawProviderKey !== "string") return null;
  const key = rawProviderKey.trim().toLowerCase();
  const mapped = MODELS_DEV_PROVIDER_MAP[key];
  if (!mapped) return null;
  return { vendor: mapped[0], rank: mapped[1] };
}

function stripTagSuffix(lower) {
  for (const tag of TAG_SUFFIXES) {
    if (lower.endsWith(tag)) {
      return { value: lower.slice(0, -tag.length), hadTag: true };
    }
  }
  return { value: lower, hadTag: false };
}

function isZImage(base) {
  return base === "z-image" || base.startsWith("z-image-");
}

function nativeVendorForBareId(bare) {
  if (bare.startsWith("deepseek")) return "deepseek";
  if (
    bare.startsWith("qwen") ||
    bare.startsWith("qwq") ||
    bare.startsWith("qvq") ||
    bare.startsWith("wan")
  ) {
    return "dashscope";
  }
  if (bare.startsWith("glm")) return "zhipu";
  if (bare.startsWith("kimi") || bare.startsWith("moonshot")) return "moonshot";
  if (bare.startsWith("minimax") || bare.startsWith("abab")) return "minimax";
  if (bare.startsWith("doubao") || bare.startsWith("seed-")) return "volcengine";
  if (
    (bare.startsWith("gpt-") && !bare.startsWith("gpt-sovits")) ||
    bare === "o1" ||
    bare.startsWith("o1-") ||
    bare === "o3" ||
    bare.startsWith("o3-") ||
    bare === "o4" ||
    bare.startsWith("o4-")
  ) {
    return "openai";
  }
  if (bare.startsWith("claude")) return "anthropic";
  if (bare.startsWith("gemini") || bare.startsWith("gemma")) return "google";
  if (bare.startsWith("grok")) return "xai";
  if (bare.startsWith("step-") || bare.startsWith("stepaudio")) return "stepfun";
  if (
    bare.startsWith("mistral") ||
    bare.startsWith("mixtral") ||
    bare.startsWith("codestral") ||
    bare.startsWith("pixtral") ||
    bare.startsWith("voxtral")
  ) {
    return "mistral";
  }
  if (bare.startsWith("llama") || bare.startsWith("codellama")) return "meta";
  return null;
}

function hasKeywordSegment(base, kw) {
  return base.split(/[-_./]/).includes(kw);
}

/** 与 Rust `capability::is_video_or_music_model` 严格对齐的视频/音乐模型识别。 */
export function isVideoOrMusicModelId(base) {
  const isVideo =
    base === "sora" ||
    base.startsWith("sora-") ||
    base.startsWith("sora2") ||
    base === "veo" ||
    base.startsWith("veo-") ||
    base.startsWith("veo2") ||
    base.startsWith("veo3") ||
    base === "kling" ||
    base.startsWith("kling-") ||
    base.startsWith("kling_") ||
    hasKeywordSegment(base, "t2v") ||
    hasKeywordSegment(base, "i2v") ||
    hasKeywordSegment(base, "kf2v") ||
    hasKeywordSegment(base, "r2v") ||
    hasKeywordSegment(base, "v2v") ||
    hasKeywordSegment(base, "s2v") ||
    hasKeywordSegment(base, "seedance") ||
    hasKeywordSegment(base, "hailuo") ||
    hasKeywordSegment(base, "reel") ||
    hasKeywordSegment(base, "video") ||
    ((base.startsWith("wan") || base.startsWith("wanx")) && base.includes("video")) ||
    base.startsWith("grok-imagine-video") ||
    base.startsWith("doubao-seedance") ||
    base.startsWith("minimax-hailuo") ||
    base.startsWith("nova-reel") ||
    base.startsWith("seedance") ||
    base.startsWith("hailuo") ||
    base === "vidu" ||
    base.startsWith("vidu-") ||
    base.startsWith("runway-") ||
    base.startsWith("pika-") ||
    base.startsWith("luma-") ||
    base.startsWith("cogvideo") ||
    base.startsWith("hunyuan-video");
  if (isVideo) return true;

  return (
    base === "suno" ||
    base.startsWith("suno-") ||
    base.startsWith("suno_") ||
    base === "udio" ||
    base.startsWith("udio-") ||
    base.startsWith("musicgen") ||
    base.startsWith("lyria") ||
    base.startsWith("minimax-music") ||
    base.startsWith("music-0") ||
    base.startsWith("music-1") ||
    base.startsWith("music-2") ||
    hasKeywordSegment(base, "music")
  );
}

/** 排除向量、重排、审核/护栏、视频、音乐、实时流式与路由占位模型。 */
export function isExcludedNonGenerativeModel(fullLower, bare, inMods, outMods) {
  if (
    fullLower.startsWith("typesafe/jev-") ||
    fullLower === "typesafe/jev" ||
    bare.startsWith("jev-") ||
    bare === "jev"
  ) {
    return true;
  }
  if (
    bare.includes("embed") ||
    bare.startsWith("bge-") ||
    bare.includes("rerank") ||
    bare.includes("moderation") ||
    bare.includes("safeguard") ||
    bare.includes("prompt-guard") ||
    bare.startsWith("llama-guard") ||
    bare.startsWith("shieldgemma")
  ) {
    return true;
  }
  if (
    (bare.includes("omni") && bare.includes("-realtime")) ||
    bare.includes("-realtime") ||
    bare.includes("-live-") ||
    bare.endsWith("-live")
  ) {
    return true;
  }
  if (outMods.has("video") && !outMods.has("text") && !outMods.has("image")) {
    return true;
  }
  return isVideoOrMusicModelId(bare);
}

/** 从 models.dev 单条模型对象按固定顺序提取 MOSS 概念能力数组（绝不含端点）。 */
export function extractModelCapabilities(bare, modelObj) {
  const inMods = new Set(
    Array.isArray(modelObj?.modalities?.input)
      ? modelObj.modalities.input
          .filter((v) => typeof v === "string")
          .map((v) => v.trim().toLowerCase())
      : [],
  );
  const outMods = new Set(
    Array.isArray(modelObj?.modalities?.output)
      ? modelObj.modalities.output
          .filter((v) => typeof v === "string")
          .map((v) => v.trim().toLowerCase())
      : [],
  );
  const caps = [];
  if (inMods.has("text") && outMods.has("text")) {
    caps.push("chat");
  }
  if (modelObj?.tool_call === true && outMods.has("text")) {
    caps.push("tool_use");
  }
  // 只有能输出文本的多模态模型才具备视觉理解（vision）；纯 text+image -> image 为生图/改图模型。
  if (inMods.has("image") && outMods.has("text")) {
    caps.push("vision");
  }
  if (modelObj?.reasoning === true && outMods.has("text")) {
    caps.push("reasoning");
  }
  if (outMods.has("image")) {
    caps.push("image_gen");
    if (inMods.has("image") && !isZImage(bare)) {
      caps.push("image_edit");
    }
  }
  if (
    inMods.has("text") &&
    !inMods.has("audio") &&
    !inMods.has("image") &&
    outMods.has("audio") &&
    !outMods.has("text") &&
    !outMods.has("image")
  ) {
    caps.push("tts");
  }
  if (
    inMods.has("audio") &&
    !inMods.has("text") &&
    outMods.has("text") &&
    !outMods.has("audio") &&
    !outMods.has("image")
  ) {
    caps.push("asr");
  }
  return { caps, inMods, outMods };
}

function compareAscii(a, b) {
  if (a < b) return -1;
  if (a > b) return 1;
  return 0;
}

function arraysEqual(a, b) {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

/**
 * 解析 models.dev api.json 原始文本并输出精简快照对象（与 Rust 侧完全同口径）。
 */
export function buildSnapshotFromModelsDevApi(rawText, generatedAt) {
  if (typeof rawText !== "string" || rawText.trim().length === 0) {
    throw new Error("models.dev 原始输入为空");
  }
  if (Buffer.byteLength(rawText, "utf8") > MAX_MODELS_DEV_API_BYTES) {
    throw new Error(`models.dev 输入超过 ${MAX_MODELS_DEV_API_BYTES} 字节上限`);
  }
  if (typeof generatedAt !== "string" || hasControlChars(generatedAt)) {
    throw new Error("generated_at 不能为空且不能包含控制字符");
  }
  const cleanDate = sanitizeText(generatedAt, 64);
  if (!cleanDate) {
    throw new Error("generated_at 不能为空且不能包含控制字符");
  }

  let parsed;
  try {
    parsed = JSON.parse(rawText);
  } catch (err) {
    throw new Error(`models.dev JSON 解析失败：${err.message}`);
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error("models.dev 顶层必须为 JSON 对象");
  }

  const byBare = new Map();

  for (const srcProviderKey of Object.keys(parsed).sort(compareAscii)) {
    const mapped = normalizeModelsDevProvider(srcProviderKey);
    if (!mapped) continue;
    const provObj = parsed[srcProviderKey];
    if (!provObj || typeof provObj !== "object" || Array.isArray(provObj)) continue;
    const modelsObj = provObj.models;
    if (!modelsObj || typeof modelsObj !== "object" || Array.isArray(modelsObj)) continue;

    for (const rawKey of Object.keys(modelsObj).sort(compareAscii)) {
      const modelObj = modelsObj[rawKey];
      if (!modelObj || typeof modelObj !== "object" || Array.isArray(modelObj)) continue;

      const low = rawKey.trim().toLowerCase();
      if (!low || low.length > 160 || hasControlChars(low) || /\s/.test(low)) continue;
      if (low.startsWith("~") || low.startsWith("openrouter/")) continue;
      if (SKIPPED_TAG_TOKENS.some((tok) => low.includes(tok))) continue;

      const { value: withoutTag, hadTag } = stripTagSuffix(low);
      const bare = withoutTag.split("/").pop() ?? "";
      if (!bare || bare.length > 160) continue;

      const { caps, inMods, outMods } = extractModelCapabilities(bare, modelObj);
      if (isExcludedNonGenerativeModel(withoutTag, bare, inMods, outMods)) continue;
      if (caps.length === 0) continue;

      const name = sanitizeText(modelObj.name, 120);
      let family = sanitizeText(modelObj.family, 80);
      if (family) {
        family = family.toLowerCase();
        if (family.endsWith("-free") && family.length > 5) {
          family = family.slice(0, -5);
        }
      }
      const releaseDate = normalizeReleaseDate(modelObj.release_date);
      const rawCtx = modelObj?.limit?.context;
      const ctx =
        typeof rawCtx === "number" &&
        Number.isInteger(rawCtx) &&
        rawCtx >= 1 &&
        rawCtx <= 100_000_000
          ? rawCtx
          : null;

      const nativeVendor = nativeVendorForBareId(bare);
      const nativeBonus = nativeVendor && nativeVendor === mapped.vendor ? 0 : 1;

      if (!byBare.has(bare)) {
        if (byBare.size >= MAX_CATALOG_MODELS) {
          throw new Error(`解析模型数超过上限 ${MAX_CATALOG_MODELS}`);
        }
        byBare.set(bare, []);
      }
      byBare.get(bare).push({
        isTagVariant: hadTag ? 1 : 0,
        nativeBonus,
        rank: mapped.rank,
        srcProviderKey: srcProviderKey.trim().toLowerCase(),
        vendor: mapped.vendor,
        rawId: low,
        name,
        family,
        r: releaseDate,
        ctx,
        c: caps,
      });
    }
  }

  if (byBare.size === 0) {
    throw new Error("models.dev 数据中未解析到任何有效模型");
  }

  const models = {};
  for (const bare of [...byBare.keys()].sort(compareAscii)) {
    const obs = byBare.get(bare).sort((a, b) => {
      if (a.isTagVariant !== b.isTagVariant) return a.isTagVariant - b.isTagVariant;
      if (a.nativeBonus !== b.nativeBonus) return a.nativeBonus - b.nativeBonus;
      if (a.rank !== b.rank) return a.rank - b.rank;
      const pCmp = compareAscii(a.srcProviderKey, b.srcProviderKey);
      if (pCmp !== 0) return pCmp;
      return compareAscii(a.rawId, b.rawId);
    });

    const primary = obs[0];
    // 优先选择不含 "/" 的人类可读显示名
    const topName =
      obs.find((o) => o.name && !o.name.includes("/"))?.name ??
      obs.find((o) => o.name)?.name ??
      null;
    const topFamily = obs.find((o) => o.family)?.family ?? null;
    const topRelease = obs.find((o) => o.r)?.r ?? null;
    const topCaps = primary.c;

    const allCtxs = new Set(obs.map((o) => o.ctx).filter((v) => v !== null));
    const topCtx = allCtxs.size === 1 ? [...allCtxs][0] : null;

    const byVendor = new Map();
    for (const o of obs) {
      if (!byVendor.has(o.vendor)) byVendor.set(o.vendor, []);
      byVendor.get(o.vendor).push(o);
    }

    const p = {};
    for (const vendor of [...byVendor.keys()].sort(compareAscii)) {
      const vObs = byVendor.get(vendor);
      const vPrimary = vObs[0];
      const ov = {};
      if (!arraysEqual(vPrimary.c, topCaps)) {
        ov.c = vPrimary.c;
      }
      const vCtxs = new Set(vObs.map((o) => o.ctx).filter((v) => v !== null));
      if (vCtxs.size === 1) {
        const onlyCtx = [...vCtxs][0];
        if (onlyCtx !== topCtx) {
          ov.ctx = onlyCtx;
        }
      }
      const vRelease = vObs.find((o) => o.r)?.r ?? null;
      if (vRelease && vRelease !== topRelease) {
        ov.r = vRelease;
      }
      if (Object.keys(ov).length > 0) {
        p[vendor] = ov;
      }
    }

    const rec = {};
    if (topName) rec.n = topName;
    if (topFamily) rec.f = topFamily;
    if (topRelease) rec.r = topRelease;
    rec.c = topCaps;
    if (topCtx !== null) rec.ctx = topCtx;
    if (Object.keys(p).length > 0) rec.p = p;
    models[bare] = rec;
  }

  return {
    source: SNAPSHOT_SOURCE,
    generated_at: cleanDate,
    models,
  };
}

export function serializeCompactSnapshot(snapshot) {
  return `${JSON.stringify(snapshot)}\n`;
}

function parseCliArgs(argv) {
  const opts = {
    input: null,
    output: DEFAULT_OUTPUT_PATH,
    generatedAt: new Date().toISOString().slice(0, 10),
    url: DEFAULT_MODELS_DEV_URL,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--input") {
      opts.input = argv[++i];
    } else if (arg === "--output") {
      opts.output = resolve(argv[++i]);
    } else if (arg === "--generated-at") {
      opts.generatedAt = argv[++i];
    } else if (arg === "--url") {
      opts.url = argv[++i];
    } else {
      throw new Error(`未知参数：${arg}`);
    }
  }
  return opts;
}

async function fetchModelsDevText(url) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 30_000);
  try {
    const res = await fetch(url, {
      signal: controller.signal,
      headers: { "user-agent": "moss-snapshot-sync/1.0" },
    });
    if (!res.ok) {
      throw new Error(`HTTP ${res.status} 拉取 ${url} 失败`);
    }
    const text = await res.text();
    if (Buffer.byteLength(text, "utf8") > MAX_MODELS_DEV_API_BYTES) {
      throw new Error(`响应超过 ${MAX_MODELS_DEV_API_BYTES} 字节上限`);
    }
    return text;
  } finally {
    clearTimeout(timer);
  }
}

async function main() {
  const opts = parseCliArgs(process.argv.slice(2));
  const rawText = opts.input
    ? readFileSync(resolve(opts.input), "utf8")
    : await fetchModelsDevText(opts.url);
  const snapshot = buildSnapshotFromModelsDevApi(rawText, opts.generatedAt);
  const json = serializeCompactSnapshot(snapshot);
  mkdirSync(dirname(opts.output), { recursive: true });
  writeFileSync(opts.output, json, "utf8");
  const modelCount = Object.keys(snapshot.models).length;
  const bytes = Buffer.byteLength(json, "utf8");
  console.log(
    `已写入 ${opts.output}（source=${snapshot.source}, generated_at=${snapshot.generated_at}, models=${modelCount}, bytes=${bytes}）`,
  );
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((err) => {
    console.error(`同步模型目录快照失败：${err.message}`);
    process.exitCode = 1;
  });
}
