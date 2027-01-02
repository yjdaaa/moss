//! n71 常连模式（2026-11-08 用户决定：“那你先用这个模式做吧”）：MOSS 内置的精简 MQTT 服务端 + UDP 语音。
//!
//! 官方固件（`78/xiaozhi-esp32`）收到的 OTA 回复里有 `mqtt` 段时改用 MQTT：开机联网就连上控制通道并自动重连，
//! 不说话时也处理服务端发来的 MCP、表情、提示等消息；唤醒后经 MQTT 发 hello 申请 UDP 语音通道，
//! MOSS 回 UDP 地址与本轮随机 AES 密钥 / nonce。设备不订阅任何主题，MOSS 直接把下行消息写到它的连接上。
//! 认证沿用 WebSocket 的设备 token：OTA 只给已允许的设备下发 MQTT 用户名（设备编号）与密码（token）。

pub(crate) mod codec;
pub(crate) mod udp;

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::sync::mpsc::{Sender, UnboundedReceiver, UnboundedSender, channel, unbounded_channel};
use tokio::time::Instant;

use crate::state::{DiagCategory, EventRecord};
use crate::{DeviceStatus, DeviceVisit, Shared, unix_now};
use codec::Packet;
use udp::{UdpChannel, UdpHub};

/// 设备上行 JSON 的发布主题（OTA 下发给设备，MOSS 不校验主题名）。
pub const PUBLISH_TOPIC: &str = "device-server";
/// 设备 MQTT 心跳间隔（秒）：缩短至 30 秒（1.5 倍 = 45 秒兜底），配合会话层主动存活探测避免断电长时间假在线。
pub const KEEPALIVE_SECS: u16 = 30;
const MAX_EFFECTIVE_KEEPALIVE_SECS: u64 = 600;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const OUTGOING_QUEUE_CAP: usize = 256;

/// MQTT 底层连接结束原因，用于区分正常断开与断电/掉线超时。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MqttDisconnect {
    PeerClosed,
    HeartbeatTimeout,
    IoError,
    SendFailed,
}

impl MqttDisconnect {
    pub(crate) fn as_reason(self) -> &'static str {
        match self {
            Self::PeerClosed => "设备关闭了连接",
            Self::HeartbeatTimeout => "心跳超时，设备无响应",
            Self::IoError => "连接出错",
            Self::SendFailed => "发送失败",
        }
    }
}

/// 连接层交给会话的一条设备消息。
pub(crate) enum LinkEvent {
    Text(String),
    Audio(Vec<u8>),
}

enum OutgoingItem {
    Packet(Vec<u8>),
    GuardedPacket {
        bytes: Vec<u8>,
        guard: crate::ConfirmedWriteGuard,
        marks_dispatched: bool,
    },
    Flush(tokio::sync::oneshot::Sender<()>),
}

/// 会话看到的常连模式设备连接。
pub(crate) struct MqttLink {
    incoming: UnboundedReceiver<LinkEvent>,
    outgoing: Sender<OutgoingItem>,
    audio: Arc<Mutex<Option<Arc<UdpChannel>>>>,
    hub: Arc<UdpHub>,
    topic: String,
    epoch: Instant,
    last_inbound_ns: Arc<AtomicU64>,
    close_reason: Arc<Mutex<Option<MqttDisconnect>>>,
    writer_failed: Arc<AtomicBool>,
    closed_notify: Arc<Notify>,
}

impl MqttLink {
    pub(crate) async fn recv(&mut self) -> Option<axum::extract::ws::Message> {
        use axum::extract::ws::Message;
        let notified = self.closed_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.writer_failed.load(Ordering::Acquire) {
            return None;
        }
        let event = tokio::select! {
            biased;
            event = self.incoming.recv() => event?,
            _ = &mut notified => return None,
        };
        let elapsed_ns = self.epoch.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        self.last_inbound_ns.store(elapsed_ns, Ordering::Release);
        Some(match event {
            LinkEvent::Text(text) => Message::Text(text.into()),
            LinkEvent::Audio(opus) => Message::Binary(opus.into()),
        })
    }

    pub(crate) fn last_inbound_at(&self) -> Instant {
        self.epoch + Duration::from_nanos(self.last_inbound_ns.load(Ordering::Acquire))
    }

