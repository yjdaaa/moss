//! 说话角色存储、信息服务插件宿主与插件设置。

use super::*;

/// n59 当前说话角色的组成：内置 / 自建角色、共用的工坊补充背景。
pub(super) fn persona_config(local: &BuiltinLocal) -> PersonaConfig {
    PersonaConfig {
        active: local.persona_style.clone(),
        background: local.persona_prompt.clone(),
        custom: local
            .custom_personas
            .iter()
            .map(|c| CustomRole {
                id: c.id.clone(),
                name: c.name.clone(),
                prompt: c.prompt.clone(),
            })
            .collect(),
        risk_notes: local.persona_risk_notes,
    }
}

/// 语音切换角色时写入设置（只改 `persona_style`，不重启服务）。核对与更新运行中的角色都在设置写入锁内，
/// 与界面保存（`local_save`）排成同一顺序。
pub(super) struct DesktopPersonaStore {
    pub(super) settings_file: std::path::PathBuf,
}
impl PersonaStore for DesktopPersonaStore {
    fn save_active(&self, id: &str, apply: &mut dyn FnMut(PersonaConfig)) -> Result<(), String> {
        self.save_active_if(id, &|| true, apply)
    }

    fn save_active_if(
        &self,
        id: &str,
        allowed: &dyn Fn() -> bool,
        apply: &mut dyn FnMut(PersonaConfig),
    ) -> Result<(), String> {
        let mut touched = false;
        let result = moss_voice::settings::update_voice(&self.settings_file, |settings| {
            // 持设置写锁后再次复核设备授权，防止撤销后的滞后阻塞任务改写全局角色
            if !allowed() {
                return Err("语音设备授权已失效，未修改角色".into());
            }
            let local = &mut settings.builtin_local;
            touched = true;
            match moss_voice::settings::validate_active_persona(id, &local.custom_personas) {
                Ok(active) => {
                    local.persona_style = active;
                    apply(persona_config(local));
                    Ok(())
                }
                Err(message) => {
                    // The role is gone from the file (e.g. just deleted); re-sync the running role to it.
                    apply(persona_config(local));
                    Err(message)
                }
            }
        });
        if result.is_err() && touched {
            // The file write failed after the running role changed; follow the file again.
            apply(persona_config(
                &moss_voice::settings::load(&self.settings_file).builtin_local,
            ));
        }
        result
    }
}

pub(super) struct DesktopInfoHost {
    pub(super) host: Arc<laser_host::HostApplication>,
}
impl PluginHost for DesktopInfoHost {
    fn config(&self) -> Value {
        let path = self.host.runtime_root.path.join("settings.json");
        serde_json::to_value(moss_voice::settings::load(&path).builtin_plugins)
            .unwrap_or(Value::Null)
    }
    fn secret(&self, kind: &str) -> Option<String> {
        let name = match kind {
            "weather" => "voice.plugin.weather",
            "search" => "voice.plugin.search",
            "metaso" => "voice.plugin.metaso",
            "exa" => "voice.plugin.exa",
            "keenable" => "voice.plugin.keenable",
            "rag" => "voice.plugin.rag",
            _ => return None,
        };
        self.host
            .db
            .lock()
            .ok()
            .and_then(|db| db.get_secret(name).ok().flatten())
            .filter(|s| !s.is_empty())
    }
    fn permitted(&self, ctx: &ToolContext) -> bool {
        self.host
            .api_service
            .voice_session_allowed(&ctx.device_id, &ctx.session_id)
    }
}

