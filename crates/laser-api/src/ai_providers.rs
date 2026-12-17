//! 统一模型供应商账本（Provider Registry）桌面主窗口独占管理路由、最小就绪态与三级模型发现（PR-05）。
//!
//! 安全基线：
//! - 全部 `/api/ai/providers*` 与 `/api/ai/slots*` 路由严格要求 `CallerContext::Desktop`（`require_ai_provider_desktop_only`），
//!   并已在 `process_trace.rs` 鉴权前按前缀整条排除过程记录；
//! - `GET /api/ai/readiness` 面向 CLI / 局域网仅返回不含地址、密钥与模型目录的最小就绪态摘要；
//! - 全部修改接口均为单项/增量 `GET / POST / PUT / DELETE`（体量远低于 64 KiB，不放宽 CORS 白名单）；
//! - 全部网络请求在释放所有存储锁之后执行；遇 `localhost` 强制先 DNS 解析核验全回环并锁定 `.resolve_to_addrs` + `.no_proxy()`；
//! - 动态实时拦截指向 MOSS 自身 HTTP / 语音监听端口的自环请求。

use std::collections::BTreeMap;
use std::io::Read as _;
use std::net::{SocketAddr, ToSocketAddrs as _};
use std::time::{Duration, Instant};

use laser_runtime::provider_registry::{
    ALL_SLOT_KINDS, CreateProviderInput, KeyAction, LegacyImportCommitRequest,
    ProviderRegistryError, RegistrySnapshot, UpdateProviderInput, UpsertProviderModelInput,
    cleanup_unreferenced_legacy_secrets, commit_legacy_import, create_provider, delete_provider,
    delete_provider_model, evaluate_registry_lifecycle, merge_provider_models, now_ms,
    parse_slot_kind, preview_legacy_import, read_provider_record, read_registry_snapshot,
    registry_write_lock, set_slot_binding, update_provider, upsert_provider_model,
    verify_draft_outbound_url, verify_provider_outbound_target,
};
use moss_ai_protocol::capability::{
    ProviderModelEntry, parse_compat_model_entry, parse_ollama_show_capabilities,
    parse_openrouter_models,
};
use moss_ai_protocol::http_client::{HttpClientOptions, blocking_client_builder};
use moss_ai_protocol::registry::{
    AuthHeaderScheme, KeyRequirement, LocalGatewayPreset, ProviderProtocolFamily,
    RegistryLifecycleState, SlotBinding,
};
use moss_ai_protocol::ssrf::is_loopback_host;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::http::{failure, http_json, parse_json_object, success};
use crate::{ApiService, read_runtime_settings};

const MAX_PROVIDER_BODY_BYTES: usize = 64 * 1024;
const MAX_REFRESH_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_SMALL_PROBE_BYTES: usize = 512 * 1024;
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const OPENROUTER_REFRESH_BUDGET: Duration = Duration::from_secs(8);
const OLLAMA_SHOW_BUDGET: Duration = Duration::from_secs(3);
const MAX_OLLAMA_SHOW_MODELS: usize = 24;
const MAX_MODEL_PAGES: usize = 5;

/// Phase 2 门禁：语音 5 槽待 Phase 4（PR-10）全量消费方切换后再开放绑定；备用槽待 Phase 4（PR-11）再开放。
pub(crate) const PHASE_ALLOW_VOICE_SLOTS: bool = false;
pub(crate) const PHASE_ALLOW_FALLBACK: bool = false;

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
        connect_timeout: remaining.min(Duration::from_secs(5)),
        no_proxy: loopback,
        disable_retries,
    })
    .timeout(remaining);

    if let Some(addrs) = pinned_localhost_addrs {
        builder = builder.resolve_to_addrs("localhost", &addrs);
    }

    builder.build().map_err(|_| "无法创建网络客户端".to_owned())
}

