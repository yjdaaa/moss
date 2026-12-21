//! 服务状态汇总、聊天记录读取与诊断包生成（含脱敏）。

use super::*;

#[derive(Clone)]
pub(super) struct StatusProbeCache {
    captured_at: std::time::Instant,
    onejev_probe_id: &'static str,
    onejev_env: Value,
    speech_env: Value,
    audiocpp_env: Value,
    laya_env: Value,
    local_ip: Option<String>,
    local_ips: Vec<String>,
    helper_found: bool,
    bench_recordings_summary: Value,
    regression_summary: Value,
}

/// 诊断包里的审批记录条数（与 `/v1/approvals` 列表上限一致）。
pub(super) const APPROVALS_IN_BUNDLE: usize = 50;
/// 诊断包附带的运行日志尾部上限（256 KiB，合并 `moss.1.log` 与 `moss.log`）。
pub(super) const APP_LOG_TAIL_BYTES: usize = 256 * 1024;
/// 诊断包自带的“包含 / 不包含”说明，拿到文件的人不用翻文档也知道里面有什么。
pub(super) const BUNDLE_INCLUDED: &[&str] = &[
    "MOSS 版本、操作系统与 CPU 架构",
    "语音链路、服务是否运行、端口",
    "云端模型的服务类型、地址（去掉账号密码与查询参数，IP 换成 <ip>）、模型名、音色，以及是否填过密钥（只有是/否）",
    "本地模型安装与运行状态、Jev 决策服务状态",
    "全部保留的服务事件（日常记录最多 300 条、错误与警告最多 200 条）及被覆盖条数",
    "最近 50 轮对话各阶段耗时（含会话号与设备编号）",
    "对话记录开关打开时最近 20 轮的识别原话、工具参数与回复（关闭时为空）",
    "在线会话与已登记设备（设备编号、名称、型号、固件版本、授权状态；IP 换成 <ip>）",
    "最近 50 条审批记录及执行结果说明与错误码",
    "最近一次启动失败原因与当前降级提示",
    "最近运行日志（已脱敏）",
];
pub(super) const BUNDLE_EXCLUDED: &[&str] = &[
    "任何密钥、令牌、密码（只记录是否填过）",
    "录音和合成音频",
    "识别测评录音语料与标注",
    "本机整体测试真人录音与元数据",
    "本机回归集录音与问题标注",
    "排障开关关闭时的对话文字",
    "对话记忆、长期记忆、资料库内容与声纹",
    "家居地址与令牌、固件文件",
    "设备上报的原始状态快照（可能含 Wi-Fi 名称等）",
];

