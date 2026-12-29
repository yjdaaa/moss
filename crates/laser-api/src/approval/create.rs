use super::*;
use laser_runtime::agent_store::AgentPermissionMode;

enum PolicyApproval {
    Home,
    Agent(AgentPermissionMode),
}

impl ApprovalService {
    /// 创建审批。可信调用方 + 原请求编号生成作用域哈希；相同编号但不同内容返回冲突。
    /// 审批与“创建”审计（以及删除 `confirmed` 的审计）在同一事务中写入，审计写不进去就不创建。
    pub fn create(&self, request: NewApproval) -> Result<ApprovalRecord, ApprovalError> {
        self.create_inner(request, None)
    }

    /// Only the home coordinator can choose this route. Never publish a
    /// transient pending card for a policy-authorized device.
    pub fn create_home_by_policy(
        &self,
        request: NewApproval,
    ) -> Result<ApprovalRecord, ApprovalError> {
        if request.kind != ApprovalKind::HomeControl
            || request.request_id.is_some()
            || request.facts != request.request
            || request.facts.get("approved_by") != Some(&serde_json::json!("policy"))
        {
            return Err(ApprovalError::Mismatch);
        }
        self.create_inner(request, Some(PolicyApproval::Home))
    }

    /// 唯一允许按 Agent 权限模式放行的入口。模式由宿主重建的执行计划给出，绝不读取模型入参来决定是否放行。
    pub fn create_agent_run(
        &self,
        request: NewApproval,
        mode: AgentPermissionMode,
    ) -> Result<ApprovalRecord, ApprovalError> {
        if request.kind != ApprovalKind::AgentRun
            || request.source != ApprovalSource::Voice
            || request.request_id.is_some()
            || !matches!(request.connection, ApprovalConnection::Agent { .. })
            || !matches!(
                request.target_record.as_str(),
                "agent_codex" | "agent_claude_code"
            )
            || request.facts != request.request
            || request
                .request
                .get("permission_mode")
                .and_then(Value::as_str)
                != Some(mode.as_str())
        {
            return Err(ApprovalError::Mismatch);
        }
        self.create_inner(
            request,
            (mode != AgentPermissionMode::Ask).then_some(PolicyApproval::Agent(mode)),
        )
    }

