use super::*;

/// 工具调用的上下文（NV4 用于构造 `CallerContext::Voice` 与审计）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolContext {
    pub device_id: String,
    pub session_id: String,
    /// 这一轮对话开始的时刻：此后按过急停，这一轮里的运动请求一律不执行（2026-12-24，技术书 r137）
    pub requested_at: std::time::Instant,
}

/// 工具执行结果的处理方式（esp32-server 的 `Action`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolOutcome {
    /// 结果回填给模型，由模型组织回答（`REQLLM`）
    Reply(String),
    /// 直接朗读这段话，不再询问模型（`RESPONSE`）；同时作为工具结果记入历史
    Speak(String),
    /// Trusted read-only music selection; only the device session may open it.
    PlayMusic { track_id: String, title: String },
}

/// 工具执行方。实现须线程安全；单次调用由对话层加 30 秒超时。
pub trait ToolExecutor: Send + Sync {
    fn tools(&self) -> Vec<ToolSpec>;
    /// 用户在第三方 MCP 设置里明确设为“允许”（免批准、确认过只读风险）的工具（n101）：
    /// 这类工具慢的时候可以像联网搜索一样转到后台查。默认不是；不根据服务端自己的 annotations 判断。
    fn trusted_read_only(&self, _name: &str) -> bool {
        false
    }
    fn call<'a>(
        &'a self,
        context: &'a ToolContext,
        name: &'a str,
        arguments: &'a str,
    ) -> BoxFuture<'a, ToolOutcome>;
    /// 固定路由读取完整结果，不能使用为模型截断的 JSON 详情。
    fn call_raw<'a>(
        &'a self,
        context: &'a ToolContext,
        name: &'a str,
        arguments: &'a str,
    ) -> BoxFuture<'a, crate::tools::ToolHostResult> {
        Box::pin(async move {
            let text = match self.call(context, name, arguments).await {
                ToolOutcome::Reply(s) | ToolOutcome::Speak(s) => s,
                ToolOutcome::PlayMusic { .. } => {
                    return crate::tools::ToolHostResult {
                        success: false,
                        result: "音乐必须通过设备会话播放".into(),
                        detail: None,
                    };
                }
            };
            let value: Value = serde_json::from_str(&text).unwrap_or_default();
            crate::tools::ToolHostResult {
                success: value["success"].as_bool().unwrap_or(false),
                result: value["result"]
                    .as_str()
                    .unwrap_or("工具未返回可验证的结果")
                    .to_owned(),
                detail: value["detail"].as_str().map(str::to_owned),
            }
        })
    }
    /// 只读读取最近的加工任务（加工结束播报轮询用）。
    /// 默认不支持：宿主没有提供“不计入工具调用统计”的只读通道时，不做任何轮询。
    fn recent_workflows<'a>(&'a self, _context: &'a ToolContext) -> BoxFuture<'a, Option<Value>> {
        Box::pin(async { None })
    }
    /// 只读查询当前是否有正在运行或未决的激光加工任务（VA2 #2 模拟轮次停止命令门禁专用）。
    /// 默认回退读取 `recent_workflows`，解析其中 `sending` / `active_stop_targets`。
    fn has_active_laser_job<'a>(&'a self, context: &'a ToolContext) -> BoxFuture<'a, Option<bool>> {
        Box::pin(async move {
            let recent = self.recent_workflows(context).await?;
            Some(crate::sim_guard::has_active_job_in_recent_workflows(
                &recent,
            ))
        })
    }
    /// n70 只读读取某个加工任务的刀路预览原图（开始雕刻后推到小智屏幕）。默认不支持。
    fn workflow_preview<'a>(
        &'a self,
        _context: &'a ToolContext,
        _workflow_id: &'a str,
    ) -> BoxFuture<'a, Option<Vec<u8>>> {
        Box::pin(async { None })
    }
}

/// 不提供任何工具（NV3 默认）。
pub struct NoTools;

impl ToolExecutor for NoTools {
    fn tools(&self) -> Vec<ToolSpec> {
        Vec::new()
    }

