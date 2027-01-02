use super::*;
use std::sync::mpsc::{self, Receiver, Sender};

const LIMIT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq)]
enum At {
    Reject,
    Handshake,
    Motion,
}

pub(super) struct Gate {
    reached: Sender<()>,
    resume: Receiver<()>,
    at: At,
}

impl FrameControl {
    fn gated(at: At) -> (Arc<Self>, Receiver<()>, Sender<()>) {
        let control = Self::new(false);
        let (reached, ready) = mpsc::channel();
        let (go, resume) = mpsc::channel();
        *control.gate.lock().unwrap() = Some(Gate {
            reached,
            resume,
            at,
        });
        control.release.store(true, Ordering::Release);
        (control, ready, go)
    }

    pub(super) fn pause(&self, line: &str) -> Result<(), String> {
        let mut gate = self.gate.lock().unwrap();
        if line.is_empty()
            || gate
                .as_ref()
                .is_none_or(|g| g.at == At::Motion && line.starts_with('$'))
        {
            return Ok(());
        }
        let gate = gate.take().unwrap();
        gate.reached.send(()).unwrap();
        gate.resume.recv_timeout(LIMIT).unwrap();
        if gate.at == At::Reject {
            return Err("预检握手被拒".into());
        }
        Ok(())
    }
}

fn press_serial(s: &Arc<ApiService>, control: &FrameControl) {
    let count = || {
        control
            .stops
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .filter(|b| **b == 0x18)
            .count()
    };
    let before = count();
    let mut body = framing_body();
    body["action"] = json!("emergency_stop");
    body["confirmed"] = true.into();
    let service = s.clone();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(post(&service, "/api/safe-action", body));
    });
    let (_, reply) = rx.recv_timeout(LIMIT).expect("急停未按时返回");
    assert!(count() > before, "独占串口未写出急停: {reply}");
}

#[test]
fn rejected_preflight_releases_exclusive_port_while_db_locked() {
    let (_dir, db) = disk();
    let (control, ready, go) = FrameControl::gated(At::Reject);
    let s = frame_service(&db, &control);
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        let service = &s;
        scope.spawn(move || {
            let _ = tx.send(post(service, "/api/device/framing", framing_body()));
        });
        ready.recv_timeout(LIMIT).unwrap();
        let lock = db.lock().unwrap();
        assert_eq!(lock.unresolved_stops().unwrap().len(), 1);
        go.send(()).unwrap();
        let result = rx.recv_timeout(LIMIT);
        if result.is_err() {
            drop(lock);
            panic!("预检拒绝仍在等待停机库锁，独占串口未释放");
        }
        let (code, reply) = result.unwrap();
        assert_eq!(code, 400, "{reply}");
        assert_eq!(control.dropped.load(Ordering::Acquire), 1);
        press_serial(&s, &control);
    });
    drain(&s);
    assert!(db.lock().unwrap().unresolved_stops().unwrap().is_empty());
}

fn seed_serial(db: &Db) {
    let spec = laser_device::ConnectionSpec::Serial {
        port: "MOSS-PLACEHOLDER".into(),
        baud_rate: 230400,
    };
    db.lock()
        .unwrap()
        .begin_stop(&laser_runtime::db::UnresolvedStop {
            rowid: None,
            run_id: "old".into(),
            job_id: "old-job".into(),
            mode: "serial".into(),
            target: spec.canonical_target_key(),
            connection: spec.describe(),
            stop_pending: true,
            air_pending: true,
            started_at: 1,
        })
        .unwrap();
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Path {
    Cancel,
    FrameFailed,
    FrameDone,
    ActionFailed,
    NewIdle,
    SpawnFailed,
}

fn locked_request(path: Path) {
    let (dir, db) = disk();
    if path == Path::NewIdle {
        seed_serial(&db);
    }
    let at = match path {
        Path::Cancel | Path::NewIdle | Path::SpawnFailed => At::Handshake,
        _ => At::Motion,
    };
    let (control, ready, go) = FrameControl::gated(at);
    control.disconnect.store(
        matches!(path, Path::FrameFailed | Path::ActionFailed),
        Ordering::Release,
    );
    let mut s = frame_service(&db, &control);
    if path == Path::SpawnFailed {
        s = independent_workflow_store(s, &dir);
        put_workflow(&s, "wf-spawn");
        s.fail_next_send_spawn.store(true, Ordering::SeqCst);
    }
    let mut body = framing_body();
    body["confirmed"] = true.into();
    let (tx, rx) = mpsc::channel();
    std::thread::scope(|scope| {
        let service = &s;
        let root = dir.path();
        scope.spawn(move || {
            let response = match path {
                Path::ActionFailed => {
                    body["action"] = json!("relative_move");
                    body["x"] = 1.into();
                    body["y"] = 0.into();
                    post(service, "/api/safe-action", body)
                }
                Path::SpawnFailed => {
                    let (file, sha) = launch_file(root, "wf-spawn");
                    service
                        .launch_send_job(
                            "wf-spawn",
                            file,
                            &sha,
                            body.as_object().unwrap(),
                            &laser_contracts::CallerContext::Desktop,
                        )
                        .unwrap_err()
                }
                _ => post(service, "/api/device/framing", body),
            };
            let _ = tx.send(response);
        });
        ready.recv_timeout(LIMIT).expect("没有到达设备同步点");
        let lock = db.lock().unwrap();
        if path == Path::Cancel {
            s.active_jobs
                .lock()
                .unwrap()
                .values()
                .next()
                .unwrap()
                .cancel
                .cancel();
        }
        go.send(()).unwrap();
        let Ok((code, reply)) = rx.recv_timeout(LIMIT) else {
            drop(lock);
            panic!("{path:?} 等待库锁");
        };
        match path {
            Path::FrameDone | Path::NewIdle => assert_eq!(code, 200, "{reply}"),
            Path::Cancel => assert_eq!(code, 409, "{reply}"),
            Path::ActionFailed => assert_eq!(reply["success"], false, "{reply}"),
            Path::FrameFailed => assert_eq!(code, 500, "{reply}"),
            Path::SpawnFailed => {
                assert_eq!(code, 500, "{reply}");
                assert!(reply.to_string().contains("无法启动发送线程"), "{reply}");
            }
        }
        assert_eq!(s.active_job_count(), 0);
        press_serial(&s, &control);
    });
    drain(&s);
    let rows = db.lock().unwrap().unresolved_stops().unwrap();
    match path {
        Path::FrameDone | Path::SpawnFailed => assert!(rows.is_empty(), "{rows:?}"),
        Path::NewIdle => {
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].run_id, "old");
            assert!(!rows[0].stop_pending && rows[0].air_pending);
        }
        _ => {
            assert_eq!(rows.len(), 1, "{rows:?}");
            assert!(rows[0].stop_pending);
        }
    }
}

