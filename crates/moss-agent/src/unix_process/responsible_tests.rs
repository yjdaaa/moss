//! macOS 责任进程看守（Scheme A）专项验收测试：
//! - 非苹果二进制 CLI → `/bin/zsh` 立即退出 → 后台非苹果进程，以及原有苹果程序三类脱逃模式
//!   （`zsh -c 'server &'`、`nohup + disown`、双重 fork + `setsid`）在停止/超时/正常退出/非零退出各 20 次全回收；
//! - 本机存在第三方签名 `node` 时额外验证 Developer ID + Hardened Runtime 非苹果后台进程全回收；
//! - 多任务并行互不误杀、MOSS 自身无关子进程不受影响、MOSS 意外关闭 fd 9 时看守主动回收后代；
//! - 退出码与信号、路径含空格、参数含空格/引号/元字符、正文含特殊字符；
//! - dlsym 缺失 / setdisclaim 失败 / 责任根不符 / 路径失效 / 二进制替换 / 握手失败 / 握手超时 /
//!   看守被外部杀掉时的后备与提示，以及无控制管道直接调用看守核心必非零退出。

use super::{
    FALLBACK_NOTICE, Finish, ProcessError, ProcessFailure, ProcessResult, RunOptions,
    reap::{process_info, snapshot_all},
    responsible::{SpawnOutcome, SupervisorOverride, spawn_supervised},
    run_process, run_process_with_override,
    spawn_posix::ResponsibilityApi,
    supervisor::{SUPERVISOR_PROTOCOL_TAG, TEST_SUPERVISOR_ENV},
    tests::hold_timeout_until,
};
use crate::{AgentError, Provider, runners::map_unix_process_outcome};
use std::{
    collections::BTreeMap,
    ffi::CString,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr,
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

fn base_env(cwd: &Path) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("TMPDIR".into(), cwd.display().to_string()),
    ])
}

fn self_executable() -> PathBuf {
    std::env::current_exe().unwrap()
}

fn find_signed_node() -> Option<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join("node");
            if let Ok(real) = cand.canonicalize()
                && real.is_file()
            {
                return Some(real);
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let cand = PathBuf::from(home).join(".local/bin/node");
        if let Ok(real) = cand.canonicalize()
            && real.is_file()
        {
            return Some(real);
        }
    }
    for cand in [
        "/opt/homebrew/bin/node",
        "/usr/local/bin/node",
        "/usr/bin/node",
    ] {
        let p = PathBuf::from(cand);
        if let Ok(real) = p.canonicalize()
            && real.is_file()
        {
            return Some(real);
        }
    }
    None
}

#[derive(Clone, Copy, Debug)]
enum EscapeKind {
    NonAppleZshBackground,
    ZshBackground,
    NohupDisown,
    DoubleForkSetsid,
}

#[derive(Clone, Copy, Debug)]
enum ExitCase {
    Cancel,
    Timeout,
    NormalZero,
    NonZero,
}

fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// 非苹果二进制 CLI 夹具：经 `/bin/zsh -c '... &'` 拉起后台非苹果二进制（或 `node`）后 shell 立即退出。
#[test]
fn non_apple_cli_fixture() {
    let Ok(mode) = std::env::var("NV13_PROCESS_FIXTURE") else {
        return;
    };
    let marker = std::env::var("NV13_FIXTURE_MARKER").unwrap_or_default();
    let cwd = std::env::current_dir().unwrap();
    let self_exe = self_executable();
    let bg_cmd = if mode.starts_with("non_apple_node_") {
        let node = marker.trim();
        format!(
            "{} -e {} >/dev/null 2>&1 &",
            shell_single_quote(node),
            shell_single_quote(
                r#"const fs=require("fs");fs.writeFileSync("child.pid",String(process.pid));let n=0;const t=setInterval(()=>{fs.appendFileSync("ticks","x\n");if(++n>=160){clearInterval(t);process.exit(0);}},50);"#
            )
        )
    } else if mode.starts_with("non_apple_zsh_") {
        format!(
            "NV13_PROCESS_FIXTURE=non_apple_bg {} --exact unix_process::responsible_tests::non_apple_bg_worker --nocapture >/dev/null 2>&1 &",
            shell_single_quote(&self_exe.display().to_string()),
        )
    } else {
        return;
    };

    let status = Command::new("/bin/zsh")
        .args(["-c", &bg_cmd])
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());

    let pid_file = cwd.join("child.pid");
    let wait_start = Instant::now();
    while wait_start.elapsed() < Duration::from_secs(15) {
        if std::fs::read_to_string(&pid_file)
            .ok()
            .is_some_and(|s| !s.trim().is_empty())
        {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    std::fs::write(cwd.join("ready"), b"1").unwrap();

    if mode.ends_with("_zero") {
        unsafe { libc::_exit(0) };
    } else if mode.ends_with("_nonzero") {
        unsafe { libc::_exit(7) };
    } else {
        thread::sleep(Duration::from_secs(15));
    }
}

/// 后台非苹果进程夹具：记录自身 PID 并持续写 ticks，最晚 8 秒自退防故障残留。
#[test]
fn non_apple_bg_worker() {
    if std::env::var("NV13_PROCESS_FIXTURE").ok().as_deref() != Some("non_apple_bg") {
        return;
    }
    let cwd = std::env::current_dir().unwrap();
    std::fs::write(cwd.join("child.pid"), std::process::id().to_string()).unwrap();
    for _ in 0..160 {
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(cwd.join("ticks"))
            .and_then(|mut f| f.write_all(b"x\n"));
        thread::sleep(Duration::from_millis(50));
    }
}

fn escape_driver_script(kind: EscapeKind, exit_case: ExitCase) -> String {
    // 后台进程写自身 PID 到 child.pid，持续向 ticks 追加直到被杀；最晚 8 秒自退以防故障残留。
    let launch_cmd = match kind {
        EscapeKind::ZshBackground => {
            r#"/bin/zsh -c '/bin/sh -c "echo \$\$ > child.pid; i=0; while [ \$i -lt 160 ]; do echo x >> ticks; /bin/sleep 0.05; i=\$((i+1)); done" >/dev/null 2>&1 &'"#
        }
        EscapeKind::NohupDisown => {
            r#"/bin/zsh -c 'nohup /bin/sh -c "echo \$\$ > child.pid; i=0; while [ \$i -lt 160 ]; do echo x >> ticks; /bin/sleep 0.05; i=\$((i+1)); done" </dev/null >/dev/null 2>&1 &!'"#
        }
        EscapeKind::DoubleForkSetsid => {
            r#"/usr/bin/python3 -c 'import os,time
if os.fork(): os._exit(0)
os.setsid()
if os.fork(): os._exit(0)
open("child.pid","w").write(str(os.getpid()))
for _ in range(160):
    open("ticks","a").write("x\n")
    time.sleep(0.05)'"#
        }
        EscapeKind::NonAppleZshBackground => unreachable!(),
    };
    let tail = match exit_case {
        ExitCase::Cancel | ExitCase::Timeout => {
            "while [ ! -s child.pid ]; do /bin/sleep 0.01; done\ntouch ready\n/bin/sleep 8\n"
        }
        ExitCase::NormalZero => {
            "while [ ! -s child.pid ]; do /bin/sleep 0.01; done\ntouch ready\nexit 0\n"
        }
        ExitCase::NonZero => {
            "while [ ! -s child.pid ]; do /bin/sleep 0.01; done\ntouch ready\nexit 7\n"
        }
    };
    format!("{launch_cmd}\n{tail}")
}

fn verify_one_escape(kind: EscapeKind, exit_case: ExitCase, iter: usize) -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let ready = cwd.join("ready");
    let cancel = Arc::new(AtomicBool::new(false));
    let timeout = match (kind, exit_case) {
        (EscapeKind::DoubleForkSetsid, ExitCase::Timeout) => Duration::from_millis(2000),
        (_, ExitCase::Timeout) => Duration::from_millis(1500),
        // 4 组 80 次验收矩阵并行拉起多层 Rust 测试二进制与 shell，CI 虚拟核抖动下给非超时出口留足 30 秒兜底上限
        _ => Duration::from_secs(30),
    };

    let running = hold_timeout_until(&ready, timeout);
    let alive = |fresh| match exit_case {
        ExitCase::Cancel => !ready.exists(),
        ExitCase::Timeout => running(fresh),
        ExitCase::NormalZero | ExitCase::NonZero => true,
    };

    let result = if matches!(kind, EscapeKind::NonAppleZshBackground) {
        let mut env = base_env(cwd);
        let mode = match exit_case {
            ExitCase::Cancel => "non_apple_zsh_cancel",
            ExitCase::Timeout => "non_apple_zsh_timeout",
            ExitCase::NormalZero => "non_apple_zsh_zero",
            ExitCase::NonZero => "non_apple_zsh_nonzero",
        };
        env.insert("NV13_PROCESS_FIXTURE".into(), mode.into());
        run_process(
            &self_executable(),
            &[
                "--exact".into(),
                "unix_process::responsible_tests::non_apple_cli_fixture".into(),
                "--nocapture".into(),
            ],
            cwd,
            &env,
            b"",
            &alive,
            &cancel,
            timeout,
            RunOptions::default(),
        )
    } else {
        let script = escape_driver_script(kind, exit_case);
        run_process(
            Path::new("/bin/sh"),
            &["-c".into(), script],
            cwd,
            &base_env(cwd),
            b"",
            &alive,
            &cancel,
            timeout,
            RunOptions::default(),
        )
    }
    .map_err(|e| format!("{kind:?}/{exit_case:?}#{iter}: process error {e:?}"))?;

    if !ready.exists() {
        return Err(format!(
            "{kind:?}/{exit_case:?}#{iter}: driver never reached ready ({result:?})"
        ));
    }
    let expected = match exit_case {
        ExitCase::Cancel => Finish::Cancelled,
        ExitCase::Timeout => Finish::TimedOut,
        ExitCase::NormalZero => Finish::Completed,
        ExitCase::NonZero => Finish::ExitFailure(7),
    };
    if result.finish != expected {
        return Err(format!(
            "{kind:?}/{exit_case:?}#{iter}: expected {expected:?}, got {:?}",
            result.finish
        ));
    }
    if !result.children_reaped || result.pipe_timed_out || result.fallback_notice.is_some() {
        return Err(format!(
            "{kind:?}/{exit_case:?}#{iter}: unexpected outcome {result:?}"
        ));
    }
    let pid: libc::pid_t = std::fs::read_to_string(cwd.join("child.pid"))
        .map_err(|e| format!("{kind:?}/{exit_case:?}#{iter}: missing child.pid: {e}"))?
        .trim()
        .parse()
        .map_err(|e| format!("{kind:?}/{exit_case:?}#{iter}: invalid child.pid: {e}"))?;
    if let Some(live) = process_info(pid)
        && !live.is_zombie
    {
        return Err(format!(
            "{kind:?}/{exit_case:?}#{iter}: survivor PID {pid} still alive"
        ));
    }
    let ticks_before = std::fs::read(cwd.join("ticks")).unwrap_or_default();
    thread::sleep(Duration::from_millis(120));
    let ticks_after = std::fs::read(cwd.join("ticks")).unwrap_or_default();
    if ticks_before != ticks_after {
        return Err(format!(
            "{kind:?}/{exit_case:?}#{iter}: survivor kept writing ticks after reap"
        ));
    }
    Ok(())
}

