//! 纯 `url::Url` 的地址清洗、域名识别、百炼中转前缀保留归一化与 `CredentialBindingScope` 派生。
//!
//! 零 `reqwest` 依赖，保证 `--no-default-features` 独立编译通过（供 `laser-runtime` 纯核心使用）。

use crate::registry::{
    CredentialBindingScope, MAX_BASE_URL_CHARS, ProviderProtocolFamily, validate_gemini_model_id,
    validate_task_id,
};
use crate::ssrf::{is_loopback_host, is_private_or_loopback_host};
use std::fmt;
use url::Url;

pub const DEFAULT_DASHSCOPE_API_BASE_URL: &str = "https://maas.qianwenaiapi.com/api/v1";

/// 严禁出现在任何出站请求 URL 查询参数中的凭据键名（统一按小写匹配）。
const FORBIDDEN_SECRET_QUERY_KEYS: &[&str] = &[
    "key",
    "api_key",
    "api-key",
    "apikey",
    "token",
    "access_token",
    "auth",
    "secret",
    "password",
    "x-goog-api-key",
    "x-api-key",
];

/// 检查已解析 URL 的查询参数是否包含禁止携带的凭据键名（小写精确匹配，覆盖 Azure 风格 `api-key`）。
pub(crate) fn has_forbidden_secret_query(parsed: &Url) -> bool {
    parsed.query_pairs().any(|(key, _)| {
        let lower = key.to_ascii_lowercase();
        FORBIDDEN_SECRET_QUERY_KEYS.contains(&lower.as_str())
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlValidationError {
    Empty,
    TooLong,
    InvalidScheme,
    InvalidSyntax,
    ContainsWhitespaceOrPlaceholder,
    ContainsUserinfo,
    ContainsQueryOrFragment,
    ContainsSecretQueryParam,
    ContainsDotSegment,
    MissingHost,
    NonLoopbackHttpNotAllowed,
    NonLoopbackWsNotAllowed,
    NonPrivateHttpNotAllowed,
    InvalidTaskId,
}

impl fmt::Display for UrlValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("接口地址不能为空"),
            Self::TooLong => f.write_str("接口地址过长"),
            Self::InvalidScheme => f.write_str(
                "接口地址协议与所选协议族不匹配（HTTP 协议须以 http:// 或 https:// 开头，WebSocket 协议须以 ws:// 或 wss:// 开头）",
            ),
            Self::InvalidSyntax => f.write_str("接口地址格式无效"),
            Self::ContainsWhitespaceOrPlaceholder => f.write_str("接口地址包含空白或占位符"),
            Self::ContainsUserinfo => f.write_str("接口地址不能包含账号或密码"),
            Self::ContainsQueryOrFragment => {
                f.write_str("基础地址不能包含查询参数（?）或片段（#）")
            }
            Self::ContainsSecretQueryParam => {
                f.write_str("请求地址查询参数严禁携带 API Key 或令牌")
            }
            Self::ContainsDotSegment => f.write_str("接口地址不能包含路径跳转片段（..）"),
            Self::MissingHost => f.write_str("接口地址缺少主机名"),
            Self::NonLoopbackHttpNotAllowed => f.write_str(
                "非本机回环地址必须使用 https://（本机仅允许 127.0.0.1 / localhost / [::1]）",
            ),
            Self::NonLoopbackWsNotAllowed => f.write_str(
                "非本机回环 WebSocket 地址必须使用 wss://（本机仅允许 127.0.0.1 / localhost / [::1]）",
            ),
            Self::NonPrivateHttpNotAllowed => f.write_str(
                "自建克隆公网地址必须使用 https://（仅本机回环或局域网私网地址允许 http://）",
            ),
            Self::InvalidTaskId => f.write_str("异步任务 ID 不合法"),
        }
    }
}

impl std::error::Error for UrlValidationError {}

