use super::*;

impl ActiveJob {
    pub fn live_send_result(&self) -> serde_json::Value {
        use std::sync::atomic::Ordering;
        let mut val = serde_json::json!({
            "success": true,
            "running": true,
            "phase": if self.progress.awaiting_completion.load(Ordering::Acquire) { "awaiting_completion" } else { "streaming" },
            "mode": self.mode,
            "target": self.target,
            "lines_sent": self.progress.lines_sent.load(Ordering::Relaxed),
            "total_lines": self.progress.total_lines.load(Ordering::Relaxed),
            "elapsed_ms": self.started_at.elapsed().as_millis() as u64,
            "paused": self.progress.paused.load(Ordering::Acquire),
        });
        if let (Some(raw), Some(map)) = (self.progress.status_report(), val.as_object_mut()) {
            map.insert("last_status_report".into(), serde_json::json!(raw));
        }
        let start_from_line = self.progress.start_from_line.load(Ordering::Relaxed);
        if start_from_line > 0
            && let Some(map) = val.as_object_mut()
        {
            map.insert("start_from_line".into(), serde_json::json!(start_from_line));
            map.insert("resumed".into(), serde_json::json!(true));
        }
        if self.progress.uses_air_assist.load(Ordering::Acquire)
            && let Some(map) = val.as_object_mut()
        {
            map.insert("air_assist_used".into(), serde_json::json!(true));
        }
        val
    }
}

/// 同一任务可再次进入待确认，同一秒也可能重建提醒。宿主代次另由 launch_generation 区分。
#[derive(Clone, Copy, Debug)]
pub(crate) struct AlertGeneration(pub u64);

impl Default for AlertGeneration {
    fn default() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Clone)]
pub struct ManualAirOffAlert {
    pub(crate) run: Run,
    pub(crate) generation: AlertGeneration,
    pub job_id: String,
    pub target: String,
    pub hint: String,
    pub created_at: u64,
}

/// 跨后续走边框 / 非气泵任务保留的“请手动关闭气泵”提醒（按执行编号键控，直到操作者显式确认清除）。
pub type ManualAirOffAlerts =
    std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, ManualAirOffAlert>>>;

pub(crate) const MANUAL_AIR_OFF_HINT: &str =
    "设备连接已断开或停机未确认，软件无法关闭气泵，请手动关闭气泵";

/// r96 修复 5：`send.rs` 终态结算与 `/api/jobs/stop-targets` 共用的手动关气泵统一判定——
/// 仅当首行刀路真正写出后（`uses_air_assist == true`）、未正常完成且发生断线 / `result_unknown` / 兜底急停失败时才提示。
pub(crate) fn needs_manual_air_off_warning(
    uses_air_assist: bool,
    completed: bool,
    connection_lost: bool,
    result_unknown: bool,
    fallback_estop_failed: bool,
) -> bool {
    uses_air_assist && !completed && (connection_lost || result_unknown || fallback_estop_failed)
}

/// 将秒数整理为适合语音播报的中文时长（r77）。
pub(crate) fn format_duration_zh(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "未知".into();
    }
    if seconds < 1.0 {
        return "不到 1 秒".into();
    }
    let total = seconds.round() as u64;
    if total < 60 {
        format!("约 {total} 秒")
    } else if total < 3600 {
        let mins = total / 60;
        let secs = total % 60;
        if secs == 0 {
            format!("约 {mins} 分钟")
        } else {
            format!("约 {mins} 分 {secs} 秒")
        }
    } else {
        let hours = total / 3600;
        let mins = (total % 3600) / 60;
        if mins == 0 {
            format!("约 {hours} 小时")
        } else {
            format!("约 {hours} 小时 {mins} 分钟")
        }
    }
}

