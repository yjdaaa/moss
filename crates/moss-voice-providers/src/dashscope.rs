//! 千问 AI / 阿里云百炼（DashScope）原生语音合成与声音克隆客户端（n123）。
//!
//! - 语音合成：按型号选择多模态接口或 SpeechSynthesizer，开启 `X-DashScope-SSE: enable`
//!   流式接收 24 kHz 16-bit 单声道 PCM（`output.audio.data` Base64），首包到达即推送播放，同时兼容非流式 JSON 回退；
//! - 声音克隆：`POST <origin>/api/v1/services/audio/tts/customization`（`model = "voice-enrollment"`），
//!   支持上传本机 3～60 秒参考音频的 Base64 Data URI（无需额外公网 OSS），创建后轮询 `query_voice` 直至 `status == "OK"`；
//! - 错误信息与日志绝不包含 API Key 或完整带参 URL。

use std::time::Duration;

use base64::Engine as _;
use moss_ai_protocol::ssrf::{
    MediaUrlKind, allowed_resolved_addresses, validate_media_download_url,
};
use moss_ai_protocol::url::{
    dashscope_tts_url_for_model, is_dashscope_multimodal_tts_model, validate_http_audio_model,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::time::Instant;

use crate::openai::{
    AUDIO_TIMEOUT, MAX_AUDIO_BYTES, MAX_ERROR_BYTES, SseDecoder, check_status, client_for_url,
    describe_send_error, no_retry_client_for_url, read_body,
};
use crate::wav::decode_wav;
use crate::{BoxFuture, DiagCategory, Pcm, ProviderError, Tts};

pub const TTS_SAMPLE_RATE: u32 = 24_000;
pub const DEFAULT_API_BASE_URL: &str = "https://maas.qianwenaiapi.com/api/v1";
pub const DEFAULT_TTS_MODEL: &str = "qwen-audio-3.1-tts-flash";

const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(20);
const STREAM_TOTAL_TIMEOUT: Duration = Duration::from_secs(60);
const CLONE_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const CLONE_TOTAL_TIMEOUT: Duration = Duration::from_secs(60);
const CLONE_POLL_INTERVAL: Duration = Duration::from_millis(750);
const CLONE_MAX_POLLS: usize = 100;
const MAX_CLONE_RAW_BYTES: usize = 7 * 1024 * 1024;
const MAX_SSE_STREAM_BYTES: usize = MAX_AUDIO_BYTES * 2;

fn is_loopback_host(host: &str) -> bool {
    moss_ai_protocol::ssrf::is_loopback_host(host)
}

fn sanitize_short_token(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .take(48)
        .collect();
    if cleaned.is_empty() {
        fallback.to_owned()
    } else {
        cleaned
    }
}

/// 规范化千问 / 百炼 `/api/v1` 基础地址（统一复用 Rank 0 `moss-ai-protocol::url`，保留中转租户路径前缀）。
pub fn dashscope_api_base_url(input: &str) -> String {
    moss_ai_protocol::url::dashscope_api_base_url(input)
}

pub fn dashscope_tts_url(input: &str) -> String {
    moss_ai_protocol::url::dashscope_tts_url(input)
}

pub fn dashscope_customization_url(input: &str) -> String {
    moss_ai_protocol::url::dashscope_customization_url(input)
}

fn validate_endpoint_and_key(label: &str, url: &str, api_key: &str) -> Result<(), ProviderError> {
    if !(url.starts_with("http://") || url.starts_with("https://"))
        || url
            .chars()
            .any(|c| c.is_whitespace() || c == '<' || c == '>')
    {
        return Err(ProviderError::with_category(
            DiagCategory::Config,
            format!("{label}地址无效（须以 https:// 开头）"),
        ));
    }
    let parsed = reqwest::Url::parse(url).map_err(|_| {
        ProviderError::with_category(DiagCategory::Config, format!("{label}地址格式无效"))
    })?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ProviderError::with_category(
            DiagCategory::Config,
            format!("{label}地址不能包含账号或密码"),
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(ProviderError::with_category(
            DiagCategory::Config,
            format!("{label}地址不能包含查询参数或 # 片段，请将密钥填在 API Key 栏"),
        ));
    }
    let host = parsed.host_str().ok_or_else(|| {
        ProviderError::with_category(DiagCategory::Config, format!("{label}地址缺少主机名"))
    })?;
    if parsed.scheme() == "http" && !is_loopback_host(host) {
        return Err(ProviderError::with_category(
            DiagCategory::Config,
            format!("{label}云端地址必须使用 https://（仅本机回环测试允许 http://）"),
        ));
    }
    let key = api_key.trim();
    if key.is_empty() {
        return Err(ProviderError::with_category(
            DiagCategory::Auth,
            format!("{label}缺少密钥"),
        ));
    }
    if key.starts_with("sk-sp-") {
        return Err(ProviderError::with_category(
            DiagCategory::Auth,
            format!("{label}不支持 sk-sp- 套餐密钥：请使用千问 / 百炼按量付费 API Key（sk- 开头）"),
        ));
    }
    Ok(())
}

fn validate_audio_download_url(
    tts_endpoint: &str,
    audio_url: &str,
) -> Result<(reqwest::Url, MediaUrlKind), ProviderError> {
    let (url, kind) =
        validate_media_download_url(tts_endpoint, audio_url, true).map_err(|reason| {
            ProviderError::with_category(
                DiagCategory::Model,
                format!("千问语音合成音频下载失败，{reason}"),
            )
        })?;
    // 在 lookup_host 前拦截内网域名，避免向本机解析器发出 DNS 或 mDNS 查询。
    if url
        .host_str()
        .is_some_and(|host| host.ends_with(".local") || host.ends_with(".internal"))
    {
        return Err(ProviderError::with_category(
            DiagCategory::Model,
            "千问语音合成音频地址禁止指向内网",
        ));
    }
    Ok((url, kind))
}

fn checked_audio_addresses(
    kind: MediaUrlKind,
    mut addresses: Vec<std::net::SocketAddr>,
) -> Result<Vec<std::net::SocketAddr>, ProviderError> {
    // 只按下载目标分类，不能让回环合成端点给外部域名的 DNS 结果授予回环权限。
    if !allowed_resolved_addresses(&addresses, kind == MediaUrlKind::SameOriginLoopback) {
        return Err(ProviderError::with_category(
            DiagCategory::Model,
            "千问语音合成音频下载地址解析到不允许的 IP，已拦截",
        ));
    }
    addresses.truncate(16);

    Ok(addresses)
}

async fn download_fallback_audio(
    label: &str,
    tts_endpoint: &str,
    audio_url: &str,
    deadline: Instant,
) -> Result<Vec<u8>, ProviderError> {
    let (safe_url, kind) = validate_audio_download_url(tts_endpoint, audio_url)?;
    let raw_host = safe_url.host_str().ok_or_else(|| {
        ProviderError::with_category(DiagCategory::Model, "千问语音合成返回的音频地址缺少主机名")
    })?;
    let clean_host = raw_host.trim_matches(['[', ']']);
    let port = safe_url.port_or_known_default().ok_or_else(|| {
        ProviderError::with_category(DiagCategory::Model, "千问语音合成返回的音频地址端口无效")
    })?;
    let lookup_budget = AUDIO_TIMEOUT.min(deadline.saturating_duration_since(Instant::now()));
    if lookup_budget.is_zero() {
        return Err(ProviderError::with_category(
            DiagCategory::Network,
            "千问语音合成总耗时超时",
        ));
    }
    let (is_ip_literal, addresses) = if let Ok(ip) = clean_host.parse::<std::net::IpAddr>() {
        (true, vec![std::net::SocketAddr::new(ip, port)])
    } else {
        let addrs: Vec<std::net::SocketAddr> =
            tokio::time::timeout(lookup_budget, tokio::net::lookup_host((clean_host, port)))
                .await
                .map_err(|_| {
                    ProviderError::with_category(
                        DiagCategory::Network,
                        "千问语音合成音频地址解析超时",
                    )
                })?
                .map_err(|_| {
                    ProviderError::with_category(
                        DiagCategory::Network,
                        "千问语音合成音频地址解析失败",
                    )
                })?
                .collect();
        if addrs.is_empty() {
            return Err(ProviderError::with_category(
                DiagCategory::Network,
                "千问语音合成音频地址未解析出可用 IP",
            ));
        }
        (false, addrs)
    };
    let addresses = checked_audio_addresses(kind, addresses)?;

    let req_budget = AUDIO_TIMEOUT.min(deadline.saturating_duration_since(Instant::now()));
    if req_budget.is_zero() {
        return Err(ProviderError::with_category(
            DiagCategory::Network,
            "千问语音合成总耗时超时",
        ));
    }
    // 统一使用 Rank 0 无鉴权防 SSRF 下载客户端基线（修复原先大写 "MOSS/" User-Agent 漂移，强制 no_proxy 与禁重定向）。
    let mut builder = moss_ai_protocol::http_client::async_client_builder(
        moss_ai_protocol::http_client::HttpClientOptions {
            connect_timeout: Duration::from_secs(10).min(req_budget),
            no_proxy: true,
            disable_retries: true,
        },
    )
    .https_only(safe_url.scheme() == "https")
    .timeout(req_budget);
    if !is_ip_literal {
        builder = builder.resolve_to_addrs(clean_host, &addresses);
    }
    let pinned = builder.build().map_err(|err| {
        ProviderError::with_category(
            DiagCategory::Network,
            format!("{label}初始化下载连接失败：{err}"),
        )
    })?;
    let dl = tokio::time::timeout(req_budget, pinned.get(safe_url).send())
        .await
        .map_err(|_| ProviderError::with_category(DiagCategory::Network, "千问语音合成下载超时"))?
        .map_err(|error| describe_send_error(label, &error))?;
    let dl = check_status(label, dl).await?;
    let body_budget = AUDIO_TIMEOUT.min(deadline.saturating_duration_since(Instant::now()));
    if body_budget.is_zero() {
        return Err(ProviderError::with_category(
            DiagCategory::Network,
            "千问语音合成总耗时超时",
        ));
    }
    tokio::time::timeout(body_budget, read_body(label, dl, MAX_AUDIO_BYTES))
        .await
        .map_err(|_| ProviderError::with_category(DiagCategory::Network, "千问语音合成下载超时"))?
}

fn dashscope_json_error(label: &str, payload: &Value) -> Option<ProviderError> {
    let code = payload
        .get("code")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let nested_err = payload
        .pointer("/error/message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if code.is_none() && nested_err.is_none() {
        return None;
    }
    let code_str = sanitize_short_token(code.unwrap_or("Error"), "Error");
    let raw_msg = payload
        .get("message")
        .and_then(Value::as_str)
        .or(nested_err)
        .unwrap_or("服务返回错误");
    let lower_code = code_str.to_ascii_lowercase();
    let category = if lower_code.contains("invalidapikey")
        || lower_code.contains("accessdenied")
        || lower_code.contains("unauthorized")
    {
        DiagCategory::Auth
    } else if lower_code.contains("arrearage")
        || lower_code.contains("throttl")
        || lower_code.contains("quota")
    {
        DiagCategory::Quota
    } else if lower_code.contains("invalidparameter")
        || lower_code.contains("modelnotfound")
        || lower_code.contains("preprocesserror")
    {
        DiagCategory::Config
    } else {
        DiagCategory::Model
    };
    let err = ProviderError::with_category(category, format!("{label}出错（{code_str}）"));
    Some(match crate::upstream_text(raw_msg) {
        Some(clean) => err.detail(format!("服务方原话：{clean}")),
        None => err,
    })
}

fn strip_wav_header_if_present(bytes: &[u8]) -> &[u8] {
    if bytes.len() < 44 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return bytes;
    }
    let mut at = 12usize;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size_u32 =
            u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]]);
        let size = size_u32 as usize;
        let body = at + 8;
        if id == b"data" {
            if size_u32 == 0 || size_u32 == u32::MAX {
                return &bytes[body..];
            }
            let end = body.saturating_add(size).min(bytes.len());
            return &bytes[body..end];
        }
        at = body.saturating_add(size).saturating_add(size & 1);
    }
    &bytes[44..]
}

