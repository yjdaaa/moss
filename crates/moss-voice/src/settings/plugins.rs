use super::*;

pub(super) fn deserialize_present_bool<'de, D>(deserializer: D) -> Result<Option<bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    bool::deserialize(deserializer).map(Some)
}

pub(super) fn default_lunar_offset() -> i32 {
    480
}

pub(super) fn default_weather_auth() -> String {
    "api_key".into()
}

pub(super) fn default_search_host() -> String {
    "https://api.tavily.com".into()
}

pub(super) fn default_metaso_host() -> String {
    "https://metaso.cn".into()
}

#[derive(Deserialize)]
pub(super) struct BuiltinPluginsWire {
    #[serde(default)]
    llm_web_search: bool,
    #[serde(default)]
    weather_enabled: bool,
    #[serde(default)]
    weather_host: String,
    #[serde(default)]
    weather_latitude: Option<f64>,
    #[serde(default)]
    weather_longitude: Option<f64>,
    #[serde(default = "default_weather_auth")]
    weather_auth: String,
    #[serde(default)]
    lunar_enabled: bool,
    #[serde(default, deserialize_with = "deserialize_present_bool")]
    lunar_timezone_custom: Option<bool>,
    #[serde(default = "default_lunar_offset")]
    lunar_utc_offset_minutes: i32,
    #[serde(default)]
    news_enabled: bool,
    #[serde(default)]
    news_sources: Vec<NewsSource>,
    #[serde(default)]
    search_enabled: bool,
    #[serde(default)]
    search_provider: SearchProvider,
    #[serde(default = "default_search_host")]
    search_host: String,
    #[serde(default = "default_metaso_host")]
    metaso_host: String,
    #[serde(default)]
    rag_enabled: bool,
    #[serde(default)]
    rag_host: String,
    #[serde(default)]
    rag_dataset_ids: Vec<String>,
}

impl From<BuiltinPluginsWire> for BuiltinPlugins {
    fn from(wire: BuiltinPluginsWire) -> Self {
        let lunar_timezone_custom = wire
            .lunar_timezone_custom
            .unwrap_or(wire.lunar_utc_offset_minutes != 480);
        Self {
            llm_web_search: wire.llm_web_search,
            weather_enabled: wire.weather_enabled,
            weather_host: wire.weather_host,
            weather_latitude: wire.weather_latitude,
            weather_longitude: wire.weather_longitude,
            weather_auth: wire.weather_auth,
            lunar_enabled: wire.lunar_enabled,
            lunar_timezone_custom,
            lunar_utc_offset_minutes: wire.lunar_utc_offset_minutes,
            news_enabled: wire.news_enabled,
            news_sources: wire.news_sources,
            search_enabled: wire.search_enabled,
            search_provider: wire.search_provider,
            search_host: wire.search_host,
            metaso_host: wire.metaso_host,
            rag_enabled: wire.rag_enabled,
            rag_host: wire.rag_host,
            rag_dataset_ids: wire.rag_dataset_ids,
        }
    }
}

/// NV11 opt-in information tools; API secrets live only in app_secrets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "BuiltinPluginsWire")]
pub struct BuiltinPlugins {
    pub llm_web_search: bool,
    pub weather_enabled: bool,
    pub weather_host: String,
    pub weather_latitude: Option<f64>,
    pub weather_longitude: Option<f64>,
    pub weather_auth: String,
    pub lunar_enabled: bool,
    pub lunar_timezone_custom: bool,
    pub lunar_utc_offset_minutes: i32,
    pub news_enabled: bool,
    pub news_sources: Vec<NewsSource>,
    pub search_enabled: bool,
    pub search_provider: SearchProvider,
    pub search_host: String,
    pub metaso_host: String,
    pub rag_enabled: bool,
    pub rag_host: String,
    pub rag_dataset_ids: Vec<String>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewsSourceKind {
    #[default]
    Rss,
    Newsnow,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchProvider {
    #[default]
    Tavily,
    Metaso,
    /// Exa 与 Keenable 只走固定的官方地址，不存自定义地址。
    Exa,
    Keenable,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewsSource {
    pub id: String,
    #[serde(default)]
    pub kind: NewsSourceKind,
    #[serde(default)]
    pub source_id: String,
    pub url: String,
}
impl Default for BuiltinPlugins {
    fn default() -> Self {
        Self {
            llm_web_search: false,
            weather_enabled: false,
            weather_host: String::new(),
            weather_latitude: None,
            weather_longitude: None,
            weather_auth: "api_key".into(),
            lunar_enabled: false,
            lunar_timezone_custom: false,
            lunar_utc_offset_minutes: 480,
            news_enabled: false,
            news_sources: vec![],
            search_enabled: false,
            search_host: "https://api.tavily.com".into(),
            search_provider: SearchProvider::Tavily,
            metaso_host: "https://metaso.cn".into(),
            rag_enabled: false,
            rag_host: String::new(),
            rag_dataset_ids: vec![],
        }
    }
}
