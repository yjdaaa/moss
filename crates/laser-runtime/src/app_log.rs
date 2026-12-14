//! 程序运行日志与崩溃同步落盘（`<runtime_root>/logs/app/moss.log`）。
//!
//! 与 `logs/process-trace/`（不限总大小、含对话过程与录音）完全解耦：
//! - 固定落在运行目录下，不受过程记录开关与自定义目录影响；
//! - 单文件满 `2 MiB` 轮转为 `moss.1.log`..`moss.4.log`（总量上限约 `10 MiB`，改名前先关闭写句柄兼容 Windows）；
//! - 正常日志经容量 `1024` 的有界通道 `try_send` 交由后台写线程落盘，绝不阻塞急停、串口或音频线程；
//! - 崩溃钩子专用 [`write_panic_sync`] 直接 `OpenOptions::append` 同步写入并刷盘，不碰任何通道或共享锁，避免持锁崩溃死锁。

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use chrono::Local;

use crate::redact;

/// 运行日志子目录（相对运行根目录）。
pub const APP_LOG_DIR: &str = "logs/app";
/// 当前活动运行日志文件名。
pub const APP_LOG_FILE: &str = "moss.log";
/// 单文件轮转上限（2 MiB）。
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// 保留的轮转旧文件份数（`moss.1.log`..`moss.4.log`，加当前文件合计约 10 MiB）。
pub const MAX_ROTATED_FILES: usize = 4;
/// 单行消息正文上限（字符数）。
pub const MAX_LINE_CHARS: usize = 2000;
const CHANNEL_CAPACITY: usize = 1024;
/// 轮转改名失败（如 Windows 上被外部程序占用）后的重试退避时长与写入字节阈值。
const ROTATE_RETRY_INTERVAL: Duration = Duration::from_secs(60);
const ROTATE_RETRY_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    fn as_str(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

enum WriteMsg {
    Line {
        line: String,
        dropped_before: u64,
    },
    #[cfg(test)]
    Flush(SyncSender<()>),
    #[cfg(test)]
    Pause {
        ready: SyncSender<()>,
        resume: mpsc::Receiver<()>,
    },
}

struct AppLogger {
    log_dir: PathBuf,
    log_path: PathBuf,
    sender: SyncSender<WriteMsg>,
    dropped: Arc<AtomicU64>,
}

static GLOBAL: OnceLock<AppLogger> = OnceLock::new();

/// 返回指定运行根目录对应的运行日志目录 `<runtime_root>/logs/app`。
pub fn log_dir(runtime_root: &Path) -> PathBuf {
    runtime_root.join(APP_LOG_DIR)
}

/// 返回已初始化的全局运行日志目录（尚未初始化时返回 `None`）。
pub fn active_log_dir() -> Option<PathBuf> {
    GLOBAL.get().map(|logger| logger.log_dir.clone())
}

/// 初始化全局运行日志器（仅首次调用生效；须在拿到运行目录排他锁后调用，防止多实例并发轮转）。
pub fn init(runtime_root: &Path) -> PathBuf {
    let logger = GLOBAL.get_or_init(|| {
        let logger = AppLogger::start(log_dir(runtime_root), MAX_FILE_BYTES, MAX_ROTATED_FILES);
        let banner = format!(
            "启动 MOSS v{} ({}/{}, pid={})",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            std::process::id()
        );
        logger.enqueue(Level::Info, "app", &banner);
        logger
    });
    logger.log_dir.clone()
}

pub fn info(target: &str, msg: impl AsRef<str>) {
    log(Level::Info, target, msg.as_ref());
}

pub fn warn(target: &str, msg: impl AsRef<str>) {
    log(Level::Warn, target, msg.as_ref());
}

pub fn error(target: &str, msg: impl AsRef<str>) {
    log(Level::Error, target, msg.as_ref());
}

pub fn log(level: Level, target: &str, msg: &str) {
    let clean = sanitize_message(msg);
    eprintln!("[{target}] {clean}");
    if let Some(logger) = GLOBAL.get() {
        logger.enqueue_sanitized(level, target, &clean);
    }
}

/// 仅写入运行日志文件而不重复输出到 stderr（用于 `DiagnosticsLog` 等内部事件镜像）。
pub fn write_silent(level: Level, target: &str, msg: &str) {
    if let Some(logger) = GLOBAL.get() {
        let clean = sanitize_message(msg);
        logger.enqueue_sanitized(level, target, &clean);
    }
}

/// 崩溃钩子专用同步落盘：无通道、无任何共享锁，直接 `OpenOptions::append` 写入并刷盘。
///
/// 仅记录崩溃消息、`file:line` 与线程名，不抓调用栈（避免正式版无符号及带出构建机路径）。
pub fn write_panic_sync(info: &PanicHookInfo<'_>) {
    let Some(logger) = GLOBAL.get() else {
        return;
    };
    let line = format_panic_line(info);
    append_line_sync(&logger.log_path, &line);
}

fn format_panic_line(info: &PanicHookInfo<'_>) -> String {
    let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_owned()
    };
    let loc = info
        .location()
        .map(|l| format!("{}:{}", l.file(), l.line()))
        .unwrap_or_else(|| "unknown".to_owned());
    let thread = std::thread::current();
    let thread_name = thread.name().unwrap_or("unnamed");
    let clean_loc = sanitize_message(&loc);
    let clean_msg = sanitize_message(&payload);
    let ts = Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
    format!("{ts} PANIC [thread={thread_name}] {clean_loc} {clean_msg}")
}

