use std::collections::{BTreeMap, HashSet};

use serde_json::Value;

use crate::db::{RuntimeDb, SchemaError};
use laser_contracts::{CalibrationRecord, WorkflowRecord};

/// 未发送草稿默认过期时间（24 小时）：启动或新建草稿时清理超过该时长且未在发送中的草稿。
pub const DRAFT_TTL_SECS: u64 = 24 * 60 * 60;
/// 周期性过期草稿检查的最小间隔（10 分钟）：避免高频输入预览或 `recent` 轮询反复触发清理扫描。
pub const DRAFT_PRUNE_INTERVAL_SECS: u64 = 10 * 60;
/// 未发送草稿同时保留的数量上限：超出时按最旧 `updated_at` 淘汰多余草稿，避免无限堆积。
pub const MAX_RETAINED_DRAFTS: usize = 30;
/// `recent` 查询单次返回条数上限。
pub const RECENT_WORKFLOWS_MAX_LIMIT: usize = 200;

/// workflow 列表筛选条件（用于 `recent` / 无 `workflow_id` 的 `status` 查询）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowQuery {
    pub limit: usize,
    pub include_drafts: bool,
    pub statuses: Vec<String>,
    pub origins: Vec<String>,
    pub source_types: Vec<String>,
}

/// 原子替换草稿的结果。
#[derive(Debug, Clone, PartialEq)]
pub enum ReplaceDraftOutcome {
    /// 替换成功，返回被原子删除的旧草稿记录（供调用方清理其未被引用的生成文件）。
    Replaced(StoredRecord),
    /// 目标草稿不存在（从未存在、已被并发替换或已过期清理）。
    NotFound,
    /// 目标记录存在但不满足可替换草稿条件（非 `preview_ready` 或本身不是草稿）。
    NotReplaceable { status: String, is_draft: bool },
}

/// 判断一条 workflow 载荷是否属于尚未转正的草稿。
pub fn is_workflow_draft(payload: &Value) -> bool {
    payload.get("draft").and_then(Value::as_bool) == Some(true)
}

/// 判断一条 workflow 记录是否属于可被过期/超额回收的未发送草稿：
/// `draft == true`，且状态为 `preview_ready`，或虽已 `cancelled` 但从未发起发送（无 `send_result`）。
pub fn is_prunable_unsent_draft(status: &str, payload: &Value) -> bool {
    if !is_workflow_draft(payload) {
        return false;
    }
    if status == "preview_ready" {
        return true;
    }
    status == "cancelled" && payload.get("send_result").is_none_or(Value::is_null)
}

/// 原子抢占周期性过期草稿清理窗口：距上次检查已满 `interval_secs`（含首次为 0）时更新时间戳并返回 `true`。
pub fn claim_periodic_window(
    last_unix: &std::sync::atomic::AtomicU64,
    now_unix: u64,
    interval_secs: u64,
) -> bool {
    use std::sync::atomic::Ordering;
    let mut current = last_unix.load(Ordering::Acquire);
    loop {
        if current != 0 && now_unix.saturating_sub(current) < interval_secs {
            return false;
        }
        let next = now_unix.max(1);
        match last_unix.compare_exchange_weak(current, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(observed) => current = observed,
        }
    }
}

/// 判断一条内存中的 workflow 记录是否满足 [`WorkflowQuery`] 筛选条件。
pub fn matches_workflow_query(record: &StoredRecord, query: &WorkflowQuery) -> bool {
    if record.kind != RecordKind::Workflow {
        return false;
    }
    if !query.include_drafts && is_workflow_draft(&record.payload) {
        return false;
    }
    if !query.statuses.is_empty() {
        let status = record
            .status
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| record.payload.get("status").and_then(Value::as_str))
            .unwrap_or("");
        if !query.statuses.iter().any(|allowed| allowed == status) {
            return false;
        }
    }
    if !query.origins.is_empty() {
        let origin = record
            .payload
            .get("origin")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !query.origins.iter().any(|allowed| allowed == origin) {
            return false;
        }
    }
    if !query.source_types.is_empty() {
        let source_type = record
            .payload
            .get("source_type")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !query
            .source_types
            .iter()
            .any(|allowed| allowed == source_type)
        {
            return false;
        }
    }
    true
}

fn record_matching_ref(raw: &str, candidates: &HashSet<&str>, found: &mut HashSet<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 {
        return;
    }
    if let Some(base) = trimmed.rsplit(['/', '\\']).next()
        && candidates.contains(base)
    {
        found.insert(base.to_owned());
    }
    if let Some((_, after_path)) = trimmed.split_once("path=") {
        let path_val = after_path.split('&').next().unwrap_or(after_path).trim();
        if let Some(base) = path_val.rsplit(['/', '\\']).next()
            && candidates.contains(base)
        {
            found.insert(base.to_owned());
        }
    }
}