    pub(crate) fn close_reason(&self) -> &'static str {
        self.close_reason
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .unwrap_or(MqttDisconnect::PeerClosed)
            .as_reason()
    }

    pub(crate) fn send_text(&self, text: &str) -> bool {
        self.send_text_guarded(text, None) == Some(true)
    }

    pub(crate) fn send_text_guarded(
        &self,
        text: &str,
        guard: Option<(crate::ConfirmedWriteGuard, bool)>,
    ) -> Option<bool> {
        if self.writer_failed.load(Ordering::Acquire) {
            return None;
        }
        let bytes = codec::publish(&self.topic, text.as_bytes());
        match guard {
            Some((g, marks_dispatched)) => {
                if !g.can_write_now() {
                    g.mark_skipped_unsent();
                    return Some(false);
                }
                self.outgoing
                    .try_send(OutgoingItem::GuardedPacket {
                        bytes,
                        guard: g,
                        marks_dispatched,
                    })
                    .ok()
                    .map(|()| true)
            }
            None => self
                .outgoing
                .try_send(OutgoingItem::Packet(bytes))
                .ok()
                .map(|()| true),
        }
    }

    /// 将刷写屏障排在当前已入队报文之后：底层 `writer_task` 把此前报文全部 `write_all` + `flush` 到 TCP 后通知调用方。
    pub(crate) fn enqueue_flush(&self) -> Option<tokio::sync::oneshot::Receiver<()>> {
        if self.writer_failed.load(Ordering::Acquire) {
            return None;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.outgoing
            .try_send(OutgoingItem::Flush(tx))
            .ok()
            .map(|()| rx)
    }

    pub(crate) async fn send_audio(&self, opus: &[u8]) {
        let channel = self.audio.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(channel) = channel {
            self.hub.send(&channel, opus).await;
        }
    }

    pub(crate) fn audio_open(&self) -> bool {
        self.audio
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
    }

    pub(crate) fn close_audio(&self, session_id: &str, notify: bool) {
        let channel = self.audio.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(channel) = channel {
            self.hub.close(&channel);
        }
        if notify {
            let goodbye = json!({ "type": "goodbye", "session_id": session_id });
            self.send_text(&goodbye.to_string());
        }
    }
}

/// 接受设备的 MQTT 连接（有界并发，防止局域网洪泛无限制创建任务）。
pub(crate) async fn serve(
    shared: Arc<Shared>,
    listener: TcpListener,
    hub: Arc<UdpHub>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    const MAX_MQTT_CONNECTIONS: usize = 64;
    let permits = Arc::new(tokio::sync::Semaphore::new(MAX_MQTT_CONNECTIONS));
    loop {
        let accepted = tokio::select! {
            _ = shutdown.wait_for(|stop| *stop) => return,
            accepted = listener.accept() => accepted,
        };
        let Ok((stream, peer)) = accepted else {
            continue;
        };
        let Ok(permit) = permits.clone().try_acquire_owned() else {
            drop(stream);
            continue;
        };
        let _ = stream.set_nodelay(true);
        let shared = shared.clone();
        let hub = hub.clone();
        tokio::spawn(async move {
            let _permit = permit;
            handle(shared, stream, peer, hub).await;
        });
    }
}

fn reject_event(shared: &Shared, peer: SocketAddr, text: String, hint: &str) {
    shared.state.event(
        EventRecord::warn(
            DiagCategory::Device,
            format!("常连模式拒绝连接（{}）：{text}", peer.ip()),
        )
        .hint(hint),
    );
}

