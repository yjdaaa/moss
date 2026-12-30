//! Unix / macOS child-process tests using the current Rust test binary as a disposable fixture.
//! No real Claude/Codex model, network, shell, laser or private user files.
use super::*;
use std::{
    io::{Read, Write},
    path::PathBuf,
    process::Command,
    sync::atomic::Ordering,
};

fn fixture_environment(workspace: &Path, marker: &Path, mode: &str) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    env.insert("PATH".into(), "/usr/bin:/bin".into());
    env.insert("TMPDIR".into(), workspace.display().to_string());
    env.insert("NV13_PROCESS_FIXTURE".into(), mode.into());
    env.insert("NV13_FIXTURE_MARKER".into(), marker.display().to_string());
    env
}
/// “到时限被结束”的用例要验证的是：后台进程已经拉起、之后才到时限，整棵树都被回收。机器慢时夹具可能还没
/// 就位时限就到了，测到的便不是这件事。返回的存活检查在时限过半仍没看到 `ready` 时先停住运行循环，
/// 等夹具就位再放行；随后照常按原时限结束。只在循环里的检查（参数为假）停，启动前的检查不受影响。
pub(super) fn hold_timeout_until(ready: &Path, timeout: Duration) -> impl Fn(bool) -> bool {
    let started = std::cell::OnceCell::new();
    move |fresh| {
        if !fresh && started.get_or_init(Instant::now).elapsed() >= timeout / 2 {
            let limit = Instant::now() + Duration::from_secs(30);
            while !ready.exists() && Instant::now() < limit {
                thread::sleep(Duration::from_millis(10));
            }
        }
        true
    }
}
fn command_args(test_name: &str) -> Vec<String> {
    vec!["--exact".into(), test_name.into(), "--nocapture".into()]
}
fn self_executable() -> std::path::PathBuf {
    std::env::current_exe().unwrap()
}
fn worker_args() -> Vec<String> {
    command_args("unix_process::tests::fixture_worker")
}
fn run_mode(
    cwd: &Path,
    mode: &str,
    marker: &Path,
    stdin: &[u8],
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<ProcessResult, ProcessFailure> {
    run_fixture_process(
        &self_executable(),
        &worker_args(),
        cwd,
        &fixture_environment(cwd, marker, mode),
        stdin,
        &|| true,
        cancel,
        timeout,
    )
}

#[test]
fn fixture_worker() {
    let Ok(mode) = std::env::var("NV13_PROCESS_FIXTURE") else {
        return;
    };
    let marker = std::env::var("NV13_FIXTURE_MARKER").unwrap_or_default();
    match mode.as_str() {
        "stdin" => {
            let mut data = String::new();
            std::io::stdin().read_to_string(&mut data).unwrap();
            println!("NV13_STDIN={data}");
            eprintln!("NV13_STDERR_OK");
            eprintln!("Authorization: Bearer fixture-secret-dont-display");
        }
        "flood" => {
            let long = "Z".repeat(MAX_OUTPUT_LINE_BYTES + 200);
            std::io::stdout().write_all(long.as_bytes()).unwrap();
            std::io::stdout().write_all(b"\n").unwrap();
            for _ in 0..85 {
                std::io::stdout().write_all(&vec![b'a'; 4096]).unwrap();
                std::io::stdout().write_all(b"\n").unwrap();
                std::io::stderr().write_all(&vec![b'b'; 4096]).unwrap();
                std::io::stderr().write_all(b"\n").unwrap();
            }
            std::io::stdout().flush().unwrap();
            std::io::stderr().flush().unwrap();
        }
        "wait" => {
            std::fs::write(&marker, b"RUNNING").unwrap();
            println!("NV13_WAIT");
            std::thread::sleep(Duration::from_secs(18));
        }
        "stdin_gate" => {
            let mut data = String::new();
            std::io::stdin().read_to_string(&mut data).unwrap();
            if !data.is_empty() {
                std::fs::write(&marker, data.as_bytes()).unwrap();
            }
        }
        "spawn" => {
            // 故意不 wait：这个孙进程要在父进程退出后仍存活，验证进程组整体被结束。
            #[expect(clippy::zombie_processes, reason = "孙进程由被测的进程组清理负责回收")]
            let child = Command::new(self_executable())
                .args(command_args("unix_process::tests::fixture_grandchild"))
                .env("NV13_PROCESS_FIXTURE", "grandchild")
                .env("NV13_FIXTURE_MARKER", &marker)
                .spawn()
                .unwrap();
            std::fs::write(&marker, child.id().to_string()).unwrap();
            println!("NV13_GRANDCHILD_PID={}", child.id());
            std::thread::sleep(Duration::from_secs(18));
        }
        "detached_wait" | "detached_exit" | "broken_input" => {
            // 模拟 Claude Code 为 Bash 命令另建独立会话/进程组（setsid），并继承输出管道持续写文件。
            let mut cmd = Command::new(self_executable());
            cmd.args(command_args("unix_process::tests::fixture_grandchild"))
                .env("NV13_PROCESS_FIXTURE", "detached_tick")
                .env("NV13_FIXTURE_MARKER", &marker);
            cmd.stdin(Stdio::null());
            // SAFETY: pre_exec runs only async-signal-safe setsid() before exec.
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            #[expect(
                clippy::zombie_processes,
                reason = "脱离进程组的后代由进程树回收负责终止"
            )]
            let child = cmd.spawn().unwrap();
            std::fs::write(format!("{marker}.pid"), child.id().to_string()).unwrap();
            println!("NV13_DETACHED_PID={}", child.id());
            if mode == "broken_input" {
                std::thread::sleep(Duration::from_millis(200));
                // SAFETY: only the isolated fixture closes its own stdin.
                unsafe {
                    libc::close(libc::STDIN_FILENO);
                }
            }
            if mode == "detached_exit" {
                // 等待短暂时间让孙进程启动并被父跟踪器观测到，再让 CLI 正常退出 0。
                std::thread::sleep(Duration::from_millis(120));
            } else {
                std::thread::sleep(Duration::from_secs(18));
            }
        }
        "background" | "wrapped" => {
            let body = if mode == "background" {
                r#"sleep .15; sleep 3 >/dev/null 2>&1 & echo $! > child"#
            } else {
                r#"sleep .15; /bin/sh -c 'sleep 3 >/dev/null 2>&1 & echo $! > child'; exit 0"#
            };
            let mut shell = Command::new("/bin/sh");
            shell.args(["-c", body]);
            // SAFETY: only the async-signal-safe setsid runs after fork.
            unsafe {
                shell.pre_exec(|| {
                    if libc::setsid() < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            assert!(shell.status().unwrap().success());
            std::fs::write(&marker, "shell exited").unwrap();
            if !Path::new("normal").exists() {
                thread::sleep(Duration::from_secs(5));
            }
        }
        "pipe_holder" => {
            // 模拟刻意双 fork 且中间父进程立刻退出的极端场景：孤儿进程继续占着 stdout 写端。
            // 回收可能无法追溯该孤儿，但输出管道必须在有限时限内结束等待且不泄漏读线程。
            let status = Command::new("/usr/bin/python3")
                .args([
                    "-c",
                    r#"import os,time,sys
if os.fork(): os._exit(0)
os.setsid()
if os.fork(): os._exit(0)
for _ in range(160):
    if os.path.exists(sys.argv[1]): break
    time.sleep(.05)"#,
                    &marker,
                ])
                .status()
                .unwrap();
            assert!(status.success());
            println!("NV13_PARENT_DONE");
        }
        _ => panic!("invalid internal fixture mode"),
    }
}

#[test]
fn fixture_grandchild() {
    match std::env::var("NV13_PROCESS_FIXTURE").ok().as_deref() {
        Some("grandchild") => {
            std::thread::sleep(Duration::from_secs(18));
        }
        Some("detached_tick") => {
            let marker = std::env::var("NV13_FIXTURE_MARKER").unwrap_or_default();
            let tick_file = format!("{marker}.ticks");
            for i in 0..400 {
                let _ = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&tick_file)
                    .and_then(|mut f| writeln!(f, "{i}"));
                std::thread::sleep(Duration::from_millis(25));
            }
        }
        _ => {}
    }
}

#[test]
fn unix_environment_validation_rejects_non_whitelisted_keys() {
    let mut env = BTreeMap::new();
    env.insert("PATH".into(), "/usr/bin:/bin".into());
    env.insert("Path".into(), "/bin".into());
    assert_eq!(
        validate_environment(&env),
        Err(ProcessFailure::InvalidInput)
    );
    env.remove("Path");
    assert!(validate_environment(&env).is_ok());
    for name in [
        "MOSS_SESSION_TOKEN",
        "MCP_TOKEN",
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "RUST_LOG",
    ] {
        env.insert(name.to_owned(), "fixture-secret".into());
        assert_eq!(
            validate_environment(&env),
            Err(ProcessFailure::InvalidInput),
            "unexpected allowed key {name}"
        );
        env.remove(name);
    }
}

#[test]
fn bounded_stdout_stderr_and_stdin_are_isolated_from_argv() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().join("agent-workspace");
    std::fs::create_dir(&cwd).unwrap();
    let marker = root.path().join("ignored-marker");
    let cancel = AtomicBool::new(false);
    let data = b"hello \"quoted\" $(rm -rf fake)\n";
    let result = run_mode(
        &cwd,
        "stdin",
        &marker,
        data,
        &cancel,
        Duration::from_secs(8),
    )
    .unwrap();
    assert_eq!(result.finish, Finish::Completed, "{result:?}");
    assert!(result.output.contains("hello \"quoted\""));
    assert!(result.output.contains("NV13_STDERR_OK"));
    assert!(!result.output.contains("fixture-secret-dont-display"));
    assert!(result.output.contains("[redacted]"));
    assert!(result.children_reaped);

    let large = run_mode(
        &cwd,
        "flood",
        &marker,
        b"",
        &cancel,
        Duration::from_secs(10),
    )
    .unwrap();
    assert_eq!(large.finish, Finish::Completed, "{large:?}");
    assert!(large.truncated);
    assert!(large.output.len() <= MAX_OUTPUT_BYTES);
    assert!(
        large
            .output
            .lines()
            .all(|line| line.len() <= MAX_OUTPUT_LINE_BYTES)
    );
    assert!(large.children_reaped);
}

