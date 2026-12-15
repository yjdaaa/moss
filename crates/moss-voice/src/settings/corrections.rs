use super::*;

/// 激光行业与本机设备高频 ASR 同音错词内置预设（0ms 本地替换，云端/本地识别均生效）。
pub const BUILTIN_ASR_CORRECTIONS: &[(&str, &str)] = &[
    ("段木", "椴木"),
    ("端木", "椴木"),
    ("断木", "椴木"),
    ("缎木", "椴木"),
    ("亚克立", "亚克力"),
    ("雅克力", "亚克力"),
    ("压克力", "亚克力"),
    ("一宿", "翼宿"),
    ("亦宿", "翼宿"),
    ("义宿", "翼宿"),
    ("异宿", "翼宿"),
    ("牛皮指", "牛皮纸"),
    ("胶合版", "胶合板"),
    ("走边筐", "走边框"),
    // 2026-11-15 整链实测里 SenseVoice / FireRed 的高频错字；“公寓”是正常词，只在后接“调到”时纠正；
    // 不收“工率”（会把“开工率”“加工率”改错）
    ("公率", "功率"),
    ("攻率", "功率"),
    ("公寓调到", "功率调到"),
    ("激光鸡", "激光机"),
];

pub(super) const PROTECTED_STOP_WORDS: &[&str] = &[
    "停",
    "急停",
    "停止",
    "立刻停",
    "马上停",
    "快停",
    "取消",
    "停止加工",
    "暂停",
    "退出",
    "再见",
    "拜拜",
    "退下",
    "退一下",
    "关闭对话",
    "确认",
    "开始",
];

