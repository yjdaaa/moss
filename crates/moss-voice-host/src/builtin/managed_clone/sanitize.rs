use super::*;

pub(super) fn is_path_stop_char(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '"' | '\''
                | ')'
                | ']'
                | '}'
                | '>'
                | ','
                | ';'
                | '，'
                | '。'
                | '；'
                | '：'
                | '）'
                | '】'
                | '」'
        )
}

pub(super) fn strip_filesystem_paths(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < chars.len() {
        let prev = if i == 0 { None } else { Some(chars[i - 1]) };
        let at_boundary = prev.is_none_or(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '(' | '[' | '{' | '"' | '\'' | '=' | ':' | '：' | '，' | ','
                )
        });
        // Windows 盘符路径（如 C:\... 或 D:/...）
        if at_boundary
            && i + 2 < chars.len()
            && chars[i].is_ascii_alphabetic()
            && chars[i + 1] == ':'
            && matches!(chars[i + 2], '\\' | '/')
        {
            i += 3;
            while i < chars.len() && !is_path_stop_char(chars[i]) {
                i += 1;
            }
            continue;
        }
        // UNC 路径 \\server\share...
        if at_boundary && i + 2 < chars.len() && chars[i] == '\\' && chars[i + 1] == '\\' {
            i += 2;
            while i < chars.len() && !is_path_stop_char(chars[i]) {
                i += 1;
            }
            continue;
        }
        // Unix 绝对路径（至少两级 /a/b，不误伤单斜杠）
        if at_boundary
            && i + 1 < chars.len()
            && chars[i] == '/'
            && (chars[i + 1].is_ascii_alphanumeric() || matches!(chars[i + 1], '.' | '_'))
        {
            let mut end = i + 1;
            let mut slash_count = 1usize;
            while end < chars.len() && !is_path_stop_char(chars[end]) {
                if chars[end] == '/' {
                    slash_count += 1;
                }
                end += 1;
            }
            if slash_count >= 2 {
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

pub(super) fn sanitize_clone_failure_text(raw: &str, known_roots: &[PathBuf]) -> String {
    let mut scrubbed =
        moss_voice_providers::scrub_diagnostic_text(&moss_voice::redact::redact_line(raw));
    for root in known_roots {
        let native = root.to_string_lossy();
        if !native.is_empty() {
            scrubbed = scrubbed.replace(native.as_ref(), "");
            let slash = native.replace('\\', "/");
            scrubbed = scrubbed.replace(&slash, "");
        }
    }
    scrubbed = strip_filesystem_paths(&scrubbed);
    scrubbed = scrubbed
        .replace("File \"\",", "")
        .replace("File \"\"", "")
        .replace("File '',", "")
        .replace("File ''", "");
    let collapsed = scrubbed.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed
        .trim()
        .trim_end_matches([':', '：', ',', '，', ';', '；'])
        .trim();
    let lower = trimmed.to_ascii_lowercase();
    let has_cjk = trimmed
        .chars()
        .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
    let normalized = if trimmed.is_empty() {
        "本机克隆进程启动失败，请重新试听或查看诊断记录".to_owned()
    } else if !has_cjk {
        if lower.contains("out of memory") || lower.contains("cuda error") {
            "显存或内存不足，请关闭占用显存的程序后重试".to_owned()
        } else {
            "本机克隆进程启动失败，请重新试听或查看诊断记录".to_owned()
        }
    } else if (lower.contains("out of memory") || lower.contains("cuda error"))
        && !trimmed.contains("显存")
        && !trimmed.contains("内存")
    {
        format!("{trimmed}（显存或内存不足）")
    } else {
        trimmed.to_owned()
    };
    normalized.chars().take(200).collect()
}
