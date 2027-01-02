use super::*;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

// 消息只持状态，不持发送端或机器句柄。最后一个生产者释放后，线程排空队列即退出。
enum Command {
    Save {
        current: Arc<StopState>,
        replaced: Vec<Arc<StopState>>,
    },
    Drain(Sender<()>),
}

#[derive(Clone)]
pub(crate) struct StopWriter(Sender<Command>);

impl StopWriter {
    pub(crate) fn start(db: Db) -> Self {
        let (tx, rx) = mpsc::channel();
        let started = std::thread::Builder::new()
            .name("laser-stop-writer".into())
            .spawn(move || {
                for command in rx {
                    match command {
                        Command::Save { current, replaced } => {
                            let Ok(db) = db.lock() else {
                                laser_runtime::app_log::error("laser", "停机提醒库锁不可用");
                                continue;
                            };
                            if save(&db, &current) {
                                for old in replaced {
                                    old.bits.fetch_and(!REPLACING, SeqCst);
                                    save(&db, &old);
                                }
                            }
                        }
                        Command::Drain(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            });
        if let Err(error) = started {
            laser_runtime::app_log::error("laser", format!("停机提醒写线程启动失败：{error}"));
        }
        Self(tx)
    }

    fn post(&self, command: Command) -> bool {
        if self.0.send(command).is_err() {
            laser_runtime::app_log::error("laser", "停机提醒写线程不可用，未能保存变更");
            return false;
        }
        true
    }
}

// 只在写线程持库锁时读位。旧消息也可能先看到同机替换，直到新行写成功都必须保住旧停机位。
fn save(db: &RuntimeDb, state: &StopState) -> bool {
    let bits = state.bits.load(SeqCst);
    let stop = bits & (STOP | REPLACING) != 0;
    if let Err(error) = db.sync_stop(&state.row, stop, bits & AIR != 0) {
        laser_runtime::app_log::warn("laser", format!("同步停机提醒失败：{error:?}"));
        return false;
    }
    true
}

impl StopRun {
    pub(crate) fn enqueue(&self) {
        self.enqueue_replacing(Vec::new());
    }

    pub(super) fn enqueue_replacing(&self, replaced: Vec<Arc<StopState>>) {
        self.writer.post(Command::Save {
            current: self.state.clone(),
            replaced,
        });
    }
}

impl ApiService {
    /// 仅供正常退出在全部急停回调后调用。等待时不得持库锁或记录转换锁。
    pub fn drain_stop_writes(&self, timeout: Duration) -> bool {
        let Some(writer) = &self.stop_writer else {
            return true;
        };
        let (done, rx) = mpsc::channel();
        writer.post(Command::Drain(done)) && rx.recv_timeout(timeout).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(writer: &StopWriter, id: &str) -> Arc<StopRun> {
        StopRun::new(
            writer.clone(),
            UnresolvedStop {
                rowid: None,
                run_id: id.into(),
                job_id: "same".into(),
                mode: "serial".into(),
                target: "test".into(),
                connection: "test".into(),
                started_at: 1,
                stop_pending: true,
                air_pending: true,
            },
            false,
        )
    }
    fn drain(writer: &StopWriter) {
        let (done, rx) = mpsc::channel();
        assert!(writer.post(Command::Drain(done)));
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
    }

    #[test]
    fn disconnected_writer_does_not_block_or_fall_back_to_the_database() {
        let db = Mutex::new(RuntimeDb::open_memory().unwrap());
        let (tx, rx) = mpsc::channel();
        drop(rx);
        let writer = StopWriter(tx);
        let run = run(&writer, "offline");
        let lock = db.lock().unwrap();
        lock.begin_stop(&run.state.row).unwrap();
        let (done, wait) = mpsc::channel();
        std::thread::spawn(move || {
            run.complete();
            done.send(()).unwrap();
        });
        wait.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(lock.unresolved_stops().unwrap().len(), 1);
    }

    #[test]
    fn last_sender_drop_drains_pending_writes_and_releases_db() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("test.db");
        let db = Arc::new(Mutex::new(RuntimeDb::open(&file).unwrap()));
        let weak = Arc::downgrade(&db);
        let writer = StopWriter::start(db.clone());
        let run = run(&writer, "last");
        let lock = db.lock().unwrap();
        lock.begin_stop(&run.state.row).unwrap();
        run.complete();
        drop(run);
        drop(writer);
        drop(lock);
        drop(db);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while weak.strong_count() != 0 {
            assert!(std::time::Instant::now() < deadline, "写线程没有归还数据库");
            std::thread::yield_now();
        }
        assert!(
            RuntimeDb::open(&file)
                .unwrap()
                .unresolved_stops()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn failed_write_keeps_old_stop_and_continues_in_order() {
        let db = Arc::new(Mutex::new(RuntimeDb::open_memory().unwrap()));
        let writer = StopWriter::start(db.clone());
        let old = run(&writer, "old");
        let new = run(&writer, "new");
        let later = run(&writer, "later");
        let lock = db.lock().unwrap();
        lock.begin_stop(&old.state.row).unwrap();
        lock.test_execute_batch(
            "CREATE TRIGGER deny_new BEFORE INSERT ON unresolved_stops WHEN NEW.run_id='new'
             BEGIN SELECT RAISE(ABORT, 'deny'); END;",
        )
        .unwrap();
        old.enqueue();
        old.state.bits.store(REPLACING | AIR, SeqCst);
        new.enqueue_replacing(vec![old.state.clone()]);
        later.enqueue();
        drop(lock);
        drain(&writer);
        let rows = db.lock().unwrap().unresolved_stops().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].run_id, "old");
        assert!(rows[0].stop_pending);
        assert_eq!(rows[1].run_id, "later");
    }

    #[test]
    fn queued_updates_read_latest_bits_and_never_reopen_a_sealed_run() {
        let db = Arc::new(Mutex::new(RuntimeDb::open_memory().unwrap()));
        let writer = StopWriter::start(db.clone());
        let old = run(&writer, "old");
        let new = run(&writer, "new");
        let lock = db.lock().unwrap();
        lock.begin_stop(&old.state.row).unwrap();
        old.enqueue();
        old.state.bits.store(REPLACING | AIR, SeqCst);
        new.enqueue_replacing(vec![old.state.clone()]);
        drop(lock);
        drain(&writer);
        let lock = db.lock().unwrap();
        let rows = lock.unresolved_stops().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].stop_pending && rows[0].air_pending);
        assert!(rows[1].stop_pending);
        old.enqueue();
        old.complete();
        assert!(!old.late_air());
        drop(lock);
        drain(&writer);
        let rows = db.lock().unwrap().unresolved_stops().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].run_id, "new");
    }
}
