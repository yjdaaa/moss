pub(super) fn default_speaker() -> i32 {
    50
}

pub(super) fn default_vad_model() -> String {
    "silero_vad".into()
}

pub(super) fn default_asr_model() -> String {
    "sense_voice".into()
}

pub(super) fn default_tts_model() -> String {
    "kokoro".into()
}
pub(super) fn default_kws_model() -> String {
    "kws_zipformer_zh".into()
}
pub(super) fn default_on() -> bool {
    true
}
pub(super) fn default_barge_in_ms() -> u32 {
    400
}

pub fn validate_barge_in_ms(ms: u64) -> Result<u32, String> {
    if (300..=600).contains(&ms) {
        Ok(ms as u32)
    } else {
        Err("插话时长须为 300 ~ 600 毫秒的整数".into())
    }
}

pub use laser_contracts::{
    DEFAULT_JEV_MODEL, DEFAULT_TYPESAFE_JEV_MODEL, LOCAL_LAYA_JEV_MODEL, LOCAL_ONEJEV_0_8B_MODEL,
    LOCAL_ONEJEV_4B_MODEL, LOCAL_ONEJEV_9B_MODEL, canonical_local_jev_model,
};

pub const LOCAL_JEV_MODEL_IDS: [&str; 4] = [
    LOCAL_ONEJEV_0_8B_MODEL,
    LOCAL_ONEJEV_4B_MODEL,
    LOCAL_ONEJEV_9B_MODEL,
    LOCAL_LAYA_JEV_MODEL,
];

pub fn default_jev_model() -> String {
    DEFAULT_JEV_MODEL.to_owned()
}

pub fn is_local_laya_model(raw: &str) -> bool {
    canonical_local_jev_model(raw) == Some(LOCAL_LAYA_JEV_MODEL)
}

pub fn is_local_onejev_model(raw: &str) -> bool {
    matches!(
        canonical_local_jev_model(raw),
        Some(LOCAL_ONEJEV_0_8B_MODEL | LOCAL_ONEJEV_4B_MODEL | LOCAL_ONEJEV_9B_MODEL)
    )
}

pub fn is_local_jev_model(raw: &str) -> bool {
    canonical_local_jev_model(raw).is_some()
}

/// 发往本地 `127.0.0.1:18090/v1/systemone` 的上游模型字段名：Laya 需 `"multilingual"`，OneJev 兼容别名 `"jev-latest"`。
pub fn local_jev_upstream_model_name(raw: &str) -> &'static str {
    if is_local_laya_model(raw) {
        "multilingual"
    } else {
        "jev-latest"
    }
}

/// 校验 Jev 决策模型名：允许 OpenRouter Decisions 的 `typesafe/jev-*`、TypeSafe 官方直连的 `jev-*`，
/// 或本地 `OneJev 1.6 (0.8B/4B/9B)` 与 `laya_multilingual`。
pub fn validate_jev_model(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if let Some(canonical) = canonical_local_jev_model(trimmed) {
        return Ok(canonical.to_owned());
    }
    use laser_runtime::jev_feedback::OfficialCloudJevOrigin;
    if OfficialCloudJevOrigin::OpenRouter
        .validate_model(trimmed)
        .is_ok()
        || OfficialCloudJevOrigin::TypeSafe
            .validate_model(trimmed)
            .is_ok()
    {
        return Ok(trimmed.to_owned());
    }
    if trimmed.starts_with("typesafe/jev-") || trimmed.starts_with("jev-") {
        return Err(
            "Jev 模型名称格式不正确（如 jev-latest、typesafe/jev-1.14、onejev_1_6_0_8b 或 laya_multilingual）"
                .into(),
        );
    }
    Err(
        "Jev 模型须以 jev- 或 typesafe/jev- 开头，或选用本地 OneJev 1.6（0.8B/4B/9B）/ laya_multilingual"
            .into(),
    )
}
pub fn normalize_hotwords(words: &[String]) -> Result<Vec<String>, String> {
    if words.len() > 64 {
        return Err("自定义热词最多 64 条".into());
    }
    let mut normalized = Vec::new();
    for word in words {
        if word.chars().any(char::is_control) {
            return Err("热词不能包含控制字符".into());
        }
        let word = word.trim();
        if word.is_empty() {
            continue;
        }
        if word.chars().count() > 32 {
            return Err("每条热词最多 32 个字符".into());
        }
        if !normalized.iter().any(|v| v == word) {
            normalized.push(word.to_owned());
        }
    }
    if normalized.iter().map(String::len).sum::<usize>() > 4096 {
        return Err("热词总长度超过 4096 字节".into());
    }
    Ok(normalized)
}

/// 顺序保留自定义词、材料名称和行业词；运行时只取有界集合，不写入数据库。
pub fn effective_hotwords(custom: &[String], materials: &[String]) -> Vec<String> {
    let industry = [
        "激光",
        "雕刻",
        "切割",
        "功率",
        "速度",
        "椴木",
        "亚克力",
        "牛皮纸",
        "急停",
        "停止",
        "原点",
        "毫米",
    ];
    let mut words = Vec::new();
    for word in custom
        .iter()
        .chain(materials.iter())
        .map(String::as_str)
        .chain(industry)
    {
        if words.len() >= 64 {
            break;
        }
        if word.is_empty()
            || word.chars().count() > 32
            || word.chars().any(char::is_control)
            || words.iter().any(|v| v == word)
        {
            continue;
        }
        words.push(word.to_owned());
    }
    words
}
