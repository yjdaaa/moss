use super::*;

mod approval_summary;
mod launch;
mod outcome;
mod preflight;
mod reservation;
mod worker;

use approval_summary::send_approval_summary;
use outcome::{build_terminal_send_outcome, finish_active_send_job};
pub(crate) use preflight::*;
pub(crate) use worker::*;

/// 发送启动器：门禁通过后由 workflow 处理函数回调，负责真实连接、握手并启动后台作业。
/// 返回 `send_result` JSON；失败返回 (HTTP 状态码, 失败响应体)。
pub(crate) type SendLauncher<'a> =
    &'a dyn Fn(
        &str,
        std::path::PathBuf,
        &str,
        &serde_json::Map<String, serde_json::Value>,
    ) -> Result<serde_json::Value, (u16, serde_json::Value)>;

type SharedDeviceConnection =
    laser_device::DeviceConnection<std::sync::Arc<dyn laser_device::DeviceTransport>>;

struct VerifiedGcode {
    text: String,
    bytes: Vec<u8>,
    sha256: String,
    lines: Vec<String>,
}

struct SendLaunchPlan {
    spec: laser_device::ConnectionSpec,
    mode: &'static str,
    target: String,
    is_offline_sd: bool,
    sd_http_port: u16,
    start_from_line: usize,
}

struct SendPreflightGuard {
    active_jobs: ActiveJobs,
    uncertain_jobs: UncertainJobs,
    job: std::sync::Arc<ActiveJob>,
    spec: laser_device::ConnectionSpec,
    armed: bool,
}

impl Drop for SendPreflightGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if self.job.cancel.is_cancelled() {
            if let Ok(laser_device::PostResetBannerOutcome::Eof) =
                crate::jobs::send_emergency_stop_and_await_reset(self.job.transport.as_ref())
            {
                self.job
                    .progress
                    .connection_lost
                    .store(true, std::sync::atomic::Ordering::Release);
            }
            let uncertain_entry = UncertainJob::from_active(&self.job, Some(self.spec.clone()));
            let mut jobs = self
                .active_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut uncertain = self
                .uncertain_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            jobs.remove(&self.job.workflow_id);
            uncertain.retain(|_, old| {
                !laser_device::targets_match_canonical(&old.target, &uncertain_entry.target)
            });
            uncertain.insert(self.job.workflow_id.clone(), uncertain_entry);
        } else {
            let mut jobs = self
                .active_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            jobs.remove(&self.job.workflow_id);
        }
    }
}

/// 出光前已存好的“开始刻”记录：`before` 供线程没启动时还原，`payload` 即返回给调用方的记录。
pub(crate) struct SavedSendingRecord {
    before: laser_runtime::StoredRecord,
    payload: serde_json::Value,
}

struct SendPreflightOutcome {
    verified: VerifiedGcode,
    scale_factor: f64,
    origin_mpos: Option<(f64, f64, f64)>,
    current_mpos: Option<(f64, f64, f64)>,
    warnings: Vec<String>,
    has_air_commands: bool,
    air_assist_notice: Option<String>,
}

