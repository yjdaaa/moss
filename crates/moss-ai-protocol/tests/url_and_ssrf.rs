use moss_ai_protocol::registry::ProviderProtocolFamily;
use moss_ai_protocol::ssrf::{
    MediaUrlKind, allowed_resolved_addresses, is_approved_loopback_media_path, is_loopback_host,
    is_public_ip, validate_media_download_url,
};
use moss_ai_protocol::url::{
    UrlValidationError, chat_only_gateway_name, clean_url_input, compute_binding_scope,
    compute_effective_request_scope, dashscope_api_base_url, dashscope_image_gen_url,
    dashscope_multimodal_url, dashscope_task_url, dashscope_text2image_url, is_alibaba_compat_host,
    is_alibaba_llm_url, is_alibaba_token_plan_url, is_ark_llm_url, is_ark_plan_url,
    is_openrouter_https_url, is_typesafe_https_url, llm_base_url,
};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

#[test]
fn alibaba_and_ark_and_openrouter_classifiers_match_real_endpoints() {
    assert!(is_alibaba_compat_host("dashscope.aliyuncs.com"));
    assert!(is_alibaba_compat_host("dashscope-intl.aliyuncs.com"));
    assert!(is_alibaba_compat_host("maas.qianwenaiapi.com"));
    assert!(is_alibaba_compat_host("token-plan.maas.qianwenaiapi.com"));
    assert!(is_alibaba_compat_host(
        "token-plan.cn-beijing.maas.aliyuncs.com"
    ));
    assert!(!is_alibaba_compat_host(
        "dashscope.aliyuncs.com.evil.example"
    ));

    assert_eq!(
        clean_url_input("HTTPS://dashscope.aliyuncs.com/"),
        "https://dashscope.aliyuncs.com/compatible-mode/v1"
    );
    assert_eq!(
        llm_base_url("https://dashscope.aliyuncs.com/chat/completions"),
        "https://dashscope.aliyuncs.com/compatible-mode/v1"
    );

    assert!(is_alibaba_llm_url("https://dashscope.aliyuncs.com"));
    assert!(!is_alibaba_llm_url(
        "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1"
    ));
    assert!(is_alibaba_token_plan_url(
        "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1"
    ));
    assert!(is_alibaba_token_plan_url(
        "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1"
    ));

    assert!(is_ark_llm_url("https://ark.cn-beijing.volces.com/api/v3"));
    assert!(!is_ark_llm_url(
        "https://ark.cn-beijing.volces.com/api/coding/v3"
    ));
    assert!(is_ark_plan_url(
        "https://ark.cn-beijing.volces.com/api/coding/v3"
    ));

    assert!(is_openrouter_https_url("https://openrouter.ai/api/v1"));
    assert!(!is_openrouter_https_url("http://openrouter.ai/api/v1"));
    assert!(!is_openrouter_https_url(
        "https://openrouter.ai:8443/api/v1"
    ));
    assert!(!is_openrouter_https_url(
        "https://openrouter.ai.example/api/v1"
    ));
    assert!(!is_openrouter_https_url(
        "https://user:pass@openrouter.ai/api/v1"
    ));
    assert!(!is_openrouter_https_url("https://@openrouter.ai/api/v1"));

    assert!(is_typesafe_https_url("https://api.typesafe.ai"));
    assert!(is_typesafe_https_url("https://api.typesafe.ai/v1"));
    assert!(is_typesafe_https_url(
        "https://api.typesafe.ai/v1/systemone"
    ));
    assert!(is_typesafe_https_url(
        "https://API.TYPESAFE.AI:443/v1/systemone"
    ));
    for bad in [
        "http://api.typesafe.ai/v1/systemone",
        "https://typesafe.ai/v1/systemone",
        "https://sub.api.typesafe.ai/v1/systemone",
        "https://api.typesafe.ai:8443/v1/systemone",
        "https://api.typesafe.ai.evil.example/v1/systemone",
        "https://evil-api.typesafe.ai/v1/systemone",
        "https://user:pass@api.typesafe.ai/v1/systemone",
        "https://@api.typesafe.ai/v1/systemone",
        "https://api.typesafe.ai@evil.example/v1/systemone",
        r"https://api.typesafe.ai\@evil.example/v1",
        "https://openrouter.ai/api/alpha/decisions",
        "",
    ] {
        assert!(
            !is_typesafe_https_url(bad),
            "应拒绝非官方 TypeSafe 地址: {bad}"
        );
    }

    assert_eq!(
        chat_only_gateway_name("https://openrouter.ai/api/v1"),
        Some("OpenRouter")
    );
    assert_eq!(
        chat_only_gateway_name("https://api.typesafe.ai/v1/systemone"),
        Some("TypeSafe")
    );
    assert_eq!(
        chat_only_gateway_name("https://typesafe.ai/v1"),
        Some("TypeSafe")
    );
    assert_eq!(
        chat_only_gateway_name("https://api.deepseek.com/v1"),
        Some("DeepSeek 官方 API")
    );
    assert!(chat_only_gateway_name("https://ark.cn-beijing.volces.com/api/coding/v3").is_some());
    assert_eq!(
        chat_only_gateway_name("https://dashscope.aliyuncs.com/compatible-mode/v1"),
        None
    );
}

