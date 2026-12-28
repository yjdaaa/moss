//! 「下载并启用」（n254）：不真的下载模型——镜像指到本机一个只收不回的端口，再模拟装好。

use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily, SlotExtras};
use moss_voice::settings::VisionSource;
use serde_json::{Value, json};

use super::registry_bridge::{test_bind_quick_slot, test_unbind_registry_slot};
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
    // 没写入的提示不随服务启动清掉
    moss_voice::settings::update_voice(&f.voice.settings_file(), |settings| {
        settings.builtin_ws_port = 0;
        settings.builtin_http_port = 0;
        settings.builtin_colab.enabled = false;
        Ok(())
    })
    .unwrap();
    f.voice.start().unwrap();
    assert_eq!(intent(&f.voice, "tts")["state"], "stopped");
    f.voice.stop();
}

#[cfg(unix)]
const QWEN: &str = "qwen3_tts_0_6b";

/// 三个槽位都绑好云端、服务已在对话模式运行；本地合成设置由 `tts` 决定，端口随机。
fn start_service(voice: &BuiltinVoice, tts_model: &str, tts: bool) {
    for (slot, model) in [
        (ModelSlotKind::VoiceLlm, "fake-chat"),
        (ModelSlotKind::VoiceAsr, "fake-asr"),
        (ModelSlotKind::VoiceTts, "fake-tts"),
    ] {
        test_bind_quick_slot(
            &voice.host,
            slot,
            ProviderProtocolFamily::OpenAiCompat,
            "https://relay.example.com/v1",
            Some("sk-test-fixture"),
            model,
            SlotExtras {
                voice: (slot == ModelSlotKind::VoiceTts).then(|| "alloy".into()),
                ..Default::default()
            },
        );
    }
    moss_voice::settings::update_voice(&voice.settings_file(), |settings| {
        settings.builtin_ws_port = 0;
        settings.builtin_http_port = 0;
        settings.builtin_local.tts = tts;
        settings.builtin_local.tts_model = tts_model.into();
        settings.builtin_local.tts_speaker = 0;
        Ok(())
    })
    .unwrap();
    voice.start().unwrap();
}

/// 运行中的服务此刻真正在用的合成。
fn running_tts(voice: &BuiltinVoice) -> String {
    let server = voice.server.lock().unwrap();
    let tts = server.as_ref().expect("服务在运行").snapshot_tts();
    tts.and_then(|tts| tts.label.clone()).expect("合成标签")
}

fn ws_port(voice: &BuiltinVoice) -> u16 {
    voice.server.lock().unwrap().as_ref().unwrap().ws_port()
}

#[cfg(unix)]
fn write_program(path: &std::path::Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, script).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// 假的 Qwen3-TTS 推理程序：只完成启动握手、不合成声音；标准输出要一直开着，关了就算退出。
#[cfg(unix)]
fn install_speech_runtime(voice: &BuiltinVoice) {
    write_program(
        &voice.models.write_root_for(QWEN).join("speech/speech"),
        "#!/bin/sh\n[ \"$1\" = worker ] || exit 0\necho '{\"type\":\"ready\",\"protocol\":4}'\nwhile read -r _; do :; done\n",
    );
}

/// 备用合成：声音克隆模型只在真要出声时才启动，这里不会运行它。
#[cfg(unix)]
fn install_fallback_voice(voice: &BuiltinVoice) {
    let id = local_models::QWEN3_TTS_1_7B_CLONE_ID;
    install(voice, id);
    let dir = voice.models.write_root_for(id).join("audiocpp");
    write_program(&dir.join("audiocpp_server"), "#!/bin/sh\nexit 1\n");
    std::fs::create_dir_all(dir.join("model_specs")).unwrap();
    std::fs::write(dir.join("model_specs/qwen3_tts.json"), b"{}").unwrap();
}

#[cfg(unix)]
fn announced_enabled(voice: &BuiltinVoice) -> bool {
    let server = voice.server.lock().unwrap();
    let events = server.as_ref().expect("服务在运行").status().events;
    events.iter().any(|event| event.text.contains("已自动启用"))
}

#[cfg(unix)]
#[test]
fn enabling_the_already_selected_voice_really_switches_the_running_service() {
    let f = fixture();
    start_service(&f.voice, QWEN, true);
    let cloud = running_tts(&f.voice);
    assert!(cloud.contains("fake-tts"), "模型没装好时用云端：{cloud}");
    let port = ws_port(&f.voice);

    f.voice.model_download_and_enable(QWEN, Some(0)).unwrap();
    install_speech_runtime(&f.voice);
    finish(&f.voice, QWEN);
    assert_eq!(
        running_tts(&f.voice),
        format!("TTS:{QWEN}"),
        "{}",
        intent(&f.voice, "tts")
    );
    assert_eq!(ws_port(&f.voice), port, "热替换，不重启服务");
    assert!(announced_enabled(&f.voice));
    assert_eq!(intent(&f.voice, "tts"), Value::Null);
    f.voice.stop();
}

