use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use laser_runtime::provider_registry::{
    SlotProbeErrorCategory, VoiceSlotProbeError, VoiceSlotProbeRequest,
};
use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily, SlotExtras};
use serde_json::{Value, json};

use super::http_client::loopback_base;
use super::slot_probe::{LoadedSlotProbe, RefreshedSlotSecret, SlotProbeFailure, SlotProbeHit};
use super::slot_probe_trusted::slot_upstream_error;
use super::{MAX_SMALL_PROBE_BYTES, probe_transport_url};
use crate::ApiService;
use crate::http::{failure, http_json};

const VOICE_PROBE_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 试听 data URL 上限。超过则拒绝，不把超大响应塞进 JSON。
const MAX_AUDIO_DATA_URL_BYTES: usize = 2 * 1024 * 1024;

impl ApiService {
    pub(super) fn voice_probe_runner_mounted(&self) -> bool {
        self.voice_slot_probe_runner
            .read()
            .ok()
            .and_then(|guard| guard.as_ref().map(|_| ()))
            .is_some()
    }

    pub(super) async fn run_voice_slot_probe(
        &self,
        slot: ModelSlotKind,
        provider_id: &str,
        model_id: &str,
        loaded: &LoadedSlotProbe,
        extras: SlotExtras,
        timeout_secs: u64,
        cancel_rx: &tokio::sync::watch::Receiver<bool>,
        disconnect_rx: &Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: &std::sync::Arc<AtomicBool>,
    ) -> Result<SlotProbeHit, SlotProbeFailure> {
        let fresh = self
            .refresh_slot_probe_secret(
                provider_id,
                &loaded.official_url,
                loaded.expected_registry_revision,
            )
            .map_err(SlotProbeFailure::Http)?;
        let runner = self
            .voice_slot_probe_runner
            .read()
            .ok()
            .and_then(|guard| guard.clone());
        let Some(runner) = runner else {
            return Err(SlotProbeFailure::Http(voice_probe_unavailable()));
        };
        let budget = Duration::from_secs(timeout_secs);
        let cancel_flag = std::sync::Arc::new(AtomicBool::new(voice_probe_cancelled(
            cancel_rx,
            disconnect_rx,
            shutdown,
        )));
        let request = VoiceSlotProbeRequest {
            slot,
            protocol: loaded.protocol,
            gateway_preset: loaded.gateway_preset,
            effective_url: loaded.official_url.clone(),
            api_key: fresh.api_key.clone(),
            model_id: model_id.to_owned(),
            extras,
            timeout: budget,
            connect_timeout: VOICE_PROBE_CONNECT_TIMEOUT.min(budget),
            is_loopback: loopback_base(&loaded.official_url),
            cancel: Some(std::sync::Arc::clone(&cancel_flag)),
        };
        let result = if slot == ModelSlotKind::VoiceLlm {
            // 桥接异步取消/断连/停机信号到阻塞线程原子标志，确保 400/422 改参重试前即时中止不再发第二次请求；
            // 同时仍等待阻塞线程结束才归还许可，保持原并发语义不变。
            let flag_bg = std::sync::Arc::clone(&cancel_flag);
            let mut cancel_watch = cancel_rx.clone();
            let mut disconnect_watch = disconnect_rx.clone();
            let shutdown_bg = std::sync::Arc::clone(shutdown);
            let watcher = tokio::spawn(async move {
                loop {
                    if *cancel_watch.borrow()
                        || disconnect_watch.as_ref().is_some_and(|rx| *rx.borrow())
                        || shutdown_bg.load(Ordering::Acquire)
                    {
                        flag_bg.store(true, Ordering::Release);
                        break;
                    }
                    tokio::select! {
                        changed = cancel_watch.changed() => {
                            if changed.is_err() || *cancel_watch.borrow() {
                                flag_bg.store(true, Ordering::Release);
                                break;
                            }
                        }
                        changed = async {
                            match disconnect_watch.as_mut() {
                                Some(rx) => rx.changed().await,
                                None => std::future::pending().await,
                            }
                        } => {
                            if changed.is_err() || disconnect_watch.as_ref().is_some_and(|rx| *rx.borrow()) {
                                flag_bg.store(true, Ordering::Release);
                                break;
                            }
                        }
                        _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                    }
                }
            });
            let result = runner.run(request).await;
            watcher.abort();
            if voice_probe_cancelled(cancel_rx, disconnect_rx, shutdown) {
                return Err(SlotProbeFailure::Probe(voice_probe_cancelled_error()));
            }
            result.map_err(voice_probe_error_to_failure)?
        } else {
            let cancel_rx = cancel_rx.clone();
            let disconnect_rx = disconnect_rx.clone();
            let shutdown = std::sync::Arc::clone(shutdown);
            // run_cancellable 的错误类型固定是 DrawAiError，状态码与结构化分类从旁路带出来。
            let upstream_meta = std::sync::Arc::new(std::sync::Mutex::new((
                None::<u16>,
                SlotProbeErrorCategory::Unknown,
            )));
            let meta_slot = std::sync::Arc::clone(&upstream_meta);
            crate::draw_ai_cloud::async_upstream::run_cancellable(
                cancel_rx,
                disconnect_rx,
                shutdown,
                async move {
                    runner.run(request).await.map_err(|err| {
                        if err.cancelled {
                            voice_probe_cancelled_error()
                        } else {
                            if let Ok(mut slot) = meta_slot.lock() {
                                *slot = (err.http_status, err.category);
                            }
                            laser_contracts::draw_ai::DrawAiError::new(
                                laser_contracts::draw_ai::DrawAiErrorCode::DrawAiUpstreamFailed,
                                err.message,
                            )
                        }
                    })
                },
            )
            .await
            .map_err(|err| {
                if err.code == laser_contracts::draw_ai::DrawAiErrorCode::DrawAiCancelled {
                    SlotProbeFailure::Probe(err)
                } else {
                    let (status, category) = upstream_meta
                        .lock()
                        .ok()
                        .map(|guard| *guard)
                        .unwrap_or((None, SlotProbeErrorCategory::Unknown));
                    SlotProbeFailure::Upstream {
                        http_status: status,
                        category,
                        message: err.message,
                    }
                }
            })?
        };
        validate_probe_audio_url(slot, result.audio_data_url.as_deref()).map_err(|message| {
            SlotProbeFailure::Probe(laser_contracts::draw_ai::DrawAiError::new(
                laser_contracts::draw_ai::DrawAiErrorCode::DrawAiInvalidOutput,
                message,
            ))
        })?;
        Ok(SlotProbeHit::Voice {
            protocol: loaded.protocol,
            http_status: result.http_status,
            message: result.message,
            warning: result.warning,
            audio_data_url: if slot == ModelSlotKind::VoiceTts {
                result.audio_data_url
            } else {
                None
            },
            stages: result.stages,
        })
    }

