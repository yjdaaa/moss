use super::*;

#[test]
fn list_models_normalizes_section_urls_deduplicates_and_hides_secrets() {
    assert_eq!(models_list_url(" https://h/v1/ "), "https://h/v1/models");
    assert_eq!(
        models_list_url("https://h/v1/chat/completions"),
        "https://h/v1/models"
    );
    assert_eq!(
        models_list_url("https://h/v1/audio/transcriptions/"),
        "https://h/v1/models"
    );
    assert_eq!(
        models_list_url("https://h/v1/audio/speech"),
        "https://h/v1/models"
    );
    assert_eq!(
        models_list_url("https://h/v1/models/"),
        "https://h/v1/models"
    );

    // 不要求提前填模型名或音色
    let asr_input = SectionInput {
        url: "https://h/v1/audio/transcriptions".into(),
        api_key: "sk-list-secret".into(),
        ..Default::default()
    };
    let req = resolve_list_request(Section::Asr, &asr_input).unwrap();
    assert_eq!(req.url, "https://h/v1/models");
    assert!(!format!("{req:?}").contains("sk-list-secret"));

    let reply = br#"{"object":"list","data":[{"id":"Qwen/Qwen2.5-7B-Instruct","type":"text","sub_type":"chat"},{"id":"FunAudioLLM/SenseVoiceSmall","type":"audio","sub_type":"asr"},{"id":"Qwen/Qwen2.5-7B-Instruct"},{"id":"  "},{"id":"bad\nname"},{"id":"MOSS/TTS-1","supported_endpoints":["/v1/audio/speech"]}]}"#;
    let (base, rx) = serve_once(
        "HTTP/1.1 200 OK",
        "Content-Type: application/json\r\n",
        reply.to_vec(),
    );
    let req = resolve_list_request(
        Section::Asr,
        &input(
            &format!("{base}/v1/audio/transcriptions"),
            "sk-list-secret",
            "",
        ),
    )
    .unwrap();
    let result = list_models(&req);
    assert!(result.ok, "{result:?}");
    assert_eq!(
        result.models,
        vec![
            "Qwen/Qwen2.5-7B-Instruct",
            "FunAudioLLM/SenseVoiceSmall",
            "MOSS/TTS-1"
        ]
    );
    assert_eq!(
        result.model_sections.get("Qwen/Qwen2.5-7B-Instruct"),
        Some(&vec![Section::Llm])
    );
    assert_eq!(
        result.model_sections.get("FunAudioLLM/SenseVoiceSmall"),
        Some(&vec![Section::Asr])
    );
    assert_eq!(
        result.model_sections.get("MOSS/TTS-1"),
        Some(&vec![Section::Tts])
    );
    let received = rx.recv().unwrap();
    assert!(
        received.head.starts_with("GET /v1/models "),
        "{}",
        received.head
    );
    assert!(
        received
            .head
            .to_ascii_lowercase()
            .contains("authorization: bearer sk-list-secret")
    );
    assert!(
        !serde_json::to_string(&result)
            .unwrap()
            .contains("sk-list-secret")
    );

    // 豆包流式直接返回常用资源 ID 候选，不发 HTTP 请求
    let doubao_req = resolve_list_request(
        Section::Asr,
        &SectionInput {
            kind: ProviderKind::Doubao,
            ..Default::default()
        },
    )
    .unwrap();
    let doubao_res = list_models(&doubao_req);
    assert!(doubao_res.ok);
    assert!(doubao_res.models.contains(&DOUBAO_ASR_RESOURCE.to_owned()));
}

