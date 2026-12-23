use super::*;

/// 语音急停快通道成功后的固定反馈话术
pub const STOP_OK_SPEECH: &str = "已发送停止请求，请确认设备状态。";
/// 语音急停快通道失败后的固定反馈话术
pub const STOP_ERR_SPEECH: &str = "停止请求发送失败，请使用设备急停按钮并检查连接。";
/// 回答一句都没合成出来时念的提示；只在早已缓存好时播放，绝不为它再发合成请求
pub const TTS_FAILED_SPEECH: &str = "语音合成出错了，回答在屏幕上。";
/// 慢速外部信息查询工具（天气/新闻/联网搜索/RAGFlow 知识库）触发时的过渡垫音组（n186 随机挑一句，同会话连续不重复）
pub const SLOW_QUERY_FILLER: &[&str] = &[
    "稍等，正在查询。",
    "我查一下。",
    "好，我去查查。",
    "我看看，查一下。",
];
/// 慢速 AI 生图/刀路预览生成工具触发时的过渡垫音组（仅预览生成，不涉及硬件动作）。
/// 这类工具一定要几秒，拿到调用就先应一声（n113 / n186），所以写成口头应答而不是“稍等”。
pub const SLOW_GENERATE_FILLER: &[&str] = &[
    "好，我生成下预览。",
    "我先做个预览。",
    "好，预览这就做。",
    "我来出个预览。",
];
/// n72 只读检查机器连接（串口 / 网络探测要几秒）时的过渡垫音组（n113 起拿到调用就说，n186 多说法轮换）
pub const SLOW_CHECK_FILLER: &[&str] =
    &["好，我看下机器。", "我查下机器状态。", "我看看机器那边。"];
/// 小智拍照看图（设备 MCP 的 `self.camera.take_photo`：拍照、上传、视觉模型回答，要几秒）时的过渡垫音组（n113 / n186）
pub const SLOW_LOOK_FILLER: &[&str] = &["好，我看一眼。", "让我看看。", "我瞧瞧。"];
/// 等待提示方式（n178）：默认双短音柔和提示，也可切换为说一句（[`THINKING_WAIT_CUE`] 随机挑一句）或关闭。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitCueStyle {
    /// 约 0.3 秒双短音柔和提示（约 -20 dBFS），不下发屏幕字幕、不记入 spoken / 历史
    #[default]
    Tone,
    /// 从预合成缓存随机播一句 [`THINKING_WAIT_CUE`]（同会话连续不重复）
    Voice,
    /// 不提示
    Off,
}

impl WaitCueStyle {
    pub fn from_setting(raw: &str) -> Self {
        match raw.trim() {
            "voice" => Self::Voice,
            "off" => Self::Off,
            _ => Self::Tone,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tone => "tone",
            Self::Voice => "voice",
            Self::Off => "off",
        }
    }

    pub(super) fn to_u8(self) -> u8 {
        match self {
            Self::Tone => 0,
            Self::Voice => 1,
            Self::Off => 2,
        }
    }

    pub(super) fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Voice,
            2 => Self::Off,
            _ => Self::Tone,
        }
    }
}

/// 确认用户说完放行后，超过 3 秒尚未开始出字（或已出字再等 1 秒宽限仍未出声）时的语音提示语组
/// （n162 / n177 / n178 / n186，仅在 `WaitCueStyle::Voice` 下从预合成缓存随机挑一句，同会话连续不重复）
pub const THINKING_WAIT_CUE: &[&str] = &["我想想", "让我想想", "我琢磨一下", "这个我想想"];
/// 判定文本是否属于 [`THINKING_WAIT_CUE`] 等待提示语组。
pub fn is_thinking_wait_cue(text: &str) -> bool {
    THINKING_WAIT_CUE.contains(&text)
}
/// 轻提示音在过程记录中的显示名称（n178）
pub const THINKING_WAIT_CUE_TONE_LABEL: &str = "轻提示音";
/// 放行后触发等待提示的默认等待时长（n178，3 秒）
pub const THINKING_WAIT_CUE_DELAY: Duration = Duration::from_secs(3);
/// 阈值时刻大模型已开始输出可见正文但尚未出声时的额外宽限时长（n177，1 秒）
pub const THINKING_WAIT_CUE_GRACE: Duration = Duration::from_secs(1);

/// 支持随机轮换、同会话内连续两次不重复的固定话术分组（n186）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhraseGroup {
    SlowQuery,
    SlowGenerate,
    SlowCheck,
    SlowLook,
    BackgroundQuery,
    ThinkingWaitCue,
    LlmSlowNoReply,
}

impl PhraseGroup {
    pub const ALL: [Self; 7] = [
        Self::SlowQuery,
        Self::SlowGenerate,
        Self::SlowCheck,
        Self::SlowLook,
        Self::BackgroundQuery,
        Self::ThinkingWaitCue,
        Self::LlmSlowNoReply,
    ];

