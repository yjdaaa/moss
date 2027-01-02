//! 未认证来访与桌面授权共享数据库中的身份冲突标记。
use super::*;
use rusqlite::{Transaction, TransactionBehavior};

const MAX_IDENTITY_CONFLICTS: i64 = 64;

impl RuntimeDb {
    pub const VOICE_DEVICE_IDENTITY_CHANGED: &'static str = "voice_device_identity_changed";
    pub const VOICE_DEVICE_IDENTITY_CONFLICT: &'static str = "voice_device_identity_conflict";

    pub const VOICE_DEVICE_CONFLICT_LIMIT: &'static str = "voice_device_conflict_limit";

    /// 不同客户端不更改绑定或会话，只在待允许阶段记录身份冲突。
    pub fn voice_device_seen(
        &self,
        device_id: &str,
        client_id: &str,
        model: &str,
        firmware_version: &str,
        last_ip: &str,
        now: f64,
    ) -> Result<VoiceDeviceRecord, SchemaError> {
        let tx = Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)?;
        let existing = tx
            .query_row(
                &format!("SELECT {VOICE_DEVICE_COLUMNS} FROM voice_devices WHERE device_id=?1"),
                [device_id],
                voice_device_from_row,
            )
            .optional()?;
        match existing {
            None => {
                // 普通待允许记录和冲突各有 64 个名额，只能淘汰普通待允许记录。
                const MAX_PENDING_VOICE_DEVICES: i64 = 64;
                tx.execute(
                    "DELETE FROM voice_devices
                     WHERE status = ?1 AND identity_conflict=0
                       AND device_id NOT IN (
                           SELECT device_id FROM voice_devices
                           WHERE status = ?1 AND identity_conflict=0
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
            Some(mut record) if record.client_id != client_id => {
                if record.status == VOICE_DEVICE_PENDING
                    && !client_id.trim().is_empty()
                    && !record.identity_conflict
                {
                    // 已撤销的冲突也计入上限。先提交删除，不能因返回错误而回滚到可允许状态。
                    if tx.query_row(
                        "SELECT count(*) FROM voice_devices WHERE identity_conflict=1",
                        [],
                        |row| row.get::<_, i64>(0),
                    )? >= MAX_IDENTITY_CONFLICTS
                    {
                        tx.execute("DELETE FROM voice_devices WHERE device_id=?1 AND status=?2 AND identity_conflict=0",
                            params![device_id,VOICE_DEVICE_PENDING])?;
                        tx.commit()?;
                        return Err(SchemaError::InvalidRecord(
                            Self::VOICE_DEVICE_CONFLICT_LIMIT.into(),
                        ));
                    }
                    tx.execute(
                        "UPDATE voice_devices SET identity_conflict=1 WHERE device_id=?1",
                        [device_id],
                    )?;
                    record.identity_conflict = true;
                }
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

    /// 宿主仅为本次新登记的设备调用。保护标记独立于可淘汰的待允许行。
    pub fn auto_allow_voice_device(
        &self,
        device_id: &str,
        client_id: &str,
        now: f64,
    ) -> Result<bool, SchemaError> {
        Ok(self.connection.execute(
            "UPDATE voice_devices SET status=?3, decided_at=?4, status_revision=status_revision+1
             WHERE device_id=?1 AND client_id=?2 AND status=?5 AND identity_conflict=0
               AND NOT EXISTS (SELECT 1 FROM voice_device_manual_allow WHERE device_id=?1)
               AND (SELECT count(*) FROM voice_devices WHERE identity_conflict=1) < ?6",
            params![
                device_id,
                client_id,
                VOICE_DEVICE_ALLOWED,
                now,
                VOICE_DEVICE_PENDING,
                MAX_IDENTITY_CONFLICTS
            ],
        )? > 0)
    }

    /// 桌面端允许或撤销设备；返回是否找到该设备。
    pub fn set_voice_device_status(
        &self,
        device_id: &str,
        status: &str,
        now: f64,
    ) -> Result<bool, SchemaError> {
        self.set_voice_device_status_checked(device_id, status, now, None)
    }

    pub fn set_voice_device_status_checked(
        &self,
        device_id: &str,
        status: &str,
        now: f64,
        expected_client_id: Option<&str>,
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
            "UPDATE voice_devices SET status=?2, decided_at=?3, status_revision=status_revision+1
             WHERE device_id=?1 AND (?2<>?4 OR (identity_conflict=0 AND (?5 IS NULL OR client_id=?5)))",
            params![device_id, status, now, VOICE_DEVICE_ALLOWED, expected_client_id],
        )? > 0;
        if !found
            && status == VOICE_DEVICE_ALLOWED
            && let Some(conflict) = tx
                .query_row(
                    "SELECT identity_conflict FROM voice_devices WHERE device_id=?1",
                    [device_id],
                    |row| row.get::<_, bool>(0),
                )
                .optional()?
        {
            let code = if conflict {
                Self::VOICE_DEVICE_IDENTITY_CONFLICT
            } else {
                Self::VOICE_DEVICE_IDENTITY_CHANGED
            };
            return Err(SchemaError::InvalidRecord(code.into()));
        }
        if found && status == VOICE_DEVICE_ALLOWED {
            tx.execute(
                "DELETE FROM voice_device_manual_allow WHERE device_id=?1",
                [device_id],
            )?;
        } else if found {
            tx.execute("UPDATE approvals SET status='expired', updated_at=?2 WHERE source='voice' AND session_id=?1 AND status IN ('pending','approved')", params![device_id, now])?;
        }
        tx.commit()?;
        Ok(found)
    }

    /// 移除小智设备记录（n134）：
    /// - 同一事务内先检查当前状态，仅冲突设备可在撤销后移除，重连必须手动允许；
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
        let tx = Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)?;
        let status: Option<(String, bool)> = tx
            .query_row(
                "SELECT status, identity_conflict FROM voice_devices WHERE device_id=?1",
                [device_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((status, conflict)) = status else {
            tx.commit()?;
            return Ok(DeleteVoiceDeviceOutcome::NotFound);
        };
        if conflict {
            tx.execute(
                "INSERT OR IGNORE INTO voice_device_manual_allow(device_id) VALUES(?1)",
                [device_id],
            )?;
        } else if status == VOICE_DEVICE_REVOKED {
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
