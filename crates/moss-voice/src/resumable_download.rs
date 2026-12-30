//! 可续传的校验下载：受管模型工具链、源码文件与大体积权重共用。
//!
//! 断流后保留 `.part`，下次用 HTTP `Range` 从断点接着下，
//! 服务端不支持 `Range`（返回 200）时才从头重来；完成后核对大小与 SHA-256，通过才改名为目标文件，
//! 所以目标文件名存在即表示已校验。
//!
//! 作用范围区分：
//! - [`fetch_resumable`]：按调用方给定顺序依次尝试候选地址，不发测速探针、不因低速切源（供 `uv`、Python、
//!   IndexTTS 源码归档包与 GPT-SoVITS 源码小文件使用，避免在 `codeload.github.com` 等不支持 `Range` 的源上误切源）。
//! - [`fetch_resumable_adaptive`]：仅供受管模型权重下载显式调用；且仅当文件达到 `4 MiB`（[`PROBE_MIN_FILE_BYTES`]）
//!   并存在多个候选源时，才并发发微探针测速排序，并在后续仍有测速明显更快的候选源时启用低速切源续传。

use std::{
    cell::Cell,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};

use crate::local_models::{hex, is_loopback_test_base, safe_model_redirect_policy};

/// 同一地址最多尝试的次数（含从断点续传）。
const ATTEMPTS_PER_URL: usize = 4;

/// 空内容的 SHA-256。
const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// 达到该体积且存在多个候选源时，先并发发一段微探针实测吞吐并按快慢排序（4 MiB）。
const PROBE_MIN_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// 微探针读取样本上限（256 KiB，足以跨过 308/302 重定向测出真实数据流速率）。
const PROBE_SAMPLE_BYTES: u64 = 256 * 1024;
/// 微探针单轮耗时预算（慢源到点即按已收字节结算，不拖慢启动）。
const PROBE_BUDGET: Duration = Duration::from_millis(2000);
/// 仍存在测速明显更快的候选镜像时，单源持续低于该速率（64 KiB/s）则主动切源续传。
const SLOW_SWITCH_MIN_BPS: u64 = 64 * 1024;
/// 低速切源要求后续候选源测得吞吐率至少达到当前窗口均速的倍数。
const SLOW_SWITCH_SPEEDUP_FACTOR: u64 = 2;
/// 低速熔断统计窗口（15 秒）。
const SLOW_SWITCH_WINDOW: Duration = Duration::from_secs(15);
/// 距文件末尾不足该字节数时不再因低速切源（512 KiB）。
const SLOW_SWITCH_TAIL_GRACE_BYTES: u64 = 512 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
struct RankedUrl {
    url: String,
    probe_bps: Option<u64>,
}

#[derive(Clone, Copy)]
struct SpeedPolicy {
    enabled: bool,
    min_bps: u64,
    window: Duration,
    tail_grace_bytes: u64,
    retry_backoff: Duration,
}

impl Default for SpeedPolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            min_bps: SLOW_SWITCH_MIN_BPS,
            window: SLOW_SWITCH_WINDOW,
            tail_grace_bytes: SLOW_SWITCH_TAIL_GRACE_BYTES,
            retry_backoff: Duration::from_millis(500),
        }
    }
}

impl SpeedPolicy {
    fn should_switch_on_slow(self, current_bps: u64, best_fallback_bps: Option<u64>) -> bool {
        self.enabled
            && current_bps < self.min_bps
            && best_fallback_bps.is_some_and(|fallback| {
                fallback
                    >= current_bps
                        .saturating_mul(SLOW_SWITCH_SPEEDUP_FACTOR)
                        .max(1)
            })
    }
}

fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().map(|n| n.to_owned()).unwrap_or_default();
    name.push(".part");
    dest.with_file_name(name)
}

/// 已落盘的 `.part` 字节数，供进度统计（目标文件已完成时按完成算）。
pub(crate) fn downloaded_bytes(dest: &Path, size: u64) -> u64 {
    if dest
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() == size)
    {
        return size;
    }
    part_path(dest)
        .metadata()
        .map(|m| m.len().min(size))
        .unwrap_or(0)
}

