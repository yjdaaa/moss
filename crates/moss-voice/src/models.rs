//! 模型配置向导的输入与“测试连接”（技术书 §9.4.4，实施清单 P4-06）。
//!
//! - 三个独立分区：大模型（LLM）、语音识别（ASR）、语音合成（TTS），各自填写地址、密钥、模型；
//! - 测试连接只用内存中的值发一次最小请求：15 秒超时、**不跟随重定向**，请求结束即丢弃密钥；
//! - 结果、错误信息与日志都不包含密钥（错误不使用 reqwest 的原始描述，它会带上完整地址）。
//!
//! 内置语音服务（NV7）的识别与合成还可以选“豆包流式”（[`ProviderKind::Doubao`]，WebSocket 接口）：
//! 校验见 [`resolve_builtin`]，测试连接由桌面端调用 `moss-voice-providers` 完成；外部服务端链路只支持 OpenAI 兼容。

use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// 测试请求的超时（技术书 §9.4.4）。
pub const TEST_TIMEOUT: Duration = Duration::from_secs(15);
/// 模型列表查询的超时（对齐 magpie 的 8 秒上限，避免无效地址长时间卡顿）。
pub const LIST_TIMEOUT: Duration = Duration::from_secs(8);
/// TCP + TLS 连接握手超时（不可达地址快速返回，不占满整个请求超时）。
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESPONSE_BYTES: u64 = 256 * 1024;
const MAX_MODELS_RESPONSE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_MODELS_COUNT: usize = 4000;
const MAX_MODELS_PAGES: usize = 10;

/// OpenRouter Decisions 固定端点与常用 Jev 模型预设。
pub const DEFAULT_JEV_DECISIONS_URL: &str = laser_contracts::OPENROUTER_DECISIONS_URL;
pub const DEFAULT_LOCAL_LAYA_DECISIONS_URL: &str = "http://127.0.0.1:18090/v1/systemone";
pub const DEFAULT_OPENROUTER_MODELS_URL: &str = "https://openrouter.ai/api/v1/models";
pub const BUILTIN_JEV_MODELS: [&str; 2] = ["typesafe/jev-1.14", "typesafe/jev-1.13"];
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    Llm,
    Asr,
    Tts,
}

impl Section {
    pub const ALL: [Section; 3] = [Section::Llm, Section::Asr, Section::Tts];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Llm => "llm",
            Self::Asr => "asr",
            Self::Tts => "tts",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "llm" => Some(Self::Llm),
            "asr" => Some(Self::Asr),
            "tts" => Some(Self::Tts),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Llm => "大模型",
            Self::Asr => "语音识别",
            Self::Tts => "语音合成",
        }
    }
}

/// 模型接口类型（NV7 / n123 / n167）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// OpenAI 兼容 HTTP 接口
    #[default]
    Openai,
    /// 豆包（火山引擎）流式识别 / 双向流式合成，WebSocket 接口；“模型”填资源 ID
    Doubao,
    /// 千问 AI / 阿里云百炼原生语音合成与声音复刻（HTTP + SSE 流式合成）
    Dashscope,
    /// 微软 Edge 在线朗读免费语音合成（WebSocket 非官方接口，免密钥，随时可能失效）
    Edge,
    /// 自建声音克隆流式语音合成（本机或局域网 N 卡上的 GPT-SoVITS `api_v2.py` / IndexTTS 兼容服务）
    GptSovits,
}

impl ProviderKind {
    pub fn is_openai(&self) -> bool {
        *self == Self::Openai
    }
}

/// 自建声音克隆服务默认地址与可选引擎标识（GPT-SoVITS `api_v2.py` / IndexTTS 流式兼容服务）。
pub const GPT_SOVITS_DEFAULT_URL: &str = "http://127.0.0.1:9880";
pub const GPT_SOVITS_TTS_URL: &str = "http://127.0.0.1:9880/tts";
pub const GPT_SOVITS_DEFAULT_MODEL: &str = "gpt-sovits";
pub const GPT_SOVITS_MODELS: [&str; 2] = [GPT_SOVITS_DEFAULT_MODEL, "indextts"];

/// 微软 Edge 在线朗读免费语音合成默认地址、模型标识与常用中文音色（n167，非官方接口，免密钥）。
pub const EDGE_TTS_URL: &str =
    "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1";
pub const EDGE_TTS_MODEL: &str = "edge-tts";
pub const EDGE_TTS_DEFAULT_VOICE: &str = "zh-CN-XiaoxiaoNeural";
pub const EDGE_TTS_VOICES: [&str; 6] = [
    EDGE_TTS_DEFAULT_VOICE,
    "zh-CN-YunxiNeural",
    "zh-CN-XiaoyiNeural",
    "zh-CN-YunjianNeural",
    "zh-CN-XiaohanNeural",
    "zh-CN-YunyangNeural",
];

/// 千问 AI / 阿里云百炼原生语音合成与声音复刻默认地址和模型（n123）。
pub const DASHSCOPE_API_BASE_URL: &str = "https://maas.qianwenaiapi.com/api/v1";
pub const DASHSCOPE_TTS_URL: &str =
    "https://maas.qianwenaiapi.com/api/v1/services/audio/tts/SpeechSynthesizer";
pub const DASHSCOPE_CUSTOMIZATION_URL: &str =
    "https://maas.qianwenaiapi.com/api/v1/services/audio/tts/customization";
pub const DASHSCOPE_TTS_MODEL: &str = "qwen-audio-3.1-tts-flash";
pub const DASHSCOPE_TTS_MODELS: [&str; 6] = [
    DASHSCOPE_TTS_MODEL,
    "qwen-audio-3.1-tts-plus",
    "qwen-audio-3.0-tts-flash",
    "qwen-audio-3.0-tts-plus",
    "cosyvoice-v3.5-flash",
    "cosyvoice-v3.5-plus",
];

/// 豆包流式识别默认地址与资源 ID（与 `moss-voice-providers::doubao` 的默认值一致，桌面端测试核对）。
pub const DOUBAO_ASR_URL: &str = "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async";
pub const DOUBAO_ASR_RESOURCE: &str = "volc.bigasr.sauc.duration";
pub const DOUBAO_ASR_RESOURCES: [&str; 4] = [
    DOUBAO_ASR_RESOURCE,
    "volc.bigasr.sauc.concurrent",
    "volc.seedasr.sauc.duration",
    "volc.seedasr.sauc.concurrent",
];
/// 豆包双向流式合成默认地址与资源 ID。
pub const DOUBAO_TTS_URL: &str = "wss://openspeech.bytedance.com/api/v3/tts/bidirection";
pub const DOUBAO_TTS_RESOURCE: &str = "seed-tts-2.0";
pub const DOUBAO_TTS_RESOURCES: [&str; 3] = [
    DOUBAO_TTS_RESOURCE,
    "seed-tts-1.0",
    "volc.service_type.10029",
];
/// Cline API（`api.cline.bot`）的 ClinePass 包月订阅模型 ID：`/models` 不动态返回 `cline-pass/` 前缀，
/// 读取大模型列表时置顶补齐，避免订阅用户误选按量计费模型触发 HTTP 402。
pub const CLINE_PASS_MODELS: [&str; 17] = [
    "cline-pass/deepseek-v4.1-flash",
    "cline-pass/deepseek-v4.1-flash-1017",
    "cline-pass/deepseek-v4-pro",
    "cline-pass/kimi-k3",
    "cline-pass/kimi-k3.1-pro",
    "cline-pass/glm-5.3",
    "cline-pass/glm-5.3-flash",
    "cline-pass/minimax-m3",
    "cline-pass/minimax-m3.1-flash",
    "cline-pass/mimo-v2.6-pro",
    "cline-pass/mimo-v2.6-flash",
    "cline-pass/mimo-v2.5-pro",
    "cline-pass/mimo-v2.5",
    "cline-pass/qwen3.8-max",
    "cline-pass/qwen3.7-max",
    "cline-pass/qwen3.7-plus",
    "cline-pass/muse-spark-1.3-contributor",
];

/// Cline 免费模型 ID（对齐 `yetone/magpie` `internal/provider/cline.go` 的 `clineFree`）：
/// 在 Cline 官方客户端通过 `recommended-models` 下发，独立于 ClinePass 配额。
pub const CLINE_FREE_MODELS: [&str; 4] = [
    "cline-free/deepseek-v4.1-flash",
    "cline-free/mimo-v2.6-flash",
    "cline-free/muse-spark-1.3-contributor",
    "stealth/space-bunny-alpha",
];

/// 阿里云百炼 / 千问开放平台按量付费常用大模型预设（对齐前端 `QWEN_MAAS_PRESET_MODELS`，含小智测速报告参考模型）：
/// 读取大模型列表时置顶常用型号与快照模型，不改默认模型。
pub const DASHSCOPE_LLM_PRESET_MODELS: [&str; 13] = [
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

/// 千问开放平台 / 阿里云百炼 / Qwen Cloud 的 Token Plan 套餐可用模型（对齐 `yetone/magpie` `alibabaPlanModels`）：
/// 套餐端点（`token-plan.maas.qianwenaiapi.com`、`token-plan.*.maas.aliyuncs.com`、`token-plan.maas.qwencloudapi.com`）
/// 的 `/models` 可能返回 404 或不完整列表，读取大模型列表时兜底并置顶补齐。
pub const ALIBABA_TOKEN_PLAN_MODELS: [&str; 17] = [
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

/// 火山方舟按量端点（`*.volces.com/api/v3`）常用大模型预设（含小智测速报告参考模型）。
pub const ARK_LLM_PRESET_MODELS: [&str; 1] = ["doubao-seed-2-0-mini-260215"];

/// 火山方舟 Coding Plan / Agent Plan 套餐可用模型（对齐 `yetone/magpie` `arkPlanModels`）：
/// `/api/coding/v3` 的 `/models` 会返回套餐不可用的通用模型、`/api/plan/v3` 返回 404，统一置顶并兜底。
pub const ARK_PLAN_MODELS: [&str; 16] = [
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

/// 判断目标地址是否为千问 / 百炼 / Qwen Cloud 按量付费端点（不含 `token-plan.*`）。
pub fn is_alibaba_llm_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    reqwest::Url::parse(&cleaned)
        .ok()
        .and_then(|parsed| {
            parsed.host_str().map(|host| {
                let lower = host.to_ascii_lowercase();
                !lower.starts_with("token-plan.") && is_alibaba_compat_host(&lower)
            })
        })
        .unwrap_or(false)
}

/// 判断目标地址是否为火山方舟按量端点（`*.volces.com`，不含 Coding / Agent Plan 路径）。
pub fn is_ark_llm_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    reqwest::Url::parse(&cleaned)
        .ok()
        .and_then(|parsed| {
            let host = parsed.host_str()?.to_ascii_lowercase();
            let path = parsed.path().to_ascii_lowercase();
            Some(
                (host == "volces.com" || host.ends_with(".volces.com"))
                    && !path.contains("/api/coding")
                    && !path.contains("/api/plan"),
            )
        })
        .unwrap_or(false)
}

fn is_alibaba_compat_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == "dashscope.aliyuncs.com"
        || lower == "dashscope-intl.aliyuncs.com"
        || lower == "qianwenaiapi.com"
        || lower.ends_with(".qianwenaiapi.com")
        || lower == "qwencloudapi.com"
        || lower.ends_with(".qwencloudapi.com")
        || lower == "maas.aliyuncs.com"
        || lower.ends_with(".maas.aliyuncs.com")
}

/// 判断目标地址是否为千问 / 百炼 / Qwen Cloud 的 Token Plan 套餐端点。
pub fn is_alibaba_token_plan_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    reqwest::Url::parse(&cleaned)
        .ok()
        .and_then(|parsed| {
            parsed.host_str().map(|host| {
                let lower = host.to_ascii_lowercase();
                lower.starts_with("token-plan.") && is_alibaba_compat_host(&lower)
            })
        })
        .unwrap_or(false)
}

/// 判断目标地址是否为火山方舟 Coding Plan / Agent Plan 端点。
pub fn is_ark_plan_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    reqwest::Url::parse(&cleaned)
        .ok()
        .and_then(|parsed| {
            let host = parsed.host_str()?.to_ascii_lowercase();
            let path = parsed.path().to_ascii_lowercase();
            Some(
                (host == "volces.com" || host.ends_with(".volces.com"))
                    && (path.contains("/api/coding") || path.contains("/api/plan")),
            )
        })
        .unwrap_or(false)
}

/// 判断目标地址是否为 Cline 官方网关（`api.cline.bot` 或 `*.cline.bot`）。
pub fn is_cline_api_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    reqwest::Url::parse(&cleaned)
        .ok()
        .and_then(|parsed| {
            parsed.host_str().map(|host| {
                let lower = host.to_ascii_lowercase();
                lower == "cline.bot" || lower.ends_with(".cline.bot")
            })
        })
        .unwrap_or(false)
}

/// 严格判断目标地址是否属于官方 `https://openrouter.ai:443` 源（用于决定是否允许复用大模型密钥）。
/// 拒绝 `http://`、自定义端口、userinfo、伪后缀域名（如 `openrouter.ai.example`）以及路径/查询参数伪装。
pub fn is_openrouter_https_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    let Ok(parsed) = reqwest::Url::parse(&cleaned) else {
        return false;
    };
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port_or_known_default() != Some(443)
    {
        return false;
    }
    parsed
        .host_str()
        .is_some_and(|host| host.eq_ignore_ascii_case("openrouter.ai"))
}

/// 识别仅提供大模型对话接口、不提供 OpenAI `/audio/transcriptions` 与 `/audio/speech` 语音端点的网关
/// （对齐 `yetone/magpie` `internal/provider/presets.go` 的 Chat-only 服务商与 Coding/Token Plan 专属端点）。
pub fn chat_only_gateway_name(url: &str) -> Option<&'static str> {
    let cleaned = clean_url_input(url);
    let parsed = reqwest::Url::parse(&cleaned).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let path = parsed.path().to_ascii_lowercase();
    if host == "cline.bot" || host.ends_with(".cline.bot") {
        return Some("Cline (api.cline.bot)");
    }
    if host == "openrouter.ai" || host.ends_with(".openrouter.ai") {
        return Some("OpenRouter");
    }
    if host == "api.deepseek.com" || host.ends_with(".deepseek.com") {
        return Some("DeepSeek 官方 API");
    }
    if host == "api.anthropic.com" || host.ends_with(".anthropic.com") {
        return Some("Anthropic");
    }
    if host == "opencode.ai" || host.ends_with(".opencode.ai") {
        return Some("OpenCode Zen/Go");
    }
    if host == "api.kilo.ai" || host.ends_with(".kilo.ai") {
        return Some("Kilo Gateway");
    }
    if host == "api.moonshot.cn"
        || host == "api.moonshot.ai"
        || host == "api.kimi.com"
        || host == "api.kimi.ai"
    {
        return Some("Kimi / Moonshot");
    }
    if host.starts_with("token-plan")
        || path.contains("/api/coding")
        || path.contains("/api/plan")
        || path.contains("/plan/v")
        || path.contains("/tokenplan/")
        || path.contains("/step_plan/")
    {
        return Some("该 Coding / Token Plan 专属端点");
    }
    None
}

fn reject_chat_only_audio_gateway(section: Section, url: &str) -> Result<(), String> {
    if section == Section::Llm {
        return Ok(());
    }
    if let Some(gateway) = chat_only_gateway_name(url) {
        let endpoint = if section == Section::Asr {
            "/audio/transcriptions"
        } else {
            "/audio/speech"
        };
        return Err(format!(
            "{}：{gateway} 仅提供大模型对话接口，不支持{}（无 {endpoint} 端点）；请在顶部下拉框切换为「本地{}」，或填写支持语音的服务商（如硅基流动 SiliconFlow、OpenAI、豆包流式）",
            section.label(),
            section.label(),
            section.label()
        ));
    }
    Ok(())
}

/// 一个分区的输入。`voice` / `speed` 只用于语音合成。
#[derive(Clone, Default, Deserialize)]
pub struct SectionInput {
    /// 可选供应商配置条目 ID（留空时更新当前激活项或首次创建 `default`）
    #[serde(default)]
    pub profile_id: String,
    /// 可选供应商备注名（留空时前端自动按服务商与模型生成）
    #[serde(default)]
    pub name: String,
    /// 删除指定配置条目 ID（非空时删除该条及对应密钥）
    #[serde(default)]
    pub delete_profile_id: String,
    /// 切换指定配置条目 ID 为当前激活项
    #[serde(default)]
    pub active_profile: String,
    /// 接口类型，缺省为 OpenAI 兼容（只有内置服务的识别与合成可选豆包）
    #[serde(default)]
    pub kind: ProviderKind,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub voice: String,
    #[serde(default)]
    pub prompt_text: String,
    #[serde(default)]
    pub speed: Option<f64>,
}

// 手写 Debug：任何调试输出都不带密钥
impl std::fmt::Debug for SectionInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SectionInput")
            .field("profile_id", &self.profile_id)
            .field("name", &self.name)
            .field("delete_profile_id", &self.delete_profile_id)
            .field("active_profile", &self.active_profile)
            .field("kind", &self.kind)
            .field("url", &self.url)
            .field(
                "api_key",
                &if self.api_key.trim().is_empty() {
                    ""
                } else {
                    "***"
                },
            )
            .field("model", &self.model)
            .field("voice", &self.voice)
            .field("prompt_text", &self.prompt_text)
            .field("speed", &self.speed)
            .finish()
    }
}

/// 向导整体输入；某个分区缺省或全部留空时不修改该模块。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ModelsInput {
    #[serde(default)]
    pub llm: Option<SectionInput>,
    #[serde(default)]
    pub asr: Option<SectionInput>,
    #[serde(default)]
    pub tts: Option<SectionInput>,
}

impl ModelsInput {
    pub fn section(&self, section: Section) -> Option<&SectionInput> {
        match section {
            Section::Llm => self.llm.as_ref(),
            Section::Asr => self.asr.as_ref(),
            Section::Tts => self.tts.as_ref(),
        }
    }
}

/// 校验并规范化后的分区（`url` 已是最终写入 / 请求的地址）。
#[derive(Clone, PartialEq)]
pub struct ResolvedSection {
    pub section: Section,
    pub kind: ProviderKind,
    pub url: String,
    pub api_key: String,
    pub model: String,
    pub voice: String,
    pub prompt_text: String,
    pub speed: f64,
}

