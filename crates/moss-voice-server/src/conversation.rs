//! 对话模式（NV3）：一段话 → 识别 → 大模型（流式，可调用工具）→ 切句 → 逐句合成 → 交给会话播放。
//!
//! 一轮对话（turn）在独立的 tokio 任务中运行，通过 [`TurnEvent`] 把识别结果、每句音频与结束信息送回会话；
//! 会话随时可以中止任务（设备打断）。规则取 xiaozhi-esp32-server `core/connection.py`（`7a260ee`）：
//! - 多个工具调用并行执行，各 30 秒超时；结果回填后再问模型，最多 5 轮；
//! - 工具可要求“直接播报”某段话而不再问模型；
//! - 退出词直接说再见并结束会话；历史按长度预算截断（esp32-server 没有上限）。
//!
//! 工具来源（NV4）：服务级的 [`ToolExecutor`]（MOSS 工具，见 [`crate::tools`]）与每台设备自带的 MCP 工具
//! （[`DeviceTools`]，经会话的 WebSocket 中继）。
//!
//! 流式厂商（NV7）：配置了 [`StreamingAsr`] 时会话在用户开始说话时就建立识别连接、边说边送音频，说完只等最后
//! 结果（失败时退回整段识别一次）；合成用 [`Tts::synthesize_stream`]，每句的第一段音频一到就交给会话播放。

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Duration;

use moss_voice_providers::text::{Segmenter, ThinkFilter, emotion_of, strip_think};
use moss_voice_providers::{
    Asr, AsrStream, BoxFuture, ChatMessage, Llm, Pcm, ProviderError, StreamingAsr, ToolCall,
    ToolSpec, Tts, compact_stale_history, truncate_history,
};
use serde_json::Value;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::time::Instant;

mod camera_route;
mod command_hint;
mod config;
mod events;
mod gate;
mod phrases;
mod prompt;
mod service;
mod speech_store;
mod tool_api;
mod trace;
mod turn_answer;
mod turn_cues;
mod turn_fast;
mod turn_llm;
mod turn_spawn;
mod turn_speech;

pub use camera_route::*;
pub use command_hint::*;
pub use config::*;
pub use events::*;
pub use gate::*;
pub use phrases::*;
pub use prompt::*;
pub use service::*;
pub use speech_store::SpeechStore;
pub use tool_api::*;
pub(crate) use trace::*;
pub use turn_spawn::*;

/// 对话所需的模型与工具。整个服务共享一份，每台设备的历史在各自的会话里。
pub struct Conversation {
    tts_slot: RwLock<Arc<TtsBundle>>,
    tts_generation: std::sync::atomic::AtomicU64,
    pipeline_slot: RwLock<Arc<PipelineBundle>>,
    pub tools: Arc<dyn ToolExecutor>,
    pub settings: ConversationSettings,
    pub memory: Option<Arc<crate::memory::MemoryService>>,
    pub speaker_enrollment: Option<Arc<crate::speaker_enrollment::SpeakerEnrollment>>,
    pub personal_context: Option<Arc<crate::person_context::PersonContext>>,
    /// NV19-04 长期记忆检索；宿主不接入时为空，NV10 摘要照常使用
    pub context_retrieval: Option<crate::context::retrieve::ContextRetrieval>,
    /// NV19-03 会话结束后的候选提取；宿主不接入时为空
    pub context_extraction: Option<crate::context::extract::ContextExtraction>,
    /// n59 当前说话角色；挂载后每轮用它的提示词代替 `settings.system_prompt`（可被语音或界面热切换）
    pub persona: Option<Arc<crate::persona::PersonaSwitch>>,
    /// n105 完整过程记录（默认关）：开着时每轮把大模型请求 / 回复、工具完整结果经 [`TurnEvent::Trace`]
    /// 交给会话，由会话带上设备、会话与轮次写入 `logs/process-trace/`
    pub process_trace: Option<laser_runtime::ProcessTrace>,
    /// 固定话术（唤醒回应、再见）的合成结果缓存
    cache: Mutex<Vec<(String, Pcm)>>,
    /// 固定话术的落盘缓存；宿主不接入时为空，只用内存缓存
    pub speech_store: Option<SpeechStore>,
    /// 缓存代次：热更换合成音色时递增，防止旧声线的在途预合成写回缓存
    cache_epoch: std::sync::atomic::AtomicU64,
    /// n162 / n178 等待提示方式热开关（`tone` / `voice` / `off`，立即生效，无需重启服务）
    wait_cue_style: std::sync::atomic::AtomicU8,
    /// 设备下行采样率（供轻提示音按目标采样率直接生成，默认 24 kHz）
    downlink_sample_rate: std::sync::atomic::AtomicU32,
    /// 测试用可控时钟钩子（默认 `None` 调真实 `local_clock_line()`）
    clock_override: Option<Arc<dyn Fn() -> String + Send + Sync>>,
    /// 测试用可控固定话术随机种子（默认 `None` 使用操作系统随机源）
    phrase_seed: Option<u64>,
    /// 直接经 `spawn_turn` 发起、未由 `Session` 托管时的会话级话术选择器缓存（按 `session_id` 复用，上限 16）
    standalone_pickers: Mutex<Vec<(String, Arc<PhrasePicker>)>>,
}

