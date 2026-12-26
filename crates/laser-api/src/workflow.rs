use super::*;

impl ApiService {
    /// 在持久化 `RuntimeStore` 或内存兼容表上统一执行读写操作，消除双轨分支。
    pub(crate) fn with_effective_store<R>(
        &self,
        f: impl FnOnce(&dyn laser_runtime::RuntimeStore) -> R,
    ) -> R {
        if let Some(store) = self.store.as_deref() {
            f(store)
        } else {
            let fallback = LegacyMapStore {
                workflows: &self.workflows,
                calibrations: &self.calibrations,
            };
            f(&fallback)
        }
    }

    /// 读取 workflow / 标定记录（持久化存储优先，否则内存兼容表）。调用方不得持有内存表的锁。
    pub(crate) fn load_record_payload(
        &self,
        kind: laser_runtime::RecordKind,
        id: &str,
    ) -> Option<serde_json::Value> {
        self.with_effective_store(|store| {
            store
                .get(kind, id)
                .ok()
                .flatten()
                .map(|record| record.payload)
        })
    }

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

pub(crate) const TEXT_DISPLAY_NAME_MAX_CHARS: usize = 20;
pub(crate) const DISPLAY_NAME_MAX_CHARS: usize = 48;
pub(crate) const DEFAULT_RECENT_WORKFLOWS_LIMIT: usize = 50;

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

/// 解析 `recent` 的分页与筛选条件：
/// - 使用 `status_filter` / `origin_filter` / `source_filter` 避免与 `laser_workflow_tool` 既有的 `origin`（对刀起点）/ `status` / `source_type` 撞名；
/// - `limit` 非法值（越界、非整数、字符串等）一律回退默认 50，不报 400。
pub(crate) fn parse_recent_workflow_query(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<laser_runtime::store::WorkflowQuery, (u16, serde_json::Value)> {
    let limit = object
        .get("limit")
        .and_then(serde_json::Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .filter(|&v| (1..=laser_runtime::store::RECENT_WORKFLOWS_MAX_LIMIT).contains(&v))
        .unwrap_or(DEFAULT_RECENT_WORKFLOWS_LIMIT);
    let include_drafts = match object.get("include_drafts") {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(flag)) => *flag,
        Some(_) => {
            return Err((
                400,
                failure(
                    "include_drafts 必须是布尔值 true 或 false",
                    Some(serde_json::json!({"error_code": "invalid_recent_filter"})),
                ),
            ));
        }
    };
    let parse_str_or_array = |field: &str| -> Result<Vec<String>, (u16, serde_json::Value)> {
        match object.get(field) {
            None | Some(serde_json::Value::Null) => Ok(Vec::new()),
            Some(serde_json::Value::String(s)) => {
                let trimmed = s.trim().to_ascii_lowercase();
                if trimmed.is_empty() || trimmed == "all" {
                    Ok(Vec::new())
                } else {
                    Ok(vec![trimmed])
                }
            }
            Some(serde_json::Value::Array(items)) => {
                if items.is_empty() {
                    return Err((
                        400,
                        failure(
                            format!("{field} 数组不能为空"),
                            Some(serde_json::json!({"error_code": "invalid_recent_filter"})),
                        ),
                    ));
                }
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    let Some(s) = item.as_str() else {
                        return Err((
                            400,
                            failure(
                                format!("{field} 数组的每项必须是字符串"),
                                Some(serde_json::json!({"error_code": "invalid_recent_filter"})),
                            ),
                        ));
                    };
                    let trimmed = s.trim().to_ascii_lowercase();
                    if trimmed.is_empty() {
                        return Err((
                            400,
                            failure(
                                format!("{field} 不能包含空字符串"),
                                Some(serde_json::json!({"error_code": "invalid_recent_filter"})),
                            ),
                        ));
                    }
                    out.push(trimmed);
                }
                Ok(out)
            }
            Some(_) => Err((
                400,
                failure(
                    format!("{field} 必须是字符串或字符串数组"),
                    Some(serde_json::json!({"error_code": "invalid_recent_filter"})),
                ),
            )),
        }
    };

    let raw_statuses = parse_str_or_array("status_filter")?;
    let mut statuses = Vec::new();
    for s in raw_statuses {
        if !matches!(
            s.as_str(),
            "preview_ready" | "sending" | "completed" | "cancelled" | "failed"
        ) {
            return Err((
                400,
                failure(
                    format!("不支持的 status_filter 筛选值: {s}"),
                    Some(serde_json::json!({"error_code": "invalid_recent_filter"})),
                ),
            ));
        }
        if !statuses.contains(&s) {
            statuses.push(s);
        }
    }

    let raw_origins = parse_str_or_array("origin_filter")?;
    let mut origins = Vec::new();
    for o in raw_origins {
        match o.as_str() {
            "ai" | "xiaozhi" => {
                for member in ["voice", "mcp_bridge", "gateway"] {
                    let owned = member.to_owned();
                    if !origins.contains(&owned) {
                        origins.push(owned);
                    }
                }
            }
            "desktop" | "loopback" | "lan" | "voice" | "mcp_bridge" | "gateway" | "approval" => {
                if !origins.contains(&o) {
                    origins.push(o);
                }
            }
            _ => {
                return Err((
                    400,
                    failure(
                        format!("不支持的 origin_filter 筛选值: {o}"),
                        Some(serde_json::json!({"error_code": "invalid_recent_filter"})),
                    ),
                ));
            }
        }
    }

    let raw_source_types = parse_str_or_array("source_filter")?;
    let mut source_types = Vec::new();
    for st in raw_source_types {
        if !matches!(st.as_str(), "text" | "image" | "gcode" | "draw") {
            return Err((
                400,
                failure(
                    format!("不支持的 source_filter 筛选值: {st}"),
                    Some(serde_json::json!({"error_code": "invalid_recent_filter"})),
                ),
            ));
        }
        if !source_types.contains(&st) {
            source_types.push(st);
        }
    }

    Ok(laser_runtime::store::WorkflowQuery {
        limit,
        include_drafts,
        statuses,
        origins,
        source_types,
    })
}

/// RAII 草稿转正回滚守卫：
/// 必须声明在 `_launch_guard` 之后、发送线程真正启动或返回 202 待审批前；
/// 任何失败提前返回时，Rust 按逆序先执行本守卫的 `Drop`（持分片锁把本次转正且仍为 `preview_ready` 的记录恢复成草稿并去掉 `promoted_at`），
/// 再释放 `_launch_guard`，保证恢复完成前并发的 `replace_draft_id` 与第二次 `confirm_send` 均被 `device_busy` 挡在外面。
struct DraftPromotionRollbackGuard<'a> {
    store: &'a dyn laser_runtime::RuntimeStore,
    workflow_id: &'a str,
    promoted_at: Option<u64>,
}

