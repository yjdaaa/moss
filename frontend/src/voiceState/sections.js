// 云端模型分区（大模型 / 语音识别 / 语音合成）：表单、地址补全、模型列表与音色预设。

export const VOICE_POLL_MS = 4000;

export const SECTIONS = [
  { key: "llm", label: "大模型", hint: "填写基础地址，如 https://<服务地址>/v1" },
  { key: "asr", label: "语音识别", hint: "可填基础地址，自动补全为 …/audio/transcriptions" },
  { key: "tts", label: "语音合成", hint: "可填基础地址，自动补全为 …/audio/speech" },
];

/** 只有 MOSS 桌面端（Tauri 窗口、本机后端、有桌面会话）才显示语音中心入口（A-69）。 */
export function voiceCenterAvailable({ hasInvoke, desktopSession, remote }) {
  return Boolean(hasInvoke) && Boolean(desktopSession) && !remote;
}

function isAlibabaCompatHost(host) {
  const lower = String(host || "").toLowerCase();
  return (
    lower === "dashscope.aliyuncs.com" ||
    lower === "dashscope-intl.aliyuncs.com" ||
    lower === "qianwenaiapi.com" ||
    lower.endsWith(".qianwenaiapi.com") ||
    lower === "qwencloudapi.com" ||
    lower.endsWith(".qwencloudapi.com") ||
    lower === "maas.aliyuncs.com" ||
    lower.endsWith(".maas.aliyuncs.com")
  );
}

