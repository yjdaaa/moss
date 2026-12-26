use super::*;

/// 启动一轮对话。返回的任务句柄由会话持有，打断时中止。
pub fn spawn_turn(
    conversation: Arc<Conversation>,
    context: ToolContext,
    input: TurnInput,
    history: Vec<ChatMessage>,
    device: Option<DeviceTools>,
) -> (
    tokio::task::JoinHandle<()>,
    tokio::sync::mpsc::UnboundedReceiver<TurnEvent>,
) {
    spawn_turn_with_person_hint(conversation, context, input, history, device, None)
}

pub fn spawn_turn_with_person_hint(
    conversation: Arc<Conversation>,
    context: ToolContext,
    input: TurnInput,
    history: Vec<ChatMessage>,
    device: Option<DeviceTools>,
    session_person_hint: Option<crate::person_context::PersonScope>,
) -> (
    tokio::task::JoinHandle<()>,
    tokio::sync::mpsc::UnboundedReceiver<TurnEvent>,
) {
    spawn_turn_gated(
        conversation,
        context,
        input,
        history,
        device,
        session_person_hint,
        None,
    )
}

/// 同 [`spawn_turn_with_person_hint`]，另带抢跑闸门。
pub fn spawn_turn_gated(
    conversation: Arc<Conversation>,
    context: ToolContext,
    input: TurnInput,
    history: Vec<ChatMessage>,
    device: Option<DeviceTools>,
    session_person_hint: Option<crate::person_context::PersonScope>,
    gate: Option<TurnGate>,
) -> (
    tokio::task::JoinHandle<()>,
    tokio::sync::mpsc::UnboundedReceiver<TurnEvent>,
) {
    let simulated = matches!(
        input,
        TurnInput::Text {
            simulated: true,
            ..
        }
    );
    let tts = conversation.snapshot_tts();
    let pipeline = conversation.snapshot_pipeline();
    spawn_turn_traced(
        conversation,
        tts,
        pipeline,
        context,
        input,
        history,
        device,
        session_person_hint,
        gate,
        None,
        simulated,
        None,
        Arc::new(TtsPrefetchGate::default()),
        None,
        None,
        None,
        None,
    )
}

/// 同 [`spawn_turn_gated`]，额外允许指定 `vision` 工厂与可选管线快照（供宿主与真实端到端 A11 集成测试复用）。
pub fn spawn_turn_with_vision(
    conversation: Arc<Conversation>,
    pipeline_override: Option<Arc<PipelineBundle>>,
    context: ToolContext,
    input: TurnInput,
    history: Vec<ChatMessage>,
    vision: Option<Arc<dyn crate::vision::VisionFactory>>,
) -> (
    tokio::task::JoinHandle<()>,
    tokio::sync::mpsc::UnboundedReceiver<TurnEvent>,
) {
    let simulated = matches!(
        input,
        TurnInput::Text {
            simulated: true,
            ..
        }
    );
    let tts = conversation.snapshot_tts();
    let pipeline = pipeline_override.unwrap_or_else(|| conversation.snapshot_pipeline());
    spawn_turn_traced(
        conversation,
        tts,
        pipeline,
        context,
        input,
        history,
        None,
        None,
        None,
        None,
        simulated,
        None,
        Arc::new(TtsPrefetchGate::default()),
        None,
        None,
        None,
        vision,
    )
}