    pub(super) async fn post_slot_probe_json(
        &self,
        provider_id: &str,
        loaded: &LoadedSlotProbe,
        payload: &Value,
        deadline: Instant,
        timeout_secs: u64,
        transport_override: Option<&str>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: std::sync::Arc<AtomicBool>,
    ) -> Result<(u16, Value), SlotProbeFailure> {
        let send_url = probe_transport_url(&loaded.official_url, transport_override);
        let client = if send_url == moss_ai_protocol::catalog::TYPESAFE_SYSTEMONE_URL {
            moss_ai_protocol::http_client::typesafe::client()
                .map_err(|msg| slot_upstream_error(None, msg.to_owned()))?
        } else {
            crate::draw_ai_cloud::async_upstream::run_cancellable(
                cancel_rx.clone(),
                disconnect_rx.clone(),
                std::sync::Arc::clone(&shutdown),
                crate::draw_ai_cloud::async_upstream::build_async_pinned_client(
                    &send_url,
                    deadline,
                    timeout_secs,
                    true,
                ),
            )
            .await?
        };
        let fresh = self
            .refresh_slot_probe_secret(
                provider_id,
                &loaded.official_url,
                loaded.expected_registry_revision,
            )
            .map_err(SlotProbeFailure::Http)?;
        let raw_result = crate::draw_ai_cloud::async_upstream::run_cancellable(
            cancel_rx,
            disconnect_rx,
            shutdown,
            async move {
                Ok(
                    crate::draw_ai_cloud::async_upstream::async_probe_post_json_structured(
                        &client,
                        &send_url,
                        fresh.auth_scheme,
                        fresh.api_key.as_deref(),
                        payload,
                        deadline,
                        timeout_secs,
                        MAX_SMALL_PROBE_BYTES,
                    )
                    .await,
                )
            },
        )
        .await?;
        match raw_result {
            Ok(pair) => Ok(pair),
            Err(probe_err) => {
                let (status, category, detail) = probe_err.into_parts();
                let err = slot_upstream_error(status, detail);
                Err(SlotProbeFailure::Upstream {
                    http_status: status,
                    category,
                    message: err.message,
                })
            }
        }
    }
}