#[test]
fn dashscope_normalization_preserves_relay_tenant_prefix() {
    // 官方裸域与兼容地址
    assert_eq!(
        dashscope_api_base_url("https://dashscope.aliyuncs.com"),
        "https://dashscope.aliyuncs.com/api/v1"
    );
    assert_eq!(
        dashscope_api_base_url("https://dashscope.aliyuncs.com/compatible-mode/v1"),
        "https://dashscope.aliyuncs.com/api/v1"
    );
    // 多租户中转必须保留 `/tenant-a` 前缀（B2 核心修正）
    assert_eq!(
        dashscope_api_base_url("https://relay.example/tenant-a/compatible-mode/v1"),
        "https://relay.example/tenant-a/api/v1"
    );
    assert_eq!(
        dashscope_multimodal_url("https://relay.example/tenant-a/compatible-mode/v1"),
        "https://relay.example/tenant-a/api/v1/services/aigc/multimodal-generation/generation"
    );
    assert_eq!(
        dashscope_image_gen_url("https://relay.example/tenant-a/compatible-mode/v1"),
        "https://relay.example/tenant-a/api/v1/services/aigc/image-generation/generation"
    );
    assert_eq!(
        dashscope_text2image_url("https://relay.example/tenant-a/compatible-mode/v1"),
        "https://relay.example/tenant-a/api/v1/services/aigc/text2image/image-synthesis"
    );
    assert_eq!(
        dashscope_task_url(
            "https://relay.example/tenant-a/compatible-mode/v1",
            "task_01"
        )
        .unwrap(),
        "https://relay.example/tenant-a/api/v1/tasks/task_01"
    );
    assert_eq!(
        dashscope_task_url("https://dashscope.aliyuncs.com", "../secret"),
        Err(UrlValidationError::InvalidTaskId)
    );
}

