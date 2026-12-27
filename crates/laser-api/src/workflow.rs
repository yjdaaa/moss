use super::*;

mod cleanup;
mod draft;
mod memory_store;
mod preflight;
mod recent;
mod store;

pub(crate) use cleanup::{
    DraftPruneContext, preview_workflow_id_conflict, prune_expired_drafts_with_store,
    validate_replaceable_draft,
};
pub(crate) use draft::{
    DraftOptions, PendingMaterializationCommit, PreviewCommitContext, commit_preview_record,
    ensure_workflow_artifact_origin, ensure_workflow_display_name, parse_draft_options,
    parse_draw_name,
};
use preflight::{
    DraftPromotionRollbackGuard, cancel_completed_rejected, reject_client_resume_line,
};
pub(crate) use preflight::{
    apply_sending_state, build_send_preflight, workflow_send_blocked_reason,
};
pub(crate) use recent::{
    DEFAULT_RECENT_WORKFLOWS_LIMIT, DRY_RUN_REQUIRED_BLOCKED_CODE, DRY_RUN_REQUIRED_BLOCKED_MSG,
    DRY_RUN_RESUME_BLOCKED_CODE, DRY_RUN_RESUME_BLOCKED_MSG, apply_dry_run_resume_visibility,
    apply_dry_run_resume_visibility_to_send_result, parse_recent_workflow_query,
};
use recent::{
    describe_workflow_status, is_workflow_result_unknown, summarize_recent_workflows,
    trailing_workflow_ids_note, workflow_spoken_subject,
};
pub use store::record_transition_guard;
pub(crate) use store::{finalize_workflow_record, record_transition_guard_for};

pub(crate) type MachineBindingVerifier<'a> = &'a dyn Fn(
    &serde_json::Value,
    &laser_device::ConnectionSpec,
) -> Result<(), (u16, serde_json::Value)>;

pub(crate) struct WorkflowStoreRequestContext<'a> {
    pub(crate) send_roots: &'a [std::path::PathBuf],
    pub(crate) generated_root: Option<&'a std::path::Path>,
    pub(crate) upload_root: Option<&'a std::path::Path>,
    pub(crate) jobs: &'a ActiveJobs,
    pub(crate) reservations: &'a LaunchReservations,
    pub(crate) materializer: &'a crate::gcode_materializer::GcodeMaterializer,
    pub(crate) twin_bundle_cache: &'a crate::twin_bundle_cache::TwinBundleCache,
    pub(crate) requested_spec: &'a Result<laser_device::ConnectionSpec, (u16, serde_json::Value)>,
    pub(crate) launch: SendLauncher<'a>,
    pub(crate) verify_machine_binding: MachineBindingVerifier<'a>,
    pub(crate) draft_opts: &'a DraftOptions,
    pub(crate) pending_commit: Option<PendingMaterializationCommit<'a>>,
    pub(crate) dry_run_active: bool,
    pub(crate) launch_view: Option<serde_json::Value>,
}

