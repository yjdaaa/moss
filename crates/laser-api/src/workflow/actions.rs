use super::WorkflowStoreRequestContext;
use super::cleanup::{DraftPruneContext, prune_expired_drafts_with_store};
use super::draft::{
    PreviewCommitContext, commit_preview_record, ensure_workflow_artifact_origin,
    ensure_workflow_display_name,
};
use super::preflight::cancel_completed_rejected;
use super::recent::{
    DEFAULT_RECENT_WORKFLOWS_LIMIT, apply_dry_run_resume_visibility, describe_workflow_status,
    is_workflow_result_unknown, parse_recent_workflow_query, summarize_recent_workflows,
    trailing_workflow_ids_note, workflow_spoken_subject,
};
use super::store::record_transition_guard_for;
use crate::{
    enrich_progress_timing, failure, flush_cancel_feed_hold, http_json,
    mark_job_cancelled_in_memory, next_workflow_id, overlay_live_progress, parse_float,
    resolve_gcode_file, success, unix_seconds, validate_material_safety_in_payload,
};

fn build_list_status_speech(workflows: &[serde_json::Value]) -> String {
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
}

pub(super) fn handle_recent_or_list_status(
    store: &dyn laser_runtime::RuntimeStore,
    action: &str,
    object: &serde_json::Map<String, serde_json::Value>,
    ctx: WorkflowStoreRequestContext<'_>,
) -> Vec<u8> {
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
                jobs: ctx.jobs,
                reservations: ctx.reservations,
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
            overlay_live_progress(&mut record.payload, ctx.jobs, &record.id);
            apply_dry_run_resume_visibility(&mut record.payload, ctx.dry_run_active);
            ensure_workflow_display_name(&mut record.payload);
            ensure_workflow_artifact_origin(&mut record.payload);
            record.payload
        })
        .collect::<Vec<_>>();
    let speech = if action == "status" {
        build_list_status_speech(&workflows)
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
    http_json(200, success(body))
}

pub(super) fn handle_preview_action(
    store: &dyn laser_runtime::RuntimeStore,
    route: &str,
    object: &serde_json::Map<String, serde_json::Value>,
    requested_id: Option<String>,
    ctx: WorkflowStoreRequestContext<'_>,
) -> Vec<u8> {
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
        let Ok(gcode_path) = resolve_gcode_file(std::path::Path::new(&gcode_name), ctx.send_roots)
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
    let thickness = parse_float(input.get("thickness_mm"), "thickness_mm", 3.0).unwrap_or(3.0);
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
    if let (Some(notice), Some(snap)) = (air_notice.as_ref(), confirmation_snapshot.as_object_mut())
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
            jobs: ctx.jobs,
            reservations: ctx.reservations,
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

pub(super) fn handle_status_action(
    store: &dyn laser_runtime::RuntimeStore,
    requested_id: Option<String>,
    ctx: WorkflowStoreRequestContext<'_>,
) -> Vec<u8> {
    let Some(workflow_id) = requested_id else {
        return http_json(400, failure("workflow_id 不能为空", None));
    };
    match store.get(laser_runtime::RecordKind::Workflow, &workflow_id) {
        Ok(Some(mut stored)) => {
            crate::jobs::project_launch_progress(
                &mut stored.payload,
                ctx.jobs,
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
                    ctx.jobs,
                    &workflow_id,
                    ctx.launch_view,
                );
                apply_dry_run_resume_visibility(&mut stored.payload, ctx.dry_run_active);
                http_json(200, success(stored.payload))
            }
            Ok(None) => {
                if ctx.launch_view.is_none()
                    && let Ok(guard) = ctx.jobs.lock()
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

pub(super) fn handle_cancel_action(
    store: &dyn laser_runtime::RuntimeStore,
    requested_id: Option<String>,
    ctx: WorkflowStoreRequestContext<'_>,
) -> Vec<u8> {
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
        mark_job_cancelled_in_memory(ctx.jobs, ctx.reservations, &workflow_id);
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
            Ok(true) => match store.get(laser_runtime::RecordKind::Calibration, &workflow_id) {
                Ok(Some(stored)) => http_json(200, success(stored.payload)),
                _ => http_json(500, failure("读取标定任务失败", None)),
            },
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
