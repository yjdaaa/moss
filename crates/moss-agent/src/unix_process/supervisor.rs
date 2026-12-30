//! macOS 隐藏看守入口（Scheme A）：由 `moss-desktop` 在 `main()` 首行进入，
//! 不初始化 Tauri、日志、数据库、单实例锁或配置；仅做控制管道校验、父进程同可执行文件 `(dev, ino)`
//! 与启动时间核对、版本标记握手、`posix_spawn` 独立进程组启动目标 CLI、回传真实退出/信号状态，
//! 并在 fd 9 保持存活至清理完成（忽略 SIGHUP，MOSS 崩溃或退出时主动按责任归属与父链并集回收后代）。

use super::{
    reap::{ProcInfo, ProcStart, collect_protected_pids, process_info, snapshot_all},
    spawn_posix::{
        ResponsibilityApi, SpawnAttr, SpawnFileActions, reap_suspended_pid,
        signal_verified_targets, write_all_raw,
    },
};
use std::{
    collections::{HashMap, HashSet},
    ffi::{CString, OsStr},
    io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    ptr,
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

/// `moss-desktop` 隐藏看守入口参数（仅 macOS 编译并识别）。
pub const MACOS_SUPERVISOR_FLAG: &str = "--moss-agent-supervisor";
/// 看守进程独立协议版本标记：不绑定业务 semver，用于启动前握手确认二进制兼容。
pub(super) const SUPERVISOR_PROTOCOL_TAG: &str = "moss-agent-sup-v1";
pub(super) const HANDSHAKE_READY_LINE: &str = "READY moss-agent-sup-v1\n";

pub(super) const CLI_STDOUT_FD: libc::c_int = 5;
pub(super) const CLI_STDERR_FD: libc::c_int = 6;
pub(super) const CLI_STDIN_FD: libc::c_int = 7;
pub(super) const EXIT_CODE_FD: libc::c_int = 8;
pub(super) const HOLD_OPEN_FD: libc::c_int = 9;

const SPEC_MAGIC: [u8; 4] = *b"MSUP";
const MAX_SPEC_BYTES: usize = 64 * 1024;
const MAX_SPEC_ARGC: usize = 65; // executable + up to 64 args
const SELF_REAP_DEADLINE: Duration = Duration::from_secs(3);
const EMPTY_SCANS_REQUIRED: u8 = 3;

#[cfg(test)]
pub(super) const TEST_SUPERVISOR_ENV: &str = "MOSS_AGENT_SUPERVISOR_TEST";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ExeIdentity {
    pub path: PathBuf,
    pub dev: u64,
    pub ino: u64,
}

static STARTUP_EXE_IDENTITY: OnceLock<Option<ExeIdentity>> = OnceLock::new();

pub(super) fn read_exe_identity(path: &Path) -> Option<ExeIdentity> {
    let meta = std::fs::metadata(path).ok()?;
    meta.is_file().then(|| ExeIdentity {
        path: path.to_path_buf(),
        dev: meta.dev(),
        ino: meta.ino(),
    })
}

#[cfg(not(test))]
pub(super) fn startup_exe_identity() -> Option<&'static ExeIdentity> {
    STARTUP_EXE_IDENTITY.get().and_then(Option::as_ref)
}

fn record_startup_exe_identity() {
    let _ = STARTUP_EXE_IDENTITY.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        read_exe_identity(&exe)
    });
}

/// `moss-desktop` 在 `main()` 首行调用：
/// - 若以 `--moss-agent-supervisor` 启动，直接进入纯 POSIX 看守并在完成后以 `_exit` 退出，
///   永不初始化 Tauri、AppKit、日志、数据库、单实例锁或任何配置；
/// - 否则记录当前主程序可执行文件的 `(dev, ino)` 后立即返回，继续正常桌面启动。
pub fn maybe_run_macos_supervisor_and_exit() {
    let mut args = std::env::args_os();
    let _argv0 = args.next();
    let Some(first) = args.next() else {
        record_startup_exe_identity();
        return;
    };
    if first != OsStr::new(MACOS_SUPERVISOR_FLAG) {
        record_startup_exe_identity();
        return;
    }
    let second = args.next();
    let extra = args.next();
    if second.as_deref() != Some(OsStr::new(SUPERVISOR_PROTOCOL_TAG)) || extra.is_some() {
        // SAFETY: terminates immediately without running GUI/atexit handlers.
        unsafe { libc::_exit(65) };
    }
    let code = run_supervisor_core();
    // SAFETY: terminates immediately without running GUI/atexit handlers.
    unsafe { libc::_exit(code) };
}

