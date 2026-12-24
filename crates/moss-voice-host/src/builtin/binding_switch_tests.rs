//! 来源切换与槽位绑定必须在同一临界区内核对。
//! 修前：`voice_local_save` / `voice_vision_save` 忽略 `expected_slot_bindings`，
//! 绑定已被改掉仍返回 Ok，并把本地来源关掉。

use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use laser_runtime::provider_registry::{
    KeyAction, UpdateProviderInput, registry_write_lock, update_provider,
};
use moss_ai_protocol::registry::{
    CredentialBindingScope, KeyRequirement, LocalGatewayPreset, ModelSlotKind,
    ProviderProtocolFamily, SlotExtras,
};
use serde_json::{Value, json};

use super::registry_bridge::{test_bind_quick_slot, test_bind_registry_slot};
use super::{BuiltinVoice, init};

const FIXTURE_KEY: &str = "sk-test-fixture";

fn host_voice() -> Arc<BuiltinVoice> {
    let temp = tempfile::tempdir().unwrap();
    // 泄漏临时目录：进程结束由系统回收。测试要在 drop voice 之后仍能读设置文件。
    let path = temp.keep();
    let host = Arc::new(laser_host::HostApplication::init_with_runtime_dir(Some(&path)).unwrap());
    init(Some(host)).0.unwrap()
}

fn settings_bytes(voice: &BuiltinVoice) -> Vec<u8> {
    std::fs::read(voice.settings_file()).unwrap_or_default()
}

fn binding_json(provider_id: &str, model_id: &str, scope: &CredentialBindingScope) -> Value {
    json!({
        "provider_id": provider_id,
        "model_id": model_id,
        "expected_binding_scope": scope,
    })
}

fn bind_deepgram(voice: &BuiltinVoice, model_id: &str) -> (String, CredentialBindingScope) {
    let (id, scope, _) = test_bind_quick_slot(
        &voice.host,
        ModelSlotKind::VoiceAsr,
        ProviderProtocolFamily::Deepgram,
        ProviderProtocolFamily::Deepgram.default_base_url(),
        Some(FIXTURE_KEY),
        model_id,
        SlotExtras::default(),
    );
    (id, scope)
}

fn reject_409(result: Result<Value, moss_voice::CenterError>) -> moss_voice::CenterError {
    match result {
        Err(err) => err,
        Ok(value) => panic!("绑定已变仍保存成功并关掉了本地：{value}"),
    }
}

