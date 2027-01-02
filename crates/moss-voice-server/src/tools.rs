//! MOSS 工具接入对话（内置语音技术书 §5.2，NV4）。
//!
//! 本 crate 不依赖 laser-*：宿主（桌面端）实现 [`ToolHost`]，以 `CallerContext::Voice` 调用
//! `laser_mcp::dispatch_tool_call_with`（`laser_host::voice_tool_call`）。安全判定全部在执行层：
//! R4 与未分级工具拒绝，R3 在宿主调用前核对口头确认，严格模式走桌面审批。
//! - 把 MCP 工具清单转成模型的工具定义；
//! - 在阻塞线程里执行同步的工具调用；
//! - **结果为 `approval_required` 时直接朗读固定话术**，不交给模型改写，避免模型说成“已经开始加工”；
//! - 其他结果截断后交给模型组织回答。

use std::sync::Arc;

use moss_voice_providers::{BoxFuture, ToolSpec};
use serde_json::{Value, json};

use crate::conversation::{ToolContext, ToolExecutor, ToolOutcome};

/// 交给模型的工具结果最长字符数（避免把完整的作业详情塞进上下文）
const MAX_RESULT_CHARS: usize = 1500;

/// R3 生成审批后朗读的话（后端未给出 speech 时使用）
pub const APPROVAL_SPEECH: &str = "已发到电脑，请在电脑上的 MOSS 里确认后开始。";
/// 后端 R3 审批默认返回的固定朗读话术
pub const SUBMITTED_APPROVAL_SPEECH: &str = "已提交，请在电脑上的 MOSS 里确认后开始。";

/// 一次工具调用的结果（与 MCP 工具结果相同的三个字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolHostResult {
    pub success: bool,
    pub result: String,
    pub detail: Option<String>,
}

/// 宿主提供的工具调用面。`call` 是同步的，会在阻塞线程中执行。
pub trait ToolHost: Send + Sync {
    fn laser_rule(&self, name: &str, arguments: &Value) -> crate::conversation::LaserRule;
    fn call_for_approval(&self, context: &ToolContext, name: &str, args: &Value) -> ToolHostResult {
        self.call(context, name, args)
    }
    fn laser_target(
        &self,
        _name: &str,
        _arguments: &Value,
    ) -> Result<crate::conversation::LaserTarget, &'static str> {
        Err("无法核对机器状态")
    }
    /// 转发时只核对进程内连接和急停状态，不能再取数据库锁或探测硬件。
    fn laser_target_is_current(&self, _target: &crate::conversation::LaserTarget) -> bool {
        false
    }
    /// MCP `tools/list` 格式：`{"tools":[{"name","description","inputSchema"}]}`
    fn list(&self) -> Value;
    fn call(&self, context: &ToolContext, name: &str, arguments: &Value) -> ToolHostResult;
    /// 带实时轮次有效性校验的工具调用入口（默认退回 `call`；防打断抢跑的工具如本机 Agent 在此接入）。
    fn call_with_live(
        &self,
        context: &ToolContext,
        name: &str,
        arguments: &Value,
        _live: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    ) -> ToolHostResult {
        self.call(context, name, arguments)
    }
    /// 只读读取最近的加工任务（加工结束播报轮询）。默认不支持，返回 `None` 即不轮询。
    /// 这条通道**不走工具分发**，因此不计入工具调用统计，也不对模型暴露。
    fn recent_workflows(&self, _device_id: &str, _session_id: &str) -> Option<Value> {
        None
    }
    /// 只读查询当前是否有正在运行/待决的激光加工或走边框任务（VA2 #2 模拟轮次急停门禁专用）。
    fn has_active_laser_job(&self) -> Option<bool> {
        None
    }
    /// n70 只读读取某个加工任务的刀路预览原图（PNG / JPEG 字节），同样不走工具分发。默认不支持。
    fn workflow_preview(
        &self,
        _device_id: &str,
        _session_id: &str,
        _workflow_id: &str,
    ) -> Option<Vec<u8>> {
        None
    }
}

/// 把宿主的工具交给对话。工具清单每轮重新读取：用户在语音中心关闭或打开工具（NV8）后，下一轮对话即生效。
pub struct HostTools {
    host: Arc<dyn ToolHost>,
}

