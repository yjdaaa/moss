use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use laser_runtime::provider_registry::{
    ProviderRegistryError, SlotProbeErrorCategory, SlotProbeStages, evaluate_registry_lifecycle,
    parse_slot_kind, provider_api_key_secret_name, read_provider_record, read_registry_snapshot,
    verify_provider_outbound_target,
};
use moss_ai_protocol::registry::{
    LocalGatewayPreset, ModelSlotKind, ProviderProtocolFamily, SlotExtras,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::http_client::loopback_base;
use super::slot_probe_image::image_catalog_url;
use super::slot_probe_runners::{
    draw_text_probe_target, is_voice_model_slot, parse_voice_probe_extras,
    validate_voice_jev_probe, voice_jev_probe_payload, voice_probe_unavailable,
};
use super::slot_probe_trusted::{
    render_slot_probe, slot_test_failed, slot_test_failed_with_status,
};
use super::{MAX_PROVIDER_BODY_BYTES, registry_error_json};
use crate::ApiService;
use crate::http::{failure, http_json, parse_json_object};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SlotTestRequest {
    expected_registry_revision: Option<u64>,
    provider_id: String,
    model_id: String,
    #[serde(default)]
    for_edit: bool,
    #[serde(default)]
    extras: Option<Value>,
}

pub(crate) struct PreparedSlotTest {
    expected_registry_revision: Option<u64>,
    slot: ModelSlotKind,
    provider_id: String,
    model_id: String,
    for_edit: bool,
    extras: SlotExtras,
    permit: crate::ai_tasks::SlowPermit,
}

pub(super) struct LoadedSlotProbe {
    pub(super) expected_registry_revision: Option<u64>,
    pub(super) provider_id: String,
    pub(super) provider_name: String,
    pub(super) protocol: ProviderProtocolFamily,
    pub(super) gateway_preset: Option<LocalGatewayPreset>,
    pub(super) base_url: String,
    pub(super) official_url: String,
    pub(super) vendor_id: Option<String>,
    pub(super) strict_local_gateway: bool,
}

pub(super) struct RefreshedSlotSecret {
    pub(super) auth_scheme: moss_ai_protocol::registry::AuthHeaderScheme,
    pub(super) api_key: Option<String>,
    pub(super) binding_scope: moss_ai_protocol::registry::CredentialBindingScope,
    pub(super) forbid_ports: Vec<u16>,
}

pub(super) enum SlotProbeHit {
    Text {
        protocol: ProviderProtocolFamily,
        http_status: u16,
        class: crate::draw_ai_cloud::text::TextProbeClass,
    },
    Decision {
        protocol: ProviderProtocolFamily,
        http_status: u16,
        voice: bool,
    },
    Image {
        protocol: ProviderProtocolFamily,
        http_status: u16,
        in_catalog: bool,
        in_builtin_preset: bool,
        /// 列表没查全。不能据此说模型不在远端列表里。
        list_incomplete: bool,
    },
    Voice {
        protocol: ProviderProtocolFamily,
        http_status: Option<u16>,
        message: String,
        warning: Option<String>,
        audio_data_url: Option<String>,
        stages: Option<SlotProbeStages>,
    },
}

pub(super) enum SlotProbeFailure {
    Http(Vec<u8>),
    Probe(laser_contracts::draw_ai::DrawAiError),
    Upstream {
        http_status: Option<u16>,
        category: SlotProbeErrorCategory,
        message: String,
    },
}

impl From<laser_contracts::draw_ai::DrawAiError> for SlotProbeFailure {
    fn from(err: laser_contracts::draw_ai::DrawAiError) -> Self {
        Self::Probe(err)
    }
}

pub(super) struct SlotProbeCtx {
    pub(super) deadline: Instant,
    pub(super) timeout_secs: u64,
    pub(super) transport_override: Option<String>,
    pub(super) cancel_rx: tokio::sync::watch::Receiver<bool>,
    pub(super) disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
    pub(super) shutdown: std::sync::Arc<AtomicBool>,
    #[cfg(test)]
    pub(super) poll_override: Option<u64>,
}

impl ApiService {
    /// 槽位测模型前置校验。未挂载语音测试模块时，语音 4 槽在抢许可前返回，避免占满 2 路名额。
    pub(crate) fn prepare_ai_slot_test(
        &self,
        slot_raw: &str,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Result<PreparedSlotTest, Vec<u8>> {
        if let Some(denied) = self.require_ai_provider_desktop_only(ctx) {
            return Err(denied);
        }
        let Some(slot) = parse_slot_kind(slot_raw) else {
            return Err(http_json(
                400,
                failure("未知槽位", Some(json!({"error_code": "invalid_input"}))),
            ));
        };
        let obj = parse_json_object(body, MAX_PROVIDER_BODY_BYTES)
            .map_err(|err| http_json(400, failure(err, None)))?;
        let req: SlotTestRequest = serde_json::from_value(Value::Object(obj))
            .map_err(|err| http_json(400, failure(format!("请求字段不合法：{err}"), None)))?;
        if req.for_edit && slot != ModelSlotKind::DrawImage {
            return Err(http_json(
                400,
                failure(
                    "只有生图槽位可以指定改图测试",
                    Some(json!({"error_code": "invalid_input"})),
                ),
            ));
        }
        if req.extras.as_ref().is_some_and(|v| !v.is_object()) {
            return Err(http_json(
                400,
                failure(
                    "extras 必须是对象",
                    Some(json!({"error_code": "invalid_input"})),
                ),
            ));
        }
        let provider_id = req.provider_id.trim().to_owned();
        let model_id = req.model_id.trim().to_owned();
        if provider_id.is_empty() || model_id.is_empty() {
            return Err(http_json(
                400,
                failure(
                    "请填写供应商和要测试的模型",
                    Some(json!({"error_code": "invalid_input"})),
                ),
            ));
        }
        // 准入、套餐密钥与出站地址在抢许可前核完。这一步不发网。
        let loaded = self.load_slot_probe_target(
            &provider_id,
            slot,
            &model_id,
            req.for_edit,
            req.expected_registry_revision,
        )?;
        let extras = if is_voice_model_slot(slot) {
            let extras = parse_voice_probe_extras(slot, loaded.protocol, &model_id, req.extras)?;
            if !self.voice_probe_runner_mounted() {
                return Err(voice_probe_unavailable());
            }
            extras
        } else {
            SlotExtras::default()
        };
        let Some(permit) = self.ai_probe_permits.try_acquire() else {
            return Err(http_json(
                429,
                failure(
                    "当前已有过多测试连接或模型刷新在进行，请稍后再试",
                    Some(json!({"error_code": "ai_probe_busy"})),
                ),
            ));
        };
        Ok(PreparedSlotTest {
            expected_registry_revision: req.expected_registry_revision,
            slot,
            provider_id,
            model_id,
            for_edit: req.for_edit,
            extras,
            permit,
        })
    }

    /// 槽位测模型。只测请求里的主模型，不改绑定，不走备用模型。
    pub(crate) fn execute_ai_slot_test(
        &self,
        prepared: PreparedSlotTest,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Vec<u8> {
        let PreparedSlotTest {
            expected_registry_revision,
            slot,
            provider_id,
            model_id,
            for_edit,
            extras,
            permit,
        } = prepared;
        let rt = match self.ai_runtime() {
            Ok(rt) => rt,
            Err(msg) => return http_json(500, failure(msg, None)),
        };
        let started = Instant::now();
        let shutdown = std::sync::Arc::clone(&self.shutdown_requested);
        let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        #[cfg(test)]
        let transport_override = self.jev_endpoint_override.clone();
        #[cfg(not(test))]
        let transport_override: Option<String> = None;
        #[cfg(test)]
        let poll_override = self.draw_ai_poll_interval_override_ms;

        let result: Result<Vec<u8>, Vec<u8>> = rt.block_on(async move {
            let _permit = permit;
            let loaded = match self.load_slot_probe_target(
                &provider_id,
                slot,
                &model_id,
                for_edit,
                expected_registry_revision,
            ) {
                Ok(loaded) => loaded,
                Err(reject) => return Err(reject),
            };
            let budget = slot_probe_budget(slot, loaded.protocol);
            let timeout_secs = budget.as_secs();
            let deadline = started + budget;
            let probe = self
                .run_slot_probe(
                    slot,
                    &provider_id,
                    &model_id,
                    loaded,
                    extras,
                    SlotProbeCtx {
                        deadline,
                        timeout_secs,
                        transport_override,
                        cancel_rx,
                        disconnect_rx,
                        shutdown,
                        #[cfg(test)]
                        poll_override,
                    },
                )
                .await;
            let elapsed_ms = started.elapsed().as_millis() as u64;
            match probe {
                Ok(hit) => Ok(render_slot_probe(
                    slot,
                    &provider_id,
                    &model_id,
                    hit,
                    elapsed_ms,
                )),
                Err(SlotProbeFailure::Http(body)) => Err(body),
                Err(SlotProbeFailure::Probe(err))
                    if err.code == laser_contracts::draw_ai::DrawAiErrorCode::DrawAiCancelled =>
                {
                    Ok(http_json(
                        409,
                        failure(
                            "模型测试已取消",
                            Some(json!({"error_code": "draw_ai_cancelled"})),
                        ),
                    ))
                }
                Err(SlotProbeFailure::Probe(err)) => Ok(slot_test_failed(err.message)),
                Err(SlotProbeFailure::Upstream {
                    http_status,
                    message,
                    ..
                }) => Ok(slot_test_failed_with_status(message, http_status)),
            }
        });
        match result {
            Ok(resp) | Err(resp) => resp,
        }
    }

    pub(super) fn load_slot_probe_target(
        &self,
        provider_id: &str,
        slot: ModelSlotKind,
        model_id: &str,
        for_edit: bool,
        expected_registry_revision: Option<u64>,
    ) -> Result<LoadedSlotProbe, Vec<u8>> {
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return Err(http_json(503, failure("运行时数据库未启用", None)));
        };
        let db = db_mutex
            .lock()
            .map_err(|_| http_json(500, failure("运行时数据库锁失败", None)))?;
        if let Err(err) = evaluate_registry_lifecycle(&db) {
            return Err(registry_error_json(&err));
        }
        check_probe_revision(&db, expected_registry_revision)?;
        let record = match read_provider_record(&db, provider_id) {
            Ok(Some(record)) => record,
            Ok(None) => {
                return Err(registry_error_json(
                    &ProviderRegistryError::ProviderNotFound(provider_id.to_owned()),
                ));
            }
            Err(err) => return Err(registry_error_json(&err)),
        };
        if !record.enabled {
            return Err(registry_error_json(
                &ProviderRegistryError::ProviderDisabled(record.name),
            ));
        }
        if let Err(msg) = moss_ai_protocol::catalog::validate_slot_admission(
            slot,
            record.protocol,
            &record.base_url,
            model_id,
        ) {
            return Err(http_json(
                400,
                failure(msg, Some(json!({"error_code": "invalid_input"}))),
            ));
        }
        if slot == ModelSlotKind::DrawImage
            && record.protocol == ProviderProtocolFamily::DashScope
            && let Err(msg) = moss_ai_protocol::image_async_task::resolve_dashscope_image_route(
                model_id, for_edit,
            )
        {
            return Err(http_json(
                400,
                failure(msg, Some(json!({"error_code": "invalid_input"}))),
            ));
        }
        // 与保存绑定时 `requires_no_token_plan_for` 同一判断：套餐密钥在发网前直接拒绝。
        if moss_ai_protocol::catalog::requires_no_token_plan_for(slot, record.protocol) {
            let secret_name = provider_api_key_secret_name(provider_id);
            match db.get_secret(&secret_name) {
                Ok(Some(stored)) if stored.trim().starts_with("sk-sp-") => {
                    return Err(http_json(
                        400,
                        failure(
                            format!(
                                "槽位 {} 不支持 sk-sp- 套餐密钥（仅大模型对话可用），请换用按量付费 sk- 密钥",
                                slot.as_str()
                            ),
                            Some(json!({"error_code": "invalid_input"})),
                        ),
                    ));
                }
                Ok(_) => {}
                Err(_) => return Err(http_json(500, failure("读取供应商密钥失败", None))),
            }
        }
        let official_url = match slot_outbound_url(
            slot,
            record.protocol,
            record.gateway_preset,
            &record.base_url,
            model_id,
        ) {
            Ok(url) => url,
            Err(msg) => {
                return Err(http_json(
                    400,
                    failure(msg, Some(json!({"error_code": "invalid_input"}))),
                ));
            }
        };
        let strict_local_gateway = record.protocol == ProviderProtocolFamily::LocalGateway
            || loopback_base(&record.base_url);
        let forbid_ports = self.self_forbid_loopback_ports();
        verify_provider_outbound_target(&db, provider_id, &official_url, &forbid_ports, true)
            .map_err(|err| registry_error_json(&err))?;
        Ok(LoadedSlotProbe {
            expected_registry_revision,
            provider_id: record.id,
            provider_name: record.name,
            protocol: record.protocol,
            gateway_preset: record.gateway_preset,
            base_url: record.base_url,
            official_url,
            vendor_id: record.vendor_id,
            strict_local_gateway,
        })
    }

    pub(super) fn refresh_slot_probe_secret(
        &self,
        provider_id: &str,
        official_url: &str,
        expected_registry_revision: Option<u64>,
    ) -> Result<RefreshedSlotSecret, Vec<u8>> {
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return Err(http_json(503, failure("运行时数据库未启用", None)));
        };
        let db = db_mutex
            .lock()
            .map_err(|_| http_json(500, failure("运行时数据库锁失败", None)))?;
        check_probe_revision(&db, expected_registry_revision)?;
        let live_ports = self.self_forbid_loopback_ports();
        let target =
            verify_provider_outbound_target(&db, provider_id, official_url, &live_ports, true)
                .map_err(|err| registry_error_json(&err))?;
        Ok(RefreshedSlotSecret {
            auth_scheme: target.auth_header_scheme,
            api_key: target.api_key().map(str::to_owned),
            binding_scope: target.binding_scope,
            forbid_ports: live_ports,
        })
    }

    pub(super) async fn run_slot_probe(
        &self,
        slot: ModelSlotKind,
        provider_id: &str,
        model_id: &str,
        loaded: LoadedSlotProbe,
        extras: SlotExtras,
        ctx: SlotProbeCtx,
    ) -> Result<SlotProbeHit, SlotProbeFailure> {
        let SlotProbeCtx {
            deadline,
            timeout_secs,
            transport_override,
            cancel_rx,
            disconnect_rx,
            shutdown,
            #[cfg(test)]
            poll_override,
        } = ctx;
        match slot {
            ModelSlotKind::DrawText => {
                let fresh = self
                    .refresh_slot_probe_secret(
                        provider_id,
                        &loaded.official_url,
                        loaded.expected_registry_revision,
                    )
                    .map_err(SlotProbeFailure::Http)?;
                let target = draw_text_probe_target(
                    &loaded,
                    model_id,
                    fresh,
                    timeout_secs,
                    #[cfg(test)]
                    poll_override,
                );
                let (http_status, class) = crate::draw_ai_cloud::async_upstream::run_cancellable(
                    cancel_rx,
                    disconnect_rx,
                    shutdown,
                    crate::draw_ai_cloud::text::probe_draw_text_model(&target, deadline),
                )
                .await?;
                Ok(SlotProbeHit::Text {
                    protocol: loaded.protocol,
                    http_status,
                    class,
                })
            }
            ModelSlotKind::VoiceJev | ModelSlotKind::LaserFeedback => {
                let payload = if slot == ModelSlotKind::VoiceJev {
                    voice_jev_probe_payload(model_id)
                } else {
                    crate::feedback::jev_test_probe_payload(model_id)
                };
                let (status, value) = self
                    .post_slot_probe_json(
                        provider_id,
                        &loaded,
                        &payload,
                        deadline,
                        timeout_secs,
                        transport_override.as_deref(),
                        cancel_rx,
                        disconnect_rx,
                        shutdown,
                    )
                    .await?;
                if slot == ModelSlotKind::VoiceJev {
                    validate_voice_jev_probe(&value).map_err(|msg| {
                        laser_contracts::draw_ai::DrawAiError::new(
                            laser_contracts::draw_ai::DrawAiErrorCode::DrawAiInvalidOutput,
                            msg,
                        )
                    })?;
                } else {
                    crate::feedback::validate_jev_test_probe_response(&value).map_err(|msg| {
                        laser_contracts::draw_ai::DrawAiError::new(
                            laser_contracts::draw_ai::DrawAiErrorCode::DrawAiInvalidOutput,
                            msg,
                        )
                    })?;
                }
                Ok(SlotProbeHit::Decision {
                    protocol: loaded.protocol,
                    http_status: status,
                    voice: slot == ModelSlotKind::VoiceJev,
                })
            }
            ModelSlotKind::DrawImage => {
                let catalog = self
                    .get_image_catalog(
                        provider_id,
                        &loaded,
                        model_id,
                        deadline,
                        timeout_secs,
                        transport_override.as_deref(),
                        cancel_rx,
                        disconnect_rx,
                        shutdown,
                    )
                    .await?;
                Ok(SlotProbeHit::Image {
                    protocol: loaded.protocol,
                    http_status: catalog.status,
                    in_catalog: catalog.in_catalog,
                    in_builtin_preset: catalog.in_builtin_preset,
                    list_incomplete: catalog.list_incomplete,
                })
            }
            ModelSlotKind::VoiceLlm
            | ModelSlotKind::VoiceVision
            | ModelSlotKind::VoiceAsr
            | ModelSlotKind::VoiceTts => {
                self.run_voice_slot_probe(
                    slot,
                    provider_id,
                    model_id,
                    &loaded,
                    extras,
                    timeout_secs,
                    &cancel_rx,
                    &disconnect_rx,
                    &shutdown,
                )
                .await
            }
        }
    }
}

pub(super) fn slot_probe_budget(slot: ModelSlotKind, protocol: ProviderProtocolFamily) -> Duration {
    if slot == ModelSlotKind::DrawImage {
        Duration::from_secs(10)
    } else if protocol == ProviderProtocolFamily::LocalGateway
        || (slot == ModelSlotKind::VoiceTts && protocol == ProviderProtocolFamily::GptSovits)
    {
        Duration::from_secs(30)
    } else {
        Duration::from_secs(20)
    }
}

fn slot_outbound_url(
    slot: ModelSlotKind,
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: &str,
    model_id: &str,
) -> Result<String, String> {
    match slot {
        ModelSlotKind::DrawText => {
            crate::draw_ai_cloud::text::draw_text_probe_request_url(protocol, base_url, model_id)
        }
        ModelSlotKind::DrawImage => image_catalog_url(protocol, gateway_preset, base_url),
        ModelSlotKind::VoiceJev | ModelSlotKind::LaserFeedback => {
            moss_ai_protocol::catalog::resolve_slot_effective_url(
                slot, protocol, base_url, model_id,
            )
        }
        ModelSlotKind::VoiceLlm
        | ModelSlotKind::VoiceVision
        | ModelSlotKind::VoiceAsr
        | ModelSlotKind::VoiceTts => moss_ai_protocol::catalog::resolve_slot_effective_url(
            slot, protocol, base_url, model_id,
        ),
    }
}

fn check_probe_revision(
    db: &laser_runtime::RuntimeDb,
    expected: Option<u64>,
) -> Result<(), Vec<u8>> {
    if let Some(expected) = expected {
        let current_revision = read_registry_snapshot(db)
            .map_err(|err| registry_error_json(&err))?
            .registry_revision;
        if current_revision != expected {
            return Err(registry_error_json(
                &ProviderRegistryError::RevisionConflict { current_revision },
            ));
        }
    }
    Ok(())
}