#[test]
fn cline_wrapped_payloads_402_hint_and_subscription_models_work() {
    assert!(is_cline_api_url("https://api.cline.bot/api/v1"));
    assert!(is_cline_api_url("https://API.CLINE.BOT/api/v1/models"));
    assert!(!is_cline_api_url("https://api.openai.com/v1"));
    assert!(!is_cline_api_url(
        "https://evil-api.cline.bot.example.com/v1"
    ));

    let merged = prepend_cline_pass_models(vec![
        "deepseek/deepseek-v4.1-flash-1017".into(),
        "cline-pass/deepseek-v4.1-flash".into(),
    ]);
    assert_eq!(merged[0], "cline-pass/deepseek-v4.1-flash");
    assert!(merged.contains(&"cline-pass/deepseek-v4.1-flash-1017".to_owned()));
    assert_eq!(
        merged
            .iter()
            .filter(|m| m.as_str() == "cline-pass/deepseek-v4.1-flash")
            .count(),
        1
    );
    assert_eq!(merged.last().unwrap(), "deepseek/deepseek-v4.1-flash-1017");

    // 非流式 `{ success: true, data: { choices: [...] } }` 包裹结构兼容解析
    let wrapped = br#"{"success":true,"data":{"choices":[{"message":{"role":"assistant","tool_calls":[{"id":"1","type":"function","function":{"name":"get_time","arguments":"{}"}}]}}]}}"#;
    let (base, _rx) = serve_once(
        "HTTP/1.1 200 OK",
        "Content-Type: application/json\r\n",
        wrapped.to_vec(),
    );
    let resolved = resolve(
        Section::Llm,
        &input(
            &format!("{base}/api/v1"),
            "sk-cline-secret",
            "cline-pass/deepseek-v4.1-flash",
        ),
    )
    .unwrap()
    .unwrap();
    let result = test_section(&resolved);
    assert!(result.ok, "{result:?}");

    // 嵌套模型列表 `{ success: true, data: { data: [...] } }` 兼容解析
    let wrapped_models =
        br#"{"success":true,"data":{"object":"list","data":[{"id":"cline-pass/kimi-k3"}]}}"#;
    let (base, _rx) = serve_once(
        "HTTP/1.1 200 OK",
        "Content-Type: application/json\r\n",
        wrapped_models.to_vec(),
    );
    let req = resolve_list_request(
        Section::Llm,
        &input(&format!("{base}/api/v1"), "sk-cline-secret", ""),
    )
    .unwrap();
    let listed = list_models(&req);
    assert!(listed.ok, "{listed:?}");
    assert_eq!(listed.models, vec!["cline-pass/kimi-k3"]);

    // HTTP 402 提示使用订阅前缀，且绝不泄露密钥
    let err_402 =
        br#"{"error":{"message":"Insufficient balance. Your Cline Credits balance is $-0.05"}}"#;
    let (base, _rx) = serve_once(
        "HTTP/1.1 402 Payment Required",
        "Content-Type: application/json\r\n",
        err_402.to_vec(),
    );
    let resolved = resolve(
        Section::Llm,
        &input(
            &format!("{base}/api/v1"),
            "sk-cline-secret",
            "deepseek/deepseek-v4.1-flash-1017",
        ),
    )
    .unwrap()
    .unwrap();
    let failed = test_section(&resolved);
    assert!(!failed.ok);
    assert!(failed.detail.contains("cline-pass/"), "{failed:?}");
    assert!(!failed.detail.contains("sk-cline-secret"));

    // 纯大模型网关（Cline / OpenRouter / DeepSeek 等）在语音识别或语音合成中直接拒绝，不拼凑虚假的 /audio/transcriptions
    let asr_cline_err = resolve_builtin(
        Section::Asr,
        &input(
            "https://api.cline.bot/api/v1",
            "sk-cline-secret",
            "cline-pass/deepseek-v4.1-flash",
        ),
    )
    .unwrap_err();
    assert!(
        asr_cline_err.contains("仅提供大模型对话接口"),
        "{asr_cline_err}"
    );
    let list_cline_err = resolve_list_request(
        Section::Asr,
        &input("https://api.cline.bot/api/v1", "sk-cline-secret", ""),
    )
    .unwrap_err();
    assert!(
        list_cline_err.contains("仅提供大模型对话接口"),
        "{list_cline_err}"
    );
}

