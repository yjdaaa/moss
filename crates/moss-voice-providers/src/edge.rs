//! 微软 Edge 在线朗读免费语音合成客户端（EdgeTTS，内置语音技术书 n167）。
//!
//! - **非官方接口**：调用 Edge 浏览器大声朗读所用的 `speech.platform.bing.com` WebSocket 端点，免密钥，
//!   携带固定 `TrustedClientToken` 与按时间计算的 `Sec-MS-GEC` v2 校验值（移植自 MIT 许可的 `hs-CN/msedge-tts`，
//!   见 [`drm`] 与 `THIRD_PARTY_NOTICES.md`）；微软可能随时调整校验规则或限流，失败时返回清晰错误交由本地备用合成接手。
//! - **音频格式选择**：Edge 消费者朗读端点拒绝 `raw-24khz-16bit-mono-pcm`（返回 WebSocket 1007 Unsupported output format），
//!   仅接受 `audio-24khz-48kbitrate-mono-mp3` 等压缩格式；因此默认直接请求 `audio-24khz-48kbitrate-mono-mp3`
//!   并由纯 Rust 解码器 `nanomp3`（`MIT OR Apache-2.0`，零 C 依赖）解码为 24 kHz 单声道 16-bit PCM，避免每句白跑一次失败握手；
//!   同时支持显式配置 [`EdgeOutputFormat::Raw24k16BitMonoPcm`]（并在服务端返回 1007 拒收时自动回退 MP3）以兼容两类解码。

pub mod drm;

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::{self, Message as WsMessage};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

use crate::{BoxFuture, DiagCategory, Pcm, ProviderError, Tts};

/// 默认合成采样率（24 kHz，与小智下行采样率一致，无需二次重采样）。
pub const TTS_SAMPLE_RATE: u32 = 24_000;
/// 微软 Edge 在线朗读默认 WebSocket 地址。
pub const DEFAULT_TTS_URL: &str =
    "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1";
/// 默认模型占位标识（Edge 朗读接口仅区分音色，不区分模型名）。
pub const DEFAULT_TTS_MODEL: &str = "edge-tts";
/// 默认中文音色。
pub const DEFAULT_TTS_VOICE: &str = "zh-CN-XiaoxiaoNeural";
/// Edge 朗读接口公开客户端令牌。
pub const TRUSTED_CLIENT_TOKEN: &str = "6A5AA1D4EAFF4E9FB37E23D68491D6F4";
/// `Sec-MS-GEC` v2 协议版本头。
pub const SEC_MS_GEC_VERSION: &str = "2-155.0.4283.45";

const EDGE_ORIGIN: &str = "chrome-extension://jdiccldimpdaibmpdkjnbmckianbfold";
const EDGE_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
    (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36 Edg/155.0.0.0";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const TTS_IDLE_TIMEOUT: Duration = Duration::from_secs(15);
const TTS_TOTAL_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_AUDIO_BYTES: usize = 16 * 1024 * 1024;
const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Edge WebSocket 请求的音频编码格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EdgeOutputFormat {
    /// `audio-24khz-48kbitrate-mono-mp3`（微软 Edge 朗读接口实际放行的默认格式）。
    #[default]
    Mp3_24k48k,
    /// `raw-24khz-16bit-mono-pcm`（24 kHz 16-bit 小端单声道裸 PCM；若服务端以 1007 拒收则自动回退 MP3）。
    Raw24k16BitMonoPcm,
}

impl EdgeOutputFormat {
    pub const fn as_header_str(self) -> &'static str {
        match self {
            Self::Mp3_24k48k => "audio-24khz-48kbitrate-mono-mp3",
            Self::Raw24k16BitMonoPcm => "raw-24khz-16bit-mono-pcm",
        }
    }
}

/// 微软 Edge 在线朗读合成客户端（每句建立一次短会话请求 SSML 音频）。
#[derive(Debug, Clone)]
pub struct EdgeTts {
    url: String,
    voice: String,
    speed: f32,
    output_format: EdgeOutputFormat,
}