impl<'a> DraftPromotionRollbackGuard<'a> {
    fn disarmed(store: &'a dyn laser_runtime::RuntimeStore, workflow_id: &'a str) -> Self {
        Self {
            store,
            workflow_id,
            promoted_at: None,
        }
    }

    fn arm(&mut self, promoted_at: u64) {
        self.promoted_at = Some(promoted_at);
    }

    fn disarm(&mut self) {
        self.promoted_at = None;
    }
}

impl Drop for DraftPromotionRollbackGuard<'_> {
    fn drop(&mut self) {
        let Some(expected_promoted_at) = self.promoted_at.take() else {
            return;
        };
        let _transition = record_transition_guard_for(self.workflow_id);
        let mut latest = match self
            .store
            .get(laser_runtime::RecordKind::Workflow, self.workflow_id)
        {
            Ok(Some(record)) => record,
            Ok(None) => return,
            Err(error) => {
                laser_runtime::app_log::warn(
                    "laser-api",
                    format!(
                        "任务 {} 没开始刻，恢复草稿时读库失败: {error:?}",
                        self.workflow_id
                    ),
                );
                return;
            }
        };
        let status = latest
            .status
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| latest.payload.get("status").and_then(|v| v.as_str()))
            .unwrap_or("");
        // 连接途中被取消的也从没刻过：恢复草稿标记以便自动清理，但保持 cancelled，不能变回可发送
        let never_sent = status == "preview_ready"
            || (status == "cancelled"
                && latest
                    .payload
                    .get("send_result")
                    .is_none_or(serde_json::Value::is_null));
        let matches_this_promotion = never_sent
            && !laser_runtime::store::is_workflow_draft(&latest.payload)
            && latest
                .payload
                .get("promoted_at")
                .and_then(serde_json::Value::as_u64)
                == Some(expected_promoted_at);
        if !matches_this_promotion {
            return;
        }
        if let Some(map) = latest.payload.as_object_mut() {
            map.insert("draft".into(), serde_json::json!(true));
            map.remove("promoted_at");
            map.insert("updated_at".into(), serde_json::json!(unix_seconds()));
        }
        if let Err(error) = self.store.put(&latest) {
            laser_runtime::app_log::warn(
                "laser-api",
                format!(
                    "任务 {} 没开始刻，恢复草稿时写库失败: {error:?}",
                    self.workflow_id
                ),
            );
        }
    }
}

pub(crate) fn workflow_send_blocked_reason(status: Option<&str>) -> Option<&'static str> {
    match status {
        Some("cancelled") => Some("该 workflow 已取消，不能再发送，请重新生成预览"),
        Some("failed") => Some("该 workflow 已失败，不能再发送，请重新生成预览"),
        Some("sending") => Some("该 workflow 正在发送中，禁止重复下发"),
        Some("completed") => {
            Some("该 workflow 已完成加工；重复加工同一图案请重新生成预览（防止二次烧蚀）")
        }
        _ => None,
    }
}