#[test]
fn binding_scope_recomputes_from_effective_url_and_isolates_tenants_and_plans() {
    // 同一百炼供应商的兼容对话、同步多模态、万相 2.6 异步、万相 2.5 异步与任务轮询共享同一绑定范围
    let saved = compute_binding_scope(
        ProviderProtocolFamily::DashScope,
        "https://dashscope.aliyuncs.com/compatible-mode/v1",
    )
    .unwrap();
    assert_eq!(saved.canonical_origin, "https://dashscope.aliyuncs.com:443");
    assert_eq!(saved.approved_service_path_prefix, "");

    for req_url in [
        "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions",
        "https://dashscope.aliyuncs.com/api/v1/services/aigc/multimodal-generation/generation",
        "https://dashscope.aliyuncs.com/api/v1/services/aigc/image-generation/generation",
        "https://dashscope.aliyuncs.com/api/v1/services/aigc/text2image/image-synthesis",
        "https://dashscope.aliyuncs.com/api/v1/tasks/t_98765",
    ] {
        let actual =
            compute_effective_request_scope(ProviderProtocolFamily::DashScope, req_url).unwrap();
        assert_eq!(
            actual, saved,
            "同供应商合法请求应命中同一绑定范围: {req_url}"
        );
    }

    // 多租户中转 `/tenant-a` 与 `/tenant-b` 必须得到不同范围（即使同源）
    let tenant_a = compute_binding_scope(
        ProviderProtocolFamily::OpenAiCompat,
        "https://relay.example/tenant-a/v1",
    )
    .unwrap();
    let tenant_b = compute_effective_request_scope(
        ProviderProtocolFamily::OpenAiCompat,
        "https://relay.example/tenant-b/v1/chat/completions",
    )
    .unwrap();
    assert_ne!(tenant_a, tenant_b);
    assert_eq!(tenant_a.approved_service_path_prefix, "/tenant-a/v1");
    assert_eq!(tenant_b.approved_service_path_prefix, "/tenant-b/v1");

    // 火山方舟按量 vs Coding Plan 必须隔离
    let ark_payg = compute_binding_scope(
        ProviderProtocolFamily::OpenAiCompat,
        "https://ark.cn-beijing.volces.com/api/v3",
    )
    .unwrap();
    let ark_coding = compute_binding_scope(
        ProviderProtocolFamily::OpenAiCompat,
        "https://ark.cn-beijing.volces.com/api/coding/v3",
    )
    .unwrap();
    assert_ne!(ark_payg, ark_coding);

    // Gemini 允许列表分页 ?pageToken，但严禁任何 ?key= 查询串（I5）
    let gemini_saved = compute_binding_scope(
        ProviderProtocolFamily::GeminiNative,
        "https://generativelanguage.googleapis.com",
    )
    .unwrap();
    let gemini_list = compute_effective_request_scope(
        ProviderProtocolFamily::GeminiNative,
        "https://generativelanguage.googleapis.com/v1beta/models?pageToken=next_page",
    )
    .unwrap();
    let gemini_gen = compute_effective_request_scope(
        ProviderProtocolFamily::GeminiNative,
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash-image:generateContent",
    )
    .unwrap();
    assert_eq!(gemini_list, gemini_saved);
    assert_eq!(gemini_gen, gemini_saved);
    assert_eq!(
        compute_effective_request_scope(
            ProviderProtocolFamily::GeminiNative,
            "https://generativelanguage.googleapis.com/v1beta/models?key=secret_leaked",
        ),
        Err(UrlValidationError::ContainsSecretQueryParam)
    );

    // 本机回环支持 IPv6 [::1]，且 Ollama /v1 与 /api/show 同源匹配；禁止非回环 http:// 与 .. 路径穿越
    let ollama_v6 = compute_binding_scope(
        ProviderProtocolFamily::LocalGateway,
        "http://[::1]:11434/v1",
    )
    .unwrap();
    assert_eq!(ollama_v6.canonical_origin, "http://[::1]:11434");
    assert_eq!(ollama_v6.approved_service_path_prefix, "");
    let ollama_show = compute_effective_request_scope(
        ProviderProtocolFamily::LocalGateway,
        "http://[::1]:11434/api/show",
    )
    .unwrap();
    assert_eq!(ollama_show, ollama_v6);

    assert_eq!(
        compute_binding_scope(
            ProviderProtocolFamily::LocalGateway,
            "http://example.com/v1"
        ),
        Err(UrlValidationError::NonLoopbackHttpNotAllowed)
    );
    assert_eq!(
        compute_binding_scope(
            ProviderProtocolFamily::OpenAiCompat,
            "https://relay.example/tenant-a/../tenant-b/v1",
        ),
        Err(UrlValidationError::ContainsDotSegment)
    );
}

