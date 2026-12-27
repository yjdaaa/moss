use super::*;

#[derive(Default)]
pub(crate) struct LaunchReservationState {
    pub(crate) active: HashMap<String, laser_device::CancellationToken>,
    pub(crate) active_targets: HashMap<String, String>,
    pub(super) cancel_epochs: HashMap<String, u64>,
    /// 与启动预约同锁维护的启动编号表（r147）：复用同一取消令牌，消除平行状态机。
    pub(crate) launches: HashMap<String, LaunchRecord>,
    pub(crate) approval_to_launch: HashMap<String, String>,
    pub(crate) active_launch_by_record: HashMap<String, String>,
    /// 结论保留整个代次，只回收较大的发送详情。
    detailed: std::collections::VecDeque<String>,
}

pub(crate) type LaunchReservations = std::sync::Arc<std::sync::Mutex<LaunchReservationState>>;

pub(crate) enum ReserveLaunchError {
    Busy,
    Cancelled,
    Voided,
}

pub(crate) struct LaunchReservationGuard {
    pub(crate) reservations: LaunchReservations,
    pub(crate) workflow_id: String,
}

impl Drop for LaunchReservationGuard {
    fn drop(&mut self) {
        if let Ok(mut state) = self.reservations.lock() {
            state.active.remove(&self.workflow_id);
            state.active_targets.remove(&self.workflow_id);
        }
    }
}

pub(crate) fn bind_launch_target(
    reservations: &LaunchReservations,
    workflow_id: &str,
    target: &str,
) {
    let key = laser_device::canonicalize_target_key(target);
    if let Ok(mut state) = reservations.lock()
        && state.active.contains_key(workflow_id)
    {
        state.active_targets.insert(workflow_id.to_owned(), key);
    }
}

pub(crate) fn cancel_launching_workflows_for_target(
    reservations: &LaunchReservations,
    target: &str,
) {
    let key = laser_device::canonicalize_target_key(target);
    let mut state = reservations
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let matching_ids: Vec<String> = state
        .active_targets
        .iter()
        .filter(|(_, tgt)| laser_device::targets_match_canonical(tgt, &key))
        .map(|(wf_id, _)| wf_id.clone())
        .collect();
    for wf_id in matching_ids {
        let next = state
            .cancel_epochs
            .get(&wf_id)
            .copied()
            .unwrap_or(0)
            .wrapping_add(1);
        state.cancel_epochs.insert(wf_id.clone(), next);
        if let Some(token) = state.active.get(&wf_id) {
            token.cancel();
        }
    }
}

pub(crate) fn current_cancel_epoch(reservations: &LaunchReservations, workflow_id: &str) -> u64 {
    reservations
        .lock()
        .ok()
        .and_then(|s| s.cancel_epochs.get(workflow_id).copied())
        .unwrap_or(0)
}

pub(crate) fn reserve_workflow_launch(
    jobs: &ActiveJobs,
    reservations: &LaunchReservations,
    workflow_id: &str,
    expected_cancel_epoch: Option<u64>,
) -> Result<LaunchReservationGuard, ReserveLaunchError> {
    reserve_workflow_launch_with_launch_id(
        jobs,
        reservations,
        workflow_id,
        expected_cancel_epoch,
        None,
    )
}

pub(crate) fn reserve_workflow_launch_with_launch_id(
    jobs: &ActiveJobs,
    reservations: &LaunchReservations,
    workflow_id: &str,
    expected_cancel_epoch: Option<u64>,
    launch_id: Option<&str>,
) -> Result<LaunchReservationGuard, ReserveLaunchError> {
    let jobs_guard = jobs.lock().map_err(|_| ReserveLaunchError::Busy)?;
    if jobs_guard.contains_key(workflow_id) {
        return Err(ReserveLaunchError::Busy);
    }
    let mut state = reservations.lock().map_err(|_| ReserveLaunchError::Busy)?;
    let token = if let Some(lid) = launch_id {
        if let Some(rec) = state.launches.get(lid) {
            if rec.phase == LaunchPhase::Voided || rec.void_requested || rec.cancel.is_cancelled() {
                return Err(ReserveLaunchError::Voided);
            }
            rec.cancel.clone()
        } else {
            laser_device::CancellationToken::default()
        }
    } else {
        laser_device::CancellationToken::default()
    };
    if let Some(expected) = expected_cancel_epoch {
        let actual = state.cancel_epochs.get(workflow_id).copied().unwrap_or(0);
        if actual != expected {
            return Err(ReserveLaunchError::Cancelled);
        }
    }
    if state.active.contains_key(workflow_id) {
        return Err(ReserveLaunchError::Busy);
    }
    state.active.insert(workflow_id.to_owned(), token);
    drop(state);
    drop(jobs_guard);
    Ok(LaunchReservationGuard {
        reservations: reservations.clone(),
        workflow_id: workflow_id.to_owned(),
    })
}

