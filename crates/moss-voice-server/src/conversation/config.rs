use super::*;

#[derive(Debug, Clone)]
pub struct ConversationSettings {
    pub system_prompt: String,
    /// 历史长度预算（字符数，约等于中文 token 数；不含系统提示）
    pub history_budget: usize,
    /// 说出其中之一（去掉标点后完全相同）即结束会话
    pub exit_words: Vec<String>,
    /// 设备检测到唤醒词时的回应；为空则不回应
    pub wake_reply: Option<String>,
    /// 退出与空闲断开前说的话
    pub goodbye: String,
    /// 识别或大模型出错时说的话
    pub error_reply: String,
    pub max_tool_rounds: usize,
    pub tool_timeout: Duration,
    pub read_only_shortcuts: bool,
    /// 加工结束后在空闲且设备在线时主动播报（2026-11-02 用户决定，语音中心可关）
    pub announce_job_done: bool,
    /// 旁人说话不接话（n100，默认开，语音中心可关）：给大模型 `stay_silent` 选项
    pub ignore_bystanders: bool,
    /// 本地判停流上加载了命令词检测（n101）：识别结果像被听错的命令时，稍等命令词结果
    pub command_keywords: bool,
    /// 加工发送期间是否将小智屏幕同步为实时加工副屏 HUD（随 `screen_preview_sync` 开关控制）
    pub screen_preview_sync: bool,
    pub model_labels: Vec<String>,
    /// 是否在每轮系统提示中注入当前本机日期、星期与时间（默认开）
    pub include_local_clock: bool,
    /// 0ms 本地 ASR 同音错词纠偏规则（按错词长度降序）
    pub asr_corrections: Vec<(String, String)>,
    /// 对话中等待大模型首个输出（含思考内容与工具调用增量）的超时上限（n162，默认 8 秒）
    pub llm_first_token_timeout: Duration,
    /// 是否启用等待提示（兼容布尔字段；`false` 优先视为 `WaitCueStyle::Off`）
    pub wait_cue: bool,
    /// 等待提示方式（n178，默认 `WaitCueStyle::Tone` 轻提示音）
    pub wait_cue_style: WaitCueStyle,
    /// 放行后触发等待提示的时长（默认 3 秒）
    pub wait_cue_delay: Duration,
    /// 阈值时刻正文已开始但尚未出声时的宽限时长（默认 1 秒）
    pub wait_cue_grace: Duration,
    /// n164 合成读音纠正（按原文长度降序）：只改交给合成的文字，字幕与对话记录保持原文
    pub tts_readings: Vec<(String, String)>,
}

pub(crate) const DEFAULT_ERROR_REPLY: &str = "抱歉，我这边出了点问题，请稍后再试";
/// 大模型 8 秒完全无输出且无备用大模型时播报的大白话组（n162 / n186 随机挑一句，同会话连续不重复）
pub const LLM_SLOW_NO_REPLY: &[&str] = &[
    "网络有点慢，这次没想出来，你再说一遍吧",
    "刚才网络卡了一下，你再说一遍好吗",
    "这次没接上，麻烦你再说一遍",
];
/// 断网 / 超时类报错话术：出这类错时云端合成多半也连不上，所以随固定话术在启动时预合成（见 `fixed_phrases`）。
pub(crate) const LLM_TIMEOUT_REPLY: &str = "连接大模型超时";
pub(crate) const LLM_OFFLINE_REPLY: &str = "连不上大模型，请检查网络";
pub(crate) const ASR_TIMEOUT_REPLY: &str = "语音识别超时";
pub(crate) const ASR_OFFLINE_REPLY: &str = "连不上语音识别，请检查网络";
pub(super) const NETWORK_ERROR_REPLIES: [&str; 4] = [
    LLM_TIMEOUT_REPLY,
    LLM_OFFLINE_REPLY,
    ASR_TIMEOUT_REPLY,
    ASR_OFFLINE_REPLY,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorStage {
    Asr,
    Llm,
    ToolLimit,
}

/// 把识别、大模型或工具超限错误映射为简短直白的口语播报（闭集静态中文短句，绝不拼入密钥、地址、IP 或服务方英文原文）。
/// 调用方若自定义了非默认 `settings_reply`，优先保留自定义话术。
#[cfg(test)]
pub(crate) fn spoken_error_reply<'a>(
    settings_reply: &'a str,
    stage: ErrorStage,
    error: &ProviderError,
) -> &'a str {
    spoken_error_reply_with_picker(settings_reply, stage, error, None)
}