struct VerifiedParent {
    ppid: libc::pid_t,
    start: ProcStart,
}

fn pid_exec_path(pid: libc::pid_t) -> Option<PathBuf> {
    if pid <= 1 {
        return None;
    }
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: proc_pidpath fills buf with NUL-terminated kernel vnode path and returns byte count.
    let rc = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if rc <= 0 || (rc as usize) >= buf.len() {
        return None;
    }
    buf.truncate(rc as usize);
    Some(PathBuf::from(OsStr::from_bytes(&buf)))
}

/// 握手前核对父进程与自身来自同一可执行文件 `(dev, ino)`，且父进程启动时间在核对前后未变；
/// 提高无关程序借 MOSS 隐藏入口执行命令的门槛（不依赖易复制的口令或环境变量）。
fn verify_parent_same_exe() -> Option<VerifiedParent> {
    let self_pid = unsafe { libc::getpid() };
    let ppid = unsafe { libc::getppid() };
    if ppid <= 1 || ppid == self_pid {
        return None;
    }
    let before = process_info(ppid)?;
    if before.is_zombie {
        return None;
    }
    let parent_path = pid_exec_path(ppid)?;
    let self_path = pid_exec_path(self_pid)?;
    let parent_id = read_exe_identity(&parent_path)?;
    let self_id = read_exe_identity(&self_path)?;
    if parent_id.dev != self_id.dev || parent_id.ino != self_id.ino {
        return None;
    }
    if unsafe { libc::getppid() } != ppid {
        return None;
    }
    let after = process_info(ppid)?;
    if after.is_zombie || after.start != before.start {
        return None;
    }
    Some(VerifiedParent {
        ppid,
        start: before.start,
    })
}

fn parent_still_verified(parent: &VerifiedParent) -> bool {
    let ppid = unsafe { libc::getppid() };
    ppid == parent.ppid
        && process_info(parent.ppid)
            .is_some_and(|live| !live.is_zombie && live.start == parent.start)
}

pub(super) fn encode_launch_spec(executable: &Path, args: &[String]) -> Option<Vec<u8>> {
    let argc = 1usize.checked_add(args.len())?;
    if argc > MAX_SPEC_ARGC {
        return None;
    }
    let mut body = Vec::new();
    body.extend_from_slice(&u32::try_from(argc).ok()?.to_be_bytes());
    let exe_bytes = executable.as_os_str().as_bytes();
    if exe_bytes.is_empty() || exe_bytes.contains(&0) {
        return None;
    }
    body.extend_from_slice(&u32::try_from(exe_bytes.len()).ok()?.to_be_bytes());
    body.extend_from_slice(exe_bytes);
    for arg in args {
        if arg.as_bytes().contains(&0) {
            return None;
        }
        body.extend_from_slice(&u32::try_from(arg.len()).ok()?.to_be_bytes());
        body.extend_from_slice(arg.as_bytes());
    }
    if body.is_empty() || body.len() > MAX_SPEC_BYTES {
        return None;
    }
    let mut frame = Vec::with_capacity(8 + body.len());
    frame.extend_from_slice(&SPEC_MAGIC);
    frame.extend_from_slice(&u32::try_from(body.len()).ok()?.to_be_bytes());
    frame.extend_from_slice(&body);
    Some(frame)
}

fn decode_launch_spec(body: &[u8]) -> Option<Vec<CString>> {
    if body.len() < 4 {
        return None;
    }
    let argc = u32::from_be_bytes(body[0..4].try_into().ok()?) as usize;
    if argc == 0 || argc > MAX_SPEC_ARGC {
        return None;
    }
    let mut pos = 4usize;
    let mut out = Vec::with_capacity(argc);
    for idx in 0..argc {
        let len_end = pos.checked_add(4)?;
        if len_end > body.len() {
            return None;
        }
        let len = u32::from_be_bytes(body[pos..len_end].try_into().ok()?) as usize;
        pos = len_end;
        let item_end = pos.checked_add(len)?;
        if item_end > body.len() {
            return None;
        }
        let slice = &body[pos..item_end];
        if idx == 0 && slice.is_empty() {
            return None;
        }
        out.push(CString::new(slice).ok()?);
        pos = item_end;
    }
    (pos == body.len()).then_some(out)
}

fn is_pipe_fd(fd: libc::c_int) -> bool {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    unsafe { libc::fstat(fd, &mut st) == 0 && (st.st_mode & libc::S_IFMT) == libc::S_IFIFO }
}

