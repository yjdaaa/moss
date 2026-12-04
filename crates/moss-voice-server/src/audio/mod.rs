//! 音频处理（NV2）：Opus 编解码、重采样、语音活动检测、播放节奏泵。全部是同步的纯计算，由会话调用。

pub mod codec;
pub mod pump;
pub mod resample;
pub mod vad;
pub(crate) mod worker;

pub use codec::{OpusDecoder, OpusEncoder, frame_samples, supported_rate};
pub use pump::{DisplaySubtitle, PlaybackPump, PumpMark, PumpStats, PumpTick};
pub use resample::Resampler;
pub use vad::{
    ENERGY_VAD_LABEL, EnergyVad, LocalVad, LocalVadFactory, Vad, VadConfig, VadEvent, VadFactory,
};

/// 计算一帧 16-bit PCM 的归一化 RMS 振幅（0..=100），仅用于界面声波与机械眼状态同步，不含音频内容。
pub fn pcm_rms_level(samples: &[i16]) -> u8 {
    if samples.is_empty() {
        return 0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&sample| {
            let value = f64::from(sample);
            value * value
        })
        .sum();
    let rms = (sum_sq / (samples.len() as f64)).sqrt();
    if rms < 80.0 {
        return 0;
    }
    ((rms / 8000.0).sqrt() * 100.0).round().clamp(0.0, 100.0) as u8
}

/// 一整段待识别语音的响度特征（按 60 ms 重叠滑窗计算，避免整段 RMS 被前导/尾静音摊薄，也避免单采样毛刺误导）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UtteranceLoudness {
    /// 归一化峰值幅度（`0.0..=1.0`，`max(|sample|) / 32768.0`）。
    pub peak: f32,
    /// 按 60 ms 滑窗（50% 重叠）计算的最大帧归一化 RMS（`0.0..=1.0`）。
    pub max_frame_rms: f32,
}

/// 极低电平远场上限：高于真机实测远处旁人背景声（peak 0.024–0.036），并与近场轻声（peak ≥ 0.097）保持两倍以上安全余量。
pub const ULTRA_FAINT_FAR_FIELD_PEAK: f32 = 0.045;
pub const ULTRA_FAINT_FAR_FIELD_FRAME_RMS: f32 = 0.018;
/// 正常近场说话的峰值参考：最近被回应的话峰值不低于它时，极低电平档保持固定值。
pub const NEAR_FIELD_REFERENCE_PEAK: f32 = 0.2;
/// 偏弱远场提示上限：覆盖中低音量远场残词（peak 0.045–0.080），不误标正常近场轻声（peak ≥ 0.097）。
pub const WEAK_FAR_FIELD_PEAK: f32 = 0.085;
pub const WEAK_FAR_FIELD_FRAME_RMS: f32 = 0.030;

impl UtteranceLoudness {
    /// 极低电平远场：峰值与最大 60 ms 帧 RMS 同时低于极低阈值，用于自动拾音下在急停/指令豁免后直接静默丢弃。
    pub fn is_ultra_faint_far_field(self) -> bool {
        self.is_ultra_faint_far_field_for(None)
    }

    /// 按这台设备最近几句被回应的话的峰值（`reference_peak`）下调极低电平档：麦克风增益低、
    /// 用户本人说话也偏小声时，阈值随之按比例变低（最多降到 1/4），绝不高于固定档，所以只会少丢、不会多丢（n211）。
    pub fn is_ultra_faint_far_field_for(self, reference_peak: Option<f32>) -> bool {
        let scale = reference_peak
            .filter(|peak| peak.is_finite() && *peak > 0.0)
            .map_or(1.0, |peak| {
                (peak / NEAR_FIELD_REFERENCE_PEAK).clamp(0.25, 1.0)
            });
        self.peak < ULTRA_FAINT_FAR_FIELD_PEAK * scale
            && self.max_frame_rms < ULTRA_FAINT_FAR_FIELD_FRAME_RMS * scale
    }

