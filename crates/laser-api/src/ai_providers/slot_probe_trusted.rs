use std::time::Instant;

use laser_runtime::provider_registry::{
    SlotBindingInspection, SlotProbeErrorCategory, SlotProbeStages, inspect_slot_binding,
};
use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily, SlotExtras};
use serde_json::{Value, json};

use super::slot_probe::{SlotProbeCtx, SlotProbeFailure, SlotProbeHit, slot_probe_budget};
use super::slot_probe_runners::is_voice_model_slot;
use super::{IMAGE_CATALOG_UNCONFIRMED, IMAGE_PRESET_WARNING};
use crate::ApiService;
use crate::http::{failure, http_json, success};

/// 供同进程受信宿主（`moss-voice-host` 本机 AI 测试入口）使用的槽位实测结构化结果。
/// 无论成功或失败均携带真实身份、`elapsed_ms` 与结构化错误分类，绝不含密钥、URL 或音频原文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedSlotTestReport {
    pub ok: bool,
    pub slot: ModelSlotKind,
    pub provider_id: String,
    pub provider_name: String,
    pub model_id: String,
    pub protocol: ProviderProtocolFamily,
    pub elapsed_ms: u64,
    pub stages: Option<SlotProbeStages>,
    pub http_status: Option<u16>,
    pub warning: Option<String>,
    pub error: Option<TrustedSlotTestError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedSlotTestError {
    pub code: String,
    pub category: SlotProbeErrorCategory,
    pub message: String,
}

/// 槽位实测未真正发起上游请求前的拒绝（或中途取消）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedSlotTestReject {
    pub http_status: u16,
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

