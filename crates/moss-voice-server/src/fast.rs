//! NV8a：整句固定意图，任何模糊或带额外内容的话都留给正常对话。
use serde_json::Value;

pub fn normalized(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// 只收会被理解为“立即停止”的说法；“暂停”的本意是可恢复的暂停，不能映射为不可恢复的急停（0x18 复位），
/// 交给正常对话处理。
pub fn is_stop(text: &str) -> bool {
    let text = normalized(text);
    if text.is_empty() {
        return false;
    }
    let words = [
        "停",
        "停止",
        "停下",
        "停机",
        "急停",
        "快停",
        "别打了",
        "关掉激光",
    ];
    let matches_word = |candidate: &str| {
        words.iter().any(|word| {
            candidate.strip_prefix(word).is_some_and(|rest| {
                rest.is_empty() || rest == *word || rest.strip_prefix(word) == Some(*word)
            })
        })
    };
    matches_word(&text)
        || ["吧", "啊", "了", "一下", "快"]
            .iter()
            .any(|end| text.strip_suffix(end).is_some_and(matches_word))
}

/// “没听清，再说一遍”快速重说整句判定（n172）：
/// 复用 [`normalized`] 去掉标点与空白、剥离纯句首/句尾语气词后，必须整句完全等于指定说法之一，不做“包含”匹配。
pub fn is_repeat(text: &str) -> bool {
    const REPEAT_PHRASES: &[&str] = &[
        "再说一遍",
        "再说一次",
        "重复一遍",
        "你刚刚说啥",
        "你刚才说什么",
        "刚才说啥",
        "你说什么",
        "没听清",
        "没听清楚",
        "没听见",
    ];
    const LEADING_PARTICLES: &[&str] = &["啊", "呀", "哎", "诶", "呃", "额"];
    const TRAILING_PARTICLES: &[&str] =
        &["啊", "呀", "吧", "呢", "啦", "哦", "呗", "咯", "嘛", "呐"];

    let clean = normalized(text);
    if clean.is_empty() {
        return false;
    }
    let mut s = clean.as_str();
    if REPEAT_PHRASES.contains(&s) {
        return true;
    }
    if let Some(rest) = LEADING_PARTICLES.iter().find_map(|p| s.strip_prefix(p))
        && !rest.is_empty()
    {
        s = rest;
        if REPEAT_PHRASES.contains(&s) {
            return true;
        }
    }
    for _ in 0..2 {
        if let Some(rest) = TRAILING_PARTICLES.iter().find_map(|p| s.strip_suffix(p))
            && !rest.is_empty()
        {
            s = rest;
            if REPEAT_PHRASES.contains(&s) {
                return true;
            }
        } else {
            break;
        }
    }
    false
}

/// 纯思考气音或无语义口头碎片（0ms 本地静默跳过，不打扰用户继续组织语言）。
/// 注意：绝不拦截“嗯/好/好的/对/确认/开始/停”等可能承担确认、回答或控制语义的短词。
pub fn is_noise_filler(text: &str) -> bool {
    matches!(
        normalized(text).as_str(),
        "呃" | "呃呃" | "额" | "额额" | "唔" | "唔唔"
    )
}

fn is_valid_asr_control_tag_inner(inner: &str) -> bool {
    !inner.is_empty()
        && inner.len() <= 64
        && inner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/' | b':' | b'.'))
}

fn strip_asr_control_tags_inner(text: &str) -> (String, bool) {
    if !text.contains("<|") {
        return (text.to_owned(), false);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut stripped_any = false;
    while let Some(start) = rest.find("<|") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 2..];
        if let Some(end) = after_open.find("|>")
            && is_valid_asr_control_tag_inner(&after_open[..end])
        {
            stripped_any = true;
            rest = &after_open[end + 2..];
            continue;
        }
        out.push_str("<|");
        rest = after_open;
    }
    out.push_str(rest);
    (out.trim().to_owned(), stripped_any)
}

