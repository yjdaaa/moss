use super::*;

pub(super) fn push_unique_section(list: &mut Vec<Section>, section: Section) {
    if !list.contains(&section) {
        list.push(section);
    }
}

pub(super) fn extract_item_sections(item: &serde_json::Value) -> Option<Vec<Section>> {
    let obj = item.as_object()?;
    let mut sections = Vec::new();
    let mut explicit_non_voice = false;

    if let Some(endpoints) = obj
        .get("supported_endpoints")
        .and_then(serde_json::Value::as_array)
    {
        for ep in endpoints.iter().filter_map(serde_json::Value::as_str) {
            let lower = ep.to_ascii_lowercase();
            if lower.contains("chat/completions")
                || lower.contains("/responses")
                || lower.contains("/messages")
            {
                push_unique_section(&mut sections, Section::Llm);
            }
            if lower.contains("audio/transcriptions") {
                push_unique_section(&mut sections, Section::Asr);
            }
            if lower.contains("audio/speech") {
                push_unique_section(&mut sections, Section::Tts);
            }
        }
    }

    for key in ["sub_type", "type", "task", "pipeline_tag", "domain", "kind"] {
        if let Some(val) = obj.get(key).and_then(serde_json::Value::as_str) {
            let lower = val.trim().to_ascii_lowercase();
            match lower.as_str() {
                "asr"
                | "stt"
                | "speech-to-text"
                | "automatic-speech-recognition"
                | "audio-transcriptions" => {
                    push_unique_section(&mut sections, Section::Asr);
                }
                "tts" | "text-to-speech" | "audio-speech" => {
                    push_unique_section(&mut sections, Section::Tts);
                }
                "chat" | "llm" | "text-generation" | "conversational" => {
                    push_unique_section(&mut sections, Section::Llm);
                }
                "embedding" | "embeddings" | "rerank" | "reranker" | "text-to-image"
                | "image-to-image" | "text-to-video" | "moderation" | "image" | "video"
                | "decision" => {
                    explicit_non_voice = true;
                }
                _ => {}
            }
        }
    }

    let modality_list = |ptr: &str, alt_key: &str| -> Option<Vec<String>> {
        item.pointer(ptr)
            .or_else(|| obj.get(alt_key))
            .and_then(serde_json::Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .collect()
            })
    };
    if let (Some(ins), Some(outs)) = (
        modality_list("/modalities/input", "input_modalities"),
        modality_list("/modalities/output", "output_modalities"),
    ) {
        let has = |list: &[String], needle: &str| list.iter().any(|m| m.contains(needle));
        let in_text = has(&ins, "text");
        let out_text = has(&outs, "text");
        let in_audio = has(&ins, "audio");
        let out_audio = has(&outs, "audio");
        // 文本进、文本出（含能听音频 / 看图的多模态对话模型）且未被显式排除的归入 LLM；
        // 能听音频出文本的同时也留在 ASR、能出音频的同时也留在 TTS（与 n116 前一致，选过这类模型的人不用改成手填）
        if in_text && out_text && !explicit_non_voice {
            push_unique_section(&mut sections, Section::Llm);
        }
        if in_audio && out_text {
            push_unique_section(&mut sections, Section::Asr);
        }
        if out_audio {
            push_unique_section(&mut sections, Section::Tts);
        }
        if (has(&outs, "image") || has(&outs, "video")) && !out_text && !out_audio {
            explicit_non_voice = true;
        }
    }

    if let Some(modality) = item
        .pointer("/architecture/modality")
        .and_then(serde_json::Value::as_str)
    {
        let lower = modality.to_ascii_lowercase();
        if let Some((ins, outs)) = lower.split_once("->") {
            let in_text = ins.contains("text");
            let out_text = outs.contains("text");
            let in_audio = ins.contains("audio");
            let out_audio = outs.contains("audio");
            if in_text && out_text && !explicit_non_voice {
                push_unique_section(&mut sections, Section::Llm);
            }
            if in_audio && out_text {
                push_unique_section(&mut sections, Section::Asr);
            }
            if out_audio {
                push_unique_section(&mut sections, Section::Tts);
            }
            if (outs.contains("image") || outs.contains("video")) && !out_text && !out_audio {
                explicit_non_voice = true;
            }
        }
    }

    if !sections.is_empty() {
        Some(sections)
    } else if explicit_non_voice {
        Some(Vec::new())
    } else {
        None
    }
}

