//! n163 常连待机语音通知：计时提醒、加工结束等在常连模式待机时让设备直接说出来（官方固件 2.5.0 起的 `notify`）。
//!
//! 合成放到后台任务里做，不卡会话主循环（设备唤醒后 10 秒内等不到服务端 hello 就会放弃）；合成好后经本设备的
//! 即时请求通道交回会话，会话确认设备仍待机再下发 `notify`。`notify` 没有回执：设备来取音频才算收到，
//! [`crate::notify_audio::NOTIFY_FETCH_GRACE`] 内没来取就改发原来的屏幕提示，提醒不会被悄悄吞掉。

use super::*;
use crate::notify_audio::{
    NOTIFY_FETCH_GRACE, NOTIFY_MIN_FIRMWARE, NOTIFY_SYNTH_TIMEOUT, firmware_supports_notify,
    ogg_opus, subtitles_for,
};

type DeviceRequests =
    std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, crate::DeviceRequestHandle>>>;

/// 按设备号把结果交给它当前的会话：合成或等取音频期间设备断线重连换了会话，提醒照样送到新会话。
fn send_to_current_session(requests: &DeviceRequests, device: &str, request: crate::DeviceRequest) {
    let sender = requests
        .lock()
        .ok()
        .and_then(|map| map.get(device).map(|handle| handle.sender.clone()));
    match sender {
        Some(sender) => {
            if sender.send(request).is_err() {
                laser_runtime::app_log::warn(
                    "moss-voice",
                    format!("设备 {device} 的会话已关闭，待机通知未送达"),
                );
            }
        }
        None => laser_runtime::app_log::warn(
            "moss-voice",
            format!("设备 {device} 已离线，待机通知未送达"),
        ),
    }
}

impl<'a> Session<'a> {
    /// 这台设备当前会话的即时请求通道（后台任务用它把结果交回会话）。
    fn own_request_sender(&self) -> Option<UnboundedSender<crate::DeviceRequest>> {
        self.shared
            .device_requests
            .lock()
            .ok()?
            .get(self.device_id)
            .filter(|handle| handle.session_id == self.session_id)
            .map(|handle| handle.sender.clone())
    }

    /// 常连待机（语音通道没开）且配了对话模型时，在后台合成并交给设备待机语音通知，返回 `true`；
    /// 返回 `false` 时调用方照旧发屏幕提示。固件不支持、合成失败时后台任务会改发 `alert`。
    pub(super) fn spawn_standby_notify(
        &self,
        socket: &crate::link::Link,
        speech: &str,
        alert: &ServerMessage,
    ) -> bool {
        if !self.mqtt || socket.audio_open() || speech.trim().is_empty() {
            return false;
        }
        let Some(conversation) = self.conversation.clone() else {
            return false;
        };
        if self.own_request_sender().is_none() {
            return false;
        }
        let requests = self.shared.device_requests.clone();
        let registry = self.shared.registry.clone();
        let store = self.shared.notify_store.clone();
        let device = self.device_id.to_owned();
        let speech = speech.to_owned();
        let alert = alert.clone();
        tokio::spawn(async move {
            let fallback = |reason: String| crate::DeviceRequest::StandbyAlert {
                alert: alert.clone(),
                reason,
            };
            let send = |request| send_to_current_session(&requests, &device, request);
            let lookup = device.clone();
            let version =
                tokio::task::spawn_blocking(move || registry.device_firmware_version(&lookup))
                    .await
                    .ok()
                    .flatten();
            if !version.as_deref().is_some_and(firmware_supports_notify) {
                send(fallback(format!(
                    "固件 {} 不支持待机语音通知，需要 {NOTIFY_MIN_FIRMWARE} 以上",
                    version
                        .as_deref()
                        .filter(|v| !v.is_empty())
                        .unwrap_or("版本未知")
                )));
                return;
            }
            let pcm =
                match tokio::time::timeout(NOTIFY_SYNTH_TIMEOUT, conversation.notice_pcm(&speech))
                    .await
                {
                    Ok(Ok(pcm)) => pcm,
                    Ok(Err(error)) => {
                        send(fallback(format!("待机语音通知合成失败：{error}")));
                        return;
                    }
                    Err(_) => {
                        send(fallback(format!(
                            "待机语音通知合成超过 {} 秒",
                            NOTIFY_SYNTH_TIMEOUT.as_secs()
                        )));
                        return;
                    }
                };
            let duration_ms = pcm.samples.len() as u64 * 1000 / u64::from(pcm.sample_rate.max(1));
            let encoded =
                tokio::task::spawn_blocking(move || ogg_opus(&pcm.samples, pcm.sample_rate))
                    .await
                    .map_err(|_| "编码任务异常退出".to_owned())
                    .and_then(|result| result)
                    .and_then(|ogg| store.stage(&device, ogg));
            let request = match encoded {
                Ok(token) => crate::DeviceRequest::StandbyNotify {
                    token,
                    speech,
                    duration_ms,
                    alert: alert.clone(),
                },
                Err(error) => fallback(format!("待机语音通知打包失败：{error}")),
            };
            send(request);
        });
        true
    }