/// 从记录提取已校准的预计总时长（秒）：workflow 在 `artifacts.time_estimate`，标定记录在顶层 `time_estimate`。
pub(crate) fn record_estimated_seconds(payload: &serde_json::Value) -> Option<f64> {
    [
        &payload["artifacts"]["time_estimate"],
        &payload["time_estimate"],
    ]
    .into_iter()
    .find_map(|est| {
        est.get("estimated_seconds")
            .and_then(serde_json::Value::as_f64)
    })
    .filter(|v| v.is_finite() && *v > 0.0)
}

/// 基于已校准预计总时长与实时发送进度计算预计剩余秒数（r77 / r81）；信息不足时返回 `None`（由调用方标为“未知”，不编造）。
/// 断点续刻时 `total_lines` 为整份文件总行数、`lines_sent` 从 `start_from_line` 起步：
/// - `streaming` 按整份累计进度 `lines_sent / total_lines` 估算；
/// - `awaiting_completion`（`elapsed_ms` 仅计本轮续刻耗时）按本轮续刻占比 `1 - start_from_line / total_lines` 折算预计时长再减 `elapsed_secs`。
pub(crate) fn compute_remaining_seconds(
    estimated_total_secs: Option<f64>,
    send_result: &serde_json::Value,
) -> Option<f64> {
    let estimated_total = estimated_total_secs.filter(|v| v.is_finite() && *v > 0.0)?;
    let phase = send_result
        .get("phase")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let elapsed_secs = send_result
        .get("elapsed_ms")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0) as f64
        / 1000.0;
    let total_lines = send_result
        .get("total_lines")
        .and_then(serde_json::Value::as_u64)
        .filter(|&n| n > 0);
    let start_from_line = send_result
        .get("start_from_line")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let run_estimated_total = match total_lines {
        Some(total) if start_from_line > 0 => {
            let skipped = (start_from_line.min(total) as f64 / total as f64).clamp(0.0, 1.0);
            estimated_total * (1.0 - skipped)
        }
        _ => estimated_total,
    };
    if phase == "awaiting_completion" {
        let remaining = (run_estimated_total - elapsed_secs).max(0.0);
        return Some((remaining * 10.0).round() / 10.0);
    }
    let mode = send_result
        .get("mode")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if mode == "sd_offline" {
        let sd_pct = send_result
            .get("last_status_report")
            .and_then(serde_json::Value::as_str)
            .and_then(laser_device::parse_status_report)
            .and_then(|report| match report.sd {
                Some(laser_device::SdProgress::Running { percent, .. }) if percent.is_finite() => {
                    Some(percent.clamp(0.0, 100.0))
                }
                _ => None,
            })?;
        let remaining = estimated_total * (1.0 - sd_pct / 100.0);
        return Some((remaining.max(0.0) * 10.0).round() / 10.0);
    }
    let total_lines = total_lines?;
    let lines_sent = send_result
        .get("lines_sent")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0)
        .max(start_from_line)
        .min(total_lines);
    let remaining = if lines_sent == 0 {
        (run_estimated_total - elapsed_secs).max(0.0)
    } else {
        let progress = (lines_sent as f64 / total_lines as f64).clamp(0.0, 1.0);
        estimated_total * (1.0 - progress)
    };
    Some((remaining.max(0.0) * 10.0).round() / 10.0)
}

