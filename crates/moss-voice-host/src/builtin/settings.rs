//! 设置文件与密钥读写、密钥与设置的原子提交、时间与数据库错误映射等通用小工具。

use super::*;

pub(super) fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// 字符串版本（设备登记、记忆等内部接口用）：大白话在前，脱敏后的原始错误在括号里。
pub(super) fn db_error(error: impl std::fmt::Debug) -> String {
    format!(
        "MOSS 本机设置数据库读写失败（原始信息：{}）",
        moss_voice_providers::scrub_diagnostic_text(&format!("{error:?}"))
    )
}

/// 本机数据库失败：界面只说大白话，原始错误（Debug 文本，已脱敏）放进 `detail`（2026-11-07 n68）。
pub(super) fn db_failure(error: impl std::fmt::Debug) -> CenterError {
    internal("MOSS 本机设置数据库读写失败，请重启 MOSS 再试；一直失败请导出诊断包反馈").with_detail(
        moss_voice_providers::scrub_diagnostic_text(&format!("{error:?}")),
    )
}

pub(super) fn internal(message: impl Into<String>) -> CenterError {
    CenterError::new("voice_internal", 500, message)
}

/// 密钥存 `app_secrets`、其余配置存 `settings.json`，两处无法共用一个事务：先在事务内写密钥，
/// 再写设置；设置写入失败时按原值还原密钥，不留下“已开启但缺密钥”或“密钥已换、设置未变”的
/// 半写状态（2026-10-13 审查，NV11-4）。调用方须持有数据库锁，避免校验与写入之间被并发保存改动。
pub(super) fn commit_secrets_then_settings(
    db: &laser_runtime::db::RuntimeDb,
    changes: &[(String, Option<String>)],
    save_settings: impl FnOnce() -> Result<(), CenterError>,
) -> Result<(), CenterError> {
    let previous = db
        .apply_secret_changes(changes, now())
        .map_err(db_failure)?;
    let Err(error) = save_settings() else {
        return Ok(());
    };
    if let Err(restore) = db.restore_secrets(&previous, now()) {
        return Err(
            internal(format!("{}；密钥还原也失败，请重新保存", error.message)).with_detail(
                moss_voice_providers::scrub_diagnostic_text(&format!("{restore:?}")),
            ),
        );
    }
    Err(error)
}

/// 读取指定分区某条供应商配置的密钥（持 `RuntimeDb` 锁调用）：
/// 优先读 `voice.<section>.profile.<id>`；若尚未独立落库，仅在 `active_id == Some(profile_id)` 时回退读 `voice.<section>.main`，
/// 杜绝非激活的免密钥 `default` 条目跨源偷读当前激活供应商写入 `.main` 的密钥。
pub(super) fn profile_secret_locked(
    db: &laser_runtime::db::RuntimeDb,
    section: Section,
    profile_id: &str,
    active_id: Option<&str>,
) -> Result<Option<String>, CenterError> {
    let profile_key = moss_voice::settings::builtin_profile_secret_name(section, profile_id);
    if let Some(val) = db
        .get_secret(&profile_key)
        .map_err(db_failure)?
        .filter(|v| !v.trim().is_empty())
    {
        return Ok(Some(val));
    }
    if active_id == Some(profile_id) {
        return Ok(db
            .get_secret(builtin_secret_name(section))
            .map_err(db_failure)?
            .filter(|v| !v.trim().is_empty()));
    }
    Ok(None)
}

pub(super) fn vision_profile_secret_locked(
    db: &laser_runtime::db::RuntimeDb,
    profile_id: &str,
    active_id: Option<&str>,
) -> Result<Option<String>, CenterError> {
    let profile_key = moss_voice::settings::vision_profile_secret_name(profile_id);
    if let Some(val) = db
        .get_secret(&profile_key)
        .map_err(db_failure)?
        .filter(|v| !v.trim().is_empty())
    {
        return Ok(Some(val));
    }
    if active_id == Some(profile_id) {
        return Ok(db
            .get_secret("voice.vision.main")
            .map_err(db_failure)?
            .filter(|v| !v.trim().is_empty()));
    }
    Ok(None)
}

