use super::*;

impl ApiService {
    /// 走边框途中的暂停 / 继续 / 停止（2026-11-18 用户决定，技术书 r52）。只作用于正在走的边框
    /// （活动作业 `framing-…`；不带 `job_id` 时取唯一的活动作业），正式加工不支持：
    /// - `pause`：进给保持 `!`，激光头原地停住（走边框本来就不出光），不需要确认；
    /// - `resume`：恢复 `~`，机器会再动，必须 `confirmed=true`（严格模式下路由层已按 R3 授权）；
    /// - `stop_framing`：取消这次走边框并立即进给保持，作业线程等停稳后再发 0x18（比直接急停不易丢步），
    ///   激光头停在半路、不回起点，与急停一样转为待确认停止。
    pub(crate) fn control_framing(
        &self,
        action: &str,
        args: &laser_contracts::LaserSafeActionArgs,
        job_id: Option<&str>,
        require_dry_run: bool,
    ) -> laser_contracts::ToolCallResult {
        use std::sync::atomic::Ordering;
        let confirmed = args.confirmed == Some(true);
        let job = {
            let Ok(jobs) = self.active_jobs.lock() else {
                return laser_contracts::ToolCallResult::err("无法读取设备任务，请使用实体急停");
            };
            match job_id {
                Some(id) => jobs.values().find(|job| job.workflow_id == id).cloned(),
                None if jobs.len() > 1 => {
                    return laser_contracts::ToolCallResult::err(
                        "存在多个设备任务，请指定 job_id；紧急情况请使用急停",
                    );
                }
                None => jobs.values().next().cloned(),
            }
        };
        let Some(job) = job else {
            return laser_contracts::ToolCallResult::with_detail(
                false,
                "现在没有正在走的边框",
                "no_active_framing",
            );
        };
        if !job.workflow_id.starts_with("framing-") {
            return laser_contracts::ToolCallResult::with_detail(
                false,
                "暂停、继续、停止走边框只用于走边框；正式加工要停下请用急停，或取消（记断点）",
                "framing_control_not_supported",
            );
        }
        // 显式连接目标（含审批保存的目标）必须就是这次走边框的设备，不能把 `~` 发给别的机器
        if let Some(target) = explicit_safe_action_target(args)
            && !laser_device::targets_match_canonical(&target, &job.target)
        {
            return laser_contracts::ToolCallResult::with_detail(
                false,
                "指定的设备不是正在走边框的那台，没有发送",
                "framing_target_mismatch",
            );
        }
        if action != "stop_framing" && job.progress.preflighting.load(Ordering::Acquire) {
            return laser_contracts::ToolCallResult::with_detail(
                false,
                "走边框正在预检，暂不能暂停或继续",
                "framing_not_started",
            );
        }
        // 已在停止收尾的走边框不能再暂停或继续（减速停稳期间写 `~` 会让电机重新加速）
        if job.cancel.is_cancelled() && action != "stop_framing" {
            return laser_contracts::ToolCallResult::with_detail(
                false,
                "走边框正在停止，不能再暂停或继续",
                "no_active_framing",
            );
        }
        if args.dry_run == Some(true) {
            return laser_contracts::ToolCallResult::ok(format!(
                "仅预览：{action}（{}）；未向设备发送",
                job.workflow_id
            ));
        }
        match action {
            "pause" => match job
                .transport
                .write_realtime(laser_device::RealtimeCommand::FeedHold)
            {
                Ok(()) => {
                    job.progress.paused.store(true, Ordering::Release);
                    laser_contracts::ToolCallResult::ok(
                        "走边框已暂停，激光头停在原地（不出光）。要继续先问用户“确认继续走边框吗”；不走了用 stop_framing",
                    )
                }
                Err(error) => laser_contracts::ToolCallResult::err(format!(
                    "暂停没有发出去：{error}；要停下请用急停"
                )),
            },
            "resume" => {
                if !confirmed {
                    return laser_contracts::ToolCallResult::with_detail(
                        false,
                        "继续走边框会让机器运动：先问用户“确认继续走边框吗”，同意后再带 confirmed=true",
                        "confirmation_required",
                    );
                }
                if self.estopped_since_request(&job.target) {
                    return estop_pressed_result();
                }
                let bench_state = crate::process_trace::current_bench_state();
                if let Err(rejection) = crate::access::verify_bench_transport_latched(
                    bench_state,
                    &self.bench_runs,
                    &job,
                    action,
                    true,
                ) {
                    return rejection.into_tool_result();
                }
                if (require_dry_run || self.is_dry_run_active()) && !framing_runs_dark(&job) {
                    return laser_contracts::ToolCallResult::with_detail(
                        false,
                        FRAMING_RESUME_NOT_DARK_MSG,
                        FRAMING_RESUME_NOT_DARK_CODE,
                    );
                }
                match job
                    .transport
                    .write_realtime(laser_device::RealtimeCommand::Resume)
                {
                    Ok(()) => {
                        job.progress.paused.store(false, Ordering::Release);
                        laser_contracts::ToolCallResult::ok("走边框继续，走完回到起点（不出光）")
                    }
                    Err(error) => {
                        laser_contracts::ToolCallResult::err(format!("继续没有发出去：{error}"))
                    }
                }
            }
            _ => {
                // 先取消再进给保持：作业线程据取消令牌收尾（等停稳后 0x18），`!` 让机器立即开始减速
                job.cancel.cancel();
                job.progress.paused.store(false, Ordering::Release);
                if let Err(error) = job
                    .transport
                    .write_realtime(laser_device::RealtimeCommand::FeedHold)
                {
                    return laser_contracts::ToolCallResult::err(format!(
                        "停止走边框的减速指令没发出去（{error}），请立即用急停或机器上的急停按钮"
                    ));
                }
                laser_contracts::ToolCallResult::ok(
                    "已停止走边框：激光头先减速停稳再复位，停在半路、不回起点。开始加工前请把激光头挪回起点，或重新走一遍边框",
                )
            }
        }
    }

