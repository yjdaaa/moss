use super::store::record_transition_guard_for;
use crate::{failure, http_json, resolve_gcode_file, unix_seconds};

/// RAII 草稿转正回滚守卫：
/// 必须声明在 `_launch_guard` 之后、发送线程真正启动或返回 202 待审批前；
/// 任何失败提前返回时，Rust 按逆序先执行本守卫的 `Drop`（持分片锁把本次转正且仍为 `preview_ready` 的记录恢复成草稿并去掉 `promoted_at`），
/// 再释放 `_launch_guard`，保证恢复完成前并发的 `replace_draft_id` 与第二次 `confirm_send` 均被 `device_busy` 挡在外面。
pub(super) struct DraftPromotionRollbackGuard<'a> {
    store: &'a dyn laser_runtime::RuntimeStore,
    workflow_id: &'a str,
    promoted_at: Option<u64>,
}

impl<'a> DraftPromotionRollbackGuard<'a> {
    pub(super) fn disarmed(
        store: &'a dyn laser_runtime::RuntimeStore,
        workflow_id: &'a str,
    ) -> Self {
        Self {
            store,
            workflow_id,
            promoted_at: None,
        }
    }

    pub(super) fn arm(&mut self, promoted_at: u64) {
        self.promoted_at = Some(promoted_at);
    }

    pub(super) fn disarm(&mut self) {
        self.promoted_at = None;
    }
}

impl Drop for DraftPromotionRollbackGuard<'_> {
    fn drop(&mut self) {
        let Some(expected_promoted_at) = self.promoted_at.take() else {
            return;
        };
        let _transition = record_transition_guard_for(self.workflow_id);
        let mut latest = match self
            .store
            .get(laser_runtime::RecordKind::Workflow, self.workflow_id)
        {
            Ok(Some(record)) => record,
            Ok(None) => return,
            Err(error) => {
                laser_runtime::app_log::warn(
                    "laser-api",
                    format!(
                        "任务 {} 没开始刻，恢复草稿时读库失败: {error:?}",
                        self.workflow_id
                    ),
                );
                return;
            }
        };
        let status = latest
            .status
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| latest.payload.get("status").and_then(|v| v.as_str()))
            .unwrap_or("");
        // 连接途中被取消的也从没刻过：恢复草稿标记以便自动清理，但保持 cancelled，不能变回可发送
        let never_sent = status == "preview_ready"
            || (status == "cancelled"
                && latest
                    .payload
                    .get("send_result")
                    .is_none_or(serde_json::Value::is_null));
        let matches_this_promotion = never_sent
            && !laser_runtime::store::is_workflow_draft(&latest.payload)
            && latest
                .payload
                .get("promoted_at")
                .and_then(serde_json::Value::as_u64)
                == Some(expected_promoted_at);
        if !matches_this_promotion {
            return;
        }
        if let Some(map) = latest.payload.as_object_mut() {
            map.insert("draft".into(), serde_json::json!(true));
            map.remove("promoted_at");
            map.insert("updated_at".into(), serde_json::json!(unix_seconds()));
        }
        if let Err(error) = self.store.put(&latest) {
            laser_runtime::app_log::warn(
                "laser-api",
                format!(
                    "任务 {} 没开始刻，恢复草稿时写库失败: {error:?}",
                    self.workflow_id
                ),
            );
        }
    }
}

pub(crate) fn workflow_send_blocked_reason(status: Option<&str>) -> Option<&'static str> {
    match status {
        Some("cancelled") => Some("该 workflow 已取消，不能再发送，请重新生成预览"),
        Some("failed") => Some("该 workflow 已失败，不能再发送，请重新生成预览"),
        Some("sending") => Some("该 workflow 正在发送中，禁止重复下发"),
        Some("completed") => {
            Some("该 workflow 已完成加工；重复加工同一图案请重新生成预览（防止二次烧蚀）")
        }
        _ => None,
    }
}

