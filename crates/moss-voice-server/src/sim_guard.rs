//! 模拟轮次安全门禁（2026-11-27 VA2）：
//! - 模拟轮次（文字直通联调）不能代替真人做任何授权，所有具物理后果、外部控制、本机执行或刷写/重启风险的工具
//!   在工具执行入口一律拒绝，绝不进入 `ToolHost` / 桌面审批通道，并把拒绝原因如实返回给大模型。
//! - 仅放行预览生成、状态查询、设备只读信息以及音量/亮度/主题等设备自身无风险控制。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

/// 判断 `recent_workflows` 响应中是否存在正在发送的激光加工任务。
pub(crate) fn has_active_job_in_recent_workflows(value: &Value) -> bool {
    if value["active_stop_targets"].as_u64().unwrap_or(0) > 0 {
        return true;
    }
    value["workflows"].as_array().is_some_and(|items| {
        items.iter().any(|w| {
            matches!(
                w["status"].as_str(),
                Some("sending" | "running" | "paused" | "pausing" | "stopping" | "uncertain")
            )
        })
    })
}

/// 标准化设备 MCP 工具名：把大模型看到的 `device__self_...` 或原始 `self....` 统一成带下划线的小写键，
/// 用于严格白名单判定（拒绝固件升级、资源包推送、重启、Wi-Fi 重配与未知控制动作）。
fn canonical_device_tool(name: &str) -> String {
    let raw = name.strip_prefix("device__").unwrap_or(name);
    raw.trim().replace('.', "_").to_ascii_lowercase()
}

fn arg_bool(args: &Value, key: &str) -> bool {
    args.get(key)
        .and_then(|v| {
            v.as_bool()
                .or_else(|| {
                    v.as_str().map(|s| {
                        matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes")
                    })
                })
                .or_else(|| v.as_f64().map(|n| n != 0.0))
        })
        .unwrap_or(false)
}

fn arg_non_empty_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// 判断工具是否属于拍照或看图类工具（设备自带摄像头或主机统一看图工具）。
/// 模拟轮次与测试时间窗默认一律拒绝，仅当桌面主窗口「允许 AI 测试看照片」开关开启时才放行。
pub(crate) fn is_camera_or_vision_tool(name: &str, device_original: Option<&str>) -> bool {
    if name == crate::host_camera::CAMERA_LOOK_TOOL_NAME || name == "device__self_camera_take_photo"
    {
        return true;
    }
    if device_original.is_some() || name.starts_with("device__") {
        let canonical = canonical_device_tool(device_original.unwrap_or(name));
        return canonical == "self_camera_take_photo" || canonical.starts_with("self_camera_");
    }
    false
}

/// 模拟轮次与测试时间窗拍照/看图默认拒绝文案。
pub(crate) const SIMULATED_CAMERA_DENIED_REASON: &str = "模拟轮次与测试时间窗默认禁止拍照与看图，需要用户在 MOSS 桌面端「设置 → 高级 › AI 测试与验收」先打开「允许 AI 测试看照片」开关";

// 小智固件把 question 原样带回。仅在设备链路加票，模型与过程记录始终使用原问题。
pub(crate) const SIMULATED_CAMERA_PREFIX: &str = "__moss_camera_simulated__:";

/// 唯一强引用由等待设备回答的工具持有。打断、超时或返回即销毁票据和问题。
pub(crate) struct SimulatedCameraRequest {
    ticket: String,
    question: String,
}

impl SimulatedCameraRequest {
    pub(crate) fn new(arguments: &Value) -> Result<Arc<Self>, String> {
        let question = arguments
            .get("question")
            .and_then(Value::as_str)
            .unwrap_or("");
        if question.trim().is_empty()
            || question.chars().count() > crate::vision::MAX_QUESTION_CHARS
        {
            return Err("拍照问题为空或过长".into());
        }
        Ok(Arc::new(Self {
            ticket: crate::vision::camera_ticket()?,
            question: question.to_owned(),
        }))
    }

