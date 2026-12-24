//! AssemblyAI v3 流式语音识别（2026-12-23）。按官方文档 `wss://streaming.assemblyai.com/v3/ws` 实现：
//!
//! - 鉴权头是 `Authorization: <key>`，**不带** `Bearer` / `Token` 前缀；密钥只进请求头；
//! - 官方流式模型支持普通话（`language_codes=["zh"]`），所以不走“上传整段再轮询”的慢接口；
//! - 服务端先发 `Begin` 才收音频，每帧须在 20–1000 ms 之间；
//! - 每句话对应一个 `turn_order`，同一句的 `Turn` 后到的整体替换先到的；
//! - 说完发 `Terminate`，服务端定稿剩余的句子后发 `Termination` 收尾。

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;

use crate::deepgram::{auth_header, describe_handshake, join};
use crate::doubao::{ASR_SAMPLE_RATE, network_drop, open_ws, send_binary};
use crate::resample::Resampler;
use crate::{Asr, AsrStream, BoxFuture, DiagCategory, ProviderError, StreamingAsr};

const LABEL: &str = "AssemblyAI 识别";
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
/// 连上后等 `Begin` 的上限
const BEGIN_TIMEOUT: Duration = Duration::from_secs(10);
/// 说完后等最终结果的上限（另加还没处理完的音频时长）
const FINAL_TIMEOUT: Duration = Duration::from_secs(10);
/// 每包音频的样本数（100 ms）
const PACKET_SAMPLES: usize = 1_600;
/// 官方要求每帧不短于 20 ms，最后一包不够时补静音
const MIN_PACKET_SAMPLES: usize = 320;
/// 官方上限：最多 100 个热词、每个不超过 50 字，超出会整个请求报错
const MAX_KEYTERMS: usize = 100;
const MAX_KEYTERM_CHARS: usize = 50;

/// AssemblyAI 流式识别。`Debug` 不输出密钥。
pub struct AssemblyAiAsr {
    config: Arc<Config>,
}

struct Config {
    /// 已带好全部查询参数
    url: String,
    auth: HeaderValue,
}

impl std::fmt::Debug for AssemblyAiAsr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AssemblyAiAsr")
            .field("url", &self.config.url)
            .finish_non_exhaustive()
    }
}

