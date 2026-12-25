//! 宿主持有的唯一本机 AI 测试与调试 HTTP 入口（`127.0.0.1:18009`，独立于内置语音服务启停与官方/内置模式）。
//!
//! 分层与安全门禁：
//! - 位于第 4 层宿主 `moss-voice-host`，随桌面程序生命周期存在；语音服务启停或处于官方小智模式时入口保持可用；
//! - 严格绑定 `127.0.0.1`，所有路由经同一 `DebugApiGate` 中间件校验回环来源、精确端口 `Host`、禁 `Origin`、
//!   24 小时有效常量时间 Bearer 令牌与并发上限；
//! - 语音专属路由（`/debug/v1/devices*`、`bench-window`、`turns`、`process-trace`、`tts/*`）由 `moss-voice-server`
//!   交出并动态挂载；语音未启动时返回 503 `voice_service_not_running` + `next_step`。

use std::collections::HashSet;
use std::fs;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use laser_runtime::provider_registry::{
    ALL_SLOT_KINDS, SlotBindingInspection, inspect_slot_binding, parse_slot_kind,
    provider_api_key_secret_name, provider_binding_scope_secret_name, read_provider_record,
    read_registry_snapshot, verify_provider_outbound_target,
};
use moss_ai_protocol::capability::ModelCapability;
use moss_ai_protocol::catalog::{
    requires_no_token_plan_for, resolve_slot_effective_url, validate_slot_admission,
};
use moss_ai_protocol::registry::{
    ModelSlotKind, ProviderProtocolFamily, RegistryLifecycleState, SlotBinding,
};
use moss_voice_server::debug_api::{
    DEBUG_JSON_BODY_LIMIT, VoiceHandleProvider, bind_loopback_listener, voice_routes,
    wrap_debug_router,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use super::*;

pub(super) const DEBUG_QUOTA_LIMIT: u32 = 100;
const DEBUG_QUOTA_SCHEMA_VERSION: u32 = 1;
pub(super) const QUOTA_REOPEN_NEXT_STEP: &str = "24 小时 100 次调试配额已用完或配额文件异常，请在 MOSS 桌面端「AI 中心 › AI 测试与验收」重新打开「允许本机 AI 调试注入」开关以重置配额。";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DebugQuotaFile {
    schema_version: u32,
    token_sha256: String,
    limit: u32,
    reserved: u32,
    issued_at: u64,
    expires_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct DebugQuotaSnapshot {
    pub(super) unit: &'static str,
    pub(super) limit: u32,
    pub(super) reserved: u32,
    pub(super) remaining: u32,
}

impl DebugQuotaSnapshot {
    pub(super) fn exhausted() -> Self {
        Self {
            unit: "upstream_requests",
            limit: DEBUG_QUOTA_LIMIT,
            reserved: DEBUG_QUOTA_LIMIT,
            remaining: 0,
        }
    }

    fn from_reserved(limit: u32, reserved: u32) -> Self {
        let clamped = reserved.min(limit);
        Self {
            unit: "upstream_requests",
            limit,
            reserved: clamped,
            remaining: limit.saturating_sub(clamped),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct DebugApiReject {
    pub(super) http_status: u16,
    pub(super) code: &'static str,
    pub(super) message: String,
    pub(super) next_step: String,
    pub(super) retryable: bool,
}

impl DebugApiReject {
    pub(super) fn new(
        http_status: u16,
        code: &'static str,
        message: impl Into<String>,
        next_step: impl Into<String>,
        retryable: bool,
    ) -> Self {
        Self {
            http_status,
            code,
            message: message.into(),
            next_step: next_step.into(),
            retryable,
        }
    }

    pub(super) fn into_response(self) -> Response {
        let status =
            StatusCode::from_u16(self.http_status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (
            status,
            Json(json!({
                "error": self.code,
                "message": self.message,
                "next_step": self.next_step,
                "retryable": self.retryable,
            })),
        )
            .into_response()
    }
}

pub(super) struct CancelOnDrop(tokio::sync::watch::Sender<bool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        let _ = self.0.send(true);
    }
}

/// 调试接口错误与警告文案统一脱敏并截短（移除凭据、URL、本机绝对路径与 IP，上限 240 字符）。
pub(super) fn scrub_and_truncate_debug_text(raw: &str, max_chars: usize) -> String {
    let scrubbed = laser_runtime::redact::scrub_diagnostic_text(raw);
    let cleaned = strip_urls_and_local_paths(&scrubbed);
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_owned()
    } else {
        let prefix: String = trimmed.chars().take(max_chars).collect();
        format!("{prefix}…")
    }
}

fn strip_urls_and_local_paths(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (idx, token) in input.split_whitespace().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let lower = token.to_ascii_lowercase();
        if lower.contains("http://")
            || lower.contains("https://")
            || lower.contains("ws://")
            || lower.contains("wss://")
        {
            out.push_str("<url>");
        } else if token.starts_with("/Users/")
            || token.starts_with("/home/")
            || token.starts_with("/private/")
            || token.starts_with("/var/")
            || token.starts_with("/tmp/")
            || (token.len() >= 3
                && token.as_bytes()[0].is_ascii_alphabetic()
                && token.as_bytes()[1] == b':'
                && matches!(token.as_bytes()[2], b'\\' | b'/'))
        {
            out.push_str("<path>");
        } else {
            out.push_str(token);
        }
    }
    out
}

fn url_is_loopback(raw: &str) -> bool {
    reqwest::Url::parse(raw.trim())
        .ok()
        .and_then(|u| u.host_str().map(moss_ai_protocol::ssrf::is_loopback_host))
        .unwrap_or(false)
}

/// 槽位最坏上游请求次数（不含免计费槽位/协议；免计费由 [`slot_may_bill_and_reserve`] 归零）。
pub(super) const fn slot_worst_case_requests(slot: ModelSlotKind) -> u32 {
    match slot {
        ModelSlotKind::DrawText | ModelSlotKind::VoiceLlm | ModelSlotKind::VoiceVision => 2,
        ModelSlotKind::VoiceAsr
        | ModelSlotKind::VoiceTts
        | ModelSlotKind::VoiceJev
        | ModelSlotKind::LaserFeedback => 1,
        ModelSlotKind::DrawImage => 0,
    }
}

/// 统一判定 `(slot, protocol, base_url)` 的 `may_bill`（`"yes"|"no"|"unknown"`）与预扣次数 `reserve`。
/// - `draw_image` 只做免费账号/列表检查 -> `("no", 0)`；
/// - `edge_tts` 免密免费 -> `("no", 0)`；
/// - `local_gateway`、`gpt_sovits` 或回环端点无法确定是否转云计费 -> `("unknown", worst_case)`（按收费预扣）；
/// - 商业云端协议 -> `("yes", worst_case)`。
pub(super) fn slot_may_bill_and_reserve(
    slot: ModelSlotKind,
    protocol: ProviderProtocolFamily,
    base_url: &str,
) -> (&'static str, u32) {
    if slot == ModelSlotKind::DrawImage || protocol == ProviderProtocolFamily::EdgeTts {
        return ("no", 0);
    }
    let reserve = slot_worst_case_requests(slot);
    let may_bill = match protocol {
        ProviderProtocolFamily::LocalGateway | ProviderProtocolFamily::GptSovits => "unknown",
        _ if url_is_loopback(base_url) => "unknown",
        _ => "yes",
    };
    (may_bill, reserve)
}

fn model_matches_slot_capability(
    slot: ModelSlotKind,
    protocol: ProviderProtocolFamily,
    caps: &[ModelCapability],
    is_manual_or_bound: bool,
) -> bool {
    match slot {
        ModelSlotKind::VoiceJev | ModelSlotKind::LaserFeedback => {
            if protocol == ProviderProtocolFamily::LocalGateway {
                caps.is_empty() || caps.contains(&ModelCapability::Chat)
            } else {
                true
            }
        }
        ModelSlotKind::VoiceTts
            if !matches!(
                protocol,
                ProviderProtocolFamily::OpenRouter
                    | ProviderProtocolFamily::DashScope
                    | ProviderProtocolFamily::OpenAiCompat
                    | ProviderProtocolFamily::GeminiNative
                    | ProviderProtocolFamily::LocalGateway
            ) =>
        {
            true
        }
        ModelSlotKind::VoiceAsr
            if !matches!(
                protocol,
                ProviderProtocolFamily::OpenRouter
                    | ProviderProtocolFamily::DashScope
                    | ProviderProtocolFamily::OpenAiCompat
                    | ProviderProtocolFamily::GeminiNative
                    | ProviderProtocolFamily::LocalGateway
            ) =>
        {
            true
        }
        _ => {
            if caps.is_empty() {
                return is_manual_or_bound;
            }
            match slot {
                ModelSlotKind::DrawImage => {
                    caps.contains(&ModelCapability::ImageGen)
                        || caps.contains(&ModelCapability::ImageEdit)
                }
                ModelSlotKind::DrawText | ModelSlotKind::VoiceLlm => {
                    caps.contains(&ModelCapability::Chat)
                }
                ModelSlotKind::VoiceVision => caps.contains(&ModelCapability::Vision),
                ModelSlotKind::VoiceTts => caps.contains(&ModelCapability::Tts),
                ModelSlotKind::VoiceAsr => caps.contains(&ModelCapability::Asr),
                ModelSlotKind::VoiceJev | ModelSlotKind::LaserFeedback => true,
            }
        }
    }
}

fn provider_credential_usable_for_slot(
    db: &laser_runtime::RuntimeDb,
    slot: ModelSlotKind,
    record: &moss_ai_protocol::registry::ModelProviderRecord,
) -> Result<bool, String> {
    if !record.enabled {
        return Ok(false);
    }
    let key_name = provider_api_key_secret_name(&record.id);
    let scope_name = provider_binding_scope_secret_name(&record.id);
    let api_key = db
        .get_secret(&key_name)
        .map_err(|e| format!("读取供应商密钥失败：{e:?}"))?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let stored_scope = db
        .get_secret(&scope_name)
        .map_err(|e| format!("读取供应商密钥范围失败：{e:?}"))?
        .and_then(|s| {
            serde_json::from_str::<moss_ai_protocol::registry::CredentialBindingScope>(&s).ok()
        });

    if let Some(ref key) = api_key {
        if record.protocol == ProviderProtocolFamily::EdgeTts {
            return Ok(false);
        }
        if stored_scope.as_ref() != Some(&record.binding_scope) {
            return Ok(false);
        }
        if requires_no_token_plan_for(slot, record.protocol) && key.starts_with("sk-sp-") {
            return Ok(false);
        }
        return Ok(true);
    }
    if stored_scope.is_some() {
        return Ok(false);
    }
    let allow_anon = record.protocol == ProviderProtocolFamily::EdgeTts
        || (record.key_requirement == moss_ai_protocol::registry::KeyRequirement::Optional
            && (record.protocol == ProviderProtocolFamily::LocalGateway
                || record.protocol == ProviderProtocolFamily::GptSovits
                || url_is_loopback(&record.base_url)));
    Ok(allow_anon)
}

#[derive(Clone)]
struct HostAiTestState {
    builtin: std::sync::Weak<BuiltinVoice>,
}

impl HostAiTestState {
    fn upgrade(&self) -> Result<Arc<BuiltinVoice>, Response> {
        self.builtin.upgrade().ok_or_else(|| {
            DebugApiReject::new(
                503,
                "host_unavailable",
                "MOSS 语音宿主正在关闭或未初始化",
                "请确认 MOSS 桌面端正在运行后重试。",
                false,
            )
            .into_response()
        })
    }
}

#[derive(Deserialize)]
struct ModelsQuery {
    #[serde(default)]
    slot: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DebugSlotTestRequest {
    #[serde(default)]
    accept_cost: bool,
    #[serde(default)]
    provider_id: Option<String>,
    #[serde(default)]
    model_id: Option<String>,
}

async fn get_manifest(State(state): State<HostAiTestState>) -> Response {
    let builtin = match state.upgrade() {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    match tokio::task::spawn_blocking(move || builtin.build_debug_manifest()).await {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(_) => DebugApiReject::new(
            500,
            "manifest_failed",
            "读取调试清单任务异常中断",
            "请重试。",
            true,
        )
        .into_response(),
    }
}

async fn get_ai_models(
    State(state): State<HostAiTestState>,
    Query(query): Query<ModelsQuery>,
) -> Response {
    let builtin = match state.upgrade() {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let Some(slot_raw) = query
        .slot
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return DebugApiReject::new(
            400,
            "invalid_slot",
            "缺少必填查询参数 slot",
            "请传入 8 个合法槽位之一（如 ?slot=voice_llm）。",
            false,
        )
        .into_response();
    };
    let Some(slot) = parse_slot_kind(slot_raw) else {
        return DebugApiReject::new(
            400,
            "invalid_slot",
            format!("未知槽位：{slot_raw}"),
            "请传入 8 个合法槽位之一（draw_image/draw_text/laser_feedback/voice_llm/voice_vision/voice_tts/voice_asr/voice_jev）。",
            false,
        )
        .into_response();
    };
    match tokio::task::spawn_blocking(move || builtin.list_debug_slot_models(slot)).await {
        Ok(Ok(value)) => (StatusCode::OK, Json(value)).into_response(),
        Ok(Err(reject)) => reject.into_response(),
        Err(_) => DebugApiReject::new(
            500,
            "models_list_failed",
            "读取槽位候选模型列表任务异常中断",
            "请重试。",
            true,
        )
        .into_response(),
    }
}

async fn post_ai_slot_test(
    State(state): State<HostAiTestState>,
    Path(slot_raw): Path<String>,
    body: Bytes,
) -> Response {
    let builtin = match state.upgrade() {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let Some(slot) = parse_slot_kind(&slot_raw) else {
        return DebugApiReject::new(
            400,
            "invalid_slot",
            format!("未知槽位：{slot_raw}"),
            "请传入 8 个合法槽位之一。",
            false,
        )
        .into_response();
    };
    let req: DebugSlotTestRequest = match serde_json::from_slice(&body) {
        Ok(parsed) => parsed,
        Err(err) => {
            return DebugApiReject::new(
                400,
                "invalid_request",
                format!("请求体 JSON 不合法或包含未知字段：{err}"),
                "请仅传入 {accept_cost, provider_id?, model_id?}。",
                false,
            )
            .into_response();
        }
    };
    let explicit_target = match (req.provider_id, req.model_id) {
        (None, None) => None,
        (Some(pid), Some(mid)) => {
            let pid = pid.trim().to_owned();
            let mid = mid.trim().to_owned();
            if pid.is_empty() || mid.is_empty() {
                return DebugApiReject::new(
                    400,
                    "invalid_request",
                    "provider_id 与 model_id 均不能为空字符串",
                    "请同时提供非空的 provider_id 与 model_id，或两者都不传以测试当前绑定。",
                    false,
                )
                .into_response();
            }
            Some((pid, mid))
        }
        _ => {
            return DebugApiReject::new(
                400,
                "invalid_request",
                "provider_id 与 model_id 必须同时提供或同时省略",
                "可先调用 GET /debug/v1/ai/models?slot=... 查出完整的 provider_id 与 model_id。",
                false,
            )
            .into_response();
        }
    };

    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let _cancel_on_drop = CancelOnDrop(cancel_tx);
    let accept_cost = req.accept_cost;

    match tokio::task::spawn_blocking(move || {
        builtin.execute_debug_slot_test(slot, accept_cost, explicit_target, cancel_rx)
    })
    .await
    {
        Ok(Ok(value)) => (StatusCode::OK, Json(value)).into_response(),
        Ok(Err(reject)) => reject.into_response(),
        Err(_) => DebugApiReject::new(
            500,
            "slot_test_aborted",
            "模型测试任务异常中断",
            "请重试。",
            true,
        )
        .into_response(),
    }
}

pub(super) struct AiTestBusyGuard {
    flag: Arc<AtomicBool>,
}

impl Drop for AiTestBusyGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
    }
}

fn token_fingerprint_hex(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) struct DebugListenerHandle {
    pub(super) port: u16,
    stop_tx: tokio::sync::watch::Sender<bool>,
    expires_tx: tokio::sync::watch::Sender<u64>,
}

impl DebugListenerHandle {
    pub(super) fn update_expires_at(&self, expires_at: u64) {
        let _ = self.expires_tx.send(expires_at);
    }

    pub(super) fn signal_stop(&self) {
        let _ = self.stop_tx.send(true);
    }
}

struct ClearHostDebugPortOnDrop {
    flag: Arc<AtomicU16>,
    port: u16,
    on_exit: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Drop for ClearHostDebugPortOnDrop {
    fn drop(&mut self) {
        if self
            .flag
            .compare_exchange(self.port, 0, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
            && let Some(cb) = self.on_exit.take()
        {
            cb();
        }
    }
}

fn host_debug_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("moss-debug-api")
            .enable_all()
            .build()
            .expect("moss-debug-api tokio runtime")
    })
}

fn unix_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl BuiltinVoice {
    /// 构建宿主侧完整调试路由（挂载 manifest / ai/models / ai/slots/{slot}/test 与语音路由）。
    fn build_host_debug_router(&self, actual_port: u16) -> Router {
        let server_slot = self.server.clone();
        let voice_provider: VoiceHandleProvider = Arc::new(move || {
            server_slot
                .lock()
                .ok()
                .and_then(|guard| guard.as_ref().map(VoiceServer::debug_voice_handle))
        });
        let host_state = HostAiTestState {
            builtin: self.self_weak.clone(),
        };
        let host_routes = Router::new()
            .route("/debug/v1/manifest", get(get_manifest))
            .route("/debug/v1/ai/models", get(get_ai_models))
            .route("/debug/v1/ai/slots/{slot}/test", post(post_ai_slot_test))
            .layer(DefaultBodyLimit::max(DEBUG_JSON_BODY_LIMIT))
            .with_state(host_state);
        let routes = host_routes.merge(voice_routes(voice_provider));
        wrap_debug_router(routes, self.debug_gate.clone(), actual_port)
    }

    pub(super) fn is_ai_test_busy(&self) -> bool {
        self.ai_test_busy.load(Ordering::Acquire) || self.chain_test_lock.try_lock().is_err()
    }

    /// 评估语音 5 步整链（在当前配置下，假设免麦合成种子录音时的最坏云端请求数与可用性）。
    pub(super) fn preview_chain_test_plan(
        &self,
        local_override: Option<&moss_voice::settings::BuiltinLocal>,
        override_forces_local_tts: bool,
        has_recording: bool,
    ) -> (bool, Option<String>, Option<String>, &'static str, u32) {
        let settings = self.settings();
        let local = local_override.unwrap_or(&settings.builtin_local);
        let colab = self.active_colab(&settings).ok().flatten();
        let colab_takes_tts = colab.is_some() && !override_forces_local_tts;

        let installed = |kind: ModelKind, id: &str| {
            local_models::spec_of(id, kind)
                .is_some_and(|spec| self.models.path_if_installed(spec.id).is_some())
        };

        // ASR
        let asr_local_ok = local.asr && installed(ModelKind::Asr, &local.asr_model);
        let (asr_ok, asr_err, asr_bill, asr_cost) = if asr_local_ok {
            (true, None, "no", 0u32)
        } else {
            match self.inspect_voice_slot_binding(ModelSlotKind::VoiceAsr) {
                Ok(SlotBindingInspection::RegistryRef {
                    valid: true,
                    protocol,
                    base_url,
                    ..
                }) => {
                    let (bill, _) =
                        slot_may_bill_and_reserve(ModelSlotKind::VoiceAsr, protocol, &base_url);
                    (true, None, bill, if bill == "no" { 0 } else { 2 })
                }
                Ok(SlotBindingInspection::RegistryRef {
                    valid: false,
                    reason,
                    ..
                }) => (
                    false,
                    Some(reason.unwrap_or_else(|| "云端语音识别槽当前不可用".into())),
                    "unknown",
                    2,
                ),
                Ok(SlotBindingInspection::Unbound { .. }) => (
                    false,
                    Some("语音识别尚未配置（未启用已下载的本地识别且未绑定 voice_asr 槽）".into()),
                    "unknown",
                    2,
                ),
                Err(err) => (false, Some(err.message), "unknown", 2),
            }
        };

        // Jev（未启用或未绑定云端 Jev 时可跳过，不阻塞整链）
        let jev_local_id = moss_voice::settings::validate_jev_model(&local.jev_model)
            .ok()
            .and_then(|m| moss_voice::settings::canonical_local_jev_model(&m));
        let (jev_bill, jev_cost) = if !local.jev_filter_enabled || jev_local_id.is_some() {
            ("no", 0u32)
        } else {
            match self.inspect_voice_slot_binding(ModelSlotKind::VoiceJev) {
                Ok(SlotBindingInspection::RegistryRef {
                    valid: true,
                    protocol,
                    base_url,
                    ..
                }) => slot_may_bill_and_reserve(ModelSlotKind::VoiceJev, protocol, &base_url),
                _ => ("no", 0u32),
            }
        };

        // LLM
        let (llm_ok, llm_err, llm_bill, llm_cost) = if colab.is_some() {
            (true, None, "yes", 3u32)
        } else {
            match self.inspect_voice_slot_binding(ModelSlotKind::VoiceLlm) {
                Ok(SlotBindingInspection::RegistryRef {
                    valid: true,
                    protocol,
                    base_url,
                    ..
                }) => {
                    let (bill, _) =
                        slot_may_bill_and_reserve(ModelSlotKind::VoiceLlm, protocol, &base_url);
                    (true, None, bill, if bill == "no" { 0 } else { 3 })
                }
                Ok(SlotBindingInspection::RegistryRef {
                    valid: false,
                    reason,
                    ..
                }) => (
                    false,
                    Some(reason.unwrap_or_else(|| "语音对话大模型槽当前不可用".into())),
                    "unknown",
                    3,
                ),
                Ok(SlotBindingInspection::Unbound { .. }) => (
                    false,
                    Some("语音对话大模型尚未绑定（voice_llm）".into()),
                    "unknown",
                    3,
                ),
                Err(err) => (false, Some(err.message), "unknown", 3),
            }
        };

        // TTS & 种子录音
        let tts_local_ok = local.tts && installed(ModelKind::Tts, &local.tts_model);
        let managed_clone = !colab_takes_tts && local.managed_clone_active();
        let (tts_ok, tts_err, tts_bill, tts_cost, seed_cost) = if colab_takes_tts {
            (true, None, "yes", 3u32, u32::from(!has_recording))
        } else if managed_clone || tts_local_ok {
            (true, None, "no", 0u32, 0u32)
        } else {
            match self.inspect_voice_slot_binding(ModelSlotKind::VoiceTts) {
                Ok(SlotBindingInspection::RegistryRef {
                    valid: true,
                    protocol,
                    base_url,
                    ..
                }) => {
                    let (bill, _) =
                        slot_may_bill_and_reserve(ModelSlotKind::VoiceTts, protocol, &base_url);
                    if bill == "no" {
                        (true, None, "no", 0u32, 0u32)
                    } else {
                        (true, None, bill, 3u32, u32::from(!has_recording))
                    }
                }
                Ok(SlotBindingInspection::RegistryRef {
                    valid: false,
                    reason,
                    ..
                }) => (
                    false,
                    Some(reason.unwrap_or_else(|| "云端语音合成槽当前不可用".into())),
                    "unknown",
                    3,
                    u32::from(!has_recording),
                ),
                Ok(SlotBindingInspection::Unbound { .. }) => (
                    false,
                    Some("语音合成尚未配置（未启用已下载的本地合成且未绑定 voice_tts 槽）".into()),
                    "unknown",
                    3,
                    u32::from(!has_recording),
                ),
                Err(err) => (
                    false,
                    Some(err.message),
                    "unknown",
                    3,
                    u32::from(!has_recording),
                ),
            }
        };

        let reserve = seed_cost + asr_cost + jev_cost + llm_cost + tts_cost;
        let bills = [asr_bill, jev_bill, llm_bill, tts_bill];
        let may_bill = if reserve == 0 {
            "no"
        } else if bills.contains(&"yes") {
            "yes"
        } else {
            "unknown"
        };

        if let Some(reason) = asr_err.or(llm_err).or(tts_err) {
            (
                false,
                Some(scrub_and_truncate_debug_text(&reason, 200)),
                Some(
                    "请在 MOSS 桌面端「AI 中心」或「语音中心」配置好识别、大模型与合成后再测整链。"
                        .into(),
                ),
                may_bill,
                reserve,
            )
        } else {
            let available = asr_ok && llm_ok && tts_ok;
            (available, None, None, may_bill, reserve)
        }
    }

    pub(super) fn build_debug_manifest(&self) -> Value {
        let gate_snap = self.debug_gate.snapshot();
        let quota = gate_snap
            .token
            .as_deref()
            .map(|tok| self.read_debug_quota_snapshot_for_token(tok))
            .unwrap_or_else(DebugQuotaSnapshot::exhausted);
        let voice_running = self.running();
        let laser_job_active = self.probe_active_laser_job();
        let voice_turn_active = self.has_active_voice_turn();
        let test_running = self.is_ai_test_busy();

        let slots: Vec<Value> = {
            let db_guard = self.host.db.lock().ok();
            ALL_SLOT_KINDS
                .into_iter()
                .map(|slot| {
                    let Some(db) = db_guard.as_ref() else {
                        return json!({
                            "slot": slot.as_str(),
                            "bound": false,
                            "provider_id": Value::Null,
                            "provider_name": Value::Null,
                            "model_id": Value::Null,
                            "protocol": Value::Null,
                            "may_bill": if slot == ModelSlotKind::DrawImage { "no" } else { "unknown" },
                            "reserve": slot_worst_case_requests(slot),
                            "available": false,
                            "unavailable_reason": "运行时数据库暂不可读",
                            "next_step": "请检查 MOSS 桌面端运行状态后重试。",
                        });
                    };
                    match inspect_slot_binding(db, slot) {
                        Ok(SlotBindingInspection::Unbound { .. }) => json!({
                            "slot": slot.as_str(),
                            "bound": false,
                            "provider_id": Value::Null,
                            "provider_name": Value::Null,
                            "model_id": Value::Null,
                            "protocol": Value::Null,
                            "may_bill": if slot == ModelSlotKind::DrawImage { "no" } else { "unknown" },
                            "reserve": slot_worst_case_requests(slot),
                            "available": false,
                            "unavailable_reason": format!("槽位 {} 尚未绑定模型", slot.as_str()),
                            "next_step": "请在 MOSS 桌面端「AI 中心」为该槽位绑定模型后再测。",
                        }),
                        Ok(SlotBindingInspection::RegistryRef {
                            provider_id,
                            provider_name,
                            protocol,
                            base_url,
                            model_id,
                            valid,
                            reason,
                            ..
                        }) => {
                            let (may_bill, reserve) =
                                slot_may_bill_and_reserve(slot, protocol, &base_url);
                            let unavailable_reason = (!valid).then(|| {
                                scrub_and_truncate_debug_text(
                                    reason.as_deref().unwrap_or("该槽位当前不可用"),
                                    200,
                                )
                            });
                            let next_step = (!valid).then(|| {
                                "请在 MOSS 桌面端「AI 中心」检查该供应商状态与密钥并重新保存绑定。"
                                    .to_owned()
                            });
                            json!({
                                "slot": slot.as_str(),
                                "bound": true,
                                "provider_id": provider_id,
                                "provider_name": provider_name,
                                "model_id": model_id,
                                "protocol": protocol.as_str(),
                                "may_bill": may_bill,
                                "reserve": reserve,
                                "available": valid,
                                "unavailable_reason": unavailable_reason,
                                "next_step": next_step,
                            })
                        }
                        Err(err) => json!({
                            "slot": slot.as_str(),
                            "bound": false,
                            "provider_id": Value::Null,
                            "provider_name": Value::Null,
                            "model_id": Value::Null,
                            "protocol": Value::Null,
                            "may_bill": if slot == ModelSlotKind::DrawImage { "no" } else { "unknown" },
                            "reserve": slot_worst_case_requests(slot),
                            "available": false,
                            "unavailable_reason": scrub_and_truncate_debug_text(&err.user_message(), 200),
                            "next_step": "请在 MOSS 桌面端「AI 中心」修复供应商账本配置。",
                        }),
                    }
                })
                .collect()
        };

        let (chain_avail, chain_reason, chain_next, chain_bill, chain_reserve) =
            self.preview_chain_test_plan(None, false, false);
        let voice_unavailable = (!voice_running).then(|| "内置语音服务未运行".to_owned());
        let voice_next_step = (!voice_running)
            .then(|| "请在 MOSS 桌面端「语音中心 › 服务」启动内置语音服务。".to_owned());

        let tests = vec![
            json!({
                "id": "ai.slot",
                "domain": "ai",
                "method": "POST",
                "path": "/debug/v1/ai/slots/{slot}/test",
                "risk": "safe",
                "may_bill": "unknown",
                "reserve": 2,
                "available": true,
                "unavailable_reason": Value::Null,
                "next_step": Value::Null,
            }),
            json!({
                "id": "ai.chain",
                "domain": "voice",
                "method": "POST",
                "path": "/debug/v1/voice/chain-test",
                "risk": "safe",
                "may_bill": chain_bill,
                "reserve": chain_reserve,
                "available": chain_avail,
                "unavailable_reason": chain_reason,
                "next_step": chain_next,
            }),
            json!({
                "id": "voice.tts",
                "domain": "voice",
                "method": "POST",
                "path": "/debug/v1/tts/synthesize",
                "risk": "safe",
                "may_bill": "no",
                "reserve": 0,
                "available": voice_running,
                "unavailable_reason": voice_unavailable,
                "next_step": voice_next_step,
            }),
            json!({
                "id": "voice.live",
                "domain": "voice",
                "method": "POST",
                "path": "/debug/v1/devices/{device_id}/inject",
                "risk": "real_device",
                "may_bill": "yes",
                "reserve": 0,
                "available": voice_running,
                "unavailable_reason": voice_unavailable,
                "next_step": voice_next_step,
            }),
        ];

        json!({
            "schema_version": 1,
            "app_version": env!("CARGO_PKG_VERSION"),
            "expires_at": gate_snap.expires_at,
            "voice_service_running": voice_running,
            "busy": {
                "test_running": test_running,
                "voice_turn_active": voice_turn_active,
                "laser_job_active": laser_job_active,
            },
            "quota": quota,
            "slots": slots,
            "tests": tests,
        })
    }

    pub(super) fn list_debug_slot_models(
        &self,
        slot: ModelSlotKind,
    ) -> Result<Value, DebugApiReject> {
        let db = self.host.db.lock().map_err(|_| {
            DebugApiReject::new(
                500,
                "db_lock_failed",
                "运行时数据库锁失败",
                "请重试。",
                true,
            )
        })?;
        let snapshot = read_registry_snapshot(&db).map_err(|err| {
            DebugApiReject::new(
                503,
                "registry_corrupted",
                scrub_and_truncate_debug_text(&err.user_message(), 200),
                "请在 MOSS 桌面端「AI 中心」修复供应商账本。",
                false,
            )
        })?;
        if snapshot.lifecycle == RegistryLifecycleState::Uninitialized {
            return Ok(json!({
                "slot": slot.as_str(),
                "models": [],
            }));
        }

        let bound_pair: Option<(String, String)> = match snapshot.slots.get(slot.as_str()) {
            Some(SlotBinding::RegistryRef {
                provider_id,
                model_id,
                ..
            }) => Some((provider_id.clone(), model_id.clone())),
            _ => None,
        };

        let mut models = Vec::new();
        for provider in &snapshot.providers {
            let record = &provider.record;
            if !record.enabled {
                continue;
            }
            if !provider_credential_usable_for_slot(&db, slot, record).unwrap_or(false) {
                continue;
            }
            let (may_bill, reserve) =
                slot_may_bill_and_reserve(slot, record.protocol, &record.base_url);
            let mut seen_ids = HashSet::new();

            let mut maybe_push = |model_id: &str,
                                  caps: &[ModelCapability],
                                  is_manual_or_bound: bool| {
                if !seen_ids.insert(model_id.to_owned()) {
                    return;
                }
                if validate_slot_admission(slot, record.protocol, &record.base_url, model_id)
                    .is_err()
                {
                    return;
                }
                if slot == ModelSlotKind::DrawImage
                    && record.protocol == ProviderProtocolFamily::DashScope
                    && moss_ai_protocol::image_async_task::resolve_dashscope_image_route(
                        model_id, false,
                    )
                    .is_err()
                {
                    return;
                }
                if !model_matches_slot_capability(slot, record.protocol, caps, is_manual_or_bound) {
                    return;
                }
                models.push(json!({
                    "provider_id": record.id,
                    "provider_name": record.name,
                    "model_id": model_id,
                    "protocol": record.protocol.as_str(),
                    "may_bill": may_bill,
                    "reserve": reserve,
                }));
            };

            for m in &provider.models {
                let is_manual_or_bound = m.source
                    == moss_ai_protocol::capability::ProviderModelSource::Manual
                    || bound_pair
                        .as_ref()
                        .is_some_and(|(bp, bm)| bp == &record.id && bm == &m.id);
                let caps = m
                    .capability_overrides
                    .as_deref()
                    .unwrap_or(&m.detected_capabilities);
                maybe_push(&m.id, caps, is_manual_or_bound);
            }
            if let Some((bp, bm)) = bound_pair.as_ref()
                && bp == &record.id
            {
                maybe_push(bm, &[], true);
            }
        }

        Ok(json!({
            "slot": slot.as_str(),
            "models": models,
        }))
    }

    pub(super) fn execute_debug_slot_test(
        &self,
        slot: ModelSlotKind,
        accept_cost: bool,
        explicit_target: Option<(String, String)>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) -> Result<Value, DebugApiReject> {
        let _busy_guard = self.try_acquire_ai_test_guard()?;
        self.check_no_active_laser_or_voice()?;

        // 1. 解析并核验目标供应商与模型（纯本地校验，0 次发网、0 次预扣）
        let (provider_id, model_id, protocol, base_url) = {
            let db = self.host.db.lock().map_err(|_| {
                DebugApiReject::new(
                    500,
                    "db_lock_failed",
                    "运行时数据库锁失败",
                    "请重试。",
                    true,
                )
            })?;
            let forbid_ports = self.host.api_service.forbid_loopback_ports();
            if let Some((req_pid, req_mid)) = explicit_target {
                let record = read_provider_record(&db, &req_pid)
                    .map_err(|err| {
                        DebugApiReject::new(
                            400,
                            "invalid_request",
                            scrub_and_truncate_debug_text(&err.user_message(), 200),
                            "请核对 provider_id 格式后重试。",
                            false,
                        )
                    })?
                    .ok_or_else(|| {
                        DebugApiReject::new(
                            404,
                            "model_not_found",
                            format!("找不到供应商 {req_pid}"),
                            "可调用 GET /debug/v1/ai/models?slot=... 查看可用供应商与模型。",
                            false,
                        )
                    })?;
                if !record.enabled {
                    return Err(DebugApiReject::new(
                        409,
                        "slot_unavailable",
                        format!("供应商「{}」已停用", record.name),
                        "请在 MOSS 桌面端「AI 中心」启用该供应商或换用其他可用供应商。",
                        false,
                    ));
                }
                if let Err(msg) =
                    validate_slot_admission(slot, record.protocol, &record.base_url, &req_mid)
                {
                    return Err(DebugApiReject::new(
                        400,
                        "invalid_request",
                        scrub_and_truncate_debug_text(&msg, 200),
                        "可调用 GET /debug/v1/ai/models?slot=... 查看可用于该槽位的模型。",
                        false,
                    ));
                }
                if slot == ModelSlotKind::DrawImage
                    && record.protocol == ProviderProtocolFamily::DashScope
                    && let Err(msg) =
                        moss_ai_protocol::image_async_task::resolve_dashscope_image_route(
                            &req_mid, false,
                        )
                {
                    return Err(DebugApiReject::new(
                        400,
                        "invalid_request",
                        scrub_and_truncate_debug_text(&msg, 200),
                        "该模型不支持作为画板生图槽位模型。",
                        false,
                    ));
                }
                if !provider_credential_usable_for_slot(&db, slot, &record).unwrap_or(false) {
                    return Err(DebugApiReject::new(
                        409,
                        "slot_unavailable",
                        "供应商缺少可用密钥、密钥范围不一致或不支持该槽位的套餐密钥",
                        "请在 MOSS 桌面端「AI 中心」检查该供应商的密钥与地址设置。",
                        false,
                    ));
                }
                let eff_url =
                    resolve_slot_effective_url(slot, record.protocol, &record.base_url, &req_mid)
                        .map_err(|msg| {
                        DebugApiReject::new(
                            400,
                            "invalid_request",
                            scrub_and_truncate_debug_text(&msg, 200),
                            "请检查供应商基础地址与模型名称。",
                            false,
                        )
                    })?;
                verify_provider_outbound_target(&db, &record.id, &eff_url, &forbid_ports, true)
                    .map_err(|err| {
                        DebugApiReject::new(
                            409,
                            "slot_unavailable",
                            scrub_and_truncate_debug_text(&err.user_message(), 200),
                            "请检查供应商地址、密钥或本机自环端口设置。",
                            false,
                        )
                    })?;
                (record.id, req_mid, record.protocol, record.base_url)
            } else {
                match inspect_slot_binding(&db, slot) {
                    Ok(SlotBindingInspection::Unbound { .. }) => {
                        return Err(DebugApiReject::new(
                            409,
                            "slot_unbound",
                            format!("槽位 {} 尚未绑定模型", slot.as_str()),
                            "请在 MOSS 桌面端「AI 中心」为该槽位绑定模型后再测，或同时传入 provider_id 与 model_id。",
                            false,
                        ));
                    }
                    Ok(SlotBindingInspection::RegistryRef {
                        valid: false,
                        reason,
                        ..
                    }) => {
                        return Err(DebugApiReject::new(
                            409,
                            "slot_unavailable",
                            scrub_and_truncate_debug_text(
                                reason.as_deref().unwrap_or("该槽位当前不可用"),
                                200,
                            ),
                            "请在 MOSS 桌面端「AI 中心」修复该槽位绑定后再测。",
                            false,
                        ));
                    }
                    Ok(SlotBindingInspection::RegistryRef {
                        valid: true,
                        provider_id,
                        protocol,
                        base_url,
                        model_id,
                        ..
                    }) => {
                        let eff_url =
                            resolve_slot_effective_url(slot, protocol, &base_url, &model_id)
                                .map_err(|msg| {
                                    DebugApiReject::new(
                                        409,
                                        "slot_unavailable",
                                        scrub_and_truncate_debug_text(&msg, 200),
                                        "请在 MOSS 桌面端「AI 中心」检查该槽位地址配置。",
                                        false,
                                    )
                                })?;
                        verify_provider_outbound_target(
                            &db,
                            &provider_id,
                            &eff_url,
                            &forbid_ports,
                            true,
                        )
                        .map_err(|err| {
                            DebugApiReject::new(
                                409,
                                "slot_unavailable",
                                scrub_and_truncate_debug_text(&err.user_message(), 200),
                                "请在 MOSS 桌面端「AI 中心」检查供应商设置。",
                                false,
                            )
                        })?;
                        (provider_id, model_id, protocol, base_url)
                    }
                    Err(err) => {
                        return Err(DebugApiReject::new(
                            503,
                            "registry_corrupted",
                            scrub_and_truncate_debug_text(&err.user_message(), 200),
                            "请在 MOSS 桌面端「AI 中心」修复供应商账本。",
                            false,
                        ));
                    }
                }
            }
        };

        // 2. 计费确认 + 原子预扣配额（落盘成功才允许发网；预扣不退）
        let (may_bill, reserve) = slot_may_bill_and_reserve(slot, protocol, &base_url);
        if may_bill != "no" && !accept_cost {
            return Err(DebugApiReject::new(
                403,
                "cost_not_accepted",
                format!(
                    "槽位 {}（may_bill={may_bill}，最坏预扣 {reserve} 次请求）可能产生上游费用，未传 accept_cost: true，已拒绝发网",
                    slot.as_str()
                ),
                "征得用户同意后传入 accept_cost: true 重新运行。",
                false,
            ));
        }
        let quota_after = self.reserve_debug_quota(reserve)?;

        // 3. 经 `laser-api` 窄公开方法执行实测（不借 Desktop 通用路由）
        let report = self
            .host
            .api_service
            .run_trusted_ai_slot_test(slot, &provider_id, &model_id, cancel_rx)
            .map_err(|reject| {
                let code: &'static str = match reject.code.as_str() {
                    "test_busy" => "test_busy",
                    "test_cancelled" => "test_cancelled",
                    "voice_probe_unavailable" => "voice_probe_unavailable",
                    "invalid_request" | "invalid_input" => "invalid_request",
                    _ => "slot_unavailable",
                };
                DebugApiReject::new(
                    reject.http_status,
                    code,
                    scrub_and_truncate_debug_text(&reject.message, 200),
                    if reject.retryable {
                        "请稍后重试。"
                    } else {
                        "请检查槽位配置或取消原因后再试。"
                    },
                    reject.retryable,
                )
            })?;

        let stages_val = report.stages.map(|s| {
            json!({
                "headers_ms": s.headers_ms,
                "first_reasoning_ms": s.first_reasoning_ms,
                "tool_call_ms": s.tool_call_ms,
            })
        });
        let warning_val = report
            .warning
            .as_deref()
            .map(|w| scrub_and_truncate_debug_text(w, 240));
        let error_val = report.error.map(|e| {
            json!({
                "code": e.code,
                "category": e.category.as_str(),
                "message": scrub_and_truncate_debug_text(&e.message, 240),
            })
        });

        Ok(json!({
            "ok": report.ok,
            "slot": report.slot.as_str(),
            "provider_id": report.provider_id,
            "provider_name": report.provider_name,
            "model_id": report.model_id,
            "protocol": report.protocol.as_str(),
            "elapsed_ms": report.elapsed_ms,
            "stages": stages_val,
            "http_status": report.http_status,
            "warning": warning_val,
            "error": error_val,
            "quota": quota_after,
        }))
    }

    /// 宿主持有的调试入口实际仍处于监听状态的 OS 端口（直至监听器任务退出释放套接字才清零）。
    pub(super) fn bound_host_debug_api_port(&self) -> Option<u16> {
        if let Ok(slot) = self.debug_listener.lock()
            && let Some(handle) = slot.as_ref()
        {
            return Some(handle.port);
        }
        let live = self.debug_listener_live_port.load(Ordering::SeqCst);
        (live > 0).then_some(live)
    }

    /// 确保宿主持有的 `127.0.0.1` 调试监听正在运行；若已在运行则就地更新过期计时器并复用原端口。
    pub(super) fn ensure_host_debug_listener(
        &self,
        preferred_port: u16,
        expires_at: u64,
    ) -> Result<u16, String> {
        let mut slot = self
            .debug_listener
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(handle) = slot.as_ref() {
            handle.update_expires_at(expires_at);
            return Ok(handle.port);
        }

        let (std_listener, actual_port) = bind_loopback_listener(preferred_port)?;
        let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
        let (expires_tx, mut expires_rx) = tokio::sync::watch::channel(expires_at);
        let app = self.build_host_debug_router(actual_port);
        let gate = self.debug_gate.clone();
        let live_port_flag = self.debug_listener_live_port.clone();
        let on_exit = Some(self.make_on_listener_exit_callback());
        let diagnostics = self.diagnostics.clone();

        live_port_flag.store(actual_port, Ordering::SeqCst);
        host_debug_runtime().spawn(async move {
            let _guard = ClearHostDebugPortOnDrop {
                flag: live_port_flag,
                port: actual_port,
                on_exit,
            };
            match tokio::net::TcpListener::from_std(std_listener) {
                Ok(listener) => {
                    let expiry_gate = gate.clone();
                    let _ = axum::serve(
                        listener,
                        app.into_make_service_with_connect_info::<SocketAddr>(),
                    )
                    .with_graceful_shutdown(async move {
                        loop {
                            let target_exp = *expires_rx.borrow_and_update();
                            let wait_secs = target_exp.saturating_sub(unix_now_secs());
                            let sleep = tokio::time::sleep(Duration::from_secs(wait_secs));
                            tokio::pin!(sleep);
                            let mut backoff = false;
                            tokio::select! {
                                _ = async { let _ = stop_rx.wait_for(|stop| *stop).await; } => break,
                                changed = expires_rx.changed() => {
                                    if changed.is_err() {
                                        break;
                                    }
                                }
                                _ = &mut sleep => {
                                    if expiry_gate.check_expiry() {
                                        break;
                                    }
                                    backoff = true;
                                }
                            }
                            if backoff {
                                // 防止时钟回拨忙等
                                tokio::time::sleep(Duration::from_millis(200)).await;
                            }
                        }
                    })
                    .await;
                }
                Err(error) => diagnostics.push_from(
                    moss_voice_server::DiagSource::Moss,
                    EventRecord::error(DiagCategory::Network, "本机调试入口启动失败")
                        .detail(error.to_string()),
                ),
            }
        });

        *slot = Some(DebugListenerHandle {
            port: actual_port,
            stop_tx,
            expires_tx,
        });
        self.diagnostics.push_from(
            moss_voice_server::DiagSource::Moss,
            EventRecord::info(
                DiagCategory::Config,
                format!("本机 AI 测试与调试入口已开启（仅监听 127.0.0.1:{actual_port}）"),
            ),
        );
        Ok(actual_port)
    }

    /// 停止宿主持有的 `127.0.0.1` 调试监听，并短暂等待套接字释放（供禁用、过期与桌面退出使用）。
    pub(super) fn stop_host_debug_listener(&self) {
        if let Ok(mut slot) = self.debug_listener.lock()
            && let Some(handle) = slot.take()
        {
            handle.signal_stop();
        }
        let wait_until = std::time::Instant::now() + Duration::from_millis(500);
        while self.debug_listener_live_port.load(Ordering::SeqCst) != 0
            && std::time::Instant::now() < wait_until
        {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// 桌面主窗口重新开启调试开关时（签发新令牌）创建全新配额文件（0600 原子写、绑定令牌指纹）。
    pub(super) fn reset_debug_quota_file(
        &self,
        token: &str,
        issued_at: u64,
        expires_at: u64,
    ) -> Result<(), String> {
        let _guard = self
            .debug_quota_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let file = DebugQuotaFile {
            schema_version: DEBUG_QUOTA_SCHEMA_VERSION,
            token_sha256: token_fingerprint_hex(token),
            limit: DEBUG_QUOTA_LIMIT,
            reserved: 0,
            issued_at,
            expires_at,
        };
        write_debug_json_0600(&self.debug_dir(), &self.debug_quota_path(), &file)
    }

    /// 在持有 `debug_quota_lock` 的前提下严格读取并校验配额文件；缺失、符号链接、损坏或指纹不符一律返回 `None`。
    fn read_verified_quota_file_locked(&self, expected_token: &str) -> Option<DebugQuotaFile> {
        let path = self.debug_quota_path();
        if reject_symlink(&path).is_err() {
            return None;
        }
        if let Some(parent) = path.parent()
            && reject_symlink(parent).is_err()
        {
            return None;
        }
        let raw = fs::read_to_string(&path).ok()?;
        let parsed: DebugQuotaFile = serde_json::from_str(&raw).ok()?;
        if parsed.schema_version != DEBUG_QUOTA_SCHEMA_VERSION
            || parsed.limit != DEBUG_QUOTA_LIMIT
            || parsed.reserved > parsed.limit
        {
            return None;
        }
        let expected_fp = token_fingerprint_hex(expected_token);
        if parsed.token_sha256 != expected_fp {
            return None;
        }
        Some(parsed)
    }

    /// 读取当前令牌对应的配额只读快照；配额文件缺失、损坏或指纹不符时按已用完（remaining=0）处理，绝不当成 0 已用。
    pub(super) fn read_debug_quota_snapshot_for_token(&self, token: &str) -> DebugQuotaSnapshot {
        let _guard = self
            .debug_quota_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match self.read_verified_quota_file_locked(token) {
            Some(file) => DebugQuotaSnapshot::from_reserved(file.limit, file.reserved),
            None => DebugQuotaSnapshot::exhausted(),
        }
    }

    /// 在发出可能收费的上游请求**之前**原子预扣 `count` 次配额并同步落盘（0600 原子写）；
    /// 预扣永不退还；文件缺失、损坏、指纹不符、剩余不足或写盘失败时拒绝外发。
    pub(super) fn reserve_debug_quota(
        &self,
        count: u32,
    ) -> Result<DebugQuotaSnapshot, DebugApiReject> {
        let _guard = self
            .debug_quota_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.debug_gate.check_expiry() {
            return Err(DebugApiReject::new(
                401,
                "token_expired",
                "调试令牌已满 24 小时自动作废，请在桌面主窗口重新开启",
                "请在 MOSS 桌面端「AI 中心 › AI 测试与验收」重新开启「允许本机 AI 调试注入」。",
                false,
            ));
        }
        let gate_snap = self.debug_gate.snapshot();
        let Some(token) = gate_snap
            .enabled
            .then_some(gate_snap.token)
            .flatten()
            .filter(|t| !t.is_empty())
        else {
            return Err(DebugApiReject::new(
                403,
                "debug_disabled",
                "本机 AI 调试注入开关未开启",
                "请先在 MOSS 桌面端「AI 中心 › AI 测试与验收」开启「允许本机 AI 调试注入」。",
                false,
            ));
        };
        if count == 0 {
            return Ok(match self.read_verified_quota_file_locked(&token) {
                Some(file) => DebugQuotaSnapshot::from_reserved(file.limit, file.reserved),
                None => DebugQuotaSnapshot::exhausted(),
            });
        }
        let Some(mut file) = self.read_verified_quota_file_locked(&token) else {
            return Err(DebugApiReject::new(
                429,
                "quota_exhausted",
                "24 小时调试配额文件缺失、损坏或与当前令牌不匹配，按已用完拒绝外发",
                QUOTA_REOPEN_NEXT_STEP,
                false,
            ));
        };
        let Some(next_reserved) = file.reserved.checked_add(count) else {
            return Err(DebugApiReject::new(
                429,
                "quota_exhausted",
                "24 小时 100 次调试配额不足",
                QUOTA_REOPEN_NEXT_STEP,
                false,
            ));
        };
        if next_reserved > file.limit {
            return Err(DebugApiReject::new(
                429,
                "quota_exhausted",
                format!(
                    "24 小时调试配额不足（剩余 {}/{}，本次需预扣 {}）",
                    file.limit.saturating_sub(file.reserved),
                    file.limit,
                    count
                ),
                QUOTA_REOPEN_NEXT_STEP,
                false,
            ));
        }
        file.reserved = next_reserved;
        if let Err(err) = write_debug_json_0600(&self.debug_dir(), &self.debug_quota_path(), &file)
        {
            return Err(DebugApiReject::new(
                500,
                "quota_persist_failed",
                format!("调试配额落盘失败，已拒绝发出上游请求：{err}"),
                "检查运行目录磁盘空间与权限后重试。",
                false,
            ));
        }
        Ok(DebugQuotaSnapshot::from_reserved(file.limit, file.reserved))
    }

    /// 抢占调试入口全局单飞互斥锁（全入口同一时间只跑一个测试）。
    pub(super) fn try_acquire_ai_test_guard(&self) -> Result<AiTestBusyGuard, DebugApiReject> {
        if self
            .ai_test_busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(DebugApiReject::new(
                409,
                "test_busy",
                "已有另一项本机调试测试正在运行，请等待完成后重试",
                "等待当前测试结束后再发起下一次请求。",
                true,
            ));
        }
        Ok(AiTestBusyGuard {
            flag: self.ai_test_busy.clone(),
        })
    }

    pub(super) fn probe_active_laser_job(&self) -> Option<bool> {
        #[cfg(test)]
        if let Ok(guard) = self.laser_job_probe_override.lock()
            && let Some(overridden) = *guard
        {
            return overridden;
        }
        laser_host::voice_has_active_laser_job(&self.host.api_service)
    }

    /// 核查是否存在活动/未知激光任务或进行中的真实语音对话；任一成立立即 409 拒绝（0 外发、0 预扣）。
    pub(super) fn check_no_active_laser_or_voice(&self) -> Result<(), DebugApiReject> {
        match self.probe_active_laser_job() {
            Some(false) => {}
            Some(true) => {
                return Err(DebugApiReject::new(
                    409,
                    "laser_job_active",
                    "当前存在活动或待确认停机的激光加工任务，拒绝执行模型/语音调试测试",
                    "等待当前激光加工任务结束并在桌面确认停机后再试。",
                    false,
                ));
            }
            None => {
                return Err(DebugApiReject::new(
                    409,
                    "laser_job_active",
                    "无法读取激光加工任务状态，按保守安全策略拒绝执行调试测试",
                    "请确认 MOSS 后端状态正常且无激光任务后重试。",
                    false,
                ));
            }
        }
        if self.has_active_voice_turn() {
            return Err(DebugApiReject::new(
                409,
                "voice_turn_active",
                "当前有真实语音对话正在进行，请等待本轮对话结束后重试",
                "等待当前语音对话播报完毕后再试。",
                true,
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod stage1_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;

    fn read_debug_token(runtime_dir: &std::path::Path) -> String {
        std::fs::read_to_string(runtime_dir.join(DEBUG_TOKEN_REL))
            .unwrap()
            .trim()
            .to_owned()
    }

    fn blocking_client() -> reqwest::blocking::Client {
        reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap()
    }

    #[test]
    fn host_debug_listener_works_without_voice_service_enforces_exact_host_port_and_protects_loopback()
     {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host.clone())).0.unwrap();

        // 1. 官方小智模式 / 语音服务未启动下打开调试开关：宿主监听器独立就绪
        let enabled = builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        assert_eq!(enabled["debug_inject"]["enabled"], true);
        assert_eq!(enabled["debug_inject"]["active"], true);
        let port = enabled["debug_inject"]["port"]
            .as_u64()
            .expect("语音未启动时宿主调试端口也必须已绑定") as u16;
        assert!(port > 0);
        assert!(
            host.api_service.forbid_loopback_ports().contains(&port),
            "宿主调试端口必须进入自环 SSRF 保护集合"
        );

        let token = read_debug_token(temp.path());
        let base = format!("http://127.0.0.1:{port}");
        let client = blocking_client();

        // 2. 语音未启动时，语音路由返回 503 voice_service_not_running + next_step
        for (method, path, body) in [
            ("GET", "/debug/v1/devices", None),
            ("GET", "/debug/v1/tts/models", None),
            (
                "POST",
                "/debug/v1/bench-window",
                Some(serde_json::json!({"device_id": "d1", "action": "open"})),
            ),
            (
                "POST",
                "/debug/v1/process-trace",
                Some(serde_json::json!({"enabled": false})),
            ),
            (
                "POST",
                "/debug/v1/tts/synthesize",
                Some(serde_json::json!({"model_id": "kokoro", "text": "你好"})),
            ),
        ] {
            let mut req = match method {
                "GET" => client.get(format!("{base}{path}")),
                _ => client.post(format!("{base}{path}")),
            }
            .header("Authorization", format!("Bearer {token}"));
            if let Some(b) = body {
                req = req.json(&b);
            }
            let res = req.send().unwrap();
            assert_eq!(res.status(), 503, "{method} {path} 应返回 503");
            let json: Value = res.json().unwrap();
            assert_eq!(json["error"], "voice_service_not_running");
            assert!(
                json["next_step"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty()),
                "503 响应必须附带 next_step"
            );
        }

        // 3. 精确端口 Host 校验：同回环不同端口或省略端口均 403 host_not_allowed
        let wrong_port = if port == 18009 { 18010 } else { 18009 };
        for bad_host in [format!("127.0.0.1:{wrong_port}"), "127.0.0.1".to_owned()] {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let raw = format!(
                "GET /debug/v1/devices HTTP/1.1\r\nHost: {bad_host}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(raw.as_bytes()).unwrap();
            let mut resp = String::new();
            stream.read_to_string(&mut resp).unwrap();
            assert!(
                resp.starts_with("HTTP/1.1 403"),
                "Host={bad_host} 应返回 403，实际：{resp}"
            );
            assert!(resp.contains("host_not_allowed"), "{resp}");
        }

        // 4. 启动再停止内置语音服务：调试入口不断开、端口不变，语音路由 503 -> 200 -> 503，自环端口始终受保护
        builtin.start().unwrap();
        let after_start = client
            .get(format!("{base}/debug/v1/devices"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .unwrap();
        assert_eq!(
            after_start.status(),
            200,
            "启动语音后原调试端口应立即提供语音路由"
        );
        assert!(
            host.api_service.forbid_loopback_ports().contains(&port),
            "语音运行中宿主调试端口持续受保护"
        );

        // 调试构建下调用真实 DesktopTtsBenchControl（/debug/v1/tts/models 与 /synthesize）不得触发 moss-voice block_on 断言
        let tts_models = client
            .get(format!("{base}/debug/v1/tts/models"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .unwrap();
        assert_eq!(tts_models.status(), 200);
        let tts_synth_missing = client
            .post(format!("{base}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"model_id": "nonexistent_tts", "text": "测试"}))
            .send()
            .unwrap();
        assert_eq!(tts_synth_missing.status(), 404);

        builtin.stop();
        let after_stop = client
            .get(format!("{base}/debug/v1/devices"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .unwrap();
        assert_eq!(
            after_stop.status(),
            503,
            "停止语音服务后原调试入口不断开，语音路由恢复返回 503"
        );
        assert_eq!(
            after_stop.json::<Value>().unwrap()["error"],
            "voice_service_not_running"
        );
        assert!(
            host.api_service.forbid_loopback_ports().contains(&port),
            "停止语音服务后宿主调试端口绝不能从自环保护列表清空"
        );

        // 5. 关闭调试开关后停止监听并解除自环端口占用
        builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
            .unwrap();
        assert!(
            !host.api_service.forbid_loopback_ports().contains(&port),
            "关闭调试开关后应同步移除已释放的调试端口"
        );
        assert!(
            client
                .get(format!("{base}/debug/v1/devices"))
                .header("Authorization", format!("Bearer {token}"))
                .send()
                .is_err(),
            "关闭开关后原调试端口应已停止监听"
        );

        builtin.shutdown();
    }

    #[test]
    fn host_debug_listener_restores_token_across_restart_and_cleans_on_expiry() {
        let temp = tempfile::tempdir().unwrap();
        let client = blocking_client();

        // 第 1 次启动：开启调试开关并关闭宿主（模拟桌面重启）
        let token_before = {
            let host = Arc::new(
                laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
            );
            let builtin = init(Some(host)).0.unwrap();
            let enabled = builtin
                .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
                .unwrap();
            assert_eq!(enabled["debug_inject"]["active"], true);
            let tok = read_debug_token(temp.path());
            builtin.shutdown();
            tok
        };

        // shutdown 后令牌与元数据文件保留，供重启恢复
        assert!(temp.path().join(DEBUG_TOKEN_REL).is_file());
        assert!(temp.path().join(DEBUG_META_REL).is_file());

        // 第 2 次启动（未启动内置语音服务）：init 自动恢复原令牌并拉起监听
        let host2 = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin2 = init(Some(host2.clone())).0.unwrap();
        let st2 = builtin2.status();
        assert_eq!(st2["debug_inject"]["enabled"], true);
        assert_eq!(st2["debug_inject"]["active"], true);
        let port2 = st2["debug_inject"]["port"].as_u64().unwrap() as u16;
        assert!(host2.api_service.forbid_loopback_ports().contains(&port2));

        let res = client
            .get(format!("http://127.0.0.1:{port2}/debug/v1/devices"))
            .header("Authorization", format!("Bearer {token_before}"))
            .send()
            .unwrap();
        assert_eq!(res.status(), 503, "重启恢复的原令牌应通过鉴权并到达路由");

        // 模拟满 24 小时过期：状态同步立即清理开关、停止监听并删档
        builtin2.expire_debug_inject_for_test();
        let after_exp = builtin2.status();
        assert_eq!(after_exp["debug_inject"]["enabled"], false);
        assert_eq!(after_exp["debug_inject"]["active"], false);
        assert!(!temp.path().join(DEBUG_TOKEN_REL).exists());
        assert!(!temp.path().join(DEBUG_META_REL).exists());
        assert!(!host2.api_service.forbid_loopback_ports().contains(&port2));

        builtin2.shutdown();
    }

    fn spawn_counting_wav_tts_server() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_bg = hits.clone();
        let wav = moss_voice_providers::wav::encode_wav(&[1200, -1200, 800, -800], 16_000);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                hits_bg.fetch_add(1, Ordering::SeqCst);
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    wav.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&wav);
            }
        });
        (format!("http://{addr}/v1"), hits)
    }

    #[test]
    fn quota_persists_across_restart_fails_closed_on_tamper_and_caps_concurrent_and_100_requests() {
        use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily, SlotExtras};

        let temp = tempfile::tempdir().unwrap();
        let (tts_url, tts_hits) = spawn_counting_wav_tts_server();
        let client = blocking_client();

        // 1. 首次开启：配额文件为 0600，重启后不归零；重新开关才重置
        {
            let host = Arc::new(
                laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
            );
            let builtin = init(Some(host)).0.unwrap();
            let enabled = builtin
                .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
                .unwrap();
            assert_eq!(enabled["debug_inject"]["quota"]["limit"], 100);
            assert_eq!(enabled["debug_inject"]["quota"]["reserved"], 0);
            assert_eq!(enabled["debug_inject"]["quota"]["remaining"], 100);
            let quota_path = temp.path().join(DEBUG_QUOTA_REL);
            assert!(quota_path.is_file());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(&quota_path).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "配额文件权限必须为 0600");
            }
            let after_7 = builtin.reserve_debug_quota(7).unwrap();
            assert_eq!(after_7.reserved, 7);
            assert_eq!(after_7.remaining, 93);
            builtin.shutdown();
        }

        // 重启恢复：保留 reserved = 7，绝不清零
        let host2 = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin2 = init(Some(host2.clone())).0.unwrap();
        let st2 = builtin2.status();
        assert_eq!(st2["debug_inject"]["quota"]["reserved"], 7);
        assert_eq!(st2["debug_inject"]["quota"]["remaining"], 93);

        // 2. 删除 / 写坏 / 篡改指纹 -> 一律按已用完 429 拒绝，绝不当成 0
        let quota_path = temp.path().join(DEBUG_QUOTA_REL);
        let backup = fs::read(&quota_path).unwrap();

        fs::remove_file(&quota_path).unwrap();
        assert_eq!(
            builtin2.reserve_debug_quota(1).unwrap_err().code,
            "quota_exhausted"
        );
        assert_eq!(builtin2.status()["debug_inject"]["quota"]["remaining"], 0);

        fs::write(&quota_path, "{corrupt json").unwrap();
        assert_eq!(
            builtin2.reserve_debug_quota(1).unwrap_err().code,
            "quota_exhausted"
        );

        let mut wrong_fp: Value = serde_json::from_slice(&backup).unwrap();
        wrong_fp["token_sha256"] = Value::String("0".repeat(64));
        fs::write(&quota_path, serde_json::to_vec(&wrong_fp).unwrap()).unwrap();
        assert_eq!(
            builtin2.reserve_debug_quota(1).unwrap_err().code,
            "quota_exhausted"
        );

        // 3. 重新开开关（新令牌）才重置为 0/100
        builtin2
            .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
            .unwrap();
        assert!(!quota_path.exists(), "关开关必须清理配额文件");
        let reopened = builtin2
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        assert_eq!(reopened["debug_inject"]["quota"]["reserved"], 0);
        assert_eq!(reopened["debug_inject"]["quota"]["remaining"], 100);

        // 4. 并发 16 线程各预扣 10 次 -> 恰好 10 次成功、6 次 429，绝不超扣
        let mut threads = Vec::new();
        for _ in 0..16 {
            let b = builtin2.clone();
            threads.push(std::thread::spawn(move || {
                b.reserve_debug_quota(10).is_ok()
            }));
        }
        let ok_count = threads
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|ok| *ok)
            .count();
        assert_eq!(ok_count, 10, "并发预扣最多允许 10 × 10 = 100，绝不能超扣");
        assert_eq!(
            builtin2.reserve_debug_quota(1).unwrap_err().code,
            "quota_exhausted"
        );

        // 5. 真实 HTTP /debug/v1/tts/synthesize（云端假上游）：
        //    - 未传 accept_cost -> 403 cost_not_accepted，0 次外发，0 次预扣
        //    - 配额剩余 2 时连续发 3 次 accept_cost:true -> 前 2 次 200（外发 2 次），第 3 次 429 且总外发仍为 2（满 100 后 0 次外发）
        //    - EdgeTts 在 /debug/v1/tts/models 中 paid=false
        super::super::registry_bridge::test_bind_quick_slot(
            &host2,
            ModelSlotKind::VoiceTts,
            ProviderProtocolFamily::LocalGateway,
            &tts_url,
            Some("sk-tts-quota-test"),
            "tts-1",
            SlotExtras {
                voice: Some("alloy".into()),
                speed: Some(1.0),
                ..Default::default()
            },
        );
        let settings_file = builtin2.host.runtime_root.path.join("settings.json");
        let mut vs = moss_voice::settings::load(&settings_file);
        vs.builtin_local.tts = false;
        moss_voice::settings::save(&settings_file, &vs).unwrap();

        let re2 = builtin2
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        let port = re2["debug_inject"]["port"].as_u64().unwrap() as u16;
        let token = read_debug_token(temp.path());
        builtin2.start().unwrap();

        // 先预扣 98 次，剩余 2 次
        assert_eq!(builtin2.reserve_debug_quota(98).unwrap().remaining, 2);

        let base = format!("http://127.0.0.1:{port}");
        // 未带 accept_cost -> 403 cost_not_accepted，0 外发，剩余仍为 2
        let no_cost = client
            .post(format!("{base}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"model_id": "cloud", "text": "你好"}))
            .send()
            .unwrap();
        assert_eq!(no_cost.status(), 403);
        assert_eq!(
            no_cost.json::<Value>().unwrap()["error"],
            "cost_not_accepted"
        );
        assert_eq!(tts_hits.load(Ordering::SeqCst), 0);
        assert_eq!(builtin2.status()["debug_inject"]["quota"]["remaining"], 2);

        // 带 accept_cost: true -> 第 99、100 次成功，第 101 次 429 且假上游计数停在 2（0 次额外外发）
        for round in 1..=2 {
            let ok_res = client
                .post(format!("{base}/debug/v1/tts/synthesize"))
                .header("Authorization", format!("Bearer {token}"))
                .json(
                    &serde_json::json!({"model_id": "cloud", "text": "你好", "accept_cost": true}),
                )
                .send()
                .unwrap();
            assert_eq!(ok_res.status(), 200, "第 {round} 次云端合成应成功");
        }
        assert_eq!(tts_hits.load(Ordering::SeqCst), 2);
        assert_eq!(builtin2.status()["debug_inject"]["quota"]["remaining"], 0);

        let over = client
            .post(format!("{base}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"model_id": "cloud", "text": "超额", "accept_cost": true}))
            .send()
            .unwrap();
        assert_eq!(over.status(), 429);
        assert_eq!(over.json::<Value>().unwrap()["error"], "quota_exhausted");
        assert_eq!(
            tts_hits.load(Ordering::SeqCst),
            2,
            "满 100 次后绝不能再向上游发任何请求"
        );

        // 切到 EdgeTts：/debug/v1/tts/models 标为 paid=false
        super::super::registry_bridge::test_bind_quick_slot(
            &host2,
            ModelSlotKind::VoiceTts,
            ProviderProtocolFamily::EdgeTts,
            "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
            None,
            "edge-tts",
            SlotExtras::default(),
        );
        let models_res: Value = client
            .get(format!("{base}/debug/v1/tts/models"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .unwrap()
            .json()
            .unwrap();
        let edge_entry = models_res["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "cloud")
            .expect("Edge 应列出");
        assert_eq!(edge_entry["paid"], false, "Edge TTS 不得误标为付费");

        builtin2.shutdown();
    }

    #[test]
    fn manifest_models_and_slot_test_work_without_voice_service_enforce_gates_and_redact() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host.clone())).0.unwrap();

        // 假上游：支持 /v1/chat/completions（SSE 含 reasoning + tool_calls）与 /v1/models（含敏感密钥/URL 错误测试）
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_bg = hits.clone();
        let fake_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let fake_addr = fake_listener.local_addr().unwrap();
        let test_secret = ["sk", "fake", "redact0123456789abcdef"].join("-");
        let test_local_path = ["/Users", "demo", "private"].join("/");
        let test_secret_bg = test_secret.clone();
        let test_path_bg = test_local_path.clone();
        std::thread::spawn(move || {
            for stream in fake_listener.incoming().flatten() {
                let mut stream = stream;
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                hits_bg.fetch_add(1, Ordering::SeqCst);
                if head.starts_with("GET /v1/models") {
                    let body = br#"{"data":[{"id":"demo-img"}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(body);
                } else if head.contains("bad-key-model") {
                    let body = format!(
                        r#"{{"error":{{"message":"invalid {test_secret_bg} at https://secret.example.com/v1 from {test_path_bg}"}}}}"#
                    )
                    .into_bytes();
                    let resp = format!(
                        "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(&body);
                } else {
                    let sse = concat!(
                        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"想一下\"}}]}\n\n",
                        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"get_time\",\"arguments\":\"\"}}]}}]}\n\n",
                        "data: [DONE]\n\n"
                    )
                    .as_bytes();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        sse.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(sse);
                }
            }
        });

        let base_fake = format!("http://{fake_addr}/v1");
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceLlm,
            ProviderProtocolFamily::LocalGateway,
            &base_fake,
            Some(&test_secret),
            "fast-llm",
            moss_ai_protocol::registry::SlotExtras::default(),
        );
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::DrawImage,
            ProviderProtocolFamily::LocalGateway,
            &base_fake,
            Some(&test_secret),
            "demo-img",
            moss_ai_protocol::registry::SlotExtras::default(),
        );

        // 在官方模式 / 语音服务未启动下开启调试开关
        let enabled = builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        let port = enabled["debug_inject"]["port"].as_u64().unwrap() as u16;
        let token = read_debug_token(temp.path());
        let base = format!("http://127.0.0.1:{port}");
        let client = blocking_client();

        // 1. GET /debug/v1/manifest：语音未跑时可用，不含密钥/URL/key_hint
        let manifest_res = client
            .get(format!("{base}/debug/v1/manifest"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .unwrap();
        assert_eq!(manifest_res.status(), 200);
        let manifest: Value = manifest_res.json().unwrap();
        let manifest_text = serde_json::to_string(&manifest).unwrap();
        assert!(!manifest_text.contains(&test_secret));
        assert!(!manifest_text.contains(&base_fake));
        assert!(!manifest_text.contains("key_hint"));
        assert_eq!(manifest["schema_version"], 1);
        assert_eq!(manifest["voice_service_running"], false);
        assert_eq!(manifest["busy"]["laser_job_active"], false);
        assert_eq!(manifest["quota"]["unit"], "upstream_requests");
        assert_eq!(manifest["quota"]["limit"], 100);
        assert_eq!(manifest["quota"]["remaining"], 100);
        let slots = manifest["slots"].as_array().unwrap();
        assert_eq!(slots.len(), 8);
        let img_slot = slots.iter().find(|s| s["slot"] == "draw_image").unwrap();
        assert_eq!(img_slot["may_bill"], "no");
        assert_eq!(img_slot["reserve"], 0);
        let llm_slot = slots.iter().find(|s| s["slot"] == "voice_llm").unwrap();
        assert_eq!(llm_slot["bound"], true);
        assert_eq!(llm_slot["may_bill"], "unknown");
        assert_eq!(llm_slot["reserve"], 2);
        let bound_pid = llm_slot["provider_id"].as_str().unwrap().to_owned();

        // 2. GET /debug/v1/ai/models?slot=voice_llm：列出已启用模型，不含 URL 与 key_hint
        let models_res = client
            .get(format!("{base}/debug/v1/ai/models?slot=voice_llm"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .unwrap();
        assert_eq!(models_res.status(), 200);
        let models: Value = models_res.json().unwrap();
        let models_text = serde_json::to_string(&models).unwrap();
        assert!(!models_text.contains(&base_fake));
        assert!(!models_text.contains("key_hint"));
        assert!(
            models["models"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["model_id"] == "fast-llm")
        );

        // 3. 拒绝未知字段与单边 provider_id/model_id（0 外发、0 预扣）
        let unknown_field = client
            .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"accept_cost": true, "extra_bad": 1}))
            .send()
            .unwrap();
        assert_eq!(unknown_field.status(), 400);
        assert_eq!(
            unknown_field.json::<Value>().unwrap()["error"],
            "invalid_request"
        );

        let half_target = client
            .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"accept_cost": true, "model_id": "fast-llm"}))
            .send()
            .unwrap();
        assert_eq!(half_target.status(), 400);
        assert_eq!(hits.load(Ordering::SeqCst), 0);

        // 4. draw_image 免费检查：不传 accept_cost 也能跑，且预扣 0
        let img_res = client
            .post(format!("{base}/debug/v1/ai/slots/draw_image/test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"accept_cost": false}))
            .send()
            .unwrap();
        assert_eq!(img_res.status(), 200);
        let img_body: Value = img_res.json().unwrap();
        assert_eq!(img_body["ok"], true);
        assert_eq!(img_body["quota"]["reserved"], 0);
        assert_eq!(img_body["quota"]["remaining"], 100);

        // 5. voice_llm 未传 accept_cost -> 403 cost_not_accepted，0 外发、0 预扣
        let hits_before_llm = hits.load(Ordering::SeqCst);
        let no_cost = client
            .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"accept_cost": false}))
            .send()
            .unwrap();
        assert_eq!(no_cost.status(), 403);
        assert_eq!(
            no_cost.json::<Value>().unwrap()["error"],
            "cost_not_accepted"
        );
        assert_eq!(hits.load(Ordering::SeqCst), hits_before_llm);
        assert_eq!(builtin.status()["debug_inject"]["quota"]["reserved"], 0);

        // 6. voice_llm 带 accept_cost:true -> 200，带 stages（headers_ms/first_reasoning_ms/tool_call_ms）并预扣 2
        let llm_ok = client
            .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"accept_cost": true}))
            .send()
            .unwrap();
        assert_eq!(llm_ok.status(), 200);
        let llm_body: Value = llm_ok.json().unwrap();
        assert_eq!(llm_body["ok"], true);
        assert_eq!(llm_body["slot"], "voice_llm");
        assert_eq!(llm_body["provider_id"], bound_pid);
        assert_eq!(llm_body["model_id"], "fast-llm");
        assert!(llm_body["elapsed_ms"].as_u64().is_some());
        assert!(llm_body["stages"]["headers_ms"].as_u64().is_some());
        assert!(llm_body["stages"]["first_reasoning_ms"].as_u64().is_some());
        assert!(llm_body["stages"]["tool_call_ms"].as_u64().is_some());
        assert_eq!(llm_body["quota"]["reserved"], 2);
        assert_eq!(llm_body["quota"]["remaining"], 98);

        // 7. 上游 401 失败 -> 仍返回 HTTP 200，ok=false，带 elapsed_ms、http_status=401、category=authentication，且响应脱敏
        let llm_401 = client
            .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({
                "accept_cost": true,
                "provider_id": bound_pid,
                "model_id": "bad-key-model",
            }))
            .send()
            .unwrap();
        assert_eq!(llm_401.status(), 200);
        let body_401: Value = llm_401.json().unwrap();
        let text_401 = serde_json::to_string(&body_401).unwrap();
        assert_eq!(body_401["ok"], false);
        assert!(body_401["elapsed_ms"].as_u64().is_some());
        assert_eq!(body_401["http_status"], 401);
        assert_eq!(body_401["error"]["category"], "authentication");
        assert!(
            !text_401.contains(&test_secret),
            "错误体绝不能回显密钥：{text_401}"
        );
        assert!(
            !text_401.contains("secret.example.com"),
            "错误体绝不能回显 URL：{text_401}"
        );
        assert!(
            !text_401.contains(&test_local_path),
            "错误体绝不能回显本机路径：{text_401}"
        );
        assert_eq!(body_401["quota"]["reserved"], 4, "失败后预扣配额不退还");

        // 8. 未绑定槽位 -> 409 slot_unbound，0 外发、0 预扣
        let unbound = client
            .post(format!("{base}/debug/v1/ai/slots/voice_asr/test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"accept_cost": true}))
            .send()
            .unwrap();
        assert_eq!(unbound.status(), 409);
        assert_eq!(unbound.json::<Value>().unwrap()["error"], "slot_unbound");
        assert_eq!(builtin.status()["debug_inject"]["quota"]["reserved"], 4);

        // 9. 存在活动激光任务（Some(true)）或激光状态未知（None）时均拒绝（409 laser_job_active，0 外发、0 预扣）
        let hits_before_laser = hits.load(Ordering::SeqCst);
        for (override_val, expected_manifest_val) in
            [(Some(true), Value::Bool(true)), (None, Value::Null)]
        {
            *builtin.laser_job_probe_override.lock().unwrap() = Some(override_val);
            let m: Value = client
                .get(format!("{base}/debug/v1/manifest"))
                .header("Authorization", format!("Bearer {token}"))
                .send()
                .unwrap()
                .json()
                .unwrap();
            assert_eq!(m["busy"]["laser_job_active"], expected_manifest_val);

            let laser_busy = client
                .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
                .header("Authorization", format!("Bearer {token}"))
                .json(&serde_json::json!({"accept_cost": true}))
                .send()
                .unwrap();
            assert_eq!(laser_busy.status(), 409);
            assert_eq!(
                laser_busy.json::<Value>().unwrap()["error"],
                "laser_job_active"
            );
            assert_eq!(hits.load(Ordering::SeqCst), hits_before_laser);
            assert_eq!(builtin.status()["debug_inject"]["quota"]["reserved"], 4);
        }
        *builtin.laser_job_probe_override.lock().unwrap() = None;

        // 10. 客户端中途断开连接：立即触发取消并释放 test_busy 锁，后续请求不再报 409 test_busy
        let hang_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let hang_addr = hang_listener.local_addr().unwrap();
        let hang_entered = Arc::new(AtomicBool::new(false));
        let hang_entered_bg = hang_entered.clone();
        let hang_release = Arc::new(AtomicBool::new(false));
        let hang_release_bg = hang_release.clone();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = hang_listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                hang_entered_bg.store(true, Ordering::SeqCst);
                while !hang_release_bg.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        });
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceJev,
            ProviderProtocolFamily::LocalGateway,
            &format!("http://{hang_addr}/v1"),
            None,
            "onejev_1_6_4b",
            moss_ai_protocol::registry::SlotExtras::default(),
        );
        {
            let mut raw_stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let body = r#"{"accept_cost":true}"#;
            let raw_req = format!(
                "POST /debug/v1/ai/slots/voice_jev/test HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            raw_stream.write_all(raw_req.as_bytes()).unwrap();
            raw_stream.flush().unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while !hang_entered.load(Ordering::SeqCst) {
                assert!(std::time::Instant::now() < deadline, "挂起上游未收到请求");
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(builtin.is_ai_test_busy(), "执行期间应占住单飞锁");
            // 主动断开客户端连接
            drop(raw_stream);
        }
        let release_deadline = std::time::Instant::now() + Duration::from_secs(3);
        while builtin.is_ai_test_busy() {
            assert!(
                std::time::Instant::now() < release_deadline,
                "客户端断开后必须迅速取消测试并释放单飞互斥锁"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        hang_release.store(true, Ordering::SeqCst);

        builtin.shutdown();
    }
}