    // 固件报错可能回显请求。仅移除这次下发的票据，保留用户自己提到的相似文字。
    pub(crate) fn clean_reply(&self, text: &str) -> String {
        text.replace(&format!("{SIMULATED_CAMERA_PREFIX}{}:", self.ticket), "")
            .replace(&self.ticket, "")
    }
}

#[derive(Default)]
pub(crate) struct SimulatedCameraExplainTickets(
    Mutex<std::collections::HashMap<String, SimulatedPhoto>>,
);

#[derive(Clone)]
pub(crate) struct SimulatedPhoto {
    pub(crate) session: String,
    pub(crate) turn: u64,
    pub(crate) grant: crate::debug_api::DebugAuthGrant,
    pub(crate) allowance_epoch: u64,
    expires: Instant,
    pub(crate) waiting: std::sync::Weak<SimulatedCameraRequest>,
}

impl SimulatedCameraExplainTickets {
    pub(crate) fn issue(
        &self,
        device: &str,
        session: &str,
        turn: u64,
        grant: crate::debug_api::DebugAuthGrant,
        waiting: std::sync::Weak<SimulatedCameraRequest>,
        allowance: &crate::SimulatedCameraAllowance,
    ) -> Option<String> {
        let request = waiting.upgrade()?;
        let tagged = format!(
            "{SIMULATED_CAMERA_PREFIX}{}:{}",
            request.ticket, request.question
        );
        drop(request);
        if waiting.strong_count() == 0 {
            return None;
        }
        let allowance_epoch = allowance()?;
        let mut pending = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        pending.retain(|_, item| item.expires > now && item.waiting.strong_count() != 0);
        pending.insert(
            device.to_owned(),
            SimulatedPhoto {
                session: session.to_owned(),
                turn,
                grant,
                allowance_epoch,
                expires: now + Duration::from_secs(crate::vision::CAMERA_TICKET_TTL_SECS),
                waiting,
            },
        );
        Some(tagged)
    }

    pub(crate) fn redeem(
        &self,
        device: &str,
        session: &str,
        tagged: &str,
        generation: u64,
        current_allowance_epoch: Option<u64>,
    ) -> Option<(String, SimulatedPhoto)> {
        let current_epoch = current_allowance_epoch?;
        let (ticket, question) = tagged.split_once(':')?;
        let mut pending = self.0.lock().ok()?;
        let item = pending.get(device)?;
        let request = item.waiting.upgrade()?;
        if !crate::vision::constant_time_ticket_eq(&request.ticket, ticket)
            || item.session != session
            || item.grant.generation != generation
            || item.allowance_epoch != current_epoch
            || item.expires <= Instant::now()
            || request.question != question
        {
            return None;
        }
        Some((question.to_owned(), pending.remove(device)?))
    }
}

// 真实问题以保留前缀开头时仅转义一次，包括用户自己输入的转义符。
pub(crate) fn camera_question_needs_escape(question: &str) -> bool {
    question
        .trim_start_matches(|ch: char| ch.is_whitespace() || ch == '\\')
        .starts_with(SIMULATED_CAMERA_PREFIX)
}

