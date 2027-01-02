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
    /// 单写连接互斥范围内切换，单条 INSERT 自动提交，失败也恢复原设置。
    pub fn begin_stop(&self, r: &UnresolvedStop) -> Result<(), SchemaError> {
        let c = &self.connection;
        let old: i64 = c.pragma_query_value(None, "synchronous", |r| r.get(0))?;
        c.pragma_update(None, "synchronous", "FULL")?;
        let result = self.write_stop(r, true, r.air_pending, "");
        c.pragma_update(None, "synchronous", old)?;
        result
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
    #[test]
    fn upgrade_stops_from_30_and_32() {
        for version in [30, 32] {
            let db = RuntimeDb::open_memory().unwrap();
            db.connection
                .execute_batch(
                    "DROP TABLE unresolved_stops; DELETE FROM schema_version WHERE version>30;",
                )
                .unwrap();
            if version == 32 {
                db.connection
                    .execute("INSERT INTO schema_version VALUES(32,1)", [])
                    .unwrap();
            }
            let count = || {
                db.connection
                    .query_row("SELECT count(*) FROM materials", [], |r| {
                        r.get::<_, usize>(0)
                    })
                    .unwrap()
            };
            let before = count();
            assert!(before > 0);
            assert_eq!(db.schema_version().unwrap(), version);
            db.migrate().unwrap();
            db.migrate().unwrap();
            assert_eq!(db.schema_version().unwrap(), 33);
            assert_eq!(count(), before);
            assert!(db.unresolved_stops().unwrap().is_empty());
        }
    }
    #[test]
    fn full_commit_cost_and_restore_on_error() {
        let dir = tempfile::tempdir().unwrap();
        let db = RuntimeDb::open(dir.path().join("stops.db")).unwrap();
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
            assert_eq!(
                db.connection
                    .pragma_query_value(None, "synchronous", |r| r.get::<_, i64>(0))
                    .unwrap(),
                1
            );
        }
        times.sort();
        println!("FULL n=51 median={:?} max={:?}", times[25], times[50]);
        assert_eq!(db.unresolved_stops().unwrap().len(), 51);
    }
}
