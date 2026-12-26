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
use axum::extract::{DefaultBodyLimit, FromRequest, Path, Query, Request, State};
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
    DEBUG_JSON_BODY_LIMIT, DebugAuthGrant, VoiceHandleProvider, bind_loopback_listener,
    voice_routes, wrap_debug_router,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use super::chain_test::{
    ChainTestOptions, ChainTestSnapshot, apply_chain_test_local_override,
    decode_chain_test_recording_wav,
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

pub(super) struct CancelOnDrop(pub(super) tokio::sync::watch::Sender<bool>);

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

/// 调试响应中供应商显示名统一脱敏（移除凭据、URL、本机路径与非回环 IP）；
/// 脱敏后若无实质可读名称，则回退为 `fallback_provider_id`。桌面界面原名不受影响。
pub(super) fn sanitize_debug_provider_name(raw: &str, fallback_provider_id: &str) -> String {
    let scrubbed = scrub_and_truncate_debug_text(raw, 120);
    let meaningful = scrubbed
        .replace("<url>", "")
        .replace("<path>", "")
        .replace("<ip>", "")
        .replace("[REDACTED]", "");
    if meaningful.trim().is_empty() {
        fallback_provider_id.trim().to_owned()
    } else {
        scrubbed
    }
}

fn is_url_delimiter(ch: char) -> bool {
    ch.is_whitespace()
        || !ch.is_ascii()
        || matches!(
            ch,
            '"' | '\''
                | '`'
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
                | '|'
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
                | '！'
                | '？'
        )
}

fn is_hard_local_path_boundary(ch: char) -> bool {
    matches!(
        ch,
        '\r' | '\n'
            | '\t'
            | '"'
            | '\''
            | '`'
            | '['
            | ']'
            | '{'
            | '}'
            | '<'
            | '>'
            | ','
            | ';'
            | '|'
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
            | '！'
            | '？'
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
    let bytes = rest.as_bytes();
    for prefix in [
        b"/users/".as_slice(),
        b"/home/",
        b"/private/",
        b"/var/",
        b"/tmp/",
        b"/opt/",
        b"/applications/",
        b"/volumes/",
        b"/library/",
    ] {
        if bytes.len() >= prefix.len() && bytes[..prefix.len()].eq_ignore_ascii_case(prefix) {
            return true;
        }
    }
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

/// 消费一段本机路径（允许中文用户名/文件夹名、空格如 `Application Support` 以及路径内括号如 `Program Files (x86)\`），
/// 遇到引号、换行、中英文句界标点或非路径括号即停，拿不准边界时宁可多遮以杜绝残留用户名或目录名。
fn consume_local_path_span(rest: &str) -> usize {
    let mut end = 0usize;
    let mut iter = rest.char_indices().peekable();
    while let Some((rel, ch)) = iter.next() {
        if is_hard_local_path_boundary(ch) {
            break;
        }
        if ch == ':' && rel >= 2 {
            break;
        }
        if ch == ')' {
            // 只有紧跟路径分隔符的 `)`（如 `Program Files (x86)\MOSS`）才留在路径内；否则结束（如 `(/home/张三/a.txt)`）
            let next_is_sep = iter
                .peek()
                .is_some_and(|&(_, nch)| matches!(nch, '/' | '\\'));
            if !next_is_sep {
                break;
            }
        }
        if ch == '(' {
            // 仅当同一段内存在 `)` 紧跟 `/` 或 `\` 时才视作路径内括号（如 `Program Files (x86)\`），
            // 否则在 `(` 前截停以保留 ` (os error 2)` 一类后缀说明
            let tail = &rest[rel + 1..];
            let has_path_paren = tail.find(')').is_some_and(|close_pos| {
                let inside = &tail[..close_pos];
                !inside.chars().any(is_hard_local_path_boundary)
                    && tail[close_pos + 1..].starts_with(['/', '\\'])
            });
            if !has_path_paren {
                break;
            }
        }
        end = rel + ch.len_utf8();
    }
    // 去掉紧贴边界符号前的尾随空格（如 `open <path> (os error 2)` 保留 ` (` 前空格）
    while end > 0 && rest.as_bytes()[end - 1] == b' ' {
        end -= 1;
    }
    end
}

/// 扫描并替换任意位置（含中文冒号、括号、引号、中文用户名与空格目录名）的 URL、Unix 路径与 Windows 盘符路径。
fn strip_urls_and_local_paths(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut idx = 0usize;
    while idx < input.len() {
        let rest = &input[idx..];
        if match_url_prefix(rest) {
            out.push_str("<url>");
            let mut end = 0usize;
            for (rel, ch) in rest.char_indices() {
                if is_url_delimiter(ch) {
                    break;
                }
                end = rel + ch.len_utf8();
            }
            if end == 0 {
                let ch = rest.chars().next().unwrap();
                idx += ch.len_utf8();
            } else {
                idx += end;
            }
            continue;
        }
        if match_local_path_prefix(rest) {
            // 避免把英文字母单词中间的 "a:/..." 误判（要求前一个字符不是 ASCII 字母数字）
            let prev_alnum = out
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric());
            if !(rest.as_bytes()[0].is_ascii_alphabetic() && prev_alnum) {
                out.push_str("<path>");
                let span = consume_local_path_span(rest);
                if span == 0 {
                    let ch = rest.chars().next().unwrap();
                    idx += ch.len_utf8();
                } else {
                    idx += span;
                }
                continue;
            }
        }
        let ch = rest.chars().next().unwrap();
        out.push(ch);
        idx += ch.len_utf8();
    }
    out
}

pub(super) fn url_is_loopback(raw: &str) -> bool {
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
pub(super) struct HostAiTestState {
    pub(super) builtin: std::sync::Weak<BuiltinVoice>,
}

impl HostAiTestState {
    pub(super) fn upgrade(&self) -> Result<Arc<BuiltinVoice>, Response> {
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
pub(super) struct SlotCandidateModel {
    pub(super) provider_id: String,
    pub(super) provider_name: String,
    pub(super) model_id: String,
    pub(super) protocol: ProviderProtocolFamily,
    pub(super) base_url: String,
    pub(super) may_bill: &'static str,
    pub(super) reserve: u32,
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

/// 读取请求体后立即复核门禁签发的 [`DebugAuthGrant`] 代次仍与当前活跃令牌一致。
/// 供现有及后续调试写接口（槽位、整链、摄像头、声纹、记忆等）共用，拦截“慢速上传正文期间关后重开/过期/退出”竞态。
pub(super) struct VerifiedDebugBytes {
    pub(super) auth: DebugAuthGrant,
    pub(super) bytes: Bytes,
}

impl FromRequest<HostAiTestState> for VerifiedDebugBytes {
    type Rejection = Response;

    async fn from_request(req: Request, state: &HostAiTestState) -> Result<Self, Self::Rejection> {
        let Some(auth) = req.extensions().get::<DebugAuthGrant>().copied() else {
            return Err(DebugApiReject::new(
                401,
                "unauthorized",
                "缺少调试令牌代次凭证",
                "请通过调试入口携带有效的 Authorization: Bearer 令牌重试。",
                false,
            )
            .into_response());
        };
        let bytes = Bytes::from_request(req, state)
            .await
            .map_err(|err| err.into_response())?;
        let builtin = state.upgrade()?;
        builtin
            .verify_debug_auth_grant(auth)
            .map_err(DebugApiReject::into_response)?;
        Ok(Self { auth, bytes })
    }
}

async fn post_ai_slot_test(
    State(state): State<HostAiTestState>,
    Path(slot_raw): Path<String>,
    verified: VerifiedDebugBytes,
) -> Response {
    let builtin = match state.upgrade() {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let auth = verified.auth;
    let body = verified.bytes;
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
    let _cancel_on_drop = CancelOnDrop(cancel_tx.clone());
    let accept_cost = req.accept_cost;

    match tokio::task::spawn_blocking(move || {
        builtin.execute_debug_slot_test(
            auth,
            slot,
            accept_cost,
            explicit_target,
            cancel_tx,
            cancel_rx,
        )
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

async fn post_voice_chain_test(
    State(state): State<HostAiTestState>,
    verified: VerifiedDebugBytes,
) -> Response {
    let builtin = match state.upgrade() {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let auth = verified.auth;
    let body = verified.bytes;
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
    let _cancel_on_drop = CancelOnDrop(cancel_tx.clone());

    match tokio::task::spawn_blocking(move || {
        builtin.execute_debug_chain_test(auth, req, cancel_tx, cancel_rx)
    })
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

pub(super) fn token_fingerprint_hex(token: &str) -> String {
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

pub(super) struct ActiveAiTestCancelEntry {
    pub(super) generation: u64,
    pub(super) tx: tokio::sync::watch::Sender<bool>,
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
            list.retain(|entry| !entry.tx.same_channel(&self.tx));
        }
    }
}

/// 所有本机调试测试接口（槽位、整链、离线合成及后续摄像头/声纹/记忆测试）必经的唯一公共会话入口。
/// 构造时原子完成：令牌代次核对 -> 全局单飞互斥 -> 激光/真实对话互斥 -> 按令牌代次登记取消通道；
/// 任何配额预扣必须经由本会话（或携带同一 `DebugAuthGrant`）再次核对代次一致，否则拒绝且 0 外发、0 预扣。
pub(super) struct DebugTestSession {
    builtin: Arc<BuiltinVoice>,
    auth: DebugAuthGrant,
    cancel_rx: tokio::sync::watch::Receiver<bool>,
    _busy_guard: AiTestBusyGuard,
    _active_cancel: ActiveAiTestCancelGuard,
}

impl DebugTestSession {
    pub(super) fn auth(&self) -> DebugAuthGrant {
        self.auth
    }

    pub(super) fn cancel_rx(&self) -> tokio::sync::watch::Receiver<bool> {
        self.cancel_rx.clone()
    }

    pub(super) fn verify_active(&self) -> Result<(), DebugApiReject> {
        self.builtin.verify_debug_auth_grant(self.auth)
    }

    pub(super) fn reserve_quota(&self, count: u32) -> Result<DebugQuotaSnapshot, DebugApiReject> {
        self.builtin.reserve_debug_quota_for(self.auth, count)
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
            .route(
                "/debug/v1/asr/transcribe",
                post(super::ai_test_asr::post_asr_transcribe),
            )
            .layer(DefaultBodyLimit::max(DEBUG_CHAIN_BODY_LIMIT));
        let host_routes = Router::new()
            .route("/debug/v1/manifest", get(get_manifest))
            .route("/debug/v1/ai/models", get(get_ai_models))
            .route("/debug/v1/ai/slots/{slot}/test", post(post_ai_slot_test))
            .route(
                "/debug/v1/camera/capture",
                post(super::ai_test_senses::post_camera_capture),
            )
            .route(
                "/debug/v1/speaker/check",
                post(super::ai_test_senses::post_speaker_check),
            )
            .route(
                "/debug/v1/memory/check",
                post(super::ai_test_senses::post_memory_check),
            )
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
        let colab_active = self.active_colab(&settings).ok().flatten().is_some();
        self.preview_chain_test_plan_for(
            local,
            override_forces_local_tts,
            colab_active,
            has_recording,
        )
    }

    /// 基于已冻结的配置快照评估整链可用性与最坏预扣次数（本地模型是否安装按当下磁盘实时重算）。
    fn preview_chain_test_plan_for(
        &self,
        local: &moss_voice::settings::BuiltinLocal,
        override_forces_local_tts: bool,
        colab_active: bool,
        has_recording: bool,
    ) -> (bool, Option<String>, Option<String>, &'static str, u32) {
        let colab_takes_tts = colab_active && !override_forces_local_tts;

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
        let (llm_ok, llm_err, llm_bill, llm_cost) = if colab_active {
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
                            let safe_provider_name =
                                sanitize_debug_provider_name(&provider_name, &provider_id);
                            json!({
                                "slot": slot.as_str(),
                                "bound": true,
                                "provider_id": provider_id,
                                "provider_name": safe_provider_name,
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

        let mut tests = vec![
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
        tests.push(self.build_asr_debug_manifest_entry());
        let (senses_entries, senses_snapshot) = self.build_senses_manifest();
        tests.extend(senses_entries);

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
            "senses": senses_snapshot,
        })
    }

    /// `list_debug_slot_models` 与 `execute_debug_slot_test` 显式目标校验共用的单一候选判定函数。
    /// 返回 `(registry_revision, candidates)`，保证显式 `(provider_id, model_id)` 严格受同一候选集合约束。
    pub(super) fn collect_slot_candidate_models(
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
                    provider_name: sanitize_debug_provider_name(&record.name, &record.id),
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
        self: &Arc<Self>,
        auth: DebugAuthGrant,
        slot: ModelSlotKind,
        accept_cost: bool,
        explicit_target: Option<(String, String)>,
        cancel_tx: tokio::sync::watch::Sender<bool>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) -> Result<Value, DebugApiReject> {
        let session = self.begin_debug_test_session_with_cancel(auth, cancel_tx, cancel_rx)?;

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
        let quota_after = session.reserve_quota(reserve)?;

        // 3. 经 `laser-api` 窄公开方法执行实测（绑定 expected_registry_revision，账本变更即 409 拒发）
        let report = self
            .host
            .api_service
            .run_trusted_ai_slot_test(
                slot,
                &provider_id,
                &model_id,
                Some(expected_registry_revision),
                session.cancel_rx(),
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

        let safe_provider_name =
            sanitize_debug_provider_name(&report.provider_name, &report.provider_id);
        Ok(json!({
            "ok": report.ok,
            "slot": report.slot.as_str(),
            "provider_id": report.provider_id,
            "provider_name": safe_provider_name,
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
        self: &Arc<Self>,
        auth: DebugAuthGrant,
        req: DebugChainTestRequest,
        cancel_tx: tokio::sync::watch::Sender<bool>,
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

        // 一次性冻结配置快照（设置、本地覆盖、Colab 凭据），估价、锁内复核与执行严格共用同一份不可变快照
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
        let colab = self.active_colab(&settings).map_err(|err| {
            DebugApiReject::new(
                err.status,
                "slot_unavailable",
                scrub_and_truncate_debug_text(&err.message, 200),
                "请检查 Colab 配置后重试。",
                false,
            )
        })?;
        let snapshot = ChainTestSnapshot {
            settings,
            effective_local,
            override_forces_local_tts,
            colab,
        };

        // 统一公共会话入口：核对令牌代次 + 单飞互斥 + 激光/真实对话互斥 + 原子登记同代取消通道（均在预扣前）
        let session = self.begin_debug_test_session_with_cancel(auth, cancel_tx, cancel_rx)?;

        // 先锁定账本修订号再估算费用计划，防止估算到外发以及整链中途改绑定导致超预扣
        let expected_rev = self.host.db.lock().ok().and_then(|db| {
            read_registry_snapshot(&db)
                .ok()
                .map(|s| s.registry_revision)
        });
        let has_recording = raw_audio.is_some();
        let (available, unavailable_reason, next_step, may_bill, reserve) = self
            .preview_chain_test_plan_for(
                &snapshot.effective_local,
                snapshot.override_forces_local_tts,
                snapshot.colab.is_some(),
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

        #[cfg(test)]
        self.fire_chain_step_resolved_hook("priced");

        // 配额预扣挂在整链单点显存预检之后、任何本地拉起或外发之前，并复核账本修订号、设置与本地模型安装态未发生并发漂移。
        let expected_settings_json = serde_json::to_string(&snapshot.settings).ok();
        let snap_local_for_check = snapshot.effective_local.clone();
        let snap_force_local_tts = snapshot.override_forces_local_tts;
        let snap_colab_active = snapshot.colab.is_some();
        let quota_slot: Arc<Mutex<Option<Result<DebugQuotaSnapshot, DebugApiReject>>>> =
            Arc::new(Mutex::new(None));
        let quota_slot_hook = quota_slot.clone();
        let self_weak = self.self_weak.clone();
        let session_auth = session.auth();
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
            // 此处已持 chain_test_lock（与删除本地模型互斥）：用同一份不可变快照重算本地模型是否仍已安装
            let (_, _, _, current_bill, current_reserve) = host_builtin
                .preview_chain_test_plan_for(
                    &snap_local_for_check,
                    snap_force_local_tts,
                    snap_colab_active,
                    has_recording,
                );
            if current_rev != expected_rev
                || current_settings_json != expected_settings_json
                || (current_bill, current_reserve) != (may_bill, reserve)
            {
                let reject = DebugApiReject::new(
                    409,
                    "config_changed",
                    "预扣校验与执行之间账本、语音设置或本地模型已变更，已中止本次整链测试（0 外发、0 预扣）",
                    "请重新发起整链测试以按最新配置核验费用。",
                    true,
                );
                let err = CenterError::new(reject.code, reject.http_status, reject.message.clone());
                if let Ok(mut slot) = quota_slot_hook.lock() {
                    *slot = Some(Err(reject));
                }
                return Err(err);
            }
            match host_builtin.reserve_debug_quota_for(session_auth, reserve) {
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
                    cancel_rx: Some(session.cancel_rx()),
                    record_scheme_latency: false,
                    disable_http_retries: true,
                    skip_unbound_jev: true,
                    check_vram_conflict: true,
                    expected_registry_revision: expected_rev,
                    frozen_snapshot: Some(snapshot),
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

        let mut st = outcome.structured;
        for step in &mut st.steps {
            if let Some(raw_name) = step.provider_name.as_deref() {
                let fallback = step
                    .provider_id
                    .as_deref()
                    .or(step.source)
                    .unwrap_or(step.key);
                step.provider_name = Some(sanitize_debug_provider_name(raw_name, fallback));
            }
        }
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

    /// 核对请求的 [`DebugAuthGrant`] 代次仍对应当前活跃且未过期的令牌。
    pub(super) fn verify_debug_auth_grant(
        &self,
        auth: DebugAuthGrant,
    ) -> Result<(), DebugApiReject> {
        self.debug_gate
            .verify_grant(auth)
            .map_err(|(status, body)| {
                let code_str = body
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("unauthorized");
                let code: &'static str = match code_str {
                    "token_expired" => "token_expired",
                    "debug_disabled" => "debug_disabled",
                    _ => "unauthorized",
                };
                let message = body
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("调试令牌无效或已失效")
                    .to_owned();
                DebugApiReject::new(
                    status.as_u16(),
                    code,
                    message,
                    "请在 MOSS 桌面端「AI 中心 › AI 测试与验收」确认调试开关状态并使用最新令牌重试。",
                    false,
                )
            })
    }

    /// 所有本机调试测试接口（含槽位、整链、离线合成及后续摄像头/声纹/记忆接口）必经的公共会话入口。
    pub(super) fn begin_debug_test_session(
        self: &Arc<Self>,
        auth: DebugAuthGrant,
    ) -> Result<DebugTestSession, DebugApiReject> {
        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        self.begin_debug_test_session_with_cancel(auth, cancel_tx, cancel_rx)
    }

    /// 同 [`Self::begin_debug_test_session`]，绑定调用方（如 HTTP 处理器 `CancelOnDrop`）持有的取消通道。
    pub(super) fn begin_debug_test_session_with_cancel(
        self: &Arc<Self>,
        auth: DebugAuthGrant,
        cancel_tx: tokio::sync::watch::Sender<bool>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) -> Result<DebugTestSession, DebugApiReject> {
        self.verify_debug_auth_grant(auth)?;
        let busy_guard = self.try_acquire_ai_test_guard()?;
        self.check_no_active_laser_or_voice()?;
        let active_cancel = self.register_active_ai_test_cancel_for(auth, cancel_tx)?;
        Ok(DebugTestSession {
            builtin: self.clone(),
            auth,
            cancel_rx,
            _busy_guard: busy_guard,
            _active_cancel: active_cancel,
        })
    }

    /// 在持有 `active_ai_test_cancels` 锁的前提下二次核对 `auth` 代次一致后登记取消通道，
    /// 彻底消除“关开关/重开/退出广播取消之后旧代任务才登记”的 TOCTOU 竞态。
    fn register_active_ai_test_cancel_for(
        &self,
        auth: DebugAuthGrant,
        tx: tokio::sync::watch::Sender<bool>,
    ) -> Result<ActiveAiTestCancelGuard, DebugApiReject> {
        let mut list = self
            .active_ai_test_cancels
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.verify_debug_auth_grant(auth)?;
        list.push(ActiveAiTestCancelEntry {
            generation: auth.generation,
            tx: tx.clone(),
        });
        Ok(ActiveAiTestCancelGuard {
            builtin: self.self_weak.clone(),
            tx,
        })
    }

    /// 向全部在途调试测试广播取消信号（关开关、过期清理或退出桌面时调用；纯叶锁不阻塞）。
    pub(super) fn broadcast_cancel_active_ai_tests(&self) {
        if let Ok(list) = self.active_ai_test_cancels.lock() {
            for entry in list.iter() {
                let _ = entry.tx.send(true);
            }
        }
    }

    /// 仅向指定旧代次的已登记任务广播取消信号（过期清理遇已有新令牌时调用，绝不动新代）。
    pub(super) fn broadcast_cancel_ai_tests_for_generation(&self, target_gen: u64) {
        if let Ok(list) = self.active_ai_test_cancels.lock() {
            for entry in list.iter() {
                if entry.generation == target_gen {
                    let _ = entry.tx.send(true);
                }
            }
        }
    }

    /// 向除 `keep_gen` 以外的全部旧代已登记任务广播取消信号（重开开关时调用）。
    pub(super) fn broadcast_cancel_ai_tests_other_than(&self, keep_gen: u64) {
        if let Ok(list) = self.active_ai_test_cancels.lock() {
            for entry in list.iter() {
                if entry.generation != keep_gen {
                    let _ = entry.tx.send(true);
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn current_debug_auth_grant_for_test(&self) -> DebugAuthGrant {
        DebugAuthGrant {
            generation: self.debug_gate.snapshot().generation,
        }
    }

    #[cfg(test)]
    pub(super) fn enable_debug_gate_for_test(&self) -> DebugAuthGrant {
        let now = unix_now_secs();
        let generation = self
            .debug_gate
            .enable("t".repeat(64), now, now.saturating_add(3600));
        DebugAuthGrant { generation }
    }

    /// 回收横评单槽缓存子进程（不置 `stopping` 标志，严禁在持有 `server` 锁时调用）。
    pub(super) fn clear_debug_tts_bench_cached_worker(&self) {
        let ctrl = self.debug_tts_bench.lock().ok().and_then(|s| s.clone());
        if let Some(ctrl) = ctrl {
            let _ = ctrl.clear_cached_worker();
        }
    }

    /// 通知当前代宿主调试监听器优雅退出（非阻塞），返回其代次供调用方在释放 `server` 锁后按需等待。
    pub(super) fn signal_stop_host_debug_listener(&self) -> Option<u64> {
        if let Ok(mut slot) = self.debug_listener.lock()
            && let Some(handle) = slot.take()
        {
            let gen_id = handle.generation;
            handle.signal_stop();
            Some(gen_id)
        } else {
            None
        }
    }

    /// 在未持有 `server` 锁的前提下短暂等待指定代次监听器退出释放套接字（绝不清掉其他代次端口保护）。
    pub(super) fn wait_for_host_debug_listener_exit(&self, stopped_gen: Option<u64>) {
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

    /// 停止宿主持有的 `127.0.0.1` 调试监听（仅在未持有 `server` 锁时调用）：
    /// 先广播取消在途测试，再回收横评缓存子进程并等待当前代监听器退出释放套接字。
    pub(super) fn stop_host_debug_listener(&self) {
        self.broadcast_cancel_active_ai_tests();
        let stopped_gen = self.signal_stop_host_debug_listener();
        self.clear_debug_tts_bench_cached_worker();
        self.wait_for_host_debug_listener_exit(stopped_gen);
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

    /// 在发出可能收费的上游请求**之前**核对 `auth` 令牌代次仍与当前一致，再原子预扣 `count` 次配额并同步落盘；
    /// 预扣永不退还；令牌代次不符、已过期/关闭、文件缺失、损坏、指纹不符、剩余不足或写盘失败一律拒绝外发。
    fn reserve_debug_quota_for(
        &self,
        auth: DebugAuthGrant,
        count: u32,
    ) -> Result<DebugQuotaSnapshot, DebugApiReject> {
        let _guard = self
            .debug_quota_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.verify_debug_auth_grant(auth)?;
        let gate_snap = self.debug_gate.snapshot();
        let Some(token) = (gate_snap.enabled && gate_snap.generation == auth.generation)
            .then_some(gate_snap.token)
            .flatten()
            .filter(|t| !t.is_empty())
        else {
            return Err(DebugApiReject::new(
                401,
                "unauthorized",
                "当前请求使用的旧调试令牌已失效，已拒绝预扣配额",
                "请使用最新调试令牌重试。",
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

    /// 抢占调试入口全局单飞互斥锁（私有，仅通过 [`Self::begin_debug_test_session`] 进入）。
    fn try_acquire_ai_test_guard(&self) -> Result<AiTestBusyGuard, DebugApiReject> {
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
#[path = "ai_test_tests.rs"]
mod stage1_tests;