/// 校验模拟轮次中是否允许执行工具 `name`（若为设备端 MCP 工具，可传入其原始名 `device_original`）。
/// 返回 `Ok(())` 表示允许执行；返回 `Err(reason)` 表示拒绝，调用方必须直接把原因回填大模型且不得触发审批。
pub fn check_simulated_tool(
    name: &str,
    device_original: Option<&str>,
    arguments: &str,
    trusted_read_only: bool,
) -> Result<(), String> {
    if is_camera_or_vision_tool(name, device_original) {
        return Err(SIMULATED_CAMERA_DENIED_REASON.into());
    }
    let args: Value = if arguments.trim().is_empty() {
        Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_str(arguments).unwrap_or(Value::Null)
    };
    let action = arg_non_empty_str(&args, "action").map(str::to_ascii_lowercase);

    // 1. 设备端 MCP 工具：按白名单放行只读信息与音量/亮度/主题/预览，拒绝固件、唤醒词/资源包、重启、拍照与未知控制
    if device_original.is_some() || name.starts_with("device__") {
        let canonical = canonical_device_tool(device_original.unwrap_or(name));
        if canonical.contains("firmware")
            || canonical.contains("upgrade")
            || canonical.contains("reboot")
            || canonical.contains("assets")
            || canonical.contains("download_url")
            || canonical.contains("wake_word")
            || canonical.contains("reconfigure_wifi")
            || canonical.contains("factory_reset")
        {
            return Err(
                "模拟轮次禁止执行固件升级、资源包或唤醒词推送、设备重启及网络重配置".into(),
            );
        }
        let allowed = matches!(
            canonical.as_str(),
            "self_get_device_status"
                | "self_audio_speaker_set_volume"
                | "self_audio_speaker_get_volume"
                | "self_audio_speaker_mute"
                | "self_screen_set_brightness"
                | "self_screen_set_theme"
                | "self_screen_get_info"
                | "self_screen_preview_image"
                | "self_disp_setbacklight"
                | "self_battery_get_level"
        );
        return if allowed {
            Ok(())
        } else {
            Err(format!(
                "模拟轮次仅允许查询设备信息或调节音量、亮度、主题等无风险控制，已拒绝设备工具 {name}"
            ))
        };
    }

    // 2. 内置激光、家居、本机 Agent、信息与语音工具
    match name {
        "laser_workflow_tool" => match action.as_deref() {
            Some("status" | "recent" | "list" | "preview") => Ok(()),
            _ => Err(
                "模拟轮次禁止发送激光加工任务、续雕、走边框或取消任务（仅允许查询与生成预览）"
                    .into(),
            ),
        },
        "laser_safe_action_tool" => match action.as_deref() {
            Some("status") => Ok(()),
            _ => Err(
                "模拟轮次禁止执行激光机移动、回零、解锁、实时倍率、暂停、继续或急停等物理控制（仅允许查询状态）"
                    .into(),
            ),
        },
        "regenerate_text_laser_task_tool" => {
            if arg_non_empty_str(&args, "feedback_id").is_some() {
                Err("模拟轮次禁止采纳反馈建议修改任务参数".into())
            } else if arg_bool(&args, "confirmed") && arg_bool(&args, "send_after_generate") {
                Err("模拟轮次只允许重新生成雕刻预览，禁止发送任务".into())
            } else {
                Ok(())
            }
        }
        "run_calibration_grid_tool" => {
            if arg_non_empty_str(&args, "calibration_id").is_some() || arg_bool(&args, "confirmed")
            {
                Err("模拟轮次只允许生成标定矩阵预览，禁止向设备发送标定任务".into())
            } else {
                Ok(())
            }
        }
        "material_params_tool" => match action.as_deref() {
            None | Some("list" | "get" | "recommend" | "export") => Ok(()),
            _ => Err("模拟轮次禁止修改、导入或删除材料参数库".into()),
        },
        "select_calibration_cell_tool" => Err("模拟轮次禁止将标定结果写入材料参数库".into()),
        "check_laser_connection_tool" | "refine_laser_params_from_feedback_tool" => Ok(()),
        "hass_get_state" => Ok(()),
        "hass_set_state" | "hass_play_music" => Err("模拟轮次禁止执行智能家居控制动作".into()),
        n if n.starts_with("hass_") => Err("模拟轮次禁止执行智能家居控制动作".into()),
        "agent_codex" | "agent_claude_code" | "command_execution_tool" | "open_app_tool" => {
            Err("模拟轮次禁止执行本机 Agent 或系统命令".into())
        }
        "agent_run_list" | "agent_run_detail" => Ok(()),
        "play_music" => Err("整体测试期间不播放音乐以免干扰后续测试".into()),
        "get_weather" | "get_news" | "get_lunar" | "web_search" | "search_rag"
        | "end_conversation" | "stay_silent" => Ok(()),
        "voice_persona_tool" => Err("模拟轮次不允许修改说话角色设置".into()),
        "voice_timer_tool" => match action.as_deref() {
            Some("list") => Ok(()),
            _ => Err("模拟轮次禁止设置或取消计时提醒（仅允许 list 查询）".into()),
        },
        crate::host_camera::CAMERA_LOOK_TOOL_NAME => Err(SIMULATED_CAMERA_DENIED_REASON.into()),
        // 3. 第三方 MCP 工具：仅放行用户在设置中明确标为可信只读的工具，其余一律拒绝（绝不进入桌面审批）
        n if n.contains("__") => {
            if trusted_read_only {
                Ok(())
            } else {
                Err(format!(
                    "模拟轮次禁止执行未标记为可信只读的第三方 MCP 工具 {n}"
                ))
            }
        }
        other => Err(format!("模拟轮次拒绝执行未知工具 {other} 以防意外副作用")),
    }
}