#[test]
fn local_save_rejects_changed_binding_without_writing() {
    let voice = host_voice();
    let (provider_id, scope) = bind_deepgram(&voice, "nova-3");
    voice
        .local_save(&json!({"asr": true}))
        .expect("不带核对字段时仍可打开本地识别");
    assert!(voice.settings().builtin_local.asr);
    assert!(!voice.running());
    let before = settings_bytes(&voice);

    let (other_id, other_scope, _) = test_bind_quick_slot(
        &voice.host,
        ModelSlotKind::VoiceTts,
        ProviderProtocolFamily::Deepgram,
        ProviderProtocolFamily::Deepgram.default_base_url(),
        Some(FIXTURE_KEY),
        "aura-2-thalia-en",
        SlotExtras::default(),
    );
    // 供应商换成另一家，模型名仍是用户点的 nova-3。
    test_bind_registry_slot(
        &voice.host,
        ModelSlotKind::VoiceAsr,
        &other_id,
        "nova-3",
        other_scope,
        SlotExtras::default(),
    );
    let err = reject_409(voice.local_save(&json!({
        "asr": false,
        "expected_slot_bindings": {
            "voice_asr": binding_json(&provider_id, "nova-3", &scope),
        },
    })));
    assert_eq!(err.code, "voice_binding_changed");
    assert_eq!(err.status, 409);
    assert_eq!(
        settings_bytes(&voice),
        before,
        "冲突时设置文件一个字节都不能动"
    );
    assert!(voice.settings().builtin_local.asr, "本地识别必须继续开着");
    assert!(!voice.running(), "冲突时不能启动或重启服务");

    // 只换模型。
    test_bind_registry_slot(
        &voice.host,
        ModelSlotKind::VoiceAsr,
        &provider_id,
        "nova-2",
        scope.clone(),
        SlotExtras::default(),
    );
    let err = reject_409(voice.local_save(&json!({
        "asr": false,
        "expected_slot_bindings": {
            "voice_asr": binding_json(&provider_id, "nova-3", &scope),
        },
    })));
    assert_eq!(err.code, "voice_binding_changed");
    assert_eq!(settings_bytes(&voice), before);
    assert!(voice.settings().builtin_local.asr);

    // 只换服务地址范围：槽位里记下的范围还是旧的，供应商现在的范围已经变了。
    let (compat_id, compat_scope, rev) = test_bind_quick_slot(
        &voice.host,
        ModelSlotKind::VoiceAsr,
        ProviderProtocolFamily::OpenAiCompat,
        "https://asr-a.example.com/v1",
        Some(FIXTURE_KEY),
        "whisper-1",
        SlotExtras::default(),
    );
    let db = voice.host.db.lock().unwrap();
    update_provider(
        &db,
        &compat_id,
        UpdateProviderInput {
            name: "compat-asr".into(),
            protocol: ProviderProtocolFamily::OpenAiCompat,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://asr-c.example.com/v1".into(),
            key_requirement: KeyRequirement::Required,
            key_action: KeyAction::Set {
                value: FIXTURE_KEY.into(),
            },
            expected_registry_revision: rev,
        },
        20_000,
    )
    .expect("测试里改地址");
    drop(db);
    let err = reject_409(voice.local_save(&json!({
        "asr": false,
        "expected_slot_bindings": {
            "voice_asr": binding_json(&compat_id, "whisper-1", &compat_scope),
        },
    })));
    assert_eq!(err.code, "voice_binding_changed");
    assert_eq!(settings_bytes(&voice), before);
    assert!(voice.settings().builtin_local.asr);
    assert!(!voice.running());
}

#[test]
fn local_save_matching_binding_switches_and_omitted_field_keeps_old_behavior() {
    let voice = host_voice();
    let (provider_id, scope) = bind_deepgram(&voice, "nova-3");
    voice.local_save(&json!({"asr": true})).unwrap();
    let saved = voice
        .local_save(&json!({
            "asr": false,
            "expected_slot_bindings": {
                "voice_asr": binding_json(&provider_id, "nova-3", &scope),
            },
        }))
        .expect("绑定一致时应切换成功");
    assert_eq!(saved["restarted"], false);
    assert!(!voice.settings().builtin_local.asr);
    assert!(
        !voice.running(),
        "服务本来停着，核对成功也不在这把锁里把它拉起来"
    );

    // 不带核对字段：即使槽位已换成别的模型，仍按旧行为写入。
    voice.local_save(&json!({"asr": true})).unwrap();
    test_bind_registry_slot(
        &voice.host,
        ModelSlotKind::VoiceAsr,
        &provider_id,
        "nova-2",
        scope,
        SlotExtras::default(),
    );
    voice
        .local_save(&json!({"asr": false}))
        .expect("不带核对字段时保持旧行为");
    assert!(!voice.settings().builtin_local.asr);
}

