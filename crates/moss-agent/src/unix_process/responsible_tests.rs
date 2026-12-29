//! macOS 责任进程看守（Scheme A）专项验收测试：
//! - 非苹果二进制 CLI → `/bin/zsh` 立即退出 → 后台非苹果进程，以及原有苹果程序三类脱逃模式
//!   （`zsh -c 'server &'`、`nohup + disown`、双重 fork + `setsid`）在停止/超时/正常退出/非零退出各 20 次全回收；
//! - 本机存在第三方签名 `node` 时额外验证 Developer ID + Hardened Runtime 非苹果后台进程全回收；
//! - 多任务并行互不误杀、MOSS 自身无关子进程不受影响、MOSS 意外关闭 fd 9 时看守主动回收后代；
//! - 退出码与信号、路径含空格、参数含空格/引号/元字符、正文含特殊字符；
//! - dlsym 缺失 / setdisclaim 失败 / 责任根不符 / 路径失效 / 二进制替换 / 握手失败 / 握手超时 /
//!   看守被外部杀掉时的后备与提示，以及无控制管道直接调用看守核心必非零退出。

use super::{
    FALLBACK_NOTICE, Finish, RunOptions,
    reap::process_info,
    responsible::{SpawnOutcome, SupervisorOverride, spawn_supervised},
    run_process, run_process_with_override,
    supervisor::{SUPERVISOR_PROTOCOL_TAG, run_supervisor_core},
};
use std::{
    collections::BTreeMap,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Barrier, atomic::AtomicBool},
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
    while wait_start.elapsed() < Duration::from_secs(5) {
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
        thread::sleep(Duration::from_secs(8));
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
        (EscapeKind::DoubleForkSetsid, ExitCase::Timeout) => Duration::from_millis(1500),
        (_, ExitCase::Timeout) => Duration::from_millis(800),
        _ => Duration::from_secs(10),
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
            &|_| !matches!(exit_case, ExitCase::Cancel) || !ready.exists(),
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
            &|_| !matches!(exit_case, ExitCase::Cancel) || !ready.exists(),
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
    let exits = [
        ExitCase::Cancel,
        ExitCase::Timeout,
        ExitCase::NormalZero,
        ExitCase::NonZero,
    ];
    let failures: Vec<String> = thread::scope(|scope| {
        let handles: Vec<_> = exits
            .into_iter()
            .map(|exit_case| {
                scope.spawn(move || {
                    let mut errs = Vec::new();
                    for iter in 0..20 {
                        if let Err(err) = verify_one_escape(kind, exit_case, iter) {
                            errs.push(err);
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
            &|_| !matches!(exit_case, ExitCase::Cancel) || !ready.exists(),
            &AtomicBool::new(false),
            if matches!(exit_case, ExitCase::Timeout) {
                Duration::from_millis(800)
            } else {
                Duration::from_secs(10)
            },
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
    let script = cwd.join("double-fork-pipe.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n/usr/bin/python3 -c 'import os,time,sys\nif os.fork(): os._exit(0)\nos.setsid()\nif os.fork(): os._exit(0)\nopen(\"orphan.pid\",\"w\").write(str(os.getpid()))\nfor _ in range(160):\n    if os.path.exists(sys.argv[1]): break\n    time.sleep(0.05)' '{}'\nwhile [ ! -s orphan.pid ]; do /bin/sleep 0.01; done\necho PARENT_DONE\n",
            marker.display()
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
        Duration::from_secs(10),
        RunOptions::default(),
    )
    .unwrap();
    assert_eq!(result.finish, Finish::Completed, "{result:?}");
    assert!(result.children_reaped, "{result:?}");
    assert!(!result.pipe_timed_out, "孤儿已被责任回收，管道应立即关闭");
    assert!(result.fallback_notice.is_none());
    assert!(result.output.contains("PARENT_DONE"));
    assert!(started.elapsed() < Duration::from_secs(4));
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
    // 无有效 fd 8 / 9 管道时直接返回非零退出码 64，不能被当成通用启动器。
    assert_eq!(run_supervisor_core(), 64);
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