/// 清理复制多行折行带入的空白字符并统一小写协议头（保留 `<` `>` 以便后续校验拦截占位符）。
pub fn clean_scheme_and_whitespace(input: &str) -> String {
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

/// 唯一权威的阿里百炼 / 千问兼容域名识别。
pub fn is_alibaba_compat_host(host: &str) -> bool {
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

/// 为百炼 / 千问裸根域名自动补齐 `/compatible-mode/v1`。
pub fn complete_alibaba_bare_root(base: &str) -> String {
    if (base.starts_with("http://") || base.starts_with("https://"))
        && let Ok(parsed) = Url::parse(base)
        && parsed.path() == "/"
        && parsed.query().is_none()
        && parsed.fragment().is_none()
        && parsed.host_str().is_some_and(is_alibaba_compat_host)
    {
        return format!("{base}/compatible-mode/v1");
    }
    base.to_owned()
}

/// 清理用户输入地址，并为千问 / 百炼裸根域名自动补齐 `/compatible-mode/v1`。
pub fn clean_url_input(input: &str) -> String {
    complete_alibaba_bare_root(&clean_scheme_and_whitespace(input))
}

/// 剥离常见单接口尾部后缀并补齐百炼裸根。
pub fn base_service_url(input: &str) -> String {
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

/// 大模型基础地址（误填完整 `/chat/completions` 时先去掉再做百炼裸根补齐）。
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

fn full_endpoint_url(input: &str, suffix: &str) -> String {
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

pub fn asr_full_url(input: &str) -> String {
    full_endpoint_url(input, "/audio/transcriptions")
}

pub fn tts_full_url(input: &str) -> String {
    full_endpoint_url(input, "/audio/speech")
}

/// 规范化 GPT-SoVITS / IndexTTS 自建声音克隆端点：单遍剥尾 `/tts` 后统一补齐 `/tts`。
pub fn gpt_sovits_tts_url(input: &str) -> String {
    let cleaned = clean_scheme_and_whitespace(input);
    if cleaned.is_empty() {
        return String::new();
    }
    let base = cleaned
        .strip_suffix("/tts")
        .unwrap_or(&cleaned)
        .trim_end_matches('/');
    format!("{base}/tts")
}

/// 判断是否为千问 / 百炼按量付费端点（不含 `token-plan.*`）。
pub fn is_alibaba_llm_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    Url::parse(&cleaned)
        .ok()
        .and_then(|parsed| {
            parsed.host_str().map(|host| {
                let lower = host.to_ascii_lowercase();
                !lower.starts_with("token-plan.") && is_alibaba_compat_host(&lower)
            })
        })
        .unwrap_or(false)
}

pub fn is_token_plan_host(url: &str) -> bool {
    Url::parse(url).is_ok_and(|parsed| {
        parsed
            .host_str()
            .is_some_and(|host| host.starts_with("token-plan."))
    })
}

/// 判断是否为千问 / 百炼 Token Plan 套餐端点。
pub fn is_alibaba_token_plan_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    Url::parse(&cleaned)
        .ok()
        .and_then(|parsed| {
            parsed.host_str().map(|host| {
                let lower = host.to_ascii_lowercase();
                lower.starts_with("token-plan.") && is_alibaba_compat_host(&lower)
            })
        })
        .unwrap_or(false)
}

/// 判断是否为火山方舟按量端点（不含 `/api/coding` 或 `/api/plan`）。
pub fn is_ark_llm_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    Url::parse(&cleaned)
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

/// 判断是否为火山方舟 Coding / Agent Plan 套餐端点。
pub fn is_ark_plan_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    Url::parse(&cleaned)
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

/// 判断是否为 Cline 官方网关。
pub fn is_cline_api_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    Url::parse(&cleaned)
        .ok()
        .and_then(|parsed| {
            parsed.host_str().map(|host| {
                let lower = host.to_ascii_lowercase();
                lower == "cline.bot" || lower.ends_with(".cline.bot")
            })
        })
        .unwrap_or(false)
}

/// 严格判断目标地址是否属于指定官方主机名的 `<scheme>://<expected_host>:443` 源（拒绝其他协议头、自定义端口、userinfo、反斜杠与伪域名）。
fn is_official_host(url: &str, scheme: &str, expected_host: &str) -> bool {
    let cleaned = clean_scheme_and_whitespace(url);
    let Some(after_scheme) = cleaned
        .strip_prefix(scheme)
        .and_then(|rest| rest.strip_prefix("://"))
    else {
        return false;
    };
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        return false;
    }
    let Ok(parsed) = Url::parse(&cleaned) else {
        return false;
    };
    parsed.scheme() == scheme
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.port_or_known_default() == Some(443)
        && parsed
            .host_str()
            .is_some_and(|host| host.eq_ignore_ascii_case(expected_host))
}

/// 严格判断目标地址是否属于官方 `https://openrouter.ai:443` 源（拒绝 `http://`、自定义端口、userinfo、伪域名）。
pub fn is_openrouter_https_url(url: &str) -> bool {
    is_official_host(url, "https", "openrouter.ai")
}

/// 严格判断目标地址是否属于官方 `https://api.typesafe.ai:443` 源（拒绝 `http://`、自定义端口、userinfo、伪域名）。
pub fn is_typesafe_https_url(url: &str) -> bool {
    is_official_host(url, "https", "api.typesafe.ai")
}

/// 严格判断目标地址是否属于官方微软 Edge 朗读端点 `wss://speech.platform.bing.com:443`
///（仅允许裸域或 `/consumer/speech/synthesize/readaloud/edge/v1`，拒绝 `ws://`、非 443 端口、userinfo、反斜杠与伪域名）。
pub fn is_edge_tts_official_wss_url(url: &str) -> bool {
    if !is_official_host(url, "wss", "speech.platform.bing.com") {
        return false;
    }
    let Ok(parsed) = Url::parse(&clean_scheme_and_whitespace(url)) else {
        return false;
    };
    let path = parsed.path().trim_end_matches('/');
    path.is_empty() || path == "/consumer/speech/synthesize/readaloud/edge/v1"
}