    pub const fn phrases(self) -> &'static [&'static str] {
        match self {
            Self::SlowQuery => SLOW_QUERY_FILLER,
            Self::SlowGenerate => SLOW_GENERATE_FILLER,
            Self::SlowCheck => SLOW_CHECK_FILLER,
            Self::SlowLook => SLOW_LOOK_FILLER,
            Self::BackgroundQuery => BACKGROUND_QUERY_FILLER,
            Self::ThinkingWaitCue => THINKING_WAIT_CUE,
            Self::LlmSlowNoReply => LLM_SLOW_NO_REPLY,
        }
    }

    pub fn contains(self, text: &str) -> bool {
        self.phrases().contains(&text)
    }

    const fn slot(self) -> usize {
        match self {
            Self::SlowQuery => 0,
            Self::SlowGenerate => 1,
            Self::SlowCheck => 2,
            Self::SlowLook => 3,
            Self::BackgroundQuery => 4,
            Self::ThinkingWaitCue => 5,
            Self::LlmSlowNoReply => 6,
        }
    }
}

/// 会话级固定话术选择器（n186）：每次从对应分组随机挑一句，且同一会话内连续两次挑同一分组绝不重复。
#[derive(Debug)]
pub struct PhrasePicker {
    inner: Mutex<PhrasePickerState>,
}

#[derive(Debug)]
pub(super) struct PhrasePickerState {
    rng: u64,
    last_picked: [Option<usize>; PhraseGroup::ALL.len()],
}

impl Default for PhrasePicker {
    fn default() -> Self {
        Self::new()
    }
}

impl PhrasePicker {
    pub fn new() -> Self {
        let mut bytes = [0u8; 8];
        let seed = if getrandom::fill(&mut bytes).is_ok() {
            u64::from_le_bytes(bytes)
        } else {
            use std::hash::{BuildHasher, Hasher};
            std::collections::hash_map::RandomState::new()
                .build_hasher()
                .finish()
        };
        Self::with_seed(seed)
    }

    /// 用固定种子创建选择器（供单元测试复现确定序列，避免随机抖动）。
    pub fn with_seed(seed: u64) -> Self {
        Self {
            inner: Mutex::new(PhrasePickerState {
                rng: seed ^ 0x9E37_79B9_7F4A_7C15,
                last_picked: [None; PhraseGroup::ALL.len()],
            }),
        }
    }

    pub fn pick(&self, group: PhraseGroup) -> &'static str {
        let phrases = group.phrases();
        debug_assert!(!phrases.is_empty());
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let r = splitmix64(&mut guard.rng) as usize;
        let n = phrases.len();
        let slot = group.slot();
        let idx = match guard.last_picked[slot] {
            Some(prev) if n > 1 && prev < n => (prev + 1 + (r % (n - 1))) % n,
            _ => r % n,
        };
        guard.last_picked[slot] = Some(idx);
        phrases[idx]
    }

    pub(super) fn pick_ready<T>(
        &self,
        group: PhraseGroup,
        mut ready: impl FnMut(&'static str) -> Option<T>,
    ) -> Option<(&'static str, T)> {
        let phrases = group.phrases();
        let mut available: Vec<(usize, &'static str, T)> = phrases
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(i, p)| ready(p).map(|val| (i, p, val)))
            .collect();
        if available.is_empty() {
            return None;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let r = splitmix64(&mut guard.rng) as usize;
        let slot = group.slot();
        if available.len() > 1
            && let Some(prev) = guard.last_picked[slot]
            && let Some(pos) = available.iter().position(|(i, _, _)| *i == prev)
        {
            available.remove(pos);
        }
        let pick_pos = r % available.len();
        let (orig_idx, text, val) = available.swap_remove(pick_pos);
        guard.last_picked[slot] = Some(orig_idx);
        Some((text, val))
    }
}

pub(super) fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// 按设备下行采样率生成约 0.30 秒柔和双短音（正弦波 + 余弦淡入淡出，峰值约 -20 dBFS = 满幅 10%）。
pub fn generate_thinking_tone_pcm(sample_rate: u32) -> Pcm {
    let sr = sample_rate.max(8_000);
    let total_samples = ((u64::from(sr) * 300) / 1000) as usize;
    let mut samples = vec![0i16; total_samples];
    // -20 dBFS = 10^(-20/20) = 0.10 × 32767 ≈ 3277
    const PEAK: f64 = 3276.7;
    // 两段柔和短音：0..110 ms（520 Hz）+ 70 ms 间隔 + 180..300 ms（585 Hz）
    for (start_ms, dur_ms, freq_hz) in [(0u64, 110u64, 520.0f64), (180u64, 120u64, 585.0f64)] {
        let start = ((u64::from(sr) * start_ms) / 1000) as usize;
        let len = ((u64::from(sr) * dur_ms) / 1000) as usize;
        let fade_in = ((u64::from(sr) * 20) / 1000).max(1) as usize;
        let fade_out = ((u64::from(sr) * 25) / 1000).max(1) as usize;
        for i in 0..len {
            let idx = start + i;
            if idx >= total_samples {
                break;
            }
            let env_in = if i < fade_in {
                0.5 * (1.0 - (std::f64::consts::PI * (i as f64) / (fade_in as f64)).cos())
            } else {
                1.0
            };
            let rem = len - 1 - i;
            let env_out = if rem < fade_out {
                0.5 * (1.0 - (std::f64::consts::PI * (rem as f64) / (fade_out as f64)).cos())
            } else {
                1.0
            };
            let phase = 2.0 * std::f64::consts::PI * freq_hz * (i as f64) / f64::from(sr);
            let val = (phase.sin() * PEAK * env_in * env_out).round();
            samples[idx] = val.clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
        }
    }
    Pcm {
        samples,
        sample_rate: sr,
    }
}
