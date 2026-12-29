//! Fish Audio 语音合成（2026-12-23）。按官方文档 `POST /v1/tts` 实现：
//!
//! - 模型名放在请求头 `model`；**未知模型名不报错，而是按付费的 `s3-pro` 扣费**，所以构造时就按官方枚举拦下；
//! - 要 24 kHz 单声道 PCM，边收边交给播放；不自动重试、不跟随跳转。

use moss_ai_protocol::url::validate_fish_audio_model;
use serde_json::json;
use tokio::sync::mpsc::UnboundedSender;

use crate::openai::no_retry_client_for_url;
use crate::pcm_stream::{TOTAL_TIMEOUT, collect_pcm_with_status, stream_pcm16_with_status};
use crate::{BoxFuture, DiagCategory, Pcm, ProviderError, Tts};

const LABEL: &str = "Fish Audio 合成";
const SAMPLE_RATE: u32 = 24_000;

/// Fish Audio `POST /v1/tts` 的 `latency` 档位（仅对收费模型 `s3-pro` 有效；`s3-pro-free` 官方忽略 `low` 按 `balanced` 运行，MOSS 不发送该字段）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FishLatency {
    #[default]
    Balanced,
    Low,
}

impl FishLatency {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Balanced => "balanced",
            Self::Low => "low",
        }
    }
}

pub struct FishTts {
    client: reqwest::Client,
    url: String,
    api_key: String,
    model: String,
    voice: Option<String>,
    speed: f32,
    latency: Option<FishLatency>,
}

impl std::fmt::Debug for FishTts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FishTts")
            .field("url", &self.url)
            .field("model", &self.model)
            .field("voice", &self.voice)
            .field("latency", &self.latency)
            .finish_non_exhaustive()
    }
}

impl FishTts {
    /// `url` 为完整的 `/v1/tts` 地址；`voice` 是 Fish 音色 ID，留空用模型默认音色。
    /// 收费模型 `s3-pro` 默认走低延迟档位（`latency: "low"`），`s3-pro-free` 恒不传 `latency`。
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
        let latency = (model == "s3-pro").then_some(FishLatency::Low);
        Ok(Self {
            client: no_retry_client_for_url(url)?,
            url: url.trim().to_owned(),
            api_key: api_key.to_owned(),
            model: model.to_owned(),
            voice: (!voice.is_empty()).then(|| voice.to_owned()),
            // 官方范围 0.5–2.0
            speed: speed.clamp(0.5, 2.0),
            latency,
        })
    }

    /// 显式设置延迟档位：仅对 `s3-pro` 生效，`s3-pro-free` 强制忽略（绝不发送 `latency`）。
    pub fn with_latency(mut self, latency: FishLatency) -> Self {
        self.latency = (self.model == "s3-pro").then_some(latency);
        self
    }

    async fn speak(
        &self,
        text: &str,
        chunks: &UnboundedSender<Pcm>,
    ) -> Result<Option<u16>, ProviderError> {
        let mut body = json!({
            "text": text,
            "format": "pcm",
            "sample_rate": SAMPLE_RATE,
            "prosody": {"speed": self.speed},
        });
        if let Some(voice) = &self.voice {
            body["reference_id"] = json!(voice);
        }
        if let Some(latency) = self.latency {
            body["latency"] = json!(latency.as_str());
        }
        let request = self
            .client
            .post(&self.url)
            .bearer_auth(&self.api_key)
            .header("model", &self.model)
            .timeout(TOTAL_TIMEOUT)
            .json(&body)
            .send();
        stream_pcm16_with_status(LABEL, SAMPLE_RATE, request, chunks).await
    }

    /// 槽位真测：合成并返回上游真实 HTTP 状态码。
    pub async fn synthesize_with_status(
        &self,
        text: &str,
    ) -> Result<(Option<u16>, Pcm), ProviderError> {
        collect_pcm_with_status(
            SAMPLE_RATE,
            move |tx| async move { self.speak(text, &tx).await },
        )
        .await
    }
}

impl Tts for FishTts {
    fn voice_identity(&self) -> Option<String> {
        let voice = self.voice.as_deref().unwrap_or_default();
        let model_key = match self.latency {
            Some(latency) => format!("{}:{}", self.model, latency.as_str()),
            None => self.model.clone(),
        };
        crate::cloud_voice_identity(&self.url, &model_key, voice, self.speed)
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

    fn model_name(&self) -> Option<String> {
        Some(self.model.clone())
    }
}

#[cfg(test)]
#[path = "fish_tests.rs"]
mod tests;
