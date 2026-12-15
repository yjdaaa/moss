use super::*;

/// 判断目标地址是否为千问 / 百炼 / Qwen Cloud 按量付费端点（不含 `token-plan.*`）。
pub fn is_alibaba_llm_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    reqwest::Url::parse(&cleaned)
        .ok()
        .and_then(|parsed| {
            parsed.host_str().map(|host| {
                let lower = host.to_ascii_lowercase();
                !lower.starts_with("token-plan.") && is_alibaba_compat_host(&lower)
            })
        })
        .unwrap_or(false)
}

/// 判断目标地址是否为火山方舟按量端点（`*.volces.com`，不含 Coding / Agent Plan 路径）。
pub fn is_ark_llm_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    reqwest::Url::parse(&cleaned)
        .ok()
        .and_then(|parsed| {
            let host = parsed.host_str()?.to_ascii_lowercase();
            let path = parsed.path().to_ascii_lowercase();
            Some(
                (host == "volces.com" || host.ends_with(".volces.com"))
                    && !path.contains("/api/coding")
                    && !path.contains("/api/plan"),
            )
        })
        .unwrap_or(false)
}

pub(super) fn is_alibaba_compat_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == "dashscope.aliyuncs.com"
        || lower == "dashscope-intl.aliyuncs.com"
        || lower == "qianwenaiapi.com"
        || lower.ends_with(".qianwenaiapi.com")
        || lower == "qwencloudapi.com"
        || lower.ends_with(".qwencloudapi.com")
        || lower == "maas.aliyuncs.com"
        || lower.ends_with(".maas.aliyuncs.com")
}

/// 判断目标地址是否为千问 / 百炼 / Qwen Cloud 的 Token Plan 套餐端点。
pub fn is_alibaba_token_plan_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    reqwest::Url::parse(&cleaned)
        .ok()
        .and_then(|parsed| {
            parsed.host_str().map(|host| {
                let lower = host.to_ascii_lowercase();
                lower.starts_with("token-plan.") && is_alibaba_compat_host(&lower)
            })
        })
        .unwrap_or(false)
}

/// 判断目标地址是否为火山方舟 Coding Plan / Agent Plan 端点。
pub fn is_ark_plan_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    reqwest::Url::parse(&cleaned)
        .ok()
        .and_then(|parsed| {
            let host = parsed.host_str()?.to_ascii_lowercase();
            let path = parsed.path().to_ascii_lowercase();
            Some(
                (host == "volces.com" || host.ends_with(".volces.com"))
                    && (path.contains("/api/coding") || path.contains("/api/plan")),
            )
        })
        .unwrap_or(false)
}

/// 判断目标地址是否为 Cline 官方网关（`api.cline.bot` 或 `*.cline.bot`）。
pub fn is_cline_api_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    reqwest::Url::parse(&cleaned)
        .ok()
        .and_then(|parsed| {
            parsed.host_str().map(|host| {
                let lower = host.to_ascii_lowercase();
                lower == "cline.bot" || lower.ends_with(".cline.bot")
            })
        })
        .unwrap_or(false)
}

/// 严格判断目标地址是否属于官方 `https://openrouter.ai:443` 源（用于决定是否允许复用大模型密钥）。
/// 拒绝 `http://`、自定义端口、userinfo、伪后缀域名（如 `openrouter.ai.example`）以及路径/查询参数伪装。
pub fn is_openrouter_https_url(url: &str) -> bool {
    let cleaned = clean_url_input(url);
    let Ok(parsed) = reqwest::Url::parse(&cleaned) else {
        return false;
    };
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port_or_known_default() != Some(443)
    {
        return false;
    }
    parsed
        .host_str()
        .is_some_and(|host| host.eq_ignore_ascii_case("openrouter.ai"))
}

/// 识别仅提供大模型对话接口、不提供 OpenAI `/audio/transcriptions` 与 `/audio/speech` 语音端点的网关
/// （对齐 `yetone/magpie` `internal/provider/presets.go` 的 Chat-only 服务商与 Coding/Token Plan 专属端点）。
pub fn chat_only_gateway_name(url: &str) -> Option<&'static str> {
    let cleaned = clean_url_input(url);
    let parsed = reqwest::Url::parse(&cleaned).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let path = parsed.path().to_ascii_lowercase();
    if host == "cline.bot" || host.ends_with(".cline.bot") {
        return Some("Cline (api.cline.bot)");
    }
    if host == "openrouter.ai" || host.ends_with(".openrouter.ai") {
        return Some("OpenRouter");
    }
    if host == "api.deepseek.com" || host.ends_with(".deepseek.com") {
        return Some("DeepSeek 官方 API");
    }
    if host == "api.anthropic.com" || host.ends_with(".anthropic.com") {
        return Some("Anthropic");
    }
    if host == "opencode.ai" || host.ends_with(".opencode.ai") {
        return Some("OpenCode Zen/Go");
    }
    if host == "api.kilo.ai" || host.ends_with(".kilo.ai") {
        return Some("Kilo Gateway");
    }
    if host == "api.moonshot.cn"
        || host == "api.moonshot.ai"
        || host == "api.kimi.com"
        || host == "api.kimi.ai"
    {
        return Some("Kimi / Moonshot");
    }
    if host.starts_with("token-plan")
        || path.contains("/api/coding")
        || path.contains("/api/plan")
        || path.contains("/plan/v")
        || path.contains("/tokenplan/")
        || path.contains("/step_plan/")
    {
        return Some("该 Coding / Token Plan 专属端点");
    }
    None
}

pub(super) fn reject_chat_only_audio_gateway(section: Section, url: &str) -> Result<(), String> {
    if section == Section::Llm {
        return Ok(());
    }
    if let Some(gateway) = chat_only_gateway_name(url) {
        let endpoint = if section == Section::Asr {
            "/audio/transcriptions"
        } else {
            "/audio/speech"
        };
        return Err(format!(
            "{}：{gateway} 仅提供大模型对话接口，不支持{}（无 {endpoint} 端点）；请在顶部下拉框切换为「本地{}」，或填写支持语音的服务商（如硅基流动 SiliconFlow、OpenAI、豆包流式）",
            section.label(),
            section.label(),
            section.label()
        ));
    }
    Ok(())
}
