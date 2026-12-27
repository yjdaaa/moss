use super::WorkflowStoreRequestContext;
use super::draft::{ensure_workflow_artifact_origin, ensure_workflow_display_name};
use super::preflight::{
    DraftPromotionRollbackGuard, build_send_preflight, reject_client_resume_line,
    workflow_send_blocked_reason,
};
use super::store::record_transition_guard_for;
use crate::{
    ReserveLaunchError, current_cancel_epoch, failure, http_json, launch_voided_error,
    reserve_workflow_launch_with_launch_id, success, unix_seconds,
    validate_material_safety_in_payload,
};

fn has_frozen_snapshot(obj: Option<&serde_json::Value>) -> bool {
    let Some(map) = obj.and_then(|v| v.as_object()) else {
        return false;
    };
    let has_file = map
        .get("gcode_file")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty());
    let has_sha = map
        .get("gcode_sha256")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .is_some_and(|sha| sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()));
    has_file && has_sha
}

fn validate_confirm_send_record(stored: &laser_runtime::StoredRecord) -> Result<(), Vec<u8>> {
    let has_gcode = has_frozen_snapshot(stored.payload.get("confirmation_snapshot"))
        || has_frozen_snapshot(stored.payload.get("artifacts"));
    if !has_gcode {
        return Err(http_json(
            400,
            failure(
                "当前 workflow 没有有效的冻结 G-code 快照（缺少文件或 64 位 SHA-256 指纹），请重新预览生成",
                Some(serde_json::json!({"error_code": "confirmation_snapshot_missing"})),
            ),
        ));
    }
    if let Err(error) = validate_material_safety_in_payload(&stored.payload) {
        return Err(http_json(
            400,
            failure(
                error,
                Some(serde_json::json!({"error_code": "material_safety_blocked"})),
            ),
        ));
    }
    let current_status = stored
        .status
        .as_deref()
        .or_else(|| stored.payload.get("status").and_then(|v| v.as_str()));
    if let Some(reason) = workflow_send_blocked_reason(current_status) {
        return Err(http_json(
            400,
            failure(
                reason,
                Some(serde_json::json!({"error_code": "workflow_not_sendable"})),
            ),
        ));
    }
    Ok(())
}

/// 用户确认开刻时在分片锁与启动预约下把草稿原子转正，随后继续走全部既有门禁与物理 SHA-256 重算；
/// 若后续未真正启动发送且非 202 等待审批，由 `promotion_guard` 自动恢复草稿。
fn promote_draft_if_needed(
    store: &dyn laser_runtime::RuntimeStore,
    fresh: &mut laser_runtime::StoredRecord,
    promotion_guard: &mut DraftPromotionRollbackGuard<'_>,
) -> Result<(), Vec<u8>> {
    if !laser_runtime::store::is_workflow_draft(&fresh.payload) {
        return Ok(());
    }
    let promoted_now = unix_seconds();
    if let Some(map) = fresh.payload.as_object_mut() {
        map.insert("draft".into(), serde_json::json!(false));
        map.insert("promoted_at".into(), serde_json::json!(promoted_now));
        map.insert("updated_at".into(), serde_json::json!(promoted_now));
    }
    ensure_workflow_display_name(&mut fresh.payload);
    if store.put(fresh).is_err() {
        return Err(http_json(
            500,
            failure(
                "草稿转正保存失败，未启动发送",
                Some(serde_json::json!({"error_code": "workflow_persist_failed"})),
            ),
        ));
    }
    promotion_guard.arm(promoted_now);
    Ok(())
}

