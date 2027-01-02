use super::{RuntimeDb, SchemaError};
use rusqlite::params;

pub(super) fn migrate(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS unresolved_stops(
 run_id TEXT PRIMARY KEY NOT NULL,job_id TEXT NOT NULL,mode TEXT NOT NULL,target TEXT NOT NULL,
 connection TEXT NOT NULL,stop_pending INTEGER NOT NULL,air_pending INTEGER NOT NULL,started_at INTEGER NOT NULL);
 INSERT INTO schema_version(version,applied_at) VALUES(33,unixepoch());")
}

#[derive(Clone, Debug)]
pub struct UnresolvedStop {
    pub run_id: String,
    pub job_id: String,
    pub mode: String,
    pub target: String,
    pub connection: String,
    pub stop_pending: bool,
    pub air_pending: bool,
    pub started_at: u64,
}
impl RuntimeDb {
    /// 这一次提交用 FULL，并打开 fullfsync（macOS 上 FULL 只调 fsync）。
    /// 写入已经成功时，恢复选项失败只记日志：行已经在库里，再返回失败会让调用方拒绝启动，留下没人认的行。
    pub fn begin_stop(&self, r: &UnresolvedStop) -> Result<(), SchemaError> {
        let c = &self.connection;
        let old_sync: i64 = c.pragma_query_value(None, "synchronous", |row| row.get(0))?;
        let old_full: i64 = c.pragma_query_value(None, "fullfsync", |row| row.get(0))?;
        let written = (|| {
            c.pragma_update(None, "synchronous", "FULL")?;
            c.pragma_update(None, "fullfsync", "ON")?;
            self.write_stop(r, true, r.air_pending, "")
        })();
        let full_err = c.pragma_update(None, "fullfsync", old_full).err();
        let sync_err = c.pragma_update(None, "synchronous", old_sync).err();
        if full_err.is_some() || sync_err.is_some() {
            crate::app_log::warn(
                "laser",
                format!("恢复停机落盘选项失败：fullfsync={full_err:?} synchronous={sync_err:?}"),
            );
        }
        written
    }

