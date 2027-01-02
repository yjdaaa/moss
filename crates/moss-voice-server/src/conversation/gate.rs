use super::*;

/// 抢跑闸门：会话在确认用户这句话说完之前先让对话任务开跑，用它控制哪些事必须等确认。
#[derive(Clone)]
pub struct TurnGate {
    /// 变为 `true` 即放行；发送端被丢弃表示这一轮已作废，任务原地等待被中止。
    /// 放行后会话仍可把它置回 `false`（插话时暂停回答）：任务在下一批工具调用前会停下来等
    pub release: tokio::sync::watch::Receiver<bool>,
    /// 这一轮“开始执行工具”与“被会话作废重来”只能发生其一（见 [`ToolLatch`]）
    pub tool_latch: Arc<ToolLatch>,
    /// 这一轮是在静音判停时抢跑开始的
    pub speculative: bool,
    /// 为真时连大模型请求也等放行（对正在播的回答的插话：先只做识别）；
    /// 为假时只有大模型发起的工具调用等放行
    pub hold_llm: bool,
    /// `hold_llm` 放行时会话给的最新历史（被打断的回答此时才进历史）
    pub fresh_history: Arc<Mutex<Option<Vec<ChatMessage>>>>,
    /// 自动 / 实时拾音（不是按键说话）：给大模型“这句不是对我说的”的选项（[`STAY_SILENT_TOOL`]，n100）
    pub allow_silent: bool,
    /// 会话能接收后台查询结果并主动播报（[`TurnEvent::Background`]，n100）
    pub allow_background: bool,
    /// 命令词检测模型在这句话里听到的停止 / 退出命令词（协议 7，n101）：通用识别把它听成了
    /// 别的短话（如“问一下”“跪下”）时，按命令词纠正。判停流是异步的、这一轮还可能抢跑开始，
    /// 命令词结果常比“这段话结束”晚一点到，会话收到后补写进来；任务在识别完成后才读
    pub command_hint: Arc<Mutex<Option<moss_voice_providers::local::CommandKeyword>>>,
    /// 这句话的尾音什么时候送完（之后命令词结果不会再来）；没有尾音窗口时为空（n115）
    pub command_hint_until: Option<std::time::Instant>,
    /// 这台设备最近几句被回应的话的峰值中位数（不足 3 句为空）：极低电平远场档据此按比例下调（n211）
    pub far_field_reference_peak: Option<f32>,
}

/// 一轮对话的工具执行闩：任务开始执行工具与会话把这一轮作废重来（思考中用户接着说）互斥，
/// 由原子比较交换决出先后——否则会话可能在任务已经发起工具调用的瞬间把它中止，再让合并后的新一轮
/// 把同一个工具执行第二遍。状态只会从“未定”走向“已开始执行工具”或“已作废”，不会回退。
#[derive(Debug, Default)]
pub struct ToolLatch {
    state: std::sync::atomic::AtomicU8,
    pub(crate) consent: Mutex<laser_consent::Consent>,
}

pub(super) const LATCH_OPEN: u8 = 0;
pub(super) const LATCH_TOOLS_STARTED: u8 = 1;
pub(super) const LATCH_ABANDONED: u8 = 2;

impl ToolLatch {
    /// 任务调用工具前：成功（或之前已开始过）返回 `true`；这一轮已被作废返回 `false`。
    pub fn enter_tools(&self) -> bool {
        use std::sync::atomic::Ordering;
        match self.state.compare_exchange(
            LATCH_OPEN,
            LATCH_TOOLS_STARTED,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => true,
            Err(state) => state == LATCH_TOOLS_STARTED,
        }
    }

