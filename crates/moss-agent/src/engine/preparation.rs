use super::*;
impl AgentCoordinator {
    pub(super) fn configuration(&self) -> moss_voice::settings::BuiltinAgents {
        moss_voice::settings::load(&self.settings_file).builtin_agents
    }
    pub(super) fn cached_snapshot_entry(
        &self,
        exe: &Path,
        ignore_negative_ttl: bool,
    ) -> Result<Option<Option<CapabilitySnapshot>>, AgentError> {
        let meta = std::fs::metadata(exe).map_err(|_| AgentError::CapabilityMissing)?;
        let key = (meta.modified().ok(), meta.len());
        let cache = self
            .snapshots
            .lock()
            .map_err(|_| AgentError::CapabilityMissing)?;
        if let Some((modified, len, cached_at, snapshot)) = cache.get(exe)
            && (*modified, *len) == key
        {
            match snapshot {
                Some(snap) => return Ok(Some(Some(snap.clone()))),
                None if ignore_negative_ttl
                    || cached_at.elapsed() < std::time::Duration::from_secs(5) =>
                {
                    return Ok(Some(None));
                }
                None => {}
            }
        }
        Ok(None)
    }

    pub(super) fn snapshot(
        &self,
        kind: Provider,
        exe: &Path,
    ) -> Result<CapabilitySnapshot, AgentError> {
        match self.cached_snapshot_entry(exe, false)? {
            Some(Some(snap)) => return Ok(snap),
            Some(None) => return Err(AgentError::CapabilityMissing),
            None => {}
        }
        let meta = std::fs::metadata(exe).map_err(|_| AgentError::CapabilityMissing)?;
        let key = (meta.modified().ok(), meta.len());
        let probed = (self.probe)(kind, exe);
        if let Ok(after) = std::fs::metadata(exe)
            && (after.modified().ok(), after.len()) == key
            && let Ok(mut cache) = self.snapshots.lock()
        {
            cache.insert(
                exe.to_path_buf(),
                (key.0, key.1, std::time::Instant::now(), probed.clone()),
            );
        }
        probed.ok_or(AgentError::CapabilityMissing)
    }

    pub(super) fn prepare_with_version(
        &self,
        kind: Provider,
        task: &str,
        cached_only: bool,
    ) -> Result<(AgentPlan, String), AgentError> {
        let generation = {
            let epoch = self.epoch.lock().map_err(|_| AgentError::ConfigChanged)?;
            if let (Some(requested), Some(changed)) = (
                laser_contracts::request_scope::received_at(),
                epoch.changed_at,
            ) && requested <= changed
            {
                return Err(AgentError::ConfigChanged);
            }
            epoch.generation
        };
        let config = self.configuration();
        if !config.enabled {
            return Err(AgentError::Disabled);
        }
        let api = self.api.upgrade().ok_or(AgentError::Disabled)?;
        if !api.strict_mode() {
            return Err(AgentError::StrictModeRequired);
        }
        let cli = match kind {
            Provider::Codex => &config.codex_executable,
            Provider::ClaudeCode => &config.claude_executable,
        };
        let (executable, _source) = resolve_with_detector(cli, kind, &*self.detector)?;
        let workspace = workspace(Path::new(&config.workspace), &self.sensitive)?;
        let metadata = std::fs::metadata(&executable).map_err(|_| AgentError::ConfigChanged)?;
        let snapshot = if cached_only {
            self.cached_snapshot_entry(&executable, true)?
                .flatten()
                .ok_or(AgentError::CapabilityMissing)?
        } else {
            self.snapshot(kind, &executable)?
        };
        let mut plan = build_plan(
            kind,
            config.permission_mode,
            executable,
            workspace,
            task,
            &snapshot.version,
            &snapshot.help,
        )?;
        let current = std::fs::metadata(&plan.executable).map_err(|_| AgentError::ConfigChanged)?;
        let modified = metadata.modified().map_err(|_| AgentError::ConfigChanged)?;
        if current.modified().ok() != Some(modified)
            || current.len() != metadata.len()
            || self
                .epoch
                .lock()
                .map_err(|_| AgentError::ConfigChanged)?
                .generation
                != generation
        {
            return Err(AgentError::ConfigChanged);
        }
        use sha2::{Digest, Sha256};
        let revision =
            serde_json::to_vec(&(&plan.config_revision, generation, modified, metadata.len()))
                .map_err(|_| AgentError::ConfigChanged)?;
        plan.config_revision = format!("{:x}", Sha256::digest(revision));
        Ok((plan, snapshot.version))
    }