pub(super) fn extract_models_and_sections(
    value: &serde_json::Value,
) -> Option<(
    Vec<String>,
    std::collections::BTreeMap<String, Vec<Section>>,
)> {
    let items = value
        .get("data")
        .and_then(serde_json::Value::as_array)
        .or_else(|| value.get("models").and_then(serde_json::Value::as_array))
        .or_else(|| {
            value
                .pointer("/data/data")
                .and_then(serde_json::Value::as_array)
        })
        .or_else(|| {
            value
                .pointer("/data/models")
                .and_then(serde_json::Value::as_array)
        })
        .or_else(|| value.as_array())?;
    let mut seen = std::collections::HashSet::new();
    let mut models = Vec::new();
    let mut model_sections = std::collections::BTreeMap::new();
    for item in items {
        let raw = item
            .as_str()
            .or_else(|| item.get("id").and_then(serde_json::Value::as_str))
            .or_else(|| item.get("name").and_then(serde_json::Value::as_str));
        let Some(raw) = raw else { continue };
        let id = raw.trim();
        if id.is_empty() || id.chars().count() > 256 || id.chars().any(char::is_control) {
            continue;
        }
        if let Some(secs) = extract_item_sections(item) {
            model_sections.insert(id.to_owned(), secs);
        }
        if seen.insert(id.to_owned()) {
            models.push(id.to_owned());
            if models.len() >= MAX_MODELS_COUNT {
                break;
            }
        }
    }
    Some((models, model_sections))
}

pub(super) fn prepend_preset_models(presets: &[&str], remote: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut merged = Vec::with_capacity(presets.len() + remote.len());
    for preset in presets {
        if seen.insert((*preset).to_owned()) {
            merged.push((*preset).to_owned());
        }
    }
    for model in remote {
        if merged.len() >= MAX_MODELS_COUNT {
            break;
        }
        if seen.insert(model.clone()) {
            merged.push(model);
        }
    }
    merged
}

/// 为 Cline 大模型列表置顶补齐 `cline-pass/` 订阅模型与 `cline-free/` 免费模型 ID 并去重
/// （对齐 `yetone/magpie` `internal/provider/cline.go`）。
pub fn prepend_cline_pass_models(remote: Vec<String>) -> Vec<String> {
    let mut presets = Vec::with_capacity(CLINE_PASS_MODELS.len() + CLINE_FREE_MODELS.len());
    presets.extend_from_slice(&CLINE_PASS_MODELS);
    presets.extend_from_slice(&CLINE_FREE_MODELS);
    prepend_preset_models(&presets, remote)
}

pub(super) fn unversioned_v1_models_fallback(models_url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(models_url).ok()?;
    if parsed.path() == "/models" && parsed.query().is_none() && parsed.fragment().is_none() {
        let base = models_url.strip_suffix("/models")?;
        Some(format!("{base}/v1/models"))
    } else {
        None
    }
}

pub(super) fn paginated_models_url(base_models_url: &str, after_id: &str) -> Option<String> {
    let mut parsed = reqwest::Url::parse(base_models_url).ok()?;
    let preserved: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(k, _)| k != "limit" && k != "after_id")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    {
        let mut pairs = parsed.query_pairs_mut();
        pairs.clear();
        for (k, v) in preserved {
            pairs.append_pair(&k, &v);
        }
        pairs
            .append_pair("limit", "1000")
            .append_pair("after_id", after_id);
    }
    Some(parsed.into())
}

