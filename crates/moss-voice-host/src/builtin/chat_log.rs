//! 对话记录管理（2026-12-04 n213）：后端搜索与翻页、数量与占用、删单条、改保留时长前的预估、清空过程记录。
//!
//! 列表、统计、删除等经 `voice_asr_corpus_manage`（仅主窗口、`require_private_settings_window`）进入；
//! 导出经桌面命令 `voice_chat_log_export`（同样仅主窗口）：路径由用户在系统“另存为”框里选，页面传不进路径，
//! 内容在 [`export`] 里分页读库、边读边写，不返回本机绝对路径。文字记录存数据库 `voice_chat_logs`，永久保存，
//! 只按用户选的保留时长到期删除；过程记录与录音在同一保留时长下按日期到期（见 `laser_runtime::retention`）。

use std::io::Write;
use std::path::{Path, PathBuf};

use laser_runtime::{VoiceChatLogQuery, retention};
use moss_voice::CenterError;
use serde_json::{Value, json};

use super::*;

mod export;

const DEFAULT_PAGE: usize = 30;
const MAX_QUERY_CHARS: usize = 200;

fn invalid(message: &str) -> CenterError {
    CenterError::new("chat_log_invalid", 400, message)
}

/// 列表与导出共用的搜索条件：搜索词（含长度上限）与按设备名对出的设备号。
fn parse_filter(input: &Value) -> Result<(String, Vec<String>), CenterError> {
    let text = input.get("query").and_then(Value::as_str).unwrap_or("");
    if text.chars().count() > MAX_QUERY_CHARS {
        return Err(invalid("搜索词太长"));
    }
    let device_ids: Vec<String> = input
        .get("device_ids")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Ok((text.to_owned(), device_ids))
}

/// 导出用的精简字段（已脱敏文字与工具调用），不含录音、标注与本机路径。
fn plain_json(row: &laser_runtime::VoiceChatLogRecord) -> Value {
    let tools: Vec<moss_voice_server::DebugToolTrace> =
        serde_json::from_str(&row.tools_json).unwrap_or_default();
    json!({
        "id": row.id,
        "at_ms": row.at_ms,
        "device_id": row.device_id,
        "session_id": row.session_id,
        "turn": row.turn,
        "raw_asr": row.raw_asr,
        "corrected_asr": row.corrected_asr,
        "tools": tools,
        "reply": row.reply,
        "spoken": row.spoken,
        "outcome": row.outcome,
        "simulated": row.simulated,
        "bench_window": row.bench_window,
        "voice_to_voice_ms": row.voice_to_voice_ms,
    })
}

impl BuiltinVoice {
    /// 内存里的实时轮次（补全输入来源、耗时等库里没有的字段）；服务没开时为空。
    fn live_status_view(&self) -> Option<moss_voice_server::ServerStatusView> {
        let guard = self
            .server
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.as_ref().map(|server| server.status())
    }