struct SendWorkerParams {
    kind: laser_runtime::RecordKind,
    workflow_id: String,
    launch_id: Option<String>,
    mode: &'static str,
    target: String,
    spec: laser_device::ConnectionSpec,
    is_offline_sd: bool,
    sd_http_port: u16,
    sd_upload_bytes: Vec<u8>,
    sd_upload_sha: String,
    lines: Vec<String>,
    scale_factor: f64,
    start_from_line: usize,
    origin_mpos: Option<(f64, f64, f64)>,
    current_mpos: Option<(f64, f64, f64)>,
    warnings: Vec<String>,
    air_assist_notice: Option<String>,
    raw_estimate: Option<f64>,
    runtime_path: Option<std::path::PathBuf>,
    object: serde_json::Map<String, serde_json::Value>,
    cancel: laser_device::CancellationToken,
    progress: std::sync::Arc<laser_device::JobProgress>,
    job: std::sync::Arc<ActiveJob>,
    voice_permit: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    on_terminal: Option<JobTerminalHook>,
    store: Option<std::sync::Arc<dyn laser_runtime::RuntimeStore + Send + Sync>>,
    /// 完整过程记录（n105，默认关）：加工开始、每 1% 进度与结束结果写进时间线
    process_trace: Option<laser_runtime::ProcessTrace>,
    /// LB4 过程记录来源标签与空跑模式标记（在启动发送时锁存，跨后台线程保持一致）
    trace_bench_source: Option<crate::process_trace::BenchTraceSource>,
    trace_dry_run: bool,
    bench_runs: crate::bench_run::BenchRuns,
    /// r112：记录该次发送是否处于空跑模式（锁存传输层策略，禁止空跑断点在关闭空跑后转真出光续雕）
    dry_run: bool,
    workflows:
        std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>>>,
    calibrations:
        std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>>>,
    active_jobs: ActiveJobs,
    uncertain_jobs: UncertainJobs,
    launching_workflows: LaunchReservations,
    launch_cv: std::sync::Arc<std::sync::Condvar>,
    manual_air_off_alerts: ManualAirOffAlerts,
    target_estop_epochs: TargetEstopEpochs,
    estop_epoch: u64,
    shutdown_requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
    event_sink: SharedLaserEventSink,
    recyclable_raw_transport: Option<std::sync::Arc<dyn laser_device::DeviceTransport>>,
    persistent_session: crate::service::PersistentSessionSlot,
    laser_connected: std::sync::Arc<std::sync::atomic::AtomicBool>,
    laser_connected_target:
        std::sync::Arc<std::sync::RwLock<Option<crate::service::ConnectedTargetState>>>,
    short_io_targets: ShortIoTargets,
    target_open_locks: TargetOpenLocks,
    guardian_wake: std::sync::Arc<crate::guardian::GuardianWake>,
    twin_event_wake: std::sync::Arc<crate::guardian::GuardianWake>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finished_dry_run_params(
        runtime: &std::path::Path,
        transport: std::sync::Arc<dyn laser_device::DeviceTransport>,
    ) -> SendWorkerParams {
        let cancel = laser_device::CancellationToken::default();
        let progress = std::sync::Arc::new(laser_device::JobProgress::default());
        progress
            .lines_completed
            .store(10, std::sync::atomic::Ordering::Release);
        let job = std::sync::Arc::new(ActiveJob {
            workflow_id: "wf-dry-cal".into(),
            mode: "network",
            target: "10.0.2.10:23".into(),
            progress: progress.clone(),
            cancel: cancel.clone(),
            transport,
            started_at: std::time::Instant::now() - std::time::Duration::from_secs(25),
            spec: None,
        });
        SendWorkerParams {
            kind: laser_runtime::RecordKind::Workflow,
            workflow_id: "wf-dry-cal".into(),
            launch_id: None,
            mode: "network",
            target: "10.0.2.10:23".into(),
            spec: laser_device::ConnectionSpec::Tcp {
                host: "10.0.2.10".into(),
                port: 23,
            },
            is_offline_sd: false,
            sd_http_port: 80,
            sd_upload_bytes: Vec::new(),
            sd_upload_sha: String::new(),
            lines: vec!["G0 X0 Y0".into(); 10],
            scale_factor: 1.0,
            start_from_line: 0,
            origin_mpos: None,
            current_mpos: None,
            warnings: Vec::new(),
            air_assist_notice: None,
            // 实际 25 秒、预估 10 秒：比值 2.5 落在 RATIO_SANITY (0.2..=5.0) 之内，若不排除空跑必被收录
            raw_estimate: Some(10.0),
            runtime_path: Some(runtime.to_path_buf()),
            object: serde_json::Map::new(),
            cancel,
            progress,
            job,
            voice_permit: None,
            on_terminal: None,
            store: None,
            process_trace: None,
            trace_bench_source: None,
            bench_runs: Default::default(),
            trace_dry_run: true,
            dry_run: true,
            workflows: Default::default(),
            calibrations: Default::default(),
            active_jobs: Default::default(),
            uncertain_jobs: Default::default(),
            launching_workflows: Default::default(),
            launch_cv: Default::default(),
            manual_air_off_alerts: Default::default(),
            target_estop_epochs: Default::default(),
            estop_epoch: 0,
            shutdown_requested: Default::default(),
            event_sink: Default::default(),
            recyclable_raw_transport: None,
            persistent_session: Default::default(),
            laser_connected: Default::default(),
            laser_connected_target: Default::default(),
            short_io_targets: Default::default(),
            target_open_locks: Default::default(),
            guardian_wake: std::sync::Arc::new(crate::guardian::GuardianWake::new()),
            twin_event_wake: std::sync::Arc::new(crate::guardian::GuardianWake::new()),
        }
    }

