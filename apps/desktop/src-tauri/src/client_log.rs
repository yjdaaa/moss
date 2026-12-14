//! 前端异常上报与打开运行日志文件夹（仅限受信任主窗口，含启动失败打包页）。

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;

#[cfg(test)]
pub const COMMANDS: [&str; 2] = ["report_frontend_error", "open_app_log_dir"];

const MAX_REPORTS_PER_MINUTE: u32 = 30;
const RATE_WINDOW: Duration = Duration::from_secs(60);
const MAX_KIND_CHARS: usize = 24;
const MAX_NAME_CHARS: usize = 80;
const MAX_MESSAGE_CHARS: usize = 300;
const MAX_STACK_CHARS: usize = 1200;
const MAX_ROUTE_CHARS: usize = 200;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrontendErrorPayload {
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub stack: Option<String>,
    #[serde(default)]
    pub route: Option<String>,
}

struct RateLimiter {
    window_start: Instant,
    accepted: u32,
    dropped: u64,
}

impl RateLimiter {
    fn new(now: Instant) -> Self {
        Self {
            window_start: now,
            accepted: 0,
            dropped: 0,
        }
    }

    /// 返回 `Some(此前丢弃条数)` 表示放行，`None` 表示已触发每分钟限流并计入丢弃。
    fn check(&mut self, now: Instant) -> Option<u64> {
        if now.duration_since(self.window_start) >= RATE_WINDOW {
            self.window_start = now;
            self.accepted = 0;
        }
        if self.accepted >= MAX_REPORTS_PER_MINUTE {
            self.dropped = self.dropped.saturating_add(1);
            return None;
        }
        self.accepted += 1;
        let prev_dropped = std::mem::take(&mut self.dropped);
        Some(prev_dropped)
    }
}

static FRONTEND_RATE_LIMITER: std::sync::OnceLock<Mutex<RateLimiter>> = std::sync::OnceLock::new();

fn clip_and_scrub(raw: &str, max_chars: usize) -> String {
    let scrubbed = laser_runtime::redact::scrub_diagnostic_text(raw);
    let collapsed: String = scrubbed
        .chars()
        .map(|c| match c {
            '\r' | '\n' | '\0' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let trimmed = collapsed.trim();
    if trimmed.chars().count() > max_chars {
        let mut out: String = trimmed.chars().take(max_chars).collect();
        out.push('…');
        out
    } else {
        trimmed.to_owned()
    }
}

fn format_frontend_error_line(payload: &FrontendErrorPayload, dropped_before: u64) -> String {
    let kind = clip_and_scrub(&payload.kind, MAX_KIND_CHARS);
    let name = clip_and_scrub(&payload.name, MAX_NAME_CHARS);
    let mut parts = Vec::with_capacity(5);
    if dropped_before > 0 {
        parts.push(format!("(限流略过 {dropped_before} 条)"));
    }
    parts.push(format!(
        "kind={} name={}",
        if kind.is_empty() { "error" } else { &kind },
        if name.is_empty() { "Error" } else { &name }
    ));
    if let Some(route) = payload.route.as_deref() {
        let clean = clip_and_scrub(route, MAX_ROUTE_CHARS);
        if !clean.is_empty() {
            parts.push(format!("route={clean}"));
        }
    }
    if let Some(message) = payload.message.as_deref() {
        let clean = clip_and_scrub(message, MAX_MESSAGE_CHARS);
        if !clean.is_empty() {
            parts.push(format!("msg={clean}"));
        }
    }
    if let Some(stack) = payload.stack.as_deref() {
        let clean = clip_and_scrub(stack, MAX_STACK_CHARS);
        if !clean.is_empty() {
            parts.push(format!("stack={clean}"));
        }
    }
    parts.join(" | ")
}

#[tauri::command]
pub fn report_frontend_error(
    window: tauri::WebviewWindow,
    payload: FrontendErrorPayload,
) -> Result<(), String> {
    crate::require_window_lifecycle_access(&window, "上报前端异常")?;
    let limiter =
        FRONTEND_RATE_LIMITER.get_or_init(|| Mutex::new(RateLimiter::new(Instant::now())));
    let allowed = {
        let mut guard = limiter
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.check(Instant::now())
    };
    if let Some(dropped_before) = allowed {
        let line = format_frontend_error_line(&payload, dropped_before);
        laser_runtime::app_log::error("frontend", line);
    }
    Ok(())
}

fn resolve_app_log_dir() -> Option<PathBuf> {
    laser_runtime::app_log::active_log_dir().or_else(|| {
        laser_runtime::RuntimeRoot::default_base()
            .ok()
            .map(|b| laser_runtime::app_log::log_dir(&b))
    })
}

fn open_app_log_dir_with(
    dir: Option<&Path>,
    open: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    if !cfg!(desktop) {
        return Err("当前平台不支持打开运行日志文件夹".into());
    }
    let Some(dir) = dir else {
        return Err("尚无运行日志，保存文件夹还未创建".into());
    };
    if !dir.is_dir() {
        return Err("尚无运行日志，保存文件夹还未创建".into());
    }
    open(dir)
}

#[tauri::command]
pub async fn open_app_log_dir(window: tauri::WebviewWindow) -> Result<(), String> {
    crate::require_window_lifecycle_access(&window, "打开运行日志文件夹")?;
    let dir = resolve_app_log_dir();
    tauri::async_runtime::spawn_blocking(move || {
        open_app_log_dir_with(dir.as_deref(), |path| {
            crate::export::open_in_file_manager(path, false)
        })
    })
    .await
    .map_err(|error| format!("打开运行日志文件夹失败：{error}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_fields_and_scrubs_payload() {
        let unknown = serde_json::from_str::<FrontendErrorPayload>(
            r#"{"kind":"error","name":"TypeError","extra":"nope"}"#,
        );
        assert!(unknown.is_err(), "未知字段必须被 deny_unknown_fields 拒绝");

        let payload: FrontendErrorPayload = serde_json::from_str(
            r#"{"kind":"error","name":"TypeError","message":"api_key=sk-1234567890abcdef\nboom","stack":"main.js:12:4","route":"/voice"}"#,
        )
        .unwrap();
        let line = format_frontend_error_line(&payload, 0);
        assert!(!line.contains("sk-1234567890abcdef"));
        assert!(!line.contains('\n'));
        assert!(line.contains("kind=error name=TypeError"));
        assert!(line.contains("route=/voice"));
    }

    #[test]
    fn rate_limiter_caps_at_30_per_minute_and_reports_dropped_count() {
        let start = Instant::now();
        let mut limiter = RateLimiter::new(start);
        for _ in 0..MAX_REPORTS_PER_MINUTE {
            assert_eq!(limiter.check(start), Some(0));
        }
        assert_eq!(limiter.check(start), None);
        assert_eq!(limiter.check(start), None);
        let after = start + RATE_WINDOW + Duration::from_secs(1);
        assert_eq!(limiter.check(after), Some(2));
    }

    #[cfg(desktop)]
    #[test]
    fn open_app_log_dir_does_not_create_missing_dir_or_leak_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("logs/app");
        let err =
            open_app_log_dir_with(Some(&missing), |_| panic!("不存在时不得打开")).unwrap_err();
        assert_eq!(err, "尚无运行日志，保存文件夹还未创建");
        assert!(!missing.exists());

        std::fs::create_dir_all(&missing).unwrap();
        let mut opened = None;
        open_app_log_dir_with(Some(&missing), |p| {
            opened = Some(p.to_path_buf());
            Ok(())
        })
        .unwrap();
        assert_eq!(opened.as_deref(), Some(missing.as_path()));
    }
}
