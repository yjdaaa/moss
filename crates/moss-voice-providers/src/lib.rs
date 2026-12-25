//! MOSS 内置语音服务的模型提供方（`docs/integration/moss-native-voice-spec.md` §5.1、§7，NV3 起）。
//!
//! - [`Asr`] / [`Llm`] / [`Tts`]：对话编排只依赖这三个接口，测试用假实现，NV6 / NV7 增加本地与流式厂商实现；
//! - [`openai`]：OpenAI 兼容的 `/audio/transcriptions`、`/chat/completions`（流式 + 工具调用）、`/audio/speech`；
//! - [`text`]：切句（首句遇逗号即送合成）、Markdown 与表情清洗、表情映射；
//! - [`history`]：对话消息与按长度预算截断（esp32-server 没有上限，这里补上）；
//! - [`wav`]：WAV 编解码（识别上传、合成结果解析）；
//! - [`local`]：本地模型辅助程序 `moss-voice-local` 的客户端（NV6：Silero 判停、SenseVoice 识别、Kokoro 合成）；
//! - [`doubao`]：豆包（火山引擎）流式识别与双向流式合成（NV7，协议移植自 univoice `021113f`，MIT）；
//! - [`deepgram`]：Deepgram 流式识别与 Aura 朗读；[`assemblyai`]：AssemblyAI v3 流式识别；
//! - [`fish`]：Fish Audio 流式合成；[`elevenlabs`]：ElevenLabs 流式合成与音色列表（均为官方 HTTP 接口）；
//! - [`resample`]：线性插值重采样（会话与豆包识别共用）。
//!
//! 错误信息只描述原因，**不含地址与密钥**（不使用 reqwest 的原始错误描述，它会带上完整地址）。

pub mod assemblyai;
pub mod audio_cpp;
pub mod dashscope;
pub mod deepgram;
pub mod doubao;
pub mod edge;
pub mod elevenlabs;
pub mod fish;
pub mod gpt_sovits;
mod history;
pub mod local;
pub mod openai;
mod pcm_stream;
pub mod resample;
pub mod speech_cpp;
#[cfg(test)]
mod test_http;
pub mod text;
pub mod vision;
pub mod wav;

use std::fmt;
use std::future::Future;
use std::pin::Pin;

pub use history::{
    ChatMessage, FunctionCall, Role, ToolCall, ToolSpec, compact_stale_history,
    compact_stale_tool_results, truncate_history,
};
pub use moss_ai_protocol::error::{FailureStage, UpstreamError};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 诊断分类（闭集，2026-11-07 技术书 n68）：语音中心“记录与诊断”按它给每条事件和每个提供方错误
/// 贴上“是哪一类问题”的标签，前端在 `voiceState.js` 的 `VOICE_DIAG_CATEGORIES` 里映射成大白话原因与下一步。
///
/// - `general`：一般流程（连接、识别完成、播放完成等正常记录）
/// - `network`：网络（连不上、超时、域名解析失败、TLS 证书、连接中途断开）
/// - `auth`：密钥或权限（HTTP 401 / 403、密钥缺失）
/// - `quota`：额度（HTTP 402 余额不足、HTTP 429 太频繁或额度用完）
/// - `config`：配置（地址、模型名、参数填写不对，HTTP 400 / 404 / 重定向）
/// - `device`：小智设备（断线、握手超时、设备工具调用失败、授权）
/// - `firmware`：固件与资源包（OTA、固件下载、唤醒词资源包）
/// - `model`：模型服务本身（云端 5xx、返回内容异常、本地模型程序出错）
/// - `audio`：声音处理（解码、判停、播放、音乐）
/// - `internal`：MOSS 程序内部（锁、线程、数据库、序列化）
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum DiagCategory {
    #[default]
    General,
    Network,
    Auth,
    Quota,
    Config,
    Device,
    Firmware,
    Model,
    Audio,
    Internal,
}

