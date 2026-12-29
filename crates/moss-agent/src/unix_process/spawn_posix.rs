//! macOS `posix_spawn`、控制管道与 `responsibility_*` 共用底层原语。
//! 供父侧 `responsible.rs` 与看守子进程侧 `supervisor.rs` 复用，避免重复维护两套扫描与清理逻辑。

use super::{
    ProcessFailure, REAP_DEADLINE,
    reap::{ProcStart, ProcessTreeTracker, process_info, snapshot_all},
};
use std::{
    collections::{HashMap, HashSet},
    ffi::{CString, OsStr},
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    os::unix::ffi::OsStrExt,
    ptr, thread,
    time::{Duration, Instant},
};

const EMPTY_SCANS_REQUIRED: u8 = 3;
const CLEAN_SCAN_INTERVAL: Duration = Duration::from_millis(15);
const ACTIVE_SCAN_INTERVAL: Duration = Duration::from_millis(20);

pub(super) type SetDisclaimFn =
    unsafe extern "C" fn(*mut libc::posix_spawnattr_t, libc::c_int) -> libc::c_int;
pub(super) type GetResponsibleFn = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;

unsafe extern "C" {
    pub(super) fn posix_spawn_file_actions_addchdir_np(
        file_actions: *mut libc::posix_spawn_file_actions_t,
        path: *const libc::c_char,
    ) -> libc::c_int;
}

#[derive(Clone, Copy)]
pub(super) struct ResponsibilityApi {
    pub set_disclaim: SetDisclaimFn,
    pub get_responsible: GetResponsibleFn,
}

impl ResponsibilityApi {
    pub(super) fn resolve() -> Option<Self> {
        // SAFETY: RTLD_DEFAULT lookup for static symbol names with explicit null terminators.
        let set_ptr = unsafe {
            libc::dlsym(
                libc::RTLD_DEFAULT,
                c"responsibility_spawnattrs_setdisclaim".as_ptr(),
            )
        };
        let get_ptr = unsafe {
            libc::dlsym(
                libc::RTLD_DEFAULT,
                c"responsibility_get_pid_responsible_for_pid".as_ptr(),
            )
        };
        if set_ptr.is_null() || get_ptr.is_null() {
            return None;
        }
        // SAFETY: function pointers verified non-null and match macOS libSystem ABI.
        let set_disclaim: SetDisclaimFn = unsafe { std::mem::transmute(set_ptr) };
        let get_responsible: GetResponsibleFn = unsafe { std::mem::transmute(get_ptr) };
        Some(Self {
            set_disclaim,
            get_responsible,
        })
    }
}

pub(super) struct SpawnAttr(pub(super) libc::posix_spawnattr_t);
impl SpawnAttr {
    pub(super) fn new() -> Result<Self, ProcessFailure> {
        let mut raw: libc::posix_spawnattr_t = ptr::null_mut();
        // SAFETY: initializes opaque spawnattr handle.
        if unsafe { libc::posix_spawnattr_init(&mut raw) } != 0 {
            return Err(ProcessFailure::StartFailed);
        }
        Ok(Self(raw))
    }
}
impl Drop for SpawnAttr {
    fn drop(&mut self) {
        // SAFETY: destroys initialized spawnattr exactly once.
        unsafe {
            let _ = libc::posix_spawnattr_destroy(&mut self.0);
        }
    }
}

pub(super) struct SpawnFileActions(pub(super) libc::posix_spawn_file_actions_t);
impl SpawnFileActions {
    pub(super) fn new() -> Result<Self, ProcessFailure> {
        let mut raw: libc::posix_spawn_file_actions_t = ptr::null_mut();
        // SAFETY: initializes opaque file_actions handle.
        if unsafe { libc::posix_spawn_file_actions_init(&mut raw) } != 0 {
            return Err(ProcessFailure::StartFailed);
        }
        Ok(Self(raw))
    }
}
impl Drop for SpawnFileActions {
    fn drop(&mut self) {
        // SAFETY: destroys initialized file_actions exactly once.
        unsafe {
            let _ = libc::posix_spawn_file_actions_destroy(&mut self.0);
        }
    }
}

pub(super) fn make_cloexec_pipe() -> Result<(OwnedFd, OwnedFd), ProcessFailure> {
    let mut fds = [-1 as libc::c_int; 2];
    // SAFETY: valid 2-element fd array.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(ProcessFailure::PipeFailed);
    }
    // SAFETY: pipe succeeded and returned two freshly opened fds.
    let read_fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let write_fd = unsafe { OwnedFd::from_raw_fd(fds[1]) };
    for fd in [read_fd.as_raw_fd(), write_fd.as_raw_fd()] {
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(ProcessFailure::PipeFailed);
        }
    }
    Ok((read_fd, write_fd))
}

pub(super) fn relocate_above(fd: OwnedFd, min_fd: libc::c_int) -> Result<OwnedFd, ProcessFailure> {
    if fd.as_raw_fd() >= min_fd {
        return Ok(fd);
    }
    // SAFETY: valid open fd duplicated atomically with CLOEXEC above min_fd.
    let duped = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, min_fd) };
    if duped < 0 {
        return Err(ProcessFailure::PipeFailed);
    }
    // SAFETY: duped is a newly allocated owned fd.
    Ok(unsafe { OwnedFd::from_raw_fd(duped) })
}

