//! macOS 基于系统“责任进程”（`responsibility_*`）的看守启动与全后代回收（Scheme A）。
//!
//! - 通过 `dlsym` 解析 `responsibility_spawnattrs_setdisclaim` / `responsibility_get_pid_responsible_for_pid`；
//! - 复用当前非苹果主程序 `moss-desktop` 的隐藏看守入口 `--moss-agent-supervisor` 作为责任根，
//!   避免 macOS 对 `/bin/sh` 等 Apple 平台二进制把第三方 CLI 提升为独立责任根；
//! - 启动前核对 `(dev, ino)` 与独立版本标记握手，异常/替换/握手失败立即终止并显式退回扫描；
//! - 运行期同步维护 `ProcessTreeTracker`，清理时以责任归属为主、扫描结果为并集，两边都连续 3 次查空才算完成。

#[cfg(test)]
use super::supervisor::TEST_SUPERVISOR_ENV;
#[cfg(not(test))]
use super::supervisor::{SUPERVISOR_PROTOCOL_TAG, read_exe_identity, startup_exe_identity};
use super::{
    ProcessFailure, REAP_DEADLINE,
    reap::{ProcStart, ProcessTreeTracker, collect_protected_pids, process_info, snapshot_all},
    spawn_posix::{
        DescendantReapStatus, ResponsibilityApi, SpawnAttr, SpawnFileActions, cstring_os,
        make_cloexec_pipe, open_devnull_cloexec, posix_spawn_file_actions_addchdir_np,
        reap_responsible_and_tracked_union, reap_suspended_pid, relocate_above, set_nonblocking,
        set_nosigpipe, write_all_raw,
    },
    supervisor::{
        CLI_STDERR_FD, CLI_STDIN_FD, CLI_STDOUT_FD, EXIT_CODE_FD, HANDSHAKE_READY_LINE,
        HOLD_OPEN_FD, MACOS_SUPERVISOR_FLAG, encode_launch_spec,
    },
    wait_exited_without_reaping,
};
use std::{
    collections::{BTreeMap, HashSet},
    ffi::CString,
    fs::File,
    io,
    os::fd::{AsRawFd, OwnedFd},
    path::{Path, PathBuf},
    ptr,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const SAFE_MIN_FD: libc::c_int = 10;
// 首次启动新签名的大体积可执行文件时 macOS AMFI 校验可能耗时 1～3 秒；热启动约 5 ms。
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_POLL_MS: libc::c_int = 20;
const MAX_CONTROL_BUF_BYTES: usize = 256;

#[cfg(any(test, feature = "test-fixtures"))]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) enum SupervisorOverride {
    #[default]
    Default,
    DesktopHiddenEntry {
        exe: PathBuf,
        protocol_tag: String,
    },
    #[cfg(test)]
    DlsymMissing,
    #[cfg(test)]
    SetDisclaimFailed,
    #[cfg(test)]
    RootNotResponsible,
    #[cfg(test)]
    PathMissing,
    #[cfg(test)]
    ExeIdentityMismatch,
}

/// 挂起看守的 RAII 兜底守卫：`posix_spawn` 一成功即建立，任何提前返回或 panic 都会立即终止并回收。
struct SuspendedGuard(Option<libc::pid_t>);
impl SuspendedGuard {
    fn disarm(&mut self) -> libc::pid_t {
        self.0.take().unwrap_or(0)
    }
}
impl Drop for SuspendedGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.0.take() {
            reap_suspended_pid(pid);
        }
    }
}

pub(super) struct SupervisedPipes {
    pub stdin: File,
    pub stdout: File,
    pub stderr: File,
}

pub(super) enum SpawnOutcome {
    Spawned(ResponsibleSupervisor, SupervisedPipes),
    Cancelled,
    Fallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExitPoll {
    Running,
    CliExited(u32),
    CliSignaled(u32),
    CliSpawnFailed,
    SupervisorDiedExternally,
}

pub(super) struct ReapOutcome {
    pub children_reaped: bool,
    pub used_fallback: bool,
}

pub(super) struct ResponsibleSupervisor {
    api: ResponsibilityApi,
    sup_pid: libc::pid_t,
    sup_start: Option<ProcStart>,
    protected_pids: HashSet<libc::pid_t>,
    tracker: ProcessTreeTracker,
    exit_read: OwnedFd,
    exit_buf: Vec<u8>,
    terminal_exit: Option<ExitPoll>,
    hold_write: Option<OwnedFd>,
    reaped: bool,
}

impl ResponsibleSupervisor {
    #[cfg(test)]
    pub(super) fn sup_pid(&self) -> libc::pid_t {
        self.sup_pid
    }