#[cfg(unix)]
#[test]
fn enabling_the_already_selected_voice_reports_when_it_did_not_switch() {
    let f = fixture();
    start_service(&f.voice, QWEN, true);
    let cloud = running_tts(&f.voice);
    f.voice.model_download_and_enable(QWEN, Some(0)).unwrap();
    // 推理组件不在，新声音起不来
    finish(&f.voice, QWEN);
    assert_eq!(running_tts(&f.voice), cloud, "没切成时保留原来的声音");
    assert!(!announced_enabled(&f.voice), "没切成不能报已启用");
    let stopped = intent(&f.voice, "tts");
    assert_eq!(stopped["state"], "stopped");
    assert!(
        stopped["message"].as_str().unwrap().contains("没切换成功"),
        "{stopped}"
    );
    f.voice.stop();
}

#[cfg(unix)]
#[test]
fn repaired_runtime_replaces_the_fallback_voice_only_when_enabled() {
    let f = fixture();
    install(&f.voice, QWEN);
    install_fallback_voice(&f.voice);
    start_service(&f.voice, QWEN, true);
    assert_eq!(running_tts(&f.voice), "TTS:fallback", "缺推理组件时用备用");

    // 选用的声音起不来时，保存无关设置不能跟着报错
    f.voice
        .local_save(&json!({"jev_model": "typesafe/jev-1.5-mini"}))
        .unwrap();
    assert_eq!(running_tts(&f.voice), "TTS:fallback");

    install_speech_runtime(&f.voice);
    f.voice.model_download_and_enable(QWEN, Some(0)).unwrap();
    assert_eq!(running_tts(&f.voice), format!("TTS:{QWEN}"));
    assert_eq!(intent(&f.voice, "tts"), Value::Null);
    f.voice.stop();
}

#[cfg(unix)]
#[test]
fn a_restart_that_lands_on_the_fallback_voice_is_not_reported_as_enabled() {
    let f = fixture();
    install_fallback_voice(&f.voice);
    start_service(&f.voice, QWEN, false);
    f.voice.model_download_and_enable(QWEN, Some(0)).unwrap();
    // 有还没生效的打断设置，这次只能重启
    moss_voice::settings::update_voice(&f.voice.settings_file(), |settings| {
        settings.builtin_local.barge_in_ms += 100;
        Ok(())
    })
    .unwrap();
    finish(&f.voice, QWEN);
    assert_eq!(running_tts(&f.voice), "TTS:fallback");
    assert!(!announced_enabled(&f.voice));
    assert_eq!(intent(&f.voice, "tts")["state"], "stopped");
    f.voice.stop();
}

#[cfg(unix)]
#[test]
fn switch_failure_notice_clears_once_the_service_uses_the_voice() {
    let f = fixture();
    start_service(&f.voice, QWEN, false);
    f.voice.model_download_and_enable(QWEN, Some(0)).unwrap();
    finish(&f.voice, QWEN);
    assert_eq!(intent(&f.voice, "tts")["state"], "stopped");
    assert_eq!(
        intent(&f.voice, "tts")["state"],
        "stopped",
        "还没恢复时一直留着"
    );

    install_speech_runtime(&f.voice);
    f.voice.restart_if_running().unwrap();
    assert_eq!(running_tts(&f.voice), format!("TTS:{QWEN}"));
    assert_eq!(intent(&f.voice, "tts"), Value::Null);
    f.voice.stop();
}

// ── 选中的本地模型在运行中装好、服务仍用着云端时，云端供应商的改动要立即生效 ──

const LOCAL_ASR: &str = "sense_voice";
const LOCAL_TTS: &str = "kokoro";

fn running_asr(voice: &BuiltinVoice) -> String {
    let server = voice.server.lock().unwrap();
    let pipeline = server.as_ref().expect("服务在运行").snapshot_pipeline();
    pipeline
        .and_then(|pipeline| pipeline.asr_label.clone())
        .expect("识别标签")
}

