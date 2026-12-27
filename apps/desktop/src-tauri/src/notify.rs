//! 系统通知（融合技术书 r89，2026-12-05）：MOSS 窗口不在前台时，用系统通知提醒“有事要回来看”。
//!
//! 只做展示和回到窗口，不执行任何动作：
//! - 页面只能传 `{ category, count }`，类别是封闭集合，正文由本文件按类别拼成固定中文，
//!   所以通知里不可能带对话原文、密钥、文件名或审批细节。
//! - 官方插件 `tauri-plugin-notification` 自带的前端命令不授权给任何页面（与更新、对话框插件同一做法），
//!   页面只能经本文件的 `desktop_notify`，且命令内固定主窗口来源。
//! - 窗口此刻在前台就不发（以操作系统的窗口状态为准，页面判断只是省一次调用）。
//! - 点通知回到主窗口并向页面发 `moss:notification-click`（只带类别），由页面导航到对应位置；
//!   点击本身不批准、不启停任何东西。
//! - 平台不支持（移动端）或系统拒绝时静默返回 `shown: false`，页面里的提示照常显示。

use serde::Deserialize;
use serde_json::{Value, json};

/// 前端调用的命令（build.rs 登记与 capability 授权测试核对）。
#[cfg(test)]
pub const COMMANDS: [&str; 1] = ["desktop_notify"];

/// 点击通知后发给页面的事件名，载荷只有 `{ category }`。
#[cfg(desktop)]
const CLICK_EVENT: &str = "moss:notification-click";

/// 通知类别：封闭集合，页面传来的其他值一律反序列化失败。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Category {
    Approvals,
    JobAbnormal,
    JobDone,
    VoiceStopped,
    VoiceStartFailed,
    PrepDone,
    PrepFailed,
    DeviceAccess,
    LowDisk,
    PushDone,
    PushFailed,
    VoiceCamera,
}

impl Category {
    #[cfg(any(desktop, test))]
    const ALL: [Category; 12] = [
        Category::Approvals,
        Category::JobAbnormal,
        Category::JobDone,
        Category::VoiceStopped,
        Category::VoiceStartFailed,
        Category::PrepDone,
        Category::PrepFailed,
        Category::DeviceAccess,
        Category::LowDisk,
        Category::PushDone,
        Category::PushFailed,
        Category::VoiceCamera,
    ];

    #[cfg(any(desktop, test))]
    pub(crate) fn id(self) -> &'static str {
        match self {
            Category::Approvals => "approvals",
            Category::JobAbnormal => "job-abnormal",
            Category::JobDone => "job-done",
            Category::VoiceStopped => "voice-stopped",
            Category::VoiceStartFailed => "voice-start-failed",
            Category::PrepDone => "prep-done",
            Category::PrepFailed => "prep-failed",
            Category::DeviceAccess => "device-access",
            Category::LowDisk => "low-disk",
            Category::PushDone => "push-done",
            Category::PushFailed => "push-failed",
            Category::VoiceCamera => "voice-camera",
        }
    }

    #[cfg(any(desktop, test))]
    fn from_id(id: &str) -> Option<Category> {
        Category::ALL
            .into_iter()
            .find(|category| category.id() == id)
    }

    /// 通知正文：类别加数量，没有别的。数量只用在“批准请求”和“新设备”两类。
    #[cfg(any(desktop, test))]
    pub(crate) fn text(self, count: Option<u32>) -> String {
        let count = count.unwrap_or(1).clamp(1, 99);
        match self {
            Category::Approvals => format!("有 {count} 个请求等待批准"),
            Category::JobAbnormal => "雕刻异常停止，请到设备旁检查".to_owned(),
            Category::JobDone => "雕刻已完成".to_owned(),
            Category::VoiceStopped => "内置语音服务已停止".to_owned(),
            Category::VoiceStartFailed => "内置语音服务启动失败".to_owned(),
            Category::PrepDone => "后台准备已完成".to_owned(),
            Category::PrepFailed => "后台准备失败".to_owned(),
            Category::DeviceAccess => format!("有 {count} 台新设备请求接入"),
            Category::LowDisk => "磁盘空间不足，已暂停保存录音".to_owned(),
            Category::PushDone => "设备推送已完成".to_owned(),
            Category::PushFailed => "设备推送没有确认结果".to_owned(),
            Category::VoiceCamera => "已按语音指令用摄像头拍了一张".to_owned(),
        }
    }
}

/// 页面能传的全部内容。多余字段一律拒绝，防止以后悄悄加进自由文本。
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NotifyInput {
    category: Category,
    #[serde(default)]
    count: Option<u32>,
}

#[cfg(desktop)]
fn window_in_front(window: &tauri::WebviewWindow) -> bool {
    window.is_focused().unwrap_or(false)
        && window.is_visible().unwrap_or(false)
        && !window.is_minimized().unwrap_or(false)
}

