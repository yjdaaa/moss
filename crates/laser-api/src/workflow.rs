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

/// 单 `workflow_id` 分片状态转移守卫：字段按声明顺序释放（先释放分片互斥锁，再释放读屏障）。
pub(crate) struct WorkflowTransitionGuard {
    _stripe: std::sync::MutexGuard<'static, ()>,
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
        _stripe: stripe,
        _barrier: barrier,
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
            payload.get("status").and_then(serde_json::Value::as_str) == Some("preview_ready")
                && laser_runtime::store::is_workflow_draft(payload)
                && max_updated_at.is_none_or(|cutoff| ts(payload) < cutoff)
        });
        if !eligible {
            return Ok(None);
        }
        let old_payload = guard
            .remove(draft_id)
            .expect("eligible draft checked above");
        Ok(Some(laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: draft_id.to_owned(),
            status: Some("preview_ready".into()),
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
                !exclude_ids.iter().any(|ex| ex == *id)
                    && payload.get("status").and_then(serde_json::Value::as_str)
                        == Some("preview_ready")
                    && laser_runtime::store::is_workflow_draft(payload)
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
            payload.get("status").and_then(serde_json::Value::as_str) == Some("preview_ready")
                && laser_runtime::store::is_workflow_draft(payload)
                && ts(payload) < cutoff_unix
        }))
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
) {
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
                return;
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
            if let Some(map) = stored.payload.as_object_mut() {
                map.insert(
                    "status".into(),
                    serde_json::Value::String(final_status.into()),
                );
                map.insert("updated_at".into(), serde_json::json!(now));
                map.insert("send_result".into(), send_result);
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
            }
        }
        Ok(None) => {}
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
    let abort_reason = match store.get(kind, record_id) {
        Ok(Some(mut latest)) => {
            if &latest.payload == snapshot_before_launch {
                latest.status = Some("sending".into());
                latest.payload = response_payload.clone();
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
    pub(crate) jobs: &'a ActiveJobs,
    pub(crate) reservations: &'a LaunchReservations,
    pub(crate) requested_spec: &'a Result<laser_device::ConnectionSpec, (u16, serde_json::Value)>,
    pub(crate) launch: SendLauncher<'a>,
    pub(crate) verify_machine_binding: MachineBindingVerifier<'a>,
    pub(crate) pending_commit: Option<PendingMaterializationCommit<'a>>,
    pub(crate) dry_run_active: bool,
}

pub(crate) fn handle_workflow_store_request(
    store: &dyn laser_runtime::RuntimeStore,
    route: &str,
    object: &serde_json::Map<String, serde_json::Value>,
    mut ctx: WorkflowStoreRequestContext<'_>,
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
        let records = match store.list_recent(laser_runtime::RecordKind::Workflow, 50) {
            Ok(records) => records,
            Err(_) => return http_json(500, failure("读取 workflow 失败", None)),
        };
        let workflows = records
            .into_iter()
            .map(|mut record| {
                overlay_live_progress(&mut record.payload, jobs, &record.id);
                apply_dry_run_resume_visibility(&mut record.payload, ctx.dry_run_active);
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
        return http_json(
            200,
            success(serde_json::json!({
                "workflows": workflows,
                "speech": speech
            })),
        );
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
            let _transition = record_transition_guard_for(&workflow_id);
            if explicit_id
                && let Some((status, msg, code)) =
                    preview_workflow_id_conflict(store, jobs, reservations, &workflow_id)
            {
                return http_json(
                    status,
                    failure(msg, Some(serde_json::json!({"error_code": code}))),
                );
            }

            let mut record = serde_json::json!({
                "workflow_id": workflow_id,
                "status": "preview_ready",
                "source_type": object.get("source_type").and_then(|value| value.as_str()).unwrap_or(
                    if route == "/api/text-task/generate" { "text" } else { "image" }
                ),
                "input": input,
                "artifacts": artifacts,
                "confirmation_snapshot": confirmation_snapshot,
                "origin": origin,
                "next_actions": ["status", "cancel", "confirm_send"],
                "created_at": unix_seconds(),
                "updated_at": unix_seconds()
            });
            if let (Some(notice), Some(map)) = (air_notice, record.as_object_mut()) {
                map.insert("air_assist_notice".into(), serde_json::json!(notice));
            }
            let stored = laser_runtime::StoredRecord {
                kind: laser_runtime::RecordKind::Workflow,
                id: workflow_id.clone(),
                status: Some("preview_ready".into()),
                payload: record.clone(),
            };
            // 两阶段提交：在持有单 workflow 分片锁时先于 `store.put` 预占物化槽位，
            // 彻底消除“已落库但 SlotRegistry 尚未登记”的 TOCTOU 窗口
            let reserved = if let Some(commit) = ctx.pending_commit.as_mut()
                && let Some(job) = commit.job.take()
            {
                let slot = commit
                    .materializer
                    .reserve_slot(workflow_id, job.gcode_file.clone());
                Some((commit.materializer, slot, job, commit.target.clone()))
            } else {
                None
            };
            if store.put(&stored).is_err() {
                if let Some((materializer, slot, _job, target)) = reserved {
                    materializer.abort_reserved(&slot, &target.twin_bundle_cache);
                }
                return http_json(500, failure("保存 workflow 失败", None));
            }
            drop(_transition);
            if let Some((materializer, slot, job, target)) = reserved {
                materializer.enqueue_reserved(slot, job, target);
            }
            http_json(200, success(record))
        }
        "status" => {
            let Some(workflow_id) = requested_id else {
                return http_json(400, failure("workflow_id 不能为空", None));
            };
            match store.get(laser_runtime::RecordKind::Workflow, &workflow_id) {
                Ok(Some(mut stored)) => {
                    overlay_live_progress(&mut stored.payload, jobs, &workflow_id);
                    apply_dry_run_resume_visibility(&mut stored.payload, ctx.dry_run_active);
                    http_json(200, success(stored.payload))
                }
                Ok(None) => match store.get(laser_runtime::RecordKind::Calibration, &workflow_id) {
                    Ok(Some(mut stored)) => {
                        overlay_live_progress(&mut stored.payload, jobs, &workflow_id);
                        apply_dry_run_resume_visibility(&mut stored.payload, ctx.dry_run_active);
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

            let _launch_guard = match reserve_workflow_launch(
                jobs,
                reservations,
                &workflow_id,
                Some(cancel_epoch_before),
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
                    let _launch_guard = match reserve_workflow_launch(
                        jobs,
                        reservations,
                        &workflow_id,
                        Some(cancel_epoch_before),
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
                    };
                    match store.get(laser_runtime::RecordKind::Workflow, &workflow_id) {
                        Ok(Some(fresh)) => {
                            let fresh_status = fresh
                                .status
                                .as_deref()
                                .or_else(|| fresh.payload.get("status").and_then(|v| v.as_str()));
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
                            stored = fresh;
                        }
                        _ => return http_json(500, failure("读取 workflow 失败", None)),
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
                    http_json(200, success(response_payload))
                }
                Ok(None) => http_json(404, failure("未找到 workflow", None)),
                Err(_) => http_json(500, failure("读取 workflow 失败", None)),
            }
        }
        _ => http_json(400, failure("未知 workflow action", None)),
    }
}
