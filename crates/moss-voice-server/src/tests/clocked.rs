//! 受控时钟下的假设备：会话与设备同处一个单线程运行时，走内存连接，不经过系统网络。
//!
//! 播放节奏测试量的是“服务端按什么间隔发帧”。用真实时钟量时，机器忙得把整个进程停住一下，
//! 量到的就是系统调度而不是播放逻辑。这里在说完话之后暂停时钟：运行时没事可做才跳到下一个定时点，
//! 量出的间隔只由代码决定，与机器快慢无关。
use std::future::IntoFuture;
use std::net::SocketAddr;

use futures_util::{SinkExt, StreamExt};
use tokio::io::DuplexStream;
use tokio_tungstenite::WebSocketStream;

use super::*;

/// 只交出一条内存连接的监听器。
struct OneConnection(Option<DuplexStream>);

const PEER: ([u8; 4], u16) = ([127, 0, 0, 1], 1);

impl axum::serve::Listener for OneConnection {
    type Io = DuplexStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.0.take() {
            Some(io) => (io, PEER.into()),
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(PEER.into())
    }
}

pub(super) struct ClockedDevice {
    // 先于 runtime 释放：连接里有注册在运行时上的唤醒器
    socket: WebSocketStream<DuplexStream>,
    runtime: tokio::runtime::Runtime,
    version: u32,
}

impl ClockedDevice {
    /// 连上 `server` 的会话路由并完成握手（设备已允许、不声明自带 MCP）。
    pub(super) fn connect(server: &VoiceServer, registry: &FakeRegistry, version: u32) -> Self {
        registry.set(DEVICE, DeviceStatus::Allowed);
        let token = TokenSigner::new(SECRET.to_vec()).issue(CLIENT, DEVICE, unix_now());
        let mut request = "ws://127.0.0.1/xiaozhi/v1/".into_client_request().unwrap();
        for (name, value) in device_headers(Some(&token), version) {
            request.headers_mut().insert(name, value.parse().unwrap());
        }
        let router = crate::session::router(server.shared.clone()).layer(
            axum::extract::connect_info::MockConnectInfo(SocketAddr::from(PEER)),
        );
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let socket = runtime.block_on(async {
            let (client, served) = tokio::io::duplex(1 << 20);
            tokio::spawn(axum::serve(OneConnection(Some(served)), router).into_future());
            tokio_tungstenite::client_async(request, client)
                .await
                .unwrap()
                .0
        });
        let mut device = Self {
            socket,
            runtime,
            version,
        };
        device.send_json(&hello_text(version, false));
        assert_eq!(device.read_json()["type"], "hello");
        device
    }

    pub(super) fn send(&mut self, message: Message) {
        self.runtime.block_on(self.socket.send(message)).unwrap();
    }

    pub(super) fn send_json(&mut self, text: &str) {
        self.send(Message::text(text.to_owned()));
    }

    pub(super) fn send_audio(&mut self, frames: &[Vec<u8>]) {
        for (index, frame) in frames.iter().enumerate() {
            self.send(Message::binary(
                encode_frame(self.version, frame, index as u32 * 60).unwrap(),
            ));
        }
    }

    /// 按住说话 `ms` 毫秒后松开。
    pub(super) fn speak_manual(&mut self, ms: u32) {
        self.send_json(r#"{"type":"listen","state":"start","mode":"manual"}"#);
        self.send_audio(&uplink(&tone(UP, 300.0, ms, 8000.0)));
        self.send_json(r#"{"type":"listen","state":"stop"}"#);
    }

    /// 从此刻起时钟只随定时点前进。判停在独立系统线程里跑，要等它做完（收到识别文字）才能调用。
    pub(super) fn control_clock(&mut self) {
        self.runtime.block_on(async { tokio::time::pause() });
    }

    /// 下一条消息与它到达的时刻。
    pub(super) fn read(&mut self) -> (Instant, Message) {
        self.runtime.block_on(async {
            let message = self.socket.next().await.expect("连接已断开").unwrap();
            (tokio::time::Instant::now().into_std(), message)
        })
    }

    pub(super) fn read_json(&mut self) -> Value {
        match self.read().1 {
            Message::Text(text) => serde_json::from_str(text.as_str()).unwrap(),
            other => panic!("期望文本消息，收到 {other:?}"),
        }
    }

    /// 收到识别文字后接管时钟，再收下整段回放直到 `tts stop`（含识别文字，保持顺序）。
    pub(super) fn collect_reply(&mut self) -> Vec<(Instant, Message)> {
        let first = self.read();
        self.control_clock();
        let mut items = vec![first];
        loop {
            let (at, message) = self.read();
            let stop = tts_state(&message).as_deref() == Some("stop");
            items.push((at, message));
            if stop {
                return items;
            }
        }
    }
}

/// `tts` 消息的 `state`；其他消息为 `None`。
pub(super) fn tts_state(message: &Message) -> Option<String> {
    let Message::Text(text) = message else {
        return None;
    };
    let value: Value = serde_json::from_str(text.as_str()).unwrap();
    (value["type"] == "tts").then(|| value["state"].as_str().unwrap().to_owned())
}