pub(crate) fn handle_workflow_store_request(
    store: &dyn laser_runtime::RuntimeStore,
    route: &str,
    object: &serde_json::Map<String, serde_json::Value>,
    ctx: WorkflowStoreRequestContext<'_>,
) -> Vec<u8> {
    let send_roots = ctx.send_roots;
    let jobs = ctx.jobs;
    let reservations = ctx.reservations;
    let requested_spec = ctx.requested_spec;
    let launch = ctx.launch;
    let action = if route == "/api/text-task/generate" {
        "preview"
    } else if route == "/api/text-task/send" {
        "confirm_send"
    } else {
        object
            .get("action")
            .and_then(|value| value.as_str())
            .unwrap_or("status")
    };
    let requested_id = object
        .get("workflow_id")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned);
    if action == "recent" || (action == "status" && requested_id.is_none()) {
        // 不带编号的 `status` 完全不解析筛选与 limit 字段，固定按默认返回并忽略未知参数，避免与语音工具旧参数撞名
        let mut query = if action == "recent" {
            match parse_recent_workflow_query(object) {
                Ok(q) => q,
                Err((status, body)) => return http_json(status, body),
            }
        } else {
            laser_runtime::store::WorkflowQuery {
                limit: DEFAULT_RECENT_WORKFLOWS_LIMIT,
                include_drafts: false,
                ..Default::default()
            }
        };
        // 按 10 分钟周期限频检查过期草稿（首次启动后立即可检查一次，命中草稿部分索引，无过期草稿时零写锁）
        let now_unix = unix_seconds();
        let cutoff = now_unix.saturating_sub(laser_runtime::store::DRAFT_TTL_SECS) as f64;
        if store.claim_draft_prune_window(now_unix, laser_runtime::store::DRAFT_PRUNE_INTERVAL_SECS)
            && store.has_expired_drafts(cutoff).unwrap_or(false)
        {
            let _ = prune_expired_drafts_with_store(
                store,
                &DraftPruneContext {
                    jobs,
                    reservations,
                    materializer: ctx.materializer,
                    twin_bundle_cache: ctx.twin_bundle_cache,
                    generated_root: ctx.generated_root,
                    upload_root: ctx.upload_root,
                },
                now_unix,
                laser_runtime::store::DRAFT_TTL_SECS,
                laser_runtime::store::MAX_RETAINED_DRAFTS,
                None,
            );
        }
        let requested_limit = query.limit;
        query.limit = requested_limit.saturating_add(1);
        let mut records = match store.list_workflows(&query) {
            Ok(records) => records,
            Err(_) => return http_json(500, failure("读取 workflow 失败", None)),
        };
        let has_more = records.len() > requested_limit;
        records.truncate(requested_limit);
        let workflows = records
            .into_iter()
            .map(|mut record| {
                overlay_live_progress(&mut record.payload, jobs, &record.id);
                apply_dry_run_resume_visibility(&mut record.payload, ctx.dry_run_active);
                ensure_workflow_display_name(&mut record.payload);
                ensure_workflow_artifact_origin(&mut record.payload);
                record.payload
            })
            .collect::<Vec<_>>();
        let speech = if action == "status" {
            if let Some(active) = workflows
                .iter()
                .find(|wf| wf.get("status").and_then(|v| v.as_str()) == Some("sending"))
            {
                let wf_id = active
                    .get("workflow_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let sent = active
                    .pointer("/send_result/lines_sent")
                    .and_then(|v| v.as_u64());
                let total = active
                    .pointer("/send_result/total_lines")
                    .and_then(|v| v.as_u64())
                    .filter(|&n| n > 0);
                let rem = active
                    .get("remaining_text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("未知");
                let paused = active
                    .pointer("/send_result/paused")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let pause_note = if paused { "（已暂停）" } else { "" };
                let id_note = trailing_workflow_ids_note(&[wf_id]);
                match (sent, total) {
                    (Some(s), Some(t)) => format!(
                        "当前任务正在加工{pause_note}，已下发 {s}/{t} 行，预计剩余时间：{rem}。{id_note}"
                    ),
                    _ => format!("当前任务正在加工{pause_note}，预计剩余时间：{rem}。{id_note}"),
                }
            } else if let Some(latest) = workflows.first() {
                let wf_id = latest
                    .get("workflow_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let unk_wf = workflows.iter().find(|wf| is_workflow_result_unknown(wf));
                let head_prefix = if unk_wf.is_some() {
                    "有任务结果未知，停机状态待确认，请到机器旁确认；"
                } else {
                    "当前没有正在加工的任务；"
                };
                let mut ids = vec![wf_id];
                if let Some(u) = unk_wf
                    && let Some(uid) = u.get("workflow_id").and_then(|v| v.as_str())
                {
                    ids.push(uid);
                }
                let id_note = trailing_workflow_ids_note(&ids);
                format!(
                    "{head_prefix}最近一条任务（{}）状态为 {}。{id_note}",
                    workflow_spoken_subject(latest),
                    describe_workflow_status(latest)
                )
            } else {
                "已列出最近的激光 workflow；可以用 workflow_id 继续查询、反馈或重生成。".to_owned()
            }
        } else {
            summarize_recent_workflows(&workflows)
        };
        let mut body = serde_json::json!({
            "workflows": workflows,
            "speech": speech
        });
        if action == "recent"
            && let Some(map) = body.as_object_mut()
        {
            map.insert("limit".into(), serde_json::json!(requested_limit));
            map.insert("has_more".into(), serde_json::json!(has_more));
        }
        return http_json(200, success(body));
    }
    match action {
        "preview" | "plan" | "create" => {
            let mut artifacts = object
                .get("_artifacts")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            let mut input = object.clone();
            input.remove("_artifacts");
            let origin = input.remove("_origin").unwrap_or(serde_json::Value::Null);
            if let Err(error) =
                validate_material_safety_in_payload(&serde_json::Value::Object(input.clone()))
            {
                return http_json(
                    400,
                    failure(
                        error,
                        Some(serde_json::json!({"error_code": "material_safety_blocked"})),
                    ),
                );
            }

            let gcode_materializing = artifacts
                .get("gcode_materializing")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let gcode_name = artifacts
                .get("gcode_file")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_owned();
            let mut gcode_sha = artifacts
                .get("gcode_sha256")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|sha| sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(|sha| sha.to_ascii_lowercase())
                .unwrap_or_default();
            if !gcode_materializing && !gcode_name.is_empty() && gcode_sha.is_empty() {
                let Ok(gcode_path) =
                    resolve_gcode_file(std::path::Path::new(&gcode_name), send_roots)
                else {
                    return http_json(
                        400,
                        failure("预览刀路文件不存在或不在允许目录内，无法冻结 SHA-256", None),
                    );
                };
                let Ok(computed_sha) = crate::sha256_file_hex(&gcode_path) else {
                    return http_json(400, failure("读取预览刀路文件失败，无法冻结 SHA-256", None));
                };
                gcode_sha = computed_sha;
                if let Some(art_map) = artifacts.as_object_mut() {
                    art_map.insert(
                        "gcode_sha256".into(),
                        serde_json::Value::String(gcode_sha.clone()),
                    );
                }
            }
            let material = input.get("material").and_then(|v| v.as_str()).unwrap_or("");
            let thickness =
                parse_float(input.get("thickness_mm"), "thickness_mm", 3.0).unwrap_or(3.0);
            let air_notice = artifacts
                .get("air_assist_notice")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let mut confirmation_snapshot =
                if !gcode_materializing && !gcode_name.is_empty() && !gcode_sha.is_empty() {
                    serde_json::json!({
                        "gcode_file": gcode_name,
                        "gcode_sha256": gcode_sha,
                        "material": material,
                        "thickness_mm": thickness,
                    })
                } else {
                    serde_json::Value::Null
                };
            if let (Some(notice), Some(snap)) =
                (air_notice.as_ref(), confirmation_snapshot.as_object_mut())
            {
                snap.insert("air_assist_notice".into(), serde_json::json!(notice));
            }
            if let (Some(binding), Some(snap)) = (
                artifacts.get("machine_binding").cloned(),
                confirmation_snapshot.as_object_mut(),
            ) {
                snap.insert("machine_binding".into(), binding);
            }

            let explicit_id = requested_id.is_some();
            let workflow_id = requested_id.unwrap_or_else(next_workflow_id);
            let now = unix_seconds();
            let mut record = serde_json::json!({
                "workflow_id": workflow_id,
                "status": "preview_ready",
                "draft": ctx.draft_opts.is_draft,
                "source_type": object.get("source_type").and_then(|value| value.as_str()).unwrap_or(
                    if route == "/api/text-task/generate" { "text" } else { "image" }
                ),
                "input": input,
                "artifacts": artifacts,
                "confirmation_snapshot": confirmation_snapshot,
                "origin": origin,
                "next_actions": ["status", "cancel", "confirm_send"],
                "created_at": now,
                "updated_at": now
            });
            ensure_workflow_display_name(&mut record);
            if let (Some(notice), Some(map)) = (air_notice, record.as_object_mut()) {
                map.insert("air_assist_notice".into(), serde_json::json!(notice));
            }
            let stored = laser_runtime::StoredRecord {
                kind: laser_runtime::RecordKind::Workflow,
                id: workflow_id,
                status: Some("preview_ready".into()),
                payload: record,
            };
            match commit_preview_record(
                store,
                &stored,
                PreviewCommitContext {
                    jobs,
                    reservations,
                    materializer: ctx.materializer,
                    twin_bundle_cache: ctx.twin_bundle_cache,
                    generated_root: ctx.generated_root,
                    upload_root: ctx.upload_root,
                    explicit_id,
                    draft_opts: ctx.draft_opts,
                    pending_commit: ctx.pending_commit,
                },
            ) {
                Ok(committed) => http_json(200, success(committed)),
                Err((status, body)) => http_json(status, body),
            }
        }
        "status" => {
            let Some(workflow_id) = requested_id else {
                return http_json(400, failure("workflow_id 不能为空", None));
            };
            match store.get(laser_runtime::RecordKind::Workflow, &workflow_id) {
                Ok(Some(mut stored)) => {
                    crate::jobs::project_launch_progress(
                        &mut stored.payload,
                        jobs,
                        &workflow_id,
                        ctx.launch_view,
                    );
                    apply_dry_run_resume_visibility(&mut stored.payload, ctx.dry_run_active);
                    ensure_workflow_display_name(&mut stored.payload);
                    ensure_workflow_artifact_origin(&mut stored.payload);
                    http_json(200, success(stored.payload))
                }
                Ok(None) => match store.get(laser_runtime::RecordKind::Calibration, &workflow_id) {
                    Ok(Some(mut stored)) => {
                        crate::jobs::project_launch_progress(
                            &mut stored.payload,
                            jobs,
                            &workflow_id,
                            ctx.launch_view,
                        );
                        apply_dry_run_resume_visibility(&mut stored.payload, ctx.dry_run_active);
                        http_json(200, success(stored.payload))
                    }
                    Ok(None) => {
                        if ctx.launch_view.is_none()
                            && let Ok(guard) = jobs.lock()
                            && let Some(job) = guard.get(&workflow_id)
                        {
                            let mut payload = serde_json::json!({
                                "workflow_id": workflow_id,
                                "status": "sending",
                                "send_result": job.live_send_result(),
                            });
                            enrich_progress_timing(&mut payload);
                            return http_json(200, success(payload));
                        }
                        http_json(404, failure("未找到 workflow", None))
                    }
                    Err(_) => http_json(500, failure("读取 workflow 失败", None)),
                },
                Err(_) => http_json(500, failure("读取 workflow 失败", None)),
            }
        }
        "cancel" => {
            let Some(workflow_id) = requested_id else {
                return http_json(400, failure("workflow_id 不能为空", None));
            };
            let transition = record_transition_guard_for(&workflow_id);
            // 发送线程在 G4 P0 同步 ACK + Idle 双确认后持同一把 transition 锁写入 completed；
            // 只要记录已是 completed（即便 active_jobs 移除尚未执行完），绝不将其篡改为 cancelled。
            let existing = [
                laser_runtime::RecordKind::Workflow,
                laser_runtime::RecordKind::Calibration,
            ]
            .into_iter()
            .find_map(|kind| store.get(kind, &workflow_id).ok().flatten());
            if existing.as_ref().is_some_and(|stored| {
                stored
                    .status
                    .as_deref()
                    .or_else(|| stored.payload.get("status").and_then(|v| v.as_str()))
                    == Some("completed")
            }) {
                return cancel_completed_rejected();
            }
            // 安全铁律：一旦确认非 completed，无论后续落库是否报错都必须先置位取消令牌并在锁外发 FeedHold 停机。
            let (signalled, job_to_hold) =
                mark_job_cancelled_in_memory(jobs, reservations, &workflow_id);
            let now = unix_seconds() as f64;
            let response = match store.set_status(
                laser_runtime::RecordKind::Workflow,
                &workflow_id,
                "cancelled",
                now,
            ) {
                Ok(true) => match store.get(laser_runtime::RecordKind::Workflow, &workflow_id) {
                    Ok(Some(mut stored)) => {
                        apply_dry_run_resume_visibility(&mut stored.payload, ctx.dry_run_active);
                        ensure_workflow_display_name(&mut stored.payload);
                        ensure_workflow_artifact_origin(&mut stored.payload);
                        http_json(200, success(stored.payload))
                    }
                    _ => http_json(500, failure("读取 workflow 失败", None)),
                },
                Ok(false) => match store.set_status(
                    laser_runtime::RecordKind::Calibration,
                    &workflow_id,
                    "cancelled",
                    now,
                ) {
                    Ok(true) => {
                        match store.get(laser_runtime::RecordKind::Calibration, &workflow_id) {
                            Ok(Some(stored)) => http_json(200, success(stored.payload)),
                            _ => http_json(500, failure("读取标定任务失败", None)),
                        }
                    }
                    Ok(false) => {
                        if signalled {
                            http_json(
                                200,
                                success(serde_json::json!({
                                    "workflow_id": workflow_id,
                                    "status": "cancelled"
                                })),
                            )
                        } else {
                            http_json(404, failure("未找到 workflow", None))
                        }
                    }
                    Err(_) => http_json(500, failure("取消 workflow 失败", None)),
                },
                Err(_) => http_json(500, failure("取消 workflow 失败", None)),
            };
            drop(transition);
            flush_cancel_feed_hold(job_to_hold);
            response
        }
        "resume" => {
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
            let cancel_epoch_before = current_cancel_epoch(reservations, &workflow_id);
            let Some(mut stored) =
                (match store.get(laser_runtime::RecordKind::Workflow, &workflow_id) {
                    Ok(value) => value,
                    Err(_) => return http_json(500, failure("读取 workflow 失败", None)),
                })
            else {
                return http_json(404, failure("未找到 workflow", None));
            };
            let validate_resume_record =
                |rec: &laser_runtime::StoredRecord| -> Result<usize, (u16, serde_json::Value)> {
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
                    if !ctx.dry_run_active
                        && crate::process_trace::current_bench_state()
                            == crate::process_trace::BenchHeaderState::Valid(
                                crate::process_trace::BenchTraceSource::Dryrun,
                            )
                    {
                        return Err(
                            crate::access::BenchMotionRejection::DryRunRequired.into_http_error()
                        );
                    }
                    if send_result.get("dry_run").and_then(|v| v.as_bool()) == Some(true)
                        && !ctx.dry_run_active
                    {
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
                };
            if let Err((status, body)) = validate_resume_record(&stored) {
                return http_json(status, body);
            }

            let launch_id = object.get("_launch_id").and_then(|v| v.as_str());
            let _launch_guard = match reserve_workflow_launch_with_launch_id(
                jobs,
                reservations,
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
                    let fresh_line = match validate_resume_record(&fresh) {
                        Ok(line) => line,
                        Err((status, body)) => return http_json(status, body),
                    };
                    stored = fresh;
                    fresh_line
                }
                _ => return http_json(500, failure("读取 workflow 失败", None)),
            };
            let (preflight, gcode_sha, _) = match build_send_preflight(&stored.payload, send_roots)
            {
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
                match launch(&workflow_id, gcode_path, &gcode_sha, &resume_object) {
                    Ok(value) => value,
                    Err((status, body)) => return http_json(status, body),
                };
            ensure_workflow_display_name(&mut response_payload);
            ensure_workflow_artifact_origin(&mut response_payload);
            http_json(200, success(response_payload))
        }
        "confirm_send" | "send" => {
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
            };
            let cancel_epoch_before = current_cancel_epoch(reservations, &workflow_id);
            match store.get(laser_runtime::RecordKind::Workflow, &workflow_id) {
                Ok(Some(mut stored)) => {
                    let has_frozen_snapshot = |obj: Option<&serde_json::Value>| -> bool {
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
                            .is_some_and(|sha| {
                                sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())
                            });
                        has_file && has_sha
                    };
                    let has_gcode =
                        has_frozen_snapshot(stored.payload.get("confirmation_snapshot"))
                            || has_frozen_snapshot(stored.payload.get("artifacts"));
                    if !has_gcode {
                        return http_json(
                            400,
                            failure(
                                "当前 workflow 没有有效的冻结 G-code 快照（缺少文件或 64 位 SHA-256 指纹），请重新预览生成",
                                Some(
                                    serde_json::json!({"error_code": "confirmation_snapshot_missing"}),
                                ),
                            ),
                        );
                    }
                    if let Err(error) = validate_material_safety_in_payload(&stored.payload) {
                        return http_json(
                            400,
                            failure(
                                error,
                                Some(serde_json::json!({"error_code": "material_safety_blocked"})),
                            ),
                        );
                    }

                    let current_status = stored
                        .status
                        .as_deref()
                        .or_else(|| stored.payload.get("status").and_then(|v| v.as_str()));
                    if let Some(reason) = workflow_send_blocked_reason(current_status) {
                        return http_json(
                            400,
                            failure(
                                reason,
                                Some(serde_json::json!({"error_code": "workflow_not_sendable"})),
                            ),
                        );
                    }
                    // `_launch_guard` 必须先于 `promotion_guard` 声明：任一发送前门禁失败返回时，
                    // 先在 `_launch_guard` 仍持有的受保护窗口内由 `promotion_guard` 回滚草稿，再释放 `_launch_guard`。
                    let launch_id = object.get("_launch_id").and_then(|v| v.as_str());
                    let _launch_guard;
                    let mut promotion_guard =
                        DraftPromotionRollbackGuard::disarmed(store, &workflow_id);
                    {
                        let _transition = record_transition_guard_for(&workflow_id);
                        _launch_guard = match reserve_workflow_launch_with_launch_id(
                            jobs,
                            reservations,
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
                                        Some(
                                            serde_json::json!({"error_code": "workflow_cancelled"}),
                                        ),
                                    ),
                                );
                            }
                            Err(ReserveLaunchError::Voided) => {
                                let (status, body) = launch_voided_error();
                                return http_json(status, body);
                            }
                        };
                        match store.get(laser_runtime::RecordKind::Workflow, &workflow_id) {
                            Ok(Some(mut fresh)) => {
                                let fresh_has_gcode =
                                    has_frozen_snapshot(fresh.payload.get("confirmation_snapshot"))
                                        || has_frozen_snapshot(fresh.payload.get("artifacts"));
                                if !fresh_has_gcode {
                                    return http_json(
                                        400,
                                        failure(
                                            "当前 workflow 没有有效的冻结 G-code 快照（缺少文件或 64 位 SHA-256 指纹），请重新预览生成",
                                            Some(
                                                serde_json::json!({"error_code": "confirmation_snapshot_missing"}),
                                            ),
                                        ),
                                    );
                                }
                                if let Err(error) =
                                    validate_material_safety_in_payload(&fresh.payload)
                                {
                                    return http_json(
                                        400,
                                        failure(
                                            error,
                                            Some(
                                                serde_json::json!({"error_code": "material_safety_blocked"}),
                                            ),
                                        ),
                                    );
                                }
                                let fresh_status = fresh.status.as_deref().or_else(|| {
                                    fresh.payload.get("status").and_then(|v| v.as_str())
                                });
                                if let Some(reason) = workflow_send_blocked_reason(fresh_status) {
                                    return http_json(
                                        400,
                                        failure(
                                            reason,
                                            Some(
                                                serde_json::json!({"error_code": "workflow_not_sendable"}),
                                            ),
                                        ),
                                    );
                                }
                                // 用户确认开刻时在分片锁与启动预约下把草稿原子转正，随后继续走全部既有门禁与物理 SHA-256 重算；
                                // 若后续未真正启动发送且非 202 等待审批，由 `promotion_guard` 自动恢复草稿。
                                if laser_runtime::store::is_workflow_draft(&fresh.payload) {
                                    let promoted_now = unix_seconds();
                                    if let Some(map) = fresh.payload.as_object_mut() {
                                        map.insert("draft".into(), serde_json::json!(false));
                                        map.insert(
                                            "promoted_at".into(),
                                            serde_json::json!(promoted_now),
                                        );
                                        map.insert(
                                            "updated_at".into(),
                                            serde_json::json!(promoted_now),
                                        );
                                    }
                                    ensure_workflow_display_name(&mut fresh.payload);
                                    if store.put(&fresh).is_err() {
                                        return http_json(
                                            500,
                                            failure(
                                                "草稿转正保存失败，未启动发送",
                                                Some(
                                                    serde_json::json!({"error_code": "workflow_persist_failed"}),
                                                ),
                                            ),
                                        );
                                    }
                                    promotion_guard.arm(promoted_now);
                                }
                                stored = fresh;
                            }
                            Ok(None) => return http_json(404, failure("未找到 workflow", None)),
                            Err(_) => return http_json(500, failure("读取 workflow 失败", None)),
                        }
                    }
                    let (preflight, gcode_sha, _) =
                        match build_send_preflight(&stored.payload, send_roots) {
                            Ok(value) => value,
                            Err(error) => {
                                return http_json(
                                    400,
                                    failure(
                                        format!("发送安全门禁未通过: {error}"),
                                        Some(
                                            serde_json::json!({"error_code": "send_gate_rejected"}),
                                        ),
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
                    if let Ok(send_spec) = requested_spec
                        && let Err((status, body)) =
                            (ctx.verify_machine_binding)(&stored.payload, send_spec)
                    {
                        return http_json(status, body);
                    }

                    let gcode_path = preflight.gcode_path.clone().unwrap_or_default();
                    let mut send_object = object.clone();
                    crate::materials::attach_preview_machine_binding(
                        &mut send_object,
                        &stored.payload,
                    );
                    let air_policy = crate::send::workflow_air_gate_policy(Some(&stored.payload));
                    send_object.insert(
                        "_air_gate_policy".into(),
                        serde_json::Value::String(air_policy.as_internal_tag().into()),
                    );
                    let mut response_payload =
                        match launch(&workflow_id, gcode_path, &gcode_sha, &send_object) {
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
                Ok(None) => http_json(404, failure("未找到 workflow", None)),
                Err(_) => http_json(500, failure("读取 workflow 失败", None)),
            }
        }
        _ => http_json(400, failure("未知 workflow action", None)),
    }
}