#[test]
fn ssrf_public_ip_whitelist_covers_30_plus_ipv4_and_ipv6_edge_cases() {
    let blocked_v4 = [
        Ipv4Addr::new(0, 0, 0, 0),
        Ipv4Addr::new(0, 1, 2, 3),
        Ipv4Addr::new(10, 0, 0, 1),
        Ipv4Addr::new(10, 255, 255, 254),
        Ipv4Addr::new(100, 64, 0, 1),
        Ipv4Addr::new(100, 127, 255, 254),
        Ipv4Addr::new(127, 0, 0, 1),
        Ipv4Addr::new(127, 0, 1, 1),
        Ipv4Addr::new(169, 254, 169, 254), // 云元数据
        Ipv4Addr::new(172, 16, 0, 1),
        Ipv4Addr::new(172, 31, 255, 254),
        Ipv4Addr::new(192, 0, 0, 1),
        Ipv4Addr::new(192, 0, 2, 1),
        Ipv4Addr::new(192, 31, 196, 1),
        Ipv4Addr::new(192, 52, 193, 1),
        Ipv4Addr::new(192, 88, 99, 1),
        Ipv4Addr::new(192, 168, 1, 1),
        Ipv4Addr::new(192, 175, 48, 1),
        Ipv4Addr::new(198, 18, 0, 1),
        Ipv4Addr::new(198, 19, 255, 254),
        Ipv4Addr::new(198, 51, 100, 1),
        Ipv4Addr::new(203, 0, 113, 1),
        Ipv4Addr::new(224, 0, 0, 1),
        Ipv4Addr::new(240, 0, 0, 1),
        Ipv4Addr::new(255, 255, 255, 255),
    ];
    for ip in blocked_v4 {
        assert!(!is_public_ip(IpAddr::V4(ip)), "应拦截特殊 IPv4: {ip}");
    }

    let allowed_v4 = [
        Ipv4Addr::new(1, 1, 1, 1),
        Ipv4Addr::new(8, 8, 8, 8),
        Ipv4Addr::new(47, 96, 1, 2),
        Ipv4Addr::new(100, 63, 255, 254),
        Ipv4Addr::new(100, 128, 0, 1),
    ];
    for ip in allowed_v4 {
        assert!(is_public_ip(IpAddr::V4(ip)), "应放行公网 IPv4: {ip}");
    }

    let blocked_v6: [Ipv6Addr; 10] = [
        "::".parse().unwrap(),
        "::1".parse().unwrap(),
        "::ffff:127.0.0.1".parse().unwrap(),
        "::ffff:169.254.169.254".parse().unwrap(),
        "fc00::1".parse().unwrap(),
        "fd12:3456::1".parse().unwrap(),
        "fe80::1".parse().unwrap(),
        "2001:db8::1".parse().unwrap(),       // 文档段
        "2001:0::1".parse().unwrap(),         // Teredo
        "2002:7f00:0001::1".parse().unwrap(), // 6to4
    ];
    for ip in blocked_v6 {
        assert!(!is_public_ip(IpAddr::V6(ip)), "应拦截特殊 IPv6: {ip}");
    }

    let allowed_v6: [Ipv6Addr; 2] = [
        "2606:4700:4700::1111".parse().unwrap(),
        "2408:4000::1".parse().unwrap(),
    ];
    for ip in allowed_v6 {
        assert!(is_public_ip(IpAddr::V6(ip)), "应放行公网单播 IPv6: {ip}");
    }

    // 混合解析结果（只要混入 1 个私网/非回环 IP 即整批拒绝）
    let mixed = [
        SocketAddr::from(([1, 1, 1, 1], 443)),
        SocketAddr::from(([10, 0, 0, 1], 443)),
    ];
    assert!(!allowed_resolved_addresses(&mixed, false));
    assert!(!allowed_resolved_addresses(&[], false));
    assert!(allowed_resolved_addresses(
        &[SocketAddr::from(([127, 0, 0, 1], 3425))],
        true
    ));
    assert!(is_loopback_host("[::1]"));
    assert!(is_loopback_host("LOCALHOST"));
}

