//! 只收紧带 dryrun 标签的运动。授权和动作只存在本进程，作废后只允许查询、停止。
//! 不按目标串或 workflow_id 追认作业：只认建连后登记的那个 ActiveJob 实例。
use super::*;
use crate::access::BenchMotionRejection as Reject;
use crate::process_trace::{BenchHeaderState, BenchTraceSource};
use laser_device::ConnectionSpec;
use serde_json::{Value, json};
use std::{
    cell::Cell,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const LEASE: Duration = Duration::from_secs(3);
type Id = [u8; 16];
pub(crate) const DRYRUN: BenchHeaderState = BenchHeaderState::Valid(BenchTraceSource::Dryrun);

thread_local! {
    static REQUEST: Cell<(Option<Id>,bool)> = const { Cell::new((None,false)) };
}

pub(crate) struct RequestScope((Option<Id>, bool));
impl Drop for RequestScope {
    fn drop(&mut self) {
        REQUEST.set(self.0);
    }
}

pub(crate) fn enter(head: &str) -> RequestScope {
    let mut values = head.lines().skip(1).filter_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("x-moss-bench-run")
            .then(|| value.trim())
    });
    let mut id = [0u8; 16];
    let valid = values
        .next()
        .is_some_and(|v| hex::decode_to_slice(v, &mut id).is_ok())
        && values.next().is_none();
    RequestScope(REQUEST.replace((valid.then_some(id), false)))
}

pub(crate) fn motion_checked() -> bool {
    REQUEST.get().1
}

#[derive(serde::Serialize)]
struct Action {
    action: String,
    job_id: String,
    stopped: bool,
}

struct Run {
    id: Id,
    target: String,
    epoch: u64,
    epochs: TargetEstopEpochs,
    dry_run: Arc<laser_device::DryRunState>,
    transport_factory: TransportFactory,
    shutdown: Arc<AtomicBool>,
    deadline: Instant,
    reason: Option<&'static str>,
    actions: Vec<Action>,
    job: Weak<ActiveJob>,
    last_token: Option<laser_device::CancellationToken>,
    stop_started: Option<Instant>,
}

impl Run {
    fn revoke(&mut self, reason: &'static str) {
        let first = self.reason.is_none();
        // 计划取消收尾时出现故障，不能再凭 checkpoint 申请续雕。
        let failed_checkpoint = self.reason == Some("checkpoint")
            && matches!(
                reason,
                "dry_run_closed"
                    | "shutdown"
                    | "persist_failed"
                    | "result_unknown"
                    | "motion_failed"
            );
        if !first && !failed_checkpoint {
            return;
        }
        self.reason = Some(reason);
        if first {
            self.stop_started = Some(Instant::now());
            if let Some(job) = self.job.upgrade() {
                job.cancel.cancel();
            }
        }
        // 可能持有作业锁，只入非阻塞日志队列；原因均为内部静态码。
        laser_runtime::app_log::write_silent(
            laser_runtime::app_log::Level::Info,
            "laser-bench",
            &format!("空跑授权作废，原因 {reason}"),
        );
    }

    fn check(&mut self) -> Result<(), Reject> {
        if self.reason.is_none() {
            if self.shutdown.load(Ordering::Acquire) {
                self.revoke("shutdown");
            } else if crate::jobs::current_target_estop_epoch(&self.epochs, &self.target)
                != self.epoch
            {
                self.revoke("estop");
            } else if self.dry_run.active_policy_now().is_none() {
                self.revoke("dry_run_closed");
            } else if Instant::now() >= self.deadline {
                self.revoke("heartbeat_timeout");
            } else if let Some(job) = self.job.upgrade() {
                if job.transport.is_peer_closed()
                    || job.progress.connection_lost.load(Ordering::Acquire)
                {
                    self.revoke("result_unknown");
                } else if job.cancel.is_cancelled() {
                    self.revoke("cancelled");
                } else if job.transport.is_estop_latched() {
                    self.revoke("motion_failed");
                }
            }
        }
        match self.reason {
            None => Ok(()),
            Some("heartbeat_timeout") => Err(Reject::RunExpired),
            Some("dry_run_closed") if self.dry_run.active_policy_now().is_none() => {
                Err(Reject::DryRunRequired)
            }
            Some(_) => Err(Reject::RunRevoked),
        }
    }