/// 发出带 `launch_id` 的请求入口 RAII 守卫：在任一失败/早退路径自动把仍处于 `Materializing`/`Connecting`
/// 的启动登记收口为 `Voided`（若期间收到作废）或 `Rejected` 并唤醒等待中的 `void` 调用方。
pub(crate) struct LaunchRequestGuard {
    reservations: LaunchReservations,
    launch_cv: std::sync::Arc<std::sync::Condvar>,
    launch_id: String,
    cancel: laser_device::CancellationToken,
    armed: bool,
}

impl LaunchRequestGuard {
    pub(crate) fn launch_id(&self) -> &str {
        &self.launch_id
    }

    pub(crate) fn cancel_token(&self) -> &laser_device::CancellationToken {
        &self.cancel
    }

    pub(crate) fn transition_to_connecting(&self) -> Result<(), (u16, serde_json::Value)> {
        let mut state = self
            .reservations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(rec) = state.launches.get_mut(&self.launch_id) else {
            return Err(launch_voided_error());
        };
        if rec.phase == LaunchPhase::Voided || rec.void_requested || rec.cancel.is_cancelled() {
            rec.phase = LaunchPhase::Voided;
            self.launch_cv.notify_all();
            return Err(launch_voided_error());
        }
        if rec.phase == LaunchPhase::Materializing {
            rec.phase = LaunchPhase::Connecting;
            self.launch_cv.notify_all();
        }
        Ok(())
    }

    fn settle_error(&mut self, error: String, error_code: Option<String>) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let mut state = self
            .reservations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(rec) = state.launches.get_mut(&self.launch_id)
            && matches!(
                rec.phase,
                LaunchPhase::Materializing | LaunchPhase::Connecting
            )
        {
            if rec.void_requested || rec.phase == LaunchPhase::Voided {
                rec.phase = LaunchPhase::Voided;
                rec.error = Some(LAUNCH_VOIDED_MSG.into());
                rec.error_code = Some(LAUNCH_VOIDED_CODE.into());
            } else {
                rec.phase = LaunchPhase::Rejected;
                rec.error = Some(error);
                rec.error_code = error_code;
            }
            self.launch_cv.notify_all();
        }
    }

    pub(crate) fn finish_from_http_response(&mut self, response: &[u8]) {
        if !self.armed {
            return;
        }
        let Some(sep) = response.windows(4).position(|w| w == b"\r\n\r\n") else {
            self.settle_error("后端响应异常".into(), None);
            return;
        };
        let head = String::from_utf8_lossy(&response[..sep]);
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(500);
        if status < 400 {
            self.armed = false;
            return;
        }
        let body: serde_json::Value =
            serde_json::from_slice(&response[sep + 4..]).unwrap_or_default();
        let error = body
            .get("result")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("启动请求被拒绝")
            .to_owned();
        let error_code = body
            .pointer("/detail/error_code")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        self.settle_error(error, error_code);
    }

    pub(crate) fn finish_from_result(
        &mut self,
        result: &Result<serde_json::Value, (u16, serde_json::Value)>,
    ) {
        if !self.armed {
            return;
        }
        match result {
            Ok(_) => {
                self.armed = false;
            }
            Err((status, body)) => {
                if *status == 202 {
                    self.armed = false;
                    return;
                }
                let error = body
                    .get("result")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("启动请求被拒绝")
                    .to_owned();
                let error_code = body
                    .pointer("/detail/error_code")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                self.settle_error(error, error_code);
            }
        }
    }
}

