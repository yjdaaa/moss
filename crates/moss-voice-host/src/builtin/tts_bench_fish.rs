//! Fish Audio 语音合成调试对照扩展（供 `/debug/v1/tts/synthesize` 在不修改设置与账本的前提下，
//! 按官方模型与延迟档位对比 `s3-pro-free`、`s3-pro` + `balanced`、`s3-pro` + `low`）。
//!
//! 安全门禁：
//! - 仅在当前 `voice_tts` 槽绑定为 `ProviderProtocolFamily::FishAudio` 且未开启 Colab 时允许临时覆盖；
//! - 仅允许白名单型号与档位，拒绝给 `s3-pro-free` 传入 `low`；
//! - 始终按付费路径校验 `accept_cost: true` 并预扣 1 次 24h 调试配额，绝不修改 `settings.json` 或数据库。

use std::sync::Arc;

use laser_runtime::provider_registry::{
    ProviderRegistryError, SlotResolution, resolve_slot_for_outbound,
};
use moss_ai_protocol::catalog::resolve_slot_effective_url;
use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily};
use moss_voice_providers::Tts;
use moss_voice_providers::fish::{FishLatency, FishTts};
use moss_voice_providers::openai::OpenAiTts;
use moss_voice_server::{DebugTtsBenchError, classify_tts_failure};

use super::BuiltinVoice;
use super::registry_bridge::default_registry_tts_voice;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FishBenchOverride {
    pub(super) model_id: &'static str,
    pub(super) latency: Option<FishLatency>,
}

impl FishBenchOverride {
    pub(super) fn display_tag(self) -> String {
        match self.latency {
            Some(lat) => format!("{} ({})", self.model_id, lat.as_str()),
            None => self.model_id.to_owned(),
        }
    }
}

/// 解析 `/debug/v1/tts/synthesize` 的云端 Fish 对照模型编号（仅识别 `cloud:fish:*` 前缀）。
pub(super) fn parse_fish_bench_model_id(
    raw: &str,
) -> Result<Option<FishBenchOverride>, DebugTtsBenchError> {
    if !raw.starts_with("cloud:") {
        return Ok(None);
    }
    match raw {
        "cloud:fish:s3-pro-free" => Ok(Some(FishBenchOverride {
            model_id: "s3-pro-free",
            latency: None,
        })),
        "cloud:fish:s3-pro:balanced" => Ok(Some(FishBenchOverride {
            model_id: "s3-pro",
            latency: Some(FishLatency::Balanced),
        })),
        "cloud:fish:s3-pro:low" => Ok(Some(FishBenchOverride {
            model_id: "s3-pro",
            latency: Some(FishLatency::Low),
        })),
        "cloud:fish:s3-pro-free:low" => Err(DebugTtsBenchError::new(
            400,
            "invalid_fish_latency",
            "s3-pro-free 官方不支持 low 延迟档位，请勿传入",
        )),
        _ => Err(DebugTtsBenchError::new(
            400,
            "invalid_model_id",
            "不支持的云端合成对照编号；Fish 仅支持 cloud:fish:s3-pro-free、cloud:fish:s3-pro:balanced、cloud:fish:s3-pro:low",
        )),
    }
}

