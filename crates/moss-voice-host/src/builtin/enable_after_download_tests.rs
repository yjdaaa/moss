//! 「下载并启用」（n254）：不真的下载模型——镜像指到本机一个只收不回的端口，再模拟装好。

use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily, SlotExtras};
use moss_voice::settings::VisionSource;
use serde_json::{Value, json};

use super::registry_bridge::test_bind_quick_slot;
use super::{BuiltinVoice, init, local_models};

struct Fixture {
    voice: Arc<BuiltinVoice>,
    _server: TcpListener,
    _temp: tempfile::TempDir,
}

/// 下载会一直停在“下载中”，直到测试取消或模拟装好。
fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let host =
        Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap());
    let voice = init(Some(host)).0.unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    set_mirror(&voice, server.local_addr().unwrap().port());
    Fixture {
        voice,
        _server: server,
        _temp: temp,
    }
}

fn set_mirror(voice: &BuiltinVoice, port: u16) {
    moss_voice::settings::update_voice(&voice.settings_file(), |settings| {
        settings.builtin_local.mirror = Some(format!("http://127.0.0.1:{port}"));
        settings.builtin_local.tts = false;
        settings.builtin_local.tts_model = "matcha_zh_en".into();
        Ok(())
    })
    .unwrap();
}

fn generation(voice: &BuiltinVoice, id: &str) -> u64 {
    voice.models.download_state(id).expect("应有下载任务").0
}

/// 按清单造出“已装好”的文件，再走下载线程装好后调用的同一个入口。
fn install(voice: &BuiltinVoice, id: &str) {
    let spec = local_models::spec(id).unwrap();
    let dir = local_models::install_path(voice.models.write_root_for(id), spec);
    std::fs::create_dir_all(&dir).unwrap();
    for item in spec.required {
        let path = dir.join(item);
        if item.contains('.') {
            std::fs::write(path, b"stub").unwrap();
        } else {
            std::fs::create_dir_all(path).unwrap();
        }
    }
    if matches!(spec.archive, local_models::Archive::Directory { .. }) {
        for (path, size) in std::iter::once((spec.path, spec.size))
            .chain(spec.extras.iter().map(|extra| (extra.path, extra.size)))
        {
            let file = std::fs::File::create(dir.join(path)).unwrap();
            file.set_len(size).unwrap();
        }
    }
    assert!(voice.models.path_if_installed(id).is_some(), "{id}");
}

fn finish(voice: &BuiltinVoice, id: &str) {
    let task = generation(voice, id);
    install(voice, id);
    voice.finish_enable_after_download(id, task);
}

fn intent(voice: &BuiltinVoice, kind: &str) -> Value {
    voice.status()["local"]["enable_after_download"][kind].clone()
}

#[test]
fn vision_model_is_selected_once_installed_without_any_page_open() {
    let f = fixture();
    let status = f
        .voice
        .model_download_and_enable("qwen3_vl_2b", None)
        .unwrap();
    let waiting = &status["local"]["enable_after_download"]["vision"];
    assert_eq!(waiting["state"], "waiting");
    assert_eq!(waiting["model_id"], "qwen3_vl_2b");
    let before = f.voice.settings().builtin_vision;
    assert_ne!(
        before.resolved_source(),
        VisionSource::Dedicated,
        "下载期间不提前切"
    );

    finish(&f.voice, "qwen3_vl_2b");
    let vision = f.voice.settings().builtin_vision;
    assert_eq!(vision.source, Some(VisionSource::Dedicated));
    assert_eq!(vision.local_model, "qwen3_vl_2b");
    assert_eq!(vision.keep_in_history, before.keep_in_history);
    assert_eq!(intent(&f.voice, "vision"), Value::Null);
}

#[test]
fn voice_is_selected_with_its_speaker_and_bad_requests_are_refused() {
    let f = fixture();
    for (id, speaker) in [
        ("kokoro", Some(54)),
        ("kokoro", Some(-1)),
        ("sense_voice", None),
        (local_models::QWEN3_TTS_1_7B_CLONE_ID, None),
    ] {
        let err = f.voice.model_download_and_enable(id, speaker).unwrap_err();
        assert_eq!(err.status, 400, "{id}");
        assert!(
            f.voice.models.download_state(id).is_none(),
            "拒绝时不能开始下载"
        );
    }
    f.voice
        .model_download_and_enable("kokoro", Some(3))
        .unwrap();
    finish(&f.voice, "kokoro");
    let local = f.voice.settings().builtin_local;
    assert!(local.tts);
    assert_eq!((local.tts_model.as_str(), local.tts_speaker), ("kokoro", 3));
}