async fn handle(shared: Arc<Shared>, stream: TcpStream, peer: SocketAddr, hub: Arc<UdpHub>) {
    let local_ip = stream
        .local_addr()
        .map(|a| a.ip())
        .unwrap_or(IpAddr::from([127, 0, 0, 1]));
    let (mut reader, mut writer) = stream.into_split();
    let connect = match tokio::time::timeout(CONNECT_TIMEOUT, codec::read_packet(&mut reader)).await
    {
        Ok(Ok(Some(Packet::Connect(connect)))) => connect,
        _ => return,
    };
    let device_id = connect.username.clone().unwrap_or_default();
    let client_id = connect.client_id.clone();
    let token = connect.password.clone().unwrap_or_default();
    if device_id.is_empty() {
        let _ = writer.write_all(&codec::connack(4)).await;
        reject_event(
            &shared,
            peer,
            "没有带设备编号".into(),
            "设备的常连设置不完整：重启设备，让它重新从 MOSS 获取设置",
        );
        return;
    }
    let visit = DeviceVisit {
        device_id: device_id.clone(),
        client_id: client_id.clone(),
        model: String::new(),
        firmware_version: String::new(),
        ip: peer.ip().to_string(),
    };
    let registry = shared.registry.clone();
    let status = match tokio::task::spawn_blocking(move || registry.seen(&visit)).await {
        Ok(Err(error)) if error == laser_runtime::RuntimeDb::VOICE_DEVICE_CONFLICT_LIMIT => {
            let _ = writer.write_all(&codec::connack(5)).await;
            shared
                .state
                .event(crate::ota::registration_error("常连设备登记失败", &error));
            return;
        }
        result => result.ok().and_then(Result::ok),
    };
    let token_ok = status == Some(DeviceStatus::Allowed)
        && shared
            .signer
            .verify(&token, &client_id, &device_id, unix_now());
    if !token_ok {
        let _ = writer.write_all(&codec::connack(5)).await;
        reject_event(
            &shared,
            peer,
            format!("设备 {device_id} 未允许或授权已失效"),
            "在语音中心允许这台设备后重启它；授权超过 30 天也要重启一次，让它从 MOSS 拿新的授权",
        );
        return;
    }
    let Ok(session_id) = crate::session::random_id() else {
        let _ = writer.write_all(&codec::connack(3)).await;
        reject_event(
            &shared,
            peer,
            format!("设备 {device_id} 会话建立失败：操作系统安全随机源不可用"),
            "重启 MOSS 或操作系统后重试",
        );
        return;
    };
    let (registry, d, c, s) = (
        shared.registry.clone(),
        device_id.clone(),
        client_id.clone(),
        session_id.clone(),
    );
    let opened = tokio::task::spawn_blocking(move || {
        let allowed = registry.open_session(&d, &c, &s)?;
        let text_font = registry.device_text_font(&d);
        Ok::<_, String>((allowed, text_font))
    })
    .await;
    let (lease, text_font_cap) = match opened {
        Ok(Ok((allowed, text_font))) => (
            crate::SessionLease {
                allowed,
                registry: shared.registry.clone(),
                session: session_id.clone(),
            },
            text_font,
        ),
        _ => {
            let _ = tokio::time::timeout(WRITE_TIMEOUT, writer.write_all(&codec::connack(5))).await;
            return;
        }
    };
    if !matches!(
        tokio::time::timeout(WRITE_TIMEOUT, writer.write_all(&codec::connack(0))).await,
        Ok(Ok(()))
    ) {
        return;
    }

    let epoch = Instant::now();
    let last_inbound_ns = Arc::new(AtomicU64::new(0));
    let close_reason: Arc<Mutex<Option<MqttDisconnect>>> = Arc::new(Mutex::new(None));
    let writer_failed = Arc::new(AtomicBool::new(false));
    let closed_notify = Arc::new(Notify::new());
    let writer_reason = close_reason.clone();
    let writer_failed_flag = writer_failed.clone();
    let writer_notify = closed_notify.clone();
    let (out_tx, mut out_rx) = channel::<OutgoingItem>(OUTGOING_QUEUE_CAP);
    let writer_task = tokio::spawn(async move {
        while let Some(item) = out_rx.recv().await {
            if !write_outgoing_item(&mut writer, item).await {
                writer_reason
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get_or_insert(MqttDisconnect::SendFailed);
                writer_failed_flag.store(true, Ordering::Release);
                writer_notify.notify_one();
                break;
            }
        }
        let _ = tokio::time::timeout(Duration::from_secs(2), writer.shutdown()).await;
    });
    let (in_tx, in_rx) = unbounded_channel::<LinkEvent>();
    let audio: Arc<Mutex<Option<Arc<UdpChannel>>>> = Arc::new(Mutex::new(None));
    let reader_task = tokio::spawn(read_loop(ReaderCtx {
        shared: shared.clone(),
        hub: hub.clone(),
        audio: audio.clone(),
        incoming: in_tx,
        outgoing: out_tx.clone(),
        device_id: device_id.clone(),
        session_id: session_id.clone(),
        topic: format!("devices/p2p/{client_id}"),
        device_ip: peer.ip(),
        local_ip,
        keep_alive: connect.keep_alive,
        epoch,
        last_inbound_ns: last_inbound_ns.clone(),
        close_reason: close_reason.clone(),
        reader,
    }));
    let link = MqttLink {
        incoming: in_rx,
        outgoing: out_tx,
        audio: audio.clone(),
        hub: hub.clone(),
        topic: format!("devices/p2p/{client_id}"),
        epoch,
        last_inbound_ns,
        close_reason,
        writer_failed,
        closed_notify,
    };
    crate::session::serve_session(
        shared.clone(),
        crate::link::Link::Mqtt(link),
        crate::session::SessionStart {
            device_id,
            client_id,
            session_id,
            ip: peer.ip().to_string(),
            version: 1,
            uplink_rate: 16_000,
            device_mcp: true,
            vision_host: Some(local_ip.to_string()),
            vision_token: Some(token),
            transport: "mqtt",
            lease,
            hello: None,
            text_font_cap,
        },
    )
    .await;
    reader_task.abort();
    if let Some(channel) = audio.lock().unwrap_or_else(|p| p.into_inner()).take() {
        hub.close(&channel);
    }
    writer_task.abort();
}