/// 构造调试横评用的云端合成客户端，返回 `(tts, label, kind, voice, speed, is_free)`。
/// 其中 `is_free` 仅在明确免费协议（`EdgeTts`）时为 `true`，其余（含 Fish 临时覆盖）均按付费校验并预扣配额。
pub(super) fn build_cloud_tts_for_bench(
    builtin: &BuiltinVoice,
    settings: &moss_voice::settings::VoiceSettings,
    speed_override: Option<f32>,
    fish_override: Option<FishBenchOverride>,
) -> Result<(Arc<dyn Tts>, String, String, String, f32, bool), DebugTtsBenchError> {
    let colab = builtin.active_colab(settings).map_err(|e| {
        DebugTtsBenchError::new(
            400,
            "cloud_tts_invalid",
            format!("Colab 配置无效：{}", e.message),
        )
    })?;
    if let Some(ov) = fish_override {
        if colab.is_some() {
            return Err(DebugTtsBenchError::new(
                400,
                "invalid_tts_override",
                "当前启用了 Colab 语音合成，不能使用 Fish Audio 临时覆盖",
            ));
        }
        return build_fish_override_tts(builtin, speed_override, ov);
    }
    if let Some((c, c_key)) = colab {
        let speed = speed_override.unwrap_or(c.tts_speed).clamp(0.5, 2.0);
        let tts = OpenAiTts::new(&c.url, &c_key, &c.tts_model, &c.tts_voice, speed)
            .and_then(OpenAiTts::without_http_retries)
            .map_err(|e| {
                DebugTtsBenchError::new(400, "cloud_tts_invalid", e.to_string())
                    .with_category(classify_tts_failure(&e).as_str())
            })?;
        return Ok((
            Arc::new(tts),
            format!("Colab 合成（{}）", c.tts_model),
            "colab".to_owned(),
            c.tts_voice,
            speed,
            false,
        ));
    }
    match builtin.resolve_cloud_voice_tts_detailed(speed_override, true) {
        Ok(Some(resolved)) => {
            // 使用同一次账本解析结果判断免计费，彻底消除两次读库之间的 TOCTOU
            let is_free =
                resolved.protocol == moss_ai_protocol::registry::ProviderProtocolFamily::EdgeTts;
            Ok((
                resolved.tts,
                resolved.bench_label,
                "cloud".to_owned(),
                resolved.voice,
                resolved.speed,
                is_free,
            ))
        }
        Ok(None) => Err(DebugTtsBenchError::new(
            404,
            "cloud_tts_unconfigured",
            "未配置云端语音合成模型",
        )),
        Err(err) => Err(DebugTtsBenchError::new(err.status, err.code, err.message)),
    }
}

