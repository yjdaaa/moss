//! 语音四槽真测。`laser-api` 只调用这个实现，激光域不依赖语音域。

use std::pin::Pin;
use std::time::Instant;

use laser_runtime::provider_registry::{
    SlotProbeErrorCategory, SlotProbeStages, VoiceSlotProbeError, VoiceSlotProbeRequest,
    VoiceSlotProbeResult, VoiceSlotProbeRunner,
};
use moss_ai_protocol::error::UpstreamErrorKind;
use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily, SlotExtras};
use moss_voice::models::LlmSlotProbeErrorKind;
use moss_voice_providers::assemblyai::AssemblyAiAsr;
use moss_voice_providers::dashscope::DashscopeTts;
use moss_voice_providers::deepgram::{DeepgramAsr, DeepgramTts};
use moss_voice_providers::doubao::{DoubaoAsr, DoubaoTts};
use moss_voice_providers::edge::EdgeTts;
use moss_voice_providers::elevenlabs::ElevenLabsTts;
use moss_voice_providers::fish::FishTts;
use moss_voice_providers::gpt_sovits::GptSovitsTts;
use moss_voice_providers::openai::{OpenAiAsr, OpenAiTts};
use moss_voice_providers::vision::{OpenAiVision, VisionFailure};
use moss_voice_providers::{Asr, Pcm, ProviderError, Tts};

use super::registry_bridge::default_registry_tts_voice;

const SLOW_CLOUD_LLM_MS: u64 = 8_000;
const SLOW_CLOUD_LLM_WARNING: &str = "响应超过 8 秒，云端语音对话默认只等 8 秒首字";
const VISION_REASONING_WARNING: &str = "通了，但思考占满输出（日常建议换轻量非思考模型）";
const MAX_AUDIO_DATA_URL_BYTES: usize = 2 * 1024 * 1024;

pub struct HostVoiceSlotProbe;

impl VoiceSlotProbeRunner for HostVoiceSlotProbe {
    fn run(
        &self,
        request: VoiceSlotProbeRequest,
    ) -> Pin<
        Box<
            dyn std::future::Future<Output = Result<VoiceSlotProbeResult, VoiceSlotProbeError>>
                + Send,
        >,
    > {
        Box::pin(run_slot_probe(request))
    }
}

async fn run_slot_probe(
    request: VoiceSlotProbeRequest,
) -> Result<VoiceSlotProbeResult, VoiceSlotProbeError> {
    match request.slot {
        ModelSlotKind::VoiceLlm => probe_llm(request).await,
        ModelSlotKind::VoiceVision => probe_vision(request).await,
        ModelSlotKind::VoiceAsr => probe_asr(request).await,
        ModelSlotKind::VoiceTts => probe_tts(request).await,
        _ => Err(VoiceSlotProbeError::failed("语音测试不接受这个槽位")),
    }
}

async fn probe_llm(
    request: VoiceSlotProbeRequest,
) -> Result<VoiceSlotProbeResult, VoiceSlotProbeError> {
    let api_key = request.api_key.clone().unwrap_or_default();
    let url = request.effective_url.clone();
    let model = request.model_id.clone();
    let timeout = request.timeout;
    let connect_timeout = request.connect_timeout;
    let is_loopback = request.is_loopback;
    let key_for_task = api_key.clone();
    let cancel = request.cancel.clone();
    let joined = tokio::task::spawn_blocking(move || {
        moss_voice::models::probe_llm_slot_structured_cancellable(
            &url,
            &key_for_task,
            &model,
            timeout,
            connect_timeout,
            cancel.as_deref(),
        )
    })
    .await
    .map_err(|_| {
        VoiceSlotProbeError::failed("语音对话测试任务异常结束")
            .with_category(SlotProbeErrorCategory::Application)
    })?;
    match joined {
        Ok(outcome) => {
            let slow = (!is_loopback && outcome.elapsed_ms > SLOW_CLOUD_LLM_MS)
                .then(|| SLOW_CLOUD_LLM_WARNING.to_owned());
            let warning = match (outcome.warning, slow) {
                (Some(left), Some(right)) => Some(format!("{left}；{right}")),
                (Some(left), None) => Some(left),
                (None, Some(right)) => Some(right),
                (None, None) => None,
            };
            Ok(VoiceSlotProbeResult {
                http_status: outcome.http_status,
                elapsed_ms: outcome.elapsed_ms,
                message: scrub(&outcome.message, &api_key),
                warning: warning.map(|text| scrub(&text, &api_key)),
                audio_data_url: None,
                stages: Some(SlotProbeStages {
                    headers_ms: outcome.headers_ms,
                    first_reasoning_ms: outcome.first_reasoning_ms,
                    tool_call_ms: outcome.tool_call_ms,
                }),
            })
        }
        Err(err) => {
            if err.kind == LlmSlotProbeErrorKind::Cancelled {
                return Err(VoiceSlotProbeError {
                    cancelled: true,
                    ..VoiceSlotProbeError::failed("测试已取消")
                });
            }
            let category = match err.kind {
                LlmSlotProbeErrorKind::HttpStatus => err
                    .http_status
                    .map(SlotProbeErrorCategory::from_http_status)
                    .unwrap_or(SlotProbeErrorCategory::Unknown),
                LlmSlotProbeErrorKind::Timeout => SlotProbeErrorCategory::Timeout,
                LlmSlotProbeErrorKind::Connectivity => SlotProbeErrorCategory::Connectivity,
                LlmSlotProbeErrorKind::Application => SlotProbeErrorCategory::Application,
                LlmSlotProbeErrorKind::Setting => SlotProbeErrorCategory::Setting,
                LlmSlotProbeErrorKind::Cancelled | LlmSlotProbeErrorKind::Unknown => {
                    SlotProbeErrorCategory::Unknown
                }
            };
            Err(failed_with_status_and_category(
                err.http_status,
                category,
                scrub(&err.message, &api_key),
            ))
        }
    }
}

