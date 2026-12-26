//! 统一模型供应商账本（Provider Registry）桌面主窗口独占管理路由、最小就绪态与三级模型发现（PR-05）。
//!
//! 安全基线：
//! - 全部 `/api/ai/providers*`、`/api/ai/slots*` 与只读静态目录 `/api/ai-providers/catalog` 路由严格要求
//!   `CallerContext::Desktop`（`require_ai_provider_desktop_only`），并已在 `process_trace.rs` 鉴权前整条排除过程记录；
//! - `GET /api/ai/readiness` 面向 CLI / 局域网仅返回不含地址、密钥与模型目录的最小就绪态摘要；
//! - 全部修改接口均为单项/增量 `GET / POST / PUT / DELETE`（体量远低于 64 KiB，不放宽 CORS 白名单）；
//! - 全部网络请求在释放所有存储锁之后执行；遇 `localhost` 强制先 DNS 解析核验全回环并锁定 `.resolve_to_addrs` + `.no_proxy()`；
//! - 动态实时拦截指向 MOSS 自身 HTTP / 语音监听端口的自环请求。

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use laser_runtime::jev_feedback::OfficialCloudJevOrigin;
use laser_runtime::provider_registry::{
    ALL_SLOT_KINDS, CreateProviderInput, KeyAction, MODEL_CATALOG_AUTO_SYNC_INTERVAL_MS,
    MODEL_CATALOG_MAX_DOWNLOAD_BYTES, MODEL_CATALOG_SYNC_URL, ModelCatalogSyncStatus,
    ProviderRegistryError, RegistrySnapshot, SlotBindingInspection, SlotProbeErrorCategory,
    SlotProbeStages, UpdateProviderInput, UpsertProviderModelInput, VoiceSlotProbeError,
    VoiceSlotProbeRequest, active_public_model_catalog, cleanup_legacy_model_secrets,
    create_provider, delete_provider, delete_provider_model, evaluate_registry_lifecycle,
    inspect_slot_binding, merge_provider_models, now_ms, parse_slot_kind,
    provider_api_key_secret_name, read_cached_model_catalog, read_model_catalog_auto_sync,
    read_model_catalog_sync_status, read_provider_record, read_registry_snapshot,
    registry_write_lock, reveal_provider_api_key, save_cached_model_catalog, set_slot_binding,
    should_run_model_catalog_auto_sync, touch_model_catalog_last_checked, update_provider,
    upsert_provider_model, verify_draft_outbound_url, verify_provider_outbound_target,
    write_model_catalog_auto_sync,
};
use moss_ai_protocol::capability::{
    ProviderModelEntry, parse_compat_model_entry, parse_ollama_show_capabilities,
    parse_openrouter_models,
};
use moss_ai_protocol::http_client::{
    HttpClientOptions, async_client_builder, blocking_client_builder,
};
use moss_ai_protocol::registry::{
    KeyRequirement, LocalGatewayPreset, ModelSlotKind, ProviderProtocolFamily,
    RegistryLifecycleState, SlotBinding, SlotExtras,
};
use moss_ai_protocol::ssrf::{allowed_resolved_addresses, is_loopback_host, is_public_ip};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::http::{failure, http_json, parse_json_object, success};
use crate::{ApiService, read_runtime_settings};

const MAX_PROVIDER_BODY_BYTES: usize = 64 * 1024;
const MAX_REFRESH_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_SMALL_PROBE_BYTES: usize = 512 * 1024;
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const TYPESAFE_PROBE_TIMEOUT: Duration = Duration::from_secs(20);
const MODELS_REFRESH_TOTAL_TIMEOUT: Duration = Duration::from_secs(20);
const MODEL_CATALOG_SYNC_TIMEOUT: Duration = Duration::from_secs(20);
const MODEL_CATALOG_AUTO_SYNC_STARTUP_DELAY: Duration = Duration::from_secs(8);
pub(crate) const MODEL_CATALOG_AUTO_SYNC_POLL_INTERVAL: Duration = Duration::from_secs(30 * 60);
const MODEL_CATALOG_MAX_ETAG_BYTES: usize = 256;
const MODEL_CATALOG_ENV_DISABLE_AUTO_SYNC: &str = "MOSS_DISABLE_MODEL_CATALOG_AUTO_SYNC";
const OPENROUTER_REFRESH_BUDGET: Duration = Duration::from_secs(8);
const OLLAMA_SHOW_BUDGET: Duration = Duration::from_secs(3);
const MAX_OLLAMA_SHOW_MODELS: usize = 24;
const MAX_MODEL_PAGES: usize = 5;
const VOICE_PROBE_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 试听 data URL 上限。超过则拒绝，不把超大响应塞进 JSON。
const MAX_AUDIO_DATA_URL_BYTES: usize = 2 * 1024 * 1024;
const IMAGE_PRESET_WARNING: &str =
    "该模型为内置官方预设（未出现在兼容列表接口中），可在画板直接生成验证";
const IMAGE_CATALOG_UNCONFIRMED: &str = "无法确认模型是否在远端生图列表中，可在画板直接生成验证";
const IMAGE_CATALOG_404: &str =
    "该服务商不提供模型列表接口（HTTP 404），无法通过免费检查确认账号，请直接在画板生成验证";

fn registry_error_json(err: &ProviderRegistryError) -> Vec<u8> {
    let mut extra = serde_json::Map::new();
    extra.insert("error_code".into(), json!(err.error_code()));
    if let ProviderRegistryError::RevisionConflict { current_revision } = err {
        extra.insert("current_revision".into(), json!(current_revision));
    }
    if let ProviderRegistryError::ProviderInUse { slots } = err {
        let names: Vec<&str> = slots.iter().map(|s| s.as_str()).collect();
        extra.insert("bound_slots".into(), json!(names));
    }
    http_json(
        err.status_code(),
        failure(err.user_message(), Some(Value::Object(extra))),
    )
}

fn percent_decode_segment(raw: &str) -> Result<String, String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err("路径中的百分号编码不完整".into());
            }
            let hex_str =
                std::str::from_utf8(&bytes[i + 1..i + 3]).map_err(|_| "路径编码非法".to_owned())?;
            let val = u8::from_str_radix(hex_str, 16)
                .map_err(|_| "路径中的百分号编码不是有效十六进制".to_owned())?;
            out.push(val);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "路径解码后不是有效 UTF-8".to_owned())
}

/// 构造发网客户端（§4.4 #1，I3）：
/// - 遇 `localhost`（不区分大小写）在共享总截止时间内通过限时解析线程解析全部 IP，
///   确认 100% 属于回环地址后通过 `.resolve_to_addrs` 锁定，防 hosts 劫持、DNS 重绑定与阻塞无界等待；
/// - 全部回环目标（`127.0.0.1` / `localhost` / `[::1]`）强制 `.no_proxy()` 与禁重定向。
pub(crate) fn build_pinned_blocking_client_for_url(
    raw_url: &str,
    timeout: Duration,
    disable_retries: bool,
) -> Result<reqwest::blocking::Client, String> {
    let deadline = Instant::now() + timeout;
    let parsed = reqwest::Url::parse(raw_url.trim()).map_err(|_| "请求地址格式无效".to_owned())?;
    let host = parsed.host_str().unwrap_or_default();
    let loopback = is_loopback_host(host);

    let pinned_localhost_addrs = if host.eq_ignore_ascii_case("localhost") {
        let port = parsed
            .port_or_known_default()
            .ok_or_else(|| "localhost 地址缺少有效端口".to_owned())?;
        let remaining_dns = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| "解析 localhost 超时".to_owned())?;
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("moss-localhost-dns".into())
            .spawn(move || {
                let _ = tx.send(("localhost", port).to_socket_addrs());
            })
            .map_err(|_| "无法启动 localhost 解析线程".to_owned())?;
        let addrs: Vec<SocketAddr> = rx
            .recv_timeout(remaining_dns)
            .map_err(|_| "解析 localhost 超时".to_owned())?
            .map_err(|_| "无法解析 localhost 地址".to_owned())?
            .collect();
        if addrs.is_empty() || addrs.iter().any(|a| !a.ip().is_loopback()) {
            return Err("localhost 解析到非回环 IP，已拦截（防 hosts 劫持）".to_owned());
        }
        Some(addrs)
    } else {
        None
    };

    let remaining = deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| "连接超时".to_owned())?;
    let mut builder = blocking_client_builder(HttpClientOptions {
        connect_timeout: remaining.min(Duration::from_secs(10)),
        no_proxy: loopback,
        disable_retries,
    })
    .timeout(remaining);

    if let Some(addrs) = pinned_localhost_addrs {
        builder = builder.resolve_to_addrs("localhost", &addrs);
    }

    builder.build().map_err(|_| "无法创建网络客户端".to_owned())
}

fn provider_probe_budget(_protocol: ProviderProtocolFamily, started: Instant) -> (Instant, u64) {
    (started + PROBE_TIMEOUT, PROBE_TIMEOUT.as_secs())
}

