//! n71 常连模式：假 MQTT + UDP 设备（不连真实小智）走完 登录 → 不唤醒就在线并能调音量 → 唤醒对话 →
//! 空闲结束这一轮但保持在线 → 没在对话时加工结束改发提示 → 断开下线。
use super::*;
use crate::mqtt::codec;
use moss_voice_providers::BoxFuture;
use std::io::{Read, Write};
use std::net::UdpSocket;
use std::sync::atomic::{AtomicUsize, Ordering};

struct JobTools {
    payload: Arc<Mutex<Value>>,
    sending_polls: Arc<AtomicUsize>,
}

impl ToolExecutor for JobTools {
    fn tools(&self) -> Vec<ToolSpec> {
        Vec::new()
    }
    fn call<'a>(
        &'a self,
        _: &'a ToolContext,
        _: &'a str,
        _: &'a str,
    ) -> BoxFuture<'a, ToolOutcome> {
        Box::pin(async { ToolOutcome::Reply("{}".into()) })
    }
    fn recent_workflows<'a>(&'a self, _: &'a ToolContext) -> BoxFuture<'a, Option<Value>> {
        let payload = self.payload.clone();
        let sending_polls = self.sending_polls.clone();
        Box::pin(async move {
            let snap = payload.lock().unwrap().clone();
            if snap["workflows"]
                .as_array()
                .and_then(|items| items.first())
                .and_then(|w| w["status"].as_str())
                == Some("sending")
            {
                sending_polls.fetch_add(1, Ordering::SeqCst);
            }
            Some(snap)
        })
    }
}

/// 假设备的 MQTT 连接（阻塞读写）。
struct MqttDevice {
    stream: TcpStream,
}

impl MqttDevice {
    fn connect(port: u16, client: &str, user: &str, password: &str) -> (Self, u8) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .write_all(&codec::connect(client, user, password, 240))
            .unwrap();
        let mut device = Self { stream };
        let (header, body) = device.read_packet();
        assert_eq!(header, 0x20, "第一个回包是 CONNACK");
        (device, body[1])
    }

    fn read_packet(&mut self) -> (u8, Vec<u8>) {
        let mut first = [0u8; 1];
        self.stream.read_exact(&mut first).unwrap();
        let (mut len, mut shift) = (0usize, 0);
        loop {
            let mut byte = [0u8; 1];
            self.stream.read_exact(&mut byte).unwrap();
            len |= usize::from(byte[0] & 0x7F) << shift;
            if byte[0] & 0x80 == 0 {
                break;
            }
            shift += 7;
        }
        let mut body = vec![0u8; len];
        self.stream.read_exact(&mut body).unwrap();
        (first[0], body)
    }

    /// 读下一条下行 JSON（跳过 PUBACK 等）。
    fn read_json(&mut self) -> Value {
        loop {
            let (header, body) = self.read_packet();
            if header >> 4 == 3 {
                let topic_len = usize::from(u16::from_be_bytes([body[0], body[1]]));
                return serde_json::from_slice(&body[2 + topic_len..]).unwrap();
            }
        }
    }

    fn read_mcp(&mut self) -> Value {
        loop {
            let value = self.read_json();
            if value["type"] == "mcp" {
                return value["payload"].clone();
            }
        }
    }

    fn publish(&mut self, value: &Value) {
        self.stream
            .write_all(&codec::publish_qos1(
                crate::mqtt::PUBLISH_TOPIC,
                1,
                value.to_string().as_bytes(),
            ))
            .unwrap();
    }

    fn reply_mcp(&mut self, id: &Value, result: Value) {
        self.publish(&serde_json::json!({"type": "mcp", "payload": {"jsonrpc": "2.0", "id": id, "result": result}}));
    }
}

/// 假设备的 UDP 语音通道：按 hello 回复里的密钥 / nonce 收发，与固件同样的包格式。
struct UdpVoice {
    socket: UdpSocket,
    key: [u8; 16],
    nonce: [u8; 16],
    sequence: u32,
}

fn unhex(text: &str) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap();
    }
    out
}

impl UdpVoice {
    fn open(hello: &Value) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .connect(("127.0.0.1", hello["udp"]["port"].as_u64().unwrap() as u16))
            .unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        Self {
            socket,
            key: unhex(hello["udp"]["key"].as_str().unwrap()),
            nonce: unhex(hello["udp"]["nonce"].as_str().unwrap()),
            sequence: 0,
        }
    }

    fn send(&mut self, frames: &[Vec<u8>]) {
        for (index, opus) in frames.iter().enumerate() {
            self.sequence += 1;
            let packet = crate::mqtt::udp::seal(
                &self.key,
                &self.nonce,
                opus,
                index as u32 * 60,
                self.sequence,
            );
            self.socket.send(&packet).unwrap();
        }
    }

    /// 收一个下行包并解密，返回 (序号, Opus)；超时返回 None。
    fn recv(&self) -> Option<(u32, Vec<u8>)> {
        let mut buf = [0u8; 4096];
        let len = self.socket.recv(&mut buf).ok()?;
        let packet = &buf[..len];
        let (ssrc, sequence) =
            crate::mqtt::udp::parse_header(packet).expect("下行包格式与固件一致");
        assert_eq!(
            ssrc,
            [self.nonce[4], self.nonce[5], self.nonce[6], self.nonce[7]]
        );
        let mut iv = [0u8; 16];
        iv.copy_from_slice(&packet[..16]);
        let mut opus = packet[16..].to_vec();
        crate::mqtt::udp::crypt(&self.key, &iv, &mut opus);
        Some((sequence, opus))
    }
}

#[test]
fn mqtt_device_stays_online_without_wake_and_talks_over_encrypted_udp() {
    let payload = Arc::new(Mutex::new(serde_json::json!({ "workflows": [] })));
    let sending_polls = Arc::new(AtomicUsize::new(0));
    let conversation = Conversation::new(
        Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok("你好".to_owned())])),
            ..Default::default()
        }),
        Arc::new(FakeLlm {
            rounds: Mutex::new(VecDeque::from([say(&["你好，我在。"])])),
            ..Default::default()
        }),
        Arc::new(FakeTts::default()),
        Arc::new(JobTools {
            payload: payload.clone(),
            sending_polls: sending_polls.clone(),
        }),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            playback_start_ms: 80,
            idle_timeout: Duration::from_millis(700),
            job_poll_interval: Duration::from_millis(60),
            mqtt: Some(crate::MqttConfig {
                port: 0,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let ports = server.mqtt_ports().expect("常连模式已开启");
    assert_eq!(server.status().mqtt_port, Some(ports.port));

    // OTA：待允许的设备拿不到 mqtt 段；允许后拿到，用户名是设备编号、密码是 token
    let (_, pending) = ota(&server, Some(DEVICE));
    assert!(pending.get("mqtt").is_none(), "{pending}");
    registry.set(DEVICE, DeviceStatus::Allowed);
    let (_, body) = ota(&server, Some(DEVICE));
    let mqtt = &body["mqtt"];
    assert_eq!(mqtt["endpoint"], format!("127.0.0.1:{}", ports.port));
    assert_eq!(mqtt["username"], DEVICE);
    assert_eq!(mqtt["client_id"], CLIENT);
    assert_eq!(mqtt["publish_topic"], crate::mqtt::PUBLISH_TOPIC);
    assert_eq!(mqtt["password"], body["websocket"]["token"]);
    let token = mqtt["password"].as_str().unwrap().to_owned();

    // 密码不对：拒绝（CONNACK 5）
    let (_, refused) = MqttDevice::connect(ports.port, CLIENT, DEVICE, "bad-token");
    assert_eq!(refused, 5);

    // 登录：不唤醒就在线，MOSS 马上做设备 MCP 握手
    let (mut device, accepted) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted, 0);
    let init = device.read_mcp();
    assert_eq!(init["method"], "initialize");
    device.reply_mcp(
        &init["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(device.read_mcp()["method"], "notifications/initialized");
    let list = device.read_mcp();
    device.reply_mcp(
        &list["id"],
        serde_json::json!({"tools": [
            {"name": "self.audio_speaker.set_volume", "description": "音量", "inputSchema": {"type": "object", "properties": {"volume": {"type": "integer"}}}}
        ]}),
    );
    wait_until("设备常连在线", || {
        server
            .status()
            .sessions
            .iter()
            .any(|s| s.device_id == DEVICE && s.transport == "mqtt" && !s.device_tools.is_empty())
    });
    // 没唤醒也能调音量
    server
        .device_request(DEVICE, crate::DeviceRequest::SetVolume(40))
        .unwrap();
    let call = device.read_mcp();
    assert_eq!(call["method"], "tools/call");
    assert_eq!(call["params"]["name"], "self.audio_speaker.set_volume");
    assert_eq!(call["params"]["arguments"]["volume"], 40);
    device.reply_mcp(
        &call["id"],
        serde_json::json!({"content": [{"type": "text", "text": "true"}]}),
    );
    // 没在对话时空闲不会被断开
    std::thread::sleep(Duration::from_millis(900));
    assert_eq!(server.status().sessions.len(), 1, "常连模式不因空闲下线");

    // 唤醒：hello 申请语音通道，MOSS 回 UDP 地址与本轮密钥
    device.publish(&serde_json::json!({
        "type": "hello", "version": 3, "transport": "udp",
        "features": {"mcp": true},
        "audio_params": {"format": "opus", "sample_rate": 16000, "channels": 1, "frame_duration": 60}
    }));
    let hello = loop {
        let value = device.read_json();
        if value["type"] == "hello" {
            break value;
        }
    };
    assert_eq!(hello["transport"], "udp");
    assert_eq!(hello["audio_params"]["sample_rate"], DOWN);
    assert_eq!(hello["udp"]["key"].as_str().unwrap().len(), 32);
    let session_id = hello["session_id"].as_str().unwrap().to_owned();
    let mut voice = UdpVoice::open(&hello);
    let uplink_frames = uplink(&tone(UP, 300.0, 400, 8000.0));
    device.publish(&serde_json::json!({"session_id": session_id, "type": "listen", "state": "start", "mode": "manual"}));
    // MQTT 控制报文与 UDP 语音分走两个独立接收任务：先等会话真正进入手动拾音，再发 UDP 音频并确认已收音后发 stop
    wait_until("会话进入手动拾音状态", || {
        server
            .status()
            .sessions
            .iter()
            .any(|s| s.session_id == session_id && s.state == "listening")
    });
    voice.send(&uplink_frames);
    wait_until("UDP 上行语音已送达会话", || {
        server
            .status()
            .sessions
            .iter()
            .any(|s| s.session_id == session_id && s.level > 0)
    });
    device
        .publish(&serde_json::json!({"session_id": session_id, "type": "listen", "state": "stop"}));
    let mut saw = (false, false);
    loop {
        let value = device.read_json();
        match (value["type"].as_str(), value["state"].as_str()) {
            (Some("stt"), _) => {
                assert_eq!(value["text"], "你好");
                saw.0 = true;
            }
            (Some("tts"), Some("start")) => saw.1 = true,
            (Some("tts"), Some("stop")) => break,
            _ => {}
        }
    }
    assert!(saw.0 && saw.1, "识别结果与播报开始都经 MQTT 下发");
    // 回复音频经 UDP 加密下发，序号从 1 起递增，能解成 24 kHz 声音
    let mut frames = Vec::new();
    let mut last = 0;
    voice
        .socket
        .set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    while let Some((sequence, opus)) = voice.recv() {
        assert!(sequence > last, "序号递增");
        last = sequence;
        frames.push(opus);
    }
    assert!(!frames.is_empty(), "收到回复音频");
    assert!(!downlink(&frames).is_empty());

    // 空闲：说再见后只关语音通道，设备照旧在线
    let goodbye = loop {
        let value = device.read_json();
        if value["type"] == "goodbye" {
            break value;
        }
    };
    assert_eq!(goodbye["session_id"], session_id.as_str());
    assert_eq!(server.status().sessions.len(), 1, "这一轮对话结束后仍在线");
    // 设备在收到 goodbye 前按固件逻辑（tts stop 后自动回聆听）发出的 listen start 迟到：
    // 不能把已结束的对话拉回聆听；紧跟同连接 ping/pong 确认迟到消息已被会话处理完毕
    device.publish(&serde_json::json!({"session_id": session_id, "type": "listen", "state": "start", "mode": "auto"}));
    device.publish(&serde_json::json!({"type": "ping"}));
    loop {
        if device.read_json()["type"] == "pong" {
            break;
        }
    }
    assert_eq!(
        server.status().sessions[0].state,
        "idle",
        "goodbye 之后迟到的 listen start 被忽略"
    );
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|e| e.text.contains("保持常连在线"))
    );

    // 没在对话时加工结束：不播语音，改发屏幕提示
    *payload.lock().unwrap() = serde_json::json!({
        "workflows": [{"workflow_id": "wf-mqtt-1", "status": "sending",
            "live_progress": {"lines_sent": 10, "total_lines": 100, "elapsed_ms": 1000}}]
    });
    wait_until("常连空闲轮询记录 sending 基线", || {
        sending_polls.load(Ordering::SeqCst) >= 2
    });
    *payload.lock().unwrap() = serde_json::json!({
        "workflows": [{"workflow_id": "wf-mqtt-1", "status": "completed",
            "send_result": {"lines_sent": 100, "total_lines": 100}}]
    });
    let alert = loop {
        let value = device.read_json();
        assert_ne!(value["type"], "tts", "语音通道关着时不能开始播报");
        if value["type"] == "alert" {
            break value;
        }
    };
    assert_eq!(alert["status"], "雕刻完成");
    assert!(alert["message"].as_str().unwrap().contains("100 行"));

    // 断开：下线
    drop(device);
    wait_until("设备下线", || server.status().sessions.is_empty());
}