impl EdgeTts {
    pub fn new(url: &str, voice: &str, speed: f32) -> Result<Self, ProviderError> {
        let url = url.trim();
        let url = if url.is_empty() { DEFAULT_TTS_URL } else { url };
        if !(url.starts_with("wss://") || url.starts_with("ws://")) {
            return Err(ProviderError::with_category(
                DiagCategory::Config,
                "微软 Edge 合成地址必须以 wss:// 开头",
            ));
        }
        let voice = voice.trim();
        if voice.is_empty() {
            return Err(ProviderError::with_category(
                DiagCategory::Config,
                "微软 Edge 合成需要选择音色",
            ));
        }
        if voice.len() > 64
            || !voice
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        {
            return Err(ProviderError::with_category(
                DiagCategory::Config,
                "微软 Edge 音色名称格式不正确",
            ));
        }
        if !(0.5..=2.0).contains(&speed) {
            return Err(ProviderError::with_category(
                DiagCategory::Config,
                "微软 Edge 语速须在 0.5 ~ 2.0 之间",
            ));
        }
        Ok(Self {
            url: url.to_owned(),
            voice: voice.to_owned(),
            speed,
            output_format: EdgeOutputFormat::Mp3_24k48k,
        })
    }

    pub fn with_output_format(mut self, format: EdgeOutputFormat) -> Self {
        self.output_format = format;
        self
    }

    async fn speak_stream(
        &self,
        text: &str,
        chunks: tokio::sync::mpsc::UnboundedSender<Pcm>,
    ) -> Result<(), ProviderError> {
        let clean = sanitize_ssml_text(text);
        if clean.is_empty() {
            return Err(ProviderError::with_category(
                DiagCategory::Config,
                "微软 Edge 合成文本为空",
            ));
        }
        let started = Instant::now();
        match self
            .speak_once_stream(&clean, self.output_format, started, &chunks)
            .await
        {
            Ok(()) => Ok(()),
            Err(err)
                if self.output_format == EdgeOutputFormat::Raw24k16BitMonoPcm
                    && err.is_format_rejected =>
            {
                self.speak_once_stream(&clean, EdgeOutputFormat::Mp3_24k48k, started, &chunks)
                    .await
                    .map_err(|e| e.error)
            }
            Err(err) => Err(err.error),
        }
    }

