use std::net::{IpAddr, SocketAddr, ToSocketAddrs as _};
use std::time::{Duration, Instant};

use moss_ai_protocol::http_client::{
    HttpClientOptions, async_client_builder, blocking_client_builder,
};
use moss_ai_protocol::ssrf::{allowed_resolved_addresses, is_loopback_host, is_public_ip};
use serde_json::Value;

use super::ModelCatalogSyncError;
use crate::{ApiService, read_runtime_settings};

/// 构造发网客户端（docs/developer/safety/ai-providers.md §4.14，I3）：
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

impl ApiService {
    /// 供桌面/语音宿主注入当前内置语音服务的真实监听端口，实时纳入自环 SSRF 拦截集合（docs/developer/safety/ai-providers.md §4.14）。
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
}

pub(super) fn model_catalog_remaining(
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
pub(super) async fn build_model_catalog_pinned_client(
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

pub(super) fn loopback_base(url: &str) -> bool {
    reqwest::Url::parse(url.trim())
        .ok()
        .and_then(|parsed| parsed.host_str().map(is_loopback_host))
        .unwrap_or(false)
}