#[test]
fn mqtt_port_8883_is_refused_and_websocket_keeps_working() {
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mqtt: Some(crate::MqttConfig {
                port: 8883,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    assert_eq!(server.mqtt_ports(), None, "8883 会让固件改走 TLS，不开常连");
    registry.set(DEVICE, DeviceStatus::Allowed);
    let (_, body) = ota(&server, Some(DEVICE));
    assert!(body.get("mqtt").is_none(), "常连没开成就只下发 WebSocket");
    assert!(
        body["websocket"]["token"]
            .as_str()
            .is_some_and(|t| !t.is_empty())
    );
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|e| e.text.contains("常连模式没能启动"))
    );
}

#[test]
fn mqtt_standby_restores_saved_text_font_snapshot_for_glyph_push_before_wake() {
    let registry = Arc::new(FakeRegistry::default());
    registry.set(DEVICE, DeviceStatus::Allowed);
    let conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        Arc::new(FakeLlm::default()),
        Arc::new(FakeTts::default()),
        Arc::new(NoTools),
        ConversationSettings::default(),
    );
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            mqtt: Some(crate::MqttConfig {
                port: 0,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let ports = server.mqtt_ports().expect("常连模式已开启");
    let (_, body) = ota(&server, Some(DEVICE));
    let token = body["mqtt"]["password"].as_str().unwrap().to_owned();

    // 第 1 次连接并唤醒：上报支持 glyph_push 与 basic 字库，写入 SNAPSHOT_HELLO
    let (mut dev1, accepted) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted, 0);
    let init = dev1.read_mcp();
    dev1.reply_mcp(
        &init["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(dev1.read_mcp()["method"], "notifications/initialized");
    let list = dev1.read_mcp();
    dev1.reply_mcp(&list["id"], serde_json::json!({"tools": []}));
    dev1.publish(&serde_json::json!({
        "type": "hello",
        "version": 3,
        "transport": "udp",
        "features": { "mcp": true, "glyph_push": true },
        "text_font": { "bundle": "noto-v1", "charset": "basic", "size": 20, "bpp": 4 },
        "audio_params": { "format": "opus", "sample_rate": 16000, "channels": 1, "frame_duration": 60 }
    }));
    loop {
        if dev1.read_json()["type"] == "hello" {
            break;
        }
    }
    wait_until("hello 快照已落库", || {
        !registry.snapshots(crate::SNAPSHOT_HELLO).is_empty()
    });
    drop(dev1);
    wait_until("旧常连下线", || server.status().sessions.is_empty());

    // 第 2 次重连模拟设备上电常连待命（未唤醒、未发 hello）
    let (mut dev2, accepted2) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted2, 0);
    let init2 = dev2.read_mcp();
    dev2.reply_mcp(
        &init2["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(dev2.read_mcp()["method"], "notifications/initialized");
    let list2 = dev2.read_mcp();
    dev2.reply_mcp(
        &list2["id"],
        serde_json::json!({"tools": [
            {"name": "self.screen.preview_image", "description": "预览图", "inputSchema": {"type": "object"}}
        ]}),
    );
    wait_until("重连常连会话已恢复字库规格", || {
        server.active_device_sessions().iter().any(|s| {
            s.device_id == DEVICE && s.text_font_size == Some(20) && !s.device_tools.is_empty()
        })
    });

    // 未唤醒直接主动推彩屏预览字幕：应根据恢复的字库规格下发 glyph_push 位图
    server
        .device_request(
            DEVICE,
            crate::DeviceRequest::PreviewScreen {
                token: Some("tok-preview".into()),
                summary: "激光雕刻参数正常".into(),
            },
        )
        .unwrap();
    let stt = loop {
        let msg = dev2.read_json();
        if msg["type"] == "stt" {
            break msg;
        }
    };
    assert!(stt["text"].as_str().unwrap_or("").contains("雕刻"), "{stt}");
    assert!(
        stt["glyph_push"]["glyphs"]
            .as_array()
            .is_some_and(|g| !g.is_empty()),
        "常连开机未唤醒前主动推屏也应携带 glyph_push 点阵: {stt}"
    );
}

#[test]
fn echo_mode_with_eager_device_mcp_discovers_tools_and_screen_size_over_mqtt() {
    let registry = Arc::new(FakeRegistry::default());
    registry
        .devices
        .lock()
        .unwrap()
        .insert(DEVICE.into(), (CLIENT.into(), DeviceStatus::Allowed));
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Echo,
            conversation: None,
            eager_device_mcp: true,
            mqtt: Some(MqttConfig {
                port: 0,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        registry,
    )
    .unwrap();
    let ports = server.mqtt_ports().expect("MQTT 已监听");
    let (_, body) = ota(&server, Some(DEVICE));
    let token = body["mqtt"]["password"].as_str().unwrap().to_owned();

    // 未配置对话模型（Echo 模式）且设备仅通过 MQTT 待机在线（未唤醒）：
    // 仍应立即完成 initialize -> tools/list(withUserTools=true) -> self.screen.get_info，
    // 使桌面端能直接识别 self.assets.set_download_url 与彩屏分辨率并推送唤醒词/全屏画风。
    let (mut device, accepted) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted, 0);
    let init = device.read_mcp();
    assert_eq!(init["method"], "initialize");
    device.reply_mcp(
        &init["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(device.read_mcp()["method"], "notifications/initialized");

    let list = device.read_mcp();
    assert_eq!(list["method"], "tools/list");
    assert_eq!(list["params"]["withUserTools"], true);
    device.reply_mcp(
        &list["id"],
        serde_json::json!({"tools": [
            {"name": "self.assets.set_download_url", "description": "资源包下载", "inputSchema": {"type": "object"}},
            {"name": "self.screen.get_info", "description": "屏幕信息", "inputSchema": {"type": "object"}},
            {"name": "self.reboot", "description": "重启", "inputSchema": {"type": "object"}}
        ]}),
    );

    let screen_call = device.read_mcp();
    assert_eq!(screen_call["method"], "tools/call");
    assert_eq!(screen_call["params"]["name"], "self.screen.get_info");
    device.reply_mcp(
        &screen_call["id"],
        serde_json::json!({"content": [{"type": "text", "text": "{\"width\":320,\"height\":240,\"monochrome\":false}"}]}),
    );

    wait_until(
        "回声模式常连设备完成工具与彩屏分辨率发现",
        || {
            server.active_device_sessions().iter().any(|s| {
                s.device_id == DEVICE
                    && s.device_tools_ready
                    && s.device_tools
                        .iter()
                        .any(|t| t == "self.assets.set_download_url")
                    && s.screen_width == Some(320)
                    && s.screen_height == Some(240)
            })
        },
    );
    assert_eq!(server.screen_pack_size(DEVICE), Some((320, 240)));

    server
        .install_wake_assets(DEVICE, vec![0xAA; 16])
        .expect("回声模式下已发现 self.assets.set_download_url 的设备可推送资源包");
    let set_url = device.read_mcp();
    assert_eq!(set_url["method"], "tools/call");
    assert_eq!(set_url["params"]["name"], "self.assets.set_download_url");
    let reboot = device.read_mcp();
    assert_eq!(reboot["method"], "tools/call");
    assert_eq!(reboot["params"]["name"], "self.reboot");
}

#[test]
fn sync_tools_deduplicates_before_init_and_hello_without_mcp_clears_loading_state() {
    let registry = Arc::new(FakeRegistry::default());
    registry
        .devices
        .lock()
        .unwrap()
        .insert(DEVICE.into(), (CLIENT.into(), DeviceStatus::Allowed));
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Echo,
            conversation: None,
            mqtt: Some(MqttConfig {
                port: 0,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        registry,
    )
    .unwrap();
    let ports = server.mqtt_ports().expect("MQTT 已监听");
    let (_, body) = ota(&server, Some(DEVICE));
    let token = body["mqtt"]["password"].as_str().unwrap().to_owned();

    let (mut device, accepted) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted, 0);
    wait_until("常连会话已建立且处于待同步状态", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_id == DEVICE && s.device_mcp_enabled && !s.device_tools_ready)
    });

    // 连续轮询 20 次 sync_device_tools：不得重复发 initialize，也不得撑满 16 条延迟队列挤掉后续请求
    for _ in 0..20 {
        server.sync_device_tools();
    }
    server
        .device_request(DEVICE, crate::DeviceRequest::RefreshInfo)
        .unwrap();
    let init = device.read_mcp();
    assert_eq!(init["method"], "initialize");
    device.reply_mcp(
        &init["id"],
        serde_json::json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "serverInfo": { "name": "board", "version": "2.5.0" }
        }),
    );
    let initialized_notif = device.read_mcp();
    assert_eq!(initialized_notif["method"], "notifications/initialized");
    let mut saw_tools_list = None;
    let mut saw_status_call = false;
    for _ in 0..2 {
        let msg = device.read_mcp();
        assert_ne!(
            msg["method"], "initialize",
            "不得发出第二个 initialize：{msg}"
        );
        if msg["method"] == "tools/list" {
            assert!(
                saw_tools_list.replace(msg["id"].clone()).is_none(),
                "不得发出第二个 tools/list"
            );
        } else if msg["method"] == "tools/call" && msg["params"]["name"] == "self.get_device_status"
        {
            saw_status_call = true;
        } else {
            panic!("收到意外的 MCP 请求：{msg}");
        }
    }
    let list_id = saw_tools_list.expect("应发出恰好一个 tools/list");
    assert!(saw_status_call, "RefreshInfo 不应被 SyncTools 挤出延迟队列");
    device.reply_mcp(&list_id, serde_json::json!({ "tools": [] }));
    wait_until("空工具列表应答后就绪", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_id == DEVICE && s.device_tools_ready)
    });

    // 重连一台旧固件设备：若旧版固件不响应 initialize，而是在唤醒 hello 中上报 features.mcp = false，应立即收口加载态
    drop(device);
    let (mut legacy_device, accepted2) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted2, 0);
    wait_until("重连后处于待同步状态", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_id == DEVICE && s.device_mcp_enabled && !s.device_tools_ready)
    });
    server.sync_device_tools();
    let init2 = legacy_device.read_mcp();
    assert_eq!(init2["method"], "initialize");
    legacy_device.publish(&serde_json::json!({
        "type": "hello", "version": 3, "transport": "udp",
        "features": {"mcp": false},
        "audio_params": {"format": "opus", "sample_rate": 16000, "channels": 1, "frame_duration": 60}
    }));
    wait_until("hello 上报无 MCP 后退出加载态", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_id == DEVICE && !s.device_mcp_enabled && s.device_tools_ready)
    });
}

#[test]
fn device_mcp_timeout_keeps_tools_unready_and_retries_on_sync_tools() {
    let registry = Arc::new(FakeRegistry::default());
    registry
        .devices
        .lock()
        .unwrap()
        .insert(DEVICE.into(), (CLIENT.into(), DeviceStatus::Allowed));
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Echo,
            conversation: None,
            eager_device_mcp: true,
            mcp_pending_ttl: Duration::from_millis(80),
            job_poll_interval: Duration::from_millis(40),
            mqtt: Some(MqttConfig {
                port: 0,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        registry,
    )
    .unwrap();
    let ports = server.mqtt_ports().expect("MQTT 已监听");
    let (_, body) = ota(&server, Some(DEVICE));
    let token = body["mqtt"]["password"].as_str().unwrap().to_owned();

    let (mut device, accepted) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted, 0);

    // 初次握手发出 initialize，设备暂不应答使其超时
    let first_init = device.read_mcp();
    assert_eq!(first_init["method"], "initialize");
    std::thread::sleep(Duration::from_millis(160));
    // 应答时限（80 ms）已过；走一个来回，让会话先把超时的握手清掉再收重试请求，否则会当成“仍有一轮在途”忽略
    device.publish(&serde_json::json!({"type": "ping"}));
    while device.read_json()["type"] != "pong" {}

    let sessions = server.active_device_sessions();
    let view = sessions
        .iter()
        .find(|s| s.device_id == DEVICE)
        .expect("设备仍在线");
    assert!(
        !view.device_tools_ready,
        "握手超时后不得把 device_tools_ready 标为 true 误报固件不支持"
    );
    assert_eq!(
        server.camera_frame_view(DEVICE, None)["has_camera_tool"],
        serde_json::Value::Null
    );

    // 再次触发 SyncTools 应重新发出 initialize（同一时刻最多一轮在途），设备应答后工具列表正常就绪
    server.sync_device_tools();
    server.sync_device_tools();
    let retry_init = device.read_mcp();
    assert_eq!(retry_init["method"], "initialize");
    assert_ne!(retry_init["id"], first_init["id"]);
    device.reply_mcp(
        &retry_init["id"],
        serde_json::json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "serverInfo": { "name": "board", "version": "2.5.0" }
        }),
    );
    let notif = device.read_mcp();
    assert_eq!(notif["method"], "notifications/initialized");
    let list_req = device.read_mcp();
    assert_eq!(list_req["method"], "tools/list");
    device.reply_mcp(
        &list_req["id"],
        serde_json::json!({
            "tools": [
                { "name": "self.assets.set_download_url", "description": "ota assets", "inputSchema": {"type": "object"} },
                { "name": "self.camera.take_photo", "description": "camera", "inputSchema": {"type": "object"} }
            ]
        }),
    );

    wait_until("超时重试后设备工具清单同步就绪", || {
        server.active_device_sessions().iter().any(|s| {
            s.device_id == DEVICE
                && s.device_tools_ready
                && s.device_tools
                    .iter()
                    .any(|t| t == "self.assets.set_download_url")
        })
    });
    assert_eq!(
        server.camera_frame_view(DEVICE, None)["has_camera_tool"],
        serde_json::json!(true)
    );
}