impl AssemblyAiAsr {
    /// `url` 为完整的 `/v3/ws` 地址。
    pub fn new(
        url: &str,
        api_key: &str,
        model: &str,
        hotwords: &[String],
    ) -> Result<Self, ProviderError> {
        let auth = auth_header("AssemblyAI", "", api_key)?;
        let mut url = reqwest::Url::parse(url.trim())
            .ok()
            .filter(|url| matches!(url.scheme(), "ws" | "wss"))
            .ok_or_else(|| {
                ProviderError::with_category(
                    DiagCategory::Config,
                    "AssemblyAI 地址须以 wss:// 开头",
                )
            })?;
        let model = model.trim();
        url.query_pairs_mut()
            .append_pair("speech_model", model)
            .append_pair("sample_rate", &ASR_SAMPLE_RATE.to_string())
            .append_pair("encoding", "pcm_s16le")
            .append_pair("language_codes", r#"["zh"]"#);
        // 句子何时说完由 MOSS 自己判停；`mode=manual` 官方只有 agent 模型支持，其余模型带上会报错
        if model == "assemblyai-stt-3-7-realtime-agent" {
            url.query_pairs_mut().append_pair("mode", "manual");
        }
        let keyterms: Vec<&str> = hotwords
            .iter()
            .map(|word| word.trim())
            .filter(|word| !word.is_empty() && word.chars().count() <= MAX_KEYTERM_CHARS)
            .take(MAX_KEYTERMS)
            .collect();
        if !keyterms.is_empty() {
            url.query_pairs_mut()
                .append_pair("keyterms_prompt", &serde_json::json!(keyterms).to_string());
        }
        Ok(Self {
            config: Arc::new(Config {
                url: url.into(),
                auth,
            }),
        })
    }
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum ServerMessage {
    Begin {},
    Turn {
        turn_order: u64,
        transcript: String,
    },
    Termination {},
    Error {
        error: String,
    },
    #[serde(other)]
    Other,
}

/// 按服务方原话区分密钥、额度和其他问题：这些错误都用同一个关闭码 1008，只能看文字。
fn server_error(reason: &str) -> ProviderError {
    let lower = reason.to_ascii_lowercase();
    let error = if lower.contains("unauthorized") || lower.contains("api key") {
        ProviderError::with_category(
            DiagCategory::Auth,
            format!("{LABEL}失败，密钥无效或没有权限"),
        )
        .hint("到 AssemblyAI 控制台复制新密钥重新填写")
    } else if lower.contains("insufficient funds") {
        ProviderError::with_category(DiagCategory::Quota, format!("{LABEL}失败，账户余额不足"))
            .hint("到 AssemblyAI 控制台充值或换一个有余额的账号")
    } else if lower.contains("too many concurrent") {
        ProviderError::with_category(DiagCategory::Quota, format!("{LABEL}失败，同时连接数超限"))
            .hint("等其他识别结束后再试")
    } else {
        ProviderError::with_category(
            DiagCategory::Model,
            format!("{LABEL}没给出完整结果就断开了连接"),
        )
        .hint("稍后再试；一直这样就检查模型名称，或到 AssemblyAI 控制台查看服务状态")
    };
    match crate::upstream_text(reason) {
        Some(text) => error.detail(format!("服务方原话：{text}")),
        None => error,
    }
}

fn closed_by_server(frame: Option<CloseFrame>) -> ProviderError {
    server_error(frame.as_ref().map_or("", |frame| frame.reason.as_str()))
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
    let mut turns: Vec<(u64, String)> = Vec::new();
    let mut started: Option<Instant> = None;
    let mut sent_samples = 0usize;
    let mut finished = false;
    // 等 `Begin` 和等最终结果时限时；说话期间不限时（会话层限制一段话的最长时间）
    let mut deadline = Some(Instant::now() + BEGIN_TIMEOUT);
    loop {
        let wait = async {
            match deadline {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            chunk = audio.recv(), if started.is_some() && !finished => {
                finished = chunk.is_none();
                pending.extend(chunk.unwrap_or_default());
                let ready = if finished {
                    let tail = pending.len() % PACKET_SAMPLES;
                    if (1..MIN_PACKET_SAMPLES).contains(&tail) {
                        pending.resize(pending.len() - tail + MIN_PACKET_SAMPLES, 0);
                    }
                    pending.len()
                } else {
                    pending.len() / PACKET_SAMPLES * PACKET_SAMPLES
                };
                let samples: Vec<i16> = pending.drain(..ready).collect();
                for packet in samples.chunks(PACKET_SAMPLES) {
                    let bytes = packet.iter().flat_map(|sample| sample.to_le_bytes()).collect();
                    send_binary(&mut write, bytes, LABEL).await?;
                }
                sent_samples += samples.len();
                if finished {
                    tokio::time::timeout(SEND_TIMEOUT, write.send(WsMessage::text(r#"{"type":"Terminate"}"#)))
                        .await
                        .map_err(|_| ProviderError::with_category(DiagCategory::Network, format!("{LABEL}发送数据超时")))?
                        .map_err(|error| network_drop(LABEL, &error))?;
                    // 服务端按约 1.25 倍实时速度消化音频，整段一次送完时要把没消化完的时长算进去
                    let duration = Duration::from_millis(sent_samples as u64 * 1_000 / u64::from(ASR_SAMPLE_RATE));
                    let backlog = duration.saturating_sub(started.map_or(Duration::ZERO, |at| at.elapsed()));
                    deadline = Some(Instant::now() + FINAL_TIMEOUT + backlog);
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
                    ServerMessage::Begin {} => {
                        started = Some(Instant::now());
                        deadline = None;
                    }
                    ServerMessage::Turn { turn_order, transcript } => {
                        match turns.last_mut().filter(|(order, _)| *order == turn_order) {
                            Some((_, text)) => *text = transcript,
                            None => turns.push((turn_order, transcript)),
                        }
                        let current = full_text(&turns);
                        // 空片段不覆盖已显示的文字
                        if let Some(interim) = &interim && !current.is_empty() {
                            interim.send_if_modified(|shown| {
                                let changed = *shown != current;
                                *shown = current;
                                changed
                            });
                        }
                    }
                    ServerMessage::Termination {} if finished => return Ok(full_text(&turns)),
                    ServerMessage::Termination {} => return Err(closed_by_server(None)),
                    ServerMessage::Error { error } => return Err(server_error(&error)),
                    ServerMessage::Other => {}
                }
            }
            () = wait => {
                return Err(ProviderError::with_category(DiagCategory::Network, format!("{LABEL}等待结果超时")));
            }
        }
    }
}

fn full_text(turns: &[(u64, String)]) -> String {
    turns
        .iter()
        .fold(String::new(), |text, (_, piece)| join(&text, piece))
}

impl StreamingAsr for AssemblyAiAsr {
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

impl Asr for AssemblyAiAsr {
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
            // 连接、等 `Begin`、发送、等结果各自限时，加起来就是整段的上限
            recognize(self.config.clone(), audio_rx, None).await
        })
    }
}

#[cfg(test)]
#[path = "assemblyai_tests.rs"]
mod tests;