impl ApiService {
    /// 供同进程受信宿主（`moss-voice-host`）使用的窄槽位实测入口：
    /// 只接收 `slot`、`provider_id`、`model_id` 与取消信号，不接受 `CallerContext` 或任意路由；
    /// `/api/ai/providers*` 与 `/api/ai/slots*` HTTP 路由仍严格限定 `CallerContext::Desktop`。
    pub fn run_trusted_ai_slot_test(
        &self,
        slot: ModelSlotKind,
        provider_id: &str,
        model_id: &str,
        expected_registry_revision: Option<u64>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) -> Result<TrustedSlotTestReport, TrustedSlotTestReject> {
        let provider_id = provider_id.trim();
        let model_id = model_id.trim();
        if provider_id.is_empty() || model_id.is_empty() {
            return Err(TrustedSlotTestReject {
                http_status: 400,
                code: "invalid_request".into(),
                message: "供应商与模型不能为空".into(),
                retryable: false,
            });
        }
        let loaded = self
            .load_slot_probe_target(
                provider_id,
                slot,
                model_id,
                false,
                expected_registry_revision,
            )
            .map_err(http_bytes_to_trusted_reject)?;
        let extras = if is_voice_model_slot(slot) {
            if !self.voice_probe_runner_mounted() {
                return Err(TrustedSlotTestReject {
                    http_status: 503,
                    code: "voice_probe_unavailable".into(),
                    message: "当前运行模式未挂载语音测试模块".into(),
                    retryable: false,
                });
            }
            self.load_bound_slot_extras_if_matching(slot, &loaded.provider_id, model_id)
        } else {
            SlotExtras::default()
        };
        let Some(permit) = self.ai_probe_permits.try_acquire() else {
            return Err(TrustedSlotTestReject {
                http_status: 409,
                code: "test_busy".into(),
                message: "当前已有其他模型测试或刷新正在进行，请稍后重试".into(),
                retryable: true,
            });
        };
        let rt = self.ai_runtime().map_err(|msg| TrustedSlotTestReject {
            http_status: 500,
            code: "ai_runtime_unavailable".into(),
            message: msg,
            retryable: false,
        })?;
        let started = Instant::now();
        let shutdown = std::sync::Arc::clone(&self.shutdown_requested);
        #[cfg(test)]
        let transport_override = self.jev_endpoint_override.clone();
        #[cfg(not(test))]
        let transport_override: Option<String> = None;
        #[cfg(test)]
        let poll_override = self.draw_ai_poll_interval_override_ms;

        let resolved_provider_id = loaded.provider_id.clone();
        let resolved_provider_name = loaded.provider_name.clone();
        let resolved_protocol = loaded.protocol;
        let model_owned = model_id.to_owned();

        rt.block_on(async move {
            let _permit = permit;
            let budget = slot_probe_budget(slot, resolved_protocol);
            let timeout_secs = budget.as_secs();
            let deadline = started + budget;
            let probe = self
                .run_slot_probe(
                    slot,
                    &resolved_provider_id,
                    &model_owned,
                    loaded,
                    extras,
                    SlotProbeCtx {
                        deadline,
                        timeout_secs,
                        transport_override,
                        cancel_rx,
                        disconnect_rx: None,
                        shutdown,
                        #[cfg(test)]
                        poll_override,
                    },
                )
                .await;
            let elapsed_ms = started.elapsed().as_millis() as u64;
            match probe {
                Ok(hit) => Ok(build_trusted_slot_test_ok(
                    slot,
                    resolved_provider_id,
                    resolved_provider_name,
                    model_owned,
                    hit,
                    elapsed_ms,
                )),
                Err(SlotProbeFailure::Probe(err))
                    if err.code == laser_contracts::draw_ai::DrawAiErrorCode::DrawAiCancelled =>
                {
                    Err(TrustedSlotTestReject {
                        http_status: 409,
                        code: "test_cancelled".into(),
                        message: "模型测试已取消".into(),
                        retryable: false,
                    })
                }
                Err(SlotProbeFailure::Probe(err)) => {
                    let category = draw_ai_error_to_category(err.code);
                    Ok(TrustedSlotTestReport {
                        ok: false,
                        slot,
                        provider_id: resolved_provider_id,
                        provider_name: resolved_provider_name,
                        model_id: model_owned,
                        protocol: resolved_protocol,
                        elapsed_ms,
                        stages: None,
                        http_status: None,
                        warning: None,
                        error: Some(TrustedSlotTestError {
                            code: err.code.as_str().to_owned(),
                            category,
                            message: err.message,
                        }),
                    })
                }
                Err(SlotProbeFailure::Upstream {
                    http_status,
                    category,
                    message,
                }) => Ok(TrustedSlotTestReport {
                    ok: false,
                    slot,
                    provider_id: resolved_provider_id,
                    provider_name: resolved_provider_name,
                    model_id: model_owned,
                    protocol: resolved_protocol,
                    elapsed_ms,
                    stages: None,
                    http_status,
                    warning: None,
                    error: Some(TrustedSlotTestError {
                        code: "slot_test_failed".into(),
                        category,
                        message,
                    }),
                }),
                Err(SlotProbeFailure::Http(body)) => {
                    let reject = http_bytes_to_trusted_reject(body);
                    // 502 表示已尝试出站后上游失败；其余（4xx/503）属于执行前门禁拒绝。
                    if reject.http_status == 502 {
                        Ok(TrustedSlotTestReport {
                            ok: false,
                            slot,
                            provider_id: resolved_provider_id,
                            provider_name: resolved_provider_name,
                            model_id: model_owned,
                            protocol: resolved_protocol,
                            elapsed_ms,
                            stages: None,
                            http_status: None,
                            warning: None,
                            error: Some(TrustedSlotTestError {
                                code: reject.code,
                                category: SlotProbeErrorCategory::Unknown,
                                message: reject.message,
                            }),
                        })
                    } else {
                        Err(reject)
                    }
                }
            }
        })
    }

    fn load_bound_slot_extras_if_matching(
        &self,
        slot: ModelSlotKind,
        provider_id: &str,
        model_id: &str,
    ) -> SlotExtras {
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return SlotExtras::default();
        };
        let Ok(db) = db_mutex.lock() else {
            return SlotExtras::default();
        };
        match inspect_slot_binding(&db, slot) {
            Ok(SlotBindingInspection::RegistryRef {
                provider_id: bound_pid,
                model_id: bound_mid,
                extras,
                ..
            }) if bound_pid == provider_id && bound_mid == model_id => extras,
            _ => SlotExtras::default(),
        }
    }
}

