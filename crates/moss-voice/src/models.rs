//! 模型配置向导的输入与“测试连接”（技术书 §9.4.4，实施清单 P4-06）。
//!
//! - 三个独立分区：大模型（LLM）、语音识别（ASR）、语音合成（TTS），各自填写地址、密钥、模型；
//! - 测试连接只用内存中的值发一次最小请求：20 秒超时、**不跟随重定向**、不自动重试，请求结束即丢弃密钥；
//! - 结果、错误信息与日志都不包含密钥（错误不使用 reqwest 的原始描述，它会带上完整地址）。
//!
//! 内置语音服务（NV7）的识别与合成还可以选“豆包流式”（[`ProviderKind::Doubao`]，WebSocket 接口）：
//! 校验见 [`resolve_builtin`]，测试连接由桌面端调用 `moss-voice-providers` 完成；外部服务端链路只支持 OpenAI 兼容。

use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use moss_ai_protocol::catalog::TYPESAFE_STATIC_MODELS;
use serde::{Deserialize, Serialize};

/// 测试请求的超时。云端对话、识别与合成探针用 20 秒；本机网关由槽位探针另传 30 秒。
pub const TEST_TIMEOUT: Duration = Duration::from_secs(20);
/// 模型列表查询的超时（对齐 magpie 的 8 秒上限，避免无效地址长时间卡顿）。
pub const LIST_TIMEOUT: Duration = Duration::from_secs(8);
/// TCP + TLS 连接握手超时（不可达地址快速返回，不占满整个请求超时）。
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE_BYTES: u64 = 256 * 1024;
const MAX_MODELS_RESPONSE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_MODELS_COUNT: usize = 4000;
const MAX_MODELS_PAGES: usize = 10;

/// OpenRouter Decisions / TypeSafe SystemOne 固定端点与常用 Jev 模型预设。
pub const DEFAULT_JEV_DECISIONS_URL: &str = laser_contracts::OPENROUTER_DECISIONS_URL;
pub const DEFAULT_TYPESAFE_SYSTEMONE_URL: &str = laser_contracts::TYPESAFE_SYSTEMONE_URL;
pub const DEFAULT_LOCAL_LAYA_DECISIONS_URL: &str = laser_contracts::LOCAL_JEV_ENDPOINT;
pub const DEFAULT_OPENROUTER_MODELS_URL: &str = "https://openrouter.ai/api/v1/models";
pub const BUILTIN_JEV_MODELS: [&str; 2] = [laser_contracts::DEFAULT_JEV_MODEL, "typesafe/jev-1.13"];
// 保留语音设置公开的模型 ID 数组，版本与顺序由协议目录提供。
pub const BUILTIN_TYPESAFE_JEV_MODELS: [&str; TYPESAFE_STATIC_MODELS.len()] = {
    let mut ids = [""; TYPESAFE_STATIC_MODELS.len()];
    let mut i = 0;
    while i < ids.len() {
        ids[i] = TYPESAFE_STATIC_MODELS[i].id;
        i += 1;
    }
    ids
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    Llm,
    Asr,
    Tts,
}

impl Section {
    pub const ALL: [Section; 3] = [Section::Llm, Section::Asr, Section::Tts];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Llm => "llm",
            Self::Asr => "asr",
            Self::Tts => "tts",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "llm" => Some(Self::Llm),
            "asr" => Some(Self::Asr),
            "tts" => Some(Self::Tts),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Llm => "大模型",
            Self::Asr => "语音识别",
            Self::Tts => "语音合成",
        }
    }
}

/// 模型接口类型（NV7 / n123 / n167）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// OpenAI 兼容 HTTP 接口
    #[default]
    Openai,
    /// 豆包（火山引擎）流式识别 / 双向流式合成，WebSocket 接口；“模型”填资源 ID
    Doubao,
    /// 千问 AI / 阿里云百炼原生语音合成与声音复刻（HTTP + SSE 流式合成）
    Dashscope,
    /// 微软 Edge 在线朗读免费语音合成（WebSocket 非官方接口，免密钥，随时可能失效）
    Edge,
    /// 自建声音克隆流式语音合成（本机或局域网 N 卡上的 GPT-SoVITS `api_v2.py` / IndexTTS 兼容服务）
    GptSovits,
}

impl ProviderKind {
    pub fn is_openai(&self) -> bool {
        *self == Self::Openai
    }
}

mod gateway;
mod http;
mod input;
mod jev;
mod listing;
mod presets;
mod probe;
mod resolve;
mod url;

pub use gateway::*;
pub use http::*;
pub use input::*;
pub use jev::*;
pub use listing::*;
pub use presets::*;
pub use probe::*;
pub use resolve::*;
pub use url::*;

#[cfg(test)]
pub(crate) mod fake_http;
#[cfg(test)]
mod tests;