struct ReaderCtx {
    shared: Arc<Shared>,
    hub: Arc<UdpHub>,
    audio: Arc<Mutex<Option<Arc<UdpChannel>>>>,
    incoming: UnboundedSender<LinkEvent>,
    outgoing: Sender<OutgoingItem>,
    device_id: String,
    session_id: String,
    topic: String,
    device_ip: IpAddr,
    local_ip: IpAddr,
    keep_alive: u16,
    epoch: Instant,
    last_inbound_ns: Arc<AtomicU64>,
    close_reason: Arc<Mutex<Option<MqttDisconnect>>>,
    reader: tokio::net::tcp::OwnedReadHalf,
}

/// 设备 → MOSS：应答 QoS、心跳与订阅；hello 时开 UDP 通道并回地址与密钥；其余 JSON 交给会话。
async fn read_loop(mut ctx: ReaderCtx) {
    // 规范要求 1.5 倍心跳内没有任何报文即可断开；keep_alive=0 或超大值统一收敛至上限，防半开死连占死并发槽位
    let effective_keepalive = if ctx.keep_alive == 0 {
        u64::from(KEEPALIVE_SECS)
    } else {
        u64::from(ctx.keep_alive).min(MAX_EFFECTIVE_KEEPALIVE_SECS)
    };
    let idle_limit = Duration::from_secs(effective_keepalive * 3 / 2);
    let set_reason = |reason: MqttDisconnect| {
        ctx.close_reason
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_or_insert(reason);
    };
    loop {
        let next = match tokio::time::timeout(idle_limit, codec::read_packet(&mut ctx.reader)).await
        {
            Ok(next) => next,
            Err(_) => {
                set_reason(MqttDisconnect::HeartbeatTimeout);
                break;
            }
        };
        let packet = match next {
            Ok(Some(packet)) => packet,
            Ok(None) => {
                set_reason(MqttDisconnect::PeerClosed);
                break;
            }
            Err(_) => {
                set_reason(MqttDisconnect::IoError);
                break;
            }
        };
        let elapsed_ns = ctx.epoch.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        ctx.last_inbound_ns.store(elapsed_ns, Ordering::Release);
        match packet {
            Packet::Publish {
                qos,
                packet_id,
                payload,
                ..
            } => {
                let ack = match (qos, packet_id) {
                    (1, Some(id)) => Some(codec::puback(id)),
                    (2, Some(id)) => Some(codec::pubrec(id)),
                    _ => None,
                };
                if let Some(frame) = ack
                    && ctx.outgoing.try_send(OutgoingItem::Packet(frame)).is_err()
                {
                    set_reason(MqttDisconnect::SendFailed);
                    break;
                }
                let Ok(text) = String::from_utf8(payload) else {
                    continue;
                };
                let kind = serde_json::from_str::<Value>(&text)
                    .ok()
                    .and_then(|v| v["type"].as_str().map(str::to_owned));
                match kind.as_deref() {
                    Some("hello") => on_hello(&ctx, &text),
                    Some("goodbye") => {
                        if let Some(channel) =
                            ctx.audio.lock().unwrap_or_else(|p| p.into_inner()).take()
                        {
                            ctx.hub.close(&channel);
                        }
                        ctx.shared
                            .state
                            .set_audio_channel_open(&ctx.session_id, false);
                    }
                    _ => {}
                }
                if ctx.incoming.send(LinkEvent::Text(text)).is_err() {
                    break;
                }
            }
            Packet::PubRel(id) => {
                if ctx
                    .outgoing
                    .try_send(OutgoingItem::Packet(codec::pubcomp(id)))
                    .is_err()
                {
                    set_reason(MqttDisconnect::SendFailed);
                    break;
                }
            }
            Packet::Subscribe { packet_id, topics } => {
                if ctx
                    .outgoing
                    .try_send(OutgoingItem::Packet(codec::suback(packet_id, topics)))
                    .is_err()
                {
                    set_reason(MqttDisconnect::SendFailed);
                    break;
                }
            }
            Packet::Unsubscribe(id) => {
                if ctx
                    .outgoing
                    .try_send(OutgoingItem::Packet(codec::unsuback(id)))
                    .is_err()
                {
                    set_reason(MqttDisconnect::SendFailed);
                    break;
                }
            }
            Packet::PingReq => {
                if ctx
                    .outgoing
                    .try_send(OutgoingItem::Packet(codec::pingresp()))
                    .is_err()
                {
                    set_reason(MqttDisconnect::SendFailed);
                    break;
                }
            }
            Packet::Disconnect | Packet::Connect(_) => {
                set_reason(MqttDisconnect::PeerClosed);
                break;
            }
            Packet::Other(_) => {}
        }
    }
    if let Some(channel) = ctx.audio.lock().unwrap_or_else(|p| p.into_inner()).take() {
        ctx.hub.close(&channel);
    }
}