/// 严格判断目标地址是否属于 Deepgram 官方源：识别走 `wss://api.deepgram.com:443`，朗读走 `https://api.deepgram.com:443`。
pub fn is_deepgram_official_url(url: &str) -> bool {
    is_official_host(url, "wss", "api.deepgram.com")
        || is_official_host(url, "https", "api.deepgram.com")
}

/// AssemblyAI 流式识别官方主机名。
const ASSEMBLYAI_STREAMING_HOST: &str = "streaming.assemblyai.com";
/// AssemblyAI 官方文档里整段识别用的主机名：粘贴它也认得出来，发送时统一走流式主机。
const ASSEMBLYAI_API_HOST: &str = "api.assemblyai.com";

/// 严格判断目标地址是否属于 AssemblyAI 官方源（流式 `wss://streaming.assemblyai.com`，或粘贴来的 `https://api.assemblyai.com`）。
pub fn is_assemblyai_official_url(url: &str) -> bool {
    is_official_host(url, "wss", ASSEMBLYAI_STREAMING_HOST)
        || is_official_host(url, "https", ASSEMBLYAI_API_HOST)
}

/// 严格判断目标地址是否属于官方 `https://api.elevenlabs.io:443` 源。
pub fn is_elevenlabs_official_https_url(url: &str) -> bool {
    is_official_host(url, "https", "api.elevenlabs.io")
}

/// ElevenLabs 音色 ID 会拼进请求路径，只放行官方格式的 ASCII 字母数字。
pub fn validate_elevenlabs_voice_id(voice_id: &str) -> Result<&str, &'static str> {
    let trimmed = voice_id.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err("ElevenLabs 音色 ID 长度须在 1 到 64 个字符之间");
    }
    if !trimmed.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err("ElevenLabs 音色 ID 只能包含字母和数字，请从音色列表选择或粘贴 voice_id");
    }
    Ok(trimmed)
}

/// 一把密钥同时走 WebSocket 与 HTTPS 的协议：两种协议头都收，凭据范围统一按 WebSocket 源计算。
fn accepts_ws_and_http(protocol: ProviderProtocolFamily) -> bool {
    matches!(
        protocol,
        ProviderProtocolFamily::Deepgram | ProviderProtocolFamily::AssemblyAi
    )
}

/// 替换地址的协议头，其余部分原样保留（`https` ↔ `wss`、`http` ↔ `ws`）。
pub(crate) fn with_ws_scheme(cleaned: &str) -> String {
    match cleaned.split_once("://") {
        Some(("https", rest)) => format!("wss://{rest}"),
        Some(("http", rest)) => format!("ws://{rest}"),
        _ => cleaned.to_owned(),
    }
}

/// [`with_ws_scheme`] 的反向替换。
pub(crate) fn with_http_scheme(cleaned: &str) -> String {
    match cleaned.split_once("://") {
        Some(("wss", rest)) => format!("https://{rest}"),
        Some(("ws", rest)) => format!("http://{rest}"),
        _ => cleaned.to_owned(),
    }
}

/// 严格判断目标地址是否属于官方 `https://api.fish.audio:443` 源。
pub fn is_fish_audio_official_https_url(url: &str) -> bool {
    is_official_host(url, "https", "api.fish.audio")
}

/// Fish Audio 官方模型枚举。未知模型名在 Fish 那边不报错，而是按付费的 `s3-pro` 扣费，必须在发网前拦下。
const FISH_AUDIO_MODELS: &[&str] = &[
    "s3-pro-free",
    "s3-pro",
    "s2.1-pro-free",
    "s2.1-pro",
    "s2-pro",
    "s1",
    "drama-3",
];

pub fn validate_fish_audio_model(model: &str) -> Result<(), String> {
    if FISH_AUDIO_MODELS.contains(&model) {
        return Ok(());
    }
    Err(format!(
        "Fish Audio 没有这个模型，填错会被按付费的 s3-pro 扣费，已拦下。可用模型：{}",
        FISH_AUDIO_MODELS.join("、")
    ))
}