fn append_line_sync(log_path: &Path, line: &str) {
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log_path) {
        let _ = writeln!(file, "{line}");
        let _ = file.flush();
    }
}

/// 读取最近 `max_bytes` 字节运行日志（合并 `moss.1.log` 与当前 `moss.log` 尾部），用于脱敏诊断包。
pub fn read_tail(runtime_root: &Path, max_bytes: usize) -> String {
    read_tail_in_dir(&log_dir(runtime_root), max_bytes)
}

pub(crate) fn read_tail_in_dir(dir: &Path, max_bytes: usize) -> String {
    if max_bytes == 0 {
        return String::new();
    }
    let current = dir.join(APP_LOG_FILE);
    let prev = rotated_path(dir, 1);
    let current_bytes = fs::read(&current).unwrap_or_default();
    let combined = if current_bytes.len() >= max_bytes {
        current_bytes[current_bytes.len() - max_bytes..].to_vec()
    } else {
        let need = max_bytes - current_bytes.len();
        let prev_bytes = fs::read(&prev).unwrap_or_default();
        let mut buf = Vec::with_capacity(prev_bytes.len().min(need) + current_bytes.len());
        if !prev_bytes.is_empty() {
            let start = prev_bytes.len().saturating_sub(need);
            buf.extend_from_slice(&prev_bytes[start..]);
        }
        buf.extend_from_slice(&current_bytes);
        buf
    };
    if combined.is_empty() {
        return String::new();
    }
    // 跳过头部可能从多字节 UTF-8 或半行切开的部分（仅当发生截断时）
    let was_truncated = combined.len() >= max_bytes;
    let lossy = String::from_utf8_lossy(&combined);
    if was_truncated && let Some(nl) = lossy.find('\n') {
        return lossy[nl + 1..].to_owned();
    }
    lossy.into_owned()
}

