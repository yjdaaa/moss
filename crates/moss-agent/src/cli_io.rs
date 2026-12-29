//! Both native runners use the same bounded drains and Claude SDK control exchange.
use super::{AgentLiveProgress, MAX_OUTPUT_BYTES, MAX_OUTPUT_LINE_BYTES};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[cfg(unix)]
pub(super) trait PipeWrite: Write + std::os::fd::AsRawFd + Send + 'static {}
#[cfg(unix)]
impl<T: Write + std::os::fd::AsRawFd + Send + 'static> PipeWrite for T {}

#[cfg(not(unix))]
pub(super) trait PipeWrite: Write + Send + 'static {}
#[cfg(not(unix))]
impl<T: Write + Send + 'static> PipeWrite for T {}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Initialize,
    SetMode,
    Ready,
    Sent,
    Denied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Advance {
    Continue,
    Sent,
    WriteFailed,
    Cancelled,
    AutoUnavailable,
}

pub(super) struct AutoCheck(Mutex<Stage>);

impl AutoCheck {
    // Only stdout protocol frames count. Inspect before redaction (init can include token counts).
    fn observe(&self, line: &[u8], too_long: bool) {
        let mut stage = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(frame) = serde_json::from_slice::<Value>(line) else {
            if too_long && *stage != Stage::Sent {
                *stage = Stage::Denied;
            }
            return;
        };
        if frame["type"] == "system"
            && (frame["subtype"] == "init" || frame.get("permissionMode").is_some())
            && frame["permissionMode"] != "auto"
        {
            *stage = Stage::Denied;
        }
        if frame["type"] != "control_response" {
            return;
        }
        let reply = &frame["response"];
        *stage = match (
            *stage,
            reply["request_id"].as_str(),
            reply["subtype"].as_str(),
        ) {
            (Stage::Initialize, Some("moss-init"), Some("success")) => Stage::SetMode,
            (Stage::SetMode, Some("moss-auto"), Some("success"))
                if reply["response"]["mode"] == "auto" =>
            {
                Stage::Ready
            }
            _ => Stage::Denied,
        };
    }
}

#[cfg(unix)]
fn set_nonblocking(fd: std::os::fd::RawFd) -> io::Result<()> {
    // SAFETY: fcntl F_GETFL/F_SETFL on an owned valid pipe descriptor.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    let rc = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
fn write_all_bounded<W: PipeWrite>(
    pipe: &mut W,
    data: &[u8],
    abort: &AtomicBool,
) -> io::Result<()> {
    let fd = pipe.as_raw_fd();
    set_nonblocking(fd)?;
    let mut written = 0usize;
    while written < data.len() {
        if abort.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "stdin write aborted",
            ));
        }
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLOUT,
            revents: 0,
        };
        // SAFETY: valid single pollfd on owned pipe fd with 50ms timeout.
        let rc = unsafe { libc::poll(&mut pfd, 1, 50) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if rc == 0 {
            continue;
        }
        if (pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "stdin closed"));
        }
        match pipe.write(&data[written..]) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::WriteZero, "stdin write zero")),
            Ok(n) => written += n,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => continue,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn write_all_bounded<W: PipeWrite>(
    pipe: &mut W,
    data: &[u8],
    _abort: &AtomicBool,
) -> io::Result<()> {
    pipe.write_all(data)
}

/// Claude can silently select Manual. Withhold the prompt until the CLI confirms
/// the effective mode, using the SDK's initialize and set_permission_mode messages.
pub(super) struct Input<W> {
    pipe: Option<W>,
    bytes: Vec<u8>,
    pub auto: Option<Arc<AutoCheck>>,
    sent_mode: bool,
    started: Instant,
    abort_write: Arc<AtomicBool>,
    written: bool,
    writer: Option<thread::JoinHandle<io::Result<()>>>,
}
impl<W: PipeWrite> Input<W> {
    pub fn new(pipe: W, bytes: &[u8], auto: bool) -> Self {
        Self {
            pipe: Some(pipe),
            bytes: bytes.to_vec(),
            auto: auto.then(|| Arc::new(AutoCheck(Mutex::new(Stage::Initialize)))),
            sent_mode: false,
            started: Instant::now(),
            abort_write: Arc::new(AtomicBool::new(false)),
            writer: None,
            written: false,
        }
    }

    fn send_task(&mut self) {
        let mut pipe = self.pipe.take().expect("task submitted once");
        let bytes = std::mem::take(&mut self.bytes);
        let stream = self.auto.is_some();
        let abort = Arc::clone(&self.abort_write);
        self.writer = Some(thread::spawn(move || {
            let payload = if !stream {
                bytes
            } else {
                let task = std::str::from_utf8(&bytes).map_err(io::Error::other)?;
                let mut line = json!({
                    "type": "user",
                    "session_id": "",
                    "parent_tool_use_id": null,
                    "message": {"role": "user", "content": task}
                })
                .to_string();
                line.push('\n');
                line.into_bytes()
            };
            write_all_bounded(&mut pipe, &payload, &abort)
        }));
    }

