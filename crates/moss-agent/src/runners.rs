//! 跨平台生产执行器适配（Windows Job Object / Unix 后代进程树回收）。
use super::*;

/// 本机进程运行器的启动参数集合，避免长参数列表漂移。
#[cfg(any(unix, windows))]
pub(super) struct RunOptions<'a> {
    pub progress: Option<std::sync::Arc<AgentLiveProgress>>,
    pub auto: bool,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub max_processes: u32,
    pub on_launched: Option<&'a dyn Fn(Result<(), AgentError>)>,
}

#[cfg(any(unix, windows))]
impl Default for RunOptions<'_> {
    fn default() -> Self {
        Self {
            progress: None,
            auto: false,
            max_processes: 8,
            on_launched: None,
        }
    }
}

/// 生产执行器：Windows 上用 Job Object 启动 CLI（挂起创建 → 加入 Job → 恢复；结束时整棵进程树一起结束）。
#[cfg(windows)]
struct JobRunner;
#[cfg(windows)]
impl engine::AgentRunner for JobRunner {
    fn run(
        &self,
        plan: &AgentPlan,
        alive: &dyn Fn() -> bool,
    ) -> Result<String, (AgentError, String)> {
        self.run_with_hooks(plan, &|_| alive(), None, None)
    }
    fn run_with_hooks(
        &self,
        plan: &AgentPlan,
        alive: &dyn Fn(bool) -> bool,
        progress: Option<std::sync::Arc<AgentLiveProgress>>,
        on_launched: Option<&dyn Fn(Result<(), AgentError>)>,
    ) -> Result<String, (AgentError, String)> {
        let never = std::sync::atomic::AtomicBool::new(false);
        let result = windows_process::run_process(
            &plan.executable,
            &plan.argv,
            &plan.workspace,
            &plan.env,
            plan.stdin.as_bytes(),
            alive,
            &never,
            std::time::Duration::from_secs(MAX_RUN_SECONDS),
            RunOptions {
                progress,
                auto: plan.provider == Provider::ClaudeCode && plan.mode == Mode::Auto,
                max_processes: job_process_limit(plan.provider, plan.mode),
                on_launched,
            },
        )
        .map_err(|_| (AgentError::RunFailed, String::new()))?;
        let output = final_answer(plan.provider, &result.output);
        match result.finish {
            windows_process::Finish::AutoUnavailable => {
                Err((AgentError::AutoUnavailable, String::new()))
            }
            windows_process::Finish::Completed => Ok(output),
            windows_process::Finish::Cancelled => Err((AgentError::PermissionExpired, output)),
            windows_process::Finish::TimedOut => Err((AgentError::TimedOut, output)),
            windows_process::Finish::ExitFailure(_) => Err((AgentError::RunFailed, output)),
        }
    }
}

/// 生产执行器：Unix / macOS 上用独立进程组 + 后代进程树安全回收启动 CLI，结束/取消/超时时回收整棵后代树。
#[cfg(unix)]
struct UnixGroupRunner;
#[cfg(unix)]
impl engine::AgentRunner for UnixGroupRunner {
    fn run(
        &self,
        plan: &AgentPlan,
        alive: &dyn Fn() -> bool,
    ) -> Result<String, (AgentError, String)> {
        self.run_with_hooks(plan, &|_| alive(), None, None)
    }
    fn run_with_hooks(
        &self,
        plan: &AgentPlan,
        alive: &dyn Fn(bool) -> bool,
        progress: Option<std::sync::Arc<AgentLiveProgress>>,
        on_launched: Option<&dyn Fn(Result<(), AgentError>)>,
    ) -> Result<String, (AgentError, String)> {
        let never = std::sync::atomic::AtomicBool::new(false);
        let result = unix_process::run_process(
            &plan.executable,
            &plan.argv,
            &plan.workspace,
            &plan.env,
            plan.stdin.as_bytes(),
            alive,
            &never,
            std::time::Duration::from_secs(MAX_RUN_SECONDS),
            RunOptions {
                progress,
                auto: plan.provider == Provider::ClaudeCode && plan.mode == Mode::Auto,
                max_processes: job_process_limit(plan.provider, plan.mode),
                on_launched,
            },
        )
        .map_err(|_| (AgentError::RunFailed, String::new()))?;
        let output = final_answer(plan.provider, &result.output);
        if result.pipe_timed_out {
            return Err((
                AgentError::RunFailed,
                format!("[输出管道在结束时限内未关闭，已强制结束读取]\n{output}"),
            ));
        }
        if !result.children_reaped {
            return Err((
                AgentError::RunFailed,
                format!("[未能确认所有已跟踪进程退出]\n{output}"),
            ));
        }
        match result.finish {
            unix_process::Finish::AutoUnavailable => {
                Err((AgentError::AutoUnavailable, String::new()))
            }
            unix_process::Finish::Completed => Ok(output),
            unix_process::Finish::Cancelled => Err((AgentError::PermissionExpired, output)),
            unix_process::Finish::TimedOut => Err((AgentError::TimedOut, output)),
            unix_process::Finish::ExitFailure(_) => Err((AgentError::RunFailed, output)),
        }
    }
}

#[cfg(not(any(windows, unix)))]
struct UnsupportedRunner;
#[cfg(not(any(windows, unix)))]
impl engine::AgentRunner for UnsupportedRunner {
    fn run(&self, _: &AgentPlan, _: &dyn Fn() -> bool) -> Result<String, (AgentError, String)> {
        Err((AgentError::SandboxUnverified, String::new()))
    }
}

pub(crate) fn production_runner() -> std::sync::Arc<dyn engine::AgentRunner> {
    #[cfg(windows)]
    {
        std::sync::Arc::new(JobRunner)
    }
    #[cfg(unix)]
    {
        std::sync::Arc::new(UnixGroupRunner)
    }
    #[cfg(not(any(windows, unix)))]
    {
        std::sync::Arc::new(UnsupportedRunner)
    }
}
