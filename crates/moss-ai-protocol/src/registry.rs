//! 统一供应商账本与用途槽位的纯协议数据类型及校验函数。

use crate::capability::ProviderModelEntry;
use serde::{Deserialize, Serialize};

pub const MAX_PROVIDERS: usize = 32;
pub const MAX_MODELS_PER_PROVIDER: usize = 1000;
pub const MAX_PROVIDER_ID_LEN: usize = 48;
pub const MAX_PROVIDER_NAME_CHARS: usize = 40;
pub const MAX_MODEL_ID_CHARS: usize = 120;
pub const MAX_BASE_URL_CHARS: usize = 512;
pub const MAX_TASK_ID_LEN: usize = 128;
pub const MAX_PROMPT_TEXT_CHARS: usize = 500;

/// 上游协议族（逐项显式命名，决定鉴权头、端点拼接、模型发现与报文格式）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProviderProtocolFamily {
    #[serde(rename = "openrouter")]
    OpenRouter,
    #[serde(rename = "typesafe")]
    TypeSafe,
    #[serde(rename = "openai_compat")]
    OpenAiCompat,
    #[serde(rename = "dashscope")]
    DashScope,
    #[serde(rename = "gemini_native")]
    GeminiNative,
    #[serde(rename = "local_gateway")]
    LocalGateway,
    #[serde(rename = "doubao_ws")]
    DoubaoWs,
    #[serde(rename = "edge_tts")]
    EdgeTts,
    #[serde(rename = "gpt_sovits")]
    GptSovits,
    /// Deepgram 流式识别与 Aura 朗读（`voice_asr` / `voice_tts`，两条线共用一个密钥）。
    #[serde(rename = "deepgram")]
    Deepgram,
    /// Fish Audio 语音合成（仅 `voice_tts`）。
    #[serde(rename = "fish_audio")]
    FishAudio,
    /// ElevenLabs 语音合成（仅 `voice_tts`）。
    #[serde(rename = "elevenlabs")]
    ElevenLabs,
    /// AssemblyAI v3 流式语音识别（仅 `voice_asr`）。
    #[serde(rename = "assemblyai")]
    AssemblyAi,
}

impl ProviderProtocolFamily {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenRouter => "openrouter",
            Self::TypeSafe => "typesafe",
            Self::OpenAiCompat => "openai_compat",
            Self::DashScope => "dashscope",
            Self::GeminiNative => "gemini_native",
            Self::LocalGateway => "local_gateway",
            Self::DoubaoWs => "doubao_ws",
            Self::EdgeTts => "edge_tts",
            Self::GptSovits => "gpt_sovits",
            Self::Deepgram => "deepgram",
            Self::FishAudio => "fish_audio",
            Self::ElevenLabs => "elevenlabs",
            Self::AssemblyAi => "assemblyai",
        }
    }

    /// 鉴权请求头格式由协议族确定性决定，不允许客户端任意覆盖（严禁单次请求同时发出多种鉴权头）。
    pub const fn auth_header_scheme(self) -> AuthHeaderScheme {
        match self {
            Self::GeminiNative => AuthHeaderScheme::XGoogApiKey,
            Self::DoubaoWs => AuthHeaderScheme::DoubaoApiKeyOrPair,
            Self::EdgeTts => AuthHeaderScheme::None,
            Self::Deepgram => AuthHeaderScheme::AuthorizationToken,
            Self::ElevenLabs => AuthHeaderScheme::XiApiKey,
            Self::AssemblyAi => AuthHeaderScheme::AuthorizationRaw,
            Self::OpenRouter
            | Self::TypeSafe
            | Self::OpenAiCompat
            | Self::DashScope
            | Self::LocalGateway
            | Self::GptSovits
            | Self::FishAudio => AuthHeaderScheme::AuthorizationBearer,
        }
    }

    pub const fn allows_optional_key(self) -> bool {
        matches!(self, Self::LocalGateway | Self::EdgeTts | Self::GptSovits)
    }

    pub const fn default_base_url(self) -> &'static str {
        match self {
            Self::OpenRouter => "https://openrouter.ai/api/v1",
            Self::TypeSafe => "https://api.typesafe.ai/v1",
            Self::OpenAiCompat => "https://api.openai.com/v1",
            Self::DashScope => "https://dashscope.aliyuncs.com/compatible-mode/v1",
            Self::GeminiNative => "https://generativelanguage.googleapis.com",
            Self::LocalGateway => "http://127.0.0.1:3425/v1",
            Self::DoubaoWs => "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
            Self::EdgeTts => {
                "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1"
            }
            Self::GptSovits => "http://127.0.0.1:9880",
            Self::Deepgram => "wss://api.deepgram.com/v1/listen",
            Self::FishAudio => "https://api.fish.audio",
            Self::ElevenLabs => "https://api.elevenlabs.io",
            Self::AssemblyAi => "wss://streaming.assemblyai.com/v3/ws",
        }
    }
}

