//! 上游图片链接不可信。下载和模型调用使用独立客户端，签名只出现在 GET 目标中。

use std::io::Read;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::time::{Duration, Instant};

use laser_contracts::draw_ai::{DRAW_AI_MAX_IMAGE_BYTES, DrawAiError, DrawAiErrorCode};
use reqwest::Url;

fn invalid_link() -> DrawAiError {
    DrawAiError::new(
        DrawAiErrorCode::DrawAiInvalidOutput,
        "图片下载地址不安全，已拦截",
    )
}

fn download_failed() -> DrawAiError {
    DrawAiError::new(
        DrawAiErrorCode::DrawAiUpstreamFailed,
        "模型返回的图片下载失败",
    )
}

fn timeout() -> DrawAiError {
    DrawAiError::new(
        DrawAiErrorCode::DrawAiUpstreamTimeout,
        "图片下载超时，请稍后再试",
    )
}

fn remaining(deadline: Instant) -> Result<Duration, DrawAiError> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(timeout)
}

// 排除 IANA 特殊用途地址。IPv6 只接收 2000::/3 内的普通单播，排除映射、转换与隧道地址。
fn public_ip(ip: IpAddr) -> bool {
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

fn allowed_addresses(addresses: &[SocketAddr], local_stub: bool) -> bool {
    !addresses.is_empty()
        && addresses.iter().all(|addr| {
            if local_stub {
                addr.ip().is_loopback()
            } else {
                public_ip(addr.ip())
            }
        })
}

fn resolve(url: &Url, deadline: Instant) -> Result<Vec<SocketAddr>, DrawAiError> {
    let Some(domain) = url.domain() else {
        return url.socket_addrs(|| None).map_err(|_| invalid_link());
    };
    // 系统解析没有超时参数。只让解析线程持有域名和端口，超时后即使解析完成也不会发请求。
    let host = (
        domain.to_owned(),
        url.port_or_known_default().ok_or_else(invalid_link)?,
    );
    let (send, recv) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .spawn(move || {
            let _ = send.send(host.to_socket_addrs());
        })
        .map_err(|_| download_failed())?;
    let addrs = recv
        .recv_timeout(remaining(deadline)?)
        .map_err(|_| timeout())?
        .map_err(|_| download_failed())?;
    Ok(addrs.collect())
}

pub(super) fn image_bytes(
    base_url: &str,
    raw: &str,
    deadline: Instant,
) -> Result<Vec<u8>, DrawAiError> {
    let url = Url::parse(raw).map_err(|_| invalid_link())?;
    let local_stub = url.scheme() == "http"
        && matches!(url.host_str(), Some("127.0.0.1" | "localhost"))
        && Url::parse(base_url).is_ok_and(|base| base.origin() == url.origin());
    if !url.username().is_empty()
        || url.password().is_some()
        || (url.scheme() != "https" && !local_stub)
    {
        return Err(invalid_link());
    }
    remaining(deadline)?;
    let addresses = resolve(&url, deadline)?;
    if !allowed_addresses(&addresses, local_stub) {
        return Err(invalid_link());
    }

    // 不借用带密钥的请求，不让代理或二次解析绕开上面的 IP 检查。
    let mut builder = reqwest::blocking::Client::builder()
        .user_agent(concat!("moss/", env!("CARGO_PKG_VERSION")))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none());
    if let Some(domain) = url.domain() {
        builder = builder.resolve_to_addrs(domain, &addresses);
    }
    let client = builder.build().map_err(|_| download_failed())?;
    let response = client
        .get(url)
        .timeout(remaining(deadline)?)
        .send()
        .map_err(|err| {
            if err.is_timeout() {
                timeout()
            } else {
                download_failed()
            }
        })?;
    if !response.status().is_success() {
        return Err(download_failed());
    }
    let too_large = || {
        DrawAiError::new(
            DrawAiErrorCode::DrawAiInvalidOutput,
            "模型返回的图片超过 20 MiB",
        )
    };
    if response
        .content_length()
        .is_some_and(|len| len > DRAW_AI_MAX_IMAGE_BYTES as u64)
    {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    response
        .take(DRAW_AI_MAX_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::TimedOut || Instant::now() >= deadline {
                timeout()
            } else {
                download_failed()
            }
        })?;
    remaining(deadline)?;
    if bytes.len() > DRAW_AI_MAX_IMAGE_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    #[test]
    fn rejects_special_ips_even_when_dns_also_returns_a_public_address() {
        let public = "1.1.1.1:443".parse().unwrap();
        let public_v6 = "[2606:4700:4700::1111]:443".parse().unwrap();
        assert!(allowed_addresses(&[public, public_v6], false));
        assert!(!allowed_addresses(&[public], true));
        assert!(!allowed_addresses(&[], false));
        for ip in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "100.100.100.200",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.168.0.1",
            "192.0.0.1",
            "192.0.2.1",
            "192.88.99.1",
            "198.19.0.1",
            "198.51.100.1",
            "203.0.113.7",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fc00::1",
            "fd00::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::10.0.0.1",
            "64:ff9b::a9fe:a9fe",
            "2001::1",
            "2001:2::1",
            "2001:db8::1",
            "2002:7f00:1::1",
            "3fff:abc::1",
        ] {
            let blocked = SocketAddr::new(ip.parse().unwrap(), 443);
            assert!(!allowed_addresses(&[public, blocked], false), "{ip}");
        }
    }

    #[test]
    fn rejects_private_literals_credentials_and_non_stub_http_without_echoing_urls() {
        let stub = "http://127.0.0.1:1234/api/v1";
        for (base, url) in [
            (stub, "http://127.0.0.1:1235/"),
            (stub, "http://localhost:1234/"),
            (stub, "https://127.0.0.1:1234/"),
            (stub, "http://user:pass@127.0.0.1:1234/"),
            (stub, "file:///image"),
            ("https://example.org", "http://127.0.0.1:1234/"),
            ("https://example.org", "http://example.org/"),
            ("https://example.org", "https://2130706433/"),
            ("https://example.org", "https://[::ffff:10.0.0.1]/"),
            ("https://example.org", "https://169.254.169.254/"),
        ] {
            let err = image_bytes(
                base,
                &format!("{url}?sig=private"),
                Instant::now() + Duration::from_secs(5),
            )
            .unwrap_err();
            assert_eq!(err.code, DrawAiErrorCode::DrawAiInvalidOutput, "{url}");
            assert!(!err.message.contains(url) && !err.message.contains("private"));
        }
    }

    fn stub_response(headers: String, body_size: u64) -> Result<Vec<u8>, DrawAiError> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://localhost:{}", listener.local_addr().unwrap().port());
        let (done, finished) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = BufReader::new(&stream).lines().map_while(Result::ok);
            assert_eq!(request.next().unwrap(), "GET /image?sig=private HTTP/1.1");
            for header in request.take_while(|s| !s.is_empty()) {
                assert!(!header.to_ascii_lowercase().contains("authorization:"));
            }
            write!(stream, "HTTP/1.1 {headers}\r\nConnection: close\r\n\r\n").unwrap();
            std::io::copy(&mut std::io::repeat(1).take(body_size), &mut stream).unwrap();
            done.send(()).unwrap();
        });
        let result = image_bytes(
            &base,
            &format!("{base}/image?sig=private"),
            Instant::now() + Duration::from_secs(10),
        );
        finished.recv_timeout(Duration::from_secs(5)).unwrap();
        result
    }

    #[test]
    fn localhost_stub_download_has_no_auth_and_does_not_follow_redirects() {
        assert_eq!(stub_response("200 OK".into(), 3).unwrap(), [1; 3]);
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let location = format!("http://{}/elsewhere", probe.local_addr().unwrap());
        let err = stub_response(format!("302 Found\r\nLocation: {location}"), 0).unwrap_err();
        assert_eq!(err.code, DrawAiErrorCode::DrawAiUpstreamFailed);
        assert!(!err.message.contains("private"));
        probe.set_nonblocking(true).unwrap();
        assert_eq!(
            probe.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn enforces_byte_limit_with_and_without_content_length() {
        let size = DRAW_AI_MAX_IMAGE_BYTES as u64 + 1;
        let declared = stub_response(format!("200 OK\r\nContent-Length: {size}"), 0).unwrap_err();
        let streamed = stub_response("200 OK".into(), size).unwrap_err();
        assert_eq!(declared.code, DrawAiErrorCode::DrawAiInvalidOutput);
        assert_eq!(declared, streamed);
    }

    #[test]
    fn download_uses_only_the_remaining_upstream_budget() {
        let stalled = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/image", stalled.local_addr().unwrap());
        let budget = Duration::from_millis(150);
        let start = Instant::now();
        let err = image_bytes(&url, &url, start + budget).unwrap_err();
        assert_eq!(err.code, DrawAiErrorCode::DrawAiUpstreamTimeout);
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
