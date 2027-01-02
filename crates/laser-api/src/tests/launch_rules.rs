//! 开刻记录的四条规矩（技术书 r147 修订）里与后端启动有关的部分，用故障注入和卡点验证：
//! 1. 先存好“开始刻”再出光，存不下就不刻；
//! 2. MOSS 重启前发出的开刻请求一律作废；
//! 3. 说不准刻没刻过就答 `indeterminate`；
//! 4. 审批与启动编号一对一，审批失败后以数据库里的真实状态为准。

use super::{launch_void::*, unix_millis};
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
    /// 下一次读取改为：停在这里，放行后返回停下之前的旧记录。
    stale_get: Mutex<Option<(StoredRecord, Box<dyn FnOnce() + Send>)>>,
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
    fn after_get_once(&self, stale: StoredRecord, pause: impl FnOnce() + Send + 'static) {
        *self.stale_get.lock().unwrap() = Some((stale, Box::new(pause)));
    }
}

impl RuntimeStore for FaultStore {
    fn get(&self, kind: RecordKind, id: &str) -> Result<Option<StoredRecord>, SchemaError> {
        let stale = self.stale_get.lock().unwrap().take();
        if let Some((record, pause)) = stale {
            pause();
            return Ok(Some(record));
        }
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
                let launch_id = fresh_launch_id(&rig, "unsaved01");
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
                let unlock_sent = rig
                    .written
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|line| line.trim().eq_ignore_ascii_case("$X"));
                assert_eq!(
                    rig.service.uncertain_jobs.lock().unwrap().is_empty(),
                    !unlock_sent,
                    "{label}：{}",
                    if unlock_sent {
                        "已经写出 $X，失败也要留下待确认停机"
                    } else {
                        "没写出动作字节，不该留下待确认停机"
                    }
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
            let launch_id = fresh_launch_id(&rig, "ordered01");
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
        let launch_id = fresh_launch_id(&rig, "voidsave1");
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

// ---------------------------------------------------------------- 规矩二、三

fn void(rig: &Rig, launch_id: &str, record_id: Option<&str>) -> serde_json::Value {
    rig.service.void_launch(launch_id, record_id).unwrap()
}

fn remembered(rig: &Rig, launch_id: &str) -> bool {
    rig.service
        .launching_workflows
        .lock()
        .unwrap()
        .launches
        .contains_key(launch_id)
}

/// 换一个进程，保留记录。
fn restart(store: &Arc<FaultStore>) -> Rig {
    rig_with(
        false,
        store.clone(),
        Arc::new(Mutex::new(laser_runtime::RuntimeDb::open_memory().unwrap())),
    )
}

#[test]
fn requests_sent_before_a_restart_never_launch_and_never_hide_the_finished_record() {
    for entry in ENTRIES {
        // 已作废的编号：重启后旧请求再到，设备一行都不能收到
        let (rig, store) = fault_rig(false);
        entry.prepare(&rig, "rec-1");
        let voided = fresh_launch_id(&rig, "prevoided");
        assert_eq!(void(&rig, &voided, Some("rec-1"))["state"], "voided");
        let rig = restart(&store);
        let (code, body) = entry.start(&rig, "rec-1", Some(&voided));
        assert_eq!(code, 409, "{entry:?}: {body}");
        assert_eq!(body["detail"]["error_code"], "launch_before_restart");
        assert_device_zero_lines(&rig, "重启前的开刻请求");
        assert!(!remembered(&rig, &voided), "{entry:?}：不得登记进内存");

        // 已刻完的异代编号不能改判为未执行，持久终态保持不变
        let (rig, store) = fault_rig(false);
        entry.prepare(&rig, "rec-1");
        let done = fresh_launch_id(&rig, "predone01");
        assert_eq!(entry.start(&rig, "rec-1", Some(&done)).0, 200);
        wait_idle(&rig.service);
        let rig = restart(&store);
        let (code, body) = entry.start(&rig, "rec-1", Some(&done));
        assert_eq!(code, 409, "{entry:?}: {body}");
        for view in [
            status_of(&rig, &done, Some("rec-1")),
            void(&rig, &done, Some("rec-1")),
        ] {
            assert_eq!(view["state"], "indeterminate", "{entry:?}: {view}");
            assert_eq!(view["voided"], false);
            assert!(view["send_result"].is_null());
            assert_eq!(
                store
                    .inner
                    .get(entry.kind(), "rec-1")
                    .unwrap()
                    .unwrap()
                    .payload["status"],
                "completed"
            );
        }
        assert_device_zero_lines(&rig, "重启后重复提交已刻完的请求");
    }
}

#[test]
fn void_registers_only_when_never_started_is_provable() {
    let (rig, store) = fault_rig(false);
    put_workflow(&rig, "rec-1", "preview_ready");
    let assert_unsure = |launch_id: &str, record_id: Option<&str>, label: &str| {
        for view in [
            status_of(&rig, launch_id, record_id),
            void(&rig, launch_id, record_id),
        ] {
            assert_eq!(view["state"], "indeterminate", "{label}: {view}");
            assert_eq!(view["voided"], false, "{label}: {view}");
        }
        assert!(!remembered(&rig, launch_id), "{label}：说不准时不登记作废");
    };
    assert_unsure(&fresh_launch_id(&rig, "norecord1"), None, "没带 record_id");
    assert_unsure(
        &fresh_launch_id(&rig, "missing01"),
        Some("rec-gone"),
        "任务记录不存在",
    );
    store.on_get(|_, _| Err(SchemaError::Busy));
    assert_unsure(
        &fresh_launch_id(&rig, "readerr01"),
        Some("rec-1"),
        "读库出错",
    );
    store.on_get(|_, _| Ok(()));
    // 条件都齐时照旧能确认没启动
    let provable = fresh_launch_id(&rig, "provable1");
    assert_eq!(void(&rig, &provable, Some("rec-1"))["state"], "voided");
}

#[test]
fn finished_launch_is_never_reported_as_not_started_nor_restarted() {
    let (rig, _store) = fault_rig(false);
    put_workflow(&rig, "rec-1", "preview_ready");
    put_workflow(&rig, "rec-other", "preview_ready");
    let done = fresh_launch_id(&rig, "finished1");
    assert_eq!(Entry::Send.start(&rig, "rec-1", Some(&done)).0, 200);
    wait_idle(&rig.service);

    // 编号与记录冲突时不能把进度贴给另一个任务，也不能覆盖原本的结论
    for view in [
        status_of(&rig, &done, Some("rec-other")),
        void(&rig, &done, Some("rec-other")),
    ] {
        assert_eq!(view["state"], "indeterminate", "{view}");
        assert!(view["send_result"].is_null());
        assert_eq!(view["voided"], false);
    }
    // 同一请求再到也不能重新登记
    let (code, body) = Entry::Send.start(&rig, "rec-1", Some(&done));
    assert_eq!(code, 409, "{body}");
    assert_eq!(body["detail"]["error_code"], "launch_already_settled");
    assert!(remembered(&rig, &done));
    assert_eq!(
        status_of(&rig, &done, Some("rec-1"))["terminal_status"],
        "completed"
    );
}

#[test]
fn finished_while_void_reads_stale_record_stays_finished() {
    // 第一次加锁时编号不在，读记录期间它登记、刻完，且读到的是开刻前的旧记录
    let (rig, store) = fault_rig(false);
    put_workflow(&rig, "rec-1", "preview_ready");
    let launch_id = fresh_launch_id(&rig, "racing001");
    let (paused_tx, paused_rx) = mpsc::channel();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let go_rx = Mutex::new(Some(go_rx));
    let stale = store
        .inner
        .get(RecordKind::Workflow, "rec-1")
        .unwrap()
        .unwrap();
    store.after_get_once(stale, move || {
        let gate = go_rx.lock().unwrap().take().unwrap();
        paused_tx.send(()).unwrap();
        gate.recv_timeout(Duration::from_secs(5)).unwrap();
    });
    let service = rig.service.clone();
    let lid = launch_id.clone();
    let voider = std::thread::spawn(move || service.void_launch(&lid, Some("rec-1")).unwrap());
    paused_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(Entry::Send.start(&rig, "rec-1", Some(&launch_id)).0, 200);
    wait_idle(&rig.service);
    go_tx.send(()).unwrap();
    let view = voider.join().unwrap();
    assert_eq!(view["state"], "finished", "{view}");
    assert!(remembered(&rig, &launch_id));
}

#[test]
fn missing_registration_while_void_waits_for_connecting_is_not_reported_as_voided() {
    let (rig, _store) = fault_rig(false);
    let launch_id = fresh_launch_id(&rig, "connwait1");
    let guard = rig
        .service
        .begin_launch(
            &launch_id,
            Some("rec-1".into()),
            crate::jobs::LaunchPhase::Connecting,
        )
        .unwrap();
    let service = rig.service.clone();
    let lid = launch_id.clone();
    let voider = std::thread::spawn(move || service.void_launch(&lid, Some("rec-1")).unwrap());
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        let mut state = rig.service.launching_workflows.lock().unwrap();
        if state.launches[&launch_id].void_requested {
            // 等待期间这条登记整个没了：不能凭空造一条“已作废”
            state.launches.remove(&launch_id);
            rig.service.launch_cv.notify_all();
            break;
        }
        drop(state);
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    let view = voider.join().unwrap();
    assert_eq!(view["state"], "indeterminate", "{view}");
    drop(guard);
}

#[test]
fn persisted_completed_launch_reports_finished_from_record_and_never_voids() {
    for entry in [Entry::Send, Entry::Calibration] {
        let rig = rig(false);
        let id = "rec-done";
        entry.prepare(&rig, id);
        let lid = fresh_launch_id(&rig, "completed1");
        let (code, result) = entry.start(&rig, id, Some(&lid));
        assert_eq!(code, 200, "{result}");
        wait_idle(&rig.service);
        let written = rig.written.lock().unwrap().len();
        assert!(job_lines(&rig.written) > 0);
        // 模拟本代次登记意外丢失，三个入口都须核对持久记录。
        rig.service
            .launching_workflows
            .lock()
            .unwrap()
            .launches
            .clear();
        let (path, query) = if entry == Entry::Calibration {
            (
                "/api/material-lab/status",
                serde_json::json!({"calibration_id":id,"launch_id":lid}),
            )
        } else {
            (
                "/api/workflow",
                serde_json::json!({"action":"status","workflow_id":id,"launch_id":lid}),
            )
        };
        let (code, record) = desktop(&rig.service, path, query);
        assert_eq!(code, 200, "{record}");
        assert_eq!(record["result"]["status"], "completed");
        let (code, status) = rig.service.dispatch_json(
            "GET",
            &format!("/api/launches/status?launch_id={lid}&record_id={id}"),
            &serde_json::Value::Null,
            laser_contracts::CallerContext::Desktop,
        );
        assert_eq!(code, 200, "{status}");
        let (code, void) = desktop(
            &rig.service,
            "/api/launches/void",
            serde_json::json!({"launch_id":lid,"record_id":id}),
        );
        assert_eq!(code, 200, "{void}");
        for view in [
            &record["result"]["launch"],
            &status["result"],
            &void["result"],
        ] {
            assert_eq!(view["state"], "finished", "{view}");
            assert_eq!(view["voided"], false, "{view}");
            assert_eq!(view["terminal_status"], "completed", "{view}");
        }
        assert!(!remembered(&rig, &lid));
        assert_eq!(rig.written.lock().unwrap().len(), written);
    }
}

#[test]
fn older_launch_never_borrows_the_result_of_a_later_resume() {
    let (rig, store) = fault_rig(false);
    put_workflow(&rig, "rec-1", "cancelled");
    let first = fresh_launch_id(&rig, "firstrun1");
    let mut record = store
        .inner
        .get(RecordKind::Workflow, "rec-1")
        .unwrap()
        .unwrap();
    record.payload["send_result"]["launch_id"] = serde_json::json!(first);
    store.inner.put(&record).unwrap();
    for second in [Some(fresh_launch_id(&rig, "secondrun")), None] {
        store.inner.put(&record).unwrap();
        let (code, body) = Entry::Resume.start(&rig, "rec-1", second.as_deref());
        assert_eq!(code, 200, "{body}");
        wait_idle(&rig.service);
        let view = status_of(&rig, &first, Some("rec-1"));
        assert_eq!(view["state"], "finished", "{view}");
        assert_eq!(view["voided"], false, "{view}");
        assert!(view["terminal_status"].is_null(), "{view}");
        assert_eq!(view["error_code"], "launch_terminal_unavailable", "{view}");
        assert!(view["send_result"].is_null(), "不借用后一次的进度: {view}");
        if let Some(second) = second {
            let view = status_of(&rig, &second, Some("rec-1"));
            assert_eq!(view["terminal_status"], "completed", "{view}");
        }
    }
}

// ---------------------------------------------------------------- 规矩四：审批与启动编号

fn lan() -> laser_contracts::CallerContext {
    laser_contracts::CallerContext::Lan {
        pairing_id: "lan-1".into(),
    }
}

/// 局域网发起一次要审批的开刻，返回（状态码，响应）。
fn ask(
    rig: &Rig,
    record_id: &str,
    launch_id: Option<&str>,
    request_id: Option<&str>,
) -> (u16, serde_json::Value) {
    let mut body = send_body(record_id, "confirm_send", launch_id);
    if let Some(request_id) = request_id {
        body["request_id"] = serde_json::json!(request_id);
    }
    rig.service
        .dispatch_json("POST", "/api/workflow", &body, lan())
}

fn approval_id_of(body: &serde_json::Value) -> String {
    body["result"]["approval_id"].as_str().unwrap().to_owned()
}

fn approve(rig: &Rig, approval_id: &str) -> (u16, serde_json::Value) {
    let digest = rig
        .service
        .approvals()
        .unwrap()
        .get(approval_id)
        .unwrap()
        .digest;
    desktop(
        &rig.service,
        &format!("/v1/approvals/{approval_id}/approve"),
        serde_json::json!({ "digest": digest }),
    )
}

fn approval_status(rig: &Rig, approval_id: &str) -> laser_contracts::ApprovalStatus {
    rig.service
        .approvals()
        .unwrap()
        .get(approval_id)
        .unwrap()
        .status
}

fn strict_rig() -> (Rig, Arc<FaultStore>, Arc<Mutex<laser_runtime::RuntimeDb>>) {
    let store = Arc::new(FaultStore::default());
    let db = Arc::new(Mutex::new(laser_runtime::RuntimeDb::open_memory().unwrap()));
    let rig = rig_with(true, store.clone(), db.clone());
    put_workflow(&rig, "rec-1", "preview_ready");
    (rig, store, db)
}

#[test]
fn rolled_back_approval_keeps_its_launch_waiting_and_can_be_approved_again() {
    let (rig, _store, db) = strict_rig();
    let launch_id = fresh_launch_id(&rig, "rollback1");
    let (code, body) = ask(&rig, "rec-1", Some(&launch_id), None);
    assert_eq!(code, 202, "{body}");
    let approval_id = approval_id_of(&body);
    // 审计写不进去：批准事务整体回滚，数据库里仍是待批
    db.lock()
        .unwrap()
        .test_execute_batch(
            "CREATE TRIGGER no_audit BEFORE INSERT ON audit_log BEGIN SELECT RAISE(ABORT, 'full'); END;",
        )
        .unwrap();
    let (code, body) = approve(&rig, &approval_id);
    assert_eq!(code, 503, "{body}");
    assert_eq!(
        approval_status(&rig, &approval_id),
        laser_contracts::ApprovalStatus::Pending
    );
    let view = status_of(&rig, &launch_id, Some("rec-1"));
    assert_eq!(view["state"], "waiting_approval", "{view}");
    assert_eq!(view["voided"], false, "{view}");
    assert_device_zero_lines(&rig, "批准回滚");
    db.lock()
        .unwrap()
        .test_execute_batch("DROP TRIGGER no_audit;")
        .unwrap();
    let (code, body) = approve(&rig, &approval_id);
    assert_eq!(code, 200, "{body}");
    wait_idle(&rig.service);
    let view = status_of(&rig, &launch_id, Some("rec-1"));
    assert_eq!(view["state"], "finished", "{view}");
}

#[test]
fn approval_failure_with_unreadable_database_stays_unsure() {
    let (rig, store, db) = strict_rig();
    let launch_id = fresh_launch_id(&rig, "unread001");
    let (_, body) = ask(&rig, "rec-1", Some(&launch_id), None);
    let approval_id = approval_id_of(&body);
    // 卡在重算摘要那一步把审批表弄没：批准失败，之后也查不到真实状态
    let broken = db.clone();
    let once = std::sync::Once::new();
    store.on_get(move |_, _| {
        once.call_once(|| {
            broken
                .lock()
                .unwrap()
                .test_execute_batch("ALTER TABLE approvals RENAME TO approvals_gone;")
                .unwrap();
        });
        Ok(())
    });
    let (code, body) = approve(&rig, &approval_id);
    assert_eq!(code, 503, "{body}");
    assert_eq!(body["detail"]["state"], "indeterminate");
    let view = status_of(&rig, &launch_id, Some("rec-1"));
    assert_eq!(view["state"], "waiting_approval", "{view}");
    assert_eq!(view["voided"], false, "{view}");
    db.lock()
        .unwrap()
        .test_execute_batch("ALTER TABLE approvals_gone RENAME TO approvals;")
        .unwrap();
    assert_device_zero_lines(&rig, "审批库不可读");
    assert_eq!(approve(&rig, &approval_id).0, 200);
}

#[test]
fn approval_whose_launch_was_rejected_or_lost_never_runs_without_it() {
    for lost in [false, true] {
        let (rig, _store, _db) = strict_rig();
        let launch_id = fresh_launch_id(&rig, "orphaned1");
        let (_, body) = ask(&rig, "rec-1", Some(&launch_id), None);
        let approval_id = approval_id_of(&body);
        {
            let mut state = rig.service.launching_workflows.lock().unwrap();
            if lost {
                state.launches.remove(&launch_id);
                state.approval_to_launch.remove(&approval_id);
            } else {
                state.launches.get_mut(&launch_id).unwrap().phase =
                    crate::jobs::LaunchPhase::Rejected;
            }
        }
        let (code, body) = approve(&rig, &approval_id);
        assert_eq!(code, 409, "lost={lost}: {body}");
        assert_eq!(
            body["detail"]["error_code"], "launch_not_pending",
            "lost={lost}: {body}"
        );
        assert_device_zero_lines(&rig, "启动编号已拒绝或登记丢失");
        assert_eq!(
            approval_status(&rig, &approval_id),
            laser_contracts::ApprovalStatus::Rejected,
            "lost={lost}：这张审批已经没用，不再留在待批里"
        );
    }
}

#[test]
fn one_approval_keeps_its_first_launch_id() {
    let (rig, _store, _db) = strict_rig();
    let first = fresh_launch_id(&rig, "bindfirst");
    let second = fresh_launch_id(&rig, "bindsecnd");
    let (code, body) = ask(&rig, "rec-1", Some(&first), Some("R"));
    assert_eq!(code, 202, "{body}");
    let approval_id = approval_id_of(&body);
    let (code, body) = ask(&rig, "rec-1", Some(&second), Some("R"));
    assert_eq!(code, 409, "{body}");
    assert_eq!(body["detail"]["error_code"], "approval_launch_conflict");
    assert_eq!(
        status_of(&rig, &first, Some("rec-1"))["state"],
        "waiting_approval"
    );
    assert_eq!(status_of(&rig, &second, Some("rec-1"))["state"], "rejected");
    // 不带编号的同一请求仍按幂等返回原审批
    let (code, body) = ask(&rig, "rec-1", None, Some("R"));
    assert_eq!(code, 202, "{body}");
    assert_eq!(approval_id_of(&body), approval_id);

    assert_eq!(approve(&rig, &approval_id).0, 200);
    wait_idle(&rig.service);
    let view = void(&rig, &first, Some("rec-1"));
    assert_eq!(view["state"], "finished", "执行的是第一个编号: {view}");
    assert_eq!(view["terminal_status"], "completed", "{view}");
}

#[test]
fn approval_bound_to_a_launch_cannot_run_after_restart_even_if_recovery_was_skipped() {
    let (rig, store, db) = strict_rig();
    let launch_id = fresh_launch_id(&rig, "aprboot01");
    let (_, body) = ask(&rig, "rec-1", Some(&launch_id), None);
    let approval_id = approval_id_of(&body);
    let restarted = rig_with(true, store, db);
    let (code, body) = approve(&restarted, &approval_id);
    assert!(code == 409 || code == 410, "{code} {body}");
    assert_device_zero_lines(&restarted, "重启前的审批");
}

#[test]
fn waiting_launch_whose_approval_already_ran_is_reported_as_unsure() {
    let (rig, _store, _db) = strict_rig();
    let launch_id = fresh_launch_id(&rig, "aprran001");
    let (_, body) = ask(&rig, "rec-1", Some(&launch_id), None);
    assert_eq!(approve(&rig, &approval_id_of(&body)).0, 200);
    wait_idle(&rig.service);
    rig.service
        .launching_workflows
        .lock()
        .unwrap()
        .launches
        .get_mut(&launch_id)
        .unwrap()
        .phase = crate::jobs::LaunchPhase::WaitingApproval;
    let view = status_of(&rig, &launch_id, Some("rec-1"));
    assert_eq!(view["state"], "indeterminate", "{view}");
    assert_eq!(view["voided"], false, "{view}");
}

// ---------------------------------------------------------------- 终态不被实时进度盖回

#[test]
fn finished_launch_is_not_painted_back_to_sending_while_the_job_is_still_registered() {
    for entry in ENTRIES {
        for with_launch_id in [true, false] {
            let label = format!("{entry:?} launch_id={with_launch_id}");
            let (rig, store) = fault_rig(false);
            entry.prepare(&rig, "rec-1");
            let launch_id = fresh_launch_id(&rig, "termjob01");
            // 记下在途作业，跑完后放回登记表，停在“终态已写、作业还没注销”的一刻
            let jobs = rig.service.active_jobs.clone();
            let kept = Arc::new(Mutex::new(None));
            let keep = kept.clone();
            store.on_put(move |record| {
                if record.status.as_deref() == Some("sending") {
                    *keep.lock().unwrap() = jobs.lock().unwrap().get("rec-1").cloned();
                }
                Ok(())
            });
            assert_eq!(
                entry.start(&rig, "rec-1", Some(&launch_id)).0,
                200,
                "{label}"
            );
            wait_idle(&rig.service);
            let job = kept.lock().unwrap().take().unwrap();
            rig.service
                .active_jobs
                .lock()
                .unwrap()
                .insert("rec-1".into(), job);
            let mut body = serde_json::json!({
                "action": "status", "workflow_id": "rec-1", "calibration_id": "rec-1"
            });
            if with_launch_id {
                body["launch_id"] = serde_json::json!(launch_id);
            }
            let route = if entry == Entry::Calibration {
                "/api/material-lab/status"
            } else {
                "/api/workflow"
            };
            let (_, view) = desktop(&rig.service, route, body);
            assert_eq!(view["result"]["status"], "completed", "{label}: {view}");
            assert_ne!(
                view["result"]["send_result"]["running"], true,
                "{label}: {view}"
            );
            rig.service.active_jobs.lock().unwrap().clear();
        }
    }
}

#[test]
fn truth_fast_clock_void_cannot_cross_restart() {
    let (rig, store) = fault_rig(false);
    put_workflow(&rig, "rec-1", "preview_ready");
    let (_, info) =
        rig.service
            .dispatch_json("GET", "/api/system/info", &serde_json::Value::Null, lan());
    let generation = info["result"]["launch_generation"].as_str().unwrap();
    let lid = format!("lnch-{generation}-fastclock");
    assert_eq!(void(&rig, &lid, Some("rec-1"))["state"], "voided");
    let restarted = restart(&store);
    assert_eq!(Entry::Send.start(&restarted, "rec-1", Some(&lid)).0, 409);
    assert_eq!(
        status_of(&restarted, &lid, Some("rec-1"))["state"],
        "indeterminate"
    );
    assert!(!remembered(&restarted, &lid));
    let old = format!("lnch-{}-fastclock", unix_millis() + 90_000);
    assert_eq!(Entry::Send.start(&restarted, "rec-1", Some(&old)).0, 409);
    assert!(!remembered(&restarted, &old));
    assert_device_zero_lines(&restarted, "重启后延迟抵达");
}

#[test]
fn truth_capacity_never_blocks_an_unrelated_launch() {
    let (rig, _) = fault_rig(false);
    put_workflow(&rig, "rec-1", "preview_ready");
    for i in 0..514 {
        let id = fresh_launch_id(&rig, &format!("fast{i:05}"));
        drop(
            rig.service
                .begin_launch(&id, None, crate::jobs::LaunchPhase::Materializing)
                .unwrap(),
        );
    }
    let first = fresh_launch_id(&rig, "fast00000");
    assert_eq!(status_of(&rig, &first, None)["state"], "rejected");
    assert_eq!(Entry::Send.start(&rig, "rec-1", Some(&first)).0, 409);
    let lid = fresh_launch_id(&rig, "normal001");
    assert_eq!(Entry::Send.start(&rig, "rec-1", Some(&lid)).0, 200);
    wait_idle(&rig.service);
    let mut state = rig.service.launching_workflows.lock().unwrap();
    let rec = state.launches.get_mut(&lid).unwrap();
    rec.terminal_send_result = Some(serde_json::json!({"dry_run":true,"can_resume":true}));
    drop(state);
    assert_eq!(
        status_of(&rig, &lid, None)["send_result"]["can_resume"],
        false
    );
}

#[test]
fn truth_preflight_cannot_overlay_history() {
    let (rig, store) = fault_rig(false);
    put_workflow(&rig, "rec-1", "cancelled");
    let first = fresh_launch_id(&rig, "previous1");
    let mut old = store
        .inner
        .get(RecordKind::Workflow, "rec-1")
        .unwrap()
        .unwrap();
    old.payload["send_result"]["launch_id"] = serde_json::json!(first);
    store.inner.put(&old).unwrap();
    let restarted = restart(&store);
    let service = restarted.service.clone();
    let queried = Arc::new(std::sync::OnceLock::new());
    let seen = queried.clone();
    store.on_put(move |r| {
        if r.status.as_deref() == Some("sending") {
            let (_, body) = desktop(
                &service,
                "/api/workflow",
                serde_json::json!({"action":"status","workflow_id":"rec-1","launch_id":first}),
            );
            seen.set(body).unwrap();
        }
        Ok(())
    });
    assert_eq!(Entry::Resume.start(&restarted, "rec-1", None).0, 200);
    wait_idle(&restarted.service);
    let view = &queried.get().unwrap()["result"];
    assert_ne!(view["launch"]["state"], "started", "{view}");
    assert!(view["send_result"].is_null(), "{view}");
}

#[test]
fn truth_replayed_approval_reports_execution_after_restart() {
    let (rig, store, db) = strict_rig();
    let lid = fresh_launch_id(&rig, "replayed1");
    let (_, request) = ask(&rig, "rec-1", Some(&lid), None);
    let id = approval_id_of(&request);
    assert_eq!(approve(&rig, &id).0, 200);
    wait_idle(&rig.service);
    let restarted = rig_with(true, store, db);
    let result = restarted
        .service
        .approvals()
        .unwrap()
        .get(&id)
        .unwrap()
        .outcome;
    assert!(result.is_some());
    let (code, body) = approve(&restarted, &id);
    assert_eq!(code, 409);
    assert_eq!(body["detail"]["error_code"], "approval_consumed", "{body}");
    assert_eq!(
        body["detail"]["approval"]["outcome"],
        serde_json::json!(result.unwrap())
    );
    assert!(body["result"].as_str().unwrap().contains("已经执行过"));
    assert_device_zero_lines(&restarted, "已经执行过");
}

#[test]
fn truth_stale_selection_cannot_undo_a_burn() {
    let (rig, store) = fault_rig(false);
    put_calibration(&rig, "matrix");
    let mut record = store
        .inner
        .get(RecordKind::Calibration, "matrix")
        .unwrap()
        .unwrap();
    record.payload["cells"] = serde_json::json!([{"power":500,"speed":1200,"passes":1}]);
    store.inner.put(&record).unwrap();
    let (paused, wait) = mpsc::channel();
    let (resume, go) = mpsc::channel();
    store.after_get_once(record, move || {
        paused.send(()).unwrap();
        go.recv_timeout(Duration::from_secs(5)).unwrap();
    });
    let service = rig.service.clone();
    let select = std::thread::spawn(move || {
        desktop(
            &service,
            "/api/material-lab/select-cell",
            serde_json::json!({"calibration_id":"matrix","cell_number":1}),
        )
    });
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    let lid = fresh_launch_id(&rig, "selection");
    let (code, body) = Entry::Calibration.start(&rig, "matrix", Some(&lid));
    assert_eq!(code, 200, "{body}");
    wait_idle(&rig.service);
    resume.send(()).unwrap();
    let (code, body) = select.join().unwrap();
    assert_eq!(code, 200, "{body}");
    let latest = store
        .inner
        .get(RecordKind::Calibration, "matrix")
        .unwrap()
        .unwrap();
    assert_eq!(latest.payload["selected_cell_number"], 1);
    assert_eq!(latest.payload["send_result"]["launch_id"], lid);
    assert_eq!(latest.payload["status"], "completed");
    assert_eq!(Entry::Calibration.start(&rig, "matrix", None).0, 400);
}

#[test]
fn truth_spawn_failure_is_repaired_by_status_without_overwriting_later_fields() {
    for entry in ENTRIES {
        for replaced in [false, true] {
            let (rig, store) = fault_rig(false);
            entry.prepare(&rig, "rec-1");
            let before = store.inner.get(entry.kind(), "rec-1").unwrap().unwrap();
            let lid = fresh_launch_id(&rig, "spawnfail");
            store.on_put(|r| {
                if r.status.as_deref() == Some("sending") {
                    Ok(())
                } else {
                    Err(SchemaError::Busy)
                }
            });
            rig.service
                .fail_next_send_spawn
                .store(true, std::sync::atomic::Ordering::Release);
            let (code, body) = entry.start(&rig, "rec-1", Some(&lid));
            assert_eq!(code, 500, "{body}");
            assert_eq!(job_lines(&rig.written), 0);
            let mut current = store.inner.get(entry.kind(), "rec-1").unwrap().unwrap();
            assert_eq!(current.payload["status"], "sending");
            current.payload["selected_cell_number"] = serde_json::json!(7);
            if replaced {
                current.payload["send_result"]["launch_id"] = serde_json::json!("later");
            }
            store.inner.put(&current).unwrap();
            store.on_put(|_| Ok(()));
            let route = if entry == Entry::Calibration {
                "/api/material-lab/status"
            } else {
                "/api/workflow"
            };
            let (_, body) = desktop(
                &rig.service,
                route,
                serde_json::json!({"action":"status","workflow_id":"rec-1","calibration_id":"rec-1"}),
            );
            let expected = if replaced { &current } else { &before };
            assert_eq!(
                body["result"]["status"], expected.payload["status"],
                "{body}"
            );
            let after = store.inner.get(entry.kind(), "rec-1").unwrap().unwrap();
            assert_eq!(after.payload["selected_cell_number"], 7);
            assert_eq!(
                after.payload["send_result"],
                expected.payload["send_result"]
            );
            assert_eq!(status_of(&rig, &lid, Some("rec-1"))["state"], "rejected");
        }
    }
}

#[test]
fn truth_failed_restore_is_repaired_by_starting_again() {
    for entry in ENTRIES {
        for with_id in [true, false] {
            let (rig, store) = fault_rig(false);
            entry.prepare(&rig, "rec-1");
            store.on_put(|r| {
                if r.status.as_deref() == Some("sending") {
                    Ok(())
                } else {
                    Err(SchemaError::Busy)
                }
            });
            rig.service
                .fail_next_send_spawn
                .store(true, std::sync::atomic::Ordering::Release);
            assert_eq!(entry.start(&rig, "rec-1", None).0, 500, "{entry:?}");
            assert_eq!(job_lines(&rig.written), 0);
            store.on_put(|_| Ok(()));
            // 中间不查状态，直接再点开始
            let lid = with_id.then(|| fresh_launch_id(&rig, "startagain"));
            let (code, body) = entry.start(&rig, "rec-1", lid.as_deref());
            assert_eq!(code, 200, "{entry:?} {with_id}: {body}");
            wait_idle(&rig.service);
        }
    }
}
