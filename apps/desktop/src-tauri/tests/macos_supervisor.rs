//! 真实 `moss-desktop` 二进制与同源父进程的 macOS 隐藏看守入口端到端集成测试（`harness = false`）：
//! 1. 直接针对真实编译出的 `moss-desktop`（`CARGO_BIN_EXE_moss-desktop`）验证：
//!    - 无有效控制管道（fd 8/9）退出 64、非法版本标记退出 65，不弹窗口、不碰运行目录锁；
//!    - 无关父进程（真实 `/usr/bin/python3` 及本测试二进制）即便接齐 fd 5~9 管道与合法参数，
//!      也会在写 READY 之前因父进程 `(dev, ino)` 不符被直接拒绝（退出 68、0 字节输出、0 命令执行）。
//! 2. 复制本测试二进制（其 `main()` 首行与 `apps/desktop/src-tauri/src/main.rs` 完全一致，调用
//!    `moss_agent::maybe_run_macos_supervisor_and_exit()`，不在正式构建里留任何测试后门）到临时
//!    `MOSS.app/Contents/MacOS/moss-desktop`（分别 ad-hoc 与 ad-hoc + hardened runtime 签名），
//!    由该签名二进制自身作为父进程执行：
//!    - 父进程 `(dev, ino)` 一致时的非苹果 CLI → `/bin/zsh` 立即退出 → 非苹果后台进程全回收，
//!      覆盖 0 / 42 / SIGKILL(137) / 取消、不注册前台 Dock 应用、`quick-update-desktop.sh` 排除、
//!      运行锁零触碰及版本标记不匹配后备；
//!    - 父进程在握手核对通过后立即退出时，看守在拉起 CLI 前二次复核失败（退出 69、0 命令执行）。

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    // 首行与 apps/desktop/src-tauri/src/main.rs 完全一致，零测试后门。
    moss_agent::maybe_run_macos_supervisor_and_exit();
    mac::run_all();
}

#[cfg(target_os = "macos")]
mod mac {
    use std::{
        collections::BTreeMap,
        io::{Read, Write},
        os::fd::{AsRawFd, FromRawFd, OwnedFd},
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
        process::{Command, Stdio},
        sync::atomic::AtomicBool,
        thread,
        time::{Duration, Instant},
    };

    const REAL_DESKTOP_BIN: &str = env!("CARGO_BIN_EXE_moss-desktop");
    const PROTOCOL_TAG: &str = "moss-agent-sup-v1";
    const MODE_PARENT_DRIVER: &str = "--test-parent-driver";
    const MODE_EXIT_AFTER_READY: &str = "--test-exit-after-ready";
    const MODE_NON_APPLE_CLI: &str = "--test-non-apple-cli";
    const MODE_NON_APPLE_BG: &str = "--test-non-apple-bg";

    fn shell_single_quote(s: &str) -> String {
        format!("'{}'", s.replace('\'', "'\\''"))
    }