#[test]
fn local_save_expected_field_rejects_bad_shape_before_side_effects() {
    let voice = host_voice();
    let (provider_id, scope) = bind_deepgram(&voice, "nova-3");
    voice.local_save(&json!({"asr": true})).unwrap();
    let before = settings_bytes(&voice);
    let good = binding_json(&provider_id, "nova-3", &scope);

    for patch in [
        json!({"expected_slot_bindings": {}}),
        json!({"expected_slot_bindings": {"nope": good}}),
        json!({"expected_slot_bindings": {"voice_vision": good.clone()}, "asr": false}),
        json!({
            "expected_slot_bindings": {"voice_asr": {"provider_id": "bad id", "model_id": "nova-3", "expected_binding_scope": scope}},
            "asr": false,
        }),
        json!({
            "expected_slot_bindings": {"voice_asr": good.clone()},
            "colab_cli": {"action": "logout"},
            "asr": false,
        }),
        json!({
            "expected_slot_bindings": {"voice_asr": good},
            "persona_style": "workshop",
        }),
    ] {
        let err = voice.local_save(&patch).expect_err("格式不对应是 400");
        assert_eq!(err.status, 400, "{patch} → {err:?}");
        assert_eq!(err.code, "voice_settings_invalid");
        assert_eq!(
            settings_bytes(&voice),
            before,
            "400 也不能先改设置：{patch}"
        );
        assert!(voice.settings().builtin_local.asr);
    }

    // 只核对大模型、不改开关：允许，且不改识别开关。
    let (llm_id, llm_scope, _) = test_bind_quick_slot(
        &voice.host,
        ModelSlotKind::VoiceLlm,
        ProviderProtocolFamily::OpenAiCompat,
        "https://llm.example.com/v1",
        Some(FIXTURE_KEY),
        "fake-chat",
        SlotExtras::default(),
    );
    let saved = voice
        .local_save(&json!({
            "expected_slot_bindings": {
                "voice_llm": binding_json(&llm_id, "fake-chat", &llm_scope),
            },
        }))
        .expect("只核对大模型也应成功");
    assert_eq!(saved["restarted"], false);
    assert!(voice.settings().builtin_local.asr);
}

#[test]
fn concurrent_rebind_cannot_turn_local_off_onto_another_binding() {
    let voice = host_voice();
    let (provider_id, scope) = bind_deepgram(&voice, "nova-3");
    voice.local_save(&json!({"asr": true})).unwrap();
    let (other_id, other_scope, _) = test_bind_quick_slot(
        &voice.host,
        ModelSlotKind::VoiceTts,
        ProviderProtocolFamily::Deepgram,
        ProviderProtocolFamily::Deepgram.default_base_url(),
        Some(FIXTURE_KEY),
        "aura-2-thalia-en",
        SlotExtras::default(),
    );

    for _ in 0..8 {
        test_bind_registry_slot(
            &voice.host,
            ModelSlotKind::VoiceAsr,
            &provider_id,
            "nova-3",
            scope.clone(),
            SlotExtras::default(),
        );
        voice.local_save(&json!({"asr": true})).unwrap();
        let before = settings_bytes(&voice);
        let payload = json!({
            "asr": false,
            "expected_slot_bindings": {
                "voice_asr": binding_json(&provider_id, "nova-3", &scope),
            },
        });
        let guard = registry_write_lock().lock().expect("账本锁");
        let (tx, rx) = mpsc::channel();
        let worker = Arc::clone(&voice);
        std::thread::spawn(move || {
            let _ = tx.send(worker.local_save(&payload));
        });
        test_bind_registry_slot(
            &voice.host,
            ModelSlotKind::VoiceAsr,
            &other_id,
            "nova-3",
            other_scope.clone(),
            SlotExtras::default(),
        );
        drop(guard);
        let result = rx
            .recv_timeout(Duration::from_secs(8))
            .expect("改绑定与切来源互相等待，疑似死锁");
        let err = reject_409(result);
        assert_eq!(err.code, "voice_binding_changed");
        assert_eq!(err.status, 409);
        assert_eq!(settings_bytes(&voice), before);
        assert!(voice.settings().builtin_local.asr);
        assert!(!voice.running());
    }
}