impl Drop for LaunchRequestGuard {
    fn drop(&mut self) {
        if self.armed {
            self.settle_error("启动请求未完成".into(), None);
        }
    }
}

/// 桌面批准执行关联启动编号时的守卫：与并发 `void` 在同一互斥锁下严格互斥。
pub(crate) struct ApprovalLaunchGuard {
    reservations: LaunchReservations,
    launch_cv: std::sync::Arc<std::sync::Condvar>,
    launch_id: String,
    approval_id: String,
    armed: bool,
}

impl ApprovalLaunchGuard {
    pub(crate) fn launch_id(&self) -> &str {
        &self.launch_id
    }

    /// 批准前的校验失败（急停、空跑变化、摘要不符，审批仍保持 pending）：
    /// 若期间没有作废则退回 `WaitingApproval`；若期间已收到作废请求则立即转 `Voided` 并返回待拒绝的 `approval_id`。
    pub(crate) fn revert_to_pending_if_not_voided(&mut self) -> Option<String> {
        if !self.armed {
            return None;
        }
        self.armed = false;
        let mut state = self
            .reservations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut reject_approval = None;
        if let Some(rec) = state.launches.get_mut(&self.launch_id)
            && rec.phase == LaunchPhase::Connecting
        {
            if rec.void_requested {
                rec.phase = LaunchPhase::Voided;
                rec.error = Some(LAUNCH_VOIDED_MSG.into());
                rec.error_code = Some(LAUNCH_VOIDED_CODE.into());
                reject_approval = Some(self.approval_id.clone());
            } else {
                rec.phase = LaunchPhase::WaitingApproval;
            }
            self.launch_cv.notify_all();
        }
        reject_approval
    }

    pub(crate) fn finish_after_execute(&mut self, status: u16, body: &serde_json::Value) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let mut state = self
            .reservations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(rec) = state.launches.get_mut(&self.launch_id)
            && rec.phase == LaunchPhase::Connecting
        {
            if rec.void_requested {
                rec.phase = LaunchPhase::Voided;
                rec.error = Some(LAUNCH_VOIDED_MSG.into());
                rec.error_code = Some(LAUNCH_VOIDED_CODE.into());
            } else if status >= 400
                || body.get("success").and_then(serde_json::Value::as_bool) != Some(true)
            {
                rec.phase = LaunchPhase::Rejected;
                rec.error = Some(
                    body.get("result")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("审批执行失败")
                        .to_owned(),
                );
                rec.error_code = body
                    .pointer("/detail/error_code")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
            }
            self.launch_cv.notify_all();
        }
    }
}

impl Drop for ApprovalLaunchGuard {
    fn drop(&mut self) {
        if self.armed {
            self.finish_after_execute(500, &serde_json::Value::Null);
        }
    }
}

pub(crate) fn finish_launch_for_record(
    reservations: &LaunchReservations,
    launch_cv: &std::sync::Condvar,
    record_id: &str,
    terminal_status: &str,
    send_result: &serde_json::Value,
) {
    let mut state = reservations
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(launch_id) = state.active_launch_by_record.remove(record_id) else {
        return;
    };
    if let Some(rec) = state.launches.get_mut(&launch_id) {
        rec.phase = LaunchPhase::Finished;
        rec.terminal_status = Some(terminal_status.to_owned());
        rec.terminal_send_result = Some(send_result.clone());
        rec.job = Default::default();
        state.detailed.push_back(launch_id);
        if state.detailed.len() > 512
            && let Some(old) = state.detailed.pop_front()
            && let Some(rec) = state.launches.get_mut(&old)
        {
            rec.terminal_send_result = None;
            rec.error_code = Some(LAUNCH_TERMINAL_UNAVAILABLE_CODE.into());
            rec.error = Some("本次发送详情已不可用，请核实现场".into());
        }
        launch_cv.notify_all();
    }
}