/// 设备唤醒后申请语音通道：新开 UDP 通道（旧的作废），回 UDP 地址与本轮随机密钥。
fn on_hello(ctx: &ReaderCtx, text: &str) {
    let hello: Value = serde_json::from_str(text).unwrap_or_default();
    let channel = match ctx.hub.open(ctx.device_ip, ctx.incoming.clone()) {
        Ok(channel) => channel,
        Err(reason) => {
            if let Some(previous) = ctx.audio.lock().unwrap_or_else(|p| p.into_inner()).take() {
                ctx.hub.close(&previous);
            }
            ctx.shared
                .state
                .set_audio_channel_open(&ctx.session_id, false);
            ctx.shared.state.event(
                EventRecord::error(
                    DiagCategory::Audio,
                    format!("设备 {} 打开 UDP 语音通道失败：{reason}", ctx.device_id),
                )
                .hint("拒绝下发全零或重复密钥；请重试唤醒或重启 MOSS"),
            );
            return;
        }
    };
    let previous = ctx
        .audio
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .replace(channel.clone());
    if let Some(previous) = previous {
        ctx.hub.close(&previous);
    }
    ctx.shared
        .state
        .set_audio_channel_open(&ctx.session_id, true);
    // MQTT 常连设备唤醒开 UDP 语音通道时同步预连云端 Jev（复用 60 秒节流、零密钥、零重试）。
    if let Some(filter) = ctx
        .shared
        .config
        .conversation
        .as_ref()
        .and_then(|conversation| conversation.snapshot_pipeline().jev_filter.clone())
    {
        filter.preconnect();
    }
    let reply = json!({
        "type": "hello",
        "transport": "udp",
        "session_id": ctx.session_id,
        "audio_params": {
            "format": "opus",
            "sample_rate": ctx.shared.config.downlink_sample_rate,
            "channels": 1,
            "frame_duration": 60,
        },
        "udp": {
            "server": ctx.local_ip.to_string(),
            "port": ctx.hub.local_port(),
            "key": channel.key_hex(),
            "nonce": channel.nonce_hex(),
        },
    });
    let _ = ctx.outgoing.try_send(OutgoingItem::Packet(codec::publish(
        &ctx.topic,
        reply.to_string().as_bytes(),
    )));
    // 握手快照：桌面端「设备信息」据此显示连接方式与设备端 AEC
    let snapshot = json!({
        "protocol_version": hello["version"],
        "transport": "mqtt+udp",
        "audio": hello["audio_params"],
        "mcp": hello["features"]["mcp"].as_bool().unwrap_or(true),
        "aec": hello["features"]["aec"].as_bool().unwrap_or(false),
        "glyph_push": hello["features"]["glyph_push"].as_bool().unwrap_or(false),
        "text_font": hello.get("text_font").cloned().unwrap_or(Value::Null),
    })
    .to_string();
    let (registry, device) = (ctx.shared.registry.clone(), ctx.device_id.clone());
    tokio::task::spawn_blocking(move || {
        registry.device_snapshot(&device, crate::SNAPSHOT_HELLO, &snapshot);
    });
}

