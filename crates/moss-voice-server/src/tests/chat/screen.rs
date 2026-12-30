//! n70 小智全屏画风：假设备（不连真实小智），验证服务端按场景发表情名、开始雕刻才推刀路。
use std::io::{Read, Write};

use super::*;
use moss_voice_providers::BoxFuture;
use tungstenite::client::IntoClientRequest;

struct ScreenTools {
    payload: Arc<Mutex<Value>>,
    preview_reads: Arc<Mutex<Vec<String>>>,
}

impl ToolExecutor for ScreenTools {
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
        let snap = self.payload.lock().unwrap().clone();
        Box::pin(async move { Some(snap) })
    }
    fn workflow_preview<'a>(
        &'a self,
        _: &'a ToolContext,
        workflow_id: &'a str,
    ) -> BoxFuture<'a, Option<Vec<u8>>> {
        self.preview_reads
            .lock()
            .unwrap()
            .push(workflow_id.to_owned());
        // 白底黑线的刀路预览图
        let mut img = image::RgbImage::from_pixel(400, 300, image::Rgb([255, 255, 255]));
        for x in 50..350 {
            img.put_pixel(x, 150, image::Rgb([0, 0, 0]));
        }
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        Box::pin(async move { Some(png) })
    }
}

struct Rig {
    server: VoiceServer,
    registry: Arc<FakeRegistry>,
    payload: Arc<Mutex<Value>>,
    preview_reads: Arc<Mutex<Vec<String>>>,
}

fn rig(pack: bool) -> Rig {
    let payload = Arc::new(Mutex::new(serde_json::json!({ "workflows": [] })));
    let preview_reads = Arc::new(Mutex::new(Vec::new()));
    let tools = Arc::new(ScreenTools {
        payload: payload.clone(),
        preview_reads: preview_reads.clone(),
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&["😊好的，马上开始。"])])),
        ..Default::default()
    });
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok("开始吧".to_owned())])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        asr,
        llm,
        Arc::new(FakeTts::default()),
        tools,
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    if pack {
        *registry.hardware_prefs.lock().unwrap() = Some(HardwarePrefs {
            screen_pack: Some(crate::screen_pack::pack_marker(
                crate::ScreenCardStyle::MossHud,
            )),
            ..HardwarePrefs::default()
        });
    }
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            playback_start_ms: 80,
            job_poll_interval: Duration::from_millis(60),
            screen_card_style: crate::ScreenCardStyle::MossHud,
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    Rig {
        server,
        registry,
        payload,
        preview_reads,
    }
}

/// 立创·实战派 320×240 彩屏握手（工具清单 + 屏幕信息）。
fn color_device(rig: &Rig) -> Device {
    let mut device = allowed_device_with(&rig.server, &rig.registry, 1, true);
    let init = read_mcp(&mut device);
    reply_mcp(
        &mut device,
        &init["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(read_mcp(&mut device)["method"], "notifications/initialized");
    let list = read_mcp(&mut device);
    reply_mcp(
        &mut device,
        &list["id"],
        serde_json::json!({"tools": [
            {"name": "self.screen.get_info", "description": "屏幕信息", "inputSchema": {"type": "object", "properties": {}}},
            {"name": "self.screen.preview_image", "description": "图片预览", "inputSchema": {"type": "object", "properties": {"url": {"type": "string"}}}}
        ]}),
    );
    let info = read_mcp(&mut device);
    reply_mcp(
        &mut device,
        &info["id"],
        serde_json::json!({"content": [{"type": "text", "text": "{\"width\":320,\"height\":240,\"monochrome\":false}"}], "isError": false}),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while rig.server.status().sessions[0].screen_width != Some(320) {
        assert!(std::time::Instant::now() < deadline, "等屏幕信息超时");
        std::thread::sleep(Duration::from_millis(10));
    }
    device
}

/// 读到 `tts stop` 为止，返回途中设备收到的表情名（跳过音频）。
fn emotions_until_tts_stop(device: &mut Device) -> Vec<String> {
    let mut emotions = Vec::new();
    loop {
        if let Message::Text(text) = device.read().unwrap() {
            let v: Value = serde_json::from_str(text.as_str()).unwrap();
            if v["type"] == "llm" {
                emotions.push(v["emotion"].as_str().unwrap().to_owned());
            }
            if v["type"] == "tts" && v["state"] == "stop" {
                return emotions;
            }
        }
    }
}

enum PreviewFetch {
    Image(image::DynamicImage),
    /// 地址已经滚出 12 张缓存：404，可以改拉套接字里更新的一张。
    NotFound,
    /// 500、图片损坏、连不上。换地址掩盖不了，当场失败。
    Failed(String),
}

/// 雕刻进度每拍换一张，缓存只留最近 12 张。整仓并行时这条测试可能晚半拍，
/// 先看到的地址已经滚出缓存（404 空正文）。只在 404 时改拉套接字里还排着的最新一张。
/// 重试读走的表情和字幕放进第二项，后面的断言还要看见它们。
fn load_current_preview(device: &mut Device, url: &str) -> (image::DynamicImage, Vec<Value>) {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(2))
        .no_proxy()
        .build()
        .unwrap();
    let mut url = url.to_owned();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut carried = Vec::new();
    loop {
        match fetch_preview_png(&client, &url) {
            PreviewFetch::Image(img) => {
                device
                    .get_mut()
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                return (img, carried);
            }
            PreviewFetch::Failed(err) => panic!("预览读取失败，不再换地址：{err}"),
            PreviewFetch::NotFound => {}
        }
        assert!(
            Instant::now() < deadline,
            "预览地址一直是 404，套接字上也没有更新的图"
        );
        let (next_url, kept) = newest_queued_preview_url(device, deadline);
        carried.extend(kept);
        url = next_url;
    }
}

fn fetch_preview_png(client: &reqwest::blocking::Client, url: &str) -> PreviewFetch {
    let response = match client.get(url).send() {
        Ok(response) => response,
        Err(err) => return PreviewFetch::Failed(err.to_string()),
    };
    let status = response.status();
    let bytes = match response.bytes() {
        Ok(bytes) => bytes,
        Err(err) => return PreviewFetch::Failed(err.to_string()),
    };
    match image::load_from_memory(&bytes) {
        Ok(img) => PreviewFetch::Image(img),
        Err(_) if status.as_u16() == 404 => PreviewFetch::NotFound,
        Err(_) => PreviewFetch::Failed(format!("HTTP {status}，{} 字节", bytes.len())),
    }
}

fn newest_queued_preview_url(device: &mut Device, deadline: Instant) -> (String, Vec<Value>) {
    device
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(40)))
        .unwrap();
    let mut latest = None;
    let mut kept = Vec::new();
    while Instant::now() < deadline {
        match device.read() {
            Ok(Message::Text(text)) => {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "mcp" && value["payload"]["id"].is_number() {
                    reply_mcp(
                        device,
                        &value["payload"]["id"],
                        serde_json::json!({"content": [{"type": "text", "text": "true"}]}),
                    );
                }
                if value["type"] == "mcp"
                    && value["payload"]["params"]["name"] == "self.screen.preview_image"
                    && let Some(found) = value["payload"]["params"]["arguments"]["url"].as_str()
                {
                    latest = Some(found.to_owned());
                } else {
                    kept.push(value);
                }
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(err))
                if err.kind() == std::io::ErrorKind::WouldBlock
                    || err.kind() == std::io::ErrorKind::TimedOut =>
            {
                if latest.is_some() {
                    break;
                }
            }
            Err(err) => panic!("读更新的预览地址失败：{err}"),
        }
    }
    device
        .get_mut()
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    (
        latest.expect("缓存里的旧预览已经失效，套接字上也没有更新的预览地址"),
        kept,
    )
}