    fn owns(&self, job: &Arc<ActiveJob>) -> bool {
        self.job.ptr_eq(&Arc::downgrade(job))
    }

    fn status(&self) -> Value {
        let active = self.job.upgrade();
        json!({
            "valid":self.reason.is_none(), "reason":self.reason, "actions":self.actions,
            "stopped":active.is_none() && self.actions.iter().all(|a| a.stopped),
            "active_job_id":active.as_ref().map(|j| &j.workflow_id),
            "last_status_report":active.as_ref().and_then(|j|j.progress.status_report()),
            "ready":active.is_some_and(|j| !j.progress.preflighting.load(Ordering::Acquire) && !j.cancel.is_cancelled())
        })
    }
}

#[derive(Default, Clone)]
pub(crate) struct BenchRuns(Arc<Mutex<Option<Run>>>);

impl BenchRuns {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Run>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn current(slot: &mut Option<Run>) -> Result<&mut Run, Reject> {
        let id = REQUEST.get().0.ok_or(Reject::RunRequired)?;
        slot.as_mut()
            .filter(|r| r.id == id)
            .ok_or(Reject::RunInvalid)
    }

    pub(crate) fn check(&self, target: Option<&str>) -> Result<(), Reject> {
        let mut guard = self.lock();
        let run = Self::current(&mut guard)?;
        run.check()?;
        REQUEST.set((Some(run.id), true));
        if target.is_some_and(|t| !laser_device::targets_match_canonical(t, &run.target)) {
            return Err(Reject::RunTarget);
        }
        Ok(())
    }

    /// 调用方在插入 active_jobs 前持有作业表锁；先核验、再绑定，首个字节也受保护。
    pub(crate) fn bind(
        &self,
        job: &Arc<ActiveJob>,
        action: &str,
        control: bool,
    ) -> Result<(), Reject> {
        let mut guard = self.lock();
        let run = Self::current(&mut guard)?;
        run.check()?;
        if !laser_device::targets_match_canonical(&job.target, &run.target) {
            return Err(Reject::RunTarget);
        }
        if control {
            if !run.owns(job) {
                return Err(Reject::RunTarget);
            }
        } else {
            if run.job.upgrade().is_some() {
                return Err(Reject::RunTarget);
            }
            run.job = Arc::downgrade(job);
            run.last_token = Some(job.cancel.clone());
        }
        run.actions.push(Action {
            action: action.to_owned(),
            job_id: job.workflow_id.clone(),
            stopped: false,
        });
        Ok(())
    }

    pub(crate) fn write_permit(&self) -> Option<laser_device::DryRunWritePermit> {
        let (id, motion) = REQUEST.get();
        let id = id.filter(|_| motion)?;
        let runs = self.clone();
        Some(Arc::new(move || {
            runs.lock()
                .as_mut()
                .is_some_and(|r| r.id == id && r.check().is_ok())
        }))
    }

    pub(crate) fn invalidate(&self, reason: &'static str) {
        if let Some(run) = self.lock().as_mut() {
            run.revoke(reason);
        }
    }

    pub(crate) fn failed_response(&self, data: &Value) {
        if let Ok(run) = Self::current(&mut self.lock()) {
            let reason = match data["detail"]["error_code"]
                .as_str()
                .or_else(|| data["detail"].as_str())
            {
                Some("workflow_persist_failed" | "calibration_persist_failed") => "persist_failed",
                Some("dry_run_required") => "dry_run_closed",
                Some("no_active_job") => "no_active_job",
                _ => "motion_failed",
            };
            run.revoke(reason);
        }
    }