    async fn speak_once_stream(
        &self,
        escaped_text: &str,
        format: EdgeOutputFormat,
        started: Instant,
        chunks: &tokio::sync::mpsc::UnboundedSender<Pcm>,
    ) -> Result<(), AttemptError> {
        let mut ws = self.connect().await.map_err(|error| AttemptError {
            error,
            is_format_rejected: false,
        })?;

        let config_msg = build_speech_config_message(format);
        ws.send(WsMessage::Text(config_msg.into()))
            .await
            .map_err(|err| AttemptError {
                error: describe_ws_io("微软 Edge 合成发送配置失败", err),
                is_format_rejected: false,
            })?;

        let request_id = random_hex_lower(16);
        let ssml_msg = build_ssml_message(&request_id, &self.voice, self.speed, escaped_text);
        ws.send(WsMessage::Text(ssml_msg.into()))
            .await
            .map_err(|err| AttemptError {
                error: describe_ws_io("微软 Edge 合成发送文本失败", err),
                is_format_rejected: false,
            })?;

        let mut total_audio_bytes: usize = 0;
        let mut decoder = StreamingEdgeDecoder::new(format);
        let mut saw_turn_end = false;
        let mut receiver_closed = false;
        loop {
            if chunks.is_closed() {
                receiver_closed = true;
                break;
            }
            let remaining = TTS_TOTAL_TIMEOUT
                .checked_sub(started.elapsed())
                .filter(|d| !d.is_zero())
                .ok_or_else(|| AttemptError {
                    error: ProviderError::with_category(
                        DiagCategory::Network,
                        "微软 Edge 合成整句超时（非官方接口可能响应缓慢或网络不通）",
                    ),
                    is_format_rejected: false,
                })?;
            let wait = remaining.min(TTS_IDLE_TIMEOUT);
            let next = tokio::select! {
                biased;
                () = chunks.closed() => {
                    receiver_closed = true;
                    break;
                }
                res = tokio::time::timeout(wait, ws.next()) => {
                    res.map_err(|_| AttemptError {
                        error: ProviderError::with_category(
                            DiagCategory::Network,
                            "等待微软 Edge 合成音频超时",
                        ),
                        is_format_rejected: false,
                    })?
                }
            };
            let Some(frame) = next else {
                break;
            };
            let msg = frame.map_err(|err| AttemptError {
                error: describe_ws_io("微软 Edge 合成连接中断", err),
                is_format_rejected: false,
            })?;
            match msg {
                WsMessage::Text(text) => {
                    if has_header_path(&text, "turn.end") {
                        saw_turn_end = true;
                        break;
                    }
                }
                WsMessage::Binary(bytes) => {
                    if bytes.len() > MAX_MESSAGE_BYTES {
                        return Err(AttemptError {
                            error: ProviderError::with_category(
                                DiagCategory::Model,
                                "微软 Edge 合成单帧体积异常",
                            ),
                            is_format_rejected: false,
                        });
                    }
                    let slice = extract_audio_chunk(&bytes).map_err(|error| AttemptError {
                        error,
                        is_format_rejected: false,
                    })?;
                    if !slice.is_empty() {
                        total_audio_bytes = total_audio_bytes.saturating_add(slice.len());
                        if total_audio_bytes > MAX_AUDIO_BYTES {
                            return Err(AttemptError {
                                error: ProviderError::with_category(
                                    DiagCategory::Model,
                                    "微软 Edge 合成返回的音频超过大小上限",
                                ),
                                is_format_rejected: false,
                            });
                        }
                        if let Some(pcm) = decoder.push(slice).map_err(|error| AttemptError {
                            error,
                            is_format_rejected: false,
                        })? && chunks.send(pcm).is_err()
                        {
                            receiver_closed = true;
                            break;
                        }
                    }
                }
                WsMessage::Close(close) => {
                    let _ = ws.close(None).await;
                    if let Some(frame) = close {
                        let code = u16::from(frame.code);
                        if code != 1000 {
                            let hint = crate::safe_hint(&frame.reason);
                            return Err(AttemptError {
                                error: ProviderError::with_category(
                                    DiagCategory::Model,
                                    format!(
                                        "微软 Edge 合成被服务端关闭（状态码 {code}，非官方接口可能已调整）{hint}"
                                    ),
                                ),
                                is_format_rejected: code == 1007
                                    && total_audio_bytes == 0
                                    && !decoder.emitted_any(),
                            });
                        }
                    }
                    break;
                }
                WsMessage::Ping(payload) => {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(3),
                        ws.send(WsMessage::Pong(payload)),
                    )
                    .await;
                }
                WsMessage::Pong(_) | WsMessage::Frame(_) => {}
            }
        }
        if receiver_closed {
            tokio::spawn(async move {
                let _ = tokio::time::timeout(Duration::from_millis(200), ws.close(None)).await;
            });
            return Ok(());
        }
        if total_audio_bytes == 0 {
            let _ = tokio::time::timeout(Duration::from_millis(200), ws.close(None)).await;
            let reason = if saw_turn_end {
                "微软 Edge 合成未返回任何音频数据"
            } else {
                "微软 Edge 合成连接提前关闭，未收到音频数据"
            };
            return Err(AttemptError {
                error: ProviderError::with_category(DiagCategory::Model, reason),
                is_format_rejected: false,
            });
        }
        // 先把尾部剩余帧解码并立刻发给播放泵，随后后台短时关闭 WebSocket，
        // 让 synthesize_stream 立即返回并关闭通道，不让关闭握手拖慢下一句衔接。
        if let Some(tail) = decoder.finish().map_err(|error| AttemptError {
            error,
            is_format_rejected: false,
        })? {
            let _ = chunks.send(tail);
        }
        tokio::spawn(async move {
            let _ = tokio::time::timeout(Duration::from_millis(200), ws.close(None)).await;
        });
        Ok(())
    }

    async fn connect(&self) -> Result<Ws, ProviderError> {
        let connection_id = random_hex_lower(16);
        let sec_ms_gec = drm::generate_sec_ms_gec();
        let muid = random_hex_upper(16);
        let full_url = append_edge_handshake_query(&self.url, &connection_id, &sec_ms_gec);

        let mut request = full_url.into_client_request().map_err(|_| {
            ProviderError::with_category(DiagCategory::Config, "微软 Edge 合成地址格式不正确")
        })?;
        let headers = request.headers_mut();
        headers.insert("Pragma", HeaderValue::from_static("no-cache"));
        headers.insert("Cache-Control", HeaderValue::from_static("no-cache"));
        headers.insert("User-Agent", HeaderValue::from_static(EDGE_USER_AGENT));
        headers.insert("Origin", HeaderValue::from_static(EDGE_ORIGIN));
        if let Ok(cookie) = HeaderValue::from_str(&format!("muid={muid};")) {
            headers.insert("Cookie", cookie);
        }

        let connector = if self.url.starts_with("ws://") {
            Connector::Plain
        } else {
            Connector::Rustls(tls_config()?)
        };
        let mut config = tungstenite::protocol::WebSocketConfig::default();
        config.max_message_size = Some(MAX_MESSAGE_BYTES);
        config.max_frame_size = Some(MAX_MESSAGE_BYTES);

        let fut = tokio_tungstenite::connect_async_tls_with_config(
            request,
            Some(config),
            false,
            Some(connector),
        );
        let (stream, _) = tokio::time::timeout(CONNECT_TIMEOUT, fut)
            .await
            .map_err(|_| {
                ProviderError::with_category(DiagCategory::Network, "连接微软 Edge 免费合成超时")
                    .hint("检查电脑能否正常上网，或改用本地语音合成")
            })?
            .map_err(describe_connect_error)?;
        Ok(stream)
    }
}