pub(crate) fn apply_auth_header(
    builder: reqwest::blocking::RequestBuilder,
    scheme: AuthHeaderScheme,
    api_key: Option<&str>,
) -> reqwest::blocking::RequestBuilder {
    let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) else {
        return builder;
    };
    match scheme {
        AuthHeaderScheme::AuthorizationBearer => builder.bearer_auth(key),
        AuthHeaderScheme::XGoogApiKey => builder.header("x-goog-api-key", key),
    }
}

fn read_bounded_json(
    mut response: reqwest::blocking::Response,
    max_bytes: usize,
) -> Result<(u16, Value), String> {
    let status = response.status();
    let code = status.as_u16();
    if status.is_redirection() {
        return Err(format!("上游返回重定向（HTTP {code}），按安全规则不跟随"));
    }
    let mut buf = Vec::new();
    response
        .by_ref()
        .take(max_bytes as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|_| "读取上游响应体失败".to_owned())?;
    if buf.len() > max_bytes {
        return Err("上游响应体积超出安全上限".to_owned());
    }
    if !status.is_success() {
        return Err(format!("上游返回 HTTP {code}"));
    }
    let value: Value =
        serde_json::from_slice(&buf).map_err(|_| "上游返回的不是有效 JSON".to_owned())?;
    if moss_ai_protocol::dialect::has_embedded_upstream_error(&value) {
        return Err("上游返回 HTTP 200 内嵌业务错误".to_owned());
    }
    Ok((code, value))
}