impl fmt::Debug for Conversation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Conversation")
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct SpeechGateState {
    reply_text_started: bool,
    reply_or_filler_started: bool,
    wait_cue_sent: bool,
}

struct Turn {
    started: Instant,
    measured: Mutex<std::collections::HashSet<&'static str>>,
    conversation: Arc<Conversation>,
    tts: Arc<TtsBundle>,
    pipeline: Arc<PipelineBundle>,
    context: ToolContext,
    events: UnboundedSender<TurnEvent>,
    device: Option<DeviceTools>,
    session_person_hint: Option<crate::person_context::PersonScope>,
    /// 抢跑闸门；没有闸门（`None`）时不等待。
    gate: Option<TurnGate>,
    /// 会话注入的轮次直写记录器（存在时在事件发生当刻直接落盘，不经 `events` 通道门禁积压或随打断丢弃）
    turn_trace: Option<TurnTrace>,
    /// 本轮已发出的大模型请求数（完整过程记录里的“第 N 轮”）
    llm_rounds: std::sync::atomic::AtomicU32,
    /// 本轮已开始合成的句子数（完整过程记录里的“第 N 句”）
    tts_sentences: std::sync::atomic::AtomicU32,
    /// 完整过程记录打开时：本轮可用工具的说明（工具名 → 说明），记工具调用时附上它的用途
    tool_descriptions: Mutex<HashMap<String, String>>,
    /// VA1/VA2 模拟联调轮次标记：开启时强制在工具执行入口拦截所有物理/外部/重启控制并跳过记忆提取
    simulated: bool,
    /// 常连静音待机标记（文字注入 `device_silent: true` 时不播等待提示语）
    device_silent: bool,
    /// VC1 工具/急停执行当刻的实时测试时间窗检查（防止真实轮次思考期间中段开窗后绕过门禁）
    live_bench_window: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    /// n162 本轮是否已因主大模型故障切到备用大模型
    llm_fallen_back: std::sync::atomic::AtomicBool,
    /// Phase 4 / PR-11：整轮不可逆切备台账（6 项任一为 true 后本轮剩余阶段永久禁止切备，断言 A08）
    failover_ledger: TurnFailoverLedger,
    /// n162 本轮等待提示语与正式语音/垫音互斥状态（保证至多播一次且不与工具垫音重复）
    speech_gate: Arc<Mutex<SpeechGateState>>,
    /// n147 本轮是否已降级到本地兜底合成：一旦置 true，本轮剩余句子（含已预取的下一句）统一改用兜底合成；下一轮重置为 false。
    tts_fallen_back: std::sync::atomic::AtomicBool,
    /// n147 / n150 本会话的“下一句提前合成”预取闸门（限流暂停，冷却到期或 `end_conversation` 恢复）。
    tts_prefetch_disabled: Arc<TtsPrefetchGate>,
    /// n172 本会话上一轮可重说的回答（`None` 表示直接调用 `spawn_turn_gated` 的独立任务，回退从 `history` 提取）。
    repeatable_reply: Option<crate::session::RepeatableSlot>,
    /// 本会话最近 20 秒内刚被 `stay_silent` 静默跳过的原话（仅当用户紧接着追问“为啥不回答/怎么不说话”时注入兜底上下文）。
    recent_silenced: Option<String>,
    /// n186 本会话的固定话术随机不连重选择器。
    phrase_picker: Arc<PhrasePicker>,
    /// n233 用于在 `Turn::answer` / `Turn::report` 异步后台线程复查 `keep_in_history()`，避免在 Tokio 音频主循环同步读盘。
    vision: Option<Arc<dyn crate::vision::VisionFactory>>,
    /// n235 统一多源语音看图执行器（未挂载主机摄像头时为 `None`）。
    host_look: Option<Arc<crate::vision::HostLook>>,
    /// n235 本轮拍照一次性原子闩锁（失败不恢复，阻断同轮多拍或换源重试）。
    camera_latch: Arc<CameraTurnLatch>,
    /// n235 会话级显式点名摄像头记忆（仅存内存，断连/新会话清空）。
    camera_sticky: Arc<SessionCameraSticky>,
    /// 当前会话授权标记（撤销或断开后立即置 `false`，供主机看图推理护栏轮询）。
    permission: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// 模拟轮次与测试时间窗内消费桌面主窗口一次性看图许可的回调（缺省 `None` 即一律拒绝）。
    simulated_camera_consent: Option<crate::SimulatedCameraConsentConsumer>,
    /// 模拟轮次已消费一次性许可后签发给 `/mcp/vision/explain` 的一次性上传票据池。
    simulated_camera_explain_tickets: Option<Arc<crate::vision::SimulatedCameraExplainTickets>>,
}

