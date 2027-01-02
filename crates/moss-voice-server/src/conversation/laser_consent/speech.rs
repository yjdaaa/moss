use super::Request;

pub(super) fn normalize(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '，' | ',' | '。' | '！' | '!'))
        .collect()
}

// 只接受完整短句，不在一句话里搜索同意词。疑问、否定、修改或延期一律不能被前缀吞掉。
fn agrees(label: &str, raw_user: &str, require_explicit: bool) -> bool {
    let trimmed = raw_user.trim();
    // 仅在“小智”后有显式停顿标点或空白时剥离称呼；无标点的“小智好”按打招呼拒绝。
    let rest = trimmed
        .strip_prefix("小智")
        .filter(|after| {
            after.chars().next().is_some_and(|c| {
                c.is_whitespace() || matches!(c, '，' | ',' | '。' | '！' | '!' | '、')
            })
        })
        .unwrap_or(trimmed);
    let user = normalize(rest);
    let user = user.as_str();
    if user.is_empty()
        || user.contains(['？', '?'])
        || user.ends_with(['吗', '呢', '么'])
        // 这几个词加“吧”是在反问或陈述，“好吧”“行吧”“开始吧”才是同意
        || [
            "对吧",
            "是的吧",
            "没问题吧",
            "可以吧",
            "确定吧",
            "同意吧",
            "开始了吧",
        ]
        .iter()
        .any(|s| user.ends_with(s))
    {
        return false;
    }
    let user = user
        .strip_suffix('吧')
        .filter(|s| !s.ends_with('了'))
        .unwrap_or(user);
    let particles = ["好的", "好", "嗯", "行", "对", "是的", "可以", "没问题"];
    let explicit = ["确认", "同意", "确定"];
    if explicit.contains(&user) {
        return true;
    }
    if !require_explicit && particles.contains(&user) {
        return true;
    }
    let action = |s: &str| {
        s == label
            || (label == "开始"
                && matches!(
                    s,
                    "开始加工" | "开始雕刻" | "开始刻" | "开刻" | "可以开始了"
                ))
    };
    if action(user) {
        return true;
    }
    if user.strip_prefix("请").is_some_and(action) {
        return true;
    }
    particles.iter().chain(explicit.iter()).any(|prefix| {
        user.strip_prefix(prefix).is_some_and(|rest| {
            action(rest)
                || explicit.contains(&rest)
                || rest.strip_prefix("确认").is_some_and(action)
        })
    })
}

/// 剥离成对引号中的复述文字（如 `“吃了吗？”`），避免刻字内容里的问号或选择词被误判为另一道提问。
/// 未闭合的引号不剥离，防止吞掉后续真正的问句。
fn strip_paired_quotes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let Some((pos, open, close)) = [('“', '”'), ('「', '」'), ('《', '》'), ('"', '"')]
            .into_iter()
            .filter_map(|(o, c)| rest.find(o).map(|p| (p, o, c)))
            .min_by_key(|(p, _, _)| *p)
        else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..pos]);
        let after_open = &rest[pos + open.len_utf8()..];
        if let Some(end) = after_open.find(close) {
            out.push(open);
            out.push(close);
            rest = &after_open[end + close.len_utf8()..];
        } else {
            out.push(open);
            rest = after_open;
        }
    }
    out
}

fn is_unquoted_engraving_echo(clause: &str) -> bool {
    let tail = clause.rsplit(['，', ',']).next().unwrap_or(clause).trim();
    if tail.contains(['“', '”', '「', '」', '《', '》', '"']) {
        return false;
    }
    let Some(body) = [
        "刻字内容是",
        "刻的内容是",
        "刻字内容为",
        "刻的内容为",
        "刻字内容：",
        "刻字内容:",
        "刻字是",
        "文字是",
    ]
    .iter()
    .find_map(|lead| tail.strip_prefix(lead)) else {
        return false;
    };
    if body.ends_with(['吗', '呢', '么'])
        && [
            "要",
            "改",
            "换",
            "是不是",
            "对不对",
            "可不可以",
            "能不能",
            "行不行",
            "好不好",
            "需要",
            "确认",
        ]
        .iter()
        .any(|word| body.contains(word))
    {
        return false;
    }
    true
}