#[derive(Debug)]
enum ProviderTestEndpointError {
    Unsupported(&'static str),
    InvalidInput(&'static str),
}

enum AccountProbe {
    Passed { status_code: u16 },
    NoModelList,
}

fn provider_test_reject(err: ProviderTestEndpointError) -> Vec<u8> {
    match err {
        ProviderTestEndpointError::Unsupported(msg) => http_json(
            400,
            failure(
                msg,
                Some(json!({"error_code": "provider_test_unsupported_protocol"})),
            ),
        ),
        ProviderTestEndpointError::InvalidInput(msg) => http_json(
            400,
            failure(msg, Some(json!({"error_code": "invalid_input"}))),
        ),
    }
}

/// 测试桩把官方 HTTPS 换成回环源站，路径与查询保持不变。生产构建不改地址。
fn probe_transport_url(official: &str, override_origin: Option<&str>) -> String {
    #[cfg(test)]
    if official.starts_with("https://")
        && let Some(origin) = override_origin
        && let Ok(mut dest) = reqwest::Url::parse(origin)
        && dest.host_str() == Some("127.0.0.1")
        && let Ok(src) = reqwest::Url::parse(official)
    {
        dest.set_path(src.path());
        dest.set_query(src.query());
        return dest.to_string();
    }
    let _ = override_origin;
    official.to_owned()
}

fn provider_test_endpoint(
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: &str,
) -> Result<String, ProviderTestEndpointError> {
    let trimmed = base_url.trim().trim_end_matches('/');
    match protocol {
        ProviderProtocolFamily::OpenRouter => Ok(format!("{trimmed}/key")),
        ProviderProtocolFamily::TypeSafe => {
            let url = format!("{}/models", provider_models_base(protocol, trimmed));
            // 免费账号检查只允许官方模型列表，拒绝自定义路径与付费决策端点。
            if !moss_ai_protocol::url::validate_provider_base_url(protocol, &url)
                .is_ok_and(|parsed| parsed.path() == "/v1/models")
            {
                return Err(ProviderTestEndpointError::InvalidInput(
                    "TypeSafe 账号检查仅允许官方 /v1/models 端点",
                ));
            }
            Ok(url)
        }
        ProviderProtocolFamily::DashScope => {
            let api_base = moss_ai_protocol::url::dashscope_api_base_url(trimmed);
            let prefix = api_base.strip_suffix("/api/v1").unwrap_or(trimmed);
            Ok(format!("{prefix}/compatible-mode/v1/models"))
        }
        ProviderProtocolFamily::GeminiNative => {
            let root = trimmed
                .strip_suffix("/v1beta/models")
                .or_else(|| trimmed.strip_suffix("/v1beta"))
                .unwrap_or(trimmed)
                .trim_end_matches('/');
            Ok(format!("{root}/v1beta/models?pageSize=1"))
        }
        ProviderProtocolFamily::LocalGateway
            if gateway_preset == Some(LocalGatewayPreset::Ollama) =>
        {
            let root = trimmed
                .strip_suffix("/v1")
                .unwrap_or(trimmed)
                .trim_end_matches('/');
            Ok(format!("{root}/api/tags"))
        }
        ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::LocalGateway => {
            Ok(format!("{trimmed}/models"))
        }
        ProviderProtocolFamily::DoubaoWs => Err(ProviderTestEndpointError::Unsupported(
            "豆包语音（WebSocket 流式）不支持通用 HTTP 测试连接，请在语音设置中试听或识别验证",
        )),
        ProviderProtocolFamily::EdgeTts => Err(ProviderTestEndpointError::Unsupported(
            "微软 Edge 在线朗读（WebSocket 免密）不支持通用 HTTP 测试连接，请在语音设置中试听验证",
        )),
        ProviderProtocolFamily::GptSovits => Err(ProviderTestEndpointError::Unsupported(
            "自建克隆（GPT-SoVITS / IndexTTS）无免付费健康检查端点，不支持通用 HTTP 测试连接，请在语音设置中试听验证",
        )),
        ProviderProtocolFamily::Deepgram => Err(ProviderTestEndpointError::Unsupported(
            "Deepgram 请在「语音识别」或「语音合成」里点「测试模型」验证：会发 1 秒测试音频或合成一个单词，费用极少",
        )),
        ProviderProtocolFamily::FishAudio => Err(ProviderTestEndpointError::Unsupported(
            "Fish Audio 请在「语音合成」里点「测试模型」试听验证：会合成“你好”两个字",
        )),
        ProviderProtocolFamily::ElevenLabs => Err(ProviderTestEndpointError::Unsupported(
            "ElevenLabs 请在「语音合成」里点「测试模型」试听验证：会合成“你好”两个字",
        )),
        ProviderProtocolFamily::AssemblyAi => Err(ProviderTestEndpointError::Unsupported(
            "AssemblyAI 请在「语音识别」里点「测试模型」验证：会发 1 秒测试音频，费用极少",
        )),
    }
}

fn provider_models_base(protocol: ProviderProtocolFamily, base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    match protocol {
        ProviderProtocolFamily::DashScope => {
            let api_base = moss_ai_protocol::url::dashscope_api_base_url(trimmed);
            let prefix = api_base.strip_suffix("/api/v1").unwrap_or(trimmed);
            format!("{prefix}/compatible-mode/v1")
        }
        ProviderProtocolFamily::GeminiNative => trimmed
            .strip_suffix("/v1beta/models")
            .or_else(|| trimmed.strip_suffix("/v1beta"))
            .unwrap_or(trimmed)
            .trim_end_matches('/')
            .to_owned(),
        ProviderProtocolFamily::TypeSafe => {
            if let Some(root) = trimmed.strip_suffix("/v1/systemone") {
                format!("{root}/v1")
            } else if trimmed.ends_with("/v1") {
                trimmed.to_owned()
            } else {
                format!("{trimmed}/v1")
            }
        }
        ProviderProtocolFamily::OpenRouter
        | ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::LocalGateway
        | ProviderProtocolFamily::DoubaoWs
        | ProviderProtocolFamily::EdgeTts
        | ProviderProtocolFamily::GptSovits
        | ProviderProtocolFamily::Deepgram
        | ProviderProtocolFamily::FishAudio
        | ProviderProtocolFamily::ElevenLabs
        | ProviderProtocolFamily::AssemblyAi => trimmed.to_owned(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderTestDraft {
    protocol: ProviderProtocolFamily,
    #[serde(default)]
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: String,
    key_requirement: KeyRequirement,
    #[serde(default)]
    api_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderTestRequest {
    #[serde(default)]
    provider_id: Option<String>,
    #[serde(default)]
    draft: Option<ProviderTestDraft>,
}

pub(crate) struct PreparedAiProvidersTest {
    req: ProviderTestRequest,
    permit: crate::ai_tasks::SlowPermit,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SlotTestRequest {
    expected_registry_revision: Option<u64>,
    provider_id: String,
    model_id: String,
    #[serde(default)]
    for_edit: bool,
    #[serde(default)]
    extras: Option<Value>,
}

pub(crate) struct PreparedSlotTest {
    expected_registry_revision: Option<u64>,
    slot: ModelSlotKind,
    provider_id: String,
    model_id: String,
    for_edit: bool,
    extras: SlotExtras,
    permit: crate::ai_tasks::SlowPermit,
}

/// 供同进程受信宿主（`moss-voice-host` 本机 AI 测试入口）使用的槽位实测结构化结果。
/// 无论成功或失败均携带真实身份、`elapsed_ms` 与结构化错误分类，绝不含密钥、URL 或音频原文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedSlotTestReport {
    pub ok: bool,
    pub slot: ModelSlotKind,
    pub provider_id: String,
    pub provider_name: String,
    pub model_id: String,
    pub protocol: ProviderProtocolFamily,
    pub elapsed_ms: u64,
    pub stages: Option<SlotProbeStages>,
    pub http_status: Option<u16>,
    pub warning: Option<String>,
    pub error: Option<TrustedSlotTestError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedSlotTestError {
    pub code: String,
    pub category: SlotProbeErrorCategory,
    pub message: String,
}

/// 槽位实测未真正发起上游请求前的拒绝（或中途取消）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedSlotTestReject {
    pub http_status: u16,
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

struct LoadedSlotProbe {
    expected_registry_revision: Option<u64>,
    provider_id: String,
    provider_name: String,
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: String,
    official_url: String,
    vendor_id: Option<String>,
    strict_local_gateway: bool,
}

struct RefreshedSlotSecret {
    auth_scheme: moss_ai_protocol::registry::AuthHeaderScheme,
    api_key: Option<String>,
    binding_scope: moss_ai_protocol::registry::CredentialBindingScope,
    forbid_ports: Vec<u16>,
}

enum SlotProbeHit {
    Text {
        protocol: ProviderProtocolFamily,
        http_status: u16,
        class: crate::draw_ai_cloud::text::TextProbeClass,
    },
    Decision {
        protocol: ProviderProtocolFamily,
        http_status: u16,
        voice: bool,
    },
    Image {
        protocol: ProviderProtocolFamily,
        http_status: u16,
        in_catalog: bool,
        in_builtin_preset: bool,
        /// 列表没查全。不能据此说模型不在远端列表里。
        list_incomplete: bool,
    },
    Voice {
        protocol: ProviderProtocolFamily,
        http_status: Option<u16>,
        message: String,
        warning: Option<String>,
        audio_data_url: Option<String>,
        stages: Option<SlotProbeStages>,
    },
}

enum CatalogHop {
    Body(u16, Value),
    Missing,
    Failed {
        http_status: Option<u16>,
        category: SlotProbeErrorCategory,
        err: laser_contracts::draw_ai::DrawAiError,
    },
}

impl CatalogHop {
    fn failed_err(
        http_status: Option<u16>,
        category: SlotProbeErrorCategory,
        err: laser_contracts::draw_ai::DrawAiError,
    ) -> SlotProbeFailure {
        SlotProbeFailure::Upstream {
            http_status,
            category,
            message: err.message,
        }
    }
}

struct ImageCatalogProbe {
    status: u16,
    in_catalog: bool,
    in_builtin_preset: bool,
    list_incomplete: bool,
}

enum SlotProbeFailure {
    Http(Vec<u8>),
    Probe(laser_contracts::draw_ai::DrawAiError),
    Upstream {
        http_status: Option<u16>,
        category: SlotProbeErrorCategory,
        message: String,
    },
}

impl From<laser_contracts::draw_ai::DrawAiError> for SlotProbeFailure {
    fn from(err: laser_contracts::draw_ai::DrawAiError) -> Self {
        Self::Probe(err)
    }
}

struct SlotProbeCtx {
    deadline: Instant,
    timeout_secs: u64,
    transport_override: Option<String>,
    cancel_rx: tokio::sync::watch::Receiver<bool>,
    disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
    shutdown: std::sync::Arc<AtomicBool>,
    #[cfg(test)]
    poll_override: Option<u64>,
}

pub(crate) struct PreparedAiModelsRefresh {
    provider_id: String,
    permit: crate::ai_tasks::SlowPermit,
}

pub(crate) struct PreparedModelCatalogSync {
    runtime_root: PathBuf,
    permit: crate::ai_tasks::SlowPermit,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelCatalogSettingsBody {
    auto_sync_enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelCatalogSyncRequest {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModelCatalogSyncOutcome {
    Updated,
    NotModified,
    KeptBuiltinNewer,
}

impl ModelCatalogSyncOutcome {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Updated => "updated",
            Self::NotModified => "not_modified",
            Self::KeptBuiltinNewer => "kept_builtin_newer",
        }
    }
}

#[derive(Debug)]
pub(crate) enum ModelCatalogSyncError {
    Cancelled,
    Failed(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteProviderBody {
    /// 用户已确认：在用它的槽位一起改为未绑定；不带时在用就返回 409
    #[serde(default)]
    unbind_in_use: bool,
    expected_registry_revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetSlotBody {
    binding: SlotBinding,
    expected_registry_revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CleanupLegacyBody {
    expected_registry_revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutProviderBody {
    name: String,
    protocol: ProviderProtocolFamily,
    #[serde(default)]
    vendor_id: Option<String>,
    #[serde(default)]
    region_id: Option<String>,
    #[serde(default)]
    gateway_preset: Option<LocalGatewayPreset>,
    enabled: bool,
    base_url: String,
    key_requirement: KeyRequirement,
    key_action: KeyAction,
    expected_registry_revision: u64,
}

impl ApiService {
    /// 供桌面/语音宿主注入当前内置语音服务的真实监听端口，实时纳入自环 SSRF 拦截集合（§4.4 #2）。
    pub fn set_live_voice_ports(&self, ports: Vec<u16>) {
        if let Ok(mut slot) = self.live_voice_ports.write() {
            *slot = ports.into_iter().filter(|p| *p > 0).collect();
        }
    }

    /// 返回当前 MOSS 自身实际监听的全部本机端口（供 `moss-voice-host` 复用动态自环防绕过核验）。
    pub fn forbid_loopback_ports(&self) -> Vec<u16> {
        self.self_forbid_loopback_ports()
    }

    /// 收集当前 MOSS 自身实际监听的全部本机端口（HTTP actual_port + 配置端口 + 内置语音实时/配置端口）。
    pub(crate) fn self_forbid_loopback_ports(&self) -> Vec<u16> {
        let mut ports = Vec::new();
        let actual = self.actual_port.load(std::sync::atomic::Ordering::Acquire);
        if actual > 0 {
            ports.push(actual);
        }
        if self.settings.web_port > 0 && !ports.contains(&self.settings.web_port) {
            ports.push(self.settings.web_port);
        }
        if let Ok(guard) = self.live_voice_ports.read() {
            for &p in guard.iter() {
                if p > 0 && !ports.contains(&p) {
                    ports.push(p);
                }
            }
        }
        let settings = read_runtime_settings(self.runtime_path.as_deref());
        if let Some(voice) = settings.get("voice").and_then(Value::as_object) {
            let push_port = |ports: &mut Vec<u16>, p: u16| {
                if p > 0 && !ports.contains(&p) {
                    ports.push(p);
                }
            };
            let read_u16 = |key: &str, default_val: u16| -> u16 {
                voice
                    .get(key)
                    .and_then(Value::as_u64)
                    .and_then(|v| u16::try_from(v).ok())
                    .filter(|p| *p > 0)
                    .unwrap_or(default_val)
            };
            let mode = voice.get("mode").and_then(Value::as_str).unwrap_or("");
            if matches!(mode, "builtin" | "self_hosted") {
                push_port(&mut ports, read_u16("builtin_ws_port", 8000));
                push_port(&mut ports, read_u16("builtin_http_port", 8003));
                if voice
                    .get("builtin_mqtt_enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    push_port(&mut ports, read_u16("builtin_mqtt_port", 1883));
                    push_port(&mut ports, read_u16("builtin_udp_port", 8888));
                }
            }
        }
        ports
    }

    /// 严格要求 `CallerContext::Desktop`（对齐 `camera/mod.rs:286-303` 与规划 §5.3 #1）：
    /// 局域网一律 403 `lan_read_only`；未启用桌面会话的普通回环、语音、MCP、网关一律 403 `desktop_session_required`。
    pub(crate) fn require_ai_provider_desktop_only(
        &self,
        ctx: &laser_contracts::CallerContext,
    ) -> Option<Vec<u8>> {
        if matches!(ctx, laser_contracts::CallerContext::Desktop) {
            return None;
        }
        if matches!(ctx, laser_contracts::CallerContext::Lan { .. }) {
            return Some(http_json(
                403,
                failure(
                    "手机 / 局域网连接不能查看或修改统一模型供应商账本，请在电脑桌面主窗口操作",
                    Some(json!({"error_code": "lan_read_only"})),
                ),
            ));
        }
        Some(http_json(
            403,
            failure(
                "统一模型供应商账本仅允许在已认证的 MOSS 桌面主窗口操作",
                Some(json!({"error_code": "desktop_session_required"})),
            ),
        ))
    }

    pub(crate) fn route_ai_providers(
        &self,
        method: &str,
        _path: &str,
        route: &str,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Option<Vec<u8>> {
        if route == "/api/ai/readiness" {
            return Some(if method == "GET" {
                self.handle_ai_readiness()
            } else {
                http_json(405, failure("仅支持 GET 请求", None))
            });
        }

        if route == "/api/ai-providers/catalog" {
            if let Some(denied) = self.require_ai_provider_desktop_only(ctx) {
                return Some(denied);
            }
            return Some(if method == "GET" {
                self.handle_ai_providers_catalog()
            } else {
                http_json(405, failure("仅支持 GET 请求", None))
            });
        }

        if route == "/api/ai/providers" {
            if let Some(denied) = self.require_ai_provider_desktop_only(ctx) {
                return Some(denied);
            }
            return Some(match method {
                "GET" => self.handle_ai_providers_get(),
                "POST" => self.handle_ai_providers_create(body),
                _ => http_json(405, failure("不支持的请求方法", None)),
            });
        }

        if let Some(rest) = route.strip_prefix("/api/ai/providers/") {
            if let Some(denied) = self.require_ai_provider_desktop_only(ctx) {
                return Some(denied);
            }
            if rest == "test" {
                return Some(if method == "POST" {
                    match self.prepare_ai_providers_test(body, ctx) {
                        Ok(prepared) => self.execute_ai_providers_test(prepared, None),
                        Err(reject) => reject,
                    }
                } else {
                    http_json(405, failure("仅支持 POST 请求", None))
                });
            }
            if rest == "cleanup-legacy" {
                return Some(if method == "POST" {
                    self.handle_ai_providers_cleanup_legacy(body)
                } else {
                    http_json(405, failure("仅支持 POST 请求", None))
                });
            }
            if rest == "model-catalog" {
                return Some(if method == "GET" {
                    self.handle_ai_model_catalog_get()
                } else {
                    http_json(405, failure("仅支持 GET 请求", None))
                });
            }
            if rest == "model-catalog/settings" {
                return Some(if method == "PUT" {
                    self.handle_ai_model_catalog_settings_put(body)
                } else {
                    http_json(405, failure("仅支持 PUT 请求", None))
                });
            }
            if rest == "model-catalog/sync" {
                return Some(if method == "POST" {
                    match self.prepare_ai_model_catalog_sync(body, ctx) {
                        Ok(prepared) => self.execute_ai_model_catalog_sync(prepared, None),
                        Err(reject) => reject,
                    }
                } else {
                    http_json(405, failure("仅支持 POST 请求", None))
                });
            }
            if let Some(provider_id) = rest.strip_suffix("/models/refresh") {
                return Some(if method == "POST" {
                    match self.prepare_ai_provider_models_refresh(provider_id, body, ctx) {
                        Ok(prepared) => self.execute_ai_provider_models_refresh(prepared, None),
                        Err(reject) => reject,
                    }
                } else {
                    http_json(405, failure("仅支持 POST 请求", None))
                });
            }
            if let Some(provider_id) = rest.strip_suffix("/key/reveal") {
                return Some(if method == "POST" {
                    self.handle_ai_provider_key_reveal(provider_id)
                } else {
                    http_json(405, failure("仅支持 POST 请求", None))
                });
            }
            if let Some((provider_id, encoded_model_id)) = rest.split_once("/models/") {
                return Some(match method {
                    "PUT" => {
                        self.handle_ai_provider_model_upsert(provider_id, encoded_model_id, body)
                    }
                    "DELETE" => {
                        self.handle_ai_provider_model_delete(provider_id, encoded_model_id, body)
                    }
                    _ => http_json(405, failure("仅支持 PUT / DELETE 请求", None)),
                });
            }
            if !rest.contains('/') {
                return Some(match method {
                    "PUT" => self.handle_ai_providers_update(rest, body),
                    "DELETE" => self.handle_ai_providers_delete(rest, body),
                    _ => http_json(405, failure("仅支持 PUT / DELETE 请求", None)),
                });
            }
            return Some(http_json(404, failure("未找到供应商账本子路由", None)));
        }

        if let Some(slot_raw) = route.strip_prefix("/api/ai/slots/") {
            if let Some(denied) = self.require_ai_provider_desktop_only(ctx) {
                return Some(denied);
            }
            if let Some(slot) = slot_raw.strip_suffix("/test") {
                if slot.is_empty() || slot.contains('/') {
                    return Some(http_json(404, failure("未找到槽位测试路由", None)));
                }
                return Some(if method == "POST" {
                    match self.prepare_ai_slot_test(slot, body, ctx) {
                        Ok(prepared) => self.execute_ai_slot_test(prepared, None),
                        Err(reject) => reject,
                    }
                } else {
                    http_json(405, failure("仅支持 POST /api/ai/slots/{slot}/test", None))
                });
            }
            return Some(if method == "PUT" && !slot_raw.contains('/') {
                self.handle_ai_slot_put(slot_raw, body)
            } else {
                http_json(405, failure("仅支持 PUT /api/ai/slots/{slot}", None))
            });
        }

        None
    }

    /// CLI / 局域网最小非敏感就绪态摘要（绝不含地址、密钥或模型清单）。
    fn handle_ai_readiness(&self) -> Vec<u8> {
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(
                200,
                success(json!({
                    "initialized": false,
                    "lifecycle": "uninitialized",
                    "registry_revision": 0,
                    "slots": {}
                })),
            );
        };
        let db = match db_mutex.lock() {
            Ok(guard) => guard,
            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
        };
        match read_registry_snapshot(&db) {
            Ok(snap) => {
                let mut slots = BTreeMap::new();
                for kind in ALL_SLOT_KINDS {
                    let state = match snap.slots.get(kind.as_str()) {
                        Some(SlotBinding::Unbound {}) | None => "unbound",
                        Some(SlotBinding::RegistryRef { .. }) => {
                            match inspect_slot_binding(&db, kind) {
                                Ok(SlotBindingInspection::RegistryRef {
                                    enabled, valid, ..
                                }) => {
                                    if !enabled {
                                        "disabled"
                                    } else if !valid {
                                        "invalid"
                                    } else {
                                        "ready"
                                    }
                                }
                                _ => "invalid",
                            }
                        }
                    };
                    slots.insert(kind.as_str(), state);
                }
                let sync = self.voice_sync_snapshot();
                http_json(
                    200,
                    success(json!({
                        "initialized": snap.initialized,
                        "lifecycle": snap.lifecycle,
                        "registry_revision": snap.registry_revision,
                        "provider_count": snap.providers.len(),
                        "slots": slots,
                        "voice_sync": sync,
                    })),
                )
            }
            Err(ProviderRegistryError::CorruptedOrInconsistent(_)) => http_json(
                200,
                success(json!({
                    "initialized": true,
                    "lifecycle": RegistryLifecycleState::CorruptedOrInconsistent,
                    "registry_revision": 0,
                    "provider_count": 0,
                    "slots": {},
                })),
            ),
            Err(err) => registry_error_json(&err),
        }
    }

    /// 静态厂商 / 槽位 / 协议线型目录快照（零敏感字段、零网络、零数据库读写）。
    fn handle_ai_providers_catalog(&self) -> Vec<u8> {
        let snapshot = moss_ai_protocol::catalog::catalog_snapshot();
        match serde_json::to_value(snapshot) {
            Ok(val) => http_json(200, success(val)),
            Err(_) => http_json(500, failure("序列化厂商目录失败", None)),
        }
    }

    fn handle_ai_providers_get(&self) -> Vec<u8> {
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let snap_res = {
            let db = match db_mutex.lock() {
                Ok(guard) => guard,
                Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
            };
            read_registry_snapshot(&db)
        };
        match snap_res {
            Ok(snap) => {
                let mut val = serde_json::to_value(snap).unwrap_or_default();
                if let Some(obj) = val.as_object_mut() {
                    obj.insert(
                        "voice_sync".into(),
                        serde_json::to_value(self.voice_sync_snapshot()).unwrap_or_default(),
                    );
                }
                http_json(200, success(val))
            }
            Err(err) => registry_error_json(&err),
        }
    }

    fn handle_ai_providers_create(&self, body: &[u8]) -> Vec<u8> {
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let input: CreateProviderInput = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let created = {
            // 全仓统一三级锁序：① registry_write_lock -> ② runtime_db -> ③ settings_store
            let _reg_guard = match registry_write_lock().lock() {
                Ok(g) => g,
                Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
            };
            // 保存前复核动态自环端口，拒绝指向 MOSS 自身端口
            let forbid_ports = self.self_forbid_loopback_ports();
            if let Err(err) =
                verify_draft_outbound_url(input.protocol, &input.base_url, &forbid_ports)
            {
                return registry_error_json(&err);
            }
            let db = match db_mutex.lock() {
                Ok(guard) => guard,
                Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
            };
            create_provider(&db, input, now_ms())
        };
        match created {
            Ok(res) => {
                let voice_sync = self.notify_registry_changed(res.registry_revision);
                let mut val = serde_json::to_value(res).unwrap_or_default();
                if let Some(obj) = val.as_object_mut() {
                    obj.insert(
                        "voice_sync".into(),
                        serde_json::to_value(voice_sync).unwrap_or_default(),
                    );
                }
                http_json(200, success(val))
            }
            Err(err) => registry_error_json(&err),
        }
    }

    /// 全仓唯一返回密钥明文的出口：只读、不写日志；桌面来源校验在路由入口，`http_json` 统一带 `no-store`。
    fn handle_ai_provider_key_reveal(&self, provider_id: &str) -> Vec<u8> {
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let revealed = match db_mutex.lock() {
            Ok(db) => reveal_provider_api_key(&db, provider_id),
            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
        };
        match revealed {
            Ok(api_key) => http_json(200, success(json!({"api_key": api_key}))),
            Err(err) => registry_error_json(&err),
        }
    }

    fn handle_ai_providers_update(&self, provider_id: &str, body: &[u8]) -> Vec<u8> {
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let parsed: PutProviderBody = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let forbid_ports = self.self_forbid_loopback_ports();
        if let Err(err) =
            verify_draft_outbound_url(parsed.protocol, &parsed.base_url, &forbid_ports)
        {
            return registry_error_json(&err);
        }
        let updated = {
            let _reg_guard = match registry_write_lock().lock() {
                Ok(g) => g,
                Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
            };
            let db = match db_mutex.lock() {
                Ok(guard) => guard,
                Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
            };
            let input = UpdateProviderInput {
                name: parsed.name,
                protocol: parsed.protocol,
                vendor_id: parsed.vendor_id,
                region_id: parsed.region_id,
                gateway_preset: parsed.gateway_preset,
                enabled: parsed.enabled,
                base_url: parsed.base_url,
                key_requirement: parsed.key_requirement,
                key_action: parsed.key_action,
                expected_registry_revision: parsed.expected_registry_revision,
            };
            update_provider(&db, provider_id, input, now_ms())
        };
        match updated {
            Ok(res) => {
                let voice_sync = self.notify_registry_changed(res.registry_revision);
                let mut val = serde_json::to_value(res).unwrap_or_default();
                if let Some(obj) = val.as_object_mut() {
                    obj.insert(
                        "voice_sync".into(),
                        serde_json::to_value(voice_sync).unwrap_or_default(),
                    );
                }
                http_json(200, success(val))
            }
            Err(err) => registry_error_json(&err),
        }
    }

    fn handle_ai_providers_delete(&self, provider_id: &str, body: &[u8]) -> Vec<u8> {
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let parsed: DeleteProviderBody = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let deleted = {
            let _reg_guard = match registry_write_lock().lock() {
                Ok(g) => g,
                Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
            };
            let db = match db_mutex.lock() {
                Ok(guard) => guard,
                Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
            };
            delete_provider(
                &db,
                provider_id,
                parsed.unbind_in_use,
                parsed.expected_registry_revision,
                now_ms(),
            )
        };
        match deleted {
            Ok(res) => {
                let voice_sync = self.notify_registry_changed(res.registry_revision);
                let mut val = serde_json::to_value(res).unwrap_or_default();
                if let Some(obj) = val.as_object_mut() {
                    obj.insert(
                        "voice_sync".into(),
                        serde_json::to_value(voice_sync).unwrap_or_default(),
                    );
                }
                http_json(200, success(val))
            }
            Err(err) => registry_error_json(&err),
        }
    }

    fn handle_ai_slot_put(&self, slot_raw: &str, body: &[u8]) -> Vec<u8> {
        let Some(slot_kind) = parse_slot_kind(slot_raw) else {
            return http_json(400, failure(format!("未知用途槽位：{slot_raw}"), None));
        };
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let parsed: SetSlotBody = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let saved = {
            let _reg_guard = match registry_write_lock().lock() {
                Ok(g) => g,
                Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
            };
            let db = match db_mutex.lock() {
                Ok(guard) => guard,
                Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
            };
            set_slot_binding(
                &db,
                slot_kind,
                parsed.binding,
                parsed.expected_registry_revision,
                now_ms(),
            )
        };
        match saved {
            Ok(res) => {
                let voice_sync = self.notify_registry_changed(res.registry_revision);
                let mut val = serde_json::to_value(res).unwrap_or_default();
                if let Some(obj) = val.as_object_mut() {
                    obj.insert(
                        "voice_sync".into(),
                        serde_json::to_value(voice_sync).unwrap_or_default(),
                    );
                }
                http_json(200, success(val))
            }
            Err(err) => registry_error_json(&err),
        }
    }

    fn handle_ai_provider_model_upsert(
        &self,
        provider_id: &str,
        encoded_model_id: &str,
        body: &[u8],
    ) -> Vec<u8> {
        let model_id = match percent_decode_segment(encoded_model_id) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let input: UpsertProviderModelInput = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let _reg_guard = match registry_write_lock().lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
        };
        let db = match db_mutex.lock() {
            Ok(guard) => guard,
            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
        };
        match upsert_provider_model(&db, provider_id, &model_id, input, now_ms()) {
            Ok(res) => http_json(200, success(serde_json::to_value(res).unwrap_or_default())),
            Err(err) => registry_error_json(&err),
        }
    }

    fn handle_ai_provider_model_delete(
        &self,
        provider_id: &str,
        encoded_model_id: &str,
        body: &[u8],
    ) -> Vec<u8> {
        let model_id = match percent_decode_segment(encoded_model_id) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let parsed: DeleteProviderBody = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let _reg_guard = match registry_write_lock().lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
        };
        let db = match db_mutex.lock() {
            Ok(guard) => guard,
            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
        };
        match delete_provider_model(
            &db,
            provider_id,
            &model_id,
            parsed.expected_registry_revision,
            now_ms(),
        ) {
            Ok(res) => http_json(200, success(serde_json::to_value(res).unwrap_or_default())),
            Err(err) => registry_error_json(&err),
        }
    }

    /// 测连前置鉴权、字段校验与非阻塞慢探测许可抢占（`provider_admin_probe = 2`，满额立即 429）。
    pub(crate) fn prepare_ai_providers_test(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Result<PreparedAiProvidersTest, Vec<u8>> {
        if let Some(denied) = self.require_ai_provider_desktop_only(ctx) {
            return Err(denied);
        }
        let obj = parse_json_object(body, MAX_PROVIDER_BODY_BYTES)
            .map_err(|err| http_json(400, failure(err, None)))?;
        let req: ProviderTestRequest = serde_json::from_value(Value::Object(obj))
            .map_err(|err| http_json(400, failure(format!("请求字段不合法：{err}"), None)))?;
        let Some(permit) = self.ai_probe_permits.try_acquire() else {
            return Err(http_json(
                429,
                failure(
                    "当前已有过多测试连接或模型刷新在进行，请稍后再试",
                    Some(json!({"error_code": "ai_probe_busy"})),
                ),
            ));
        };
        Ok(PreparedAiProvidersTest { req, permit })
    }

    /// 测连执行体（已归还 HTTP `ConnPermit`，支持客户端 TCP 断连 / 停机在 ≤ 200ms 内中断异步 I/O）。
    pub(crate) fn execute_ai_providers_test(
        &self,
        prepared: PreparedAiProvidersTest,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Vec<u8> {
        let rt = match self.ai_runtime() {
            Ok(rt) => rt,
            Err(msg) => return http_json(500, failure(msg, None)),
        };
        let PreparedAiProvidersTest { req, permit } = prepared;
        let forbid_ports = self.self_forbid_loopback_ports();
        let started = Instant::now();
        let shutdown = std::sync::Arc::clone(&self.shutdown_requested);
        let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        #[cfg(test)]
        let transport_override = self.jev_endpoint_override.clone();
        #[cfg(not(test))]
        let transport_override: Option<String> = None;

        let result: Result<Vec<u8>, Vec<u8>> = rt.block_on(async move {
            let _permit = permit;
            let (deadline, timeout_secs);
            let (protocol, effective_url, client, auth_scheme, api_key) =
                match (req.provider_id, req.draft) {
                    (Some(pid), None) => {
                        let Some(db_mutex) = self.runtime_db.as_ref() else {
                            return Err(http_json(503, failure("运行时数据库未启用", None)));
                        };
                        // 先持短锁读取目标 URL 并做预检，随即释放锁再做限时异步 DNS 解析与固定客户端（I7）
                        let (url, protocol) = {
                            let db = db_mutex
                                .lock()
                                .map_err(|_| http_json(500, failure("运行时数据库锁失败", None)))?;
                            let record = match read_provider_record(&db, &pid) {
                                Ok(Some(r)) => r,
                                Ok(None) => {
                                    return Err(registry_error_json(
                                        &ProviderRegistryError::ProviderNotFound(pid),
                                    ));
                                }
                                Err(err) => return Err(registry_error_json(&err)),
                            };
                            let url = match provider_test_endpoint(
                                record.protocol,
                                record.gateway_preset,
                                &record.base_url,
                            ) {
                                Ok(url) => url,
                                Err(err) => {
                                    // 仍先核验账本完整性与绑定范围，确保 A01/A03 篡改或损坏优先 fail-closed（0 次发网）
                                    if let Err(registry_err) = verify_provider_outbound_target(
                                        &db,
                                        &pid,
                                        &record.base_url,
                                        &forbid_ports,
                                        true,
                                    ) {
                                        return Err(registry_error_json(&registry_err));
                                    }
                                    return Err(provider_test_reject(err));
                                }
                            };
                            if let Err(err) = verify_provider_outbound_target(
                                &db,
                                &pid,
                                &url,
                                &forbid_ports,
                                true,
                            ) {
                                return Err(registry_error_json(&err));
                            }
                            (url, record.protocol)
                        };
                        (deadline, timeout_secs) = provider_probe_budget(protocol, started);
                        let send_url = probe_transport_url(&url, transport_override.as_deref());
                        let client = crate::draw_ai_cloud::async_upstream::run_cancellable(
                            cancel_rx.clone(),
                            disconnect_rx.clone(),
                            std::sync::Arc::clone(&shutdown),
                            crate::draw_ai_cloud::async_upstream::build_async_pinned_client(
                                &send_url,
                                deadline,
                                timeout_secs,
                                true,
                            ),
                        )
                        .await
                        .map_err(|err| {
                            http_json(
                                err.code.http_status(),
                                failure(
                                    err.message,
                                    Some(json!({"error_code": err.code.as_str()})),
                                ),
                            )
                        })?;
                        // 紧邻实际发送前再次核验启用态、密钥代次与实时自环端口（锁外发网）
                        let live_ports = self.self_forbid_loopback_ports();
                        let target = {
                            let db = db_mutex
                                .lock()
                                .map_err(|_| http_json(500, failure("运行时数据库锁失败", None)))?;
                            verify_provider_outbound_target(&db, &pid, &url, &live_ports, true)
                                .map_err(|err| registry_error_json(&err))?
                        };
                        (
                            target.protocol,
                            send_url,
                            client,
                            target.auth_header_scheme,
                            target.api_key().map(str::to_owned),
                        )
                    }
                    (None, Some(draft)) => {
                        // I6：草稿测连同样受全局账本损坏门禁保护，账本异常时立即阻断（0 次外发请求）
                        if let Some(db_mutex) = self.runtime_db.as_ref() {
                            let db = db_mutex
                                .lock()
                                .map_err(|_| http_json(500, failure("运行时数据库锁失败", None)))?;
                            if let Err(err) = evaluate_registry_lifecycle(&db) {
                                return Err(registry_error_json(&err));
                            }
                        }
                        (deadline, timeout_secs) = provider_probe_budget(draft.protocol, started);
                        let url = match provider_test_endpoint(
                            draft.protocol,
                            draft.gateway_preset,
                            &draft.base_url,
                        ) {
                            Ok(url) => url,
                            Err(err) => return Err(provider_test_reject(err)),
                        };
                        if draft.key_requirement == KeyRequirement::Optional
                            && !draft.protocol.allows_optional_key()
                        {
                            return Err(http_json(400, failure("当前协议不支持免密测试", None)));
                        }
                        if let Err(err) =
                            verify_draft_outbound_url(draft.protocol, &url, &forbid_ports)
                        {
                            return Err(registry_error_json(&err));
                        }
                        let cleaned_key = draft
                            .api_key
                            .as_deref()
                            .map(str::trim)
                            .filter(|k| !k.is_empty())
                            .map(str::to_owned);
                        if draft.key_requirement == KeyRequirement::Required
                            && cleaned_key.is_none()
                        {
                            return Err(http_json(
                                400,
                                failure("请先填写 API Key 再测试连接", None),
                            ));
                        }
                        let send_url = probe_transport_url(&url, transport_override.as_deref());
                        let client = crate::draw_ai_cloud::async_upstream::run_cancellable(
                            cancel_rx.clone(),
                            disconnect_rx.clone(),
                            std::sync::Arc::clone(&shutdown),
                            crate::draw_ai_cloud::async_upstream::build_async_pinned_client(
                                &send_url,
                                deadline,
                                timeout_secs,
                                true,
                            ),
                        )
                        .await
                        .map_err(|err| {
                            http_json(
                                err.code.http_status(),
                                failure(
                                    err.message,
                                    Some(json!({"error_code": err.code.as_str()})),
                                ),
                            )
                        })?;
                        // 紧邻实际发送前再核验实时自环端口与账本状态
                        let live_ports = self.self_forbid_loopback_ports();
                        if let Err(err) =
                            verify_draft_outbound_url(draft.protocol, &url, &live_ports)
                        {
                            return Err(registry_error_json(&err));
                        }
                        if let Some(db_mutex) = self.runtime_db.as_ref() {
                            let db = db_mutex
                                .lock()
                                .map_err(|_| http_json(500, failure("运行时数据库锁失败", None)))?;
                            if let Err(err) = evaluate_registry_lifecycle(&db) {
                                return Err(registry_error_json(&err));
                            }
                        }
                        (
                            draft.protocol,
                            send_url,
                            client,
                            draft.protocol.auth_header_scheme(),
                            cleaned_key,
                        )
                    }
                    _ => {
                        return Err(http_json(
                            400,
                            failure("请仅提供 provider_id 或 draft 其中一项", None),
                        ));
                    }
                };

            let probe_res = crate::draw_ai_cloud::async_upstream::run_cancellable(
                cancel_rx,
                disconnect_rx,
                shutdown,
                async move {
                    let res = match protocol {
                        ProviderProtocolFamily::DoubaoWs
                        | ProviderProtocolFamily::EdgeTts
                        | ProviderProtocolFamily::GptSovits
                        | ProviderProtocolFamily::Deepgram
                        | ProviderProtocolFamily::FishAudio
                        | ProviderProtocolFamily::ElevenLabs
                        | ProviderProtocolFamily::AssemblyAi => {
                            Err((None, "当前协议不支持通用 HTTP 测试连接".to_owned()))
                        }
                        ProviderProtocolFamily::OpenRouter
                        | ProviderProtocolFamily::TypeSafe
                        | ProviderProtocolFamily::OpenAiCompat
                        | ProviderProtocolFamily::DashScope
                        | ProviderProtocolFamily::GeminiNative
                        | ProviderProtocolFamily::LocalGateway => {
                            crate::draw_ai_cloud::async_upstream::async_probe_get_with_client(
                                &client,
                                &effective_url,
                                auth_scheme,
                                api_key.as_deref(),
                                deadline,
                                timeout_secs,
                                MAX_REFRESH_RESPONSE_BYTES,
                            )
                            .await
                        }
                    };
                    match res {
                        Ok((status_code, _)) => Ok(AccountProbe::Passed { status_code }),
                        Err((Some(404), _)) => Ok(AccountProbe::NoModelList),
                        Err((_, detail)) => Err(laser_contracts::draw_ai::DrawAiError::new(
                            laser_contracts::draw_ai::DrawAiErrorCode::DrawAiUpstreamFailed,
                            detail,
                        )),
                    }
                },
            )
            .await;

            match probe_res {
                Ok(AccountProbe::Passed { status_code }) => Ok(http_json(
                    200,
                    success(json!({
                        "ok": true,
                        "mode": "account_only",
                        "protocol": protocol.as_str(),
                        "http_status": status_code,
                        "elapsed_ms": started.elapsed().as_millis() as u64,
                        "message": "账号检查通过，未测试具体模型",
                    })),
                )),
                Ok(AccountProbe::NoModelList) => Ok(http_json(
                    502,
                    failure(
                        "这家不提供模型列表，请到具体功能里测试模型",
                        Some(json!({"error_code": "provider_test_failed", "http_status": 404})),
                    ),
                )),
                Err(err)
                    if err.code == laser_contracts::draw_ai::DrawAiErrorCode::DrawAiCancelled =>
                {
                    Ok(http_json(
                        409,
                        failure(
                            "测试连接已取消",
                            Some(json!({"error_code": "draw_ai_cancelled"})),
                        ),
                    ))
                }
                Err(err) => Ok(http_json(
                    502,
                    failure(
                        format!("测试连接失败：{}", err.message),
                        Some(json!({"error_code": "provider_test_failed"})),
                    ),
                )),
            }
        });
        match result {
            Ok(resp) | Err(resp) => resp,
        }
    }

    /// 槽位测模型前置校验。未挂载语音测试模块时，语音 4 槽在抢许可前返回，避免占满 2 路名额。
    pub(crate) fn prepare_ai_slot_test(
        &self,
        slot_raw: &str,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Result<PreparedSlotTest, Vec<u8>> {
        if let Some(denied) = self.require_ai_provider_desktop_only(ctx) {
            return Err(denied);
        }
        let Some(slot) = parse_slot_kind(slot_raw) else {
            return Err(http_json(
                400,
                failure("未知槽位", Some(json!({"error_code": "invalid_input"}))),
            ));
        };
        let obj = parse_json_object(body, MAX_PROVIDER_BODY_BYTES)
            .map_err(|err| http_json(400, failure(err, None)))?;
        let req: SlotTestRequest = serde_json::from_value(Value::Object(obj))
            .map_err(|err| http_json(400, failure(format!("请求字段不合法：{err}"), None)))?;
        if req.for_edit && slot != ModelSlotKind::DrawImage {
            return Err(http_json(
                400,
                failure(
                    "只有生图槽位可以指定改图测试",
                    Some(json!({"error_code": "invalid_input"})),
                ),
            ));
        }
        if req.extras.as_ref().is_some_and(|v| !v.is_object()) {
            return Err(http_json(
                400,
                failure(
                    "extras 必须是对象",
                    Some(json!({"error_code": "invalid_input"})),
                ),
            ));
        }
        let provider_id = req.provider_id.trim().to_owned();
        let model_id = req.model_id.trim().to_owned();
        if provider_id.is_empty() || model_id.is_empty() {
            return Err(http_json(
                400,
                failure(
                    "请填写供应商和要测试的模型",
                    Some(json!({"error_code": "invalid_input"})),
                ),
            ));
        }
        // 准入、套餐密钥与出站地址在抢许可前核完。这一步不发网。
        let loaded = self.load_slot_probe_target(
            &provider_id,
            slot,
            &model_id,
            req.for_edit,
            req.expected_registry_revision,
        )?;
        let extras = if is_voice_model_slot(slot) {
            let extras = parse_voice_probe_extras(slot, loaded.protocol, &model_id, req.extras)?;
            if !self.voice_probe_runner_mounted() {
                return Err(voice_probe_unavailable());
            }
            extras
        } else {
            SlotExtras::default()
        };
        let Some(permit) = self.ai_probe_permits.try_acquire() else {
            return Err(http_json(
                429,
                failure(
                    "当前已有过多测试连接或模型刷新在进行，请稍后再试",
                    Some(json!({"error_code": "ai_probe_busy"})),
                ),
            ));
        };
        Ok(PreparedSlotTest {
            expected_registry_revision: req.expected_registry_revision,
            slot,
            provider_id,
            model_id,
            for_edit: req.for_edit,
            extras,
            permit,
        })
    }

    /// 槽位测模型。只测请求里的主模型，不改绑定，不走备用模型。
    pub(crate) fn execute_ai_slot_test(
        &self,
        prepared: PreparedSlotTest,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Vec<u8> {
        let PreparedSlotTest {
            expected_registry_revision,
            slot,
            provider_id,
            model_id,
            for_edit,
            extras,
            permit,
        } = prepared;
        let rt = match self.ai_runtime() {
            Ok(rt) => rt,
            Err(msg) => return http_json(500, failure(msg, None)),
        };
        let started = Instant::now();
        let shutdown = std::sync::Arc::clone(&self.shutdown_requested);
        let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        #[cfg(test)]
        let transport_override = self.jev_endpoint_override.clone();
        #[cfg(not(test))]
        let transport_override: Option<String> = None;
        #[cfg(test)]
        let poll_override = self.draw_ai_poll_interval_override_ms;

        let result: Result<Vec<u8>, Vec<u8>> = rt.block_on(async move {
            let _permit = permit;
            let loaded = match self.load_slot_probe_target(
                &provider_id,
                slot,
                &model_id,
                for_edit,
                expected_registry_revision,
            ) {
                Ok(loaded) => loaded,
                Err(reject) => return Err(reject),
            };
            let budget = slot_probe_budget(slot, loaded.protocol);
            let timeout_secs = budget.as_secs();
            let deadline = started + budget;
            let probe = self
                .run_slot_probe(
                    slot,
                    &provider_id,
                    &model_id,
                    loaded,
                    extras,
                    SlotProbeCtx {
                        deadline,
                        timeout_secs,
                        transport_override,
                        cancel_rx,
                        disconnect_rx,
                        shutdown,
                        #[cfg(test)]
                        poll_override,
                    },
                )
                .await;
            let elapsed_ms = started.elapsed().as_millis() as u64;
            match probe {
                Ok(hit) => Ok(render_slot_probe(
                    slot,
                    &provider_id,
                    &model_id,
                    hit,
                    elapsed_ms,
                )),
                Err(SlotProbeFailure::Http(body)) => Err(body),
                Err(SlotProbeFailure::Probe(err))
                    if err.code == laser_contracts::draw_ai::DrawAiErrorCode::DrawAiCancelled =>
                {
                    Ok(http_json(
                        409,
                        failure(
                            "模型测试已取消",
                            Some(json!({"error_code": "draw_ai_cancelled"})),
                        ),
                    ))
                }
                Err(SlotProbeFailure::Probe(err)) => Ok(slot_test_failed(err.message)),
                Err(SlotProbeFailure::Upstream {
                    http_status,
                    message,
                    ..
                }) => Ok(slot_test_failed_with_status(message, http_status)),
            }
        });
        match result {
            Ok(resp) | Err(resp) => resp,
        }
    }

    /// 供同进程受信宿主（`moss-voice-host`）使用的窄槽位实测入口：
    /// 只接收 `slot`、`provider_id`、`model_id` 与取消信号，不接受 `CallerContext` 或任意路由；
    /// `/api/ai/providers*` 与 `/api/ai/slots*` HTTP 路由仍严格限定 `CallerContext::Desktop`。
    pub fn run_trusted_ai_slot_test(
        &self,
        slot: ModelSlotKind,
        provider_id: &str,
        model_id: &str,
        expected_registry_revision: Option<u64>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) -> Result<TrustedSlotTestReport, TrustedSlotTestReject> {
        let provider_id = provider_id.trim();
        let model_id = model_id.trim();
        if provider_id.is_empty() || model_id.is_empty() {
            return Err(TrustedSlotTestReject {
                http_status: 400,
                code: "invalid_request".into(),
                message: "供应商与模型不能为空".into(),
                retryable: false,
            });
        }
        let loaded = self
            .load_slot_probe_target(
                provider_id,
                slot,
                model_id,
                false,
                expected_registry_revision,
            )
            .map_err(http_bytes_to_trusted_reject)?;
        let extras = if is_voice_model_slot(slot) {
            if !self.voice_probe_runner_mounted() {
                return Err(TrustedSlotTestReject {
                    http_status: 503,
                    code: "voice_probe_unavailable".into(),
                    message: "当前运行模式未挂载语音测试模块".into(),
                    retryable: false,
                });
            }
            self.load_bound_slot_extras_if_matching(slot, &loaded.provider_id, model_id)
        } else {
            SlotExtras::default()
        };
        let Some(permit) = self.ai_probe_permits.try_acquire() else {
            return Err(TrustedSlotTestReject {
                http_status: 409,
                code: "test_busy".into(),
                message: "当前已有其他模型测试或刷新正在进行，请稍后重试".into(),
                retryable: true,
            });
        };
        let rt = self.ai_runtime().map_err(|msg| TrustedSlotTestReject {
            http_status: 500,
            code: "ai_runtime_unavailable".into(),
            message: msg,
            retryable: false,
        })?;
        let started = Instant::now();
        let shutdown = std::sync::Arc::clone(&self.shutdown_requested);
        #[cfg(test)]
        let transport_override = self.jev_endpoint_override.clone();
        #[cfg(not(test))]
        let transport_override: Option<String> = None;
        #[cfg(test)]
        let poll_override = self.draw_ai_poll_interval_override_ms;

        let resolved_provider_id = loaded.provider_id.clone();
        let resolved_provider_name = loaded.provider_name.clone();
        let resolved_protocol = loaded.protocol;
        let model_owned = model_id.to_owned();

        rt.block_on(async move {
            let _permit = permit;
            let budget = slot_probe_budget(slot, resolved_protocol);
            let timeout_secs = budget.as_secs();
            let deadline = started + budget;
            let probe = self
                .run_slot_probe(
                    slot,
                    &resolved_provider_id,
                    &model_owned,
                    loaded,
                    extras,
                    SlotProbeCtx {
                        deadline,
                        timeout_secs,
                        transport_override,
                        cancel_rx,
                        disconnect_rx: None,
                        shutdown,
                        #[cfg(test)]
                        poll_override,
                    },
                )
                .await;
            let elapsed_ms = started.elapsed().as_millis() as u64;
            match probe {
                Ok(hit) => Ok(build_trusted_slot_test_ok(
                    slot,
                    resolved_provider_id,
                    resolved_provider_name,
                    model_owned,
                    hit,
                    elapsed_ms,
                )),
                Err(SlotProbeFailure::Probe(err))
                    if err.code == laser_contracts::draw_ai::DrawAiErrorCode::DrawAiCancelled =>
                {
                    Err(TrustedSlotTestReject {
                        http_status: 409,
                        code: "test_cancelled".into(),
                        message: "模型测试已取消".into(),
                        retryable: false,
                    })
                }
                Err(SlotProbeFailure::Probe(err)) => {
                    let category = draw_ai_error_to_category(err.code);
                    Ok(TrustedSlotTestReport {
                        ok: false,
                        slot,
                        provider_id: resolved_provider_id,
                        provider_name: resolved_provider_name,
                        model_id: model_owned,
                        protocol: resolved_protocol,
                        elapsed_ms,
                        stages: None,
                        http_status: None,
                        warning: None,
                        error: Some(TrustedSlotTestError {
                            code: err.code.as_str().to_owned(),
                            category,
                            message: err.message,
                        }),
                    })
                }
                Err(SlotProbeFailure::Upstream {
                    http_status,
                    category,
                    message,
                }) => Ok(TrustedSlotTestReport {
                    ok: false,
                    slot,
                    provider_id: resolved_provider_id,
                    provider_name: resolved_provider_name,
                    model_id: model_owned,
                    protocol: resolved_protocol,
                    elapsed_ms,
                    stages: None,
                    http_status,
                    warning: None,
                    error: Some(TrustedSlotTestError {
                        code: "slot_test_failed".into(),
                        category,
                        message,
                    }),
                }),
                Err(SlotProbeFailure::Http(body)) => {
                    let reject = http_bytes_to_trusted_reject(body);
                    // 502 表示已尝试出站后上游失败；其余（4xx/503）属于执行前门禁拒绝。
                    if reject.http_status == 502 {
                        Ok(TrustedSlotTestReport {
                            ok: false,
                            slot,
                            provider_id: resolved_provider_id,
                            provider_name: resolved_provider_name,
                            model_id: model_owned,
                            protocol: resolved_protocol,
                            elapsed_ms,
                            stages: None,
                            http_status: None,
                            warning: None,
                            error: Some(TrustedSlotTestError {
                                code: reject.code,
                                category: SlotProbeErrorCategory::Unknown,
                                message: reject.message,
                            }),
                        })
                    } else {
                        Err(reject)
                    }
                }
            }
        })
    }

    fn load_bound_slot_extras_if_matching(
        &self,
        slot: ModelSlotKind,
        provider_id: &str,
        model_id: &str,
    ) -> SlotExtras {
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return SlotExtras::default();
        };
        let Ok(db) = db_mutex.lock() else {
            return SlotExtras::default();
        };
        match inspect_slot_binding(&db, slot) {
            Ok(SlotBindingInspection::RegistryRef {
                provider_id: bound_pid,
                model_id: bound_mid,
                extras,
                ..
            }) if bound_pid == provider_id && bound_mid == model_id => extras,
            _ => SlotExtras::default(),
        }
    }

    fn load_slot_probe_target(
        &self,
        provider_id: &str,
        slot: ModelSlotKind,
        model_id: &str,
        for_edit: bool,
        expected_registry_revision: Option<u64>,
    ) -> Result<LoadedSlotProbe, Vec<u8>> {
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return Err(http_json(503, failure("运行时数据库未启用", None)));
        };
        let db = db_mutex
            .lock()
            .map_err(|_| http_json(500, failure("运行时数据库锁失败", None)))?;
        if let Err(err) = evaluate_registry_lifecycle(&db) {
            return Err(registry_error_json(&err));
        }
        check_probe_revision(&db, expected_registry_revision)?;
        let record = match read_provider_record(&db, provider_id) {
            Ok(Some(record)) => record,
            Ok(None) => {
                return Err(registry_error_json(
                    &ProviderRegistryError::ProviderNotFound(provider_id.to_owned()),
                ));
            }
            Err(err) => return Err(registry_error_json(&err)),
        };
        if !record.enabled {
            return Err(registry_error_json(
                &ProviderRegistryError::ProviderDisabled(record.name),
            ));
        }
        if let Err(msg) = moss_ai_protocol::catalog::validate_slot_admission(
            slot,
            record.protocol,
            &record.base_url,
            model_id,
        ) {
            return Err(http_json(
                400,
                failure(msg, Some(json!({"error_code": "invalid_input"}))),
            ));
        }
        if slot == ModelSlotKind::DrawImage
            && record.protocol == ProviderProtocolFamily::DashScope
            && let Err(msg) = moss_ai_protocol::image_async_task::resolve_dashscope_image_route(
                model_id, for_edit,
            )
        {
            return Err(http_json(
                400,
                failure(msg, Some(json!({"error_code": "invalid_input"}))),
            ));
        }
        // 与保存绑定时 `requires_no_token_plan_for` 同一判断：套餐密钥在发网前直接拒绝。
        if moss_ai_protocol::catalog::requires_no_token_plan_for(slot, record.protocol) {
            let secret_name = provider_api_key_secret_name(provider_id);
            match db.get_secret(&secret_name) {
                Ok(Some(stored)) if stored.trim().starts_with("sk-sp-") => {
                    return Err(http_json(
                        400,
                        failure(
                            format!(
                                "槽位 {} 不支持 sk-sp- 套餐密钥（仅大模型对话可用），请换用按量付费 sk- 密钥",
                                slot.as_str()
                            ),
                            Some(json!({"error_code": "invalid_input"})),
                        ),
                    ));
                }
                Ok(_) => {}
                Err(_) => return Err(http_json(500, failure("读取供应商密钥失败", None))),
            }
        }
        let official_url = match slot_outbound_url(
            slot,
            record.protocol,
            record.gateway_preset,
            &record.base_url,
            model_id,
        ) {
            Ok(url) => url,
            Err(msg) => {
                return Err(http_json(
                    400,
                    failure(msg, Some(json!({"error_code": "invalid_input"}))),
                ));
            }
        };
        let strict_local_gateway = record.protocol == ProviderProtocolFamily::LocalGateway
            || loopback_base(&record.base_url);
        let forbid_ports = self.self_forbid_loopback_ports();
        verify_provider_outbound_target(&db, provider_id, &official_url, &forbid_ports, true)
            .map_err(|err| registry_error_json(&err))?;
        Ok(LoadedSlotProbe {
            expected_registry_revision,
            provider_id: record.id,
            provider_name: record.name,
            protocol: record.protocol,
            gateway_preset: record.gateway_preset,
            base_url: record.base_url,
            official_url,
            vendor_id: record.vendor_id,
            strict_local_gateway,
        })
    }

    fn refresh_slot_probe_secret(
        &self,
        provider_id: &str,
        official_url: &str,
        expected_registry_revision: Option<u64>,
    ) -> Result<RefreshedSlotSecret, Vec<u8>> {
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return Err(http_json(503, failure("运行时数据库未启用", None)));
        };
        let db = db_mutex
            .lock()
            .map_err(|_| http_json(500, failure("运行时数据库锁失败", None)))?;
        check_probe_revision(&db, expected_registry_revision)?;
        let live_ports = self.self_forbid_loopback_ports();
        let target =
            verify_provider_outbound_target(&db, provider_id, official_url, &live_ports, true)
                .map_err(|err| registry_error_json(&err))?;
        Ok(RefreshedSlotSecret {
            auth_scheme: target.auth_header_scheme,
            api_key: target.api_key().map(str::to_owned),
            binding_scope: target.binding_scope,
            forbid_ports: live_ports,
        })
    }

    async fn run_slot_probe(
        &self,
        slot: ModelSlotKind,
        provider_id: &str,
        model_id: &str,
        loaded: LoadedSlotProbe,
        extras: SlotExtras,
        ctx: SlotProbeCtx,
    ) -> Result<SlotProbeHit, SlotProbeFailure> {
        let SlotProbeCtx {
            deadline,
            timeout_secs,
            transport_override,
            cancel_rx,
            disconnect_rx,
            shutdown,
            #[cfg(test)]
            poll_override,
        } = ctx;
        match slot {
            ModelSlotKind::DrawText => {
                let fresh = self
                    .refresh_slot_probe_secret(
                        provider_id,
                        &loaded.official_url,
                        loaded.expected_registry_revision,
                    )
                    .map_err(SlotProbeFailure::Http)?;
                let target = draw_text_probe_target(
                    &loaded,
                    model_id,
                    fresh,
                    timeout_secs,
                    #[cfg(test)]
                    poll_override,
                );
                let (http_status, class) = crate::draw_ai_cloud::async_upstream::run_cancellable(
                    cancel_rx,
                    disconnect_rx,
                    shutdown,
                    crate::draw_ai_cloud::text::probe_draw_text_model(&target, deadline),
                )
                .await?;
                Ok(SlotProbeHit::Text {
                    protocol: loaded.protocol,
                    http_status,
                    class,
                })
            }
            ModelSlotKind::VoiceJev | ModelSlotKind::LaserFeedback => {
                let payload = if slot == ModelSlotKind::VoiceJev {
                    voice_jev_probe_payload(model_id)
                } else {
                    crate::feedback::jev_test_probe_payload(model_id)
                };
                let (status, value) = self
                    .post_slot_probe_json(
                        provider_id,
                        &loaded,
                        &payload,
                        deadline,
                        timeout_secs,
                        transport_override.as_deref(),
                        cancel_rx,
                        disconnect_rx,
                        shutdown,
                    )
                    .await?;
                if slot == ModelSlotKind::VoiceJev {
                    validate_voice_jev_probe(&value).map_err(|msg| {
                        laser_contracts::draw_ai::DrawAiError::new(
                            laser_contracts::draw_ai::DrawAiErrorCode::DrawAiInvalidOutput,
                            msg,
                        )
                    })?;
                } else {
                    crate::feedback::validate_jev_test_probe_response(&value).map_err(|msg| {
                        laser_contracts::draw_ai::DrawAiError::new(
                            laser_contracts::draw_ai::DrawAiErrorCode::DrawAiInvalidOutput,
                            msg,
                        )
                    })?;
                }
                Ok(SlotProbeHit::Decision {
                    protocol: loaded.protocol,
                    http_status: status,
                    voice: slot == ModelSlotKind::VoiceJev,
                })
            }
            ModelSlotKind::DrawImage => {
                let catalog = self
                    .get_image_catalog(
                        provider_id,
                        &loaded,
                        model_id,
                        deadline,
                        timeout_secs,
                        transport_override.as_deref(),
                        cancel_rx,
                        disconnect_rx,
                        shutdown,
                    )
                    .await?;
                Ok(SlotProbeHit::Image {
                    protocol: loaded.protocol,
                    http_status: catalog.status,
                    in_catalog: catalog.in_catalog,
                    in_builtin_preset: catalog.in_builtin_preset,
                    list_incomplete: catalog.list_incomplete,
                })
            }
            ModelSlotKind::VoiceLlm
            | ModelSlotKind::VoiceVision
            | ModelSlotKind::VoiceAsr
            | ModelSlotKind::VoiceTts => {
                self.run_voice_slot_probe(
                    slot,
                    provider_id,
                    model_id,
                    &loaded,
                    extras,
                    timeout_secs,
                    &cancel_rx,
                    &disconnect_rx,
                    &shutdown,
                )
                .await
            }
        }
    }

    fn voice_probe_runner_mounted(&self) -> bool {
        self.voice_slot_probe_runner
            .read()
            .ok()
            .and_then(|guard| guard.as_ref().map(|_| ()))
            .is_some()
    }

    async fn run_voice_slot_probe(
        &self,
        slot: ModelSlotKind,
        provider_id: &str,
        model_id: &str,
        loaded: &LoadedSlotProbe,
        extras: SlotExtras,
        timeout_secs: u64,
        cancel_rx: &tokio::sync::watch::Receiver<bool>,
        disconnect_rx: &Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: &std::sync::Arc<AtomicBool>,
    ) -> Result<SlotProbeHit, SlotProbeFailure> {
        let fresh = self
            .refresh_slot_probe_secret(
                provider_id,
                &loaded.official_url,
                loaded.expected_registry_revision,
            )
            .map_err(SlotProbeFailure::Http)?;
        let runner = self
            .voice_slot_probe_runner
            .read()
            .ok()
            .and_then(|guard| guard.clone());
        let Some(runner) = runner else {
            return Err(SlotProbeFailure::Http(voice_probe_unavailable()));
        };
        let budget = Duration::from_secs(timeout_secs);
        let cancel_flag = std::sync::Arc::new(AtomicBool::new(voice_probe_cancelled(
            cancel_rx,
            disconnect_rx,
            shutdown,
        )));
        let request = VoiceSlotProbeRequest {
            slot,
            protocol: loaded.protocol,
            gateway_preset: loaded.gateway_preset,
            effective_url: loaded.official_url.clone(),
            api_key: fresh.api_key.clone(),
            model_id: model_id.to_owned(),
            extras,
            timeout: budget,
            connect_timeout: VOICE_PROBE_CONNECT_TIMEOUT.min(budget),
            is_loopback: loopback_base(&loaded.official_url),
            cancel: Some(std::sync::Arc::clone(&cancel_flag)),
        };
        let result = if slot == ModelSlotKind::VoiceLlm {
            // 桥接异步取消/断连/停机信号到阻塞线程原子标志，确保 400/422 改参重试前即时中止不再发第二次请求；
            // 同时仍等待阻塞线程结束才归还许可，保持原并发语义不变。
            let flag_bg = std::sync::Arc::clone(&cancel_flag);
            let mut cancel_watch = cancel_rx.clone();
            let mut disconnect_watch = disconnect_rx.clone();
            let shutdown_bg = std::sync::Arc::clone(shutdown);
            let watcher = tokio::spawn(async move {
                loop {
                    if *cancel_watch.borrow()
                        || disconnect_watch.as_ref().is_some_and(|rx| *rx.borrow())
                        || shutdown_bg.load(Ordering::Acquire)
                    {
                        flag_bg.store(true, Ordering::Release);
                        break;
                    }
                    tokio::select! {
                        changed = cancel_watch.changed() => {
                            if changed.is_err() || *cancel_watch.borrow() {
                                flag_bg.store(true, Ordering::Release);
                                break;
                            }
                        }
                        changed = async {
                            match disconnect_watch.as_mut() {
                                Some(rx) => rx.changed().await,
                                None => std::future::pending().await,
                            }
                        } => {
                            if changed.is_err() || disconnect_watch.as_ref().is_some_and(|rx| *rx.borrow()) {
                                flag_bg.store(true, Ordering::Release);
                                break;
                            }
                        }
                        _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                    }
                }
            });
            let result = runner.run(request).await;
            watcher.abort();
            if voice_probe_cancelled(cancel_rx, disconnect_rx, shutdown) {
                return Err(SlotProbeFailure::Probe(voice_probe_cancelled_error()));
            }
            result.map_err(voice_probe_error_to_failure)?
        } else {
            let cancel_rx = cancel_rx.clone();
            let disconnect_rx = disconnect_rx.clone();
            let shutdown = std::sync::Arc::clone(shutdown);
            // run_cancellable 的错误类型固定是 DrawAiError，状态码与结构化分类从旁路带出来。
            let upstream_meta = std::sync::Arc::new(std::sync::Mutex::new((
                None::<u16>,
                SlotProbeErrorCategory::Unknown,
            )));
            let meta_slot = std::sync::Arc::clone(&upstream_meta);
            crate::draw_ai_cloud::async_upstream::run_cancellable(
                cancel_rx,
                disconnect_rx,
                shutdown,
                async move {
                    runner.run(request).await.map_err(|err| {
                        if err.cancelled {
                            voice_probe_cancelled_error()
                        } else {
                            if let Ok(mut slot) = meta_slot.lock() {
                                *slot = (err.http_status, err.category);
                            }
                            laser_contracts::draw_ai::DrawAiError::new(
                                laser_contracts::draw_ai::DrawAiErrorCode::DrawAiUpstreamFailed,
                                err.message,
                            )
                        }
                    })
                },
            )
            .await
            .map_err(|err| {
                if err.code == laser_contracts::draw_ai::DrawAiErrorCode::DrawAiCancelled {
                    SlotProbeFailure::Probe(err)
                } else {
                    let (status, category) = upstream_meta
                        .lock()
                        .ok()
                        .map(|guard| *guard)
                        .unwrap_or((None, SlotProbeErrorCategory::Unknown));
                    SlotProbeFailure::Upstream {
                        http_status: status,
                        category,
                        message: err.message,
                    }
                }
            })?
        };
        validate_probe_audio_url(slot, result.audio_data_url.as_deref()).map_err(|message| {
            SlotProbeFailure::Probe(laser_contracts::draw_ai::DrawAiError::new(
                laser_contracts::draw_ai::DrawAiErrorCode::DrawAiInvalidOutput,
                message,
            ))
        })?;
        Ok(SlotProbeHit::Voice {
            protocol: loaded.protocol,
            http_status: result.http_status,
            message: result.message,
            warning: result.warning,
            audio_data_url: if slot == ModelSlotKind::VoiceTts {
                result.audio_data_url
            } else {
                None
            },
            stages: result.stages,
        })
    }

    async fn post_slot_probe_json(
        &self,
        provider_id: &str,
        loaded: &LoadedSlotProbe,
        payload: &Value,
        deadline: Instant,
        timeout_secs: u64,
        transport_override: Option<&str>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: std::sync::Arc<AtomicBool>,
    ) -> Result<(u16, Value), SlotProbeFailure> {
        let send_url = probe_transport_url(&loaded.official_url, transport_override);
        let client = if send_url == moss_ai_protocol::catalog::TYPESAFE_SYSTEMONE_URL {
            moss_ai_protocol::http_client::typesafe::client()
                .map_err(|msg| slot_upstream_error(None, msg.to_owned()))?
        } else {
            crate::draw_ai_cloud::async_upstream::run_cancellable(
                cancel_rx.clone(),
                disconnect_rx.clone(),
                std::sync::Arc::clone(&shutdown),
                crate::draw_ai_cloud::async_upstream::build_async_pinned_client(
                    &send_url,
                    deadline,
                    timeout_secs,
                    true,
                ),
            )
            .await?
        };
        let fresh = self
            .refresh_slot_probe_secret(
                provider_id,
                &loaded.official_url,
                loaded.expected_registry_revision,
            )
            .map_err(SlotProbeFailure::Http)?;
        let raw_result = crate::draw_ai_cloud::async_upstream::run_cancellable(
            cancel_rx,
            disconnect_rx,
            shutdown,
            async move {
                Ok(
                    crate::draw_ai_cloud::async_upstream::async_probe_post_json_structured(
                        &client,
                        &send_url,
                        fresh.auth_scheme,
                        fresh.api_key.as_deref(),
                        payload,
                        deadline,
                        timeout_secs,
                        MAX_SMALL_PROBE_BYTES,
                    )
                    .await,
                )
            },
        )
        .await?;
        match raw_result {
            Ok(pair) => Ok(pair),
            Err(probe_err) => {
                let (status, category, detail) = probe_err.into_parts();
                let err = slot_upstream_error(status, detail);
                Err(SlotProbeFailure::Upstream {
                    http_status: status,
                    category,
                    message: err.message,
                })
            }
        }
    }

    async fn catalog_hop(
        &self,
        provider_id: &str,
        official_url: &str,
        transport_override: Option<&str>,
        deadline: Instant,
        timeout_secs: u64,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: std::sync::Arc<AtomicBool>,
        missing_on_404: bool,
    ) -> Result<CatalogHop, SlotProbeFailure> {
        let send_url = probe_transport_url(official_url, transport_override);
        let client = crate::draw_ai_cloud::async_upstream::run_cancellable(
            cancel_rx.clone(),
            disconnect_rx.clone(),
            std::sync::Arc::clone(&shutdown),
            crate::draw_ai_cloud::async_upstream::build_async_pinned_client(
                &send_url,
                deadline,
                timeout_secs,
                true,
            ),
        )
        .await?;
        // 每次发网前按最终 URL 再核验启用态、绑定范围、密钥代次与自环端口（单鉴权头、禁重定向由客户端保证）。
        let fresh = self
            .refresh_slot_probe_secret(provider_id, official_url, None)
            .map_err(SlotProbeFailure::Http)?;
        let fetched = crate::draw_ai_cloud::async_upstream::run_cancellable(
            cancel_rx,
            disconnect_rx,
            shutdown,
            async move {
                Ok(
                    crate::draw_ai_cloud::async_upstream::async_probe_get_structured(
                        &client,
                        &send_url,
                        fresh.auth_scheme,
                        fresh.api_key.as_deref(),
                        deadline,
                        timeout_secs,
                        MAX_REFRESH_RESPONSE_BYTES,
                    )
                    .await,
                )
            },
        )
        .await?;
        Ok(match fetched {
            Ok((status, value)) => CatalogHop::Body(status, value),
            Err(probe_err) if missing_on_404 && probe_err.http_status() == Some(404) => {
                CatalogHop::Missing
            }
            Err(probe_err) => {
                let (status, category, detail) = probe_err.into_parts();
                CatalogHop::Failed {
                    http_status: status,
                    category,
                    err: slot_upstream_error(status, detail),
                }
            }
        })
    }

    async fn openrouter_image_catalog(
        &self,
        provider_id: &str,
        loaded: &LoadedSlotProbe,
        deadline: Instant,
        timeout_secs: u64,
        transport_override: Option<&str>,
        cancel_rx: &tokio::sync::watch::Receiver<bool>,
        disconnect_rx: &Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: &std::sync::Arc<AtomicBool>,
    ) -> Result<(u16, Vec<String>), SlotProbeFailure> {
        let base = provider_models_base(ProviderProtocolFamily::OpenRouter, &loaded.base_url);
        let key_url = format!("{base}/key");
        match self
            .catalog_hop(
                provider_id,
                &key_url,
                transport_override,
                deadline,
                timeout_secs,
                cancel_rx.clone(),
                disconnect_rx.clone(),
                std::sync::Arc::clone(shutdown),
                false,
            )
            .await?
        {
            CatalogHop::Body(_, _) => {}
            CatalogHop::Missing => {
                return Err(SlotProbeFailure::Upstream {
                    http_status: Some(404),
                    category: SlotProbeErrorCategory::InvalidRequest,
                    message: slot_upstream_error(Some(404), "上游返回 HTTP 404".into()).message,
                });
            }
            CatalogHop::Failed {
                http_status,
                category,
                err,
            } => return Err(CatalogHop::failed_err(http_status, category, err)),
        }
        let images_url = format!("{base}/images/models");
        match self
            .catalog_hop(
                provider_id,
                &images_url,
                transport_override,
                deadline,
                timeout_secs,
                cancel_rx.clone(),
                disconnect_rx.clone(),
                std::sync::Arc::clone(shutdown),
                true,
            )
            .await?
        {
            CatalogHop::Body(status, value) => Ok((status, collect_remote_model_ids(&value))),
            // `/images/models` 失败或 404 才回退 `/models`。列表 200 但没有目标模型时不再看 `/models`。
            CatalogHop::Missing | CatalogHop::Failed { .. } => {
                let models_url = format!("{base}/models");
                match self
                    .catalog_hop(
                        provider_id,
                        &models_url,
                        transport_override,
                        deadline,
                        timeout_secs,
                        cancel_rx.clone(),
                        disconnect_rx.clone(),
                        std::sync::Arc::clone(shutdown),
                        true,
                    )
                    .await?
                {
                    CatalogHop::Body(status, value) => {
                        Ok((status, collect_remote_model_ids(&value)))
                    }
                    CatalogHop::Missing => Err(SlotProbeFailure::Upstream {
                        http_status: Some(404),
                        category: SlotProbeErrorCategory::InvalidRequest,
                        message: IMAGE_CATALOG_404.to_owned(),
                    }),
                    CatalogHop::Failed {
                        http_status,
                        category,
                        err,
                    } => Err(CatalogHop::failed_err(http_status, category, err)),
                }
            }
        }
    }

    async fn gemini_image_catalog(
        &self,
        provider_id: &str,
        loaded: &LoadedSlotProbe,
        model_id: &str,
        deadline: Instant,
        timeout_secs: u64,
        transport_override: Option<&str>,
        cancel_rx: &tokio::sync::watch::Receiver<bool>,
        disconnect_rx: &Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: &std::sync::Arc<AtomicBool>,
    ) -> Result<(u16, Vec<String>, bool), SlotProbeFailure> {
        let root = provider_models_base(ProviderProtocolFamily::GeminiNative, &loaded.base_url);
        let mut page_token: Option<String> = None;
        let mut status = 200u16;
        let mut ids = Vec::new();
        let mut list_incomplete = false;
        for page in 0..MAX_MODEL_PAGES {
            let official = match page_token.as_deref() {
                Some(tok) => format!("{root}/v1beta/models?pageToken={tok}"),
                None => format!("{root}/v1beta/models"),
            };
            let hop = match self
                .catalog_hop(
                    provider_id,
                    &official,
                    transport_override,
                    deadline,
                    timeout_secs,
                    cancel_rx.clone(),
                    disconnect_rx.clone(),
                    std::sync::Arc::clone(shutdown),
                    true,
                )
                .await
            {
                Ok(hop) => hop,
                Err(err) if page > 0 && !is_probe_cancelled(&err) => {
                    list_incomplete = true;
                    break;
                }
                Err(err) => return Err(err),
            };
            match hop {
                CatalogHop::Body(code, value) => {
                    status = code;
                    ids.extend(collect_remote_model_ids(&value));
                    if model_is_listed(model_id, ids.iter().map(String::as_str)) {
                        break;
                    }
                    // 与模型刷新同一过滤：空 token 或带查询分隔符的 token 不再翻页。
                    let next = value
                        .get("nextPageToken")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|token| !token.is_empty() && !token.contains(['&', '?', '#', ' ']))
                        .map(str::to_owned);
                    if next.is_none() {
                        break;
                    }
                    if page + 1 == MAX_MODEL_PAGES {
                        list_incomplete = true;
                        break;
                    }
                    page_token = next;
                }
                CatalogHop::Missing if page == 0 => {
                    return Err(SlotProbeFailure::Upstream {
                        http_status: Some(404),
                        category: SlotProbeErrorCategory::InvalidRequest,
                        message: IMAGE_CATALOG_404.to_owned(),
                    });
                }
                CatalogHop::Failed {
                    http_status,
                    category,
                    err,
                } if page == 0 => return Err(CatalogHop::failed_err(http_status, category, err)),
                CatalogHop::Missing | CatalogHop::Failed { .. } => {
                    list_incomplete = true;
                    break;
                }
            }
        }
        Ok((status, ids, list_incomplete))
    }

    async fn require_catalog_page(
        &self,
        provider_id: &str,
        official_url: &str,
        transport_override: Option<&str>,
        deadline: Instant,
        timeout_secs: u64,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: std::sync::Arc<AtomicBool>,
    ) -> Result<(u16, Value), SlotProbeFailure> {
        match self
            .catalog_hop(
                provider_id,
                official_url,
                transport_override,
                deadline,
                timeout_secs,
                cancel_rx,
                disconnect_rx,
                shutdown,
                true,
            )
            .await?
        {
            CatalogHop::Body(status, value) => Ok((status, value)),
            CatalogHop::Missing => Err(SlotProbeFailure::Upstream {
                http_status: Some(404),
                category: SlotProbeErrorCategory::InvalidRequest,
                message: IMAGE_CATALOG_404.to_owned(),
            }),
            CatalogHop::Failed {
                http_status,
                category,
                err,
            } => Err(SlotProbeFailure::Upstream {
                http_status,
                category,
                message: err.message,
            }),
        }
    }

    /// 后续页或 Magpie 生图列表失败时返回 `None`：列表没查全，不能说模型不存在。
    /// 发网前核验失败和用户取消仍原样上抛。
    async fn followup_catalog_page(
        &self,
        provider_id: &str,
        official_url: &str,
        transport_override: Option<&str>,
        deadline: Instant,
        timeout_secs: u64,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: std::sync::Arc<AtomicBool>,
    ) -> Result<Option<(u16, Value)>, SlotProbeFailure> {
        match self
            .catalog_hop(
                provider_id,
                official_url,
                transport_override,
                deadline,
                timeout_secs,
                cancel_rx,
                disconnect_rx,
                shutdown,
                true,
            )
            .await
        {
            Ok(CatalogHop::Body(status, value)) => Ok(Some((status, value))),
            Ok(CatalogHop::Missing) | Ok(CatalogHop::Failed { .. }) => Ok(None),
            Err(SlotProbeFailure::Probe(err))
                if err.code == laser_contracts::draw_ai::DrawAiErrorCode::DrawAiCancelled =>
            {
                Err(SlotProbeFailure::Probe(err))
            }
            Err(SlotProbeFailure::Probe(_)) => Ok(None),
            Err(err) => Err(err),
        }
    }

    async fn magpie_image_catalog(
        &self,
        provider_id: &str,
        loaded: &LoadedSlotProbe,
        model_id: &str,
        deadline: Instant,
        timeout_secs: u64,
        transport_override: Option<&str>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: std::sync::Arc<AtomicBool>,
    ) -> Result<(u16, Vec<String>, bool), SlotProbeFailure> {
        let (status, mut ids) = self
            .require_catalog_page(
                provider_id,
                &loaded.official_url,
                transport_override,
                deadline,
                timeout_secs,
                cancel_rx.clone(),
                disconnect_rx.clone(),
                std::sync::Arc::clone(&shutdown),
            )
            .await
            .map(|(status, value)| (status, collect_remote_model_ids(&value)))?;
        if model_is_listed(model_id, ids.iter().map(String::as_str)) {
            return Ok((status, ids, false));
        }
        let image_url = format!("{}?kind=image", loaded.official_url);
        match self
            .followup_catalog_page(
                provider_id,
                &image_url,
                transport_override,
                deadline,
                timeout_secs,
                cancel_rx,
                disconnect_rx,
                shutdown,
            )
            .await?
        {
            Some((_, value)) => {
                ids.extend(collect_remote_model_ids(&value));
                Ok((status, ids, false))
            }
            None => Ok((status, ids, true)),
        }
    }

    async fn paged_compat_image_catalog(
        &self,
        provider_id: &str,
        loaded: &LoadedSlotProbe,
        model_id: &str,
        deadline: Instant,
        timeout_secs: u64,
        transport_override: Option<&str>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: std::sync::Arc<AtomicBool>,
    ) -> Result<(u16, Vec<String>, bool), SlotProbeFailure> {
        let mut after: Option<String> = None;
        let mut status = 200u16;
        let mut ids = Vec::new();
        let mut list_incomplete = false;
        for page in 0..MAX_MODEL_PAGES {
            let url = match after.as_deref() {
                Some(last) => format!("{}?after={last}", loaded.official_url),
                None => loaded.official_url.clone(),
            };
            let page_body = if page == 0 {
                Some(
                    self.require_catalog_page(
                        provider_id,
                        &url,
                        transport_override,
                        deadline,
                        timeout_secs,
                        cancel_rx.clone(),
                        disconnect_rx.clone(),
                        std::sync::Arc::clone(&shutdown),
                    )
                    .await?,
                )
            } else {
                self.followup_catalog_page(
                    provider_id,
                    &url,
                    transport_override,
                    deadline,
                    timeout_secs,
                    cancel_rx.clone(),
                    disconnect_rx.clone(),
                    std::sync::Arc::clone(&shutdown),
                )
                .await?
            };
            let Some((code, value)) = page_body else {
                list_incomplete = true;
                break;
            };
            status = code;
            ids.extend(collect_remote_model_ids(&value));
            if model_is_listed(model_id, ids.iter().map(String::as_str)) {
                break;
            }
            // 与模型刷新同一翻页：`has_more` + `last_id`，共享本次 10 秒预算，最多 5 页。
            let has_more = value
                .get("has_more")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let last_id = value
                .get("last_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|token| !token.is_empty() && !token.contains(['&', '?', '#', ' ']))
                .map(str::to_owned);
            if !has_more || last_id.is_none() {
                break;
            }
            after = last_id;
            if page + 1 == MAX_MODEL_PAGES {
                list_incomplete = true;
            }
        }
        Ok((status, ids, list_incomplete))
    }

    async fn get_image_catalog(
        &self,
        provider_id: &str,
        loaded: &LoadedSlotProbe,
        model_id: &str,
        deadline: Instant,
        timeout_secs: u64,
        transport_override: Option<&str>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
        shutdown: std::sync::Arc<AtomicBool>,
    ) -> Result<ImageCatalogProbe, SlotProbeFailure> {
        let (status, remote, fetched_incomplete) =
            if loaded.protocol == ProviderProtocolFamily::OpenRouter {
                let (status, remote) = self
                    .openrouter_image_catalog(
                        provider_id,
                        loaded,
                        deadline,
                        timeout_secs,
                        transport_override,
                        &cancel_rx,
                        &disconnect_rx,
                        &shutdown,
                    )
                    .await?;
                (status, remote, false)
            } else if loaded.protocol == ProviderProtocolFamily::GeminiNative {
                self.gemini_image_catalog(
                    provider_id,
                    loaded,
                    model_id,
                    deadline,
                    timeout_secs,
                    transport_override,
                    &cancel_rx,
                    &disconnect_rx,
                    &shutdown,
                )
                .await?
            } else if loaded.protocol == ProviderProtocolFamily::LocalGateway
                && loaded.gateway_preset == Some(LocalGatewayPreset::Magpie)
            {
                self.magpie_image_catalog(
                    provider_id,
                    loaded,
                    model_id,
                    deadline,
                    timeout_secs,
                    transport_override,
                    cancel_rx,
                    disconnect_rx,
                    shutdown,
                )
                .await?
            } else if matches!(
                loaded.protocol,
                ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::DashScope
            ) {
                self.paged_compat_image_catalog(
                    provider_id,
                    loaded,
                    model_id,
                    deadline,
                    timeout_secs,
                    transport_override,
                    cancel_rx,
                    disconnect_rx,
                    shutdown,
                )
                .await?
            } else {
                match self
                    .catalog_hop(
                        provider_id,
                        &loaded.official_url,
                        transport_override,
                        deadline,
                        timeout_secs,
                        cancel_rx,
                        disconnect_rx,
                        shutdown,
                        true,
                    )
                    .await?
                {
                    CatalogHop::Body(status, value) => {
                        (status, collect_remote_model_ids(&value), false)
                    }
                    CatalogHop::Missing => {
                        return Err(SlotProbeFailure::Upstream {
                            http_status: Some(404),
                            category: SlotProbeErrorCategory::InvalidRequest,
                            message: IMAGE_CATALOG_404.to_owned(),
                        });
                    }
                    CatalogHop::Failed {
                        http_status,
                        category,
                        err,
                    } => {
                        return Err(SlotProbeFailure::Upstream {
                            http_status,
                            category,
                            message: err.message,
                        });
                    }
                }
            };
        // `in_catalog` 只看本次远端列表。已保存模型和内置预设都不算命中。
        // 列表没查全时也不能把内置预设当成「确认不在列表里」。
        let in_catalog = model_is_listed(model_id, remote.iter().map(String::as_str));
        let list_incomplete = fetched_incomplete && !in_catalog;
        let in_builtin_preset = !in_catalog
            && !list_incomplete
            && model_is_listed(model_id, preset_model_ids(loaded.vendor_id.as_deref()));
        Ok(ImageCatalogProbe {
            status,
            in_catalog,
            in_builtin_preset,
            list_incomplete,
        })
    }

    /// 模型刷新前置鉴权、请求体上限校验与非阻塞慢探测许可抢占（`provider_admin_probe = 2`，满额立即 429）。
    pub(crate) fn prepare_ai_provider_models_refresh(
        &self,
        provider_id: &str,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Result<PreparedAiModelsRefresh, Vec<u8>> {
        if let Some(denied) = self.require_ai_provider_desktop_only(ctx) {
            return Err(denied);
        }
        if body.len() > MAX_PROVIDER_BODY_BYTES {
            return Err(http_json(400, failure("请求体过大", None)));
        }
        let Some(permit) = self.ai_probe_permits.try_acquire() else {
            return Err(http_json(
                429,
                failure(
                    "当前已有过多测试连接或模型刷新在进行，请稍后再试",
                    Some(json!({"error_code": "ai_probe_busy"})),
                ),
            ));
        };
        Ok(PreparedAiModelsRefresh {
            provider_id: provider_id.to_owned(),
            permit,
        })
    }

    /// 三级模型发现刷新（§3.1 / I7 / PR-08）：每次发网前按最终有效 URL 实时复核启用态、绑定范围、密钥代次与动态自环端口，
    /// 锁外经 Tokio 异步客户端在共享总截止时间（20 秒）内拉取，并由 `tokio::select!` 实时响应客户端 TCP 断连与停机取消，
    /// 事务内再次核对目标一致性后合并并保留手工条目与能力覆写。
    pub(crate) fn execute_ai_provider_models_refresh(
        &self,
        prepared: PreparedAiModelsRefresh,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Vec<u8> {
        let PreparedAiModelsRefresh {
            provider_id,
            permit,
        } = prepared;
        let _permit = permit;
        let provider_id = provider_id.as_str();
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let forbid_ports = self.self_forbid_loopback_ports();

        // 1. 持短锁做首次校验并固定本次刷新的目标指纹（binding_scope + key_revision），随即释放全部锁
        let initial_target = {
            let db = match db_mutex.lock() {
                Ok(g) => g,
                Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
            };
            let record = match read_provider_record(&db, provider_id) {
                Ok(Some(r)) => r,
                Ok(None) => {
                    return registry_error_json(&ProviderRegistryError::ProviderNotFound(
                        provider_id.to_owned(),
                    ));
                }
                Err(err) => return registry_error_json(&err),
            };
            let probe_url = match record.protocol {
                ProviderProtocolFamily::DoubaoWs
                | ProviderProtocolFamily::EdgeTts
                | ProviderProtocolFamily::GptSovits
                | ProviderProtocolFamily::Deepgram
                | ProviderProtocolFamily::FishAudio
                | ProviderProtocolFamily::ElevenLabs
                | ProviderProtocolFamily::AssemblyAi => record.base_url.clone(),
                ProviderProtocolFamily::GeminiNative => format!(
                    "{}/v1beta/models",
                    provider_models_base(record.protocol, &record.base_url)
                ),
                ProviderProtocolFamily::LocalGateway
                    if record.gateway_preset == Some(LocalGatewayPreset::Ollama) =>
                {
                    let models_base = provider_models_base(record.protocol, &record.base_url);
                    let root = models_base
                        .strip_suffix("/v1")
                        .unwrap_or(&models_base)
                        .trim_end_matches('/');
                    format!("{root}/api/tags")
                }
                ProviderProtocolFamily::TypeSafe
                | ProviderProtocolFamily::OpenRouter
                | ProviderProtocolFamily::DashScope
                | ProviderProtocolFamily::OpenAiCompat
                | ProviderProtocolFamily::LocalGateway => format!(
                    "{}/models",
                    provider_models_base(record.protocol, &record.base_url)
                ),
            };
            match verify_provider_outbound_target(&db, provider_id, &probe_url, &forbid_ports, true)
            {
                Ok(t) => t,
                Err(err) => return registry_error_json(&err),
            }
        };

        let initial_scope = initial_target.binding_scope.clone();
        let initial_key_rev = initial_target.key_revision;
        let disconnect_for_hop = disconnect_rx.clone();
        let disconnect_for_after = disconnect_rx.clone();

        // 每次真正发网前重新持短锁核验：启用态、最终有效 URL 绑定范围、密钥代次、实时自环端口及客户端是否断连
        let verify_hop = |effective_url: &str| -> Result<
            laser_runtime::provider_registry::VerifiedOutboundTarget,
            RefreshFetchError,
        > {
            if self.is_shutdown_requested()
                || disconnect_for_hop.as_ref().is_some_and(|rx| *rx.borrow())
            {
                return Err(RefreshFetchError::Cancelled);
            }
            let live_ports = self.self_forbid_loopback_ports();
            let db = db_mutex.lock().map_err(|_| {
                RefreshFetchError::Registry(ProviderRegistryError::CorruptedOrInconsistent(
                    "运行时数据库锁失败".into(),
                ))
            })?;
            let hop =
                verify_provider_outbound_target(&db, provider_id, effective_url, &live_ports, true)
                    .map_err(RefreshFetchError::Registry)?;
            if hop.binding_scope != initial_scope || hop.key_revision != initial_key_rev {
                let current_rev = read_registry_snapshot(&db)
                    .map(|s| s.registry_revision)
                    .unwrap_or(0);
                return Err(RefreshFetchError::Registry(
                    ProviderRegistryError::RevisionConflict {
                        current_revision: current_rev,
                    },
                ));
            }
            Ok(hop)
        };

        // 2. 锁外执行协议族专属三级异步发现（每一跳 HTTP 前均经过 verify_hop 门禁，全程受 tokio::select! 断连/关停中断）
        let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        let shutdown = std::sync::Arc::clone(&self.shutdown_requested);
        let total_deadline = Instant::now() + MODELS_REFRESH_TOTAL_TIMEOUT;
        let rt = match self.ai_runtime() {
            Ok(rt) => rt,
            Err(msg) => return http_json(500, failure(msg, None)),
        };
        let fetch_outcome = rt.block_on(async {
            crate::draw_ai_cloud::async_upstream::run_cancellable(
                cancel_rx,
                disconnect_rx,
                shutdown,
                async {
                    Ok(fetch_provider_models_async(
                        initial_target.protocol,
                        initial_target.gateway_preset,
                        &initial_target.base_url,
                        total_deadline,
                        &verify_hop,
                        #[cfg(test)]
                        self.jev_endpoint_override.as_deref(),
                    )
                    .await)
                },
            )
            .await
        });

        let (discovered, partial_refresh) = match fetch_outcome {
            Ok(Ok(pair)) => pair,
            Ok(Err(RefreshFetchError::Cancelled)) | Err(_) => {
                return http_json(
                    409,
                    failure(
                        "模型刷新已取消",
                        Some(json!({"error_code": "draw_ai_cancelled"})),
                    ),
                );
            }
            Ok(Err(RefreshFetchError::Registry(err))) => return registry_error_json(&err),
            Ok(Err(RefreshFetchError::Upstream(detail))) => {
                return http_json(
                    502,
                    failure(
                        format!("刷新模型列表失败：{detail}"),
                        Some(json!({"error_code": "provider_refresh_failed"})),
                    ),
                );
            }
        };

        if self.is_shutdown_requested()
            || disconnect_for_after.as_ref().is_some_and(|rx| *rx.borrow())
        {
            return http_json(
                409,
                failure(
                    "模型刷新已取消",
                    Some(json!({"error_code": "draw_ai_cancelled"})),
                ),
            );
        }

        // 3. 在统一锁下以最新库记录核对目标一致后合并写回（不冲掉并发编辑的手填模型与 capability_overrides）
        let _reg_guard = match registry_write_lock().lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
        };
        let db = match db_mutex.lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
        };
        match merge_provider_models(
            &db,
            provider_id,
            &initial_scope,
            initial_key_rev,
            &discovered,
            partial_refresh,
            now_ms(),
        ) {
            Ok(res) => http_json(
                200,
                success(json!({
                    "registry_revision": res.registry_revision,
                    "partial_refresh": partial_refresh,
                    "discovered_count": discovered.len(),
                    "provider": res.data,
                })),
            ),
            Err(err) => registry_error_json(&err),
        }
    }

    /// 显式清理旧独立模型密钥白名单（全仓统一三级锁序：① registry_write_lock -> ② runtime_db）。
    fn handle_ai_providers_cleanup_legacy(&self, body: &[u8]) -> Vec<u8> {
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let parsed: CleanupLegacyBody = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let cleaned = {
            let _reg_guard = match registry_write_lock().lock() {
                Ok(g) => g,
                Err(_) => return http_json(500, failure("供应商账本锁失败", None)),
            };
            let db = match db_mutex.lock() {
                Ok(g) => g,
                Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
            };
            cleanup_legacy_model_secrets(&db, parsed.expected_registry_revision, now_ms())
        };
        match cleaned {
            Ok(res) => {
                let voice_sync = self.notify_registry_changed(res.registry_revision);
                let mut val = serde_json::to_value(res).unwrap_or_default();
                if let Some(obj) = val.as_object_mut() {
                    obj.insert(
                        "voice_sync".into(),
                        serde_json::to_value(voice_sync).unwrap_or_default(),
                    );
                }
                http_json(200, success(val))
            }
            Err(err) => registry_error_json(&err),
        }
    }

    /// 读取当前公开模型能力目录同步状态（纯本地读取，0 外网请求）。
    fn handle_ai_model_catalog_get(&self) -> Vec<u8> {
        let status = match self.runtime_path.as_deref() {
            Some(root) => read_model_catalog_sync_status(root),
            None => {
                let meta = active_public_model_catalog().meta();
                ModelCatalogSyncStatus {
                    auto_sync_enabled: true,
                    source: meta.source,
                    generated_at: meta.generated_at,
                    model_count: meta.model_count,
                    is_synced: meta.is_synced,
                    last_checked_at_ms: None,
                    last_synced_at_ms: None,
                    has_etag: false,
                }
            }
        };
        match serde_json::to_value(status) {
            Ok(val) => http_json(200, success(val)),
            Err(_) => http_json(500, failure("序列化模型目录状态失败", None)),
        }
    }

    /// 保存每 24 小时自动同步公开模型目录开关并返回最新状态。
    fn handle_ai_model_catalog_settings_put(&self, body: &[u8]) -> Vec<u8> {
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let parsed: ModelCatalogSettingsBody = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let Some(root) = self.runtime_path.as_deref() else {
            return http_json(503, failure("运行目录未初始化", None));
        };
        if let Err(err) = write_model_catalog_auto_sync(root, parsed.auto_sync_enabled) {
            return http_json(500, failure(format!("保存自动更新设置失败：{err}"), None));
        }
        self.invalidate_runtime_settings_cache();
        if parsed.auto_sync_enabled {
            self.model_catalog_sync_wake.notify();
        }
        let status = read_model_catalog_sync_status(root);
        match serde_json::to_value(status) {
            Ok(val) => http_json(200, success(val)),
            Err(_) => http_json(500, failure("序列化模型目录状态失败", None)),
        }
    }

    /// 公开模型目录手动同步前置鉴权、空体校验（拒绝客户端传入 URL 等任何未知字段）与单飞防重入锁抢占。
    pub(crate) fn prepare_ai_model_catalog_sync(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Result<PreparedModelCatalogSync, Vec<u8>> {
        if let Some(denied) = self.require_ai_provider_desktop_only(ctx) {
            return Err(denied);
        }
        let obj = parse_json_object(body, MAX_PROVIDER_BODY_BYTES)
            .map_err(|err| http_json(400, failure(err, None)))?;
        let _req: ModelCatalogSyncRequest = serde_json::from_value(Value::Object(obj))
            .map_err(|err| http_json(400, failure(format!("请求字段不合法：{err}"), None)))?;
        let Some(runtime_root) = self.runtime_path.clone() else {
            return Err(http_json(503, failure("运行目录未初始化", None)));
        };
        let Some(permit) = self.model_catalog_sync_permits.try_acquire() else {
            return Err(http_json(
                429,
                failure(
                    "模型目录正在更新中，请稍候",
                    Some(json!({"error_code": "model_catalog_sync_busy"})),
                ),
            ));
        };
        Ok(PreparedModelCatalogSync {
            runtime_root,
            permit,
        })
    }

    /// 在归还 HTTP `ConnPermit` 后执行公开模型目录流式同步（生产 URL 写死为 `MODEL_CATALOG_SYNC_URL`）。
    pub(crate) fn execute_ai_model_catalog_sync(
        &self,
        prepared: PreparedModelCatalogSync,
        disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Vec<u8> {
        let rt = match self.ai_runtime() {
            Ok(rt) => rt,
            Err(msg) => return http_json(500, failure(msg, None)),
        };
        let PreparedModelCatalogSync {
            runtime_root,
            permit,
        } = prepared;
        let status_root = runtime_root.clone();
        let shutdown = Arc::clone(&self.shutdown_requested);
        #[cfg(test)]
        let url_override = self.model_catalog_sync_url_override.clone();
        #[cfg(test)]
        let date_override = self.model_catalog_sync_date_override.clone();

        let outcome = rt.block_on(async move {
            let _permit = permit;
            #[cfg(test)]
            if let Some(ref url) = url_override {
                return sync_public_model_catalog_inner(
                    &runtime_root,
                    url,
                    shutdown,
                    disconnect_rx,
                    true,
                    date_override.as_deref(),
                )
                .await;
            }
            sync_public_model_catalog_from_url(
                &runtime_root,
                MODEL_CATALOG_SYNC_URL,
                shutdown,
                disconnect_rx,
            )
            .await
        });

        match outcome {
            Ok(sync_outcome) => {
                let status = read_model_catalog_sync_status(&status_root);
                http_json(
                    200,
                    success(json!({
                        "outcome": sync_outcome.as_str(),
                        "status": status,
                    })),
                )
            }
            Err(ModelCatalogSyncError::Cancelled) => http_json(
                409,
                failure(
                    "模型目录更新已取消",
                    Some(json!({"error_code": "draw_ai_cancelled"})),
                ),
            ),
            Err(ModelCatalogSyncError::Failed(detail)) => http_json(
                502,
                failure(
                    format!("更新模型目录失败：{detail}"),
                    Some(json!({"error_code": "model_catalog_sync_failed"})),
                ),
            ),
        }
    }

    /// 幂等启动 24 小时后台静默自动同步线程（仅由真实应用入口调用；单元测试与 E2E 不会偷偷联网）。
    pub fn spawn_model_catalog_auto_sync(service: &Arc<Self>) {
        #[cfg(test)]
        let initial_delay = service
            .model_catalog_auto_sync_delay_override
            .unwrap_or(MODEL_CATALOG_AUTO_SYNC_STARTUP_DELAY);
        #[cfg(not(test))]
        let initial_delay = MODEL_CATALOG_AUTO_SYNC_STARTUP_DELAY;
        Self::spawn_model_catalog_auto_sync_with_intervals(
            service,
            initial_delay,
            MODEL_CATALOG_AUTO_SYNC_POLL_INTERVAL,
        );
    }

    pub(crate) fn spawn_model_catalog_auto_sync_with_intervals(
        service: &Arc<Self>,
        initial_delay: Duration,
        poll_interval: Duration,
    ) {
        if is_model_catalog_auto_sync_disabled_by_env() {
            return;
        }
        let Some(runtime_root) = service.runtime_path.clone() else {
            return;
        };
        if service
            .model_catalog_auto_sync_started
            .swap(true, Ordering::AcqRel)
        {
            return;
        }
        let weak = Arc::downgrade(service);
        let shutdown = Arc::clone(&service.shutdown_requested);
        let wake = Arc::clone(&service.model_catalog_sync_wake);
        let poll_interval = poll_interval.max(Duration::from_millis(10));

        let spawned = std::thread::Builder::new()
            .name("moss-catalog-sync".into())
            .spawn(move || {
                model_catalog_auto_sync_loop(
                    weak,
                    runtime_root,
                    shutdown,
                    wake,
                    initial_delay,
                    poll_interval,
                );
            });
        if spawned.is_err() {
            service
                .model_catalog_auto_sync_started
                .store(false, Ordering::Release);
        }
    }

    fn run_background_model_catalog_sync(
        &self,
        runtime_root: &Path,
        permit: crate::ai_tasks::SlowPermit,
    ) -> Result<ModelCatalogSyncOutcome, ModelCatalogSyncError> {
        let rt = self.ai_runtime().map_err(ModelCatalogSyncError::Failed)?;
        let root = runtime_root.to_path_buf();
        let shutdown = Arc::clone(&self.shutdown_requested);
        #[cfg(test)]
        let url_override = self.model_catalog_sync_url_override.clone();
        #[cfg(test)]
        let date_override = self.model_catalog_sync_date_override.clone();

        rt.block_on(async move {
            let _permit = permit;
            #[cfg(test)]
            if let Some(ref url) = url_override {
                return sync_public_model_catalog_inner(
                    &root,
                    url,
                    shutdown,
                    None,
                    true,
                    date_override.as_deref(),
                )
                .await;
            }
            sync_public_model_catalog_from_url(&root, MODEL_CATALOG_SYNC_URL, shutdown, None).await
        })
    }
}

pub(crate) fn is_model_catalog_auto_sync_disabled_value(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
}

pub(crate) fn is_model_catalog_auto_sync_disabled_by_env() -> bool {
    std::env::var(MODEL_CATALOG_ENV_DISABLE_AUTO_SYNC)
        .ok()
        .is_some_and(|raw| is_model_catalog_auto_sync_disabled_value(&raw))
}

fn sleep_model_catalog_interruptible(
    total: Duration,
    wake_seq: u64,
    shutdown: &AtomicBool,
    wake: &crate::guardian::GuardianWake,
    weak: &std::sync::Weak<ApiService>,
) -> bool {
    let deadline = Instant::now() + total;
    loop {
        if shutdown.load(Ordering::Acquire) || weak.strong_count() == 0 {
            return false;
        }
        if wake.current_seq() != wake_seq {
            return true;
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return true;
        };
        if remaining.is_zero() {
            return true;
        }
        wake.wait_timeout_since(wake_seq, Some(remaining.min(Duration::from_secs(1))));
    }
}

fn model_catalog_auto_sync_loop(
    weak: std::sync::Weak<ApiService>,
    runtime_root: PathBuf,
    shutdown: Arc<AtomicBool>,
    wake: Arc<crate::guardian::GuardianWake>,
    initial_delay: Duration,
    poll_interval: Duration,
) {
    let initial_wake_seq = wake.current_seq();
    if !sleep_model_catalog_interruptible(initial_delay, initial_wake_seq, &shutdown, &wake, &weak)
    {
        return;
    }

    loop {
        if shutdown.load(Ordering::Acquire) {
            break;
        }
        // 在检查开关与缓存之前采样唤醒序号，杜绝检查后、睡眠前切换开关导致的丢失唤醒
        let wake_seq = wake.current_seq();
        let Some(service) = weak.upgrade() else {
            break;
        };
        if service.is_shutdown_requested() {
            break;
        }

        let next_sleep = if should_run_model_catalog_auto_sync(&runtime_root, now_ms()) {
            if let Some(permit) = service.model_catalog_sync_permits.try_acquire() {
                match service.run_background_model_catalog_sync(&runtime_root, permit) {
                    Ok(ModelCatalogSyncOutcome::Updated) => {
                        let meta = active_public_model_catalog().meta();
                        laser_runtime::app_log::info(
                            "laser-api",
                            format!(
                                "后台自动同步公开模型目录成功（日期 {}，{} 个模型）",
                                meta.generated_at, meta.model_count
                            ),
                        );
                    }
                    Ok(ModelCatalogSyncOutcome::NotModified) => {
                        laser_runtime::app_log::info(
                            "laser-api",
                            "后台自动检查公开模型目录无更新（304）",
                        );
                    }
                    Ok(ModelCatalogSyncOutcome::KeptBuiltinNewer) => {
                        laser_runtime::app_log::info(
                            "laser-api",
                            "后台自动检查公开模型目录完成：当前内置目录已最新",
                        );
                    }
                    Err(ModelCatalogSyncError::Cancelled) => {
                        break;
                    }
                    Err(ModelCatalogSyncError::Failed(reason)) => {
                        laser_runtime::app_log::warn(
                            "laser-api",
                            format!("后台自动同步公开模型目录未完成，沿用现有目录：{reason}"),
                        );
                    }
                }
            }
            // 成功或 304 后醒来由 should_run_model_catalog_auto_sync 判为 false（零额外发网）；
            // 失败或并发让位则在下一个 30 分钟短周期自动重试，不再傻等 24 小时。
            poll_interval
        } else if read_model_catalog_auto_sync(&runtime_root)
            && let Some(cached) = read_cached_model_catalog(&runtime_root)
        {
            let elapsed = now_ms().saturating_sub(cached.last_checked_at_ms);
            let remaining = MODEL_CATALOG_AUTO_SYNC_INTERVAL_MS.saturating_sub(elapsed);
            Duration::from_millis(remaining)
                .max(Duration::from_secs(1))
                .min(poll_interval)
        } else {
            poll_interval
        };

        drop(service);
        if !sleep_model_catalog_interruptible(next_sleep, wake_seq, &shutdown, &wake, &weak) {
            break;
        }
    }
}

fn sanitize_etag_header(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MODEL_CATALOG_MAX_ETAG_BYTES
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    reqwest::header::HeaderValue::from_str(trimmed)
        .ok()
        .map(|_| trimmed.to_owned())
}

pub(crate) fn utc_iso_from_unix_secs(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn today_utc_ymd() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    utc_iso_from_unix_secs(secs)
}

fn model_catalog_remaining(
    deadline: Instant,
    timeout_secs: u64,
) -> Result<Duration, ModelCatalogSyncError> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| {
            ModelCatalogSyncError::Failed(format!("拉取公开模型目录超过 {timeout_secs} 秒超时"))
        })
}

/// 构造公开模型目录同步专用的 DNS 固定、禁代理、禁重定向异步客户端：
/// - 生产（`allow_loopback = false`）：仅允许公网 `https://` 目标，DNS 解析全部地址须为公网单播 IP 并通过 `resolve_to_addrs` 锁定；
/// - 测试（`allow_loopback = true`，仅 `#[cfg(test)]` 可达）：仅允许本机回环模拟服务端，绝不触及外网。
async fn build_model_catalog_pinned_client(
    raw_url: &str,
    deadline: Instant,
    timeout_secs: u64,
    allow_loopback: bool,
) -> Result<(reqwest::Client, reqwest::Url), ModelCatalogSyncError> {
    let parsed = reqwest::Url::parse(raw_url.trim())
        .map_err(|_| ModelCatalogSyncError::Failed("同步地址格式无效".into()))?;
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.fragment().is_some() {
        return Err(ModelCatalogSyncError::Failed(
            "同步地址不允许包含账号密码或片段".into(),
        ));
    }

    if allow_loopback {
        if !matches!(parsed.scheme(), "http" | "https")
            || !parsed.host_str().is_some_and(is_loopback_host)
        {
            return Err(ModelCatalogSyncError::Failed(
                "测试同步地址仅允许指向本机回环服务".into(),
            ));
        }
    } else {
        if parsed.scheme() != "https" {
            return Err(ModelCatalogSyncError::Failed(
                "公开模型目录仅允许通过 HTTPS 访问".into(),
            ));
        }
        match parsed.host() {
            Some(url::Host::Ipv4(v4)) => {
                if !is_public_ip(IpAddr::V4(v4)) {
                    return Err(ModelCatalogSyncError::Failed(
                        "公开模型目录禁止指向非公网 IP 地址".into(),
                    ));
                }
            }
            Some(url::Host::Ipv6(v6)) => {
                if !is_public_ip(IpAddr::V6(v6)) {
                    return Err(ModelCatalogSyncError::Failed(
                        "公开模型目录禁止指向非公网 IP 地址".into(),
                    ));
                }
            }
            Some(url::Host::Domain(domain)) => {
                let lower = domain.to_ascii_lowercase();
                if lower.is_empty() || is_loopback_host(&lower) || lower.ends_with(".localhost") {
                    return Err(ModelCatalogSyncError::Failed(
                        "公开模型目录禁止指向本机回环主机".into(),
                    ));
                }
            }
            None => {
                return Err(ModelCatalogSyncError::Failed("同步地址缺少主机名".into()));
            }
        }
    }

    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| ModelCatalogSyncError::Failed("同步地址缺少有效端口".into()))?;
    let addresses: Vec<SocketAddr> = if let Some(domain) = parsed.domain() {
        let rem = model_catalog_remaining(deadline, timeout_secs)?;
        tokio::time::timeout(rem, tokio::net::lookup_host((domain, port)))
            .await
            .map_err(|_| {
                ModelCatalogSyncError::Failed(format!("解析公开目录域名超时（{timeout_secs} 秒）"))
            })?
            .map_err(|_| ModelCatalogSyncError::Failed("无法解析公开目录域名".into()))?
            .collect()
    } else if let Some(host) = parsed.host_str() {
        let ip_str = host.trim_start_matches('[').trim_end_matches(']');
        let ip: IpAddr = ip_str
            .parse()
            .map_err(|_| ModelCatalogSyncError::Failed("同步地址主机格式无效".into()))?;
        vec![SocketAddr::new(ip, port)]
    } else {
        return Err(ModelCatalogSyncError::Failed("同步地址缺少主机名".into()));
    };

    if !allowed_resolved_addresses(&addresses, allow_loopback) {
        return Err(ModelCatalogSyncError::Failed(
            "公开模型目录域名解析到不允许的地址，已拦截".into(),
        ));
    }

    let rem = model_catalog_remaining(deadline, timeout_secs)?;
    let mut builder = async_client_builder(HttpClientOptions {
        connect_timeout: rem.min(Duration::from_secs(10)),
        no_proxy: true,
        disable_retries: true,
    })
    .timeout(rem);
    if let Some(domain) = parsed.domain() {
        builder = builder.resolve_to_addrs(domain, &addresses);
    }
    let client = builder
        .build()
        .map_err(|_| ModelCatalogSyncError::Failed("无法创建网络客户端".into()))?;
    Ok((client, parsed))
}

enum FetchedCatalogResponse {
    NotModified {
        etag: Option<String>,
    },
    Body {
        bytes: Vec<u8>,
        etag: Option<String>,
    },
}

/// 生产统一流式公开模型目录同步器：强制公网 HTTPS（`allow_loopback = false`）、DNS 固定、禁代理、禁重定向、
/// 零密钥/零模型名、支持 ETag 304 与边读边限流 ≤ 16 MiB。
pub(crate) async fn sync_public_model_catalog_from_url(
    runtime_root: &Path,
    url: &str,
    shutdown: Arc<AtomicBool>,
    disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<ModelCatalogSyncOutcome, ModelCatalogSyncError> {
    sync_public_model_catalog_inner(runtime_root, url, shutdown, disconnect_rx, false, None).await
}

async fn sync_public_model_catalog_inner(
    runtime_root: &Path,
    url: &str,
    shutdown: Arc<AtomicBool>,
    disconnect_rx: Option<tokio::sync::watch::Receiver<bool>>,
    allow_loopback: bool,
    generated_at_override: Option<&str>,
) -> Result<ModelCatalogSyncOutcome, ModelCatalogSyncError> {
    let cached_etag = read_cached_model_catalog(runtime_root)
        .and_then(|env| env.etag)
        .and_then(|tag| sanitize_etag_header(&tag));

    let timeout_secs = MODEL_CATALOG_SYNC_TIMEOUT.as_secs().max(1);
    let deadline = Instant::now() + MODEL_CATALOG_SYNC_TIMEOUT;
    let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let disconnect_after = disconnect_rx.clone();
    let shutdown_after = Arc::clone(&shutdown);

    let fetched = crate::draw_ai_cloud::async_upstream::run_cancellable(
        cancel_rx,
        disconnect_rx,
        shutdown,
        async move {
            let res: Result<FetchedCatalogResponse, ModelCatalogSyncError> = async {
                let (client, parsed_url) =
                    build_model_catalog_pinned_client(url, deadline, timeout_secs, allow_loopback)
                        .await?;
                let mut req = client
                    .get(parsed_url.as_str())
                    .header(reqwest::header::ACCEPT, "application/json");
                if let Some(ref etag) = cached_etag {
                    req = req.header(reqwest::header::IF_NONE_MATCH, etag);
                }

                let rem = model_catalog_remaining(deadline, timeout_secs)?;
                let mut resp = tokio::time::timeout(rem, req.send())
                    .await
                    .map_err(|_| {
                        ModelCatalogSyncError::Failed(format!(
                            "连接公开模型目录超时（{timeout_secs} 秒）"
                        ))
                    })?
                    .map_err(|err| {
                        if err.is_timeout() {
                            ModelCatalogSyncError::Failed(format!(
                                "连接公开模型目录超时（{timeout_secs} 秒）"
                            ))
                        } else if err.is_connect() {
                            ModelCatalogSyncError::Failed(
                                "无法连接公开模型目录服务，请检查网络".into(),
                            )
                        } else {
                            ModelCatalogSyncError::Failed(
                                "拉取公开模型目录失败（网络或 TLS 校验异常）".into(),
                            )
                        }
                    })?;

                let status = resp.status();
                let resp_etag = resp
                    .headers()
                    .get(reqwest::header::ETAG)
                    .and_then(|v| v.to_str().ok())
                    .and_then(sanitize_etag_header);

                if status == reqwest::StatusCode::NOT_MODIFIED {
                    return Ok(FetchedCatalogResponse::NotModified { etag: resp_etag });
                }
                if status.is_redirection() {
                    return Err(ModelCatalogSyncError::Failed(
                        "公开模型目录返回重定向，按安全规则不跟随".into(),
                    ));
                }
                if status != reqwest::StatusCode::OK {
                    return Err(ModelCatalogSyncError::Failed(format!(
                        "公开模型目录服务返回 HTTP {}",
                        status.as_u16()
                    )));
                }

                if resp
                    .content_length()
                    .is_some_and(|len| len > MODEL_CATALOG_MAX_DOWNLOAD_BYTES as u64)
                {
                    return Err(ModelCatalogSyncError::Failed(
                        "公开模型目录响应超过 16 MiB 上限，已拒收".into(),
                    ));
                }

                let prealloc = resp
                    .content_length()
                    .and_then(|len| usize::try_from(len).ok())
                    .map(|len| len.min(256 * 1024))
                    .unwrap_or(0);
                let mut body = Vec::with_capacity(prealloc);
                loop {
                    let rem_chunk = model_catalog_remaining(deadline, timeout_secs)?;
                    let next = tokio::time::timeout(rem_chunk, resp.chunk())
                        .await
                        .map_err(|_| {
                            ModelCatalogSyncError::Failed(format!(
                                "下载公开模型目录超时（{timeout_secs} 秒）"
                            ))
                        })?
                        .map_err(|_| {
                            ModelCatalogSyncError::Failed("读取公开模型目录响应失败".into())
                        })?;
                    let Some(chunk) = next else {
                        break;
                    };
                    if body.len().saturating_add(chunk.len()) > MODEL_CATALOG_MAX_DOWNLOAD_BYTES {
                        drop(body);
                        drop(resp);
                        return Err(ModelCatalogSyncError::Failed(
                            "公开模型目录响应超过 16 MiB 上限，已中止下载".into(),
                        ));
                    }
                    body.extend_from_slice(&chunk);
                }

                Ok(FetchedCatalogResponse::Body {
                    bytes: body,
                    etag: resp_etag,
                })
            }
            .await;
            Ok(res)
        },
    )
    .await;

    let fetched = match fetched {
        Ok(Ok(payload)) => payload,
        Ok(Err(err)) => return Err(err),
        Err(_) => return Err(ModelCatalogSyncError::Cancelled),
    };

    if shutdown_after.load(Ordering::Acquire)
        || disconnect_after.as_ref().is_some_and(|rx| *rx.borrow())
    {
        return Err(ModelCatalogSyncError::Cancelled);
    }

    match fetched {
        FetchedCatalogResponse::NotModified { etag } => {
            touch_model_catalog_last_checked(runtime_root, now_ms(), etag).map_err(|err| {
                ModelCatalogSyncError::Failed(format!("更新目录检查时间失败：{err}"))
            })?;
            Ok(ModelCatalogSyncOutcome::NotModified)
        }
        FetchedCatalogResponse::Body { bytes, etag } => {
            let text = String::from_utf8(bytes).map_err(|_| {
                ModelCatalogSyncError::Failed("公开模型目录响应不是有效 UTF-8 文本".into())
            })?;
            let generated_at = generated_at_override
                .map(str::to_owned)
                .unwrap_or_else(today_utc_ymd);
            let snapshot =
                moss_ai_protocol::model_catalog::parse_models_dev_api_json(&text, &generated_at)
                    .map_err(|_| {
                        ModelCatalogSyncError::Failed("公开模型目录格式无效或未包含有效模型".into())
                    })?;
            let activated = save_cached_model_catalog(runtime_root, etag, now_ms(), snapshot)
                .map_err(ModelCatalogSyncError::Failed)?;
            Ok(if activated {
                ModelCatalogSyncOutcome::Updated
            } else {
                ModelCatalogSyncOutcome::KeptBuiltinNewer
            })
        }
    }
}

fn parse_compat_list(val: &Value, magpie_image_kind: bool) -> Vec<ProviderModelEntry> {
    let items = val
        .get("data")
        .or_else(|| val.get("models"))
        .and_then(Value::as_array);
    let Some(items) = items else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| parse_compat_model_entry(item, magpie_image_kind))
        .collect()
}

fn parse_gemini_models_page(val: &Value) -> Vec<ProviderModelEntry> {
    let Some(items) = val.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(raw_name) = item.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Ok(clean_id) = moss_ai_protocol::registry::validate_gemini_model_id(raw_name) else {
            continue;
        };
        let inferred = moss_ai_protocol::capability::infer_from_model_id(clean_id);
        let mut endpoints = inferred.endpoints;
        if !endpoints
            .contains(&moss_ai_protocol::capability::ModelEndpointKind::GeminiGenerateContent)
        {
            endpoints.push(moss_ai_protocol::capability::ModelEndpointKind::GeminiGenerateContent);
        }
        let display_name = item
            .get("displayName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        out.push(ProviderModelEntry {
            id: clean_id.to_owned(),
            display_name,
            source: moss_ai_protocol::capability::ProviderModelSource::Upstream,
            detected_capabilities: inferred.capabilities,
            supported_endpoints: endpoints,
            provenance: inferred.provenance,
            capability_overrides: None,
        });
    }
    out
}

fn is_voice_model_slot(slot: ModelSlotKind) -> bool {
    matches!(
        slot,
        ModelSlotKind::VoiceLlm
            | ModelSlotKind::VoiceVision
            | ModelSlotKind::VoiceAsr
            | ModelSlotKind::VoiceTts
    )
}

fn voice_probe_unavailable() -> Vec<u8> {
    http_json(
        503,
        failure(
            "当前运行模式未挂载语音测试模块",
            Some(json!({"error_code": "voice_probe_unavailable"})),
        ),
    )
}

fn voice_probe_cancelled_error() -> laser_contracts::draw_ai::DrawAiError {
    laser_contracts::draw_ai::DrawAiError::new(
        laser_contracts::draw_ai::DrawAiErrorCode::DrawAiCancelled,
        "模型测试已取消",
    )
}

fn voice_probe_error_to_failure(err: VoiceSlotProbeError) -> SlotProbeFailure {
    if err.cancelled {
        SlotProbeFailure::Probe(voice_probe_cancelled_error())
    } else {
        SlotProbeFailure::Upstream {
            http_status: err.http_status,
            category: err.category,
            message: err.message,
        }
    }
}

fn draw_ai_error_to_category(
    code: laser_contracts::draw_ai::DrawAiErrorCode,
) -> SlotProbeErrorCategory {
    use laser_contracts::draw_ai::DrawAiErrorCode;
    match code {
        DrawAiErrorCode::InvalidSettings
        | DrawAiErrorCode::DrawAiDisabled
        | DrawAiErrorCode::DrawAiNotConfigured
        | DrawAiErrorCode::DrawAiTargetChanged => SlotProbeErrorCategory::Setting,
        DrawAiErrorCode::InvalidRequest | DrawAiErrorCode::PromptTooLong => {
            SlotProbeErrorCategory::InvalidRequest
        }
        DrawAiErrorCode::ImageTooLarge => SlotProbeErrorCategory::InvalidRequest,
        DrawAiErrorCode::DrawAiUpstreamTimeout => SlotProbeErrorCategory::Timeout,
        DrawAiErrorCode::DrawAiInvalidOutput => SlotProbeErrorCategory::Application,
        DrawAiErrorCode::DrawAiUpstreamFailed
        | DrawAiErrorCode::DrawAiBusy
        | DrawAiErrorCode::DrawAiCancelled => SlotProbeErrorCategory::Unknown,
    }
}

fn http_bytes_to_trusted_reject(raw: Vec<u8>) -> TrustedSlotTestReject {
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text.as_ref(), ""));
    let http_status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(500);
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let code = parsed
        .pointer("/detail/error_code")
        .or_else(|| parsed.get("error_code"))
        .and_then(Value::as_str)
        .unwrap_or("slot_unavailable")
        .to_owned();
    let message = parsed
        .get("error")
        .or_else(|| parsed.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("模型测试前置校验未通过")
        .to_owned();
    TrustedSlotTestReject {
        http_status,
        code,
        message,
        retryable: matches!(http_status, 429 | 503),
    }
}

fn build_trusted_slot_test_ok(
    slot: ModelSlotKind,
    provider_id: String,
    provider_name: String,
    model_id: String,
    hit: SlotProbeHit,
    elapsed_ms: u64,
) -> TrustedSlotTestReport {
    let (protocol, http_status, warning, stages) = match hit {
        SlotProbeHit::Text {
            protocol,
            http_status,
            class: crate::draw_ai_cloud::text::TextProbeClass::Content,
        } => (protocol, Some(http_status), None, None),
        SlotProbeHit::Text {
            protocol,
            http_status,
            class: crate::draw_ai_cloud::text::TextProbeClass::ReasoningOnly,
        } => (
            protocol,
            Some(http_status),
            Some("通了，但思考占满输出（日常建议换轻量非思考模型）".to_owned()),
            None,
        ),
        SlotProbeHit::Decision {
            protocol,
            http_status,
            voice: false,
        } => (protocol, Some(http_status), None, None),
        SlotProbeHit::Decision {
            protocol,
            http_status,
            voice: true,
        } => {
            let warning = (elapsed_ms > 750).then(|| {
                format!(
                    "模型可用，但本次耗时 {:.2} 秒，语音筛选默认只等 0.75 秒，可能经常被跳过",
                    elapsed_ms as f64 / 1000.0
                )
            });
            (protocol, Some(http_status), warning, None)
        }
        SlotProbeHit::Image {
            protocol,
            http_status,
            in_catalog,
            in_builtin_preset,
            list_incomplete,
        } => {
            let warning = if in_catalog {
                None
            } else if list_incomplete {
                Some(IMAGE_CATALOG_UNCONFIRMED.to_owned())
            } else if in_builtin_preset {
                Some(IMAGE_PRESET_WARNING.to_owned())
            } else {
                Some("未在远端模型列表中找到该模型，可在画板直接生成验证".to_owned())
            };
            (protocol, Some(http_status), warning, None)
        }
        SlotProbeHit::Voice {
            protocol,
            http_status,
            warning,
            stages,
            ..
        } => (protocol, http_status, warning, stages),
    };
    TrustedSlotTestReport {
        ok: true,
        slot,
        provider_id,
        provider_name,
        model_id,
        protocol,
        elapsed_ms,
        stages,
        http_status,
        warning,
        error: None,
    }
}

fn voice_probe_cancelled(
    cancel_rx: &tokio::sync::watch::Receiver<bool>,
    disconnect_rx: &Option<tokio::sync::watch::Receiver<bool>>,
    shutdown: &AtomicBool,
) -> bool {
    *cancel_rx.borrow()
        || disconnect_rx.as_ref().is_some_and(|rx| *rx.borrow())
        || shutdown.load(Ordering::Acquire)
}

fn is_probe_cancelled(err: &SlotProbeFailure) -> bool {
    matches!(
        err,
        SlotProbeFailure::Probe(probe)
            if probe.code == laser_contracts::draw_ai::DrawAiErrorCode::DrawAiCancelled
    )
}

fn parse_voice_probe_extras(
    slot: ModelSlotKind,
    protocol: ProviderProtocolFamily,
    model_id: &str,
    extras: Option<Value>,
) -> Result<SlotExtras, Vec<u8>> {
    let parsed = match extras {
        None => SlotExtras::default(),
        Some(value) => serde_json::from_value::<SlotExtras>(value).map_err(|err| {
            http_json(
                400,
                failure(
                    format!("extras 不合法：{err}"),
                    Some(json!({"error_code": "invalid_input"})),
                ),
            )
        })?,
    };
    if let Err(msg) = moss_ai_protocol::registry::validate_slot_prompt_text(
        slot,
        protocol,
        parsed.prompt_text.as_deref(),
    ) {
        return Err(http_json(
            400,
            failure(msg, Some(json!({"error_code": "invalid_input"}))),
        ));
    }
    if slot == ModelSlotKind::VoiceTts
        && let Err(msg) = validate_voice_tts_probe_extras(protocol, model_id, &parsed)
    {
        return Err(http_json(
            400,
            failure(msg, Some(json!({"error_code": "invalid_input"}))),
        ));
    }
    Ok(parsed)
}

fn validate_voice_tts_probe_extras(
    protocol: ProviderProtocolFamily,
    model_id: &str,
    extras: &SlotExtras,
) -> Result<(), String> {
    if let Some(speed) = extras.speed
        && (!speed.is_finite() || !(0.5..=2.0).contains(&speed))
    {
        return Err("语速必须在 0.5 到 2.0 之间".into());
    }
    let voice = extras.voice.as_deref().map(str::trim).unwrap_or("");
    let indextts = model_id.trim().eq_ignore_ascii_case("indextts");
    match protocol {
        ProviderProtocolFamily::DoubaoWs if voice.is_empty() => Err("豆包合成需要填写音色".into()),
        ProviderProtocolFamily::GptSovits if voice.is_empty() => Err(if indextts {
            "IndexTTS 需填写参考音频（或 default）".into()
        } else {
            "GPT-SoVITS 需填写服务端参考 .wav 路径".into()
        }),
        ProviderProtocolFamily::GptSovits if !indextts && voice.eq_ignore_ascii_case("default") => {
            Err("GPT-SoVITS 不支持填 default，请填写服务端上的真实参考 .wav 路径".into())
        }
        ProviderProtocolFamily::EdgeTts
            if !voice.is_empty()
                && (voice.len() > 64
                    || !voice
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))) =>
        {
            Err("微软 Edge 音色名称格式不正确".into())
        }
        _ => Ok(()),
    }
}

fn validate_probe_audio_url(slot: ModelSlotKind, url: Option<&str>) -> Result<(), String> {
    let Some(url) = url else {
        return Ok(());
    };
    if slot != ModelSlotKind::VoiceTts {
        return Err("只有朗读测试可以返回试听音频".into());
    }
    let payload = url.strip_prefix("data:audio/wav;base64,");
    if payload.is_none_or(|payload| payload.is_empty()) || url.len() > MAX_AUDIO_DATA_URL_BYTES {
        return Err("试听音频无效或超过 2 MiB".into());
    }
    Ok(())
}

fn slot_probe_budget(slot: ModelSlotKind, protocol: ProviderProtocolFamily) -> Duration {
    if slot == ModelSlotKind::DrawImage {
        Duration::from_secs(10)
    } else if protocol == ProviderProtocolFamily::LocalGateway
        || (slot == ModelSlotKind::VoiceTts && protocol == ProviderProtocolFamily::GptSovits)
    {
        Duration::from_secs(30)
    } else {
        Duration::from_secs(20)
    }
}

fn loopback_base(url: &str) -> bool {
    reqwest::Url::parse(url.trim())
        .ok()
        .and_then(|parsed| parsed.host_str().map(is_loopback_host))
        .unwrap_or(false)
}

fn slot_outbound_url(
    slot: ModelSlotKind,
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: &str,
    model_id: &str,
) -> Result<String, String> {
    match slot {
        ModelSlotKind::DrawText => {
            crate::draw_ai_cloud::text::draw_text_probe_request_url(protocol, base_url, model_id)
        }
        ModelSlotKind::DrawImage => image_catalog_url(protocol, gateway_preset, base_url),
        ModelSlotKind::VoiceJev | ModelSlotKind::LaserFeedback => {
            moss_ai_protocol::catalog::resolve_slot_effective_url(
                slot, protocol, base_url, model_id,
            )
        }
        ModelSlotKind::VoiceLlm
        | ModelSlotKind::VoiceVision
        | ModelSlotKind::VoiceAsr
        | ModelSlotKind::VoiceTts => moss_ai_protocol::catalog::resolve_slot_effective_url(
            slot, protocol, base_url, model_id,
        ),
    }
}

/// 生图测模型的主列表地址。Gemini 不带 `pageSize=1`（检查时另按 `nextPageToken` 翻页）。
/// OpenRouter 主列表是 `/images/models`；密钥是否有效由检查流程先打 `/key`，不靠这份列表。
fn image_catalog_url(
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: &str,
) -> Result<String, String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    match protocol {
        ProviderProtocolFamily::GeminiNative => {
            let root = provider_models_base(protocol, trimmed);
            Ok(format!("{root}/v1beta/models"))
        }
        ProviderProtocolFamily::LocalGateway
            if gateway_preset == Some(LocalGatewayPreset::Ollama) =>
        {
            let root = trimmed
                .strip_suffix("/v1")
                .unwrap_or(trimmed)
                .trim_end_matches('/');
            Ok(format!("{root}/api/tags"))
        }
        ProviderProtocolFamily::OpenRouter => Ok(format!(
            "{}/images/models",
            provider_models_base(protocol, trimmed)
        )),
        ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::DashScope
        | ProviderProtocolFamily::LocalGateway => Ok(format!(
            "{}/models",
            provider_models_base(protocol, trimmed)
        )),
        ProviderProtocolFamily::TypeSafe
        | ProviderProtocolFamily::DoubaoWs
        | ProviderProtocolFamily::EdgeTts
        | ProviderProtocolFamily::GptSovits
        | ProviderProtocolFamily::Deepgram
        | ProviderProtocolFamily::FishAudio
        | ProviderProtocolFamily::ElevenLabs
        | ProviderProtocolFamily::AssemblyAi => Err("当前协议不支持生图模型列表检查".into()),
    }
}

fn draw_text_probe_target(
    loaded: &LoadedSlotProbe,
    model_id: &str,
    fresh: RefreshedSlotSecret,
    timeout_secs: u64,
    #[cfg(test)] poll_override: Option<u64>,
) -> crate::draw_ai_cloud::async_upstream::AsyncDrawTarget {
    let fingerprint =
        moss_ai_protocol::dialect::credential_fingerprint(fresh.api_key.as_deref().unwrap_or(""));
    crate::draw_ai_cloud::async_upstream::AsyncDrawTarget {
        protocol: loaded.protocol,
        base_url: loaded.base_url.clone(),
        api_key: fresh.api_key,
        strict_local_gateway: loaded.strict_local_gateway,
        model: model_id.to_owned(),
        image_dialect: moss_ai_protocol::registry::ImageApiDialect::Auto,
        model_prefers_chat_image: false,
        credential_fingerprint: fingerprint,
        verified_scope: Some(fresh.binding_scope),
        forbid_ports: fresh.forbid_ports,
        timeout_secs,
        #[cfg(test)]
        poll_interval_override_ms: poll_override,
    }
}

fn check_probe_revision(
    db: &laser_runtime::RuntimeDb,
    expected: Option<u64>,
) -> Result<(), Vec<u8>> {
    if let Some(expected) = expected {
        let current_revision = read_registry_snapshot(db)
            .map_err(|err| registry_error_json(&err))?
            .registry_revision;
        if current_revision != expected {
            return Err(registry_error_json(
                &ProviderRegistryError::RevisionConflict { current_revision },
            ));
        }
    }
    Ok(())
}

fn voice_jev_probe_payload(model: &str) -> Value {
    json!({
        "model": model,
        "state": {"text": "ping"},
        "questions": {
            "is_test": {
                "type": "noul",
                "instructions": "Is this a test?"
            }
        }
    })
}

fn validate_voice_jev_probe(value: &Value) -> Result<(), String> {
    if moss_ai_protocol::dialect::has_embedded_upstream_error(value) {
        return Err("模型服务返回了错误信息".into());
    }
    let answer = &value["answers"]["is_test"];
    if answer.get("type").and_then(Value::as_str) != Some("noul") {
        return Err("语音筛选响应缺少有效的 noul 答案".into());
    }
    let noul = answer.get("noul").and_then(Value::as_f64);
    if !noul.is_some_and(|n| n.is_finite() && (0.0..=1.0).contains(&n)) {
        return Err("语音筛选响应的 noul 概率不在 0 到 1 之间".into());
    }
    Ok(())
}

fn slot_upstream_error(
    status: Option<u16>,
    detail: String,
) -> laser_contracts::draw_ai::DrawAiError {
    let message = match status {
        // 2xx 上的「响应过大 / 不是 JSON」必须保留原文，不能改写成笼统的 HTTP 错误。
        Some(code) if (200..=299).contains(&code) => detail,
        Some(code) => crate::draw_ai_cloud::upstream_status_message(code),
        None => detail,
    };
    laser_contracts::draw_ai::DrawAiError::new(
        laser_contracts::draw_ai::DrawAiErrorCode::DrawAiUpstreamFailed,
        message,
    )
}

fn slot_test_failed(message: impl Into<String>) -> Vec<u8> {
    slot_test_failed_with_status(message, None)
}

fn slot_test_failed_with_status(message: impl Into<String>, http_status: Option<u16>) -> Vec<u8> {
    let mut detail = json!({"error_code": "slot_test_failed"});
    if let Some(code) = http_status {
        detail["http_status"] = json!(code);
    }
    http_json(502, failure(message, Some(detail)))
}

fn render_slot_probe(
    slot: ModelSlotKind,
    provider_id: &str,
    model_id: &str,
    hit: SlotProbeHit,
    elapsed_ms: u64,
) -> Vec<u8> {
    let mut builtin_preset = false;
    let mut audio_data_url = None;
    let mut voice_message: Option<String> = None;
    let (protocol, mode, http_status, message, warning, in_catalog) = match hit {
        SlotProbeHit::Text {
            protocol,
            http_status,
            class: crate::draw_ai_cloud::text::TextProbeClass::Content,
        } => (protocol, "model_probe", http_status, "模型可用", None, None),
        SlotProbeHit::Text {
            protocol,
            http_status,
            class: crate::draw_ai_cloud::text::TextProbeClass::ReasoningOnly,
        } => (
            protocol,
            "model_probe",
            http_status,
            "模型可用，但思考占满输出",
            Some("通了，但思考占满输出（日常建议换轻量非思考模型）".to_owned()),
            None,
        ),
        SlotProbeHit::Decision {
            protocol,
            http_status,
            voice: false,
        } => (protocol, "model_probe", http_status, "模型可用", None, None),
        SlotProbeHit::Decision {
            protocol,
            http_status,
            voice: true,
        } => {
            let warning = (elapsed_ms > 750).then(|| {
                format!(
                    "模型可用，但本次耗时 {:.2} 秒，语音筛选默认只等 0.75 秒，可能经常被跳过",
                    elapsed_ms as f64 / 1000.0
                )
            });
            (
                protocol,
                "model_probe",
                http_status,
                "模型可用",
                warning,
                None,
            )
        }
        SlotProbeHit::Image {
            protocol,
            http_status,
            in_catalog,
            in_builtin_preset,
            list_incomplete,
        } => {
            builtin_preset = in_builtin_preset;
            let message = if in_catalog {
                "账号检查通过，所选模型在可用列表中（生图不自动出测试图，避免产生费用）"
            } else if in_builtin_preset {
                "账号检查通过"
            } else {
                "账号检查通过（生图不自动出测试图，避免产生费用）"
            };
            let warning = if in_catalog {
                None
            } else if list_incomplete {
                Some(IMAGE_CATALOG_UNCONFIRMED.to_owned())
            } else if in_builtin_preset {
                Some(IMAGE_PRESET_WARNING.to_owned())
            } else {
                Some("未在远端模型列表中找到该模型，可在画板直接生成验证".to_owned())
            };
            (
                protocol,
                "account_only",
                http_status,
                message,
                warning,
                Some(in_catalog),
            )
        }
        SlotProbeHit::Voice {
            protocol,
            http_status,
            message,
            warning,
            audio_data_url: audio,
            ..
        } => {
            audio_data_url = audio;
            voice_message = Some(if message.trim().is_empty() {
                "模型可用".to_owned()
            } else {
                message
            });
            (
                protocol,
                "model_probe",
                http_status.unwrap_or(200),
                "模型可用",
                warning,
                None,
            )
        }
    };
    let mut body = json!({
        "ok": true,
        "slot": slot.as_str(),
        "provider_id": provider_id,
        "model_id": model_id,
        "mode": mode,
        "protocol": protocol.as_str(),
        "http_status": http_status,
        "elapsed_ms": elapsed_ms,
        "message": voice_message.as_deref().unwrap_or(message),
        "warning": warning,
    });
    if let Some(flag) = in_catalog {
        body["in_catalog"] = json!(flag);
    }
    if builtin_preset {
        body["in_builtin_preset"] = json!(true);
    }
    if let Some(url) = audio_data_url {
        body["audio_data_url"] = json!(url);
    }
    http_json(200, success(body))
}

fn collect_remote_model_ids(value: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_item = |item: &Value| {
        if let Some(text) = item.as_str() {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_owned());
            }
            return;
        }
        for key in ["id", "name", "model"] {
            if let Some(text) = item.get(key).and_then(Value::as_str) {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_owned());
                }
            }
        }
    };
    if let Some(items) = value.as_array() {
        for item in items {
            push_item(item);
        }
    }
    for key in ["data", "models"] {
        if let Some(items) = value.get(key).and_then(Value::as_array) {
            for item in items {
                push_item(item);
            }
        }
    }
    out
}

fn model_is_listed<'a>(model: &str, ids: impl IntoIterator<Item = &'a str>) -> bool {
    let model = model.trim();
    ids.into_iter().any(|candidate| {
        let candidate = candidate.trim();
        candidate == model || candidate.strip_prefix("models/") == Some(model)
    })
}

