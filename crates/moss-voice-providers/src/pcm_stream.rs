//! 云端合成返回的裸 PCM16 流（Fish Audio 与 ElevenLabs 共用）：边收边交给播放，处理超时、过大与非声音响应。

use std::future::Future;
use std::time::Duration;

use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::time::Instant;

use crate::openai::{MAX_AUDIO_BYTES, check_status, describe_send_error};
use crate::{DiagCategory, Pcm, ProviderError};

/// 两次收到数据之间的最长间隔（含等首块声音）
const IDLE_TIMEOUT: Duration = Duration::from_secs(20);
/// 一句话合成的总上限
pub(crate) const TOTAL_TIMEOUT: Duration = Duration::from_secs(60);

/// 发出 `request` 并把 16 位小端单声道 PCM 逐块送给 `chunks`；返回上游真实 HTTP 状态码。
pub(crate) async fn stream_pcm16_with_status(
    label: &str,
    sample_rate: u32,
    request: impl Future<Output = reqwest::Result<reqwest::Response>>,
    chunks: &UnboundedSender<Pcm>,
) -> Result<Option<u16>, ProviderError> {
    let timed_out =
        || ProviderError::with_category(DiagCategory::Network, format!("{label}等待声音超时"));
    let mut deadline = Instant::now() + IDLE_TIMEOUT;
    let response = tokio::select! {
        biased;
        () = chunks.closed() => return Ok(None),
        response = tokio::time::timeout_at(deadline, request) => response,
    }
    .map_err(|_| timed_out())?
    .map_err(|error| describe_send_error(label, &error))?;
    let mut response = check_status(label, response).await?;
    let http_status = response.status().as_u16();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if !content_type.starts_with("audio/") {
        return Err(ProviderError::with_category(
            DiagCategory::Model,
            format!("{label}返回的不是声音"),
        ));
    }
    let mut received = 0usize;
    // 网络分块可能把一个 16 位样本切成两半，剩下的单字节留给下一块
    let mut carry: Vec<u8> = Vec::new();
    loop {
        let chunk = tokio::select! {
            biased;
            () = chunks.closed() => return Ok(Some(http_status)),
            chunk = tokio::time::timeout_at(deadline, response.chunk()) => chunk,
        }
        .map_err(|_| timed_out())?
        .map_err(|error| describe_send_error(label, &error))?;
        let Some(chunk) = chunk else { break };
        deadline = Instant::now() + IDLE_TIMEOUT;
        received += chunk.len();
        if received > MAX_AUDIO_BYTES {
            return Err(ProviderError::with_category(
                DiagCategory::Audio,
                format!("{label}返回的声音过大"),
            ));
        }
        carry.extend_from_slice(&chunk);
        let whole = carry.len() / 2 * 2;
        let samples: Vec<i16> = carry[..whole]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes(*pair))
            .collect();
        carry.drain(..whole);
        if !samples.is_empty() {
            let _ = chunks.send(Pcm {
                samples,
                sample_rate,
            });
        }
    }
    if received < 2 {
        return Err(ProviderError::with_category(
            DiagCategory::Audio,
            format!("{label}没有返回声音"),
        ));
    }
    Ok(Some(http_status))
}

/// 跑完一次流式合成并拼成整段声音，同时保留真实 HTTP 状态码。
pub(crate) async fn collect_pcm_with_status<Fut>(
    sample_rate: u32,
    speak: impl FnOnce(UnboundedSender<Pcm>) -> Fut,
) -> Result<(Option<u16>, Pcm), ProviderError>
where
    Fut: Future<Output = Result<Option<u16>, ProviderError>>,
{
    let (tx, mut rx) = unbounded_channel::<Pcm>();
    let status = speak(tx).await?;
    let mut samples = Vec::new();
    while let Some(chunk) = rx.recv().await {
        samples.extend_from_slice(&chunk.samples);
    }
    Ok((
        status,
        Pcm {
            samples,
            sample_rate,
        },
    ))
}