#[test]
fn media_download_url_enforces_openrouter_inline_only_and_loopback_path_allowlist() {
    // OpenRouter（allow_external_https = false）严禁拉取任何公网外链
    assert!(
        validate_media_download_url(
            "https://openrouter.ai/api/v1",
            "https://cdn.example/out.png",
            false
        )
        .is_err()
    );
    // 百炼允许公网 HTTPS 对象存储
    let (_, kind) = validate_media_download_url(
        "https://dashscope.aliyuncs.com",
        "https://oss.example/signed/img.png?Expires=123",
        true,
    )
    .unwrap();
    assert_eq!(kind, MediaUrlKind::PublicHttps);

    // 本机回环同源且命中静态文件目录白名单放行（含 IPv6 [::1]）
    let (_, kind) = validate_media_download_url(
        "http://[::1]:3425/v1",
        "http://[::1]:3425/files/generated-1.png",
        false,
    )
    .unwrap();
    assert_eq!(kind, MediaUrlKind::SameOriginLoopback);

    // 跨端口回环或同源管理路径必须拦截（I3）
    assert!(
        validate_media_download_url(
            "http://127.0.0.1:3425/v1",
            "http://127.0.0.1:9666/files/secret.png",
            true
        )
        .is_err()
    );
    assert!(
        validate_media_download_url(
            "http://127.0.0.1:3425/v1",
            "http://127.0.0.1:3425/api/admin/shutdown",
            true
        )
        .is_err()
    );
    assert!(!is_approved_loopback_media_path("/files/../admin"));
    assert!(!is_approved_loopback_media_path("/files/%2e%2e/secret"));
    assert!(!is_approved_loopback_media_path("/files/"));
}

