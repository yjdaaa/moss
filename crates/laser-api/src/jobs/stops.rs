//! 同一次执行共享一份状态。确认或正常完成会封存；封存后迟到的气泵结论不能把行写回来。
//! 只清停机位不封存，迟到的 EOF 仍可补上气泵位。库读写都在任务表锁放开之后。
use super::*;
use laser_runtime::{RuntimeDb, db::UnresolvedStop};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering::SeqCst},
};

type Db = Arc<Mutex<RuntimeDb>>;
const STOP: u8 = 1;
const AIR: u8 = 2;
const SEALED: u8 = 4;
pub(crate) struct StopRun {
    db: Db,
    row: UnresolvedStop,
    bits: AtomicU8,
    recovered: bool,
}
pub(crate) type Run = Option<Arc<StopRun>>;

impl StopRun {
    fn new(db: Db, row: UnresolvedStop, recovered: bool) -> Arc<Self> {
        let bits = (u8::from(row.stop_pending) * STOP) | (u8::from(row.air_pending) * AIR);
        Arc::new(Self {
            db,
            row,
            bits: AtomicU8::new(bits),
            recovered,
        })
    }
    pub(crate) fn recovered_at(&self) -> Option<u64> {
        self.recovered.then_some(self.row.started_at)
    }
    fn write(&self, db: &RuntimeDb) -> bool {
        // 调用方已持有库锁。封存后的读取必须盖过锁外看到的旧气泵位。
        let bits = self.bits.load(SeqCst);
        let open = bits & SEALED == 0;
        match db.sync_stop(&self.row, open && bits & STOP != 0, open && bits & AIR != 0) {
            Ok(()) => true,
            Err(e) => {
                laser_runtime::app_log::warn("laser", format!("同步停机提醒失败：{e:?}"));
                false
            }
        }
    }
    pub(crate) fn sync(&self) -> bool {
        match self.db.lock() {
            Ok(db) => self.write(&db),
            Err(_) => {
                laser_runtime::app_log::warn("laser", "停机提醒库不可用");
                false
            }
        }
    }
    pub(crate) fn clear_air(&self) {
        self.bits.fetch_and(!AIR, SeqCst);
    }
    pub(crate) fn clear_stop(&self) {
        self.bits.fetch_and(!STOP, SeqCst);
    }
    fn seal(&self) {
        let mut cur = self.bits.load(SeqCst);
        loop {
            let next = (cur & !(STOP | AIR)) | SEALED;
            match self.bits.compare_exchange(cur, next, SeqCst, SeqCst) {
                Ok(_) => return,
                Err(seen) => cur = seen,
            }
        }
    }
    /// 两位都已清掉才封存。气泵位还在时什么都不做，迟到的 EOF 仍能补上。
    pub(crate) fn close_if_clear(&self) {
        let mut cur = self.bits.load(SeqCst);
        loop {
            if cur & (SEALED | STOP | AIR) != 0 {
                return;
            }
            match self
                .bits
                .compare_exchange(cur, cur | SEALED, SeqCst, SeqCst)
            {
                Ok(_) => return,
                Err(seen) => cur = seen,
            }
        }
    }
    pub(crate) fn complete(&self) {
        self.seal();
        self.sync();
    }
    pub(crate) fn late_air(&self) -> bool {
        let mut cur = self.bits.load(SeqCst);
        loop {
            if cur & SEALED != 0 {
                return false;
            }
            match self.bits.compare_exchange(cur, cur | AIR, SeqCst, SeqCst) {
                Ok(_) => return true,
                Err(seen) => cur = seen,
            }
        }
    }
    // 横幅 EOF 后可能还要重连补发 0x18，绝不在该线程等库。
    pub(crate) fn defer_sync(self: &Arc<Self>) {
        let run = self.clone();
        if std::thread::Builder::new()
            .name("laser-air-alert".into())
            .spawn(move || run.sync())
            .is_err()
        {
            laser_runtime::app_log::warn("laser", "无法启动气泵提醒写入线程");
        }
    }
}