    #[cfg(test)]
    pub(super) fn drop_hold_pipe_without_reaping(&mut self) {
        self.hold_write.take();
    }

    pub(super) fn refresh_tracker(&mut self) {
        let _ = self.drain_control_lines();
        self.tracker.refresh();
    }

    fn drain_exit_pipe(&mut self) -> Result<bool, ProcessFailure> {
        let mut buf = [0u8; 64];
        loop {
            let n = unsafe {
                libc::read(
                    self.exit_read.as_raw_fd(),
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                )
            };
            if n > 0 {
                let take =
                    (n as usize).min(MAX_CONTROL_BUF_BYTES.saturating_sub(self.exit_buf.len()));
                self.exit_buf.extend_from_slice(&buf[..take]);
                if self.exit_buf.len() >= MAX_CONTROL_BUF_BYTES {
                    return Ok(false);
                }
            } else if n == 0 {
                return Ok(true);
            } else {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                if err.kind() == io::ErrorKind::WouldBlock {
                    return Ok(false);
                }
                return Err(ProcessFailure::WaitFailed);
            }
        }
    }

    fn consume_control_lines(&mut self) {
        while let Some(pos) = self.exit_buf.iter().position(|&b| b == b'\n') {
            let raw = self.exit_buf.drain(..=pos).collect::<Vec<u8>>();
            let Ok(text) = std::str::from_utf8(&raw[..raw.len().saturating_sub(1)]) else {
                self.terminal_exit
                    .get_or_insert(ExitPoll::SupervisorDiedExternally);
                continue;
            };
            let line = text.trim();
            if let Some(rest) = line.strip_prefix("CLI ") {
                let mut parts = rest.split_whitespace();
                if let (Some(pid), Some(sec), Some(sub)) =
                    (parts.next(), parts.next(), parts.next())
                    && let (Ok(pid), Ok(sec), Ok(sub)) = (
                        pid.parse::<libc::pid_t>(),
                        sec.parse::<i64>(),
                        sub.parse::<i64>(),
                    )
                {
                    self.tracker
                        .note_descendant(pid, ProcStart { sec, sub }, pid);
                }
                continue;
            }
            if self.terminal_exit.is_some() {
                continue;
            }
            self.terminal_exit = Some(if let Some(code) = line.strip_prefix("EXIT ") {
                code.trim()
                    .parse::<u32>()
                    .map(ExitPoll::CliExited)
                    .unwrap_or(ExitPoll::SupervisorDiedExternally)
            } else if let Some(sig) = line.strip_prefix("SIG ") {
                sig.trim()
                    .parse::<u32>()
                    .map(ExitPoll::CliSignaled)
                    .unwrap_or(ExitPoll::SupervisorDiedExternally)
            } else if line.starts_with("SPAWN_ERR ") {
                ExitPoll::CliSpawnFailed
            } else {
                ExitPoll::SupervisorDiedExternally
            });
        }
    }

    fn drain_control_lines(&mut self) -> Result<bool, ProcessFailure> {
        let eof = self.drain_exit_pipe()?;
        self.consume_control_lines();
        Ok(eof)
    }

    pub(super) fn poll_exit(&mut self) -> Result<ExitPoll, ProcessFailure> {
        let eof = self.drain_control_lines()?;
        if let Some(status) = self.terminal_exit {
            return Ok(status);
        }
        if eof {
            return Ok(ExitPoll::SupervisorDiedExternally);
        }
        match wait_exited_without_reaping(self.sup_pid, true) {
            Ok(true) => {
                let _ = self.drain_control_lines();
                Ok(self
                    .terminal_exit
                    .unwrap_or(ExitPoll::SupervisorDiedExternally))
            }
            Ok(false) => Ok(ExitPoll::Running),
            Err(_) => Ok(ExitPoll::SupervisorDiedExternally),
        }
    }