/// 构造返回给大模型的模拟门禁拒绝 JSON（明确告诉模型这是模拟联调拦截，而非设备故障）。
pub fn blocked_tool_reply(name: &str, reason: &str) -> String {
    serde_json::json!({
        "success": false,
        "error_code": "simulated_turn_blocked",
        "blocked_by_simulation": true,
        "tool": name,
        "result": reason,
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulated_gate_blocks_physical_actions_and_allows_preview_and_safe_device_controls() {
        // 激光物理控制一律拒绝
        assert!(
            check_simulated_tool(
                "laser_workflow_tool",
                None,
                r#"{"action":"confirm_send","workflow_id":"wf-1","confirmed":true}"#,
                false
            )
            .is_err()
        );
        assert!(
            check_simulated_tool(
                "laser_workflow_tool",
                None,
                r#"{"action":"resume","workflow_id":"wf-1","confirmed":true}"#,
                false
            )
            .is_err()
        );
        assert!(
            check_simulated_tool(
                "laser_workflow_tool",
                None,
                r#"{"action":"frame","workflow_id":"wf-1"}"#,
                false
            )
            .is_err()
        );
        assert!(
            check_simulated_tool(
                "laser_safe_action_tool",
                None,
                r#"{"action":"absolute_move","x_mm":10,"y_mm":10,"confirmed":true}"#,
                false
            )
            .is_err()
        );
        assert!(
            check_simulated_tool(
                "laser_safe_action_tool",
                None,
                r#"{"action":"relative_move","dx_mm":5,"confirmed":true}"#,
                false
            )
            .is_err()
        );
        assert!(
            check_simulated_tool(
                "laser_safe_action_tool",
                None,
                r#"{"action":"home","confirmed":true}"#,
                false
            )
            .is_err()
        );
        assert!(
            check_simulated_tool(
                "laser_safe_action_tool",
                None,
                r#"{"action":"unlock","confirmed":true}"#,
                false
            )
            .is_err()
        );
        assert!(
            check_simulated_tool(
                "laser_safe_action_tool",
                None,
                r#"{"action":"feed_plus_10"}"#,
                false
            )
            .is_err()
        );
        assert!(
            check_simulated_tool(
                "laser_safe_action_tool",
                None,
                r#"{"action":"power_minus_10"}"#,
                false
            )
            .is_err()
        );
        // r76 已移除的 5 个旧工具不再在白名单内，一律按未知工具拒绝
        for removed in [
            "laser_grbl_tool",
            "laser_network_grbl_tool",
            "recommend_laser_params_tool",
            "generate_text_laser_task_tool",
            "start_tuned_job_tool",
        ] {
            assert!(
                check_simulated_tool(removed, None, r#"{"action":"status"}"#, false).is_err(),
                "已移除工具 {removed} 必须在模拟门禁被拒绝"
            );
        }

        // 家居控制、本机 Agent、固件/唤醒词推送一律拒绝
        assert!(
            check_simulated_tool(
                "hass_set_state",
                None,
                r#"{"entity_id":"light.desk","state":"on"}"#,
                false
            )
            .is_err()
        );
        assert!(check_simulated_tool("agent_codex", None, r#"{"prompt":"ls"}"#, false).is_err());
        assert!(
            check_simulated_tool("agent_claude_code", None, r#"{"prompt":"ls"}"#, false).is_err()
        );
        assert!(
            check_simulated_tool(
                "device__self_upgrade_firmware",
                Some("self.upgrade_firmware"),
                "{}",
                false
            )
            .is_err()
        );
        assert!(
            check_simulated_tool(
                "device__self_assets_set_download_url",
                Some("self.assets.set_download_url"),
                r#"{"url":"http://127.0.0.1/a.bin"}"#,
                false
            )
            .is_err()
        );
        assert!(
            check_simulated_tool("device__self_reboot", Some("self.reboot"), "{}", false).is_err()
        );

        // 预览、只读查询、设备自身音量/亮度控制放行
        assert!(
            check_simulated_tool(
                "laser_workflow_tool",
                None,
                r#"{"action":"preview","text":"新年快乐","material":"椴木","thickness_mm":3}"#,
                false
            )
            .is_ok()
        );
        assert!(
            check_simulated_tool(
                "laser_safe_action_tool",
                None,
                r#"{"action":"status"}"#,
                false
            )
            .is_ok()
        );
        assert!(check_simulated_tool("check_laser_connection_tool", None, "{}", false).is_ok());
        assert!(
            check_simulated_tool(
                "device__self_audio_speaker_set_volume",
                Some("self.audio_speaker.set_volume"),
                r#"{"volume":50}"#,
                false
            )
            .is_ok()
        );
        assert!(
            check_simulated_tool(
                "device__self_screen_set_brightness",
                Some("self.screen.set_brightness"),
                r#"{"brightness":70}"#,
                false
            )
            .is_ok()
        );
        assert!(
            check_simulated_tool(
                "device__self_get_device_status",
                Some("self.get_device_status"),
                "{}",
                false
            )
            .is_ok()
        );

        // 审查回归：数字型布尔值、标定落库写入材料库、R3 反馈采纳、修改角色均须拦截
        assert!(
            check_simulated_tool(
                "run_calibration_grid_tool",
                None,
                r#"{"material":"椴木","confirmed":1}"#,
                false
            )
            .is_err(),
            "数字 1 等价于 true，不得绕过发送拦截"
        );
        assert!(
            check_simulated_tool(
                "select_calibration_cell_tool",
                None,
                r#"{"calibration_id":"cal-1","cell_number":2}"#,
                false
            )
            .is_err(),
            "标定选格会覆写材料库，模拟轮次必须拒绝"
        );
        assert!(
            check_simulated_tool(
                "regenerate_text_laser_task_tool",
                None,
                r#"{"task_id":"wf-1","feedback_id":"fb-1"}"#,
                false
            )
            .is_err(),
            "带 feedback_id 属于 R3 反馈采纳，模拟轮次必须拒绝"
        );
        assert!(
            check_simulated_tool("voice_persona_tool", None, r#"{"persona":"moss"}"#, false)
                .is_err(),
            "修改说话角色须命中显式拒绝分支"
        );

        // VE4：测试时间窗与模拟轮次禁止播放音乐，避免多分钟播歌干扰后续串行测试
        let music_err =
            check_simulated_tool("play_music", None, r#"{"random":true}"#, false).unwrap_err();
        assert!(
            music_err.contains("整体测试期间不播放音乐以免干扰后续测试"),
            "play_music 拒绝原因须明确：{music_err}"
        );

        // r77 / n144：计时提醒在模拟轮次仅允许 list，禁止 set 与 cancel
        assert!(
            check_simulated_tool("voice_timer_tool", None, r#"{"action":"list"}"#, false).is_ok()
        );
        assert!(
            check_simulated_tool(
                "voice_timer_tool",
                None,
                r#"{"action":"set","duration_seconds":60,"content":"喝水"}"#,
                false
            )
            .is_err()
        );
        assert!(
            check_simulated_tool(
                "voice_timer_tool",
                None,
                r#"{"action":"cancel","timer_id":"t-1"}"#,
                false
            )
            .is_err()
        );
        assert!(check_simulated_tool("voice_timer_tool", None, "{}", false).is_err());

        // n270（取代 n262 / n263 一次性许可）：模拟轮次与测试时间窗默认拒绝所有拍照与看图工具（含小智自带摄像头与 camera_look_tool），
        // 仅桌面主窗口开启「允许 AI 测试看照片」开关时放行。
        let device_cam_err = check_simulated_tool(
            "device__self_camera_take_photo",
            Some("self.camera.take_photo"),
            r#"{"question":"看看前面"}"#,
            false,
        )
        .unwrap_err();
        assert!(
            device_cam_err.contains("允许 AI 测试看照片"),
            "device__self_camera_take_photo 必须默认拒绝并指引打开开关：{device_cam_err}"
        );
        for blocked_args in [
            r#"{"source":"xiaozhi","question":"看看前面"}"#,
            r#"{"source":"usb","question":"看看木板"}"#,
            r#"{"source":"lan","question":"看看台面"}"#,
            r#"{"source":"auto","question":"帮我看一眼"}"#,
            r#"{"question":"缺省源"}"#,
            r#"{}"#,
        ] {
            let err =
                check_simulated_tool("camera_look_tool", None, blocked_args, false).unwrap_err();
            assert!(
                err.contains("允许 AI 测试看照片"),
                "args={blocked_args} 拒绝原因须明确指引开关：{err}"
            );
        }
    }

    #[test]
    fn simulated_camera_ticket_binds_session_generation_allowance_question_and_waiter() {
        use serde_json::json;
        let tickets = SimulatedCameraExplainTickets::default();
        let grant = crate::debug_api::DebugAuthGrant { generation: 7 };
        let allowance: crate::SimulatedCameraAllowance = Arc::new(|| Some(42));
        let issue = || {
            let request = SimulatedCameraRequest::new(&json!({"question":"看:这里"})).unwrap();
            let wire = tickets
                .issue("a", "s", 1, grant, Arc::downgrade(&request), &allowance)
                .unwrap();
            (
                request,
                wire.strip_prefix(SIMULATED_CAMERA_PREFIX)
                    .unwrap()
                    .to_owned(),
            )
        };
        let (_first, tag) = issue();
        assert!(tickets.redeem("b", "s", &tag, 7, Some(42)).is_none());
        assert!(tickets.redeem("a", "other", &tag, 7, Some(42)).is_none());
        assert!(tickets.redeem("a", "s", &tag, 8, Some(42)).is_none());
        assert!(tickets.redeem("a", "s", &tag, 7, None).is_none());
        assert!(tickets.redeem("a", "s", &tag, 7, Some(43)).is_none());
        assert!(
            tickets
                .redeem("a", "s", &format!("{tag}！"), 7, Some(42))
                .is_none()
        );
        assert_eq!(
            tickets.redeem("a", "s", &tag, 7, Some(42)).unwrap().0,
            "看:这里"
        );
        assert!(tickets.redeem("a", "s", &tag, 7, Some(42)).is_none());

        let (cancelled, second) = issue();
        assert_ne!(tag, second);
        drop(cancelled);
        assert!(tickets.redeem("a", "s", &second, 7, Some(42)).is_none());
        let (_live, third) = issue();
        tickets.0.lock().unwrap().get_mut("a").unwrap().expires = Instant::now();
        assert!(tickets.redeem("a", "s", &third, 7, Some(42)).is_none());
    }
}