impl Tts for EdgeTts {
    fn voice_identity(&self) -> Option<String> {
        crate::cloud_voice_identity(&self.url, "edge-tts", &self.voice, self.speed)
    }

    fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
        Box::pin(async move {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            self.speak_stream(text, tx).await?;
            let mut samples = Vec::new();
            let mut sample_rate = TTS_SAMPLE_RATE;
            while let Some(chunk) = rx.recv().await {
                if samples.is_empty() && chunk.sample_rate > 0 {
                    sample_rate = chunk.sample_rate;
                }
                samples.extend_from_slice(&chunk.samples);
            }
            if samples.is_empty() {
                return Err(ProviderError::with_category(
                    DiagCategory::Model,
                    "微软 Edge 合成未返回任何音频数据",
                ));
            }
            Ok(Pcm {
                samples,
                sample_rate,
            })
        })
    }

    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        chunks: tokio::sync::mpsc::UnboundedSender<Pcm>,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(self.speak_stream(text, chunks))
    }

    fn model_name(&self) -> Option<String> {
        Some(format!("edge/{}", self.voice))
    }
}

struct AttemptError {
    error: ProviderError,
    is_format_rejected: bool,
}

fn tls_config() -> Result<Arc<rustls::ClientConfig>, ProviderError> {
    static CONFIG: OnceLock<Option<Arc<rustls::ClientConfig>>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = rustls::RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .ok()
            .map(|builder| Arc::new(builder.with_root_certificates(roots).with_no_client_auth()))
        })
        .clone()
        .ok_or_else(|| ProviderError::with_category(DiagCategory::Internal, "TLS 初始化失败"))
}