pub(super) fn parse_correction_pair(raw: &str) -> Result<Option<(String, String)>, String> {
    if raw.chars().any(char::is_control) {
        return Err("同音纠错规则不能包含控制字符".into());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let split = trimmed
        .split_once('=')
        .or_else(|| trimmed.split_once("->"))
        .or_else(|| trimmed.split_once('→'))
        .or_else(|| trimmed.split_once('＝'));
    let Some((wrong_raw, right_raw)) = split else {
        return Err("每条同音纠错请按“错词=正词”填写（如 段木=椴木）".into());
    };
    let wrong = wrong_raw.trim();
    let right = right_raw.trim();
    if wrong.is_empty() || right.is_empty() {
        return Err("同音纠错的错词与正词都不能为空".into());
    }
    if wrong == right {
        return Err("同音纠错的错词与正词不能相同".into());
    }
    if wrong.contains('=') || right.contains('=') {
        return Err("单条同音纠错只能包含一个“=”分隔符".into());
    }
    if wrong.chars().count() > 24 || right.chars().count() > 24 {
        return Err("同音纠错单侧最多 24 个字符".into());
    }
    if PROTECTED_STOP_WORDS
        .iter()
        .any(|protected| wrong.eq_ignore_ascii_case(protected))
    {
        return Err(format!("安全保护词“{wrong}”不允许被同音纠错改写"));
    }
    if contains_dangerous_gcode_or_grbl(right) {
        return Err("同音纠错目标词不能包含 G-code 或控制器 $n= 指令".into());
    }
    Ok(Some((wrong.to_owned(), right.to_owned())))
}

pub fn normalize_asr_corrections(entries: &[String]) -> Result<Vec<String>, String> {
    if entries.len() > 64 {
        return Err("自定义同音纠错最多 64 条".into());
    }
    let mut pairs: Vec<(String, String)> = Vec::new();
    for entry in entries {
        let Some((wrong, right)) = parse_correction_pair(entry)? else {
            continue;
        };
        if let Some(existing) = pairs.iter_mut().find(|(w, _)| w == &wrong) {
            existing.1 = right;
        } else {
            pairs.push((wrong, right));
        }
    }
    let formatted: Vec<String> = pairs.into_iter().map(|(w, r)| format!("{w}={r}")).collect();
    if formatted.iter().map(String::len).sum::<usize>() > 4096 {
        return Err("同音纠错总长度超过 4096 字节".into());
    }
    Ok(formatted)
}

/// n164 解析一条合成读音纠正 `原文=读法`（也认 `->`、`→`、全角等号）；空行返回 `None`。
pub(super) fn parse_reading_pair(raw: &str) -> Result<Option<(String, String)>, String> {
    if raw.chars().any(char::is_control) {
        return Err("读音纠正不能包含控制字符".into());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let split = trimmed
        .split_once('=')
        .or_else(|| trimmed.split_once("->"))
        .or_else(|| trimmed.split_once('→'))
        .or_else(|| trimmed.split_once('＝'));
    let Some((text_raw, reading_raw)) = split else {
        return Err("每条读音纠正请按“原文=读法”填写（如 G-code=G 代码）".into());
    };
    let (text, reading) = (text_raw.trim(), reading_raw.trim());
    if text.is_empty() || reading.is_empty() {
        return Err("读音纠正的原文与读法都不能为空".into());
    }
    if text == reading {
        return Err("读音纠正的原文与读法不能相同".into());
    }
    if text.contains('=') || reading.contains('=') {
        return Err("单条读音纠正只能包含一个“=”分隔符".into());
    }
    if text.chars().count() > 32 || reading.chars().count() > 32 {
        return Err("读音纠正单侧最多 32 个字符".into());
    }
    // 安全相关的话必须按原文念出来
    if text.contains("急停") || reading.contains("急停") || "急停".contains(text) {
        return Err("读音纠正不能改写“急停”".into());
    }
    Ok(Some((text.to_owned(), reading.to_owned())))
}

/// n164 校验并规范化合成读音纠正：最多 64 条、同一原文以后填的为准、总长不超过 4096 字节。
pub fn normalize_tts_readings(entries: &[String]) -> Result<Vec<String>, String> {
    if entries.len() > 64 {
        return Err("读音纠正最多 64 条".into());
    }
    let mut pairs: Vec<(String, String)> = Vec::new();
    for entry in entries {
        let Some((text, reading)) = parse_reading_pair(entry)? else {
            continue;
        };
        if let Some(existing) = pairs.iter_mut().find(|(t, _)| t == &text) {
            existing.1 = reading;
        } else {
            pairs.push((text, reading));
        }
    }
    let formatted: Vec<String> = pairs.into_iter().map(|(t, r)| format!("{t}={r}")).collect();
    if formatted.iter().map(String::len).sum::<usize>() > 4096 {
        return Err("读音纠正总长度超过 4096 字节".into());
    }
    Ok(formatted)
}

/// n164 运行时用的读音纠正表：按原文字数降序，长词先替换，免得短词截断长词。没有内置规则（没实测过的读法不猜）。
pub fn effective_tts_readings(custom: &[String]) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for item in custom {
        if let Ok(Some((t, r))) = parse_reading_pair(item)
            && !pairs.iter().any(|(et, _)| et == &t)
        {
            pairs.push((t, r));
        }
    }
    pairs.sort_by_key(|pair| std::cmp::Reverse(pair.0.chars().count()));
    pairs
}

/// 合并自定义纠错与内置激光行业同音词（自定义优先覆盖同错词），按错词字数降序排列避免短词截断长词。
pub fn effective_asr_corrections(
    include_builtin: bool,
    custom: &[String],
) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for item in custom {
        if let Ok(Some((w, r))) = parse_correction_pair(item)
            && !pairs.iter().any(|(ew, _)| ew == &w)
        {
            pairs.push((w, r));
        }
    }
    if include_builtin {
        for &(w, r) in BUILTIN_ASR_CORRECTIONS {
            if !pairs.iter().any(|(ew, _)| ew == w) {
                pairs.push((w.to_owned(), r.to_owned()));
            }
        }
    }
    pairs.sort_by_key(|pair| std::cmp::Reverse(pair.0.chars().count()));
    pairs
}