fn bind_vision(
    voice: &BuiltinVoice,
    port: u16,
    model_id: &str,
) -> (String, CredentialBindingScope) {
    let (id, scope, _) = test_bind_quick_slot(
        &voice.host,
        ModelSlotKind::VoiceVision,
        ProviderProtocolFamily::LocalGateway,
        &format!("http://127.0.0.1:{port}/v1"),
        Some(FIXTURE_KEY),
        model_id,
        SlotExtras::default(),
    );
    (id, scope)
}

fn vision_switch(binding: Value) -> Value {
    json!({
        "settings": {
            "enabled": true,
            "keep_in_history": false,
            "source": "dedicated",
            "use_dialog_llm": false,
            "local_model": "",
        },
        "expected_slot_binding": binding,
    })
}

#[test]
fn vision_save_rejects_changed_binding_without_writing() {
    let voice = host_voice();
    let (provider_id, scope) = bind_vision(&voice, 9, "vl-a");
    let (other_id, other_scope) = bind_vision(&voice, 10, "vl-b");
    // 第二次绑定把槽位指到了 B。先指回 A，确认一致时能写入。
    test_bind_registry_slot(
        &voice.host,
        ModelSlotKind::VoiceVision,
        &provider_id,
        "vl-a",
        scope.clone(),
        SlotExtras::default(),
    );
    voice
        .vision_save(&vision_switch(binding_json(&provider_id, "vl-a", &scope)))
        .expect("视觉绑定一致时应切换成功");
    assert!(voice.settings().builtin_vision.enabled);
    assert!(!voice.running());

    voice
        .vision_save(&json!({
            "settings": {
                "enabled": false,
                "keep_in_history": false,
                "source": "auto",
                "use_dialog_llm": false,
                "local_model": "",
            },
        }))
        .expect("不带核对字段时仍可保存");
    assert!(!voice.settings().builtin_vision.enabled);
    let before = settings_bytes(&voice);

    test_bind_registry_slot(
        &voice.host,
        ModelSlotKind::VoiceVision,
        &other_id,
        "vl-b",
        other_scope,
        SlotExtras::default(),
    );
    let err =
        reject_409(voice.vision_save(&vision_switch(binding_json(&provider_id, "vl-a", &scope))));
    assert_eq!(err.code, "voice_binding_changed");
    assert_eq!(err.status, 409);
    assert_eq!(settings_bytes(&voice), before);
    assert!(!voice.settings().builtin_vision.enabled);
    assert!(!voice.running());

    // 只换模型。
    test_bind_registry_slot(
        &voice.host,
        ModelSlotKind::VoiceVision,
        &provider_id,
        "vl-b",
        scope.clone(),
        SlotExtras::default(),
    );
    let err =
        reject_409(voice.vision_save(&vision_switch(binding_json(&provider_id, "vl-a", &scope))));
    assert_eq!(err.code, "voice_binding_changed");
    assert_eq!(settings_bytes(&voice), before);

    // 只换地址范围：校验会先看到范围失配。核对失败仍须是 409，不能被那个 400 截走。
    let rev = test_bind_registry_slot(
        &voice.host,
        ModelSlotKind::VoiceVision,
        &provider_id,
        "vl-a",
        scope.clone(),
        SlotExtras::default(),
    );
    let db = voice.host.db.lock().unwrap();
    update_provider(
        &db,
        &provider_id,
        UpdateProviderInput {
            name: "vision-scope".into(),
            protocol: ProviderProtocolFamily::LocalGateway,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "http://127.0.0.1:19/v1".into(),
            key_requirement: KeyRequirement::Required,
            key_action: KeyAction::Set {
                value: FIXTURE_KEY.into(),
            },
            expected_registry_revision: rev,
        },
        20_000,
    )
    .expect("测试里改视觉地址");
    drop(db);
    let err =
        reject_409(voice.vision_save(&vision_switch(binding_json(&provider_id, "vl-a", &scope))));
    assert_eq!(err.code, "voice_binding_changed");
    assert_eq!(err.status, 409);
    assert_eq!(settings_bytes(&voice), before);
    assert!(!voice.settings().builtin_vision.enabled);
    assert!(!voice.running());

    let err = voice
        .vision_save(&json!({
            "settings": {"enabled": true, "source": "dedicated", "local_model": ""},
            "voice_cameras": {"lan_enabled": true},
            "expected_slot_binding": binding_json(&provider_id, "vl-a", &scope),
        }))
        .expect_err("核对字段不能和摄像头一起出现");
    assert_eq!(err.status, 400);
    assert_eq!(settings_bytes(&voice), before);
}

