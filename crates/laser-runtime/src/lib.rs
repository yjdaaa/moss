pub mod agent_store;
pub mod app_log;
pub mod config;
pub mod context_store;
pub mod db;
pub mod firmware_store;
mod home_secret;
pub mod jev_feedback;
pub mod knowledge_store;
pub mod paths;
pub mod process_trace;
pub mod provider_registry;
pub mod redact;
pub mod retention;
pub mod root;
pub mod settings_store;
pub mod store;

pub use agent_store::AgentRunRecord;
pub use config::LaserSettings;
pub use context_store::{
    ContextExtractionRunRow, ContextMemoryPatch, ContextMemoryReadonlyProbe, ContextMemoryRow,
};
pub use db::{
    DeleteVoiceDeviceOutcome, MaterialConflictPolicy, RuntimeDb, SCHEMA_VERSION, SchemaError,
    VOICE_CHAT_LOGS_PAGE_MAX, VOICE_DEVICE_ALLOWED, VOICE_DEVICE_PENDING, VOICE_DEVICE_REVOKED,
    VoiceChatLogQuery, VoiceChatLogRecord, VoiceChatLogStats, VoiceDeviceRecord, VoiceMemoryRecord,
    material_write_generation,
};
pub use firmware_store::{FirmwareArtifactRow, FirmwareOfferRow};
pub use knowledge_store::{
    KnowledgeChunkHitRow, KnowledgeChunkRow, KnowledgeDirRow, KnowledgeFileRow, KnowledgeRootRow,
};
pub use process_trace::{DiskStatus, ProcessTrace, TraceUsage};
pub use root::{RuntimeRoot, RuntimeRootError};
pub use store::{
    MemoryStore, RecordKind, RuntimeStore, SplitSqliteStore, SqliteStore, StoredRecord,
};

// 桌面进程内的预览写入代次。即使预览随后被取消/删除，也不能复用此前的口头同意。
static PREVIEW_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn note_preview_write(record: &StoredRecord) {
    if matches!(record.status.as_deref(), Some("preview_ready" | "prepared")) {
        PREVIEW_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Release);
    }
}

pub fn preview_generation() -> u64 {
    PREVIEW_GENERATION.load(std::sync::atomic::Ordering::Acquire)
}