/// 常连待机态（MQTT 未唤醒开 UDP 音频通道）下做文字直通注入与“退下”：
/// 服务端照常跑通对话与合成，并把 `TurnDetail.audio_channel_open` 标为 `false`，
/// 绝不向待机设备发送 `stt` / `tts` / `goodbye`（避免把未开音频通道的设备硬推入“聆听中”）。
#[test]
fn mqtt_idle_text_inject_skips_device_tts_and_goodbye_so_device_stays_idle() {
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            say(&["好的，已记录。"]),
            say(&[
                "这是一段较长的回复，用来确保在测试里进入播放态后再被设备打断不会泄漏悬空的停止播放指令。",
            ]),
        ])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        llm,
        Arc::new(FakeTts::default()),
        Arc::new(FakeTools::default()),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            playback_start_ms: 60,
            idle_timeout: Duration::from_secs(60),
            mqtt: Some(crate::MqttConfig {
                port: 0,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let ports = server.mqtt_ports().expect("常连模式已开启");
    registry.set(DEVICE, DeviceStatus::Allowed);
    let (_, body) = ota(&server, Some(DEVICE));
    let token = body["mqtt"]["password"].as_str().unwrap().to_owned();

    server.set_debug_enabled(true);
    // 常连登录，但不发 hello（保持待机态，不打开 UDP 语音通道）
    let (mut device, accepted) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted, 0);
    let init = device.read_mcp();
    assert_eq!(init["method"], "initialize");
    device.reply_mcp(
        &init["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(device.read_mcp()["method"], "notifications/initialized");
    let list = device.read_mcp();
    device.reply_mcp(&list["id"], serde_json::json!({"tools": []}));
    wait_until("常连设备上线且处于待机态", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_id == DEVICE && s.state == "idle" && s.device_tools_ready)
    });

    // 1. 注入普通对话文字
    let ack1 = server.inject_text(DEVICE, "随便测试一句", true).unwrap();
    wait_until("待机文字直通第 1 轮完成", || {
        server
            .turn_detail(&ack1.turn_id)
            .is_some_and(|d| d.status == "done")
    });
    let d1 = server.turn_detail(&ack1.turn_id).unwrap();
    assert!(!d1.audio_channel_open, "未开 UDP 音频通道须标为 false");
    assert!(d1.reply.contains("已记录"));

    // 2. 注入噪声/标点触发 Ignored：不得切入 listening，必须保持 idle
    let ack_ign = server.inject_text(DEVICE, "。。。", true).unwrap();
    wait_until("待机文字直通 Ignored 轮完成", || {
        server
            .turn_detail(&ack_ign.turn_id)
            .is_some_and(|d| d.status == "ignored")
    });
    assert_eq!(server.status().sessions[0].state, "idle");

    // 3. 注入并中途发 abort 打断正在播放的 silent 轮次：不得泄漏悬空 tts stop
    let ack_abort = server.inject_text(DEVICE, "长回复测试", true).unwrap();
    wait_until("silent 轮次进入 speaking", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_id == DEVICE && s.state == "speaking")
    });
    device.publish(&serde_json::json!({"type": "abort", "reason": "wake_word_detected"}));
    wait_until("silent 轮次被打断并回到 idle", || {
        server
            .turn_detail(&ack_abort.turn_id)
            .is_some_and(|d| d.status == "interrupted")
            && server
                .active_device_sessions()
                .iter()
                .any(|s| s.device_id == DEVICE && s.state == "idle")
    });

    // 4. 注入退出词“退下”
    let ack2 = server.inject_text(DEVICE, "退下", true).unwrap();
    wait_until("待机文字直通退出轮完成", || {
        server
            .turn_detail(&ack2.turn_id)
            .is_some_and(|d| d.status == "done")
    });
    let d2 = server.turn_detail(&ack2.turn_id).unwrap();
    assert!(!d2.audio_channel_open);
    assert_eq!(d2.route, "fast_exit");

    // 5. 发一个 ping 并收 pong，确认期间服务端从未下发任何 stt / tts / goodbye
    device.publish(&serde_json::json!({"type": "ping"}));
    loop {
        let value = device.read_json();
        let ty = value["type"].as_str().unwrap_or("");
        assert!(
            !matches!(ty, "stt" | "tts" | "goodbye" | "llm"),
            "常连待机态文字直通绝不能向设备发 stt/tts/goodbye/llm，实际收到：{value}"
        );
        if ty == "pong" {
            break;
        }
    }
    assert_eq!(server.status().sessions.len(), 1, "设备保持常连在线");
    assert_eq!(server.status().sessions[0].state, "idle");
    let silent_traces = server.status().debug_traces;
    assert!(
        silent_traces
            .iter()
            .any(|t| t.raw_asr == "随便测试一句" && t.audio_expected == Some(false)),
        "常连静音待机轮次的 audio_expected 必须记为 Some(false)：{silent_traces:?}"
    );
    assert!(
        silent_traces
            .iter()
            .all(|t| t.audio_expected == Some(false)),
        "常连静音待机全部轮次 audio_expected 均应为 Some(false)：{silent_traces:?}"
    );
    server.stop();
}

/// n146 回归：常连 MQTT 唤醒状态下正常语音对话说“再见”（fast_exit）以及大模型调用 `end_conversation` 工具，
/// 均严格按 stt → tts start → 句字幕 → tts stop → goodbye（session_id 与 hello 一致）收尾；
/// 退出后迟到的 listen start 不会让会话回到 listening，服务端状态保持 idle 且 audio_channel_open=false。
#[test]
fn mqtt_awake_voice_exit_returns_to_standby_and_ignores_late_listen_start() {
    let conversation = Conversation::new(
        Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([
                Ok("再见".to_owned()),
                Ok("我先忙别的去了".to_owned()),
            ])),
            ..Default::default()
        }),
        Arc::new(FakeLlm {
            rounds: Mutex::new(VecDeque::from([Round::Reply {
                deltas: vec![],
                calls: vec![ToolCall::new(
                    "exit-mqtt-1",
                    "end_conversation",
                    r#"{"farewell":"好的，先退下了。"}"#,
                )],
                delay_ms: 0,
            }])),
            ..Default::default()
        }),
        Arc::new(FakeTts::default()),
        Arc::new(NoTools),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            playback_start_ms: 60,
            idle_timeout: Duration::from_secs(60),
            mqtt: Some(crate::MqttConfig {
                port: 0,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let ports = server.mqtt_ports().expect("常连模式已开启");
    registry.set(DEVICE, DeviceStatus::Allowed);
    let (_, body) = ota(&server, Some(DEVICE));
    let token = body["mqtt"]["password"].as_str().unwrap().to_owned();

    let (mut device, accepted) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted, 0);
    let init = device.read_mcp();
    device.reply_mcp(
        &init["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(device.read_mcp()["method"], "notifications/initialized");
    let list = device.read_mcp();
    device.reply_mcp(&list["id"], serde_json::json!({"tools": []}));
    wait_until("常连初始待机状态 audio_channel_open=false", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_id == DEVICE && s.state == "idle" && !s.audio_channel_open)
    });

    let goodbye_text = ConversationSettings::default().goodbye;
    let cases = [
        ("再见", goodbye_text.as_str(), "fast_exit"),
        ("我先忙别的去了", "好的，先退下了。", "end_conversation"),
    ];
    for (expected_stt, expected_farewell, label) in cases {
        device.publish(&serde_json::json!({
            "type": "hello", "version": 3, "transport": "udp",
            "features": {"mcp": true},
            "audio_params": {"format": "opus", "sample_rate": 16000, "channels": 1, "frame_duration": 60}
        }));
        let hello = loop {
            let v = device.read_json();
            if v["type"] == "hello" {
                break v;
            }
        };
        let session_id = hello["session_id"].as_str().unwrap().to_owned();
        wait_until("唤醒后 audio_channel_open=true", || {
            server
                .active_device_sessions()
                .iter()
                .any(|s| s.session_id == session_id && s.audio_channel_open)
        });
        let mut voice = UdpVoice::open(&hello);
        device.publish(&serde_json::json!({
            "session_id": session_id, "type": "listen", "state": "start", "mode": "manual"
        }));
        wait_until("进入拾音态", || {
            server
                .active_device_sessions()
                .iter()
                .any(|s| s.session_id == session_id && s.state == "listening")
        });
        let uplink_frames = uplink(&tone(UP, 300.0, 400, 8000.0));
        voice.send(&uplink_frames);
        wait_until("上行音频到达", || {
            server
                .active_device_sessions()
                .iter()
                .any(|s| s.session_id == session_id && s.level > 0)
        });
        device.publish(&serde_json::json!({
            "session_id": session_id, "type": "listen", "state": "stop"
        }));

        let mut seq = Vec::new();
        let goodbye = loop {
            let v = device.read_json();
            match (v["type"].as_str(), v["state"].as_str()) {
                (Some("stt"), _) => seq.push(format!("stt:{}", v["text"].as_str().unwrap_or(""))),
                (Some("tts"), Some("start")) => seq.push("tts:start".into()),
                (Some("tts"), Some("sentence_start")) => {
                    seq.push(format!("sentence:{}", v["text"].as_str().unwrap_or("")))
                }
                (Some("tts"), Some("stop")) => seq.push("tts:stop".into()),
                (Some("goodbye"), _) => {
                    seq.push("goodbye".into());
                    break v;
                }
                _ => {}
            }
        };
        assert_eq!(
            seq,
            vec![
                format!("stt:{expected_stt}"),
                "tts:start".into(),
                format!("sentence:{expected_farewell}"),
                "tts:stop".into(),
                "goodbye".into(),
            ],
            "{label} 下发顺序必须严格为 stt → tts start → 句 → tts stop → goodbye"
        );
        assert_eq!(
            goodbye["session_id"].as_str(),
            Some(session_id.as_str()),
            "{label} goodbye.session_id 必须与 hello.session_id 一致"
        );
        wait_until(
            "goodbye 后回到 idle 且 audio_channel_open=false",
            || {
                server.active_device_sessions().iter().any(|s| {
                    s.session_id == session_id && s.state == "idle" && !s.audio_channel_open
                })
            },
        );

        // 模拟设备在收到 goodbye 前发出的迟到 listen start + detect：均须忽略，不得回到 listening
        device.publish(&serde_json::json!({
            "session_id": session_id, "type": "listen", "state": "start", "mode": "auto"
        }));
        device.publish(&serde_json::json!({
            "session_id": session_id, "type": "listen", "state": "detect", "text": "你好小智"
        }));
        device.publish(&serde_json::json!({"type": "ping"}));
        loop {
            let msg = device.read_json();
            assert_ne!(msg["type"], "tts", "{label} 退出后迟到消息绝不能触发 tts");
            if msg["type"] == "pong" {
                break;
            }
        }
        let s = &server.active_device_sessions()[0];
        assert_eq!(s.state, "idle", "{label} 迟到 listen start 后仍应为 idle");
        assert!(
            !s.audio_channel_open,
            "{label} 迟到 listen start 后音频通道仍应关闭"
        );
    }
    server.stop();
}

/// n146 回归：MQTT 退出轮播完再见时若有已到点计时提醒排队，`pending_goodbye` 必须先发 `goodbye` 关语音通道，
/// 不能让 `deliver_due_timers` 抢在 `goodbye` 前开启语音轮次导致提醒被吞；通道关后提醒改走待机 `alert` 送达。
#[test]
fn mqtt_exit_sends_goodbye_before_due_timer_and_delivers_timer_as_standby_alert() {
    let conversation = Conversation::new(
        Arc::new(FakeAsr {
            replies: Mutex::new(VecDeque::from([Ok("再见".to_owned())])),
            ..Default::default()
        }),
        Arc::new(FakeLlm::default()),
        Arc::new(FakeTts::default()),
        Arc::new(NoTools),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            playback_start_ms: 60,
            idle_timeout: Duration::from_secs(60),
            mqtt: Some(crate::MqttConfig {
                port: 0,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let ports = server.mqtt_ports().expect("常连模式已开启");
    registry.set(DEVICE, DeviceStatus::Allowed);
    let (_, body) = ota(&server, Some(DEVICE));
    let token = body["mqtt"]["password"].as_str().unwrap().to_owned();

    let (mut device, accepted) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted, 0);
    let init = device.read_mcp();
    device.reply_mcp(
        &init["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(device.read_mcp()["method"], "notifications/initialized");
    let list = device.read_mcp();
    device.reply_mcp(&list["id"], serde_json::json!({"tools": []}));

    device.publish(&serde_json::json!({
        "type": "hello", "version": 3, "transport": "udp",
        "features": {"mcp": true},
        "audio_params": {"format": "opus", "sample_rate": 16000, "channels": 1, "frame_duration": 60}
    }));
    let hello = loop {
        let v = device.read_json();
        if v["type"] == "hello" {
            break v;
        }
    };
    let session_id = hello["session_id"].as_str().unwrap().to_owned();
    let mut voice = UdpVoice::open(&hello);
    device.publish(&serde_json::json!({
        "session_id": session_id, "type": "listen", "state": "start", "mode": "manual"
    }));
    wait_until("进入拾音态", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.session_id == session_id && s.state == "listening")
    });
    voice.send(&uplink(&tone(UP, 300.0, 400, 8000.0)));
    wait_until("上行音频到达", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.session_id == session_id && s.level > 0)
    });
    device.publish(&serde_json::json!({
        "session_id": session_id, "type": "listen", "state": "stop"
    }));

    // 等退出轮开始播“好的，再见”时投递一个已到点计时提醒，验证它不会抢在 goodbye 前开语音轮次或被吞掉
    loop {
        let v = device.read_json();
        if v["type"] == "tts" && v["state"] == "start" {
            break;
        }
    }
    server
        .device_request(
            DEVICE,
            crate::DeviceRequest::TimerReminder {
                id: "timer-exit-race-1".into(),
                speech: "提醒：检查木料".into(),
            },
        )
        .unwrap();

    let mut events_after_start = Vec::new();
    let alert = loop {
        let v = device.read_json();
        match (v["type"].as_str(), v["state"].as_str()) {
            (Some("tts"), Some("start")) => events_after_start.push("tts:start".to_owned()),
            (Some("tts"), Some("stop")) => events_after_start.push("tts:stop".to_owned()),
            (Some("goodbye"), _) => {
                assert_eq!(v["session_id"].as_str(), Some(session_id.as_str()));
                events_after_start.push("goodbye".to_owned());
            }
            (Some("alert"), _) => {
                events_after_start.push("alert".to_owned());
                break v;
            }
            _ => {}
        }
    };
    assert_eq!(
        events_after_start,
        vec!["tts:stop", "goodbye", "alert"],
        "tts:stop 后必须紧跟 goodbye，不能抢开第二轮 tts，随后以待机 alert 投递到点提醒"
    );
    assert_eq!(alert["status"], "计时提醒");
    assert_eq!(alert["message"], "提醒：检查木料");
    let s = &server.active_device_sessions()[0];
    assert_eq!(s.state, "idle");
    assert!(!s.audio_channel_open);
    server.stop();
}

