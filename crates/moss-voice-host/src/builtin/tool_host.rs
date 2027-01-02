//! 语音调用 MOSS 激光工具的宿主与刀路预览摘要格式化。

use super::*;

/// 对话中调用 MOSS 工具（NV4）：身份 `CallerContext::Voice`；运动与出光跟随严格模式开关，桌面控制类工具始终拒绝。
fn preview_candidate_from_json(val: &Value) -> Option<&str> {
    [
        val.pointer("/workflow/artifacts/path_preview_file"),
        val.pointer("/workflow/artifacts/preview_file"),
        val.pointer("/workflow/artifacts/image_file"),
        val.pointer("/artifacts/path_preview_file"),
        val.pointer("/artifacts/preview_file"),
        val.pointer("/artifacts/image_file"),
        val.get("path_preview_file"),
        val.get("preview_file"),
        val.get("image_file"),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
    .map(str::trim)
    .find(|s| !s.is_empty())
}

fn format_workflow_oled_summary(val: &Value) -> Option<String> {
    let wf = val.get("workflow").unwrap_or(val);
    if !wf.is_object() {
        return None;
    }
    let input = wf.get("input").unwrap_or(wf);
    let snap = wf.get("confirmation_snapshot").unwrap_or(wf);
    let artifacts = wf.get("artifacts").unwrap_or(wf);
    let estimate = wf
        .get("estimate")
        .or_else(|| artifacts.get("estimate"))
        .unwrap_or(wf);

    let mut parts: Vec<String> = Vec::new();
    let mat = input
        .get("material")
        .or_else(|| wf.get("material"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let thick = input
        .get("thickness_mm")
        .or_else(|| wf.get("thickness_mm"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0);
    let mode_label = match input
        .get("laser_mode")
        .or_else(|| wf.get("laser_mode"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
    {
        "cut" => "切割",
        "engrave" => "雕刻",
        _ => "",
    };
    match (thick, mat) {
        (Some(t), Some(m)) => {
            let t_str = if (t.fract()).abs() < 1e-3 {
                format!("{}mm", t.round() as i64)
            } else {
                format!("{t:.1}mm")
            };
            parts.push(format!("{t_str}{m}{mode_label}"));
        }
        (None, Some(m)) => parts.push(format!("{m}{mode_label}")),
        (Some(t), None) if !mode_label.is_empty() => parts.push(format!("{t:.1}mm{mode_label}")),
        _ if !mode_label.is_empty() => parts.push(mode_label.to_owned()),
        _ => {}
    }

    if let Some(txt) = input
        .get("text")
        .or_else(|| wf.get("text"))
        .and_then(Value::as_str)
        .map(|s| s.replace(['\r', '\n'], " ").trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        let short: String = txt.chars().take(10).collect();
        let ell = if txt.chars().count() > 10 { "…" } else { "" };
        parts.push(format!("「{short}{ell}」"));
    }

    let w_mm = estimate
        .get("width_mm")
        .or_else(|| artifacts.get("width_mm"))
        .or_else(|| input.get("width_mm"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0);
    let h_mm = estimate
        .get("height_mm")
        .or_else(|| artifacts.get("height_mm"))
        .or_else(|| input.get("height_mm"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0);
    if let (Some(w), Some(h)) = (w_mm, h_mm) {
        parts.push(format!("{}×{}mm", w.round() as i64, h.round() as i64));
    }

    let power = snap
        .get("power")
        .or_else(|| input.get("power"))
        .and_then(Value::as_i64);
    let feed = snap
        .get("feed_rate")
        .or_else(|| input.get("feed_rate"))
        .and_then(Value::as_i64);
    let passes = snap
        .get("passes")
        .or_else(|| input.get("passes"))
        .and_then(Value::as_i64);
    let mut p_tokens = Vec::new();
    if let Some(p) = power {
        p_tokens.push(format!("S{p}"));
    }
    if let Some(f) = feed {
        p_tokens.push(format!("F{f}"));
    }
    if let Some(ps) = passes {
        p_tokens.push(format!("×{ps}遍"));
    }
    if !p_tokens.is_empty() {
        parts.push(p_tokens.join(" "));
    }

    if let Some(secs) = estimate
        .get("estimated_seconds")
        .or_else(|| wf.get("estimated_seconds"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 1.0)
    {
        let total = secs.round() as u64;
        if total >= 60 {
            parts.push(format!("约{}分{}秒", total / 60, total % 60));
        } else {
            parts.push(format!("约{total}秒"));
        }
    }

    if parts.is_empty() {
        wf.get("workflow_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|id| format!("预览就绪 · {id}"))
    } else {
        Some(parts.join(" · "))
    }
}

/// 提取用于彩屏 PNG 底部 5×7 像素字模的精简 ASCII 标尺（如 `40X30MM S600 F1200`）。
fn format_workflow_ruler_ascii(val: &Value) -> Option<String> {
    let wf = val.get("workflow").unwrap_or(val);
    if !wf.is_object() {
        return None;
    }
    let input = wf.get("input").unwrap_or(wf);
    let snap = wf.get("confirmation_snapshot").unwrap_or(wf);
    let artifacts = wf.get("artifacts").unwrap_or(wf);
    let estimate = wf
        .get("estimate")
        .or_else(|| artifacts.get("estimate"))
        .unwrap_or(wf);
    let mut tokens: Vec<String> = Vec::new();
    let w_mm = estimate
        .get("width_mm")
        .or_else(|| artifacts.get("width_mm"))
        .or_else(|| input.get("width_mm"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0);
    let h_mm = estimate
        .get("height_mm")
        .or_else(|| artifacts.get("height_mm"))
        .or_else(|| input.get("height_mm"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0);
    if let (Some(w), Some(h)) = (w_mm, h_mm) {
        tokens.push(format!("{}X{}MM", w.round() as i64, h.round() as i64));
    }
    if let Some(p) = snap
        .get("power")
        .or_else(|| input.get("power"))
        .and_then(Value::as_i64)
    {
        tokens.push(format!("S{p}"));
    }
    if let Some(f) = snap
        .get("feed_rate")
        .or_else(|| input.get("feed_rate"))
        .and_then(Value::as_i64)
    {
        tokens.push(format!("F{f}"));
    }
    if let Some(ps) = snap
        .get("passes")
        .or_else(|| input.get("passes"))
        .and_then(Value::as_i64)
        .filter(|v| *v > 1)
    {
        tokens.push(format!("P{ps}"));
    }
    (!tokens.is_empty()).then(|| tokens.join(" "))
}

pub(super) fn extract_preview_bundle_for_host(
    host: &laser_host::HostApplication,
    tool_detail: Option<&str>,
) -> Result<(Option<Vec<u8>>, String, Option<String>), String> {
    use laser_runtime::RuntimeStore;
    let roots = host.api_service.preview_roots();
    let try_read = |rel_or_abs: &str| -> Option<Vec<u8>> {
        let resolved =
            laser_api::resolve_preview_file(std::path::Path::new(rel_or_abs), roots).ok()?;
        std::fs::read(resolved).ok().filter(|b| !b.is_empty())
    };
    if let Some(detail) = tool_detail
        && let Ok(parsed) = serde_json::from_str::<Value>(detail)
    {
        let bytes = preview_candidate_from_json(&parsed).and_then(try_read);
        let summary = format_workflow_oled_summary(&parsed);
        let ruler = format_workflow_ruler_ascii(&parsed);
        if bytes.is_some() || summary.is_some() {
            return Ok((
                bytes,
                summary.unwrap_or_else(|| "激光雕刻预览已就绪".into()),
                ruler,
            ));
        }
    }
    let recent = host
        .db
        .list_recent(laser_runtime::RecordKind::Workflow, 10)
        .map_err(|_| "查询最近加工预览失败".to_owned())?;
    for record in recent {
        let bytes = preview_candidate_from_json(&record.payload).and_then(try_read);
        let summary = format_workflow_oled_summary(&record.payload);
        let ruler = format_workflow_ruler_ascii(&record.payload);
        if bytes.is_some() || summary.is_some() {
            return Ok((
                bytes,
                summary.unwrap_or_else(|| "激光雕刻预览已就绪".into()),
                ruler,
            ));
        }
    }
    Err("当前还没有可推送的激光加工预览（请先在工作台、画板或语音生成一次预览）".into())
}
/// 对话中调用 MOSS 工具（NV4）：身份 `CallerContext::Voice`；运动与出光跟随严格模式开关，桌面控制类工具始终拒绝。
pub(super) struct DesktopToolHost {
    pub(super) host: Arc<laser_host::HostApplication>,
}
use moss_voice_server::conversation::{LaserRule, LaserTarget};

fn laser_rule(name: &str, args: &Value, strict: bool) -> LaserRule {
    use laser_contracts::{RiskLevel, tool_risk};
    // MCP 兼容非零数字作为 true，不能让这种标定发送落入 R1。
    let risk = if name == "run_calibration_grid_tool"
        && args["confirmed"].as_f64().is_some_and(|n| n != 0.0)
    {
        let mut normalized = args.clone();
        normalized["confirmed"] = Value::Bool(true);
        tool_risk(name, &normalized)
    } else {
        tool_risk(name, args)
    };
    match risk {
        Some(RiskLevel::R3) if strict => LaserRule::DesktopApproval,
        Some(RiskLevel::R3) => LaserRule::OralConsent,
        Some(RiskLevel::R2) if name == "laser_workflow_tool" => LaserRule::Cancel,
        Some(RiskLevel::R2) => LaserRule::Stop,
        Some(RiskLevel::R1)
            if matches!(
                name,
                "laser_workflow_tool"
                    | "regenerate_text_laser_task_tool"
                    | "run_calibration_grid_tool"
            ) =>
        {
            LaserRule::Preview
        }
        _ => LaserRule::Pass,
    }
}

impl ToolHost for DesktopToolHost {
    fn laser_rule(&self, name: &str, args: &Value) -> LaserRule {
        laser_rule(name, args, self.host.api_service.strict_mode())
    }

    fn laser_target(&self, name: &str, args: &Value) -> Result<LaserTarget, &'static str> {
        use laser_runtime::{PreviewWatch, RecordKind, RuntimeStore};
        let api = &self.host.api_service;
        let disconnected = "机器没连接，请先在工作台连接激光机。";
        let snapshot = api.voice_motion_state().ok_or(disconnected)?;
        let connection = api.active_default_connection_fields().ok_or(disconnected)?;
        let (allowed, record): (&[&str], _) = match name {
            "laser_workflow_tool" => (
                &["action", "workflow_id"],
                Some((RecordKind::Workflow, "workflow_id")),
            ),
            "run_calibration_grid_tool" => (
                &["calibration_id"],
                Some((RecordKind::Calibration, "calibration_id")),
            ),
            "regenerate_text_laser_task_tool" => (
                &["task_id", "feedback_id"],
                Some((RecordKind::Workflow, "task_id")),
            ),
            "laser_safe_action_tool"
                if matches!(
                    args["action"].as_str(),
                    Some("absolute_move" | "relative_move")
                ) =>
            {
                (&["action", "x", "y", "z", "feed_rate"], None)
            }
            "laser_safe_action_tool" => (&["action"], None),
            _ => return Err("无法核对动作。"),
        };
        if args
            .as_object()
            .is_none_or(|map| map.keys().any(|k| !allowed.contains(&k.as_str())))
        {
            return Err("参数多余，请去掉连接字段及无关参数。");
        }
        let generation = laser_runtime::preview_generation();
        let watch = if let Some((kind, key)) = record {
            let id = args[key]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or("缺少任务编号。")?;
            let watch = PreviewWatch::new(kind, id);
            self.host
                .db
                .get(kind, id)
                .map_err(|_| "任务读取失败。")?
                .ok_or("任务不存在，请重新预览。")?;
            Some(watch)
        } else {
            None
        };
        let (connected_at, estop_epoch, active_jobs) = snapshot;
        let target = LaserTarget {
            connected_at,
            connection,
            estop_epoch,
            preview_generation: generation,
            watch,
            active_jobs,
            allow_finished_jobs: name == "laser_workflow_tool"
                && matches!(args["action"].as_str(), Some("frame" | "confirm_send")),
        };
        if !self.laser_target_is_current(&target) {
            return Err("机器状态已变化，请重新确认。");
        }
        Ok(target)
    }

    fn laser_target_is_current(&self, target: &LaserTarget) -> bool {
        self.host
            .api_service
            .voice_motion_state()
            .is_some_and(|(at, epoch, jobs)| {
                at == target.connected_at
                    && epoch == target.estop_epoch
                    && target.accepts_jobs(&jobs)
            })
    }

    fn list(&self) -> Value {
        let mut base = laser_host::voice_tools_list(&self.host.api_service);
        if let Some(tools) = base["tools"].as_array_mut() {
            for tool in tools {
                let hint = match tool["name"].as_str() {
                    Some("laser_safe_action_tool") => {
                        "调高倍率要听到用户当句明确说出调高哪项和幅度。回零、解锁、设原点、移动、继续走边框先用 confirmed=false 登记并照返回原句询问，须用户明确说“确认”或动作名（单说好/嗯不算）。"
                    }
                    Some("laser_workflow_tool") => {
                        "预览成功即登记，问确认开始吗或确认走边框吗，提醒用户说“确认”或动作名（单说好/嗯不算）。续雕先用 confirmed=false 登记。只执行下一句明确确认的原编号和动作。走边框成功后可询问同一编号是否开始加工，等新的明确同意。"
                    }
                    Some("run_calibration_grid_tool") => {
                        "预览后问确认开始标定吗，下一句明确说“确认”或“开始标定”才发同一编号（单说好/嗯不算）。"
                    }
                    Some("regenerate_text_laser_task_tool") => {
                        "采用建议先带 confirmed=false 登记并照返回原句询问，须用户明确说“确认”或“采用调参建议”（单说好/嗯不算）。"
                    }
                    _ => continue,
                };
                if let Some(Value::String(description)) = tool.get_mut("description") {
                    description.push_str(hint);
                }
            }
        }
        let extra = self.host.api_service.agent_tools_list();
        if let (Some(base_tools), Some(agent_tools)) =
            (base["tools"].as_array_mut(), extra["tools"].as_array())
        {
            base_tools.extend(agent_tools.iter().cloned());
        }
        base
    }

    fn call(&self, context: &ToolContext, name: &str, arguments: &Value) -> ToolHostResult {
        self.call_with_live(context, name, arguments, None)
    }

    fn call_for_approval(&self, context: &ToolContext, name: &str, args: &Value) -> ToolHostResult {
        // 只允许创建审批。若 API 此时走到非严格分支，绝无可用的口头授权。
        self.call_with_live(context, name, args, Some(Arc::new(|| false)))
    }

    fn call_with_live(
        &self,
        context: &ToolContext,
        name: &str,
        arguments: &Value,
        live: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    ) -> ToolHostResult {
        // 从这一轮对话开始算起：模型思考、等用户把话说完期间按的急停，以及探测期间的打断，都要拦住随后的动作
        let _request_scope =
            laser_contracts::request_scope::enter_with_live(context.requested_at, live);
        let result = if matches!(name, "agent_codex" | "agent_claude_code") {
            let caller = laser_contracts::CallerContext::Voice {
                device_id: context.device_id.clone(),
                session_id: context.session_id.clone(),
            };
            self.host
                .api_service
                .call_agent_tool(&caller, name, arguments)
        } else {
            laser_host::voice_tool_call(
                &self.host.api_service,
                &context.device_id,
                &context.session_id,
                name,
                arguments,
            )
        };
        // n70（2026-11-08 用户决定）：生成预览时不再自动推到小智屏幕，开始雕刻后才显示刀路（见 `workflow_preview`）
        ToolHostResult {
            success: result.success,
            result: result.result,
            detail: result.detail,
        }
    }

    /// 加工结束播报的只读轮询：走不计入调用统计的进程内只读通道。
    fn recent_workflows(&self, device_id: &str, session_id: &str) -> Option<Value> {
        laser_host::voice_recent_workflows(&self.host.api_service, device_id, session_id)
    }

    /// VA2 #2 只读查询激光侧是否存在运行中/未决的加工或走边框任务（不经工具分发；探测不可用返回 None 保守跳过急停）。
    fn has_active_laser_job(&self) -> Option<bool> {
        laser_host::voice_has_active_laser_job(&self.host.api_service)
    }

    /// n70 正在雕刻的任务的刀路预览原图：只读本机任务记录里的预览文件（限预览目录内），不走工具分发。
    fn workflow_preview(
        &self,
        device_id: &str,
        session_id: &str,
        workflow_id: &str,
    ) -> Option<Vec<u8>> {
        use laser_runtime::RuntimeStore;
        if !self
            .host
            .api_service
            .voice_session_allowed(device_id, session_id)
        {
            return None;
        }
        let record = self
            .host
            .db
            .get(laser_runtime::RecordKind::Workflow, workflow_id)
            .ok()
            .flatten()?;
        let rel = preview_candidate_from_json(&record.payload)?;
        let resolved = laser_api::resolve_preview_file(
            std::path::Path::new(rel),
            self.host.api_service.preview_roots(),
        )
        .ok()?;
        std::fs::read(resolved).ok().filter(|b| {
            !b.is_empty() && b.len() <= moss_voice_server::preview_push::MAX_SOURCE_IMAGE_BYTES
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn voice_policy_uses_host_risk_and_strict_mode() {
        use serde_json::json;
        for strict in [true, false] {
            let rule = if strict {
                LaserRule::DesktopApproval
            } else {
                LaserRule::OralConsent
            };
            for action in [
                "home",
                "unlock",
                "set_origin",
                "relative_move",
                "absolute_move",
                "resume",
                "feed_plus_10",
                "power_plus_1",
            ] {
                assert!(
                    laser_rule("laser_safe_action_tool", &json!({"action":action}), strict) == rule
                );
            }
            for action in [
                "emergency_stop",
                "pause",
                "stop_framing",
                "laser_off",
                "feed_minus_10",
            ] {
                assert!(
                    laser_rule("laser_safe_action_tool", &json!({"action":action}), strict)
                        == LaserRule::Stop
                );
            }
            for flag in [json!(true), json!(2), json!(-1), json!("yes")] {
                assert!(
                    laser_rule(
                        "run_calibration_grid_tool",
                        &json!({"calibration_id":"cal","confirmed":flag}),
                        strict
                    ) == rule
                );
            }
        }
    }

    /// 急停之前开始的那轮对话，模型想完再调运动工具时不执行；新开始的一轮照常走到设备连接这一步。
    #[test]
    fn motion_tools_of_a_turn_started_before_the_estop_are_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let (device, session) = ("aa:bb:cc:dd:ee:77", "s-estop");
        {
            let db = host.db.lock().unwrap();
            db.voice_device_seen(device, "client", "", "", "", 0.0)
                .unwrap();
            db.set_voice_device_status(device, laser_runtime::VOICE_DEVICE_ALLOWED, 0.0)
                .unwrap();
        }
        host.api_service
            .register_voice_session(device, "client", session)
            .unwrap();
        // 占一个端口再放掉：没人监听，不会碰到任何真实设备
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let tools = DesktopToolHost { host };
        let call = |requested_at: Instant, action: &str| {
            tools.call(
                &ToolContext {
                    device_id: device.into(),
                    session_id: session.into(),
                    requested_at,
                },
                "laser_safe_action_tool",
                &serde_json::json!({
                    "action": action, "confirmed": true, "connection_mode": "network",
                    "host": "127.0.0.1", "telnet_port": port
                }),
            )
        };
        let turn_started = Instant::now();
        let _ = call(Instant::now(), "emergency_stop");
        let old = call(turn_started, "home");
        assert!(!old.success);
        assert!(old.result.contains("已按急停"), "{old:?}");
        let fresh = call(Instant::now(), "home");
        assert!(!fresh.result.contains("已按急停"), "{fresh:?}");
    }
}

#[cfg(test)]
mod voice_e2e;