/// 读文本消息直到满足条件；途中的设备工具调用一律回成功（模拟固件拉图）。
fn read_until(device: &mut Device, mut done: impl FnMut(&Value) -> bool) -> Vec<Value> {
    let mut seen = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        assert!(
            std::time::Instant::now() < deadline,
            "等待超时，已收到 {seen:?}"
        );
        if let Message::Text(text) = device.read().unwrap() {
            let v: Value = serde_json::from_str(text.as_str()).unwrap();
            if v["type"] == "mcp" && v["payload"]["id"].is_number() {
                reply_mcp(
                    device,
                    &v["payload"]["id"],
                    serde_json::json!({"content": [{"type": "text", "text": "true"}]}),
                );
            }
            let stop = done(&v);
            seen.push(v);
            if stop {
                return seen;
            }
        }
    }
}

#[test]
fn screen_pack_device_switches_full_screen_scenes_for_conversation_and_engraving() {
    let rig = rig(true);
    let mut device = color_device(&rig);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !rig.server.status().sessions[0].screen_pack {
        assert!(
            std::time::Instant::now() < deadline,
            "设备偏好里的画风包标记要进会话视图"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    // 对话：聆听 → 思考 → 说话 → 回复带 😊 换成“开心”，全是当前画风（太空舱）的全屏场景名
    speak_manual(&mut device, 1, 260);
    let emotions = emotions_until_tts_stop(&mut device);
    assert_eq!(
        emotions,
        ["hud_listen", "hud_think", "hud_happy"],
        "刷了画风包的设备不再收到固件标准表情名"
    );

    // 开始雕刻：底层切“雕刻”画面 + 一行进度字，中央叠这次任务的刀路进度卡（只取一次刀路）
    *rig.payload.lock().unwrap() = serde_json::json!({
        "workflows": [{
            "workflow_id": "wf-pack-1",
            "status": "sending",
            "confirmation_snapshot": { "power": 600, "feed_rate": 1200 },
            "live_progress": { "lines_sent": 500, "total_lines": 1000, "elapsed_ms": 10_000 }
        }]
    });
    let seen = read_until(&mut device, |v| {
        v["type"] == "mcp" && v["payload"]["params"]["name"] == "self.screen.preview_image"
    });
    let llm: Vec<_> = seen.iter().filter(|v| v["type"] == "llm").collect();
    assert_eq!(llm.last().unwrap()["emotion"], "hud_engrave");
    let progress = seen
        .iter()
        .find(|v| v["type"] == "stt")
        .expect("雕刻进度写在字幕里");
    assert!(
        progress["text"]
            .as_str()
            .unwrap()
            .starts_with("[雕刻中] 50%"),
        "{progress}"
    );
    let url = seen.last().unwrap()["payload"]["params"]["arguments"]["url"]
        .as_str()
        .unwrap()
        .to_owned();
    let (img, carried) = load_current_preview(&mut device, &url);
    assert_eq!((img.width(), img.height()), (160, 120), "中央半屏 1:1");
    // 下一拍：表情和字幕没变就不重发，只续推刀路卡。
    // 重试时读走的消息放回去，断言才能看见它们。
    let mut next = carried;
    next.extend(read_until(&mut device, |v| {
        v["type"] == "mcp" && v["payload"]["params"]["name"] == "self.screen.preview_image"
    }));
    assert!(
        next.iter()
            .all(|v| v["type"] != "llm" && v["type"] != "stt"),
        "{next:?}"
    );
    assert_eq!(rig.preview_reads.lock().unwrap().as_slice(), ["wf-pack-1"]);

    // 雕完：完工画面 + 结果字幕，播报期间保持完工画面
    *rig.payload.lock().unwrap() = serde_json::json!({
        "workflows": [{
            "workflow_id": "wf-pack-1",
            "status": "completed",
            "send_result": { "lines_sent": 1000, "total_lines": 1000 }
        }]
    });
    let seen = read_until(&mut device, |v| v["type"] == "tts" && v["state"] == "start");
    let celebrate_at = seen
        .iter()
        .position(|v| v["type"] == "llm" && v["emotion"] == "hud_celebrate")
        .expect("完工先切全屏庆祝画面");
    assert!(
        seen[celebrate_at..]
            .iter()
            .any(|v| v["type"] == "stt" && v["text"] == "[雕刻完成] 共 1000 行")
    );
    assert!(
        !seen[celebrate_at..]
            .iter()
            .any(|v| v["type"] == "mcp"
                && v["payload"]["params"]["name"] == "self.screen.preview_image"),
        "刷了画风包的设备进入完工阶段后不再推半屏完工徽章: {:?}",
        &seen[celebrate_at..]
    );
    let during_notice = emotions_until_tts_stop(&mut device);
    assert_eq!(
        during_notice.first().map(String::as_str),
        Some("hud_celebrate")
    );

    // 语音中心试看：直接切全屏场景，不推图
    rig.server
        .push_scene_card(
            crate::BotPose::Listening,
            Some(crate::ScreenCardStyle::GoggleBot),
            Some(DEVICE),
        )
        .unwrap();
    let seen = read_until(&mut device, |v| v["type"] == "llm");
    assert_eq!(seen.last().unwrap()["emotion"], "bot_listen");
    assert!(seen.iter().all(|v| v["type"] != "mcp"));
}

#[test]
fn device_without_screen_pack_keeps_official_emotions() {
    let rig = rig(false);
    let mut device = color_device(&rig);
    speak_manual(&mut device, 1, 260);
    let emotions = emotions_until_tts_stop(&mut device);
    assert_eq!(
        emotions,
        ["happy"],
        "没刷画风包：只转发大模型表情，不发画风场景名"
    );
    assert!(!rig.server.status().sessions[0].screen_pack);
}

#[test]
fn basic_font_device_receives_glyph_push_on_stt_and_tts_sentences() {
    let rig = rig(false);
    *rig.registry.hardware_prefs.lock().unwrap() = Some(HardwarePrefs {
        // 旧版无字库画风包标记：在线期间仍保持全屏画风动图，同时靠 glyph_push 实时补齐汉字
        screen_pack: Some("moss-screen-1:moss_hud".into()),
        ..HardwarePrefs::default()
    });
    let mut device = color_device(&rig);
    send_json(
        &mut device,
        r#"{"type":"hello","version":1,"features":{"mcp":true,"glyph_push":true},"text_font":{"bundle":"noto-v1","charset":"basic","size":20,"bpp":4}}"#,
    );
    speak_manual(&mut device, 1, 260);
    let seen = read_until(&mut device, |v| v["type"] == "tts" && v["state"] == "stop");
    let stt = seen
        .iter()
        .find(|v| v["type"] == "stt")
        .expect("收到 stt 消息");
    assert_eq!(stt["text"], "开始吧");
    assert_eq!(stt["glyph_push"]["v"], 1);
    assert_eq!(stt["glyph_push"]["bundle"], "noto-v1");
    assert!(
        !stt["glyph_push"]["glyphs"].as_array().unwrap().is_empty(),
        "stt 应附带缺失汉字点阵"
    );

    let sentences: Vec<_> = seen
        .iter()
        .filter(|v| v["type"] == "tts" && v["state"] == "sentence_start")
        .collect();
    assert!(!sentences.is_empty());
    assert!(
        sentences.iter().any(|s| {
            s["glyph_push"]["glyphs"]
                .as_array()
                .is_some_and(|g| !g.is_empty())
        }),
        "sentence_start 应附带缺失汉字点阵: {sentences:?}"
    );
}

#[test]
fn common_font_device_hot_loads_full_bundle_for_rare_and_multilingual_glyphs() {
    let tmp = tempfile::tempdir().unwrap();
    let full_dir = tmp.path().join("noto_v1_full");

    let tools = Arc::new(ScreenTools {
        payload: Arc::new(Mutex::new(serde_json::json!({ "workflows": [] }))),
        preview_reads: Arc::new(Mutex::new(Vec::new())),
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&[
            "好的，𠮷野家桜激光雕刻椴木准备开始。",
        ])])),
        ..Default::default()
    });
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok("雕刻椴木".to_owned())])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        asr,
        llm,
        Arc::new(FakeTts::default()),
        tools,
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
            job_poll_interval: Duration::from_millis(60),
            full_font_dir: Some(full_dir.clone()),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();

    // 服务启动后才把 noto_v1_full 下载解压就位：验证无需重启服务直接热生效
    crate::glyph_font::test_fixtures::write_synthetic_full_bundle(&full_dir);

    let mut device = allowed_device_with(&server, &registry, 1, true);
    let init = read_mcp(&mut device);
    reply_mcp(
        &mut device,
        &init["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(read_mcp(&mut device)["method"], "notifications/initialized");
    let list = read_mcp(&mut device);
    reply_mcp(&mut device, &list["id"], serde_json::json!({"tools": []}));

    send_json(
        &mut device,
        r#"{"type":"hello","version":3,"features":{"mcp":true,"glyph_push":true},"text_font":{"bundle":"noto-v1","charset":"common","size":20,"bpp":4}}"#,
    );
    speak_manual(&mut device, 1, 260);
    let seen = read_until(&mut device, |v| v["type"] == "tts" && v["state"] == "stop");

    let stt = seen.iter().find(|v| v["type"] == "stt").expect("收到 stt");
    assert_eq!(stt["text"], "雕刻椴木");
    let stt_cps: Vec<u32> = stt["glyph_push"]["glyphs"]
        .as_array()
        .expect("common 设备缺‘椴’应随 stt 补发")
        .iter()
        .map(|g| g["codepoint"].as_u64().unwrap() as u32)
        .collect();
    assert_eq!(
        stt_cps,
        vec!['椴' as u32],
        "common 已含‘雕刻木’，只补发缺字‘椴’"
    );

    let tts_cps: Vec<u32> = seen
        .iter()
        .filter(|v| v["type"] == "tts" && v["state"] == "sentence_start")
        .filter_map(|v| v["glyph_push"]["glyphs"].as_array())
        .flatten()
        .map(|g| g["codepoint"].as_u64().unwrap() as u32)
        .collect();
    assert!(tts_cps.contains(&('𠮷' as u32)));
    assert!(tts_cps.contains(&('桜' as u32)));
    assert!(tts_cps.contains(&('椴' as u32)));
    assert!(!tts_cps.contains(&('雕' as u32)));
}

#[test]
fn glyph_gap_diagnostic_reports_count_without_leaking_user_or_reply_characters() {
    let tools = Arc::new(ScreenTools {
        payload: Arc::new(Mutex::new(serde_json::json!({ "workflows": [] }))),
        preview_reads: Arc::new(Mutex::new(Vec::new())),
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([say(&["回复含生僻字：𠮷。"])])),
        ..Default::default()
    });
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok("雕椴镭".to_owned())])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        asr,
        llm,
        Arc::new(FakeTts::default()),
        tools,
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
            job_poll_interval: Duration::from_millis(60),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();

    let mut device = allowed_device_with(&server, &registry, 1, true);
    let init = read_mcp(&mut device);
    reply_mcp(
        &mut device,
        &init["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(read_mcp(&mut device)["method"], "notifications/initialized");
    let list = read_mcp(&mut device);
    reply_mcp(&mut device, &list["id"], serde_json::json!({"tools": []}));

    send_json(
        &mut device,
        r#"{"type":"hello","version":3,"features":{"mcp":true,"glyph_push":true},"text_font":{"bundle":"noto-v1","charset":"common","size":20,"bpp":4}}"#,
    );
    speak_manual(&mut device, 1, 260);
    let _ = read_until(&mut device, |v| v["type"] == "tts" && v["state"] == "stop");

    let events = server.status().events;
    let gap_events: Vec<_> = events
        .iter()
        .filter(|e| e.text.contains("字幕缺字"))
        .collect();
    assert!(
        gap_events.len() >= 2,
        "STT 与 TTS 缺字应记录诊断事件: {gap_events:?}"
    );
    for event in &gap_events {
        assert!(
            event.text.contains("有 ") && event.text.contains(" 个"),
            "缺字事件只报告数量: {event:?}"
        );
        for secret in ["椴", "镭", "𠮷", "😀", "“", "”"] {
            assert!(
                !event.text.contains(secret)
                    && event.detail.as_deref().is_none_or(|d| !d.contains(secret)),
                "公共诊断事件禁止包含用户原话或回复具体字符 `{secret}`: {event:?}"
            );
        }
    }
}

struct BlockingWorkflowTool {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    payload: Arc<Mutex<Value>>,
}

impl ToolExecutor for BlockingWorkflowTool {
    fn tools(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "laser_workflow_tool".into(),
            description: "雕刻预览与发送".into(),
            parameters: serde_json::json!({"type": "object", "properties": {}}),
        }]
    }

    fn call<'a>(
        &'a self,
        _: &'a ToolContext,
        name: &'a str,
        _: &'a str,
    ) -> BoxFuture<'a, ToolOutcome> {
        assert_eq!(name, "laser_workflow_tool");
        let entered = self.entered.clone();
        let release = self.release.clone();
        Box::pin(async move {
            entered.notify_one();
            release.notified().await;
            ToolOutcome::Reply(r#"{"ok":true}"#.into())
        })
    }

    fn recent_workflows<'a>(&'a self, _: &'a ToolContext) -> BoxFuture<'a, Option<Value>> {
        let snap = self.payload.lock().unwrap().clone();
        Box::pin(async move { Some(snap) })
    }
}

