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
        // Windows 根相对反斜杠路径（至少两级 \a\b，防去除盘符或目录前缀后残留路径尾段）
        if at_boundary
            && i + 1 < chars.len()
            && chars[i] == '\\'
            && (chars[i + 1].is_ascii_alphanumeric() || matches!(chars[i + 1], '.' | '_'))
        {
            let mut end = i + 1;
            let mut sep_count = 1usize;
            while end < chars.len() && !is_path_stop_char(chars[end]) {
                if chars[end] == '\\' {
                    sep_count += 1;
                }
                end += 1;
            }
            if sep_count >= 2 {
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn strip_known_root_paths(input: &str, needle: &str) -> String {
    if needle.is_empty() || !input.contains(needle) {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find(needle) {
        out.push_str(&rest[..pos]);
        let after_root = &rest[pos + needle.len()..];
        let tail_len = after_root
            .find(is_path_stop_char)
            .unwrap_or(after_root.len());
        rest = &after_root[tail_len..];
    }
    out.push_str(rest);
    out
}

pub(super) fn sanitize_clone_failure_text(raw: &str, known_roots: &[PathBuf]) -> String {
    let mut scrubbed =
        moss_voice_providers::scrub_diagnostic_text(&moss_voice::redact::redact_line(raw));
    // 先按已知根目录连同后续路径尾段一并清除（兼容含空格的用户名目录），再兜底扫描剩余任意绝对/根相对路径
    for root in known_roots {
        let native = root.to_string_lossy();
        if !native.is_empty() {
            scrubbed = strip_known_root_paths(&scrubbed, native.as_ref());
            let slash = native.replace('\\', "/");
            scrubbed = strip_known_root_paths(&scrubbed, &slash);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_clone_failure_text_strips_windows_and_root_relative_paths() {
        let win_root = PathBuf::from(r"D:\Work Space\AppData\Local\Temp\.tmp123");
        let raw_win = r#"IndexTTS 加载失败：File "D:\Work Space\AppData\Local\Temp\.tmp123\private_dir\weights.pth", Authorization: Bearer sk-supersecret987654321 CUDA out of memory"#;
        let cleaned_win = sanitize_clone_failure_text(raw_win, &[win_root]);
        assert!(cleaned_win.contains("IndexTTS 加载失败"), "{cleaned_win}");
        assert!(
            !cleaned_win.contains("private_dir")
                && !cleaned_win.contains("weights.pth")
                && !cleaned_win.contains("Work Space")
                && !cleaned_win.contains("sk-supersecret"),
            "Windows 带空格路径与密钥必须彻底清除: {cleaned_win}"
        );

        let raw_bare = r#"IndexTTS 加载失败：File "\private_dir\weights.pth", 无法读取"#;
        let cleaned_bare = sanitize_clone_failure_text(raw_bare, &[]);
        assert!(cleaned_bare.contains("无法读取"), "{cleaned_bare}");
        assert!(
            !cleaned_bare.contains("private_dir") && !cleaned_bare.contains("weights.pth"),
            "无盘符反斜杠路径尾段也必须清除: {cleaned_bare}"
        );

        let raw_dir_only = r#"加载目录 D:\Work Space\AppData\Local\Temp\.tmp123 失败"#;
        let cleaned_dir = sanitize_clone_failure_text(
            raw_dir_only,
            &[PathBuf::from(r"D:\Work Space\AppData\Local\Temp\.tmp123")],
        );
        assert_eq!(cleaned_dir, "加载目录 失败");

        let raw_unknown = r#"加载失败 D:\secret\model.pth 与 \\server\share\a.bin 和 /opt/x/y.pt"#;
        let cleaned_unknown = sanitize_clone_failure_text(raw_unknown, &[]);
        assert!(
            !cleaned_unknown.contains("model.pth")
                && !cleaned_unknown.contains("a.bin")
                && !cleaned_unknown.contains("y.pt"),
            "{cleaned_unknown}"
        );
    }
}
