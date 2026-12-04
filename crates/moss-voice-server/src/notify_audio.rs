//! n163 常连待机语音通知（官方固件 `notify`，2026-11-29 用户决定“帮我全部完成一下吧”）。
//!
//! 官方固件 `docs/notify.md`（提交 bb9122ab，2026-08-21，v2.5.0 起带）：设备待机时收到
//! `{"type":"notify","audio_url":…,"subtitles":[{start_ms,text}]}` 就单向播放一段单声道 Ogg Opus，
//! 不开麦、不进对话、没有回执，设备忙时直接忽略；音频按 HTTP 流式读，不跟随重定向。
//!
//! MOSS 用它让常连模式下待机的小智把计时提醒、加工结束直接说出来（原先只能发屏幕提示）：
//! 后台合成 → 本模块打成 Ogg Opus 暂存在内存（随机令牌、只对一台设备、2 分钟过期）→
//! 会话确认设备仍待机后下发 `notify`；设备 8 秒内没来取音频就改发原来的屏幕提示。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use moss_xiaozhi_proto::NotifySubtitle;

use crate::audio::{OpusEncoder, Resampler, supported_rate};

/// 支持 `notify` 的最低官方固件版本（v2.4.2 还没有 `docs/notify.md`，v2.5.0 起有）。
pub const NOTIFY_MIN_FIRMWARE: &str = "2.5.0";
/// 暂存音频的有效期。
pub const NOTIFY_TTL: Duration = Duration::from_secs(120);
/// 下发 `notify` 后等设备来取音频的时间；超时改发屏幕提示。
#[cfg(not(test))]
pub const NOTIFY_FETCH_GRACE: Duration = Duration::from_secs(8);
#[cfg(test)]
pub const NOTIFY_FETCH_GRACE: Duration = Duration::from_millis(400);
/// 后台合成一句通知的最长时间（慢电脑上的本地合成也给够）。
pub const NOTIFY_SYNTH_TIMEOUT: Duration = Duration::from_secs(30);
/// 单段通知音频上限（约 10 分钟语音，远大于一句提醒）。
const MAX_NOTIFY_BYTES: usize = 2 * 1024 * 1024;
/// 每包时长与 Ogg 流序列号。
const FRAME_MS: u32 = 60;
const STREAM_SERIAL: u32 = 0x4D4F_5353; // "MOSS"
/// 字幕最多几条、每条最多多少字。
const MAX_SUBTITLES: usize = 8;
const MAX_SUBTITLE_CHARS: usize = 60;

/// 固件版本是否支持 `notify`：按数字段比较，至少 2.5.0；读不到版本或不含数字时按不支持处理（不猜）。
pub fn firmware_supports_notify(version: &str) -> bool {
    version.chars().any(|c| c.is_ascii_digit())
        && !moss_xiaozhi_proto::is_newer_version(NOTIFY_MIN_FIRMWARE, version)
}

