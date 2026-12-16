use super::*;

/// 判断目标地址是否为千问 / 百炼 / Qwen Cloud 按量付费端点（不含 `token-plan.*`）。
pub fn is_alibaba_llm_url(url: &str) -> bool {
    moss_ai_protocol::url::is_alibaba_llm_url(url)
}

/// 判断目标地址是否为火山方舟按量端点（`*.volces.com`，不含 Coding / Agent Plan 路径）。
pub fn is_ark_llm_url(url: &str) -> bool {
    moss_ai_protocol::url::is_ark_llm_url(url)
}

pub(super) fn is_alibaba_compat_host(host: &str) -> bool {
    moss_ai_protocol::url::is_alibaba_compat_host(host)
}

/// 判断目标地址是否为千问 / 百炼 / Qwen Cloud 的 Token Plan 套餐端点。
pub fn is_alibaba_token_plan_url(url: &str) -> bool {
    moss_ai_protocol::url::is_alibaba_token_plan_url(url)
}

/// 判断目标地址是否为火山方舟 Coding Plan / Agent Plan 端点。
pub fn is_ark_plan_url(url: &str) -> bool {
    moss_ai_protocol::url::is_ark_plan_url(url)
}

/// 判断目标地址是否为 Cline 官方网关（`api.cline.bot` 或 `*.cline.bot`）。
pub fn is_cline_api_url(url: &str) -> bool {
    moss_ai_protocol::url::is_cline_api_url(url)
}

/// 严格判断目标地址是否属于官方 `https://openrouter.ai:443` 源（用于决定是否允许复用大模型密钥）。
/// 拒绝 `http://`、自定义端口、userinfo、伪后缀域名（如 `openrouter.ai.example`）以及路径/查询参数伪装。
pub fn is_openrouter_https_url(url: &str) -> bool {
    moss_ai_protocol::url::is_openrouter_https_url(url)
}

/// 识别仅提供大模型对话接口、不提供 OpenAI `/audio/transcriptions` 与 `/audio/speech` 语音端点的网关。
pub fn chat_only_gateway_name(url: &str) -> Option<&'static str> {
    moss_ai_protocol::url::chat_only_gateway_name(url)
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
