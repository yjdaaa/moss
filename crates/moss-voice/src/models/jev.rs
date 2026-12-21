use super::*;

/// 严格判断目标地址是否属于官方 `https://api.typesafe.ai:443` 源（拒绝 `http://`、自定义端口、userinfo 与伪域名）。
pub fn is_typesafe_https_url(url: &str) -> bool {
    moss_ai_protocol::url::is_typesafe_https_url(url)
}

/// 规范化 Jev 决策服务地址：
/// - 留空使用 OpenRouter 官方 `/api/alpha/decisions`；
/// - TypeSafe 官方域名（`https://api.typesafe.ai`、`https://api.typesafe.ai/v1` 等）自动补全为 `https://api.typesafe.ai/v1/systemone`；
/// - 其他裸域名补 `/api/alpha/decisions`，带路径前缀（如 `https://.../v1`）补 `/decisions`（非回环禁止明文 HTTP 或内嵌账号密码）。
pub fn normalize_jev_decisions_url(raw: &str) -> Result<String, String> {
    let cleaned = clean_url_input(raw);
    if cleaned.is_empty() {
        return Ok(DEFAULT_JEV_DECISIONS_URL.to_owned());
    }
    validate_http_url(&cleaned)?;
    let parsed = reqwest::Url::parse(&cleaned).map_err(|_| "Jev 地址格式不正确".to_owned())?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("Jev 地址不能包含账号密码、查询参数或 # 片段".into());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "Jev 地址缺少主机名".to_owned())?
        .to_ascii_lowercase();
    let is_loopback = matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]" | "::1");
    if parsed.scheme() == "http" && !is_loopback {
        return Err(
            "云端 Jev 地址必须使用 https://（仅本机 127.0.0.1 / localhost 允许 http://）".into(),
        );
    }
    let trimmed = cleaned.trim_end_matches('/');
    if is_typesafe_https_url(trimmed) {
        let path = parsed.path().trim_end_matches('/');
        if path.is_empty()
            || path == "/v1"
            || path == "/v1/systemone"
            || path == "/systemone"
            || path == "/v1/models"
            || path == "/models"
        {
            return Ok(DEFAULT_TYPESAFE_SYSTEMONE_URL.to_owned());
        }
    }
    if trimmed.ends_with("/decisions") || trimmed.ends_with("/systemone") {
        return Ok(trimmed.to_owned());
    }
    for suffix in ["/chat/completions", "/models"] {
        if let Some(base) = trimmed.strip_suffix(suffix) {
            return Ok(format!("{}/decisions", base.trim_end_matches('/')));
        }
    }
    if parsed.path() == "/" || parsed.path().is_empty() {
        return Ok(format!("{trimmed}/api/alpha/decisions"));
    }
    Ok(format!("{trimmed}/decisions"))
}

/// 由规范化后的 Jev 决策端点推导 `/models` 查询地址（OpenRouter `/api/alpha/decisions` 对应 `/api/v1/models`，TypeSafe `/v1/systemone` 对应 `/v1/models`）。
pub fn jev_models_list_url(decisions_url: &str) -> String {
    let trimmed = decisions_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return DEFAULT_OPENROUTER_MODELS_URL.to_owned();
    }
    if is_typesafe_https_url(trimmed)
        && let Ok(parsed) = reqwest::Url::parse(trimmed)
        && matches!(
            parsed.path().trim_end_matches('/'),
            "" | "/v1" | "/v1/systemone" | "/systemone" | "/v1/models" | "/models"
        )
    {
        return "https://api.typesafe.ai/v1/models".to_owned();
    }
    if let Some(base) = trimmed.strip_suffix("/api/alpha/decisions") {
        format!("{}/api/v1/models", base.trim_end_matches('/'))
    } else if let Some(base) = trimmed.strip_suffix("/decisions") {
        format!("{base}/models")
    } else if let Some(base) = trimmed.strip_suffix("/systemone") {
        format!("{base}/models")
    } else {
        let list = models_list_url(trimmed);
        if list.is_empty() {
            DEFAULT_OPENROUTER_MODELS_URL.to_owned()
        } else {
            list
        }
    }
}