fn draw_ai_error_to_category(
    code: laser_contracts::draw_ai::DrawAiErrorCode,
) -> SlotProbeErrorCategory {
    use laser_contracts::draw_ai::DrawAiErrorCode;
    match code {
        DrawAiErrorCode::InvalidSettings
        | DrawAiErrorCode::DrawAiDisabled
        | DrawAiErrorCode::DrawAiNotConfigured
        | DrawAiErrorCode::DrawAiTargetChanged => SlotProbeErrorCategory::Setting,
        DrawAiErrorCode::InvalidRequest | DrawAiErrorCode::PromptTooLong => {
            SlotProbeErrorCategory::InvalidRequest
        }
        DrawAiErrorCode::ImageTooLarge => SlotProbeErrorCategory::InvalidRequest,
        DrawAiErrorCode::DrawAiUpstreamTimeout => SlotProbeErrorCategory::Timeout,
        DrawAiErrorCode::DrawAiInvalidOutput => SlotProbeErrorCategory::Application,
        DrawAiErrorCode::DrawAiUpstreamFailed
        | DrawAiErrorCode::DrawAiBusy
        | DrawAiErrorCode::DrawAiCancelled => SlotProbeErrorCategory::Unknown,
    }
}

fn http_bytes_to_trusted_reject(raw: Vec<u8>) -> TrustedSlotTestReject {
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text.as_ref(), ""));
    let http_status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(500);
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let code = parsed
        .pointer("/detail/error_code")
        .or_else(|| parsed.get("error_code"))
        .and_then(Value::as_str)
        .unwrap_or("slot_unavailable")
        .to_owned();
    let message = parsed
        .get("error")
        .or_else(|| parsed.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("模型测试前置校验未通过")
        .to_owned();
    TrustedSlotTestReject {
        http_status,
        code,
        message,
        retryable: matches!(http_status, 429 | 503),
    }
}

fn build_trusted_slot_test_ok(
    slot: ModelSlotKind,
    provider_id: String,
    provider_name: String,
    model_id: String,
    hit: SlotProbeHit,
    elapsed_ms: u64,
) -> TrustedSlotTestReport {
    let (protocol, http_status, warning, stages) = match hit {
        SlotProbeHit::Text {
            protocol,
            http_status,
            class: crate::draw_ai_cloud::text::TextProbeClass::Content,
        } => (protocol, Some(http_status), None, None),
        SlotProbeHit::Text {
            protocol,
            http_status,
            class: crate::draw_ai_cloud::text::TextProbeClass::ReasoningOnly,
        } => (
            protocol,
            Some(http_status),
            Some("通了，但思考占满输出（日常建议换轻量非思考模型）".to_owned()),
            None,
        ),
        SlotProbeHit::Decision {
            protocol,
            http_status,
            voice: false,
        } => (protocol, Some(http_status), None, None),
        SlotProbeHit::Decision {
            protocol,
            http_status,
            voice: true,
        } => {
            let warning = (elapsed_ms > 750).then(|| {
                format!(
                    "模型可用，但本次耗时 {:.2} 秒，语音筛选默认只等 0.75 秒，可能经常被跳过",
                    elapsed_ms as f64 / 1000.0
                )
            });
            (protocol, Some(http_status), warning, None)
        }
        SlotProbeHit::Image {
            protocol,
            http_status,
            in_catalog,
            in_builtin_preset,
            list_incomplete,
        } => {
            let warning = if in_catalog {
                None
            } else if list_incomplete {
                Some(IMAGE_CATALOG_UNCONFIRMED.to_owned())
            } else if in_builtin_preset {
                Some(IMAGE_PRESET_WARNING.to_owned())
            } else {
                Some("未在远端模型列表中找到该模型，可在画板直接生成验证".to_owned())
            };
            (protocol, Some(http_status), warning, None)
        }
        SlotProbeHit::Voice {
            protocol,
            http_status,
            warning,
            stages,
            ..
        } => (protocol, http_status, warning, stages),
    };
    TrustedSlotTestReport {
        ok: true,
        slot,
        provider_id,
        provider_name,
        model_id,
        protocol,
        elapsed_ms,
        stages,
        http_status,
        warning,
        error: None,
    }
}

pub(super) fn is_probe_cancelled(err: &SlotProbeFailure) -> bool {
    matches!(
        err,
        SlotProbeFailure::Probe(probe)
            if probe.code == laser_contracts::draw_ai::DrawAiErrorCode::DrawAiCancelled
    )
}

pub(super) fn slot_upstream_error(
    status: Option<u16>,
    detail: String,
) -> laser_contracts::draw_ai::DrawAiError {
    let message = match status {
        // 2xx 上的「响应过大 / 不是 JSON」必须保留原文，不能改写成笼统的 HTTP 错误。
        Some(code) if (200..=299).contains(&code) => detail,
        Some(code) => crate::draw_ai_cloud::upstream_status_message(code),
        None => detail,
    };
    laser_contracts::draw_ai::DrawAiError::new(
        laser_contracts::draw_ai::DrawAiErrorCode::DrawAiUpstreamFailed,
        message,
    )
}