/// 从任意 JSON 载荷中提取命中 `candidates`（按 basename 比对）的文件引用名。
pub fn collect_matching_artifact_refs(
    val: &Value,
    candidates: &HashSet<&str>,
    found: &mut HashSet<String>,
) {
    if found.len() == candidates.len() {
        return;
    }
    match val {
        Value::String(s) => record_matching_ref(s, candidates, found),
        Value::Array(items) => {
            for item in items {
                collect_matching_artifact_refs(item, candidates, found);
                if found.len() == candidates.len() {
                    break;
                }
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                collect_matching_artifact_refs(v, candidates, found);
                if found.len() == candidates.len() {
                    break;
                }
            }
        }
        _ => {}
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RecordKind {
    Workflow,
    Calibration,
}

impl RecordKind {
    pub(crate) fn table(self) -> (&'static str, &'static str) {
        match self {
            Self::Workflow => ("workflows", "workflow_id"),
            Self::Calibration => ("calibrations", "calibration_id"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredRecord {
    pub kind: RecordKind,
    pub id: String,
    pub status: Option<String>,
    pub payload: Value,
}

pub trait RuntimeStore {
    fn get(&self, kind: RecordKind, id: &str) -> Result<Option<StoredRecord>, SchemaError>;
    fn put(&self, record: &StoredRecord) -> Result<(), SchemaError>;
    fn set_status(
        &self,
        kind: RecordKind,
        id: &str,
        status: &str,
        now: f64,
    ) -> Result<bool, SchemaError>;
    fn list_recent(&self, kind: RecordKind, limit: usize)
    -> Result<Vec<StoredRecord>, SchemaError>;
    /// Atomically append or replace only feedback history, without overwriting job state.
    fn save_feedback(&self, workflow_id: &str, feedback: &Value) -> Result<bool, SchemaError>;
    fn adopt_feedback(
        &self,
        workflow_id: &str,
        feedback: &Value,
        preview: &StoredRecord,
    ) -> Result<bool, SchemaError>;
    /// 按条件筛选并列出最近的 workflow 记录（按 `updated_at DESC, workflow_id ASC` 排序）。
    fn list_workflows(&self, query: &WorkflowQuery) -> Result<Vec<StoredRecord>, SchemaError>;
    /// 原子替换草稿：要求 `old_id` 当前存在、`status == "preview_ready"` 且 `draft == true`，
    /// 在同一事务/锁内写入 `new_record` 并删除 `old_id`。
    fn replace_draft(
        &self,
        old_id: &str,
        new_record: &StoredRecord,
    ) -> Result<ReplaceDraftOutcome, SchemaError>;
    /// 原子删除一条仍可安全清理的未发送草稿（`draft == true` 且为 `preview_ready` 或无 `send_result` 的 `cancelled`；
    /// 若给定 `max_updated_at`，还要求 `updated_at < max_updated_at`）。
    fn delete_draft_if_eligible(
        &self,
        draft_id: &str,
        max_updated_at: Option<f64>,
    ) -> Result<Option<StoredRecord>, SchemaError>;
    /// 只读列出已过期（`updated_at < cutoff_unix`）或超出保留上限 `max_keep` 的未发送草稿 ID，
    /// 跳过 `exclude_ids` 中的记录（供调用方逐条持分片锁安全清理）。
    fn list_prunable_draft_ids(
        &self,
        cutoff_unix: f64,
        max_keep: usize,
        exclude_ids: &[String],
    ) -> Result<Vec<String>, SchemaError>;
    /// 快速只读检查是否存在已过期的未发送草稿（走草稿部分索引，不扫正式记录）。
    fn has_expired_drafts(&self, cutoff_unix: f64) -> Result<bool, SchemaError>;
    /// 快速只读统计当前可回收未发送草稿数量（走草稿部分索引，用于在新建草稿超出上限时立即触发清理）。
    fn count_prunable_drafts(&self) -> Result<usize, SchemaError>;
    /// 原子抢占周期性过期草稿清理时间窗（按库隔离，约 10 分钟一次）。
    fn claim_draft_prune_window(&self, now_unix: u64, interval_secs: u64) -> bool;
    /// 检查给定候选产物文件名中，有哪些仍被存活的 workflow 或 calibration 记录引用（合并单遍扫描，不占写锁）。
    fn find_referenced_artifact_names(
        &self,
        candidates: &[String],
    ) -> Result<HashSet<String>, SchemaError>;
}

#[derive(Debug, Default)]
pub struct MemoryStore {
    records: std::sync::Mutex<BTreeMap<(RecordKind, String), StoredRecord>>,
    draft_pruned_at_secs: std::sync::atomic::AtomicU64,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl RuntimeStore for MemoryStore {
    fn adopt_feedback(
        &self,
        workflow_id: &str,
        feedback: &Value,
        preview: &StoredRecord,
    ) -> Result<bool, SchemaError> {
        let mut records = self.records.lock().map_err(|_| SchemaError::Busy)?;
        let Some(record) = records.get_mut(&(RecordKind::Workflow, workflow_id.to_owned())) else {
            return Ok(false);
        };
        if !feedback_adoptable(&record.payload, feedback) {
            return Ok(false);
        }
        merge_feedback(&mut record.payload, feedback);
        records.insert((preview.kind, preview.id.clone()), preview.clone());
        Ok(true)
    }
    fn save_feedback(&self, workflow_id: &str, feedback: &Value) -> Result<bool, SchemaError> {
        let mut records = self.records.lock().map_err(|_| SchemaError::Busy)?;
        let Some(record) = records.get_mut(&(RecordKind::Workflow, workflow_id.to_owned())) else {
            return Ok(false);
        };
        merge_feedback(&mut record.payload, feedback);
        Ok(true)
    }
    fn get(&self, kind: RecordKind, id: &str) -> Result<Option<StoredRecord>, SchemaError> {
        Ok(self
            .records
            .lock()
            .map_err(|_| SchemaError::Busy)?
            .get(&(kind, id.to_owned()))
            .cloned())
    }

    fn put(&self, record: &StoredRecord) -> Result<(), SchemaError> {
        let mut records = self.records.lock().map_err(|_| SchemaError::Busy)?;
        let mut record = record.clone();
        if record.kind == RecordKind::Workflow
            && let Some(history) = records
                .get(&(record.kind, record.id.clone()))
                .and_then(|previous| previous.payload.get("feedback_history"))
                .filter(|v| v.is_array())
        {
            record.payload["feedback_history"] = history.clone();
        }
        records.insert((record.kind, record.id.clone()), record);
        Ok(())
    }

    fn set_status(
        &self,
        kind: RecordKind,
        id: &str,
        status: &str,
        now: f64,
    ) -> Result<bool, SchemaError> {
        let mut records = self.records.lock().map_err(|_| SchemaError::Busy)?;
        let Some(record) = records.get_mut(&(kind, id.to_owned())) else {
            return Ok(false);
        };
        record.status = Some(status.to_owned());
        if let Some(object) = record.payload.as_object_mut() {
            object.insert("status".into(), Value::String(status.to_owned()));
            object.insert("updated_at".into(), serde_json::json!(now));
        }
        Ok(true)
    }

    fn list_recent(
        &self,
        kind: RecordKind,
        limit: usize,
    ) -> Result<Vec<StoredRecord>, SchemaError> {
        let mut records: Vec<_> = self
            .records
            .lock()
            .map_err(|_| SchemaError::Busy)?
            .values()
            .filter(|record| record.kind == kind)
            .cloned()
            .collect();
        records.sort_by(|a, b| {
            updated_at(&b.payload)
                .total_cmp(&updated_at(&a.payload))
                .then_with(|| a.id.cmp(&b.id))
        });
        records.truncate(limit);
        Ok(records)
    }

    fn list_workflows(&self, query: &WorkflowQuery) -> Result<Vec<StoredRecord>, SchemaError> {
        let mut records: Vec<_> = self
            .records
            .lock()
            .map_err(|_| SchemaError::Busy)?
            .values()
            .filter(|record| matches_workflow_query(record, query))
            .cloned()
            .collect();
        records.sort_by(|a, b| {
            updated_at(&b.payload)
                .total_cmp(&updated_at(&a.payload))
                .then_with(|| a.id.cmp(&b.id))
        });
        records.truncate(query.limit);
        Ok(records)
    }

    fn replace_draft(
        &self,
        old_id: &str,
        new_record: &StoredRecord,
    ) -> Result<ReplaceDraftOutcome, SchemaError> {
        let mut records = self.records.lock().map_err(|_| SchemaError::Busy)?;
        let Some(existing) = records.get(&(RecordKind::Workflow, old_id.to_owned())) else {
            return Ok(ReplaceDraftOutcome::NotFound);
        };
        let status = existing
            .status
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| existing.payload.get("status").and_then(Value::as_str))
            .unwrap_or("")
            .to_owned();
        let is_draft = is_workflow_draft(&existing.payload);
        if status != "preview_ready" || !is_draft {
            return Ok(ReplaceDraftOutcome::NotReplaceable { status, is_draft });
        }
        let old = records
            .remove(&(RecordKind::Workflow, old_id.to_owned()))
            .expect("existing draft checked above");
        records.insert((new_record.kind, new_record.id.clone()), new_record.clone());
        Ok(ReplaceDraftOutcome::Replaced(old))
    }

    fn delete_draft_if_eligible(
        &self,
        draft_id: &str,
        max_updated_at: Option<f64>,
    ) -> Result<Option<StoredRecord>, SchemaError> {
        let mut records = self.records.lock().map_err(|_| SchemaError::Busy)?;
        let key = (RecordKind::Workflow, draft_id.to_owned());
        let eligible = records.get(&key).is_some_and(|existing| {
            let status = existing
                .status
                .as_deref()
                .filter(|s| !s.is_empty())
                .or_else(|| existing.payload.get("status").and_then(Value::as_str))
                .unwrap_or("");
            is_prunable_unsent_draft(status, &existing.payload)
                && max_updated_at.is_none_or(|cutoff| updated_at(&existing.payload) < cutoff)
        });
        if !eligible {
            return Ok(None);
        }
        Ok(records.remove(&key))
    }

    fn list_prunable_draft_ids(
        &self,
        cutoff_unix: f64,
        max_keep: usize,
        exclude_ids: &[String],
    ) -> Result<Vec<String>, SchemaError> {
        let records = self.records.lock().map_err(|_| SchemaError::Busy)?;
        let mut drafts: Vec<(f64, String)> = records
            .values()
            .filter(|rec| {
                let status = rec
                    .status
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| rec.payload.get("status").and_then(Value::as_str))
                    .unwrap_or("");
                rec.kind == RecordKind::Workflow
                    && !exclude_ids.iter().any(|ex| ex == &rec.id)
                    && is_prunable_unsent_draft(status, &rec.payload)
            })
            .map(|rec| (updated_at(&rec.payload), rec.id.clone()))
            .collect();
        drafts.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut out = Vec::new();
        let mut kept_fresh = 0usize;
        for (ts, id) in drafts {
            if ts < cutoff_unix {
                out.push(id);
            } else if kept_fresh < max_keep {
                kept_fresh += 1;
            } else {
                out.push(id);
            }
        }
        Ok(out)
    }

    fn has_expired_drafts(&self, cutoff_unix: f64) -> Result<bool, SchemaError> {
        let records = self.records.lock().map_err(|_| SchemaError::Busy)?;
        Ok(records.values().any(|rec| {
            let status = rec
                .status
                .as_deref()
                .filter(|s| !s.is_empty())
                .or_else(|| rec.payload.get("status").and_then(Value::as_str))
                .unwrap_or("");
            rec.kind == RecordKind::Workflow
                && is_prunable_unsent_draft(status, &rec.payload)
                && updated_at(&rec.payload) < cutoff_unix
        }))
    }

    fn count_prunable_drafts(&self) -> Result<usize, SchemaError> {
        let records = self.records.lock().map_err(|_| SchemaError::Busy)?;
        Ok(records
            .values()
            .filter(|rec| {
                let status = rec
                    .status
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| rec.payload.get("status").and_then(Value::as_str))
                    .unwrap_or("");
                rec.kind == RecordKind::Workflow && is_prunable_unsent_draft(status, &rec.payload)
            })
            .count())
    }

    fn claim_draft_prune_window(&self, now_unix: u64, interval_secs: u64) -> bool {
        claim_periodic_window(&self.draft_pruned_at_secs, now_unix, interval_secs)
    }

    fn find_referenced_artifact_names(
        &self,
        candidates: &[String],
    ) -> Result<HashSet<String>, SchemaError> {
        if candidates.is_empty() {
            return Ok(HashSet::new());
        }
        let candidate_set: HashSet<&str> = candidates.iter().map(String::as_str).collect();
        let mut found = HashSet::new();
        let records = self.records.lock().map_err(|_| SchemaError::Busy)?;
        for rec in records.values() {
            collect_matching_artifact_refs(&rec.payload, &candidate_set, &mut found);
            if found.len() == candidate_set.len() {
                break;
            }
        }
        Ok(found)
    }
}

pub struct SqliteStore<'a> {
    pub db: &'a RuntimeDb,
}

impl<'a> SqliteStore<'a> {
    pub fn new(db: &'a RuntimeDb) -> Self {
        Self { db }
    }

    fn table(kind: RecordKind) -> (&'static str, &'static str) {
        kind.table()
    }
}

impl RuntimeStore for SqliteStore<'_> {
    fn adopt_feedback(
        &self,
        workflow_id: &str,
        feedback: &Value,
        preview: &StoredRecord,
    ) -> Result<bool, SchemaError> {
        let tx = self.db.connection.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE workflows SET payload=payload WHERE workflow_id=?1",
            [workflow_id],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        let raw: String = tx.query_row(
            "SELECT payload FROM workflows WHERE workflow_id=?1",
            [workflow_id],
            |row| row.get(0),
        )?;
        let mut payload: Value = serde_json::from_str(&raw)?;
        if !feedback_adoptable(&payload, feedback) {
            return Ok(false);
        }
        merge_feedback(&mut payload, feedback);
        put_record(&tx, preview)?;
        tx.execute("UPDATE workflows SET payload=json_set(payload,'$.feedback_history',json(?2)) WHERE workflow_id=?1",
            rusqlite::params![workflow_id, payload["feedback_history"].to_string()])?;
        tx.commit()?;
        Ok(true)
    }
    fn save_feedback(&self, workflow_id: &str, feedback: &Value) -> Result<bool, SchemaError> {
        let tx = self.db.connection.unchecked_transaction()?;
        // An UPDATE acquires the write lock before reading; only feedback_history changes.
        let changed = tx.execute(
            "UPDATE workflows SET payload=json_set(payload,'$.feedback_history',
             COALESCE(json_extract(payload,'$.feedback_history'),json('[]')))
             WHERE workflow_id=?1",
            [workflow_id],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        let raw: String = tx.query_row(
            "SELECT payload FROM workflows WHERE workflow_id=?1",
            [workflow_id],
            |row| row.get(0),
        )?;
        let mut payload: Value = serde_json::from_str(&raw)?;
        merge_feedback(&mut payload, feedback);
        tx.execute(
            "UPDATE workflows SET payload=json_set(payload,'$.feedback_history',json(?2))
             WHERE workflow_id=?1",
            rusqlite::params![workflow_id, payload["feedback_history"].to_string()],
        )?;
        tx.commit()?;
        Ok(true)
    }
    fn get(&self, kind: RecordKind, id: &str) -> Result<Option<StoredRecord>, SchemaError> {
        use rusqlite::OptionalExtension;
        let (table, key) = Self::table(kind);
        let sql = format!("SELECT payload, status FROM {table} WHERE {key}=?1");
        let mut statement = self.db.connection.prepare_cached(&sql)?;
        let row: Option<(String, Option<String>)> = statement
            .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let Some((raw_payload, status)) = row else {
            return Ok(None);
        };
        let payload: Value = serde_json::from_str(&raw_payload)?;
        Ok(Some(StoredRecord {
            kind,
            id: id.to_owned(),
            status,
            payload,
        }))
    }

    fn put(&self, record: &StoredRecord) -> Result<(), SchemaError> {
        put_record(&self.db.connection, record)
    }

    fn set_status(
        &self,
        kind: RecordKind,
        id: &str,
        status: &str,
        now: f64,
    ) -> Result<bool, SchemaError> {
        let (table, key) = Self::table(kind);
        let sql = format!(
            "UPDATE {table} SET status=?1, updated_at=?2,
            payload=json_set(payload,'$.status',?1,'$.updated_at',?2) WHERE {key}=?3"
        );
        let mut statement = self.db.connection.prepare_cached(&sql)?;
        let changed = statement.execute(rusqlite::params![status, now, id])?;
        Ok(changed == 1)
    }

    fn list_recent(
        &self,
        kind: RecordKind,
        limit: usize,
    ) -> Result<Vec<StoredRecord>, SchemaError> {
        let (table, key) = Self::table(kind);
        let sql = format!(
            "SELECT {key}, payload, status FROM {table}
            ORDER BY updated_at DESC, {key} ASC LIMIT ?1"
        );
        let mut statement = self.db.connection.prepare_cached(&sql)?;
        let rows = statement.query_map([limit as i64], |row| {
            let id: String = row.get(0)?;
            let payload: String = row.get(1)?;
            let status: Option<String> = row.get(2)?;
            Ok((id, payload, status))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (id, payload, status) = row?;
            let payload: Value = serde_json::from_str(&payload)?;
            records.push(StoredRecord {
                kind,
                id,
                status,
                payload,
            });
        }
        Ok(records)
    }

    fn list_workflows(&self, query: &WorkflowQuery) -> Result<Vec<StoredRecord>, SchemaError> {
        use rusqlite::types::Value as SqlValue;
        let mut clauses: Vec<String> = Vec::new();
        let mut params: Vec<SqlValue> = Vec::new();
        if !query.include_drafts {
            clauses.push("is_draft = 0".into());
        }
        if !query.statuses.is_empty() {
            let placeholders = (0..query.statuses.len())
                .map(|_| "?")
                .collect::<Vec<_>>()
                .join(",");
            clauses.push(format!(
                "COALESCE(NULLIF(status,''), json_extract(payload,'$.status')) IN ({placeholders})"
            ));
            for s in &query.statuses {
                params.push(SqlValue::Text(s.clone()));
            }
        }
        if !query.origins.is_empty() {
            let placeholders = (0..query.origins.len())
                .map(|_| "?")
                .collect::<Vec<_>>()
                .join(",");
            clauses.push(format!(
                "json_extract(payload,'$.origin') IN ({placeholders})"
            ));
            for o in &query.origins {
                params.push(SqlValue::Text(o.clone()));
            }
        }
        if !query.source_types.is_empty() {
            let placeholders = (0..query.source_types.len())
                .map(|_| "?")
                .collect::<Vec<_>>()
                .join(",");
            clauses.push(format!(
                "COALESCE(NULLIF(source_type,''), json_extract(payload,'$.source_type')) IN ({placeholders})"
            ));
            for st in &query.source_types {
                params.push(SqlValue::Text(st.clone()));
            }
        }
        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", clauses.join(" AND "))
        };
        params.push(SqlValue::Integer(query.limit as i64));
        let sql = format!(
            "SELECT workflow_id, payload, status FROM workflows{where_sql} \
             ORDER BY updated_at DESC, workflow_id ASC LIMIT ?"
        );
        let mut statement = self.db.connection.prepare(&sql)?;
        let rows = statement.query_map(rusqlite::params_from_iter(params), |row| {
            let id: String = row.get(0)?;
            let payload: String = row.get(1)?;
            let status: Option<String> = row.get(2)?;
            Ok((id, payload, status))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (id, payload, status) = row?;
            let payload: Value = serde_json::from_str(&payload)?;
            records.push(StoredRecord {
                kind: RecordKind::Workflow,
                id,
                status,
                payload,
            });
        }
        Ok(records)
    }

    fn replace_draft(
        &self,
        old_id: &str,
        new_record: &StoredRecord,
    ) -> Result<ReplaceDraftOutcome, SchemaError> {
        let tx = self.db.connection.unchecked_transaction()?;
        // 先用空写语句获取写锁，消除先读后写 TOCTOU
        let changed = tx.execute(
            "UPDATE workflows SET payload=payload WHERE workflow_id=?1",
            [old_id],
        )?;
        if changed == 0 {
            return Ok(ReplaceDraftOutcome::NotFound);
        }
        let (raw_payload, col_status): (String, Option<String>) = tx.query_row(
            "SELECT payload, status FROM workflows WHERE workflow_id=?1",
            [old_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let old_payload: Value = serde_json::from_str(&raw_payload)?;
        let status = col_status
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| old_payload.get("status").and_then(Value::as_str))
            .unwrap_or("")
            .to_owned();
        let is_draft = is_workflow_draft(&old_payload);
        if status != "preview_ready" || !is_draft {
            return Ok(ReplaceDraftOutcome::NotReplaceable { status, is_draft });
        }
        put_record(&tx, new_record)?;
        tx.execute("DELETE FROM workflows WHERE workflow_id=?1", [old_id])?;
        tx.commit()?;
        Ok(ReplaceDraftOutcome::Replaced(StoredRecord {
            kind: RecordKind::Workflow,
            id: old_id.to_owned(),
            status: col_status,
            payload: old_payload,
        }))
    }

    fn delete_draft_if_eligible(
        &self,
        draft_id: &str,
        max_updated_at: Option<f64>,
    ) -> Result<Option<StoredRecord>, SchemaError> {
        let tx = self.db.connection.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE workflows SET payload=payload WHERE workflow_id=?1",
            [draft_id],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        let (raw_payload, col_status): (String, Option<String>) = tx.query_row(
            "SELECT payload, status FROM workflows WHERE workflow_id=?1",
            [draft_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let payload: Value = serde_json::from_str(&raw_payload)?;
        let status = col_status
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| payload.get("status").and_then(Value::as_str))
            .unwrap_or("");
        if !is_prunable_unsent_draft(status, &payload)
            || max_updated_at.is_some_and(|cutoff| updated_at(&payload) >= cutoff)
        {
            return Ok(None);
        }
        tx.execute("DELETE FROM workflows WHERE workflow_id=?1", [draft_id])?;
        tx.commit()?;
        Ok(Some(StoredRecord {
            kind: RecordKind::Workflow,
            id: draft_id.to_owned(),
            status: col_status,
            payload,
        }))
    }

    fn list_prunable_draft_ids(
        &self,
        cutoff_unix: f64,
        max_keep: usize,
        exclude_ids: &[String],
    ) -> Result<Vec<String>, SchemaError> {
        // 命中 v29 部分索引 workflows_draft_updated (WHERE is_draft = 1)，只扫草稿行且已按 updated_at DESC 排好序
        let mut statement = self.db.connection.prepare_cached(
            "SELECT workflow_id, updated_at, status, payload FROM workflows \
             WHERE is_draft = 1 \
             ORDER BY updated_at DESC, workflow_id ASC",
        )?;
        let rows = statement.query_map([], |row| {
            let id: String = row.get(0)?;
            let ts: f64 = row.get(1)?;
            let status: Option<String> = row.get(2)?;
            let raw: String = row.get(3)?;
            Ok((id, ts, status, raw))
        })?;
        let mut out = Vec::new();
        let mut kept_fresh = 0usize;
        for row in rows {
            let (id, ts, col_status, raw) = row?;
            if exclude_ids.iter().any(|ex| ex == &id) {
                continue;
            }
            let Ok(payload) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let status = col_status
                .as_deref()
                .filter(|s| !s.is_empty())
                .or_else(|| payload.get("status").and_then(Value::as_str))
                .unwrap_or("");
            if !is_prunable_unsent_draft(status, &payload) {
                continue;
            }
            if ts < cutoff_unix {
                out.push(id);
            } else if kept_fresh < max_keep {
                kept_fresh += 1;
            } else {
                out.push(id);
            }
        }
        Ok(out)
    }

    fn has_expired_drafts(&self, cutoff_unix: f64) -> Result<bool, SchemaError> {
        use rusqlite::OptionalExtension;
        // 命中 v29 部分索引 workflows_draft_updated (WHERE is_draft = 1 AND updated_at < ?1)
        let mut statement = self.db.connection.prepare_cached(
            "SELECT 1 FROM workflows \
             WHERE is_draft = 1 \
               AND updated_at < ?1 \
               AND ( \
                 COALESCE(NULLIF(status,''), json_extract(payload,'$.status')) = 'preview_ready' \
                 OR ( \
                   COALESCE(NULLIF(status,''), json_extract(payload,'$.status')) = 'cancelled' \
                   AND json_type(payload,'$.send_result') IS NULL \
                 ) \
               ) \
             LIMIT 1",
        )?;
        let hit: Option<i64> = statement
            .query_row([cutoff_unix], |row| row.get(0))
            .optional()?;
        Ok(hit.is_some())
    }

    fn count_prunable_drafts(&self) -> Result<usize, SchemaError> {
        let mut statement = self.db.connection.prepare_cached(
            "SELECT COUNT(*) FROM workflows \
             WHERE is_draft = 1 \
               AND ( \
                 COALESCE(NULLIF(status,''), json_extract(payload,'$.status')) = 'preview_ready' \
                 OR ( \
                   COALESCE(NULLIF(status,''), json_extract(payload,'$.status')) = 'cancelled' \
                   AND json_type(payload,'$.send_result') IS NULL \
                 ) \
               )",
        )?;
        let count: i64 = statement.query_row([], |row| row.get(0))?;
        Ok(count.max(0) as usize)
    }

    fn claim_draft_prune_window(&self, now_unix: u64, interval_secs: u64) -> bool {
        claim_periodic_window(&self.db.draft_pruned_at_secs, now_unix, interval_secs)
    }

    fn find_referenced_artifact_names(
        &self,
        candidates: &[String],
    ) -> Result<HashSet<String>, SchemaError> {
        self.find_referenced_artifact_names_with_hook(candidates, None)
    }
}

impl SqliteStore<'_> {
    fn find_referenced_artifact_names_with_hook(
        &self,
        candidates: &[String],
        mid_scan_hook: Option<&(dyn Fn() + Send + Sync)>,
    ) -> Result<HashSet<String>, SchemaError> {
        let mut unique: Vec<&str> = Vec::with_capacity(candidates.len());
        for name in candidates {
            if !name.is_empty() && !unique.contains(&name.as_str()) {
                unique.push(name.as_str());
            }
        }
        if unique.is_empty() {
            return Ok(HashSet::new());
        }
        let target_set: HashSet<&str> = unique.iter().copied().collect();
        let mut found = HashSet::new();
        let mut hook_fired = false;
        // 多文件名合并为单遍只读扫描：每行在 SQLite 只读一次 payload 溢出页（零拷贝借用 `&str`），
        // 避免 `OR instr(payload,?1) OR instr(payload,?2)...` 反复读取大行溢出链；
        // 仅当子串命中时才反序列化该行 JSON 做精确 basename 复核。
        for (table_idx, sql) in [
            "SELECT gcode_path, payload FROM workflows",
            "SELECT gcode_path, payload FROM calibrations",
        ]
        .into_iter()
        .enumerate()
        {
            let mut stmt = self.db.connection.prepare_cached(sql)?;
            let mut rows = stmt.query([])?;
            let mut scanned_rows = 0usize;
            while let Some(row) = rows.next()? {
                scanned_rows += 1;
                if table_idx == 0
                    && !hook_fired
                    && scanned_rows == 100
                    && let Some(hook) = mid_scan_hook
                {
                    hook_fired = true;
                    hook();
                }
                // 读不出来的行不知道引用了谁：报错让调用方整批不删，不能当成没有引用
                if let Some(path) = row
                    .get_ref(0)?
                    .as_str_or_null()
                    .map_err(rusqlite::Error::from)?
                {
                    record_matching_ref(path, &target_set, &mut found);
                    if found.len() == target_set.len() {
                        return Ok(found);
                    }
                }
                let raw = row.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
                if !unique
                    .iter()
                    .any(|name| !found.contains(*name) && raw.contains(*name))
                {
                    continue;
                }
                match serde_json::from_str::<Value>(raw) {
                    Ok(parsed) => collect_matching_artifact_refs(&parsed, &target_set, &mut found),
                    // 解析失败时保守按已引用处理，绝不误删
                    Err(_) => {
                        for name in &unique {
                            if raw.contains(*name) {
                                found.insert((*name).to_owned());
                            }
                        }
                    }
                }
                if found.len() == target_set.len() {
                    return Ok(found);
                }
            }
        }
        Ok(found)
    }
}

/// 读写分离 SQLite 存储：
/// - `write_db` 承接短写事务（`put`/`set_status`/`replace_draft` 等）；
/// - `read_db` 承接高频点查与列表（`get`/`list_recent`/`list_workflows` 等）；
/// - `scan_db` 是独立的只读 WAL 连接，专供大表引用扫描（`find_referenced_artifact_names`），
///   扫描期间既不占 `write_db` 也不占 `read_db`，确保急停/取消读库与落库零排队等待；
///   内存库无独立文件句柄时自动回退到主连接。
pub struct SplitSqliteStore {
    write_db: std::sync::Arc<std::sync::Mutex<RuntimeDb>>,
    read_db: Option<std::sync::Arc<std::sync::Mutex<RuntimeDb>>>,
    scan_db: Option<std::sync::Arc<std::sync::Mutex<RuntimeDb>>>,
    draft_pruned_at_secs: std::sync::atomic::AtomicU64,
    #[cfg(any(test, feature = "test-sql-access"))]
    scan_row_hook: std::sync::Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
}

impl SplitSqliteStore {
    pub fn new(
        write_db: std::sync::Arc<std::sync::Mutex<RuntimeDb>>,
        read_db: Option<std::sync::Arc<std::sync::Mutex<RuntimeDb>>>,
    ) -> Self {
        let scan_db = write_db
            .lock()
            .ok()
            .and_then(|guard| guard.open_readonly().ok().flatten())
            .map(|ro| std::sync::Arc::new(std::sync::Mutex::new(ro)));
        Self {
            write_db,
            read_db,
            scan_db,
            draft_pruned_at_secs: std::sync::atomic::AtomicU64::new(0),
            #[cfg(any(test, feature = "test-sql-access"))]
            scan_row_hook: std::sync::Mutex::new(None),
        }
    }

    /// 仅供跨 crate 测试在大库扫描中途确定性注入同步钩子（验证扫描期间取消不等待扫描锁）。
    #[cfg(any(test, feature = "test-sql-access"))]
    pub fn set_scan_row_hook_for_test(&self, hook: Option<std::sync::Arc<dyn Fn() + Send + Sync>>) {
        if let Ok(mut guard) = self.scan_row_hook.lock() {
            *guard = hook;
        }
    }

    fn lock_read(&self) -> Result<std::sync::MutexGuard<'_, RuntimeDb>, SchemaError> {
        match self.read_db.as_ref() {
            Some(read) => read.lock().map_err(|_| SchemaError::Busy),
            None => self.write_db.lock().map_err(|_| SchemaError::Busy),
        }
    }

    fn lock_scan(&self) -> Result<std::sync::MutexGuard<'_, RuntimeDb>, SchemaError> {
        match self.scan_db.as_ref().or(self.read_db.as_ref()) {
            Some(scan) => scan.lock().map_err(|_| SchemaError::Busy),
            None => self.write_db.lock().map_err(|_| SchemaError::Busy),
        }
    }

    fn lock_write(&self) -> Result<std::sync::MutexGuard<'_, RuntimeDb>, SchemaError> {
        self.write_db.lock().map_err(|_| SchemaError::Busy)
    }
}

impl RuntimeStore for SplitSqliteStore {
    fn adopt_feedback(
        &self,
        workflow_id: &str,
        feedback: &Value,
        preview: &StoredRecord,
    ) -> Result<bool, SchemaError> {
        let db = self.lock_write()?;
        SqliteStore::new(&db).adopt_feedback(workflow_id, feedback, preview)
    }

    fn save_feedback(&self, workflow_id: &str, feedback: &Value) -> Result<bool, SchemaError> {
        let db = self.lock_write()?;
        SqliteStore::new(&db).save_feedback(workflow_id, feedback)
    }

    fn get(&self, kind: RecordKind, id: &str) -> Result<Option<StoredRecord>, SchemaError> {
        let db = self.lock_read()?;
        SqliteStore::new(&db).get(kind, id)
    }

    fn put(&self, record: &StoredRecord) -> Result<(), SchemaError> {
        let db = self.lock_write()?;
        SqliteStore::new(&db).put(record)
    }

    fn set_status(
        &self,
        kind: RecordKind,
        id: &str,
        status: &str,
        now: f64,
    ) -> Result<bool, SchemaError> {
        let db = self.lock_write()?;
        SqliteStore::new(&db).set_status(kind, id, status, now)
    }

    fn list_recent(
        &self,
        kind: RecordKind,
        limit: usize,
    ) -> Result<Vec<StoredRecord>, SchemaError> {
        let db = self.lock_read()?;
        SqliteStore::new(&db).list_recent(kind, limit)
    }

    fn list_workflows(&self, query: &WorkflowQuery) -> Result<Vec<StoredRecord>, SchemaError> {
        let db = self.lock_read()?;
        SqliteStore::new(&db).list_workflows(query)
    }

    fn replace_draft(
        &self,
        old_id: &str,
        new_record: &StoredRecord,
    ) -> Result<ReplaceDraftOutcome, SchemaError> {
        let db = self.lock_write()?;
        SqliteStore::new(&db).replace_draft(old_id, new_record)
    }

    fn delete_draft_if_eligible(
        &self,
        draft_id: &str,
        max_updated_at: Option<f64>,
    ) -> Result<Option<StoredRecord>, SchemaError> {
        let db = self.lock_write()?;
        SqliteStore::new(&db).delete_draft_if_eligible(draft_id, max_updated_at)
    }

    fn list_prunable_draft_ids(
        &self,
        cutoff_unix: f64,
        max_keep: usize,
        exclude_ids: &[String],
    ) -> Result<Vec<String>, SchemaError> {
        let db = self.lock_read()?;
        SqliteStore::new(&db).list_prunable_draft_ids(cutoff_unix, max_keep, exclude_ids)
    }

    fn has_expired_drafts(&self, cutoff_unix: f64) -> Result<bool, SchemaError> {
        let db = self.lock_read()?;
        SqliteStore::new(&db).has_expired_drafts(cutoff_unix)
    }

    fn count_prunable_drafts(&self) -> Result<usize, SchemaError> {
        let db = self.lock_read()?;
        SqliteStore::new(&db).count_prunable_drafts()
    }

    fn claim_draft_prune_window(&self, now_unix: u64, interval_secs: u64) -> bool {
        claim_periodic_window(&self.draft_pruned_at_secs, now_unix, interval_secs)
    }

    fn find_referenced_artifact_names(
        &self,
        candidates: &[String],
    ) -> Result<HashSet<String>, SchemaError> {
        // 走独立只读 WAL 连接 scan_db，扫描期间不占 write_db 也不占 read_db，绝不阻塞取消/急停
        let db = self.lock_scan()?;
        #[cfg(any(test, feature = "test-sql-access"))]
        let hook = self.scan_row_hook.lock().ok().and_then(|g| g.clone());
        #[cfg(any(test, feature = "test-sql-access"))]
        return SqliteStore::new(&db)
            .find_referenced_artifact_names_with_hook(candidates, hook.as_deref());
        #[cfg(not(any(test, feature = "test-sql-access")))]
        SqliteStore::new(&db).find_referenced_artifact_names(candidates)
    }
}

impl RuntimeStore for std::sync::Mutex<RuntimeDb> {
    fn adopt_feedback(
        &self,
        workflow_id: &str,
        feedback: &Value,
        preview: &StoredRecord,
    ) -> Result<bool, SchemaError> {
        let db = self.lock().map_err(|_| SchemaError::Busy)?;
        SqliteStore::new(&db).adopt_feedback(workflow_id, feedback, preview)
    }
    fn save_feedback(&self, workflow_id: &str, feedback: &Value) -> Result<bool, SchemaError> {
        let db = self.lock().map_err(|_| SchemaError::Busy)?;
        SqliteStore::new(&db).save_feedback(workflow_id, feedback)
    }
    fn get(&self, kind: RecordKind, id: &str) -> Result<Option<StoredRecord>, SchemaError> {
        let db = self.lock().map_err(|_| SchemaError::Busy)?;
        SqliteStore::new(&db).get(kind, id)
    }

    fn put(&self, record: &StoredRecord) -> Result<(), SchemaError> {
        let db = self.lock().map_err(|_| SchemaError::Busy)?;
        SqliteStore::new(&db).put(record)
    }

    fn set_status(
        &self,
        kind: RecordKind,
        id: &str,
        status: &str,
        now: f64,
    ) -> Result<bool, SchemaError> {
        let db = self.lock().map_err(|_| SchemaError::Busy)?;
        SqliteStore::new(&db).set_status(kind, id, status, now)
    }

    fn list_recent(
        &self,
        kind: RecordKind,
        limit: usize,
    ) -> Result<Vec<StoredRecord>, SchemaError> {
        let db = self.lock().map_err(|_| SchemaError::Busy)?;
        SqliteStore::new(&db).list_recent(kind, limit)
    }

    fn list_workflows(&self, query: &WorkflowQuery) -> Result<Vec<StoredRecord>, SchemaError> {
        let db = self.lock().map_err(|_| SchemaError::Busy)?;
        SqliteStore::new(&db).list_workflows(query)
    }

    fn replace_draft(
        &self,
        old_id: &str,
        new_record: &StoredRecord,
    ) -> Result<ReplaceDraftOutcome, SchemaError> {
        let db = self.lock().map_err(|_| SchemaError::Busy)?;
        SqliteStore::new(&db).replace_draft(old_id, new_record)
    }

    fn delete_draft_if_eligible(
        &self,
        draft_id: &str,
        max_updated_at: Option<f64>,
    ) -> Result<Option<StoredRecord>, SchemaError> {
        let db = self.lock().map_err(|_| SchemaError::Busy)?;
        SqliteStore::new(&db).delete_draft_if_eligible(draft_id, max_updated_at)
    }

    fn list_prunable_draft_ids(
        &self,
        cutoff_unix: f64,
        max_keep: usize,
        exclude_ids: &[String],
    ) -> Result<Vec<String>, SchemaError> {
        let db = self.lock().map_err(|_| SchemaError::Busy)?;
        SqliteStore::new(&db).list_prunable_draft_ids(cutoff_unix, max_keep, exclude_ids)
    }

    fn has_expired_drafts(&self, cutoff_unix: f64) -> Result<bool, SchemaError> {
        let db = self.lock().map_err(|_| SchemaError::Busy)?;
        SqliteStore::new(&db).has_expired_drafts(cutoff_unix)
    }

    fn count_prunable_drafts(&self) -> Result<usize, SchemaError> {
        let db = self.lock().map_err(|_| SchemaError::Busy)?;
        SqliteStore::new(&db).count_prunable_drafts()
    }

    fn claim_draft_prune_window(&self, now_unix: u64, interval_secs: u64) -> bool {
        self.lock()
            .map(|db| SqliteStore::new(&db).claim_draft_prune_window(now_unix, interval_secs))
            .unwrap_or(false)
    }

    fn find_referenced_artifact_names(
        &self,
        candidates: &[String],
    ) -> Result<HashSet<String>, SchemaError> {
        let db = self.lock().map_err(|_| SchemaError::Busy)?;
        SqliteStore::new(&db).find_referenced_artifact_names(candidates)
    }
}

pub fn feedback_adoptable(payload: &Value, feedback: &Value) -> bool {
    payload["stale"] != true
        && !matches!(
            payload["status"].as_str(),
            Some("sending" | "running" | "preparing")
        )
        && payload["feedback_history"]
            .as_array()
            .is_some_and(|entries| {
                entries.iter().any(|entry| {
                    entry["feedback_id"] == feedback["feedback_id"]
                        && entry["adopted_params"].is_null()
                })
            })
}

pub fn merge_feedback(payload: &mut Value, feedback: &Value) {
    if !payload["feedback_history"].is_array() {
        payload["feedback_history"] = serde_json::json!([]);
    }
    let history = payload["feedback_history"].as_array_mut().unwrap();
    if let Some(existing) = history
        .iter_mut()
        .find(|item| item["feedback_id"] == feedback["feedback_id"])
    {
        // Adoption is monotonic: concurrent stale responses cannot erase a completed adoption.
        if existing["adopted_params"].is_null() && !feedback["adopted_params"].is_null() {
            *existing = feedback.clone();
        }
    } else {
        history.push(feedback.clone());
    }
}

pub fn coerce_numeric_to_f64(v: &mut Value) {
    if let Value::String(s) = v
        && let Ok(num) = s.trim().parse::<f64>()
    {
        *v = serde_json::json!(num);
    }
}

pub fn coerce_numeric_to_i64(v: &mut Value) {
    if let Value::String(s) = v {
        if let Ok(num) = s.trim().parse::<f64>() {
            *v = serde_json::json!(num.trunc() as i64);
        }
    } else if let Value::Number(n) = v
        && let Some(f) = n.as_f64()
    {
        *v = serde_json::json!(f.trunc() as i64);
    }
}

pub fn coerce_to_bool(v: &mut Value) {
    if let Value::String(s) = v {
        let trimmed = s.trim().to_ascii_lowercase();
        if matches!(trimmed.as_str(), "true" | "1" | "yes") {
            *v = Value::Bool(true);
        } else if matches!(trimmed.as_str(), "false" | "0" | "no") {
            *v = Value::Bool(false);
        }
    } else if let Value::Number(n) = v {
        if n.as_i64() == Some(1) {
            *v = Value::Bool(true);
        } else if n.as_i64() == Some(0) {
            *v = Value::Bool(false);
        }
    }
}

pub fn decode_workflow(payload: &Value) -> Result<WorkflowRecord, (bool, String)> {
    let mut normalized = payload.clone();
    if let Some(input) = normalized.get_mut("input").and_then(Value::as_object_mut) {
        if let Some(t) = input.get_mut("thickness_mm") {
            coerce_numeric_to_f64(t);
        }
        if let Some(fs) = input.get_mut("font_size") {
            coerce_numeric_to_i64(fs);
        }
        if let Some(port) = input.get_mut("network_telnet_port") {
            coerce_numeric_to_i64(port);
        }
    }
    if let Some(snapshot) = normalized
        .get_mut("confirmation_snapshot")
        .and_then(Value::as_object_mut)
    {
        for key in ["pixel_size_mm", "overscan_mm", "power_percent"] {
            if let Some(v) = snapshot.get_mut(key) {
                coerce_numeric_to_f64(v);
            }
        }
        for key in [
            "threshold",
            "laser_min_power",
            "laser_max_power",
            "travel_rate",
            "s_max",
            "feed_rate",
            "passes",
            "power",
        ] {
            if let Some(v) = snapshot.get_mut(key) {
                coerce_numeric_to_i64(v);
            }
        }
        for key in ["invert", "bidirectional"] {
            if let Some(v) = snapshot.get_mut(key) {
                coerce_to_bool(v);
            }
        }
    }
    match serde_json::from_value::<WorkflowRecord>(normalized) {
        Ok(record) => Ok(record),
        Err(err) => Err((true, format!("workflow deserialization error: {err}"))),
    }
}

pub fn decode_calibration(payload: &Value) -> Result<CalibrationRecord, (bool, String)> {
    let mut normalized = payload.clone();
    if let Some(t) = normalized.get_mut("thickness_mm") {
        coerce_numeric_to_f64(t);
    }
    if let Some(conn) = normalized
        .get_mut("connection")
        .and_then(Value::as_object_mut)
        && let Some(timeout) = conn.get_mut("network_timeout")
    {
        coerce_numeric_to_f64(timeout);
    }
    if let Some(cell) = normalized
        .get_mut("selected_cell")
        .and_then(Value::as_object_mut)
        && let Some(cell_num) = cell.get_mut("cell_number")
    {
        coerce_numeric_to_i64(cell_num);
    }
    if normalized.get("selected_cell_number").is_none()
        && let Some(cell_num) = normalized.pointer("/selected_cell/cell_number").cloned()
    {
        normalized["selected_cell_number"] = cell_num;
    }
    match serde_json::from_value::<CalibrationRecord>(normalized) {
        Ok(record) => Ok(record),
        Err(err) => Err((true, format!("calibration deserialization error: {err}"))),
    }
}

pub(crate) fn numeric(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|n| n.is_finite())
}

