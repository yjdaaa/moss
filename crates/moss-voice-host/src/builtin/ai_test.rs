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
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use laser_runtime::provider_registry::{
    ALL_SLOT_KINDS, SlotBindingInspection, inspect_slot_binding, parse_slot_kind,
    provider_api_key_secret_name, provider_binding_scope_secret_name, read_registry_snapshot,
    verify_provider_outbound_target,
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

use super::chain_test::{
    ChainTestOptions, apply_chain_test_local_override, decode_chain_test_recording_wav,
};
use super::*;

pub(super) const DEBUG_QUOTA_LIMIT: u32 = 100;
const DEBUG_QUOTA_SCHEMA_VERSION: u32 = 1;
const DEBUG_CHAIN_BODY_LIMIT: usize = 8 * 1024 * 1024;
const DEBUG_CHAIN_TOTAL_TIMEOUT: Duration = Duration::from_secs(180);
const DEBUG_CHAIN_MAX_TTS_SENTENCES: usize = 3;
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

fn is_path_or_url_delimiter(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '"' | '\''
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '<'
                | '>'
                | ','
                | ';'
                | '（'
                | '）'
                | '，'
                | '。'
                | '；'
                | '：'
                | '、'
                | '“'
                | '”'
                | '‘'
                | '’'
        )
}

fn match_url_prefix(rest: &str) -> bool {
    let lower = rest.as_bytes();
    for prefix in [b"http://".as_slice(), b"https://", b"ws://", b"wss://"] {
        if lower.len() >= prefix.len() && lower[..prefix.len()].eq_ignore_ascii_case(prefix) {
            return true;
        }
    }
    false
}