function cleanSchemeAndWhitespace(text) {
  const trimmed = String(text || "").trim();
  if (!trimmed) return "";
  const cleaned =
    /^(?:https?|wss?):\/\//i.test(trimmed) && !/[<>]/.test(trimmed)
      ? trimmed.replace(/\s+/g, "").replace(/^(https?|wss?):\/\//i, (m) => m.toLowerCase())
      : trimmed;
  return cleaned.replace(/\/+$/, "");
}

function completeAlibabaBareRoot(base) {
  if (!base || !/^https?:\/\//i.test(base)) return base;
  try {
    const parsed = new URL(base);
    if (
      (parsed.pathname === "/" || parsed.pathname === "") &&
      !parsed.search &&
      !parsed.hash &&
      isAlibabaCompatHost(parsed.hostname)
    ) {
      return `${base}/compatible-mode/v1`;
    }
  } catch {
    return base;
  }
  return base;
}

/** 清理多行复制粘贴带入的空白字符、统一小写协议头（保留 `<` `>` 以便拦截占位符），并为千问/百炼裸根域名自动补齐 `/compatible-mode/v1`。 */
export function cleanUrlInput(text) {
  return completeAlibabaBareRoot(cleanSchemeAndWhitespace(text));
}

function trimEndSlash(text) {
  return String(text || "").trim().replace(/\/+$/, "");
}

/**
 * 豆包流式（NV7，只用于内置服务的识别与合成）的默认地址与资源 ID，与桌面端 `moss_voice::models` 一致。
 * 表单的 `kind` 为 "doubao" 时使用；没有 `kind` 即 OpenAI 兼容（外部服务端向导的表单永远没有）。
 */
export const DOUBAO_DEFAULTS = {
  asr: { url: "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async", model: "volc.bigasr.sauc.duration" },
  tts: { url: "wss://openspeech.bytedance.com/api/v3/tts/bidirection", model: "seed-tts-2.0" },
};

/** 豆包流式无在线模型列表接口，内置常用资源 ID 供下拉选取（仍可手动填写其他控制台资源 ID）。 */
export const DOUBAO_MODEL_OPTIONS = {
  asr: [
    { id: "volc.bigasr.sauc.duration", hint: "流式识别 1.0 · 小时版（默认）" },
    { id: "volc.bigasr.sauc.concurrent", hint: "流式识别 1.0 · 并发版" },
    { id: "volc.seedasr.sauc.duration", hint: "流式识别 2.0 · 小时版" },
    { id: "volc.seedasr.sauc.concurrent", hint: "流式识别 2.0 · 并发版" },
  ],
  tts: [
    { id: "seed-tts-2.0", hint: "语音合成 2.0（默认）" },
    { id: "seed-tts-1.0", hint: "语音合成 1.0" },
    { id: "volc.service_type.10029", hint: "大模型语音合成 · 并发版" },
  ],
};

/** 千问 AI / 阿里云百炼原生语音合成与声音克隆默认配置及支持模型（n123）。 */
export const DASHSCOPE_DEFAULTS = {
  tts: { url: "https://maas.qianwenaiapi.com/api/v1", model: "qwen-audio-3.1-tts-flash" },
};

export const DASHSCOPE_MODEL_OPTIONS = {
  tts: [
    { id: "qwen-audio-3.1-tts-flash", hint: "Qwen-Audio 3.1 Flash · 低延迟流式，支持声音克隆（推荐）" },
    { id: "qwen-audio-3.1-tts-plus", hint: "Qwen-Audio 3.1 Plus · 高表现力流式，支持声音克隆" },
    { id: "qwen3-tts-flash", hint: "Qwen3-TTS Flash · 仅系统音色（如 Cherry），不支持克隆与调语速" },
    { id: "qwen-audio-3.0-tts-flash", hint: "Qwen-Audio 3.0 Flash · 支持声音克隆" },
    { id: "qwen-audio-3.0-tts-plus", hint: "Qwen-Audio 3.0 Plus · 支持声音克隆" },
    { id: "cosyvoice-v3.5-flash", hint: "CosyVoice v3.5 Flash · 支持声音克隆" },
    { id: "cosyvoice-v3.5-plus", hint: "CosyVoice v3.5 Plus · 支持声音克隆" },
  ],
};

/** 微软 Edge 在线朗读免费合成默认配置与常用中文音色（n167，非官方接口，免密钥）。 */
export const EDGE_DEFAULTS = {
  tts: {
    url: "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
    model: "edge-tts",
    voice: "zh-CN-XiaoxiaoNeural",
  },
};

export const EDGE_VOICE_PRESETS = [
  { id: "zh-CN-XiaoxiaoNeural", hint: "晓晓 · 温暖自然女声（默认）" },
  { id: "zh-CN-YunxiNeural", hint: "云希 · 阳光青年男声" },
  { id: "zh-CN-XiaoyiNeural", hint: "晓伊 · 活泼甜美女声" },
  { id: "zh-CN-YunjianNeural", hint: "云健 · 沉稳磁性男声" },
  { id: "zh-CN-XiaohanNeural", hint: "晓涵 · 温柔亲和女声" },
  { id: "zh-CN-YunyangNeural", hint: "云扬 · 标准播报男声" },
];

/** 自建声音克隆流式合成默认配置（本机或局域网 N 卡上的 GPT-SoVITS api_v2.py / IndexTTS 流式服务）。 */
export const GPT_SOVITS_DEFAULTS = {
  tts: {
    url: "http://127.0.0.1:9880",
    ttsUrl: "http://127.0.0.1:9880/tts",
    model: "gpt-sovits",
    voice: "default",
  },
};

export const GPT_SOVITS_MODEL_OPTIONS = {
  tts: [
    { id: "gpt-sovits", hint: "GPT-SoVITS api_v2.py · 低延迟流式，需填参考原话" },
    { id: "indextts", hint: "IndexTTS / IndexTTS2 · 配套 indextts_server.py，参考原话可留空" },
  ],
};

export const GPT_SOVITS_BUNDLED_VOICES = [
  {
    id: "voices/xiaoxiao.wav",
    hint: "晓晓 · 温暖自然女声（随仓库附带）",
    promptText: "你好，我是小智，木板放好之后随时跟我说一声。",
  },
  {
    id: "voices/yunxi.wav",
    hint: "云希 · 阳光青年男声（随仓库附带）",
    promptText: "设备已经准备就绪，告诉我你想刻什么图案吧。",
  },
  {
    id: "voices/xiaoyi.wav",
    hint: "晓伊 · 活泼清脆女声（随仓库附带）",
    promptText: "收到你的指令了，我先帮你生成一份预览看看效果。",
  },
  {
    id: "voices/yunjian.wav",
    hint: "云健 · 沉稳磁性男声（随仓库附带）",
    promptText: "参数已经核对完毕，确认无误后我们就可以开始加工。",
  },
];

export const GPT_SOVITS_VOICE_PRESETS = [
  { id: "default", hint: "服务端默认参考音频（IndexTTS 自动挂载晓晓女声）" },
  ...GPT_SOVITS_BUNDLED_VOICES,
];

export function isDoubao(form) {
  return form?.kind === "doubao";
}

export function isEdge(form) {
  return form?.kind === "edge";
}

export function isGptSovits(form) {
  return form?.kind === "gpt_sovits";
}

function isLoopbackHost(hostname) {
  const clean = String(hostname || "").replace(/^\[|\]$/g, "").toLowerCase();
  return clean === "127.0.0.1" || clean === "localhost" || clean === "::1";
}

function isPrivateOrLoopbackHost(hostname) {
  const clean = String(hostname || "").replace(/^\[|\]$/g, "").toLowerCase();
  if (isLoopbackHost(clean)) return true;
  const v4 = clean.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
  if (v4) {
    const parts = v4.slice(1).map(Number);
    if (parts.some((n) => n < 0 || n > 255)) return false;
    const [a, b] = parts;
    return (
      a === 127 ||
      a === 10 ||
      (a === 172 && b >= 16 && b <= 31) ||
      (a === 192 && b === 168) ||
      (a === 169 && b === 254) ||
      (a === 100 && b >= 64 && b <= 127)
    );
  }
  if (!clean.includes(":")) return false;
  return /^f[cd][0-9a-f]{2}:/.test(clean) || /^fe[89ab][0-9a-f]:/.test(clean);
}

export function gptSovitsTtsUrl(url) {
  const cleaned = cleanSchemeAndWhitespace(url).replace(/\/+$/, "");
  if (!cleaned) return GPT_SOVITS_DEFAULTS.tts.ttsUrl;
  if (!/^https?:\/\//i.test(cleaned) || /[<>\s]/.test(cleaned)) return cleaned;
  let parsed;
  try {
    parsed = new URL(cleaned);
  } catch {
    return cleaned;
  }
  if (parsed.username || parsed.password || parsed.search || parsed.hash || !parsed.hostname) {
    return cleaned;
  }
  let path = trimEndSlash(parsed.pathname || "");
  for (const suffix of ["/v1/audio/speech", "/audio/speech", "/v1", "/tts"]) {
    if (path.endsWith(suffix)) {
      path = trimEndSlash(path.slice(0, -suffix.length));
      break;
    }
  }
  return `${parsed.origin}${path}/tts`;
}

/** 宽松解析服务地址：缺协议头按 http 看待，端口与路径都容忍；不是 http(s) 返回 null。 */
function parseServiceUrl(url) {
  const cleaned = cleanSchemeAndWhitespace(url);
  if (!cleaned || /[<>\s]/.test(cleaned)) return null;
  const withScheme = /^[a-z][a-z0-9+.-]*:\/\//i.test(cleaned) ? cleaned : `http://${cleaned}`;
  try {
    const parsed = new URL(withScheme);
    return /^https?:$/.test(parsed.protocol) ? parsed : null;
  } catch {
    return null;
  }
}

/** 地址是否指向本机（localhost / 127.x.x.x / [::1]）。 */
export function isLoopbackServiceUrl(url) {
  const parsed = parseServiceUrl(url);
  if (!parsed) return false;
  const host = parsed.hostname.replace(/^\[|\]$/g, "").toLowerCase();
  return host === "localhost" || host === "::1" || /^127\.\d{1,3}\.\d{1,3}\.\d{1,3}$/.test(host);
}

/** 地址里写明的端口（字符串）；没写返回空串。 */
export function serviceUrlPort(url) {
  return parseServiceUrl(url)?.port || "";
}

export function gptSovitsBaseUrl(url) {
  const ttsUrl = gptSovitsTtsUrl(url);
  if (!/^https?:\/\//i.test(ttsUrl)) return ttsUrl;
  return ttsUrl.endsWith("/tts") ? ttsUrl.slice(0, -4) : ttsUrl;
}

function isAlibabaHostUrl(url) {
  const raw = cleanSchemeAndWhitespace(url);
  if (!raw || !/^https?:\/\//i.test(raw)) return false;
  try {
    return isAlibabaCompatHost(new URL(raw).hostname);
  } catch {
    return false;
  }
}

function isAlibabaPaygOrLoopbackUrl(url) {
  const raw = cleanSchemeAndWhitespace(url);
  if (!raw || !/^https?:\/\//i.test(raw)) return false;
  try {
    const parsed = new URL(raw);
    const host = (parsed.hostname || "").toLowerCase();
    if (host.startsWith("token-plan.")) return false;
    return isAlibabaCompatHost(host) || isLoopbackHost(host);
  } catch {
    return false;
  }
}

export function isDashscope(form) {
  return form?.kind === "dashscope";
}

const DASHSCOPE_KNOWN_MODELS = DASHSCOPE_MODEL_OPTIONS.tts.map((item) => item.id).sort((a, b) => b.length - a.length);

/** 若克隆音色 ID 带明确模型前缀（`<target_model>-...`），返回绑定的目标模型名。 */
export function inferDashscopeVoiceTargetModel(voiceId) {
  const clean = String(voiceId || "").trim();
  if (!clean) return "";
  const lower = clean.toLowerCase();
  return DASHSCOPE_KNOWN_MODELS.find((model) => lower.startsWith(`${model.toLowerCase()}-`)) || "";
}

function isLikelyDashscopeClonedVoice(voiceId) {
  const clean = String(voiceId || "").trim();
  return Boolean(inferDashscopeVoiceTargetModel(clean)) || /^qwen-tts-vc-/i.test(clean) || /^cosyvoice-v\d/i.test(clean);
}

export function dashscopeApiBaseUrl(url) {
  const cleaned = cleanSchemeAndWhitespace(url);
  if (!cleaned) return DASHSCOPE_DEFAULTS.tts.url;
  if (!/^https?:\/\//i.test(cleaned) || /[<>\s]/.test(cleaned)) return cleaned;
  let parsed;
  try {
    parsed = new URL(cleaned);
  } catch {
    return cleaned;
  }
  if (parsed.username || parsed.password || parsed.search || parsed.hash || !parsed.hostname) {
    return cleaned;
  }
  const suffixes = [
    "/services/audio/tts/SpeechSynthesizer",
    "/services/audio/tts/speechsynthesizer",
    "/services/audio/tts/customization",
    "/services/aigc/multimodal-generation/generation",
    "/services/aigc/text2audio/generation",
    "/chat/completions",
    "/audio/transcriptions",
    "/audio/speech",
    "/models",
    "/compatible-mode/v1",
    "/api/v1",
    "/v1",
  ];
  let path = trimEndSlash(parsed.pathname || "");
  while (true) {
    const matched = suffixes.find((suffix) => path.endsWith(suffix));
    if (!matched) break;
    const stripped = trimEndSlash(path.slice(0, -matched.length));
    if (stripped === path) break;
    path = stripped;
  }
  return `${parsed.origin}${path}/api/v1`;
}

export function isDashscopeMultimodalTtsModel(model) {
  const lower = String(model || "").trim().toLowerCase();
  if (!lower) return false;
  const slashIdx = lower.lastIndexOf("/");
  const base = slashIdx >= 0 ? lower.slice(slashIdx + 1) : lower;
  if (base.includes("realtime")) return false;
  return (
    base === "qwen3-tts"
    || base.startsWith("qwen3-tts-")
    || base === "qwen-tts"
    || base.startsWith("qwen-tts-")
  );
}

export function isDashscopeTtsSpeedFixed(form) {
  return isDashscope(form) && isDashscopeMultimodalTtsModel(form?.model);
}

export function dashscopeTtsSpeedNote(form) {
  if (!isDashscopeTtsSpeedFixed(form)) return "";
  return "仅支持系统音色，语速调节不生效，且不支持声音克隆";
}

export function dashscopeTtsUrl(url, model = "") {
  const base = dashscopeApiBaseUrl(url);
  if (!base.endsWith("/api/v1")) return base;
  return isDashscopeMultimodalTtsModel(model)
    ? `${base}/services/aigc/multimodal-generation/generation`
    : `${base}/services/audio/tts/SpeechSynthesizer`;
}

function isOfficialHttpsHostUrl(url, expectedHost) {
  const trimmed = String(url || "").trim();
  if (!trimmed || /[<>\s\\]/.test(trimmed)) return false;
  if (!/^https:\/\//i.test(trimmed)) return false;
  const afterScheme = trimmed.slice(8);
  const authorityEnd = afterScheme.search(/[/?#]/);
  const authority = authorityEnd >= 0 ? afterScheme.slice(0, authorityEnd) : afterScheme;
  if (!authority || authority.includes("@")) return false;
  const colonIdx = authority.indexOf(":");
  if (colonIdx >= 0 && authority.slice(colonIdx + 1) !== "443") return false;
  try {
    const parsed = new URL(trimmed);
    if (parsed.username || parsed.password) return false;
    return (
      parsed.protocol === "https:" &&
      (parsed.port || "443") === "443" &&
      parsed.hostname.toLowerCase() === expectedHost
    );
  } catch {
    return false;
  }
}

/** 判断目标地址是否为官方 OpenRouter HTTPS 服务（严格对齐后端 `is_openrouter_https_url`：仅允许 `https://openrouter.ai:443`）。 */
export function isOpenRouterHttpsUrl(url) {
  return isOfficialHttpsHostUrl(url, "openrouter.ai");
}

/** 判断目标地址是否为官方 TypeSafe HTTPS 服务（严格对齐后端 `is_typesafe_https_url`：仅允许 `https://api.typesafe.ai:443`）。 */
export function isTypeSafeHttpsUrl(url) {
  return isOfficialHttpsHostUrl(url, "api.typesafe.ai");
}

/** 判断目标地址是否为受支持的官方云端 Jev 服务（OpenRouter 或 TypeSafe 官方直连）。 */
export function isOfficialCloudJevUrl(url) {
  return isOpenRouterHttpsUrl(url) || isTypeSafeHttpsUrl(url);
}

export function sameCloudOriginKey(urlA, urlB) {
  const cleanA = cleanSchemeAndWhitespace(urlA);
  const cleanB = cleanSchemeAndWhitespace(urlB);
  if (!cleanA || !cleanB) return false;
  try {
    const a = new URL(cleanA);
    const b = new URL(cleanB);
    if (a.username || a.password || b.username || b.password) return false;
    const portOf = (u) => u.port || (u.protocol === "https:" ? "443" : u.protocol === "http:" ? "80" : "");
    if (a.protocol !== b.protocol || portOf(a) !== portOf(b)) return false;
    if (a.hostname.toLowerCase() !== b.hostname.toLowerCase()) return false;
    if (a.protocol === "https:") return true;
    return a.protocol === "http:" && isLoopbackHost(a.hostname);
  } catch {
    return false;
  }
}

/** 判断当前分区已保存的 `entry` 是否与正在编辑的 `form` 同源，防止切换服务商后误把旧密钥状态当作新服务商已配置。 */
export function ownKeyReusable(entry, form = null, section = "") {
  if (!entry?.key_set) return false;
  if (!form || (!entry.configured && !entry.url && !entry.kind)) return true;
  const savedKind = entry.kind || "openai";
  const formKind = form.kind || "openai";
  if (savedKind === "edge" || formKind === "edge") return false;
  if (savedKind === "gpt_sovits" || formKind === "gpt_sovits") {
    if (savedKind !== "gpt_sovits" || formKind !== "gpt_sovits") return false;
    return gptSovitsTtsUrl(entry.url) === gptSovitsTtsUrl(form.url);
  }
  if (savedKind === "doubao" || formKind === "doubao") {
    if (savedKind !== "doubao" || formKind !== "doubao") return false;
    const defUrl = DOUBAO_DEFAULTS[section]?.url || "";
    try {
      const a = new URL(cleanUrlInput(entry.url) || defUrl);
      const b = new URL(cleanUrlInput(form.url) || defUrl);
      return (
        a.protocol === "wss:" &&
        b.protocol === "wss:" &&
        !a.username &&
        !a.password &&
        !b.username &&
        !b.password &&
        (a.port || "443") === (b.port || "443") &&
        a.hostname.toLowerCase() === b.hostname.toLowerCase()
      );
    } catch {
      return false;
    }
  }
  const targetUrl = formKind === "dashscope" ? dashscopeTtsUrl(form.url, form.model) : modelsListUrl(form.url);
  if (!targetUrl) return false;
  if (savedKind === "openai" && formKind === "openai" && modelsListUrl(entry.url) === targetUrl) {
    return true;
  }
  return sameCloudOriginKey(targetUrl, entry.url);
}

const DASHSCOPE_QWEN_VOICE_PRESETS = [
  { id: "longanhuan_v3.1", hint: "龙安欢 · 活力自然女声（默认）" },
  { id: "qiaoxiaojiao_v3.1", hint: "巧小娇 · 灵动俏皮女声" },
  { id: "longanlingxin_v3.1", hint: "龙安灵心 · 知性播客女声" },
  { id: "longanfengyue_v3.1", hint: "龙安风悦 · 温柔舒缓女声" },
  { id: "longfeifei_v3.1", hint: "龙菲菲 · 亲和自然女声" },
  { id: "xunanchuan_v3.1", hint: "许南川 · 沉稳磁性男声" },
  { id: "wenhuaizhi_v3.1", hint: "温怀知 · 温和青年男声" },
  { id: "huozhuoshi_v3.1", hint: "霍卓石 · 浑厚低沉男声" },
];

const DASHSCOPE_QWEN3_TTS_VOICE_PRESETS = [
  { id: "Cherry", hint: "Cherry · 亲切自然女声（默认）" },
  { id: "Serena", hint: "Serena · 温和知性女声" },
  { id: "Ethan", hint: "Ethan · 阳光标准男声" },
  { id: "Chelsie", hint: "Chelsie · 活力甜美女声" },
];

const OPENAI_VOICE_PRESETS = [
  { id: "alloy", hint: "Alloy · 中性均衡（默认）" },
  { id: "nova", hint: "Nova · 活力女声" },
  { id: "shimmer", hint: "Shimmer · 温柔女声" },
  { id: "echo", hint: "Echo · 温暖男声" },
  { id: "onyx", hint: "Onyx · 浑厚男声" },
  { id: "fable", hint: "Fable · 叙事音色" },
  { id: "coral", hint: "Coral · 自然女声" },
  { id: "sage", hint: "Sage · 知性音色" },
];

const COSYVOICE_SPEAKERS = [
  { suffix: "anna", hint: "Anna · 沉稳女声（默认）" },
  { suffix: "alex", hint: "Alex · 沉稳男声" },
  { suffix: "bella", hint: "Bella · 活力女声" },
  { suffix: "benjamin", hint: "Benjamin · 低沉男声" },
  { suffix: "charles", hint: "Charles · 磁性男声" },
  { suffix: "claire", hint: "Claire · 温柔女声" },
  { suffix: "david", hint: "David · 欢快男声" },
  { suffix: "diana", hint: "Diana · 欢快女声" },
];

const DOUBAO_V2_VOICE_PRESETS = [
  { id: "zh_female_vv_uranus_bigtts", hint: "Vivi 2.0 · 中文女声（默认）" },
  { id: "zh_female_xiaohe_uranus_bigtts", hint: "小荷 2.0 · 自然女声" },
  { id: "zh_male_m191_uranus_bigtts", hint: "云舟 2.0 · 沉稳男声" },
  { id: "zh_male_taocheng_uranus_bigtts", hint: "小天 2.0 · 阳光男声" },
];

const DOUBAO_V1_VOICE_PRESETS = [
  { id: "zh_female_cancan_mars_bigtts", hint: "灿灿 · 甜美女声（默认）" },
  { id: "zh_female_shuangkuaisisi_moon_bigtts", hint: "爽快思思 · 中文女声" },
  { id: "zh_male_wennuanahu_moon_bigtts", hint: "温暖阿虎 · 中文男声" },
  { id: "zh_female_wanwanxiaohe_moon_bigtts", hint: "湾湾小何 · 温柔女声" },
];

/** 千问 / 百炼当前填写的合成模型是否支持 `voice-enrollment` 声音克隆（`qwen3-tts*` / `qwen-tts*` 仅支持系统音色）。 */
export function canCloneDashscopeModel(form) {
  if (!isDashscope(form)) return false;
  return !isDashscopeMultimodalTtsModel(form?.model);
}

/**
 * 当前生效的大模型是否支持 `llm_fast_reply`（关闭思考参数，对齐 `openai.rs::thinking_off_params`）：
 * - Colab T4 接管期间固定走云端 vLLM，不传该参数 -> `false`；
 * - 未配置大模型时保留显示（方便预先开关）；
 * - 已配置大模型时仅对百炼/千问、硅基流动、火山方舟、智谱/Z.ai、OpenRouter 及 OpenAI `gpt-5*`（且非纯推理模型）返回 `true`。
 */
export function isLlmFastReplySupported(status) {
  if (status?.local?.colab?.active) return false;
  const llm = status?.models?.llm;
  const rawUrl = cleanSchemeAndWhitespace(llm?.url);
  if (!llm?.configured || !rawUrl) return true;
  let host = "";
  try {
    host = new URL(/^https?:\/\//i.test(rawUrl) ? rawUrl : `https://${rawUrl}`).hostname.toLowerCase();
  } catch {
    return false;
  }
  const model = String(llm?.model || "").trim().toLowerCase();
  if (/(?:^|\/)(?:deepseek-r1|qwq)(?:$|[-_.:])/i.test(model)) return false;
  const on = (suffix) => host === suffix || host.endsWith(`.${suffix}`);
  if (isAlibabaCompatHost(host) || on("siliconflow.cn") || on("siliconflow.com")) return true;
  if (on("volces.com") || on("bigmodel.cn") || on("z.ai") || on("openrouter.ai")) return true;
  if (on("api.openai.com") && model.startsWith("gpt-5")) return true;
  return false;
}

/** 根据当前语音合成表单（接口类型 + 模型名）返回推荐音色列表，仍支持手动填写任意音色。 */
export function ttsVoiceOptionsFor(form) {
  const model = String(form?.model || "").trim();
  if (isEdge(form)) {
    return EDGE_VOICE_PRESETS;
  }
  if (isGptSovits(form)) {
    return model.toLowerCase() === "indextts" ? GPT_SOVITS_VOICE_PRESETS : GPT_SOVITS_BUNDLED_VOICES;
  }
  if (isDashscope(form)) {
    if (!model || /^qwen-audio-3\.1-tts/i.test(model)) return DASHSCOPE_QWEN_VOICE_PRESETS;
    if (isDashscopeMultimodalTtsModel(model)) return DASHSCOPE_QWEN3_TTS_VOICE_PRESETS;
    return [];
  }
  if (isDoubao(form)) {
    const isV1 = model === "seed-tts-1.0" || model === "volc.service_type.10029";
    return isV1 ? DOUBAO_V1_VOICE_PRESETS : DOUBAO_V2_VOICE_PRESETS;
  }
  if (/cosyvoice|moss-ttsd/i.test(model)) {
    return COSYVOICE_SPEAKERS.map((item) => ({
      id: `${model}:${item.suffix}`,
      hint: item.hint,
    }));
  }
  return OPENAI_VOICE_PRESETS;
}

const ALL_OPENAI_PRESET_IDS = new Set(OPENAI_VOICE_PRESETS.map((v) => v.id));
const ALL_DOUBAO_PRESET_IDS = new Set([...DOUBAO_V2_VOICE_PRESETS, ...DOUBAO_V1_VOICE_PRESETS].map((v) => v.id));
const ALL_DASHSCOPE_PRESET_IDS = new Set(
  [...DASHSCOPE_QWEN_VOICE_PRESETS, ...DASHSCOPE_QWEN3_TTS_VOICE_PRESETS].map((v) => v.id),
);
const ALL_EDGE_PRESET_IDS = new Set(EDGE_VOICE_PRESETS.map((v) => v.id));
const BUNDLED_SOVITS_PROMPT_MAP = new Map(GPT_SOVITS_BUNDLED_VOICES.map((v) => [v.id, v.promptText]));
const ALL_BUNDLED_SOVITS_PROMPTS = new Set(GPT_SOVITS_BUNDLED_VOICES.map((v) => v.promptText));

export function bundledSovitsPromptFor(voiceId) {
  return BUNDLED_SOVITS_PROMPT_MAP.get(String(voiceId || "").trim()) || "";
}

/**
 * 更新语音合成音色或参考音频路径（手填或下拉点选）：
 * - 对自建流式克隆（`gpt_sovits`）：切换或手改参考 `.wav` 路径时，若当前 `prompt_text` 仍是旧预置音色绑定的内置台词，
 *   则自动同步为新预置台词（选新预置时）或清空（手填自有路径 / 选 `default` / 切 `indextts` 时），保留用户自填原话。
 */
export function applyTtsVoiceChange(form, nextVoice, pickedOption = null) {
  const prev = form || {};
  const next = {
    ...prev,
    voice: nextVoice,
    ...(pickedOption?.targetModel ? { model: pickedOption.targetModel } : {}),
  };
  if (!isGptSovits(next)) {
    return next;
  }
  const isIdx = String(next.model || "").trim().toLowerCase() === "indextts";
  const prevVoice = String(prev.voice || "").trim();
  const cleanNextVoice = String(nextVoice || "").trim();
  const curPrompt = String(prev.prompt_text || "").trim();
  const prevBundledPrompt = bundledSovitsPromptFor(prevVoice);
  const wasBoundToBundledPreset =
    Boolean(curPrompt) &&
    ((prevBundledPrompt && curPrompt === prevBundledPrompt) || ALL_BUNDLED_SOVITS_PROMPTS.has(curPrompt));

  if (isIdx) {
    if (wasBoundToBundledPreset) {
      next.prompt_text = "";
    }
    return next;
  }

  const nextBundledPrompt = pickedOption?.promptText || bundledSovitsPromptFor(cleanNextVoice);
  if (nextBundledPrompt) {
    if (pickedOption?.promptText || !curPrompt || wasBoundToBundledPreset) {
      next.prompt_text = nextBundledPrompt;
    }
    return next;
  }

  if (wasBoundToBundledPreset) {
    next.prompt_text = "";
  }
  return next;
}

function isEdgeNeuralVoice(voiceId) {
  return ALL_EDGE_PRESET_IDS.has(voiceId) || /^[a-z]{2}-[a-z]{2}-[\w-]+Neural$/i.test(String(voiceId || "").trim());
}

/** 选定合成模型或切换接口类型时，若音色为空或与新模型/接口不兼容，自动填入新模型默认音色。 */
export function applyDefaultTtsVoice(form, nextModel = form?.model) {
  const next = { ...form, model: nextModel };
  if (isGptSovits(next)) {
    const isIndexTts = String(nextModel || "").trim().toLowerCase() === "indextts";
    const trimmedUrl = String(next.url || "").trim().replace(/\/+$/, "");
    if (isIndexTts && /^http:\/\/(?:127\.0\.0\.1|localhost):9880(\/tts)?$/i.test(trimmedUrl)) {
      next.url = trimmedUrl.replace(/:9880\b/, ":9881");
    } else if (!isIndexTts && /^http:\/\/(?:127\.0\.0\.1|localhost):9881(\/tts)?$/i.test(trimmedUrl)) {
      next.url = trimmedUrl.replace(/:9881\b/, ":9880");
    }
  }
  const options = ttsVoiceOptionsFor(next);
  const defaultVoice = options[0]?.id || "";
  const currentVoice = String(next.voice || "").trim();
  if (!currentVoice) {
    next.voice = defaultVoice;
    if (isGptSovits(next)) {
      const isIndexTts = String(nextModel || "").trim().toLowerCase() === "indextts";
      if (!isIndexTts) {
        const curPrompt = String(next.prompt_text || "").trim();
        if (!curPrompt || ALL_BUNDLED_SOVITS_PROMPTS.has(curPrompt)) {
          next.prompt_text = bundledSovitsPromptFor(defaultVoice);
        }
      } else if (ALL_BUNDLED_SOVITS_PROMPTS.has(String(next.prompt_text || "").trim())) {
        next.prompt_text = "";
      }
    }
    return next;
  }
  if (isEdge(next)) {
    if (!isEdgeNeuralVoice(currentVoice)) {
      next.voice = defaultVoice;
    }
    return next;
  }
  if (isGptSovits(next)) {
    const prevModel = String(form?.model || "").trim().toLowerCase();
    const isIndexTts = String(nextModel || "").trim().toLowerCase() === "indextts";
    const curPrompt = String(next.prompt_text || "").trim();
    if (!isIndexTts && currentVoice === "default") {
      next.voice = defaultVoice;
      if (!curPrompt || ALL_BUNDLED_SOVITS_PROMPTS.has(curPrompt)) {
        next.prompt_text = bundledSovitsPromptFor(defaultVoice);
      }
      return next;
    }
    if (
      ALL_OPENAI_PRESET_IDS.has(currentVoice) ||
      ALL_DOUBAO_PRESET_IDS.has(currentVoice) ||
      ALL_DASHSCOPE_PRESET_IDS.has(currentVoice) ||
      isEdgeNeuralVoice(currentVoice) ||
      /_v3\.1$/i.test(currentVoice) ||
      isLikelyDashscopeClonedVoice(currentVoice)
    ) {
      next.voice = defaultVoice;
      if (!isIndexTts && (!curPrompt || ALL_BUNDLED_SOVITS_PROMPTS.has(curPrompt))) {
        next.prompt_text = bundledSovitsPromptFor(defaultVoice);
      }
      return next;
    }
    if (isIndexTts) {
      const prevUrl = String(form?.url || "").trim().replace(/\/+$/, "");
      const prevWasIndexTtsPort = /:9881(?:\/tts)?$/i.test(prevUrl);
      const switchedFromSovits =
        prevModel !== "indextts" &&
        ((prevModel === "" && !prevWasIndexTtsPort) ||
          prevModel === "gpt-sovits" ||
          ALL_BUNDLED_SOVITS_PROMPTS.has(curPrompt));
      if (switchedFromSovits && BUNDLED_SOVITS_PROMPT_MAP.has(currentVoice)) {
        next.voice = defaultVoice;
      }
      if (ALL_BUNDLED_SOVITS_PROMPTS.has(curPrompt)) {
        next.prompt_text = "";
      }
    } else if (BUNDLED_SOVITS_PROMPT_MAP.has(currentVoice) && (!curPrompt || ALL_BUNDLED_SOVITS_PROMPTS.has(curPrompt))) {
      next.prompt_text = bundledSovitsPromptFor(currentVoice);
    }
    return next;
  }
  const isBundledSovitsOrDefault = currentVoice === "default" || BUNDLED_SOVITS_PROMPT_MAP.has(currentVoice);
  if (isDashscope(next)) {
    const effectiveModel = String(nextModel || "").trim() || DASHSCOPE_DEFAULTS.tts.model;
    const boundModel = inferDashscopeVoiceTargetModel(currentVoice);
    const presetMismatch =
      (ALL_DASHSCOPE_PRESET_IDS.has(currentVoice) || /_v3\.1$/i.test(currentVoice)) &&
      !options.some((opt) => opt.id === currentVoice);
    const cloneModelMismatch = Boolean(boundModel) && boundModel.toLowerCase() !== effectiveModel.toLowerCase();
    if (
      ALL_OPENAI_PRESET_IDS.has(currentVoice) ||
      ALL_DOUBAO_PRESET_IDS.has(currentVoice) ||
      isEdgeNeuralVoice(currentVoice) ||
      isBundledSovitsOrDefault ||
      currentVoice.includes(":") ||
      presetMismatch ||
      cloneModelMismatch
    ) {
      next.voice = defaultVoice;
    }
    return next;
  }
  if (isDoubao(next)) {
    const presetMismatch = ALL_DOUBAO_PRESET_IDS.has(currentVoice) && !options.some((opt) => opt.id === currentVoice);
    if (
      ALL_OPENAI_PRESET_IDS.has(currentVoice) ||
      ALL_DASHSCOPE_PRESET_IDS.has(currentVoice) ||
      isEdgeNeuralVoice(currentVoice) ||
      isBundledSovitsOrDefault ||
      /_v3\.1$/i.test(currentVoice) ||
      isLikelyDashscopeClonedVoice(currentVoice) ||
      currentVoice.includes(":") ||
      presetMismatch
    ) {
      next.voice = defaultVoice;
    }
    return next;
  }
  if (
    ALL_DOUBAO_PRESET_IDS.has(currentVoice) ||
    ALL_DASHSCOPE_PRESET_IDS.has(currentVoice) ||
    isEdgeNeuralVoice(currentVoice) ||
    isBundledSovitsOrDefault ||
    /_v3\.1$/i.test(currentVoice) ||
    isLikelyDashscopeClonedVoice(currentVoice)
  ) {
    next.voice = defaultVoice;
    return next;
  }
  if (currentVoice.includes(":")) {
    const suffix = currentVoice.slice(currentVoice.lastIndexOf(":") + 1);
    if (/cosyvoice|moss-ttsd/i.test(String(nextModel || ""))) {
      next.voice = `${String(nextModel).trim()}:${suffix || "anna"}`;
    } else {
      next.voice = defaultVoice;
    }
  }
  return next;
}

function urlOrigin(raw) {
  try {
    return new URL(cleanSchemeAndWhitespace(raw)).origin;
  } catch {
    return "";
  }
}

/**
 * 切换接口类型：豆包、千问百炼与微软 Edge 自动填入默认参数；切回 OpenAI 兼容时清理协议专属地址。
 * 切换后地址换了来源（协议 + 主机 + 端口）时清空手填未保存的密钥，与视觉、Jev 换供应商的规则一致，避免把一家的密钥发给另一家。
 */
export function switchKind(section, form, kind) {
  const next = switchKindFields(section, form, kind);
  if (next.api_key && urlOrigin(next.url) !== urlOrigin(form.url)) next.api_key = "";
  return next;
}

function switchKindFields(section, form, kind) {
  const next = { ...form };
  if (isGptSovits(form) && kind !== "gpt_sovits") {
    next.api_key = "";
    next.voice = "";
    delete next.prompt_text;
  }
  if (kind === "doubao" && DOUBAO_DEFAULTS[section]) {
    next.kind = "doubao";
    if (!/^wss:\/\//i.test(String(next.url || "").trim())) next.url = DOUBAO_DEFAULTS[section].url;
    if (!String(next.model || "").trim() || !isDoubao(form)) next.model = DOUBAO_DEFAULTS[section].model;
    return next;
  }
  if (kind === "dashscope" && section === "tts") {
    next.kind = "dashscope";
    const rawUrl = String(next.url || "").trim();
    next.url =
      isAlibabaPaygOrLoopbackUrl(rawUrl) && !chatOnlyGatewayName(rawUrl)
        ? dashscopeApiBaseUrl(rawUrl)
        : DASHSCOPE_DEFAULTS.tts.url;
    if (!String(next.model || "").trim() || !isDashscope(form)) {
      next.model = DASHSCOPE_DEFAULTS.tts.model;
    }
    return next;
  }
  if (kind === "edge" && section === "tts") {
    next.kind = "edge";
    next.url = "";
    next.api_key = "";
    next.model = EDGE_DEFAULTS.tts.model;
    delete next.prompt_text;
    return next;
  }
  if (kind === "gpt_sovits" && section === "tts") {
    next.kind = "gpt_sovits";
    if (!isGptSovits(form)) {
      let keepLanUrl = false;
      const rawUrl = cleanSchemeAndWhitespace(next.url);
      if (/^http:\/\//i.test(rawUrl)) {
        try {
          keepLanUrl = isPrivateOrLoopbackHost(new URL(rawUrl).hostname);
        } catch {
          keepLanUrl = false;
        }
      }
      next.url = keepLanUrl ? gptSovitsBaseUrl(rawUrl) : GPT_SOVITS_DEFAULTS.tts.url;
      next.api_key = "";
      next.model = GPT_SOVITS_DEFAULTS.tts.model;
      next.voice = "";
      next.prompt_text = "";
    } else if (!String(next.model || "").trim()) {
      next.model = GPT_SOVITS_DEFAULTS.tts.model;
    }
    return next;
  }
  delete next.kind;
  delete next.prompt_text;
  if (/^wss?:\/\//i.test(String(next.url || "").trim())) next.url = "";
  if (isGptSovits(form)) {
    next.url = "";
  }
  if (isDashscope(form)) {
    const rawUrl = cleanSchemeAndWhitespace(next.url);
    if (!rawUrl || rawUrl === DASHSCOPE_DEFAULTS.tts.url || isAlibabaHostUrl(rawUrl)) {
      next.url = "";
    } else if (/\/api\/v1(?:\/|$)/i.test(rawUrl)) {
      next.url = cleanUrlInput(rawUrl.replace(/\/api\/v1.*$/i, ""));
    }
  }
  if (isDoubao(form) || isDashscope(form) || isEdge(form) || isGptSovits(form)) next.model = "";
  return next;
}

export const ALIBABA_TOKEN_PLAN_MODELS = [
  "auto",
  "qwen4-max",
  "qwen4-max-preview",
  "qwen3.8-max",
  "qwen3.8-flash",
  "qwen3.7-max",
  "qwen3.7-plus",
  "qwen3.6-flash",
  "qwen3-8b",
  "qwen-flash-2025-07-28",
  "deepseek-v4.1-flash",
  "deepseek-v4.1-flash-1017",
  "deepseek-v4-pro",
  "deepseek-v4-pro-0813",
  "deepseek-v4-flash-0731",
  "glm-5.3",
  "glm-5.2",
];

export const QWEN_MAAS_PRESET_MODELS = [
  "qwen3.8-flash",
  "qwen3.8-max",
  "qwen3.7-plus",
  "qwen3.7-max",
  "qwen3.6-flash",
  "qwen3-8b",
  "qwen-flash-2025-07-28",
  "qwen4-max",
  "qwen3-max",
  "qwen-plus",
  "qwen-turbo",
  "qwen-max",
  "qwen3-coder-plus",
];

export const ARK_PRESET_MODELS = ["doubao-seed-2-0-mini-260215"];

export const ARK_PLAN_MODELS = [
  "ark-code-latest",
  "doubao-seed-evolving",
  "doubao-seed-2.1-pro",
  "doubao-seed-2.1-lite",
  "doubao-seed-2.0-mini",
  "doubao-seed-2-0-mini-260215",
  "minimax-m3",
  "glm-5.3",
  "glm-5.3-flash",
  "deepseek-v4.1-flash",
  "deepseek-v4.1-flash-economy",
  "deepseek-v4-flash",
  "deepseek-v4-pro",
  "kimi-k2.8-preview",
  "kimi-k3",
  "kimi-k3.1-pro",
];

/**
 * 小智官方服务端组件测速报告中的云端大模型“首个 token 时间”（单位：秒）。
 * 来源：https://github.com/xinnan-tech/xiaozhi-performance-research
 * 测试条件：广州联通，2026-08-07，超长角色提示词（非本机实测，仅供参考）。
 */
export const XIAOZHI_LLM_FIRST_TOKEN_SECONDS = Object.freeze({
  "qwen3-8b": 0.587,
  "qwen3.6-flash": 0.6,
  "qwen-flash-2025-07-28": 0.67,
  "doubao-seed-2-0-mini-260215": 0.7,
  "kimi-k2": 0.774,
  "deepseek-v4-flash": 0.901,
  "glm-4-flash": 1.112,
});

/**
 * 若当前选中的云端大模型名在 `XIAOZHI_LLM_FIRST_TOKEN_SECONDS` 测速表内，返回下拉框下方灰色参考小字；不在表内返回空串。
 */
export function llmBenchmarkHintFor(model) {
  const key = String(model || "").trim().toLowerCase();
  if (!key || !Object.hasOwn(XIAOZHI_LLM_FIRST_TOKEN_SECONDS, key)) return "";
  const seconds = XIAOZHI_LLM_FIRST_TOKEN_SECONDS[key];
  return `参考：小智测速报告首字约 ${seconds.toFixed(2)} 秒（广州联通 · 长提示词 · 非本机）`;
}

/**
 * 尚未填写密钥或服务端 `/models` 不可用时，为千问开放平台 / 百炼 / Token Plan / 火山方舟预先提供可选模型列表（对齐 `yetone/magpie` 内置目录与套餐列表）。
 */
export function presetModelOptionsFor(section, url) {
  if (section !== "llm") return [];
  const raw = cleanUrlInput(url);
  if (!raw || !/^https?:\/\//i.test(raw)) return [];
  try {
    const parsed = new URL(raw);
    const host = (parsed.hostname || "").toLowerCase();
    const path = (parsed.pathname || "").toLowerCase();
    if (host.startsWith("token-plan.") && isAlibabaCompatHost(host)) {
      return ALIBABA_TOKEN_PLAN_MODELS.map((id) => ({ id, hint: "Token Plan 套餐 · 大模型", sections: ["llm"] }));
    }
    if (isAlibabaCompatHost(host)) {
      return QWEN_MAAS_PRESET_MODELS.map((id) => ({ id, hint: "千问常用预设 · 大模型", sections: ["llm"] }));
    }
    if (host === "volces.com" || host.endsWith(".volces.com")) {
      if (path.includes("/api/coding") || path.includes("/api/plan")) {
        return ARK_PLAN_MODELS.map((id) => ({ id, hint: "方舟套餐 · 大模型", sections: ["llm"] }));
      }
      return ARK_PRESET_MODELS.map((id) => ({ id, hint: "火山方舟预设 · 大模型", sections: ["llm"] }));
    }
  } catch {
    return [];
  }
  return [];
}

/**
 * 检测千问开放平台 / 百炼 / Qwen Cloud 的按量地址与 `sk-sp-` 套餐密钥混填，返回提示文案与一键修正地址（纯内存判断，绝不拼接或回显密钥）。
 */
export function tokenPlanEndpointMismatch(url, apiKey) {
  const raw = cleanUrlInput(url);
  const key = String(apiKey || "").trim();
  if (!raw || !key || !/^https?:\/\//i.test(raw)) return null;
  try {
    const parsed = new URL(raw);
    const host = (parsed.hostname || "").toLowerCase();
    if (!isAlibabaCompatHost(host)) return null;
    const isPlanHost = host.startsWith("token-plan.");
    const isPlanKey = key.startsWith("sk-sp-");
    if (isPlanKey && !isPlanHost) {
      if (host === "qianwenaiapi.com" || host.endsWith(".qianwenaiapi.com")) {
        return {
          message: "检测到 sk-sp- 开头的千问套餐（Token Plan）密钥，按量地址无法鉴权。",
          suggestedUrl: "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
          actionLabel: "切换为千问套餐地址",
        };
      }
      if (host === "qwencloudapi.com" || host.endsWith(".qwencloudapi.com")) {
        return {
          message: "检测到 sk-sp- 开头的 Qwen Cloud 套餐密钥，需使用套餐专属地址。",
          suggestedUrl: "https://token-plan.maas.qwencloudapi.com/compatible-mode/v1",
          actionLabel: "切换为套餐专属地址",
        };
      }
      if (host === "dashscope-intl.aliyuncs.com") {
        return {
          message: "检测到 sk-sp- 开头的套餐密钥，国际站需使用套餐专属地址。",
          suggestedUrl: "https://token-plan.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1",
          actionLabel: "切换为国际站套餐地址",
        };
      }
      return {
        message: "检测到 sk-sp- 开头的百炼套餐（Token Plan）密钥，需使用套餐专属地址。",
        suggestedUrl: "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1",
        actionLabel: "切换为百炼套餐地址",
      };
    }
    if (!isPlanKey && isPlanHost) {
      if (host.endsWith(".qianwenaiapi.com")) {
        return {
          message: "当前为 Token Plan 套餐专属地址（需 sk-sp- 开头密钥）；按量付费密钥请用按量地址。",
          suggestedUrl: "https://maas.qianwenaiapi.com/compatible-mode/v1",
          actionLabel: "切换为千问按量地址",
        };
      }
      if (host.endsWith(".qwencloudapi.com")) {
        return {
          message: "当前为 Token Plan 套餐专属地址（需 sk-sp- 开头密钥）；按量付费密钥请用地域按量地址。",
          suggestedUrl: "https://ap-southeast-1.maas.qwencloudapi.com/compatible-mode/v1",
          actionLabel: "切换为按量地址",
        };
      }
      return {
        message: "当前为 Token Plan 套餐专属地址（需 sk-sp- 开头密钥）；百炼按量付费密钥请用按量地址。",
        suggestedUrl: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        actionLabel: "切换为百炼按量地址",
      };
    }
  } catch {
    return null;
  }
  return null;
}

/**
 * 识别仅提供大模型对话接口、不提供 OpenAI `/audio/transcriptions` 与 `/audio/speech` 语音端点的网关
 * （对齐 `yetone/magpie` `internal/provider/presets.go` 的 Chat-only 服务商与 Coding/Token Plan 专属端点）。
 */
export function chatOnlyGatewayName(url) {
  const raw = cleanUrlInput(url);
  if (!raw || !/^https?:\/\//i.test(raw)) return "";
  try {
    const parsed = new URL(raw);
    const host = (parsed.hostname || "").toLowerCase();
    const path = (parsed.pathname || "").toLowerCase();
    if (host === "cline.bot" || host.endsWith(".cline.bot")) return "Cline (api.cline.bot)";
    if (host === "openrouter.ai" || host.endsWith(".openrouter.ai")) return "OpenRouter";
    if (host === "api.typesafe.ai" || host === "typesafe.ai" || host.endsWith(".typesafe.ai")) return "TypeSafe";
    if (host === "api.deepseek.com" || host.endsWith(".deepseek.com")) return "DeepSeek 官方 API";
    if (host === "api.anthropic.com" || host.endsWith(".anthropic.com")) return "Anthropic";
    if (host === "opencode.ai" || host.endsWith(".opencode.ai")) return "OpenCode Zen/Go";
    if (host === "api.kilo.ai" || host.endsWith(".kilo.ai")) return "Kilo Gateway";
    if (host === "api.moonshot.cn" || host === "api.moonshot.ai" || host === "api.kimi.com" || host === "api.kimi.ai") {
      return "Kimi / Moonshot";
    }
    if (
      host.startsWith("token-plan") ||
      path.includes("/api/coding") ||
      path.includes("/api/plan") ||
      path.includes("/plan/v") ||
      path.includes("/tokenplan/") ||
      path.includes("/step_plan/")
    ) {
      return "该 Coding / Token Plan 专属端点";
    }
  } catch {
    return "";
  }
  return "";
}

export function chatOnlyAudioGatewayError(section, url) {
  if (!section || section === "llm") return "";
  const gateway = chatOnlyGatewayName(url);
  if (!gateway) return "";
  const label = SECTION_USAGE_LABEL[section] || section;
  const endpoint = section === "asr" ? "/audio/transcriptions" : "/audio/speech";
  return `${gateway} 仅提供大模型对话接口，不支持${label}（无 ${endpoint} 端点）；请在顶部下拉框切换为「本地${label}」，或填写支持语音的服务商（如硅基流动 SiliconFlow、OpenAI、豆包流式）`;
}

/** 检测语音合成误将千问 / 百炼地址留在 OpenAI 兼容模式（无 `/audio/speech` 端点），提示一键切到千问 / 百炼原生接口。 */
export function alibabaOpenaiTtsMismatch(section, form) {
  if (section !== "tts" || isDoubao(form) || isDashscope(form) || isEdge(form)) return null;
  const raw = cleanSchemeAndWhitespace(form?.url);
  if (!raw || !/^https?:\/\//i.test(raw)) return null;
  try {
    const parsed = new URL(raw);
    const host = (parsed.hostname || "").toLowerCase();
    if (!isAlibabaCompatHost(host) || host.startsWith("token-plan.")) return null;
    return {
      message: "千问 / 百炼的 compatible-mode 没有 /audio/speech 语音接口；切换接口类型即可启用流式合成与上传录音克隆音色。",
      actionLabel: "切换为千问 / 百炼接口",
    };
  } catch {
    return null;
  }
}

/** 与桌面端一致的最终地址规则：大模型写基础地址，语音识别 / 合成写完整接口地址；豆包 / 千问百炼 / 微软 Edge 留空用默认地址；仅对话网关在语音分区不拼凑虚假音频路径。 */
export function finalUrl(section, url, kind, model = "") {
  const cleaned = cleanSchemeAndWhitespace(url);
  if (kind === "doubao") return cleaned || DOUBAO_DEFAULTS[section]?.url || "";
  if (kind === "dashscope") return dashscopeTtsUrl(cleaned, model);
  if (kind === "edge") return cleaned || EDGE_DEFAULTS.tts.url;
  if (kind === "gpt_sovits") return gptSovitsTtsUrl(cleaned);
  if (!cleaned) return "";
  if (section === "llm") {
    const stripped = trimEndSlash(cleaned.replace(/\/chat\/completions$/, ""));
    return completeAlibabaBareRoot(stripped);
  }
  if (chatOnlyGatewayName(cleaned)) return "";
  const suffix = section === "asr" ? "/audio/transcriptions" : "/audio/speech";
  const stripped = cleaned.endsWith(suffix) ? trimEndSlash(cleaned.slice(0, -suffix.length)) : cleaned;
  const base = completeAlibabaBareRoot(stripped);
  return `${base}${suffix}`;
}

/** 从任意分区地址还原基础服务地址（去掉 `/chat/completions`、`/audio/transcriptions`、`/audio/speech`、`/models` 后再补齐裸根）。 */
export function baseServiceUrl(url) {
  const cleaned = cleanSchemeAndWhitespace(url);
  if (!cleaned) return "";
  const stripped = ["/chat/completions", "/audio/transcriptions", "/audio/speech", "/models"].reduce(
    (current, suffix) => (current.endsWith(suffix) ? trimEndSlash(current.slice(0, -suffix.length)) : current),
    cleaned,
  );
  return completeAlibabaBareRoot(stripped);
}

/** 与桌面端 `models_list_url` 一致：从任意分区填写的地址推导 `/models` 列表查询地址。 */
export function modelsListUrl(url) {
  const base = baseServiceUrl(url);
  return base ? `${base}/models` : "";
}

/** 顶部下拉框点击“+ 新增云端供应商…”时通知目标卡片切到新建供应商模式。 */
export const VOICE_START_NEW_PROFILE_EVENT = "moss:voice-new-profile";

export function startNewCloudProfile(section) {
  globalThis.dispatchEvent?.(new CustomEvent(VOICE_START_NEW_PROFILE_EVENT, { detail: { section } }));
}

export function generateProfileId(prefix = "p") {
  const cleanPrefix = String(prefix || "p").replace(/[^a-zA-Z0-9_-]/g, "").slice(0, 12) || "p";
  const stamp = Date.now().toString(36).slice(-5);
  const rand = Math.random().toString(36).slice(2, 6);
  return `${cleanPrefix}-${stamp}${rand}`;
}

/** 根据接口类型与服务地址提取简短厂商显示名（用于未填备注名时的下拉标签与卡片胶囊）。 */
export function inferVendorShortName(kind, url) {
  if (kind === "doubao") return "豆包流式";
  if (kind === "dashscope") return "千问百炼";
  if (kind === "edge") return "微软 Edge";
  if (kind === "gpt_sovits") return "自建克隆";
  const raw = cleanUrlInput(url);
  if (!raw) return "";
  try {
    const parsed = new URL(/^https?:\/\//i.test(raw) ? raw : `https://${raw}`);
    const host = (parsed.hostname || "").toLowerCase();
    const path = (parsed.pathname || "").toLowerCase();
    const port = parsed.port || "";
    if (host === "api.deepseek.com" || host.endsWith(".deepseek.com")) return "DeepSeek";
    if (host.startsWith("token-plan.") && isAlibabaCompatHost(host)) return "百炼套餐";
    if (isAlibabaCompatHost(host)) return "阿里百炼";
    if (host === "volces.com" || host.endsWith(".volces.com")) {
      return path.includes("/api/coding") || path.includes("/api/plan") ? "方舟套餐" : "火山方舟";
    }
    if (host === "openrouter.ai" || host.endsWith(".openrouter.ai")) return "OpenRouter";
    if (host === "api.typesafe.ai" || host === "typesafe.ai" || host.endsWith(".typesafe.ai")) return "TypeSafe";
    if (host === "api.moonshot.cn" || host === "api.moonshot.ai" || host === "api.kimi.com" || host === "api.kimi.ai") {
      return "Kimi";
    }
    if (host === "open.bigmodel.cn" || host.endsWith(".bigmodel.cn") || host === "z.ai" || host.endsWith(".z.ai")) {
      return "智谱 GLM";
    }
    if (host === "siliconflow.cn" || host.endsWith(".siliconflow.cn") || host === "siliconflow.com" || host.endsWith(".siliconflow.com")) {
      return "硅基流动";
    }
    if (host === "api.groq.com" || host.endsWith(".groq.com")) return "Groq";
    if (host === "api.openai.com") return "OpenAI";
    if (host === "cline.bot" || host.endsWith(".cline.bot")) return "Cline";
    if (isLoopbackHost(host)) {
      if (port === "11434") return "Ollama";
      if (port === "1234") return "LM Studio";
      return "本机服务";
    }
    return host.replace(/^api\./, "");
  } catch {
    return "";
  }
}

/** 生成单条云端供应商的展示名：优先用户自定义备注名，未填时按「厂商 · 模型/音色」自动拼装。 */
export function formatCloudProfileLabel(profile, _section = "llm") {
  const custom = String(profile?.name || "").trim();
  const detail = profile?.kind === "edge" ? String(profile?.voice || "免费朗读").trim() : String(profile?.model || "").trim();
  if (custom) {
    return detail && !custom.includes(detail) ? `${custom} · ${detail}` : custom;
  }
  const vendor = inferVendorShortName(profile?.kind, profile?.url);
  if (vendor && detail && vendor !== detail) return `${vendor} · ${detail}`;
  return detail || vendor || "云端服务";
}

/** 归一化某分区的已存供应商列表（兼容仅含顶层字段的旧状态与单元测试桩）。 */
export function sectionProfiles(entry) {
  if (Array.isArray(entry?.profiles)) return entry.profiles;
  if (!entry?.configured) return [];
  return [
    {
      id: entry.active_id || "default",
      name: entry.name || "",
      kind: entry.kind || "openai",
      url: entry.url || "",
      model: entry.model || "",
      voice: entry.voice || "",
      prompt_text: entry.prompt_text || "",
      speed: entry.speed ?? 1,
      key_set: Boolean(entry.key_set),
    },
  ];
}

/** 对齐 Magpie / Cherry Studio 的常用云端厂商一键预设（覆盖全部 5 个带云端的模块）。 */
export const CLOUD_VENDOR_PRESETS = Object.freeze({
  llm: [
    { id: "deepseek", label: "DeepSeek", name: "DeepSeek", url: "https://api.deepseek.com/v1", model: "deepseek-chat" },
    { id: "bailian", label: "阿里云百炼", name: "阿里云百炼", url: "https://dashscope.aliyuncs.com/compatible-mode/v1", model: "qwen3.6-flash" },
    { id: "bailian-plan", label: "百炼套餐", name: "百炼套餐", url: "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1", model: "qwen3.6-flash" },
    { id: "ark", label: "火山方舟", name: "火山方舟", url: "https://ark.cn-beijing.volces.com/api/v3", model: "doubao-seed-2-0-mini-260215" },
    { id: "openrouter", label: "OpenRouter", name: "OpenRouter", url: "https://openrouter.ai/api/v1", model: "openai/gpt-4o-mini" },
    { id: "kimi", label: "Kimi", name: "Kimi", url: "https://api.moonshot.cn/v1", model: "kimi-k2-0905-preview" },
    { id: "zhipu", label: "智谱 GLM", name: "智谱 GLM", url: "https://open.bigmodel.cn/api/paas/v4", model: "glm-4-flash" },
    { id: "siliconflow", label: "硅基流动", name: "硅基流动", url: "https://api.siliconflow.cn/v1", model: "Qwen/Qwen3-8B" },
    { id: "ollama", label: "Ollama 本机", name: "Ollama 本机", url: "http://127.0.0.1:11434/v1", model: "" },
    { id: "custom", label: "自定义", name: "", url: "", model: "" },
  ],
  asr: [
    { id: "doubao-asr", label: "豆包流式", name: "豆包流式", kind: "doubao", url: DOUBAO_DEFAULTS.asr.url, model: DOUBAO_DEFAULTS.asr.model },
    { id: "siliconflow-asr", label: "硅基流动", name: "硅基流动", url: "https://api.siliconflow.cn/v1", model: "FunAudioLLM/SenseVoiceSmall" },
    { id: "groq-asr", label: "Groq Whisper", name: "Groq", url: "https://api.groq.com/openai/v1", model: "whisper-large-v3-turbo" },
    { id: "openai-asr", label: "OpenAI", name: "OpenAI", url: "https://api.openai.com/v1", model: "gpt-4o-mini-transcribe" },
    { id: "custom", label: "自定义", name: "", url: "", model: "" },
  ],
  tts: [
    { id: "doubao-tts", label: "豆包流式", name: "豆包流式", kind: "doubao", url: DOUBAO_DEFAULTS.tts.url, model: DOUBAO_DEFAULTS.tts.model, voice: "zh_female_vv_uranus_bigtts" },
    { id: "dashscope-tts", label: "千问 / 百炼（支持克隆）", name: "千问百炼", kind: "dashscope", url: DASHSCOPE_DEFAULTS.tts.url, model: DASHSCOPE_DEFAULTS.tts.model, voice: "longanhuan_v3.1" },
    {
      id: "gpt-sovits-tts",
      label: "GPT-SoVITS（自建流式）",
      name: "GPT-SoVITS",
      kind: "gpt_sovits",
      url: "http://127.0.0.1:9880",
      model: "gpt-sovits",
      voice: GPT_SOVITS_BUNDLED_VOICES[0].id,
      prompt_text: GPT_SOVITS_BUNDLED_VOICES[0].promptText,
    },
    { id: "indextts-tts", label: "IndexTTS（自建流式）", name: "IndexTTS", kind: "gpt_sovits", url: "http://127.0.0.1:9881", model: "indextts", voice: "default" },
    { id: "edge-tts", label: "微软 Edge（免密钥）", name: "微软 Edge", kind: "edge", url: "", model: EDGE_DEFAULTS.tts.model, voice: EDGE_DEFAULTS.tts.voice },
    { id: "siliconflow-tts", label: "硅基流动", name: "硅基流动", url: "https://api.siliconflow.cn/v1", model: "FunAudioLLM/CosyVoice2-0.5B", voice: "FunAudioLLM/CosyVoice2-0.5B:anna" },
    { id: "openai-tts", label: "OpenAI", name: "OpenAI", url: "https://api.openai.com/v1", model: "gpt-4o-mini-tts", voice: "alloy" },
    { id: "custom", label: "自定义", name: "", url: "", model: "", voice: "" },
  ],
  vision: [
    { id: "bailian-vl", label: "阿里云百炼", name: "百炼视觉", url: "https://dashscope.aliyuncs.com/compatible-mode/v1", model: "qwen3-vl-plus" },
    { id: "ark-vl", label: "火山方舟", name: "方舟视觉", url: "https://ark.cn-beijing.volces.com/api/v3", model: "doubao-seed-2-0-mini-260215" },
    { id: "zhipu-vl", label: "智谱 GLM", name: "智谱视觉", url: "https://open.bigmodel.cn/api/paas/v4", model: "glm-4v-flash" },
    { id: "openrouter-vl", label: "OpenRouter", name: "OpenRouter 视觉", url: "https://openrouter.ai/api/v1", model: "google/gemini-2.5-flash" },
    { id: "siliconflow-vl", label: "硅基流动", name: "硅基视觉", url: "https://api.siliconflow.cn/v1", model: "Qwen/Qwen2.5-VL-72B-Instruct" },
    { id: "custom", label: "自定义", name: "", url: "", model: "" },
  ],
  jev: [
    { id: "openrouter-114", label: "OpenRouter · 1.14（推荐）", name: "OpenRouter 1.14", url: "https://openrouter.ai/api/alpha/decisions", model: "typesafe/jev-1.14" },
    { id: "openrouter-113", label: "OpenRouter · 1.13", name: "OpenRouter 1.13", url: "https://openrouter.ai/api/alpha/decisions", model: "typesafe/jev-1.13" },
    { id: "typesafe-latest", label: "TypeSafe 官方直连 · jev-latest", name: "TypeSafe Jev", url: "https://api.typesafe.ai/v1/systemone", model: "jev-latest" },
    { id: "custom", label: "自定义中转", name: "", url: "", model: "typesafe/jev-1.14" },
  ],
});

/**
 * 查找其他分区或本分区其他已存供应商的同源地址与密钥信息：
 * - `sameOrigin`: 当前填写的 `formUrl` 与任意已保存密钥条目同源，密钥留空可直接复用；
 * - `reusable`: 当前分区可一键填入的已配置服务商地址与本机密钥来源（优先大模型 `llm`；仅支持大模型的网关不会提供给语音识别/合成）。
 */
export function findPeerCloudSource(section, status, formUrl = "", formKind = "openai", editingProfileId = "") {
  if (formKind === "edge" || formKind === "gpt_sovits") return { sameOrigin: null, reusable: null };
  const models = status?.models || {};
  const collectPeers = () => {
    const out = [];
    for (const item of SECTIONS) {
      const entry = models[item.key];
      const list = sectionProfiles(entry);
      for (const prof of list) {
        if (item.key === section && (!editingProfileId || prof.id === editingProfileId)) continue;
        out.push({ sectionItem: item, peer: prof });
      }
    }
    return out;
  };
  const candidates = collectPeers();
  if (formKind === "dashscope") {
    if (section !== "tts") return { sameOrigin: null, reusable: null };
    const targetUrl = dashscopeTtsUrl(formUrl);
    let sameOrigin = null;
    let reusable = null;
    for (const { sectionItem, peer } of candidates) {
      if (peer.kind === "doubao" || peer.kind === "edge" || peer.kind === "gpt_sovits") continue;
      if (chatOnlyGatewayName(peer.url)) continue;
      const peerApiBase = dashscopeApiBaseUrl(peer.url);
      const info = {
        section: sectionItem.key,
        label: sectionItem.key === section ? formatCloudProfileLabel(peer, section) : sectionItem.label,
        baseUrl: peerApiBase,
        keySet: Boolean(peer.key_set),
      };
      if (sameCloudOriginKey(targetUrl, peer.url) && peer.key_set && !sameOrigin) {
        sameOrigin = info;
      }
      const peerEligibleForDashscope = peer.kind === "dashscope" || isAlibabaPaygOrLoopbackUrl(peer.url);
      if (!reusable && sectionItem.key !== section && peerEligibleForDashscope && !sameCloudOriginKey(targetUrl, peer.url)) {
        reusable = info;
      }
    }
    return { sameOrigin, reusable };
  }
  const currentListUrl = modelsListUrl(formUrl);
  let sameOrigin = null;
  let reusable = null;
  for (const { sectionItem, peer } of candidates) {
    if (peer.kind === "doubao" || peer.kind === "edge" || peer.kind === "gpt_sovits") continue;
    if (section !== "llm" && (chatOnlyGatewayName(peer.url) || peer.kind === "dashscope" || isAlibabaHostUrl(peer.url))) {
      continue;
    }
    const peerUrl = String(peer.url || "");
    const peerBase = peer.kind === "dashscope" ? completeAlibabaBareRoot(peerUrl.replace(/\/api\/v1.*$/i, "")) : baseServiceUrl(peerUrl);
    const peerListUrl = modelsListUrl(peerBase);
    if (!peerBase || !peerListUrl) continue;
    const info = {
      section: sectionItem.key,
      label: sectionItem.key === section ? formatCloudProfileLabel(peer, section) : sectionItem.label,
      baseUrl: peerBase,
      keySet: Boolean(peer.key_set),
    };
    const isSame =
      peer.kind === "dashscope"
        ? section === "llm" && Boolean(currentListUrl) && sameCloudOriginKey(currentListUrl, peerUrl)
        : Boolean(currentListUrl) && peerListUrl === currentListUrl;
    if (isSame && peer.key_set && !sameOrigin) {
      sameOrigin = info;
    }
    if (!reusable && sectionItem.key !== section && (!currentListUrl || !isSame)) {
      reusable = info;
    }
  }
  return { sameOrigin, reusable };
}

/** 读取模型列表前的地址检查（不要求提前填写模型名与音色）。 */
export function modelsListError(form, section = "") {
  if (isDoubao(form) || isDashscope(form) || isEdge(form) || isGptSovits(form)) return "";
  const url = cleanUrlInput(form?.url);
  if (!url) return "请先填写地址";
  if (!/^https?:\/\//i.test(url)) return "地址必须以 http:// 或 https:// 开头";
  if (/[<>\s]/.test(url)) return "地址包含空白或占位符";
  const gatewayErr = chatOnlyAudioGatewayError(section, url);
  if (gatewayErr) return gatewayErr;
  return "";
}

/** 是否满足自动读取模型列表的条件：OpenAI 兼容、地址有效，且已有密钥（含同源已存密钥或本机回环服务）。 */
export function canAutoFetchModels(form, entry, status = null, section = "") {
  if (isDoubao(form) || isDashscope(form) || isEdge(form) || isGptSovits(form) || modelsListError(form, section)) return false;
  const cleanedUrl = cleanUrlInput(form?.url);
  if (String(form?.api_key || "").trim() || ownKeyReusable(entry, form, section)) return true;
  if (status && section && findPeerCloudSource(section, status, cleanedUrl, form?.kind || "openai", form?.profile_id || "").sameOrigin) {
    return true;
  }
  return /^https?:\/\/(?:127\.0\.0\.1|localhost|\[::1\])(?::\d+)?(?:\/|$)/i.test(cleanedUrl);
}
/** 当前表单对应的模型列表缓存键（地址、条目或密钥变动后重新读取，防止同服务商多账号串列表）。 */
export function modelsListKey(form, entry, peerKeySet = false, section = "") {
  const pid = String(form?.profile_id || "").trim();
  if (isDoubao(form)) return `doubao:${pid}:${cleanSchemeAndWhitespace(form?.url)}`;
  if (isDashscope(form)) return `dashscope:${pid}:${dashscopeApiBaseUrl(form?.url)}`;
  if (isEdge(form)) return "edge:tts";
  if (isGptSovits(form)) return `gpt_sovits:${pid}:${gptSovitsTtsUrl(form?.url)}`;
  return JSON.stringify([
    pid,
    modelsListUrl(form?.url),
    String(form?.api_key || "").trim(),
    Boolean(ownKeyReusable(entry, form, section) || peerKeySet),
  ]);
}
/** 千问 / 百炼账号已克隆音色列表缓存键（随条目 ID、规范化地址、输入密钥、本机可用密钥标志与目标模型联动刷新，防止跨账号/模型串台）。 */
export function dashscopeClonedVoicesKey(form, entry, peerKeySet = false) {
  if (!isDashscope(form)) return "";
  return JSON.stringify([
    String(form?.profile_id || "").trim(),
    dashscopeApiBaseUrl(form?.url),
    String(form?.api_key || "").trim(),
    Boolean(ownKeyReusable(entry, form, "tts") || peerKeySet),
    String(form?.model || "").trim() || DASHSCOPE_DEFAULTS.tts.model,
  ]);
}
const SECTION_USAGE_LABEL = { llm: "大模型", asr: "语音识别", tts: "语音合成" };
const OMNI_ALL_RE = /(?:qwen[\d.]*-omni|gpt-4o(?:-[a-z0-9]+)*-audio|gemini-[\d.]+-[a-z0-9-]*live|glm-4-voice|step-1o|minimax-omni)/i;
const OMNI_LLM_ASR_RE = /(?:qwen2-audio|qwen-audio-(?:turbo|chat)|ultravox|voxtral|salmonn|kimi-audio)/i;
const NON_OPENAI_COMPAT_ASR_RE = /(?:^|\/)(?:fun-?asr|paraformer)(?:$|[-_.\d])/i;
const DASHSCOPE_NATIVE_ONLY_TTS_RE =
  /(?:(?:^|\/)qwen[\w.-]*-tts(?:$|[-_.\d])|(?:^|(?:alibaba|aliyun|dashscope|tongyi)\/)cosyvoice(?:$|[-_.\d]))/i;
const ASR_MODEL_RE =
  /(?:whisper|sensevoice|sense-voice|teleasr|telespeech|fireredasr|zipformer|transcribe|speech-to-text|audio-to-text|canary-|dolphin-asr|wenet|conformer|(?:^|[/_-])(?:x-asr|asr|stt)(?:$|[/_-]|\d)|volc\.(?:bigasr|seedasr))/i;
const TTS_MODEL_RE =
  /(?:cosyvoice|fish-speech|fishaudio|indextts|index-tts|kokoro|matcha|f5-tts|spark-tts|chattts|melotts|vits|text-to-speech|text2speech|audio-speech|voice-clone|bark|seed-tts|volc\.service_type|(?:^|[/_-])tts(?:$|[/_-]|\d)|(?:^|[/_-])speech-(?:01|02|hd|turbo))/i;
const NON_CHAT_VOICE_RE =
  /(?:embed|bge-(?:large|base|small|m3|reranker)|rerank|bce-reranker|moderation|dall-e|flux[.\-_/]|stable-diffusion|sdxl|kolors|qwen-image|z-image|wanx|wan\d\.\d|happyhorse|cogview|cogvideo|seedream|imagen|hidream|sora|kling|vidu|hunyuanvideo|ltx-video|mochi-1|decision-model|gemini-decision|typesafe\/jev-(?!router)|^jev-(?:latest|\d)|(?:^|[/_.-])(?:realtime|filetrans)(?:$|[/_.-]|\d))/i;

function isDashscopeOnlyTtsModel(id, url = "") {
  if (DASHSCOPE_NATIVE_ONLY_TTS_RE.test(id)) return true;
  return Boolean(url && isAlibabaHostUrl(url) && /cosyvoice/i.test(id));
}

/**
 * 识别模型 ID 可用于哪些分区（`["llm" | "asr" | "tts"]`）：
 * - 全能/多模态语音模型（如 `Qwen2.5-Omni`、`gpt-4o-audio`、`Qwen2-Audio`）会同时返回 2 个或 3 个分区，在各对应分区均会显示；
 * - 向量、重排、生图（含 `z-image`）、生视频、纯 WebSocket `*-realtime*`、异步长音频 `*-filetrans*` 及百炼专有 `fun-asr*`/`paraformer*` 返回 `[]`，不混入默认推荐；
 * - 显式传入 `{ kind: "openai" }`（非 `dashscope` 模式）时，不把 `qwen*-tts*` / 百炼 `cosyvoice*` 推荐给 `/audio/speech`。
 */
export function classifyModelSections(modelId, options = {}) {
  const id = String(modelId || "").trim();
  if (!id || NON_CHAT_VOICE_RE.test(id) || NON_OPENAI_COMPAT_ASR_RE.test(id)) return [];
  if (OMNI_ALL_RE.test(id)) return ["llm", "asr", "tts"];
  if (OMNI_LLM_ASR_RE.test(id)) return ["llm", "asr"];
  if (/step-audio/i.test(id) && !/step-audio-(?:tts|asr)/i.test(id)) return ["asr", "tts"];
  const isOpenaiOnly = options?.kind === "openai";
  const isAsr = ASR_MODEL_RE.test(id);
  const isTts =
    !/sensevoice|sense-voice/i.test(id)
    && TTS_MODEL_RE.test(id)
    && !(isOpenaiOnly && isDashscopeOnlyTtsModel(id, options?.url));
  if (isAsr || isTts) {
    const out = [];
    if (/(?:chat|instruct)/i.test(id)) out.push("llm");
    if (isAsr) out.push("asr");
    if (isTts) out.push("tts");
    return out;
  }
  if (isOpenaiOnly && isDashscopeOnlyTtsModel(id, options?.url)) return [];
  return ["llm"];
}

export function modelUsageLabel(sections) {
  const list = Array.isArray(sections) ? sections.filter((s) => SECTION_USAGE_LABEL[s]) : [];
  if (list.length === 0) return "其他用途";
  return list.map((s) => SECTION_USAGE_LABEL[s]).join(" · ");
}

/** 下拉模型列表过滤：融合服务端 `modelSections` 元数据与模型名规则，支持按分区用途（`section` + `onlyMatched`）自动筛选及多词查询。 */
export function filterModelOptions(
  options,
  query,
  filtering = false,
  { section = "", onlyMatched = false, modelSections = null, kind = "", url = "" } = {},
) {
  const isNonDashscope = kind !== "dashscope";
  const normalized = (Array.isArray(options) ? options : [])
    .map((item) => {
      if (typeof item === "string") {
        const id = item.trim();
        const blockedForVoice = NON_CHAT_VOICE_RE.test(id) || NON_OPENAI_COMPAT_ASR_RE.test(id);
        const byName = classifyModelSections(id, { kind: isNonDashscope ? "openai" : kind, url });
        const byMeta = modelSections && Array.isArray(modelSections[id]) ? modelSections[id] : null;
        let sections =
          byMeta !== null
            ? blockedForVoice || byMeta.length === 0
              ? []
              : [...new Set([...byMeta, ...byName.filter((s) => s !== "llm")])]
            : byName;
        if (isNonDashscope && isDashscopeOnlyTtsModel(id, url)) {
          sections = sections.filter((s) => s !== "tts");
        }
        const usageHint = modelUsageLabel(sections);
        const hint = id.startsWith("cline-pass/")
          ? "ClinePass 订阅"
          : id.startsWith("cline-free/") || id === "stealth/space-bunny-alpha"
            ? "Cline 免费"
            : "";
        const displayHint = [hint, usageHint].filter(Boolean).join(" · ");
        return { id, hint, sections, usageHint, displayHint };
      }
      const id = String(item?.id || "").trim();
      const hint = String(item?.hint || "").trim();
      const sections = Array.isArray(item?.sections) ? item.sections : section ? [section] : classifyModelSections(id);
      const usageHint = item?.usageHint || modelUsageLabel(sections);
      const displayHint = hint || usageHint;
      return { id, hint, sections, usageHint, displayHint };
    })
    .filter((item) => item.id);
  const matched =
    onlyMatched && section
      ? normalized.filter((item) => item.sections.includes(section))
      : normalized;
  const anyClassified = normalized.some((item) => item.sections.length > 0);
  const pool = onlyMatched && section && anyClassified ? matched : normalized;
  if (!filtering) return pool;
  const tokens = String(query || "").trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (tokens.length === 0) return pool;
  return pool.filter((item) => {
    const haystack = `${item.id} ${item.hint} ${item.usageHint}`.toLowerCase();
    return tokens.every((token) => haystack.includes(token));
  });
}

export function emptyForm(section) {
  return section === "tts"
    ? { url: "", api_key: "", model: "", voice: "", speed: "1" }
    : { url: "", api_key: "", model: "" };
}

export function isSectionBlank(form) {
  const value = form || {};
  const hasVoiceForPreset =
    (isDoubao(value) || isDashscope(value) || isEdge(value) || isGptSovits(value)) &&
    Boolean(String(value.voice || "").trim());
  return (
    !String(value.url || "").trim() &&
    !String(value.model || "").trim() &&
    !String(value.api_key || "").trim() &&
    !String(value.prompt_text || "").trim() &&
    !hasVoiceForPreset
  );
}

/** 提交给桌面端的分区内容（自动清理多行粘贴带入的空白，语速转为数字；带 `profile_id` / `name` 时一并附带）。 */
export function sectionPayload(section, form) {
  const value = form || {};
  const payload = {
    url: isDashscope(value)
      ? dashscopeApiBaseUrl(value.url)
      : isGptSovits(value)
        ? gptSovitsBaseUrl(value.url)
        : cleanUrlInput(value.url),
    api_key: isEdge(value) ? "" : String(value.api_key || "").trim(),
    model: isEdge(value)
      ? String(value.model || "").trim() || EDGE_DEFAULTS.tts.model
      : isGptSovits(value)
        ? String(value.model || "").trim() || GPT_SOVITS_DEFAULTS.tts.model
        : String(value.model || "").trim(),
  };
  if (typeof value.profile_id === "string" && value.profile_id.trim()) {
    payload.profile_id = value.profile_id.trim();
  }
  if (typeof value.active_profile === "string" && value.active_profile.trim()) {
    payload.active_profile = value.active_profile.trim();
  }
  if (typeof value.name === "string" && (value.name.trim() || value.profile_id)) {
    payload.name = value.name.trim();
  }
  if (isDoubao(value)) payload.kind = "doubao";
  else if (isDashscope(value)) payload.kind = "dashscope";
  else if (isEdge(value)) payload.kind = "edge";
  else if (isGptSovits(value)) payload.kind = "gpt_sovits";
  if (section === "tts") {
    payload.voice = String(value.voice || "").trim();
    if (isGptSovits(value)) {
      const promptText = String(value.prompt_text || "").trim();
      const isIdx = String(payload.model || "").trim().toLowerCase() === "indextts";
      if (promptText && !(isIdx && ALL_BUNDLED_SOVITS_PROMPTS.has(promptText))) {
        payload.prompt_text = promptText;
      }
    }
    const speed = Number(value.speed);
    payload.speed = Number.isFinite(speed) ? speed : 1;
  }
  return payload;
}

/**
 * 表单指纹：判断“要保存的内容就是测试通过的内容”。只在页面内存中使用，不写入任何存储。
 * 与桌面端的规则一致（地址按最终值比较）。
 */
export function sectionFingerprint(section, form) {
  const payload = sectionPayload(section, form);
  const kind = payload.kind || "openai";
  const base = [section, kind, finalUrl(section, payload.url, payload.kind, payload.model), payload.api_key, payload.model, payload.voice || "", payload.speed ?? 1];
  if (kind === "gpt_sovits") base.push(payload.prompt_text || "");
  return JSON.stringify(base);
}

/** 前端先做的必填检查；返回错误文字或空串。 */
export function sectionInputError(section, form) {
  const payload = sectionPayload(section, form);
  if (payload.kind === "doubao") {
    if (section === "llm") return "大模型只支持 OpenAI 兼容接口";
    if (payload.url && !/^wss:\/\//i.test(payload.url)) return "豆包地址必须以 wss:// 开头";
    if (/[<>\s]/.test(payload.url)) return "地址包含空白或占位符";
    if (section === "tts") {
      if (!payload.voice) return "请填写豆包音色";
      if (!(payload.speed >= 0.5 && payload.speed <= 2)) return "豆包语速须在 0.5 ~ 2.0 之间";
    }
    return "";
  }
  if (payload.kind === "dashscope") {
    if (section !== "tts") return "千问 / 百炼原生语音接口仅用于语音合成";
    if (payload.url && !/^https?:\/\//i.test(payload.url)) return "地址必须以 https:// 开头";
    if (/[<>\s]/.test(payload.url)) return "地址包含空白或占位符";
    try {
      const parsed = new URL(payload.url || DASHSCOPE_DEFAULTS.tts.url);
      if (parsed.username || parsed.password) return "地址不能包含账号或密码";
      if (parsed.search || parsed.hash) return "地址不能包含查询参数（?）或片段（#），密钥请填在下方 API Key 栏";
      if (parsed.protocol === "http:" && !isLoopbackHost(parsed.hostname)) {
        return "千问 / 百炼云端地址必须以 https:// 开头（仅本机 127.0.0.1 / localhost 测试允许 http://）";
      }
    } catch {
      return "地址格式无效";
    }
    if (payload.api_key.startsWith("sk-sp-") || chatOnlyGatewayName(payload.url)) {
      return "Token Plan 套餐端点与 sk-sp- 密钥仅支持大模型对话；语音合成与声音克隆请填按量付费地址与 sk- 密钥";
    }
    if (!payload.voice) return "请选择系统音色，或在“高级”里点“上传录音克隆音色”生成专属音色";
    const effectiveModel = payload.model || DASHSCOPE_DEFAULTS.tts.model;
    const boundModel = inferDashscopeVoiceTargetModel(payload.voice);
    if (boundModel && boundModel.toLowerCase() !== effectiveModel.toLowerCase()) {
      return `克隆音色绑定模型 ${boundModel}，不能与当前模型 ${effectiveModel} 混用；请切换模型或重新选择音色`;
    }
    if (/_v3\.1$/i.test(payload.voice) && !/^qwen-audio-3\.1-tts/i.test(effectiveModel)) {
      return "_v3.1 系统音色仅适用于 qwen-audio-3.1-tts 系列模型，请上传录音克隆专属音色或填写对应音色 ID";
    }
    if (!(payload.speed >= 0.5 && payload.speed <= 2)) return "千问 / 百炼语速须在 0.5 ~ 2.0 之间";
    return "";
  }
  if (payload.kind === "edge") {
    if (section !== "tts") return "微软 Edge 免费接口仅用于语音合成";
    if (!payload.voice) return "请选择微软 Edge 音色";
    if (!/^[A-Za-z0-9_-]{1,64}$/.test(payload.voice)) return "微软 Edge 音色名称格式不正确";
    if (!(payload.speed >= 0.5 && payload.speed <= 2)) return "微软 Edge 语速须在 0.5 ~ 2.0 之间";
    return "";
  }
  if (payload.kind === "gpt_sovits") {
    if (section !== "tts") return "自建克隆流式接口仅用于语音合成";
    const target = gptSovitsTtsUrl(payload.url);
    if (!/^https?:\/\//i.test(target)) return "地址必须以 http:// 或 https:// 开头";
    if (/[<>\s]/.test(target)) return "地址包含空白或占位符";
    try {
      const parsed = new URL(target);
      if (parsed.username || parsed.password) return "地址不能包含账号或密码";
      if (parsed.search || parsed.hash) return "地址不能包含查询参数（?）或片段（#）";
      if (parsed.protocol === "http:" && !isPrivateOrLoopbackHost(parsed.hostname)) {
        return "自建克隆公网地址必须以 https:// 开头（仅本机或局域网地址允许 http://）";
      }
    } catch {
      return "地址格式无效";
    }
    const isIndexTts = String(payload.model || "").trim().toLowerCase() === "indextts";
    if (!payload.voice) {
      return isIndexTts
        ? "IndexTTS 需参考音频：启动服务挂上 --ref-audio（可用官方 examples 示例 .wav）时填 default 即可，否则填服务端 .wav 路径"
        : "GPT-SoVITS 需填服务端参考 .wav 路径（可直接填角色包自带的参考 .wav 及下方原话）";
    }
    if (!isIndexTts && payload.voice.toLowerCase() === "default") {
      return "GPT-SoVITS 不支持填 default，请填写服务端上的真实参考 .wav 路径（可直接用角色包自带音频与原话）";
    }
    if (payload.voice.length > 512) return "参考音频路径过长";
    if ((payload.prompt_text || "").length > 500) return "参考音频原话不能超过 500 字";
    if (!(payload.speed >= 0.5 && payload.speed <= 2)) return "自建克隆语速须在 0.5 ~ 2.0 之间";
    return "";
  }
  if (!payload.url) return "请填写地址";
  if (!/^https?:\/\//i.test(payload.url)) return "地址必须以 http:// 或 https:// 开头";
  if (/[<>\s]/.test(payload.url)) return "地址包含空白或占位符";
  const gatewayErr = chatOnlyAudioGatewayError(section, payload.url);
  if (gatewayErr) return gatewayErr;
  if (!payload.model) return "请填写模型名";
  if (section === "tts") {
    if (!payload.voice) return "请填写音色";
    if (!(payload.speed >= 0.25 && payload.speed <= 4)) return "语速须在 0.25 ~ 4.0 之间";
  }
  return "";
}

/**
 * 模型分区的“保存”是否可点：
 * - 免密微软 Edge 与自建流式克隆（IndexTTS / GPT-SoVITS）只要必填项合法即可直接保存（支持服务端未开机时预先落盘）；
 * - 其余需鉴权的云端接口要求最近一次测试成功且测试后无改动（或已存密钥且仅改备注名 `name`）。
 */
export function canSaveSection(section, form, test, baseline = null, savedProfile = null) {
  if (isSectionBlank(form) || sectionInputError(section, form)) return false;
  if (section === "tts" && (isEdge(form) || isGptSovits(form))) return true;
  if (test && test.ok && test.fingerprint === sectionFingerprint(section, form)) return true;
  if (
    baseline &&
    savedProfile &&
    savedProfile.key_set &&
    String(form?.name || "").trim() !== String(baseline?.name || "").trim() &&
    sectionFingerprint(section, form) === sectionFingerprint(section, baseline)
  ) {
    return true;
  }
  return false;
}

/** 用已保存的内置模型设置（不含密钥）预填表单；传入 `targetProfileId` 时从对应已存条目构造草稿。 */
export function builtinModelForm(section, entry, targetProfileId = "") {
  const form = emptyForm(section);
  if (targetProfileId) {
    const list = sectionProfiles(entry);
    const chosen = list.find((p) => p.id === targetProfileId);
    if (!chosen) {
      form.profile_id = targetProfileId;
      form.name = "";
      return form;
    }
    form.profile_id = chosen.id;
    form.name = chosen.name || "";
    if (chosen.kind === "edge") {
      form.kind = "edge";
      form.url = chosen.url && chosen.url !== EDGE_DEFAULTS.tts.url ? chosen.url : "";
      form.model = chosen.model || EDGE_DEFAULTS.tts.model;
    } else if (chosen.kind === "gpt_sovits") {
      form.kind = "gpt_sovits";
      form.url = gptSovitsBaseUrl(chosen.url || "");
      form.model = chosen.model || GPT_SOVITS_DEFAULTS.tts.model;
    } else {
      form.url = chosen.kind === "dashscope" ? dashscopeApiBaseUrl(chosen.url || "") : chosen.url || "";
      form.model = chosen.model || "";
      if (chosen.kind === "doubao") form.kind = "doubao";
      else if (chosen.kind === "dashscope") form.kind = "dashscope";
    }
    if (section === "tts") {
      form.voice = chosen.voice || "";
      if (chosen.kind === "gpt_sovits") {
        form.prompt_text = chosen.prompt_text || "";
      }
      form.speed = String(chosen.speed ?? 1);
    }
    return form;
  }
  if (!entry?.configured) return form;
  if (entry.kind === "edge") {
    form.kind = "edge";
    form.url = entry.url && entry.url !== EDGE_DEFAULTS.tts.url ? entry.url : "";
    form.model = entry.model || EDGE_DEFAULTS.tts.model;
  } else if (entry.kind === "gpt_sovits") {
    form.kind = "gpt_sovits";
    form.url = gptSovitsBaseUrl(entry.url || "");
    form.model = entry.model || GPT_SOVITS_DEFAULTS.tts.model;
  } else {
    form.url = entry.kind === "dashscope" ? dashscopeApiBaseUrl(entry.url || "") : entry.url || "";
    form.model = entry.model || "";
    if (entry.kind === "doubao") form.kind = "doubao";
    else if (entry.kind === "dashscope") form.kind = "dashscope";
  }
  if (section === "tts") {
    form.voice = entry.voice || "";
    if (entry.kind === "gpt_sovits") {
      form.prompt_text = entry.prompt_text || "";
    }
    form.speed = String(entry.speed ?? 1);
  }
  return form;
}

/** 密钥输入框的占位文字：已保存（且与当前地址同源）或同源其他分区已存时说明留空即沿用，绝不显示密钥本身。 */
export function builtinKeyPlaceholder(entry, sameOriginPeer = null, form = null, section = "") {
  if (ownKeyReusable(entry, form, section)) return "已设置（留空则沿用已保存的密钥）";
  if (sameOriginPeer?.keySet) return `留空将自动复用“${sameOriginPeer.label}”已保存的密钥`;
  return "未设置（本地模型服务可以不填）";
}

/** 内置服务模型分组折叠时的一行摘要。 */
export function builtinModelSummary(section, entry, localOn = false) {
  const count = Array.isArray(entry?.profiles) ? entry.profiles.length : 0;
  const multiSuffix = count > 1 ? `（已存 ${count} 套）` : "";
  if (localOn && section !== "llm") {
    return entry?.configured ? `使用本地模型（云端设置作备用${multiSuffix}）` : "使用本地模型";
  }
  if (!entry?.configured) return "未配置";
  const activeProfile = Array.isArray(entry?.profiles)
    ? entry.profiles.find((p) => p.id === entry.active_id) || entry.profiles[0]
    : null;
  if (activeProfile && (activeProfile.name || count > 1)) {
    return `已配置 · ${formatCloudProfileLabel(activeProfile, section)}${multiSuffix}`;
  }
  if (entry.kind === "edge") {
    return ["已配置", "微软 Edge（免费）", entry.voice].filter(Boolean).join(" · ");
  }
  const kind =
    entry.kind === "doubao"
      ? "豆包流式"
      : entry.kind === "dashscope"
        ? "千问 / 百炼"
        : entry.kind === "gpt_sovits"
          ? "自建克隆"
          : "";
  return ["已配置", kind, entry.model].filter(Boolean).join(" · ");
}
