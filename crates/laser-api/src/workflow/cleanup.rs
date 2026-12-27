use super::store::record_transition_guard_for;
use crate::{ActiveJobs, ApiService, LaunchReservations, failure, unix_seconds};

impl ApiService {
    /// 清理超过默认保留时长（24 小时）或超出数量上限的未发送草稿及其未被引用的生成产物文件。
    pub fn prune_expired_drafts(&self) -> usize {
        self.prune_expired_drafts_at(
            unix_seconds(),
            laser_runtime::store::DRAFT_TTL_SECS,
            laser_runtime::store::MAX_RETAINED_DRAFTS,
        )
    }

    /// 按指定时间与配额清理未发送草稿及其未被引用的生成产物文件（供启动维护与测试确定性调用）。
    pub fn prune_expired_drafts_at(
        &self,
        now_unix: u64,
        max_age_secs: u64,
        max_keep: usize,
    ) -> usize {
        self.with_effective_store(|store| {
            prune_expired_drafts_with_store(
                store,
                &DraftPruneContext {
                    jobs: &self.active_jobs,
                    reservations: &self.launching_workflows,
                    materializer: &self.gcode_materializer,
                    twin_bundle_cache: &self.twin_bundle_cache,
                    generated_root: self.generated_root.as_deref(),
                    upload_root: self.upload_root.as_deref(),
                },
                now_unix,
                max_age_secs,
                max_keep,
                None,
            )
        })
    }
}

/// 校验目标 `draft_id` 是否满足可被草稿替换的全部条件：
/// 状态是 `preview_ready`、本身是草稿、且没在发送也没在启动。
pub(crate) fn validate_replaceable_draft(
    store: &dyn laser_runtime::RuntimeStore,
    jobs: &ActiveJobs,
    reservations: &LaunchReservations,
    draft_id: &str,
) -> Result<(), (u16, serde_json::Value)> {
    let busy_in_ram = jobs
        .lock()
        .map(|g| g.contains_key(draft_id))
        .unwrap_or(true)
        || reservations
            .lock()
            .map(|r| r.active.contains_key(draft_id))
            .unwrap_or(true);
    if busy_in_ram {
        return Err((
            409,
            failure(
                format!("草稿 {draft_id} 正在启动或发送中，禁止替换"),
                Some(serde_json::json!({"error_code": "device_busy"})),
            ),
        ));
    }
    match store.get(laser_runtime::RecordKind::Workflow, draft_id) {
        Ok(Some(existing)) => {
            let st = existing
                .status
                .as_deref()
                .filter(|s| !s.is_empty())
                .or_else(|| existing.payload.get("status").and_then(|v| v.as_str()))
                .unwrap_or("");
            if matches!(st, "sending" | "running" | "preparing" | "processing") {
                return Err((
                    409,
                    failure(
                        format!("草稿 {draft_id} 正在发送中，禁止替换"),
                        Some(serde_json::json!({"error_code": "device_busy"})),
                    ),
                ));
            }
            let is_draft = laser_runtime::store::is_workflow_draft(&existing.payload);
            if st != "preview_ready" || !is_draft {
                let msg = if !is_draft {
                    format!("workflow {draft_id} 不是未发送草稿（状态 {st}），禁止替换")
                } else {
                    format!("草稿 {draft_id} 当前状态为 {st}，禁止替换")
                };
                return Err((
                    409,
                    failure(
                        msg,
                        Some(serde_json::json!({"error_code": "workflow_id_conflict"})),
                    ),
                ));
            }
            Ok(())
        }
        Ok(None) => match store.get(laser_runtime::RecordKind::Calibration, draft_id) {
            Ok(Some(_)) => Err((
                409,
                failure(
                    format!("记录 {draft_id} 是标定记录而非草稿，禁止替换"),
                    Some(serde_json::json!({"error_code": "workflow_id_conflict"})),
                ),
            )),
            Ok(None) => Err((
                404,
                failure(
                    format!("待替换的草稿 {draft_id} 不存在或已被替换"),
                    Some(serde_json::json!({"error_code": "draft_not_found"})),
                ),
            )),
            Err(_) => Err((
                500,
                failure(
                    "检查待替换草稿状态失败",
                    Some(serde_json::json!({"error_code": "store_error"})),
                ),
            )),
        },
        Err(_) => Err((
            500,
            failure(
                "检查待替换草稿状态失败",
                Some(serde_json::json!({"error_code": "store_error"})),
            ),
        )),
    }
}