/// 识别与合成都选了本地模型但没装，服务用着云端；随后两个模型都装好。
fn cloud_service_with_local_models_installed_later() -> Fixture {
    let f = fixture();
    moss_voice::settings::update_voice(&f.voice.settings_file(), |settings| {
        settings.builtin_local.asr = true;
        settings.builtin_local.asr_model = LOCAL_ASR.into();
        Ok(())
    })
    .unwrap();
    start_service(&f.voice, LOCAL_TTS, true);
    assert_eq!(running_tts(&f.voice), "TTS:fake-tts");
    assert!(running_asr(&f.voice).contains("fake-asr"));
    install(&f.voice, LOCAL_ASR);
    install(&f.voice, LOCAL_TTS);
    f
}

fn rebind(voice: &BuiltinVoice, slot: ModelSlotKind, model: &str) -> (String, u64) {
    let (provider, _, revision) = test_bind_quick_slot(
        &voice.host,
        slot,
        ProviderProtocolFamily::OpenAiCompat,
        "https://relay-two.example.com/v1",
        Some("sk-test-fixture-two"),
        model,
        SlotExtras {
            voice: (slot == ModelSlotKind::VoiceTts).then(|| "alloy".into()),
            ..Default::default()
        },
    );
    (provider, revision)
}

fn disable_provider(voice: &BuiltinVoice, provider: &str, revision: u64) -> u64 {
    use laser_runtime::provider_registry::{
        KeyAction, UpdateProviderInput, now_ms, update_provider,
    };
    use moss_ai_protocol::registry::KeyRequirement;
    let db = voice.host.db.lock().unwrap();
    update_provider(
        &db,
        provider,
        UpdateProviderInput {
            name: "disabled".into(),
            protocol: ProviderProtocolFamily::OpenAiCompat,
            gateway_preset: None,
            enabled: false,
            base_url: "https://relay-two.example.com/v1".into(),
            key_requirement: KeyRequirement::Required,
            key_action: KeyAction::Keep {},
            vendor_id: None,
            region_id: None,
            expected_registry_revision: revision,
        },
        now_ms(),
    )
    .unwrap()
    .registry_revision
}

#[test]
fn cloud_tts_in_use_follows_registry_after_the_local_voice_is_installed() {
    let f = cloud_service_with_local_models_installed_later();
    let port = ws_port(&f.voice);
    let (provider, revision) = rebind(&f.voice, ModelSlotKind::VoiceTts, "new-tts");
    let outcome = f.voice.sync_provider_registry(revision);
    assert_eq!(running_tts(&f.voice), "TTS:new-tts", "{outcome:?}");

    let revision = disable_provider(&f.voice, &provider, revision);
    let outcome = f.voice.sync_provider_registry(revision);
    assert_eq!(running_tts(&f.voice), "TTS:已停用", "{outcome:?}");
    assert_eq!(outcome.revoked_slots, ["voice_tts"]);

    let (_, revision) = rebind(&f.voice, ModelSlotKind::VoiceTts, "back-tts");
    f.voice.sync_provider_registry(revision);
    assert_eq!(running_tts(&f.voice), "TTS:back-tts");
    let revision = test_unbind_registry_slot(&f.voice.host, ModelSlotKind::VoiceTts);
    let outcome = f.voice.sync_provider_registry(revision);
    assert_eq!(running_tts(&f.voice), "TTS:未配置", "{outcome:?}");
    assert_eq!(outcome.revoked_slots, ["voice_tts"]);
    assert_eq!(ws_port(&f.voice), port, "不重启服务");
    f.voice.stop();
}

#[test]
fn cloud_asr_in_use_follows_registry_after_the_local_model_is_installed() {
    let f = cloud_service_with_local_models_installed_later();
    let port = ws_port(&f.voice);
    let (provider, revision) = rebind(&f.voice, ModelSlotKind::VoiceAsr, "new-asr");
    let outcome = f.voice.sync_provider_registry(revision);
    assert!(running_asr(&f.voice).contains("new-asr"), "{outcome:?}");

    let revision = disable_provider(&f.voice, &provider, revision);
    let outcome = f.voice.sync_provider_registry(revision);
    assert_eq!(running_asr(&f.voice), "ASR:已停用", "{outcome:?}");
    assert_eq!(outcome.revoked_slots, ["voice_asr"]);

    let (_, revision) = rebind(&f.voice, ModelSlotKind::VoiceAsr, "back-asr");
    f.voice.sync_provider_registry(revision);
    assert!(running_asr(&f.voice).contains("back-asr"));
    let revision = test_unbind_registry_slot(&f.voice.host, ModelSlotKind::VoiceAsr);
    let outcome = f.voice.sync_provider_registry(revision);
    assert_eq!(running_asr(&f.voice), "ASR:未配置", "{outcome:?}");
    assert_eq!(outcome.revoked_slots, ["voice_asr"]);
    assert_eq!(ws_port(&f.voice), port, "不重启服务");
    f.voice.stop();
}

