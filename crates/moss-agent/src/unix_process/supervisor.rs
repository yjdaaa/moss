//! macOS 隐藏看守入口（Scheme A）：由 `moss-desktop` 在 `main()` 首行进入，
//! 不初始化 Tauri、日志、数据库、单实例锁或配置；仅做控制管道校验、版本标记握手、
//! `posix_spawn` 启动目标 CLI、回传真实退出/信号状态并在 fd 9 保持存活至清理完成。

use super::{
    reap::{collect_protected_pids, snapshot_all},
    spawn_posix::{
        ResponsibilityApi, SpawnAttr, SpawnFileActions, reap_responsible_descendants, write_all_raw,
    },
};
use std::{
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

/// 当 MOSS 意外退出或崩溃（fd 9 出现 EOF）时，由看守主动按自身责任根回收全部存活后代，
/// 保证不会留下比原扫描方案更多的孤儿进程。
fn self_reap_on_parent_death(cli_pid: Option<libc::pid_t>) {
    let self_pid = unsafe { libc::getpid() };
    let all = snapshot_all();
    let (protected_pids, _) = collect_protected_pids(&all);
    if let Some(pid) = cli_pid
        && pid > 1
        && pid != self_pid
        && !protected_pids.contains(&pid)
    {
        unsafe {
            let _ = libc::kill(pid, libc::SIGKILL);
        }
    }
    if let Some(api) = ResponsibilityApi::resolve() {
        let _ = reap_responsible_descendants(
            api.get_responsible,
            self_pid,
            &protected_pids,
            SELF_REAP_DEADLINE,
            &|| true,
        );
    }
    if let Some(pid) = cli_pid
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

fn spawn_cli_posix(argv_c: &[CString]) -> Result<libc::pid_t, libc::c_int> {
    let mut attr = SpawnAttr::new().map_err(|_| libc::ENOMEM)?;
    let mut actions = SpawnFileActions::new().map_err(|_| libc::ENOMEM)?;
    let flags = (libc::POSIX_SPAWN_CLOEXEC_DEFAULT | libc::POSIX_SPAWN_SETSIGDEF) as libc::c_short;
    let mut sigdef: libc::sigset_t = 0;
    unsafe {
        libc::sigemptyset(&mut sigdef);
        libc::sigaddset(&mut sigdef, libc::SIGPIPE);
    }
    let setup_ok = unsafe {
        libc::posix_spawnattr_setflags(&mut attr.0, flags) == 0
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
            let n = unsafe { libc::kevent(kq, ptr::null(), 0, &mut out, 1, ptr::null()) };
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
    unsafe {
        let _ = libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    if !is_pipe_fd(EXIT_CODE_FD)
        || !is_pipe_fd(HOLD_OPEN_FD)
        || !is_open_fd(CLI_STDOUT_FD)
        || !is_open_fd(CLI_STDERR_FD)
        || !is_open_fd(CLI_STDIN_FD)
    {
        return 64;
    }
    if !write_all_raw(EXIT_CODE_FD, HANDSHAKE_READY_LINE.as_bytes()) {
        return 66;
    }
    let Some(argv_c) = read_launch_spec(HOLD_OPEN_FD) else {
        close_cli_stdio_fds();
        return 67;
    };

    let cli_pid = match spawn_cli_posix(&argv_c) {
        Ok(pid) => {
            close_cli_stdio_fds();
            pid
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
            self_reap_on_parent_death(Some(cli_pid));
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
            self_reap_on_parent_death(None);
            0
        }
    }
}
