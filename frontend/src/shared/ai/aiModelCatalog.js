// 模型能力读取、出品方推导、上下文格式化、同系最新去重、分组与展示标签。
import { AI_CAPABILITY_LABELS } from "./aiProviderPresets.js";

/** 计算模型最终有效能力列表（与 Rust `ProviderModelEntry::effective_capabilities` 一致：`capability_overrides` 为整表替换数组）。 */
export function effectiveModelCapabilities(model) {
  if (Array.isArray(model?.capability_overrides)) {
    return [...model.capability_overrides];
  }
  return Array.isArray(model?.detected_capabilities) ? [...model.detected_capabilities] : [];
}

/** 判断模型 ID 是否属于 Jev 专用决策模型（含 `jev-latest`、`typesafe/jev-1.14` 等，永不被对话过滤误杀）。 */
export function isJevModelId(modelId) {
  return /(^|\/)jev[-_.]/i.test(String(modelId || "").trim());
}

/**
 * 判断模型 ID 是否为实时会话（`-realtime`）或文件转写（`-filetrans`）等需要专用接口的音频模型。
 * 与后端 `moss_ai_protocol::url::validate_http_audio_model` 严格对齐；AssemblyAI 走自己的流式协议，
 * 官方流式模型名本身就带 `-realtime`，不在此列。
 */
export function isDedicatedAudioProtocolModel(modelId) {
  const lower = String(modelId || "").trim().toLowerCase();
  if (lower.startsWith("assemblyai-")) return false;
  return lower.includes("-realtime") || lower.includes("-filetrans");
}

/**
 * 为紧凑模型胶囊生成最多 2 个核心区分短标（单行展示、不堆砌彩色方框）：
 * - 槽位内：按目标用途提炼关键区分项；
 * - 抽屉内（`inDrawer: true`）：优先专用能力，纯对话标「对话」，Jev 标「Jev」，无能力标「未标注」。
 */
export function compactModelCapTags(model, { slotId = "", forEdit = false, inDrawer = false } = {}) {
  if (!model || typeof model !== "object") return [];
  const caps = new Set(effectiveModelCapabilities(model));

  if (inDrawer) {
    const tags = [];
    const priority = [
      ["asr", "识别"],
      ["tts", "合成"],
      ["image_gen", "生图"],
      ["image_edit", "改图"],
      ["vision", "看图"],
      ["reasoning", "思考"],
    ];
    for (const [cap, label] of priority) {
      if (caps.has(cap)) {
        tags.push(label);
        if (tags.length >= 2) return tags;
      }
    }
    if (tags.length > 0) return tags;
    if (caps.has("chat") || caps.has("tool_use")) return ["对话"];
    if (isJevModelId(model.id)) return ["Jev"];
    return ["未标注"];
  }

  switch (slotId) {
    case "voice_asr":
      return caps.has("asr") ? ["识别"] : [];
    case "voice_tts":
      return caps.has("tts") ? ["合成"] : [];
    case "voice_llm": {
      const tags = [];
      if (caps.has("vision")) tags.push("看图");
      if (caps.has("reasoning")) tags.push("思考");
      return tags.slice(0, 2);
    }
    case "draw_text":
    case "voice_vision":
      return caps.has("reasoning") ? ["思考"] : [];
    case "draw_image":
      if (forEdit) return [];
      return caps.has("image_edit") ? ["可改图"] : [];
    case "draw_edit":
    case "voice_jev":
    case "laser_feedback":
    default:
      return [];
  }
}

/** 生成模型悬停提示与无障碍描述（含完整模型 ID、全量能力与上下文窗口）。 */
export function modelFullCapSummary(model) {
  if (!model || typeof model !== "object") return "";
  const id = String(model.id || "").trim();
  const caps = effectiveModelCapabilities(model);
  let capText = "";
  if (caps.length > 0) {
    capText = caps.map((c) => AI_CAPABILITY_LABELS[c] || c).join("、");
  } else if (isJevModelId(id)) {
    capText = "Jev 决策";
  } else {
    capText = "未标注能力";
  }
  const ctx = formatContextWindow(model.context_window);
  return [id, capText, ctx].filter(Boolean).join(" · ");
}

/** 右侧密钥总管抽屉模型能力单选筛选项定义。 */
export const DRAWER_CAP_FILTERS = Object.freeze([
  { id: "all", label: "全部" },
  { id: "chat", label: "对话" },
  { id: "vision", label: "看图" },
  { id: "image", label: "生图/改图" },
  { id: "asr", label: "识别" },
  { id: "tts", label: "合成" },
  { id: "jev", label: "Jev" },
  { id: "unlabeled", label: "未标注" },
]);

