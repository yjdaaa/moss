//! Deepgram 流式语音识别与 Aura 朗读（2026-12-23）。识别按官方文档 `/v1/listen` 实现：
//!
//! - 鉴权头是 `Authorization: Token <key>`；密钥只进请求头，不进地址、日志与错误说明；
//! - 参数都在查询串里，音频直接发 16 kHz 单声道 PCM 二进制帧；
//! - 服务端把一段话切成多个 `Results`：`is_final` 的片段不再变化，逐段累加；未定稿的片段每次整体替换；
//! - 说完发 `CloseStream`，服务端吐完剩余结果后发 `Metadata` 收尾。
//!
//! 朗读按 `POST /v1/speak` 实现，与识别共用同一个密钥和同一种鉴权头；要 16 kHz WAV，一句一次请求，不自动重试。

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::{self, Message as WsMessage};

use crate::doubao::{ASR_SAMPLE_RATE, network_drop, open_ws, send_binary};
use crate::openai::{
    MAX_AUDIO_BYTES, check_status, classify_http_status, describe_send_error, error_upstream,
    no_retry_client_for_url, read_body,
};
use crate::resample::Resampler;
use crate::{Asr, AsrStream, BoxFuture, DiagCategory, Pcm, ProviderError, StreamingAsr, Tts};

const LABEL: &str = "Deepgram 识别";
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
/// 说完后等最终结果的上限
const FINAL_TIMEOUT: Duration = Duration::from_secs(10);
/// 整段识别的总上限
const TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(30);
/// 每包音频的样本数（100 ms）
const PACKET_SAMPLES: usize = 1_600;
/// 热词总字数上限：官方限制每次请求 500 token，中文按每字最多 3 token 留足余量。
const MAX_KEYTERM_CHARS: usize = 160;

/// Deepgram 流式识别。`Debug` 不输出密钥。
pub struct DeepgramAsr {
    config: Arc<Config>,
}

struct Config {
    /// 已带好全部查询参数
    url: String,
    auth: HeaderValue,
}

impl std::fmt::Debug for DeepgramAsr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeepgramAsr")
            .field("url", &self.config.url)
            .finish_non_exhaustive()
    }
}

impl DeepgramAsr {
    /// `url` 为完整的 `/v1/listen` 地址；`hotwords` 只对 Nova-3 生效（官方 keyterm 仅支持 Nova-3）。
    pub fn new(
        url: &str,
        api_key: &str,
        model: &str,
        hotwords: &[String],
    ) -> Result<Self, ProviderError> {
        let auth = auth_header("Deepgram", "Token ", api_key)?;
        let mut url = reqwest::Url::parse(url.trim())
            .ok()
            .filter(|url| matches!(url.scheme(), "ws" | "wss"))
            .ok_or_else(|| {
                ProviderError::with_category(DiagCategory::Config, "Deepgram 地址须以 wss:// 开头")
            })?;
        url.query_pairs_mut()
            .append_pair("model", model.trim())
            .append_pair("language", "zh-CN")
            .append_pair("encoding", "linear16")
            .append_pair("sample_rate", &ASR_SAMPLE_RATE.to_string())
            .append_pair("channels", "1")
            .append_pair("interim_results", "true")
            .append_pair("smart_format", "true")
            // 默认 10 ms 会在词间把一句话切碎；句子何时说完由 MOSS 自己判停
            .append_pair("endpointing", "300");
        if model.trim().starts_with("nova-3") {
            let mut total = 0;
            for word in hotwords {
                let word: String = word.chars().filter(|c| !c.is_control()).take(32).collect();
                let length = word.chars().count();
                if length > 0 && total + length <= MAX_KEYTERM_CHARS {
                    total += length;
                    url.query_pairs_mut().append_pair("keyterm", &word);
                }
            }
        }
        Ok(Self {
            config: Arc::new(Config {
                url: url.into(),
                auth,
            }),
        })
    }
}

