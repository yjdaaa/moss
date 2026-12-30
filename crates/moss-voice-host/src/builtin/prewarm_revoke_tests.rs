//! 启动后台预合成与供应商停用的配合：停用后旧凭据最多只剩已经发出的那一条请求。
use super::phase4_registry_tests::{
    api_json, bind_slot, create_provider, spawn_recording_openai_stub,
};
use super::*;
use serde_json::json;
use std::io::{Read as _, Write as _};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// 等启动时的后台预合成把固定话术逐句请求完（每句一次请求，`tts_hits` 为合成桩的请求计数）。
/// 之后桩计数只会因被测动作而变；没等完就取基线，会把预合成的在途请求算到被测动作头上。
pub(super) fn wait_startup_prewarm_finished(builtin: &BuiltinVoice, tts_hits: &AtomicUsize) {
    let phrases = fixed_phrase_count(builtin);
    let deadline = Instant::now() + Duration::from_secs(30);
    while tts_hits.load(Ordering::SeqCst) < phrases {
        assert!(Instant::now() < deadline, "启动预合成没有收尾");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn fixed_phrase_count(builtin: &BuiltinVoice) -> usize {
    let server = builtin.server.lock().unwrap();
    let conversation = server.as_ref().unwrap().conversation().unwrap();
    conversation.fixed_phrases().len()
}

/// 预合成正卡在第一句（请求已发出、还没回）时停用合成供应商：放行这一句后，
/// 剩下的几十句绝不能再带着旧凭据发出去。
#[test]
fn disabling_the_tts_provider_mid_prewarm_sends_nothing_more_with_the_old_key() {
    let (core_port, _, _, stop_core, core) = spawn_recording_openai_stub();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let tts_port = listener.local_addr().unwrap().port();
    let tts_hits = Arc::new(AtomicUsize::new(0));
    let hits = tts_hits.clone();
    let (first_sent, in_flight) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            // 正文是一个 JSON 对象，读到结尾的 `}` 即整条请求收完
            while !raw.ends_with(b"}") {
                let n = stream.read(&mut buf).unwrap();
                raw.extend_from_slice(&buf[..n]);
            }
            if hits.fetch_add(1, Ordering::SeqCst) == 0 {
                first_sent.send(()).unwrap();
                released.recv().unwrap();
            }
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
        }
    });

    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let builtin = init(Some(host.clone())).0.unwrap();
    moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
        s.builtin_ws_port = 0;
        s.builtin_http_port = 0;
        s.builtin_mqtt_enabled = false;
        Ok(())
    })
    .unwrap();
    let core_url = format!("http://127.0.0.1:{core_port}/v1");
    let tts_url = format!("http://127.0.0.1:{tts_port}/v1");
    let (core_id, core_scope, rev) = create_provider(
        &host,
        "Core",
        "local_gateway",
        &core_url,
        Some("sk-core"),
        0,
    );
    let (tts_id, tts_scope, mut rev) =
        create_provider(&host, "Tts", "local_gateway", &tts_url, Some("sk-old"), rev);
    for (slot, id, scope) in [
        ("voice_llm", &core_id, &core_scope),
        ("voice_asr", &core_id, &core_scope),
        ("voice_tts", &tts_id, &tts_scope),
    ] {
        rev = bind_slot(
            &host,
            slot,
            json!({ "mode": "registry_ref", "provider_id": id, "model_id": "m", "expected_binding_scope": scope, "extras": {} }),
            rev,
        );
    }
    builtin.start().unwrap();
    assert!(
        fixed_phrase_count(&builtin) > 1,
        "只有一句就测不出后面的句子停没停"
    );
    in_flight
        .recv_timeout(Duration::from_secs(30))
        .expect("预合成发出第一句");

    let (status, reply) = api_json(
        &host,
        "PUT",
        &format!("/api/ai/providers/{tts_id}"),
        Some(json!({
            "name": "Tts",
            "protocol": "local_gateway",
            "gateway_preset": "custom_loopback",
            "enabled": false,
            "base_url": tts_url,
            "key_requirement": "required",
            "key_action": { "action": "keep" },
            "expected_registry_revision": rev,
        })),
    );
    assert_eq!(status, 200, "{reply}");
    assert_eq!(
        reply["result"]["voice_sync"]["revoked_slots"],
        json!(["voice_tts"]),
        "{reply}"
    );

    release.send(()).unwrap();
    // 漏掉吊销时下一句几毫秒内就会发出；停服会收掉后台任务，之后计数不再变化
    std::thread::sleep(Duration::from_millis(300));
    let _ = builtin.stop();
    assert_eq!(
        tts_hits.load(Ordering::SeqCst),
        1,
        "停用后只允许停用前已发出的那一句"
    );
    stop_core.store(true, Ordering::Relaxed);
    core.join().unwrap();
}
