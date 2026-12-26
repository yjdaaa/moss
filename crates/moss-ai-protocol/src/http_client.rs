//! 受限 HTTP 客户端基线构造器（按可选 `blocking` / `async` 特性分别启用，两者可同时开启）。
//!
//! 统一注入小写 `User-Agent: moss/<ver>`、强制 `redirect::Policy::none()`，并支持回环禁代理与付费请求禁自动重试。

use std::time::Duration;

#[cfg(feature = "async")]
pub mod typesafe {
    use super::*;
    use std::sync::OnceLock;

    const TYPESAFE_CLIENT_OPTIONS: HttpClientOptions = HttpClientOptions {
        connect_timeout: Duration::from_secs(10),
        no_proxy: false,
        disable_retries: true,
    };

    // 池中只保留连接，真实请求仍由调用方现场解析密钥和授权范围。
    pub fn client() -> Result<reqwest::Client, &'static str> {
        static POOL: OnceLock<Result<reqwest::Client, &'static str>> = OnceLock::new();
        POOL.get_or_init(|| {
            async_client_builder(TYPESAFE_CLIENT_OPTIONS)
                .pool_idle_timeout(Duration::from_secs(90))
                .pool_max_idle_per_host(8)
                .build()
                .map_err(|_| "无法创建 TypeSafe 客户端")
        })
        .clone()
    }

    pub async fn warm_pool() -> Result<(), &'static str> {
        warm(crate::catalog::TYPESAFE_MODELS_URL).await
    }

    async fn warm(url: &str) -> Result<(), &'static str> {
        let mut response = client()?
            .get(url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|_| "建连或请求失败")?;
        let mut remaining = 64 * 1024_usize;
        while let Some(part) = response.chunk().await.map_err(|_| "响应中断")? {
            remaining = remaining.checked_sub(part.len()).ok_or("响应超过 64 KiB")?;
        }
        Ok(())
    }

    #[test]
    fn anonymous_warmup_drains_forbidden_and_reuses_socket_for_one_decision() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut input = BufReader::new(socket);
            for (method, status) in [
                ("GET /v1/models", "403 Forbidden"),
                ("POST /v1/systemone", "200 OK"),
            ] {
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert_ne!(input.read_line(&mut headers).unwrap(), 0);
                }
                assert!(headers.starts_with(method));
                assert_eq!(
                    headers.to_lowercase().matches("authorization:").count(),
                    usize::from(method.starts_with("POST"))
                );
                write!(
                    input.get_mut(),
                    "HTTP/1.1 {status}\r\nContent-Length: 2\r\n\r\n{{}}"
                )
                .unwrap();
            }
        });
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                warm(&format!("{base}/v1/models")).await.unwrap();
                let response = client()
                    .unwrap()
                    .post(format!("{base}/v1/systemone"))
                    .bearer_auth("test-only")
                    .timeout(Duration::from_secs(3))
                    .send()
                    .await
                    .unwrap();
                assert!(response.status().is_success());
            });
        server.join().unwrap();
    }

    #[test]
    fn typesafe_client_disables_reqwest_retries() {
        const {
            assert!(
                TYPESAFE_CLIENT_OPTIONS.disable_retries,
                "TypeSafe 官方决策客户端必须关闭 reqwest 底层自动重试"
            );
        }
        assert!(client().is_ok());
    }
}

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
