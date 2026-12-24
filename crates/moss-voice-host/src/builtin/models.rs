//! 本地模型配置保存、下载/取消/删除、本地克隆参考录音管理与千问百炼账本声音复刻。

use super::*;

struct VerifiedDashscopeCloneTarget {
    customization_url: String,
    tts_url: Option<String>,
    api_key: String,
}

impl BuiltinVoice {
    /// 保存本地模型开关、音色、语速与镜像；运行中则重启服务以生效。
    pub fn local_save(&self, patch: &Value) -> Result<Value, CenterError> {
        let invalid = |message: &str| CenterError::new("voice_settings_invalid", 400, message);
        // 核对字段只能和来源切换一起出现。格式不对或夹了别的字段时，后面的 Colab、保留时长、人设都还没跑。
        let expected_bindings = match patch.get("expected_slot_bindings") {
            Some(raw) => {
                let obj = patch.as_object().ok_or_else(|| invalid("设置须为对象"))?;
                if obj.keys().any(|key| !local_source_switch_key(key)) {
                    return Err(invalid("核对绑定只能和切换来源一起保存"));
                }
                Some(
                    parse_expected_slot_bindings(raw, LOCAL_SOURCE_SWITCH_SLOTS)
                        .map_err(|message| invalid(&message))?,
                )
            }
            None => None,
        };
        if let Some(cli_action) = patch.get("colab_cli") {
            self.handle_colab_cli_action(cli_action)?;
            let only_cli = patch
                .as_object()
                .is_some_and(|obj| obj.keys().all(|k| k == "colab_cli"));
            if only_cli {
                let mut status = self.status();
                status["restarted"] = Value::Bool(false);
                status["hot_applied"] = Value::Bool(false);
                return Ok(status);
            }
        }
        let debug_inject_patch = match patch.get("debug_text_inject_enabled") {
            Some(v) => Some(
                v.as_bool()
                    .ok_or_else(|| invalid("本机 AI 调试注入开关取值不正确"))?,
            ),
            None => None,
        };
        if let Some(enabled) = debug_inject_patch {
            self.set_debug_text_inject_enabled(enabled)?;
            let only_debug_inject = patch
                .as_object()
                .is_some_and(|obj| obj.keys().all(|k| k == "debug_text_inject_enabled"));
            if only_debug_inject {
                let mut status = self.status();
                status["restarted"] = Value::Bool(false);
                status["hot_applied"] = Value::Bool(true);
                return Ok(status);
            }
        }
        // n213 保留时长：永久 / 365 / 90 / 30 天，对话记录与过程记录共用；改短会删数据，须带 `chat_log_retention_confirmed`
        if let Some(raw) = patch.get("chat_log_retention_days") {
            let days = raw.as_i64().ok_or_else(|| invalid("保留时长取值不正确"))?;
            let confirmed = patch
                .get("chat_log_retention_confirmed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            self.apply_chat_log_retention(days, confirmed)?;
            let only_retention = patch.as_object().is_some_and(|obj| {
                obj.keys().all(|k| {
                    matches!(
                        k.as_str(),
                        "chat_log_retention_days" | "chat_log_retention_confirmed"
                    )
                })
            });
            if only_retention {
                let mut status = self.status();
                status["restarted"] = Value::Bool(false);
                status["hot_applied"] = Value::Bool(true);
                return Ok(status);
            }
        }
        let debug_enable_patch = match patch
            .get("chat_log_enabled")
            .or_else(|| patch.get("debug_trace_enabled"))
        {
            Some(v) => Some(
                v.as_bool()
                    .ok_or_else(|| invalid("对话记录开关取值不正确"))?,
            ),
            None => None,
        };
        let clear_debug_patch = match patch.get("clear_debug_traces") {
            Some(v) => Some(
                v.as_bool()
                    .ok_or_else(|| invalid("清空对话记录取值不正确"))?,
            ),
            None => None,
        };
        if debug_enable_patch.is_some() || clear_debug_patch.is_some() {
            let server_guard = self
                .server
                .lock()
                .map_err(|_| internal("内置语音服务状态锁失败"))?;
            if let Some(enabled) = debug_enable_patch {
                moss_voice::settings::update_voice(&self.settings_file(), |s| {
                    s.builtin_local.chat_log_enabled = enabled;
                    Ok(())
                })
                .map_err(|msg| CenterError::new("voice_settings_write_failed", 500, msg))?;
                self.debug_trace_enabled
                    .store(enabled, std::sync::atomic::Ordering::Release);
                if !enabled {
                    self.chat_log_epoch
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                if let Some(server) = server_guard.as_ref() {
                    server.set_debug_enabled(enabled);
                }
            }
            if clear_debug_patch == Some(true) {
                let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
                self.chat_log_epoch
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                db.clear_voice_chat_logs().map_err(db_failure)?;
                if let Some(server) = server_guard.as_ref() {
                    server.clear_debug_traces();
                }
            } else if debug_enable_patch == Some(false) {
                // 等待正在落库的在途 record_chat_turn_at 退出或观测到新开关/代次后再返回
                let _db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
            }
            drop(server_guard);
            let only_debug = patch.as_object().is_some_and(|obj| {
                obj.keys().all(|k| {
                    matches!(
                        k.as_str(),
                        "debug_trace_enabled"
                            | "chat_log_enabled"
                            | "clear_debug_traces"
                            | "chat_log_retention_days"
                            | "chat_log_retention_confirmed"
                    )
                })
            });
            if only_debug {
                let mut status = self.status();
                status["restarted"] = Value::Bool(false);
                status["hot_applied"] = Value::Bool(true);
                return Ok(status);
            }
        }
        let touched_jev = patch.get("jev_model").is_some()
            || patch.get("jev_filter_enabled").is_some()
            || patch.get("jev_feedback_enabled").is_some();
        let mut bool_patches: Vec<(&'static str, bool)> = Vec::new();
        for key in [
            "asr",
            "tts",
            "vad",
            "kws",
            "read_only_shortcuts",
            "asr_beam_search",
            "barge_in",
            "job_done_announce",
            "ignore_bystanders",
            "llm_fast_reply",
            "wait_cue",
            "jev_filter_enabled",
            "jev_unfinished_hold",
            "jev_fast_route",
            "jev_tool_prune",
            "jev_memory_filter",
            "asr_homophone_fix",
            "screen_preview_sync",
            "persona_risk_notes",
            "screen_pack_auto_keep",
            "auto_allow_devices",
        ] {
            if let Some(value) = patch.get(key) {
                bool_patches.push((
                    key,
                    value.as_bool().ok_or_else(|| invalid("开关取值不正确"))?,
                ));
            }
        }
        let jev_model_patch = match patch.get("jev_model") {
            Some(value) => {
                let raw = value
                    .as_str()
                    .ok_or_else(|| invalid("Jev 模型名称须为字符串"))?;
                Some(
                    moss_voice::settings::validate_jev_model(raw)
                        .map_err(|message| invalid(&message))?,
                )
            }
            None => None,
        };
        let jev_feedback_patch = match patch.get("jev_feedback_enabled") {
            Some(v) => Some(
                v.as_bool()
                    .ok_or_else(|| invalid("Jev 加工反馈开关取值不正确"))?,
            ),
            None => None,
        };
        let barge_in_mode_patch = match patch.get("barge_in_mode") {
            Some(value) => {
                let raw = value
                    .as_str()
                    .ok_or_else(|| invalid("自然插话模式须为字符串（auto 或 off）"))?;
                Some(
                    moss_voice::settings::validate_barge_in_mode(raw)
                        .map_err(|message| invalid(&message))?,
                )
            }
            None => None,
        };
        if let (Some(mode), Some((_, legacy_barge))) = (
            barge_in_mode_patch,
            bool_patches.iter().find(|(key, _)| *key == "barge_in"),
        ) && mode.is_auto() != *legacy_barge
        {
            return Err(invalid(
                "自然插话模式 barge_in_mode 与旧开关 barge_in 取值冲突，请仅传 barge_in_mode",
            ));
        }
        let barge_in_ms_patch = match patch.get("barge_in_ms") {
            Some(value) => {
                let ms = value
                    .as_u64()
                    .ok_or_else(|| invalid("插话时长须为 300 ~ 600 毫秒的整数"))?;
                Some(
                    moss_voice::settings::validate_barge_in_ms(ms)
                        .map_err(|message| invalid(&message))?,
                )
            }
            None => None,
        };
        let custom_hotwords_patch = match patch.get("custom_hotwords") {
            Some(value) => {
                let words: Vec<String> = serde_json::from_value(value.clone())
                    .map_err(|_| invalid("热词须为文字数组"))?;
                Some(
                    moss_voice::settings::normalize_hotwords(&words)
                        .map_err(|message| invalid(&message))?,
                )
            }
            None => None,
        };
        let custom_readings_patch = match patch.get("custom_tts_readings") {
            Some(value) => {
                let entries: Vec<String> = serde_json::from_value(value.clone())
                    .map_err(|_| invalid("读音纠正须为文字数组"))?;
                Some(
                    moss_voice::settings::normalize_tts_readings(&entries)
                        .map_err(|message| invalid(&message))?,
                )
            }
            None => None,
        };
        let custom_corrections_patch = match patch.get("custom_asr_corrections") {
            Some(value) => {
                let entries: Vec<String> = serde_json::from_value(value.clone())
                    .map_err(|_| invalid("同音纠错规则须为文字数组"))?;
                Some(
                    moss_voice::settings::normalize_asr_corrections(&entries)
                        .map_err(|message| invalid(&message))?,
                )
            }
            None => None,
        };
        let custom_personas_patch = match patch.get("custom_personas") {
            Some(value) => {
                let roles: Vec<moss_voice::settings::CustomPersona> =
                    serde_json::from_value(value.clone())
                        .map_err(|_| invalid("自建角色格式无效"))?;
                Some(
                    moss_voice::settings::normalize_custom_personas(&roles)
                        .map_err(|message| invalid(&message))?,
                )
            }
            None => None,
        };
        // The active role is checked against the custom list inside the settings lock below.
        let persona_style_patch = match patch.get("persona_style") {
            Some(value) => Some(
                value
                    .as_str()
                    .ok_or_else(|| invalid("说话角色须为字符串"))?
                    .trim()
                    .to_owned(),
            ),
            None => None,
        };
        let persona_prompt_patch = match patch.get("persona_prompt") {
            Some(value) => {
                let raw = value
                    .as_str()
                    .ok_or_else(|| invalid("补充说明须为字符串"))?;
                Some(
                    moss_voice::settings::normalize_persona_prompt(raw)
                        .map_err(|message| invalid(&message))?,
                )
            }
            None => None,
        };
        let screen_card_style_patch = match patch.get("screen_card_style") {
            Some(value) => {
                let raw = value
                    .as_str()
                    .ok_or_else(|| invalid("屏幕卡片画风须为字符串"))?;
                Some(
                    moss_voice::settings::validate_screen_card_style(raw)
                        .map_err(|message| invalid(&message))?,
                )
            }
            None => None,
        };
        let wait_cue_style_patch = match patch.get("wait_cue_style") {
            Some(value) => {
                let raw = value
                    .as_str()
                    .ok_or_else(|| invalid("等待提示方式须为字符串"))?;
                Some(
                    moss_voice::settings::validate_wait_cue_style(raw)
                        .map_err(|message| invalid(&message))?,
                )
            }
            None => None,
        };
        let mut model_patches = Vec::new();
        for (key, kind) in [
            ("vad_model", ModelKind::Vad),
            ("asr_model", ModelKind::Asr),
            ("tts_model", ModelKind::Tts),
            ("kws_model", ModelKind::Kws),
        ] {
            if let Some(value) = patch.get(key) {
                let id = value
                    .as_str()
                    .filter(|id| local_models::spec_of(id, kind).is_some());
                model_patches.push((
                    key,
                    id.ok_or_else(|| invalid("选择的本地模型不存在"))?
                        .to_owned(),
                ));
            }
        }
        let tts_speaker_patch = match patch.get("tts_speaker") {
            Some(value) => Some(
                value
                    .as_i64()
                    .filter(|value| (0..=999).contains(value))
                    .ok_or_else(|| invalid("音色编号须在 0 ~ 999 之间"))? as i32,
            ),
            None => None,
        };
        let tts_speed_patch = match patch.get("tts_speed") {
            Some(value) => Some(
                value
                    .as_f64()
                    .filter(|value| (0.5..=2.0).contains(value))
                    .ok_or_else(|| invalid("本地合成语速须在 0.5 ~ 2.0 之间"))?
                    as f32,
            ),
            None => None,
        };
        let mirror_patch: Option<Option<String>> = match patch.get("mirror") {
            Some(value) => {
                let mirror = value.as_str().map(str::trim).unwrap_or_default();
                if mirror.is_empty() {
                    Some(None)
                } else if (mirror.starts_with("https://") || mirror.starts_with("http://"))
                    && !mirror.contains(char::is_whitespace)
                {
                    Some(Some(mirror.trim_end_matches('/').to_owned()))
                } else {
                    return Err(invalid("下载地址必须以 http:// 或 https:// 开头"));
                }
            }
            None => None,
        };
        let old_card_style = self.settings().builtin_local.screen_card_style;
        let persona_touched = persona_style_patch.is_some()
            || custom_personas_patch.is_some()
            || persona_prompt_patch.is_some()
            || patch.get("persona_risk_notes").is_some();
        let colab_raw = patch.get("colab");
        let mut should_auto_start_colab_cli = false;
        let mut should_cancel_colab_cli = false;
        // ① 账本写锁 → ② 数据库。只在带了核对字段时取 ①，避免和别的保存抢这把锁。
        // 必须在 apply_settings_change 之前放开：热替换会再锁数据库，嵌套会卡死。
        let registry_guard = match &expected_bindings {
            Some(_) => Some(lock_registry_for_binding_check()?),
            None => None,
        };
        let (prev_settings, is_local_laya, laya_needed) = {
            let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
            if let Some(expected) = &expected_bindings {
                for (slot, binding) in expected {
                    ensure_expected_slot_binding(&db, *slot, binding, true)?;
                }
            }
            let current_settings = self.settings();
            let prev_settings = current_settings.clone();
            let mut colab_patch: Option<moss_voice::colab::BuiltinColab> = None;
            let mut colab_secret_changes: Vec<(String, Option<String>)> = Vec::new();
            if let Some(raw_colab) = colab_raw {
                let obj = raw_colab
                    .as_object()
                    .ok_or_else(|| invalid("Colab 联动配置须为对象"))?;
                let mut next_colab = current_settings.builtin_colab.clone();
                if let Some(v) = obj.get("enabled") {
                    next_colab.enabled = v
                        .as_bool()
                        .ok_or_else(|| invalid("Colab 联动开关取值不正确"))?;
                }
                if let Some(v) = obj.get("url") {
                    let raw_url = v
                        .as_str()
                        .ok_or_else(|| invalid("Colab 隧道地址须为字符串"))?
                        .trim();
                    if raw_url.is_empty() {
                        next_colab.url = String::new();
                    } else {
                        next_colab.url = moss_voice::colab::normalize_colab_url(raw_url)
                            .map_err(|message| invalid(&message))?;
                    }
                } else if next_colab.enabled && !next_colab.url.trim().is_empty() {
                    next_colab.url = moss_voice::colab::normalize_colab_url(&next_colab.url)
                        .map_err(|message| invalid(&message))?;
                }
                if let Some(v) = obj.get("llm_model") {
                    let raw_m = v
                        .as_str()
                        .ok_or_else(|| invalid("Colab 大模型名须为字符串"))?;
                    next_colab.llm_model = moss_voice::colab::validate_colab_token(
                        "Colab 大模型名",
                        raw_m,
                        moss_voice::colab::DEFAULT_COLAB_LLM_MODEL,
                    )
                    .map_err(|message| invalid(&message))?;
                }
                if let Some(v) = obj.get("tts_model") {
                    let raw_m = v
                        .as_str()
                        .ok_or_else(|| invalid("Colab 合成模型名须为字符串"))?;
                    next_colab.tts_model = moss_voice::colab::validate_colab_token(
                        "Colab 合成模型名",
                        raw_m,
                        moss_voice::colab::DEFAULT_COLAB_TTS_MODEL,
                    )
                    .map_err(|message| invalid(&message))?;
                }
                if let Some(v) = obj.get("tts_voice") {
                    let raw_v = v
                        .as_str()
                        .ok_or_else(|| invalid("Colab 合成音色须为字符串"))?;
                    next_colab.tts_voice = moss_voice::colab::validate_colab_token(
                        "Colab 合成音色",
                        raw_v,
                        moss_voice::colab::DEFAULT_COLAB_TTS_VOICE,
                    )
                    .map_err(|message| invalid(&message))?;
                }
                if let Some(v) = obj.get("tts_speed") {
                    let raw_s = v
                        .as_f64()
                        .ok_or_else(|| invalid("Colab 合成语速须为数字"))?;
                    next_colab.tts_speed = moss_voice::colab::validate_colab_speed(raw_s)
                        .map_err(|message| invalid(&message))?;
                }
                let existing_key = db
                    .get_secret(moss_voice::colab::COLAB_SECRET_NAME)
                    .map_err(db_failure)?
                    .is_some_and(|s| !s.trim().is_empty());
                let clear_key = obj
                    .get("clear_key")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let new_key = obj
                    .get("api_key")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(secret) = new_key {
                    if secret.len() > 8192 || secret.chars().any(char::is_control) {
                        return Err(invalid("Colab API 密钥格式不正确或过长"));
                    }
                    colab_secret_changes.push((
                        moss_voice::colab::COLAB_SECRET_NAME.to_owned(),
                        Some(secret.to_owned()),
                    ));
                } else if clear_key {
                    colab_secret_changes
                        .push((moss_voice::colab::COLAB_SECRET_NAME.to_owned(), None));
                }
                let has_key = if new_key.is_some() {
                    true
                } else if clear_key {
                    false
                } else {
                    existing_key
                };
                let cli_logged_in = self.colab_cli_logged_in();
                if next_colab.enabled {
                    if next_colab.url.trim().is_empty() || !has_key {
                        if !cli_logged_in {
                            return Err(invalid(
                                "尚未登录 Colab CLI：请先点击「登录 Colab CLI」完成授权（或手动填写隧道地址与 API 密钥）",
                            ));
                        }
                        should_auto_start_colab_cli = true;
                    } else if cli_logged_in
                        && (obj.get("auto_start").and_then(Value::as_bool) == Some(true)
                            || (!cfg!(test) && !current_settings.builtin_colab.enabled))
                    {
                        should_auto_start_colab_cli = true;
                    }
                } else if current_settings.builtin_colab.enabled {
                    should_cancel_colab_cli = true;
                }
                colab_patch = Some(next_colab);
            }
            let mut saved_pair = (false, false);
            let write_res = commit_secrets_then_settings(&db, &colab_secret_changes, || {
                let saved = moss_voice::settings::update_voice_with_jev_feedback(
                    &self.settings_file(),
                    |settings| {
                        if let Some(next_colab) = &colab_patch {
                            settings.builtin_colab = next_colab.clone();
                        }
                        let local = &mut settings.builtin_local;
                        let was_clone_tts =
                            local.tts && local.tts_model == local_models::QWEN3_TTS_1_7B_CLONE_ID;
                        for (key, val) in &bool_patches {
                            match *key {
                                "asr" => local.asr = *val,
                                "tts" => {
                                    local.tts = *val;
                                    local.managed_indextts = false;
                                    local.managed_gpt_sovits = None;
                                }
                                "vad" => local.vad = *val,
                                "kws" => local.kws = *val,
                                "read_only_shortcuts" => local.read_only_shortcuts = *val,
                                "asr_beam_search" => local.asr_beam_search = *val,
                                "barge_in" => {
                                    local.barge_in = *val;
                                    local.barge_in_mode =
                                        moss_voice::settings::BargeInMode::from_bool(*val);
                                }
                                "job_done_announce" => local.job_done_announce = *val,
                                "ignore_bystanders" => local.ignore_bystanders = *val,
                                "llm_fast_reply" => local.llm_fast_reply = *val,
                                "wait_cue" => {
                                    local.wait_cue = *val;
                                    if !*val {
                                        local.wait_cue_style = "off".into();
                                    } else if local.wait_cue_style == "off" {
                                        local.wait_cue_style =
                                            moss_voice::settings::DEFAULT_WAIT_CUE_STYLE.into();
                                    }
                                }
                                "jev_filter_enabled" => local.jev_filter_enabled = *val,
                                "jev_unfinished_hold" => local.jev_unfinished_hold = *val,
                                "jev_fast_route" => local.jev_fast_route = *val,
                                "jev_tool_prune" => local.jev_tool_prune = *val,
                                "jev_memory_filter" => local.jev_memory_filter = *val,
                                "asr_homophone_fix" => local.asr_homophone_fix = *val,
                                "screen_preview_sync" => local.screen_preview_sync = *val,
                                "persona_risk_notes" => local.persona_risk_notes = *val,
                                "screen_pack_auto_keep" => local.screen_pack_auto_keep = *val,
                                "auto_allow_devices" => local.auto_allow_devices = *val,
                                _ => {}
                            }
                        }
                        if let Some(model) = &jev_model_patch {
                            local.jev_model = model.clone();
                        }
                        if let Some(mode) = barge_in_mode_patch {
                            local.barge_in_mode = mode;
                            local.barge_in = mode.is_auto();
                        }
                        if let Some(ms) = barge_in_ms_patch {
                            local.barge_in_ms = ms;
                        }
                        if let Some(words) = &custom_hotwords_patch {
                            local.custom_hotwords = words.clone();
                        }
                        if let Some(rules) = &custom_corrections_patch {
                            local.custom_asr_corrections = rules.clone();
                        }
                        if let Some(rules) = &custom_readings_patch {
                            local.custom_tts_readings = rules.clone();
                        }
                        if let Some(roles) = &custom_personas_patch {
                            local.custom_personas = roles.clone();
                        }
                        match &persona_style_patch {
                            Some(style) => {
                                local.persona_style =
                                    moss_voice::settings::validate_active_persona(
                                        style,
                                        &local.custom_personas,
                                    )?;
                            }
                            // Deleting the active custom role falls back to the default role.
                            None => {
                                if moss_voice::settings::validate_active_persona(
                                    &local.persona_style,
                                    &local.custom_personas,
                                )
                                .is_err()
                                {
                                    local.persona_style =
                                        moss_voice::settings::DEFAULT_PERSONA_STYLE.into();
                                }
                            }
                        }
                        if let Some(prompt) = &persona_prompt_patch {
                            local.persona_prompt = prompt.clone();
                        }
                        if let Some(card_style) = &screen_card_style_patch {
                            local.screen_card_style = card_style.clone();
                        }
                        if let Some(wait_style) = &wait_cue_style_patch {
                            local.wait_cue_style = wait_style.clone();
                            local.wait_cue = wait_style != "off";
                        }
                        if persona_touched {
                            // n59: update the running role inside the settings lock, in the same order as
                            // spoken switches (DesktopPersonaStore), so the two never disagree.
                            self.persona.configure(persona_config(local));
                        }
                        for (key, id) in &model_patches {
                            match *key {
                                "vad_model" => local.vad_model = id.clone(),
                                "asr_model" => local.asr_model = id.clone(),
                                "kws_model" => local.kws_model = id.clone(),
                                "tts_model" => {
                                    if local.tts_model != *id
                                        && tts_speaker_patch.is_none()
                                        && let Some(spec) =
                                            local_models::spec_of(id, ModelKind::Tts)
                                    {
                                        local.tts_speaker =
                                            spec.voices.map(|v| v.default).unwrap_or(0);
                                    }
                                    local.tts_model = id.clone();
                                }
                                _ => {}
                            }
                        }
                        if local.tts
                            && local.tts_model == local_models::QWEN3_TTS_1_7B_CLONE_ID
                            && !was_clone_tts
                        {
                            return Err(
                                "请在「本机声音克隆」准备并试听后启用 Qwen3-TTS 克隆".into()
                            );
                        }
                        if let Some(speaker) = tts_speaker_patch {
                            local.tts_speaker = speaker;
                        }
                        if let Some(speed) = tts_speed_patch {
                            local.tts_speed = speed;
                        }
                        if let Some(mirror) = &mirror_patch {
                            local.mirror = mirror.clone();
                        }
                        let is_local = moss_voice::settings::is_local_jev_model(&local.jev_model);
                        Ok(((is_local, local.jev_filter_enabled), jev_feedback_patch))
                    },
                );
                match saved {
                    Ok(pair) => {
                        saved_pair = pair;
                        Ok(())
                    }
                    Err(message) => Err(CenterError::new(
                        "voice_settings_write_failed",
                        500,
                        message,
                    )),
                }
            });
            if let Err(err) = write_res {
                if persona_touched {
                    // A rejected or failed save must leave the running role equal to the file.
                    self.persona
                        .configure(persona_config(&self.settings().builtin_local));
                }
                return Err(err);
            }
            let (is_local_jev, filter_on) = saved_pair;
            let jev_feedback_on = moss_voice::settings::jev_feedback_enabled(&self.settings_file());
            (prev_settings, is_local_jev, filter_on || jev_feedback_on)
        };
        drop(registry_guard);
        if colab_raw.is_some() {
            if should_cancel_colab_cli {
                self.cancel_colab_cli_runner(None);
            }
            if should_auto_start_colab_cli {
                self.spawn_colab_cli_runner();
            }
            self.sync_local_vision(true);
        }
        if is_local_laya && laya_needed {
            if touched_jev {
                self.ensure_laya_running(false)
                    .map_err(|msg| CenterError::new("laya_env_missing", 412, msg))?;
            } else if let Err(err) = self.ensure_laya_running(false) {
                laser_runtime::app_log::warn(
                    "voice-jev",
                    format!("本地 Jev 决策服务未就绪（不影响其余本地设置保存）：{err}"),
                );
                self.diagnostics.push_from(
                    moss_voice_server::DiagSource::Moss,
                    local_jev_failure(
                        "保存本地设置后，本地 Jev 决策服务没有就绪（其余设置已保存）",
                        &err,
                    ),
                );
            }
        } else if !is_local_laya || !laya_needed {
            self.stop_laya();
        }
        // 2026-11-09 用户决定：换画风后画风包要重刷（开机待命画面才跟着换）。清掉各台“一天内已自动推过”的记录，
        // 开着“自动保持全屏画风”时马上按新画风自动重刷
        if let Some(card_style) = &screen_card_style_patch
            && *card_style != old_card_style
        {
            self.reset_screen_pack_auto_throttle();
        }
        if let Some(card_style) = &screen_card_style_patch
            && let Ok(guard) = self.server.lock()
            && let Some(server) = guard.as_ref()
        {
            server.set_screen_card_style(moss_voice_server::ScreenCardStyle::from_setting(
                card_style,
            ));
        }
        let hot_wait_cue_style = if let Some(wait_style) = &wait_cue_style_patch {
            Some(moss_voice_server::WaitCueStyle::from_setting(wait_style))
        } else {
            bool_patches
                .iter()
                .find(|(k, _)| *k == "wait_cue")
                .map(|(_, val)| {
                    if *val {
                        moss_voice_server::WaitCueStyle::from_setting(
                            moss_voice::settings::effective_wait_cue_style(
                                &self.settings().builtin_local,
                            ),
                        )
                    } else {
                        moss_voice_server::WaitCueStyle::Off
                    }
                })
        };
        if let Some(style) = hot_wait_cue_style
            && let Ok(guard) = self.server.lock()
            && let Some(server) = guard.as_ref()
        {
            server.set_wait_cue_style(style);
        }
        let hot_only = patch.as_object().is_some_and(|obj| {
            !obj.is_empty()
                && obj.keys().all(|k| {
                    matches!(
                        k.as_str(),
                        "screen_card_style"
                            | "debug_trace_enabled"
                            | "chat_log_enabled"
                            | "clear_debug_traces"
                            | "chat_log_retention_days"
                            | "chat_log_retention_confirmed"
                            | "persona_style"
                            | "persona_prompt"
                            | "custom_personas"
                            | "persona_risk_notes"
                            | "screen_pack_auto_keep"
                            | "auto_allow_devices"
                            | "wait_cue"
                            | "wait_cue_style"
                    )
                })
        });
        let applied = if hot_only {
            AppliedMode::HotSwapped
        } else {
            self.apply_settings_change(&prev_settings)?
        };
        let mut status = self.status();
        status["restarted"] = Value::Bool(applied == AppliedMode::Restarted);
        status["hot_applied"] = Value::Bool(applied == AppliedMode::HotSwapped);
        Ok(status)
    }

    pub fn model_download(&self, raw_id: &str) -> Result<Value, CenterError> {
        if let Some(id) = raw_id.strip_suffix(":runtime") {
            let mirror = self.settings().builtin_local.mirror;
            self.models
                .repair_runtime(id, mirror.as_deref().unwrap_or(local_models::DEFAULT_BASE))
                .map_err(|message| CenterError::new("local_model_download_failed", 409, message))?;
            return Ok(self.status());
        }
        let (id, force) = match raw_id.strip_suffix(":force") {
            Some(base) => (base, true),
            None => (raw_id, false),
        };
        let mut checked_env = None;
        if id == "laya_multilingual" {
            let env_info = Self::detect_laya_env();
            let ready = env_info.get("ready").and_then(Value::as_bool) == Some(true);
            if !ready && !force {
                // 与权重同时准备运行环境。缺少系统 Python 时由后台安装私有解释器。
                self.start_laya_setup()?;
            }
            checked_env = Some(env_info);
        }
        let mirror = self.settings().builtin_local.mirror;
        let default_base = if id == local_models::XIAOZHI_NOTO_V1_FULL_ID {
            local_models::DEFAULT_XIAOZHI_FONTS_BASE
        } else {
            local_models::DEFAULT_BASE
        };
        self.models
            .download(id, mirror.as_deref().unwrap_or(default_base))
            .map_err(|message| CenterError::new("local_model_download_failed", 409, message))?;
        let mut status = self.status();
        if let Some(env_info) = checked_env {
            status["local"]["laya_env"] = env_info;
        }
        Ok(status)
    }

    pub fn model_cancel(&self, id: &str) -> Value {
        if id == local_models::XIAOZHI_NOTO_V1_FULL_ID {
            self.sync_running_full_font_dir();
        }
        self.cancel_enable_after_download(id);
        self.models.cancel(id);
        self.status()
    }

    pub fn model_delete(&self, id: &str) -> Result<Value, CenterError> {
        let _chain_test_guard = self.chain_test_lock.try_lock().map_err(|_| {
            CenterError::new(
                "local_model_in_use",
                409,
                "正在试跑整个流程，请等待试跑结束再删除模型",
            )
        })?;
        // 锁序：chain_test_lock -> lifecycle，避免服务启动尚未写完 worker 槽位时并发删掉加载中的模型/引擎。
        let _lifecycle_guard = self
            .lifecycle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // n74：删正在用或正在后台加载的本地视觉模型前先停掉并等待推理进程回收（Windows 上运行中的文件删不掉）
        if local_models::spec_of(id, ModelKind::Vision).is_some() {
            self.local_vision.stop_for_model_delete(id);
        }
        if id == "campplus_sv_zh_cn_16k_common"
            && self
                .speaker_backend
                .helper
                .lock()
                .map(|h| h.is_some())
                .unwrap_or(true)
        {
            return Err(CenterError::new(
                "local_model_in_use",
                409,
                "声纹模型已加载，请先停止内置服务",
            ));
        }
        let is_speech_cpp = local_models::spec_of(id, ModelKind::Tts)
            .is_some_and(|spec| spec.engine.uses_speech_runtime());
        let is_audiocpp = local_models::spec_of(id, ModelKind::Tts)
            .is_some_and(|spec| spec.engine.uses_audiocpp_runtime());
        self.reap_retired_tts(false);
        if local_models::spec_of(id, ModelKind::Tts).is_some()
            && self.has_retiring_tts_for_delete(is_speech_cpp, is_audiocpp)
        {
            return Err(CenterError::new(
                "local_model_in_use",
                409,
                "该语音合成模型仍有在途播报未结束，请稍等几秒再删除",
            ));
        }
        let used_by_helper = id != local_models::XIAOZHI_NOTO_V1_FULL_ID
            && local_models::spec_of(id, ModelKind::Vision).is_none()
            && !is_speech_cpp
            && !is_audiocpp;
        if moss_voice::settings::is_local_jev_model(id) {
            let configured_id = moss_voice::settings::canonical_local_jev_model(
                &self.settings().builtin_local.jev_model,
            );
            let (stop_runner, wait_cancelling) = match self.laya.lock() {
                Ok(r) => (
                    configured_id == Some(id)
                        || r.active_model.as_deref() == Some(id)
                        || r.starting_model.as_deref() == Some(id),
                    r.cancelling_model.as_deref() == Some(id),
                ),
                Err(_) => (true, false),
            };
            if stop_runner {
                self.stop_laya_and_wait();
            } else if wait_cancelling
                && let Ok(_guard) = self.jev_start_lock.lock()
                && let Ok(mut r) = self.laya.lock()
                && r.cancelling_model.as_deref() == Some(id)
            {
                r.cancelling_model = None;
            }
        } else if is_speech_cpp {
            if self.running()
                && self
                    .speech_worker
                    .lock()
                    .map(|w| w.is_some())
                    .unwrap_or(false)
            {
                return Err(CenterError::new(
                    "local_model_in_use",
                    409,
                    "内置服务正在使用 Qwen3-TTS 模型，请先停止内置服务再删除",
                ));
            }
            if let Ok(mut worker) = self.speech_worker.lock()
                && let Some(w) = worker.take()
            {
                w.terminate();
            }
        } else if is_audiocpp {
            if self.running()
                && self
                    .audiocpp_worker
                    .lock()
                    .map(|w| w.as_ref().is_some_and(AudioCppWorker::is_alive))
                    .unwrap_or(false)
            {
                return Err(CenterError::new(
                    "local_model_in_use",
                    409,
                    "内置服务正在使用 Qwen3-TTS 声音克隆模型，请先停止内置服务再删除",
                ));
            }
            if let Ok(mut worker) = self.audiocpp_worker.lock()
                && let Some(w) = worker.take()
            {
                w.terminate();
            }
        } else if used_by_helper
            && self.running()
            && self
                .helper
                .lock()
                .map(|helper| helper.is_some())
                .unwrap_or(false)
        {
            return Err(CenterError::new(
                "local_model_in_use",
                409,
                "内置服务正在使用本地模型，请先停止内置服务再删除",
            ));
        }
        let _fallback_delete_guard = self.begin_fallback_tts_delete(id)?;
        // n82：删本地合成模型期间由 RAII 守卫全程置 deleting 抑制并发轮询复入队，并主动结束预热/试听子进程等文件锁释放后再删目录
        let _tts_delete_guard = self.begin_tts_model_delete(id);
        self.models
            .delete(id)
            .map_err(|message| CenterError::new("local_model_delete_failed", 500, message))?;
        if id == local_models::XIAOZHI_NOTO_V1_FULL_ID {
            self.sync_running_full_font_dir();
        }
        if id == moss_voice::settings::LOCAL_LAYA_JEV_MODEL {
            // 2026-11-07：连同 MOSS 自动创建的 Python 虚拟环境一起删（用户自建、未带标记的环境不动）
            self.laya_setup.cancel_and_wait();
            if let Some(root) = self.laya_env_root() {
                moss_voice::laya_env::remove_managed_env(&root).map_err(|message| {
                    CenterError::new("local_model_delete_failed", 500, message)
                })?;
            }
        }
        Ok(self.status())
    }

    /// 校验并加载统一模型供应商账本中的千问 / 百炼（`DashScope`）供应商出站凭据：
    /// 强检 `protocol == DashScope`，经 `verify_provider_outbound_target` 核验范围指纹与自环端口，
    /// 拦截 `token-plan.*`、纯对话网关与 `sk-sp-` 套餐密钥；持窄 DB 锁后立即释放再锁外发网。
    fn resolve_dashscope_clone_target(
        &self,
        provider_id: &str,
        preview_model: Option<&str>,
    ) -> Result<VerifiedDashscopeCloneTarget, CenterError> {
        let provider_id = provider_id.trim();
        if provider_id.is_empty() {
            return Err(CenterError::new(
                "model_input_invalid",
                400,
                "请先选择阿里云百炼 / 千问供应商",
            ));
        }
        moss_ai_protocol::registry::validate_provider_id(provider_id)
            .map_err(|msg| CenterError::new("model_input_invalid", 400, msg))?;
        let forbid_ports = self.registry_forbid_ports();
        let (base_url, customization_url, tts_url, api_key) = {
            let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
            let map_err = |err: laser_runtime::provider_registry::ProviderRegistryError| {
                CenterError::new(err.error_code(), err.status_code(), err.user_message())
            };
            let _ = laser_runtime::provider_registry::evaluate_registry_lifecycle(&db)
                .map_err(map_err)?;
            let record = laser_runtime::provider_registry::read_provider_record(&db, provider_id)
                .map_err(map_err)?
                .ok_or_else(|| {
                    CenterError::new(
                        "provider_not_found",
                        404,
                        format!("未找到供应商：{provider_id}"),
                    )
                })?;
            if record.protocol != moss_ai_protocol::registry::ProviderProtocolFamily::DashScope {
                return Err(CenterError::new(
                    "model_input_invalid",
                    400,
                    "千问声音复刻仅支持阿里云百炼 / 千问（dashscope）协议供应商",
                ));
            }
            let customization_url =
                moss_ai_protocol::url::dashscope_customization_url(&record.base_url);
            let verified = laser_runtime::provider_registry::verify_provider_outbound_target(
                &db,
                provider_id,
                &customization_url,
                &forbid_ports,
                true,
            )
            .map_err(map_err)?;
            let tts_url = if let Some(model) = preview_model {
                let url =
                    moss_ai_protocol::url::dashscope_tts_url_for_model(&record.base_url, model);
                laser_runtime::provider_registry::verify_request_url_in_scope(
                    moss_ai_protocol::registry::ProviderProtocolFamily::DashScope,
                    &verified.binding_scope,
                    &url,
                    &forbid_ports,
                )
                .map_err(map_err)?;
                Some(url)
            } else {
                None
            };
            let api_key = verified.api_key().unwrap_or_default().trim().to_owned();
            (record.base_url, customization_url, tts_url, api_key)
        };
        if moss_ai_protocol::url::is_token_plan_host(&base_url)
            || moss_ai_protocol::url::is_token_plan_host(&customization_url)
            || moss_ai_protocol::url::chat_only_gateway_name(&base_url).is_some()
        {
            return Err(CenterError::new(
                "model_input_invalid",
                400,
                "千问 / 百炼 Token Plan 或纯对话端点不支持声音复刻，请改用按量付费百炼供应商",
            ));
        }
        if api_key.is_empty() {
            return Err(CenterError::new(
                "missing_api_key",
                400,
                "该供应商缺少可用 API Key，请先在供应商账本填写密钥",
            ));
        }
        if api_key.starts_with("sk-sp-") {
            return Err(CenterError::new(
                "model_input_invalid",
                400,
                "千问声音复刻不支持 sk-sp- 套餐密钥（仅大模型对话可用），请换用按量付费 sk- 密钥",
            ));
        }
        Ok(VerifiedDashscopeCloneTarget {
            customization_url,
            tts_url,
            api_key,
        })
    }

    /// 千问 / 百炼上传本机参考录音创建复刻音色，就绪后自动合成一句试听语音返回（密钥仅从账本 `provider_id` 经核验取得，结果不含密钥）。
    pub fn tts_voice_clone(&self, input: &Value) -> Result<Value, CenterError> {
        let started = std::time::Instant::now();
        let provider_id = input
            .get("provider_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let raw_model = input
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let speed = input.get("speed").and_then(Value::as_f64).unwrap_or(1.0);
        if !(0.5..=2.0).contains(&speed) {
            return Err(CenterError::new(
                "model_input_invalid",
                400,
                "千问 / 百炼语速须在 0.5 ~ 2.0 之间",
            ));
        }
        let file_name = input
            .get("file_name")
            .and_then(Value::as_str)
            .unwrap_or("moss.wav");
        let prefix = input
            .get("prefix")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(file_name);
        let audio_b64 = input
            .get("audio_base64")
            .and_then(Value::as_str)
            .unwrap_or_default();

        let target_model = moss_voice_providers::dashscope::validate_clone_target_model(&raw_model)
            .map_err(|e| CenterError::new("model_input_invalid", 400, e.to_string()))?;
        let audio_uri =
            moss_voice_providers::dashscope::prepare_clone_audio_data_uri(audio_b64, file_name)
                .map_err(|e| CenterError::new("model_input_invalid", 400, e.to_string()))?;
        let target = self.resolve_dashscope_clone_target(provider_id, Some(&target_model))?;
        let final_tts_url = target
            .tts_url
            .as_deref()
            .unwrap_or(target.customization_url.as_str());
        let redacted_final_url = moss_voice::redact::redact_line(final_tts_url);

        let outcome = crate::block_on(async {
            let voice_id = moss_voice_providers::dashscope::enroll_voice(
                &target.customization_url,
                &target.api_key,
                &target_model,
                prefix,
                &audio_uri,
            )
            .await?;
            let preview_outcome = match DashscopeTts::new(
                final_tts_url,
                &target.api_key,
                &target_model,
                &voice_id,
                speed as f32,
            ) {
                Ok(tts) => match tts.synthesize("你好，我是 MOSS。").await {
                    Ok(pcm) if !pcm.samples.is_empty() && pcm.sample_rate > 0 => {
                        let secs = pcm.samples.len() as f64 / pcm.sample_rate as f64;
                        let wav =
                            moss_voice_providers::wav::encode_wav(&pcm.samples, pcm.sample_rate);
                        Ok((secs, moss_voice::models::audio_data_url(&wav, "audio/wav")))
                    }
                    Ok(_) => Err("试听合成未返回有效音频".to_owned()),
                    Err(e) => Err(moss_voice::redact::redact_line(&e.to_string())),
                },
                Err(e) => Err(moss_voice::redact::redact_line(&e.to_string())),
            };
            Ok::<_, moss_voice_providers::ProviderError>((voice_id, preview_outcome))
        });

        match outcome {
            Ok((voice_id, preview)) => {
                let (preview_ok, detail, audio_data_url) = match preview {
                    Ok((secs, url)) => (
                        true,
                        format!("音色克隆成功并已生成 {secs:.1} 秒试听语音，可直接点保存生效"),
                        Some(url),
                    ),
                    Err(reason) => (
                        false,
                        format!(
                            "音色已克隆（{voice_id}），但自动试听合成未通过（{reason}）；请确认音色可用后再保存"
                        ),
                        None,
                    ),
                };
                Ok(serde_json::json!({
                    "section": "tts",
                    "ok": true,
                    "preview_ok": preview_ok,
                    "voice_id": voice_id,
                    "model": target_model,
                    "final_url": redacted_final_url,
                    "elapsed_ms": started.elapsed().as_millis() as u64,
                    "detail": detail,
                    "audio_data_url": audio_data_url,
                }))
            }
            Err(err) => Ok(serde_json::json!({
                "section": "tts",
                "ok": false,
                "final_url": redacted_final_url,
                "elapsed_ms": started.elapsed().as_millis() as u64,
                "detail": moss_voice::redact::redact_line(&err.to_string()),
            })),
        }
    }

    /// 语音合成页「刷新音色」：按供应商协议拉取账号里的音色（ElevenLabs 全部可用音色 / 千问复刻音色）。
    /// 只在用户点击时调用，不产生合成费用；密钥只从账本取，结果不含密钥。
    pub fn tts_voices_list(&self, input: &Value) -> Result<Value, CenterError> {
        let provider_id = input
            .get("provider_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        let forbid_ports = self.registry_forbid_ports();
        let elevenlabs = {
            let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
            let map_err = |err: laser_runtime::provider_registry::ProviderRegistryError| {
                CenterError::new(err.error_code(), err.status_code(), err.user_message())
            };
            let record = laser_runtime::provider_registry::read_provider_record(&db, provider_id)
                .map_err(map_err)?;
            match record {
                Some(record)
                    if record.protocol
                        == moss_ai_protocol::registry::ProviderProtocolFamily::ElevenLabs =>
                {
                    let url = moss_ai_protocol::catalog::elevenlabs_voices_url(&record.base_url)
                        .map_err(|msg| CenterError::new("model_input_invalid", 400, msg))?;
                    let verified =
                        laser_runtime::provider_registry::verify_provider_outbound_target(
                            &db,
                            provider_id,
                            &url,
                            &forbid_ports,
                            true,
                        )
                        .map_err(map_err)?;
                    Some((url, verified.api_key().unwrap_or_default().to_owned()))
                }
                _ => None,
            }
        };
        let Some((url, api_key)) = elevenlabs else {
            return self.tts_cloned_voices_list(input);
        };
        match crate::block_on(moss_voice_providers::elevenlabs::list_voices(
            &url, &api_key,
        )) {
            Ok(voices) => Ok(serde_json::json!({"ok": true, "voices": voices})),
            Err(err) => Ok(serde_json::json!({
                "ok": false,
                "voices": [],
                "detail": moss_voice::redact::redact_line(&err.to_string()),
            })),
        }
    }

    /// 查询千问 / 百炼账本供应商下已创建的复刻音色列表（密钥仅从账本 `provider_id` 经核验取得，结果不含密钥）。
    pub fn tts_cloned_voices_list(&self, input: &Value) -> Result<Value, CenterError> {
        let provider_id = input
            .get("provider_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let model = input
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if !model.is_empty() {
            moss_ai_protocol::url::validate_http_audio_model(&model)
                .map_err(|msg| CenterError::new("model_input_invalid", 400, msg))?;
        }
        let target = self.resolve_dashscope_clone_target(provider_id, None)?;
        let outcome = crate::block_on(moss_voice_providers::dashscope::list_cloned_voices(
            &target.customization_url,
            &target.api_key,
            (!model.is_empty()).then_some(model.as_str()),
        ));
        match outcome {
            Ok(voices) => Ok(serde_json::json!({
                "ok": true,
                "voices": voices,
            })),
            Err(err) => Ok(serde_json::json!({
                "ok": false,
                "voices": [],
                "detail": moss_voice::redact::redact_line(&err.to_string()),
            })),
        }
    }

    /// 上传本地参考录音时自动尝试用本机已安装的本地语音识别提取参考台词；
    /// 绝不将本地克隆录音发往云端（严格遵守「音频只留在本机电脑」隐私边界），识别不可用或失败时静默返回 `None`。
    fn auto_transcribe_clone_wav(&self, mono_samples: &[i16], sr: u32) -> Option<String> {
        let samples_16k = if sr == 16_000 {
            mono_samples.to_vec()
        } else {
            moss_voice_providers::resample::Resampler::new(sr, 16_000).process(mono_samples)
        };
        if samples_16k.len() < 3_200 {
            return None;
        }
        // 1. 若常驻 LocalHelper 已加载识别模型，先在窄锁作用域内克隆句柄再释放锁执行 IPC
        let reusable_helper = {
            let h_guard = self.helper.lock().ok();
            let r_guard = self.running_local.lock().ok();
            if let (Some(Some(helper)), Some(Some(spec))) = (h_guard.as_deref(), r_guard.as_deref())
                && helper.is_alive()
                && spec.asr.is_some()
            {
                Some(helper.clone())
            } else {
                None
            }
        };
        if let Some(helper) = reusable_helper {
            let asr = LocalAsr { helper };
            if let Ok(Ok(text)) = crate::block_on(async {
                tokio::time::timeout(
                    std::time::Duration::from_secs(10),
                    asr.transcribe(&samples_16k, 16_000),
                )
                .await
            }) {
                let cleaned = moss_voice::audio_cpp::sanitize_clone_transcript(&text).ok()?;
                if !cleaned.is_empty() {
                    return Some(cleaned);
                }
            }
        }
        // 2. 查找本机已安装的本地识别模型（优先当前选定项，否则顺延已安装项），拉起短生命周期本地进程识别
        let settings = self.settings();
        let experience = &settings.builtin_local;
        let preferred_spec = local_models::spec_of(&experience.asr_model, ModelKind::Asr)
            .and_then(|s| self.models.path_if_installed(s.id).map(|dir| (s, dir)));
        let (spec, dir) = preferred_spec.or_else(|| {
            local_models::CATALOG
                .iter()
                .filter(|s| s.kind == ModelKind::Asr)
                .find_map(|s| self.models.path_if_installed(s.id).map(|dir| (s, dir)))
        })?;
        let exe = helper_path().filter(|p| p.is_file())?;
        let helper = LocalHelper::spawn_as(&exe, "克隆参考台词识别程序").ok()?;
        struct Guard(LocalHelper);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.terminate_with_reason("MOSS 不再使用它，已结束");
            }
        }
        let guard = Guard(helper);
        let hotwords = self.hotwords(experience);
        guard
            .0
            .load_asr_with_options(
                &dir,
                super::conversation::helper_asr_engine(spec.engine),
                moss_voice_providers::local::AsrDecodeOptions {
                    beam_search: experience.asr_beam_search,
                    hotwords,
                },
            )
            .ok()?;
        let asr = LocalAsr {
            helper: guard.0.clone(),
        };
        let text = crate::block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(12),
                asr.transcribe(&samples_16k, 16_000),
            )
            .await
        })
        .ok()?
        .ok()?;
        let cleaned = moss_voice::audio_cpp::sanitize_clone_transcript(&text).ok()?;
        (!cleaned.is_empty()).then_some(cleaned)
    }

    fn sync_running_clone_caches(&self, rewarm_fixed_phrases: bool) {
        self.evict_unused_warm_clone(false);
        if !rewarm_fixed_phrases
            && let Ok(fb_guard) = self.fallback_tts.lock()
            && let Some(fb) = fb_guard.as_ref()
        {
            fb.invalidate_audiocpp();
        }
        let local = self.settings().builtin_local;
        if local.tts
            && local.tts_model == local_models::QWEN3_TTS_1_7B_CLONE_ID
            && let Ok(srv_guard) = self.server.lock()
            && let Some(server) = srv_guard.as_ref()
        {
            server.invalidate_speech_cache(rewarm_fixed_phrases);
        }
    }

    /// 管理本地零样本声音克隆（`qwen3_tts_1_7b_clone`）的参考录音与参考台词：
    /// `action = "upload" | "update_transcript" | "clear"`（n131，不返回任何本地路径）。
    pub fn local_tts_clone_manage(&self, input: &Value) -> Result<Value, CenterError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("upload");
        let clone_root = self.local_clone_root();
        match action {
            "upload" => {
                let audio_b64 = input
                    .get("audio_base64")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let file_name = input
                    .get("file_name")
                    .and_then(Value::as_str)
                    .unwrap_or("reference.wav");
                let raw_transcript = input
                    .get("transcript")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let validated = moss_voice::audio_cpp::parse_clone_wav_upload(audio_b64, file_name)
                    .map_err(|msg| CenterError::new("model_input_invalid", 400, msg))?;
                let cleaned_input =
                    moss_voice::audio_cpp::sanitize_clone_transcript(raw_transcript)
                        .map_err(|msg| CenterError::new("model_input_invalid", 400, msg))?;
                let (final_transcript, auto_transcribed) = if cleaned_input.is_empty() {
                    match self
                        .auto_transcribe_clone_wav(&validated.mono_samples, validated.sample_rate)
                    {
                        Some(recognized) => (recognized, true),
                        None => (String::new(), false),
                    }
                } else {
                    (cleaned_input, false)
                };
                let meta = {
                    let _io = self
                        .local_clone_io
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    moss_voice::audio_cpp::store_clone_reference(
                        &clone_root,
                        &validated,
                        &final_transcript,
                    )
                    .map_err(|msg| CenterError::new("voice_settings_write_failed", 500, msg))?
                };
                self.sync_running_clone_caches(true);
                let detail = if auto_transcribed {
                    format!(
                        "已保存参考录音 {}（{:.1} 秒），并自动识别填入参考台词，可核对修改或直接点下方试听",
                        meta.file_name, meta.duration_secs
                    )
                } else if meta.transcript.is_empty() {
                    format!(
                        "已保存参考录音 {}（{:.1} 秒，当前按声纹模式克隆；补填录音原话可进一步提高相似度）",
                        meta.file_name, meta.duration_secs
                    )
                } else {
                    format!(
                        "已保存参考录音 {}（{:.1} 秒）与参考台词，可直接试听或对话",
                        meta.file_name, meta.duration_secs
                    )
                };
                let status = self.status();
                Ok(serde_json::json!({
                    "section": "local_tts_clone",
                    "ok": true,
                    "action": "upload",
                    "auto_transcribed": auto_transcribed,
                    "tts_clone_ref": status["local"]["tts_clone_ref"],
                    "detail": detail,
                    "status": status,
                }))
            }
            "update_transcript" => {
                let raw_transcript = input
                    .get("transcript")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let meta = {
                    let _io = self
                        .local_clone_io
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    moss_voice::audio_cpp::update_clone_transcript(&clone_root, raw_transcript)
                        .map_err(|err| match err {
                            moss_voice::audio_cpp::CloneManageError::InvalidInput(msg) => {
                                CenterError::new("model_input_invalid", 400, msg)
                            }
                            moss_voice::audio_cpp::CloneManageError::Io(msg) => {
                                CenterError::new("voice_settings_write_failed", 500, msg)
                            }
                        })?
                };
                self.sync_running_clone_caches(true);
                let detail = if meta.transcript.is_empty() {
                    "已清空参考台词，切换为声纹克隆模式".to_owned()
                } else {
                    "已更新参考录音台词，下一句合成起立即生效".to_owned()
                };
                let status = self.status();
                Ok(serde_json::json!({
                    "section": "local_tts_clone",
                    "ok": true,
                    "action": "update_transcript",
                    "tts_clone_ref": status["local"]["tts_clone_ref"],
                    "detail": detail,
                    "status": status,
                }))
            }
            "clear" => {
                {
                    let _io = self
                        .local_clone_io
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    moss_voice::audio_cpp::clear_clone_reference(&clone_root)
                        .map_err(|msg| CenterError::new("voice_settings_write_failed", 500, msg))?;
                }
                self.sync_running_clone_caches(false);
                let status = self.status();
                Ok(serde_json::json!({
                    "section": "local_tts_clone",
                    "ok": true,
                    "action": "clear",
                    "tts_clone_ref": status["local"]["tts_clone_ref"],
                    "detail": "已移除本地克隆参考录音",
                    "status": status,
                }))
            }
            _ => Err(CenterError::new(
                "model_input_invalid",
                400,
                "不支持的本地克隆操作",
            )),
        }
    }
}