/// 发送准入预检（规格 §8/§22）：把 workflow 记录中的刀路文件名限定在 RuntimeRoot 允许目录内解析为物理文件，
/// 严格读取记录里已冻结的 64 位 SHA-256 指纹（拒绝用发码当刻磁盘文件现场补算 SHA），
/// 再交给 `laser_device::authorize_send` 以物理文件重算比对。
/// 返回 (preflight, 冻结的 SHA-256, 记录中的刀路文件名)。
pub(crate) fn build_send_preflight(
    payload: &serde_json::Value,
    send_roots: &[std::path::PathBuf],
) -> Result<(laser_device::SendPreflight, String, String), String> {
    let artifact_file = payload
        .get("artifacts")
        .and_then(|a| a.get("gcode_file"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let snapshot_file = payload
        .get("confirmation_snapshot")
        .and_then(|c| c.get("gcode_file"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let (Some(a), Some(s)) = (artifact_file, snapshot_file)
        && a != s
    {
        return Err("artifacts 与 confirmation_snapshot 的刀路文件名不一致，拒绝发送".into());
    }
    let gcode_file = snapshot_file.or(artifact_file).unwrap_or("");
    if gcode_file.is_empty() {
        return Err("当前 workflow 缺少冻结的 G-code 刀路快照（请重新预览生成）".into());
    }
    let gcode_path = resolve_gcode_file(std::path::Path::new(gcode_file), send_roots)
        .map_err(|_| "G-code 刀路文件不存在或不在允许目录内，拒绝发送".to_string())?;
    let valid_sha = |v: Option<&serde_json::Value>| -> Option<String> {
        v.and_then(|s| s.as_str())
            .map(str::trim)
            .filter(|sha| sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(|sha| sha.to_ascii_lowercase())
    };
    let artifact_sha = valid_sha(payload.get("artifacts").and_then(|a| a.get("gcode_sha256")));
    let snapshot_sha = valid_sha(
        payload
            .get("confirmation_snapshot")
            .and_then(|c| c.get("gcode_sha256")),
    );
    if let (Some(a), Some(s)) = (artifact_sha.as_deref(), snapshot_sha.as_deref())
        && a != s
    {
        return Err("artifacts 与 confirmation_snapshot 的 G-code SHA-256 不一致，拒绝发送".into());
    }
    let expected_sha256 = snapshot_sha.or(artifact_sha).ok_or_else(|| {
        "当前记录缺少冻结的 64 位 G-code SHA-256 指纹（老数据请重新预览生成确认快照）".to_string()
    })?;
    let preflight = laser_device::SendPreflight {
        status: "pending".into(),
        expected_sha256: expected_sha256.clone(),
        actual_sha256: None,
        gcode_path: Some(gcode_path),
        workflow_snapshot_valid: true,
        calibration_sha_valid: false,
    };
    Ok((preflight, expected_sha256, gcode_file.to_owned()))
}

/// 通过门禁后把刀路文件名与 SHA 冻结进 confirmation_snapshot（保留画板等已有字段）。
pub(crate) fn freeze_confirmation_snapshot(
    map: &mut serde_json::Map<String, serde_json::Value>,
    gcode_file: &str,
    gcode_sha: &str,
) {
    let now = unix_seconds();
    match map
        .get_mut("confirmation_snapshot")
        .and_then(|value| value.as_object_mut())
    {
        Some(snapshot) => {
            snapshot.insert(
                "gcode_file".into(),
                serde_json::Value::String(gcode_file.to_owned()),
            );
            snapshot.insert(
                "gcode_sha256".into(),
                serde_json::Value::String(gcode_sha.to_owned()),
            );
            snapshot.insert("confirmed_at".into(), serde_json::json!(now));
        }
        None => {
            map.insert(
                "confirmation_snapshot".into(),
                serde_json::json!({
                    "gcode_file": gcode_file,
                    "gcode_sha256": gcode_sha,
                    "confirmed_at": now
                }),
            );
        }
    }
}

/// 后台发送线程收尾与工作流状态转移并发控制：
/// - 常规单任务状态转移（预览保存、发送中写回、取消、终态收尾、延迟物化冻结）走 64 路 `workflow_id`
///   分片锁（`record_transition_guard_for`），先持共享读屏障再取对应分片锁，不同 `workflow_id`
///   完全并发，同一 `workflow_id` 严格串行；
/// - 宿主关停协调器（`record_transition_guard`）获取独占写屏障，保证停机清零不会与任何在途
///   终态写回并发竞争（锁序恒为 `barrier -> shard`，零死锁）。
const RECORD_TRANSITION_SHARDS: usize = 64;
static RECORD_TRANSITION_BARRIER: std::sync::RwLock<()> = std::sync::RwLock::new(());
static RECORD_TRANSITION_STRIPES: std::sync::OnceLock<
    [std::sync::Mutex<()>; RECORD_TRANSITION_SHARDS],
> = std::sync::OnceLock::new();

fn transition_stripes() -> &'static [std::sync::Mutex<()>; RECORD_TRANSITION_SHARDS] {
    RECORD_TRANSITION_STRIPES.get_or_init(|| std::array::from_fn(|_| std::sync::Mutex::new(())))
}

#[inline]
fn transition_shard_index(workflow_id: &str) -> usize {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in workflow_id.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    (hash as usize) & (RECORD_TRANSITION_SHARDS - 1)
}

/// 全局排他状态转移屏障（供 `laser_host::ShutdownCoordinator` 停机收尾使用）。
pub struct RecordTransitionGuard {
    _barrier: std::sync::RwLockWriteGuard<'static, ()>,
}

/// 单/双 `workflow_id` 分片状态转移守卫：字段按声明顺序释放（先按 LIFO 释放分片互斥锁，再释放读屏障）。
pub(crate) struct WorkflowTransitionGuard {
    _stripe_hi: Option<std::sync::MutexGuard<'static, ()>>,
    _stripe_lo: std::sync::MutexGuard<'static, ()>,
    _barrier: std::sync::RwLockReadGuard<'static, ()>,
}

pub fn record_transition_guard() -> RecordTransitionGuard {
    RecordTransitionGuard {
        _barrier: RECORD_TRANSITION_BARRIER
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    }
}

pub(crate) fn record_transition_guard_for(workflow_id: &str) -> WorkflowTransitionGuard {
    let barrier = RECORD_TRANSITION_BARRIER
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let stripe = transition_stripes()[transition_shard_index(workflow_id)]
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    WorkflowTransitionGuard {
        _stripe_hi: None,
        _stripe_lo: stripe,
        _barrier: barrier,
    }
}

/// 按规范升序分片下标同时锁定两个 `workflow_id`（同分片自动去重），保证草稿替换绝不与单锁或反向双锁死锁。
pub(crate) fn record_transition_guard_for_pair(id_a: &str, id_b: &str) -> WorkflowTransitionGuard {
    let barrier = RECORD_TRANSITION_BARRIER
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let idx_a = transition_shard_index(id_a);
    let idx_b = transition_shard_index(id_b);
    let stripes = transition_stripes();
    if idx_a == idx_b {
        let stripe_lo = stripes[idx_a]
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        WorkflowTransitionGuard {
            _stripe_hi: None,
            _stripe_lo: stripe_lo,
            _barrier: barrier,
        }
    } else {
        let (lo, hi) = if idx_a < idx_b {
            (idx_a, idx_b)
        } else {
            (idx_b, idx_a)
        };
        let stripe_lo = stripes[lo]
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let stripe_hi = stripes[hi]
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        WorkflowTransitionGuard {
            _stripe_hi: Some(stripe_hi),
            _stripe_lo: stripe_lo,
            _barrier: barrier,
        }
    }
}

/// 无持久化 `RuntimeStore` 时的内存兼容适配器，将 `workflows` / `calibrations` 内存表统一纳入
/// `RuntimeStore` 契约，使单套 `handle_workflow_store_request` 覆盖持久化与纯内存两种运行态。
struct LegacyMapStore<'a> {
    workflows: &'a std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>>,
    calibrations: &'a std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>>,
}

impl<'a> LegacyMapStore<'a> {
    fn map_for(
        &self,
        kind: laser_runtime::RecordKind,
    ) -> &'a std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>> {
        match kind {
            laser_runtime::RecordKind::Workflow => self.workflows,
            laser_runtime::RecordKind::Calibration => self.calibrations,
        }
    }
}

impl laser_runtime::RuntimeStore for LegacyMapStore<'_> {
    fn get(
        &self,
        kind: laser_runtime::RecordKind,
        id: &str,
    ) -> Result<Option<laser_runtime::StoredRecord>, laser_runtime::SchemaError> {
        let guard = self
            .map_for(kind)
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let Some(payload) = guard.get(id).cloned() else {
            return Ok(None);
        };
        let status = payload
            .get("status")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        Ok(Some(laser_runtime::StoredRecord {
            kind,
            id: id.to_owned(),
            status,
            payload,
        }))
    }

    fn put(&self, record: &laser_runtime::StoredRecord) -> Result<(), laser_runtime::SchemaError> {
        let mut guard = self
            .map_for(record.kind)
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let mut payload = record.payload.clone();
        if let Some(status) = record.status.as_deref()
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert(
                "status".into(),
                serde_json::Value::String(status.to_owned()),
            );
        }
        if record.kind == laser_runtime::RecordKind::Workflow
            && !payload["feedback_history"].is_array()
            && let Some(history) = guard
                .get(&record.id)
                .and_then(|prev| prev.get("feedback_history"))
                .filter(|v| v.is_array())
        {
            payload["feedback_history"] = history.clone();
        }
        guard.insert(record.id.clone(), payload);
        Ok(())
    }

    fn set_status(
        &self,
        kind: laser_runtime::RecordKind,
        id: &str,
        status: &str,
        now: f64,
    ) -> Result<bool, laser_runtime::SchemaError> {
        let mut guard = self
            .map_for(kind)
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let Some(record) = guard.get_mut(id) else {
            return Ok(false);
        };
        record["status"] = serde_json::Value::String(status.to_owned());
        record["updated_at"] = serde_json::json!(now as u64);
        Ok(true)
    }

    fn list_recent(
        &self,
        kind: laser_runtime::RecordKind,
        limit: usize,
    ) -> Result<Vec<laser_runtime::StoredRecord>, laser_runtime::SchemaError> {
        let guard = self
            .map_for(kind)
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let mut records: Vec<laser_runtime::StoredRecord> = guard
            .iter()
            .map(|(id, payload)| {
                let status = payload
                    .get("status")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                laser_runtime::StoredRecord {
                    kind,
                    id: id.clone(),
                    status,
                    payload: payload.clone(),
                }
            })
            .collect();
        let ts = |v: &serde_json::Value| {
            v.get("updated_at")
                .and_then(serde_json::Value::as_f64)
                .or_else(|| v.get("created_at").and_then(serde_json::Value::as_f64))
                .unwrap_or(0.0)
        };
        records.sort_by(|a, b| {
            ts(&b.payload)
                .total_cmp(&ts(&a.payload))
                .then_with(|| a.id.cmp(&b.id))
        });
        records.truncate(limit);
        Ok(records)
    }

    fn save_feedback(
        &self,
        workflow_id: &str,
        feedback: &serde_json::Value,
    ) -> Result<bool, laser_runtime::SchemaError> {
        let mut guard = self
            .workflows
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let Some(payload) = guard.get_mut(workflow_id) else {
            return Ok(false);
        };
        laser_runtime::store::merge_feedback(payload, feedback);
        Ok(true)
    }

    fn adopt_feedback(
        &self,
        workflow_id: &str,
        feedback: &serde_json::Value,
        preview: &laser_runtime::StoredRecord,
    ) -> Result<bool, laser_runtime::SchemaError> {
        let mut guard = self
            .workflows
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let Some(payload) = guard.get_mut(workflow_id) else {
            return Ok(false);
        };
        if !laser_runtime::store::feedback_adoptable(payload, feedback) {
            return Ok(false);
        }
        laser_runtime::store::merge_feedback(payload, feedback);
        guard.insert(preview.id.clone(), preview.payload.clone());
        Ok(true)
    }

    fn list_workflows(
        &self,
        query: &laser_runtime::store::WorkflowQuery,
    ) -> Result<Vec<laser_runtime::StoredRecord>, laser_runtime::SchemaError> {
        let guard = self
            .workflows
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let mut records: Vec<laser_runtime::StoredRecord> = guard
            .iter()
            .filter_map(|(id, payload)| {
                let status = payload
                    .get("status")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                let rec = laser_runtime::StoredRecord {
                    kind: laser_runtime::RecordKind::Workflow,
                    id: id.clone(),
                    status,
                    payload: payload.clone(),
                };
                laser_runtime::store::matches_workflow_query(&rec, query).then_some(rec)
            })
            .collect();
        let ts = |v: &serde_json::Value| {
            v.get("updated_at")
                .and_then(serde_json::Value::as_f64)
                .or_else(|| v.get("created_at").and_then(serde_json::Value::as_f64))
                .unwrap_or(0.0)
        };
        records.sort_by(|a, b| {
            ts(&b.payload)
                .total_cmp(&ts(&a.payload))
                .then_with(|| a.id.cmp(&b.id))
        });
        records.truncate(query.limit);
        Ok(records)
    }

    fn replace_draft(
        &self,
        old_id: &str,
        new_record: &laser_runtime::StoredRecord,
    ) -> Result<laser_runtime::store::ReplaceDraftOutcome, laser_runtime::SchemaError> {
        let mut guard = self
            .workflows
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let Some(existing) = guard.get(old_id) else {
            return Ok(laser_runtime::store::ReplaceDraftOutcome::NotFound);
        };
        let status = existing
            .get("status")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_owned();
        let is_draft = laser_runtime::store::is_workflow_draft(existing);
        if status != "preview_ready" || !is_draft {
            return Ok(laser_runtime::store::ReplaceDraftOutcome::NotReplaceable {
                status,
                is_draft,
            });
        }
        let old_payload = guard.remove(old_id).expect("existing draft checked above");
        let mut new_payload = new_record.payload.clone();
        if let Some(st) = new_record.status.as_deref()
            && let Some(obj) = new_payload.as_object_mut()
        {
            obj.insert("status".into(), serde_json::Value::String(st.to_owned()));
        }
        guard.insert(new_record.id.clone(), new_payload);
        Ok(laser_runtime::store::ReplaceDraftOutcome::Replaced(
            laser_runtime::StoredRecord {
                kind: laser_runtime::RecordKind::Workflow,
                id: old_id.to_owned(),
                status: Some(status),
                payload: old_payload,
            },
        ))
    }

    fn delete_draft_if_eligible(
        &self,
        draft_id: &str,
        max_updated_at: Option<f64>,
    ) -> Result<Option<laser_runtime::StoredRecord>, laser_runtime::SchemaError> {
        let mut guard = self
            .workflows
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let ts = |v: &serde_json::Value| {
            v.get("updated_at")
                .and_then(serde_json::Value::as_f64)
                .or_else(|| v.get("created_at").and_then(serde_json::Value::as_f64))
                .unwrap_or(0.0)
        };
        let eligible = guard.get(draft_id).is_some_and(|payload| {
            let status = payload
                .get("status")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            laser_runtime::store::is_prunable_unsent_draft(status, payload)
                && max_updated_at.is_none_or(|cutoff| ts(payload) < cutoff)
        });
        if !eligible {
            return Ok(None);
        }
        let old_payload = guard
            .remove(draft_id)
            .expect("eligible draft checked above");
        let old_status = old_payload
            .get("status")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        Ok(Some(laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: draft_id.to_owned(),
            status: old_status,
            payload: old_payload,
        }))
    }

    fn list_prunable_draft_ids(
        &self,
        cutoff_unix: f64,
        max_keep: usize,
        exclude_ids: &[String],
    ) -> Result<Vec<String>, laser_runtime::SchemaError> {
        let guard = self
            .workflows
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let ts = |v: &serde_json::Value| {
            v.get("updated_at")
                .and_then(serde_json::Value::as_f64)
                .or_else(|| v.get("created_at").and_then(serde_json::Value::as_f64))
                .unwrap_or(0.0)
        };
        let mut drafts: Vec<(f64, String)> = guard
            .iter()
            .filter(|(id, payload)| {
                let status = payload
                    .get("status")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                !exclude_ids.iter().any(|ex| ex == *id)
                    && laser_runtime::store::is_prunable_unsent_draft(status, payload)
            })
            .map(|(id, payload)| (ts(payload), id.clone()))
            .collect();
        drafts.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut out = Vec::new();
        let mut kept_fresh = 0usize;
        for (ts_val, id) in drafts {
            if ts_val < cutoff_unix {
                out.push(id);
            } else if kept_fresh < max_keep {
                kept_fresh += 1;
            } else {
                out.push(id);
            }
        }
        Ok(out)
    }

    fn has_expired_drafts(&self, cutoff_unix: f64) -> Result<bool, laser_runtime::SchemaError> {
        let guard = self
            .workflows
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let ts = |v: &serde_json::Value| {
            v.get("updated_at")
                .and_then(serde_json::Value::as_f64)
                .or_else(|| v.get("created_at").and_then(serde_json::Value::as_f64))
                .unwrap_or(0.0)
        };
        Ok(guard.values().any(|payload| {
            let status = payload
                .get("status")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            laser_runtime::store::is_prunable_unsent_draft(status, payload)
                && ts(payload) < cutoff_unix
        }))
    }

    fn count_prunable_drafts(&self) -> Result<usize, laser_runtime::SchemaError> {
        let guard = self
            .workflows
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        Ok(guard
            .values()
            .filter(|payload| {
                let status = payload
                    .get("status")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                laser_runtime::store::is_prunable_unsent_draft(status, payload)
            })
            .count())
    }

    fn claim_draft_prune_window(&self, _now_unix: u64, _interval_secs: u64) -> bool {
        true
    }

    fn find_referenced_artifact_names(
        &self,
        candidates: &[String],
    ) -> Result<std::collections::HashSet<String>, laser_runtime::SchemaError> {
        if candidates.is_empty() {
            return Ok(std::collections::HashSet::new());
        }
        let candidate_set: std::collections::HashSet<&str> =
            candidates.iter().map(String::as_str).collect();
        let mut found = std::collections::HashSet::new();
        {
            let guard = self
                .workflows
                .lock()
                .map_err(|_| laser_runtime::SchemaError::Busy)?;
            for payload in guard.values() {
                laser_runtime::store::collect_matching_artifact_refs(
                    payload,
                    &candidate_set,
                    &mut found,
                );
                if found.len() == candidate_set.len() {
                    return Ok(found);
                }
            }
        }
        {
            let guard = self
                .calibrations
                .lock()
                .map_err(|_| laser_runtime::SchemaError::Busy)?;
            for payload in guard.values() {
                laser_runtime::store::collect_matching_artifact_refs(
                    payload,
                    &candidate_set,
                    &mut found,
                );
                if found.len() == candidate_set.len() {
                    return Ok(found);
                }
            }
        }
        Ok(found)
    }
}

