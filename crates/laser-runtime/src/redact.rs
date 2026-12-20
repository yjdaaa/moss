//! 通用文本凭据与本机主目录脱敏（激光域与语音域共用）。
//!
//! 从 `moss-voice-providers` 下沉到第 1 层 `laser-runtime`，避免运行日志与诊断链路维护多套脱敏实现。

/// 诊断文字脱敏（记录与诊断、诊断包、前端上报共用）：疑似密钥的词、`token=` / `key: val` 一类键值、
/// `Bearer` / `Basic` 及敏感标签词后跟随的值、地址里的账号密码、查询串与路径中的敏感 `key=val` 段替换为 `[REDACTED]`；
/// IPv4 地址替换为 `<ip>`；最长保留 2000 字并标注截断。
pub fn scrub_diagnostic_text(raw: &str) -> String {
    scrub_text_with_options(raw, true, 2000, true).0
}

/// 通用文本凭据脱敏：支持键值写法、空白分隔的标签值、URL userinfo/查询串/fragment、
/// `sk-` 密钥与可选 IPv4 掩码；返回 `(脱敏后文本, 是否超过 max_chars 被截断)`。
pub fn scrub_text_with_options(
    raw: &str,
    mask_ips: bool,
    max_chars: usize,
    append_ellipsis: bool,
) -> (String, bool) {
    let chars: Vec<char> = raw.chars().collect();
    let lower: Vec<char> = chars.iter().map(|c| c.to_ascii_lowercase()).collect();
    let mut out = String::with_capacity(raw.len().min(max_chars.max(64)));
    let mut index = 0;

    while index < chars.len() {
        if let Some((next_idx, replaced)) = try_mask_url(&chars, &lower, index, mask_ips) {
            out.push_str(&replaced);
            index = next_idx;
            continue;
        }
        if let Some((next_idx, replaced)) = try_mask_auth_scheme(&chars, &lower, index) {
            out.push_str(&replaced);
            index = next_idx;
            continue;
        }
        if let Some((next_idx, replaced)) = try_mask_kv_or_label(&chars, &lower, index) {
            out.push_str(&replaced);
            index = next_idx;
            continue;
        }
        if let Some(next_idx) = try_mask_sk_token(&chars, &lower, index) {
            out.push_str("[REDACTED]");
            index = next_idx;
            continue;
        }
        if mask_ips && let Some(next_idx) = try_mask_ipv4(&chars, index) {
            out.push_str("<ip>");
            index = next_idx;
            continue;
        }
        out.push(chars[index]);
        index += 1;
    }

    if max_chars > 0 && out.chars().count() > max_chars {
        let mut cut: String = out.chars().take(max_chars).collect();
        if append_ellipsis {
            cut.push_str("…（已截断）");
        }
        return (cut, true);
    }
    (out, false)
}

/// 把文本中出现的当前用户主目录前缀（`HOME` 与 `USERPROFILE`）替换为 `~`，
/// 避免运行日志暴露本机用户名与绝对主目录路径（两者都存在时按长度从长到短依次替换）。
pub fn redact_home_dir(text: &str) -> String {
    let mut dirs = Vec::with_capacity(2);
    for key in ["HOME", "USERPROFILE"] {
        if let Ok(val) = std::env::var(key)
            && !val.trim().is_empty()
        {
            dirs.push(val);
        }
    }
    redact_home_dirs_with(text, &dirs)
}

fn redact_home_dirs_with(text: &str, home_dirs: &[String]) -> String {
    if home_dirs.is_empty() {
        return text.to_owned();
    }
    let mut sorted: Vec<&str> = home_dirs
        .iter()
        .map(|s| s.trim_end_matches(['/', '\\']))
        .filter(|s| !s.is_empty())
        .collect();
    sorted.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    sorted.dedup();
    let mut out = text.to_owned();
    for dir in sorted {
        out = redact_home_dir_with(&out, dir);
    }
    out
}