fn pcm_samples_with_carry(carry: &mut Option<u8>, bytes: &[u8]) -> Vec<i16> {
    let mut data = Vec::with_capacity(bytes.len() + 1);
    data.extend(carry.take());
    data.extend_from_slice(bytes);
    if data.len() % 2 == 1 {
        *carry = data.pop();
    }
    data.as_chunks::<2>()
        .0
        .iter()
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect()
}

pub struct DashscopeTts {
    client: reqwest::Client,
    tts_url: String,
    api_key: String,
    model: String,
    voice: String,
    speed: f32,
    request_timeout: Duration,
}

impl DashscopeTts {
    pub fn new(
        url: &str,
        api_key: &str,
        model: &str,
        voice: &str,
        speed: f32,
    ) -> Result<Self, ProviderError> {
        let voice = voice.trim().to_owned();
        if voice.is_empty() {
            return Err(ProviderError::with_category(
                DiagCategory::Config,
                "千问语音合成缺少音色",
            ));
        }
        let model = model.trim();
        let model = if model.is_empty() {
            DEFAULT_TTS_MODEL.to_owned()
        } else {
            model.to_owned()
        };
        validate_http_audio_model(&model)
            .map_err(|reason| ProviderError::with_category(DiagCategory::Config, reason))?;
        let tts_url = dashscope_tts_url_for_model(url, &model);
        validate_endpoint_and_key("千问语音合成", &tts_url, api_key)?;
        Ok(Self {
            client: client_for_url(&tts_url)?,
            tts_url,
            api_key: api_key.trim().to_owned(),
            model,
            voice,
            speed: speed.clamp(0.5, 2.0),
            request_timeout: AUDIO_TIMEOUT,
        })
    }

    /// 槽位真测：换成不自动重试的客户端，并把单次等待收成调用方预算。
    pub fn for_slot_probe(
        url: &str,
        api_key: &str,
        model: &str,
        voice: &str,
        speed: f32,
        timeout: Duration,
    ) -> Result<Self, ProviderError> {
        let mut tts = Self::new(url, api_key, model, voice, speed)?;
        tts.client = no_retry_client_for_url(&tts.tts_url)?;
        tts.request_timeout = timeout;
        Ok(tts)
    }

    /// 关闭 reqwest 0.13 底层自动重试（供 AI 整链测试使用，保证实际外发次数不超过预扣配额）。
    pub fn without_http_retries(mut self) -> Result<Self, ProviderError> {
        self.client = no_retry_client_for_url(&self.tts_url)?;
        Ok(self)
    }