impl ApiService {
    /// 收到带 `launch_id` 的启动请求时立即登记（先于落盘等待、审批与建连）。
    pub(crate) fn begin_launch(
        &self,
        raw_launch_id: &str,
        record_id: Option<String>,
        initial_phase: LaunchPhase,
    ) -> Result<LaunchRequestGuard, (u16, serde_json::Value)> {
        let launch_id = raw_launch_id.trim().to_owned();
        if parse_launch_id(&launch_id)? != self.launch_generation {
            return Err((
                409,
                failure(
                    "MOSS 重启过，原请求结果无法确认，请到机器旁核实后重新确认",
                    Some(serde_json::json!({"error_code": LAUNCH_BEFORE_RESTART_CODE})),
                ),
            ));
        }
        let mut state = self
            .launching_workflows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if let Some(existing) = state.launches.get(&launch_id) {
            return Err(match existing.phase {
                LaunchPhase::Voided => launch_voided_error(),
                LaunchPhase::Materializing
                | LaunchPhase::WaitingApproval
                | LaunchPhase::Connecting
                | LaunchPhase::Started => (
                    409,
                    failure(
                        "同一启动编号正在处理中，禁止重复启动",
                        Some(serde_json::json!({"error_code": "launch_in_progress"})),
                    ),
                ),
                LaunchPhase::Rejected | LaunchPhase::Finished => (
                    409,
                    failure(
                        "该启动编号已结束，请重新确认发起新请求",
                        Some(serde_json::json!({"error_code": "launch_already_settled"})),
                    ),
                ),
            });
        }

        let cancel = laser_device::CancellationToken::default();
        state.launches.insert(
            launch_id.clone(),
            LaunchRecord {
                launch_id: launch_id.clone(),
                job: Default::default(),
                record_id,
                phase: initial_phase,
                approval_id: None,
                target: None,
                cancel: cancel.clone(),
                void_requested: false,
                error: None,
                error_code: None,
                terminal_status: None,
                terminal_send_result: None,
            },
        );
        drop(state);
        Ok(LaunchRequestGuard {
            reservations: self.launching_workflows.clone(),
            launch_cv: self.launch_cv.clone(),
            launch_id,
            cancel,
            armed: true,
        })
    }

    /// 严格模式创建审批后，把启动编号绑定到该审批；若期间已被并发作废则立即拒绝审批并返回 `launch_voided`。
    pub(crate) fn mark_launch_waiting_approval(
        &self,
        launch_id: &str,
        approval_id: &str,
    ) -> Result<(), (u16, serde_json::Value)> {
        let mut voided = false;
        {
            let mut state = self
                .launching_workflows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(rec) = state.launches.get_mut(launch_id) {
                if rec.phase == LaunchPhase::Voided
                    || rec.void_requested
                    || rec.cancel.is_cancelled()
                {
                    rec.phase = LaunchPhase::Voided;
                    voided = true;
                } else {
                    rec.phase = LaunchPhase::WaitingApproval;
                    rec.approval_id = Some(approval_id.to_owned());
                    state
                        .approval_to_launch
                        .insert(approval_id.to_owned(), launch_id.to_owned());
                }
                self.launch_cv.notify_all();
            }
        }
        if voided {
            if let Some(service) = self.approvals.as_deref() {
                let _ = service.reject(approval_id, Some("发起方已作废本次启动请求"));
            }
            return Err(launch_voided_error());
        }
        Ok(())
    }

