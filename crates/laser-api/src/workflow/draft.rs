use super::cleanup::{
    DraftPruneContext, cleanup_unreferenced_draft_files, preview_workflow_id_conflict,
    prune_expired_drafts_with_store, validate_replaceable_draft,
};
use super::store::{
    WorkflowTransitionGuard, record_transition_guard_for, record_transition_guard_for_pair,
};
use crate::{ActiveJobs, LaunchReservations, failure, unix_seconds};

pub(crate) const TEXT_DISPLAY_NAME_MAX_CHARS: usize = 20;
pub(crate) const DISPLAY_NAME_MAX_CHARS: usize = 48;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DraftOptions {
    pub(crate) is_draft: bool,
    pub(crate) replace_draft_id: Option<String>,
}

/// 解析并从请求体剥离 `draft` / `replace_draft_id` 控制字段（不进入 `record.input`）。
pub(crate) fn parse_draft_options(
    object: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<DraftOptions, (u16, serde_json::Value)> {
    let raw_draft = object.remove("draft");
    let raw_replace = object.remove("replace_draft_id");
    let is_draft = match raw_draft {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(flag)) => flag,
        Some(_) => {
            return Err((
                400,
                failure(
                    "draft 必须是布尔值 true 或 false",
                    Some(serde_json::json!({"error_code": "invalid_draft_param"})),
                ),
            ));
        }
    };
    let replace_draft_id = match raw_replace {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
                return Err((
                    400,
                    failure(
                        "replace_draft_id 必须是不含控制字符的非空字符串（≤128 字节）",
                        Some(serde_json::json!({"error_code": "invalid_replace_draft_id"})),
                    ),
                ));
            }
            if !is_draft {
                return Err((
                    400,
                    failure(
                        "只有草稿预览（draft=true）才能传 replace_draft_id",
                        Some(serde_json::json!({"error_code": "draft_required"})),
                    ),
                ));
            }
            Some(trimmed.to_owned())
        }
        Some(_) => {
            return Err((
                400,
                failure(
                    "replace_draft_id 必须是字符串",
                    Some(serde_json::json!({"error_code": "invalid_replace_draft_id"})),
                ),
            ));
        }
    };
    Ok(DraftOptions {
        is_draft,
        replace_draft_id,
    })
}

/// 解析并清洗画板预览可选名字（请求字段 `name`，兼容 `display_name`；不参与任何路径拼接）。
pub(crate) fn parse_draw_name(
    object: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<Option<String>, (u16, serde_json::Value)> {
    let raw_name = object.remove("name");
    let raw_alias = object.remove("display_name");
    let raw = match (raw_name, raw_alias) {
        (Some(serde_json::Value::Null) | None, alias) => alias,
        (name, _) => name,
    };
    match raw {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(s)) => Ok(crate::files::sanitize_display_name(
            &s,
            DISPLAY_NAME_MAX_CHARS,
        )),
        Some(_) => Err((
            400,
            failure(
                "name 必须是字符串",
                Some(serde_json::json!({"error_code": "invalid_name"})),
            ),
        )),
    }
}

