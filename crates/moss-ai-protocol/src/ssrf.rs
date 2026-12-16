//! 防 SSRF 纯判定逻辑：公网单播 IPv4/IPv6 严格白名单、本机回环口径与媒体下载 URL 路径门禁。

use crate::url::{canonical_origin, raw_path_has_traversal, reject_malformed_or_dot_url};
use std::net::{IpAddr, SocketAddr};
use url::{Host, Url};

/// 本机聚合网关自托管媒体文件允许的同源回环路径前缀白名单。
const APPROVED_LOOPBACK_MEDIA_PREFIXES: &[&str] =
    &["/files/", "/images/", "/outputs/", "/v1/files/"];

/// 严格判断 IP 是否为普通公网单播地址（排除全部 IANA 特殊用途、私网、回环、链路本地、CGNAT、文档与隧道段）。
/// IPv6 仅放行 `2000::/3` 全局单播并排除 Teredo/6to4/文档/基准段，与 `draw_ai_cloud/download.rs` 保持最严口径一致。
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            !v4.is_loopback()
                && !v4.is_private()
                && !v4.is_link_local()
                && !v4.is_documentation()
                && !matches!(
                    v4.octets(),
                    [0 | 224..=255, ..]
                        | [100, 64..=127, ..]
                        | [192, 0, 0, _]
                        | [192, 31, 196, _]
                        | [192, 52, 193, _]
                        | [192, 88, 99, _]
                        | [192, 175, 48, _]
                        | [198, 18 | 19, ..]
                )
        }
        IpAddr::V6(v6) => {
            let [a, b, c, ..] = v6.segments();
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b, c),
                    (0x2001, 0..=0x01ff | 0x0db8, _)
                        | (0x2002, _, _)
                        | (0x2620, 0x004f, 0x8000)
                        | (0x3fff, 0..=0x0fff, _)
                )
        }
    }
}

/// 统一本机回环主机名判定（支持 IPv4 `127.0.0.1`、`localhost` 与 IPv6 `::1` / `[::1]`）。
pub fn is_loopback_host(host: &str) -> bool {
    let clean = host.trim().trim_matches(['[', ']']);
    clean.eq_ignore_ascii_case("127.0.0.1")
        || clean.eq_ignore_ascii_case("localhost")
        || clean == "::1"
}

/// 校验 DNS 解析得到的全部地址是否均符合期望类别（非空且无混入私网/非回环 IP）。
pub fn allowed_resolved_addresses(addresses: &[SocketAddr], expect_loopback: bool) -> bool {
    !addresses.is_empty()
        && addresses.iter().all(|addr| {
            if expect_loopback {
                addr.ip().is_loopback()
            } else {
                is_public_ip(addr.ip())
            }
        })
}

/// 校验本机同源回环媒体下载路径是否落在经批准的静态文件目录内，避免模型输出触发本机任意 GET 管理接口。
pub fn is_approved_loopback_media_path(raw_path: &str) -> bool {
    if raw_path.is_empty() || raw_path_has_traversal(raw_path, true) {
        return false;
    }
    let lower = raw_path.to_ascii_lowercase();
    APPROVED_LOOPBACK_MEDIA_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix) && raw_path.len() > prefix.len())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaUrlKind {
    PublicHttps,
    SameOriginLoopback,
}

/// 校验模型返回的媒体下载 URL：
/// - 在 `Url::parse` 之前强制校验标准 `http://` / `https://` 前缀并拒绝反斜杠及 `.` / `..` / 编码穿越段；
/// - 禁止账号密码与 `#` 片段；
/// - 若目标与已配置 `configured_base_url` 属于同一本机回环源（协议+主机+端口完全一致），
///   还须命中 `APPROVED_LOOPBACK_MEDIA_PREFIXES` 路径白名单；
/// - 其余公网链接仅在 `allow_external_https == true` 时放行 `https://` 非回环主机，
///   并在 URL 校验层直接拒绝任何非公网 IPv4/IPv6 字面量（含十进制 IP 与 IPv4 映射 IPv6）。
pub fn validate_media_download_url(
    configured_base_url: &str,
    download_url: &str,
    allow_external_https: bool,
) -> Result<(Url, MediaUrlKind), &'static str> {
    let trimmed = download_url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err("媒体下载地址格式无效");
    }
    reject_malformed_or_dot_url(trimmed, false)
        .map_err(|_| "媒体下载地址包含非法协议或路径跳转")?;

    let parsed = Url::parse(trimmed).map_err(|_| "媒体下载地址格式无效")?;
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.fragment().is_some() {
        return Err("媒体下载地址包含禁止的账号密码或片段");
    }
    let host = parsed.host_str().ok_or("媒体下载地址缺少主机名")?;

    if parsed.scheme() == "http" && is_loopback_host(host) {
        reject_malformed_or_dot_url(trimmed, true)
            .map_err(|_| "本机回环媒体下载地址包含禁止的编码路径字符")?;
        let base_trimmed = configured_base_url.trim();
        reject_malformed_or_dot_url(base_trimmed, true).map_err(|_| "供应商基础地址格式无效")?;
        let base_parsed = Url::parse(base_trimmed).map_err(|_| "供应商基础地址格式无效")?;
        let base_origin = canonical_origin(&base_parsed).map_err(|_| "供应商源站无效")?;
        let dl_origin = canonical_origin(&parsed).map_err(|_| "媒体源站无效")?;
        if base_origin != dl_origin {
            return Err("禁止访问非同源的本机回环地址");
        }
        if !is_approved_loopback_media_path(parsed.path()) {
            return Err("本机回环媒体下载地址不在允许的文件路径白名单内");
        }
        return Ok((parsed, MediaUrlKind::SameOriginLoopback));
    }

    if parsed.scheme() != "https" {
        return Err("公网媒体下载地址必须使用 https");
    }
    match parsed.host() {
        Some(Host::Ipv4(v4)) => {
            if !is_public_ip(IpAddr::V4(v4)) {
                return Err("公网媒体下载地址禁止指向非公网 IP");
            }
        }
        Some(Host::Ipv6(v6)) => {
            if !is_public_ip(IpAddr::V6(v6)) {
                return Err("公网媒体下载地址禁止指向非公网 IP");
            }
        }
        Some(Host::Domain(domain)) => {
            let lower = domain.to_ascii_lowercase();
            if is_loopback_host(&lower) || lower.ends_with(".localhost") {
                return Err("公网下载通道禁止指向本机回环主机");
            }
        }
        None => return Err("媒体下载地址缺少主机名"),
    }
    if !allow_external_https {
        return Err("当前协议仅允许内联图片，禁止拉取外部链接");
    }
    Ok((parsed, MediaUrlKind::PublicHttps))
}