impl ApiService {
    pub(crate) fn restore_stops(&self, db: &Db) {
        let rows = match db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .unresolved_stops()
        {
            Ok(rows) => rows,
            Err(e) => {
                laser_runtime::app_log::warn("laser", format!("读取未确认停机记录失败：{e:?}"));
                return;
            }
        };
        let mut pending = self
            .uncertain_jobs
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut alerts = self
            .manual_air_off_alerts
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        for row in rows {
            let run = StopRun::new(db.clone(), row, true);
            let r = &run.row;
            let spec = laser_device::ConnectionSpec::from_target_key(&r.connection)
                .filter(|s| s.canonical_target_key() == r.target);
            if r.stop_pending {
                pending.insert(
                    r.run_id.clone(),
                    Arc::new(UncertainJob {
                        run: Some(run.clone()),
                        generation: Default::default(),
                        workflow_id: r.job_id.clone(),
                        mode: match r.mode.as_str() {
                            "network" => "network",
                            "serial" => "serial",
                            "sd_offline" => "sd_offline",
                            _ => "unknown",
                        },
                        target: r.target.clone(),
                        spec,
                        cancel: Default::default(),
                        transport: Default::default(),
                        discarded: Default::default(),
                        banner_wait_active: Default::default(),
                        last_banner_outcome: Default::default(),
                        uses_air_assist: r.air_pending,
                        connection_lost: true.into(),
                        result_unknown: true,
                        fallback_estop_failed: false,
                    }),
                );
            }
            if r.air_pending {
                alerts.insert(
                    r.run_id.clone(),
                    ManualAirOffAlert {
                        run: Some(run.clone()),
                        generation: Default::default(),
                        job_id: r.job_id.clone(),
                        target: r.target.clone(),
                        created_at: r.started_at,
                        hint: MANUAL_AIR_OFF_HINT.into(),
                    },
                );
            }
        }
    }
}

pub(crate) fn new_run(
    db: Option<&Db>,
    job: &ActiveJob,
    spec: &laser_device::ConnectionSpec,
    air: bool,
) -> Run {
    let db = db?;
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).expect("无法生成执行编号");
    Some(StopRun::new(
        db.clone(),
        UnresolvedStop {
            rowid: None,
            run_id: hex::encode(nonce),
            job_id: job.workflow_id.clone(),
            target: spec.canonical_target_key(),
            connection: spec.describe(),
            mode: job.mode.into(),
            started_at: crate::unix_seconds(),
            stop_pending: true,
            air_pending: air,
        },
        false,
    ))
}

pub(crate) fn clear_idle(old: &[Arc<UncertainJob>]) {
    for job in old {
        if let Some(run) = &job.run {
            run.clear_stop();
            run.sync();
        }
    }
}

pub(crate) struct PendingStopWrite {
    job: Arc<UncertainJob>,
    old: Vec<Arc<UncertainJob>>,
}

impl PendingStopWrite {
    /// 新记录没写上时保留同机旧停机位。调用方必须先放开串口句柄再写。
    pub(crate) fn sync(self) {
        let wrote = self.job.run.as_ref().is_none_or(|run| run.sync());
        if wrote {
            clear_idle(&self.old);
        }
    }

    /// 外层还握着任务句柄时用。线程起不来就在当前线程写，不能把这一行丢掉。
    pub(crate) fn sync_off_thread(self) {
        let slot = Arc::new(Mutex::new(Some(self)));
        let worker = Arc::clone(&slot);
        if std::thread::Builder::new()
            .name("laser-stop-write".into())
            .spawn(move || {
                if let Some(write) = worker.lock().unwrap_or_else(|p| p.into_inner()).take() {
                    write.sync();
                }
            })
            .is_err()
        {
            laser_runtime::app_log::warn("laser", "无法启动停机记录写入线程，改为当前线程写入");
            if let Some(write) = slot.lock().unwrap_or_else(|p| p.into_inner()).take() {
                write.sync();
            }
        }
    }
}

/// 只改内存。库写入由返回值在句柄放开之后做。
pub(crate) fn stage_handoff(
    active: &ActiveJobs,
    pending: &UncertainJobs,
    alerts: &ManualAirOffAlerts,
    job: Arc<UncertainJob>,
) -> PendingStopWrite {
    let mut old = Vec::new();
    {
        let mut jobs = active.lock().unwrap_or_else(|p| p.into_inner());
        let mut pending = pending.lock().unwrap_or_else(|p| p.into_inner());
        let mut alerts = alerts.lock().unwrap_or_else(|p| p.into_inner());
        jobs.remove(&job.workflow_id);
        pending.retain(|_, j| {
            if laser_device::targets_match_canonical(&j.target, &job.target) {
                old.push(j.clone());
                false
            } else {
                true
            }
        });
        if job.manual_air_off_required() {
            job.add_air(&mut alerts);
        } else if let Some(run) = &job.run {
            run.clear_air();
        }
        pending.insert(job.entry_key(), job.clone());
    }
    PendingStopWrite { job, old }
}

