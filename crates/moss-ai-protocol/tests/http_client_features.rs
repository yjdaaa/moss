#[cfg(feature = "blocking")]
#[test]
fn blocking_client_builder_compiles_with_no_proxy_and_no_retries() {
    use moss_ai_protocol::http_client::{HttpClientOptions, blocking_client_builder};
    use std::time::Duration;

    let client = blocking_client_builder(HttpClientOptions {
        connect_timeout: Duration::from_secs(5),
        no_proxy: true,
        disable_retries: true,
    })
    .build();
    assert!(client.is_ok());
}

#[cfg(feature = "async")]
#[test]
fn async_client_builder_compiles_with_no_proxy_and_no_retries() {
    use moss_ai_protocol::http_client::{HttpClientOptions, async_client_builder};
    use std::time::Duration;

    let client = async_client_builder(HttpClientOptions {
        connect_timeout: Duration::from_secs(5),
        no_proxy: true,
        disable_retries: true,
    })
    .build();
    assert!(client.is_ok());
}
