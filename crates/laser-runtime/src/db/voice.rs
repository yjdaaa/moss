//! 内置语音：设备登记与快照、声纹、语音记忆、对话记录、固件交付记录。

use rusqlite::{OptionalExtension, params};

use super::{
    RuntimeDb, SchemaError, VOICE_CHAT_LOGS_PAGE_MAX, VOICE_CHAT_LOGS_PRUNE_INTERVAL_MS,
    VOICE_DEVICE_ALLOWED, VOICE_DEVICE_PENDING, VOICE_DEVICE_REVOKED, VOICE_SNAPSHOT_HELLO,
    VOICE_SNAPSHOT_INFO, VOICE_SNAPSHOT_INFO_LIVE, VOICE_SNAPSHOT_LISTEN, VOICE_SNAPSHOT_STATUS,
    VoiceChatLogQuery, VoiceChatLogRecord, VoiceChatLogStats, VoiceDeviceRecord,
    VoiceFirmwareDeliveryRecord, VoiceMemoryRecord, VoiceSpeakerRecord, VoiceSpeakerTemplate,
};

const VOICE_CHAT_LOG_COLUMNS: &str = "id, at_ms, device_id, session_id, turn, raw_asr, corrected_asr, reply, spoken,
                    tools_json, outcome, truncated, tools_dropped, simulated, bench_window, voice_to_voice_ms,
                    audio_expected";

fn voice_chat_log_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<VoiceChatLogRecord> {
    Ok(VoiceChatLogRecord {
        id: row.get(0)?,
        at_ms: row.get(1)?,
        device_id: row.get(2)?,
        session_id: row.get(3)?,
        turn: row.get(4)?,
        raw_asr: row.get(5)?,
        corrected_asr: row.get(6)?,
        reply: row.get(7)?,
        spoken: row.get(8)?,
        tools_json: row.get(9)?,
        outcome: row.get(10)?,
        truncated: row.get::<_, i64>(11)? != 0,
        tools_dropped: row.get(12)?,
        simulated: row.get::<_, i64>(13)? != 0,
        bench_window: row.get::<_, i64>(14)? != 0,
        voice_to_voice_ms: row
            .get::<_, Option<i64>>(15)?
            .and_then(|v| u64::try_from(v).ok()),
        audio_expected: row.get::<_, Option<i64>>(16)?.map(|v| v != 0),
    })
}

/// 每行固定开销估算（行头、索引项、整型列），用于“占用”显示。
const VOICE_CHAT_LOG_ROW_OVERHEAD_BYTES: i64 = 160;

/// 搜索、翻页与计数共用的 `WHERE` 子句与参数（搜索词与设备是“或”，再与 `before` 游标“且”）。
fn chat_log_where(query: &VoiceChatLogQuery) -> (String, Vec<rusqlite::types::Value>) {
    use rusqlite::types::Value as Sql;
    let mut clauses: Vec<String> = Vec::new();
    let mut args: Vec<Sql> = Vec::new();
    if let Some((at_ms, id)) = query.before {
        clauses.push("(at_ms < ? OR (at_ms = ? AND id < ?))".into());
        args.extend([Sql::Integer(at_ms), Sql::Integer(at_ms), Sql::Integer(id)]);
    }
    if let Some(max_id) = query.max_id {
        clauses.push("id <= ?".into());
        args.push(Sql::Integer(max_id));
    }
    let text = query.text.trim();
    let device_ids: Vec<&String> = query.device_ids.iter().take(64).collect();
    if !text.is_empty() || !device_ids.is_empty() {
        let mut any: Vec<String> = Vec::new();
        if !text.is_empty() {
            let pattern = like_pattern(text);
            for column in [
                "raw_asr",
                "corrected_asr",
                "reply",
                "spoken",
                "device_id",
                "tools_json",
            ] {
                any.push(format!("{column} LIKE ? ESCAPE '\\'"));
                args.push(Sql::Text(pattern.clone()));
            }
        }
        if !device_ids.is_empty() {
            any.push(format!(
                "device_id IN ({})",
                vec!["?"; device_ids.len()].join(",")
            ));
            args.extend(device_ids.into_iter().map(|id| Sql::Text(id.clone())));
        }
        clauses.push(format!("({})", any.join(" OR ")));
    }
    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    (where_sql, args)
}

/// LIKE 通配符转义（`\` 作转义符），搜索词里的 `%`、`_` 按字面匹配。
fn like_pattern(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('%');
    for ch in text.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('%');
    out
}

const VOICE_SNAPSHOT_MAX_BYTES: usize = 8 * 1024;

/// `RuntimeDb::delete_voice_device` 的执行结果（n134）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteVoiceDeviceOutcome {
    Deleted,
    NotFound,
    Revoked,
}