pub(crate) fn finalize_workflow_record(
    store: Option<&(dyn laser_runtime::RuntimeStore + Send + Sync)>,
    workflows: &std::sync::Arc<
        std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>>,
    >,
    calibrations: &std::sync::Arc<
        std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>>,
    >,
    event_sink: &SharedLaserEventSink,
    kind: laser_runtime::RecordKind,
    workflow_id: &str,
    status: &str,
    send_result: serde_json::Value,
) -> bool {
    let now = unix_seconds();
    let _transition = record_transition_guard_for(workflow_id);
    let fallback = LegacyMapStore {
        workflows,
        calibrations,
    };
    let effective_store: &dyn laser_runtime::RuntimeStore = match store {
        Some(store) => store,
        None => &fallback,
    };
    match effective_store.get(kind, workflow_id) {
        Ok(Some(mut stored)) => {
            // 关停协调器写入的 failed / result_unknown 是不可逆终态，后台发送线程收尾绝不得覆写为 cancelled 或 completed
            let already_result_unknown = stored.status.as_deref() == Some("failed")
                && stored
                    .payload
                    .get("send_result")
                    .and_then(|sr| sr.get("phase"))
                    .and_then(|v| v.as_str())
                    == Some("result_unknown");
            if already_result_unknown {
                return false;
            }
            // 取消请求可能已由 HTTP 层写入 cancelled；不要用 completed 覆盖用户取消
            let already_cancelled = stored.status.as_deref() == Some("cancelled")
                || stored.payload.get("status").and_then(|v| v.as_str()) == Some("cancelled");
            let final_status = if already_cancelled && status == "completed" {
                "cancelled"
            } else {
                status
            };
            stored.status = Some(final_status.into());
            let mut merged_send_result = send_result;
            crate::jobs::carry_launch_ids_into_send_result(
                stored.payload.get("send_result"),
                &mut merged_send_result,
            );
            if let Some(map) = stored.payload.as_object_mut() {
                map.insert(
                    "status".into(),
                    serde_json::Value::String(final_status.into()),
                );
                map.insert("updated_at".into(), serde_json::json!(now));
                map.insert("send_result".into(), merged_send_result);
            }
            if let Err(error) = effective_store.put(&stored) {
                laser_runtime::app_log::warn(
                    "laser-api",
                    format!("任务 {workflow_id} 终态落库失败: {error:?}"),
                );
                emit_laser_event(
                    event_sink,
                    LaserEvent {
                        level: LaserEventLevel::Warn,
                        text: format!(
                            "任务 {workflow_id} 结束状态写入数据库失败（{final_status}）"
                        ),
                        hint: Some(
                            "请检查运行目录磁盘空间与文件权限，并到设备旁核实实际停机状态".into(),
                        ),
                        detail: Some(format!("{error:?}")),
                    },
                );
                return false;
            }
            final_status == status
        }
        Ok(None) => false,
        Err(error) => {
            laser_runtime::app_log::warn(
                "laser-api",
                format!("任务 {workflow_id} 终态读取失败: {error:?}"),
            );
            emit_laser_event(
                event_sink,
                LaserEvent {
                    level: LaserEventLevel::Warn,
                    text: format!("任务 {workflow_id} 结束状态读取失败（{status}）"),
                    hint: Some("请检查运行目录数据库状态，并到设备旁核实实际停机状态".into()),
                    detail: Some(format!("{error:?}")),
                },
            );
            false
        }
    }
}