fn preset_model_ids(vendor_id: Option<&str>) -> Vec<&str> {
    vendor_id
        .and_then(moss_ai_protocol::catalog::find_vendor)
        .map(|vendor| vendor.static_models.iter().map(|spec| spec.id).collect())
        .unwrap_or_default()
}

/// 直接单测用的 7 分类探针。`/api/jev/test` 与激光反馈槽位各自发同一份题，不经过这里。
#[cfg(test)]
pub(crate) async fn probe_typesafe_systemone_async(
    client: &reqwest::Client,
    effective_url: &str,
    auth_scheme: moss_ai_protocol::registry::AuthHeaderScheme,
    api_key: Option<&str>,
    model: &str,
    deadline: Instant,
    timeout_secs: u64,
) -> Result<(u16, Value), (Option<u16>, String)> {
    let payload = crate::feedback::jev_test_probe_payload(model);
    let (status, val) = crate::draw_ai_cloud::async_upstream::async_probe_post_json_with_client(
        client,
        effective_url,
        auth_scheme,
        api_key,
        &payload,
        deadline,
        timeout_secs,
        MAX_SMALL_PROBE_BYTES,
    )
    .await?;
    crate::feedback::validate_jev_test_probe_response(&val).map_err(|_| {
        (
            Some(status),
            "TypeSafe System One 响应缺少有效的决策答案结构".to_owned(),
        )
    })?;
    Ok((status, val))
}

