//! 真实 `moss-desktop` 二进制的 macOS 隐藏看守入口端到端集成测试：
//! 1. 不带有效控制管道（fd 8/9）或版本标记不匹配直接调用 `--moss-agent-supervisor`，立即非零退出，
//!    不初始化 Tauri / 不弹窗口 / 不触碰运行目录锁或本机运行中的 MOSS。
//! 2. 复制真实 `moss-desktop` 到临时 `MOSS.app/Contents/MacOS/moss-desktop`（分别用 ad-hoc 签名与
//!    ad-hoc + hardened runtime 签名），通过 `moss-agent` 看守协议拉起非苹果二进制 CLI → `/bin/zsh` 立即退出 →
//!    后台非苹果进程，验证：退出码（0 / 42 / SIGKILL 137）精确、取消与退出后 0 幸存、不注册前台 Dock 应用、
//!    不误触 `quick-update-desktop.sh` 的 `moss_running` 判定，且协议版本不匹配时走后备并附说明。
#![cfg(target_os = "macos")]

use std::{
    collections::BTreeMap,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};

const REAL_DESKTOP_BIN: &str = env!("CARGO_BIN_EXE_moss-desktop");
const PROTOCOL_TAG: &str = "moss-agent-sup-v1";

fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn copy_and_sign_app_bundle(root: &Path, name: &str, hardened: bool) -> PathBuf {
    let macos_dir = root.join(name).join("Contents/MacOS");
    std::fs::create_dir_all(&macos_dir).unwrap();
    let dst = macos_dir.join("moss-desktop");
    std::fs::copy(REAL_DESKTOP_BIN, &dst).unwrap();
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
    // SAFETY: proc_pidinfo query for existence/zombie check.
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

#[test]
fn desktop_hidden_supervisor_rejects_direct_cli_without_control_pipes_or_valid_tag() {
    let isolated_home = tempfile::tempdir().unwrap();

    // 1. 合法标记但没有控制管道 fd 8 / 9：必须立即非零退出（64），不能启动 Tauri 窗口或建锁。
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
        "看守无管道拒绝不应启动桌面主程序或卡住（实际 {:?}）",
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

    // 2. 版本标记不符或缺少版本标记：必须立即非零退出（65）。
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
}

/// 辅助单测目标：后台非苹果 Mach-O 进程，仅在 `cwd/bg.mode` 存在时激活。
#[test]
fn real_desktop_non_apple_bg() {
    let cwd = std::env::current_dir().unwrap();
    if !cwd.join("bg.mode").is_file() {
        return;
    }
    std::fs::write(cwd.join("bg.pid"), std::process::id().to_string()).unwrap();
    for _ in 0..160 {
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(cwd.join("bg.ticks"))
            .and_then(|mut f| std::io::Write::write_all(&mut f, b"x\n"));
        thread::sleep(Duration::from_millis(50));
    }
}

/// 辅助单测目标：作为真实非苹果 Mach-O 二进制 CLI，被真实 `moss-desktop` 看守拉起。
#[test]
fn real_desktop_non_apple_cli() {
    let cwd = std::env::current_dir().unwrap();
    let Ok(mode) = std::fs::read_to_string(cwd.join("cli.mode")) else {
        return;
    };
    let mode = mode.trim();
    // 记录看守 PID 以便断言其未注册为前台 Dock 应用，且会被 quick-update-desktop.sh 忽略。
    let sup_pid = unsafe { libc::getppid() };
    std::fs::write(cwd.join("sup.pid"), sup_pid.to_string()).unwrap();
    std::fs::write(cwd.join("bg.mode"), b"1").unwrap();
    let self_exe = std::env::current_exe().unwrap();
    let cmd = format!(
        "{} --exact real_desktop_non_apple_bg --nocapture >/dev/null 2>&1 &",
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
    // 在看守存活期间采样一次 quick-update-desktop.sh 同款检测逻辑与 lsappinfo。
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

#[test]
fn real_moss_desktop_binary_supervises_non_apple_cli_and_reaps_descendants() {
    let bundle_root = tempfile::tempdir().unwrap();
    let adhoc_bin = copy_and_sign_app_bundle(bundle_root.path(), "MOSS.app", false);
    let hardened_bin = copy_and_sign_app_bundle(bundle_root.path(), "MOSS-hardened.app", true);

    // 额外在隔离目录占住一把真实的 RuntimeRoot 锁，验证看守全程完全不碰 MOSS 运行锁。
    let locked_runtime = tempfile::tempdir().unwrap();
    let _runtime_lock =
        laser_runtime::RuntimeRoot::resolve(Some(locked_runtime.path()), None).unwrap();

    let helper_exe = std::env::current_exe().unwrap();
    let helper_args = vec![
        "--exact".to_owned(),
        "real_desktop_non_apple_cli".to_owned(),
        "--nocapture".to_owned(),
    ];

    for (label, sup_bin) in [("ad-hoc", &adhoc_bin), ("ad-hoc+hardened", &hardened_bin)] {
        for (mode, expected_code) in [
            ("cli_zero", 0),
            ("cli_exit42", 42),
            ("cli_sigkill", 128 + 9),
            ("cli_cancel", -1),
        ] {
            let work = tempfile::tempdir().unwrap();
            let cwd = work.path();
            let ready = cwd.join("ready");
            std::fs::write(cwd.join("cli.mode"), mode).unwrap();
            let env = BTreeMap::from([
                ("PATH".into(), "/usr/bin:/bin".into()),
                ("TMPDIR".into(), cwd.display().to_string()),
                ("HOME".into(), locked_runtime.path().display().to_string()),
            ]);
            let outcome = moss_agent::run_with_desktop_supervisor_for_test(
                sup_bin,
                PROTOCOL_TAG,
                &helper_exe,
                &helper_args,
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
                "{label}/{mode}: 真实 moss-desktop 应走责任进程主路径而非后备"
            );

            // 后台非苹果进程必须已被彻底回收。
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

            // 看守进程自身也已退出、未注册前台 Dock 应用，且命令行含 --moss-agent-supervisor 会被 quick-update-desktop.sh 排除。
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
    }

    // 版本标记不匹配时：真实 moss-desktop 看守立刻退出，父进程显式退回扫描并附提示。
    let work = tempfile::tempdir().unwrap();
    let cwd = work.path();
    let env = BTreeMap::from([
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("TMPDIR".into(), cwd.display().to_string()),
    ]);
    let fallback = moss_agent::run_with_desktop_supervisor_for_test(
        &adhoc_bin,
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