/// 剥离自回归 ASR（如 Qwen3-ASR）偶尔漏出的 `<|...|>` 特殊控制标签（如 `<|im_start|>`、`<|asr_text|>`）。
/// 严格校验标签内部仅含 ASCII 标识字符且长度 ≤ 64 字节，避免未闭合 `<|` 跨正文吞掉停止词或正常文本。
pub fn strip_asr_control_tags(text: &str) -> String {
    strip_asr_control_tags_inner(text).0
}

/// 识别结果是否为自回归 ASR（如 Qwen3-ASR）静音/弱杂音时吐出的孤立对话模板幻觉词（如单独的 `system` / `user` / `assistant` 或纯 `<|...|>` 控制标签）。
/// 正常句子中夹杂英文词（如“查一下 system 状态”）返回 `false`，绝不误伤。
pub fn is_asr_template_artifact(text: &str) -> bool {
    let (stripped, stripped_any) = strip_asr_control_tags_inner(text);
    let tokens: Vec<String> = stripped
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|part| !part.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    if tokens.is_empty() {
        return stripped_any;
    }
    tokens.iter().all(|token| {
        matches!(
            token.as_str(),
            "system" | "user" | "assistant" | "endoftext" | "im_start" | "im_end" | "asr_text"
        )
    })
}

/// 句中是否明显在呼叫小智/MOSS 或明确发出激光/设备/提醒指令：
/// 极低电平远场防误触发门限对命中项一律豁免，避免远处呼唤或下指令被误吞。
pub fn is_explicitly_addressed_or_command(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    const KEYWORDS: &[&str] = &[
        "小智",
        "moss",
        "莫斯",
        "莫丝",
        "激光",
        "雕刻",
        "切割",
        "急停",
        "停止",
        "停下",
        "停机",
        "快停",
        "别刻",
        "别打",
        "关光",
        "出光",
        "暂停",
        "恢复",
        "回零",
        "原点",
        "走边框",
        "功率",
        "速度",
        "椴木",
        "亚克力",
        "牛皮纸",
        "音量",
        "亮度",
        "闹钟",
        "定时",
        "提醒",
        "计时",
    ];
    KEYWORDS.iter().any(|word| lower.contains(word))
}

/// 催促语最多这么多字（去标点）。
const URGING_MAX_CHARS: usize = 14;

/// 用户是否正在催促助手开口回答、追问为何不回应，或指代刚刚没被回应的上一句话：
/// 命中时本轮禁止调用 `stay_silent`，且若上一轮刚被判为旁人静默，自动附带上一句原文供大模型补答。
/// 只认短句（去标点后不超过 [`URGING_MAX_CHARS`] 字）：“帮我回答一下 3mm 椴木用多少功率”这类带实质问题的长句不算催促。
pub fn is_urging_or_meta_followup(text: &str) -> bool {
    if normalized(text).chars().count() > URGING_MAX_CHARS {
        return false;
    }
    const PATTERNS: &[&str] = &[
        "回答",
        "回话",
        "不回",
        "说话",
        "吭声",
        "出声",
        "理我",
        "不理",
        "听见",
        "听到",
        "人呢",
        "在不在",
        "还在吗",
        "哑巴",
        "装死",
        "刚才那句",
        "上一句",
        "问你呢",
        "问你话",
        "跟你说话",
        "叫你呢",
    ];
    PATTERNS.iter().any(|pat| text.contains(pat))
}

/// 附和（backchannel）：对方说话时随口应的一声，不是要抢话。只收不承担确认 / 控制语义的说法——
/// “确认”“开始”“停”“好的开始”之类一律不算，必须照常处理。
pub fn is_backchannel(text: &str) -> bool {
    matches!(
        normalized(text).as_str(),
        "嗯" | "嗯嗯"
            | "嗯嗯嗯"
            | "哦"
            | "哦哦"
            | "噢"
            | "啊"
            | "哎"
            | "呃"
            | "额"
            | "对"
            | "对对"
            | "对对对"
            | "对的"
            | "是"
            | "是的"
            | "是啊"
            | "好"
            | "好的"
            | "好好"
            | "行"
            | "嗯好"
            | "嗯对"
            | "没错"
            | "明白"
            | "明白了"
            | "知道了"
            | "这样啊"
            | "原来如此"
            | "哈哈"
            | "哈哈哈"
            | "呵呵"
    )
}