impl BuiltinVoice {
    pub fn plugins_status(&self) -> Value {
        let full = self.settings();
        let settings = full.builtin_plugins.clone();
        let colab = self.active_colab(&full).ok().flatten();
        let llm_native_search = match colab.as_ref() {
            Some((c, _)) => {
                // Colab 不带原生联网；8 秒无输出切到的备用大模型若自带联网，那一轮会联网（n211 / Phase 4 兼容统一账本）
                let fallback = self
                    .resolve_voice_llm(Some(&(c.clone(), String::new())))
                    .ok()
                    .flatten()
                    .and_then(|resolved| resolved.fallback)
                    .and_then(|(fb_url, _, fb_model)| {
                        let vendor = moss_voice_providers::openai::web_search_vendor_label(
                            &fb_url, &fb_model,
                        )?;
                        (!moss_voice_providers::openai::is_web_search_marked_unsupported(
                            &fb_url, &fb_model,
                        ))
                        .then(|| serde_json::json!({ "vendor": vendor, "model": fb_model }))
                    });
                serde_json::json!({
                    "configured": true,
                    "supported": false,
                    "vendor": Value::Null,
                    "model": format!("Colab · {}", c.llm_model),
                    "unsupported_observed": false,
                    "fallback_search": fallback,
                })
            }
            None => match self.resolve_voice_llm(None).ok().flatten() {
                Some(resolved) => {
                    let vendor = moss_voice_providers::openai::web_search_vendor_label(
                        &resolved.url,
                        &resolved.model,
                    );
                    let unsupported_observed =
                        moss_voice_providers::openai::is_web_search_marked_unsupported(
                            &resolved.url,
                            &resolved.model,
                        );
                    let fallback_search = resolved.fallback.and_then(|(fb_url, _, fb_model)| {
                        let fb_vendor = moss_voice_providers::openai::web_search_vendor_label(
                            &fb_url, &fb_model,
                        )?;
                        (!moss_voice_providers::openai::is_web_search_marked_unsupported(
                            &fb_url, &fb_model,
                        ))
                        .then(|| serde_json::json!({ "vendor": fb_vendor, "model": fb_model }))
                    });
                    serde_json::json!({
                        "configured": true,
                        "supported": vendor.is_some() && !unsupported_observed,
                        "vendor": vendor,
                        "model": resolved.model,
                        "unsupported_observed": unsupported_observed,
                        "fallback_search": fallback_search,
                    })
                }
                None => serde_json::json!({
                    "configured": false,
                    "supported": false,
                    "vendor": Value::Null,
                    "model": "",
                    "unsupported_observed": false,
                }),
            },
        };
        let mut keys = serde_json::Map::new();
        for kind in ["weather", "search", "metaso", "exa", "keenable", "rag"] {
            let name = format!("voice.plugin.{kind}");
            let found = self
                .host
                .db
                .lock()
                .ok()
                .and_then(|db| db.get_secret(&name).ok().flatten())
                .is_some_and(|value| !value.is_empty());
            keys.insert(kind.into(), Value::Bool(found));
        }
        let system_utc_offset_minutes = moss_voice_server::local_utc_offset_minutes();
        serde_json::json!({
            "settings": settings,
            "keys": keys,
            "system_utc_offset_minutes": system_utc_offset_minutes,
            "llm_native_search": llm_native_search,
        })
    }

