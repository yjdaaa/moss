//! 对话记录导出的流式写入（2026-12-05）：桌面端由后端分页读库、边读边写文件，不在界面进程里拼整份内容。
//!
//! 输出必须与前端 `voiceState/chatLogHistory.js` 的 `buildChatLogJson` / `buildChatLogMarkdown`
//! 逐字节一致（浏览器模式仍走前端那两个函数）。两边共用黄金样本 `tests/golden/chat_log_export/`：
//! 前端测试断言前端函数产出等于样本，这里的测试断言流式写入产出等于同一份样本，改任一边的格式都会失败。
//!
//! 写入目标只接受调用方（Tauri 命令）传入的、由用户在系统“另存为”框里选定的路径，页面传不进路径。

use std::fmt::Display;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use chrono::TimeZone;
use laser_runtime::VoiceChatLogRecord;
use moss_voice::CenterError;
use moss_voice_server::DebugToolTrace;
use serde::Serialize;
use serde_json::Value;

/// 导出格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    Json,
    Markdown,
}

impl Format {
    pub(super) fn parse(input: &Value) -> Result<Self, CenterError> {
        match input.get("format").and_then(Value::as_str) {
            Some("json") => Ok(Self::Json),
            Some("markdown") => Ok(Self::Markdown),
            _ => Err(failed("导出格式只能是 json 或 markdown")),
        }
    }

    /// 默认扩展名（也是“另存为”框的过滤项）。
    pub(super) fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Markdown => "md",
        }
    }

    /// 允许保存成的扩展名：不让页面诱导写出可执行文件之类。
    fn allowed_extensions(self) -> &'static [&'static str] {
        match self {
            Self::Json => &["json"],
            Self::Markdown => &["md", "markdown"],
        }
    }
}

pub(super) fn failed(message: impl Into<String>) -> CenterError {
    CenterError::new("chat_log_export_failed", 400, message)
}

/// 默认文件名 `moss-chat-log-20261204-101500.json`（与前端 `chatLogExportFilename` 同格式）。
pub(super) fn default_file_name<Tz: TimeZone>(format: Format, now: &chrono::DateTime<Tz>) -> String
where
    Tz::Offset: Display,
{
    format!(
        "moss-chat-log-{}.{}",
        now.format("%Y%m%d-%H%M%S"),
        format.extension()
    )
}

/// 校验并补全用户选的保存路径：没写扩展名补默认扩展名（补完后若同名文件已存在则拒绝覆盖），写了就必须在白名单内。
pub(super) fn normalize_export_path(path: &Path, format: Format) -> Result<PathBuf, CenterError> {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return Err(failed("保存位置不正确"));
    };
    if name.is_empty() || path.is_dir() {
        return Err(failed("保存位置不正确"));
    }
    match path.extension().and_then(|ext| ext.to_str()) {
        None => {
            let file_name = format!("{name}.{}", format.extension());
            let target = path.with_file_name(&file_name);
            if std::fs::symlink_metadata(&target).is_ok() {
                return Err(failed(format!(
                    "同名文件 {file_name} 已存在，请换个名字或在保存框里写上扩展名确认覆盖"
                )));
            }
            Ok(target)
        }
        Some(ext)
            if format
                .allowed_extensions()
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed)) =>
        {
            Ok(path.to_path_buf())
        }
        Some(ext) => Err(failed(format!(
            "导出文件只能保存为 .{}，不能是 .{ext}",
            format.allowed_extensions().join(" / .")
        ))),
    }
}

/// JavaScript `String.prototype.trim` 认的空白（与 Rust 的 `char::is_whitespace` 在 U+0085 与 U+FEFF 上不同）。
fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{9}' | '\u{a}' | '\u{b}' | '\u{c}' | '\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