/// 为任意 workflow 计算统一、安全的展示名称 `display_name`（绝不参与路径拼接）。
pub(crate) fn compute_workflow_display_name(payload: &serde_json::Value) -> String {
    let source_type = payload
        .get("source_type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    match source_type {
        "text" => {
            if let Some(text) = payload
                .pointer("/input/text")
                .and_then(serde_json::Value::as_str)
                .and_then(|s| crate::files::sanitize_display_name(s, TEXT_DISPLAY_NAME_MAX_CHARS))
            {
                return text;
            }
            let has_shapes = payload
                .pointer("/input/shapes")
                .or_else(|| payload.pointer("/artifacts/shapes"))
                .and_then(serde_json::Value::as_array)
                .is_some_and(|arr| !arr.is_empty());
            if has_shapes {
                return "图形作品".to_owned();
            }
            let has_border = payload
                .pointer("/input/border")
                .or_else(|| payload.pointer("/artifacts/border"))
                .is_some_and(|v| !v.is_null());
            if has_border {
                return "外框作品".to_owned();
            }
            "文字作品".to_owned()
        }
        "image" => {
            for candidate in [
                payload
                    .pointer("/artifacts/uploaded_image/display_name")
                    .and_then(serde_json::Value::as_str),
                payload
                    .pointer("/input/image_file")
                    .and_then(serde_json::Value::as_str),
                payload
                    .pointer("/input/image_path")
                    .and_then(serde_json::Value::as_str),
            ]
            .into_iter()
            .flatten()
            {
                if let Some(clean) =
                    crate::files::extract_upload_display_name(candidate, DISPLAY_NAME_MAX_CHARS)
                {
                    return clean;
                }
            }
            "图片作品".to_owned()
        }
        "gcode" => {
            let is_registration = payload
                .pointer("/input/registration")
                .and_then(serde_json::Value::as_bool)
                == Some(true);
            if is_registration {
                if payload
                    .get("registered_source_type")
                    .and_then(serde_json::Value::as_str)
                    == Some("draw")
                {
                    return "画板作品（对位）".to_owned();
                }
                if let Some(src_gcode) = payload
                    .pointer("/registration/source_gcode_file")
                    .and_then(serde_json::Value::as_str)
                    && !src_gcode.starts_with("text-")
                    && !src_gcode.starts_with("img-")
                    && !src_gcode.starts_with("draw-")
                    && !src_gcode.starts_with("reg-")
                    && let Some(clean) =
                        crate::files::extract_upload_display_name(src_gcode, DISPLAY_NAME_MAX_CHARS)
                {
                    return clean;
                }
                return "对位作品".to_owned();
            }
            for candidate in [
                payload
                    .pointer("/input/gcode_file")
                    .and_then(serde_json::Value::as_str),
                payload
                    .pointer("/input/gcode_path")
                    .and_then(serde_json::Value::as_str),
                payload
                    .pointer("/artifacts/gcode_file")
                    .and_then(serde_json::Value::as_str),
            ]
            .into_iter()
            .flatten()
            {
                if let Some(clean) =
                    crate::files::extract_upload_display_name(candidate, DISPLAY_NAME_MAX_CHARS)
                {
                    return clean;
                }
            }
            "G-code 作品".to_owned()
        }
        "draw" => {
            for candidate in [
                payload
                    .pointer("/input/name")
                    .and_then(serde_json::Value::as_str),
                payload
                    .pointer("/input/display_name")
                    .and_then(serde_json::Value::as_str),
            ]
            .into_iter()
            .flatten()
            {
                if let Some(clean) =
                    crate::files::sanitize_display_name(candidate, DISPLAY_NAME_MAX_CHARS)
                {
                    return clean;
                }
            }
            "画板作品".to_owned()
        }
        _ => "雕刻作品".to_owned(),
    }
}

/// 兼容历史记录：图片或画板老记录缺失 `artifacts.origin` 时按左下角 `"lower_left"` 读，不跟随文字全局设置。
pub(crate) fn ensure_workflow_artifact_origin(payload: &mut serde_json::Value) {
    let source_type = payload
        .get("source_type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if !matches!(source_type, "image" | "draw") {
        return;
    }
    let Some(artifacts) = payload
        .get_mut("artifacts")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    if !artifacts.contains_key("gcode_file") {
        return;
    }
    let has_origin = artifacts
        .get("origin")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if !has_origin {
        artifacts.insert("origin".into(), serde_json::json!("lower_left"));
    }
}