fn describe_connect_error(error: tungstenite::Error) -> ProviderError {
    match error {
        tungstenite::Error::Http(response) => {
            let status = response.status().as_u16();
            let upstream = response
                .body()
                .as_deref()
                .and_then(|body| crate::upstream_text(&String::from_utf8_lossy(body)));
            let (category, reason, hint) = match status {
                401 | 403 => (
                    DiagCategory::Auth,
                    "被服务端拒绝（非官方接口校验可能已变更，或电脑系统时间偏差过大）",
                    "核对电脑系统时间是否准确，或切换为本地语音合成 / 其他云端合成",
                ),
                429 => (
                    DiagCategory::Quota,
                    "请求过于频繁，已被临时限流",
                    "稍后再试，或切换为本地语音合成",
                ),
                500..=599 => (
                    DiagCategory::Model,
                    "微软服务端暂时异常",
                    "稍后再试，或切换为本地语音合成",
                ),
                _ => (
                    DiagCategory::Model,
                    "握手未通过（非官方接口可能已变更）",
                    "建议改用本地语音合成或其他正式云端合成服务",
                ),
            };
            let mut out = ProviderError::with_category(
                category,
                format!("微软 Edge 免费合成连接失败（HTTP {status}）：{reason}"),
            )
            .hint(hint);
            if let Some(detail) = upstream {
                out = out.detail(detail);
            }
            out
        }
        tungstenite::Error::Tls(_) => ProviderError::with_category(
            DiagCategory::Network,
            "微软 Edge 合成安全连接（TLS）握手失败",
        ),
        tungstenite::Error::Io(io) => ProviderError::with_category(
            DiagCategory::Network,
            "连不上微软 Edge 免费合成服务，请检查网络",
        )
        .detail(io.to_string()),
        other => ProviderError::with_category(DiagCategory::Network, "微软 Edge 免费合成握手失败")
            .detail(other.to_string()),
    }
}

fn describe_ws_io(prefix: &str, error: tungstenite::Error) -> ProviderError {
    ProviderError::with_category(DiagCategory::Network, prefix).detail(error.to_string())
}

fn append_edge_handshake_query(base_url: &str, connection_id: &str, sec_ms_gec: &str) -> String {
    let sep = if base_url.contains('?') { '&' } else { '?' };
    format!(
        "{base_url}{sep}TrustedClientToken={TRUSTED_CLIENT_TOKEN}&ConnectionId={connection_id}&Sec-MS-GEC={sec_ms_gec}&Sec-MS-GEC-Version={SEC_MS_GEC_VERSION}"
    )
}

fn random_hex_lower(byte_len: usize) -> String {
    let mut buf = vec![0u8; byte_len];
    let _ = getrandom::fill(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

fn random_hex_upper(byte_len: usize) -> String {
    let mut buf = vec![0u8; byte_len];
    let _ = getrandom::fill(&mut buf);
    buf.iter().map(|b| format!("{b:02X}")).collect()
}

fn js_utc_timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let h = sod / 3_600;
    let m = (sod % 3_600) / 60;
    let s = sod % 60;
    let wday = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][days.rem_euclid(7) as usize];
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    let mon = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][(month - 1) as usize];
    format!(
        "{wday} {mon} {d:02} {year:04} {h:02}:{m:02}:{s:02} GMT+0000 (Coordinated Universal Time)"
    )
}

fn build_speech_config_message(format: EdgeOutputFormat) -> String {
    let ts = js_utc_timestamp();
    let fmt = format.as_header_str();
    format!(
        "X-Timestamp:{ts}\r\nContent-Type:application/json; charset=utf-8\r\nPath:speech.config\r\n\r\n\
         {{\"context\":{{\"synthesis\":{{\"audio\":{{\"metadataoptions\":{{\"sentenceBoundaryEnabled\":\"false\",\"wordBoundaryEnabled\":\"false\"}},\"outputFormat\":\"{fmt}\"}}}}}}}}"
    )
}

