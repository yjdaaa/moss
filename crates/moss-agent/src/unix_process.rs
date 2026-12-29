//! NV13 Unix / macOS process-lifetime harness.
//!
//! - On macOS: spawns the current non-Apple `moss-desktop` binary's hidden
//!   supervisor entrypoint (`--moss-agent-supervisor`) with `posix_spawn` +
//!   `responsibility_spawnattrs_setdisclaim` so every descendant (Apple or
//!   non-Apple binaries, short-lived shells running `cmd &`, `nohup + disown`,
//!   and double-fork + `setsid`) inherits the supervisor's kernel responsibility
//!   record and is reaped cleanly without polling races. Falls back explicitly
//!   to process scanning with a visible notice if `dlsym`/disclaim/handshake
//!   fails, the executable path changed, or the supervisor is killed externally.
//! - On Linux: spawns inside a dedicated session (`setsid`) and reaps via
//!   `ProcessTreeTracker`.
//! - Both paths verify kernel start time before signaling, exclude MOSS and its
//!   ancestors, bound `stdout`/`stderr` draining via non-blocking `poll` with
//!   zero leaked threads, and re-check live authorization before spawn and task
//!   body delivery.

mod reap;
#[cfg(target_os = "macos")]
mod responsible;
#[cfg(all(test, target_os = "macos"))]
mod responsible_tests;
#[cfg(target_os = "macos")]
mod spawn_posix;
#[cfg(target_os = "macos")]
pub(crate) mod supervisor;
#[cfg(test)]
mod tests;

use super::{
    AgentError, MAX_RUN_SECONDS, RunOptions,
    cli_io::{Advance, Input, Output, drain_unix},
};
#[cfg(test)]
use super::{MAX_OUTPUT_BYTES, MAX_OUTPUT_LINE_BYTES};
use reap::ProcessTreeTracker;
#[cfg(target_os = "macos")]
use responsible::{ExitPoll, ResponsibleSupervisor, SpawnOutcome, spawn_supervised};
use std::{
    collections::BTreeMap,
    fs::File,
    io,
    os::fd::OwnedFd,
    os::unix::process::{CommandExt, ExitStatusExt},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const POLL_INTERVAL: Duration = Duration::from_millis(30);
const REAP_DEADLINE: Duration = Duration::from_secs(5);
const DRAIN_AFTER_EXIT_TIMEOUT: Duration = Duration::from_secs(1);
#[cfg(target_os = "macos")]
pub(super) const FALLBACK_NOTICE: &str = "个别后台命令可能停不掉";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Finish {
    Completed,
    ExitFailure(u32),
    Cancelled,
    TimedOut,
    AutoUnavailable,
}

#[derive(Debug)]
pub(super) struct ProcessResult {
    pub finish: Finish,
    pub output: String,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "audited by process-harness unit tests")
    )]
    pub truncated: bool,
    pub children_reaped: bool,
    pub pipe_timed_out: bool,
    pub fallback_notice: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProcessFailure {
    InvalidInput,
    StartFailed,
    PipeFailed,
    WaitFailed,
    ReadFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ProcessError {
    pub failure: ProcessFailure,
    pub fallback_notice: Option<&'static str>,
}

impl ProcessError {
    fn plain(failure: ProcessFailure) -> Self {
        Self {
            failure,
            fallback_notice: None,
        }
    }
    fn with_notice(failure: ProcessFailure, fallback_notice: Option<&'static str>) -> Self {
        Self {
            failure,
            fallback_notice,
        }
    }
}

pub(super) fn validate_environment(env: &BTreeMap<String, String>) -> Result<(), ProcessFailure> {
    let mut sorted = env.iter().collect::<Vec<_>>();
    sorted.sort_by_key(|a| a.0.to_ascii_lowercase());
    let mut previous = String::new();
    for (key, value) in sorted {
        let allowed = super::CLI_ENV_KEYS;
        let login_home = ["CODEX_HOME"];
        #[cfg(test)]
        let fixture = ["NV13_PROCESS_FIXTURE", "NV13_FIXTURE_MARKER"];
        #[cfg(not(test))]
        let fixture: [&str; 0] = [];
        if !allowed
            .iter()
            .chain(login_home.iter())
            .chain(fixture.iter())
            .any(|item| item.eq_ignore_ascii_case(key))
            || key.is_empty()
            || key.starts_with('=')
            || key.contains(['=', '\0'])
            || value.contains('\0')
            || value.len() > 4096
            || key.eq_ignore_ascii_case(&previous)
        {
            return Err(ProcessFailure::InvalidInput);
        }
        previous = key.clone();
    }
    Ok(())
}

/// Guard for a dedicated Unix probe process group (`pgid > 1`).
pub(super) struct ProcessGroupGuard {
    pgid: libc::pid_t,
    reaped: bool,
}
impl ProcessGroupGuard {
    pub(super) fn pgid(&self) -> libc::pid_t {
        self.pgid
    }
}
impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        if !self.reaped && self.pgid > 1 {
            // SAFETY: negative pgid targets the dedicated process group created via process_group(0).
            unsafe {
                let _ = libc::kill(-self.pgid, libc::SIGKILL);
            }
        }
    }
}