/// 确保返回给前端的 workflow 记录总是带有清洗后的顶层 `display_name`（兼容未写该字段的老记录）。
pub(crate) fn ensure_workflow_display_name(payload: &mut serde_json::Value) {
    let source_type = payload
        .get("source_type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    let existing = payload
        .get("display_name")
        .and_then(serde_json::Value::as_str)
        .and_then(|s| {
            if matches!(source_type.as_str(), "image" | "gcode") {
                crate::files::extract_upload_display_name(s, DISPLAY_NAME_MAX_CHARS)
            } else {
                crate::files::sanitize_display_name(s, DISPLAY_NAME_MAX_CHARS)
            }
        });
    let resolved = existing.unwrap_or_else(|| compute_workflow_display_name(payload));
    if let Some(map) = payload.as_object_mut() {
        map.insert("display_name".into(), serde_json::Value::String(resolved));
    }
}

pub(crate) struct PendingMaterializationCommit<'a> {
    pub(crate) materializer: &'a crate::gcode_materializer::GcodeMaterializer,
    pub(crate) job: Option<crate::gcode_materializer::PendingGcodeJob>,
    pub(crate) target: crate::gcode_materializer::MaterializeStoreTarget,
}

impl Drop for PendingMaterializationCommit<'_> {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            self.target
                .twin_bundle_cache
                .remove_pending(&job.gcode_file);
        }
    }
}

pub(crate) struct PreviewCommitContext<'a> {
    pub(crate) jobs: &'a ActiveJobs,
    pub(crate) reservations: &'a LaunchReservations,
    pub(crate) materializer: &'a crate::gcode_materializer::GcodeMaterializer,
    pub(crate) twin_bundle_cache: &'a crate::twin_bundle_cache::TwinBundleCache,
    pub(crate) generated_root: Option<&'a std::path::Path>,
    pub(crate) upload_root: Option<&'a std::path::Path>,
    pub(crate) explicit_id: bool,
    pub(crate) draft_opts: &'a DraftOptions,
    pub(crate) pending_commit: Option<PendingMaterializationCommit<'a>>,
}