/// 使用显式给定的主目录前缀将文本中的主目录路径替换为 `~`（支持 `/` 与 `\` 两种分隔符，便于测试与跨平台处理）。
pub fn redact_home_dir_with(text: &str, home_dir: &str) -> String {
    let trimmed = home_dir.trim_end_matches(['/', '\\']);
    if trimmed.len() <= 1 || (trimmed.len() == 2 && trimmed.ends_with(':')) {
        return text.to_owned();
    }
    let mut candidates = Vec::with_capacity(2);
    candidates.push(trimmed.to_owned());
    let flipped = if trimmed.contains('\\') {
        trimmed.replace('\\', "/")
    } else {
        trimmed.replace('/', "\\")
    };
    if flipped != trimmed {
        candidates.push(flipped);
    }
    let mut out = text.to_owned();
    for needle in candidates {
        if needle.is_empty() {
            continue;
        }
        out = replace_path_prefix(&out, &needle, cfg!(windows));
    }
    out
}

fn replace_path_prefix(text: &str, prefix: &str, ignore_ascii_case: bool) -> String {
    if text.len() < prefix.len() {
        return text.to_owned();
    }
    let bytes = text.as_bytes();
    let pbytes = prefix.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + pbytes.len() <= bytes.len() && text.is_char_boundary(i) {
            let matched = if ignore_ascii_case {
                bytes[i..i + pbytes.len()].eq_ignore_ascii_case(pbytes)
            } else {
                &bytes[i..i + pbytes.len()] == pbytes
            };
            if matched {
                let after = i + pbytes.len();
                let boundary_after = after == bytes.len()
                    || matches!(
                        bytes[after],
                        b'/' | b'\\'
                            | b' '
                            | b'\t'
                            | b'\n'
                            | b'\r'
                            | b'"'
                            | b'\''
                            | b')'
                            | b']'
                            | b'}'
                            | b','
                            | b';'
                            | b':'
                    );
                if boundary_after {
                    out.push('~');
                    i = after;
                    continue;
                }
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_value_stop(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '&' | '}' | ']' | ')' | ';')
}

fn is_already_redacted(val: &[char]) -> bool {
    val.iter().all(|c| *c == '*')
}

fn starts_with_ascii_slice(lower: &[char], index: usize, needle: &str) -> bool {
    let bytes = needle.as_bytes();
    if index + bytes.len() > lower.len() {
        return false;
    }
    lower[index..index + bytes.len()]
        .iter()
        .zip(bytes)
        .all(|(c, b)| *c == char::from(*b))
}

fn try_mask_url(
    chars: &[char],
    lower: &[char],
    index: usize,
    mask_ips: bool,
) -> Option<(usize, String)> {
    if index > 0 && chars[index - 1].is_ascii_alphanumeric() {
        return None;
    }
    let scheme = ["https://", "http://", "wss://", "ws://"]
        .into_iter()
        .find(|s| starts_with_ascii_slice(lower, index, s))?;
    let mut end = index + scheme.len();
    while end < chars.len() {
        // 已脱敏的 URL 中占位符是完整内容，不能把其括号误认成 URL 结束。
        if starts_with_ascii_slice(lower, end, "[redacted]") {
            end += "[redacted]".len();
        } else if starts_with_ascii_slice(lower, end, "<ip>") {
            end += "<ip>".len();
        } else if chars[end].is_whitespace()
            || matches!(
                chars[end],
                '"' | '\'' | '<' | '>' | ')' | ']' | '}' | ',' | ';'
            )
        {
            break;
        } else {
            end += 1;
        }
    }
    let raw_url: String = chars[index..end].iter().collect();
    Some((end, mask_url(&raw_url, scheme.len() - 3, mask_ips)))
}

fn try_mask_auth_scheme(chars: &[char], lower: &[char], index: usize) -> Option<(usize, String)> {
    if index > 0 && (chars[index - 1].is_ascii_alphanumeric() || chars[index - 1] == '_') {
        return None;
    }
    let scheme_len = if starts_with_ascii_slice(lower, index, "bearer") {
        6
    } else if starts_with_ascii_slice(lower, index, "basic") {
        5
    } else {
        return None;
    };
    let mut cursor = index + scheme_len;
    if cursor >= chars.len() {
        return None;
    }
    if matches!(chars[cursor], ':' | '=') {
        cursor += 1;
        while cursor < chars.len() && chars[cursor].is_whitespace() {
            cursor += 1;
        }
    } else if chars[cursor].is_whitespace() {
        while cursor < chars.len() && chars[cursor].is_whitespace() {
            cursor += 1;
        }
    } else {
        return None;
    }
    if cursor < chars.len() && matches!(chars[cursor], '"' | '\'' | '\\') {
        cursor += 1;
    }
    if starts_with_ascii_slice(lower, cursor, "[redacted]") {
        return None;
    }
    let value_start = cursor;
    while cursor < chars.len() && !is_value_stop(chars[cursor]) {
        cursor += 1;
    }
    if cursor == value_start || is_already_redacted(&chars[value_start..cursor]) {
        return None;
    }
    let mut replaced: String = chars[index..value_start].iter().collect();
    replaced.push_str("[REDACTED]");
    Some((cursor, replaced))
}

/// 激光与语音日志、诊断包共用的敏感凭据字段名列表。
pub const STRONG_MARKERS: [&str; 17] = [
    "x-api-access-key",
    "client_secret",
    "private_key",
    "access_token",
    "authorization",
    "access_key",
    "access-key",
    "api_key",
    "api-key",
    "apikey",
    "app_key",
    "app-key",
    "password",
    "passwd",
    "secret",
    "x-api-key",
    "token",
];

fn try_mask_kv_or_label(chars: &[char], lower: &[char], index: usize) -> Option<(usize, String)> {
    let marker = STRONG_MARKERS
        .into_iter()
        .find(|m| starts_with_ascii_slice(lower, index, m))?;
    let after_marker = index + marker.len();
    if after_marker < chars.len()
        && (chars[after_marker].is_ascii_alphabetic() || chars[after_marker] == '_')
    {
        return None;
    }

    let mut cursor = after_marker;
    while cursor < chars.len() && matches!(chars[cursor], '"' | '\'' | '\\') {
        cursor += 1;
    }
    while cursor < chars.len() && matches!(chars[cursor], ' ' | '\t') {
        cursor += 1;
    }
    if cursor < chars.len() && matches!(chars[cursor], ':' | '=') {
        cursor += 1;
        while cursor < chars.len() && matches!(chars[cursor], ' ' | '\t' | '"' | '\'' | '\\') {
            cursor += 1;
        }
        return finish_label_mask(chars, lower, index, cursor);
    }

    // 空白分隔的敏感标签词 + 值（如 `Authorization Bearer fake_val`、`api_key fake_val`、`password fake_val`、`--token fake_val`）
    let had_ws = chars[after_marker..cursor]
        .iter()
        .any(|c| c.is_whitespace());
    if !had_ws || cursor >= chars.len() {
        return None;
    }
    if matches!(chars[cursor], '"' | '\'' | '\\') {
        cursor += 1;
    }
    finish_label_mask(chars, lower, index, cursor)
}

fn skip_optional_auth_scheme(chars: &[char], lower: &[char], mut cursor: usize) -> usize {
    for scheme in ["bearer", "basic"] {
        if starts_with_ascii_slice(lower, cursor, scheme) {
            let s_end = cursor + scheme.len();
            if s_end < chars.len() && chars[s_end].is_whitespace() {
                cursor = s_end;
                while cursor < chars.len() && matches!(chars[cursor], ' ' | '\t') {
                    cursor += 1;
                }
                if cursor < chars.len() && matches!(chars[cursor], '"' | '\'' | '\\') {
                    cursor += 1;
                }
                return cursor;
            }
        }
    }
    cursor
}

fn finish_label_mask(
    chars: &[char],
    lower: &[char],
    index: usize,
    cursor: usize,
) -> Option<(usize, String)> {
    let mut val_start = skip_optional_auth_scheme(chars, lower, cursor);
    if starts_with_ascii_slice(lower, val_start, "[redacted]") {
        return None;
    }
    let mut val_end = val_start;
    while val_end < chars.len()
        && !is_value_stop(chars[val_end])
        && !(chars[val_end] == '\\' && chars.get(val_end + 1) == Some(&'"'))
    {
        val_end += 1;
    }
    if val_end == val_start && val_start > cursor {
        // 形如 `Authorization: Bearer` 后面没有实际凭据值时，退回掩码 `Bearer` 本身或忽略
        val_start = cursor;
        val_end = val_start;
        while val_end < chars.len() && !is_value_stop(chars[val_end]) {
            val_end += 1;
        }
    }
    if val_end == val_start || is_already_redacted(&chars[val_start..val_end]) {
        return None;
    }
    let mut replaced: String = chars[index..val_start].iter().collect();
    replaced.push_str("[REDACTED]");
    Some((val_end, replaced))
}

fn try_mask_sk_token(chars: &[char], lower: &[char], index: usize) -> Option<usize> {
    if index > 0 && chars[index - 1].is_ascii_alphanumeric() {
        return None;
    }
    if !starts_with_ascii_slice(lower, index, "sk-") {
        return None;
    }
    let mut cursor = index + 3;
    if cursor >= chars.len() || is_value_stop(chars[cursor]) {
        return None;
    }
    while cursor < chars.len() && !is_value_stop(chars[cursor]) {
        cursor += 1;
    }
    Some(cursor)
}

fn try_mask_ipv4(chars: &[char], index: usize) -> Option<usize> {
    let boundary = index == 0 || !(chars[index - 1].is_ascii_digit() || chars[index - 1] == '.');
    if !boundary || !chars[index].is_ascii_digit() {
        return None;
    }
    let mut cursor = index;
    let mut parts = 0;
    loop {
        let start = cursor;
        while cursor < chars.len() && chars[cursor].is_ascii_digit() && cursor - start < 4 {
            cursor += 1;
        }
        let digits: String = chars[start..cursor].iter().collect();
        if digits.is_empty() || digits.len() > 3 || digits.parse::<u16>().map_or(true, |v| v > 255)
        {
            return None;
        }
        parts += 1;
        if parts == 4 || cursor >= chars.len() || chars[cursor] != '.' {
            break;
        }
        cursor += 1;
    }
    let ends_cleanly = cursor >= chars.len()
        || !(chars[cursor].is_ascii_digit()
            || chars[cursor] == '.'
                && cursor + 1 < chars.len()
                && chars[cursor + 1].is_ascii_digit());
    (parts == 4 && ends_cleanly).then_some(cursor)
}

/// `scheme://user:pass@host:port/path?query` → 去掉账号密码、路径中的敏感键值段与查询串/fragment，主机若是 IP 且 `mask_ips` 为真则替换为 `<ip>`。
fn mask_url(token: &str, scheme_end: usize, mask_ips: bool) -> String {
    let (scheme, rest) = token.split_at(scheme_end + 3);
    let (rest, suffix) = match rest.find(['?', '#']) {
        Some(q) if rest[q..].starts_with('?') => (&rest[..q], "?[REDACTED]"),
        Some(q) => (&rest[..q], "#[REDACTED]"),
        None => (rest, ""),
    };
    let (authority, path) = match rest.find('/') {
        Some(p) => (&rest[..p], &rest[p..]),
        None => (rest, ""),
    };
    let maybe_mask_host = |h: &str| {
        if mask_ips { mask_ipv4(h) } else { h.to_owned() }
    };
    let host = match authority.rfind('@') {
        Some(at) => format!("[REDACTED]@{}", maybe_mask_host(&authority[at + 1..])),
        None => maybe_mask_host(authority),
    };
    let path = mask_url_path(path);
    format!("{scheme}{host}{path}{suffix}")
}

fn mask_url_path(path: &str) -> String {
    if !path.contains('=') {
        return path.to_owned();
    }
    path.split('/')
        .map(|seg| {
            seg.split('&')
                .map(|part| match part.split_once('=') {
                    Some((key, val))
                        if !val.is_empty()
                            && !val.eq_ignore_ascii_case("[redacted]")
                            && !val.chars().all(|c| c == '*') =>
                    {
                        let lower_key = key.to_ascii_lowercase();
                        if STRONG_MARKERS.iter().any(|m| lower_key.ends_with(m)) {
                            format!("{key}=[REDACTED]")
                        } else {
                            part.to_owned()
                        }
                    }
                    _ => part.to_owned(),
                })
                .collect::<Vec<_>>()
                .join("&")
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// 把文字里形如 `a.b.c.d`（每段 0..=255）的 IPv4 地址替换成 `<ip>`。
fn mask_ipv4(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < chars.len() {
        if let Some(next_idx) = try_mask_ipv4(&chars, index) {
            out.push_str("<ip>");
            index = next_idx;
            continue;
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_secrets_urls_and_home_dir_prefixes() {
        let (scrubbed, truncated) = scrub_text_with_options(
            "api_key=sk-1234567890abcdef https://user:pw@192.168.1.9:8080/v1?token=abc",
            false,
            2000,
            true,
        );
        assert!(!truncated);
        assert!(!scrubbed.contains("sk-1234567890abcdef"));
        assert!(!scrubbed.contains("user:pw"));
        assert!(!scrubbed.contains("token=abc"));
        assert!(
            scrubbed.contains("192.168.1.9"),
            "mask_ips=false 保留本机/局域网 IP 供排障"
        );

        let home_unix =
            redact_home_dir_with("读取 /home/alice/moss/settings.json 失败", "/home/alice");
        assert_eq!(home_unix, "读取 ~/moss/settings.json 失败");

        let home_win = redact_home_dir_with(
            r"读取 C:\Users\demo\AppData\Roaming\moss\settings.json 失败",
            r"C:\Users\demo\",
        );
        assert_eq!(home_win, r"读取 ~\AppData\Roaming\moss\settings.json 失败");

        // 同时设置 HOME 与 USERPROFILE（例如 Windows Git Bash / MSYS）时两者都会被脱敏，长前缀优先
        let both = redact_home_dirs_with(
            r"unix=/c/Users/demo/work win=C:\Users\demo\AppData\moss",
            &[r"/c/Users/demo".to_owned(), r"C:\Users\demo".to_owned()],
        );
        assert_eq!(both, r"unix=~/work win=~\AppData\moss");
    }

    #[test]
    fn unified_corpus_covers_all_strong_markers_auth_urls_path_kv_sk_and_ipv4() {
        for expected in [
            "x-api-access-key",
            "app_key",
            "client_secret",
            "private_key",
            "passwd",
            "x-api-key",
        ] {
            assert!(
                STRONG_MARKERS.contains(&expected),
                "STRONG_MARKERS missing {expected}"
            );
        }
        assert_eq!(STRONG_MARKERS.len(), 17);

        for (i, marker) in STRONG_MARKERS.iter().enumerate() {
            let secret = format!("secval{i}xyz");
            for sample in [
                format!("{marker}={secret}"),
                format!("{marker}: \"{secret}\""),
                format!("{marker} {secret}"),
            ] {
                let out = scrub_diagnostic_text(&sample);
                assert!(
                    !out.contains(&secret),
                    "marker {marker} leaked in {sample} -> {out}"
                );
                assert!(out.contains("[REDACTED]"), "{out}");
                assert_eq!(scrub_diagnostic_text(&out), out, "idempotent: {out}");
            }
        }

        let corpus = [
            "Authorization: Bearer bearer_tok_99",
            "Basic basic_cred_88",
            "https://u1:p1@192.168.10.5:8443/v1?query_secret=qs1",
            "https://example.com/callback#access_token=frag_tok_77",
            "https://example.com/token=path_tok_66/x",
            "https://example.com/v1/api_key=path_key_55&mode=fast/chat",
            "key_inline sk-synth12345 peer=10.20.30.40 ver=2.2.0",
        ]
        .join(" | ");
        let scrubbed = scrub_diagnostic_text(&corpus);
        for leak in [
            "bearer_tok_99",
            "basic_cred_88",
            "u1:p1",
            "192.168.10.5",
            "qs1",
            "frag_tok_77",
            "path_tok_66",
            "path_key_55",
            "sk-synth12345",
            "10.20.30.40",
        ] {
            assert!(!scrubbed.contains(leak), "{leak} leaked in {scrubbed}");
        }
        assert!(
            scrubbed.contains("https://[REDACTED]@<ip>:8443/v1?[REDACTED]"),
            "{scrubbed}"
        );
        assert!(
            scrubbed.contains("https://example.com/callback#[REDACTED]"),
            "{scrubbed}"
        );
        assert!(
            scrubbed.contains("https://example.com/token=[REDACTED]/x"),
            "URL path token=... segment must be masked: {scrubbed}"
        );
        assert!(
            scrubbed.contains("https://example.com/v1/api_key=[REDACTED]&mode=fast/chat"),
            "URL path api_key=... segment must be masked while keeping benign params: {scrubbed}"
        );
        assert!(scrubbed.contains("ver=2.2.0"), "{scrubbed}");
        assert_eq!(scrub_diagnostic_text(&scrubbed), scrubbed);

        // 非敏感 URL 路径段不受影响
        assert_eq!(
            scrub_diagnostic_text("https://example.com/v1/env=prod/tokens_used=5"),
            "https://example.com/v1/env=prod/tokens_used=5"
        );
    }
}