#[test]
fn screen_pack_recovers_from_not_for_me_reports_live_tools_started_and_restores_sticky_subtitle() {
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let payload = Arc::new(Mutex::new(serde_json::json!({ "workflows": [] })));
    let tools = Arc::new(BlockingWorkflowTool {
        entered: entered.clone(),
        release: release.clone(),
        payload: payload.clone(),
    });
    let llm = Arc::new(FakeLlm {
        rounds: Mutex::new(VecDeque::from([
            // 第 1 轮：自动拾音听到旁人话“晚上吃啥”，模型调 stay_silent → NotForMe
            call("stay_silent"),
            // 第 2 轮：调慢工具 laser_workflow_tool → 回答
            call("laser_workflow_tool"),
            say(&["预览已生成。"]),
            // 第 3 轮：雕刻进行中旁人插话“喝水吗” → NotForMe，验证恢复雕刻常驻画面与 [雕刻中] 字幕
            call("stay_silent"),
        ])),
        ..Default::default()
    });
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([
            Ok("晚上吃啥".to_owned()),
            Ok("生成小猫预览".to_owned()),
            Ok("喝水吗".to_owned()),
        ])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        asr,
        llm,
        Arc::new(FakeTts::default()),
        tools,
        ConversationSettings::default(),
    );
    let registry = Arc::new(FakeRegistry::default());
    *registry.hardware_prefs.lock().unwrap() = Some(HardwarePrefs {
        screen_pack: Some(crate::screen_pack::pack_marker(
            crate::ScreenCardStyle::GoggleBot,
        )),
        ..HardwarePrefs::default()
    });
    let server = VoiceServer::start(
        ServerConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            playback_start_ms: 80,
            job_poll_interval: Duration::from_millis(60),
            screen_card_style: crate::ScreenCardStyle::GoggleBot,
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();

    let mut device = allowed_device_with(&server, &registry, 1, true);
    let init = read_mcp(&mut device);
    reply_mcp(
        &mut device,
        &init["id"],
        serde_json::json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}),
    );
    assert_eq!(read_mcp(&mut device)["method"], "notifications/initialized");
    let list = read_mcp(&mut device);
    reply_mcp(
        &mut device,
        &list["id"],
        serde_json::json!({"tools": [
            {"name": "self.screen.get_info", "description": "屏幕信息", "inputSchema": {"type": "object", "properties": {}}},
            {"name": "self.screen.preview_image", "description": "图片预览", "inputSchema": {"type": "object", "properties": {"url": {"type": "string"}}}}
        ]}),
    );
    let info = read_mcp(&mut device);
    reply_mcp(
        &mut device,
        &info["id"],
        serde_json::json!({"content": [{"type": "text", "text": "{\"width\":320,\"height\":240,\"monochrome\":false}"}], "isError": false}),
    );
    wait_until("设备画风包激活", || {
        server.status().sessions[0].screen_pack
    });

    // 1. 自动拾音模式下，Heard 切到 bot_think 后判为 NotForMe，必须自动回落到 bot_listen（绝不卡死在 bot_think）
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    let _ = read_until(&mut device, |v| {
        v["type"] == "llm" && v["emotion"] == "bot_listen"
    });
    send_audio(&mut device, 1, &uplink(&tone(UP, 300.0, 320, 8000.0)));
    send_audio(
        &mut device,
        1,
        &uplink(&vec![0i16; (UP * 400 / 1000) as usize]),
    );
    let seen_not_for_me = read_until(&mut device, |v| {
        v["type"] == "llm" && v["emotion"] == "bot_listen"
    });
    assert!(
        seen_not_for_me
            .iter()
            .any(|v| v["type"] == "llm" && v["emotion"] == "bot_think"),
        "识别完成后先切过 bot_think: {seen_not_for_me:?}"
    );
    assert_eq!(
        seen_not_for_me.last().unwrap()["emotion"],
        "bot_listen",
        "NotForMe 后必须自动回落到 bot_listen"
    );

    // 2. 长耗时工具执行期间（尚未返回前）：SessionView.active_tool 已即时置位，且屏幕收到 [执行中] 提示
    send_audio(&mut device, 1, &uplink(&tone(UP, 300.0, 320, 8000.0)));
    send_audio(
        &mut device,
        1,
        &uplink(&vec![0i16; (UP * 400 / 1000) as usize]),
    );
    let seen_tool_start = read_until(&mut device, |v| {
        v["type"] == "stt"
            && v["text"]
                .as_str()
                .is_some_and(|s| s.starts_with("[执行中]"))
    });
    assert_eq!(
        seen_tool_start.last().unwrap()["text"],
        "[执行中] 正在处理雕刻任务…"
    );
    wait_until("工具进行中 active_tool 即时可见", || {
        server.status().sessions[0].active_tool.as_deref() == Some("laser_workflow_tool")
    });
    release.notify_one();
    let _ = read_until(&mut device, |v| v["type"] == "tts" && v["state"] == "stop");

    // 3. 雕刻 50% 常驻期间，实时拾音（realtime）旁人话冲掉底栏字幕并判为 NotForMe 后，百分比不变也立即补回 [雕刻中] 50%
    *payload.lock().unwrap() = serde_json::json!({
        "workflows": [{
            "workflow_id": "wf-sticky-recover",
            "status": "sending",
            "confirmation_snapshot": { "power": 500, "feed_rate": 1500 },
            "live_progress": { "lines_sent": 500, "total_lines": 1000, "elapsed_ms": 12_000 }
        }]
    });
    let _ = read_until(&mut device, |v| {
        v["type"] == "stt"
            && v["text"]
                .as_str()
                .is_some_and(|s| s.starts_with("[雕刻中] 50%"))
    });
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"realtime"}"#,
    );
    let _ = read_until(&mut device, |v| {
        v["type"] == "stt"
            && v["text"]
                .as_str()
                .is_some_and(|s| s.starts_with("[雕刻中] 50%"))
    });
    send_audio(&mut device, 1, &uplink(&tone(UP, 300.0, 320, 8000.0)));
    send_audio(
        &mut device,
        1,
        &uplink(&vec![0i16; (UP * 400 / 1000) as usize]),
    );
    let _ = read_until(&mut device, |v| v["type"] == "stt" && v["text"] == "喝水吗");
    let recovered = read_until(&mut device, |v| {
        v["type"] == "stt"
            && v["text"]
                .as_str()
                .is_some_and(|s| s.starts_with("[雕刻中] 50%"))
    });
    assert!(
        recovered
            .iter()
            .any(|v| v["type"] == "llm" && v["emotion"] == "bot_engrave"),
        "NotForMe 后同步恢复 bot_engrave 常驻画面: {recovered:?}"
    );

    // 4. 不经过对话轮次的字幕（如不带图的预览文字）冲掉底栏、百分比不变时，下一次任务轮询经 set_sticky 比对补回
    server
        .push_preview_adaptive_with_ruler(None, "旁路字幕", None, Some(DEVICE))
        .unwrap();
    let _ = read_until(&mut device, |v| {
        v["type"] == "stt" && v["text"] == "[预览] 旁路字幕"
    });
    let refreshed = read_until(&mut device, |v| {
        v["type"] == "stt"
            && v["text"]
                .as_str()
                .is_some_and(|s| s.starts_with("[雕刻中] 50%"))
    });
    assert!(!refreshed.is_empty(), "底栏被冲掉后应自动补回 [雕刻中] 50%");
}

