//! Fish Audio 语音合成（2026-12-23）。按官方文档 `POST /v1/tts` 实现：
//!
//! - 模型名放在请求头 `model`；**未知模型名不报错，而是按付费的 `s3-pro` 扣费**，所以构造时就按官方枚举拦下；
//! - 要 24 kHz 单声道 PCM，边收边交给播放；不自动重试、不跟随跳转。

use std::time::Duration;

use moss_ai_protocol::url::validate_fish_audio_model;
use serde_json::json;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::time::Instant;

use crate::openai::{MAX_AUDIO_BYTES, check_status, describe_send_error, no_retry_client_for_url};
use crate::{BoxFuture, DiagCategory, Pcm, ProviderError, Tts};

const LABEL: &str = "Fish Audio 合成";
const SAMPLE_RATE: u32 = 24_000;
/// 两次收到数据之间的最长间隔（含等首块声音）
const IDLE_TIMEOUT: Duration = Duration::from_secs(20);
/// 一句话合成的总上限
const TOTAL_TIMEOUT: Duration = Duration::from_secs(60);

pub struct FishTts {
    client: reqwest::Client,
    url: String,
    api_key: String,
    model: String,
    voice: Option<String>,
    speed: f32,
}

impl std::fmt::Debug for FishTts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FishTts")
            .field("url", &self.url)
            .field("model", &self.model)
            .field("voice", &self.voice)
            .finish_non_exhaustive()
    }
}

impl FishTts {
    /// `url` 为完整的 `/v1/tts` 地址；`voice` 是 Fish 音色 ID，留空用模型默认音色。
    pub fn new(
        url: &str,
        api_key: &str,
        model: &str,
        voice: &str,
        speed: f32,
    ) -> Result<Self, ProviderError> {
        let api_key = api_key.trim();
        if api_key.is_empty() {
            return Err(ProviderError::with_category(
                DiagCategory::Auth,
                "Fish Audio 需要填写密钥（API Key）",
            ));
        }
        let model = model.trim();
        validate_fish_audio_model(model)
            .map_err(|message| ProviderError::with_category(DiagCategory::Config, message))?;
        let voice = voice.trim();
        Ok(Self {
            client: no_retry_client_for_url(url)?,
            url: url.trim().to_owned(),
            api_key: api_key.to_owned(),
            model: model.to_owned(),
            voice: (!voice.is_empty()).then(|| voice.to_owned()),
            // 官方范围 0.5–2.0
            speed: speed.clamp(0.5, 2.0),
        })
    }

    async fn speak(&self, text: &str, chunks: &UnboundedSender<Pcm>) -> Result<(), ProviderError> {
        let mut body = json!({
            "text": text,
            "format": "pcm",
            "sample_rate": SAMPLE_RATE,
            "prosody": {"speed": self.speed},
        });
        if let Some(voice) = &self.voice {
            body["reference_id"] = json!(voice);
        }
        let request = self
            .client
            .post(&self.url)
            .bearer_auth(&self.api_key)
            .header("model", &self.model)
            .timeout(TOTAL_TIMEOUT)
            .json(&body)
            .send();
        let timed_out =
            || ProviderError::with_category(DiagCategory::Network, format!("{LABEL}等待声音超时"));
        let mut deadline = Instant::now() + IDLE_TIMEOUT;
        let response = tokio::select! {
            biased;
            () = chunks.closed() => return Ok(()),
            response = tokio::time::timeout_at(deadline, request) => response,
        }
        .map_err(|_| timed_out())?
        .map_err(|error| describe_send_error(LABEL, &error))?;
        let mut response = check_status(LABEL, response).await?;
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        if !content_type.starts_with("audio/") {
            return Err(ProviderError::with_category(
                DiagCategory::Model,
                format!("{LABEL}返回的不是声音"),
            ));
        }
        let mut received = 0usize;
        // 网络分块可能把一个 16 位样本切成两半，剩下的单字节留给下一块
        let mut carry: Vec<u8> = Vec::new();
        loop {
            let chunk = tokio::select! {
                biased;
                () = chunks.closed() => return Ok(()),
                chunk = tokio::time::timeout_at(deadline, response.chunk()) => chunk,
            }
            .map_err(|_| timed_out())?
            .map_err(|error| describe_send_error(LABEL, &error))?;
            let Some(chunk) = chunk else { break };
            deadline = Instant::now() + IDLE_TIMEOUT;
            received += chunk.len();
            if received > MAX_AUDIO_BYTES {
                return Err(ProviderError::with_category(
                    DiagCategory::Audio,
                    format!("{LABEL}返回的声音过大"),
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
                    sample_rate: SAMPLE_RATE,
                });
            }
        }
        if received < 2 {
            return Err(ProviderError::with_category(
                DiagCategory::Audio,
                format!("{LABEL}没有返回声音"),
            ));
        }
        Ok(())
    }
}

impl Tts for FishTts {
    fn voice_identity(&self) -> Option<String> {
        let voice = self.voice.as_deref().unwrap_or_default();
        crate::cloud_voice_identity(&self.url, &self.model, voice, self.speed)
    }

    fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
        Box::pin(async move {
            let (tx, mut rx) = unbounded_channel::<Pcm>();
            self.speak(text, &tx).await?;
            drop(tx);
            let mut samples = Vec::new();
            while let Some(part) = rx.recv().await {
                samples.extend_from_slice(&part.samples);
            }
            Ok(Pcm {
                samples,
                sample_rate: SAMPLE_RATE,
            })
        })
    }

    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        chunks: UnboundedSender<Pcm>,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async move { self.speak(text, &chunks).await })
    }

    fn model_name(&self) -> Option<String> {
        Some(self.model.clone())
    }
}

#[cfg(test)]
#[path = "fish_tests.rs"]
mod tests;