fn map_static_capability(cap: &str) -> Option<moss_ai_protocol::capability::ModelCapability> {
    use moss_ai_protocol::capability::ModelCapability;
    match cap {
        "chat" => Some(ModelCapability::Chat),
        "tool_use" => Some(ModelCapability::ToolUse),
        "vision" => Some(ModelCapability::Vision),
        "image_gen" => Some(ModelCapability::ImageGen),
        "image_edit" => Some(ModelCapability::ImageEdit),
        "reasoning" => Some(ModelCapability::Reasoning),
        "tts" => Some(ModelCapability::Tts),
        "asr" => Some(ModelCapability::Asr),
        _ => None,
    }
}

/// 从 Rank 0 静态目录读取离线预设，供专用语音协议和 TypeSafe 列表不可用时使用。
fn catalog_static_model_entries(vendor_id: &str) -> Vec<ProviderModelEntry> {
    let Some(vendor) = moss_ai_protocol::catalog::find_vendor(vendor_id) else {
        return Vec::new();
    };
    vendor
        .static_models
        .iter()
        .map(|spec| ProviderModelEntry {
            id: spec.id.to_owned(),
            display_name: Some(spec.label.to_owned()),
            source: moss_ai_protocol::capability::ProviderModelSource::Upstream,
            detected_capabilities: spec
                .capabilities
                .iter()
                .filter_map(|cap| map_static_capability(cap))
                .collect(),
            supported_endpoints: Vec::new(),
            provenance: moss_ai_protocol::capability::CapabilityProvenance::HeuristicRule,
            capability_overrides: None,
        })
        .collect()
}