impl std::fmt::Debug for ResolvedSection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedSection")
            .field("section", &self.section)
            .field("kind", &self.kind)
            .field("url", &self.url)
            .field("api_key", &if self.api_key.is_empty() { "" } else { "***" })
            .field("model", &self.model)
            .field("voice", &self.voice)
            .field("prompt_text", &self.prompt_text)
            .field("speed", &self.speed)
            .finish()
    }
}

impl ResolvedSection {
    /// 只在内存中比较“保存的内容是否就是测试通过的内容”。
    pub fn fingerprint(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.section.hash(&mut hasher);
        self.kind.hash(&mut hasher);
        self.url.hash(&mut hasher);
        self.api_key.hash(&mut hasher);
        self.model.hash(&mut hasher);
        self.voice.hash(&mut hasher);
        self.prompt_text.hash(&mut hasher);
        self.speed.to_bits().hash(&mut hasher);
        hasher.finish()
    }
}

fn validate_http_url(url: &str) -> Result<(), String> {
    if url.is_empty() {
        return Err("请填写地址".into());
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("地址必须以 http:// 或 https:// 开头".into());
    }
    if url
        .chars()
        .any(|c| c.is_whitespace() || c == '<' || c == '>')
    {
        return Err("地址包含空白或占位符".into());
    }
    Ok(())
}

fn clean_scheme_and_whitespace(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let matched_scheme = ["https://", "http://", "wss://", "ws://"]
        .into_iter()
        .find(|scheme| {
            trimmed
                .get(..scheme.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
        });
    let cleaned = if let Some(scheme) = matched_scheme
        && !trimmed.contains(['<', '>'])
    {
        let rest: String = trimmed[scheme.len()..]
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        format!("{scheme}{rest}")
    } else {
        trimmed.to_owned()
    };
    cleaned.trim_end_matches('/').to_owned()
}

fn complete_alibaba_bare_root(base: &str) -> String {
    if (base.starts_with("http://") || base.starts_with("https://"))
        && let Ok(parsed) = reqwest::Url::parse(base)
        && parsed.path() == "/"
        && parsed.query().is_none()
        && parsed.fragment().is_none()
        && parsed.host_str().is_some_and(is_alibaba_compat_host)
    {
        return format!("{base}/compatible-mode/v1");
    }
    base.to_owned()
}

/// 清理复制多行折行带入的空白字符、统一小写协议头（保留 `<` `>` 以便拦截占位符），并为千问 / 百炼裸根域名自动补齐 `/compatible-mode/v1`。
pub fn clean_url_input(input: &str) -> String {
    complete_alibaba_bare_root(&clean_scheme_and_whitespace(input))
}

fn base_service_url(input: &str) -> String {
    let cleaned = clean_scheme_and_whitespace(input);
    if cleaned.is_empty() {
        return String::new();
    }
    let stripped = [
        "/chat/completions",
        "/audio/transcriptions",
        "/audio/speech",
        "/models",
    ]
    .into_iter()
    .fold(cleaned.as_str(), |current, suffix| {
        current
            .strip_suffix(suffix)
            .unwrap_or(current)
            .trim_end_matches('/')
    });
    complete_alibaba_bare_root(stripped)
}

/// 大模型写入 `url` 的基础地址（如 `https://<host>/v1`）；误填了完整 `/chat/completions` 时先去掉再做裸根补齐。
pub fn llm_base_url(input: &str) -> String {
    let cleaned = clean_scheme_and_whitespace(input);
    if cleaned.is_empty() {
        return String::new();
    }
    let stripped = cleaned
        .strip_suffix("/chat/completions")
        .unwrap_or(&cleaned)
        .trim_end_matches('/');
    complete_alibaba_bare_root(stripped)
}

fn full_url(input: &str, suffix: &str) -> String {
    let cleaned = clean_scheme_and_whitespace(input);
    if cleaned.is_empty() {
        return String::new();
    }
    let stripped = cleaned
        .strip_suffix(suffix)
        .unwrap_or(&cleaned)
        .trim_end_matches('/');
    let base = complete_alibaba_bare_root(stripped);
    format!("{base}{suffix}")
}

/// 语音识别 `base_url` 必须是完整的 `/audio/transcriptions` 地址；填基础地址时自动补全。
pub fn asr_full_url(input: &str) -> String {
    full_url(input, "/audio/transcriptions")
}

/// 语音合成 `api_url` 必须是完整的 `/audio/speech` 地址；填基础地址时自动补全。
pub fn tts_full_url(input: &str) -> String {
    full_url(input, "/audio/speech")
}

pub fn is_loopback_host(host: &str) -> bool {
    let clean = host.trim_matches(['[', ']']);
    clean.eq_ignore_ascii_case("127.0.0.1")
        || clean.eq_ignore_ascii_case("localhost")
        || clean == "::1"
}

/// 规范化千问 AI / 阿里云百炼原生 `/api/v1` 基础地址：
/// - 留空默认 `https://maas.qianwenaiapi.com/api/v1`；
/// - 填入根域名、`.../compatible-mode/v1`、`.../v1` 或完整语音端点时，统一收敛到 `<origin>/api/v1`；
/// - 含账号密码、查询参数或 `#` 片段的输入原样返回，由后续校验明确拦截，绝不拼接畸形路径。
pub fn dashscope_api_base_url(input: &str) -> String {
    let cleaned = clean_scheme_and_whitespace(input);
    if cleaned.is_empty() {
        return DASHSCOPE_API_BASE_URL.to_owned();
    }
    if !(cleaned.starts_with("http://") || cleaned.starts_with("https://"))
        || cleaned
            .chars()
            .any(|c| c.is_whitespace() || c == '<' || c == '>')
    {
        return cleaned;
    }
    let Ok(parsed) = reqwest::Url::parse(&cleaned) else {
        return cleaned;
    };
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.host_str().is_none()
    {
        return cleaned;
    }
    let origin = match parsed.port() {
        Some(port) => format!(
            "{}://{}:{port}",
            parsed.scheme(),
            parsed.host_str().unwrap_or_default()
        ),
        None => format!(
            "{}://{}",
            parsed.scheme(),
            parsed.host_str().unwrap_or_default()
        ),
    };
    let mut path = parsed.path().trim_end_matches('/');
    loop {
        let next = [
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
        ]
        .into_iter()
        .find_map(|suffix| path.strip_suffix(suffix))
        .map(|s| s.trim_end_matches('/'));
        match next {
            Some(stripped) if stripped != path => path = stripped,
            _ => break,
        }
    }
    format!("{origin}{path}/api/v1")
}

/// 校验千问 / 百炼端点地址：禁止账号密码、查询参数与片段，公网必须使用 `https://`（仅本机回环测试允许 `http://`）。
pub fn validate_dashscope_url(url: &str) -> Result<(), String> {
    validate_http_url(url)?;
    let parsed = reqwest::Url::parse(url).map_err(|_| "地址格式无效".to_owned())?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("地址不能包含账号或密码".into());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("地址不能包含查询参数（?）或片段（#），密钥请填在下方 API Key 栏".into());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "地址缺少主机名".to_owned())?;
    if parsed.scheme() == "http" && !is_loopback_host(host) {
        return Err(
            "千问 / 百炼云端地址必须以 https:// 开头（仅本机 127.0.0.1 / localhost 测试允许 http://）"
                .into(),
        );
    }
    Ok(())
}

/// 千问 / 百炼原生语音合成完整端点（`.../api/v1/services/audio/tts/SpeechSynthesizer`）。
pub fn dashscope_tts_url(input: &str) -> String {
    let base = dashscope_api_base_url(input);
    if base.ends_with("/api/v1") {
        format!("{base}/services/audio/tts/SpeechSynthesizer")
    } else {
        base
    }
}

/// 千问 / 百炼声音复刻完整端点（`.../api/v1/services/audio/tts/customization`）。
pub fn dashscope_customization_url(input: &str) -> String {
    let base = dashscope_api_base_url(input);
    if base.ends_with("/api/v1") {
        format!("{base}/services/audio/tts/customization")
    } else {
        base
    }
}

/// 若克隆音色 ID 带有明确的模型前缀（`<target_model>-...`），返回其绑定的目标模型名。
pub fn infer_dashscope_voice_target_model(voice_id: &str) -> Option<&'static str> {
    let trimmed = voice_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    DASHSCOPE_TTS_MODELS.into_iter().find(|model| {
        lower
            .strip_prefix(&model.to_ascii_lowercase())
            .is_some_and(|rest| rest.starts_with('-'))
    })
}

/// 统一校验千问 / 百炼语音合成与声音克隆的地址和密钥边界，拦截纯对话网关、Token Plan 套餐端点与 `sk-sp-` 密钥。
pub fn validate_dashscope_gateway_and_key(raw_url: &str, api_key: &str) -> Result<String, String> {
    if is_alibaba_token_plan_url(raw_url) || api_key.trim().starts_with("sk-sp-") {
        return Err("语音合成：千问 / 百炼 Token Plan 套餐端点与 sk-sp- 密钥仅支持大模型对话，语音合成与声音克隆请填按量付费地址（如 https://maas.qianwenaiapi.com/api/v1）与 sk- 密钥".into());
    }
    if let Some(gateway) = chat_only_gateway_name(raw_url) {
        return Err(format!(
            "语音合成：{gateway} 仅提供大模型对话接口，不支持千问 / 百炼原生语音合成与声音克隆；请填千问或阿里云百炼按量付费地址（如 https://maas.qianwenaiapi.com/api/v1）"
        ));
    }
    let url = dashscope_tts_url(raw_url);
    if is_alibaba_token_plan_url(&url) || chat_only_gateway_name(&url).is_some() {
        return Err(
            "语音合成：该地址仅支持大模型对话，请填千问 / 百炼按量付费地址与 sk- 密钥".into(),
        );
    }
    validate_dashscope_url(&url).map_err(|error| format!("语音合成：{error}"))?;
    Ok(url)
}

/// 判断两个云端地址是否严格属于同一个安全源（同协议、同主机、同端口、无账号信息，且公网必须为 `https://`），
/// 用于安全地跨分区（如大模型 `/compatible-mode/v1` 与语音合成 `/api/v1/...`）复用本机已保存的同源密钥。
pub fn same_cloud_origin_key(url_a: &str, url_b: &str) -> bool {
    let clean_a = clean_scheme_and_whitespace(url_a);
    let clean_b = clean_scheme_and_whitespace(url_b);
    let (Ok(a), Ok(b)) = (reqwest::Url::parse(&clean_a), reqwest::Url::parse(&clean_b)) else {
        return false;
    };
    if !a.username().is_empty()
        || a.password().is_some()
        || !b.username().is_empty()
        || b.password().is_some()
    {
        return false;
    }
    if a.scheme() != b.scheme() || a.port_or_known_default() != b.port_or_known_default() {
        return false;
    }
    let (Some(host_a), Some(host_b)) = (a.host_str(), b.host_str()) else {
        return false;
    };
    if !host_a.eq_ignore_ascii_case(host_b) {
        return false;
    }
    if a.scheme() == "https" {
        return true;
    }
    a.scheme() == "http" && is_loopback_host(host_a)
}

/// 判断当前分区已保存的配置 `saved` 是否与本次输入 `input` 属于同一安全源（防止改换服务商/域名后将旧密钥发往新域名）。
pub fn saved_provider_matches_input(
    section: Section,
    saved: &crate::settings::BuiltinProvider,
    input: &SectionInput,
) -> bool {
    if saved.kind == ProviderKind::Edge || input.kind == ProviderKind::Edge {
        return false;
    }
    if saved.kind == ProviderKind::GptSovits || input.kind == ProviderKind::GptSovits {
        if saved.kind != ProviderKind::GptSovits || input.kind != ProviderKind::GptSovits {
            return false;
        }
        let Ok(target) = validate_gpt_sovits_url(&input.url) else {
            return false;
        };
        return gpt_sovits_tts_url(&saved.url) == target;
    }
    if saved.kind == ProviderKind::Doubao || input.kind == ProviderKind::Doubao {
        if saved.kind != ProviderKind::Doubao || input.kind != ProviderKind::Doubao {
            return false;
        }
        let default_url = match section {
            Section::Asr => DOUBAO_ASR_URL,
            Section::Tts => DOUBAO_TTS_URL,
            Section::Llm => return false,
        };
        let clean_in = clean_url_input(&input.url);
        let in_url = if clean_in.is_empty() {
            default_url
        } else {
            clean_in.as_str()
        };
        let (Ok(a), Ok(b)) = (reqwest::Url::parse(&saved.url), reqwest::Url::parse(in_url)) else {
            return false;
        };
        return a.scheme() == "wss"
            && b.scheme() == "wss"
            && a.username().is_empty()
            && a.password().is_none()
            && b.username().is_empty()
            && b.password().is_none()
            && a.port_or_known_default() == b.port_or_known_default()
            && a.host_str()
                .zip(b.host_str())
                .is_some_and(|(ha, hb)| ha.eq_ignore_ascii_case(hb));
    }
    let target_url = match input.kind {
        ProviderKind::Dashscope => dashscope_tts_url(&input.url),
        ProviderKind::Openai => models_list_url(&input.url),
        ProviderKind::Doubao | ProviderKind::Edge | ProviderKind::GptSovits => unreachable!(),
    };
    if target_url.is_empty() {
        return false;
    }
    if saved.kind == ProviderKind::Openai
        && input.kind == ProviderKind::Openai
        && models_list_url(&saved.url) == target_url
    {
        return true;
    }
    same_cloud_origin_key(&target_url, &saved.url)
}

/// 从各分区填写的地址推导模型列表查询地址（`<基础地址>/models`），去掉已补全的具体端点后缀。
pub fn models_list_url(input: &str) -> String {
    let base = base_service_url(input);
    if base.is_empty() {
        String::new()
    } else {
        format!("{base}/models")
    }
}

/// 校验后的模型列表查询请求（查询时不要求先填模型名与音色）。
#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedListRequest {
    pub section: Section,
    pub kind: ProviderKind,
    pub url: String,
    pub api_key: String,
}

impl std::fmt::Debug for ResolvedListRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedListRequest")
            .field("section", &self.section)
            .field("kind", &self.kind)
            .field("url", &self.url)
            .field("api_key", &if self.api_key.is_empty() { "" } else { "***" })
            .finish()
    }
}

/// 校验并规范化模型列表查询输入（内置服务云端模型）。
pub fn resolve_list_request(
    section: Section,
    input: &SectionInput,
) -> Result<ResolvedListRequest, String> {
    match input.kind {
        ProviderKind::Openai => {
            if input.url.trim().is_empty() {
                return Err(format!("{}：请先填写地址", section.label()));
            }
            let url = models_list_url(&input.url);
            validate_http_url(&url).map_err(|error| format!("{}：{error}", section.label()))?;
            reject_chat_only_audio_gateway(section, &url)?;
            Ok(ResolvedListRequest {
                section,
                kind: ProviderKind::Openai,
                url,
                api_key: input.api_key.trim().to_owned(),
            })
        }
        ProviderKind::Doubao => {
            let default_url =
                match section {
                    Section::Llm => return Err(
                        "大模型只支持 OpenAI 兼容接口（豆包大模型请填火山方舟的 OpenAI 兼容地址）"
                            .into(),
                    ),
                    Section::Asr => DOUBAO_ASR_URL,
                    Section::Tts => DOUBAO_TTS_URL,
                };
            let cleaned = clean_url_input(&input.url);
            let url = if cleaned.is_empty() {
                default_url.to_owned()
            } else {
                cleaned
            };
            if !url.starts_with("wss://") {
                return Err(format!("{}：豆包地址必须以 wss:// 开头", section.label()));
            }
            if url
                .chars()
                .any(|c| c.is_whitespace() || c == '<' || c == '>')
            {
                return Err(format!("{}：地址包含空白或占位符", section.label()));
            }
            Ok(ResolvedListRequest {
                section,
                kind: ProviderKind::Doubao,
                url,
                api_key: input.api_key.trim().to_owned(),
            })
        }
        ProviderKind::Dashscope => {
            if section != Section::Tts {
                return Err(format!(
                    "{}：千问 / 百炼原生语音接口仅用于语音合成（大模型请选 OpenAI 兼容接口）",
                    section.label()
                ));
            }
            let url = validate_dashscope_gateway_and_key(&input.url, &input.api_key)?;
            Ok(ResolvedListRequest {
                section,
                kind: ProviderKind::Dashscope,
                url,
                api_key: input.api_key.trim().to_owned(),
            })
        }
        ProviderKind::Edge => {
            if section != Section::Tts {
                return Err(format!(
                    "{}：微软 Edge 免费接口仅用于语音合成",
                    section.label()
                ));
            }
            let url = validate_edge_tts_url(&input.url)?;
            Ok(ResolvedListRequest {
                section,
                kind: ProviderKind::Edge,
                url,
                api_key: String::new(),
            })
        }
        ProviderKind::GptSovits => {
            if section != Section::Tts {
                return Err(format!(
                    "{}：自建克隆流式接口仅用于语音合成",
                    section.label()
                ));
            }
            let url = validate_gpt_sovits_url(&input.url)?;
            Ok(ResolvedListRequest {
                section,
                kind: ProviderKind::GptSovits,
                url,
                api_key: input.api_key.trim().to_owned(),
            })
        }
    }
}

/// 分区是否留空（留空时保存不修改该模块）。
pub fn is_blank(input: &SectionInput) -> bool {
    input.url.trim().is_empty()
        && input.model.trim().is_empty()
        && input.api_key.trim().is_empty()
        && input.prompt_text.trim().is_empty()
        && (input.kind.is_openai() || input.voice.trim().is_empty())
}

/// 校验并规范化一个分区（外部服务端链路：只支持 OpenAI 兼容）；留空返回 `Ok(None)`。
pub fn resolve(section: Section, input: &SectionInput) -> Result<Option<ResolvedSection>, String> {
    if is_blank(input) {
        return Ok(None);
    }
    if !input.kind.is_openai() {
        return Err(format!(
            "{}：外部服务端链路只支持 OpenAI 兼容接口",
            section.label()
        ));
    }
    resolve_openai(section, input)
}

/// 内置语音服务的分区校验（NV7 / n123）：识别与合成可选豆包流式，合成还可选千问 / 百炼原生接口；留空返回 `Ok(None)`。
///
/// 豆包 / 千问百炼：地址与模型留空用默认值，合成必须填音色。
pub fn resolve_builtin(
    section: Section,
    input: &SectionInput,
) -> Result<Option<ResolvedSection>, String> {
    if is_blank(input) {
        return Ok(None);
    }
    match input.kind {
        ProviderKind::Openai => resolve_openai(section, input),
        ProviderKind::Doubao => resolve_doubao(section, input).map(Some),
        ProviderKind::Dashscope => resolve_dashscope(section, input).map(Some),
        ProviderKind::Edge => resolve_edge(section, input).map(Some),
        ProviderKind::GptSovits => resolve_gpt_sovits(section, input).map(Some),
    }
}

