use super::WorkflowStoreRequestContext;
use super::draft::{ensure_workflow_artifact_origin, ensure_workflow_display_name};
use super::preflight::build_send_preflight;
use super::recent::{DRY_RUN_RESUME_BLOCKED_CODE, DRY_RUN_RESUME_BLOCKED_MSG};
use crate::{
    ReserveLaunchError, current_cancel_epoch, failure, http_json, launch_voided_error,
    reserve_workflow_launch_with_launch_id, success, validate_material_safety_in_payload,
};

fn validate_resume_record(
    rec: &laser_runtime::StoredRecord,
    object: &serde_json::Map<String, serde_json::Value>,
    requested_spec: &Result<laser_device::ConnectionSpec, (u16, serde_json::Value)>,
    dry_run_active: bool,
) -> Result<usize, (u16, serde_json::Value)> {
    if let Err(error) = validate_material_safety_in_payload(&rec.payload) {
        return Err((
            400,
            failure(
                error,
                Some(serde_json::json!({"error_code": "material_safety_blocked"})),
            ),
        ));
    }
    let status = rec
        .status
        .as_deref()
        .or_else(|| rec.payload.get("status").and_then(|v| v.as_str()));
    if status == Some("sending") {
        return Err((
            409,
            failure(
                "该 workflow 正在发送中，禁止重复操作",
                Some(serde_json::json!({"error_code": "device_busy"})),
            ),
        ));
    }
    if status == Some("completed") {
        return Err((
            400,
            failure(
                "该 workflow 已全量完成，无法断点继续",
                Some(serde_json::json!({"error_code": "workflow_completed"})),
            ),
        ));
    }
    if status != Some("cancelled") {
        return Err((
            400,
            failure(
                "仅已取消且保留可恢复断点的 workflow 支持断点续雕，请重新发起确认发送",
                Some(serde_json::json!({"error_code": "workflow_not_resumable"})),
            ),
        ));
    }
    let send_result = rec.payload.get("send_result").cloned().unwrap_or_default();
    if send_result.get("mode").and_then(|v| v.as_str()) == Some("sd_offline")
        || send_result.get("can_resume").and_then(|v| v.as_bool()) != Some(true)
        || object.get("offline_sd").and_then(|v| v.as_bool()) == Some(true)
    {
        return Err((
            400,
            failure(
                "该任务不支持按行断点续雕（如 SD 脱机整文件作业或未产生可恢复断点），请重新发起确认发送",
                Some(serde_json::json!({"error_code": "workflow_not_resumable"})),
            ),
        ));
    }
    if !dry_run_active
        && crate::process_trace::current_bench_state()
            == crate::process_trace::BenchHeaderState::Valid(
                crate::process_trace::BenchTraceSource::Dryrun,
            )
    {
        return Err(crate::access::BenchMotionRejection::DryRunRequired.into_http_error());
    }
    if send_result.get("dry_run").and_then(|v| v.as_bool()) == Some(true) && !dry_run_active {
        return Err((
            400,
            failure(
                DRY_RUN_RESUME_BLOCKED_MSG,
                Some(serde_json::json!({
                    "error_code": DRY_RUN_RESUME_BLOCKED_CODE
                })),
            ),
        ));
    }
    let original_target = send_result
        .get("target")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(orig_target) = original_target else {
        return Err((
            400,
            failure(
                "原任务记录缺少连接目标锁定信息（target），禁止跨设备或盲目续雕，请重新发起确认发送",
                Some(serde_json::json!({"error_code": "workflow_not_resumable"})),
            ),
        ));
    };
    let req_spec = match requested_spec {
        Ok(spec) => spec,
        Err((status, body)) => {
            return Err((*status, body.clone()));
        }
    };
    if !req_spec.matches_target(orig_target) {
        return Err((
            400,
            failure(
                format!(
                    "续雕连接目标（{}）与原任务锁定设备（{orig_target}）不一致，禁止用旧断点/坐标对新目标续雕",
                    req_spec.describe()
                ),
                Some(serde_json::json!({"error_code": "workflow_not_resumable"})),
            ),
        ));
    }
    let total_lines = send_result
        .get("total_lines")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;
    let boundary_source = send_result
        .get("resume_boundary_source")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let resumable_from_line = send_result
        .get("resumable_from_line")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize);
    let lines_completed = send_result
        .get("lines_completed")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize);
    let lines_acked = send_result
        .get("lines_sent")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize);
    match (boundary_source, resumable_from_line, lines_completed) {
        ("device_hold_ln", Some(resumable), Some(completed))
            if resumable > 0
                && resumable == completed
                && (total_lines == 0 || resumable < total_lines)
                && lines_acked.is_none_or(|acked| resumable <= acked) =>
        {
            Ok(resumable)
        }
        _ => Err((
            400,
            failure(
                "该任务断点缺少设备直接证实来源（resume_boundary_source=device_hold_ln），拒绝按未知或入队 ACK 续雕，请重新发起确认发送",
                Some(serde_json::json!({"error_code": "workflow_not_resumable"})),
            ),
        )),
    }
}