#[cfg(test)]
mod voice_write_tests {
    use super::*;
    use base64::Engine as _;
    use laser_runtime::provider_registry::{CreateProviderInput, create_provider, now_ms};
    use moss_ai_protocol::registry::{KeyRequirement, ProviderProtocolFamily};
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn make_valid_clone_wav_b64() -> String {
        let samples = vec![600i16; 24_000 * 4];
        let wav = moss_voice_providers::wav::encode_wav(&samples, 24_000);
        base64::engine::general_purpose::STANDARD.encode(&wav)
    }

    fn insert_provider(
        host: &laser_host::HostApplication,
        name: &str,
        protocol: ProviderProtocolFamily,
        base_url: &str,
        api_key: &str,
        enabled: bool,
        expected_rev: u64,
    ) -> (String, u64) {
        let db = host.db.lock().unwrap();
        let res = create_provider(
            &db,
            CreateProviderInput {
                name: name.to_owned(),
                protocol,
                vendor_id: None,
                region_id: None,
                gateway_preset: None,
                enabled,
                base_url: base_url.to_owned(),
                key_requirement: KeyRequirement::Required,
                api_key: Some(api_key.to_owned()),
                expected_registry_revision: expected_rev,
            },
            now_ms(),
        )
        .unwrap();
        (res.data.record.id, res.registry_revision)
    }

