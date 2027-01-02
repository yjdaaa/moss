//! 新的正式预览撤销此前询问。同编号写回只影响正在等确认的那条任务。
use crate::{RecordKind, SchemaError, StoredRecord, store::is_workflow_draft};
use serde_json::Value;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

static GENERATION: AtomicU64 = AtomicU64::new(0);
pub fn preview_generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

struct Entry {
    kind: RecordKind,
    id: String,
    valid: Weak<AtomicBool>,
}
static WATCHES: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

#[derive(Debug, Clone)]
pub struct PreviewWatch(Arc<AtomicBool>);
impl PartialEq for PreviewWatch {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for PreviewWatch {}

impl PreviewWatch {
    /// 只保留仍有问句引用的编号。转发复核不再取数据库锁。
    pub fn new(kind: RecordKind, id: &str) -> Self {
        let mut entries = WATCHES.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|e| e.valid.strong_count() > 0);
        if let Some(token) = entries
            .iter()
            .find(|e| e.kind == kind && e.id == id)
            .and_then(|e| e.valid.upgrade())
        {
            return Self(token);
        }
        let token = Arc::new(AtomicBool::new(true));
        entries.push(Entry {
            kind,
            id: id.into(),
            valid: Arc::downgrade(&token),
        });
        Self(token)
    }
    pub fn current(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

pub(crate) enum Change {
    New,
    Replaced,
    Same,
}
impl Change {
    pub(crate) fn publish(self, record: &StoredRecord) {
        if matches!(self, Self::Same) {
            return;
        }
        WATCHES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|e| {
                if e.kind != record.kind || e.id != record.id {
                    return e.valid.strong_count() > 0;
                }
                if let Some(valid) = e.valid.upgrade() {
                    valid.store(false, Ordering::Release);
                }
                false
            });
        if matches!(self, Self::New) {
            GENERATION.fetch_add(1, Ordering::Release);
        }
    }
}

pub(crate) fn classify(
    db: &rusqlite::Connection,
    record: &StoredRecord,
) -> Result<Change, SchemaError> {
    use rusqlite::OptionalExtension;
    let ready = matches!(record.status.as_deref(), Some("preview_ready" | "prepared"));
    let watched = WATCHES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|e| e.kind == record.kind && e.id == record.id && e.valid.strong_count() > 0);
    let formal = ready && !is_workflow_draft(&record.payload);
    if !formal && !watched {
        return Ok(Change::Same);
    }
    let (table, key) = record.kind.table();
    let column = if watched { "payload" } else { "NULL" };
    let previous: Option<Option<String>> = db
        .prepare_cached(&format!("SELECT {column} FROM {table} WHERE {key}=?1"))?
        .query_row([&record.id], |r| r.get(0))
        .optional()?;
    Ok(match previous {
        None if formal => Change::New,
        None => Change::Replaced,
        Some(Some(raw)) if content_changed(serde_json::from_str(&raw)?, record.payload.clone()) => {
            Change::Replaced
        }
        _ => Change::Same,
    })
}

fn content_changed(mut old: Value, mut new: Value) -> bool {
    // 首次冻结只补齐派生字段。已有冻结摘要被更换或清空仍须重新确认。
    for path in [
        "/artifacts/gcode_sha256",
        "/gcode_sha256",
        "/confirmation_snapshot/gcode_sha256",
    ] {
        if let Some(sha) = old
            .pointer(path)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            && new.pointer(path).and_then(Value::as_str) != Some(sha)
        {
            return true;
        }
    }
    // 生成中的预览尚无确认快照。冻结后，已有快照里的加工参数、绑定与文件名不能更换。
    if let Some(snapshot) = old["confirmation_snapshot"].as_object() {
        for (key, value) in snapshot {
            if !matches!(
                key.as_str(),
                "gcode_sha256" | "confirmed_at" | "air_assist_notice"
            ) && value != &new["confirmation_snapshot"][key]
            {
                return true;
            }
        }
    }
    for v in [&mut old, &mut new] {
        if let Some(map) = v.as_object_mut() {
            for key in [
                "draft",
                "promoted_at",
                "display_name",
                "name",
                "updated_at",
                "created_at",
                "feedback_history",
                "confirmation_snapshot",
                "gcode_sha256",
            ] {
                map.remove(key);
            }
        }
        if let Some(map) = v.get_mut("artifacts").and_then(Value::as_object_mut) {
            for key in [
                "gcode_bytes",
                "gcode_lines",
                "gcode_materializing",
                "gcode_sha256",
            ] {
                map.remove(key);
            }
        }
    }
    old != new
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RuntimeDb, RuntimeStore, SqliteStore};
    use serde_json::json;
    #[test]
    fn sqlite_new_formal_preview_but_not_background_draft_revokes_consent() {
        let db = RuntimeDb::open_memory().unwrap();
        let store = SqliteStore::new(&db);
        let mut row = StoredRecord {
            kind: RecordKind::Workflow,
            id: "auto-draw".into(),
            status: Some("preview_ready".into()),
            payload: json!({"draft":true}),
        };
        assert!(matches!(
            classify(&db.connection, &row).unwrap(),
            Change::Same
        ));
        store.put(&row).unwrap();
        row.payload["draft"] = json!(false);
        row.id = "another-formal".into();
        assert!(matches!(
            classify(&db.connection, &row).unwrap(),
            Change::New
        ));
        store.put(&row).unwrap();
        assert!(matches!(
            classify(&db.connection, &row).unwrap(),
            Change::Same
        ));
        let unrelated = PreviewWatch::new(row.kind, &row.id);
        row.id = "auto-draw".into();
        row.payload = json!({"draft":true,"input":{"text":"改字"}});
        store.put(&row).unwrap();
        assert!(unrelated.current());
    }
    #[test]
    fn sqlite_freeze_rename_promote_and_rollback_keep_the_question() {
        let db = RuntimeDb::open_memory().unwrap();
        let store = SqliteStore::new(&db);
        let mut row = StoredRecord {
            kind: RecordKind::Workflow,
            id: "asked-draw".into(),
            status: Some("preview_ready".into()),
            payload: json!({"draft":true,"input":{"text":"A"},"artifacts":{"gcode_materializing":true}}),
        };
        store.put(&row).unwrap();
        let watch = PreviewWatch::new(row.kind, &row.id);
        row.payload["artifacts"] = json!({"gcode_materializing":false,"gcode_sha256":"a","gcode_bytes":15,"gcode_lines":2});
        row.payload["confirmation_snapshot"] = json!({"gcode_sha256":"a"});
        row.payload["updated_at"] = json!(3);
        row.payload["display_name"] = json!("新名称");
        for draft in [true, false, true] {
            row.payload["draft"] = json!(draft);
            assert!(matches!(
                classify(&db.connection, &row).unwrap(),
                Change::Same
            ));
            store.put(&row).unwrap();
            assert!(watch.current());
        }
        row.payload["input"]["text"] = json!("B");
        store.put(&row).unwrap();
        assert!(!watch.current());
        let new = PreviewWatch::new(row.kind, &row.id);
        row.payload["artifacts"]["gcode_sha256"] = json!("b");
        store.put(&row).unwrap();
        assert!(!new.current());
    }
}
