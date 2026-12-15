//! 大模型输出 → 合成用的句子。
//!
//! 规则兼顾首响延迟、播放连续性与自然韵律（合并 xiaozhi-esp32-server `7a260ee` 与海门 `513d9e6` 并消除碎句断流，n180 起首段后改为按整句合成）：
//! - 首句在停顿标点（逗号、分号、冒号等）满 6 个可读字才切，避免“好的，”“收到，”等 2 字碎句播完即断流；句末标点满 2 字即切（流结束时任意长度兜底冲刷）；
//! - 首段送出后默认按整句在句末标点（`！？。` 及换行，满 2 字）切分，避免每段按句末降调带来的念稿顿挫感；仅当单句已满 40 个可读字（约 8 秒语音）遇到逗号/分号/冒号时才按气口切开，防止超长复合句拖太久（若逗号后 8 字内即见句号仍合并整句送出）；
//! - 英文句点只在后面跟空白时算句末（避免把 `3.5` 切开）；
//! - 累计超过 180 字，或从这一句第一个字算起超过 6 秒，在最后一个标点处（没有就整段）强制送出；
//! - 送出前清洗 Markdown 与表情，没有可读内容的片段丢弃。

use std::time::{Duration, Instant};

const MAX_CHARS: usize = 180;
const MAX_WAIT: Duration = Duration::from_secs(6);
/// 首句在逗号等非句末停顿处切分的默认最小可读字数（约 1.3~1.6 秒音频，足以掩盖下一句预取耗时）。
pub const DEFAULT_FIRST_PAUSE_MIN_CHARS: usize = 6;
/// 本地自回归流式合成（Qwen3-TTS `speech.cpp` / `audio.cpp`，首包仅约 30～80ms）的首句逗号切分最小可读字数：
/// 普通两半句短回答直接整句送合成，避免同一句话被劈成两段独立采样造成后半句音调突变。
pub const QWEN3_FIRST_PAUSE_MIN_CHARS: usize = 16;
/// 首句在句末标点（。！？）切分的默认最小可读字数。
const DEFAULT_FIRST_END_MIN_CHARS: usize = 2;
/// 后续句子在句末标点切分的默认最小可读字数（合并“嗯。”“对！”等单字感叹）。
pub const DEFAULT_NEXT_END_MIN_CHARS: usize = 2;
/// 后续超长复合句在逗号/分号/冒号处按气口切分的默认最小可读字数（n180：约 8 秒语音；常规回答按整句合成保证语调连贯，仅超长复合句切分防死等）。
pub const DEFAULT_CLAUSE_SPLIT_CHARS: usize = 40;

fn is_pause(c: char) -> bool {
    is_clause_pause(c) || c == '…' || is_end(c)
}

fn is_clause_pause(c: char) -> bool {
    matches!(c, '，' | ',' | '；' | ';' | '：' | ':')
}

fn is_cjk(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
}

/// 将 Markdown 行内链接 `[文字](url)` 还原为纯 `文字`。
fn strip_markdown_links(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find("](") {
            let label = &after_open[..close];
            let after_mid = &after_open[close + 2..];
            if let Some(end_paren) = after_mid.find(')') {
                out.push_str(label);
                rest = &after_mid[end_paren + 1..];
                continue;
            }
        }
        out.push('[');
        rest = after_open;
    }
    out.push_str(rest);
    out
}

