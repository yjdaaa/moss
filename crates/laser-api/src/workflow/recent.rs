use crate::failure;

pub(crate) const DEFAULT_RECENT_WORKFLOWS_LIMIT: usize = 50;

/// r112：空跑断点在关闭空跑或到期后禁止转为真出光续雕。
pub(crate) const DRY_RUN_RESUME_BLOCKED_CODE: &str = "resume_from_dry_run_blocked";
pub(crate) const DRY_RUN_RESUME_BLOCKED_MSG: &str = "这个断点是空跑时记的，请从头重新发送";
/// 用户在空跑确认框中确认“激光不会亮”后，若开刻/试刻启动时空跑已关闭或到期，拒绝转为真出光。
pub(crate) const DRY_RUN_REQUIRED_BLOCKED_CODE: &str = "dry_run_required_but_disabled";
pub(crate) const DRY_RUN_REQUIRED_BLOCKED_MSG: &str =
    "空跑模式已关闭或到期，已取消本次空跑发送，未向设备发送任何指令；请重新核对确认后再操作";

/// 解析 `recent` 的分页与筛选条件：
/// - 使用 `status_filter` / `origin_filter` / `source_filter` 避免与 `laser_workflow_tool` 既有的 `origin`（对刀起点）/ `status` / `source_type` 撞名；
/// - `limit` 非法值（越界、非整数、字符串等）一律回退默认 50，不报 400。
pub(crate) fn parse_recent_workflow_query(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<laser_runtime::store::WorkflowQuery, (u16, serde_json::Value)> {
    let limit = object
        .get("limit")
        .and_then(serde_json::Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
        .filter(|&v| (1..=laser_runtime::store::RECENT_WORKFLOWS_MAX_LIMIT).contains(&v))
        .unwrap_or(DEFAULT_RECENT_WORKFLOWS_LIMIT);
    let include_drafts = match object.get("include_drafts") {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(flag)) => *flag,
        Some(_) => {
            return Err((
                400,
                failure(
                    "include_drafts 必须是布尔值 true 或 false",
                    Some(serde_json::json!({"error_code": "invalid_recent_filter"})),
                ),
            ));
        }
    };
    let parse_str_or_array = |field: &str| -> Result<Vec<String>, (u16, serde_json::Value)> {
        match object.get(field) {
            None | Some(serde_json::Value::Null) => Ok(Vec::new()),
            Some(serde_json::Value::String(s)) => {
                let trimmed = s.trim().to_ascii_lowercase();
                if trimmed.is_empty() || trimmed == "all" {
                    Ok(Vec::new())
                } else {
                    Ok(vec![trimmed])
                }
            }
            Some(serde_json::Value::Array(items)) => {
                if items.is_empty() {
                    return Err((
                        400,
                        failure(
                            format!("{field} 数组不能为空"),
                            Some(serde_json::json!({"error_code": "invalid_recent_filter"})),
                        ),
                    ));
                }
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    let Some(s) = item.as_str() else {
                        return Err((
                            400,
                            failure(
                                format!("{field} 数组的每项必须是字符串"),
                                Some(serde_json::json!({"error_code": "invalid_recent_filter"})),
                            ),
                        ));
                    };
                    let trimmed = s.trim().to_ascii_lowercase();
                    if trimmed.is_empty() {
                        return Err((
                            400,
                            failure(
                                format!("{field} 不能包含空字符串"),
                                Some(serde_json::json!({"error_code": "invalid_recent_filter"})),
                            ),
                        ));
                    }
                    out.push(trimmed);
                }
                Ok(out)
            }
            Some(_) => Err((
                400,
                failure(
                    format!("{field} 必须是字符串或字符串数组"),
                    Some(serde_json::json!({"error_code": "invalid_recent_filter"})),
                ),
            )),
        }
    };

    let raw_statuses = parse_str_or_array("status_filter")?;
    let mut statuses = Vec::new();
    for s in raw_statuses {
        if !matches!(
            s.as_str(),
            "preview_ready" | "sending" | "completed" | "cancelled" | "failed"
        ) {
            return Err((
                400,
                failure(
                    format!("不支持的 status_filter 筛选值: {s}"),
                    Some(serde_json::json!({"error_code": "invalid_recent_filter"})),
                ),
            ));
        }
        if !statuses.contains(&s) {
            statuses.push(s);
        }
    }

    let raw_origins = parse_str_or_array("origin_filter")?;
    let mut origins = Vec::new();
    for o in raw_origins {
        match o.as_str() {
            "ai" | "xiaozhi" => {
                for member in ["voice", "mcp_bridge", "gateway"] {
                    let owned = member.to_owned();
                    if !origins.contains(&owned) {
                        origins.push(owned);
                    }
                }
            }
            "desktop" | "loopback" | "lan" | "voice" | "mcp_bridge" | "gateway" | "approval" => {
                if !origins.contains(&o) {
                    origins.push(o);
                }
            }
            _ => {
                return Err((
                    400,
                    failure(
                        format!("不支持的 origin_filter 筛选值: {o}"),
                        Some(serde_json::json!({"error_code": "invalid_recent_filter"})),
                    ),
                ));
            }
        }
    }

    let raw_source_types = parse_str_or_array("source_filter")?;
    let mut source_types = Vec::new();
    for st in raw_source_types {
        if !matches!(st.as_str(), "text" | "image" | "gcode" | "draw") {
            return Err((
                400,
                failure(
                    format!("不支持的 source_filter 筛选值: {st}"),
                    Some(serde_json::json!({"error_code": "invalid_recent_filter"})),
                ),
            ));
        }
        if !source_types.contains(&st) {
            source_types.push(st);
        }
    }

    Ok(laser_runtime::store::WorkflowQuery {
        limit,
        include_drafts,
        statuses,
        origins,
        source_types,
    })
}