    pub(super) fn prepare(&self, kind: Provider, task: &str) -> Result<AgentPlan, AgentError> {
        self.prepare_with_version(kind, task, false)
            .map(|(plan, _)| plan)
    }

    pub(super) fn prepare_cached(
        &self,
        kind: Provider,
        task: &str,
    ) -> Result<AgentPlan, AgentError> {
        self.prepare_with_version(kind, task, true)
            .map(|(plan, _)| plan)
    }

    /// 组装语音工具清单前的只读前置判定：TurnGate 放行与审批前禁止启动同步冷 CLI 探测。
    /// 若缓存已有有效快照则校验参数，缓存明确失败则隐藏；冷未命中只校验配置、路径与工作目录。
    pub(super) fn tool_ready_without_probe(&self, kind: Provider) -> bool {
        let config = self.configuration();
        if !config.enabled {
            return false;
        }
        let Some(api) = self.api.upgrade() else {
            return false;
        };
        if !api.strict_mode() {
            return false;
        }
        let cli = match kind {
            Provider::Codex => &config.codex_executable,
            Provider::ClaudeCode => &config.claude_executable,
        };
        let Ok((executable, _)) = resolve_with_detector(cli, kind, &*self.detector) else {
            return false;
        };
        let Ok(workspace) = workspace(Path::new(&config.workspace), &self.sensitive) else {
            return false;
        };
        match self.cached_snapshot_entry(&executable, true) {
            Ok(Some(Some(snapshot))) => build_plan(
                kind,
                config.permission_mode,
                executable,
                workspace,
                "测试",
                &snapshot.version,
                &snapshot.help,
            )
            .is_ok(),
            Ok(Some(None)) | Err(_) => false,
            Ok(None) => true,
        }
    }
    pub(super) fn kind_from(name: &str) -> Result<Provider, AgentError> {
        match name {
            "agent_codex" => Ok(Provider::Codex),
            "agent_claude_code" => Ok(Provider::ClaudeCode),
            _ => Err(AgentError::Disabled),
        }
    }
    pub(super) fn err_code(error: AgentError) -> String {
        error.code().to_owned()
    }
    pub(super) fn prepare_record(
        &self,
        record: &ApprovalRecord,
    ) -> Result<(AgentPlan, CallerContext, Arc<AtomicBool>), ApprovalError> {
        if record.kind != ApprovalKind::AgentRun || record.source != ApprovalSource::Voice {
            return Err(ApprovalError::Mismatch);
        }
        let hidden = record.request.as_ref().ok_or(ApprovalError::Mismatch)?;
        let device = hidden
            .get("device_id")
            .and_then(Value::as_str)
            .ok_or(ApprovalError::Mismatch)?;
        let session = hidden
            .get("voice_session_id")
            .and_then(Value::as_str)
            .ok_or(ApprovalError::Mismatch)?;
        let task = hidden
            .get("task")
            .and_then(Value::as_str)
            .ok_or(ApprovalError::Mismatch)?;
        let provider =
            Self::kind_from(&record.target_record).map_err(|_| ApprovalError::Mismatch)?;
        if record.session_id.as_deref() != Some(device) || (self.bench_active)(device) {
            return Err(ApprovalError::Mismatch);
        }
        let ctx = CallerContext::Voice {
            device_id: device.into(),
            session_id: session.into(),
        };
        let api = self.api.upgrade().ok_or(ApprovalError::Mismatch)?;
        let permit = api.agent_voice_permit(&ctx)?;
        if !permit.load(Ordering::Acquire) {
            return Err(ApprovalError::Expired);
        }
        let plan = self
            .prepare(provider, task)
            .map_err(|_| ApprovalError::Mismatch)?;
        let expected = ApprovalConnection::Agent {
            provider: provider.as_str().into(),
            fingerprint: plan.config_revision.clone(),
        };
        if hidden.get("permission_mode").and_then(Value::as_str) != Some(plan.mode.as_str())
            || record.connection.as_ref() != Some(&expected)
            || hidden.get("config_revision").and_then(Value::as_str)
                != Some(plan.config_revision.as_str())
            || hidden.get("task_digest").and_then(Value::as_str)
                != Some(intent_digest(&plan).as_str())
        {
            return Err(ApprovalError::Mismatch);
        }
        Ok((plan, ctx, permit))
    }
}
