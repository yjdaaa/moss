//! 实际语音协议、宿主、MCP 路由、SQLite 与发送线程。仅替换模型和设备传输。
use super::DesktopToolHost;
use crate::builtin::devices::{DbRegistry, ensure_device_token_secret};
use laser_device::{DeviceTransport, FakeGrbl, RealtimeCommand};
use laser_runtime::{RecordKind, RuntimeStore};
use moss_voice_providers::{
    Asr, BoxFuture, ChatMessage, Llm, LlmReply, Pcm, ProviderError, ToolCall, ToolSpec, Tts,
};
use moss_voice_server::{
    Conversation, ConversationSettings, HostTools, ServerConfig, ServerMode, VoiceServer,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    net::{Ipv4Addr, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tungstenite::{Message, client::IntoClientRequest};

const WF: &str = "laser_workflow_tool";
const CAL: &str = "run_calibration_grid_tool";
const SAFE: &str = "laser_safe_action_tool";

fn until(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "等待设备状态超时"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

struct Machine {
    fake: FakeGrbl,
    replies: Mutex<VecDeque<String>>,
    hold_frame: Arc<AtomicBool>,
}
impl DeviceTransport for Machine {
    fn write_line(&self, line: &str) -> Result<(), String> {
        self.fake.write_line(line)?;
        if !line.starts_with('$') && line != "G4 P0" {
            until(|| !self.hold_frame.load(Ordering::Acquire));
        }
        let mut q = self.replies.lock().unwrap();
        if line == "$$" {
            q.extend(["$30=1000", "$32=1", "$22=1"].map(str::to_owned));
        }
        q.push_back("ok".into());
        Ok(())
    }
    fn write_realtime(&self, c: RealtimeCommand) -> Result<(), String> {
        self.fake.write_realtime(c)?;
        if c == RealtimeCommand::StatusQuery {
            self.replies
                .lock()
                .unwrap()
                .push_back("<Idle|MPos:0,0,0|FS:0,0>".into());
        }
        Ok(())
    }
    fn read_line(&self) -> Result<Option<String>, String> {
        Ok(self.replies.lock().unwrap().pop_front())
    }
}

enum Step {
    Call(&'static str, Value),
    Say(&'static str),
}
use Step::*;
struct Script {
    app: Arc<laser_host::HostApplication>,
    users: Mutex<VecDeque<&'static str>>,
    steps: Mutex<VecDeque<Step>>,
    native: bool,
    permissions: Mutex<Vec<bool>>,
}
impl Asr for Script {
    fn transcribe<'a>(
        &'a self,
        _: &'a [i16],
        _: u32,
    ) -> BoxFuture<'a, Result<String, ProviderError>> {
        Box::pin(async { Ok(self.users.lock().unwrap().pop_front().unwrap().into()) })
    }
}
impl Tts for Script {
    fn synthesize<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<Pcm, ProviderError>> {
        Box::pin(async {
            Ok(Pcm {
                sample_rate: 16000,
                samples: tone(3200),
            })
        })
    }
}
fn tone(n: usize) -> Vec<i16> {
    (0..n)
        .map(|i| ((i as f32 * 0.12).sin() * 8000.0) as i16)
        .collect()
}
type Deltas = tokio::sync::mpsc::UnboundedSender<String>;
impl Llm for Script {
    fn uses_native_web_search(&self) -> bool {
        self.native
    }
    fn chat<'a>(
        &'a self,
        _: &'a [ChatMessage],
        _: &'a [ToolSpec],
        _: Deltas,
    ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
        panic!("对话必须传递联网开关")
    }
    fn chat_dialog_gated<'a>(
        &'a self,
        _messages: &'a [ChatMessage],
        _: &'a [ToolSpec],
        deltas: Deltas,
        _: Duration,
        allow: bool,
    ) -> BoxFuture<'a, Result<LlmReply, ProviderError>> {
        Box::pin(async move {
            self.permissions.lock().unwrap().push(allow);
            let mut reply = LlmReply {
                text: String::new(),
                tool_calls: vec![],
                usage: None,
            };
            match self.steps.lock().unwrap().pop_front().unwrap() {
                Say(text) => {
                    reply.text = text.into();
                    deltas.send(text.into()).unwrap();
                }
                Call(tool, mut args) => {
                    for (key, kind) in [
                        ("workflow_id", RecordKind::Workflow),
                        ("calibration_id", RecordKind::Calibration),
                    ] {
                        if args[key] == "latest" {
                            args[key] = json!(
                                self.app
                                    .db
                                    .list_recent(kind, 1)
                                    .unwrap()
                                    .first()
                                    .unwrap()
                                    .id
                            );
                        }
                    }
                    reply
                        .tool_calls
                        .push(ToolCall::new("call", tool, args.to_string()));
                }
            }
            Ok(reply)
        })
    }
}