pub(super) fn is_voice_model_slot(slot: ModelSlotKind) -> bool {
    matches!(
        slot,
        ModelSlotKind::VoiceLlm
            | ModelSlotKind::VoiceVision
            | ModelSlotKind::VoiceAsr
            | ModelSlotKind::VoiceTts
    )
}

pub(super) fn voice_probe_unavailable() -> Vec<u8> {
    http_json(
        503,
        failure(
            "当前运行模式未挂载语音测试模块",
            Some(json!({"error_code": "voice_probe_unavailable"})),
        ),
    )
}

fn voice_probe_cancelled_error() -> laser_contracts::draw_ai::DrawAiError {
    laser_contracts::draw_ai::DrawAiError::new(
        laser_contracts::draw_ai::DrawAiErrorCode::DrawAiCancelled,
        "模型测试已取消",
    )
}

fn voice_probe_error_to_failure(err: VoiceSlotProbeError) -> SlotProbeFailure {
    if err.cancelled {
        SlotProbeFailure::Probe(voice_probe_cancelled_error())
    } else {
        SlotProbeFailure::Upstream {
            http_status: err.http_status,
            category: err.category,
            message: err.message,
        }
    }
}

fn voice_probe_cancelled(
    cancel_rx: &tokio::sync::watch::Receiver<bool>,
    disconnect_rx: &Option<tokio::sync::watch::Receiver<bool>>,
    shutdown: &AtomicBool,
) -> bool {
    *cancel_rx.borrow()
        || disconnect_rx.as_ref().is_some_and(|rx| *rx.borrow())
        || shutdown.load(Ordering::Acquire)
}

pub(super) fn parse_voice_probe_extras(
    slot: ModelSlotKind,
    protocol: ProviderProtocolFamily,
    model_id: &str,
    extras: Option<Value>,
) -> Result<SlotExtras, Vec<u8>> {
    let parsed = match extras {
        None => SlotExtras::default(),
        Some(value) => serde_json::from_value::<SlotExtras>(value).map_err(|err| {
            http_json(
                400,
                failure(
                    format!("extras 不合法：{err}"),
                    Some(json!({"error_code": "invalid_input"})),
                ),
            )
        })?,
    };
    if let Err(msg) = moss_ai_protocol::registry::validate_slot_prompt_text(
        slot,
        protocol,
        parsed.prompt_text.as_deref(),
    ) {
        return Err(http_json(
            400,
            failure(msg, Some(json!({"error_code": "invalid_input"}))),
        ));
    }
    if slot == ModelSlotKind::VoiceTts
        && let Err(msg) = validate_voice_tts_probe_extras(protocol, model_id, &parsed)
    {
        return Err(http_json(
            400,
            failure(msg, Some(json!({"error_code": "invalid_input"}))),
        ));
    }
    Ok(parsed)
}

