//! 内置语音服务的模型配置（内置语音技术书 §5.1 / §6，NV5）。
//!
//! - 地址、模型、音色、语速存 `settings.json` 的 `voice.builtin_models`；
//! - 密钥存 SQLite `app_secrets`（[`builtin_secret_name`]），本模块只产出“保留 / 替换 / 删除”的计划，由宿主写库；
//! - 页面只看到“已设置 / 未设置”，任何返回值都不含密钥原文。
//!
//! 校验与地址规范化用 [`models::resolve_builtin`]：OpenAI 兼容沿用 P4 模型向导的规则（大模型填基础地址，识别 / 合成
//! 补全为完整地址）；识别与合成还可选豆包流式（NV7，地址与资源 ID 留空用默认值）。

use serde_json::{Value, json};

use crate::models::{self, ModelsInput, ResolvedSection, Section, SectionInput};
use crate::settings::{
    BuiltinModels, BuiltinProvider, CloudProviderProfile, DEFAULT_PROFILE_ID, MAX_CLOUD_PROFILES,
    builtin_profile_secret_name, builtin_secret_name, normalize_profile_name, validate_profile_id,
};

/// 一个分区的密钥如何处理。
#[derive(Clone, PartialEq, Eq)]
pub enum KeyChange {
    /// 输入框留空：保留已保存的密钥
    Keep,
    Set(String),
    Clear,
}

impl std::fmt::Debug for KeyChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Keep => "Keep",
            Self::Set(_) => "Set(***)",
            Self::Clear => "Clear",
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavePlan {
    pub models: BuiltinModels,
    /// 当前激活主槽的密钥动作（保持向后兼容）。
    pub keys: Vec<(Section, KeyChange)>,
    /// 多供应商条目级密钥动作 `(分区, profile_id, 动作)`。
    pub profile_keys: Vec<(Section, String, KeyChange)>,
}