fn provider_test_endpoint(
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: &str,
) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    match protocol {
        ProviderProtocolFamily::OpenRouter => format!("{trimmed}/key"),
        ProviderProtocolFamily::DashScope => {
            let api_base = moss_ai_protocol::url::dashscope_api_base_url(trimmed);
            let prefix = api_base.strip_suffix("/api/v1").unwrap_or(trimmed);
            format!("{prefix}/compatible-mode/v1/models")
        }
        ProviderProtocolFamily::GeminiNative => {
            let root = trimmed
                .strip_suffix("/v1beta/models")
                .or_else(|| trimmed.strip_suffix("/v1beta"))
                .unwrap_or(trimmed)
                .trim_end_matches('/');
            format!("{root}/v1beta/models?pageSize=1")
        }
        ProviderProtocolFamily::LocalGateway
            if gateway_preset == Some(LocalGatewayPreset::Ollama) =>
        {
            let root = trimmed
                .strip_suffix("/v1")
                .unwrap_or(trimmed)
                .trim_end_matches('/');
            format!("{root}/api/tags")
        }
        ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::LocalGateway => {
            format!("{trimmed}/models")
        }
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
        ProviderProtocolFamily::OpenRouter
        | ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::LocalGateway => trimmed.to_owned(),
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteProviderBody {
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
struct ImportLegacyBody {
    dry_run: bool,
    #[serde(default)]
    preview_token: Option<String>,
    #[serde(default)]
    import_idempotency_key: Option<String>,
    #[serde(default)]
    selected_candidate_ids: Vec<String>,
    #[serde(default)]
    expected_registry_revision: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CleanupLegacyBody {
    expected_registry_revision: u64,
    secret_names: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutProviderBody {
    name: String,
    protocol: ProviderProtocolFamily,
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
                    self.handle_ai_providers_test(body)
                } else {
                    http_json(405, failure("仅支持 POST 请求", None))
                });
            }
            if rest == "import-legacy" {
                return Some(if method == "POST" {
                    self.handle_ai_providers_import_legacy(body)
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
            if let Some(provider_id) = rest.strip_suffix("/models/refresh") {
                return Some(if method == "POST" {
                    self.handle_ai_provider_models_refresh(provider_id)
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
                        Some(SlotBinding::LegacyStandalone {}) | None => "legacy_standalone",
                        Some(SlotBinding::RegistryRef {
                            provider_id,
                            expected_binding_scope,
                            ..
                        }) => match snap.providers.iter().find(|p| p.record.id == *provider_id) {
                            None => "invalid",
                            Some(p) if !p.record.enabled => "disabled",
                            Some(p) if p.record.binding_scope != *expected_binding_scope => {
                                "invalid"
                            }
                            Some(p)
                                if p.record.key_requirement == KeyRequirement::Required
                                    && !p.has_key =>
                            {
                                "invalid"
                            }
                            Some(_) => "ready",
                        },
                    };
                    slots.insert(kind.as_str(), state);
                }
                http_json(
                    200,
                    success(json!({
                        "initialized": snap.initialized,
                        "lifecycle": snap.lifecycle,
                        "registry_revision": snap.registry_revision,
                        "provider_count": snap.providers.len(),
                        "slots": slots,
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

    fn handle_ai_providers_get(&self) -> Vec<u8> {
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };
        let db = match db_mutex.lock() {
            Ok(guard) => guard,
            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
        };
        match read_registry_snapshot(&db) {
            Ok(snap) => http_json(200, success(serde_json::to_value(snap).unwrap_or_default())),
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
        // 统一锁序：Level 2 (registry_write_lock) -> Level 3 (runtime_db)
        let _reg_guard = match registry_write_lock().lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
        };
        // 保存前复核动态自环端口，拒绝指向 MOSS 自身端口
        let forbid_ports = self.self_forbid_loopback_ports();
        if let Err(err) = verify_draft_outbound_url(input.protocol, &input.base_url, &forbid_ports)
        {
            return registry_error_json(&err);
        }
        let db = match db_mutex.lock() {
            Ok(guard) => guard,
            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
        };
        match create_provider(&db, input, now_ms()) {
            Ok(res) => http_json(200, success(serde_json::to_value(res).unwrap_or_default())),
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
            gateway_preset: parsed.gateway_preset,
            enabled: parsed.enabled,
            base_url: parsed.base_url,
            key_requirement: parsed.key_requirement,
            key_action: parsed.key_action,
            expected_registry_revision: parsed.expected_registry_revision,
        };
        match update_provider(&db, provider_id, input, now_ms()) {
            Ok(res) => http_json(200, success(serde_json::to_value(res).unwrap_or_default())),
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
        let _reg_guard = match registry_write_lock().lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
        };
        let db = match db_mutex.lock() {
            Ok(guard) => guard,
            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
        };
        match delete_provider(
            &db,
            provider_id,
            parsed.expected_registry_revision,
            now_ms(),
        ) {
            Ok(res) => http_json(200, success(serde_json::to_value(res).unwrap_or_default())),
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
        let _reg_guard = match registry_write_lock().lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("供应商账本锁异常", None)),
        };
        let db = match db_mutex.lock() {
            Ok(guard) => guard,
            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
        };
        match set_slot_binding(
            &db,
            slot_kind,
            parsed.binding,
            parsed.expected_registry_revision,
            PHASE_ALLOW_VOICE_SLOTS,
            PHASE_ALLOW_FALLBACK,
            now_ms(),
        ) {
            Ok(res) => http_json(200, success(serde_json::to_value(res).unwrap_or_default())),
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

    /// 测连（支持已保存 `provider_id` 或未保存 `draft`）；所有网络 I/O 均在释放全部存储锁后执行。
    fn handle_ai_providers_test(&self, body: &[u8]) -> Vec<u8> {
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let req: ProviderTestRequest = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let forbid_ports = self.self_forbid_loopback_ports();

        let started = Instant::now();
        let (protocol, effective_url, client, auth_scheme, api_key) =
            match (req.provider_id, req.draft) {
                (Some(pid), None) => {
                    let Some(db_mutex) = self.runtime_db.as_ref() else {
                        return http_json(503, failure("运行时数据库未启用", None));
                    };
                    // 先持短锁读取目标 URL 并做预检，随即释放锁再做限时 DNS 解析与固定客户端（I7：避免解析阻塞期间出现撤销窗口）
                    let url = {
                        let db = match db_mutex.lock() {
                            Ok(g) => g,
                            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
                        };
                        let record = match read_provider_record(&db, &pid) {
                            Ok(Some(r)) => r,
                            Ok(None) => {
                                return registry_error_json(
                                    &ProviderRegistryError::ProviderNotFound(pid),
                                );
                            }
                            Err(err) => return registry_error_json(&err),
                        };
                        let url = provider_test_endpoint(
                            record.protocol,
                            record.gateway_preset,
                            &record.base_url,
                        );
                        if let Err(err) =
                            verify_provider_outbound_target(&db, &pid, &url, &forbid_ports, true)
                        {
                            return registry_error_json(&err);
                        }
                        url
                    };
                    let client =
                        match build_pinned_blocking_client_for_url(&url, PROBE_TIMEOUT, true) {
                            Ok(c) => c,
                            Err(err) => return http_json(400, failure(err, None)),
                        };
                    // 紧邻实际发送前再次核验启用态、密钥代次与实时自环端口（锁外发网）
                    let live_ports = self.self_forbid_loopback_ports();
                    let target = {
                        let db = match db_mutex.lock() {
                            Ok(g) => g,
                            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
                        };
                        match verify_provider_outbound_target(&db, &pid, &url, &live_ports, true) {
                            Ok(t) => t,
                            Err(err) => return registry_error_json(&err),
                        }
                    };
                    (
                        target.protocol,
                        target.effective_url.clone(),
                        client,
                        target.auth_header_scheme,
                        target.api_key().map(str::to_owned),
                    )
                }
                (None, Some(draft)) => {
                    // I6：草稿测连同样受全局账本损坏门禁保护，账本异常时立即阻断（0 次外发请求）
                    if let Some(db_mutex) = self.runtime_db.as_ref() {
                        let db = match db_mutex.lock() {
                            Ok(g) => g,
                            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
                        };
                        if let Err(err) = evaluate_registry_lifecycle(&db) {
                            return registry_error_json(&err);
                        }
                    }
                    if draft.key_requirement == KeyRequirement::Optional
                        && !draft.protocol.allows_optional_key()
                    {
                        return http_json(400, failure("仅本机聚合网关允许免密测试", None));
                    }
                    let url = provider_test_endpoint(
                        draft.protocol,
                        draft.gateway_preset,
                        &draft.base_url,
                    );
                    if let Err(err) = verify_draft_outbound_url(draft.protocol, &url, &forbid_ports)
                    {
                        return registry_error_json(&err);
                    }
                    let cleaned_key = draft
                        .api_key
                        .as_deref()
                        .map(str::trim)
                        .filter(|k| !k.is_empty())
                        .map(str::to_owned);
                    if draft.key_requirement == KeyRequirement::Required && cleaned_key.is_none() {
                        return http_json(400, failure("请先填写 API Key 再测试连接", None));
                    }
                    let client =
                        match build_pinned_blocking_client_for_url(&url, PROBE_TIMEOUT, true) {
                            Ok(c) => c,
                            Err(err) => return http_json(400, failure(err, None)),
                        };
                    // 紧邻实际发送前再核验实时自环端口与账本状态
                    let live_ports = self.self_forbid_loopback_ports();
                    if let Err(err) = verify_draft_outbound_url(draft.protocol, &url, &live_ports) {
                        return registry_error_json(&err);
                    }
                    if let Some(db_mutex) = self.runtime_db.as_ref() {
                        let db = match db_mutex.lock() {
                            Ok(g) => g,
                            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
                        };
                        if let Err(err) = evaluate_registry_lifecycle(&db) {
                            return registry_error_json(&err);
                        }
                    }
                    (
                        draft.protocol,
                        url,
                        client,
                        draft.protocol.auth_header_scheme(),
                        cleaned_key,
                    )
                }
                _ => {
                    return http_json(400, failure("请仅提供 provider_id 或 draft 其中一项", None));
                }
            };
        let req_builder = apply_auth_header(
            client
                .get(&effective_url)
                .header("Accept", "application/json"),
            auth_scheme,
            api_key.as_deref(),
        );
        match req_builder.send() {
            Ok(resp) => match read_bounded_json(resp, MAX_SMALL_PROBE_BYTES) {
                Ok((status_code, _)) => http_json(
                    200,
                    success(json!({
                        "ok": true,
                        "protocol": protocol.as_str(),
                        "http_status": status_code,
                        "elapsed_ms": started.elapsed().as_millis() as u64,
                        "message": "连接正常",
                    })),
                ),
                Err(detail) => http_json(
                    502,
                    failure(
                        format!("测试连接失败：{detail}"),
                        Some(json!({"error_code": "provider_test_failed"})),
                    ),
                ),
            },
            Err(err) => {
                let msg = if err.is_timeout() {
                    "连接超时（10 秒无响应）"
                } else if err.is_connect() {
                    "无法连接到目标地址（请检查服务是否启动、端口和网络）"
                } else {
                    "请求失败（网络或 TLS 校验错误）"
                };
                http_json(
                    502,
                    failure(msg, Some(json!({"error_code": "provider_test_failed"}))),
                )
            }
        }
    }

    /// 三级模型发现刷新（§3.1 / I7）：每次发网前按最终有效 URL 实时复核启用态、绑定范围、密钥代次与动态自环端口，
    /// 锁外发网拉取，事务内再次核对目标一致性后合并并保留手工条目与能力覆写。
    fn handle_ai_provider_models_refresh(&self, provider_id: &str) -> Vec<u8> {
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
                _ => format!(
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

        // 每次真正发网前重新持短锁核验：启用态、最终有效 URL 绑定范围、密钥代次与实时自环端口
        let verify_hop = |effective_url: &str| -> Result<
            laser_runtime::provider_registry::VerifiedOutboundTarget,
            ProviderRegistryError,
        > {
            let live_ports = self.self_forbid_loopback_ports();
            let db = db_mutex.lock().map_err(|_| {
                ProviderRegistryError::CorruptedOrInconsistent("运行时数据库锁失败".into())
            })?;
            let hop = verify_provider_outbound_target(
                &db,
                provider_id,
                effective_url,
                &live_ports,
                true,
            )?;
            if hop.binding_scope != initial_scope || hop.key_revision != initial_key_rev {
                let current_rev = read_registry_snapshot(&db)
                    .map(|s| s.registry_revision)
                    .unwrap_or(0);
                return Err(ProviderRegistryError::RevisionConflict {
                    current_revision: current_rev,
                });
            }
            Ok(hop)
        };

        // 2. 锁外执行协议族专属三级发现（每一跳 HTTP 前均经过 verify_hop 门禁）
        let (discovered, partial_refresh) = match fetch_provider_models(
            initial_target.protocol,
            initial_target.gateway_preset,
            &initial_target.base_url,
            &verify_hop,
        ) {
            Ok(pair) => pair,
            Err(RefreshFetchError::Registry(err)) => return registry_error_json(&err),
            Err(RefreshFetchError::Upstream(detail)) => {
                return http_json(
                    502,
                    failure(
                        format!("刷新模型列表失败：{detail}"),
                        Some(json!({"error_code": "provider_refresh_failed"})),
                    ),
                );
            }
        };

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

    /// 两步非破坏旧配置导入（全仓统一锁序：(1) draw_ai_config_lock -> (2) registry_write_lock -> (3) runtime_db -> (4) settings_store 只读）。
    fn handle_ai_providers_import_legacy(&self, body: &[u8]) -> Vec<u8> {
        let obj = match parse_json_object(body, MAX_PROVIDER_BODY_BYTES) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(err, None)),
        };
        let parsed: ImportLegacyBody = match serde_json::from_value(Value::Object(obj)) {
            Ok(v) => v,
            Err(err) => return http_json(400, failure(format!("请求字段不合法：{err}"), None)),
        };
        let Some(db_mutex) = self.runtime_db.as_ref() else {
            return http_json(503, failure("运行时数据库未启用", None));
        };

        // 严格按全仓四级锁序加锁：(1) draw_ai_config_lock -> (2) registry_write_lock -> (3) runtime_db -> (4) settings_store
        let _draw_guard = match self.draw_ai_config_lock.lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("画板配置锁失败", None)),
        };
        let _reg_guard = match registry_write_lock().lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("供应商账本锁失败", None)),
        };
        let db = match db_mutex.lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
        };
        let settings_root = match self.runtime_path.as_deref() {
            Some(path) => {
                let file = laser_runtime::settings_store::settings_path(path);
                match laser_runtime::settings_store::read_checked(&file) {
                    Ok(map) => map,
                    Err(_) => {
                        return http_json(
                            400,
                            failure("settings.json 已损坏，拒绝扫描旧配置导入", None),
                        );
                    }
                }
            }
            None => serde_json::Map::new(),
        };

        if parsed.dry_run {
            match preview_legacy_import(&db, &settings_root, &self.ai_import_previews, now_ms()) {
                Ok(preview) => http_json(
                    200,
                    success(serde_json::to_value(preview).unwrap_or_default()),
                ),
                Err(err) => registry_error_json(&err),
            }
        } else {
            let (Some(preview_token), Some(import_idempotency_key), Some(expected_rev)) = (
                parsed.preview_token,
                parsed.import_idempotency_key,
                parsed.expected_registry_revision,
            ) else {
                return http_json(
                    400,
                    failure(
                        "确认导入必须提供 preview_token、import_idempotency_key 与 expected_registry_revision",
                        None,
                    ),
                );
            };
            match commit_legacy_import(
                &db,
                &settings_root,
                &self.ai_import_previews,
                LegacyImportCommitRequest {
                    preview_token,
                    import_idempotency_key,
                    selected_candidate_ids: parsed.selected_candidate_ids,
                    expected_registry_revision: expected_rev,
                },
                now_ms(),
            ) {
                Ok(resp) => http_json(200, success(serde_json::to_value(resp).unwrap_or_default())),
                Err(err) => registry_error_json(&err),
            }
        }
    }

    /// 显式清理未被任何 `LegacyStandalone` 槽位引用的旧独立密钥（统一锁序：(1) -> (2) -> (3)）。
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
        let _draw_guard = match self.draw_ai_config_lock.lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("画板配置锁失败", None)),
        };
        let _reg_guard = match registry_write_lock().lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("供应商账本锁失败", None)),
        };
        let db = match db_mutex.lock() {
            Ok(g) => g,
            Err(_) => return http_json(500, failure("运行时数据库锁失败", None)),
        };
        match cleanup_unreferenced_legacy_secrets(
            &db,
            parsed.expected_registry_revision,
            &parsed.secret_names,
            now_ms(),
        ) {
            Ok(res) => http_json(200, success(serde_json::to_value(res).unwrap_or_default())),
            Err(err) => registry_error_json(&err),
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

enum RefreshFetchError {
    Registry(ProviderRegistryError),
    Upstream(String),
}

fn fetch_provider_models<F>(
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: &str,
    verify_hop: &F,
) -> Result<(Vec<ProviderModelEntry>, bool), RefreshFetchError>
where
    F: Fn(
        &str,
    ) -> Result<
        laser_runtime::provider_registry::VerifiedOutboundTarget,
        ProviderRegistryError,
    >,
{
    let models_base = provider_models_base(protocol, base_url);
    match protocol {
        ProviderProtocolFamily::OpenRouter => {
            let deadline = Instant::now() + OPENROUTER_REFRESH_BUDGET;
            let main_url = format!("{models_base}/models");
            let rem1 = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| {
                    RefreshFetchError::Upstream("拉取 OpenRouter 模型列表超时".into())
                })?;
            let client = build_pinned_blocking_client_for_url(&main_url, rem1, true)
                .map_err(RefreshFetchError::Upstream)?;
            // I7：完成 DNS 解析固定客户端后，紧邻发送再核验启用态、密钥代次与实时端口
            let hop1 = verify_hop(&main_url).map_err(RefreshFetchError::Registry)?;
            let resp1 = apply_auth_header(
                client.get(&main_url).header("Accept", "application/json"),
                hop1.auth_header_scheme,
                hop1.api_key(),
            )
            .send()
            .map_err(|_| RefreshFetchError::Upstream("无法拉取 OpenRouter /models 列表".into()))?;
            let (_, val1) = read_bounded_json(resp1, MAX_REFRESH_RESPONSE_BYTES)
                .map_err(RefreshFetchError::Upstream)?;

            // 共享 8 秒预算内再拉取 /images/models 融合生图/改图端点（固定客户端后紧邻发送复核）
            let mut partial = false;
            let val2 = if let Some(rem2) = deadline.checked_duration_since(Instant::now())
                && !rem2.is_zero()
            {
                let img_url = format!("{models_base}/images/models");
                if let Ok(c2) = build_pinned_blocking_client_for_url(&img_url, rem2, true) {
                    let hop2 = verify_hop(&img_url).map_err(RefreshFetchError::Registry)?;
                    if let Ok(resp2) = apply_auth_header(
                        c2.get(&img_url).header("Accept", "application/json"),
                        hop2.auth_header_scheme,
                        hop2.api_key(),
                    )
                    .send()
                        && let Ok((_, v2)) = read_bounded_json(resp2, MAX_REFRESH_RESPONSE_BYTES)
                    {
                        Some(v2)
                    } else {
                        partial = true;
                        None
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
            let client = build_pinned_blocking_client_for_url(&main_url, PROBE_TIMEOUT, true)
                .map_err(RefreshFetchError::Upstream)?;
            let hop1 = verify_hop(&main_url).map_err(RefreshFetchError::Registry)?;
            let resp1 = apply_auth_header(
                client.get(&main_url).header("Accept", "application/json"),
                hop1.auth_header_scheme,
                hop1.api_key(),
            )
            .send()
            .map_err(|_| RefreshFetchError::Upstream("无法拉取 Magpie /models 列表".into()))?;
            let (_, chat_val) = read_bounded_json(resp1, MAX_REFRESH_RESPONSE_BYTES)
                .map_err(RefreshFetchError::Upstream)?;
            let mut entries = parse_compat_list(&chat_val, false);

            // 按 yetone/magpie 接入规范显式拉取 /models?kind=image，固定客户端后紧邻发送复核
            let img_url = format!("{models_base}/models?kind=image");
            if let Ok(c2) = build_pinned_blocking_client_for_url(&img_url, PROBE_TIMEOUT, true) {
                let hop2 = verify_hop(&img_url).map_err(RefreshFetchError::Registry)?;
                if let Ok(resp2) = apply_auth_header(
                    c2.get(&img_url).header("Accept", "application/json"),
                    hop2.auth_header_scheme,
                    hop2.api_key(),
                )
                .send()
                    && let Ok((_, img_val)) = read_bounded_json(resp2, MAX_REFRESH_RESPONSE_BYTES)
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
            let client = build_pinned_blocking_client_for_url(&tags_url, PROBE_TIMEOUT, true)
                .map_err(RefreshFetchError::Upstream)?;
            let hop_tags = verify_hop(&tags_url).map_err(RefreshFetchError::Registry)?;
            let mut entries = match apply_auth_header(
                client.get(&tags_url).header("Accept", "application/json"),
                hop_tags.auth_header_scheme,
                hop_tags.api_key(),
            )
            .send()
            .map(|r| read_bounded_json(r, MAX_REFRESH_RESPONSE_BYTES))
            {
                Ok(Ok((_, val))) => {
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
                _ => {
                    let v1_url = format!("{models_base}/models");
                    let c_v1 = build_pinned_blocking_client_for_url(&v1_url, PROBE_TIMEOUT, true)
                        .map_err(RefreshFetchError::Upstream)?;
                    let hop_v1 = verify_hop(&v1_url).map_err(RefreshFetchError::Registry)?;
                    let resp = apply_auth_header(
                        c_v1.get(&v1_url).header("Accept", "application/json"),
                        hop_v1.auth_header_scheme,
                        hop_v1.api_key(),
                    )
                    .send()
                    .map_err(|_| RefreshFetchError::Upstream("无法拉取 Ollama 模型列表".into()))?;
                    let (_, val) = read_bounded_json(resp, MAX_REFRESH_RESPONSE_BYTES)
                        .map_err(RefreshFetchError::Upstream)?;
                    parse_compat_list(&val, false)
                }
            };

            // 3 秒总预算内有界调用同源 POST /api/show 读取原生 capabilities（每次完成固定客户端后紧邻发送复核）
            let show_deadline = Instant::now() + OLLAMA_SHOW_BUDGET;
            let show_url = format!("{root}/api/show");
            for entry in entries.iter_mut().take(MAX_OLLAMA_SHOW_MODELS) {
                let Some(rem) = show_deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                if rem.is_zero() {
                    break;
                }
                if let Ok(c_show) = build_pinned_blocking_client_for_url(&show_url, rem, true) {
                    let hop_show = verify_hop(&show_url).map_err(RefreshFetchError::Registry)?;
                    if let Ok(resp) = apply_auth_header(
                        c_show.post(&show_url).json(&json!({"model": entry.id})),
                        hop_show.auth_header_scheme,
                        hop_show.api_key(),
                    )
                    .send()
                        && let Ok((_, show_val)) = read_bounded_json(resp, MAX_SMALL_PROBE_BYTES)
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
                let url = match page_token.as_deref() {
                    Some(tok) => format!("{models_base}/v1beta/models?pageToken={tok}"),
                    None => format!("{models_base}/v1beta/models"),
                };
                let client = build_pinned_blocking_client_for_url(&url, PROBE_TIMEOUT, true)
                    .map_err(RefreshFetchError::Upstream)?;
                let hop = verify_hop(&url).map_err(RefreshFetchError::Registry)?;
                let res = apply_auth_header(
                    client.get(&url).header("Accept", "application/json"),
                    hop.auth_header_scheme,
                    hop.api_key(),
                )
                .send()
                .map_err(|_| "拉取 Gemini 模型列表失败".to_owned())
                .and_then(|r| read_bounded_json(r, MAX_REFRESH_RESPONSE_BYTES));
                match res {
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
                    Err(e) if page == 0 => return Err(RefreshFetchError::Upstream(e)),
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
                let url = match after.as_deref() {
                    Some(last) => format!("{models_base}/models?after={last}"),
                    None => format!("{models_base}/models"),
                };
                let client = build_pinned_blocking_client_for_url(&url, PROBE_TIMEOUT, true)
                    .map_err(RefreshFetchError::Upstream)?;
                let hop = verify_hop(&url).map_err(RefreshFetchError::Registry)?;
                let res = apply_auth_header(
                    client.get(&url).header("Accept", "application/json"),
                    hop.auth_header_scheme,
                    hop.api_key(),
                )
                .send()
                .map_err(|_| "拉取模型列表失败".to_owned())
                .and_then(|r| read_bounded_json(r, MAX_REFRESH_RESPONSE_BYTES));
                match res {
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
                    Err(e) if page == 0 => return Err(RefreshFetchError::Upstream(e)),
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

/// 供 `draw_ai_cloud` 复用：按当前数据库状态只读加载账本快照。
pub(crate) fn read_registry_snapshot_for_draw(
    service: &ApiService,
) -> Result<Option<RegistrySnapshot>, ProviderRegistryError> {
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
    read_registry_snapshot(&db).map(Some)
}