fn hash_file(path: &Path, cancel: &AtomicBool) -> Result<(String, u64), String> {
    let mut file = fs::File::open(path).map_err(|e| format!("读取已下载文件失败：{e}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err("已取消".into());
        }
        let read = file
            .read(&mut buffer)
            .map_err(|e| format!("读取已下载文件失败：{e}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        total += read as u64;
    }
    Ok((hex(&hasher.finalize()), total))
}

enum Attempt {
    Done,
    /// 当前源持续低速且后续仍有测速明显更快的镜像：保留已落盘 `.part` 直接切下一个候选源续传。
    Slow(String),
    /// 传输中断或服务端暂时不可用：保留 `.part` 后重试。
    Retry(String),
    /// 这个地址不可用（404 / 重定向被拒 / 不支持续传等）：换下一个地址。
    Skip(String),
}

fn rank_urls_with_probe<F>(urls: &[String], probe: F) -> Vec<RankedUrl>
where
    F: Fn(&str) -> Option<u64> + Sync,
{
    let probe = &probe;
    let mut scores: Vec<(usize, Option<u64>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = urls
            .iter()
            .enumerate()
            .map(|(idx, url)| (idx, scope.spawn(move || probe(url))))
            .collect();
        handles
            .into_iter()
            .map(|(idx, handle)| (idx, handle.join().ok().flatten()))
            .collect()
    });
    scores.sort_by(|(idx_a, bps_a), (idx_b, bps_b)| match (bps_a, bps_b) {
        (Some(a), Some(b)) => b.cmp(a).then_with(|| idx_a.cmp(idx_b)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => idx_a.cmp(idx_b),
    });
    scores
        .into_iter()
        .map(|(idx, probe_bps)| RankedUrl {
            url: urls[idx].clone(),
            probe_bps,
        })
        .collect()
}

/// 并发实测各候选源前 `sample_bytes` 字节的真实吞吐率，将可达且更快的镜像排在前面并附带实测速率；
/// 探测失败或超时的候选源保持原有相对顺序排在后面作兜底。
fn probe_and_rank_urls(
    urls: &[String],
    expected_size: u64,
    sample_bytes: u64,
    budget: Duration,
    cancel: &AtomicBool,
) -> Vec<RankedUrl> {
    if urls.len() <= 1 || expected_size == 0 || cancel.load(Ordering::Acquire) {
        return urls
            .iter()
            .map(|url| RankedUrl {
                url: url.clone(),
                probe_bps: None,
            })
            .collect();
    }
    let probe_len = expected_size.min(sample_bytes).max(1);
    rank_urls_with_probe(urls, |url| {
        probe_url_bps(url, expected_size, probe_len, budget, cancel)
    })
}

#[cfg(test)]
fn rank_urls_by_speed(
    urls: &[String],
    expected_size: u64,
    sample_bytes: u64,
    budget: Duration,
    cancel: &AtomicBool,
) -> Vec<String> {
    probe_and_rank_urls(urls, expected_size, sample_bytes, budget, cancel)
        .into_iter()
        .map(|item| item.url)
        .collect()
}

fn is_io_timeout(error: &std::io::Error) -> bool {
    if error.kind() == std::io::ErrorKind::TimedOut {
        return true;
    }
    let mut cur: Option<&(dyn std::error::Error + 'static)> = error
        .get_ref()
        .map(|e| e as &(dyn std::error::Error + 'static))
        .or_else(|| std::error::Error::source(error));
    while let Some(err) = cur {
        if let Some(req_err) = err.downcast_ref::<reqwest::Error>()
            && req_err.is_timeout()
        {
            return true;
        }
        if let Some(io_err) = err.downcast_ref::<std::io::Error>()
            && io_err.kind() == std::io::ErrorKind::TimedOut
        {
            return true;
        }
        cur = err.source();
    }
    false
}

fn probe_url_bps(
    url: &str,
    expected_size: u64,
    probe_len: u64,
    budget: Duration,
    cancel: &AtomicBool,
) -> Option<u64> {
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    let io_timeout = budget
        .saturating_add(Duration::from_millis(250))
        .min(Duration::from_millis(2500));
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("moss/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(io_timeout)
        .timeout(io_timeout)
        .redirect(safe_model_redirect_policy(
            is_loopback_test_base(url),
            url.starts_with("https://"),
        ))
        .build()
        .ok()?;
    let started = Instant::now();
    let response = client
        .get(url)
        .header(reqwest::header::RANGE, format!("bytes=0-{}", probe_len - 1))
        .send()
        .ok()?;
    match response.status().as_u16() {
        206 => {
            let total_suffix = format!("/{expected_size}");
            let ok = response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("bytes 0-") && v.ends_with(&total_suffix));
            if !ok {
                return None;
            }
        }
        200 => {
            if response
                .content_length()
                .is_some_and(|len| len != expected_size)
            {
                return None;
            }
        }
        _ => return None,
    }
    let mut response = response;
    let mut buf = [0u8; 32 * 1024];
    let mut got = 0u64;
    while got < probe_len {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        if started.elapsed() >= budget {
            break;
        }
        let want = ((probe_len - got) as usize).min(buf.len());
        match response.read(&mut buf[..want]) {
            Ok(0) => {
                if got < probe_len {
                    return None;
                }
                break;
            }
            Ok(n) => got += n as u64,
            Err(error) if is_io_timeout(&error) || started.elapsed() >= budget => break,
            Err(_) => return None,
        }
    }
    if got == 0 {
        return None;
    }
    let micros = started.elapsed().as_micros().max(1);
    Some((((got as u128) * 1_000_000 / micros) as u64).max(1))
}

/// `resumed`：这一轮下载是否接在已有的 `.part` 之后（含上一次运行留下的、本轮内 206 续传的），哈希不符时据此决定要不要从头再来。
/// `wrote_part`：当前地址在本次调用中是否改写过 `.part`，错误中断换地址时据此决定要不要清理。
/// `preserve_part_on_200`：当前 `.part` 来自之前的低速切源，若候选源忽略 `Range` 回 200 则跳过该源而不截断已有进度。
#[allow(clippy::too_many_arguments)]
fn attempt(
    client: &reqwest::blocking::Client,
    url: &str,
    part: &Path,
    size: u64,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
    resumed: &Cell<bool>,
    wrote_part: &Cell<bool>,
    speed: SpeedPolicy,
    best_fallback_bps: Option<u64>,
    preserve_part_on_200: bool,
) -> Result<Attempt, String> {
    let have_file = part.metadata().ok();
    let mut have = have_file.as_ref().map(|m| m.len()).unwrap_or(0);
    if have > size {
        let _ = fs::remove_file(part);
        have = 0;
    }
    if have > 0 {
        resumed.set(true);
    }
    // 只有 `.part` 真的存在且长度够才算下完；缺文件时不能当作已完成（空文件另在 `fetch_resumable` 开头处理）
    if have == size && have_file.is_some() {
        return Ok(Attempt::Done);
    }
    let mut request = client.get(url);
    if have > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let response = match request.send() {
        Ok(response) => response,
        Err(error) if error.is_timeout() => return Ok(Attempt::Retry("连接超时".into())),
        Err(error) if error.is_redirect() => {
            return Ok(Attempt::Skip("下载地址的重定向被拒绝".into()));
        }
        Err(_) => return Ok(Attempt::Retry("无法连接下载地址".into())),
    };
    let status = response.status();
    let append = match status.as_u16() {
        206 => {
            let expected = format!("bytes {have}-");
            let total_suffix = format!("/{size}");
            let range_ok = response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| {
                    value.starts_with(&expected) && value.ends_with(&total_suffix)
                });
            if !range_ok {
                let _ = fs::remove_file(part);
                return Ok(Attempt::Retry("续传位置与服务端不一致".into()));
            }
            true
        }
        200 if have > 0 && preserve_part_on_200 => {
            return Ok(Attempt::Skip(
                "下载地址不支持断点续传，跳过以保留已下载进度".into(),
            ));
        }
        200 => false,
        416 => {
            let _ = fs::remove_file(part);
            return Ok(Attempt::Retry("续传位置无效，重新下载".into()));
        }
        429 | 500..=599 => {
            return Ok(Attempt::Retry(format!(
                "下载地址返回 HTTP {}",
                status.as_u16()
            )));
        }
        code => return Ok(Attempt::Skip(format!("下载地址返回 HTTP {code}"))),
    };
    let mut file = if append {
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(part)
            .map_err(|e| format!("写入失败：{e}"))?
    } else {
        let file = fs::File::create(part).map_err(|e| format!("写入失败：{e}"))?;
        wrote_part.set(true);
        file
    };
    let mut done = if append { have } else { 0 };
    let mut response = response;
    let mut buffer = vec![0u8; 256 * 1024];
    let mut window_started = Instant::now();
    let mut window_bytes = 0u64;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err("已取消".into());
        }
        let read = match response.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error)
                if is_io_timeout(&error) && speed.should_switch_on_slow(0, best_fallback_bps) =>
            {
                let _ = file.flush();
                return Ok(Attempt::Slow("当前源读取超时，自动切换镜像续传".into()));
            }
            Err(_) => return Ok(Attempt::Retry("下载中断".into())),
        };
        done += read as u64;
        window_bytes += read as u64;
        if done > size {
            drop(file);
            let _ = fs::remove_file(part);
            wrote_part.set(false);
            return Ok(Attempt::Skip("下载的文件比预期大".into()));
        }
        wrote_part.set(true);
        file.write_all(&buffer[..read])
            .map_err(|e| format!("写入失败（磁盘空间不足？）：{e}"))?;
        progress(done);
        if speed.enabled && size.saturating_sub(done) > speed.tail_grace_bytes {
            let elapsed = window_started.elapsed();
            if elapsed >= speed.window {
                let avg_bps = ((window_bytes as u128) * 1_000 / elapsed.as_millis().max(1)) as u64;
                if speed.should_switch_on_slow(avg_bps, best_fallback_bps) {
                    let _ = file.flush();
                    return Ok(Attempt::Slow(format!(
                        "当前源速度过慢（约 {} KB/s），自动切换镜像续传",
                        avg_bps / 1024
                    )));
                }
                window_started = Instant::now();
                window_bytes = 0;
            }
        }
    }
    file.flush().map_err(|e| format!("写入失败：{e}"))?;
    if done == size {
        Ok(Attempt::Done)
    } else {
        Ok(Attempt::Retry(format!(
            "下载不完整（{done} / {size} 字节）"
        )))
    }
}