    pub fn start(&mut self) -> io::Result<()> {
        if self.auto.is_some()
            && let Some(pipe) = &mut self.pipe
        {
            writeln!(
                pipe,
                "{}",
                json!({"type":"control_request","request_id":"moss-init","request":{"subtype":"initialize"}})
            )?;
        }
        Ok(())
    }

    // Called by the supervisor after the live permission check. Only two
    // fixed, small control frames are written here. Task writes stay off-thread.
    // Right before emitting the task body in auto mode, `live_check` must run a
    // fresh uncached permission/config/turn verification.
    pub fn advance(&mut self, live_check: &dyn Fn() -> bool) -> Advance {
        // stdout can revoke auto while the writer is active or after stdin closes.
        if self
            .auto
            .as_ref()
            .is_some_and(|auto| *auto.0.lock().unwrap_or_else(|e| e.into_inner()) == Stage::Denied)
        {
            return Advance::AutoUnavailable;
        }
        if self.written {
            return Advance::Continue;
        }
        if let Some(writer) = &self.writer {
            if !writer.is_finished() {
                return Advance::Continue;
            }
            self.written = matches!(self.writer.take().unwrap().join(), Ok(Ok(())));
            return if self.written {
                Advance::Sent
            } else {
                Advance::WriteFailed
            };
        }
        let Some(auto) = self.auto.clone() else {
            if !live_check() {
                return Advance::Cancelled;
            }
            self.send_task();
            return Advance::Continue;
        };
        let mut state = auto.0.lock().unwrap_or_else(|e| e.into_inner());
        if *state == Stage::Sent {
            return Advance::Continue;
        }
        if self.started.elapsed() >= Duration::from_secs(15) {
            return Advance::AutoUnavailable;
        }
        match *state {
            Stage::Denied => Advance::AutoUnavailable,
            Stage::SetMode if !self.sent_mode => {
                self.sent_mode = true;
                let pipe = self.pipe.as_mut().expect("before task");
                if writeln!(
                    pipe,
                    "{}",
                    json!({"type":"control_request","request_id":"moss-auto",
                    "request":{"subtype":"set_permission_mode","mode":"auto"}})
                )
                .is_ok()
                {
                    Advance::Continue
                } else {
                    Advance::AutoUnavailable
                }
            }
            Stage::Ready => {
                if !live_check() {
                    *state = Stage::Denied;
                    return Advance::Cancelled;
                }
                *state = Stage::Sent;
                drop(state);
                self.send_task();
                Advance::Continue
            }
            _ => Advance::Continue,
        }
    }

    pub fn abort_write(&self) {
        self.abort_write.store(true, Ordering::Release);
    }

    pub fn confirmed(&self) -> bool {
        self.auto
            .as_ref()
            .is_none_or(|a| *a.0.lock().unwrap_or_else(|e| e.into_inner()) == Stage::Sent)
    }

    pub fn wrote(self) -> bool {
        self.written || self.writer.is_some_and(|w| matches!(w.join(), Ok(Ok(()))))
    }
}

#[derive(Default)]
pub(super) struct Output {
    pub buffer: String,
    pub truncated: bool,
}
impl Output {
    pub(super) fn add_line(&mut self, bytes: &[u8], too_long: bool) {
        if too_long {
            self.truncated = true;
        }
        let message = String::from_utf8_lossy(bytes);
        let lowered = message.to_ascii_lowercase();
        let denied = [
            "authorization",
            "bearer ",
            "token",
            "password",
            "secret",
            "api_key",
            "apikey",
            "sk-",
            "cookie",
            ".env",
        ];
        let line = if denied.iter().any(|word| lowered.contains(word)) {
            "[redacted]".to_owned()
        } else {
            message
                .chars()
                .filter(|c| *c == '\t' || !c.is_control())
                .collect::<String>()
        };
        let space = MAX_OUTPUT_BYTES.saturating_sub(self.buffer.len());
        if space == 0 {
            self.truncated = true;
            return;
        }
        let mut append = line;
        append.push('\n');
        if append.len() > space {
            self.truncated = true;
            let end = append
                .char_indices()
                .map(|(offset, _)| offset)
                .take_while(|offset| *offset <= space)
                .last()
                .unwrap_or(0);
            self.buffer.push_str(&append[..end]);
        } else {
            self.buffer.push_str(&append);
        }
    }
}

