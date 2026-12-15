use super::*;

pub(super) fn validate_http_url(url: &str) -> Result<(), String> {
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

pub(super) fn clean_scheme_and_whitespace(input: &str) -> String {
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

pub(super) fn complete_alibaba_bare_root(base: &str) -> String {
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

pub(super) fn base_service_url(input: &str) -> String {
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

pub(super) fn full_url(input: &str, suffix: &str) -> String {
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
