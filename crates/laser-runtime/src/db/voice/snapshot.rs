use rusqlite::params;

use super::super::{
    RuntimeDb, SchemaError, VOICE_DEVICE_ALLOWED, VOICE_SNAPSHOT_HELLO, VOICE_SNAPSHOT_INFO,
    VOICE_SNAPSHOT_INFO_LIVE, VOICE_SNAPSHOT_LISTEN, VOICE_SNAPSHOT_STATUS,
};

const VOICE_SNAPSHOT_MAX_BYTES: usize = 8 * 1024;

fn storable(json: &str) -> bool {
    (1..=VOICE_SNAPSHOT_MAX_BYTES).contains(&json.len())
}

impl RuntimeDb {
    /// 绑定 OTA 关闭当次授权的宽限期。上报时间独立于正文能否保存，旧授权不能影响重新允许的设备。
    pub fn voice_device_bound_ota(
        &self,
        device_id: &str,
        client_id: &str,
        decided_at: f64,
        body: &str,
        now: f64,
    ) -> Result<bool, SchemaError> {
        let snapshot = storable(body).then_some(body);
        let changed = self.connection.execute(
            "UPDATE voice_devices SET info_at=?1, info_json=COALESCE(?2, info_json)
             WHERE device_id=?3 AND client_id=?4 AND status=?5 AND decided_at=?6",
            params![
                now,
                snapshot,
                device_id,
                client_id,
                VOICE_DEVICE_ALLOWED,
                decided_at
            ],
        )?;
        Ok(changed > 0)
    }

    /// 记录设备快照（schema 14）。未知种类或超长 JSON 返回 `false`，不写库也不报错。
    pub fn voice_device_snapshot(
        &self,
        device_id: &str,
        kind: &str,
        json: &str,
        now: f64,
    ) -> Result<bool, SchemaError> {
        if !storable(json) {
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
}