#[test]
fn timeout_terminates_process_group_without_survivors() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().join("agent-workspace");
    std::fs::create_dir(&cwd).unwrap();
    let marker = root.path().join("marker");
    let started = Instant::now();
    let result = run_mode(
        &cwd,
        "wait",
        &marker,
        b"",
        &AtomicBool::new(false),
        Duration::from_millis(350),
    )
    .unwrap();
    assert_eq!(result.finish, Finish::TimedOut, "{result:?}");
    assert!(result.children_reaped);
    assert!(started.elapsed() < Duration::from_secs(9));
}

#[test]
fn cancellation_kills_descendant_not_just_parent() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().join("agent-workspace");
    std::fs::create_dir(&cwd).unwrap();
    let marker = root.path().join("grandchild-pid");
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_worker = cancel.clone();
    let marker_worker = marker.clone();
    let signal = std::thread::spawn(move || {
        for _ in 0..220 {
            if let Ok(pid) = std::fs::read_to_string(&marker_worker)
                && pid.trim().parse::<u32>().is_ok()
            {
                cancel_worker.store(true, Ordering::Release);
                return;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    });
    let result = run_mode(
        &cwd,
        "spawn",
        &marker,
        b"",
        &cancel,
        Duration::from_secs(10),
    )
    .unwrap();
    signal.join().unwrap();
    assert_eq!(result.finish, Finish::Cancelled, "{result:?}");
    assert!(result.children_reaped);
    let grandchild: i32 = std::fs::read_to_string(&marker)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let probe = unsafe { libc::kill(grandchild, 0) };
    assert_eq!(
        probe, -1,
        "grandchild PID {grandchild} survived process-group cancellation"
    );
}

#[test]
fn permission_change_before_stdin_delivery_cancels_without_sending_task() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().join("agent-workspace");
    std::fs::create_dir(&cwd).unwrap();
    let marker = root.path().join("should-not-exist");
    let checks = std::sync::atomic::AtomicUsize::new(0);
    let alive = || checks.fetch_add(1, Ordering::SeqCst) == 0;
    let result = run_fixture_process(
        &self_executable(),
        &worker_args(),
        &cwd,
        &fixture_environment(&cwd, &marker, "stdin_gate"),
        b"task payload",
        &alive,
        &AtomicBool::new(false),
        Duration::from_secs(6),
    )
    .unwrap();
    assert_eq!(result.finish, Finish::Cancelled);
    assert!(result.children_reaped);
    assert!(
        !marker.exists(),
        "revoked run unexpectedly delivered task stdin"
    );
}