fn asked(label: &str, spoken: &str) -> bool {
    let text = spoken.trim().trim_end_matches(['？', '?', '。', '！', '!']);
    let (prefix, question) = text
        .rsplit_once(['。', '？', '?', '！', '!', '，', ',', '；', '：', '\n'])
        .map_or(("", text), |(_, right)| {
            (&text[..text.len() - right.len()], right.trim())
        });
    // 只允许刻字复述中的问号。其他问题（尤其确认、二选一）会令一句“好”指向不明。
    let cleaned_prefix = strip_paired_quotes(prefix);
    for part in cleaned_prefix.split_inclusive(['？', '?', '。', '！', '!', '；', '\n']) {
        let part = part.trim();
        let clause = part.trim_end_matches(['？', '?', '，', ',', '。', '！', '!', '；']);
        let unquoted_echo = part.ends_with(['？', '?']) && is_unquoted_engraving_echo(clause);
        if [
            "还是",
            "是否",
            "要不要",
            "好不好",
            "行不行",
            "或者",
            "选哪个",
            "选哪种",
        ]
        .iter()
        .any(|word| clause.contains(word))
            || (!unquoted_echo
                && clause
                    .split(['，', ','])
                    .any(|piece| piece.ends_with(['吗', '呢', '么'])))
            || (clause.contains("确认") && clause.ends_with('吗'))
        {
            return false;
        }
        if part.ends_with(['？', '?']) && !unquoted_echo {
            return false;
        }
    }
    let question = question.strip_prefix("没问题的话").unwrap_or(question);
    let question = question.strip_prefix("现在").unwrap_or(question);
    question == format!("确认{label}吗")
        || (label == "开始"
            && matches!(
                question,
                "确认开始加工吗" | "确认开始雕刻吗" | "确认要开始吗"
            ))
}