    fn create_inner(
        &self,
        request: NewApproval,
        policy: Option<PolicyApproval>,
    ) -> Result<ApprovalRecord, ApprovalError> {
        if request.target_record.trim().is_empty() {
            return Err(ApprovalError::InvalidRequest("缺少目标记录".into()));
        }
        if request.summary.trim().is_empty() {
            return Err(ApprovalError::InvalidRequest("缺少人类可读摘要".into()));
        }
        // Dedicated HA controls can only be created by a trusted voice caller
        // with an explicit live permit and a fingerprinted Home connection.
        // Never accept a model-selected arbitrary URL/command or public route.
        if request.kind == ApprovalKind::HomeControl
            && (request.source != ApprovalSource::Voice
                || request.session_id.as_deref().is_none_or(str::is_empty)
                || request.voice_permit.is_none()
                || !valid_home_target(&request.target_record)
                || request.summary.chars().count() > 200
                || !matches!(&request.connection,
                    ApprovalConnection::Home { fingerprint }
                    if valid_home_fingerprint(fingerprint)))
        {
            return Err(ApprovalError::InvalidRequest(
                "HomeControl 必须经独立语音身份、设备授权与可信配置指纹创建".into(),
            ));
        }
        let raw_id = request
            .request_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty());
        if raw_id.is_some_and(|id| id.chars().count() > 128) {
            return Err(ApprovalError::InvalidRequest(
                "请求编号不能超过 128 个字符".into(),
            ));
        }
        // Keep the existing UNIQUE(source, request_id) schema without reusing legacy unscoped keys.
        // Unidentified MCP bridge callers must never share somebody else's approval by guessing an id.
        let request_id = request
            .owner
            .as_deref()
            .filter(|owner| !owner.is_empty())
            .zip(raw_id)
            .map(|(owner, id)| {
                let bytes = serde_json::to_vec(&(owner, id)).expect("strings serialize");
                format!("scope-v1:{}", hex::encode(Sha256::digest(bytes)))
            });
        let digest = approval_digest(
            request.kind,
            &request.target_record,
            &request.facts,
            &request.connection,
        );
        let db = self.lock()?;
        let now = self.now();
        if request.source == ApprovalSource::Voice {
            if !request
                .voice_permit
                .as_ref()
                .is_some_and(|permit| permit.load(std::sync::atomic::Ordering::Acquire))
            {
                return Err(ApprovalError::Expired);
            }
            let device = request
                .session_id
                .as_deref()
                .ok_or(ApprovalError::Expired)?;
            if !db
                .voice_device(device)?
                .is_some_and(|record| record.is_allowed())
            {
                return Err(ApprovalError::Expired);
            }
        }
        if let Some(request_id) = request_id.as_deref()
            && let Some(existing) = db.find_approval_by_request(request.source, request_id)?
        {
            let without_launch = |request: Option<&Map<String, Value>>| {
                let mut request = request.cloned();
                if let Some(map) = request.as_mut() {
                    map.remove(APPROVAL_LAUNCH_ID_KEY);
                }
                request
            };
            if existing.digest != digest
                || without_launch(existing.request.as_ref())
                    != without_launch(Some(&request.request))
            {
                return Err(ApprovalError::RequestConflict);
            }
            // 审批与启动编号一对一：第二个编号不能顶掉原来的，否则原编号会被误答成没启动
            let incoming = bound_launch_id(Some(&request.request));
            if incoming.is_some() && incoming != bound_launch_id(existing.request.as_ref()) {
                return Err(ApprovalError::LaunchConflict);
            }
            if existing.is_expired_at(now) {
                self.expire_one(&db, &existing, now)?;
                return db
                    .get_approval(&existing.approval_id)?
                    .ok_or(ApprovalError::NotFound);
            }
            return Ok(existing);
        }
        let mut record = ApprovalRecord {
            approval_id: new_approval_id()?,
            status: ApprovalStatus::Pending,
            kind: request.kind,
            target_record: request.target_record,
            digest,
            summary: request.summary,
            source: request.source,
            session_id: request.session_id,
            request_id,
            connection: Some(request.connection),
            request: Some(request.request),
            created_at: now,
            decided_at: None,
            expires_at: now + self.ttl_seconds as f64,
            updated_at: now,
            outcome: None,
        };
        db.with_transaction(|db| -> Result<(), ApprovalError> {
            if request.kind == ApprovalKind::AgentRun && db.has_running_agent_run()? {
                return Err(ApprovalError::AgentBusy);
            }
            db.insert_approval(&record)?;
            db.append_audit(&audit_entry(
                now,
                &request.client,
                AuditAction::ApprovalCreated,
                AuditResult::Ok,
                &record,
                AuditDetail::default(),
            ))
            .map_err(audit_failed)?;
            if !request.removed_fields.is_empty() {
                db.append_audit(&audit_entry(
                    now,
                    &request.client,
                    AuditAction::ConfirmedFieldStripped,
                    AuditResult::Ok,
                    &record,
                    AuditDetail {
                        removed_fields: request.removed_fields.clone(),
                        reason: Some("模型提供的确认不构成授权，需在桌面批准".into()),
                        ..AuditDetail::default()
                    },
                ))
                .map_err(audit_failed)?;
            }
            if let Some(policy) = policy {
                let (client, detail) = match policy {
                    PolicyApproval::Home => ("home_policy", AuditDetail::default()),
                    PolicyApproval::Agent(mode) => (
                        SYSTEM_CLIENT,
                        AuditDetail {
                            reason: Some(format!("本机 Agent 按模式放行：{}", mode.as_str())),
                            ..AuditDetail::default()
                        },
                    ),
                };
                Self::approve_pending(db, &record, now, client, detail)?;
                record.status = ApprovalStatus::Approved;
                record.decided_at = Some(now);
            }
            Ok(())
        })?;
        drop(db);
        self.notify_wake();
        Ok(record)
    }
}