fn typesafe_preset_model_entries() -> Vec<ProviderModelEntry> {
    catalog_static_model_entries("typesafe")
}

// Jev 只用于决策。即使上游声明了能力或端点，也不引入通用模型推断。
fn parse_typesafe_models(value: &Value) -> Vec<ProviderModelEntry> {
    use moss_ai_protocol::capability::{CapabilityProvenance, ProviderModelSource};

    let Some(items) = value.get("data").unwrap_or(value).as_array() else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    items
        .iter()
        .filter_map(|item| {
            let raw = item.get("id")?.as_str()?;
            let id = OfficialCloudJevOrigin::TypeSafe
                .validate_model(raw)
                .ok()?
                .into_string();
            if !seen.insert(id.clone()) {
                return None;
            }
            let display_name = ["display_name", "name"]
                .into_iter()
                .filter_map(|key| item.get(key)?.as_str().map(str::trim))
                .find(|name| {
                    !name.is_empty()
                        && name.chars().count() <= 80
                        && !name.chars().any(char::is_control)
                })
                .map(str::to_owned);
            Some(ProviderModelEntry {
                id,
                display_name,
                source: ProviderModelSource::Upstream,
                detected_capabilities: Vec::new(),
                supported_endpoints: Vec::new(),
                provenance: CapabilityProvenance::UpstreamMetadata,
                capability_overrides: None,
            })
        })
        .collect()
}