/// 根据页面输入计算新的模型设置与密钥变化。分区缺省或全部留空时不修改；`clear` 中的分区删除该分区全部设置与密钥。
pub fn plan_save(
    current: &BuiltinModels,
    input: &ModelsInput,
    clear: &[Section],
) -> Result<SavePlan, String> {
    let mut models = current.clone();
    models.sync_all();
    let mut keys = Vec::new();
    let mut profile_keys = Vec::new();
    for section in Section::ALL {
        if clear.contains(&section) {
            for existing in models.profiles(section) {
                profile_keys.push((section, existing.id.clone(), KeyChange::Clear));
            }
            models.profiles_mut(section).clear();
            models.set_active_id(section, None);
            models.set(section, None);
            keys.push((section, KeyChange::Clear));
            continue;
        }
        let Some(section_input) = input.section(section) else {
            continue;
        };
        if !section_input.delete_profile_id.trim().is_empty() {
            let del_id = validate_profile_id(&section_input.delete_profile_id)?;
            let before_len = models.profiles(section).len();
            models.profiles_mut(section).retain(|p| p.id != del_id);
            if models.profiles(section).len() == before_len {
                return Err(format!("{}：未找到要删除的供应商配置", section.label()));
            }
            profile_keys.push((section, del_id, KeyChange::Clear));
            models.sync_section(section);
            if models.get(section).is_none() {
                keys.push((section, KeyChange::Clear));
            } else {
                keys.push((section, KeyChange::Keep));
            }
            continue;
        }
        let only_switch_active = !section_input.active_profile.trim().is_empty()
            && section_input.profile_id.trim().is_empty()
            && section_input.name.trim().is_empty()
            && section_input.kind == crate::models::ProviderKind::Openai
            && section_input.url.trim().is_empty()
            && section_input.model.trim().is_empty()
            && section_input.voice.trim().is_empty()
            && section_input.api_key.trim().is_empty();
        if only_switch_active {
            let target_id = validate_profile_id(&section_input.active_profile)?;
            if !models.profiles(section).iter().any(|p| p.id == target_id) {
                return Err(format!("{}：未找到指定的供应商配置", section.label()));
            }
            models.set_active_id(section, Some(target_id));
            models.sync_section(section);
            keys.push((section, KeyChange::Keep));
            continue;
        }
        let Some(resolved) = models::resolve_builtin(section, section_input)? else {
            continue;
        };
        let prev_active = models.active_id(section).map(str::to_owned);
        let had_profiles_before = !models.profiles(section).is_empty();
        let profile_name = normalize_profile_name(&section_input.name)?;
        let target_id = if !section_input.profile_id.trim().is_empty() {
            validate_profile_id(&section_input.profile_id)?
        } else if !section_input.active_profile.trim().is_empty() {
            validate_profile_id(&section_input.active_profile)?
        } else {
            prev_active
                .clone()
                .unwrap_or_else(|| DEFAULT_PROFILE_ID.to_owned())
        };
        let provider = BuiltinProvider {
            kind: resolved.kind,
            url: resolved.url.clone(),
            model: resolved.model.clone(),
            voice: resolved.voice.clone(),
            prompt_text: resolved.prompt_text.clone(),
            speed: resolved.speed as f32,
        };
        if let Some(slot) = models
            .profiles_mut(section)
            .iter_mut()
            .find(|p| p.id == target_id)
        {
            if !section_input.name.trim().is_empty() || !section_input.profile_id.trim().is_empty()
            {
                slot.name = profile_name;
            }
            slot.provider = provider;
        } else {
            if models.profiles(section).len() >= MAX_CLOUD_PROFILES {
                return Err(format!(
                    "{}：最多只能保存 {MAX_CLOUD_PROFILES} 套云端供应商配置，请先删除不再使用的条目",
                    section.label()
                ));
            }
            models.profiles_mut(section).push(CloudProviderProfile {
                id: target_id.clone(),
                name: profile_name,
                provider,
            });
        }
        let next_active = if !section_input.active_profile.trim().is_empty() {
            let explicit = validate_profile_id(&section_input.active_profile)?;
            if models.profiles(section).iter().any(|p| p.id == explicit) {
                explicit
            } else {
                return Err(format!("{}：未找到指定的供应商配置", section.label()));
            }
        } else if !had_profiles_before {
            target_id.clone()
        } else {
            prev_active.unwrap_or_else(|| target_id.clone())
        };
        models.set_active_id(section, Some(next_active.clone()));
        models.sync_section(section);
        let key_change = if resolved.api_key.is_empty() {
            KeyChange::Keep
        } else {
            KeyChange::Set(resolved.api_key)
        };
        profile_keys.push((section, target_id.clone(), key_change.clone()));
        if next_active == target_id {
            keys.push((section, key_change));
        } else {
            keys.push((section, KeyChange::Keep));
        }
    }
    Ok(SavePlan {
        models,
        keys,
        profile_keys,
    })
}

/// 测试连接用的分区：输入的密钥留空时用已保存的密钥（`stored`），保证“保存的就是测试通过的”。
pub fn resolve_for_test(
    section: Section,
    input: &SectionInput,
    stored: Option<String>,
) -> Result<ResolvedSection, String> {
    let mut resolved = models::resolve_builtin(section, input)?
        .ok_or_else(|| format!("{}：请填写地址与模型", section.label()))?;
    if resolved.kind != crate::models::ProviderKind::Edge && resolved.api_key.is_empty() {
        resolved.api_key = stored.unwrap_or_default();
    }
    Ok(resolved)
}

/// 读取模型列表用的分区参数：输入的密钥留空时用已保存的密钥（`stored`），不要求先填模型名与音色。
pub fn resolve_for_list(
    section: Section,
    input: &SectionInput,
    stored: Option<String>,
) -> Result<models::ResolvedListRequest, String> {
    let mut resolved = models::resolve_list_request(section, input)?;
    if resolved.kind != crate::models::ProviderKind::Edge && resolved.api_key.is_empty() {
        resolved.api_key = stored.unwrap_or_default();
    }
    Ok(resolved)
}