#[test]
fn concurrent_rebind_cannot_enable_vision_onto_another_binding() {
    let voice = host_voice();
    let (provider_id, scope) = bind_vision(&voice, 11, "vl-a");
    let (other_id, other_scope) = bind_vision(&voice, 12, "vl-b");
    for _ in 0..8 {
        test_bind_registry_slot(
            &voice.host,
            ModelSlotKind::VoiceVision,
            &provider_id,
            "vl-a",
            scope.clone(),
            SlotExtras::default(),
        );
        let before = settings_bytes(&voice);
        let payload = vision_switch(binding_json(&provider_id, "vl-a", &scope));
        let guard = registry_write_lock().lock().expect("账本锁");
        let (tx, rx) = mpsc::channel();
        let worker = Arc::clone(&voice);
        std::thread::spawn(move || {
            let _ = tx.send(worker.vision_save(&payload));
        });
        test_bind_registry_slot(
            &voice.host,
            ModelSlotKind::VoiceVision,
            &other_id,
            "vl-b",
            other_scope.clone(),
            SlotExtras::default(),
        );
        drop(guard);
        let result = rx
            .recv_timeout(Duration::from_secs(8))
            .expect("改绑定与切视觉来源互相等待，疑似死锁");
        let err = reject_409(result);
        assert_eq!(err.code, "voice_binding_changed");
        assert_eq!(settings_bytes(&voice), before);
        assert!(!voice.settings().builtin_vision.enabled);
        assert!(!voice.running());
    }
}

fn reject_400(result: Result<Value, moss_voice::CenterError>) -> moss_voice::CenterError {
    match result {
        Err(err) => err,
        Ok(value) => panic!("身份还是那一家，但已经不可用，保存仍成功：{value}"),
    }
}

fn rewrite_provider(
    voice: &BuiltinVoice,
    id: &str,
    protocol: ProviderProtocolFamily,
    base_url: &str,
    enabled: bool,
    key_action: KeyAction,
    rev: u64,
) {
    let db = voice.host.db.lock().unwrap();
    update_provider(
        &db,
        id,
        UpdateProviderInput {
            name: "fixture-provider".into(),
            protocol,
            vendor_id: None,
            region_id: None,
            gateway_preset: (protocol == ProviderProtocolFamily::LocalGateway)
                .then_some(LocalGatewayPreset::CustomLoopback),
            enabled,
            base_url: base_url.into(),
            key_requirement: KeyRequirement::Required,
            key_action,
            expected_registry_revision: rev,
        },
        20_000,
    )
    .expect("测试里改供应商");
}