/// 本机聚合网关预设。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LocalGatewayPreset {
    #[serde(rename = "magpie")]
    Magpie,
    #[serde(rename = "ollama")]
    Ollama,
    #[serde(rename = "one_api")]
    OneApi,
    #[serde(rename = "custom_loopback")]
    CustomLoopback,
}

impl LocalGatewayPreset {
    pub const fn default_base_url(self) -> &'static str {
        match self {
            Self::Magpie => "http://127.0.0.1:3425/v1",
            Self::Ollama => "http://127.0.0.1:11434/v1",
            Self::OneApi => "http://127.0.0.1:3000/v1",
            Self::CustomLoopback => "http://127.0.0.1:8080/v1",
        }
    }

    pub const fn default_key_requirement(self) -> KeyRequirement {
        match self {
            Self::Magpie | Self::Ollama | Self::CustomLoopback => KeyRequirement::Optional,
            Self::OneApi => KeyRequirement::Required,
        }
    }
}

/// 密钥是否必需（与鉴权请求头格式解耦）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KeyRequirement {
    #[serde(rename = "required")]
    Required,
    #[serde(rename = "optional")]
    Optional,
}

/// 鉴权请求头格式（每个协议族唯一对应一种鉴权头方案，严禁双头并喷密钥）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AuthHeaderScheme {
    #[serde(rename = "authorization_bearer")]
    AuthorizationBearer,
    /// Deepgram 专用：`Authorization: Token <key>`（用 Bearer 会被判为临时令牌而返回 401）。
    #[serde(rename = "authorization_token")]
    AuthorizationToken,
    /// AssemblyAI 专用：`Authorization: <key>`，不带任何前缀。
    #[serde(rename = "authorization_raw")]
    AuthorizationRaw,
    /// ElevenLabs 专用：`xi-api-key: <key>`。
    #[serde(rename = "xi_api_key")]
    XiApiKey,
    #[serde(rename = "x_goog_api_key")]
    XGoogApiKey,
    /// 豆包单框密钥方案：新版 API Key 走 `X-Api-Key`，旧版纯数字 `APPID:Token` 拆为互斥的 `X-Api-App-Key` + `X-Api-Access-Key`。
    #[serde(rename = "doubao_api_key_or_pair")]
    DoubaoApiKeyOrPair,
    /// 免密钥协议（如 Edge TTS），绝不附加任何鉴权请求头。
    #[serde(rename = "none")]
    None,
}

/// 唯一凭据绑定范围（仅由后端从最终有效请求 URL 确定性计算，客户端不得提交派生字段）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialBindingScope {
    pub protocol: ProviderProtocolFamily,
    /// `<scheme>://<ascii-lowercase-host>:<effective-port>`（IPv6 保留方括号如 `http://[::1]:11434`）
    pub canonical_origin: String,
    /// 已剥离协议操作后缀后的服务路径/租户前缀（例如 `""`、`"/tenant-a"`、`"/api/coding"`）
    pub approved_service_path_prefix: String,
}