    /// 偏弱远场：未达到直接丢弃档，但在系统提示词中附带声学低音量线索辅助大模型判断 `stay_silent`。
    pub fn is_weak_far_field(self) -> bool {
        self.peak < WEAK_FAR_FIELD_PEAK && self.max_frame_rms < WEAK_FAR_FIELD_FRAME_RMS
    }
}

fn normalized_window_rms(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&sample| {
            let value = f64::from(sample);
            value * value
        })
        .sum();
    (((sum_sq / (samples.len() as f64)).sqrt()) / 32768.0).clamp(0.0, 1.0) as f32
}

/// 计算一整段 16-bit PCM 的峰值与 60 ms 滑窗最大帧 RMS；空缓冲或全零合成缓冲返回 `None`。
pub fn utterance_loudness(samples: &[i16], sample_rate: u32) -> Option<UtteranceLoudness> {
    if samples.is_empty() || sample_rate == 0 {
        return None;
    }
    let max_abs = samples
        .iter()
        .map(|&s| i32::from(s).unsigned_abs())
        .max()
        .unwrap_or(0);
    if max_abs == 0 {
        return None;
    }
    let peak = ((max_abs as f64) / 32768.0).min(1.0) as f32;
    let frame = ((u64::from(sample_rate) * 60) / 1000).max(1) as usize;
    let max_frame_rms = if samples.len() <= frame {
        normalized_window_rms(samples)
    } else {
        let step = (frame / 2).max(1);
        let mut best = 0.0_f32;
        let mut start = 0;
        while start + frame <= samples.len() {
            best = best.max(normalized_window_rms(&samples[start..start + frame]));
            start += step;
        }
        best.max(normalized_window_rms(&samples[samples.len() - frame..]))
    };
    Some(UtteranceLoudness {
        peak,
        max_frame_rms,
    })
}

/// 按 60 ms 滑窗计算一段 PCM 的最高 RMS 电平（0..=100），用于对齐有声段 `peak_uplink_level` 统计。
pub fn pcm_peak_frame_level(samples: &[i16], sample_rate: u32) -> u8 {
    if samples.is_empty() || sample_rate == 0 {
        return 0;
    }
    let frame = ((u64::from(sample_rate) * 60) / 1000).max(1) as usize;
    if samples.len() <= frame {
        return pcm_rms_level(samples);
    }
    let step = (frame / 2).max(1);
    let mut best = 0u8;
    let mut start = 0;
    while start + frame <= samples.len() {
        best = best.max(pcm_rms_level(&samples[start..start + frame]));
        start += step;
    }
    best.max(pcm_rms_level(&samples[samples.len() - frame..]))
}

/// 分句 TTS 拼接首尾线性淡入淡出时长（毫秒），消除分句直流跳变爆音（Click/Pop）。
pub const BOUNDARY_FADE_MS: u32 = 12;
/// 播放泵句间欠载（underrun）补零与恢复时的微淡入淡出时长（毫秒），避免残帧与静音帧硬切换咔哒声。
pub const UNDERRUN_FADE_MS: u32 = 5;
/// 触发句尾冗余静音裁剪的阈值（毫秒）：句尾连续静音超过此值时裁剪至 `TRAILING_SILENCE_KEEP_MS`。
pub const TRAILING_SILENCE_TRIGGER_MS: u32 = 120;
/// 句尾裁剪后保留的自然气口静音时长（毫秒）。
pub const TRAILING_SILENCE_KEEP_MS: u32 = 60;
/// 流式分句在逗号等句中停顿处触发静音裁剪的阈值（毫秒）：保留句中逗号的自然停顿（≤220ms 不裁），仅裁掉超长死寂。
pub const CLAUSE_SILENCE_TRIGGER_MS: u32 = 220;
/// 流式分句在逗号等句中停顿处裁剪后保留的自然换气时长（毫秒），避免两半句贴死抢拍。
pub const CLAUSE_SILENCE_KEEP_MS: u32 = 140;
/// 完整句子结尾（。！？）触发静音裁剪的阈值（毫秒）：让句号停顿明显长于逗号，拉开句间层次。
pub const SENTENCE_SILENCE_TRIGGER_MS: u32 = 340;
/// 完整句子结尾（。！？）裁剪后保留的句间停顿时长（毫秒）。
pub const SENTENCE_SILENCE_KEEP_MS: u32 = 250;
/// 流式分句缓冲对超出保留阈值的尾部静音最大暂存观察时长（毫秒）：仅在整句结束时裁剪句尾死寂，不误剪流式分块中间的自然停顿。
pub const MAX_STREAM_SILENCE_HOLD_MS: u32 = 1000;