fn validate_voice_tts_probe_extras(
    protocol: ProviderProtocolFamily,
    model_id: &str,
    extras: &SlotExtras,
) -> Result<(), String> {
    if let Some(speed) = extras.speed
        && (!speed.is_finite() || !(0.5..=2.0).contains(&speed))
    {
        return Err("语速必须在 0.5 到 2.0 之间".into());
    }
    let voice = extras.voice.as_deref().map(str::trim).unwrap_or("");
    let indextts = model_id.trim().eq_ignore_ascii_case("indextts");
    match protocol {
        ProviderProtocolFamily::DoubaoWs if voice.is_empty() => Err("豆包合成需要填写音色".into()),
        ProviderProtocolFamily::GptSovits if voice.is_empty() => Err(if indextts {
            "IndexTTS 需填写参考音频（或 default）".into()
        } else {
            "GPT-SoVITS 需填写服务端参考 .wav 路径".into()
        }),
        ProviderProtocolFamily::GptSovits if !indextts && voice.eq_ignore_ascii_case("default") => {
            Err("GPT-SoVITS 不支持填 default，请填写服务端上的真实参考 .wav 路径".into())
        }
        ProviderProtocolFamily::EdgeTts
            if !voice.is_empty()
                && (voice.len() > 64
                    || !voice
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))) =>
        {
            Err("微软 Edge 音色名称格式不正确".into())
        }
        _ => Ok(()),
    }
}

fn validate_probe_audio_url(slot: ModelSlotKind, url: Option<&str>) -> Result<(), String> {
    let Some(url) = url else {
        return Ok(());
    };
    if slot != ModelSlotKind::VoiceTts {
        return Err("只有朗读测试可以返回试听音频".into());
    }
    let payload = url.strip_prefix("data:audio/wav;base64,");
    if payload.is_none_or(|payload| payload.is_empty()) || url.len() > MAX_AUDIO_DATA_URL_BYTES {
        return Err("试听音频无效或超过 2 MiB".into());
    }
    Ok(())
}

pub(super) fn draw_text_probe_target(
    loaded: &LoadedSlotProbe,
    model_id: &str,
    fresh: RefreshedSlotSecret,
    timeout_secs: u64,
    #[cfg(test)] poll_override: Option<u64>,
) -> crate::draw_ai_cloud::async_upstream::AsyncDrawTarget {
    let fingerprint =
        moss_ai_protocol::dialect::credential_fingerprint(fresh.api_key.as_deref().unwrap_or(""));
    crate::draw_ai_cloud::async_upstream::AsyncDrawTarget {
        protocol: loaded.protocol,
        base_url: loaded.base_url.clone(),
        api_key: fresh.api_key,
        strict_local_gateway: loaded.strict_local_gateway,
        model: model_id.to_owned(),
        image_dialect: moss_ai_protocol::registry::ImageApiDialect::Auto,
        model_prefers_chat_image: false,
        credential_fingerprint: fingerprint,
        verified_scope: Some(fresh.binding_scope),
        forbid_ports: fresh.forbid_ports,
        timeout_secs,
        #[cfg(test)]
        poll_interval_override_ms: poll_override,
    }
}

pub(super) fn voice_jev_probe_payload(model: &str) -> Value {
    json!({
        "model": model,
        "state": {"text": "ping"},
        "questions": {
            "is_test": {
                "type": "noul",
                "instructions": "Is this a test?"
            }
        }
    })
}

pub(super) fn validate_voice_jev_probe(value: &Value) -> Result<(), String> {
    if moss_ai_protocol::dialect::has_embedded_upstream_error(value) {
        return Err("模型服务返回了错误信息".into());
    }
    let answer = &value["answers"]["is_test"];
    if answer.get("type").and_then(Value::as_str) != Some("noul") {
        return Err("语音筛选响应缺少有效的 noul 答案".into());
    }
    let noul = answer.get("noul").and_then(Value::as_f64);
    if !noul.is_some_and(|n| n.is_finite() && (0.0..=1.0).contains(&n)) {
        return Err("语音筛选响应的 noul 概率不在 0 到 1 之间".into());
    }
    Ok(())
}