    pub(super) fn chat_log_action(
        &self,
        action: &str,
        input: &Value,
    ) -> Result<Value, CenterError> {
        match action {
            "chat_log_list" => self.chat_log_list(input),
            "chat_log_stats" => self.chat_log_stats(input),
            "chat_log_delete" => {
                let id = input
                    .get("id")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| invalid("缺少要删除的记录编号"))?;
                let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
                let deleted = db.delete_voice_chat_log(id).map_err(db_failure)?;
                Ok(json!({"deleted": deleted}))
            }
            "chat_log_clear_process_trace" => {
                let Some(trace) = self.host.api_service.process_trace() else {
                    return Err(internal("过程记录不可用"));
                };
                trace
                    .clear()
                    .map_err(|error| internal(format!("清空过程记录失败：{error}")))?;
                self.invalidate_status_probe_cache();
                Ok(json!({"ok": true}))
            }
            _ => Err(invalid("不支持的对话记录操作")),
        }
    }

    /// 搜索 + 游标翻页。`before` 是上一页最后一条的 `{at_ms, id}`；`has_more` 为真时还有更早的记录。
    fn chat_log_list(&self, input: &Value) -> Result<Value, CenterError> {
        let (text, device_ids) = parse_filter(input)?;
        let before = match input.get("before") {
            None | Some(Value::Null) => None,
            Some(cursor) => Some((
                cursor
                    .get("at_ms")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| invalid("翻页位置不正确"))?,
                cursor
                    .get("id")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| invalid("翻页位置不正确"))?,
            )),
        };
        let limit = input
            .get("limit")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(DEFAULT_PAGE)
            .clamp(1, laser_runtime::VOICE_CHAT_LOGS_PAGE_MAX);
        // 多取一条判断是否还有下一页
        let mut rows = {
            let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
            db.search_voice_chat_logs(&VoiceChatLogQuery {
                text,
                device_ids,
                before,
                max_id: None,
                limit: limit + 1,
            })
            .map_err(db_failure)?
        };
        let has_more = rows.len() > limit;
        rows.truncate(limit);
        let next_cursor = rows
            .last()
            .filter(|_| has_more)
            .map(|last| json!({"at_ms": last.at_ms, "id": last.id}));
        // 导出只要文字内容：不补全录音与标注，整库分页导出才不会逐条读磁盘
        let plain = input.get("plain").and_then(Value::as_bool).unwrap_or(false);
        // 补全录音与标注要读磁盘：放在数据库锁之外
        let items: Vec<Value> = if plain {
            rows.iter().map(plain_json).collect()
        } else {
            let view = self.live_status_view();
            self.chat_log_rows_json(rows, view.as_ref())
        };
        Ok(json!({"items": items, "has_more": has_more, "next_cursor": next_cursor}))
    }

    /// 固定导出快照：以导出开始时的最大编号为上界，返回带这个上界的查询与符合条件的总条数。
    /// 之后追加的新记录不会混进来，文件头写的条数与随后分页写入的条数一致。
    fn export_snapshot(
        &self,
        text: String,
        device_ids: Vec<String>,
    ) -> Result<(VoiceChatLogQuery, i64), CenterError> {
        let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
        let max_id = db.max_voice_chat_log_id().map_err(db_failure)?;
        let mut query = VoiceChatLogQuery {
            text,
            device_ids,
            before: None,
            max_id,
            limit: laser_runtime::VOICE_CHAT_LOGS_PAGE_MAX,
        };
        if max_id.is_none() {
            query.max_id = Some(0);
            return Ok((query, 0));
        }
        let count = db.count_voice_chat_logs(&query).map_err(db_failure)?;
        Ok((query, count))
    }

    /// 导出前的预检：符合条件的条数、默认文件名与扩展名。桌面命令据此决定要不要弹“另存为”框
    /// （一条都没有就不弹，也不创建文件）。`input`：`format`（`json` / `markdown`）、`query`、`device_ids`。
    pub fn chat_log_export_plan(&self, input: &Value) -> Result<Value, CenterError> {
        let format = export::Format::parse(input)?;
        let (text, device_ids) = parse_filter(input)?;
        let (_, count) = self.export_snapshot(text, device_ids)?;
        Ok(json!({
            "count": count,
            "file_name": export::default_file_name(format, &chrono::Local::now()),
            "extension": format.extension(),
        }))
    }

    /// 把符合条件的对话记录分页读出、流式写进 `path`（用户在系统“另存为”框里选的位置，扩展名必须是
    /// 对应格式的文字类扩展名）。先写同目录的临时文件，写完才改名到目标，失败时不留半截文件也不动原文件。
    /// 内容与前端 `buildChatLogJson` / `buildChatLogMarkdown` 一致（见 [`export`] 的黄金样本测试）。
    /// 返回 `{saved, file_name, count, bytes}`，不回传完整路径。
    pub fn chat_log_export_to_file(
        &self,
        input: &Value,
        path: &Path,
    ) -> Result<Value, CenterError> {
        self.export_chat_log_to_file(input, path, |_| Ok(()))
    }

    pub(super) fn export_chat_log_to_file(
        &self,
        input: &Value,
        path: &Path,
        mut after_page: impl FnMut(usize) -> std::io::Result<()>,
    ) -> Result<Value, CenterError> {
        let format = export::Format::parse(input)?;
        let target = export::normalize_export_path(path, format)?;
        let (text, device_ids) = parse_filter(input)?;
        let (mut query, count) = self.export_snapshot(text.clone(), device_ids)?;
        if count == 0 {
            return Ok(json!({"saved": false, "count": 0}));
        }
        let labels: std::collections::HashMap<String, String> = {
            let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
            db.voice_devices()
                .map_err(db_failure)?
                .into_iter()
                .filter(|device| !device.name.trim().is_empty())
                .map(|device| {
                    let label = format!("{} ({})", device.name.trim(), device.device_id);
                    (device.device_id, label)
                })
                .collect()
        };
        let label = |id: &str| labels.get(id).cloned().unwrap_or_else(|| id.to_owned());
        let name = target
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("export")
            .to_owned();
        let part = target.with_file_name(format!("{name}.moss-part"));
        let write_failed = |error: std::io::Error| {
            CenterError::new(
                "chat_log_export_failed",
                500,
                format!(
                    "导出没能写入所选位置：可能没有写入权限或磁盘已满，换个文件夹再试（{}）",
                    error.kind()
                ),
            )
        };
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    export::failed("临时导出文件已存在，可能有未完成的导出，请稍后或换个文件名再试")
                } else {
                    write_failed(error)
                }
            })?;
        let result = (|| -> Result<u64, CenterError> {
            let mut writer = export::ExportWriter::start(
                std::io::BufWriter::new(file),
                format,
                chrono::Local,
                &text,
                count as usize,
                chrono::Utc::now().timestamp_millis(),
                &label,
            )
            .map_err(write_failed)?;
            let mut written = 0usize;
            let mut page_index = 0usize;
            loop {
                let rows = {
                    let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
                    db.search_voice_chat_logs(&query).map_err(db_failure)?
                };
                for row in &rows {
                    writer.write_row(row).map_err(write_failed)?;
                }
                written += rows.len();
                page_index += 1;
                after_page(page_index).map_err(write_failed)?;
                match rows.last() {
                    Some(last) if rows.len() >= query.limit => {
                        query.before = Some((last.at_ms, last.id));
                    }
                    _ => break,
                }
            }
            if written != count as usize {
                return Err(export::failed("导出期间有记录被删除，请重新导出一次"));
            }
            let mut out = writer.finish(written).map_err(write_failed)?;
            out.flush().map_err(write_failed)?;
            let file = out
                .into_inner()
                .map_err(|error| write_failed(error.into_error()))?;
            file.sync_all().map_err(write_failed)?;
            let bytes = file.metadata().map_err(write_failed)?.len();
            drop(file);
            std::fs::rename(&part, &target).map_err(write_failed)?;
            Ok(bytes)
        })();
        match result {
            Ok(bytes) => {
                Ok(json!({"saved": true, "file_name": name, "count": count, "bytes": bytes}))
            }
            Err(error) => {
                let _ = std::fs::remove_file(&part);
                Err(error)
            }
        }
    }

    /// 共 N 条、占用、最早日期，加过程记录占用与低磁盘提示；带 `retention_days` 时附上改成这一档会删掉什么。
    fn chat_log_stats(&self, input: &Value) -> Result<Value, CenterError> {
        let preview_days = match input.get("retention_days") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_i64()
                    .filter(|days| retention::ALLOWED_DAYS.contains(days))
                    .ok_or_else(|| invalid("保留时长只能是 永久 / 1 年 / 90 天 / 30 天"))?,
            ),
        };
        let stats = {
            let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
            db.voice_chat_log_stats(None).map_err(db_failure)?
        };
        let trace = self.host.api_service.process_trace();
        let usage = trace
            .map(laser_runtime::ProcessTrace::usage)
            .unwrap_or_default();
        let disk = trace
            .map(laser_runtime::ProcessTrace::disk_status)
            .unwrap_or_default();
        let would_delete = match preview_days {
            Some(days) => Some(self.history_would_delete(days)?),
            None => None,
        };
        // 要遍历全部标注文件，只在调用方明确要（如复制 AI 评测提示词）时才数
        let labels = (input.get("labels").and_then(Value::as_bool) == Some(true))
            .then(|| self.chat_log_label_counts());
        Ok(json!({
            "count": stats.count,
            "approx_bytes": stats.approx_bytes,
            "oldest_at_ms": stats.oldest_at_ms,
            "newest_at_ms": stats.newest_at_ms,
            "retention_days": self.chat_log_retention_days(),
            "trace": {
                "enabled": trace.is_some_and(laser_runtime::ProcessTrace::enabled),
                "bytes": usage.bytes,
                "days": usage.days,
                "low_disk": disk.low,
                "free_bytes": disk.free_bytes,
            },
            "would_delete": would_delete,
            "labels": labels,
        }))
    }

    /// 全部历史里已标注真值（有录音且填了正确文字）与已标记问题的轮数：只列目录、读很小的标注文件，
    /// 不碰录音本体；界面里的最近 30 条切片数不出这个总数。
    fn chat_log_label_counts(&self) -> Value {
        let trace_root = self
            .host
            .api_service
            .process_trace()
            .map(|trace| trace.directory_status().dir)
            .unwrap_or_else(|| {
                self.host
                    .runtime_root
                    .path
                    .join(laser_runtime::process_trace::TRACE_DIR)
            });
        let (labeled, issues) = count_trace_labels(&trace_root, &self.host.runtime_root.path);
        json!({"labeled": labeled, "issues": issues})
    }

    /// 按 `days` 这一档保留时长，将被删掉的对话记录条数 / 占用与过程记录天数 / 占用（`0` 永久恒为 0）。
    fn history_would_delete(&self, days: i64) -> Result<Value, CenterError> {
        let stats = match retention::cutoff_ms_now(days) {
            Some(cutoff) => {
                let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
                db.voice_chat_log_stats(Some(cutoff)).map_err(db_failure)?
            }
            None => laser_runtime::VoiceChatLogStats::default(),
        };
        let usage = self
            .host
            .api_service
            .process_trace()
            .map(|trace| trace.usage_older_than(days))
            .unwrap_or_default();
        Ok(json!({
            "retention_days": days,
            "count": stats.count,
            "approx_bytes": stats.approx_bytes,
            "trace_days": usage.days,
            "trace_bytes": usage.bytes,
        }))
    }

    /// 保存保留时长并立即按新时长清理。会删掉东西而 `confirmed` 不是 `true` 时拒绝（界面已先给用户确认）。
    pub(super) fn apply_chat_log_retention(
        &self,
        days: i64,
        confirmed: bool,
    ) -> Result<(), CenterError> {
        if !retention::ALLOWED_DAYS.contains(&days) {
            return Err(CenterError::new(
                "voice_settings_invalid",
                400,
                "保留时长只能是 永久 / 1 年 / 90 天 / 30 天",
            ));
        }
        let would = self.history_would_delete(days)?;
        let logs = would["count"].as_i64().unwrap_or(0);
        let trace_days = would["trace_days"].as_u64().unwrap_or(0);
        if (logs > 0 || trace_days > 0) && !confirmed {
            return Err(CenterError::new(
                "history_delete_unconfirmed",
                409,
                format!(
                    "按这个保留时长会删除 {logs} 条对话记录和 {trace_days} 天的过程记录与录音，请先确认"
                ),
            ));
        }
        laser_runtime::settings_store::update(&self.settings_file(), |root| {
            root.insert(retention::KEY.into(), Value::from(days));
            Ok(())
        })
        .map_err(|msg| CenterError::new("voice_settings_write_failed", 500, msg))?;
        if let Some(trace) = self.host.api_service.process_trace() {
            trace.invalidate();
            trace.sweep();
        }
        if let Some(cutoff) = retention::cutoff_ms_now(days) {
            let db = self.host.db.lock().map_err(|_| internal("数据库锁失败"))?;
            db.prune_voice_chat_logs_before(cutoff)
                .map_err(db_failure)?;
        }
        self.invalidate_status_probe_cache();
        Ok(())
    }
}