#[test]
fn malformed_special_scheme_and_backslash_dot_traversal_and_private_ip_literals_are_blocked() {
    // 缺少 `://` 或以反斜杠分隔主机与路径的畸形 URL 必须在 Url::parse 规整前被拦死
    for bad in [
        "https:/relay.example/tenant-a/../tenant-b/v1",
        "https:relay.example/tenant-a/../tenant-b/v1",
        r"https:\\relay.example/tenant-a/../tenant-b/v1",
        r"https://relay.example\tenant-a\..\tenant-b/v1",
        r"https://relay.example\..\tenant-b",
        "https://relay.example/tenant-a/./v1",
        "https://relay.example/tenant-a/%252e%252e/tenant-b/v1",
    ] {
        assert!(
            compute_binding_scope(ProviderProtocolFamily::OpenAiCompat, bad).is_err(),
            "应拦截畸形或跳转 URL: {bad}"
        );
        assert!(
            compute_effective_request_scope(ProviderProtocolFamily::OpenAiCompat, bad).is_err(),
            "出站范围重算应拦截畸形或跳转 URL: {bad}"
        );
    }

    // 媒体下载 URL 必须在 Url::parse 之前拦死折叠跳转、反斜杠、双重编码与非公网 IP 字面量
    for bad_media in [
        "http://127.0.0.1:3425/api/admin/../../files/out.png",
        r"http://127.0.0.1:3425/files\out.png",
        "http://127.0.0.1:3425/files/%252e%252e/secret.png",
        "https://169.254.169.254/latest/meta-data/",
        "https://127.0.0.2/a.png",
        "https://192.168.1.1/a.png",
        "https://2130706434/a.png",
        "https://[::ffff:127.0.0.1]/a.png",
        "https://sub.localhost/a.png",
    ] {
        assert!(
            validate_media_download_url("http://127.0.0.1:3425/v1", bad_media, true).is_err(),
            "应拦截非法媒体下载 URL: {bad_media}"
        );
    }

    // 合法公网 IP 字面量与含 `%2F` 对象键的公网签名下载链接（如 GCS）应放行；本机回环仍禁 `%2F`
    let (_, kind) = validate_media_download_url(
        "https://dashscope.aliyuncs.com",
        "https://1.1.1.1/a.png",
        true,
    )
    .unwrap();
    assert_eq!(kind, MediaUrlKind::PublicHttps);

    let (_, gcs_kind) = validate_media_download_url(
        "https://dashscope.aliyuncs.com",
        "https://storage.googleapis.com/download/storage/v1/b/demo-bucket/o/out%2F1.png?alt=media",
        true,
    )
    .unwrap();
    assert_eq!(gcs_kind, MediaUrlKind::PublicHttps);
    assert!(
        validate_media_download_url(
            "http://127.0.0.1:3425/v1",
            "http://127.0.0.1:3425/files/a%2Fb.png",
            true
        )
        .is_err()
    );

    // 多字节 UTF-8 中文输入不得触发字节边界切片 panic，应平滑返回错误
    assert_eq!(
        compute_binding_scope(ProviderProtocolFamily::DashScope, "阿里云百炼接口地址"),
        Err(UrlValidationError::InvalidScheme)
    );
    assert!(
        validate_media_download_url(
            "https://dashscope.aliyuncs.com",
            "阿里云百炼返回了中文错误说明",
            true
        )
        .is_err()
    );
}

