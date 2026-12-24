//! Keenable search (`POST /v1/search`)：只要标题、链接和摘要，不抓取结果页面。
use super::http::{self, FetchError};
use reqwest::{Method, blocking::Client};
use serde_json::{Value, json};

/// 官方地址固定写死，不提供自定义地址；测试另传回环地址。
pub const OFFICIAL_HOST: &str = "https://api.keenable.ai";

pub fn search(client: &Client, base: &str, token: &str, query: &str) -> Result<Value, FetchError> {
    let request = build_request(client, base, token, query)?;
    parse(&http::send_json(client, request)?)
}

fn build_request(
    client: &Client,
    base: &str,
    token: &str,
    query: &str,
) -> Result<reqwest::blocking::Request, FetchError> {
    if query.trim().is_empty()
        || !(1..=500).contains(&query.chars().count())
        || token.trim().is_empty()
    {
        return Err(FetchError::InvalidResponse);
    }
    let mut url = http::validate_endpoint(base, false)?;
    url.set_path("/v1/search");
    url.set_query(None);
    http::build_json_request(
        client,
        Method::POST,
        &url,
        Some(("X-API-Key", token)),
        Some(json!({"query": query, "max_results": 5, "snippet_max_length": 500})),
    )
}

pub fn parse(value: &Value) -> Result<Value, FetchError> {
    let rows = value["results"]
        .as_array()
        .ok_or(FetchError::InvalidResponse)?;
    let rows = rows
        .iter()
        .take(5)
        .map(|row| {
            let url = http::public_result_url(&row["url"])?;
            let title = row["title"]
                .as_str()
                .filter(|title| !title.trim().is_empty())
                .ok_or(FetchError::InvalidResponse)?;
            // 官方标注 snippet 可缺省
            let content = match &row["snippet"] {
                Value::Null => "",
                Value::String(text) => text,
                _ => return Err(FetchError::InvalidResponse),
            };
            let content: String = content.chars().take(500).collect();
            Ok(json!({"title": title, "url": url, "content": content}))
        })
        .collect::<Result<Vec<_>, FetchError>>()?;
    Ok(json!({"results": rows}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_contract() {
        let request = build_request(
            &http::client().unwrap(),
            OFFICIAL_HOST,
            "fixture-token",
            "问题",
        )
        .unwrap();
        assert_eq!(request.method(), Method::POST);
        assert_eq!(request.url().as_str(), "https://api.keenable.ai/v1/search");
        assert_eq!(request.headers()["X-API-Key"], "fixture-token");
        assert!(!request.headers().contains_key("authorization"));
        let body: Value =
            serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(
            body,
            json!({"query": "问题", "max_results": 5, "snippet_max_length": 500})
        );
    }

    #[test]
    fn snippet_is_optional_but_title_and_url_are_required() {
        let parsed =
            parse(&json!({"results": [{"title": "标题", "url": "https://a.example/1"}]})).unwrap();
        assert_eq!(parsed["results"][0]["content"], "");
        for bad in [
            json!({"error": "x"}),
            json!({"results": [{"title": "t"}]}),
            json!({"results": [{"url": "https://a.example"}]}),
            json!({"results": [{"title": "t", "url": "https://user:key@a.example"}]}),
            json!({"results": [{"title": "t", "url": "https://a.example", "snippet": {}}]}),
        ] {
            assert_eq!(
                parse(&bad).unwrap_err(),
                FetchError::InvalidResponse,
                "{bad}"
            );
        }
    }
}
