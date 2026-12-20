//! 防 SSRF 纯判定逻辑：公网单播 IPv4/IPv6 严格白名单、本机回环口径与媒体下载 URL 路径门禁。

use crate::url::{canonical_origin, raw_path_has_traversal, reject_malformed_or_dot_url};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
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

/// 剥离 `Host` 头或主机片段中的可选 `:port`（端口须为合法 `u16` 十进制纯数字），
/// 方括号 IPv6 字面量保留外层 `[...]`；空串、`[]`、未加方括号的裸 IPv6 或非法端口返回 `None`。
pub fn host_name_without_port(host: &str) -> Option<&str> {
    if host.is_empty() {
        return None;
    }
    let (name, port) = if host.starts_with('[') {
        let end = host.find(']')?;
        let rest = &host[end + 1..];
        let port = match rest {
            "" => None,
            _ => Some(rest.strip_prefix(':')?),
        };
        (&host[..=end], port)
    } else {
        match host.split_once(':') {
            Some((name, port)) => (name, Some(port)),
            None => (host, None),
        }
    };
    if name.is_empty() || name == "[]" {
        return None;
    }
    if let Some(port) = port
        && (port.is_empty()
            || !port.bytes().all(|byte| byte.is_ascii_digit())
            || port.parse::<u16>().is_err())
    {
        return None;
    }
    Some(name)
}

/// 严格校验 HTTP `Host` 请求头是否为本机回环目标（防 DNS 重绑定）：
/// - 端口可选，出现时必须为合法 `u16` 十进制纯数字；
/// - 方括号字面量 `[...]` 内部必须解析为回环 `Ipv6Addr`（如 `[::1]`、`[0:0:0:0:0:0:0:1]`，拒绝 `[localhost]`、`[127.0.0.1]`、`[evil]`）；
/// - 非方括号主机名仅放行 `localhost`（不区分大小写）或回环 `Ipv4Addr`（`127.0.0.0/8`）。
pub fn is_allowed_strict_loopback_host_header(raw_host: &str) -> bool {
    let Some(name) = host_name_without_port(raw_host.trim()) else {
        return false;
    };
    if let Some(inner) = name
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    {
        return inner.parse::<Ipv6Addr>().is_ok_and(|v6| v6.is_loopback());
    }
    name.eq_ignore_ascii_case("localhost")
        || name.parse::<Ipv4Addr>().is_ok_and(|v4| v4.is_loopback())
}

/// 判断主机名是否为本机回环或常规局域网私网地址（用于联网插件明文 HTTP 白名单）：
/// 放行 `localhost`、IPv4 回环与 RFC1918 私网（`10/8`、`172.16/12`、`192.168/16`）、IPv6 回环与 ULA（`fc00::/7`）；
/// 显式排除链路本地 `169.254.0.0/16`（含云元数据 `169.254.169.254`）、CGNAT `100.64.0.0/10` 与 `fe80::/10`。
pub fn is_lan_private_or_loopback_host(host: &str) -> bool {
    let clean = host.trim().trim_matches(['[', ']']);
    if clean.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match clean.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => v4.is_private() || v4.is_loopback(),
        Ok(IpAddr::V6(v6)) => v6.is_loopback() || v6.is_unique_local(),
        Err(_) => false,
    }
}

/// 判断主机名是否为本机回环或广义局域网/组网私网地址（用于自建语音服务明文 HTTP 白名单）：
/// 放行 `localhost`、IPv4 回环 / RFC1918 私网 / 链路本地 `169.254.0.0/16` / CGNAT `100.64.0.0/10`（Tailscale 等），
/// 以及 IPv6 回环 / ULA（`fc00::/7`）/ 链路本地（`fe80::/10`）。
pub fn is_private_or_loopback_host(host: &str) -> bool {
    let clean = host.trim().trim_matches(['[', ']']);
    if clean.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match clean.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => {
            let octets = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || (octets[0] == 100 && (octets[1] & 0b1100_0000) == 64)
        }
        Ok(IpAddr::V6(v6)) => {
            v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local()
        }
        Err(_) => false,
    }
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

#[cfg(test)]
mod tests {
    use super::{
        host_name_without_port, is_allowed_strict_loopback_host_header,
        is_lan_private_or_loopback_host, is_private_or_loopback_host,
    };