/// 预览落库统一提交入口（文字、图片、G-code、画板共用）：
/// - 替换草稿时按升序分片锁同时锁住 `(old_id, new_id)`，防并发替换与开刻竞争，并在存储层事务内原子插新删旧；
/// - 任何冲突或保存失败都会撤销延迟物化槽并清理本次刚生成的孤儿文件；
/// - 替换成功后锁外清理旧草稿未被引用的生成文件；新建草稿后顺手清理过期/超额的废弃草稿。
pub(crate) fn commit_preview_record(
    store: &dyn laser_runtime::RuntimeStore,
    stored: &laser_runtime::StoredRecord,
    mut ctx: PreviewCommitContext<'_>,
) -> Result<serde_json::Value, (u16, serde_json::Value)> {
    let transition = match ctx.draft_opts.replace_draft_id.as_deref() {
        Some(old_id) => record_transition_guard_for_pair(old_id, &stored.id),
        None => record_transition_guard_for(&stored.id),
    };
    if ctx.explicit_id
        && let Some((status, msg, code)) =
            preview_workflow_id_conflict(store, ctx.jobs, ctx.reservations, &stored.id)
    {
        drop(transition);
        drop(ctx.pending_commit);
        cleanup_unreferenced_draft_files(
            store,
            ctx.generated_root,
            ctx.upload_root,
            &stored.payload,
        );
        return Err((
            status,
            failure(msg, Some(serde_json::json!({"error_code": code}))),
        ));
    }
    if let Some(old_id) = ctx.draft_opts.replace_draft_id.as_deref()
        && let Err(err) = validate_replaceable_draft(store, ctx.jobs, ctx.reservations, old_id)
    {
        drop(transition);
        drop(ctx.pending_commit);
        cleanup_unreferenced_draft_files(
            store,
            ctx.generated_root,
            ctx.upload_root,
            &stored.payload,
        );
        return Err(err);
    }
    // 两阶段提交：在持分片锁时先于存储写入预占物化槽，消除“已落库但槽未登记”窗口
    let reserved = if let Some(commit) = ctx.pending_commit.as_mut()
        && let Some(job) = commit.job.take()
    {
        let slot = commit
            .materializer
            .reserve_slot(stored.id.clone(), job.gcode_file.clone());
        Some((commit.materializer, slot, job, commit.target.clone()))
    } else {
        None
    };

    let abort_new = |reserved: Option<(
        &crate::gcode_materializer::GcodeMaterializer,
        std::sync::Arc<crate::gcode_materializer::MaterializationSlot>,
        crate::gcode_materializer::PendingGcodeJob,
        crate::gcode_materializer::MaterializeStoreTarget,
    )>,
                     transition: WorkflowTransitionGuard,
                     pending_commit: Option<PendingMaterializationCommit<'_>>| {
        if let Some((materializer, slot, _job, target)) = reserved {
            materializer.abort_reserved(&slot, &target.twin_bundle_cache);
        }
        drop(transition);
        drop(pending_commit);
        cleanup_unreferenced_draft_files(
            store,
            ctx.generated_root,
            ctx.upload_root,
            &stored.payload,
        );
    };

    let replaced_old = if let Some(old_id) = ctx.draft_opts.replace_draft_id.as_deref() {
        match store.replace_draft(old_id, stored) {
            Ok(laser_runtime::store::ReplaceDraftOutcome::Replaced(old)) => {
                ctx.materializer
                    .cancel_workflow(old_id, ctx.twin_bundle_cache);
                Some(old)
            }
            Ok(laser_runtime::store::ReplaceDraftOutcome::NotFound) => {
                abort_new(reserved, transition, ctx.pending_commit);
                return Err((
                    404,
                    failure(
                        format!("待替换的草稿 {old_id} 不存在或已被替换"),
                        Some(serde_json::json!({"error_code": "draft_not_found"})),
                    ),
                ));
            }
            Ok(laser_runtime::store::ReplaceDraftOutcome::NotReplaceable { status, is_draft }) => {
                abort_new(reserved, transition, ctx.pending_commit);
                if matches!(
                    status.as_str(),
                    "sending" | "running" | "preparing" | "processing"
                ) {
                    return Err((
                        409,
                        failure(
                            format!("草稿 {old_id} 正在发送中，禁止替换"),
                            Some(serde_json::json!({"error_code": "device_busy"})),
                        ),
                    ));
                }
                let msg = if !is_draft {
                    format!("workflow {old_id} 不是未发送草稿（状态 {status}），禁止替换")
                } else {
                    format!("草稿 {old_id} 当前状态为 {status}，禁止替换")
                };
                return Err((
                    409,
                    failure(
                        msg,
                        Some(serde_json::json!({"error_code": "workflow_id_conflict"})),
                    ),
                ));
            }
            Err(_) => {
                abort_new(reserved, transition, ctx.pending_commit);
                return Err((500, failure("替换草稿保存失败", None)));
            }
        }
    } else {
        if store.put(stored).is_err() {
            abort_new(reserved, transition, ctx.pending_commit);
            return Err((500, failure("保存 workflow 失败", None)));
        }
        None
    };

    drop(transition);
    if let Some((materializer, slot, job, target)) = reserved {
        materializer.enqueue_reserved(slot, job, target);
    }
    let mut response = stored.payload.clone();
    if let Some(old_record) = replaced_old {
        if let Some(map) = response.as_object_mut() {
            map.insert(
                "replaced_draft_id".into(),
                serde_json::Value::String(old_record.id.clone()),
            );
        }
        cleanup_unreferenced_draft_files(
            store,
            ctx.generated_root,
            ctx.upload_root,
            &old_record.payload,
        );
    }
    if ctx.draft_opts.is_draft {
        let now_unix = unix_seconds();
        let periodic_due = store
            .claim_draft_prune_window(now_unix, laser_runtime::store::DRAFT_PRUNE_INTERVAL_SECS);
        let over_quota = ctx.draft_opts.replace_draft_id.is_none()
            && store.count_prunable_drafts().unwrap_or(0)
                > laser_runtime::store::MAX_RETAINED_DRAFTS;
        if periodic_due || over_quota {
            prune_expired_drafts_with_store(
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
                Some(&stored.id),
            );
        }
    }
    Ok(response)
}