impl DiagCategory {
    pub const ALL: [DiagCategory; 10] = [
        Self::General,
        Self::Network,
        Self::Auth,
        Self::Quota,
        Self::Config,
        Self::Device,
        Self::Firmware,
        Self::Model,
        Self::Audio,
        Self::Internal,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Network => "network",
            Self::Auth => "auth",
            Self::Quota => "quota",
            Self::Config => "config",
            Self::Device => "device",
            Self::Firmware => "firmware",
            Self::Model => "model",
            Self::Audio => "audio",
            Self::Internal => "internal",
        }
    }
}

/// 提供方错误：给用户看的中文原因（`message`），不含地址与密钥。
///
/// 2026-11-07（n68）：另带诊断分类 `category`、可选的下一步建议 `hint`（大白话）与技术细节 `detail`
/// （底层错误或服务方原话，已经 [`scrub_diagnostic_text`] 去掉密钥、带凭据的地址与 IP）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderError {
    pub message: String,
    pub category: DiagCategory,
    pub hint: Option<String>,
    pub detail: Option<String>,
    /// 是否因对话中等待大模型首个输出（含思考内容与工具调用增量）超时而终止（供上层区分 8 秒完全无输出与常规超时）。
    pub first_token_timeout: bool,
    /// 纯诊断标记：请求发送后发生读超时/总时限超时（仅供测试路径归类 `timeout`，绝不参与 `allows_stateless_failover` / `is_connect_failed`）。
    pub transport_timeout: bool,
    /// Phase 4 / A07：结构化上游故障分类（精确区分建连失败 / 429 / 5xx / 首字超时 vs 确定性 4xx 与内嵌错误）。
    pub upstream_error: Option<moss_ai_protocol::error::UpstreamError>,
}

impl ProviderError {
    /// 默认归为“模型服务”类；能判断具体原因时改用 [`Self::with_category`]。
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            category: DiagCategory::Model,
            hint: None,
            detail: None,
            first_token_timeout: false,
            transport_timeout: false,
            upstream_error: None,
        }
    }

    pub fn with_category(category: DiagCategory, message: impl Into<String>) -> Self {
        Self {
            category,
            ..Self::new(message)
        }
    }

    pub fn mark_first_token_timeout(mut self) -> Self {
        self.first_token_timeout = true;
        self
    }

    pub fn mark_transport_timeout(mut self) -> Self {
        self.transport_timeout = true;
        self
    }

    pub fn with_upstream_error(mut self, err: moss_ai_protocol::error::UpstreamError) -> Self {
        self.upstream_error = Some(err);
        self
    }

    /// 无状态文本槽（`voice_llm`）在 `TurnFailoverLedger` 全部为 `false` 时，本错误是否允许触发单层切备：
    /// - 存在结构化 `upstream_error` 时，严格遵循 Rank 0 `UpstreamError::allows_stateless_failover()`（确定性 4xx 即便读错误体超时也恒返回 `false`，断言 A07）；
    /// - 无结构化错误（如本地 mock 测试）时回退 `first_token_timeout`。
    pub fn allows_stateless_failover(&self) -> bool {
        match &self.upstream_error {
            Some(err) => err.allows_stateless_failover(),
            None => self.first_token_timeout,
        }
    }

    pub fn is_connect_failed(&self) -> bool {
        matches!(
            self.upstream_error.as_ref().map(|e| e.kind),
            Some(moss_ai_protocol::error::UpstreamErrorKind::ConnectFailed)
        )
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        let hint = hint.into();
        self.hint = (!hint.trim().is_empty()).then_some(hint);
        self
    }

    /// 技术细节：写入前统一脱敏，空串不记。
    pub fn detail(mut self, detail: impl AsRef<str>) -> Self {
        let detail = scrub_diagnostic_text(detail.as_ref());
        self.detail = (!detail.trim().is_empty()).then_some(detail);
        self
    }

    /// 在原因前加一段说明（如“流式识别失败，改用整段识别：”），分类、建议与细节保持不变。
    pub fn prefixed(mut self, prefix: &str) -> Self {
        self.message = format!("{prefix}{}", self.message);
        self
    }
}