fn build_ssml_message(request_id: &str, voice: &str, speed: f32, escaped_text: &str) -> String {
    let ts = js_utc_timestamp();
    let rate_pct = ((speed - 1.0) * 100.0).round() as i32;
    let lang = voice_xml_lang(voice);
    format!(
        "X-RequestId:{request_id}\r\nContent-Type:application/ssml+xml\r\nX-Timestamp:{ts}Z\r\nPath:ssml\r\n\r\n\
         <speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis' xml:lang='{lang}'><voice name='{voice}'><prosody pitch='+0Hz' rate='{rate_pct:+}%' volume='+0%'>{escaped_text}</prosody></voice></speak>"
    )
}

fn voice_xml_lang(voice: &str) -> &str {
    let mut parts = voice.split('-');
    if let (Some(a), Some(b)) = (parts.next(), parts.next()) {
        let prefix_len = a.len() + 1 + b.len();
        if a.len() == 2 && b.len() == 2 && voice.len() > prefix_len {
            return &voice[..prefix_len];
        }
    }
    "zh-CN"
}

/// 过滤 XML 1.0 非法控制字符并转义 SSML 特殊字符，防止文本中的符号破坏 SSML 结构。
pub fn sanitize_ssml_text(raw: &str) -> String {
    let trimmed = raw.trim();
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.trim().to_owned()
}

fn has_header_path(message: &str, expected_path: &str) -> bool {
    let head = message.split("\r\n\r\n").next().unwrap_or(message);
    head.lines().any(|line| {
        line.split_once(':').is_some_and(|(k, v)| {
            k.trim().eq_ignore_ascii_case("Path") && v.trim().eq_ignore_ascii_case(expected_path)
        })
    })
}

fn extract_audio_chunk(frame: &[u8]) -> Result<&[u8], ProviderError> {
    if frame.len() < 2 {
        return Err(ProviderError::with_category(
            DiagCategory::Model,
            "微软 Edge 合成返回的二进制帧过短",
        ));
    }
    let header_len = u16::from_be_bytes([frame[0], frame[1]]) as usize;
    let body_offset = 2 + header_len;
    if body_offset > frame.len() {
        return Err(ProviderError::with_category(
            DiagCategory::Model,
            "微软 Edge 合成返回的二进制帧头长度越界",
        ));
    }
    let header_str = std::str::from_utf8(&frame[2..body_offset]).map_err(|_| {
        ProviderError::with_category(
            DiagCategory::Model,
            "微软 Edge 合成返回的二进制帧头编码无效",
        )
    })?;
    if !has_header_path(header_str, "audio") {
        return Ok(&[]);
    }
    Ok(&frame[body_offset..])
}

/// 增量流式解码器（n230）：Edge WebSocket 每收到一段二进制音频帧立即解码已完整的帧并推给播放泵，
/// 避免等整句 `turn.end` + 关闭握手才出第一帧声音。
enum StreamingEdgeDecoder {
    RawPcm {
        pending: Vec<u8>,
        emitted_any: bool,
    },
    Mp3 {
        decoder: nanomp3::Decoder,
        pending: Vec<u8>,
        checked_id3: bool,
        saw_first_frame: bool,
        sample_rate: u32,
        emitted_any: bool,
    },
}

impl StreamingEdgeDecoder {
    fn new(format: EdgeOutputFormat) -> Self {
        match format {
            EdgeOutputFormat::Raw24k16BitMonoPcm => Self::RawPcm {
                pending: Vec::new(),
                emitted_any: false,
            },
            EdgeOutputFormat::Mp3_24k48k => Self::Mp3 {
                decoder: nanomp3::Decoder::new(),
                pending: Vec::new(),
                checked_id3: false,
                saw_first_frame: false,
                sample_rate: 0,
                emitted_any: false,
            },
        }
    }