/// 按调用方给定顺序依次尝试候选地址下载 `dest`（支持 `Range` 续传，最终核对大小与 SHA-256）。
/// 不发测速探针、不启用低速切源，供工具链压缩包、源码归档与小文件使用。
pub(crate) fn fetch_resumable(
    urls: &[String],
    expected_sha256: &str,
    expected_size: u64,
    dest: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
) -> Result<(), String> {
    fetch_resumable_with_policy(
        urls,
        expected_sha256,
        expected_size,
        dest,
        cancel,
        progress,
        false,
        SpeedPolicy::default(),
    )
}

/// 受管模型权重专用的多源自适应下载：仅当文件 `>= 4 MiB` 且存在多个候选源时，
/// 先并发测速排序，再在后续仍有测速明显更快的候选源时启用低速切源续传；其余文件退化为 [`fetch_resumable`]。
pub(crate) fn fetch_resumable_adaptive(
    urls: &[String],
    expected_sha256: &str,
    expected_size: u64,
    dest: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
) -> Result<(), String> {
    let adaptive = urls.len() > 1 && expected_size >= PROBE_MIN_FILE_BYTES;
    fetch_resumable_with_policy(
        urls,
        expected_sha256,
        expected_size,
        dest,
        cancel,
        progress,
        adaptive,
        SpeedPolicy {
            enabled: adaptive,
            ..SpeedPolicy::default()
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn fetch_resumable_with_policy(
    urls: &[String],
    expected_sha256: &str,
    expected_size: u64,
    dest: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
    probe_first: bool,
    base_speed: SpeedPolicy,
) -> Result<(), String> {
    let have_ready = part_path(dest)
        .metadata()
        .is_ok_and(|m| m.len() == expected_size);
    let ordered = if probe_first
        && expected_size > 0
        && !have_ready
        && !dest
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() == expected_size)
    {
        probe_and_rank_urls(
            urls,
            expected_size,
            PROBE_SAMPLE_BYTES,
            PROBE_BUDGET,
            cancel,
        )
    } else {
        urls.iter()
            .map(|url| RankedUrl {
                url: url.clone(),
                probe_bps: None,
            })
            .collect()
    };
    fetch_resumable_ranked(
        &ordered,
        expected_sha256,
        expected_size,
        dest,
        cancel,
        progress,
        base_speed,
    )
}

enum CandidateOutcome {
    Completed,
    SlowSwitch(String),
    Failed(String),
}

#[allow(clippy::too_many_arguments)]
fn try_candidate_url(
    url: &str,
    part: &Path,
    dest: &Path,
    expected_sha256: &str,
    expected_size: u64,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
    speed: SpeedPolicy,
    best_fallback_bps: Option<u64>,
    discard_part: &mut bool,
    part_from_slow_switch: &mut bool,
) -> Result<CandidateOutcome, String> {
    if *discard_part {
        // 上一个地址在本次调用中写过 `.part` 且因错误中断，可能是短的、错的或来自另一份内容，换地址不接着用
        let _ = fs::remove_file(part);
        *discard_part = false;
        *part_from_slow_switch = false;
    }
    let client = reqwest::blocking::Client::builder()
        // ModelScope 对没有 User-Agent 的请求直接返回 403
        .user_agent(concat!("moss/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        // 阻塞客户端按每次读取计时：断流 30 秒无数据才超时，不限制完整文件的下载时长
        .timeout(Duration::from_secs(30))
        .redirect(safe_model_redirect_policy(
            is_loopback_test_base(url),
            url.starts_with("https://"),
        ))
        .build()
        .map_err(|_| "无法创建网络客户端".to_owned())?;
    let mut last = String::from("没有可用的下载地址");
    // 哈希不符时，如果这一轮接在已有 `.part` 之后，就删掉从头重下一次；从头下的仍不符才换地址
    for pass in 0..2 {
        let resumed = Cell::new(false);
        let wrote_part = Cell::new(false);
        let mut finished = false;
        for round in 0..ATTEMPTS_PER_URL {
            if cancel.load(Ordering::Acquire) {
                return Err("已取消".into());
            }
            match attempt(
                &client,
                url,
                part,
                expected_size,
                cancel,
                progress,
                &resumed,
                &wrote_part,
                speed,
                best_fallback_bps,
                *part_from_slow_switch,
            )? {
                Attempt::Done => {
                    finished = true;
                    break;
                }
                Attempt::Slow(reason) => {
                    *discard_part = false;
                    *part_from_slow_switch = part.metadata().is_ok_and(|m| m.len() > 0);
                    return Ok(CandidateOutcome::SlowSwitch(reason));
                }
                Attempt::Retry(reason) => {
                    if !part.exists() {
                        *part_from_slow_switch = false;
                    }
                    last = reason;
                    std::thread::sleep(speed.retry_backoff.saturating_mul(round as u32 + 1));
                }
                Attempt::Skip(reason) => {
                    last = reason;
                    break;
                }
            }
        }
        if !finished {
            if wrote_part.get() {
                *discard_part = true;
                *part_from_slow_switch = false;
            }
            return Ok(CandidateOutcome::Failed(last));
        }
        let (digest, total) = hash_file(part, cancel)?;
        if total == expected_size && digest == expected_sha256 {
            fs::rename(part, dest).map_err(|e| format!("保存下载文件失败：{e}"))?;
            return Ok(CandidateOutcome::Completed);
        }
        let _ = fs::remove_file(part);
        *discard_part = false;
        *part_from_slow_switch = false;
        last = "SHA-256 校验不一致，文件已删除（可能被篡改或下载出错）".into();
        if pass == 0 && resumed.get() {
            continue;
        }
        return Ok(CandidateOutcome::Failed(last));
    }
    Ok(CandidateOutcome::Failed(last))
}

fn fetch_resumable_ranked(
    ordered: &[RankedUrl],
    expected_sha256: &str,
    expected_size: u64,
    dest: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
    base_speed: SpeedPolicy,
) -> Result<(), String> {
    if dest
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() == expected_size)
    {
        progress(expected_size);
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建下载目录失败：{e}"))?;
    }
    let part = part_path(dest);
    if expected_size == 0 {
        // 空文件没有内容可下载：不联网，核对空内容的哈希后直接建出空文件
        if expected_sha256 != EMPTY_SHA256 {
            return Err("清单里的空文件校验值不是空内容的 SHA-256".into());
        }
        fs::write(&part, b"").map_err(|e| format!("写入失败：{e}"))?;
        fs::rename(&part, dest).map_err(|e| format!("保存下载文件失败：{e}"))?;
        progress(0);
        return Ok(());
    }
    if cancel.load(Ordering::Acquire) {
        return Err("已取消".into());
    }
    let mut last = String::from("没有可用的下载地址");
    let mut discard_part = false;
    let mut part_from_slow_switch = false;
    let mut slow_urls: Vec<&str> = Vec::new();

    for (idx, candidate) in ordered.iter().enumerate() {
        let best_fallback_bps = ordered[idx + 1..]
            .iter()
            .filter_map(|item| item.probe_bps)
            .max();
        match try_candidate_url(
            &candidate.url,
            &part,
            dest,
            expected_sha256,
            expected_size,
            cancel,
            progress,
            base_speed,
            best_fallback_bps,
            &mut discard_part,
            &mut part_from_slow_switch,
        )? {
            CandidateOutcome::Completed => return Ok(()),
            CandidateOutcome::SlowSwitch(reason) => {
                last = reason;
                slow_urls.push(&candidate.url);
            }
            CandidateOutcome::Failed(reason) => {
                last = reason;
            }
        }
    }

    // 常规候选源全部试完仍未完成时，按测速排序把因低速切掉的源关闭低速熔断再试一遍，确保弱网下能慢慢下完。
    let no_cutoff = SpeedPolicy {
        enabled: false,
        ..base_speed
    };
    for url in slow_urls {
        match try_candidate_url(
            url,
            &part,
            dest,
            expected_sha256,
            expected_size,
            cancel,
            progress,
            no_cutoff,
            None,
            &mut discard_part,
            &mut part_from_slow_switch,
        )? {
            CandidateOutcome::Completed => return Ok(()),
            CandidateOutcome::SlowSwitch(reason) | CandidateOutcome::Failed(reason) => {
                last = reason;
            }
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        sync::{Arc, Mutex},
    };

    /// 本机小型 HTTP 服务：按 `Range` 返回 206；`cut` 指定第一次响应只发这么多字节就断开。
    fn serve(
        body: Vec<u8>,
        range_ok: bool,
        cut: Option<usize>,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/f.bin",
            listener.local_addr().unwrap().port()
        );
        let ranges = Arc::new(Mutex::new(Vec::new()));
        let seen = ranges.clone();
        std::thread::spawn(move || {
            let mut first = true;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut range = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        range = value.trim().trim_end_matches('-').parse::<usize>().ok();
                    }
                }
                seen.lock().unwrap().push(format!("{range:?}"));
                let (status, start) = match (range, range_ok) {
                    (Some(start), true) => ("206 Partial Content", start),
                    _ => ("200 OK", 0),
                };
                let payload = &body[start..];
                let mut head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
                    payload.len()
                );
                if start > 0 {
                    head.push_str(&format!(
                        "Content-Range: bytes {start}-{}/{}\r\n",
                        body.len() - 1,
                        body.len()
                    ));
                }
                head.push_str("\r\n");
                let _ = stream.write_all(head.as_bytes());
                let send = if first {
                    cut.unwrap_or(payload.len()).min(payload.len())
                } else {
                    payload.len()
                };
                first = false;
                let _ = stream.write_all(&payload[..send]);
                let _ = stream.flush();
            }
        });
        (url, ranges)
    }

    fn digest(body: &[u8]) -> String {
        hex(&Sha256::digest(body))
    }

    #[test]
    fn interrupted_download_resumes_from_the_saved_part_with_a_range_request() {
        let body: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let (url, ranges) = serve(body.clone(), true, Some(70_000));
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("sub").join("f.bin");
        fetch_resumable(
            &[url],
            &digest(&body),
            body.len() as u64,
            &dest,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body);
        assert!(!part_path(&dest).exists());
        let ranges = ranges.lock().unwrap();
        assert_eq!(ranges[0], "None");
        assert_eq!(ranges[1], "Some(70000)");
    }

    #[test]
    fn server_without_range_support_restarts_instead_of_corrupting() {
        let body: Vec<u8> = (0..150_000u32).map(|i| (i % 241) as u8).collect();
        let (url, _) = serve(body.clone(), false, Some(40_000));
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("f.bin");
        fetch_resumable(
            &[url],
            &digest(&body),
            body.len() as u64,
            &dest,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body);
    }

    #[test]
    fn wrong_hash_is_rejected_and_the_next_url_is_tried() {
        let good: Vec<u8> = vec![7u8; 4096];
        let bad: Vec<u8> = vec![9u8; 4096];
        let (bad_url, _) = serve(bad, true, None);
        let (good_url, _) = serve(good.clone(), true, None);
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("f.bin");
        fetch_resumable(
            &[bad_url.clone(), good_url],
            &digest(&good),
            good.len() as u64,
            &dest,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), good);
        let only_bad = temp.path().join("g.bin");
        let error = fetch_resumable(
            &[bad_url],
            &digest(&good),
            good.len() as u64,
            &only_bad,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap_err();
        assert!(error.contains("SHA-256"));
        assert!(!only_bad.exists() && !part_path(&only_bad).exists());
    }

    /// 只回 404 的本机服务。
    fn serve_not_found() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/f.bin",
            listener.local_addr().unwrap().port()
        );
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        url
    }

    #[test]
    fn empty_files_are_created_without_any_network_call() {
        // 源码清单里有 6 个空文件（如 `GPT_SoVITS/AR/__init__.py`）；不可达地址不能让整次安装失败
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("AR").join("__init__.py");
        let unreachable = "http://127.0.0.1:9/never".to_owned();
        fetch_resumable(
            &[unreachable.clone(), unreachable.clone()],
            &digest(b""),
            0,
            &dest,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap();
        assert_eq!(fs::metadata(&dest).unwrap().len(), 0);
        assert!(!part_path(&dest).exists());
        // 清单里的空文件校验值不是空内容的哈希时拒绝，而不是建出文件
        let other = temp.path().join("bad.py");
        let error = fetch_resumable(
            &[unreachable],
            &digest(b"x"),
            0,
            &other,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap_err();
        assert!(error.contains("SHA-256"));
        assert!(!other.exists());
    }

    #[test]
    fn hash_mismatch_after_resuming_retries_the_same_url_from_zero() {
        let body: Vec<u8> = (0..60_000u32).map(|i| (i % 239) as u8).collect();
        let (url, ranges) = serve(body.clone(), true, None);
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("f.bin");
        // 上次运行留下的坏 `.part`：接着它下载会得到错误内容
        fs::write(part_path(&dest), vec![0xEEu8; 1_000]).unwrap();
        fetch_resumable(
            &[url],
            &digest(&body),
            body.len() as u64,
            &dest,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body);
        assert_eq!(*ranges.lock().unwrap(), ["Some(1000)", "None"]);
    }

    /// 第一次写入半截数据后断流，随后回 404 的本机服务。
    fn serve_partial_then_not_found(partial: Vec<u8>, claimed_total: usize) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/f.bin",
            listener.local_addr().unwrap().port()
        );
        std::thread::spawn(move || {
            let mut first = true;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                if first {
                    first = false;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {claimed_total}\r\nConnection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&partial);
                    let _ = stream.flush();
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });
        url
    }

    #[test]
    fn a_leftover_part_is_not_resumed_by_a_different_url() {
        let body: Vec<u8> = (0..30_000u32).map(|i| (i % 233) as u8).collect();
        let broken = serve_partial_then_not_found(vec![0xEEu8; 500], body.len());
        let (good, ranges) = serve(body.clone(), true, None);
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("f.bin");
        fetch_resumable(
            &[broken, good],
            &digest(&body),
            body.len() as u64,
            &dest,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body);
        // 第二个地址从头下载，没有带 Range
        assert_eq!(*ranges.lock().unwrap(), ["None"]);
    }

    #[test]
    fn saved_part_is_resumed_by_fallback_url_when_first_url_never_wrote() {
        let body: Vec<u8> = (0..40_000u32).map(|i| (i % 229) as u8).collect();
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let unreachable = format!(
            "http://127.0.0.1:{}/f.bin",
            closed.local_addr().unwrap().port()
        );
        drop(closed);
        let (good, ranges) = serve(body.clone(), true, None);
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("f.bin");
        // 上次运行在第二个地址下到了 12000 字节；本次第一个地址连不上（未写过 `.part`），第二个地址应直接续传
        fs::write(part_path(&dest), &body[..12_000]).unwrap();
        fetch_resumable(
            &[unreachable, good],
            &digest(&body),
            body.len() as u64,
            &dest,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body);
        assert!(!part_path(&dest).exists());
        assert_eq!(*ranges.lock().unwrap(), ["Some(12000)"]);

        // 第一个地址回 404 但残留 `.part` 内容已损坏时：第二个地址先续传，校验不一致后同地址从零重试成功
        let missing = serve_not_found();
        let (good2, ranges2) = serve(body.clone(), true, None);
        let dest2 = temp.path().join("g.bin");
        fs::write(part_path(&dest2), vec![0xEEu8; 800]).unwrap();
        fetch_resumable(
            &[missing, good2],
            &digest(&body),
            body.len() as u64,
            &dest2,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap();
        assert_eq!(fs::read(&dest2).unwrap(), body);
        assert_eq!(*ranges2.lock().unwrap(), ["Some(800)", "None"]);
    }

    #[test]
    fn finished_file_is_reused_and_progress_counts_partial_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("f.bin");
        fs::write(part_path(&dest), vec![0u8; 10]).unwrap();
        assert_eq!(downloaded_bytes(&dest, 100), 10);
        fs::write(&dest, vec![0u8; 100]).unwrap();
        assert_eq!(downloaded_bytes(&dest, 100), 100);
        fetch_resumable(&[], "unused", 100, &dest, &AtomicBool::new(false), &|_| {}).unwrap();
    }

    /// 模拟先快发一段再降速卡慢的镜像源（如 CDN 限速），供测速与低速切源单测共用。
    fn serve_throttled_recorded(
        body: Vec<u8>,
        fast_prefix: usize,
        chunk_delay: Duration,
        chunk_size: usize,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/f.bin",
            listener.local_addr().unwrap().port()
        );
        let ranges = Arc::new(Mutex::new(Vec::new()));
        let seen = ranges.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let body = body.clone();
                let seen = seen.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut range_start = 0usize;
                    let mut has_range = false;
                    let mut raw_range = None;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                        if let Some(val) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                            has_range = true;
                            let trimmed = val.trim().to_owned();
                            range_start = trimmed
                                .split('-')
                                .next()
                                .and_then(|s| s.parse::<usize>().ok())
                                .unwrap_or(0)
                                .min(body.len());
                            raw_range = Some(trimmed);
                        }
                    }
                    seen.lock().unwrap().push(format!("{raw_range:?}"));
                    let payload = &body[range_start..];
                    let head = if has_range {
                        format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {range_start}-{}/{}\r\nConnection: close\r\n\r\n",
                            payload.len(),
                            body.len() - 1,
                            body.len()
                        )
                    } else {
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            payload.len()
                        )
                    };
                    if stream.write_all(head.as_bytes()).is_err() {
                        return;
                    }
                    let prefix = fast_prefix.min(payload.len());
                    if prefix > 0 && stream.write_all(&payload[..prefix]).is_err() {
                        return;
                    }
                    let _ = stream.flush();
                    let mut pos = prefix;
                    while pos < payload.len() {
                        std::thread::sleep(chunk_delay);
                        let end = (pos + chunk_size).min(payload.len());
                        if stream.write_all(&payload[pos..end]).is_err() {
                            break;
                        }
                        let _ = stream.flush();
                        pos = end;
                    }
                });
            }
        });
        (url, ranges)
    }

    /// 一直慢到对方放弃的镜像源：第一次连接先发 `fast_prefix` 字节，之后每 20 ms 只挤 64 字节，直到客户端切走；
    /// 再次连接时全速发完。慢速段不会自己结束，所以客户端线程被系统停住多久，醒来后都仍会量到低速，
    /// 不会因为“睡过头、整段内容都已到齐”而漏掉切源。
    fn serve_slow_until_dropped(
        body: Vec<u8>,
        fast_prefix: usize,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/f.bin",
            listener.local_addr().unwrap().port()
        );
        let ranges = Arc::new(Mutex::new(Vec::new()));
        let seen = ranges.clone();
        std::thread::spawn(move || {
            for (index, stream) in listener.incoming().enumerate() {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut range = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        range = Some(value.trim().to_owned());
                    }
                }
                seen.lock().unwrap().push(format!("{range:?}"));
                let start = range
                    .as_deref()
                    .and_then(|value| value.split('-').next()?.parse::<usize>().ok())
                    .unwrap_or(0);
                let payload = &body[start..];
                let status = if range.is_some() {
                    format!(
                        "206 Partial Content\r\nContent-Range: bytes {start}-{}/{}",
                        body.len() - 1,
                        body.len()
                    )
                } else {
                    "200 OK".to_owned()
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                if stream.write_all(head.as_bytes()).is_err() {
                    continue;
                }
                if index > 0 {
                    let _ = stream.write_all(payload);
                    continue;
                }
                let _ = stream.write_all(&payload[..fast_prefix]);
                for chunk in payload[fast_prefix..].chunks(64) {
                    std::thread::sleep(Duration::from_millis(20));
                    if stream.write_all(chunk).is_err() {
                        break;
                    }
                }
            }
        });
        (url, ranges)
    }

    fn serve_throttled(
        body: Vec<u8>,
        fast_prefix: usize,
        chunk_delay: Duration,
        chunk_size: usize,
    ) -> String {
        serve_throttled_recorded(body, fast_prefix, chunk_delay, chunk_size).0
    }

    fn serve_redirect(target: String) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/redirect",
            listener.local_addr().unwrap().port()
        );
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                let resp = format!(
                    "HTTP/1.1 308 Permanent Redirect\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        url
    }

    #[test]
    fn speed_probe_ranks_fast_mirror_ahead_of_redirected_slow_and_broken_ones() {
        let body: Vec<u8> = (0..120_000u32).map(|i| (i % 251) as u8).collect();
        let slow = serve_throttled(body.clone(), 0, Duration::from_millis(60), 1024);
        let mirror_308 = serve_redirect(slow.clone());
        let not_found = serve_not_found();
        // 首包吐出 8 KiB 后立即断流的故障源（非超时错误）不能因耗时极短被误判为高速源
        let abrupt_drop = serve_partial_then_not_found(vec![7u8; 8192], body.len());
        // 大小与 expected_size 不一致的伪 200 页面（如网关报错页）必须被探针剔除，不能靠体积小冒充高速源
        let (wrong_size, _) = serve(vec![1u8; 512], false, None);
        let (fast, _) = serve(body.clone(), true, None);

        let ranked = rank_urls_by_speed(
            &[
                abrupt_drop.clone(),
                slow.clone(),
                mirror_308.clone(),
                not_found.clone(),
                wrong_size.clone(),
                fast.clone(),
            ],
            body.len() as u64,
            64 * 1024,
            Duration::from_millis(250),
            &AtomicBool::new(false),
        );
        assert_eq!(ranked[0], fast, "真实吞吐最快的镜像应排在首位: {ranked:?}");
        // 半途异常断流、404 与大小不符源均排在可达慢源之后，且保持原有相对顺序兜底
        assert_eq!(ranked[3], abrupt_drop);
        assert_eq!(ranked[4], not_found);
        assert_eq!(ranked[5], wrong_size);
    }

    #[test]
    fn slow_primary_mirror_switches_to_fast_fallback_and_resumes_part() {
        let body: Vec<u8> = (0..100_000u32).map(|i| (i % 239) as u8).collect();
        let (slow, _) = serve_slow_until_dropped(body.clone(), 24_000);
        let (fast, fast_ranges) = serve(body.clone(), true, None);
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("v5.pth");
        let fast_policy = SpeedPolicy {
            enabled: true,
            min_bps: 200 * 1024,
            window: Duration::from_millis(80),
            tail_grace_bytes: 2048,
            retry_backoff: Duration::from_millis(5),
        };
        fetch_resumable_ranked(
            &[
                RankedUrl {
                    url: slow,
                    probe_bps: Some(20_000_000),
                },
                RankedUrl {
                    url: fast,
                    probe_bps: Some(10_000_000),
                },
            ],
            &digest(&body),
            body.len() as u64,
            &dest,
            &AtomicBool::new(false),
            &|_| {},
            fast_policy,
        )
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body);
        let ranges = fast_ranges.lock().unwrap();
        assert_eq!(ranges.len(), 1);
        assert!(
            ranges[0].starts_with("Some("),
            "低速切源应保留已下载的 .part 并通过 Range 续传：{ranges:?}"
        );

        // 若慢源写入的前半截字节有误，快源续传后由 SHA-256 检出并自动清零重下通过
        let mut corrupted = body.clone();
        corrupted[..24_000].fill(0xAA);
        let (bad_slow, _) = serve_slow_until_dropped(corrupted, 24_000);
        let (fast2, fast_ranges2) = serve(body.clone(), true, None);
        let dest2 = temp.path().join("v5_recover.pth");
        fetch_resumable_ranked(
            &[
                RankedUrl {
                    url: bad_slow,
                    probe_bps: Some(20_000_000),
                },
                RankedUrl {
                    url: fast2,
                    probe_bps: Some(10_000_000),
                },
            ],
            &digest(&body),
            body.len() as u64,
            &dest2,
            &AtomicBool::new(false),
            &|_| {},
            fast_policy,
        )
        .unwrap();
        assert_eq!(fs::read(&dest2).unwrap(), body);
        let ranges2 = fast_ranges2.lock().unwrap();
        assert_eq!(ranges2.len(), 2, "跨源续传校验不符后应在快源同址从零重下");
        assert!(ranges2[0].starts_with("Some("));
        assert_eq!(ranges2[1], "None");

        // 两个都慢的源（主体 24 KiB 远大于 2 KiB 尾部宽限，每块 2 KiB / 20 ms 约 100 KiB/s << 200 KiB/s，
        // 跨越至少 3 个 80 ms 统计窗口；候选探针 1 KB/s 远低于当前均速：线程要被系统停住 4 秒以上，单窗口均速才会跌破候选值的一半而误切源）：
        // 无论测速均慢不切源，还是探针快中途双双降速切源，最终都完整下完。
        let slow_body = body[..24_576].to_vec();
        let (both_slow_a, ranges_a) =
            serve_throttled_recorded(slow_body.clone(), 0, Duration::from_millis(20), 2_048);
        let (both_slow_b, ranges_b) =
            serve_throttled_recorded(slow_body.clone(), 0, Duration::from_millis(20), 2_048);
        let dest3 = temp.path().join("both_slow_probed_slow.pth");
        fetch_resumable_ranked(
            &[
                RankedUrl {
                    url: both_slow_a,
                    probe_bps: Some(70_000),
                },
                RankedUrl {
                    url: both_slow_b,
                    probe_bps: Some(1_000),
                },
            ],
            &digest(&slow_body),
            slow_body.len() as u64,
            &dest3,
            &AtomicBool::new(false),
            &|_| {},
            fast_policy,
        )
        .unwrap();
        assert_eq!(fs::read(&dest3).unwrap(), slow_body);
        assert_eq!(
            ranges_a.lock().unwrap().len(),
            1,
            "候选源测速未明显快于当前均速时不应无谓切源"
        );
        assert!(ranges_b.lock().unwrap().is_empty());

        let (drop_slow_a, drop_ranges_a) = serve_slow_until_dropped(slow_body.clone(), 3_072);
        let (drop_slow_b, drop_ranges_b) =
            serve_throttled_recorded(slow_body.clone(), 0, Duration::from_millis(45), 3_072);
        let dest4 = temp.path().join("both_slow_midstream.pth");
        fetch_resumable_ranked(
            &[
                RankedUrl {
                    url: drop_slow_a,
                    probe_bps: Some(15_000_000),
                },
                RankedUrl {
                    url: drop_slow_b,
                    probe_bps: Some(10_000_000),
                },
            ],
            &digest(&slow_body),
            slow_body.len() as u64,
            &dest4,
            &AtomicBool::new(false),
            &|_| {},
            fast_policy,
        )
        .unwrap();
        assert_eq!(fs::read(&dest4).unwrap(), slow_body);
        assert_eq!(drop_ranges_a.lock().unwrap().len(), 1);
        assert_eq!(
            drop_ranges_b.lock().unwrap().len(),
            1,
            "第二个慢源后续已无更快候选源，应跨越多个低速窗口直接下完"
        );
    }

    #[test]
    fn weak_network_retries_slow_sources_without_cutoff_and_skips_unreachable_or_200_ones() {
        let body: Vec<u8> = (0..24_576u32).map(|i| (i % 251) as u8).collect();
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let unreachable = format!(
            "http://127.0.0.1:{}/dead.bin",
            closed.local_addr().unwrap().port()
        );
        drop(closed);
        let policy = SpeedPolicy {
            enabled: true,
            min_bps: 200 * 1024,
            window: Duration::from_millis(80),
            tail_grace_bytes: 2048,
            retry_backoff: Duration::from_millis(5),
        };
        let temp = tempfile::tempdir().unwrap();

        // 1. 慢源切走后遇到回 200 的源（不截断 .part 直接跳过）与末尾连不上的源（不因此失败），
        // 最终兜底重跑慢源并关闭低速熔断，接着原 .part 完整下完。
        let (slow_a, slow_a_ranges) = serve_slow_until_dropped(body.clone(), 6_144);
        let (no_range_200, ranges_200) = serve(vec![0xCCu8; body.len()], false, None);
        let dest = temp.path().join("weak_recover.pth");
        fetch_resumable_ranked(
            &[
                RankedUrl {
                    url: slow_a,
                    probe_bps: Some(20_000_000),
                },
                RankedUrl {
                    url: no_range_200.clone(),
                    probe_bps: Some(10_000_000),
                },
                RankedUrl {
                    url: unreachable,
                    probe_bps: None,
                },
            ],
            &digest(&body),
            body.len() as u64,
            &dest,
            &AtomicBool::new(false),
            &|_| {},
            policy,
        )
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body);
        assert_eq!(
            ranges_200.lock().unwrap().len(),
            1,
            "回 200 的源应在首次响应即被跳过，不触发重试或覆盖 .part"
        );
        let seen_a = slow_a_ranges.lock().unwrap();
        assert_eq!(
            seen_a.len(),
            2,
            "候选源用尽后应回到慢源再试一遍且续传未被截断的 .part：{seen_a:?}"
        );
        assert_eq!(seen_a[0], "None");
        assert!(
            seen_a[1].starts_with("Some(\""),
            "慢源兜底重跑应带着之前保留的断点续传：{seen_a:?}"
        );

        // 2. 若慢源在兜底轮也已失效，回 200 的源仍不得截断已落盘的 .part
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let slow_then_gone = format!(
            "http://127.0.0.1:{}/f.bin",
            listener.local_addr().unwrap().port()
        );
        let body_srv = body.clone();
        std::thread::spawn(move || {
            let mut first = true;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                if first {
                    first = false;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body_srv.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body_srv[..6_144]);
                    let _ = stream.flush();
                    std::thread::sleep(Duration::from_millis(120));
                    let _ = stream.write_all(&body_srv[6_144..7_168]);
                    let _ = stream.flush();
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });
        let dest_keep = temp.path().join("keep_part.pth");
        let err = fetch_resumable_ranked(
            &[
                RankedUrl {
                    url: slow_then_gone,
                    probe_bps: Some(20_000_000),
                },
                RankedUrl {
                    url: no_range_200,
                    probe_bps: Some(10_000_000),
                },
            ],
            &digest(&body),
            body.len() as u64,
            &dest_keep,
            &AtomicBool::new(false),
            &|_| {},
            policy,
        )
        .unwrap_err();
        assert!(err.contains("404"), "错误应来自兜底轮：{err}");
        let saved_part = fs::read(part_path(&dest_keep)).unwrap();
        assert_eq!(
            saved_part,
            &body[..7_168],
            "回 200 的候选源不得截断或覆写低速切源留下的 .part"
        );
    }

    #[test]
    fn adaptive_cutoff_applies_only_to_explicit_large_weight_downloads() {
        // 1. 普通 fetch_resumable（uv / IndexTTS 源码归档入口）不启用测速与低速切源
        let body: Vec<u8> = (0..16_384u32).map(|i| (i % 233) as u8).collect();
        let slow = serve_throttled(body.clone(), 0, Duration::from_millis(35), 4_096);
        let (fallback_200, fallback_ranges) = serve(body.clone(), false, None);
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join("source.tar.gz");
        fetch_resumable(
            &[slow.clone(), fallback_200.clone()],
            &digest(&body),
            body.len() as u64,
            &archive,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap();
        assert_eq!(fs::read(&archive).unwrap(), body);
        assert!(
            fallback_ranges.lock().unwrap().is_empty(),
            "普通 fetch_resumable 不应发探针或低速切源"
        );

        // 2. fetch_resumable_adaptive 对 < 4 MiB 的小权重文件同样不发探针
        let small_weight = temp.path().join("config.json");
        fetch_resumable_adaptive(
            &[slow, fallback_200],
            &digest(&body),
            body.len() as u64,
            &small_weight,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap();
        assert!(
            fallback_ranges.lock().unwrap().is_empty(),
            "< 4 MiB 文件不应触发并发探针或低速切源"
        );

        // 3. >= 4 MiB 的多候选源权重文件自动并发测速并将快源排到首位
        let large: Vec<u8> = vec![0x5Au8; PROBE_MIN_FILE_BYTES as usize];
        let missing = serve_not_found();
        let (fast_large, fast_ranges) = serve(large.clone(), true, None);
        let large_dest = temp.path().join("model.pth");
        fetch_resumable_adaptive(
            &[missing, fast_large],
            &digest(&large),
            large.len() as u64,
            &large_dest,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap();
        assert_eq!(
            fs::metadata(&large_dest).unwrap().len(),
            PROBE_MIN_FILE_BYTES
        );
        assert_eq!(
            fast_ranges.lock().unwrap().len(),
            2,
            ">= 4 MiB 权重应先发 1 次 Range 探针再下载主体"
        );
    }

    #[test]
    fn content_range_with_mismatched_total_size_is_rejected_and_retried_cleanly() {
        let body: Vec<u8> = (0..12_000u32).map(|i| (i % 227) as u8).collect();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/f.bin",
            listener.local_addr().unwrap().port()
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_srv = seen.clone();
        let body_srv = body.clone();
        std::thread::spawn(move || {
            let mut call = 0usize;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut range = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(val) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        range = val.trim().trim_end_matches('-').parse::<usize>().ok();
                    }
                }
                seen_srv.lock().unwrap().push(range);
                call += 1;
                if call == 1 {
                    let start = range.unwrap_or(0);
                    let payload = &body_srv[start..];
                    // 起始字节匹配但 `/size` 总长不符：必须被拒绝，不能拼入 `.part`
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{}\r\nConnection: close\r\n\r\n",
                        payload.len(),
                        body_srv.len() - 1,
                        body_srv.len() + 999
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(payload);
                } else {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body_srv.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body_srv);
                }
                let _ = stream.flush();
            }
        });
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("range_total.bin");
        fs::write(part_path(&dest), &body[..2_000]).unwrap();
        fetch_resumable_ranked(
            &[RankedUrl {
                url,
                probe_bps: None,
            }],
            &digest(&body),
            body.len() as u64,
            &dest,
            &AtomicBool::new(false),
            &|_| {},
            SpeedPolicy {
                retry_backoff: Duration::from_millis(5),
                ..SpeedPolicy::default()
            },
        )
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body);
        assert_eq!(
            *seen.lock().unwrap(),
            [Some(2_000), None],
            "Content-Range 总长不符时应删除旧 .part 并从零重试"
        );
    }

    #[test]
    fn panicking_speed_probe_thread_keeps_original_url_index_without_duplicating_zero() {
        let urls = vec![
            "https://mirror-0.example/f.bin".to_owned(),
            "https://mirror-1.example/f.bin".to_owned(),
            "https://mirror-2.example/f.bin".to_owned(),
        ];
        let ranked = rank_urls_with_probe(&urls, |url| match url {
            u if u.contains("mirror-0") => Some(100),
            u if u.contains("mirror-1") => panic!("simulated probe panic"),
            _ => Some(500),
        });
        assert_eq!(
            ranked,
            vec![
                RankedUrl {
                    url: urls[2].clone(),
                    probe_bps: Some(500),
                },
                RankedUrl {
                    url: urls[0].clone(),
                    probe_bps: Some(100),
                },
                RankedUrl {
                    url: urls[1].clone(),
                    probe_bps: None,
                },
            ]
        );
    }

    #[test]
    fn reqwest_read_timeout_is_recognized_as_io_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/hang.bin",
            listener.local_addr().unwrap().port()
        );
        let release = Arc::new(AtomicBool::new(false));
        let release_srv = release.clone();
        let srv = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4096\r\n\r\nabcd");
                let _ = stream.flush();
                while !release_srv.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        });
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_millis(80))
            .build()
            .unwrap();
        let mut resp = client.get(&url).send().unwrap();
        let mut buf = [0u8; 4096];
        let mut got_err = None;
        while let Ok(n) = resp.read(&mut buf) {
            if n == 0 {
                break;
            }
            if let Err(err) = resp.read(&mut buf) {
                got_err = Some(err);
                break;
            }
        }
        let err = got_err.expect("挂起响应应触发 reqwest 阻塞读超时");
        assert!(
            is_io_timeout(&err),
            "reqwest::blocking 包装的读超时应被识别为超时：{err:?}"
        );
        release.store(true, Ordering::Release);
        let _ = srv.join();
    }
}