pub(crate) fn spoken_error_reply_with_picker<'a>(
    settings_reply: &'a str,
    stage: ErrorStage,
    error: &ProviderError,
    picker: Option<&PhrasePicker>,
) -> &'a str {
    use moss_voice_providers::DiagCategory;
    if settings_reply != DEFAULT_ERROR_REPLY {
        return settings_reply;
    }
    if stage == ErrorStage::ToolLimit {
        return "工具调用次数超限，换个说法试试";
    }
    let msg = error.message.as_str();
    let has = |needles: &[&str]| needles.iter().any(|n| msg.contains(n));
    let uncategorized = matches!(error.category, DiagCategory::Model | DiagCategory::General);
    let is_auth = error.category == DiagCategory::Auth
        || (uncategorized && has(&["密钥", "权限", "HTTP 401", "HTTP 403"]));
    let is_quota = error.category == DiagCategory::Quota
        || (uncategorized && has(&["余额", "HTTP 402", "频繁", "额度", "HTTP 429"]));
    let is_config = error.category == DiagCategory::Config
        || (uncategorized
            && has(&[
                "地址",
                "模型名",
                "资源 ID",
                "参数",
                "HTTP 400",
                "HTTP 404",
                "HTTP 422",
                "跳转",
            ]));
    let is_network = error.category == DiagCategory::Network
        || (uncategorized
            && has(&[
                "超时",
                "无法连接",
                "网络",
                "域名",
                "连接中断",
                "连接中途断开",
            ]));

    match stage {
        ErrorStage::Llm => {
            if error.first_token_timeout || has(&["没回应"]) {
                match picker {
                    Some(picker) => picker.pick(PhraseGroup::LlmSlowNoReply),
                    None => LLM_SLOW_NO_REPLY[0],
                }
            } else if is_auth {
                "大模型密钥无效或没权限"
            } else if is_quota {
                if has(&["余额", "402"]) {
                    "大模型余额不足"
                } else {
                    "大模型额度用完或请求太快"
                }
            } else if is_config {
                "大模型地址或名称配错了"
            } else if is_network {
                if has(&["超时"]) {
                    LLM_TIMEOUT_REPLY
                } else {
                    LLM_OFFLINE_REPLY
                }
            } else {
                "大模型服务出错了"
            }
        }
        ErrorStage::Asr => {
            if is_auth {
                "语音识别密钥无效或没权限"
            } else if is_quota {
                "语音识别额度不足或太快"
            } else if is_config {
                "语音识别配置不对"
            } else if is_network {
                if has(&["超时"]) {
                    ASR_TIMEOUT_REPLY
                } else {
                    ASR_OFFLINE_REPLY
                }
            } else if has(&["本地", "辅助程序"]) {
                "本地语音识别出错了"
            } else {
                "语音识别出错了"
            }
        }
        ErrorStage::ToolLimit => "工具调用次数超限，换个说法试试",
    }
}

impl Default for ConversationSettings {
    fn default() -> Self {
        Self {
            system_prompt: DEFAULT_SYSTEM_PROMPT.into(),
            history_budget: 4000,
            exit_words: [
                "退出",
                "再见",
                "拜拜",
                "退下",
                // SenseVoice 常把短促的“退下”听成“退一下”（2026-11-15 整链实测）；单独说这三个字也是要小智退下
                "退一下",
                "休息",
                "去休息",
                "没事了",
                "不聊了",
                "关闭对话",
                "结束对话",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            wake_reply: Some("我在".into()),
            goodbye: "好的，再见".into(),
            error_reply: DEFAULT_ERROR_REPLY.into(),
            max_tool_rounds: 5,
            tool_timeout: Duration::from_secs(30),
            read_only_shortcuts: true,
            announce_job_done: true,
            ignore_bystanders: true,
            command_keywords: false,
            screen_preview_sync: true,
            model_labels: Vec::new(),
            include_local_clock: true,
            asr_corrections: Vec::new(),
            llm_first_token_timeout: moss_voice_providers::openai::LLM_FIRST_TOKEN_TIMEOUT,
            wait_cue: true,
            wait_cue_style: WaitCueStyle::Tone,
            wait_cue_delay: THINKING_WAIT_CUE_DELAY,
            wait_cue_grace: THINKING_WAIT_CUE_GRACE,
            tts_readings: Vec::new(),
        }
    }
}

/// n147 主语音合成失败类别：用于降级事件可见性、`turn_end` / `TurnDetail` 归因以及并发/限流时停用预取。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TtsFailureCategory {
    Timeout,
    RateLimit,
    Auth,
    Network,
    Other,
}