#[test]
fn cancelled_preflight_with_locked_db() {
    locked_request(Path::Cancel);
}
#[test]
fn framing_failure_with_locked_db() {
    locked_request(Path::FrameFailed);
}
#[test]
fn framing_completion_with_locked_db() {
    locked_request(Path::FrameDone);
}
#[test]
fn failed_single_action_with_locked_db() {
    locked_request(Path::ActionFailed);
}
#[test]
fn idle_clears_only_old_stop_with_locked_db() {
    locked_request(Path::NewIdle);
}
#[test]
fn spawn_failure_with_locked_db() {
    locked_request(Path::SpawnFailed);
}

#[test]
fn confirmation_returns_with_locked_db() {
    let (_dir, db) = disk();
    seed_serial(&db);
    let control = FrameControl::new(false);
    let s = frame_service(&db, &control);
    let token = alerts(&s)["jobs"][0]["confirm_token"].clone();
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        let lock = db.lock().unwrap();
        let service = &s;
        scope.spawn(move || {
            let _ = tx.send(ack(service, "old-job", &token));
        });
        let result = rx.recv_timeout(LIMIT);
        if result.is_err() {
            drop(lock);
            panic!("确认等待库锁");
        }
        assert_eq!(result.unwrap(), 200);
        assert_eq!(alerts(&s)["jobs"], json!([]));
        assert_eq!(lock.unresolved_stops().unwrap().len(), 1);
        press_serial(&s, &control);
    });
    drain(&s);
    assert!(db.lock().unwrap().unresolved_stops().unwrap().is_empty());
}

// 单独隔离 workflow 的 sending、终态、回滚写入。它们必须同步，测试锁住的是真实停机库。
fn independent_workflow_store(s: Arc<ApiService>, dir: &tempfile::TempDir) -> Arc<ApiService> {
    let connection = RuntimeDb::open(dir.path().join("test.db")).unwrap();
    let store = laser_runtime::SplitSqliteStore::new(Arc::new(Mutex::new(connection)), None);
    Arc::new(Arc::into_inner(s).unwrap().with_store(Arc::new(store)))
}

fn locked_send(fail: bool) {
    let (dir, db) = disk();
    let (control, ready, go) = FrameControl::gated(At::Motion);
    control.disconnect.store(fail, Ordering::Release);
    let s = independent_workflow_store(frame_service(&db, &control), &dir);
    let (file, sha) = launch_file(dir.path(), "wf-serial");
    put_workflow(&s, "wf-serial");
    let mut body = framing_body();
    body["confirmed"] = true.into();
    s.launch_send_job(
        "wf-serial",
        file,
        &sha,
        body.as_object().unwrap(),
        &laser_contracts::CallerContext::Desktop,
    )
    .unwrap();
    ready.recv_timeout(LIMIT).unwrap();
    let lock = db.lock().unwrap();
    assert_eq!(lock.unresolved_stops().unwrap().len(), 1);
    let seq = s.twin_event_wake.current_seq();
    go.send(()).unwrap();
    s.twin_event_wake.wait_timeout_since(seq, Some(LIMIT));
    assert_ne!(seq, s.twin_event_wake.current_seq(), "发送线程未返回");
    assert_eq!(s.active_job_count(), 0);
    assert_eq!(s.uncertain_jobs.lock().unwrap().len(), usize::from(fail));
    press_serial(&s, &control);
    drop(lock);
    drain(&s);
    let rows = db.lock().unwrap().unresolved_stops().unwrap();
    assert_eq!(rows.len(), usize::from(fail));
    if fail {
        assert!(rows[0].stop_pending);
    }
}

#[test]
fn send_completion_with_locked_db() {
    locked_send(false);
}
#[test]
fn send_failure_with_locked_db() {
    locked_send(true);
}