#[cfg(not(unix))]
pub(super) fn drain<R: Read>(
    mut input: R,
    auto: Option<Arc<AutoCheck>>,
    collector: Arc<Mutex<Output>>,
    progress: Option<Arc<AgentLiveProgress>>,
) -> io::Result<()> {
    let mut buffer = [0u8; 8192];
    let mut line = Vec::with_capacity(4096);
    let mut too_long = false;
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        let mut chunk_lines = 0u64;
        for &byte in &buffer[..n] {
            if byte == b'\n' {
                chunk_lines += 1;
                if let Some(check) = &auto {
                    check.observe(&line, too_long);
                }
                let mut out = collector.lock().unwrap_or_else(|e| e.into_inner());
                out.add_line(&line, too_long);
                line.clear();
                too_long = false;
            } else if line.len() < MAX_OUTPUT_LINE_BYTES {
                line.push(byte);
            } else {
                too_long = true;
            }
        }
        if let Some(progress) = &progress {
            progress.record_chunk(chunk_lines);
        }
    }
    if !line.is_empty() || too_long {
        collector
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .add_line(&line, too_long);
        if let Some(progress) = &progress {
            progress.record_chunk(1);
        }
    }
    Ok(())
}

/// Unix 端带截止时间的非阻塞管道排空：子进程退出后若孤儿仍占着输出管道写端，
/// 到达 `stop_at` 截止时间立即关闭读端并干净退出线程，绝不无限挂起或泄漏读线程。
#[cfg(unix)]
pub(super) fn drain_unix<R: Read + std::os::fd::AsRawFd>(
    mut input: R,
    auto: Option<Arc<AutoCheck>>,
    collector: Arc<Mutex<Output>>,
    progress: Option<Arc<AgentLiveProgress>>,
    stop_at: Arc<Mutex<Option<Instant>>>,
) -> io::Result<bool> {
    let fd = input.as_raw_fd();
    set_nonblocking(fd)?;
    let mut buffer = [0u8; 8192];
    let mut line = Vec::with_capacity(4096);
    let mut too_long = false;
    let mut timed_out = false;

    'outer: loop {
        let deadline = *stop_at.lock().unwrap_or_else(|e| e.into_inner());
        let poll_ms: libc::c_int = match deadline {
            None => 50,
            Some(limit) => {
                let remain = limit.saturating_duration_since(Instant::now());
                if remain.is_zero() {
                    timed_out = true;
                    break 'outer;
                }
                remain.as_millis().min(50) as libc::c_int
            }
        };
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: valid single pollfd on owned pipe fd with bounded timeout.
        let rc = unsafe { libc::poll(&mut pfd, 1, poll_ms) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if rc == 0 {
            continue;
        }
        loop {
            // A continuously writing orphan might never yield WouldBlock.
            if stop_at
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some_and(|end| Instant::now() >= end)
            {
                timed_out = true;
                break 'outer;
            }
            match input.read(&mut buffer) {
                Ok(0) => break 'outer,
                Ok(n) => {
                    let mut chunk_lines = 0u64;
                    for &byte in &buffer[..n] {
                        if byte == b'\n' {
                            chunk_lines += 1;
                            if let Some(check) = &auto {
                                check.observe(&line, too_long);
                            }
                            let mut out = collector.lock().unwrap_or_else(|e| e.into_inner());
                            out.add_line(&line, too_long);
                            line.clear();
                            too_long = false;
                        } else if line.len() < MAX_OUTPUT_LINE_BYTES {
                            line.push(byte);
                        } else {
                            too_long = true;
                        }
                    }
                    if let Some(progress) = &progress {
                        progress.record_chunk(chunk_lines);
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
    }

    if !line.is_empty() || too_long {
        collector
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .add_line(&line, too_long);
        if let Some(progress) = &progress {
            progress.record_chunk(1);
        }
    }
    if timed_out {
        let mut out = collector.lock().unwrap_or_else(|e| e.into_inner());
        out.truncated = true;
    }
    Ok(timed_out)
}

#[test]
fn auto_revocation_takes_priority_over_completed_writer() {
    let mut input = Input::new(tempfile::tempfile().unwrap(), b"fixture", true);
    let auto = input.auto.clone().unwrap();
    input.start().unwrap();
    auto.observe(
        br#"{"type":"control_response","response":{"request_id":"moss-init","subtype":"success"}}"#,
        false,
    );
    assert_eq!(input.advance(&|| true), Advance::Continue);
    auto.observe(br#"{"type":"control_response","response":{"request_id":"moss-auto","subtype":"success","response":{"mode":"auto"}}}"#, false);
    assert_eq!(input.advance(&|| true), Advance::Continue);
    let began = Instant::now();
    while input.advance(&|| true) == Advance::Continue {
        assert!(began.elapsed() < Duration::from_secs(2));
        thread::sleep(Duration::from_millis(1));
    }
    assert!(input.written);
    auto.observe(br#"{"type":"system","permissionMode":"plan"}"#, false);
    assert_eq!(input.advance(&|| true), Advance::AutoUnavailable);
}