/// 同 [`spawn_turn_gated`]，额外注入统一多源看图执行器 [`crate::vision::HostLook`] 与会话级 `sticky`（供集成测试与宿主调用）。
#[allow(clippy::too_many_arguments)]
pub fn spawn_turn_with_camera(
    conversation: Arc<Conversation>,
    context: ToolContext,
    input: TurnInput,
    history: Vec<ChatMessage>,
    device: Option<DeviceTools>,
    vision: Option<Arc<dyn crate::vision::VisionFactory>>,
    host_look: Option<Arc<crate::vision::HostLook>>,
    camera_sticky: Option<Arc<SessionCameraSticky>>,
    permission: Option<Arc<std::sync::atomic::AtomicBool>>,
) -> (
    tokio::task::JoinHandle<()>,
    tokio::sync::mpsc::UnboundedReceiver<TurnEvent>,
) {
    let simulated = matches!(
        input,
        TurnInput::Text {
            simulated: true,
            ..
        }
    );
    let tts = conversation.snapshot_tts();
    let pipeline = conversation.snapshot_pipeline();
    spawn_turn_traced_with_camera(
        conversation,
        tts,
        pipeline,
        context,
        input,
        history,
        device,
        None,
        None,
        None,
        simulated,
        None,
        Arc::new(TtsPrefetchGate::default()),
        None,
        None,
        None,
        vision,
        host_look,
        camera_sticky,
        permission,
        None,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_turn_traced(
    conversation: Arc<Conversation>,
    tts: Arc<TtsBundle>,
    pipeline: Arc<PipelineBundle>,
    context: ToolContext,
    input: TurnInput,
    history: Vec<ChatMessage>,
    device: Option<DeviceTools>,
    session_person_hint: Option<crate::person_context::PersonScope>,
    gate: Option<TurnGate>,
    turn_trace: Option<TurnTrace>,
    simulated: bool,
    live_bench_window: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    tts_prefetch_disabled: Arc<TtsPrefetchGate>,
    repeatable_reply: Option<crate::session::RepeatableSlot>,
    recent_silenced: Option<String>,
    phrase_picker: Option<Arc<PhrasePicker>>,
    vision: Option<Arc<dyn crate::vision::VisionFactory>>,
) -> (
    tokio::task::JoinHandle<()>,
    tokio::sync::mpsc::UnboundedReceiver<TurnEvent>,
) {
    spawn_turn_traced_with_camera(
        conversation,
        tts,
        pipeline,
        context,
        input,
        history,
        device,
        session_person_hint,
        gate,
        turn_trace,
        simulated,
        live_bench_window,
        tts_prefetch_disabled,
        repeatable_reply,
        recent_silenced,
        phrase_picker,
        vision,
        None,
        None,
        None,
        None,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_turn_traced_with_camera(
    conversation: Arc<Conversation>,
    tts: Arc<TtsBundle>,
    pipeline: Arc<PipelineBundle>,
    context: ToolContext,
    input: TurnInput,
    history: Vec<ChatMessage>,
    device: Option<DeviceTools>,
    session_person_hint: Option<crate::person_context::PersonScope>,
    gate: Option<TurnGate>,
    turn_trace: Option<TurnTrace>,
    simulated: bool,
    live_bench_window: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    tts_prefetch_disabled: Arc<TtsPrefetchGate>,
    repeatable_reply: Option<crate::session::RepeatableSlot>,
    recent_silenced: Option<String>,
    phrase_picker: Option<Arc<PhrasePicker>>,
    vision: Option<Arc<dyn crate::vision::VisionFactory>>,
    host_look: Option<Arc<crate::vision::HostLook>>,
    camera_sticky: Option<Arc<SessionCameraSticky>>,
    permission: Option<Arc<std::sync::atomic::AtomicBool>>,
    manual_jev: Option<crate::jev::ManualJev>,
    simulated_camera_consent: Option<crate::SimulatedCameraConsentConsumer>,
    simulated_camera_explain_tickets: Option<Arc<crate::vision::SimulatedCameraExplainTickets>>,
) -> (
    tokio::task::JoinHandle<()>,
    tokio::sync::mpsc::UnboundedReceiver<TurnEvent>,
) {
    let (events, receiver) = unbounded_channel();
    let simulated = simulated
        || matches!(
            input,
            TurnInput::Text {
                simulated: true,
                ..
            }
        );
    let device_silent = matches!(
        input,
        TurnInput::Text {
            device_silent: true,
            ..
        }
    );
    let phrase_picker =
        phrase_picker.unwrap_or_else(|| conversation.standalone_phrase_picker(&context.session_id));
    let turn = Turn {
        conversation,
        tts,
        pipeline,
        context,
        events,
        device,
        session_person_hint,
        gate,
        turn_trace,
        started: Instant::now(),
        measured: Mutex::default(),
        llm_rounds: Default::default(),
        tts_sentences: Default::default(),
        tool_descriptions: Mutex::default(),
        simulated,
        device_silent,
        live_bench_window,
        llm_fallen_back: std::sync::atomic::AtomicBool::new(false),
        failover_ledger: TurnFailoverLedger::default(),
        speech_gate: Arc::new(Mutex::new(SpeechGateState::default())),
        tts_fallen_back: std::sync::atomic::AtomicBool::new(false),
        tts_prefetch_disabled,
        repeatable_reply,
        recent_silenced,
        phrase_picker,
        vision,
        host_look,
        camera_latch: Arc::new(CameraTurnLatch::new()),
        camera_sticky: camera_sticky.unwrap_or_else(|| Arc::new(SessionCameraSticky::new())),
        permission,
        simulated_camera_consent,
        simulated_camera_explain_tickets,
    };
    let handle = tokio::spawn(async move {
        match input {
            TurnInput::FastStop { text, .. } => {
                let mut no_identity = None;
                let mut no_prefix = Vec::new();
                let cleaned = crate::fast::strip_asr_control_tags(&text);
                let corrected =
                    apply_asr_corrections(&cleaned, &turn.conversation.settings.asr_corrections);
                turn.send(TurnEvent::RawHeard {
                    raw: text,
                    homophone: corrected.clone(),
                    corrected: corrected.clone(),
                    keyword: None,
                });
                turn.send(TurnEvent::Heard(corrected.clone()));
                turn.fast_answer(&corrected, &mut no_identity, &mut no_prefix)
                    .await;
            }
            TurnInput::Utterance {
                pcm,
                sample_rate,
                stream,
            } => {
                turn.answer(pcm, sample_rate, stream, history, manual_jev)
                    .await
            }
            TurnInput::Text { text, .. } => {
                turn.answer_from_text(text, history, None, None, None).await
            }
            TurnInput::Report { question, results } => {
                turn.report(question, results, history).await
            }
            TurnInput::Say { text, close } => {
                turn.speak_fixed(&text).await;
                turn.send(TurnEvent::Done {
                    messages: Vec::new(),
                    close,
                });
            }
        }
    });
    (handle, receiver)
}