    async fn speak(
        &self,
        text: &str,
        chunks: &UnboundedSender<Pcm>,
    ) -> Result<Option<u16>, ProviderError> {
        const LABEL: &str = "千问语音合成";
        if chunks.is_closed() {
            return Ok(None);
        }
        let deadline = Instant::now() + STREAM_TOTAL_TIMEOUT;
        let input = if is_dashscope_multimodal_tts_model(&self.model) {
            if text.chars().count() > 600 {
                return Err(ProviderError::with_category(
                    DiagCategory::Config,
                    "千问多模态语音合成每次最多支持 600 个字符，请缩短文本",
                ));
            }
            json!({"text": text, "voice": self.voice})
        } else {
            json!({
                "text": text,
                "voice": self.voice,
                "format": "pcm",
                "sample_rate": TTS_SAMPLE_RATE,
                "rate": self.speed,
            })
        };
        let body = json!({"model": self.model, "input": input});
        let send = self
            .client
            .post(&self.tts_url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .header("X-DashScope-SSE", "enable")
            .json(&body)
            .send();
        let response = tokio::select! {
            biased;
            _ = chunks.closed() => return Ok(None),
            res = tokio::time::timeout(self.request_timeout.min(deadline.saturating_duration_since(Instant::now())), send) => res,
        }
        .map_err(|_| {
            ProviderError::with_category(DiagCategory::Network, "千问语音合成请求超时")
        })?
        .map_err(|error| describe_send_error(LABEL, &error))?;
        let mut response = check_status(LABEL, response).await?;
        let http_status = response.status().as_u16();

        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let is_event_stream = content_type.contains("text/event-stream");
        let is_explicit_non_sse = !is_event_stream
            && (content_type.contains("application/json")
                || content_type.contains("audio/")
                || content_type.contains("application/octet-stream"));

        let mut decoder = SseDecoder::default();
        let mut raw = Vec::new();
        let mut stream_bytes = 0usize;
        let mut saw_event = false;
        let mut first_audio = true;
        let mut carry: Option<u8> = None;
        let mut total_samples = 0usize;
        let mut fallback_url = None;

        enum EventStep {
            Continue,
            Done,
            ReceiverClosed,
        }

        let mut process_event = |payload: &str| -> Result<EventStep, ProviderError> {
            let trimmed = payload.trim();
            if trimmed.is_empty() {
                return Ok(EventStep::Continue);
            }
            if trimmed == "[DONE]" {
                return Ok(EventStep::Done);
            }
            let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                return Ok(EventStep::Continue);
            };
            if let Some(err) = dashscope_json_error(LABEL, &value) {
                return Err(err);
            }
            if let Some(b64) = value
                .pointer("/output/audio/data")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let decoded = base64::engine::general_purpose::STANDARD
                    .decode(b64)
                    .map_err(|_| {
                        ProviderError::with_category(
                            DiagCategory::Audio,
                            "千问语音合成返回的音频编码无效",
                        )
                    })?;
                let slice = if first_audio {
                    first_audio = false;
                    strip_wav_header_if_present(&decoded)
                } else {
                    decoded.as_slice()
                };
                let samples = pcm_samples_with_carry(&mut carry, slice);
                if !samples.is_empty() {
                    let next_total = total_samples.saturating_add(samples.len());
                    if next_total.saturating_mul(2) > MAX_AUDIO_BYTES {
                        return Err(ProviderError::with_category(
                            DiagCategory::Audio,
                            "千问语音合成返回的音频超过大小上限",
                        ));
                    }
                    total_samples = next_total;
                    if chunks
                        .send(Pcm {
                            samples,
                            sample_rate: TTS_SAMPLE_RATE,
                        })
                        .is_err()
                    {
                        return Ok(EventStep::ReceiverClosed);
                    }
                }
            }
            if total_samples == 0
                && let Some(url) = value
                    .pointer("/output/audio/url")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|u| !u.is_empty())
            {
                fallback_url = Some(url.to_owned());
            }
            let finished = value
                .pointer("/output/finish_reason")
                .and_then(Value::as_str)
                .is_some_and(|r| r == "stop");
            Ok(if finished {
                EventStep::Done
            } else {
                EventStep::Continue
            })
        };

        'stream: loop {
            let wait = STREAM_IDLE_TIMEOUT.min(deadline.saturating_duration_since(Instant::now()));
            if wait.is_zero() {
                return Err(ProviderError::with_category(
                    DiagCategory::Network,
                    "千问语音合成总耗时超时",
                ));
            }
            let chunk = tokio::select! {
                biased;
                _ = chunks.closed() => return Ok(Some(http_status)),
                res = tokio::time::timeout(wait, response.chunk()) => res,
            }
            .map_err(|_| {
                ProviderError::with_category(DiagCategory::Network, "千问语音合成流式接收超时")
            })?
            .map_err(|error| describe_send_error(LABEL, &error))?;
            let Some(chunk) = chunk else { break };
            stream_bytes = stream_bytes.saturating_add(chunk.len());
            if stream_bytes > MAX_SSE_STREAM_BYTES {
                return Err(ProviderError::with_category(
                    DiagCategory::Audio,
                    "千问语音合成返回的数据超过大小上限",
                ));
            }
            if !saw_event {
                if raw.len().saturating_add(chunk.len()) > MAX_AUDIO_BYTES {
                    return Err(ProviderError::with_category(
                        DiagCategory::Audio,
                        "千问语音合成返回的数据超过大小上限",
                    ));
                }
                raw.extend_from_slice(&chunk);
            }
            let looks_like_raw_fallback = !is_event_stream
                && (is_explicit_non_sse
                    || raw.starts_with(b"RIFF")
                    || raw
                        .iter()
                        .copied()
                        .find(|b| !b.is_ascii_whitespace())
                        .is_some_and(|b| b == b'{'));
            if !looks_like_raw_fallback {
                for event_data in decoder.push(&chunk) {
                    if !saw_event {
                        saw_event = true;
                        raw.clear();
                        raw.shrink_to_fit();
                    }
                    match process_event(&event_data)? {
                        EventStep::Continue => {}
                        EventStep::Done => break 'stream,
                        EventStep::ReceiverClosed => return Ok(Some(http_status)),
                    }
                }
            }
        }
        if let Some(event_data) = decoder.finish() {
            saw_event = true;
            if matches!(process_event(&event_data)?, EventStep::ReceiverClosed) {
                return Ok(Some(http_status));
            }
        }

        if !saw_event && !raw.is_empty() {
            if chunks.is_closed() {
                return Ok(Some(http_status));
            }
            if raw.starts_with(b"RIFF") {
                let pcm = decode_wav(&raw)?;
                total_samples += pcm.samples.len();
                if chunks.send(pcm).is_err() {
                    return Ok(Some(http_status));
                }
            } else {
                let value: Value = serde_json::from_slice(&raw).map_err(|_| {
                    ProviderError::with_category(
                        DiagCategory::Model,
                        "千问语音合成返回的数据无法解析",
                    )
                })?;
                if let Some(err) = dashscope_json_error(LABEL, &value) {
                    return Err(err);
                }
                if matches!(
                    process_event(std::str::from_utf8(&raw).unwrap_or_default())?,
                    EventStep::ReceiverClosed
                ) {
                    return Ok(Some(http_status));
                }
            }
        }
        // SSE 尾帧也可能只带下载地址，流式 PCM 一旦已播就不能再下载整段。
        if total_samples == 0
            && let Some(audio_url) = fallback_url.as_deref()
        {
            let audio_bytes = tokio::select! {
                biased;
                _ = chunks.closed() => return Ok(Some(http_status)),
                res = download_fallback_audio(LABEL, &self.tts_url, audio_url, deadline) => res?,
            };
            let pcm = if audio_bytes.starts_with(b"RIFF") {
                decode_wav(&audio_bytes)?
            } else {
                let samples = pcm_samples_with_carry(&mut None, &audio_bytes);
                Pcm {
                    samples,
                    sample_rate: TTS_SAMPLE_RATE,
                }
            };
            if !pcm.samples.is_empty() {
                total_samples += pcm.samples.len();
                if chunks.send(pcm).is_err() {
                    return Ok(Some(http_status));
                }
            }
        }

        if total_samples == 0 {
            return Err(ProviderError::with_category(
                DiagCategory::Model,
                "千问语音合成未返回有效音频数据（请确认音色 ID 与所选模型匹配）",
            ));
        }
        Ok(Some(http_status))
    }

    /// 槽位真测：合成并返回上游真实 HTTP 状态码。
    pub async fn synthesize_with_status(
        &self,
        text: &str,
    ) -> Result<(Option<u16>, Pcm), ProviderError> {
        let (chunks_tx, mut chunks_rx) = unbounded_channel();
        let status = self.speak(text, &chunks_tx).await?;
        drop(chunks_tx);
        let mut samples = Vec::new();
        let mut rate = TTS_SAMPLE_RATE;
        while let Ok(chunk) = chunks_rx.try_recv() {
            if chunk.sample_rate > 0 {
                rate = chunk.sample_rate;
            }
            samples.extend(chunk.samples);
        }
        Ok((
            status,
            Pcm {
                samples,
                sample_rate: rate,
            },
        ))
    }
}

