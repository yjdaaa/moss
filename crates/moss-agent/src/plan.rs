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
        && (!lists_flag(help, "--input-format") || !lists_flag(help, "auto"))
    {
        return Err(AgentError::AutoUnavailable);
    }
    if !lists_flag(
        help,
        if provider == Provider::Codex {
            sandbox
        } else {
            permission
        },
    ) {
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
    #[cfg(unix)]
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
        assert_eq!(
            build_plan(
                Provider::ClaudeCode,
                Mode::Auto,
                "claude".into(),
                "work".into(),
                "task",
                "2.1",
                &CLAUDE.replace(" auto ", " ")
            )
            .unwrap_err(),
            AgentError::AutoUnavailable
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
                        std::fs::write(&prompt, "").unwrap();
                        std::fs::write(
                            &exe,
                            script.replace(r#""mode":"auto""#, r#""mode":"default""#),
                        )
                        .unwrap();
                        assert_eq!(
                            runner.run(&plan, &|| true).unwrap_err().0,
                            AgentError::AutoUnavailable
                        );
                        assert_eq!(std::fs::read_to_string(prompt).unwrap(), "");
                    }
                }
            }
        }
    }
}
