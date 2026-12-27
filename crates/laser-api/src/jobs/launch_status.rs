use super::*;

pub(crate) const LAUNCH_ID_PREFIX: &str = "lnch-";
pub(crate) const LAUNCH_VOID_CONNECTING_WAIT: std::time::Duration =
    std::time::Duration::from_millis(3500);

pub(crate) const LAUNCH_VOIDED_CODE: &str = "launch_voided";
pub(crate) const LAUNCH_VOIDED_MSG: &str = "该启动请求已作废，未向设备发送";
pub(crate) const LAUNCH_INDETERMINATE_CODE: &str = "launch_indeterminate";
pub(crate) const LAUNCH_INDETERMINATE_MSG: &str =
    "无法确认这次有没有开始过，请先到机器旁看看，再决定要不要重刻";
pub(crate) const LAUNCH_BEFORE_RESTART_CODE: &str = "launch_before_restart";
pub(crate) const LAUNCH_TERMINAL_UNAVAILABLE_CODE: &str = "launch_terminal_unavailable";
const LAUNCH_RECORD_IDS_CAP: usize = 16;

/// 取出 `send_result` 里登记过的全部启动编号（历次在前，当前在后，不重复）。
fn recorded_launch_ids(send_result: Option<&serde_json::Value>) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    let Some(sr) = send_result else {
        return ids;
    };
    let history = sr
        .get("launch_ids")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten();
    for id in history.chain(sr.get("launch_id")) {
        if let Some(id) = id.as_str().map(str::trim).filter(|s| !s.is_empty())
            && !ids.iter().any(|seen| seen == id)
        {
            ids.push(id.to_owned());
        }
    }
    ids
}

/// 新一次开刻：`launch_id` 只写本次的（没带就不写，绝不沿用上一次的），此前的编号留在 `launch_ids` 里。
pub(crate) fn begin_run_launch_ids(
    previous_send_result: Option<&serde_json::Value>,
    next: &mut serde_json::Map<String, serde_json::Value>,
    launch_id: Option<&str>,
) {
    let mut ids = recorded_launch_ids(previous_send_result);
    if let Some(lid) = launch_id {
        next.insert("launch_id".into(), serde_json::json!(lid));
        if !ids.is_empty() && !ids.iter().any(|seen| seen == lid) {
            ids.push(lid.to_owned());
        }
    }
    if ids.len() > LAUNCH_RECORD_IDS_CAP {
        ids.drain(0..ids.len() - LAUNCH_RECORD_IDS_CAP);
    }
    if !ids.is_empty() {
        next.insert("launch_ids".into(), serde_json::json!(ids));
    }
}

/// 同一次开刻更新进度或终态：原样带上开刻时登记的启动编号。
pub(crate) fn keep_launch_ids(
    current_send_result: Option<&serde_json::Value>,
    next: &mut serde_json::Value,
) {
    let Some(next) = next.as_object_mut() else {
        return;
    };
    for key in ["launch_id", "launch_ids"] {
        if let Some(value) = current_send_result.and_then(|sr| sr.get(key)) {
            next.insert(key.into(), value.clone());
        }
    }
}

fn indeterminate_launch_json(
    launch_id: &str,
    record_id: Option<&str>,
    target: Option<String>,
    send_result: Option<serde_json::Value>,
) -> serde_json::Value {
    serde_json::json!({
        "launch_id": launch_id,
        "state": "indeterminate",
        "voided": false,
        "record_id": record_id,
        "approval_id": serde_json::Value::Null,
        "target": target,
        "error": LAUNCH_INDETERMINATE_MSG,
        "error_code": LAUNCH_INDETERMINATE_CODE,
        "terminal_status": serde_json::Value::Null,
        "send_result": send_result,
    })
}

pub(crate) fn launch_voided_error() -> (u16, serde_json::Value) {
    (
        409,
        failure(
            LAUNCH_VOIDED_MSG,
            Some(serde_json::json!({"error_code": LAUNCH_VOIDED_CODE})),
        ),
    )
}