/** 判断单条模型是否命中右侧抽屉指定的能力筛选胶囊。 */
export function modelMatchesDrawerCapFilter(model, filterId) {
  if (!filterId || filterId === "all") return true;
  if (!model || typeof model !== "object") return false;
  const caps = effectiveModelCapabilities(model);
  switch (filterId) {
    case "chat":
      return caps.includes("chat");
    case "vision":
      return caps.includes("vision");
    case "image":
      return caps.includes("image_gen") || caps.includes("image_edit");
    case "asr":
      return caps.includes("asr");
    case "tts":
      return caps.includes("tts");
    case "jev":
      return isJevModelId(model.id);
    case "unlabeled":
      return caps.length === 0 && !isJevModelId(model.id);
    default:
      return true;
  }
}

/** 与后端 `moss_ai_protocol::model_catalog::infer_model_maker` 严格一致的出品方排序。 */
export const MAKER_ORDER = Object.freeze([
  "DeepSeek",
  "Qwen",
  "智谱",
  "MiniMax",
  "阶跃星辰",
  "Kimi",
  "豆包",
  "OpenAI",
  "Claude",
  "Gemini",
  "xAI",
  "Llama",
  "Mistral",
  "其他",
]);

function matchMakerFromSlug(slug) {
  if (!slug) return "";
  if (slug.startsWith("gpt-sovits") || slug === "indextts" || slug === "edge-tts") return "";
  if (/^deepseek(?:$|[-_.\d])/.test(slug)) return "DeepSeek";
  if (/^(?:qwen|qwq|qvq|wanx?|tongyi|cosyvoice|paraformer|sensevoice|fun-asr|z-image)(?:$|[-_.\d])/.test(slug)) {
    return "Qwen";
  }
  if (/^(?:glm|chatglm|codegeex|cogview|cogvideo|autoglm)(?:$|[-_.\d])/.test(slug)) return "智谱";
  if (/^(?:minimax|abab)(?:$|[-_.\d])/.test(slug)) return "MiniMax";
  if (/^(?:stepfun|stepaudio|step(?:[-_.]|\d))/.test(slug)) return "阶跃星辰";
  if (/^(?:kimi|moonshot)(?:$|[-_.\d])/.test(slug)) return "Kimi";
  if (/^(?:doubao|seed-|seedream|seededit|seedance|jimeng|coze-|volc\.)/.test(slug)) return "豆包";
  if (/^(?:gpt(?:[-_.]|\d)|chatgpt|o[134](?:$|[-_.])|dall-e|whisper|tts-1|codex-mini|text-embedding|text-moderation|omni-moderation|sora)/.test(slug)) {
    return "OpenAI";
  }
  if (/^(?:claude|anthropic\.claude)(?:$|[-_.\d])/.test(slug)) return "Claude";
  if (/^(?:gemini|gemma|nano-banana|imagen|veo|learnlm)(?:$|[-_.\d])/.test(slug)) return "Gemini";
  if (/^grok(?:$|[-_.\d])/.test(slug)) return "xAI";
  if (/^(?:llama|meta-llama|codellama|code-llama)(?:$|[-_.\d])/.test(slug)) return "Llama";
  if (/^(?:mistral|mixtral|codestral|pixtral|ministral|magistral|devstral|mathstral|voxtral)(?:$|[-_.\d])/.test(slug)) {
    return "Mistral";
  }
  return "";
}

function matchMakerFromFamily(family) {
  if (!family) return "";
  const fromSlug = matchMakerFromSlug(family);
  if (fromSlug) return fromSlug;
  if (family === "gpt" || family === "openai" || family.startsWith("openai-")) return "OpenAI";
  if (family === "step" || family.startsWith("stepfun")) return "阶跃星辰";
  if (family === "seed" || family.startsWith("seed-")) return "豆包";
  return matchMakerFromNamespace(family);
}