#[test]
fn auto_listen_transient_noise_ignored_preserves_and_restores_color_preview_hold() {
    let tools = Arc::new(ScreenTools {
        payload: Arc::new(Mutex::new(serde_json::json!({ "workflows": [] }))),
        preview_reads: Arc::new(Mutex::new(Vec::new())),
    });
    let llm = Arc::new(FakeLlm::default());
    // 咳嗽/杂音识别为空串 → TurnEvent::Ignored
    let asr = Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok(String::new())])),
        ..Default::default()
    });
    let conversation = Conversation::new(
        asr,
        llm,
        Arc::new(FakeTts::default()),
        tools,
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
            preview_hold_interval: Duration::from_millis(90),
            preview_hold_duration: Duration::from_millis(900),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();

    let rig_wrap = Rig {
        server,
        registry,
        payload: Arc::new(Mutex::new(Value::Null)),
        preview_reads: Arc::new(Mutex::new(Vec::new())),
    };
    let mut device = color_device(&rig_wrap);

    // 推一张待确认预览图进入 preview_hold
    let mut img = image::RgbImage::from_pixel(160, 120, image::Rgb([255, 255, 255]));
    img.put_pixel(80, 60, image::Rgb([0, 0, 0]));
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    rig_wrap
        .server
        .push_preview_adaptive_with_ruler(Some(&png), "宇航猫 50×48mm", None, Some(DEVICE))
        .unwrap();

    let first_push = read_until(&mut device, |v| {
        v["type"] == "stt" && v["text"] == "[预览] 宇航猫 50×48mm"
    });
    let preview_url = first_push.iter().find(|v| v["type"] == "mcp").unwrap()["payload"]["params"]
        ["arguments"]["url"]
        .as_str()
        .unwrap()
        .to_owned();

    // 进入自动拾音并送入一段短暂杂音（触发 VAD 起音与静音判停，但 ASR 返回空 → Ignored）
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    send_audio(&mut device, 1, &uplink(&tone(UP, 300.0, 280, 8000.0)));
    send_audio(
        &mut device,
        1,
        &uplink(&vec![0i16; (UP * 360 / 1000) as usize]),
    );

    // 杂音判为 Ignored 后，预览图与 [预览] 字幕均无感恢复，且后续 4s 周期续期照常继续！
    let restored = read_until(&mut device, |v| {
        v["type"] == "stt" && v["text"] == "[预览] 宇航猫 50×48mm"
    });
    assert!(
        restored.iter().any(|v| {
            v["type"] == "mcp"
                && v["payload"]["params"]["name"] == "self.screen.preview_image"
                && v["payload"]["params"]["arguments"]["url"] == preview_url
        }),
        "杂音被忽略后应立即补推预览图: {restored:?}"
    );
    let follow_refresh = read_until(&mut device, |v| {
        v["type"] == "mcp"
            && v["payload"]["params"]["name"] == "self.screen.preview_image"
            && v["payload"]["params"]["arguments"]["url"] == preview_url
    });
    assert!(!follow_refresh.is_empty(), "恢复后周期续期继续生效");
}

