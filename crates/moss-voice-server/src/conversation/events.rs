use super::*;

/// 固定话术内存合成缓存容量上限（覆盖全部固定与多说法预合成条目并预留动态缓冲，n186）。
pub(crate) const MAX_SPEECH_CACHE_ENTRIES: usize = 64;

/// 还在合成、送往会话的这一轮回答（送去朗读的正文，是否已朗读过内容），见 [`Turn::generate_split`]（n115）
pub(super) type PendingSpeech<'s> =
    std::pin::Pin<Box<dyn std::future::Future<Output = (String, bool)> + Send + 's>>;

/// 任务取消守卫：对话被打断丢弃时，自动 abort 后台正在预合成的 TTS 任务。
pub(super) struct AbortOnDrop<T>(Option<tokio::task::JoinHandle<T>>);

impl<T> AbortOnDrop<T> {
    pub(super) fn new(handle: tokio::task::JoinHandle<T>) -> Self {
        Self(Some(handle))
    }
    pub(super) async fn join(&mut self) -> Option<Result<T, tokio::task::JoinError>> {
        Some(self.0.take()?.await)
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

/// 停止快路径的触发来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastStopSource {
    /// 边说边识别的中间结果整句命中停止词
    Interim,
    /// 思考中命令词模型听到“停”
    Keyword,
    /// 思考中判停模型没认出人声的那阵声音，单独识别出停止说法
    Recheck,
}

impl FastStopSource {
    /// 记录里的机器可读键。
    pub fn key(self) -> &'static str {
        match self {
            Self::Interim => "interim",
            Self::Keyword => "kws",
            Self::Recheck => "recheck",
        }
    }
}

/// 一轮对话的输入。
pub enum TurnInput {
    /// 流式中间结果命中后立即执行；该段识别流由会话丢弃，最终结果不会重复执行。
    FastStop {
        text: String,
        /// 是怎么听出“停”的（完整过程记录如实写明来源，n110）
        source: FastStopSource,
    },
    /// 用户说的一段话（PCM 与采样率）；`stream` 为说话期间已在进行的流式识别
    Utterance {
        pcm: Vec<i16>,
        sample_rate: u32,
        stream: Option<AsrStream>,
    },
    /// VA1 文字直通联调：跳过麦克风与识别，直接以“刚识别出的话”进入识别后的完整对话链路；
    /// `simulated == true` 时启用 VA2 模拟门禁（禁止物理控制/外部控制/长期记忆污染）；
    /// `device_silent == true` 表示常连待机态未开 UDP 音频通道，不下发设备播报与退出协议。
    Text {
        text: String,
        simulated: bool,
        device_silent: bool,
    },
    /// 固定话术（唤醒回应、空闲再见）；`close` 为真时说完结束会话
    Say { text: String, close: bool },
    /// 后台查询结果出来了：由大模型组织成一两句话主动告诉用户（n100）
    Report { question: String, results: String },
}

