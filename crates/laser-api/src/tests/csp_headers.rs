use super::*;

#[test]
fn html_routes_carry_csp_and_static_and_preview_carry_nosniff() {
    let dir = tempfile::tempdir().expect("tempdir");
    let previews = dir.path().join("previews");
    std::fs::create_dir_all(&previews).unwrap();
    let sample_png = previews.join("sample.png");
    let sample_webp = previews.join("sample.webp");
    std::fs::write(&sample_png, b"\x89PNG\r\n\x1a\n").unwrap();
    std::fs::write(&sample_webp, b"RIFF\x00\x00\x00\x00WEBP").unwrap();

    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_preview_roots(vec![previews]);

    let expected_csp = format!(
        "Content-Security-Policy: {}\r\n",
        crate::http::UI_CONTENT_SECURITY_POLICY
    );
    let split_head = |raw: &[u8]| -> String {
        let sep = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        String::from_utf8_lossy(&raw[..sep + 2]).into_owned()
    };

    for route in [
        "/",
        "/draw",
        "/device/twin",
        "/device/camera",
        "/device/voice",
        "/settings",
    ] {
        // 本机回环与局域网访问同一页面均携带 CSP 与 nosniff
        let local_raw = service
            .handle_http(format!("GET {route} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").as_bytes());
        let local_head = split_head(&local_raw);
        assert!(
            local_head.starts_with("HTTP/1.1 200 OK"),
            "{route}: {local_head}"
        );
        assert!(local_head.contains(&expected_csp), "{route}: {local_head}");
        assert!(
            local_head.contains("X-Content-Type-Options: nosniff\r\n"),
            "{route}"
        );

        let lan_raw = service.handle_http_from(
            format!("GET {route} HTTP/1.1\r\nHost: 192.0.2.10:9666\r\n\r\n").as_bytes(),
            false,
            "192.0.2.20",
            None,
        );
        let lan_head = split_head(&lan_raw);
        assert!(
            lan_head.starts_with("HTTP/1.1 200 OK"),
            "lan {route}: {lan_head}"
        );
        assert!(lan_head.contains(&expected_csp), "lan {route}: {lan_head}");
        assert!(
            lan_head.contains("X-Content-Type-Options: nosniff\r\n"),
            "lan {route}"
        );
    }

    // 页面实际引用的脚本与样式均带 nosniff 且 MIME 准确，不附加 HTML CSP。
    // 只查首页引用的文件，不写死文件名，前端产物新旧都适用；字体分片由 csp-headers.browser.mjs 用真实构建验证
    let home_raw = service.handle_http(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
    let home_html = String::from_utf8_lossy(&home_raw);
    let assets: Vec<_> = home_html
        .split('"')
        .filter(|part| part.starts_with("/assets/"))
        .filter_map(|route| {
            let mime = match route.rsplit_once('.')?.1 {
                "js" => "text/javascript; charset=utf-8",
                "css" => "text/css; charset=utf-8",
                _ => return None,
            };
            Some((route, mime))
        })
        .collect();
    assert!(
        assets.iter().any(|(route, _)| route.ends_with(".js"))
            && assets.iter().any(|(route, _)| route.ends_with(".css")),
        "首页应引用构建后的脚本与样式：{assets:?}"
    );
    assert_eq!(embedded_content_type("a.woff2"), "font/woff2");
    for (asset_route, expected_mime) in assets {
        let raw = service.handle_http(
            format!("GET {asset_route} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").as_bytes(),
        );
        let head = split_head(&raw);
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{asset_route}: {head}");
        assert!(
            head.contains(&format!("Content-Type: {expected_mime}\r\n")),
            "{asset_route}: {head}"
        );
        assert!(
            head.contains("X-Content-Type-Options: nosniff\r\n"),
            "{asset_route}: {head}"
        );
        assert!(
            !head.contains("Content-Security-Policy:"),
            "{asset_route}: {head}"
        );
    }

    // /preview 响应（含 png / webp）带 nosniff 与准确 Content-Type
    for (name, mime) in [("sample.png", "image/png"), ("sample.webp", "image/webp")] {
        let raw = service.handle_http(
            format!("GET /preview?path={name} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").as_bytes(),
        );
        let head = split_head(&raw);
        assert!(
            head.starts_with("HTTP/1.1 200 OK"),
            "/preview {name}: {head}"
        );
        assert!(
            head.contains(&format!("Content-Type: {mime}\r\n")),
            "/preview {name}: {head}"
        );
        assert!(
            head.contains("X-Content-Type-Options: nosniff\r\n"),
            "/preview {name}: {head}"
        );
    }
}