    /// AI 在走边框途中对 workflow 调 cancel 时，应当停下的走边框作业（见 `/api/workflow` 路由）：
    /// 唯一的活动作业是还没在停止的走边框，且这份 workflow 存在、在等待发送、不在启动或发送中。
    pub(crate) fn framing_to_stop_for_cancel(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<String> {
        let requested = object
            .get("workflow_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|id| !id.is_empty())?;
        let framing_id = {
            let jobs = self.active_jobs.lock().ok()?;
            if jobs.len() != 1 {
                return None;
            }
            let job = jobs.values().next()?;
            if !job.workflow_id.starts_with("framing-") || job.cancel.is_cancelled() {
                return None;
            }
            job.workflow_id.clone()
        };
        let launching = self
            .launching_workflows
            .lock()
            .map(|state| state.active.contains_key(requested))
            .unwrap_or(true);
        if launching {
            return None;
        }
        let stored = self
            .with_effective_store(|store| store.get(laser_runtime::RecordKind::Workflow, requested))
            .ok()
            .flatten()?;
        let status = stored
            .status
            .as_deref()
            .or_else(|| stored.payload.get("status").and_then(|v| v.as_str()));
        crate::workflow::workflow_send_blocked_reason(status)
            .is_none()
            .then_some(framing_id)
    }

    /// `/api/safe-action resume` 在授权之前的绑定：必须 `confirmed=true`；找到正在走（未在停止）的走边框作业，
    /// 把它的 `job_id` 写进请求；请求没带连接时补上这次作业的连接，严格模式审批目标因此就是那台设备。
    pub(crate) fn bind_framing_resume(
        &self,
        object: &mut serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), Vec<u8>> {
        let refuse = |message: &str, code: &str| {
            http_json(
                400,
                failure(message, Some(serde_json::json!({"error_code": code}))),
            )
        };
        if object.get("confirmed").and_then(|v| v.as_bool()) != Some(true) {
            return Err(refuse(
                "继续走边框会让机器运动：先问用户“确认继续走边框吗”，同意后再带 confirmed=true",
                "confirmation_required",
            ));
        }
        let requested = object
            .get("job_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        let job = {
            let Ok(jobs) = self.active_jobs.lock() else {
                return Err(refuse("无法读取设备任务", "no_active_framing"));
            };
            match requested.as_deref() {
                Some(id) => jobs.values().find(|job| job.workflow_id == id).cloned(),
                None if jobs.len() > 1 => {
                    return Err(refuse(
                        "存在多个设备任务，请指定 job_id",
                        "no_active_framing",
                    ));
                }
                None => jobs.values().next().cloned(),
            }
        };
        let Some(job) = job.filter(|job| {
            job.workflow_id.starts_with("framing-")
                && !job.cancel.is_cancelled()
                && !job
                    .progress
                    .preflighting
                    .load(std::sync::atomic::Ordering::Acquire)
        }) else {
            return Err(refuse("现在没有可以继续的走边框", "no_active_framing"));
        };
        // 注定不能继续的不建审批；执行处会再核对一次
        let require_dry_run = object.get("require_dry_run").and_then(|v| v.as_bool()) == Some(true);
        if (require_dry_run || self.is_dry_run_active()) && !framing_runs_dark(&job) {
            return Err(refuse(
                FRAMING_RESUME_NOT_DARK_MSG,
                FRAMING_RESUME_NOT_DARK_CODE,
            ));
        }
        object.insert("job_id".into(), serde_json::json!(job.workflow_id));
        let has_target = ["port", "serial_port", "network_host", "host"]
            .iter()
            .any(|key| {
                object
                    .get(*key)
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| !v.trim().is_empty())
            });
        if !has_target {
            match &job.spec {
                Some(laser_device::ConnectionSpec::Tcp { host, port }) => {
                    object.insert("connection_mode".into(), serde_json::json!("network"));
                    object.insert("network_host".into(), serde_json::json!(host));
                    object.insert("network_telnet_port".into(), serde_json::json!(port));
                }
                Some(laser_device::ConnectionSpec::Serial { port, baud_rate }) => {
                    object.insert("connection_mode".into(), serde_json::json!("serial"));
                    object.insert("port".into(), serde_json::json!(port));
                    object.insert("baudrate".into(), serde_json::json!(baud_rate));
                }
                None => {}
            }
        }
        Ok(())
    }
}

/// 走边框 / 点射这类短作业的标签与错误码。
const FRAMING_RESUME_NOT_DARK_CODE: &str = "framing_resume_not_dark";
const FRAMING_RESUME_NOT_DARK_MSG: &str = "这次走边框开始时没开空跑，带光的指令已经在机器里，现在打开空跑也关不掉。请先停止走边框，再重新走一遍";

/// 正在走的边框能否证明全程不出光：启动时传输层已锁定空跑，或整段功率为 0。
/// 不能看 `dry_run_policy()`：它把“现在刚打开”也算进去，而 `~` 只是放行机器里已有的指令，不会再改写。
fn framing_runs_dark(job: &ActiveJob) -> bool {
    job.transport.is_dry_run_latched()
        || job
            .progress
            .zero_power
            .load(std::sync::atomic::Ordering::Acquire)
}