/// 这句话听起来说完了没有（决定判停后还要等多久才开口，见 [`endpoint_wait_ms`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completeness {
    /// 明显说完了：停止 / 退出类整句、疑问句、以句末语气词收尾
    Complete,
    /// 看不出来
    Unknown,
    /// 明显没说完：停在连词、介词、“把”“调到”这类后面必须接内容的词上
    Unfinished,
}

/// 按识别出的文字判断一句话是否说完。只看结尾的词，不做语义理解；拿不准一律 `Unknown`。
/// 识别结果自带的句号不可靠（整段识别会给半句话也加句号），所以先去掉标点再看结尾。
pub fn completeness(text: &str) -> Completeness {
    // 后面必须接内容的结尾（长的在前）
    const OPEN_ENDS: &[&str] = &[
        "也就是说",
        "换句话说",
        "因为",
        "所以",
        "但是",
        "可是",
        "不过",
        "然后",
        "接着",
        "现在是",
        "目前是",
        "当前是",
        "到底是",
        "究竟是",
        "主要是",
        "特别是",
        "尤其是",
        "就是",
        "比如",
        "例如",
        "如果",
        "要是",
        "假如",
        "虽然",
        "而且",
        "并且",
        "以及",
        "还有",
        "或者",
        "还是",
        "那个",
        "帮我把",
        "调到",
        "调成",
        "设为",
        "设成",
        "改成",
        "换成",
        "变成",
        "等于",
        "大概",
        "大约",
        "差不多",
        // 单字只收思考气音：“和 / 在 / 给 / 比 / 向 / 额”等单字结尾分不清是介词还是词的一部分
        //（“暖和”“我在”“交给你”“对比”“方向”“余额”），按没说完处理会让完整的话多等约 0.9 秒
        "嗯",
        "呃",
    ];
    // 以“的”收尾的应答（不是“红色的……”那种没说完的定语）
    const CLOSED_DE: &[&str] = &[
        "是的",
        "好的",
        "对的",
        "行的",
        "可以的",
        "真的",
        "别的",
        "一样的",
    ];
    const CLOSED_ENDS: &[&str] = &[
        "吗",
        "呢",
        "吧",
        "了",
        "啊",
        "呀",
        "嘛",
        "啦",
        "哦",
        "呗",
        "么",
        "什么意思",
        "啥意思",
        "怎么办",
        "怎么弄",
        "多少钱",
        "在哪里",
        "在哪儿",
    ];
    // 无问号识别下，“（是）……的”特指/正反疑问句（如“你底层是怎么做的。”“这块是不是三毫米的”）不是没说完的定语
    const QUESTION_WORDS_IN_DE: &[&str] = &[
        "是不是",
        "为什么",
        "为啥",
        "怎么",
        "咋",
        "什么",
        "啥",
        "谁",
        "多少",
        "哪里",
        "哪儿",
    ];
    let core = normalized(text);
    if core.is_empty() {
        return Completeness::Unknown;
    }
    if is_stop(text) {
        return Completeness::Complete;
    }
    let chars = core.chars().count();
    let question = text.trim_end().ends_with(['？', '?']);
    let last_clause = || {
        text.rsplit(['，', ',', '；', ';', '。', '？', '?', '！', '!', '\n', '\r'])
            .map(normalized)
            .find(|clause| !clause.is_empty())
            .unwrap_or_default()
    };
    if let Some(open) = OPEN_ENDS.iter().find(|end| core.ends_with(**end)) {
        // “还有”既可作未说完连词（“我要刻圆，还有…”“你要刻哪个字，还有？”），也可作完整动宾/存在谓语
        //（“那为什么你还能说还有？”“怎么还有。”）：仅在末尾子句内判定，防止前半句疑问词跨子句污染。
        let complete_haiyou = if *open == "还有" {
            let tail = last_clause();
            tail != "还有"
                && ([
                    "说还有",
                    "讲还有",
                    "报还有",
                    "显示还有",
                    "提示还有",
                    "以为还有",
                    "觉得还有",
                    "怎么还有",
                    "为什么还有",
                    "为啥还有",
                    "难道还有",
                    "是不是还有",
                    "哪还有",
                    "哪里还有",
                    "哪儿还有",
                    "谁还有",
                ]
                .iter()
                .any(|pat| tail.ends_with(pat))
                    || (question
                        && ["为什么", "为啥", "怎么", "难道", "是不是", "哪里", "哪儿"]
                            .iter()
                            .any(|q| tail.contains(q))))
        } else {
            false
        };
        // 整句只有一个单字时多半是在回答（“给”“在”），不算没说完；思考气音除外
        let open_chars = open.chars().count();
        if !complete_haiyou
            && (chars > open_chars || open_chars >= 2 || matches!(*open, "嗯" | "呃"))
        {
            return Completeness::Unfinished;
        }
    }
    if question || CLOSED_ENDS.iter().any(|end| core.ends_with(end)) {
        return Completeness::Complete;
    }
    if core.ends_with('的') && chars >= 5 && !CLOSED_DE.iter().any(|end| core.ends_with(end)) {
        // 只在末尾子句内判疑问词，避免前半句疑问词污染后半句半截定语（如“刚才谁动过机器，把那个红色的。”）
        let tail_clause = last_clause();
        let unconditional = ["不管", "无论", "不论"]
            .iter()
            .any(|word| tail_clause.contains(word));
        let is_de_question = !unconditional
            && QUESTION_WORDS_IN_DE.iter().any(|word| {
                tail_clause
                    .find(word)
                    .is_some_and(|pos| !tail_clause[..pos].contains(['把', '将']))
            });
        if is_de_question {
            return Completeness::Complete;
        }
        return Completeness::Unfinished;
    }
    Completeness::Unknown
}