fn sanitize_message(raw: &str) -> String {
    let (scrubbed, _) = redact::scrub_text_with_options(raw, false, MAX_LINE_CHARS, true);
    let home_redacted = redact::redact_home_dir(&scrubbed);
    let mut out = String::with_capacity(home_redacted.len());
    for ch in home_redacted.chars() {
        match ch {
            '\r' | '\n' | '\0' => out.push(' '),
            c if c.is_control() && c != '\t' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn format_line(level: Level, target: &str, clean_msg: &str) -> String {
    let ts = Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
    let clean_target: String = target
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':') {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    format!("{ts} {} [{clean_target}] {clean_msg}", level.as_str())
}

fn rotated_path(dir: &Path, index: usize) -> PathBuf {
    dir.join(format!("moss.{index}.log"))
}

impl AppLogger {
    fn start(log_dir: PathBuf, max_file_bytes: u64, max_rotated: usize) -> Self {
        Self::start_with(
            log_dir,
            max_file_bytes,
            max_rotated,
            ROTATE_RETRY_INTERVAL,
            ROTATE_RETRY_BYTES,
            |src, dst| fs::rename(src, dst),
        )
    }

    fn start_with<F>(
        log_dir: PathBuf,
        max_file_bytes: u64,
        max_rotated: usize,
        retry_interval: Duration,
        retry_bytes: u64,
        rename_fn: F,
    ) -> Self
    where
        F: FnMut(&Path, &Path) -> std::io::Result<()> + Send + 'static,
    {
        let _ = fs::create_dir_all(&log_dir);
        let log_path = log_dir.join(APP_LOG_FILE);
        let (sender, rx) = mpsc::sync_channel::<WriteMsg>(CHANNEL_CAPACITY);
        let dropped = Arc::new(AtomicU64::new(0));
        let writer_dir = log_dir.clone();
        let writer_path = log_path.clone();
        let _ = std::thread::Builder::new()
            .name("moss-app-log".to_owned())
            .spawn(move || {
                writer_loop_with(
                    writer_dir,
                    writer_path,
                    max_file_bytes,
                    max_rotated,
                    retry_interval,
                    retry_bytes,
                    rx,
                    rename_fn,
                );
            });
        Self {
            log_dir,
            log_path,
            sender,
            dropped,
        }
    }

    fn enqueue(&self, level: Level, target: &str, msg: &str) {
        let clean = sanitize_message(msg);
        self.enqueue_sanitized(level, target, &clean);
    }

    fn enqueue_sanitized(&self, level: Level, target: &str, clean_msg: &str) {
        let line = format_line(level, target, clean_msg);
        let prev_dropped = self.dropped.swap(0, Ordering::AcqRel);
        match self.sender.try_send(WriteMsg::Line {
            line,
            dropped_before: prev_dropped,
        }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.dropped
                    .fetch_add(prev_dropped.saturating_add(1), Ordering::Release);
            }
        }
    }

    #[cfg(test)]
    fn flush(&self) {
        let (tx, rx) = mpsc::sync_channel(1);
        if self.sender.send(WriteMsg::Flush(tx)).is_ok() {
            let _ = rx.recv();
        }
    }
}

fn open_append(path: &Path) -> Option<(File, u64)> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    Some((file, size))
}

enum RotateOutcome {
    Rotated,
    StagingRenameFailed(std::io::Error),
}

fn rotate_files_with<F>(
    dir: &Path,
    active: &Path,
    max_rotated: usize,
    mut rename_fn: F,
) -> RotateOutcome
where
    F: FnMut(&Path, &Path) -> std::io::Result<()>,
{
    if max_rotated == 0 {
        return match fs::remove_file(active) {
            Ok(()) => RotateOutcome::Rotated,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => RotateOutcome::Rotated,
            Err(e) => RotateOutcome::StagingRenameFailed(e),
        };
    }
    if !active.exists() {
        return RotateOutcome::Rotated;
    }
    let staging = rotated_path(dir, 0);
    let _ = fs::remove_file(&staging);
    // 先把活动文件改名为 moss.0.log；若外部进程（如 Windows Get-Content -Wait）占着活动文件，
    // 这里立刻返回失败，绝不删移任何 moss.1.log..moss.4.log 历史文件。
    if let Err(err) = rename_fn(active, &staging) {
        return RotateOutcome::StagingRenameFailed(err);
    }
    let oldest = rotated_path(dir, max_rotated);
    let _ = fs::remove_file(&oldest);
    for idx in (1..max_rotated).rev() {
        let src = rotated_path(dir, idx);
        let dst = rotated_path(dir, idx + 1);
        if src.exists() {
            let _ = fs::remove_file(&dst);
            let _ = rename_fn(&src, &dst);
        }
    }
    let first = rotated_path(dir, 1);
    let _ = fs::remove_file(&first);
    let _ = rename_fn(&staging, &first);
    RotateOutcome::Rotated
}

fn truncate_active_in_place(path: &Path) -> bool {
    // 独立使用 write(true).truncate(true)（不带 append），Windows 上在共享写读者存在时也可截断控盘
    OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
        .is_ok()
}

struct RotateBackoff {
    since: Instant,
    bytes_since_fail: u64,
    warned: bool,
}

fn writer_loop_with<F>(
    dir: PathBuf,
    path: PathBuf,
    max_file_bytes: u64,
    max_rotated: usize,
    retry_interval: Duration,
    retry_bytes: u64,
    rx: mpsc::Receiver<WriteMsg>,
    mut rename_fn: F,
) where
    F: FnMut(&Path, &Path) -> std::io::Result<()>,
{
    let mut handle: Option<(File, u64)> = None;
    let mut backoff: Option<RotateBackoff> = None;
    for msg in rx {
        match msg {
            WriteMsg::Line {
                line,
                dropped_before,
            } => {
                let mut payload = String::new();
                if dropped_before > 0 {
                    let ts = Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
                    payload.push_str(&format!(
                        "{ts} WARN [app_log] 此前丢失 {dropped_before} 行（写入通道已满）\n"
                    ));
                }
                payload.push_str(&line);
                payload.push('\n');
                let add_len = payload.len() as u64;
                if handle.is_none() {
                    handle = open_append(&path);
                }
                if let Some((_, size)) = handle.as_ref()
                    && *size > 0
                    && max_file_bytes > 0
                    && size.saturating_add(add_len) > max_file_bytes
                {
                    let hit_2x = size.saturating_add(add_len) >= max_file_bytes.saturating_mul(2);
                    let should_try = match backoff.as_ref() {
                        None => true,
                        Some(b) => {
                            hit_2x
                                || b.since.elapsed() >= retry_interval
                                || b.bytes_since_fail >= retry_bytes
                        }
                    };
                    if should_try {
                        // 先关闭当前文件句柄再改名（Windows 不允许重命名已打开的文件）
                        if let Some((mut f, _)) = handle.take() {
                            let _ = f.flush();
                        }
                        match rotate_files_with(&dir, &path, max_rotated, &mut rename_fn) {
                            RotateOutcome::Rotated => {
                                backoff = None;
                                handle = open_append(&path);
                            }
                            RotateOutcome::StagingRenameFailed(err) => {
                                let already_warned = backoff.as_ref().is_some_and(|b| b.warned);
                                let ts = Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
                                if hit_2x && truncate_active_in_place(&path) {
                                    let warn_line = format!(
                                        "{ts} WARN [app_log] 运行日志超过 2 倍上限且仍无法改名轮转，已保留历史文件并原地截断当前文件以控盘\n"
                                    );
                                    payload.insert_str(0, &warn_line);
                                } else if !already_warned {
                                    let reason = sanitize_message(&err.to_string());
                                    let warn_line = format!(
                                        "{ts} WARN [app_log] 运行日志轮转改名失败（可能被其他程序占用），已保留历史文件并稍后重试：{reason}\n"
                                    );
                                    payload.insert_str(0, &warn_line);
                                }
                                backoff = Some(RotateBackoff {
                                    since: Instant::now(),
                                    bytes_since_fail: 0,
                                    warned: true,
                                });
                                handle = open_append(&path);
                            }
                        }
                    }
                }
                let final_len = payload.len() as u64;
                if let Some((file, size)) = handle.as_mut() {
                    if file.write_all(payload.as_bytes()).is_ok() {
                        let _ = file.flush();
                        *size = size.saturating_add(final_len);
                        if let Some(b) = backoff.as_mut() {
                            b.bytes_since_fail = b.bytes_since_fail.saturating_add(final_len);
                        }
                    } else {
                        handle = None;
                    }
                }
            }
            #[cfg(test)]
            WriteMsg::Flush(ack) => {
                if let Some((file, _)) = handle.as_mut() {
                    let _ = file.flush();
                }
                let _ = ack.send(());
            }
            #[cfg(test)]
            WriteMsg::Pause { ready, resume } => {
                let _ = ready.send(());
                let _ = resume.recv();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_files_scrubs_secrets_and_collapses_newlines() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = log_dir(tmp.path());
        let logger = AppLogger::start(dir.clone(), 220, 4);

        logger.enqueue(
            Level::Warn,
            "desktop",
            "启动出错\r\napi_key=sk-secret9999999999 https://u:p@127.0.0.1:8080/a?token=xyz",
        );
        for idx in 0..25 {
            logger.enqueue(
                Level::Info,
                "voice",
                &format!("轮转测试第 {idx:02} 条日志内容，用于触发多文件轮转验证"),
            );
        }
        logger.flush();

        assert!(dir.join("moss.log").exists());
        assert!(dir.join("moss.1.log").exists());
        assert!(dir.join("moss.4.log").exists());
        assert!(!dir.join("moss.5.log").exists(), "最多保留 4 份轮转旧文件");

        let mut all_text = String::new();
        for name in [
            "moss.4.log",
            "moss.3.log",
            "moss.2.log",
            "moss.1.log",
            "moss.log",
        ] {
            let p = dir.join(name);
            if p.exists() {
                let content = fs::read_to_string(&p).unwrap();
                for line in content.lines() {
                    assert!(line.contains(" ["), "每行须保持单行格式：{line}");
                }
                all_text.push_str(&content);
            }
        }
        assert!(!all_text.contains("sk-secret9999999999"));
        assert!(!all_text.contains("token=xyz"));
        assert!(!all_text.contains("u:p@"));

        let tail = read_tail(tmp.path(), 180);
        assert!(tail.contains("轮转测试第 24 条"));
    }

    #[test]
    fn records_dropped_count_when_channel_is_full_and_never_blocks() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = log_dir(tmp.path());
        let logger = AppLogger::start(dir.clone(), 1024 * 1024, 4);

        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (resume_tx, resume_rx) = mpsc::channel();
        logger
            .sender
            .send(WriteMsg::Pause {
                ready: ready_tx,
                resume: resume_rx,
            })
            .unwrap();
        ready_rx.recv().unwrap();

        // 写满 1024 容量并再多发 5 条：全部非阻塞返回，超出条数计入 dropped
        for i in 0..(CHANNEL_CAPACITY + 5) {
            logger.enqueue(Level::Info, "flood", &format!("msg-{i}"));
        }
        assert_eq!(logger.dropped.load(Ordering::Acquire), 5);

        let _ = resume_tx.send(());
        logger.flush();
        logger.enqueue(Level::Warn, "flood", "after-drain");
        logger.flush();

        let text = fs::read_to_string(dir.join("moss.log")).unwrap();
        assert!(
            text.contains("此前丢失 5 行"),
            "通道恢复后须补写丢弃行数：{text}"
        );
        assert!(text.contains("after-drain"));
    }

    #[test]
    fn sync_panic_write_works_without_touching_channel_or_locks() {
        let tmp = tempfile::tempdir().unwrap();
        let path = log_dir(tmp.path()).join(APP_LOG_FILE);
        append_line_sync(
            &path,
            "2026-12-14 10:00:00.000 PANIC [thread=main] src/main.rs:42 test panic",
        );
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains("PANIC [thread=main] src/main.rs:42 test panic"));
    }

    #[test]
    fn rename_failure_preserves_rotated_history_backs_off_and_truncates_at_2x_cap() {
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        let tmp = tempfile::tempdir().unwrap();
        let dir = log_dir(tmp.path());
        fs::create_dir_all(&dir).unwrap();
        for idx in 1..=4 {
            fs::write(rotated_path(&dir, idx), format!("history-{idx}\n")).unwrap();
        }

        let active_path = dir.join(APP_LOG_FILE);
        let active_for_hook = active_path.clone();
        let locked = Arc::new(AtomicBool::new(true));
        let locked_hook = locked.clone();
        let rename_attempts = Arc::new(AtomicUsize::new(0));
        let attempts_hook = rename_attempts.clone();

        // 上限 400 字节、2 倍上限 800 字节；退避阈值大到正常写入不会频繁重试
        let logger = AppLogger::start_with(
            dir.clone(),
            400,
            4,
            Duration::from_secs(60),
            256 * 1024,
            move |src, dst| {
                if src == active_for_hook {
                    attempts_hook.fetch_add(1, Ordering::AcqRel);
                    if locked_hook.load(Ordering::Acquire) {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "simulated Windows Get-Content -Wait lock",
                        ));
                    }
                }
                fs::rename(src, dst)
            },
        );

        // 1) 跨过 1 倍上限（400 字节）但未到 2 倍上限（800 字节）：只试改名一次、只写一次 WARN，历史 1..4 原封不动
        for i in 0..7 {
            logger.enqueue(
                Level::Info,
                "win",
                &format!("first-phase-line-{i:02}-abcdefghij"),
            );
        }
        logger.flush();
        assert_eq!(
            rename_attempts.load(Ordering::Acquire),
            1,
            "退避期内不应每行重复尝试改名"
        );
        for idx in 1..=4 {
            assert_eq!(
                fs::read_to_string(rotated_path(&dir, idx)).unwrap(),
                format!("history-{idx}\n"),
                "改名失败绝不得删移旧文件 moss.{idx}.log"
            );
        }
        let phase1 = fs::read_to_string(&active_path).unwrap();
        assert_eq!(
            phase1.matches("运行日志轮转改名失败").count(),
            1,
            "同一故障期只应输出 1 条 WARN：{phase1}"
        );

        // 2) 继续写入跨过 2 倍上限（800 字节）且仍被锁住：原地截断 moss.log 控盘，历史 1..4 仍完好
        for i in 0..8 {
            logger.enqueue(
                Level::Info,
                "win",
                &format!("overflow-line-{i:02}-0123456789abcdef"),
            );
        }
        logger.flush();
        for idx in 1..=4 {
            assert_eq!(
                fs::read_to_string(rotated_path(&dir, idx)).unwrap(),
                format!("history-{idx}\n"),
                "2 倍截断兜底期间历史文件 moss.{idx}.log 仍须完好"
            );
        }
        let after_trunc = fs::read_to_string(&active_path).unwrap();
        assert!(
            after_trunc.contains("已保留历史文件并原地截断当前文件以控盘"),
            "超过 2 倍上限须原地截断并写明原因：{after_trunc}"
        );
        assert!(
            fs::metadata(&active_path).unwrap().len() < 800,
            "原地截断后活动文件大小须回落至 2 倍上限以内"
        );

        // 3) 外部锁释放后写满 2 倍上限触发一次重试：正常轮转并把 history-1 推到 moss.2.log
        locked.store(false, Ordering::Release);
        for i in 0..6 {
            logger.enqueue(
                Level::Info,
                "win",
                &format!("recovered-line-{i:02}-0123456789abcdef"),
            );
        }
        logger.flush();
        assert_eq!(
            fs::read_to_string(rotated_path(&dir, 2)).unwrap(),
            "history-1\n",
            "解锁恢复后应正常将旧 moss.1.log 后移到 moss.2.log"
        );
        assert!(
            !rotated_path(&dir, 0).exists(),
            "暂存文件 moss.0.log 轮转后应已改名"
        );
    }
}