/// 遍历 `<记录根>/<日期>/voice-files/*.label.json`（跳过软链与重解析点）：数“同目录有对应录音且填了正确文字”的标注，
/// 以及带问题标记的标注。读不了的目录与文件当作没有。
fn count_trace_labels(trace_root: &Path, runtime_root: &Path) -> (u64, u64) {
    use super::bench_recordings::is_link_or_reparse;
    let plain_dir = |path: &Path| {
        std::fs::symlink_metadata(path)
            .is_ok_and(|meta| meta.is_dir() && !is_link_or_reparse(&meta))
    };
    let (mut labeled, mut issues) = (0u64, 0u64);
    let Ok(days) = std::fs::read_dir(trace_root) else {
        return (0, 0);
    };
    for day in days.flatten() {
        let day_path = day.path();
        let is_date = day.file_name().to_str().is_some_and(|name| {
            name.len() == 10 && name.bytes().all(|b| b.is_ascii_digit() || b == b'-')
        });
        let files_dir: PathBuf = day_path.join("voice-files");
        if !is_date || !plain_dir(&day_path) || !plain_dir(&files_dir) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&files_dir) else {
            continue;
        };
        let names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        let wav_stems: Vec<&str> = names
            .iter()
            .filter_map(|name| name.strip_suffix(".wav"))
            .collect();
        for name in &names {
            let Some(label_stem) = name.strip_suffix(".label.json") else {
                continue;
            };
            let Some(label) = super::asr_corpus::read_label_json_safe(
                trace_root,
                runtime_root,
                &files_dir.join(name),
            ) else {
                continue;
            };
            if label.get("issue").is_some_and(Value::is_object) {
                issues += 1;
            }
            let has_text = label
                .get("reference_text")
                .and_then(Value::as_str)
                .is_some_and(|text| !text.trim().is_empty());
            let suffix = format!("-{label_stem}");
            let has_audio = wav_stems
                .iter()
                .any(|stem| *stem == label_stem || stem.ends_with(&suffix));
            if has_text && has_audio {
                labeled += 1;
            }
        }
    }
    (labeled, issues)
}