pub(super) fn confine_running_group(pid: u32) -> ProcessGroupGuard {
    let pgid = i32::try_from(pid).unwrap_or(0);
    ProcessGroupGuard {
        pgid,
        reaped: pgid <= 1,
    }
}

/// Check whether the group leader `pgid` has exited without reaping its zombie (`WNOWAIT`),
/// keeping the kernel PID/PGID pinned until group signals finish.
pub(super) fn wait_exited_without_reaping(pgid: libc::pid_t, nohang: bool) -> io::Result<bool> {
    if pgid <= 1 {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    let mut flags = libc::WEXITED | libc::WNOWAIT;
    if nohang {
        flags |= libc::WNOHANG;
    }
    loop {
        // SAFETY: siginfo_t is a plain C struct zero-initialized prior to waitid.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::waitid(libc::P_PID, pgid as libc::id_t, &mut info, flags) };
        if rc == 0 {
            return Ok(unsafe { info.si_pid() } == pgid);
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        return Err(err);
    }
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "entry point without progress retained for process-harness tests"
    )
)]
pub(super) fn run_fixture_process(
    executable: &Path,
    args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    stdin: &[u8],
    alive: &dyn Fn() -> bool,
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<ProcessResult, ProcessFailure> {
    run_process(
        executable,
        args,
        cwd,
        env,
        stdin,
        &|_| alive(),
        cancel,
        timeout,
        RunOptions::default(),
    )
    .map_err(|err| err.failure)
}

enum ManagedChild {
    #[cfg(target_os = "macos")]
    Responsible(ResponsibleSupervisor),
    Scanned {
        child: Child,
        tracker: ProcessTreeTracker,
        fallback_notice: Option<&'static str>,
    },
}

enum LoopOutcome {
    Early(Finish),
    #[cfg(target_os = "macos")]
    CliExited(u32),
    ScannedExited,
    #[cfg(target_os = "macos")]
    StartFailed,
    WaitFailed,
}

fn spawn_scanned(
    executable: &Path,
    args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    alive: &dyn Fn(bool) -> bool,
    cancel: &AtomicBool,
    fallback_notice: Option<&'static str>,
) -> Result<Result<(ManagedChild, File, File, File), ProcessResult>, ProcessFailure> {
    let mut command = Command::new(executable);
    command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: setsid is async-signal-safe. Keep unrelated processes from
    // joining the CLI's process groups.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    if cancel.load(Ordering::Acquire) || !alive(true) {
        return Err(ProcessFailure::InvalidInput);
    }

    let mut child = command.spawn().map_err(|_| ProcessFailure::StartFailed)?;
    let root_pid = i32::try_from(child.id()).map_err(|_| ProcessFailure::StartFailed)?;
    if root_pid <= 1 {
        let _ = child.kill();
        let _ = child.wait();
        return Err(ProcessFailure::StartFailed);
    }
    let mut tracker = ProcessTreeTracker::new(root_pid);

    if cancel.load(Ordering::Acquire) || !alive(true) {
        drop(child.stdin.take());
        let (_, children_reaped) = tracker.reap(&mut child, true);
        return Ok(Err(ProcessResult {
            finish: Finish::Cancelled,
            output: String::new(),
            truncated: false,
            children_reaped,
            pipe_timed_out: false,
            fallback_notice,
        }));
    }

    let stdin_file = File::from(OwnedFd::from(
        child.stdin.take().ok_or(ProcessFailure::PipeFailed)?,
    ));
    let stdout_file = File::from(OwnedFd::from(
        child.stdout.take().ok_or(ProcessFailure::PipeFailed)?,
    ));
    let stderr_file = File::from(OwnedFd::from(
        child.stderr.take().ok_or(ProcessFailure::PipeFailed)?,
    ));
    Ok(Ok((
        ManagedChild::Scanned {
            child,
            tracker,
            fallback_notice,
        },
        stdin_file,
        stdout_file,
        stderr_file,
    )))
}

