//! 统一模型供应商账本（Provider Registry）桌面主窗口独占管理路由、最小就绪态与三级模型发现（PR-05）。
//!
//! 安全基线：
//! - 全部 `/api/ai/providers*`、`/api/ai/slots*` 与只读静态目录 `/api/ai-providers/catalog` 路由严格要求
//!   `CallerContext::Desktop`（`require_ai_provider_desktop_only`），并已在 `process_trace.rs` 鉴权前整条排除过程记录；
//! - `GET /api/ai/readiness` 面向 CLI / 局域网仅返回不含地址、密钥与模型目录的最小就绪态摘要；
//! - 全部修改接口均为单项/增量 `GET / POST / PUT / DELETE`（体量远低于 64 KiB，不放宽 CORS 白名单）；
//! - 全部网络请求在释放所有存储锁之后执行；遇 `localhost` 强制先 DNS 解析核验全回环并锁定 `.resolve_to_addrs` + `.no_proxy()`；
//! - 动态实时拦截指向 MOSS 自身 HTTP / 语音监听端口的自环请求。

mod catalog_sync;
mod crud;
mod http_client;
mod models_fetch;
mod models_refresh;
mod provider_probe;
mod routes;
mod slot_probe;
mod slot_probe_image;
mod slot_probe_runners;
mod slot_probe_trusted;
#[cfg(test)]
mod tests;

use std::time::Duration;

use laser_runtime::provider_registry::ProviderRegistryError;
use moss_ai_protocol::registry::ProviderProtocolFamily;
use serde_json::{Value, json};

use crate::http::{failure, http_json};

pub use slot_probe_trusted::{TrustedSlotTestError, TrustedSlotTestReject, TrustedSlotTestReport};

#[cfg(test)]
pub(crate) use catalog_sync::{
    MODEL_CATALOG_AUTO_SYNC_POLL_INTERVAL, is_model_catalog_auto_sync_disabled_value,
    sync_public_model_catalog_from_url, utc_iso_from_unix_secs,
};
pub(crate) use catalog_sync::{ModelCatalogSyncError, PreparedModelCatalogSync};
pub(crate) use crud::read_registry_snapshot_for_draw;
pub(crate) use http_client::build_pinned_blocking_client_for_url;
pub(crate) use models_refresh::PreparedAiModelsRefresh;
pub(crate) use provider_probe::PreparedAiProvidersTest;
#[cfg(test)]
pub(crate) use provider_probe::probe_typesafe_systemone_async;
pub(crate) use slot_probe::PreparedSlotTest;

pub(super) const MAX_PROVIDER_BODY_BYTES: usize = 64 * 1024;
pub(super) const MAX_REFRESH_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
pub(super) const MAX_SMALL_PROBE_BYTES: usize = 512 * 1024;
pub(super) const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const TYPESAFE_PROBE_TIMEOUT: Duration = Duration::from_secs(20);
pub(super) const MAX_MODEL_PAGES: usize = 5;
pub(super) const IMAGE_PRESET_WARNING: &str =
    "该模型为内置官方预设（未出现在兼容列表接口中），可在画板直接生成验证";
pub(super) const IMAGE_CATALOG_UNCONFIRMED: &str =
    "无法确认模型是否在远端生图列表中，可在画板直接生成验证";
pub(super) const IMAGE_CATALOG_404: &str =
    "该服务商不提供模型列表接口（HTTP 404），无法通过免费检查确认账号，请直接在画板生成验证";

pub(super) fn registry_error_json(err: &ProviderRegistryError) -> Vec<u8> {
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

/// 测试桩把官方 HTTPS 换成回环源站，路径与查询保持不变。生产构建不改地址。
pub(super) fn probe_transport_url(official: &str, override_origin: Option<&str>) -> String {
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

pub(super) fn provider_models_base(protocol: ProviderProtocolFamily, base_url: &str) -> String {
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