/// 发送线程启动后将 `sending` 状态落库；无论是读取还是写回失败，都立即请求停止刚启动的发送并返回 500，
/// 杜绝状态落库失败却向前端返回 200 并让设备在后台无记录盲刻。
pub(crate) fn persist_launched_sending_record(
    store: &dyn laser_runtime::RuntimeStore,
    kind: laser_runtime::RecordKind,
    record_id: &str,
    snapshot_before_launch: &serde_json::Value,
    response_payload: &serde_json::Value,
    gcode_file: &str,
    gcode_sha: &str,
    cancel_epoch_before: u64,
    jobs: &ActiveJobs,
    reservations: &LaunchReservations,
) -> Result<(), (u16, serde_json::Value)> {
    let transition = record_transition_guard_for(record_id);
    if current_cancel_epoch(reservations, record_id) != cancel_epoch_before {
        return Ok(());
    }
    let (label, error_code) = match kind {
        laser_runtime::RecordKind::Calibration => ("标定矩阵", "calibration_persist_failed"),
        _ => ("workflow", "workflow_persist_failed"),
    };
    let committed_launch_id = response_payload
        .pointer("/send_result/launch_id")
        .and_then(serde_json::Value::as_str);
    let expected_with_launch = committed_launch_id.map(|lid| {
        let mut expected = snapshot_before_launch.clone();
        crate::jobs::stamp_launch_id_into_payload(&mut expected, lid);
        expected
    });
    let abort_reason = match store.get(kind, record_id) {
        Ok(Some(mut latest)) => {
            let unchanged = &latest.payload == snapshot_before_launch
                || expected_with_launch
                    .as_ref()
                    .is_some_and(|exp| &latest.payload == exp);
            if unchanged {
                let prev_send_result = latest.payload.get("send_result").cloned();
                latest.status = Some("sending".into());
                let mut next_payload = response_payload.clone();
                if let Some(next_sr) = next_payload.get_mut("send_result") {
                    crate::jobs::carry_launch_ids_into_send_result(
                        prev_send_result.as_ref(),
                        next_sr,
                    );
                }
                latest.payload = next_payload;
            } else if let Some(map) = latest.payload.as_object_mut() {
                freeze_confirmation_snapshot(map, gcode_file, gcode_sha);
            }
            match store.put(&latest) {
                Ok(()) => return Ok(()),
                Err(error) => format!("{error:?}"),
            }
        }
        Ok(None) => "记录不存在".into(),
        Err(error) => format!("{error:?}"),
    };
    let (_, job_to_hold) = mark_job_cancelled_in_memory(jobs, reservations, record_id);
    drop(transition);
    flush_cancel_feed_hold(job_to_hold);
    Err((
        500,
        failure(
            format!(
                "保存 {label} 状态失败（{abort_reason}），已请求停止刚启动的发送，请到设备旁确认"
            ),
            Some(serde_json::json!({"error_code": error_code})),
        ),
    ))
}