fn is_open_fd(fd: libc::c_int) -> bool {
    unsafe { libc::fcntl(fd, libc::F_GETFD) >= 0 }
}

fn read_exact_fd(fd: libc::c_int, mut buf: &mut [u8]) -> bool {
    while !buf.is_empty() {
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n > 0 {
            buf = &mut buf[n as usize..];
        } else if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        } else {
            return false;
        }
    }
    true
}

fn read_launch_spec(fd: libc::c_int) -> Option<Vec<CString>> {
    let mut header = [0u8; 8];
    if !read_exact_fd(fd, &mut header) || header[0..4] != SPEC_MAGIC {
        return None;
    }
    let body_len = u32::from_be_bytes(header[4..8].try_into().ok()?) as usize;
    if body_len == 0 || body_len > MAX_SPEC_BYTES {
        return None;
    }
    let mut body = vec![0u8; body_len];
    read_exact_fd(fd, &mut body).then(|| decode_launch_spec(&body))?
}

fn close_cli_stdio_fds() {
    unsafe {
        let _ = libc::close(CLI_STDOUT_FD);
        let _ = libc::close(CLI_STDERR_FD);
        let _ = libc::close(CLI_STDIN_FD);
    }
}

fn collect_self_reap_union(
    all: &[ProcInfo],
    self_pid: libc::pid_t,
    cli_pid: Option<(libc::pid_t, Option<ProcStart>)>,
    protected_pids: &HashSet<libc::pid_t>,
    api: Option<ResponsibilityApi>,
    known: &mut HashMap<libc::pid_t, ProcStart>,
    private_groups: &mut HashMap<libc::pid_t, ProcStart>,
    protected_pgids: &HashSet<libc::pid_t>,
) -> HashMap<libc::pid_t, ProcStart> {
    let by_pid: HashMap<libc::pid_t, &ProcInfo> = all.iter().map(|p| (p.pid, p)).collect();
    known.retain(|pid, start| by_pid.get(pid).is_some_and(|info| info.start == *start));
    let occupied: HashSet<_> = all.iter().map(|p| p.pgid).collect();
    private_groups.retain(|group, birth| {
        occupied.contains(group)
            && by_pid
                .get(group)
                .is_none_or(|leader| leader.start == *birth && leader.pgid == *group)
    });
    if let Some((pid, Some(start))) = cli_pid
        && pid > 1
        && !protected_pids.contains(&pid)
    {
        if by_pid.get(&pid).is_some_and(|info| info.start == start) {
            known.insert(pid, start);
        }
        // CLI 被回收后编号可能分给无关进程组：组长仍在时必须是原来那个。
        if !protected_pgids.contains(&pid)
            && occupied.contains(&pid)
            && by_pid.get(&pid).is_none_or(|info| info.start == start)
        {
            private_groups.entry(pid).or_insert(start);
        }
    }
    if let Some(api) = api {
        for info in all {
            if info.pid <= 1
                || info.pid == self_pid
                || protected_pids.contains(&info.pid)
                || info.is_zombie
            {
                continue;
            }
            if unsafe { (api.get_responsible)(info.pid) } == self_pid {
                known.insert(info.pid, info.start);
                if info.pid == info.pgid && !protected_pgids.contains(&info.pgid) {
                    private_groups.insert(info.pid, info.start);
                }
            }
        }
    }
    loop {
        let mut added = false;
        for info in all {
            if info.pid <= 1
                || info.pid == self_pid
                || protected_pids.contains(&info.pid)
                || known.contains_key(&info.pid)
            {
                continue;
            }
            let matched = info.ppid == self_pid
                || known.contains_key(&info.ppid)
                || private_groups.contains_key(&info.pgid);
            if matched {
                known.insert(info.pid, info.start);
                if info.pid == info.pgid && !protected_pgids.contains(&info.pgid) {
                    private_groups.insert(info.pid, info.start);
                }
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    let mut targets = HashMap::new();
    for (&pid, &start) in known.iter() {
        if by_pid
            .get(&pid)
            .is_some_and(|info| !info.is_zombie && info.start == start)
        {
            targets.insert(pid, start);
        }
    }
    targets
}

/// 当 MOSS 意外退出或崩溃（含清理期被 SIGSTOP 后收到 SIGHUP+SIGCONT 与 fd 9 EOF）时，
/// 由看守主动按“责任归属 + 父链/私有组”并集回收全部存活后代，保证不残留孤儿进程。
fn self_reap_on_parent_death(cli_pid: Option<(libc::pid_t, Option<ProcStart>)>) {
    let self_pid = unsafe { libc::getpid() };
    let initial = snapshot_all();
    let (protected_pids, protected_pgids) = collect_protected_pids(&initial);
    let api = ResponsibilityApi::resolve();
    let mut known = HashMap::new();
    let mut private_groups = HashMap::new();
    let started = Instant::now();
    let mut empty = 0u8;
    loop {
        let all = snapshot_all();
        let targets = collect_self_reap_union(
            &all,
            self_pid,
            cli_pid,
            &protected_pids,
            api,
            &mut known,
            &mut private_groups,
            &protected_pgids,
        );
        if targets.is_empty() {
            empty += 1;
            if empty >= EMPTY_SCANS_REQUIRED {
                break;
            }
            thread::sleep(Duration::from_millis(15));
        } else {
            empty = 0;
            signal_verified_targets(&targets, &protected_pids, libc::SIGSTOP);
            signal_verified_targets(&targets, &protected_pids, libc::SIGKILL);
            if started.elapsed() >= SELF_REAP_DEADLINE {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
    if let Some((pid, _)) = cli_pid
        && pid > 1
    {
        let mut status: libc::c_int = 0;
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(1) {
            let rc = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
            if rc == pid
                || (rc < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD))
            {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn block_until_hold_eof() {
    let mut buf = [0u8; 64];
    loop {
        let n = unsafe { libc::read(HOLD_OPEN_FD, buf.as_mut_ptr().cast(), buf.len()) };
        if n == 0 || (n < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted) {
            return;
        }
    }
}

/// 以独立进程组（`POSIX_SPAWN_SETPGROUP`, `pgroup=0`）挂起创建 CLI，
/// 恢复 `SIGPIPE`/`SIGHUP` 为默认处理，CLI 侧自动关闭 fd 5~9。
fn spawn_cli_posix_suspended(argv_c: &[CString]) -> Result<libc::pid_t, libc::c_int> {
    let mut attr = SpawnAttr::new().map_err(|_| libc::ENOMEM)?;
    let mut actions = SpawnFileActions::new().map_err(|_| libc::ENOMEM)?;
    let flags = (libc::POSIX_SPAWN_SETPGROUP
        | libc::POSIX_SPAWN_CLOEXEC_DEFAULT
        | libc::POSIX_SPAWN_START_SUSPENDED
        | libc::POSIX_SPAWN_SETSIGDEF) as libc::c_short;
    let mut sigdef: libc::sigset_t = 0;
    unsafe {
        libc::sigemptyset(&mut sigdef);
        libc::sigaddset(&mut sigdef, libc::SIGPIPE);
        libc::sigaddset(&mut sigdef, libc::SIGHUP);
    }
    let setup_ok = unsafe {
        libc::posix_spawnattr_setflags(&mut attr.0, flags) == 0
            && libc::posix_spawnattr_setpgroup(&mut attr.0, 0) == 0
            && libc::posix_spawnattr_setsigdefault(&mut attr.0, &sigdef) == 0
            && libc::posix_spawn_file_actions_adddup2(
                &mut actions.0,
                CLI_STDIN_FD,
                libc::STDIN_FILENO,
            ) == 0
            && libc::posix_spawn_file_actions_adddup2(
                &mut actions.0,
                CLI_STDOUT_FD,
                libc::STDOUT_FILENO,
            ) == 0
            && libc::posix_spawn_file_actions_adddup2(
                &mut actions.0,
                CLI_STDERR_FD,
                libc::STDERR_FILENO,
            ) == 0
    };
    if !setup_ok {
        return Err(libc::EINVAL);
    }

    let mut argv_ptrs: Vec<*mut libc::c_char> = argv_c
        .iter()
        .map(|s| s.as_ptr() as *mut libc::c_char)
        .collect();
    argv_ptrs.push(ptr::null_mut());

    let mut env_c = Vec::new();
    for (k, v) in std::env::vars_os() {
        #[cfg(test)]
        if k == OsStr::new(TEST_SUPERVISOR_ENV) {
            continue;
        }
        let mut entry = Vec::with_capacity(k.len() + 1 + v.len());
        entry.extend_from_slice(k.as_bytes());
        entry.push(b'=');
        entry.extend_from_slice(v.as_bytes());
        if let Ok(cstr) = CString::new(entry) {
            env_c.push(cstr);
        }
    }
    let mut env_ptrs: Vec<*mut libc::c_char> = env_c
        .iter()
        .map(|s| s.as_ptr() as *mut libc::c_char)
        .collect();
    env_ptrs.push(ptr::null_mut());

    let mut cli_pid: libc::pid_t = 0;
    // SAFETY: posix_spawn avoids fork() and is safe even if another library initialized threads.
    let rc = unsafe {
        libc::posix_spawn(
            &mut cli_pid,
            argv_c[0].as_ptr(),
            &actions.0,
            &attr.0,
            argv_ptrs.as_ptr(),
            env_ptrs.as_ptr(),
        )
    };
    if rc != 0 || cli_pid <= 1 {
        return Err(if rc != 0 { rc } else { libc::EIO });
    }
    Ok(cli_pid)
}

enum WaitOutcome {
    CliExited(libc::c_int),
    ParentDied,
}

fn wait_for_supervisor_event(kq: libc::c_int, out: &mut libc::kevent) -> libc::c_int {
    // XNU 先发 NOTE_EXIT 再标记 SZOMB，单次通知被消费后 waitpid(WNOHANG)
    // 仍可能返回 0。定期回到 waitpid，期间 fd 9 的 EOF 仍可立即唤醒看守。
    let timeout = libc::timespec {
        tv_sec: 0,
        tv_nsec: 100_000_000,
    };
    unsafe { libc::kevent(kq, ptr::null(), 0, out, 1, &timeout) }
}

fn wait_cli_or_parent_eof(cli_pid: libc::pid_t) -> WaitOutcome {
    let kq = unsafe { libc::kqueue() };
    if kq >= 0 {
        let _ = unsafe { libc::fcntl(kq, libc::F_SETFD, libc::FD_CLOEXEC) };
        let ev_hold = libc::kevent {
            ident: HOLD_OPEN_FD as libc::uintptr_t,
            filter: libc::EVFILT_READ,
            flags: libc::EV_ADD | libc::EV_ENABLE,
            fflags: 0,
            data: 0,
            udata: ptr::null_mut(),
        };
        let _ = unsafe { libc::kevent(kq, &ev_hold, 1, ptr::null_mut(), 0, ptr::null()) };
        let ev_proc = libc::kevent {
            ident: cli_pid as libc::uintptr_t,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ENABLE | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: ptr::null_mut(),
        };
        let _ = unsafe { libc::kevent(kq, &ev_proc, 1, ptr::null_mut(), 0, ptr::null()) };

        let mut status: libc::c_int = 0;
        loop {
            let wrc = unsafe { libc::waitpid(cli_pid, &mut status, libc::WNOHANG) };
            if wrc == cli_pid {
                unsafe {
                    let _ = libc::close(kq);
                }
                return WaitOutcome::CliExited(status);
            }
            if wrc < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD) {
                unsafe {
                    let _ = libc::close(kq);
                }
                return WaitOutcome::CliExited(0);
            }
            let mut out: libc::kevent = unsafe { std::mem::zeroed() };
            let n = wait_for_supervisor_event(kq, &mut out);
            if n < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if n > 0 && out.filter == libc::EVFILT_READ && (out.flags & libc::EV_EOF) != 0 {
                let wrc2 = unsafe { libc::waitpid(cli_pid, &mut status, libc::WNOHANG) };
                unsafe {
                    let _ = libc::close(kq);
                }
                return if wrc2 == cli_pid {
                    WaitOutcome::CliExited(status)
                } else {
                    WaitOutcome::ParentDied
                };
            }
        }
        unsafe {
            let _ = libc::close(kq);
        }
    }

    let mut status: libc::c_int = 0;
    loop {
        let rc = unsafe { libc::waitpid(cli_pid, &mut status, 0) };
        if rc == cli_pid {
            return WaitOutcome::CliExited(status);
        }
        if rc < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return WaitOutcome::CliExited(0);
    }
}

/// 看守核心逻辑：生产 `moss-desktop` 隐藏入口与单测二进制内置入口共用同一份实现。
pub(super) fn run_supervisor_core() -> libc::c_int {
    // 忽略 SIGPIPE 与 SIGHUP：前者防止父进程先退时写 fd 8 异常终止，后者防止 MOSS 在看守处于
    // SIGSTOP 状态时崩溃导致内核发送孤儿停止组 SIGHUP 直接杀死看守而跳过后代清理。
    unsafe {
        let _ = libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        let _ = libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }
    if !is_pipe_fd(EXIT_CODE_FD)
        || !is_pipe_fd(HOLD_OPEN_FD)
        || !is_open_fd(CLI_STDOUT_FD)
        || !is_open_fd(CLI_STDERR_FD)
        || !is_open_fd(CLI_STDIN_FD)
    {
        return 64;
    }
    let Some(parent) = verify_parent_same_exe() else {
        close_cli_stdio_fds();
        return 68;
    };
    if !write_all_raw(EXIT_CODE_FD, HANDSHAKE_READY_LINE.as_bytes()) {
        close_cli_stdio_fds();
        return 66;
    }
    let Some(argv_c) = read_launch_spec(HOLD_OPEN_FD) else {
        close_cli_stdio_fds();
        return 67;
    };
    if !parent_still_verified(&parent) {
        close_cli_stdio_fds();
        return 69;
    }

    let (cli_pid, cli_start) = match spawn_cli_posix_suspended(&argv_c) {
        Ok(pid) => {
            close_cli_stdio_fds();
            let start = process_info(pid).map(|p| p.start);
            if let Some(st) = start {
                let msg = format!("CLI {} {} {}\n", pid, st.sec, st.sub);
                let _ = write_all_raw(EXIT_CODE_FD, msg.as_bytes());
            }
            if !parent_still_verified(&parent) {
                reap_suspended_pid(pid);
                return 69;
            }
            if unsafe { libc::kill(pid, libc::SIGCONT) } != 0 {
                reap_suspended_pid(pid);
                let msg = format!("SPAWN_ERR {}\n", libc::EIO);
                let _ = write_all_raw(EXIT_CODE_FD, msg.as_bytes());
                block_until_hold_eof();
                return 0;
            }
            (pid, start)
        }
        Err(errno) => {
            close_cli_stdio_fds();
            let msg = format!("SPAWN_ERR {errno}\n");
            let _ = write_all_raw(EXIT_CODE_FD, msg.as_bytes());
            block_until_hold_eof();
            return 0;
        }
    };

    match wait_cli_or_parent_eof(cli_pid) {
        WaitOutcome::ParentDied => {
            self_reap_on_parent_death(Some((cli_pid, cli_start)));
            1
        }
        WaitOutcome::CliExited(status) => {
            let line = if libc::WIFEXITED(status) {
                format!("EXIT {}\n", libc::WEXITSTATUS(status))
            } else if libc::WIFSIGNALED(status) {
                format!("SIG {}\n", libc::WTERMSIG(status))
            } else {
                "EXIT 128\n".to_owned()
            };
            if write_all_raw(EXIT_CODE_FD, line.as_bytes()) {
                block_until_hold_eof();
            }
            self_reap_on_parent_death(Some((cli_pid, cli_start)));
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consumed_exit_event_allows_waitpid_recheck_without_another_event() {
        // 用空队列重现一次性退出通知已被取走、父端仍保持连接的状态。
        let kq = unsafe { libc::kqueue() };
        assert!(kq >= 0, "{}", io::Error::last_os_error());
        let mut event = unsafe { std::mem::zeroed() };
        let n = wait_for_supervisor_event(kq, &mut event);
        unsafe { libc::close(kq) };
        assert_eq!(n, 0);
    }

    fn info(pid: libc::pid_t, ppid: libc::pid_t, pgid: libc::pid_t, sec: i64) -> ProcInfo {
        ProcInfo {
            pid,
            ppid,
            pgid,
            start: ProcStart { sec, sub: 0 },
            is_zombie: false,
        }
    }

    #[test]
    fn self_reap_keeps_orphans_of_cli_group_but_ignores_reused_cli_pid() {
        const CLI: libc::pid_t = 900_002;
        let cli = Some((CLI, Some(ProcStart { sec: 2, sub: 0 })));
        let collect = |all: &[ProcInfo]| {
            let (mut known, mut groups) = (HashMap::new(), HashMap::new());
            let mut targets = HashMap::new();
            for _ in 0..3 {
                targets = collect_self_reap_union(
                    all,
                    900_001,
                    cli,
                    &HashSet::new(),
                    None,
                    &mut known,
                    &mut groups,
                    &HashSet::new(),
                );
            }
            targets
        };
        let orphan = info(900_003, 1, CLI, 3);
        assert!(collect(&[orphan]).contains_key(&orphan.pid));
        let reused = info(CLI, 1, CLI, 9);
        let unrelated = info(900_004, CLI, CLI, 10);
        assert!(collect(&[reused, unrelated]).is_empty());
    }
}