/// Ogg 页校验（多项式 0x04C11DB7、初值 0、不反射、不取反，RFC 3533）。
fn ogg_crc(bytes: &[u8]) -> u32 {
    let mut crc = 0u32;
    for byte in bytes {
        crc ^= u32::from(*byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// 写一个只装一个包的 Ogg 页。
fn push_page(out: &mut Vec<u8>, packet: &[u8], header_type: u8, granule: u64, sequence: u32) {
    let start = out.len();
    out.extend_from_slice(b"OggS");
    out.push(0);
    out.push(header_type);
    out.extend_from_slice(&granule.to_le_bytes());
    out.extend_from_slice(&STREAM_SERIAL.to_le_bytes());
    out.extend_from_slice(&sequence.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    let full = packet.len() / 255;
    out.push((full + 1) as u8);
    out.extend(std::iter::repeat_n(255u8, full));
    out.push((packet.len() % 255) as u8);
    out.extend_from_slice(packet);
    let crc = ogg_crc(&out[start..]);
    out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
}

/// 把单声道 PCM 编成固件能播的 Ogg Opus（RFC 7845：OpusHead、OpusTags、每页一个 60 ms 包，末页带 EOS）。
/// 采样率不是 Opus 支持的档位时先重采样到 24 kHz。
pub fn ogg_opus(samples: &[i16], sample_rate: u32) -> Result<Vec<u8>, String> {
    if samples.is_empty() {
        return Err("没有可播的声音".into());
    }
    let (pcm, rate) = if supported_rate(sample_rate) {
        (samples.to_vec(), sample_rate)
    } else {
        (Resampler::new(sample_rate, 24_000).process(samples), 24_000)
    };
    let mut encoder = OpusEncoder::new(rate, FRAME_MS)?;
    // granule 一律按 48 kHz 计（RFC 7845 §4）
    let scale = 48_000 / u64::from(rate);
    let pre_skip = u64::try_from(encoder.lookahead()).unwrap_or(0) * scale;
    let mut out = Vec::with_capacity(pcm.len() / 4 + 256);
    let mut head = Vec::with_capacity(19);
    head.extend_from_slice(b"OpusHead");
    head.push(1);
    head.push(1);
    head.extend_from_slice(&(pre_skip as u16).to_le_bytes());
    head.extend_from_slice(&rate.to_le_bytes());
    head.extend_from_slice(&0i16.to_le_bytes());
    head.push(0);
    push_page(&mut out, &head, 0x02, 0, 0);
    let vendor = b"MOSS";
    let mut tags = Vec::with_capacity(20);
    tags.extend_from_slice(b"OpusTags");
    tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    tags.extend_from_slice(vendor);
    tags.extend_from_slice(&0u32.to_le_bytes());
    push_page(&mut out, &tags, 0, 0, 1);
    let frame = encoder.frame();
    let chunks: Vec<&[i16]> = pcm.chunks(frame).collect();
    let mut played = 0u64;
    for (index, chunk) in chunks.iter().enumerate() {
        let packet = encoder.encode(chunk)?;
        played += chunk.len() as u64 * scale;
        let last = index + 1 == chunks.len();
        // 末页 granule 只算真实样本，解码端据此去掉补零
        push_page(
            &mut out,
            &packet,
            if last { 0x04 } else { 0 },
            pre_skip + played,
            index as u32 + 2,
        );
        if out.len() > MAX_NOTIFY_BYTES {
            return Err("通知语音太长".into());
        }
    }
    Ok(out)
}

/// 按句号、问号、感叹号、分号与换行把通知拆成字幕，起始时间按字数占总时长的比例估算。
pub fn subtitles_for(speech: &str, duration_ms: u64) -> Vec<NotifySubtitle> {
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    for ch in speech.chars() {
        if ch == '\n' || ch == '\r' {
            if !current.trim().is_empty() {
                parts.push(std::mem::take(&mut current));
            }
            current.clear();
            continue;
        }
        current.push(ch);
        if matches!(ch, '。' | '！' | '？' | '；' | '!' | '?' | ';') {
            parts.push(std::mem::take(&mut current));
        }
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    if parts.len() > MAX_SUBTITLES {
        let tail = parts.split_off(MAX_SUBTITLES - 1).concat();
        parts.push(tail);
    }
    let total: usize = parts
        .iter()
        .map(|p| p.chars().count())
        .sum::<usize>()
        .max(1);
    let mut before = 0usize;
    parts
        .into_iter()
        .map(|part| {
            let start_ms = duration_ms * before as u64 / total as u64;
            before += part.chars().count();
            NotifySubtitle {
                start_ms,
                text: part.trim().chars().take(MAX_SUBTITLE_CHARS).collect(),
            }
        })
        .filter(|s| !s.text.is_empty())
        .collect()
}

struct Staged {
    device_id: String,
    bytes: std::sync::Arc<Vec<u8>>,
    expires: Instant,
    fetched: bool,
}

/// 服务端内存里待设备来取的通知音频：令牌随机、只对一台设备、2 分钟过期；同一台设备新通知顶掉旧的。
#[derive(Default)]
pub struct NotifyStore {
    staged: Mutex<HashMap<String, Staged>>,
}

impl NotifyStore {
    pub fn stage(&self, device_id: &str, bytes: Vec<u8>) -> Result<String, String> {
        let mut raw = [0u8; 16];
        getrandom::fill(&mut raw).map_err(|_| "无法生成下载令牌".to_owned())?;
        let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let mut map = self
            .staged
            .lock()
            .map_err(|_| "通知音频表锁失败".to_owned())?;
        let now = Instant::now();
        // 同一台设备新通知顶掉还没取的旧音频；已取过的留到过期，旧通知据此确认设备已收下（n211）
        map.retain(|_, s| s.expires > now && (s.device_id != device_id || s.fetched));
        map.insert(
            token.clone(),
            Staged {
                device_id: device_id.to_owned(),
                bytes: std::sync::Arc::new(bytes),
                expires: now + NOTIFY_TTL,
                fetched: false,
            },
        );
        Ok(token)
    }

    /// 按令牌取音频并记为已取：返回 (设备编号, 内容)。
    pub fn fetch(&self, token: &str) -> Option<(String, std::sync::Arc<Vec<u8>>)> {
        if !crate::firmware::token_ok(token) {
            return None;
        }
        let mut map = self.staged.lock().ok()?;
        let staged = map.get_mut(token).filter(|s| s.expires > Instant::now())?;
        staged.fetched = true;
        Some((staged.device_id.clone(), staged.bytes.clone()))
    }

    /// 设备是否来取过这段音频（`notify` 没有回执，取音频就是设备收下了通知的唯一证据）。
    pub fn was_fetched(&self, token: &str) -> bool {
        self.staged
            .lock()
            .ok()
            .and_then(|map| map.get(token).map(|s| s.fetched))
            .unwrap_or(false)
    }
}

pub(crate) fn router(shared: std::sync::Arc<crate::Shared>) -> axum::Router {
    use axum::extract::{ConnectInfo, Path, State};
    use axum::http::{StatusCode, header};
    use axum::response::IntoResponse;

    async fn download(
        State(shared): State<std::sync::Arc<crate::Shared>>,
        ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
        Path(file): Path<String>,
    ) -> axum::response::Response {
        let token = file.strip_suffix(".ogg").unwrap_or(&file);
        match shared.notify_store.fetch(token) {
            Some((device, bytes)) => {
                shared.state.event(crate::EventRecord::info(
                    crate::DiagCategory::Device,
                    format!(
                        "待机语音通知：设备 {device}（{}）来取音频 {} 字节",
                        peer.ip(),
                        bytes.len()
                    ),
                ));
                (
                    [
                        (header::CONTENT_TYPE, "audio/ogg".to_owned()),
                        (header::CONTENT_LENGTH, bytes.len().to_string()),
                        (header::CACHE_CONTROL, "no-store".to_owned()),
                    ],
                    bytes.as_ref().clone(),
                )
                    .into_response()
            }
            None => StatusCode::NOT_FOUND.into_response(),
        }
    }

    axum::Router::new()
        .route("/xiaozhi/notify/{file}", axum::routing::get(download))
        .with_state(shared)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::OpusDecoder;
    use crate::audio::test_signal::tone;

    /// 按 RFC 3533 逐页拆开：校验魔数、版本、CRC、分段表，返回 (头类型, granule, 页序号, 包)。
    fn pages(bytes: &[u8]) -> Vec<(u8, u64, u32, Vec<u8>)> {
        let mut at = 0;
        let mut out = Vec::new();
        while at < bytes.len() {
            assert_eq!(&bytes[at..at + 4], b"OggS");
            assert_eq!(bytes[at + 4], 0, "版本 0");
            let header_type = bytes[at + 5];
            let granule = u64::from_le_bytes(bytes[at + 6..at + 14].try_into().unwrap());
            assert_eq!(
                u32::from_le_bytes(bytes[at + 14..at + 18].try_into().unwrap()),
                STREAM_SERIAL
            );
            let sequence = u32::from_le_bytes(bytes[at + 18..at + 22].try_into().unwrap());
            let stored = u32::from_le_bytes(bytes[at + 22..at + 26].try_into().unwrap());
            let segments = bytes[at + 26] as usize;
            let lacing = &bytes[at + 27..at + 27 + segments];
            let len: usize = lacing.iter().map(|b| *b as usize).sum();
            let end = at + 27 + segments + len;
            let mut copy = bytes[at..end].to_vec();
            copy[22..26].fill(0);
            assert_eq!(ogg_crc(&copy), stored, "第 {sequence} 页 CRC");
            out.push((
                header_type,
                granule,
                sequence,
                bytes[at + 27 + segments..end].to_vec(),
            ));
            at = end;
        }
        out
    }

    #[test]
    fn n163_ogg_crc_matches_the_rfc3533_reference_value() {
        // 标准 CRC-32/MPEG-2 不取反版本（Ogg 用的那种）对 "123456789" 的结果
        assert_eq!(ogg_crc(b"123456789"), 0x89A1_897F);
    }

    #[test]
    fn n163_ogg_opus_has_valid_headers_and_decodes_back_to_the_same_length() {
        let rate = 24_000;
        let input = tone(rate, 440.0, 1_000, 8000.0);
        let ogg = ogg_opus(&input, rate).unwrap();
        let pages = pages(&ogg);
        assert_eq!(pages[0].0, 0x02, "首页带 BOS");
        assert!(pages[0].3.starts_with(b"OpusHead"));
        assert_eq!(pages[0].3[9], 1, "单声道");
        let pre_skip = u16::from_le_bytes(pages[0].3[10..12].try_into().unwrap()) as u64;
        assert_eq!(
            u32::from_le_bytes(pages[0].3[12..16].try_into().unwrap()),
            rate
        );
        assert!(pages[1].3.starts_with(b"OpusTags"));
        let audio = &pages[2..];
        assert_eq!(audio.len(), 17, "1 秒 = 17 个 60 ms 包（最后一包补零）");
        assert!(audio[..audio.len() - 1].iter().all(|p| p.0 == 0));
        assert_eq!(audio.last().unwrap().0, 0x04, "末页带 EOS");
        assert_eq!(
            audio.last().unwrap().1,
            pre_skip + 48_000,
            "末页 granule = 预跳 + 48 kHz 下的真实样本数"
        );
        assert!(
            pages.iter().enumerate().all(|(i, p)| p.2 == i as u32),
            "页序号连续"
        );
        let mut decoder = OpusDecoder::new(rate).unwrap();
        let decoded: usize = audio
            .iter()
            .map(|p| decoder.decode(&p.3).unwrap().len())
            .sum();
        assert_eq!(decoded, 17 * 1_440, "每包 60 ms");
    }

    #[test]
    fn n163_unsupported_sample_rates_are_resampled_and_silence_is_rejected() {
        let ogg = ogg_opus(&tone(22_050, 440.0, 300, 8000.0), 22_050).unwrap();
        let head = &pages(&ogg)[0].3;
        assert_eq!(u32::from_le_bytes(head[12..16].try_into().unwrap()), 24_000);
        assert!(ogg_opus(&[], 24_000).is_err());
    }

    #[test]
    fn n163_only_firmware_from_2_5_0_gets_notify() {
        for (version, ok) in [
            ("2.5.0", true),
            ("2.6.0", true),
            ("v2.5.2", true),
            ("3.0", true),
            ("2.4.2", false),
            ("2.0.2", false),
            ("", false),
            ("moss-dev", false),
        ] {
            assert_eq!(firmware_supports_notify(version), ok, "{version}");
        }
    }

    #[test]
    fn n163_subtitles_follow_sentences_and_spread_over_the_duration() {
        let subs = subtitles_for("提醒：检查木料。然后关掉风扇！", 3_000);
        assert_eq!(subs.len(), 2);
        assert_eq!(subs[0].start_ms, 0);
        assert_eq!(subs[0].text, "提醒：检查木料。");
        assert_eq!(subs[1].text, "然后关掉风扇！");
        assert!(subs[1].start_ms > 1_000 && subs[1].start_ms < 2_000);
        let many = subtitles_for(&"好。".repeat(20), 10_000);
        assert_eq!(many.len(), MAX_SUBTITLES, "太多句时合并到最后一条");
        assert!(subtitles_for("  ", 1_000).is_empty());
    }

    #[test]
    fn n163_store_is_per_device_and_records_the_fetch() {
        let store = NotifyStore::default();
        let first = store.stage("d1", vec![1]).unwrap();
        let second = store.stage("d1", vec![2]).unwrap();
        assert!(store.fetch(&first).is_none(), "同一台设备新通知顶掉旧的");
        assert!(!store.was_fetched(&second));
        let (device, bytes) = store.fetch(&second).unwrap();
        assert_eq!((device.as_str(), bytes.as_slice()), ("d1", &[2u8][..]));
        assert!(store.was_fetched(&second));
        assert!(store.fetch("not-a-token").is_none());
        // 已取过的通知不被下一条顶掉：旧通知仍能确认设备收下了，不会误判没收到再补发
        let third = store.stage("d1", vec![3]).unwrap();
        assert!(store.was_fetched(&second));
        assert!(!store.was_fetched(&third));
        let fourth = store.stage("d1", vec![4]).unwrap();
        assert!(store.fetch(&third).is_none(), "未取的仍被顶掉");
        assert!(store.was_fetched(&second));
        assert!(store.fetch(&fourth).is_some());
    }
}