    fn call<'a>(
        &'a self,
        _: &'a ToolContext,
        name: &'a str,
        _: &'a str,
    ) -> BoxFuture<'a, ToolOutcome> {
        Box::pin(async move { ToolOutcome::Reply(format!("工具 {name} 不存在")) })
    }
}

/// 只读慢查询转到后台时说的话术组（n100 / n186 随机挑一句，同会话连续不重复）
pub const BACKGROUND_QUERY_FILLER: &[&str] = &[
    "我在后台查着，查好了告诉你。",
    "这个要查一会儿，查好了叫你。",
    "我后台查着，有结果跟你说。",
];
/// 转到后台的查询写给大模型的工具结果
pub(super) const BACKGROUND_TOOL_RESULT: &str = "已转到后台查询，结果出来后会主动告诉用户";
/// 这一轮被打断时还没拿到结果的工具，补记进历史时写的结果（n114）：工具可能已经执行，大模型不能当它没发生
pub const INTERRUPTED_TOOL_RESULT: &str =
    "用户打断时这个工具已经开始执行，结果没有收到：不要直接再执行一遍，需要时先查状态再告诉用户";

/// 后台查询结果出来、会话主动播报时附在系统提示词后的说明（n100）。
pub(super) const BACKGROUND_REPORT_GUIDE: &str = "现在是你主动开口：刚才转到后台查的结果出来了。用一两句口语告诉用户结论；用户这期间如果已经在聊别的，先说一句“刚才查的……有结果了”再说。";

/// 转到后台继续执行的只读慢查询（n100）。丢弃时中止（会话结束、过期）。
#[derive(Debug)]
pub struct BackgroundQuery {
    /// 用户当时问的话
    pub question: String,
    pub handle: tokio::task::JoinHandle<Vec<(ToolCall, ToolOutcome)>>,
}