/// 识别压着不返回，直到测试在本轮进行中推完新预览再放行。
struct HeldEmptyAsr {
    started: std::sync::atomic::AtomicBool,
    release: tokio::sync::Semaphore,
}

impl Asr for HeldEmptyAsr {
    fn transcribe<'a>(
        &'a self,
        _pcm: &'a [i16],
        _sample_rate: u32,
    ) -> BoxFuture<'a, Result<String, ProviderError>> {
        Box::pin(async move {
            self.started
                .store(true, std::sync::atomic::Ordering::Release);
            self.release.acquire().await.unwrap().forget();
            Ok(String::new())
        })
    }
}

/// 在 `window` 时长内收下全部消息（顺手应答设备 MCP 调用），用于断言“这段时间里没发生某事”。
fn read_for(device: &mut Device, window: Duration) -> Vec<Value> {
    let mut seen = Vec::new();
    let deadline = std::time::Instant::now() + window;
    while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
        device
            .get_mut()
            .set_read_timeout(Some(left.max(Duration::from_millis(1))))
            .unwrap();
        let message = match device.read() {
            Ok(message) => message,
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                break;
            }
            Err(e) => panic!("读取失败: {e}"),
        };
        if let Message::Text(text) = message {
            let v: Value = serde_json::from_str(text.as_str()).unwrap();
            if v["type"] == "mcp" && v["payload"]["id"].is_number() {
                reply_mcp(
                    device,
                    &v["payload"]["id"],
                    serde_json::json!({"content": [{"type": "text", "text": "true"}]}),
                );
            }
            seen.push(v);
        }
    }
    device
        .get_mut()
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    seen
}