    fn copy_and_sign_app_bundle(src: &Path, root: &Path, name: &str, hardened: bool) -> PathBuf {
        let macos_dir = root.join(name).join("Contents/MacOS");
        std::fs::create_dir_all(&macos_dir).unwrap();
        let dst = macos_dir.join("moss-desktop");
        std::fs::copy(src, &dst).unwrap();
        std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755)).unwrap();
        let plist = root.join(name).join("Contents/Info.plist");
        std::fs::write(
            &plist,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>moss-desktop</string>
  <key>CFBundleIdentifier</key><string>com.moss.laser.test</string>
  <key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
"#,
        )
        .unwrap();
        let mut sign = Command::new("/usr/bin/codesign");
        sign.args(["--force", "--sign", "-"]);
        if hardened {
            sign.args(["--options", "runtime"]);
        }
        let out = sign.arg(root.join(name)).output().unwrap();
        assert!(
            out.status.success(),
            "codesign failed (hardened={hardened}): {}",
            String::from_utf8_lossy(&out.stderr)
        );
        dst
    }

    fn pid_alive(pid: libc::pid_t) -> bool {
        if pid <= 1 {
            return false;
        }
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let ret = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            )
        };
        ret == size && info.pbi_status != libc::SZOMB
    }

    fn run_non_apple_bg() {
        let cwd = std::env::current_dir().unwrap();
        std::fs::write(cwd.join("bg.pid"), std::process::id().to_string()).unwrap();
        for _ in 0..160 {
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(cwd.join("bg.ticks"))
                .and_then(|mut f| f.write_all(b"x\n"));
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn run_non_apple_cli(mode: &str) {
        let cwd = std::env::current_dir().unwrap();
        let sup_pid = unsafe { libc::getppid() };
        std::fs::write(cwd.join("sup.pid"), sup_pid.to_string()).unwrap();
        let self_exe = std::env::current_exe().unwrap();
        let cmd = format!(
            "{} {MODE_NON_APPLE_BG} >/dev/null 2>&1 &",
            shell_single_quote(&self_exe.display().to_string())
        );
        assert!(
            Command::new("/bin/zsh")
                .args(["-c", &cmd])
                .current_dir(&cwd)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        );
        let wait = Instant::now();
        while wait.elapsed() < Duration::from_secs(5) && !cwd.join("bg.pid").exists() {
            thread::sleep(Duration::from_millis(10));
        }
        let sup_args = Command::new("/bin/ps")
            .args(["-p", &sup_pid.to_string(), "-o", "args="])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        std::fs::write(cwd.join("sup.args"), sup_args).unwrap();
        if let Ok(ls) = Command::new("/usr/bin/lsappinfo")
            .args([
                "info",
                "-only",
                "ApplicationType",
                "-pid",
                &sup_pid.to_string(),
            ])
            .output()
        {
            std::fs::write(cwd.join("sup.lsapp"), ls.stdout).unwrap();
        }
        std::fs::write(cwd.join("ready"), b"1").unwrap();
        match mode {
            "cli_zero" => unsafe { libc::_exit(0) },
            "cli_exit42" => unsafe { libc::_exit(42) },
            "cli_sigkill" => unsafe {
                let _ = libc::kill(libc::getpid(), libc::SIGKILL);
                thread::sleep(Duration::from_secs(2));
            },
            _ => thread::sleep(Duration::from_secs(8)),
        }
    }

    fn run_parent_driver(label: &str) {
        let sup_bin = std::env::current_exe().unwrap();
        let locked_runtime = tempfile::tempdir().unwrap();
        let _runtime_lock =
            laser_runtime::RuntimeRoot::resolve(Some(locked_runtime.path()), None).unwrap();

        for (mode, expected_code) in [
            ("cli_zero", 0),
            ("cli_exit42", 42),
            ("cli_sigkill", 128 + 9),
            ("cli_cancel", -1),
        ] {
            let work = tempfile::tempdir().unwrap();
            let cwd = work.path();
            let ready = cwd.join("ready");
            let env = BTreeMap::from([
                ("PATH".into(), "/usr/bin:/bin".into()),
                ("TMPDIR".into(), cwd.display().to_string()),
                ("HOME".into(), locked_runtime.path().display().to_string()),
            ]);
            let outcome = moss_agent::run_with_desktop_supervisor_for_test(
                &sup_bin,
                PROTOCOL_TAG,
                &sup_bin,
                &[MODE_NON_APPLE_CLI.to_owned(), mode.to_owned()],
                cwd,
                &env,
                b"",
                &|_| mode != "cli_cancel" || !ready.exists(),
                &AtomicBool::new(false),
                Duration::from_secs(10),
            )
            .unwrap_or_else(|e| panic!("{label}/{mode}: {e}"));

            assert!(ready.exists(), "{label}/{mode}: helper never ready");
            assert_eq!(outcome.finish_code, expected_code, "{label}/{mode}");
            assert!(
                outcome.children_reaped && !outcome.pipe_timed_out,
                "{label}/{mode}: children_reaped={}, pipe_timed_out={}",
                outcome.children_reaped,
                outcome.pipe_timed_out
            );
            assert_eq!(
                outcome.fallback_notice, None,
                "{label}/{mode}: 同源父进程应走责任进程主路径而非后备"
            );

            let bg_pid: libc::pid_t = std::fs::read_to_string(cwd.join("bg.pid"))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            assert!(
                !pid_alive(bg_pid),
                "{label}/{mode}: 后台非苹果进程 {bg_pid} 仍在存活"
            );
            let ticks_before = std::fs::read(cwd.join("bg.ticks")).unwrap_or_default();
            thread::sleep(Duration::from_millis(120));
            assert_eq!(
                ticks_before,
                std::fs::read(cwd.join("bg.ticks")).unwrap_or_default(),
                "{label}/{mode}: 后台进程在回收后继续写入"
            );

            let sup_pid: libc::pid_t = std::fs::read_to_string(cwd.join("sup.pid"))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            assert!(
                !pid_alive(sup_pid),
                "{label}/{mode}: 看守进程 {sup_pid} 未退出"
            );
            let sup_args = std::fs::read_to_string(cwd.join("sup.args")).unwrap_or_default();
            assert!(
                sup_args.contains(moss_agent::MACOS_SUPERVISOR_FLAG),
                "{label}/{mode}: 命令行应带隐藏看守标记供脚本过滤: {sup_args:?}"
            );
            let lsapp = std::fs::read_to_string(cwd.join("sup.lsapp")).unwrap_or_default();
            assert!(
                !lsapp.contains("Foreground"),
                "{label}/{mode}: 看守进程绝不能注册为前台 Dock 应用: {lsapp:?}"
            );
        }

        // 版本标记不匹配时走后备并带提示。
        let work = tempfile::tempdir().unwrap();
        let cwd = work.path();
        let env = BTreeMap::from([
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("TMPDIR".into(), cwd.display().to_string()),
        ]);
        let fallback = moss_agent::run_with_desktop_supervisor_for_test(
            &sup_bin,
            "moss-agent-sup-v999-mismatch",
            Path::new("/bin/sh"),
            &["-c".into(), "echo FALLBACK_OK".into()],
            cwd,
            &env,
            b"",
            &|_| true,
            &AtomicBool::new(false),
            Duration::from_secs(6),
        )
        .unwrap();
        assert_eq!(fallback.finish_code, 0);
        assert!(fallback.output.contains("FALLBACK_OK"));
        assert_eq!(fallback.fallback_notice, Some("个别后台命令可能停不掉"));
    }

    /// 中间同源父进程：启动看守并等待 READY 写回，写入看守 PID 后立即退出；
    /// 随后外层测试进程经保留的 fd 9 写端发送启动规格，验证看守在发现父进程已退出后拒绝执行 CLI。
    fn run_exit_after_ready_parent(pid_file: &Path) {
        let exe = std::env::current_exe().unwrap();
        let exe_c = std::ffi::CString::new(exe.as_os_str().as_encoded_bytes()).unwrap();
        let flag_c = std::ffi::CString::new(moss_agent::MACOS_SUPERVISOR_FLAG).unwrap();
        let tag_c = std::ffi::CString::new(PROTOCOL_TAG).unwrap();
        let argv = [
            exe_c.as_ptr() as *mut libc::c_char,
            flag_c.as_ptr() as *mut libc::c_char,
            tag_c.as_ptr() as *mut libc::c_char,
            std::ptr::null_mut(),
        ];
        let envp = [std::ptr::null_mut::<libc::c_char>()];
        let mut child_pid: libc::pid_t = 0;
        let rc = unsafe {
            libc::posix_spawn(
                &mut child_pid,
                exe_c.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                argv.as_ptr(),
                envp.as_ptr(),
            )
        };
        assert_eq!(rc, 0, "posix_spawn supervisor failed: {rc}");
        std::fs::write(pid_file, child_pid.to_string()).unwrap();
        // 等待看守向 fd 12（外层转发的 exit_read 镜像不需要这里读；外层在 READY 到后再通知我们退出）
        // 直接等待外层写 go-exit 文件后再退出，确保看守确实先通过了首次父进程核对并写出了 READY。
        let go_exit = pid_file.with_extension("go");
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) && !go_exit.exists() {
            thread::sleep(Duration::from_millis(10));
        }
        unsafe { libc::_exit(0) };
    }

    fn test_real_desktop_rejects_direct_and_unrelated_parents() {
        let isolated_home = tempfile::tempdir().unwrap();

        // 1. 合法标记但没有控制管道 fd 8 / 9：必须立即退出 64，不启动 Tauri 窗口或建锁。
        let started = Instant::now();
        let out = Command::new(REAL_DESKTOP_BIN)
            .args([moss_agent::MACOS_SUPERVISOR_FLAG, PROTOCOL_TAG])
            .env_clear()
            .env("HOME", isolated_home.path())
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "看守无管道拒绝不应卡住（实际 {:?}）",
            started.elapsed()
        );
        assert_eq!(out.status.code(), Some(64), "无有效控制管道必须退出 64");
        assert!(
            !isolated_home
                .path()
                .join("Library/Application Support/moss")
                .exists(),
            "看守入口绝不能初始化或创建 MOSS 运行目录与锁"
        );

        // 2. 非法版本标记或多余参数：必须立即退出 65。
        for args in [
            vec![moss_agent::MACOS_SUPERVISOR_FLAG],
            vec![moss_agent::MACOS_SUPERVISOR_FLAG, "wrong-tag"],
            vec![moss_agent::MACOS_SUPERVISOR_FLAG, PROTOCOL_TAG, "extra"],
        ] {
            let status = Command::new(REAL_DESKTOP_BIN)
                .args(&args)
                .env_clear()
                .env("HOME", isolated_home.path())
                .env("PATH", "/usr/bin:/bin")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(65), "非法参数 {args:?} 必须直接退出 65");
        }

        // 3. 无关 Python 脚本接好完整 fd 5~9 管道并下发有效 MSUP 启动帧：
        //    真实 moss-desktop 必须在写 READY 前因父进程 (dev, ino) 不符直接退出 68，0 字节回传，0 命令执行。
        let work = tempfile::tempdir().unwrap();
        let pwned = work.path().join("pwned");
        let py = r#"