/// 供应商、模型、范围都没变，但保存前一刻已经不能用：必须 400，设置一个字节都不能动。
#[test]
fn local_save_rejects_unusable_binding_without_writing() {
    let voice = host_voice();
    let (provider_id, scope) = bind_deepgram(&voice, "nova-3");
    voice.local_save(&json!({"asr": true})).unwrap();
    let before = settings_bytes(&voice);
    let rev = test_bind_registry_slot(
        &voice.host,
        ModelSlotKind::VoiceAsr,
        &provider_id,
        "nova-3",
        scope.clone(),
        SlotExtras::default(),
    );
    let url = ProviderProtocolFamily::Deepgram.default_base_url();
    rewrite_provider(
        &voice,
        &provider_id,
        ProviderProtocolFamily::Deepgram,
        url,
        false,
        KeyAction::Keep {},
        rev,
    );
    let err = reject_400(voice.local_save(&json!({
        "asr": false,
        "expected_slot_bindings": {
            "voice_asr": binding_json(&provider_id, "nova-3", &scope),
        },
    })));
    assert_eq!(err.code, "voice_settings_invalid");
    assert_eq!(err.status, 400);
    assert!(err.message.contains("已停用"), "{}", err.message);
    assert_eq!(settings_bytes(&voice), before);
    assert!(voice.settings().builtin_local.asr);
    assert!(!voice.running());

    let (provider_id, scope) = bind_deepgram(&voice, "nova-3");
    voice.local_save(&json!({"asr": true})).unwrap();
    let before = settings_bytes(&voice);
    let rev = test_bind_registry_slot(
        &voice.host,
        ModelSlotKind::VoiceAsr,
        &provider_id,
        "nova-3",
        scope.clone(),
        SlotExtras::default(),
    );
    rewrite_provider(
        &voice,
        &provider_id,
        ProviderProtocolFamily::Deepgram,
        url,
        true,
        KeyAction::Clear {},
        rev,
    );
    let err = reject_400(voice.local_save(&json!({
        "asr": false,
        "expected_slot_bindings": {
            "voice_asr": binding_json(&provider_id, "nova-3", &scope),
        },
    })));
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "voice_settings_invalid");
    assert!(err.message.contains("缺少 API Key"), "{}", err.message);
    assert_eq!(settings_bytes(&voice), before);
    assert!(voice.settings().builtin_local.asr);
    assert!(!voice.running());
}

#[test]
fn local_save_rejects_unusable_tts_without_writing() {
    let voice = host_voice();
    let url = ProviderProtocolFamily::Deepgram.default_base_url();
    let (provider_id, scope, _) = test_bind_quick_slot(
        &voice.host,
        ModelSlotKind::VoiceTts,
        ProviderProtocolFamily::Deepgram,
        url,
        Some(FIXTURE_KEY),
        "aura-2-thalia-en",
        SlotExtras::default(),
    );
    voice
        .local_save(&json!({"tts": true, "tts_model": "kokoro"}))
        .unwrap();
    let before = settings_bytes(&voice);
    let rev = test_bind_registry_slot(
        &voice.host,
        ModelSlotKind::VoiceTts,
        &provider_id,
        "aura-2-thalia-en",
        scope.clone(),
        SlotExtras::default(),
    );
    rewrite_provider(
        &voice,
        &provider_id,
        ProviderProtocolFamily::Deepgram,
        url,
        false,
        KeyAction::Keep {},
        rev,
    );
    let err = reject_400(voice.local_save(&json!({
        "tts": false,
        "expected_slot_bindings": {
            "voice_tts": binding_json(&provider_id, "aura-2-thalia-en", &scope),
        },
    })));
    assert_eq!(err.status, 400);
    assert!(err.message.contains("已停用"), "{}", err.message);
    assert_eq!(settings_bytes(&voice), before);
    assert!(voice.settings().builtin_local.tts);
    assert!(!voice.running());

    // 身份一致，但合成音色条件不满足。停用检查盖不住这一条。
    let tts_url = "wss://openspeech.bytedance.com/api/v3/tts/bidirection";
    let (doubao_id, doubao_scope, _) = test_bind_quick_slot(
        &voice.host,
        ModelSlotKind::VoiceTts,
        ProviderProtocolFamily::DoubaoWs,
        tts_url,
        Some(FIXTURE_KEY),
        "seed-tts-2.0",
        SlotExtras::default(),
    );
    voice
        .local_save(&json!({"tts": true, "tts_model": "kokoro"}))
        .unwrap();
    let before = settings_bytes(&voice);
    let err = reject_400(voice.local_save(&json!({
        "tts": false,
        "expected_slot_bindings": {
            "voice_tts": binding_json(&doubao_id, "seed-tts-2.0", &doubao_scope),
        },
    })));
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "voice_settings_invalid");
    assert!(err.message.contains("音色"), "{}", err.message);
    assert_eq!(settings_bytes(&voice), before);
    assert!(voice.settings().builtin_local.tts);
    assert!(!voice.running());
}