impl HostTools {
    pub fn new(host: Arc<dyn ToolHost>) -> Self {
        Self { host }
    }

    /// 宿主清单里标了 `x-moss-trusted-read-only` 的工具（用户设为“允许”的第三方只读工具，n101）。
    pub fn trusted_read_only(&self, name: &str) -> bool {
        self.host.list()["tools"].as_array().is_some_and(|tools| {
            tools.iter().any(|tool| {
                tool["name"].as_str() == Some(name) && tool["x-moss-trusted-read-only"] == true
            })
        })
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        self.host.list()["tools"]
            .as_array()
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|tool| {
                        Some(ToolSpec {
                            name: tool["name"].as_str()?.to_owned(),
                            description: tool["description"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned(),
                            parameters: tool
                                .get("inputSchema")
                                .cloned()
                                .unwrap_or_else(|| json!({"type": "object"})),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// 结果是否为“已生成桌面审批”；是则返回要朗读的话。
pub fn approval_speech(result: &ToolHostResult) -> Option<String> {
    let body: Value = serde_json::from_str(result.detail.as_deref()?).ok()?;
    let inner = body.get("result")?;
    (inner.get("status")?.as_str()? == "approval_required").then(|| {
        inner
            .get("speech")
            .and_then(Value::as_str)
            .filter(|speech| !speech.is_empty())
            .unwrap_or(APPROVAL_SPEECH)
            .to_owned()
    })
}

fn truncate(text: &str) -> String {
    if text.chars().count() <= MAX_RESULT_CHARS {
        return text.to_owned();
    }
    let mut short: String = text.chars().take(MAX_RESULT_CHARS).collect();
    short.push_str("…（已截断）");
    short
}

/// 仅用于前端渲染或后端门禁校验、对大模型组织口语回答毫无帮助的大体积内部字段。
const MODEL_STRIPPED_DETAIL_KEYS: &[&str] = &[
    "frame_hull_mm",
    "gcode_sha256",
    "confirmation_snapshot",
    "gcode_file",
    "image_file",
    "preview_svg",
    "svg_preview",
];

/// 对交给大模型的 JSON `detail` 做无损语义瘦身：
/// 去掉缩进空白、`null` 空字段与凸包多边形/哈希等纯内部字段，并将超长 `workflows` 列表收敛到最近 3 条，
/// 防止 `artifacts.frame_hull_mm` 或历史列表把排在后面的 `workflow_id`、`status` 与总数挤出 1500 字截断窗口。
fn compact_detail_value(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|key, v| {
                !v.is_null() && !MODEL_STRIPPED_DETAIL_KEYS.contains(&key.as_str())
            });
            let overflow_total = map
                .get("workflows")
                .and_then(Value::as_array)
                .and_then(|arr| (arr.len() > 3).then_some(arr.len()));
            if let Some(total) = overflow_total {
                if let Some(arr) = map.get_mut("workflows").and_then(Value::as_array_mut) {
                    arr.truncate(3);
                }
                map.insert("workflows_total".to_owned(), json!(total));
            }
            for child in map.values_mut() {
                compact_detail_value(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                compact_detail_value(item);
            }
        }
        _ => {}
    }
}

/// 是否属于 MOSS 激光工具（8 个核心激光工具及 `laser_` 前缀内置工具；排除 `<server>__<tool>` 第三方 MCP 与 `device__`）。
pub fn is_laser_tool(name: &str) -> bool {
    !name.contains("__")
        && (name.starts_with("laser_")
            || matches!(
                name,
                "check_laser_connection_tool"
                    | "material_params_tool"
                    | "regenerate_text_laser_task_tool"
                    | "refine_laser_params_from_feedback_tool"
                    | "select_calibration_cell_tool"
                    | "run_calibration_grid_tool"
            ))
}

fn compact_detail_for_model(detail: &str) -> String {
    match serde_json::from_str::<Value>(detail) {
        Ok(mut parsed) => {
            compact_detail_value(&mut parsed);
            truncate(&parsed.to_string())
        }
        Err(_) => truncate(detail),
    }
}

/// 模型看到的工具结果：成败、摘要与详情（激光工具做去噪瘦身与截断，第三方 MCP 与其他工具保持原样仅按上限截断）。
pub fn outcome_for_model(tool_name: &str, result: &ToolHostResult) -> String {
    let mut value = json!({"success": result.success, "result": result.result});
    if let Some(detail) = result.detail.as_deref().filter(|detail| !detail.is_empty()) {
        let detail_for_model = if is_laser_tool(tool_name) {
            compact_detail_for_model(detail)
        } else {
            truncate(detail)
        };
        value["detail"] = Value::String(detail_for_model);
    }
    value.to_string()
}

impl ToolExecutor for HostTools {
    fn call_raw<'a>(
        &'a self,
        context: &'a ToolContext,
        name: &'a str,
        arguments: &'a str,
    ) -> BoxFuture<'a, ToolHostResult> {
        Box::pin(async move {
            let Ok(arguments) = serde_json::from_str::<Value>(arguments) else {
                return ToolHostResult {
                    success: false,
                    result: "工具参数无效".into(),
                    detail: None,
                };
            };
            let host = self.host.clone();
            let context = context.clone();
            let name = name.to_owned();
            let turn = crate::conversation::RELEASED_TURN
                .try_with(Clone::clone)
                .ok();
            let running = Arc::new(());
            let weak = Arc::downgrade(&running);
            tokio::task::spawn_blocking(move || {
                crate::conversation::laser_consent::dispatch(
                    host, &context, &name, arguments, turn, weak, None,
                )
            })
            .await
            .unwrap_or_else(|_| ToolHostResult {
                success: false,
                result: "工具执行失败".into(),
                detail: None,
            })
        })
    }
    fn recent_workflows<'a>(&'a self, context: &'a ToolContext) -> BoxFuture<'a, Option<Value>> {
        Box::pin(async move {
            let host = self.host.clone();
            let device = context.device_id.clone();
            let session = context.session_id.clone();
            tokio::task::spawn_blocking(move || host.recent_workflows(&device, &session))
                .await
                .ok()
                .flatten()
        })
    }
    fn has_active_laser_job<'a>(&'a self, context: &'a ToolContext) -> BoxFuture<'a, Option<bool>> {
        Box::pin(async move {
            let host = self.host.clone();
            if let Some(active) = tokio::task::spawn_blocking(move || host.has_active_laser_job())
                .await
                .ok()
                .flatten()
            {
                return Some(active);
            }
            let recent = self.recent_workflows(context).await?;
            Some(crate::sim_guard::has_active_job_in_recent_workflows(
                &recent,
            ))
        })
    }
    fn workflow_preview<'a>(
        &'a self,
        context: &'a ToolContext,
        workflow_id: &'a str,
    ) -> BoxFuture<'a, Option<Vec<u8>>> {
        Box::pin(async move {
            let host = self.host.clone();
            let device = context.device_id.clone();
            let session = context.session_id.clone();
            let workflow = workflow_id.to_owned();
            tokio::task::spawn_blocking(move || host.workflow_preview(&device, &session, &workflow))
                .await
                .ok()
                .flatten()
        })
    }
    fn tools(&self) -> Vec<ToolSpec> {
        self.specs()
    }