/// 识别不提供 OpenAI `/audio/transcriptions` 与 `/audio/speech` 语音端点的纯对话或专用决策网关。
pub fn chat_only_gateway_name(url: &str) -> Option<&'static str> {
    let cleaned = clean_url_input(url);
    let parsed = Url::parse(&cleaned).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let path = parsed.path().to_ascii_lowercase();
    if host == "cline.bot" || host.ends_with(".cline.bot") {
        return Some("Cline (api.cline.bot)");
    }
    if host == "openrouter.ai" || host.ends_with(".openrouter.ai") {
        return Some("OpenRouter");
    }
    if host == "typesafe.ai" || host.ends_with(".typesafe.ai") {
        return Some("TypeSafe");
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

/// 剥离百炼原生与兼容协议操作后缀（单遍两段，绝不循环剥入中转租户路径如 `/tenant/models/compatible-mode/v1`）。
fn strip_dashscope_protocol_suffixes(raw_path: &str, strip_operation: bool) -> String {
    let mut path = raw_path.trim_end_matches('/');
    if strip_operation {
        if let Some((prefix, task_id)) = path.rsplit_once("/tasks/")
            && validate_task_id(task_id).is_ok()
        {
            path = prefix.trim_end_matches('/');
        } else if let Some(stripped) = [
            "/services/audio/tts/SpeechSynthesizer",
            "/services/audio/tts/speechsynthesizer",
            "/services/audio/tts/customization",
            "/services/aigc/multimodal-generation/generation",
            "/services/aigc/image-generation/generation",
            "/services/aigc/text2image/image-synthesis",
            "/services/aigc/image2image/image-synthesis",
            "/services/aigc/text2audio/generation",
            "/chat/completions",
            "/audio/transcriptions",
            "/audio/speech",
            "/models",
        ]
        .into_iter()
        .find_map(|suffix| path.strip_suffix(suffix))
        {
            path = stripped.trim_end_matches('/');
        }
    }
    if let Some(stripped) = ["/compatible-mode/v1", "/api/v1", "/v1"]
        .into_iter()
        .find_map(|suffix| path.strip_suffix(suffix))
    {
        path = stripped.trim_end_matches('/');
    }
    path.to_owned()
}

/// 规范化千问 AI / 阿里云百炼原生 `/api/v1` 基础地址，**保留中转租户路径前缀**（如 `https://relay.example/tenant-a/compatible-mode/v1` → `https://relay.example/tenant-a/api/v1`）。
pub fn dashscope_api_base_url(input: &str) -> String {
    let cleaned = clean_scheme_and_whitespace(input);
    if cleaned.is_empty() {
        return DEFAULT_DASHSCOPE_API_BASE_URL.to_owned();
    }
    if !(cleaned.starts_with("http://") || cleaned.starts_with("https://"))
        || cleaned
            .chars()
            .any(|c| c.is_whitespace() || c == '<' || c == '>')
    {
        return cleaned;
    }
    let Ok(parsed) = Url::parse(&cleaned) else {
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
    let prefix = strip_dashscope_protocol_suffixes(parsed.path(), true);
    format!("{origin}{prefix}/api/v1")
}

/// 录音上传和 HTTP 合成均不能代替实时会话或文件转写协议。
pub fn validate_http_audio_model(model: &str) -> Result<(), &'static str> {
    let lower = model.to_ascii_lowercase();
    if lower.contains("-realtime") || lower.contains("-filetrans") {
        return Err(
            "实时（-realtime）和文件转写（-filetrans）模型需要专用协议，当前语音识别和合成槽位不支持",
        );
    }
    Ok(())
}

pub fn validate_whisper_endpoint(
    protocol: ProviderProtocolFamily,
    base_url: &str,
) -> Result<(), &'static str> {
    if protocol == ProviderProtocolFamily::DashScope
        || Url::parse(base_url).is_ok_and(|url| {
            url.host_str()
                .is_some_and(|host| is_alibaba_compat_host(host.trim_end_matches('.')))
        })
    {
        return Err(
            "阿里云百炼不提供 OpenAI /audio/transcriptions 录音识别端点，暂不支持 qwen3-asr-flash-realtime、fun-asr-flash-* 等原生协议。请改用本地 Qwen3-ASR、支持 Whisper /audio/transcriptions 的服务商或豆包流式识别",
        );
    }
    Ok(())
}

pub fn is_dashscope_multimodal_tts_model(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or_default();
    (matches!(base, "qwen3-tts" | "qwen-tts")
        || base.starts_with("qwen3-tts-")
        || base.starts_with("qwen-tts-"))
        && validate_http_audio_model(base).is_ok()
}

pub fn dashscope_tts_url_for_model(input: &str, model: &str) -> String {
    if is_dashscope_multimodal_tts_model(model) {
        dashscope_multimodal_url(input)
    } else {
        dashscope_tts_url(input)
    }
}

pub fn dashscope_tts_url(input: &str) -> String {
    let base = dashscope_api_base_url(input);
    if base.ends_with("/api/v1") {
        format!("{base}/services/audio/tts/SpeechSynthesizer")
    } else {
        base
    }
}