impl From<String> for ProviderError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

/// Display 只输出原因；有技术细节时附在括号里，不丢信息。
impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)?;
        if let Some(detail) = &self.detail {
            write!(f, "（原始信息：{detail}）")?;
        }
        Ok(())
    }
}

pub use laser_runtime::redact::{scrub_diagnostic_text, scrub_text_with_options};

impl std::error::Error for ProviderError {}

/// 单声道 16 位 PCM。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pcm {
    pub samples: Vec<i16>,
    pub sample_rate: u32,
}

/// 语音识别：一段完整的话 → 文字。
pub trait Asr: Send + Sync {
    fn transcribe<'a>(
        &'a self,
        pcm: &'a [i16],
        sample_rate: u32,
    ) -> BoxFuture<'a, Result<String, ProviderError>>;
}

/// 流式识别（NV7）：用户开始说话时建立连接，边说边送音频，说完后只需等最后一包的结果。
pub trait StreamingAsr: Send + Sync {
    /// 开始一段识别（音频为 16 kHz 单声道）。立即返回；连接在后台建立，期间送入的音频先缓存。
    /// 必须在 tokio 运行时中调用。
    fn start(&self) -> AsrStream;
}

/// 一段进行中的流式识别。丢弃时中止后台任务（打断、重新拾音）。
pub struct AsrStream {
    audio: Option<tokio::sync::mpsc::UnboundedSender<Vec<i16>>>,
    result: tokio::sync::oneshot::Receiver<Result<String, ProviderError>>,
    task: tokio::task::JoinHandle<()>,
    /// 只保留最新中间文字，避免说话期间事件无界积压。
    interim: Option<tokio::sync::watch::Receiver<String>>,
}

impl AsrStream {
    /// 由实现方构造：后台任务从 `audio` 读音频（发送端关闭即说完），把最终文字送到 `result`。
    pub fn new(
        audio: tokio::sync::mpsc::UnboundedSender<Vec<i16>>,
        result: tokio::sync::oneshot::Receiver<Result<String, ProviderError>>,
        task: tokio::task::JoinHandle<()>,
    ) -> Self {
        Self {
            audio: Some(audio),
            result,
            task,
            interim: None,
        }
    }

    pub fn with_interim(mut self, interim: tokio::sync::watch::Receiver<String>) -> Self {
        self.interim = Some(interim);
        self
    }

    /// 收音期间等待下一次中间结果；提供方没有此能力或已关闭时不忙轮询。
    pub async fn next_interim(&mut self) -> String {
        if let Some(interim) = &mut self.interim
            && interim.changed().await.is_ok()
        {
            return interim.borrow_and_update().clone();
        }
        std::future::pending().await
    }

    /// 同步读取当前已到达的最新中间文字（消除 SpeechEnd 与 watch 通知的调度竞态）。
    pub fn latest_interim(&self) -> Option<String> {
        self.interim
            .as_ref()
            .map(|rx| rx.borrow().clone())
            .filter(|s| !s.is_empty())
    }

    /// 送入一段 16 kHz 音频（不阻塞；连接失败后送入的音频被丢弃，错误在 [`Self::finish`] 返回）。
    pub fn feed(&self, pcm: &[i16]) {
        if let Some(audio) = &self.audio
            && !pcm.is_empty()
        {
            let _ = audio.send(pcm.to_vec());
        }
    }

    /// 说完：等待最终结果。
    pub async fn finish(mut self) -> Result<String, ProviderError> {
        self.audio = None;
        (&mut self.result)
            .await
            .unwrap_or_else(|_| Err(ProviderError::new("流式识别意外结束")))
    }
}

impl Drop for AsrStream {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// 大模型单次请求的输入用量与前缀缓存命中统计（服务商未返回对应字段时记为 `None`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LlmUsage {
    pub prompt_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_prompt_tokens: Option<u64>,
}

/// 大模型的一次回复：完整文字、工具调用与可选输入用量。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LlmReply {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Option<LlmUsage>,
}