/// n150 回归：常连 MQTT 模式下，第 1 场对话触发限流暂停预取后，
/// 说“再见”触发 `end_conversation` 必须重置 `tts_prefetch_disabled`，
/// 同一条常连连接再次唤醒开启新对话时恢复下一句提前合成（并发数 >= 2）。
#[test]
fn n150_mqtt_end_conversation_resets_tts_prefetch_disabled() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct PrefetchTrackTts {
        fail_first: AtomicBool,
        in_flight: AtomicUsize,
        max_in_flight_next_conv: AtomicUsize,
        track_next_conv: AtomicBool,
    }
    impl Tts for PrefetchTrackTts {
        fn synthesize<'a>(&'a self, _text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
            Box::pin(async move {
                if self.fail_first.swap(false, Ordering::AcqRel) {
                    return Err(ProviderError::with_category(
                        DiagCategory::Quota,
                        "豆包合成失败：45000292 并发超限",
                    ));
                }
                let cur = self.in_flight.fetch_add(1, Ordering::AcqRel) + 1;
                if self.track_next_conv.load(Ordering::Acquire) {
                    self.max_in_flight_next_conv
                        .fetch_max(cur, Ordering::AcqRel);
                }
                tokio::time::sleep(Duration::from_millis(80)).await;
                self.in_flight.fetch_sub(1, Ordering::AcqRel);
                Ok(Pcm {
                    samples: tone(24_000, 440.0, 220, 6000.0),
                    sample_rate: 24_000,
                })
            })
        }
    }

    let primary = Arc::new(PrefetchTrackTts {
        fail_first: AtomicBool::new(true),
        in_flight: AtomicUsize::new(0),
        max_in_flight_next_conv: AtomicUsize::new(0),
        track_next_conv: AtomicBool::new(false),
    });
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("第一轮触发限流".into()),
            Ok("再见".into()),
            Ok("新一场对话恢复预取".into()),
        ])),
        ..Default::default()
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            say(&["触发限流的一句。"]),
            say(&[
                "第一句较长用来测试预取。",
                "第二句应提前开始合成。",
                "第三句继续并发。",
            ]),
        ])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        asr,
        llm,
        primary.clone(),
        Arc::new(NoTools),
        ConversationSettings::default(),
    )
    .with_fallback_tts(Arc::new(FakeTts::default()));

    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            playback_start_ms: 60,
            idle_timeout: Duration::from_secs(60),
            mqtt: Some(crate::MqttConfig {
                port: 0,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let ports = server.mqtt_ports().expect("常连模式已开启");
    registry.set(DEVICE, DeviceStatus::Allowed);
    let (_, body) = ota(&server, Some(DEVICE));
    let token = body["mqtt"]["password"].as_str().unwrap().to_owned();

    let (mut device, accepted) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted, 0);
    let init = device.read_mcp();
    device.reply_mcp(
        &init["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(device.read_mcp()["method"], "notifications/initialized");
    let list = device.read_mcp();
    device.reply_mcp(&list["id"], serde_json::json!({"tools": []}));

    let open_audio = |device: &mut MqttDevice| -> (String, UdpVoice) {
        device.publish(&serde_json::json!({
            "type": "hello", "version": 3, "transport": "udp",
            "features": {"mcp": true},
            "audio_params": {"format": "opus", "sample_rate": 16000, "channels": 1, "frame_duration": 60}
        }));
        let hello = loop {
            let v = device.read_json();
            if v["type"] == "hello" {
                break v;
            }
        };
        let sid = hello["session_id"].as_str().unwrap().to_owned();
        let voice = UdpVoice::open(&hello);
        (sid, voice)
    };

    let (sid1, mut voice1) = open_audio(&mut device);

    // 1. 第 1 轮触发限流停预取
    device.publish(&serde_json::json!({
        "session_id": sid1, "type": "listen", "state": "start", "mode": "manual"
    }));
    wait_until("进入拾音态 1", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.session_id == sid1 && s.state == "listening")
    });
    voice1.send(&uplink(&tone(UP, 300.0, 400, 8000.0)));
    wait_until("上行到达 1", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.session_id == sid1 && s.level > 0)
    });
    device.publish(&serde_json::json!({"session_id": sid1, "type": "listen", "state": "stop"}));
    loop {
        let v = device.read_json();
        if v["type"] == "tts" && v["state"] == "stop" {
            break;
        }
    }
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|e| e.text.contains("本会话已停用下一句提前合成"))
    );

    // 2. 说“再见”触发 end_conversation -> 重置 tts_prefetch_disabled
    device.publish(&serde_json::json!({
        "session_id": sid1, "type": "listen", "state": "start", "mode": "manual"
    }));
    wait_until("进入拾音态 2", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.session_id == sid1 && s.state == "listening")
    });
    voice1.send(&uplink(&tone(UP, 300.0, 400, 8000.0)));
    wait_until("上行到达 2", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.session_id == sid1 && s.level > 0)
    });
    device.publish(&serde_json::json!({"session_id": sid1, "type": "listen", "state": "stop"}));
    loop {
        let v = device.read_json();
        if v["type"] == "goodbye" {
            break;
        }
    }
    wait_until("回到常连待机", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.session_id == sid1 && s.state == "idle" && !s.audio_channel_open)
    });

    // 3. 同一条常连连接再次唤醒开启新对话 -> 预取必须已恢复（并发数 >= 2）
    primary.track_next_conv.store(true, Ordering::Release);
    let (sid2, mut voice2) = open_audio(&mut device);
    device.publish(&serde_json::json!({
        "session_id": sid2, "type": "listen", "state": "start", "mode": "manual"
    }));
    wait_until("进入拾音态 3", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.session_id == sid2 && s.state == "listening")
    });
    voice2.send(&uplink(&tone(UP, 300.0, 400, 8000.0)));
    wait_until("上行到达 3", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.session_id == sid2 && s.level > 0)
    });
    device.publish(&serde_json::json!({"session_id": sid2, "type": "listen", "state": "stop"}));
    loop {
        let v = device.read_json();
        if v["type"] == "tts" && v["state"] == "stop" {
            break;
        }
    }
    assert!(
        primary.max_in_flight_next_conv.load(Ordering::Acquire) >= 2,
        "常连 end_conversation 后新对话必须恢复下一句提前合成预取，实际最大并发={}",
        primary.max_in_flight_next_conv.load(Ordering::Acquire)
    );

    server.stop();
}