/// 读取服务商支持的全部模型列表（不做用途硬过滤，密钥只在本函数内使用且不回显）。
pub fn list_models(resolved: &ResolvedListRequest) -> ModelsListResult {
    let started = Instant::now();
    let section = resolved.section;
    let v1_hint = std::cell::OnceCell::<String>::new();
    let finish = |ok: bool,
                  http_status: Option<u16>,
                  models: Vec<String>,
                  model_sections: std::collections::BTreeMap<String, Vec<Section>>,
                  detail: String| {
        let suggested_url = v1_hint.get().filter(|_| ok).cloned();
        let detail = match &suggested_url {
            Some(url) => format!("{detail}；这个服务的接口在 /v1 下，对话也要用 {url}"),
            None => detail,
        };
        let detail = if resolved.api_key.is_empty() {
            detail
        } else {
            detail.replace(&resolved.api_key, "***")
        };
        ModelsListResult {
            section,
            ok,
            elapsed_ms: started.elapsed().as_millis() as u64,
            http_status,
            models,
            model_sections,
            detail,
            suggested_url,
        }
    };
    if resolved.kind == ProviderKind::Doubao {
        let presets: Vec<String> = match section {
            Section::Asr => DOUBAO_ASR_RESOURCES
                .iter()
                .map(|item| (*item).to_owned())
                .collect(),
            Section::Tts => DOUBAO_TTS_RESOURCES
                .iter()
                .map(|item| (*item).to_owned())
                .collect(),
            Section::Llm => Vec::new(),
        };
        return finish(
            true,
            None,
            presets,
            std::collections::BTreeMap::new(),
            "豆包流式无在线列表接口，已列出常用资源 ID，也可按控制台手动填写".into(),
        );
    }
    if resolved.kind == ProviderKind::Dashscope {
        let presets: Vec<String> = DASHSCOPE_TTS_MODELS
            .iter()
            .map(|item| (*item).to_owned())
            .collect();
        return finish(
            true,
            None,
            presets,
            std::collections::BTreeMap::new(),
            "已列出千问 / 百炼常用语音合成模型，qwen3-tts-flash 仅支持系统音色，也可手动填写其他模型名".into(),
        );
    }
    if resolved.kind == ProviderKind::Edge {
        let presets: Vec<String> = EDGE_TTS_VOICES
            .iter()
            .map(|item| (*item).to_owned())
            .collect();
        return finish(
            true,
            None,
            presets,
            std::collections::BTreeMap::new(),
            "微软 Edge 免费朗读接口无需模型名，已列出常用中文音色".into(),
        );
    }
    if resolved.kind == ProviderKind::GptSovits {
        let presets: Vec<String> = GPT_SOVITS_MODELS
            .iter()
            .map(|item| (*item).to_owned())
            .collect();
        return finish(
            true,
            None,
            presets,
            std::collections::BTreeMap::new(),
            "已列出支持的自建克隆引擎（GPT-SoVITS api_v2.py 与 IndexTTS 流式服务）".into(),
        );
    }
    let cline_llm = section == Section::Llm && is_cline_api_url(&resolved.url);
    let alibaba_plan_llm = section == Section::Llm && is_alibaba_token_plan_url(&resolved.url);
    let alibaba_llm = section == Section::Llm && is_alibaba_llm_url(&resolved.url);
    let ark_plan_llm = section == Section::Llm && is_ark_plan_url(&resolved.url);
    let ark_llm = section == Section::Llm && is_ark_llm_url(&resolved.url);
    let plan_fallback = |code: Option<u16>| -> Option<ModelsListResult> {
        if cline_llm {
            return Some(finish(
                true,
                code,
                prepend_cline_pass_models(Vec::new()),
                std::collections::BTreeMap::new(),
                "Cline 在线列表不可用，已列出 ClinePass 订阅模型（也可手动输入其他模型名）".into(),
            ));
        }
        if alibaba_plan_llm {
            return Some(finish(
                true,
                code,
                prepend_preset_models(&ALIBABA_TOKEN_PLAN_MODELS, Vec::new()),
                std::collections::BTreeMap::new(),
                "已列出 Token Plan 套餐可用模型（也可手动输入其他模型名）".into(),
            ));
        }
        if ark_plan_llm {
            return Some(finish(
                true,
                code,
                prepend_preset_models(&ARK_PLAN_MODELS, Vec::new()),
                std::collections::BTreeMap::new(),
                "已列出火山方舟套餐可用模型（也可手动输入其他模型名）".into(),
            ));
        }
        if ark_llm {
            return Some(finish(
                true,
                code,
                prepend_preset_models(&ARK_LLM_PRESET_MODELS, Vec::new()),
                std::collections::BTreeMap::new(),
                "已列出火山方舟常用预设模型（也可手动输入其他模型名或接入点 ID）".into(),
            ));
        }
        None
    };
    let client = match client_for_url(&resolved.url) {
        Ok(client) => client,
        Err(detail) => {
            return finish(
                false,
                None,
                Vec::new(),
                std::collections::BTreeMap::new(),
                detail,
            );
        }
    };
    let fetch_page = |target_url: &str, timeout: Duration| {
        with_openai_compat(
            client
                .get(target_url)
                .header(reqwest::header::ACCEPT, "application/json")
                .timeout(timeout),
            target_url,
            &resolved.api_key,
        )
        .send()
    };
    let mut active_url = resolved.url.clone();
    let mut response = match fetch_page(&active_url, LIST_TIMEOUT) {
        Ok(response) => response,
        Err(error) => {
            return finish(
                false,
                None,
                Vec::new(),
                std::collections::BTreeMap::new(),
                describe_send_error(&error),
            );
        }
    };
    if response.status().as_u16() == 404
        && let Some(remaining) = LIST_TIMEOUT
            .checked_sub(started.elapsed())
            .filter(|d| !d.is_zero())
        && let Some(v1_url) = unversioned_v1_models_fallback(&active_url)
        && let Ok(retry_resp) = fetch_page(&v1_url, remaining)
        && retry_resp.status().is_success()
    {
        if let Some(base) = v1_url.strip_suffix("/models") {
            let _ = v1_hint.set(base.to_owned());
        }
        active_url = v1_url;
        response = retry_resp;
    }
    let status = response.status();
    let code = status.as_u16();
    if status.is_redirection() {
        return finish(
            false,
            Some(code),
            Vec::new(),
            std::collections::BTreeMap::new(),
            format!("服务器返回重定向（HTTP {code}），按规则不跟随，请填写最终地址"),
        );
    }
    let bytes = match read_limited_bytes(response, MAX_MODELS_RESPONSE_BYTES) {
        Ok(bytes) => bytes,
        Err(detail) => {
            return finish(
                false,
                Some(code),
                Vec::new(),
                std::collections::BTreeMap::new(),
                detail,
            );
        }
    };
    if !status.is_success() {
        if code == 404
            && let Some(fallback) = plan_fallback(Some(code))
        {
            return fallback;
        }
        return finish(
            false,
            Some(code),
            Vec::new(),
            std::collections::BTreeMap::new(),
            http_error_detail_for_url(code, &bytes, Some(&resolved.api_key), Some(&active_url)),
        );
    }
    let value: serde_json::Value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(_) => {
            if let Some(fallback) = plan_fallback(Some(code)) {
                return fallback;
            }
            return finish(
                false,
                Some(code),
                Vec::new(),
                std::collections::BTreeMap::new(),
                "返回的不是 JSON（该地址可能不支持 /models 查询，可直接手动填写）".into(),
            );
        }
    };
    let Some((mut models, mut model_sections)) = extract_models_and_sections(&value) else {
        if let Some(fallback) = plan_fallback(Some(code)) {
            return fallback;
        }
        return finish(
            false,
            Some(code),
            Vec::new(),
            std::collections::BTreeMap::new(),
            "返回格式不是模型列表（该地址可能不支持 /models 查询，可直接手动填写）".into(),
        );
    };
    // OpenAI 分页兼容：当服务返回 `has_more: true` 与 `last_id` 时继续翻页补齐（对齐 magpie `fetchOpenAI`）
    let mut current_val = value;
    let mut seen_ids: std::collections::HashSet<String> = models.iter().cloned().collect();
    for _ in 1..MAX_MODELS_PAGES {
        if models.len() >= MAX_MODELS_COUNT {
            break;
        }
        let Some(remaining) = LIST_TIMEOUT
            .checked_sub(started.elapsed())
            .filter(|d| !d.is_zero())
        else {
            break;
        };
        if current_val
            .get("has_more")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
        {
            break;
        }
        let cursor = current_val
            .get("last_id")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| models.last().cloned());
        let Some(after_id) = cursor else { break };
        let Some(next_url) = paginated_models_url(&active_url, &after_id) else {
            break;
        };
        let Ok(page_resp) = fetch_page(&next_url, remaining) else {
            break;
        };
        if !page_resp.status().is_success() {
            break;
        }
        let Ok(page_bytes) = read_limited_bytes(page_resp, MAX_MODELS_RESPONSE_BYTES) else {
            break;
        };
        let Ok(page_val) = serde_json::from_slice::<serde_json::Value>(&page_bytes) else {
            break;
        };
        let Some((page_models, page_sections)) = extract_models_and_sections(&page_val) else {
            break;
        };
        let mut added = 0usize;
        for (k, v) in page_sections {
            model_sections.entry(k).or_insert(v);
        }
        for m in page_models {
            if models.len() >= MAX_MODELS_COUNT {
                break;
            }
            if seen_ids.insert(m.clone()) {
                models.push(m);
                added += 1;
            }
        }
        if added == 0 {
            break;
        }
        current_val = page_val;
    }
    if cline_llm {
        let models = prepend_cline_pass_models(models);
        let count = models.len();
        return finish(
            true,
            Some(code),
            models,
            model_sections,
            format!("已读取 {count} 个模型（ClinePass 订阅模型已置顶）"),
        );
    }
    if alibaba_plan_llm {
        let models = prepend_preset_models(&ALIBABA_TOKEN_PLAN_MODELS, models);
        let count = models.len();
        return finish(
            true,
            Some(code),
            models,
            model_sections,
            format!("已读取 {count} 个模型（Token Plan 套餐模型已置顶）"),
        );
    }
    if alibaba_llm {
        let models = prepend_preset_models(&DASHSCOPE_LLM_PRESET_MODELS, models);
        let count = models.len();
        return finish(
            true,
            Some(code),
            models,
            model_sections,
            format!("已读取 {count} 个模型（常用千问 / 百炼模型已置顶）"),
        );
    }
    if ark_plan_llm {
        let models = prepend_preset_models(&ARK_PLAN_MODELS, models);
        let count = models.len();
        return finish(
            true,
            Some(code),
            models,
            model_sections,
            format!("已读取 {count} 个模型（方舟套餐模型已置顶）"),
        );
    }
    if ark_llm {
        let models = prepend_preset_models(&ARK_LLM_PRESET_MODELS, models);
        let count = models.len();
        return finish(
            true,
            Some(code),
            models,
            model_sections,
            format!("已读取 {count} 个模型（常用火山方舟模型已置顶）"),
        );
    }
    if models.is_empty() {
        finish(
            true,
            Some(code),
            models,
            model_sections,
            "接口返回了空列表，请直接手动填写模型名".into(),
        )
    } else {
        let count = models.len();
        finish(
            true,
            Some(code),
            models,
            model_sections,
            format!("已读取 {count} 个模型"),
        )
    }
}