/// 大模型：流式生成，文字增量随到随发给 `deltas`，结束时返回完整回复。
pub trait Llm: Send + Sync {
    fn chat<'a>(
        &'a self,
        messages: &'a [ChatMessage],
        tools: &'a [ToolSpec],
        deltas: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> BoxFuture<'a, Result<LlmReply, ProviderError>>;

    /// 对话中调用大模型：为“首个输出（含 `<think>` 思考内容、正文或工具调用完结）”单独施加 `first_token_timeout` 上限，
    /// 一旦出现任意非空增量输出，后续流式间隔仍按提供方原有空闲超时运行。
    fn chat_dialog<'a>(
        &'a self,
        messages: &'a [ChatMessage],
        tools: &'a [ToolSpec],
        deltas: tokio::sync::mpsc::UnboundedSender<String>,
        first_token_timeout: std::time::Duration,
    ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
        Box::pin(async move {
            let (proxy_tx, mut proxy_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
            let mut chat_fut = self.chat(messages, tools, proxy_tx);
            let mut got_first = false;
            let mut rx_open = true;
            let first_deadline = tokio::time::Instant::now() + first_token_timeout;
            let mut finished: Option<Result<LlmReply, ProviderError>> = None;

            while finished.is_none() && !got_first {
                tokio::select! {
                    biased;
                    maybe_delta = proxy_rx.recv(), if rx_open => {
                        if let Some(delta) = maybe_delta {
                            if !delta.is_empty() {
                                got_first = true;
                            }
                            let _ = deltas.send(delta);
                        } else {
                            rx_open = false;
                        }
                    }
                    res = &mut chat_fut => {
                        finished = Some(res);
                    }
                    _ = tokio::time::sleep_until(first_deadline) => {
                        return Err(openai::llm_first_token_timeout_error(first_token_timeout));
                    }
                }
            }

            if let Some(res) = finished {
                while let Ok(delta) = proxy_rx.try_recv() {
                    let _ = deltas.send(delta);
                }
                return res;
            }

            loop {
                tokio::select! {
                    biased;
                    maybe_delta = proxy_rx.recv(), if rx_open => {
                        match maybe_delta {
                            Some(delta) => {
                                let _ = deltas.send(delta);
                            }
                            None => {
                                rx_open = false;
                            }
                        }
                    }
                    res = &mut chat_fut => {
                        while let Ok(delta) = proxy_rx.try_recv() {
                            let _ = deltas.send(delta);
                        }
                        return res;
                    }
                }
            }
        })
    }

    /// 对话中调用大模型并显式传入本轮是否已满足原生联网搜索的闸门放行条件（`allow_web_search`）。
    /// 未等 `TurnGate` 放行的抢跑轮次传入 `false`，防止会话判关与模型发请求之间热开联网开关造成抢跑计费。
    fn chat_dialog_gated<'a>(
        &'a self,
        messages: &'a [ChatMessage],
        tools: &'a [ToolSpec],
        deltas: tokio::sync::mpsc::UnboundedSender<String>,
        first_token_timeout: std::time::Duration,
        _allow_web_search: bool,
    ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
        self.chat_dialog(messages, tools, deltas, first_token_timeout)
    }

    /// 当前大模型标识（供兜底切换事件记录，不含地址与密钥；默认 `None`）。
    fn model_name(&self) -> Option<String> {
        None
    }

    /// 当前请求是否会附带服务端原生联网搜索（开启时有上游检索与计费副作用，抢跑轮次须先等 `TurnGate` 放行；默认 `false`）。
    fn uses_native_web_search(&self) -> bool {
        false
    }
}

/// 语音合成：一句话 → PCM（采样率由提供方决定，调用方重采样）。
pub trait Tts: Send + Sync {
    fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>>;