/// 单条模型供应商账本记录（上限 32 条；不含任何明文或掩码密钥）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelProviderRecord {
    pub id: String,
    pub name: String,
    pub protocol: ProviderProtocolFamily,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway_preset: Option<LocalGatewayPreset>,
    pub enabled: bool,
    pub base_url: String,
    pub binding_scope: CredentialBindingScope,
    pub key_requirement: KeyRequirement,
    pub auth_header_scheme: AuthHeaderScheme,
    pub key_revision: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<ProviderModelEntry>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

/// 8 个正交业务用途槽位（将语音 Jev 与激光加工反馈拆分为独立槽位）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ModelSlotKind {
    #[serde(rename = "draw_image")]
    DrawImage,
    #[serde(rename = "draw_text")]
    DrawText,
    #[serde(rename = "laser_feedback")]
    LaserFeedback,
    #[serde(rename = "voice_llm")]
    VoiceLlm,
    #[serde(rename = "voice_vision")]
    VoiceVision,
    #[serde(rename = "voice_tts")]
    VoiceTts,
    #[serde(rename = "voice_asr")]
    VoiceAsr,
    #[serde(rename = "voice_jev")]
    VoiceJev,
}

impl ModelSlotKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DrawImage => "draw_image",
            Self::DrawText => "draw_text",
            Self::LaserFeedback => "laser_feedback",
            Self::VoiceLlm => "voice_llm",
            Self::VoiceVision => "voice_vision",
            Self::VoiceTts => "voice_tts",
            Self::VoiceAsr => "voice_asr",
            Self::VoiceJev => "voice_jev",
        }
    }

    /// 首版严格仅允许无状态文本槽（`voice_llm` 与 `draw_text`）配置单层备用槽。
    pub const fn allows_fallback(self) -> bool {
        matches!(self, Self::VoiceLlm | Self::DrawText)
    }
}

/// 生图接口方言选择。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ImageApiDialect {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "images_endpoint")]
    ImagesEndpoint,
    #[serde(rename = "chat_multimodal")]
    ChatMultimodal,
    #[serde(rename = "async_task")]
    AsyncTask,
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// 单层可选备用槽位引用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FallbackSlotRef {
    pub provider_id: String,
    pub model_id: String,
    pub expected_binding_scope: CredentialBindingScope,
    /// 本机模型（`LocalGateway`）配置云端备用时，须经用户显式确认外发范围方允许落库（docs/developer/safety/ai-providers.md §4.14）。
    #[serde(default, skip_serializing_if = "is_false")]
    pub cloud_egress_confirmed: bool,
}

/// 槽位可选业务附加参数（含浮点语速，派生 `PartialEq` 而不错误派生 `Eq`）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SlotExtras {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit_model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_dialect: Option<ImageApiDialect>,
    /// 自建声音克隆参考音频原话（仅允许在 `VoiceTts + GptSovits` 携带非空值）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_text: Option<String>,
}

impl SlotExtras {
    pub fn is_empty(&self) -> bool {
        self.voice.is_none()
            && self.speed.is_none()
            && self.edit_model_id.is_none()
            && self.image_dialect.is_none()
            && self.prompt_text.is_none()
    }
}

/// 槽位绑定状态（含浮点附加参数，派生 `PartialEq` 而非 `Eq`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", deny_unknown_fields)]
pub enum SlotBinding {
    /// 使用空结构体变体以配合内部标签 `deny_unknown_fields` 拒绝多余未知字段。
    #[serde(rename = "unbound")]
    Unbound {},
    #[serde(rename = "registry_ref")]
    RegistryRef {
        provider_id: String,
        model_id: String,
        expected_binding_scope: CredentialBindingScope,
        #[serde(default, skip_serializing_if = "SlotExtras::is_empty")]
        extras: SlotExtras,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<FallbackSlotRef>,
    },
}

