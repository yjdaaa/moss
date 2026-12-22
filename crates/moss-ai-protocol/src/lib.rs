//! MOSS Rank 0 公共 AI 协议层。
//!
//! 职责边界（见 `docs/integration/model-provider-registry-plan.md` §1.3）：
//! - 不依赖工作区内任何其他 crate（包括 `laser-contracts` 与 `laser-core`）；
//! - 仅返回协议自有类型、受限原始字节与封闭结构化错误，不做图片解码、灰度清洗或上层 API DTO 映射；
//! - `default = []` 为零网络依赖纯核心，供 `laser-runtime` 与纯测试直接使用；网络客户端通过可选 `blocking` / `async` 特性启用，两者可同时开启。

pub mod capability;
pub mod catalog;
pub mod dialect;
pub mod error;
pub mod image_async_task;
pub mod image_chat;
pub mod image_gemini;
pub mod model_catalog;
pub mod registry;
pub mod ssrf;
pub mod url;

#[cfg(any(feature = "blocking", feature = "async"))]
pub mod http_client;

/// 全部出站 AI 模型、测连与媒体下载请求统一的 User-Agent（小写 `moss/<ver>`）。
pub const USER_AGENT: &str = concat!("moss/", env!("CARGO_PKG_VERSION"));