fn png_bytes() -> Vec<u8> {
    let mut img = image::RgbImage::from_pixel(160, 120, image::Rgb([255, 255, 255]));
    img.put_pixel(80, 60, image::Rgb([0, 0, 0]));
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    png
}

fn preview_rig(asr: Arc<dyn Asr>) -> Rig {
    let tools = Arc::new(ScreenTools {
        payload: Arc::new(Mutex::new(serde_json::json!({ "workflows": [] }))),
        preview_reads: Arc::new(Mutex::new(Vec::new())),
    });
    let conversation = Conversation::new(
        asr,
        Arc::new(FakeLlm::default()),
        Arc::new(FakeTts::default()),
        tools,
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
            preview_hold_interval: Duration::from_millis(90),
            preview_hold_duration: Duration::from_millis(3000),
            ..ServerConfig::default()
        },
        registry.clone(),
    )
    .unwrap();
    Rig {
        server,
        registry,
        payload: Arc::new(Mutex::new(Value::Null)),
        preview_reads: Arc::new(Mutex::new(Vec::new())),
    }
}

fn shows_image(messages: &[Value], url: &str) -> bool {
    messages.iter().any(|v| {
        v["type"] == "mcp"
            && v["payload"]["params"]["name"] == "self.screen.preview_image"
            && v["payload"]["params"]["arguments"]["url"] == url
    })
}