impl Tts for DashscopeTts {
    fn voice_identity(&self) -> Option<String> {
        crate::cloud_voice_identity(&self.tts_url, &self.model, &self.voice, self.speed)
    }

    fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
        Box::pin(async move { self.synthesize_with_status(text).await.map(|(_, pcm)| pcm) })
    }

    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        chunks: UnboundedSender<Pcm>,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async move { self.speak(text, &chunks).await.map(|_| ()) })
    }
}

// ---------------------------------------------------------------- 声音克隆与音色查询

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClonedVoiceInfo {
    pub voice_id: String,
    pub target_model: String,
    pub status: String,
    pub created_at: String,
}

/// 校验并返回支持 `voice-enrollment` 复刻的目标合成模型。
pub fn validate_clone_target_model(model: &str) -> Result<String, ProviderError> {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return Ok(DEFAULT_TTS_MODEL.to_owned());
    }
    validate_http_audio_model(trimmed)
        .map_err(|reason| ProviderError::with_category(DiagCategory::Config, reason))?;
    if is_dashscope_multimodal_tts_model(trimmed) {
        return Err(ProviderError::with_category(
            DiagCategory::Config,
            "qwen3-tts / qwen-tts 系列仅支持系统音色，不支持声音克隆；请将模型选为 qwen-audio-3.1-tts-flash 或 qwen-audio-3.1-tts-plus",
        ));
    }
    Ok(trimmed.to_owned())
}

/// 千问 `voice-enrollment` 的 `prefix` 仅允许英文字母与数字且不超过 10 个字符。
pub fn sanitize_voice_prefix(raw: &str) -> String {
    let stem = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(raw)
        .split('.')
        .next()
        .unwrap_or(raw);
    let clean: String = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .take(10)
        .collect();
    if clean.is_empty() {
        "moss".to_owned()
    } else {
        clean
    }
}

fn inspect_clone_wav(bytes: &[u8]) -> Result<(u32, f64), ProviderError> {
    let bad = |msg: &str| ProviderError::with_category(DiagCategory::Config, msg);
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(bad(
            "参考录音不是有效的 WAV 文件（请上传标准 WAV / MP3 / M4A 录音）",
        ));
    }
    let mut at = 12usize;
    let mut fmt_info: Option<(u32, usize)> = None;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size_u32 =
            u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]]);
        let size = size_u32 as usize;
        let body = at + 8;
        if id == b"fmt " {
            let fmt_end = body.saturating_add(size).min(bytes.len());
            if fmt_end < body + 16 {
                return Err(bad("参考 WAV 音频格式头（fmt）不完整"));
            }
            let raw_tag = u16::from_le_bytes([bytes[body], bytes[body + 1]]);
            let channels = u16::from_le_bytes([bytes[body + 2], bytes[body + 3]]);
            let rate = u32::from_le_bytes([
                bytes[body + 4],
                bytes[body + 5],
                bytes[body + 6],
                bytes[body + 7],
            ]);
            let block_align = u16::from_le_bytes([bytes[body + 12], bytes[body + 13]]) as usize;
            let bits = u16::from_le_bytes([bytes[body + 14], bytes[body + 15]]);
            let tag = if raw_tag == 0xFFFE {
                if fmt_end < body + 40 {
                    return Err(bad("参考 WAV 扩展格式头（WAVE_FORMAT_EXTENSIBLE）不完整"));
                }
                const KSDATAFORMAT_SUBTYPE_TAIL: [u8; 14] = [
                    0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B,
                    0x71,
                ];
                if bytes[body + 26..body + 40] != KSDATAFORMAT_SUBTYPE_TAIL {
                    return Err(bad(
                        "参考 WAV 使用了不受支持的扩展子编码，请导出为标准 PCM WAV（16/24/32 位）或 MP3 / M4A",
                    ));
                }
                u16::from_le_bytes([bytes[body + 24], bytes[body + 25]])
            } else {
                raw_tag
            };
            if channels == 0 || channels > 8 || rate == 0 {
                return Err(bad("参考 WAV 声道数或采样率无效"));
            }
            if !matches!((tag, bits), (1, 8 | 16 | 24 | 32) | (3, 32 | 64)) {
                return Err(ProviderError::with_category(
                    DiagCategory::Config,
                    format!(
                        "参考 WAV 编码不受支持（格式 {tag}，{bits} 位），请导出为标准 PCM WAV（16/24/32 位）或 MP3 / M4A"
                    ),
                ));
            }
            let min_frame_bytes = (channels as usize) * (bits as usize / 8);
            let frame_bytes = if block_align >= min_frame_bytes && min_frame_bytes > 0 {
                block_align
            } else {
                min_frame_bytes
            };
            if frame_bytes == 0 {
                return Err(bad("参考 WAV 采样帧字节数无效"));
            }
            fmt_info = Some((rate, frame_bytes));
        } else if id == b"data" {
            let (rate, frame_bytes) =
                fmt_info.ok_or_else(|| bad("参考 WAV 缺少音频格式头（fmt）"))?;
            let avail = bytes.len().saturating_sub(body);
            let data_bytes = if size_u32 == u32::MAX {
                avail
            } else {
                size.min(avail)
            };
            let frames = data_bytes / frame_bytes;
            let secs = frames as f64 / rate as f64;
            return Ok((rate, secs));
        }
        at = body.saturating_add(size).saturating_add(size & 1);
    }
    Err(bad("参考 WAV 缺少音频数据块（data）"))
}

fn is_voice_ready_status(status: &str) -> bool {
    status.eq_ignore_ascii_case("OK")
        || status.eq_ignore_ascii_case("PUBLISHED")
        || status.eq_ignore_ascii_case("SUCCESS")
        || status.eq_ignore_ascii_case("SUCCEEDED")
}

fn is_voice_pending_status(status: &str) -> bool {
    status.eq_ignore_ascii_case("DEPLOYING")
        || status.eq_ignore_ascii_case("INIT")
        || status.eq_ignore_ascii_case("TRAINING")
        || status.eq_ignore_ascii_case("PROCESSING")
        || status.eq_ignore_ascii_case("PENDING")
        || status.eq_ignore_ascii_case("AUDITING")
        || status.eq_ignore_ascii_case("QUEUED")
        || status.eq_ignore_ascii_case("RUNNING")
}