    fn emitted_any(&self) -> bool {
        match self {
            Self::RawPcm { emitted_any, .. } | Self::Mp3 { emitted_any, .. } => *emitted_any,
        }
    }

    fn push(&mut self, slice: &[u8]) -> Result<Option<Pcm>, ProviderError> {
        match self {
            Self::RawPcm {
                pending,
                emitted_any,
            } => {
                pending.extend_from_slice(slice);
                let even = pending.len() & !1;
                if even < 2 {
                    return Ok(None);
                }
                let samples: Vec<i16> = pending[..even]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&[lo, hi]| i16::from_le_bytes([lo, hi]))
                    .collect();
                pending.drain(..even);
                *emitted_any = true;
                Ok(Some(Pcm {
                    samples,
                    sample_rate: TTS_SAMPLE_RATE,
                }))
            }
            Self::Mp3 { .. } => {
                if let Self::Mp3 { pending, .. } = self {
                    pending.extend_from_slice(slice);
                }
                self.drain_mp3(false)
            }
        }
    }

    fn finish(&mut self) -> Result<Option<Pcm>, ProviderError> {
        match self {
            Self::RawPcm {
                pending,
                emitted_any,
            } => {
                if !*emitted_any {
                    return Err(ProviderError::with_category(
                        DiagCategory::Audio,
                        "微软 Edge 合成返回的原始 PCM 字节长度异常",
                    ));
                }
                if !pending.is_empty() {
                    laser_runtime::app_log::warn(
                        "edge-tts",
                        format!(
                            "微软 Edge 原始 PCM 末尾多出 {} 字节奇尾，已丢弃",
                            pending.len()
                        ),
                    );
                    pending.clear();
                }
                Ok(None)
            }
            Self::Mp3 { .. } => {
                let tail = self.drain_mp3(true)?;
                if tail.is_none() && !self.emitted_any() {
                    return Err(ProviderError::with_category(
                        DiagCategory::Audio,
                        "微软 Edge 合成返回的 MP3 音频无法解码",
                    ));
                }
                Ok(tail)
            }
        }
    }

    fn drain_mp3(&mut self, flush: bool) -> Result<Option<Pcm>, ProviderError> {
        let Self::Mp3 {
            decoder,
            pending,
            checked_id3,
            saw_first_frame,
            sample_rate,
            emitted_any,
        } = self
        else {
            return Ok(None);
        };
        if !*checked_id3 {
            if pending.len() < 10 {
                if !flush {
                    return Ok(None);
                }
                *checked_id3 = true;
            } else if pending.starts_with(b"ID3") {
                let id3_len = nanomp3::id3v2_len(pending);
                if id3_len == 0 {
                    *checked_id3 = true;
                } else if pending.len() < id3_len {
                    if !flush {
                        return Ok(None);
                    }
                    pending.clear();
                    *checked_id3 = true;
                } else {
                    pending.drain(..id3_len);
                    *checked_id3 = true;
                }
            } else {
                *checked_id3 = true;
            }
        }
        if pending.is_empty() {
            return Ok(None);
        }
        if flush {
            let trimmed_len = nanomp3::strip_trailing_tags(pending).len();
            pending.truncate(trimmed_len);
            if pending.is_empty() {
                return Ok(None);
            }
        }
        // 非 flush 时通过只读帧扫描确认至少已有 2 个完整 MP3 帧，只解码到最后一帧起始处（留末尾帧做头同步前瞻，绝不误丢跨块拆分的帧）
        let safe_end = if flush {
            pending.len()
        } else {
            let mut last_offset = None;
            let mut count = 0usize;
            for frame in nanomp3::frames(pending) {
                last_offset = Some(frame.offset);
                count += 1;
            }
            if count < 2 {
                return Ok(None);
            }
            last_offset.unwrap_or(0)
        };
        let mut frame_pcm = [0i16; nanomp3::MAX_SAMPLES_PER_FRAME];
        let mut out_samples = Vec::new();
        let mut pos = 0usize;
        while pos < safe_end {
            if !*saw_first_frame
                && let Some(first) = nanomp3::frames(&pending[pos..]).next()
                && first.offset == 0
                && nanomp3::VbrTag::parse(first.data).is_some()
            {
                pos += first.data.len();
                *saw_first_frame = true;
                continue;
            }
            let (consumed, res) = decoder.decode(&pending[pos..], &mut frame_pcm);
            if consumed == 0 {
                break;
            }
            pos += consumed;
            *saw_first_frame = true;
            if let Ok(info) = res
                && info.samples_produced > 0
                && info.sample_rate > 0
            {
                if *sample_rate == 0 {
                    *sample_rate = info.sample_rate;
                }
                if info.sample_rate != *sample_rate {
                    continue;
                }
                match info.channels {
                    nanomp3::Channels::Stereo => {
                        let interleaved = &frame_pcm[..info.samples_produced * 2];
                        out_samples.extend(
                            interleaved
                                .as_chunks::<2>()
                                .0
                                .iter()
                                .map(|&[l, r]| ((i32::from(l) + i32::from(r)) / 2) as i16),
                        );
                    }
                    nanomp3::Channels::Mono => {
                        out_samples.extend_from_slice(&frame_pcm[..info.samples_produced]);
                    }
                }
            }
        }
        if pos > 0 {
            pending.drain(..pos.min(pending.len()));
        }
        if out_samples.is_empty() {
            return Ok(None);
        }
        *emitted_any = true;
        Ok(Some(Pcm {
            samples: out_samples,
            sample_rate: *sample_rate,
        }))
    }
}

