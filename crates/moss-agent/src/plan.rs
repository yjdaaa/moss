use super::*;
use sha2::{Digest, Sha256};
#[derive(Debug, Clone)]
pub struct AgentPlan {
    pub provider: Provider,
    pub mode: Mode,
    pub executable: PathBuf,
    pub workspace: PathBuf,
    pub argv: Vec<String>,
    pub stdin: String,
    pub env: BTreeMap<String, String>,
    pub config_revision: String,
}
/// 仅在指定选项（如 `--permission-mode` / `--sandbox`）到下一个 `--` 长选项的区间内核对取值，
/// 避免 `--autocompact <auto|tokens>` 等其他参数里的同名单词把不支持的模式误判为支持。
fn lists_option_value(help: &str, option_flag: &str, value: &str) -> bool {
    let mut in_option = false;
    for token in
        help.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'))
    {
        if token.is_empty() {
            continue;
        }
        if token == option_flag {
            in_option = true;
            continue;
        }
        if in_option {
            if token.starts_with("--") {
                in_option = false;
            } else if token == value {
                return true;
            }
        }
    }
    false
}
pub fn build_plan(
    provider: Provider,
    mode: Mode,
    binary: PathBuf,
    workdir: PathBuf,
    task: &str,
    version: &str,
    help: &str,
) -> Result<AgentPlan, AgentError> {
    if task.trim().is_empty() || task.chars().count() > MAX_TASK_CHARS {
        return Err(AgentError::TaskInvalid);
    }
    parse_help(provider, version, help)?;
    let sandbox = match mode {
        Mode::Plan => "read-only",
        Mode::FullAccess => "danger-full-access",
        _ => "workspace-write",
    };
    let permission = match mode {
        Mode::Ask | Mode::AcceptEdits => "acceptEdits",
        Mode::Plan => "plan",
        Mode::Auto => "auto",
        Mode::FullAccess => "bypassPermissions",
    };
    if provider == Provider::ClaudeCode
        && mode == Mode::Auto
        && (!lists_flag(help, "--input-format")
            || !lists_option_value(help, "--permission-mode", "auto"))
    {
        return Err(AgentError::AutoUnavailable);
    }
    let supported = match provider {
        Provider::Codex => lists_option_value(help, "--sandbox", sandbox),
        Provider::ClaudeCode => lists_option_value(help, "--permission-mode", permission),
    };
    if !supported {
        return Err(AgentError::CapabilityMissing);
    }
    let argv: Vec<String> = match provider {
        Provider::Codex => vec![
            "--ask-for-approval",
            "never",
            "exec",
            "--sandbox",
            sandbox,
            "--ignore-user-config",
            "--ignore-rules",
            "--ephemeral",
            "--skip-git-repo-check",
            "--cd",
            workdir.to_str().ok_or(AgentError::PathRejected)?,
            "--json",
            "--color",
            "never",
            "-",
        ],
        Provider::ClaudeCode => {
            let mut args = vec!["--print"];
            if matches!(mode, Mode::Ask | Mode::AcceptEdits | Mode::Plan) {
                args.push("--restricted");
            }
            args.extend([
                "--permission-mode",
                permission,
                "--permission-prompts",
                "none",
            ]);
            match mode {
                Mode::Ask | Mode::AcceptEdits => {
                    args.extend(["--tools", "Read,Glob,Grep,Edit,Write"])
                }
                Mode::Plan => args.extend(["--tools", "Read,Glob,Grep"]),
                Mode::Auto => args.extend(["--input-format", "stream-json"]),
                Mode::FullAccess => {}
            }
            args.extend([
                "--strict-mcp-config",
                "--mcp-config",
                "{\"mcpServers\":{}}",
                "--setting-sources",
                "",
                "--no-session-persistence",
                "--output-format",
                "stream-json",
                "--verbose",
            ]);
            args
        }
    }
    .into_iter()
    .map(str::to_owned)
    .collect();
    // The eventual runner must clear inherited env and set ONLY these explicitly.
    let env = minimal_env();
    let mut hash = Sha256::new();
    for value in [
        provider.as_str(),
        mode.as_str(),
        binary.to_string_lossy().as_ref(),
        workdir.to_string_lossy().as_ref(),
        version,
    ] {
        hash.update(value.as_bytes());
        hash.update([0]);
    }
    for value in &argv {
        hash.update(value.as_bytes());
        hash.update([0]);
    }
    Ok(AgentPlan {
        provider,
        mode,
        executable: binary,
        workspace: workdir,
        argv,
        stdin: task.to_owned(),
        env,
        config_revision: format!("{:x}", hash.finalize()),
    })
}
/// Windows Job Object 每任务进程上限：可执行命令的档位（Codex 全档及 Claude 自动/完全访问）放宽到 256，
/// 其余仅读写文件的受限档位维持 8；关闭即结束整个进程树的约束不变。
pub fn job_process_limit(provider: Provider, mode: Mode) -> u32 {
    match (provider, mode) {
        (Provider::Codex, _) | (Provider::ClaudeCode, Mode::Auto | Mode::FullAccess) => 256,
        (Provider::ClaudeCode, Mode::Ask | Mode::AcceptEdits | Mode::Plan) => 8,
    }
}
pub fn intent_digest(plan: &AgentPlan) -> String {
    let mut sha = Sha256::new();
    for value in [
        plan.provider.as_str(),
        plan.config_revision.as_str(),
        plan.stdin.as_str(),
    ] {
        sha.update(value.as_bytes());
        sha.update([0]);
    }
    format!("{:x}", sha.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    const CLAUDE: &str = "--print --restricted --permission-mode acceptEdits plan auto bypassPermissions --input-format --permission-prompts --tools --strict-mcp-config --mcp-config --setting-sources --no-session-persistence --output-format --verbose";
    const CODEX: &str = "--ask-for-approval --sandbox workspace-write read-only danger-full-access --ignore-user-config --ignore-rules --ephemeral --skip-git-repo-check --cd --json --color";

    #[test]
    fn old_and_unknown_permissions_always_ask() {
        for raw in [
            r#"{"enabled":true}"#,
            r#"{"permission_mode":"full"}"#,
            r#"{"permission_mode":true}"#,
            r#"{"permission_mode":null}"#,
        ] {
            let settings: moss_voice::settings::BuiltinAgents = serde_json::from_str(raw).unwrap();
            assert_eq!(settings.permission_mode, Mode::Ask);
        }
        // 其他选项里出现 auto（例如 --autocompact <auto|tokens>）不得冒充 --permission-mode auto
        let no_auto_mode = format!(
            "--autocompact <auto|tokens> {}",
            CLAUDE.replace(" auto ", " ")
        );
        assert_eq!(
            build_plan(
                Provider::ClaudeCode,
                Mode::Auto,
                "claude".into(),
                "work".into(),
                "task",
                "2.1",
                &no_auto_mode
            )
            .unwrap_err(),
            AgentError::AutoUnavailable
        );
    }

    #[test]
    fn build_plan_covers_all_five_modes_for_both_providers() {
        let mut codex_revs = std::collections::BTreeSet::new();
        let mut claude_revs = std::collections::BTreeSet::new();
        for (mode, sandbox, permission, tools, stream_in) in [
            (
                Mode::Ask,
                "workspace-write",
                "acceptEdits",
                Some("Read,Glob,Grep,Edit,Write"),
                false,
            ),
            (
                Mode::AcceptEdits,
                "workspace-write",
                "acceptEdits",
                Some("Read,Glob,Grep,Edit,Write"),
                false,
            ),
            (
                Mode::Plan,
                "read-only",
                "plan",
                Some("Read,Glob,Grep"),
                false,
            ),
            (Mode::Auto, "workspace-write", "auto", None, true),
            (
                Mode::FullAccess,
                "danger-full-access",
                "bypassPermissions",
                None,
                false,
            ),
        ] {
            let codex_plan = build_plan(
                Provider::Codex,
                mode,
                "codex".into(),
                "work".into(),
                "inspect",
                "codex-cli 0.180.0",
                CODEX,
            )
            .unwrap();
            assert!(
                codex_plan
                    .argv
                    .windows(2)
                    .any(|w| w == ["--sandbox", sandbox])
            );
            assert!(
                codex_plan
                    .argv
                    .windows(2)
                    .any(|w| w == ["--ask-for-approval", "never"])
            );
            assert!(
                codex_plan
                    .env
                    .keys()
                    .all(|k| CLI_ENV_KEYS.contains(&k.as_str()))
            );
            codex_revs.insert(codex_plan.config_revision);

            let claude_plan = build_plan(
                Provider::ClaudeCode,
                mode,
                "claude".into(),
                "work".into(),
                "inspect",
                "2.1.354 (Claude Code)",
                CLAUDE,
            )
            .unwrap();
            assert!(
                claude_plan
                    .argv
                    .windows(2)
                    .any(|w| w == ["--permission-mode", permission])
            );
            assert_eq!(
                claude_plan.argv.iter().any(|a| a == "--restricted"),
                tools.is_some()
            );
            assert_eq!(
                claude_plan
                    .argv
                    .windows(2)
                    .find(|w| w[0] == "--tools")
                    .map(|w| w[1].as_str()),
                tools
            );
            assert_eq!(
                claude_plan
                    .argv
                    .windows(2)
                    .any(|w| w == ["--input-format", "stream-json"]),
                stream_in
            );
            claude_revs.insert(claude_plan.config_revision);
        }
        assert_eq!(codex_revs.len(), 5, "五档各自生成独立配置修订");
        assert_eq!(claude_revs.len(), 5, "五档各自生成独立配置修订");
        for mode in [
            Mode::Ask,
            Mode::AcceptEdits,
            Mode::Plan,
            Mode::Auto,
            Mode::FullAccess,
        ] {
            assert_eq!(job_process_limit(Provider::Codex, mode), 256);
        }
        assert_eq!(job_process_limit(Provider::ClaudeCode, Mode::Ask), 8);
        assert_eq!(
            job_process_limit(Provider::ClaudeCode, Mode::AcceptEdits),
            8
        );
        assert_eq!(job_process_limit(Provider::ClaudeCode, Mode::Plan), 8);
        assert_eq!(job_process_limit(Provider::ClaudeCode, Mode::Auto), 256);
        assert_eq!(
            job_process_limit(Provider::ClaudeCode, Mode::FullAccess),
            256
        );
    }

    #[cfg(unix)]
    #[test]
    fn fake_cli_receives_five_modes_and_auto_requires_positive_ack() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("fixture");
        let script = r#"#!/bin/sh
printf '%s\n' "$@" > args
case " $* " in
  *" --permission-mode auto "*)
    read -r init || exit 1
    echo '{"type":"control_response","response":{"subtype":"success","request_id":"moss-init"}}'
    read -r mode || exit 1
    echo '{"type":"control_response","response":{"subtype":"success","request_id":"moss-auto","response":{"mode":"auto"}}}'
    ;;
esac
cat > prompt
"#;
        std::fs::write(&exe, script).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        let runner = production_runner();
        for (mode, sandbox, permission, tools) in [
            (
                Mode::Ask,
                "workspace-write",
                "acceptEdits",
                Some("Read,Glob,Grep,Edit,Write"),
            ),
            (
                Mode::AcceptEdits,
                "workspace-write",
                "acceptEdits",
                Some("Read,Glob,Grep,Edit,Write"),
            ),
            (Mode::Plan, "read-only", "plan", Some("Read,Glob,Grep")),
            (
                Mode::FullAccess,
                "danger-full-access",
                "bypassPermissions",
                None,
            ),
            (Mode::Auto, "workspace-write", "auto", None),
        ] {
            for (provider, version, help) in [
                (Provider::Codex, "codex-cli 1", CODEX),
                (Provider::ClaudeCode, "2.1", CLAUDE),
            ] {
                let plan = build_plan(
                    provider,
                    mode,
                    exe.clone(),
                    dir.path().into(),
                    "test-prompt",
                    version,
                    help,
                )
                .unwrap();
                assert!(
                    plan.env
                        .keys()
                        .all(|key| CLI_ENV_KEYS.contains(&key.as_str()))
                );
                runner.run(&plan, &|| true).unwrap();
                let raw = std::fs::read_to_string(dir.path().join("args")).unwrap();
                let args: Vec<_> = raw.lines().collect();
                let after = |flag| {
                    args.windows(2)
                        .find(|pair| pair[0] == flag)
                        .map(|pair| pair[1])
                };
                assert!(!raw.contains("test-prompt"));
                let prompt = dir.path().join("prompt");
                assert!(
                    std::fs::read_to_string(&prompt)
                        .unwrap()
                        .contains("test-prompt")
                );
                if provider == Provider::Codex {
                    assert_eq!(after("--sandbox"), Some(sandbox));
                    assert_eq!(after("--ask-for-approval"), Some("never"));
                } else {
                    assert_eq!(after("--permission-mode"), Some(permission));
                    assert_eq!(after("--tools"), tools);
                    assert_eq!(args.contains(&"--restricted"), tools.is_some());
                    if mode == Mode::Auto {
                        for bad_script in [
                            script.replace(r#""mode":"auto""#, r#""mode":"default""#),
                            "#!/bin/sh\necho '{\"type\":\"system\",\"subtype\":\"init\",\"permissionMode\":\"default\"}'\ncat > prompt\n".to_owned(),
                            "#!/bin/sh\nexit 1\n".to_owned(),
                        ] {
                            std::fs::write(&prompt, "").unwrap();
                            std::fs::write(&exe, bad_script).unwrap();
                            assert_eq!(
                                runner.run(&plan, &|| true).unwrap_err().0,
                                AgentError::AutoUnavailable
                            );
                            assert!(!std::fs::read_to_string(&prompt).unwrap().contains("test-prompt"));
                        }
                    }
                }
            }
        }
    }
}
