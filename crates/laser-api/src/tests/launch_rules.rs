//! 开刻记录的四条规矩（技术书 r142 修订）里与后端启动有关的部分，用故障注入和卡点验证：
//! 1. 先存好“开始刻”再出光，存不下就不刻；
//! 2. MOSS 重启前发出的开刻请求一律作废；
//! 3. 说不准刻没刻过就答 `indeterminate`；
//! 4. 审批与启动编号一对一，审批失败后以数据库里的真实状态为准。

use super::launch_void::*;
use laser_runtime::{RecordKind, RuntimeStore, SchemaError, StoredRecord};
use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

type GetHook = Arc<dyn Fn(RecordKind, &str) -> Result<(), SchemaError> + Send + Sync>;
type PutHook = Arc<dyn Fn(&StoredRecord) -> Result<(), SchemaError> + Send + Sync>;

/// 能在读、写之前（后）卡住或报错的记录存储。
#[derive(Default)]
struct FaultStore {
    inner: laser_runtime::MemoryStore,
    before_get: Mutex<Option<GetHook>>,
    before_put: Mutex<Option<PutHook>>,
    after_put: Mutex<Option<PutHook>>,
}

impl FaultStore {
    fn on_get(
        &self,
        hook: impl Fn(RecordKind, &str) -> Result<(), SchemaError> + Send + Sync + 'static,
    ) {
        *self.before_get.lock().unwrap() = Some(Arc::new(hook));
    }
    fn on_put(
        &self,
        hook: impl Fn(&StoredRecord) -> Result<(), SchemaError> + Send + Sync + 'static,
    ) {
        *self.before_put.lock().unwrap() = Some(Arc::new(hook));
    }
    fn after_put(
        &self,
        hook: impl Fn(&StoredRecord) -> Result<(), SchemaError> + Send + Sync + 'static,
    ) {
        *self.after_put.lock().unwrap() = Some(Arc::new(hook));
    }
}

impl RuntimeStore for FaultStore {
    fn get(&self, kind: RecordKind, id: &str) -> Result<Option<StoredRecord>, SchemaError> {
        let hook = self.before_get.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(kind, id)?;
        }
        self.inner.get(kind, id)
    }
    fn put(&self, record: &StoredRecord) -> Result<(), SchemaError> {
        let hook = self.before_put.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(record)?;
        }
        self.inner.put(record)?;
        let hook = self.after_put.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(record)?;
        }
        Ok(())
    }
    fn set_status(
        &self,
        kind: RecordKind,
        id: &str,
        status: &str,
        now: f64,
    ) -> Result<bool, SchemaError> {
        self.inner.set_status(kind, id, status, now)
    }
    fn list_recent(
        &self,
        kind: RecordKind,
        limit: usize,
    ) -> Result<Vec<StoredRecord>, SchemaError> {
        self.inner.list_recent(kind, limit)
    }
    fn save_feedback(&self, id: &str, feedback: &serde_json::Value) -> Result<bool, SchemaError> {
        self.inner.save_feedback(id, feedback)
    }
    fn adopt_feedback(
        &self,
        id: &str,
        feedback: &serde_json::Value,
        preview: &StoredRecord,
    ) -> Result<bool, SchemaError> {
        self.inner.adopt_feedback(id, feedback, preview)
    }
    fn list_workflows(
        &self,
        query: &laser_runtime::store::WorkflowQuery,
    ) -> Result<Vec<StoredRecord>, SchemaError> {
        self.inner.list_workflows(query)
    }
    fn replace_draft(
        &self,
        old_id: &str,
        new_record: &StoredRecord,
    ) -> Result<laser_runtime::store::ReplaceDraftOutcome, SchemaError> {
        self.inner.replace_draft(old_id, new_record)
    }
    fn delete_draft_if_eligible(
        &self,
        draft_id: &str,
        max_updated_at: Option<f64>,
    ) -> Result<Option<StoredRecord>, SchemaError> {
        self.inner
            .delete_draft_if_eligible(draft_id, max_updated_at)
    }
    fn list_prunable_draft_ids(
        &self,
        cutoff_unix: f64,
        max_keep: usize,
        exclude_ids: &[String],
    ) -> Result<Vec<String>, SchemaError> {
        self.inner
            .list_prunable_draft_ids(cutoff_unix, max_keep, exclude_ids)
    }
    fn has_expired_drafts(&self, cutoff_unix: f64) -> Result<bool, SchemaError> {
        self.inner.has_expired_drafts(cutoff_unix)
    }
    fn count_prunable_drafts(&self) -> Result<usize, SchemaError> {
        self.inner.count_prunable_drafts()
    }
    fn claim_draft_prune_window(&self, now_unix: u64, interval_secs: u64) -> bool {
        self.inner.claim_draft_prune_window(now_unix, interval_secs)
    }
    fn find_referenced_artifact_names(
        &self,
        candidates: &[String],
    ) -> Result<std::collections::HashSet<String>, SchemaError> {
        self.inner.find_referenced_artifact_names(candidates)
    }
}