enum RefreshFetchError {
    Cancelled,
    Registry(ProviderRegistryError),
    Upstream(String),
}

async fn fetch_provider_models_async<F>(
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: &str,
    total_deadline: Instant,
    verify_hop: &F,
    #[cfg(test)] typesafe_test_origin: Option<&str>,
) -> Result<(Vec<ProviderModelEntry>, bool), RefreshFetchError>
where
    F: Fn(
        &str,
    )
        -> Result<laser_runtime::provider_registry::VerifiedOutboundTarget, RefreshFetchError>,
{
    use crate::draw_ai_cloud::async_upstream::{
        async_probe_get_with_client, async_probe_post_json_with_client, build_async_pinned_client,
    };

    let models_base = provider_models_base(protocol, base_url);
    let hop_deadline = |cap: Duration| -> Option<Instant> {
        let now = Instant::now();
        if now >= total_deadline {
            None
        } else {
            Some((now + cap).min(total_deadline))
        }
    };

    match protocol {
        ProviderProtocolFamily::TypeSafe => {
            let models_url = format!("{models_base}/models");
            let fallback = || Ok((typesafe_preset_model_entries(), true));
            let Some(deadline) = hop_deadline(PROBE_TIMEOUT) else {
                return fallback();
            };
            // 测试只替换传输源站，账本两次核验始终使用真实官方 URL。
            #[cfg(test)]
            let transport_url = {
                let origin = typesafe_test_origin.expect("TypeSafe 刷新测试必须提供回环服务");
                let mut url = reqwest::Url::parse(origin).unwrap();
                assert_eq!(url.host_str(), Some("127.0.0.1"));
                url.set_path(reqwest::Url::parse(&models_url).unwrap().path());
                url
            };
            #[cfg(not(test))]
            let transport_url = &models_url;
            let Ok(client) = build_async_pinned_client(
                transport_url.as_str(),
                deadline,
                PROBE_TIMEOUT.as_secs(),
                true,
            )
            .await
            else {
                return fallback();
            };
            let hop = verify_hop(&models_url)?;
            match async_probe_get_with_client(
                &client,
                transport_url.as_str(),
                hop.auth_header_scheme,
                hop.api_key(),
                deadline,
                PROBE_TIMEOUT.as_secs(),
                MAX_REFRESH_RESPONSE_BYTES,
            )
            .await
            {
                Ok((_, value)) => {
                    let models = parse_typesafe_models(&value);
                    if models.is_empty() {
                        fallback()
                    } else {
                        Ok((models, false))
                    }
                }
                Err((Some(401 | 403), detail)) => Err(RefreshFetchError::Upstream(format!(
                    "{detail}，请检查 TypeSafe API Key 和访问权限"
                ))),
                Err((Some(300..=499), detail)) => Err(RefreshFetchError::Upstream(detail)),
                Err(_) => fallback(),
            }
        }
        ProviderProtocolFamily::DoubaoWs => {
            let _ = verify_hop(base_url)?;
            Ok((catalog_static_model_entries("doubao"), false))
        }
        ProviderProtocolFamily::EdgeTts => {
            let _ = verify_hop(base_url)?;
            Ok((catalog_static_model_entries("edge_tts"), false))
        }
        ProviderProtocolFamily::GptSovits => {
            let _ = verify_hop(base_url)?;
            Ok((catalog_static_model_entries("gpt_sovits"), false))
        }
        ProviderProtocolFamily::Deepgram => {
            let _ = verify_hop(base_url)?;
            Ok((catalog_static_model_entries("deepgram"), false))
        }
        ProviderProtocolFamily::FishAudio => {
            let _ = verify_hop(base_url)?;
            Ok((catalog_static_model_entries("fish_audio"), false))
        }
        ProviderProtocolFamily::ElevenLabs => {
            let _ = verify_hop(base_url)?;
            Ok((catalog_static_model_entries("elevenlabs"), false))
        }
        ProviderProtocolFamily::AssemblyAi => {
            let _ = verify_hop(base_url)?;
            Ok((catalog_static_model_entries("assemblyai"), false))
        }
        ProviderProtocolFamily::OpenRouter => {
            let or_deadline = (Instant::now() + OPENROUTER_REFRESH_BUDGET).min(total_deadline);
            let main_url = format!("{models_base}/models");
            let client = build_async_pinned_client(&main_url, or_deadline, 8, true)
                .await
                .map_err(|e| RefreshFetchError::Upstream(e.message))?;
            // I7：完成 DNS 解析固定客户端后，紧邻发送再核验启用态、密钥代次与实时端口
            let hop1 = verify_hop(&main_url)?;
            let (_, val1) = async_probe_get_with_client(
                &client,
                &main_url,
                hop1.auth_header_scheme,
                hop1.api_key(),
                or_deadline,
                8,
                MAX_REFRESH_RESPONSE_BYTES,
            )
            .await
            .map_err(|(_, detail)| RefreshFetchError::Upstream(detail))?;

            // 共享 8 秒预算内再拉取 /images/models 融合生图/改图端点（固定客户端后紧邻发送复核）
            let mut partial = false;
            let val2 = if or_deadline
                .checked_duration_since(Instant::now())
                .is_some_and(|d| !d.is_zero())
            {
                let img_url = format!("{models_base}/images/models");
                if let Ok(c2) = build_async_pinned_client(&img_url, or_deadline, 8, true).await {
                    let hop2 = verify_hop(&img_url)?;
                    match async_probe_get_with_client(
                        &c2,
                        &img_url,
                        hop2.auth_header_scheme,
                        hop2.api_key(),
                        or_deadline,
                        8,
                        MAX_REFRESH_RESPONSE_BYTES,
                    )
                    .await
                    {
                        Ok((_, v2)) => Some(v2),
                        Err(_) => {
                            partial = true;
                            None
                        }
                    }
                } else {
                    partial = true;
                    None
                }
            } else {
                partial = true;
                None
            };
            let entries = parse_openrouter_models(Some(&val1), val2.as_ref());
            Ok((entries, partial))
        }
        ProviderProtocolFamily::LocalGateway
            if gateway_preset == Some(LocalGatewayPreset::Magpie) =>
        {
            let main_url = format!("{models_base}/models");
            let d1 = hop_deadline(PROBE_TIMEOUT).ok_or_else(|| {
                RefreshFetchError::Upstream("拉取 Magpie /models 列表超时".into())
            })?;
            let client = build_async_pinned_client(&main_url, d1, PROBE_TIMEOUT.as_secs(), true)
                .await
                .map_err(|e| RefreshFetchError::Upstream(e.message))?;
            let hop1 = verify_hop(&main_url)?;
            let (_, chat_val) = async_probe_get_with_client(
                &client,
                &main_url,
                hop1.auth_header_scheme,
                hop1.api_key(),
                d1,
                PROBE_TIMEOUT.as_secs(),
                MAX_REFRESH_RESPONSE_BYTES,
            )
            .await
            .map_err(|(_, detail)| RefreshFetchError::Upstream(detail))?;
            let mut entries = parse_compat_list(&chat_val, false);

            // 按 yetone/magpie 接入规范显式拉取 /models?kind=image，固定客户端后紧邻发送复核
            let img_url = format!("{models_base}/models?kind=image");
            if let Some(d2) = hop_deadline(PROBE_TIMEOUT)
                && let Ok(c2) =
                    build_async_pinned_client(&img_url, d2, PROBE_TIMEOUT.as_secs(), true).await
            {
                let hop2 = verify_hop(&img_url)?;
                if let Ok((_, img_val)) = async_probe_get_with_client(
                    &c2,
                    &img_url,
                    hop2.auth_header_scheme,
                    hop2.api_key(),
                    d2,
                    PROBE_TIMEOUT.as_secs(),
                    MAX_REFRESH_RESPONSE_BYTES,
                )
                .await
                {
                    for img_entry in parse_compat_list(&img_val, true) {
                        if let Some(existing) = entries.iter_mut().find(|e| e.id == img_entry.id) {
                            for cap in img_entry.detected_capabilities {
                                if !existing.detected_capabilities.contains(&cap) {
                                    existing.detected_capabilities.push(cap);
                                }
                            }
                            for ep in img_entry.supported_endpoints {
                                if !existing.supported_endpoints.contains(&ep) {
                                    existing.supported_endpoints.push(ep);
                                }
                            }
                            existing.provenance =
                                moss_ai_protocol::capability::CapabilityProvenance::UpstreamMetadata;
                        } else {
                            entries.push(img_entry);
                        }
                    }
                }
            }
            Ok((entries, false))
        }
        ProviderProtocolFamily::LocalGateway
            if gateway_preset == Some(LocalGatewayPreset::Ollama) =>
        {
            // 先查同源 /api/tags，失败回退 /v1/models（每次完成固定客户端后紧邻发送复核）
            let root = models_base
                .strip_suffix("/v1")
                .unwrap_or(&models_base)
                .trim_end_matches('/');
            let tags_url = format!("{root}/api/tags");
            let d_tags = hop_deadline(PROBE_TIMEOUT)
                .ok_or_else(|| RefreshFetchError::Upstream("拉取 Ollama 模型列表超时".into()))?;
            let client =
                build_async_pinned_client(&tags_url, d_tags, PROBE_TIMEOUT.as_secs(), true)
                    .await
                    .map_err(|e| RefreshFetchError::Upstream(e.message))?;
            let hop_tags = verify_hop(&tags_url)?;
            let mut entries = match async_probe_get_with_client(
                &client,
                &tags_url,
                hop_tags.auth_header_scheme,
                hop_tags.api_key(),
                d_tags,
                PROBE_TIMEOUT.as_secs(),
                MAX_REFRESH_RESPONSE_BYTES,
            )
            .await
            {
                Ok((_, val)) => {
                    let mut list = Vec::new();
                    if let Some(models) = val.get("models").and_then(Value::as_array) {
                        for item in models {
                            if let Some(name) = item
                                .get("name")
                                .or_else(|| item.get("model"))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                let inferred =
                                    moss_ai_protocol::capability::infer_from_model_id(name);
                                list.push(ProviderModelEntry {
                                    id: name.to_owned(),
                                    display_name: None,
                                    source:
                                        moss_ai_protocol::capability::ProviderModelSource::Upstream,
                                    detected_capabilities: inferred.capabilities,
                                    supported_endpoints: inferred.endpoints,
                                    provenance: inferred.provenance,
                                    capability_overrides: None,
                                });
                            }
                        }
                    }
                    list
                }
                Err(_) => {
                    let v1_url = format!("{models_base}/models");
                    let d_v1 = hop_deadline(PROBE_TIMEOUT).ok_or_else(|| {
                        RefreshFetchError::Upstream("拉取 Ollama 模型列表超时".into())
                    })?;
                    let c_v1 =
                        build_async_pinned_client(&v1_url, d_v1, PROBE_TIMEOUT.as_secs(), true)
                            .await
                            .map_err(|e| RefreshFetchError::Upstream(e.message))?;
                    let hop_v1 = verify_hop(&v1_url)?;
                    let (_, val) = async_probe_get_with_client(
                        &c_v1,
                        &v1_url,
                        hop_v1.auth_header_scheme,
                        hop_v1.api_key(),
                        d_v1,
                        PROBE_TIMEOUT.as_secs(),
                        MAX_REFRESH_RESPONSE_BYTES,
                    )
                    .await
                    .map_err(|(_, detail)| RefreshFetchError::Upstream(detail))?;
                    parse_compat_list(&val, false)
                }
            };

            // 3 秒预算（且受总截止时间约束）内有界调用同源 POST /api/show 读取原生 capabilities
            let show_deadline = (Instant::now() + OLLAMA_SHOW_BUDGET).min(total_deadline);
            let show_url = format!("{root}/api/show");
            for entry in entries.iter_mut().take(MAX_OLLAMA_SHOW_MODELS) {
                let Some(rem) = show_deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                if rem.is_zero() {
                    break;
                }
                if let Ok(c_show) = build_async_pinned_client(
                    &show_url,
                    show_deadline,
                    OLLAMA_SHOW_BUDGET.as_secs(),
                    true,
                )
                .await
                {
                    let hop_show = verify_hop(&show_url)?;
                    if let Ok((_, show_val)) = async_probe_post_json_with_client(
                        &c_show,
                        &show_url,
                        hop_show.auth_header_scheme,
                        hop_show.api_key(),
                        &json!({"model": entry.id}),
                        show_deadline,
                        OLLAMA_SHOW_BUDGET.as_secs(),
                        MAX_SMALL_PROBE_BYTES,
                    )
                    .await
                    {
                        *entry = parse_ollama_show_capabilities(&entry.id, &show_val);
                    }
                }
            }
            Ok((entries, false))
        }
        ProviderProtocolFamily::GeminiNative => {
            let mut all = Vec::new();
            let mut page_token: Option<String> = None;
            let mut partial = false;
            for page in 0..MAX_MODEL_PAGES {
                let Some(d) = hop_deadline(PROBE_TIMEOUT) else {
                    if page == 0 {
                        return Err(RefreshFetchError::Upstream(
                            "拉取 Gemini 模型列表超时".into(),
                        ));
                    }
                    partial = true;
                    break;
                };
                let url = match page_token.as_deref() {
                    Some(tok) => format!("{models_base}/v1beta/models?pageToken={tok}"),
                    None => format!("{models_base}/v1beta/models"),
                };
                let client =
                    match build_async_pinned_client(&url, d, PROBE_TIMEOUT.as_secs(), true).await {
                        Ok(c) => c,
                        Err(e) if page == 0 => return Err(RefreshFetchError::Upstream(e.message)),
                        Err(_) => {
                            partial = true;
                            break;
                        }
                    };
                let hop = verify_hop(&url)?;
                match async_probe_get_with_client(
                    &client,
                    &url,
                    hop.auth_header_scheme,
                    hop.api_key(),
                    d,
                    PROBE_TIMEOUT.as_secs(),
                    MAX_REFRESH_RESPONSE_BYTES,
                )
                .await
                {
                    Ok((_, val)) => {
                        all.extend(parse_gemini_models_page(&val));
                        let next_tok = val
                            .get("nextPageToken")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty() && !s.contains(['&', '?', '#', ' ']))
                            .map(str::to_owned);
                        if next_tok.is_none() {
                            break;
                        }
                        page_token = next_tok;
                        if page + 1 == MAX_MODEL_PAGES {
                            partial = true;
                        }
                    }
                    Err((_, e)) if page == 0 => return Err(RefreshFetchError::Upstream(e)),
                    Err(_) => {
                        partial = true;
                        break;
                    }
                }
            }
            Ok((all, partial))
        }
        ProviderProtocolFamily::DashScope
        | ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::LocalGateway => {
            let mut all = Vec::new();
            let mut after: Option<String> = None;
            let mut partial = false;
            for page in 0..MAX_MODEL_PAGES {
                let Some(d) = hop_deadline(PROBE_TIMEOUT) else {
                    if page == 0 {
                        return Err(RefreshFetchError::Upstream("拉取模型列表超时".into()));
                    }
                    partial = true;
                    break;
                };
                let url = match after.as_deref() {
                    Some(last) => format!("{models_base}/models?after={last}"),
                    None => format!("{models_base}/models"),
                };
                let client =
                    match build_async_pinned_client(&url, d, PROBE_TIMEOUT.as_secs(), true).await {
                        Ok(c) => c,
                        Err(e) if page == 0 => return Err(RefreshFetchError::Upstream(e.message)),
                        Err(_) => {
                            partial = true;
                            break;
                        }
                    };
                let hop = verify_hop(&url)?;
                match async_probe_get_with_client(
                    &client,
                    &url,
                    hop.auth_header_scheme,
                    hop.api_key(),
                    d,
                    PROBE_TIMEOUT.as_secs(),
                    MAX_REFRESH_RESPONSE_BYTES,
                )
                .await
                {
                    Ok((_, val)) => {
                        let page_items = parse_compat_list(&val, false);
                        all.extend(page_items);
                        let has_more = val
                            .get("has_more")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let last_id = val
                            .get("last_id")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty() && !s.contains(['&', '?', '#', ' ']))
                            .map(str::to_owned);
                        if !has_more || last_id.is_none() {
                            break;
                        }
                        after = last_id;
                        if page + 1 == MAX_MODEL_PAGES {
                            partial = true;
                        }
                    }
                    Err((_, e)) if page == 0 => return Err(RefreshFetchError::Upstream(e)),
                    Err(_) => {
                        partial = true;
                        break;
                    }
                }
            }
            Ok((all, partial))
        }
    }
}