pub(super) fn run_process(
    executable: &Path,
    args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    stdin: &[u8],
    alive: &dyn Fn(bool) -> bool,
    cancel: &AtomicBool,
    timeout: Duration,
    options: RunOptions<'_>,
) -> Result<ProcessResult, ProcessError> {
    run_process_inner(
        executable,
        args,
        cwd,
        env,
        stdin,
        alive,
        cancel,
        timeout,
        options,
        #[cfg(all(target_os = "macos", any(test, feature = "test-fixtures")))]
        &responsible::SupervisorOverride::Default,
    )
}

#[cfg(all(target_os = "macos", any(test, feature = "test-fixtures")))]
fn run_process_with_override(
    executable: &Path,
    args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    stdin: &[u8],
    alive: &dyn Fn(bool) -> bool,
    cancel: &AtomicBool,
    timeout: Duration,
    options: RunOptions<'_>,
    override_cfg: &responsible::SupervisorOverride,
) -> Result<ProcessResult, ProcessError> {
    run_process_inner(
        executable,
        args,
        cwd,
        env,
        stdin,
        alive,
        cancel,
        timeout,
        options,
        override_cfg,
    )
}

#[cfg(all(target_os = "macos", feature = "test-fixtures"))]
pub struct MacosSupervisorTestOutcome {
    pub finish_code: i32,
    pub output: String,
    pub children_reaped: bool,
    pub pipe_timed_out: bool,
    pub fallback_notice: Option<&'static str>,
}