async fn probe_vision(
    request: VoiceSlotProbeRequest,
) -> Result<VoiceSlotProbeResult, VoiceSlotProbeError> {
    let started = Instant::now();
    if !matches!(
        request.protocol,
        ProviderProtocolFamily::OpenRouter
            | ProviderProtocolFamily::DashScope
            | ProviderProtocolFamily::OpenAiCompat
            | ProviderProtocolFamily::LocalGateway
    ) {
        return Err(VoiceSlotProbeError::failed("这个协议不能做识图测试")
            .with_category(SlotProbeErrorCategory::Setting));
    }
    let vision = OpenAiVision::for_slot_probe(
        &request.effective_url,
        &request.model_id,
        request.api_key.as_deref(),
        request.timeout,
        request.connect_timeout,
    )
    .map_err(|failure| {
        failed_with_status_and_category(
            None,
            vision_failure_category(failure, None),
            vision_failure_text(failure, None),
        )
    })?;
    let png = moss_voice_providers::vision::slot_probe_png();
    let probed = match tokio::time::timeout(
        request.timeout,
        vision.probe_once("什么颜色？", "image/png", &png),
    )
    .await
    {
        Ok(Ok(hit)) => hit,
        Ok(Err(err)) => {
            return Err(failed_with_status_and_category(
                err.http_status,
                vision_failure_category(err.failure, err.http_status),
                vision_failure_text(err.failure, err.http_status),
            ));
        }
        Err(_) => {
            return Err(VoiceSlotProbeError::failed("请求超时")
                .with_category(SlotProbeErrorCategory::Timeout));
        }
    };
    if !probed.reasoning_only && probed.text.trim().is_empty() {
        return Err(VoiceSlotProbeError::failed("识图测试没有返回描述")
            .with_category(SlotProbeErrorCategory::Application));
    }
    Ok(VoiceSlotProbeResult {
        http_status: Some(probed.http_status),
        elapsed_ms: elapsed_ms(started),
        message: "模型可用".into(),
        warning: probed
            .reasoning_only
            .then(|| VISION_REASONING_WARNING.to_owned()),
        audio_data_url: None,
        stages: None,
    })
}

