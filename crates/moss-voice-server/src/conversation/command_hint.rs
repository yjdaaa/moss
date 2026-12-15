use super::*;

/// 小智固件的拍照工具在大模型工具清单里的名字（[`DeviceTools`] 加 `device__` 前缀、`.` 换成 `_`）
pub(super) const DEVICE_CAMERA_TOOL: &str = "device__self_camera_take_photo";

/// 命令词纠正只用于这么短的识别结果（n101）：停止 / 退出命令本来就短，长句以识别为准。
pub(super) const MAX_COMMAND_FUSION_CHARS: usize = 4;
/// 识别结果像被听错的命令、命令词结果还没到时最多等这么久（n101）；尾音送完后结果不会再来，
/// 最多只等到那时（[`TurnGate::command_hint_until`]，n115）
pub(super) const COMMAND_HINT_WAIT: Duration = Duration::from_millis(500);
/// 尾音最后一段送进判停流后，命令词结果经辅助程序回来的余量
pub(super) const COMMAND_HINT_IPC_MARGIN: Duration = Duration::from_millis(100);
/// 退出类“相同的字”只认这几个（n115）：“一 / 再”太常见，“第一个”“再来一次”不能因此等命令词结果；
/// 实测的听错说法（跪下、看一下、问一下、待见……）都含“下 / 见”
pub(super) const EXIT_HINT_CHARS: &str = "退下见";

/// 识别结果像不像被听错的命令词（n101）：没识别出字；或者不超过 4 个字、且和这类命令词有相同的字
/// （噪声里实测的错法：“跪下 / 会一下 / 不理下 / 看一下”之于“退下 / 退一下”，“待见”之于“再见”，“天下”之于“停下”）；
/// 停止类再放过“停”的单个同音 / 近音字（“听 / 挺”）。“好的”“挺好”这类说法与命令词没有相同的字，命令词模型误报时也不会被改成命令。
/// 停止类会走急停，所以带否定或“暂 / 等”的说法（“别停”“不要停”“暂停”“等一下”）一律不纠正（n114）。
pub(crate) fn command_hint_fits(
    kind: moss_voice_providers::local::CommandKeyword,
    normalized: &str,
) -> bool {
    let length = normalized.chars().count();
    if length == 0 {
        return true;
    }
    if length > MAX_COMMAND_FUSION_CHARS {
        return false;
    }
    if kind == moss_voice_providers::local::CommandKeyword::Stop
        && normalized.chars().any(|c| "别不没勿莫甭暂等".contains(c))
    {
        return false;
    }
    // 退出类放行“不理下”等噪声错听，但明确否定词（不要/不用/别/勿/莫/甭）绝不改判为退下
    if kind == moss_voice_providers::local::CommandKeyword::Exit
        && (normalized.contains("不要")
            || normalized.contains("不用")
            || normalized.chars().any(|c| "别勿莫甭".contains(c)))
    {
        return false;
    }
    // 单个字只放过“停”的同音 / 近音字：“好 / 嗯 / 对”这类单字回答不能被命令词模型误报改成急停
    if kind == moss_voice_providers::local::CommandKeyword::Stop
        && length == 1
        && normalized.chars().all(|c| "听挺亭庭婷廷艇定顶".contains(c))
    {
        return true;
    }
    moss_voice_providers::local::COMMAND_KEYWORDS
        .iter()
        .filter(|(_, _, of)| *of == kind)
        .any(|(_, label, _)| {
            label.chars().any(|c| {
                normalized.contains(c)
                    && (kind != moss_voice_providers::local::CommandKeyword::Exit
                        || EXIT_HINT_CHARS.contains(c))
            })
        })
}

pub(super) fn split_speech_clauses(trimmed: &str) -> Vec<&str> {
    trimmed
        .split(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '，' | '。' | '！' | '？' | '、' | '；' | ',' | '.' | '!' | '?' | ';'
                )
        })
        .filter(|part| !part.is_empty())
        .collect()
}

pub(super) fn prev_clause_is_pure_negation(clauses: &[&str]) -> bool {
    if clauses.len() < 2 {
        return false;
    }
    let prev = crate::fast::normalized(clauses[clauses.len() - 2]);
    !prev.is_empty() && prev.chars().all(|c| "不别要用先千万勿莫甭".contains(c))
}

pub(super) fn is_multi_clause_question_or_negated_prefix(trimmed: &str) -> bool {
    let clauses = split_speech_clauses(trimmed);
    if clauses.len() < 2 {
        return false;
    }
    trimmed.ends_with('?') || trimmed.ends_with('？') || prev_clause_is_pure_negation(&clauses)
}

