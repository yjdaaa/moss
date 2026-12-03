//! n71 会话底下的设备连接：WebSocket（唤醒时才连，文字与音频同一条连接）或
//! MQTT + UDP 常连模式（控制消息走 MQTT 一直连着，音频只在唤醒后走加密 UDP）。
//! 会话层只用 `recv` / `send` 和下面几个查询，不关心是哪一种。

use axum::extract::ws::{Message, WebSocket};

use crate::mqtt::MqttLink;

pub(crate) enum Link {
    Ws(Option<WebSocket>),
    Mqtt(MqttLink),
}

fn closed() -> axum::Error {
    axum::Error::new(std::io::Error::new(
        std::io::ErrorKind::BrokenPipe,
        "设备连接已关闭",
    ))
}

impl Link {
    pub(crate) async fn recv(&mut self) -> Option<Result<Message, axum::Error>> {
        match self {
            Self::Ws(Some(socket)) => socket.recv().await,
            Self::Ws(None) => None,
            Self::Mqtt(link) => link.recv().await.map(Ok),
        }
    }

    pub(crate) async fn send(&mut self, message: Message) -> Result<(), axum::Error> {
        match self {
            Self::Ws(Some(socket)) => socket.send(message).await,
            Self::Ws(None) => Err(closed()),
            Self::Mqtt(link) => match message {
                Message::Text(text) => {
                    if link.send_text(text.as_str()) {
                        Ok(())
                    } else {
                        Err(closed())
                    }
                }
                Message::Binary(opus) => {
                    link.send_audio(&opus).await;
                    Ok(())
                }
                // MQTT 连接由外层在会话结束后关闭
                _ => Ok(()),
            },
        }
    }

    pub(crate) async fn send_text_guarded(
        &mut self,
        text: &str,
        guard: Option<(crate::ConfirmedWriteGuard, bool)>,
    ) -> Result<bool, axum::Error> {
        match self {
            Self::Ws(socket) => {
                if let Some((ref g, marks_dispatched)) = guard {
                    if !g.try_begin_write(marks_dispatched) {
                        return Ok(false);
                    }
                    // A cancelled send can leave a frame buffered in the WebSocket. Keep
                    // ownership here so teardown cannot flush it after a failed send.
                    let mut sending = socket.take().ok_or_else(closed)?;
                    match tokio::time::timeout_at(
                        g.deadline,
                        sending.send(Message::Text(text.to_owned().into())),
                    )
                    .await
                    {
                        Ok(res) => res?,
                        Err(_) => return Err(closed()),
                    }
                    *socket = Some(sending);
                    return Ok(true);
                }
                socket
                    .as_mut()
                    .ok_or_else(closed)?
                    .send(Message::Text(text.to_owned().into()))
                    .await?;
                Ok(true)
            }
            Self::Mqtt(link) => match link.send_text_guarded(text, guard) {
                Some(enqueued) => Ok(enqueued),
                None => Err(closed()),
            },
        }
    }

    /// 常连模式（MQTT）。
    pub(crate) fn is_mqtt(&self) -> bool {
        matches!(self, Self::Mqtt(_))
    }

    /// 语音通道是否开着：WebSocket 连着就算开着；常连模式只在设备唤醒（发了 hello）后才开。
    pub(crate) fn audio_open(&self) -> bool {
        match self {
            Self::Ws(socket) => socket.is_some(),
            Self::Mqtt(link) => link.audio_open(),
        }
    }

    /// 常连模式结束这一轮对话：发 `goodbye` 让设备关掉语音通道，控制通道保持在线。
    /// `notify` 为假表示设备自己先说了 goodbye，不再回发。
    pub(crate) fn end_audio(&mut self, session_id: &str, notify: bool) {
        if let Self::Mqtt(link) = self {
            link.close_audio(session_id, notify);
        }
    }

    /// 传输层（含 MQTT `PINGREQ`）最近一次收到对端报文的时刻；WebSocket 帧直接经 `recv` 上送会话，返回 `None`。
    pub(crate) fn last_link_inbound(&self) -> Option<tokio::time::Instant> {
        match self {
            Self::Ws(_) => None,
            Self::Mqtt(link) => Some(link.last_inbound_at()),
        }
    }

    /// `recv()` 返回 `None` 时的断开原因（区分设备主动断开与断电心跳超时/读写出错）。
    pub(crate) fn close_reason(&self) -> &'static str {
        match self {
            Self::Ws(_) => "设备关闭了连接",
            Self::Mqtt(link) => link.close_reason(),
        }
    }

    /// 常连模式（MQTT）向写队列追加一次 TCP `flush` 屏障，供无设备端 MCP 的操作等待实际写完套接字。
    pub(crate) fn enqueue_mqtt_flush(&self) -> Option<tokio::sync::oneshot::Receiver<()>> {
        match self {
            Self::Ws(_) => None,
            Self::Mqtt(link) => link.enqueue_flush(),
        }
    }
}