/// n163：常连待机的设备（只连了 MQTT、没开语音通道），对话模型用会说话的假合成。
fn standby_mqtt_device(firmware: Option<&str>) -> (VoiceServer, Arc<FakeRegistry>, MqttDevice) {
    let conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        Arc::new(FakeLlm::default()),
        Arc::new(FakeTts::default()),
        Arc::new(NoTools),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    *registry.firmware.lock().unwrap() = firmware.map(str::to_owned);
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            playback_start_ms: 60,
            idle_timeout: Duration::from_secs(60),
            mqtt: Some(crate::MqttConfig {
                port: 0,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let ports = server.mqtt_ports().expect("常连模式已开启");
    registry.set(DEVICE, DeviceStatus::Allowed);
    let (_, body) = ota(&server, Some(DEVICE));
    let token = body["mqtt"]["password"].as_str().unwrap().to_owned();
    let (mut device, accepted) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted, 0);
    let init = device.read_mcp();
    device.reply_mcp(
        &init["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(device.read_mcp()["method"], "notifications/initialized");
    let list = device.read_mcp();
    device.reply_mcp(&list["id"], serde_json::json!({"tools": []}));
    (server, registry, device)
}

fn standby_timer(server: &VoiceServer, id: &str, speech: &str) {
    server
        .device_request(
            DEVICE,
            crate::DeviceRequest::TimerReminder {
                id: id.into(),
                speech: speech.into(),
            },
        )
        .unwrap();
}

/// 读到 `notify` 或 `alert` 为止（中间的表情、MCP 等消息跳过）。
fn next_notify_or_alert(device: &mut MqttDevice) -> Value {
    loop {
        let value = device.read_json();
        if value["type"] == "notify" || value["type"] == "alert" {
            return value;
        }
    }
}

/// n163：固件 2.5.0 起，常连待机时到点的计时提醒经 `notify` 直接说出来；设备取了音频就不再补发屏幕提示，
/// 设备没来取音频（固件其实不支持或正忙）就改发原来的 `alert`，提醒不会被悄悄吞掉。
#[test]
fn n163_standby_timer_is_spoken_through_notify_and_falls_back_when_audio_is_not_fetched() {
    let (server, _registry, mut device) = standby_mqtt_device(Some("2.5.0"));

    standby_timer(&server, "timer-notify-1", "提醒：检查木料");
    let notify = next_notify_or_alert(&mut device);
    assert_eq!(notify["type"], "notify", "新固件待机时直接出声：{notify}");
    assert_eq!(notify["subtitles"][0]["start_ms"], 0);
    assert_eq!(notify["subtitles"][0]["text"], "提醒：检查木料");
    let url = notify["audio_url"].as_str().unwrap().to_owned();
    assert!(
        url.starts_with("http://") && url.contains("/xiaozhi/notify/") && url.ends_with(".ogg")
    );
    let response = reqwest::blocking::get(&url).unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(
        response.headers()["content-type"].to_str().unwrap(),
        "audio/ogg"
    );
    let ogg = response.bytes().unwrap();
    assert!(ogg.starts_with(b"OggS") && ogg.windows(8).any(|w| w == b"OpusHead"));
    // 取过音频：等过补发时限也不会再弹屏幕提示
    std::thread::sleep(crate::notify_audio::NOTIFY_FETCH_GRACE + Duration::from_millis(300));
    device.publish(&serde_json::json!({"type": "ping"}));
    loop {
        let value = device.read_json();
        assert_ne!(value["type"], "alert", "设备取了音频就不再补发屏幕提示");
        if value["type"] == "pong" {
            break;
        }
    }
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|e| e.text.contains("已让设备直接说出通知"))
    );

    // 设备没来取音频：补发屏幕提示
    standby_timer(&server, "timer-notify-2", "提醒：关掉风扇");
    let notify = next_notify_or_alert(&mut device);
    assert_eq!(notify["type"], "notify");
    let alert = next_notify_or_alert(&mut device);
    assert_eq!(alert["type"], "alert", "没来取音频就改发屏幕提示");
    assert_eq!(alert["status"], "计时提醒");
    assert_eq!(alert["message"], "提醒：关掉风扇");
    assert!(
        server
            .status()
            .events
            .iter()
            .any(|e| e.text.contains("没来取通知音频"))
    );
}

/// n163：旧固件（2.5.0 以前）或合成失败时，照旧只发屏幕提示，并在事件记录里写明原因。
#[test]
fn n163_old_firmware_or_failed_synthesis_keeps_the_standby_alert() {
    let (server, registry, mut device) = standby_mqtt_device(Some("2.4.2"));
    standby_timer(&server, "timer-old-1", "提醒：检查木料");
    let alert = next_notify_or_alert(&mut device);
    assert_eq!(alert["type"], "alert", "旧固件不发 notify：{alert}");
    assert_eq!(alert["message"], "提醒：检查木料");
    wait_until("记下旧固件原因", || {
        server
            .status()
            .events
            .iter()
            .any(|e| e.text.contains("2.4.2") && e.text.contains("不支持待机语音通知"))
    });

    *registry.firmware.lock().unwrap() = Some("2.6.0".into());
    standby_timer(&server, "timer-old-2", "提醒：合成失败也要送到");
    let alert = next_notify_or_alert(&mut device);
    assert_eq!(alert["type"], "alert", "合成失败改发屏幕提示：{alert}");
    assert_eq!(alert["message"], "提醒：合成失败也要送到");
    wait_until("记下合成失败原因", || {
        server
            .status()
            .events
            .iter()
            .any(|e| e.text.contains("待机语音通知合成失败"))
    });
}

/// 断电/拔线回归：设备不发 FIN / DISCONNECT 直接断电静默（TCP 半开连接）时：
/// 1) OTA 下发 30 秒 MQTT 心跳；正常通电响应探测包的常连设备持续保持在线，桌面调音量确认成功后才返回 Ok；
/// 2) 断电后桌面端立即点按调音量（`device_request_confirmed`），超时报错并当场踢掉残留半开会话；
/// 3) 断电后即使不点任何按钮，会话存活探测超时也会自动下线并记警告事件（不再误记“设备关闭了连接”）。
#[test]
fn powered_off_mqtt_device_fails_app_control_and_drops_stale_online_session() {
    let conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        Arc::new(FakeLlm::default()),
        Arc::new(FakeTts::default()),
        Arc::new(NoTools),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            playback_start_ms: 60,
            idle_timeout: Duration::from_secs(60),
            liveness_probe_interval: Duration::from_millis(140),
            liveness_probe_timeout: Duration::from_millis(140),
            device_control_timeout: Duration::from_millis(160),
            mqtt: Some(crate::MqttConfig {
                port: 0,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let ports = server.mqtt_ports().expect("常连模式已开启");
    registry.set(DEVICE, DeviceStatus::Allowed);
    let (_, body) = ota(&server, Some(DEVICE));
    assert_eq!(body["mqtt"]["keepalive"], 30, "OTA 下发 30 秒常连心跳");
    let token = body["mqtt"]["password"].as_str().unwrap().to_owned();

    let complete_handshake = |dev: &mut MqttDevice| {
        let init = dev.read_mcp();
        dev.reply_mcp(
            &init["id"],
            serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
        );
        assert_eq!(dev.read_mcp()["method"], "notifications/initialized");
        let list = dev.read_mcp();
        dev.reply_mcp(
            &list["id"],
            serde_json::json!({"tools": [
                {"name": "self.audio_speaker.set_volume", "description": "音量", "inputSchema": {"type": "object", "properties": {"volume": {"type": "integer"}}}}
            ]}),
        );
    };

    // 握手回包处理完才算上线：否则控制请求的 160 ms 时限会先花在等工具清单上
    let tools_ready =
        || matches!(server.active_device_sessions().as_slice(), [s] if s.device_tools_ready);
    // 场景 A：设备正常通电时，响应探测（即使旧固件对 ping 回 -32601）仍保持在线，桌面调音量确认回包即成功
    let (mut live_device, accepted) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted, 0);
    complete_handshake(&mut live_device);
    wait_until("常连设备上线且工具清单就绪", tools_ready);

    let probe = live_device.read_mcp();
    assert_eq!(probe["method"], "ping");
    live_device.publish(&serde_json::json!({
        "type": "mcp",
        "payload": {"jsonrpc": "2.0", "id": probe["id"], "error": {"code": -32601, "message": "Method not implemented"}}
    }));
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(
        server.active_device_sessions().len(),
        1,
        "正常回包（含 -32601）的通电设备持续保持在线"
    );

    let responder = std::thread::spawn(move || {
        let reply_ping = |dev: &mut MqttDevice, id: &serde_json::Value| {
            dev.publish(&serde_json::json!({
                "type": "mcp",
                "payload": {"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not implemented"}}
            }));
        };
        let call = loop {
            let msg = live_device.read_mcp();
            if msg["method"] == "ping" {
                reply_ping(&mut live_device, &msg["id"]);
                continue;
            }
            break msg;
        };
        assert_eq!(call["method"], "tools/call");
        assert_eq!(call["params"]["name"], "self.audio_speaker.set_volume");
        assert_eq!(call["params"]["arguments"]["volume"], 65);
        live_device.reply_mcp(
            &call["id"],
            serde_json::json!({"content": [{"type": "text", "text": "true"}]}),
        );
        // 排空紧随其后的状态快照请求（兼容穿插的存活 ping），随后保持 TCP 半开静默（模拟拔掉电源）
        loop {
            let msg = live_device.read_mcp();
            if msg["method"] == "ping" {
                reply_ping(&mut live_device, &msg["id"]);
                continue;
            }
            break;
        }
        live_device
    });
    server
        .device_request_confirmed(DEVICE, crate::DeviceRequest::SetVolume(65))
        .expect("设备通电应答时桌面调音量确认成功");
    let _unplugged_device = responder.join().unwrap();

    // 场景 B：设备刚被拔电（TCP 半开未关），用户在桌面端拖音量 -> 必须超时报错并立即把死会话踢下线
    let err = server
        .device_request_confirmed(DEVICE, crate::DeviceRequest::SetVolume(80))
        .expect_err("断电无响应的设备不得假报调音量成功");
    assert!(err.contains("无响应"), "错误信息应点明无响应：{err}");
    assert!(
        server.active_device_sessions().is_empty(),
        "控制确认超时返回的同一时刻，残留在线会话必须已被清理"
    );
    assert!(
        server.status().events.iter().any(|e| {
            e.level == crate::state::EventLevel::Warn && e.text.contains("设备无响应")
        }),
        "异常断电下线应记警告事件"
    );
    drop(_unplugged_device);

    // 场景 C：设备重连进入待命后直接拔电，用户点「重启设备」 -> 同样必须超时报错并立即踢掉死连接
    let (mut dead_reboot_device, accepted2) =
        MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted2, 0);
    complete_handshake(&mut dead_reboot_device);
    wait_until("常连设备再次上线且工具清单就绪", tools_ready);
    let reboot_err = server
        .device_request_confirmed(DEVICE, crate::DeviceRequest::Reboot)
        .expect_err("断电无响应的设备不得假报重启成功");
    assert!(
        reboot_err.contains("无响应"),
        "重启报错应点明无响应：{reboot_err}"
    );
    assert!(
        server.active_device_sessions().is_empty(),
        "重启探测超时后残留会话必须已被清理"
    );
    drop(dead_reboot_device);

    // 场景 D：不支持 MCP 的旧固件常连设备（忽略 initialize）在正常待机期间不会被会话层 MCP 探测误踢下线
    let (mut legacy_non_mcp, accepted3) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted3, 0);
    let _ignored_init = legacy_non_mcp.read_mcp();
    wait_until("非 MCP 旧固件设备上线", || {
        server.active_device_sessions().len() == 1
    });
    std::thread::sleep(Duration::from_millis(320));
    assert_eq!(
        server.active_device_sessions().len(),
        1,
        "未完成 MCP 握手的通电旧固件设备不得被 MCP 存活探测误判掉线"
    );
    drop(legacy_non_mcp);
    wait_until("非 MCP 设备关连下线", || {
        server.active_device_sessions().is_empty()
    });

    // 场景 E：已完成 MCP 握手的设备在待命期直接拔电，用户不操作界面 -> 存活探测超时自动下线并记心跳超时警告
    let (mut passive_dead_device, accepted4) =
        MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted4, 0);
    complete_handshake(&mut passive_dead_device);
    wait_until("常连设备第三次上线且工具清单就绪", tools_ready);

    // 保持 TCP 连接打开但完全静默，等待一次探测周期 + 响应超时
    wait_until("静默断电设备自动探测下线", || {
        server.active_device_sessions().is_empty()
    });
    // 会话先从在线表移除、随后才写断线警告（`session::connect` 收尾顺序），所以等警告落地而不是立刻断言
    wait_until(
        "静默断电超时应记心跳超时警告，不再误记为设备主动关闭连接",
        || {
            server
                .status()
                .events
                .iter()
                .any(|e| e.level == crate::state::EventLevel::Warn && e.text.contains("心跳超时"))
        },
    );
    drop(passive_dead_device);
    server.stop();
}