#[cfg(test)]
pub(crate) fn handoff(
    active: &ActiveJobs,
    pending: &UncertainJobs,
    alerts: &ManualAirOffAlerts,
    job: Arc<UncertainJob>,
) {
    stage_handoff(active, pending, alerts, job).sync();
}

impl UncertainJob {
    fn entry_key(&self) -> String {
        self.run.as_ref().map_or_else(
            || format!("pending-{}", self.generation.0),
            |r| r.row.run_id.clone(),
        )
    }
    pub(crate) fn add_air(
        &self,
        alerts: &mut std::collections::BTreeMap<String, ManualAirOffAlert>,
    ) -> bool {
        if let Some(run) = &self.run
            && !run.late_air()
        {
            return false;
        }
        // 没有本次执行编号时沿用旧键：同一台机器的气泵提醒互相覆盖。有编号后按这一次执行分开，避免两台机器互相盖掉。
        let key = self
            .run
            .as_ref()
            .map(|run| run.row.run_id.clone())
            .unwrap_or_else(|| self.target.clone());
        alerts.insert(
            key,
            ManualAirOffAlert {
                run: self.run.clone(),
                generation: Default::default(),
                job_id: self.workflow_id.clone(),
                target: self.target.clone(),
                created_at: crate::unix_seconds(),
                hint: MANUAL_AIR_OFF_HINT.into(),
            },
        );
        true
    }
}

pub(crate) struct StopGuard {
    active: ActiveJobs,
    pending: UncertainJobs,
    alerts: ManualAirOffAlerts,
    job: Option<Arc<ActiveJob>>,
    spec: laser_device::ConnectionSpec,
    pub(crate) run: Run,
    pub(crate) armed: bool,
}
impl StopGuard {
    pub(crate) fn register(
        s: &ApiService,
        job: &Arc<ActiveJob>,
        spec: &laser_device::ConnectionSpec,
    ) -> Self {
        Self {
            active: s.active_jobs.clone(),
            pending: s.uncertain_jobs.clone(),
            alerts: s.manual_air_off_alerts.clone(),
            job: Some(job.clone()),
            spec: spec.clone(),
            armed: true,
            run: None,
        }
    }
    pub(crate) fn begin(
        &mut self,
        s: &ApiService,
        lines: &[String],
    ) -> Result<(), (u16, serde_json::Value)> {
        let job = self.job.as_ref().expect("停机守卫还没登记任务");
        let (m7, m8) = crate::send::gcode_air_commands(lines);
        let run = new_run(s.runtime_db.as_ref(), job, &self.spec, m7 || m8);
        let ok = run.as_ref().map_or(cfg!(test), |r| {
            r.db.lock().is_ok_and(|db| db.begin_stop(&r.row).is_ok())
        });
        if !ok {
            self.armed = false;
            self.active
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&job.workflow_id);
            return Err((
                500,
                failure(
                    "无法保存停机提醒，已拒绝启动，请检查数据库和磁盘空间",
                    Some(serde_json::json!({"error_code":"stop_persist_failed"})),
                ),
            ));
        }
        self.run = run;
        Ok(())
    }
}
impl StopGuard {
    pub(crate) fn action_dispatched(&self) -> bool {
        self.job
            .as_ref()
            .expect("停机守卫还没登记任务")
            .progress
            .action_dispatched
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// `$X` 或取消之后：补发 0x18，转待确认，保留这一行。先放开任务句柄，再写库。
    pub(crate) fn keep_uncertain(&mut self) {
        self.armed = false;
        let job = self.job.take().expect("停机守卫还没登记任务");
        if let Ok(laser_device::PostResetBannerOutcome::Eof) =
            send_emergency_stop_and_await_reset(job.transport.as_ref())
        {
            job.progress.connection_lost.store(true, SeqCst);
        }
        let entry = UncertainJob::for_run(
            &job,
            Some(self.spec.clone()),
            false,
            false,
            self.run.clone(),
        );
        let write = stage_handoff(&self.active, &self.pending, &self.alerts, entry);
        drop(job);
        write.sync_off_thread();
    }
}
impl Drop for StopGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let job = self.job.take().expect("停机守卫还没登记任务");
        if job.cancel.is_cancelled()
            || job
                .progress
                .action_dispatched
                .load(std::sync::atomic::Ordering::Acquire)
        {
            self.job = Some(job);
            self.keep_uncertain();
        } else {
            self.active
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&job.workflow_id);
            drop(job);
            if !std::thread::panicking()
                && let Some(run) = &self.run
            {
                run.complete();
            }
        }
    }
}