/// 从用户停止出声算起，等多久才认定这句话说完（毫秒）。
/// 说完了就马上回应；拿不准按原先的 400 ms；明显没说完多等一会儿，不抢话。
pub fn endpoint_wait_ms(text: &str) -> u64 {
    match completeness(text) {
        Completeness::Complete => 250,
        Completeness::Unknown => 400,
        Completeness::Unfinished => 1300,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadIntent {
    Status,
    Connection,
    Progress,
    Remaining,
    Material,
}

fn strip_polite_wrappers(mut s: &str) -> &str {
    const PREFIXES: &[&str] = &[
        "请问一下",
        "请问",
        "麻烦帮我",
        "麻烦",
        "你帮我",
        "帮我",
        "给我",
        "我想知道",
        "我想看下",
        "我想看一下",
        "看一下",
        "看下",
        "看看",
        "查一下",
        "查下",
        "查查",
        "问一下",
        "问下",
        "播报一下",
        "说一下",
    ];
    const SUFFIXES: &[&str] = &["一下", "呀", "啊", "吧", "呢", "啦", "哦", "呗"];
    for _ in 0..2 {
        for prefix in PREFIXES {
            if let Some(rest) = s.strip_prefix(prefix)
                && !rest.is_empty()
            {
                s = rest;
                break;
            }
        }
    }
    for _ in 0..2 {
        for suffix in SUFFIXES {
            if let Some(rest) = s.strip_suffix(suffix)
                && !rest.is_empty()
            {
                s = rest;
                break;
            }
        }
    }
    s
}

fn match_core_read(core: &str) -> Option<ReadIntent> {
    Some(match core {
        "查询状态"
        | "设备状态"
        | "现在什么状态"
        | "什么状态"
        | "机器状态"
        | "当前状态"
        | "机器现在什么状态"
        | "设备现在什么状态"
        | "激光机现在什么状态"
        | "雕刻机现在什么状态"
        | "激光机当前状态"
        | "雕刻机当前状态"
        | "雕刻机状态"
        | "激光机状态" => ReadIntent::Status,
        "连接状态"
        | "设备连接了吗"
        | "连接了吗"
        | "机器连上了吗"
        | "设备连上了吗"
        | "激光机连上了吗"
        | "雕刻机连上了吗"
        | "连上了吗"
        | "连上设备了吗"
        | "连上机器了吗"
        | "机器在线吗"
        | "设备在线吗"
        | "激光机在线吗"
        | "雕刻机在线吗" => ReadIntent::Connection,
        "加工进度"
        | "当前进度"
        | "进度怎么样"
        | "进度如何"
        | "进度多少"
        | "当前加工进度"
        | "加工到哪了"
        | "雕到哪了"
        | "打到哪了"
        | "刻到哪了"
        | "雕到百分之几了"
        | "打到百分之几了"
        | "现在进度怎么样" => ReadIntent::Progress,
        "还要多久" | "剩余时间" | "还剩多久" | "现在还要多久" | "大概还要多久" | "还要雕多久"
        | "还要打多久" | "还要刻多久" | "还有多久雕完" | "还有多久打完" => {
            ReadIntent::Remaining
        }
        "当前材料"
        | "现在用什么材料"
        | "用什么材料"
        | "用的什么材料"
        | "材料参数"
        | "当前材料参数"
        | "现在是什么材料" => ReadIntent::Material,
        _ => return None,
    })
}

/// 判断文本在剥离句末结束标点后是否仍为单句（不含逗号、分号、句中问号/感叹号或换行等复合分句符）。
pub fn is_single_clause(text: &str) -> bool {
    let trimmed = text
        .trim()
        .trim_end_matches(['。', '？', '?', '！', '!', ' ', '\t']);
    !trimmed.chars().any(|c| {
        matches!(
            c,
            '，' | ',' | '；' | ';' | '。' | '？' | '?' | '！' | '!' | '\n' | '\r'
        )
    })
}

pub fn read_intent(text: &str) -> Option<ReadIntent> {
    // 含分句标点说明可能携带复合意图（如“当前进度怎么样，顺便开始加工”或“当前进度？顺便开灯”），留给完整对话路径
    if !is_single_clause(text) {
        return None;
    }
    let clean = normalized(text);
    match_core_read(&clean).or_else(|| match_core_read(strip_polite_wrappers(&clean)))
}

pub fn body(result: &crate::tools::ToolHostResult) -> Value {
    result
        .detail
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .and_then(|v| v.get("result").cloned())
        .unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    #[test]
    fn urging_only_matches_short_prompts_not_real_questions() {
        for text in [
            "为啥不回答呀？",
            "你怎么不说话",
            "不是你，到时候回答呀，哥们儿。",
            "你听到我说话了吗",
        ] {
            assert!(super::is_urging_or_meta_followup(text), "{text}");
        }
        for text in [
            "帮我回答一下 3mm 椴木用多少功率",
            "你能听到外面风扇的声音大概多少分贝吗",
        ] {
            assert!(!super::is_urging_or_meta_followup(text), "{text}");
        }
    }

    use super::*;
    #[test]
    fn backchannels_never_include_confirm_or_control_words() {
        for text in ["嗯。", "对对对", "好的", "哈哈哈", "知道了"] {
            assert!(is_backchannel(text), "{text}");
        }
        for text in [
            "确认",
            "开始",
            "停",
            "好的开始",
            "可以",
            "不对",
            "换一个",
            "等一下",
        ] {
            assert!(!is_backchannel(text), "{text}");
        }
    }

    #[test]
    fn completeness_only_trusts_clear_endings() {
        use Completeness::*;
        for (text, expected) in [
            ("停", Complete),
            ("现在几点了？", Complete),
            ("帮我看看机器连上了吗", Complete),
            ("好了", Complete),
            ("什么意思", Complete),
            ("这是什么意思", Complete),
            ("接下来怎么办", Complete),
            ("这个怎么弄", Complete),
            ("你底层是怎么做的？", Complete),
            ("你底层是怎么做的。", Complete),
            ("你底层是咋做的。", Complete),
            ("这块木板是不是三毫米的。", Complete),
            ("你是怎么把功率调高的", Complete),
            ("这块板子是什么材料的", Complete),
            ("刚才那个是谁调的", Complete),
            ("这块木板是三毫米的？", Complete),
            ("那为什么你还能说还有？", Complete),
            ("怎么还有？", Complete),
            ("那为什么你还能说还有。", Unknown),
            ("怎么还有。", Unknown),
            ("为什么还有", Unknown),
            ("开始", Unknown),
            ("确认", Unknown),
            ("是的", Unknown),
            ("好的。", Unknown),
            ("给", Unknown),
            ("椴木三毫米。", Unknown),
            ("帮我把功率调到", Unfinished),
            ("我想刻一个圆形然后", Unfinished),
            ("我要刻一个圆形还有", Unfinished),
            ("你要刻哪个字，还有？", Unfinished),
            ("刚才谁动过机器，还有？", Unfinished),
            ("你要刻哪几个还有？", Unfinished),
            ("激光机现在是。", Unfinished),
            ("雕刻机目前是", Unfinished),
            ("这台机器到底是。", Unfinished),
            ("这台机器到底是？", Unfinished),
            ("把那个红色的。", Unfinished),
            ("把那几个红色的", Unfinished),
            ("把什么红色的", Unfinished),
            ("你把什么红色的", Unfinished),
            ("先把那个什么材料的", Unfinished),
            ("刚才谁动过机器，把那个红色的。", Unfinished),
            ("这是什么情况，那个红色的。", Unfinished),
            ("不管什么材料的。", Unfinished),
            ("功率八十，速度大概", Unfinished),
            ("嗯", Unfinished),
            // 以“在 / 和 / 额 / 比 / 向 / 给”结尾的完整说法不能被当成没说完
            ("我在", Unknown),
            ("今天挺暖和", Unknown),
            ("查一下余额", Unknown),
            ("帮我对比", Unknown),
            ("调一下方向", Unknown),
            ("交给你", Unknown),
            ("", Unknown),
        ] {
            assert_eq!(completeness(text), expected, "{text}");
        }
        assert!(endpoint_wait_ms("好了") < endpoint_wait_ms("开始"));
        assert!(endpoint_wait_ms("开始") < endpoint_wait_ms("帮我把"));
    }
    #[test]
    fn stops_are_whole_phrases_and_negations_are_not_stops() {
        for text in [
            "停！",
            "停停",
            "停停停",
            "停停吧",
            "停下停下",
            "急停",
            "急停急停",
            "快停快停",
            "停止吧",
            "停止停止",
            "关掉激光",
        ] {
            assert!(is_stop(text), "{text}");
        }
        for text in [
            "不要停止",
            "别停",
            "停止之后怎么办",
            "如何停止",
            "我想知道机器停止的原因",
            "",
            "停止机器",
            "暂停",
            "暂停一下",
        ] {
            assert!(!is_stop(text), "{text}");
        }
        assert_eq!(read_intent("当前进度？"), Some(ReadIntent::Progress));
        assert_eq!(read_intent("当前进度怎么样，顺便开始加工"), None);
    }

    #[test]
    fn polite_colloquial_queries_route_locally_while_confirmations_and_compounds_stay_safe() {
        assert_eq!(
            read_intent("帮我看一下当前进度呀？"),
            Some(ReadIntent::Progress)
        );
        assert_eq!(
            read_intent("请问机器连上了吗"),
            Some(ReadIntent::Connection)
        );
        assert_eq!(
            read_intent("麻烦查下还要雕多久吧"),
            Some(ReadIntent::Remaining)
        );
        assert_eq!(
            read_intent("看看机器现在什么状态"),
            Some(ReadIntent::Status)
        );
        assert_eq!(read_intent("激光机现在什么状态"), Some(ReadIntent::Status));
        assert_eq!(
            read_intent("雕刻机现在什么状态？"),
            Some(ReadIntent::Status)
        );
        assert_eq!(read_intent("激光机连上了吗"), Some(ReadIntent::Connection));
        assert_eq!(read_intent("雕刻机在线吗"), Some(ReadIntent::Connection));
        assert_eq!(
            read_intent("看下现在用什么材料呢"),
            Some(ReadIntent::Material)
        );
        assert_eq!(read_intent("当前进度怎么样，顺便开始加工"), None);
        assert_eq!(read_intent("现在进度怎么样？顺便把灯打开"), None);
        assert_eq!(read_intent("帮我把功率调到400"), None);
        assert!(is_noise_filler("呃…"));
        assert!(is_noise_filler("额额"));
        for word in [
            "嗯", "嗯哼", "好", "好的", "对", "确认", "开始", "停", "你好",
        ] {
            assert!(!is_noise_filler(word), "{word} must not be swallowed");
        }
    }

    #[test]
    fn n172_repeat_phrases_match_exact_whole_sentences_only() {
        for phrase in [
            "再说一遍",
            "再说一次",
            "重复一遍",
            "你刚刚说啥",
            "你刚才说什么",
            "刚才说啥",
            "你说什么",
            "没听清",
            "没听清楚",
            "没听见",
            "再说一遍吧！",
            "没听清啊？",
            "你刚才说什么呀？",
            "刚才说啥呢。",
            "啊？没听见！",
            "哎，没听清楚吧",
        ] {
            assert!(is_repeat(phrase), "应命中快速重说: {phrase}");
        }
        for non_match in [
            "",
            "啊啊",
            "你说什么颜色",
            "你说什么颜色呢",
            "你刚才说什么功率",
            "刚才说啥参数来着",
            "把功率再说一遍",
            "没听清你说的功率是多少",
            "重复一遍雕刻任务",
            "今天天气怎么样",
        ] {
            assert!(
                !is_repeat(non_match),
                "包含但不等于的说法不应命中: {non_match}"
            );
        }
    }

    #[test]
    fn asr_template_artifacts_and_control_tags_are_sanitized_without_harming_real_text() {
        assert_eq!(strip_asr_control_tags("<|asr_text|>你好"), "你好");
        assert_eq!(
            strip_asr_control_tags("<|im_start|>查一下 system 状态<|im_end|>"),
            "查一下 system 状态"
        );
        assert_eq!(
            strip_asr_control_tags("功率 < 50 且 > 10"),
            "功率 < 50 且 > 10"
        );
        // 审查回归：未闭合 `<|` 不得跨过正文吞掉后面的停止词或正常文本
        assert_eq!(
            strip_asr_control_tags("<|im_start 停<|im_end|>"),
            "<|im_start 停"
        );
        assert_eq!(
            strip_asr_control_tags("测试 <| 未闭合 <|asr_text|>你好"),
            "测试 <| 未闭合 你好"
        );
        assert!(!is_asr_template_artifact("<| 未闭合 |>"));

        for artifact in [
            "system",
            "System.",
            "USER",
            "assistant!",
            "system user",
            "<|im_start|>system<|im_end|>",
            "<|im_start|><|im_end|>",
            "<|endoftext|>",
        ] {
            assert!(
                is_asr_template_artifact(artifact),
                "应拦截模板幻觉词: {artifact}"
            );
        }
        for valid in [
            "",
            "你好",
            "停",
            "急停",
            "<|asr_text|>你好",
            "查一下 system 状态",
            "user guide",
            "assistant mode",
        ] {
            assert!(
                !is_asr_template_artifact(valid),
                "正常句子或纯空串不应被误判为模板幻觉: {valid}"
            );
        }
    }

    #[test]
    fn explicitly_addressed_or_command_exempts_commands_and_not_bystander_chatter() {
        for addressed in [
            "小智你好",
            "MOSS 帮我看一下",
            "把激光功率调到五十",
            "椴木切割参数",
            "把音量调大一点",
            "设一个五分钟提醒",
            "快停下来",
            "帮我停下",
            "立刻停机",
            "别刻了",
            "赶紧关光",
        ] {
            assert!(
                is_explicitly_addressed_or_command(addressed),
                "显式呼唤或指令应豁免: {addressed}"
            );
        }
        for chatter in [
            "说到底，就是想挣钱。",
            "没有B模型就扣零了吗？",
            "刚才那个快递放门口吧",
            "中午吃什么",
        ] {
            assert!(
                !is_explicitly_addressed_or_command(chatter),
                "旁人闲聊不应命中显式呼唤豁免: {chatter}"
            );
        }
    }
}