import os, struct, subprocess, sys

desktop, flag, tag, pwned_path = sys.argv[1:5]
pipes = [os.pipe() for _ in range(5)]
# child fds: 5=stdout_w, 6=stderr_w, 7=stdin_r, 8=exit_w, 9=hold_r
child_map = {
    5: pipes[0][1],
    6: pipes[1][1],
    7: pipes[2][0],
    8: pipes[3][1],
    9: pipes[4][0],
}
def setup():
    # Move sources above 10 first to avoid collisions
    moved = {}
    for dst, src in child_map.items():
        moved[dst] = os.dup(src) if src < 10 else src
    for dst, src in moved.items():
        os.dup2(src, dst)
        os.set_inheritable(dst, True)

proc = subprocess.Popen(
    [desktop, flag, tag],
    stdin=subprocess.DEVNULL,
    stdout=subprocess.DEVNULL,
    stderr=subprocess.DEVNULL,
    close_fds=False,
    pass_fds=(),
    preexec_fn=setup,
)
for r, w in pipes:
    pass
# Close child ends in parent
os.close(pipes[0][1])
os.close(pipes[1][1])
os.close(pipes[2][0])
os.close(pipes[3][1])
os.close(pipes[4][0])

# Write a valid MSUP launch spec anyway to prove it is never executed
args = [b"/bin/sh", b"-c", f"touch '{pwned_path}'".encode()]
body = struct.pack(">I", len(args))
for a in args:
    body += struct.pack(">I", len(a)) + a
