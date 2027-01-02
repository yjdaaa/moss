use super::*;
use std::sync::mpsc;

impl ShutdownCoordinator {
    pub(super) fn register_stop_service(&self, api: &Arc<ApiService>) {
        *self.stop_service.lock().unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(api);
    }

    // 全部急停回调结束后才进入。排空、任务终态与 WAL 共用一秒，等待队列时不拿转换锁或库锁。
    pub(super) fn finish_database(&self) {
        let Some(db) = self.db.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
            return;
        };
        let deadline = Instant::now() + Duration::from_secs(1);
        let api = self
            .stop_service
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .upgrade();
        if let Some(api) = api
            && !api.drain_stop_writes(deadline.saturating_duration_since(Instant::now()))
        {
            laser_runtime::app_log::warn("laser-host", "退出时停机提醒队列未排空");
        }
        if Instant::now() >= deadline {
            return;
        }

        // 记录转换锁也可能由等待同一库的发送线程持有。退出线程不直接获取这两把锁。
        let (done, finished) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("laser-shutdown-db".into())
            .spawn(move || {
                let _transition = laser_api::record_transition_guard();
                if let Ok(db) = db.lock() {
                    let _ = db.abort_active_records_on_shutdown();
                    db.maintenance_on_shutdown();
                }
                let _ = done.send(());
            });
        if let Err(error) = worker {
            laser_runtime::app_log::error("laser-host", format!("退出收尾线程启动失败：{error}"));
        } else if finished
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .is_err()
        {
            laser_runtime::app_log::warn("laser-host", "退出时任务记录与 WAL 整理未完成");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use laser_contracts::CallerContext::Desktop;
    use laser_device::{DeviceTransport, FakeGrbl};
    use serde_json::json;

    fn check_shutdown(timeout: bool) {
        let db = Arc::new(Mutex::new(RuntimeDb::open_memory().unwrap()));
        db.lock()
            .unwrap()
            .test_execute_batch(
                "INSERT INTO unresolved_stops VALUES('run','job','serial','broken','broken',1,0,1)",
            )
            .unwrap();
        let api = Arc::new(
            ApiService::new(
                LaserSettings {
                    default_connection_mode: "serial".into(),
                    engraving_mode: "raster".into(),
                    web_host: "127.0.0.1".into(),
                    web_port: 0,
                    material_params_file: None,
                },
                builtin_material_library(),
            )
            .with_runtime_db(db.clone()),
        );
        let coordinator = ShutdownCoordinator::new();
        coordinator.register_db(db.clone());
        coordinator.register_stop_service(&api);
        let fake = FakeGrbl::new(["Grbl 1.1".into()]);
        let abort = fake.raw_abort_handle().unwrap();
        let (sent, wrote) = mpsc::channel();
        coordinator.register_raw_abort(move || {
            abort()?;
            sent.send(()).unwrap();
            Ok(())
        });
        let (_, list) = api.dispatch_json("GET", "/api/jobs/stop-targets", &json!(null), Desktop);
        let token = &list["result"]["jobs"][0]["confirm_token"];
        let lock = db.lock().unwrap();
        let (code, reply) = api.dispatch_json(
            "POST",
            "/api/jobs/acknowledge-stop",
            &json!({"job_id":"job","confirmed":true,"confirm_token":token}),
            Desktop,
        );
        assert_eq!(code, 200, "{reply}");
        assert_eq!(lock.unresolved_stops().unwrap().len(), 1);
        let (done, end) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let start = Instant::now();
            assert!(coordinator.trigger_shutdown());
            done.send(start.elapsed()).unwrap();
        });
        wrote.recv_timeout(Duration::from_millis(500)).unwrap();
        assert_eq!(fake.realtime(), vec![0x18]);
        assert!(matches!(
            end.recv_timeout(Duration::from_millis(50)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        if timeout {
            let elapsed = end.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(
                (Duration::from_millis(950)..Duration::from_millis(1600)).contains(&elapsed),
                "{elapsed:?}"
            );
            assert_eq!(lock.unresolved_stops().unwrap().len(), 1);
            drop(lock);
        } else {
            drop(lock);
            assert!(end.recv_timeout(Duration::from_secs(1)).unwrap() < Duration::from_secs(1));
            assert!(db.lock().unwrap().unresolved_stops().unwrap().is_empty());
        }
        worker.join().unwrap();
    }

    #[test]
    fn shutdown_stops_before_draining_queued_confirmation() {
        check_shutdown(false);
    }

    #[test]
    fn shutdown_gives_up_after_one_second_with_locked_db() {
        check_shutdown(true);
    }
}