#[test]
fn detached_session_descendants_are_reaped_on_cancel_timeout_and_normal_exit() {
    for case in ["cancel", "timeout", "normal"] {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("agent-workspace");
        std::fs::create_dir(&cwd).unwrap();
        let marker = root.path().join(format!("detached-{case}"));
        let pid_path = PathBuf::from(format!("{}.pid", marker.display()));
        let ticks_path = PathBuf::from(format!("{}.ticks", marker.display()));
        let cancel = Arc::new(AtomicBool::new(false));

        let watcher = if case == "cancel" {
            let cancel_worker = cancel.clone();
            let pid_watch = pid_path.clone();
            let ticks_watch = ticks_path.clone();
            Some(std::thread::spawn(move || {
                for _ in 0..300 {
                    if pid_watch.exists() && ticks_watch.exists() {
                        cancel_worker.store(true, Ordering::Release);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }))
        } else {
            None
        };

        let (mode, timeout) = match case {
            "cancel" => ("detached_wait", Duration::from_secs(10)),
            "timeout" => ("detached_wait", Duration::from_millis(450)),
            _ => ("detached_exit", Duration::from_secs(10)),
        };
        let started = Instant::now();
        let running = hold_timeout_until(&ticks_path, timeout);
        let result = run_process(
            &self_executable(),
            &worker_args(),
            &cwd,
            &fixture_environment(&cwd, &marker, mode),
            b"",
            &|fresh| case != "timeout" || running(fresh),
            &cancel,
            timeout,
            RunOptions::default(),
        )
        .unwrap();
        if let Some(handle) = watcher {
            handle.join().unwrap();
        }
        assert!(
            started.elapsed() < Duration::from_secs(6),
            "{case}: 不得被脱离进程组的子进程拖住管道"
        );
        let expected_finish = match case {
            "cancel" => Finish::Cancelled,
            "timeout" => Finish::TimedOut,
            _ => Finish::Completed,
        };
        assert_eq!(result.finish, expected_finish, "{case}: {result:?}");
        assert!(result.children_reaped, "{case}: 后代必须被确认回收");
        assert!(!result.pipe_timed_out, "{case}: 管道应在回收后正常关闭");

        let detached_pid: libc::pid_t = std::fs::read_to_string(&pid_path)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let probe = unsafe { libc::kill(detached_pid, 0) };
        assert_eq!(
            probe, -1,
            "{case}: 脱离进程组的后代 PID {detached_pid} 仍在存活"
        );
        let before = std::fs::read_to_string(&ticks_path).unwrap_or_default();
        std::thread::sleep(Duration::from_millis(150));
        let after = std::fs::read_to_string(&ticks_path).unwrap_or_default();
        assert_eq!(before, after, "{case}: 回收后后代仍在继续写文件");
    }
}

#[test]
fn lingering_pipe_holder_finishes_within_drain_deadline_without_hanging() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().join("agent-workspace");
    std::fs::create_dir(&cwd).unwrap();
    let marker = root.path().join("orphan-pid");
    let started = Instant::now();
    // macOS 主路径（责任进程）可直接回收双重 fork 孤儿；此处显式走后备扫描路径以验证输出管道占用时限。
    #[cfg(target_os = "macos")]
    let result = run_process_with_override(
        &self_executable(),
        &worker_args(),
        &cwd,
        &fixture_environment(&cwd, &marker, "pipe_holder"),
        b"",
        &|_| true,
        &AtomicBool::new(false),
        Duration::from_secs(10),
        RunOptions::default(),
        &responsible::SupervisorOverride::DlsymMissing,
    )
    .unwrap();
    #[cfg(not(target_os = "macos"))]
    let result = run_mode(
        &cwd,
        "pipe_holder",
        &marker,
        b"",
        &AtomicBool::new(false),
        Duration::from_secs(10),
    )
    .unwrap();
    let elapsed = started.elapsed();
    // Ask the temporary orphan to exit without ever signalling a PID read from disk.
    std::fs::write(&marker, b"done").unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        elapsed < Duration::from_secs(4),
        "孤儿占着输出管道时任务必须按时限结束，实际耗时 {elapsed:?}"
    );
    assert_eq!(result.finish, Finish::Completed, "{result:?}");
    assert!(result.pipe_timed_out, "必须如实标记输出管道等待超时");
    assert!(result.truncated);
    assert!(result.output.contains("输出管道在结束时限内未关闭"));
}