/// 收集一条草稿记录自身登记在 `artifacts` 中、且允许在替换/过期清理时删除的生成文件名。
/// 排除用户上传输入（如 `source_type="gcode"` 的 `gcode_file`）以及全部内容寻址/共享缓存文件。
pub(crate) fn collect_cleanable_draft_artifact_files(payload: &serde_json::Value) -> Vec<String> {
    let source_type = payload
        .get("source_type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let Some(artifacts) = payload
        .get("artifacts")
        .and_then(serde_json::Value::as_object)
    else {
        return Vec::new();
    };
    let mut keys: Vec<&str> = vec![
        "image_file",
        "path_preview_file",
        "scene_file",
        "raster_image_file",
    ];
    if source_type != "gcode" {
        keys.insert(0, "gcode_file");
    }
    let mut out = Vec::new();
    for key in keys {
        let Some(raw) = artifacts.get(key).and_then(serde_json::Value::as_str) else {
            continue;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
            continue;
        }
        // 只接受单层相对文件名，拒绝任何目录分隔符或穿越组件
        if trimmed.contains('/') || trimmed.contains('\\') {
            continue;
        }
        let mut comps = std::path::Path::new(trimmed).components();
        let is_plain_file =
            matches!(comps.next(), Some(std::path::Component::Normal(_))) && comps.next().is_none();
        if !is_plain_file {
            continue;
        }
        if crate::files::is_content_addressed_or_shared_cache_file(trimmed) {
            continue;
        }
        if !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

/// 在不持有状态转移锁的情况下，批量清理已删除草稿登记在 `generated_root` 内且不再被任何存活记录引用的产物文件。
///
/// 并发窗口说明（审稿第 6/7 条）：只读引用扫描 `find_referenced_artifact_names` 与 `remove_file` 之间存在极短窗口，
/// 但这是安全的：① 新预览均使用单调递增/纳秒级独立文件名且内容寻址缓存永不参与删除，不会被新预览撞名复用；
/// ② 即便极端情况下并发读取/派生/过程记录附件遇到文件被删，所有发送、走边框与对位门禁都会重读物理文件并校验 SHA-256，
/// 缺文件直接拒绝且绝不出光，过程记录附件本身为尽力记录且失败可容忍。
pub(crate) fn cleanup_unreferenced_draft_files_batch(
    store: &dyn laser_runtime::RuntimeStore,
    generated_root: Option<&std::path::Path>,
    upload_root: Option<&std::path::Path>,
    payloads: &[&serde_json::Value],
) -> usize {
    let Some(gen_root) = generated_root else {
        return 0;
    };
    let mut candidates = Vec::new();
    for payload in payloads {
        for name in collect_cleanable_draft_artifact_files(payload) {
            if !candidates.contains(&name) {
                candidates.push(name);
            }
        }
    }
    if candidates.is_empty() {
        return 0;
    }
    // 任一查询失败时保守不删，避免误删仍在被其他记录引用的刀路或预览图
    let Ok(referenced) = store.find_referenced_artifact_names(&candidates) else {
        return 0;
    };
    let Ok(canonical_gen) = std::fs::canonicalize(gen_root) else {
        return 0;
    };
    let canonical_upload = upload_root.and_then(|up| std::fs::canonicalize(up).ok());
    let mut removed = 0usize;
    for name in candidates {
        if referenced.contains(&name) {
            continue;
        }
        let path = gen_root.join(&name);
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            continue;
        }
        let Ok(canonical_target) = std::fs::canonicalize(&path) else {
            continue;
        };
        if canonical_target.parent() != Some(canonical_gen.as_path())
            || !canonical_target.starts_with(&canonical_gen)
        {
            continue;
        }
        if let Some(ref up_root) = canonical_upload
            && up_root != &canonical_gen
            && canonical_target.starts_with(up_root)
        {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

pub(crate) fn cleanup_unreferenced_draft_files(
    store: &dyn laser_runtime::RuntimeStore,
    generated_root: Option<&std::path::Path>,
    upload_root: Option<&std::path::Path>,
    payload: &serde_json::Value,
) -> usize {
    cleanup_unreferenced_draft_files_batch(store, generated_root, upload_root, &[payload])
}

pub(crate) struct DraftPruneContext<'a> {
    pub(crate) jobs: &'a ActiveJobs,
    pub(crate) reservations: &'a LaunchReservations,
    pub(crate) materializer: &'a crate::gcode_materializer::GcodeMaterializer,
    pub(crate) twin_bundle_cache: &'a crate::twin_bundle_cache::TwinBundleCache,
    pub(crate) generated_root: Option<&'a std::path::Path>,
    pub(crate) upload_root: Option<&'a std::path::Path>,
}

/// 按时间与保留上限逐条加分片锁安全清理被丢下的未发送草稿及其未被引用的生成产物文件。
pub(crate) fn prune_expired_drafts_with_store(
    store: &dyn laser_runtime::RuntimeStore,
    ctx: &DraftPruneContext<'_>,
    now_unix: u64,
    max_age_secs: u64,
    max_keep: usize,
    keep_id: Option<&str>,
) -> usize {
    let cutoff_unix = now_unix.saturating_sub(max_age_secs) as f64;
    let mut exclude_ids: Vec<String> = Vec::new();
    if let Some(id) = keep_id {
        exclude_ids.push(id.to_owned());
    }
    if let Ok(guard) = ctx.jobs.lock() {
        exclude_ids.extend(guard.keys().cloned());
    }
    if let Ok(guard) = ctx.reservations.lock() {
        exclude_ids.extend(guard.active.keys().cloned());
    }
    let effective_max_keep = if keep_id.is_some() {
        max_keep.saturating_sub(1)
    } else {
        max_keep
    };
    let Ok(candidates) =
        store.list_prunable_draft_ids(cutoff_unix, effective_max_keep, &exclude_ids)
    else {
        return 0;
    };
    if candidates.is_empty() {
        return 0;
    }
    let mut deleted = Vec::new();
    for draft_id in candidates {
        let transition = record_transition_guard_for(&draft_id);
        let busy = ctx
            .jobs
            .lock()
            .map(|g| g.contains_key(&draft_id))
            .unwrap_or(true)
            || ctx
                .reservations
                .lock()
                .map(|r| r.active.contains_key(&draft_id))
                .unwrap_or(true);
        if busy {
            drop(transition);
            continue;
        }
        if let Ok(Some(removed_rec)) = store.delete_draft_if_eligible(&draft_id, None) {
            ctx.materializer
                .cancel_workflow(&draft_id, ctx.twin_bundle_cache);
            drop(transition);
            deleted.push(removed_rec);
        } else {
            drop(transition);
        }
    }
    let count = deleted.len();
    let payload_refs: Vec<&serde_json::Value> = deleted.iter().map(|rec| &rec.payload).collect();
    cleanup_unreferenced_draft_files_batch(
        store,
        ctx.generated_root,
        ctx.upload_root,
        &payload_refs,
    );
    count
}

pub(crate) fn preview_workflow_id_conflict(
    store: &dyn laser_runtime::RuntimeStore,
    jobs: &ActiveJobs,
    reservations: &LaunchReservations,
    workflow_id: &str,
) -> Option<(u16, String, &'static str)> {
    let busy_in_ram = jobs
        .lock()
        .map(|g| g.contains_key(workflow_id))
        .unwrap_or(true)
        || reservations
            .lock()
            .map(|r| r.active.contains_key(workflow_id))
            .unwrap_or(true);
    if busy_in_ram {
        return Some((
            409,
            format!("workflow {workflow_id} 正在启动或发送中，禁止预览覆盖"),
            "device_busy",
        ));
    }
    for kind in [
        laser_runtime::RecordKind::Workflow,
        laser_runtime::RecordKind::Calibration,
    ] {
        match store.get(kind, workflow_id) {
            Ok(Some(existing)) => {
                let st = existing
                    .status
                    .as_deref()
                    .or_else(|| existing.payload.get("status").and_then(|v| v.as_str()))
                    .unwrap_or("");
                if matches!(st, "sending" | "running" | "preparing" | "processing") {
                    return Some((
                        409,
                        format!("workflow {workflow_id} 正在发送中，禁止预览覆盖"),
                        "device_busy",
                    ));
                }
                return Some((
                    409,
                    format!("workflow {workflow_id} 已存在（状态 {st}），请使用新 ID 创建预览"),
                    "workflow_id_conflict",
                ));
            }
            Ok(None) => {}
            Err(_) => {
                return Some((500, "检查 workflow_id 是否已存在失败".into(), "store_error"));
            }
        }
    }
    None
}