/// 命令词模型已命中退出词时，按标点/空白拆分原句并对最后一个分句做退出短语校验（不放宽 `MAX_COMMAND_FUSION_CHARS`）：
/// 例如“没有，没有，退一下吧。”→ 末分句“退一下吧”命中退出快路径；
/// 多分句疑问句（以 `?`/`？` 结尾）、单句长文、末分句含否定/反问（“不要，不要退下”“你说退下，我就退下吗”）
/// 或前一小句全由否定字构成（“不，退下”“不不，退下”“不要，退下”“不要不要，退下”“别别，退下”“千万不要，退下”）均不触发。
pub(super) fn trailing_exit_clause_matches(text: &str, exit_words: &[String]) -> bool {
    let trimmed = text.trim();
    if trimmed.ends_with('?') || trimmed.ends_with('？') {
        return false;
    }
    let clauses = split_speech_clauses(trimmed);
    if clauses.len() < 2 || prev_clause_is_pure_negation(&clauses) {
        return false;
    }
    is_exit_phrase(clauses[clauses.len() - 1], exit_words)
}

pub(super) fn fuse_command_keyword_hint_with(
    kind: moss_voice_providers::local::CommandKeyword,
    text: &str,
    exit_words: &[String],
) -> Option<&'static str> {
    if crate::fast::is_stop(text) || is_exit_phrase(text, exit_words) {
        return None;
    }
    if kind == moss_voice_providers::local::CommandKeyword::Exit {
        let trimmed = text.trim();
        // 多分句疑问句（如“算了，退下？”）与纯否定前分句（如“不，退下”“不不，退下”）直接拦截不落入短句融合；
        // 单句短错听（如“看一下？”“问一下？”）保留 n101/n115 改判
        if is_multi_clause_question_or_negated_prefix(trimmed) {
            return None;
        }
        if trailing_exit_clause_matches(trimmed, exit_words) {
            return Some("退下");
        }
    }
    let normalized = crate::fast::normalized(text);
    if !command_hint_fits(kind, &normalized) {
        return None;
    }
    Some(match kind {
        moss_voice_providers::local::CommandKeyword::Stop => "停",
        moss_voice_providers::local::CommandKeyword::Exit => "退下",
    })
}

/// 命令词模型命中后对识别文本做融合改判（供会话与全链路连贯试跑共用同一规则）：
/// 已是明确停止 / 退出意图时不改；命令词命中退出时支持多段语句的末分句精确命中退出短语，
/// 其余仅在识别文本为空或 ≤4 字且符合同字 / 近音条件时改判为“停”或“退下”。
pub fn fuse_command_keyword_hint(
    kind: moss_voice_providers::local::CommandKeyword,
    text: &str,
) -> Option<&'static str> {
    let defaults = ConversationSettings::default();
    fuse_command_keyword_hint_with(kind, text, &defaults.exit_words)
}

/// 判断识别文本是否命中默认整句退出短令（如“退下 / 再见 / 退一下”，供会话与连贯试跑共用快路径判断）。
pub fn is_default_exit_phrase(text: &str) -> bool {
    let defaults = ConversationSettings::default();
    is_exit_phrase(text, &defaults.exit_words)
}

pub(super) fn is_exit_phrase(text: &str, exit_words: &[String]) -> bool {
    const PREFIXES: &[&str] = &[
        "你好小智",
        "小智同学",
        "小智",
        "好了",
        "好的",
        "好吧",
        "行了",
        "可以了",
        "那就",
        "那你",
        "那",
        "你可以",
        "你先",
        "你就",
        "你",
        "先",
    ];
    const SUFFIXES: &[&str] = &["去吧", "吧", "了", "啊", "啦", "呀", "哦", "咯"];
    let normalized = crate::fast::normalized(text);
    let mut core = normalized.as_str();
    let matches = |core: &str| {
        !core.is_empty()
            && exit_words.iter().any(|word| {
                let w = crate::fast::normalized(word);
                !w.is_empty()
                    && core.strip_prefix(&w).is_some_and(|rest| {
                        rest.is_empty() || rest == w || rest.strip_prefix(&w) == Some(w.as_str())
                    })
            })
    };
    if matches(core) {
        return true;
    }
    for _ in 0..3 {
        if let Some(rest) = PREFIXES.iter().find_map(|p| core.strip_prefix(p)) {
            core = rest;
            if matches(core) {
                return true;
            }
        }
    }
    for _ in 0..2 {
        if let Some(rest) = SUFFIXES.iter().find_map(|p| core.strip_suffix(p)) {
            core = rest;
            if matches(core) {
                return true;
            }
        }
    }
    false
}