impl Request {
    pub(super) fn asked(&self, spoken: &str) -> bool {
        self.label().is_some_and(|label| asked(&label, spoken))
    }
    pub(super) fn agrees(&self, user: &str, require_explicit: bool) -> bool {
        self.label()
            .is_some_and(|label| agrees(&label, user, require_explicit))
    }
    pub(super) fn direct(&self, raw_user: &str) -> Option<(bool, String)> {
        if self.name != "laser_safe_action_tool" {
            return None;
        }
        let (speed, n) = match self.action() {
            "feed_plus_1" | "feed_override_plus_1" | "feed_+1%" => (true, "1"),
            "feed_plus_10" | "feed_override_plus_10" | "feed_+10%" => (true, "10"),
            "power_plus_1" | "spindle_override_plus_1" | "power_override_plus_1" | "power_+1%" => {
                (false, "1")
            }
            "power_plus_10"
            | "spindle_override_plus_10"
            | "power_override_plus_10"
            | "power_+10%" => (false, "10"),
            _ => return None,
        };
        let subjects = if speed {
            ["速度", "雕刻速度", "进给速度"]
        } else {
            ["功率", "激光功率", "雕刻功率"]
        };
        let amount = if n == "1" { "一" } else { "十" };
        let norm = normalize(raw_user);
        let user = norm.as_str();
        let user = user.strip_prefix("小智").unwrap_or(user);
        let user = user.strip_suffix('吧').unwrap_or(user);
        let user = user.strip_prefix("把").unwrap_or(user);
        let verbs = [
            "加",
            "调高",
            "提高",
            "增加",
            "加大",
            if speed { "调快" } else { "调大" },
        ];
        let ok = subjects.iter().any(|s| {
            user == format!("{s}+{n}%")
                || [
                    format!("{n}%"),
                    format!("百分之{amount}"),
                    format!("百分之{n}"),
                ]
                .iter()
                .any(|by| {
                    verbs
                        .iter()
                        .any(|v| user == format!("{s}{v}{by}") || user == format!("{v}{s}{by}"))
                })
        });
        Some((ok, format!("把{}提高百分之{amount}", subjects[0])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn whole_utterance_only() {
        for s in [
            "行",
            "对",
            "是的",
            "没问题",
            "嗯",
            "开始",
            "开始吧",
            "开始加工",
            "开始雕刻",
            "开始刻",
            "开刻",
            "可以开始了",
            "好，开始",
            "好的，开始雕刻",
            "好的，可以开始了",
            "嗯，开始吧",
            "行，开始加工",
            "对，开始刻",
            "是的，开刻",
            "可以，开始",
            "没问题，开始",
            "没问题，可以开始了",
            "小智，开始吧",
            "小智，好的，开始刻",
            "小智，好",
            "请开始",
            "好吧",
            "行吧",
            "确认开始加工",
        ] {
            assert!(agrees("开始", s, false), "{s}");
        }
        for s in [
            "不行",
            "不对",
            "对了改成三毫米",
            "行不行",
            "好像不对",
            "等一下再开始",
            "先别",
            "可以吗",
            "先别开始",
            "等会儿再开始",
            "不确认",
            "确认什么",
            "确认？",
            "确认？开始",
            "对吧",
            "小智，对吧",
            "没问题吧",
            "可以吧",
            "确定吧",
            "嗯，确定吧",
            "小智，没问题吧",
            "开始了",
            "确认开始了",
            "嗯，开始了",
            "对，开始了",
            "开始了吧",
            "可以开始了吧",
            "请确认",
            "请确定",
            "请同意",
            "小智好",
            "开始吗",
            "没问题吗",
            "好，改一下",
            "不是的",
            "嗯，别动",
            "等一下",
            "小智先别开始",
            "确认，先别开始",
            "开始还是取消",
            "解锁",
            "走边框",
            "继续走边框",
            "确认走边框",
        ] {
            assert!(!agrees("开始", s, false), "{s}");
        }
        // 须明确同意置位后：弱附和全部拒绝，明确点名同意仍通过
        for weak in [
            "嗯",
            "好",
            "好的",
            "行",
            "对",
            "是的",
            "可以",
            "没问题",
            "好吧",
            "行吧",
            "小智，好",
        ] {
            assert!(!agrees("开始", weak, true), "explicit should reject {weak}");
        }
        for explicit in [
            "确认",
            "确定",
            "同意",
            "确认开始",
            "开始",
            "开始吧",
            "好的，开始加工",
            "可以开始了",
            "请开始",
            "小智，开始吧",
        ] {
            assert!(
                agrees("开始", explicit, true),
                "explicit should allow {explicit}"
            );
        }
    }
    #[test]
    fn only_one_final_question() {
        for s in [
            "确认开始吗",
            "确认开始加工吗",
            "确认开始雕刻吗",
            "确认要开始吗",
        ] {
            for prefix in [
                "",
                "现在",
                "没问题的话",
                "没问题的话，现在",
                "刻字内容是“吃了吗？”，现在",
                "刻字内容是“你好，吃了吗？”，没问题的话",
                "刻字内容是吃了吗？",
            ] {
                let line = format!("{prefix}{s}？");
                assert!(asked("开始", &line), "{line}");
            }
        }
        for s in [
            "确认回零吗？",
            "确认走边框吗？确认开始吗？",
            "确认开始吗？还是取消？",
            "确认开始吗？确认开始吗？",
            "要红色还是黑色？确认开始吗？",
            "要开始吗？",
            "确认要开始走边框吗？",
            "确认开始吗？再等等",
            "不确认开始吗",
            "确认解锁吗？",
            "确认设原点吗？",
            "确认开始标定吗？",
            "确认续雕吗？",
            "确认继续走边框吗？",
            "确认开刻吗？",
            "确认开始吗，还是再看看",
            "你准备好了吗？确认开始吗？",
            "可以改成三毫米吗？确认开始吗？",
            "要不要刻？确认开始吗？",
            "刻哪个？确认开始吗？",
            "刻 A 还是 B？确认开始吗？",
            "是否开刻？确认开始吗？",
            "确认回零吗，确认开始吗？",
            "选文字还是图形，确认开始吗？",
            "可以吗，确认开始吗？",
            "要修改文字吗？确认开始吗？",
            "这个内容对吗？确认开始吗？",
            "文字是要改成竖排吗？确认开始吗？",
            "刻字内容是对不对呢？确认开始吗？",
            "刻字是可不可以换一下吗？确认开始吗？",
            "刻字内容是“吃了吗？”要改成别的吗？确认开始吗？",
        ] {
            assert!(!asked("开始", s), "{s}");
        }
    }
}