function matchMakerFromNamespace(ns) {
  switch (ns) {
    case "deepseek":
    case "deepseek-ai":
      return "DeepSeek";
    case "qwen":
    case "alibaba":
    case "alibaba-cloud":
    case "dashscope":
    case "tongyi":
      return "Qwen";
    case "zhipu":
    case "zhipuai":
    case "z-ai":
    case "zai":
    case "zai-org":
    case "thudm":
    case "bigmodel":
      return "智谱";
    case "minimax":
    case "minimaxai":
      return "MiniMax";
    case "stepfun":
    case "stepfun-ai":
      return "阶跃星辰";
    case "kimi":
    case "moonshot":
    case "moonshotai":
      return "Kimi";
    case "doubao":
    case "bytedance":
    case "bytedance-seed":
    case "volcengine":
      return "豆包";
    case "openai":
      return "OpenAI";
    case "anthropic":
    case "claude":
      return "Claude";
    case "google":
    case "gemini":
      return "Gemini";
    case "xai":
    case "x-ai":
      return "xAI";
    case "meta":
    case "meta-llama":
    case "llama":
      return "Llama";
    case "mistral":
    case "mistralai":
      return "Mistral";
    default:
      return "";
  }
}

/** 推导模型出品方：优先取后端视图 `model.maker`，离线或未提供时按模型 ID 与 family 纯函数推导。 */
export function inferModelMaker(model) {
  if (model && typeof model === "object" && typeof model.maker === "string") {
    const explicit = model.maker.trim();
    if (explicit) {
      if (MAKER_ORDER.includes(explicit)) return explicit;
      const explicitLower = explicit.toLowerCase();
      const normalized = matchMakerFromNamespace(explicitLower) || matchMakerFromFamily(explicitLower);
      if (normalized) return normalized;
    }
  }

  const rawId = (typeof model === "string" ? model : String(model?.id || ""))
    .trim()
    .toLowerCase()
    .replace(/^~/, "");
  const rawFamily = (typeof model === "object" && typeof model?.family === "string" ? model.family : "")
    .trim()
    .toLowerCase();

  if (rawId) {
    const segments = rawId.split("/").filter(Boolean);
    const tail = (segments.length > 0 ? segments[segments.length - 1] : rawId).replace(/:[^/]+$/, "");
    const fromTail = matchMakerFromSlug(tail);
    if (fromTail) return fromTail;
    if (rawFamily) {
      const fromFamily = matchMakerFromFamily(rawFamily);
      if (fromFamily) return fromFamily;
    }
    for (let i = segments.length - 2; i >= 0; i -= 1) {
      const fromNs = matchMakerFromNamespace(segments[i]);
      if (fromNs) return fromNs;
    }
  } else if (rawFamily) {
    const fromFamily = matchMakerFromFamily(rawFamily);
    if (fromFamily) return fromFamily;
  }

  return "其他";
}

/** 将正整数上下文窗口格式化为紧凑标签（如 `128K` / `200K` / `1M` / `1.5M`），无效值返回空串。 */
export function formatContextWindow(ctx) {
  if (typeof ctx !== "number" || !Number.isSafeInteger(ctx) || ctx <= 0) return "";
  if (ctx >= 1_000_000) {
    if (ctx % 1_000_000 === 0) return `${ctx / 1_000_000}M`;
    if (ctx % 1_048_576 === 0) return `${ctx / 1_048_576}M`;
    const millions = Math.round((ctx / 1_000_000) * 10) / 10;
    return Number.isInteger(millions) ? `${millions}M` : `${millions.toFixed(1)}M`;
  }
  if (ctx >= 1_000) {
    if (ctx % 1_000 === 0) return `${ctx / 1_000}K`;
    if (ctx % 1_024 === 0) return `${ctx / 1_024}K`;
    const k = Math.round(ctx / 1_000);
    return k >= 1_000 ? "1M" : `${k}K`;
  }
  return String(ctx);
}

/** 提取模型面向胶囊展示的短名称（有独立 display_name 用之，否则剥离命名空间前缀）。 */
export function modelShortDisplayName(model) {
  const rawId = typeof model === "string" ? model.trim() : String(model?.id || "").trim();
  const rawName = typeof model === "object" && typeof model?.display_name === "string"
    ? model.display_name.trim()
    : "";
  if (rawName && rawName !== rawId) {
    return rawName;
  }
  const base = rawName || rawId;
  const slashIdx = base.lastIndexOf("/");
  return slashIdx >= 0 && slashIdx < base.length - 1 ? base.slice(slashIdx + 1) : base;
}

function isValidMonthDay(monthStr, dayStr) {
  const m = Number(monthStr);
  const d = Number(dayStr);
  return m >= 1 && m <= 12 && d >= 1 && d <= 31;
}