/// 已全量完成且无活动发送的任务不可再取消：`completed` 是设备逐行确认后的历史记录，
/// 改写成 `cancelled` 会抹掉事实，此时取消也不会向设备发出任何字节。
fn cancel_completed_rejected() -> Vec<u8> {
    http_json(
        400,
        failure(
            "该任务已全量发送完成，取消不会再向设备发出任何指令；如设备仍在运动，请使用急停",
            Some(serde_json::json!({"error_code": "workflow_completed"})),
        ),
    )
}

/// 断点行号只能由 `resume` 从服务端记录的 `lines_sent` 写入；`confirm_send` / `send` 若接受客户端
/// 自带的 `start_from_line`，会绕过续雕校验并在跳过开头 G21/G90/M5 设置行前先发 `$X` 解锁。
fn reject_client_resume_line(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Option<Vec<u8>> {
    object.contains_key("start_from_line").then(|| {
        http_json(
            400,
            failure(
                "确认发送不接受 start_from_line；断点续雕请使用 action=resume",
                Some(serde_json::json!({"error_code": "resume_line_not_allowed"})),
            ),
        )
    })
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

/// r112：空跑断点在关闭空跑或到期后禁止转为真出光续雕。
pub(crate) const DRY_RUN_RESUME_BLOCKED_CODE: &str = "resume_from_dry_run_blocked";
pub(crate) const DRY_RUN_RESUME_BLOCKED_MSG: &str = "这个断点是空跑时记的，请从头重新发送";
/// 用户在空跑确认框中确认“激光不会亮”后，若开刻/试刻启动时空跑已关闭或到期，拒绝转为真出光。
pub(crate) const DRY_RUN_REQUIRED_BLOCKED_CODE: &str = "dry_run_required_but_disabled";
pub(crate) const DRY_RUN_REQUIRED_BLOCKED_MSG: &str =
    "空跑模式已关闭或到期，已取消本次空跑发送，未向设备发送任何指令；请重新核对确认后再操作";

/// 对外透出 `send_result` 时按当前空跑状态校正空跑断点的续雕资格：
/// 原断点为空跑且当前不在空跑时，将对外 `can_resume` 设为 `false` 并附带阻断码与中文原因。
pub(crate) fn apply_dry_run_resume_visibility_to_send_result(
    send_result: &mut serde_json::Value,
    dry_run_active: bool,
) {
    if dry_run_active {
        return;
    }
    let Some(map) = send_result.as_object_mut() else {
        return;
    };
    let is_dry_run = map.get("dry_run").and_then(|v| v.as_bool()) == Some(true);
    let was_resumable = map.get("can_resume").and_then(|v| v.as_bool()) == Some(true);
    if is_dry_run && was_resumable {
        map.insert("can_resume".into(), serde_json::json!(false));
        map.insert(
            "resume_blocked_code".into(),
            serde_json::json!(DRY_RUN_RESUME_BLOCKED_CODE),
        );
        map.insert(
            "resume_blocked_reason".into(),
            serde_json::json!(DRY_RUN_RESUME_BLOCKED_MSG),
        );
    }
}

pub(crate) fn apply_dry_run_resume_visibility(
    payload: &mut serde_json::Value,
    dry_run_active: bool,
) {
    if let Some(send_result) = payload.get_mut("send_result") {
        apply_dry_run_resume_visibility_to_send_result(send_result, dry_run_active);
    }
}

fn is_workflow_resumable(wf: &serde_json::Value) -> bool {
    wf.get("status").and_then(|v| v.as_str()) == Some("cancelled")
        && wf.pointer("/send_result/mode").and_then(|v| v.as_str()) != Some("sd_offline")
        && wf
            .pointer("/send_result/can_resume")
            .and_then(|v| v.as_bool())
            == Some(true)
}

fn is_workflow_result_unknown(wf: &serde_json::Value) -> bool {
    wf.get("status").and_then(|v| v.as_str()) == Some("failed")
        && wf.pointer("/send_result/phase").and_then(|v| v.as_str()) == Some("result_unknown")
}

fn describe_workflow_status(wf: &serde_json::Value) -> &str {
    let status = wf
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    match status {
        "preview_ready" => "preview_ready（待确认预览）",
        "sending" => "sending（正在加工）",
        "completed" => "completed（已完成）",
        "cancelled" => {
            if is_workflow_resumable(wf) {
                "cancelled（已取消，可以从断点继续（resume））"
            } else if wf
                .pointer("/send_result/resume_blocked_code")
                .and_then(|v| v.as_str())
                == Some(DRY_RUN_RESUME_BLOCKED_CODE)
            {
                "cancelled（已取消，这个断点是空跑时记的，请从头重新发送）"
            } else {
                "cancelled（已取消，不可继续走边框或发送）"
            }
        }
        "failed" => {
            if is_workflow_result_unknown(wf) {
                "failed（结果未知，停机状态待确认，请到机器旁确认）"
            } else {
                "failed（已失败）"
            }
        }
        other => other,
    }
}

fn workflow_spoken_subject(wf: &serde_json::Value) -> String {
    let content = wf
        .pointer("/input/text")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|t| {
            let preview: String = t.chars().take(12).collect();
            if t.chars().count() > 12 {
                format!("文字「{preview}…」")
            } else {
                format!("文字「{preview}」")
            }
        })
        .unwrap_or_else(|| {
            if wf.get("source_type").and_then(|v| v.as_str()) == Some("image") {
                "图片任务".to_owned()
            } else {
                "图形或刀路任务".to_owned()
            }
        });
    let material = wf
        .pointer("/input/material")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let thickness = wf.pointer("/input/thickness_mm").and_then(|v| v.as_f64());
    let mat_part = match (material, thickness) {
        (Some(m), Some(th)) => format!("，{m} {th}mm"),
        (Some(m), None) => format!("，{m}"),
        _ => String::new(),
    };
    format!("{content}{mat_part}")
}

fn trailing_workflow_ids_note(ids: &[&str]) -> String {
    let mut unique: Vec<&str> = Vec::new();
    for id in ids {
        let trimmed = id.trim();
        if !trimmed.is_empty() && !unique.contains(&trimmed) {
            unique.push(trimmed);
        }
    }
    if unique.is_empty() {
        String::new()
    } else {
        format!(
            "（workflow_id：{}，仅供调用工具，不要念出来）",
            unique.join("、")
        )
    }
}

fn summarize_recent_workflows(workflows: &[serde_json::Value]) -> String {
    if workflows.is_empty() {
        return "已列出最近的激光 workflow；可以用 workflow_id 继续查询、反馈或重生成。".to_owned();
    }
    let active = workflows
        .iter()
        .find(|wf| wf.get("status").and_then(|v| v.as_str()) == Some("sending"));
    let active_prefix = if active.is_some() {
        "当前有任务正在加工；"
    } else if workflows.iter().any(is_workflow_result_unknown) {
        "有任务结果未知，停机状态待确认，请到机器旁确认；"
    } else {
        "当前没有正在加工的任务；"
    };
    let total = workflows.len();
    let top: Vec<&serde_json::Value> = workflows.iter().take(3).collect();
    let items: Vec<String> = top
        .iter()
        .enumerate()
        .map(|(idx, wf)| {
            let subject = workflow_spoken_subject(wf);
            let status_desc = describe_workflow_status(wf);
            if top.len() > 1 {
                format!("第 {} 条 {subject}（状态：{status_desc}）", idx + 1)
            } else {
                format!("{subject}（状态：{status_desc}）")
            }
        })
        .collect();
    let mut ids: Vec<&str> = Vec::new();
    if let Some(act) = active
        && let Some(id) = act.get("workflow_id").and_then(|v| v.as_str())
    {
        ids.push(id);
    }
    for wf in &top {
        if let Some(id) = wf.get("workflow_id").and_then(|v| v.as_str()) {
            ids.push(id);
        }
    }
    let id_note = trailing_workflow_ids_note(&ids);
    let count_note = if total > 3 {
        format!("最近 {total} 条任务（前 3 条）")
    } else {
        format!("最近 {total} 条任务")
    };
    format!(
        "{active_prefix}{count_note}：{}。{id_note}",
        items.join("；")
    )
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
            let attach_launch = |payload: &mut serde_json::Value,
                                 view: Option<serde_json::Value>| {
                if let (Some(v), Some(map)) = (view, payload.as_object_mut()) {
                    map.insert("launch".into(), v);
                }
            };
            match store.get(laser_runtime::RecordKind::Workflow, &workflow_id) {
                Ok(Some(mut stored)) => {
                    overlay_live_progress(&mut stored.payload, jobs, &workflow_id);
                    apply_dry_run_resume_visibility(&mut stored.payload, ctx.dry_run_active);
                    ensure_workflow_display_name(&mut stored.payload);
                    ensure_workflow_artifact_origin(&mut stored.payload);
                    attach_launch(&mut stored.payload, ctx.launch_view);
                    http_json(200, success(stored.payload))
                }
                Ok(None) => match store.get(laser_runtime::RecordKind::Calibration, &workflow_id) {
                    Ok(Some(mut stored)) => {
                        overlay_live_progress(&mut stored.payload, jobs, &workflow_id);
                        apply_dry_run_resume_visibility(&mut stored.payload, ctx.dry_run_active);
                        attach_launch(&mut stored.payload, ctx.launch_view);
                        http_json(200, success(stored.payload))
                    }
                    Ok(None) => {
                        if let Ok(guard) = jobs.lock()
                            && let Some(job) = guard.get(&workflow_id)
                        {
                            let mut payload = serde_json::json!({
                                "workflow_id": workflow_id,
                                "status": "sending",
                                "send_result": job.live_send_result(),
                            });
                            enrich_progress_timing(&mut payload);
                            attach_launch(&mut payload, ctx.launch_view);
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
            let (preflight, gcode_sha, gcode_file) =
                match build_send_preflight(&stored.payload, send_roots) {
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
            let snapshot_before_launch = stored.payload.clone();
            let send_result = match launch(&workflow_id, gcode_path, &gcode_sha, &resume_object) {
                Ok(value) => value,
                Err((status, body)) => return http_json(status, body),
            };
            let mut response_payload = snapshot_before_launch.clone();
            if let Some(map) = response_payload.as_object_mut() {
                let live_notice = send_result
                    .get("air_assist_notice")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                map.insert("status".into(), serde_json::Value::String("sending".into()));
                map.insert("updated_at".into(), serde_json::json!(unix_seconds()));
                map.insert("send_result".into(), send_result);
                freeze_confirmation_snapshot(map, &gcode_file, &gcode_sha);
                if let Some(notice) = live_notice {
                    map.insert("air_assist_notice".into(), serde_json::json!(notice));
                    if let Some(snap) = map
                        .get_mut("confirmation_snapshot")
                        .and_then(|v| v.as_object_mut())
                    {
                        snap.insert("air_assist_notice".into(), serde_json::json!(notice));
                    }
                }
            }
            if let Err((status, body)) = persist_launched_sending_record(
                store,
                laser_runtime::RecordKind::Workflow,
                &workflow_id,
                &snapshot_before_launch,
                &response_payload,
                &gcode_file,
                &gcode_sha,
                cancel_epoch_before,
                jobs,
                reservations,
            ) {
                return http_json(status, body);
            }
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
                    let (preflight, gcode_sha, gcode_file) =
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
                    let snapshot_before_launch = stored.payload.clone();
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
                    let send_result =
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
                    let mut response_payload = snapshot_before_launch.clone();
                    if let Some(map) = response_payload.as_object_mut() {
                        let live_notice = send_result
                            .get("air_assist_notice")
                            .and_then(|v| v.as_str())
                            .map(str::to_owned);
                        map.insert("status".into(), serde_json::Value::String("sending".into()));
                        map.insert("updated_at".into(), serde_json::json!(unix_seconds()));
                        map.insert("send_result".into(), send_result);
                        freeze_confirmation_snapshot(map, &gcode_file, &gcode_sha);
                        if let Some(notice) = live_notice {
                            map.insert("air_assist_notice".into(), serde_json::json!(notice));
                            if let Some(snap) = map
                                .get_mut("confirmation_snapshot")
                                .and_then(|v| v.as_object_mut())
                            {
                                snap.insert("air_assist_notice".into(), serde_json::json!(notice));
                            }
                        }
                    }
                    if let Err((status, body)) = persist_launched_sending_record(
                        store,
                        laser_runtime::RecordKind::Workflow,
                        &workflow_id,
                        &snapshot_before_launch,
                        &response_payload,
                        &gcode_file,
                        &gcode_sha,
                        cancel_epoch_before,
                        jobs,
                        reservations,
                    ) {
                        return http_json(status, body);
                    }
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