pub(super) fn slot_test_failed(message: impl Into<String>) -> Vec<u8> {
    slot_test_failed_with_status(message, None)
}

pub(super) fn slot_test_failed_with_status(
    message: impl Into<String>,
    http_status: Option<u16>,
) -> Vec<u8> {
    let mut detail = json!({"error_code": "slot_test_failed"});
    if let Some(code) = http_status {
        detail["http_status"] = json!(code);
    }
    http_json(502, failure(message, Some(detail)))
}

pub(super) fn render_slot_probe(
    slot: ModelSlotKind,
    provider_id: &str,
    model_id: &str,
    hit: SlotProbeHit,
    elapsed_ms: u64,
) -> Vec<u8> {
    let mut builtin_preset = false;
    let mut audio_data_url = None;
    let mut voice_message: Option<String> = None;
    let (protocol, mode, http_status, message, warning, in_catalog) = match hit {
        SlotProbeHit::Text {
            protocol,
            http_status,
            class: crate::draw_ai_cloud::text::TextProbeClass::Content,
        } => (protocol, "model_probe", http_status, "模型可用", None, None),
        SlotProbeHit::Text {
            protocol,
            http_status,
            class: crate::draw_ai_cloud::text::TextProbeClass::ReasoningOnly,
        } => (
            protocol,
            "model_probe",
            http_status,
            "模型可用，但思考占满输出",
            Some("通了，但思考占满输出（日常建议换轻量非思考模型）".to_owned()),
            None,
        ),
        SlotProbeHit::Decision {
            protocol,
            http_status,
            voice: false,
        } => (protocol, "model_probe", http_status, "模型可用", None, None),
        SlotProbeHit::Decision {
            protocol,
            http_status,
            voice: true,
        } => {
            let warning = (elapsed_ms > 750).then(|| {
                format!(
                    "模型可用，但本次耗时 {:.2} 秒，语音筛选默认只等 0.75 秒，可能经常被跳过",
                    elapsed_ms as f64 / 1000.0
                )
            });
            (
                protocol,
                "model_probe",
                http_status,
                "模型可用",
                warning,
                None,
            )
        }
        SlotProbeHit::Image {
            protocol,
            http_status,
            in_catalog,
            in_builtin_preset,
            list_incomplete,
        } => {
            builtin_preset = in_builtin_preset;
            let message = if in_catalog {
                "账号检查通过，所选模型在可用列表中（生图不自动出测试图，避免产生费用）"
            } else if in_builtin_preset {
                "账号检查通过"
            } else {
                "账号检查通过（生图不自动出测试图，避免产生费用）"
            };
            let warning = if in_catalog {
                None
            } else if list_incomplete {
                Some(IMAGE_CATALOG_UNCONFIRMED.to_owned())
            } else if in_builtin_preset {
                Some(IMAGE_PRESET_WARNING.to_owned())
            } else {
                Some("未在远端模型列表中找到该模型，可在画板直接生成验证".to_owned())
            };
            (
                protocol,
                "account_only",
                http_status,
                message,
                warning,
                Some(in_catalog),
            )
        }
        SlotProbeHit::Voice {
            protocol,
            http_status,
            message,
            warning,
            audio_data_url: audio,
            ..
        } => {
            audio_data_url = audio;
            voice_message = Some(if message.trim().is_empty() {
                "模型可用".to_owned()
            } else {
                message
            });
            (
                protocol,
                "model_probe",
                http_status.unwrap_or(200),
                "模型可用",
                warning,
                None,
            )
        }
    };
    let mut body = json!({
        "ok": true,
        "slot": slot.as_str(),
        "provider_id": provider_id,
        "model_id": model_id,
        "mode": mode,
        "protocol": protocol.as_str(),
        "http_status": http_status,
        "elapsed_ms": elapsed_ms,
        "message": voice_message.as_deref().unwrap_or(message),
        "warning": warning,
    });
    if let Some(flag) = in_catalog {
        body["in_catalog"] = json!(flag);
    }
    if builtin_preset {
        body["in_builtin_preset"] = json!(true);
    }
    if let Some(url) = audio_data_url {
        body["audio_data_url"] = json!(url);
    }
    http_json(200, success(body))
}
