//! 审查返工回归测试：单任务并发上限、探测期打断 0 启动、自动档握手后切档 0 写入、
//! 启动失败与重启恢复名额释放、中文审批摘要。
use super::*;
use laser_api::approval::ApprovalService;
use laser_contracts::{ApprovalStatus, builtin_material_library};
use std::sync::{
    Barrier,
    atomic::{AtomicUsize, Ordering as AtomicOrdering},
};

struct TestFixture {
    _dir: tempfile::TempDir,
    db: Arc<Mutex<RuntimeDb>>,
    approvals: Arc<ApprovalService>,
    api: Arc<ApiService>,
    settings_path: PathBuf,
    workdir: PathBuf,
}

impl TestFixture {
    fn new(provider: Provider, mode: Mode) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Mutex::new(RuntimeDb::open_memory().unwrap()));
        let approvals = Arc::new(ApprovalService::new(db.clone()));
        let api = Arc::new(
            ApiService::new(
                laser_runtime::LaserSettings {
                    default_connection_mode: "network".into(),
                    engraving_mode: "raster".into(),
                    web_host: "127.0.0.1".into(),
                    web_port: 9666,
                    material_params_file: None,
                },
                builtin_material_library(),
            )
            .with_runtime_db(db.clone())
            .with_approval_service(approvals.clone())
            .with_strict_mode(true),
        );
        db.lock()
            .unwrap()
            .voice_device_seen("d", "c", "", "", "", 100.0)
            .unwrap();
        api.set_voice_device_status("d", laser_runtime::VOICE_DEVICE_ALLOWED, 101.0)
            .unwrap();
        let workdir = dir.path().join("agent-workspace");
        std::fs::create_dir(&workdir).unwrap();
        let binary = dir.path().join(provider.expected_binary());
        std::fs::write(&binary, b"fixture").unwrap();
        let mut settings = moss_voice::settings::VoiceSettings::default();
        settings.builtin_agents = moss_voice::settings::BuiltinAgents {
            permission_mode: mode,
            enabled: true,
            workspace: workdir.to_string_lossy().into_owned(),
            codex_executable: if provider == Provider::Codex {
                binary.to_string_lossy().into_owned()
            } else {
                String::new()
            },
            claude_executable: if provider == Provider::ClaudeCode {
                binary.to_string_lossy().into_owned()
            } else {
                String::new()
            },
        };
        let settings_path = dir.path().join("settings.json");
        moss_voice::settings::save(&settings_path, &settings).unwrap();
        Self {
            _dir: dir,
            db,
            approvals,
            api,
            settings_path,
            workdir,
        }
    }

    fn ctx(&self) -> CallerContext {
        CallerContext::Voice {
            device_id: "d".into(),
            session_id: "s".into(),
        }
    }
}

const CODEX_HELP: &str = "--ask-for-approval --sandbox workspace-write read-only danger-full-access --ignore-user-config --ignore-rules --ephemeral --skip-git-repo-check --cd --json --color";
#[cfg(unix)]
const CLAUDE_HELP: &str = "--print --restricted --permission-mode acceptEdits plan auto bypassPermissions --input-format --permission-prompts --tools --strict-mcp-config --mcp-config --setting-sources --no-session-persistence --output-format --verbose";

fn approval_http(api: &ApiService, path: &str, digest: &str) -> (u16, Value) {
    let body = json!({"digest":digest}).to_string();
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    let response = api.handle_http_with_ctx(req.as_bytes(), CallerContext::Desktop);
    let cut = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let status = String::from_utf8_lossy(&response[..cut])
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (
        status,
        serde_json::from_slice(&response[cut + 4..]).unwrap(),
    )
}

#[test]
fn forty_concurrent_calls_only_launch_one_and_leave_no_reusable_approvals() {
    concurrent_calls(false);
}

#[test]
fn failed_terminal_write_releases_only_ended_worker_before_forty_calls() {
    concurrent_calls(true);
}