    /// 桌面端点击批准前，在启动互斥锁下原子检查关联的 `launch_id`：
    /// - 已作废：拒绝批准（409 `launch_voided`）；
    /// - 已在 `Connecting`/`Materializing`（另一路批准正在执行）：直接返回 409 `launch_in_progress`，绝不并发放行；
    /// - 已 `Started`/`Finished`：直接返回 409 `approval_consumed`；
    /// - 没关联编号、登记已丢失或已 `Rejected`：返回 `None`，由调用方按审批里存的编号决定能不能执行；
    /// - 仍在 `WaitingApproval`：原子切到 `Connecting` 并返回守卫，阻止并发 `void` 与并发双批准。
    pub(crate) fn begin_approval_launch(
        &self,
        approval_id: &str,
    ) -> Result<Option<ApprovalLaunchGuard>, (u16, serde_json::Value)> {
        let mut state = self
            .launching_workflows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(launch_id) = state.approval_to_launch.get(approval_id).cloned() else {
            return Ok(None);
        };
        let Some(rec) = state.launches.get_mut(&launch_id) else {
            return Ok(None);
        };
        if rec.phase == LaunchPhase::Voided || rec.void_requested || rec.cancel.is_cancelled() {
            return Err(launch_voided_error());
        }
        match rec.phase {
            LaunchPhase::WaitingApproval => {
                rec.phase = LaunchPhase::Connecting;
                self.launch_cv.notify_all();
                Ok(Some(ApprovalLaunchGuard {
                    reservations: self.launching_workflows.clone(),
                    launch_cv: self.launch_cv.clone(),
                    launch_id,
                    approval_id: approval_id.to_owned(),
                    armed: true,
                }))
            }
            LaunchPhase::Connecting | LaunchPhase::Materializing => Err((
                409,
                failure(
                    "该审批正在批准执行中，请勿重复操作",
                    Some(serde_json::json!({"error_code": "launch_in_progress"})),
                ),
            )),
            LaunchPhase::Started | LaunchPhase::Finished => Err((
                409,
                failure(
                    "该审批已执行，请勿重复批准",
                    Some(serde_json::json!({"error_code": "approval_consumed"})),
                ),
            )),
            LaunchPhase::Voided => Err(launch_voided_error()),
            LaunchPhase::Rejected => Ok(None),
        }
    }

    /// 桌面端拒绝审批时同步更新关联的启动编号为 `Rejected`。
    pub(crate) fn mark_launch_rejected_by_approval(
        &self,
        approval_id: &str,
        error_code: &str,
        error: &str,
    ) {
        let mut state = self
            .launching_workflows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(launch_id) = state.approval_to_launch.get(approval_id).cloned() else {
            return;
        };
        if let Some(rec) = state.launches.get_mut(&launch_id)
            && rec.phase == LaunchPhase::WaitingApproval
        {
            rec.phase = LaunchPhase::Rejected;
            rec.error_code = Some(error_code.to_owned());
            rec.error = Some(error.to_owned());
            self.launch_cv.notify_all();
        }
    }

    /// 原子提交点：“开始刻”已写进任务记录、发送线程还没启动。
    /// 若期间收到作废或取消，标 `Voided` 并拒发（0 行 G-code 写出，调用方还原记录）；否则落定为 `Started`。
    pub(crate) fn commit_launch_started(
        &self,
        launch_id: &str,
        record_id: &str,
        job: &std::sync::Arc<ActiveJob>,
    ) -> Result<(), (u16, serde_json::Value)> {
        let mut state = self
            .launching_workflows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(rec) = state.launches.get_mut(launch_id) {
            if rec.phase == LaunchPhase::Voided || rec.void_requested || rec.cancel.is_cancelled() {
                rec.phase = LaunchPhase::Voided;
                rec.error = Some(LAUNCH_VOIDED_MSG.into());
                rec.error_code = Some(LAUNCH_VOIDED_CODE.into());
                self.launch_cv.notify_all();
                return Err(launch_voided_error());
            }
            rec.phase = LaunchPhase::Started;
            rec.record_id = Some(record_id.to_owned());
            rec.target = Some(job.target.clone());
            rec.job = std::sync::Arc::downgrade(job);
            state
                .active_launch_by_record
                .insert(record_id.to_owned(), launch_id.to_owned());
            self.launch_cv.notify_all();
        } else {
            return Err(launch_voided_error());
        }
        Ok(())
    }

    pub(crate) fn rollback_launch_spawn_failed(&self, launch_id: &str, record_id: &str, err: &str) {
        let mut state = self
            .launching_workflows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state
            .active_launch_by_record
            .get(record_id)
            .is_some_and(|id| id == launch_id)
        {
            state.active_launch_by_record.remove(record_id);
        }
        if let Some(rec) = state.launches.get_mut(launch_id) {
            rec.phase = LaunchPhase::Rejected;
            rec.error = Some(err.to_owned());
            self.launch_cv.notify_all();
        }
    }
}