/// 同类连坐（WebSocket 短连）：设备对话中途拔电（TCP 半开、不再响应 WebSocket Ping）时，
/// 不必苦等 120 秒 `idle_timeout`，由 `liveness_probe` 自动检出心跳超时下线并记警告。
#[test]
fn powered_off_websocket_device_drops_stale_online_session_via_ws_ping() {
    let conversation = Conversation::new(
        Arc::new(FakeAsr::default()),
        Arc::new(FakeLlm::default()),
        Arc::new(FakeTts::default()),
        Arc::new(NoTools),
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            playback_start_ms: 60,
            idle_timeout: Duration::from_secs(120),
            liveness_probe_interval: Duration::from_millis(120),
            liveness_probe_timeout: Duration::from_millis(120),
            device_control_timeout: Duration::from_millis(150),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let _dead_ws_device = allowed_device_with(&server, &registry, 1, false);
    wait_until("WebSocket 设备上线", || {
        server.active_device_sessions().len() == 1
    });

    // _dead_ws_device 保持底层连接不关但不再调用 read() 回复 Pong，模拟小智突然断电
    wait_until("WebSocket 断电设备经 Ping 超时自动下线", || {
        server.active_device_sessions().is_empty()
    });
    // 会话先从在线表移除、随后才写断线警告（`session::connect` 收尾顺序），所以等警告落地而不是立刻断言
    wait_until(
        "WebSocket 静默断电同样应记心跳超时警告",
        || {
            server
                .status()
                .events
                .iter()
                .any(|e| e.level == crate::state::EventLevel::Warn && e.text.contains("心跳超时"))
        },
    );
    drop(_dead_ws_device);
    server.stop();
}

/// 握手窗口竞态回归：桌面端（`eager_device_mcp: true`）设备刚连上、`initialize` 已回包但 `tools/list` 尚未回包时，
/// 用户立即调节音量与 AMOLED 亮度：请求须排队到 `tools/list` 完成工具表加载及历史 `device_hardware_prefs` 重放之后才执行，
/// 既不让旧 `30%` 偏好倒灌覆盖新 `80%`，也不在空工具表下误把 AMOLED `self.disp.setbacklight` 调成 `self.screen.set_brightness`。
#[test]
fn tools_list_handshake_window_defers_confirmed_control_until_after_prefs_replay() {
    let registry = Arc::new(FakeRegistry::default());
    *registry.hardware_prefs.lock().unwrap() = Some(crate::HardwarePrefs {
        volume: Some(30),
        brightness: None,
        theme: None,
        talk_mode: None,
        screen_pack: None,
    });
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Echo,
            eager_device_mcp: true,
            device_control_timeout: Duration::from_secs(3),
            mqtt: Some(crate::MqttConfig {
                port: 0,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let ports = server.mqtt_ports().expect("常连模式已开启");
    registry.set(DEVICE, DeviceStatus::Allowed);
    let (_, body) = ota(&server, Some(DEVICE));
    let token = body["mqtt"]["password"].as_str().unwrap().to_owned();

    let (mut dev, accepted) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(accepted, 0);
    wait_until("常连设备注册进会话表", || {
        server.active_device_sessions().len() == 1
    });

    // 仅回复 initialize，故意暂缓回复 tools/list 以制造 `!device.ready && tools_list_in_flight` 窗口
    let init = dev.read_mcp();
    assert_eq!(init["method"], "initialize");
    dev.reply_mcp(
        &init["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(dev.read_mcp()["method"], "notifications/initialized");
    let list_req = dev.read_mcp();
    assert_eq!(list_req["method"], "tools/list");

    // 在 tools/list 回包前并发下发桌面确认式调音量（80%）与调亮度（50%）
    let cmd_vol = server.commander().unwrap();
    let vol_handle = std::thread::spawn(move || {
        cmd_vol.request_confirmed(DEVICE, crate::DeviceRequest::SetVolume(80))
    });
    std::thread::sleep(Duration::from_millis(30));
    let cmd_bri = server.commander().unwrap();
    let bri_handle = std::thread::spawn(move || {
        cmd_bri.request_confirmed(DEVICE, crate::DeviceRequest::SetBrightness(50))
    });
    std::thread::sleep(Duration::from_millis(30));

    // 现在回复 tools/list（设备仅支持 AMOLED `self.disp.setbacklight`，不支持 `self.screen.set_brightness`）
    dev.reply_mcp(
        &list_req["id"],
        serde_json::json!({"tools": [
            {"name": "self.audio_speaker.set_volume", "description": "音量", "inputSchema": {"type": "object", "properties": {"volume": {"type": "integer"}}}},
            {"name": "self.disp.setbacklight", "description": "AMOLED背光", "inputSchema": {"type": "object", "properties": {"level": {"type": "integer"}}}}
        ]}),
    );

    // 顺序必须为：① 先重放历史 30% 音量 -> ② 再执行新下发的 80% 音量与 50% AMOLED 背光（level=127）
    let mut tool_calls = Vec::new();
    while tool_calls.len() < 3 {
        let msg = dev.read_mcp();
        if msg["method"] == "tools/call" {
            let name = msg["params"]["name"].as_str().unwrap_or("").to_owned();
            let args = msg["params"]["arguments"].clone();
            dev.reply_mcp(
                &msg["id"],
                serde_json::json!({"content": [{"type": "text", "text": "true"}]}),
            );
            if name == "self.audio_speaker.set_volume"
                || name == "self.disp.setbacklight"
                || name == "self.screen.set_brightness"
            {
                tool_calls.push((name, args));
            }
        }
    }

    vol_handle.join().unwrap().expect("80% 调音量应确认成功");
    bri_handle.join().unwrap().expect("AMOLED 调背光应确认成功");

    assert_eq!(
        tool_calls[0],
        (
            "self.audio_speaker.set_volume".into(),
            serde_json::json!({"volume": 30})
        ),
        "历史 30% 偏好必须在桌面新控制请求之前重放：{tool_calls:?}"
    );
    assert_eq!(
        tool_calls[1],
        (
            "self.audio_speaker.set_volume".into(),
            serde_json::json!({"volume": 80})
        ),
        "桌面新设置的 80% 音量必须排在旧偏好之后生效不被覆盖：{tool_calls:?}"
    );
    assert_eq!(
        tool_calls[2],
        (
            "self.disp.setbacklight".into(),
            serde_json::json!({"level": 127})
        ),
        "等工具表就绪后须准确路由到 AMOLED self.disp.setbacklight：{tool_calls:?}"
    );
    drop(dev);
    server.stop();

    // 子场景 2：非主动探测模式（eager_device_mcp = false, conversation = None）下，
    // 先发只读 RefreshInfo 完成 initialize（此时 initialized = true, ready = false, pages = 0），
    // 再发桌面确认调背光 SetBrightness(50)，须自动补拉 tools/list、先重放历史 30% 偏好，再路由 AMOLED 背光。
    let lazy_server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Echo,
            conversation: None,
            eager_device_mcp: false,
            mqtt: Some(crate::MqttConfig {
                port: 0,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let lazy_ports = lazy_server.mqtt_ports().expect("MQTT 已监听");
    let (_, lazy_ota) = ota(&lazy_server, Some(DEVICE));
    let lazy_token = lazy_ota["mqtt"]["password"].as_str().unwrap().to_owned();
    let (mut lazy_dev, lazy_acc) =
        MqttDevice::connect(lazy_ports.port, CLIENT, DEVICE, &lazy_token);
    assert_eq!(lazy_acc, 0);
    wait_until("非主动模式下常连会话上线", || {
        lazy_server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_id == DEVICE && !s.device_tools_ready)
    });
    lazy_server
        .device_request(DEVICE, crate::DeviceRequest::RefreshInfo)
        .unwrap();
    let lazy_init = lazy_dev.read_mcp();
    assert_eq!(lazy_init["method"], "initialize");
    lazy_dev.reply_mcp(
        &lazy_init["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(lazy_dev.read_mcp()["method"], "notifications/initialized");
    let lazy_status = lazy_dev.read_mcp();
    assert_eq!(lazy_status["params"]["name"], "self.get_device_status");
    lazy_dev.reply_mcp(&lazy_status["id"], serde_json::json!({}));

    let lazy_cmd = lazy_server.commander().unwrap();
    let lazy_bri = std::thread::spawn(move || {
        lazy_cmd.request_confirmed(DEVICE, crate::DeviceRequest::SetBrightness(50))
    });
    let lazy_list = lazy_dev.read_mcp();
    assert_eq!(lazy_list["method"], "tools/list");
    lazy_dev.reply_mcp(
        &lazy_list["id"],
        serde_json::json!({"tools": [
            {"name": "self.audio_speaker.set_volume", "description": "音量", "inputSchema": {"type": "object"}},
            {"name": "self.disp.setbacklight", "description": "AMOLED背光", "inputSchema": {"type": "object"}}
        ]}),
    );
    let mut lazy_calls = Vec::new();
    while lazy_calls.len() < 2 {
        let msg = lazy_dev.read_mcp();
        if msg["method"] == "tools/call" {
            let name = msg["params"]["name"].as_str().unwrap_or("").to_owned();
            let args = msg["params"]["arguments"].clone();
            lazy_dev.reply_mcp(
                &msg["id"],
                serde_json::json!({"content": [{"type": "text", "text": "true"}]}),
            );
            if name == "self.audio_speaker.set_volume"
                || name == "self.disp.setbacklight"
                || name == "self.screen.set_brightness"
            {
                lazy_calls.push((name, args));
            }
        }
    }
    lazy_bri
        .join()
        .unwrap()
        .expect("非主动模式补拉工具表后调背光成功");
    assert_eq!(
        lazy_calls,
        vec![
            (
                "self.audio_speaker.set_volume".into(),
                serde_json::json!({"volume": 30})
            ),
            (
                "self.disp.setbacklight".into(),
                serde_json::json!({"level": 127})
            ),
        ],
        "initialized 但未 ready 时须自动补发 tools/list、先重放偏好再准确路由背光：{lazy_calls:?}"
    );
    drop(lazy_dev);
    lazy_server.stop();
}

/// 运行期降级耗时隔离回归：首句出声前若主合成报错切 `fallback_tts` 或主大模型报错切 `fallback_llm`，
/// `TurnTiming.models` 对应标签须改写为 `TTS:fallback` / `LLM:fallback`，避免超时峰值钉死方案卡真机实测；
/// 而第 1 句正常出声、第 2 句才降级时，首响确系原方案产生，仍保留原标签。
#[test]
fn runtime_tts_and_llm_fallbacks_rewrite_timing_labels_to_fallback() {
    struct ScriptedTts;
    impl Tts for ScriptedTts {
        fn supports_startup_prewarm(&self) -> bool {
            false
        }
        fn synthesize<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
            let failing = text.contains("第一轮首句失败") || text.contains("第二句中途降级");
            Box::pin(async move {
                if failing {
                    Err(ProviderError::new("主合成触发故障降级"))
                } else {
                    Ok(Pcm {
                        sample_rate: 16_000,
                        samples: tone(16_000, 440.0, 180, 7000.0),
                    })
                }
            })
        }
    }
    struct ScriptedLlm(Mutex<VecDeque<Result<LlmReply, ProviderError>>>);
    impl Llm for ScriptedLlm {
        fn chat<'a>(
            &'a self,
            _: &'a [ChatMessage],
            _: &'a [ToolSpec],
            deltas: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            let next = self.0.lock().unwrap().pop_front().unwrap();
            Box::pin(async move {
                if let Ok(ref r) = next
                    && !r.text.is_empty()
                {
                    let _ = deltas.send(r.text.clone());
                }
                next
            })
        }
    }

    let primary_tts = Arc::new(ScriptedTts);
    let primary_llm = Arc::new(ScriptedLlm(Mutex::new(VecDeque::from([
        Ok(LlmReply {
            text: "第一轮首句失败。".into(),
            tool_calls: Vec::new(),
            usage: None,
        }),
        Ok(LlmReply {
            text: "第一句主合成已经正常准备完毕并且立即开始播报。接下来第二句中途降级由备用合成接力完成。".into(),
            tool_calls: Vec::new(),
            usage: None,
        }),
        Err(ProviderError::new("大模型 8 秒没回应").mark_first_token_timeout()),
    ]))));
    let backup_llm = Arc::new(ScriptedLlm(Mutex::new(VecDeque::from([Ok(LlmReply {
        text: "备用大模型回答。".into(),
        tool_calls: Vec::new(),
        usage: None,
    })]))));
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("你好".into()),
            Ok("再聊两句".into()),
            Ok("第三句".into()),
        ])),
        heard: Mutex::default(),
    });
    let conversation = Conversation::new(
        asr,
        primary_llm,
        primary_tts,
        Arc::new(NoTools),
        ConversationSettings {
            wait_cue: false,
            model_labels: vec![
                "VAD:silero_vad_v6".into(),
                "LLM:colab/qwen3-8b".into(),
                "ASR:qwen3_asr_0_6b".into(),
                "TTS:kokoro".into(),
            ],
            ..ConversationSettings::default()
        },
    )
    .with_fallback_tts(Arc::new(FakeTts::default()))
    .with_fallback_llm(backup_llm);

    let registry = Arc::new(FakeRegistry::default());
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            playback_start_ms: 60,
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let mut device = chat_device(&server, &registry, 1);

    // 第 1 轮：首句 TTS 失败切兜底 -> TTS 标签改写为 TTS:fallback
    speak_manual(&mut device, 1, 500);
    let _ = collect_items(&mut device);
    wait_until("第 1 轮耗时入账", || {
        server.status().timings.len() == 1
    });
    assert!(
        server.status().timings[0]
            .models
            .contains(&"TTS:fallback".to_owned()),
        "首句运行期合成降级须改写为 TTS:fallback：{:?}",
        server.status().timings[0].models
    );

    // 第 2 轮：首句主合成正常出声、次句才降级 -> 首帧由原方案产出，保留 TTS:kokoro
    speak_manual(&mut device, 1, 500);
    let _ = collect_items(&mut device);
    wait_until("第 2 轮耗时入账", || {
        server.status().timings.len() == 2
    });
    assert!(
        server.status().timings[0]
            .models
            .contains(&"TTS:kokoro".to_owned()),
        "首句已由主合成正常出声时不应误抹掉原方案标签：{:?}",
        server.status().timings[0].models
    );

    // 第 3 轮：主大模型首字失败切备用大模型 -> LLM 标签改写为 LLM:fallback
    speak_manual(&mut device, 1, 500);
    let _ = collect_items(&mut device);
    wait_until("第 3 轮耗时入账", || {
        server.status().timings.len() == 3
    });
    assert!(
        server.status().timings[0]
            .models
            .contains(&"LLM:fallback".to_owned()),
        "主大模型运行期降级须改写为 LLM:fallback：{:?}",
        server.status().timings[0].models
    );

    let _ = device.close(None);
    server.stop();
}

/// 超时与取消复核回归（#3）：
/// 1) 统一从入队起算 `deadline`：`tools/list` 耗时已用掉大半预算时，出队后的 `Reboot` 探测沿用剩余预算，不再翻倍续算；
///    且重启前探测超时返回明确标注「请求未下发」，绝不在超时后再向恢复响应的设备补发 `self.reboot`；
/// 2) 已实际写入连接的 `SetVolume` 超时未回包时，错误文案明确标注「指令已发出但执行结果未知」；
/// 3) 等待方取消（丢弃 `ack_rx`）后即使 `tools/list` 或重启探测回包到达，也绝不执行队列中的控制或重启指令。
#[test]
fn confirmed_control_tracks_enqueue_deadline_never_dispatches_after_timeout_or_cancel_and_distinguishes_unsent_from_unknown()
 {
    // 并发 nextest（尤其 macOS CI）下留足 tools/list 回包与 ping 往返余量（350ms），
    // 同时仍严格低于“出队后重算整段超时”的 350+700=1050ms 阈值。
    const CONTROL_TIMEOUT: Duration = Duration::from_millis(700);
    const TOOLS_LIST_DELAY: Duration = Duration::from_millis(350);
    const NO_RESET_BUDGET_CAP: Duration = Duration::from_millis(980);

    let registry = Arc::new(FakeRegistry::default());
    registry.set(DEVICE, DeviceStatus::Allowed);
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Echo,
            eager_device_mcp: true,
            device_control_timeout: CONTROL_TIMEOUT,
            mqtt: Some(crate::MqttConfig {
                port: 0,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    let ports = server.mqtt_ports().expect("MQTT 已监听");
    let (_, body) = ota(&server, Some(DEVICE));
    let token = body["mqtt"]["password"].as_str().unwrap().to_owned();

    // 场景 1：入队后 tools/list 耗去 350ms，剩余预算 ~350ms；重启前探测不回包时总耗时不翻倍，且报「请求未下发」
    let (mut dev1, acc1) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(acc1, 0);
    let init1 = dev1.read_mcp();
    dev1.reply_mcp(
        &init1["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(dev1.read_mcp()["method"], "notifications/initialized");
    let list1 = dev1.read_mcp();
    assert_eq!(list1["method"], "tools/list");

    let cmd = server.commander().unwrap();
    let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);
    let reboot_join = std::thread::spawn(move || {
        let _ = started_tx.send(std::time::Instant::now());
        cmd.request_confirmed(DEVICE, crate::DeviceRequest::Reboot)
    });
    let began = started_rx.recv().unwrap();
    std::thread::sleep(TOOLS_LIST_DELAY);
    dev1.reply_mcp(&list1["id"], serde_json::json!({"tools": []}));
    let probe = dev1.read_mcp();
    assert_eq!(probe["method"], "ping");
    // 故意不回复 probe：须在原始入队 700ms 附近结束（绝不续算到 350+700=1050ms 之后），且明确报「请求未下发」
    let reboot_err = reboot_join
        .join()
        .unwrap()
        .expect_err("重启前探测超时必须失败");
    let elapsed = began.elapsed();
    assert!(
        elapsed < NO_RESET_BUDGET_CAP,
        "出队后的重启探测不得重新续算整段超时预算：elapsed={elapsed:?}"
    );
    assert!(
        reboot_err.contains("请求未下发"),
        "未真发 self.reboot 时应报请求未下发：{reboot_err}"
    );
    assert!(server.active_device_sessions().is_empty());
    drop(dev1);

    // 场景 2：调用方在延迟排队或重启探测期间已放弃（ack_rx 已丢弃） -> 即使设备随后回包也绝不发送 self.reboot
    let (mut dev2, acc2) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(acc2, 0);
    let init2 = dev2.read_mcp();
    dev2.reply_mcp(
        &init2["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(dev2.read_mcp()["method"], "notifications/initialized");
    let list2 = dev2.read_mcp();
    dev2.reply_mcp(
        &list2["id"],
        serde_json::json!({"tools": [
            {"name": "self.audio_speaker.set_volume", "description": "音量", "inputSchema": {"type": "object"}}
        ]}),
    );
    wait_until("设备 2 工具表就绪", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_id == DEVICE && s.device_tools_ready)
    });

    let write_state = crate::ConfirmedWriteState::new();
    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
    server
        .shared
        .send_device_request(
            DEVICE,
            crate::DeviceRequest::Confirmed {
                inner: Box::new(crate::DeviceRequest::Reboot),
                deadline: tokio::time::Instant::now() + Duration::from_secs(5),
                state: write_state.clone(),
                ack: ack_tx,
            },
        )
        .unwrap();
    let probe2 = dev2.read_mcp();
    assert_eq!(probe2["method"], "ping");
    // 模拟桌面调用方超时放弃（丢弃接收端），随后设备才迟到回复探测包
    drop(ack_rx);
    dev2.reply_mcp(&probe2["id"], serde_json::json!({}));
    // 用同连接 ping/pong 屏障确保服务端已处理完迟到的 probe2 回包，期间绝无 self.reboot 下发
    dev2.publish(&serde_json::json!({"type": "ping"}));
    loop {
        let msg = dev2.read_json();
        assert_ne!(
            msg["type"], "mcp",
            "调用方放弃后绝不能在探测回包到达时补发 self.reboot：{msg}"
        );
        if msg["type"] == "pong" {
            break;
        }
    }

    // 紧接着发一条正常的 SetVolume(55) 确认连接上没有夹带任何迟到的 self.reboot！
    let (verify_ready_tx, verify_ready_rx) = std::sync::mpsc::sync_channel(1);
    let verify_next = std::thread::spawn(move || {
        let _ = verify_ready_tx.send(());
        let next_msg = dev2.read_mcp();
        assert_eq!(
            next_msg["params"]["name"], "self.audio_speaker.set_volume",
            "调用方放弃后绝不能在探测回包到达时补发 self.reboot：{next_msg}"
        );
        dev2.reply_mcp(
            &next_msg["id"],
            serde_json::json!({"content": [{"type": "text", "text": "true"}]}),
        );
        dev2
    });
    verify_ready_rx.recv().unwrap();
    let delivery = server
        .device_request_confirmed(DEVICE, crate::DeviceRequest::SetVolume(55))
        .expect("正常调音量成功");
    assert_eq!(delivery, crate::DeviceDelivery::Confirmed);
    assert!(
        !write_state.was_dispatched(),
        "被取消的 Reboot 不得标记为已下发"
    );
    let mut dev2 = verify_next.join().unwrap();
    let _ = dev2.read_mcp().get("id"); // 若有快照请求一并读走

    // 场景 3：SetVolume 指令已实际写入连接，设备断电不回包 -> 错误文案明确区分「指令已发出但执行结果未知」
    let vol_err = server
        .device_request_confirmed(DEVICE, crate::DeviceRequest::SetVolume(70))
        .expect_err("不回包须报超时");
    assert!(
        vol_err.contains("结果未知"),
        "已写入链路的调参超时应报结果未知：{vol_err}"
    );
    assert!(server.active_device_sessions().is_empty());
    drop(dev2);
    server.stop();
}

/// 推屏回执真值回归（#6）：
/// 1) 无设备端 MCP 的 WebSocket 会话：收到上行音频帧或错误 nonce 的 Pong 均不得确认成功，仅匹配的 `Pong(nonce)` 返回 `Sent`；
/// 2) 忙碌对话中的单色 OLED / 无 `preview_image` 设备：预览仅暂存本地队列，返回 `Queued`；
/// 3) 无设备端 MCP 的旧固件 MQTT 会话：不因等待 MCP 握手被踢下线，底层刷写完成后返回 `Sent`（而非 `Confirmed`）。
#[test]
fn screen_preview_delivery_requires_matching_ws_pong_distinguishes_sent_vs_confirmed_and_reports_queued_when_busy()
 {
    // 1) WebSocket（mcp = false）：普通音频帧不得伪造推屏回执
    let (ws_server, ws_reg) = start();
    let mut ws_dev = allowed_device_with(&ws_server, &ws_reg, 1, false);
    let ws_cmd = ws_server.commander().unwrap();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let res = ws_cmd.push_preview_confirmed(DEVICE, None, "3mm 椴木 60x40mm", None);
        let _ = done_tx.send(res);
    });
    std::thread::sleep(Duration::from_millis(50));
    // 先发一帧上行二进制音频帧与一个不匹配 payload 的 Pong（此时未调 ws_dev.read()，tungstenite 尚未自动回真 Pong）
    ws_dev
        .send(tungstenite::Message::Binary(vec![0u8; 16].into()))
        .unwrap();
    ws_dev
        .send(tungstenite::Message::Pong(
            vec![0xDE, 0xAD, 0xBE, 0xEF].into(),
        ))
        .unwrap();
    ws_dev.flush().unwrap();
    assert!(
        done_rx.recv_timeout(Duration::from_millis(80)).is_err(),
        "普通音频帧或不匹配的 Pong 绝不能提前确认推屏成功"
    );
    // 读取服务端发来的 Alert 与 Ping，让 tungstenite 回发携带原 nonce 的 Pong
    for _ in 0..2 {
        let _ = ws_dev.read().unwrap();
    }
    ws_dev.flush().unwrap();
    let ws_delivery = done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("收到匹配 Pong 后应立即完成")
        .expect("WebSocket 推屏投递成功");
    assert_eq!(ws_delivery, crate::DeviceDelivery::Sent);
    let _ = ws_dev.close(None);
    ws_server.stop();

    // 2) 忙碌对话中的设备（Phase::Thinking）推屏暂存本地队列，返回 Queued；无 MCP 的常连 MQTT 设备返回 Sent 且保持在线
    struct HoldLlm(Arc<tokio::sync::Notify>);
    impl Llm for HoldLlm {
        fn chat<'a>(
            &'a self,
            _: &'a [ChatMessage],
            _: &'a [ToolSpec],
            deltas: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            Box::pin(async move {
                self.0.notified().await;
                let _ = deltas.send("好。".into());
                Ok(LlmReply {
                    text: "好。".into(),
                    tool_calls: Vec::new(),
                    usage: None,
                })
            })
        }
    }
    let release_llm = Arc::new(tokio::sync::Notify::new());
    let conv = Conversation::new(
        Arc::new(FakeAsr::default()),
        Arc::new(HoldLlm(release_llm.clone())),
        Arc::new(FakeTts::default()),
        Arc::new(NoTools),
        ConversationSettings {
            wait_cue: false,
            ..ConversationSettings::default()
        },
    );
    let reg = Arc::new(FakeRegistry::default());
    reg.set(DEVICE, DeviceStatus::Allowed);
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conv)),
            device_control_timeout: Duration::from_secs(2),
            mqtt: Some(crate::MqttConfig {
                port: 0,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        reg.clone(),
    )
    .unwrap();
    let ports = server.mqtt_ports().unwrap();
    let (_, ota_body) = ota(&server, Some(DEVICE));
    let token = ota_body["mqtt"]["password"].as_str().unwrap().to_owned();

    // 2a) 无设备端 MCP 的旧固件 MQTT 设备（忽略 initialize）：超过 400ms 宽限自动降级直接发送并返回 Sent，不踢下线
    let (mut legacy_mqtt, acc) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(acc, 0);
    let _ignored_init = legacy_mqtt.read_mcp();
    let mqtt_cmd = server.commander().unwrap();
    let legacy_delivery = mqtt_cmd
        .push_preview_confirmed(DEVICE, None, "亚克力 5mm", None)
        .expect("无 MCP 的常连设备推屏不应超时失败");
    assert_eq!(legacy_delivery, crate::DeviceDelivery::Sent);
    let alert = legacy_mqtt.read_json();
    assert_eq!(alert["type"], "alert");
    assert_eq!(server.active_device_sessions().len(), 1);
    drop(legacy_mqtt);
    wait_until("旧常连断开", || {
        server.active_device_sessions().is_empty()
    });

    // 2b) 已启用 MCP 的单色 OLED 设备处于思考中（busy）：返回 Queued；空闲且支持 preview_image 的彩屏设备返回 Confirmed
    let (mut mcp_dev, acc2) = MqttDevice::connect(ports.port, CLIENT, DEVICE, &token);
    assert_eq!(acc2, 0);
    let init = mcp_dev.read_mcp();
    mcp_dev.reply_mcp(
        &init["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(mcp_dev.read_mcp()["method"], "notifications/initialized");
    let list = mcp_dev.read_mcp();
    mcp_dev.reply_mcp(
        &list["id"],
        serde_json::json!({"tools": [
            {"name": "self.screen.get_info", "description": "屏幕信息", "inputSchema": {"type": "object"}},
            {"name": "self.screen.preview_image", "description": "预览图", "inputSchema": {"type": "object"}}
        ]}),
    );
    let screen_info = mcp_dev.read_mcp();
    assert_eq!(screen_info["params"]["name"], "self.screen.get_info");
    mcp_dev.reply_mcp(
        &screen_info["id"],
        serde_json::json!({"content": [{"type": "text", "text": "{\"width\":320,\"height\":240,\"monochrome\":false}"}]}),
    );
    wait_until("彩屏规格已同步", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.screen_width == Some(320))
    });

    // 空闲彩屏推送 1x1 PNG 预览图 -> 走 self.screen.preview_image 回包 -> Confirmed
    let png_1x1 = {
        let mut buf = Vec::new();
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        img.write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        buf
    };
    let color_responder = std::thread::spawn(move || {
        let call = mcp_dev.read_mcp();
        assert_eq!(call["params"]["name"], "self.screen.preview_image");
        mcp_dev.reply_mcp(
            &call["id"],
            serde_json::json!({"content": [{"type": "text", "text": "true"}]}),
        );
        let _stt = mcp_dev.read_json();
        mcp_dev
    });
    let color_delivery = server
        .commander()
        .unwrap()
        .push_preview_confirmed(DEVICE, Some(&png_1x1), "彩屏缩略图", None)
        .expect("彩屏 MCP 推图确认成功");
    assert_eq!(color_delivery, crate::DeviceDelivery::Confirmed);
    let mut mcp_dev = color_responder.join().unwrap();

    // 注入一句文字让会话进入 Thinking（busy），再推送纯文字预览卡（无图片字节） -> 仅暂存本地队列，返回 Queued
    let (inj_tx, inj_rx) = tokio::sync::oneshot::channel();
    server
        .device_request(
            DEVICE,
            crate::DeviceRequest::InjectText {
                text: "帮我想想".into(),
                simulated: true,
                auth: None,
                reply: inj_tx,
            },
        )
        .unwrap();
    inj_rx.blocking_recv().unwrap().unwrap();
    let busy_responder = std::thread::spawn(move || {
        let ping = mcp_dev.read_mcp();
        assert_eq!(ping["method"], "ping");
        mcp_dev.reply_mcp(&ping["id"], serde_json::json!({}));
        mcp_dev
    });
    let queued_delivery = server
        .commander()
        .unwrap()
        .push_preview_confirmed(DEVICE, None, "忙碌暂存预览", None)
        .expect("忙碌中暂存应成功返回 Queued");
    assert_eq!(queued_delivery, crate::DeviceDelivery::Queued);
    let mut mcp_dev = busy_responder.join().unwrap();
    release_llm.notify_one();
    wait_until("本轮播完回到 idle", || {
        server
            .active_device_sessions()
            .iter()
            .any(|s| s.state == "idle")
    });

    // 4) 竞态回归：入队时会话仍处于 Thinking（busy），但在确认 ping 回包到达前本轮已结束回到 Idle ->
    //    不得再塞回无人消费的 pending_oled_preview，必须当场补发上屏并返回 Confirmed
    let (inj_tx2, inj_rx2) = tokio::sync::oneshot::channel();
    server
        .device_request(
            DEVICE,
            crate::DeviceRequest::InjectText {
                text: "再想一下".into(),
                simulated: true,
                auth: None,
                reply: inj_tx2,
            },
        )
        .unwrap();
    inj_rx2.blocking_recv().unwrap().unwrap();
    let release_for_race = release_llm.clone();
    let srv_for_race = server.shared.clone();
    let race_responder = std::thread::spawn(move || {
        let ping = mcp_dev.read_mcp();
        assert_eq!(ping["method"], "ping");
        // 在回复 ping 前先放行本轮对话直到回到 idle
        release_for_race.notify_one();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !srv_for_race
            .state
            .sessions()
            .iter()
            .any(|s| s.device_id == DEVICE && s.state == "idle")
        {
            assert!(
                std::time::Instant::now() < deadline,
                "等待会话回到 idle 超时：{:?}",
                srv_for_race.state.sessions()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        mcp_dev.reply_mcp(&ping["id"], serde_json::json!({}));
        let mut saw_alert = false;
        loop {
            let msg = mcp_dev.read_json();
            if msg["type"] == "alert" && msg["message"] == "在途结束即刻补发" {
                saw_alert = true;
            } else if msg["type"] == "mcp" && msg["payload"]["method"] == "ping" {
                assert!(saw_alert, "必须先发出补发的预览卡，再发送确认探活包");
                mcp_dev.reply_mcp(&msg["payload"]["id"], serde_json::json!({}));
                break;
            }
        }
        mcp_dev
    });
    let race_delivery = server
        .commander()
        .unwrap()
        .push_preview_confirmed(DEVICE, None, "在途结束即刻补发", None)
        .expect("确认期间本轮结束应即刻补发并返回 Sent");
    assert_eq!(race_delivery, crate::DeviceDelivery::Sent);
    let _mcp_dev = race_responder.join().unwrap();
    server.stop();

    // 5) 懒握手回声模式（conversation.is_none() && !eager_device_mcp）：
    //    首次调用 push_preview_confirmed 必须先触发 MCP initialize + tools/list 发现彩屏能力，返回 Confirmed（不得跳过握手退化为 Sent）
    let lazy_server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Echo,
            conversation: None,
            eager_device_mcp: false,
            mqtt: Some(crate::MqttConfig {
                port: 0,
                udp_port: 0,
            }),
            ..ServerConfig::default()
        },
        reg.clone(),
    )
    .unwrap();
    let lazy_ports = lazy_server.mqtt_ports().expect("MQTT 已监听");
    let (_, lazy_ota) = ota(&lazy_server, Some(DEVICE));
    let lazy_token = lazy_ota["mqtt"]["password"].as_str().unwrap().to_owned();
    let (mut lazy_dev, lazy_acc) =
        MqttDevice::connect(lazy_ports.port, CLIENT, DEVICE, &lazy_token);
    assert_eq!(lazy_acc, 0);
    wait_until("懒握手常连会话上线", || {
        lazy_server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_id == DEVICE && !s.device_tools_ready)
    });
    let lazy_responder = std::thread::spawn(move || {
        let init = lazy_dev.read_mcp();
        assert_eq!(init["method"], "initialize");
        lazy_dev.reply_mcp(&init["id"], serde_json::json!({"capabilities": {}}));
        assert_eq!(lazy_dev.read_mcp()["method"], "notifications/initialized");
        let list = lazy_dev.read_mcp();
        assert_eq!(list["method"], "tools/list");
        lazy_dev.reply_mcp(
            &list["id"],
            serde_json::json!({
                "tools": [
                    {"name": "self.screen.preview_image", "description": "预览", "inputSchema": {"type": "object"}}
                ]
            }),
        );
        let call = lazy_dev.read_mcp();
        assert_eq!(call["params"]["name"], "self.screen.preview_image");
        lazy_dev.reply_mcp(
            &call["id"],
            serde_json::json!({"content": [{"type": "text", "text": "true"}]}),
        );
        let _stt = lazy_dev.read_json();
        lazy_dev
    });
    let lazy_delivery = lazy_server
        .commander()
        .unwrap()
        .push_preview_confirmed(DEVICE, Some(&png_1x1), "懒握手彩屏推图", None)
        .expect("懒握手彩屏设备应先完成 MCP 握手并返回 Confirmed");
    assert_eq!(lazy_delivery, crate::DeviceDelivery::Confirmed);
    let _lazy_dev = lazy_responder.join().unwrap();
    lazy_server.stop();
}