/// 页面显示用（不含密钥）：每个分区当前激活项、已保存供应商列表及密钥是否已设置。
pub fn status_view(models: &BuiltinModels, key_set: impl Fn(&str) -> bool) -> Value {
    let mut normalized = models.clone();
    normalized.sync_all();
    let mut view = serde_json::Map::new();
    for section in Section::ALL {
        let provider = normalized.get(section);
        let active_id = normalized.active_id(section);
        let profile_has_key = |profile_id: &str, kind: crate::models::ProviderKind| -> bool {
            if kind == crate::models::ProviderKind::Edge {
                return false;
            }
            if key_set(&builtin_profile_secret_name(section, profile_id)) {
                return true;
            }
            active_id == Some(profile_id) && key_set(builtin_secret_name(section))
        };
        let active_key_set = match (provider, active_id) {
            (Some(p), Some(aid)) => {
                if p.kind == crate::models::ProviderKind::Edge {
                    key_set(&builtin_profile_secret_name(section, aid))
                        || (aid == DEFAULT_PROFILE_ID && key_set(builtin_secret_name(section)))
                } else {
                    profile_has_key(aid, p.kind)
                }
            }
            _ => key_set(builtin_secret_name(section)),
        };
        let profiles_json: Vec<Value> = normalized
            .profiles(section)
            .iter()
            .map(|item| {
                let mut obj = json!({
                    "id": item.id,
                    "name": item.name,
                    "kind": item.provider.kind,
                    "url": item.provider.url,
                    "model": item.provider.model,
                    "key_set": profile_has_key(&item.id, item.provider.kind),
                });
                if section == Section::Tts {
                    obj["voice"] = json!(item.provider.voice);
                    obj["speed"] = json!(item.provider.speed);
                    if !item.provider.prompt_text.is_empty() {
                        obj["prompt_text"] = json!(item.provider.prompt_text);
                    }
                }
                obj
            })
            .collect();
        let mut entry = json!({
            "configured": provider.is_some(),
            "key_set": active_key_set,
            "active_id": active_id,
            "profiles": profiles_json,
        });
        if let Some(provider) = provider {
            entry["kind"] = json!(provider.kind);
            entry["url"] = json!(provider.url);
            entry["model"] = json!(provider.model);
            if section == Section::Tts {
                entry["voice"] = json!(provider.voice);
                entry["speed"] = json!(provider.speed);
                if !provider.prompt_text.is_empty() {
                    entry["prompt_text"] = json!(provider.prompt_text);
                }
            }
        }
        view.insert(section.as_str().into(), entry);
    }
    view.insert("complete".into(), json!(normalized.complete()));
    Value::Object(view)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(url: &str, key: &str, model: &str) -> SectionInput {
        SectionInput {
            url: url.into(),
            api_key: key.into(),
            model: model.into(),
            ..SectionInput::default()
        }
    }

    #[test]
    fn save_plan_normalizes_urls_and_keeps_blank_keys() {
        let mut models_input = ModelsInput {
            llm: Some(input(
                "https://llm.test/v1/chat/completions",
                "sk-new-llm",
                "qwen",
            )),
            asr: Some(input("https://asr.test/v1/", "", "whisper-1")),
            tts: Some(SectionInput {
                voice: "alloy".into(),
                speed: Some(1.2),
                ..input("https://tts.test/v1", "", "tts-1")
            }),
        };
        let plan = plan_save(&BuiltinModels::default(), &models_input, &[]).unwrap();
        assert_eq!(plan.models.llm.as_ref().unwrap().url, "https://llm.test/v1");
        assert_eq!(
            plan.models.asr.as_ref().unwrap().url,
            "https://asr.test/v1/audio/transcriptions"
        );
        let tts = plan.models.tts.as_ref().unwrap();
        assert_eq!(
            (tts.url.as_str(), tts.voice.as_str(), tts.speed),
            ("https://tts.test/v1/audio/speech", "alloy", 1.2)
        );
        assert!(plan.models.complete());
        assert_eq!(
            plan.keys,
            vec![
                (Section::Llm, KeyChange::Set("sk-new-llm".into())),
                (Section::Asr, KeyChange::Keep),
                (Section::Tts, KeyChange::Keep)
            ]
        );
        assert!(
            !format!("{plan:?}").contains("sk-new-llm"),
            "调试输出不含密钥"
        );

        // 只改一个分区，其余不动；清除的分区删除设置与密钥
        models_input = ModelsInput {
            asr: Some(input("https://asr2.test/v1", "", "sense")),
            ..ModelsInput::default()
        };
        let next = plan_save(&plan.models, &models_input, &[Section::Tts]).unwrap();
        assert_eq!(next.models.llm, plan.models.llm);
        assert_eq!(next.models.asr.as_ref().unwrap().model, "sense");
        assert!(next.models.tts.is_none() && !next.models.complete());
        assert_eq!(
            next.keys,
            vec![
                (Section::Asr, KeyChange::Keep),
                (Section::Tts, KeyChange::Clear)
            ]
        );
        // 全部留空的分区不修改
        let blank = ModelsInput {
            llm: Some(input("", "", "")),
            ..ModelsInput::default()
        };
        assert_eq!(
            plan_save(&plan.models, &blank, &[]).unwrap().models,
            plan.models
        );
        // 校验错误原样返回
        let bad = ModelsInput {
            llm: Some(input("ftp://x", "", "m")),
            ..ModelsInput::default()
        };
        assert!(
            plan_save(&BuiltinModels::default(), &bad, &[])
                .unwrap_err()
                .contains("http")
        );

        // 豆包流式（NV7）：地址与资源 ID 用默认值，接口类型写入设置
        let doubao = ModelsInput {
            tts: Some(SectionInput {
                kind: crate::models::ProviderKind::Doubao,
                voice: "zh_female_test".into(),
                ..input("", "doubao-key", "")
            }),
            ..ModelsInput::default()
        };
        let plan = plan_save(&BuiltinModels::default(), &doubao, &[]).unwrap();
        let tts = plan.models.tts.unwrap();
        assert_eq!(tts.kind, crate::models::ProviderKind::Doubao);
        assert_eq!(
            (tts.url.as_str(), tts.model.as_str()),
            (
                crate::models::DOUBAO_TTS_URL,
                crate::models::DOUBAO_TTS_RESOURCE
            )
        );
        assert_eq!(
            plan.keys,
            vec![(Section::Tts, KeyChange::Set("doubao-key".into()))]
        );

        // 千问 / 百炼原生合成（n123）：可从大模型 compatible-mode/v1 自动转换到 /api/v1 语音端点，模型留空用默认值
        let dashscope = ModelsInput {
            tts: Some(SectionInput {
                kind: crate::models::ProviderKind::Dashscope,
                voice: "longanhuan_v3.1".into(),
                ..input("https://maas.qianwenaiapi.com/compatible-mode/v1", "", "")
            }),
            ..ModelsInput::default()
        };
        let ds_plan = plan_save(&BuiltinModels::default(), &dashscope, &[]).unwrap();
        let ds_tts = ds_plan.models.tts.unwrap();
        assert_eq!(ds_tts.kind, crate::models::ProviderKind::Dashscope);
        assert_eq!(
            (
                ds_tts.url.as_str(),
                ds_tts.model.as_str(),
                ds_tts.voice.as_str()
            ),
            (
                crate::models::DASHSCOPE_TTS_URL,
                crate::models::DASHSCOPE_TTS_MODEL,
                "longanhuan_v3.1",
            )
        );
        assert_eq!(ds_plan.keys, vec![(Section::Tts, KeyChange::Keep)]);
        assert!(crate::models::same_cloud_origin_key(
            "https://maas.qianwenaiapi.com/compatible-mode/v1",
            &ds_tts.url
        ));
        assert!(!crate::models::same_cloud_origin_key(
            "https://evil.example.com/compatible-mode/v1",
            &ds_tts.url
        ));
        // 纯对话网关（OpenRouter / DeepSeek 等）与跨模型克隆音色、不匹配 _v3.1 系统音色均被明确拦截
        assert!(
            crate::models::resolve_builtin(
                Section::Tts,
                &SectionInput {
                    kind: crate::models::ProviderKind::Dashscope,
                    voice: "longanhuan_v3.1".into(),
                    ..input("https://openrouter.ai/api/v1", "sk-or-test", "")
                },
            )
            .unwrap_err()
            .contains("OpenRouter")
        );
        assert!(
            crate::models::resolve_builtin(
                Section::Tts,
                &SectionInput {
                    kind: crate::models::ProviderKind::Dashscope,
                    voice: "qwen-audio-3.1-tts-flash-moss-abc1".into(),
                    ..input("", "sk-test", "qwen-audio-3.1-tts-plus")
                },
            )
            .unwrap_err()
            .contains("qwen-audio-3.1-tts-flash")
        );
        assert!(
            crate::models::resolve_builtin(
                Section::Tts,
                &SectionInput {
                    kind: crate::models::ProviderKind::Dashscope,
                    voice: "longanhuan_v3.1".into(),
                    ..input("", "sk-test", "cosyvoice-v3.5-flash")
                },
            )
            .unwrap_err()
            .contains("_v3.1")
        );
    }

    #[test]
    fn test_resolution_uses_stored_key_when_blank_and_status_hides_keys() {
        let resolved = resolve_for_test(
            Section::Llm,
            &input("https://llm.test/v1", "", "m"),
            Some("sk-stored".into()),
        )
        .unwrap();
        assert_eq!(resolved.api_key, "sk-stored");
        let typed = resolve_for_test(
            Section::Llm,
            &input("https://llm.test/v1", "sk-typed", "m"),
            Some("sk-stored".into()),
        )
        .unwrap();
        assert_eq!(typed.api_key, "sk-typed");
        assert!(resolve_for_test(Section::Asr, &input("", "", ""), None).is_err());
        let list_req = resolve_for_list(
            Section::Tts,
            &input("https://tts.test/v1/audio/speech", "", ""),
            Some("sk-stored-tts".into()),
        )
        .unwrap();
        assert_eq!(
            (list_req.url.as_str(), list_req.api_key.as_str()),
            ("https://tts.test/v1/models", "sk-stored-tts")
        );

        let models = BuiltinModels {
            llm: Some(BuiltinProvider {
                kind: crate::models::ProviderKind::Openai,
                url: "https://llm.test/v1".into(),
                model: "m".into(),
                voice: String::new(),
                prompt_text: String::new(),
                speed: 1.0,
            }),
            ..BuiltinModels::default()
        };
        let view = status_view(&models, |name| name == "voice.llm.main");
        assert_eq!(view["llm"]["configured"], true);
        assert_eq!(view["llm"]["kind"], "openai");
        assert_eq!(view["llm"]["key_set"], true);
        assert_eq!(view["llm"]["url"], "https://llm.test/v1");
        assert_eq!(view["asr"]["configured"], false);
        assert_eq!(view["complete"], false);
        assert!(!view.to_string().contains("sk-"));

        // 微软 Edge 免费朗读合成（n167）：免密钥保存并保留已存的其他合成服务商密钥（Keep），切回豆包无需重填
        let doubao_saved = plan_save(
            &BuiltinModels::default(),
            &ModelsInput {
                tts: Some(SectionInput {
                    kind: crate::models::ProviderKind::Doubao,
                    voice: "zh_female_vv_uranus_bigtts".into(),
                    ..input("", "doubao-secret", "")
                }),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();
        assert_eq!(
            doubao_saved.keys,
            vec![(Section::Tts, KeyChange::Set("doubao-secret".into()))]
        );

        let edge_plan = plan_save(
            &doubao_saved.models,
            &ModelsInput {
                tts: Some(SectionInput {
                    kind: crate::models::ProviderKind::Edge,
                    voice: "zh-CN-XiaoxiaoNeural".into(),
                    speed: Some(1.1),
                    ..input("", "ignored-secret", "")
                }),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();
        let edge_tts = edge_plan.models.tts.as_ref().unwrap();
        assert_eq!(edge_tts.kind, crate::models::ProviderKind::Edge);
        assert_eq!(edge_tts.url, crate::models::EDGE_TTS_URL);
        assert_eq!(edge_tts.model, crate::models::EDGE_TTS_MODEL);
        assert_eq!(edge_tts.voice, "zh-CN-XiaoxiaoNeural");
        assert_eq!(edge_plan.keys, vec![(Section::Tts, KeyChange::Keep)]);

        let back_to_doubao = plan_save(
            &edge_plan.models,
            &ModelsInput {
                tts: Some(SectionInput {
                    kind: crate::models::ProviderKind::Doubao,
                    voice: "zh_female_vv_uranus_bigtts".into(),
                    ..input("", "", "")
                }),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();
        assert_eq!(
            back_to_doubao.models.tts.as_ref().unwrap().kind,
            crate::models::ProviderKind::Doubao
        );
        assert_eq!(back_to_doubao.keys, vec![(Section::Tts, KeyChange::Keep)]);
        assert!(
            crate::models::resolve_builtin(
                Section::Asr,
                &SectionInput {
                    kind: crate::models::ProviderKind::Edge,
                    voice: "zh-CN-XiaoxiaoNeural".into(),
                    ..SectionInput::default()
                },
            )
            .is_err()
        );
    }

    #[test]
    fn multi_profile_plan_save_upserts_switches_deletes_and_emits_status_view() {
        let first = plan_save(
            &BuiltinModels::default(),
            &ModelsInput {
                llm: Some(SectionInput {
                    profile_id: "deepseek".into(),
                    name: "DeepSeek 快答".into(),
                    ..input(
                        "https://api.deepseek.com/v1",
                        "sk-ds",
                        "deepseek-v4.1-flash",
                    )
                }),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();
        assert_eq!(first.models.llm_profiles.len(), 1);
        assert_eq!(first.models.llm_active.as_deref(), Some("deepseek"));
        assert_eq!(
            first.models.llm.as_ref().unwrap().model,
            "deepseek-v4.1-flash"
        );
        assert_eq!(
            first.profile_keys,
            vec![(
                Section::Llm,
                "deepseek".into(),
                KeyChange::Set("sk-ds".into())
            )]
        );

        // 新增第 2 条但未传 active_profile：保持当前激活项 deepseek 不变
        let second = plan_save(
            &first.models,
            &ModelsInput {
                llm: Some(SectionInput {
                    profile_id: "bailian".into(),
                    name: "阿里百炼".into(),
                    ..input(
                        "https://dashscope.aliyuncs.com/compatible-mode/v1",
                        "sk-bl",
                        "qwen3.6-flash",
                    )
                }),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();
        assert_eq!(second.models.llm_profiles.len(), 2);
        assert_eq!(second.models.llm_active.as_deref(), Some("deepseek"));
        assert_eq!(
            second.models.llm.as_ref().unwrap().model,
            "deepseek-v4.1-flash"
        );

        // 修改备用供应商名字且未传 active_profile：绝不切走正在使用的 deepseek
        let renamed_backup = plan_save(
            &second.models,
            &ModelsInput {
                llm: Some(SectionInput {
                    profile_id: "bailian".into(),
                    name: "百炼备用改名".into(),
                    ..input(
                        "https://dashscope.aliyuncs.com/compatible-mode/v1",
                        "",
                        "qwen3.6-flash",
                    )
                }),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();
        assert_eq!(
            renamed_backup.models.llm_active.as_deref(),
            Some("deepseek")
        );
        assert_eq!(
            renamed_backup.models.llm.as_ref().unwrap().model,
            "deepseek-v4.1-flash"
        );
        assert_eq!(renamed_backup.models.llm_profiles[1].name, "百炼备用改名");

        // 显式传 active_profile 时才切换当前使用
        let activated_bailian = plan_save(
            &renamed_backup.models,
            &ModelsInput {
                llm: Some(SectionInput {
                    active_profile: "bailian".into(),
                    ..SectionInput::default()
                }),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();
        assert_eq!(
            activated_bailian.models.llm_active.as_deref(),
            Some("bailian")
        );
        assert_eq!(
            activated_bailian.models.llm.as_ref().unwrap().model,
            "qwen3.6-flash"
        );

        // status_view 返回全部条目但绝不含真实密钥
        let view = status_view(&activated_bailian.models, |secret_name| {
            matches!(
                secret_name,
                "voice.llm.profile.deepseek" | "voice.llm.profile.bailian" | "voice.llm.main"
            )
        });
        assert_eq!(view["llm"]["active_id"], "bailian");
        assert_eq!(view["llm"]["profiles"].as_array().unwrap().len(), 2);
        assert_eq!(view["llm"]["profiles"][0]["id"], "deepseek");
        assert_eq!(view["llm"]["profiles"][0]["name"], "DeepSeek 快答");
        assert_eq!(view["llm"]["profiles"][0]["key_set"], true);
        assert_eq!(view["llm"]["profiles"][1]["name"], "百炼备用改名");
        assert!(!view.to_string().contains("sk-ds"));
        assert!(!view.to_string().contains("sk-bl"));

        // 仅切换 active_profile 时保留全部已存条目并同步顶层镜像
        let switched = plan_save(
            &activated_bailian.models,
            &ModelsInput {
                llm: Some(SectionInput {
                    active_profile: "deepseek".into(),
                    ..SectionInput::default()
                }),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();
        assert_eq!(switched.models.llm_active.as_deref(), Some("deepseek"));
        assert_eq!(
            switched.models.llm.as_ref().unwrap().model,
            "deepseek-v4.1-flash"
        );
        assert_eq!(switched.models.llm_profiles.len(), 2);

        // 删除当前激活项后自动回退到剩余第一条并清除被删项密钥
        let deleted = plan_save(
            &switched.models,
            &ModelsInput {
                llm: Some(SectionInput {
                    delete_profile_id: "deepseek".into(),
                    ..SectionInput::default()
                }),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();
        assert_eq!(deleted.models.llm_profiles.len(), 1);
        assert_eq!(deleted.models.llm_active.as_deref(), Some("bailian"));
        assert_eq!(deleted.models.llm.as_ref().unwrap().model, "qwen3.6-flash");
        assert_eq!(
            deleted.profile_keys,
            vec![(Section::Llm, "deepseek".into(), KeyChange::Clear)]
        );
    }

    #[test]
    fn gpt_sovits_round_trips_prompt_text_in_status_view() {
        let plan = plan_save(
            &BuiltinModels::default(),
            &ModelsInput {
                tts: Some(SectionInput {
                    profile_id: "ncard".into(),
                    name: "N卡克隆".into(),
                    kind: crate::models::ProviderKind::GptSovits,
                    url: "http://192.168.8.60:9880".into(),
                    model: "gpt-sovits".into(),
                    voice: "voices/ref.wav".into(),
                    prompt_text: "木板放好跟我说一声".into(),
                    speed: Some(1.0),
                    ..SectionInput::default()
                }),
                ..ModelsInput::default()
            },
            &[],
        )
        .unwrap();

        let view = status_view(&plan.models, |_| false);
        assert_eq!(view["tts"]["configured"], true);
        assert_eq!(view["tts"]["kind"], "gpt_sovits");
        assert_eq!(view["tts"]["url"], "http://192.168.8.60:9880/tts");
        assert_eq!(view["tts"]["voice"], "voices/ref.wav");
        assert_eq!(view["tts"]["prompt_text"], "木板放好跟我说一声");
        assert_eq!(
            view["tts"]["profiles"][0]["prompt_text"],
            "木板放好跟我说一声"
        );
    }
}