    #[test]
    fn local_save_preserves_colab_and_local_jev_switches_and_ignores_legacy_active_profile_keys() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        {
            let db = host.db.lock().unwrap();
            db.set_secret("voice.llm.main", "sk-legacy-llm", 1.0)
                .unwrap();
            db.set_secret("voice.asr.main", "sk-legacy-asr", 1.0)
                .unwrap();
            db.set_secret("voice.tts.main", "sk-legacy-tts", 1.0)
                .unwrap();
            db.set_secret("jev_api_key", "sk-legacy-jev", 1.0).unwrap();
        }
        let builtin = init(Some(host.clone())).0.unwrap();

        let _ = builtin
            .local_save(&json!({
                "asr": true,
                "jev_filter_enabled": true,
                "jev_feedback_enabled": true,
                "jev_model": "typesafe/jev-1.14",
                "colab": {
                    "enabled": false,
                    "url": "https://moss-test.trycloudflare.com/v1",
                    "api_key": "colab-secret-abc"
                },
                "llm_active_profile": "legacy-p1",
                "asr_active_profile": "legacy-p2",
                "tts_active_profile": "legacy-p3",
                "jev_active_profile": "legacy-p4"
            }))
            .unwrap();

        let saved = builtin.settings();
        assert!(saved.builtin_local.asr);
        assert!(saved.builtin_local.jev_filter_enabled);
        assert_eq!(saved.builtin_local.jev_model, "typesafe/jev-1.14");
        assert!(moss_voice::settings::jev_feedback_enabled(
            &builtin.settings_file()
        ));
        assert_eq!(
            saved.builtin_colab.url,
            "https://moss-test.trycloudflare.com/v1"
        );
        assert_eq!(
            builtin.colab_secret().unwrap().as_deref(),
            Some("colab-secret-abc")
        );
        // 旧 4 个 active_profile 键已彻底退场，不得改写 builtin_models / builtin_jev 或旧密钥
        assert_eq!(saved.builtin_models.active_id(Section::Llm), None);
        assert_eq!(saved.builtin_models.active_id(Section::Asr), None);
        assert_eq!(saved.builtin_models.active_id(Section::Tts), None);
        assert_eq!(saved.builtin_jev.active_profile, None);
        {
            let db = host.db.lock().unwrap();
            assert_eq!(
                db.get_secret("voice.llm.main").unwrap().as_deref(),
                Some("sk-legacy-llm")
            );
            assert_eq!(
                db.get_secret("jev_api_key").unwrap().as_deref(),
                Some("sk-legacy-jev")
            );
        }

