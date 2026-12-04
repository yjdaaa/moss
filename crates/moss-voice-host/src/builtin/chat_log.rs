//! 对话记录管理（2026-12-04 n213）：后端搜索与翻页、数量与占用、删单条、改保留时长前的预估、清空过程记录。
//!
//! 只经 `voice_asr_corpus_manage`（仅主窗口、`require_private_settings_window`）进入，不新增 Tauri 命令；
//! 不返回本机绝对路径。文字记录存数据库 `voice_chat_logs`，永久保存，只按用户选的保留时长到期删除；
//! 过程记录与录音在同一保留时长下按日期到期（见 `laser_runtime::retention`）。

use laser_runtime::{VoiceChatLogQuery, retention};
use moss_voice::CenterError;
use serde_json::{Value, json};

use super::*;

const DEFAULT_PAGE: usize = 30;
const MAX_QUERY_CHARS: usize = 200;

fn invalid(message: &str) -> CenterError {
    CenterError::new("chat_log_invalid", 400, message)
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
                text: text.to_owned(),
                device_ids,
                before,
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
        }))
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