/// 一轮对话送回会话的事件。
#[derive(Debug)]
pub enum TurnEvent {
    /// 只读慢查询转到后台继续执行（这一轮随后结束），结果由会话等空闲时播报（n100）
    Background(BackgroundQuery),
    /// 大模型判断这句话不是对小智说的（调用了 `stay_silent`）：不回应，不记入历史（n100）
    NotForMe,
    /// Trusted Rust-only identity; `verified` is true ONLY when voiceprint matched on this turn's audio.
    PersonResolved {
        scope: Option<crate::person_context::PersonScope>,
        verified: bool,
    },
    /// 拾音音量极低、按远处旁人背景声丢弃（紧接着送 [`TurnEvent::NotForMe`]）：会话把事件写成“音量过低已忽略”（n211）
    QuietDropped,
    /// 退出词已经确认，合成再见之前就关闭插话检测。
    Closing,
    /// VA3 本轮所走路径：`fast_stop` / `fast_read` / `fast_exit` / `llm` / `ignored` / `not_for_me`
    Route(&'static str),
    /// VA2 #2 模拟轮次在激光加工进行中跳过急停命令的记录原因
    StopSkipped(String),
    /// n105 完整过程记录的一条（只在开关打开时发送）：`llm_round` / `tool_call`
    Trace {
        kind: &'static str,
        data: Value,
    },
    /// 这一轮开始执行这批工具：此后用户接着说话不再整轮重来（工具可能有副作用，不能执行两遍）。
    /// 会话记下这批调用，这一轮被打断时补记进历史（n114）
    ToolsStarted(Vec<ToolCall>),
    /// 大模型的第一句交给合成了，音频马上就到（n115）：会话（已放行时）先发 `tts start`，让固件切到说话状态
    /// 要的保护间隔和合成时间重叠，不再等音频到了才发
    SpeechSoon,
    /// 上一批工具的结果（调用 id、写给大模型的结果文字），会话据此补记被打断那一轮的历史（n114）
    ToolsFinished(Vec<(String, String)>),
    Timing {
        stage: &'static str,
        ms: u64,
    },
    /// 可覆写的阶段耗时（例如多轮工具调用时不断更新最终 `llm_done` 时刻）。
    TimingOverwrite {
        stage: &'static str,
        ms: u64,
    },
    ToolTiming {
        name: String,
        ms: u64,
    },
    TextReply(String),
    /// 识别结果（会话发 `stt`）
    Heard(String),
    /// 原始识别结果与最终文本（供默认关闭的仅内存排障流与完整过程记录使用）：`homophone` 为同音纠正后的文字，
    /// `keyword` 为命令词模型改判时听到的命令类别（n110：同音纠正与命令词改判分开记）
    RawHeard {
        raw: String,
        homophone: String,
        corrected: String,
        keyword: Option<moss_voice_providers::local::CommandKeyword>,
    },
    /// 工具调用详情摘要（含耗时与是否被模拟门禁拦截，供对话记录与 VA3 联调明细复用）
    ToolDebug {
        name: String,
        arguments: String,
        result: String,
        ms: u64,
        blocked: bool,
        block_reason: Option<String>,
    },
    /// 没有识别出文字：继续拾音
    Ignored,
    /// 模型回复中的第一个表情（会话发 `llm` 表情消息）
    Emotion(&'static str),
    /// 一句话的文字与（第一段）音频
    Speech {
        text: String,
        pcm: Pcm,
        display_subtitle: Option<crate::audio::DisplaySubtitle>,
    },
    /// 同一句话后续到达的音频（流式合成）
    SpeechMore(Pcm),
    /// 当前这句话的音频分块已全部推入（供节奏泵在句间欠载时立即冲刷句尾残帧，而句中流式半帧不冲刷）
    SentenceEnd,
    /// 只有受信工具能产生此事件，模型参数永远不成为文件路径。
    PlayMusic {
        track_id: String,
        title: String,
    },
    /// n162 / n177 / n178 放行后超过阈值仍未开始回答时送出的单次等待提示（`Tone` 无屏幕字幕 `text: None`，`Voice` 带 `Some("我想想")`）。
    WaitCue {
        style: WaitCueStyle,
        text: Option<String>,
        pcm: Pcm,
    },
    /// n162 标记本轮因识别、大模型、工具轮数超限等原因整体失败（会话收尾 `outcome` 记为 `"failed"`）。
    MarkTurnFailed,
    /// n233 `keep_in_history()` 复核不通过时通知会话原地清空 `self.history`、`carried_photo` 与待消费照片，避免打断或重开开关时复活旧照片。
    StripHistoryImages,
    /// 出错（记入事件；不含密钥与地址）。带诊断分类、建议与技术细节（2026-11-07 n68）。
    Failed(ProviderError),
    /// 出了问题但已自动补救（如流式识别失败改整段识别、主合成失败降级本地合成），记为警告。
    Warning(ProviderError),
    /// n147 本轮有一句通过本地兜底合成产出（供 `turn_end` 过程记录与 `TurnDetail` 统计降级句数、兜底模型与失败类别）。
    TtsFallback {
        model: Option<String>,
        failure_category: Option<TtsFailureCategory>,
    },
    /// n199 运行期主大模型或主合成切入备用链路（先于兜底音频块送达，用于避免超时降级轮次污染方案真机实测耗时）。
    RuntimeModelFallback(&'static str),
    /// n175 本次请求大模型返回的输入 token 与前缀缓存命中统计。
    LlmUsage(moss_voice_providers::LlmUsage),
    /// 结束：要追加到历史的消息；`close` 为真时播完后结束会话
    Done {
        messages: Vec<ChatMessage>,
        close: bool,
    },
}