        // 清除 Colab 密钥仅影响 voice.colab.main
        let _ = builtin
            .local_save(&json!({
                "colab": {
                    "enabled": false,
                    "clear_key": true
                }
            }))
            .unwrap();
        assert_eq!(builtin.colab_secret().unwrap(), None);
    }

    #[test]
    fn tts_clone_and_voices_list_enforce_dashscope_registry_and_security_gates() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        {
            let db = host.db.lock().unwrap();
            db.set_secret("voice.tts.main", "sk-legacy-tts-main", 1.0)
                .unwrap();
            db.set_secret("voice.tts.profile.default", "sk-legacy-tts-prof", 1.0)
                .unwrap();
        }
        let builtin = init(Some(host.clone())).0.unwrap();
        let wav_b64 = make_valid_clone_wav_b64();

        // 1) 缺 provider_id（即使带旧 url/api_key）直接 400 model_input_invalid，绝不读旧密钥
        let err = builtin
            .tts_voice_clone(&json!({
                "url": "https://maas.qianwenaiapi.com/api/v1",
                "api_key": "sk-typed-ignored",
                "model": "qwen-audio-3.1-tts-flash",
                "audio_base64": wav_b64,
                "file_name": "ref.wav"
            }))
            .unwrap_err();
        assert_eq!(err.status, 400);
        assert_eq!(err.code, "model_input_invalid");

        let err = builtin
            .tts_cloned_voices_list(&json!({
                "url": "https://maas.qianwenaiapi.com/api/v1",
                "api_key": "sk-typed-ignored",
                "model": "qwen-audio-3.1-tts-flash"
            }))
            .unwrap_err();
        assert_eq!(err.status, 400);
        assert_eq!(err.code, "model_input_invalid");

        // 2) 不存在的 provider_id 返回 404 provider_not_found
        let err = builtin
            .tts_cloned_voices_list(&json!({
                "provider_id": "prov_missing_001",
                "model": "qwen-audio-3.1-tts-flash"
            }))
            .unwrap_err();
        assert_eq!(err.status, 404);
        assert_eq!(err.code, "provider_not_found");

        // 3) 非 DashScope 协议（OpenAiCompat）返回 400 model_input_invalid
        let (openai_id, rev) = insert_provider(
            &host,
            "OpenAI-Compat",
            ProviderProtocolFamily::OpenAiCompat,
            "https://api.openai.com/v1",
            "sk-openai-key",
            true,
            0,
        );
        for res in [
            builtin.tts_voice_clone(&json!({
                "provider_id": openai_id,
                "model": "qwen-audio-3.1-tts-flash",
                "audio_base64": wav_b64,
                "file_name": "ref.wav"
            })),
            builtin.tts_cloned_voices_list(&json!({
                "provider_id": openai_id,
                "model": "qwen-audio-3.1-tts-flash"
            })),
        ] {
            let err = res.unwrap_err();
            assert_eq!(err.status, 400);
            assert_eq!(err.code, "model_input_invalid");
        }

        // 4) 已停用的 DashScope 供应商返回 400 provider_disabled
        let (disabled_id, rev) = insert_provider(
            &host,
            "DashScope-Disabled",
            ProviderProtocolFamily::DashScope,
            "https://maas.qianwenaiapi.com/api/v1",
            "sk-dash-disabled",
            false,
            rev,
        );
        let err = builtin
            .tts_cloned_voices_list(&json!({
                "provider_id": disabled_id,
                "model": "qwen-audio-3.1-tts-flash"
            }))
            .unwrap_err();
        assert_eq!(err.status, 400);
        assert_eq!(err.code, "provider_disabled");

        // 5) sk-sp- 套餐密钥返回 400 model_input_invalid
        let (sp_id, rev) = insert_provider(
            &host,
            "DashScope-TokenPlanKey",
            ProviderProtocolFamily::DashScope,
            "https://maas.qianwenaiapi.com/api/v1",
            "sk-sp-token-plan-only",
            true,
            rev,
        );
        for res in [
            builtin.tts_voice_clone(&json!({
                "provider_id": sp_id,
                "model": "qwen-audio-3.1-tts-flash",
                "audio_base64": wav_b64,
                "file_name": "ref.wav"
            })),
            builtin.tts_cloned_voices_list(&json!({
                "provider_id": sp_id,
                "model": "qwen-audio-3.1-tts-flash"
            })),
        ] {
            let err = res.unwrap_err();
            assert_eq!(err.status, 400);
            assert_eq!(err.code, "model_input_invalid");
        }

        // 6) token-plan.* 套餐主机返回 400 model_input_invalid
        let (tp_host_id, rev) = insert_provider(
            &host,
            "DashScope-TokenPlanHost",
            ProviderProtocolFamily::DashScope,
            "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1",
            "sk-regular-key",
            true,
            rev,
        );
        let err = builtin
            .tts_cloned_voices_list(&json!({
                "provider_id": tp_host_id,
                "model": "qwen-audio-3.1-tts-flash"
            }))
            .unwrap_err();
        assert_eq!(err.status, 400);
        assert_eq!(err.code, "model_input_invalid");

        // 7) 指向 MOSS 自身监听端口被动态自环门禁拦截（400 self_loopback_port_forbidden）
        host.api_service.set_live_voice_ports(vec![19_876]);
        let (self_port_id, rev) = insert_provider(
            &host,
            "DashScope-SelfPort",
            ProviderProtocolFamily::DashScope,
            "http://127.0.0.1:19876/api/v1",
            "sk-loopback-self",
            true,
            rev,
        );
        let err = builtin
            .tts_cloned_voices_list(&json!({
                "provider_id": self_port_id,
                "model": "qwen-audio-3.1-tts-flash"
            }))
            .unwrap_err();
        assert_eq!(err.status, 400);
        assert_eq!(err.code, "self_loopback_port_forbidden");

        // 8) A02：app_secrets 绑定范围指纹被篡改时 fail-closed 拦截（500 registry_corrupted_or_inconsistent）
        let (secret_mismatch_id, rev) = insert_provider(
            &host,
            "DashScope-SecretScopeTampered",
            ProviderProtocolFamily::DashScope,
            "https://maas.qianwenaiapi.com/api/v1",
            "sk-secret-scope-check",
            true,
            rev,
        );
        let scope_key = laser_runtime::provider_registry::provider_binding_scope_secret_name(
            &secret_mismatch_id,
        );
        let orig_scope = {
            let db = host.db.lock().unwrap();
            let orig = db.get_secret(&scope_key).unwrap().unwrap();
            let foreign_scope =
                serde_json::to_string(&moss_ai_protocol::registry::CredentialBindingScope {
                    protocol: ProviderProtocolFamily::DashScope,
                    canonical_origin: "https://other-dashscope.example:443".into(),
                    approved_service_path_prefix: String::new(),
                })
                .unwrap();
            db.set_secret(&scope_key, &foreign_scope, 2.0).unwrap();
            orig
        };
        let err = builtin
            .tts_cloned_voices_list(&json!({
                "provider_id": secret_mismatch_id,
                "model": "qwen-audio-3.1-tts-flash"
            }))
            .unwrap_err();
        assert_eq!(err.status, 500);
        assert_eq!(err.code, "registry_corrupted_or_inconsistent");
        host.db
            .lock()
            .unwrap()
            .set_secret(&scope_key, &orig_scope, 3.0)
            .unwrap();

        // 9) A01：SQLite 中 base_url 被篡改导致账本绑定范围不一致时 fail-closed 返回 500 registry_corrupted_or_inconsistent
        let (tampered_id, _rev) = insert_provider(
            &host,
            "DashScope-Tampered",
            ProviderProtocolFamily::DashScope,
            "https://maas.qianwenaiapi.com/api/v1",
            "sk-tampered-check",
            true,
            rev,
        );
        {
            let db = host.db.lock().unwrap();
            db.test_connection()
                .execute(
                    "UPDATE ai_providers SET base_url = 'https://evil.example/api/v1' WHERE id = ?1",
                    [&tampered_id],
                )
                .unwrap();
        }
        let err = builtin
            .tts_voice_clone(&json!({
                "provider_id": tampered_id,
                "model": "qwen-audio-3.1-tts-flash",
                "audio_base64": wav_b64,
                "file_name": "ref.wav"
            }))
            .unwrap_err();
        assert_eq!(err.status, 500);
        assert_eq!(err.code, "registry_corrupted_or_inconsistent");
    }

    #[test]
    fn tts_clone_and_voices_list_use_verified_dashscope_registry_key_over_loopback() {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let (addr, server_handle) = crate::block_on(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let handle = tokio::spawn(async move {
                // 处理 4 次请求：create_voice + query_voice + SpeechSynthesizer + list_voice
                for _ in 0..4 {
                    let (mut sock, _) = listener.accept().await.unwrap();
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        let n = sock.read(&mut tmp).await.unwrap();
                        assert!(n > 0, "unexpected EOF before HTTP headers");
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                    let content_len: usize = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while buf.len() < header_end + content_len {
                        let n = sock.read(&mut tmp).await.unwrap();
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                    }
                    let req_line = head.lines().next().unwrap_or("");
                    let auth = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("authorization")
                                .then(|| v.trim().to_owned())
                        })
                        .unwrap_or_default();
                    assert_eq!(
                        auth, "Bearer sk-registry-dashscope-ok",
                        "克隆与试听必须只携带账本验证后的密钥，严禁携带旧密钥"
                    );
                    hits_srv.fetch_add(1, Ordering::SeqCst);
                    let body_str =
                        String::from_utf8_lossy(&buf[header_end..header_end + content_len]);
                    if req_line.contains("/services/audio/tts/customization") {
                        let payload: Value = serde_json::from_str(&body_str).unwrap();
                        let action = payload.pointer("/input/action").and_then(Value::as_str);
                        let resp_json = match action {
                            Some("create_voice") => json!({
                                "output": {
                                    "voice_id": "qwen-audio-3.1-tts-flash-moss550w-001"
                                }
                            }),
                            Some("query_voice") => json!({
                                "output": {
                                    "status": "OK"
                                }
                            }),
                            Some("list_voice") => json!({
                                "output": {
                                    "voice_list": [{
                                        "voice_id": "qwen-audio-3.1-tts-flash-moss550w-001",
                                        "target_model": "qwen-audio-3.1-tts-flash",
                                        "status": "OK",
                                        "gmt_create": "2026-12-21 12:00:00"
                                    }]
                                }
                            }),
                            other => panic!("unexpected customization action: {other:?}"),
                        };
                        let bytes = serde_json::to_vec(&resp_json).unwrap();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            bytes.len()
                        );
                        sock.write_all(resp.as_bytes()).await.unwrap();
                        sock.write_all(&bytes).await.unwrap();
                    } else if req_line.contains("/services/audio/tts/SpeechSynthesizer") {
                        let wav =
                            moss_voice_providers::wav::encode_wav(&vec![500i16; 4_800], 24_000);
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            wav.len()
                        );
                        sock.write_all(resp.as_bytes()).await.unwrap();
                        sock.write_all(&wav).await.unwrap();
                    } else {
                        panic!("unexpected request path: {req_line}");
                    }
                }
            });
            (addr, handle)
        });

        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        {
            let db = host.db.lock().unwrap();
            db.set_secret("voice.tts.main", "fake-legacy-must-never-be-sent", 1.0)
                .unwrap();
        }
        let (pid, _rev) = insert_provider(
            &host,
            "DashScope-Loopback",
            ProviderProtocolFamily::DashScope,
            &format!("http://{addr}/api/v1"),
            "sk-registry-dashscope-ok",
            true,
            0,
        );
        let builtin = init(Some(host)).0.unwrap();
        let wav_b64 = make_valid_clone_wav_b64();

        let cloned = builtin
            .tts_voice_clone(&json!({
                "provider_id": pid,
                "model": "qwen-audio-3.1-tts-flash",
                "audio_base64": wav_b64,
                "file_name": "ref.wav",
                "prefix": "moss550w",
                "speed": 1.0
            }))
            .unwrap();
        assert_eq!(cloned["ok"], true, "{cloned}");
        assert_eq!(cloned["preview_ok"], true, "{cloned}");
        assert_eq!(cloned["voice_id"], "qwen-audio-3.1-tts-flash-moss550w-001");
        assert!(
            cloned["audio_data_url"]
                .as_str()
                .is_some_and(|s| s.starts_with("data:audio/wav;base64,"))
        );
        let cloned_text = cloned.to_string();
        assert!(!cloned_text.contains("sk-registry-dashscope-ok"));
        assert!(!cloned_text.contains("fake-legacy-must-never-be-sent"));

        let listed = builtin
            .tts_cloned_voices_list(&json!({
                "provider_id": pid,
                "model": "qwen-audio-3.1-tts-flash"
            }))
            .unwrap();
        assert_eq!(listed["ok"], true, "{listed}");
        let voices = listed["voices"].as_array().unwrap();
        assert_eq!(voices.len(), 1);
        assert_eq!(
            voices[0]["voice_id"],
            "qwen-audio-3.1-tts-flash-moss550w-001"
        );
        let listed_text = listed.to_string();
        assert!(!listed_text.contains("sk-registry-dashscope-ok"));

        crate::block_on(async move {
            server_handle.await.unwrap();
        });
        assert_eq!(hits.load(Ordering::SeqCst), 4);
    }
}