/// 第 2 轮回归（原#6 补漏 + 新#5）：
/// 1) 已声明 `features.mcp = true` 的 WebSocket 彩屏设备：即使 `initialize` 耗时 650ms（> 400ms），
///    仍等待完整握手并走 `self.screen.preview_image` 返回 `Confirmed`，绝不提前降级为文字卡；
/// 2) 启用 MCP 的设备执行 `ShowScene`（发送 `ServerMessage::Llm` 后仅靠 `ping` 探活）：返回 `Sent` 而非 `Confirmed`；
/// 3) 忙碌中暂存 `pending_oled_preview` 后，若本轮无任何语音合成输出（空回复 / 静默结束），对话结束当刻仍自动排空补发预览卡。
#[test]
fn ws_mcp_color_preview_waits_past_400ms_show_scene_reports_sent_and_silent_turn_flushes_oled_card()
{
    struct HoldSilentLlm(Arc<tokio::sync::Notify>);
    impl Llm for HoldSilentLlm {
        fn chat<'a>(
            &'a self,
            _: &'a [ChatMessage],
            _: &'a [ToolSpec],
            _: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
            Box::pin(async move {
                self.0.notified().await;
                Ok(LlmReply {
                    text: String::new(),
                    tool_calls: Vec::new(),
                    usage: None,
                })
            })
        }
    }

    // 1) WebSocket（mcp = true）慢握手彩屏（650ms > 400ms）不降级 + ShowScene 返回 Sent
    let (ws_server, ws_reg) = start();
    *ws_reg.hardware_prefs.lock().unwrap() = Some(HardwarePrefs {
        screen_pack: Some(crate::screen_pack::pack_marker(
            crate::ScreenCardStyle::MossHud,
        )),
        ..HardwarePrefs::default()
    });
    let mut ws_dev = allowed_device_with(&ws_server, &ws_reg, 1, true);
    let png_2x2 = {
        let mut buf = Vec::new();
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 200, 120, 255]));
        img.write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        buf
    };
    let ws_responder = std::thread::spawn(move || {
        let init = read_mcp(&mut ws_dev);
        assert_eq!(init["method"], "initialize");
        // 模拟彩屏设备初始化耗时 650ms（超过旧逻辑的 400ms 宽限，但在 3s 控制超时内）
        std::thread::sleep(Duration::from_millis(650));
        reply_mcp(
            &mut ws_dev,
            &init["id"],
            serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
        );
        assert_eq!(read_mcp(&mut ws_dev)["method"], "notifications/initialized");
        let list = read_mcp(&mut ws_dev);
        assert_eq!(list["method"], "tools/list");
        reply_mcp(
            &mut ws_dev,
            &list["id"],
            serde_json::json!({
                "tools": [
                    {"name": "self.screen.get_info", "description": "屏幕信息", "inputSchema": {"type": "object"}},
                    {"name": "self.screen.preview_image", "description": "预览图", "inputSchema": {"type": "object"}}
                ]
            }),
        );
        // 可能先收到 get_info，也可能紧接着收到 preview_image：按顺序应答直到拿到 preview_image
        loop {
            let msg = read_json(&mut ws_dev);
            assert_ne!(
                msg["type"], "alert",
                "已声明 MCP 的 WebSocket 彩屏在 650ms 内完成握手，绝不能提前降级为文字 alert：{msg}"
            );
            if msg["type"] != "mcp" {
                continue;
            }
            let payload = &msg["payload"];
            if payload["params"]["name"] == "self.screen.get_info" {
                reply_mcp(
                    &mut ws_dev,
                    &payload["id"],
                    serde_json::json!({"content": [{"type": "text", "text": "{\"width\":240,\"height\":240,\"monochrome\":false}"}]}),
                );
            } else if payload["params"]["name"] == "self.screen.preview_image" {
                reply_mcp(
                    &mut ws_dev,
                    &payload["id"],
                    serde_json::json!({"content": [{"type": "text", "text": "true"}]}),
                );
                break;
            }
        }
        ws_dev
    });
    let ws_color_delivery = ws_server
        .commander()
        .unwrap()
        .push_preview_confirmed(DEVICE, Some(&png_2x2), "慢握手彩屏图片预览", None)
        .expect("650ms 内完成握手的 WebSocket 彩屏应走图片预览并返回 Confirmed");
    assert_eq!(ws_color_delivery, crate::DeviceDelivery::Confirmed);
    let mut ws_dev = ws_responder.join().unwrap();

    // 2) 同台 MCP 设备（已启用画风包）调用 push_scene_confirmed（走 ShowScene，发送 llm 场景名 + ping 探活）：返回 Sent 而非 Confirmed
    let scene_responder = std::thread::spawn(move || {
        let mut saw_llm = false;
        loop {
            let msg = read_json(&mut ws_dev);
            if msg["type"] == "llm" && msg["emotion"] == "bot_listen" {
                saw_llm = true;
            } else if msg["type"] == "mcp" && msg["payload"]["method"] == "ping" {
                reply_mcp(&mut ws_dev, &msg["payload"]["id"], serde_json::json!({}));
                break;
            }
        }
        assert!(saw_llm, "应先下发 llm 场景消息");
        ws_dev
    });
    let scene_delivery = ws_server
        .commander()
        .unwrap()
        .push_scene_confirmed(
            DEVICE,
            crate::BotPose::Listening,
            Some(crate::ScreenCardStyle::GoggleBot),
        )
        .expect("ShowScene 投递成功");
    assert_eq!(
        scene_delivery,
        crate::DeviceDelivery::Sent,
        "无画风包工具时 ping 仅确认存活，ShowScene 应返回 Sent 而非 Confirmed"
    );
    let mut ws_dev = scene_responder.join().unwrap();
    let _ = ws_dev.close(None);
    ws_server.stop();

    // 3) 忙碌中暂存 OLED 文字卡，随后本轮因空回复（无音频播出）直接结束 -> 必须当场排空补发 `[预览]` 卡片
    let release_silent = Arc::new(tokio::sync::Notify::new());
    let silent_conv = Conversation::new(
        Arc::new(FakeAsr::default()),
        Arc::new(HoldSilentLlm(release_silent.clone())),
        Arc::new(FakeTts::default()),
        Arc::new(NoTools),
        ConversationSettings {
            wait_cue: false,
            ..ConversationSettings::default()
        },
    );
    let reg = Arc::new(FakeRegistry::default());
    reg.set(DEVICE, DeviceStatus::Allowed);
    let silent_server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(silent_conv)),
            device_control_timeout: Duration::from_secs(2),
            ..ServerConfig::default()
        },
        reg.clone(),
    )
    .unwrap();
    let mut oled_dev = allowed_device_with(&silent_server, &reg, 1, true);
    let init = read_mcp(&mut oled_dev);
    reply_mcp(
        &mut oled_dev,
        &init["id"],
        serde_json::json!({"capabilities": {}}),
    );
    assert_eq!(
        read_mcp(&mut oled_dev)["method"],
        "notifications/initialized"
    );
    let list = read_mcp(&mut oled_dev);
    reply_mcp(&mut oled_dev, &list["id"], serde_json::json!({"tools": []}));
    wait_until("OLED 设备工具表就绪", || {
        silent_server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_id == DEVICE && s.device_tools_ready)
    });

    speak_manual(&mut oled_dev, 1, 260);
    wait_until("进入 thinking", || {
        silent_server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_id == DEVICE && s.state == "thinking")
    });
    let queue_responder = std::thread::spawn(move || {
        loop {
            let msg = read_json(&mut oled_dev);
            if msg["type"] == "mcp" && msg["payload"]["method"] == "ping" {
                reply_mcp(&mut oled_dev, &msg["payload"]["id"], serde_json::json!({}));
                break;
            }
        }
        oled_dev
    });
    let queued = silent_server
        .commander()
        .unwrap()
        .push_preview_confirmed(DEVICE, None, "无音频轮补发预览卡", None)
        .expect("思考中推屏返回 Queued");
    assert_eq!(queued, crate::DeviceDelivery::Queued);
    let mut oled_dev = queue_responder.join().unwrap();

    // 放行空回复轮次（0 帧音频，不经过 stop_speaking），验证预览卡立即补发上屏
    release_silent.notify_one();
    let flushed = loop {
        let v = read_json(&mut oled_dev);
        if v["type"] == "stt"
            && v["text"]
                .as_str()
                .is_some_and(|t| t.contains("无音频轮补发预览卡"))
        {
            break v;
        }
    };
    assert_eq!(flushed["text"], "[预览] 无音频轮补发预览卡");
    let _ = oled_dev.close(None);

    // 4) 无 MCP 的 WebSocket 会话在等待首轮 Ping 回包期间结束对话回到 idle：
    //    收到首轮 Pong 后才补发文字卡，必须等待紧跟文字卡之后的第二轮 Pong 才返回 Sent（绝不提前报已发送）
    let mut ws_nomcp = allowed_device_with(&silent_server, &reg, 1, false);
    speak_manual(&mut ws_nomcp, 1, 260);
    wait_until("ws_nomcp 进入 thinking", || {
        silent_server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_id == DEVICE && s.state == "thinking")
    });
    let (ws_race_tx, ws_race_rx) = std::sync::mpsc::channel();
    let silent_cmd = silent_server.commander().unwrap();
    std::thread::spawn(move || {
        let _ = ws_race_tx.send(silent_cmd.push_preview_confirmed(
            DEVICE,
            None,
            "WS忙碌转空闲二次Pong确认",
            None,
        ));
    });
    // 先读出探活 Ping(nonce_1)（手动处理控制帧以便精确分步回 Pong）
    let first_ping_payload = loop {
        match ws_nomcp.read().unwrap() {
            tungstenite::Message::Ping(data) if data.len() == 8 => break data,
            _ => {}
        }
    };
    // 放行空回复让会话先回到 idle，再只回发第一轮 Pong(nonce_1)，但暂不读取后续帧（使 tungstenite 不自动回第二轮 Pong）
    release_silent.notify_one();
    wait_until("ws_nomcp 回到 idle", || {
        silent_server
            .active_device_sessions()
            .iter()
            .any(|s| s.device_id == DEVICE && s.state == "idle")
    });
    ws_nomcp
        .send(tungstenite::Message::Pong(first_ping_payload.clone()))
        .unwrap();
    ws_nomcp.flush().unwrap();
    assert!(
        ws_race_rx.recv_timeout(Duration::from_millis(80)).is_err(),
        "首轮 Pong 只确认了补发前的探活，在文字卡之后的第二轮 Pong 到达前绝不能提前返回 Sent"
    );
    // 现在读取补发的 Alert 文字卡与第二轮 Ping(nonce_2)，回发 Pong(nonce_2) 后才应返回 Sent
    let mut saw_card = false;
    let second_ping_payload = loop {
        match ws_nomcp.read().unwrap() {
            tungstenite::Message::Text(txt) if txt.contains("WS忙碌转空闲二次Pong确认") => {
                saw_card = true;
            }
            tungstenite::Message::Ping(data) if data.len() == 8 && data != first_ping_payload => {
                break data;
            }
            _ => {}
        }
    };
    assert!(saw_card, "第二轮 Ping 前必须已发出预览文字卡");
    ws_nomcp
        .send(tungstenite::Message::Pong(second_ping_payload))
        .unwrap();
    ws_nomcp.flush().unwrap();
    let ws_race_res = ws_race_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("收到第二轮 Pong 后立即完成")
        .expect("WebSocket 补发确认成功");
    assert_eq!(ws_race_res, crate::DeviceDelivery::Sent);
    let _ = ws_nomcp.close(None);
    silent_server.stop();
}