fn is_private_or_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    if is_loopback_host(trimmed) {
        return true;
    }
    match trimmed.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => {
            let octets = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || (octets[0] == 100 && (octets[1] & 0b1100_0000) == 64)
        }
        Ok(std::net::IpAddr::V6(v6)) => {
            let first = v6.segments()[0];
            v6.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
        Err(_) => false,
    }
}

/// 规范化自建克隆服务地址为完整 `/tts` 端点；空串使用默认 `http://127.0.0.1:9880/tts`。
pub fn gpt_sovits_tts_url(raw: &str) -> String {
    let cleaned = clean_scheme_and_whitespace(raw);
    let trimmed = cleaned.trim_end_matches('/');
    if trimmed.is_empty() {
        return GPT_SOVITS_TTS_URL.to_owned();
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c == '<' || c == '>')
    {
        return trimmed.to_owned();
    }
    let Ok(parsed) = reqwest::Url::parse(trimmed) else {
        return trimmed.to_owned();
    };
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.host_str().is_none()
    {
        return trimmed.to_owned();
    }
    let origin = match parsed.port() {
        Some(port) => format!(
            "{}://{}:{port}",
            parsed.scheme(),
            parsed.host_str().unwrap_or_default()
        ),
        None => format!(
            "{}://{}",
            parsed.scheme(),
            parsed.host_str().unwrap_or_default()
        ),
    };
    let mut path = parsed.path().trim_end_matches('/');
    for suffix in ["/v1/audio/speech", "/audio/speech", "/v1", "/tts"] {
        if let Some(stripped) = path.strip_suffix(suffix) {
            path = stripped.trim_end_matches('/');
            break;
        }
    }
    format!("{origin}{path}/tts")
}

/// 校验自建克隆服务地址并返回规范化后的 `/tts` 端点（本机与局域网私网允许 `http://`，公网要求 `https://`）。
pub fn validate_gpt_sovits_url(raw: &str) -> Result<String, String> {
    let url = gpt_sovits_tts_url(raw);
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("语音合成：地址必须以 http:// 或 https:// 开头".into());
    }
    if url
        .chars()
        .any(|c| c.is_whitespace() || c == '<' || c == '>' || c.is_control())
    {
        return Err("语音合成：地址包含空白或占位符".into());
    }
    let parsed = reqwest::Url::parse(&url).map_err(|_| "语音合成：地址格式无效".to_owned())?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("语音合成：地址不能包含账号或密码".into());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("语音合成：地址不能包含查询参数（?）或片段（#）".into());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "语音合成：地址缺少主机名".to_owned())?;
    if parsed.scheme() == "http" && !is_private_or_loopback_host(host) {
        return Err(
            "语音合成：自建克隆公网地址必须以 https:// 开头（仅本机或局域网 N 卡地址允许 http://）"
                .into(),
        );
    }
    Ok(url)
}

fn resolve_gpt_sovits(section: Section, input: &SectionInput) -> Result<ResolvedSection, String> {
    if section != Section::Tts {
        return Err(format!(
            "{}：自建克隆流式接口仅用于语音合成",
            section.label()
        ));
    }
    let url = validate_gpt_sovits_url(&input.url)?;
    let model = input.model.trim();
    let model = if model.is_empty() {
        GPT_SOVITS_DEFAULT_MODEL.to_owned()
    } else {
        model.to_owned()
    };
    let is_indextts = model.eq_ignore_ascii_case("indextts");
    let voice = input.voice.trim().to_owned();
    if voice.is_empty() {
        return Err(if is_indextts {
            "语音合成：IndexTTS 需参考音频，启动服务挂上 --ref-audio（可用官方 examples 示例 .wav）时填 default 即可，否则填服务端 .wav 路径".into()
        } else {
            "语音合成：GPT-SoVITS 需填服务端参考 .wav 路径（可直接填角色包自带的参考 .wav 及下方原话）".into()
        });
    }
    if !is_indextts && voice.eq_ignore_ascii_case("default") {
        return Err("语音合成：GPT-SoVITS 不支持填 default，请填写服务端上的真实参考 .wav 路径（可直接用角色包自带音频与原话）".into());
    }
    if voice.len() > 512 || voice.chars().any(char::is_control) {
        return Err("语音合成：参考音频路径过长或包含非法字符".into());
    }
    let prompt_text = input.prompt_text.trim().to_owned();
    if prompt_text.chars().count() > 500 || prompt_text.chars().any(char::is_control) {
        return Err("语音合成：参考音频原话不能超过 500 字或包含控制字符".into());
    }
    let speed = input.speed.unwrap_or(1.0);
    if !(0.5..=2.0).contains(&speed) {
        return Err("语音合成：自建克隆语速须在 0.5 ~ 2.0 之间".into());
    }
    Ok(ResolvedSection {
        section,
        kind: ProviderKind::GptSovits,
        url,
        api_key: input.api_key.trim().to_owned(),
        model,
        voice,
        prompt_text,
        speed,
    })
}

fn validate_edge_tts_url(raw: &str) -> Result<String, String> {
    let cleaned = clean_url_input(raw);
    if cleaned.is_empty() || cleaned == EDGE_TTS_URL {
        return Ok(EDGE_TTS_URL.to_owned());
    }
    if cleaned
        .chars()
        .any(|c| c.is_whitespace() || c == '<' || c == '>')
    {
        return Err("语音合成：地址包含空白或占位符".into());
    }
    if let Ok(parsed) = reqwest::Url::parse(&cleaned)
        && parsed.scheme() == "ws"
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.host_str().is_some_and(is_loopback_host)
    {
        return Ok(cleaned);
    }
    Err("语音合成：微软 Edge 免费接口无需自定义外网地址（留空即使用默认接口）".into())
}

fn resolve_edge(section: Section, input: &SectionInput) -> Result<ResolvedSection, String> {
    if section != Section::Tts {
        return Err(format!(
            "{}：微软 Edge 免费接口仅用于语音合成",
            section.label()
        ));
    }
    let url = validate_edge_tts_url(&input.url)?;
    let model = input.model.trim();
    let model = if model.is_empty() {
        EDGE_TTS_MODEL.to_owned()
    } else {
        model.to_owned()
    };
    let voice = input.voice.trim().to_owned();
    if voice.is_empty() {
        return Err("语音合成：请选择微软 Edge 音色".into());
    }
    if voice.len() > 64
        || !voice
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err("语音合成：微软 Edge 音色名称格式不正确".into());
    }
    let speed = input.speed.unwrap_or(1.0);
    if !(0.5..=2.0).contains(&speed) {
        return Err("语音合成：微软 Edge 语速须在 0.5 ~ 2.0 之间".into());
    }
    Ok(ResolvedSection {
        section,
        kind: ProviderKind::Edge,
        url,
        api_key: String::new(),
        model,
        voice,
        prompt_text: String::new(),
        speed,
    })
}

fn resolve_dashscope(section: Section, input: &SectionInput) -> Result<ResolvedSection, String> {
    if section != Section::Tts {
        return Err(format!(
            "{}：千问 / 百炼原生语音接口仅用于语音合成（大模型请选 OpenAI 兼容接口）",
            section.label()
        ));
    }
    let url = validate_dashscope_gateway_and_key(&input.url, &input.api_key)?;
    let model = input.model.trim();
    let model = if model.is_empty() {
        DASHSCOPE_TTS_MODEL.to_owned()
    } else {
        model.to_owned()
    };
    let voice = input.voice.trim().to_owned();
    if voice.is_empty() {
        return Err("语音合成：请选择系统音色，或点“上传录音克隆音色”生成专属音色".into());
    }
    if let Some(bound_model) = infer_dashscope_voice_target_model(&voice)
        && !bound_model.eq_ignore_ascii_case(&model)
    {
        return Err(format!(
            "语音合成：克隆音色绑定模型 {bound_model}，不能与当前模型 {model} 混用；请切换模型或重新选择音色"
        ));
    }
    if voice.to_ascii_lowercase().ends_with("_v3.1")
        && !model.to_ascii_lowercase().starts_with("qwen-audio-3.1-tts")
    {
        return Err("语音合成：_v3.1 系统音色仅适用于 qwen-audio-3.1-tts 系列模型，请上传录音克隆专属音色或填写对应音色 ID".into());
    }
    let speed = input.speed.unwrap_or(1.0);
    if !(0.5..=2.0).contains(&speed) {
        return Err("语音合成：千问 / 百炼语速须在 0.5 ~ 2.0 之间".into());
    }
    Ok(ResolvedSection {
        section,
        kind: ProviderKind::Dashscope,
        url,
        api_key: input.api_key.trim().to_owned(),
        model,
        voice,
        prompt_text: String::new(),
        speed,
    })
}

fn resolve_doubao(section: Section, input: &SectionInput) -> Result<ResolvedSection, String> {
    let (default_url, default_resource) = match section {
        Section::Llm => {
            return Err(
                "大模型只支持 OpenAI 兼容接口（豆包大模型请填火山方舟的 OpenAI 兼容地址）".into(),
            );
        }
        Section::Asr => (DOUBAO_ASR_URL, DOUBAO_ASR_RESOURCE),
        Section::Tts => (DOUBAO_TTS_URL, DOUBAO_TTS_RESOURCE),
    };
    let cleaned = clean_url_input(&input.url);
    let url = if cleaned.is_empty() {
        default_url.to_owned()
    } else {
        cleaned
    };
    if !url.starts_with("wss://") {
        return Err(format!("{}：豆包地址必须以 wss:// 开头", section.label()));
    }
    if url
        .chars()
        .any(|c| c.is_whitespace() || c == '<' || c == '>')
    {
        return Err(format!("{}：地址包含空白或占位符", section.label()));
    }
    let model = input.model.trim();
    let model = if model.is_empty() {
        default_resource.to_owned()
    } else {
        model.to_owned()
    };
    let (voice, speed) = if section == Section::Tts {
        let voice = input.voice.trim().to_owned();
        if voice.is_empty() {
            return Err("语音合成：请填写豆包音色 ID（见豆包控制台的音色列表）".into());
        }
        let speed = input.speed.unwrap_or(1.0);
        if !(0.5..=2.0).contains(&speed) {
            return Err("语音合成：豆包语速须在 0.5 ~ 2.0 之间".into());
        }
        (voice, speed)
    } else {
        (String::new(), 1.0)
    };
    Ok(ResolvedSection {
        section,
        kind: ProviderKind::Doubao,
        url,
        api_key: input.api_key.trim().to_owned(),
        model,
        voice,
        prompt_text: String::new(),
        speed,
    })
}

fn resolve_openai(
    section: Section,
    input: &SectionInput,
) -> Result<Option<ResolvedSection>, String> {
    let url = match section {
        Section::Llm => llm_base_url(&input.url),
        Section::Asr => asr_full_url(&input.url),
        Section::Tts => tts_full_url(&input.url),
    };
    if input.url.trim().is_empty() {
        return Err(format!("{}：请填写地址", section.label()));
    }
    validate_http_url(&url).map_err(|error| format!("{}：{error}", section.label()))?;
    reject_chat_only_audio_gateway(section, &url)?;
    let model = input.model.trim().to_owned();
    if model.is_empty() {
        return Err(format!("{}：请填写模型名", section.label()));
    }
    let (voice, speed) = if section == Section::Tts {
        let voice = input.voice.trim().to_owned();
        if voice.is_empty() {
            return Err("语音合成：请填写音色".into());
        }
        let speed = input.speed.unwrap_or(1.0);
        if !(0.25..=4.0).contains(&speed) {
            return Err("语音合成：语速须在 0.25 ~ 4.0 之间".into());
        }
        (voice, speed)
    } else {
        (String::new(), 1.0)
    };
    Ok(Some(ResolvedSection {
        section,
        kind: ProviderKind::Openai,
        url,
        api_key: input.api_key.trim().to_owned(),
        model,
        voice,
        prompt_text: String::new(),
        speed,
    }))
}

/// 一次测试的结果（不含密钥）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TestResult {
    pub section: Section,
    pub ok: bool,
    pub elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    /// 实际请求的完整地址（即将写入配置的值，供页面显示）
    pub final_url: String,
    pub detail: String,
    /// 语音合成测试成功时附带的音频 data URL（供页面点击“试听”播放，不含密钥）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_data_url: Option<String>,
    /// 大模型测试附带“关闭思考”参数时的结果：`applied` 已带上；`unsupported` 服务不认、已去掉重测
    /// （调用方据此记入 `moss_voice_providers::openai::mark_thinking_off_unsupported`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_off: Option<String>,
}

/// 一次模型列表读取的结果（不含密钥）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelsListResult {
    pub section: Section,
    pub ok: bool,
    pub elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    pub models: Vec<String>,
    /// 服务商 `/models` 条目自带分类元数据时解析出的模型可用分区（供前端融合筛选）
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub model_sections: std::collections::BTreeMap<String, Vec<Section>>,
    pub detail: String,
    /// 只填了裸域名、`/models` 404 而 `/v1/models` 读通时，建议改填的基础地址（`<域名>/v1`）：
    /// 对话与语音接口不会自动补 `/v1`，不改的话列表读得出来、对话却会 404（前端给一键改用按钮）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_url: Option<String>,
}

pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// 将测试合成得到的音频字节封装为浏览器可直接播放的 `data:audio/...;base64,...`。
pub fn audio_data_url(bytes: &[u8], content_type: &str) -> String {
    let mime = if bytes.starts_with(b"RIFF") || content_type.contains("wav") {
        "audio/wav"
    } else if content_type.contains("ogg") {
        "audio/ogg"
    } else {
        "audio/mpeg"
    };
    format!("data:{mime};base64,{}", encode_base64(bytes))
}

fn client() -> Result<&'static reqwest::blocking::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::blocking::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                .user_agent(concat!("moss/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(CONNECT_TIMEOUT)
                .timeout(TEST_TIMEOUT)
                .tcp_nodelay(true)
                .pool_max_idle_per_host(8)
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| "无法创建网络客户端".to_owned())
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn describe_send_error(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        "请求超时（15 秒）".into()
    } else if error.is_connect() {
        "无法连接到该地址".into()
    } else {
        "请求失败（网络或 TLS 错误）".into()
    }
}

fn read_limited_bytes(
    response: reqwest::blocking::Response,
    limit: u64,
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    response
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "响应读取失败".to_owned())?;
    if bytes.len() as u64 > limit {
        return Err("响应内容过大".into());
    }
    Ok(bytes)
}

fn read_limited(response: reqwest::blocking::Response) -> Result<Vec<u8>, String> {
    read_limited_bytes(response, MAX_RESPONSE_BYTES)
}

/// 检测千问开放平台 / 百炼 / Qwen Cloud 的按量地址与 `sk-sp-` 套餐密钥混填（绝不回显密钥内容）。
pub fn token_plan_auth_hint(url: &str, api_key: &str) -> Option<String> {
    let key = api_key.trim();
    if key.is_empty() {
        return None;
    }
    let cleaned = clean_url_input(url);
    let parsed = reqwest::Url::parse(&cleaned).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if !is_alibaba_compat_host(&host) {
        return None;
    }
    let is_plan_host = host.starts_with("token-plan.");
    let is_plan_key = key.starts_with("sk-sp-");
    if is_plan_key && !is_plan_host {
        let suggested = if host == "qianwenaiapi.com" || host.ends_with(".qianwenaiapi.com") {
            "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1"
        } else if host == "qwencloudapi.com" || host.ends_with(".qwencloudapi.com") {
            "https://token-plan.maas.qwencloudapi.com/compatible-mode/v1"
        } else if host == "dashscope-intl.aliyuncs.com" {
            "https://token-plan.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1"
        } else {
            "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1"
        };
        return Some(format!(
            "检测到 sk-sp- 开头的 Token Plan 套餐密钥，不能用于按量地址，请改填套餐专属地址 {suggested}"
        ));
    }
    if !is_plan_key && is_plan_host {
        let suggested = if host.ends_with(".qianwenaiapi.com") {
            "https://maas.qianwenaiapi.com/compatible-mode/v1"
        } else if host.ends_with(".qwencloudapi.com") {
            "https://ap-southeast-1.maas.qwencloudapi.com/compatible-mode/v1"
        } else {
            "https://dashscope.aliyuncs.com/compatible-mode/v1"
        };
        return Some(format!(
            "当前为 Token Plan 套餐专属地址（需 sk-sp- 开头密钥）；按量付费密钥请改填 {suggested}"
        ));
    }
    None
}

fn http_error_detail_for_url(
    code: u16,
    bytes: &[u8],
    secret: Option<&str>,
    url: Option<&str>,
) -> String {
    let hint = error_hint(bytes, secret);
    let plan_note = if matches!(code, 401 | 403) {
        url.zip(secret)
            .and_then(|(u, k)| token_plan_auth_hint(u, k))
    } else {
        None
    };
    let detail = if code == 401 || code == 403 {
        match plan_note {
            Some(note) => format!("鉴权失败（HTTP {code}）：{note}"),
            None => format!("鉴权失败（HTTP {code}），请检查密钥"),
        }
    } else if code == 402 {
        format!(
            "账户余额不足（HTTP {code}；若已开通 ClinePass 等包月订阅，请选用 cline-pass/ 前缀模型）"
        )
    } else if code == 404 {
        format!("地址不存在（HTTP {code}），请检查地址")
    } else {
        format!("HTTP {code}")
    };
    if hint.is_empty() {
        detail
    } else {
        format!("{detail}：{hint}")
    }
}

fn http_error_detail(code: u16, bytes: &[u8], secret: Option<&str>) -> String {
    http_error_detail_for_url(code, bytes, secret, None)
}

/// 从错误响应里取一段可读的说明（只取 `error.message` 一类字段，截断，并脱敏）。
fn sanitize_and_bound_error_text(raw: &str, secret: Option<&str>) -> String {
    let replaced = match secret.map(str::trim).filter(|s| !s.is_empty()) {
        Some(sec) => raw.replace(sec, "***"),
        None => raw.to_owned(),
    };
    let redacted = crate::redact::redact_line(&replaced);
    let mut short: String = redacted.chars().take(160).collect();
    if redacted.chars().count() > 160 {
        short.push('…');
    }
    short
}

