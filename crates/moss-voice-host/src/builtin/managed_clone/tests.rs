use super::*;

mod bg_load;
mod enable;
mod slots;
mod tested_reuse;

fn spawn_dummy_child() -> std::process::Child {
    #[cfg(windows)]
    {
        std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        std::process::Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap()
    }
}

fn spawn_mock_wav_server(expected_requests: usize) -> (u16, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let wav = moss_voice_providers::wav::encode_wav(&[1200, -1200, 2400, -2400], 24_000);
    let handle = std::thread::spawn(move || {
        for _ in 0..expected_requests {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buf = Vec::with_capacity(1024);
            let mut chunk = [0u8; 512];
            let mut content_len = 0usize;
            let mut header_end = None;
            while let Ok(n) = stream.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if header_end.is_none()
                    && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let end = pos + 4;
                    header_end = Some(end);
                    let head = String::from_utf8_lossy(&buf[..end]);
                    content_len = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                }
                if let Some(end) = header_end
                    && buf.len() >= end + content_len
                {
                    break;
                }
            }
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                wav.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&wav);
            let _ = stream.flush();
        }
    });
    (port, handle)
}

fn init_chat_ready_builtin(temp: &Path) -> Arc<BuiltinVoice> {
    let free_port = || {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    let host = Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp)).unwrap());
    {
        let db = host.db.lock().unwrap();
        db.set_secret("voice.llm.main", "sk-test-llm", 1.0).unwrap();
        db.set_secret("voice.asr.main", "sk-test-asr", 1.0).unwrap();
    }
    let cloud = |url: &str, model: &str| moss_voice::settings::BuiltinProvider {
        kind: ProviderKind::Openai,
        url: url.into(),
        model: model.into(),
        voice: "alloy".into(),
        prompt_text: String::new(),
        speed: 1.0,
    };
    let mut initial = VoiceSettings {
        builtin_ws_port: free_port(),
        builtin_http_port: free_port(),
        ..Default::default()
    };
    initial.builtin_models.llm = Some(cloud("https://llm.example.test/v1", "gpt-test"));
    initial.builtin_models.asr = Some(cloud(
        "https://asr.example.test/v1/audio/transcriptions",
        "whisper-1",
    ));
    moss_voice::settings::save(&temp.join("settings.json"), &initial).unwrap();
    init(Some(host)).0.unwrap()
}