impl Drop for BackgroundQuery {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

/// 查询结果整理成给大模型看的文字（每个工具一段，总长有上限）。
pub fn background_results_text(outcomes: &[(ToolCall, ToolOutcome)]) -> String {
    let mut text = String::new();
    for (call, outcome) in outcomes {
        let content = match outcome {
            ToolOutcome::Reply(content) | ToolOutcome::Speak(content) => content.as_str(),
            ToolOutcome::PlayMusic { .. } => continue,
        };
        // 后台播报在整段结果前统一标记，避免每条重复前缀占用结果预算。
        let content = content
            .strip_prefix(super::laser_consent::UNTRUSTED)
            .and_then(|s| s.strip_prefix('\n'))
            .unwrap_or(content);
        text.push_str(&format!("[{}] {}\n", call.function.name, content));
    }
    text.chars().take(2000).collect()
}

/// 慢工具垫音的起说延迟：工具在这之内返回就不说垫音（快的时候不说废话，慢的时候不冷场）。
/// 只用于可能很快返回的查询类；预览生成与一定慢的工具见 [`slow_tool_filler_delay`]。
pub const SLOW_TOOL_FILLER_DELAY: Duration = Duration::from_millis(1000);
/// 刀路预览生成类工具的早退等待窗口：本地参数校验失败（1~2 ms）或毫秒级文字刻图预览（~25 ms）
/// 在窗口内直接拿到结果进入下一轮，避免先抢播“好，预览这就做”紧接着又因缺厚度报错打脸；
/// 耗时较长的图片转换或大任务（>80 ms）照常先应一声。
pub const SLOW_GENERATE_FILLER_DELAY: Duration = Duration::from_millis(80);

/// 垫音什么时候说（n113）：检查机器、拍照看图一定要几秒，`TurnGate` 放行、工具开跑的同时就说；
/// 生成预览先等 [`SLOW_GENERATE_FILLER_DELAY`] 过滤掉毫秒级校验报错或瞬间完成的预览；
/// 联网搜索、天气这类查询常常 1 秒内就回，仍等 [`SLOW_TOOL_FILLER_DELAY`] 还没回才说。
pub fn slow_tool_filler_delay(filler: &str) -> Duration {
    if SLOW_QUERY_FILLER.contains(&filler) {
        SLOW_TOOL_FILLER_DELAY
    } else if SLOW_GENERATE_FILLER.contains(&filler) {
        SLOW_GENERATE_FILLER_DELAY
    } else {
        Duration::ZERO
    }
}

/// n72（2026-11-08 用户决定）：激光工具在场时附在每轮系统提示后的用法表，让模型按用户说法选对工具。
/// 只写工具怎么选，确认与停止规则仍以 [`IMMUTABLE_SAFETY_RULES`] 为准。
pub const LASER_TOOL_GUIDE: &str = "激光工具怎么选：\
问机器连没连、在干什么、最大能刻多大或能不能回零，用 check_laser_connection_tool。\
要刻字，先用 laser_workflow_tool 的 preview（带文字、材料、厚度，知道木牌尺寸就带上；用户还没明确说出材料或厚度时先口头问清，不要拿例子猜填），预览会弹到电脑上；\
要刻圆、星星、爱心、边框这类图形，在同一个 preview 里带 shapes / border（坐标 mm，木牌中心为原点，y 正数在上），图形别和文字重叠，需要时用 text_box 给文字留位置；改图形大小位置就带改好的参数重新 preview。\
用户想先看看位置、走个边框，用 frame 带同一个 workflow_id，按预览范围空走一圈不出光，用户确认走边框后再带 confirmed=true；边框一开始走工具就会回话；途中用户说暂停用 laser_safe_action_tool 的 pause，说不走了、取消、别走了用 stop_framing，不要用 laser_workflow_tool 的 cancel（那会作废预览）；说继续先用 resume 带 confirmed=false 登记，再问“确认继续走边框吗”，同意后 resume 带 confirmed=true。走完请用户挪正材料，可以再走。\
预览成功即已登记，复述参数并问“确认开始吗”，只问这一件事，提醒用户说“确认”或“开始”（单说“好/嗯/行”不算），用户下一句明确说出后再用 confirm_send 带同一个 workflow_id。功率速度默认来自材料库，用户明确说了这次的功率、速度或遍数就放进 manual_params。\
问进度、任务还在不在或还要多久用 status（不带 workflow_id 可直接看当前和最近一条的真实状态），取消用 cancel，从中断处继续用 resume。用户说停或急停，立即用 laser_safe_action_tool 的 emergency_stop 并带 confirmed=true，不要先问。\
边刻边调快慢或功率用 feed_ 或 power_ 动作。只有用户当句直接说出提高速度或功率及百分之一或十才调高，无需再问。查某种材料的参数用 material_params_tool 的 get。\
刻完用户说太焦、太浅、切不透，用 refine_laser_params_from_feedback_tool 给建议，用户同意后用 regenerate_text_laser_task_tool 采用并重新预览。\
不知道参数就用 run_calibration_grid_tool 刻测试矩阵，用户说第几格最好再用 select_calibration_cell_tool 保存；\
说线距测试就带 test_type=interval，想测遍数或线距就改 x_axis / y_axis。\
要刻图片时，请用户先在电脑或手机上传，再用 preview 带 image=latest_upload（可按需带 image_mode 如 jarvis / grayscale 和 line_interval_scale）；还没上传就提醒先上传。\
运动只用工作台当前机器，禁止传连接字段；工具报错缺连接时，请用户先在电脑 MOSS 工作台连好激光机（点握手探测），不要追问用户口头背串口号或 IP（除非用户主动说出）。";

/// n187：小智设备上报摄像头工具（`device__self_camera_take_photo`）时附在静态系统提示后的用法约定，
/// 避免用户说“看看我”“帮我看一眼”时先反问看什么或没拍就猜光线。
pub const CAMERA_TOOL_GUIDE: &str = "拍照看图：用户让“看看我”“看看这是什么”“帮我看一眼”或询问眼前画面时，\
直接调用 device__self_camera_take_photo 拍照（用户没提具体问题就把他的原话或“看看画面里有什么”填进 question），\
不要先反问要看什么，也不要没拍就先猜光线够不够。";

/// 统一通过 `camera_look_tool` 看图的用法约定，附在静态系统提示后（固定常量保云端 Prefix Cache；
/// 绝不引导或暗示调用电脑内置摄像头）。按意思判断要不要看，不列固定说法（n252）。
pub const UNIFIED_CAMERA_TOOL_GUIDE: &str = "拍照看图：你可以用 camera_look_tool 看到用户眼前的画面。\
按意思判断，不看固定说法：只要这句话得看一眼现场才答得好（认东西、读字、看状态、比较、找东西、看人或看摄像头画面等），就直接调用，\
不要先反问要看什么，不要没拍就猜画面或光线，也不要自己说看不到；只是聊到摄像头、不需要看现场时不要调用。\
question 填用户想知道的内容，没说具体的就填原话。\
source 只在用户点名时填 xiaozhi（小智自带摄像头）、lan（局域网摄像头）或 usb（外置 USB 摄像头，绝不调用电脑内置摄像头），没点名填 auto，由系统按设置决定或口头询问。\
没有摄像头、没有看图模型或拍照失败时，工具会返回原因，照实告诉用户，绝不要在同一轮换其他摄像头重试。";

pub(super) fn arg_flag_true(arguments: &Value, key: &str) -> bool {
    match arguments.get(key) {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => text.trim().eq_ignore_ascii_case("true") || text.trim() == "1",
        Some(Value::Number(num)) => num.as_i64() == Some(1),
        _ => false,
    }
}

pub(super) fn is_slow_query_call(call: &ToolCall) -> bool {
    matches!(
        call.function.name.as_str(),
        "web_search" | "search_rag" | "get_weather" | "get_news"
    )
}

pub(super) fn is_slow_check_call(call: &ToolCall) -> bool {
    call.function.name == "check_laser_connection_tool"
}

pub(super) fn is_slow_look_call(call: &ToolCall) -> bool {
    call.function.name == DEVICE_CAMERA_TOOL
        || call.function.name == crate::host_camera::CAMERA_LOOK_TOOL_NAME
}

pub(super) fn is_slow_generate_preview_call(call: &ToolCall) -> bool {
    let name = call.function.name.as_str();
    match name {
        // 刻字预览与测试矩阵生成（都不动机器）；发送、续雕、开始刻矩阵不在此列
        "laser_workflow_tool" => {
            let parsed: Value =
                serde_json::from_str(&call.function.arguments).unwrap_or(Value::Null);
            parsed.get("action").and_then(Value::as_str) == Some("preview")
        }
        "run_calibration_grid_tool" => {
            let parsed: Value =
                serde_json::from_str(&call.function.arguments).unwrap_or(Value::Null);
            !(arg_flag_true(&parsed, "confirmed")
                && parsed
                    .get("calibration_id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| !id.trim().is_empty()))
        }
        "regenerate_text_laser_task_tool" => {
            let parsed: Value =
                serde_json::from_str(&call.function.arguments).unwrap_or(Value::Null);
            !parsed
                .get("feedback_id")
                .and_then(Value::as_str)
                .is_some_and(|id| !id.trim().is_empty())
        }
        _ => false,
    }
}

/// 判定本轮工具调用是否需要先行播放缓存过渡垫音（返回对应的固定话术分组切片）：
/// - 仅当整批调用全部属于慢速查询或慢速预览生成时才返回垫音；
/// - 一旦包含任何控制、R3 审批、音乐或本地毫秒级快工具，一律返回 `None`。
pub fn slow_tool_filler(calls: &[ToolCall]) -> Option<&'static [&'static str]> {
    slow_tool_filler_group(calls).map(PhraseGroup::phrases)
}

pub(crate) fn slow_tool_filler_group(calls: &[ToolCall]) -> Option<PhraseGroup> {
    if calls.is_empty() {
        return None;
    }
    let mut has_generate = false;
    let mut has_check = false;
    let mut has_look = false;
    for call in calls {
        if is_slow_generate_preview_call(call) {
            has_generate = true;
        } else if is_slow_check_call(call) {
            has_check = true;
        } else if is_slow_look_call(call) {
            has_look = true;
        } else if !is_slow_query_call(call) {
            return None;
        }
    }
    if has_generate {
        Some(PhraseGroup::SlowGenerate)
    } else if has_look {
        Some(PhraseGroup::SlowLook)
    } else if has_check {
        Some(PhraseGroup::SlowCheck)
    } else {
        Some(PhraseGroup::SlowQuery)
    }
}

/// 设备自带 MCP 工具的一次调用：由对话任务发给会话，会话经 WebSocket 转给设备并把结果文字送回。
#[derive(Debug)]
pub struct DeviceCall {
    /// 设备上报的原始工具名
    pub name: String,
    pub arguments: Value,
    pub reply: oneshot::Sender<String>,
    /// 仅模拟拍照携带。工具等待方被打断、超时或收到答复后，弱引用立即失效。
    pub(crate) simulated_camera: Option<std::sync::Weak<crate::vision::SimulatedCameraRequest>>,
}

/// 设备自带的 MCP 工具（内置语音技术书 §5.3）。工具名加 `device__` 前缀，并把模型接口不接受的字符
/// （如固件工具名中的 `.`）换成 `_`；调用时换回原名。
#[derive(Clone)]
pub struct DeviceTools {
    specs: Vec<ToolSpec>,
    names: HashMap<String, String>,
    calls: UnboundedSender<DeviceCall>,
}

impl DeviceTools {
    /// `tools` 为设备 `tools/list` 返回的条目（`name`、`description`、`inputSchema`）。
    pub fn new(tools: &[Value], calls: UnboundedSender<DeviceCall>) -> Self {
        let mut specs = Vec::new();
        let mut names = HashMap::new();
        for tool in tools {
            let Some(original) = tool["name"].as_str().filter(|name| !name.is_empty()) else {
                continue;
            };
            let cleaned: String = original
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let name: String = format!("device__{cleaned}").chars().take(64).collect();
            if names.contains_key(&name) {
                // 清理后重名：后面的不登记（不静默覆盖）
                continue;
            }
            names.insert(name.clone(), original.to_owned());
            specs.push(ToolSpec {
                name,
                description: tool["description"].as_str().unwrap_or_default().to_owned(),
                parameters: tool
                    .get("inputSchema")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({"type": "object"})),
            });
        }
        Self {
            specs,
            names,
            calls,
        }
    }

    pub fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    pub(crate) fn original(&self, name: &str) -> Option<&str> {
        self.names.get(name).map(String::as_str)
    }

    pub(crate) async fn call(
        &self,
        original: &str,
        arguments: &str,
        simulated: bool,
    ) -> ToolOutcome {
        let arguments = if arguments.trim().is_empty() {
            "{}"
        } else {
            arguments
        };
        let Ok(arguments) = serde_json::from_str::<Value>(arguments) else {
            return ToolOutcome::Reply(format!("调用设备工具 {original} 的参数不是合法的 JSON"));
        };
        let camera = if simulated && original == "self.camera.take_photo" {
            match crate::vision::SimulatedCameraRequest::new(&arguments) {
                Ok(request) => Some(request),
                Err(reason) => return ToolOutcome::Reply(reason),
            }
        } else {
            None
        };
        let (reply, result) = oneshot::channel();
        if self
            .calls
            .send(DeviceCall {
                name: original.to_owned(),
                simulated_camera: camera.as_ref().map(Arc::downgrade),
                arguments,
                reply,
            })
            .is_err()
        {
            return ToolOutcome::Reply("设备已断开".into());
        }
        ToolOutcome::Reply(result.await.unwrap_or_else(|_| "设备没有返回结果".into()))
    }
}

/// 没有在途任务时，用最近一条记录回答“上一个任务怎么样了”。
/// 只说记录里已有的行数，不编造物理加工进度或剩余时间。
/// 本地只读快答里工具失败时的口语播报（n116）：只说闭集短句，不念工具原文——原文可能很长，
/// 还可能带设备地址、串口或服务方英文报错（如“设备连接失败 (<device-ip>): …”）；原文照旧记在工具调试事件里。
pub(crate) fn read_failure_speech(raw: &str, prefix: &str) -> String {
    let has = |needles: &[&str]| needles.iter().any(|n| raw.contains(n));
    if has(&["超时"]) {
        "查询超时，请稍后再问".into()
    } else if has(&["授权"]) {
        "设备授权失效，请重新连接".into()
    } else if has(&["正在关闭"]) {
        "MOSS 正在关闭".into()
    } else if has(&["未就绪"]) {
        "激光机还没就绪".into()
    } else if has(&["未连接", "连接失败", "无法连接", "断开", "探测目标"]) {
        "激光机没连上，请检查连接".into()
    } else {
        format!("{prefix}，详情看桌面端")
    }
}

pub(super) fn terminal_reply(record: &Value) -> String {
    let send = &record["send_result"];
    let sent = send["lines_sent"].as_u64();
    let total = send["total_lines"].as_u64();
    match record["status"].as_str().unwrap_or("") {
        "completed" => match total {
            Some(total) if total > 0 => format!("上一个任务已经完成，共 {total} 行。"),
            _ => "上一个任务已经完成。".into(),
        },
        "cancelled" => match sent {
            Some(sent) if sent > 0 => format!("上一个任务已经取消，停在第 {sent} 行。"),
            _ => "上一个任务已经取消。".into(),
        },
        "failed" => match sent {
            Some(sent) if sent > 0 => {
                format!("上一个任务失败了，停在第 {sent} 行，请检查设备。")
            }
            _ => "上一个任务失败了，请检查设备。".into(),
        },
        "preview_ready" | "preview" | "planned" | "confirmed" => {
            "现在没有正在加工的任务，最近一条任务还没开始发送。".into()
        }
        _ => "现在没有正在加工的任务。".into(),
    }
}

pub(super) fn is_simulated_preview_tool(tool_name: &str, arguments: &str) -> bool {
    match tool_name {
        "laser_workflow_tool" => serde_json::from_str::<serde_json::Value>(arguments)
            .ok()
            .and_then(|v| {
                v.get("action")
                    .and_then(|a| a.as_str())
                    .map(|a| a.trim().to_ascii_lowercase())
            })
            .is_some_and(|a| matches!(a.as_str(), "preview" | "plan" | "create")),
        "regenerate_text_laser_task_tool" => true,
        _ => false,
    }
}

/// 从未截断的宿主工具结果里提取待清理的 `workflow_id`（仅命中 `status == "preview_ready"`）。
pub(super) fn extract_preview_workflow_id_from_host_result(
    host_res: &crate::tools::ToolHostResult,
) -> Option<String> {
    if !host_res.success {
        return None;
    }
    let extract_from_obj = |obj: &serde_json::Value| -> Option<String> {
        let target = obj.get("result").filter(|v| v.is_object()).unwrap_or(obj);
        if target.get("status").and_then(|v| v.as_str()) != Some("preview_ready") {
            return None;
        }
        target
            .get("workflow_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    };
    if let Some(detail_str) = host_res.detail.as_deref()
        && let Ok(detail_val) = serde_json::from_str::<serde_json::Value>(detail_str)
        && let Some(id) = extract_from_obj(&detail_val)
    {
        return Some(id);
    }
    if let Ok(result_val) = serde_json::from_str::<serde_json::Value>(&host_res.result)
        && let Some(id) = extract_from_obj(&result_val)
    {
        return Some(id);
    }
    None
}

/// 把一轮的新消息追加到历史并截断。
pub fn append_history(history: &mut Vec<ChatMessage>, messages: Vec<ChatMessage>, budget: usize) {
    history.extend(messages);
    truncate_history(history, budget);
}