fn fault_rig(strict: bool) -> (Rig, Arc<FaultStore>) {
    let store = Arc::new(FaultStore::default());
    let db = Arc::new(Mutex::new(laser_runtime::RuntimeDb::open_memory().unwrap()));
    (rig_with(strict, store.clone(), db), store)
}

/// 设备收到的刀路行（不含握手与预检的 `$` 指令）。
fn job_lines(written: &Mutex<Vec<String>>) -> usize {
    written
        .lock()
        .unwrap()
        .iter()
        .filter(|line| !line.starts_with('$'))
        .count()
}

/// 三条开刻入口：首次开刻、接着刻、试刻。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Entry {
    Send,
    Resume,
    Calibration,
}

const ENTRIES: [Entry; 3] = [Entry::Send, Entry::Resume, Entry::Calibration];

impl Entry {
    fn kind(self) -> RecordKind {
        match self {
            Entry::Calibration => RecordKind::Calibration,
            _ => RecordKind::Workflow,
        }
    }
    fn prepare(self, rig: &Rig, id: &str) {
        match self {
            Entry::Send => put_workflow(rig, id, "preview_ready"),
            Entry::Resume => put_workflow(rig, id, "cancelled"),
            Entry::Calibration => put_calibration(rig, id),
        }
    }
    fn start(self, rig: &Rig, id: &str, launch_id: Option<&str>) -> (u16, serde_json::Value) {
        match self {
            Entry::Send => desktop(
                &rig.service,
                "/api/workflow",
                send_body(id, "confirm_send", launch_id),
            ),
            Entry::Resume => desktop(
                &rig.service,
                "/api/workflow",
                send_body(id, "resume", launch_id),
            ),
            Entry::Calibration => {
                let mut body = send_body(id, "send", launch_id);
                body["calibration_id"] = serde_json::json!(id);
                desktop(&rig.service, "/api/material-lab/send", body)
            }
        }
    }
}

fn status_of(rig: &Rig, launch_id: &str, record_id: Option<&str>) -> serde_json::Value {
    rig.service
        .launch_status_json(launch_id, record_id)
        .unwrap()
}

// ---------------------------------------------------------------- 规矩一

#[test]
fn unsaved_start_never_reaches_the_device() {
    for entry in ENTRIES {
        for with_launch_id in [true, false] {
            for fail_read in [true, false] {
                let label = format!("{entry:?} launch_id={with_launch_id} fail_read={fail_read}");
                let (rig, store) = fault_rig(false);
                entry.prepare(&rig, "rec-1");
                let before = store.inner.get(entry.kind(), "rec-1").unwrap();
                let launch_id = fresh_launch_id("unsaved01");
                if fail_read {
                    // 设备已经建连握手之后的读库失败
                    let written = rig.written.clone();
                    store.on_get(move |_, _| {
                        if written.lock().unwrap().is_empty() {
                            Ok(())
                        } else {
                            Err(SchemaError::Busy)
                        }
                    });
                } else {
                    store.on_put(|_| Err(SchemaError::Busy));
                }
                let (code, body) =
                    entry.start(&rig, "rec-1", with_launch_id.then_some(launch_id.as_str()));
                assert_eq!(code, 500, "{label}: {body}");
                assert_eq!(
                    body["detail"]["error_code"],
                    if entry == Entry::Calibration {
                        "calibration_persist_failed"
                    } else {
                        "workflow_persist_failed"
                    },
                    "{label}: {body}"
                );
                wait_idle(&rig.service);
                assert_eq!(
                    job_lines(&rig.written),
                    0,
                    "{label}：没存下就一行都不能写出"
                );
                assert!(
                    rig.service.uncertain_jobs.lock().unwrap().is_empty(),
                    "{label}：没启动过，不该留下待确认停机"
                );
                assert_eq!(
                    store.inner.get(entry.kind(), "rec-1").unwrap(),
                    before,
                    "{label}：原记录原样保留"
                );
                if with_launch_id {
                    let view = status_of(&rig, &launch_id, Some("rec-1"));
                    assert_eq!(view["state"], "rejected", "{label}: {view}");
                    assert_eq!(view["voided"], true, "{label}: {view}");
                }
            }
        }
    }
}