#[test]
fn detached_command_reaped_on_write_failure_and_revocation() {
    for broken in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join("command");
        let ticks = root.path().join("command.ticks");
        let mode = if broken {
            "broken_input"
        } else {
            "detached_wait"
        };
        let started = Instant::now();
        let result = run_fixture_process(
            &self_executable(),
            &worker_args(),
            root.path(),
            &fixture_environment(root.path(), &marker, mode),
            &[42; 128 * 1024],
            &|| broken || !ticks.exists(),
            &AtomicBool::new(false),
            Duration::from_secs(10),
        )
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(6));
        assert!(ticks.exists() && result.children_reaped && !result.pipe_timed_out);
        assert_eq!(
            result.finish,
            if broken {
                Finish::ExitFailure(1)
            } else {
                Finish::Cancelled
            }
        );
        let before = std::fs::read(&ticks).unwrap();
        thread::sleep(Duration::from_millis(150));
        assert_eq!(before, std::fs::read(&ticks).unwrap());
    }
}

#[test]
fn background_shell_reaped_after_leader_exit() {
    let mut survivors = vec![];
    for mode in ["background", "wrapped"] {
        for finish in [Finish::Cancelled, Finish::TimedOut, Finish::Completed] {
            for i in 0..10 {
                let dir = tempfile::tempdir().unwrap();
                let cwd = dir.path();
                let marker = cwd.join("exited");
                if finish == Finish::Completed {
                    std::fs::write(cwd.join("normal"), "").unwrap();
                }
                let timeout = if finish == Finish::TimedOut {
                    Duration::from_millis(1000)
                } else {
                    Duration::from_secs(4)
                };
                let running = hold_timeout_until(&marker, timeout);
                let result = run_process(
                    &self_executable(),
                    &worker_args(),
                    cwd,
                    &fixture_environment(cwd, &marker, mode),
                    b"",
                    &|fresh| match finish {
                        Finish::Cancelled => !marker.exists(),
                        Finish::TimedOut => running(fresh),
                        _ => true,
                    },
                    &AtomicBool::new(false),
                    timeout,
                    RunOptions::default(),
                )
                .unwrap();
                assert!(marker.exists(), "{mode} {finish:?} #{i}: {result:?}");
                assert_eq!(result.finish, finish);
                assert!(result.children_reaped);
                let pid = std::fs::read_to_string(cwd.join("child"))
                    .unwrap()
                    .trim()
                    .parse::<i32>()
                    .unwrap();
                // Probe only. Any survivor of the broken implementation exits on its own.
                if unsafe { libc::kill(pid, 0) } == 0 {
                    survivors.push((mode, finish, i));
                }
            }
        }
    }
    assert!(
        survivors.is_empty(),
        "{} survivors: {survivors:?}",
        survivors.len()
    );
}

#[test]
fn auto_downgrade_after_prompt_stops_before_cli_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"read -r init
echo '{"type":"control_response","response":{"subtype":"success","request_id":"moss-init"}}'
read -r mode
echo '{"type":"control_response","response":{"subtype":"success","request_id":"moss-auto","response":{"mode":"auto"}}}'
read -r prompt || exit 1
echo "$prompt" > prompt
sleep .2
echo '{"type":"system","permissionMode":"default"}'
sleep 3
touch survived"#;
    let started = Instant::now();
    let result = run_process(
        Path::new("/bin/sh"),
        &["-c".into(), script.into()],
        dir.path(),
        &BTreeMap::from([("PATH".into(), "/usr/bin:/bin".into())]),
        b"test task",
        &|_| true,
        &AtomicBool::new(false),
        Duration::from_secs(6),
        RunOptions {
            auto: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        std::fs::read_to_string(dir.path().join("prompt"))
            .unwrap()
            .contains("test task")
    );
    assert_eq!(result.finish, Finish::AutoUnavailable);
    assert!(result.children_reaped && !dir.path().join("survived").exists());
    assert!(started.elapsed() < Duration::from_secs(2));
}