fn verify_escape_matrix_twenty_times(kind: EscapeKind) {
    // 预热一次 /usr/bin/python3，避免 macOS 云机冷启动磁盘与 dyld 加载超 2 秒导致 Timeout#0 尚未写 ready 即超时；
    // 不改变后续 4×20=80 次进程逃逸与 100% 回收断言。
    if matches!(kind, EscapeKind::DoubleForkSetsid) {
        let status = Command::new("/usr/bin/python3")
            .args(["-c", ""])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("prewarm /usr/bin/python3");
        assert!(
            status.success(),
            "prewarm /usr/bin/python3 failed: {status}"
        );
    }
    // CI 3 核 macOS 虚拟机下 4 组矩阵本身由 nextest 并发运行，每组拆成 2 条线程（超时组与其余三组）
    // 以避免 16 路并发拉起数十个调试二进制互相挤爆调度；仍严格执行全部 4×20=80 次断言。
    let groups: Vec<Vec<ExitCase>> = if std::env::var_os("CI").is_some() {
        vec![
            vec![ExitCase::Timeout],
            vec![ExitCase::Cancel, ExitCase::NormalZero, ExitCase::NonZero],
        ]
    } else {
        vec![
            vec![ExitCase::Cancel],
            vec![ExitCase::Timeout],
            vec![ExitCase::NormalZero],
            vec![ExitCase::NonZero],
        ]
    };
    let failures: Vec<String> = thread::scope(|scope| {
        let handles: Vec<_> = groups
            .into_iter()
            .map(|cases| {
                scope.spawn(move || {
                    let mut errs = Vec::new();
                    for exit_case in cases {
                        for iter in 0..20 {
                            if let Err(err) = verify_one_escape(kind, exit_case, iter) {
                                errs.push(err);
                            }
                        }
                    }
                    errs
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    });
    assert!(
        failures.is_empty(),
        "{kind:?}: {} / 80 failed, first 5: {:?}",
        failures.len(),
        &failures[..failures.len().min(5)]
    );
}

/// 验收矩阵 1/4：非苹果二进制 CLI → `/bin/zsh` 立即退出 → 非苹果后台进程 × 四种出口各 20 次（80 次）。
#[test]
fn responsibility_reaps_non_apple_zsh_background_twenty_times_each() {
    verify_escape_matrix_twenty_times(EscapeKind::NonAppleZshBackground);
}

/// 验收矩阵 2/4：`/bin/zsh -c 'server &'` 瞬时退出 × 四种出口各 20 次（80 次）。
#[test]
fn responsibility_reaps_apple_zsh_background_twenty_times_each() {
    verify_escape_matrix_twenty_times(EscapeKind::ZshBackground);
}

/// 验收矩阵 3/4：`nohup ... &!`（disown）× 四种出口各 20 次（80 次）。
#[test]
fn responsibility_reaps_apple_nohup_disown_twenty_times_each() {
    verify_escape_matrix_twenty_times(EscapeKind::NohupDisown);
}

/// 验收矩阵 4/4：双重 fork + `setsid` × 四种出口各 20 次（80 次）。
#[test]
fn responsibility_reaps_apple_double_fork_setsid_twenty_times_each() {
    verify_escape_matrix_twenty_times(EscapeKind::DoubleForkSetsid);
}

/// 本机存在第三方签名 `node`（Developer ID + Hardened Runtime）时，验证其通过 `/bin/zsh -c 'node ... &'`
/// 放到后台后，在四种出口下同样 100% 被非苹果看守归属并回收。
#[test]
fn responsibility_reaps_third_party_signed_node_background_descendants() {
    let Some(node) = find_signed_node() else {
        return;
    };
    for exit_case in [
        ExitCase::Cancel,
        ExitCase::Timeout,
        ExitCase::NormalZero,
        ExitCase::NonZero,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let ready = cwd.join("ready");
        let mode = match exit_case {
            ExitCase::Cancel => "non_apple_node_cancel",
            ExitCase::Timeout => "non_apple_node_timeout",
            ExitCase::NormalZero => "non_apple_node_zero",
            ExitCase::NonZero => "non_apple_node_nonzero",
        };
        let mut env = base_env(cwd);
        env.insert("NV13_PROCESS_FIXTURE".into(), mode.into());
        env.insert("NV13_FIXTURE_MARKER".into(), node.display().to_string());
        let timeout = if matches!(exit_case, ExitCase::Timeout) {
            Duration::from_millis(2000)
        } else {
            Duration::from_secs(30)
        };
        let running = hold_timeout_until(&ready, timeout);
        let res = run_process(
            &self_executable(),
            &[
                "--exact".into(),
                "unix_process::responsible_tests::non_apple_cli_fixture".into(),
                "--nocapture".into(),
            ],
            cwd,
            &env,
            b"",
            &|fresh| match exit_case {
                ExitCase::Cancel => !ready.exists(),
                ExitCase::Timeout => running(fresh),
                ExitCase::NormalZero | ExitCase::NonZero => true,
            },
            &AtomicBool::new(false),
            timeout,
            RunOptions::default(),
        )
        .unwrap();
        assert!(ready.exists(), "{exit_case:?}: {res:?}");
        assert!(res.children_reaped && !res.pipe_timed_out && res.fallback_notice.is_none());
        let pid: libc::pid_t = std::fs::read_to_string(cwd.join("child.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(
            process_info(pid).is_none_or(|p| p.is_zombie),
            "{exit_case:?}: 签名 node 后台进程 {pid} 必须已被回收"
        );
    }
}

#[test]
fn double_fork_pipe_holder_is_reaped_immediately_under_responsibility() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let marker = cwd.join("stop-orphan");
    let parent_done = cwd.join("parent.done");
    let script = cwd.join("double-fork-pipe.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n/usr/bin/python3 -c 'import os,time,sys\nif os.fork(): os._exit(0)\nos.setsid()\nif os.fork(): os._exit(0)\nopen(\"orphan.pid\",\"w\").write(str(os.getpid()))\nfor _ in range(400):\n    if os.path.exists(sys.argv[1]): break\n    time.sleep(0.05)' '{}'\nwhile [ ! -s orphan.pid ]; do /bin/sleep 0.01; done\n: > '{}'\necho PARENT_DONE\n",
            marker.display(),
            parent_done.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

    let started = Instant::now();
    let result = run_process(
        &script,
        &[],
        cwd,
        &base_env(cwd),
        b"",
        &|_| true,
        &AtomicBool::new(false),
        Duration::from_secs(20),
        RunOptions::default(),
    )
    .unwrap();
    assert_eq!(result.finish, Finish::Completed, "{result:?}");
    assert!(result.children_reaped, "{result:?}");
    assert!(!result.pipe_timed_out, "孤儿已被责任回收，管道应立即关闭");
    assert!(result.fallback_notice.is_none());
    assert!(result.output.contains("PARENT_DONE"));
    // 排除 macOS CI 并发冷启 python3 的启动耗时，精准核对父进程退出后的回收与关管速度，同时整体远低于 20s 孤儿寿命
    let after_parent = std::fs::metadata(&parent_done)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .unwrap_or_default();
    assert!(
        after_parent < Duration::from_secs(4),
        "父进程退出后回收孤儿与关管耗时过长: after_parent={after_parent:?}, total={:?}",
        started.elapsed()
    );
    assert!(
        started.elapsed() < Duration::from_secs(12),
        "整体耗时逼近孤儿寿命: {:?}",
        started.elapsed()
    );
    let orphan_pid: libc::pid_t = std::fs::read_to_string(cwd.join("orphan.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        process_info(orphan_pid).is_none_or(|p| p.is_zombie),
        "双重 fork 孤儿 {orphan_pid} 必须已被回收"
    );
}

#[test]
fn exit_codes_signals_special_args_stdin_and_spaces_in_paths_are_exact() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().join("my work dir (1)");
    std::fs::create_dir_all(&cwd).unwrap();
    let exe = cwd.join("cli with spaces 'quote'");
    std::fs::write(
        &exe,
        "#!/bin/sh\nprintf 'CWD=%s\\n' \"$PWD\"\nfor a in \"$@\"; do printf 'ARG=<%s>\\n' \"$a\"; done\nprintf 'STDIN='\ncat\nprintf '\\n'\n",
    )
    .unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();

    let args = vec![
        "plain space".to_owned(),
        "'single'".to_owned(),
        "\"double\"".to_owned(),
        "$(touch pwned)".to_owned(),
        "`touch pwned2`".to_owned(),
        "a; touch pwned3".to_owned(),
    ];
    let stdin = b"line1 'q' \"dq\" $(rm -rf nope) `bad`\nline2";
    let res = run_process(
        &exe,
        &args,
        &cwd,
        &base_env(&cwd),
        stdin,
        &|_| true,
        &AtomicBool::new(false),
        Duration::from_secs(6),
        RunOptions::default(),
    )
    .unwrap();
    assert_eq!(res.finish, Finish::Completed, "{res:?}");
    assert!(res.children_reaped && !res.pipe_timed_out && res.fallback_notice.is_none());
    assert!(!cwd.join("pwned").exists());
    assert!(!cwd.join("pwned2").exists());
    assert!(!cwd.join("pwned3").exists());
    for arg in &args {
        assert!(
            res.output.contains(&format!("ARG=<{arg}>")),
            "missing verbatim arg {arg} in {:?}",
            res.output
        );
    }
    assert!(
        res.output
            .contains("STDIN=line1 'q' \"dq\" $(rm -rf nope) `bad`\nline2")
    );

    // 真实非零退出码与信号退出（128 + signal）
    let exit_42 = run_process(
        Path::new("/bin/sh"),
        &["-c".into(), "exit 42".into()],
        &cwd,
        &base_env(&cwd),
        b"",
        &|_| true,
        &AtomicBool::new(false),
        Duration::from_secs(6),
        RunOptions::default(),
    )
    .unwrap();
    assert_eq!(exit_42.finish, Finish::ExitFailure(42));
    assert!(exit_42.children_reaped);

    let killed_9 = run_process(
        Path::new("/bin/sh"),
        &["-c".into(), "kill -9 $$".into()],
        &cwd,
        &base_env(&cwd),
        b"",
        &|_| true,
        &AtomicBool::new(false),
        Duration::from_secs(6),
        RunOptions::default(),
    )
    .unwrap();
    assert_eq!(killed_9.finish, Finish::ExitFailure(128 + 9));
    assert!(killed_9.children_reaped);

    let killed_15 = run_process(
        Path::new("/bin/sh"),
        &["-c".into(), "kill -15 $$".into()],
        &cwd,
        &base_env(&cwd),
        b"",
        &|_| true,
        &AtomicBool::new(false),
        Duration::from_secs(6),
        RunOptions::default(),
    )
    .unwrap();
    assert_eq!(killed_15.finish, Finish::ExitFailure(128 + 15));
    assert!(killed_15.children_reaped);
}

#[test]
fn multiple_parallel_tasks_isolate_reaping_and_preserve_bystanders() {
    // 宿主自身另起一个无关子进程，在整个并行回收过程中不得受影响。
    let mut bystander = Command::new("/bin/sleep")
        .arg("10")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let barrier = Arc::new(Barrier::new(4));
    thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|idx| {
                let b = barrier.clone();
                scope.spawn(move || {
                    let dir = tempfile::tempdir().unwrap();
                    let cwd = dir.path();
                    let ready = cwd.join("ready");
                    let mut env = base_env(cwd);
                    env.insert(
                        "NV13_PROCESS_FIXTURE".into(),
                        if idx % 2 == 0 {
                            "non_apple_zsh_cancel".into()
                        } else {
                            "non_apple_zsh_zero".into()
                        },
                    );
                    b.wait();
                    let res = run_process(
                        &self_executable(),
                        &[
                            "--exact".into(),
                            "unix_process::responsible_tests::non_apple_cli_fixture".into(),
                            "--nocapture".into(),
                        ],
                        cwd,
                        &env,
                        b"",
                        &|_| idx % 2 != 0 || !ready.exists(),
                        &AtomicBool::new(false),
                        Duration::from_secs(10),
                        RunOptions::default(),
                    )
                    .unwrap();
                    assert!(res.children_reaped && res.fallback_notice.is_none());
                    let pid: libc::pid_t = std::fs::read_to_string(cwd.join("child.pid"))
                        .unwrap()
                        .trim()
                        .parse()
                        .unwrap();
                    assert!(process_info(pid).is_none_or(|p| p.is_zombie));
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
    });

    assert!(
        bystander.try_wait().unwrap().is_none(),
        "MOSS 自身无关子进程绝不能被误杀"
    );
    let _ = bystander.kill();
    let _ = bystander.wait();
}

/// MOSS 崩溃或退出导致 fd 9 收到 EOF 时，看守主动按自身责任根回收非苹果 CLI 与后台进程并自行退出。
#[test]
fn supervisor_self_reaps_non_apple_descendants_when_hold_pipe_reaches_eof() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let mut env = base_env(cwd);
    env.insert("NV13_PROCESS_FIXTURE".into(), "non_apple_zsh_cancel".into());
    let cancel = AtomicBool::new(false);
    let SpawnOutcome::Spawned(mut sup, _pipes) = spawn_supervised(
        &self_executable(),
        &[
            "--exact".into(),
            "unix_process::responsible_tests::non_apple_cli_fixture".into(),
            "--nocapture".into(),
        ],
        cwd,
        &env,
        &|_| true,
        &cancel,
        &SupervisorOverride::Default,
    )
    .unwrap() else {
        panic!("expected spawned supervisor");
    };
    let sup_pid = sup.sup_pid();
    let ready = cwd.join("ready");
    let wait_ready = Instant::now();
    while wait_ready.elapsed() < Duration::from_secs(5) && !ready.exists() {
        thread::sleep(Duration::from_millis(15));
    }
    assert!(ready.exists(), "fixture never reached ready");
    let bg_pid: libc::pid_t = std::fs::read_to_string(cwd.join("child.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    // 模拟 MOSS 崩溃：仅关闭 fd 9 写端，不发 SIGSTOP / SIGKILL。
    sup.drop_hold_pipe_without_reaping();
    let started = Instant::now();
    let mut status: libc::c_int = 0;
    let mut sup_exited = false;
    while started.elapsed() < Duration::from_secs(5) {
        let rc = unsafe { libc::waitpid(sup_pid, &mut status, libc::WNOHANG) };
        if rc == sup_pid {
            sup_exited = true;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(sup_exited, "fd 9 EOF 后看守必须在时限内自行退出");
    assert!(
        process_info(bg_pid).is_none_or(|p| p.is_zombie),
        "MOSS 退出/崩溃后，看守必须主动回收后台非苹果进程 {bg_pid}"
    );
}

#[test]
fn supervisor_core_refuses_to_run_without_valid_control_pipes() {
    // 改在独立子进程中调用看守核心，避免污染测试进程自身的信号处理配置。
    let status = Command::new(self_executable())
        .args([
            "--exact",
            "unix_process::responsible::macos_supervisor_test_entry",
            "--nocapture",
        ])
        .env(TEST_SUPERVISOR_ENV, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(
        status.code(),
        Some(64),
        "无有效控制管道时看守子进程必须返回 64"
    );
}

/// 夹具：在 CLI 内用 `posix_spawn` + `responsibility_spawnattrs_setdisclaim(1)` 主动脱离归属拉起 `node`
/// （或回退非苹果二进制），验证责任查询与 ProcessTreeTracker 并集仍将其完全回收。
#[test]
fn disclaimed_descendant_cli_fixture() {
    let Ok(mode) = std::env::var("NV13_PROCESS_FIXTURE") else {
        return;
    };
    if !mode.starts_with("disclaim_") {
        return;
    }
    let cwd = std::env::current_dir().unwrap();
    let target = std::env::var("NV13_FIXTURE_MARKER").unwrap_or_default();
    let api = ResponsibilityApi::resolve().expect("macOS responsibility API");
    let sup_pid = unsafe { libc::getppid() };

    let mut attr: libc::posix_spawnattr_t = ptr::null_mut();
    assert_eq!(unsafe { libc::posix_spawnattr_init(&mut attr) }, 0);
    assert_eq!(unsafe { (api.set_disclaim)(&mut attr, 1) }, 0);

    let (exe_c, argv_c) = if !target.is_empty() && Path::new(&target).is_file() {
        let exe = CString::new(target.as_str()).unwrap();
        let js = r#"const fs=require("fs");fs.writeFileSync("child.pid",String(process.pid));let n=0;const t=setInterval(()=>{fs.appendFileSync("ticks","x\n");if(++n>=160){clearInterval(t);process.exit(0);}},50);"#;
        (
            exe.clone(),
            vec![exe, CString::new("-e").unwrap(), CString::new(js).unwrap()],
        )
    } else {
        let exe = CString::new(self_executable().to_str().unwrap()).unwrap();
        (
            exe.clone(),
            vec![
                exe,
                CString::new("--exact").unwrap(),
                CString::new("unix_process::responsible_tests::non_apple_bg_worker").unwrap(),
                CString::new("--nocapture").unwrap(),
            ],
        )
    };
    let mut argv_ptrs: Vec<*mut libc::c_char> = argv_c
        .iter()
        .map(|s| s.as_ptr() as *mut libc::c_char)
        .collect();
    argv_ptrs.push(ptr::null_mut());

    let mut env_c = vec![
        CString::new("PATH=/usr/bin:/bin").unwrap(),
        CString::new("NV13_PROCESS_FIXTURE=non_apple_bg").unwrap(),
    ];
    if let Ok(tmp) = std::env::var("TMPDIR") {
        env_c.push(CString::new(format!("TMPDIR={tmp}")).unwrap());
    }
    let mut env_ptrs: Vec<*mut libc::c_char> = env_c
        .iter()
        .map(|s| s.as_ptr() as *mut libc::c_char)
        .collect();
    env_ptrs.push(ptr::null_mut());

    let mut child_pid: libc::pid_t = 0;
    let rc = unsafe {
        libc::posix_spawn(
            &mut child_pid,
            exe_c.as_ptr(),
            ptr::null(),
            &attr,
            argv_ptrs.as_ptr(),
            env_ptrs.as_ptr(),
        )
    };
    unsafe {
        let _ = libc::posix_spawnattr_destroy(&mut attr);
    }
    assert_eq!(rc, 0, "posix_spawn disclaimed child failed: {rc}");
    let child_resp = unsafe { (api.get_responsible)(child_pid) };
    std::fs::write(
        cwd.join("disclaim.info"),
        format!("sup={sup_pid} child={child_pid} resp={child_resp}"),
    )
    .unwrap();

    let wait = Instant::now();
    while wait.elapsed() < Duration::from_secs(5) && !cwd.join("child.pid").exists() {
        thread::sleep(Duration::from_millis(10));
    }
    // 给父侧 30ms 轮询窗口观测到这个主动 disclaim 的后代。
    thread::sleep(Duration::from_millis(90));
    std::fs::write(cwd.join("ready"), b"1").unwrap();
    if mode == "disclaim_zero" {
        unsafe { libc::_exit(0) };
    }
    thread::sleep(Duration::from_secs(8));
}

#[test]
fn disclaimed_node_descendant_is_reaped_by_union_tracker() {
    let node_str = find_signed_node()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    for (mode, exit_case) in [
        ("disclaim_cancel", ExitCase::Cancel),
        ("disclaim_timeout", ExitCase::Timeout),
        ("disclaim_zero", ExitCase::NormalZero),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let ready = cwd.join("ready");
        let mut env = base_env(cwd);
        env.insert("NV13_PROCESS_FIXTURE".into(), mode.into());
        if !node_str.is_empty() {
            env.insert("NV13_FIXTURE_MARKER".into(), node_str.clone());
        }
        let timeout = if matches!(exit_case, ExitCase::Timeout) {
            Duration::from_millis(900)
        } else {
            Duration::from_secs(10)
        };
        let running = hold_timeout_until(&ready, timeout);
        let res = run_process(
            &self_executable(),
            &[
                "--exact".into(),
                "unix_process::responsible_tests::disclaimed_descendant_cli_fixture".into(),
                "--nocapture".into(),
            ],
            cwd,
            &env,
            b"",
            &|fresh| match exit_case {
                ExitCase::Cancel => !ready.exists(),
                ExitCase::Timeout => running(fresh),
                ExitCase::NormalZero | ExitCase::NonZero => true,
            },
            &AtomicBool::new(false),
            timeout,
            RunOptions::default(),
        )
        .unwrap();
        assert!(ready.exists(), "{mode}: {res:?}");
        assert!(res.children_reaped && !res.pipe_timed_out && res.fallback_notice.is_none());
        let info = std::fs::read_to_string(cwd.join("disclaim.info")).unwrap();
        let mut vals = info
            .split_whitespace()
            .filter_map(|kv| kv.split_once('='))
            .collect::<BTreeMap<_, _>>();
        let sup = vals.remove("sup").unwrap();
        let child = vals.remove("child").unwrap();
        let resp = vals.remove("resp").unwrap();
        assert_eq!(resp, child, "{mode}: 子进程应真正脱离归属 ({info})");
        assert_ne!(resp, sup, "{mode}: 子进程归属应不同于看守 ({info})");

        let pid: libc::pid_t = std::fs::read_to_string(cwd.join("child.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(
            process_info(pid).is_none_or(|p| p.is_zombie),
            "{mode}: 主动 setdisclaim 脱离的后代 {pid} 必须由并集跟踪回收"
        );
        let ticks_before = std::fs::read(cwd.join("ticks")).unwrap_or_default();
        thread::sleep(Duration::from_millis(120));
        assert_eq!(
            ticks_before,
            std::fs::read(cwd.join("ticks")).unwrap_or_default(),
            "{mode}: 主动 disclaim 后代回收后仍在写入"
        );
    }
}

/// 夹具：模拟中间父进程把看守 SIGSTOP 后在清理途中被 SIGKILL 杀死，验证看守忽略 SIGHUP 并完成清理。
#[test]
fn sigstop_parent_crash_helper() {
    if std::env::var("NV13_PROCESS_FIXTURE").ok().as_deref() != Some("sigstop_parent_crash") {
        return;
    }
    let cwd = std::env::current_dir().unwrap();
    let mut env = base_env(&cwd);
    env.insert("NV13_PROCESS_FIXTURE".into(), "non_apple_zsh_cancel".into());
    let cancel = AtomicBool::new(false);
    let SpawnOutcome::Spawned(sup, _pipes) = spawn_supervised(
        &self_executable(),
        &[
            "--exact".into(),
            "unix_process::responsible_tests::non_apple_cli_fixture".into(),
            "--nocapture".into(),
        ],
        &cwd,
        &env,
        &|_| true,
        &cancel,
        &SupervisorOverride::Default,
    )
    .unwrap() else {
        panic!("expected spawned supervisor");
    };
    let sup_pid = sup.sup_pid();
    let wait = Instant::now();
    while wait.elapsed() < Duration::from_secs(5) && !cwd.join("ready").exists() {
        thread::sleep(Duration::from_millis(15));
    }
    assert!(cwd.join("ready").exists());
    // 冻结看守，模拟 MOSS 正在 reap() 清理途中突然崩溃被 SIGKILL。
    assert_eq!(unsafe { libc::kill(sup_pid, libc::SIGSTOP) }, 0);
    std::fs::write(cwd.join("sup.pid"), sup_pid.to_string()).unwrap();
    std::fs::write(cwd.join("stopped"), b"1").unwrap();
    // 保持 hold_write 打开并阻塞，等待外层测试 SIGKILL 本中间父进程。
    std::mem::forget(sup);
    thread::sleep(Duration::from_secs(20));
}

#[test]
fn supervisor_survives_sighup_when_parent_killed_during_sigstop_and_reaps_all() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let mut mid = Command::new(self_executable())
        .args([
            "--exact",
            "unix_process::responsible_tests::sigstop_parent_crash_helper",
            "--nocapture",
        ])
        .current_dir(cwd)
        .env("NV13_PROCESS_FIXTURE", "sigstop_parent_crash")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let wait = Instant::now();
    while wait.elapsed() < Duration::from_secs(8) && !cwd.join("stopped").exists() {
        thread::sleep(Duration::from_millis(15));
    }
    assert!(
        cwd.join("stopped").exists(),
        "中间父进程未到达 SIGSTOP 阶段"
    );
    let sup_pid: libc::pid_t = std::fs::read_to_string(cwd.join("sup.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let bg_pid: libc::pid_t = std::fs::read_to_string(cwd.join("child.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(process_info(sup_pid).is_some_and(|p| !p.is_zombie));
    assert!(process_info(bg_pid).is_some_and(|p| !p.is_zombie));

    // 直接 SIGKILL 中间父进程：内核会向孤儿停止进程组中的看守发 SIGHUP+SIGCONT 并关闭 fd 9。
    let _ = mid.kill();
    let _ = mid.wait();

    let wait_reap = Instant::now();
    while wait_reap.elapsed() < Duration::from_secs(5)
        && (process_info(sup_pid).is_some_and(|p| !p.is_zombie)
            || process_info(bg_pid).is_some_and(|p| !p.is_zombie))
    {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        process_info(sup_pid).is_none_or(|p| p.is_zombie),
        "看守 {sup_pid} 应在清理完成后退出"
    );
    assert!(
        process_info(bg_pid).is_none_or(|p| p.is_zombie),
        "SIGSTOP 期间父进程被杀后，看守必须忽略 SIGHUP 并把后台非苹果进程 {bg_pid} 清理干净"
    );
    let ticks_before = std::fs::read(cwd.join("ticks")).unwrap_or_default();
    thread::sleep(Duration::from_millis(120));
    assert_eq!(
        ticks_before,
        std::fs::read(cwd.join("ticks")).unwrap_or_default()
    );
}

/// 夹具：CLI 后台起非苹果进程后执行 `kill(0, SIGTERM)`，验证 CLI 单独进程组不会误杀看守。
#[test]
fn cli_kill_zero_fixture() {
    if std::env::var("NV13_PROCESS_FIXTURE").ok().as_deref() != Some("kill_zero_sigterm") {
        return;
    }
    let cwd = std::env::current_dir().unwrap();
    let self_exe = self_executable();
    let bg_cmd = format!(
        "NV13_PROCESS_FIXTURE=non_apple_bg {} --exact unix_process::responsible_tests::non_apple_bg_worker --nocapture >/dev/null 2>&1 &",
        shell_single_quote(&self_exe.display().to_string()),
    );
    assert!(
        Command::new("/bin/zsh")
            .args(["-c", &bg_cmd])
            .current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    );
    let wait = Instant::now();
    while wait.elapsed() < Duration::from_secs(5) && !cwd.join("child.pid").exists() {
        thread::sleep(Duration::from_millis(10));
    }
    unsafe {
        let _ = libc::kill(0, libc::SIGTERM);
    }
    thread::sleep(Duration::from_secs(2));
}

#[test]
fn cli_kill_zero_sigterm_keeps_supervisor_alive_and_reaps_background() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let mut env = base_env(cwd);
    env.insert("NV13_PROCESS_FIXTURE".into(), "kill_zero_sigterm".into());
    let res = run_process(
        &self_executable(),
        &[
            "--exact".into(),
            "unix_process::responsible_tests::cli_kill_zero_fixture".into(),
            "--nocapture".into(),
        ],
        cwd,
        &env,
        b"",
        &|_| true,
        &AtomicBool::new(false),
        Duration::from_secs(10),
        RunOptions::default(),
    )
    .unwrap();
    assert_eq!(res.finish, Finish::ExitFailure(128 + 15), "{res:?}");
    assert_eq!(
        res.fallback_notice, None,
        "CLI 执行 kill(0, SIGTERM) 时看守必须存活且不触发后备"
    );
    assert!(res.children_reaped && !res.pipe_timed_out);
    let pid: libc::pid_t = std::fs::read_to_string(cwd.join("child.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        process_info(pid).is_none_or(|p| p.is_zombie),
        "后台进程 {pid} 必须被看守清理干净"
    );
}

/// 夹具：在独立单线程子进程里验证第二次 `alive` 检查 panic 后不残留任何挂起看守，
/// 避免 `cargo test` 同进程并行测试线程的子进程干扰 `ppid == self_pid` 断言。
#[test]
fn panic_in_second_alive_check_helper() {
    if std::env::var("NV13_PROCESS_FIXTURE").ok().as_deref() != Some("panic_second_alive") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let self_pid = unsafe { libc::getpid() };

    let calls = AtomicUsize::new(0);
    let cancel = AtomicBool::new(false);
    let env = base_env(cwd);
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = spawn_supervised(
            Path::new("/bin/sh"),
            &["-c".into(), "true".into()],
            cwd,
            &env,
            &|_| {
                let n = calls.fetch_add(1, Ordering::SeqCst);
                if n == 1 {
                    panic!("simulated panic in second alive check");
                }
                true
            },
            &cancel,
            &SupervisorOverride::Default,
        );
    }));
    assert!(caught.is_err(), "第二次 alive 检查必须触发预期 panic");
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    let leaked: Vec<_> = snapshot_all()
        .into_iter()
        .filter(|p| p.ppid == self_pid)
        .collect();
    assert!(
        leaked.is_empty(),
        "第二次 alive 检查 panic 后绝不能残留挂起或僵尸看守进程: {leaked:?}"
    );
}

#[test]
fn panic_in_second_alive_check_leaves_no_suspended_supervisor() {
    let out = Command::new(self_executable())
        .args([
            "--exact",
            "unix_process::responsible_tests::panic_in_second_alive_check_helper",
            "--nocapture",
        ])
        .env("NV13_PROCESS_FIXTURE", "panic_second_alive")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "panic 守卫子进程失败: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn auto_downgrade_and_error_paths_preserve_fallback_notice_in_runner() {
    // 1. 真实执行：自动档握手后 CLI 报告降级并杀死看守，任务记录仍包含后备提示。
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let script = r#"read -r init
echo '{"type":"control_response","response":{"subtype":"success","request_id":"moss-init"}}'
read -r mode
echo '{"type":"control_response","response":{"subtype":"success","request_id":"moss-auto","response":{"mode":"auto"}}}'
read -r prompt || exit 1
echo '{"type":"system","permissionMode":"default"}'
kill -9 $PPID
sleep 2"#;
    let outcome = run_process(
        Path::new("/bin/sh"),
        &["-c".into(), script.into()],
        cwd,
        &base_env(cwd),
        b"task",
        &|_| true,
        &AtomicBool::new(false),
        Duration::from_secs(6),
        RunOptions {
            auto: true,
            ..Default::default()
        },
    );
    let mapped = map_unix_process_outcome(Provider::ClaudeCode, outcome);
    let Err((err_kind, detail)) = mapped else {
        panic!("expected AutoUnavailable error");
    };
    assert_eq!(err_kind, AgentError::AutoUnavailable);
    assert!(
        detail.contains(FALLBACK_NOTICE),
        "自动档降级且看守被杀时记录必须保留后备提示，实际: {detail:?}"
    );

    // 2. 启动失败 / 等待失败 / 管道失败等错误路径在走过后备时同样保留后备提示。
    for failure in [
        ProcessFailure::StartFailed,
        ProcessFailure::WaitFailed,
        ProcessFailure::PipeFailed,
        ProcessFailure::ReadFailed,
    ] {
        let Err((kind, msg)) = map_unix_process_outcome(
            Provider::ClaudeCode,
            Err(ProcessError {
                failure,
                fallback_notice: Some(FALLBACK_NOTICE),
            }),
        ) else {
            panic!("expected Err");
        };
        assert_eq!(kind, AgentError::RunFailed);
        assert!(msg.contains(FALLBACK_NOTICE), "{failure:?}: {msg:?}");
    }

    // 3. 未走后备的纯自动档拒绝仍保持空输出。
    let Err((kind, msg)) = map_unix_process_outcome(
        Provider::ClaudeCode,
        Ok(ProcessResult {
            finish: Finish::AutoUnavailable,
            output: String::new(),
            truncated: false,
            children_reaped: true,
            pipe_timed_out: false,
            fallback_notice: None,
        }),
    ) else {
        panic!("expected AutoUnavailable");
    };
    assert_eq!(kind, AgentError::AutoUnavailable);
    assert!(msg.is_empty());
}

#[test]
fn fallback_reports_notice_on_all_faults_handshake_failures_path_loss_and_external_kill() {
    let fake_dir = tempfile::tempdir().unwrap();
    let wrong_handshake = fake_dir.path().join("wrong-handshake.sh");
    std::fs::write(
        &wrong_handshake,
        "#!/bin/sh\necho 'READY wrong-v99' >&8\nexit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&wrong_handshake, std::fs::Permissions::from_mode(0o700)).unwrap();

    let hung_pid_file = fake_dir.path().join("hung.pid");
    let hung_handshake = fake_dir.path().join("hung-handshake.sh");
    std::fs::write(
        &hung_handshake,
        format!(
            "#!/bin/sh\necho $$ > '{}'\n/bin/sleep 10\n",
            hung_pid_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&hung_handshake, std::fs::Permissions::from_mode(0o700)).unwrap();

    let overrides = [
        ("dlsym_missing", SupervisorOverride::DlsymMissing),
        ("disclaim_failed", SupervisorOverride::SetDisclaimFailed),
        (
            "root_not_responsible",
            SupervisorOverride::RootNotResponsible,
        ),
        ("path_missing_flag", SupervisorOverride::PathMissing),
        ("exe_replaced", SupervisorOverride::ExeIdentityMismatch),
        (
            "path_missing_real",
            SupervisorOverride::DesktopHiddenEntry {
                exe: fake_dir.path().join("nonexistent-moss-desktop"),
                protocol_tag: SUPERVISOR_PROTOCOL_TAG.to_owned(),
            },
        ),
        (
            "handshake_wrong_tag",
            SupervisorOverride::DesktopHiddenEntry {
                exe: wrong_handshake,
                protocol_tag: SUPERVISOR_PROTOCOL_TAG.to_owned(),
            },
        ),
        (
            "handshake_timeout",
            SupervisorOverride::DesktopHiddenEntry {
                exe: hung_handshake,
                protocol_tag: SUPERVISOR_PROTOCOL_TAG.to_owned(),
            },
        ),
    ];

    for (label, ov) in overrides {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let count_file = cwd.join("runs");
        let script = cwd.join("once.sh");
        std::fs::write(
            &script,
            format!("#!/bin/sh\necho x >> '{}'\necho OK\n", count_file.display()),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

        let res = run_process_with_override(
            &script,
            &[],
            cwd,
            &base_env(cwd),
            b"",
            &|_| true,
            &AtomicBool::new(false),
            Duration::from_secs(6),
            RunOptions::default(),
            &ov,
        )
        .unwrap();
        assert_eq!(res.finish, Finish::Completed, "{label}: {res:?}");
        assert_eq!(
            res.fallback_notice,
            Some(FALLBACK_NOTICE),
            "{label}: 退回扫描不得静默"
        );
        assert!(res.output.contains("OK"), "{label}: {res:?}");
        let lines = std::fs::read_to_string(&count_file)
            .unwrap()
            .lines()
            .count();
        assert_eq!(lines, 1, "{label}: 回退前不得执行 CLI 两次");
    }

    // 确认握手超时的假看守已被立刻杀掉，没有残留。
    let hung_pid: libc::pid_t = std::fs::read_to_string(&hung_pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        process_info(hung_pid).is_none_or(|p| p.is_zombie),
        "握手超时的看守进程 {hung_pid} 必须被立即终止回收"
    );

    // 看守被外部（例如完全访问档任务自身）杀掉时退回扫描回收并附带提示，且不残留子进程。
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let script = cwd.join("kill-supervisor.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\n/bin/sleep 8 >/dev/null 2>&1 &\necho $! > child.pid\nkill -9 $PPID\n/bin/sleep 8\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

    let started = Instant::now();
    let res = run_process(
        &script,
        &[],
        cwd,
        &base_env(cwd),
        b"",
        &|_| true,
        &AtomicBool::new(false),
        Duration::from_secs(10),
        RunOptions::default(),
    )
    .unwrap();
    assert!(started.elapsed() < Duration::from_secs(5), "{res:?}");
    assert_eq!(res.finish, Finish::ExitFailure(128), "{res:?}");
    assert_eq!(
        res.fallback_notice,
        Some(FALLBACK_NOTICE),
        "看守被外部杀掉必须退回扫描并如实说明"
    );
    assert!(res.children_reaped);
    let pid: libc::pid_t = std::fs::read_to_string(cwd.join("child.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        process_info(pid).is_none_or(|p| p.is_zombie),
        "后备扫描应回收留在看守进程组中的子进程 {pid}"
    );
}