/// 供 `moss-desktop` 集成测试直接驱动真实编译出的 `moss-desktop` 隐藏看守入口做端到端验收。
#[cfg(all(target_os = "macos", feature = "test-fixtures"))]
pub fn run_with_desktop_supervisor_for_test(
    supervisor_exe: &Path,
    protocol_tag: &str,
    executable: &Path,
    args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    stdin: &[u8],
    alive: &dyn Fn(bool) -> bool,
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<MacosSupervisorTestOutcome, String> {
    let override_cfg = responsible::SupervisorOverride::DesktopHiddenEntry {
        exe: supervisor_exe.to_path_buf(),
        protocol_tag: protocol_tag.to_owned(),
    };
    let res = run_process_with_override(
        executable,
        args,
        cwd,
        env,
        stdin,
        alive,
        cancel,
        timeout,
        RunOptions::default(),
        &override_cfg,
    )
    .map_err(|e| format!("{e:?}"))?;
    let finish_code = match res.finish {
        Finish::Completed => 0,
        Finish::ExitFailure(code) => code as i32,
        Finish::Cancelled => -1,
        Finish::TimedOut => -2,
        Finish::AutoUnavailable => -3,
    };
    Ok(MacosSupervisorTestOutcome {
        finish_code,
        output: res.output,
        children_reaped: res.children_reaped,
        pipe_timed_out: res.pipe_timed_out,
        fallback_notice: res.fallback_notice,
    })
}

fn run_process_inner(
    executable: &Path,
    args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    stdin: &[u8],
    alive: &dyn Fn(bool) -> bool,
    cancel: &AtomicBool,
    timeout: Duration,
    options: RunOptions<'_>,
    #[cfg(all(target_os = "macos", any(test, feature = "test-fixtures")))]
    override_cfg: &responsible::SupervisorOverride,
) -> Result<ProcessResult, ProcessError> {
    if !executable.is_absolute()
        || !executable.is_file()
        || !cwd.is_absolute()
        || !cwd.is_dir()
        || timeout.is_zero()
        || stdin.len() > 128 * 1024
        || args.len() > 64
        || args.iter().any(|arg| arg.contains('\0'))
        || cancel.load(Ordering::Acquire)
    {
        return Err(ProcessError::plain(ProcessFailure::InvalidInput));
    }
    validate_environment(env).map_err(ProcessError::plain)?;

    let (mut managed, stdin_file, stdout_file, stderr_file) = {
        #[cfg(target_os = "macos")]
        {
            match spawn_supervised(
                executable,
                args,
                cwd,
                env,
                alive,
                cancel,
                #[cfg(any(test, feature = "test-fixtures"))]
                override_cfg,
            )
            .map_err(ProcessError::plain)?
            {
                SpawnOutcome::Spawned(supervisor, pipes) => (
                    ManagedChild::Responsible(supervisor),
                    pipes.stdin,
                    pipes.stdout,
                    pipes.stderr,
                ),
                SpawnOutcome::Cancelled => {
                    return Ok(ProcessResult {
                        finish: Finish::Cancelled,
                        output: String::new(),
                        truncated: false,
                        children_reaped: true,
                        pipe_timed_out: false,
                        fallback_notice: None,
                    });
                }
                SpawnOutcome::Fallback => {
                    match spawn_scanned(
                        executable,
                        args,
                        cwd,
                        env,
                        alive,
                        cancel,
                        Some(FALLBACK_NOTICE),
                    )
                    .map_err(|failure| ProcessError::with_notice(failure, Some(FALLBACK_NOTICE)))?
                    {
                        Ok(parts) => parts,
                        Err(cancelled) => return Ok(cancelled),
                    }
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            match spawn_scanned(executable, args, cwd, env, alive, cancel, None)
                .map_err(ProcessError::plain)?
            {
                Ok(parts) => parts,
                Err(cancelled) => return Ok(cancelled),
            }
        }
    };

    let collector = Arc::new(Mutex::new(Output::default()));
    let drain_stop_at: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    let out = Arc::clone(&collector);
    let err = Arc::clone(&collector);
    let mut input = Input::new(stdin_file, stdin, options.auto);
    let check = input.auto.clone();
    let out_progress = options.progress.clone();
    let err_progress = options.progress;
    let out_stop = Arc::clone(&drain_stop_at);
    let err_stop = Arc::clone(&drain_stop_at);
    let stdout = thread::spawn(move || drain_unix(stdout_file, check, out, out_progress, out_stop));
    let stderr = thread::spawn(move || drain_unix(stderr_file, None, err, err_progress, err_stop));

    let initialized = input.start().is_ok();
    let started = Instant::now();
    let deadline = timeout.min(Duration::from_secs(MAX_RUN_SECONDS));

    let loop_outcome = loop {
        match &mut managed {
            #[cfg(target_os = "macos")]
            ManagedChild::Responsible(sup) => sup.refresh_tracker(),
            ManagedChild::Scanned { tracker, .. } => tracker.refresh(),
        }
        if cancel.load(Ordering::Acquire) || !alive(false) {
            break LoopOutcome::Early(Finish::Cancelled);
        }
        if !initialized {
            break LoopOutcome::Early(Finish::AutoUnavailable);
        }
        match input.advance(&|| !cancel.load(Ordering::Acquire) && alive(true)) {
            Advance::Continue => {}
            Advance::Sent => {
                if let Some(notify) = options.on_launched {
                    notify(Ok(()));
                }
            }
            Advance::WriteFailed => break LoopOutcome::Early(Finish::ExitFailure(1)),
            Advance::Cancelled => break LoopOutcome::Early(Finish::Cancelled),
            Advance::AutoUnavailable => break LoopOutcome::Early(Finish::AutoUnavailable),
        }
        if started.elapsed() >= deadline {
            break LoopOutcome::Early(Finish::TimedOut);
        }
        match &mut managed {
            #[cfg(target_os = "macos")]
            ManagedChild::Responsible(sup) => match sup.poll_exit() {
                Ok(ExitPoll::Running) => thread::sleep(POLL_INTERVAL),
                Ok(ExitPoll::CliExited(code)) => break LoopOutcome::CliExited(code),
                Ok(ExitPoll::CliSignaled(sig)) => break LoopOutcome::CliExited(128 + sig),
                Ok(ExitPoll::CliSpawnFailed) => break LoopOutcome::StartFailed,
                Ok(ExitPoll::SupervisorDiedExternally) => {
                    break LoopOutcome::Early(Finish::ExitFailure(128));
                }
                Err(_) => break LoopOutcome::WaitFailed,
            },
            ManagedChild::Scanned { tracker, .. } => {
                match wait_exited_without_reaping(tracker.pgid(), true) {
                    Ok(true) => break LoopOutcome::ScannedExited,
                    Ok(false) => thread::sleep(POLL_INTERVAL),
                    Err(_) => break LoopOutcome::WaitFailed,
                }
            }
        }
    };

    let (scanned_status, children_reaped, fallback_notice) = match &mut managed {
        #[cfg(target_os = "macos")]
        ManagedChild::Responsible(sup) => {
            let outcome = sup.reap();
            (
                None,
                outcome.children_reaped,
                outcome.used_fallback.then_some(FALLBACK_NOTICE),
            )
        }
        ManagedChild::Scanned {
            child,
            tracker,
            fallback_notice,
        } => {
            let graceful = matches!(
                loop_outcome,
                LoopOutcome::Early(_) | LoopOutcome::WaitFailed
            );
            let (status, reaped) = tracker.reap(child, graceful);
            (status, reaped, *fallback_notice)
        }
    };

    input.abort_write();
    *drain_stop_at.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(Instant::now() + DRAIN_AFTER_EXIT_TIMEOUT);

    let read_out = stdout
        .join()
        .map_err(|_| ProcessError::with_notice(ProcessFailure::ReadFailed, fallback_notice))?;
    let read_err = stderr
        .join()
        .map_err(|_| ProcessError::with_notice(ProcessFailure::ReadFailed, fallback_notice))?;
    let out_timed_out = read_out
        .map_err(|_| ProcessError::with_notice(ProcessFailure::ReadFailed, fallback_notice))?;
    let err_timed_out = read_err
        .map_err(|_| ProcessError::with_notice(ProcessFailure::ReadFailed, fallback_notice))?;
    let pipe_timed_out = out_timed_out || err_timed_out;

    #[cfg(target_os = "macos")]
    if matches!(loop_outcome, LoopOutcome::StartFailed) {
        return Err(ProcessError::with_notice(
            ProcessFailure::StartFailed,
            fallback_notice,
        ));
    }
    if matches!(loop_outcome, LoopOutcome::WaitFailed) {
        return Err(ProcessError::with_notice(
            ProcessFailure::WaitFailed,
            fallback_notice,
        ));
    }

    let finish = match loop_outcome {
        LoopOutcome::Early(f) => f,
        #[cfg(target_os = "macos")]
        LoopOutcome::CliExited(0) => Finish::Completed,
        #[cfg(target_os = "macos")]
        LoopOutcome::CliExited(code) => Finish::ExitFailure(code),
        LoopOutcome::ScannedExited => match scanned_status {
            Some(status) => match status.code() {
                Some(0) => Finish::Completed,
                Some(code) => Finish::ExitFailure(code.cast_unsigned()),
                None => Finish::ExitFailure(
                    status
                        .signal()
                        .map(|sig| 128 + sig.cast_unsigned())
                        .unwrap_or(128),
                ),
            },
            None => Finish::ExitFailure(128),
        },
        #[cfg(target_os = "macos")]
        LoopOutcome::StartFailed => unreachable!(),
        LoopOutcome::WaitFailed => unreachable!(),
    };
    let finish = if !input.confirmed() && !matches!(finish, Finish::TimedOut | Finish::Cancelled) {
        Finish::AutoUnavailable
    } else {
        finish
    };
    if finish == Finish::AutoUnavailable
        && let Some(notify) = options.on_launched
    {
        notify(Err(AgentError::AutoUnavailable));
    }
    if !input.wrote() && finish == Finish::Completed {
        return Err(ProcessError::with_notice(
            ProcessFailure::PipeFailed,
            fallback_notice,
        ));
    }
    let mut collected = collector.lock().unwrap_or_else(|e| e.into_inner());
    if pipe_timed_out {
        collected.add_line(
            "[输出管道在结束时限内未关闭，已强制结束读取]".as_bytes(),
            false,
        );
    }
    Ok(ProcessResult {
        finish,
        output: collected.buffer.clone(),
        truncated: collected.truncated,
        children_reaped: children_reaped && !pipe_timed_out,
        pipe_timed_out,
        fallback_notice,
    })
}