    /// 流式合成（NV7）：音频分段到达时依次送给 `chunks`，第一段到达即可开始播放。
    /// 默认整句合成后一次送出；流式厂商覆盖此方法。
    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        chunks: tokio::sync::mpsc::UnboundedSender<Pcm>,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async move {
            let pcm = self.synthesize(text).await?;
            let _ = chunks.send(pcm);
            Ok(())
        })
    }

    /// 当前合成实际使用的模型标识（供降级事件与 `turn_end` 过程记录展示兜底模型名，默认 `None`）。
    fn model_name(&self) -> Option<String> {
        None
    }

    /// 音色身份：同一身份念同一句话，声音应当相同，固定话术可以落盘复用。只由**按量计费的云端合成**提供；
    /// 本机与自建服务合成不花钱、同名音色又常被换掉，返回 `None` 表示不落盘（默认）。
    fn voice_identity(&self) -> Option<String> {
        None
    }

    /// 首句在逗号等非句末停顿处切分的最小可读字数（默认 6 字保证云端与整句合成首响；
    /// 本地自回归流式大模型如 Qwen3-TTS 首帧仅约 30～80ms，放宽至 16 字避免半句硬切造成上下半句音调跳变）。
    fn first_pause_min_chars(&self) -> usize {
        text::DEFAULT_FIRST_PAUSE_MIN_CHARS
    }

    /// 是否允许在语音服务启动时批量预合成固定话术与过渡垫音（默认 `true`）。
    /// 自建单卡克隆服务（`GptSovitsTts`）覆盖为 `false`，避免启动瞬间连续合成三十余句堵死单张显卡。
    fn supports_startup_prewarm(&self) -> bool {
        true
    }
}

/// 云端合成的音色身份（见 [`Tts::voice_identity`]）；本机回环地址不提供。地址里不含密钥。
pub(crate) fn cloud_voice_identity(
    url: &str,
    model: &str,
    voice: &str,
    speed: f32,
) -> Option<String> {
    (!openai::is_loopback_url(url)).then(|| format!("{url}\0{model}\0{voice}\0{speed}"))
}

/// 服务端返回的错误说明：截断，含地址或疑似密钥时不回显（服务端可能把请求内容带回来）。
pub(crate) fn safe_hint(text: &str) -> String {
    upstream_text(text)
        .map(|short| format!("：{short}"))
        .unwrap_or_default()
}

/// 服务方原话（截断到 120 字）；含地址或疑似密钥时不保留。
pub(crate) fn upstream_text(text: &str) -> Option<String> {
    let short: String = text.trim().chars().take(120).collect();
    if short.is_empty() || short.contains("http") || short.contains("sk-") || short.contains("wss:")
    {
        None
    } else {
        Some(short)
    }
}

#[cfg(test)]
mod diag_tests {
    use super::*;

    #[test]
    fn scrub_masks_secrets_url_credentials_and_ips_but_keeps_reason() {
        let raw = "tcp connect error 192.168.1.23:8000 Bearer abc.def token=xyz sk-live-1 https://user:pw@10.0.0.2:8443/v1/chat?key=k1 Connection refused (os error 61)";
        let out = scrub_diagnostic_text(raw);
        for leak in [
            "192.168.1.23",
            "abc.def",
            "xyz",
            "sk-live-1",
            "user:pw",
            "10.0.0.2",
            "k1",
        ] {
            assert!(!out.contains(leak), "{leak} leaked: {out}");
        }
        assert!(out.contains("<ip>:8000"), "{out}");
        assert!(
            out.contains("https://[REDACTED]@<ip>:8443/v1/chat?[REDACTED]"),
            "{out}"
        );
        assert!(out.contains("Connection refused (os error 61)"), "{out}");
        assert_eq!(
            scrub_diagnostic_text("固件 2.2.0 版本 1.2"),
            "固件 2.2.0 版本 1.2",
            "三段版本号不是 IP"
        );
        let long = "字".repeat(2500);
        assert!(
            scrub_diagnostic_text(&long).ends_with("…（已截断）"),
            "超长时明确标注截断"
        );
    }