pub(super) fn jev_profile_secret_locked(
    db: &laser_runtime::db::RuntimeDb,
    profile_id: &str,
    profile_url: &str,
    active_id: Option<&str>,
) -> Result<Option<String>, CenterError> {
    let profile_key = moss_voice::settings::jev_profile_secret_name(profile_id);
    if let Some(val) = db
        .get_secret(&profile_key)
        .map_err(db_failure)?
        .filter(|v| !v.trim().is_empty())
    {
        return Ok(Some(val));
    }
    if active_id == Some(profile_id)
        && laser_runtime::jev_feedback::CloudJevOrigin::classify(profile_url)
            .allows_legacy_global_jev_key()
    {
        return Ok(db
            .get_secret("jev_api_key")
            .map_err(db_failure)?
            .filter(|v| !v.trim().is_empty()));
    }
    Ok(None)
}

/// 在新增或切换供应商前，将旧单槽尚未迁入 `*.profile.default` 的密钥生成幂等固化变更，
/// 确保后续切换主槽镜像时原 `default` 条目的密钥绝不丢失或串号。
pub(super) fn seed_legacy_default_secrets_locked(
    db: &laser_runtime::db::RuntimeDb,
    settings: &moss_voice::VoiceSettings,
) -> Result<Vec<(String, Option<String>)>, CenterError> {
    let mut seeds = Vec::new();
    for section in Section::ALL {
        if let Some(def_prof) = settings
            .builtin_models
            .profiles(section)
            .iter()
            .find(|p| p.id == moss_voice::settings::DEFAULT_PROFILE_ID)
        {
            let edge_has_legacy_origin = section == Section::Tts
                && def_prof.provider.kind == ProviderKind::Edge
                && db
                    .get_secret("voice.tts.key_origin")
                    .map_err(db_failure)?
                    .is_some_and(|v| !v.trim().is_empty());
            if def_prof.provider.kind != ProviderKind::Edge || edge_has_legacy_origin {
                let target_key =
                    moss_voice::settings::builtin_profile_secret_name(section, &def_prof.id);
                let has_own = db
                    .get_secret(&target_key)
                    .map_err(db_failure)?
                    .is_some_and(|v| !v.trim().is_empty());
                if !has_own
                    && settings.builtin_models.active_id(section) == Some(def_prof.id.as_str())
                    && let Some(legacy) = db
                        .get_secret(builtin_secret_name(section))
                        .map_err(db_failure)?
                        .filter(|v| !v.trim().is_empty())
                {
                    seeds.push((target_key, Some(legacy)));
                }
            }
        }
    }
    if let Some(def_vis) = settings
        .builtin_vision
        .profiles
        .iter()
        .find(|p| p.id == moss_voice::settings::DEFAULT_PROFILE_ID)
    {
        let target_key = moss_voice::settings::vision_profile_secret_name(&def_vis.id);
        let has_own = db
            .get_secret(&target_key)
            .map_err(db_failure)?
            .is_some_and(|v| !v.trim().is_empty());
        if !has_own
            && settings.builtin_vision.active_profile.as_deref() == Some(def_vis.id.as_str())
            && let Some(legacy) = db
                .get_secret("voice.vision.main")
                .map_err(db_failure)?
                .filter(|v| !v.trim().is_empty())
        {
            seeds.push((target_key, Some(legacy)));
        }
    }
    let jev_default_key =
        moss_voice::settings::jev_profile_secret_name(moss_voice::settings::DEFAULT_PROFILE_ID);
    let jev_has_own = db
        .get_secret(&jev_default_key)
        .map_err(db_failure)?
        .is_some_and(|v| !v.trim().is_empty());
    let jev_default_eligible = (settings.builtin_jev.profiles.is_empty()
        || settings.builtin_jev.active_profile.as_deref()
            == Some(moss_voice::settings::DEFAULT_PROFILE_ID))
        && settings
            .builtin_jev
            .profiles
            .iter()
            .find(|p| p.id == moss_voice::settings::DEFAULT_PROFILE_ID)
            .is_none_or(|p| {
                laser_runtime::jev_feedback::CloudJevOrigin::classify(&p.url)
                    .allows_legacy_global_jev_key()
            });
    if !jev_has_own
        && jev_default_eligible
        && let Some(legacy) = db
            .get_secret("jev_api_key")
            .map_err(db_failure)?
            .filter(|v| !v.trim().is_empty())
    {
        seeds.push((jev_default_key, Some(legacy)));
    }
    Ok(seeds)
}

