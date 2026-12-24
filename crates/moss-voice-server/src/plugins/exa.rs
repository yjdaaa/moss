//! Exa search (`POST /search`)：只要标题、链接和摘录，不抓取结果页面。
use super::http::{self, FetchError};
use reqwest::{Method, blocking::Client};
use serde_json::{Value, json};

/// 官方地址固定写死，不提供自定义地址；测试另传回环地址。
pub const OFFICIAL_HOST: &str = "https://api.exa.ai";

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
    url.set_path("/search");
    url.set_query(None);
    http::build_json_request(
        client,
        Method::POST,
        &url,
        Some(("Authorization", &format!("Bearer {token}"))),
        Some(json!({
            "query": query,
            "type": "auto",
            "numResults": 5,
            "contents": {"highlights": true},
        })),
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
            // 官方说明结果字段“可能包含”，没有标题的网页用链接代替；摘录按语义片段返回，可能为空
            let title = row["title"]
                .as_str()
                .filter(|title| !title.trim().is_empty())
                .unwrap_or(url);
            let highlights: Vec<&str> = match &row["highlights"] {
                Value::Null => Vec::new(),
                Value::Array(parts) => parts
                    .iter()
                    .map(|part| part.as_str().ok_or(FetchError::InvalidResponse))
                    .collect::<Result<_, _>>()?,
                _ => return Err(FetchError::InvalidResponse),
            };
            let content: String = highlights.join(" … ").chars().take(500).collect();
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
        assert_eq!(request.url().as_str(), "https://api.exa.ai/search");
        assert_eq!(request.headers()["Authorization"], "Bearer fixture-token");
        assert!(!request.headers().contains_key("x-api-key"));
        let body: Value =
            serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(body["query"], "问题");
        assert_eq!(body["contents"], json!({"highlights": true}));
    }

    #[test]
    fn optional_fields_may_be_missing_but_wrong_shapes_fail() {
        let parsed = parse(&json!({"results": [
            {"title": "标题", "url": "https://a.example/1", "highlights": ["甲", "乙"]},
            {"url": "https://a.example/2"},
        ]}))
        .unwrap();
        assert_eq!(parsed["results"][0]["content"], "甲 … 乙");
        assert_eq!(parsed["results"][1]["title"], "https://a.example/2");
        assert_eq!(parsed["results"][1]["content"], "");
        for bad in [
            json!({"error": "x"}),
            json!({"results": [{"title": "t"}]}),
            json!({"results": [{"url": "file:///private"}]}),
            json!({"results": [{"url": "https://a.example", "highlights": "text"}]}),
            json!({"results": [{"url": "https://a.example", "highlights": [1]}]}),
        ] {
            assert_eq!(
                parse(&bad).unwrap_err(),
                FetchError::InvalidResponse,
                "{bad}"
            );
        }
    }
}