    /// 会话要把这一轮作废重来：工具还没开始执行才成功。
    pub fn try_abandon(&self) -> bool {
        use std::sync::atomic::Ordering;
        self.state
            .compare_exchange(
                LATCH_OPEN,
                LATCH_ABANDONED,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    pub fn tools_started(&self) -> bool {
        self.state.load(std::sync::atomic::Ordering::Acquire) == LATCH_TOOLS_STARTED
    }

    pub fn is_abandoned(&self) -> bool {
        self.state.load(std::sync::atomic::Ordering::Acquire) == LATCH_ABANDONED
    }
}

/// 已放行语音轮次的实时有效性句柄，由家居（`HomeTurn`）与本机 Agent 工具共用：
/// 快照本批放行时刻的 `release`、`tool_latch` 与测试时间窗；一旦本轮被打断、撤回、重新暂停
/// （`release` 变化或发送端丢弃）或进入测试时间窗，立刻失效。
#[derive(Clone)]
pub struct ReleasedTurn {
    release: tokio::sync::watch::Receiver<bool>,
    pub(super) latch: Arc<ToolLatch>,
    pub(super) parallel: Arc<[ToolCall]>,
    bench: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

impl ReleasedTurn {
    pub(crate) fn snapshot(
        gate: Option<&TurnGate>,
        simulated: bool,
        bench: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    ) -> Option<Self> {
        let gate = gate?;
        if simulated {
            return None;
        }
        // Snapshot this release. A pause followed by resume invalidates old workers too.
        let mut release = gate.release.clone();
        if !*release.borrow_and_update() || !gate.tool_latch.tools_started() {
            return None;
        }
        Some(Self {
            release,
            latch: gate.tool_latch.clone(),
            bench,
            parallel: Arc::default(),
        })
    }

    #[cfg(test)]
    pub(crate) fn for_test(
        release: tokio::sync::watch::Receiver<bool>,
        latch: Arc<ToolLatch>,
        bench: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    ) -> Self {
        Self {
            release,
            latch,
            bench,
            parallel: Arc::default(),
        }
    }

    pub fn live(&self) -> bool {
        self.latch.tools_started()
            && matches!(self.release.has_changed(), Ok(false))
            && !self.bench.as_ref().is_some_and(|check| check())
    }
}

/// 绑定单次异步工具调用生命周期的实时校验句柄：异步调用方被中止/放弃丢弃 `running` 后，
/// `spawn_blocking` 后台线程立即感知并取消启动。
#[derive(Clone)]
pub struct ActiveCall {
    turn: ReleasedTurn,
    running: Weak<()>,
}

impl ActiveCall {
    pub fn new(turn: ReleasedTurn, running: &Arc<()>) -> Self {
        Self {
            turn,
            running: Arc::downgrade(running),
        }
    }

    pub fn live(&self) -> bool {
        self.turn.live() && self.running.upgrade().is_some()
    }
}

tokio::task_local! {
    pub(crate) static RELEASED_TURN: ReleasedTurn;
}

pub(crate) fn is_agent_tool(name: &str) -> bool {
    matches!(name, "agent_codex" | "agent_claude_code")
}

impl Turn {
    pub(super) async fn wait_release(&self) {
        if let Some(mut release) = self.gate.as_ref().map(|gate| gate.release.clone())
            && release.wait_for(|released| *released).await.is_err()
        {
            // 会话已放弃这一轮（用户接着说了）：绝不能往下执行工具，等任务被中止
            std::future::pending::<()>().await;
        }
    }

    pub(super) async fn wait_release_for_web_search(&self) {
        self.wait_release().await;
        if self
            .gate
            .as_ref()
            .is_some_and(|gate| gate.tool_latch.is_abandoned())
        {
            std::future::pending::<()>().await;
        }
    }

    pub(super) async fn run_tools(&self, calls: &[ToolCall]) -> Vec<(ToolCall, ToolOutcome)> {
        self.tools_future(calls.to_vec()).await
    }

    /// 立即开始执行这批工具，返回一个不借用本轮的等待结果的 future（可以交给后台任务继续等）。
    pub(super) fn tools_future(
        &self,
        calls: Vec<ToolCall>,
    ) -> impl std::future::Future<Output = Vec<(ToolCall, ToolOutcome)>> + Send + 'static {
        let mut set = tokio::task::JoinSet::new();
        let trace_on = self.trace_on();
        let mut released_batch = ReleasedTurn::snapshot(
            self.gate.as_ref(),
            self.simulated,
            self.live_bench_window.clone(),
        );
        if calls.iter().any(laser_consent::external) {
            self.laser_consent(|state| state.external());
        }
        if calls.len() > 1
            && let Some(turn) = &mut released_batch
        {
            turn.parallel = Arc::from(calls.as_slice());
        }
        let home_batch = crate::home_tools::HomeTurn::batch(&calls, released_batch.as_ref());
        for (index, call) in calls.iter().cloned().enumerate() {
            let description = if trace_on {
                self.tool_descriptions
                    .lock()
                    .ok()
                    .and_then(|map| map.get(&call.function.name).cloned())
            } else {
                None
            };
            let home_turn = home_batch.clone();
            let agent_turn = released_batch.clone();
            let tools = self.conversation.tools.clone();
            let device = self.device.clone();
            let context = self.context.clone();
            let timeout = self.conversation.settings.tool_timeout;
            let events = self.events.clone();
            let turn_trace = self.turn_trace.clone();
            let simulated = self.simulated;
            let live_bench_window = self.live_bench_window.clone();
            let host_look = self.host_look.clone();
            let camera_latch = self.camera_latch.clone();
            let camera_sticky = self.camera_sticky.clone();
            let permission = self.permission.clone();
            let simulated_camera_allowance = self.simulated_camera_allowance.clone();
            set.spawn(async move {
                let began = Instant::now();
                let device_target = device
                    .as_ref()
                    .filter(|_| call.function.name != "play_music")
                    .and_then(|device| {
                        device
                            .original(&call.function.name)
                            .map(|name| (device, name))
                    });
                let effective_simulated =
                    simulated || live_bench_window.as_ref().is_some_and(|check| check());
                let is_camera_look =
                    call.function.name == crate::host_camera::CAMERA_LOOK_TOOL_NAME;
                let is_camera_tool = crate::sim_guard::is_camera_or_vision_tool(
                    &call.function.name,
                    device_target.map(|(_, original)| original),
                );
                // 桌面端统一走 camera_look_tool；模型凭历史叫旧的设备拍照工具时也转到这里
                let redirect_legacy_camera =
                    call.function.name == DEVICE_CAMERA_TOOL && host_look.is_some();
                let look_disabled = if is_camera_look || redirect_legacy_camera {
                    match host_look.clone() {
                        Some(hl) => {
                            tokio::task::spawn_blocking(move || hl.policy().tool_disabled)
                                .await
                                .unwrap_or(true)
                        }
                        None => !effective_simulated,
                    }
                } else {
                    false
                };
                let mut blocked_reason = if effective_simulated {
                    if is_camera_tool {
                        // 先确认有受控拍照路径与已注入的看图开关回调。
                        let routed = ((is_camera_look || redirect_legacy_camera) && host_look.is_some())
                            || device_target.is_some_and(|(_, name)| name == "self.camera.take_photo");
                        (!look_disabled && (!routed || simulated_camera_allowance.is_none()))
                            .then(|| crate::sim_guard::SIMULATED_CAMERA_DENIED_REASON.to_owned())
                    } else {
                        let trusted_ro = tools.trusted_read_only(&call.function.name);
                        crate::sim_guard::check_simulated_tool(
                            &call.function.name,
                            device_target.map(|(_, original)| original),
                            &call.function.arguments,
                            trusted_ro,
                        )
                        .err()
                    }
                } else {
                    None
                };
                let mut simulated_preview_cancel_id: Option<String> = None;
                let outcome = if let Some(ref reason) = blocked_reason {
                    ToolOutcome::Reply(crate::sim_guard::blocked_tool_reply(
                        &call.function.name,
                        reason,
                    ))
                } else if look_disabled {
                    // 工具已关、模型凭历史还在叫：直接拒绝，不进入选源或采集
                    ToolOutcome::Reply(
                        "看摄像头的工具已关闭，需要时请在电脑 MOSS 语音中心的“MOSS 内置工具”里重新勾选。"
                            .to_owned(),
                    )
                } else if (is_camera_look || redirect_legacy_camera)
                    && let Some(ref hl) = host_look
                {
                    // n235 独立摄像头时间预算：采集（USB 5s / LAN 6s）+ 视觉 26s + 余量 1s = 33s（不改其他工具通用 30s 超时）
                    let camera_timeout = crate::host_camera::CAMERA_TOOL_TIMEOUT.max(timeout);
                    let forced_source = redirect_legacy_camera.then_some(CameraSource::Xiaozhi);
                    // 仅真实对话中用户经 camera_look_tool 显式点名才允许写 sticky；历史残留旧工具转发与模拟轮次绝不写 sticky
                    let allow_record_sticky = !redirect_legacy_camera && !effective_simulated;
                    tokio::time::timeout(
                        camera_timeout,
                        hl.execute_camera_look_with_trace(
                            &context,
                            &call.function.arguments,
                            forced_source,
                            allow_record_sticky,
                            device.as_ref(),
                            &camera_latch,
                            &camera_sticky,
                            permission.clone(),
                            turn_trace.clone(),
                            effective_simulated,
                            simulated_camera_allowance.as_ref(),
                        ),
                    )
                    .await
                    .unwrap_or_else(|_| ToolOutcome::Speak("拍照看图超时，请稍后再试。".to_owned()))
                } else if effective_simulated
                    && device_target.is_none()
                    && is_simulated_preview_tool(&call.function.name, &call.function.arguments)
                {
                    // 模拟预览走 call_raw 获取未截断的完整 detail，避免 HostTools 1500 字符截断导致提取不到 workflow_id
                    let raw = tokio::time::timeout(
                        timeout,
                        tools.call_raw(&context, &call.function.name, &call.function.arguments),
                    )
                    .await;
                    match raw {
                        Ok(host_res) => {
                            simulated_preview_cancel_id =
                                extract_preview_workflow_id_from_host_result(&host_res);
                            match crate::tools::approval_speech(&host_res) {
                                Some(speech) => ToolOutcome::Speak(speech),
                                None => ToolOutcome::Reply(crate::tools::outcome_for_model(
                                    &call.function.name,
                                    &host_res,
                                )),
                            }
                        }
                        Err(_) => {
                            ToolOutcome::Reply(format!("工具 {} 执行超时", call.function.name))
                        }
                    }
                } else {
                    let call_timeout = if is_camera_look {
                        crate::host_camera::CAMERA_TOOL_TIMEOUT.max(timeout)
                    } else {
                        timeout
                    };
                    let work = async {
                        match device_target {
                            Some((device, original)) => {
                                device.call(original, &call.function.arguments, effective_simulated).await
                            }
                            None if crate::home_tools::is_control(&call.function.name) => {
                                if let Some(turn) = home_turn {
                                    crate::home_tools::HOME_TURN.scope(turn, tools.call(&context,
                                        &call.function.name, &call.function.arguments)).await
                                } else {
                                    crate::home_tools::rejected_batch(&call.function.name, &call.function.arguments)
                                }
                            }
                            None if is_agent_tool(&call.function.name) && agent_turn.is_none() => {
                                ToolOutcome::Reply("本轮语音未放行或已取消，未启动 Agent 任务".into())
                            }
                            None => {
                                let work = tools.call(&context, &call.function.name, &call.function.arguments);
                                if let Some(turn) = agent_turn {
                                    RELEASED_TURN.scope(turn, work).await
                                } else {
                                    work.await
                                }
                            }
                        }
                    };
                    tokio::time::timeout(call_timeout, work)
                        .await
                        .unwrap_or_else(|_| {
                            if crate::home_tools::is_control(&call.function.name) {
                                ToolOutcome::Speak("家居操作超时，请检查设备，不会自动重发。".into())
                            } else if is_camera_look {
                                ToolOutcome::Speak("拍照看图超时，请稍后再试。".to_owned())
                            } else {
                                ToolOutcome::Reply(format!("工具 {} 执行超时", call.function.name))
                            }
                        })
                };
                let outcome = if effective_simulated && is_camera_tool
                    && matches!(&outcome, ToolOutcome::Reply(msg) if msg == crate::sim_guard::SIMULATED_CAMERA_DENIED_REASON)
                {
                    let reason = crate::sim_guard::SIMULATED_CAMERA_DENIED_REASON;
                    blocked_reason = Some(reason.to_owned());
                    ToolOutcome::Reply(crate::sim_guard::blocked_tool_reply(&call.function.name, reason))
                } else {
                    outcome
                };
                let elapsed_ms = began.elapsed().as_millis() as u64;
                if let Some(wf_id) = simulated_preview_cancel_id {
                    // 模拟联调/测试时间窗生成的预览仅供校验对话与参数解析，在记录完原工具耗时后自动静默取消，
                    // 避免残留在桌面 AI 预览弹窗中且不污染预览工具自身耗时。
                    let cancel_args = serde_json::json!({
                        "action": "cancel",
                        "workflow_id": wf_id,
                    })
                    .to_string();
                    let _ = tokio::time::timeout(
                        Duration::from_secs(3),
                        tools.call(&context, "laser_workflow_tool", &cancel_args),
                    )
                    .await;
                }
                let _ = events.send(TurnEvent::ToolTiming {
                    name: call.function.name.clone(),
                    ms: elapsed_ms,
                });
                let out_preview = match &outcome {
                    ToolOutcome::Reply(s) | ToolOutcome::Speak(s) => s.chars().take(1200).collect(),
                    ToolOutcome::PlayMusic { title, .. } => format!("播放本地音乐：{title}"),
                };
                let _ = events.send(TurnEvent::ToolDebug {
                    name: call.function.name.clone(),
                    arguments: call.function.arguments.chars().take(1200).collect(),
                    result: out_preview,
                    ms: elapsed_ms,
                    blocked: blocked_reason.is_some(),
                    block_reason: blocked_reason.clone(),
                });
                if trace_on {
                    let (result_kind, result) = match &outcome {
                        ToolOutcome::Reply(s) => ("reply", s.clone()),
                        ToolOutcome::Speak(s) => ("speak", s.clone()),
                        ToolOutcome::PlayMusic { title, .. } => ("play_music", title.clone()),
                    };
                    let data = serde_json::json!({
                        "name": call.function.name,
                        "description": description,
                        "call_id": call.id,
                        "arguments": call.function.arguments,
                        "result_kind": result_kind,
                        "result": result,
                        "elapsed_ms": elapsed_ms,
                        "blocked": blocked_reason.is_some(),
                        "block_reason": blocked_reason,
                    });
                    if let Some(ref tt) = turn_trace {
                        let _ = tt.emit(&context, "tool_call", data);
                    } else {
                        let _ = events.send(TurnEvent::Trace {
                            kind: "tool_call",
                            data,
                        });
                    }
                }
                let outcome = match outcome {
                    ToolOutcome::Reply(s) if blocked_reason.is_none() && laser_consent::external(&call) =>
                        ToolOutcome::Reply(format!("{}\n{s}",laser_consent::UNTRUSTED)),
                    other => other,
                };
                (index, call.id, outcome)
            });
        }
        async move {
            let mut outcomes: Vec<Option<ToolOutcome>> = vec![None; calls.len()];
            while let Some(joined) = set.join_next().await {
                if let Ok((index, _, outcome)) = joined {
                    outcomes[index] = Some(outcome);
                }
            }
            // 工具任务 panic 时没有结果：补“执行失败”，保证每个调用都有对应结果（否则模型接口会拒绝下一轮请求）
            calls
                .into_iter()
                .zip(outcomes)
                .map(|(call, outcome)| {
                    let outcome = outcome.unwrap_or_else(|| {
                        ToolOutcome::Reply(format!("工具 {} 执行失败", call.function.name))
                    });
                    (call, outcome)
                })
                .collect()
        }
    }
}