/// 按分句结尾标点返回 `(保留静音 keep_ms, 触发裁剪阈值 trigger_ms)`：
/// 句中逗号/顿号/冒号保留短换气（140ms），分号居中（200ms），句号/叹号/问号保留完整句间落调停顿（250ms）。
pub fn clause_silence_bounds_ms(sentence: &str) -> (u32, u32) {
    let terminal = sentence
        .trim_end_matches(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '”' | '’' | '"' | '\'' | '）' | ')' | '】' | ']' | '》' | '」' | '』'
                )
        })
        .chars()
        .last();
    match terminal {
        Some('，' | ',' | '、' | '：' | ':') => {
            (CLAUSE_SILENCE_KEEP_MS, CLAUSE_SILENCE_TRIGGER_MS)
        }
        Some('；' | ';') => (200, 280),
        _ => (SENTENCE_SILENCE_KEEP_MS, SENTENCE_SILENCE_TRIGGER_MS),
    }
}
const SILENCE_SAMPLE_THRESHOLD: i16 = 24;
/// 下行软限幅拐点（约 -4.3 dBFS）：低于此幅值的正常语音 1:1 无损直通，不损失中小音量响度。
const SOFT_LIMIT_KNEE_I16: i32 = 20_000;
/// 拐点之上的渐近余量（满幅 ±32767 平滑压缩至约 ±24307 ≈ -2.6 dBFS），为有损 Opus 解码超调与设备 100% 音量功放预留余量。
const SOFT_LIMIT_HEADROOM_I16: i32 = 6_500;

/// 对 PCM 头部 `fade_ms` 毫秒做线性淡入（0 -> 1），消除句首突变爆音。
pub fn fade_head_i16(samples: &mut [i16], sample_rate: u32, fade_ms: u32) {
    if samples.is_empty() || sample_rate == 0 || fade_ms == 0 {
        return;
    }
    let fade_len = ((u64::from(sample_rate) * u64::from(fade_ms)) / 1000) as usize;
    let n = fade_len.min(samples.len());
    if n <= 1 {
        return;
    }
    let denom = n as i64;
    for (i, sample) in samples[..n].iter_mut().enumerate() {
        *sample = ((i64::from(*sample) * (i as i64)) / denom) as i16;
    }
}

/// 对 PCM 尾部 `fade_ms` 毫秒做线性淡出（1 -> 0），消除句尾截断爆音。
pub fn fade_tail_i16(samples: &mut [i16], sample_rate: u32, fade_ms: u32) {
    if samples.is_empty() || sample_rate == 0 || fade_ms == 0 {
        return;
    }
    let fade_len = ((u64::from(sample_rate) * u64::from(fade_ms)) / 1000) as usize;
    let n = fade_len.min(samples.len());
    if n <= 1 {
        return;
    }
    let start = samples.len() - n;
    let denom = n as i64;
    for (i, sample) in samples[start..].iter_mut().enumerate() {
        let remain = (n - 1 - i) as i64;
        *sample = ((i64::from(*sample) * remain) / denom) as i16;
    }
}