/// 生成 `Authorization` 头的值：`prefix` 加密钥（AssemblyAI 不带前缀）；`Debug` 输出时隐藏。
pub(crate) fn auth_header(
    vendor: &str,
    prefix: &str,
    api_key: &str,
) -> Result<HeaderValue, ProviderError> {
    let api_key = api_key.trim();
    if api_key.is_empty() {
        return Err(ProviderError::with_category(
            DiagCategory::Auth,
            format!("{vendor} 需要填写密钥（API Key）"),
        ));
    }
    let mut auth = HeaderValue::from_str(&format!("{prefix}{api_key}")).map_err(|_| {
        ProviderError::with_category(
            DiagCategory::Config,
            format!("{vendor} 密钥含有不能放进请求头的字符"),
        )
    })?;
    auth.set_sensitive(true);
    Ok(auth)
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum ServerMessage {
    Results {
        #[serde(default)]
        is_final: bool,
        channel: Channel,
    },
    Metadata {},
    Error {
        #[serde(default)]
        description: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct Channel {
    alternatives: Vec<Alternative>,
}

#[derive(Deserialize)]
struct Alternative {
    transcript: String,
}

/// 拼接两段文字：两侧都是英文或数字时补空格，中文直接相连。
pub(crate) fn join(left: &str, right: &str) -> String {
    let right = right.trim();
    let ascii_word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    if ascii_word(left.chars().last()) && ascii_word(right.chars().next()) {
        format!("{left} {right}")
    } else {
        format!("{left}{right}")
    }
}

pub(crate) fn describe_handshake(label: &str, error: tungstenite::Error) -> ProviderError {
    match error {
        tungstenite::Error::Http(response) => classify_http_status(
            label,
            response.status().as_u16(),
            response.body().as_deref().and_then(error_upstream),
        ),
        other => crate::doubao::describe_connect_error(label, other),
    }
}

/// 致命错误时服务端不发 `Error`，直接带原因关闭连接。
fn closed_by_server(frame: Option<CloseFrame>) -> ProviderError {
    let error = ProviderError::with_category(
        DiagCategory::Model,
        format!("{LABEL}没给出完整结果就断开了连接"),
    )
    .hint("稍后再试；一直这样就检查模型名称，或到 Deepgram 控制台查看服务状态");
    match frame.and_then(|frame| crate::upstream_text(&frame.reason)) {
        Some(reason) => error.detail(format!("服务方原话：{reason}")),
        None => error,
    }
}

async fn recognize(
    config: Arc<Config>,
    mut audio: UnboundedReceiver<Vec<i16>>,
    interim: Option<tokio::sync::watch::Sender<String>>,
) -> Result<String, ProviderError> {
    let mut request = config.url.as_str().into_client_request().map_err(|_| {
        ProviderError::with_category(DiagCategory::Config, format!("{LABEL}地址无效"))
    })?;
    request
        .headers_mut()
        .insert("Authorization", config.auth.clone());
    let (mut write, mut read) = open_ws(request, LABEL, describe_handshake).await?.split();
    let mut pending: Vec<i16> = Vec::new();
    let mut settled = String::new();
    // 说完之前不限时（会话层限制一段话的最长时间），说完后限时等最终结果
    let mut deadline: Option<Instant> = None;
    loop {
        let wait = async {
            match deadline {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            chunk = audio.recv(), if deadline.is_none() => {
                let finished = chunk.is_none();
                pending.extend(chunk.unwrap_or_default());
                let ready = if finished {
                    pending.len()
                } else {
                    pending.len() / PACKET_SAMPLES * PACKET_SAMPLES
                };
                let samples: Vec<i16> = pending.drain(..ready).collect();
                for packet in samples.chunks(PACKET_SAMPLES) {
                    let bytes = packet.iter().flat_map(|sample| sample.to_le_bytes()).collect();
                    send_binary(&mut write, bytes, LABEL).await?;
                }
                if finished {
                    let close = WsMessage::text(r#"{"type":"CloseStream"}"#);
                    tokio::time::timeout(SEND_TIMEOUT, write.send(close))
                        .await
                        .map_err(|_| ProviderError::with_category(DiagCategory::Network, format!("{LABEL}发送数据超时")))?
                        .map_err(|error| network_drop(LABEL, &error))?;
                    deadline = Some(Instant::now() + FINAL_TIMEOUT);
                }
            }
            message = read.next() => {
                let data = match message {
                    Some(Ok(WsMessage::Text(data))) => data,
                    Some(Ok(WsMessage::Close(frame))) => return Err(closed_by_server(frame)),
                    None => return Err(closed_by_server(None)),
                    Some(Ok(_)) => continue,
                    Some(Err(error)) => return Err(network_drop(LABEL, &error)),
                };
                let message = serde_json::from_str(data.as_str()).map_err(|_| {
                    ProviderError::with_category(DiagCategory::Model, format!("{LABEL}返回了看不懂的数据"))
                })?;
                match message {
                    ServerMessage::Results { is_final, channel } => {
                        let piece = channel.alternatives.first().map_or("", |best| best.transcript.as_str());
                        let current = join(&settled, piece);
                        if is_final {
                            settled.clone_from(&current);
                        }
                        // 空片段不覆盖已显示的文字
                        if let Some(interim) = &interim && !piece.trim().is_empty() {
                            interim.send_if_modified(|shown| {
                                let changed = *shown != current;
                                *shown = current;
                                changed
                            });
                        }
                    }
                    ServerMessage::Metadata {} if deadline.is_some() => return Ok(settled),
                    ServerMessage::Error { description } => {
                        let error = ProviderError::with_category(DiagCategory::Model, format!("{LABEL}出错"));
                        return Err(match crate::upstream_text(&description) {
                            Some(text) => error.detail(format!("服务方原话：{text}")),
                            None => error,
                        });
                    }
                    ServerMessage::Metadata {} | ServerMessage::Other => {}
                }
            }
            () = wait => {
                return Err(ProviderError::with_category(DiagCategory::Network, format!("{LABEL}等待结果超时")));
            }
        }
    }
}

impl StreamingAsr for DeepgramAsr {
    fn start(&self) -> AsrStream {
        let (audio_tx, audio_rx) = unbounded_channel();
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        let (interim_tx, interim) = tokio::sync::watch::channel(String::new());
        let config = self.config.clone();
        let task = tokio::spawn(async move {
            let _ = result_tx.send(recognize(config, audio_rx, Some(interim_tx)).await);
        });
        AsrStream::new(audio_tx, result_rx, task).with_interim(interim)
    }
}

impl Asr for DeepgramAsr {
    /// 整段识别：一次送完整段音频（流式识别失败时的退路，也用于“测试模型”）。
    fn transcribe<'a>(
        &'a self,
        pcm: &'a [i16],
        sample_rate: u32,
    ) -> BoxFuture<'a, Result<String, ProviderError>> {
        Box::pin(async move {
            let (audio_tx, audio_rx) = unbounded_channel();
            let _ = audio_tx.send(Resampler::new(sample_rate, ASR_SAMPLE_RATE).process(pcm));
            drop(audio_tx);
            tokio::time::timeout(
                TRANSCRIBE_TIMEOUT,
                recognize(self.config.clone(), audio_rx, None),
            )
            .await
            .unwrap_or_else(|_| {
                Err(ProviderError::with_category(
                    DiagCategory::Network,
                    format!("{LABEL}超时"),
                ))
            })
        })
    }
}

const SPEAK_LABEL: &str = "Deepgram 朗读";
/// 一句话朗读的总上限（含收完声音）
const SPEAK_TIMEOUT: Duration = Duration::from_secs(30);

/// Deepgram Aura 朗读（官方音色按模型名区分，目前没有中文音色）。`Debug` 不输出密钥。
pub struct DeepgramTts {
    client: reqwest::Client,
    /// 已带好全部查询参数
    url: String,
    auth: HeaderValue,
    model: String,
    speed: f32,
}

impl std::fmt::Debug for DeepgramTts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeepgramTts")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

impl DeepgramTts {
    /// `url` 为完整的 `/v1/speak` 地址；`model` 是 `aura-*`，音色已包含在模型名里。
    pub fn new(url: &str, api_key: &str, model: &str, speed: f32) -> Result<Self, ProviderError> {
        let auth = auth_header("Deepgram", "Token ", api_key)?;
        let model = model.trim();
        // 语速只有 Aura-2 支持，官方范围 0.7–1.5、步长 0.05；不合规的值会被直接退回
        let speed = if model.starts_with("aura-2-") {
            (speed.clamp(0.7, 1.5) * 20.0).round() / 20.0
        } else {
            1.0
        };
        let mut url = reqwest::Url::parse(url.trim())
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))
            .ok_or_else(|| {
                ProviderError::with_category(
                    DiagCategory::Config,
                    "Deepgram 朗读地址须以 https:// 开头",
                )
            })?;
        url.query_pairs_mut()
            .append_pair("model", model)
            .append_pair("encoding", "linear16")
            .append_pair("container", "wav")
            .append_pair("sample_rate", "16000");
        if speed != 1.0 {
            url.query_pairs_mut()
                .append_pair("speed", &format!("{speed:.2}"));
        }
        Ok(Self {
            client: no_retry_client_for_url(url.as_str())?,
            url: url.into(),
            auth,
            model: model.to_owned(),
            speed,
        })
    }
    /// 槽位真测：合成并返回上游真实 HTTP 状态码。
    pub async fn synthesize_with_status(&self, text: &str) -> Result<(u16, Pcm), ProviderError> {
        let response = self
            .client
            .post(&self.url)
            .header(reqwest::header::AUTHORIZATION, self.auth.clone())
            .timeout(SPEAK_TIMEOUT)
            .json(&serde_json::json!({"text": text}))
            .send()
            .await
            .map_err(|error| describe_send_error(SPEAK_LABEL, &error))?;
        let response = check_status(SPEAK_LABEL, response).await?;
        let http_status = response.status().as_u16();
        let pcm = crate::wav::decode_wav(&read_body(SPEAK_LABEL, response, MAX_AUDIO_BYTES).await?)
            .map_err(|error| {
                ProviderError::with_category(
                    DiagCategory::Audio,
                    format!("{SPEAK_LABEL}返回的不是可播放的 WAV 声音"),
                )
                .detail(error.to_string())
            })?;
        if pcm.samples.is_empty() {
            return Err(ProviderError::with_category(
                DiagCategory::Audio,
                format!("{SPEAK_LABEL}没有返回声音"),
            ));
        }
        Ok((http_status, pcm))
    }
}

impl Tts for DeepgramTts {
    fn voice_identity(&self) -> Option<String> {
        crate::cloud_voice_identity(&self.url, &self.model, "", self.speed)
    }

    fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
        Box::pin(async move { self.synthesize_with_status(text).await.map(|(_, pcm)| pcm) })
    }

    fn model_name(&self) -> Option<String> {
        Some(self.model.clone())
    }

    /// 固定话术都是中文，Aura 只会念英文：启动时批量预合成只会白花额度。
    fn supports_startup_prewarm(&self) -> bool {
        false
    }
}

#[cfg(test)]
#[path = "deepgram_tests.rs"]
mod tests;