pub fn dashscope_customization_url(input: &str) -> String {
    let base = dashscope_api_base_url(input);
    if base.ends_with("/api/v1") {
        format!("{base}/services/audio/tts/customization")
    } else {
        base
    }
}

pub fn dashscope_multimodal_url(input: &str) -> String {
    let base = dashscope_api_base_url(input);
    if base.ends_with("/api/v1") {
        format!("{base}/services/aigc/multimodal-generation/generation")
    } else {
        base
    }
}

/// 万相 2.6 文生图异步端点（`POST <prefix>/api/v1/services/aigc/image-generation/generation`）。
pub fn dashscope_image_gen_url(input: &str) -> String {
    let base = dashscope_api_base_url(input);
    if base.ends_with("/api/v1") {
        format!("{base}/services/aigc/image-generation/generation")
    } else {
        base
    }
}

/// 万相 2.5 / 2.1 文生图异步端点（`POST <prefix>/api/v1/services/aigc/text2image/image-synthesis`）。
pub fn dashscope_text2image_url(input: &str) -> String {
    let base = dashscope_api_base_url(input);
    if base.ends_with("/api/v1") {
        format!("{base}/services/aigc/text2image/image-synthesis")
    } else {
        base
    }
}

/// 百炼异步任务轮询端点（先强校验 `task_id` 白名单防路径穿越）。
pub fn dashscope_task_url(input: &str, task_id: &str) -> Result<String, UrlValidationError> {
    let valid_id = validate_task_id(task_id).map_err(|_| UrlValidationError::InvalidTaskId)?;
    let base = dashscope_api_base_url(input);
    if !base.ends_with("/api/v1") {
        return Err(UrlValidationError::InvalidSyntax);
    }
    Ok(format!("{base}/tasks/{valid_id}"))
}

/// 提取规范化源站指纹：`<scheme>://<ascii-lowercase-host>:<effective-port>`（IPv6 保留方括号，如 `http://[::1]:11434`）。
pub fn canonical_origin(parsed: &Url) -> Result<String, UrlValidationError> {
    let scheme = parsed.scheme();
    if !matches!(scheme, "http" | "https" | "ws" | "wss") {
        return Err(UrlValidationError::InvalidScheme);
    }
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or(UrlValidationError::MissingHost)?
        .to_ascii_lowercase();
    let port = parsed
        .port_or_known_default()
        .ok_or(UrlValidationError::InvalidSyntax)?;
    Ok(format!("{scheme}://{host}:{port}"))
}

/// 凭据绑定用的源站：识别与朗读共用密钥的协议，HTTP(S) 地址先换成对应的 WS(S) 再取指纹，
/// 这样已按 `wss://` 源保存的密钥换到 `https://` 朗读端点时无需重填。
fn credential_origin(
    protocol: ProviderProtocolFamily,
    parsed: &Url,
) -> Result<String, UrlValidationError> {
    let origin = canonical_origin(parsed)?;
    if !accepts_ws_and_http(protocol) {
        return Ok(origin);
    }
    let origin = with_ws_scheme(&origin);
    if protocol == ProviderProtocolFamily::AssemblyAi
        && origin == format!("wss://{ASSEMBLYAI_API_HOST}:443")
    {
        return Ok(format!("wss://{ASSEMBLYAI_STREAMING_HOST}:443"));
    }
    Ok(origin)
}

fn reject_malformed_url_rest(
    rest: &str,
    forbid_encoded_slash: bool,
) -> Result<(), UrlValidationError> {
    let before_query = rest.split(['?', '#']).next().unwrap_or(rest);
    if before_query.contains('\\') {
        return Err(UrlValidationError::ContainsDotSegment);
    }
    let Some(slash_idx) = before_query.find('/') else {
        return Ok(());
    };
    let raw_path = &before_query[slash_idx..];
    if raw_path_has_traversal(raw_path, forbid_encoded_slash) {
        return Err(UrlValidationError::ContainsDotSegment);
    }
    Ok(())
}

/// 校验并拦截畸形 HTTP(S) 协议前缀、反斜杠路径分隔与原始 `.` / `..` / 编码穿越段（在 `Url::parse` 规整前执行）。
/// 严格只接受 `http://` / `https://`（同供 `ssrf::validate_media_download_url` 使用，绝不放行 `ws://` / `wss://`）。
/// 使用 `.get(..N)` 避免对非 ASCII 多字节输入切片引发 UTF-8 字符边界 panic。
pub(crate) fn reject_malformed_or_dot_url(
    raw: &str,
    forbid_encoded_slash: bool,
) -> Result<(), UrlValidationError> {
    let prefix_len = if raw
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
    {
        8
    } else if raw
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
    {
        7
    } else {
        return Err(UrlValidationError::InvalidScheme);
    };
    reject_malformed_url_rest(&raw[prefix_len..], forbid_encoded_slash)
}