/// 旧客户端的数字字段只当成异代编号，绝不解析时间。
pub(super) fn parse_launch_id(raw: &str) -> Result<&str, (u16, serde_json::Value)> {
    let invalid = || {
        (
            400,
            failure(
                "launch_id 格式无效（须为 lnch-<代次>-<随机串>）",
                Some(serde_json::json!({"error_code":"invalid_launch_id"})),
            ),
        )
    };
    let (generation, nonce) = raw
        .trim()
        .strip_prefix(LAUNCH_ID_PREFIX)
        .and_then(|s| s.split_once('-'))
        .ok_or_else(invalid)?;
    if !(10..=32).contains(&generation.len()) || !generation.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(invalid());
    }
    if !(8..=64).contains(&nonce.len())
        || !nonce
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(invalid());
    }
    Ok(generation)
}

/// 从请求体中提取可选的 `launch_id`：未传或为 `null`/空串返回 `Ok(None)`（旧调用行为不变），
/// 传了但格式不合法时返回 400 `invalid_launch_id`。
pub(crate) fn extract_optional_launch_id(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<Option<String>, (u16, serde_json::Value)> {
    match object.get("launch_id") {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            parse_launch_id(trimmed)?;
            Ok(Some(trimmed.to_owned()))
        }
        Some(_) => Err((
            400,
            failure(
                "launch_id 必须是字符串",
                Some(serde_json::json!({"error_code": "invalid_launch_id"})),
            ),
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LaunchPhase {
    Materializing,
    WaitingApproval,
    Connecting,
    Started,
    Rejected,
    Voided,
    Finished,
}

impl LaunchPhase {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Materializing => "materializing",
            Self::WaitingApproval => "waiting_approval",
            Self::Connecting => "connecting",
            Self::Started => "started",
            Self::Rejected => "rejected",
            Self::Voided => "voided",
            Self::Finished => "finished",
        }
    }
}

#[derive(Clone)]
pub(crate) struct LaunchRecord {
    pub(crate) launch_id: String,
    pub(super) job: std::sync::Weak<ActiveJob>,
    pub(crate) record_id: Option<String>,
    pub(crate) phase: LaunchPhase,
    pub(crate) approval_id: Option<String>,
    pub(crate) target: Option<String>,
    pub(crate) cancel: laser_device::CancellationToken,
    pub(crate) void_requested: bool,
    pub(crate) error: Option<String>,
    pub(crate) error_code: Option<String>,
    pub(crate) terminal_status: Option<String>,
    pub(crate) terminal_send_result: Option<serde_json::Value>,
}

impl LaunchRecord {
    fn conflicts_with_record(&self, requested: Option<&str>) -> bool {
        self.record_id
            .as_deref()
            .zip(requested)
            .is_some_and(|(actual, id)| actual != id)
    }

    fn to_json(&self, live_send_result: Option<serde_json::Value>) -> serde_json::Value {
        let voided = matches!(self.phase, LaunchPhase::Voided | LaunchPhase::Rejected);
        let send_result = live_send_result.or_else(|| self.terminal_send_result.clone());
        serde_json::json!({
            "launch_id": self.launch_id,
            "state": self.phase.as_str(),
            "voided": voided,
            "record_id": self.record_id,
            "approval_id": self.approval_id,
            "target": self.target,
            "error": self.error,
            "error_code": self.error_code,
            "terminal_status": self.terminal_status,
            "send_result": send_result,
        })
    }
}

/// 内存里没有某个启动编号时，对照任务记录的结论。
enum LaunchRecordLookup {
    /// 记录里有这个编号：确实启动过，附如实视图。
    Found(serde_json::Value),
    /// 记录读成功且没有这个编号。
    NotLaunched,
    /// 证明不了。
    Unsure,
}

impl ApiService {
    fn enrich_launch_snapshot(&self, mut snap: LaunchRecord) -> serde_json::Value {
        if snap.phase == LaunchPhase::WaitingApproval
            && let (Some(aid), Some(service)) =
                (snap.approval_id.as_deref(), self.approvals.as_deref())
            && let Ok(apr) = service.get(aid)
        {
            // 审批已经放行执行：以现在的登记为准（刚批准时会先切到建连中）；仍停在等待批准才算说不准
            if matches!(
                apr.status,
                laser_contracts::ApprovalStatus::Executed
                    | laser_contracts::ApprovalStatus::Failed
                    | laser_contracts::ApprovalStatus::Approved
            ) {
                let state = self
                    .launching_workflows
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                match state.launches.get(&snap.launch_id) {
                    Some(rec) if rec.phase != LaunchPhase::WaitingApproval => snap = rec.clone(),
                    _ => {
                        return indeterminate_launch_json(
                            &snap.launch_id,
                            snap.record_id.as_deref(),
                            snap.target.clone(),
                            None,
                        );
                    }
                }
            }
            let settled_error = match apr.status {
                laser_contracts::ApprovalStatus::Expired => {
                    Some(("approval_expired", "授权已过期，请重新发起"))
                }
                laser_contracts::ApprovalStatus::Rejected => {
                    Some(("approval_rejected", "该请求已被拒绝"))
                }
                _ => None,
            };
            if let Some((code, msg)) = settled_error {
                let mut state = self
                    .launching_workflows
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(rec) = state.launches.get_mut(&snap.launch_id)
                    && rec.phase == LaunchPhase::WaitingApproval
                {
                    rec.phase = LaunchPhase::Rejected;
                    rec.error_code = Some(code.to_owned());
                    rec.error = Some(msg.to_owned());
                    snap = rec.clone();
                }
            }
        }
        let live_send_result = if snap.phase == LaunchPhase::Started
            && let Some(ref record_id) = snap.record_id
            && let Some(expected) = snap.job.upgrade()
        {
            self.active_jobs.lock().ok().and_then(|jobs| {
                jobs.get(record_id)
                    .filter(|job| std::sync::Arc::ptr_eq(job, &expected))
                    .map(|job| job.live_send_result())
            })
        } else {
            None
        };
        let mut view = snap.to_json(live_send_result);
        crate::workflow::apply_dry_run_resume_visibility(&mut view, self.is_dry_run_active());
        view
    }

    /// 本代次无登记时，按持久化任务记录（workflow / calibration）核对启动编号。
    /// 开刻前必先把编号写进记录，所以记录读成功且对不上才等于没启动过；没给记录编号、读库出错、
    /// 记录不存在、历史编号已被截断，都只能算说不准。
    fn look_up_launch_record(
        &self,
        launch_id: &str,
        record_id: Option<&str>,
    ) -> LaunchRecordLookup {
        let Some(rid) = record_id else {
            return LaunchRecordLookup::Unsure;
        };
        let stored = self.with_effective_store(|store| {
            for kind in [
                laser_runtime::RecordKind::Workflow,
                laser_runtime::RecordKind::Calibration,
            ] {
                if let Some(found) = store.get(kind, rid)? {
                    return Ok(Some(found));
                }
            }
            Ok::<_, laser_runtime::SchemaError>(None)
        });
        let Ok(Some(stored)) = stored else {
            return LaunchRecordLookup::Unsure;
        };
        let ids = recorded_launch_ids(stored.payload.get("send_result"));
        if ids.iter().any(|id| id == launch_id) {
            LaunchRecordLookup::Found(self.launch_view_from_record(launch_id, rid, &stored))
        } else if ids.len() >= LAUNCH_RECORD_IDS_CAP {
            LaunchRecordLookup::Unsure
        } else {
            LaunchRecordLookup::NotLaunched
        }
    }

    fn launch_view_from_record(
        &self,
        launch_id: &str,
        rid: &str,
        stored: &laser_runtime::StoredRecord,
    ) -> serde_json::Value {
        let latest_matches = stored
            .payload
            .pointer("/send_result/launch_id")
            .and_then(serde_json::Value::as_str)
            == Some(launch_id);
        if !latest_matches {
            // 同一任务后来又刻过：记录里的进度与终态是后一次的，不拿来冒充这一次
            return serde_json::json!({
                "launch_id": launch_id,
                "state": "finished",
                "voided": false,
                "record_id": rid,
                "approval_id": serde_json::Value::Null,
                "target": serde_json::Value::Null,
                "error": "这次开始刻过，也已经结束；同一任务后来又刻过，这次刻到哪里已经查不到了",
                "error_code": LAUNCH_TERMINAL_UNAVAILABLE_CODE,
                "terminal_status": serde_json::Value::Null,
                "send_result": serde_json::Value::Null,
            });
        }
        let status = stored
            .status
            .as_deref()
            .or_else(|| {
                stored
                    .payload
                    .get("status")
                    .and_then(serde_json::Value::as_str)
            })
            .unwrap_or("");
        let mut sr = stored.payload.get("send_result").cloned();
        if let Some(ref mut v) = sr {
            crate::workflow::apply_dry_run_resume_visibility_to_send_result(
                v,
                self.is_dry_run_active(),
            );
        }
        let target = sr
            .as_ref()
            .and_then(|v| v.get("target"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let error = sr
            .as_ref()
            .and_then(|v| v.get("error"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        if matches!(status, "completed" | "failed" | "cancelled") {
            return serde_json::json!({
                "launch_id": launch_id,
                "state": "finished",
                "voided": false,
                "record_id": rid,
                "approval_id": serde_json::Value::Null,
                "target": target,
                "error": error,
                "error_code": serde_json::Value::Null,
                "terminal_status": status,
                "send_result": sr,
            });
        }
        indeterminate_launch_json(launch_id, Some(rid), target, sr)
    }

    /// 查询指定 `launch_id` 的真实阶段：
    /// 1. 内存登记存在 → 如实返回；
    /// 2. 内存没有 → 核对任务记录，对得上且有终态才答 `finished`；
    /// 3. 能证明没启动过（见 [`Self::void_launch`]）返回 `unknown`，否则返回 `indeterminate`。
    pub(crate) fn launch_status_json(
        &self,
        raw_launch_id: &str,
        record_id: Option<&str>,
    ) -> Result<serde_json::Value, (u16, serde_json::Value)> {
        let launch_id = raw_launch_id.trim();
        let normalized_record_id = record_id.map(str::trim).filter(|s| !s.is_empty());
        if parse_launch_id(launch_id)? != self.launch_generation {
            return Ok(indeterminate_launch_json(
                launch_id,
                normalized_record_id,
                None,
                None,
            ));
        }
        if let Some(id) = normalized_record_id {
            self.retry_unlaunched_restore(id);
        }
        let remembered = || {
            let rec = self
                .launching_workflows
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .launches
                .get(launch_id)
                .cloned()?;
            Some(if rec.conflicts_with_record(normalized_record_id) {
                indeterminate_launch_json(launch_id, normalized_record_id, None, None)
            } else {
                self.enrich_launch_snapshot(rec)
            })
        };
        if let Some(view) = remembered() {
            return Ok(view);
        }
        let lookup = self.look_up_launch_record(launch_id, normalized_record_id);
        // 读库期间可能刚登记或落盘，提交前的 sending 不能当成已经启动。
        if let Some(view) = remembered() {
            return Ok(view);
        }
        if let LaunchRecordLookup::Found(view) = lookup {
            return Ok(view);
        }
        if matches!(lookup, LaunchRecordLookup::Unsure) {
            return Ok(indeterminate_launch_json(
                launch_id,
                normalized_record_id,
                None,
                None,
            ));
        }
        Ok(serde_json::json!({
            "launch_id": launch_id,
            "state": "unknown",
            "voided": false,
            "record_id": serde_json::Value::Null,
            "approval_id": serde_json::Value::Null,
            "target": serde_json::Value::Null,
            "error": serde_json::Value::Null,
            "error_code": serde_json::Value::Null,
            "terminal_status": serde_json::Value::Null,
            "send_result": serde_json::Value::Null,
        }))
    }

    /// 原子作废启动编号：
    /// - 内存已存在：按当前阶段原子处理（等落盘/等审批取消作废、建连中有界等待、已启动/已结束如实返回）；
    /// - 本代次无登记时核对任务记录，只在能确认结束时返回 `finished`；
    /// - 只有本代次未见过、任务记录读取成功且对不上，
    ///   才登记作废并返回 `voided`；其余一律返回 `indeterminate` 且不登记。
    pub(crate) fn void_launch(
        &self,
        raw_launch_id: &str,
        record_id: Option<&str>,
    ) -> Result<serde_json::Value, (u16, serde_json::Value)> {
        let launch_id = raw_launch_id.trim().to_owned();
        let normalized_record_id = record_id.map(str::trim).filter(|s| !s.is_empty());
        let indeterminate =
            || indeterminate_launch_json(&launch_id, normalized_record_id, None, None);

        if parse_launch_id(&launch_id)? != self.launch_generation {
            return Ok(indeterminate());
        }
        let mut approval_to_reject: Option<String> = None;
        let mut lookup: Option<LaunchRecordLookup> = None;
        let snap = loop {
            let mut state = self
                .launching_workflows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let existing = state.launches.get(&launch_id);
            if existing.is_some_and(|rec| rec.conflicts_with_record(normalized_record_id)) {
                return Ok(indeterminate());
            }
            break match existing.map(|rec| rec.phase) {
                None => {
                    match lookup {
                        // 不持启动锁读库；读完回到开头，以那时的登记为准
                        None => {
                            drop(state);
                            lookup =
                                Some(self.look_up_launch_record(&launch_id, normalized_record_id));
                            continue;
                        }
                        Some(LaunchRecordLookup::Found(view)) => return Ok(view),
                        Some(LaunchRecordLookup::NotLaunched) => {}
                        Some(_) => return Ok(indeterminate()),
                    }
                    let rec = LaunchRecord {
                        launch_id: launch_id.clone(),
                        job: Default::default(),
                        record_id: normalized_record_id.map(str::to_owned),
                        phase: LaunchPhase::Voided,
                        approval_id: None,
                        target: None,
                        cancel: laser_device::CancellationToken::default(),
                        void_requested: true,
                        error: Some(LAUNCH_VOIDED_MSG.into()),
                        error_code: Some(LAUNCH_VOIDED_CODE.into()),
                        terminal_status: None,
                        terminal_send_result: None,
                    };
                    rec.cancel.cancel();
                    state.launches.insert(launch_id.clone(), rec.clone());
                    rec
                }
                Some(
                    LaunchPhase::Voided
                    | LaunchPhase::Rejected
                    | LaunchPhase::Started
                    | LaunchPhase::Finished,
                ) => state.launches.get(&launch_id).expect("checked").clone(),
                Some(LaunchPhase::Materializing | LaunchPhase::WaitingApproval) => {
                    let rec = state.launches.get_mut(&launch_id).expect("checked");
                    approval_to_reject = rec.approval_id.clone();
                    rec.phase = LaunchPhase::Voided;
                    rec.void_requested = true;
                    rec.error = Some(LAUNCH_VOIDED_MSG.into());
                    rec.error_code = Some(LAUNCH_VOIDED_CODE.into());
                    rec.cancel.cancel();
                    let cloned = rec.clone();
                    self.launch_cv.notify_all();
                    cloned
                }
                Some(LaunchPhase::Connecting) => {
                    let record_id_opt = {
                        let rec = state.launches.get_mut(&launch_id).expect("checked");
                        rec.void_requested = true;
                        rec.cancel.cancel();
                        rec.record_id.clone()
                    };
                    if let Some(ref wf_id) = record_id_opt {
                        let next = state
                            .cancel_epochs
                            .get(wf_id)
                            .copied()
                            .unwrap_or(0)
                            .wrapping_add(1);
                        state.cancel_epochs.insert(wf_id.clone(), next);
                        if let Some(tok) = state.active.get(wf_id) {
                            tok.cancel();
                        }
                    }
                    let deadline = std::time::Instant::now() + LAUNCH_VOID_CONNECTING_WAIT;
                    loop {
                        let still_connecting = state
                            .launches
                            .get(&launch_id)
                            .is_some_and(|rec| rec.phase == LaunchPhase::Connecting);
                        if !still_connecting {
                            break;
                        }
                        let rem = deadline.saturating_duration_since(std::time::Instant::now());
                        if rem.is_zero() {
                            break;
                        }
                        let (next_guard, _) = self
                            .launch_cv
                            .wait_timeout(state, rem)
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        state = next_guard;
                    }
                    match state.launches.get(&launch_id) {
                        Some(rec) => rec.clone(),
                        // 等待期间登记异常丢失
                        None => return Ok(indeterminate()),
                    }
                }
            };
        };

        if let (Some(aid), Some(service)) = (approval_to_reject, self.approvals.as_deref()) {
            let _ = service.reject(&aid, Some("发起方已作废本次启动请求"));
        }
        Ok(self.enrich_launch_snapshot(snap))
    }
}
