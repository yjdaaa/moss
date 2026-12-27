use super::short_job::failed;
use super::*;
use std::sync::{Arc, atomic::Ordering};

type Transport = Arc<dyn laser_device::DeviceTransport>;

impl ApiService {
    pub(super) fn open_short_job(
        &self,
        job_spec: &ShortDeviceJob<'_>,
        spec: &laser_device::ConnectionSpec,
        target: &str,
        estop_epoch: u64,
        cancel: &laser_device::CancellationToken,
        job_id: &str,
        progress: &Arc<laser_device::JobProgress>,
        bench_state: crate::process_trace::BenchHeaderState,
    ) -> Result<(Transport, Option<Transport>, Arc<ActiveJob>), Vec<u8>> {
        let label = job_spec.label;
        let open_mutex = target_open_mutex(&self.target_open_locks, target);
        let _open_guard = open_mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.is_shutdown_requested() {
            return failed(
                503,
                "服务正在关闭，已拒绝建立新连接".into(),
                "host_shutting_down",
            );
        }
        if cancel.is_cancelled()
            || crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, target)
                != estop_epoch
        {
            cancel.cancel();
            return failed(
                409,
                format!("{label}在连接前已取消"),
                job_spec.cancelled_code,
            );
        }
        {
            let jobs = self
                .active_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(busy) = jobs
                .values()
                .find(|j| laser_device::targets_match_canonical(&j.target, target))
            {
                return failed(
                    409,
                    format!(
                        "设备 {target} 正在执行 {}，请等待完成或先取消",
                        busy.workflow_id
                    ),
                    "device_busy",
                );
            }
        }
        if let Err(rejection) = self.check_bench_target(target) {
            return Err(rejection.into_http_response());
        }
        release_uncertain_target_handle(&self.uncertain_jobs, target);
        if crate::jobs::short_io_contains(&self.short_io_targets, target) {
            return failed(
                409,
                format!("设备 {target} 正在执行连接探测或状态查询，请稍后重试"),
                "device_busy",
            );
        }
        let (transport, recyclable_raw): (
            std::sync::Arc<dyn laser_device::DeviceTransport>,
            Option<std::sync::Arc<dyn laser_device::DeviceTransport>>,
        ) = match self.open_or_checkout_device_transport(spec) {
            Ok((t, raw)) => (std::sync::Arc::from(t), raw),
            Err(e) if self.is_shutdown_requested() => {
                return failed(
                    503,
                    format!("服务正在关闭 ({target}): {e}"),
                    "host_shutting_down",
                );
            }
            Err(e) => {
                return failed(
                    400,
                    format!("设备连接失败 ({target}): {e}"),
                    "device_unreachable",
                );
            }
        };
        let job = std::sync::Arc::new(ActiveJob {
            workflow_id: job_id.to_owned(),
            mode: spec.mode(),
            target: target.to_owned(),
            cancel: cancel.clone(),
            progress: progress.clone(),
            transport: transport.clone(),
            started_at: std::time::Instant::now(),
            spec: Some(spec.clone()),
        });
        {
            let mut jobs = self
                .active_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(busy) = jobs
                .values()
                .find(|j| laser_device::targets_match_canonical(&j.target, target))
            {
                return failed(
                    409,
                    format!(
                        "设备 {target} 正在执行 {}，请等待完成或先取消",
                        busy.workflow_id
                    ),
                    "device_busy",
                );
            }
            if self.is_shutdown_requested() {
                return failed(
                    503,
                    "服务正在关闭，已中止新任务预检".into(),
                    "host_shutting_down",
                );
            }
            if let Err(rejection) = crate::access::verify_bench_transport_latched(
                bench_state,
                &self.bench_runs,
                &job,
                job_spec.id_prefix.trim_end_matches('-'),
                false,
            ) {
                return Err(rejection.into_http_response());
            }
            jobs.insert(job_id.to_owned(), job.clone());
        }
        Ok((transport, recyclable_raw, job))
    }

    pub(super) fn preflight_short_job(
        &self,
        job_spec: &ShortDeviceJob<'_>,
        spec: &laser_device::ConnectionSpec,
        target: &str,
        estop_epoch: u64,
        cancel: &laser_device::CancellationToken,
        transport: &Transport,
        permit: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(laser_device::DeviceConnection<Transport>, f64), Vec<u8>> {
        let label = job_spec.label;
        if cancel.is_cancelled()
            || crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, target)
                != estop_epoch
        {
            cancel.cancel();
            return failed(
                409,
                format!("{label}在预检前已取消，急停 0x18 已发送"),
                job_spec.cancelled_code,
            );
        }
        let mut device = laser_device::DeviceConnection::new(transport.clone());
        if let Err(e) = device
            .handshake_with_deadline_cancellable(std::time::Duration::from_secs(3), Some(cancel))
        {
            if cancel.is_cancelled() {
                return failed(
                    409,
                    format!("{label}在握手期间已取消，急停 0x18 已发送: {e}"),
                    job_spec.cancelled_code,
                );
            }
            return failed(
                400,
                format!("设备握手失败 ({target}): {e}"),
                "device_not_ready",
            );
        }
        if let Err(e) = device.load_features(std::time::Duration::from_secs(3)) {
            if cancel.is_cancelled() {
                return failed(
                    409,
                    format!("{label}在读取配置期间已取消，急停 0x18 已发送: {e}"),
                    job_spec.cancelled_code,
                );
            }
            return failed(
                400,
                format!("设备 $CD 配置读取异常 ({target}): {e}"),
                "device_not_ready",
            );
        }
        if cancel.is_cancelled()
            || crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, target)
                != estop_epoch
        {
            cancel.cancel();
            return failed(
                409,
                format!("{label}在就绪检查前收到急停/取消，急停 0x18 已发送"),
                job_spec.cancelled_code,
            );
        }
        let device_scale = match device
            .verify_job_ready_adaptive_cancellable(std::time::Duration::from_secs(3), Some(cancel))
        {
            Ok(scale) => scale,
            Err(e) => {
                if cancel.is_cancelled() {
                    return failed(
                        409,
                        format!("{label}在预检期间已取消，急停 0x18 已发送: {e}"),
                        job_spec.cancelled_code,
                    );
                }
                return failed(
                    400,
                    format!("{label}前检查未通过 ({target}): {e}"),
                    "device_preflight_failed",
                );
            }
        };
        if let Some(gcode) = job_spec.travel_check
            && let Err(error) = check_job_fits_machine(gcode, &device.travel_limits)
        {
            return failed(400, format!("{error}（{target}）"), "job_exceeds_travel");
        }
        match self.preflight_query_and_register_identity(&mut device, spec, cancel, estop_epoch) {
            crate::machine_registry::PreflightIdentityOutcome::Ok => {}
            crate::machine_registry::PreflightIdentityOutcome::Cancelled => {
                return failed(
                    409,
                    format!("{label}在读取机器身份期间已取消，急停 0x18 已发送"),
                    job_spec.cancelled_code,
                );
            }
            crate::machine_registry::PreflightIdentityOutcome::NotReady(msg) => {
                return failed(400, msg, "device_not_ready");
            }
        }
        if permit.is_some_and(|p| !p.load(Ordering::Acquire)) {
            return failed(
                403,
                format!("预检期间设备授权已撤销，未开始{label}"),
                "voice_session_revoked",
            );
        }
        if self.is_shutdown_requested() {
            return failed(
                503,
                "服务正在关闭，已拒绝下发操作".into(),
                "host_shutting_down",
            );
        }
        if cancel.is_cancelled()
            || crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, target)
                != estop_epoch
        {
            cancel.cancel();
            return failed(
                409,
                format!("{label}在预检通过后取消，急停 0x18 已发送"),
                job_spec.cancelled_code,
            );
        }
        Ok((device, device_scale))
    }
}