/// 启动时登记点击处理：点通知把主窗口带到前台，并告诉页面点的是哪一类。
#[cfg(desktop)]
pub(crate) fn install_click_handler(app: &tauri::App) {
    use tauri::{Emitter, Manager};
    use tauri_plugin_notification::NotificationExt;

    let handle = app.handle().clone();
    let result = app.notification().on_action(move |performed| {
        let Some(window) = handle.get_webview_window("main") else {
            return;
        };
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        let category = performed
            .notification()
            .and_then(|notification| notification.extra().get("category"))
            .and_then(Value::as_str)
            .and_then(Category::from_id);
        let _ = handle.emit_to(
            "main",
            CLICK_EVENT,
            json!({ "category": category.map(Category::id) }),
        );
    });
    if let Err(error) = result {
        laser_runtime::app_log::warn("desktop", format!("登记系统通知点击处理失败：{error}"));
    }
}

/// 显示一条系统通知；返回 `{ shown, reason? }`，不因通知失败报错。
#[tauri::command]
pub async fn desktop_notify(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    input: NotifyInput,
) -> Result<Value, String> {
    crate::require_trusted_app_window(&window, "桌面通知")?;
    #[cfg(desktop)]
    let result = {
        use tauri_plugin_notification::{NotificationExt, PermissionState};

        if window_in_front(&window) {
            return Ok(json!({ "shown": false, "reason": "focused" }));
        }
        let notification = app.notification();
        let mut permission = notification.permission_state().ok();
        if permission != Some(PermissionState::Granted) {
            permission = notification.request_permission().ok();
        }
        if permission != Some(PermissionState::Granted) {
            return Ok(json!({ "shown": false, "reason": "denied" }));
        }
        let shown = notification
            .builder()
            .title("MOSS")
            .body(input.category.text(input.count))
            .extra("category", input.category.id())
            .show();
        Ok(match shown {
            Ok(()) => json!({ "shown": true }),
            Err(_) => json!({ "shown": false, "reason": "failed" }),
        })
    };
    #[cfg(mobile)]
    let result = {
        let _ = (app, input);
        Ok(json!({ "shown": false, "reason": "unsupported" }))
    };
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_category_text_is_fixed_and_short() {
        for category in Category::ALL {
            let text = category.text(Some(3));
            assert!(!text.is_empty() && text.chars().count() <= 24, "{text}");
            assert_eq!(Category::from_id(category.id()), Some(category));
        }
        assert_eq!(Category::Approvals.text(Some(3)), "有 3 个请求等待批准");
        assert_eq!(Category::DeviceAccess.text(None), "有 1 台新设备请求接入");
        assert_eq!(
            Category::VoiceCamera.text(None),
            "已按语音指令用摄像头拍了一张"
        );
        // 数量只做展示，越界按 1..=99 收口
        assert_eq!(Category::Approvals.text(Some(0)), "有 1 个请求等待批准");
        assert_eq!(Category::Approvals.text(Some(5000)), "有 99 个请求等待批准");
    }

    #[test]
    fn input_only_accepts_a_known_category_and_a_count() {
        let ok: NotifyInput =
            serde_json::from_value(json!({"category": "approvals", "count": 2})).unwrap();
        assert_eq!(ok.category, Category::Approvals);
        let cam: NotifyInput = serde_json::from_value(json!({"category": "voice-camera"})).unwrap();
        assert_eq!(cam.category, Category::VoiceCamera);
        // 页面不能带正文、标题或别的字段，也不能传未知类别
        for bad in [
            json!({"category": "approvals", "body": "对话原文"}),
            json!({"category": "approvals", "title": "x"}),
            json!({"category": "unknown"}),
            json!({"body": "x"}),
        ] {
            assert!(serde_json::from_value::<NotifyInput>(bad).is_err());
        }
    }

    /// 前端回退用的正文（`alertsState.js`）必须与这里一致，否则桌面与浏览器提示会各说各话。
    #[test]
    fn frontend_notification_text_matches_rust_text() {
        let frontend = include_str!("../../../../frontend/src/shared/alerts/alertsState.js");
        for category in Category::ALL {
            let text = category.text(Some(2));
            let expected = text.replace('2', "${count}");
            assert!(
                frontend.contains(&expected) || frontend.contains(&text),
                "alertsState.js 缺少通知正文 {text}"
            );
            assert!(
                frontend.contains(&format!("\"{}\"", category.id())),
                "alertsState.js 缺少类别 {}",
                category.id()
            );
        }
    }

    #[test]
    fn command_pins_the_main_window_first() {
        let source = include_str!("notify.rs");
        let start = source.find("pub async fn desktop_notify(").unwrap();
        let body = &source[start..start + source[start..].find("\n}\n").unwrap()];
        let open_brace = body.find("{\n").unwrap();
        assert!(
            body[open_brace..]
                .trim_start_matches("{\n")
                .trim_start()
                .starts_with("crate::require_trusted_app_window(&window,"),
            "desktop_notify 必须在函数首行固定主窗口来源"
        );
    }
}