#[test]
fn unrelated_save_neither_restarts_nor_switches_to_models_installed_later() {
    let f = cloud_service_with_local_models_installed_later();
    let port = ws_port(&f.voice);
    let saved = f
        .voice
        .local_save(&json!({"jev_model": "typesafe/jev-1.5-mini"}))
        .unwrap();
    assert_eq!(saved["restarted"], false);
    assert_eq!(ws_port(&f.voice), port);
    assert_eq!(running_tts(&f.voice), "TTS:fake-tts");
    assert!(running_asr(&f.voice).contains("fake-asr"));
    f.voice.stop();
}

#[cfg(unix)]
#[test]
fn local_tts_in_use_ignores_registry_changes() {
    let f = fixture();
    install(&f.voice, QWEN);
    install_speech_runtime(&f.voice);
    start_service(&f.voice, QWEN, true);
    let local = format!("TTS:{QWEN}");
    assert_eq!(running_tts(&f.voice), local);
    let (provider, revision) = rebind(&f.voice, ModelSlotKind::VoiceTts, "new-tts");
    f.voice.sync_provider_registry(revision);
    assert_eq!(running_tts(&f.voice), local);
    let revision = disable_provider(&f.voice, &provider, revision);
    let outcome = f.voice.sync_provider_registry(revision);
    assert_eq!(running_tts(&f.voice), local);
    assert!(outcome.revoked_slots.is_empty(), "{outcome:?}");
    f.voice.stop();
}

/// 真正加载本地识别需要独立的辅助程序，这里只把基线标成“启动时加载了本地识别”。
#[test]
fn local_asr_in_use_ignores_registry_changes() {
    let f = cloud_service_with_local_models_installed_later();
    let before = running_asr(&f.voice);
    f.voice
        .applied_runtime
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .local_asr = Some(LOCAL_ASR);
    let (provider, revision) = rebind(&f.voice, ModelSlotKind::VoiceAsr, "new-asr");
    f.voice.sync_provider_registry(revision);
    assert_eq!(running_asr(&f.voice), before);
    let revision = disable_provider(&f.voice, &provider, revision);
    let outcome = f.voice.sync_provider_registry(revision);
    assert_eq!(running_asr(&f.voice), before);
    assert!(outcome.revoked_slots.is_empty(), "{outcome:?}");
    f.voice.stop();
}

#[test]
fn deleted_local_models_still_fall_back_to_the_cloud_on_registry_change() {
    let f = fixture();
    start_service(&f.voice, LOCAL_TTS, true);
    {
        let mut slot = f.voice.applied_runtime.lock().unwrap();
        let baseline = slot.as_mut().unwrap();
        baseline.local_asr = Some(LOCAL_ASR);
        baseline.tts = super::EffectiveTtsBackend::Helper(LOCAL_TTS);
    }
    rebind(&f.voice, ModelSlotKind::VoiceAsr, "new-asr");
    let (_, revision) = rebind(&f.voice, ModelSlotKind::VoiceTts, "new-tts");
    f.voice.sync_provider_registry(revision);
    assert!(running_asr(&f.voice).contains("new-asr"));
    assert_eq!(running_tts(&f.voice), "TTS:new-tts");
    f.voice.stop();
}

/// 用户自己换了选择时照常生效：改回云端不用重启，选别的本地识别仍要重启。
#[test]
fn reselecting_asr_compares_with_what_is_really_running() {
    use super::{ServerMode, SettingsApplyKind};
    let f = cloud_service_with_local_models_installed_later();
    let baseline = f.voice.applied_runtime.lock().unwrap().clone().unwrap();
    let classify = |baseline: &super::AppliedRuntimeBaseline, asr: bool| {
        let mut next = baseline.settings.clone();
        next.builtin_local.asr = asr;
        f.voice
            .classify_settings_change(baseline, &next, ServerMode::Chat, false, false)
    };
    assert_eq!(classify(&baseline, false), SettingsApplyKind::None);
    let mut off = baseline.clone();
    off.settings.builtin_local.asr = false;
    assert_eq!(classify(&off, true), SettingsApplyKind::FullRestart);
    let mut local = baseline;
    local.local_asr = Some(LOCAL_ASR);
    assert_eq!(classify(&local, false), SettingsApplyKind::FullRestart);
    f.voice.stop();
}