    /// 获得写连接后再取两位最新值，迟到 EOF 可以重建仅气泵行。
    pub fn sync_stop(&self, r: &UnresolvedStop, stop: bool, air: bool) -> Result<(), SchemaError> {
        if !stop && !air {
            self.connection
                .execute("DELETE FROM unresolved_stops WHERE run_id=?1", [&r.run_id])?;
            return Ok(());
        }
        self.write_stop(r,stop,air,"ON CONFLICT(run_id) DO UPDATE SET stop_pending=excluded.stop_pending,air_pending=excluded.air_pending")
    }
    fn write_stop(
        &self,
        r: &UnresolvedStop,
        stop: bool,
        air: bool,
        conflict: &str,
    ) -> Result<(), SchemaError> {
        self.connection.execute(&format!("INSERT INTO unresolved_stops(run_id,job_id,mode,target,connection,stop_pending,air_pending,started_at)
 VALUES(?1,?2,?3,?4,?5,?6,?7,?8) {conflict}"),params![r.run_id,r.job_id,r.mode,r.target,r.connection,stop,air,r.started_at])?;
        Ok(())
    }

    pub fn unresolved_stops(&self) -> Result<Vec<UnresolvedStop>, SchemaError> {
        let mut stmt=self.connection.prepare("SELECT run_id,job_id,mode,target,connection,stop_pending,air_pending,started_at FROM unresolved_stops ORDER BY started_at,run_id")?;
        let rows = stmt.query_map([], |r| {
            let run_id: String = r.get(0)?;
            let id: String = r.get(1).unwrap_or_default();
            let air = !matches!(r.get::<_, i64>(6), Ok(0));
            Ok(UnresolvedStop {
                job_id: if id.trim().is_empty() {
                    format!("unknown-{run_id}")
                } else {
                    id.trim().into()
                },
                run_id,
                mode: r.get(2).unwrap_or_default(),
                target: r.get(3).unwrap_or_default(),
                connection: r.get(4).unwrap_or_default(),
                stop_pending: !matches!(r.get::<_, i64>(5), Ok(0)) || !air,
                air_pending: air,
                started_at: r.get(7).unwrap_or_default(),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn column(db: &RuntimeDb, table: &str, name: &str) -> bool {
        db.connection
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name=?2",
                params![table, name],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
            > 0
    }
    fn table(db: &RuntimeDb, name: &str) -> bool {
        db.connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [name],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
            > 0
    }
    fn version_rows(db: &RuntimeDb, version: i64) -> i64 {
        db.connection
            .query_row(
                "SELECT COUNT(*) FROM schema_version WHERE version=?1",
                [version],
                |r| r.get(0),
            )
            .unwrap()
    }
    #[test]
    fn upgrade_stops_from_30_and_32() {
        let materials = |db: &RuntimeDb| {
            db.connection
                .query_row("SELECT count(*) FROM materials", [], |r| {
                    r.get::<_, usize>(0)
                })
                .unwrap()
        };
        let db = RuntimeDb::open_memory().unwrap();
        let before = materials(&db);
        assert!(before > 0);
        db.connection
            .execute_batch(
                "DROP TABLE unresolved_stops;
                 DELETE FROM schema_version WHERE version>30;
                 ALTER TABLE voice_devices DROP COLUMN identity_conflict;
                 DROP TABLE voice_device_manual_allow;",
            )
            .unwrap();
        assert_eq!(db.schema_version().unwrap(), 30);
        assert!(!column(&db, "voice_devices", "identity_conflict"));
        assert!(!table(&db, "voice_device_manual_allow"));
        assert!(!table(&db, "unresolved_stops"));
        db.migrate().unwrap();
        db.migrate().unwrap();
        assert_eq!(db.schema_version().unwrap(), 33);
        assert_eq!(materials(&db), before);
        assert!(column(&db, "voice_devices", "identity_conflict"));
        assert!(table(&db, "voice_device_manual_allow"));
        assert!(table(&db, "unresolved_stops"));
        assert!(db.unresolved_stops().unwrap().is_empty());
        assert_eq!(version_rows(&db, 31), 1);
        assert_eq!(version_rows(&db, 32), 1);
        assert_eq!(version_rows(&db, 33), 1);
        assert_eq!(
            db.connection
                .query_row("SELECT COUNT(*) FROM schema_version", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap(),
            33
        );

        let db = RuntimeDb::open_memory().unwrap();
        let before = materials(&db);
        db.connection
            .execute_batch(
                "DROP TABLE unresolved_stops; DELETE FROM schema_version WHERE version>32;",
            )
            .unwrap();
        assert_eq!(db.schema_version().unwrap(), 32);
        assert!(column(&db, "voice_devices", "identity_conflict"));
        assert!(table(&db, "voice_device_manual_allow"));
        db.migrate().unwrap();
        db.migrate().unwrap();
        assert_eq!(db.schema_version().unwrap(), 33);
        assert_eq!(materials(&db), before);
        assert!(column(&db, "voice_devices", "identity_conflict"));
        assert!(table(&db, "voice_device_manual_allow"));
        assert!(db.unresolved_stops().unwrap().is_empty());
        assert_eq!(version_rows(&db, 31), 1);
        assert_eq!(version_rows(&db, 32), 1);
        assert_eq!(version_rows(&db, 33), 1);
    }
    #[test]
    fn full_commit_cost_and_restore_on_error() {
        let dir = tempfile::tempdir().unwrap();
        let db = RuntimeDb::open(dir.path().join("stops.db")).unwrap();
        let pragma = |name| {
            db.connection
                .pragma_query_value(None, name, |r| r.get::<_, i64>(0))
                .unwrap()
        };
        let sync = pragma("synchronous");
        let full = pragma("fullfsync");
        let mut times = Vec::new();
        for n in 0..51 {
            let row = UnresolvedStop {
                run_id: n.to_string(),
                job_id: "wf".into(),
                target: "test".into(),
                mode: "network".into(),
                connection: "invalid".into(),
                started_at: 1,
                stop_pending: true,
                air_pending: true,
            };
            let start = std::time::Instant::now();
            db.begin_stop(&row).unwrap();
            times.push(start.elapsed());
            assert!(db.begin_stop(&row).is_err());
            assert_eq!(pragma("synchronous"), sync);
            assert_eq!(pragma("fullfsync"), full);
        }
        times.sort();
        println!("FULL n=51 median={:?} max={:?}", times[25], times[50]);
        assert_eq!(db.unresolved_stops().unwrap().len(), 51);
    }
}