    pub(crate) fn finish(&self, job: &Arc<ActiveJob>, status: &str, saved: bool) {
        let mut guard = self.lock();
        let Some(run) = guard.as_mut().filter(|r| r.owns(job)) else {
            return;
        };
        let _ = run.check();
        // 仅在本轮动作已下发、原 TCP 明确断开且仍独占活动作业槽时，向原设备补一次实时复位。
        // 不重发刀路、不借用新任务、不双开串口。即便收到复位横幅也保留待确认停机。
        if status != "completed"
            && job.transport.is_peer_closed()
            && let Some(spec @ ConnectionSpec::Tcp { .. }) = job.spec.as_ref()
        {
            run.revoke("result_unknown");
            job.progress.connection_lost.store(true, Ordering::Release);
            let factory = run.transport_factory.clone();
            drop(guard);
            let reset = factory(spec).and_then(|transport| {
                crate::jobs::send_emergency_stop_and_await_reset(transport.as_ref())
            });
            if !matches!(reset, Ok(laser_device::PostResetBannerOutcome::Banner)) {
                laser_runtime::app_log::warn(
                    "laser-api",
                    "空跑设备断线，重连急停未收到复位横幅，请到设备旁核实并按实体急停",
                );
            }
            return;
        }
        run.job = Weak::new();
        if !saved {
            run.revoke("persist_failed");
        }
        if status == "completed" && !job.cancel.is_cancelled() {
            for action in run
                .actions
                .iter_mut()
                .filter(|a| a.job_id == job.workflow_id)
            {
                action.stopped = true;
            }
        } else {
            run.revoke(if status == "cancelled" {
                "cancelled"
            } else {
                "motion_failed"
            });
        }
    }

    pub(crate) fn acknowledged(&self, job: &UncertainJob) {
        if let Some(run) = self.lock().as_mut().filter(|r| {
            r.last_token
                .as_ref()
                .is_some_and(|token| token.same_job(&job.cancel))
                && r.reason.is_some()
        }) {
            for action in run
                .actions
                .iter_mut()
                .filter(|a| a.job_id == job.workflow_id)
            {
                action.stopped = true;
            }
        }
    }