const VOICE_DEVICE_COLUMNS: &str = "device_id, client_id, status, name, model, firmware_version, last_ip, first_seen, last_seen, decided_at, info_json, info_at, hello_json, hello_at, status_json, status_at, listen_json, listen_at, status_revision";

fn voice_device_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<VoiceDeviceRecord> {
    Ok(VoiceDeviceRecord {
        device_id: row.get(0)?,
        client_id: row.get(1)?,
        status: row.get(2)?,
        name: row.get(3)?,
        model: row.get(4)?,
        firmware_version: row.get(5)?,
        last_ip: row.get(6)?,
        first_seen: row.get(7)?,
        last_seen: row.get(8)?,
        decided_at: row.get(9)?,
        info_json: row.get(10)?,
        info_at: row.get(11)?,
        hello_json: row.get(12)?,
        hello_at: row.get(13)?,
        status_json: row.get(14)?,
        status_at: row.get(15)?,
        listen_json: row.get(16)?,
        listen_at: row.get(17)?,
        status_revision: row.get(18)?,
    })
}

impl RuntimeDb {
    /// NV17 durable download journal. Startup recovery never treats an
    /// interrupted transfer as safely retryable or installed.
    pub fn recover_firmware_downloads(&self, now: f64) -> Result<usize, SchemaError> {
        let changed = self.connection.execute(
            "UPDATE voice_firmware_delivery SET download_status='unknown',revision=revision+1,updated_at=?1 WHERE download_status='downloading'",
            params![now],
        )?;
        Ok(changed)
    }

