//! NV13 Unix / macOS process-lifetime harness.
//!
//! Spawns the CLI inside a dedicated session and process group (setsid),
//! tracks all descendant processes (including commands spawned in their own process group or
//! session), verifies kernel start time before signaling to avoid PID-reuse mis-kills, drains
//! `stdout`/`stderr` with bounded non-blocking `poll` so orphaned pipe holders never hang or
//! leak reader threads, and re-checks live authorization immediately before spawn and task
//! body delivery.

mod reap;
#[cfg(test)]
mod tests;

use super::{
    AgentError, MAX_RUN_SECONDS, RunOptions,
    cli_io::{Advance, Input, Output, drain_unix},
};
#[cfg(test)]
use super::{MAX_OUTPUT_BYTES, MAX_OUTPUT_LINE_BYTES};
use reap::ProcessTreeTracker;
use std::{
    collections::BTreeMap,
    io,
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProcessFailure {
    InvalidInput,
    StartFailed,
    PipeFailed,
    WaitFailed,
    ReadFailed,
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
) -> Result<ProcessResult, ProcessFailure> {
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
        return Err(ProcessFailure::InvalidInput);
    }
    validate_environment(env)?;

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

    // Re-check live authorization immediately after spawn before writing task stdin.
    if cancel.load(Ordering::Acquire) || !alive(true) {
        drop(child.stdin.take());
        let (_, children_reaped) = tracker.reap(&mut child, true);
        return Ok(ProcessResult {
            finish: Finish::Cancelled,
            output: String::new(),
            truncated: false,
            children_reaped,
            pipe_timed_out: false,
        });
    }

    let child_stdin = child.stdin.take().ok_or(ProcessFailure::PipeFailed)?;
    let child_stdout = child.stdout.take().ok_or(ProcessFailure::PipeFailed)?;
    let child_stderr = child.stderr.take().ok_or(ProcessFailure::PipeFailed)?;

    let collector = Arc::new(Mutex::new(Output::default()));
    let drain_stop_at: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    let out = Arc::clone(&collector);
    let err = Arc::clone(&collector);
    let mut input = Input::new(child_stdin, stdin, options.auto);
    let check = input.auto.clone();
    let out_progress = options.progress.clone();
    let err_progress = options.progress;
    let out_stop = Arc::clone(&drain_stop_at);
    let err_stop = Arc::clone(&drain_stop_at);
    let stdout =
        thread::spawn(move || drain_unix(child_stdout, check, out, out_progress, out_stop));
    let stderr = thread::spawn(move || drain_unix(child_stderr, None, err, err_progress, err_stop));

    let initialized = input.start().is_ok();
    let started = Instant::now();
    let deadline = timeout.min(Duration::from_secs(MAX_RUN_SECONDS));
    let mut wait_failed = false;

    let early_finish = loop {
        tracker.refresh();
        if cancel.load(Ordering::Acquire) || !alive(false) {
            break Some(Finish::Cancelled);
        }
        if !initialized {
            break Some(Finish::AutoUnavailable);
        }
        match input.advance(&|| !cancel.load(Ordering::Acquire) && alive(true)) {
            Advance::Continue => {}
            Advance::Sent => {
                if let Some(notify) = options.on_launched {
                    notify(Ok(()));
                }
            }
            Advance::WriteFailed => break Some(Finish::ExitFailure(1)),
            Advance::Cancelled => break Some(Finish::Cancelled),
            Advance::AutoUnavailable => break Some(Finish::AutoUnavailable),
        }
        if started.elapsed() >= deadline {
            break Some(Finish::TimedOut);
        }
        match wait_exited_without_reaping(tracker.pgid(), true) {
            Ok(true) => break None,
            Ok(false) => thread::sleep(POLL_INTERVAL),
            Err(_) => {
                wait_failed = true;
                break Some(Finish::Cancelled);
            }
        }
    };

    let (exit_status, children_reaped) = tracker.reap(&mut child, early_finish.is_some());
    input.abort_write();
    *drain_stop_at.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(Instant::now() + DRAIN_AFTER_EXIT_TIMEOUT);

    let read_out = stdout.join().map_err(|_| ProcessFailure::ReadFailed)?;
    let read_err = stderr.join().map_err(|_| ProcessFailure::ReadFailed)?;
    let out_timed_out = read_out.map_err(|_| ProcessFailure::ReadFailed)?;
    let err_timed_out = read_err.map_err(|_| ProcessFailure::ReadFailed)?;
    let pipe_timed_out = out_timed_out || err_timed_out;

    if wait_failed {
        return Err(ProcessFailure::WaitFailed);
    }

    let finish = match early_finish {
        Some(f) => f,
        None => match exit_status.and_then(|s| s.code()) {
            Some(0) => Finish::Completed,
            Some(code) => Finish::ExitFailure(code.cast_unsigned()),
            None => Finish::ExitFailure(128),
        },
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
        return Err(ProcessFailure::PipeFailed);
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
    })
}