    fn supervisor_matches_and_alive(&self) -> bool {
        if self.sup_pid <= 1 || self.protected_pids.contains(&self.sup_pid) {
            return false;
        }
        let Some(live) = process_info(self.sup_pid) else {
            return false;
        };
        !live.is_zombie && self.sup_start.is_none_or(|start| live.start == start)
    }

    fn kill_and_wait_supervisor(&mut self) -> bool {
        self.hold_write.take();
        if self.supervisor_matches_and_alive() {
            unsafe {
                let _ = libc::kill(self.sup_pid, libc::SIGKILL);
            }
        }
        let started = Instant::now();
        let mut status: libc::c_int = 0;
        while started.elapsed() < REAP_DEADLINE {
            let rc = unsafe { libc::waitpid(self.sup_pid, &mut status, libc::WNOHANG) };
            if rc == self.sup_pid
                || (rc < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD))
            {
                return true;
            }
            if self.supervisor_matches_and_alive() {
                unsafe {
                    let _ = libc::kill(self.sup_pid, libc::SIGKILL);
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn fallback_reap(&mut self) -> ReapOutcome {
        let _ = self.drain_control_lines();
        self.hold_write.take();
        let reaped = self.tracker.reap_raw_pid();
        self.reaped = true;
        ReapOutcome {
            children_reaped: reaped,
            used_fallback: true,
        }
    }

    pub(super) fn reap(&mut self) -> ReapOutcome {
        if self.reaped {
            return ReapOutcome {
                children_reaped: true,
                used_fallback: false,
            };
        }
        let _ = self.drain_control_lines();
        if !self.supervisor_matches_and_alive()
            || unsafe { libc::kill(self.sup_pid, libc::SIGSTOP) } != 0
        {
            return self.fallback_reap();
        }
        let sup_pid = self.sup_pid;
        let sup_start = self.sup_start;
        let protected = &self.protected_pids;
        let status = reap_responsible_and_tracked_union(
            self.api.get_responsible,
            sup_pid,
            protected,
            &mut self.tracker,
            REAP_DEADLINE,
            &|| {
                if sup_pid <= 1 || protected.contains(&sup_pid) {
                    return false;
                }
                process_info(sup_pid).is_some_and(|live| {
                    !live.is_zombie && sup_start.is_none_or(|s| live.start == s)
                })
            },
        );
        if matches!(status, DescendantReapStatus::RootLost) {
            return self.fallback_reap();
        }
        let descendants_reaped = matches!(status, DescendantReapStatus::Clean);
        let sup_reaped = self.kill_and_wait_supervisor();
        self.tracker.mark_all_reaped();
        self.reaped = true;
        ReapOutcome {
            children_reaped: descendants_reaped && sup_reaped,
            used_fallback: false,
        }
    }
}

impl Drop for ResponsibleSupervisor {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = self.reap();
        }
    }
}

enum ResolvedSupervisor {
    DesktopHidden {
        exe: PathBuf,
        protocol_tag: String,
    },
    #[cfg(test)]
    TestBinary {
        exe: PathBuf,
    },
}

fn resolve_supervisor_target(
    #[cfg(any(test, feature = "test-fixtures"))] override_cfg: &SupervisorOverride,
) -> Option<ResolvedSupervisor> {
    #[cfg(any(test, feature = "test-fixtures"))]
    match override_cfg {
        SupervisorOverride::DesktopHiddenEntry { exe, protocol_tag } => {
            return (exe.is_absolute() && exe.is_file()).then(|| {
                ResolvedSupervisor::DesktopHidden {
                    exe: exe.clone(),
                    protocol_tag: protocol_tag.clone(),
                }
            });
        }
        #[cfg(test)]
        SupervisorOverride::PathMissing | SupervisorOverride::ExeIdentityMismatch => return None,
        #[cfg(test)]
        SupervisorOverride::DlsymMissing
        | SupervisorOverride::SetDisclaimFailed
        | SupervisorOverride::RootNotResponsible => {}
        SupervisorOverride::Default => {}
    }

    #[cfg(test)]
    {
        let exe = std::env::current_exe().ok()?;
        (exe.is_absolute() && exe.is_file()).then_some(ResolvedSupervisor::TestBinary { exe })
    }
    #[cfg(not(test))]
    {
        let startup = startup_exe_identity()?;
        let live_path = std::env::current_exe().ok()?;
        if live_path != startup.path {
            return None;
        }
        let live_id = read_exe_identity(&startup.path)?;
        if live_id.dev != startup.dev || live_id.ino != startup.ino {
            return None;
        }
        Some(ResolvedSupervisor::DesktopHidden {
            exe: startup.path.clone(),
            protocol_tag: SUPERVISOR_PROTOCOL_TAG.to_owned(),
        })
    }
}

enum HandshakeResult {
    Ready,
    Cancelled,
    Failed,
}

fn wait_for_handshake(
    sup: &mut ResponsibleSupervisor,
    alive: &dyn Fn(bool) -> bool,
    cancel: &AtomicBool,
) -> HandshakeResult {
    let expected = HANDSHAKE_READY_LINE.as_bytes();
    let started = Instant::now();
    while started.elapsed() < HANDSHAKE_TIMEOUT {
        if cancel.load(Ordering::Acquire) || !alive(true) {
            return HandshakeResult::Cancelled;
        }
        let mut pfd = libc::pollfd {
            fd: sup.exit_read.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let remaining_ms = HANDSHAKE_TIMEOUT
            .saturating_sub(started.elapsed())
            .as_millis()
            .min(HANDSHAKE_POLL_MS as u128) as libc::c_int;
        let prc = unsafe { libc::poll(&mut pfd, 1, remaining_ms.max(1)) };
        if prc < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        let Ok(eof) = sup.drain_exit_pipe() else {
            return HandshakeResult::Failed;
        };
        if let Some(pos) = sup.exit_buf.iter().position(|&b| b == b'\n') {
            let matched = &sup.exit_buf[..=pos] == expected;
            sup.exit_buf.drain(..=pos);
            return if matched {
                HandshakeResult::Ready
            } else {
                HandshakeResult::Failed
            };
        }
        if eof || matches!(wait_exited_without_reaping(sup.sup_pid, true), Ok(true)) {
            return HandshakeResult::Failed;
        }
    }
    HandshakeResult::Failed
}

pub(super) fn spawn_supervised(
    executable: &Path,
    args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    alive: &dyn Fn(bool) -> bool,
    cancel: &AtomicBool,
    #[cfg(any(test, feature = "test-fixtures"))] override_cfg: &SupervisorOverride,
) -> Result<SpawnOutcome, ProcessFailure> {
    #[cfg(test)]
    if matches!(override_cfg, SupervisorOverride::DlsymMissing) {
        return Ok(SpawnOutcome::Fallback);
    }
    let Some(api) = ResponsibilityApi::resolve() else {
        return Ok(SpawnOutcome::Fallback);
    };
    let Some(target) = resolve_supervisor_target(
        #[cfg(any(test, feature = "test-fixtures"))]
        override_cfg,
    ) else {
        return Ok(SpawnOutcome::Fallback);
    };
    let Some(launch_spec) = encode_launch_spec(executable, args) else {
        return Err(ProcessFailure::InvalidInput);
    };

    let (stdin_read, stdin_write) = make_cloexec_pipe()?;
    let (stdout_read, stdout_write) = make_cloexec_pipe()?;
    let (stderr_read, stderr_write) = make_cloexec_pipe()?;
    let (exit_read, exit_write) = make_cloexec_pipe()?;
    let (hold_read, hold_write) = make_cloexec_pipe()?;
    let devnull = open_devnull_cloexec()?;

    // 把全部子端 fd 挪到 >= 10，杜绝与目标 fd {0,1,2,5,6,7,8,9} 冲突覆盖。
    let devnull = relocate_above(devnull, SAFE_MIN_FD)?;
    let stdin_read = relocate_above(stdin_read, SAFE_MIN_FD)?;
    let stdout_write = relocate_above(stdout_write, SAFE_MIN_FD)?;
    let stderr_write = relocate_above(stderr_write, SAFE_MIN_FD)?;
    let exit_write = relocate_above(exit_write, SAFE_MIN_FD)?;
    let hold_read = relocate_above(hold_read, SAFE_MIN_FD)?;

    set_nonblocking(exit_read.as_raw_fd())?;
    set_nosigpipe(hold_write.as_raw_fd());

    let mut attr = SpawnAttr::new()?;
    let flags = (libc::POSIX_SPAWN_SETPGROUP
        | libc::POSIX_SPAWN_CLOEXEC_DEFAULT
        | libc::POSIX_SPAWN_START_SUSPENDED
        | libc::POSIX_SPAWN_SETSIGDEF) as libc::c_short;
    if unsafe { libc::posix_spawnattr_setflags(&mut attr.0, flags) } != 0
        || unsafe { libc::posix_spawnattr_setpgroup(&mut attr.0, 0) } != 0
    {
        return Err(ProcessFailure::StartFailed);
    }
    let mut sigdef: libc::sigset_t = 0;
    unsafe {
        libc::sigemptyset(&mut sigdef);
        libc::sigaddset(&mut sigdef, libc::SIGPIPE);
    }
    if unsafe { libc::posix_spawnattr_setsigdefault(&mut attr.0, &sigdef) } != 0 {
        return Err(ProcessFailure::StartFailed);
    }
    #[cfg(test)]
    if matches!(override_cfg, SupervisorOverride::SetDisclaimFailed) {
        return Ok(SpawnOutcome::Fallback);
    }
    if unsafe { (api.set_disclaim)(&mut attr.0, 1) } != 0 {
        return Ok(SpawnOutcome::Fallback);
    }

    let mut actions = SpawnFileActions::new()?;
    let cwd_c = cstring_os(cwd.as_os_str())?;
    if unsafe { posix_spawn_file_actions_addchdir_np(&mut actions.0, cwd_c.as_ptr()) } != 0 {
        return Err(ProcessFailure::StartFailed);
    }
    for (src, dst) in [
        (devnull.as_raw_fd(), libc::STDIN_FILENO),
        (devnull.as_raw_fd(), libc::STDOUT_FILENO),
        (devnull.as_raw_fd(), libc::STDERR_FILENO),
        (stdout_write.as_raw_fd(), CLI_STDOUT_FD),
        (stderr_write.as_raw_fd(), CLI_STDERR_FD),
        (stdin_read.as_raw_fd(), CLI_STDIN_FD),
        (exit_write.as_raw_fd(), EXIT_CODE_FD),
        (hold_read.as_raw_fd(), HOLD_OPEN_FD),
    ] {
        if unsafe { libc::posix_spawn_file_actions_adddup2(&mut actions.0, src, dst) } != 0 {
            return Err(ProcessFailure::PipeFailed);
        }
    }

    let (sup_exe_c, argv_c, inject_test_env) = match &target {
        ResolvedSupervisor::DesktopHidden { exe, protocol_tag } => {
            let exe_c = cstring_os(exe.as_os_str())?;
            let argv = vec![
                exe_c.clone(),
                CString::new(MACOS_SUPERVISOR_FLAG).map_err(|_| ProcessFailure::InvalidInput)?,
                CString::new(protocol_tag.as_str()).map_err(|_| ProcessFailure::InvalidInput)?,
            ];
            (exe_c, argv, false)
        }
        #[cfg(test)]
        ResolvedSupervisor::TestBinary { exe } => {
            let exe_c = cstring_os(exe.as_os_str())?;
            let argv = vec![
                exe_c.clone(),
                CString::new("--exact").map_err(|_| ProcessFailure::InvalidInput)?,
                CString::new("unix_process::responsible::macos_supervisor_test_entry")
                    .map_err(|_| ProcessFailure::InvalidInput)?,
                CString::new("--nocapture").map_err(|_| ProcessFailure::InvalidInput)?,
            ];
            (exe_c, argv, true)
        }
    };
    let mut argv_ptrs: Vec<*mut libc::c_char> = argv_c
        .iter()
        .map(|s| s.as_ptr() as *mut libc::c_char)
        .collect();
    argv_ptrs.push(ptr::null_mut());

    let mut env_c = Vec::with_capacity(env.len() + usize::from(inject_test_env));
    for (key, value) in env {
        env_c.push(
            CString::new(format!("{key}={value}")).map_err(|_| ProcessFailure::InvalidInput)?,
        );
    }
    #[cfg(test)]
    if inject_test_env {
        env_c.push(
            CString::new(format!("{TEST_SUPERVISOR_ENV}=1"))
                .map_err(|_| ProcessFailure::InvalidInput)?,
        );
    }
    let mut env_ptrs: Vec<*mut libc::c_char> = env_c
        .iter()
        .map(|s| s.as_ptr() as *mut libc::c_char)
        .collect();
    env_ptrs.push(ptr::null_mut());

    if cancel.load(Ordering::Acquire) || !alive(true) {
        return Err(ProcessFailure::InvalidInput);
    }

    let mut sup_pid: libc::pid_t = 0;
    let spawn_rc = unsafe {
        libc::posix_spawn(
            &mut sup_pid,
            sup_exe_c.as_ptr(),
            &actions.0,
            &attr.0,
            argv_ptrs.as_ptr(),
            env_ptrs.as_ptr(),
        )
    };
    drop((
        devnull,
        stdin_read,
        stdout_write,
        stderr_write,
        exit_write,
        hold_read,
    ));

    if spawn_rc != 0 || sup_pid <= 1 {
        return Ok(SpawnOutcome::Fallback);
    }
    // posix_spawn 成功后立刻挂载 RAII 保护对象：后续任意提前返回或 panic 都会立刻清理挂起看守。
    let mut suspended = SuspendedGuard(Some(sup_pid));

    let all = snapshot_all();
    let (protected_pids, _) = collect_protected_pids(&all);
    if protected_pids.contains(&sup_pid) {
        return Err(ProcessFailure::StartFailed);
    }
    let sup_start = process_info(sup_pid).map(|p| p.start);
    let responsible = unsafe { (api.get_responsible)(sup_pid) };
    #[cfg(test)]
    let responsible = if matches!(override_cfg, SupervisorOverride::RootNotResponsible) {
        0
    } else {
        responsible
    };
    if responsible != sup_pid {
        return Ok(SpawnOutcome::Fallback);
    }
    if cancel.load(Ordering::Acquire) || !alive(true) {
        return Ok(SpawnOutcome::Cancelled);
    }

    let tracker = ProcessTreeTracker::new(sup_pid);
    let sup_pid = suspended.disarm();
    let mut supervisor = ResponsibleSupervisor {
        api,
        sup_pid,
        sup_start,
        protected_pids,
        tracker,
        exit_read,
        exit_buf: Vec::with_capacity(MAX_CONTROL_BUF_BYTES),
        terminal_exit: None,
        hold_write: Some(hold_write),
        reaped: false,
    };

    if unsafe { libc::kill(sup_pid, libc::SIGCONT) } != 0 {
        drop(supervisor);
        return Ok(SpawnOutcome::Fallback);
    }

    match wait_for_handshake(&mut supervisor, alive, cancel) {
        HandshakeResult::Ready => {}
        HandshakeResult::Cancelled => {
            drop(supervisor);
            return Ok(SpawnOutcome::Cancelled);
        }
        HandshakeResult::Failed => {
            drop(supervisor);
            return Ok(SpawnOutcome::Fallback);
        }
    }

    if cancel.load(Ordering::Acquire) || !alive(true) {
        drop(supervisor);
        return Ok(SpawnOutcome::Cancelled);
    }
    let Some(hold_fd) = supervisor.hold_write.as_ref().map(AsRawFd::as_raw_fd) else {
        drop(supervisor);
        return Ok(SpawnOutcome::Fallback);
    };
    if !write_all_raw(hold_fd, &launch_spec) {
        drop(supervisor);
        return Ok(SpawnOutcome::Fallback);
    }

    Ok(SpawnOutcome::Spawned(
        supervisor,
        SupervisedPipes {
            stdin: File::from(stdin_write),
            stdout: File::from(stdout_read),
            stderr: File::from(stderr_read),
        },
    ))
}

#[cfg(test)]
#[test]
fn macos_supervisor_test_entry() {
    if std::env::var_os(TEST_SUPERVISOR_ENV).is_none() {
        return;
    }
    let code = super::supervisor::run_supervisor_core();
    unsafe { libc::_exit(code) };
}
