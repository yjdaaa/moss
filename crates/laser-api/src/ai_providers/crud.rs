use std::collections::BTreeMap;

use laser_runtime::provider_registry::{
    ALL_SLOT_KINDS, CreateProviderInput, KeyAction, ProviderRegistryError, RegistrySnapshot,
    SlotBindingInspection, UpdateProviderInput, UpsertProviderModelInput,
    cleanup_legacy_model_secrets, create_provider, delete_provider, delete_provider_model,
    evaluate_registry_lifecycle, inspect_slot_binding, now_ms, parse_slot_kind,
    read_registry_snapshot, registry_write_lock, reveal_provider_api_key, set_slot_binding,
    update_provider, upsert_provider_model, verify_draft_outbound_url,
};
use moss_ai_protocol::registry::{
    KeyRequirement, LocalGatewayPreset, ModelSlotKind, ProviderProtocolFamily,
    RegistryLifecycleState, SlotBinding,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::routes::percent_decode_segment;
use super::{MAX_PROVIDER_BODY_BYTES, registry_error_json};
use crate::ApiService;
use crate::http::{failure, http_json, parse_json_object, success};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteProviderBody {
    /// 用户已确认：在用它的槽位一起改为未绑定；不带时在用就返回 409
    #[serde(default)]
    unbind_in_use: bool,
    expected_registry_revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetSlotBody {
    binding: SlotBinding,
    expected_registry_revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CleanupLegacyBody {
    expected_registry_revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutProviderBody {
    name: String,
    protocol: ProviderProtocolFamily,
    #[serde(default)]
    vendor_id: Option<String>,
    #[serde(default)]
    region_id: Option<String>,
    #[serde(default)]
    gateway_preset: Option<LocalGatewayPreset>,
    enabled: bool,
    base_url: String,
    key_requirement: KeyRequirement,
    key_action: KeyAction,
    expected_registry_revision: u64,
}

impl ApiService {
    /// CLI / 局域网最小非敏感就绪态摘要（绝不含地址、密钥或模型清单）。
    pub(super) fn handle_ai_readiness(&self) -> Vec<u8> {
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(
                200,
                success(json!({
                    "initialized": false,
                    "lifecycle": "uninitialized",
                    "registry_revision": 0,
                    "slots": {}
                })),
            );
        };
        let db = match db_mutex.lock() {
            Ok(guard) => guard,
            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
        };
        match read_registry_snapshot(&db) {
            Ok(snap) => {
                let mut slots = BTreeMap::new();
                for kind in ALL_SLOT_KINDS {
                    let state = match snap.slots.get(kind.as_str()) {
                        Some(SlotBinding::Unbound {}) | None => "unbound",
                        Some(SlotBinding::RegistryRef { .. }) => {
                            match inspect_slot_binding(&db, kind) {
                                Ok(SlotBindingInspection::RegistryRef {
                                    enabled, valid, ..
                                }) => {
                                    if !enabled {
                                        "disabled"
                                    } else if !valid {
                                        "invalid"
                                    } else {
                                        "ready"
                                    }
                                }
                                _ => "invalid",
                            }
                        }
                    };
                    slots.insert(kind.as_str(), state);
                }
                let sync = self.voice_sync_snapshot();
                http_json(
                    200,
                    success(json!({
                        "initialized": snap.initialized,
                        "lifecycle": snap.lifecycle,
                        "registry_revision": snap.registry_revision,
                        "provider_count": snap.providers.len(),
                        "slots": slots,
                        "voice_sync": sync,
                    })),
                )
            }
            Err(ProviderRegistryError::CorruptedOrInconsistent(_)) => http_json(
                200,
                success(json!({
                    "initialized": true,
                    "lifecycle": RegistryLifecycleState::CorruptedOrInconsistent,
                    "registry_revision": 0,
                    "provider_count": 0,
                    "slots": {},
                })),
            ),
            Err(err) => registry_error_json(&err),
        }
    }

    /// 静态厂商 / 槽位 / 协议线型目录快照（零敏感字段、零网络、零数据库读写）。
    pub(super) fn handle_ai_providers_catalog(&self) -> Vec<u8> {
        let snapshot = moss_ai_protocol::catalog::catalog_snapshot();
        match serde_json::to_value(snapshot) {
            Ok(val) => http_json(200, success(val)),
            Err(_) => http_json(500, failure("序列化厂商目录失败", None)),
        }
    }

    pub(super) fn handle_ai_providers_get(&self) -> Vec<u8> {
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let snap_res = {
            let db = match db_mutex.lock() {
                Ok(guard) => guard,
                Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
            };
            read_registry_snapshot(&db)
        };
        match snap_res {
            Ok(snap) => {
                let mut val = serde_json::to_value(snap).unwrap_or_default();
                if let Some(obj) = val.as_object_mut() {
                    obj.insert(
                        "voice_sync".into(),
                        serde_json::to_value(self.voice_sync_snapshot()).unwrap_or_default(),
                    );
                }
                http_json(200, success(val))
            }
            Err(err) => registry_error_json(&err),
        }
    }

    pub(super) fn handle_ai_providers_create(&self, body: &[u8]) -> Vec<u8> {
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let input: CreateProviderInput = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let created = {
            // 全仓统一三级锁序：① registry_write_lock -> ② runtime_db -> ③ settings_store
            let _reg_guard = match registry_write_lock().lock() {
                Ok(g) => g,
                Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
            };
            // 保存前复核动态自环端口，拒绝指向 MOSS 自身端口
            let forbid_ports = self.self_forbid_loopback_ports();
            if let Err(err) =
                verify_draft_outbound_url(input.protocol, &input.base_url, &forbid_ports)
            {
                return registry_error_json(&err);
            }
            let db = match db_mutex.lock() {
                Ok(guard) => guard,
                Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
            };
            create_provider(&db, input, now_ms())
        };
        match created {
            Ok(res) => {
                let voice_sync = self.notify_registry_changed(res.registry_revision);
                let mut val = serde_json::to_value(res).unwrap_or_default();
                if let Some(obj) = val.as_object_mut() {
                    obj.insert(
                        "voice_sync".into(),
                        serde_json::to_value(voice_sync).unwrap_or_default(),
                    );
                }
                http_json(200, success(val))
            }
            Err(err) => registry_error_json(&err),
        }
    }

    /// 全仓唯一返回密钥明文的出口：只读、不写日志；桌面来源校验在路由入口，`http_json` 统一带 `no-store`。
    pub(super) fn handle_ai_provider_key_reveal(&self, provider_id: &str) -> Vec<u8> {
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let revealed = match db_mutex.lock() {
            Ok(db) => reveal_provider_api_key(&db, provider_id),
            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
        };
        match revealed {
            Ok(api_key) => http_json(200, success(json!({"api_key": api_key}))),
            Err(err) => registry_error_json(&err),
        }
    }

    pub(super) fn handle_ai_providers_update(&self, provider_id: &str, body: &[u8]) -> Vec<u8> {
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let parsed: PutProviderBody = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let forbid_ports = self.self_forbid_loopback_ports();
        if let Err(err) =
            verify_draft_outbound_url(parsed.protocol, &parsed.base_url, &forbid_ports)
        {
            return registry_error_json(&err);
        }
        let updated = {
            let _reg_guard = match registry_write_lock().lock() {
                Ok(g) => g,
                Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
            };
            let db = match db_mutex.lock() {
                Ok(guard) => guard,
                Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
            };
            let input = UpdateProviderInput {
                name: parsed.name,
                protocol: parsed.protocol,
                vendor_id: parsed.vendor_id,
                region_id: parsed.region_id,
                gateway_preset: parsed.gateway_preset,
                enabled: parsed.enabled,
                base_url: parsed.base_url,
                key_requirement: parsed.key_requirement,
                key_action: parsed.key_action,
                expected_registry_revision: parsed.expected_registry_revision,
            };
            update_provider(&db, provider_id, input, now_ms())
        };
        match updated {
            Ok(res) => {
                let voice_sync = self.notify_registry_changed(res.registry_revision);
                let mut val = serde_json::to_value(res).unwrap_or_default();
                if let Some(obj) = val.as_object_mut() {
                    obj.insert(
                        "voice_sync".into(),
                        serde_json::to_value(voice_sync).unwrap_or_default(),
                    );
                }
                http_json(200, success(val))
            }
            Err(err) => registry_error_json(&err),
        }
    }

    pub(super) fn handle_ai_providers_delete(&self, provider_id: &str, body: &[u8]) -> Vec<u8> {
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let parsed: DeleteProviderBody = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let deleted = {
            let _reg_guard = match registry_write_lock().lock() {
                Ok(g) => g,
                Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
            };
            let db = match db_mutex.lock() {
                Ok(guard) => guard,
                Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
            };
            delete_provider(
                &db,
                provider_id,
                parsed.unbind_in_use,
                parsed.expected_registry_revision,
                now_ms(),
            )
        };
        match deleted {
            Ok(res) => {
                let voice_sync = self.notify_registry_changed(res.registry_revision);
                let mut val = serde_json::to_value(res).unwrap_or_default();
                if let Some(obj) = val.as_object_mut() {
                    obj.insert(
                        "voice_sync".into(),
                        serde_json::to_value(voice_sync).unwrap_or_default(),
                    );
                }
                http_json(200, success(val))
            }
            Err(err) => registry_error_json(&err),
        }
    }

    pub(super) fn handle_ai_slot_put(&self, slot_raw: &str, body: &[u8]) -> Vec<u8> {
        let Some(slot_kind) = parse_slot_kind(slot_raw) else {
            return http_json(400, failure(format!("未知用途槽位：{slot_raw}"), None));
        };
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let parsed: SetSlotBody = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let saved = {
            let _reg_guard = match registry_write_lock().lock() {
                Ok(g) => g,
                Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
            };
            let db = match db_mutex.lock() {
                Ok(guard) => guard,
                Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
            };
            set_slot_binding(
                &db,
                slot_kind,
                parsed.binding,
                parsed.expected_registry_revision,
                now_ms(),
            )
        };
        match saved {
            Ok(res) => {
                let voice_sync = self.notify_registry_changed(res.registry_revision);
                let mut val = serde_json::to_value(res).unwrap_or_default();
                if let Some(obj) = val.as_object_mut() {
                    obj.insert(
                        "voice_sync".into(),
                        serde_json::to_value(voice_sync).unwrap_or_default(),
                    );
                }
                http_json(200, success(val))
            }
            Err(err) => registry_error_json(&err),
        }
    }

    pub(super) fn handle_ai_provider_model_upsert(
        &self,
        provider_id: &str,
        encoded_model_id: &str,
        body: &[u8],
    ) -> Vec<u8> {
        let model_id = match percent_decode_segment(encoded_model_id) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let input: UpsertProviderModelInput = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let _reg_guard = match registry_write_lock().lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
        };
        let db = match db_mutex.lock() {
            Ok(guard) => guard,
            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
        };
        match upsert_provider_model(&db, provider_id, &model_id, input, now_ms()) {
            Ok(res) => http_json(200, success(serde_json::to_value(res).unwrap_or_default())),
            Err(err) => registry_error_json(&err),
        }
    }

    pub(super) fn handle_ai_provider_model_delete(
        &self,
        provider_id: &str,
        encoded_model_id: &str,
        body: &[u8],
    ) -> Vec<u8> {
        let model_id = match percent_decode_segment(encoded_model_id) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let parsed: DeleteProviderBody = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let _reg_guard = match registry_write_lock().lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
        };
        let db = match db_mutex.lock() {
            Ok(guard) => guard,
            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
        };
        match delete_provider_model(
            &db,
            provider_id,
            &model_id,
            parsed.expected_registry_revision,
            now_ms(),
        ) {
            Ok(res) => http_json(200, success(serde_json::to_value(res).unwrap_or_default())),
            Err(err) => registry_error_json(&err),
        }
    }

    /// 显式清理旧独立模型密钥白名单（全仓统一三级锁序：① registry_write_lock -> ② runtime_db）。
    pub(super) fn handle_ai_providers_cleanup_legacy(&self, body: &[u8]) -> Vec<u8> {
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let parsed: CleanupLegacyBody = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let cleaned = {
            let _reg_guard = match registry_write_lock().lock() {
                Ok(g) => g,
                Err(_) => return http_json(500, failure("供应商账本锁失败", None)),
            };
            let db = match db_mutex.lock() {
                Ok(g) => g,
                Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
            };
            cleanup_legacy_model_secrets(&db, parsed.expected_registry_revision, now_ms())
        };
        match cleaned {
            Ok(res) => {
                let voice_sync = self.notify_registry_changed(res.registry_revision);
                let mut val = serde_json::to_value(res).unwrap_or_default();
                if let Some(obj) = val.as_object_mut() {
                    obj.insert(
                        "voice_sync".into(),
                        serde_json::to_value(voice_sync).unwrap_or_default(),
                    );
                }
                http_json(200, success(val))
            }
            Err(err) => registry_error_json(&err),
        }
    }
}

/// 供 `draw_ai_cloud` 复用：单次数据库锁下加载账本快照与画板双槽绑定巡检视图（不含明文密钥）。
/// 单槽位巡检保留各自 `Result`，避免单个槽位巡检异常牵连另一个画板槽位，同时完整保留真实错误原因。
pub(crate) struct DrawRegistryReadinessSnapshot {
    pub snapshot: RegistrySnapshot,
    pub draw_image_inspection: Result<SlotBindingInspection, ProviderRegistryError>,
    pub draw_text_inspection: Result<SlotBindingInspection, ProviderRegistryError>,
}

/// 供 `draw_ai_cloud` 复用：按当前数据库状态只读加载账本快照及画板槽位凭据/准入巡检结果。
pub(crate) fn read_registry_snapshot_for_draw(
    service: &ApiService,
) -> Result<Option<DrawRegistryReadinessSnapshot>, ProviderRegistryError> {
    let Some(db_mutex) = service.runtime_db.as_ref() else {
        return Ok(None);
    };
    let db = db_mutex
        .lock()
        .map_err(|_| ProviderRegistryError::CorruptedOrInconsistent("运行时数据库锁失败".into()))?;
    let meta = evaluate_registry_lifecycle(&db)?;
    if !meta.initialized {
        return Ok(None);
    }
    let snapshot = read_registry_snapshot(&db)?;
    let draw_image_inspection = inspect_slot_binding(&db, ModelSlotKind::DrawImage);
    let draw_text_inspection = inspect_slot_binding(&db, ModelSlotKind::DrawText);
    Ok(Some(DrawRegistryReadinessSnapshot {
        snapshot,
        draw_image_inspection,
        draw_text_inspection,
    }))
}