pub(super) fn handle_confirm_send_action(
    store: &dyn laser_runtime::RuntimeStore,
    object: &serde_json::Map<String, serde_json::Value>,
    requested_id: Option<String>,
    ctx: WorkflowStoreRequestContext<'_>,
) -> Vec<u8> {
    let Some(workflow_id) = requested_id else {
        return http_json(400, failure("workflow_id 不能为空", None));
    };
    if let Some(rejected) = reject_client_resume_line(object) {
        return rejected;
    }
    let confirmed = object
        .get("confirmed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !confirmed {
        return http_json(400, failure("请确认发送安全选项 (confirmed=true)", None));
    }
    let cancel_epoch_before = current_cancel_epoch(ctx.reservations, &workflow_id);
    let mut stored = match store.get(laser_runtime::RecordKind::Workflow, &workflow_id) {
        Ok(Some(record)) => record,
        Ok(None) => return http_json(404, failure("未找到 workflow", None)),
        Err(_) => return http_json(500, failure("读取 workflow 失败", None)),
    };
    if let Err(response) = validate_confirm_send_record(&stored) {
        return response;
    }

    // `_launch_guard` 必须先于 `promotion_guard` 声明：任一发送前门禁失败返回时，
    // 先在 `_launch_guard` 仍持有的受保护窗口内由 `promotion_guard` 回滚草稿，再释放 `_launch_guard`。
    let launch_id = object.get("_launch_id").and_then(|v| v.as_str());
    let _launch_guard;
    let mut promotion_guard = DraftPromotionRollbackGuard::disarmed(store, &workflow_id);
    {
        let _transition = record_transition_guard_for(&workflow_id);
        _launch_guard = match reserve_workflow_launch_with_launch_id(
            ctx.jobs,
            ctx.reservations,
            &workflow_id,
            Some(cancel_epoch_before),
            launch_id,
        ) {
            Ok(guard) => guard,
            Err(ReserveLaunchError::Busy) => {
                return http_json(
                    409,
                    failure(
                        "该 workflow 正在启动或发送中，禁止重复操作",
                        Some(serde_json::json!({"error_code": "device_busy"})),
                    ),
                );
            }
            Err(ReserveLaunchError::Cancelled) => {
                return http_json(
                    409,
                    failure(
                        "任务已被取消，未开始发送",
                        Some(serde_json::json!({"error_code": "workflow_cancelled"})),
                    ),
                );
            }
            Err(ReserveLaunchError::Voided) => {
                let (status, body) = launch_voided_error();
                return http_json(status, body);
            }
        };
        let mut fresh = match store.get(laser_runtime::RecordKind::Workflow, &workflow_id) {
            Ok(Some(record)) => record,
            Ok(None) => return http_json(404, failure("未找到 workflow", None)),
            Err(_) => return http_json(500, failure("读取 workflow 失败", None)),
        };
        if let Err(response) = validate_confirm_send_record(&fresh) {
            return response;
        }
        if let Err(response) = promote_draft_if_needed(store, &mut fresh, &mut promotion_guard) {
            return response;
        }
        stored = fresh;
    }

    let (preflight, gcode_sha, _) = match build_send_preflight(&stored.payload, ctx.send_roots) {
        Ok(value) => value,
        Err(error) => {
            return http_json(
                400,
                failure(
                    format!("发送安全门禁未通过: {error}"),
                    Some(serde_json::json!({"error_code": "send_gate_rejected"})),
                ),
            );
        }
    };
    if let Err(error) = laser_device::authorize_send(&preflight) {
        return http_json(
            400,
            failure(
                format!("发送安全门禁未通过: {error}"),
                Some(serde_json::json!({"error_code": "send_gate_rejected"})),
            ),
        );
    }
    if let Ok(send_spec) = ctx.requested_spec
        && let Err((status, body)) = (ctx.verify_machine_binding)(&stored.payload, send_spec)
    {
        return http_json(status, body);
    }

    let gcode_path = preflight.gcode_path.clone().unwrap_or_default();
    let mut send_object = object.clone();
    crate::materials::attach_preview_machine_binding(&mut send_object, &stored.payload);
    let air_policy = crate::send::workflow_air_gate_policy(Some(&stored.payload));
    send_object.insert(
        "_air_gate_policy".into(),
        serde_json::Value::String(air_policy.as_internal_tag().into()),
    );
    let mut response_payload =
        match (ctx.launch)(&workflow_id, gcode_path, &gcode_sha, &send_object) {
            Ok(value) => {
                // 发送线程已启动：解除回滚守卫，永久保持转正
                promotion_guard.disarm();
                value
            }
            Err((status, body)) => {
                // 严格模式 202 等待桌面审批：保持转正以保护待批文件，其余失败由守卫恢复草稿
                if status == 202 {
                    promotion_guard.disarm();
                }
                return http_json(status, body);
            }
        };
    ensure_workflow_display_name(&mut response_payload);
    ensure_workflow_artifact_origin(&mut response_payload);
    http_json(200, success(response_payload))
}