#[test]
fn start_is_saved_with_old_breakpoint_retired_before_the_first_line() {
    for entry in ENTRIES {
        for with_launch_id in [true, false] {
            let label = format!("{entry:?} launch_id={with_launch_id}");
            let (rig, store) = fault_rig(false);
            entry.prepare(&rig, "rec-1");
            let launch_id = fresh_launch_id("ordered01");
            let (tx, rx) = mpsc::channel();
            let written = rig.written.clone();
            store.after_put(move |record| {
                if record.status.as_deref() == Some("sending") {
                    // 停在“已存好、还没起线程”的一刻：给足时间，若线程已先跑起来就会写出刀路
                    let deadline = std::time::Instant::now() + Duration::from_millis(200);
                    while job_lines(&written) == 0 && std::time::Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    tx.send((record.clone(), job_lines(&written))).unwrap();
                }
                Ok(())
            });
            let (code, body) =
                entry.start(&rig, "rec-1", with_launch_id.then_some(launch_id.as_str()));
            assert_eq!(code, 200, "{label}: {body}");
            let (saved, lines_at_save) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(lines_at_save, 0, "{label}：存好之前设备已经收到刀路");
            let sent = &saved.payload["send_result"];
            assert_eq!(saved.payload["status"], "sending", "{label}");
            assert_eq!(sent["target"], "127.0.0.1:23", "{label}: {sent}");
            assert_ne!(sent["can_resume"], true, "{label}: {sent}");
            assert!(sent.get("resumable_from_line").is_none(), "{label}: {sent}");
            if entry == Entry::Resume {
                assert_eq!(sent["start_from_line"], 2, "{label}: {sent}");
            }
            if with_launch_id {
                assert_eq!(sent["launch_id"], launch_id.as_str(), "{label}: {sent}");
            } else {
                assert!(sent.get("launch_id").is_none(), "{label}: {sent}");
            }
            wait_idle(&rig.service);
            assert!(job_lines(&rig.written) > 0, "{label}");

            // 进程恰好死在这一刻：重启后只能是异常中断，不能从旧断点接着刻
            let restarted = laser_runtime::RuntimeDb::open_memory().unwrap();
            let db = Mutex::new(restarted);
            db.put(&saved).unwrap();
            db.lock().unwrap().recover_after_restart().unwrap();
            let after = db.get(entry.kind(), "rec-1").unwrap().unwrap();
            assert_eq!(after.payload["status"], "failed", "{label}");
            assert_eq!(
                after.payload["send_result"]["phase"], "result_unknown",
                "{label}"
            );
            let store2 = Arc::new(FaultStore::default());
            store2.inner.put(&after).unwrap();
            let rig2 = rig_with(
                false,
                store2,
                Arc::new(Mutex::new(laser_runtime::RuntimeDb::open_memory().unwrap())),
            );
            if entry != Entry::Calibration {
                let (code, body) = Entry::Resume.start(&rig2, "rec-1", None);
                assert_eq!(code, 400, "{label}: {body}");
                assert_eq!(body["detail"]["error_code"], "workflow_not_resumable");
            }
            assert_device_zero_lines(&rig2, &label);
        }
    }
}

#[test]
fn void_during_the_save_restores_the_record_and_sends_nothing() {
    for entry in ENTRIES {
        let (rig, store) = fault_rig(false);
        entry.prepare(&rig, "rec-1");
        let before = store.inner.get(entry.kind(), "rec-1").unwrap();
        let launch_id = fresh_launch_id("voidsave1");
        let service = rig.service.clone();
        let lid = launch_id.clone();
        let (tx, rx) = mpsc::channel();
        store.on_put(move |record| {
            if record.status.as_deref() == Some("sending") {
                // 正在存“开始刻”时收到作废：等作废真的登记上再放行写库
                let (service2, lid2, tx) = (service.clone(), lid.clone(), tx.clone());
                std::thread::spawn(move || {
                    tx.send(service2.void_launch(&lid2, Some("rec-1")).unwrap())
                        .unwrap();
                });
                let deadline = std::time::Instant::now() + Duration::from_secs(3);
                while !service.launching_workflows.lock().unwrap().launches[&lid].void_requested {
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            Ok(())
        });
        let (code, body) = entry.start(&rig, "rec-1", Some(&launch_id));
        assert_eq!(code, 409, "{entry:?}: {body}");
        let voided = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(voided["state"], "voided", "{entry:?}: {voided}");
        assert_eq!(job_lines(&rig.written), 0, "{entry:?}");
        assert_eq!(
            store.inner.get(entry.kind(), "rec-1").unwrap(),
            before,
            "{entry:?}：没刻过，记录与断点原样还原"
        );
    }
}
