//! 跨层一致性测试（PR-04 必选）：验证 Rank 1 `laser_runtime::provider_registry::LegacyVoiceProjection`
//! 对 `settings.json` 的只读投影与 Rank 2 真实 `moss_voice::settings` 结构体完全一致，且显式排除 `builtin_colab`。

use laser_runtime::provider_registry::LegacyVoiceProjection;
use moss_voice::colab::BuiltinColab;
use moss_voice::models::ProviderKind;
use moss_voice::settings::{
    BuiltinJevCloud, BuiltinModels, BuiltinProvider, BuiltinVision, CloudProviderProfile,
    JevCloudProfile, VisionCloudProfile,
};
use serde_json::json;

#[test]
fn legacy_voice_projection_matches_real_moss_voice_settings_structs() {
    let mut models = BuiltinModels {
        llm_profiles: vec![
            CloudProviderProfile {
                id: "qwen_main".into(),
                name: "百炼主号".into(),
                provider: BuiltinProvider {
                    kind: ProviderKind::Openai,
                    url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
                    model: "qwen3.8-flash".into(),
                    voice: String::new(),
                    prompt_text: String::new(),
                    speed: 1.0,
                },
            },
            CloudProviderProfile {
                id: "or_bak".into(),
                name: "OpenRouter".into(),
                provider: BuiltinProvider {
                    kind: ProviderKind::Openai,
                    url: "https://openrouter.ai/api/v1".into(),
                    model: "openai/gpt-4o-mini".into(),
                    voice: String::new(),
                    prompt_text: String::new(),
                    speed: 1.0,
                },
            },
        ],
        llm_active: Some("or_bak".into()),
        tts_profiles: vec![CloudProviderProfile {
            id: "dash_tts".into(),
            name: "千问语音".into(),
            provider: BuiltinProvider {
                kind: ProviderKind::Dashscope,
                url: "https://dashscope.aliyuncs.com/api/v1".into(),
                model: "qwen-audio-3.1-tts-flash".into(),
                voice: "Cherry".into(),
                prompt_text: String::new(),
                speed: 1.0,
            },
        }],
        tts_active: Some("dash_tts".into()),
        ..BuiltinModels::default()
    };
    models.sync_all();

    let mut vision = BuiltinVision {
        enabled: true,
        profiles: vec![VisionCloudProfile {
            id: "vis_1".into(),
            name: "视觉专线".into(),
            url: "https://openrouter.ai/api/v1".into(),
            model: "qwen/qwen2.5-vl-72b-instruct".into(),
        }],
        active_profile: Some("vis_1".into()),
        ..BuiltinVision::default()
    };
    vision.sync_profiles();

    let mut jev = BuiltinJevCloud {
        profiles: vec![JevCloudProfile {
            id: "jev_or".into(),
            name: "官方 Jev".into(),
            url: "https://openrouter.ai/api/alpha/decisions".into(),
            model: "typesafe/jev-1.14".into(),
        }],
        active_profile: Some("jev_or".into()),
    };
    jev.sync_profiles();

    let colab = BuiltinColab {
        enabled: true,
        url: "https://colab-temp.example.com".into(),
        ..BuiltinColab::default()
    };

    let root_val = json!({
        "voice": {
            "builtin_models": models,
            "builtin_vision": vision,
            "builtin_jev": jev,
            "builtin_colab": colab,
        }
    });
    let root = root_val.as_object().unwrap();

    let proj = LegacyVoiceProjection::from_settings_root(root);

    assert_eq!(proj.llm_active.as_deref(), Some("or_bak"));
    assert_eq!(proj.llm_profiles.len(), 2);
    assert_eq!(proj.llm_profiles[0].id, "qwen_main");
    assert_eq!(proj.llm_profiles[0].kind, "openai");
    assert_eq!(proj.llm_profiles[1].id, "or_bak");
    assert_eq!(proj.llm_profiles[1].model, "openai/gpt-4o-mini");

    assert_eq!(proj.tts_active.as_deref(), Some("dash_tts"));
    assert_eq!(proj.tts_profiles.len(), 1);
    assert_eq!(proj.tts_profiles[0].kind, "dashscope");

    assert_eq!(proj.vision_active.as_deref(), Some("vis_1"));
    assert_eq!(proj.vision_profiles.len(), 1);
    assert_eq!(
        proj.vision_profiles[0].model,
        "qwen/qwen2.5-vl-72b-instruct"
    );

    assert_eq!(proj.jev_active.as_deref(), Some("jev_or"));
    assert_eq!(proj.jev_profiles.len(), 1);
    assert_eq!(proj.jev_profiles[0].model, "typesafe/jev-1.14");

    // 验证旧单槽（无 profiles 数组）兼容回退与 sync_all 一致
    let mut legacy_single = BuiltinModels {
        llm: Some(BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://api.openai.com/v1".into(),
            model: "gpt-4o-mini".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        }),
        ..BuiltinModels::default()
    };
    let single_val = json!({
        "voice": {
            "builtin_models": legacy_single,
        }
    });
    legacy_single.sync_all();
    let single_proj = LegacyVoiceProjection::from_settings_root(single_val.as_object().unwrap());
    assert_eq!(single_proj.llm_active, legacy_single.llm_active);
    assert_eq!(
        single_proj.llm_profiles.len(),
        legacy_single.llm_profiles.len()
    );
    assert_eq!(
        single_proj.llm_profiles[0].id,
        legacy_single.llm_profiles[0].id
    );
    assert_eq!(
        single_proj.llm_profiles[0].model,
        legacy_single.llm_profiles[0].provider.model
    );
}