    /// 急停重开串口前只等任务句柄放开，所以底层连接不能比它晚放。
    #[test]
    fn raw_link_is_let_go_before_the_job_handle_when_a_job_does_not_finish() {
        struct Handle {
            raw: std::sync::Weak<dyn laser_device::DeviceTransport>,
            raw_still_held: std::sync::Arc<std::sync::Mutex<Option<bool>>>,
        }
        impl laser_device::DeviceTransport for Handle {
            fn write_line(&self, _line: &str) -> Result<(), String> {
                Ok(())
            }
            fn write_realtime(
                &self,
                _command: laser_device::RealtimeCommand,
            ) -> Result<(), String> {
                Ok(())
            }
            fn read_line(&self) -> Result<Option<String>, String> {
                Ok(None)
            }
        }
        impl Drop for Handle {
            fn drop(&mut self) {
                *self.raw_still_held.lock().unwrap() = Some(self.raw.strong_count() > 0);
            }
        }
        let raw: std::sync::Arc<dyn laser_device::DeviceTransport> =
            std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new()));
        let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
        let handle = std::sync::Arc::new(Handle {
            raw: std::sync::Arc::downgrade(&raw),
            raw_still_held: seen.clone(),
        });
        let mut params = finished_dry_run_params(std::path::Path::new(""), handle);
        params.recyclable_raw_transport = Some(raw);
        params
            .progress
            .connection_lost
            .store(true, std::sync::atomic::Ordering::Release);
        finish_active_send_job(params, "failed", false, false, false);
        assert_eq!(*seen.lock().unwrap(), Some(false));
    }

    #[test]
    fn completed_dry_run_job_never_records_time_calibration_sample() {
        let temp = tempfile::tempdir().unwrap();
        let runtime = temp.path().join("runtime");
        std::fs::create_dir_all(&runtime).unwrap();

        let fake: std::sync::Arc<dyn laser_device::DeviceTransport> =
            std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new()));
        let dry_state = std::sync::Arc::new(laser_device::DryRunState::new(1000));
        dry_state.enable(Some(1000)).unwrap();
        let dry_transport: std::sync::Arc<dyn laser_device::DeviceTransport> =
            std::sync::Arc::new(laser_device::DryRunTransport::wrap(fake, dry_state));
        let params = finished_dry_run_params(&runtime, dry_transport);

        let (status, send_result, _, _) =
            build_terminal_send_outcome(&params, "network", Ok(10), 10);
        assert_eq!(status, "completed");
        assert_eq!(send_result["dry_run"], true);
        assert_eq!(
            send_result["time_calibration"],
            serde_json::json!({"recorded": false, "reason": "dry_run"}),
            "空跑任务完工不得写入工时校准样本: {send_result}"
        );
        let settings = read_runtime_settings(Some(&runtime));
        assert!(
            !settings.contains_key(crate::time_calibration::SETTINGS_KEY),
            "空跑任务不得污染 settings.json 工时校准表: {settings:?}"
        );
    }
}