#[test]
fn preview_superseded_during_ignored_turn_is_not_restored() {
    let asr = Arc::new(HeldEmptyAsr {
        started: false.into(),
        release: tokio::sync::Semaphore::new(0),
    });
    let rig = preview_rig(asr.clone());
    let mut device = color_device(&rig);
    rig.server
        .push_preview_adaptive_with_ruler(Some(&png_bytes()), "旧预览 A", None, Some(DEVICE))
        .unwrap();
    let first = read_until(&mut device, |v| {
        v["type"] == "stt" && v["text"] == "[预览] 旧预览 A"
    });
    let url_a =
        first.iter().find(|v| v["type"] == "mcp").unwrap()["payload"]["params"]["arguments"]["url"]
            .as_str()
            .unwrap()
            .to_owned();

    // 自动拾音听到一段杂音：起音暂停续期，判停后预览 A 暂存进本轮（识别压着不返回）
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    send_audio(&mut device, 1, &uplink(&tone(UP, 300.0, 280, 8000.0)));
    send_audio(
        &mut device,
        1,
        &uplink(&vec![0i16; (UP * 360 / 1000) as usize]),
    );
    wait_until("判停后本轮进入识别", || {
        asr.started.load(std::sync::atomic::Ordering::Acquire)
    });
    // 本轮进行中桌面推来不带图的新预览 B：A 已被取代；会话记下 B 之后识别才返回
    rig.server
        .push_preview_adaptive_with_ruler(None, "新预览 B", None, Some(DEVICE))
        .unwrap();
    // 本轮没结束时 B 不会上屏：走两个来回，会话在第一个 pong 之后就会取走排在队列里的 B
    for _ in 0..2 {
        send_json(&mut device, r#"{"type":"ping"}"#);
        read_until(&mut device, |v| v["type"] == "pong");
    }
    asr.release.add_permits(1);

    // 判为杂音（Ignored）后不得把 A 的图弹回来
    let after = read_for(&mut device, Duration::from_millis(1500));
    assert!(
        !shows_image(&after, &url_a),
        "预览已被 B 取代，不得恢复旧预览 A 的图: {after:?}"
    );
}

#[test]
fn orphan_paused_preview_hold_is_dropped_when_listening_restarts() {
    let rig = preview_rig(Arc::new(FakeAsr {
        replies: Mutex::new(VecDeque::from([Ok(String::new())])),
        ..Default::default()
    }));
    let mut device = color_device(&rig);
    rig.server
        .push_preview_adaptive_with_ruler(Some(&png_bytes()), "旧预览 A", None, Some(DEVICE))
        .unwrap();
    let first = read_until(&mut device, |v| {
        v["type"] == "stt" && v["text"] == "[预览] 旧预览 A"
    });
    let url_a =
        first.iter().find(|v| v["type"] == "mcp").unwrap()["payload"]["params"]["arguments"]["url"]
            .as_str()
            .unwrap()
            .to_owned();

    // 起音（续期暂停）后还没判停，设备又发了一次自动 listen start：这段录音被丢弃，没有任何轮次接住预览
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    send_audio(&mut device, 1, &uplink(&tone(UP, 300.0, 280, 8000.0)));
    std::thread::sleep(Duration::from_millis(150));
    send_json(
        &mut device,
        r#"{"type":"listen","state":"start","mode":"auto"}"#,
    );
    // 之后的杂音轮次判为 Ignored，也不得把早已停止续期的旧卡片弹回
    send_audio(&mut device, 1, &uplink(&tone(UP, 300.0, 280, 8000.0)));
    send_audio(
        &mut device,
        1,
        &uplink(&vec![0i16; (UP * 360 / 1000) as usize]),
    );
    let after = read_for(&mut device, Duration::from_millis(1200));
    assert!(
        !shows_image(&after, &url_a),
        "拾音重新开始后孤儿暂停的预览必须作废，不得续期或弹回: {after:?}"
    );
}

fn serve_once(status: u16, reason: &str, body: Vec<u8>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let reason = reason.to_owned();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 2048];
        let _ = stream.read(&mut buf);
        let header = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(header.as_bytes()).unwrap();
        stream.write_all(&body).unwrap();
    });
    format!("http://127.0.0.1:{port}/preview.png")
}