/// Phase 4 / PR-11：语音整轮不可逆切备台账（§5.1）。
/// 6 项中任意一项变为 `true` 后，本轮剩余阶段永久禁止切备或重放，杜绝工具执行后二轮重放、含图轮跨源或重复播报（断言 A08）。
#[derive(Debug, Default)]
pub(super) struct TurnFailoverLedger {
    had_images: std::sync::atomic::AtomicBool,
    emitted_any_delta: std::sync::atomic::AtomicBool,
    tool_executed: std::sync::atomic::AtomicBool,
    web_search_billed: std::sync::atomic::AtomicBool,
    fallback_used: std::sync::atomic::AtomicBool,
    cancelled_or_superseded: std::sync::atomic::AtomicBool,
}

impl TurnFailoverLedger {
    pub(super) fn mark_had_images(&self) {
        self.had_images
            .store(true, std::sync::atomic::Ordering::Release);
    }

    pub(super) fn mark_emitted_delta(&self) {
        self.emitted_any_delta
            .store(true, std::sync::atomic::Ordering::Release);
    }

    pub(super) fn mark_tool_executed(&self) {
        self.tool_executed
            .store(true, std::sync::atomic::Ordering::Release);
    }

    pub(super) fn mark_web_search_billed(&self) {
        self.web_search_billed
            .store(true, std::sync::atomic::Ordering::Release);
    }

    pub(super) fn mark_fallback_used(&self) {
        self.fallback_used
            .store(true, std::sync::atomic::Ordering::Release);
    }

    pub(super) fn mark_cancelled(&self) {
        self.cancelled_or_superseded
            .store(true, std::sync::atomic::Ordering::Release);
    }

    pub(super) fn can_failover(&self) -> bool {
        use std::sync::atomic::Ordering::Acquire;
        !self.had_images.load(Acquire)
            && !self.emitted_any_delta.load(Acquire)
            && !self.tool_executed.load(Acquire)
            && !self.web_search_billed.load(Acquire)
            && !self.fallback_used.load(Acquire)
            && !self.cancelled_or_superseded.load(Acquire)
    }

    pub(super) fn had_images(&self) -> bool {
        self.had_images.load(std::sync::atomic::Ordering::Acquire)
    }
}

/// 命令词类别的中文名（完整过程记录用）。
pub(crate) fn keyword_label(kind: moss_voice_providers::local::CommandKeyword) -> &'static str {
    match kind {
        moss_voice_providers::local::CommandKeyword::Stop => "停止",
        moss_voice_providers::local::CommandKeyword::Exit => "退出",
    }
}

#[cfg(test)]
mod tool_latch_tests;