    #[test]
    fn scrub_masks_space_separated_auth_kv_json_and_preserves_counter_words() {
        let cases = [
            (
                "Bearer fake_val",
                vec!["fake_val"],
                vec!["Bearer [REDACTED]"],
            ),
            (
                "Bearer   fake_val",
                vec!["fake_val"],
                vec!["Bearer   [REDACTED]"],
            ),
            (
                "Authorization Bearer fake_val",
                vec!["fake_val"],
                vec!["Authorization Bearer [REDACTED]"],
            ),
            (
                "Authorization: Bearer fake_val",
                vec!["fake_val"],
                vec!["Authorization: Bearer [REDACTED]"],
            ),
            (
                "api_key: fake_val api_key = fake_v2 api_key fake_v3",
                vec!["fake_val", "fake_v2", "fake_v3"],
                vec![
                    "api_key: [REDACTED]",
                    "api_key = [REDACTED]",
                    "api_key [REDACTED]",
                ],
            ),
            (
                "password fake_pw --token fake_tok",
                vec!["fake_pw", "fake_tok"],
                vec!["password [REDACTED]", "--token [REDACTED]"],
            ),
            (
                r#"{"token":"fake_json","material":"椴木"}"#,
                vec!["fake_json"],
                vec![r#"{"token":"[REDACTED]","material":"椴木"}"#],
            ),
            (
                "wss://fakeuser:fakepass@example.invalid/ws?k=fake1&token=fake2",
                vec!["fakeuser", "fakepass", "fake1", "fake2"],
                vec!["wss://[REDACTED]@example.invalid/ws?[REDACTED]"],
            ),
            (
                r#"{\"api_key\":\"abc123\",\"password\":\"x-secret\"}"#,
                vec!["abc123", "x-secret"],
                vec![r#"{\"api_key\":\"[REDACTED]\",\"password\":\"[REDACTED]\"}"#],
            ),
            (
                "dbPassword=hunter2 accessToken=abc authToken=ghi nestedSecret=jkl",
                vec!["hunter2", "abc", "ghi", "jkl"],
                vec![
                    "dbPassword=[REDACTED]",
                    "accessToken=[REDACTED]",
                    "authToken=[REDACTED]",
                    "nestedSecret=[REDACTED]",
                ],
            ),
            (
                "Basic already-basic https://test.invalid/?a=hidden",
                vec!["already-basic", "hidden"],
                vec!["Basic [REDACTED]", "https://test.invalid/?[REDACTED]"],
            ),
            (
                "authToken 测试凭据",
                vec!["测试凭据"],
                vec!["authToken [REDACTED]"],
            ),
            ("tokens_used: 120", vec![], vec!["tokens_used: 120"]),
        ];
        for (input, forbidden, expected) in cases {
            let out = scrub_text_with_options(input, false, 2000, false).0;
            for secret in &forbidden {
                assert!(!out.contains(secret), "{secret} leaked in {out}");
            }
            for needle in &expected {
                assert!(out.contains(needle), "expected {needle} in {out}");
            }
            assert_eq!(scrub_diagnostic_text(&out), out, "二次脱敏必须保持原样");
        }
    }

    #[test]
    fn provider_error_keeps_category_hint_and_scrubbed_detail() {
        let error = ProviderError::with_category(DiagCategory::Auth, "大模型密钥不对")
            .hint("重新填写密钥")
            .detail("401 Unauthorized token=abc");
        assert_eq!(error.category, DiagCategory::Auth);
        assert_eq!(error.hint.as_deref(), Some("重新填写密钥"));
        assert!(error.detail.as_deref().unwrap().contains("[REDACTED]"));
        assert!(!error.to_string().contains("abc"));
        assert!(error.to_string().starts_with("大模型密钥不对"));
        assert_eq!(ProviderError::new("x").category, DiagCategory::Model);
        let json = serde_json::to_value(DiagCategory::ALL).unwrap();
        assert_eq!(
            json,
            serde_json::json!([
                "general", "network", "auth", "quota", "config", "device", "firmware", "model",
                "audio", "internal"
            ])
        );
        for category in DiagCategory::ALL {
            assert_eq!(serde_json::to_value(category).unwrap(), category.as_str());
        }
    }
}
