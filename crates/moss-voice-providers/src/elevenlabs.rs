//! ElevenLabs 语音合成（2026-12-23）。按官方文档 `POST /v1/text-to-speech/{voice_id}` 实现：
//!
//! - 鉴权头是 `xi-api-key: <key>`，不带 `Authorization`；
//! - 要 16 kHz 单声道 PCM，边收边交给播放；不自动重试、不跟随跳转；
//! - 音色列表 `GET /v1/voices` 只在用户点刷新时拉取，不产生合成费用。

use std::time::Duration;

use moss_ai_protocol::url::validate_elevenlabs_voice_id;
use reqwest::header::HeaderValue;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::mpsc::UnboundedSender;

use crate::deepgram::auth_header;
use crate::openai::{check_status, describe_send_error, no_retry_client_for_url, read_body};
use crate::pcm_stream::{TOTAL_TIMEOUT, collect_pcm_with_status, stream_pcm16_with_status};
use crate::{BoxFuture, DiagCategory, Pcm, ProviderError, Tts};

const VENDOR: &str = "ElevenLabs";
const LABEL: &str = "ElevenLabs 合成";
const VOICES_LABEL: &str = "ElevenLabs 音色列表";
const AUTH_HEADER: &str = "xi-api-key";
const SAMPLE_RATE: u32 = 16_000;
const VOICES_TIMEOUT: Duration = Duration::from_secs(15);
/// 音色列表带试听地址与标签，几百个音色也在此范围内
const MAX_VOICES_BYTES: usize = 4 * 1024 * 1024;

/// `Debug` 不输出密钥。
pub struct ElevenLabsTts {
    client: reqwest::Client,
    /// 末段是音色 ID，已带输出格式参数
    url: String,
    auth: HeaderValue,
    model: String,
    speed: f32,
}

impl std::fmt::Debug for ElevenLabsTts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ElevenLabsTts")
            .field("url", &self.url)
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

impl ElevenLabsTts {
    /// `url` 为 `/v1/text-to-speech` 地址；`voice` 是音色 ID，会拼在路径末段，所以先按官方格式校验。
    pub fn new(
        url: &str,
        api_key: &str,
        model: &str,
        voice: &str,
        speed: f32,
    ) -> Result<Self, ProviderError> {
        let voice = validate_elevenlabs_voice_id(voice)
            .map_err(|message| ProviderError::with_category(DiagCategory::Config, message))?;
        let mut url = reqwest::Url::parse(&format!("{}/{voice}", url.trim())).map_err(|_| {
            ProviderError::with_category(DiagCategory::Config, format!("{LABEL}地址无效"))
        })?;
        url.query_pairs_mut()
            .append_pair("output_format", "pcm_16000");
        Ok(Self {
            client: no_retry_client_for_url(url.as_str())?,
            url: url.into(),
            auth: auth_header(VENDOR, "", api_key)?,
            model: model.trim().to_owned(),
            // 官方范围 0.7–1.2
            speed: speed.clamp(0.7, 1.2),
        })
    }

    async fn speak(
        &self,
        text: &str,
        chunks: &UnboundedSender<Pcm>,
    ) -> Result<Option<u16>, ProviderError> {
        let mut body = json!({"text": text, "model_id": self.model});
        // 语速正常时不带设置，用这个音色自己保存的参数
        if self.speed != 1.0 {
            body["voice_settings"] = json!({"speed": self.speed});
        }
        let request = self
            .client
            .post(&self.url)
            .header(AUTH_HEADER, self.auth.clone())
            .timeout(TOTAL_TIMEOUT)
            .json(&body)
            .send();
        stream_pcm16_with_status(LABEL, SAMPLE_RATE, request, chunks)
            .await
            .map_err(explain_library_voice)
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

impl Tts for ElevenLabsTts {
    fn voice_identity(&self) -> Option<String> {
        // 音色 ID 已在地址里
        crate::cloud_voice_identity(&self.url, &self.model, "", self.speed)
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

/// 免费账号调音色库里的音色时，官方也返回 402；这不是余额不足，要说清楚该换音色。
fn explain_library_voice(mut error: ProviderError) -> ProviderError {
    let blocked = error
        .detail
        .as_deref()
        .is_some_and(|detail| detail.contains("cannot use library voices"));
    if blocked {
        error.category = DiagCategory::Config;
        error.message = format!("{LABEL}返回 HTTP 402，免费账号用不了这个音色");
        error.hint = Some("点「刷新音色」另选一个账号自带的音色，或升级 ElevenLabs 套餐".into());
    }
    error
}

/// 账号里可用的一个音色。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElevenLabsVoice {
    pub voice_id: String,
    pub name: String,
}

#[derive(Deserialize)]
struct VoicesReply {
    voices: Vec<ElevenLabsVoice>,
}

/// 拉取账号里的音色（免费接口，不合成）；`url` 为完整的 `/v1/voices` 地址。
pub async fn list_voices(url: &str, api_key: &str) -> Result<Vec<ElevenLabsVoice>, ProviderError> {
    let response = no_retry_client_for_url(url)?
        .get(url)
        .header(AUTH_HEADER, auth_header(VENDOR, "", api_key)?)
        .timeout(VOICES_TIMEOUT)
        .send()
        .await
        .map_err(|error| describe_send_error(VOICES_LABEL, &error))?;
    let response = check_status(VOICES_LABEL, response).await?;
    let body = read_body(VOICES_LABEL, response, MAX_VOICES_BYTES).await?;
    let reply: VoicesReply = serde_json::from_slice(&body).map_err(|_| {
        ProviderError::with_category(
            DiagCategory::Model,
            format!("{VOICES_LABEL}返回了看不懂的数据"),
        )
    })?;
    Ok(reply.voices)
}

#[cfg(test)]
#[path = "elevenlabs_tests.rs"]
mod tests;