/// 组装 Jev 云端配置列表与当前激活项（若尚无显式 `builtin_jev.profiles` 但旧 `jev_api_key` 已配置，自动合成 `default` 项）。
pub(super) fn effective_jev_cloud_profiles(
    settings: &moss_voice::VoiceSettings,
    legacy_jev_key_set: bool,
) -> (Vec<moss_voice::settings::JevCloudProfile>, Option<String>) {
    if !settings.builtin_jev.profiles.is_empty() {
        let mut cloned = settings.builtin_jev.clone();
        cloned.sync_profiles();
        return (cloned.profiles, cloned.active_profile);
    }
    if legacy_jev_key_set {
        let raw_model = settings.builtin_local.jev_model.trim();
        let model = if raw_model.is_empty() || moss_voice::settings::is_local_jev_model(raw_model) {
            moss_voice::settings::default_jev_model()
        } else {
            raw_model.to_owned()
        };
        let default_id = moss_voice::settings::DEFAULT_PROFILE_ID.to_owned();
        return (
            vec![moss_voice::settings::JevCloudProfile {
                id: default_id.clone(),
                name: String::new(),
                url: moss_voice::models::DEFAULT_JEV_DECISIONS_URL.to_owned(),
                model,
            }],
            Some(default_id),
        );
    }
    (Vec::new(), None)
}

/// 在已持有 `RuntimeDb` 锁的同一临界区内解析当前激活 Jev 的规范化决策地址与可用凭据：
/// - 若当前激活的 `JevCloudProfile` 存有独立密钥（或激活的官方 OpenRouter 回退 `jev_api_key`），优先返回；
/// - 未设时仅当目标 Jev 地址为官方 `https://openrouter.ai:443`（或与某条已存 OpenAI 兼容 LLM 严格同源）时才允许回退读取对应 LLM 密钥，杜绝把其他服务商密钥跨源发往不匹配端点。
pub(super) fn resolve_jev_endpoint_and_secret_locked(
    db: &laser_runtime::db::RuntimeDb,
    settings_file: &std::path::Path,
) -> Result<(String, Option<String>, bool), CenterError> {
    let settings = moss_voice::settings::load(settings_file);
    let legacy_jev_set = db
        .get_secret("jev_api_key")
        .map_err(db_failure)?
        .is_some_and(|v| !v.trim().is_empty());
    let (jev_profiles, active_jev_id) = effective_jev_cloud_profiles(&settings, legacy_jev_set);
    let active_jev = active_jev_id
        .as_deref()
        .and_then(|aid| jev_profiles.iter().find(|p| p.id == aid));
    let raw_target_url = active_jev
        .map(|p| p.url.as_str())
        .unwrap_or(moss_voice::models::DEFAULT_JEV_DECISIONS_URL);
    let Ok(target_url) = moss_voice::models::normalize_jev_decisions_url(raw_target_url) else {
        return Ok((String::new(), None, false));
    };
    if let Some(prof) = active_jev
        && let Some(own) =
            jev_profile_secret_locked(db, &prof.id, &target_url, active_jev_id.as_deref())?
    {
        return Ok((target_url, Some(own), true));
    }
    let target_origin = laser_runtime::jev_feedback::CloudJevOrigin::classify(&target_url);
    if target_origin.is_typesafe() {
        // TypeSafe 官方直连严禁复用 OpenRouter jev_api_key 或任何大模型密钥
        return Ok((target_url, None, false));
    }
    let is_official_or = target_origin.is_openrouter();
    if is_official_or
        && active_jev.is_none()
        && let Some(own) = db
            .get_secret("jev_api_key")
            .map_err(db_failure)?
            .filter(|v| !v.trim().is_empty())
    {
        return Ok((target_url, Some(own), true));
    }
    let target_models_url = moss_voice::models::jev_models_list_url(&target_url);
    let llm_active_id = settings.builtin_models.active_id(Section::Llm);
    for prof in settings.builtin_models.profiles(Section::Llm) {
        if prof.provider.kind != ProviderKind::Openai {
            continue;
        }
        let origin_ok = if is_official_or {
            laser_runtime::jev_feedback::CloudJevOrigin::classify(&prof.provider.url)
                .is_openrouter()
        } else {
            !target_models_url.is_empty()
                && moss_voice::models::models_list_url(&prof.provider.url) == target_models_url
        };
        if origin_ok
            && let Some(peer) = profile_secret_locked(db, Section::Llm, &prof.id, llm_active_id)?
        {
            return Ok((target_url, Some(peer), false));
        }
    }
    Ok((target_url, None, false))
}

#[cfg(test)]
pub(super) fn resolve_openrouter_jev_secret_locked(
    db: &laser_runtime::db::RuntimeDb,
    settings_file: &std::path::Path,
) -> Result<(Option<String>, bool), CenterError> {
    let (_, secret, own) = resolve_jev_endpoint_and_secret_locked(db, settings_file)?;
    Ok((secret, own))
}

