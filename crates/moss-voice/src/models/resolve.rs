use super::*;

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

pub(super) fn is_private_or_loopback_host(host: &str) -> bool {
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

pub(super) fn resolve_gpt_sovits(
    section: Section,
    input: &SectionInput,
) -> Result<ResolvedSection, String> {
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

pub(super) fn validate_edge_tts_url(raw: &str) -> Result<String, String> {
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

pub(super) fn resolve_edge(
    section: Section,
    input: &SectionInput,
) -> Result<ResolvedSection, String> {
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

pub(super) fn resolve_dashscope(
    section: Section,
    input: &SectionInput,
) -> Result<ResolvedSection, String> {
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

pub(super) fn resolve_doubao(
    section: Section,
    input: &SectionInput,
) -> Result<ResolvedSection, String> {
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

pub(super) fn resolve_openai(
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
