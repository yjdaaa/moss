//! 封闭结构化上游错误模型。
//!
//! 从 Phase 1 即建立统一故障分类，明确携带原始 HTTP 状态码、失败阶段、是否可能已受理、
//! 是否已产出输出及是否产生外部副作用，防止 HTTP 400 错误体读超时被误判为可切备的 `first_token_timeout`。

use serde::{Deserialize, Serialize};
use std::fmt;

/// 封闭上游错误类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UpstreamErrorKind {
    #[serde(rename = "connect_failed")]
    ConnectFailed,
    #[serde(rename = "http_status")]
    HttpStatus,
    #[serde(rename = "embedded_error")]
    EmbeddedError,
    #[serde(rename = "stream_stalled")]
    StreamStalled,
    #[serde(rename = "first_token_timeout")]
    FirstTokenTimeout,
    #[serde(rename = "response_parse_failed")]
    ResponseParseFailed,
    #[serde(rename = "cancelled")]
    Cancelled,
    #[serde(rename = "deadline_exceeded")]
    DeadlineExceeded,
    #[serde(rename = "ssrf_blocked")]
    SsrfBlocked,
    #[serde(rename = "invalid_config")]
    InvalidConfig,
    #[serde(rename = "oversize_response")]
    OversizeResponse,
}

/// 请求执行失败时所处的精确阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FailureStage {
    #[serde(rename = "connect")]
    Connect,
    #[serde(rename = "send_request")]
    SendRequest,
    #[serde(rename = "response_headers")]
    ResponseHeaders,
    #[serde(rename = "error_body_read")]
    ErrorBodyRead,
    #[serde(rename = "stream_first_token")]
    StreamFirstToken,
    #[serde(rename = "stream_body")]
    StreamBody,
    #[serde(rename = "poll_task")]
    PollTask,
    #[serde(rename = "media_download")]
    MediaDownload,
}

/// 跨激光域与语音域共享的结构化上游错误（脱敏，绝不携带密钥或完整签名链接）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpstreamError {
    pub kind: UpstreamErrorKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_status: Option<u16>,
    pub failure_stage: FailureStage,
    pub may_have_been_accepted: bool,
    pub emitted_output: bool,
    pub external_side_effect: bool,
    pub message: String,
}

impl UpstreamError {
    /// 确定性拒绝状态码（密钥错、无权限、余额不足、参数/模型不兼容、风控拒绝）：绝不切备重试。
    pub const fn is_deterministic_status(status: u16) -> bool {
        matches!(status, 400 | 401 | 402 | 403 | 404 | 422)
    }

    /// 瞬态可切备状态码（限流或服务端错误）。
    pub const fn is_transient_status(status: u16) -> bool {
        matches!(status, 429 | 500..=599)
    }

    pub fn connect_failed(message: impl Into<String>) -> Self {
        Self {
            kind: UpstreamErrorKind::ConnectFailed,
            raw_status: None,
            failure_stage: FailureStage::Connect,
            may_have_been_accepted: false,
            emitted_output: false,
            external_side_effect: false,
            message: message.into(),
        }
    }