async fn probe_asr(
    request: VoiceSlotProbeRequest,
) -> Result<VoiceSlotProbeResult, VoiceSlotProbeError> {
    let started = Instant::now();
    let api_key = request.api_key.clone().unwrap_or_default();
    let wav = moss_voice::models::test_wav();
    let pcm =
        moss_voice_providers::wav::decode_wav(&wav).map_err(|err| from_provider(err, &api_key))?;
    if pcm.samples.is_empty() {
        return Err(VoiceSlotProbeError::failed("识别测试音频无效"));
    }
    let http_status = match request.protocol {
        ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::LocalGateway => {
            let asr = OpenAiAsr::for_slot_probe(
                &request.effective_url,
                &api_key,
                &request.model_id,
                request.timeout,
            )
            .map_err(|err| from_provider(err, &api_key))?;
            let (status, _) = within(
                request.timeout,
                &api_key,
                asr.transcribe_with_status(&pcm.samples, pcm.sample_rate),
            )
            .await?;
            Some(status)
        }
        // 豆包走单次 WebSocket，没有 HTTP 状态码也没有 reqwest 自动重试。
        ProviderProtocolFamily::DoubaoWs => {
            let asr = DoubaoAsr::new(&request.effective_url, &api_key, &request.model_id)
                .map_err(|err| from_provider(err, &api_key))?;
            within(
                request.timeout,
                &api_key,
                asr.transcribe(&pcm.samples, pcm.sample_rate),
            )
            .await?;
            None
        }
        // Deepgram 走单次 WebSocket，没有 HTTP 状态码也没有 reqwest 自动重试。
        ProviderProtocolFamily::Deepgram => {
            let asr = DeepgramAsr::new(&request.effective_url, &api_key, &request.model_id, &[])
                .map_err(|err| from_provider(err, &api_key))?;
            within(
                request.timeout,
                &api_key,
                asr.transcribe(&pcm.samples, pcm.sample_rate),
            )
            .await?;
            None
        }
        // AssemblyAI 走单次 WebSocket，没有 HTTP 状态码也没有 reqwest 自动重试。
        ProviderProtocolFamily::AssemblyAi => {
            let asr = AssemblyAiAsr::new(&request.effective_url, &api_key, &request.model_id, &[])
                .map_err(|err| from_provider(err, &api_key))?;
            within(
                request.timeout,
                &api_key,
                asr.transcribe(&pcm.samples, pcm.sample_rate),
            )
            .await?;
            None
        }
        _ => return Err(VoiceSlotProbeError::failed("这个协议不能做语音识别测试")),
    };
    Ok(VoiceSlotProbeResult {
        http_status,
        elapsed_ms: elapsed_ms(started),
        message: "模型可用".into(),
        warning: None,
        audio_data_url: None,
        stages: None,
    })
}

async fn probe_tts(
    request: VoiceSlotProbeRequest,
) -> Result<VoiceSlotProbeResult, VoiceSlotProbeError> {
    let started = Instant::now();
    let api_key = request.api_key.clone().unwrap_or_default();
    let voice = probe_voice(request.protocol, &request.extras);
    let speed = request.extras.speed.unwrap_or(1.0).clamp(0.5, 2.0);
    let (http_status, pcm) = match request.protocol {
        ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::LocalGateway => {
            let tts = OpenAiTts::for_slot_probe(
                &request.effective_url,
                &api_key,
                &request.model_id,
                &voice,
                speed,
                request.timeout,
            )
            .map_err(|err| from_provider(err, &api_key))?;
            let (status, pcm) = within(
                request.timeout,
                &api_key,
                tts.synthesize_with_status("你好"),
            )
            .await?;
            (Some(status), pcm)
        }
        ProviderProtocolFamily::DashScope => {
            let tts = DashscopeTts::for_slot_probe(
                &request.effective_url,
                &api_key,
                &request.model_id,
                &voice,
                speed,
                request.timeout,
            )
            .map_err(|err| from_provider(err, &api_key))?;
            within(
                request.timeout,
                &api_key,
                tts.synthesize_with_status("你好"),
            )
            .await?
        }
        // 豆包走单次 WebSocket，认证头互斥，禁用连接复用重发，无 HTTP 状态码。
        ProviderProtocolFamily::DoubaoWs => {
            if voice.is_empty() {
                return Err(VoiceSlotProbeError::failed("豆包合成需要填写音色"));
            }
            let tts = DoubaoTts::new(
                &request.effective_url,
                &api_key,
                &request.model_id,
                &voice,
                speed,
            )
            .map_err(|err| from_provider(err, &api_key))?
            .without_connection_reuse();
            let pcm = within(request.timeout, &api_key, tts.synthesize("你好")).await?;
            (None, pcm)
        }
        // Edge 免密，单次 WebSocket，无 HTTP 状态码。
        ProviderProtocolFamily::EdgeTts => {
            let voice = if voice.is_empty() {
                default_registry_tts_voice(ProviderProtocolFamily::EdgeTts).to_owned()
            } else {
                voice
            };
            let tts = EdgeTts::new(&request.effective_url, &voice, speed)
                .map_err(|err| from_provider(err, &api_key))?;
            let pcm = within(request.timeout, &api_key, tts.synthesize("你好")).await?;
            (None, pcm)
        }
        ProviderProtocolFamily::GptSovits => {
            let prompt = request.extras.prompt_text.clone().unwrap_or_default();
            let tts = GptSovitsTts::for_slot_probe(
                &request.effective_url,
                &api_key,
                &request.model_id,
                &voice,
                &prompt,
                speed,
                request.timeout,
            )
            .map_err(|err| from_provider(err, &api_key))?;
            within(
                request.timeout,
                &api_key,
                tts.synthesize_with_status("你好"),
            )
            .await?
        }
        ProviderProtocolFamily::FishAudio => {
            let tts = FishTts::new(
                &request.effective_url,
                &api_key,
                &request.model_id,
                &voice,
                speed,
            )
            .map_err(|err| from_provider(err, &api_key))?;
            within(
                request.timeout,
                &api_key,
                tts.synthesize_with_status("你好"),
            )
            .await?
        }
        ProviderProtocolFamily::ElevenLabs => {
            let tts = ElevenLabsTts::new(
                &request.effective_url,
                &api_key,
                &request.model_id,
                &voice,
                speed,
            )
            .map_err(|err| from_provider(err, &api_key))?;
            within(
                request.timeout,
                &api_key,
                tts.synthesize_with_status("你好"),
            )
            .await?
        }
        // Aura 只有英文音色，试听也用英文。
        ProviderProtocolFamily::Deepgram => {
            let tts = DeepgramTts::new(&request.effective_url, &api_key, &request.model_id, speed)
                .map_err(|err| from_provider(err, &api_key))?;
            let (status, pcm) = within(
                request.timeout,
                &api_key,
                tts.synthesize_with_status("Hello"),
            )
            .await?;
            (Some(status), pcm)
        }
        _ => return Err(VoiceSlotProbeError::failed("这个协议不能做朗读测试")),
    };
    let audio_data_url = wav_data_url(&pcm)?;
    Ok(VoiceSlotProbeResult {
        http_status,
        elapsed_ms: elapsed_ms(started),
        message: "模型可用".into(),
        warning: None,
        audio_data_url: Some(audio_data_url),
        stages: None,
    })
}