/// 裁剪句尾超过 `trigger_ms` 的冗余静音，保留 `keep_ms` 自然停顿气口（全静音切片保持原样）。
pub fn trim_trailing_silence_i16(
    samples: &mut Vec<i16>,
    sample_rate: u32,
    keep_ms: u32,
    trigger_ms: u32,
) {
    if samples.is_empty() || sample_rate == 0 {
        return;
    }
    let Some(last_active) = samples
        .iter()
        .rposition(|&s| s.saturating_abs() > SILENCE_SAMPLE_THRESHOLD)
    else {
        return;
    };
    let trailing_silent = samples.len() - (last_active + 1);
    let trigger_samples = ((u64::from(sample_rate) * u64::from(trigger_ms)) / 1000) as usize;
    let keep_samples = ((u64::from(sample_rate) * u64::from(keep_ms)) / 1000) as usize;
    if trailing_silent > trigger_samples && keep_samples < trailing_silent {
        samples.truncate(last_active + 1 + keep_samples);
    }
}

/// 统计切片尾部的连续静音样本数（全静音切片返回总长度，尾样本有声返回 0）。
pub fn trailing_silence_samples(samples: &[i16]) -> usize {
    match samples
        .iter()
        .rposition(|&s| s.saturating_abs() > SILENCE_SAMPLE_THRESHOLD)
    {
        Some(last_active) => samples.len() - (last_active + 1),
        None => samples.len(),
    }
}

/// 对下行 PCM 施加平滑拐点软限幅（`<= ±20000` 逐位无损直通，超幅峰值平滑收敛至约 `-2.6 dBFS`），
/// 消除有损 Opus 重构超调与小智设备 100% 满音量下的削波破音。
pub fn soft_limit_i16(samples: &mut [i16]) {
    for sample in samples {
        let raw = i32::from(*sample);
        let mag = raw.abs();
        if mag <= SOFT_LIMIT_KNEE_I16 {
            continue;
        }
        let excess = mag - SOFT_LIMIT_KNEE_I16;
        let compressed = SOFT_LIMIT_KNEE_I16
            + (SOFT_LIMIT_HEADROOM_I16 * excess) / (excess + SOFT_LIMIT_HEADROOM_I16);
        *sample = if raw < 0 { -compressed } else { compressed } as i16;
    }
}
/// 测试用的合成信号（音调、静音、确定性的伪随机噪声）。
#[cfg(test)]
pub(crate) mod test_signal {
    pub fn tone(rate: u32, hz: f64, ms: u32, amplitude: f64) -> Vec<i16> {
        let count = rate as usize * ms as usize / 1000;
        (0..count)
            .map(|i| {
                ((i as f64 / rate as f64 * hz * std::f64::consts::TAU).sin() * amplitude) as i16
            })
            .collect()
    }

