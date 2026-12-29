use super::*;
use moss_agent::Provider;
use moss_voice::settings::BuiltinAgents;
#[test]
fn agent_save_allows_disabling_with_stale_paths_and_clears_inherited_dead_cli() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = temp.path().join("runtime");
    let work = temp.path().join("work");
    std::fs::create_dir_all(&runtime).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let sensitive = [runtime];

    let old = BuiltinAgents {
        permission_mode: Default::default(),
        enabled: true,
        workspace: "C:\\old-device\\agent-work".into(),
        codex_executable: "C:\\old-device\\codex.exe".into(),
        claude_executable: "/Users/old-user/.local/bin/claude".into(),
    };

    // 1. 换电脑后直接关掉开关点保存：不被旧工作目录或旧命令路径拦住
    let mut turn_off = old.clone();
    turn_off.enabled = false;
    let saved_off = normalize_agent_save(turn_off.clone(), &old, &sensitive, |_| None).unwrap();
    assert!(!saved_off.enabled);
    assert_eq!(saved_off.workspace, turn_off.workspace);

    // 2. 换电脑后保持开启、只改新电脑的工作目录：沿用的旧失效 CLI 路径自动清空并走自动读取
    let mut migrated = old.clone();
    migrated.workspace = work.display().to_string();
    let detected_claude = temp.path().join("claude-auto");
    let saved_on = normalize_agent_save(migrated, &old, &sensitive, |kind| {
        (kind == Provider::ClaudeCode).then(|| detected_claude.clone())
    })
    .unwrap();
    assert!(saved_on.enabled);
    assert!(
        saved_on.codex_executable.is_empty(),
        "旧设备的失效 Codex 路径应清空回退自动读取"
    );
    assert!(
        saved_on.claude_executable.is_empty(),
        "旧账户的失效 Claude 路径应清空回退自动读取"
    );

    // 3. 开启状态下若用户新填了一个不存在的手动路径，照常报错拦截
    let freshly_typed_bad = BuiltinAgents {
        permission_mode: Default::default(),
        enabled: true,
        workspace: work.display().to_string(),
        codex_executable: temp
            .path()
            .join("nonexistent-codex.exe")
            .display()
            .to_string(),
        claude_executable: String::new(),
    };
    let err = normalize_agent_save(
        freshly_typed_bad,
        &BuiltinAgents::default(),
        &sensitive,
        |_| Some(detected_claude.clone()),
    )
    .unwrap_err();
    assert_eq!(err.code, "agent_config_invalid");

    // 4. 开启状态下若工作目录仍是旧电脑不存在的路径，照常报错拦截
    let stale_work = BuiltinAgents {
        permission_mode: Default::default(),
        enabled: true,
        workspace: temp.path().join("missing-work").display().to_string(),
        codex_executable: String::new(),
        claude_executable: String::new(),
    };
    assert!(
        normalize_agent_save(stale_work, &old, &sensitive, |_| Some(
            detected_claude.clone()
        ))
        .is_err()
    );
}

#[test]
fn full_access_requires_confirmation_and_mode_only_saves_preserve_paths() {
    use serde_json::json;
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host)).0.unwrap();
    let save = |input: Value| builtin.agent_save(&input);
    let initial = save(json!({"enabled":false,"workspace":"draft"})).unwrap();
    assert_eq!(initial["settings"]["permission_mode"], "ask");
    assert!(save(json!({"permission_mode":"full_access"})).is_err());
    assert_eq!(builtin.agent_status()["settings"]["permission_mode"], "ask");
    let full = save(json!({"permission_mode":"full_access","confirm_full_access":true})).unwrap();
    assert_eq!(full["settings"]["permission_mode"], "full_access");
    assert_eq!(full["settings"]["workspace"], "draft");
    let ordinary = save(json!({"enabled":false,"workspace":"changed"})).unwrap();
    assert_eq!(ordinary["settings"]["permission_mode"], "full_access");
    let reset = save(json!({"permission_mode":"unexpected"})).unwrap();
    assert_eq!(reset["settings"]["permission_mode"], "ask");
    assert_eq!(reset["settings"]["workspace"], "changed");
}
