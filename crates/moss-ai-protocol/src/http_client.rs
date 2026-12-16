//! 受限 HTTP 客户端基线构造器（按可选 `blocking` / `async` 特性分别启用，两者可同时开启）。
//!
//! 统一注入小写 `User-Agent: moss/<ver>`、强制 `redirect::Policy::none()`，并支持回环禁代理与付费请求禁自动重试。

use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpClientOptions {
    pub connect_timeout: Duration,
    pub no_proxy: bool,
    /// 付费生图 / 异步任务提交客户端设为 `true`，彻底关闭 reqwest 底层自动重试。
    pub disable_retries: bool,
}

impl Default for HttpClientOptions {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(10),
            no_proxy: false,
            disable_retries: false,
        }
    }
}

#[cfg(feature = "blocking")]
pub fn blocking_client_builder(opts: HttpClientOptions) -> reqwest::blocking::ClientBuilder {
    let mut builder = reqwest::blocking::Client::builder()
        .user_agent(crate::USER_AGENT)
        .connect_timeout(opts.connect_timeout)
        .redirect(reqwest::redirect::Policy::none());
    if opts.no_proxy {
        builder = builder.no_proxy();
    }
    if opts.disable_retries {
        builder = builder.retry(reqwest::retry::never());
    }
    builder
}

#[cfg(feature = "async")]
pub fn async_client_builder(opts: HttpClientOptions) -> reqwest::ClientBuilder {
    let mut builder = reqwest::Client::builder()
        .user_agent(crate::USER_AGENT)
        .connect_timeout(opts.connect_timeout)
        .redirect(reqwest::redirect::Policy::none());
    if opts.no_proxy {
        builder = builder.no_proxy();
    }
    if opts.disable_retries {
        builder = builder.retry(reqwest::retry::never());
    }
    builder
}