frame = b"MSUP" + struct.pack(">I", len(body)) + body
try:
    os.write(pipes[4][1], frame)
except BrokenPipeError:
    pass
os.close(pipes[4][1])
ready = os.read(pipes[3][0], 256)
rc = proc.wait(timeout=10)
print(f"RC={rc} READY_LEN={len(ready)}")
"#;
        let py_out = Command::new("/usr/bin/python3")
            .args([
                "-c",
                py,
                REAL_DESKTOP_BIN,
                moss_agent::MACOS_SUPERVISOR_FLAG,
                PROTOCOL_TAG,
                &pwned.display().to_string(),
            ])
            .env("HOME", isolated_home.path())
            .output()
            .unwrap();
        assert!(
            py_out.status.success(),
            "python probe failed: {}",
            String::from_utf8_lossy(&py_out.stderr)
        );
        let text = String::from_utf8_lossy(&py_out.stdout);
        assert!(
            text.contains("RC=68 READY_LEN=0"),
            "无关 Python 父进程带齐管道必须被退出 68 拒绝且 0 字节 READY，实际: {text:?}"
        );
        assert!(
            !pwned.exists(),
            "无关 Python 父进程绝不能让 moss-desktop 执行命令"
        );

        // 4. 不同二进制（本测试二进制）带齐 fd 5~9 调真实 moss-desktop 也会被拒绝并显式走后备。
        let env = BTreeMap::from([
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("TMPDIR".into(), work.path().display().to_string()),
        ]);
        let res = moss_agent::run_with_desktop_supervisor_for_test(
            Path::new(REAL_DESKTOP_BIN),
            PROTOCOL_TAG,
            Path::new("/bin/sh"),
            &["-c".into(), "echo UNRELATED_PARENT_FALLBACK".into()],
            work.path(),
            &env,
            b"",
            &|_| true,
            &AtomicBool::new(false),
            Duration::from_secs(6),
        )
        .unwrap();
        assert_eq!(res.finish_code, 0);
        assert!(res.output.contains("UNRELATED_PARENT_FALLBACK"));
        assert_eq!(
            res.fallback_notice,
            Some("个别后台命令可能停不掉"),
            "非同源父进程调真实 moss-desktop 必须握手失败并显式回退"
        );
    }

    fn make_pipe() -> (OwnedFd, OwnedFd) {
        let mut fds = [-1 as libc::c_int; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        for fd in fds {
            assert!(unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } >= 0);
        }
        unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
    }

    fn test_parent_exit_after_ready_refuses_to_launch_cli(signed_bin: &Path) {
        let work = tempfile::tempdir().unwrap();
        let pid_file = work.path().join("sup.pid");
        let pwned = work.path().join("pwned_after_exit");
        let (out_r, out_w) = make_pipe();
        let (err_r, err_w) = make_pipe();
        let (in_r, in_w) = make_pipe();
        let (exit_r, exit_w) = make_pipe();
        let (hold_r, hold_w) = make_pipe();

        let move_above = |fd: OwnedFd| -> OwnedFd {
            if fd.as_raw_fd() >= 12 {
                return fd;
            }
            let d = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD, 12) };
            assert!(d >= 12);
            unsafe { OwnedFd::from_raw_fd(d) }
        };
        let out_w = move_above(out_w);
        let err_w = move_above(err_w);
        let in_r = move_above(in_r);
        let exit_w = move_above(exit_w);
        let hold_r = move_above(hold_r);

        // 通过 posix_spawn 把 fd 5~9 交给中间同源父进程，中间父进程原样继承给看守。
        let mut actions: libc::posix_spawn_file_actions_t = std::ptr::null_mut();
        assert_eq!(
            unsafe { libc::posix_spawn_file_actions_init(&mut actions) },
            0
        );
        for (src, dst) in [
            (out_w.as_raw_fd(), 5),
            (err_w.as_raw_fd(), 6),
            (in_r.as_raw_fd(), 7),
            (exit_w.as_raw_fd(), 8),
            (hold_r.as_raw_fd(), 9),
        ] {
            assert_eq!(
                unsafe { libc::posix_spawn_file_actions_adddup2(&mut actions, src, dst) },
                0
            );
        }
        let exe_c = std::ffi::CString::new(signed_bin.as_os_str().as_encoded_bytes()).unwrap();
        let mode_c = std::ffi::CString::new(MODE_EXIT_AFTER_READY).unwrap();
        let pid_c = std::ffi::CString::new(pid_file.as_os_str().as_encoded_bytes()).unwrap();
        let argv = [
            exe_c.as_ptr() as *mut libc::c_char,
            mode_c.as_ptr() as *mut libc::c_char,
            pid_c.as_ptr() as *mut libc::c_char,
            std::ptr::null_mut(),
        ];
        let envp = [std::ptr::null_mut::<libc::c_char>()];
        let mut mid_pid: libc::pid_t = 0;
        let rc = unsafe {
            libc::posix_spawn(
                &mut mid_pid,
                exe_c.as_ptr(),
                &actions,
                std::ptr::null(),
                argv.as_ptr(),
                envp.as_ptr(),
            )
        };
        unsafe {
            let _ = libc::posix_spawn_file_actions_destroy(&mut actions);
        }
        assert_eq!(rc, 0);
        drop((out_w, err_w, in_r, exit_w, hold_r, out_r, err_r, in_w));

        // 1. 等待看守通过首次核对并写出 READY。
        let mut exit_file = std::fs::File::from(exit_r);
        let mut ready_buf = [0u8; 24];
        exit_file.read_exact(&mut ready_buf).unwrap();
        assert_eq!(&ready_buf, b"READY moss-agent-sup-v1\n");

        // 2. 让中间父进程立即退出并等待其完全回收，此时看守的 ppid 变为 1。
        std::fs::write(pid_file.with_extension("go"), b"1").unwrap();
        let mut st: libc::c_int = 0;
        assert_eq!(unsafe { libc::waitpid(mid_pid, &mut st, 0) }, mid_pid);
        let sup_pid: libc::pid_t = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();

        // 3. 此时外层仍持有 hold_w，发送合法启动帧：看守必须在 spawn 前复核失败直接退出且不执行 CLI。
        let mut hold_file = std::fs::File::from(hold_w);
        let cmd_str = format!("touch '{}'", pwned.display());
        let parts: [&[u8]; 3] = [b"/bin/sh", b"-c", cmd_str.as_bytes()];
        let mut body = Vec::new();
        body.extend_from_slice(&(parts.len() as u32).to_be_bytes());
        for p in parts {
            body.extend_from_slice(&(p.len() as u32).to_be_bytes());
            body.extend_from_slice(p);
        }
        let mut frame = Vec::new();
        frame.extend_from_slice(b"MSUP");
        frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
        frame.extend_from_slice(&body);
        let _ = hold_file.write_all(&frame);
        let _ = hold_file.flush();

        // 看守应立刻关闭 fd 8 并退出，绝不创建 pwned 文件。
        let mut tail = Vec::new();
        let _ = exit_file.read_to_end(&mut tail);
        assert!(
            tail.is_empty(),
            "父进程退出后看守不得继续启动 CLI 或回传 CLI 状态: {:?}",
            String::from_utf8_lossy(&tail)
        );
        let wait_end = Instant::now();
        while wait_end.elapsed() < Duration::from_secs(5) && pid_alive(sup_pid) {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(!pid_alive(sup_pid), "看守 {sup_pid} 应已退出");
        assert!(!pwned.exists(), "父进程核对后退出时绝不能执行 CLI");
    }

    pub(super) fn run_all() {
        let args: Vec<String> = std::env::args().collect();
        // nextest 先用 `--list --format terse` 问清单，再用 `--exact <名字>` 逐项运行。
        if args.iter().any(|arg| arg == "--list") {
            if !args.iter().any(|arg| arg == "--ignored") {
                println!("real_desktop_supervisor: test");
            }
            return;
        }
        if let Some(mode) = args.get(1).map(String::as_str) {
            match mode {
                MODE_NON_APPLE_BG => {
                    run_non_apple_bg();
                    return;
                }
                MODE_NON_APPLE_CLI => {
                    run_non_apple_cli(args.get(2).map(String::as_str).unwrap_or("cli_zero"));
                    return;
                }
                MODE_PARENT_DRIVER => {
                    run_parent_driver(args.get(2).map(String::as_str).unwrap_or("signed"));
                    return;
                }
                MODE_EXIT_AFTER_READY => {
                    run_exit_after_ready_parent(Path::new(args.get(2).unwrap()));
                    return;
                }
                _ => {}
            }
        }

        // 1. 针对真实 moss-desktop 二进制验证拒绝路径（含无关 Python 与非同源父进程）。
        test_real_desktop_rejects_direct_and_unrelated_parents();

        // 2. 在临时 MOSS.app（ad-hoc 与 ad-hoc+hardened runtime）中用同源父进程跑完整闭环。
        let bundle_root = tempfile::tempdir().unwrap();
        let self_exe = std::env::current_exe().unwrap();
        let adhoc_bin = copy_and_sign_app_bundle(&self_exe, bundle_root.path(), "MOSS.app", false);
        let hardened_bin =
            copy_and_sign_app_bundle(&self_exe, bundle_root.path(), "MOSS-hardened.app", true);

        for (label, bin) in [("ad-hoc", &adhoc_bin), ("ad-hoc+hardened", &hardened_bin)] {
            let status = Command::new(bin)
                .args([MODE_PARENT_DRIVER, label])
                .status()
                .unwrap();
            assert!(status.success(), "{label} parent driver failed: {status}");
        }

        // 3. 验证同源父进程在 READY 核对通过后立即退出时，看守拒绝执行 CLI。
        test_parent_exit_after_ready_refuses_to_launch_cli(&adhoc_bin);
    }
}