fn probe_voice(protocol: ProviderProtocolFamily, extras: &SlotExtras) -> String {
    extras
        .voice
        .as_deref()
        .map(str::trim)
        .filter(|voice| !voice.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| default_registry_tts_voice(protocol).to_owned())
}

fn wav_data_url(pcm: &Pcm) -> Result<String, VoiceSlotProbeError> {
    if pcm.samples.is_empty() || pcm.sample_rate == 0 {
        return Err(VoiceSlotProbeError::failed("合成没有返回可听的音频"));
    }
    let wav = moss_voice_providers::wav::encode_wav(&pcm.samples, pcm.sample_rate);
    let url = format!(
        "data:audio/wav;base64,{}",
        moss_voice::models::encode_base64(&wav)
    );
    if url.len() > MAX_AUDIO_DATA_URL_BYTES {
        return Err(VoiceSlotProbeError::failed("试听音频超过 2 MiB"));
    }
    Ok(url)
}

async fn within<T>(
    budget: std::time::Duration,
    api_key: &str,
    fut: impl std::future::Future<Output = Result<T, ProviderError>>,
) -> Result<T, VoiceSlotProbeError> {
    match tokio::time::timeout(budget, fut).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) => Err(from_provider(err, api_key)),
        Err(_) => {
            Err(VoiceSlotProbeError::failed("请求超时")
                .with_category(SlotProbeErrorCategory::Timeout))
        }
    }
}

pub(super) fn provider_error_to_category(err: &ProviderError) -> SlotProbeErrorCategory {
    if let Some(upstream) = err.upstream_error.as_ref() {
        if let Some(status) = upstream.raw_status {
            if upstream.kind == UpstreamErrorKind::EmbeddedError {
                return SlotProbeErrorCategory::Application;
            }
            return SlotProbeErrorCategory::from_http_status(status);
        }
        return match upstream.kind {
            UpstreamErrorKind::ConnectFailed => SlotProbeErrorCategory::Connectivity,
            UpstreamErrorKind::FirstTokenTimeout
            | UpstreamErrorKind::DeadlineExceeded
            | UpstreamErrorKind::StreamStalled => SlotProbeErrorCategory::Timeout,
            UpstreamErrorKind::InvalidConfig | UpstreamErrorKind::SsrfBlocked => {
                SlotProbeErrorCategory::Setting
            }
            UpstreamErrorKind::ResponseParseFailed
            | UpstreamErrorKind::OversizeResponse
            | UpstreamErrorKind::EmbeddedError => SlotProbeErrorCategory::Application,
            UpstreamErrorKind::HttpStatus | UpstreamErrorKind::Cancelled => {
                SlotProbeErrorCategory::Unknown
            }
        };
    }
    if err.first_token_timeout || err.transport_timeout {
        return SlotProbeErrorCategory::Timeout;
    }
    match err.category {
        moss_voice_providers::DiagCategory::Auth => SlotProbeErrorCategory::Authentication,
        moss_voice_providers::DiagCategory::Quota => SlotProbeErrorCategory::Quota,
        moss_voice_providers::DiagCategory::Config => SlotProbeErrorCategory::Setting,
        moss_voice_providers::DiagCategory::Network => SlotProbeErrorCategory::Connectivity,
        moss_voice_providers::DiagCategory::Model => SlotProbeErrorCategory::Application,
        moss_voice_providers::DiagCategory::General
        | moss_voice_providers::DiagCategory::Device
        | moss_voice_providers::DiagCategory::Firmware
        | moss_voice_providers::DiagCategory::Audio
        | moss_voice_providers::DiagCategory::Internal => SlotProbeErrorCategory::Unknown,
    }
}