fn error_hint(bytes: &[u8], secret: Option<&str>) -> String {
    let text = serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|value| {
            value
                .pointer("/error/message")
                .or_else(|| value.pointer("/data/error/message"))
                .or_else(|| value.get("message"))
                .or_else(|| value.pointer("/data/message"))
                .or_else(|| value.get("error"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();
    if text.is_empty() {
        String::new()
    } else {
        sanitize_and_bound_error_text(&text, secret)
    }
}

fn chat_completions_payload(value: &serde_json::Value) -> &serde_json::Value {
    if value.get("choices").is_some() {
        value
    } else if let Some(inner) = value
        .get("data")
        .filter(|inner| inner.get("choices").is_some())
    {
        inner
    } else {
        value
    }
}

/// 用一个最小测试工具定义流式请求大模型，收到首个 `tool_calls` 分片即判定成功并断开（对齐 magpie 探针）。
pub fn llm_request_body(model: &str) -> serde_json::Value {
    serde_json::json!({
        "model": model,
        "messages": [
            {"role": "system", "content": "你是连接测试助手。收到消息后立即调用 get_time 工具，禁止思考或直接回答。"},
            {"role": "user", "content": "现在几点？请调用工具查询。"}
        ],
        "tools": [{
            "type": "function",
            "function": {
                "name": "get_time",
                "description": "查询当前时间",
                "parameters": {"type": "object", "properties": {}, "required": []}
            }
        }],
        "tool_choice": "auto",
        "max_tokens": 512,
        "stream": true
    })
}

/// 大模型探针的分段计时（毫秒，自发出请求起算；2026-11-08 n73）：分清慢在网络 / 排队还是模型思考。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct ProbeStats {
    /// 收到响应头
    headers_ms: Option<u64>,
    /// 第一段推理内容（`reasoning_content` / `reasoning` / `<think>`）
    first_reasoning_ms: Option<u64>,
    /// 最后一段推理内容
    last_reasoning_ms: Option<u64>,
    /// 收到工具调用
    tool_call_ms: Option<u64>,
}

/// 模型只回文字、不调工具时，正文累计到这么多字就判定，不等整段回答结束。
const TEXT_WITHOUT_TOOL_LIMIT: usize = 60;

#[derive(Debug, PartialEq, Eq)]
enum LlmProbeOutcome {
    ToolCall,
    MessageWithoutToolCall,
    InvalidFormat,
    NotJson,
    StreamError(String),
}

fn inspect_llm_chunk(
    value: &serde_json::Value,
    secret: Option<&str>,
) -> (bool, bool, Option<String>) {
    let payload = chat_completions_payload(value);
    if value.get("type").and_then(serde_json::Value::as_str) == Some("error")
        || value.get("error").is_some_and(|err| !err.is_null())
        || payload.get("error").is_some_and(|err| !err.is_null())
    {
        let raw = serde_json::to_vec(value).unwrap_or_default();
        let hint = error_hint(&raw, secret);
        return (
            false,
            false,
            Some(if hint.is_empty() {
                "流式响应返回错误".into()
            } else {
                hint
            }),
        );
    }
    let Some(choice) = payload.get("choices").and_then(|choices| choices.get(0)) else {
        return (false, false, None);
    };
    let Some(node) = choice.get("delta").or_else(|| choice.get("message")) else {
        return (false, false, None);
    };
    let has_tool_call = node
        .get("tool_calls")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|calls| !calls.is_empty());
    (has_tool_call, true, None)
}

/// 一个流式分片里的推理文字与正文文字（`<think>` 包裹的正文按推理算）。
fn chunk_texts(value: &serde_json::Value) -> (bool, String) {
    let payload = chat_completions_payload(value);
    let Some(node) = payload
        .get("choices")
        .and_then(|choices| choices.get(0))
        .and_then(|choice| choice.get("delta").or_else(|| choice.get("message")))
    else {
        return (false, String::new());
    };
    let text = |key: &str| {
        node.get(key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let reasoning = !text("reasoning_content").is_empty()
        || !text("reasoning").is_empty()
        || node
            .get("reasoning_details")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|items| !items.is_empty());
    (reasoning, text("content"))
}

fn parse_sse_lines<R: BufRead>(
    mut reader: R,
    secret: Option<&str>,
    started: Instant,
    stats: &mut ProbeStats,
) -> Result<LlmProbeOutcome, String> {
    let mut total_bytes: u64 = 0;
    let mut line = String::new();
    let mut saw_sse = false;
    let mut saw_message = false;
    let mut raw_fallback = String::new();
    let mut answer_chars = 0usize;
    let mut in_think_tag = false;
    loop {
        line.clear();
        let count = reader
            .read_line(&mut line)
            .map_err(|_| "响应读取失败".to_owned())?;
        if count == 0 {
            break;
        }
        total_bytes += count as u64;
        if total_bytes > MAX_RESPONSE_BYTES {
            return Err("响应内容过大".into());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(':') || trimmed.starts_with("event:") {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("data:") {
            saw_sse = true;
            let data = rest.trim();
            if data.is_empty() {
                continue;
            }
            if data == "[DONE]" {
                break;
            }
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(data) {
                let (has_tool_call, saw_choice, err) = inspect_llm_chunk(&value, secret);
                if let Some(err) = err {
                    return Ok(LlmProbeOutcome::StreamError(err));
                }
                let now = started.elapsed().as_millis() as u64;
                if has_tool_call {
                    // 首包见到 tool_calls 立即返回，不再等待后续分片与流结束
                    stats.tool_call_ms = Some(now);
                    return Ok(LlmProbeOutcome::ToolCall);
                }
                let (reasoning, content) = chunk_texts(&value);
                if content.contains("<think>") {
                    in_think_tag = true;
                }
                if reasoning || in_think_tag {
                    stats.first_reasoning_ms.get_or_insert(now);
                    stats.last_reasoning_ms = Some(now);
                } else {
                    answer_chars += content.chars().count();
                }
                if content.contains("</think>") {
                    in_think_tag = false;
                }
                if saw_choice {
                    saw_message = true;
                }
                // 已经在正文里作答却迟迟不调工具：读够几十个字就判定，不等整段回答
                if answer_chars >= TEXT_WITHOUT_TOOL_LIMIT {
                    return Ok(LlmProbeOutcome::MessageWithoutToolCall);
                }
            }
        } else if !saw_sse {
            raw_fallback.push_str(&line);
        }
    }
    if saw_sse {
        return Ok(if saw_message {
            LlmProbeOutcome::MessageWithoutToolCall
        } else {
            LlmProbeOutcome::InvalidFormat
        });
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw_fallback.trim()) else {
        return Ok(LlmProbeOutcome::NotJson);
    };
    let (has_tool_call, saw_choice, err) = inspect_llm_chunk(&value, secret);
    if let Some(err) = err {
        Ok(LlmProbeOutcome::StreamError(err))
    } else if has_tool_call {
        Ok(LlmProbeOutcome::ToolCall)
    } else if saw_choice {
        Ok(LlmProbeOutcome::MessageWithoutToolCall)
    } else {
        Ok(LlmProbeOutcome::InvalidFormat)
    }
}

fn probe_llm_response(
    response: reqwest::blocking::Response,
    content_type: &str,
    secret: Option<&str>,
    started: Instant,
    stats: &mut ProbeStats,
) -> Result<LlmProbeOutcome, String> {
    if content_type.contains("text/event-stream") {
        return parse_sse_lines(
            BufReader::new(response.take(MAX_RESPONSE_BYTES + 1)),
            secret,
            started,
            stats,
        );
    }
    let bytes = read_limited(response)?;
    let trimmed_ascii = bytes
        .iter()
        .copied()
        .skip_while(|b| b.is_ascii_whitespace())
        .take(5)
        .collect::<Vec<_>>();
    if trimmed_ascii.eq_ignore_ascii_case(b"data:") || trimmed_ascii.starts_with(b"event") {
        return parse_sse_lines(
            BufReader::new(std::io::Cursor::new(bytes)),
            secret,
            started,
            stats,
        );
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Ok(LlmProbeOutcome::NotJson);
    };
    let (has_tool_call, saw_choice, err) = inspect_llm_chunk(&value, secret);
    if let Some(err) = err {
        Ok(LlmProbeOutcome::StreamError(err))
    } else if has_tool_call {
        Ok(LlmProbeOutcome::ToolCall)
    } else if saw_choice {
        Ok(LlmProbeOutcome::MessageWithoutToolCall)
    } else {
        Ok(LlmProbeOutcome::InvalidFormat)
    }
}

/// 内置的一段短音频（1 秒、16 kHz、16 位单声道的低音量 440 Hz 正弦波 WAV）。
pub fn test_wav() -> Vec<u8> {
    let rate: u32 = 16_000;
    let samples = rate as usize;
    let data_len = (samples * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // 单声道
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for index in 0..samples {
        let t = index as f64 / rate as f64;
        let value = ((t * 440.0 * std::f64::consts::TAU).sin() * 1200.0) as i16;
        wav.extend_from_slice(&value.to_le_bytes());
    }
    wav
}

fn multipart_body(boundary: &str, model: &str, wav: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(wav.len() + 512);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"moss-test.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(wav);
    body.extend_from_slice(
        format!(
            "\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{model}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\nzh\r\n--{boundary}--\r\n"
        )
        .as_bytes(),
    );
    body
}

fn with_auth(
    builder: reqwest::blocking::RequestBuilder,
    api_key: &str,
) -> reqwest::blocking::RequestBuilder {
    if api_key.is_empty() {
        builder
    } else {
        builder.bearer_auth(api_key)
    }
}

fn with_openai_compat(
    builder: reqwest::blocking::RequestBuilder,
    url: &str,
    api_key: &str,
) -> reqwest::blocking::RequestBuilder {
    let builder = with_auth(builder, api_key);
    if is_cline_api_url(url) {
        builder
            .header("X-Response-Format", "openai")
            .header("HTTP-Referer", "https://cline.bot")
            .header("X-Title", "Cline")
            .header("X-IS-MULTIROOT", "false")
            .header("X-CLIENT-TYPE", "cline-desktop")
    } else {
        builder
    }
}

fn seconds(ms: u64) -> String {
    format!("{:.1} 秒", ms as f64 / 1000.0)
}

/// 分段计时与思考提示，附在大模型测试结论后面（空串表示没有可说的）。
fn llm_timing_text(stats: &ProbeStats, thinking_note: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(ms) = stats.headers_ms {
        parts.push(format!("首次响应 {}", seconds(ms)));
    }
    let thought_ms = match (
        stats.first_reasoning_ms,
        stats.last_reasoning_ms.or(stats.tool_call_ms),
    ) {
        (Some(first), Some(last)) => Some(last.saturating_sub(first)),
        _ => None,
    };
    if let Some(ms) = thought_ms {
        parts.push(format!("先思考约 {}", seconds(ms.max(100))));
    }
    if let Some(ms) = stats.tool_call_ms {
        parts.push(format!("工具调用 {}", seconds(ms)));
    }
    let mut text = if parts.is_empty() {
        String::new()
    } else {
        format!("；{}", parts.join("，"))
    };
    if thought_ms.is_some() {
        text.push_str(match thinking_note {
            Some("applied") => "。已请求关闭思考，但这个模型仍会先思考（推理专用模型关不掉），每轮对话都要多等这么久，建议换非思考模型",
            _ => "。这是思考型模型，每轮对话都要多等这么久；“对话体验”里的快速回答会对常见服务商自动关闭思考，这家不支持时建议换非思考模型",
        });
    } else if thinking_note == Some("unsupported") {
        text.push_str("。这个服务不认关闭思考参数，已按默认方式测试");
    }
    text
}

/// 执行一次测试连接。密钥只在本函数内使用，返回值不含密钥。
pub fn test_section(resolved: &ResolvedSection) -> TestResult {
    test_section_with(resolved, None)
}

/// 同 [`test_section`]；大模型分区可附带 `thinking_off`（“快速回答”的关闭思考参数，由调用方按服务商给出）。
/// 服务返回 400 / 422 时去掉参数重测一次，结果 `thinking_off = "unsupported"`。
pub fn test_section_with(
    resolved: &ResolvedSection,
    thinking_off: Option<&serde_json::Map<String, serde_json::Value>>,
) -> TestResult {
    let started = Instant::now();
    let section = resolved.section;
    let request_url = match section {
        Section::Llm => format!("{}/chat/completions", resolved.url),
        _ => resolved.url.clone(),
    };
    let finish = |ok: bool, http_status: Option<u16>, detail: String| {
        let detail = if resolved.api_key.is_empty() {
            detail
        } else {
            detail.replace(&resolved.api_key, "***")
        };
        TestResult {
            section,
            ok,
            elapsed_ms: started.elapsed().as_millis() as u64,
            http_status,
            final_url: resolved.url.clone(),
            detail,
            audio_data_url: None,
            thinking_off: None,
        }
    };
    let client = match client() {
        Ok(client) => client,
        Err(detail) => return finish(false, None, detail),
    };
    let llm_body = |extra: Option<&serde_json::Map<String, serde_json::Value>>| {
        let mut body = llm_request_body(&resolved.model);
        if let (Some(extra), Some(map)) = (extra, body.as_object_mut()) {
            for (key, value) in extra {
                map.insert(key.clone(), value.clone());
            }
        }
        body
    };
    let thinking_off = if section == Section::Llm {
        thinking_off
    } else {
        None
    };
    let mut thinking_note = thinking_off.map(|_| "applied");
    let request = match section {
        Section::Llm => {
            with_openai_compat(client.post(&request_url), &request_url, &resolved.api_key)
                .json(&llm_body(thinking_off))
        }
        Section::Asr => {
            let boundary = format!(
                "moss-voice-test-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_nanos())
                    .unwrap_or(0)
            );
            with_auth(client.post(&request_url), &resolved.api_key)
                .header(
                    "Content-Type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(multipart_body(&boundary, &resolved.model, &test_wav()))
        }
        Section::Tts => {
            with_auth(client.post(&request_url), &resolved.api_key).json(&serde_json::json!({
                "model": resolved.model,
                "input": "你好，我是 MOSS。",
                "voice": resolved.voice,
                "speed": resolved.speed,
                "response_format": "mp3"
            }))
        }
    };
    let mut response = match request.send() {
        Ok(response) => response,
        Err(error) => return finish(false, None, describe_send_error(&error)),
    };
    if thinking_off.is_some() && matches!(response.status().as_u16(), 400 | 422) {
        // 服务不认“关闭思考”参数：去掉后按默认方式重测一次
        let retry = with_openai_compat(client.post(&request_url), &request_url, &resolved.api_key)
            .json(&llm_body(None))
            .send();
        response = match retry {
            Ok(response) => response,
            Err(error) => return finish(false, None, describe_send_error(&error)),
        };
        if response.status().is_success() {
            thinking_note = Some("unsupported");
        } else {
            thinking_note = None;
        }
    }
    let headers_ms = started.elapsed().as_millis() as u64;
    let status = response.status();
    let code = status.as_u16();
    if status.is_redirection() {
        return finish(
            false,
            Some(code),
            format!("服务器返回重定向（HTTP {code}），按规则不跟随，请填写最终地址"),
        );
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !status.is_success() {
        let bytes = match read_limited(response) {
            Ok(bytes) => bytes,
            Err(detail) => return finish(false, Some(code), detail),
        };
        let mut detail =
            http_error_detail_for_url(code, &bytes, Some(&resolved.api_key), Some(&request_url));
        if section == Section::Llm
            && resolved
                .model
                .eq_ignore_ascii_case("decision-model-preview")
        {
            detail.push_str("（decision-model-preview 为千问 System One 路由模型，不能作为对话大模型，请改选 qwen3.8-flash、qwen3.7-plus 等对话模型）");
        }
        return finish(false, Some(code), detail);
    }
    if section == Section::Llm {
        let mut stats = ProbeStats {
            headers_ms: Some(headers_ms),
            ..ProbeStats::default()
        };
        let outcome = probe_llm_response(
            response,
            &content_type,
            Some(&resolved.api_key),
            started,
            &mut stats,
        );
        let timing = llm_timing_text(&stats, thinking_note);
        let mut result = match outcome {
            Ok(LlmProbeOutcome::ToolCall) => finish(
                true,
                Some(code),
                format!("连接成功，模型返回了工具调用（tool_calls）{timing}"),
            ),
            Ok(LlmProbeOutcome::MessageWithoutToolCall) => finish(
                false,
                Some(code),
                format!(
                    "连接成功，但模型没有返回工具调用；MOSS 的工具需要支持函数调用的模型{timing}"
                ),
            ),
            Ok(LlmProbeOutcome::StreamError(err)) => {
                finish(false, Some(code), format!("模型流式响应报错：{err}"))
            }
            Ok(LlmProbeOutcome::InvalidFormat) => {
                finish(false, Some(code), "返回格式不是 chat/completions".into())
            }
            Ok(LlmProbeOutcome::NotJson) => finish(
                false,
                Some(code),
                "返回的不是 JSON（地址可能不是 OpenAI 兼容接口）".into(),
            ),
            Err(detail) => finish(false, Some(code), detail),
        };
        result.thinking_off = thinking_note.map(str::to_owned);
        return result;
    }
    let bytes = match read_limited(response) {
        Ok(bytes) => bytes,
        Err(detail) => return finish(false, Some(code), detail),
    };
    match section {
        Section::Llm => unreachable!(),
        Section::Asr => {
            let value: Option<serde_json::Value> = serde_json::from_slice(&bytes).ok();
            match value.as_ref().and_then(|value| value.get("text")) {
                Some(serde_json::Value::String(_)) => {
                    finish(true, Some(code), "连接成功，识别接口已返回结果".into())
                }
                _ => finish(
                    false,
                    Some(code),
                    "返回中没有 text 字段（地址可能不是 /audio/transcriptions）".into(),
                ),
            }
        }
        Section::Tts => {
            let looks_json = content_type.contains("json") || bytes.first() == Some(&b'{');
            if bytes.is_empty() || looks_json {
                finish(
                    false,
                    Some(code),
                    "没有返回音频数据（地址可能不是 /audio/speech）".into(),
                )
            } else {
                let mut res = finish(
                    true,
                    Some(code),
                    format!("连接成功，合成了 {} 字节音频", bytes.len()),
                );
                res.audio_data_url = Some(audio_data_url(&bytes, &content_type));
                res
            }
        }
    }
}

fn push_unique_section(list: &mut Vec<Section>, section: Section) {
    if !list.contains(&section) {
        list.push(section);
    }
}

fn extract_item_sections(item: &serde_json::Value) -> Option<Vec<Section>> {
    let obj = item.as_object()?;
    let mut sections = Vec::new();
    let mut explicit_non_voice = false;

    if let Some(endpoints) = obj
        .get("supported_endpoints")
        .and_then(serde_json::Value::as_array)
    {
        for ep in endpoints.iter().filter_map(serde_json::Value::as_str) {
            let lower = ep.to_ascii_lowercase();
            if lower.contains("chat/completions")
                || lower.contains("/responses")
                || lower.contains("/messages")
            {
                push_unique_section(&mut sections, Section::Llm);
            }
            if lower.contains("audio/transcriptions") {
                push_unique_section(&mut sections, Section::Asr);
            }
            if lower.contains("audio/speech") {
                push_unique_section(&mut sections, Section::Tts);
            }
        }
    }

    for key in ["sub_type", "type", "task", "pipeline_tag", "domain", "kind"] {
        if let Some(val) = obj.get(key).and_then(serde_json::Value::as_str) {
            let lower = val.trim().to_ascii_lowercase();
            match lower.as_str() {
                "asr"
                | "stt"
                | "speech-to-text"
                | "automatic-speech-recognition"
                | "audio-transcriptions" => {
                    push_unique_section(&mut sections, Section::Asr);
                }
                "tts" | "text-to-speech" | "audio-speech" => {
                    push_unique_section(&mut sections, Section::Tts);
                }
                "chat" | "llm" | "text-generation" | "conversational" => {
                    push_unique_section(&mut sections, Section::Llm);
                }
                "embedding" | "embeddings" | "rerank" | "reranker" | "text-to-image"
                | "image-to-image" | "text-to-video" | "moderation" | "image" | "video"
                | "decision" => {
                    explicit_non_voice = true;
                }
                _ => {}
            }
        }
    }

    let modality_list = |ptr: &str, alt_key: &str| -> Option<Vec<String>> {
        item.pointer(ptr)
            .or_else(|| obj.get(alt_key))
            .and_then(serde_json::Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .collect()
            })
    };
    if let (Some(ins), Some(outs)) = (
        modality_list("/modalities/input", "input_modalities"),
        modality_list("/modalities/output", "output_modalities"),
    ) {
        let has = |list: &[String], needle: &str| list.iter().any(|m| m.contains(needle));
        let in_text = has(&ins, "text");
        let out_text = has(&outs, "text");
        let in_audio = has(&ins, "audio");
        let out_audio = has(&outs, "audio");
        // 文本进、文本出（含能听音频 / 看图的多模态对话模型）且未被显式排除的归入 LLM；
        // 能听音频出文本的同时也留在 ASR、能出音频的同时也留在 TTS（与 n116 前一致，选过这类模型的人不用改成手填）
        if in_text && out_text && !explicit_non_voice {
            push_unique_section(&mut sections, Section::Llm);
        }
        if in_audio && out_text {
            push_unique_section(&mut sections, Section::Asr);
        }
        if out_audio {
            push_unique_section(&mut sections, Section::Tts);
        }
        if (has(&outs, "image") || has(&outs, "video")) && !out_text && !out_audio {
            explicit_non_voice = true;
        }
    }

    if let Some(modality) = item
        .pointer("/architecture/modality")
        .and_then(serde_json::Value::as_str)
    {
        let lower = modality.to_ascii_lowercase();
        if let Some((ins, outs)) = lower.split_once("->") {
            let in_text = ins.contains("text");
            let out_text = outs.contains("text");
            let in_audio = ins.contains("audio");
            let out_audio = outs.contains("audio");
            if in_text && out_text && !explicit_non_voice {
                push_unique_section(&mut sections, Section::Llm);
            }
            if in_audio && out_text {
                push_unique_section(&mut sections, Section::Asr);
            }
            if out_audio {
                push_unique_section(&mut sections, Section::Tts);
            }
            if (outs.contains("image") || outs.contains("video")) && !out_text && !out_audio {
                explicit_non_voice = true;
            }
        }
    }

    if !sections.is_empty() {
        Some(sections)
    } else if explicit_non_voice {
        Some(Vec::new())
    } else {
        None
    }
}

fn extract_models_and_sections(
    value: &serde_json::Value,
) -> Option<(
    Vec<String>,
    std::collections::BTreeMap<String, Vec<Section>>,
)> {
    let items = value
        .get("data")
        .and_then(serde_json::Value::as_array)
        .or_else(|| value.get("models").and_then(serde_json::Value::as_array))
        .or_else(|| {
            value
                .pointer("/data/data")
                .and_then(serde_json::Value::as_array)
        })
        .or_else(|| {
            value
                .pointer("/data/models")
                .and_then(serde_json::Value::as_array)
        })
        .or_else(|| value.as_array())?;
    let mut seen = std::collections::HashSet::new();
    let mut models = Vec::new();
    let mut model_sections = std::collections::BTreeMap::new();
    for item in items {
        let raw = item
            .as_str()
            .or_else(|| item.get("id").and_then(serde_json::Value::as_str))
            .or_else(|| item.get("name").and_then(serde_json::Value::as_str));
        let Some(raw) = raw else { continue };
        let id = raw.trim();
        if id.is_empty() || id.chars().count() > 256 || id.chars().any(char::is_control) {
            continue;
        }
        if let Some(secs) = extract_item_sections(item) {
            model_sections.insert(id.to_owned(), secs);
        }
        if seen.insert(id.to_owned()) {
            models.push(id.to_owned());
            if models.len() >= MAX_MODELS_COUNT {
                break;
            }
        }
    }
    Some((models, model_sections))
}

fn prepend_preset_models(presets: &[&str], remote: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut merged = Vec::with_capacity(presets.len() + remote.len());
    for preset in presets {
        if seen.insert((*preset).to_owned()) {
            merged.push((*preset).to_owned());
        }
    }
    for model in remote {
        if merged.len() >= MAX_MODELS_COUNT {
            break;
        }
        if seen.insert(model.clone()) {
            merged.push(model);
        }
    }
    merged
}

/// 为 Cline 大模型列表置顶补齐 `cline-pass/` 订阅模型与 `cline-free/` 免费模型 ID 并去重
/// （对齐 `yetone/magpie` `internal/provider/cline.go`）。
pub fn prepend_cline_pass_models(remote: Vec<String>) -> Vec<String> {
    let mut presets = Vec::with_capacity(CLINE_PASS_MODELS.len() + CLINE_FREE_MODELS.len());
    presets.extend_from_slice(&CLINE_PASS_MODELS);
    presets.extend_from_slice(&CLINE_FREE_MODELS);
    prepend_preset_models(&presets, remote)
}

fn unversioned_v1_models_fallback(models_url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(models_url).ok()?;
    if parsed.path() == "/models" && parsed.query().is_none() && parsed.fragment().is_none() {
        let base = models_url.strip_suffix("/models")?;
        Some(format!("{base}/v1/models"))
    } else {
        None
    }
}

fn paginated_models_url(base_models_url: &str, after_id: &str) -> Option<String> {
    let mut parsed = reqwest::Url::parse(base_models_url).ok()?;
    let preserved: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(k, _)| k != "limit" && k != "after_id")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    {
        let mut pairs = parsed.query_pairs_mut();
        pairs.clear();
        for (k, v) in preserved {
            pairs.append_pair(&k, &v);
        }
        pairs
            .append_pair("limit", "1000")
            .append_pair("after_id", after_id);
    }
    Some(parsed.into())
}

/// 规范化 Jev 决策服务地址：留空或仅填裸域名使用 `/api/alpha/decisions`（OpenRouter 官方路径）；
/// 支持填写 `https://.../api/v1` 或 `https://.../v1` 自动补全为 `.../decisions`（非回环禁止明文 HTTP 或内嵌账号密码）。
pub fn normalize_jev_decisions_url(raw: &str) -> Result<String, String> {
    let cleaned = clean_url_input(raw);
    if cleaned.is_empty() {
        return Ok(DEFAULT_JEV_DECISIONS_URL.to_owned());
    }
    validate_http_url(&cleaned)?;
    let parsed = reqwest::Url::parse(&cleaned).map_err(|_| "Jev 地址格式不正确".to_owned())?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("Jev 地址不能包含账号密码、查询参数或 # 片段".into());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "Jev 地址缺少主机名".to_owned())?
        .to_ascii_lowercase();
    let is_loopback = matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]" | "::1");
    if parsed.scheme() == "http" && !is_loopback {
        return Err(
            "云端 Jev 地址必须使用 https://（仅本机 127.0.0.1 / localhost 允许 http://）".into(),
        );
    }
    let trimmed = cleaned.trim_end_matches('/');
    if trimmed.ends_with("/decisions") || trimmed.ends_with("/systemone") {
        return Ok(trimmed.to_owned());
    }
    for suffix in ["/chat/completions", "/models"] {
        if let Some(base) = trimmed.strip_suffix(suffix) {
            return Ok(format!("{}/decisions", base.trim_end_matches('/')));
        }
    }
    if parsed.path() == "/" || parsed.path().is_empty() {
        return Ok(format!("{trimmed}/api/alpha/decisions"));
    }
    Ok(format!("{trimmed}/decisions"))
}

/// 由规范化后的 Jev 决策端点推导 `/models` 查询地址（OpenRouter `/api/alpha/decisions` 对应 `/api/v1/models`）。
pub fn jev_models_list_url(decisions_url: &str) -> String {
    let trimmed = decisions_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return DEFAULT_OPENROUTER_MODELS_URL.to_owned();
    }
    if let Some(base) = trimmed.strip_suffix("/api/alpha/decisions") {
        format!("{}/api/v1/models", base.trim_end_matches('/'))
    } else if let Some(base) = trimmed.strip_suffix("/decisions") {
        format!("{base}/models")
    } else if let Some(base) = trimmed.strip_suffix("/systemone") {
        format!("{base}/models")
    } else {
        let list = models_list_url(trimmed);
        if list.is_empty() {
            DEFAULT_OPENROUTER_MODELS_URL.to_owned()
        } else {
            list
        }
    }
}

/// 测试 OpenRouter Decisions（Jev）连接；密钥只在本函数内使用，结果绝不回显密钥。
pub fn test_jev_decisions(endpoint: &str, api_key: &str, model: &str) -> serde_json::Value {
    let started = Instant::now();
    let api_key = api_key.trim();
    let finish = |ok: bool, http_status: Option<u16>, detail: String| {
        let detail = if api_key.is_empty() {
            detail
        } else {
            detail.replace(api_key, "***")
        };
        serde_json::json!({
            "section": "jev",
            "ok": ok,
            "elapsed_ms": started.elapsed().as_millis() as u64,
            "http_status": http_status,
            "final_url": endpoint,
            "detail": detail,
        })
    };
    let model = match crate::settings::validate_jev_model(model) {
        Ok(m) => m,
        Err(err) => return finish(false, None, err),
    };
    let is_local = crate::settings::is_local_jev_model(&model);
    if !is_local && api_key.is_empty() {
        return finish(false, None, "请先填写 OpenRouter API Key".into());
    }
    let client = match client() {
        Ok(c) => c,
        Err(detail) => return finish(false, None, detail),
    };
    let wire_model = if is_local {
        crate::settings::local_jev_upstream_model_name(&model)
    } else {
        model.as_str()
    };
    let payload = serde_json::json!({
        "model": wire_model,
        "state": { "utterance": "检查激光雕刻机连接状态" },
        "questions": {
            "probe": {
                "type": "noul",
                "instructions": "Does state.utterance explicitly ask to check laser machine connection status in this turn?"
            }
        }
    });
    let response = match with_auth(client.post(endpoint), api_key)
        .json(&payload)
        .send()
    {
        Ok(resp) => resp,
        Err(err) => return finish(false, None, describe_send_error(&err)),
    };
    let status = response.status();
    let code = status.as_u16();
    if status.is_redirection() {
        return finish(
            false,
            Some(code),
            format!("服务器返回重定向（HTTP {code}），按规则不跟随"),
        );
    }
    let bytes = match read_limited(response) {
        Ok(b) => b,
        Err(detail) => return finish(false, Some(code), detail),
    };
    if !status.is_success() {
        return finish(
            false,
            Some(code),
            http_error_detail(code, &bytes, Some(api_key)),
        );
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return finish(false, Some(code), "返回的不是合法 JSON".into());
    };
    if let Some(err_msg) = value
        .pointer("/error/message")
        .and_then(serde_json::Value::as_str)
    {
        return finish(
            false,
            Some(code),
            format!(
                "服务返回错误：{}",
                sanitize_and_bound_error_text(err_msg, Some(api_key))
            ),
        );
    }
    let noul_ok = value
        .pointer("/answers/probe")
        .and_then(serde_json::Value::as_object)
        .is_some_and(|obj| {
            obj.get("type").and_then(serde_json::Value::as_str) == Some("noul")
                && obj
                    .get("noul")
                    .and_then(serde_json::Value::as_f64)
                    .is_some_and(|n| n.is_finite() && (0.0..=1.0).contains(&n))
        });
    if noul_ok {
        finish(
            true,
            Some(code),
            format!("连接成功，Decisions 接口返回 noul 决策（{model}）"),
        )
    } else {
        finish(
            false,
            Some(code),
            "返回缺少 answers.probe.noul 字段（请确认该模型支持 OpenRouter Decisions 接口）".into(),
        )
    }
}

/// 返回可选 Jev 决策模型列表：内置预设 `typesafe/jev-1.14` / `1.13`，若有密钥则顺手合并在线新发的 `typesafe/jev-*`。
pub fn list_jev_models(models_url: &str, api_key: Option<&str>) -> serde_json::Value {
    let started = Instant::now();
    let mut seen = std::collections::HashSet::new();
    let mut merged: Vec<String> = BUILTIN_JEV_MODELS
        .iter()
        .filter(|m| seen.insert((**m).to_owned()))
        .map(|m| (*m).to_owned())
        .collect();
    let key = api_key.map(str::trim).unwrap_or("");
    let mut detail =
        "已列出内置常用 Jev 决策模型（也可直接手填新的 typesafe/jev-* 版本）".to_owned();
    let mut http_status = None;
    if !key.is_empty()
        && let Ok(client) = client()
        && let Ok(resp) = with_auth(
            client
                .get(models_url)
                .header(reqwest::header::ACCEPT, "application/json")
                .timeout(LIST_TIMEOUT),
            key,
        )
        .send()
    {
        http_status = Some(resp.status().as_u16());
        if resp.status().is_success()
            && let Ok(bytes) = read_limited_bytes(resp, MAX_MODELS_RESPONSE_BYTES)
            && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && let Some((remote, _)) = extract_models_and_sections(&val)
        {
            let mut remote_jev: Vec<String> = remote
                .into_iter()
                .filter(|id| crate::settings::validate_jev_model(id).is_ok())
                .collect();
            remote_jev.sort_by(|a, b| b.cmp(a));
            let mut next = Vec::new();
            let mut local_seen = std::collections::HashSet::new();
            for item in remote_jev.into_iter().chain(merged.iter().cloned()) {
                if local_seen.insert(item.clone()) {
                    next.push(item);
                }
            }
            merged = next;
            detail = format!("已同步 OpenRouter 可用 Jev 模型（共 {} 个）", merged.len());
        }
    }
    serde_json::json!({
        "section": "jev",
        "ok": true,
        "elapsed_ms": started.elapsed().as_millis() as u64,
        "http_status": http_status,
        "models": merged,
        "detail": detail,
    })
}

/// 读取服务商支持的全部模型列表（不做用途硬过滤，密钥只在本函数内使用且不回显）。
pub fn list_models(resolved: &ResolvedListRequest) -> ModelsListResult {
    let started = Instant::now();
    let section = resolved.section;
    let v1_hint = std::cell::OnceCell::<String>::new();
    let finish = |ok: bool,
                  http_status: Option<u16>,
                  models: Vec<String>,
                  model_sections: std::collections::BTreeMap<String, Vec<Section>>,
                  detail: String| {
        let suggested_url = v1_hint.get().filter(|_| ok).cloned();
        let detail = match &suggested_url {
            Some(url) => format!("{detail}；这个服务的接口在 /v1 下，对话也要用 {url}"),
            None => detail,
        };
        let detail = if resolved.api_key.is_empty() {
            detail
        } else {
            detail.replace(&resolved.api_key, "***")
        };
        ModelsListResult {
            section,
            ok,
            elapsed_ms: started.elapsed().as_millis() as u64,
            http_status,
            models,
            model_sections,
            detail,
            suggested_url,
        }
    };
    if resolved.kind == ProviderKind::Doubao {
        let presets: Vec<String> = match section {
            Section::Asr => DOUBAO_ASR_RESOURCES
                .iter()
                .map(|item| (*item).to_owned())
                .collect(),
            Section::Tts => DOUBAO_TTS_RESOURCES
                .iter()
                .map(|item| (*item).to_owned())
                .collect(),
            Section::Llm => Vec::new(),
        };
        return finish(
            true,
            None,
            presets,
            std::collections::BTreeMap::new(),
            "豆包流式无在线列表接口，已列出常用资源 ID，也可按控制台手动填写".into(),
        );
    }
    if resolved.kind == ProviderKind::Dashscope {
        let presets: Vec<String> = DASHSCOPE_TTS_MODELS
            .iter()
            .map(|item| (*item).to_owned())
            .collect();
        return finish(
            true,
            None,
            presets,
            std::collections::BTreeMap::new(),
            "已列出千问 / 百炼支持流式语音合成与声音克隆的模型，也可手动填写其他模型名".into(),
        );
    }
    if resolved.kind == ProviderKind::Edge {
        let presets: Vec<String> = EDGE_TTS_VOICES
            .iter()
            .map(|item| (*item).to_owned())
            .collect();
        return finish(
            true,
            None,
            presets,
            std::collections::BTreeMap::new(),
            "微软 Edge 免费朗读接口无需模型名，已列出常用中文音色".into(),
        );
    }
    if resolved.kind == ProviderKind::GptSovits {
        let presets: Vec<String> = GPT_SOVITS_MODELS
            .iter()
            .map(|item| (*item).to_owned())
            .collect();
        return finish(
            true,
            None,
            presets,
            std::collections::BTreeMap::new(),
            "已列出支持的自建克隆引擎（GPT-SoVITS api_v2.py 与 IndexTTS 流式服务）".into(),
        );
    }
    let cline_llm = section == Section::Llm && is_cline_api_url(&resolved.url);
    let alibaba_plan_llm = section == Section::Llm && is_alibaba_token_plan_url(&resolved.url);
    let alibaba_llm = section == Section::Llm && is_alibaba_llm_url(&resolved.url);
    let ark_plan_llm = section == Section::Llm && is_ark_plan_url(&resolved.url);
    let ark_llm = section == Section::Llm && is_ark_llm_url(&resolved.url);
    let plan_fallback = |code: Option<u16>| -> Option<ModelsListResult> {
        if cline_llm {
            return Some(finish(
                true,
                code,
                prepend_cline_pass_models(Vec::new()),
                std::collections::BTreeMap::new(),
                "Cline 在线列表不可用，已列出 ClinePass 订阅模型（也可手动输入其他模型名）".into(),
            ));
        }
        if alibaba_plan_llm {
            return Some(finish(
                true,
                code,
                prepend_preset_models(&ALIBABA_TOKEN_PLAN_MODELS, Vec::new()),
                std::collections::BTreeMap::new(),
                "已列出 Token Plan 套餐可用模型（也可手动输入其他模型名）".into(),
            ));
        }
        if ark_plan_llm {
            return Some(finish(
                true,
                code,
                prepend_preset_models(&ARK_PLAN_MODELS, Vec::new()),
                std::collections::BTreeMap::new(),
                "已列出火山方舟套餐可用模型（也可手动输入其他模型名）".into(),
            ));
        }
        if ark_llm {
            return Some(finish(
                true,
                code,
                prepend_preset_models(&ARK_LLM_PRESET_MODELS, Vec::new()),
                std::collections::BTreeMap::new(),
                "已列出火山方舟常用预设模型（也可手动输入其他模型名或接入点 ID）".into(),
            ));
        }
        None
    };
    let client = match client() {
        Ok(client) => client,
        Err(detail) => {
            return finish(
                false,
                None,
                Vec::new(),
                std::collections::BTreeMap::new(),
                detail,
            );
        }
    };
    let fetch_page = |target_url: &str, timeout: Duration| {
        with_openai_compat(
            client
                .get(target_url)
                .header(reqwest::header::ACCEPT, "application/json")
                .timeout(timeout),
            target_url,
            &resolved.api_key,
        )
        .send()
    };
    let mut active_url = resolved.url.clone();
    let mut response = match fetch_page(&active_url, LIST_TIMEOUT) {
        Ok(response) => response,
        Err(error) => {
            return finish(
                false,
                None,
                Vec::new(),
                std::collections::BTreeMap::new(),
                describe_send_error(&error),
            );
        }
    };
    if response.status().as_u16() == 404
        && let Some(remaining) = LIST_TIMEOUT
            .checked_sub(started.elapsed())
            .filter(|d| !d.is_zero())
        && let Some(v1_url) = unversioned_v1_models_fallback(&active_url)
        && let Ok(retry_resp) = fetch_page(&v1_url, remaining)
        && retry_resp.status().is_success()
    {
        if let Some(base) = v1_url.strip_suffix("/models") {
            let _ = v1_hint.set(base.to_owned());
        }
        active_url = v1_url;
        response = retry_resp;
    }
    let status = response.status();
    let code = status.as_u16();
    if status.is_redirection() {
        return finish(
            false,
            Some(code),
            Vec::new(),
            std::collections::BTreeMap::new(),
            format!("服务器返回重定向（HTTP {code}），按规则不跟随，请填写最终地址"),
        );
    }
    let bytes = match read_limited_bytes(response, MAX_MODELS_RESPONSE_BYTES) {
        Ok(bytes) => bytes,
        Err(detail) => {
            return finish(
                false,
                Some(code),
                Vec::new(),
                std::collections::BTreeMap::new(),
                detail,
            );
        }
    };
    if !status.is_success() {
        if code == 404
            && let Some(fallback) = plan_fallback(Some(code))
        {
            return fallback;
        }
        return finish(
            false,
            Some(code),
            Vec::new(),
            std::collections::BTreeMap::new(),
            http_error_detail_for_url(code, &bytes, Some(&resolved.api_key), Some(&active_url)),
        );
    }
    let value: serde_json::Value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(_) => {
            if let Some(fallback) = plan_fallback(Some(code)) {
                return fallback;
            }
            return finish(
                false,
                Some(code),
                Vec::new(),
                std::collections::BTreeMap::new(),
                "返回的不是 JSON（该地址可能不支持 /models 查询，可直接手动填写）".into(),
            );
        }
    };
    let Some((mut models, mut model_sections)) = extract_models_and_sections(&value) else {
        if let Some(fallback) = plan_fallback(Some(code)) {
            return fallback;
        }
        return finish(
            false,
            Some(code),
            Vec::new(),
            std::collections::BTreeMap::new(),
            "返回格式不是模型列表（该地址可能不支持 /models 查询，可直接手动填写）".into(),
        );
    };
    // OpenAI 分页兼容：当服务返回 `has_more: true` 与 `last_id` 时继续翻页补齐（对齐 magpie `fetchOpenAI`）
    let mut current_val = value;
    let mut seen_ids: std::collections::HashSet<String> = models.iter().cloned().collect();
    for _ in 1..MAX_MODELS_PAGES {
        if models.len() >= MAX_MODELS_COUNT {
            break;
        }
        let Some(remaining) = LIST_TIMEOUT
            .checked_sub(started.elapsed())
            .filter(|d| !d.is_zero())
        else {
            break;
        };
        if current_val
            .get("has_more")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
        {
            break;
        }
        let cursor = current_val
            .get("last_id")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| models.last().cloned());
        let Some(after_id) = cursor else { break };
        let Some(next_url) = paginated_models_url(&active_url, &after_id) else {
            break;
        };
        let Ok(page_resp) = fetch_page(&next_url, remaining) else {
            break;
        };
        if !page_resp.status().is_success() {
            break;
        }
        let Ok(page_bytes) = read_limited_bytes(page_resp, MAX_MODELS_RESPONSE_BYTES) else {
            break;
        };
        let Ok(page_val) = serde_json::from_slice::<serde_json::Value>(&page_bytes) else {
            break;
        };
        let Some((page_models, page_sections)) = extract_models_and_sections(&page_val) else {
            break;
        };
        let mut added = 0usize;
        for (k, v) in page_sections {
            model_sections.entry(k).or_insert(v);
        }
        for m in page_models {
            if models.len() >= MAX_MODELS_COUNT {
                break;
            }
            if seen_ids.insert(m.clone()) {
                models.push(m);
                added += 1;
            }
        }
        if added == 0 {
            break;
        }
        current_val = page_val;
    }
    if cline_llm {
        let models = prepend_cline_pass_models(models);
        let count = models.len();
        return finish(
            true,
            Some(code),
            models,
            model_sections,
            format!("已读取 {count} 个模型（ClinePass 订阅模型已置顶）"),
        );
    }
    if alibaba_plan_llm {
        let models = prepend_preset_models(&ALIBABA_TOKEN_PLAN_MODELS, models);
        let count = models.len();
        return finish(
            true,
            Some(code),
            models,
            model_sections,
            format!("已读取 {count} 个模型（Token Plan 套餐模型已置顶）"),
        );
    }
    if alibaba_llm {
        let models = prepend_preset_models(&DASHSCOPE_LLM_PRESET_MODELS, models);
        let count = models.len();
        return finish(
            true,
            Some(code),
            models,
            model_sections,
            format!("已读取 {count} 个模型（常用千问 / 百炼模型已置顶）"),
        );
    }
    if ark_plan_llm {
        let models = prepend_preset_models(&ARK_PLAN_MODELS, models);
        let count = models.len();
        return finish(
            true,
            Some(code),
            models,
            model_sections,
            format!("已读取 {count} 个模型（方舟套餐模型已置顶）"),
        );
    }
    if ark_llm {
        let models = prepend_preset_models(&ARK_LLM_PRESET_MODELS, models);
        let count = models.len();
        return finish(
            true,
            Some(code),
            models,
            model_sections,
            format!("已读取 {count} 个模型（常用火山方舟模型已置顶）"),
        );
    }
    if models.is_empty() {
        finish(
            true,
            Some(code),
            models,
            model_sections,
            "接口返回了空列表，请直接手动填写模型名".into(),
        )
    } else {
        let count = models.len();
        finish(
            true,
            Some(code),
            models,
            model_sections,
            format!("已读取 {count} 个模型"),
        )
    }
}