/// 将中文语境下的加工参数符号（范围 `~`、乘号 `×`、速度/尺寸单位 `mm/min`、`mm/s`、`mm`、`cm`）转成顺畅口语。
fn normalize_spoken_terms(input: &str) -> String {
    if !input.chars().any(is_cjk) {
        return input.to_owned();
    }
    let chars: Vec<char> = speakable_numbers(&input.chars().collect::<Vec<_>>());
    let len = chars.len();
    let mut out = String::with_capacity(input.len() + 16);
    let mut i = 0;
    while i < len {
        let c = chars[i];
        // 百分号：80% / 40到60% -> 百分之80 / 百分之40到60（合成模型遇到 % 会按英文念或直接跳过）
        if matches!(c, '%' | '％') {
            let run: Vec<char> = out
                .chars()
                .rev()
                .take_while(|ch| ch.is_ascii_digit() || matches!(ch, '.' | '到'))
                .collect();
            // 这串“数字 / 小数点 / 到”必须以数字开头（“调到80%”里的“到”不属于它）
            let digits = run
                .iter()
                .rposition(char::is_ascii_digit)
                .map_or(0, |last| last + 1);
            if digits > 0 {
                let at = out
                    .char_indices()
                    .rev()
                    .nth(digits - 1)
                    .map_or(0, |(index, _)| index);
                out.insert_str(at, "百分之");
                i += 1;
                continue;
            }
        }
        // 数字范围：40~60% / 3～5 -> 40到60% / 3到5
        if matches!(c, '~' | '～') {
            let prev_ok = i > 0 && (chars[i - 1].is_ascii_digit() || chars[i - 1] == '%');
            let next_ok = i + 1 < len && chars[i + 1].is_ascii_digit();
            if prev_ok && next_ok {
                out.push('到');
                i += 1;
                continue;
            }
        }
        // 尺寸乘号：100×80 -> 100乘80
        if c == '×'
            && i > 0
            && i + 1 < len
            && chars[i - 1].is_ascii_digit()
            && chars[i + 1].is_ascii_digit()
        {
            out.push('乘');
            i += 1;
            continue;
        }
        // 紧跟在数字或空格后的单位：mm/min、mm/s、mm、cm
        let prev_is_num = i > 0
            && (chars[i - 1].is_ascii_digit()
                || (chars[i - 1] == ' ' && i >= 2 && chars[i - 2].is_ascii_digit()));
        if prev_is_num
            && (c == 'm' || c == 'M')
            && i + 1 < len
            && (chars[i + 1] == 'm' || chars[i + 1] == 'M')
        {
            let tail: String = chars[i + 2..].iter().take(5).collect();
            let tail_lower = tail.to_ascii_lowercase();
            if tail_lower.starts_with("/min")
                && chars.get(i + 6).is_none_or(|ch| !ch.is_ascii_alphabetic())
            {
                if out.ends_with(' ') {
                    out.pop();
                }
                out.push_str("毫米每分钟");
                i += 6;
                continue;
            }
            if tail_lower.starts_with("/s")
                && chars.get(i + 4).is_none_or(|ch| !ch.is_ascii_alphabetic())
            {
                if out.ends_with(' ') {
                    out.pop();
                }
                out.push_str("毫米每秒");
                i += 4;
                continue;
            }
            if chars
                .get(i + 2)
                .is_none_or(|ch| !ch.is_ascii_alphabetic() && *ch != '/')
            {
                if out.ends_with(' ') {
                    out.pop();
                }
                out.push_str("毫米");
                i += 2;
                continue;
            }
        }
        if prev_is_num
            && (c == 'c' || c == 'C')
            && i + 1 < len
            && (chars[i + 1] == 'm' || chars[i + 1] == 'M')
            && chars
                .get(i + 2)
                .is_none_or(|ch| !ch.is_ascii_alphabetic() && *ch != '/')
        {
            if out.ends_with(' ') {
                out.pop();
            }
            out.push_str("厘米");
            i += 2;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// 数字里只为了给人看的符号换成念得出来的写法：
/// - 千分位 `1,200` → `1200`（合成模型会把逗号当成停顿，念成“一，二百”）；
/// - 时间 `14:30` → `14点30`、`9:00` → `9点`（冒号同样会被当成停顿）。
///   只认“1–2 位数字 : 2 位数字”且是合法时刻的写法，`16:9`、`1:2` 这类比例不动。
fn speakable_numbers(chars: &[char]) -> Vec<char> {
    let digit = |index: usize| chars.get(index).is_some_and(char::is_ascii_digit);
    let mut out = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == ','
            && i > 0
            && digit(i - 1)
            && digit(i + 1)
            && digit(i + 2)
            && digit(i + 3)
            && !digit(i + 4)
        {
            i += 1;
            continue;
        }
        if matches!(c, ':' | '：')
            && i > 0
            && digit(i - 1)
            && digit(i + 1)
            && digit(i + 2)
            && !digit(i + 3)
        {
            let hour_start = if i >= 2 && digit(i - 2) { i - 2 } else { i - 1 };
            let standalone = hour_start == 0 || !digit(hour_start - 1);
            let hour: u32 = chars[hour_start..i]
                .iter()
                .collect::<String>()
                .parse()
                .unwrap_or(99);
            let minute: u32 = chars[i + 1..i + 3]
                .iter()
                .collect::<String>()
                .parse()
                .unwrap_or(99);
            if standalone && hour <= 24 && minute < 60 {
                out.push('点');
                if minute == 0 {
                    i += 3;
                } else {
                    i += 1;
                }
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

fn is_end(c: char) -> bool {
    matches!(c, '。' | '！' | '？' | '!' | '?' | '\n')
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClauseTailState {
    /// 后续尚未满 `max_speakable` 字且未见句末或新分句停顿：流式 SSE 还在吐字，可暂缓切分观察短尾
    Undecided,
    /// 在 `max_speakable` 字内已见句末标点：跳过当前逗号，留到该句末整句送出
    NearSentenceEnd,
    /// 后续超过 `max_speakable` 字或出现新分句停顿/换行：正常在当前逗号切开
    LongOrMultiClause,
}

/// 观察逗号后的缓冲区尾部状态，用于消除 4~8 字孤立句末短尾（兼容整块推入与逐字 SSE 流式推入）。
fn inspect_clause_tail(rest: &str, max_speakable: usize) -> ClauseTailState {
    let mut speakable_seen = 0usize;
    let mut chars = rest.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\n' || is_clause_pause(ch) {
            return ClauseTailState::LongOrMultiClause;
        }
        if matches!(ch, '。' | '！' | '？' | '!' | '?')
            || (ch == '.' && chars.peek().is_some_and(|next| next.is_whitespace()))
        {
            return if speakable_seen > 0 && speakable_seen <= max_speakable {
                ClauseTailState::NearSentenceEnd
            } else {
                ClauseTailState::LongOrMultiClause
            };
        }
        if ch.is_alphanumeric() {
            speakable_seen += 1;
            if speakable_seen > max_speakable {
                return ClauseTailState::LongOrMultiClause;
            }
        }
    }
    ClauseTailState::Undecided
}

fn is_emoji(c: char) -> bool {
    matches!(c as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0xFE0F | 0x200D | 0x2B50 | 0x2B55)
}

/// 推理模型把思考过程用 `<think>…</think>` 夹在正文里（经 Ollama 等 OpenAI 兼容服务、关不掉思考时常见）：
/// 流式去掉，不念出来、不进历史（n114）。标签可能被拆在两段流式文字里，结尾像半个标签的部分先留着。
#[derive(Debug, Default)]
pub struct ThinkFilter {
    inside: bool,
    pending: String,
}

/// 在 UTF-8 字符串中按 ASCII 大小写不敏感查找纯 ASCII 标签，返回字节偏移（必落在 UTF-8 字符边界）。
fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let n = needle.as_bytes();
    if n.is_empty() || haystack.len() < n.len() {
        return None;
    }
    haystack
        .as_bytes()
        .windows(n.len())
        .position(|w| w.eq_ignore_ascii_case(n))
}

fn ends_with_ascii_ci(haystack: &str, suffix: &str) -> bool {
    let h = haystack.as_bytes();
    let s = suffix.as_bytes();
    h.len() >= s.len() && h[h.len() - s.len()..].eq_ignore_ascii_case(s)
}

/// 文本是否含 `<think>` 起始标签（ASCII 大小写不敏感）。
pub fn contains_think_open(text: &str) -> bool {
    find_ascii_ci(text, ThinkFilter::OPEN).is_some()
}

impl ThinkFilter {
    const OPEN: &'static str = "<think>";
    const CLOSE: &'static str = "</think>";

    /// 送入一段流式文字，返回去掉思考内容后能放出去的部分（ASCII 大小写不敏感）。
    pub fn push(&mut self, delta: &str) -> String {
        self.pending.push_str(delta);
        let mut out = String::new();
        loop {
            let tag = if self.inside { Self::CLOSE } else { Self::OPEN };
            if let Some(at) = find_ascii_ci(&self.pending, tag) {
                if !self.inside {
                    out.push_str(&self.pending[..at]);
                }
                self.pending.drain(..at + tag.len());
                self.inside = !self.inside;
                continue;
            }
            // 结尾可能是半个标签（标签全是 ASCII，按字节切不会切坏汉字）
            let keep = (1..tag.len())
                .rev()
                .find(|&n| ends_with_ascii_ci(&self.pending, &tag[..n]))
                .unwrap_or(0);
            let split = self.pending.len() - keep;
            if !self.inside {
                out.push_str(&self.pending[..split]);
            }
            self.pending.drain(..split);
            return out;
        }
    }

    /// 流结束：留着的半个标签其实是正文就放出来；没闭合的思考内容丢掉。
    pub fn finish(&mut self) -> String {
        let rest = std::mem::take(&mut self.pending);
        if self.inside { String::new() } else { rest }
    }
}

/// 一次性去掉整段文字里的 `<think>…</think>`（ASCII 大小写不敏感，见 [`ThinkFilter`]）。
pub fn strip_think(text: &str) -> String {
    if !contains_think_open(text) {
        return text.to_owned();
    }
    let mut filter = ThinkFilter::default();
    let mut out = filter.push(text);
    out.push_str(&filter.finish());
    out.trim_start().to_owned()
}

/// 首个表情对应的设备表情名（固件支持的名称）。
pub fn emotion_of(text: &str) -> Option<&'static str> {
    text.chars()
        .find(|c| is_emoji(*c) && *c != '\u{FE0F}' && *c != '\u{200D}')
        .map(|c| match c {
            '😂' | '🤣' | '😆' => "laughing",
            '😊' | '😄' | '😁' | '🙂' | '😀' | '😃' => "happy",
            '😢' | '😞' | '😔' | '☹' => "sad",
            '😭' => "crying",
            '😠' | '😡' => "angry",
            '😍' | '🥰' | '❤' | '💕' => "loving",
            '😳' | '😅' => "embarrassed",
            '😮' | '😯' => "surprised",
            '😱' => "shocked",
            '🤔' => "thinking",
            '😉' => "winking",
            '😎' => "cool",
            '😌' => "relaxed",
            '😋' => "delicious",
            '😘' => "kissy",
            '😏' => "confident",
            '😴' => "sleepy",
            '🤪' | '😜' => "silly",
            '😕' | '😵' => "confused",
            _ => "happy",
        })
}

/// 清洗为可朗读的文字：去掉 Markdown 标记（加粗、代码、标题、列表、引用、行内链接）与表情，并将中文加工参数符号转为口语表达。
pub fn clean_for_speech(text: &str) -> String {
    let mut lines = Vec::new();
    for line in text.lines() {
        let mut line = line.trim();
        line = line.trim_start_matches('#').trim_start();
        line = line.trim_start_matches('>').trim_start();
        for marker in ["- ", "* ", "+ "] {
            if let Some(rest) = line.strip_prefix(marker) {
                line = rest;
            }
        }
        let without_links = strip_markdown_links(line);
        let cleaned: String = without_links
            .replace("**", "")
            .replace("__", "")
            .chars()
            .filter(|c| *c != '`' && *c != '*' && !is_emoji(*c))
            .collect();
        let cleaned = normalize_spoken_terms(&cleaned);
        let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        if !cleaned.is_empty() {
            lines.push(cleaned);
        }
    }
    lines
        .join("，")
        .trim_start_matches(|c: char| {
            is_pause(c) || c == '、' || c.is_whitespace() || is_asymmetric_closing_quote(c)
        })
        .to_owned()
}

/// 是否有可读内容（字母、数字或汉字）。
pub fn speakable(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

/// 统计可读字符数（字母、数字或汉字，不含标点与空白），用于碎句防抖合并（TTS Coalesce）。
pub fn speakable_char_count(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphanumeric()).count()
}

/// 切句器送出的可朗读分句及其在原始输入流中的字节结束位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmittedClause {
    pub text: String,
    pub end_byte: usize,
}

/// 流式切句器（含极短碎句防抖合并与长复合句气口切分）。
pub struct Segmenter {
    buffer: String,
    drained_bytes: usize,
    sent_any: bool,
    since: Option<Instant>,
    min_first_chars: usize,
    min_first_end_chars: usize,
    min_next_chars: usize,
    clause_split_chars: usize,
}

impl Default for Segmenter {
    fn default() -> Self {
        Self {
            buffer: String::new(),
            drained_bytes: 0,
            sent_any: false,
            since: None,
            min_first_chars: DEFAULT_FIRST_PAUSE_MIN_CHARS,
            min_first_end_chars: DEFAULT_FIRST_END_MIN_CHARS,
            min_next_chars: DEFAULT_NEXT_END_MIN_CHARS,
            clause_split_chars: DEFAULT_CLAUSE_SPLIT_CHARS,
        }
    }
}

impl Segmenter {
    pub fn new() -> Self {
        Self::default()
    }

    /// 自定义首句与后续句子的最小可读字符合并阈值（不足阈值时暂存与后句合并，流结束 `finish` 时兜底冲刷）。
    pub fn with_min_chars(mut self, first_min: usize, next_min: usize) -> Self {
        let first = first_min.max(1);
        self.min_first_chars = first;
        self.min_first_end_chars = first.min(DEFAULT_FIRST_END_MIN_CHARS);
        self.min_next_chars = next_min.max(1);
        self
    }

    /// 自定义后续长复合句在逗号/分号/冒号处按气口切分的最小可读字符阈值。
    pub fn with_clause_chars(mut self, clause_min: usize) -> Self {
        self.clause_split_chars = clause_min.max(1);
        self
    }

    /// 送入一段增量，返回可以送合成的句子（已清洗）。
    pub fn push(&mut self, delta: &str, now: Instant) -> Vec<String> {
        self.push_clauses(delta, now)
            .into_iter()
            .map(|clause| clause.text)
            .collect()
    }

    /// 送入一段增量，返回可送合成的分句及各自在输入流中的字节结束位置。
    pub fn push_clauses(&mut self, delta: &str, now: Instant) -> Vec<EmittedClause> {
        if self.buffer.is_empty() && !delta.is_empty() {
            self.since = Some(now);
        }
        self.buffer.push_str(delta);
        let mut out = Vec::new();
        while let Some(cut) = self.find_cut() {
            self.emit(cut, now, &mut out);
        }
        let waited = self
            .since
            .map(|since| now.duration_since(since) >= MAX_WAIT)
            .unwrap_or(false);
        if !self.buffer.is_empty() && (self.buffer.chars().count() > MAX_CHARS || waited) {
            let cut = self.last_pause().unwrap_or(self.buffer.len());
            self.emit(cut, now, &mut out);
        }
        out
    }

    /// 上游结束：送出剩余内容。
    pub fn finish(&mut self) -> Option<String> {
        self.finish_clause().map(|clause| clause.text)
    }

    /// 上游结束：送出剩余分句及其在输入流中的字节结束位置。
    pub fn finish_clause(&mut self) -> Option<EmittedClause> {
        let rest = std::mem::take(&mut self.buffer);
        self.drained_bytes += rest.len();
        let end_byte = self.drained_bytes;
        self.since = None;
        let cleaned = clean_for_speech(&rest);
        speakable(&cleaned).then_some(EmittedClause {
            text: cleaned,
            end_byte,
        })
    }

    fn emit(&mut self, cut: usize, now: Instant, out: &mut Vec<EmittedClause>) {
        let piece: String = self.buffer.drain(..cut).collect();
        self.drained_bytes += cut;
        let end_byte = self.drained_bytes;
        self.since = if self.buffer.is_empty() {
            None
        } else {
            Some(now)
        };
        let cleaned = clean_for_speech(&piece);
        if speakable(&cleaned) {
            self.sent_any = true;
            out.push(EmittedClause {
                text: cleaned,
                end_byte,
            });
        }
    }

    /// 下一个切点（字节位置，含标点本身与缓冲区内已紧跟到达的闭合引号/括号）。
    fn find_cut(&self) -> Option<usize> {
        let mut chars = self.buffer.char_indices().peekable();
        let mut book_title = BookTitleGuard::default();
        while let Some((at, c)) = chars.next() {
            let in_protected_book_title = book_title.step(c);
            let end = at + c.len_utf8();
            let (boundary, min_chars) = if self.sent_any {
                if is_end(c) {
                    (true, self.min_next_chars)
                } else if is_clause_pause(c) {
                    (true, self.clause_split_chars.max(self.min_next_chars))
                } else {
                    (false, self.min_next_chars)
                }
            } else if is_end(c) {
                (true, self.min_first_end_chars)
            } else if is_pause(c) {
                let first_pause_min = if matches!(c, '：' | ':') {
                    self.min_first_chars.max(6)
                } else {
                    self.min_first_chars
                };
                (true, first_pause_min)
            } else {
                (false, self.min_first_chars)
            };
            if boundary {
                if in_protected_book_title && c != '\n' {
                    continue;
                }
                // 保护数字千分位（1,200）与时间（14:30）：紧跟在数字后的半角逗号/冒号若后续是数字或尚未收齐则不切
                if matches!(c, ',' | ':')
                    && self.buffer[..at].ends_with(|ch: char| ch.is_ascii_digit())
                    && chars.peek().is_none_or(|(_, next)| next.is_ascii_digit())
                {
                    continue;
                }
                let cut_end = if c == '\n' {
                    end
                } else {
                    absorb_closers(&self.buffer, end, is_end(c), !matches!(c, '：' | ':'))
                };
                // 有足够可读内容才切（避免开头的孤立标点或句首/句中 1~2 字碎句单独发起 TTS 导致播完断流；换行符保持分行）
                let count = speakable_char_count(&self.buffer[..cut_end]);
                if count >= min_chars
                    || (c == '\n' && count >= 1)
                    || (c == '\n' && !self.buffer[..at].trim().is_empty())
                {
                    // 首句已送出（喇叭正在播放）时，若逗号后还没流够 8 个字就暂缓切分观察；一旦 ≤8 字内即见句号便合并整句送出，
                    // 超过 8 字或遇到新逗号则立即在当前逗号切开。首句未送出时保持 6 字首逗快切，保证冷启动首声延迟最低。
                    if self.sent_any && is_clause_pause(c) {
                        match inspect_clause_tail(&self.buffer[cut_end..], 8) {
                            ClauseTailState::NearSentenceEnd => continue,
                            ClauseTailState::Undecided
                                if self.buffer.chars().count() <= MAX_CHARS =>
                            {
                                return None;
                            }
                            _ => {}
                        }
                    } else if !self.sent_any
                        && self.min_first_chars >= QWEN3_FIRST_PAUSE_MIN_CHARS
                        && is_clause_pause(c)
                        && inspect_clause_tail(&self.buffer[cut_end..], 8)
                            == ClauseTailState::NearSentenceEnd
                    {
                        continue;
                    }
                    return Some(cut_end);
                }
                if count == 0 && c == '\n' {
                    return Some(end);
                }
                continue;
            }
            if c == '.' && !in_protected_book_title {
                let period_min = if self.sent_any {
                    self.min_next_chars
                } else {
                    self.min_first_end_chars
                };
                let after_closers = absorb_closers(&self.buffer, end, false, true);
                if self.buffer[after_closers..]
                    .chars()
                    .next()
                    .is_some_and(char::is_whitespace)
                    && speakable_char_count(&self.buffer[..after_closers]) >= period_min
                {
                    return Some(after_closers);
                }
            }
        }
        None
    }

    fn last_pause(&self) -> Option<usize> {
        let mut book_title = BookTitleGuard::default();
        let mut chars = self.buffer.char_indices().peekable();
        let mut last = None;
        while let Some((at, c)) = chars.next() {
            let in_protected_book_title = book_title.step(c);
            if !is_pause(c) || in_protected_book_title {
                continue;
            }
            if matches!(c, ',' | ':')
                && self.buffer[..at].ends_with(|ch: char| ch.is_ascii_digit())
                && chars.peek().is_none_or(|(_, next)| next.is_ascii_digit())
            {
                continue;
            }
            let end = at + c.len_utf8();
            last = Some(if c == '\n' {
                end
            } else {
                absorb_closers(&self.buffer, end, is_end(c), !matches!(c, '：' | ':'))
            });
        }
        last
    }
}

/// 书名号 `《》` 内允许跳过内部标点切分的最大可读字符数；超过则兜底恢复正常切分，防未闭合书名号拖慢首句。
const BOOK_TITLE_MAX_PROTECT_CHARS: usize = 12;

/// 书名号 `《》` 保护状态机：`find_cut`、`last_pause` 与 `find_display_cut` 共用，
/// 支持嵌套并在超长或遇换行时归零，保证任意合法切点处 `depth == 0`，维持 `Segmenter cut <= DisplaySentenceTracker cut`。
#[derive(Default)]
struct BookTitleGuard {
    depth: usize,
    chars: usize,
}

impl BookTitleGuard {
    fn step(&mut self, c: char) -> bool {
        if c == '\n' {
            self.depth = 0;
            self.chars = 0;
            return false;
        }
        if c == '《' {
            if self.depth == 0 {
                self.chars = 0;
            }
            self.depth += 1;
        } else if c == '》' {
            self.depth = self.depth.saturating_sub(1);
            if self.depth == 0 {
                self.chars = 0;
            }
        } else if self.depth > 0 && c.is_alphanumeric() {
            self.chars += 1;
            if self.chars > BOOK_TITLE_MAX_PROTECT_CHARS {
                self.depth = 0;
                self.chars = 0;
            }
        }
        self.depth > 0
    }
}

/// 非对称右闭合符号：流式切分跨分块残留于下一句开头时可安全裁掉，不误伤英文对称开引号 `"` / `'`。
fn is_asymmetric_closing_quote(c: char) -> bool {
    matches!(c, '”' | '’' | '）' | ')' | '」' | '』' | '》')
}

fn is_closing_quote(c: char) -> bool {
    is_asymmetric_closing_quote(c) || matches!(c, '"' | '\'')
}

fn absorb_closers(
    buf: &str,
    mut end: usize,
    after_sentence_end: bool,
    allow_symmetric_quotes: bool,
) -> usize {
    for c in buf[end..].chars() {
        let is_closer = if allow_symmetric_quotes {
            is_closing_quote(c)
        } else {
            is_asymmetric_closing_quote(c)
        };
        if is_closer || (after_sentence_end && is_sentence_punct(c)) {
            end += c.len_utf8();
        } else {
            break;
        }
    }
    end
}

fn is_sentence_punct(c: char) -> bool {
    matches!(c, '。' | '！' | '？' | '!' | '?')
}

fn find_display_cut(raw: &str) -> Option<usize> {
    let mut book_title = BookTitleGuard::default();
    for (at, c) in raw.char_indices() {
        let in_protected_book_title = book_title.step(c);
        let end = at + c.len_utf8();
        if c == '\n' {
            return Some(end);
        }
        if is_sentence_punct(c) && !in_protected_book_title {
            let cut_end = absorb_closers(raw, end, true, true);
            if speakable_char_count(&raw[..cut_end]) >= DEFAULT_NEXT_END_MIN_CHARS {
                return Some(cut_end);
            }
            continue;
        }
        if c == '.' && !in_protected_book_title {
            let after_closers = absorb_closers(raw, end, false, true);
            if raw[after_closers..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace)
                && speakable_char_count(&raw[..after_closers]) >= DEFAULT_NEXT_END_MIN_CHARS
            {
                return Some(after_closers);
            }
        }
    }
    None
}

#[derive(Debug, Clone)]
struct DisplaySentenceEntry {
    start_byte: usize,
    end_byte: usize,
    text: String,
    complete: bool,
    emitted_count: u8,
    last_emitted: String,
}

/// 按“显示句”（到 `。！？`、英文句末 `. ` 或换行为止）跟踪屏幕字幕（n170）：
/// - 同一显示句的第一段合成分句开始播放时，下发当时已生成的整句文字；
/// - 若首段开播时显示句尚未生成完，允许在该句后续第一个分句开播时最多补发一次完整整句；
/// - 同一显示句的其余分句不再重发字幕，避免固件单行跑马灯中途重置。
#[derive(Debug, Default)]
pub struct DisplaySentenceTracker {
    raw_current: String,
    cursor: usize,
    sentences: Vec<DisplaySentenceEntry>,
}

impl DisplaySentenceTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// 推入一段已滤除 `<think>` 的流式文本。
    pub fn push(&mut self, delta: &str) {
        if delta.is_empty() {
            return;
        }
        self.raw_current.push_str(delta);
        while let Some(cut) = find_display_cut(&self.raw_current) {
            let piece: String = self.raw_current.drain(..cut).collect();
            let span_start = self.cursor;
            self.cursor += cut;
            let span_end = self.cursor;
            let cleaned = clean_for_speech(&piece);
            if speakable(&cleaned) {
                if let Some(last) = self.sentences.last_mut()
                    && !last.complete
                {
                    last.end_byte = span_end;
                    last.text = cleaned;
                    last.complete = true;
                } else {
                    self.sentences.push(DisplaySentenceEntry {
                        start_byte: span_start,
                        end_byte: span_end,
                        text: cleaned,
                        complete: true,
                        emitted_count: 0,
                        last_emitted: String::new(),
                    });
                }
            } else if self
                .sentences
                .last()
                .is_some_and(|s| !s.complete && s.emitted_count == 0)
            {
                self.sentences.pop();
            } else if let Some(last) = self.sentences.last_mut()
                && !last.complete
            {
                last.end_byte = span_end;
                last.complete = true;
            }
        }
        if !self.raw_current.is_empty() {
            let partial = clean_for_speech(&self.raw_current);
            let span_end = self.cursor + self.raw_current.len();
            if speakable(&partial) {
                if let Some(last) = self.sentences.last_mut()
                    && !last.complete
                {
                    last.end_byte = span_end;
                    last.text = partial;
                } else {
                    self.sentences.push(DisplaySentenceEntry {
                        start_byte: self.cursor,
                        end_byte: span_end,
                        text: partial,
                        complete: false,
                        emitted_count: 0,
                        last_emitted: String::new(),
                    });
                }
            }
        }
    }

    /// 流式输出结束，将末尾未闭合的显示句标为完整。
    pub fn finish(&mut self) {
        let rest = std::mem::take(&mut self.raw_current);
        let span_start = self.cursor;
        self.cursor += rest.len();
        let span_end = self.cursor;
        let cleaned = clean_for_speech(&rest);
        if speakable(&cleaned) {
            if let Some(last) = self.sentences.last_mut()
                && !last.complete
            {
                last.end_byte = span_end;
                last.text = cleaned;
                last.complete = true;
            } else {
                self.sentences.push(DisplaySentenceEntry {
                    start_byte: span_start,
                    end_byte: span_end,
                    text: cleaned,
                    complete: true,
                    emitted_count: 0,
                    last_emitted: String::new(),
                });
            }
        } else if let Some(last) = self.sentences.last_mut()
            && !last.complete
        {
            last.end_byte = span_end;
            last.complete = true;
        }
    }

    /// 当字节结束位置为 `clause_end_byte` 的合成分句首帧开始播放时，返回本次是否需要下发 `sentence_start` 字幕。
    pub fn take_for_clause_end(&mut self, clause_end_byte: usize) -> Option<String> {
        if self.sentences.is_empty() {
            return None;
        }
        let target = clause_end_byte.saturating_sub(1);
        let idx = self
            .sentences
            .iter()
            .rposition(|entry| entry.start_byte <= target)
            .unwrap_or(0);
        let entry = &mut self.sentences[idx];
        match entry.emitted_count {
            0 => {
                entry.emitted_count = if entry.complete { 2 } else { 1 };
                entry.last_emitted.clone_from(&entry.text);
                Some(entry.text.clone())
            }
            1 => {
                entry.emitted_count = 2;
                if entry.text != entry.last_emitted {
                    entry.last_emitted.clone_from(&entry.text);
                    Some(entry.text.clone())
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(deltas: &[&str]) -> Vec<String> {
        let mut segmenter = Segmenter::new();
        let now = Instant::now();
        let mut out = Vec::new();
        for delta in deltas {
            out.extend(segmenter.push(delta, now));
        }
        out.extend(segmenter.finish());
        out
    }

    #[test]
    fn first_sentence_coalesces_short_interjection_and_cuts_at_substantial_clause() {
        // 首句“好的，”仅 2 字，不再单独切出导致 180ms 播完断流，而是合并至满 6 字的自然停顿“好的，我来帮你看看，”
        let out = run(&[
            "好的",
            "，我来",
            "帮你看看，",
            "激光机现在空闲。",
            "温度正常！还有别的吗",
        ]);
        assert_eq!(
            out,
            vec![
                "好的，我来帮你看看，",
                "激光机现在空闲。",
                "温度正常！",
                "还有别的吗"
            ]
        );
    }

    #[test]
    fn subsequent_long_compound_sentence_splits_at_clause_pause_without_waiting_for_period() {
        let out = run(&[
            "收到，激光雕刻机目前处于空闲状态，",
            "工作台已经完成自动归零并且排风扇与吹气泵运转全部正常同时光斑焦点也已经按三毫米椴木板重新校准完毕，随时可以开始下一步雕刻任务。",
        ]);
        assert_eq!(
            out,
            vec![
                "收到，激光雕刻机目前处于空闲状态，",
                "工作台已经完成自动归零并且排风扇与吹气泵运转全部正常同时光斑焦点也已经按三毫米椴木板重新校准完毕，",
                "随时可以开始下一步雕刻任务。"
            ]
        );
    }

    #[test]
    fn english_period_needs_following_space() {
        let out = run(&["Power is 3.5 watts", ". Speed is 1000", ". Done"]);
        assert_eq!(out, vec!["Power is 3.5 watts.", "Speed is 1000.", "Done"]);
    }

    #[test]
    fn markdown_and_emoji_are_cleaned() {
        let out = run(&["😊 **好的**，", "\n## 步骤\n- 打开 `电源`\n- 放好材料。"]);
        // 换行算句末：每行各成一句
        assert_eq!(out, vec!["好的，", "步骤", "打开 电源", "放好材料。"]);
        assert_eq!(emotion_of("好的😊"), Some("happy"));
        assert_eq!(emotion_of("嗯🤔"), Some("thinking"));
        assert_eq!(emotion_of("没有表情"), None);
        assert!(!speakable("，。！ 😊"));
    }

    #[test]
    fn long_text_is_forced_out() {
        let long = "很".repeat(200);
        let mut segmenter = Segmenter::new().with_min_chars(1, 2);
        let now = Instant::now();
        assert_eq!(segmenter.push("好，", now), vec!["好，"]);
        let out = segmenter.push(&format!("一二三，{long}"), now);
        assert_eq!(out.len(), 1, "超过 180 字强制送出");
        assert_eq!(out[0], "一二三，", "在最后一个标点处切");
        let out = segmenter.push("", now);
        assert_eq!(out.len(), 1, "剩下的 200 字没有标点，整段送出");
        assert!(segmenter.finish().is_none());
    }

    #[test]
    fn slow_stream_is_forced_out_after_six_seconds() {
        let mut segmenter = Segmenter::new().with_min_chars(1, 2);
        let start = Instant::now();
        assert_eq!(segmenter.push("嗯，", start), vec!["嗯，"]);
        assert!(segmenter.push("让我想一想这个问题", start).is_empty());
        let out = segmenter.push("的答案", start + Duration::from_secs(7));
        assert_eq!(out, vec!["让我想一想这个问题的答案"]);
    }

    #[test]
    fn punctuation_only_pieces_are_dropped() {
        assert_eq!(
            run(&["，。", "你好。", "……"]),
            vec!["你好。"],
            "开头的孤立标点被去掉"
        );
        assert!(run(&["😊"]).is_empty());
    }

    #[test]
    fn short_mid_stream_fragments_coalesce_with_following_clause() {
        // 首句满 6 字切出保证连续缓冲；后续仅有 1 个可读字的碎句（“嗯。”、“对！”）自动与下一句合并，避免浪费一次 TTS 往返
        let out = run(&[
            "好的，马上检查，",
            "嗯。",
            "激光机目前处于空闲状态。",
            "对！",
            "随时可以开始。",
        ]);
        assert_eq!(
            out,
            vec![
                "好的，马上检查，",
                "嗯。激光机目前处于空闲状态。",
                "对！随时可以开始。"
            ]
        );

        // 自定义合并阈值（如首句至少 4 字、后续至少 6 字）：不足阈值的碎句自动合并，流结束兜底冲刷
        let mut custom = Segmenter::new().with_min_chars(4, 6);
        let now = Instant::now();
        assert!(custom.push("好，", now).is_empty(), "不足 4 字暂存不切");
        assert_eq!(
            custom.push("马上为您查询，", now),
            vec!["好，马上为您查询，"]
        );
        assert!(custom.push("正常。", now).is_empty(), "后续不足 6 字暂存");
        assert_eq!(
            custom.push("可以开始雕刻。", now),
            vec!["正常。可以开始雕刻。"]
        );
        assert_eq!(custom.push("尾句", now), Vec::<String>::new());
        assert_eq!(custom.finish().as_deref(), Some("尾句"));
    }

    #[test]
    fn ranges_lists_colons_and_laser_units_stay_fluent() {
        // 1. 提示前缀、顿号并列词、数值范围与时间不被首句逗号切碎；首段切出后未满 40 字的参数说明按整句连贯合成
        let out = run(&[
            "提示：",
            "请确认材料、厚度与功率在 40~60% 之间，",
            "速度 1,200mm/min，木牌尺寸 100×80mm，厚度 3mm，当前时间 14:30。",
        ]);
        assert_eq!(
            out,
            vec![
                "提示：请确认材料、厚度与功率在 百分之40到60 之间，",
                "速度 1200毫米每分钟，木牌尺寸 100乘80毫米，厚度 3毫米，当前时间 14点30。"
            ]
        );
        // 百分号、千分位、时间写成念得出来的样子；比例与非时刻的冒号不动
        assert_eq!(
            clean_for_speech("功率调到80%，大概9:00开始，画面比例16:9，一共12,000步。"),
            "功率调到百分之80，大概9点开始，画面比例16:9，一共12000步。"
        );
        assert_eq!(clean_for_speech("进度 99.5% 了"), "进度 百分之99.5 了");
        // 2. Markdown 链接与斜体星号被清洗，保留可读正文
        assert_eq!(
            clean_for_speech("查看 [材料库说明](https://example.com/docs) 中的 *3cm* 焦距。"),
            "查看 材料库说明 中的 3厘米 焦距。"
        );
        // 3. 首句已开播后，后续复合句末尾紧跟 ≤8 字短收尾时不从逗号硬拆出孤立尾巴（含整块推入与逐字模拟真实 SSE 流式到达）
        let smooth = run(&[
            "三毫米椴木刻字把握较大。",
            "最需要注意的是切不透，建议先确认对焦，速度别太快，必要时走两遍。",
        ]);
        assert_eq!(
            smooth,
            vec![
                "三毫米椴木刻字把握较大。",
                "最需要注意的是切不透，建议先确认对焦，速度别太快，必要时走两遍。"
            ]
        );
        let sse_tokens: Vec<String> =
            "收到，激光机空闲。最需要注意的是切不透，建议先确认对焦，速度别太快，必要时走两遍。"
                .chars()
                .map(|ch| ch.to_string())
                .collect();
        let sse_refs: Vec<&str> = sse_tokens.iter().map(String::as_str).collect();
        assert_eq!(
            run(&sse_refs),
            vec![
                "收到，激光机空闲。",
                "最需要注意的是切不透，建议先确认对焦，速度别太快，必要时走两遍。"
            ]
        );
    }

    #[test]
    fn think_blocks_are_removed_even_when_tags_are_split_across_chunks() {
        let mut filter = ThinkFilter::default();
        let mut out = String::new();
        for chunk in [
            "<th",
            "ink>用户想",
            "知道状态</thi",
            "nk>好，",
            "现在空闲。",
        ] {
            out.push_str(&filter.push(chunk));
        }
        out.push_str(&filter.finish());
        assert_eq!(out, "好，现在空闲。");
        // 没有标签的正文原样放出，结尾的“<”不是标签时流结束照样放出
        let mut plain = ThinkFilter::default();
        assert_eq!(plain.push("一加一等于二，"), "一加一等于二，");
        assert_eq!(plain.push("a<"), "a");
        assert_eq!(plain.finish(), "<");
        // 没闭合的思考内容不念
        let mut open = ThinkFilter::default();
        assert_eq!(open.push("<think>还在想"), "");
        assert_eq!(open.finish(), "");
        assert_eq!(strip_think("<think>想一想</think>\n好的。"), "好的。");
        assert_eq!(strip_think("好的。"), "好的。");
    }

    #[test]
    fn n170_display_sentence_tracker_groups_comma_clauses_and_caps_catchup_at_once() {
        let now = Instant::now();
        // 1. 快流式：同一显示句含 3 个逗号合成分句（第 2 段满 40 字触发超长从句切分），整句提前就绪时只下发 1 次，句号与换行后正常切换
        let full = "第一段满六个字逗号，第二段继续往下把材料厚度与激光功率和雕刻速度及排风对焦要求全部详细说明清楚满四十个字再来逗号，最后再认真核对一遍焦距才收尾。接着是新的一句话！\n第三行提醒也要看清";
        let mut seg = Segmenter::new();
        let mut tracker = DisplaySentenceTracker::new();
        tracker.push(full);
        tracker.finish();
        let mut clauses = seg.push_clauses(full, now);
        clauses.extend(seg.finish_clause());
        assert_eq!(
            clauses.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(),
            vec![
                "第一段满六个字逗号，",
                "第二段继续往下把材料厚度与激光功率和雕刻速度及排风对焦要求全部详细说明清楚满四十个字再来逗号，",
                "最后再认真核对一遍焦距才收尾。",
                "接着是新的一句话！",
                "第三行提醒也要看清",
            ]
        );
        let emitted: Vec<Option<String>> = clauses
            .iter()
            .map(|c| tracker.take_for_clause_end(c.end_byte))
            .collect();
        assert_eq!(
            emitted,
            vec![
                Some("第一段满六个字逗号，第二段继续往下把材料厚度与激光功率和雕刻速度及排风对焦要求全部详细说明清楚满四十个字再来逗号，最后再认真核对一遍焦距才收尾。".into()),
                None,
                None,
                Some("接着是新的一句话！".into()),
                Some("第三行提醒也要看清".into()),
            ]
        );

        // 2. 慢流式：首段开播时整句尚未生成完，后续第 1 个分句开播时最多补发 1 次，第 3 分句绝不再重发
        let mut slow_seg = Segmenter::new();
        let mut slow_tracker = DisplaySentenceTracker::new();
        let d1 = "第一段满六个字逗号，第二段先吐一半";
        slow_tracker.push(d1);
        let c1 = slow_seg.push_clauses(d1, now);
        assert_eq!(c1.len(), 1);
        assert_eq!(
            slow_tracker.take_for_clause_end(c1[0].end_byte),
            Some("第一段满六个字逗号，第二段先吐一半".into())
        );

        let d2 = "继续往下把材料厚度与激光功率和雕刻速度及排风对焦要求全部详细说明清楚满四十个字再来逗号，第三段还在半路继续往下讲";
        slow_tracker.push(d2);
        let c2 = slow_seg.push_clauses(d2, now);
        assert_eq!(c2.len(), 1);
        // 后续第 1 个分句开播：补发 1 次当前已知部分
        assert_eq!(
            slow_tracker.take_for_clause_end(c2[0].end_byte),
            Some("第一段满六个字逗号，第二段先吐一半继续往下把材料厚度与激光功率和雕刻速度及排风对焦要求全部详细说明清楚满四十个字再来逗号，第三段还在半路继续往下讲".into())
        );

        let d3 = "最后收尾到句号。";
        slow_tracker.push(d3);
        slow_tracker.finish();
        let mut c3 = slow_seg.push_clauses(d3, now);
        c3.extend(slow_seg.finish_clause());
        assert_eq!(c3.len(), 1);
        // 已经补发过 1 次，同一显示句的第 3 分句不再重发
        assert_eq!(slow_tracker.take_for_clause_end(c3[0].end_byte), None);
    }

    #[test]
    fn n180_first_clause_fast_cut_then_whole_sentences_unless_clause_exceeds_forty_chars() {
        assert_eq!(DEFAULT_FIRST_PAUSE_MIN_CHARS, 6);
        assert_eq!(DEFAULT_CLAUSE_SPLIT_CHARS, 40);

        // 1. 典型工坊回答（含分块推入与逐字 SSE 推入）：首段在第一个逗号快切，其余逗号不再切碎，整句连贯送出
        let sample =
            "三毫米椴木板推荐功率百分之六十，速度一千五，先在边角试刻一小块，看看颜色深浅再调整。";
        assert_eq!(
            run(&[
                "三毫米椴木板",
                "推荐功率百分之六十，",
                "速度一千五，先在边角试刻一小块，",
                "看看颜色深浅再调整。",
            ]),
            vec![
                "三毫米椴木板推荐功率百分之六十，",
                "速度一千五，先在边角试刻一小块，看看颜色深浅再调整。",
            ]
        );
        let char_tokens: Vec<String> = sample.chars().map(|ch| ch.to_string()).collect();
        let char_refs: Vec<&str> = char_tokens.iter().map(String::as_str).collect();
        assert_eq!(
            run(&char_refs),
            vec![
                "三毫米椴木板推荐功率百分之六十，",
                "速度一千五，先在边角试刻一小块，看看颜色深浅再调整。",
            ]
        );

        // 2. 多句普通回答：首段逗号快切后，后续每句话在句号处切分，中间逗号保持在同一句里
        assert_eq!(
            run(&[
                "好的，我马上查一下，",
                "激光机现在处于空闲状态，排风正常。",
                "接下来请先把木板放平，再走一遍边框确认位置。",
            ]),
            vec![
                "好的，我马上查一下，",
                "激光机现在处于空闲状态，排风正常。",
                "接下来请先把木板放平，再走一遍边框确认位置。",
            ]
        );

        // 3. 超过 40 字的长复合句：仍会在满 40 字后的逗号处切开，避免单句拖太久；若逗号后 ≤8 字即见句号仍合并整句
        assert_eq!(
            run(&[
                "收到，先看下设备状态，",
                "当前控制器串口连接稳定并且双轴归零与限位传感器读数全部正常同时排风扇和气泵都已经处于待命态，你可以直接放入椴木板开始走边框预览。",
            ]),
            vec![
                "收到，先看下设备状态，",
                "当前控制器串口连接稳定并且双轴归零与限位传感器读数全部正常同时排风扇和气泵都已经处于待命态，",
                "你可以直接放入椴木板开始走边框预览。",
            ]
        );
        assert_eq!(
            run(&[
                "收到，先看下设备状态，",
                "当前控制器串口连接稳定并且双轴归零与限位传感器读数全部正常同时排风扇和气泵都已经处于待命态，请确认位置。",
            ]),
            vec![
                "收到，先看下设备状态，",
                "当前控制器串口连接稳定并且双轴归零与限位传感器读数全部正常同时排风扇和气泵都已经处于待命态，请确认位置。",
            ]
        );

        // 4. 默认 Segmenter::new() 下 180 字与 6 秒兜底仍生效
        let mut seg_len = Segmenter::new();
        let t0 = Instant::now();
        assert_eq!(
            seg_len.push("先说第一小段吧，", t0),
            vec!["先说第一小段吧，"]
        );
        let tail_200 = "稳".repeat(190);
        let forced_len = seg_len.push(&format!("短前缀，{tail_200}"), t0);
        assert_eq!(
            forced_len,
            vec!["短前缀，"],
            "超过 180 字在最后一个标点强制送出"
        );
        assert_eq!(seg_len.push("", t0), vec![tail_200]);

        let mut seg_wait = Segmenter::new();
        assert_eq!(
            seg_wait.push("先说第一小段吧，", t0),
            vec!["先说第一小段吧，"]
        );
        assert!(seg_wait.push("这句不到四十个字先等着，", t0).is_empty());
        assert_eq!(
            seg_wait.push("还在继续想", t0 + Duration::from_secs(6)),
            vec!["这句不到四十个字先等着，"],
            "满 6 秒在最后一个标点强制送出"
        );
        assert_eq!(seg_wait.finish().as_deref(), Some("还在继续想"));
    }

    #[test]
    fn qwen3_first_pause_min_chars_keeps_two_clause_reply_intact_and_merges_short_tail() {
        let run_qwen = |deltas: &[&str]| -> Vec<String> {
            let mut seg = Segmenter::new()
                .with_min_chars(QWEN3_FIRST_PAUSE_MIN_CHARS, DEFAULT_NEXT_END_MIN_CHARS);
            let now = Instant::now();
            let mut out = Vec::new();
            for d in deltas {
                out.extend(seg.push(d, now));
            }
            out.extend(seg.finish());
            out
        };

        // 1. 实录典型两半句回答（前半句 11 字 < 16 字）：分块与逐字 SSE 均不再从逗号劈成两段独立合成
        let live_reply = "三毫米椴木刻字把握较大，主要留意别切不透。";
        assert_eq!(
            run_qwen(&["三毫米椴木刻字把握较大，", "主要留意别切不透。"]),
            vec!["三毫米椴木刻字把握较大，主要留意别切不透。"]
        );
        let chars: Vec<String> = live_reply.chars().map(|c| c.to_string()).collect();
        let char_refs: Vec<&str> = chars.iter().map(String::as_str).collect();
        assert_eq!(
            run_qwen(&char_refs),
            vec!["三毫米椴木刻字把握较大，主要留意别切不透。"]
        );

        // 2. 句末标点阈值保持 2 字不变：完整短句遇到句号立即送出，不会傻等满 16 字
        assert_eq!(
            run_qwen(&["收到，空闲。", "随时可以开始。"]),
            vec!["收到，空闲。", "随时可以开始。"]
        );

        // 3. 较长多子句回答：首段满 16 字后在自然逗号处起播，剩余部分整句连贯合成
        let long_opening = "收到，三毫米椴木板推荐功率百分之六十，速度一千五，先在边角试刻一小块。";
        let long_chars: Vec<String> = long_opening.chars().map(|c| c.to_string()).collect();
        let long_refs: Vec<&str> = long_chars.iter().map(String::as_str).collect();
        assert_eq!(
            run_qwen(&long_refs),
            vec![
                "收到，三毫米椴木板推荐功率百分之六十，",
                "速度一千五，先在边角试刻一小块。",
            ]
        );

        // 4. 整段缓冲（如快速重说）里逗号后仅剩 ≤8 字收尾时，直接并入整句不切出孤立短尾
        assert_eq!(
            run_qwen(&["三毫米东北椴木板推荐功率百分之六十，别切不透。"]),
            vec!["三毫米东北椴木板推荐功率百分之六十，别切不透。"]
        );
    }

    #[test]
    fn segmenter_handles_closing_quotes_stray_closers_and_book_titles() {
        let run = |deltas: &[&str]| -> Vec<String> {
            let mut seg = Segmenter::new();
            let now = Instant::now();
            let mut out = Vec::new();
            for d in deltas {
                out.extend(seg.push(d, now));
            }
            out.extend(seg.finish());
            out
        };

        // 1. 整块推入：标点后已到达的右引号一并吸进当前分句，不留给下一句
        assert_eq!(
            run(&["他说：“你好，我是小智。”然后走了。"]),
            vec!["他说：“你好，我是小智。”", "然后走了。"]
        );

        // 2. 逐字推入（” 晚一拍到）：不干等也不在下一段开头留下落单 ”
        let streamed: Vec<String> = "他说：“你好，我是小智。”然后走了。"
            .chars()
            .map(|c| c.to_string())
            .collect();
        let streamed_refs: Vec<&str> = streamed.iter().map(String::as_str).collect();
        let streamed_out = run(&streamed_refs);
        assert_eq!(streamed_out, vec!["他说：“你好，我是小智。", "然后走了。"]);
        assert!(streamed_out.iter().all(|s| !s.starts_with('”')));

        // 3. 。与 ” 分块到达 + DisplaySentenceTracker 联动：屏幕字幕无落单 ”，分句与显示句一一对应
        let mut seg = Segmenter::new();
        let mut tracker = DisplaySentenceTracker::new();
        let t0 = Instant::now();
        let c1 = seg.push_clauses("他说：“你好，我是小智。", t0);
        tracker.push("他说：“你好，我是小智。");
        assert_eq!(c1.len(), 1);
        assert_eq!(c1[0].text, "他说：“你好，我是小智。");
        let sub1 = tracker.take_for_clause_end(c1[0].end_byte).unwrap();
        assert_eq!(sub1, "他说：“你好，我是小智。");

        let c2 = seg.push_clauses("”然后走了。", t0);
        tracker.push("”然后走了。");
        assert_eq!(c2.len(), 1);
        assert_eq!(c2[0].text, "然后走了。");
        let sub2 = tracker.take_for_clause_end(c2[0].end_byte).unwrap();
        assert_eq!(sub2, "然后走了。");
        assert!(!sub2.starts_with('”'));

        // 4. 逗号后紧跟闭引号、括号与连打感叹号+闭引号
        assert_eq!(
            run(&["“你好，欢迎你过来，”他说，今天天气真好。"]),
            vec!["“你好，欢迎你过来，”", "他说，今天天气真好。"]
        );
        assert_eq!(
            run(&["（详见说明书。）下一句。"]),
            vec!["（详见说明书。）", "下一句。"]
        );
        assert_eq!(
            run(&["太好了！！”然后继续。"]),
            vec!["太好了！！”", "然后继续。"]
        );

        // 5. 英文引号、句点跳过闭引号、撇号不误伤、开头的对称直引号保留
        assert_eq!(
            run(&["\"Really?\" she asked."]),
            vec!["\"Really?\"", "she asked."]
        );
        assert_eq!(
            run(&["\"OK.\" Then continue."]),
            vec!["\"OK.\"", "Then continue."]
        );
        assert_eq!(
            run(&["I'm fine. Don't worry, it’s OK."]),
            vec!["I'm fine.", "Don't worry, it’s OK."]
        );
        assert_eq!(
            clean_for_speech("\"Hello,\" he said."),
            "\"Hello,\" he said."
        );

        // 6. 漏打右引号：不阻塞首句，切分与首句延迟不变
        let mut unclosed = Segmenter::new();
        assert_eq!(
            unclosed.push("他说：“第一句。", t0),
            vec!["他说：“第一句。"]
        );
        assert_eq!(unclosed.push("第二句。", t0), vec!["第二句。"]);

        // 7. 工具调用前的应答：句号到达后立即送出，不等后续字符
        let mut before_tool = Segmenter::new();
        assert_eq!(
            before_tool.push("好的，我查一下。", t0),
            vec!["好的，我查一下。"]
        );

        // 8. 超过 180 字强制切分：短逗号不到 40 字跳过 find_cut，走 last_pause 同样吸收标点后闭引号，不给尾巴留落单 ”
        let mut seg_len = Segmenter::new();
        assert_eq!(
            seg_len.push("先说第一小段吧，", t0),
            vec!["先说第一小段吧，"]
        );
        let long_tail = "稳".repeat(190);
        assert_eq!(
            seg_len.push(&format!("引用句短逗号，”{long_tail}"), t0),
            vec!["引用句短逗号，”"]
        );
        assert_eq!(seg_len.finish().as_deref(), Some(long_tail.as_str()));

        // 9. 只有 “好的。” 分块到达然后流结束：绝不产生只含 ” 的空分句
        assert_eq!(run(&["“好的。", "”"]), vec!["“好的。"]);

        // 10. 书名号《》轻量保护：不在书名中间切分，且漏闭合超 12 字后自动放开
        let book_sample = "我推荐你看《你好，李焕英》，很感人。";
        assert_eq!(
            run(&[book_sample]),
            vec!["我推荐你看《你好，李焕英》，", "很感人。"]
        );
        let book_chars: Vec<String> = book_sample.chars().map(|c| c.to_string()).collect();
        let book_refs: Vec<&str> = book_chars.iter().map(String::as_str).collect();
        assert_eq!(
            run(&book_refs),
            vec!["我推荐你看《你好，李焕英》，", "很感人。"]
        );
        // 书名号内带感叹号：Segmenter 与 DisplaySentenceTracker 均不在书名号内提前切断
        let mut book_seg = Segmenter::new();
        let mut book_tracker = DisplaySentenceTracker::new();
        let title_excl = "我推荐你看《你好，李焕英！》太感人了。";
        let bc = book_seg.push_clauses(title_excl, t0);
        book_tracker.push(title_excl);
        assert_eq!(bc.len(), 1);
        assert_eq!(bc[0].text, title_excl);
        assert_eq!(
            book_tracker.take_for_clause_end(bc[0].end_byte).unwrap(),
            title_excl
        );
        // 漏闭合书名号超过 12 个可读字后恢复正常切分，且不污染后续正常书名号（Segmenter 与 DisplaySentenceTracker 严格同步）
        let mut unclosed_book = Segmenter::new();
        assert_eq!(
            unclosed_book.push("推荐《这是一本名字非常长但忘了闭合的书，后面继续。", t0),
            vec!["推荐《这是一本名字非常长但忘了闭合的书，", "后面继续。"]
        );
        let desync_case = "先提《一二三四五六七八九十甲乙丙，再看《你好！》很棒。";
        let mut desync_seg = Segmenter::new();
        let mut desync_tracker = DisplaySentenceTracker::new();
        let dc = desync_seg.push_clauses(desync_case, t0);
        desync_tracker.push(desync_case);
        assert_eq!(dc.len(), 2);
        assert_eq!(dc[0].text, "先提《一二三四五六七八九十甲乙丙，");
        assert_eq!(dc[1].text, "再看《你好！》很棒。");
        assert_eq!(
            desync_tracker
                .take_for_clause_end(dc[0].end_byte)
                .as_deref(),
            Some(desync_case)
        );
        assert_eq!(desync_tracker.take_for_clause_end(dc[1].end_byte), None);
        assert_eq!(
            run(&["先提《一二三四五六七八九十甲乙丙再看《你好，李焕英》很棒。"]),
            vec!["先提《一二三四五六七八九十甲乙丙再看《你好，李焕英》很棒。"]
        );

        // 11. 嵌套书名号《《...》...》外层仍受保护，直到最外层 》 闭合
        assert_eq!(
            run(&["我推荐《《你好，李焕英》影评，很棒》很好。"]),
            vec!["我推荐《《你好，李焕英》影评，很棒》很好。"]
        );

        // 12. last_pause（6 秒超时与超 180 字强切）同样尊重书名号保护，不从书名中间劈开
        let mut stall_seg = Segmenter::new();
        assert!(stall_seg.push("推荐《你好，李焕英》", t0).is_empty());
        assert_eq!(
            stall_seg.push("不错", t0 + Duration::from_secs(7)),
            vec!["推荐《你好，李焕英》不错"]
        );
        let mut long_book_seg = Segmenter::new();
        assert_eq!(
            long_book_seg.push("先说第一小段吧，", t0),
            vec!["先说第一小段吧，"]
        );
        let long_book_tail = "稳".repeat(185);
        assert_eq!(
            long_book_seg.push(
                &format!("先说一句，再推荐《你好，李焕英》{long_book_tail}"),
                t0
            ),
            vec!["先说一句，"]
        );
        assert_eq!(
            long_book_seg.finish().as_deref(),
            Some(format!("再推荐《你好，李焕英》{long_book_tail}").as_str())
        );

        // 13. 冒号后紧跟对称直引号（" / '）属于引语开引号，绝不吸收到前句末尾
        assert_eq!(
            run(&["老板对我说道：\"你好，我是小智。\""]),
            vec!["老板对我说道：", "\"你好，我是小智。\""]
        );
        assert_eq!(
            run(&["He replied: 'OK.' Then left."]),
            vec!["He replied:", "'OK.'", "Then left."]
        );
    }
}