/// 发送准入预检（规格 §8/§22）：把 workflow 记录中的刀路文件名限定在 RuntimeRoot 允许目录内解析为物理文件，
/// 严格读取记录里已冻结的 64 位 SHA-256 指纹（拒绝用发码当刻磁盘文件现场补算 SHA），
/// 再交给 `laser_device::authorize_send` 以物理文件重算比对。
/// 返回 (preflight, 冻结的 SHA-256, 记录中的刀路文件名)。
pub(crate) fn build_send_preflight(
    payload: &serde_json::Value,
    send_roots: &[std::path::PathBuf],
) -> Result<(laser_device::SendPreflight, String, String), String> {
    let artifact_file = payload
        .get("artifacts")
        .and_then(|a| a.get("gcode_file"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let snapshot_file = payload
        .get("confirmation_snapshot")
        .and_then(|c| c.get("gcode_file"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let (Some(a), Some(s)) = (artifact_file, snapshot_file)
        && a != s
    {
        return Err("artifacts 与 confirmation_snapshot 的刀路文件名不一致，拒绝发送".into());
    }
    let gcode_file = snapshot_file.or(artifact_file).unwrap_or("");
    if gcode_file.is_empty() {
        return Err("当前 workflow 缺少冻结的 G-code 刀路快照（请重新预览生成）".into());
    }
    let gcode_path = resolve_gcode_file(std::path::Path::new(gcode_file), send_roots)
        .map_err(|_| "G-code 刀路文件不存在或不在允许目录内，拒绝发送".to_string())?;
    let valid_sha = |v: Option<&serde_json::Value>| -> Option<String> {
        v.and_then(|s| s.as_str())
            .map(str::trim)
            .filter(|sha| sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(|sha| sha.to_ascii_lowercase())
    };
    let artifact_sha = valid_sha(payload.get("artifacts").and_then(|a| a.get("gcode_sha256")));
    let snapshot_sha = valid_sha(
        payload
            .get("confirmation_snapshot")
            .and_then(|c| c.get("gcode_sha256")),
    );
    if let (Some(a), Some(s)) = (artifact_sha.as_deref(), snapshot_sha.as_deref())
        && a != s
    {
        return Err("artifacts 与 confirmation_snapshot 的 G-code SHA-256 不一致，拒绝发送".into());
    }
    let expected_sha256 = snapshot_sha.or(artifact_sha).ok_or_else(|| {
        "当前记录缺少冻结的 64 位 G-code SHA-256 指纹（老数据请重新预览生成确认快照）".to_string()
    })?;
    let preflight = laser_device::SendPreflight {
        status: "pending".into(),
        expected_sha256: expected_sha256.clone(),
        actual_sha256: None,
        gcode_path: Some(gcode_path),
        workflow_snapshot_valid: true,
        calibration_sha_valid: false,
    };
    Ok((preflight, expected_sha256, gcode_file.to_owned()))
}

/// 通过门禁后把刀路文件名与 SHA 冻结进 confirmation_snapshot（保留画板等已有字段）。
pub(crate) fn freeze_confirmation_snapshot(
    map: &mut serde_json::Map<String, serde_json::Value>,
    gcode_file: &str,
    gcode_sha: &str,
) {
    let now = unix_seconds();
    match map
        .get_mut("confirmation_snapshot")
        .and_then(|value| value.as_object_mut())
    {
        Some(snapshot) => {
            snapshot.insert(
                "gcode_file".into(),
                serde_json::Value::String(gcode_file.to_owned()),
            );
            snapshot.insert(
                "gcode_sha256".into(),
                serde_json::Value::String(gcode_sha.to_owned()),
            );
            snapshot.insert("confirmed_at".into(), serde_json::json!(now));
        }
        None => {
            map.insert(
                "confirmation_snapshot".into(),
                serde_json::json!({
                    "gcode_file": gcode_file,
                    "gcode_sha256": gcode_sha,
                    "confirmed_at": now
                }),
            );
        }
    }
}

/// 把记录改成“正在刻”：整份替换上一次的 `send_result`，旧断点（`can_resume` 等）随之失去直接复用资格。
pub(crate) fn apply_sending_state(
    map: &mut serde_json::Map<String, serde_json::Value>,
    send_result: serde_json::Value,
    gcode_sha: &str,
) {
    let notice = send_result.get("air_assist_notice").cloned();
    map.insert("status".into(), serde_json::json!("sending"));
    map.insert("updated_at".into(), serde_json::json!(unix_seconds()));
    map.insert("send_result".into(), send_result);
    if let Some(gcode_file) = recorded_gcode_file(map).map(str::to_owned) {
        freeze_confirmation_snapshot(map, &gcode_file, gcode_sha);
    }
    if let Some(notice) = notice {
        if let Some(snapshot) = map
            .get_mut("confirmation_snapshot")
            .and_then(serde_json::Value::as_object_mut)
        {
            snapshot.insert("air_assist_notice".into(), notice.clone());
        }
        map.insert("air_assist_notice".into(), notice);
    }
}

/// 记录里冻结的刀路文件名：优先确认快照，其次预览产物。
fn recorded_gcode_file(map: &serde_json::Map<String, serde_json::Value>) -> Option<&str> {
    ["confirmation_snapshot", "artifacts"]
        .into_iter()
        .find_map(|key| {
            map.get(key)?
                .get("gcode_file")?
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
}

/// 已全量完成且无活动发送的任务不可再取消：`completed` 是设备逐行确认后的历史记录，
/// 改写成 `cancelled` 会抹掉事实，此时取消也不会向设备发出任何字节。
pub(super) fn cancel_completed_rejected() -> Vec<u8> {
    http_json(
        400,
        failure(
            "该任务已全量发送完成，取消不会再向设备发出任何指令；如设备仍在运动，请使用急停",
            Some(serde_json::json!({"error_code": "workflow_completed"})),
        ),
    )
}

/// 断点行号只能由 `resume` 从服务端记录的 `lines_sent` 写入；`confirm_send` / `send` 若接受客户端
/// 自带的 `start_from_line`，会绕过续雕校验并在跳过开头 G21/G90/M5 设置行前先发 `$X` 解锁。
pub(super) fn reject_client_resume_line(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Option<Vec<u8>> {
    object.contains_key("start_from_line").then(|| {
        http_json(
            400,
            failure(
                "确认发送不接受 start_from_line；断点续雕请使用 action=resume",
                Some(serde_json::json!({"error_code": "resume_line_not_allowed"})),
            ),
        )
    })
}