/// 对附带的运行日志尾部逐行脱敏（遮 IP、密钥、URL 凭据与主目录前缀），且保留完整 256 KiB 不按单字段 2000 字截断。
pub(super) fn scrub_app_log_tail(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    raw.lines()
        .map(|line| {
            let scrubbed = laser_runtime::redact::scrub_text_with_options(line, true, 0, false).0;
            laser_runtime::redact::redact_home_dir(&scrubbed)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 诊断包整体脱敏：每个字符串统一经 [`laser_runtime::redact::scrub_diagnostic_text`] 单趟脱敏
/// （覆盖全部 `STRONG_MARKERS` 键值与标签、`Bearer` / `Basic`、`sk-`、带凭据/路径敏感键值/查询串/fragment 的地址与 IPv4 地址）。
pub(super) fn scrub_bundle(value: &mut Value) {
    match value {
        Value::String(text) => {
            *text = laser_runtime::redact::scrub_diagnostic_text(text);
        }
        Value::Array(items) => items.iter_mut().for_each(scrub_bundle),
        Value::Object(map) => map.values_mut().for_each(scrub_bundle),
        _ => {}
    }
}

const STATUS_RECENT_CHAT_TRACES: usize = 30;

impl BuiltinVoice {
    pub(super) fn invalidate_status_probe_cache(&self) {
        if let Ok(mut slot) = self.status_probe_cache.lock() {
            *slot = None;
        }
    }

    /// 判断给定语音设置在当前宿主（含历史模型回退目录、外置模型覆盖与 Colab 密钥）下是否满足对话模式条件。
    pub fn chat_ready(&self, settings: &moss_voice::VoiceSettings) -> bool {
        let colab_key_configured = self
            .host
            .db
            .lock()
            .ok()
            .and_then(|db| {
                db.get_secret(moss_voice::colab::COLAB_SECRET_NAME)
                    .ok()
                    .flatten()
            })
            .is_some_and(|value| !value.is_empty());
        self.section_ready_with_registry(Section::Llm, settings, colab_key_configured)
            && self.section_ready_with_registry(Section::Asr, settings, colab_key_configured)
            && self.section_ready_with_registry(Section::Tts, settings, colab_key_configured)
    }

    pub fn status(&self) -> Value {
        self.status_with_options(false)
    }

    pub fn status_with_options(&self, lite: bool) -> Value {
        let guard = self
            .server
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (view, active_sessions, running_model_labels) = match guard.as_ref() {
            Some(server) => (
                Some(server.status()),
                server.active_device_sessions(),
                server.model_labels(),
            ),
            None => (None, Vec::new(), None),
        };
        drop(guard);
        let db = self.host.db.lock().ok();
        let settings = self.settings();
        let jev_feedback_enabled =
            moss_voice::settings::jev_feedback_enabled(&self.settings_file());
        let key_set = |name: &str| {
            db.as_ref()
                .and_then(|db| db.get_secret(name).ok().flatten())
                .is_some_and(|value| !value.is_empty())
        };
        let jev_legacy_key = key_set("jev_api_key");
        let (jev_profiles_list, jev_active_id) =
            super::settings::effective_jev_cloud_profiles(&settings, jev_legacy_key);
        let jev_profile_has_key = |pid: &str, url: &str| {
            key_set(&moss_voice::settings::jev_profile_secret_name(pid))
                || (jev_active_id.as_deref() == Some(pid)
                    && laser_runtime::jev_feedback::CloudJevOrigin::classify(url)
                        .allows_legacy_global_jev_key()
                    && jev_legacy_key)
        };
        let active_jev_cloud = jev_active_id
            .as_deref()
            .and_then(|aid| jev_profiles_list.iter().find(|p| p.id == aid));
        let jev_key_configured = active_jev_cloud
            .map(|p| jev_profile_has_key(&p.id, &p.url))
            .unwrap_or(jev_legacy_key);
        let jev_cloud_url = active_jev_cloud
            .map(|p| p.url.clone())
            .unwrap_or_else(|| moss_voice::models::DEFAULT_JEV_DECISIONS_URL.to_owned());
        let jev_profiles_json: Vec<Value> = jev_profiles_list
            .iter()
            .map(|p| {
                serde_json::json!({
                    "id": p.id,
                    "name": p.name,
                    "url": p.url,
                    "model": p.model,
                    "key_set": jev_profile_has_key(&p.id, &p.url),
                })
            })
            .collect();
        let colab_key_configured = key_set(moss_voice::colab::COLAB_SECRET_NAME);
        let colab_active = settings.builtin_colab.active(colab_key_configured);
        let raw_settings = laser_runtime::settings_store::read(&self.settings_file());
        let feedback_cfg = laser_runtime::jev_feedback::resolve_jev_feedback_config_with(
            &raw_settings,
            db.as_deref(),
            |id| self.models.path_if_installed(id).is_some(),
        )
        .ok();
        let openrouter_llm_key_set = feedback_cfg
            .as_ref()
            .is_some_and(|cfg| cfg.reusable_openrouter_llm_key_available);
        let models = builtin::status_view(&settings.builtin_models, key_set);
        drop(db);
        let (ws_port, http_port) = view
            .as_ref()
            .map(|view| (view.ws_port, view.http_port))
            .unwrap_or((settings.builtin_ws_port, settings.builtin_http_port));
        let llm_ready =
            self.section_ready_with_registry(Section::Llm, &settings, colab_key_configured);
        let asr_ready =
            self.section_ready_with_registry(Section::Asr, &settings, colab_key_configured);
        let tts_ready =
            self.section_ready_with_registry(Section::Tts, &settings, colab_key_configured);
        let registry_bindings = self.inspect_voice_registry_bindings();
        let voice_jev_registry_ready = registry_bindings
            .get("voice_jev")
            .and_then(|v| {
                (v.get("binding_mode").and_then(Value::as_str) == Some("registry_ref"))
                    .then(|| v.get("valid").and_then(Value::as_bool).unwrap_or(false))
            })
            .unwrap_or(false);
        let voice_jev_binding_mode = registry_bindings
            .get("voice_jev")
            .and_then(|v| v.get("binding_mode").and_then(Value::as_str))
            .unwrap_or("legacy_standalone");
        // 运行中显示实际模式；未运行时显示下次启动的模式
        let mode = match &view {
            Some(view) => serde_json::to_value(view.mode).unwrap_or_default(),
            None => Value::String(
                if llm_ready && asr_ready && tts_ready {
                    "chat"
                } else {
                    "echo"
                }
                .into(),
            ),
        };
        let active_local_jev_id =
            moss_voice::settings::canonical_local_jev_model(&settings.builtin_local.jev_model);
        let any_local_jev_installed = moss_voice::settings::LOCAL_JEV_MODEL_IDS
            .iter()
            .any(|id| self.models.path_if_installed(id).is_some());
        let active_local_jev_installed =
            active_local_jev_id.is_some_and(|id| self.models.path_if_installed(id).is_some());
        let local_jev_installed = if active_local_jev_id.is_some() {
            active_local_jev_installed
        } else {
            any_local_jev_installed
        };
        let is_local_jev = active_local_jev_id.is_some();
        let (feedback_ready, feedback_model, feedback_source, feedback_reason) =
            match feedback_cfg.as_ref() {
                Some(cfg) => (
                    cfg.configured,
                    cfg.model.clone(),
                    cfg.source.as_str(),
                    cfg.unavailable_message(),
                ),
                None => (
                    false,
                    moss_voice::settings::default_jev_model(),
                    "unconfigured",
                    Some("无法读取加工反馈配置"),
                ),
            };
        let models_dir_ref = active_local_jev_id.unwrap_or("laya_multilingual");
        let onejev_probe_id = active_local_jev_id
            .filter(|id| moss_voice::settings::is_local_onejev_model(id))
            .or_else(|| {
                local_models::CATALOG
                    .iter()
                    .filter(|spec| spec.engine.uses_llama_runtime())
                    .map(|spec| spec.id)
                    .find(|id| self.models.path_if_installed(id).is_some())
            })
            .unwrap_or(moss_voice::settings::LOCAL_ONEJEV_0_8B_MODEL);
        let cached_probes = if lite {
            self.status_probe_cache
                .lock()
                .ok()
                .and_then(|slot| slot.clone())
                .filter(|entry| {
                    entry.onejev_probe_id == onejev_probe_id
                        && entry.captured_at.elapsed() < std::time::Duration::from_secs(4)
                })
        } else {
            None
        };
        let (
            onejev_env,
            speech_env,
            audiocpp_env,
            laya_env,
            detected_ip,
            detected_ips,
            helper_found,
            bench_recordings_summary,
            regression_summary,
        ) = if let Some(entry) = cached_probes {
            (
                entry.onejev_env,
                entry.speech_env,
                entry.audiocpp_env,
                entry.laya_env,
                entry.local_ip,
                entry.local_ips,
                entry.helper_found,
                entry.bench_recordings_summary,
                entry.regression_summary,
            )
        } else {
            let onejev_env = serde_json::to_value(moss_voice::onejev::detect_onejev_env(
                self.models.root_for(onejev_probe_id),
                false,
            ))
            .unwrap_or(Value::Null);
            let speech_env =
                moss_voice::speech_cpp::detect_speech_env(self.models.speech_runtime_root());
            let audiocpp_env =
                moss_voice::audio_cpp::detect_audiocpp_env(self.models.audiocpp_runtime_root());
            let laya_env = serde_json::to_value(Self::detect_laya_env_with_probe(false))
                .unwrap_or(Value::Null);
            let mut detected_ips: Vec<String> = moss_voice_server::lan_ipv4_addrs()
                .into_iter()
                .map(|ip| ip.to_string())
                .collect();
            let detected_ip = local_ip().or_else(|| detected_ips.first().cloned());
            if let Some(ip) = detected_ip.as_ref()
                && !detected_ips.contains(ip)
            {
                detected_ips.insert(0, ip.clone());
            }
            let helper_found = helper_path().is_some_and(|path| path.is_file());
            let bench_recordings_summary = self.bench_recordings_summary();
            let regression_summary = self.regression_summary();
            if let Ok(mut slot) = self.status_probe_cache.lock() {
                *slot = Some(StatusProbeCache {
                    captured_at: std::time::Instant::now(),
                    onejev_probe_id,
                    onejev_env: onejev_env.clone(),
                    speech_env: speech_env.clone(),
                    audiocpp_env: audiocpp_env.clone(),
                    laya_env: laya_env.clone(),
                    local_ip: detected_ip.clone(),
                    local_ips: detected_ips.clone(),
                    helper_found,
                    bench_recordings_summary: bench_recordings_summary.clone(),
                    regression_summary: regression_summary.clone(),
                });
            }
            (
                onejev_env,
                speech_env,
                audiocpp_env,
                laya_env,
                detected_ip,
                detected_ips,
                helper_found,
                bench_recordings_summary,
                regression_summary,
            )
        };
        let (managed_clone_state, managed_clone_elapsed_secs, managed_clone_error) =
            if view.is_some() {
                self.managed_clone_status_fields()
            } else {
                (None, None, None)
            };
        let current_combo_key = if let Some(ref labels) = running_model_labels {
            super::scheme_latency::SchemeLatencyStore::combo_key_from_labels(labels)
        } else if view.is_some() {
            None
        } else {
            let colab_ready = colab_active
                && moss_voice::colab::normalize_colab_url(&settings.builtin_colab.url).is_ok();
            self.configured_combo_key(&settings, colab_ready)
        };
        let mut root = serde_json::json!({
            "running": view.is_some(),
            "mode": mode,
            "link_mode": settings.mode.as_str(),
            "ws_port": ws_port,
            "http_port": http_port,
            "mqtt_port": view.as_ref().and_then(|v| v.mqtt_port),
            "udp_port": view.as_ref().and_then(|v| v.udp_port),
            "ota_url": format!("http://{}:{http_port}/xiaozhi/ota/", moss_voice_server::MDNS_HOST_LABEL),
            "ota_ip_url": detected_ip.map(|ip| format!("http://{ip}:{http_port}/xiaozhi/ota/")),
            "ota_ip_urls": detected_ips
                .into_iter()
                .map(|ip| format!("http://{ip}:{http_port}/xiaozhi/ota/"))
                .collect::<Vec<_>>(),
            "models": models,
            "registry_bindings": registry_bindings,
            "voice_sync": self.host.api_service.voice_sync_snapshot(),
            "jev": {
                "binding_mode": voice_jev_binding_mode,
                "endpoint": if is_local_jev {
                    moss_voice::models::DEFAULT_LOCAL_LAYA_DECISIONS_URL.to_owned()
                } else {
                    jev_cloud_url.clone()
                },
                "url": jev_cloud_url,
                "model": settings.builtin_local.jev_model,
                "active_id": jev_active_id,
                "profiles": jev_profiles_json,
                "key_set": jev_key_configured,
                "openrouter_llm_key_set": openrouter_llm_key_set,
                "local_installed": local_jev_installed,
                "voice_enabled": settings.builtin_local.jev_filter_enabled,
                "feedback_enabled": jev_feedback_enabled,
                "feedback_ready": feedback_ready,
                "feedback_model": feedback_model,
                "feedback_source": feedback_source,
                "feedback_reason": feedback_reason,
            },
            "last_error": self.last_error.lock().ok().and_then(|last| last.clone()),
            "local": {
                "settings": settings.builtin_local,
                "colab": {
                    "enabled": settings.builtin_colab.enabled,
                    "url": settings.builtin_colab.url,
                    "llm_model": settings.builtin_colab.llm_model,
                    "tts_model": settings.builtin_colab.tts_model,
                    "tts_voice": settings.builtin_colab.tts_voice,
                    "tts_speed": settings.builtin_colab.tts_speed,
                    "key_configured": colab_key_configured,
                    "active": colab_active,
                    "cli": self.colab_cli_status(),
                },
                "jev_key_configured": voice_jev_registry_ready || jev_key_configured || (laser_runtime::jev_feedback::CloudJevOrigin::classify(&jev_cloud_url).is_openrouter() && openrouter_llm_key_set) || active_local_jev_installed,
                "default_mirror": local_models::DEFAULT_BASE,
                "models_dir": self.models.write_root_for(models_dir_ref).to_string_lossy(),
                "onejev_env": onejev_env,
                "speech_env": speech_env,
                "audiocpp_env": audiocpp_env,
                "tts_clone_ref": moss_voice::audio_cpp::clone_reference_status_json(&self.local_clone_root()),
                "managed_indextts_ready": moss_voice::managed_clone::is_prepared(self.models.root()),
                // 受管 GPT-SoVITS 各版本是否已准备好；`managed_clone_engine` 是当前选用的受管引擎（indextts / gpt_sovits / gpt_sovits_v5 / null）
                "managed_gpt_sovits_ready": moss_voice::managed_gpt_sovits::GptSovitsVariant::ALL
                    .into_iter()
                    .map(|variant| (variant.id().to_owned(), Value::Bool(moss_voice::managed_gpt_sovits::is_prepared(self.models.root(), variant))))
                    .collect::<serde_json::Map<_, _>>(),
                "managed_clone_engine": settings.builtin_local.managed_clone_engine(),
                "managed_clone_state": managed_clone_state,
                "managed_clone_elapsed_secs": managed_clone_elapsed_secs,
                "managed_clone_error": managed_clone_error,
                "jev_runtime": self.local_jev_runtime_status(&settings, jev_feedback_enabled),
                "laya_env": laya_env,
                "laya_setup": self.laya_setup.status(),
                "helper_found": helper_found,
                "helper_running": self.helper.lock().ok().and_then(|helper| helper.as_ref().map(LocalHelper::is_alive)).unwrap_or(false),
                "models": self.models.status(),
                "ready": {
                    "llm": llm_ready,
                    "asr": asr_ready,
                    "tts": tts_ready,
                },
            },
            "sessions": if view.is_some() {
                serde_json::to_value(&active_sessions).unwrap_or_else(|_| Value::Array(Vec::new()))
            } else {
                Value::Array(Vec::new())
            },
            // n68：事件与耗时来自桌面端持有的诊断记录本，服务停止后仍可查看
            "events": self.diagnostics.events(),
            "events_dropped": self.diagnostics.drops(),
            "timings": self.diagnostics.timings(),
            "latency_summary": self.diagnostics.latency_summary(),
            "scheme_latencies": self.scheme_latencies.snapshot_json(),
            "current_combo_key": current_combo_key,
            "warnings": self.warnings(&settings),
            "debug_enabled": settings.builtin_local.chat_log_enabled,
            "process_trace_enabled": self
                .host
                .api_service
                .process_trace()
                .is_some_and(laser_runtime::ProcessTrace::enabled),
            // 保留时长（天，0 永久）与低磁盘暂停录音提示（n213）；条数、占用、最早日期走 `chat_log_stats`
            "chat_log_retention_days": self.chat_log_retention_days(),
            "process_trace_low_disk": self
                .host
                .api_service
                .process_trace()
                .is_some_and(|trace| trace.disk_status().low),
            "debug_traces": self.persisted_chat_traces(view.as_ref()),
            "debug_inject": self.debug_inject_status(),
            "bench_recordings": bench_recordings_summary,
            "regression": regression_summary,
            "device_prefs": settings.builtin_device_prefs,
            "memory_enabled": self.memory.enabled(),
            "host_capture_count": self.camera_runtime.capture_count(),
            "devices": self.devices(),
        });
        if !lite && let Some(map) = root.as_object_mut() {
            map.insert(
                "goggle_bot_gifs".into(),
                serde_json::to_value(moss_voice_server::cached_goggle_bot_gifs())
                    .unwrap_or(Value::Null),
            );
            map.insert(
                "screen_style_gifs".into(),
                serde_json::to_value(moss_voice_server::cached_style_scene_gifs())
                    .unwrap_or(Value::Null),
            );
        }
        root
    }

    /// 对话记录与过程记录共用的保留时长（天，`0` 永久）：优先读 `ProcessTrace` 当前生效值
    /// （`settings.json` 损坏时沿用上次读数，从没读到过则按永久），拿不到实例时按相同严格规则回退。
    pub(super) fn chat_log_retention_days(&self) -> i64 {
        match self.host.api_service.process_trace() {
            Some(trace) => trace.retention_days(),
            None => {
                laser_runtime::process_trace::read_settings_or_safe_default(
                    &self.host.runtime_root.path,
                )
                .1
            }
        }
    }

    /// n81 状态里带的“最近几轮”：给实时视图与诊断用（n213 起历史翻页、搜索走 `chat_log_list`，不再把 200 条塞进状态）。
    /// 数据库暂不可读时回退内存缓存。
    fn persisted_chat_traces(&self, view: Option<&moss_voice_server::ServerStatusView>) -> Value {
        let rows = self
            .host
            .db
            .lock()
            .ok()
            .and_then(|db| db.list_voice_chat_logs(STATUS_RECENT_CHAT_TRACES).ok());
        if let Some(rows) = rows {
            return Value::Array(self.chat_log_rows_json(rows, view));
        }
        view.map(|v| serde_json::to_value(&v.debug_traces).unwrap_or_default())
            .unwrap_or_else(|| Value::Array(Vec::new()))
    }

    /// 把数据库里的对话记录补全成界面用的 JSON：内存里的实时字段、该轮录音与真值 / 问题标注。
    /// 状态里的“最近几轮”与 `chat_log_list` 的分页共用，保证两处字段一致。
    pub(super) fn chat_log_rows_json(
        &self,
        rows: Vec<laser_runtime::VoiceChatLogRecord>,
        view: Option<&moss_voice_server::ServerStatusView>,
    ) -> Vec<Value> {
        let trace_root = self
            .host
            .api_service
            .process_trace()
            .map(|t| t.directory_status().dir)
            .unwrap_or_else(|| {
                self.host
                    .runtime_root
                    .path
                    .join(laser_runtime::process_trace::TRACE_DIR)
            });
        let runtime_root = &self.host.runtime_root.path;
        let recent_timings = self.diagnostics.timings();
        let mut trace_index_by_date: std::collections::HashMap<
            String,
            Vec<super::asr_corpus::TraceVoiceEntry>,
        > = std::collections::HashMap::new();
        let items: Vec<Value> = rows
            .into_iter()
            .map(|r| {
                let tools: Vec<moss_voice_server::DebugToolTrace> =
                    serde_json::from_str(&r.tools_json).unwrap_or_default();
                let at_ms = u64::try_from(r.at_ms.max(0)).unwrap_or(0);
                let turn_no = u64::try_from(r.turn.max(0)).unwrap_or(0);
                let date_str = moss_voice_server::local_date_from_ms(at_ms);
                let dev_short = moss_voice_server::device_short(&r.device_id);
                let bare_stem = format!("{dev_short}-t{turn_no}-user");
                let mem_trace = view.and_then(|v| {
                    v.debug_traces
                        .iter()
                        .find(|t| t.session_id == r.session_id && t.turn == turn_no)
                });
                let mem_input_source = mem_trace
                    .map(|t| t.input_source.as_str())
                    .filter(|s| !s.is_empty());
                let mem_trace_audio_file = mem_trace
                    .and_then(|t| t.trace_audio_file.as_deref())
                    .filter(|s| !s.is_empty());
                let default_src = moss_voice_server::classify_turn_input_source(
                    r.simulated && !r.bench_window,
                    false,
                    r.bench_window,
                )
                .0;
                let input_source = mem_input_source.unwrap_or(default_src);

                let day_entries =
                    trace_index_by_date
                        .entry(date_str.clone())
                        .or_insert_with(|| {
                            super::asr_corpus::index_trace_voice_wavs(
                                &trace_root,
                                runtime_root,
                                &date_str,
                            )
                            .unwrap_or_default()
                        });
                let matched_trace = super::asr_corpus::match_trace_voice_wav(
                    day_entries,
                    &dev_short,
                    turn_no,
                    at_ms,
                    mem_trace_audio_file,
                );
                let trace_audio_file = matched_trace.map(|e| e.rel_path.clone());
                let has_audio = matched_trace.is_some();

                let trace_label_stem = matched_trace
                    .map(|e| e.stem.as_str())
                    .unwrap_or(bare_stem.as_str());
                let trace_label_path = trace_root
                    .join(&date_str)
                    .join("voice-files")
                    .join(format!("{trace_label_stem}.label.json"));
                let mut label_val = super::asr_corpus::read_label_json_safe(
                    &trace_root,
                    runtime_root,
                    &trace_label_path,
                );
                if label_val.is_none() && matched_trace.is_some() && trace_label_stem != bare_stem {
                    let fallback_trace_label = trace_root
                        .join(&date_str)
                        .join("voice-files")
                        .join(format!("{bare_stem}.label.json"));
                    label_val = super::asr_corpus::read_label_json_safe(
                        &trace_root,
                        runtime_root,
                        &fallback_trace_label,
                    );
                }
                let reference_text = label_val
                    .as_ref()
                    .and_then(|v| v.get("reference_text"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let label_source = label_val
                    .as_ref()
                    .and_then(|v| v.get("label_source"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let issue = label_val
                    .as_ref()
                    .and_then(|v| v.get("issue"))
                    .filter(|v| v.is_object())
                    .cloned();

                let voice_to_voice_ms = r
                    .voice_to_voice_ms
                    .or_else(|| mem_trace.and_then(|t| t.voice_to_voice_ms));
                let audio_expected = r
                    .audio_expected
                    .or_else(|| mem_trace.and_then(|t| t.audio_expected));
                let mem_timing = recent_timings
                    .iter()
                    .find(|t| t.session_id == r.session_id && t.turn == turn_no);
                let prompt_tokens = mem_trace
                    .and_then(|t| t.prompt_tokens)
                    .or_else(|| mem_timing.and_then(|t| t.prompt_tokens));
                let cached_prompt_tokens = mem_trace
                    .and_then(|t| t.cached_prompt_tokens)
                    .or_else(|| mem_timing.and_then(|t| t.cached_prompt_tokens));

                serde_json::json!({
                    "id": r.id,
                    "at_ms": at_ms,
                    "at": at_ms / 1000,
                    "date": date_str,
                    "device_id": r.device_id,
                    "session_id": r.session_id,
                    "turn": turn_no,
                    "raw_asr": r.raw_asr,
                    "corrected_asr": r.corrected_asr,
                    "tools": tools,
                    "reply": r.reply,
                    "spoken": r.spoken,
                    "outcome": r.outcome,
                    "voice_to_voice_ms": voice_to_voice_ms,
                    "audio_expected": audio_expected,
                    "prompt_tokens": prompt_tokens,
                    "cached_prompt_tokens": cached_prompt_tokens,
                    "truncated": r.truncated,
                    "tools_dropped": usize::try_from(r.tools_dropped.max(0)).unwrap_or(0),
                    "simulated": r.simulated,
                    "bench_window": r.bench_window,
                    "input_source": input_source,
                    "has_audio": has_audio,
                    "trace_audio_file": trace_audio_file,
                    "reference_text": reference_text,
                    "label_source": label_source,
                    "issue": issue,
                })
            })
            .collect();
        items
    }

    /// 启动（或重启）失败都写进诊断记录，界面上的报错弹窗关掉后仍能查到原因。
    /// 当前生效的降级与迁移提示（本地音乐目录不可用、声纹按人记忆未生效、本地主合成已改用备用、`Windows.old` 旧配置模型未迁回）。
    fn warnings(&self, settings: &moss_voice::VoiceSettings) -> Vec<String> {
        let mut out: Vec<String> = [
            &self.music_warning,
            &self.speaker_warning,
            &self.tts_warning,
        ]
        .into_iter()
        .filter_map(|slot| slot.lock().ok().and_then(|warning| warning.clone()))
        .collect();
        if let Some(notice) = &self.windows_old_notice
            && let Some(warning) = notice.warning_text(&self.models, settings)
        {
            out.push(warning);
        }
        out
    }

    /// 诊断包（2026-11-07 n68，`docs/developer/api-contracts.md`“诊断包”一节）：版本、系统、链路、模型名、
    /// 全部保留的事件与覆盖计数、耗时、开启时的排障记录、最近 50 条审批及其结果、最近错误与降级提示、
    /// 本地模型状态。不含密钥、令牌、音频、对话记忆与资料内容；所有文字统一经 [`scrub_bundle`] 脱敏。
    pub fn diagnostics_bundle(&self) -> Value {
        let status = self.status();
        let settings = self.settings();
        let (approvals, approvals_error) =
            match laser_api::approval::ApprovalService::new(self.host.db.clone())
                .list(None, APPROVALS_IN_BUNDLE)
            {
                Ok(rows) => (serde_json::to_value(rows).unwrap_or_default(), Value::Null),
                Err(error) => (
                    Value::Array(Vec::new()),
                    Value::String(format!("审批记录读取失败：{error:?}")),
                ),
            };
        let devices: Vec<Value> = status["devices"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .map(|row| {
                        serde_json::json!({
                            "device_id": row["device_id"],
                            "name": row["name"],
                            "model": row["model"],
                            "firmware_version": row["firmware_version"],
                            "status": row["status"],
                            "last_seen": row["last_seen"],
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let raw_app_log_tail =
            laser_runtime::app_log::read_tail(&self.host.runtime_root.path, APP_LOG_TAIL_BYTES);
        let mut bundle = serde_json::json!({
            "format": "moss-voice-diagnostics",
            "format_version": 2,
            "generated_at_ms": (now() * 1000.0) as u64,
            "app": {
                "name": "MOSS",
                "version": env!("CARGO_PKG_VERSION"),
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
            },
            "link_mode": status["link_mode"],
            "running": status["running"],
            "mode": status["mode"],
            "ports": { "ws": status["ws_port"], "http": status["http_port"] },
            "models": status["models"],
            "jev": status["jev"],
            "local": {
                "ready": status["local"]["ready"],
                "helper_found": status["local"]["helper_found"],
                "helper_running": status["local"]["helper_running"],
                "models": status["local"]["models"],
                "jev_runtime": status["local"]["jev_runtime"],
                "onejev_env": status["local"]["onejev_env"],
                "speech_env": status["local"]["speech_env"],
                "audiocpp_env": status["local"]["audiocpp_env"],
                "tts_clone_configured": status["local"]["tts_clone_ref"]["configured"],
                "laya_env": status["local"]["laya_env"],
                "laya_setup": status["local"]["laya_setup"],
                "asr_model": settings.builtin_local.asr_model,
                "tts_model": match settings.builtin_local.managed_clone_engine() {
                    Some("indextts") => "indextts_2_5",
                    Some(engine) => engine,
                    None => settings.builtin_local.tts_model.as_str(),
                },
                "managed_indextts_ready": status["local"]["managed_indextts_ready"],
                "managed_gpt_sovits_ready": status["local"]["managed_gpt_sovits_ready"],
                "managed_clone_engine": status["local"]["managed_clone_engine"],
                "managed_clone_state": status["local"]["managed_clone_state"],
                "managed_clone_elapsed_secs": status["local"]["managed_clone_elapsed_secs"],
                "managed_clone_error": status["local"]["managed_clone_error"],
                "vad_model": settings.builtin_local.vad_model,
                "kws": settings.builtin_local.kws,
                "kws_model": settings.builtin_local.kws_model,
            },
            "last_error": status["last_error"],
            "warnings": status["warnings"],
            "events": status["events"],
            "events_dropped": status["events_dropped"],
            "timings": status["timings"],
            "latency_summary": status["latency_summary"],
            "debug_enabled": status["debug_enabled"],
            "debug_traces": if status["debug_enabled"].as_bool() == Some(true) {
                status["debug_traces"]
                    .as_array()
                    .map(|items| {
                        Value::Array(
                            items
                                .iter()
                                .take(20)
                                .cloned()
                                .map(|mut item| {
                                    if let Some(obj) = item.as_object_mut() {
                                        obj.remove("reference_text");
                                        obj.remove("label_source");
                                        obj.remove("has_audio");
                                        obj.remove("trace_audio_file");
                                        obj.remove("issue");
                                    }
                                    item
                                })
                                .collect(),
                        )
                    })
                    .unwrap_or_else(|| Value::Array(Vec::new()))
            } else {
                Value::Array(Vec::new())
            },
            "sessions": status["sessions"],
            "devices": devices,
            "approvals": {
                "limit": APPROVALS_IN_BUNDLE,
                "items": approvals,
                "error": approvals_error,
            },
            "app_log_tail": "",
            "included": BUNDLE_INCLUDED,
            "excluded": BUNDLE_EXCLUDED,
        });
        scrub_bundle(&mut bundle);
        bundle["app_log_tail"] = Value::String(scrub_app_log_tail(&raw_app_log_tail));
        bundle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_pass_scrub_bundle_and_log_tail_cover_unified_corpus() {
        let markers_line: String = laser_runtime::redact::STRONG_MARKERS
            .iter()
            .enumerate()
            .map(|(i, m)| format!("{m}=mksecret{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let mut bundle = serde_json::json!({
            "markers": markers_line,
            "auth": "Authorization: Bearer br_secret_1 Basic bs_secret_2",
            "urls": [
                "https://u_sec:p_sec@192.168.50.6:8080/v1?q=query_sec_3",
                "https://example.com/cb#token=frag_sec_4",
                "https://example.com/token=path_sec_5/x",
            ],
            "inline": "sk-synth98765 peer=10.0.0.9",
        });
        scrub_bundle(&mut bundle);
        let dumped = bundle.to_string();
        for i in 0..laser_runtime::redact::STRONG_MARKERS.len() {
            let needle = format!("mksecret{i}");
            assert!(!dumped.contains(&needle), "{needle} leaked in {dumped}");
        }
        for leak in [
            "br_secret_1",
            "bs_secret_2",
            "u_sec:p_sec",
            "192.168.50.6",
            "query_sec_3",
            "frag_sec_4",
            "path_sec_5",
            "sk-synth98765",
            "10.0.0.9",
        ] {
            assert!(!dumped.contains(leak), "{leak} leaked in {dumped}");
        }
        assert_eq!(
            bundle["urls"][2], "https://example.com/token=[REDACTED]/x",
            "URL 路径中的 token=... 段也应被单趟 scrub_diagnostic_text 脱敏"
        );

        let long_prefix = "日志填充".repeat(700);
        let tail = scrub_app_log_tail(&format!(
            "{long_prefix} client_secret=tail_cs_1 https://example.com/token=tail_path_2/x 172.16.0.8"
        ));
        assert!(tail.chars().count() > 2500, "scrub_app_log_tail 不截断长行");
        for leak in ["tail_cs_1", "tail_path_2", "172.16.0.8"] {
            assert!(!tail.contains(leak), "{leak} leaked in {tail}");
        }
        assert!(tail.contains("https://example.com/token=[REDACTED]/x"));
        assert!(tail.contains("<ip>"));
    }
}