/// 毫秒时间戳 → `YYYY-MM-DD HH:mm:ss`；无效（非正数或超范围）返回空串，与前端 `formatLocalDateTime` 一致。
fn format_date_time<Tz: TimeZone>(tz: &Tz, ms: i64) -> String
where
    Tz::Offset: Display,
{
    if ms <= 0 {
        return String::new();
    }
    tz.timestamp_millis_opt(ms)
        .single()
        .map(|at| at.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

/// JSON 里一条记录；字段顺序即输出顺序（与前端 `recordForExport` 一致，不用 `Value` 以免键序随构建特性变化）。
#[derive(Serialize)]
struct ExportRecord<'a> {
    at: String,
    at_ms: i64,
    device_id: &'a str,
    session_id: &'a str,
    turn: i64,
    raw_asr: &'a str,
    corrected_asr: &'a str,
    tools: &'a [DebugToolTrace],
    reply: &'a str,
    spoken: &'a str,
    outcome: &'a str,
    simulated: bool,
    bench_window: bool,
    voice_to_voice_ms: Option<u64>,
}

/// 流式写入器：先 [`ExportWriter::start`] 写文件头（条数要事先数好），逐条 [`ExportWriter::write_row`]，最后 [`ExportWriter::finish`]。
pub(super) struct ExportWriter<'a, W: Write, Tz: TimeZone>
where
    Tz::Offset: Display,
{
    out: Sink<W>,
    format: Format,
    tz: Tz,
    device_label: &'a dyn Fn(&str) -> String,
    written: usize,
}

/// JSON 原样写；Markdown 要对整份内容做 `trimEnd`，所以把尾部空白压住，等后面还有正文再放出。
enum Sink<W: Write> {
    Plain(W),
    TrimEnd { inner: W, held: String },
}

impl<W: Write> Sink<W> {
    fn push(&mut self, text: &str) -> io::Result<()> {
        match self {
            Self::Plain(out) => out.write_all(text.as_bytes()),
            Self::TrimEnd { inner, held } => {
                let body = text.trim_end_matches(is_js_whitespace);
                if body.is_empty() {
                    held.push_str(text);
                    return Ok(());
                }
                inner.write_all(held.as_bytes())?;
                inner.write_all(body.as_bytes())?;
                *held = text[body.len()..].to_owned();
                Ok(())
            }
        }
    }

    fn into_inner(self) -> W {
        match self {
            Self::Plain(out) => out,
            Self::TrimEnd { inner, .. } => inner,
        }
    }
}

impl<'a, W: Write, Tz: TimeZone> ExportWriter<'a, W, Tz>
where
    Tz::Offset: Display,
{
    /// `count` 是文件头里写的总条数，必须等于随后写入的条数（[`ExportWriter::finish`] 会核对）。
    pub(super) fn start(
        out: W,
        format: Format,
        tz: Tz,
        query: &str,
        count: usize,
        exported_at_ms: i64,
        device_label: &'a dyn Fn(&str) -> String,
    ) -> io::Result<Self> {
        let exported_at = format_date_time(&tz, exported_at_ms);
        let mut writer = Self {
            out: match format {
                Format::Json => Sink::Plain(out),
                Format::Markdown => Sink::TrimEnd {
                    inner: out,
                    held: String::new(),
                },
            },
            format,
            tz,
            device_label,
            written: 0,
        };
        match format {
            Format::Json => {
                let filter = if query.is_empty() {
                    "null".to_owned()
                } else {
                    json_string(query)
                };
                writer.out.push(&format!(
                    "{{\n  \"app\": \"MOSS\",\n  \"kind\": \"voice_chat_logs\",\n  \"exported_at\": {},\n  \"filter\": {filter},\n  \"count\": {count},\n  \"records\": ",
                    json_string(&exported_at)
                ))?;
                // 空数组与前端 `JSON.stringify` 一样写成 `[]`
                writer.out.push(if count == 0 { "[]" } else { "[" })?;
            }
            Format::Markdown => {
                let search = if query.is_empty() {
                    String::new()
                } else {
                    format!(" · 搜索：{query}")
                };
                writer.out.push(&format!(
                    "# MOSS 语音对话记录\n\n导出时间：{exported_at} · 共 {count} 条{search}\n\n"
                ))?;
            }
        }
        Ok(writer)
    }

    pub(super) fn write_row(&mut self, row: &VoiceChatLogRecord) -> io::Result<()> {
        let tools: Vec<DebugToolTrace> = serde_json::from_str(&row.tools_json).unwrap_or_default();
        match self.format {
            Format::Json => {
                let record = ExportRecord {
                    at: format_date_time(&self.tz, row.at_ms),
                    at_ms: row.at_ms,
                    device_id: &row.device_id,
                    session_id: &row.session_id,
                    turn: row.turn,
                    raw_asr: &row.raw_asr,
                    corrected_asr: &row.corrected_asr,
                    tools: &tools,
                    reply: &row.reply,
                    spoken: &row.spoken,
                    outcome: &row.outcome,
                    simulated: row.simulated,
                    bench_window: row.bench_window,
                    voice_to_voice_ms: row.voice_to_voice_ms,
                };
                let pretty = serde_json::to_string_pretty(&record).map_err(io::Error::other)?;
                // 记录嵌在 `records` 数组里，整体缩进 4 格；JSON 字符串里的换行都已转义，按行缩进安全
                let indented = pretty
                    .lines()
                    .map(|line| format!("    {line}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let separator = if self.written == 0 { "\n" } else { ",\n" };
                self.out.push(&format!("{separator}{indented}"))?;
            }
            Format::Markdown => {
                let section = self.markdown_section(row, &tools);
                self.out.push(&section)?;
            }
        }
        self.written += 1;
        Ok(())
    }

    fn markdown_section(&self, row: &VoiceChatLogRecord, tools: &[DebugToolTrace]) -> String {
        let time = format_date_time(&self.tz, row.at_ms);
        let turn = format!("第 {} 轮", row.turn);
        let device = if row.device_id.is_empty() {
            String::new()
        } else {
            (self.device_label)(&row.device_id)
        };
        let head = [time, turn, device]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let corrected = if !row.corrected_asr.is_empty() && row.corrected_asr != row.raw_asr {
            row.corrected_asr.as_str()
        } else {
            ""
        };
        let spoken = if !row.spoken.is_empty() && !row.reply.is_empty() && row.spoken != row.reply {
            row.spoken.as_str()
        } else {
            ""
        };
        let mut lines = vec![
            md_line("你说", non_empty_or(&row.raw_asr, "—")),
            md_line("纠偏后", corrected),
        ];
        for tool in tools {
            let arguments = non_empty_or(&tool.arguments, "{}");
            let result = non_empty_or(&tool.result, "—");
            lines.push(md_line(
                "工具调用",
                &format!("{}({arguments}) → {result}", tool.name),
            ));
        }
        lines.push(md_line("MOSS 回复", &row.reply));
        lines.push(md_line("屏幕已播", spoken));
        lines.push(md_line("结果", &row.outcome));
        let mut section = format!("## {head}\n\n");
        for line in lines.into_iter().flatten() {
            section.push_str(&line);
            section.push('\n');
        }
        section.push('\n');
        section
    }

    /// 收尾：核对条数，补上结尾换行（Markdown 先去掉尾部空白再补一个换行，与前端一致）。
    pub(super) fn finish(mut self, expected: usize) -> io::Result<W> {
        if self.written != expected {
            return Err(io::Error::other(format!(
                "写入 {} 条与文件头的 {expected} 条不一致",
                self.written
            )));
        }
        if self.format == Format::Json {
            if self.written > 0 {
                self.out.push("\n  ]")?;
            }
            self.out.push("\n}")?;
        }
        // Markdown 压住的尾部空白在这里直接丢掉，正文最后只补一个换行
        let markdown = self.format == Format::Markdown;
        let mut out = self.out.into_inner();
        if markdown {
            out.write_all(b"\n")?;
        }
        out.flush()?;
        Ok(out)
    }
}

fn json_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into())
}

fn non_empty_or<'a>(text: &'a str, fallback: &'a str) -> &'a str {
    if text.is_empty() { fallback } else { text }
}

/// 一行 `- **标签**：内容`；内容去掉首尾空白，换行后缩进两格接续，空内容不输出（与前端 `mdLine` 一致）。
fn md_line(label: &str, text: &str) -> Option<String> {
    let flat = js_trim(text);
    if flat.is_empty() {
        return None;
    }
    // 一遍扫完：`\r\n` 与 `\n` 都换成“两个空格 + 换行 + 两格缩进”（与前端 `/\r?\n/g` 一致，替换出来的换行不再二次处理）
    let mut body = String::with_capacity(flat.len());
    let mut chars = flat.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' if chars.peek() == Some(&'\n') => {
                chars.next();
                body.push_str("  \n  ");
            }
            '\n' => body.push_str("  \n  "),
            other => body.push(other),
        }
    }
    Some(format!("- **{label}**：{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    const ROWS: &str = include_str!("../../../../../tests/golden/chat_log_export/rows.json");
    const EXPECTED_ALL_JSON: &str =
        include_str!("../../../../../tests/golden/chat_log_export/expected-all.json");
    const EXPECTED_ALL_MD: &str =
        include_str!("../../../../../tests/golden/chat_log_export/expected-all.md");
    const EXPECTED_QUERY_JSON: &str =
        include_str!("../../../../../tests/golden/chat_log_export/expected-query.json");
    const EXPECTED_QUERY_MD: &str =
        include_str!("../../../../../tests/golden/chat_log_export/expected-query.md");
    const EXPECTED_EMPTY_JSON: &str =
        include_str!("../../../../../tests/golden/chat_log_export/expected-empty.json");

    struct Golden {
        rows: Vec<VoiceChatLogRecord>,
        labels: serde_json::Map<String, Value>,
        exported_at_ms: i64,
        query: String,
    }

    fn golden() -> Golden {
        let root: Value = serde_json::from_str(ROWS).unwrap();
        let rows = root["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| VoiceChatLogRecord {
                id: row["id"].as_i64().unwrap(),
                at_ms: row["at_ms"].as_i64().unwrap(),
                device_id: row["device_id"].as_str().unwrap().into(),
                session_id: row["session_id"].as_str().unwrap().into(),
                turn: row["turn"].as_i64().unwrap(),
                raw_asr: row["raw_asr"].as_str().unwrap().into(),
                corrected_asr: row["corrected_asr"].as_str().unwrap().into(),
                reply: row["reply"].as_str().unwrap().into(),
                spoken: row["spoken"].as_str().unwrap().into(),
                tools_json: serde_json::to_string(&row["tools"]).unwrap(),
                outcome: row["outcome"].as_str().unwrap().into(),
                simulated: row["simulated"].as_bool().unwrap(),
                bench_window: row["bench_window"].as_bool().unwrap(),
                voice_to_voice_ms: row["voice_to_voice_ms"].as_u64(),
                ..VoiceChatLogRecord::default()
            })
            .collect();
        Golden {
            rows,
            labels: root["device_labels"].as_object().unwrap().clone(),
            exported_at_ms: root["exported_at_ms"].as_i64().unwrap(),
            query: root["query"].as_str().unwrap().into(),
        }
    }

    fn render(golden: &Golden, format: Format, query: &str, rows: &[VoiceChatLogRecord]) -> String {
        let label = |id: &str| {
            golden
                .labels
                .get(id)
                .and_then(Value::as_str)
                .unwrap_or(id)
                .to_owned()
        };
        let mut writer = ExportWriter::start(
            Vec::new(),
            format,
            Utc,
            query,
            rows.len(),
            golden.exported_at_ms,
            &label,
        )
        .unwrap();
        for row in rows {
            writer.write_row(row).unwrap();
        }
        String::from_utf8(writer.finish(rows.len()).unwrap()).unwrap()
    }

    /// 与前端 `frontend/tests/chatLogExportGolden.test.mjs` 共用同一份样本：两边都等于样本，才算输出一致。
    #[test]
    fn streamed_json_and_markdown_match_the_frontend_golden_files_byte_for_byte() {
        let golden = golden();
        assert_eq!(
            render(&golden, Format::Json, "", &golden.rows),
            EXPECTED_ALL_JSON
        );
        assert_eq!(
            render(&golden, Format::Markdown, "", &golden.rows),
            EXPECTED_ALL_MD
        );
        assert_eq!(
            render(&golden, Format::Json, &golden.query, &golden.rows),
            EXPECTED_QUERY_JSON
        );
        assert_eq!(
            render(&golden, Format::Markdown, &golden.query, &golden.rows),
            EXPECTED_QUERY_MD
        );
        assert_eq!(
            render(&golden, Format::Json, "", &[]),
            EXPECTED_EMPTY_JSON,
            "空列表写成 `records: []`"
        );
    }

    #[test]
    fn streamed_json_is_valid_json_with_the_same_shape_as_the_frontend() {
        let golden = golden();
        let text = render(&golden, Format::Json, &golden.query, &golden.rows);
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["kind"], "voice_chat_logs");
        assert_eq!(parsed["count"], golden.rows.len());
        assert_eq!(
            parsed["records"].as_array().unwrap().len(),
            golden.rows.len()
        );
        assert_eq!(parsed["filter"], golden.query.as_str());
        assert!(!text.ends_with('\n'), "JSON 与前端一样没有结尾换行");
    }

    #[test]
    fn finish_refuses_when_the_row_count_differs_from_the_header() {
        let golden = golden();
        let label = |id: &str| id.to_owned();
        let mut writer = ExportWriter::start(
            Vec::new(),
            Format::Json,
            Utc,
            "",
            golden.rows.len() + 1,
            golden.exported_at_ms,
            &label,
        )
        .unwrap();
        for row in &golden.rows {
            writer.write_row(row).unwrap();
        }
        assert!(writer.finish(golden.rows.len() + 1).is_err());
    }

    #[test]
    fn markdown_trims_trailing_whitespace_like_the_frontend_and_keeps_one_newline() {
        let golden = golden();
        let text = render(&golden, Format::Markdown, "", &golden.rows[..1]);
        assert!(text.ends_with('\n') && !text.ends_with("\n\n"), "{text:?}");
        assert!(!text.trim_end_matches('\n').ends_with(char::is_whitespace));
    }

    #[test]
    fn default_name_and_path_rules_only_allow_the_matching_text_extensions() {
        let at = Utc.with_ymd_and_hms(2026, 12, 4, 10, 15, 0).unwrap();
        assert_eq!(
            default_file_name(Format::Json, &at),
            "moss-chat-log-20261204-101500.json"
        );
        assert_eq!(
            default_file_name(Format::Markdown, &at),
            "moss-chat-log-20261204-101500.md"
        );
        let dir = tempfile::tempdir().unwrap();
        let ok = |name: &str, format| normalize_export_path(&dir.path().join(name), format);
        assert_eq!(
            ok("a.json", Format::Json).unwrap(),
            dir.path().join("a.json")
        );
        assert_eq!(
            ok("a.JSON", Format::Json).unwrap(),
            dir.path().join("a.JSON")
        );
        assert_eq!(
            ok("a", Format::Json).unwrap(),
            dir.path().join("a.json"),
            "没写扩展名就补默认的"
        );
        assert_eq!(
            ok("a.md", Format::Markdown).unwrap(),
            dir.path().join("a.md")
        );
        assert_eq!(
            ok("a.markdown", Format::Markdown).unwrap(),
            dir.path().join("a.markdown")
        );
        for bad in ["a.exe", "a.bat", "a.json.exe", "a.ps1"] {
            assert!(ok(bad, Format::Json).is_err(), "{bad}");
        }
        assert!(
            ok("a.json", Format::Markdown).is_err(),
            "格式与扩展名要对得上"
        );
        assert!(
            normalize_export_path(dir.path(), Format::Json).is_err(),
            "目录不能当文件"
        );

        // H4：无后缀补默认扩展名后若同名文件（或符号链接）已存在，必须报错拒绝覆盖且不含本机完整路径
        std::fs::write(dir.path().join("exists.json"), b"keep").unwrap();
        let err = ok("exists", Format::Json).unwrap_err();
        assert!(err.message.contains("exists.json"), "{}", err.message);
        assert!(
            !err.message.contains(&dir.path().display().to_string()),
            "错误信息不含完整路径：{}",
            err.message
        );
        assert_eq!(
            ok("exists.json", Format::Json).unwrap(),
            dir.path().join("exists.json"),
            "用户在保存框明确选了带扩展名的文件时允许覆盖"
        );
        std::fs::write(dir.path().join("note.md"), b"keep-md").unwrap();
        assert!(ok("note", Format::Markdown).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(
                dir.path().join("missing-target"),
                dir.path().join("dangling.json"),
            )
            .unwrap();
            assert!(
                ok("dangling", Format::Json).is_err(),
                "悬空符号链接已占用同名扩展路径时也拒绝"
            );
        }
    }

    #[test]
    fn js_whitespace_matches_javascript_trim() {
        assert_eq!(js_trim("\u{feff}\u{3000} 你好 \u{a0}\n"), "你好");
        assert_eq!(js_trim("\u{85}x"), "\u{85}x", "U+0085 在 JS 里不是空白");
    }
}
