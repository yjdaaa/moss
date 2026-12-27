use super::*;

impl ApiService {
    pub(super) fn reserve_send_launch(
        &self,
        workflow_id: &str,
        target: &str,
        launch_id: Option<&str>,
    ) -> Result<
        (
            laser_device::CancellationToken,
            Option<LaunchReservationGuard>,
        ),
        (u16, serde_json::Value),
    > {
        let jobs = self
            .active_jobs
            .lock()
            .map_err(|_| (500, failure("活动任务注册表不可用", None)))?;
        if let Some(job) = jobs.get(workflow_id).or_else(|| {
            jobs.values()
                .find(|job| laser_device::targets_match_canonical(&job.target, target))
        }) {
            return Err((
                409,
                failure(
                    format!(
                        "设备 {target} 正在执行 workflow {}，请等待完成或先取消",
                        job.workflow_id
                    ),
                    Some(serde_json::json!({"error_code": "device_busy"})),
                ),
            ));
        }
        let canonical_target = laser_device::canonicalize_target_key(target);
        let mut reservations = self
            .launching_workflows
            .lock()
            .map_err(|_| (500, failure("发送预约表不可用", None)))?;
        let launch_token = if let Some(lid) = launch_id {
            if let Some(rec) = reservations.launches.get(lid) {
                if rec.phase == crate::jobs::LaunchPhase::Voided
                    || rec.void_requested
                    || rec.cancel.is_cancelled()
                {
                    return Err(crate::jobs::launch_voided_error());
                }
                Some(rec.cancel.clone())
            } else {
                None
            }
        } else {
            None
        };
        if let Some(existing) = reservations.active.get(workflow_id).cloned() {
            reservations
                .active_targets
                .insert(workflow_id.to_owned(), canonical_target);
            Ok((existing, None))
        } else {
            let token = launch_token.unwrap_or_default();
            reservations
                .active
                .insert(workflow_id.to_owned(), token.clone());
            reservations
                .active_targets
                .insert(workflow_id.to_owned(), canonical_target);
            drop(reservations);
            drop(jobs);
            Ok((
                token,
                Some(LaunchReservationGuard {
                    reservations: self.launching_workflows.clone(),
                    workflow_id: workflow_id.to_owned(),
                }),
            ))
        }
    }