impl BuiltinVoice {
    pub(super) fn hotwords(&self, local: &BuiltinLocal) -> Vec<String> {
        let materials: Vec<String> = self
            .host
            .db
            .lock()
            .ok()
            .and_then(|db| db.export_material_library().ok())
            .map(|library| library.materials.into_keys().collect())
            .unwrap_or_default();
        moss_voice::settings::effective_hotwords(&local.custom_hotwords, &materials)
    }
    pub(super) fn settings_file(&self) -> std::path::PathBuf {
        self.host.runtime_root.path.join("settings.json")
    }

    pub(super) fn settings(&self) -> moss_voice::VoiceSettings {
        moss_voice::settings::load(&self.settings_file())
    }

    pub(super) fn secret(&self, section: Section) -> Result<Option<String>, CenterError> {
        let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
        db.get_secret(builtin_secret_name(section))
            .map_err(db_failure)
    }
}

#[cfg(test)]
mod commit_tests {
    use super::{CenterError, commit_secrets_then_settings};
    use laser_runtime::db::RuntimeDb;

    #[test]
    fn settings_failure_restores_secrets() {
        let db = RuntimeDb::open_memory().unwrap();
        db.set_secret("voice.plugin.weather", "old", 1.).unwrap();
        let changes = vec![
            ("voice.plugin.weather".to_owned(), None),
            ("voice.plugin.rag".to_owned(), Some("new-rag".to_owned())),
        ];
        let error = commit_secrets_then_settings(&db, &changes, || {
            Err(CenterError::new(
                "plugin_settings_failed",
                500,
                "插件配置保存失败",
            ))
        })
        .unwrap_err();
        assert_eq!(error.code, "plugin_settings_failed");
        assert_eq!(
            db.get_secret("voice.plugin.weather").unwrap().as_deref(),
            Some("old")
        );
        assert_eq!(db.get_secret("voice.plugin.rag").unwrap(), None);
    }

    #[test]
    fn settings_success_keeps_new_secrets() {
        let db = RuntimeDb::open_memory().unwrap();
        let changes = vec![("voice.vision.main".to_owned(), Some("key".to_owned()))];
        let mut saved = false;
        commit_secrets_then_settings(&db, &changes, || {
            saved = true;
            Ok(())
        })
        .unwrap();
        assert!(saved);
        assert_eq!(
            db.get_secret("voice.vision.main").unwrap().as_deref(),
            Some("key")
        );
    }

    #[test]
    fn switching_llm_away_from_openrouter_never_exposes_new_provider_key_to_jev_reader() {
        use super::{builtin_secret_name, resolve_openrouter_jev_secret_locked};
        use moss_voice::models::{ProviderKind, Section};
        use moss_voice::settings::{BuiltinProvider, VoiceSettings};
        use std::sync::{Arc, Mutex};

        let dir = tempfile::tempdir().unwrap();
        let settings_file = dir.path().join("settings.json");
        let db = Arc::new(Mutex::new(RuntimeDb::open_memory().unwrap()));

        let mut initial = VoiceSettings::default();
        initial.builtin_models.llm = Some(BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://openrouter.ai/api/v1".into(),
            model: "openai/gpt-4o-mini".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        });
        {
            let guard = db.lock().unwrap();
            commit_secrets_then_settings(
                &guard,
                &[(
                    builtin_secret_name(Section::Llm).to_owned(),
                    Some("sk-or-v1-initial".into()),
                )],
                || {
                    moss_voice::settings::save(&settings_file, &initial)
                        .map_err(|m| CenterError::new("err", 500, m))
                },
            )
            .unwrap();
        }

        // 模拟运行中语音服务持有的动态 SecretReader（不缓存旧布尔值）
        let reader_db = db.clone();
        let reader_file = settings_file.clone();
        let reader = move || {
            let guard = reader_db.lock().ok()?;
            resolve_openrouter_jev_secret_locked(&guard, &reader_file)
                .ok()
                .and_then(|(secret, _)| secret)
        };
        assert_eq!(reader().as_deref(), Some("sk-or-v1-initial"));