#[test]
fn vision_save_rejects_unusable_cloud_binding_without_writing() {
    let voice = host_voice();
    let (provider_id, scope) = bind_vision(&voice, 21, "vl-a");
    let before = settings_bytes(&voice);
    let rev = test_bind_registry_slot(
        &voice.host,
        ModelSlotKind::VoiceVision,
        &provider_id,
        "vl-a",
        scope.clone(),
        SlotExtras::default(),
    );
    rewrite_provider(
        &voice,
        &provider_id,
        ProviderProtocolFamily::LocalGateway,
        "http://127.0.0.1:21/v1",
        false,
        KeyAction::Keep {},
        rev,
    );
    let err =
        reject_400(voice.vision_save(&vision_switch(binding_json(&provider_id, "vl-a", &scope))));
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "vision_invalid");
    assert!(err.message.contains("已停用"), "{}", err.message);
    assert_eq!(settings_bytes(&voice), before);
    assert!(!voice.settings().builtin_vision.enabled);
    assert!(!voice.running());

    // 视觉没开：仍允许先把来源选成这家，即使供应商已经停用。
    voice
        .vision_save(&json!({
            "settings": {
                "enabled": false,
                "keep_in_history": false,
                "source": "dedicated",
                "use_dialog_llm": false,
                "local_model": "",
            },
            "expected_slot_binding": binding_json(&provider_id, "vl-a", &scope),
        }))
        .expect("没开启时可以先选定来源");
    assert!(!voice.settings().builtin_vision.enabled);
    assert_eq!(voice.settings().builtin_vision.local_model, "");
    assert!(!voice.running());
}

/// 先占住账本锁再保存。视觉的停用检查发生在拿锁之前，所以保存线程会在看见「还能用」之后堵住。
/// 这时再停用供应商并放锁：身份仍一致。修前会照样写入；修后在锁里重新判断，返回 400。
#[test]
fn vision_save_rejects_provider_disabled_after_precheck() {
    let voice = host_voice();
    let (provider_id, scope) = bind_vision(&voice, 22, "vl-a");
    let before = settings_bytes(&voice);
    let rev = test_bind_registry_slot(
        &voice.host,
        ModelSlotKind::VoiceVision,
        &provider_id,
        "vl-a",
        scope.clone(),
        SlotExtras::default(),
    );
    let payload = vision_switch(binding_json(&provider_id, "vl-a", &scope));
    let guard = registry_write_lock().lock().expect("账本锁");
    let (tx, rx) = mpsc::channel();
    let worker = Arc::clone(&voice);
    std::thread::spawn(move || {
        let _ = tx.send(worker.vision_save(&payload));
    });
    // 预检查只读数据库，不拿账本锁。留出时间让它看完「还能用」并堵在锁上。
    std::thread::sleep(Duration::from_millis(200));
    rewrite_provider(
        &voice,
        &provider_id,
        ProviderProtocolFamily::LocalGateway,
        "http://127.0.0.1:22/v1",
        false,
        KeyAction::Keep {},
        rev,
    );
    drop(guard);
    let result = rx
        .recv_timeout(Duration::from_secs(8))
        .expect("视觉保存没有返回，疑似死锁");
    let err = reject_400(result);
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "vision_invalid");
    assert!(err.message.contains("已停用"), "{}", err.message);
    assert_eq!(settings_bytes(&voice), before);
    assert!(!voice.settings().builtin_vision.enabled);
    assert!(!voice.running());
}