fn build_fish_override_tts(
    builtin: &BuiltinVoice,
    speed_override: Option<f32>,
    ov: FishBenchOverride,
) -> Result<(Arc<dyn Tts>, String, String, String, f32, bool), DebugTtsBenchError> {
    let forbid_ports = builtin.registry_forbid_ports();
    let resolution = {
        let db = builtin
            .host
            .db
            .lock()
            .map_err(|_| DebugTtsBenchError::new(500, "db_lock_failed", "数据库锁失败"))?;
        resolve_slot_for_outbound(&db, ModelSlotKind::VoiceTts, &forbid_ports, |p, m, _| {
            resolve_slot_effective_url(ModelSlotKind::VoiceTts, p.protocol, &p.base_url, m)
                .map_err(ProviderRegistryError::InvalidInput)
        })
        .map_err(|err| DebugTtsBenchError::new(400, "cloud_tts_invalid", err.user_message()))?
    };
    let SlotResolution::UseRegistry(target) = resolution else {
        return Err(DebugTtsBenchError::new(
            404,
            "cloud_tts_unconfigured",
            "未配置云端语音合成模型",
        ));
    };
    if target.outbound.protocol != ProviderProtocolFamily::FishAudio {
        return Err(DebugTtsBenchError::new(
            400,
            "invalid_tts_override",
            "当前语音合成槽未绑定 Fish Audio，不能使用 Fish 临时对照编号",
        ));
    }
    let api_key = target.outbound.api_key().unwrap_or_default();
    let speed = speed_override
        .unwrap_or_else(|| target.extras.speed.unwrap_or(1.0))
        .clamp(0.5, 2.0);
    let default_voice = default_registry_tts_voice(ProviderProtocolFamily::FishAudio);
    let voice = target
        .extras
        .voice
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(default_voice)
        .to_owned();
    let mut client = FishTts::new(
        &target.outbound.effective_url,
        api_key,
        ov.model_id,
        &voice,
        speed,
    )
    .map_err(|e| {
        DebugTtsBenchError::new(400, "cloud_tts_invalid", e.to_string())
            .with_category(classify_tts_failure(&e).as_str())
    })?;
    if let Some(lat) = ov.latency {
        client = client.with_latency(lat);
    }
    let safe_name = super::ai_test::sanitize_debug_provider_name(
        &target.outbound.provider_name,
        &target.outbound.provider_id,
    );
    let label = format!("云端合成（{safe_name} / {}）", ov.display_tag());
    Ok((
        Arc::new(client),
        label,
        "cloud".to_owned(),
        voice,
        speed,
        false,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin::init;
    use moss_ai_protocol::registry::SlotExtras;

    #[test]
    fn parse_fish_bench_model_id_enforces_whitelist_and_rejects_free_low() {
        assert_eq!(parse_fish_bench_model_id("cloud").unwrap(), None);
        assert_eq!(parse_fish_bench_model_id("kokoro").unwrap(), None);
        assert_eq!(
            parse_fish_bench_model_id("cloud:fish:s3-pro-free").unwrap(),
            Some(FishBenchOverride {
                model_id: "s3-pro-free",
                latency: None,
            })
        );
        assert_eq!(
            parse_fish_bench_model_id("cloud:fish:s3-pro:balanced").unwrap(),
            Some(FishBenchOverride {
                model_id: "s3-pro",
                latency: Some(FishLatency::Balanced),
            })
        );
        assert_eq!(
            parse_fish_bench_model_id("cloud:fish:s3-pro:low").unwrap(),
            Some(FishBenchOverride {
                model_id: "s3-pro",
                latency: Some(FishLatency::Low),
            })
        );
        let free_low = parse_fish_bench_model_id("cloud:fish:s3-pro-free:low").unwrap_err();
        assert_eq!(free_low.http_status, 400);
        assert_eq!(free_low.code, "invalid_fish_latency");
        let bad = parse_fish_bench_model_id("cloud:fish:unknown").unwrap_err();
        assert_eq!(bad.http_status, 400);
        assert_eq!(bad.code, "invalid_model_id");
    }

    #[test]
    fn fish_bench_override_requires_fish_binding_and_never_mutates_settings() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host.clone())).0.unwrap();

        // 绑定非 Fish 供应商时必须拒绝 Fish 覆盖
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceTts,
            ProviderProtocolFamily::DoubaoWs,
            "wss://openspeech.example.invalid/api/v3/tts/bidirection",
            Some("dummy-secret"),
            "seed-tts-2.0",
            SlotExtras::default(),
        );
        let settings = builtin.settings();
        let err = build_cloud_tts_for_bench(
            &builtin,
            &settings,
            None,
            Some(FishBenchOverride {
                model_id: "s3-pro",
                latency: Some(FishLatency::Low),
            }),
        )
        .err()
        .expect("非 Fish 绑定应拒绝覆盖");
        assert_eq!(err.http_status, 400);
        assert_eq!(err.code, "invalid_tts_override");

        // 绑定 Fish s3-pro-free 后，临时覆盖 s3-pro:low 构造成功且标为收费，且账本原绑定保持 s3-pro-free 不变
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceTts,
            ProviderProtocolFamily::FishAudio,
            "https://api.fish.audio/v1/tts",
            Some("dummy-fish-key"),
            "s3-pro-free",
            SlotExtras {
                voice: Some("voice-ref-1".into()),
                speed: Some(1.0),
                ..Default::default()
            },
        );
        let (_, label, kind, voice, _, is_free) = build_cloud_tts_for_bench(
            &builtin,
            &settings,
            None,
            Some(FishBenchOverride {
                model_id: "s3-pro",
                latency: Some(FishLatency::Low),
            }),
        )
        .unwrap();
        assert_eq!(kind, "cloud");
        assert_eq!(voice, "voice-ref-1");
        assert!(!is_free);
        assert!(label.contains("s3-pro (low)"), "{label}");

        // 确认原绑定未被修改
        let resolved = builtin
            .resolve_cloud_voice_tts_detailed(None, true)
            .unwrap()
            .unwrap();
        assert_eq!(resolved.model_id, "s3-pro-free");
    }
}
