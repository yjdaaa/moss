//! Both native runners use the same bounded drains and Claude SDK control exchange.
use super::{AgentLiveProgress, MAX_OUTPUT_BYTES, MAX_OUTPUT_LINE_BYTES};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Initialize,
    SetMode,
    Ready,
    Sent,
    Denied,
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

/// Claude can silently select Manual. Withhold the prompt until the CLI confirms
/// the effective mode, using the SDK's initialize and set_permission_mode messages.
pub(super) struct Input<W> {
    pipe: Option<W>,
    bytes: Vec<u8>,
    pub auto: Option<Arc<AutoCheck>>,
    sent_mode: bool,
    started: Instant,
    writer: Option<thread::JoinHandle<io::Result<()>>>,
}
impl<W: Write + Send + 'static> Input<W> {
    pub fn new(pipe: W, bytes: &[u8], auto: bool) -> Self {
        let mut input = Self {
            pipe: Some(pipe),
            bytes: bytes.to_vec(),
            auto: auto.then(|| Arc::new(AutoCheck(Mutex::new(Stage::Initialize)))),
            sent_mode: false,
            started: Instant::now(),
            writer: None,
        };
        if !auto {
            input.send_task();
        }
        input
    }

    fn send_task(&mut self) {
        let mut pipe = self.pipe.take().expect("task submitted once");
        let bytes = std::mem::take(&mut self.bytes);
        let stream = self.auto.is_some();
        self.writer = Some(thread::spawn(move || {
            if !stream {
                return pipe.write_all(&bytes);
            }
            let task = std::str::from_utf8(&bytes).map_err(io::Error::other)?;
            writeln!(
                pipe,
                "{}",
                json!({"type":"user","session_id":"","parent_tool_use_id":null,
                "message":{"role":"user","content":task}})
            )
        }));
    }

    pub fn start(&mut self) -> io::Result<()> {
        if let Some(pipe) = &mut self.pipe {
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
    pub fn advance(&mut self) -> bool {
        let Some(auto) = self.auto.clone() else {
            return true;
        };
        let mut state = auto.0.lock().unwrap_or_else(|e| e.into_inner());
        if *state == Stage::Sent {
            return true;
        }
        if self.started.elapsed() >= Duration::from_secs(15) {
            return false;
        }
        match *state {
            Stage::Denied => return false,
            Stage::SetMode if !self.sent_mode => {
                self.sent_mode = true;
                let pipe = self.pipe.as_mut().expect("before task");
                return writeln!(
                    pipe,
                    "{}",
                    json!({"type":"control_request","request_id":"moss-auto",
                    "request":{"subtype":"set_permission_mode","mode":"auto"}})
                )
                .is_ok();
            }
            Stage::Ready => {
                *state = Stage::Sent;
                self.send_task();
            }
            _ => {}
        }
        true
    }

    pub fn confirmed(&self) -> bool {
        self.auto
            .as_ref()
            .is_none_or(|a| *a.0.lock().unwrap_or_else(|e| e.into_inner()) == Stage::Sent)
    }
    pub fn wrote(self) -> bool {
        self.writer.is_some_and(|w| matches!(w.join(), Ok(Ok(()))))
    }
}

#[derive(Default)]
pub(super) struct Output {
    pub buffer: String,
    pub truncated: bool,
}
impl Output {
    fn add_line(&mut self, bytes: &[u8], too_long: bool) {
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