        // 用户将大模型切到其他服务商并换上新密钥：旧服务尚未停机期间调用 reader 也绝不读出新服务商密钥
        let mut switched = initial.clone();
        switched.builtin_models.llm = Some(BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://api.deepseek.com/v1".into(),
            model: "deepseek-chat".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        });
        {
            let guard = db.lock().unwrap();
            commit_secrets_then_settings(
                &guard,
                &[(
                    builtin_secret_name(Section::Llm).to_owned(),
                    Some("sk-deepseek-private".into()),
                )],
                || {
                    moss_voice::settings::save(&settings_file, &switched)
                        .map_err(|m| CenterError::new("err", 500, m))
                },
            )
            .unwrap();
        }
        assert_eq!(
            reader(),
            None,
            "切换非 OpenRouter 大模型后绝不能把新服务商密钥暴露给 Jev"
        );
    }

    #[test]
    fn typesafe_jev_never_reuses_openrouter_or_llm_keys_and_openrouter_never_reads_typesafe_key() {
        use super::{builtin_secret_name, resolve_jev_endpoint_and_secret_locked};
        use moss_voice::models::{ProviderKind, Section};
        use moss_voice::settings::{BuiltinProvider, JevCloudProfile, VoiceSettings};

        let dir = tempfile::tempdir().unwrap();
        let settings_file = dir.path().join("settings.json");
        let db = RuntimeDb::open_memory().unwrap();

        let mut settings = VoiceSettings::default();
        settings.builtin_models.llm = Some(BuiltinProvider {
            kind: ProviderKind::Openai,
            url: "https://openrouter.ai/api/v1".into(),
            model: "openai/gpt-4o-mini".into(),
            voice: String::new(),
            prompt_text: String::new(),
            speed: 1.0,
        });
        settings.builtin_jev.profiles = vec![
            JevCloudProfile {
                id: "ts".into(),
                name: "TypeSafe".into(),
                url: laser_contracts::TYPESAFE_SYSTEMONE_URL.into(),
                model: laser_contracts::DEFAULT_TYPESAFE_JEV_MODEL.into(),
            },
            JevCloudProfile {
                id: "or".into(),
                name: "OpenRouter".into(),
                url: moss_voice::models::DEFAULT_JEV_DECISIONS_URL.into(),
                model: "typesafe/jev-1.14".into(),
            },
        ];
        settings.builtin_jev.active_profile = Some("ts".into());
        commit_secrets_then_settings(
            &db,
            &[
                (
                    builtin_secret_name(Section::Llm).to_owned(),
                    Some("sk-or-llm-secret".into()),
                ),
                ("jev_api_key".to_owned(), Some("sk-or-legacy-secret".into())),
                (
                    moss_voice::settings::jev_profile_secret_name("or"),
                    Some("sk-or-jev-secret".into()),
                ),
            ],
            || {
                moss_voice::settings::save(&settings_file, &settings)
                    .map_err(|m| CenterError::new("err", 500, m))
            },
        )
        .unwrap();

        // 1) TypeSafe 条目缺自有密钥时绝不读取 OpenRouter jev_api_key / or 条目 / OpenRouter LLM 密钥
        let (url, secret, own) =
            resolve_jev_endpoint_and_secret_locked(&db, &settings_file).unwrap();
        assert_eq!(url, laser_contracts::TYPESAFE_SYSTEMONE_URL);
        assert_eq!(secret, None);
        assert!(!own);

        // 2) 写入 TypeSafe 自有密钥后仅返回 TypeSafe 自有密钥
        db.set_secret(
            &moss_voice::settings::jev_profile_secret_name("ts"),
            "ts-own-secret",
            2.0,
        )
        .unwrap();
        let (url2, secret2, own2) =
            resolve_jev_endpoint_and_secret_locked(&db, &settings_file).unwrap();
        assert_eq!(url2, laser_contracts::TYPESAFE_SYSTEMONE_URL);
        assert_eq!(secret2.as_deref(), Some("ts-own-secret"));
        assert!(own2);

        // 3) 切回 OpenRouter 且清空 OpenRouter 全部密钥后，绝不偷读 TypeSafe 密钥
        settings.builtin_jev.active_profile = Some("or".into());
        commit_secrets_then_settings(
            &db,
            &[
                (builtin_secret_name(Section::Llm).to_owned(), None),
                ("jev_api_key".to_owned(), None),
                (moss_voice::settings::jev_profile_secret_name("or"), None),
            ],
            || {
                moss_voice::settings::save(&settings_file, &settings)
                    .map_err(|m| CenterError::new("err", 500, m))
            },
        )
        .unwrap();
        let (url3, secret3, _) =
            resolve_jev_endpoint_and_secret_locked(&db, &settings_file).unwrap();
        assert_eq!(url3, moss_voice::models::DEFAULT_JEV_DECISIONS_URL);
        assert_eq!(secret3, None);
    }
}
