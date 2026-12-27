use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use laser_runtime::provider_registry::{
    MODEL_CATALOG_AUTO_SYNC_INTERVAL_MS, MODEL_CATALOG_MAX_DOWNLOAD_BYTES, MODEL_CATALOG_SYNC_URL,
    ModelCatalogSyncStatus, active_public_model_catalog, now_ms, read_cached_model_catalog,
    read_model_catalog_auto_sync, read_model_catalog_sync_status, save_cached_model_catalog,
    should_run_model_catalog_auto_sync, touch_model_catalog_last_checked,
    write_model_catalog_auto_sync,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::MAX_PROVIDER_BODY_BYTES;
use super::http_client::{build_model_catalog_pinned_client, model_catalog_remaining};
use crate::ApiService;
use crate::http::{failure, http_json, parse_json_object, success};

const MODEL_CATALOG_SYNC_TIMEOUT: Duration = Duration::from_secs(20);
const MODEL_CATALOG_AUTO_SYNC_STARTUP_DELAY: Duration = Duration::from_secs(8);
pub(crate) const MODEL_CATALOG_AUTO_SYNC_POLL_INTERVAL: Duration = Duration::from_secs(30 * 60);
const MODEL_CATALOG_MAX_ETAG_BYTES: usize = 256;
const MODEL_CATALOG_ENV_DISABLE_AUTO_SYNC: &str = "MOSS_DISABLE_MODEL_CATALOG_AUTO_SYNC";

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

impl ApiService {
    /// 读取当前公开模型能力目录同步状态（纯本地读取，0 外网请求）。
    pub(super) fn handle_ai_model_catalog_get(&self) -> Vec<u8> {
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
    pub(super) fn handle_ai_model_catalog_settings_put(&self, body: &[u8]) -> Vec<u8> {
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