/// 测试 OpenRouter Decisions / TypeSafe SystemOne / 本机 Jev 连接；密钥只在本函数内使用，结果绝不回显密钥。
pub fn test_jev_decisions(endpoint: &str, api_key: &str, model: &str) -> serde_json::Value {
    let started = Instant::now();
    let api_key = api_key.trim();
    let finish = |ok: bool, http_status: Option<u16>, detail: String| {
        let detail = if api_key.is_empty() {
            detail
        } else {
            detail.replace(api_key, "***")
        };
        serde_json::json!({
            "section": "jev",
            "ok": ok,
            "elapsed_ms": started.elapsed().as_millis() as u64,
            "http_status": http_status,
            "final_url": endpoint,
            "detail": detail,
        })
    };
    let model = match crate::settings::validate_jev_model(model) {
        Ok(m) => m,
        Err(err) => return finish(false, None, err),
    };
    let is_local = crate::settings::is_local_jev_model(&model);
    let is_typesafe = is_typesafe_https_url(endpoint);
    if !is_local && is_typesafe && !laser_runtime::jev_feedback::is_valid_typesafe_jev_model(&model)
    {
        return finish(
            false,
            None,
            "TypeSafe 官方直连模型须以 jev- 开头（如 jev-latest，不带 typesafe/ 前缀）".into(),
        );
    }
    if !is_local
        && is_openrouter_https_url(endpoint)
        && !laser_runtime::jev_feedback::is_valid_openrouter_jev_model(&model)
    {
        return finish(
            false,
            None,
            "OpenRouter 官方模型须以 typesafe/jev- 开头（如 typesafe/jev-1.14）".into(),
        );
    }
    if !is_local && api_key.is_empty() {
        let provider_label = if is_typesafe {
            "TypeSafe"
        } else {
            "OpenRouter"
        };
        return finish(false, None, format!("请先填写 {provider_label} API Key"));
    }
    let client = match client_for_url(endpoint) {
        Ok(c) => c,
        Err(detail) => return finish(false, None, detail),
    };
    let wire_model = if is_local {
        crate::settings::local_jev_upstream_model_name(&model)
    } else {
        model.as_str()
    };
    let payload = serde_json::json!({
        "model": wire_model,
        "state": { "utterance": "检查激光雕刻机连接状态" },
        "questions": {
            "probe": {
                "type": "noul",
                "instructions": "Does state.utterance explicitly ask to check laser machine connection status in this turn?"
            }
        }
    });
    let response = match with_auth(client.post(endpoint), api_key)
        .json(&payload)
        .send()
    {
        Ok(resp) => resp,
        Err(err) => return finish(false, None, describe_send_error(&err)),
    };
    let status = response.status();
    let code = status.as_u16();
    if status.is_redirection() {
        return finish(
            false,
            Some(code),
            format!("服务器返回重定向（HTTP {code}），按规则不跟随"),
        );
    }
    let bytes = match read_limited(response) {
        Ok(b) => b,
        Err(detail) => return finish(false, Some(code), detail),
    };
    if !status.is_success() {
        return finish(
            false,
            Some(code),
            http_error_detail(code, &bytes, Some(api_key)),
        );
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return finish(false, Some(code), "返回的不是合法 JSON".into());
    };
    if let Some(err_msg) = value
        .pointer("/error/message")
        .and_then(serde_json::Value::as_str)
    {
        return finish(
            false,
            Some(code),
            format!(
                "服务返回错误：{}",
                sanitize_and_bound_error_text(err_msg, Some(api_key))
            ),
        );
    }
    let noul_ok = value
        .pointer("/answers/probe")
        .and_then(serde_json::Value::as_object)
        .is_some_and(|obj| {
            obj.get("type").and_then(serde_json::Value::as_str) == Some("noul")
                && obj
                    .get("noul")
                    .and_then(serde_json::Value::as_f64)
                    .is_some_and(|n| n.is_finite() && (0.0..=1.0).contains(&n))
        });
    if noul_ok {
        let label = if is_typesafe {
            "SystemOne"
        } else {
            "Decisions"
        };
        finish(
            true,
            Some(code),
            format!("连接成功，{label} 接口返回 noul 决策（{model}）"),
        )
    } else {
        finish(
            false,
            Some(code),
            "返回缺少 answers.probe.noul 字段（请确认该模型支持 Jev 决策接口）".into(),
        )
    }
}

/// 返回可选 Jev 决策模型列表：TypeSafe 官方内置 `jev-latest`，OpenRouter 内置 `typesafe/jev-1.14` / `1.13`，若有密钥则顺手合并在线新发模型。
pub fn list_jev_models(models_url: &str, api_key: Option<&str>) -> serde_json::Value {
    let started = Instant::now();
    let is_typesafe = is_typesafe_https_url(models_url);
    let builtin: &[&str] = if is_typesafe {
        &BUILTIN_TYPESAFE_JEV_MODELS
    } else {
        &BUILTIN_JEV_MODELS
    };
    let mut seen = std::collections::HashSet::new();
    let mut merged: Vec<String> = builtin
        .iter()
        .filter(|m| seen.insert((**m).to_owned()))
        .map(|m| (*m).to_owned())
        .collect();
    let key = api_key.map(str::trim).unwrap_or("");
    let mut detail = if is_typesafe {
        "已列出内置常用 TypeSafe Jev 决策模型（也可直接手填新的 jev-* 版本）".to_owned()
    } else {
        "已列出内置常用 Jev 决策模型（也可直接手填新的 typesafe/jev-* 版本）".to_owned()
    };
    let mut http_status = None;
    if !key.is_empty()
        && let Ok(client) = client_for_url(models_url)
        && let Ok(resp) = with_auth(
            client
                .get(models_url)
                .header(reqwest::header::ACCEPT, "application/json")
                .timeout(LIST_TIMEOUT),
            key,
        )
        .send()
    {
        http_status = Some(resp.status().as_u16());
        if resp.status().is_success()
            && let Ok(bytes) = read_limited_bytes(resp, MAX_MODELS_RESPONSE_BYTES)
            && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && let Some((remote, _)) = extract_models_and_sections(&val)
        {
            let mut remote_jev: Vec<String> = remote
                .into_iter()
                .filter(|id| {
                    if is_typesafe {
                        laser_runtime::jev_feedback::is_valid_typesafe_jev_model(id)
                    } else if is_openrouter_https_url(models_url) {
                        laser_runtime::jev_feedback::is_valid_openrouter_jev_model(id)
                    } else {
                        crate::settings::validate_jev_model(id).is_ok()
                    }
                })
                .collect();
            remote_jev.sort_by(|a, b| b.cmp(a));
            let mut next = Vec::new();
            let mut local_seen = std::collections::HashSet::new();
            for item in remote_jev.into_iter().chain(merged.iter().cloned()) {
                if local_seen.insert(item.clone()) {
                    next.push(item);
                }
            }
            merged = next;
            let provider_label = if is_typesafe {
                "TypeSafe"
            } else {
                "OpenRouter"
            };
            detail = format!(
                "已同步 {provider_label} 可用 Jev 模型（共 {} 个）",
                merged.len()
            );
        }
    }
    serde_json::json!({
        "section": "jev",
        "ok": true,
        "elapsed_ms": started.elapsed().as_millis() as u64,
        "http_status": http_status,
        "models": merged,
        "detail": detail,
    })
}