/// 解码 Edge WebSocket 返回的音频字节（支持 24 kHz 16-bit 小端裸 PCM 与 MP3 两种格式）。
pub fn decode_edge_audio(format: EdgeOutputFormat, bytes: &[u8]) -> Result<Pcm, ProviderError> {
    match format {
        EdgeOutputFormat::Raw24k16BitMonoPcm => decode_raw_pcm_24k(bytes),
        EdgeOutputFormat::Mp3_24k48k => decode_mp3(bytes),
    }
}

fn decode_raw_pcm_24k(bytes: &[u8]) -> Result<Pcm, ProviderError> {
    if bytes.len() < 2 || !bytes.len().is_multiple_of(2) {
        return Err(ProviderError::with_category(
            DiagCategory::Audio,
            "微软 Edge 合成返回的原始 PCM 字节长度异常",
        ));
    }
    let samples: Vec<i16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[lo, hi]| i16::from_le_bytes([lo, hi]))
        .collect();
    Ok(Pcm {
        samples,
        sample_rate: TTS_SAMPLE_RATE,
    })
}

fn decode_mp3(bytes: &[u8]) -> Result<Pcm, ProviderError> {
    let decoded = nanomp3::decode_all::<i16>(bytes);
    if decoded.samples.is_empty() || decoded.sample_rate == 0 {
        return Err(ProviderError::with_category(
            DiagCategory::Audio,
            "微软 Edge 合成返回的 MP3 音频无法解码",
        ));
    }
    let samples = match decoded.channels {
        Some(nanomp3::Channels::Stereo) => decoded
            .samples
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[l, r]| ((i32::from(l) + i32::from(r)) / 2) as i16)
            .collect(),
        _ => decoded.samples,
    };
    if samples.is_empty() {
        return Err(ProviderError::with_category(
            DiagCategory::Audio,
            "微软 Edge 合成解码后的音频为空",
        ));
    }
    Ok(Pcm {
        samples,
        sample_rate: decoded.sample_rate,
    })
}

#[cfg(test)]
mod tests;