    /// 确定性的“类语音”信号：基频在 100–200 Hz 起伏的声门脉冲串，经 700 / 1220 / 2600 Hz 三个共振峰，
    /// 每秒 4 个音节的包络，峰值 12000。能让 Opus 走语音（SILK / 混合）编码路径，纯音调走不到。
    /// 编解码兼容性夹具 `testdata/vowel16k_libopus_voip.pkts` 由同一算法生成。
    pub fn vowel(rate: u32, ms: u32) -> Vec<i16> {
        let count = rate as usize * ms as usize / 1000;
        let rate_f = f64::from(rate);
        let mut coefs = Vec::new();
        for (f, bw) in [(700.0, 110.0), (1220.0, 120.0), (2600.0, 160.0)] {
            let r = (-std::f64::consts::PI * bw / rate_f).exp();
            let theta = std::f64::consts::TAU * f / rate_f;
            coefs.push((2.0 * r * theta.cos(), -r * r));
        }
        let mut state = vec![[0.0f64; 2]; coefs.len()];
        let mut phase = 0.0;
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let t = i as f64 / rate_f;
            phase += (150.0 + 50.0 * (std::f64::consts::TAU * 1.3 * t).sin()) / rate_f;
            let mut y = if phase >= 1.0 {
                phase -= 1.0;
                1.0
            } else {
                0.0
            };
            for (k, (a1, a2)) in coefs.iter().enumerate() {
                let v = y + a1 * state[k][0] + a2 * state[k][1];
                state[k][1] = state[k][0];
                state[k][0] = v;
                y = v;
            }
            let envelope = (std::f64::consts::PI * ((t * 4.0) % 1.0))
                .sin()
                .max(0.0)
                .powf(0.6);
            out.push(y * envelope);
        }
        let peak = out.iter().fold(0.0f64, |m, v| m.max(v.abs())).max(1e-9);
        out.iter().map(|v| (v / peak * 12000.0) as i16).collect()
    }

    pub fn silence(rate: u32, ms: u32) -> Vec<i16> {
        vec![0; rate as usize * ms as usize / 1000]
    }

    /// 均匀分布噪声，RMS 约为 `level`。
    pub fn noise(rate: u32, ms: u32, level: f64, seed: u64) -> Vec<i16> {
        let count = rate as usize * ms as usize / 1000;
        let mut state = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let peak = level * 3f64.sqrt();
        (0..count)
            .map(|_| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let unit = (state >> 11) as f64 / (1u64 << 53) as f64;
                ((unit * 2.0 - 1.0) * peak) as i16
            })
            .collect()
    }

    pub fn rms(samples: &[i16]) -> f64 {
        (samples
            .iter()
            .map(|&value| (value as f64) * (value as f64))
            .sum::<f64>()
            / samples.len().max(1) as f64)
            .sqrt()
    }
}

#[cfg(test)]
mod boundary_tests {
    use super::test_signal::{silence, tone};
    use super::*;

    #[test]
    fn boundary_fade_and_trailing_silence_trim_smooth_edges_without_touching_active_tones() {
        assert_eq!(clause_silence_bounds_ms("三毫米椴木刻字，"), (140, 220));
        assert_eq!(clause_silence_bounds_ms("先确认对焦；"), (200, 280));
        assert_eq!(clause_silence_bounds_ms("把握较大。"), (250, 340));
        assert_eq!(clause_silence_bounds_ms("“必要时走两遍。”"), (250, 340));
        let rate = 16_000;
        // 1. 纯正弦音调无尾部静音，长度保持不变，首尾采样点平滑归零
        let mut active = tone(rate, 440.0, 300, 6000.0);
        active[0] = 5000;
        *active.last_mut().unwrap() = -5000;
        let orig_len = active.len();
        trim_trailing_silence_i16(
            &mut active,
            rate,
            TRAILING_SILENCE_KEEP_MS,
            TRAILING_SILENCE_TRIGGER_MS,
        );
        assert_eq!(active.len(), orig_len, "无尾部冗余静音时不改变样本数");
        fade_head_i16(&mut active, rate, BOUNDARY_FADE_MS);
        fade_tail_i16(&mut active, rate, BOUNDARY_FADE_MS);
        assert_eq!(active[0], 0, "句首第一个样本平滑归零");
        assert_eq!(*active.last().unwrap(), 0, "句尾最后一个样本平滑归零");

        // 2. 句尾带 300ms 冗余静音时，自动裁剪至 60ms 自然气口
        let mut padded = tone(rate, 440.0, 200, 6000.0);
        padded.extend(silence(rate, 300));
        trim_trailing_silence_i16(
            &mut padded,
            rate,
            TRAILING_SILENCE_KEEP_MS,
            TRAILING_SILENCE_TRIGGER_MS,
        );
        // 200ms 语音 + 60ms 保留气口 ≈ 260ms (4160 样本)
        let expected_max = (rate as usize * 265) / 1000;
        let expected_min = (rate as usize * 250) / 1000;
        assert!(
            (expected_min..=expected_max).contains(&padded.len()),
            "裁剪后长度应约为 260ms，实际 {} 样本",
            padded.len()
        );
    }