impl TtsFailureCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::RateLimit => "rate_limit",
            Self::Auth => "auth",
            Self::Network => "network",
            Self::Other => "other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Timeout => "超时",
            Self::RateLimit => "并发或限流",
            Self::Auth => "鉴权",
            Self::Network => "网络",
            Self::Other => "其他",
        }
    }
}

/// 按 `ProviderError` 分类与实际服务商错误码/文案归类主合成失败原因。
/// 仅在存在明确并发/限流信号时归为 `RateLimit`，识别不了时保守归为其他类别而不误停预取。
pub fn classify_tts_failure(error: &ProviderError) -> TtsFailureCategory {
    use moss_voice_providers::DiagCategory;
    let mut combined = error.message.to_ascii_lowercase();
    if let Some(detail) = error.detail.as_deref() {
        combined.push(' ');
        combined.push_str(&detail.to_ascii_lowercase());
    }
    let is_balance_only = (combined.contains("余额不足")
        || combined.contains("http 402")
        || combined.contains("arrearage"))
        && !combined.contains("并发")
        && !combined.contains("限流")
        && !combined.contains("concurrency")
        && !combined.contains("concurrent")
        && !combined.contains("rate limit")
        && !combined.contains("too many requests")
        && !combined.contains("qps");

    // 1. 超时优先（豆包 45000081 / 网络或等待超时）
    if combined.contains("超时")
        || combined.contains("timeout")
        || combined.contains("timed out")
        || combined.contains("45000081")
    {
        return TtsFailureCategory::Timeout;
    }

    // 2. 并发 / 限流（HTTP 429、豆包 45000003 / 45000292 / 55000031、千问 Throttling 等明确信号）
    if !is_balance_only
        && (error.category == DiagCategory::Quota
            || combined.contains("http 429")
            || combined.contains("45000292")
            || combined.contains("45000003")
            || combined.contains("55000031")
            || combined.contains("并发")
            || combined.contains("限流")
            || combined.contains("请求太频繁")
            || combined.contains("concurrency")
            || combined.contains("concurrent")
            || combined.contains("rate limit")
            || combined.contains("rate_limit")
            || combined.contains("ratelimit")
            || combined.contains("too many requests")
            || combined.contains("throttl")
            || combined.contains("quota exceeded")
            || combined.contains("qps"))
    {
        return TtsFailureCategory::RateLimit;
    }

    // 3. 鉴权（HTTP 401 / 403、密钥无效或无权限、豆包 45000010）
    if error.category == DiagCategory::Auth
        || combined.contains("http 401")
        || combined.contains("http 403")
        || combined.contains("45000010")
        || combined.contains("unauthorized")
        || combined.contains("invalidapikey")
        || combined.contains("invalid api key")
        || combined.contains("accessdenied")
        || combined.contains("鉴权")
    {
        return TtsFailureCategory::Auth;
    }

    // 4. 网络（断连 / DNS / TLS / 拒绝连接等）
    if error.category == DiagCategory::Network
        || combined.contains("连接失败")
        || combined.contains("连接已关闭")
        || combined.contains("连接中断")
        || combined.contains("网络")
        || combined.contains("connection reset")
        || combined.contains("connection refused")
        || combined.contains("broken pipe")
        || combined.contains("dns")
        || combined.contains("tls")
    {
        return TtsFailureCategory::Network;
    }

    TtsFailureCategory::Other
}

pub(super) fn clip_tts_summary(text: &str, max_chars: usize) -> String {
    let flat = text.replace(['\r', '\n'], " ");
    let trimmed = flat.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_owned()
    } else {
        format!("{}…", trimmed.chars().take(max_chars).collect::<String>())
    }
}
