//! 可续传的校验下载：受管 GPT-SoVITS 的权重与源码文件共用。
//!
//! 与 [`crate::local_models::fetch_verified_file`] 的区别：断流后保留 `.part`，下次用 HTTP `Range` 从断点接着下，
//! 服务端不支持 `Range`（返回 200）时才从头重来；完成后核对大小与 SHA-256，通过才改名为目标文件，
//! 所以目标文件名存在即表示已校验。

use std::{
    cell::Cell,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use sha2::{Digest, Sha256};

use crate::local_models::{hex, is_loopback_test_base, safe_model_redirect_policy};

/// 同一地址最多尝试的次数（含从断点续传）。
const ATTEMPTS_PER_URL: usize = 4;

/// 空内容的 SHA-256。
const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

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
    /// 传输中断或服务端暂时不可用：保留 `.part` 后重试。
    Retry(String),
    /// 这个地址不可用（404 / 重定向被拒等）：换下一个地址。
    Skip(String),
}

/// `resumed`：这一轮下载是否接在已有的 `.part` 之后（含上一次运行留下的、本轮内 206 续传的），哈希不符时据此决定要不要从头再来。
/// `wrote_part`：当前地址在本次调用中是否改写过 `.part`，换下一个地址时据此决定要不要清理。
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
            let range_ok = response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.starts_with(&expected));
            if !range_ok {
                let _ = fs::remove_file(part);
                return Ok(Attempt::Retry("续传位置与服务端不一致".into()));
            }
            true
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
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err("已取消".into());
        }
        let read = match response.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(_) => return Ok(Attempt::Retry("下载中断".into())),
        };
        done += read as u64;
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

/// 依次尝试候选地址下载 `dest`，断点续传，核对大小与 SHA-256。
/// `progress` 收到当前文件已下载的总字节数。
pub(crate) fn fetch_resumable(
    urls: &[String],
    expected_sha256: &str,
    expected_size: u64,
    dest: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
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
    let mut last = String::from("没有可用的下载地址");
    let wrote_part = Cell::new(false);
    'urls: for url in urls {
        if wrote_part.replace(false) {
            // 上一个地址在本次调用中写过 `.part`，可能是短的、错的或来自另一份内容，换地址不接着用
            let _ = fs::remove_file(&part);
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
        // 哈希不符时，如果这一轮接在已有 `.part` 之后，就删掉从头重下一次；从头下的仍不符才换地址
        for pass in 0..2 {
            let resumed = Cell::new(false);
            let mut finished = false;
            for round in 0..ATTEMPTS_PER_URL {
                if cancel.load(Ordering::Acquire) {
                    return Err("已取消".into());
                }
                match attempt(
                    &client,
                    url,
                    &part,
                    expected_size,
                    cancel,
                    progress,
                    &resumed,
                    &wrote_part,
                )? {
                    Attempt::Done => {
                        finished = true;
                        break;
                    }
                    Attempt::Retry(reason) => {
                        last = reason;
                        std::thread::sleep(Duration::from_millis(500 * (round as u64 + 1)));
                    }
                    Attempt::Skip(reason) => {
                        last = reason;
                        break;
                    }
                }
            }
            if !finished {
                continue 'urls;
            }
            let (digest, total) = hash_file(&part, cancel)?;
            if total == expected_size && digest == expected_sha256 {
                fs::rename(&part, dest).map_err(|e| format!("保存下载文件失败：{e}"))?;
                return Ok(());
            }
            let _ = fs::remove_file(&part);
            wrote_part.set(false);
            last = "SHA-256 校验不一致，文件已删除（可能被篡改或下载出错）".into();
            if pass == 0 && resumed.get() {
                continue;
            }
            continue 'urls;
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
}