    #[test]
    fn host_name_without_port_preserves_brackets_and_validates_u16_port() {
        assert_eq!(host_name_without_port("localhost"), Some("localhost"));
        assert_eq!(host_name_without_port("localhost:8080"), Some("localhost"));
        assert_eq!(host_name_without_port("127.0.0.1:65535"), Some("127.0.0.1"));
        assert_eq!(host_name_without_port("127.0.0.1:0"), Some("127.0.0.1"));
        assert_eq!(host_name_without_port("[::1]"), Some("[::1]"));
        assert_eq!(host_name_without_port("[::1]:8080"), Some("[::1]"));
        assert_eq!(
            host_name_without_port("[0:0:0:0:0:0:0:1]:8080"),
            Some("[0:0:0:0:0:0:0:1]")
        );
        // 保留方括号，交由上层按 IPv6 字面量分支拒绝非法方括号主机名
        assert_eq!(host_name_without_port("[evil]:9666"), Some("[evil]"));
        assert_eq!(host_name_without_port("[localhost]"), Some("[localhost]"));

        for invalid in [
            "",
            "[]",
            "[]:8080",
            ":8080",
            "::1",
            "fe80::1",
            "0:0:0:0:0:0:0:1",
            "[::1",
            "[::1]x",
            "[::1]:",
            "[::1]:99999",
            "[::1]:65536",
            "[::1]:+80",
            "localhost:",
            "localhost:65536",
            "localhost:99999",
            "localhost:+80",
            "127.0.0.1:abc",
        ] {
            assert_eq!(host_name_without_port(invalid), None, "{invalid:?}");
        }
    }

    #[test]
    fn strict_loopback_host_header_enforces_rfc_brackets_and_ports() {
        for allowed in [
            "localhost",
            "LOCALHOST:8080",
            " 127.0.0.1 ",
            "127.0.0.1",
            "127.0.0.2:80",
            "127.255.255.254:65535",
            "[::1]",
            "[::1]:8080",
            "[0:0:0:0:0:0:0:1]:8080",
        ] {
            assert!(
                is_allowed_strict_loopback_host_header(allowed),
                "expected allowed: {allowed:?}"
            );
        }

        for rejected in [
            "",
            "   ",
            "[localhost]",
            "[localhost]:8080",
            "[127.0.0.1]",
            "[127.0.0.1]:8080",
            "[evil]",
            "[evil]:8080",
            "[::ffff:127.0.0.1]",
            "[fe80::1]:8080",
            "[fd00::1]:8080",
            "localhost:99999",
            "localhost:65536",
            "localhost:+8080",
            "::1",
            "0:0:0:0:0:0:0:1",
            "127.0.0.1:abc",
            "127.0.0.1:",
            "192.168.1.1:8080",
            "0.0.0.0:8080",
            "localhost.evil.example",
            "foo.localhost",
        ] {
            assert!(
                !is_allowed_strict_loopback_host_header(rejected),
                "expected rejected: {rejected:?}"
            );
        }
    }

    #[test]
    fn lan_private_or_loopback_host_excludes_metadata_cgnat_and_link_local() {
        for allowed in [
            "localhost",
            "LOCALHOST",
            " 127.0.0.1 ",
            "127.0.0.2",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.1.2",
            "::1",
            "[::1]",
            "[0:0:0:0:0:0:0:1]",
            "fc00::1",
            "[fd00::1]",
        ] {
            assert!(
                is_lan_private_or_loopback_host(allowed),
                "expected LAN/loopback allowed: {allowed:?}"
            );
        }

        for rejected in [
            "",
            "169.254.169.254",
            "169.254.0.1",
            "100.64.0.1",
            "100.127.255.254",
            "fe80::1",
            "[fe80::1]",
            "[febf::1]",
            "[::ffff:169.254.169.254]",
            "[::ffff:192.168.1.1]",
            "172.32.0.1",
            "0.0.0.0",
            "8.8.8.8",
            "2606:4700:4700::1111",
            "example.com",
            "sub.localhost",
            "printer.local",
        ] {
            assert!(
                !is_lan_private_or_loopback_host(rejected),
                "expected LAN/loopback rejected: {rejected:?}"
            );
        }
    }

    #[test]
    fn private_or_loopback_host_allows_cgnat_and_link_local_but_rejects_public() {
        for allowed in [
            "localhost",
            "LOCALHOST",
            "127.0.0.1",
            "127.0.0.2",
            "10.0.0.2",
            "172.16.0.2",
            "192.168.0.2",
            "169.254.1.10",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.254",
            "::1",
            "[::1]",
            "[0:0:0:0:0:0:0:1]",
            "fc00::1",
            "[fd12:3456::1]",
            "fe80::1",
            "[fe80::1]",
        ] {
            assert!(
                is_private_or_loopback_host(allowed),
                "expected private/loopback allowed: {allowed:?}"
            );
        }

        for rejected in [
            "",
            "100.63.255.255",
            "100.128.0.0",
            "172.32.0.1",
            "198.18.0.1",
            "0.0.0.0",
            "8.8.8.8",
            "93.184.216.34",
            "[::ffff:8.8.8.8]",
            "2606:2800:220:1:248:1893:25c8:1946",
            "[2606:2800:220:1:248:1893:25c8:1946]",
            "tts.example.com",
            "sub.localhost",
            "device.local",
        ] {
            assert!(
                !is_private_or_loopback_host(rejected),
                "expected private/loopback rejected: {rejected:?}"
            );
        }
    }
}