    pub(super) fn open_and_register_send_job(
        &self,
        workflow_id: &str,
        plan: &SendLaunchPlan,
        initial_line_count: usize,
        cancel: &laser_device::CancellationToken,
        estop_epoch: u64,
    ) -> Result<
        (
            std::sync::Arc<dyn laser_device::DeviceTransport>,
            Option<std::sync::Arc<dyn laser_device::DeviceTransport>>,
            std::sync::Arc<laser_device::JobProgress>,
            std::sync::Arc<ActiveJob>,
            SendPreflightGuard,
        ),
        (u16, serde_json::Value),
    > {
        use std::sync::atomic::Ordering;
        // 按设备目标串行化“复查活动任务 -> 释放旧待确认停止句柄 -> 打开独占新句柄 -> 登记 ActiveJob”，
        // 杜绝同设备并发打开双句柄（串口 DTR 复位 / Telnet 顶号），统一锁序 target_open_mutex -> active_jobs -> uncertain_jobs。
        let open_mutex = target_open_mutex(&self.target_open_locks, &plan.target);
        let _open_guard = open_mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.is_shutdown_requested() {
            return Err((
                503,
                failure(
                    "服务正在关闭，已拒绝建立新的设备连接",
                    Some(serde_json::json!({"error_code": "host_shutting_down"})),
                ),
            ));
        }
        if cancel.is_cancelled()
            || crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, &plan.target)
                != estop_epoch
        {
            cancel.cancel();
            return Err((
                409,
                failure(
                    "预检前任务已被急停/取消，未下发刀路",
                    Some(serde_json::json!({"error_code": "workflow_cancelled"})),
                ),
            ));
        }
        {
            let jobs = self
                .active_jobs
                .lock()
                .map_err(|_| (500, failure("活动任务注册表不可用", None)))?;
            if let Some(busy) = jobs.get(workflow_id).or_else(|| {
                jobs.values()
                    .find(|j| laser_device::targets_match_canonical(&j.target, &plan.target))
            }) {
                return Err((
                    409,
                    failure(
                        format!(
                            "设备 {} 正在执行 workflow {}，请等待完成或先取消",
                            plan.target, busy.workflow_id
                        ),
                        Some(serde_json::json!({"error_code": "device_busy"})),
                    ),
                ));
            }
        }
        self.check_bench_target(&plan.target)
            .map_err(crate::access::BenchMotionRejection::into_http_error)?;
        release_uncertain_target_handle(&self.uncertain_jobs, &plan.target);
        if crate::jobs::short_io_contains(&self.short_io_targets, &plan.target) {
            return Err((
                409,
                failure(
                    format!(
                        "设备 {} 正在执行连接探测或状态查询，请稍后重试",
                        plan.target
                    ),
                    Some(serde_json::json!({"error_code": "device_busy"})),
                ),
            ));
        }
        let (opened, recyclable_raw) =
            self.open_or_checkout_device_transport(&plan.spec)
                .map_err(|e| {
                    let status = if self.is_shutdown_requested() {
                        503
                    } else {
                        400
                    };
                    let code = if self.is_shutdown_requested() {
                        "host_shutting_down"
                    } else {
                        "device_unreachable"
                    };
                    (
                        status,
                        failure(
                            format!("设备连接失败 ({}): {e}", plan.target),
                            Some(serde_json::json!({"error_code": code})),
                        ),
                    )
                })?;
        let transport: std::sync::Arc<dyn laser_device::DeviceTransport> =
            std::sync::Arc::from(opened);
        // 开连接后立刻登记 ActiveJob，覆盖握手 / $CD / $X / 二次哈希复核全预检窗口，使急停与退出可实时中止
        let progress = std::sync::Arc::new(laser_device::JobProgress::default());
        progress
            .total_lines
            .store(initial_line_count, Ordering::Relaxed);
        progress
            .lines_sent
            .store(plan.start_from_line, Ordering::Relaxed);
        progress
            .start_from_line
            .store(plan.start_from_line, Ordering::Relaxed);
        let job = std::sync::Arc::new(ActiveJob {
            workflow_id: workflow_id.to_owned(),
            mode: if plan.is_offline_sd {
                "sd_offline"
            } else {
                plan.mode
            },
            target: plan.target.clone(),
            cancel: cancel.clone(),
            progress: progress.clone(),
            transport: transport.clone(),
            started_at: std::time::Instant::now(),
            spec: Some(plan.spec.clone()),
        });
        {
            let mut jobs = self
                .active_jobs
                .lock()
                .map_err(|_| (500, failure("活动任务注册表不可用", None)))?;
            if self.is_shutdown_requested() {
                return Err((
                    503,
                    failure(
                        "服务正在关闭，已中止发码预检",
                        Some(serde_json::json!({"error_code": "host_shutting_down"})),
                    ),
                ));
            }
            if let Some(busy) = jobs.get(workflow_id).or_else(|| {
                jobs.values()
                    .find(|j| laser_device::targets_match_canonical(&j.target, &plan.target))
            }) {
                return Err((
                    409,
                    failure(
                        format!(
                            "设备 {} 正在执行 workflow {}，请等待完成或先取消",
                            plan.target, busy.workflow_id
                        ),
                        Some(serde_json::json!({"error_code": "device_busy"})),
                    ),
                ));
            }
            crate::access::verify_bench_transport_latched(
                crate::process_trace::current_bench_state(),
                &self.bench_runs,
                &job,
                if plan.start_from_line > 0 {
                    "resume"
                } else {
                    "send"
                },
                false,
            )
            .map_err(crate::access::BenchMotionRejection::into_http_error)?;
            jobs.insert(workflow_id.to_owned(), job.clone());
        }
        drop(_open_guard);
        let preflight_guard = SendPreflightGuard {
            active_jobs: self.active_jobs.clone(),
            uncertain_jobs: self.uncertain_jobs.clone(),
            job: job.clone(),
            spec: plan.spec.clone(),
            armed: true,
        };
        if cancel.is_cancelled()
            || crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, &plan.target)
                != estop_epoch
        {
            cancel.cancel();
            return Err((
                409,
                failure(
                    "登记连接后检测到并发急停/取消，已发送急停 0x18 并中止下发",
                    Some(serde_json::json!({"error_code": "workflow_cancelled"})),
                ),
            ));
        }
        Ok((transport, recyclable_raw, progress, job, preflight_guard))
    }

    pub(super) fn clear_uncertain_for_launch(
        &self,
        target: &str,
        cancel: &laser_device::CancellationToken,
    ) -> Result<Vec<std::sync::Arc<UncertainJob>>, (u16, serde_json::Value)> {
        let jobs = self
            .active_jobs
            .lock()
            .map_err(|_| (500, failure("活动任务注册表不可用", None)))?;
        if cancel.is_cancelled() {
            return Err((
                409,
                failure(
                    "预检期间任务已被取消，未下发刀路",
                    Some(serde_json::json!({"error_code": "workflow_cancelled"})),
                ),
            ));
        }
        drop(jobs);
        let mut uncertain = self
            .uncertain_jobs
            .lock()
            .map_err(|_| (500, failure("待确认停止任务表不可用", None)))?;
        let mut dropped = Vec::new();
        uncertain.retain(|_, old| {
            if laser_device::targets_match_canonical(&old.target, target) {
                dropped.push(old.clone());
                false
            } else {
                true
            }
        });
        Ok(dropped)
    }
}