fn match_local_path_prefix(rest: &str) -> bool {
    for prefix in ["/Users/", "/home/", "/private/", "/var/", "/tmp/"] {
        if rest.starts_with(prefix) {
            return true;
        }
    }
    let bytes = rest.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

/// 扫描并替换任意位置（含中文冒号、括号、引号、等号粘连写法）的 URL、Unix 路径与 Windows 盘符路径。
fn strip_urls_and_local_paths(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut idx = 0usize;
    while idx < input.len() {
        let rest = &input[idx..];
        let replacement = if match_url_prefix(rest) {
            Some("<url>")
        } else if match_local_path_prefix(rest) {
            // 避免把英文字母单词中间的 "a:/..." 误判（要求前一个字符不是 ASCII 字母数字）
            let prev_alnum = out
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric());
            if rest.as_bytes()[0].is_ascii_alphabetic() && prev_alnum {
                None
            } else {
                Some("<path>")
            }
        } else {
            None
        };
        if let Some(tag) = replacement {
            out.push_str(tag);
            // 吃掉 URL/路径本体，直到空白或定界标点（或非 ASCII 汉字粘连）
            let mut end = idx;
            for (rel, ch) in rest.char_indices() {
                if is_path_or_url_delimiter(ch) || !ch.is_ascii() {
                    break;
                }
                end = idx + rel + ch.len_utf8();
            }
            if end == idx {
                let ch = rest.chars().next().unwrap();
                idx += ch.len_utf8();
            } else {
                idx = end;
            }
        } else {
            let ch = rest.chars().next().unwrap();
            out.push(ch);
            idx += ch.len_utf8();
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

#[derive(Debug, Clone)]
struct SlotCandidateModel {
    provider_id: String,
    provider_name: String,
    model_id: String,
    protocol: ProviderProtocolFamily,
    base_url: String,
    may_bill: &'static str,
    reserve: u32,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DebugChainTestRequest {
    #[serde(default)]
    accept_cost: bool,
    #[serde(default)]
    audio_wav_base64: Option<String>,
    #[serde(default)]
    prompt_text: Option<String>,
    #[serde(default)]
    local_override: Option<Value>,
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
    let _active_cancel = builtin.register_active_ai_test_cancel(cancel_tx.clone());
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

async fn post_voice_chain_test(State(state): State<HostAiTestState>, body: Bytes) -> Response {
    let builtin = match state.upgrade() {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let req: DebugChainTestRequest = match serde_json::from_slice(&body) {
        Ok(parsed) => parsed,
        Err(err) => {
            return DebugApiReject::new(
                400,
                "invalid_request",
                format!("请求体 JSON 不合法或包含未知字段：{err}"),
                "请仅传入 {accept_cost, audio_wav_base64?, prompt_text?, local_override?}。",
                false,
            )
            .into_response();
        }
    };
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let _active_cancel = builtin.register_active_ai_test_cancel(cancel_tx.clone());
    let _cancel_on_drop = CancelOnDrop(cancel_tx);

    match tokio::task::spawn_blocking(move || builtin.execute_debug_chain_test(req, cancel_rx))
        .await
    {
        Ok(Ok(value)) => (StatusCode::OK, Json(value)).into_response(),
        Ok(Err(reject)) => reject.into_response(),
        Err(_) => DebugApiReject::new(
            500,
            "chain_test_aborted",
            "语音整链测试任务异常中断",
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
    pub(super) generation: u64,
    pub(super) port: u16,
    stopped: Arc<AtomicBool>,
    stop_tx: tokio::sync::watch::Sender<bool>,
    expires_tx: tokio::sync::watch::Sender<u64>,
}

impl DebugListenerHandle {
    pub(super) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire) || self.stop_tx.is_closed()
    }

    pub(super) fn update_expires_at(&self, expires_at: u64) {
        let _ = self.expires_tx.send(expires_at);
    }

    pub(super) fn signal_stop(&self) {
        self.stopped.store(true, Ordering::Release);
        let _ = self.stop_tx.send(true);
    }
}

struct ClearHostDebugPortOnDrop {
    generation: u64,
    stopped: Arc<AtomicBool>,
    live_ports: Arc<Mutex<std::collections::HashMap<u64, u16>>>,
    listener_slot: Arc<Mutex<Option<DebugListenerHandle>>>,
    on_exit: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Drop for ClearHostDebugPortOnDrop {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if let Ok(mut map) = self.live_ports.lock() {
            map.remove(&self.generation);
        }
        if let Ok(mut slot) = self.listener_slot.lock()
            && slot
                .as_ref()
                .is_some_and(|handle| handle.generation == self.generation)
        {
            *slot = None;
        }
        if let Some(cb) = self.on_exit.take() {
            cb();
        }
    }
}

pub(super) struct ActiveAiTestCancelGuard {
    builtin: std::sync::Weak<BuiltinVoice>,
    tx: tokio::sync::watch::Sender<bool>,
}

impl Drop for ActiveAiTestCancelGuard {
    fn drop(&mut self) {
        if let Some(builtin) = self.builtin.upgrade()
            && let Ok(mut list) = builtin.active_ai_test_cancels.lock()
        {
            list.retain(|entry| !entry.same_channel(&self.tx));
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
        let chain_route = Router::new()
            .route("/debug/v1/voice/chain-test", post(post_voice_chain_test))
            .layer(DefaultBodyLimit::max(DEBUG_CHAIN_BODY_LIMIT));
        let host_routes = Router::new()
            .route("/debug/v1/manifest", get(get_manifest))
            .route("/debug/v1/ai/models", get(get_ai_models))
            .route("/debug/v1/ai/slots/{slot}/test", post(post_ai_slot_test))
            .layer(DefaultBodyLimit::max(DEBUG_JSON_BODY_LIMIT))
            .merge(chain_route)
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
        let (tts_test_may_bill, tts_test_reserve) = {
            let st = self.settings();
            if self.active_colab(&st).ok().flatten().is_some() {
                ("yes", 1u32)
            } else {
                match self.inspect_voice_slot_binding(ModelSlotKind::VoiceTts) {
                    Ok(SlotBindingInspection::RegistryRef {
                        valid: true,
                        protocol,
                        base_url,
                        ..
                    }) => slot_may_bill_and_reserve(ModelSlotKind::VoiceTts, protocol, &base_url),
                    _ => ("no", 0u32),
                }
            }
        };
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
                "may_bill": tts_test_may_bill,
                "reserve": tts_test_reserve,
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

    /// `list_debug_slot_models` 与 `execute_debug_slot_test` 显式目标校验共用的单一候选判定函数。
    /// 返回 `(registry_revision, candidates)`，保证显式 `(provider_id, model_id)` 严格受同一候选集合约束。
    fn collect_slot_candidate_models(
        db: &laser_runtime::RuntimeDb,
        slot: ModelSlotKind,
    ) -> Result<(u64, Vec<SlotCandidateModel>), DebugApiReject> {
        let snapshot = read_registry_snapshot(db).map_err(|err| {
            DebugApiReject::new(
                503,
                "registry_corrupted",
                scrub_and_truncate_debug_text(&err.user_message(), 200),
                "请在 MOSS 桌面端「AI 中心」修复供应商账本。",
                false,
            )
        })?;
        let rev = snapshot.registry_revision;
        if snapshot.lifecycle == RegistryLifecycleState::Uninitialized {
            return Ok((rev, Vec::new()));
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
            if !provider_credential_usable_for_slot(db, slot, record).unwrap_or(false) {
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
                models.push(SlotCandidateModel {
                    provider_id: record.id.clone(),
                    provider_name: record.name.clone(),
                    model_id: model_id.to_owned(),
                    protocol: record.protocol,
                    base_url: record.base_url.clone(),
                    may_bill,
                    reserve,
                });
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

        Ok((rev, models))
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
        let (_, candidates) = Self::collect_slot_candidate_models(&db, slot)?;
        let models: Vec<Value> = candidates
            .into_iter()
            .map(|c| {
                json!({
                    "provider_id": c.provider_id,
                    "provider_name": c.provider_name,
                    "model_id": c.model_id,
                    "protocol": c.protocol.as_str(),
                    "may_bill": c.may_bill,
                    "reserve": c.reserve,
                })
            })
            .collect();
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

        // 1. 解析并核验目标供应商与模型，并锁定同一账本版本（纯本地校验，0 次发网、0 次预扣）
        let (provider_id, model_id, may_bill, reserve, expected_registry_revision) = {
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
                let (rev, candidates) = Self::collect_slot_candidate_models(&db, slot)?;
                let matched = candidates
                    .into_iter()
                    .find(|c| c.provider_id == req_pid && c.model_id == req_mid)
                    .ok_or_else(|| {
                        DebugApiReject::new(
                            404,
                            "model_not_found",
                            format!(
                                "槽位 {} 的可用候选列表中找不到供应商 {req_pid} 的模型 {req_mid}",
                                slot.as_str()
                            ),
                            "可调用 GET /debug/v1/ai/models?slot=... 查看该槽位已登记或已绑定的可用模型。",
                            false,
                        )
                    })?;
                let eff_url = resolve_slot_effective_url(
                    slot,
                    matched.protocol,
                    &matched.base_url,
                    &matched.model_id,
                )
                .map_err(|msg| {
                    DebugApiReject::new(
                        400,
                        "invalid_request",
                        scrub_and_truncate_debug_text(&msg, 200),
                        "请检查供应商基础地址与模型名称。",
                        false,
                    )
                })?;
                verify_provider_outbound_target(
                    &db,
                    &matched.provider_id,
                    &eff_url,
                    &forbid_ports,
                    true,
                )
                .map_err(|err| {
                    DebugApiReject::new(
                        409,
                        "slot_unavailable",
                        scrub_and_truncate_debug_text(&err.user_message(), 200),
                        "请检查供应商地址、密钥或本机自环端口设置。",
                        false,
                    )
                })?;
                (
                    matched.provider_id,
                    matched.model_id,
                    matched.may_bill,
                    matched.reserve,
                    rev,
                )
            } else {
                let snapshot = read_registry_snapshot(&db).map_err(|err| {
                    DebugApiReject::new(
                        503,
                        "registry_corrupted",
                        scrub_and_truncate_debug_text(&err.user_message(), 200),
                        "请在 MOSS 桌面端「AI 中心」修复供应商账本。",
                        false,
                    )
                })?;
                let rev = snapshot.registry_revision;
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
                        let (bill, resv) = slot_may_bill_and_reserve(slot, protocol, &base_url);
                        (provider_id, model_id, bill, resv, rev)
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

        // 3. 经 `laser-api` 窄公开方法执行实测（绑定 expected_registry_revision，账本变更即 409 拒发）
        let report = self
            .host
            .api_service
            .run_trusted_ai_slot_test(
                slot,
                &provider_id,
                &model_id,
                Some(expected_registry_revision),
                cancel_rx,
            )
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

    fn execute_debug_chain_test(
        &self,
        req: DebugChainTestRequest,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) -> Result<Value, DebugApiReject> {
        let mut input_map = serde_json::Map::new();
        let raw_audio = req
            .audio_wav_base64
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(audio_b64) = raw_audio {
            decode_chain_test_recording_wav(audio_b64).map_err(|err| {
                DebugApiReject::new(
                    400,
                    "invalid_audio",
                    scrub_and_truncate_debug_text(&err.message, 200),
                    "请传入合法的 16-bit PCM WAV Base64（时长 0.2~15 秒）。",
                    false,
                )
            })?;
            input_map.insert(
                "audio_wav_base64".into(),
                Value::String(audio_b64.to_owned()),
            );
        }
        if let Some(prompt) = req
            .prompt_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            input_map.insert("prompt_text".into(), Value::String(prompt.to_owned()));
        }
        if let Some(ov) = req.local_override {
            input_map.insert("local_override".into(), ov);
        }
        let input_json = Value::Object(input_map);

        let settings = self.settings();
        let (effective_local, override_forces_local_tts) =
            apply_chain_test_local_override(&settings.builtin_local, &input_json).map_err(
                |err| {
                    DebugApiReject::new(
                        400,
                        "invalid_request",
                        scrub_and_truncate_debug_text(&err.message, 200),
                        "请检查 local_override 中的本地模型编号是否合法。",
                        false,
                    )
                },
            )?;

        // 单飞互斥 + 激光/真实语音对话互斥（均在预扣前检查，0 外发、0 预扣）
        let _busy_guard = self.try_acquire_ai_test_guard()?;
        self.check_no_active_laser_or_voice()?;

        let has_recording = raw_audio.is_some();
        let (available, unavailable_reason, next_step, may_bill, reserve) = self
            .preview_chain_test_plan(
                Some(&effective_local),
                override_forces_local_tts,
                has_recording,
            );
        if !available {
            return Err(DebugApiReject::new(
                409,
                "slot_unavailable",
                unavailable_reason.unwrap_or_else(|| "语音整链所需槽位未配置完成".into()),
                next_step.unwrap_or_else(|| {
                    "请在 MOSS 桌面端「AI 中心」或「语音中心」补齐识别、大模型与合成配置。".into()
                }),
                false,
            ));
        }

        if may_bill != "no" && !req.accept_cost {
            return Err(DebugApiReject::new(
                403,
                "cost_not_accepted",
                format!(
                    "语音 5 步整链（may_bill={may_bill}，本次最坏预扣 {reserve} 次请求）可能产生上游费用，未传 accept_cost: true，已拒绝发网"
                ),
                "征得用户同意后传入 accept_cost: true 重新运行。",
                false,
            ));
        }

        // 配额预扣挂在整链单点显存预检之后、任何本地拉起或外发之前，并复核账本修订号与语音设置未发生并发漂移。
        let expected_rev = self.host.db.lock().ok().and_then(|db| {
            read_registry_snapshot(&db)
                .ok()
                .map(|s| s.registry_revision)
        });
        let expected_settings_json = serde_json::to_string(&settings).ok();
        let quota_slot: Arc<Mutex<Option<Result<DebugQuotaSnapshot, DebugApiReject>>>> =
            Arc::new(Mutex::new(None));
        let quota_slot_hook = quota_slot.clone();
        let self_weak = self.self_weak.clone();
        let before_outbound: Box<dyn FnOnce() -> Result<(), CenterError>> = Box::new(move || {
            let Some(host_builtin) = self_weak.upgrade() else {
                return Err(CenterError::new(
                    "host_unavailable",
                    503,
                    "MOSS 语音宿主正在关闭或未初始化",
                ));
            };
            let current_rev = host_builtin.host.db.lock().ok().and_then(|db| {
                read_registry_snapshot(&db)
                    .ok()
                    .map(|s| s.registry_revision)
            });
            let current_settings_json = serde_json::to_string(&host_builtin.settings()).ok();
            if current_rev != expected_rev || current_settings_json != expected_settings_json {
                let reject = DebugApiReject::new(
                    409,
                    "config_changed",
                    "预扣校验与执行之间账本或语音设置已变更，已中止本次整链测试（0 外发、0 预扣）",
                    "请重新发起整链测试以按最新配置核验费用。",
                    true,
                );
                let err = CenterError::new(reject.code, reject.http_status, reject.message.clone());
                if let Ok(mut slot) = quota_slot_hook.lock() {
                    *slot = Some(Err(reject));
                }
                return Err(err);
            }
            match host_builtin.reserve_debug_quota(reserve) {
                Ok(snap) => {
                    if let Ok(mut slot) = quota_slot_hook.lock() {
                        *slot = Some(Ok(snap));
                    }
                    Ok(())
                }
                Err(reject) => {
                    let err =
                        CenterError::new(reject.code, reject.http_status, reject.message.clone());
                    if let Ok(mut slot) = quota_slot_hook.lock() {
                        *slot = Some(Err(reject));
                    }
                    Err(err)
                }
            }
        });

        let outcome = self
            .run_chain_test_with_options(
                &input_json,
                ChainTestOptions {
                    max_tts_sentences: Some(DEBUG_CHAIN_MAX_TTS_SENTENCES),
                    total_timeout: Some(DEBUG_CHAIN_TOTAL_TIMEOUT),
                    cancel_rx: Some(cancel_rx),
                    record_scheme_latency: false,
                    disable_http_retries: true,
                    skip_unbound_jev: true,
                    check_vram_conflict: true,
                    before_outbound: Some(before_outbound),
                },
            )
            .map_err(|err| {
                if let Ok(mut slot) = quota_slot.lock()
                    && let Some(Err(reject)) = slot.take()
                {
                    return reject;
                }
                let code: &'static str = match err.code.as_str() {
                    "chain_test_busy" => "test_busy",
                    "test_cancelled" => "test_cancelled",
                    "vram_conflict" => "vram_conflict",
                    "config_changed" => "config_changed",
                    "model_input_invalid" => "invalid_request",
                    _ => "chain_test_failed",
                };
                DebugApiReject::new(
                    err.status,
                    code,
                    scrub_and_truncate_debug_text(&err.message, 200),
                    if err.status == 409 {
                        "请稍后重试。"
                    } else {
                        "请检查整链配置后重试。"
                    },
                    err.status == 409 && code != "test_cancelled",
                )
            })?;
        let quota_after = quota_slot
            .lock()
            .ok()
            .and_then(|mut s| s.take())
            .and_then(Result::ok)
            .unwrap_or_else(DebugQuotaSnapshot::exhausted);

        let st = outcome.structured;
        Ok(json!({
            "ok": st.ok,
            "failed_step": st.failed_step,
            "total_ms": st.total_ms,
            "prepare_ms": st.prepare_ms,
            "first_audio_ms": st.first_audio_ms,
            "input_source": st.input_source,
            "steps": st.steps,
            "recognized_chars": st.recognized_chars,
            "reply_chars": st.reply_chars,
            "quota": quota_after,
        }))
    }

    /// 登记在途调试测试的取消通道：关开关、24h 过期或退出桌面时由宿主主动广播取消。
    pub(super) fn register_active_ai_test_cancel(
        &self,
        tx: tokio::sync::watch::Sender<bool>,
    ) -> ActiveAiTestCancelGuard {
        if let Ok(mut list) = self.active_ai_test_cancels.lock() {
            list.push(tx.clone());
        }
        ActiveAiTestCancelGuard {
            builtin: self.self_weak.clone(),
            tx,
        }
    }

    /// 主动取消全部正在运行中的调试测试（槽位/整链/离线合成）并回收横评缓存子进程。
    pub(super) fn cancel_active_ai_tests(&self) {
        if let Ok(list) = self.active_ai_test_cancels.lock() {
            for tx in list.iter() {
                let _ = tx.send(true);
            }
        }
        if let Ok(slot) = self.debug_tts_bench.lock()
            && let Some(ctrl) = slot.as_ref()
        {
            let _ = ctrl.stop_cached_worker();
        }
    }

    /// 当前所有仍持有 OS 套接字的调试监听端口（含仍在排空的旧代监听，供自环 SSRF 保护集合覆盖）。
    pub(super) fn all_live_host_debug_ports(&self) -> Vec<u16> {
        let mut ports = Vec::new();
        if let Ok(slot) = self.debug_listener.lock()
            && let Some(handle) = slot.as_ref()
            && !handle.is_stopped()
        {
            ports.push(handle.port);
        }
        if let Ok(map) = self.debug_listener_live_ports.lock() {
            for &p in map.values() {
                if p > 0 && !ports.contains(&p) {
                    ports.push(p);
                }
            }
        }
        ports
    }

    /// 宿主持有的调试入口当前活跃监听端口（已停监听返回 `None`）。
    pub(super) fn bound_host_debug_api_port(&self) -> Option<u16> {
        if let Ok(slot) = self.debug_listener.lock()
            && let Some(handle) = slot.as_ref()
            && !handle.is_stopped()
        {
            return Some(handle.port);
        }
        None
    }

    /// 确保宿主持有的 `127.0.0.1` 调试监听正在运行；若当前代仍在运行则就地更新过期计时器并复用原端口，
    /// 若已过期退出或已标记停止则立即重建新一代监听（绝不复用已停监听）。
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
            if !handle.is_stopped() {
                handle.update_expires_at(expires_at);
                return Ok(handle.port);
            }
            *slot = None;
        }

        let (std_listener, actual_port) = bind_loopback_listener(preferred_port)?;
        let generation = self.debug_listener_gen_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let stopped = Arc::new(AtomicBool::new(false));
        let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
        let (expires_tx, mut expires_rx) = tokio::sync::watch::channel(expires_at);
        let app = self.build_host_debug_router(actual_port);
        let gate = self.debug_gate.clone();
        let live_ports = self.debug_listener_live_ports.clone();
        let listener_slot = self.debug_listener.clone();
        let on_exit = Some(self.make_on_listener_exit_callback());
        let diagnostics = self.diagnostics.clone();

        if let Ok(mut map) = live_ports.lock() {
            map.insert(generation, actual_port);
        }
        let stopped_bg = stopped.clone();
        host_debug_runtime().spawn(async move {
            let _guard = ClearHostDebugPortOnDrop {
                generation,
                stopped: stopped_bg.clone(),
                live_ports,
                listener_slot,
                on_exit,
            };
            match tokio::net::TcpListener::from_std(std_listener) {
                Ok(listener) => {
                    let expiry_gate = gate.clone();
                    let stopped_on_shutdown = stopped_bg.clone();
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
                        stopped_on_shutdown.store(true, Ordering::Release);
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
            generation,
            port: actual_port,
            stopped,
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

    /// 停止宿主持有的 `127.0.0.1` 调试监听：先主动取消全部在途调试测试并回收横评进程，
    /// 再通知当前代监听器优雅退出并短暂等待当前代释放（绝不清掉其他代次的自环保护）。
    pub(super) fn stop_host_debug_listener(&self) {
        self.cancel_active_ai_tests();
        let stopped_gen = if let Ok(mut slot) = self.debug_listener.lock()
            && let Some(handle) = slot.take()
        {
            let gen_id = handle.generation;
            handle.signal_stop();
            Some(gen_id)
        } else {
            None
        };
        if let Some(gen_id) = stopped_gen {
            let wait_until = std::time::Instant::now() + Duration::from_millis(500);
            while self
                .debug_listener_live_ports
                .lock()
                .ok()
                .is_some_and(|m| m.contains_key(&gen_id))
                && std::time::Instant::now() < wait_until
            {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// 桌面主窗口重新开启调试开关时（签发新令牌）创建全新配额文件（0600 原子写、绑定令牌指纹）并重置内存高水位。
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
        let fp = token_fingerprint_hex(token);
        let file = DebugQuotaFile {
            schema_version: DEBUG_QUOTA_SCHEMA_VERSION,
            token_sha256: fp.clone(),
            limit: DEBUG_QUOTA_LIMIT,
            reserved: 0,
            issued_at,
            expires_at,
        };
        write_debug_json_0600(&self.debug_dir(), &self.debug_quota_path(), &file)?;
        if let Ok(mut hw) = self.debug_quota_high_water.lock() {
            *hw = Some((fp, 0));
        }
        Ok(())
    }

    fn apply_quota_high_water_locked(&self, fp: &str, disk_reserved: u32) -> u32 {
        let mut hw = self
            .debug_quota_high_water
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let effective = match hw.as_ref() {
            Some((saved_fp, saved_max)) if saved_fp == fp => disk_reserved.max(*saved_max),
            _ => disk_reserved,
        };
        *hw = Some((fp.to_owned(), effective));
        effective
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
        let mut parsed: DebugQuotaFile = serde_json::from_str(&raw).ok()?;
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
        // 取磁盘值与本进程内存高水位的较大者，防止外部把配额文件改小来回退已用次数
        parsed.reserved = self
            .apply_quota_high_water_locked(&expected_fp, parsed.reserved)
            .min(parsed.limit);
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
        self.apply_quota_high_water_locked(&file.token_sha256, file.reserved);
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
        let settings_file = builtin.host.runtime_root.path.join("settings.json");
        let mut vs = moss_voice::settings::load(&settings_file);
        vs.builtin_ws_port = 0;
        vs.builtin_http_port = 0;
        moss_voice::settings::save(&settings_file, &vs).unwrap();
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
        vs.builtin_ws_port = 0;
        vs.builtin_http_port = 0;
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

        // 7. 上游 401 失败（先登记并绑定 bad-key-model 使之位于合法候选集内）-> 仍返回 HTTP 200，ok=false，带 elapsed_ms、http_status=401、category=authentication，且响应脱敏
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceLlm,
            ProviderProtocolFamily::LocalGateway,
            &base_fake,
            Some(&test_secret),
            "bad-key-model",
            moss_ai_protocol::registry::SlotExtras::default(),
        );
        let bad_models: Value = client
            .get(format!("{base}/debug/v1/ai/models?slot=voice_llm"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .unwrap()
            .json()
            .unwrap();
        let bad_pid = bad_models["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["model_id"] == "bad-key-model")
            .unwrap()["provider_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let llm_401 = client
            .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({
                "accept_cost": true,
                "provider_id": bad_pid,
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

        // 9b. 有进行中的真实语音对话时拒绝（409 voice_turn_active，0 外发、0 预扣）
        builtin
            .active_voice_turn_for_test
            .store(true, Ordering::Release);
        let hits_before_voice = hits.load(Ordering::SeqCst);
        let m_voice: Value = client
            .get(format!("{base}/debug/v1/manifest"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .unwrap()
            .json()
            .unwrap();
        assert_eq!(m_voice["busy"]["voice_turn_active"], true);
        let slot_voice_busy = client
            .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"accept_cost": true}))
            .send()
            .unwrap();
        assert_eq!(slot_voice_busy.status(), 409);
        assert_eq!(
            slot_voice_busy.json::<Value>().unwrap()["error"],
            "voice_turn_active"
        );
        let chain_voice_busy = client
            .post(format!("{base}/debug/v1/voice/chain-test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"accept_cost": true}))
            .send()
            .unwrap();
        assert_eq!(chain_voice_busy.status(), 409);
        assert_eq!(
            chain_voice_busy.json::<Value>().unwrap()["error"],
            "voice_turn_active"
        );
        assert_eq!(hits.load(Ordering::SeqCst), hits_before_voice);
        assert_eq!(builtin.status()["debug_inject"]["quota"]["reserved"], 4);
        builtin
            .active_voice_turn_for_test
            .store(false, Ordering::Release);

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

    fn make_speech_like_wav(sample_rate: u32, duration_ms: u64) -> Vec<u8> {
        let count = ((u64::from(sample_rate) * duration_ms) / 1000) as usize;
        let samples: Vec<i16> = (0..count)
            .map(|i| {
                let phase = 2.0 * std::f32::consts::PI * 300.0 * (i as f32) / (sample_rate as f32);
                (phase.sin() * 12_000.0).round() as i16
            })
            .collect();
        moss_voice_providers::wav::encode_wav(&samples, sample_rate)
    }

    #[test]
    fn chain_test_endpoint_caps_sentences_respects_quota_timeout_vram_and_keeps_desktop_unchanged()
    {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::AtomicUsize;

        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host.clone())).0.unwrap();

        let asr_hits = Arc::new(AtomicUsize::new(0));
        let jev_hits = Arc::new(AtomicUsize::new(0));
        let llm_hits = Arc::new(AtomicUsize::new(0));
        let tts_hits = Arc::new(AtomicUsize::new(0));
        let fail_tts_seed = Arc::new(AtomicBool::new(false));
        let slow_llm = Arc::new(AtomicBool::new(false));

        let asr_h = asr_hits.clone();
        let jev_h = jev_hits.clone();
        let llm_h = llm_hits.clone();
        let tts_h = tts_hits.clone();
        let fail_seed_bg = fail_tts_seed.clone();
        let slow_llm_bg = slow_llm.clone();
        let wav_bytes = make_speech_like_wav(16_000, 600);

        let fake_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let fake_addr = fake_listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in fake_listener.incoming().flatten() {
                let mut stream = stream;
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let header_end = loop {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break 0;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                if header_end == 0 {
                    continue;
                }
                let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                let content_len = head
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                while buf.len() < header_end + content_len {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let first_line = head.lines().next().unwrap_or("");
                if first_line.contains("/audio/speech") {
                    tts_h.fetch_add(1, Ordering::SeqCst);
                    if fail_seed_bg.load(Ordering::Acquire) {
                        let body = br#"{"error":{"message":"tts down"}}"#;
                        let resp = format!(
                            "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.write_all(body);
                    } else {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            wav_bytes.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.write_all(&wav_bytes);
                    }
                } else if first_line.contains("/audio/transcriptions") {
                    asr_h.fetch_add(1, Ordering::SeqCst);
                    let body = r#"{"text":"你好，三毫米椴木刻字一般要注意什么？"}"#.as_bytes();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(body);
                } else if first_line.contains("/systemone") || first_line.contains("/decisions") {
                    jev_h.fetch_add(1, Ordering::SeqCst);
                    let body = serde_json::json!({
                        "answers": {
                            "quick_read": {"type": "choice", "choice": "none", "confidence": 0.99},
                            "tool_laser_query": {"type": "noul", "noul": 0.1},
                            "tool_laser_generate": {"type": "noul", "noul": 0.1},
                            "tool_laser_control": {"type": "noul", "noul": 0.1},
                            "tool_info_plugin": {"type": "noul", "noul": 0.1},
                            "tool_home_agent": {"type": "noul", "noul": 0.1},
                            "tool_music_device": {"type": "noul", "noul": 0.1},
                            "mem_0": {"type": "noul", "noul": 0.8},
                        }
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(body.as_bytes());
                } else if first_line.contains("/chat/completions") {
                    llm_h.fetch_add(1, Ordering::SeqCst);
                    if slow_llm_bg.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(400));
                    }
                    // 返回 5 句明显分隔的中文长句，检验 AI 模式最多合成 3 句、桌面模式不截断
                    let content = "第一句请注意调好焦距并放平木板。第二句三毫米椴木刻字建议中等速度和较低功率。第三句记得先走边框确认图案不会超界。第四句雕刻时打开排风并戴好护目镜。第五句结束后检查边缘有没有焦痕。";
                    let sse = format!(
                        "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{content}\"}}}}]}}\n\ndata: [DONE]\n\n"
                    );
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        sse.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(sse.as_bytes());
                }
            }
        });

        let fake_base = format!("http://{fake_addr}/v1");
        let settings_file = builtin.host.runtime_root.path.join("settings.json");
        let mut vs = moss_voice::settings::load(&settings_file);
        vs.builtin_local.vad = false;
        vs.builtin_local.asr = false;
        vs.builtin_local.tts = false;
        vs.builtin_local.jev_filter_enabled = true;
        vs.builtin_local.jev_model = "typesafe/jev-1.14".into();
        moss_voice::settings::save(&settings_file, &vs).unwrap();

        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceAsr,
            ProviderProtocolFamily::LocalGateway,
            &fake_base,
            None,
            "whisper-1",
            moss_ai_protocol::registry::SlotExtras::default(),
        );
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceJev,
            ProviderProtocolFamily::LocalGateway,
            &fake_base,
            None,
            "onejev_1_6_4b",
            moss_ai_protocol::registry::SlotExtras::default(),
        );
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceLlm,
            ProviderProtocolFamily::LocalGateway,
            &fake_base,
            None,
            "chain-llm",
            moss_ai_protocol::registry::SlotExtras::default(),
        );
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceTts,
            ProviderProtocolFamily::LocalGateway,
            &fake_base,
            None,
            "tts-1",
            moss_ai_protocol::registry::SlotExtras {
                voice: Some("alloy".into()),
                speed: Some(1.0),
                ..Default::default()
            },
        );

        let enabled = builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        let port = enabled["debug_inject"]["port"].as_u64().unwrap() as u16;
        let token = read_debug_token(temp.path());
        let base = format!("http://127.0.0.1:{port}");
        let client = blocking_client();

        // 1. manifest 中 ai.chain 全云端预扣 10（种子 1 + 识别 2 + 粗筛 1 + 大模型 3 + 合成 3）
        let manifest: Value = client
            .get(format!("{base}/debug/v1/manifest"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .unwrap()
            .json()
            .unwrap();
        let chain_meta = manifest["tests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == "ai.chain")
            .unwrap();
        assert_eq!(chain_meta["available"], true);
        assert_eq!(chain_meta["reserve"], 10);

        // 2. 不传 accept_cost -> 403 cost_not_accepted，0 外发、0 预扣
        let no_cost = client
            .post(format!("{base}/debug/v1/voice/chain-test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"accept_cost": false}))
            .send()
            .unwrap();
        assert_eq!(no_cost.status(), 403);
        assert_eq!(
            no_cost.json::<Value>().unwrap()["error"],
            "cost_not_accepted"
        );
        assert_eq!(asr_hits.load(Ordering::SeqCst), 0);
        assert_eq!(tts_hits.load(Ordering::SeqCst), 0);

        // 3. 带 accept_cost:true 跑免麦全云端整链：
        //    - HTTP 200，ok=true，恰好 5 步，含 prepare_ms / first_audio_ms / llm.first_token_ms / recognized_chars / reply_chars
        //    - 不含音频、识别原文、回复原文、URL
        //    - 尾步 TTS 最多 3 句（含种子 1 次共 ≤ 4 次），总上游请求 <= 预扣 10 次
        //    - 不写 voice-scheme-latencies.json
        let scheme_file = temp.path().join("voice-scheme-latencies.json");
        assert!(!scheme_file.exists());
        let ok_res = client
            .post(format!("{base}/debug/v1/voice/chain-test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"accept_cost": true}))
            .send()
            .unwrap();
        assert_eq!(ok_res.status(), 200);
        let body: Value = ok_res.json().unwrap();
        let body_text = serde_json::to_string(&body).unwrap();
        assert_eq!(body["ok"], true, "{body}");
        assert_eq!(body["failed_step"], Value::Null);
        assert_eq!(body["input_source"], "synthesized");
        assert!(body["prepare_ms"].as_u64().is_some());
        assert!(body["first_audio_ms"].as_u64().is_some());
        assert!(body["recognized_chars"].as_u64().unwrap() > 0);
        assert!(body["reply_chars"].as_u64().unwrap() > 0);
        assert_eq!(body["quota"]["reserved"], 10);
        assert_eq!(body["quota"]["remaining"], 90);
        let steps = body["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 5);
        assert_eq!(
            steps
                .iter()
                .map(|s| s["key"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["vad", "asr", "jev", "llm", "tts"]
        );
        for st in steps {
            assert_eq!(st["status"], "passed", "{st}");
        }
        assert!(
            steps[3]["first_token_ms"].as_u64().is_some(),
            "llm 应给出结构化首字耗时"
        );
        assert!(
            steps[4]["first_token_ms"].as_u64().is_some(),
            "tts 应给出首块耗时"
        );
        // 脱敏校验：不含音频、原文或 URL
        assert!(!body_text.contains("第一句请注意"), "绝不能返回回复原文");
        assert!(!body_text.contains("三毫米椴木刻字"), "绝不能返回识别原文");
        assert!(!body_text.contains("data:audio"), "绝不能返回音频");
        assert!(!body_text.contains(&fake_base), "绝不能返回上游 URL");
        // 实际请求次数 <= 预扣（种子 1 + 尾步最多 3 句 = 4 次 TTS；ASR 1；Jev 1；LLM 1；合计 7 <= 10）
        let tts_count = tts_hits.load(Ordering::SeqCst);
        assert!(
            tts_count <= 4,
            "AI 整链尾步最多合成 3 句（含种子共 ≤ 4 次），实际 TTS 请求 {tts_count}"
        );
        let total_upstream = asr_hits.load(Ordering::SeqCst)
            + jev_hits.load(Ordering::SeqCst)
            + llm_hits.load(Ordering::SeqCst)
            + tts_count;
        assert!(
            total_upstream <= 10,
            "总上游请求 {total_upstream} 不得超过预扣 10"
        );
        assert!(
            !scheme_file.exists(),
            "AI 整链不得写入 voice-scheme-latencies.json"
        );

        // 4. 种子录音失败：单独表达 failed_step: "seed"，五步全部 not_run
        fail_tts_seed.store(true, Ordering::Release);
        let seed_fail = client
            .post(format!("{base}/debug/v1/voice/chain-test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"accept_cost": true}))
            .send()
            .unwrap();
        assert_eq!(seed_fail.status(), 200);
        let seed_body: Value = seed_fail.json().unwrap();
        assert_eq!(seed_body["ok"], false);
        assert_eq!(seed_body["failed_step"], "seed");
        for st in seed_body["steps"].as_array().unwrap() {
            assert_eq!(
                st["status"], "not_run",
                "种子失败时五步均须为 not_run：{st}"
            );
        }
        fail_tts_seed.store(false, Ordering::Release);

        // 5. 总时限超时：短总时限在 slow_llm 期间中断并返回 category = timeout
        slow_llm.store(true, Ordering::Release);
        let timeout_out = builtin
            .run_chain_test_with_options(
                &serde_json::json!({}),
                ChainTestOptions {
                    max_tts_sentences: Some(3),
                    total_timeout: Some(Duration::from_millis(120)),
                    cancel_rx: None,
                    record_scheme_latency: false,
                    disable_http_retries: true,
                    skip_unbound_jev: true,
                    check_vram_conflict: true,
                    before_outbound: None,
                },
            )
            .unwrap();
        assert!(!timeout_out.structured.ok);
        let failed_key = timeout_out.structured.failed_step.as_deref().unwrap();
        let failed_step = timeout_out
            .structured
            .steps
            .iter()
            .find(|s| s.key == failed_key)
            .unwrap();
        assert_eq!(
            failed_step.category,
            Some(laser_runtime::provider_registry::SlotProbeErrorCategory::Timeout)
        );
        slow_llm.store(false, Ordering::Release);

        // 6. 显存冲突保护：已有重型合成占用显存时返回 409 vram_conflict（0 预扣）
        let mut vs_clone = moss_voice::settings::load(&settings_file);
        vs_clone.builtin_local.managed_indextts = true;
        moss_voice::settings::save(&settings_file, &vs_clone).unwrap();
        builtin
            .heavy_tts_conflict_for_test
            .store(true, Ordering::Release);
        let quota_before_vram = builtin.status()["debug_inject"]["quota"]["reserved"]
            .as_u64()
            .unwrap();
        let vram_res = client
            .post(format!("{base}/debug/v1/voice/chain-test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"accept_cost": true}))
            .send()
            .unwrap();
        assert_eq!(vram_res.status(), 409);
        assert_eq!(vram_res.json::<Value>().unwrap()["error"], "vram_conflict");
        assert_eq!(
            builtin.status()["debug_inject"]["quota"]["reserved"]
                .as_u64()
                .unwrap(),
            quota_before_vram
        );
        builtin
            .heavy_tts_conflict_for_test
            .store(false, Ordering::Release);
        vs_clone.builtin_local.managed_indextts = false;
        moss_voice::settings::save(&settings_file, &vs_clone).unwrap();

        // 7. 桌面按钮 chain_test 原行为与返回字段不变（含 audio_data_url、reply_text、recognized_text，且写方案估算文件）
        let tts_before_desktop = tts_hits.load(Ordering::SeqCst);
        let desktop_out = builtin.chain_test(&serde_json::json!({})).unwrap();
        assert_eq!(desktop_out["section"], "chain");
        assert_eq!(desktop_out["ok"], true, "{desktop_out}");
        assert!(
            desktop_out["reply_text"]
                .as_str()
                .unwrap()
                .contains("第一句请注意")
        );
        assert!(
            desktop_out["recognized_text"]
                .as_str()
                .unwrap()
                .contains("三毫米椴木")
        );
        assert!(
            desktop_out["reply_audio_data_url"]
                .as_str()
                .unwrap()
                .starts_with("data:audio/wav;base64,")
        );
        assert!(desktop_out["steps"]["vad"]["ok"].as_bool().unwrap());
        assert!(desktop_out["steps"]["tts"]["ok"].as_bool().unwrap());
        assert!(
            tts_hits.load(Ordering::SeqCst) - tts_before_desktop >= 5,
            "桌面按钮不截断 3 句上限（种子 1 + 全部 5 句）"
        );
        assert!(
            scheme_file.is_file(),
            "桌面按钮照常写回 voice-scheme-latencies.json"
        );

        builtin.shutdown();
    }

    /// 端到端联调：用真实宿主 127.0.0.1 调试监听 + 假上游运行真实 `node scripts/ai-test.mjs run ai.slot` 与 `run ai.chain`，
    /// 证明 CLI 命令、validateDebugResponse 契约校验与后端真实实现完全对齐（仅联调证据，非真实云端实测）。
    #[test]
    fn e2e_real_host_listener_with_ai_test_cli_slot_and_chain() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::process::Command;

        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host.clone())).0.unwrap();

        let wav_bytes = make_speech_like_wav(16_000, 600);
        let fake_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let fake_addr = fake_listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in fake_listener.incoming().flatten() {
                let mut stream = stream;
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let header_end = loop {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break 0;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                if header_end == 0 {
                    continue;
                }
                let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                let content_len = head
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                while buf.len() < header_end + content_len {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let first_line = head.lines().next().unwrap_or("");
                let req_body = String::from_utf8_lossy(&buf[header_end..]);
                if first_line.starts_with("GET /v1/models") {
                    let body = br#"{"data":[{"id":"demo-img"}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(body);
                } else if first_line.contains("/audio/speech") {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        wav_bytes.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(&wav_bytes);
                } else if first_line.contains("/audio/transcriptions") {
                    let body = r#"{"text":"你好，三毫米椴木怎么刻字？"}"#.as_bytes();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(body);
                } else if first_line.contains("/systemone") || first_line.contains("/decisions") {
                    let body = serde_json::json!({
                        "answers": {
                            "quick_read": {"type": "choice", "choice": "none", "confidence": 0.99},
                            "tool_laser_query": {"type": "noul", "noul": 0.1},
                            "tool_laser_generate": {"type": "noul", "noul": 0.1},
                            "tool_laser_control": {"type": "noul", "noul": 0.1},
                            "tool_info_plugin": {"type": "noul", "noul": 0.1},
                            "tool_home_agent": {"type": "noul", "noul": 0.1},
                            "tool_music_device": {"type": "noul", "noul": 0.1},
                            "mem_0": {"type": "noul", "noul": 0.8},
                        }
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(body.as_bytes());
                } else if first_line.contains("/chat/completions") {
                    let sse = if req_body.contains("get_time") {
                        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"get_time\",\"arguments\":\"\"}}]}}]}\n\ndata: [DONE]\n\n"
                    } else {
                        "data: {\"choices\":[{\"delta\":{\"content\":\"三毫米椴木刻字建议用中等速度并保持通风。\"}}]}\n\ndata: [DONE]\n\n"
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        sse.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(sse.as_bytes());
                }
            }
        });

        let fake_base = format!("http://{fake_addr}/v1");
        let settings_file = builtin.host.runtime_root.path.join("settings.json");
        let mut vs = moss_voice::settings::load(&settings_file);
        vs.builtin_local.vad = false;
        vs.builtin_local.asr = false;
        vs.builtin_local.tts = false;
        vs.builtin_local.jev_filter_enabled = true;
        vs.builtin_local.jev_model = "typesafe/jev-1.14".into();
        moss_voice::settings::save(&settings_file, &vs).unwrap();

        for (slot, model) in [
            (ModelSlotKind::DrawImage, "demo-img"),
            (ModelSlotKind::VoiceLlm, "e2e-llm"),
            (ModelSlotKind::VoiceAsr, "whisper-1"),
            (ModelSlotKind::VoiceJev, "onejev_1_6_4b"),
            (ModelSlotKind::VoiceTts, "tts-1"),
        ] {
            super::super::registry_bridge::test_bind_quick_slot(
                &host,
                slot,
                ProviderProtocolFamily::LocalGateway,
                &fake_base,
                None,
                model,
                if slot == ModelSlotKind::VoiceTts {
                    moss_ai_protocol::registry::SlotExtras {
                        voice: Some("alloy".into()),
                        speed: Some(1.0),
                        ..Default::default()
                    }
                } else {
                    moss_ai_protocol::registry::SlotExtras::default()
                },
            );
        }

        builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();

        let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let script = repo_root.join("scripts/ai-test.mjs");

        // 1. node scripts/ai-test.mjs run ai.slot --slot voice_llm --count 2 --accept-cost --json
        let slot_out = Command::new("node")
            .arg(&script)
            .args([
                "run",
                "ai.slot",
                "--slot",
                "voice_llm",
                "--count",
                "2",
                "--accept-cost",
                "--runtime-dir",
                temp.path().to_str().unwrap(),
                "--json",
            ])
            .current_dir(repo_root)
            .output()
            .expect("spawn node ai-test.mjs ai.slot");
        let slot_stdout = String::from_utf8_lossy(&slot_out.stdout);
        let slot_stderr = String::from_utf8_lossy(&slot_out.stderr);
        assert!(
            slot_out.status.success(),
            "ai.slot CLI 失败（code={:?}）\nstdout: {slot_stdout}\nstderr: {slot_stderr}",
            slot_out.status.code()
        );
        let slot_json: Value = serde_json::from_str(slot_stdout.trim()).unwrap();
        println!("E2E ai.slot stdout: {}", slot_stdout.trim());
        assert_eq!(slot_json["exit_code"], 0, "{slot_stdout}");
        assert_eq!(slot_json["results"][0]["status"], "passed");
        assert_eq!(slot_json["results"][0]["passed_samples"], 2);

        // 2. node scripts/ai-test.mjs run ai.chain --count 1 --accept-cost --json
        let chain_out = Command::new("node")
            .arg(&script)
            .args([
                "run",
                "ai.chain",
                "--count",
                "1",
                "--accept-cost",
                "--runtime-dir",
                temp.path().to_str().unwrap(),
                "--json",
            ])
            .current_dir(repo_root)
            .output()
            .expect("spawn node ai-test.mjs ai.chain");
        let chain_stdout = String::from_utf8_lossy(&chain_out.stdout);
        let chain_stderr = String::from_utf8_lossy(&chain_out.stderr);
        assert!(
            chain_out.status.success(),
            "ai.chain CLI 失败（code={:?}）\nstdout: {chain_stdout}\nstderr: {chain_stderr}",
            chain_out.status.code()
        );
        let chain_json: Value = serde_json::from_str(chain_stdout.trim()).unwrap();
        println!("E2E ai.chain stdout: {}", chain_stdout.trim());
        assert_eq!(chain_json["exit_code"], 0, "{chain_stdout}");
        assert_eq!(chain_json["results"][0]["status"], "passed");
        assert_eq!(chain_json["results"][0]["passed_samples"], 1);

        builtin.shutdown();
    }

    #[test]
    fn item2_reopen_while_old_listener_draining_keeps_new_port_protected() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host.clone())).0.unwrap();

        // 开启第一代监听 A
        let st1 = builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        let port_a = st1["debug_inject"]["port"].as_u64().unwrap() as u16;
        let token_a = read_debug_token(temp.path());

        // 挂起一个慢上游请求，让第一代监听 A 的 graceful shutdown 推迟退出
        let hang_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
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
                    std::thread::sleep(Duration::from_millis(10));
                }
                let body = br#"{"answers":{}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes());
                let _ = s.write_all(body);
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

        let token_a_bg = token_a.clone();
        let inflight = std::thread::spawn(move || {
            let _ = blocking_client()
                .post(format!(
                    "http://127.0.0.1:{port_a}/debug/v1/ai/slots/voice_jev/test"
                ))
                .header("Authorization", format!("Bearer {token_a_bg}"))
                .json(&serde_json::json!({"accept_cost": true}))
                .send();
        });
        let dl = std::time::Instant::now() + Duration::from_secs(3);
        while !hang_entered.load(Ordering::SeqCst) {
            assert!(std::time::Instant::now() < dl);
            std::thread::sleep(Duration::from_millis(10));
        }

        // 测试进行中关开关：旧监听 A 释放监听 socket 后仍在排空旧连接；
        // 立刻用同端口（模拟生产默认 18009）开启第二代监听 B，再放行旧请求让旧监听 A 退出收尾。
        builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
            .unwrap();
        let new_exp = unix_now_secs() + 3600;
        let port_b = builtin
            .ensure_host_debug_listener(port_a, new_exp)
            .expect("同端口重开第二代监听 B 应成功");
        assert_eq!(
            port_b, port_a,
            "生产默认端口 18009 场景下新旧两代可能复用同一端口"
        );
        builtin.sync_live_voice_ports_for(None);
        assert!(
            host.api_service.forbid_loopback_ports().contains(&port_b),
            "重开后新端口必须已加入自环保护"
        );

        hang_release.store(true, Ordering::SeqCst);
        let _ = inflight.join();
        // 给旧监听 A 的 drop 回调足够时间执行完毕
        std::thread::sleep(Duration::from_millis(150));

        assert!(
            host.api_service.forbid_loopback_ports().contains(&port_b),
            "旧监听 A 收尾退出绝不能清掉新监听 B（port={port_b}）的自环保护"
        );
        assert_eq!(builtin.bound_host_debug_api_port(), Some(port_b));

        // 过期瞬间竞态：把监听器定时到已过期（但不触发 on_expired 清理 debug_listener 槽位），
        // 等监听器自然退出后再立刻调用 ensure_host_debug_listener，绝不能复用已停监听！
        builtin.debug_gate.set_on_expired(None);
        builtin.debug_gate.enable(token_a, 1, 1);
        if let Ok(slot) = builtin.debug_listener.lock()
            && let Some(h) = slot.as_ref()
        {
            h.update_expires_at(1);
        }
        std::thread::sleep(Duration::from_millis(150));
        let fresh_exp = unix_now_secs() + 3600;
        let fresh_token = "a".repeat(64);
        builtin
            .debug_gate
            .enable(fresh_token.clone(), unix_now_secs(), fresh_exp);
        let port_c = builtin
            .ensure_host_debug_listener(0, fresh_exp)
            .expect("过期瞬间重开应重建新监听");
        let ok = blocking_client()
            .get(format!("http://127.0.0.1:{port_c}/debug/v1/manifest"))
            .header("Authorization", format!("Bearer {fresh_token}"))
            .send()
            .expect("过期瞬间重开的新监听必须存活可访问（绝不能拿到已停监听）");
        assert_eq!(ok.status(), 200);

        builtin.shutdown();
    }

    #[test]
    fn item3_disable_switch_mid_chain_cancels_and_stops_further_upstream_calls() {
        use std::net::TcpListener;

        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host.clone())).0.unwrap();

        let wav = make_speech_like_wav(16_000, 600);
        let asr_entered = Arc::new(AtomicBool::new(false));
        let asr_entered_bg = asr_entered.clone();
        let asr_release = Arc::new(AtomicBool::new(false));
        let asr_release_bg = asr_release.clone();
        let llm_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let llm_hits_bg = llm_hits.clone();
        let tts_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let tts_hits_bg = tts_hits.clone();

        let fake = TcpListener::bind("127.0.0.1:0").unwrap();
        let fake_addr = fake.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in fake.incoming().flatten() {
                let mut stream = stream;
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let header_end = loop {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break 0;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                if header_end == 0 {
                    continue;
                }
                let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                let content_len = head
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                while buf.len() < header_end + content_len {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let first_line = head.lines().next().unwrap_or("");
                if first_line.contains("/audio/transcriptions") {
                    asr_entered_bg.store(true, Ordering::SeqCst);
                    while !asr_release_bg.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(15));
                    }
                    let body = r#"{"text":"你好，三毫米椴木怎么刻？"}"#.as_bytes();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(body);
                } else if first_line.contains("/chat/completions") {
                    llm_hits_bg.fetch_add(1, Ordering::SeqCst);
                    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"好的。\"}}]}\n\ndata: [DONE]\n\n";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        sse.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(sse.as_bytes());
                } else if first_line.contains("/audio/speech") {
                    tts_hits_bg.fetch_add(1, Ordering::SeqCst);
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        wav.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(&wav);
                }
            }
        });

        let fake_base = format!("http://{fake_addr}/v1");
        let settings_file = builtin.host.runtime_root.path.join("settings.json");
        let mut vs = moss_voice::settings::load(&settings_file);
        vs.builtin_local.vad = false;
        vs.builtin_local.asr = false;
        vs.builtin_local.tts = false;
        vs.builtin_local.jev_filter_enabled = false;
        moss_voice::settings::save(&settings_file, &vs).unwrap();

        for (slot, model) in [
            (ModelSlotKind::VoiceAsr, "whisper-1"),
            (ModelSlotKind::VoiceLlm, "cancel-llm"),
            (ModelSlotKind::VoiceTts, "tts-1"),
        ] {
            super::super::registry_bridge::test_bind_quick_slot(
                &host,
                slot,
                ProviderProtocolFamily::LocalGateway,
                &fake_base,
                None,
                model,
                moss_ai_protocol::registry::SlotExtras {
                    voice: (slot == ModelSlotKind::VoiceTts).then(|| "alloy".into()),
                    speed: (slot == ModelSlotKind::VoiceTts).then_some(1.0),
                    ..Default::default()
                },
            );
        }

        let settings_file = builtin.host.runtime_root.path.join("settings.json");
        let mut vs = moss_voice::settings::load(&settings_file);
        vs.builtin_ws_port = 0;
        vs.builtin_http_port = 0;
        moss_voice::settings::save(&settings_file, &vs).unwrap();
        let st = builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
        let token = read_debug_token(temp.path());
        let audio_b64 = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            make_speech_like_wav(16_000, 600),
        );

        let chain_done = Arc::new(AtomicBool::new(false));
        let chain_done_bg = chain_done.clone();
        let chain_thread = std::thread::spawn(move || {
            let client = reqwest::blocking::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(15))
                .build()
                .unwrap();
            let _ = client
                .post(format!("http://127.0.0.1:{port}/debug/v1/voice/chain-test"))
                .header("Authorization", format!("Bearer {token}"))
                .json(&serde_json::json!({
                    "accept_cost": true,
                    "audio_wav_base64": audio_b64,
                }))
                .send();
            chain_done_bg.store(true, Ordering::SeqCst);
        });

        let dl = std::time::Instant::now() + Duration::from_secs(3);
        while !asr_entered.load(Ordering::SeqCst) {
            assert!(std::time::Instant::now() < dl, "ASR 未进入假上游");
            std::thread::sleep(Duration::from_millis(10));
        }

        // 整链在 ASR 挂起期间关闭调试开关：宿主必须立即向在途整链发取消信号（不等 ASR 放行，整链即刻结束），
        // 且放行 ASR 后绝不再发 LLM 或 TTS 请求。
        builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
            .unwrap();
        let cancel_dl = std::time::Instant::now() + Duration::from_secs(2);
        while !chain_done.load(Ordering::SeqCst) && std::time::Instant::now() < cancel_dl {
            std::thread::sleep(Duration::from_millis(20));
        }
        let cancelled_while_asr_hung = chain_done.load(Ordering::SeqCst);
        asr_release.store(true, Ordering::SeqCst);
        let _ = chain_thread.join();
        std::thread::sleep(Duration::from_millis(100));

        assert!(
            cancelled_while_asr_hung,
            "关闭调试开关时必须主动取消在途整链，不等上游超时"
        );
        assert_eq!(
            llm_hits.load(Ordering::SeqCst),
            0,
            "关闭调试开关后整链必须立即停止，不得继续发 LLM 请求"
        );
        assert_eq!(
            tts_hits.load(Ordering::SeqCst),
            0,
            "关闭调试开关后整链必须立即停止，不得继续发 TTS 请求"
        );
        builtin.shutdown();
    }

    #[test]
    fn item5_desktop_chain_test_unaffected_by_ai_vram_conflict_gate() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host)).0.unwrap();

        let settings_file = builtin.host.runtime_root.path.join("settings.json");
        let mut vs = moss_voice::settings::load(&settings_file);
        vs.builtin_local.managed_indextts = true;
        moss_voice::settings::save(&settings_file, &vs).unwrap();

        builtin
            .heavy_tts_conflict_for_test
            .store(true, Ordering::Release);

        // 桌面按钮 chain_test 不启用 AI 显存冲突拦截（不会返回 409 vram_conflict）
        let desktop_res = builtin.chain_test(&serde_json::json!({}));
        assert!(
            !matches!(&desktop_res, Err(err) if err.code == "vram_conflict"),
            "桌面按钮 chain_test 行为不应受 AI 显存冲突预检改变，实际：{desktop_res:?}"
        );

        builtin.shutdown();
    }

    #[test]
    fn item6_tts_synthesize_enforces_laser_and_voice_turn_gates_for_edge_and_local() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host.clone())).0.unwrap();

        // 绑定免费 EdgeTts
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceTts,
            ProviderProtocolFamily::EdgeTts,
            "wss://127.0.0.1:9/edge",
            None,
            "zh-CN-XiaoxiaoNeural",
            moss_ai_protocol::registry::SlotExtras {
                voice: Some("zh-CN-XiaoxiaoNeural".into()),
                speed: Some(1.0),
                ..Default::default()
            },
        );
        let settings_file = builtin.host.runtime_root.path.join("settings.json");
        let mut vs = moss_voice::settings::load(&settings_file);
        vs.builtin_ws_port = 0;
        vs.builtin_http_port = 0;
        moss_voice::settings::save(&settings_file, &vs).unwrap();
        let st = builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
        let token = read_debug_token(temp.path());
        builtin.start().unwrap();
        let base = format!("http://127.0.0.1:{port}");
        let client = blocking_client();

        // 激光忙碌 / 状态未知 / 真实对话活跃时，Edge（免费云端）与本地合成均必须返回 409
        for (model_id, label) in [("cloud", "EdgeTts"), ("kokoro", "local")] {
            *builtin.laser_job_probe_override.lock().unwrap() = Some(Some(true));
            let res_laser = client
                .post(format!("{base}/debug/v1/tts/synthesize"))
                .header("Authorization", format!("Bearer {token}"))
                .json(&serde_json::json!({"model_id": model_id, "text": "你好"}))
                .send()
                .unwrap();
            assert_eq!(
                res_laser.status(),
                409,
                "{label} 在激光任务活跃时必须 409 拒绝，实际：{}",
                res_laser.status()
            );
            assert_eq!(
                res_laser.json::<Value>().unwrap()["error"],
                "laser_job_active"
            );

            *builtin.laser_job_probe_override.lock().unwrap() = Some(None);
            let res_unknown = client
                .post(format!("{base}/debug/v1/tts/synthesize"))
                .header("Authorization", format!("Bearer {token}"))
                .json(&serde_json::json!({"model_id": model_id, "text": "你好"}))
                .send()
                .unwrap();
            assert_eq!(res_unknown.status(), 409, "{label} 激光状态未知必须 409");
            *builtin.laser_job_probe_override.lock().unwrap() = None;

            builtin
                .active_voice_turn_for_test
                .store(true, Ordering::Release);
            let res_voice = client
                .post(format!("{base}/debug/v1/tts/synthesize"))
                .header("Authorization", format!("Bearer {token}"))
                .json(&serde_json::json!({"model_id": model_id, "text": "你好"}))
                .send()
                .unwrap();
            assert_eq!(res_voice.status(), 409, "{label} 真实对话活跃时必须 409");
            assert_eq!(
                res_voice.json::<Value>().unwrap()["error"],
                "voice_turn_active"
            );
            builtin
                .active_voice_turn_for_test
                .store(false, Ordering::Release);
        }

        // 重型本地合成（Qwen3-TTS）在显存冲突时返回 409 vram_conflict
        let qwen_spec = local_models::spec("qwen3_tts_0_6b").unwrap();
        let qwen_dir = local_models::install_path(builtin.models.root(), qwen_spec);
        fs::create_dir_all(&qwen_dir).unwrap();
        for rel in qwen_spec.required {
            let f = fs::File::create(qwen_dir.join(rel)).unwrap();
            if *rel == qwen_spec.path {
                f.set_len(qwen_spec.size).unwrap();
            }
        }
        builtin
            .heavy_tts_conflict_for_test
            .store(true, Ordering::Release);
        let vram_local = client
            .post(format!("{base}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"model_id": "qwen3_tts_0_6b", "text": "你好"}))
            .send()
            .unwrap();
        assert_eq!(vram_local.status(), 409);
        assert_eq!(
            vram_local.json::<Value>().unwrap()["error"],
            "vram_conflict"
        );
        builtin
            .heavy_tts_conflict_for_test
            .store(false, Ordering::Release);

        builtin.shutdown();
    }

    #[test]
    fn item7_ws_slot_probe_returns_null_http_status_and_local_tts_error_reports_local_source() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host.clone())).0.unwrap();

        // 1. 注入一个返回 http_status: None 的 WebSocket 槽位探针，核验调试接口如实返 null 而非编造 200
        struct NullStatusWsProbe;
        impl laser_runtime::provider_registry::VoiceSlotProbeRunner for NullStatusWsProbe {
            fn run(
                &self,
                _req: laser_runtime::provider_registry::VoiceSlotProbeRequest,
            ) -> std::pin::Pin<
                Box<
                    dyn std::future::Future<
                            Output = Result<
                                laser_runtime::provider_registry::VoiceSlotProbeResult,
                                laser_runtime::provider_registry::VoiceSlotProbeError,
                            >,
                        > + Send,
                >,
            > {
                Box::pin(async {
                    let wav = moss_voice_providers::wav::encode_wav(&[100, -100], 16_000);
                    let url = format!(
                        "data:audio/wav;base64,{}",
                        moss_voice::models::encode_base64(&wav)
                    );
                    Ok(laser_runtime::provider_registry::VoiceSlotProbeResult {
                        http_status: None,
                        elapsed_ms: 5,
                        message: "模型可用".into(),
                        warning: None,
                        audio_data_url: Some(url),
                        stages: None,
                    })
                })
            }
        }
        host.api_service
            .set_voice_slot_probe_runner(Arc::new(NullStatusWsProbe));
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceTts,
            ProviderProtocolFamily::EdgeTts,
            "wss://127.0.0.1:9/edge",
            None,
            "zh-CN-XiaoxiaoNeural",
            moss_ai_protocol::registry::SlotExtras {
                voice: Some("zh-CN-XiaoxiaoNeural".into()),
                speed: Some(1.0),
                ..Default::default()
            },
        );
        let settings_file = builtin.host.runtime_root.path.join("settings.json");
        let mut vs = moss_voice::settings::load(&settings_file);
        vs.builtin_ws_port = 0;
        vs.builtin_http_port = 0;
        moss_voice::settings::save(&settings_file, &vs).unwrap();
        let st = builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
        let token = read_debug_token(temp.path());
        let base = format!("http://127.0.0.1:{port}");
        let res = blocking_client()
            .post(format!("{base}/debug/v1/ai/slots/voice_tts/test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"accept_cost": false}))
            .send()
            .unwrap();
        assert_eq!(res.status(), 200);
        let body: Value = res.json().unwrap();
        assert_eq!(body["ok"], true);
        assert!(
            body["http_status"].is_null(),
            "WebSocket 协议无 HTTP 状态码时必须返回 null，绝不能编造 200：{body}"
        );

        // 2. 整链本地合成未安装（用真实录音绕过种子步骤，进入第 5 棒 TTS 构造失败）-> steps[tts].source 必须为 "local" 而非 "cloud"
        let fake = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let fake_addr = fake.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in fake.incoming().flatten() {
                let mut stream = stream;
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let header_end = loop {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break 0;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                if header_end == 0 {
                    continue;
                }
                let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                let content_len = head
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                while buf.len() < header_end + content_len {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let first_line = head.lines().next().unwrap_or("");
                if first_line.contains("/audio/transcriptions") {
                    let body = r#"{"text":"测试本地合成来源"}"#.as_bytes();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(body);
                } else if first_line.contains("/chat/completions") {
                    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"你好。\"}}]}\n\ndata: [DONE]\n\n";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        sse.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(sse.as_bytes());
                }
            }
        });
        let fake_base = format!("http://{fake_addr}/v1");
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceAsr,
            ProviderProtocolFamily::LocalGateway,
            &fake_base,
            None,
            "whisper-1",
            moss_ai_protocol::registry::SlotExtras::default(),
        );
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceLlm,
            ProviderProtocolFamily::LocalGateway,
            &fake_base,
            None,
            "local-src-llm",
            moss_ai_protocol::registry::SlotExtras::default(),
        );
        let settings_file = builtin.host.runtime_root.path.join("settings.json");
        let mut vs = moss_voice::settings::load(&settings_file);
        vs.builtin_local.vad = false;
        vs.builtin_local.asr = false;
        vs.builtin_local.jev_filter_enabled = false;
        vs.builtin_local.tts = true;
        vs.builtin_local.tts_model = "kokoro".into();
        // 启用未准备好的受管克隆（优先级高于云端绑定），触发第 5 棒本地克隆构造失败
        vs.builtin_local.managed_indextts = true;
        moss_voice::settings::save(&settings_file, &vs).unwrap();

        let audio_b64 = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            make_speech_like_wav(16_000, 600),
        );
        let out = builtin
            .run_chain_test_with_options(
                &serde_json::json!({"audio_wav_base64": audio_b64}),
                ChainTestOptions {
                    max_tts_sentences: Some(3),
                    total_timeout: Some(Duration::from_secs(10)),
                    cancel_rx: None,
                    record_scheme_latency: false,
                    disable_http_retries: true,
                    skip_unbound_jev: true,
                    check_vram_conflict: false,
                    before_outbound: None,
                },
            )
            .unwrap();
        assert_eq!(out.structured.failed_step.as_deref(), Some("tts"));
        let tts_step = out
            .structured
            .steps
            .iter()
            .find(|s| s.key == "tts")
            .unwrap();
        assert_eq!(
            tts_step.source,
            Some("local"),
            "本地/受管克隆合成构造失败时 source 必须如实标为 local，实际：{tts_step:?}"
        );

        builtin.shutdown();
    }

    #[test]
    fn item8_explicit_slot_model_must_be_in_shared_candidate_list_else_404_zero_outbound() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host.clone())).0.unwrap();

        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_bg = hits.clone();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                hits_bg.fetch_add(1, Ordering::SeqCst);
                let sse =
                    "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                    sse.len()
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceLlm,
            ProviderProtocolFamily::LocalGateway,
            &format!("http://{addr}/v1"),
            None,
            "registered-model-a",
            moss_ai_protocol::registry::SlotExtras::default(),
        );
        let st = builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
        let token = read_debug_token(temp.path());
        let base = format!("http://127.0.0.1:{port}");
        let client = blocking_client();

        let listed: Value = client
            .get(format!("{base}/debug/v1/ai/models?slot=voice_llm"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .unwrap()
            .json()
            .unwrap();
        let pid = listed["models"][0]["provider_id"]
            .as_str()
            .unwrap()
            .to_owned();

        // 指定未登记在账本或绑定中的任意模型名 -> 404 model_not_found，0 外发、0 预扣
        let bad = client
            .post(format!("{base}/debug/v1/ai/slots/voice_llm/test"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({
                "accept_cost": true,
                "provider_id": pid,
                "model_id": "unregistered-random-model-xyz",
            }))
            .send()
            .unwrap();
        assert_eq!(
            bad.status(),
            404,
            "未登记在候选列表里的模型必须返回 404 model_not_found，实际：{}",
            bad.status()
        );
        assert_eq!(bad.json::<Value>().unwrap()["error"], "model_not_found");
        assert_eq!(hits.load(Ordering::SeqCst), 0, "拒测必须 0 外发");
        assert_eq!(
            builtin.status()["debug_inject"]["quota"]["reserved"],
            0,
            "拒测必须 0 预扣"
        );

        builtin.shutdown();
    }

    #[test]
    fn polish_glued_path_redaction_quota_high_water_and_token_restore_bounds() {
        // 1. 粘连路径与 Windows 路径脱敏
        let glued = scrub_and_truncate_debug_text(
            r#"读取失败：/Users/alice/secret.txt 与(/home/bob/data.db)及路径:C:\Users\alice\cfg.json和"D:/private/a.txt"，访问(https://secret.example.com/v1/x)"#,
            240,
        );
        assert!(
            !glued.contains("/Users/alice"),
            "未脱敏 macOS 粘连路径：{glued}"
        );
        assert!(
            !glued.contains("/home/bob"),
            "未脱敏 Linux 括号粘连路径：{glued}"
        );
        assert!(
            !glued.contains("C:\\Users\\alice"),
            "未脱敏 Windows 粘连路径：{glued}"
        );
        assert!(
            !glued.contains("D:/private"),
            "未脱敏 Windows 正斜杠路径：{glued}"
        );
        assert!(
            !glued.contains("secret.example.com"),
            "未脱敏括号粘连 URL：{glued}"
        );

        // 2. 配额内存高水位：磁盘文件被改小（reserved 从 12 改为 1）时取大值，绝不倒退
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host)).0.unwrap();
        builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        assert_eq!(builtin.reserve_debug_quota(12).unwrap().reserved, 12);

        let quota_path = temp.path().join(DEBUG_QUOTA_REL);
        let mut q: Value = serde_json::from_slice(&fs::read(&quota_path).unwrap()).unwrap();
        q["reserved"] = serde_json::json!(1);
        fs::write(&quota_path, serde_json::to_vec(&q).unwrap()).unwrap();

        let after_tamper = builtin.reserve_debug_quota(1).unwrap();
        assert_eq!(
            after_tamper.reserved, 13,
            "配额文件被改小时必须取内存高水位（12）再加 1 = 13，实际：{after_tamper:?}"
        );

        // 3. 令牌恢复时间边界：未来 issued_at 或有效期超过 24 小时一律拒绝恢复
        builtin.shutdown();
        let now = unix_now_secs();
        for (issued_at, expires_at, label) in [
            (now + 3600, now + 7200, "未来 issued_at"),
            (
                now.saturating_sub(10),
                now + 48 * 3600,
                "有效期超过 24 小时",
            ),
        ] {
            let meta_path = temp.path().join(DEBUG_META_REL);
            let bad_meta = serde_json::json!({
                "host": "127.0.0.1",
                "port": 18009,
                "issued_at": issued_at,
                "expires_at": expires_at,
                "token_file": DEBUG_TOKEN_REL,
            });
            fs::write(&meta_path, serde_json::to_vec(&bad_meta).unwrap()).unwrap();
            let host_bad = Arc::new(
                laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
            );
            let b_bad = init(Some(host_bad)).0.unwrap();
            assert_eq!(
                b_bad.status()["debug_inject"]["enabled"],
                false,
                "{label} 必须拒绝恢复并作废令牌"
            );
            b_bad.shutdown();
            // 重写设置与令牌供下一轮测试
            let _ = moss_voice::settings::update_voice(&temp.path().join("settings.json"), |s| {
                s.builtin_local.debug_text_inject_enabled = true;
                Ok(())
            });
            let _ = fs::create_dir_all(temp.path().join(DEBUG_DIR_REL));
            let _ = fs::write(
                temp.path().join(DEBUG_TOKEN_REL),
                format!("{}\n", "b".repeat(64)),
            );
        }
    }

    #[test]
    fn polish_jev_connectivity_vs_timeout_and_manifest_tts_paid_consistency() {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host.clone())).0.unwrap();

        // 绑定 LocalGateway 到 voice_tts -> tts_bench 列表与 manifest voice.tts 必须均视为可能计费（paid=true / reserve=1）
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceTts,
            ProviderProtocolFamily::LocalGateway,
            "http://127.0.0.1:9/v1",
            None,
            "tts-1",
            moss_ai_protocol::registry::SlotExtras {
                voice: Some("alloy".into()),
                speed: Some(1.0),
                ..Default::default()
            },
        );
        use moss_voice_server::DebugTtsBenchControl as _;
        let ctrl = super::tts_bench::DesktopTtsBenchControl::new(Arc::downgrade(&builtin));
        let overview = ctrl.list_models().unwrap();
        let cloud_entry = overview.models.iter().find(|m| m.id == "cloud").unwrap();
        assert!(
            cloud_entry.paid,
            "离线合成列表中的 LocalGateway 必须与实际预扣一致标为 paid=true"
        );

        let manifest = builtin.build_debug_manifest();
        let tts_test = manifest["tests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == "voice.tts")
            .unwrap();
        assert_ne!(
            tts_test["may_bill"], "no",
            "已配置付费/未知计费云端合成时，manifest voice.tts 必须如实标注可能收费：{tts_test}"
        );
        assert_eq!(tts_test["reserve"], 1, "{tts_test}");

        // Jev 连接被拒 -> 结构化分类必须为 connectivity（不能落成 unknown）
        let dead_port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        super::super::registry_bridge::test_bind_quick_slot(
            &host,
            ModelSlotKind::VoiceJev,
            ProviderProtocolFamily::LocalGateway,
            &format!("http://127.0.0.1:{dead_port}/v1"),
            None,
            "onejev_1_6_4b",
            moss_ai_protocol::registry::SlotExtras::default(),
        );
        let st = builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        let port = st["debug_inject"]["port"].as_u64().unwrap() as u16;
        let token = read_debug_token(temp.path());
        let jev_res: Value = blocking_client()
            .post(format!(
                "http://127.0.0.1:{port}/debug/v1/ai/slots/voice_jev/test"
            ))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"accept_cost": true}))
            .send()
            .unwrap()
            .json()
            .unwrap();
        assert_eq!(jev_res["ok"], false);
        assert_eq!(
            jev_res["error"]["category"], "connectivity",
            "Jev 连不上必须归类 connectivity 而非 unknown：{jev_res}"
        );

        builtin.shutdown();
    }
}