function normalizeReleaseDate(raw) {
  if (typeof raw !== "string") return null;
  const s = raw.trim();
  if (!s) return null;
  const iso = s.match(/^(\d{4})-(\d{2})-(\d{2})$/);
  if (iso && isValidMonthDay(iso[2], iso[3])) {
    return `${iso[1]}-${iso[2]}-${iso[3]}`;
  }
  const compact = s.match(/^(\d{4})(\d{2})(\d{2})$/);
  if (compact && isValidMonthDay(compact[2], compact[3])) {
    return `${compact[1]}-${compact[2]}-${compact[3]}`;
  }
  const ym = s.match(/^(\d{4})-(\d{2})$/);
  if (ym && Number(ym[2]) >= 1 && Number(ym[2]) <= 12) {
    return `${ym[1]}-${ym[2]}-00`;
  }
  return null;
}

/**
 * 从去除了命名空间、tag 与日期后缀的模型 slug 中剥离版本号，得到用于「每系最新」分桶的完整词干。
 * - 剥离独立数字版本段（如 `4` / `5.5` / `2.6`）与紧贴字母后的尾部版本号（如 `v2.6`→`v`、`k3`→`k`、`m4`→`m`、`o3`→`o`、`r1`→`r`、`qwen3.8`→`qwen`）；
 * - 严格保留参数规模（如 `31b`/`12b`/`70b`/`a3b`/`0.6b`/`2.4t`）、`4o` 及全部非版本词（如 `preview`/`healthcare`/`highspeed`/`flashx`/`neon`/`helium`/`daybreak`/`red`/`mopd`）。
 */
function normalizeModelFamilyStem(slug) {
  if (!slug) return "";
  const parts = [];
  for (const seg of slug.toLowerCase().replace(/_/g, "-").split("-")) {
    if (!seg) continue;
    if (/^\d+(?:\.\d+)*$/.test(seg)) continue;
    const versionedWord = seg.match(/^([a-z]+)\d+(?:\.\d+)*$/);
    parts.push(versionedWord ? versionedWord[1] : seg);
  }
  return parts.length > 0 ? parts.join("-") : slug.toLowerCase();
}

function parseModelIdFamilyAndDate(modelId) {
  const raw = String(modelId || "").trim().toLowerCase().replace(/^~/, "");
  if (!raw) return { slug: "", derivedDate: null, fallbackDate: null };
  const segments = raw.split("/").filter(Boolean);
  const tail = segments.length > 0 ? segments[segments.length - 1] : raw;
  const withoutTag = tail.replace(/:[^/]+$/, "");

  const dashIso = withoutTag.match(/^(.*)-(202\d)-(\d{2})-(\d{2})$/);
  if (dashIso && dashIso[1] && isValidMonthDay(dashIso[3], dashIso[4])) {
    return { slug: dashIso[1], derivedDate: `${dashIso[2]}-${dashIso[3]}-${dashIso[4]}`, fallbackDate: null };
  }
  const compact8 = withoutTag.match(/^(.*)-(202\d)(\d{2})(\d{2})$/);
  if (compact8 && compact8[1] && isValidMonthDay(compact8[3], compact8[4])) {
    return { slug: compact8[1], derivedDate: `${compact8[2]}-${compact8[3]}-${compact8[4]}`, fallbackDate: null };
  }
  const mmYyyy = withoutTag.match(/^(.*)-(\d{2})-(202\d)$/);
  if (mmYyyy && mmYyyy[1] && Number(mmYyyy[2]) >= 1 && Number(mmYyyy[2]) <= 12) {
    return { slug: mmYyyy[1], derivedDate: null, fallbackDate: `${mmYyyy[3]}-${mmYyyy[2]}-00` };
  }
  const yymmdd = withoutTag.match(/^(.*)-(\d{2})(\d{2})(\d{2})$/);
  if (yymmdd && yymmdd[1]) {
    const yy = Number(yymmdd[2]);
    if (yy >= 23 && yy <= 39 && isValidMonthDay(yymmdd[3], yymmdd[4])) {
      // 6 位 YYMMDD 常见与官方发布日差 1~2 天（如 glm-5-3-flash-260828 vs 2026-08-26），仅在缺 release_date 时兜底，避免旧版压过无后缀主别名
      return { slug: yymmdd[1], derivedDate: null, fallbackDate: `20${yymmdd[2]}-${yymmdd[3]}-${yymmdd[4]}` };
    }
  }
  const mmddDash = withoutTag.match(/^(.*)-(\d{2})-(\d{2})$/);
  if (mmddDash && mmddDash[1] && isValidMonthDay(mmddDash[2], mmddDash[3])) {
    return { slug: mmddDash[1], derivedDate: null, fallbackDate: null };
  }
  const fourDigit = withoutTag.match(/^(.*)-(\d{4})$/);
  if (fourDigit && fourDigit[1]) {
    // 4 位后缀可能是无年份 MMDD（如 0324 vs 1226），仅用于归一系名，不猜测日期顺序以免误藏新款
    return { slug: fourDigit[1], derivedDate: null, fallbackDate: null };
  }
  return { slug: withoutTag, derivedDate: null, fallbackDate: null };
}