    /// Private desktop diagnostic only. A finished download is never a flash claim.
    pub fn list_firmware_deliveries(
        &self,
    ) -> Result<Vec<VoiceFirmwareDeliveryRecord>, SchemaError> {
        let mut statement=self.connection.prepare("SELECT delivery_id,device_id,artifact_sha256,download_status,device_report_status,revision,updated_at,firmware_version,expires_at FROM voice_firmware_delivery ORDER BY updated_at DESC,delivery_id LIMIT 200")?;
        let rows = statement.query_map([], |r| {
            Ok(VoiceFirmwareDeliveryRecord {
                delivery_id: r.get(0)?,
                device_id: r.get(1)?,
                artifact_sha256: r.get(2)?,
                download_status: r.get(3)?,
                device_report_status: r.get(4)?,
                revision: r.get(5)?,
                updated_at: r.get(6)?,
                firmware_version: r.get(7)?,
                expires_at: r.get(8)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// NV17 fail-closed conditional transition: callers cannot use completion
    /// of a download to assert that firmware was flashed. The device report
    /// must be separately authenticated by the upper layer.
    pub fn update_firmware_download_if_revision(
        &self,
        delivery_id: &str,
        expected_revision: i64,
        next: &str,
        now: f64,
    ) -> Result<bool, SchemaError> {
        if delivery_id.is_empty() || expected_revision < 0 || !now.is_finite() {
            return Err(SchemaError::InvalidRecord("固件记录或版本无效".into()));
        }
        let predecessor = match next {
            "downloading" => "pending",
            "downloaded" | "unknown" => "downloading",
            _ => return Err(SchemaError::InvalidRecord("不允许的下载状态迁移".into())),
        };
        Ok(self.connection.execute(
            "UPDATE voice_firmware_delivery SET download_status=?1, revision=revision+1, updated_at=?2 \
             WHERE delivery_id=?3 AND revision=?4 AND download_status=?5 AND device_report_status='not_reported'",
            params![next, now, delivery_id, expected_revision, predecessor],
        )? == 1)
    }

    /// NV16 internal enrollment from three independently extracted clips.
    /// IDs come from the host, never an LLM or a device's identity claim.
    pub fn enroll_voice_speaker(
        &self,
        id: &str,
        name: &str,
        model_id: &str,
        clips: &[Vec<f32>],
        now: f64,
    ) -> Result<VoiceSpeakerRecord, SchemaError> {
        let invalid = || SchemaError::InvalidRecord("声纹登记数据无效".into());
        if id.is_empty()
            || id.len() > 64
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || name.trim() != name
            || name.is_empty()
            || name.chars().count() > 64
            || name.chars().any(char::is_control)
            || model_id != "campplus_sv_zh_cn_16k_common"
            || clips.len() != 3
            || !now.is_finite()
        {
            return Err(invalid());
        }
        let normalize = |v: &[f32]| -> Result<Vec<f32>, SchemaError> {
            if v.len() != 192 || v.iter().any(|n| !n.is_finite()) {
                return Err(invalid());
            }
            let norm = v.iter().map(|n| f64::from(*n).powi(2)).sum::<f64>().sqrt();
            if !norm.is_finite() || norm <= 1e-8 {
                return Err(invalid());
            }
            Ok(v.iter().map(|n| (f64::from(*n) / norm) as f32).collect())
        };
        let vectors = clips
            .iter()
            .map(|v| normalize(v))
            .collect::<Result<Vec<_>, _>>()?;
        for i in 0..3 {
            for j in i + 1..3 {
                if vectors[i]
                    .iter()
                    .zip(&vectors[j])
                    .map(|(a, b)| a * b)
                    .sum::<f32>()
                    < 0.70
                {
                    return Err(invalid());
                }
            }
        }
        let mean = (0..192)
            .map(|i| vectors.iter().map(|v| v[i]).sum::<f32>() / 3.)
            .collect::<Vec<_>>();
        let embedding = normalize(&mean)?
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>();
        let tx = self.connection.unchecked_transaction()?;
        let (count, duplicate): (i64, i64) = tx.query_row(
            "SELECT count(*),coalesce(sum(name=?1),0) FROM voice_speakers",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if count >= 64 || duplicate > 0 {
            return Err(invalid());
        }
        tx.execute("INSERT INTO voice_speakers(id,name,model_id,dimension,embedding,revision,created_at) VALUES(?1,?2,?3,192,?4,1,?5)",params![id,name,model_id,embedding,now])?;
        tx.execute("INSERT INTO voice_person_memory(speaker_id,summary,revision,updated_at) VALUES(?1,'',0,?2)",params![id,now])?;
        tx.commit()?;
        Ok(VoiceSpeakerRecord {
            id: id.into(),
            name: name.into(),
            model_id: model_id.into(),
            dimension: 192,
            revision: 1,
            created_at: now,
        })
    }

    pub fn list_voice_speakers(&self) -> Result<Vec<VoiceSpeakerRecord>, SchemaError> {
        let mut statement=self.connection.prepare("SELECT id,name,model_id,dimension,revision,created_at FROM voice_speakers ORDER BY created_at,id LIMIT 64")?;
        let rows = statement.query_map([], |r| {
            Ok(VoiceSpeakerRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                model_id: r.get(2)?,
                dimension: r.get(3)?,
                revision: r.get(4)?,
                created_at: r.get(5)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn native_voice_speaker_templates(&self) -> Result<Vec<VoiceSpeakerTemplate>, SchemaError> {
        let mut statement=self.connection.prepare("SELECT id,revision,embedding FROM voice_speakers WHERE model_id='campplus_sv_zh_cn_16k_common' AND dimension=192 ORDER BY id LIMIT 65")?;
        let rows = statement.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Vec<u8>>(2)?,
            ))
        })?;
        let mut result = Vec::new();
        for row in rows {
            let (id, revision, bytes) = row?;
            if bytes.len() != 768
                || revision < 1
                || id.is_empty()
                || id.len() > 64
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                return Err(SchemaError::InvalidRecord("声纹记录损坏".into()));
            }
            let embedding = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|v| f32::from_le_bytes(*v))
                .collect::<Vec<_>>();
            let norm = embedding.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>();
            if !norm.is_finite() || norm <= 1e-16 || embedding.iter().any(|v| !v.is_finite()) {
                return Err(SchemaError::InvalidRecord("声纹向量损坏".into()));
            }
            result.push(VoiceSpeakerTemplate {
                id,
                revision,
                embedding,
            });
        }
        if result.len() > 64 {
            return Err(SchemaError::InvalidRecord("声纹库超过限额".into()));
        }
        Ok(result)
    }

    /// NV16 internal-only person memory storage. This API accepts a server-
    /// validated speaker ID, never a model-supplied identity claim.
    pub fn voice_person_summary(
        &self,
        speaker_id: &str,
    ) -> Result<Option<(String, i64)>, SchemaError> {
        self.connection.query_row(
            "SELECT m.summary,m.revision FROM voice_person_memory m JOIN voice_speakers s ON s.id=m.speaker_id WHERE s.id=?1",
            [speaker_id], |r| Ok((r.get(0)?,r.get(1)?)),
        ).optional().map_err(Into::into)
    }

    pub fn update_voice_person_summary_if_revision(
        &self,
        speaker_id: &str,
        expected_revision: i64,
        summary: &str,
        now: f64,
    ) -> Result<bool, SchemaError> {
        if speaker_id.is_empty()
            || expected_revision < 0
            || !now.is_finite()
            || summary.chars().count() > 1500
            || summary.chars().any(char::is_control)
        {
            return Err(SchemaError::InvalidRecord("个人摘要或版本无效".into()));
        }
        // Do not create an identity/memory row on reads or failed writes.
        Ok(self.connection.execute(
            "UPDATE voice_person_memory SET summary=?3, revision=revision+1, updated_at=?4 \
             WHERE speaker_id=?1 AND revision=?2 AND EXISTS(SELECT 1 FROM voice_speakers WHERE id=?1)",
            params![speaker_id, expected_revision, summary, now],
        )? == 1)
    }

    /// Explicit internal delete removes the entire identity and its personal
    /// summary in the same transaction, even when FK enforcement is disabled.
    pub fn delete_voice_speaker_if_revision(
        &self,
        speaker_id: &str,
        expected_revision: i64,
    ) -> Result<bool, SchemaError> {
        if speaker_id.is_empty() || expected_revision < 1 {
            return Err(SchemaError::InvalidRecord("说话人版本无效".into()));
        }
        let tx = self.connection.unchecked_transaction()?;
        let removed = tx.execute(
            "DELETE FROM voice_speakers WHERE id=?1 AND revision=?2",
            params![speaker_id, expected_revision],
        )? == 1;
        if removed {
            tx.execute(
                "DELETE FROM voice_person_memory WHERE speaker_id=?1",
                [speaker_id],
            )?;
        }
        tx.commit()?;
        Ok(removed)
    }

    /// 首次开启记忆时创建空摘要；重复调用不覆盖已有内容或 revision。
    pub fn ensure_voice_memory(
        &self,
        device_id: &str,
        now: f64,
    ) -> Result<VoiceMemoryRecord, SchemaError> {
        self.connection.execute(
            "INSERT OR IGNORE INTO voice_memory(device_id,summary,revision,updated_at) VALUES(?1,'',0,?2)",
            params![device_id, now],
        )?;
        self.voice_memory(device_id)?
            .ok_or_else(|| SchemaError::InvalidRecord("记忆行创建失败".into()))
    }

    /// 不存在时返回 None；不能因为一次后台读就替设备悄悄开启记忆。
    pub fn voice_memory(&self, device_id: &str) -> Result<Option<VoiceMemoryRecord>, SchemaError> {
        self.connection
            .query_row(
                "SELECT device_id,summary,revision,updated_at FROM voice_memory WHERE device_id=?1",
                params![device_id],
                |row| {
                    Ok(VoiceMemoryRecord {
                        device_id: row.get(0)?,
                        summary: row.get(1)?,
                        revision: row.get(2)?,
                        updated_at: row.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    /// 所有记忆只读列表，不含原会话。
    pub fn voice_memories(&self) -> Result<Vec<VoiceMemoryRecord>, SchemaError> {
        let mut query = self.connection.prepare("SELECT device_id,summary,revision,updated_at FROM voice_memory ORDER BY updated_at DESC")?;
        let rows = query.query_map([], |row| {
            Ok(VoiceMemoryRecord {
                device_id: row.get(0)?,
                summary: row.get(1)?,
                revision: row.get(2)?,
                updated_at: row.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// 用于后台总结和用户编辑/清空：只有旧 revision 一致才改变内容。
    /// 返回 None 说明用户或另一会话已编辑，调用方不能无条件重试覆盖。
    pub fn update_voice_memory_if_revision(
        &self,
        device_id: &str,
        expected_revision: i64,
        summary: &str,
        now: f64,
    ) -> Result<Option<VoiceMemoryRecord>, SchemaError> {
        if summary.chars().count() > 1500 {
            return Err(SchemaError::InvalidRecord("语音记忆最多 1500 字符".into()));
        }
        let count = self.connection.execute(
            "UPDATE voice_memory SET summary=?3,revision=revision+1,updated_at=?4 WHERE device_id=?1 AND revision=?2",
            params![device_id, expected_revision, summary, now],
        )?;
        if count == 0 {
            return Ok(None);
        }
        self.voice_memory(device_id)
    }

    /// n81 追加一条已脱敏的语音对话记录。不按条数删旧记录（n213）；到期清理见 [`Self::prune_voice_chat_logs_if_due`]。
    pub fn append_voice_chat_log(&self, entry: &VoiceChatLogRecord) -> Result<i64, SchemaError> {
        let now = (entry.at_ms as f64) / 1000.0;
        let v2v_db: Option<i64> = entry
            .voice_to_voice_ms
            .map(|ms| i64::try_from(ms).unwrap_or(i64::MAX));
        let audio_expected_db: Option<i64> = entry.audio_expected.map(i64::from);
        self.connection.execute(
            "INSERT INTO voice_chat_logs(
               at_ms, device_id, session_id, turn, raw_asr, corrected_asr, reply, spoken,
               tools_json, outcome, truncated, tools_dropped, simulated, bench_window, voice_to_voice_ms,
               audio_expected, created_at, updated_at
             ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?17)",
            params![
                entry.at_ms,
                entry.device_id,
                entry.session_id,
                entry.turn,
                entry.raw_asr,
                entry.corrected_asr,
                entry.reply,
                entry.spoken,
                entry.tools_json,
                entry.outcome,
                i64::from(entry.truncated),
                entry.tools_dropped,
                i64::from(entry.simulated),
                i64::from(entry.bench_window),
                v2v_db,
                audio_expected_db,
                now,
            ],
        )?;
        Ok(self.connection.last_insert_rowid())
    }

    /// n81 按时间倒序读取最近的语音对话记录（只给受信任主窗口显示）；一次最多 [`VOICE_CHAT_LOGS_PAGE_MAX`] 条。
    pub fn list_voice_chat_logs(
        &self,
        limit: usize,
    ) -> Result<Vec<VoiceChatLogRecord>, SchemaError> {
        self.search_voice_chat_logs(&VoiceChatLogQuery {
            limit: limit.clamp(1, VOICE_CHAT_LOGS_PAGE_MAX),
            ..VoiceChatLogQuery::default()
        })
    }

    /// n213 后端搜索与翻页（`limit` 最多 [`VOICE_CHAT_LOGS_PAGE_MAX`] + 1，多的 1 条供判断是否还有下一页）：按 `(at_ms, id)` 倒序，`before` 给上一页最后一条即为下一页；
    /// 搜索词做不分大小写的包含匹配（SQLite 的 `LIKE` 对 ASCII 不分大小写，中文按字面）。
    pub fn search_voice_chat_logs(
        &self,
        query: &VoiceChatLogQuery,
    ) -> Result<Vec<VoiceChatLogRecord>, SchemaError> {
        use rusqlite::types::Value as Sql;
        // 比一页多留 1 条余量：调用方多取一条来判断“还有没有下一页”
        let limit = query.limit.clamp(1, VOICE_CHAT_LOGS_PAGE_MAX + 1) as i64;
        let (where_sql, mut args) = chat_log_where(query);
        args.push(Sql::Integer(limit));
        let sql = format!(
            "SELECT {VOICE_CHAT_LOG_COLUMNS} FROM voice_chat_logs {where_sql}
             ORDER BY at_ms DESC, id DESC LIMIT ?"
        );
        let mut stmt = self.connection.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args), voice_chat_log_from_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// 与 [`Self::search_voice_chat_logs`] 同一组条件（搜索词、设备、`before` 游标）下共有多少条，忽略 `limit`；
    /// 导出前先数一遍，导出文件头里的条数才与随后分页写入的条数一致。
    pub fn count_voice_chat_logs(&self, query: &VoiceChatLogQuery) -> Result<i64, SchemaError> {
        let (where_sql, args) = chat_log_where(query);
        self.connection
            .query_row(
                &format!("SELECT COUNT(*) FROM voice_chat_logs {where_sql}"),
                rusqlite::params_from_iter(args),
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    /// 当前对话记录的最大编号（空表为 `None`），供导出快照固定上界；直接取 `MAX(id)`，不受墙钟回拨后 `at_ms` 变小影响。
    pub fn max_voice_chat_log_id(&self) -> Result<Option<i64>, SchemaError> {
        self.connection
            .query_row("SELECT MAX(id) FROM voice_chat_logs", [], |row| row.get(0))
            .map_err(Into::into)
    }

    /// n213 对话记录条数、占用估算与最早 / 最新时间；`before_ms` 给出时只统计 `at_ms` 小于它的记录
    /// （改短保留时长前，用来告诉用户将删除多少条）。
    pub fn voice_chat_log_stats(
        &self,
        before_ms: Option<i64>,
    ) -> Result<VoiceChatLogStats, SchemaError> {
        let (count, bytes, oldest, newest) = self.connection.query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(octet_length(raw_asr) + octet_length(corrected_asr)
                        + octet_length(reply) + octet_length(spoken)
                        + octet_length(tools_json) + octet_length(outcome)
                        + octet_length(device_id) + octet_length(session_id)), 0),
                    MIN(at_ms), MAX(at_ms)
             FROM voice_chat_logs WHERE (?1 IS NULL OR at_ms < ?1)",
            params![before_ms],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                ))
            },
        )?;
        Ok(VoiceChatLogStats {
            count,
            approx_bytes: bytes
                .saturating_add(count.saturating_mul(VOICE_CHAT_LOG_ROW_OVERHEAD_BYTES)),
            oldest_at_ms: oldest,
            newest_at_ms: newest,
        })
    }

    /// n213 删除一条对话记录；返回是否真的删了。
    pub fn delete_voice_chat_log(&self, id: i64) -> Result<bool, SchemaError> {
        let count = self
            .connection
            .execute("DELETE FROM voice_chat_logs WHERE id = ?1", params![id])?;
        Ok(count > 0)
    }

    /// n213 删除 `at_ms` 早于 `cutoff_ms` 的对话记录（保留时长到期清理）。
    pub fn prune_voice_chat_logs_before(&self, cutoff_ms: i64) -> Result<usize, SchemaError> {
        self.connection
            .execute(
                "DELETE FROM voice_chat_logs WHERE at_ms < ?1",
                params![cutoff_ms],
            )
            .map_err(Into::into)
    }

    /// n213 追加记录后顺带检查到期：同一进程内最多每小时清理一次；永久（`cutoff_ms` 为 `None`）什么也不做。
    /// 返回删掉的条数，没到检查时间返回 0。
    pub fn prune_voice_chat_logs_if_due(
        &self,
        now_ms: i64,
        cutoff_ms: Option<i64>,
    ) -> Result<usize, SchemaError> {
        use std::sync::atomic::Ordering;
        let Some(cutoff_ms) = cutoff_ms else {
            return Ok(0);
        };
        let last = self.chat_log_pruned_at_ms.load(Ordering::Acquire);
        if last != 0 && now_ms.saturating_sub(last) < VOICE_CHAT_LOGS_PRUNE_INTERVAL_MS {
            return Ok(0);
        }
        self.chat_log_pruned_at_ms.store(now_ms, Ordering::Release);
        self.prune_voice_chat_logs_before(cutoff_ms)
    }

    /// n81 清空全部语音对话记录。
    pub fn clear_voice_chat_logs(&self) -> Result<usize, SchemaError> {
        self.connection
            .execute("DELETE FROM voice_chat_logs", [])
            .map_err(Into::into)
    }

    /// 记录一次设备来访（OTA 或 WebSocket）。新设备登记为待允许（未认证待允许最多 64 条，超限淘汰最旧）；
    /// **`client_id` 与已登记的不同**时原样返回已有记录、不做任何修改：不替换绑定、不把已允许设备降级
    /// （防止伪造 MAC 把在线合法设备踢下线），由 OTA 按 `bound` 拒绝签发 token / MQTT。
    pub fn voice_device_seen(
        &self,
        device_id: &str,
        client_id: &str,
        model: &str,
        firmware_version: &str,
        last_ip: &str,
        now: f64,
    ) -> Result<VoiceDeviceRecord, SchemaError> {
        let tx = self.connection.unchecked_transaction()?;
        let existing = tx
            .query_row(
                &format!("SELECT {VOICE_DEVICE_COLUMNS} FROM voice_devices WHERE device_id=?1"),
                [device_id],
                voice_device_from_row,
            )
            .optional()?;
        match existing {
            None => {
                // 未认证局域网设备最多保留 64 条 pending 记录，超限淘汰最旧 pending，防止无限膨胀拖慢主库锁。
                const MAX_PENDING_VOICE_DEVICES: i64 = 64;
                tx.execute(
                    "DELETE FROM voice_devices
                     WHERE status = ?1
                       AND device_id NOT IN (
                           SELECT device_id FROM voice_devices
                           WHERE status = ?1
                           ORDER BY last_seen DESC, rowid DESC
                           LIMIT ?2
                       )",
                    params![VOICE_DEVICE_PENDING, MAX_PENDING_VOICE_DEVICES - 1],
                )?;
                tx.execute(
                    "INSERT INTO voice_devices(device_id, client_id, status, model, firmware_version, last_ip, first_seen, last_seen, status_revision)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, 1)",
                    params![device_id, client_id, VOICE_DEVICE_PENDING, model, firmware_version, last_ip, now],
                )?;
            }
            // 同名 Device-Id 的未认证来访不能替换已绑定的 Client-Id，
            // 更不能把已允许设备降级并撤销其正在执行的合法会话。
            Some(record) if record.client_id != client_id => {
                tx.commit()?;
                return Ok(record);
            }
            Some(record) => {
                let keep =
                    |new: &str, old: String| if new.is_empty() { old } else { new.to_owned() };
                tx.execute(
                    "UPDATE voice_devices SET client_id=?2, status=?3, model=?4, firmware_version=?5, last_ip=?6, last_seen=?7
                     WHERE device_id=?1",
                    params![
                        device_id,
                        client_id,
                        record.status,
                        keep(model, record.model),
                        keep(firmware_version, record.firmware_version),
                        keep(last_ip, record.last_ip),
                        now
                    ],
                )?;
            }
        }
        tx.execute("UPDATE approvals SET status='expired', updated_at=?2 WHERE source='voice' AND session_id=?1 AND status IN ('pending','approved') AND EXISTS (SELECT 1 FROM voice_devices WHERE device_id=?1 AND status<>'allowed')", params![device_id, now])?;
        let record = tx.query_row(
            &format!("SELECT {VOICE_DEVICE_COLUMNS} FROM voice_devices WHERE device_id=?1"),
            [device_id],
            voice_device_from_row,
        )?;
        tx.commit()?;
        Ok(record)
    }

    /// 物理 USB 配网后按芯片 MAC 重绑 `client_id` 并设为已允许，同时保留原本已知的板型（仅在空 `model` 时填芯片名）。
    /// 若设备在库中已为 `revoked`，且未勾 `unrevoke` 或库中 `status_revision` 与起始绑定修订 `expected_revision` 不一致，
    /// 事务内拒绝覆盖最新撤销状态，作废残留审批并返回 `Ok(None)`。
    pub fn bind_usb_voice_device(
        &self,
        device_id: &str,
        client_id: &str,
        fallback_model: &str,
        expected_revision: Option<i64>,
        unrevoke: bool,
        now: f64,
    ) -> Result<Option<VoiceDeviceRecord>, SchemaError> {
        if device_id.trim().is_empty() || client_id.trim().is_empty() {
            return Err(SchemaError::InvalidRecord(
                "设备 MAC 与 Client-Id 不能为空".into(),
            ));
        }
        let tx = self.connection.unchecked_transaction()?;
        let existing = tx
            .query_row(
                &format!("SELECT {VOICE_DEVICE_COLUMNS} FROM voice_devices WHERE device_id=?1"),
                [device_id],
                voice_device_from_row,
            )
            .optional()?;
        match existing {
            None => {
                if expected_revision.is_some() {
                    tx.commit()?;
                    return Ok(None);
                }
                tx.execute(
                    "INSERT INTO voice_devices(device_id, client_id, status, model, firmware_version, last_ip, first_seen, last_seen, decided_at, status_revision)
                     VALUES(?1, ?2, ?3, ?4, '', '', ?5, ?5, ?5, 1)",
                    params![
                        device_id,
                        client_id,
                        VOICE_DEVICE_ALLOWED,
                        fallback_model,
                        now
                    ],
                )?;
            }
            Some(record) => {
                if record.status == VOICE_DEVICE_REVOKED
                    && (!unrevoke || expected_revision != Some(record.status_revision))
                {
                    tx.execute(
                        "UPDATE approvals SET status='expired', updated_at=?2
                         WHERE source='voice' AND session_id=?1 AND status IN ('pending','approved')",
                        params![device_id, now],
                    )?;
                    tx.commit()?;
                    return Ok(None);
                }
                let rebinding = record.client_id != client_id;
                let next_model = if record.model.trim().is_empty() {
                    fallback_model.to_owned()
                } else {
                    record.model
                };
                let decided_at = if record.status == VOICE_DEVICE_ALLOWED && !rebinding {
                    record.decided_at.unwrap_or(now)
                } else {
                    now
                };
                let next_revision = if record.status != VOICE_DEVICE_ALLOWED || rebinding {
                    record.status_revision + 1
                } else {
                    record.status_revision
                };
                tx.execute(
                    "UPDATE voice_devices SET client_id=?2, status=?3, model=?4, last_seen=?5, decided_at=?6, status_revision=?7
                     WHERE device_id=?1",
                    params![
                        device_id,
                        client_id,
                        VOICE_DEVICE_ALLOWED,
                        next_model,
                        now,
                        decided_at,
                        next_revision
                    ],
                )?;
                if rebinding {
                    tx.execute(
                        "UPDATE approvals SET status='expired', updated_at=?2
                         WHERE source='voice' AND session_id=?1 AND status IN ('pending','approved')",
                        params![device_id, now],
                    )?;
                }
            }
        }
        let record = tx.query_row(
            &format!("SELECT {VOICE_DEVICE_COLUMNS} FROM voice_devices WHERE device_id=?1"),
            [device_id],
            voice_device_from_row,
        )?;
        tx.commit()?;
        Ok(Some(record))
    }

    /// 记录设备快照（schema 14）。未知种类或超长 JSON 返回 `false`，不写库也不报错。
    pub fn voice_device_snapshot(
        &self,
        device_id: &str,
        kind: &str,
        json: &str,
        now: f64,
    ) -> Result<bool, SchemaError> {
        if json.is_empty() || json.len() > VOICE_SNAPSHOT_MAX_BYTES {
            return Ok(false);
        }
        if kind == VOICE_SNAPSHOT_INFO_LIVE {
            let changed = self.connection.execute(
                "UPDATE voice_devices SET info_json=?2 WHERE device_id=?1",
                params![device_id, json],
            )?;
            return Ok(changed > 0);
        }
        let (column, at) = match kind {
            VOICE_SNAPSHOT_INFO => ("info_json", "info_at"),
            VOICE_SNAPSHOT_HELLO => ("hello_json", "hello_at"),
            VOICE_SNAPSHOT_STATUS => ("status_json", "status_at"),
            VOICE_SNAPSHOT_LISTEN => ("listen_json", "listen_at"),
            _ => return Ok(false),
        };
        let changed = self.connection.execute(
            &format!("UPDATE voice_devices SET {column}=?2, {at}=?3 WHERE device_id=?1"),
            params![device_id, json, now],
        )?;
        Ok(changed > 0)
    }

    pub fn voice_device(&self, device_id: &str) -> Result<Option<VoiceDeviceRecord>, SchemaError> {
        Ok(self
            .connection
            .query_row(
                &format!("SELECT {VOICE_DEVICE_COLUMNS} FROM voice_devices WHERE device_id=?1"),
                [device_id],
                voice_device_from_row,
            )
            .optional()?)
    }

    /// 全部登记设备，最近来访的在前。
    pub fn voice_devices(&self) -> Result<Vec<VoiceDeviceRecord>, SchemaError> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT {VOICE_DEVICE_COLUMNS} FROM voice_devices ORDER BY last_seen DESC"
        ))?;
        let rows = statement.query_map([], voice_device_from_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// 桌面端允许或撤销设备；返回是否找到该设备。
    pub fn set_voice_device_status(
        &self,
        device_id: &str,
        status: &str,
        now: f64,
    ) -> Result<bool, SchemaError> {
        if ![
            VOICE_DEVICE_PENDING,
            VOICE_DEVICE_ALLOWED,
            VOICE_DEVICE_REVOKED,
        ]
        .contains(&status)
        {
            return Err(SchemaError::InvalidRecord(format!(
                "未知的设备状态: {status}"
            )));
        }
        let tx = self.connection.unchecked_transaction()?;
        let found = tx.execute(
            "UPDATE voice_devices SET status=?2, decided_at=?3, status_revision=status_revision+1 WHERE device_id=?1",
            params![device_id, status, now],
        )? > 0;
        if found && status != VOICE_DEVICE_ALLOWED {
            tx.execute("UPDATE approvals SET status='expired', updated_at=?2 WHERE source='voice' AND session_id=?1 AND status IN ('pending','approved')", params![device_id, now])?;
        }
        tx.commit()?;
        Ok(found)
    }

    /// 修改设备显示名（最长 32 字）。
    pub fn rename_voice_device(&self, device_id: &str, name: &str) -> Result<bool, SchemaError> {
        let name: String = name.trim().chars().take(32).collect();
        Ok(self.connection.execute(
            "UPDATE voice_devices SET name=?2 WHERE device_id=?1",
            params![device_id, name],
        )? > 0)
    }

    /// 移除已允许或待允许的小智设备记录（n134）：
    /// - 同一事务内先检查当前状态，`revoked` 设备禁止移除（防止删库绕过撤销拦截）；
    /// - 作废该设备尚未消费的语音审批（与撤销一致）；
    /// - 清理仅针对该设备的待推送固件记录并作废未上报的下载令牌；
    /// - 删除 `voice_devices` 行（含同行 `info/hello/status/listen` 快照），保留对话记录、长期记忆与声纹资料。
    pub fn delete_voice_device(
        &self,
        device_id: &str,
        now: f64,
    ) -> Result<DeleteVoiceDeviceOutcome, SchemaError> {
        if !now.is_finite() {
            return Err(SchemaError::InvalidRecord("移除设备时间戳无效".into()));
        }
        let tx = self.connection.unchecked_transaction()?;
        let status: Option<String> = tx
            .query_row(
                "SELECT status FROM voice_devices WHERE device_id=?1",
                [device_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(status) = status else {
            tx.commit()?;
            return Ok(DeleteVoiceDeviceOutcome::NotFound);
        };
        if status == VOICE_DEVICE_REVOKED {
            tx.commit()?;
            return Ok(DeleteVoiceDeviceOutcome::Revoked);
        }
        tx.execute(
            "UPDATE approvals SET status='expired', updated_at=?2 WHERE source='voice' AND session_id=?1 AND status IN ('pending','approved')",
            params![device_id, now],
        )?;
        tx.execute(
            "DELETE FROM voice_firmware_delivery WHERE device_id=?1 AND download_status='pending' AND device_report_status='not_reported'",
            [device_id],
        )?;
        tx.execute(
            "UPDATE voice_firmware_delivery SET token=NULL, expires_at=?2, revision=revision+1, updated_at=?2 WHERE device_id=?1 AND device_report_status='not_reported' AND token IS NOT NULL",
            params![device_id, now],
        )?;
        tx.execute("DELETE FROM voice_devices WHERE device_id=?1", [device_id])?;
        tx.commit()?;
        Ok(DeleteVoiceDeviceOutcome::Deleted)
    }
}