/// 校验并拦截畸形 WebSocket 协议前缀、反斜杠路径分隔与原始 `.` / `..` / 编码穿越段（仅接受 `wss://` / `ws://`）。
fn reject_malformed_or_dot_ws_url(
    raw: &str,
    forbid_encoded_slash: bool,
) -> Result<(), UrlValidationError> {
    let prefix_len = if raw
        .get(..6)
        .is_some_and(|p| p.eq_ignore_ascii_case("wss://"))
    {
        6
    } else if raw
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case("ws://"))
    {
        5
    } else {
        return Err(UrlValidationError::InvalidScheme);
    };
    reject_malformed_url_rest(&raw[prefix_len..], forbid_encoded_slash)
}

/// 检查原始 URL 路径是否包含 `.` / `..` 段、反斜杠或单/双重百分号编码穿越序列。
/// `forbid_encoded_slash` 对 API 路径与本机回环目录白名单传 `true`，对云对象存储公网签名下载链传 `false`（兼容 GCS 对象键 `%2F`）。
pub(crate) fn raw_path_has_traversal(raw_path: &str, forbid_encoded_slash: bool) -> bool {
    if raw_path.contains('\\') || raw_path.chars().any(char::is_control) {
        return true;
    }
    if raw_path.split('/').any(|seg| seg == "." || seg == "..") {
        return true;
    }
    let lower = raw_path.to_ascii_lowercase();
    let has_core_traversal = lower.contains("%2e")
        || lower.contains("%5c")
        || lower.contains("%00")
        || lower.contains("%252e")
        || lower.contains("%255c")
        || lower.contains("%2500");
    if has_core_traversal {
        return true;
    }
    forbid_encoded_slash && (lower.contains("%2f") || lower.contains("%252f"))
}

fn validate_common_url(
    protocol: ProviderProtocolFamily,
    raw: &str,
    allow_safe_query: bool,
) -> Result<Url, UrlValidationError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(UrlValidationError::Empty);
    }
    if trimmed.chars().count() > MAX_BASE_URL_CHARS {
        return Err(UrlValidationError::TooLong);
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c == '<' || c == '>' || c.is_control())
    {
        return Err(UrlValidationError::ContainsWhitespaceOrPlaceholder);
    }
    let is_ws_protocol = matches!(
        protocol,
        ProviderProtocolFamily::DoubaoWs | ProviderProtocolFamily::EdgeTts
    ) || (accepts_ws_and_http(protocol)
        && trimmed
            .get(..2)
            .is_some_and(|p| p.eq_ignore_ascii_case("ws")));
    if is_ws_protocol {
        reject_malformed_or_dot_ws_url(trimmed, true)?;
    } else {
        reject_malformed_or_dot_url(trimmed, true)?;
    }
    let parsed = Url::parse(trimmed).map_err(|_| UrlValidationError::InvalidSyntax)?;
    let scheme = parsed.scheme();
    if is_ws_protocol {
        if scheme != "ws" && scheme != "wss" {
            return Err(UrlValidationError::InvalidScheme);
        }
    } else if scheme != "http" && scheme != "https" {
        return Err(UrlValidationError::InvalidScheme);
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(UrlValidationError::ContainsUserinfo);
    }
    if parsed.fragment().is_some() {
        return Err(UrlValidationError::ContainsQueryOrFragment);
    }
    if parsed.query().is_some() {
        if !allow_safe_query {
            return Err(UrlValidationError::ContainsQueryOrFragment);
        }
        if has_forbidden_secret_query(&parsed) {
            return Err(UrlValidationError::ContainsSecretQueryParam);
        }
    }
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or(UrlValidationError::MissingHost)?;
    match protocol {
        ProviderProtocolFamily::DoubaoWs
        | ProviderProtocolFamily::EdgeTts
        | ProviderProtocolFamily::Deepgram
        | ProviderProtocolFamily::AssemblyAi => {
            if scheme == "ws" && !is_loopback_host(host) {
                return Err(UrlValidationError::NonLoopbackWsNotAllowed);
            }
            if scheme == "http" && !is_loopback_host(host) {
                return Err(UrlValidationError::NonLoopbackHttpNotAllowed);
            }
        }
        ProviderProtocolFamily::GptSovits => {
            if scheme == "http" && !is_private_or_loopback_host(host) {
                return Err(UrlValidationError::NonPrivateHttpNotAllowed);
            }
        }
        ProviderProtocolFamily::OpenRouter
        | ProviderProtocolFamily::TypeSafe
        | ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::DashScope
        | ProviderProtocolFamily::GeminiNative
        | ProviderProtocolFamily::LocalGateway
        | ProviderProtocolFamily::FishAudio
        | ProviderProtocolFamily::ElevenLabs => {
            if scheme == "http" && !is_loopback_host(host) {
                return Err(UrlValidationError::NonLoopbackHttpNotAllowed);
            }
        }
    }
    Ok(parsed)
}