/// 三态 Fail-Closed 账本生命周期判定结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RegistryLifecycleState {
    #[serde(rename = "uninitialized")]
    Uninitialized,
    #[serde(rename = "registry_active")]
    RegistryActive,
    #[serde(rename = "corrupted_or_inconsistent")]
    CorruptedOrInconsistent,
}

/// 校验供应商不可变主键（`1..=48` 位 ASCII `[a-z0-9_-]`）。
pub fn validate_provider_id(id: &str) -> Result<(), &'static str> {
    if id.is_empty() || id.len() > MAX_PROVIDER_ID_LEN {
        return Err("供应商 ID 长度必须在 1 到 48 个字符之间");
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        return Err("供应商 ID 仅允许小写字母、数字、下划线与短横线");
    }
    Ok(())
}

/// 校验供应商显示名（`1..=40` 个字符，禁控制字符）。
pub fn validate_provider_name(name: &str) -> Result<(), &'static str> {
    let trimmed = name.trim();
    let count = trimmed.chars().count();
    if count == 0 || count > MAX_PROVIDER_NAME_CHARS {
        return Err("供应商名称长度必须在 1 到 40 个字符之间");
    }
    if trimmed.chars().any(char::is_control) {
        return Err("供应商名称不能包含控制字符");
    }
    Ok(())
}

/// 校验通用模型 ID（`1..=120` 字符，仅允许 `[A-Za-z0-9/_.:@-]`，拒绝首尾 `/` 及空段、`.`、`..` 段防路由路径穿越）。
pub fn validate_model_id(id: &str) -> Result<&str, &'static str> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_MODEL_ID_CHARS {
        return Err("模型 ID 不能为空且不能超过 120 个字符");
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'.' | b':' | b'@' | b'-'))
    {
        return Err("模型 ID 包含非法字符");
    }
    if trimmed.starts_with('/')
        || trimmed.ends_with('/')
        || trimmed
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err("模型 ID 不能包含空段或路径跳转片段");
    }
    Ok(trimmed)
}

/// 校验并规范化 Gemini 原生 URL 路径内嵌的单段 `model_id`：
/// 剥离可选前导 `"models/"` 后，要求首字符为 ASCII 字母或数字，其余仅允许 `[A-Za-z0-9_.-]` 且严禁 `..`、`/`、`:`，防路径穿越与 `:action` 注入。
pub fn validate_gemini_model_id(raw: &str) -> Result<&str, &'static str> {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix("models/").unwrap_or(trimmed);
    if stripped.is_empty() || stripped.len() > MAX_MODEL_ID_CHARS {
        return Err("Gemini 模型 ID 为空或过长");
    }
    if !stripped
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
    {
        return Err("Gemini 模型 ID 必须以 ASCII 字母或数字开头");
    }
    if stripped.contains("..") {
        return Err("Gemini 模型 ID 不能包含路径跳转片段");
    }
    if !stripped
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    {
        return Err("Gemini 模型 ID 仅允许单段 ASCII 字母、数字、下划线、点号与短横线");
    }
    Ok(stripped)
}

/// 校验异步任务 `task_id` 白名单（`1..=128` 字符，仅 ASCII `[A-Za-z0-9_-]`），防止拼入轮询路径穿越。
pub fn validate_task_id(task_id: &str) -> Result<&str, &'static str> {
    if task_id.is_empty() || task_id.len() > MAX_TASK_ID_LEN {
        return Err("异步任务 ID 为空或过长");
    }
    if !task_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("异步任务 ID 包含非法字符");
    }
    Ok(task_id)
}