pub(super) fn set_nonblocking(fd: libc::c_int) -> Result<(), ProcessFailure> {
    // SAFETY: valid owned fd.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(ProcessFailure::PipeFailed);
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(ProcessFailure::PipeFailed);
    }
    Ok(())
}

const F_SETNOSIGPIPE: libc::c_int = 73;

pub(super) fn set_nosigpipe(fd: libc::c_int) {
    // SAFETY: macOS <sys/fcntl.h> F_SETNOSIGPIPE (73) turns broken pipe writes into EPIPE instead of SIGPIPE.
    unsafe {
        let _ = libc::fcntl(fd, F_SETNOSIGPIPE, 1);
    }
}

pub(super) fn open_devnull_cloexec() -> Result<OwnedFd, ProcessFailure> {
    // SAFETY: static null-terminated path.
    let fd = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(ProcessFailure::PipeFailed);
    }
    // SAFETY: freshly opened owned fd.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

pub(super) fn cstring_os(s: &OsStr) -> Result<CString, ProcessFailure> {
    CString::new(s.as_bytes()).map_err(|_| ProcessFailure::InvalidInput)
}

pub(super) fn write_all_raw(fd: libc::c_int, mut bytes: &[u8]) -> bool {
    while !bytes.is_empty() {
        // SAFETY: valid open write fd and initialized slice.
        let n = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
        if n > 0 {
            bytes = &bytes[n as usize..];
        } else if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        } else {
            return false;
        }
    }
    true
}

pub(super) fn reap_suspended_pid(pid: libc::pid_t) {
    if pid <= 1 {
        return;
    }
    // SAFETY: pid is our own freshly spawned suspended child.
    unsafe {
        let _ = libc::kill(pid, libc::SIGKILL);
    }
    let started = Instant::now();
    let mut status: libc::c_int = 0;
    while started.elapsed() < REAP_DEADLINE {
        let rc = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if rc == pid || (rc < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD))
        {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn signal_verified_targets(
    targets: &HashMap<libc::pid_t, ProcStart>,
    protected_pids: &HashSet<libc::pid_t>,
    sig: libc::c_int,
) {
    for (&pid, &expected) in targets {
        if pid <= 1 || protected_pids.contains(&pid) {
            continue;
        }
        if let Some(live) = process_info(pid)
            && live.start == expected
            && !live.is_zombie
        {
            // SAFETY: pid verified against kernel start time and protected set right before signaling.
            unsafe {
                let _ = libc::kill(pid, sig);
            }
        }
    }
}

pub(super) enum DescendantReapStatus {
    Clean,
    TimedOut,
    RootLost,
}

/// 以责任进程归属为主、`ProcessTreeTracker`（父链与私有组）为并集反复回收存活后代，
/// 两边都连续 3 次查空才算完成；既覆盖瞬时退出的 `命令 &`/双重 fork，也覆盖主动 `setdisclaim` 脱离归属的后代。
pub(super) fn reap_responsible_and_tracked_union(
    get_responsible: GetResponsibleFn,
    root_pid: libc::pid_t,
    protected_pids: &HashSet<libc::pid_t>,
    tracker: &mut ProcessTreeTracker,
    deadline: Duration,
    root_still_alive: &dyn Fn() -> bool,
) -> DescendantReapStatus {
    let started = Instant::now();
    let mut empty_scans = 0u8;
    loop {
        if !root_still_alive() {
            return DescendantReapStatus::RootLost;
        }
        let all = snapshot_all();
        tracker.refresh_from(&all);
        let mut targets = HashMap::new();
        let mut fed_new = false;
        for info in &all {
            if info.pid <= 1
                || info.pid == root_pid
                || protected_pids.contains(&info.pid)
                || info.is_zombie
            {
                continue;
            }
            // SAFETY: read-only kernel responsibility query for existing pid.
            if unsafe { get_responsible(info.pid) } == root_pid {
                tracker.note_descendant(info.pid, info.start, info.pgid);
                targets.insert(info.pid, info.start);
                fed_new = true;
            }
        }
        if fed_new {
            tracker.refresh_from(&all);
        }
        for (pid, start) in tracker.collect_living_targets(&all) {
            if pid > 1 && pid != root_pid && !protected_pids.contains(&pid) {
                targets.entry(pid).or_insert(start);
            }
        }
        if targets.is_empty() {
            empty_scans += 1;
            if empty_scans >= EMPTY_SCANS_REQUIRED {
                return DescendantReapStatus::Clean;
            }
            thread::sleep(CLEAN_SCAN_INTERVAL);
        } else {
            empty_scans = 0;
            signal_verified_targets(&targets, protected_pids, libc::SIGSTOP);
            // 先冻结再补扫一次，防止主动 disclaim 的父进程在 SIGSTOP 前夕又派生新后代。
            let after_stop = snapshot_all();
            tracker.refresh_from(&after_stop);
            for (pid, start) in tracker.collect_living_targets(&after_stop) {
                if pid > 1 && pid != root_pid && !protected_pids.contains(&pid) {
                    targets.entry(pid).or_insert(start);
                }
            }
            signal_verified_targets(&targets, protected_pids, libc::SIGKILL);
            if started.elapsed() >= deadline {
                return DescendantReapStatus::TimedOut;
            }
            thread::sleep(ACTIVE_SCAN_INTERVAL);
        }
    }
}