pub fn packaging_sqlite_probe() -> rusqlite::Result<i64> {
    let connection = rusqlite::Connection::open_in_memory()?;
    connection.execute("CREATE TABLE probe (value INTEGER NOT NULL)", [])?;
    connection.execute("INSERT INTO probe (value) VALUES (42)", [])?;
    connection.query_row("SELECT value FROM probe", [], |row| row.get(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_sqlite_reads_and_writes() {
        assert_eq!(packaging_sqlite_probe().unwrap(), 42);
    }

    #[test]
    fn runtime_schema_seeds_twelve_builtin_cells() {
        let db = RuntimeDb::open_memory().unwrap();
        let materials: i64 = db
            .connection
            .query_row("SELECT COUNT(*) FROM materials", [], |row| row.get(0))
            .unwrap();
        let cells: i64 = db
            .connection
            .query_row("SELECT COUNT(*) FROM material_params", [], |row| row.get(0))
            .unwrap();
        assert_eq!(materials, 4);
        assert_eq!(cells, 12);
        db.migrate().unwrap();
        assert_eq!(
            db.connection
                .query_row("SELECT COUNT(*) FROM schema_version", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            // v4（2026-10-06，技术书 §7）新增 approvals 表后为 4 行
            SCHEMA_VERSION
        );
    }

    #[test]
    fn app_secrets_are_created_and_updated_by_migration() {
        let db = RuntimeDb::open_memory().unwrap();
        assert_eq!(db.get_secret("jev_api_key").unwrap(), None);
        db.set_secret("jev_api_key", "sk-test-123", 10.0).unwrap();
        assert_eq!(
            db.get_secret("jev_api_key").unwrap().as_deref(),
            Some("sk-test-123")
        );
        db.set_secret("jev_api_key", "sk-test-456", 11.0).unwrap();
        assert_eq!(
            db.get_secret("jev_api_key").unwrap().as_deref(),
            Some("sk-test-456")
        );
        assert!(db.delete_secret("jev_api_key").unwrap());
        assert_eq!(db.get_secret("jev_api_key").unwrap(), None);
        assert!(!db.delete_secret("jev_api_key").unwrap());
    }

    #[test]
    fn history_schema_keeps_replacement_metadata() {
        let db = RuntimeDb::open_memory().unwrap();
        let columns: Vec<String> = db
            .connection
            .prepare("PRAGMA table_info(material_params_history)")
            .unwrap()
            .query_map([], |row| row.get(1))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(columns.iter().any(|column| column == "replaced_at"));
        assert!(columns.iter().any(|column| column == "reason"));
    }

    /// 发送中被中断的 workflow 与标定矩阵：列与记录正文的状态都改为 failed（重启后查询不再显示“发送中”），并返回实际恢复行数。
    #[test]
    fn restart_recovery_fails_sending_workflows_and_calibrations_in_payload_too() {
        let db = RuntimeDb::open_memory().unwrap();
        db.connection
            .execute_batch(
                "INSERT INTO workflows(workflow_id,status,created_at,updated_at,payload) VALUES
                   ('wf-sending','sending',1,1,'{\"workflow_id\":\"wf-sending\",\"status\":\"sending\"}'),
                   ('wf-processing','processing',1,1,'{\"workflow_id\":\"wf-processing\",\"status\":\"processing\"}'),
                   ('wf-done','completed',1,1,'{\"workflow_id\":\"wf-done\",\"status\":\"completed\"}');
                 INSERT INTO calibrations(calibration_id,status,created_at,updated_at,payload) VALUES
                   ('cal-sending','sending',1,1,'{\"calibration_id\":\"cal-sending\",\"status\":\"sending\"}'),
                   ('cal-prepared','prepared',1,1,'{\"calibration_id\":\"cal-prepared\",\"status\":\"prepared\"}');",
            )
            .unwrap();
        assert_eq!(db.recover_after_restart().unwrap(), 3);
        let read = |table: &str, key: &str, id: &str| -> (String, serde_json::Value) {
            let status: String = db
                .connection
                .query_row(
                    &format!("SELECT status FROM {table} WHERE {key}=?1"),
                    [id],
                    |row| row.get(0),
                )
                .unwrap();
            (status, db.read_payload(table, key, id).unwrap().unwrap())
        };
        for (table, key, id) in [
            ("workflows", "workflow_id", "wf-sending"),
            ("workflows", "workflow_id", "wf-processing"),
            ("calibrations", "calibration_id", "cal-sending"),
        ] {
            let (status, payload) = read(table, key, id);
            assert_eq!(status, "failed", "{id}");
            assert_eq!(payload["status"], "failed", "{id}");
            assert_eq!(payload["detail"], "host 重启中断，任务安全终止", "{id}");
            assert_eq!(payload["send_result"]["running"], false, "{id}");
            assert_eq!(payload["send_result"]["phase"], "result_unknown", "{id}");
        }
        assert_eq!(
            read("workflows", "workflow_id", "wf-done").1["status"],
            "completed"
        );
        assert_eq!(
            read("calibrations", "calibration_id", "cal-prepared").1["status"],
            "prepared"
        );
    }

    #[test]
    fn material_import_handles_conflicts_history_and_tombstones() {
        let db = RuntimeDb::open_memory().unwrap();
        let cell_count: i64 = db
            .connection
            .query_row("SELECT COUNT(*) FROM material_params", [], |row| row.get(0))
            .unwrap();
        assert_eq!(cell_count, 12);

        let modified_json = serde_json::json!({
            "version": 1,
            "materials": {
                "椴木": {
                    "aliases": ["椴木新别名"],
                    "thicknesses": {
                        "3": {
                            "engrave": {
                                "raster": {
                                    "laser_min_power": 10,
                                    "laser_max_power": 999,
                                    "feed_rate": 2000,
                                    "travel_rate": 3000,
                                    "threshold": -1,
                                    "passes": 1,
                                    "pixel_size_mm": 0.1
                                }
                            }
                        }
                    }
                }
            }
        });

        let counts_keep = db
            .import_material_json(
                &modified_json,
                crate::db::MaterialConflictPolicy::Keep,
                1000.0,
            )
            .unwrap();
        assert_eq!(counts_keep.conflicts, 1);
        let power_keep: i32 = db
            .connection
            .query_row(
                "SELECT laser_max_power FROM material_params WHERE material_name='椴木' AND thickness_key='3' AND engraving_mode='raster'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(power_keep, 420);

        let counts_overwrite = db
            .import_material_json(
                &modified_json,
                crate::db::MaterialConflictPolicy::Overwrite,
                2000.0,
            )
            .unwrap();
        assert_eq!(counts_overwrite.conflicts, 1);
        let power_overwritten: i32 = db
            .connection
            .query_row(
                "SELECT laser_max_power FROM material_params WHERE material_name='椴木' AND thickness_key='3' AND engraving_mode='raster'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(power_overwritten, 999);

        let history_count: i64 = db
            .connection
            .query_row(
                "SELECT COUNT(*) FROM material_params_history WHERE material_name='椴木' AND reason='import_overwrite'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(history_count, 1);

        let alias_exists: i64 = db
            .connection
            .query_row(
                "SELECT COUNT(*) FROM material_aliases WHERE alias='椴木新别名'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(alias_exists, 1);

        let tombstone_json = serde_json::json!({
            "version": 1,
            "materials": {
                "椴木": {
                    "thicknesses": {
                        "3": {
                            "engrave": {
                                "raster": null
                            }
                        }
                    }
                }
            }
        });
        let counts_tomb = db
            .import_material_json(
                &tombstone_json,
                crate::db::MaterialConflictPolicy::Keep,
                3000.0,
            )
            .unwrap();
        assert_eq!(counts_tomb.tombstones, 1);
        let raster_remaining: i64 = db
            .connection
            .query_row(
                "SELECT COUNT(*) FROM material_params WHERE material_name='椴木' AND thickness_key='3' AND engraving_mode='raster'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(raster_remaining, 0);
    }

    #[test]
    fn material_import_detects_extra_changes_and_updates_extra_in_sqlite() {
        let db = RuntimeDb::open_memory().unwrap();
        let initial = db.export_material_library().unwrap();
        let basswood_raster = initial.materials["椴木"].thicknesses["3"]
            .engrave
            .as_ref()
            .unwrap()
            .raster
            .as_ref()
            .unwrap()
            .clone();

        // 1. 仅改动 extra（fill_options），9 个标量列完全一致：Keep 必须报 conflict，Overwrite 必须落库
        let with_fill = serde_json::json!({
            "version": 1,
            "materials": {
                "椴木": {
                    "thicknesses": {
                        "3": {
                            "engrave": {
                                "raster": {
                                    "laser_min_power": basswood_raster.laser_min_power,
                                    "laser_max_power": basswood_raster.laser_max_power,
                                    "feed_rate": basswood_raster.feed_rate,
                                    "travel_rate": basswood_raster.travel_rate,
                                    "threshold": basswood_raster.threshold,
                                    "passes": basswood_raster.passes,
                                    "pixel_size_mm": basswood_raster.pixel_size_mm,
                                    "fill_options": {"overscan_mm": 3.0, "angle_deg": 45}
                                }
                            }
                        }
                    }
                }
            }
        });
        let keep_counts = db
            .import_material_json(&with_fill, crate::db::MaterialConflictPolicy::Keep, 100.0)
            .unwrap();
        assert_eq!(
            keep_counts.conflicts, 1,
            "仅变更 extra 时 Keep 不得当成未变跳过: {keep_counts:?}"
        );
        let overwrite_counts = db
            .import_material_json(
                &with_fill,
                crate::db::MaterialConflictPolicy::Overwrite,
                200.0,
            )
            .unwrap();
        assert_eq!(overwrite_counts.conflicts, 1, "{overwrite_counts:?}");
        let exported = db.export_material_library().unwrap();
        let cell = exported.materials["椴木"].thicknesses["3"]
            .engrave
            .as_ref()
            .unwrap()
            .raster
            .as_ref()
            .unwrap();
        assert_eq!(
            cell.extra.get("fill_options"),
            Some(&serde_json::json!({"angle_deg": 45, "overscan_mm": 3.0})),
            "Overwrite 后必须能从 SQLite 读回 fill_options: {:?}",
            cell.extra
        );

        // 2. 相同语义、不同键顺序的 extra 导入必须判为未变（skipped=1, conflicts=0）
        let same_extra_reordered = serde_json::json!({
            "version": 1,
            "materials": {
                "椴木": {
                    "thicknesses": {
                        "3": {
                            "engrave": {
                                "raster": {
                                    "laser_min_power": basswood_raster.laser_min_power,
                                    "laser_max_power": basswood_raster.laser_max_power,
                                    "feed_rate": basswood_raster.feed_rate,
                                    "travel_rate": basswood_raster.travel_rate,
                                    "threshold": basswood_raster.threshold,
                                    "passes": basswood_raster.passes,
                                    "pixel_size_mm": basswood_raster.pixel_size_mm,
                                    "fill_options": {"angle_deg": 45, "overscan_mm": 3.0}
                                }
                            }
                        }
                    }
                }
            }
        });
        let reordered_counts = db
            .import_material_json(
                &same_extra_reordered,
                crate::db::MaterialConflictPolicy::Overwrite,
                300.0,
            )
            .unwrap();
        assert_eq!(reordered_counts.skipped, 1, "{reordered_counts:?}");
        assert_eq!(reordered_counts.conflicts, 0, "{reordered_counts:?}");

        // 3. 仅改 title 同样能写入并读回
        let with_title = serde_json::json!({
            "version": 1,
            "materials": {
                "椴木": {
                    "thicknesses": {
                        "3": {
                            "engrave": {
                                "raster": {
                                    "laser_min_power": basswood_raster.laser_min_power,
                                    "laser_max_power": basswood_raster.laser_max_power,
                                    "feed_rate": basswood_raster.feed_rate,
                                    "travel_rate": basswood_raster.travel_rate,
                                    "threshold": basswood_raster.threshold,
                                    "passes": basswood_raster.passes,
                                    "pixel_size_mm": basswood_raster.pixel_size_mm,
                                    "fill_options": {"angle_deg": 45, "overscan_mm": 3.0},
                                    "title": "深色精雕"
                                }
                            }
                        }
                    }
                }
            }
        });
        let title_counts = db
            .import_material_json(
                &with_title,
                crate::db::MaterialConflictPolicy::Overwrite,
                400.0,
            )
            .unwrap();
        assert_eq!(title_counts.conflicts, 1, "{title_counts:?}");
        let exported2 = db.export_material_library().unwrap();
        let cell2 = exported2.materials["椴木"].thicknesses["3"]
            .engrave
            .as_ref()
            .unwrap()
            .raster
            .as_ref()
            .unwrap();
        assert_eq!(cell2.title(), Some("深色精雕"));
    }

    fn table_columns(db: &RuntimeDb, table: &str) -> Vec<String> {
        db.connection
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap()
            .query_map([], |row| row.get(1))
            .unwrap()
            .collect::<Result<Vec<String>, _>>()
            .unwrap()
    }

    /// A-41：内存库迁移到 v4，重复执行幂等。
    #[test]
    fn schema_v4_creates_approvals_table_and_is_idempotent() {
        let db = RuntimeDb::open_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let columns = table_columns(&db, "approvals");
        for column in [
            "approval_id",
            "status",
            "kind",
            "target_record",
            "digest",
            "summary",
            "source",
            "session_id",
            "request_id",
            "connection",
            "created_at",
            "decided_at",
            "expires_at",
            "updated_at",
            "outcome",
        ] {
            assert!(
                columns.iter().any(|c| c == column),
                "approvals 缺少列 {column}: {columns:?}"
            );
        }
        db.migrate().unwrap();
        db.migrate().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let rows: i64 = db
            .connection
            .query_row(
                "SELECT COUNT(*) FROM schema_version WHERE version=4",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 1);
        let materials: i64 = db
            .connection
            .query_row("SELECT COUNT(*) FROM materials", [], |row| row.get(0))
            .unwrap();
        assert_eq!(materials, 4, "重复迁移不得重复播种");
    }

    /// A-41：v4 步骤失败时整体回滚、版本停在 3；排除原因后重试成功。
    #[test]
    fn schema_v4_failure_rolls_back_and_retry_succeeds() {
        let db = RuntimeDb::open_memory().unwrap();
        // 退回 v3 状态，并放一张同名但结构未知的表让 v4 步骤失败
        db.connection
            .execute_batch(
                "DROP TABLE context_knowledge_fts;
                 DROP TABLE context_knowledge_roots;
                 DROP TABLE context_knowledge_dirs;
                 DROP TABLE context_knowledge_files;
                 DROP TABLE context_memories_fts;
                 DROP TABLE context_memories;
                 DROP TABLE context_extraction_runs;
                 DROP TABLE approvals;
                 DROP TABLE voice_devices;
                 DROP TABLE voice_memory;
                 DROP TABLE voice_agent_runs;
                 DELETE FROM schema_version WHERE version>=4;
                 CREATE TABLE approvals(unexpected TEXT);",
            )
            .unwrap();
        assert_eq!(db.schema_version().unwrap(), 3);
        assert!(db.migrate().is_err());
        assert_eq!(db.schema_version().unwrap(), 3, "失败的迁移不得写入版本号");
        assert_eq!(
            table_columns(&db, "approvals"),
            vec!["unexpected".to_string()]
        );

        db.connection
            .execute_batch("DROP TABLE approvals;")
            .unwrap();
        db.migrate().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        assert!(
            table_columns(&db, "approvals")
                .iter()
                .any(|c| c == "connection")
        );
    }

    /// A-41：迁移只执行 `current < N` 的步骤、不拒绝更高版本，
    /// 因此只认识 v3 的旧程序打开 v4 库时不会出错，也不会动新表。
    #[test]
    fn newer_schema_is_opened_without_changes() {
        let db = RuntimeDb::open_memory().unwrap();
        db.connection
            .execute(
                "INSERT INTO schema_version(version, applied_at) VALUES(?1, unixepoch())",
                [SCHEMA_VERSION + 1],
            )
            .unwrap();
        db.migrate().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION + 1);
        let cells: i64 = db
            .connection
            .query_row("SELECT COUNT(*) FROM material_params", [], |row| row.get(0))
            .unwrap();
        assert_eq!(cells, 12);
        let resurrected: i64 = db
            .connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('jobs','text_tasks')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(resurrected, 0, "打开更高版本库时不得重新创建已删除的旧表");
    }

    /// 设备身份绑定：未经认证的 Client-Id 冲突不得降级已允许设备或篡改绑定；撤销保持撤销。
    #[test]
    fn voice_devices_registration_and_client_change() {
        let db = RuntimeDb::open_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let record = db
            .voice_device_seen(
                "aa:bb",
                "uuid-1",
                "lichuang-dev",
                "1.9.2",
                "192.0.2.10",
                10.0,
            )
            .unwrap();
        assert_eq!(record.status, VOICE_DEVICE_PENDING);
        assert!(!record.is_allowed());
        assert!(
            db.set_voice_device_status("aa:bb", VOICE_DEVICE_ALLOWED, 11.0)
                .unwrap()
        );
        let again = db
            .voice_device_seen("aa:bb", "uuid-1", "", "", "", 12.0)
            .unwrap();
        assert!(again.is_allowed());
        assert_eq!(again.model, "lichuang-dev", "空值不覆盖已记录的信息");
        assert_eq!(again.first_seen, 10.0);
        assert_eq!(again.last_seen, 12.0);
        // 同一 Device-Id 被其他 Client-Id 冒用：不修改绑定、授权或最近访问时间。
        let changed = db
            .voice_device_seen("aa:bb", "uuid-other", "", "", "203.0.113.12", 13.0)
            .unwrap();
        assert_eq!(changed.status, VOICE_DEVICE_ALLOWED);
        assert_eq!(changed.client_id, "uuid-1");
        assert_eq!(changed.last_seen, 12.0);
        assert_eq!(changed.last_ip, "192.0.2.10");
        // 撤销后再次来访仍是撤销
        db.set_voice_device_status("aa:bb", VOICE_DEVICE_REVOKED, 14.0)
            .unwrap();
        let revoked = db
            .voice_device_seen("aa:bb", "uuid-x", "", "", "", 15.0)
            .unwrap();
        assert_eq!(revoked.status, VOICE_DEVICE_REVOKED);
        assert_eq!(revoked.client_id, "uuid-1");
        assert!(db.rename_voice_device("aa:bb", "  工作台小智  ").unwrap());
        assert_eq!(
            db.voice_device("aa:bb").unwrap().unwrap().name,
            "工作台小智"
        );
        assert!(
            db.set_voice_device_status("aa:bb", "unknown", 16.0)
                .is_err()
        );
        assert!(
            !db.set_voice_device_status("zz", VOICE_DEVICE_ALLOWED, 16.0)
                .unwrap()
        );
        db.voice_device_seen("cc:dd", "uuid-2", "m", "1", "", 20.0)
            .unwrap();
        let list = db.voice_devices().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].device_id, "cc:dd", "最近来访的在前");

        // 未认证局域网设备洪泛：pending 数量有 64 条上限，淘汰最旧 pending，不触碰 allowed/revoked
        for i in 0..80 {
            db.voice_device_seen(
                &format!("ff:00:00:00:00:{i:02x}"),
                &format!("pending-client-{i}"),
                "m",
                "1",
                "192.0.2.50",
                100.0 + i as f64,
            )
            .unwrap();
        }
        let after = db.voice_devices().unwrap();
        let pending_count = after
            .iter()
            .filter(|d| d.status == VOICE_DEVICE_PENDING)
            .count();
        assert_eq!(pending_count, 64, "pending 设备必须封顶 64 条");
        assert!(
            after
                .iter()
                .any(|d| d.device_id == "aa:bb" && d.status == VOICE_DEVICE_REVOKED),
            "已撤销设备不得被 pending 淘汰"
        );
    }

    /// USB 物理配网：重绑空/旧 Client-Id、保留已记录的真实板型与固件版本。
    #[test]
    fn bind_usb_voice_device_rebinds_client_and_preserves_board_model() {
        let db = RuntimeDb::open_memory().unwrap();
        db.voice_device_seen(
            "10:20:30:40:50:60",
            "",
            "bread-compact-wifi-lcd",
            "2.2.4",
            "192.0.2.5",
            10.0,
        )
        .unwrap();
        let rebound = db
            .bind_usb_voice_device(
                "10:20:30:40:50:60",
                "uuid-usb-1",
                "esp32s3",
                Some(1),
                false,
                20.0,
            )
            .unwrap()
            .unwrap();
        assert_eq!(rebound.client_id, "uuid-usb-1");
        assert_eq!(rebound.status, VOICE_DEVICE_ALLOWED);
        assert_eq!(rebound.model, "bread-compact-wifi-lcd");
        assert_eq!(rebound.firmware_version, "2.2.4");
        assert_eq!(rebound.decided_at, Some(20.0));
        assert_eq!(rebound.status_revision, 2);

        // 同 Client-Id 二次 USB 改 Wi-Fi 不刷新 decided_at（保留 NV19 授权代次）
        let updated = db
            .bind_usb_voice_device(
                "10:20:30:40:50:60",
                "uuid-usb-1",
                "esp32s3",
                Some(2),
                false,
                30.0,
            )
            .unwrap()
            .unwrap();
        assert_eq!(updated.decided_at, Some(20.0));
        assert_eq!(updated.model, "bread-compact-wifi-lcd");

        // 已撤销且未勾解除撤销时不得覆盖撤销状态
        assert!(
            db.set_voice_device_status("10:20:30:40:50:60", VOICE_DEVICE_REVOKED, 35.0)
                .unwrap()
        );
        assert!(
            db.bind_usb_voice_device(
                "10:20:30:40:50:60",
                "uuid-usb-2",
                "esp32s3",
                Some(3),
                false,
                40.0,
            )
            .unwrap()
            .is_none()
        );
        let stayed_revoked = db.voice_device("10:20:30:40:50:60").unwrap().unwrap();
        assert_eq!(stayed_revoked.status, VOICE_DEVICE_REVOKED);
        assert_eq!(stayed_revoked.client_id, "uuid-usb-1");
        assert_eq!(stayed_revoked.status_revision, 3);

        // 即使旧界面明确勾了 unrevoke=true，只要修订号过期（期间发生了更新一次的撤销），也绝不覆盖
        assert!(
            db.bind_usb_voice_device(
                "10:20:30:40:50:60",
                "uuid-usb-2",
                "esp32s3",
                Some(2),
                true,
                45.0,
            )
            .unwrap()
            .is_none()
        );
        assert!(
            db.bind_usb_voice_device(
                "10:20:30:40:50:60",
                "uuid-usb-2",
                "esp32s3",
                None,
                true,
                46.0,
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(
            db.voice_device("10:20:30:40:50:60")
                .unwrap()
                .unwrap()
                .status,
            VOICE_DEVICE_REVOKED
        );

        // 显式 unrevoke=true 且修订号匹配起始修订时允许恢复并重绑
        let unrevoked = db
            .bind_usb_voice_device(
                "10:20:30:40:50:60",
                "uuid-usb-2",
                "esp32s3",
                Some(3),
                true,
                50.0,
            )
            .unwrap()
            .unwrap();
        assert_eq!(unrevoked.status, VOICE_DEVICE_ALLOWED);
        assert_eq!(unrevoked.client_id, "uuid-usb-2");
        assert_eq!(unrevoked.status_revision, 4);
    }

    /// v5：已是 v4 的库升级后 approvals 增加 request 列，旧行的 request 为空、仍能读出。
    #[test]
    fn schema_v5_adds_request_column_to_v4_database() {
        let db = RuntimeDb::open_memory().unwrap();
        db.connection
            .execute_batch(
                "ALTER TABLE approvals DROP COLUMN request;
                 DELETE FROM schema_version WHERE version>=5;
                 DROP TABLE context_knowledge_fts;
                 DROP TABLE context_knowledge_roots;
                 DROP TABLE context_knowledge_dirs;
                 DROP TABLE context_knowledge_files;
                 DROP TABLE context_memories_fts;
                 DROP TABLE context_memories;
                 DROP TABLE context_extraction_runs;
                 DROP TABLE voice_devices;
                 DROP TABLE voice_memory;
                 DROP TABLE voice_agent_runs;
                 INSERT INTO approvals(approval_id, status, kind, target_record, digest, summary, source,
                   created_at, expires_at, updated_at)
                 VALUES('apr_v4', 'pending', 'framing', 'framing', 'd', '走边框', 'lan', 1.0, 121.0, 1.0);",
            )
            .unwrap();
        assert_eq!(db.schema_version().unwrap(), 4);
        assert!(
            !table_columns(&db, "approvals")
                .iter()
                .any(|c| c == "request")
        );
        db.migrate().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        assert!(
            table_columns(&db, "approvals")
                .iter()
                .any(|c| c == "request")
        );
        let record = db.get_approval("apr_v4").unwrap().unwrap();
        assert_eq!(record.request, None);
        assert_eq!(record.kind, laser_contracts::ApprovalKind::Framing);
    }

    #[test]
    fn nv10_voice_memory_revision_and_clear_prevent_stale_save() {
        let db = RuntimeDb::open_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        assert!(db.voice_memory("device-a").unwrap().is_none());
        let original = db.ensure_voice_memory("device-a", 10.0).unwrap();
        assert_eq!((original.revision, original.summary.as_str()), (0, ""));
        let same = db.ensure_voice_memory("device-a", 11.0).unwrap();
        assert_eq!(same, original, "重复初始化不能清除旧记忆");
        let updated = db
            .update_voice_memory_if_revision("device-a", 0, "喜欢喝茶", 12.0)
            .unwrap()
            .unwrap();
        assert_eq!(updated.revision, 1);
        assert!(
            db.update_voice_memory_if_revision("device-a", 0, "过期总结", 13.0)
                .unwrap()
                .is_none()
        );
        let cleared = db
            .update_voice_memory_if_revision("device-a", 1, "", 14.0)
            .unwrap()
            .unwrap();
        assert_eq!((cleared.revision, cleared.summary.as_str()), (2, ""));
        assert!(
            db.update_voice_memory_if_revision("device-a", 1, "应被拒绝", 15.0)
                .unwrap()
                .is_none()
        );
        assert!(db.voice_memory("device-b").unwrap().is_none());
        assert_eq!(db.voice_memories().unwrap().len(), 1);
        assert!(
            db.update_voice_memory_if_revision("device-a", 2, &"记".repeat(1501), 16.0)
                .is_err()
        );
        db.migrate().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(db.voice_memory("device-a").unwrap().unwrap(), cleared);
    }

    #[test]
    fn nv10_voice_memory_v7_migration_failure_is_atomic() {
        let db = RuntimeDb::open_memory().unwrap();
        db.connection.execute_batch("DROP TABLE context_knowledge_fts; DROP TABLE context_knowledge_roots; DROP TABLE context_knowledge_dirs; DROP TABLE context_knowledge_files; DROP TABLE context_memories_fts; DROP TABLE context_memories; DROP TABLE context_extraction_runs; DROP TABLE voice_memory; DROP TABLE voice_agent_runs; DELETE FROM schema_version WHERE version>=7; CREATE TABLE voice_memory(unexpected TEXT);").unwrap();
        assert_eq!(db.schema_version().unwrap(), 6);
        assert!(db.migrate().is_err());
        assert_eq!(db.schema_version().unwrap(), 6);
        assert_eq!(
            table_columns(&db, "voice_memory"),
            vec!["unexpected".to_string()]
        );
        db.connection
            .execute_batch("DROP TABLE voice_memory;")
            .unwrap();
        db.migrate().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn audit_entries_are_written_and_read_back_typed() {
        use laser_contracts::{ApprovalKind, AuditAction, AuditDetail, AuditEntry, AuditResult};
        let db = RuntimeDb::open_memory().unwrap();
        assert!(db.recent_audit(10).unwrap().is_empty());
        let created = AuditEntry {
            at: 100.0,
            client: "mcp".into(),
            action: AuditAction::ApprovalCreated,
            target: "wf_placeholder".into(),
            result: AuditResult::Ok,
            detail: AuditDetail {
                approval_id: Some("apr_test1".into()),
                kind: Some(ApprovalKind::WorkflowConfirmSend),
                ..AuditDetail::default()
            },
        };
        let blocked = AuditEntry {
            at: 101.0,
            client: "local".into(),
            action: AuditAction::StrictModeBlocked,
            target: "wf_placeholder".into(),
            result: AuditResult::Denied,
            detail: AuditDetail::default(),
        };
        let first = db.append_audit(&created).unwrap();
        let second = db.append_audit(&blocked).unwrap();
        assert!(second > first);
        assert_eq!(db.recent_audit(10).unwrap(), vec![blocked.clone(), created]);
        assert_eq!(db.recent_audit(1).unwrap(), vec![blocked]);
        let raw: String = db
            .connection
            .query_row(
                "SELECT detail FROM audit_log WHERE id=?1",
                [second],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(raw, "{}");
        let action: String = db
            .connection
            .query_row("SELECT action FROM audit_log WHERE id=?1", [first], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(action, "approval_created");
    }

    #[test]
    fn schema_v18_drops_dead_tables_and_indexes_hot_poll_queries() {
        let db = RuntimeDb::open_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        // 模拟从旧版升级：塞入 7 张废弃表并回退到 v17，重跑迁移后它们必须被清掉
        db.connection
            .execute_batch(
                "CREATE TABLE ai_state(id INTEGER PRIMARY KEY);
                 CREATE TABLE gui_calibration(target TEXT PRIMARY KEY);
                 CREATE TABLE auth_pairings(token_hash TEXT PRIMARY KEY);
                 CREATE TABLE workflows_history(history_id INTEGER PRIMARY KEY);
                 CREATE TABLE text_tasks_history(history_id INTEGER PRIMARY KEY);
                 CREATE TABLE jobs_history(history_id INTEGER PRIMARY KEY);
                 CREATE TABLE calibrations_history(history_id INTEGER PRIMARY KEY);
                 DELETE FROM schema_version WHERE version>=18;",
            )
            .unwrap();
        assert_eq!(db.schema_version().unwrap(), 17);
        db.migrate().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);

        for dead in [
            "ai_state",
            "gui_calibration",
            "auth_pairings",
            "workflows_history",
            "text_tasks_history",
            "jobs_history",
            "calibrations_history",
        ] {
            let exists: i64 = db
                .connection
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [dead],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(exists, 0, "废弃表 {dead} 应在 v18 被删除");
        }

        let explain = |sql: &str| -> String {
            db.connection
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map([], |r| r.get::<_, String>(3))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
                .join(" | ")
        };
        let wf_plan = explain(
            "SELECT workflow_id, payload, status FROM workflows ORDER BY updated_at DESC, workflow_id ASC LIMIT 50",
        );
        assert!(
            wf_plan.contains("workflows_updated"),
            "workflow recent 应命中 workflows_updated 索引，实际: {wf_plan}"
        );
        assert!(
            !wf_plan.contains("TEMP B-TREE"),
            "workflow recent 不得产生临时排序，实际: {wf_plan}"
        );

        let apr_all_plan = explain(
            "SELECT approval_id FROM approvals ORDER BY created_at DESC, approval_id DESC LIMIT 50",
        );
        assert!(
            apr_all_plan.contains("approvals_created"),
            "approvals 列表应命中 approvals_created 索引，实际: {apr_all_plan}"
        );
        let apr_status_plan = explain(
            "SELECT approval_id FROM approvals WHERE status='pending' ORDER BY created_at DESC, approval_id DESC LIMIT 50",
        );
        assert!(
            apr_status_plan.contains("approvals_status_created"),
            "按状态查 approvals 应命中 approvals_status_created 索引，实际: {apr_status_plan}"
        );
    }

    #[test]
    fn shutdown_updates_payload_status_and_startup_heals_legacy_split_records() {
        let db = RuntimeDb::open_memory().unwrap();
        db.connection
            .execute_batch(
                "INSERT INTO workflows(workflow_id,status,created_at,updated_at,payload) VALUES
                   ('wf-active','sending',1,1,'{\"workflow_id\":\"wf-active\",\"status\":\"sending\"}'),
                   ('wf-split','failed',1,1,'{\"workflow_id\":\"wf-split\",\"status\":\"sending\"}');
                 INSERT INTO calibrations(calibration_id,status,created_at,updated_at,payload) VALUES
                   ('cal-active','processing',1,1,'{\"calibration_id\":\"cal-active\",\"status\":\"processing\"}');",
            )
            .unwrap();

        db.abort_active_records_on_shutdown().unwrap();
        let wf_active = db
            .read_payload("workflows", "workflow_id", "wf-active")
            .unwrap()
            .unwrap();
        assert_eq!(wf_active["status"], "failed");
        assert_eq!(wf_active["detail"], "host 退出中断，任务安全终止");
        assert_eq!(wf_active["send_result"]["running"], false);
        assert_eq!(wf_active["send_result"]["phase"], "result_unknown");

        let cal_active = db
            .read_payload("calibrations", "calibration_id", "cal-active")
            .unwrap()
            .unwrap();
        assert_eq!(cal_active["status"], "failed");
        assert_eq!(cal_active["send_result"]["running"], false);
        assert_eq!(cal_active["send_result"]["phase"], "result_unknown");

        // 旧版遗留的“外层已是 failed、内层 payload 仍卡在 sending”的脏记录，启动恢复能自动修好
        db.recover_after_restart().unwrap();
        let wf_split = db
            .read_payload("workflows", "workflow_id", "wf-split")
            .unwrap()
            .unwrap();
        assert_eq!(wf_split["status"], "failed");
        assert_eq!(wf_split["send_result"]["running"], false);
        assert_eq!(wf_split["send_result"]["phase"], "result_unknown");
    }

    #[test]
    fn wal_readonly_split_store_reads_while_write_tx_is_open_and_checkpoints_cleanly() {
        use std::sync::{Arc, Mutex};
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("moss.sqlite");
        let write_db = RuntimeDb::open(&db_path).unwrap();
        SqliteStore::new(&write_db)
            .put(&StoredRecord {
                kind: RecordKind::Workflow,
                id: "wf-1".into(),
                status: Some("preview_ready".into()),
                payload: serde_json::json!({"workflow_id":"wf-1","status":"preview_ready","updated_at":10.0}),
            })
            .unwrap();
        let read_db = write_db
            .open_readonly()
            .unwrap()
            .expect("file db opens readonly");
        let write_arc = Arc::new(Mutex::new(write_db));
        let read_arc = Arc::new(Mutex::new(read_db));
        let store = SplitSqliteStore::new(write_arc.clone(), Some(read_arc));

        // 模拟后台线程一直占着写锁并开启了未提交的 SQLite 写事务
        let write_guard = write_arc.lock().unwrap();
        write_guard
            .connection
            .execute_batch(
                "BEGIN IMMEDIATE; INSERT INTO app_secrets(name,value,updated_at) VALUES('k','v',1.0);",
            )
            .unwrap();

        // 只读轮询完全不等待 write_arc 锁，也不被未提交写事务阻塞，直接读到最新已提交快照
        let recent = store.list_recent(RecordKind::Workflow, 10).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].id, "wf-1");
        let single = store.get(RecordKind::Workflow, "wf-1").unwrap().unwrap();
        assert_eq!(single.status.as_deref(), Some("preview_ready"));

        write_guard.connection.execute_batch("COMMIT;").unwrap();
        write_guard.maintenance_on_shutdown();
        let wal_path = temp.path().join("moss.sqlite-wal");
        if wal_path.exists() {
            assert_eq!(
                std::fs::metadata(&wal_path).unwrap().len(),
                0,
                "正常退出维护后 WAL 文件应被截断归零"
            );
        }
    }

    #[test]
    fn audit_cap_and_startup_pruning_bound_growth_while_preserving_active_rows() {
        use laser_contracts::{AuditAction, AuditDetail, AuditEntry, AuditResult};
        let db = RuntimeDb::open_memory().unwrap();
        for idx in 0..2005 {
            db.append_audit(&AuditEntry {
                at: idx as f64,
                client: "desktop".into(),
                action: AuditAction::ApprovalCreated,
                target: "wf".into(),
                result: AuditResult::Ok,
                detail: AuditDetail::default(),
            })
            .unwrap();
        }
        let audit_count: i64 = db
            .connection
            .query_row("SELECT COUNT(*) FROM audit_log", [], |r| r.get(0))
            .unwrap();
        assert_eq!(audit_count, 2000, "append_audit 应实时限制最多保留 2000 条");

        // 插入一条无 source_ref 的陈旧墓碑（40 天前）、一条带 source_ref 的防重导入墓碑（40 天前）和一条正常记忆
        db.connection
            .execute_batch(
                "INSERT INTO context_memories(id,scope_kind,scope_id,category,content,verification,source_kind,source_ref,revision,created_at,updated_at,deleted_at,seen_count)
                 VALUES
                   ('ctx-old-empty','device','d1','preference','','candidate','user_edit',NULL,2,10.0,100.0,100.0,1),
                   ('ctx-keep-ref','device','d1','preference','','candidate','legacy_nv10_import','nv10:d1',2,10.0,100.0,100.0,1),
                   ('ctx-live','device','d1','preference','保留正常记忆','confirmed','user_edit',NULL,1,10.0,10.0,NULL,1);",
            )
            .unwrap();

        let removed = db
            .prune_historical_records(40.0 * 86_400.0 + 200.0)
            .unwrap();
        assert!(removed >= 1);
        assert!(db.context_memory("ctx-old-empty").unwrap().is_none());
        assert!(
            db.context_source_seen("device", "d1", "nv10:d1").unwrap(),
            "带 source_ref 的防重导入墓碑不得被清理"
        );
        assert!(db.context_memory("ctx-live").unwrap().is_some());

        // 验证孤儿自动生成产物清理：保留仍在库中引用的文件与近期文件，只回收 7 天前已无引用的自动生成文件
        let temp = tempfile::tempdir().unwrap();
        let gen_dir = temp.path().join("generated_assets");
        std::fs::create_dir_all(&gen_dir).unwrap();
        let kept_by_ref = gen_dir.join("text-keep-ref.gcode");
        let kept_recent = gen_dir.join("text-keep-recent.png");
        let orphan_old = gen_dir.join("draw-orphan-old.gcode");
        let non_artifact = gen_dir.join("notes.txt");
        for p in [&kept_by_ref, &kept_recent, &orphan_old, &non_artifact] {
            std::fs::write(p, b"G0 X0 Y0\n").unwrap();
        }
        db.connection
            .execute(
                "INSERT INTO workflows(workflow_id,status,gcode_path,created_at,updated_at,payload)
                 VALUES('wf-ref','completed','generated_assets/text-keep-ref.gcode',10.0,10.0,'{\"image_file\":\"kept.png\"}')",
                [],
            )
            .unwrap();
        let now_file_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        // 模拟 now 在当前真实 mtime 的 8 天后：kept_by_ref 因在库中引用保留，orphan_old 被回收，notes.txt 非生成后缀保留
        let fake_future_now = now_file_secs + 8.0 * 86_400.0;
        let _ = db
            .prune_orphan_generated_files(&[gen_dir.as_path()], now_file_secs + 3600.0)
            .unwrap();
        assert!(orphan_old.exists(), "未满 7 天宽限期的文件不得清理");
        let cleaned = db
            .prune_orphan_generated_files(&[gen_dir.as_path()], fake_future_now)
            .unwrap();
        assert_eq!(
            cleaned, 2,
            "应只回收 2 个超期无引用生成产物 (kept_recent + orphan_old)"
        );
        assert!(kept_by_ref.exists(), "仍在 workflows 引用的文件必须保留");
        assert!(!orphan_old.exists(), "超期无引用的孤儿 .gcode 应被回收");
        assert!(non_artifact.exists(), "非生成产物后缀文件不得误删");
    }

    #[test]
    fn schema_v22_adds_simulated_and_bench_window_columns_to_voice_chat_logs_and_round_trips() {
        let db = RuntimeDb::open_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        db.append_voice_chat_log(&VoiceChatLogRecord {
            id: 0,
            at_ms: 1_790_000_001_000,
            device_id: "dev-sim".into(),
            session_id: "sess-sim".into(),
            turn: 1,
            raw_asr: "测试文字".into(),
            corrected_asr: "测试文字".into(),
            reply: "已收到".into(),
            spoken: "已收到".into(),
            tools_json: "[]".into(),
            outcome: "done".into(),
            truncated: false,
            tools_dropped: 0,
            simulated: true,
            bench_window: false,
            voice_to_voice_ms: None,
            audio_expected: Some(false),
        })
        .unwrap();
        db.append_voice_chat_log(&VoiceChatLogRecord {
            id: 0,
            at_ms: 1_790_000_002_000,
            device_id: "dev-bench".into(),
            session_id: "sess-bench".into(),
            turn: 2,
            raw_asr: "整体测试外放语音".into(),
            corrected_asr: "整体测试外放语音".into(),
            reply: "好的".into(),
            spoken: "好的".into(),
            tools_json: "[]".into(),
            outcome: "done".into(),
            truncated: false,
            tools_dropped: 0,
            simulated: true,
            bench_window: true,
            voice_to_voice_ms: Some(920),
            audio_expected: Some(true),
        })
        .unwrap();
        db.append_voice_chat_log(&VoiceChatLogRecord {
            id: 0,
            at_ms: 1_790_000_003_000,
            device_id: "dev-real".into(),
            session_id: "sess-real".into(),
            turn: 3,
            raw_asr: "真实说话".into(),
            corrected_asr: "真实说话".into(),
            reply: "好的".into(),
            spoken: "好的".into(),
            tools_json: "[]".into(),
            outcome: "done".into(),
            truncated: false,
            tools_dropped: 0,
            simulated: false,
            bench_window: false,
            voice_to_voice_ms: Some(1_180),
            audio_expected: Some(true),
        })
        .unwrap();
        let rows = db.list_voice_chat_logs(10).unwrap();
        assert_eq!(rows.len(), 3);
        assert!(!rows[0].simulated && !rows[0].bench_window);
        assert_eq!(rows[0].voice_to_voice_ms, Some(1_180));
        assert_eq!(rows[0].audio_expected, Some(true));
        assert!(rows[1].simulated && rows[1].bench_window);
        assert_eq!(rows[1].voice_to_voice_ms, Some(920));
        assert_eq!(rows[1].audio_expected, Some(true));
        assert!(rows[2].simulated && !rows[2].bench_window);
        assert_eq!(
            rows[2].voice_to_voice_ms, None,
            "未出声/文字注入记为空而非 0"
        );
        assert_eq!(rows[2].audio_expected, Some(false));
    }

    #[test]
    fn schema_v24_migrates_legacy_voice_chat_logs_with_null_audio_expected_and_round_trips() {
        let db = RuntimeDb::open_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);

        // 模拟迁移前的 v23 库：表无 audio_expected 列，且存有一条 2026-11-12 之前无 spoken 的旧记录
        db.connection
            .execute_batch(
                "DROP TABLE voice_chat_logs;
                 CREATE TABLE voice_chat_logs(
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   at_ms INTEGER NOT NULL,
                   device_id TEXT NOT NULL,
                   session_id TEXT NOT NULL,
                   turn INTEGER NOT NULL,
                   raw_asr TEXT NOT NULL,
                   corrected_asr TEXT NOT NULL,
                   reply TEXT NOT NULL,
                   spoken TEXT NOT NULL DEFAULT '',
                   tools_json TEXT NOT NULL DEFAULT '[]',
                   outcome TEXT NOT NULL,
                   truncated INTEGER NOT NULL DEFAULT 0 CHECK(truncated IN (0, 1)),
                   tools_dropped INTEGER NOT NULL DEFAULT 0,
                   simulated INTEGER NOT NULL DEFAULT 0 CHECK(simulated IN (0, 1)),
                   bench_window INTEGER NOT NULL DEFAULT 0 CHECK(bench_window IN (0, 1)),
                   voice_to_voice_ms INTEGER,
                   created_at REAL NOT NULL,
                   updated_at REAL NOT NULL
                 );
                 INSERT INTO voice_chat_logs(
                   at_ms, device_id, session_id, turn, raw_asr, corrected_asr, reply, spoken,
                   tools_json, outcome, truncated, tools_dropped, simulated, bench_window,
                   voice_to_voice_ms, created_at, updated_at
                 ) VALUES(
                   1788000000000, 'dev-old', 'sess-old', 1, '旧问题', '旧问题', '旧回复', '',
                   '[]', 'done', 0, 0, 0, 0, NULL, 1788000000.0, 1788000000.0
                 );
                 DELETE FROM schema_version WHERE version >= 24;",
            )
            .unwrap();
        assert_eq!(db.schema_version().unwrap(), 23);

        // 执行迁移并校验幂等性
        db.migrate().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        db.migrate().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);

        // 追加新记录：静音待机 Some(false) 与正常出声轮次 Some(true)
        db.append_voice_chat_log(&VoiceChatLogRecord {
            id: 0,
            at_ms: 1_790_000_010_000,
            device_id: "dev-silent".into(),
            session_id: "sess-silent".into(),
            turn: 2,
            raw_asr: "待机文字".into(),
            corrected_asr: "待机文字".into(),
            reply: "已记录".into(),
            spoken: String::new(),
            tools_json: "[]".into(),
            outcome: "done".into(),
            truncated: false,
            tools_dropped: 0,
            simulated: true,
            bench_window: false,
            voice_to_voice_ms: None,
            audio_expected: Some(false),
        })
        .unwrap();
        db.append_voice_chat_log(&VoiceChatLogRecord {
            id: 0,
            at_ms: 1_790_000_020_000,
            device_id: "dev-live".into(),
            session_id: "sess-live".into(),
            turn: 3,
            raw_asr: "现在几点".into(),
            corrected_asr: "现在几点".into(),
            reply: "下午两点。".into(),
            spoken: String::new(),
            tools_json: "[]".into(),
            outcome: "tts_failed".into(),
            truncated: false,
            tools_dropped: 0,
            simulated: false,
            bench_window: false,
            voice_to_voice_ms: None,
            audio_expected: Some(true),
        })
        .unwrap();

        let rows = db.list_voice_chat_logs(10).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].device_id, "dev-live");
        assert_eq!(rows[0].audio_expected, Some(true));
        assert_eq!(rows[1].device_id, "dev-silent");
        assert_eq!(rows[1].audio_expected, Some(false));
        assert_eq!(rows[2].device_id, "dev-old");
        assert_eq!(
            rows[2].audio_expected, None,
            "迁移前的旧记录 audio_expected 列为 NULL，读出必须为 None"
        );
    }
    fn chat_log(at_ms: i64, device: &str, raw: &str, reply: &str) -> VoiceChatLogRecord {
        VoiceChatLogRecord {
            at_ms,
            device_id: device.into(),
            session_id: "sess".into(),
            turn: 1,
            raw_asr: raw.into(),
            corrected_asr: raw.into(),
            reply: reply.into(),
            spoken: reply.into(),
            tools_json: "[]".into(),
            outcome: "done".into(),
            ..VoiceChatLogRecord::default()
        }
    }

    #[test]
    fn voice_chat_logs_are_not_capped_by_count_and_pages_walk_the_whole_history() {
        let db = RuntimeDb::open_memory().unwrap();
        // 超过旧的 500 条上限（以及状态页旧的 200 条读取上限）：全部保留，不被追加顺带删除
        for i in 0..650i64 {
            db.append_voice_chat_log(&chat_log(
                1_790_000_000_000 + i * 1000,
                "dev-a",
                &format!("第{i}句"),
                "好的",
            ))
            .unwrap();
        }
        let stats = db.voice_chat_log_stats(None).unwrap();
        assert_eq!(stats.count, 650, "追加不再按条数删旧记录");
        assert_eq!(stats.oldest_at_ms, Some(1_790_000_000_000));
        assert_eq!(stats.newest_at_ms, Some(1_790_000_000_000 + 649 * 1000));
        assert!(stats.approx_bytes > 650 * 100, "占用估算包含文本与行开销");
        // 启动时的定额清理也不再碰对话记录
        db.prune_historical_records(1.0e12).unwrap();
        assert_eq!(db.voice_chat_log_stats(None).unwrap().count, 650);

        // 游标翻页：每页 200 条，按 (at_ms, id) 倒序走完，不重不漏
        let mut seen = Vec::new();
        let mut before = None;
        loop {
            let page = db
                .search_voice_chat_logs(&VoiceChatLogQuery {
                    limit: 200,
                    before,
                    ..VoiceChatLogQuery::default()
                })
                .unwrap();
            if page.is_empty() {
                break;
            }
            let last = page.last().unwrap();
            before = Some((last.at_ms, last.id));
            seen.extend(page.iter().map(|r| r.id));
        }
        assert_eq!(seen.len(), 650);
        let mut sorted = seen.clone();
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        assert_eq!(seen, sorted, "最新的在前");
        assert_eq!(
            db.list_voice_chat_logs(10_000).unwrap().len(),
            VOICE_CHAT_LOGS_PAGE_MAX,
            "一页大小有上限，但不限保存总量"
        );
    }

    #[test]
    fn voice_chat_log_count_follows_the_same_conditions_as_search_and_ignores_limit() {
        let db = RuntimeDb::open_memory().unwrap();
        for i in 0..7i64 {
            let device = if i % 2 == 0 { "dev-a" } else { "dev-b" };
            db.append_voice_chat_log(&chat_log(
                1_790_000_000_000 + i * 1000,
                device,
                &format!("第{i}句"),
                "好的",
            ))
            .unwrap();
        }
        let count = |query: VoiceChatLogQuery| db.count_voice_chat_logs(&query).unwrap();
        assert_eq!(count(VoiceChatLogQuery::default()), 7);
        assert_eq!(
            count(VoiceChatLogQuery {
                limit: 2,
                ..VoiceChatLogQuery::default()
            }),
            7,
            "条数不受 limit 影响"
        );
        assert_eq!(
            count(VoiceChatLogQuery {
                device_ids: vec!["dev-a".into()],
                ..VoiceChatLogQuery::default()
            }),
            4
        );
        assert_eq!(
            count(VoiceChatLogQuery {
                text: "第3句".into(),
                ..VoiceChatLogQuery::default()
            }),
            1
        );
        let newest = db.list_voice_chat_logs(1).unwrap().remove(0);
        // 游标之前（不含游标那条）：与翻页同口径
        assert_eq!(
            count(VoiceChatLogQuery {
                before: Some((newest.at_ms, newest.id)),
                ..VoiceChatLogQuery::default()
            }),
            6
        );
        assert_eq!(
            count(VoiceChatLogQuery {
                before: Some((newest.at_ms, newest.id + 1)),
                ..VoiceChatLogQuery::default()
            }),
            7,
            "游标 id 加 1 就把最新一条也算进来"
        );
        // 快照上界：编号不超过 max_id，之后追加的记录不进来
        let snapshot = VoiceChatLogQuery {
            max_id: Some(newest.id),
            ..VoiceChatLogQuery::default()
        };
        db.append_voice_chat_log(&chat_log(
            1_790_000_000_500,
            "dev-a",
            "导出时才追加",
            "好的",
        ))
        .unwrap();
        assert_eq!(count(snapshot.clone()), 7, "上界之后追加的记录不计入");
        assert_eq!(count(VoiceChatLogQuery::default()), 8);
        assert_eq!(
            db.search_voice_chat_logs(&VoiceChatLogQuery {
                limit: 50,
                ..snapshot
            })
            .unwrap()
            .len(),
            7
        );
    }

    #[test]
    fn voice_chat_log_stats_bytes_count_utf8_bytes_not_characters() {
        let db = RuntimeDb::open_memory().unwrap();
        let mut row = chat_log(1_790_000_000_000, "d", "你好", "好");
        row.tools_json = "[]".into();
        row.session_id = "s".into();
        row.outcome = "ok".into();
        row.corrected_asr = String::new();
        row.spoken = String::new();
        db.append_voice_chat_log(&row).unwrap();
        let stats = db.voice_chat_log_stats(None).unwrap();
        // 字节数：你好 6 + 好 3 + [] 2 + ok 2 + d 1 + s 1 = 15，再加每行固定开销
        assert_eq!(stats.approx_bytes, 15 + 160);
    }

    #[test]
    fn voice_chat_log_search_matches_text_tools_device_and_treats_wildcards_literally() {
        let db = RuntimeDb::open_memory().unwrap();
        let mut with_tool = chat_log(1_790_000_001_000, "dev-a", "帮我刻字", "好的");
        with_tool.tools_json =
            r#"[{"name":"laser_workflow_tool","arguments":"{}","result":"ok"}]"#.into();
        db.append_voice_chat_log(&with_tool).unwrap();
        db.append_voice_chat_log(&chat_log(
            1_790_000_002_000,
            "dev-b",
            "今天天气",
            "晴 100% 的天",
        ))
        .unwrap();
        db.append_voice_chat_log(&chat_log(1_790_000_003_000, "dev-b", "Hello World", "hi"))
            .unwrap();
        let find = |text: &str, device_ids: &[&str]| {
            db.search_voice_chat_logs(&VoiceChatLogQuery {
                text: text.into(),
                device_ids: device_ids.iter().map(|s| (*s).to_owned()).collect(),
                limit: 50,
                ..VoiceChatLogQuery::default()
            })
            .unwrap()
            .into_iter()
            .map(|r| r.raw_asr)
            .collect::<Vec<_>>()
        };
        assert_eq!(find("刻字", &[]), ["帮我刻字"]);
        assert_eq!(find("laser_workflow", &[]), ["帮我刻字"], "工具名也能搜");
        assert_eq!(find("hello world", &[]), ["Hello World"], "英文不分大小写");
        assert_eq!(find("100%", &[]), ["今天天气"], "% 按字面匹配");
        assert!(find("%", &[]).len() == 1, "单个 % 只匹配含百分号的记录");
        assert_eq!(
            find("_", &[]),
            ["帮我刻字"],
            "_ 不当通配符：只有工具名里带下划线的那条"
        );
        assert_eq!(find("", &["dev-a"]), ["帮我刻字"], "按设备号精确匹配");
        assert_eq!(
            find("不存在的词", &["dev-a"]),
            ["帮我刻字"],
            "设备号与搜索词是“或”"
        );
        assert!(find("不存在的词", &[]).is_empty());
        assert_eq!(find("", &[]).len(), 3);
    }

    #[test]
    fn voice_chat_log_retention_prunes_by_age_throttles_and_counts_before_deleting() {
        let db = RuntimeDb::open_memory().unwrap();
        let day = 86_400_000i64;
        let now = 1_800_000_000_000i64;
        for (age_days, text) in [
            (400, "很久以前"),
            (100, "上个季度"),
            (20, "本月"),
            (0, "刚才"),
        ] {
            db.append_voice_chat_log(&chat_log(now - age_days * day, "dev-a", text, "好的"))
                .unwrap();
        }
        // 永久：什么也不删
        assert_eq!(db.prune_voice_chat_logs_if_due(now, None).unwrap(), 0);
        assert_eq!(db.voice_chat_log_stats(None).unwrap().count, 4);

        // 改短前的预估：与真正删除用同一条线
        let cutoff_90 = now - 90 * day;
        let preview = db.voice_chat_log_stats(Some(cutoff_90)).unwrap();
        assert_eq!(preview.count, 2);
        assert_eq!(preview.oldest_at_ms, Some(now - 400 * day));
        assert_eq!(
            db.voice_chat_log_stats(None).unwrap().count,
            4,
            "预估不删任何东西"
        );

        assert_eq!(
            db.prune_voice_chat_logs_if_due(now, Some(cutoff_90))
                .unwrap(),
            2
        );
        let left: Vec<String> = db
            .list_voice_chat_logs(10)
            .unwrap()
            .into_iter()
            .map(|r| r.raw_asr)
            .collect();
        assert_eq!(left, ["刚才", "本月"]);

        // 一小时内不重复检查：新追加的过期记录要等下一轮
        db.append_voice_chat_log(&chat_log(
            now - 200 * day,
            "dev-a",
            "补进来的旧记录",
            "好的",
        ))
        .unwrap();
        assert_eq!(
            db.prune_voice_chat_logs_if_due(now + 60_000, Some(cutoff_90))
                .unwrap(),
            0
        );
        assert_eq!(db.voice_chat_log_stats(None).unwrap().count, 3);
        assert_eq!(
            db.prune_voice_chat_logs_if_due(now + 3_600_001, Some(cutoff_90))
                .unwrap(),
            1,
            "满一小时后再检查"
        );

        // 删单条
        let id = db.list_voice_chat_logs(1).unwrap()[0].id;
        assert!(db.delete_voice_chat_log(id).unwrap());
        assert!(
            !db.delete_voice_chat_log(id).unwrap(),
            "已删除的再删返回 false"
        );
        assert_eq!(db.voice_chat_log_stats(None).unwrap().count, 1);
    }

    #[test]
    fn max_voice_chat_log_id_uses_primary_key_even_after_wall_clock_rollback() {
        let db = RuntimeDb::open_memory().unwrap();
        assert_eq!(db.max_voice_chat_log_id().unwrap(), None);
        for (expected_id, at_ms, text) in [
            (1, 100, "第一句"),
            (2, 300, "第二句"),
            (3, 200, "回拨后第三句"),
        ] {
            let inserted = db
                .append_voice_chat_log(&VoiceChatLogRecord {
                    at_ms,
                    device_id: "dev-a".into(),
                    session_id: "s1".into(),
                    turn: expected_id,
                    raw_asr: text.into(),
                    corrected_asr: text.into(),
                    reply: "好".into(),
                    outcome: "done".into(),
                    ..VoiceChatLogRecord::default()
                })
                .unwrap();
            assert_eq!(inserted, expected_id);
        }
        assert_eq!(
            db.list_voice_chat_logs(1).unwrap()[0].id,
            2,
            "按时间倒序首条是 at_ms=300 的 id=2"
        );
        assert_eq!(
            db.max_voice_chat_log_id().unwrap(),
            Some(3),
            "导出快照上界必须取真实最大编号 id=3"
        );
    }

    #[test]
    fn schema_v26_drops_legacy_jobs_and_text_tasks_on_upgrade_and_fresh_init() {
        // ① 全新初始化到当前版本（内存库与文件库）：不存在 jobs / text_tasks 及其历史索引，重跑迁移亦不重建
        let mem = RuntimeDb::open_memory().unwrap();
        assert_eq!(mem.schema_version().unwrap(), SCHEMA_VERSION);
        let count_legacy_objects = |db: &RuntimeDb| -> i64 {
            db.connection
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name IN ('jobs', 'text_tasks', 'jobs_updated', 'text_tasks_updated')",
                    [],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(count_legacy_objects(&mem), 0);
        mem.migrate().unwrap();
        assert_eq!(count_legacy_objects(&mem), 0);
        assert_eq!(mem.read_payload("jobs", "job_id", "j1").unwrap(), None);
        assert_eq!(
            mem.read_payload("text_tasks", "task_id", "t1").unwrap(),
            None
        );

        // ② 从 v25 旧库（jobs 与 text_tasks 各有测试行与索引）升级到 v26：两张表与索引全部删除，其他业务表完好无损
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("moss.sqlite");
        {
            let db = RuntimeDb::open(&db_path).unwrap();
            assert_eq!(count_legacy_objects(&db), 0);
            db.connection
                .execute_batch(
                    "CREATE TABLE text_tasks(
                       task_id TEXT PRIMARY KEY, status TEXT, text TEXT, material TEXT, thickness_mm REAL,
                       laser_mode TEXT, attempt_count INTEGER NOT NULL DEFAULT 0, task_dir TEXT,
                       stale INTEGER NOT NULL DEFAULT 0, created_at REAL NOT NULL, updated_at REAL NOT NULL,
                       payload TEXT NOT NULL
                     );
                     CREATE INDEX text_tasks_updated ON text_tasks(updated_at DESC);
                     CREATE TABLE jobs(
                       job_id TEXT PRIMARY KEY, workflow_id TEXT, transport TEXT NOT NULL DEFAULT '',
                       status TEXT NOT NULL, port TEXT, baudrate INTEGER, host TEXT,
                       http_port INTEGER, telnet_port INTEGER, timeout REAL, gcode_path TEXT,
                       expected_gcode_sha256 TEXT, process_id INTEGER, calibration_id TEXT,
                       created_at REAL NOT NULL, started_at REAL, finished_at REAL,
                       progress_lines INTEGER, progress_updated_at REAL, payload TEXT NOT NULL,
                       updated_at REAL NOT NULL DEFAULT 0
                     );
                     CREATE INDEX jobs_updated ON jobs(updated_at DESC);
                     INSERT INTO text_tasks(task_id, status, text, created_at, updated_at, payload)
                       VALUES ('tt-legacy', 'completed', '旧文字任务', 10.0, 10.0, '{}');
                     INSERT INTO jobs(job_id, status, created_at, updated_at, payload)
                       VALUES ('job-legacy', 'completed', 10.0, 10.0, '{}');
                     INSERT INTO workflows(workflow_id, status, created_at, updated_at, payload)
                       VALUES ('wf-keep', 'completed', 10.0, 10.0, '{\"workflow_id\":\"wf-keep\",\"status\":\"completed\"}');
                     INSERT INTO calibrations(calibration_id, status, created_at, updated_at, payload)
                       VALUES ('cal-keep', 'prepared', 10.0, 10.0, '{\"calibration_id\":\"cal-keep\",\"status\":\"prepared\"}');
                     INSERT INTO uploads(upload_id, path, sha256, size_bytes, created_at)
                       VALUES ('up-keep', 'uploads/sample.png', '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef', 64, 10.0);
                     DELETE FROM schema_version WHERE version >= 26;",
                )
                .unwrap();
            assert_eq!(db.schema_version().unwrap(), 25);
            assert_eq!(count_legacy_objects(&db), 4);
        }

        // 模拟启动打开 v25 旧库自动升级到 v26
        let upgraded = RuntimeDb::open(&db_path).unwrap();
        assert_eq!(upgraded.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(
            count_legacy_objects(&upgraded),
            0,
            "升级到 v26 后 jobs/text_tasks 表及其索引均应不存在"
        );
        assert_eq!(
            upgraded
                .read_payload("workflows", "workflow_id", "wf-keep")
                .unwrap()
                .unwrap()["status"],
            "completed"
        );
        assert_eq!(
            upgraded
                .read_payload("calibrations", "calibration_id", "cal-keep")
                .unwrap()
                .unwrap()["status"],
            "prepared"
        );
        assert_eq!(
            upgraded.lookup_job_ref_state("wf-keep"),
            Some(("completed".to_owned(), None))
        );
        assert_eq!(upgraded.lookup_job_ref_state("job-legacy"), None);
        let uploads_kept: i64 = upgraded
            .connection
            .query_row(
                "SELECT COUNT(*) FROM uploads WHERE upload_id='up-keep'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let materials_kept: i64 = upgraded
            .connection
            .query_row("SELECT COUNT(*) FROM material_params", [], |r| r.get(0))
            .unwrap();
        let ai_meta_kept: i64 = upgraded
            .connection
            .query_row("SELECT COUNT(*) FROM ai_registry_meta", [], |r| r.get(0))
            .unwrap();
        assert_eq!(uploads_kept, 1);
        assert_eq!(materials_kept, 12);
        assert_eq!(ai_meta_kept, 1);
        drop(upgraded);

        // 再次重开已是 v26 的文件库，确认不会重新建出旧表
        let reopened = RuntimeDb::open(&db_path).unwrap();
        assert_eq!(reopened.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(count_legacy_objects(&reopened), 0);
    }

    #[test]
    fn schema_v28_upgrades_legacy_standalone_slots_to_unbound() {
        use crate::provider_registry::{
            ALL_SLOT_KINDS, CreateProviderInput, create_provider, evaluate_registry_lifecycle,
            read_registry_snapshot, set_slot_binding,
        };
        use moss_ai_protocol::registry::{
            KeyRequirement, ModelSlotKind, ProviderProtocolFamily, RegistryLifecycleState,
            SlotBinding, SlotExtras,
        };

        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("v27_to_v28_slots.sqlite");

        // 构造 v27 库：1 个绑定中的 draw_image 槽，其余 7 个为 {"mode":"legacy_standalone"}
        {
            let db = RuntimeDb::open(&db_path).unwrap();
            let created = create_provider(
                &db,
                CreateProviderInput {
                    name: "v27 百炼".into(),
                    protocol: ProviderProtocolFamily::DashScope,
                    vendor_id: None,
                    region_id: None,
                    gateway_preset: None,
                    enabled: true,
                    base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
                    key_requirement: KeyRequirement::Required,
                    api_key: Some("sk-v27-keep".into()),
                    expected_registry_revision: 0,
                },
                1_000,
            )
            .unwrap();
            let prov = created.data.record;
            set_slot_binding(
                &db,
                ModelSlotKind::DrawImage,
                SlotBinding::RegistryRef {
                    provider_id: prov.id,
                    model_id: "qwen-image-2.0-pro".into(),
                    expected_binding_scope: prov.binding_scope,
                    extras: SlotExtras::default(),
                    fallback: None,
                },
                created.registry_revision,
                2_000,
            )
            .unwrap();
            db.connection
                .execute_batch(
                    "UPDATE ai_slots
                     SET binding_json = '{\"mode\":\"legacy_standalone\"}'
                     WHERE slot_kind != 'draw_image';
                     DELETE FROM schema_version WHERE version >= 28;",
                )
                .unwrap();
            assert_eq!(db.schema_version().unwrap(), 27);
        }

        // 重开触发 v27 -> v28+ 升级
        let upgraded = RuntimeDb::open(&db_path).unwrap();
        assert!(upgraded.schema_version().unwrap() >= 28);
        assert_eq!(upgraded.schema_version().unwrap(), SCHEMA_VERSION);

        let raw_draw_text: String = upgraded
            .connection
            .query_row(
                "SELECT binding_json FROM ai_slots WHERE slot_kind = 'draw_text'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(raw_draw_text, r#"{"mode":"unbound"}"#);

        let meta = evaluate_registry_lifecycle(&upgraded).unwrap();
        assert_eq!(meta.lifecycle, RegistryLifecycleState::RegistryActive);
        let snap = read_registry_snapshot(&upgraded).unwrap();
        for kind in ALL_SLOT_KINDS {
            if kind == ModelSlotKind::DrawImage {
                assert!(matches!(
                    snap.slots.get(kind.as_str()),
                    Some(SlotBinding::RegistryRef { .. })
                ));
            } else {
                assert_eq!(
                    snap.slots.get(kind.as_str()),
                    Some(&SlotBinding::Unbound {}),
                    "v28 升级后槽位 {} 应精确替换为 Unbound",
                    kind.as_str()
                );
            }
        }
    }

    #[test]
    fn schema_v28_keeps_malformed_legacy_slot_rows_untouched_and_registry_fails_closed() {
        use crate::provider_registry::{
            CreateProviderInput, ProviderRegistryError, create_provider,
            evaluate_registry_lifecycle,
        };
        use moss_ai_protocol::registry::{KeyRequirement, ProviderProtocolFamily};

        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("v27_to_v28_malformed.sqlite");

        // 构造 v27 库：含带空格的非精确旧 JSON 行与非法 JSON 坏行
        {
            let db = RuntimeDb::open(&db_path).unwrap();
            create_provider(
                &db,
                CreateProviderInput {
                    name: "v27 坏行库".into(),
                    protocol: ProviderProtocolFamily::OpenRouter,
                    vendor_id: None,
                    region_id: None,
                    gateway_preset: None,
                    enabled: true,
                    base_url: "https://openrouter.ai/api/v1".into(),
                    key_requirement: KeyRequirement::Required,
                    api_key: Some("sk-or-v27".into()),
                    expected_registry_revision: 0,
                },
                1_000,
            )
            .unwrap();
            db.connection
                .execute_batch(
                    "UPDATE ai_slots
                     SET binding_json = '{ \"mode\": \"legacy_standalone\" }'
                     WHERE slot_kind = 'draw_image';
                     UPDATE ai_slots
                     SET binding_json = '{not-valid-json'
                     WHERE slot_kind = 'draw_text';
                     UPDATE ai_slots
                     SET binding_json = '{\"mode\":\"legacy_standalone\"}'
                     WHERE slot_kind = 'voice_llm';
                     DELETE FROM schema_version WHERE version >= 28;",
                )
                .unwrap();
            assert_eq!(db.schema_version().unwrap(), 27);
        }

        // v28 升级不得因坏行而阻断启动（禁用 json_extract），精确匹配行升级，不规范旧行与坏行保持原样
        let upgraded = RuntimeDb::open(&db_path).unwrap();
        assert!(upgraded.schema_version().unwrap() >= 28);
        assert_eq!(upgraded.schema_version().unwrap(), SCHEMA_VERSION);

        let draw_image_raw: String = upgraded
            .connection
            .query_row(
                "SELECT binding_json FROM ai_slots WHERE slot_kind = 'draw_image'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let draw_text_raw: String = upgraded
            .connection
            .query_row(
                "SELECT binding_json FROM ai_slots WHERE slot_kind = 'draw_text'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let voice_llm_raw: String = upgraded
            .connection
            .query_row(
                "SELECT binding_json FROM ai_slots WHERE slot_kind = 'voice_llm'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(draw_image_raw, r#"{ "mode": "legacy_standalone" }"#);
        assert_eq!(draw_text_raw, "{not-valid-json");
        assert_eq!(voice_llm_raw, r#"{"mode":"unbound"}"#);

        // 账本生命周期校验必须严格判为 CorruptedOrInconsistent
        let err = evaluate_registry_lifecycle(&upgraded).unwrap_err();
        assert!(
            matches!(err, ProviderRegistryError::CorruptedOrInconsistent(_)),
            "不规范旧行与坏行必须导致账本 fail-closed: {err:?}"
        );
    }

    #[test]
    fn schema_v28_drops_ai_import_receipts_on_fresh_init_and_upgrade() {
        let count_receipts_table = |db: &RuntimeDb| -> i64 {
            db.connection
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'ai_import_receipts'",
                    [],
                    |r| r.get(0),
                )
                .unwrap()
        };

        // 1) 全新初始化即不存在 ai_import_receipts 表，重跑迁移亦不重建
        let mem = RuntimeDb::open_memory().unwrap();
        assert_eq!(mem.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(count_receipts_table(&mem), 0);
        mem.migrate().unwrap();
        assert_eq!(count_receipts_table(&mem), 0);

        // 2) 从存在 ai_import_receipts 表及数据的 v27 文件库升级到 v28：表被彻底删除
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("v27_to_v28_receipts.sqlite");
        {
            let db = RuntimeDb::open(&db_path).unwrap();
            db.connection
                .execute_batch(
                    "CREATE TABLE ai_import_receipts (
                         idempotency_key TEXT PRIMARY KEY,
                         snapshot_fingerprint TEXT NOT NULL,
                         result_json TEXT NOT NULL,
                         created_at_ms INTEGER NOT NULL
                     );
                     INSERT INTO ai_import_receipts(idempotency_key, snapshot_fingerprint, result_json, created_at_ms)
                     VALUES('idem-v27', 'fp', '{}', 1000);
                     DELETE FROM schema_version WHERE version >= 28;",
                )
                .unwrap();
            assert_eq!(db.schema_version().unwrap(), 27);
            assert_eq!(count_receipts_table(&db), 1);
        }

        let upgraded = RuntimeDb::open(&db_path).unwrap();
        assert!(upgraded.schema_version().unwrap() >= 28);
        assert_eq!(upgraded.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(count_receipts_table(&upgraded), 0);
        upgraded.migrate().unwrap();
        assert_eq!(count_receipts_table(&upgraded), 0);
    }
}