pub(super) fn handle_resume_action(
    store: &dyn laser_runtime::RuntimeStore,
    object: &serde_json::Map<String, serde_json::Value>,
    requested_id: Option<String>,
    ctx: WorkflowStoreRequestContext<'_>,
) -> Vec<u8> {
    let Some(workflow_id) = requested_id else {
        return http_json(400, failure("workflow_id 不能为空", None));
    };
    let confirmed = object
        .get("confirmed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !confirmed {
        return http_json(
            400,
            failure("请确认断点恢复安全选项 (confirmed=true)", None),
        );
    }
    let cancel_epoch_before = current_cancel_epoch(ctx.reservations, &workflow_id);
    let Some(mut stored) = (match store.get(laser_runtime::RecordKind::Workflow, &workflow_id) {
        Ok(value) => value,
        Err(_) => return http_json(500, failure("读取 workflow 失败", None)),
    }) else {
        return http_json(404, failure("未找到 workflow", None));
    };
    if let Err((status, body)) =
        validate_resume_record(&stored, object, ctx.requested_spec, ctx.dry_run_active)
    {
        return http_json(status, body);
    }

    let launch_id = object.get("_launch_id").and_then(|v| v.as_str());
    let _launch_guard = match reserve_workflow_launch_with_launch_id(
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
                    "任务已被取消，未启动续雕",
                    Some(serde_json::json!({"error_code": "workflow_cancelled"})),
                ),
            );
        }
        Err(ReserveLaunchError::Voided) => {
            let (status, body) = launch_voided_error();
            return http_json(status, body);
        }
    };
    // 持预约锁后重新读取记录并完整复核续雕资格与断点行，杜绝并发续雕或失败/急停后的 TOCTOU 复放旧行号
    let resume_line = match store.get(laser_runtime::RecordKind::Workflow, &workflow_id) {
        Ok(Some(fresh)) => {
            let fresh_line = match validate_resume_record(
                &fresh,
                object,
                ctx.requested_spec,
                ctx.dry_run_active,
            ) {
                Ok(line) => line,
                Err((status, body)) => return http_json(status, body),
            };
            stored = fresh;
            fresh_line
        }
        _ => return http_json(500, failure("读取 workflow 失败", None)),
    };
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
    let gcode_path = preflight.gcode_path.clone().unwrap_or_default();
    let mut resume_object = object.clone();
    resume_object.remove("_origin_mpos");
    resume_object.remove("_require_dry_run");
    if stored
        .payload
        .pointer("/send_result/dry_run")
        .and_then(|v| v.as_bool())
        == Some(true)
    {
        resume_object.insert("_require_dry_run".into(), serde_json::json!(true));
    }
    if let Some(origin_mpos) = stored
        .payload
        .get("send_result")
        .and_then(|sr| sr.get("origin_mpos"))
        .cloned()
    {
        resume_object.insert("_origin_mpos".into(), origin_mpos);
    }
    resume_object.insert("start_from_line".into(), serde_json::json!(resume_line));
    let air_policy = crate::send::workflow_air_gate_policy(Some(&stored.payload));
    resume_object.insert(
        "_air_gate_policy".into(),
        serde_json::Value::String(air_policy.as_internal_tag().into()),
    );
    let mut response_payload =
        match (ctx.launch)(&workflow_id, gcode_path, &gcode_sha, &resume_object) {
            Ok(value) => value,
            Err((status, body)) => return http_json(status, body),
        };
    ensure_workflow_display_name(&mut response_payload);
    ensure_workflow_artifact_origin(&mut response_payload);
    http_json(200, success(response_payload))
}