/// 供 `draw_ai_cloud` 复用：单次数据库锁下加载账本快照与画板双槽绑定巡检视图（不含明文密钥）。
/// 单槽位巡检保留各自 `Result`，避免单个槽位巡检异常牵连另一个画板槽位，同时完整保留真实错误原因。
pub(crate) struct DrawRegistryReadinessSnapshot {
    pub snapshot: RegistrySnapshot,
    pub draw_image_inspection: Result<SlotBindingInspection, ProviderRegistryError>,
    pub draw_text_inspection: Result<SlotBindingInspection, ProviderRegistryError>,
}

/// 供 `draw_ai_cloud` 复用：按当前数据库状态只读加载账本快照及画板槽位凭据/准入巡检结果。
pub(crate) fn read_registry_snapshot_for_draw(
    service: &ApiService,
) -> Result<Option<DrawRegistryReadinessSnapshot>, ProviderRegistryError> {
    let Some(db_mutex) = service.runtime_db.as_ref() else {
        return Ok(None);
    };
    let db = db_mutex
        .lock()
        .map_err(|_| ProviderRegistryError::CorruptedOrInconsistent("运行时数据库锁失败".into()))?;
    let meta = evaluate_registry_lifecycle(&db)?;
    if !meta.initialized {
        return Ok(None);
    }
    let snapshot = read_registry_snapshot(&db)?;
    let draw_image_inspection = inspect_slot_binding(&db, ModelSlotKind::DrawImage);
    let draw_text_inspection = inspect_slot_binding(&db, ModelSlotKind::DrawText);
    Ok(Some(DrawRegistryReadinessSnapshot {
        snapshot,
        draw_image_inspection,
        draw_text_inspection,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typesafe_urls_and_probe_deadlines() {
        let protocol = ProviderProtocolFamily::TypeSafe;
        let official = OfficialCloudJevOrigin::TypeSafe;
        let base = protocol.default_base_url();
        for url in [base, &format!("{base}/"), official.decisions_url()] {
            assert_eq!(
                format!("{}/models", provider_models_base(protocol, url)),
                official.models_url()
            );
            assert_eq!(
                provider_test_endpoint(protocol, None, url).unwrap(),
                official.models_url()
            );
        }
        let start = Instant::now();
        assert_eq!(
            provider_probe_budget(protocol, start),
            (start + PROBE_TIMEOUT, PROBE_TIMEOUT.as_secs())
        );
        assert_eq!(
            provider_probe_budget(ProviderProtocolFamily::OpenAiCompat, start),
            (start + Duration::from_secs(10), 10)
        );
        let (deadline, secs) = provider_probe_budget(protocol, start - TYPESAFE_PROBE_TIMEOUT);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let err = rt
            .block_on(probe_typesafe_systemone_async(
                &reqwest::Client::new(),
                "http://127.0.0.1/v1/systemone",
                protocol.auth_header_scheme(),
                Some("test-key"),
                laser_contracts::DEFAULT_TYPESAFE_JEV_MODEL,
                deadline,
                secs,
            ))
            .unwrap_err();
        assert_eq!(err, (None, format!("已发出请求，{secs} 秒内没有结果")));
    }

    #[test]
    fn slot_probe_budgets_and_image_catalog_urls() {
        use ModelSlotKind::{DrawImage, DrawText, LaserFeedback, VoiceJev, VoiceLlm, VoiceTts};
        use ProviderProtocolFamily::{
            DashScope, GeminiNative, GptSovits, LocalGateway, OpenRouter, TypeSafe,
        };

        assert_eq!(
            slot_probe_budget(DrawImage, OpenRouter),
            Duration::from_secs(10)
        );
        assert_eq!(
            slot_probe_budget(DrawImage, LocalGateway),
            Duration::from_secs(10)
        );
        assert_eq!(
            slot_probe_budget(DrawText, LocalGateway),
            Duration::from_secs(30)
        );
        assert_eq!(
            slot_probe_budget(VoiceJev, LocalGateway),
            Duration::from_secs(30)
        );
        assert_eq!(
            slot_probe_budget(LaserFeedback, LocalGateway),
            Duration::from_secs(30)
        );
        assert_eq!(
            slot_probe_budget(VoiceLlm, LocalGateway),
            Duration::from_secs(30)
        );
        assert_eq!(
            slot_probe_budget(VoiceTts, LocalGateway),
            Duration::from_secs(30)
        );
        assert_eq!(
            slot_probe_budget(VoiceTts, GptSovits),
            Duration::from_secs(30)
        );
        assert_eq!(
            slot_probe_budget(VoiceLlm, OpenRouter),
            Duration::from_secs(20)
        );
        assert_eq!(
            slot_probe_budget(VoiceTts, DashScope),
            Duration::from_secs(20)
        );
        for protocol in [OpenRouter, DashScope, TypeSafe, GeminiNative] {
            assert_eq!(
                slot_probe_budget(DrawText, protocol),
                Duration::from_secs(20),
                "{protocol:?}"
            );
            assert_eq!(
                slot_probe_budget(VoiceJev, protocol),
                Duration::from_secs(20),
                "{protocol:?}"
            );
            assert_eq!(
                slot_probe_budget(LaserFeedback, protocol),
                Duration::from_secs(20),
                "{protocol:?}"
            );
        }

        let gemini = image_catalog_url(
            GeminiNative,
            None,
            "https://generativelanguage.googleapis.com",
        )
        .unwrap();
        assert!(gemini.ends_with("/v1beta/models"), "{gemini}");
        assert!(!gemini.contains("pageSize"), "{gemini}");

        let openrouter =
            image_catalog_url(OpenRouter, None, "https://openrouter.ai/api/v1").unwrap();
        assert!(openrouter.ends_with("/images/models"), "{openrouter}");
        assert!(!openrouter.contains("/key"), "{openrouter}");

        let dashscope =
            image_catalog_url(DashScope, None, "https://dashscope.aliyuncs.com/api/v1").unwrap();
        assert!(
            dashscope.contains("compatible-mode/v1/models"),
            "{dashscope}"
        );

        let ollama = image_catalog_url(
            LocalGateway,
            Some(LocalGatewayPreset::Ollama),
            "http://127.0.0.1:11434/v1",
        )
        .unwrap();
        assert!(ollama.ends_with("/api/tags"), "{ollama}");
        assert!(image_catalog_url(TypeSafe, None, "https://api.typesafe.ai/v1").is_err());
    }

    fn test_ai_service() -> (tempfile::TempDir, ApiService) {
        let dir = tempfile::tempdir().unwrap();
        let db = laser_runtime::RuntimeDb::open(dir.path().join("moss.sqlite")).unwrap();
        let service = ApiService::new(
            laser_runtime::LaserSettings::from_env_with_runtime_dir(Some(dir.path())).unwrap(),
            laser_contracts::builtin_material_library(),
        )
        .with_runtime_path(dir.path().to_path_buf())
        .with_runtime_db(Arc::new(std::sync::Mutex::new(db)));
        (dir, service)
    }

    #[test]
    fn ai_providers_and_slots_http_routes_remain_desktop_only() {
        let (_temp, service) = test_ai_service();
        let _ = service.enable_desktop_session().unwrap();

        let non_desktop = [
            laser_contracts::CallerContext::Loopback,
            laser_contracts::CallerContext::Lan {
                pairing_id: "lan-1".into(),
            },
            laser_contracts::CallerContext::Voice {
                device_id: "dev-1".into(),
                session_id: "sess-1".into(),
            },
            laser_contracts::CallerContext::McpBridge,
        ];
        for ctx in non_desktop {
            let (status_list, _) =
                service.dispatch_json("GET", "/api/ai/providers", &Value::Null, ctx.clone());
            assert_eq!(
                status_list, 403,
                "GET /api/ai/providers 必须拒绝非 Desktop 身份：{ctx:?}"
            );
            let (status_slot, _) = service.dispatch_json(
                "PUT",
                "/api/ai/slots/voice_llm",
                &json!({"mode": "unbound"}),
                ctx.clone(),
            );
            assert_eq!(
                status_slot, 403,
                "PUT /api/ai/slots/voice_llm 必须拒绝非 Desktop 身份：{ctx:?}"
            );
            let (status_test, _) = service.dispatch_json(
                "POST",
                "/api/ai/slots/voice_llm/test",
                &json!({"provider_id": "p1", "model_id": "m1"}),
                ctx.clone(),
            );
            assert_eq!(
                status_test, 403,
                "POST /api/ai/slots/voice_llm/test 必须拒绝非 Desktop 身份：{ctx:?}"
            );
        }
    }

    #[test]
    fn trusted_ai_slot_test_reports_elapsed_and_cancels_releasing_permit() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let (_temp, service) = test_ai_service();
        let service = std::sync::Arc::new(service);

        // 1. 假上游返回 401 -> 窄方法返回 Ok(ok=false) 且带 elapsed_ms、http_status=401、category=Authentication
        let listener_401 = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr_401 = listener_401.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener_401.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                );
            }
        });
        let (_, list) = service.dispatch_json(
            "GET",
            "/api/ai/providers",
            &Value::Null,
            laser_contracts::CallerContext::Desktop,
        );
        let rev0 = list["result"]["registry_revision"].as_u64().unwrap_or(0);
        let (st_create, created) = service.dispatch_json(
            "POST",
            "/api/ai/providers",
            &json!({
                "expected_registry_revision": rev0,
                "name": "假筛选网关",
                "protocol": "local_gateway",
                "gateway_preset": "custom_loopback",
                "enabled": true,
                "base_url": format!("http://{addr_401}/v1"),
                "key_requirement": "optional",
            }),
            laser_contracts::CallerContext::Desktop,
        );
        assert_eq!(st_create, 200, "{created}");
        let pid_401 = created["result"]["data"]["id"].as_str().unwrap().to_owned();
        let rev1 = created["result"]["registry_revision"].as_u64().unwrap();

        let (_tx1, rx1) = tokio::sync::watch::channel(false);
        // 传入过期 revision 应立即 409 拒绝且 0 外发
        let stale_err = service
            .run_trusted_ai_slot_test(
                ModelSlotKind::VoiceJev,
                &pid_401,
                "onejev_1_6_4b",
                Some(rev1.saturating_add(99)),
                rx1.clone(),
            )
            .unwrap_err();
        assert_eq!(stale_err.http_status, 409);

        let report = service
            .run_trusted_ai_slot_test(
                ModelSlotKind::VoiceJev,
                &pid_401,
                "onejev_1_6_4b",
                Some(rev1),
                rx1,
            )
            .expect("已发网的 401 失败应返回结构化报告");
        assert!(!report.ok);
        assert_eq!(report.provider_id, pid_401);
        assert_eq!(report.provider_name, "假筛选网关");
        assert_eq!(report.http_status, Some(401));
        assert_eq!(
            report.error.as_ref().map(|e| e.category),
            Some(SlotProbeErrorCategory::Authentication)
        );
        assert_eq!(service.ai_probe_permits.active_count(), 0);

        // 2. 挂起上游 + 取消信号 -> 迅速返回 409 test_cancelled 并释放 ai_probe_permits
        let listener_hang = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr_hang = listener_hang.local_addr().unwrap();
        let entered = std::sync::Arc::new(AtomicBool::new(false));
        let entered_bg = std::sync::Arc::clone(&entered);
        let release_hang = std::sync::Arc::new(AtomicBool::new(false));
        let release_bg = std::sync::Arc::clone(&release_hang);
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener_hang.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                entered_bg.store(true, Ordering::SeqCst);
                while !release_bg.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        });
        let (st_hang, created_hang) = service.dispatch_json(
            "POST",
            "/api/ai/providers",
            &json!({
                "expected_registry_revision": rev1,
                "name": "挂起网关",
                "protocol": "local_gateway",
                "gateway_preset": "custom_loopback",
                "enabled": true,
                "base_url": format!("http://{addr_hang}/v1"),
                "key_requirement": "optional",
            }),
            laser_contracts::CallerContext::Desktop,
        );
        assert_eq!(st_hang, 200, "{created_hang}");
        let pid_hang = created_hang["result"]["data"]["id"]
            .as_str()
            .unwrap()
            .to_owned();

        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        let svc_bg = std::sync::Arc::clone(&service);
        let pid_bg = pid_hang.clone();
        let handle = std::thread::spawn(move || {
            svc_bg.run_trusted_ai_slot_test(
                ModelSlotKind::VoiceJev,
                &pid_bg,
                "onejev_1_6_4b",
                None,
                cancel_rx,
            )
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        while !entered.load(Ordering::SeqCst) {
            assert!(Instant::now() < deadline, "未进入挂起上游");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(service.ai_probe_permits.active_count(), 1);
        let _ = cancel_tx.send(true);
        let reject = handle.join().unwrap().unwrap_err();
        assert_eq!(reject.http_status, 409);
        assert_eq!(reject.code, "test_cancelled");
        assert_eq!(
            service.ai_probe_permits.active_count(),
            0,
            "取消后必须立即释放 ai_probe_permits"
        );
        release_hang.store(true, Ordering::SeqCst);
    }
}