    pub fn plugins_save(&self, input: &Value) -> Result<Value, CenterError> {
        use moss_voice::settings::{BuiltinPlugins, SearchProvider};
        use moss_voice_server::plugins::http;
        let invalid = |message: &str| CenterError::new("plugin_config_invalid", 400, message);
        let config: BuiltinPlugins =
            serde_json::from_value(input.get("settings").cloned().unwrap_or(Value::Null))
                .map_err(|_| invalid("信息插件配置格式不正确"))?;
        if !["api_key", "bearer"].contains(&config.weather_auth.as_str()) {
            return Err(invalid("天气认证方式必须为 API Key 或 Bearer"));
        }
        if config.weather_enabled {
            http::validate_endpoint(&config.weather_host, false)
                .map_err(|_| invalid("天气服务地址必须是合法 HTTPS 地址"))?;
            let lat = config
                .weather_latitude
                .ok_or_else(|| invalid("请设置天气地点纬度"))?;
            let lon = config
                .weather_longitude
                .ok_or_else(|| invalid("请设置天气地点经度"))?;
            if !lat.is_finite()
                || !(-90.0..=90.0).contains(&lat)
                || !lon.is_finite()
                || !(-180.0..=180.0).contains(&lon)
            {
                return Err(invalid("纬度经度不在允许范围"));
            }
        }
        if !(-720..=840).contains(&config.lunar_utc_offset_minutes) {
            return Err(invalid("农历时区偏移无效"));
        }
        if config.news_sources.len() > 10 {
            return Err(invalid("RSS 来源最多 10 个"));
        }
        let mut unique = std::collections::HashSet::new();
        for source in &config.news_sources {
            if source.id.is_empty()
                || source.id.len() > 40
                || !source
                    .id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                || !unique.insert(source.id.clone())
            {
                return Err(invalid(
                    "RSS 来源编号必须唯一且仅含字母、数字、短横线和下划线",
                ));
            }
            let is_newsnow = matches!(source.kind, moss_voice::settings::NewsSourceKind::Newsnow);
            let url = http::validate_endpoint(&source.url, is_newsnow).map_err(|_| {
                invalid("RSS 必须使用 HTTPS；NewsNow 可使用明确配置的本机/LAN 地址")
            })?;
            if url.query().is_some() {
                return Err(invalid(
                    "新闻源地址不得包含查询参数，避免将密钥写入普通配置",
                ));
            }
            if matches!(source.kind, moss_voice::settings::NewsSourceKind::Newsnow)
                && (source.source_id.is_empty()
                    || source.source_id.len() > 80
                    || !source
                        .source_id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            {
                return Err(invalid("NewsNow 来源 ID 必须为字母、数字、短横线或下划线"));
            }
        }
        if config.news_enabled && config.news_sources.is_empty() {
            return Err(invalid("开启新闻插件前必须添加 RSS 来源"));
        }
        if config.search_enabled {
            let host = match config.search_provider {
                SearchProvider::Tavily => config.search_host.as_str(),
                SearchProvider::Metaso => config.metaso_host.as_str(),
                SearchProvider::Exa => moss_voice_server::plugins::exa::OFFICIAL_HOST,
                SearchProvider::Keenable => moss_voice_server::plugins::keenable::OFFICIAL_HOST,
            };
            http::validate_endpoint(host, false)
                .map_err(|_| invalid("联网搜索必须使用 HTTPS 服务地址"))?;
        }
        if config.rag_enabled {
            http::validate_endpoint(&config.rag_host, true)
                .map_err(|_| invalid("RAGFlow 服务地址必须为 HTTPS 或明确的本机/LAN 地址"))?;
            if config.rag_dataset_ids.is_empty()
                || config.rag_dataset_ids.len() > 20
                || config
                    .rag_dataset_ids
                    .iter()
                    .any(|id| id.trim().is_empty() || id.len() > 128)
            {
                return Err(invalid("RAGFlow 数据集白名单格式不正确"));
            }
        }

        // Keep/Set/Clear: missing key input means keep; no returned secret.
        let keys = &input["keys"];
        let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
        let mut operations = Vec::<(String, Option<String>)>::new();
        let searches_with = |provider| config.search_enabled && config.search_provider == provider;
        for (kind, enabled) in [
            ("weather", config.weather_enabled),
            ("search", searches_with(SearchProvider::Tavily)),
            ("metaso", searches_with(SearchProvider::Metaso)),
            ("exa", searches_with(SearchProvider::Exa)),
            ("keenable", searches_with(SearchProvider::Keenable)),
            ("rag", config.rag_enabled),
        ] {
            let name = format!("voice.plugin.{kind}");
            let command = keys[kind]["action"].as_str().unwrap_or("keep");
            let existing = db
                .get_secret(&name)
                .map_err(db_failure)?
                .is_some_and(|k| !k.is_empty());
            let available = match command {
                "keep" => existing,
                "set" => {
                    let value = keys[kind]["value"].as_str().unwrap_or("");
                    if value.trim().is_empty() || value.len() > 4096 {
                        return Err(invalid("API 密钥格式不正确（不能空或超过4096字节）"));
                    }
                    operations.push((name, Some(value.to_owned())));
                    true
                }
                "clear" => {
                    operations.push((name, None));
                    false
                }
                _ => return Err(invalid("API 密钥操作必须为 keep/set/clear")),
            };
            if enabled && !available {
                return Err(invalid("开启需要 API 密钥的插件前必须设置密钥"));
            }
        }

        // 持锁到提交完成：校验时看到的密钥状态不会被并发保存改掉
        commit_secrets_then_settings(&db, &operations, || {
            moss_voice::settings::update_voice(&self.settings_file(), |settings| {
                settings.builtin_plugins = config.clone();
                Ok(())
            })
            .map_err(|_| CenterError::new("plugin_settings_failed", 500, "插件配置保存失败"))
        })?;
        self.llm_web_search_enabled
            .store(config.llm_web_search, std::sync::atomic::Ordering::Release);
        drop(db);
        Ok(self.plugins_status())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily, SlotExtras};
    use std::sync::atomic::Ordering;

    #[test]
    fn switching_search_provider_keeps_every_saved_key() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host.clone())).0.unwrap();
        let mut settings = builtin.plugins_status()["settings"].clone();
        assert_eq!(settings["search_provider"], "tavily", "默认仍是 Tavily");
        settings["search_enabled"] = Value::Bool(true);
        let secret = |kind: &str| {
            let db = host.db.lock().unwrap();
            db.get_secret(&format!("voice.plugin.{kind}")).unwrap()
        };
        let providers = [
            ("tavily", "search"),
            ("metaso", "metaso"),
            ("exa", "exa"),
            ("keenable", "keenable"),
        ];
        for (index, (provider, kind)) in providers.into_iter().enumerate() {
            settings["search_provider"] = provider.into();
            let error = builtin
                .plugins_save(&serde_json::json!({"settings": settings, "keys": {}}))
                .unwrap_err();
            assert_eq!(error.status, 400, "{provider} 没有自己的密钥时不能开启");
            let saved = builtin
                .plugins_save(&serde_json::json!({
                    "settings": settings,
                    "keys": {kind: {"action": "set", "value": format!("fixture-{kind}")}},
                }))
                .unwrap();
            assert_eq!(saved["settings"]["search_provider"], provider);
            assert!(!saved.to_string().contains("fixture-"), "状态不回显密钥");
            for (_, earlier) in &providers[..=index] {
                assert_eq!(saved["keys"][*earlier], true);
                assert_eq!(secret(earlier), Some(format!("fixture-{earlier}")));
            }
        }
        // 切回 Tavily 不用重填
        settings["search_provider"] = "tavily".into();
        builtin
            .plugins_save(&serde_json::json!({"settings": settings, "keys": {}}))
            .unwrap();
        let info = DesktopInfoHost { host: host.clone() };
        assert_eq!(info.secret("search").as_deref(), Some("fixture-search"));
        assert_eq!(info.secret("exa").as_deref(), Some("fixture-exa"));
        assert_eq!(info.secret("keenable").as_deref(), Some("fixture-keenable"));
    }

    #[test]
    fn plugins_status_reports_native_llm_search_support_and_hot_toggles_gate_without_leaking_url() {
        let temp = tempfile::tempdir().unwrap();
        let settings_path = temp.path().join("settings.json");
        let secret_url = "https://dashscope.aliyuncs.com/compatible-mode/v1";

        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let (p_ds, scope_ds, _) = super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceLlm,
            ProviderProtocolFamily::DashScope,
            secret_url,
            Some("sk-ds-search"),
            "qwen-plus",
            SlotExtras::default(),
        );
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceAsr,
            ProviderProtocolFamily::LocalGateway,
            "http://127.0.0.1:9/v1",
            None,
            "whisper-1",
            SlotExtras::default(),
        );
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceTts,
            ProviderProtocolFamily::EdgeTts,
            ProviderProtocolFamily::EdgeTts.default_base_url(),
            None,
            "edge-tts",
            SlotExtras {
                voice: Some("zh-CN-XiaoxiaoNeural".into()),
                ..Default::default()
            },
        );
        let builtin = init(Some(host.clone())).0.unwrap();
        assert!(!builtin.llm_web_search_enabled.load(Ordering::Acquire));

        let initial = builtin.plugins_status();
        assert_eq!(initial["settings"]["llm_web_search"], false);
        assert_eq!(initial["llm_native_search"]["configured"], true);
        assert_eq!(initial["llm_native_search"]["supported"], true);
        assert_eq!(initial["llm_native_search"]["vendor"], "阿里云百炼 / 千问");
        assert_eq!(initial["llm_native_search"]["model"], "qwen-plus");
        assert!(
            !initial.to_string().contains("dashscope.aliyuncs.com"),
            "plugins_status 不得暴露原始模型地址"
        );

        let mut next_settings = initial["settings"].clone();
        next_settings["llm_web_search"] = Value::Bool(true);
        let saved = builtin
            .plugins_save(&serde_json::json!({
                "settings": next_settings,
                "keys": {},
            }))
            .unwrap();
        assert_eq!(saved["settings"]["llm_web_search"], true);
        assert!(builtin.llm_web_search_enabled.load(Ordering::Acquire));

        // 模拟并发场景：磁盘旧快照曾为 true，用户在启动编排期间保存关闭为 false 后，构建 conversation 不得把开关反写回 true
        next_settings["llm_web_search"] = Value::Bool(false);
        let saved_off = builtin
            .plugins_save(&serde_json::json!({
                "settings": next_settings,
                "keys": {},
            }))
            .unwrap();
        assert_eq!(saved_off["settings"]["llm_web_search"], false);
        assert!(!builtin.llm_web_search_enabled.load(Ordering::Acquire));
        moss_voice::settings::update_voice(&settings_path, |s| {
            s.builtin_plugins.llm_web_search = true;
            Ok(())
        })
        .unwrap();
        let mut local = super::conversation::LocalParts::default();
        let timers = Arc::new(moss_voice_server::TimerStore::new());
        let _ = builtin
            .conversation(
                &mut local,
                &moss_voice::settings::BuiltinLocal::default(),
                None,
                timers,
            )
            .unwrap();
        assert!(
            !builtin.llm_web_search_enabled.load(Ordering::Acquire),
            "启动路径不得从磁盘覆盖运行期刚关闭的 llm_web_search_enabled"
        );

        // 切为不支持原生联网的 DeepSeek 官方 API 时，supported 置为 false
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceLlm,
            ProviderProtocolFamily::OpenAiCompat,
            "https://api.deepseek.com/v1",
            Some("sk-ds-deepseek"),
            "deepseek-chat",
            SlotExtras::default(),
        );
        let deepseek_status = builtin.plugins_status();
        assert_eq!(deepseek_status["llm_native_search"]["configured"], true);
        assert_eq!(deepseek_status["llm_native_search"]["supported"], false);
        assert!(deepseek_status["llm_native_search"]["vendor"].is_null());
        assert_eq!(
            deepseek_status["llm_native_search"]["model"],
            "deepseek-chat"
        );

        // Colab 接管时如实说明：Colab 不联网，备用云端大模型已绑定且自带联网才写 fallback_search（n211）
        super::super::registry_bridge::test_unbind_registry_slot(&host, ModelSlotKind::VoiceLlm);
        moss_voice::settings::update_voice(&settings_path, |s| {
            s.builtin_colab.enabled = true;
            s.builtin_colab.url = "https://colab-tunnel.example.com/v1".into();
            Ok(())
        })
        .unwrap();
        {
            let db = builtin.host.db.lock().unwrap();
            db.set_secret(moss_voice::colab::COLAB_SECRET_NAME, "colab-key", 1.0)
                .unwrap();
        }
        let colab_unbound = builtin.plugins_status();
        assert_eq!(colab_unbound["llm_native_search"]["supported"], false);
        assert!(
            colab_unbound["llm_native_search"]["fallback_search"].is_null(),
            "备用云端槽位未绑定时不会接手"
        );
        super::super::registry_bridge::test_bind_registry_slot(
            &host,
            ModelSlotKind::VoiceLlm,
            &p_ds,
            "qwen-plus",
            scope_ds,
            SlotExtras::default(),
        );
        let colab = builtin.plugins_status();
        assert_eq!(colab["llm_native_search"]["supported"], false);
        assert_eq!(
            colab["llm_native_search"]["fallback_search"]["vendor"],
            "阿里云百炼 / 千问"
        );
        assert_eq!(
            colab["llm_native_search"]["fallback_search"]["model"],
            "qwen-plus"
        );
        assert!(!colab.to_string().contains("dashscope.aliyuncs.com"));
    }
}