/// 不预持账本锁。保存线程自己去抢锁；主线程只在设置文件仍是本地来源时改一次绑定。
/// 若核对之后先放锁再写文件，就会出现「文件变成云端时，绑定已经是另一家」。
#[test]
fn compare_and_settings_write_stay_under_the_same_lock() {
    let voice = host_voice();
    let (provider_id, scope) = bind_deepgram(&voice, "nova-3");
    let (other_id, other_scope, _) = test_bind_quick_slot(
        &voice.host,
        ModelSlotKind::VoiceTts,
        ProviderProtocolFamily::Deepgram,
        ProviderProtocolFamily::Deepgram.default_base_url(),
        Some(FIXTURE_KEY),
        "aura-2-thalia-en",
        SlotExtras::default(),
    );
    for _ in 0..16 {
        test_bind_registry_slot(
            &voice.host,
            ModelSlotKind::VoiceAsr,
            &provider_id,
            "nova-3",
            scope.clone(),
            SlotExtras::default(),
        );
        voice.local_save(&json!({"asr": true})).unwrap();
        let payload = json!({
            "asr": false,
            "expected_slot_bindings": {
                "voice_asr": binding_json(&provider_id, "nova-3", &scope),
            },
        });
        let (tx, rx) = mpsc::channel();
        let worker = Arc::clone(&voice);
        std::thread::spawn(move || {
            let _ = tx.send(worker.local_save(&payload));
        });
        let mut rebound_while_local = false;
        let started = std::time::Instant::now();
        let result = loop {
            if let Ok(done) = rx.try_recv() {
                break done;
            }
            if started.elapsed() > Duration::from_secs(8) {
                panic!("切来源没有返回，疑似死锁");
            }
            let Ok(guard) = registry_write_lock().try_lock() else {
                std::thread::yield_now();
                continue;
            };
            if voice.settings().builtin_local.asr && !rebound_while_local {
                test_bind_registry_slot(
                    &voice.host,
                    ModelSlotKind::VoiceAsr,
                    &other_id,
                    "nova-3",
                    other_scope.clone(),
                    SlotExtras::default(),
                );
                rebound_while_local = true;
            }
            drop(guard);
            std::thread::yield_now();
        };
        match result {
            Err(err) => {
                assert_eq!(err.code, "voice_binding_changed");
                assert_eq!(err.status, 409);
                assert!(voice.settings().builtin_local.asr);
                assert!(!voice.running());
            }
            Ok(_) => {
                assert!(
                    !rebound_while_local,
                    "核对后先放锁再写入：本地来源还开着时绑定已换成另一家，保存却成功"
                );
                assert!(!voice.settings().builtin_local.asr);
                assert!(!voice.running());
            }
        }
    }
}

#[test]
fn status_reports_the_slots_recorded_scope() {
    let voice = host_voice();
    let (_provider_id, scope) = bind_deepgram(&voice, "nova-3");
    let st = voice.status();
    let got = &st["registry_bindings"]["voice_asr"]["expected_binding_scope"];
    assert_eq!(
        got,
        &serde_json::to_value(&scope).unwrap(),
        "语音状态要带上槽位记下的地址范围，不能只留在账本快照里"
    );
    let bundle = voice.diagnostics_bundle();
    assert!(bundle.get("registry_bindings").is_none());
    assert!(
        !bundle.to_string().contains("expected_binding_scope"),
        "诊断包不收录槽位地址范围"
    );
}

#[test]
fn vision_save_rejects_provider_pointing_at_moss_port() {
    let voice = host_voice();
    let port = 19_876u16;
    let (provider_id, scope) = bind_vision(&voice, port, "vl-a");
    let before = settings_bytes(&voice);
    voice.host.api_service.set_live_voice_ports(vec![port]);
    let err =
        reject_400(voice.vision_save(&vision_switch(binding_json(&provider_id, "vl-a", &scope))));
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "vision_invalid");
    assert!(err.message.contains("自身监听端口"), "{}", err.message);
    assert_eq!(settings_bytes(&voice), before, "指向自身端口不能写入设置");
    assert!(!voice.settings().builtin_vision.enabled);
    assert!(!voice.running());
}