    /// 后台合成好了：设备仍待机就下发 `notify` 并盯着它来取音频；已经开始对话则按语音轮次播或改发屏幕提示。
    pub(super) async fn deliver_standby_notify(
        &mut self,
        socket: &mut crate::link::Link,
        token: String,
        speech: String,
        duration_ms: u64,
        alert: ServerMessage,
    ) -> Result<(), String> {
        if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
            self.event("设备授权已撤销：待机语音通知不再下发");
            return Ok(());
        }
        if socket.audio_open() {
            // 与计时提醒同一套占用判断：用户正在说、手动聆听或放音乐时不插播，改发屏幕提示。
            if self.busy()
                || self.conversation.is_none()
                || self.timer_listening_occupied()
                || self.music.as_ref().is_some_and(|m| m.active())
            {
                return self
                    .deliver_standby_alert(socket, alert, "设备正在对话".into())
                    .await;
            }
            self.event("待机语音通知合成期间设备已开始对话：改为直接播报");
            self.start_turn(
                TurnInput::Say {
                    text: speech,
                    close: false,
                },
                TurnKind::Notice,
            );
            return Ok(());
        }
        let url = format!(
            "http://{}:{}/xiaozhi/notify/{token}.ogg",
            self.preview_http_host(),
            self.shared.http_port
        );
        let message = ServerMessage::Notify {
            audio_url: url,
            subtitles: subtitles_for(&speech, duration_ms),
        };
        if !send_json(socket, &message).await {
            return Err("发送失败".into());
        }
        self.shared.state.event_in_flow(
            EventRecord::info(
                DiagCategory::Device,
                format!("常连待机：已让设备直接说出通知（notify）：{speech}"),
            )
            .source(crate::DiagSource::Xiaozhi)
            .app_log_text("常连待机：已让设备直接说出通知"),
            device_flow(self.device_id),
        );
        {
            let store = self.shared.notify_store.clone();
            let requests = self.shared.device_requests.clone();
            let device = self.device_id.to_owned();
            tokio::spawn(async move {
                tokio::time::sleep(NOTIFY_FETCH_GRACE).await;
                if !store.was_fetched(&token) {
                    send_to_current_session(
                        &requests,
                        &device,
                        crate::DeviceRequest::StandbyAlert {
                            alert,
                            reason: format!(
                                "设备 {} 秒内没来取通知音频（固件可能不支持或设备正忙）",
                                NOTIFY_FETCH_GRACE.as_secs()
                            ),
                        },
                    );
                }
            });
        }
        Ok(())
    }

    /// 待机语音通知用不了：改发屏幕提示（与 n71 原有行为一致），并记下原因。
    pub(super) async fn deliver_standby_alert(
        &mut self,
        socket: &mut crate::link::Link,
        alert: ServerMessage,
        reason: String,
    ) -> Result<(), String> {
        if !self.permission.load(std::sync::atomic::Ordering::Acquire) {
            self.event("设备授权已撤销：待机屏幕提示不再下发");
            return Ok(());
        }
        if !send_json(socket, &alert).await {
            return Err("发送失败".into());
        }
        self.shared.state.event_in_flow(
            EventRecord::info(
                DiagCategory::Device,
                format!("常连待机：已改在屏幕上提示（{reason}）"),
            )
            .source(crate::DiagSource::Xiaozhi),
            device_flow(self.device_id),
        );
        Ok(())
    }
}