/// 严格校验要落盘保存的供应商 `base_url`（禁止查询参数、片段、账号密码、路径跳转；
/// 仅 `GptSovits` 放行私网/回环 `http://`，`DoubaoWs`/`EdgeTts` 须用 `wss://` 或回环 `ws://`，`Deepgram`/`AssemblyAi` 收 `wss://`、`https://` 或回环明文地址，其余 HTTP 协议仅回环允许 `http://`）。
pub fn validate_provider_base_url(
    protocol: ProviderProtocolFamily,
    raw: &str,
) -> Result<Url, UrlValidationError> {
    validate_common_url(protocol, raw, false)
}

/// 严格区分「待保存基础地址 (`strip_operation=false`)」与「发网前最终请求地址 (`strip_operation=true`)」的单遍两段归一化，
/// 杜绝循环剥离吞入租户路径（例如 `https://relay.example/tenant/images/api/v1` 与 `/tenant/api/v1` 绝不碰撞）。
fn normalize_service_path_prefix(
    protocol: ProviderProtocolFamily,
    raw_path: &str,
    strip_operation: bool,
) -> String {
    let mut path = raw_path.trim_end_matches('/');
    match protocol {
        ProviderProtocolFamily::DashScope => {
            // 与 `dashscope_api_base_url` 保持同一单遍两段剥离规则：兼容用户粘入含操作尾缀的百炼入口地址，
            // 同时因单遍不循环，中转租户路径如 `/tenant/models/compatible-mode/v1` 仍保留 `/tenant/models`。
            strip_dashscope_protocol_suffixes(path, true)
        }
        ProviderProtocolFamily::OpenRouter => {
            if strip_operation {
                if let Some(stripped) = path.strip_suffix("/api/alpha/decisions") {
                    return stripped.trim_end_matches('/').to_owned();
                }
                if let Some(stripped) = [
                    "/decisions",
                    "/images/models",
                    "/images/generations",
                    "/images/edits",
                    "/images",
                    "/chat/completions",
                    "/models",
                    "/key",
                ]
                .into_iter()
                .find_map(|suffix| path.strip_suffix(suffix))
                {
                    path = stripped.trim_end_matches('/');
                }
            }
            if let Some(stripped) = path.strip_suffix("/api/v1") {
                path = stripped.trim_end_matches('/');
            }
            path.to_owned()
        }
        ProviderProtocolFamily::TypeSafe => {
            if let Some(stripped) = path.strip_suffix("/v1/systemone") {
                return stripped.trim_end_matches('/').to_owned();
            }
            if strip_operation
                && let Some(stripped) = ["/systemone", "/models"]
                    .into_iter()
                    .find_map(|suffix| path.strip_suffix(suffix))
            {
                path = stripped.trim_end_matches('/');
            }
            if let Some(stripped) = path.strip_suffix("/v1") {
                path = stripped.trim_end_matches('/');
            }
            path.to_owned()
        }
        ProviderProtocolFamily::OpenAiCompat => {
            if strip_operation
                && let Some(stripped) = [
                    "/chat/completions",
                    "/images/generations",
                    "/images/edits",
                    "/audio/transcriptions",
                    "/audio/speech",
                    "/decisions",
                    "/systemone",
                    "/models",
                    "/responses",
                ]
                .into_iter()
                .find_map(|suffix| path.strip_suffix(suffix))
            {
                path = stripped.trim_end_matches('/');
            }
            path.to_owned()
        }
        ProviderProtocolFamily::GeminiNative => {
            if strip_operation
                && let Some((prefix, tail)) = path.rsplit_once("/v1beta/models/")
                && let Some((model_seg, action)) = tail.split_once(':')
                && matches!(action, "generateContent" | "streamGenerateContent")
                && validate_gemini_model_id(model_seg).is_ok()
            {
                return prefix.trim_end_matches('/').to_owned();
            }
            if let Some(stripped) = path.strip_suffix("/v1beta/models") {
                return stripped.trim_end_matches('/').to_owned();
            }
            if let Some(stripped) = path.strip_suffix("/v1beta") {
                path = stripped.trim_end_matches('/');
            }
            path.to_owned()
        }
        ProviderProtocolFamily::LocalGateway => {
            if strip_operation {
                if let Some(stripped) = ["/api/show", "/api/tags"]
                    .into_iter()
                    .find_map(|suffix| path.strip_suffix(suffix))
                {
                    return stripped.trim_end_matches('/').to_owned();
                }
                if let Some(stripped) = [
                    "/chat/completions",
                    "/images/generations",
                    "/images/edits",
                    "/audio/transcriptions",
                    "/audio/speech",
                    "/decisions",
                    "/systemone",
                    "/models",
                ]
                .into_iter()
                .find_map(|suffix| path.strip_suffix(suffix))
                {
                    path = stripped.trim_end_matches('/');
                }
            }
            if let Some(stripped) = path.strip_suffix("/v1") {
                path = stripped.trim_end_matches('/');
            }
            path.to_owned()
        }
        ProviderProtocolFamily::DoubaoWs => {
            // 单遍剥离豆包 OpenSpeech v3 ASR/TTS 协议路径后缀，使同一豆包供应商可同时绑定 voice_asr 与 voice_tts
            // 且通过 A01 绑定范围一致性复核，同时不循环吞入中转租户路径前缀。
            if let Some(stripped) = [
                "/api/v3/sauc/bigmodel_async",
                "/api/v3/sauc/bigmodel_nostream",
                "/api/v3/sauc/bigmodel",
                "/api/v3/tts/bidirection",
                "/api/v3/tts/unidirectional",
                "/api/v3",
            ]
            .into_iter()
            .find_map(|suffix| path.strip_suffix(suffix))
            {
                path = stripped.trim_end_matches('/');
            }
            path.to_owned()
        }
        ProviderProtocolFamily::EdgeTts => {
            if let Some(stripped) =
                path.strip_suffix("/consumer/speech/synthesize/readaloud/edge/v1")
            {
                path = stripped.trim_end_matches('/');
            }
            path.to_owned()
        }
        ProviderProtocolFamily::GptSovits => {
            // 单遍剥尾 `/tts`，绝不循环吞入租户路径（保证 `/tenant/tts` 与 `/tenant` 隔离）。
            if let Some(stripped) = path.strip_suffix("/tts") {
                path = stripped.trim_end_matches('/');
            }
            path.to_owned()
        }
        ProviderProtocolFamily::Deepgram => ["/v1/listen", "/v1/speak", "/v1"]
            .into_iter()
            .find_map(|suffix| path.strip_suffix(suffix))
            .unwrap_or(path)
            .trim_end_matches('/')
            .to_owned(),
        ProviderProtocolFamily::FishAudio => ["/v1/tts", "/v1"]
            .into_iter()
            .find_map(|suffix| path.strip_suffix(suffix))
            .unwrap_or(path)
            .trim_end_matches('/')
            .to_owned(),
        ProviderProtocolFamily::ElevenLabs => {
            // 合成地址末段是音色 ID，先去掉它再剥固定后缀，换音色不会变成另一个凭据范围。
            if let Some((prefix, voice)) = path.rsplit_once('/')
                && prefix.ends_with("/v1/text-to-speech")
                && validate_elevenlabs_voice_id(voice).is_ok()
            {
                path = prefix;
            }
            ["/v1/text-to-speech", "/v1/voices", "/v1"]
                .into_iter()
                .find_map(|suffix| path.strip_suffix(suffix))
                .unwrap_or(path)
                .trim_end_matches('/')
                .to_owned()
        }
        ProviderProtocolFamily::AssemblyAi => ["/v3/ws", "/v3", "/v2/transcript", "/v2"]
            .into_iter()
            .find_map(|suffix| path.strip_suffix(suffix))
            .unwrap_or(path)
            .trim_end_matches('/')
            .to_owned(),
    }
}