#[test]
fn plain_download_never_enables() {
    let f = fixture();
    f.voice.model_download("kokoro").unwrap();
    finish(&f.voice, "kokoro");
    assert!(!f.voice.settings().builtin_local.tts);

    // 已经在下载的，后点「下载并启用」接上那次下载，不另起一个
    f.voice.model_download("qwen3_vl_2b").unwrap();
    let task = generation(&f.voice, "qwen3_vl_2b");
    f.voice
        .model_download_and_enable("qwen3_vl_2b", None)
        .unwrap();
    assert_eq!(generation(&f.voice, "qwen3_vl_2b"), task);
    finish(&f.voice, "qwen3_vl_2b");
    assert_eq!(f.voice.settings().builtin_vision.local_model, "qwen3_vl_2b");
}

#[test]
fn cancel_or_failure_keeps_the_old_choice_and_says_why() {
    let f = fixture();
    f.voice
        .model_download_and_enable("kokoro", Some(3))
        .unwrap();
    let task = generation(&f.voice, "kokoro");
    f.voice.model_cancel("kokoro");
    let stopped = intent(&f.voice, "tts");
    assert_eq!(stopped["state"], "stopped");
    assert_eq!(stopped["message"], "下载已取消");
    // 取消和装好撞在一起：文件已就位也不切
    install(&f.voice, "kokoro");
    f.voice.finish_enable_after_download("kokoro", task);
    assert!(!f.voice.settings().builtin_local.tts);

    // 下载失败：没有人监听的端口
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    set_mirror(&f.voice, port);
    f.voice
        .model_download_and_enable("kokoro_v11", None)
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let failed = loop {
        let now = intent(&f.voice, "tts");
        if now["state"] == "stopped" {
            break now;
        }
        assert!(Instant::now() < deadline, "下载失败后意图没有清掉：{now}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(
        failed["message"].as_str().unwrap().starts_with("下载失败"),
        "{failed}"
    );
    assert!(!f.voice.settings().builtin_local.tts);
}

#[test]
fn a_later_choice_wins_even_when_changed_back() {
    let f = fixture();
    // 音色：改成别的模型再改回来，也算用户重新选过
    f.voice
        .model_download_and_enable("kokoro", Some(3))
        .unwrap();
    for model in ["kokoro_v11", "matcha_zh_en"] {
        f.voice.local_save(&json!({"tts_model": model})).unwrap();
    }
    finish(&f.voice, "kokoro");
    let local = f.voice.settings().builtin_local;
    assert!(!local.tts);
    assert_eq!(local.tts_model, "matcha_zh_en");

    // 看图：改了云端绑定
    f.voice
        .model_download_and_enable("qwen3_vl_2b", None)
        .unwrap();
    test_bind_quick_slot(
        &f.voice.host,
        ModelSlotKind::VoiceVision,
        ProviderProtocolFamily::OpenAiCompat,
        "https://relay.example.com/v1",
        Some("sk-test-fixture"),
        "vl-a",
        SlotExtras::default(),
    );
    finish(&f.voice, "qwen3_vl_2b");
    assert_eq!(f.voice.settings().builtin_vision.local_model, "");

    // 又点了另一个「下载并启用」：只有后点的那个生效
    f.voice
        .model_download_and_enable("qwen3_vl_4b", None)
        .unwrap();
    f.voice
        .model_download_and_enable("qwen3_5_2b", None)
        .unwrap();
    finish(&f.voice, "qwen3_vl_4b");
    assert_eq!(f.voice.settings().builtin_vision.local_model, "");
    finish(&f.voice, "qwen3_5_2b");
    assert_eq!(f.voice.settings().builtin_vision.local_model, "qwen3_5_2b");
}

#[test]
fn unrelated_saves_keep_waiting_and_colab_takeover_is_respected() {
    let f = fixture();
    f.voice
        .model_download_and_enable("kokoro", Some(3))
        .unwrap();
    f.voice.local_save(&json!({"tts_speed": 1.2})).unwrap();
    assert_eq!(intent(&f.voice, "tts")["state"], "waiting");

    moss_voice::settings::update_voice(&f.voice.settings_file(), |settings| {
        settings.builtin_colab.enabled = true;
        settings.builtin_colab.url = "https://demo.trycloudflare.com".into();
        Ok(())
    })
    .unwrap();
    f.voice
        .host
        .db
        .lock()
        .unwrap()
        .set_secret(moss_voice::colab::COLAB_SECRET_NAME, "fake", 1.0)
        .unwrap();
    let locked = f
        .voice
        .model_download_and_enable("qwen3_vl_2b", None)
        .unwrap_err();
    assert_eq!(locked.status, 409);
    assert!(f.voice.models.download_state("qwen3_vl_2b").is_none());

    finish(&f.voice, "kokoro");
    assert!(!f.voice.settings().builtin_local.tts);
    let stopped = intent(&f.voice, "tts");
    assert_eq!(stopped["state"], "stopped");
    assert!(stopped["message"].as_str().unwrap().contains("Colab"));
}
