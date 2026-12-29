//! Agent 后台任务线程执行与名额防泄漏守卫。
use super::*;

struct RunSlotGuard {
    me: Arc<AgentCoordinator>,
    api: Arc<ApiService>,
    id: String,
    finished: bool,
}

impl RunSlotGuard {
    fn finish(&mut self, status: &str, output: &str, truncated: bool, code: Option<&str>) {
        self.finished = true;
        if let Ok(mut last) = self.me.last_finish.lock() {
            *last = Some(std::time::Instant::now());
        }
        let ended = self
            .me
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id)
            .is_some();
        // No locks across sleeps. Until commit or explicit release the running row
        // still protects the slot, including the consume -> register interval.
        if let Some(approvals) = self.api.agent_approvals() {
            for delay in [0, 25, 75] {
                if delay != 0 {
                    std::thread::sleep(std::time::Duration::from_millis(delay));
                }
                if matches!(
                    approvals.finish_agent_run(&self.id, status, output, truncated, code),
                    Ok(true)
                ) {
                    return;
                }
            }
        }
        laser_runtime::app_log::error(
            "moss-agent",
            format!("任务 {} 终态写入失败，结果未知", self.id),
        );
        if ended {
            self.me
                .db
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .note_agent_finish_failure(&self.id);
        }
    }
}

impl Drop for RunSlotGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.finish("failed", "", false, Some("agent_run_failed"));
        }
    }
}

pub(super) struct WorkerLaunch {
    pub me: Arc<AgentCoordinator>,
    pub api: Arc<ApiService>,
    pub id: String,
    pub plan: AgentPlan,
    pub ctx: CallerContext,
    pub permit: Arc<AtomicBool>,
    pub stop: Arc<AtomicBool>,
    pub progress: Arc<crate::AgentLiveProgress>,
    pub launch_live: Option<laser_contracts::request_scope::TurnLiveCheck>,
    pub wait_launch: bool,
}

pub(super) fn spawn_worker(launch: WorkerLaunch) -> (u16, Value) {
    let WorkerLaunch {
        me,
        api,
        id,
        plan,
        ctx,
        permit,
        stop,
        progress,
        launch_live,
        wait_launch,
    } = launch;
    let (launch_tx, launch_rx) = if wait_launch {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Result<(), AgentError>>(1);
        (Some(tx), Some(rx))
    } else {
        (None, None)
    };
    let me_on_spawn_failure = me.clone();
    let api_on_spawn_failure = api.clone();
    let id_on_spawn_failure = id.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("agent-{id}"))
        .spawn(move || {
            let mut slot_guard = RunSlotGuard {
                me: me.clone(),
                api: api.clone(),
                id: id.clone(),
                finished: false,
            };
            let launched = AtomicBool::new(false);
            let notified = AtomicBool::new(false);
            let notify_launch = |res: Result<(), AgentError>| {
                if !notified.swap(true, Ordering::AcqRel) {
                    if res.is_ok() {
                        launched.store(true, Ordering::Release);
                    }
                    if let Some(tx) = &launch_tx {
                        let _ = tx.send(res);
                    }
                }
            };
            let checked_at = std::cell::Cell::new(None::<std::time::Instant>);
            let checks_ok = std::cell::Cell::new(false);
            // 停止、语音授权与启动前轮次有效性每次立即检查；`fresh == true`（进程启动前与写入
            // 任务正文前，含自动档握手后）强制绕过 1 秒缓存做实时核对。
            let authorized = || {
                !stop.load(Ordering::Acquire)
                    && permit.load(Ordering::Acquire)
                    && (launched.load(Ordering::Acquire)
                        || launch_live.as_ref().is_none_or(|check| check()))
            };
            let alive = |fresh: bool| {
                if !authorized() {
                    return false;
                }
                if !fresh
                    && checked_at.get().is_some_and(|checked| {
                        checked.elapsed() < std::time::Duration::from_secs(1)
                    })
                {
                    return checks_ok.get();
                }
                checked_at.set(Some(std::time::Instant::now()));
                let ok = api.voice_session_allowed(&ctx_device(&ctx), &ctx_session(&ctx))
                    && api.strict_mode()
                    && !(me.bench_active)(&ctx_device(&ctx))
                    && me
                        .prepare_cached(plan.provider, &plan.stdin)
                        .is_ok_and(|current| current.config_revision == plan.config_revision);
                checks_ok.set(ok);
                // Configuration and permit checks can block on disk or database locks.
                ok && authorized()
            };
            let result = if alive(true) {
                me.runner.run_with_hooks(
                    &plan,
                    &alive,
                    Some(progress.clone()),
                    Some(&notify_launch),
                )
            } else {
                Err((AgentError::PermissionExpired, String::new()))
            };
            match &result {
                Ok(_) => notify_launch(Ok(())),
                Err((error, _)) => notify_launch(Err(*error)),
            }
            let stopped = stop.load(Ordering::Acquire);
            let (status, output, code) = match result {
                Ok(output) if alive(false) => ("completed", output, None),
                Ok(output) => (
                    "cancelled",
                    output,
                    Some(if stopped {
                        "agent_stopped"
                    } else {
                        "agent_permission_expired"
                    }),
                ),
                Err((error, output)) => (
                    if stopped {
                        "cancelled"
                    } else if error == AgentError::TimedOut {
                        "timed_out"
                    } else {
                        "failed"
                    },
                    output,
                    Some(if stopped {
                        "agent_stopped"
                    } else {
                        error.code()
                    }),
                ),
            };
            let final_lines = progress
                .output_lines()
                .max(u64::try_from(output.lines().count()).unwrap_or(0));
            let final_elapsed = progress.elapsed_secs();
            let (truncated, output) = bounded_text(&output, 256 * 1024);
            if let Ok(mut metrics) = me.finished_metrics.lock() {
                if metrics.len() >= MAX_RUN_RECORDS {
                    metrics.clear();
                }
                metrics.insert(id.clone(), (final_elapsed, final_lines));
            }
            slot_guard.finish(status, &output, truncated, code);
        });
    if spawned.is_err() {
        RunSlotGuard {
            me: me_on_spawn_failure,
            api: api_on_spawn_failure,
            id: id_on_spawn_failure,
            finished: false,
        }
        .finish("failed", "", false, Some("agent_thread_spawn_failed"));
        return AgentCoordinator::response(
            500,
            "无法启动 Agent 任务线程，已记为失败",
            "agent_thread_spawn_failed",
        );
    }
    if let Some(rx) = launch_rx {
        match rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(AgentError::AutoUnavailable)) => {
                return AgentCoordinator::response(
                    409,
                    "Claude Code 版本或账号未能确认自动模式，任务已拒绝",
                    AgentError::AutoUnavailable.code(),
                );
            }
            Ok(Err(AgentError::PermissionExpired)) => {
                return AgentCoordinator::response(
                    409,
                    "本轮语音已打断或权限变更，未启动 Agent 任务",
                    AgentError::PermissionExpired.code(),
                );
            }
            Ok(Err(error)) => {
                return AgentCoordinator::response(409, "Agent 任务未启动", error.code());
            }
            Err(_) => {
                return AgentCoordinator::response(
                    500,
                    "Agent 任务线程异常退出",
                    "agent_run_failed",
                );
            }
        }
    }
    (
        200,
        json!({"success":true,"result":"已开始运行 Agent 任务；完成后在语音中心的 Agent 卡查看结果，运行中可以随时停止"}),
    )
}