#[test]
fn openrouter_and_compat_and_local_gateway_jev_decision_endpoints_match_binding_scope() {
    // 官方 OpenRouter 裸域、/api/v1、对话、图片与 Jev /api/alpha/decisions 全部归入同一范围
    let or_saved = compute_binding_scope(
        ProviderProtocolFamily::OpenRouter,
        "https://openrouter.ai/api/v1",
    )
    .unwrap();
    assert_eq!(or_saved.canonical_origin, "https://openrouter.ai:443");
    assert_eq!(or_saved.approved_service_path_prefix, "");

    for req in [
        "https://openrouter.ai",
        "https://openrouter.ai/api/v1/chat/completions",
        "https://openrouter.ai/api/v1/images",
        "https://openrouter.ai/api/v1/images/generations",
        "https://openrouter.ai/api/v1/key",
        "https://openrouter.ai/api/alpha/decisions",
    ] {
        let actual =
            compute_effective_request_scope(ProviderProtocolFamily::OpenRouter, req).unwrap();
        assert_eq!(actual, or_saved, "OpenRouter 合法子端点应匹配同范围: {req}");
    }

    // OpenRouter 多租户中转保留 /api/v1 之前的租户前缀
    let or_relay_a = compute_binding_scope(
        ProviderProtocolFamily::OpenRouter,
        "https://relay.example/tenant-a/api/v1",
    )
    .unwrap();
    let or_relay_b = compute_binding_scope(
        ProviderProtocolFamily::OpenRouter,
        "https://relay.example/tenant-b/api/v1",
    )
    .unwrap();
    assert_eq!(or_relay_a.approved_service_path_prefix, "/tenant-a");
    assert_ne!(or_relay_a, or_relay_b);

    // B1 租户路径碰撞回归：租户名恰好叫 images/models 时，绝不循环剥入租户前缀
    let or_tenant_plain = compute_binding_scope(
        ProviderProtocolFamily::OpenRouter,
        "https://relay.example/tenant/api/v1",
    )
    .unwrap();
    let or_tenant_images = compute_binding_scope(
        ProviderProtocolFamily::OpenRouter,
        "https://relay.example/tenant/images/api/v1",
    )
    .unwrap();
    assert_eq!(or_tenant_plain.approved_service_path_prefix, "/tenant");
    assert_eq!(
        or_tenant_images.approved_service_path_prefix,
        "/tenant/images"
    );
    assert_ne!(
        or_tenant_plain, or_tenant_images,
        "OpenRouter /tenant/images/api/v1 与 /tenant/api/v1 绝不可碰撞到同一范围"
    );
    assert_eq!(
        compute_effective_request_scope(
            ProviderProtocolFamily::OpenRouter,
            "https://relay.example/tenant/images/api/v1/images",
        )
        .unwrap(),
        or_tenant_images
    );
    assert_eq!(
        compute_effective_request_scope(
            ProviderProtocolFamily::OpenRouter,
            "https://relay.example/tenant/api/v1/images",
        )
        .unwrap(),
        or_tenant_plain
    );
    assert_ne!(
        compute_effective_request_scope(
            ProviderProtocolFamily::OpenRouter,
            "https://relay.example/tenant/api/v1/images",
        )
        .unwrap(),
        or_tenant_images
    );

    // 同类连坐：DashScope 与 LocalGateway 中租户名恰好叫 models 时亦不碰撞
    let ds_plain = compute_binding_scope(
        ProviderProtocolFamily::DashScope,
        "https://relay.example/tenant/compatible-mode/v1",
    )
    .unwrap();
    let ds_models = compute_binding_scope(
        ProviderProtocolFamily::DashScope,
        "https://relay.example/tenant/models/compatible-mode/v1",
    )
    .unwrap();
    assert_eq!(ds_plain.approved_service_path_prefix, "/tenant");
    assert_eq!(ds_models.approved_service_path_prefix, "/tenant/models");
    assert_ne!(ds_plain, ds_models);

    let lg_plain = compute_binding_scope(
        ProviderProtocolFamily::LocalGateway,
        "http://127.0.0.1:3000/tenant/v1",
    )
    .unwrap();
    let lg_models = compute_binding_scope(
        ProviderProtocolFamily::LocalGateway,
        "http://127.0.0.1:3000/tenant/models/v1",
    )
    .unwrap();
    assert_eq!(lg_plain.approved_service_path_prefix, "/tenant");
    assert_eq!(lg_models.approved_service_path_prefix, "/tenant/models");
    assert_ne!(lg_plain, lg_models);

    // OpenAiCompat 与 LocalGateway 的 /decisions 与 /systemone 决策端点匹配同供应商范围
    let compat_saved = compute_binding_scope(
        ProviderProtocolFamily::OpenAiCompat,
        "https://relay.example/tenant-a/v1",
    )
    .unwrap();
    assert_eq!(
        compute_effective_request_scope(
            ProviderProtocolFamily::OpenAiCompat,
            "https://relay.example/tenant-a/v1/decisions",
        )
        .unwrap(),
        compat_saved
    );
    assert_eq!(
        compute_effective_request_scope(
            ProviderProtocolFamily::OpenAiCompat,
            "https://relay.example/tenant-a/v1/systemone",
        )
        .unwrap(),
        compat_saved
    );

    let local_saved = compute_binding_scope(
        ProviderProtocolFamily::LocalGateway,
        "http://127.0.0.1:3425/v1",
    )
    .unwrap();
    assert_eq!(
        compute_effective_request_scope(
            ProviderProtocolFamily::LocalGateway,
            "http://127.0.0.1:3425/v1/systemone",
        )
        .unwrap(),
        local_saved
    );
    assert_eq!(
        compute_effective_request_scope(
            ProviderProtocolFamily::LocalGateway,
            "http://127.0.0.1:3425/v1/decisions",
        )
        .unwrap(),
        local_saved
    );

    // 官方 TypeSafe 裸域、/v1、/v1/systemone、/systemone、/v1/models 归入同一绑定范围，且单遍剥离不吞入租户前缀
    let ts_saved = compute_binding_scope(
        ProviderProtocolFamily::TypeSafe,
        "https://api.typesafe.ai/v1",
    )
    .unwrap();
    assert_eq!(ts_saved.canonical_origin, "https://api.typesafe.ai:443");
    assert_eq!(ts_saved.approved_service_path_prefix, "");
    assert_ne!(ts_saved, or_saved);

    assert_eq!(
        compute_binding_scope(ProviderProtocolFamily::TypeSafe, "https://api.typesafe.ai").unwrap(),
        ts_saved
    );
    assert_eq!(
        compute_binding_scope(
            ProviderProtocolFamily::TypeSafe,
            "https://api.typesafe.ai/v1/systemone",
        )
        .unwrap(),
        ts_saved
    );

    for req in [
        "https://api.typesafe.ai",
        "https://api.typesafe.ai/v1",
        "https://api.typesafe.ai/v1/systemone",
        "https://api.typesafe.ai/systemone",
        "https://api.typesafe.ai/v1/models",
        "https://api.typesafe.ai/models",
    ] {
        let actual =
            compute_effective_request_scope(ProviderProtocolFamily::TypeSafe, req).unwrap();
        assert_eq!(actual, ts_saved, "TypeSafe 合法子端点应匹配同范围: {req}");
    }

    // TypeSafe 多租户单遍路径隔离（租户名恰好叫 models / systemone 时不碰撞）
    let ts_plain = compute_binding_scope(
        ProviderProtocolFamily::TypeSafe,
        "https://relay.example/tenant/v1",
    )
    .unwrap();
    let ts_models = compute_binding_scope(
        ProviderProtocolFamily::TypeSafe,
        "https://relay.example/tenant/models/v1",
    )
    .unwrap();
    let ts_sys = compute_binding_scope(
        ProviderProtocolFamily::TypeSafe,
        "https://relay.example/tenant/systemone/v1",
    )
    .unwrap();
    assert_eq!(ts_plain.approved_service_path_prefix, "/tenant");
    assert_eq!(ts_models.approved_service_path_prefix, "/tenant/models");
    assert_eq!(ts_sys.approved_service_path_prefix, "/tenant/systemone");
    assert_ne!(ts_plain, ts_models);
    assert_ne!(ts_plain, ts_sys);
    assert_eq!(
        compute_effective_request_scope(
            ProviderProtocolFamily::TypeSafe,
            "https://relay.example/tenant/systemone/v1/systemone",
        )
        .unwrap(),
        ts_sys
    );
    assert_eq!(
        compute_effective_request_scope(
            ProviderProtocolFamily::TypeSafe,
            "https://relay.example/tenant/models/v1/models",
        )
        .unwrap(),
        ts_models
    );
}

#[test]
fn multimodal_tts_route_requires_a_model_family_boundary() {
    use moss_ai_protocol::url::{dashscope_tts_url_for_model, is_dashscope_multimodal_tts_model};

    let base = "https://relay.example/tenant/api/v1";
    for model in [
        "qwen3-tts",
        "qwen-tts",
        "qwen3-tts-flash",
        "vendor/Qwen-TTS-latest",
    ] {
        assert!(is_dashscope_multimodal_tts_model(model), "{model}");
        assert_eq!(
            dashscope_tts_url_for_model(base, model),
            dashscope_multimodal_url(base)
        );
    }
    for model in [
        "qwen3-ttsx",
        "qwen-tts2",
        "qwen3-tts-flash-realtime",
        "qwen-tts-realtime",
        "qwen-tts-filetrans",
    ] {
        assert!(!is_dashscope_multimodal_tts_model(model), "{model}");
    }
    assert_eq!(
        dashscope_tts_url_for_model(base, "qwen3-ttsx"),
        format!("{base}/services/audio/tts/SpeechSynthesizer")
    );
}