type Device = tungstenite::WebSocket<TcpStream>;
fn connect(server: &VoiceServer, token: String) -> Device {
    let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, server.ws_port())).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let mut req = format!("ws://127.0.0.1:{}/xiaozhi/v1/", server.ws_port())
        .into_client_request()
        .unwrap();
    for (key, val) in [
        ("device-id", DEVICE),
        ("client-id", CLIENT),
        ("protocol-version", "1"),
        ("authorization", &format!("Bearer {token}")),
    ] {
        req.headers_mut().insert(key, val.parse().unwrap());
    }
    let mut ws = tungstenite::client(req, stream).unwrap().0;
    ws.send(Message::text(r#"{"type":"hello","version":1,"features":{"mcp":false},"transport":"websocket","audio_params":{"format":"opus","sample_rate":16000,"channels":1,"frame_duration":60}}"#)).unwrap();
    assert!(ws.read().unwrap().to_text().unwrap().contains("hello"));
    ws
}
const DEVICE: &str = "02:00:00:00:00:13";
const CLIENT: &str = "test-voice-consent";

fn speak(ws: &mut Device) -> String {
    ws.send(Message::text(
        r#"{"type":"listen","state":"start","mode":"manual"}"#,
    ))
    .unwrap();
    let mut encoder = moss_voice_server::audio::OpusEncoder::new(16000, 60).unwrap();
    for pcm in tone(9600).chunks(encoder.frame()) {
        ws.send(Message::binary(encoder.encode(pcm).unwrap()))
            .unwrap();
    }
    ws.send(Message::text(r#"{"type":"listen","state":"stop"}"#))
        .unwrap();
    let mut spoken = String::new();
    let mut audio = false;
    loop {
        match ws.read().unwrap() {
            Message::Binary(_) => audio = true,
            Message::Text(s) => {
                let v: Value = serde_json::from_str(&s).unwrap();
                if v["type"] == "tts" {
                    if v["state"] == "sentence_start" {
                        spoken.push_str(v["text"].as_str().unwrap());
                    }
                    if v["state"] == "stop" {
                        assert!(audio);
                        return spoken;
                    }
                }
            }
            _ => {}
        }
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Case {
    Text,
    Native,
    ImageBefore,
    ImageAfter,
    Draw,
    Calibration,
    Frame,
    Unlock,
}
use Case::*;
fn exercise(case: Case) {
    // `preview_generation` 为进程内全局计数；串行执行端到端用例，避免 `cargo test` 单进程并行互相冲掉代次。
    static SERIAL: Mutex<()> = Mutex::new(());
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let up = root.join("uploads");
    let gen_dir = root.join("generated");
    for path in [&up, &gen_dir] {
        std::fs::create_dir_all(path).unwrap();
    }
    let mut host = laser_host::HostApplication::init_with_runtime_dir(Some(root)).unwrap();
    let transports = Arc::new(Mutex::new(Vec::new()));
    let connections = transports.clone();
    let hold = Arc::new(AtomicBool::new(case == Frame));
    let hold_frame = hold.clone();
    let api = Arc::new(
        laser_api::ApiService::new(
            host.settings.clone(),
            laser_contracts::builtin_material_library(),
        )
        .with_runtime_path(root.into())
        .with_runtime_db(host.db.clone())
        .with_generated_root(gen_dir.clone())
        .with_upload_root(up.clone())
        .with_preview_roots(vec![gen_dir, up.clone()])
        .with_strict_mode(false)
        .with_transport_factory(Arc::new(move |_| {
            let fake = FakeGrbl::new([]);
            connections.lock().unwrap().push(fake.clone());
            Ok(Box::new(Machine {
                fake,
                replies: Mutex::default(),
                hold_frame: hold_frame.clone(),
            }) as Box<dyn DeviceTransport>)
        })),
    );
    host.api_service = api.clone();
    let app = Arc::new(host);
    if case == Text {
        use moss_voice_server::ToolHost;
        let desktop = DesktopToolHost { host: app.clone() };
        let args = json!({"action":"confirm_send","workflow_id":"missing"});
        assert!(
            desktop
                .laser_target(WF, &args)
                .unwrap_err()
                .contains("没连接")
        );
        api.connect_fake_for_test(&laser_device::ConnectionSpec::Tcp {
            host: "127.0.0.1".into(),
            port: 23,
        });
        assert!(
            desktop
                .laser_target(WF, &args)
                .unwrap_err()
                .contains("任务不存在")
        );
        assert!(
            desktop
                .laser_target(SAFE, &json!({"action":"home","x":1}))
                .unwrap_err()
                .contains("参数多余")
        );
    } else {
        api.connect_fake_for_test(&laser_device::ConnectionSpec::Tcp {
            host: "127.0.0.1".into(),
            port: 23,
        });
    }
    let token = {
        let db = app.db.lock().unwrap();
        db.voice_device_seen(DEVICE, CLIENT, "", "", "", 0.0)
            .unwrap();
        db.set_voice_device_status(DEVICE, laser_runtime::VOICE_DEVICE_ALLOWED, 0.0)
            .unwrap();
        moss_xiaozhi_proto::TokenSigner::new(ensure_device_token_secret(&db).unwrap()).issue(
            CLIENT,
            DEVICE,
            chrono::Utc::now().timestamp() as u64,
        )
    };
    let registry = DbRegistry {
        db: app.db.clone(),
        host: app.clone(),
        settings_file: root.join("settings.json"),
        chat_log_enabled: Arc::default(),
        chat_log_epoch: Arc::default(),
    };
    let mut users = vec!["刻个AB", "确认"];
    let mut id = String::from("latest");
    let mut steps = Vec::new();
    let mut questions = Vec::new();
    let png = up.join("sample.png");
    image::GrayImage::from_fn(32, 32, |x, y| image::Luma([((x + y) * 4) as u8]))
        .save(&png)
        .unwrap();
    match case {
        Unlock => {
            users = vec!["给机器解锁", "确认", "回零"];
            questions.extend(["确认解锁吗", "确认回零吗"]);
            steps.extend([
                Call(SAFE, json!({"action":"unlock","confirmed":false})),
                Say("确认解锁吗？"),
                Call(SAFE, json!({"action":"unlock","confirmed":true})),
                Say("已解锁，确认回零吗？"),
                Call(SAFE, json!({"action":"home","confirmed":true})),
            ]);
        }
        Calibration => {
            users[0] = "生成标定网格";
            questions.push("确认开始标定吗");
            steps.extend([Call(CAL,json!({"material":"椴木","thickness_mm":3,"laser_mode":"engrave","matrix_kind":"engrave","rows":4,"columns":3,"power_min":100,"power_max":500,"speed_min":600,"speed_max":2400})),Say("确认开始标定吗？"),Call(CAL,json!({"calibration_id":"latest","confirmed":true}))]);
        }
        _ => {
            steps.push(match case{
                ImageBefore|ImageAfter=>{
                    api.pause_gcode_write_until_waiter_for_test();
                    users[0]="预览这张图片";
                    Call(WF,json!({"action":"preview","source_type":"image","image_file":"sample.png","material":"椴木","thickness_mm":3.0,"width_mm":20.0,"height_mm":20.0,"pixel_size_mm":0.2,"image_mode":"dither","defer_gcode":true}))
                }
                Draw=>{
                    use base64::Engine;
                    let data=base64::engine::general_purpose::STANDARD.encode(std::fs::read(png).unwrap());
                    let (status,body)=api.dispatch_json("POST","/api/draw/preview",&json!({"image_data_url":format!("data:image/png;base64,{data}"),"material":"椴木","thickness_mm":3.0,"mode":"raster","scene_json":{"type":"excalidraw","version":2},"name":"挂件草稿","draft":true}),laser_contracts::CallerContext::Desktop);
                    assert_eq!(status,200,"{body}");
                    id=body["result"]["workflow_id"].as_str().unwrap().into();
                    users[0]="准备发送画板草稿";
                    Call(WF,json!({"action":"confirm_send","workflow_id":id,"confirmed":false}))
                }
                _=>Call(WF,json!({"action":"preview","text":"AB","material":"椴木","thickness_mm":3})),
            });
            if case == Frame {
                users.push("开始吧");
                questions.push("确认走边框吗");
                steps.extend([
                    Say("确认走边框吗？"),
                    Call(
                        WF,
                        json!({"action":"frame","workflow_id":id,"confirmed":true}),
                    ),
                ]);
            }
            questions.push("确认开始加工吗");
            steps.extend([
                Say("椴木三毫米，确认开始加工吗？"),
                Call(
                    WF,
                    json!({"action":"confirm_send","workflow_id":id,"confirmed":"true","x":null}),
                ),
            ]);
        }
    }
    steps.push(Say("操作结束。"));
    let count = users.len();
    let script = Arc::new(Script {
        app: app.clone(),
        users: Mutex::new(users.into()),
        steps: Mutex::new(steps.into()),
        native: case == Native,
        permissions: Mutex::default(),
    });
    let conversation = Conversation::new(
        script.clone(),
        script.clone(),
        script.clone(),
        Arc::new(HostTools::new(Arc::new(DesktopToolHost {
            host: app.clone(),
        }))),
        ConversationSettings::default(),
    );
    let server = VoiceServer::start(
        ServerConfig {
            bind: Ipv4Addr::LOCALHOST.into(),
            ws_port: 0,
            http_port: 0,
            mode: ServerMode::Chat,
            conversation: Some(Arc::new(conversation)),
            ..Default::default()
        },
        Arc::new(registry),
    )
    .unwrap();
    let mut ws = connect(&server, token);
    let mut spoken = String::new();
    let idle = || api.voice_motion_state().unwrap().2.is_empty();
    for i in 0..count {
        spoken.push_str(&speak(&mut ws));
        if i == 0 && matches!(case, ImageBefore | ImageAfter) {
            let row = app
                .db
                .list_recent(RecordKind::Workflow, 1)
                .unwrap()
                .remove(0);
            assert_eq!(row.payload["artifacts"]["gcode_materializing"], true);
            if case == ImageAfter {
                api.finish_gcode_for_test(&row.id);
            }
        }
        if case == Frame && i == 1 {
            assert!(!idle());
            hold.store(false, Ordering::Release);
            until(idle);
        }
    }
    until(idle);
    for question in questions {
        assert_eq!(spoken.matches(question).count(), 1, "{spoken}");
    }
    assert!(script.steps.lock().unwrap().is_empty());
    if case == Native {
        assert_eq!(
            *script.permissions.lock().unwrap(),
            [true, true, false, false]
        );
    }
    let logs: Vec<_> = transports
        .lock()
        .unwrap()
        .iter()
        .map(FakeGrbl::lines)
        .collect();
    if case == Unlock {
        for cmd in ["$X", "$H"] {
            assert_eq!(
                logs.iter().flatten().filter(|s| *s == cmd).count(),
                1,
                "{logs:?}"
            );
        }
    } else {
        let jobs: Vec<_> = logs
            .iter()
            .filter(|lines| {
                lines
                    .iter()
                    .any(|s| s.starts_with("G0") || s.starts_with("G1"))
            })
            .collect();
        assert_eq!(jobs.len(), 1 + usize::from(case == Frame), "{logs:?}");
        assert_eq!(
            jobs.iter()
                .filter(|lines| lines
                    .iter()
                    .any(|s| s.starts_with("M3") || s.starts_with("M4")))
                .count(),
            1,
            "{logs:?}"
        );
    }
}

#[test]
fn text_once() {
    exercise(Text)
}
#[test]
fn native_search_off_for_confirmation() {
    exercise(Native)
}
#[test]
fn image_confirm_before_write() {
    exercise(ImageBefore)
}
#[test]
fn image_confirm_after_write() {
    exercise(ImageAfter)
}
#[test]
fn drawing_draft_promoted_once() {
    exercise(Draw)
}
#[test]
fn calibration_once() {
    exercise(Calibration)
}
#[test]
fn frame_finishes_after_send_question() {
    exercise(Frame)
}
#[test]
fn unlock_then_home() {
    exercise(Unlock)
}