/// 校验本地上传的参考音频并封装为标准 Data URI（`data:audio/...;base64,...`）。
pub fn prepare_clone_audio_data_uri(
    audio_base64_or_data_url: &str,
    file_name: &str,
) -> Result<String, ProviderError> {
    let trimmed = audio_base64_or_data_url.trim();
    if trimmed.is_empty() {
        return Err(ProviderError::with_category(
            DiagCategory::Config,
            "未收到参考录音文件",
        ));
    }
    let b64_part = trimmed
        .split_once(',')
        .map(|(_, body)| body.trim())
        .unwrap_or(trimmed);
    if b64_part.len() > (MAX_CLONE_RAW_BYTES * 4 / 3) + 1024 {
        return Err(ProviderError::with_category(
            DiagCategory::Config,
            "参考录音体积过大（请控制在 7 MB 以内，推荐 10～20 秒清晰人声）",
        ));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64_part)
        .map_err(|_| {
            ProviderError::with_category(DiagCategory::Config, "参考录音 Base64 编码无效")
        })?;
    if bytes.is_empty() {
        return Err(ProviderError::with_category(
            DiagCategory::Config,
            "参考录音文件为空",
        ));
    }
    if bytes.len() > MAX_CLONE_RAW_BYTES {
        return Err(ProviderError::with_category(
            DiagCategory::Config,
            "参考录音体积超过 7 MB 上限（请截取 10～20 秒清晰人声）",
        ));
    }
    let lower_name = file_name.trim().to_ascii_lowercase();
    let mime = if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        "audio/wav"
    } else if bytes.starts_with(b"ID3")
        || (bytes.len() >= 2 && bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0)
        || lower_name.ends_with(".mp3")
    {
        "audio/mpeg"
    } else if (bytes.len() >= 8 && &bytes[4..8] == b"ftyp") || lower_name.ends_with(".m4a") {
        "audio/mp4"
    } else if lower_name.ends_with(".wav") {
        "audio/wav"
    } else {
        return Err(ProviderError::with_category(
            DiagCategory::Config,
            "仅支持 WAV、MP3 或 M4A 格式的参考录音",
        ));
    };

    if mime == "audio/wav" {
        let (sample_rate, secs) = inspect_clone_wav(&bytes)?;
        if sample_rate < 16_000 {
            return Err(ProviderError::with_category(
                DiagCategory::Config,
                format!("参考录音采样率过低（当前 {sample_rate} Hz，至少需要 16000 Hz）"),
            ));
        }
        if secs < 3.0 {
            return Err(ProviderError::with_category(
                DiagCategory::Config,
                format!(
                    "参考录音太短（当前 {secs:.1} 秒，至少需要 3 秒清晰连续说话，推荐 10～20 秒）"
                ),
            ));
        }
        if secs > 60.0 {
            return Err(ProviderError::with_category(
                DiagCategory::Config,
                format!("参考录音超过 60 秒上限（当前 {secs:.1} 秒，请截取 10～20 秒片段）"),
            ));
        }
    }

    let clean_b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(format!("data:{mime};base64,{clean_b64}"))
}

async fn post_customization(
    http: &reqwest::Client,
    customization_url: &str,
    api_key: &str,
    body: &Value,
    timeout: Duration,
) -> Result<Value, ProviderError> {
    const LABEL: &str = "千问声音克隆";
    let wait = timeout.min(CLONE_REQUEST_TIMEOUT);
    if wait.is_zero() {
        return Err(ProviderError::with_category(
            DiagCategory::Network,
            "千问声音克隆等待总耗时超时",
        ));
    }
    let send = http
        .post(customization_url)
        .header("Authorization", format!("Bearer {}", api_key.trim()))
        .json(body)
        .send();
    let resp = tokio::time::timeout(wait, send)
        .await
        .map_err(|_| ProviderError::with_category(DiagCategory::Network, "千问声音克隆请求超时"))?
        .map_err(|error| describe_send_error(LABEL, &error))?;
    let resp = check_status(LABEL, resp).await?;
    let bytes = tokio::time::timeout(wait, read_body(LABEL, resp, MAX_ERROR_BYTES * 8))
        .await
        .map_err(|_| {
            ProviderError::with_category(DiagCategory::Network, "千问声音克隆响应接收超时")
        })??;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| {
        ProviderError::with_category(DiagCategory::Model, "千问声音克隆返回的数据无法解析")
    })?;
    if let Some(err) = dashscope_json_error(LABEL, &value) {
        return Err(err);
    }
    Ok(value)
}

/// 上传参考音频创建复刻音色，并轮询等待服务端特征提取部署就绪（`status == "OK"`），返回最终 `voice_id`。
pub async fn enroll_voice(
    url: &str,
    api_key: &str,
    target_model: &str,
    prefix: &str,
    audio_data_uri: &str,
) -> Result<String, ProviderError> {
    let customization_url = dashscope_customization_url(url);
    validate_endpoint_and_key("千问声音克隆", &customization_url, api_key)?;
    let target_model = validate_clone_target_model(target_model)?;
    let prefix = sanitize_voice_prefix(prefix);
    let http = no_retry_client_for_url(&customization_url)?;
    let deadline = Instant::now() + CLONE_TOTAL_TIMEOUT;

    let create_body = json!({
        "model": "voice-enrollment",
        "input": {
            "action": "create_voice",
            "target_model": target_model,
            "prefix": prefix,
            "audio": audio_data_uri,
            "language_hints": ["zh"],
        }
    });
    let created = post_customization(
        &http,
        &customization_url,
        api_key,
        &create_body,
        deadline.saturating_duration_since(Instant::now()),
    )
    .await?;
    let voice_id = created
        .pointer("/output/voice_id")
        .or_else(|| created.pointer("/output/voice"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ProviderError::with_category(DiagCategory::Model, "千问声音克隆未返回音色 ID")
        })?
        .to_owned();

    let query_body = json!({
        "model": "voice-enrollment",
        "input": {
            "action": "query_voice",
            "voice_id": voice_id,
        }
    });
    for attempt in 0..CLONE_MAX_POLLS {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let queried =
            post_customization(&http, &customization_url, api_key, &query_body, remaining).await?;
        let status = queried
            .pointer("/output/status")
            .or_else(|| queried.pointer("/output/voice/status"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("DEPLOYING");
        if is_voice_ready_status(status) {
            return Ok(voice_id);
        }
        if is_voice_pending_status(status) {
            if attempt + 1 < CLONE_MAX_POLLS {
                let sleep_for =
                    CLONE_POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now()));
                if sleep_for.is_zero() {
                    break;
                }
                tokio::time::sleep(sleep_for).await;
                continue;
            }
        } else {
            let safe_status = sanitize_short_token(status, "UNQUALIFIED");
            return Err(ProviderError::with_category(
                DiagCategory::Config,
                format!(
                    "声音克隆未通过审核或质量检测（状态 {safe_status}）：请换一段 10～20 秒清晰、无背景音乐的单人说话录音重试"
                ),
            ));
        }
    }
    Err(ProviderError::with_category(
        DiagCategory::Network,
        format!("音色已创建（{voice_id}），但等待云端就绪超时；稍后可在音色下拉框读取选用"),
    ))
}