fn socket_pair() -> (Device, Device) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let client_thread = std::thread::spawn(move || {
        let stream = std::net::TcpStream::connect(addr).unwrap();
        let request = format!("ws://127.0.0.1:{}/", addr.port())
            .into_client_request()
            .unwrap();
        tungstenite::client(request, stream).unwrap().0
    });
    let (stream, _) = listener.accept().unwrap();
    let server = tungstenite::accept(stream).unwrap();
    (client_thread.join().unwrap(), server)
}

fn preview_frame(url: &str) -> String {
    serde_json::json!({
        "type": "mcp",
        "payload": {
            "params": {
                "name": "self.screen.preview_image",
                "arguments": { "url": url }
            }
        }
    })
    .to_string()
}

fn send_frames(peer: &mut Device, frames: &[String]) {
    for frame in frames {
        peer.send(Message::text(frame.clone())).unwrap();
    }
    peer.flush().unwrap();
}

/// 套接字里已经排着一张好图。500 和坏图必须当场失败，不能改去拉它。
fn stop_on_bad_preview(bad_url: &str) {
    let good = serve_once(200, "OK", png_bytes());
    let (mut device, mut peer) = socket_pair();
    send_frames(&mut peer, &[preview_frame(&good)]);
    let _ = load_current_preview(&mut device, bad_url);
}

#[test]
#[should_panic(expected = "预览读取失败，不再换地址：HTTP 500")]
fn preview_http_500_does_not_fetch_a_newer_picture() {
    let bad = serve_once(500, "Internal Server Error", b"nope".to_vec());
    stop_on_bad_preview(&bad);
}

#[test]
#[should_panic(expected = "预览读取失败，不再换地址：HTTP 200")]
fn preview_corrupt_body_does_not_fetch_a_newer_picture() {
    let bad = serve_once(200, "OK", b"not-a-png".to_vec());
    stop_on_bad_preview(&bad);
}

#[test]
fn preview_retry_hands_back_emotion_and_subtitle() {
    let missing = serve_once(404, "Not Found", Vec::new());
    let good = serve_once(200, "OK", png_bytes());
    let (mut device, mut peer) = socket_pair();
    send_frames(
        &mut peer,
        &[
            r#"{"type":"llm","emotion":"hud_engrave"}"#.to_owned(),
            r#"{"type":"stt","text":"[雕刻中] 50%"}"#.to_owned(),
            preview_frame(&good),
        ],
    );
    let (img, drained) = load_current_preview(&mut device, &missing);
    drop(peer);
    assert_eq!((img.width(), img.height()), (160, 120));
    assert!(
        drained
            .iter()
            .any(|v| v["type"] == "llm" && v["emotion"] == "hud_engrave"),
        "重试读过的表情要交回去: {drained:?}"
    );
    assert!(
        drained.iter().any(|v| v["type"] == "stt"),
        "重试读过的字幕要交回去: {drained:?}"
    );
}