trait GuardedWriter: tokio::io::AsyncWrite + Unpin {
    async fn wait_writable(&mut self) -> std::io::Result<()>;
}

impl GuardedWriter for tokio::net::tcp::OwnedWriteHalf {
    async fn wait_writable(&mut self) -> std::io::Result<()> {
        tokio::net::tcp::OwnedWriteHalf::writable(self).await
    }
}

async fn write_outgoing_item<W: GuardedWriter>(writer: &mut W, item: OutgoingItem) -> bool {
    write_outgoing_item_with_timeout(writer, item, WRITE_TIMEOUT).await
}

async fn write_outgoing_item_with_timeout<W: GuardedWriter>(
    writer: &mut W,
    item: OutgoingItem,
    write_timeout: Duration,
) -> bool {
    match item {
        OutgoingItem::Packet(bytes) => {
            matches!(
                tokio::time::timeout(write_timeout, writer.write_all(&bytes)).await,
                Ok(Ok(()))
            ) && writer.flush().await.is_ok()
        }
        OutgoingItem::GuardedPacket {
            bytes,
            guard,
            marks_dispatched,
        } => {
            if !guard.can_write_now() {
                guard.mark_skipped_unsent();
                return true;
            }
            let wait_cap = guard.deadline.min(Instant::now() + write_timeout);
            match tokio::time::timeout_at(wait_cap, writer.wait_writable()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => {
                    guard.mark_skipped_unsent();
                    return false;
                }
                Err(_) => {
                    let request_expired = !guard.can_write_now();
                    guard.mark_skipped_unsent();
                    return request_expired;
                }
            }
            if !guard.try_begin_write(marks_dispatched) {
                return true;
            }
            let write_cap = guard.deadline.min(Instant::now() + write_timeout);
            matches!(
                tokio::time::timeout_at(write_cap, async {
                    writer.write_all(&bytes).await?;
                    writer.flush().await
                })
                .await,
                Ok(Ok(()))
            )
        }
        OutgoingItem::Flush(ack) => {
            if writer.flush().await.is_ok() {
                let _ = ack.send(());
                true
            } else {
                false
            }
        }
    }
}

#[cfg(test)]
mod writer_guard_tests {
    use super::*;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use tokio::io::AsyncReadExt;