/// 对外透出 `send_result` 时按当前空跑状态校正空跑断点的续雕资格：
/// 原断点为空跑且当前不在空跑时，将对外 `can_resume` 设为 `false` 并附带阻断码与中文原因。
pub(crate) fn apply_dry_run_resume_visibility_to_send_result(
    send_result: &mut serde_json::Value,
    dry_run_active: bool,
) {
    if dry_run_active {
        return;
    }
    let Some(map) = send_result.as_object_mut() else {
        return;
    };
    let is_dry_run = map.get("dry_run").and_then(|v| v.as_bool()) == Some(true);
    let was_resumable = map.get("can_resume").and_then(|v| v.as_bool()) == Some(true);
    if is_dry_run && was_resumable {
        map.insert("can_resume".into(), serde_json::json!(false));
        map.insert(
            "resume_blocked_code".into(),
            serde_json::json!(DRY_RUN_RESUME_BLOCKED_CODE),
        );
        map.insert(
            "resume_blocked_reason".into(),
            serde_json::json!(DRY_RUN_RESUME_BLOCKED_MSG),
        );
    }
}

pub(crate) fn apply_dry_run_resume_visibility(
    payload: &mut serde_json::Value,
    dry_run_active: bool,
) {
    if let Some(send_result) = payload.get_mut("send_result") {
        apply_dry_run_resume_visibility_to_send_result(send_result, dry_run_active);
    }
}

fn is_workflow_resumable(wf: &serde_json::Value) -> bool {
    wf.get("status").and_then(|v| v.as_str()) == Some("cancelled")
        && wf.pointer("/send_result/mode").and_then(|v| v.as_str()) != Some("sd_offline")
        && wf
            .pointer("/send_result/can_resume")
            .and_then(|v| v.as_bool())
            == Some(true)
}

pub(super) fn is_workflow_result_unknown(wf: &serde_json::Value) -> bool {
    wf.get("status").and_then(|v| v.as_str()) == Some("failed")
        && wf.pointer("/send_result/phase").and_then(|v| v.as_str()) == Some("result_unknown")
}