/// 从待保存的供应商 `base_url` 确定性派生唯一 `CredentialBindingScope`（客户端不得提交派生字段）。
pub fn compute_binding_scope(
    protocol: ProviderProtocolFamily,
    raw_base_url: &str,
) -> Result<CredentialBindingScope, UrlValidationError> {
    let parsed = validate_provider_base_url(protocol, raw_base_url)?;
    let canonical_origin = credential_origin(protocol, &parsed)?;
    let approved_service_path_prefix =
        normalize_service_path_prefix(protocol, parsed.path(), false);
    Ok(CredentialBindingScope {
        protocol,
        canonical_origin,
        approved_service_path_prefix,
    })
}

/// 在发网前从实际即将传给 HTTP / WebSocket 客户端的最终有效请求 URL 实时重算 `CredentialBindingScope`（断言 A01 / A02 核心）。
/// 允许标准非敏感查询参数（如 Gemini `?pageToken=...`、Magpie `?kind=image`、Edge `?TrustedClientToken=...`），严禁任何凭据查询参数。
pub fn compute_effective_request_scope(
    protocol: ProviderProtocolFamily,
    effective_request_url: &str,
) -> Result<CredentialBindingScope, UrlValidationError> {
    let parsed = validate_common_url(protocol, effective_request_url, true)?;
    let canonical_origin = credential_origin(protocol, &parsed)?;
    let approved_service_path_prefix = normalize_service_path_prefix(protocol, parsed.path(), true);
    Ok(CredentialBindingScope {
        protocol,
        canonical_origin,
        approved_service_path_prefix,
    })
}