/// 校验并规范化槽位附加参数 `prompt_text`（自建声音克隆参考音频原话）：
/// - `None` 或仅含非控制空白字符归一化为 `Ok(None)`；
/// - 非空值仅允许在 `(ModelSlotKind::VoiceTts, ProviderProtocolFamily::GptSovits)` 携带，
///   且长度不超过 [`MAX_PROMPT_TEXT_CHARS`]（500 字符）、不含任何控制字符。
pub fn validate_slot_prompt_text(
    slot: ModelSlotKind,
    protocol: ProviderProtocolFamily,
    prompt_text: Option<&str>,
) -> Result<Option<&str>, &'static str> {
    let Some(raw) = prompt_text else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        if raw.chars().any(char::is_control) {
            return Err("参考音频原话不能包含控制字符");
        }
        return Ok(None);
    }
    if slot != ModelSlotKind::VoiceTts || protocol != ProviderProtocolFamily::GptSovits {
        return Err("仅 voice_tts 槽位的 gpt_sovits 协议允许设置参考音频原话（prompt_text）");
    }
    if trimmed.chars().count() > MAX_PROMPT_TEXT_CHARS {
        return Err("参考音频原话不能超过 500 个字符");
    }
    if trimmed.chars().any(char::is_control) {
        return Err("参考音频原话不能包含控制字符");
    }
    Ok(Some(trimmed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_provider_record_vendor_and_region_are_backward_compatible() {
        let legacy_json = serde_json::json!({
            "id": "prov_legacy",
            "name": "旧版百炼",
            "protocol": "dashscope",
            "enabled": true,
            "base_url": "https://dashscope.aliyuncs.com/compatible-mode/v1",
            "binding_scope": {
                "protocol": "dashscope",
                "canonical_origin": "https://dashscope.aliyuncs.com:443",
                "approved_service_path_prefix": ""
            },
            "key_requirement": "required",
            "auth_header_scheme": "authorization_bearer",
            "key_revision": 1,
            "created_at_ms": 1_700_000_000_000u64,
            "updated_at_ms": 1_700_000_000_000u64
        });

        let decoded: ModelProviderRecord = serde_json::from_value(legacy_json)
            .expect("旧版 JSON 不含 vendor_id/region_id 必须兼容");
        assert_eq!(decoded.vendor_id, None);
        assert_eq!(decoded.region_id, None);

        let reencoded = serde_json::to_value(&decoded).expect("序列化成功");
        let obj = reencoded.as_object().expect("JSON 对象");
        assert!(!obj.contains_key("vendor_id"));
        assert!(!obj.contains_key("region_id"));

        let mut with_catalog = decoded;
        with_catalog.vendor_id = Some("dashscope".to_owned());
        with_catalog.region_id = Some("cn_beijing".to_owned());
        let encoded_new = serde_json::to_value(&with_catalog).expect("序列化新字段成功");
        assert_eq!(encoded_new["vendor_id"], "dashscope");
        assert_eq!(encoded_new["region_id"], "cn_beijing");

        let roundtrip: ModelProviderRecord =
            serde_json::from_value(encoded_new).expect("含 vendor_id/region_id 反序列化成功");
        assert_eq!(roundtrip, with_catalog);

        // 仅设置 vendor_id 时省略 region_id
        let mut vendor_only = with_catalog;
        vendor_only.region_id = None;
        let encoded_vendor_only = serde_json::to_value(&vendor_only).expect("序列化成功");
        assert_eq!(encoded_vendor_only["vendor_id"], "dashscope");
        assert!(
            !encoded_vendor_only
                .as_object()
                .expect("JSON 对象")
                .contains_key("region_id")
        );

        // deny_unknown_fields 仍严格拒绝未知字段
        let mut bad_json = serde_json::to_value(&vendor_only).expect("序列化成功");
        bad_json
            .as_object_mut()
            .expect("JSON 对象")
            .insert("rogue_field".to_owned(), serde_json::json!(true));
        assert!(serde_json::from_value::<ModelProviderRecord>(bad_json).is_err());
    }
}
