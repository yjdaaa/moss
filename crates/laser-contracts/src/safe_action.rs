use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
pub struct LaserSafeActionArgs {
    pub action: String,
    /// 仅交互端解除报警携带，审批重放必须保留，不向 MCP 宣告。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub unlock_token: Option<String>,
    #[serde(default)]
    pub baudrate: Option<i32>,
    #[serde(default)]
    pub confirmed: Option<bool>,
    #[serde(default)]
    pub connection_mode: Option<String>,
    #[serde(default)]
    pub dry_run: Option<bool>,
    #[serde(default)]
    pub feed_rate: Option<f64>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub http_port: Option<i32>,
    #[serde(default)]
    pub port: Option<String>,
    #[serde(default)]
    pub power: Option<f64>,
    #[serde(default)]
    pub telnet_port: Option<i32>,
    #[serde(default)]
    pub timeout: Option<f64>,
    #[serde(default)]
    pub transport: Option<String>,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub z: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unlock_token_round_trips_outside_mcp_schema() {
        let args = LaserSafeActionArgs {
            action: "unlock".into(),
            unlock_token: Some("snapshot".into()),
            ..Default::default()
        };
        let encoded = serde_json::to_value(&args).unwrap();
        assert_eq!(encoded["unlock_token"], "snapshot");
        assert_eq!(
            serde_json::from_value::<LaserSafeActionArgs>(encoded).unwrap(),
            args
        );
        let schema = schemars::schema_for!(LaserSafeActionArgs);
        let keys: Vec<_> = schema
            .schema
            .object
            .unwrap()
            .properties
            .into_keys()
            .collect();
        assert_eq!(
            keys,
            [
                "action",
                "baudrate",
                "confirmed",
                "connection_mode",
                "dry_run",
                "feed_rate",
                "host",
                "http_port",
                "port",
                "power",
                "telnet_port",
                "timeout",
                "transport",
                "x",
                "y",
                "z"
            ]
        );
    }
}