pub(super) fn describe_workflow_status(wf: &serde_json::Value) -> &str {
    let status = wf
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    match status {
        "preview_ready" => "preview_ready（待确认预览）",
        "sending" => "sending（正在加工）",
        "completed" => "completed（已完成）",
        "cancelled" => {
            if is_workflow_resumable(wf) {
                "cancelled（已取消，可以从断点继续（resume））"
            } else if wf
                .pointer("/send_result/resume_blocked_code")
                .and_then(|v| v.as_str())
                == Some(DRY_RUN_RESUME_BLOCKED_CODE)
            {
                "cancelled（已取消，这个断点是空跑时记的，请从头重新发送）"
            } else {
                "cancelled（已取消，不可继续走边框或发送）"
            }
        }
        "failed" => {
            if is_workflow_result_unknown(wf) {
                "failed（结果未知，停机状态待确认，请到机器旁确认）"
            } else {
                "failed（已失败）"
            }
        }
        other => other,
    }
}

pub(super) fn workflow_spoken_subject(wf: &serde_json::Value) -> String {
    let content = wf
        .pointer("/input/text")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|t| {
            let preview: String = t.chars().take(12).collect();
            if t.chars().count() > 12 {
                format!("文字「{preview}…」")
            } else {
                format!("文字「{preview}」")
            }
        })
        .unwrap_or_else(|| {
            if wf.get("source_type").and_then(|v| v.as_str()) == Some("image") {
                "图片任务".to_owned()
            } else {
                "图形或刀路任务".to_owned()
            }
        });
    let material = wf
        .pointer("/input/material")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let thickness = wf.pointer("/input/thickness_mm").and_then(|v| v.as_f64());
    let mat_part = match (material, thickness) {
        (Some(m), Some(th)) => format!("，{m} {th}mm"),
        (Some(m), None) => format!("，{m}"),
        _ => String::new(),
    };
    format!("{content}{mat_part}")
}

pub(super) fn trailing_workflow_ids_note(ids: &[&str]) -> String {
    let mut unique: Vec<&str> = Vec::new();
    for id in ids {
        let trimmed = id.trim();
        if !trimmed.is_empty() && !unique.contains(&trimmed) {
            unique.push(trimmed);
        }
    }
    if unique.is_empty() {
        String::new()
    } else {
        format!(
            "（workflow_id：{}，仅供调用工具，不要念出来）",
            unique.join("、")
        )
    }
}

pub(super) fn summarize_recent_workflows(workflows: &[serde_json::Value]) -> String {
    if workflows.is_empty() {
        return "已列出最近的激光 workflow；可以用 workflow_id 继续查询、反馈或重生成。".to_owned();
    }
    let active = workflows
        .iter()
        .find(|wf| wf.get("status").and_then(|v| v.as_str()) == Some("sending"));
    let active_prefix = if active.is_some() {
        "当前有任务正在加工；"
    } else if workflows.iter().any(is_workflow_result_unknown) {
        "有任务结果未知，停机状态待确认，请到机器旁确认；"
    } else {
        "当前没有正在加工的任务；"
    };
    let total = workflows.len();
    let top: Vec<&serde_json::Value> = workflows.iter().take(3).collect();
    let items: Vec<String> = top
        .iter()
        .enumerate()
        .map(|(idx, wf)| {
            let subject = workflow_spoken_subject(wf);
            let status_desc = describe_workflow_status(wf);
            if top.len() > 1 {
                format!("第 {} 条 {subject}（状态：{status_desc}）", idx + 1)
            } else {
                format!("{subject}（状态：{status_desc}）")
            }
        })
        .collect();
    let mut ids: Vec<&str> = Vec::new();
    if let Some(act) = active
        && let Some(id) = act.get("workflow_id").and_then(|v| v.as_str())
    {
        ids.push(id);
    }
    for wf in &top {
        if let Some(id) = wf.get("workflow_id").and_then(|v| v.as_str()) {
            ids.push(id);
        }
    }
    let id_note = trailing_workflow_ids_note(&ids);
    let count_note = if total > 3 {
        format!("最近 {total} 条任务（前 3 条）")
    } else {
        format!("最近 {total} 条任务")
    };
    format!(
        "{active_prefix}{count_note}：{}。{id_note}",
        items.join("；")
    )
}