#[cfg(test)]
pub(crate) mod fake_http {
    //! 测试用的一次性 HTTP 服务：记录收到的请求并返回给定响应。
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    pub struct Received {
        pub head: String,
        pub body: Vec<u8>,
    }

    pub fn serve_once(
        status_line: &'static str,
        headers: &'static str,
        body: Vec<u8>,
    ) -> (String, mpsc::Receiver<Received>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 8192];
            let (head_end, length) = loop {
                let read = stream.read(&mut chunk).unwrap_or(0);
                if read == 0 {
                    return;
                }
                buffer.extend_from_slice(&chunk[..read]);
                if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buffer[..pos]).to_string();
                    let length = head
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    break (pos + 4, length);
                }
            };
            while buffer.len() < head_end + length {
                let read = stream.read(&mut chunk).unwrap_or(0);
                if read == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..read]);
            }
            let head = String::from_utf8_lossy(&buffer[..head_end]).to_string();
            let request_body = buffer[head_end..].to_vec();
            let response = format!(
                "{status_line}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.write_all(&body);
            let _ = tx.send(Received {
                head,
                body: request_body,
            });
        });
        (format!("http://127.0.0.1:{port}"), rx)
    }
}

#[cfg(test)]
mod tests {
    use super::fake_http::serve_once;
    use super::*;