#[test]
fn qwen_maas_wrapped_urls_plan_fallbacks_pagination_and_auth_hints_work() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    // 1. 多行折行地址清理、大写协议头统一与裸千问/百炼域名幂等补齐 `/compatible-mode/v1`
    assert_eq!(
        llm_base_url("https://maas.qianwenaiapi.com/compatible-mo\n  de/v1"),
        "https://maas.qianwenaiapi.com/compatible-mode/v1"
    );
    assert_eq!(
        models_list_url("https://maas.qianwenaiapi.com/compatible-mo\n  de/v1"),
        "https://maas.qianwenaiapi.com/compatible-mode/v1/models"
    );
    assert_eq!(
        llm_base_url("HTTPS://maas.qianwenaiapi.com"),
        "https://maas.qianwenaiapi.com/compatible-mode/v1"
    );
    assert_eq!(
        llm_base_url("https://maas.qianwenaiapi.com/chat/completions"),
        "https://maas.qianwenaiapi.com/compatible-mode/v1"
    );
    assert_eq!(
        models_list_url("https://maas.qianwenaiapi.com/models"),
        "https://maas.qianwenaiapi.com/compatible-mode/v1/models"
    );
    assert_eq!(
        models_list_url("https://token-plan.maas.qianwenaiapi.com/"),
        "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1/models"
    );
    assert_eq!(
        paginated_models_url(
            "https://h/v1/models?foo=bar&limit=50&after_id=old",
            "qwen3.8-max"
        )
        .as_deref(),
        Some("https://h/v1/models?foo=bar&limit=1000&after_id=qwen3.8-max")
    );
    assert!(is_alibaba_token_plan_url(
        "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1"
    ));
    assert!(is_alibaba_token_plan_url(
        "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1"
    ));
    assert!(!is_alibaba_token_plan_url(
        "https://maas.qianwenaiapi.com/compatible-mode/v1"
    ));
    assert!(is_ark_plan_url(
        "https://ark.cn-beijing.volces.com/api/coding/v3"
    ));
    assert!(is_ark_plan_url(
        "https://ark.cn-beijing.volces.com/api/plan/v3"
    ));

    // 2. sk-sp- 套餐密钥与按量地址混填诊断（绝不回显密钥）
    let fake_plan_key = "sk-sp-fake-plan";
    let hint_plan_on_payg = token_plan_auth_hint(
        "https://maas.qianwenaiapi.com/compatible-mode/v1",
        fake_plan_key,
    )
    .unwrap();
    assert!(hint_plan_on_payg.contains("token-plan.maas.qianwenaiapi.com"));
    assert!(!hint_plan_on_payg.contains(fake_plan_key));

    let fake_payg_key = "fake-payg-key";
    let hint_payg_on_plan = token_plan_auth_hint(
        "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
        fake_payg_key,
    )
    .unwrap();
    assert!(hint_payg_on_plan.contains("maas.qianwenaiapi.com"));
    assert!(!hint_payg_on_plan.contains(fake_payg_key));

    // 3. 裸地址 `/models` 404 自动回退 `/v1/models`，并支持 `has_more` + `last_id` 分页及 `modalities` 分类
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (head_tx, head_rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for step in 0..3 {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]).to_string();
            let _ = head_tx.send(head);
            let (status, body) = match step {
                0 => ("404 Not Found", r#"{"error":"not found"}"#),
                1 => (
                    "200 OK",
                    r#"{"object":"list","has_more":true,"last_id":"qwen3.8-max","data":[{"id":"qwen3.8-max","modalities":{"input":["text"],"output":["text"]}},{"id":"qwen-image-2.0","domain":"image"}]}"#,
                ),
                _ => (
                    "200 OK",
                    r#"{"object":"list","has_more":false,"data":[{"id":"qwen3.8-flash","input_modalities":["text","image","audio"],"output_modalities":["text"]},{"id":"whisper-large","input_modalities":["audio"],"output_modalities":["text"]},{"id":"decision-model-preview","kind":"decision","modalities":{"input":["text"],"output":["text"]}}]}"#,
                ),
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    let req = resolve_list_request(
        Section::Llm,
        &input(&format!("http://127.0.0.1:{port}"), "fake-key", ""),
    )
    .unwrap();
    let listed = list_models(&req);
    assert!(listed.ok, "{listed:?}");
    assert_eq!(
        listed.models,
        vec![
            "qwen3.8-max",
            "qwen-image-2.0",
            "qwen3.8-flash",
            "whisper-large",
            "decision-model-preview"
        ]
    );
    assert_eq!(
        listed.model_sections.get("qwen3.8-max"),
        Some(&vec![Section::Llm])
    );
    assert_eq!(listed.model_sections.get("qwen-image-2.0"), Some(&vec![]));
    assert_eq!(
        listed.model_sections.get("decision-model-preview"),
        Some(&vec![])
    );
    // 能听音频 / 看图、出文本的多模态对话模型：留在大模型（Llm）列表，同时也留在语音识别（与原先一致）
    assert_eq!(
        listed.model_sections.get("qwen3.8-flash"),
        Some(&vec![Section::Llm, Section::Asr])
    );
    // 只填了裸地址、靠 /v1/models 读到列表：提示改用带 /v1 的地址，否则对话会 404
    assert_eq!(
        listed.suggested_url.as_deref(),
        Some(format!("http://127.0.0.1:{port}/v1").as_str())
    );
    assert!(listed.detail.contains("/v1"), "{}", listed.detail);
    assert_eq!(
        listed.model_sections.get("whisper-large"),
        Some(&vec![Section::Asr])
    );
    let h0 = head_rx.recv().unwrap();
    let h1 = head_rx.recv().unwrap();
    let h2 = head_rx.recv().unwrap();
    assert!(h0.starts_with("GET /models "), "{h0}");
    assert!(
        h0.to_ascii_lowercase().contains("user-agent: moss/"),
        "{h0}"
    );
    assert!(
        h0.to_ascii_lowercase().contains("accept: application/json"),
        "{h0}"
    );
    assert!(h1.starts_with("GET /v1/models "), "{h1}");
    assert!(
        h2.starts_with("GET /v1/models?limit=1000&after_id=qwen3.8-max "),
        "{h2}"
    );
}

#[test]
fn n166_xiaozhi_bench_llm_presets_are_included_per_provider_without_changing_defaults() {
    // 1. 阿里百炼 / 千问按量预设与 Token Plan 套餐预设均含小智测速报告对应模型，且不删原有预设
    for model in ["qwen3-8b", "qwen3.6-flash", "qwen-flash-2025-07-28"] {
        assert!(
            DASHSCOPE_LLM_PRESET_MODELS.contains(&model),
            "DASHSCOPE_LLM_PRESET_MODELS 缺少 {model}"
        );
        assert!(
            ALIBABA_TOKEN_PLAN_MODELS.contains(&model),
            "ALIBABA_TOKEN_PLAN_MODELS 缺少 {model}"
        );
    }
    assert_eq!(DASHSCOPE_LLM_PRESET_MODELS[0], "qwen3.8-flash");
    assert!(DASHSCOPE_LLM_PRESET_MODELS.contains(&"qwen-plus"));
    assert_eq!(ALIBABA_TOKEN_PLAN_MODELS[0], "auto");
    assert!(ALIBABA_TOKEN_PLAN_MODELS.contains(&"qwen4-max"));

    // 2. 火山方舟按量预设与套餐预设均含 doubao-seed-2-0-mini-260215，保留原有预设
    assert!(ARK_LLM_PRESET_MODELS.contains(&"doubao-seed-2-0-mini-260215"));
    assert!(ARK_PLAN_MODELS.contains(&"doubao-seed-2-0-mini-260215"));
    assert_eq!(ARK_PLAN_MODELS[0], "ark-code-latest");
    assert!(ARK_PLAN_MODELS.contains(&"doubao-seed-2.0-mini"));
    assert!(ARK_PLAN_MODELS.contains(&"deepseek-v4-flash"));

    // 3. 地址归属严格区分按量与套餐，且不给月之暗面 / DeepSeek / 智谱凭空新增服务商预设
    assert!(is_alibaba_llm_url(
        "https://dashscope.aliyuncs.com/compatible-mode/v1"
    ));
    assert!(is_alibaba_llm_url(
        "https://maas.qianwenaiapi.com/compatible-mode/v1"
    ));
    assert!(!is_alibaba_llm_url(
        "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1"
    ));
    assert!(is_ark_llm_url("https://ark.cn-beijing.volces.com/api/v3"));
    assert!(!is_ark_llm_url(
        "https://ark.cn-beijing.volces.com/api/coding/v3"
    ));
    for other in [
        "https://api.moonshot.cn/v1",
        "https://api.deepseek.com/v1",
        "https://open.bigmodel.cn/api/paas/v4",
    ] {
        assert!(!is_alibaba_llm_url(other), "{other}");
        assert!(!is_alibaba_token_plan_url(other), "{other}");
        assert!(!is_ark_llm_url(other), "{other}");
        assert!(!is_ark_plan_url(other), "{other}");
    }

    // 4. 置顶合并去重：远端返回同名模型不重复，远端其余模型保留在后
    let merged_alibaba = prepend_preset_models(
        &DASHSCOPE_LLM_PRESET_MODELS,
        vec!["qwen-flash-2025-07-28".into(), "qwen-long".into()],
    );
    assert_eq!(
        merged_alibaba
            .iter()
            .filter(|m| m.as_str() == "qwen-flash-2025-07-28")
            .count(),
        1
    );
    assert_eq!(merged_alibaba.last().unwrap(), "qwen-long");

    // 5. 默认模型与新装默认配置完全不受影响
    assert_eq!(crate::settings::BuiltinModels::default().llm, None);
    assert_eq!(
        crate::settings::VoiceSettings::default().builtin_models.llm,
        None
    );
    assert_eq!(
        crate::settings::VoiceSettings::new_install()
            .builtin_models
            .llm,
        None
    );
    assert_eq!(DASHSCOPE_TTS_MODEL, "qwen-audio-3.1-tts-flash");
    assert_eq!(DOUBAO_ASR_RESOURCE, "volc.bigasr.sauc.duration");
    assert_eq!(DOUBAO_TTS_RESOURCE, "seed-tts-2.0");
}

#[test]
fn n190_jev_decisions_and_models_list_urls_match_openrouter_and_custom_relays() {
    assert_eq!(
        normalize_jev_decisions_url("").unwrap(),
        "https://openrouter.ai/api/alpha/decisions"
    );
    assert_eq!(
        normalize_jev_decisions_url("https://openrouter.ai").unwrap(),
        "https://openrouter.ai/api/alpha/decisions"
    );
    assert_eq!(
        normalize_jev_decisions_url("https://openrouter.ai/").unwrap(),
        "https://openrouter.ai/api/alpha/decisions"
    );
    assert_eq!(
        normalize_jev_decisions_url("https://relay.example.com/v1").unwrap(),
        "https://relay.example.com/v1/decisions"
    );

    assert_eq!(
        jev_models_list_url(DEFAULT_JEV_DECISIONS_URL),
        "https://openrouter.ai/api/v1/models"
    );
    assert_eq!(
        jev_models_list_url("https://openrouter.ai/api/alpha/decisions/"),
        "https://openrouter.ai/api/v1/models"
    );
    assert_eq!(
        jev_models_list_url(""),
        "https://openrouter.ai/api/v1/models"
    );
    assert_eq!(
        jev_models_list_url("https://relay.example.com/v1/decisions"),
        "https://relay.example.com/v1/models"
    );
    assert_eq!(
        jev_models_list_url(DEFAULT_LOCAL_LAYA_DECISIONS_URL),
        "http://127.0.0.1:18090/v1/models"
    );
}

#[test]
fn typesafe_jev_url_normalization_models_listing_and_model_validation() {
    use laser_runtime::jev_feedback::OfficialCloudJevOrigin;
    assert_eq!(
        OfficialCloudJevOrigin::from_url("https://api.typesafe.ai"),
        Some(OfficialCloudJevOrigin::TypeSafe)
    );
    assert_eq!(
        OfficialCloudJevOrigin::from_url("https://api.typesafe.ai/v1/systemone"),
        Some(OfficialCloudJevOrigin::TypeSafe)
    );
    assert_ne!(
        OfficialCloudJevOrigin::from_url("http://api.typesafe.ai/v1/systemone"),
        Some(OfficialCloudJevOrigin::TypeSafe)
    );
    assert_ne!(
        OfficialCloudJevOrigin::from_url("https://api.typesafe.ai:8443/v1/systemone"),
        Some(OfficialCloudJevOrigin::TypeSafe)
    );
    assert_eq!(
        OfficialCloudJevOrigin::from_url("https://openrouter.ai/api/alpha/decisions"),
        Some(OfficialCloudJevOrigin::OpenRouter)
    );

    // TypeSafe 官方地址必须补全为 /v1/systemone（绝不拼成 /api/alpha/decisions 或 /decisions）
    for raw in [
        "https://api.typesafe.ai",
        "https://api.typesafe.ai/",
        "https://api.typesafe.ai/v1",
        "https://api.typesafe.ai/v1/",
        "https://api.typesafe.ai/v1/systemone",
        "https://api.typesafe.ai/v1/systemone/",
        "https://api.typesafe.ai/systemone",
        "https://api.typesafe.ai/v1/models",
        "https://API.TYPESAFE.AI/v1",
    ] {
        assert_eq!(
            normalize_jev_decisions_url(raw).unwrap(),
            DEFAULT_TYPESAFE_SYSTEMONE_URL,
            "raw={raw}"
        );
    }
    assert!(normalize_jev_decisions_url("http://api.typesafe.ai/v1").is_err());

    assert_eq!(
        jev_models_list_url(DEFAULT_TYPESAFE_SYSTEMONE_URL),
        "https://api.typesafe.ai/v1/models"
    );
    assert_eq!(
        jev_models_list_url("https://api.typesafe.ai"),
        "https://api.typesafe.ai/v1/models"
    );
    assert_eq!(
        jev_models_list_url("https://api.typesafe.ai/v1"),
        "https://api.typesafe.ai/v1/models"
    );

    // 未填密钥时，TypeSafe 返回完整的官方决策预设。
    let ts_list = list_jev_models("https://api.typesafe.ai/v1/models", None);
    assert_eq!(ts_list["ok"], true);
    assert_eq!(
        ts_list["models"],
        serde_json::json!([
            "jev-latest",
            "jev-preview",
            "jev-1.16.0",
            "jev-1.14.0",
            "jev-1.13.0"
        ])
    );

    // TypeSafe 不应作为语音识别 / 语音合成网关放行
    let ts_asr_err = resolve_builtin(
        Section::Asr,
        &input("https://api.typesafe.ai/v1", "ts-key", "jev-latest"),
    )
    .unwrap_err();
    assert!(ts_asr_err.contains("TypeSafe"), "{ts_asr_err}");

    // validate_jev_model 同时接受 jev-*、typesafe/jev-* 与本地模型，拒绝非法格式
    assert_eq!(
        crate::settings::validate_jev_model(" jev-latest ").unwrap(),
        "jev-latest"
    );
    assert_eq!(
        crate::settings::validate_jev_model("jev-1.14_rc1").unwrap(),
        "jev-1.14_rc1"
    );
    assert_eq!(
        crate::settings::validate_jev_model(&format!("jev-{}", "a".repeat(60))).unwrap(),
        format!("jev-{}", "a".repeat(60))
    );
    assert_eq!(
        crate::settings::validate_jev_model("typesafe/jev-1.14").unwrap(),
        "typesafe/jev-1.14"
    );
    assert_eq!(
        crate::settings::validate_jev_model("onejev_1_6_0_8b").unwrap(),
        "onejev_1_6_0_8b"
    );
    for bad in [
        "jev-",
        "jev-../x",
        "jev-a/b",
        "jev-a..b",
        &format!("jev-{}", "a".repeat(61)),
        "JEV-latest",
        "openai/gpt-4o",
    ] {
        assert!(
            crate::settings::validate_jev_model(bad).is_err(),
            "应拒绝非法 Jev 模型: {bad}"
        );
    }

    // test_jev_decisions 在未发网前即拦截官方端点与模型前缀错配，以及缺密钥提示
    let mismatch_ts = test_jev_decisions(
        DEFAULT_TYPESAFE_SYSTEMONE_URL,
        "ts-fake-key",
        "typesafe/jev-1.14",
    );
    assert_eq!(mismatch_ts["ok"], false);
    assert!(
        mismatch_ts["detail"].as_str().unwrap().contains("TypeSafe"),
        "{mismatch_ts}"
    );
    assert!(!mismatch_ts.to_string().contains("ts-fake-key"));

    let mismatch_or = test_jev_decisions(DEFAULT_JEV_DECISIONS_URL, "or-fake-key", "jev-latest");
    assert_eq!(mismatch_or["ok"], false);
    assert!(
        mismatch_or["detail"]
            .as_str()
            .unwrap()
            .contains("OpenRouter"),
        "{mismatch_or}"
    );

    let missing_ts_key = test_jev_decisions(DEFAULT_TYPESAFE_SYSTEMONE_URL, "", "jev-latest");
    assert_eq!(missing_ts_key["ok"], false);
    assert!(
        missing_ts_key["detail"]
            .as_str()
            .unwrap()
            .contains("TypeSafe"),
        "{missing_ts_key}"
    );
}