    /// 先置取消位，普通作业走现有 ! → ? → 0x18。点动/回零没有普通停止路径；
    /// 普通作业超过停稳预算还没退出也走锁存急停。绝不在注册表锁内做 I/O。
    fn watch(&self, id: Id, active: &ActiveJobs, uncertain: &UncertainJobs) {
        loop {
            let stop = {
                let jobs = active.lock().unwrap_or_else(|p| p.into_inner());
                let pending = uncertain.lock().map_or(true, |jobs| !jobs.is_empty());
                let mut guard = self.lock();
                let Some(run) = guard.as_mut().filter(|r| r.id == id) else {
                    return;
                };
                if pending {
                    run.revoke("stop_unconfirmed");
                }
                let _ = run.check();
                if let Some(job) = run
                    .job
                    .upgrade()
                    .filter(|j| jobs.get(&j.workflow_id).is_some_and(|j| run.owns(j)))
                {
                    if run.reason.is_none() {
                        None
                    } else if job.workflow_id.starts_with("safe-")
                        || run.reason == Some("estop")
                        || run
                            .stop_started
                            .is_some_and(|t| t.elapsed() >= Duration::from_millis(800))
                    {
                        Some(job)
                    } else {
                        None
                    }
                } else {
                    if run.reason.is_some() {
                        return;
                    }
                    None
                }
            };
            // JobWorker 在看到取消位后自己发 !，监护线程重复发可能晚于 0x18，把已复位的机器又置为 Hold。
            if let Some(job) = stop {
                if crate::jobs::send_emergency_stop_transport(job.transport.as_ref()).is_err() {
                    // 传输错误可能携带设备地址，不记录原文。
                    laser_runtime::app_log::error(
                        "laser-bench",
                        "空跑监护急停 0x18 发送失败，请到机器旁确认，必要时按实体急停",
                    );
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

fn reject(code: &str, message: &str) -> Vec<u8> {
    http_json(409, failure(message, Some(json!({"error_code":code}))))
}

impl ApiService {
    pub(crate) fn bench_run_route(
        &self,
        action: &str,
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        if crate::process_trace::current_bench_state() != DRYRUN
            || !matches!(
                ctx,
                laser_contracts::CallerContext::Loopback | laser_contracts::CallerContext::Desktop
            )
        {
            return http_json(403, failure("仅允许本机空跑测试管理本次授权", None));
        }
        if action == "start" {
            return self.start_bench_run(ctx);
        }
        let pending = self
            .uncertain_jobs
            .lock()
            .map_or(true, |jobs| !jobs.is_empty());
        let mut guard = self.bench_runs.lock();
        let run = match BenchRuns::current(&mut guard) {
            Ok(run) => run,
            Err(e) => return e.into_http_response(),
        };
        if pending {
            run.revoke("stop_unconfirmed");
        }
        let valid = run.check();
        match action {
            "status" => {}
            "end" => run.revoke("ended"),
            "heartbeat" => {
                if let Err(e) = valid {
                    return e.into_http_response();
                }
                run.deadline = Instant::now() + LEASE;
            }
            "checkpoint" => {
                if let Err(e) = valid {
                    return e.into_http_response();
                }
                if !run
                    .actions
                    .last()
                    .is_some_and(|a| a.action == "send" && !a.stopped)
                    || run.job.upgrade().is_none()
                {
                    return reject("bench_job_missing", "当前没有可取消的本轮发送");
                }
                run.revoke("checkpoint");
            }
            _ => return http_json(404, failure("未找到路径", None)),
        }
        http_json(200, success(run.status()))
    }

    fn start_bench_run(&self, ctx: &laser_contracts::CallerContext) -> Vec<u8> {
        if !self.is_dry_run_active() {
            return Reject::DryRunRequired.into_http_response();
        }
        if self.is_shutdown_requested() || self.device_work_in_progress() {
            return reject(
                "bench_run_busy",
                "服务退出中或有启动、运行、待确认停机的任务",
            );
        }
        let Some(spec) = self
            .connected_target_snapshot()
            .filter(|c| !c.deferred_handshake)
            .and_then(|c| c.spec)
        else {
            return reject("bench_not_ready", "请先连接设备并完成握手");
        };
        let target = spec.canonical_target_key();
        let Ok(epoch) = crate::jobs::launch_estop_epoch(
            &self.target_estop_epochs,
            &target,
            laser_contracts::request_scope::received_at(),
        ) else {
            return Reject::RunRevoked.into_http_response();
        };
        let mut args = laser_contracts::LaserSafeActionArgs {
            action: "status".to_owned(),
            connection_mode: Some(spec.mode().to_owned()),
            ..Default::default()
        };
        match &spec {
            ConnectionSpec::Tcp { host, port } => {
                args.host = Some(host.clone());
                args.telnet_port = Some(i32::from(*port));
            }
            ConnectionSpec::Serial { port, baud_rate } => {
                args.port = Some(port.clone());
                args.baudrate = i32::try_from(*baud_rate).ok();
            }
        }
        let status = self.handle_safe_action(&args, ctx);
        if !status.success
            || !status
                .detail
                .as_deref()
                .and_then(laser_device::parse_status_report)
                .is_some_and(|r| !r.is_non_idle_activity() && r.blocking_pins().is_empty())
        {
            return reject(
                "bench_not_idle",
                "未收到空闲状态，或机器有报警、急停、故障或安全门信号",
            );
        }
        let mut id = [0; 16];
        if getrandom::fill(&mut id).is_err() {
            return http_json(500, failure("生成空跑授权失败", None));
        }
        if self.device_work_in_progress()
            || !self
                .connected_target_snapshot()
                .is_some_and(|c| !c.deferred_handshake && c.spec.as_ref() == Some(&spec))
        {
            return reject("bench_run_busy", "设备占用或连接已变化");
        }
        // 与登记 active_jobs 同序，避免探测结束与签发之间插入用户作业。
        let active = self.active_jobs.lock().unwrap_or_else(|p| p.into_inner());
        let pending = self
            .uncertain_jobs
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let launching = self
            .launching_workflows
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if !active.is_empty() || !pending.is_empty() || !launching.active.is_empty() {
            return reject("bench_run_busy", "当前有设备任务，不能开始空跑");
        }
        let mut guard = self.bench_runs.lock();
        if REQUEST.get().0.is_some() && guard.is_none() {
            return Reject::RunInvalid.into_http_response();
        }
        if let Some(old) = guard.as_mut() {
            if old.check().is_ok() || old.job.upgrade().is_some() {
                return reject("bench_run_busy", "已有空跑授权");
            }
            // 只有操作者确认了本轮计划取消的作业，且期间没有急停，才可申请全新的续雕授权。
            if let Some(prev) = REQUEST.get().0
                && (prev != old.id
                    || old.target != target
                    || old.epoch != epoch
                    || old.reason != Some("checkpoint")
                    || !old.actions.iter().all(|a| a.stopped))
            {
                return Reject::RunRevoked.into_http_response();
            }
        }
        let mut run = Run {
            id,
            target,
            epoch,
            epochs: self.target_estop_epochs.clone(),
            dry_run: self.dry_run.clone(),
            transport_factory: self.transport_factory.clone(),
            shutdown: self.shutdown_requested.clone(),
            deadline: Instant::now() + LEASE,
            reason: None,
            actions: Vec::new(),
            job: Weak::new(),
            last_token: None,
            stop_started: None,
        };
        if let Err(e) = run.check() {
            return e.into_http_response();
        }
        let runs = self.bench_runs.clone();
        let active_jobs = self.active_jobs.clone();
        let uncertain = self.uncertain_jobs.clone();
        if std::thread::Builder::new()
            .name("laser-bench-lease".into())
            .spawn(move || runs.watch(id, &active_jobs, &uncertain))
            .is_err()
        {
            return http_json(503, failure("无法启动空跑停机监护", None));
        }
        *guard = Some(run);
        http_json(
            200,
            success(json!({"run_id":hex::encode(id),"lease_ms":LEASE.as_millis()})),
        )
    }
}

impl ApiService {
    pub(crate) fn check_bench_target(&self, target: &str) -> Result<(), Reject> {
        if crate::process_trace::current_bench_state() == DRYRUN {
            if !self.is_dry_run_active() {
                return Err(Reject::DryRunRequired);
            }
            self.bench_runs.check_target(target, &self.uncertain_jobs)?;
        }
        Ok(())
    }
}

impl BenchRuns {
    pub(crate) fn check_target(
        &self,
        target: &str,
        uncertain: &UncertainJobs,
    ) -> Result<(), Reject> {
        if uncertain.lock().map_or(true, |jobs| !jobs.is_empty()) {
            self.invalidate("stop_unconfirmed");
        }
        self.check(Some(target))
    }

    pub(crate) fn finish_safe_action(
        &self,
        job: &Arc<ActiveJob>,
        action: &str,
        mut result: laser_contracts::ToolCallResult,
        dispatched: bool,
    ) -> laser_contracts::ToolCallResult {
        if !dispatched {
            // laser-tools 在尝试写第一条动作指令之前置位。只撤回本次预登记，
            // 取消、掉线或有其他控制动作介入时保留原来的未确认结论。
            let mut guard = self.lock();
            if !result.success
                && let Some(run) = guard.as_mut()
                && run.owns(job)
                && run.check().is_ok()
                && run
                    .actions
                    .last()
                    .is_some_and(|a| a.job_id == job.workflow_id && a.action == action)
            {
                run.actions.pop();
                run.job = Weak::new();
                run.last_token = None;
                run.revoke("not_sent");
                result.result = format!("本次空跑动作没有发送。{}", result.result);
            }
            return result;
        }
        // 普通点动只等到入队 ACK。空跑须让原动作持续占有通道，直到同步和 Idle 都得到确认。
        if result.success && matches!(action, "absolute_move" | "relative_move") {
            let mut device = laser_device::DeviceConnection::new(job.transport.clone());
            device.state = laser_device::DeviceState::Ready;
            let idle = device
                .send_line_wait_ack_cancellable("G4 P0", Some(&job.cancel))
                .and_then(|()| {
                    device.wait_until_idle_or_cancel(Duration::from_secs(30), Some(&job.cancel))
                });
            if !matches!(idle, Ok(true)) {
                job.cancel.cancel();
                let _ = crate::jobs::send_emergency_stop_and_await_reset(job.transport.as_ref());
                result =
                    laser_contracts::ToolCallResult::err("空跑点动无法确认停稳，请到机器旁确认");
            }
        }
        self.finish(
            job,
            if result.success {
                "completed"
            } else {
                "failed"
            },
            true,
        );
        result
    }
}

pub(crate) fn machine_idle(transport: &dyn laser_device::DeviceTransport) -> bool {
    matches!(laser_device::query_realtime_status_once(transport,Duration::from_millis(700)),
        laser_device::RealtimePollOutcome::Report(r) if !r.is_non_idle_activity() && r.blocking_pins().is_empty())
}
