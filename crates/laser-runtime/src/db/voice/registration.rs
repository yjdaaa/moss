//! 未认证来访与桌面授权共享数据库中的身份冲突标记。
use super::*;
use rusqlite::{Transaction, TransactionBehavior};

impl RuntimeDb {
    pub const VOICE_DEVICE_IDENTITY_CONFLICT: &'static str = "voice_device_identity_conflict";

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
                // 未认证局域网设备最多保留 64 条 pending 记录，超限淘汰最旧 pending，防止无限膨胀拖慢主库锁。
                const MAX_PENDING_VOICE_DEVICES: i64 = 64;
                tx.execute(
                    "DELETE FROM voice_devices
                     WHERE status = ?1 AND identity_conflict=0
                       AND device_id NOT IN (
                           SELECT device_id FROM voice_devices
                           WHERE status = ?1
                           ORDER BY identity_conflict DESC, last_seen DESC, rowid DESC
                           LIMIT ?2
                       )",
                    params![VOICE_DEVICE_PENDING, MAX_PENDING_VOICE_DEVICES - 1],
                )?;
                // 冲突只能由用户移除或 USB 重绑解除，不能靠新编号挤出队列。
                if tx.query_row(
                    "SELECT count(*) FROM voice_devices WHERE status=?1",
                    [VOICE_DEVICE_PENDING],
                    |row| row.get::<_, i64>(0),
                )? >= MAX_PENDING_VOICE_DEVICES
                {
                    return Err(SchemaError::InvalidRecord(
                        "待处理的设备身份冲突已达上限".into(),
                    ));
                }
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
            "UPDATE voice_devices SET status=?2, decided_at=?3, status_revision=status_revision+1
             WHERE device_id=?1 AND (?2<>?4 OR identity_conflict=0)",
            params![device_id, status, now, VOICE_DEVICE_ALLOWED],
        )? > 0;
        if !found && status == VOICE_DEVICE_ALLOWED && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM voice_devices WHERE device_id=?1 AND identity_conflict=1)",
            [device_id], |row| row.get::<_,bool>(0))? {
            return Err(SchemaError::InvalidRecord(Self::VOICE_DEVICE_IDENTITY_CONFLICT.into()));
        }
        if found && status != VOICE_DEVICE_ALLOWED {
            tx.execute("UPDATE approvals SET status='expired', updated_at=?2 WHERE source='voice' AND session_id=?1 AND status IN ('pending','approved')", params![device_id, now])?;
        }
        tx.commit()?;
        Ok(found)
    }
}