fn concurrent_calls(fail_finish: bool) {
    let fx = TestFixture::new(Provider::Codex, Mode::AcceptEdits);
    let _permit = fx.api.register_voice_session("d", "c", "s").unwrap();
    let started = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(AtomicBool::new(false));
    struct HeldRunner {
        started: Arc<AtomicUsize>,
        release: Arc<AtomicBool>,
    }
    impl AgentRunner for HeldRunner {
        fn run(
            &self,
            plan: &AgentPlan,
            alive: &dyn Fn() -> bool,
        ) -> Result<String, (AgentError, String)> {
            if plan.stdin == "fail-finish" {
                return Ok("lost-result".into());
            }
            self.started.fetch_add(1, AtomicOrdering::SeqCst);
            let t0 = std::time::Instant::now();
            while alive() && !self.release.load(Ordering::Acquire) && t0.elapsed().as_secs() < 5 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Ok("done".into())
        }
    }
    let manager = AgentCoordinator::fake_for_tests(
        &fx.api,
        fx.db.clone(),
        fx.settings_path.clone(),
        vec![],
        [
            Some(CapabilitySnapshot {
                version: "codex-cli 0.180.0".into(),
                help: CODEX_HELP.into(),
            }),
            None,
        ],
        Arc::new(HeldRunner {
            started: started.clone(),
            release: release.clone(),
        }),
    );
    fx.api.set_agent_runs(manager).unwrap();

    if fail_finish {
        fx.db
            .lock()
            .unwrap()
            .test_execute_batch(
                "CREATE TEMP TRIGGER fail_finish BEFORE UPDATE ON voice_agent_runs
             WHEN NEW.output='lost-result' BEGIN SELECT RAISE(ABORT, 'test write failure'); END;",
            )
            .unwrap();
        let first =
            fx.api
                .call_agent_tool(&fx.ctx(), "agent_codex", &json!({"task":"fail-finish"}));
        assert!(first.success);
        let since = std::time::Instant::now();
        while fx.db.lock().unwrap().has_running_agent_run().unwrap() {
            assert!(
                since.elapsed().as_secs() < 3,
                "failed finish left a permanent running slot"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let runs = fx.db.lock().unwrap().agent_runs(1).unwrap();
        assert_eq!(runs[0].status, "result_unknown");
    }

    let barrier = Arc::new(Barrier::new(40));
    let results: Vec<ToolCallResult> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..40)
            .map(|idx| {
                let api = fx.api.clone();
                let ctx = fx.ctx();
                let barrier = barrier.clone();
                scope.spawn(move || {
                    barrier.wait();
                    api.call_agent_tool(&ctx, "agent_codex", &json!({"task": format!("job-{idx}")}))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    let ok_count = results.iter().filter(|r| r.success).count();
    let rejected: Vec<_> = results.iter().filter(|r| !r.success).collect();
    assert_eq!(ok_count, 1, "40 并发调用只能启动 1 个: {results:?}");
    assert_eq!(rejected.len(), 39);
    for item in &rejected {
        assert!(
            item.result
                .contains("已有一个 Agent 任务在运行，等它结束或先停止"),
            "被拒提示不对: {}",
            item.result
        );
    }
    assert!(
        fx.approvals
            .list(Some(ApprovalStatus::Pending), 100)
            .unwrap()
            .is_empty()
    );
    assert!(
        fx.approvals
            .list(Some(ApprovalStatus::Approved), 100)
            .unwrap()
            .is_empty(),
        "被拒的请求不能残留可复用的 Approved 审批"
    );

    release.store(true, Ordering::Release);
    let t0 = std::time::Instant::now();
    while fx.db.lock().unwrap().has_running_agent_run().unwrap() {
        assert!(t0.elapsed().as_secs() < 5);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(started.load(AtomicOrdering::SeqCst), 1);

    // 结束后名额释放，新任务可以再次运行
    let next = fx
        .api
        .call_agent_tool(&fx.ctx(), "agent_codex", &json!({"task": "after-finish"}));
    assert!(next.success, "{}", next.result);
    let t0 = std::time::Instant::now();
    while fx.db.lock().unwrap().has_running_agent_run().unwrap() {
        assert!(t0.elapsed().as_secs() < 5);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(started.load(AtomicOrdering::SeqCst), 2);
}

#[test]
fn ask_mode_summary_restores_chinese_copy_and_busy_rejects_second_approval() {
    let fx = TestFixture::new(Provider::Codex, Mode::Ask);
    let _permit = fx.api.register_voice_session("d", "c", "s").unwrap();
    let release = Arc::new(AtomicBool::new(false));
    struct HeldRunner(Arc<AtomicBool>);
    impl AgentRunner for HeldRunner {
        fn run(
            &self,
            _: &AgentPlan,
            alive: &dyn Fn() -> bool,
        ) -> Result<String, (AgentError, String)> {
            let t0 = std::time::Instant::now();
            while alive() && !self.0.load(Ordering::Acquire) && t0.elapsed().as_secs() < 5 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Ok("ok".into())
        }
    }
    let manager = AgentCoordinator::fake_for_tests(
        &fx.api,
        fx.db.clone(),
        fx.settings_path.clone(),
        vec![],
        [
            Some(CapabilitySnapshot {
                version: "codex-cli 0.180.0".into(),
                help: CODEX_HELP.into(),
            }),
            None,
        ],
        Arc::new(HeldRunner(release.clone())),
    );
    fx.api.set_agent_runs(manager).unwrap();

    assert!(
        fx.api
            .call_agent_tool(&fx.ctx(), "agent_codex", &json!({"task": "first"}))
            .success
    );
    assert!(
        fx.api
            .call_agent_tool(&fx.ctx(), "agent_codex", &json!({"task": "second"}))
            .success
    );
    let pending = fx.approvals.list(Some(ApprovalStatus::Pending), 5).unwrap();
    assert_eq!(pending.len(), 2);
    assert!(
        pending[0].summary.contains("（可修改该目录的文件）"),
        "Ask 摘要应恢复中文原文案: {}",
        pending[0].summary
    );
    assert!(!pending[0].summary.contains("（ask）"));

    // 批准第一条开始运行
    let (s1, _) = approval_http(
        &fx.api,
        &format!("/v1/approvals/{}/approve", pending[0].approval_id),
        &pending[0].digest,
    );
    assert_eq!(s1, 200);
    // 第一条运行中时批准第二条：原子拒绝，且第二条审批变为 Failed 不可再次使用
    let (s2, body2) = approval_http(
        &fx.api,
        &format!("/v1/approvals/{}/approve", pending[1].approval_id),
        &pending[1].digest,
    );
    assert_eq!(s2, 409, "{body2}");
    assert_eq!(body2["detail"]["error_code"], "agent_busy");
    assert!(
        body2["result"]
            .as_str()
            .unwrap_or("")
            .contains("已有一个 Agent 任务在运行")
    );
    assert_eq!(
        fx.approvals.get(&pending[1].approval_id).unwrap().status,
        ApprovalStatus::Failed
    );
    release.store(true, Ordering::Release);
    let t0 = std::time::Instant::now();
    while fx.db.lock().unwrap().has_running_agent_run().unwrap() {
        assert!(t0.elapsed().as_secs() < 5);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // 即使第一条跑完了，之前被拒的第二条审批也不得复用
    let (s2_retry, _) = approval_http(
        &fx.api,
        &format!("/v1/approvals/{}/approve", pending[1].approval_id),
        &pending[1].digest,
    );
    assert_eq!(s2_retry, 409);

    // 验证其余四档的中文审批摘要名称
    for (mode, label) in [
        (Mode::AcceptEdits, "（接受编辑）"),
        (Mode::Plan, "（仅计划）"),
        (Mode::Auto, "（自动）"),
        (Mode::FullAccess, "（完全访问）"),
    ] {
        let mut settings = moss_voice::settings::load(&fx.settings_path);
        settings.builtin_agents.permission_mode = mode;
        moss_voice::settings::save(&fx.settings_path, &settings).unwrap();
        let res =
            fx.api
                .call_agent_tool(&fx.ctx(), "agent_codex", &json!({"task": "check-summary"}));
        assert!(res.success, "{mode:?}: {}", res.result);
        let detail: Value = serde_json::from_str(res.detail.as_deref().unwrap()).unwrap();
        let aid = detail["result"]["approval_id"].as_str().unwrap();
        let rec = fx.approvals.get(aid).unwrap();
        assert!(rec.summary.contains(label), "{mode:?}: {}", rec.summary);
        let t0 = std::time::Instant::now();
        while fx.db.lock().unwrap().has_running_agent_run().unwrap() {
            assert!(t0.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

#[test]
fn interrupting_during_cli_probe_results_in_zero_launches() {
    let fx = TestFixture::new(Provider::Codex, Mode::AcceptEdits);
    let _permit = fx.api.register_voice_session("d", "c", "s").unwrap();
    let live_flag = Arc::new(AtomicBool::new(true));
    let runner_calls = Arc::new(AtomicUsize::new(0));
    let (probe_entered_tx, probe_entered_rx) = std::sync::mpsc::sync_channel::<()>(1);
    let (probe_release_tx, probe_release_rx) = std::sync::mpsc::sync_channel::<()>(1);
    let probe_release_rx = Arc::new(Mutex::new(probe_release_rx));

    struct CountRunner(Arc<AtomicUsize>);
    impl AgentRunner for CountRunner {
        fn run(&self, _: &AgentPlan, _: &dyn Fn() -> bool) -> Result<String, (AgentError, String)> {
            self.0.fetch_add(1, AtomicOrdering::SeqCst);
            Ok("should not run".into())
        }
    }

    let probe: CapabilityProbe = Arc::new(move |_, _| {
        let _ = probe_entered_tx.send(());
        let _ = probe_release_rx.lock().unwrap().recv();
        Some(CapabilitySnapshot {
            version: "codex-cli 0.180.0".into(),
            help: CODEX_HELP.into(),
        })
    });
    let manager = Arc::new_cyclic(|me| AgentCoordinator {
        epoch: Default::default(),
        bench_active: Arc::new(|_| false),
        last_finish: Mutex::new(None),
        api: Arc::downgrade(&fx.api),
        db: fx.db.clone(),
        settings_file: fx.settings_path.clone(),
        sensitive: vec![],
        probe,
        detector: Arc::new(|_| None),
        snapshots: Mutex::new(HashMap::new()),
        runner: Arc::new(CountRunner(runner_calls.clone())),
        running: Mutex::new(HashMap::new()),
        finished_metrics: Mutex::new(HashMap::new()),
        me: me.clone(),
    });
    fx.api.set_agent_runs(manager).unwrap();

    let api = fx.api.clone();
    let ctx = fx.ctx();
    let flag_for_call = live_flag.clone();
    let handle = std::thread::spawn(move || {
        let live: laser_contracts::request_scope::TurnLiveCheck =
            Arc::new(move || flag_for_call.load(Ordering::Acquire));
        let _scope =
            laser_contracts::request_scope::enter_with_live(std::time::Instant::now(), Some(live));
        api.call_agent_tool(&ctx, "agent_codex", &json!({"task": "probed-task"}))
    });

    probe_entered_rx.recv().unwrap();
    // 探测期间用户打断/撤回本轮
    live_flag.store(false, Ordering::Release);
    probe_release_tx.send(()).unwrap();

    let res = handle.join().unwrap();
    assert!(!res.success, "探测期间被打断不得启动: {res:?}");
    assert_eq!(runner_calls.load(AtomicOrdering::SeqCst), 0);
    assert!(fx.db.lock().unwrap().agent_runs(10).unwrap().is_empty());
    assert!(fx.approvals.list(None, 20).unwrap().is_empty());
}

#[test]
fn slot_is_released_after_launch_failure_panic_and_restart_recovery() {
    let fx = TestFixture::new(Provider::Codex, Mode::AcceptEdits);
    let _permit = fx.api.register_voice_session("d", "c", "s").unwrap();
    let mode_switch = Arc::new(AtomicUsize::new(0));
    struct FlakyRunner(Arc<AtomicUsize>);
    impl AgentRunner for FlakyRunner {
        fn run_with_hooks(
            &self,
            plan: &AgentPlan,
            alive: &dyn Fn(bool) -> bool,
            _: Option<Arc<crate::AgentLiveProgress>>,
            on_launched: Option<&dyn Fn(Result<(), AgentError>)>,
        ) -> Result<String, (AgentError, String)> {
            if plan.stdin == "spawn-failure" {
                return Err((AgentError::RunFailed, String::new()));
            }
            on_launched.unwrap()(Ok(()));
            self.run(plan, &|| alive(false))
        }
        fn run(&self, _: &AgentPlan, _: &dyn Fn() -> bool) -> Result<String, (AgentError, String)> {
            match self.0.fetch_add(1, AtomicOrdering::SeqCst) {
                0 => Err((AgentError::RunFailed, String::new())),
                1 => panic!("simulated worker panic"),
                _ => Ok("recovered-ok".into()),
            }
        }
    }
    let manager = AgentCoordinator::fake_for_tests(
        &fx.api,
        fx.db.clone(),
        fx.settings_path.clone(),
        vec![],
        [
            Some(CapabilitySnapshot {
                version: "codex-cli 0.180.0".into(),
                help: CODEX_HELP.into(),
            }),
            None,
        ],
        Arc::new(FlakyRunner(mode_switch)),
    );
    fx.api.set_agent_runs(manager).unwrap();

    // Failure before confirming launch must fail the call and release its slot.
    let failed =
        fx.api
            .call_agent_tool(&fx.ctx(), "agent_codex", &json!({"task": "spawn-failure"}));
    assert!(!failed.success);
    let t0 = std::time::Instant::now();
    while fx.db.lock().unwrap().has_running_agent_run().unwrap() {
        assert!(t0.elapsed().as_secs() < 5);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        fx.db.lock().unwrap().agent_runs(1).unwrap()[0].status,
        "failed"
    );

    // 1. 普通运行失败后名额释放
    let r1 = fx
        .api
        .call_agent_tool(&fx.ctx(), "agent_codex", &json!({"task": "fail-once"}));
    assert!(r1.success);
    let t0 = std::time::Instant::now();
    while fx.db.lock().unwrap().has_running_agent_run().unwrap() {
        assert!(t0.elapsed().as_secs() < 5);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    // 2. 工作线程 panic 后 RunSlotGuard 自动收口并释放名额
    let r2 = fx
        .api
        .call_agent_tool(&fx.ctx(), "agent_codex", &json!({"task": "panic-once"}));
    assert!(r2.success);
    let t0 = std::time::Instant::now();
    while fx.db.lock().unwrap().has_running_agent_run().unwrap() {
        assert!(t0.elapsed().as_secs() < 5);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    // 3. 模拟 MOSS 崩溃留下的运行中记录：未恢复前阻塞，重启恢复后立即释放名额
    fx.db
        .lock()
        .unwrap()
        .insert_agent_run(&AgentRunRecord {
            id: "orphaned-run".into(),
            approval_id: "orphaned-apr".into(),
            provider: "codex".into(),
            permission_mode: Mode::AcceptEdits,
            workspace: fx.workdir.to_string_lossy().into_owned(),
            task_digest: "a".repeat(64),
            config_revision: "b".repeat(64),
            status: "running".into(),
            output: String::new(),
            truncated: false,
            started_at: 1.0,
            finished_at: None,
            error_code: None,
        })
        .unwrap();
    let blocked = fx
        .api
        .call_agent_tool(&fx.ctx(), "agent_codex", &json!({"task": "blocked"}));
    assert!(!blocked.success);
    assert!(blocked.result.contains("已有一个 Agent 任务在运行"));

    fx.approvals.recover_after_restart().unwrap();
    assert!(!fx.db.lock().unwrap().has_running_agent_run().unwrap());

    let r3 = fx
        .api
        .call_agent_tool(&fx.ctx(), "agent_codex", &json!({"task": "after-restart"}));
    assert!(r3.success, "{}", r3.result);
    let t0 = std::time::Instant::now();
    while fx.db.lock().unwrap().has_running_agent_run().unwrap() {
        assert!(t0.elapsed().as_secs() < 5);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let runs = fx.db.lock().unwrap().agent_runs(10).unwrap();
    assert_eq!(runs[0].status, "completed");
}

#[cfg(unix)]
#[test]
fn switching_mode_after_auto_handshake_writes_zero_task_bytes() {
    use std::os::unix::fs::PermissionsExt;
    let fx = TestFixture::new(Provider::ClaudeCode, Mode::Auto);
    let _permit = fx.api.register_voice_session("d", "c", "s").unwrap();
    let ready_marker = fx._dir.path().join("handshake-ready");
    let proceed_marker = fx._dir.path().join("proceed");
    let prompt_file = fx._dir.path().join("task-prompt");

    let script_path = fx._dir.path().join("fake-claude-auto.sh");
    // 假 CLI：先等待 220ms（确保监控轮询已走过 4+ 次、1 秒缓存处于温热态），再发 ready 标记等主线程切档，
    // 切档完成后才回确认 auto 并把后续 stdin 写入 prompt_file。
    let script = format!(
        "#!/bin/sh\nread -r init || exit 1\necho '{{\"type\":\"control_response\",\"response\":{{\"subtype\":\"success\",\"request_id\":\"moss-init\"}}}}'\nread -r mode || exit 1\nsleep 0.22\ntouch '{ready}'\nwhile [ ! -f '{proceed}' ]; do sleep 0.01; done\necho '{{\"type\":\"control_response\",\"response\":{{\"subtype\":\"success\",\"request_id\":\"moss-auto\",\"response\":{{\"mode\":\"auto\"}}}}}}'\ncat > '{prompt}'\n",
        ready = ready_marker.display(),
        proceed = proceed_marker.display(),
        prompt = prompt_file.display(),
    );
    std::fs::write(&script_path, script).unwrap();
    std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o700)).unwrap();

    // 复用真实 worker::spawn_worker + alive(fresh) + unix_process::run_process + cli_io::Input::advance，
    // 仅将可执行文件指向本测试脚本以避开 executable() 对 #! 脚本的正式拦截。
    struct AutoScriptRunner(PathBuf);
    impl AgentRunner for AutoScriptRunner {
        fn run(&self, _: &AgentPlan, _: &dyn Fn() -> bool) -> Result<String, (AgentError, String)> {
            unreachable!()
        }
        fn run_with_hooks(
            &self,
            plan: &AgentPlan,
            alive: &dyn Fn(bool) -> bool,
            progress: Option<Arc<crate::AgentLiveProgress>>,
            on_launched: Option<&dyn Fn(Result<(), AgentError>)>,
        ) -> Result<String, (AgentError, String)> {
            let never = AtomicBool::new(false);
            let res = crate::unix_process::run_process(
                &self.0,
                &plan.argv,
                &plan.workspace,
                &plan.env,
                plan.stdin.as_bytes(),
                alive,
                &never,
                std::time::Duration::from_secs(10),
                crate::RunOptions {
                    progress,
                    auto: true,
                    max_processes: 256,
                    on_launched,
                },
            )
            .map_err(|_| (AgentError::RunFailed, String::new()))?;
            match res.finish {
                crate::unix_process::Finish::Completed => Ok(res.output),
                crate::unix_process::Finish::Cancelled => {
                    Err((AgentError::PermissionExpired, res.output))
                }
                crate::unix_process::Finish::AutoUnavailable => {
                    Err((AgentError::AutoUnavailable, res.output))
                }
                crate::unix_process::Finish::TimedOut => Err((AgentError::TimedOut, res.output)),
                crate::unix_process::Finish::ExitFailure(_) => {
                    Err((AgentError::RunFailed, res.output))
                }
            }
        }
    }

    let manager = AgentCoordinator::fake_for_tests(
        &fx.api,
        fx.db.clone(),
        fx.settings_path.clone(),
        vec![],
        [
            None,
            Some(CapabilitySnapshot {
                version: "2.1.354 (Claude Code)".into(),
                help: CLAUDE_HELP.into(),
            }),
        ],
        Arc::new(AutoScriptRunner(script_path)),
    );
    fx.api.set_agent_runs(manager.clone()).unwrap();

    let api = fx.api.clone();
    let ctx = fx.ctx();
    let handle = std::thread::spawn(move || {
        api.call_agent_tool(
            &ctx,
            "agent_claude_code",
            &json!({"task": "SENSITIVE_AUTO_TASK"}),
        )
    });

    let t0 = std::time::Instant::now();
    while !ready_marker.exists() {
        assert!(t0.elapsed().as_secs() < 5, "假 CLI 未进入握手阶段");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // 握手后、写正文前立刻切档（处于 1 秒缓存窗口内）
    let mut settings = moss_voice::settings::load(&fx.settings_path);
    settings.builtin_agents.permission_mode = Mode::Plan;
    moss_voice::settings::save(&fx.settings_path, &settings).unwrap();
    manager.epoch.lock().unwrap().invalidate();
    std::fs::write(&proceed_marker, b"go").unwrap();

    let res = handle.join().unwrap();
    assert!(!res.success, "握手后切档必须拒绝: {res:?}");
    let t0 = std::time::Instant::now();
    while fx.db.lock().unwrap().has_running_agent_run().unwrap() {
        assert!(t0.elapsed().as_secs() < 5);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let body = std::fs::read_to_string(&prompt_file).unwrap_or_default();
    assert!(
        !body.contains("SENSITIVE_AUTO_TASK"),
        "切档后绝不能写入任务正文: {body:?}"
    );
}