fn from_provider(err: ProviderError, api_key: &str) -> VoiceSlotProbeError {
    let status = err.upstream_error.as_ref().and_then(|item| item.raw_status);
    let category = provider_error_to_category(&err);
    failed_with_status_and_category(status, category, scrub(&err.message, api_key))
}

fn failed_with_status_and_category(
    status: Option<u16>,
    category: SlotProbeErrorCategory,
    message: String,
) -> VoiceSlotProbeError {
    let mut err = VoiceSlotProbeError::failed(message).with_category(category);
    if let Some(status) = status {
        err = err.with_status(status);
    }
    err
}

fn vision_failure_category(
    failure: VisionFailure,
    http_status: Option<u16>,
) -> SlotProbeErrorCategory {
    match failure {
        VisionFailure::Configuration => SlotProbeErrorCategory::Setting,
        VisionFailure::Auth => match http_status {
            Some(403) => SlotProbeErrorCategory::Authorization,
            _ => SlotProbeErrorCategory::Authentication,
        },
        VisionFailure::Timeout => SlotProbeErrorCategory::Timeout,
        VisionFailure::Connect => SlotProbeErrorCategory::Connectivity,
        VisionFailure::UnsupportedImage => SlotProbeErrorCategory::InvalidRequest,
        VisionFailure::Upstream => http_status
            .map(SlotProbeErrorCategory::from_http_status)
            .unwrap_or(SlotProbeErrorCategory::Unknown),
        VisionFailure::Malformed(_) => SlotProbeErrorCategory::Application,
    }
}

fn vision_failure_text(failure: VisionFailure, http_status: Option<u16>) -> String {
    match failure {
        VisionFailure::Configuration => "识图测试配置不正确".into(),
        VisionFailure::Auth => match http_status {
            Some(code) => format!("识图测试鉴权失败（HTTP {code}）"),
            None => "识图测试鉴权失败".into(),
        },
        VisionFailure::Timeout => "请求超时".into(),
        VisionFailure::Connect => "无法连接：建连超时或连不上这个地址".into(),
        VisionFailure::UnsupportedImage => match http_status {
            Some(code) => format!("该模型不接受图片输入（HTTP {code}）"),
            None => "该模型不接受图片输入".into(),
        },
        VisionFailure::Upstream => match http_status {
            Some(402) => "识图测试失败：账号欠费或额度不足（HTTP 402）".into(),
            Some(404) => "识图测试失败：模型名不存在（HTTP 404）".into(),
            Some(429) => "识图测试失败：请求被限流（HTTP 429）".into(),
            Some(code) if (500..600).contains(&code) => {
                format!("识图测试失败：服务端异常（HTTP {code}）")
            }
            Some(code) => format!("识图测试失败（HTTP {code}）"),
            None => "识图测试失败".into(),
        },
        VisionFailure::Malformed(_) => "识图测试返回的内容无法识别".into(),
    }
}

fn scrub(text: &str, api_key: &str) -> String {
    let mut text = laser_runtime::redact::scrub_diagnostic_text(text);
    if !api_key.is_empty() {
        text = text.replace(api_key, "***");
    }
    text
}

fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    use base64::Engine as _;
    use std::io::{Read, Write};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    const KEY: &str = "sk-host-probe-secret";

    fn request(slot: ModelSlotKind, url: &str, model: &str) -> VoiceSlotProbeRequest {
        VoiceSlotProbeRequest {
            slot,
            protocol: ProviderProtocolFamily::OpenAiCompat,
            gateway_preset: None,
            effective_url: url.to_owned(),
            api_key: Some(KEY.to_owned()),
            model_id: model.to_owned(),
            extras: SlotExtras {
                voice: Some("alloy".into()),
                speed: Some(1.0),
                ..SlotExtras::default()
            },
            timeout: Duration::from_secs(5),
            connect_timeout: Duration::from_secs(2),
            is_loopback: true,
            cancel: None,
        }
    }

    fn spawn_http(
        status_line: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> (String, Arc<AtomicUsize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_thread = Arc::clone(&hits);
        let status_line = status_line.to_owned();
        let content_type = content_type.to_owned();
        std::thread::spawn(move || {
            for _ in 0..8 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                hits_thread.fetch_add(1, Ordering::SeqCst);
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let header_end = loop {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break 0;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                if header_end == 0 {
                    continue;
                }
                let head = String::from_utf8_lossy(&buf[..header_end]);
                let len = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                while buf.len() < header_end + len {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let header = format!(
                    "{status_line}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        (format!("http://{addr}"), hits)
    }

    fn run(request: VoiceSlotProbeRequest) -> Result<VoiceSlotProbeResult, VoiceSlotProbeError> {
        crate::block_on(HostVoiceSlotProbe.run(request))
    }

    #[test]
    fn http_slots_cover_chat_vision_asr_and_tts_audio() {
        let sse = b"data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"get_time\",\"arguments\":\"\"}}]}}]}\n\n".to_vec();
        let (base, llm_hits) = spawn_http("HTTP/1.1 200 OK", "text/event-stream", sse);
        let llm = run(request(
            ModelSlotKind::VoiceLlm,
            &format!("{base}/v1/chat/completions"),
            "probe-llm",
        ))
        .expect("llm");
        assert_eq!(llm.message, "模型可用");
        assert!(llm.warning.is_none(), "{llm:?}");
        assert!(llm.audio_data_url.is_none());
        assert_eq!(llm_hits.load(Ordering::SeqCst), 1);

        let vision_body =
            r#"{"choices":[{"message":{"role":"assistant","content":"红色"},"finish_reason":"stop"}]}"#
                .as_bytes()
                .to_vec();
        let (base, vision_hits) = spawn_http("HTTP/1.1 200 OK", "application/json", vision_body);
        let vision = run(request(
            ModelSlotKind::VoiceVision,
            &format!("{base}/v1"),
            "probe-vision",
        ))
        .expect("vision");
        assert_eq!(vision.message, "模型可用");
        assert!(vision.warning.is_none(), "{vision:?}");
        assert_eq!(vision_hits.load(Ordering::SeqCst), 1);

        let (base, asr_hits) = spawn_http(
            "HTTP/1.1 200 OK",
            "application/json",
            r#"{"text":"你好"}"#.as_bytes().to_vec(),
        );
        let asr = run(request(
            ModelSlotKind::VoiceAsr,
            &format!("{base}/v1/audio/transcriptions"),
            "whisper-1",
        ))
        .expect("asr");
        assert_eq!(asr.message, "模型可用");
        assert!(asr.audio_data_url.is_none());
        assert_eq!(asr_hits.load(Ordering::SeqCst), 1);

        let wav = moss_voice_providers::wav::encode_wav(&[1200, -800, 400], 16_000);
        let (base, tts_hits) = spawn_http("HTTP/1.1 200 OK", "audio/wav", wav);
        let tts = run(request(
            ModelSlotKind::VoiceTts,
            &format!("{base}/v1/audio/speech"),
            "tts-1",
        ))
        .expect("tts");
        let audio = tts.audio_data_url.expect("audio");
        assert!(audio.starts_with("data:audio/wav;base64,"));
        assert!(!audio.contains(KEY));
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(audio.trim_start_matches("data:audio/wav;base64,"))
            .expect("b64");
        let pcm = moss_voice_providers::wav::decode_wav(&bytes).expect("wav");
        assert!(!pcm.samples.is_empty());
        assert_eq!(tts_hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn quota_and_auth_failures_keep_upstream_status_and_hide_the_key() {
        let (base, hits) = spawn_http(
            "HTTP/1.1 402 Payment Required",
            "application/json",
            format!(r#"{{"error":{{"message":"balance {KEY}"}}}}"#).into_bytes(),
        );
        let err = run(request(
            ModelSlotKind::VoiceTts,
            &format!("{base}/v1/audio/speech"),
            "tts-1",
        ))
        .expect_err("402");
        assert_eq!(err.http_status, Some(402));
        assert!(!err.cancelled);
        assert!(!err.message.contains(KEY), "{}", err.message);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        let (base, hits) = spawn_http(
            "HTTP/1.1 403 Forbidden",
            "application/json",
            br#"{"error":{"message":"denied"}}"#.to_vec(),
        );
        let err = run(request(
            ModelSlotKind::VoiceAsr,
            &format!("{base}/v1/audio/transcriptions"),
            "whisper-1",
        ))
        .expect_err("403");
        assert_eq!(err.http_status, Some(403));
        assert!(!err.message.contains(KEY), "{}", err.message);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn vision_rejection_text_uses_the_actual_status() {
        assert_eq!(
            vision_failure_text(VisionFailure::UnsupportedImage, Some(200)),
            "该模型不接受图片输入（HTTP 200）"
        );
        assert_eq!(
            vision_failure_text(VisionFailure::UnsupportedImage, None),
            "该模型不接受图片输入"
        );
    }

    #[test]
    fn vision_probe_keeps_image_rejection_and_billing_status() {
        let (base, hits) = spawn_http(
            "HTTP/1.1 400 Bad Request",
            "text/plain",
            b"this model does not support image input".to_vec(),
        );
        let err = run(request(
            ModelSlotKind::VoiceVision,
            &format!("{base}/v1"),
            "text-only",
        ))
        .expect_err("400");
        assert_eq!(err.http_status, Some(400));
        assert_eq!(err.message, "该模型不接受图片输入（HTTP 400）");
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        let (base, hits) = spawn_http(
            "HTTP/1.1 422 Unprocessable Entity",
            "text/plain",
            b"this model does not support image input".to_vec(),
        );
        let err = run(request(
            ModelSlotKind::VoiceVision,
            &format!("{base}/v1"),
            "text-only-422",
        ))
        .expect_err("422");
        assert_eq!(err.http_status, Some(422));
        assert_eq!(err.message, "该模型不接受图片输入（HTTP 422）");
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        let (base, hits) = spawn_http(
            "HTTP/1.1 402 Payment Required",
            "application/json",
            b"{}".to_vec(),
        );
        let err = run(request(
            ModelSlotKind::VoiceVision,
            &format!("{base}/v1"),
            "vision-probe",
        ))
        .expect_err("402");
        assert_eq!(err.http_status, Some(402));
        assert!(err.message.contains("欠费"), "{}", err.message);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        let (base, hits) = spawn_http("HTTP/1.1 404 Not Found", "application/json", b"{}".to_vec());
        let err = run(request(
            ModelSlotKind::VoiceVision,
            &format!("{base}/v1"),
            "missing-model",
        ))
        .expect_err("404");
        assert_eq!(err.http_status, Some(404));
        assert!(err.message.contains("模型名不存在"), "{}", err.message);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn short_placeholder_keys_still_return_tts_audio() {
        let wav = moss_voice_providers::wav::encode_wav(&[1200, -800, 400], 16_000);
        for key in ["123", "A"] {
            let (base, hits) = spawn_http("HTTP/1.1 200 OK", "audio/wav", wav.clone());
            let mut req = request(
                ModelSlotKind::VoiceTts,
                &format!("{base}/v1/audio/speech"),
                "tts-1",
            );
            req.api_key = Some(key.to_owned());
            let hit = run(req).unwrap_or_else(|err| panic!("{key}: {err:?}"));
            let audio = hit.audio_data_url.expect("audio");
            assert!(audio.starts_with("data:audio/wav;base64,"), "{key}");
            assert_eq!(hits.load(Ordering::SeqCst), 1, "{key}");
        }
    }

    #[test]
    fn dashscope_and_gpt_sovits_tts_probes_decode_mock_audio() {
        let audio_b64 = base64::engine::general_purpose::STANDARD.encode([0u8, 0, 0, 0]);
        let body =
            format!(r#"{{"output":{{"audio":{{"data":"{audio_b64}"}},"finish_reason":"stop"}}}}"#);
        let (base, hits) = spawn_http("HTTP/1.1 200 OK", "application/json", body.into_bytes());
        let mut dash = request(ModelSlotKind::VoiceTts, &base, "cosyvoice-v1");
        dash.protocol = ProviderProtocolFamily::DashScope;
        dash.extras.voice = Some("Cherry".into());
        let hit = run(dash).expect("dashscope");
        assert!(
            hit.audio_data_url
                .unwrap()
                .starts_with("data:audio/wav;base64,")
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        let wav = moss_voice_providers::wav::encode_wav(&[300, -300], 24_000);
        let (base, hits) = spawn_http("HTTP/1.1 200 OK", "audio/wav", wav);
        let mut clone = request(ModelSlotKind::VoiceTts, &base, "gpt-sovits");
        clone.protocol = ProviderProtocolFamily::GptSovits;
        clone.extras.voice = Some("/ref/demo.wav".into());
        clone.extras.prompt_text = Some("你好".into());
        let hit = run(clone).expect("gpt-sovits");
        assert!(
            hit.audio_data_url
                .unwrap()
                .starts_with("data:audio/wav;base64,")
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn fish_audio_probe_returns_playable_audio_and_blocks_unknown_model_without_request() {
        let (base, hits) = spawn_http("HTTP/1.1 200 OK", "audio/pcm", vec![1, 0, 2, 0]);
        let mut fish = request(
            ModelSlotKind::VoiceTts,
            &format!("{base}/v1/tts"),
            "s3-pro-free",
        );
        fish.protocol = ProviderProtocolFamily::FishAudio;
        let hit = run(fish).expect("fish");
        assert!(
            hit.audio_data_url
                .unwrap()
                .starts_with("data:audio/wav;base64,")
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        let (base, hits) = spawn_http("HTTP/1.1 200 OK", "audio/pcm", vec![1, 0]);
        let mut fish = request(
            ModelSlotKind::VoiceTts,
            &format!("{base}/v1/tts"),
            "s3-pro-fre",
        );
        fish.protocol = ProviderProtocolFamily::FishAudio;
        assert!(run(fish).expect_err("未知模型").message.contains("扣费"));
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn elevenlabs_and_deepgram_tts_probes_return_playable_audio() {
        let pcm = vec![1, 0, 2, 0];
        let wav = moss_voice_providers::wav::encode_wav(&[1, 2], 16_000);
        for (protocol, path, model, content_type, body) in [
            (
                ProviderProtocolFamily::ElevenLabs,
                "/v1/text-to-speech",
                "eleven_multilingual_v2",
                "audio/pcm",
                pcm,
            ),
            (
                ProviderProtocolFamily::Deepgram,
                "/v1/speak",
                "aura-2-thalia-en",
                "audio/wav",
                wav,
            ),
        ] {
            let (base, hits) = spawn_http("HTTP/1.1 200 OK", content_type, body);
            let mut probe = request(ModelSlotKind::VoiceTts, &format!("{base}{path}"), model);
            probe.protocol = protocol;
            // 没选音色时用内置默认音色
            probe.extras = SlotExtras::default();
            let hit = run(probe).unwrap_or_else(|err| panic!("{protocol:?}: {}", err.message));
            assert!(
                hit.audio_data_url
                    .unwrap()
                    .starts_with("data:audio/wav;base64,")
            );
            assert_eq!(hits.load(Ordering::SeqCst), 1);
        }
        let mut wrong = request(ModelSlotKind::VoiceAsr, "http://127.0.0.1:9", "m");
        wrong.protocol = ProviderProtocolFamily::ElevenLabs;
        assert!(run(wrong).is_err());
        let mut wrong = request(ModelSlotKind::VoiceTts, "http://127.0.0.1:9", "m");
        wrong.protocol = ProviderProtocolFamily::AssemblyAi;
        assert!(run(wrong).is_err());
    }

    #[test]
    fn doubao_and_edge_tts_reject_bad_inputs_before_dialing() {
        let mut doubao = request(
            ModelSlotKind::VoiceTts,
            "http://127.0.0.1:9/tts",
            "seed-tts-2.0",
        );
        doubao.protocol = ProviderProtocolFamily::DoubaoWs;
        doubao.extras.voice = None;
        let err = run(doubao).expect_err("empty voice");
        assert!(
            err.message.contains("豆包合成需要填写音色"),
            "{}",
            err.message
        );

        let mut doubao = request(
            ModelSlotKind::VoiceTts,
            "http://127.0.0.1:9/tts",
            "seed-tts-2.0",
        );
        doubao.protocol = ProviderProtocolFamily::DoubaoWs;
        doubao.extras.voice = Some("zh_female".into());
        let err = run(doubao).expect_err("http url");
        assert!(err.message.contains("wss://"), "{}", err.message);

        let mut edge = request(ModelSlotKind::VoiceTts, "wss://127.0.0.1:9/tts", "edge");
        edge.protocol = ProviderProtocolFamily::EdgeTts;
        edge.extras.voice = Some("bad voice".into());
        let err = run(edge).expect_err("charset");
        assert!(
            err.message.contains("音色名称格式不正确"),
            "{}",
            err.message
        );

        let mut edge = request(ModelSlotKind::VoiceTts, "http://127.0.0.1:9/tts", "edge");
        edge.protocol = ProviderProtocolFamily::EdgeTts;
        edge.extras.voice = Some("zh-CN-XiaoxiaoNeural".into());
        let err = run(edge).expect_err("scheme");
        assert!(err.message.contains("wss://"), "{}", err.message);
    }
}