    /// 构造已收到上游 HTTP 状态码的错误。
    /// 一旦收到确定性 4xx 响应头，即便后续在 `FailureStage::ErrorBodyRead` 读错误体超时，
    /// 仍保持 `HttpStatus` + `raw_status` 确定性分类，绝不降级成可切备超时（断言 A07）。
    pub fn http_status(
        status: u16,
        failure_stage: FailureStage,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind: UpstreamErrorKind::HttpStatus,
            raw_status: Some(status),
            failure_stage,
            may_have_been_accepted: !Self::is_deterministic_status(status),
            emitted_output: false,
            external_side_effect: false,
            message: message.into(),
        }
    }

    pub fn embedded_error(failure_stage: FailureStage, message: impl Into<String>) -> Self {
        Self {
            kind: UpstreamErrorKind::EmbeddedError,
            raw_status: Some(200),
            failure_stage,
            may_have_been_accepted: true,
            emitted_output: false,
            external_side_effect: false,
            message: message.into(),
        }
    }

    pub fn first_token_timeout(message: impl Into<String>) -> Self {
        Self {
            kind: UpstreamErrorKind::FirstTokenTimeout,
            raw_status: None,
            failure_stage: FailureStage::StreamFirstToken,
            may_have_been_accepted: true,
            emitted_output: false,
            external_side_effect: false,
            message: message.into(),
        }
    }

    pub fn deadline_exceeded(message: impl Into<String>) -> Self {
        Self {
            kind: UpstreamErrorKind::DeadlineExceeded,
            raw_status: None,
            failure_stage: FailureStage::ResponseHeaders,
            may_have_been_accepted: true,
            emitted_output: false,
            external_side_effect: false,
            message: message.into(),
        }
    }

    pub fn cancelled(failure_stage: FailureStage, may_have_been_accepted: bool) -> Self {
        Self {
            kind: UpstreamErrorKind::Cancelled,
            raw_status: None,
            failure_stage,
            may_have_been_accepted,
            emitted_output: false,
            external_side_effect: false,
            message: "请求已取消".to_owned(),
        }
    }

    pub fn ssrf_blocked(message: impl Into<String>) -> Self {
        Self {
            kind: UpstreamErrorKind::SsrfBlocked,
            raw_status: None,
            failure_stage: FailureStage::MediaDownload,
            may_have_been_accepted: false,
            emitted_output: false,
            external_side_effect: false,
            message: message.into(),
        }
    }

    /// 是否属于确定性拒绝（不可盲试切备）。
    pub const fn is_deterministic_rejection(&self) -> bool {
        if let Some(status) = self.raw_status
            && Self::is_deterministic_status(status)
        {
            return true;
        }
        matches!(
            self.kind,
            UpstreamErrorKind::EmbeddedError
                | UpstreamErrorKind::InvalidConfig
                | UpstreamErrorKind::SsrfBlocked
        )
    }

    /// 判断无状态文本槽（`voice_llm` / `draw_text`）在未触发任何轮次不可逆副作用的前提下，
    /// 是否允许单次切备（付费生图/含图轮次禁止调用本判定放行切备）。
    pub const fn allows_stateless_failover(&self) -> bool {
        if self.is_deterministic_rejection()
            || self.emitted_output
            || self.external_side_effect
            || matches!(self.kind, UpstreamErrorKind::Cancelled)
        {
            return false;
        }
        match self.kind {
            UpstreamErrorKind::ConnectFailed => !self.may_have_been_accepted,
            UpstreamErrorKind::HttpStatus => {
                matches!(
                    self.failure_stage,
                    FailureStage::ResponseHeaders
                        | FailureStage::ErrorBodyRead
                        | FailureStage::StreamFirstToken
                ) && match self.raw_status {
                    Some(status) => Self::is_transient_status(status),
                    None => false,
                }
            }
            UpstreamErrorKind::FirstTokenTimeout => {
                matches!(self.failure_stage, FailureStage::StreamFirstToken)
                    && self.raw_status.is_none()
            }
            UpstreamErrorKind::EmbeddedError
            | UpstreamErrorKind::StreamStalled
            | UpstreamErrorKind::ResponseParseFailed
            | UpstreamErrorKind::Cancelled
            | UpstreamErrorKind::DeadlineExceeded
            | UpstreamErrorKind::SsrfBlocked
            | UpstreamErrorKind::InvalidConfig
            | UpstreamErrorKind::OversizeResponse => false,
        }
    }
}

impl fmt::Display for UpstreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(status) = self.raw_status {
            write!(f, "[{:?} HTTP {}] {}", self.kind, status, self.message)
        } else {
            write!(f, "[{:?}] {}", self.kind, self.message)
        }
    }
}

impl std::error::Error for UpstreamError {}