    fn input(url: &str, key: &str, model: &str) -> SectionInput {
        SectionInput {
            url: url.into(),
            api_key: key.into(),
            model: model.into(),
            ..Default::default()
        }
    }

    #[test]
    fn urls_are_normalized_to_final_values() {
        assert_eq!(llm_base_url(" https://h/v1/ "), "https://h/v1");
        assert_eq!(
            llm_base_url("https://h/v1/chat/completions"),
            "https://h/v1"
        );
        assert_eq!(
            asr_full_url("https://h/v1"),
            "https://h/v1/audio/transcriptions"
        );
        assert_eq!(
            asr_full_url("https://h/v1/audio/transcriptions/"),
            "https://h/v1/audio/transcriptions"
        );
        assert_eq!(tts_full_url("https://h/v1/"), "https://h/v1/audio/speech");
        assert_eq!(
            tts_full_url("https://h/v1/audio/speech"),
            "https://h/v1/audio/speech"
        );
    }

    #[test]
    fn resolve_validates_and_blank_means_unchanged() {
        assert_eq!(
            resolve(Section::Llm, &SectionInput::default()).unwrap(),
            None
        );
        assert!(resolve(Section::Llm, &input("ftp://h", "k", "m")).is_err());
        assert!(resolve(Section::Llm, &input("https://h/v1", "k", "")).is_err());
        assert!(resolve(Section::Llm, &input("https://<host>/v1", "k", "m")).is_err());
        let tts = SectionInput {
            voice: String::new(),
            ..input("https://h/v1", "k", "tts-1")
        };
        assert!(resolve(Section::Tts, &tts).unwrap_err().contains("音色"));
        let tts = SectionInput {
            voice: "alloy".into(),
            speed: Some(9.0),
            ..input("https://h/v1", "k", "tts-1")
        };
        assert!(resolve(Section::Tts, &tts).unwrap_err().contains("语速"));
        let resolved = resolve(Section::Asr, &input("https://h/v1", " k ", "whisper-1"))
            .unwrap()
            .unwrap();
        assert_eq!(resolved.url, "https://h/v1/audio/transcriptions");
        assert_eq!(resolved.api_key, "k");
        // Debug 输出不含密钥
        let debug = format!(
            "{resolved:?} {:?}",
            input("https://h", "sk-secret-123", "m")
        );
        assert!(!debug.contains("sk-secret-123"), "{debug}");
    }

    #[test]
    fn llm_test_checks_tool_calls_and_sends_key_only_in_header() {
        let reply = br#"{"choices":[{"message":{"role":"assistant","tool_calls":[{"id":"1","type":"function","function":{"name":"get_time","arguments":"{}"}}]}}]}"#;
        let (base, rx) = serve_once(
            "HTTP/1.1 200 OK",
            "Content-Type: application/json\r\n",
            reply.to_vec(),
        );
        let resolved = resolve(
            Section::Llm,
            &input(&format!("{base}/v1"), "sk-fake-llm-key", "m1"),
        )
        .unwrap()
        .unwrap();
        let result = test_section(&resolved);
        assert!(result.ok, "{result:?}");
        assert_eq!(result.final_url, format!("{base}/v1"));
        let received = rx.recv().unwrap();
        assert!(
            received.head.starts_with("POST /v1/chat/completions"),
            "{}",
            received.head
        );
        assert!(
            received
                .head
                .to_ascii_lowercase()
                .contains("authorization: bearer sk-fake-llm-key")
        );
        let body: serde_json::Value = serde_json::from_slice(&received.body).unwrap();
        assert_eq!(body["model"], "m1");
        assert_eq!(body["tools"][0]["function"]["name"], "get_time");
        let shown = serde_json::to_string(&result).unwrap();
        assert!(!shown.contains("sk-fake-llm-key"));

        // 有回答但没有工具调用：不算通过
        let reply = br#"{"choices":[{"message":{"role":"assistant","content":"12:00"}}]}"#;
        let (base, _rx) = serve_once(
            "HTTP/1.1 200 OK",
            "Content-Type: application/json\r\n",
            reply.to_vec(),
        );
        let resolved = resolve(Section::Llm, &input(&base, "k", "m"))
            .unwrap()
            .unwrap();
        let result = test_section(&resolved);
        assert!(!result.ok);
        assert!(result.detail.contains("工具调用"), "{result:?}");
    }

    #[test]
    fn redirects_are_not_followed_and_auth_errors_are_explained() {
        let (base, _rx) = serve_once(
            "HTTP/1.1 302 Found",
            "Location: http://127.0.0.1:1/elsewhere\r\n",
            Vec::new(),
        );
        let resolved = resolve(
            Section::Tts,
            &SectionInput {
                voice: "alloy".into(),
                ..input(&base, "k", "tts-1")
            },
        )
        .unwrap()
        .unwrap();
        let result = test_section(&resolved);
        assert!(!result.ok);
        assert_eq!(result.http_status, Some(302));
        assert!(result.detail.contains("不跟随"), "{result:?}");

        let (base, _rx) = serve_once(
            "HTTP/1.1 401 Unauthorized",
            "Content-Type: application/json\r\n",
            br#"{"error":{"message":"Incorrect API key provided: sk-fake***"}}"#.to_vec(),
        );
        let resolved = resolve(Section::Llm, &input(&base, "sk-fake-key", "m"))
            .unwrap()
            .unwrap();
        let result = test_section(&resolved);
        assert!(!result.ok);
        assert!(result.detail.contains("鉴权失败"), "{result:?}");
        assert!(!result.detail.contains("sk-fake-key"));
    }

    #[test]
    fn asr_sends_multipart_audio_and_tts_expects_audio() {
        let (base, rx) = serve_once(
            "HTTP/1.1 200 OK",
            "Content-Type: application/json\r\n",
            br#"{"text":""}"#.to_vec(),
        );
        let resolved = resolve(Section::Asr, &input(&base, "k", "whisper-1"))
            .unwrap()
            .unwrap();
        let result = test_section(&resolved);
        assert!(result.ok, "{result:?}");
        let received = rx.recv().unwrap();
        assert!(
            received.head.starts_with("POST /audio/transcriptions"),
            "{}",
            received.head
        );
        assert!(received.head.contains("multipart/form-data; boundary="));
        let text = String::from_utf8_lossy(&received.body);
        assert!(
            text.contains("name=\"model\"")
                && text.contains("whisper-1")
                && text.contains("name=\"language\"")
                && text.contains("\r\n\r\nzh\r\n")
                && text.contains("RIFF")
        );

        let (base, rx) = serve_once(
            "HTTP/1.1 200 OK",
            "Content-Type: audio/mpeg\r\n",
            vec![0xFF, 0xFB, 0x90, 0x00, 1, 2, 3],
        );
        let tts = SectionInput {
            voice: "alloy".into(),
            speed: Some(1.2),
            ..input(&base, "k", "tts-1")
        };
        let result = test_section(&resolve(Section::Tts, &tts).unwrap().unwrap());
        assert!(result.ok, "{result:?}");
        let body: serde_json::Value = serde_json::from_slice(&rx.recv().unwrap().body).unwrap();
        assert_eq!(body["voice"], "alloy");
        assert_eq!(body["speed"], 1.2);

        let (base, _rx) = serve_once(
            "HTTP/1.1 200 OK",
            "Content-Type: application/json\r\n",
            br#"{"error":"x"}"#.to_vec(),
        );
        let tts = SectionInput {
            voice: "alloy".into(),
            ..input(&base, "k", "tts-1")
        };
        assert!(!test_section(&resolve(Section::Tts, &tts).unwrap().unwrap()).ok);
    }

    #[test]
    fn doubao_is_only_for_builtin_asr_and_tts() {
        let doubao = |url: &str, model: &str| SectionInput {
            kind: ProviderKind::Doubao,
            ..input(url, "k", model)
        };
        // 外部服务端链路不接受豆包
        assert!(
            resolve(Section::Asr, &doubao("", ""))
                .unwrap_err()
                .contains("外部服务端")
        );
        assert!(
            resolve_builtin(Section::Llm, &doubao("", ""))
                .unwrap_err()
                .contains("OpenAI 兼容")
        );
        // 地址与资源 ID 留空用默认值
        let asr = resolve_builtin(Section::Asr, &doubao("", ""))
            .unwrap()
            .unwrap();
        assert_eq!(
            (asr.kind, asr.url.as_str(), asr.model.as_str()),
            (ProviderKind::Doubao, DOUBAO_ASR_URL, DOUBAO_ASR_RESOURCE)
        );
        let custom = resolve_builtin(
            Section::Asr,
            &doubao(
                "wss://h/api/v3/sauc/bigmodel/",
                "volc.seedasr.sauc.duration",
            ),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            (custom.url.as_str(), custom.model.as_str()),
            ("wss://h/api/v3/sauc/bigmodel", "volc.seedasr.sauc.duration")
        );
        assert!(
            resolve_builtin(Section::Asr, &doubao("https://h", ""))
                .unwrap_err()
                .contains("wss://")
        );
        // 合成：音色必填，语速 0.5 ~ 2.0
        assert!(
            resolve_builtin(Section::Tts, &doubao("", ""))
                .unwrap_err()
                .contains("音色")
        );
        let tts = SectionInput {
            voice: "zh_female_test".into(),
            speed: Some(1.5),
            ..doubao("", "")
        };
        let resolved = resolve_builtin(Section::Tts, &tts).unwrap().unwrap();
        assert_eq!(
            (
                resolved.url.as_str(),
                resolved.model.as_str(),
                resolved.speed
            ),
            (DOUBAO_TTS_URL, DOUBAO_TTS_RESOURCE, 1.5)
        );
        assert!(
            resolve_builtin(
                Section::Tts,
                &SectionInput {
                    speed: Some(3.0),
                    ..tts.clone()
                }
            )
            .unwrap_err()
            .contains("0.5")
        );
        // 接口类型参与“测试通过的就是保存的”比对
        let openai = resolve_builtin(
            Section::Tts,
            &SectionInput {
                kind: ProviderKind::Openai,
                url: "https://h/v1".into(),
                model: "tts-1".into(),
                ..tts
            },
        )
        .unwrap()
        .unwrap();
        assert_ne!(openai.fingerprint(), resolved.fingerprint());
        // 旧版输入没有 kind：按 OpenAI 兼容处理
        let legacy: SectionInput =
            serde_json::from_str(r#"{"url":"https://h/v1","model":"m"}"#).unwrap();
        assert_eq!(legacy.kind, ProviderKind::Openai);
    }

    #[test]
    fn unreachable_address_reports_without_url() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let resolved = resolve(
            Section::Llm,
            &input(&format!("http://127.0.0.1:{port}/v1?key=abc"), "k", "m"),
        )
        .unwrap()
        .unwrap();
        let result = test_section(&resolved);
        assert!(!result.ok);
        assert!(!result.detail.contains("key=abc"), "{result:?}");
    }