/// 为处于 `sending` 的任务补充 `remaining_seconds`、`remaining_text` 与 `progress_percent`。
pub(crate) fn enrich_progress_timing(payload: &mut serde_json::Value) {
    if payload.get("status").and_then(serde_json::Value::as_str) != Some("sending") {
        return;
    }
    let estimated_total = record_estimated_seconds(payload);
    let Some(send_result) = payload.get("send_result") else {
        return;
    };
    let phase = send_result
        .get("phase")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    let remaining = compute_remaining_seconds(estimated_total, send_result);
    let remaining_text = match remaining {
        Some(secs) if phase == "awaiting_completion" && secs < 1.0 => {
            "即将完成（等待设备收尾）".to_owned()
        }
        Some(secs) if phase == "awaiting_completion" => {
            format!("{}（等待设备收尾）", format_duration_zh(secs))
        }
        Some(secs) => format_duration_zh(secs),
        None => "未知".to_owned(),
    };
    let progress_percent = {
        let total = send_result
            .get("total_lines")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        if total > 0 {
            let sent = send_result
                .get("lines_sent")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
                .min(total);
            Some(((sent as f64 / total as f64) * 1000.0).round() / 10.0)
        } else {
            send_result
                .get("last_status_report")
                .and_then(serde_json::Value::as_str)
                .and_then(laser_device::parse_status_report)
                .and_then(|r| match r.sd {
                    Some(laser_device::SdProgress::Running { percent, .. })
                        if percent.is_finite() =>
                    {
                        Some((percent.clamp(0.0, 100.0) * 10.0).round() / 10.0)
                    }
                    _ => None,
                })
        }
    };
    if let Some(sr_map) = payload
        .get_mut("send_result")
        .and_then(serde_json::Value::as_object_mut)
    {
        sr_map.insert(
            "estimated_total_seconds".into(),
            estimated_total.map_or(serde_json::Value::Null, |v| serde_json::json!(v)),
        );
        sr_map.insert(
            "remaining_seconds".into(),
            remaining.map_or(serde_json::Value::Null, |v| serde_json::json!(v)),
        );
        sr_map.insert(
            "remaining_text".into(),
            serde_json::Value::String(remaining_text.clone()),
        );
        if let Some(pct) = progress_percent {
            sr_map.insert("progress_percent".into(), serde_json::json!(pct));
        }
    }
    if let Some(map) = payload.as_object_mut() {
        map.insert(
            "remaining_seconds".into(),
            remaining.map_or(serde_json::Value::Null, |v| serde_json::json!(v)),
        );
        map.insert(
            "remaining_text".into(),
            serde_json::Value::String(remaining_text),
        );
    }
}

pub(crate) fn overlay_live_progress(
    payload: &mut serde_json::Value,
    jobs: &ActiveJobs,
    workflow_id: &str,
) {
    // 刻完或失败的记录不会再开刻：此时还登记着的作业只是在收尾，不能把终态盖回“发送中”
    let settled = matches!(
        payload.get("status").and_then(serde_json::Value::as_str),
        Some("completed" | "failed")
    );
    if !settled
        && let Ok(jobs) = jobs.lock()
        && let Some(job) = jobs.get(workflow_id)
        && let Some(map) = payload.as_object_mut()
    {
        let prev_send_result = map.get("send_result").cloned();
        let prev_warnings = prev_send_result
            .as_ref()
            .and_then(|sr| sr.get("warnings"))
            .and_then(serde_json::Value::as_array)
            .filter(|arr| !arr.is_empty())
            .cloned();
        let mut live = job.live_send_result();
        if let (Some(warnings), Some(live_map)) = (prev_warnings, live.as_object_mut()) {
            live_map.insert("warnings".into(), serde_json::Value::Array(warnings));
        }
        keep_launch_ids(prev_send_result.as_ref(), &mut live);
        map.insert("send_result".into(), live);
        map.insert("status".into(), serde_json::Value::String("sending".into()));
    }
    enrich_progress_timing(payload);
}

/// 编号查询只展示该次快照，不能再按记录号叠加后来作业的进度。
pub(crate) fn project_launch_progress(
    payload: &mut serde_json::Value,
    jobs: &ActiveJobs,
    id: &str,
    view: Option<serde_json::Value>,
) {
    let Some(view) = view else {
        return overlay_live_progress(payload, jobs, id);
    };
    if view["state"] == "started" {
        payload["status"] = serde_json::json!("sending");
    } else if view["state"] == "finished" {
        payload["status"] = view["terminal_status"].clone();
    }
    payload["send_result"] = view["send_result"].clone();
    payload["launch"] = view;
    enrich_progress_timing(payload);
}