    #[test]
    fn soft_limit_preserves_normal_speech_and_smoothly_caps_full_scale_peaks() {
        let mut samples = vec![
            0i16, 8_000, -19_999, 20_000, -20_000, 26_500, 32_767, -32_768,
        ];
        soft_limit_i16(&mut samples);
        assert_eq!(&samples[..5], &[0, 8_000, -19_999, 20_000, -20_000]);
        assert!(
            samples[5] > 20_000 && samples[5] < samples[6],
            "超拐点区间保持严格单调无平顶削波: {:?}",
            &samples[5..]
        );
        assert!(
            samples[6] <= 24_500 && samples[7] >= -24_500,
            "满幅峰值收敛至约 -2.6 dBFS 留足 Opus 重构余量: {:?}",
            &samples[6..]
        );
        assert_eq!(trailing_silence_samples(&[100, 0, -12, 24]), 3);
        assert_eq!(trailing_silence_samples(&[0, -10, 5]), 3);
        assert_eq!(trailing_silence_samples(&[0, 500]), 0);
    }

    #[test]
    fn utterance_loudness_separates_far_field_from_padded_quiet_speech() {
        let rate = 16_000;
        assert_eq!(utterance_loudness(&[], rate), None);
        assert_eq!(utterance_loudness(&vec![0i16; 1600], rate), None);

        // 1. 极低电平远场（类似真机 T8/T4：peak ≈ 0.030，最大 60ms 帧 RMS ≈ 0.011）
        let mut ultra_faint = silence(rate, 400);
        ultra_faint.extend(tone(rate, 300.0, 120, 500.0));
        let u = utterance_loudness(&ultra_faint, rate).unwrap();
        assert!(u.is_ultra_faint_far_field(), "{u:?}");
        assert!(u.is_weak_far_field(), "{u:?}");

        // 2. 偏弱远场（peak ≈ 0.067，短突发有声使最大 60ms 帧 RMS ≈ 0.024）
        let mut weak = silence(rate, 400);
        weak.extend(tone(rate, 300.0, 20, 2200.0));
        weak.extend(silence(rate, 400));
        let w = utterance_loudness(&weak, rate).unwrap();
        assert!(!w.is_ultra_faint_far_field(), "{w:?}");
        assert!(w.is_weak_far_field(), "{w:?}");

        // 3. 带 1 秒前导静音与尾静音的正常轻声（如真机 T1“你好”，peak ≈ 0.107）：
        //    整段 RMS 被静音摊薄，但按 60ms 滑窗与峰值都不会被误判为远场
        let mut quiet_near = silence(rate, 1000);
        quiet_near.extend(tone(rate, 300.0, 240, 3500.0));
        quiet_near.extend(silence(rate, 600));
        let q = utterance_loudness(&quiet_near, rate).unwrap();
        assert!(!q.is_ultra_faint_far_field(), "{q:?}");
        assert!(!q.is_weak_far_field(), "{q:?}");
        assert!(pcm_peak_frame_level(&quiet_near, rate) > 0);
    }

    #[test]
    fn ultra_faint_threshold_only_drops_lower_for_quiet_microphones() {
        let level = UtteranceLoudness {
            peak: 0.030,
            max_frame_rms: 0.011,
        };
        assert!(level.is_ultra_faint_far_field_for(None));
        assert!(
            level.is_ultra_faint_far_field_for(Some(0.5)),
            "正常近场参考不抬高阈值"
        );
        // 用户本人说话峰值只有 0.1：阈值减半到 0.0225，这句交给大模型判断而不是直接丢
        assert!(!level.is_ultra_faint_far_field_for(Some(0.1)));
        // 下调有下限：参考再小也只降到 1/4
        let floor = UtteranceLoudness {
            peak: 0.010,
            max_frame_rms: 0.004,
        };
        assert!(floor.is_ultra_faint_far_field_for(Some(0.001)));
        assert!(level.is_ultra_faint_far_field_for(Some(f32::NAN)));
    }
}