pub(crate) fn updated_at(payload: &Value) -> f64 {
    numeric(payload.get("updated_at"))
        .or_else(|| numeric(payload.get("created_at")))
        .unwrap_or(0.0)
}

pub(crate) fn put_record(
    connection: &rusqlite::Connection,
    record: &StoredRecord,
) -> Result<(), SchemaError> {
    use rusqlite::types::Value as SqlValue;
    if !record.payload.is_object() || record.id.is_empty() {
        return Err(SchemaError::InvalidRecord(
            "record must have an id and object payload".into(),
        ));
    }
    let payload = &record.payload;
    let text = |pointer: &str| {
        payload
            .pointer(pointer)
            .and_then(Value::as_str)
            .map(|s| SqlValue::Text(s.into()))
            .unwrap_or(SqlValue::Null)
    };
    let real = |pointer: &str| SqlValue::from(numeric(payload.pointer(pointer)));
    let integer = |pointer: &str| {
        numeric(payload.pointer(pointer))
            .filter(|n| *n >= i64::MIN as f64 && *n < -(i64::MIN as f64))
            .map(|n| SqlValue::Integer(n.trunc() as i64))
            .unwrap_or(SqlValue::Null)
    };
    let stale = payload.get("stale").is_some_and(|v| v == true || v == 1);
    let is_draft = is_workflow_draft(payload);
    let id_val = SqlValue::Text(record.id.clone());
    let status_val = SqlValue::Text(record.status.clone().unwrap_or_default());
    let created_val = SqlValue::Real(numeric(payload.get("created_at")).unwrap_or(0.0));
    let updated_val = SqlValue::Real(updated_at(payload));
    let payload_val = SqlValue::Text(serde_json::to_string(payload)?);
    let (sql, values): (&'static str, Vec<SqlValue>) = match record.kind {
        RecordKind::Workflow => (
            "INSERT INTO workflows(workflow_id,status,created_at,updated_at,payload,source_type,material,laser_mode,connection_mode,gcode_path,gcode_sha256,thickness_mm,has_snapshot,stale,is_draft) \
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15) \
             ON CONFLICT(workflow_id) DO UPDATE SET \
             status=excluded.status,created_at=excluded.created_at,updated_at=excluded.updated_at,\
             payload=CASE WHEN json_type(workflows.payload,'$.feedback_history')='array' \
             THEN json_set(excluded.payload,'$.feedback_history',json_extract(workflows.payload,'$.feedback_history')) \
             ELSE excluded.payload END,\
             source_type=excluded.source_type,material=excluded.material,laser_mode=excluded.laser_mode,\
             connection_mode=excluded.connection_mode,gcode_path=excluded.gcode_path,gcode_sha256=excluded.gcode_sha256,\
             thickness_mm=excluded.thickness_mm,has_snapshot=excluded.has_snapshot,stale=excluded.stale,is_draft=excluded.is_draft",
            vec![
                id_val,
                status_val,
                created_val,
                updated_val,
                payload_val,
                text("/source_type"),
                text("/input/material"),
                text("/input/laser_mode"),
                text("/input/connection_mode"),
                text("/artifacts/gcode_file"),
                text("/artifacts/gcode_sha256"),
                real("/input/thickness_mm"),
                SqlValue::Integer(i64::from(
                    payload
                        .get("confirmation_snapshot")
                        .and_then(Value::as_object)
                        .is_some_and(|v| !v.is_empty()),
                )),
                SqlValue::Integer(i64::from(stale)),
                SqlValue::Integer(i64::from(is_draft)),
            ],
        ),
        RecordKind::Calibration => (
            "INSERT INTO calibrations(calibration_id,status,created_at,updated_at,payload,material,laser_mode,engraving_mode,matrix_kind,job_id,thickness_mm,gcode_path,selected_cell_number) \
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13) \
             ON CONFLICT(calibration_id) DO UPDATE SET \
             status=excluded.status,created_at=excluded.created_at,updated_at=excluded.updated_at,\
             payload=excluded.payload,material=excluded.material,laser_mode=excluded.laser_mode,\
             engraving_mode=excluded.engraving_mode,matrix_kind=excluded.matrix_kind,job_id=excluded.job_id,\
             thickness_mm=excluded.thickness_mm,gcode_path=excluded.gcode_path,selected_cell_number=excluded.selected_cell_number",
            vec![
                id_val,
                status_val,
                created_val,
                updated_val,
                payload_val,
                text("/material"),
                text("/laser_mode"),
                text("/engraving_mode"),
                text("/matrix_kind"),
                text("/job_id"),
                real("/thickness_mm"),
                text("/gcode_file"),
                integer("/selected_cell/cell_number"),
            ],
        ),
    };
    let change = crate::preview_watch::classify(connection, record)?;
    connection
        .prepare_cached(sql)?
        .execute(rusqlite::params_from_iter(values))?;
    change.publish(record);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, status: &str) -> StoredRecord {
        StoredRecord {
            kind: RecordKind::Workflow,
            id: id.into(),
            status: Some(status.into()),
            payload: serde_json::json!({"status": status, "value": 1}),
        }
    }

    #[test]
    fn memory_store_put_get_and_status_are_atomic_at_record_level() {
        let store = MemoryStore::new();
        store.put(&record("wf_1", "preview_ready")).unwrap();
        assert!(
            store
                .set_status(RecordKind::Workflow, "wf_1", "failed", 2.0)
                .unwrap()
        );
        let stored = store.get(RecordKind::Workflow, "wf_1").unwrap().unwrap();
        assert_eq!(stored.status.as_deref(), Some("failed"));
        assert_eq!(stored.payload["status"], "failed");
    }

    #[test]
    fn sqlite_store_round_trips_payload() {
        let db = RuntimeDb::open_memory().unwrap();
        let store = SqliteStore::new(&db);
        let before = crate::preview_generation();
        store.put(&record("wf_1", "preview_ready")).unwrap();
        assert!(crate::preview_generation() > before);
        assert_eq!(
            store
                .get(RecordKind::Workflow, "wf_1")
                .unwrap()
                .unwrap()
                .payload["value"],
            1
        );
        assert!(
            store
                .set_status(RecordKind::Workflow, "wf_1", "completed", 3.0)
                .unwrap()
        );
    }

    #[test]
    fn feedback_merge_preserves_status_and_first_adoption_in_all_stores() {
        let db = RuntimeDb::open_memory().unwrap();
        let stores: Vec<Box<dyn RuntimeStore + '_>> = vec![
            Box::new(MemoryStore::new()),
            Box::new(SqliteStore::new(&db)),
        ];
        for store in stores {
            store.put(&record("wf-feedback", "preview_ready")).unwrap();
            let entry = serde_json::json!({"feedback_id":"fb-1","adopted_params":null});
            assert!(!store.save_feedback("missing", &entry).unwrap());
            store.save_feedback("wf-feedback", &entry).unwrap();
            store
                .set_status(RecordKind::Workflow, "wf-feedback", "completed", 42.0)
                .unwrap();
            let adopted = serde_json::json!({"feedback_id":"fb-1","adopted_params":{"passes":2}});
            store.save_feedback("wf-feedback", &adopted).unwrap();
            store.save_feedback("wf-feedback", &entry).unwrap();
            store
                .save_feedback(
                    "wf-feedback",
                    &serde_json::json!({"feedback_id":"fb-2","adopted_params":null}),
                )
                .unwrap();
            let mut stale = record("wf-feedback", "completed");
            stale.payload["updated_at"] = serde_json::json!(42.0);
            store.put(&stale).unwrap();
            let saved = store
                .get(RecordKind::Workflow, "wf-feedback")
                .unwrap()
                .unwrap();
            assert_eq!(saved.status.as_deref(), Some("completed"));
            assert_eq!(saved.payload["updated_at"], 42.0);
            assert_eq!(
                saved.payload["feedback_history"].as_array().unwrap().len(),
                2
            );
            assert_eq!(saved.payload["feedback_history"][0], adopted);
        }
    }

    #[test]
    fn feedback_adoption_is_transactional_and_rejects_busy_workflows() {
        let db = RuntimeDb::open_memory().unwrap();
        let store = SqliteStore::new(&db);
        store.put(&record("original", "completed")).unwrap();
        store
            .save_feedback(
                "original",
                &serde_json::json!({"feedback_id":"fb-1","adopted_params":null}),
            )
            .unwrap();
        let adopted = serde_json::json!({"feedback_id":"fb-1","adopted_params":{"passes":2}});
        db.connection
            .execute_batch(
                "CREATE TRIGGER fail_feedback BEFORE UPDATE ON workflows
            WHEN json_extract(NEW.payload,'$.feedback_history[0].adopted_params') IS NOT NULL
            BEGIN SELECT RAISE(ABORT,'test failure'); END;",
            )
            .unwrap();
        assert!(
            store
                .adopt_feedback("original", &adopted, &record("preview", "preview_ready"))
                .is_err()
        );
        assert!(
            store
                .get(RecordKind::Workflow, "preview")
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .get(RecordKind::Workflow, "original")
                .unwrap()
                .unwrap()
                .payload["feedback_history"][0]["adopted_params"]
                .is_null()
        );
        db.connection
            .execute_batch("DROP TRIGGER fail_feedback")
            .unwrap();
        store
            .set_status(RecordKind::Workflow, "original", "sending", 1.0)
            .unwrap();
        assert!(
            !store
                .adopt_feedback("original", &adopted, &record("preview", "preview_ready"))
                .unwrap()
        );
        store
            .set_status(RecordKind::Workflow, "original", "completed", 2.0)
            .unwrap();
        assert!(
            store
                .adopt_feedback("original", &adopted, &record("preview", "preview_ready"))
                .unwrap()
        );
        assert!(
            !store
                .adopt_feedback("original", &adopted, &record("duplicate", "preview_ready"))
                .unwrap()
        );
        assert!(
            store
                .get(RecordKind::Workflow, "duplicate")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn sqlite_store_extracts_indexes_for_all_record_kinds() {
        let db = RuntimeDb::open_memory().unwrap();
        let store = SqliteStore::new(&db);
        let records = [
            StoredRecord {
                kind: RecordKind::Workflow,
                id: "wf_1".into(),
                status: Some("preview_ready".into()),
                payload: serde_json::json!({
                    "status":"preview_ready","source_type":"text",
                    "input":{"material":"椴木","thickness_mm":"3","laser_mode":"engrave","connection_mode":"serial"},
                    "artifacts":{"gcode_file":"wf.gcode","gcode_sha256":"abc123"},
                    "confirmation_snapshot":{"power":200},
                    "created_at":1,"updated_at":2
                }),
            },
            StoredRecord {
                kind: RecordKind::Calibration,
                id: "cal_1".into(),
                status: Some("prepared".into()),
                payload: serde_json::json!({
                    "status":"prepared","material":"椴木","thickness_mm":"3",
                    "laser_mode":"engrave","engraving_mode":"raster","matrix_kind":"engrave",
                    "gcode_file":"cal.gcode","selected_cell":{"cell_number":4},
                    "created_at":1,"updated_at":4
                }),
            },
        ];
        for record in &records {
            store.put(record).unwrap();
        }
        let wf: (String, f64, i64) = db
            .connection
            .query_row(
                "SELECT material, thickness_mm, has_snapshot FROM workflows WHERE workflow_id='wf_1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(wf, ("椴木".into(), 3.0, 1));
        let calibration: (String, f64, i64) = db.connection.query_row(
            "SELECT material, thickness_mm, selected_cell_number FROM calibrations WHERE calibration_id='cal_1'",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        ).unwrap();
        assert_eq!(calibration, ("椴木".into(), 3.0, 4));
    }

    #[test]
    fn lenient_payload_mapping_covers_schema_section_8() {
        let wf_payload = serde_json::json!({
            "workflow_id": "wf_test",
            "status": "preview_ready",
            "input": {
                "material": "椴木",
                "thickness_mm": "3.5",
                "font_size": "240",
                "network_telnet_port": "23"
            },
            "confirmation_snapshot": {
                "power": "250",
                "feed_rate": "1200",
                "pixel_size_mm": "0.15",
                "overscan_mm": "1.0",
                "threshold": "128",
                "invert": "yes",
                "bidirectional": "1"
            },
            "created_at": 100.0,
            "updated_at": 200.0
        });

        let wf = decode_workflow(&wf_payload).expect("workflow decoding succeeds");
        assert_eq!(wf.input.thickness_mm, Some(3.5));
        assert_eq!(wf.input.font_size, Some(240));
        assert_eq!(wf.input.network_telnet_port, Some(23));
        let snap = wf.confirmation_snapshot.expect("snapshot exists");
        assert_eq!(snap.power, Some(250));
        assert_eq!(snap.feed_rate, Some(1200));
        assert_eq!(snap.pixel_size_mm, Some(0.15));
        assert_eq!(snap.overscan_mm, Some(1.0));
        assert_eq!(snap.threshold, Some(128));

        let cal_payload = serde_json::json!({
            "calibration_id": "cal_test",
            "thickness_mm": 1,
            "connection": {
                "network_timeout": "25.0"
            },
            "selected_cell": {
                "cell_number": "5"
            },
            "created_at": 1.0,
            "updated_at": 2.0
        });
        let cal = decode_calibration(&cal_payload).expect("calibration decoding succeeds");
        assert_eq!(cal.thickness_mm, Some(1.0));
        assert_eq!(cal.selected_cell_number, Some(5));

        // Test invalid/broken record returning error
        let bad_payload = serde_json::json!({
            "not_a_workflow": 123
        });
        let bad_res = decode_workflow(&bad_payload);
        assert!(bad_res.is_err());
        assert!(bad_res.unwrap_err().0); // stale is true
    }

    #[test]
    fn memory_store_returns_busy_instead_of_panicking_when_poisoned() {
        let store = std::sync::Arc::new(MemoryStore::new());
        let poisoned = store.clone();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _guard = poisoned.records.lock().unwrap();
            panic!("poison memory store");
        }));
        let dummy = StoredRecord {
            kind: RecordKind::Workflow,
            id: "wf-1".into(),
            status: Some("preview_ready".into()),
            payload: serde_json::json!({"workflow_id": "wf-1"}),
        };
        assert!(matches!(
            store.get(RecordKind::Workflow, "wf-1"),
            Err(SchemaError::Busy)
        ));
        assert!(matches!(store.put(&dummy), Err(SchemaError::Busy)));
        assert!(matches!(
            store.set_status(RecordKind::Workflow, "wf-1", "cancelled", 1.0),
            Err(SchemaError::Busy)
        ));
        assert!(matches!(
            store.list_recent(RecordKind::Workflow, 10),
            Err(SchemaError::Busy)
        ));
    }

    #[test]
    fn draft_replace_prune_filter_and_artifact_refs_work_consistently_in_all_stores() {
        let db = RuntimeDb::open_memory().unwrap();
        let stores: Vec<Box<dyn RuntimeStore + '_>> = vec![
            Box::new(MemoryStore::new()),
            Box::new(SqliteStore::new(&db)),
        ];
        for store in stores {
            let mk = |id: &str,
                      status: &str,
                      draft: Option<bool>,
                      origin: &str,
                      src: &str,
                      ts: f64,
                      file: &str| {
                let mut payload = serde_json::json!({
                    "workflow_id": id,
                    "status": status,
                    "source_type": src,
                    "origin": origin,
                    "artifacts": {"gcode_file": file},
                    "created_at": ts,
                    "updated_at": ts,
                });
                if let Some(d) = draft {
                    payload["draft"] = serde_json::json!(d);
                }
                StoredRecord {
                    kind: RecordKind::Workflow,
                    id: id.into(),
                    status: Some(status.into()),
                    payload,
                }
            };
            store
                .put(&mk(
                    "wf-old-legacy",
                    "completed",
                    None,
                    "desktop",
                    "text",
                    100.0,
                    "a.gcode",
                ))
                .unwrap();
            store
                .put(&mk(
                    "wf-voice-done",
                    "completed",
                    Some(false),
                    "voice",
                    "image",
                    200.0,
                    "b.gcode",
                ))
                .unwrap();
            store
                .put(&mk(
                    "wf-draft-1",
                    "preview_ready",
                    Some(true),
                    "desktop",
                    "text",
                    300.0,
                    "d1.gcode",
                ))
                .unwrap();
            store
                .put(&mk(
                    "wf-draft-stale",
                    "preview_ready",
                    Some(true),
                    "desktop",
                    "draw",
                    10.0,
                    "stale.gcode",
                ))
                .unwrap();
            store
                .put(&mk(
                    "wf-cancelled",
                    "cancelled",
                    Some(false),
                    "desktop",
                    "draw",
                    250.0,
                    "c.gcode",
                ))
                .unwrap();

            // 1. 默认列表排除未发送草稿，保留无 draft 字段的老记录
            let default_list = store
                .list_workflows(&WorkflowQuery {
                    limit: 50,
                    ..Default::default()
                })
                .unwrap();
            let ids: Vec<&str> = default_list.iter().map(|r| r.id.as_str()).collect();
            assert_eq!(ids, vec!["wf-cancelled", "wf-voice-done", "wf-old-legacy"]);

            // 2. 状态、origin、source_type 与 limit 筛选
            let voice_only = store
                .list_workflows(&WorkflowQuery {
                    limit: 10,
                    statuses: vec!["completed".into()],
                    origins: vec!["voice".into()],
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(voice_only.len(), 1);
            assert_eq!(voice_only[0].id, "wf-voice-done");

            let draw_only = store
                .list_workflows(&WorkflowQuery {
                    limit: 10,
                    include_drafts: true,
                    source_types: vec!["draw".into()],
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(
                draw_only.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
                vec!["wf-cancelled", "wf-draft-stale"]
            );

            // 3. 原子替换草稿：非草稿 / 已完成 / 不存在均拒绝，草稿成功并删除旧记录
            let next_draft = mk(
                "wf-draft-2",
                "preview_ready",
                Some(true),
                "desktop",
                "text",
                400.0,
                "d2.gcode",
            );
            assert!(matches!(
                store.replace_draft("wf-old-legacy", &next_draft).unwrap(),
                ReplaceDraftOutcome::NotReplaceable {
                    is_draft: false,
                    ..
                }
            ));
            assert!(matches!(
                store.replace_draft("missing", &next_draft).unwrap(),
                ReplaceDraftOutcome::NotFound
            ));
            let replaced = store.replace_draft("wf-draft-1", &next_draft).unwrap();
            assert!(
                matches!(replaced, ReplaceDraftOutcome::Replaced(ref old) if old.id == "wf-draft-1")
            );
            assert!(
                store
                    .get(RecordKind::Workflow, "wf-draft-1")
                    .unwrap()
                    .is_none()
            );
            assert!(
                store
                    .get(RecordKind::Workflow, "wf-draft-2")
                    .unwrap()
                    .is_some()
            );

            // 4. 引用检查：命中存活记录的不删，已删除草稿的文件不命中
            let refs = store
                .find_referenced_artifact_names(&[
                    "d1.gcode".into(),
                    "d2.gcode".into(),
                    "a.gcode".into(),
                ])
                .unwrap();
            assert!(!refs.contains("d1.gcode"));
            assert!(refs.contains("d2.gcode"));
            assert!(refs.contains("a.gcode"));

            // 5. 过期草稿检测与清理
            assert!(store.has_expired_drafts(100.0).unwrap());
            let prunable = store.list_prunable_draft_ids(100.0, 30, &[]).unwrap();
            assert_eq!(prunable, vec!["wf-draft-stale"]);
            // 非过期草稿在带截止时间时不会被删
            assert!(
                store
                    .delete_draft_if_eligible("wf-draft-2", Some(100.0))
                    .unwrap()
                    .is_none()
            );
            // 过期草稿被原子删除
            assert!(
                store
                    .delete_draft_if_eligible("wf-draft-stale", Some(100.0))
                    .unwrap()
                    .is_some()
            );
            assert!(!store.has_expired_drafts(100.0).unwrap());

            // 6. 已取消且无 send_result 的未发送草稿纳入回收；含 send_result 的不回收
            store
                .put(&mk(
                    "wf-cancelled-draft",
                    "cancelled",
                    Some(true),
                    "desktop",
                    "text",
                    15.0,
                    "cd.gcode",
                ))
                .unwrap();
            let mut sent_cancelled = mk(
                "wf-cancelled-with-sr",
                "cancelled",
                Some(true),
                "desktop",
                "text",
                15.0,
                "csr.gcode",
            );
            sent_cancelled.payload["send_result"] = serde_json::json!({"can_resume": true});
            store.put(&sent_cancelled).unwrap();
            assert!(store.has_expired_drafts(100.0).unwrap());
            assert_eq!(
                store.list_prunable_draft_ids(100.0, 30, &[]).unwrap(),
                vec!["wf-cancelled-draft"]
            );
            assert_eq!(store.count_prunable_drafts().unwrap(), 2); // wf-draft-2 + wf-cancelled-draft
            assert!(
                store
                    .delete_draft_if_eligible("wf-cancelled-with-sr", Some(100.0))
                    .unwrap()
                    .is_none()
            );
            assert!(
                store
                    .delete_draft_if_eligible("wf-cancelled-draft", Some(100.0))
                    .unwrap()
                    .is_some()
            );
        }
    }

    #[test]
    fn artifact_reference_scan_fails_instead_of_skipping_unreadable_rows() {
        for (gcode_path, payload) in [
            ("NULL", "CAST(x'ff' AS TEXT)"),
            ("CAST(x'ff' AS TEXT)", "'{}'"),
        ] {
            let db = RuntimeDb::open_memory().unwrap();
            db.connection
                .execute_batch(&format!(
                    "INSERT INTO workflows(workflow_id,status,created_at,updated_at,gcode_path,payload) \
                     VALUES('wf-broken','completed',1,1,{gcode_path},{payload});"
                ))
                .unwrap();
            // 读不出来就不知道它引用了谁：必须报错让调用方整批不删，不能当成没有引用
            assert!(
                SqliteStore::new(&db)
                    .find_referenced_artifact_names(&["text-1.gcode".into()])
                    .is_err()
            );
        }
    }

    #[test]
    fn v28_database_migrates_to_v29_with_is_draft_backfill_and_partial_index() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("legacy_v28.db");

        // 1. 构造真实 v28 老库：workflows 表没有 is_draft 列，也没有 workflows_draft_updated 索引
        {
            let db = RuntimeDb::open(&db_path).unwrap();
            db.connection
                .execute_batch(
                    "DROP INDEX IF EXISTS workflows_draft_updated;
                     ALTER TABLE workflows DROP COLUMN is_draft;
                     DELETE FROM schema_version WHERE version >= 29;",
                )
                .unwrap();
            assert_eq!(db.schema_version().unwrap(), 28);
            // 插入正式记录、preview_ready 草稿、已取消未发送草稿与已取消含 send_result 记录
            db.connection
                .execute(
                    "INSERT INTO workflows(workflow_id,status,created_at,updated_at,payload) VALUES
                     ('wf-formal','completed',10,10,'{\"workflow_id\":\"wf-formal\",\"status\":\"completed\"}'),
                     ('wf-draft-a','preview_ready',20,20,'{\"workflow_id\":\"wf-draft-a\",\"status\":\"preview_ready\",\"draft\":true,\"updated_at\":20}'),
                     ('wf-draft-cancelled','cancelled',30,30,'{\"workflow_id\":\"wf-draft-cancelled\",\"status\":\"cancelled\",\"draft\":true,\"updated_at\":30}'),
                     ('wf-cancelled-sent','cancelled',40,40,'{\"workflow_id\":\"wf-cancelled-sent\",\"status\":\"cancelled\",\"draft\":true,\"send_result\":{\"can_resume\":true},\"updated_at\":40}')",
                    [],
                )
                .unwrap();
        }

        // 2. 重开触发 v28 -> v29 迁移并再调一次 migrate() 验证幂等性
        let upgraded = RuntimeDb::open(&db_path).unwrap();
        upgraded.migrate().unwrap();
        assert_eq!(
            upgraded.schema_version().unwrap(),
            crate::db::SCHEMA_VERSION
        );
        assert_eq!(upgraded.schema_version().unwrap(), 30);

        let is_draft_of = |id: &str| -> i64 {
            upgraded
                .connection
                .query_row(
                    "SELECT is_draft FROM workflows WHERE workflow_id=?1",
                    [id],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(is_draft_of("wf-formal"), 0);
        assert_eq!(is_draft_of("wf-draft-a"), 1);
        assert_eq!(is_draft_of("wf-draft-cancelled"), 1);
        assert_eq!(is_draft_of("wf-cancelled-sent"), 1);

        // 3. 验证 EXPLAIN QUERY PLAN 确实命中部分索引 workflows_draft_updated
        let plan_for = |sql: &str| -> String {
            let mut stmt = upgraded
                .connection
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap();
            let rows: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(3))
                .unwrap()
                .map(|r| r.unwrap())
                .collect();
            rows.join(" | ")
        };
        let exp_plan =
            plan_for("SELECT 1 FROM workflows WHERE is_draft = 1 AND updated_at < 1000 LIMIT 1");
        assert!(
            exp_plan.contains("workflows_draft_updated"),
            "has_expired_drafts 必须命中草稿部分索引，实际计划: {exp_plan}"
        );
        let list_plan = plan_for(
            "SELECT workflow_id, updated_at, status, payload FROM workflows WHERE is_draft = 1 ORDER BY updated_at DESC, workflow_id ASC",
        );
        assert!(
            list_plan.contains("workflows_draft_updated"),
            "list_prunable_draft_ids 必须命中草稿部分索引，实际计划: {list_plan}"
        );

        // 4. 升级后的 store 查询准确排除草稿并只回收未发送草稿
        let store = SqliteStore::new(&upgraded);
        let recent = store
            .list_workflows(&WorkflowQuery {
                limit: 20,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            recent.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["wf-formal"]
        );
        let prunable = store.list_prunable_draft_ids(1000.0, 30, &[]).unwrap();
        assert_eq!(prunable, vec!["wf-draft-cancelled", "wf-draft-a"]);
    }

    #[test]
    #[ignore = "手工对比 5000 条大库（5 KB / 26 KB）改前改后耗时基准"]
    fn bench_5000_workflows_draft_ops() {
        use std::sync::{Arc, Mutex};
        use std::time::Instant;

        for pad_bytes in [5_000usize, 26_000usize] {
            let dir = tempfile::tempdir().unwrap();
            let db_path = dir.path().join(format!("bench_{pad_bytes}.db"));
            let db = RuntimeDb::open(&db_path).unwrap();
            let padding = "x".repeat(pad_bytes.saturating_sub(300));
            {
                let tx = db.connection.unchecked_transaction().unwrap();
                for i in 0..5000u64 {
                    let id = format!("wf-bench-{i:05}");
                    let gcode = format!("text-bench-{i:05}.gcode");
                    // 一半 completed、一半未发送的历史非草稿 preview_ready，真实还原部分索引前后的差距
                    let st = if i % 2 == 0 {
                        "completed"
                    } else {
                        "preview_ready"
                    };
                    let payload = serde_json::json!({
                        "workflow_id": id,
                        "status": st,
                        "draft": false,
                        "source_type": "text",
                        "origin": "desktop",
                        "artifacts": {
                            "gcode_file": gcode,
                            "image_file": format!("text-bench-{i:05}.png"),
                            "pad": padding
                        },
                        "created_at": 1000 + i,
                        "updated_at": 1000 + i
                    });
                    put_record(
                        &tx,
                        &StoredRecord {
                            kind: RecordKind::Workflow,
                            id,
                            status: Some(st.into()),
                            payload,
                        },
                    )
                    .unwrap();
                }
                // 加 2 条草稿（1 条过期、1 条新鲜）
                for (id, ts) in [("wf-draft-old", 10.0), ("wf-draft-new", 90_000.0)] {
                    let payload = serde_json::json!({
                        "workflow_id": id,
                        "status": "preview_ready",
                        "draft": true,
                        "source_type": "text",
                        "origin": "desktop",
                        "artifacts": {
                            "gcode_file": format!("{id}.gcode"),
                            "image_file": format!("{id}.png")
                        },
                        "created_at": ts,
                        "updated_at": ts
                    });
                    put_record(
                        &tx,
                        &StoredRecord {
                            kind: RecordKind::Workflow,
                            id: id.into(),
                            status: Some("preview_ready".into()),
                            payload,
                        },
                    )
                    .unwrap();
                }
                tx.commit().unwrap();
            }
            let read_db = db.open_readonly().unwrap().map(|r| Arc::new(Mutex::new(r)));
            let write_db = Arc::new(Mutex::new(db));
            let split = SplitSqliteStore::new(write_db.clone(), read_db);

            // 预热一次再测 3 次取中位数
            let candidates = vec![
                "text-replaced-missing.gcode".to_owned(),
                "text-replaced-missing.png".to_owned(),
                "text-replaced-missing.scene.json".to_owned(),
            ];
            let _ = split.find_referenced_artifact_names(&candidates).unwrap();

            let mut scan_ms = Vec::new();
            let mut has_exp_ms = Vec::new();
            let mut prunable_ms = Vec::new();
            for _ in 0..3 {
                let t0 = Instant::now();
                let refs = split.find_referenced_artifact_names(&candidates).unwrap();
                assert!(refs.is_empty());
                scan_ms.push(t0.elapsed().as_secs_f64() * 1000.0);

                let t1 = Instant::now();
                assert!(split.has_expired_drafts(50_000.0).unwrap());
                has_exp_ms.push(t1.elapsed().as_secs_f64() * 1000.0);

                let t2 = Instant::now();
                let ids = split.list_prunable_draft_ids(50_000.0, 30, &[]).unwrap();
                assert_eq!(ids, vec!["wf-draft-old"]);
                prunable_ms.push(t2.elapsed().as_secs_f64() * 1000.0);
            }
            scan_ms.sort_by(f64::total_cmp);
            has_exp_ms.sort_by(f64::total_cmp);
            prunable_ms.sort_by(f64::total_cmp);
            let db_mb = std::fs::metadata(&db_path).unwrap().len() as f64 / (1024.0 * 1024.0);
            println!(
                "[BENCH pad={pad_bytes}B db={db_mb:.1}MiB] find_referenced(3 files)={:.2}ms | has_expired_drafts={:.2}ms | list_prunable_draft_ids={:.2}ms",
                scan_ms[1], has_exp_ms[1], prunable_ms[1]
            );
        }
    }
}