    #[test]
    fn test_wav_is_a_valid_one_second_pcm_file() {
        let wav = test_wav();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + 32_000);
    }

    #[test]
    fn list_models_normalizes_section_urls_deduplicates_and_hides_secrets() {
        assert_eq!(models_list_url(" https://h/v1/ "), "https://h/v1/models");
        assert_eq!(
            models_list_url("https://h/v1/chat/completions"),
            "https://h/v1/models"
        );
        assert_eq!(
            models_list_url("https://h/v1/audio/transcriptions/"),
            "https://h/v1/models"
        );
        assert_eq!(
            models_list_url("https://h/v1/audio/speech"),
            "https://h/v1/models"
        );
        assert_eq!(
            models_list_url("https://h/v1/models/"),
            "https://h/v1/models"
        );

        // 不要求提前填模型名或音色
        let asr_input = SectionInput {
            url: "https://h/v1/audio/transcriptions".into(),
            api_key: "sk-list-secret".into(),
            ..Default::default()
        };
        let req = resolve_list_request(Section::Asr, &asr_input).unwrap();
        assert_eq!(req.url, "https://h/v1/models");
        assert!(!format!("{req:?}").contains("sk-list-secret"));

        let reply = br#"{"object":"list","data":[{"id":"Qwen/Qwen2.5-7B-Instruct","type":"text","sub_type":"chat"},{"id":"FunAudioLLM/SenseVoiceSmall","type":"audio","sub_type":"asr"},{"id":"Qwen/Qwen2.5-7B-Instruct"},{"id":"  "},{"id":"bad\nname"},{"id":"MOSS/TTS-1","supported_endpoints":["/v1/audio/speech"]}]}"#;
        let (base, rx) = serve_once(
            "HTTP/1.1 200 OK",
            "Content-Type: application/json\r\n",
            reply.to_vec(),
        );
        let req = resolve_list_request(
            Section::Asr,
            &input(
                &format!("{base}/v1/audio/transcriptions"),
                "sk-list-secret",
                "",
            ),
        )
        .unwrap();
        let result = list_models(&req);
        assert!(result.ok, "{result:?}");
        assert_eq!(
            result.models,
            vec![
                "Qwen/Qwen2.5-7B-Instruct",
                "FunAudioLLM/SenseVoiceSmall",
                "MOSS/TTS-1"
            ]
        );
        assert_eq!(
            result.model_sections.get("Qwen/Qwen2.5-7B-Instruct"),
            Some(&vec![Section::Llm])
        );
        assert_eq!(
            result.model_sections.get("FunAudioLLM/SenseVoiceSmall"),
            Some(&vec![Section::Asr])
        );
        assert_eq!(
            result.model_sections.get("MOSS/TTS-1"),
            Some(&vec![Section::Tts])
        );
        let received = rx.recv().unwrap();
        assert!(
            received.head.starts_with("GET /v1/models "),
            "{}",
            received.head
        );
        assert!(
            received
                .head
                .to_ascii_lowercase()
                .contains("authorization: bearer sk-list-secret")
        );
        assert!(
            !serde_json::to_string(&result)
                .unwrap()
                .contains("sk-list-secret")
        );

        // 豆包流式直接返回常用资源 ID 候选，不发 HTTP 请求
        let doubao_req = resolve_list_request(
            Section::Asr,
            &SectionInput {
                kind: ProviderKind::Doubao,
                ..Default::default()
            },
        )
        .unwrap();
        let doubao_res = list_models(&doubao_req);
        assert!(doubao_res.ok);
        assert!(doubao_res.models.contains(&DOUBAO_ASR_RESOURCE.to_owned()));
    }

    #[test]
    fn cline_wrapped_payloads_402_hint_and_subscription_models_work() {
        assert!(is_cline_api_url("https://api.cline.bot/api/v1"));
        assert!(is_cline_api_url("https://API.CLINE.BOT/api/v1/models"));
        assert!(!is_cline_api_url("https://api.openai.com/v1"));
        assert!(!is_cline_api_url(
            "https://evil-api.cline.bot.example.com/v1"
        ));

        let merged = prepend_cline_pass_models(vec![
            "deepseek/deepseek-v4.1-flash-1017".into(),
            "cline-pass/deepseek-v4.1-flash".into(),
        ]);
        assert_eq!(merged[0], "cline-pass/deepseek-v4.1-flash");
        assert!(merged.contains(&"cline-pass/deepseek-v4.1-flash-1017".to_owned()));
        assert_eq!(
            merged
                .iter()
                .filter(|m| m.as_str() == "cline-pass/deepseek-v4.1-flash")
                .count(),
            1
        );
        assert_eq!(merged.last().unwrap(), "deepseek/deepseek-v4.1-flash-1017");

        // 非流式 `{ success: true, data: { choices: [...] } }` 包裹结构兼容解析
        let wrapped = br#"{"success":true,"data":{"choices":[{"message":{"role":"assistant","tool_calls":[{"id":"1","type":"function","function":{"name":"get_time","arguments":"{}"}}]}}]}}"#;
        let (base, _rx) = serve_once(
            "HTTP/1.1 200 OK",
            "Content-Type: application/json\r\n",
            wrapped.to_vec(),
        );
        let resolved = resolve(
            Section::Llm,
            &input(
                &format!("{base}/api/v1"),
                "sk-cline-secret",
                "cline-pass/deepseek-v4.1-flash",
            ),
        )
        .unwrap()
        .unwrap();
        let result = test_section(&resolved);
        assert!(result.ok, "{result:?}");

        // 嵌套模型列表 `{ success: true, data: { data: [...] } }` 兼容解析
        let wrapped_models =
            br#"{"success":true,"data":{"object":"list","data":[{"id":"cline-pass/kimi-k3"}]}}"#;
        let (base, _rx) = serve_once(
            "HTTP/1.1 200 OK",
            "Content-Type: application/json\r\n",
            wrapped_models.to_vec(),
        );
        let req = resolve_list_request(
            Section::Llm,
            &input(&format!("{base}/api/v1"), "sk-cline-secret", ""),
        )
        .unwrap();
        let listed = list_models(&req);
        assert!(listed.ok, "{listed:?}");
        assert_eq!(listed.models, vec!["cline-pass/kimi-k3"]);

        // HTTP 402 提示使用订阅前缀，且绝不泄露密钥
        let err_402 = br#"{"error":{"message":"Insufficient balance. Your Cline Credits balance is $-0.05"}}"#;
        let (base, _rx) = serve_once(
            "HTTP/1.1 402 Payment Required",
            "Content-Type: application/json\r\n",
            err_402.to_vec(),
        );
        let resolved = resolve(
            Section::Llm,
            &input(
                &format!("{base}/api/v1"),
                "sk-cline-secret",
                "deepseek/deepseek-v4.1-flash-1017",
            ),
        )
        .unwrap()
        .unwrap();
        let failed = test_section(&resolved);
        assert!(!failed.ok);
        assert!(failed.detail.contains("cline-pass/"), "{failed:?}");
        assert!(!failed.detail.contains("sk-cline-secret"));

        // 纯大模型网关（Cline / OpenRouter / DeepSeek 等）在语音识别或语音合成中直接拒绝，不拼凑虚假的 /audio/transcriptions
        let asr_cline_err = resolve_builtin(
            Section::Asr,
            &input(
                "https://api.cline.bot/api/v1",
                "sk-cline-secret",
                "cline-pass/deepseek-v4.1-flash",
            ),
        )
        .unwrap_err();
        assert!(
            asr_cline_err.contains("仅提供大模型对话接口"),
            "{asr_cline_err}"
        );
        let list_cline_err = resolve_list_request(
            Section::Asr,
            &input("https://api.cline.bot/api/v1", "sk-cline-secret", ""),
        )
        .unwrap_err();
        assert!(
            list_cline_err.contains("仅提供大模型对话接口"),
            "{list_cline_err}"
        );
    }

    #[test]
    fn llm_test_streams_and_stops_at_first_tool_call_delta() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let head = concat!(
                "HTTP/1.1 200 OK\r\n",
                "Content-Type: text/event-stream\r\n",
                "Cache-Control: no-cache\r\n",
                "Connection: close\r\n\r\n",
                "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"reasoning_content\":\"thinking...\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"get_time\",\"arguments\":\"\"}}]}}]}\n\n"
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.flush();
            // 故意延迟后续 chunk：探针应在收到首个 tool_calls 分片后立即断开返回，不等待此处 5 秒
            std::thread::sleep(Duration::from_secs(5));
            let _ = stream.write_all(b"data: [DONE]\n\n");
        });
        let base = format!("http://127.0.0.1:{port}/v1");
        let resolved = resolve(
            Section::Llm,
            &input(&base, "sk-stream-secret", "deepseek-reasoner"),
        )
        .unwrap()
        .unwrap();
        // 同上：先建好共享客户端，计时只量流式提前结束
        client().unwrap();
        let result = test_section(&resolved);
        assert!(result.ok, "{result:?}");
        assert!(
            result.elapsed_ms < 2_000,
            "应在首包 tool_calls 到达时立即结束，实际耗时 {} ms",
            result.elapsed_ms
        );
        assert!(
            !serde_json::to_string(&result)
                .unwrap()
                .contains("sk-stream-secret")
        );

        // SSE 流内返回 error 事件时按失败报告且脱敏
        let sse_err = b"data: {\"error\":{\"message\":\"Rate limit exceeded for sk-stream-secret\"}}\n\ndata: [DONE]\n\n";
        let (err_base, _rx) = serve_once(
            "HTTP/1.1 200 OK",
            "Content-Type: text/event-stream\r\n",
            sse_err.to_vec(),
        );
        let err_resolved = resolve(
            Section::Llm,
            &input(&format!("{err_base}/v1"), "sk-stream-secret", "m"),
        )
        .unwrap()
        .unwrap();
        let err_res = test_section(&err_resolved);
        assert!(!err_res.ok, "{err_res:?}");
        assert!(
            err_res.detail.contains("Rate limit exceeded"),
            "{err_res:?}"
        );
        assert!(!err_res.detail.contains("sk-stream-secret"));

        // Jev Decisions 探针：校验 noul 响应且绝不泄露密钥
        let (jev_ok_url, _rx) = serve_once(
            "HTTP/1.1 200 OK",
            "Content-Type: application/json\r\n",
            br#"{"answers":{"probe":{"type":"noul","noul":0.92}}}"#.to_vec(),
        );
        let jev_ok = test_jev_decisions(
            &format!("{jev_ok_url}/api/alpha/decisions"),
            "sk-jev-secret",
            "typesafe/jev-1.14",
        );
        assert_eq!(jev_ok["ok"], true, "{jev_ok}");
        assert!(!jev_ok.to_string().contains("sk-jev-secret"));

        let (jev_err_url, _rx) = serve_once(
            "HTTP/1.1 401 Unauthorized",
            "Content-Type: application/json\r\n",
            br#"{"error":{"message":"Invalid key sk-jev-secret"}}"#.to_vec(),
        );
        let jev_err = test_jev_decisions(
            &format!("{jev_err_url}/api/alpha/decisions"),
            "sk-jev-secret",
            "typesafe/jev-1.14",
        );
        assert_eq!(jev_err["ok"], false);
        assert!(!jev_err.to_string().contains("sk-jev-secret"));
    }
    #[test]
    fn truncation_redacts_before_slicing_and_openrouter_origin_is_exact() {
        // 160 字符截断点恰好落在测试密钥内部时，必须在截断前完成脱敏，绝不泄露前半截密钥片段
        let boundary_secret = format!("firsthalf_{}_secondhalf", "a".repeat(14));
        let prefix = "Upstream gateway rejected request with diagnostic context: ".to_owned()
            + &"x".repeat(80)
            + " Invalid key ";
        assert!(
            prefix.chars().count() < 155 && prefix.chars().count() + boundary_secret.len() > 168
        );
        let body = serde_json::json!({"error": {"message": format!("{prefix}{boundary_secret}")}})
            .to_string();
        let (trunc_url, _rx) = serve_once(
            "HTTP/1.1 401 Unauthorized",
            "Content-Type: application/json\r\n",
            body.into_bytes(),
        );
        let trunc_err = test_jev_decisions(
            &format!("{trunc_url}/api/alpha/decisions"),
            &boundary_secret,
            "typesafe/jev-1.14",
        );
        let trunc_str = trunc_err.to_string();
        assert!(
            !trunc_str.contains("firsthalf_"),
            "密钥前缀片段不得因截断泄漏: {trunc_str}"
        );
        assert!(
            !trunc_str.contains("_secondhalf"),
            "密钥后段不得泄漏: {trunc_str}"
        );

        // HTTP 200 SSE 流内错误在 160 字符边界截断前同样须传入当前密钥脱敏，不得回显密钥前缀
        let sse_line = format!(
            "data: {}\n\ndata: [DONE]\n\n",
            serde_json::json!({"error": {"message": format!("{prefix}{boundary_secret}")}})
        );
        let (sse_trunc_base, _rx) = serve_once(
            "HTTP/1.1 200 OK",
            "Content-Type: text/event-stream\r\n",
            sse_line.into_bytes(),
        );
        let sse_resolved = resolve(
            Section::Llm,
            &input(&format!("{sse_trunc_base}/v1"), &boundary_secret, "m"),
        )
        .unwrap()
        .unwrap();
        let sse_res = test_section(&sse_resolved);
        assert!(!sse_res.ok, "{sse_res:?}");
        assert!(
            !sse_res.detail.contains("firsthalf_"),
            "SSE 流内错误不得泄露密钥前缀: {:?}",
            sse_res.detail
        );
        assert!(
            !sse_res.detail.contains("_secondhalf"),
            "SSE 流内错误不得泄露密钥后段: {:?}",
            sse_res.detail
        );

        // OpenRouter origin 严格校验：拒绝伪后缀域名、userinfo、http、非标端口及路径/query 伪装
        assert!(is_openrouter_https_url("https://openrouter.ai/api/v1"));
        assert!(is_openrouter_https_url(
            "https://OPENROUTER.AI:443/api/v1/chat/completions"
        ));
        for bad in [
            "https://openrouter.ai.example/v1",
            "https://evil-openrouter.ai/v1",
            "https://sub.openrouter.ai/v1",
            "http://openrouter.ai/api/v1",
            "https://openrouter.ai:8443/api/v1",
            "https://user:pass@openrouter.ai/api/v1",
            "https://example.com/v1?redirect=https://openrouter.ai",
            "https://example.com/openrouter.ai/v1",
        ] {
            assert!(!is_openrouter_https_url(bad), "{bad} must be rejected");
        }
    }

    /// 本机 SSE 服务：按顺序写出各段（每段之间停 `gap_ms`），最后停 `tail_ms` 再结束，模拟慢速流。
    fn serve_sse(chunks: Vec<String>, gap_ms: u64, tail_ms: u64) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0u8; 8192];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            );
            for chunk in chunks {
                let _ = stream.write_all(format!("data: {chunk}\n\n").as_bytes());
                let _ = stream.flush();
                std::thread::sleep(Duration::from_millis(gap_ms));
            }
            std::thread::sleep(Duration::from_millis(tail_ms));
            let _ = stream.write_all(b"data: [DONE]\n\n");
        });
        format!("http://127.0.0.1:{port}/v1")
    }

    fn delta(node: serde_json::Value) -> String {
        serde_json::json!({"choices": [{"delta": node}]}).to_string()
    }

    fn tool_call_chunk() -> String {
        delta(
            serde_json::json!({"tool_calls": [{"index": 0, "id": "c1", "type": "function", "function": {"name": "get_time", "arguments": ""}}]}),
        )
    }

    /// n73：测试结果拆开显示首次响应 / 思考 / 工具调用耗时；检测到先思考时提示每轮都会多等。
    #[test]
    fn llm_probe_reports_thinking_time_and_hint() {
        let base = serve_sse(
            vec![
                delta(serde_json::json!({"reasoning_content": "先想一想"})),
                delta(serde_json::json!({"reasoning_content": "再想一想"})),
                tool_call_chunk(),
            ],
            300,
            0,
        );
        let resolved = resolve(Section::Llm, &input(&base, "", "qwen3"))
            .unwrap()
            .unwrap();
        let result = test_section(&resolved);
        assert!(result.ok, "{result:?}");
        assert!(result.detail.contains("首次响应"), "{}", result.detail);
        assert!(result.detail.contains("先思考约"), "{}", result.detail);
        assert!(result.detail.contains("工具调用"), "{}", result.detail);
        assert!(result.detail.contains("思考型模型"), "{}", result.detail);
        assert_eq!(result.thinking_off, None);

        // 不思考的模型：只有首次响应与工具调用，不出现思考提示
        let base = serve_sse(vec![tool_call_chunk()], 0, 0);
        let resolved = resolve(Section::Llm, &input(&base, "", "fast"))
            .unwrap()
            .unwrap();
        let result = test_section(&resolved);
        assert!(
            result.ok && !result.detail.contains("思考"),
            "{}",
            result.detail
        );
    }

    /// 模型直接回文字、迟迟不调工具：读够几十个字就判定，不等整段回答（服务端故意再拖 5 秒）。
    #[test]
    fn llm_probe_stops_early_when_model_answers_without_tool() {
        let base = serve_sse(
            vec![
                delta(
                    serde_json::json!({"content": "现在是下午三点整，我无法调用工具，但可以直接告诉你大概的时间。"}),
                ),
                delta(
                    serde_json::json!({"content": "如果需要更准确的时间，请查看设备上的时钟或者联网同步一下系统时间。"}),
                ),
            ],
            10,
            5_000,
        );
        let resolved = resolve(Section::Llm, &input(&base, "", "chatty"))
            .unwrap()
            .unwrap();
        // 计时只量流式提前结束：先建好共享客户端。nextest 每个测试独立进程，首次建客户端要读系统根证书，
        // 多进程并发时可达数秒，会被算进 elapsed_ms。
        client().unwrap();
        let result = test_section(&resolved);
        assert!(!result.ok);
        assert!(
            result.detail.contains("没有返回工具调用"),
            "{}",
            result.detail
        );
        assert!(
            result.elapsed_ms < 2_000,
            "应提前判定，实际 {} ms",
            result.elapsed_ms
        );

        // `<think>` 包裹在正文里的推理不算作答：后面照常等到工具调用
        let thinking = "思".repeat(80);
        let base = serve_sse(
            vec![
                delta(serde_json::json!({"content": format!("<think>{thinking}")})),
                delta(serde_json::json!({"content": "</think>"})),
                tool_call_chunk(),
            ],
            10,
            0,
        );
        let resolved = resolve(Section::Llm, &input(&base, "", "think-tag"))
            .unwrap()
            .unwrap();
        let result = test_section(&resolved);
        assert!(result.ok, "{result:?}");
        assert!(result.detail.contains("先思考约"), "{}", result.detail);
    }

    /// 快速回答：带上关闭思考参数；服务返回 400 时去掉参数重测，结果标记 `unsupported`。
    #[test]
    fn llm_thinking_off_param_is_sent_and_dropped_when_rejected() {
        use std::io::{Read, Write};
        let off = serde_json::json!({"enable_thinking": false})
            .as_object()
            .cloned()
            .unwrap();

        let (base, received) = serve_once(
            "HTTP/1.1 200 OK",
            "Content-Type: text/event-stream\r\n",
            format!("data: {}\n\ndata: [DONE]\n\n", tool_call_chunk()).into_bytes(),
        );
        let resolved = resolve(Section::Llm, &input(&format!("{base}/v1"), "", "qwen3"))
            .unwrap()
            .unwrap();
        let result = test_section_with(&resolved, Some(&off));
        assert!(result.ok, "{result:?}");
        assert_eq!(result.thinking_off.as_deref(), Some("applied"));
        let body: serde_json::Value =
            serde_json::from_slice(&received.recv().unwrap().body).unwrap();
        assert_eq!(body["enable_thinking"], false);

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let tool = tool_call_chunk();
        std::thread::spawn(move || {
            for attempt in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 8192];
                loop {
                    let n = stream.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buffer.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buffer).to_string();
                    if let Some(pos) = text.find("\r\n\r\n") {
                        let length = text[..pos]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if buffer.len() >= pos + 4 + length {
                            let _ = tx.send(
                                String::from_utf8_lossy(&buffer[pos + 4..pos + 4 + length])
                                    .to_string(),
                            );
                            break;
                        }
                    }
                }
                let reply = if attempt == 0 {
                    let body = r#"{"error":{"message":"unknown field enable_thinking"}}"#;
                    format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {tool}\n\ndata: [DONE]\n\n"
                    )
                };
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        let resolved = resolve(
            Section::Llm,
            &input(&format!("http://127.0.0.1:{port}/v1"), "", "qwen3"),
        )
        .unwrap()
        .unwrap();
        let result = test_section_with(&resolved, Some(&off));
        assert!(result.ok, "{result:?}");
        assert_eq!(result.thinking_off.as_deref(), Some("unsupported"));
        assert!(
            result.detail.contains("不认关闭思考参数"),
            "{}",
            result.detail
        );
        assert!(
            rx.recv().unwrap().contains("enable_thinking"),
            "第一次带参数"
        );
        assert!(
            !rx.recv().unwrap().contains("enable_thinking"),
            "重测去掉参数"
        );
    }

    #[test]
    fn qwen_maas_wrapped_urls_plan_fallbacks_pagination_and_auth_hints_work() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        // 1. 多行折行地址清理、大写协议头统一与裸千问/百炼域名幂等补齐 `/compatible-mode/v1`
        assert_eq!(
            llm_base_url("https://maas.qianwenaiapi.com/compatible-mo\n  de/v1"),
            "https://maas.qianwenaiapi.com/compatible-mode/v1"
        );
        assert_eq!(
            models_list_url("https://maas.qianwenaiapi.com/compatible-mo\n  de/v1"),
            "https://maas.qianwenaiapi.com/compatible-mode/v1/models"
        );
        assert_eq!(
            llm_base_url("HTTPS://maas.qianwenaiapi.com"),
            "https://maas.qianwenaiapi.com/compatible-mode/v1"
        );
        assert_eq!(
            llm_base_url("https://maas.qianwenaiapi.com/chat/completions"),
            "https://maas.qianwenaiapi.com/compatible-mode/v1"
        );
        assert_eq!(
            models_list_url("https://maas.qianwenaiapi.com/models"),
            "https://maas.qianwenaiapi.com/compatible-mode/v1/models"
        );
        assert_eq!(
            models_list_url("https://token-plan.maas.qianwenaiapi.com/"),
            "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1/models"
        );
        assert_eq!(
            paginated_models_url(
                "https://h/v1/models?foo=bar&limit=50&after_id=old",
                "qwen3.8-max"
            )
            .as_deref(),
            Some("https://h/v1/models?foo=bar&limit=1000&after_id=qwen3.8-max")
        );
        assert!(is_alibaba_token_plan_url(
            "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1"
        ));
        assert!(is_alibaba_token_plan_url(
            "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1"
        ));
        assert!(!is_alibaba_token_plan_url(
            "https://maas.qianwenaiapi.com/compatible-mode/v1"
        ));
        assert!(is_ark_plan_url(
            "https://ark.cn-beijing.volces.com/api/coding/v3"
        ));
        assert!(is_ark_plan_url(
            "https://ark.cn-beijing.volces.com/api/plan/v3"
        ));

        // 2. sk-sp- 套餐密钥与按量地址混填诊断（绝不回显密钥）
        let fake_plan_key = "sk-sp-fake-plan";
        let hint_plan_on_payg = token_plan_auth_hint(
            "https://maas.qianwenaiapi.com/compatible-mode/v1",
            fake_plan_key,
        )
        .unwrap();
        assert!(hint_plan_on_payg.contains("token-plan.maas.qianwenaiapi.com"));
        assert!(!hint_plan_on_payg.contains(fake_plan_key));

        let fake_payg_key = "fake-payg-key";
        let hint_payg_on_plan = token_plan_auth_hint(
            "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
            fake_payg_key,
        )
        .unwrap();
        assert!(hint_payg_on_plan.contains("maas.qianwenaiapi.com"));
        assert!(!hint_payg_on_plan.contains(fake_payg_key));

        // 3. 裸地址 `/models` 404 自动回退 `/v1/models`，并支持 `has_more` + `last_id` 分页及 `modalities` 分类
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (head_tx, head_rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            for step in 0..3 {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let _ = head_tx.send(head);
                let (status, body) = match step {
                    0 => ("404 Not Found", r#"{"error":"not found"}"#),
                    1 => (
                        "200 OK",
                        r#"{"object":"list","has_more":true,"last_id":"qwen3.8-max","data":[{"id":"qwen3.8-max","modalities":{"input":["text"],"output":["text"]}},{"id":"qwen-image-2.0","domain":"image"}]}"#,
                    ),
                    _ => (
                        "200 OK",
                        r#"{"object":"list","has_more":false,"data":[{"id":"qwen3.8-flash","input_modalities":["text","image","audio"],"output_modalities":["text"]},{"id":"whisper-large","input_modalities":["audio"],"output_modalities":["text"]},{"id":"decision-model-preview","kind":"decision","modalities":{"input":["text"],"output":["text"]}}]}"#,
                    ),
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        let req = resolve_list_request(
            Section::Llm,
            &input(&format!("http://127.0.0.1:{port}"), "fake-key", ""),
        )
        .unwrap();
        let listed = list_models(&req);
        assert!(listed.ok, "{listed:?}");
        assert_eq!(
            listed.models,
            vec![
                "qwen3.8-max",
                "qwen-image-2.0",
                "qwen3.8-flash",
                "whisper-large",
                "decision-model-preview"
            ]
        );
        assert_eq!(
            listed.model_sections.get("qwen3.8-max"),
            Some(&vec![Section::Llm])
        );
        assert_eq!(listed.model_sections.get("qwen-image-2.0"), Some(&vec![]));
        assert_eq!(
            listed.model_sections.get("decision-model-preview"),
            Some(&vec![])
        );
        // 能听音频 / 看图、出文本的多模态对话模型：留在大模型（Llm）列表，同时也留在语音识别（与原先一致）
        assert_eq!(
            listed.model_sections.get("qwen3.8-flash"),
            Some(&vec![Section::Llm, Section::Asr])
        );
        // 只填了裸地址、靠 /v1/models 读到列表：提示改用带 /v1 的地址，否则对话会 404
        assert_eq!(
            listed.suggested_url.as_deref(),
            Some(format!("http://127.0.0.1:{port}/v1").as_str())
        );
        assert!(listed.detail.contains("/v1"), "{}", listed.detail);
        assert_eq!(
            listed.model_sections.get("whisper-large"),
            Some(&vec![Section::Asr])
        );
        let h0 = head_rx.recv().unwrap();
        let h1 = head_rx.recv().unwrap();
        let h2 = head_rx.recv().unwrap();
        assert!(h0.starts_with("GET /models "), "{h0}");
        assert!(
            h0.to_ascii_lowercase().contains("user-agent: moss/"),
            "{h0}"
        );
        assert!(
            h0.to_ascii_lowercase().contains("accept: application/json"),
            "{h0}"
        );
        assert!(h1.starts_with("GET /v1/models "), "{h1}");
        assert!(
            h2.starts_with("GET /v1/models?limit=1000&after_id=qwen3.8-max "),
            "{h2}"
        );
    }

    #[test]
    fn n166_xiaozhi_bench_llm_presets_are_included_per_provider_without_changing_defaults() {
        // 1. 阿里百炼 / 千问按量预设与 Token Plan 套餐预设均含小智测速报告对应模型，且不删原有预设
        for model in ["qwen3-8b", "qwen3.6-flash", "qwen-flash-2025-07-28"] {
            assert!(
                DASHSCOPE_LLM_PRESET_MODELS.contains(&model),
                "DASHSCOPE_LLM_PRESET_MODELS 缺少 {model}"
            );
            assert!(
                ALIBABA_TOKEN_PLAN_MODELS.contains(&model),
                "ALIBABA_TOKEN_PLAN_MODELS 缺少 {model}"
            );
        }
        assert_eq!(DASHSCOPE_LLM_PRESET_MODELS[0], "qwen3.8-flash");
        assert!(DASHSCOPE_LLM_PRESET_MODELS.contains(&"qwen-plus"));
        assert_eq!(ALIBABA_TOKEN_PLAN_MODELS[0], "auto");
        assert!(ALIBABA_TOKEN_PLAN_MODELS.contains(&"qwen4-max"));

        // 2. 火山方舟按量预设与套餐预设均含 doubao-seed-2-0-mini-260215，保留原有预设
        assert!(ARK_LLM_PRESET_MODELS.contains(&"doubao-seed-2-0-mini-260215"));
        assert!(ARK_PLAN_MODELS.contains(&"doubao-seed-2-0-mini-260215"));
        assert_eq!(ARK_PLAN_MODELS[0], "ark-code-latest");
        assert!(ARK_PLAN_MODELS.contains(&"doubao-seed-2.0-mini"));
        assert!(ARK_PLAN_MODELS.contains(&"deepseek-v4-flash"));

        // 3. 地址归属严格区分按量与套餐，且不给月之暗面 / DeepSeek / 智谱凭空新增服务商预设
        assert!(is_alibaba_llm_url(
            "https://dashscope.aliyuncs.com/compatible-mode/v1"
        ));
        assert!(is_alibaba_llm_url(
            "https://maas.qianwenaiapi.com/compatible-mode/v1"
        ));
        assert!(!is_alibaba_llm_url(
            "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1"
        ));
        assert!(is_ark_llm_url("https://ark.cn-beijing.volces.com/api/v3"));
        assert!(!is_ark_llm_url(
            "https://ark.cn-beijing.volces.com/api/coding/v3"
        ));
        for other in [
            "https://api.moonshot.cn/v1",
            "https://api.deepseek.com/v1",
            "https://open.bigmodel.cn/api/paas/v4",
        ] {
            assert!(!is_alibaba_llm_url(other), "{other}");
            assert!(!is_alibaba_token_plan_url(other), "{other}");
            assert!(!is_ark_llm_url(other), "{other}");
            assert!(!is_ark_plan_url(other), "{other}");
        }

        // 4. 置顶合并去重：远端返回同名模型不重复，远端其余模型保留在后
        let merged_alibaba = prepend_preset_models(
            &DASHSCOPE_LLM_PRESET_MODELS,
            vec!["qwen-flash-2025-07-28".into(), "qwen-long".into()],
        );
        assert_eq!(
            merged_alibaba
                .iter()
                .filter(|m| m.as_str() == "qwen-flash-2025-07-28")
                .count(),
            1
        );
        assert_eq!(merged_alibaba.last().unwrap(), "qwen-long");

        // 5. 默认模型与新装默认配置完全不受影响
        assert_eq!(crate::settings::BuiltinModels::default().llm, None);
        assert_eq!(
            crate::settings::VoiceSettings::default().builtin_models.llm,
            None
        );
        assert_eq!(
            crate::settings::VoiceSettings::new_install()
                .builtin_models
                .llm,
            None
        );
        assert_eq!(DASHSCOPE_TTS_MODEL, "qwen-audio-3.1-tts-flash");
        assert_eq!(DOUBAO_ASR_RESOURCE, "volc.bigasr.sauc.duration");
        assert_eq!(DOUBAO_TTS_RESOURCE, "seed-tts-2.0");
    }

    #[test]
    fn n190_jev_decisions_and_models_list_urls_match_openrouter_and_custom_relays() {
        assert_eq!(
            normalize_jev_decisions_url("").unwrap(),
            "https://openrouter.ai/api/alpha/decisions"
        );
        assert_eq!(
            normalize_jev_decisions_url("https://openrouter.ai").unwrap(),
            "https://openrouter.ai/api/alpha/decisions"
        );
        assert_eq!(
            normalize_jev_decisions_url("https://openrouter.ai/").unwrap(),
            "https://openrouter.ai/api/alpha/decisions"
        );
        assert_eq!(
            normalize_jev_decisions_url("https://relay.example.com/v1").unwrap(),
            "https://relay.example.com/v1/decisions"
        );

        assert_eq!(
            jev_models_list_url(DEFAULT_JEV_DECISIONS_URL),
            "https://openrouter.ai/api/v1/models"
        );
        assert_eq!(
            jev_models_list_url("https://openrouter.ai/api/alpha/decisions/"),
            "https://openrouter.ai/api/v1/models"
        );
        assert_eq!(
            jev_models_list_url(""),
            "https://openrouter.ai/api/v1/models"
        );
        assert_eq!(
            jev_models_list_url("https://relay.example.com/v1/decisions"),
            "https://relay.example.com/v1/models"
        );
        assert_eq!(
            jev_models_list_url(DEFAULT_LOCAL_LAYA_DECISIONS_URL),
            "http://127.0.0.1:18090/v1/models"
        );
    }

    #[test]
    fn gpt_sovits_resolves_lan_url_prompt_text_and_rejects_public_http() {
        let lan_input = SectionInput {
            kind: ProviderKind::GptSovits,
            url: "http://192.168.0.2:9880".into(),
            model: String::new(),
            voice: "voices/moss.wav".into(),
            prompt_text: "你好，我是 MOSS。".into(),
            speed: Some(1.1),
            ..Default::default()
        };
        let resolved = resolve_builtin(Section::Tts, &lan_input).unwrap().unwrap();
        assert_eq!(resolved.kind, ProviderKind::GptSovits);
        assert_eq!(resolved.url, "http://192.168.0.2:9880/tts");
        assert_eq!(resolved.model, GPT_SOVITS_DEFAULT_MODEL);
        assert_eq!(resolved.voice, "voices/moss.wav");
        assert_eq!(resolved.prompt_text, "你好，我是 MOSS。");

        let mut changed_prompt = lan_input.clone();
        changed_prompt.prompt_text = "换一句参考台词".into();
        let resolved_b = resolve_builtin(Section::Tts, &changed_prompt)
            .unwrap()
            .unwrap();
        assert_ne!(resolved.fingerprint(), resolved_b.fingerprint());

        // 公网明文 HTTP 拒绝，Tailscale 100.64.0.0/10 放行
        let pub_http = SectionInput {
            kind: ProviderKind::GptSovits,
            url: "http://tts.example.com:9880".into(),
            voice: "default".into(),
            ..Default::default()
        };
        assert!(resolve_builtin(Section::Tts, &pub_http).is_err());

        let tailscale_in = SectionInput {
            kind: ProviderKind::GptSovits,
            url: "http://100.64.0.2:9881".into(),
            model: "indextts".into(),
            voice: "default".into(),
            ..Default::default()
        };
        let ts_resolved = resolve_builtin(Section::Tts, &tailscale_in)
            .unwrap()
            .unwrap();
        assert_eq!(ts_resolved.url, "http://100.64.0.2:9881/tts");
        assert_eq!(ts_resolved.model, "indextts");

        // GPT-SoVITS 不支持填 default，空路径按引擎分别给出角色包或 --ref-audio 指引
        let sovits_default_voice = SectionInput {
            kind: ProviderKind::GptSovits,
            url: "http://127.0.0.1:9880".into(),
            model: "gpt-sovits".into(),
            voice: "default".into(),
            ..Default::default()
        };
        assert!(
            resolve_builtin(Section::Tts, &sovits_default_voice)
                .unwrap_err()
                .contains("不支持填 default")
        );
    }
}