/**
 * 按模型 ID 剥离日期与版本号后的完整词干分桶，仅保留同桶最新日期版本（同一天并列保留）。
 * 不依赖粗糙的 `model.family` 合并不同变体，确保参数规模与特化变体永不互藏。
 * 日期优先采信模型 ID 自带显式完整日期，其次回落 `model.release_date`。
 * 永不折叠：`pinnedIds`（当前正在用）、`model.source === "manual"`、`Array.isArray(model.capability_overrides)`、
 * 以及缺少可比日期的模型。
 */
export function filterLatestPerFamily(models, { pinnedIds = new Set() } = {}) {
  if (!Array.isArray(models) || models.length === 0) {
    return { visible: [], collapsedCount: 0 };
  }
  const pinned = pinnedIds instanceof Set ? pinnedIds : new Set(pinnedIds || []);
  const maxDateByFamily = new Map();

  const meta = models.map((model) => {
    if (!model || typeof model !== "object") {
      return { model, familyKey: null, dateKey: null, neverCollapse: true };
    }
    const maker = inferModelMaker(model);
    const explicitDate = normalizeReleaseDate(model.release_date);
    const { slug, derivedDate, fallbackDate } = parseModelIdFamilyAndDate(model.id);
    // 模型 ID 自带显式完整日期时优先用于比较，避免基础款旧 release_date 覆盖新日期版
    const dateKey = derivedDate || explicitDate || fallbackDate;
    const stem = normalizeModelFamilyStem(slug);
    const familyKey = dateKey && stem ? `${maker}::${stem}` : null;
    const neverCollapse = Boolean(
      pinned.has(model.id)
        || model.source === "manual"
        || Array.isArray(model.capability_overrides)
        || !familyKey
        || !dateKey,
    );
    if (familyKey && dateKey) {
      const prev = maxDateByFamily.get(familyKey);
      if (!prev || dateKey > prev) {
        maxDateByFamily.set(familyKey, dateKey);
      }
    }
    return { model, familyKey, dateKey, neverCollapse };
  });

  const visible = [];
  for (const item of meta) {
    if (item.neverCollapse || item.dateKey === maxDateByFamily.get(item.familyKey)) {
      visible.push(item.model);
    }
  }
  return {
    visible,
    collapsedCount: models.length - visible.length,
  };
}

/**
 * 按 `MAKER_ORDER` 出品方分组（空组不返回），并标出同组内共享同一短显示名的重名集合（小写 key 的 `Set`）供 UI 补显精简 ID 消歧。
 * @returns {Array<{ maker: string, models: Array, duplicateNames: Set<string> }>}
 */
export function groupModelsByMaker(models) {
  if (!Array.isArray(models) || models.length === 0) return [];
  const buckets = new Map();
  for (const model of models) {
    if (!model || typeof model !== "object") continue;
    const maker = inferModelMaker(model);
    let list = buckets.get(maker);
    if (!list) {
      list = [];
      buckets.set(maker, list);
    }
    list.push(model);
  }

  const groups = [];
  const seenMakers = new Set();
  const pushGroup = (maker, list) => {
    if (!list || list.length === 0) return;
    const nameCounts = new Map();
    for (const m of list) {
      const key = modelShortDisplayName(m).toLowerCase();
      nameCounts.set(key, (nameCounts.get(key) || 0) + 1);
    }
    const duplicateNames = new Set();
    for (const [key, count] of nameCounts.entries()) {
      if (count > 1) duplicateNames.add(key);
    }
    groups.push({ maker, models: list, duplicateNames });
  };

  for (const maker of MAKER_ORDER) {
    seenMakers.add(maker);
    pushGroup(maker, buckets.get(maker));
  }
  for (const [maker, list] of buckets.entries()) {
    if (!seenMakers.has(maker)) pushGroup(maker, list);
  }
  return groups;
}