/// 读取当前千问 / 百炼账号下已创建的复刻音色列表（不返回密钥或样本音频链接）。
pub async fn list_cloned_voices(
    url: &str,
    api_key: &str,
    preferred_model: Option<&str>,
) -> Result<Vec<ClonedVoiceInfo>, ProviderError> {
    let customization_url = dashscope_customization_url(url);
    validate_endpoint_and_key("千问声音克隆", &customization_url, api_key)?;
    let http = client_for_url(&customization_url)?;
    let body = json!({
        "model": "voice-enrollment",
        "input": {
            "action": "list_voice",
            "page_index": 0,
            "page_size": 50,
        }
    });
    let value = post_customization(
        &http,
        &customization_url,
        api_key,
        &body,
        CLONE_REQUEST_TIMEOUT,
    )
    .await?;
    let mut list = Vec::new();
    if let Some(items) = value
        .pointer("/output/voice_list")
        .or_else(|| value.pointer("/output/voices"))
        .and_then(Value::as_array)
    {
        for item in items {
            let Some(voice_id) = item
                .get("voice_id")
                .or_else(|| item.get("voice"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let raw_status = item
                .get("status")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            let status = if raw_status.is_empty() {
                "OK".to_owned()
            } else {
                raw_status.to_owned()
            };
            if !is_voice_ready_status(&status) && !is_voice_pending_status(&status) {
                continue;
            }
            let target_model = item
                .get("target_model")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_owned();
            let created_at = item
                .get("gmt_create")
                .or_else(|| item.get("create_time"))
                .or_else(|| item.get("created_at"))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_owned();
            list.push(ClonedVoiceInfo {
                voice_id: voice_id.to_owned(),
                target_model,
                status,
                created_at,
            });
        }
    }
    if let Some(model) = preferred_model.map(str::trim).filter(|s| !s.is_empty()) {
        list.sort_by_key(|v| {
            (
                !v.target_model.eq_ignore_ascii_case(model),
                !is_voice_ready_status(&v.status),
            )
        });
    } else {
        list.sort_by_key(|v| !is_voice_ready_status(&v.status));
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wav::encode_wav;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn url_normalization_handles_compatible_mode_and_endpoints() {
        assert_eq!(
            dashscope_tts_url(""),
            "https://maas.qianwenaiapi.com/api/v1/services/audio/tts/SpeechSynthesizer"
        );
        assert_eq!(
            dashscope_tts_url("https://maas.qianwenaiapi.com/compatible-mode/v1"),
            "https://maas.qianwenaiapi.com/api/v1/services/audio/tts/SpeechSynthesizer"
        );
        assert_eq!(
            dashscope_customization_url(
                "https://maas.qianwenaiapi.com/api/v1/services/audio/tts/SpeechSynthesizer"
            ),
            "https://maas.qianwenaiapi.com/api/v1/services/audio/tts/customization"
        );
        assert_eq!(
            dashscope_tts_url("https://dashscope.aliyuncs.com"),
            "https://dashscope.aliyuncs.com/api/v1/services/audio/tts/SpeechSynthesizer"
        );
    }

    #[test]
    fn audio_validation_checks_wav_duration_and_sanitizes_prefix() {
        assert_eq!(sanitize_voice_prefix("我的550W_MOSS声线.wav"), "550wmoss");
        assert_eq!(sanitize_voice_prefix("纯中文名称.mp3"), "moss");

        let short_wav = encode_wav(&vec![1000i16; 16_000], 16_000);
        let short_b64 = base64::engine::general_purpose::STANDARD.encode(&short_wav);
        assert!(
            prepare_clone_audio_data_uri(&short_b64, "short.wav")
                .unwrap_err()
                .to_string()
                .contains("太短")
        );

        let good_wav = encode_wav(&vec![1200i16; 24_000 * 4], 24_000);
        let good_b64 = format!(
            "data:audio/wav;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&good_wav)
        );
        let uri = prepare_clone_audio_data_uri(&good_b64, "sample.wav").unwrap();
        assert!(uri.starts_with("data:audio/wav;base64,"));

        // 24-bit PCM 与 WAVE_FORMAT_EXTENSIBLE (0xFFFE) 录音均可正常通过本地时长/采样率校验
        let frames_24k_4s = 24_000usize * 4;
        let data_bytes_24 = frames_24k_4s * 3;
        let mut wav_24 = Vec::with_capacity(44 + data_bytes_24);
        wav_24.extend_from_slice(b"RIFF");
        wav_24.extend_from_slice(&((36 + data_bytes_24) as u32).to_le_bytes());
        wav_24.extend_from_slice(b"WAVEfmt ");
        wav_24.extend_from_slice(&16u32.to_le_bytes());
        wav_24.extend_from_slice(&1u16.to_le_bytes());
        wav_24.extend_from_slice(&1u16.to_le_bytes());
        wav_24.extend_from_slice(&24_000u32.to_le_bytes());
        wav_24.extend_from_slice(&(24_000u32 * 3).to_le_bytes());
        wav_24.extend_from_slice(&3u16.to_le_bytes());
        wav_24.extend_from_slice(&24u16.to_le_bytes());
        wav_24.extend_from_slice(b"data");
        wav_24.extend_from_slice(&(data_bytes_24 as u32).to_le_bytes());
        wav_24.resize(44 + data_bytes_24, 0);
        let b64_24 = base64::engine::general_purpose::STANDARD.encode(&wav_24);
        assert!(prepare_clone_audio_data_uri(&b64_24, "voice24.wav").is_ok());

        let mut wav_ext = Vec::with_capacity(68 + data_bytes_24);
        wav_ext.extend_from_slice(b"RIFF");
        wav_ext.extend_from_slice(&((60 + data_bytes_24) as u32).to_le_bytes());
        wav_ext.extend_from_slice(b"WAVEfmt ");
        wav_ext.extend_from_slice(&40u32.to_le_bytes());
        wav_ext.extend_from_slice(&0xFFFEu16.to_le_bytes());
        wav_ext.extend_from_slice(&1u16.to_le_bytes());
        wav_ext.extend_from_slice(&24_000u32.to_le_bytes());
        wav_ext.extend_from_slice(&(24_000u32 * 3).to_le_bytes());
        wav_ext.extend_from_slice(&3u16.to_le_bytes());
        wav_ext.extend_from_slice(&24u16.to_le_bytes());
        wav_ext.extend_from_slice(&22u16.to_le_bytes());
        wav_ext.extend_from_slice(&24u16.to_le_bytes());
        wav_ext.extend_from_slice(&4u32.to_le_bytes());
        wav_ext.extend_from_slice(&1u16.to_le_bytes());
        wav_ext.extend_from_slice(&[
            0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
        ]);
        wav_ext.extend_from_slice(b"data");
        wav_ext.extend_from_slice(&(data_bytes_24 as u32).to_le_bytes());
        wav_ext.resize(68 + data_bytes_24, 0);
        let b64_ext = base64::engine::general_purpose::STANDARD.encode(&wav_ext);
        assert!(prepare_clone_audio_data_uri(&b64_ext, "ext24.wav").is_ok());

        let bad_wav_err = prepare_clone_audio_data_uri(
            &base64::engine::general_purpose::STANDARD.encode(b"not-a-riff-file"),
            "broken.wav",
        )
        .unwrap_err()
        .to_string();
        assert!(bad_wav_err.contains("参考录音不是有效的 WAV"));
        assert!(!bad_wav_err.contains("response_format"));

        assert!(validate_clone_target_model("qwen3-tts-flash").is_err());
        assert_eq!(
            validate_clone_target_model("").unwrap(),
            "qwen-audio-3.1-tts-flash"
        );
    }

    async fn read_http_request(sock: &mut tokio::net::TcpStream) -> String {
        let mut raw = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = sock.read(&mut chunk).await.unwrap();
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&chunk[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                let body_start = pos + 4;
                let head = String::from_utf8_lossy(&raw[..pos]);
                let content_len = head
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                if raw.len() >= body_start + content_len {
                    break;
                }
            }
        }
        String::from_utf8_lossy(&raw).into_owned()
    }

    #[tokio::test]
    async fn sse_streaming_synthesis_and_voice_enrollment_round_trip() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            // 1) create_voice -> 2) query_voice (missing status -> keeps polling) -> 3) query_voice OK -> 4) SpeechSynthesizer SSE
            for step in 0..4 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let req = read_http_request(&mut sock).await;
                assert!(
                    req.contains("authorization: Bearer sk-test-secret")
                        || req.contains("Authorization: Bearer sk-test-secret"),
                    "missing bearer header in: {req}"
                );
                let resp = match step {
                    0 => {
                        assert!(req.contains("POST /api/v1/services/audio/tts/customization"));
                        assert!(req.contains("\"create_voice\""));
                        let body = r#"{"output":{"voice_id":"qwen-audio-3.1-tts-flash-moss-abc1"},"request_id":"r1"}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        )
                    }
                    1 => {
                        assert!(req.contains("\"query_voice\""));
                        let body = r#"{"output":{},"request_id":"r2a"}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        )
                    }
                    2 => {
                        assert!(req.contains("\"query_voice\""));
                        let body =
                            r#"{"output":{"voice":{"status":"SUCCEEDED"}},"request_id":"r2b"}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        )
                    }
                    _ => {
                        assert!(req.contains("POST /api/v1/services/audio/tts/SpeechSynthesizer"));
                        assert!(
                            req.contains("x-dashscope-sse: enable")
                                || req.contains("X-DashScope-SSE: enable")
                        );
                        let pcm_bytes: Vec<u8> = [1000i16, -1000, 2000, -2000]
                            .into_iter()
                            .flat_map(i16::to_le_bytes)
                            .collect();
                        let b64_a =
                            base64::engine::general_purpose::STANDARD.encode(&pcm_bytes[..3]);
                        let b64_b =
                            base64::engine::general_purpose::STANDARD.encode(&pcm_bytes[3..]);
                        let sse = format!(
                            "id:1\nevent:result\ndata:{{\"output\":{{\"finish_reason\":\"null\",\"audio\":{{\"data\":\"{b64_a}\"}}}}}}\n\nid:2\nevent:result\ndata:{{\"output\":{{\"finish_reason\":\"stop\",\"audio\":{{\"data\":\"{b64_b}\"}}}}}}\n\n"
                        );
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            sse.len(),
                            sse
                        )
                    }
                };
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        });

        let base = format!("http://{addr}/compatible-mode/v1");
        let voice_id = enroll_voice(
            &base,
            "sk-test-secret",
            "qwen-audio-3.1-tts-flash",
            "550w_voice",
            "data:audio/wav;base64,AAAA",
        )
        .await
        .unwrap();
        assert_eq!(voice_id, "qwen-audio-3.1-tts-flash-moss-abc1");

        let tts = DashscopeTts::new(
            &base,
            "sk-test-secret",
            "qwen-audio-3.1-tts-flash",
            &voice_id,
            1.0,
        )
        .unwrap();
        let pcm = tts.synthesize("你好").await.unwrap();
        assert_eq!(pcm.sample_rate, 24_000);
        assert_eq!(pcm.samples, vec![1000, -1000, 2000, -2000]);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn non_streaming_json_url_fallback_works_and_blocks_ssrf_and_cleartext_http() {
        // 公网 HTTP 地址被拒绝（防明文传输密钥与参考音频）
        assert!(
            DashscopeTts::new(
                "http://maas.qianwenaiapi.com/api/v1",
                "sk-test",
                "qwen-audio-3.1-tts-flash",
                "longanhuan_v3.1",
                1.0,
            )
            .is_err()
        );
        // 公网端点下，返回的音频下载链接不得指向回环、私网、IPv4-mapped IPv6 或明文 HTTP
        let prod_tts = "https://maas.qianwenaiapi.com/api/v1/services/audio/tts/SpeechSynthesizer";
        assert!(validate_audio_download_url(prod_tts, "http://127.0.0.1:8080/a.wav").is_err());
        assert!(validate_audio_download_url(prod_tts, "https://192.168.1.10/a.wav").is_err());
        assert!(validate_audio_download_url(prod_tts, "https://169.254.169.254/latest").is_err());
        assert!(validate_audio_download_url(prod_tts, "https://[::ffff:127.0.0.1]/a.wav").is_err());
        assert!(validate_audio_download_url(prod_tts, "http://cdn.example.com/a.wav").is_err());
        assert!(
            validate_audio_download_url(prod_tts, "https://cdn.example.com/a.wav#frag").is_err()
        );
        assert!(validate_audio_download_url(prod_tts, "https://cdn.example.com/a.wav").is_ok());
        for url in [
            "https://speaker.local/a.wav",
            "https://voice.internal/a.wav",
        ] {
            assert!(validate_audio_download_url(prod_tts, url).is_err(), "{url}");
        }

        // 回环主端点下也严禁把下载链接指向局域网或链路本地内网地址，且解析到 127.0.0.1 的域名在公网端点下被 DNS 固定检查拦截
        let loop_tts = "http://127.0.0.1:18080/api/v1/services/audio/tts/SpeechSynthesizer";
        assert!(validate_audio_download_url(loop_tts, "https://192.168.1.10/a.wav").is_err());
        assert!(validate_audio_download_url(loop_tts, "https://169.254.169.254/latest").is_err());
        assert!(validate_audio_download_url(loop_tts, "http://127.0.0.1:18080/a.wav").is_err());
        assert!(
            validate_audio_download_url(loop_tts, "http://127.0.0.1:18080/files/a.wav").is_ok()
        );
        assert!(
            download_fallback_audio(
                "千问语音合成",
                prod_tts,
                "https://localhost/a.wav",
                Instant::now() + Duration::from_secs(5),
            )
            .await
            .is_err()
        );

        // 非流式 JSON 返回 finish_reason=="stop" 且仅含 output.audio.url 时正常走回退下载
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let wav_bytes = encode_wav(&[321i16, -321, 654, -654], 24_000);
        let server = tokio::spawn(async move {
            for step in 0..2 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await.unwrap();
                if step == 0 {
                    let body = format!(
                        r#"{{"output":{{"finish_reason":"stop","audio":{{"data":"","url":"http://{addr}/files/out.wav"}}}}}}"#
                    );
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    sock.write_all(resp.as_bytes()).await.unwrap();
                } else {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        wav_bytes.len()
                    );
                    sock.write_all(head.as_bytes()).await.unwrap();
                    sock.write_all(&wav_bytes).await.unwrap();
                }
            }
        });
        let tts = DashscopeTts::new(
            &format!("http://{addr}/api/v1"),
            "sk-test-secret",
            "qwen-audio-3.1-tts-flash",
            "longanhuan_v3.1",
            1.0,
        )
        .unwrap();
        let pcm = tts.synthesize("测试回退").await.unwrap();
        assert_eq!(pcm.samples, vec![321, -321, 654, -654]);
        server.await.unwrap();

        // 接收端提前关闭（用户插话打断）时立即断开流，不再后台挂起等满空闲超时
        let slow_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let slow_addr = slow_listener.local_addr().unwrap();
        let slow_server = tokio::spawn(async move {
            let (mut sock, _) = slow_listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await.unwrap();
            let b64 = base64::engine::general_purpose::STANDARD.encode([1i8 as u8, 0, 2, 0]);
            let first = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: keep-alive\r\n\r\ndata:{{\"output\":{{\"finish_reason\":\"null\",\"audio\":{{\"data\":\"{b64}\"}}}}}}\n\n"
            );
            let _ = sock.write_all(first.as_bytes()).await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let cancel_tts = DashscopeTts::new(
            &format!("http://{slow_addr}/api/v1"),
            "sk-test-secret",
            "qwen-audio-3.1-tts-flash",
            "longanhuan_v3.1",
            1.0,
        )
        .unwrap();
        let (tx, mut rx) = unbounded_channel();
        let stream_task =
            tokio::spawn(async move { cancel_tts.synthesize_stream("长句", tx).await });
        let first_chunk = rx.recv().await.unwrap();
        assert_eq!(first_chunk.samples.len(), 2);
        drop(rx);
        let cancel_res = tokio::time::timeout(Duration::from_millis(500), stream_task)
            .await
            .expect("dropping chunks receiver must abort SSE stream immediately")
            .unwrap();
        assert!(cancel_res.is_ok());
        slow_server.abort();
    }

    #[tokio::test]
    async fn pr02_fallback_audio_downloader_uses_lowercase_ua_and_strict_ipv6_whitelist() {
        // IPv6 严格 2000::/3 白名单：拦 Teredo、6to4、文档段与映射私网
        for blocked in [
            "2001:0::1",
            "2002:7f00:0001::1",
            "2001:db8::1",
            "::ffff:127.0.0.1",
            "fe80::1",
        ] {
            assert!(
                !moss_ai_protocol::ssrf::is_public_ip(blocked.parse().unwrap()),
                "应按 2000::/3 白名单拦截特殊 IPv6: {blocked}"
            );
        }
        assert!(moss_ai_protocol::ssrf::is_public_ip(
            "2606:4700:4700::1111".parse().unwrap()
        ));

        // 验证非流式音频下载器发送小写 `moss/<ver>` User-Agent（修复原大写 "MOSS/" 漂移）
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let resp = "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nDATA";
            let _ = sock.write_all(resp.as_bytes()).await;
            req
        });
        let endpoint = format!("http://{addr}/api/v1/services/audio/tts/SpeechSynthesizer");
        let audio_url = format!("http://{addr}/files/fallback.wav");
        let bytes = download_fallback_audio(
            "测试",
            &endpoint,
            &audio_url,
            Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(bytes, b"DATA");
        let req = server.await.unwrap();
        let expected_ua = format!("user-agent: {}", moss_ai_protocol::USER_AGENT);
        assert!(
            req.to_ascii_lowercase().contains(&expected_ua),
            "dashscope 下载器必须发送小写 User-Agent ({expected_ua})，实际:\n{req}"
        );
        assert!(
            !req.contains("MOSS/"),
            "不应再残留旧大写 MOSS/ User-Agent:\n{req}"
        );
    }

    #[test]
    fn loopback_audio_download_rejects_cross_port_ssrf() {
        let ep = "http://127.0.0.1:18080/api/v1/services/audio/tts/SpeechSynthesizer";
        assert!(validate_audio_download_url(ep, "http://127.0.0.1:18080/files/audio.wav").is_ok());
        assert!(
            validate_audio_download_url(ep, "http://127.0.0.1:19999/files/audio.wav").is_err(),
            "跨端口回环音频地址必须拦截，防本机 SSRF"
        );
        assert!(
            validate_audio_download_url(ep, "http://[::1]:18080/files/audio.wav").is_err(),
            "不同主机字面量的回环地址不同源，必须拦截"
        );
        assert!(
            validate_audio_download_url(
                "https://dashscope.aliyuncs.com/api/v1/services/audio/tts/SpeechSynthesizer",
                "http://127.0.0.1:18080/files/audio.wav"
            )
            .is_err(),
            "公网端点绝不允许下载回环地址"
        );
    }

    #[tokio::test]
    async fn multimodal_tts_validates_length_and_does_not_replay_streamed_pcm() {
        for model in ["qwen3-tts-flash", "qwen-tts-latest"] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let base = format!("http://{addr}/tenant/compatible-mode/v1");
            let tts = DashscopeTts::new(&base, "sk-test", model, "Cherry", 1.5).unwrap();
            assert!(
                DashscopeTts::new(
                    &base,
                    "sk-test",
                    &format!("{model}-realtime"),
                    "Cherry",
                    1.0
                )
                .is_err()
            );
            assert!(validate_clone_target_model(model).is_err());
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let req = read_http_request(&mut socket).await;
                let data = base64::engine::general_purpose::STANDARD.encode([1, 0, 2, 0]);
                let events = format!(
                    "data: {{\"output\":{{\"audio\":{{\"data\":\"{data}\"}}}}}}\n\ndata: {{\"output\":{{\"audio\":{{\"url\":\"http://{addr}/files/audio.wav\"}},\"finish_reason\":\"stop\"}}}}\n\n"
                );
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{events}",
                    events.len()
                );
                socket.write_all(reply.as_bytes()).await.unwrap();
                // 关闭监听后若发生二次下载，合成会失败。
                req
            });
            let err = tts.synthesize(&"字".repeat(601)).await.err().unwrap();
            assert!(err.to_string().contains("600"));
            let text = "声".repeat(600);
            let pcm = tts.synthesize(&text).await.unwrap();
            assert_eq!(pcm.samples, [1, 2]);
            let req = server.await.unwrap();
            let (headers, body) = req.split_once("\r\n\r\n").unwrap();
            assert!(headers.starts_with(
                "POST /tenant/api/v1/services/aigc/multimodal-generation/generation "
            ));
            assert!(
                headers
                    .to_ascii_lowercase()
                    .contains("x-dashscope-sse: enable")
            );
            let body: Value = serde_json::from_str(body).unwrap();
            assert_eq!(
                body,
                json!({"model":model,"input":{"text":text,"voice":"Cherry"}})
            );
        }
    }

    #[tokio::test]
    async fn multimodal_sse_url_only_downloads_once_without_bearer() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut post, _) = listener.accept().await.unwrap();
            let _ = read_http_request(&mut post).await;
            let events = format!(
                "data: {{\"output\":{{\"audio\":{{\"url\":\"http://{addr}/files/out.wav\"}},\"finish_reason\":\"stop\"}}}}\n\n"
            );
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{events}",
                events.len()
            );
            post.write_all(reply.as_bytes()).await.unwrap();
            let (mut get, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut get).await;
            get.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n\x03\x00\x04\x00").await.unwrap();
            req
        });
        let tts = DashscopeTts::new(
            &format!("http://{addr}"),
            "sk-test",
            "qwen3-tts-flash",
            "Cherry",
            1.0,
        )
        .unwrap();
        assert_eq!(tts.synthesize("测试").await.unwrap().samples, [3, 4]);
        let req = server.await.unwrap();
        assert!(req.starts_with("GET /files/out.wav "));
        assert!(!req.to_ascii_lowercase().contains("authorization:"));
    }

    #[test]
    fn local_synthesizer_does_not_authorize_external_hosts_resolving_to_loopback() {
        let endpoint =
            "http://127.0.0.1:18080/api/v1/services/aigc/multimodal-generation/generation";
        let (_, kind) =
            validate_audio_download_url(endpoint, "https://cdn.example.com/files/out.wav").unwrap();
        assert_eq!(kind, MediaUrlKind::PublicHttps);
        let local = "127.0.0.1:443".parse().unwrap();
        let private = "192.168.1.10:443".parse().unwrap();
        let public = "1.1.1.1:443".parse().unwrap();
        let mut bad_tail = vec![public; 16];
        bad_tail.push(local);
        for addrs in [
            bad_tail,
            vec![local],
            vec![private],
            vec![public, local],
            vec![public, private],
        ] {
            assert!(checked_audio_addresses(kind, addrs).is_err());
        }
        assert!(checked_audio_addresses(kind, vec![public]).is_ok());
        assert!(
            checked_audio_addresses(MediaUrlKind::SameOriginLoopback, vec![local, public]).is_err()
        );
        assert!(
            validate_audio_download_url(endpoint, "http://127.0.0.1:18080/files/../admin").is_err()
        );
        assert!(validate_audio_download_url(endpoint, "http://127.0.0.1:18080/admin").is_err());
    }
}