    fn trusted_read_only(&self, name: &str) -> bool {
        HostTools::trusted_read_only(self, name)
    }

    fn call<'a>(
        &'a self,
        context: &'a ToolContext,
        name: &'a str,
        arguments: &'a str,
    ) -> BoxFuture<'a, ToolOutcome> {
        Box::pin(async move {
            let arguments = if arguments.trim().is_empty() {
                "{}"
            } else {
                arguments
            };
            let Ok(arguments) = serde_json::from_str::<Value>(arguments) else {
                return ToolOutcome::Reply(format!(
                    "调用 {name} 的参数不是合法的 JSON，请重新生成参数"
                ));
            };
            let running = Arc::new(());
            let live: Option<Arc<dyn Fn() -> bool + Send + Sync>> =
                if crate::conversation::is_agent_tool(name) {
                    let Ok(turn) = crate::conversation::RELEASED_TURN.try_with(Clone::clone) else {
                        return ToolOutcome::Reply(
                            "本轮语音未放行或已取消，未启动 Agent 任务".into(),
                        );
                    };
                    if !turn.live() {
                        return ToolOutcome::Reply(
                            "本轮语音已打断或取消，未启动 Agent 任务".into(),
                        );
                    }
                    let active = crate::conversation::ActiveCall::new(turn, &running);
                    Some(Arc::new(move || active.live()))
                } else {
                    None
                };
            let host = self.host.clone();
            let context = context.clone();
            let name_owned = name.to_owned();
            let live_for_worker = live.clone();
            let turn = crate::conversation::RELEASED_TURN
                .try_with(Clone::clone)
                .ok();
            let weak = Arc::downgrade(&running);
            let joined = tokio::task::spawn_blocking(move || {
                if let Some(check) = &live_for_worker
                    && !check()
                {
                    return ToolHostResult {
                        success: false,
                        result: "本轮语音已打断或取消，未启动 Agent 任务".into(),
                        detail: None,
                    };
                }
                crate::conversation::laser_consent::dispatch(
                    host,
                    &context,
                    &name_owned,
                    arguments,
                    turn,
                    weak,
                    live_for_worker,
                )
            })
            .await;
            drop(running);
            let result = match joined {
                Ok(result) => result,
                Err(_) => return ToolOutcome::Reply(format!("工具 {name} 执行失败")),
            };
            match approval_speech(&result) {
                Some(speech) => ToolOutcome::Speak(speech),
                None => ToolOutcome::Reply(outcome_for_model(name, &result)),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    struct FakeHost {
        calls: Mutex<Vec<(String, Value, String)>>,
    }

    impl ToolHost for FakeHost {
        fn laser_rule(&self, _: &str, _: &Value) -> crate::conversation::LaserRule {
            crate::conversation::LaserRule::DesktopApproval
        }
        fn list(&self) -> Value {
            json!({"tools": [
                {"name": "laser_workflow_tool", "description": "加工流程", "inputSchema": {"type": "object", "properties": {"action": {"type": "string"}}}},
                {"name": "no_schema_tool"},
                {"description": "缺名字的条目被忽略"}
            ]})
        }

        fn call(&self, context: &ToolContext, name: &str, arguments: &Value) -> ToolHostResult {
            self.calls.lock().unwrap().push((
                name.to_owned(),
                arguments.clone(),
                context.device_id.clone(),
            ));
            match arguments["action"].as_str() {
                Some("confirm_send") => ToolHostResult {
                    success: true,
                    result: "已提交".into(),
                    detail: Some(json!({"success": true, "result": {"status": "approval_required", "approval_id": "apr_1", "speech": "已提交，请在电脑上的 MOSS 里确认后开始。"}}).to_string()),
                },
                Some("big") => ToolHostResult { success: true, result: "完成".into(), detail: Some("字".repeat(5000)) },
                _ => ToolHostResult { success: false, result: "未找到该任务".into(), detail: None },
            }
        }
    }

    fn context() -> ToolContext {
        ToolContext {
            device_id: "aa:bb".into(),
            session_id: "s1".into(),
            requested_at: std::time::Instant::now(),
        }
    }

    #[tokio::test]
    async fn approval_results_are_spoken_verbatim_and_others_go_to_the_model() {
        let host = Arc::new(FakeHost {
            calls: Mutex::default(),
        });
        let tools = HostTools::new(host.clone());
        let specs = tools.tools();
        assert_eq!(specs.len(), 2);
        assert_eq!(
            specs[0].parameters["properties"]["action"]["type"],
            "string"
        );
        assert_eq!(specs[1].parameters, json!({"type": "object"}));

        let outcome = tools
            .call(
                &context(),
                "laser_workflow_tool",
                r#"{"action":"confirm_send","confirmed":true}"#,
            )
            .await;
        assert_eq!(
            outcome,
            ToolOutcome::Speak("已提交，请在电脑上的 MOSS 里确认后开始。".into())
        );
        let outcome = tools
            .call(&context(), "laser_workflow_tool", r#"{"action":"status"}"#)
            .await;
        let ToolOutcome::Reply(text) = outcome else {
            panic!()
        };
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            (value["success"].as_bool(), value["result"].as_str()),
            (Some(false), Some("未找到该任务"))
        );
        let ToolOutcome::Reply(text) = tools
            .call(&context(), "laser_workflow_tool", r#"{"action":"big"}"#)
            .await
        else {
            panic!()
        };
        assert!(text.chars().count() < 1700 && text.contains("已截断"));
        // 参数不合法时不调用宿主
        let ToolOutcome::Reply(text) = tools
            .call(&context(), "laser_workflow_tool", "{not json")
            .await
        else {
            panic!()
        };
        assert!(text.contains("不是合法的 JSON"));
        {
            let calls = host.calls.lock().unwrap();
            assert_eq!(calls.len(), 3);
            assert_eq!(calls[0].2, "aa:bb", "宿主收到设备身份");
        }
        // 空参数按 {} 处理
        tools.call(&context(), "laser_workflow_tool", "").await;
        assert_eq!(host.calls.lock().unwrap()[3].1, json!({}));
    }

    #[test]
    fn approval_detection_needs_the_status_field() {
        let plain = ToolHostResult {
            success: true,
            result: "ok".into(),
            detail: Some(r#"{"result":{"status":"sending"}}"#.into()),
        };
        assert_eq!(approval_speech(&plain), None);
        let no_speech = ToolHostResult {
            success: true,
            result: "ok".into(),
            detail: Some(r#"{"result":{"status":"approval_required"}}"#.into()),
        };
        assert_eq!(
            approval_speech(&no_speech).as_deref(),
            Some(APPROVAL_SPEECH)
        );
        assert_eq!(
            approval_speech(&ToolHostResult {
                success: true,
                result: String::new(),
                detail: Some("not json".into())
            }),
            None
        );
    }

    /// NV8：工具清单每轮重新读取，宿主关闭工具后下一轮对话就看不到它。
    #[test]
    fn tool_list_is_read_again_every_turn() {
        struct SwitchHost(std::sync::atomic::AtomicBool);
        impl ToolHost for SwitchHost {
            fn laser_rule(&self, _: &str, _: &Value) -> crate::conversation::LaserRule {
                crate::conversation::LaserRule::Pass
            }
            fn list(&self) -> Value {
                if self.0.load(std::sync::atomic::Ordering::SeqCst) {
                    json!({"tools": [{"name": "a_tool"}, {"name": "b_tool"}]})
                } else {
                    json!({"tools": [{"name": "a_tool"}]})
                }
            }
            fn call(&self, _: &ToolContext, _: &str, _: &Value) -> ToolHostResult {
                ToolHostResult {
                    success: true,
                    result: String::new(),
                    detail: None,
                }
            }
        }
        let host = Arc::new(SwitchHost(std::sync::atomic::AtomicBool::new(true)));
        let tools = HostTools::new(host.clone());
        assert_eq!(tools.tools().len(), 2);
        host.0.store(false, std::sync::atomic::Ordering::SeqCst);
        let names: Vec<String> = tools.tools().into_iter().map(|spec| spec.name).collect();
        assert_eq!(names, ["a_tool"]);
    }

    #[test]
    fn outcome_for_model_strips_hull_and_null_noise_so_cancelled_workflow_status_survives() {
        let hull: Vec<[f64; 2]> = (0..24)
            .map(|i| [-4.57 + f64::from(i) * 0.31, 3.42 - f64::from(i) * 0.19])
            .collect();
        let make_wf = |idx: usize, status: &str| {
            json!({
                "artifacts": {
                    "actual_params": {"feed_rate": 1800.0, "laser_max_power": 420.0, "passes": 1, "power_scale": 1000.0},
                    "board_height_mm": null,
                    "board_width_mm": null,
                    "border": null,
                    "border_cut": false,
                    "border_cut_params": null,
                    "cut_options": null,
                    "fill_options": null,
                    "frame_hull_mm": hull,
                    "frame_mm": {"min_x": -4.57, "max_x": 4.57, "min_y": -4.59, "max_y": 4.59},
                    "gcode_file": "text-1796132489.gcode",
                    "gcode_sha256": "e8a1cb249e9821f30246b5297bd3b26b62d564333fcd1005ee2b4fcccecd8e61",
                    "image_file": "text-1796132489.png",
                    "width_mm": 9.14,
                    "height_mm": 9.18,
                },
                "confirmation_snapshot": {"gcode_sha256": "e8a1cb249e9821f30246b5297bd3b26b62d564333fcd1005ee2b4fcccecd8e61"},
                "input": {"material": "椴木", "text": "你", "thickness_mm": 3},
                "status": status,
                "workflow_id": format!("wf-1796132489-{idx}"),
            })
        };
        let workflows: Vec<Value> = (1..=7)
            .map(|i| make_wf(i, if i == 1 { "cancelled" } else { "completed" }))
            .collect();
        let pretty_detail = serde_json::to_string_pretty(&json!({
            "result": {
                "speech": "当前没有正在加工的任务；最近 7 条任务（前 3 条）：wf-1796132489-1（文字「你」，椴木 3mm，状态：cancelled（已取消，不可继续走边框或发送））。",
                "workflows": workflows,
            },
            "success": true,
        }))
        .unwrap();
        assert!(
            pretty_detail.chars().count() > 8000,
            "美化缩进后远超 1500 字上限: {}",
            pretty_detail.chars().count()
        );

        let rendered = outcome_for_model(
            "laser_workflow_tool",
            &ToolHostResult {
                success: true,
                result: "当前没有正在加工的任务".into(),
                detail: Some(pretty_detail),
            },
        );
        let outer: Value = serde_json::from_str(&rendered).unwrap();
        let inner_str = outer["detail"].as_str().unwrap();
        assert!(!inner_str.contains("frame_hull_mm"), "{inner_str}");
        assert!(!inner_str.contains("gcode_sha256"), "{inner_str}");
        assert!(!inner_str.contains("board_width_mm"), "{inner_str}");
        // 第一条已取消任务的编号与状态完整保留在窗口内
        assert!(inner_str.contains("wf-1796132489-1"), "{inner_str}");
        assert!(
            inner_str.contains("\"status\":\"cancelled\""),
            "{inner_str}"
        );
        assert!(inner_str.contains("\"workflows_total\":7"), "{inner_str}");
    }

    #[test]
    fn outcome_for_model_preserves_third_party_mcp_detail_verbatim_within_char_limit() {
        for laser_name in [
            "laser_workflow_tool",
            "laser_safe_action_tool",
            "check_laser_connection_tool",
            "material_params_tool",
            "regenerate_text_laser_task_tool",
            "refine_laser_params_from_feedback_tool",
            "select_calibration_cell_tool",
            "run_calibration_grid_tool",
        ] {
            assert!(is_laser_tool(laser_name), "{laser_name}");
        }
        assert!(!is_laser_tool("github__list_workflows"));
        assert!(!is_laser_tool("laser_ops__list_workflows"));
        assert!(!is_laser_tool("device__self_camera_take_photo"));
        assert!(!is_laser_tool("web_search"));

        let mcp_detail = serde_json::to_string_pretty(&json!({
            "workflows": [
                {"id": "ci-1", "name": "build"},
                {"id": "ci-2", "name": "lint"},
                {"id": "ci-3", "name": "test"},
                {"id": "ci-4", "name": "package"},
                {"id": "ci-5", "name": "release"},
            ],
            "image_file": "artifact.png",
            "optional_note": null,
        }))
        .unwrap();

        for tool_name in ["github__list_workflows", "laser_ops__list_workflows"] {
            let rendered = outcome_for_model(
                tool_name,
                &ToolHostResult {
                    success: true,
                    result: "已列出 5 条工作流".into(),
                    detail: Some(mcp_detail.clone()),
                },
            );
            let outer: Value = serde_json::from_str(&rendered).unwrap();
            assert_eq!(
                outer["detail"].as_str(),
                Some(mcp_detail.as_str()),
                "{tool_name} 第三方 MCP 工具结果不应被删字段或截断 workflows 数组"
            );
        }

        // 超出原有字符上限时仍正常按 MAX_RESULT_CHARS 截断
        let huge_mcp = serde_json::to_string_pretty(&json!({
            "workflows": (0..120).map(|i| json!({"id": format!("ci-{i}"), "log": "x".repeat(20)})).collect::<Vec<_>>(),
        }))
        .unwrap();
        let truncated = outcome_for_model(
            "github__list_workflows",
            &ToolHostResult {
                success: true,
                result: "完成".into(),
                detail: Some(huge_mcp),
            },
        );
        let outer_trunc: Value = serde_json::from_str(&truncated).unwrap();
        let detail_trunc = outer_trunc["detail"].as_str().unwrap();
        assert!(detail_trunc.ends_with("…（已截断）"), "{detail_trunc}");
        assert!(!detail_trunc.contains("workflows_total"), "{detail_trunc}");
    }

    /// 审查 #3：未放行轮次拒绝 Agent；放行后在 CLI 探测（阻塞线程）期间若异步调用被中止或轮次暂停，
    /// `call_with_live` 收到的实时有效性回调立即转 false，后续 0 次启动。
    #[tokio::test]
    async fn agent_tool_requires_live_released_turn_and_detects_abort_during_probe() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        struct ProbeHost {
            entered: tokio::sync::Notify,
            release: Arc<std::sync::Barrier>,
            saw_live_after_probe: Arc<AtomicBool>,
            calls: Arc<AtomicUsize>,
        }
        impl ToolHost for ProbeHost {
            fn laser_rule(&self, _: &str, _: &Value) -> crate::conversation::LaserRule {
                crate::conversation::LaserRule::Pass
            }
            fn list(&self) -> Value {
                json!({"tools": [{"name": "agent_codex"}]})
            }
            fn call(&self, _: &ToolContext, _: &str, _: &Value) -> ToolHostResult {
                self.calls.fetch_add(1, Ordering::SeqCst);
                ToolHostResult {
                    success: true,
                    result: "unexpected".into(),
                    detail: None,
                }
            }
            fn call_with_live(
                &self,
                _: &ToolContext,
                _: &str,
                _: &Value,
                live: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
            ) -> ToolHostResult {
                self.calls.fetch_add(1, Ordering::SeqCst);
                self.entered.notify_one();
                self.release.wait();
                let still_live = live.is_some_and(|check| check());
                self.saw_live_after_probe
                    .store(still_live, Ordering::Release);
                ToolHostResult {
                    success: still_live,
                    result: if still_live { "ok" } else { "cancelled" }.into(),
                    detail: None,
                }
            }
        }

        let calls = Arc::new(AtomicUsize::new(0));
        let saw_live = Arc::new(AtomicBool::new(true));
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let host = Arc::new(ProbeHost {
            entered: tokio::sync::Notify::new(),
            release: barrier.clone(),
            saw_live_after_probe: saw_live.clone(),
            calls: calls.clone(),
        });
        let tools = Arc::new(HostTools::new(host.clone()));

        // 1. 不在 RELEASED_TURN 作用域内直接被拒，不进宿主
        let denied = tools
            .call(&context(), "agent_codex", r#"{"task":"ls"}"#)
            .await;
        assert!(matches!(denied, ToolOutcome::Reply(msg) if msg.contains("未放行")));
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        // 2. 放行后进入探测，期间中止异步调用：running 强引用释放，live() 立即转 false
        let (_tx, release) = tokio::sync::watch::channel(true);
        let latch = Arc::new(crate::conversation::ToolLatch::default());
        assert!(latch.enter_tools());
        let turn = crate::conversation::ReleasedTurn::for_test(release, latch, None);
        let tools_task = tools.clone();
        let task = tokio::spawn(async move {
            crate::conversation::RELEASED_TURN
                .scope(
                    turn,
                    tools_task.call(&context(), "agent_codex", r#"{"task":"ls"}"#),
                )
                .await
        });
        host.entered.notified().await;
        task.abort();
        let _ = task.await;
        barrier.wait();
        // 给阻塞线程极短时间写回结果
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while saw_live.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            !saw_live.load(Ordering::Acquire),
            "调用方放弃后 live() 必须立即返回 false"
        );
    }
}