    impl GuardedWriter for tokio::io::DuplexStream {
        async fn wait_writable(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct DelayedWritableWriter {
        writable_after: Duration,
        buf: Vec<u8>,
    }

    impl tokio::io::AsyncWrite for DelayedWritableWriter {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            data: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            self.buf.extend_from_slice(data);
            Poll::Ready(Ok(data.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    impl GuardedWriter for DelayedWritableWriter {
        async fn wait_writable(&mut self) -> std::io::Result<()> {
            tokio::time::sleep(self.writable_after).await;
            Ok(())
        }
    }

    #[tokio::test]
    async fn guarded_packet_skips_write_after_cancel_timeout_or_revoke_and_preserves_link() {
        let (mut writer, mut reader) = tokio::io::duplex(1024);
        let (out_tx, mut out_rx) = channel::<OutgoingItem>(8);

        // 1) 入队时仍有效，但真正写出前调用方已超时取消 -> 绝不写出任何字节、不标记 dispatched
        let state_cancelled = crate::ConfirmedWriteState::new();
        let skipped_cancelled = Arc::new(AtomicBool::new(false));
        out_tx
            .try_send(OutgoingItem::GuardedPacket {
                bytes: b"reboot-after-cancel".to_vec(),
                guard: crate::ConfirmedWriteGuard {
                    deadline: Instant::now() + Duration::from_secs(5),
                    state: state_cancelled.clone(),
                    permission: Arc::new(AtomicBool::new(true)),
                    skipped_unsent: skipped_cancelled.clone(),
                },
                marks_dispatched: true,
            })
            .unwrap();
        assert!(!state_cancelled.cancel_and_was_dispatched());

        // 2) 入队后在队列里过了截止时刻 -> 绝不写出
        let state_expired = crate::ConfirmedWriteState::new();
        let skipped_expired = Arc::new(AtomicBool::new(false));
        out_tx
            .try_send(OutgoingItem::GuardedPacket {
                bytes: b"volume-after-deadline".to_vec(),
                guard: crate::ConfirmedWriteGuard {
                    deadline: Instant::now() - Duration::from_millis(1),
                    state: state_expired.clone(),
                    permission: Arc::new(AtomicBool::new(true)),
                    skipped_unsent: skipped_expired.clone(),
                },
                marks_dispatched: true,
            })
            .unwrap();

        // 3) 正常未过期且有效的指令 -> 正常写出并原子置位 DISPATCHED
        let state_ok = crate::ConfirmedWriteState::new();
        out_tx
            .try_send(OutgoingItem::GuardedPacket {
                bytes: b"valid-command".to_vec(),
                guard: crate::ConfirmedWriteGuard {
                    deadline: Instant::now() + Duration::from_secs(5),
                    state: state_ok.clone(),
                    permission: Arc::new(AtomicBool::new(true)),
                    skipped_unsent: Arc::new(AtomicBool::new(false)),
                },
                marks_dispatched: true,
            })
            .unwrap();
        drop(out_tx);

        while let Some(item) = out_rx.recv().await {
            assert!(write_outgoing_item(&mut writer, item).await);
        }
        drop(writer);

        let mut wire = Vec::new();
        reader.read_to_end(&mut wire).await.unwrap();
        assert_eq!(
            wire, b"valid-command",
            "过期或取消的包不得有任何字节写入底层套接字"
        );
        assert!(!state_cancelled.was_dispatched());
        assert!(skipped_cancelled.load(Ordering::Acquire));
        assert!(!state_expired.was_dispatched());
        assert!(skipped_expired.load(Ordering::Acquire));
        assert!(state_ok.was_dispatched());
        assert!(
            state_ok.cancel_and_was_dispatched(),
            "已进入 DISPATCHED 后晚到的取消必须如实观测到已下发"
        );

        // 4) 套接字发送缓冲拥塞尚未可写时，不得提前认领 DISPATCHED；等可写期间截止时刻到期则 0 字节写出并标 skipped_unsent
        let mut congested = DelayedWritableWriter {
            writable_after: Duration::from_millis(80),
            buf: Vec::new(),
        };
        let state_congested = crate::ConfirmedWriteState::new();
        let skipped_congested = Arc::new(AtomicBool::new(false));
        assert!(
            write_outgoing_item(
                &mut congested,
                OutgoingItem::GuardedPacket {
                    bytes: b"late-stalled-command".to_vec(),
                    guard: crate::ConfirmedWriteGuard {
                        deadline: Instant::now() + Duration::from_millis(25),
                        state: state_congested.clone(),
                        permission: Arc::new(AtomicBool::new(true)),
                        skipped_unsent: skipped_congested.clone(),
                    },
                    marks_dispatched: true,
                },
            )
            .await
        );
        assert!(
            congested.buf.is_empty(),
            "套接字等可写期间过了截止时间，绝不能在截止时间后把指令写出"
        );
        assert!(!state_congested.was_dispatched());
        assert!(skipped_congested.load(Ordering::Acquire));

        // 5) 当请求截止时间长于底层套接字单帧写超时（如 device_control_timeout=20s > WRITE_TIMEOUT=15s）且套接字卡死时：
        //    不得误标 DISPATCHED，且须返回 false 触发底层连接断开清理
        let mut wedged = DelayedWritableWriter {
            writable_after: Duration::from_millis(200),
            buf: Vec::new(),
        };
        let state_wedged = crate::ConfirmedWriteState::new();
        let skipped_wedged = Arc::new(AtomicBool::new(false));
        assert!(
            !write_outgoing_item_with_timeout(
                &mut wedged,
                OutgoingItem::GuardedPacket {
                    bytes: b"wedged-socket-command".to_vec(),
                    guard: crate::ConfirmedWriteGuard {
                        deadline: Instant::now() + Duration::from_secs(5),
                        state: state_wedged.clone(),
                        permission: Arc::new(AtomicBool::new(true)),
                        skipped_unsent: skipped_wedged.clone(),
                    },
                    marks_dispatched: true,
                },
                Duration::from_millis(25),
            )
            .await,
            "底层套接字可写等待超 WRITE_TIMEOUT 时应返回 false 断开死连接"
        );
        assert!(wedged.buf.is_empty());
        assert!(
            !state_wedged.was_dispatched(),
            "0 字节写出时即使请求自身尚未过 deadline 也绝不得伪标 DISPATCHED"
        );
        assert!(skipped_wedged.load(Ordering::Acquire));
    }
}
