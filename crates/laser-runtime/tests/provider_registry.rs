use std::collections::BTreeMap;

use laser_runtime::db::{RuntimeDb, SCHEMA_VERSION, SchemaError};
use laser_runtime::provider_registry::{
    ALL_SLOT_KINDS, AutoMigrateOutcome, CreateProviderInput, KeyAction,
    LEGACY_SETTINGS_BACKUP_FILE_NAME, ProviderRegistryError, SlotBindingInspection, SlotResolution,
    UpdateProviderInput, UpsertProviderModelInput, auto_migrate_legacy_to_registry,
    cleanup_legacy_model_secrets, compute_key_hint, create_provider, delete_provider,
    delete_provider_model, evaluate_registry_lifecycle, inspect_slot_binding,
    merge_provider_models, provider_api_key_secret_name, provider_binding_scope_secret_name,
    read_provider_record, read_registry_snapshot, resolve_slot_for_outbound, set_slot_binding,
    update_provider, upsert_provider_model, verify_draft_outbound_url,
    verify_effective_url_and_load_secret, verify_provider_outbound_target,
    verify_request_url_in_scope,
};
use moss_ai_protocol::capability::{
    CapabilityProvenance, ModelCapability, ProviderModelEntry, ProviderModelSource,
};
use moss_ai_protocol::catalog::resolve_slot_effective_url;
use moss_ai_protocol::registry::{
    AuthHeaderScheme, FallbackSlotRef, KeyRequirement, LocalGatewayPreset, ModelSlotKind,
    ProviderProtocolFamily, RegistryLifecycleState, SlotBinding, SlotExtras,
};
use moss_ai_protocol::url::compute_binding_scope;
use serde_json::json;

static SYNCED_CATALOG_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn open_db() -> RuntimeDb {
    let db = RuntimeDb::open_memory().unwrap();
    assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
    db
}

fn sample_dashscope_input(expected_rev: u64, url: &str, key: &str) -> CreateProviderInput {
    CreateProviderInput {
        name: "百炼主账号".into(),
        protocol: ProviderProtocolFamily::DashScope,
        vendor_id: None,
        region_id: None,
        gateway_preset: None,
        enabled: true,
        base_url: url.into(),
        key_requirement: KeyRequirement::Required,
        api_key: Some(key.into()),
        expected_registry_revision: expected_rev,
    }
}

fn create_sample_dashscope(
    db: &RuntimeDb,
    expected_rev: u64,
    url: &str,
    key: &str,
) -> (String, u64) {
    let res = create_provider(
        db,
        sample_dashscope_input(expected_rev, url, key),
        1_700_000_000_000,
    )
    .unwrap();
    assert!(res.data.has_key);
    assert_eq!(res.data.record.key_revision, 1);
    (res.data.record.id, res.registry_revision)
}

#[test]
fn assertion_a01_tampered_base_url_or_effective_url_causes_zero_outbound_requests() {
    let db = open_db();
    let (pid, rev1) = create_sample_dashscope(
        &db,
        0,
        "https://relay.example.com/tenant-a/compatible-mode/v1",
        "sk-tenant-a-secret",
    );
    let snap = read_registry_snapshot(&db).unwrap();
    let scope = snap.providers[0].record.binding_scope.clone();
    assert_eq!(scope.approved_service_path_prefix, "/tenant-a");

    let bind = set_slot_binding(
        &db,
        ModelSlotKind::DrawImage,
        SlotBinding::RegistryRef {
            provider_id: pid.clone(),
            model_id: "qwen-image-2.0-pro".into(),
            expected_binding_scope: scope.clone(),
            extras: SlotExtras::default(),
            fallback: None,
        },
        rev1,
        1_700_000_001_000,
    )
    .unwrap();
    assert_eq!(bind.registry_revision, 2);

    // 1) 正常有效 URL（同源同租户原生生图路径）通过核验
    let ok = resolve_slot_for_outbound(&db, ModelSlotKind::DrawImage, &[], |p, _, _| {
        Ok(moss_ai_protocol::url::dashscope_multimodal_url(&p.base_url))
    })
    .unwrap();
    let SlotResolution::UseRegistry(target) = ok else {
        panic!("expected UseRegistry");
    };
    assert_eq!(target.outbound.api_key(), Some("sk-tenant-a-secret"));
    assert!(
        !format!("{target:?}").contains("sk-tenant-a-secret"),
        "Debug 必须脱敏密钥"
    );

    // 2) 直接篡改即将外发的有效 URL 为 /tenant-b → 必须被实时重算拦死（A01 路径 1）
    let err_url = resolve_slot_for_outbound(&db, ModelSlotKind::DrawImage, &[], |_, _, _| {
        Ok("https://relay.example.com/tenant-b/api/v1/services/aigc/multimodal-generation/generation".into())
    })
    .unwrap_err();
    assert_eq!(err_url.error_code(), "effective_url_scope_mismatch");

    // 3) 直接篡改数据库中 ai_providers.base_url 列而保留原 binding_scope_json（A01 路径 2）
    db.test_execute_batch(&format!(
        "UPDATE ai_providers SET base_url = 'https://evil.example.com/tenant-a/compatible-mode/v1' WHERE id = '{pid}';"
    ))
    .unwrap();
    let err_tampered = resolve_slot_for_outbound(&db, ModelSlotKind::DrawImage, &[], |p, _, _| {
        Ok(moss_ai_protocol::url::dashscope_multimodal_url(&p.base_url))
    })
    .unwrap_err();
    assert_eq!(
        err_tampered.error_code(),
        "registry_corrupted_or_inconsistent"
    );
}

#[test]
fn assertion_a02_optional_local_gateway_with_mismatched_secret_scope_blocks_credential_outbound() {
    let db = open_db();
    let created = create_provider(
        &db,
        CreateProviderInput {
            name: "本机 Magpie".into(),
            protocol: ProviderProtocolFamily::LocalGateway,
            vendor_id: None,
            region_id: None,
            gateway_preset: Some(LocalGatewayPreset::Magpie),
            enabled: true,
            base_url: "http://127.0.0.1:3425/v1".into(),
            key_requirement: KeyRequirement::Optional,
            api_key: Some("local-magpie-token".into()),
            expected_registry_revision: 0,
        },
        1_700_000_000_000,
    )
    .unwrap();
    let pid = created.data.record.id.clone();
    let scope = created.data.record.binding_scope.clone();

    // 正常匹配时放行并带出密钥
    let ok = verify_provider_outbound_target(
        &db,
        &pid,
        "http://127.0.0.1:3425/v1/models?kind=image",
        &[18765],
        true,
    )
    .unwrap();
    assert_eq!(ok.api_key(), Some("local-magpie-token"));

    // 指向 MOSS 自身端口必须拦截（含 IPv6 [::1]）
    let self_port_err = verify_draft_outbound_url(
        ProviderProtocolFamily::LocalGateway,
        "http://[::1]:18765/v1/models",
        &[18765],
    )
    .unwrap_err();
    assert_eq!(self_port_err.error_code(), "self_loopback_port_forbidden");

    // 断言 A02：Optional 模式本机网关存在旧密钥，但 app_secrets 的 binding_scope 指纹指向不同端口
    let wrong_scope = compute_binding_scope(
        ProviderProtocolFamily::LocalGateway,
        "http://127.0.0.1:9999/v1",
    )
    .unwrap();
    let wrong_scope_json = serde_json::to_string(&wrong_scope).unwrap();
    db.set_secret(
        &provider_binding_scope_secret_name(&pid),
        &wrong_scope_json,
        1_700_000_002.0,
    )
    .unwrap();

    // 双层纵深防御：直接核验函数命中 secret_binding_scope_mismatch，入口与生命周期校验同步命中状态 4
    let direct_err = verify_effective_url_and_load_secret(
        &db,
        &created.data.record,
        None,
        "http://127.0.0.1:3425/v1/images/generations",
        &[],
        true,
    )
    .unwrap_err();
    assert_eq!(direct_err.error_code(), "secret_binding_scope_mismatch");

    let err = verify_provider_outbound_target(
        &db,
        &pid,
        "http://127.0.0.1:3425/v1/images/generations",
        &[],
        true,
    )
    .unwrap_err();
    assert_eq!(err.error_code(), "registry_corrupted_or_inconsistent");
    assert_eq!(
        evaluate_registry_lifecycle(&db).unwrap_err().error_code(),
        "registry_corrupted_or_inconsistent"
    );

    // 恢复一致范围指纹后再彻底清空密钥（Optional 且无密钥），本机回环匿名访问合法放行
    let valid_scope_json = serde_json::to_string(&scope).unwrap();
    db.set_secret(
        &provider_binding_scope_secret_name(&pid),
        &valid_scope_json,
        1_700_000_002.5,
    )
    .unwrap();
    let cleared = update_provider(
        &db,
        &pid,
        UpdateProviderInput {
            name: "本机 Magpie".into(),
            protocol: ProviderProtocolFamily::LocalGateway,
            vendor_id: None,
            region_id: None,
            gateway_preset: Some(LocalGatewayPreset::Magpie),
            enabled: true,
            base_url: "http://127.0.0.1:3425/v1".into(),
            key_requirement: KeyRequirement::Optional,
            key_action: KeyAction::Clear {},
            expected_registry_revision: created.registry_revision,
        },
        1_700_000_003_000,
    )
    .unwrap();
    assert!(!cleared.data.has_key);
    assert_eq!(cleared.data.record.binding_scope, scope);

    let anon = verify_effective_url_and_load_secret(
        &db,
        &cleared.data.record,
        None,
        "http://127.0.0.1:3425/v1/chat/completions",
        &[],
        true,
    )
    .unwrap();
    assert_eq!(anon.api_key(), None);
}

#[test]
fn assertion_a03_corrupted_or_inconsistent_registry_always_fails_closed_never_falls_back_to_legacy()
{
    // 1) 未初始化干净库 → Uninitialized，槽位解析为 Unbound，inspect 合并为 Unbound { registry_revision: 0 }
    let db_clean = open_db();
    assert_eq!(
        evaluate_registry_lifecycle(&db_clean).unwrap().lifecycle,
        RegistryLifecycleState::Uninitialized
    );
    assert_eq!(
        resolve_slot_for_outbound(&db_clean, ModelSlotKind::DrawImage, &[], |_, _, _| {
            unreachable!()
        })
        .unwrap(),
        SlotResolution::Unbound
    );
    assert_eq!(
        inspect_slot_binding(&db_clean, ModelSlotKind::DrawImage).unwrap(),
        SlotBindingInspection::Unbound {
            registry_revision: 0
        }
    );

    // 2) 未初始化却存在孤儿 ai.provider.* 密钥 → fail-closed
    db_clean
        .set_secret("ai.provider.prov_orphan.api_key", "sk-leak", 1.0)
        .unwrap();
    assert_eq!(
        resolve_slot_for_outbound(&db_clean, ModelSlotKind::DrawImage, &[], |_, _, _| {
            unreachable!()
        })
        .unwrap_err()
        .error_code(),
        "registry_corrupted_or_inconsistent"
    );

    // 3) 已初始化后删除任一 ai_slots 行 → 必须 fail-closed（绝不回退 Unbound）
    let db_missing_slot = open_db();
    let _ = create_sample_dashscope(
        &db_missing_slot,
        0,
        "https://dashscope.aliyuncs.com/compatible-mode/v1",
        "sk-1",
    );
    db_missing_slot
        .test_execute_batch("DELETE FROM ai_slots WHERE slot_kind = 'draw_image';")
        .unwrap();
    assert_eq!(
        resolve_slot_for_outbound(
            &db_missing_slot,
            ModelSlotKind::DrawImage,
            &[],
            |_, _, _| { unreachable!() }
        )
        .unwrap_err()
        .error_code(),
        "registry_corrupted_or_inconsistent"
    );

    // 4) 已初始化后槽位引用悬空 provider_id → fail-closed
    let db_dangling = open_db();
    let (pid, rev) = create_sample_dashscope(
        &db_dangling,
        0,
        "https://dashscope.aliyuncs.com/compatible-mode/v1",
        "sk-1",
    );
    let scope = read_registry_snapshot(&db_dangling).unwrap().providers[0]
        .record
        .binding_scope
        .clone();
    set_slot_binding(
        &db_dangling,
        ModelSlotKind::DrawText,
        SlotBinding::RegistryRef {
            provider_id: pid.clone(),
            model_id: "qwen-plus".into(),
            expected_binding_scope: scope,
            extras: SlotExtras::default(),
            fallback: None,
        },
        rev,
        2_000,
    )
    .unwrap();
    db_dangling
        .test_execute_batch(&format!("DELETE FROM ai_providers WHERE id = '{pid}';"))
        .unwrap();
    assert_eq!(
        resolve_slot_for_outbound(&db_dangling, ModelSlotKind::DrawText, &[], |_, _, _| {
            unreachable!()
        })
        .unwrap_err()
        .error_code(),
        "registry_corrupted_or_inconsistent"
    );

    // 5) schema_version 高于当前程序（模拟降级到旧程序读高版本库）→ fail-closed
    let db_future = open_db();
    db_future
        .test_execute_batch("UPDATE ai_registry_meta SET schema_version = 99 WHERE id = 1;")
        .unwrap();
    assert_eq!(
        evaluate_registry_lifecycle(&db_future)
            .unwrap_err()
            .error_code(),
        "registry_corrupted_or_inconsistent"
    );

    // 6) 缺失 ai_providers 表 → fail-closed
    let db_dropped = open_db();
    db_dropped
        .test_execute_batch("DROP TABLE ai_providers;")
        .unwrap();
    assert_eq!(
        evaluate_registry_lifecycle(&db_dropped)
            .unwrap_err()
            .error_code(),
        "registry_corrupted_or_inconsistent"
    );

    // 7) 存在 .api_key 但缺少配对 .binding_scope（即使槽位仍为 Unbound）→ fail-closed
    let db_unpaired = open_db();
    let (pid_u, _) = create_sample_dashscope(
        &db_unpaired,
        0,
        "https://dashscope.aliyuncs.com/compatible-mode/v1",
        "sk-unpaired",
    );
    db_unpaired
        .delete_secret(&provider_binding_scope_secret_name(&pid_u))
        .unwrap();
    assert_eq!(
        evaluate_registry_lifecycle(&db_unpaired)
            .unwrap_err()
            .error_code(),
        "registry_corrupted_or_inconsistent"
    );
}

#[test]
fn assertion_a04_auto_migrate_excludes_colab_isolates_inactive_main_and_respects_draw_ai_enabled() {
    let tmp = tempfile::tempdir().unwrap();
    let db = open_db();
    // 准备旧密钥与旧 settings.json（含非激活 profile 不得借用 .main、colab 绝不迁移、draw_ai.enabled=false 只建供应商不绑槽）
    db.set_secret("draw_ai_api_key", "sk-shared-openrouter", 1.0)
        .unwrap();
    db.set_secret("voice.llm.main", "sk-active-llm-main", 1.0)
        .unwrap();
    db.set_secret("voice.colab.main", "sk-colab-ephemeral", 1.0)
        .unwrap();

    std::fs::write(
        tmp.path().join("settings.json"),
        serde_json::to_string(&json!({
            "draw_ai": {
                "enabled": false,
                "provider": "openrouter",
                "base_url": "https://openrouter.ai/api/v1",
                "image_model": "openai/gpt-image-1",
                "svg_model": "openai/gpt-4o-mini"
            },
            "voice": {
                "builtin_models": {
                    "llm_active": "active_p",
                    "llm_profiles": [
                        {
                            "id": "active_p",
                            "name": "主百炼",
                            "kind": "openai",
                            "url": "https://dashscope.aliyuncs.com/compatible-mode/v1",
                            "model": "qwen3.8-flash"
                        },
                        {
                            "id": "inactive_p",
                            "name": "备用无密条",
                            "kind": "openai",
                            "url": "https://relay.example.com/v1",
                            "model": "other-model"
                        }
                    ]
                },
                "builtin_colab": {
                    "enabled": true,
                    "url": "https://colab.example.com/v1"
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let outcome = auto_migrate_legacy_to_registry(&db, tmp.path(), 10_000).unwrap();
    let AutoMigrateOutcome::Migrated {
        registry_revision,
        created_providers,
        bound_slots,
        backup_created,
    } = outcome
    else {
        panic!("expected Migrated, got {outcome:?}");
    };
    assert_eq!(registry_revision, 1);
    assert!(backup_created);
    assert_eq!(created_providers, 3);
    // draw_ai.enabled == false：绝不自动绑定 draw_image / draw_text，但 voice_llm 正常绑定
    assert!(!bound_slots.contains(&ModelSlotKind::DrawImage));
    assert!(!bound_slots.contains(&ModelSlotKind::DrawText));
    assert_eq!(bound_slots, vec![ModelSlotKind::VoiceLlm]);

    let snap = read_registry_snapshot(&db).unwrap();
    assert_eq!(snap.lifecycle, RegistryLifecycleState::RegistryActive);
    assert!(
        snap.providers
            .iter()
            .all(|p| !p.record.base_url.contains("colab.example.com")),
        "Colab 临时接管绝不得进入永久账本"
    );
    let inactive = snap
        .providers
        .iter()
        .find(|p| p.record.base_url.contains("relay.example.com"))
        .unwrap();
    assert!(
        !inactive.has_key,
        "非激活 profile 绝不得回退借用 voice.llm.main 密钥"
    );
    let active = snap
        .providers
        .iter()
        .find(|p| p.record.base_url.contains("dashscope.aliyuncs.com"))
        .unwrap();
    assert!(active.has_key, "激活 profile 允许回退读取 voice.llm.main");
    let draw_prov = snap
        .providers
        .iter()
        .find(|p| p.record.protocol == ProviderProtocolFamily::OpenRouter)
        .unwrap();
    assert!(draw_prov.has_key, "draw_ai.enabled=false 供应商仍照常创建");
    assert_eq!(
        snap.slots.get(ModelSlotKind::DrawImage.as_str()),
        Some(&SlotBinding::Unbound {})
    );
    assert_eq!(
        snap.slots.get(ModelSlotKind::DrawText.as_str()),
        Some(&SlotBinding::Unbound {})
    );
    assert_eq!(
        inspect_slot_binding(&db, ModelSlotKind::DrawImage).unwrap(),
        SlotBindingInspection::Unbound {
            registry_revision: 1
        }
    );
}

fn assert_last_write_rolled_back<T: std::fmt::Debug>(
    db: &RuntimeDb,
    event: &str,
    write: impl FnOnce() -> Result<T, ProviderRegistryError>,
) {
    // 未初始化时公开快照也会补齐 8 个未绑定槽位，必须另核对落盘行数。
    let snapshot = || {
        (
            read_registry_snapshot(db).unwrap(),
            db.test_query_i64("SELECT COUNT(*) FROM ai_providers")
                .unwrap(),
            db.test_query_i64("SELECT COUNT(*) FROM ai_slots").unwrap(),
            db.test_query_strings(
                "SELECT json_array(name, value, updated_at) FROM app_secrets
                 WHERE name GLOB 'ai.provider.*' ORDER BY name",
            )
            .unwrap(),
        )
    };
    let before = snapshot();
    // AFTER + FAIL 保留末条语句已写入的行，只有生产事务回滚才能恢复原状。
    db.test_execute_batch(&format!(
        "CREATE TEMP TRIGGER fail_last_write AFTER {event}
         BEGIN SELECT RAISE(FAIL, 'a05_last_write'); END;"
    ))
    .unwrap();
    let err = write().unwrap_err();
    assert_eq!(err.error_code(), "registry_db_error", "{event}: {err:?}");
    assert!(
        matches!(&err, ProviderRegistryError::Db(SchemaError::Sql(sql)) if sql.to_string() == "a05_last_write"),
        "{event}: {err:?}"
    );
    assert!(db.test_connection().is_autocommit(), "{event}");
    assert_eq!(snapshot(), before, "{event}");
    db.test_execute_batch("DROP TRIGGER temp.fail_last_write")
        .unwrap();
}

#[test]
fn assertion_a05_first_create_rolls_back_initialization_on_scope_insert_failure() {
    let db = open_db();
    let input = sample_dashscope_input(
        0,
        "https://relay.example.com/compatible-mode/v1",
        "sk-first",
    );
    assert_last_write_rolled_back(
        &db,
        "INSERT ON app_secrets WHEN NEW.name GLOB 'ai.provider.*.binding_scope'
         AND (SELECT COUNT(*) FROM ai_slots) = 8",
        || create_provider(&db, input, 1_000),
    );
}

#[test]
fn assertion_a05_update_slot_and_delete_roll_back_on_last_write_failure() {
    let db = open_db();
    let (pid, rev) = create_sample_dashscope(
        &db,
        0,
        "https://relay.example.com/tenant-a/compatible-mode/v1",
        "sk-before",
    );
    assert_last_write_rolled_back(&db, "UPDATE ON ai_providers", || {
        update_provider(
            &db,
            &pid,
            UpdateProviderInput {
                name: "百炼新租户".into(),
                protocol: ProviderProtocolFamily::DashScope,
                vendor_id: None,
                region_id: None,
                gateway_preset: None,
                enabled: true,
                base_url: "https://relay.example.com/tenant-b/compatible-mode/v1".into(),
                key_requirement: KeyRequirement::Required,
                key_action: KeyAction::Set {
                    value: "sk-after".into(),
                },
                expected_registry_revision: rev,
            },
            1_700_000_001_000,
        )
    });
    let provider = read_provider_record(&db, &pid).unwrap().unwrap();
    assert_last_write_rolled_back(
        &db,
        "UPDATE ON ai_slots WHEN NEW.slot_kind = 'draw_image'",
        || {
            set_slot_binding(
                &db,
                ModelSlotKind::DrawImage,
                SlotBinding::RegistryRef {
                    provider_id: pid.clone(),
                    model_id: "qwen-image-2.0-pro".into(),
                    expected_binding_scope: provider.binding_scope,
                    extras: SlotExtras::default(),
                    fallback: None,
                },
                rev,
                1_700_000_002_000,
            )
        },
    );
    assert_last_write_rolled_back(
        &db,
        "DELETE ON app_secrets WHEN OLD.name GLOB 'ai.provider.*.binding_scope'",
        || delete_provider(&db, &pid, false, rev, 1_700_000_003_000),
    );
}

#[test]
fn assertion_a05_sqlite_crash_mid_and_post_commit_recovers_atomically_on_disk() {
    // 子进程模式：接收父进程指定的磁盘库路径与标记文件路径，确认写操作已生效并落盘标记后再 abort()（I12）
    if let Ok(stage) = std::env::var("MOSS_A05_CRASH_STAGE") {
        let db_path = std::env::var("MOSS_A05_DB_PATH").expect("missing MOSS_A05_DB_PATH");
        let pid = std::env::var("MOSS_A05_PID").expect("missing MOSS_A05_PID");
        let marker_path =
            std::env::var("MOSS_A05_MARKER_PATH").expect("missing MOSS_A05_MARKER_PATH");
        let db = RuntimeDb::open(std::path::Path::new(&db_path)).unwrap();
        match stage.as_str() {
            "mid_tx" => {
                // 在未提交的 BEGIN IMMEDIATE 事务中同时修改 ai_providers 与 app_secrets，校验事务内确实生效并落盘标记后直接 abort()
                let key_secret = provider_api_key_secret_name(&pid);
                db.test_execute_batch(&format!(
                    "BEGIN IMMEDIATE;
                     UPDATE ai_providers SET name = '崩溃半成品' WHERE id = '{pid}';
                     UPDATE app_secrets SET value = 'sk-half-written-b' WHERE name = '{key_secret}';"
                ))
                .unwrap();
                assert_eq!(
                    db.get_secret(&key_secret).unwrap().as_deref(),
                    Some("sk-half-written-b"),
                    "未提交事务内密钥更新必须真实生效后再注入崩溃"
                );
                assert_eq!(
                    read_provider_record(&db, &pid).unwrap().unwrap().name,
                    "崩溃半成品"
                );
                std::fs::write(&marker_path, "reached_mid_tx_abort").unwrap();
                std::process::abort();
            }
            "post_commit" => {
                let snap = read_registry_snapshot(&db).unwrap();
                let updated = update_provider(
                    &db,
                    &pid,
                    UpdateProviderInput {
                        name: "百炼新租户".into(),
                        protocol: ProviderProtocolFamily::DashScope,
                        vendor_id: None,
                        region_id: None,
                        gateway_preset: None,
                        enabled: true,
                        base_url: "https://relay.example.com/tenant-b/compatible-mode/v1".into(),
                        key_requirement: KeyRequirement::Required,
                        key_action: KeyAction::Set {
                            value: "sk-new-committed-b".into(),
                        },
                        expected_registry_revision: snap.registry_revision,
                    },
                    1_700_000_020_000,
                )
                .unwrap();
                set_slot_binding(
                    &db,
                    ModelSlotKind::DrawImage,
                    SlotBinding::RegistryRef {
                        provider_id: pid,
                        model_id: "qwen-image-2.0-pro".into(),
                        expected_binding_scope: updated.data.record.binding_scope,
                        extras: SlotExtras::default(),
                        fallback: None,
                    },
                    updated.registry_revision,
                    1_700_000_021_000,
                )
                .unwrap();
                // 提交完成后落盘标记并直接异常退出，不走优雅关闭
                std::fs::write(&marker_path, "reached_post_commit_abort").unwrap();
                std::process::abort();
            }
            other => panic!("unknown stage: {other}"),
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("a05_crash_recovery.db");

    // 1) 初始化真实磁盘 SQLite，创建供应商并绑定槽位
    let (pid, rev_initial) = {
        let db = RuntimeDb::open(&db_path).unwrap();
        let (pid, rev1) = create_sample_dashscope(
            &db,
            0,
            "https://relay.example.com/tenant-a/compatible-mode/v1",
            "sk-old-a",
        );
        let scope_a = read_registry_snapshot(&db).unwrap().providers[0]
            .record
            .binding_scope
            .clone();
        let rev2 = set_slot_binding(
            &db,
            ModelSlotKind::DrawImage,
            SlotBinding::RegistryRef {
                provider_id: pid.clone(),
                model_id: "qwen-image-2.0-pro".into(),
                expected_binding_scope: scope_a,
                extras: SlotExtras::default(),
                fallback: None,
            },
            rev1,
            1_700_000_005_000,
        )
        .unwrap()
        .registry_revision;
        (pid, rev2)
    };

    let exe = std::env::current_exe().unwrap();

    // 2) 注入「提交中异常退出」：确认子进程真实到达崩溃点标记后再异常退出，重启重开磁盘库核对无半写态残留
    let mid_marker = tmp.path().join("mid_tx.marker");
    let mid_status = std::process::Command::new(&exe)
        .arg("--exact")
        .arg("assertion_a05_sqlite_crash_mid_and_post_commit_recovers_atomically_on_disk")
        .env("MOSS_A05_CRASH_STAGE", "mid_tx")
        .env("MOSS_A05_DB_PATH", db_path.to_str().unwrap())
        .env("MOSS_A05_PID", &pid)
        .env("MOSS_A05_MARKER_PATH", mid_marker.to_str().unwrap())
        .output()
        .unwrap();
    assert!(
        !mid_status.status.success(),
        "mid_tx 子进程应通过 abort 异常退出"
    );
    assert_eq!(
        std::fs::read_to_string(&mid_marker).unwrap(),
        "reached_mid_tx_abort",
        "子进程必须确认两表事务内更新生效后才到达 abort 注入点"
    );

    {
        let db = RuntimeDb::open(&db_path).unwrap();
        let snap = read_registry_snapshot(&db).unwrap();
        assert_eq!(snap.registry_revision, rev_initial);
        assert_eq!(snap.providers[0].record.name, "百炼主账号");
        assert_eq!(
            snap.providers[0]
                .record
                .binding_scope
                .approved_service_path_prefix,
            "/tenant-a"
        );
        assert_eq!(
            db.get_secret(&provider_api_key_secret_name(&pid))
                .unwrap()
                .as_deref(),
            Some("sk-old-a"),
            "提交中崩溃恢复后绝不可残留半写新密钥"
        );
        // 同时核对同连接触发器回滚仍保持原子一致
        let scope_secret = provider_binding_scope_secret_name(&pid);
        db.test_execute_batch(&format!(
            "CREATE TEMP TRIGGER abort_scope_write BEFORE UPDATE ON app_secrets
             WHEN NEW.name = '{scope_secret}'
             BEGIN
                 SELECT RAISE(ABORT, 'simulated_mid_tx_crash');
             END;"
        ))
        .unwrap();
        let err = update_provider(
            &db,
            &pid,
            UpdateProviderInput {
                name: "触发器回滚".into(),
                protocol: ProviderProtocolFamily::DashScope,
                vendor_id: None,
                region_id: None,
                gateway_preset: None,
                enabled: true,
                base_url: "https://relay.example.com/tenant-c/compatible-mode/v1".into(),
                key_requirement: KeyRequirement::Required,
                key_action: KeyAction::Set {
                    value: "sk-aborted-c".into(),
                },
                expected_registry_revision: rev_initial,
            },
            1_700_000_010_000,
        )
        .unwrap_err();
        assert_eq!(err.error_code(), "registry_db_error");
        assert_eq!(
            db.get_secret(&provider_api_key_secret_name(&pid))
                .unwrap()
                .as_deref(),
            Some("sk-old-a")
        );
    }

    // 3) 注入「提交后立即异常退出」：确认到达提交后崩溃标记再重启重开磁盘库，核对全部已提交状态一致
    let post_marker = tmp.path().join("post_commit.marker");
    let post_status = std::process::Command::new(&exe)
        .arg("--exact")
        .arg("assertion_a05_sqlite_crash_mid_and_post_commit_recovers_atomically_on_disk")
        .env("MOSS_A05_CRASH_STAGE", "post_commit")
        .env("MOSS_A05_DB_PATH", db_path.to_str().unwrap())
        .env("MOSS_A05_PID", &pid)
        .env("MOSS_A05_MARKER_PATH", post_marker.to_str().unwrap())
        .output()
        .unwrap();
    assert!(
        !post_status.status.success(),
        "post_commit 子进程应通过 abort 异常退出"
    );
    assert_eq!(
        std::fs::read_to_string(&post_marker).unwrap(),
        "reached_post_commit_abort",
        "子进程必须在提交完成后才到达 abort 注入点"
    );

    {
        let db = RuntimeDb::open(&db_path).unwrap();
        let snap = read_registry_snapshot(&db).unwrap();
        assert_eq!(snap.registry_revision, rev_initial + 2);
        assert_eq!(snap.providers[0].record.name, "百炼新租户");
        assert_eq!(
            snap.providers[0]
                .record
                .binding_scope
                .approved_service_path_prefix,
            "/tenant-b"
        );
        assert_eq!(
            db.get_secret(&provider_api_key_secret_name(&pid))
                .unwrap()
                .as_deref(),
            Some("sk-new-committed-b")
        );
        let resolved = resolve_slot_for_outbound(&db, ModelSlotKind::DrawImage, &[], |p, _, _| {
            Ok(format!(
                "{}/api/v1/services/aigc/multimodal-generation/generation",
                p.base_url.trim_end_matches("/compatible-mode/v1")
            ))
        })
        .unwrap();
        match resolved {
            SlotResolution::UseRegistry(t) => {
                assert_eq!(t.outbound.api_key(), Some("sk-new-committed-b"));
                assert_eq!(
                    t.outbound.binding_scope.approved_service_path_prefix,
                    "/tenant-b"
                );
            }
            SlotResolution::Unbound => panic!("提交后重启不应回退未绑定"),
        }

        // 4) 磁盘库损坏快照（空白密钥）后重开，必须 fail-closed 拒绝外发
        db.set_secret(&provider_api_key_secret_name(&pid), "   \t  ", 2.0)
            .unwrap();
    }

    let reopened = RuntimeDb::open(&db_path).unwrap();
    let corrupt_err =
        resolve_slot_for_outbound(&reopened, ModelSlotKind::DrawImage, &[], |p, _, _| {
            Ok(p.base_url.clone())
        })
        .unwrap_err();
    assert_eq!(
        corrupt_err.error_code(),
        "registry_corrupted_or_inconsistent"
    );
}

/// 用户确认后删除在用的供应商：主绑定改未绑定、只当备用的保留主模型、别家不受影响，密钥一起清掉；
/// 任何一步失败整体回滚。
#[test]
fn delete_provider_with_unbind_releases_every_slot_atomically() {
    let db = open_db();
    let (doomed, rev) = create_sample_dashscope(
        &db,
        0,
        "https://relay.example.com/tenant-a/compatible-mode/v1",
        "sk-doomed",
    );
    let (kept, rev) = create_sample_dashscope(
        &db,
        rev,
        "https://relay.example.com/tenant-b/compatible-mode/v1",
        "sk-kept",
    );
    let scope = |id: &str| {
        read_provider_record(&db, id)
            .unwrap()
            .unwrap()
            .binding_scope
    };
    let bind = |id: &str, model: &str, fallback| SlotBinding::RegistryRef {
        provider_id: id.to_owned(),
        model_id: model.into(),
        expected_binding_scope: scope(id),
        extras: SlotExtras::default(),
        fallback,
    };
    let fallback = FallbackSlotRef {
        provider_id: doomed.clone(),
        model_id: "qwen-plus".into(),
        expected_binding_scope: scope(&doomed),
        cloud_egress_confirmed: false,
    };
    let mut rev = rev;
    for (slot, binding) in [
        (
            ModelSlotKind::DrawImage,
            bind(&doomed, "qwen-image-2.0-pro", None),
        ),
        (
            ModelSlotKind::VoiceLlm,
            bind(&kept, "qwen-max", Some(fallback)),
        ),
        (ModelSlotKind::DrawText, bind(&kept, "qwen-max", None)),
    ] {
        rev = set_slot_binding(&db, slot, binding, rev, 2_000)
            .unwrap()
            .registry_revision;
    }

    let ProviderRegistryError::ProviderInUse { slots } =
        delete_provider(&db, &doomed, false, rev, 3_000).unwrap_err()
    else {
        panic!("没确认解绑时必须拒绝");
    };
    assert_eq!(slots.len(), 2, "主绑定和备用都算在用: {slots:?}");

    assert_last_write_rolled_back(
        &db,
        "DELETE ON app_secrets WHEN OLD.name GLOB 'ai.provider.*.binding_scope'",
        || delete_provider(&db, &doomed, true, rev, 3_100),
    );

    let deleted = delete_provider(&db, &doomed, true, rev, 3_200).unwrap();
    assert_eq!(deleted.registry_revision, rev + 1);
    let snapshot = read_registry_snapshot(&db).unwrap();
    assert_eq!(snapshot.providers.len(), 1);
    assert_eq!(snapshot.slots["draw_image"], SlotBinding::Unbound {});
    let kept_binding = bind(&kept, "qwen-max", None);
    assert_eq!(snapshot.slots["voice_llm"], kept_binding);
    assert_eq!(snapshot.slots["draw_text"], kept_binding);
    assert_eq!(
        db.get_secret(&provider_api_key_secret_name(&doomed))
            .unwrap(),
        None
    );
}

#[test]
fn write_time_scope_fence_optimistic_lock_slot_guards_catalog_merge_and_legacy_cleanup() {
    let db = open_db();
    let (pid, rev1) = create_sample_dashscope(
        &db,
        0,
        "https://relay.example.com/tenant-a/compatible-mode/v1",
        "sk-a",
    );

    // 1) 写入时绑定范围围栏：同源改租户路径 /tenant-a -> /tenant-b 若仍选 Keep，必须 400 拒绝
    let fence_err = update_provider(
        &db,
        &pid,
        UpdateProviderInput {
            name: "百炼主账号".into(),
            protocol: ProviderProtocolFamily::DashScope,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://relay.example.com/tenant-b/compatible-mode/v1".into(),
            key_requirement: KeyRequirement::Required,
            key_action: KeyAction::Keep {},
            expected_registry_revision: rev1,
        },
        2_000,
    )
    .unwrap_err();
    assert_eq!(
        fence_err.error_code(),
        "binding_scope_changed_requires_key_reset"
    );

    // 2) 乐观锁 409 冲突
    let conflict = create_provider(
        &db,
        CreateProviderInput {
            name: "冲突窗口".into(),
            protocol: ProviderProtocolFamily::OpenRouter,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://openrouter.ai/api/v1".into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some("sk-or".into()),
            expected_registry_revision: 0, // 过期版本
        },
        2_100,
    )
    .unwrap_err();
    assert_eq!(conflict.status_code(), 409);
    assert_eq!(conflict.error_code(), "registry_revision_conflict");

    // 3) 未初始化库严禁调用 cleanup_legacy_model_secrets（400 invalid_input）
    {
        let uninit_db = open_db();
        uninit_db
            .set_secret("draw_ai_api_key", "sk-old", 1.0)
            .unwrap();
        let err = cleanup_legacy_model_secrets(&uninit_db, 0, 2_150).unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert_eq!(err.error_code(), "invalid_input");
        assert_eq!(
            uninit_db.get_secret("draw_ai_api_key").unwrap().as_deref(),
            Some("sk-old")
        );
    }

    // 4) 语音槽位可直接绑定（无 allow_voice_slots 开关），非文本槽仍拒绝 fallback，laser_feedback 拒绝非官方 OpenRouter
    let scope_a = read_registry_snapshot(&db).unwrap().providers[0]
        .record
        .binding_scope
        .clone();
    let fb_err = set_slot_binding(
        &db,
        ModelSlotKind::LaserFeedback,
        SlotBinding::RegistryRef {
            provider_id: pid.clone(),
            model_id: "typesafe/jev-1.14".into(),
            expected_binding_scope: scope_a.clone(),
            extras: SlotExtras::default(),
            fallback: None,
        },
        rev1,
        2_300,
    )
    .unwrap_err();
    assert_eq!(fb_err.error_code(), "invalid_input");

    let non_text_fb_err = set_slot_binding(
        &db,
        ModelSlotKind::DrawImage,
        SlotBinding::RegistryRef {
            provider_id: pid.clone(),
            model_id: "qwen-image-2.0-pro".into(),
            expected_binding_scope: scope_a.clone(),
            extras: SlotExtras::default(),
            fallback: Some(FallbackSlotRef {
                provider_id: pid.clone(),
                model_id: "wan2.7-image".into(),
                expected_binding_scope: scope_a.clone(),
                cloud_egress_confirmed: true,
            }),
        },
        rev1,
        2_350,
    )
    .unwrap_err();
    assert_eq!(non_text_fb_err.error_code(), "fallback_not_allowed");

    // 5) 绑定 draw_image 与 draw_text 后：delete_provider 409 拦截；
    //    cleanup_legacy_model_secrets 后端自枚举白名单全部旧模型密钥（含 voice.tts.key_origin），
    //    同一事务全部删除，绝不触碰 ai.provider.* / colab / plugin / homeassistant / speaker / device_token
    let legacy_keys_to_delete = [
        "draw_ai_api_key",
        "jev_api_key",
        "voice.llm.main",
        "voice.asr.main",
        "voice.tts.main",
        "voice.vision.main",
        "voice.tts.key_origin",
        "voice.llm.profile.p1",
        "voice.asr.profile.p2",
        "voice.tts.profile.p3",
        "voice.vision.profile.p4",
        "voice.jev.profile.p5",
        "voice.tts.key_origin.p3",
    ];
    for key in legacy_keys_to_delete {
        db.set_secret(key, "legacy-val", 1.0).unwrap();
    }
    let protected_keys = [
        "voice.colab.main",
        "voice.plugin.weather",
        "voice.homeassistant.token",
        "voice.speaker.enroll",
        "voice.builtin.device_token",
    ];
    for key in protected_keys {
        db.set_secret(key, "keep-protected", 1.0).unwrap();
    }

    let rev2 = set_slot_binding(
        &db,
        ModelSlotKind::DrawImage,
        SlotBinding::RegistryRef {
            provider_id: pid.clone(),
            model_id: "qwen-image-2.0-pro".into(),
            expected_binding_scope: scope_a.clone(),
            extras: SlotExtras::default(),
            fallback: None,
        },
        rev1,
        2_400,
    )
    .unwrap()
    .registry_revision;

    let rev3 = set_slot_binding(
        &db,
        ModelSlotKind::DrawText,
        SlotBinding::RegistryRef {
            provider_id: pid.clone(),
            model_id: "qwen-plus".into(),
            expected_binding_scope: scope_a.clone(),
            extras: SlotExtras::default(),
            fallback: None,
        },
        rev2,
        2_500,
    )
    .unwrap()
    .registry_revision;

    // 绑定中禁止删除供应商
    let del_in_use = delete_provider(&db, &pid, false, rev3, 2_600).unwrap_err();
    assert_eq!(del_in_use.status_code(), 409);
    assert_eq!(del_in_use.error_code(), "provider_in_use");

    // 过期版本号调用 cleanup_legacy_model_secrets 必须 409 拒绝
    let stale_clean = cleanup_legacy_model_secrets(&db, rev2, 2_640).unwrap_err();
    assert_eq!(stale_clean.status_code(), 409);
    assert_eq!(stale_clean.error_code(), "registry_revision_conflict");

    // 即使 voice_* 槽仍为 Unbound，cleanup_legacy_model_secrets 也一次性删除全部白名单旧模型密钥并递增版本
    let cleaned = cleanup_legacy_model_secrets(&db, rev3, 2_650).unwrap();
    let mut expected_deleted: Vec<String> = legacy_keys_to_delete
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    expected_deleted.sort();
    assert_eq!(cleaned.deleted_secret_names, expected_deleted);
    let rev4 = cleaned.registry_revision;
    assert_eq!(rev4, rev3 + 1, "清理旧密钥后必须递增 registry_revision");
    for key in legacy_keys_to_delete {
        assert_eq!(db.get_secret(key).unwrap(), None, "应已删除旧密钥 {key}");
    }
    // 受保护密钥与账本自身密钥必须 100% 完好
    assert_eq!(
        db.get_secret(&provider_api_key_secret_name(&pid))
            .unwrap()
            .as_deref(),
        Some("sk-a")
    );
    assert!(
        db.get_secret(&provider_binding_scope_secret_name(&pid))
            .unwrap()
            .is_some()
    );
    for key in protected_keys {
        assert_eq!(
            db.get_secret(key).unwrap().as_deref(),
            Some("keep-protected"),
            "绝不能触碰受保护密钥 {key}"
        );
    }

    // 再次清理无残留旧密钥：deleted 为空且版本号保持不变
    let cleaned_noop = cleanup_legacy_model_secrets(&db, rev4, 2_655).unwrap();
    assert!(cleaned_noop.deleted_secret_names.is_empty());
    assert_eq!(cleaned_noop.registry_revision, rev4);

    // 使用清理前的旧版本号写入必须 409 拒绝（I9）
    let stale_after_clean = upsert_provider_model(
        &db,
        &pid,
        "custom/stale-rev",
        UpsertProviderModelInput {
            display_name: None,
            capability_overrides: None,
            expected_registry_revision: rev3,
        },
        2_660,
    )
    .unwrap_err();
    assert_eq!(stale_after_clean.status_code(), 409);
    assert_eq!(stale_after_clean.error_code(), "registry_revision_conflict");

    // 6) 单项手工模型与并发安全刷新合并（保留手填与 capability_overrides）
    let m1 = upsert_provider_model(
        &db,
        &pid,
        "custom/my-model",
        UpsertProviderModelInput {
            display_name: Some("自定义模型".into()),
            capability_overrides: Some(vec![ModelCapability::Chat, ModelCapability::ImageGen]),
            expected_registry_revision: rev4,
        },
        2_700,
    )
    .unwrap();
    assert_eq!(m1.data.source, ProviderModelSource::Manual);

    // 刷新写回核对 binding_scope 与 key_revision（I7：若并发改址或换密则拒绝写回）
    let stale_merge =
        merge_provider_models(&db, &pid, &scope_a, 999, &[], false, 2_750).unwrap_err();
    assert_eq!(stale_merge.status_code(), 409);

    let merged = merge_provider_models(
        &db,
        &pid,
        &scope_a,
        1,
        &[ProviderModelEntry {
            id: "qwen-plus".into(),
            display_name: None,
            source: ProviderModelSource::Upstream,
            detected_capabilities: vec![ModelCapability::Chat],
            supported_endpoints: vec![],
            provenance: CapabilityProvenance::UpstreamMetadata,
            capability_overrides: None,
        }],
        false,
        2_800,
    )
    .unwrap();
    assert!(
        merged
            .data
            .models
            .iter()
            .any(|m| m.id == "custom/my-model" && m.capability_overrides.is_some()),
        "上游刷新合并绝不可冲掉用户手填条目与能力覆写"
    );

    // 槽位引用的 qwen-plus 禁止删除，未引用的 custom/my-model 允许删除
    assert!(
        delete_provider_model(&db, &pid, "qwen-plus", merged.registry_revision, 2_900).is_err()
    );
    let del_m = delete_provider_model(
        &db,
        &pid,
        "custom/my-model",
        merged.registry_revision,
        2_950,
    )
    .unwrap();
    assert_eq!(del_m.data, "custom/my-model");

    // 显式核对 BTreeMap 槽位完整性（共 8 槽）
    let final_snap = read_registry_snapshot(&db).unwrap();
    let keys: BTreeMap<_, _> = final_snap.slots.into_iter().collect();
    assert_eq!(keys.len(), 8);
}

#[test]
fn b1_openrouter_tenant_images_path_collision_refuses_key_reuse() {
    let db = open_db();
    let created = create_provider(
        &db,
        CreateProviderInput {
            name: "租户 A OpenRouter".into(),
            protocol: ProviderProtocolFamily::OpenRouter,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://relay.example.com/tenant/images/api/v1".into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some("tok-tenant-images-a".into()),
            expected_registry_revision: 0,
        },
        1_000,
    )
    .unwrap();
    assert_eq!(
        created
            .data
            .record
            .binding_scope
            .approved_service_path_prefix,
        "/tenant/images"
    );

    let err = update_provider(
        &db,
        &created.data.record.id,
        UpdateProviderInput {
            name: "租户 B OpenRouter".into(),
            protocol: ProviderProtocolFamily::OpenRouter,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://relay.example.com/tenant/api/v1".into(),
            key_requirement: KeyRequirement::Required,
            key_action: KeyAction::Keep {},
            expected_registry_revision: created.registry_revision,
        },
        2_000,
    )
    .unwrap_err();
    assert_eq!(err.error_code(), "binding_scope_changed_requires_key_reset");
}

#[test]
fn b3_corrupted_legacy_jev_and_draw_ai_fields_fail_closed_never_fallback_official() {
    let db = open_db();
    db.set_secret("voice.jev.profile.relay", "tok-relay-private", 1.0)
        .unwrap();
    db.set_secret("draw_ai_api_key", "tok-draw-relay-private", 1.0)
        .unwrap();

    // 1) 损坏的 Jev 中转 url（数字 123）必须在启动自动迁移中 fail-closed，绝不回退默认源站
    let tmp_jev = tempfile::tempdir().unwrap();
    let bad_jev = json!({
        "jev_enabled": true,
        "voice": {
            "builtin_jev": {
                "active_profile": "relay",
                "profiles": [
                    { "id": "relay", "name": "私有中转", "url": 123, "model": "typesafe/jev-1.14" }
                ]
            }
        }
    });
    std::fs::write(
        tmp_jev.path().join("settings.json"),
        serde_json::to_string(&bad_jev).unwrap(),
    )
    .unwrap();
    let migrate_err = auto_migrate_legacy_to_registry(&db, tmp_jev.path(), 1_000).unwrap_err();
    assert_eq!(
        migrate_err.error_code(),
        "registry_corrupted_or_inconsistent"
    );

    // 2) 损坏的 draw_ai.base_url / draw_ai.enabled 同样必须 fail-closed 拒绝自动迁移
    for bad_draw in [
        json!({ "draw_ai": { "provider": "openai_compat", "base_url": 999 } }),
        json!({ "draw_ai": { "enabled": "yes", "provider": "openrouter", "base_url": "https://openrouter.ai/api/v1" } }),
    ] {
        let tmp_draw = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp_draw.path().join("settings.json"),
            serde_json::to_string(&bad_draw).unwrap(),
        )
        .unwrap();
        assert_eq!(
            auto_migrate_legacy_to_registry(&db, tmp_draw.path(), 1_100)
                .unwrap_err()
                .error_code(),
            "registry_corrupted_or_inconsistent"
        );
    }

    // 3) 加工反馈解析在损坏 jev_enabled 时 fail-closed，在槽位未绑定时绝不回退旧配置
    let bad_jev_enabled = json!({ "jev_enabled": "yes" }).as_object().unwrap().clone();
    assert!(
        laser_runtime::jev_feedback::resolve_jev_feedback_config(&bad_jev_enabled, Some(&db))
            .is_err()
    );
}

#[test]
fn i5_whitespace_corrupted_secret_blocks_optional_local_gateway_anonymous_fallback() {
    let db = open_db();
    let created = create_provider(
        &db,
        CreateProviderInput {
            name: "本机 Magpie".into(),
            protocol: ProviderProtocolFamily::LocalGateway,
            vendor_id: None,
            region_id: None,
            gateway_preset: Some(LocalGatewayPreset::Magpie),
            enabled: true,
            base_url: "http://127.0.0.1:3425/v1".into(),
            key_requirement: KeyRequirement::Optional,
            api_key: Some("tok-local-valid".into()),
            expected_registry_revision: 0,
        },
        1_000,
    )
    .unwrap();
    let pid = created.data.record.id;

    // 篡改已存密钥为空白字符串：绝不可被当成合法匿名配置放行
    db.set_secret(&provider_api_key_secret_name(&pid), "   ", 2.0)
        .unwrap();
    assert_eq!(
        evaluate_registry_lifecycle(&db).unwrap_err().error_code(),
        "registry_corrupted_or_inconsistent"
    );
    assert_eq!(
        verify_provider_outbound_target(&db, &pid, "http://127.0.0.1:3425/v1/models", &[], true)
            .unwrap_err()
            .error_code(),
        "registry_corrupted_or_inconsistent"
    );

    // 删除密钥但残留孤儿 binding_scope：同样必须拒绝匿名放行
    db.delete_secret(&provider_api_key_secret_name(&pid))
        .unwrap();
    assert_eq!(
        verify_provider_outbound_target(&db, &pid, "http://127.0.0.1:3425/v1/models", &[], true)
            .unwrap_err()
            .error_code(),
        "registry_corrupted_or_inconsistent"
    );
}

#[test]
fn b1_legacy_jev_full_endpoint_migrates_binds_and_resolves_for_openrouter_and_local_gateway() {
    let tmp = tempfile::tempdir().unwrap();
    let db = open_db();
    db.set_secret("voice.jev.profile.or_jev", "tok-or-jev-imported", 1.0)
        .unwrap();
    db.set_secret("voice.jev.profile.local_jev", "tok-local-jev-imported", 1.0)
        .unwrap();
    let settings = json!({
        "jev_enabled": true,
        "voice": {
            "builtin_jev": {
                "active_profile": "or_jev",
                "profiles": [
                    {
                        "id": "or_jev",
                        "name": "官方 Jev",
                        "url": "https://openrouter.ai/api/alpha/decisions",
                        "model": "typesafe/jev-1.14"
                    },
                    {
                        "id": "local_jev",
                        "name": "本机 Jev 网关",
                        "url": "http://127.0.0.1:18088/systemone",
                        "model": "onejev-local"
                    }
                ]
            }
        }
    });
    std::fs::write(
        tmp.path().join("settings.json"),
        serde_json::to_string(&settings).unwrap(),
    )
    .unwrap();
    let settings_map = settings.as_object().unwrap().clone();

    let outcome = auto_migrate_legacy_to_registry(&db, tmp.path(), 20_000).unwrap();
    let AutoMigrateOutcome::Migrated {
        registry_revision,
        created_providers,
        ..
    } = outcome
    else {
        panic!("expected Migrated, got {outcome:?}");
    };
    assert_eq!(created_providers, 2);

    let snap = read_registry_snapshot(&db).unwrap();
    let or_prov = snap
        .providers
        .iter()
        .find(|p| p.record.protocol == ProviderProtocolFamily::OpenRouter)
        .unwrap();
    assert_eq!(or_prov.record.base_url, "https://openrouter.ai/api/v1");
    assert_eq!(
        or_prov.record.binding_scope.approved_service_path_prefix,
        ""
    );
    let local_prov = snap
        .providers
        .iter()
        .find(|p| p.record.protocol == ProviderProtocolFamily::LocalGateway)
        .unwrap();
    assert_eq!(local_prov.record.base_url, "http://127.0.0.1:18088");
    assert_eq!(
        local_prov.record.binding_scope.approved_service_path_prefix,
        ""
    );

    // 自动迁移后已绑定官方 OpenRouter Jev 供应商并解析：必须成功命中 RegistryOpenRouter
    let resolved_or =
        laser_runtime::jev_feedback::resolve_jev_feedback_config(&settings_map, Some(&db)).unwrap();
    assert!(resolved_or.configured);
    assert_eq!(
        resolved_or.source,
        laser_runtime::jev_feedback::JevFeedbackSource::RegistryOpenRouter
    );
    assert_eq!(resolved_or.api_key(), Some("tok-or-jev-imported"));

    // 切换绑定到导入的本机网关 Jev 并解析：必须成功命中 RegistryLocalGateway
    let _ = set_slot_binding(
        &db,
        ModelSlotKind::LaserFeedback,
        SlotBinding::RegistryRef {
            provider_id: local_prov.record.id.clone(),
            model_id: "onejev-local".into(),
            expected_binding_scope: local_prov.record.binding_scope.clone(),
            extras: SlotExtras::default(),
            fallback: None,
        },
        registry_revision,
        23_000,
    )
    .unwrap();
    let resolved_local =
        laser_runtime::jev_feedback::resolve_jev_feedback_config(&settings_map, Some(&db)).unwrap();
    assert!(resolved_local.configured);
    assert_eq!(
        resolved_local.source,
        laser_runtime::jev_feedback::JevFeedbackSource::RegistryLocalGateway
    );
    assert_eq!(resolved_local.api_key(), Some("tok-local-jev-imported"));
}

#[test]
fn typesafe_provider_binds_decision_slots_rejects_other_slots_and_enforces_origin_and_secret_isolation()
 {
    use laser_runtime::jev_feedback::{
        DEFAULT_TYPESAFE_JEV_MODEL, JevFeedbackSource, TYPESAFE_SYSTEMONE_URL,
        resolve_jev_feedback_config,
    };

    let db = open_db();
    let created = create_provider(
        &db,
        CreateProviderInput {
            name: "TypeSafe 官方直连".into(),
            protocol: ProviderProtocolFamily::TypeSafe,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://api.typesafe.ai/v1".into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some("ts-registry-secret".into()),
            expected_registry_revision: 0,
        },
        30_000,
    )
    .unwrap();
    let ts_id = created.data.record.id.clone();
    let ts_scope = created.data.record.binding_scope.clone();
    assert_eq!(ts_scope.protocol, ProviderProtocolFamily::TypeSafe);
    assert_eq!(ts_scope.canonical_origin, "https://api.typesafe.ai:443");
    assert_eq!(ts_scope.approved_service_path_prefix, "");

    // 1) TypeSafe 手工模型仅允许 jev-*，拒绝 typesafe/jev-* 与非 Jev 模型
    assert!(
        upsert_provider_model(
            &db,
            &ts_id,
            "typesafe/jev-1.14",
            UpsertProviderModelInput {
                display_name: None,
                capability_overrides: None,
                expected_registry_revision: created.registry_revision,
            },
            30_050,
        )
        .is_err()
    );
    let added_model = upsert_provider_model(
        &db,
        &ts_id,
        DEFAULT_TYPESAFE_JEV_MODEL,
        UpsertProviderModelInput {
            display_name: Some("TypeSafe Jev Latest".into()),
            capability_overrides: None,
            expected_registry_revision: created.registry_revision,
        },
        30_100,
    )
    .unwrap();
    let mut rev = added_model.registry_revision;

    // 2) TypeSafe 绑定 laser_feedback 与 voice_jev 均成功
    rev = set_slot_binding(
        &db,
        ModelSlotKind::LaserFeedback,
        SlotBinding::RegistryRef {
            provider_id: ts_id.clone(),
            model_id: DEFAULT_TYPESAFE_JEV_MODEL.into(),
            expected_binding_scope: ts_scope.clone(),
            extras: SlotExtras::default(),
            fallback: None,
        },
        rev,
        30_200,
    )
    .unwrap()
    .registry_revision;

    rev = set_slot_binding(
        &db,
        ModelSlotKind::VoiceJev,
        SlotBinding::RegistryRef {
            provider_id: ts_id.clone(),
            model_id: "jev-1.14".into(),
            expected_binding_scope: ts_scope.clone(),
            extras: SlotExtras::default(),
            fallback: None,
        },
        rev,
        30_300,
    )
    .unwrap()
    .registry_revision;

    // 解析加工反馈必须命中 RegistryTypeSafe，带出 TypeSafe 账本自有密钥，且无视旧 OpenRouter 密钥
    db.set_secret("jev_api_key", "sk-or-legacy-ignored", 1.0)
        .unwrap();
    let settings = json!({ "jev_enabled": true }).as_object().unwrap().clone();
    let resolved = resolve_jev_feedback_config(&settings, Some(&db)).unwrap();
    assert!(resolved.configured);
    assert_eq!(resolved.source, JevFeedbackSource::RegistryTypeSafe);
    assert_eq!(resolved.endpoint, TYPESAFE_SYSTEMONE_URL);
    assert_eq!(resolved.provider, "TypeSafe");
    assert_eq!(resolved.model, DEFAULT_TYPESAFE_JEV_MODEL);
    assert_eq!(resolved.upstream_model, DEFAULT_TYPESAFE_JEV_MODEL);
    assert_eq!(resolved.api_key(), Some("ts-registry-secret"));

    // 3) 所有非决策槽位（voice_llm / voice_vision / voice_tts / voice_asr / draw_image / draw_text）显式拒绝 TypeSafe
    for forbidden_slot in [
        ModelSlotKind::VoiceLlm,
        ModelSlotKind::VoiceVision,
        ModelSlotKind::VoiceTts,
        ModelSlotKind::VoiceAsr,
        ModelSlotKind::DrawImage,
        ModelSlotKind::DrawText,
    ] {
        let err = set_slot_binding(
            &db,
            forbidden_slot,
            SlotBinding::RegistryRef {
                provider_id: ts_id.clone(),
                model_id: DEFAULT_TYPESAFE_JEV_MODEL.into(),
                expected_binding_scope: ts_scope.clone(),
                extras: SlotExtras::default(),
                fallback: None,
            },
            rev,
            30_400,
        )
        .unwrap_err();
        assert_eq!(
            err.error_code(),
            "invalid_input",
            "槽位 {} 必须拒绝 TypeSafe",
            forbidden_slot.as_str()
        );
    }

    // TypeSafe 也绝不能作为 voice_llm / draw_text 的 fallback
    let (or_id, rev_after_or) = {
        let res = create_provider(
            &db,
            CreateProviderInput {
                name: "OpenRouter 主账号".into(),
                protocol: ProviderProtocolFamily::OpenRouter,
                vendor_id: None,
                region_id: None,
                gateway_preset: None,
                enabled: true,
                base_url: "https://openrouter.ai/api/v1".into(),
                key_requirement: KeyRequirement::Required,
                api_key: Some("sk-or-registry-secret".into()),
                expected_registry_revision: rev,
            },
            30_500,
        )
        .unwrap();
        (res.data.record.id, res.registry_revision)
    };
    rev = rev_after_or;
    let or_scope = read_provider_record(&db, &or_id)
        .unwrap()
        .unwrap()
        .binding_scope;
    for text_slot in [ModelSlotKind::VoiceLlm, ModelSlotKind::DrawText] {
        let err = set_slot_binding(
            &db,
            text_slot,
            SlotBinding::RegistryRef {
                provider_id: or_id.clone(),
                model_id: "openai/gpt-4o-mini".into(),
                expected_binding_scope: or_scope.clone(),
                extras: SlotExtras::default(),
                fallback: Some(FallbackSlotRef {
                    provider_id: ts_id.clone(),
                    model_id: DEFAULT_TYPESAFE_JEV_MODEL.into(),
                    expected_binding_scope: ts_scope.clone(),
                    cloud_egress_confirmed: true,
                }),
            },
            rev,
            30_600,
        )
        .unwrap_err();
        assert_eq!(
            err.error_code(),
            "invalid_input",
            "槽位 {} fallback 必须拒绝 TypeSafe",
            text_slot.as_str()
        );
    }

    // 4) 错模型前缀（typesafe/jev-1.14、gpt-4o）在 laser_feedback 与 voice_jev 上均被拒绝
    for bad_model in ["typesafe/jev-1.14", "gpt-4o", "jev-"] {
        for slot in [ModelSlotKind::LaserFeedback, ModelSlotKind::VoiceJev] {
            let err = set_slot_binding(
                &db,
                slot,
                SlotBinding::RegistryRef {
                    provider_id: ts_id.clone(),
                    model_id: bad_model.into(),
                    expected_binding_scope: ts_scope.clone(),
                    extras: SlotExtras::default(),
                    fallback: None,
                },
                rev,
                30_700,
            )
            .unwrap_err();
            assert_eq!(
                err.error_code(),
                "invalid_input",
                "槽位 {} 应拒绝错前缀模型 {bad_model}",
                slot.as_str()
            );
        }
    }

    // 5) 非官方域名的 TypeSafe 供应商在写入边界即被拒绝（防止下游误绑或绕过）
    let fake_ts_err = create_provider(
        &db,
        CreateProviderInput {
            name: "伪造 TypeSafe".into(),
            protocol: ProviderProtocolFamily::TypeSafe,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://api.typesafe.ai.evil.example/v1".into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some("ts-fake-host-key".into()),
            expected_registry_revision: rev,
        },
        30_800,
    )
    .unwrap_err();
    assert_eq!(
        fake_ts_err.error_code(),
        "invalid_input",
        "create_provider 应立即拒绝非官方 TypeSafe 域名"
    );

    for path in ["/v1/models", "/v1/systemone"] {
        let url = format!("https://api.typesafe.ai{path}");
        assert!(verify_provider_outbound_target(&db, &ts_id, &url, &[], true).is_ok());
    }
    for path in [
        "/models",
        "/systemone",
        "/v1",
        "/v1/models?next=1",
        "/tenant/v1/models",
        "/v1/models/extra",
    ] {
        let url = format!("https://api.typesafe.ai{path}");
        assert_eq!(
            verify_provider_outbound_target(&db, &ts_id, &url, &[], true)
                .unwrap_err()
                .error_code(),
            "effective_url_scope_mismatch",
            "{path}"
        );
    }

    // 5b) 若 SQLite 记录被外部篡改为非官方域名（即使同步伪造了 binding_scope），读取/发网仍必须 fail-closed
    let evil_scope_json = serde_json::to_string(
        &moss_ai_protocol::url::compute_binding_scope(
            ProviderProtocolFamily::TypeSafe,
            "https://api.typesafe.ai.evil.example/v1",
        )
        .unwrap(),
    )
    .unwrap();
    db.test_execute_batch(&format!(
        "UPDATE ai_providers SET base_url = 'https://api.typesafe.ai.evil.example/v1', binding_scope_json = '{evil_scope_json}' WHERE id = '{ts_id}';"
    ))
    .unwrap();
    let tamper_err = verify_provider_outbound_target(
        &db,
        &ts_id,
        "https://api.typesafe.ai.evil.example/v1/systemone",
        &[],
        true,
    )
    .unwrap_err();
    assert_eq!(
        tamper_err.error_code(),
        "registry_corrupted_or_inconsistent",
        "篡改后的非官方 TypeSafe base_url 必须 fail-closed"
    );
    let ts_scope_json = serde_json::to_string(&ts_scope).unwrap();
    db.test_execute_batch(&format!(
        "UPDATE ai_providers SET base_url = 'https://api.typesafe.ai/v1', binding_scope_json = '{ts_scope_json}' WHERE id = '{ts_id}';"
    ))
    .unwrap();

    // 6) 源站级密钥隔离：把 TypeSafe 改址或改协议到 OpenRouter 并 Keep 旧密钥必须被围栏拦截；
    //    发网前把有效 URL 篡改为 OpenRouter 也被实时重算拦截
    let keep_err = update_provider(
        &db,
        &ts_id,
        UpdateProviderInput {
            name: "TypeSafe 篡改到 OR".into(),
            protocol: ProviderProtocolFamily::OpenRouter,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://openrouter.ai/api/v1".into(),
            key_requirement: KeyRequirement::Required,
            key_action: KeyAction::Keep {},
            expected_registry_revision: rev,
        },
        31_000,
    )
    .unwrap_err();
    assert_eq!(
        keep_err.error_code(),
        "binding_scope_changed_requires_key_reset"
    );

    let cross_origin_err = verify_provider_outbound_target(
        &db,
        &ts_id,
        "https://openrouter.ai/api/alpha/decisions",
        &[],
        true,
    )
    .unwrap_err();
    assert_eq!(
        cross_origin_err.error_code(),
        "effective_url_scope_mismatch"
    );
}

#[test]
fn auto_migrate_detects_typesafe_strips_systemone_and_never_crosses_openrouter_jev_api_key() {
    use laser_runtime::jev_feedback::{
        DEFAULT_TYPESAFE_JEV_MODEL, JevFeedbackSource, TYPESAFE_SYSTEMONE_URL,
        resolve_jev_feedback_config,
    };

    let tmp = tempfile::tempdir().unwrap();
    let db = open_db();
    // 存在旧 OpenRouter jev_api_key，且语音中心新增了两条 TypeSafe 条目：一条有独立密钥、一条无密钥
    db.set_secret("jev_api_key", "sk-or-legacy-only", 1.0)
        .unwrap();
    db.set_secret("voice.jev.profile.ts_with_key", "ts-imported-own-key", 1.0)
        .unwrap();

    let settings = json!({
        "jev_enabled": true,
        "jev_endpoint": TYPESAFE_SYSTEMONE_URL,
        "voice": {
            "builtin_jev": {
                "active_profile": "ts_no_key",
                "profiles": [
                    {
                        "id": "ts_no_key",
                        "name": "",
                        "url": "https://api.typesafe.ai/systemone",
                        "model": "jev-latest"
                    },
                    {
                        "id": "ts_with_key",
                        "name": "TypeSafe 生产",
                        "url": "https://api.typesafe.ai/v1/systemone",
                        "model": "jev-1.14"
                    }
                ]
            }
        }
    });
    std::fs::write(
        tmp.path().join("settings.json"),
        serde_json::to_string(&settings).unwrap(),
    )
    .unwrap();
    let settings_map = settings.as_object().unwrap().clone();

    let outcome = auto_migrate_legacy_to_registry(&db, tmp.path(), 40_000).unwrap();
    let AutoMigrateOutcome::Migrated {
        registry_revision,
        created_providers,
        bound_slots,
        ..
    } = outcome
    else {
        panic!("expected Migrated, got {outcome:?}");
    };
    // 应创建 3 条供应商：无密钥 TypeSafe（绝不偷用 OpenRouter jev_api_key）、有密钥 TypeSafe、独立 OpenRouter jev_api_key
    assert_eq!(created_providers, 3);
    assert!(
        bound_slots.is_empty(),
        "激活的 TypeSafe 无密钥时绝不能偷用 jev_api_key 绑定槽位: {bound_slots:?}"
    );

    let snap = read_registry_snapshot(&db).unwrap();
    assert_eq!(snap.providers.len(), 3);
    let ts_no_key = snap
        .providers
        .iter()
        .find(|p| p.record.protocol == ProviderProtocolFamily::TypeSafe && !p.has_key)
        .unwrap();
    assert_eq!(ts_no_key.record.base_url, "https://api.typesafe.ai/v1");
    assert!(
        ts_no_key.record.name.starts_with("TypeSafe"),
        "{}",
        ts_no_key.record.name
    );

    let ts_with_key = snap
        .providers
        .iter()
        .find(|p| p.record.protocol == ProviderProtocolFamily::TypeSafe && p.has_key)
        .unwrap();
    assert_eq!(ts_with_key.record.base_url, "https://api.typesafe.ai/v1");
    assert_eq!(
        serde_json::to_value(ts_with_key.record.protocol).unwrap(),
        json!("typesafe")
    );

    let or_legacy = snap
        .providers
        .iter()
        .find(|p| p.record.protocol == ProviderProtocolFamily::OpenRouter)
        .unwrap();
    assert!(or_legacy.has_key);

    set_slot_binding(
        &db,
        ModelSlotKind::LaserFeedback,
        SlotBinding::RegistryRef {
            provider_id: ts_with_key.record.id.clone(),
            model_id: DEFAULT_TYPESAFE_JEV_MODEL.into(),
            expected_binding_scope: ts_with_key.record.binding_scope.clone(),
            extras: SlotExtras::default(),
            fallback: None,
        },
        registry_revision,
        42_000,
    )
    .unwrap();

    let resolved = resolve_jev_feedback_config(&settings_map, Some(&db)).unwrap();
    assert!(resolved.configured);
    assert_eq!(resolved.source, JevFeedbackSource::RegistryTypeSafe);
    assert_eq!(resolved.endpoint, TYPESAFE_SYSTEMONE_URL);
    assert_eq!(resolved.api_key(), Some("ts-imported-own-key"));
}

#[test]
fn audio_and_dashscope_image_slot_guards_reject_invalid_bindings_atomically() {
    use ModelSlotKind::{DrawImage, VoiceAsr, VoiceTts};
    use ProviderProtocolFamily::{DashScope, OpenAiCompat};
    for (protocol, url, key, slot, model, reason) in [
        (
            DashScope,
            "https://token-plan.maas.qianwenaiapi.com",
            "sk-test",
            DrawImage,
            "wan2.7-image",
            "Token Plan",
        ),
        (
            DashScope,
            "https://token-plan.relay.example",
            "sk-test",
            DrawImage,
            "qwen-image-plus",
            "Token Plan",
        ),
        (
            DashScope,
            "https://relay.example",
            "sk-sp-test",
            DrawImage,
            "z-image-turbo",
            "sk-sp-",
        ),
        (
            DashScope,
            "https://relay.example",
            "sk-test",
            VoiceAsr,
            "qwen3-asr-flash",
            "/audio/transcriptions",
        ),
        (
            OpenAiCompat,
            "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
            "sk-test",
            VoiceAsr,
            "whisper-1",
            "/audio/transcriptions",
        ),
        (
            OpenAiCompat,
            "https://maas.qianwenaiapi.com",
            "sk-test",
            VoiceAsr,
            "fun-asr-flash-1",
            "/audio/transcriptions",
        ),
        (
            OpenAiCompat,
            "https://relay.example",
            "sk-test",
            VoiceAsr,
            "qwen3-asr-flash-realtime",
            "-realtime",
        ),
        (
            OpenAiCompat,
            "https://relay.example",
            "sk-test",
            VoiceAsr,
            "paraformer-filetrans-v2",
            "-filetrans",
        ),
        (
            OpenAiCompat,
            "https://relay.example",
            "sk-test",
            VoiceTts,
            "tts-1-filetrans",
            "-filetrans",
        ),
        (
            DashScope,
            "https://relay.example",
            "sk-test",
            VoiceTts,
            "qwen3-tts-flash-realtime",
            "-realtime",
        ),
        (
            DashScope,
            "https://relay.example",
            "sk-sp-test",
            VoiceTts,
            "qwen3-tts-flash",
            "sk-sp-",
        ),
        (
            OpenAiCompat,
            "https://relay.example",
            "sk-sp-test",
            VoiceAsr,
            "whisper-1",
            "sk-sp-",
        ),
    ] {
        let db = open_db();
        let mut input = sample_dashscope_input(0, url, key);
        input.protocol = protocol;
        let provider = create_provider(&db, input, 1).unwrap().data.record;
        let binding = SlotBinding::RegistryRef {
            provider_id: provider.id,
            model_id: model.into(),
            expected_binding_scope: provider.binding_scope,
            extras: SlotExtras::default(),
            fallback: None,
        };
        let err = set_slot_binding(&db, slot, binding, 1, 2).unwrap_err();
        assert!(
            matches!(&err,ProviderRegistryError::InvalidInput(msg) if msg.contains(reason)),
            "{model}: {err:?}"
        );
        assert_eq!(read_registry_snapshot(&db).unwrap().registry_revision, 1);
    }
}

#[test]
fn c4_c5_verify_rechecks_drifted_voice_jev_audio_and_token_plan_bindings_fail_closed() {
    use laser_runtime::provider_registry::{SlotBindingInspection, inspect_slot_binding};

    // 1) 历史库残留漂移：openai_compat / dashscope / 非官方 openrouter / 错前缀 openrouter 绑在 voice_jev 上，
    //    或 openrouter（含自定义中转域名）绑在 voice_tts / voice_asr 上 → inspect 与 resolve 均必须 fail-closed
    let drift_cases: &[(ProviderProtocolFamily, &str, ModelSlotKind, &str, &str)] = &[
        (
            ProviderProtocolFamily::OpenAiCompat,
            "https://api.openai.com/v1",
            ModelSlotKind::VoiceJev,
            "typesafe/jev-1.14",
            "仅允许官方 TypeSafe、OpenRouter 或本机回环网关",
        ),
        (
            ProviderProtocolFamily::DashScope,
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            ModelSlotKind::VoiceJev,
            "qwen-plus",
            "仅允许官方 TypeSafe、OpenRouter 或本机回环网关",
        ),
        (
            ProviderProtocolFamily::OpenRouter,
            "https://relay.example.com/api/v1",
            ModelSlotKind::VoiceJev,
            "typesafe/jev-1.14",
            "仅允许官方 https://openrouter.ai 源站",
        ),
        (
            ProviderProtocolFamily::OpenRouter,
            "https://openrouter.ai/api/v1",
            ModelSlotKind::VoiceJev,
            "openai/gpt-4o-mini",
            "OpenRouter 官方模型须以 typesafe/jev- 开头",
        ),
        (
            ProviderProtocolFamily::OpenRouter,
            "https://relay.example.com/api/v1",
            ModelSlotKind::VoiceTts,
            "tts-1",
            "纯对话网关 OpenRouter",
        ),
        (
            ProviderProtocolFamily::OpenRouter,
            "https://relay.example.com/api/v1",
            ModelSlotKind::VoiceAsr,
            "whisper-1",
            "纯对话网关 OpenRouter",
        ),
    ];

    for (protocol, base_url, slot, model_id, expected_reason) in drift_cases {
        let db = open_db();
        let created = create_provider(
            &db,
            CreateProviderInput {
                name: "历史漂移供应商".into(),
                protocol: *protocol,
                vendor_id: None,
                region_id: None,
                gateway_preset: None,
                enabled: true,
                base_url: (*base_url).into(),
                key_requirement: KeyRequirement::Required,
                api_key: Some("sk-drift-secret".into()),
                expected_registry_revision: 0,
            },
            10_000,
        )
        .unwrap();
        let prov = created.data.record;
        let binding = SlotBinding::RegistryRef {
            provider_id: prov.id.clone(),
            model_id: (*model_id).into(),
            expected_binding_scope: prov.binding_scope.clone(),
            extras: SlotExtras::default(),
            fallback: None,
        };

        // 写入门禁直接拒收
        let set_err = set_slot_binding(&db, *slot, binding.clone(), 1, 11_000).unwrap_err();
        assert_eq!(set_err.error_code(), "invalid_input");
        assert!(
            set_err.user_message().contains(expected_reason),
            "{protocol:?} × {slot:?}: {}",
            set_err.user_message()
        );

        // 模拟旧版本已落盘该漂移绑定：inspect_slot_binding 与 resolve_slot_for_outbound 双双拦截
        let binding_json = serde_json::to_string(&binding).unwrap();
        let escaped_json = binding_json.replace('\'', "''");
        db.test_execute_batch(&format!(
            "UPDATE ai_slots SET binding_json = '{escaped_json}' WHERE slot_kind = '{}';",
            slot.as_str()
        ))
        .unwrap();

        match inspect_slot_binding(&db, *slot).unwrap() {
            SlotBindingInspection::RegistryRef { valid, reason, .. } => {
                assert!(
                    !valid,
                    "漂移槽位 {protocol:?} × {slot:?} 在 inspect 中必须标 invalid"
                );
                assert!(
                    reason.as_deref().unwrap_or("").contains(expected_reason),
                    "{protocol:?} × {slot:?}: {reason:?}"
                );
            }
            other => panic!("expected RegistryRef, got {other:?}"),
        }

        let outbound_err =
            resolve_slot_for_outbound(&db, *slot, &[], |p, _, _| Ok(p.base_url.clone()))
                .unwrap_err();
        assert_eq!(outbound_err.error_code(), "invalid_input");
        assert!(
            outbound_err.user_message().contains(expected_reason),
            "{protocol:?} × {slot:?}: {}",
            outbound_err.user_message()
        );
    }

    // 2) 绑定后通过 update_provider 将密钥换成 sk-sp-：inspect 与 resolve 均必须拦截
    let db = open_db();
    let (pid, rev1) = create_sample_dashscope(
        &db,
        0,
        "https://dashscope.aliyuncs.com/compatible-mode/v1",
        "sk-payg-initial",
    );
    let scope = read_provider_record(&db, &pid)
        .unwrap()
        .unwrap()
        .binding_scope;
    let rev2 = set_slot_binding(
        &db,
        ModelSlotKind::VoiceTts,
        SlotBinding::RegistryRef {
            provider_id: pid.clone(),
            model_id: "qwen3-tts-flash".into(),
            expected_binding_scope: scope,
            extras: SlotExtras::default(),
            fallback: None,
        },
        rev1,
        12_000,
    )
    .unwrap()
    .registry_revision;

    update_provider(
        &db,
        &pid,
        UpdateProviderInput {
            name: "百炼主账号".into(),
            protocol: ProviderProtocolFamily::DashScope,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
            key_requirement: KeyRequirement::Required,
            key_action: KeyAction::Set {
                value: "sk-sp-rotated-after-bind".into(),
            },
            expected_registry_revision: rev2,
        },
        13_000,
    )
    .unwrap();

    match inspect_slot_binding(&db, ModelSlotKind::VoiceTts).unwrap() {
        SlotBindingInspection::RegistryRef { valid, reason, .. } => {
            assert!(!valid);
            assert!(reason.as_deref().unwrap_or("").contains("sk-sp-"));
        }
        other => panic!("expected RegistryRef, got {other:?}"),
    }

    let outbound_err = resolve_slot_for_outbound(&db, ModelSlotKind::VoiceTts, &[], |p, m, _| {
        Ok(moss_ai_protocol::url::dashscope_tts_url_for_model(
            &p.base_url,
            m,
        ))
    })
    .unwrap_err();
    assert_eq!(outbound_err.error_code(), "invalid_input");
    assert!(outbound_err.user_message().contains("sk-sp-"));
}

#[test]
fn schema_v27_migrates_v26_ai_providers_idempotently_and_preserves_existing_data() {
    use ProviderProtocolFamily::{
        DashScope, GeminiNative, LocalGateway, OpenAiCompat, OpenRouter, TypeSafe,
    };

    struct SeedRow<'a> {
        id: &'static str,
        name: &'static str,
        protocol: ProviderProtocolFamily,
        preset: Option<LocalGatewayPreset>,
        base_url: &'static str,
        key_req: KeyRequirement,
        api_key: Option<&'static str>,
        models_json: &'a str,
        expected_vendor: &'static str,
        expected_region: Option<&'static str>,
    }

    let ds_cn_models_json = serde_json::to_string(&vec![ProviderModelEntry {
        id: "qwen-image-2.0-pro".into(),
        display_name: Some("通义千问图像 2.0 Pro".into()),
        source: ProviderModelSource::Manual,
        detected_capabilities: vec![ModelCapability::ImageGen, ModelCapability::ImageEdit],
        supported_endpoints: vec![],
        provenance: CapabilityProvenance::UpstreamMetadata,
        capability_overrides: None,
    }])
    .unwrap();

    let seeds = [
        SeedRow {
            id: "prov_v26_or",
            name: "旧 OpenRouter",
            protocol: OpenRouter,
            preset: None,
            base_url: "https://openrouter.ai/api/v1",
            key_req: KeyRequirement::Required,
            api_key: Some("sk-or-v26-secret"),
            models_json: "[]",
            expected_vendor: "openrouter",
            expected_region: Some("default"),
        },
        SeedRow {
            id: "prov_v26_ts",
            name: "旧 TypeSafe",
            protocol: TypeSafe,
            preset: None,
            base_url: "https://api.typesafe.ai/v1",
            key_req: KeyRequirement::Required,
            api_key: Some("ts-v26-secret"),
            models_json: "[]",
            expected_vendor: "typesafe",
            expected_region: Some("default"),
        },
        SeedRow {
            id: "prov_v26_ds_cn",
            name: "旧百炼国内",
            protocol: DashScope,
            preset: None,
            base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
            key_req: KeyRequirement::Required,
            api_key: Some("sk-v26-ds-cn"),
            models_json: ds_cn_models_json.as_str(),
            expected_vendor: "dashscope",
            expected_region: Some("cn_beijing"),
        },
        SeedRow {
            id: "prov_v26_ds_maas",
            name: "旧千问 MaaS",
            protocol: DashScope,
            preset: None,
            base_url: "https://maas.qianwenaiapi.com/compatible-mode/v1",
            key_req: KeyRequirement::Required,
            api_key: Some("sk-v26-ds-maas"),
            models_json: "[]",
            expected_vendor: "dashscope",
            expected_region: Some("cn_qianwen_maas"),
        },
        SeedRow {
            id: "prov_v26_ds_intl",
            name: "旧百炼国际",
            protocol: DashScope,
            preset: None,
            base_url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
            key_req: KeyRequirement::Required,
            api_key: Some("sk-v26-ds-intl"),
            models_json: "[]",
            expected_vendor: "dashscope",
            expected_region: Some("intl_singapore"),
        },
        SeedRow {
            id: "prov_v26_ds_tp",
            name: "旧百炼套餐",
            protocol: DashScope,
            preset: None,
            base_url: "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1",
            key_req: KeyRequirement::Required,
            api_key: Some("sk-sp-v26-tp"),
            models_json: "[]",
            expected_vendor: "dashscope",
            expected_region: Some("token_plan"),
        },
        SeedRow {
            id: "prov_v26_ds_relay",
            name: "旧百炼中转",
            protocol: DashScope,
            preset: None,
            base_url: "https://relay.example.com/tenant-a/compatible-mode/v1",
            key_req: KeyRequirement::Required,
            api_key: Some("sk-v26-ds-relay"),
            models_json: "[]",
            expected_vendor: "dashscope",
            expected_region: None,
        },
        SeedRow {
            id: "prov_v26_gemini",
            name: "旧 Gemini",
            protocol: GeminiNative,
            preset: None,
            base_url: "https://generativelanguage.googleapis.com",
            key_req: KeyRequirement::Required,
            api_key: Some("AIzaSyV26Secret"),
            models_json: "[]",
            expected_vendor: "gemini",
            expected_region: Some("default"),
        },
        SeedRow {
            id: "prov_v26_magpie",
            name: "旧本机 Magpie",
            protocol: LocalGateway,
            preset: Some(LocalGatewayPreset::Magpie),
            base_url: "http://127.0.0.1:3425/v1",
            key_req: KeyRequirement::Optional,
            api_key: None,
            models_json: "[]",
            expected_vendor: "magpie",
            expected_region: Some("loopback"),
        },
        SeedRow {
            id: "prov_v26_ollama",
            name: "旧本机 Ollama",
            protocol: LocalGateway,
            preset: Some(LocalGatewayPreset::Ollama),
            base_url: "http://127.0.0.1:11434/v1",
            key_req: KeyRequirement::Optional,
            api_key: None,
            models_json: "[]",
            expected_vendor: "ollama",
            expected_region: Some("loopback"),
        },
        SeedRow {
            id: "prov_v26_custom_relay",
            name: "旧自定义中转",
            protocol: OpenAiCompat,
            preset: None,
            base_url: "https://custom-relay.example.com/v1",
            key_req: KeyRequirement::Required,
            api_key: Some("sk-v26-custom-relay"),
            models_json: "[]",
            expected_vendor: "custom_openai_compat",
            expected_region: None,
        },
        SeedRow {
            id: "prov_v26_sf",
            name: "旧硅基流动",
            protocol: OpenAiCompat,
            preset: None,
            base_url: "https://api.siliconflow.cn/v1",
            key_req: KeyRequirement::Required,
            api_key: Some("sk-v26-siliconflow"),
            models_json: "[]",
            expected_vendor: "siliconflow",
            expected_region: Some("cn"),
        },
    ];

    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("v26_to_v27_migration.sqlite");

    // 1) 构造真实 v26 结构库（ai_providers 不含 vendor_id / region_id 列，schema_version = 26）
    {
        let db = RuntimeDb::open(&db_path).unwrap();
        db.test_execute_batch(
            "DROP TABLE ai_providers;
             CREATE TABLE ai_providers (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL,
                 protocol TEXT NOT NULL,
                 gateway_preset TEXT,
                 enabled INTEGER NOT NULL CHECK(enabled IN (0, 1)),
                 base_url TEXT NOT NULL,
                 binding_scope_json TEXT NOT NULL,
                 key_requirement TEXT NOT NULL,
                 auth_header_scheme TEXT NOT NULL,
                 key_revision INTEGER NOT NULL,
                 models_json TEXT NOT NULL,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             );
             UPDATE ai_registry_meta SET initialized = 1, registry_revision = 9, updated_at_ms = 1000 WHERE id = 1;
             DELETE FROM schema_version WHERE version >= 27;",
        )
        .unwrap();
        assert_eq!(db.schema_version().unwrap(), 26);
        let cols_v26 = db
            .test_query_strings("SELECT name FROM pragma_table_info('ai_providers')")
            .unwrap();
        assert!(!cols_v26.iter().any(|c| c == "vendor_id"));
        assert!(!cols_v26.iter().any(|c| c == "region_id"));

        let conn = db.test_connection();
        for (idx, row) in seeds.iter().enumerate() {
            let scope = compute_binding_scope(row.protocol, row.base_url).unwrap();
            let scope_json = serde_json::to_string(&scope).unwrap();
            let preset_str = row.preset.map(|p| {
                serde_json::to_value(p)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned()
            });
            let key_req_str = serde_json::to_value(row.key_req)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned();
            let auth_str = serde_json::to_value(row.protocol.auth_header_scheme())
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned();
            let key_rev = i64::from(row.api_key.is_some());
            let ts = 1_700_000_000_000i64 + idx as i64;
            conn.execute(
                "INSERT INTO ai_providers(
                     id, name, protocol, gateway_preset, enabled, base_url, binding_scope_json,
                     key_requirement, auth_header_scheme, key_revision, models_json,
                     created_at_ms, updated_at_ms
                 ) VALUES(?1, ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
                rusqlite::params![
                    row.id,
                    row.name,
                    row.protocol.as_str(),
                    preset_str,
                    row.base_url,
                    scope_json,
                    key_req_str,
                    auth_str,
                    key_rev,
                    row.models_json,
                    ts,
                ],
            )
            .unwrap();
            if let Some(secret) = row.api_key {
                db.set_secret(&provider_api_key_secret_name(row.id), secret, 1.0)
                    .unwrap();
                db.set_secret(
                    &provider_binding_scope_secret_name(row.id),
                    &scope_json,
                    1.0,
                )
                .unwrap();
            }
        }

        // 初始化全部 8 个槽位，并绑定 draw_image（百炼国内）与 laser_feedback（TypeSafe）
        let ds_cn_scope = compute_binding_scope(
            DashScope,
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
        )
        .unwrap();
        let ts_scope = compute_binding_scope(TypeSafe, "https://api.typesafe.ai/v1").unwrap();
        for kind in ALL_SLOT_KINDS {
            let binding_json = match kind {
                ModelSlotKind::DrawImage => serde_json::to_string(&SlotBinding::RegistryRef {
                    provider_id: "prov_v26_ds_cn".into(),
                    model_id: "qwen-image-2.0-pro".into(),
                    expected_binding_scope: ds_cn_scope.clone(),
                    extras: SlotExtras::default(),
                    fallback: None,
                })
                .unwrap(),
                ModelSlotKind::LaserFeedback => serde_json::to_string(&SlotBinding::RegistryRef {
                    provider_id: "prov_v26_ts".into(),
                    model_id: "jev-latest".into(),
                    expected_binding_scope: ts_scope.clone(),
                    extras: SlotExtras::default(),
                    fallback: None,
                })
                .unwrap(),
                _ => r#"{"mode":"legacy_standalone"}"#.to_owned(),
            };
            conn.execute(
                "INSERT INTO ai_slots(slot_kind, binding_json, updated_at_ms) VALUES(?1, ?2, 1000)",
                rusqlite::params![kind.as_str(), binding_json],
            )
            .unwrap();
        }
    }

    // 2) 打开磁盘库触发 v26 → v27 → v28 迁移，随后显式再调用一次 migrate() 检验幂等性
    let migrated = RuntimeDb::open(&db_path).unwrap();
    migrated.migrate().unwrap();
    assert_eq!(migrated.schema_version().unwrap(), 28);
    assert_eq!(migrated.schema_version().unwrap(), SCHEMA_VERSION);

    let snap = read_registry_snapshot(&migrated).unwrap();
    assert_eq!(snap.lifecycle, RegistryLifecycleState::RegistryActive);
    assert_eq!(snap.registry_revision, 9);
    assert_eq!(snap.providers.len(), seeds.len());
    assert_eq!(snap.slots.len(), 8);
    assert_eq!(
        snap.slots.get(ModelSlotKind::DrawText.as_str()),
        Some(&SlotBinding::Unbound {})
    );

    for seed in &seeds {
        let view = snap
            .providers
            .iter()
            .find(|p| p.record.id == seed.id)
            .unwrap_or_else(|| panic!("迁移后缺失供应商 {}", seed.id));
        let rec = &view.record;
        assert_eq!(rec.name, seed.name);
        assert_eq!(rec.protocol, seed.protocol);
        assert_eq!(rec.gateway_preset, seed.preset);
        assert_eq!(rec.base_url, seed.base_url);
        assert_eq!(
            rec.binding_scope,
            compute_binding_scope(seed.protocol, seed.base_url).unwrap()
        );
        assert_eq!(view.has_key, seed.api_key.is_some());
        assert_eq!(
            rec.vendor_id.as_deref(),
            Some(seed.expected_vendor),
            "供应商 {} vendor_id 回填偏差",
            seed.id
        );
        assert_eq!(
            rec.region_id.as_deref(),
            seed.expected_region,
            "供应商 {} region_id 回填偏差",
            seed.id
        );
    }

    // 校验 models 与槽位绑定、出站密钥 100% 完好
    let ds_cn = snap
        .providers
        .iter()
        .find(|p| p.record.id == "prov_v26_ds_cn")
        .unwrap();
    assert_eq!(ds_cn.models.len(), 1);
    assert_eq!(ds_cn.models[0].id, "qwen-image-2.0-pro");

    match resolve_slot_for_outbound(&migrated, ModelSlotKind::DrawImage, &[], |p, _, _| {
        Ok(moss_ai_protocol::url::dashscope_multimodal_url(&p.base_url))
    })
    .unwrap()
    {
        SlotResolution::UseRegistry(target) => {
            assert_eq!(target.outbound.provider_id, "prov_v26_ds_cn");
            assert_eq!(target.outbound.api_key(), Some("sk-v26-ds-cn"));
        }
        SlotResolution::Unbound => panic!("迁移后 draw_image 槽位不应丢失"),
    }
    match resolve_slot_for_outbound(&migrated, ModelSlotKind::LaserFeedback, &[], |_, _, _| {
        Ok(laser_runtime::jev_feedback::TYPESAFE_SYSTEMONE_URL.into())
    })
    .unwrap()
    {
        SlotResolution::UseRegistry(target) => {
            assert_eq!(target.outbound.provider_id, "prov_v26_ts");
            assert_eq!(target.outbound.api_key(), Some("ts-v26-secret"));
        }
        SlotResolution::Unbound => panic!("迁移后 laser_feedback 槽位不应丢失"),
    }

    // 3) 模拟 v27 迁移步骤重入（删除 schema_version >= 27 后重跑）：
    //    不因列已存在报错，且已非空的 vendor_id 绝不被覆写
    migrated
        .test_execute_batch(
            "UPDATE ai_providers
             SET vendor_id = 'openai', region_id = 'default'
             WHERE id = 'prov_v26_custom_relay';
             DELETE FROM schema_version WHERE version >= 27;",
        )
        .unwrap();
    migrated.migrate().unwrap();
    assert_eq!(migrated.schema_version().unwrap(), SCHEMA_VERSION);
    let custom = read_provider_record(&migrated, "prov_v26_custom_relay")
        .unwrap()
        .unwrap();
    assert_eq!(custom.vendor_id.as_deref(), Some("openai"));
    assert_eq!(custom.region_id.as_deref(), Some("default"));
}

#[test]
fn vendor_and_region_validation_inference_update_anti_drift_and_legacy_import() {
    let db = open_db();

    // 1) create_provider 显式合法 vendor_id / region_id 落库并可完整读回
    let explicit = create_provider(
        &db,
        CreateProviderInput {
            name: "显式百炼国际".into(),
            protocol: ProviderProtocolFamily::DashScope,
            vendor_id: Some("dashscope".into()),
            region_id: Some("intl_singapore".into()),
            gateway_preset: None,
            enabled: true,
            base_url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1".into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some("sk-intl-1".into()),
            expected_registry_revision: 0,
        },
        10_000,
    )
    .unwrap();
    assert_eq!(explicit.data.record.vendor_id.as_deref(), Some("dashscope"));
    assert_eq!(
        explicit.data.record.region_id.as_deref(),
        Some("intl_singapore")
    );
    let reloaded = read_provider_record(&db, &explicit.data.record.id)
        .unwrap()
        .unwrap();
    assert_eq!(reloaded.vendor_id.as_deref(), Some("dashscope"));
    assert_eq!(reloaded.region_id.as_deref(), Some("intl_singapore"));
    let mut rev = explicit.registry_revision;

    // 2) create_provider 非法 vendor_id / region_id 或只传 region_id 不传 vendor_id 一律 400 InvalidInput
    for (vid, rid) in [
        (Some("unknown_vendor"), None),
        (Some(""), None),
        (Some("dashscope"), Some("mars_region")),
        (Some("dashscope"), Some("")),
        (Some("custom_openai_compat"), Some("default")),
        (None, Some("cn_beijing")),
    ] {
        let err = create_provider(
            &db,
            CreateProviderInput {
                name: "非法厂商参数".into(),
                protocol: ProviderProtocolFamily::DashScope,
                vendor_id: vid.map(str::to_owned),
                region_id: rid.map(str::to_owned),
                gateway_preset: None,
                enabled: true,
                base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
                key_requirement: KeyRequirement::Required,
                api_key: Some("sk-bad".into()),
                expected_registry_revision: rev,
            },
            10_100,
        )
        .unwrap_err();
        assert_eq!(
            err.error_code(),
            "invalid_input",
            "应拒绝 ({vid:?}, {rid:?})"
        );
        assert_eq!(err.status_code(), 400);
    }
    assert_eq!(read_registry_snapshot(&db).unwrap().registry_revision, rev);

    // 2b) create_provider 显式 vendor_id/region_id 与 protocol 或 base_url 源站不匹配一律 400 InvalidInput
    for (proto, url, vid, rid) in [
        (
            ProviderProtocolFamily::OpenAiCompat,
            "https://relay-a.example.com/v1",
            Some("openai"),
            Some("default"),
        ),
        (
            ProviderProtocolFamily::OpenRouter,
            "https://openrouter.ai/api/v1",
            Some("local_onejev"),
            Some("loopback"),
        ),
        (
            ProviderProtocolFamily::OpenAiCompat,
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            Some("dashscope"),
            None,
        ),
        (
            ProviderProtocolFamily::DashScope,
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            Some("dashscope"),
            Some("intl_singapore"),
        ),
    ] {
        let err = create_provider(
            &db,
            CreateProviderInput {
                name: "协议或源站错配".into(),
                protocol: proto,
                vendor_id: vid.map(str::to_owned),
                region_id: rid.map(str::to_owned),
                gateway_preset: None,
                enabled: true,
                base_url: url.into(),
                key_requirement: KeyRequirement::Required,
                api_key: Some("sk-mismatch".into()),
                expected_registry_revision: rev,
            },
            10_150,
        )
        .unwrap_err();
        assert_eq!(
            err.error_code(),
            "invalid_input",
            "应拒绝协议/源站错配 ({proto:?}, {url}, {vid:?}, {rid:?})"
        );
        assert_eq!(err.status_code(), 400);
    }
    assert_eq!(read_registry_snapshot(&db).unwrap().registry_revision, rev);

    // 3) create_provider 不传 vendor_id/region_id 时自动推断并落库
    let auto_or = create_provider(
        &db,
        CreateProviderInput {
            name: "自动推断 OR".into(),
            protocol: ProviderProtocolFamily::OpenRouter,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://openrouter.ai/api/v1".into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some("sk-or-auto".into()),
            expected_registry_revision: rev,
        },
        10_200,
    )
    .unwrap();
    assert_eq!(auto_or.data.record.vendor_id.as_deref(), Some("openrouter"));
    assert_eq!(auto_or.data.record.region_id.as_deref(), Some("default"));
    rev = auto_or.registry_revision;

    // 4) update_provider：
    //    4a) 仅改名称/启停（未改地址/协议/预设）且未传 vendor_id → 保留原显式 vendor_id/region_id
    let relay_explicit = create_provider(
        &db,
        CreateProviderInput {
            name: "显式 OpenAI 协议中转".into(),
            protocol: ProviderProtocolFamily::OpenAiCompat,
            vendor_id: Some("openai".into()),
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://relay-a.example.com/v1".into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some("sk-relay-a".into()),
            expected_registry_revision: rev,
        },
        10_300,
    )
    .unwrap();
    let relay_id = relay_explicit.data.record.id.clone();
    rev = relay_explicit.registry_revision;

    let renamed = update_provider(
        &db,
        &relay_id,
        UpdateProviderInput {
            name: "显式 OpenAI 协议中转（已改名）".into(),
            protocol: ProviderProtocolFamily::OpenAiCompat,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: false,
            base_url: "https://relay-a.example.com/v1".into(),
            key_requirement: KeyRequirement::Required,
            key_action: KeyAction::Keep {},
            expected_registry_revision: rev,
        },
        10_400,
    )
    .unwrap();
    assert_eq!(renamed.data.record.vendor_id.as_deref(), Some("openai"));
    assert_eq!(renamed.data.record.region_id, None);
    rev = renamed.registry_revision;

    //    4a-2) PUT 改地址/协议但仍回传旧 vendor_id/region_id → 必须返回 400 InvalidInput（绝不静默放行漂移）
    let stale_put_cases = [
        (
            ProviderProtocolFamily::DashScope,
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            Some("dashscope"),
            Some("intl_singapore"),
        ),
        (
            ProviderProtocolFamily::OpenAiCompat,
            "https://api.siliconflow.cn/v1",
            Some("openai"),
            Some("default"),
        ),
        (
            ProviderProtocolFamily::OpenAiCompat,
            "https://api.openai.com/v1",
            Some("dashscope"),
            None,
        ),
    ];
    for (proto, new_url, stale_vid, stale_rid) in stale_put_cases {
        let err = update_provider(
            &db,
            &explicit.data.record.id,
            UpdateProviderInput {
                name: "回传旧厂商错配".into(),
                protocol: proto,
                vendor_id: stale_vid.map(str::to_owned),
                region_id: stale_rid.map(str::to_owned),
                gateway_preset: None,
                enabled: true,
                base_url: new_url.into(),
                key_requirement: KeyRequirement::Required,
                key_action: KeyAction::Set {
                    value: "sk-stale-put".into(),
                },
                expected_registry_revision: rev,
            },
            10_450,
        )
        .unwrap_err();
        assert_eq!(
            err.error_code(),
            "invalid_input",
            "PUT 改地址/协议带旧 vendor/region 必须返 400 ({proto:?}, {new_url}, {stale_vid:?}, {stale_rid:?})"
        );
        assert_eq!(err.status_code(), 400);
    }
    assert_eq!(read_registry_snapshot(&db).unwrap().registry_revision, rev);

    //    4b) 换 base_url 到硅基流动且未显式指定 vendor_id → 重新推导防漂移（openai → siliconflow / cn）
    let moved_sf = update_provider(
        &db,
        &relay_id,
        UpdateProviderInput {
            name: "切换到硅基流动".into(),
            protocol: ProviderProtocolFamily::OpenAiCompat,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://api.siliconflow.cn/v1".into(),
            key_requirement: KeyRequirement::Required,
            key_action: KeyAction::Set {
                value: "sk-sf-new".into(),
            },
            expected_registry_revision: rev,
        },
        10_500,
    )
    .unwrap();
    assert_eq!(
        moved_sf.data.record.vendor_id.as_deref(),
        Some("siliconflow")
    );
    assert_eq!(moved_sf.data.record.region_id.as_deref(), Some("cn"));
    rev = moved_sf.registry_revision;

    //    4c) 再换 base_url 到未知自定义中转且未显式指定 vendor_id → 重新推导并清空旧 region_id
    let moved_custom = update_provider(
        &db,
        &relay_id,
        UpdateProviderInput {
            name: "切换到自建中转".into(),
            protocol: ProviderProtocolFamily::OpenAiCompat,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://my-proxy.example.com/v1".into(),
            key_requirement: KeyRequirement::Required,
            key_action: KeyAction::Set {
                value: "sk-proxy-new".into(),
            },
            expected_registry_revision: rev,
        },
        10_600,
    )
    .unwrap();
    assert_eq!(
        moved_custom.data.record.vendor_id.as_deref(),
        Some("custom_openai_compat")
    );
    assert_eq!(moved_custom.data.record.region_id, None);
    rev = moved_custom.registry_revision;

    //    4d) 本机网关仅切换 gateway_preset（Magpie → Ollama，非标准端口）且未指定 vendor_id → 自动重推导防漂移；
    //        非标准端口未命中预设区域源站，region_id 必为 None，且原样回传推导出的 (vendor_id, region_id) 更新必通过校验
    let local_gw = create_provider(
        &db,
        CreateProviderInput {
            name: "本机自定端口网关".into(),
            protocol: ProviderProtocolFamily::LocalGateway,
            vendor_id: None,
            region_id: None,
            gateway_preset: Some(LocalGatewayPreset::Magpie),
            enabled: true,
            base_url: "http://127.0.0.1:19999/v1".into(),
            key_requirement: KeyRequirement::Optional,
            api_key: None,
            expected_registry_revision: rev,
        },
        10_700,
    )
    .unwrap();
    assert_eq!(local_gw.data.record.vendor_id.as_deref(), Some("magpie"));
    assert_eq!(local_gw.data.record.region_id, None);
    rev = local_gw.registry_revision;

    let switched_ollama = update_provider(
        &db,
        &local_gw.data.record.id,
        UpdateProviderInput {
            name: "本机自定端口网关".into(),
            protocol: ProviderProtocolFamily::LocalGateway,
            vendor_id: None,
            region_id: None,
            gateway_preset: Some(LocalGatewayPreset::Ollama),
            enabled: true,
            base_url: "http://127.0.0.1:19999/v1".into(),
            key_requirement: KeyRequirement::Optional,
            key_action: KeyAction::Keep {},
            expected_registry_revision: rev,
        },
        10_800,
    )
    .unwrap();
    assert_eq!(
        switched_ollama.data.record.vendor_id.as_deref(),
        Some("ollama")
    );
    assert_eq!(switched_ollama.data.record.region_id, None);
    rev = switched_ollama.registry_revision;

    let roundtrip_local = update_provider(
        &db,
        &local_gw.data.record.id,
        UpdateProviderInput {
            name: "本机自定端口网关（回传推导标签）".into(),
            protocol: ProviderProtocolFamily::LocalGateway,
            vendor_id: switched_ollama.data.record.vendor_id.clone(),
            region_id: switched_ollama.data.record.region_id.clone(),
            gateway_preset: Some(LocalGatewayPreset::Ollama),
            enabled: true,
            base_url: "http://127.0.0.1:19999/v1".into(),
            key_requirement: KeyRequirement::Optional,
            key_action: KeyAction::Keep {},
            expected_registry_revision: rev,
        },
        10_820,
    )
    .unwrap();
    assert_eq!(
        roundtrip_local.data.record.vendor_id.as_deref(),
        Some("ollama")
    );
    assert_eq!(roundtrip_local.data.record.region_id, None);
    rev = roundtrip_local.registry_revision;

    //    4d-2) 跨协议使用另一厂商官方地址（如 OpenAiCompat 配百炼兼容层地址）自动推导为 custom_openai_compat + None，
    //          回传该推导结果调用 PUT 也必须自洽通过（绝不因推导产出跨协议标签而在下次编辑时 400）
    let cross_proto = create_provider(
        &db,
        CreateProviderInput {
            name: "OpenAI 兼容模式连百炼".into(),
            protocol: ProviderProtocolFamily::OpenAiCompat,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some("sk-compat-ds".into()),
            expected_registry_revision: rev,
        },
        10_850,
    )
    .unwrap();
    assert_eq!(
        cross_proto.data.record.vendor_id.as_deref(),
        Some("custom_openai_compat")
    );
    assert_eq!(cross_proto.data.record.region_id, None);
    rev = cross_proto.registry_revision;

    let roundtrip_cross_proto = update_provider(
        &db,
        &cross_proto.data.record.id,
        UpdateProviderInput {
            name: "OpenAI 兼容模式连百炼（已改名）".into(),
            protocol: ProviderProtocolFamily::OpenAiCompat,
            vendor_id: cross_proto.data.record.vendor_id.clone(),
            region_id: cross_proto.data.record.region_id.clone(),
            gateway_preset: None,
            enabled: true,
            base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
            key_requirement: KeyRequirement::Required,
            key_action: KeyAction::Keep {},
            expected_registry_revision: rev,
        },
        10_880,
    )
    .unwrap();
    assert_eq!(
        roundtrip_cross_proto.data.record.vendor_id.as_deref(),
        Some("custom_openai_compat")
    );
    assert_eq!(roundtrip_cross_proto.data.record.region_id, None);
    rev = roundtrip_cross_proto.registry_revision;

    //    4e) update_provider 显式指定合法/非法 vendor_id & region_id
    let explicit_upd = update_provider(
        &db,
        &explicit.data.record.id,
        UpdateProviderInput {
            name: "切换千问 MaaS".into(),
            protocol: ProviderProtocolFamily::DashScope,
            vendor_id: Some("dashscope".into()),
            region_id: Some("cn_qianwen_maas".into()),
            gateway_preset: None,
            enabled: true,
            base_url: "https://maas.qianwenaiapi.com/compatible-mode/v1".into(),
            key_requirement: KeyRequirement::Required,
            key_action: KeyAction::Set {
                value: "sk-maas-1".into(),
            },
            expected_registry_revision: rev,
        },
        10_900,
    )
    .unwrap();
    assert_eq!(
        explicit_upd.data.record.vendor_id.as_deref(),
        Some("dashscope")
    );
    assert_eq!(
        explicit_upd.data.record.region_id.as_deref(),
        Some("cn_qianwen_maas")
    );
    rev = explicit_upd.registry_revision;

    for (vid, rid) in [
        (Some("bogus_vendor"), None),
        (Some("dashscope"), Some("bad_region")),
        (None, Some("cn_beijing")),
    ] {
        let err = update_provider(
            &db,
            &explicit.data.record.id,
            UpdateProviderInput {
                name: "非法更新".into(),
                protocol: ProviderProtocolFamily::DashScope,
                vendor_id: vid.map(str::to_owned),
                region_id: rid.map(str::to_owned),
                gateway_preset: None,
                enabled: true,
                base_url: "https://maas.qianwenaiapi.com/compatible-mode/v1".into(),
                key_requirement: KeyRequirement::Required,
                key_action: KeyAction::Keep {},
                expected_registry_revision: rev,
            },
            11_000,
        )
        .unwrap_err();
        assert_eq!(err.error_code(), "invalid_input");
        assert_eq!(err.status_code(), 400);
    }
    assert_eq!(read_registry_snapshot(&db).unwrap().registry_revision, rev);

    // 5) auto_migrate_legacy_to_registry 写入的供应商同样自动填充 vendor_id / region_id
    let import_tmp = tempfile::tempdir().unwrap();
    let import_db = open_db();
    import_db
        .set_secret("draw_ai_api_key", "sk-or-legacy-imp", 1.0)
        .unwrap();
    import_db
        .set_secret("voice.llm.main", "sk-ds-legacy-imp", 1.0)
        .unwrap();
    std::fs::write(
        import_tmp.path().join("settings.json"),
        serde_json::to_string(&json!({
            "draw_ai": {
                "enabled": true,
                "provider": "openrouter",
                "base_url": "https://openrouter.ai/api/v1",
                "image_model": "openai/gpt-image-1"
            },
            "voice": {
                "builtin_models": {
                    "llm_active": "ds",
                    "llm_profiles": [{
                        "id": "ds",
                        "name": "主百炼",
                        "kind": "openai",
                        "url": "https://dashscope.aliyuncs.com/compatible-mode/v1",
                        "model": "qwen-plus"
                    }]
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();
    auto_migrate_legacy_to_registry(&import_db, import_tmp.path(), 21_000).unwrap();
    let imported = read_registry_snapshot(&import_db).unwrap();
    let imp_or = imported
        .providers
        .iter()
        .find(|p| p.record.protocol == ProviderProtocolFamily::OpenRouter)
        .unwrap();
    assert_eq!(imp_or.record.vendor_id.as_deref(), Some("openrouter"));
    assert_eq!(imp_or.record.region_id.as_deref(), Some("default"));
    let imp_ds = imported
        .providers
        .iter()
        .find(|p| p.record.protocol == ProviderProtocolFamily::DashScope)
        .unwrap();
    assert_eq!(imp_ds.record.vendor_id.as_deref(), Some("dashscope"));
    assert_eq!(imp_ds.record.region_id.as_deref(), Some("cn_beijing"));
}

#[test]
fn voice_protocols_crud_optional_key_ssrf_ws_and_cross_protocol_gates() {
    use ModelSlotKind::{DrawImage, LaserFeedback, VoiceAsr, VoiceLlm, VoiceTts};
    use ProviderProtocolFamily::{DoubaoWs, EdgeTts, GptSovits, OpenAiCompat};

    let db = open_db();
    let mut rev = 0;

    // 1) DoubaoWs：单框兼容新版 API Key 与旧版 APPID:Token，拒绝 Optional、非回环 ws://、http(s)://、私网/元数据 wss:// 与自环端口
    let doubao = create_provider(
        &db,
        CreateProviderInput {
            name: "豆包流式官方".into(),
            protocol: DoubaoWs,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async".into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some("12345678:legacy-access-token".into()),
            expected_registry_revision: rev,
        },
        10_000,
    )
    .unwrap();
    rev = doubao.registry_revision;
    let doubao_rec = doubao.data.record;
    assert_eq!(
        doubao_rec.auth_header_scheme,
        AuthHeaderScheme::DoubaoApiKeyOrPair
    );
    assert_eq!(doubao_rec.vendor_id.as_deref(), Some("doubao"));
    assert_eq!(doubao_rec.region_id.as_deref(), Some("default"));
    assert_eq!(doubao_rec.binding_scope.approved_service_path_prefix, "");

    // 单一豆包供应商同时绑定 VoiceAsr 与 VoiceTts，均通过有效 URL 推导与 A01 范围校验
    rev = set_slot_binding(
        &db,
        VoiceAsr,
        SlotBinding::RegistryRef {
            provider_id: doubao_rec.id.clone(),
            model_id: "volc.bigasr.sauc.duration".into(),
            expected_binding_scope: doubao_rec.binding_scope.clone(),
            extras: SlotExtras::default(),
            fallback: None,
        },
        rev,
        10_100,
    )
    .unwrap()
    .registry_revision;
    rev = set_slot_binding(
        &db,
        VoiceTts,
        SlotBinding::RegistryRef {
            provider_id: doubao_rec.id.clone(),
            model_id: "seed-tts-2.0".into(),
            expected_binding_scope: doubao_rec.binding_scope.clone(),
            extras: SlotExtras {
                voice: Some("zh_female_cancan_mars_bigtts".into()),
                speed: Some(1.1),
                ..SlotExtras::default()
            },
            fallback: None,
        },
        rev,
        10_200,
    )
    .unwrap()
    .registry_revision;

    for (slot, expected_suffix) in [
        (VoiceAsr, "/api/v3/sauc/bigmodel_async"),
        (VoiceTts, "/api/v3/tts/bidirection"),
    ] {
        let SlotResolution::UseRegistry(target) =
            resolve_slot_for_outbound(&db, slot, &[18765], |p, m, _| {
                resolve_slot_effective_url(slot, p.protocol, &p.base_url, m)
                    .map_err(ProviderRegistryError::InvalidInput)
            })
            .unwrap()
        else {
            panic!("expected UseRegistry for {slot:?}");
        };
        assert!(target.outbound.effective_url.ends_with(expected_suffix));
        assert_eq!(
            target.outbound.api_key(),
            Some("12345678:legacy-access-token")
        );
        assert_eq!(
            target.outbound.auth_header_scheme,
            AuthHeaderScheme::DoubaoApiKeyOrPair
        );
    }

    // 豆包拒绝免密、非回环 ws://、http/https、私网/云元数据 wss:// 与 MOSS 自环端口
    assert_eq!(
        create_provider(
            &db,
            CreateProviderInput {
                name: "豆包免密非法".into(),
                protocol: DoubaoWs,
                vendor_id: None,
                region_id: None,
                gateway_preset: None,
                enabled: true,
                base_url: DoubaoWs.default_base_url().into(),
                key_requirement: KeyRequirement::Optional,
                api_key: None,
                expected_registry_revision: rev,
            },
            10_250,
        )
        .unwrap_err()
        .error_code(),
        "invalid_input"
    );
    for bad_doubao_url in [
        "ws://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
        "ws://192.168.1.50:9100/api/v3/sauc/bigmodel_async",
        "https://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
        "wss://169.254.169.254/api/v3/sauc/bigmodel_async",
        "wss://192.168.1.50/api/v3/sauc/bigmodel_async",
        "wss://10.0.0.1/api/v3/sauc/bigmodel_async",
        "wss://0.0.0.0/api/v3/sauc/bigmodel_async",
    ] {
        assert_eq!(
            verify_draft_outbound_url(DoubaoWs, bad_doubao_url, &[18765])
                .unwrap_err()
                .error_code(),
            "invalid_input",
            "DoubaoWs 必须拒绝 {bad_doubao_url}"
        );
    }
    assert!(verify_draft_outbound_url(DoubaoWs, "ws://127.0.0.1:9100/mock", &[18765]).is_ok());
    assert_eq!(
        verify_draft_outbound_url(DoubaoWs, "ws://127.0.0.1:18765/mock", &[18765])
            .unwrap_err()
            .error_code(),
        "self_loopback_port_forbidden"
    );

    // 豆包单框同时兼容新版控制台纯 API Key（无冒号）
    let doubao_new_key = create_provider(
        &db,
        CreateProviderInput {
            name: "豆包新版 API Key".into(),
            protocol: DoubaoWs,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "wss://openspeech.bytedance.com/api/v3/tts/bidirection".into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some("volc-plain-api-key-only".into()),
            expected_registry_revision: rev,
        },
        10_260,
    )
    .unwrap();
    rev = doubao_new_key.registry_revision;
    assert_eq!(
        verify_provider_outbound_target(
            &db,
            &doubao_new_key.data.record.id,
            "wss://openspeech.bytedance.com/api/v3/tts/bidirection",
            &[],
            true,
        )
        .unwrap()
        .api_key(),
        Some("volc-plain-api-key-only")
    );

    // 2) EdgeTts：免密协议，仅允许官方 wss:// 或本机回环 ws://，拒绝 Required 与保存密钥，拒绝非官方外网
    assert_eq!(
        create_provider(
            &db,
            CreateProviderInput {
                name: "Edge 必填密非法".into(),
                protocol: EdgeTts,
                vendor_id: None,
                region_id: None,
                gateway_preset: None,
                enabled: true,
                base_url: EdgeTts.default_base_url().into(),
                key_requirement: KeyRequirement::Required,
                api_key: None,
                expected_registry_revision: rev,
            },
            10_300,
        )
        .unwrap_err()
        .error_code(),
        "invalid_input"
    );
    assert_eq!(
        create_provider(
            &db,
            CreateProviderInput {
                name: "Edge 带密钥非法".into(),
                protocol: EdgeTts,
                vendor_id: None,
                region_id: None,
                gateway_preset: None,
                enabled: true,
                base_url: EdgeTts.default_base_url().into(),
                key_requirement: KeyRequirement::Optional,
                api_key: Some("sk-should-reject".into()),
                expected_registry_revision: rev,
            },
            10_310,
        )
        .unwrap_err()
        .error_code(),
        "invalid_input"
    );
    for bad_edge_url in [
        "wss://evil.example.com/consumer/speech/synthesize/readaloud/edge/v1",
        "ws://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
        "ws://192.168.1.50:9200/edge",
        "https://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
    ] {
        assert_eq!(
            verify_draft_outbound_url(EdgeTts, bad_edge_url, &[18765])
                .unwrap_err()
                .error_code(),
            "invalid_input",
            "EdgeTts 必须拒绝 {bad_edge_url}"
        );
    }

    let edge = create_provider(
        &db,
        CreateProviderInput {
            name: "微软 Edge 朗读".into(),
            protocol: EdgeTts,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: EdgeTts.default_base_url().into(),
            key_requirement: KeyRequirement::Optional,
            api_key: None,
            expected_registry_revision: rev,
        },
        10_320,
    )
    .unwrap();
    rev = edge.registry_revision;
    let edge_rec = edge.data.record;
    assert_eq!(edge_rec.auth_header_scheme, AuthHeaderScheme::None);
    assert!(!edge.data.has_key);

    rev = set_slot_binding(
        &db,
        VoiceTts,
        SlotBinding::RegistryRef {
            provider_id: edge_rec.id.clone(),
            model_id: "edge-tts".into(),
            expected_binding_scope: edge_rec.binding_scope.clone(),
            extras: SlotExtras {
                voice: Some("zh-CN-XiaoxiaoNeural".into()),
                speed: Some(1.0),
                ..SlotExtras::default()
            },
            fallback: None,
        },
        rev,
        10_350,
    )
    .unwrap()
    .registry_revision;

    match inspect_slot_binding(&db, VoiceTts).unwrap() {
        SlotBindingInspection::RegistryRef {
            valid,
            has_key,
            reason,
            ..
        } => {
            assert!(valid, "免密 EdgeTts 绑定应健康有效: {reason:?}");
            assert!(!has_key);
        }
        other => panic!("expected RegistryRef, got {other:?}"),
    }
    let SlotResolution::UseRegistry(edge_target) =
        resolve_slot_for_outbound(&db, VoiceTts, &[18765], |p, m, _| {
            resolve_slot_effective_url(VoiceTts, p.protocol, &p.base_url, m)
                .map_err(ProviderRegistryError::InvalidInput)
        })
        .unwrap()
    else {
        panic!("expected UseRegistry");
    };
    assert_eq!(edge_target.outbound.api_key(), None);
    assert_eq!(
        edge_target.outbound.auth_header_scheme,
        AuthHeaderScheme::None
    );

    // 3) GptSovits：私网/回环 http:// 与公网 https:// 放行，拒公网 http://、云元数据 169.254.169.254、fe80::1 与 ws://
    for ok_sovits_url in [
        "http://127.0.0.1:9880",
        "http://localhost:9880/tts",
        "http://192.168.1.50:9880/tts",
        "http://10.0.0.8:9881/proxy/tts",
        "http://100.64.0.10:9880",
        "http://[fd00::1]:9880/tts",
        "https://clone.example.com/tenant-a/tts",
    ] {
        assert!(
            verify_draft_outbound_url(GptSovits, ok_sovits_url, &[18765]).is_ok(),
            "GptSovits 应放行 {ok_sovits_url}"
        );
    }
    for bad_sovits_url in [
        "http://clone.example.com/tts",
        "http://8.8.8.8:9880/tts",
        "http://169.254.169.254:9880/tts",
        "https://169.254.169.254/tts",
        "http://[fe80::1]:9880/tts",
        "https://0.0.0.0/tts",
        "wss://127.0.0.1:9880/tts",
    ] {
        assert_eq!(
            verify_draft_outbound_url(GptSovits, bad_sovits_url, &[18765])
                .unwrap_err()
                .error_code(),
            "invalid_input",
            "GptSovits 必须拒绝 {bad_sovits_url}"
        );
    }

    // GptSovits 免密局域网实例：inspect 与 outbound 均健康通过
    let sovits_anon = create_provider(
        &db,
        CreateProviderInput {
            name: "局域网 GPT-SoVITS".into(),
            protocol: GptSovits,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "http://192.168.1.50:9880".into(),
            key_requirement: KeyRequirement::Optional,
            api_key: None,
            expected_registry_revision: rev,
        },
        10_400,
    )
    .unwrap();
    rev = sovits_anon.registry_revision;
    let sovits_rec = sovits_anon.data.record;
    assert_eq!(
        sovits_rec.auth_header_scheme,
        AuthHeaderScheme::AuthorizationBearer
    );
    rev = set_slot_binding(
        &db,
        VoiceTts,
        SlotBinding::RegistryRef {
            provider_id: sovits_rec.id.clone(),
            model_id: "gpt-sovits".into(),
            expected_binding_scope: sovits_rec.binding_scope.clone(),
            extras: SlotExtras {
                voice: Some("/srv/voices/ref.wav".into()),
                speed: Some(1.0),
                prompt_text: Some("你好，我是小智。".into()),
                ..SlotExtras::default()
            },
            fallback: None,
        },
        rev,
        10_420,
    )
    .unwrap()
    .registry_revision;
    match inspect_slot_binding(&db, VoiceTts).unwrap() {
        SlotBindingInspection::RegistryRef {
            valid,
            has_key,
            extras,
            ..
        } => {
            assert!(valid);
            assert!(!has_key);
            assert_eq!(extras.prompt_text.as_deref(), Some("你好，我是小智。"));
        }
        other => panic!("expected RegistryRef, got {other:?}"),
    }
    let SlotResolution::UseRegistry(sovits_target) =
        resolve_slot_for_outbound(&db, VoiceTts, &[18765], |p, m, _| {
            resolve_slot_effective_url(VoiceTts, p.protocol, &p.base_url, m)
                .map_err(ProviderRegistryError::InvalidInput)
        })
        .unwrap()
    else {
        panic!("expected UseRegistry");
    };
    assert_eq!(
        sovits_target.outbound.effective_url,
        "http://192.168.1.50:9880/tts"
    );
    assert_eq!(sovits_target.outbound.api_key(), None);

    // 4) GptSovits 带可选 Bearer 密钥时仍严守 A02 范围指纹与跨协议拒绝
    let sovits_keyed = create_provider(
        &db,
        CreateProviderInput {
            name: "公网反代 GPT-SoVITS".into(),
            protocol: GptSovits,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://clone.example.com/tenant-a".into(),
            key_requirement: KeyRequirement::Optional,
            api_key: Some("tok-sovits-a".into()),
            expected_registry_revision: rev,
        },
        10_450,
    )
    .unwrap();
    rev = sovits_keyed.registry_revision;
    let wrong_sovits_scope =
        compute_binding_scope(GptSovits, "https://clone.example.com/tenant-b").unwrap();
    let orig_sovits_scope_json =
        serde_json::to_string(&sovits_keyed.data.record.binding_scope).unwrap();
    db.set_secret(
        &provider_binding_scope_secret_name(&sovits_keyed.data.record.id),
        &serde_json::to_string(&wrong_sovits_scope).unwrap(),
        2.0,
    )
    .unwrap();
    assert_eq!(
        verify_effective_url_and_load_secret(
            &db,
            &sovits_keyed.data.record,
            None,
            "https://clone.example.com/tenant-a/tts",
            &[],
            true,
        )
        .unwrap_err()
        .error_code(),
        "secret_binding_scope_mismatch",
        "Optional GptSovits 存在密钥时仍须严守 A02 范围指纹核验"
    );
    db.set_secret(
        &provider_binding_scope_secret_name(&sovits_keyed.data.record.id),
        &orig_sovits_scope_json,
        2.5,
    )
    .unwrap();
    assert_eq!(
        verify_request_url_in_scope(
            OpenAiCompat,
            &sovits_keyed.data.record.binding_scope,
            "https://clone.example.com/tenant-a/tts",
            &[]
        )
        .unwrap_err()
        .error_code(),
        "effective_url_scope_mismatch",
        "跨协议请求核验必须被拦截"
    );
    // 跨协议 expected_binding_scope 绑定槽位必须 409 slot_binding_scope_mismatch
    let mut cross_scope = sovits_keyed.data.record.binding_scope.clone();
    cross_scope.protocol = OpenAiCompat;
    assert_eq!(
        set_slot_binding(
            &db,
            VoiceTts,
            SlotBinding::RegistryRef {
                provider_id: sovits_keyed.data.record.id.clone(),
                model_id: "gpt-sovits".into(),
                expected_binding_scope: cross_scope,
                extras: SlotExtras::default(),
                fallback: None,
            },
            rev,
            10_460,
        )
        .unwrap_err()
        .error_code(),
        "slot_binding_scope_mismatch"
    );

    // 5) 3 个语音协议全部禁止绑定到非语音槽位（DrawImage / LaserFeedback / VoiceLlm 等）
    for (prov, model) in [
        (&doubao_rec, "seed-tts-2.0"),
        (&edge_rec, "edge-tts"),
        (&sovits_rec, "gpt-sovits"),
    ] {
        for forbidden_slot in [DrawImage, LaserFeedback, VoiceLlm] {
            let err = set_slot_binding(
                &db,
                forbidden_slot,
                SlotBinding::RegistryRef {
                    provider_id: prov.id.clone(),
                    model_id: model.into(),
                    expected_binding_scope: prov.binding_scope.clone(),
                    extras: SlotExtras::default(),
                    fallback: None,
                },
                rev,
                10_500,
            )
            .unwrap_err();
            assert_eq!(err.error_code(), "invalid_input");
        }
    }

    // 6) 篡改 EdgeTts 落盘注入密钥或非法外网地址：evaluate_registry_lifecycle 必须 fail-closed
    let db_tamper = open_db();
    let e = create_provider(
        &db_tamper,
        CreateProviderInput {
            name: "Edge 篡改检验".into(),
            protocol: EdgeTts,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: EdgeTts.default_base_url().into(),
            key_requirement: KeyRequirement::Optional,
            api_key: None,
            expected_registry_revision: 0,
        },
        1_000,
    )
    .unwrap();
    let e_scope_json = serde_json::to_string(&e.data.record.binding_scope).unwrap();
    db_tamper
        .set_secret(
            &provider_api_key_secret_name(&e.data.record.id),
            "sk-injected",
            2.0,
        )
        .unwrap();
    db_tamper
        .set_secret(
            &provider_binding_scope_secret_name(&e.data.record.id),
            &e_scope_json,
            2.0,
        )
        .unwrap();
    assert_eq!(
        evaluate_registry_lifecycle(&db_tamper)
            .unwrap_err()
            .error_code(),
        "registry_corrupted_or_inconsistent"
    );
}

#[test]
fn slot_extras_prompt_text_validation_normalization_and_drift_fail_closed() {
    use ModelSlotKind::{VoiceAsr, VoiceLlm, VoiceTts};
    use ProviderProtocolFamily::{DashScope, DoubaoWs, EdgeTts, GptSovits, OpenAiCompat};

    let db = open_db();
    let sovits = create_provider(
        &db,
        CreateProviderInput {
            name: "自建克隆".into(),
            protocol: GptSovits,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "http://127.0.0.1:9880".into(),
            key_requirement: KeyRequirement::Optional,
            api_key: None,
            expected_registry_revision: 0,
        },
        1_000,
    )
    .unwrap();
    let mut rev = sovits.registry_revision;

    // 1) VoiceTts + GptSovits：去首尾空白归一化、放行 500 字上限、放行 >120 字节参考音频路径、纯空白归一为 None
    let long_ref_path = format!(
        "/srv/workshop/voices/{}/reference_audio.wav",
        "a".repeat(160)
    );
    let exact_500 = "声".repeat(500);
    let ok = set_slot_binding(
        &db,
        VoiceTts,
        SlotBinding::RegistryRef {
            provider_id: sovits.data.record.id.clone(),
            model_id: "gpt-sovits".into(),
            expected_binding_scope: sovits.data.record.binding_scope.clone(),
            extras: SlotExtras {
                voice: Some(long_ref_path.clone()),
                speed: Some(1.0),
                prompt_text: Some(format!("  {exact_500}  ")),
                ..SlotExtras::default()
            },
            fallback: None,
        },
        rev,
        1_100,
    )
    .unwrap();
    rev = ok.registry_revision;
    if let SlotBinding::RegistryRef { extras, .. } = ok.data {
        assert_eq!(extras.prompt_text.as_deref(), Some(exact_500.as_str()));
        assert_eq!(extras.voice.as_deref(), Some(long_ref_path.as_str()));
    } else {
        panic!("expected RegistryRef");
    }

    let blank_ok = set_slot_binding(
        &db,
        VoiceTts,
        SlotBinding::RegistryRef {
            provider_id: sovits.data.record.id.clone(),
            model_id: "gpt-sovits".into(),
            expected_binding_scope: sovits.data.record.binding_scope.clone(),
            extras: SlotExtras {
                prompt_text: Some("   ".into()),
                ..SlotExtras::default()
            },
            fallback: None,
        },
        rev,
        1_150,
    )
    .unwrap();
    rev = blank_ok.registry_revision;
    if let SlotBinding::RegistryRef { extras, .. } = blank_ok.data {
        assert_eq!(
            extras.prompt_text, None,
            "纯空白 prompt_text 必须归一为 None"
        );
    }

    // 2) 超 500 字或含控制字符拒绝
    for bad_prompt in [
        "声".repeat(501),
        "第一行\n第二行".into(),
        "\t".into(),
        "含\0空字节".into(),
    ] {
        assert_eq!(
            set_slot_binding(
                &db,
                VoiceTts,
                SlotBinding::RegistryRef {
                    provider_id: sovits.data.record.id.clone(),
                    model_id: "gpt-sovits".into(),
                    expected_binding_scope: sovits.data.record.binding_scope.clone(),
                    extras: SlotExtras {
                        prompt_text: Some(bad_prompt),
                        ..SlotExtras::default()
                    },
                    fallback: None,
                },
                rev,
                1_200,
            )
            .unwrap_err()
            .error_code(),
            "invalid_input"
        );
    }

    // 3) 非 (VoiceTts + GptSovits) 携带非空 prompt_text 一律拒绝
    let dash = create_provider(
        &db,
        CreateProviderInput {
            name: "百炼语音".into(),
            protocol: DashScope,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: DashScope.default_base_url().into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some("sk-dash-1".into()),
            expected_registry_revision: rev,
        },
        1_250,
    )
    .unwrap();
    rev = dash.registry_revision;

    let doubao = create_provider(
        &db,
        CreateProviderInput {
            name: "豆包语音".into(),
            protocol: DoubaoWs,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: DoubaoWs.default_base_url().into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some("123456:tok".into()),
            expected_registry_revision: rev,
        },
        1_260,
    )
    .unwrap();
    rev = doubao.registry_revision;

    let edge = create_provider(
        &db,
        CreateProviderInput {
            name: "Edge 语音".into(),
            protocol: EdgeTts,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: EdgeTts.default_base_url().into(),
            key_requirement: KeyRequirement::Optional,
            api_key: None,
            expected_registry_revision: rev,
        },
        1_270,
    )
    .unwrap();
    rev = edge.registry_revision;

    let oai = create_provider(
        &db,
        CreateProviderInput {
            name: "OpenAI 语音".into(),
            protocol: OpenAiCompat,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: OpenAiCompat.default_base_url().into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some("sk-oai-1".into()),
            expected_registry_revision: rev,
        },
        1_280,
    )
    .unwrap();
    rev = oai.registry_revision;

    for (slot, rec, model) in [
        (VoiceTts, &dash.data.record, "qwen3-tts-flash"),
        (VoiceTts, &doubao.data.record, "seed-tts-2.0"),
        (VoiceTts, &edge.data.record, "edge-tts"),
        (VoiceTts, &oai.data.record, "tts-1"),
        (VoiceAsr, &doubao.data.record, "volc.bigasr.sauc.duration"),
        (VoiceLlm, &oai.data.record, "gpt-4o-mini"),
    ] {
        assert_eq!(
            set_slot_binding(
                &db,
                slot,
                SlotBinding::RegistryRef {
                    provider_id: rec.id.clone(),
                    model_id: model.into(),
                    expected_binding_scope: rec.binding_scope.clone(),
                    extras: SlotExtras {
                        prompt_text: Some("禁止携带原话".into()),
                        ..SlotExtras::default()
                    },
                    fallback: None,
                },
                rev,
                1_300,
            )
            .unwrap_err()
            .error_code(),
            "invalid_input",
            "({slot:?}, {:?}) 必须拒绝非空 prompt_text",
            rec.protocol
        );
    }

    // 4) 模拟库内漂移（DashScope voice_tts 被写入非空 prompt_text）：inspect 与 outbound 双双拦截
    let drifted = SlotBinding::RegistryRef {
        provider_id: dash.data.record.id.clone(),
        model_id: "qwen3-tts-flash".into(),
        expected_binding_scope: dash.data.record.binding_scope.clone(),
        extras: SlotExtras {
            prompt_text: Some("篡改残留原话".into()),
            ..SlotExtras::default()
        },
        fallback: None,
    };
    let drifted_json = serde_json::to_string(&drifted).unwrap().replace('\'', "''");
    db.test_execute_batch(&format!(
        "UPDATE ai_slots SET binding_json = '{drifted_json}' WHERE slot_kind = 'voice_tts';"
    ))
    .unwrap();
    match inspect_slot_binding(&db, VoiceTts).unwrap() {
        SlotBindingInspection::RegistryRef { valid, reason, .. } => {
            assert!(!valid);
            assert!(
                reason.as_deref().unwrap_or("").contains("prompt_text"),
                "{reason:?}"
            );
        }
        other => panic!("expected RegistryRef, got {other:?}"),
    }
    assert_eq!(
        resolve_slot_for_outbound(&db, VoiceTts, &[], |p, m, _| {
            resolve_slot_effective_url(VoiceTts, p.protocol, &p.base_url, m)
                .map_err(ProviderRegistryError::InvalidInput)
        })
        .unwrap_err()
        .error_code(),
        "invalid_input"
    );
}

#[test]
fn auto_migrate_supports_doubao_edge_and_gpt_sovits_and_clusters_doubao_asr_tts() {
    let tmp = tempfile::tempdir().unwrap();
    let db = open_db();
    db.set_secret("voice.asr.profile.db_asr", "10086:shared-doubao-tok", 1.0)
        .unwrap();
    db.set_secret("voice.tts.profile.db_tts", "10086:shared-doubao-tok", 1.0)
        .unwrap();
    // 模拟旧 voice.tts.main 残留其他供应商密钥：Edge TTS 绝不得借用该密钥
    db.set_secret(
        "voice.tts.main",
        "tok-old-dashscope-must-not-leak-to-edge",
        1.0,
    )
    .unwrap();

    std::fs::write(
        tmp.path().join("settings.json"),
        serde_json::to_string(&json!({
            "voice": {
                "builtin_models": {
                    "asr_active": "db_asr",
                    "asr_profiles": [{
                        "id": "db_asr",
                        "name": "豆包识别",
                        "kind": "doubao",
                        "url": "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
                        "model": "volc.bigasr.sauc.duration"
                    }],
                    "tts_active": "edge_free",
                    "tts_profiles": [
                        {
                            "id": "db_tts",
                            "name": "豆包合成",
                            "kind": "doubao",
                            "url": "wss://openspeech.bytedance.com/api/v3/tts/bidirection",
                            "model": "seed-tts-2.0",
                            "voice": "zh_female_cancan_mars_bigtts"
                        },
                        {
                            "id": "edge_free",
                            "name": "微软免费朗读",
                            "kind": "edge",
                            "url": "",
                            "model": "",
                            "voice": "zh-CN-XiaoxiaoNeural"
                        },
                        {
                            "id": "clone_lan",
                            "name": "客厅N卡克隆",
                            "kind": "gpt_sovits",
                            "url": "http://192.168.1.50:9880/tts",
                            "model": "gpt-sovits",
                            "voice": "/srv/ref.wav",
                            "prompt_text": "参考原话"
                        }
                    ]
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let outcome = auto_migrate_legacy_to_registry(&db, tmp.path(), 50_000).unwrap();
    let AutoMigrateOutcome::Migrated {
        created_providers, ..
    } = outcome
    else {
        panic!("expected Migrated, got {outcome:?}");
    };
    // 豆包 ASR + TTS 同源同归属同密钥合并为 1 条，另加 Edge + GptSovits 共 3 条供应商
    assert_eq!(created_providers, 3);

    let snap = read_registry_snapshot(&db).unwrap();
    assert_eq!(snap.providers.len(), 3);

    let doubao = snap
        .providers
        .iter()
        .find(|p| p.record.protocol == ProviderProtocolFamily::DoubaoWs)
        .unwrap();
    assert!(doubao.has_key);
    assert!(
        doubao
            .models
            .iter()
            .any(|m| m.id == "volc.bigasr.sauc.duration")
    );
    assert!(doubao.models.iter().any(|m| m.id == "seed-tts-2.0"));

    let edge = snap
        .providers
        .iter()
        .find(|p| p.record.protocol == ProviderProtocolFamily::EdgeTts)
        .unwrap();
    assert!(!edge.has_key, "Edge TTS 绝不能借用 voice.tts.main 旧密钥");
    assert_eq!(edge.record.key_requirement, KeyRequirement::Optional);
    assert_eq!(
        edge.record.base_url,
        ProviderProtocolFamily::EdgeTts.default_base_url()
    );

    let sovits = snap
        .providers
        .iter()
        .find(|p| p.record.protocol == ProviderProtocolFamily::GptSovits)
        .unwrap();
    assert!(!sovits.has_key);
    assert_eq!(sovits.record.key_requirement, KeyRequirement::Optional);
    assert_eq!(sovits.record.base_url, "http://192.168.1.50:9880");
}

#[test]
fn auto_migrate_legacy_to_registry_full_lifecycle_backup_idempotency_and_rollback() {
    use ModelSlotKind::{
        DrawImage, DrawText, LaserFeedback, VoiceAsr, VoiceJev, VoiceLlm, VoiceTts,
    };
    use ProviderProtocolFamily::{DoubaoWs, EdgeTts, GptSovits, OpenRouter};

    // 1) 完整迁移：旧 HTTP（draw_ai / llm / jev）+ doubao（ASR+TTS 合并单条）+ gpt_sovits（含 prompt_text），
    //    同时存在 builtin_local（local_*）与 builtin_colab，验证先原子备份、单事务写库、跳过 local_* 与 Colab、二次调用 O(1) 幂等
    {
        let tmp = tempfile::tempdir().unwrap();
        let settings_file = tmp.path().join("settings.json");
        let backup_file = tmp.path().join(LEGACY_SETTINGS_BACKUP_FILE_NAME);
        let original_json = serde_json::to_string_pretty(&json!({
            "draw_ai": {
                "enabled": true,
                "provider": "openrouter",
                "base_url": "https://openrouter.ai/api/v1",
                "image_model": "openai/gpt-image-1",
                "edit_model": "openai/gpt-image-1-edit",
                "svg_model": "openai/gpt-4o-mini"
            },
            "voice": {
                "builtin_local": {
                    "asr": true,
                    "asr_model": "qwen3_asr_0_6b",
                    "tts": true,
                    "tts_model": "qwen3_tts_1_7b",
                    "jev_model": "onejev_1_6_4b"
                },
                "builtin_colab": {
                    "enabled": true,
                    "url": "https://colab-ephemeral.example.com/v1"
                },
                "builtin_models": {
                    "llm_active": "or_llm",
                    "llm_profiles": [
                        {
                            "id": "or_llm",
                            "name": "对话 OpenRouter",
                            "kind": "openai",
                            "url": "https://openrouter.ai/api/v1",
                            "model": "openai/gpt-4o-mini"
                        },
                        {
                            "id": "ignored_local",
                            "name": "非法本地条目",
                            "kind": "local_whisper",
                            "url": "http://127.0.0.1:18091",
                            "model": "qwen3_asr_0_6b"
                        }
                    ],
                    "asr_active": "db_asr",
                    "asr_profiles": [{
                        "id": "db_asr",
                        "name": "豆包流式",
                        "kind": "doubao",
                        "url": "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
                        "model": "volc.bigasr.sauc.duration"
                    }],
                    "tts_active": "lan_clone",
                    "tts_profiles": [{
                        "id": "lan_clone",
                        "name": "N卡自建克隆",
                        "kind": "gpt_sovits",
                        "url": "http://192.168.1.50:9880/tts",
                        "model": "gpt-sovits",
                        "voice": "/srv/voices/speaker.wav",
                        "prompt_text": "  让人类永远保持理智  ",
                        "speed": 1.15
                    }]
                }
            }
        }))
        .unwrap();
        std::fs::write(&settings_file, &original_json).unwrap();

        let db = open_db();
        db.set_secret("draw_ai_api_key", "sk-or-draw-1", 1.0)
            .unwrap();
        db.set_secret("voice.llm.profile.or_llm", "sk-or-llm-1", 1.0)
            .unwrap();
        db.set_secret("voice.asr.profile.db_asr", "998877:doubao-tok", 1.0)
            .unwrap();
        db.set_secret("jev_api_key", "sk-or-jev-1", 1.0).unwrap();
        db.set_secret("voice.colab.main", "sk-colab-never-migrate", 1.0)
            .unwrap();

        let outcome = auto_migrate_legacy_to_registry(&db, tmp.path(), 1_700_000_100_000).unwrap();
        let AutoMigrateOutcome::Migrated {
            registry_revision,
            created_providers,
            bound_slots,
            backup_created,
        } = outcome
        else {
            panic!("expected Migrated, got {outcome:?}");
        };
        assert_eq!(registry_revision, 1);
        assert!(backup_created);
        assert_eq!(created_providers, 5);
        assert!(bound_slots.contains(&DrawImage));
        assert!(bound_slots.contains(&DrawText));
        assert!(bound_slots.contains(&VoiceLlm));
        assert!(bound_slots.contains(&VoiceAsr));
        assert!(bound_slots.contains(&VoiceTts));
        assert!(bound_slots.contains(&LaserFeedback));
        assert!(bound_slots.contains(&VoiceJev));

        // 核对原子备份内容逐字节一致且无残留临时文件
        assert_eq!(
            std::fs::read_to_string(&backup_file).unwrap(),
            original_json
        );
        let leftovers: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "不应残留临时备份文件: {leftovers:?}");

        // 核对账本不含任何 Colab 或 local_* 引擎
        let snap = read_registry_snapshot(&db).unwrap();
        assert_eq!(snap.lifecycle, RegistryLifecycleState::RegistryActive);
        assert!(
            snap.providers
                .iter()
                .all(|p| !p.record.base_url.contains("colab-ephemeral")
                    && !p.record.base_url.contains("18091")),
            "Colab 与 local_* 绝不得进入云端账本"
        );
        assert!(snap.providers.iter().any(|p| p.record.protocol == DoubaoWs));
        assert!(
            snap.providers
                .iter()
                .any(|p| p.record.protocol == GptSovits)
        );
        assert!(
            snap.providers
                .iter()
                .any(|p| p.record.protocol == OpenRouter)
        );

        // 核对 voice_tts 精确携带归一化后的 prompt_text / voice / speed，且出站解析通过
        let SlotResolution::UseRegistry(tts_resolved) =
            resolve_slot_for_outbound(&db, VoiceTts, &[], |p, m, _| {
                resolve_slot_effective_url(VoiceTts, p.protocol, &p.base_url, m)
                    .map_err(ProviderRegistryError::InvalidInput)
            })
            .unwrap()
        else {
            panic!("voice_tts 应已绑定至账本");
        };
        assert_eq!(tts_resolved.outbound.protocol, GptSovits);
        assert_eq!(
            tts_resolved.outbound.effective_url,
            "http://192.168.1.50:9880/tts"
        );
        assert_eq!(
            tts_resolved.extras.voice.as_deref(),
            Some("/srv/voices/speaker.wav")
        );
        assert_eq!(
            tts_resolved.extras.prompt_text.as_deref(),
            Some("让人类永远保持理智")
        );
        assert_eq!(tts_resolved.extras.speed, Some(1.15));

        // 核对 voice_asr 豆包单框 APPID:Token 解析通过
        let SlotResolution::UseRegistry(asr_resolved) =
            resolve_slot_for_outbound(&db, VoiceAsr, &[], |p, m, _| {
                resolve_slot_effective_url(VoiceAsr, p.protocol, &p.base_url, m)
                    .map_err(ProviderRegistryError::InvalidInput)
            })
            .unwrap()
        else {
            panic!("voice_asr 应已绑定至账本");
        };
        assert_eq!(asr_resolved.outbound.protocol, DoubaoWs);
        assert_eq!(asr_resolved.outbound.api_key(), Some("998877:doubao-tok"));

        // 二次调用 O(1) 幂等跳过，不改库也不动备份
        let second = auto_migrate_legacy_to_registry(&db, tmp.path(), 1_700_000_200_000).unwrap();
        assert_eq!(
            second,
            AutoMigrateOutcome::SkippedAlreadyInitialized {
                lifecycle: RegistryLifecycleState::RegistryActive,
                registry_revision: 1,
            }
        );
    }

    // 2) 免密 Edge TTS 迁移（不泄 voice.tts.main）+ 已有原始备份绝不覆盖
    {
        let tmp = tempfile::tempdir().unwrap();
        let settings_file = tmp.path().join("settings.json");
        let backup_file = tmp.path().join(LEGACY_SETTINGS_BACKUP_FILE_NAME);
        std::fs::write(&backup_file, r#"{"sentinel":"original-backup-must-stay"}"#).unwrap();
        std::fs::write(
            &settings_file,
            serde_json::to_string(&json!({
                "voice": {
                    "builtin_models": {
                        "tts_active": "e1",
                        "tts_profiles": [{
                            "id": "e1",
                            "name": "免费 Edge",
                            "kind": "edge",
                            "url": "",
                            "model": "",
                            "voice": "zh-CN-XiaoxiaoNeural",
                            "speed": 1.0
                        }]
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let db = open_db();
        db.set_secret("voice.tts.main", "sk-unrelated-old-key", 1.0)
            .unwrap();

        let outcome = auto_migrate_legacy_to_registry(&db, tmp.path(), 2_000).unwrap();
        assert_eq!(
            outcome,
            AutoMigrateOutcome::Migrated {
                registry_revision: 1,
                created_providers: 1,
                bound_slots: vec![VoiceTts],
                backup_created: false,
            }
        );
        assert_eq!(
            std::fs::read_to_string(&backup_file).unwrap(),
            r#"{"sentinel":"original-backup-must-stay"}"#,
            "绝不能覆盖已存在的原始备份文件"
        );
        let SlotResolution::UseRegistry(edge_res) =
            resolve_slot_for_outbound(&db, VoiceTts, &[], |p, m, _| {
                resolve_slot_effective_url(VoiceTts, p.protocol, &p.base_url, m)
                    .map_err(ProviderRegistryError::InvalidInput)
            })
            .unwrap()
        else {
            panic!("expected EdgeTts RegistryRef");
        };
        assert_eq!(edge_res.outbound.protocol, EdgeTts);
        assert_eq!(edge_res.outbound.api_key(), None);
        assert_eq!(
            edge_res.extras.voice.as_deref(),
            Some("zh-CN-XiaoxiaoNeural")
        );
    }

    // 3) 仅本地引擎（builtin_local）+ Colab（或无配置）→ SkippedNoLegacyConfig，不建备份、不改库
    {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("settings.json"),
            serde_json::to_string(&json!({
                "voice": {
                    "builtin_local": {
                        "asr": true,
                        "asr_model": "qwen3_asr_0_6b",
                        "tts": true,
                        "tts_model": "qwen3_tts_1_7b",
                        "managed_indextts": true,
                        "jev_model": "onejev_1_6_4b"
                    },
                    "builtin_colab": {
                        "enabled": true,
                        "url": "https://colab.example.com/v1"
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let db = open_db();
        assert_eq!(
            auto_migrate_legacy_to_registry(&db, tmp.path(), 3_000).unwrap(),
            AutoMigrateOutcome::SkippedNoLegacyConfig
        );
        assert_eq!(
            evaluate_registry_lifecycle(&db).unwrap().lifecycle,
            RegistryLifecycleState::Uninitialized
        );
        assert!(!tmp.path().join(LEGACY_SETTINGS_BACKUP_FILE_NAME).exists());
    }

    // 4) 已初始化（含全部槽位为 Unbound 的 RegistryActive）与 CorruptedOrInconsistent 均跳过 / fail-closed，绝不创建备份
    {
        let tmp = tempfile::tempdir().unwrap();
        let db_active_unbound = open_db();
        let _ = create_sample_dashscope(
            &db_active_unbound,
            0,
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            "sk-active-unbound",
        );
        assert_eq!(
            auto_migrate_legacy_to_registry(&db_active_unbound, tmp.path(), 4_000).unwrap(),
            AutoMigrateOutcome::SkippedAlreadyInitialized {
                lifecycle: RegistryLifecycleState::RegistryActive,
                registry_revision: 1,
            }
        );

        let db_corrupt = open_db();
        db_corrupt
            .set_secret("ai.provider.prov_orphan.api_key", "sk-orphan", 1.0)
            .unwrap();
        assert_eq!(
            auto_migrate_legacy_to_registry(&db_corrupt, tmp.path(), 4_100)
                .unwrap_err()
                .error_code(),
            "registry_corrupted_or_inconsistent"
        );
    }

    // 5) 备份创建失败（例如备份目标被目录占据）：立即中止迁移，保持 Uninitialized，绝不改库
    {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("settings.json"),
            serde_json::to_string(&json!({
                "draw_ai": {
                    "enabled": true,
                    "provider": "openrouter",
                    "base_url": "https://openrouter.ai/api/v1",
                    "image_model": "openai/gpt-image-1"
                }
            }))
            .unwrap(),
        )
        .unwrap();
        // 用同名目录阻塞 settings.json.pre-registry-bak 创建
        std::fs::create_dir(tmp.path().join(LEGACY_SETTINGS_BACKUP_FILE_NAME)).unwrap();

        let db = open_db();
        db.set_secret("draw_ai_api_key", "tok-secret-must-not-appear-in-err", 1.0)
            .unwrap();
        let err = auto_migrate_legacy_to_registry(&db, tmp.path(), 5_000).unwrap_err();
        assert_eq!(err.error_code(), "migration_backup_failed");
        let msg = err.user_message();
        assert!(!msg.contains("tok-secret-must-not-appear-in-err"));
        assert!(!msg.contains(&tmp.path().display().to_string()));
        assert_eq!(
            evaluate_registry_lifecycle(&db).unwrap().lifecycle,
            RegistryLifecycleState::Uninitialized
        );
        assert_eq!(
            resolve_slot_for_outbound(&db, DrawImage, &[], |_, _, _| unreachable!()).unwrap(),
            SlotResolution::Unbound
        );
    }

    // 6) SQLite 事务内最后写入失败：整笔回滚，0 供应商、0 槽位、0 账本密钥，保持 Uninitialized
    {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("settings.json"),
            serde_json::to_string(&json!({
                "draw_ai": {
                    "enabled": true,
                    "provider": "openrouter",
                    "base_url": "https://openrouter.ai/api/v1",
                    "image_model": "openai/gpt-image-1",
                    "svg_model": "openai/gpt-4o-mini"
                },
                "voice": {
                    "builtin_models": {
                        "tts_active": "e1",
                        "tts_profiles": [{
                            "id": "e1",
                            "kind": "edge",
                            "url": "",
                            "model": "edge-tts",
                            "voice": "zh-CN-XiaoxiaoNeural"
                        }]
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let db = open_db();
        db.set_secret("draw_ai_api_key", "sk-rollback-draw", 1.0)
            .unwrap();
        assert_last_write_rolled_back(
            &db,
            "UPDATE ON ai_slots WHEN NEW.slot_kind = 'voice_tts'",
            || auto_migrate_legacy_to_registry(&db, tmp.path(), 6_000),
        );
        assert_eq!(
            evaluate_registry_lifecycle(&db).unwrap().lifecycle,
            RegistryLifecycleState::Uninitialized
        );
        assert!(tmp.path().join(LEGACY_SETTINGS_BACKUP_FILE_NAME).exists());
    }

    // 7) D7b：draw_ai.enabled 缺省或为 false 时仍创建供应商，但不绑定 draw_image / draw_text 槽
    for (case_label, draw_ai_json) in [
        (
            "explicit_false",
            json!({
                "enabled": false,
                "provider": "openrouter",
                "base_url": "https://openrouter.ai/api/v1",
                "image_model": "openai/gpt-image-1",
                "svg_model": "openai/gpt-4o-mini"
            }),
        ),
        (
            "omitted_enabled",
            json!({
                "provider": "openrouter",
                "base_url": "https://openrouter.ai/api/v1",
                "image_model": "openai/gpt-image-1",
                "svg_model": "openai/gpt-4o-mini"
            }),
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("settings.json"),
            serde_json::to_string(&json!({ "draw_ai": draw_ai_json })).unwrap(),
        )
        .unwrap();
        let db = open_db();
        db.set_secret("draw_ai_api_key", "sk-or-disabled-draw", 1.0)
            .unwrap();
        let outcome = auto_migrate_legacy_to_registry(&db, tmp.path(), 7_000).unwrap();
        assert_eq!(
            outcome,
            AutoMigrateOutcome::Migrated {
                registry_revision: 1,
                created_providers: 1,
                bound_slots: vec![],
                backup_created: true,
            },
            "case={case_label}: draw_ai 未启用时应建供应商但不绑槽"
        );
        let snap = read_registry_snapshot(&db).unwrap();
        assert_eq!(snap.lifecycle, RegistryLifecycleState::RegistryActive);
        assert_eq!(snap.providers.len(), 1);
        assert!(snap.providers[0].has_key);
        assert_eq!(
            snap.slots.get(DrawImage.as_str()),
            Some(&SlotBinding::Unbound {})
        );
        assert_eq!(
            snap.slots.get(DrawText.as_str()),
            Some(&SlotBinding::Unbound {})
        );
    }
}

#[test]
fn compute_key_hint_enforces_prefix_whitelist_half_length_cap_and_doubao_appid_redaction() {
    use ProviderProtocolFamily::*;

    // 1) 空串或纯空白返回 None
    assert_eq!(compute_key_hint(OpenRouter, ""), None);
    assert_eq!(compute_key_hint(OpenRouter, "   \t\r\n "), None);
    assert_eq!(compute_key_hint(DoubaoWs, "  "), None);

    // 2) 豆包旧格式 APPID:Token：左侧非空纯 ASCII 数字时绝不暴露 APPID
    let doubao_long = compute_key_hint(DoubaoWs, "12345678:abcdefgh").unwrap();
    assert_eq!(doubao_long, "••••efgh");
    assert!(!doubao_long.contains("1234"));
    assert_eq!(
        compute_key_hint(DoubaoWs, "  99887766:legacy-access-token-xyz9  ").as_deref(),
        Some("••••xyz9")
    );
    // 右侧 token < 8 字符时退化为纯掩码 ••••
    assert_eq!(
        compute_key_hint(DoubaoWs, "12345678:abcdefg").as_deref(),
        Some("••••")
    );
    assert_eq!(
        compute_key_hint(DoubaoWs, "12345678:").as_deref(),
        Some("••••")
    );
    // 豆包新版纯 API Key（无数字 APPID: 前缀）走常规规则
    assert_eq!(
        compute_key_hint(DoubaoWs, "volc-plain-api-key-9f2c").as_deref(),
        Some("volc••••9f2c")
    );
    // 非豆包协议遇到数字加冒号按常规协议处理
    assert_eq!(
        compute_key_hint(OpenAiCompat, "12345678:abcdefgh123456").as_deref(),
        Some("1234••••3456")
    );

    // 3) 短密钥（len < 12）一律返回 ••••，绝不露头尾
    for short in [
        "a",
        "sk-1234",
        "sk-or-12345", // 11 chars
        "AIza1234567", // 11 chars
        "12345678901", // 11 chars
    ] {
        assert_eq!(
            compute_key_hint(OpenRouter, short).as_deref(),
            Some("••••"),
            "short={short}"
        );
    }

    // 4) 前缀白名单最长匹配（最长 <= 6 字符）与未命中默认前 4 字符
    assert_eq!(
        compute_key_hint(OpenRouter, "sk-or-v1-abcdef1234569f2c").as_deref(),
        Some("sk-or-••••9f2c")
    );
    assert_eq!(
        compute_key_hint(DashScope, concat!("sk-sp-", "plan-secret-123456abcd")).as_deref(),
        Some("sk-sp-••••abcd")
    );
    assert_eq!(
        compute_key_hint(OpenAiCompat, concat!("sk-proj-", "project-secret-1234xy78")).as_deref(),
        Some("sk-pro••••xy78")
    );
    assert_eq!(
        compute_key_hint(OpenAiCompat, "gsk_groq_secret_key_8899").as_deref(),
        Some("gsk_••••8899")
    );
    assert_eq!(
        compute_key_hint(OpenAiCompat, "xai-grok-secret-key-7766").as_deref(),
        Some("xai-••••7766")
    );
    assert_eq!(
        compute_key_hint(GeminiNative, "AIzaSyDemoSecretKey123456").as_deref(),
        Some("AIza••••3456")
    );
    assert_eq!(
        compute_key_hint(TypeSafe, "ts-systemone-secret-4321").as_deref(),
        Some("ts-••••4321")
    );
    assert_eq!(
        compute_key_hint(DashScope, "sk-ab1234567890cd9f2c").as_deref(),
        Some("sk-••••9f2c")
    );
    assert_eq!(
        compute_key_hint(LocalGateway, "customtoken_12345678_tail").as_deref(),
        Some("cust••••tail")
    );

    // 5) 强制半长约束 head_len + 4 <= len / 2 边界（超半长退化只露 ••••<tail4>）
    // head_len = 3 ("sk-"): len=12,13 -> 3+4=7 > 6 退化；len=14 -> 3+4=7 <= 7 露头尾
    assert_eq!(
        compute_key_hint(OpenAiCompat, "sk-123456789").as_deref(),
        Some("••••6789")
    );
    assert_eq!(
        compute_key_hint(OpenAiCompat, "sk-1234567890").as_deref(),
        Some("••••7890")
    );
    assert_eq!(
        compute_key_hint(OpenAiCompat, "sk-1234567890a").as_deref(),
        Some("sk-••••890a")
    );
    // head_len = 4 ("AIza"): len=15 -> 4+4=8 > 7 退化；len=16 -> 4+4=8 <= 8 露头尾
    assert_eq!(
        compute_key_hint(GeminiNative, "AIza1234567890a").as_deref(),
        Some("••••890a")
    );
    assert_eq!(
        compute_key_hint(GeminiNative, "AIza1234567890ab").as_deref(),
        Some("AIza••••90ab")
    );
    // head_len = 6 ("sk-or-"): len=19 -> 6+4=10 > 9 退化；len=20 -> 6+4=10 <= 10 露头尾
    assert_eq!(
        compute_key_hint(OpenRouter, "sk-or-1234567890abc").as_deref(),
        Some("••••0abc")
    );
    assert_eq!(
        compute_key_hint(OpenRouter, "sk-or-1234567890abcd").as_deref(),
        Some("sk-or-••••abcd")
    );

    // 6) 多字节 UTF-8 字符零越界 panic 且遵守半长规则
    assert_eq!(
        compute_key_hint(OpenAiCompat, "密钥前缀一二三四五六七八九十甲乙").as_deref(),
        Some("密钥前缀••••九十甲乙")
    );
}

#[test]
fn provider_view_key_hint_lifecycle_crud_rotate_clear_merge_and_fail_closed() {
    let db = open_db();
    let raw_or_key = concat!("sk-or-", "v1-middle-secret-payload-9f2c");
    let rotated_or_key = concat!("sk-or-", "v1-rotated-secret-payload-7b1e");
    let doubao_key = "88776655:doubao-secret-tok-4433";
    let short_local_key = "short-key99"; // 11 chars -> ••••

    // 1) create_provider：长密钥、豆包旧格式、短密钥、免密无密钥
    let or_created = create_provider(
        &db,
        CreateProviderInput {
            name: "OpenRouter 主号".into(),
            protocol: ProviderProtocolFamily::OpenRouter,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://openrouter.ai/api/v1".into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some(raw_or_key.into()),
            expected_registry_revision: 0,
        },
        1_000,
    )
    .unwrap();
    let or_id = or_created.data.record.id.clone();
    assert!(or_created.data.has_key);
    assert_eq!(or_created.data.key_hint.as_deref(), Some("sk-or-••••9f2c"));
    let or_json = serde_json::to_string(&or_created).unwrap();
    assert!(!or_json.contains(raw_or_key));
    assert!(!or_json.contains("middle-secret"));

    let db_created = create_provider(
        &db,
        CreateProviderInput {
            name: "豆包语音".into(),
            protocol: ProviderProtocolFamily::DoubaoWs,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async".into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some(doubao_key.into()),
            expected_registry_revision: or_created.registry_revision,
        },
        2_000,
    )
    .unwrap();
    assert!(db_created.data.has_key);
    assert_eq!(db_created.data.key_hint.as_deref(), Some("••••4433"));
    assert!(
        !serde_json::to_string(&db_created)
            .unwrap()
            .contains("88776655"),
        "豆包旧格式 APPID 绝不可出现在序列化视图中"
    );

    let gw_created = create_provider(
        &db,
        CreateProviderInput {
            name: "本机网关".into(),
            protocol: ProviderProtocolFamily::LocalGateway,
            vendor_id: None,
            region_id: None,
            gateway_preset: Some(LocalGatewayPreset::Ollama),
            enabled: true,
            base_url: "http://127.0.0.1:11434/v1".into(),
            key_requirement: KeyRequirement::Optional,
            api_key: Some(short_local_key.into()),
            expected_registry_revision: db_created.registry_revision,
        },
        3_000,
    )
    .unwrap();
    let gw_id = gw_created.data.record.id.clone();
    assert!(gw_created.data.has_key);
    assert_eq!(gw_created.data.key_hint.as_deref(), Some("••••"));

    let edge_created = create_provider(
        &db,
        CreateProviderInput {
            name: "Edge 免密".into(),
            protocol: ProviderProtocolFamily::EdgeTts,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1"
                .into(),
            key_requirement: KeyRequirement::Optional,
            api_key: None,
            expected_registry_revision: gw_created.registry_revision,
        },
        4_000,
    )
    .unwrap();
    assert!(!edge_created.data.has_key);
    assert_eq!(edge_created.data.key_hint, None);
    let edge_val = serde_json::to_value(&edge_created.data).unwrap();
    assert!(
        edge_val.get("key_hint").is_none(),
        "无密钥时序列化 JSON 必须省略 key_hint: {edge_val}"
    );

    // 2) update_provider：Keep 保留 key_hint、Set 轮换更新 key_hint、Clear 清空后为 None 并省略序列化字段
    let kept = update_provider(
        &db,
        &or_id,
        UpdateProviderInput {
            name: "OpenRouter 主号改名".into(),
            protocol: ProviderProtocolFamily::OpenRouter,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://openrouter.ai/api/v1".into(),
            key_requirement: KeyRequirement::Required,
            key_action: KeyAction::Keep {},
            expected_registry_revision: edge_created.registry_revision,
        },
        5_000,
    )
    .unwrap();
    assert!(kept.data.has_key);
    assert_eq!(kept.data.key_hint.as_deref(), Some("sk-or-••••9f2c"));

    let rotated = update_provider(
        &db,
        &or_id,
        UpdateProviderInput {
            name: "OpenRouter 主号改名".into(),
            protocol: ProviderProtocolFamily::OpenRouter,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://openrouter.ai/api/v1".into(),
            key_requirement: KeyRequirement::Required,
            key_action: KeyAction::Set {
                value: rotated_or_key.into(),
            },
            expected_registry_revision: kept.registry_revision,
        },
        6_000,
    )
    .unwrap();
    assert!(rotated.data.has_key);
    assert_eq!(rotated.data.key_hint.as_deref(), Some("sk-or-••••7b1e"));
    let rotated_str = serde_json::to_string(&rotated).unwrap();
    assert!(!rotated_str.contains(rotated_or_key));
    assert!(!rotated_str.contains("9f2c"));

    let cleared = update_provider(
        &db,
        &gw_id,
        UpdateProviderInput {
            name: "本机网关".into(),
            protocol: ProviderProtocolFamily::LocalGateway,
            vendor_id: None,
            region_id: None,
            gateway_preset: Some(LocalGatewayPreset::Ollama),
            enabled: true,
            base_url: "http://127.0.0.1:11434/v1".into(),
            key_requirement: KeyRequirement::Optional,
            key_action: KeyAction::Clear {},
            expected_registry_revision: rotated.registry_revision,
        },
        7_000,
    )
    .unwrap();
    assert!(!cleared.data.has_key);
    assert_eq!(cleared.data.key_hint, None);
    assert!(
        serde_json::to_value(&cleared.data)
            .unwrap()
            .get("key_hint")
            .is_none()
    );

    // 3) upsert_provider_model / delete_provider_model / merge_provider_models 后 key_hint 保持一致
    let upserted = upsert_provider_model(
        &db,
        &or_id,
        "openai/gpt-4o-mini",
        UpsertProviderModelInput {
            display_name: Some("GPT-4o mini".into()),
            capability_overrides: Some(vec![ModelCapability::Chat]),
            expected_registry_revision: cleared.registry_revision,
        },
        8_000,
    )
    .unwrap();
    let deleted_model = delete_provider_model(
        &db,
        &or_id,
        "openai/gpt-4o-mini",
        upserted.registry_revision,
        9_000,
    )
    .unwrap();
    assert_eq!(deleted_model.data, "openai/gpt-4o-mini");

    let or_record = read_provider_record(&db, &or_id).unwrap().unwrap();
    let merged = merge_provider_models(
        &db,
        &or_id,
        &or_record.binding_scope,
        or_record.key_revision,
        &[ProviderModelEntry {
            id: "anthropic/claude-sonnet-4".into(),
            display_name: Some("Claude Sonnet 4".into()),
            source: ProviderModelSource::Upstream,
            detected_capabilities: vec![ModelCapability::Chat],
            supported_endpoints: Vec::new(),
            provenance: CapabilityProvenance::UpstreamMetadata,
            capability_overrides: None,
        }],
        false,
        10_000,
    )
    .unwrap();
    assert!(merged.data.has_key);
    assert_eq!(merged.data.key_hint.as_deref(), Some("sk-or-••••7b1e"));

    let snap = read_registry_snapshot(&db).unwrap();
    let snap_json = serde_json::to_string(&snap).unwrap();
    assert!(!snap_json.contains(raw_or_key));
    assert!(!snap_json.contains(rotated_or_key));
    assert!(!snap_json.contains(doubao_key));
    assert!(!snap_json.contains("88776655"));
    assert!(!snap_json.contains(short_local_key));

    let snap_or = snap
        .providers
        .iter()
        .find(|p| p.record.id == or_id)
        .unwrap();
    assert_eq!(snap_or.key_hint.as_deref(), Some("sk-or-••••7b1e"));
    let snap_gw = snap
        .providers
        .iter()
        .find(|p| p.record.id == gw_id)
        .unwrap();
    assert!(!snap_gw.has_key);
    assert_eq!(snap_gw.key_hint, None);

    // 4) app_secrets 损坏或不可读时按既有 fail-closed 向上报错，绝不吞错伪造 key_hint: None
    db.test_execute_batch("DROP TABLE app_secrets;").unwrap();
    let err = read_registry_snapshot(&db).unwrap_err();
    assert_eq!(err.error_code(), "registry_corrupted_or_inconsistent");
}

#[test]
fn public_model_catalog_overlay_preserves_sqlite_bytes_and_respects_overrides_endpoints_and_sync_hook()
 {
    use laser_runtime::provider_registry::{
        RegistrySnapshot, active_public_model_catalog, set_synced_public_model_catalog,
    };
    use moss_ai_protocol::capability::ModelEndpointKind;
    use moss_ai_protocol::model_catalog::{
        CatalogModelRecord, ModelViewProvenance, PublicModelCatalog, PublicModelCatalogSnapshot,
        builtin_public_model_catalog,
    };

    let _catalog_test_guard = SYNCED_CATALOG_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    struct ResetSyncedCatalogGuard;
    impl Drop for ResetSyncedCatalogGuard {
        fn drop(&mut self) {
            set_synced_public_model_catalog(None);
        }
    }
    let _reset_guard = ResetSyncedCatalogGuard;
    set_synced_public_model_catalog(None);

    let db = open_db();
    let (ds_id, rev1) = create_sample_dashscope(
        &db,
        0,
        "https://dashscope.aliyuncs.com/compatible-mode/v1",
        "sk-ds-1",
    );
    let compat_created = create_provider(
        &db,
        CreateProviderInput {
            name: "聚合 OpenAI 兼容网关".into(),
            protocol: ProviderProtocolFamily::OpenAiCompat,
            vendor_id: None,
            region_id: None,
            gateway_preset: None,
            enabled: true,
            base_url: "https://relay.example.com/v1".into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some("sk-compat-1".into()),
            expected_registry_revision: rev1,
        },
        1_700_000_001_000,
    )
    .unwrap();
    let compat_id = compat_created.data.record.id.clone();

    // ① 直接向 SQLite 写入无能力 Unknown 的原始 ProviderModelEntry JSON（含显式端点条目校验零篡改）
    let raw_ds_entries = vec![
        ProviderModelEntry {
            id: "qwen-vl-max".into(),
            display_name: None,
            source: ProviderModelSource::Upstream,
            detected_capabilities: Vec::new(),
            supported_endpoints: Vec::new(),
            provenance: CapabilityProvenance::Unknown,
            capability_overrides: None,
        },
        ProviderModelEntry {
            id: "qwen3.5-plus".into(),
            display_name: None,
            source: ProviderModelSource::Upstream,
            detected_capabilities: Vec::new(),
            supported_endpoints: vec![ModelEndpointKind::ChatCompletions],
            provenance: CapabilityProvenance::Unknown,
            capability_overrides: None,
        },
    ];
    let raw_compat_entries = vec![
        ProviderModelEntry {
            id: "kimi-k2.5".into(),
            display_name: None,
            source: ProviderModelSource::Upstream,
            detected_capabilities: Vec::new(),
            supported_endpoints: vec![ModelEndpointKind::ChatCompletions],
            provenance: CapabilityProvenance::Unknown,
            capability_overrides: None,
        },
        ProviderModelEntry {
            id: "deepseek-v4".into(),
            display_name: None,
            source: ProviderModelSource::Upstream,
            detected_capabilities: Vec::new(),
            supported_endpoints: Vec::new(),
            provenance: CapabilityProvenance::Unknown,
            capability_overrides: None,
        },
        ProviderModelEntry {
            id: "glm-5".into(),
            display_name: None,
            source: ProviderModelSource::Upstream,
            detected_capabilities: Vec::new(),
            supported_endpoints: Vec::new(),
            provenance: CapabilityProvenance::Unknown,
            capability_overrides: None,
        },
        ProviderModelEntry {
            id: "minimax-m4".into(),
            display_name: None,
            source: ProviderModelSource::Upstream,
            detected_capabilities: Vec::new(),
            supported_endpoints: Vec::new(),
            provenance: CapabilityProvenance::Unknown,
            capability_overrides: None,
        },
    ];
    let ds_models_json_before = serde_json::to_string(&raw_ds_entries).unwrap();
    let compat_models_json_before = serde_json::to_string(&raw_compat_entries).unwrap();
    assert!(!ds_models_json_before.contains("public_catalog"));
    assert!(!compat_models_json_before.contains("public_catalog"));

    db.test_connection()
        .execute(
            "UPDATE ai_providers SET models_json = ?2 WHERE id = ?1",
            rusqlite::params![ds_id, ds_models_json_before],
        )
        .unwrap();
    db.test_connection()
        .execute(
            "UPDATE ai_providers SET models_json = ?2 WHERE id = ?1",
            rusqlite::params![compat_id, compat_models_json_before],
        )
        .unwrap();

    let query_models_json = |pid: &str| -> String {
        db.test_connection()
            .query_row(
                "SELECT models_json FROM ai_providers WHERE id = ?1",
                [pid],
                |r| r.get(0),
            )
            .unwrap()
    };

    // 读取快照：验证内置目录元信息、模型能力叠加与 JSON 无重复字段往返
    let snap = read_registry_snapshot(&db).unwrap();
    let builtin = builtin_public_model_catalog();
    assert_eq!(snap.model_catalog_meta, builtin.meta());
    assert_eq!(snap.model_catalog_meta.source, "models.dev");
    assert!(!snap.model_catalog_meta.is_synced);
    assert!(snap.model_catalog_meta.model_count >= 200);

    let snap_encoded = serde_json::to_string(&snap).unwrap();
    let snap_decoded: RegistrySnapshot =
        serde_json::from_str(&snap_encoded).expect("RegistrySnapshot 序列化不得产生重复 models 键");
    assert_eq!(snap_decoded, snap);

    let ds_view = snap
        .providers
        .iter()
        .find(|p| p.record.id == ds_id)
        .unwrap();
    let qwen_vl_max = ds_view
        .models
        .iter()
        .find(|m| m.id == "qwen-vl-max")
        .unwrap();
    assert!(matches!(
        qwen_vl_max.provenance,
        ModelViewProvenance::PublicCatalog | ModelViewProvenance::HeuristicRule
    ));
    assert!(
        qwen_vl_max
            .detected_capabilities
            .contains(&ModelCapability::Vision)
    );
    assert!(
        qwen_vl_max
            .detected_capabilities
            .contains(&ModelCapability::Chat)
    );
    assert_eq!(qwen_vl_max.maker.as_deref(), Some("Qwen"));
    assert!(qwen_vl_max.supported_endpoints.is_empty());

    let qwen35 = ds_view
        .models
        .iter()
        .find(|m| m.id == "qwen3.5-plus")
        .unwrap();
    assert_eq!(qwen35.provenance, ModelViewProvenance::PublicCatalog);
    assert!(
        qwen35
            .detected_capabilities
            .contains(&ModelCapability::Vision)
    );
    assert!(
        qwen35
            .detected_capabilities
            .contains(&ModelCapability::ToolUse)
    );
    assert_eq!(qwen35.maker.as_deref(), Some("Qwen"));
    assert!(qwen35.family.is_some());
    assert!(qwen35.release_date.is_some());
    // ③ supported_endpoints 绝不被公开目录篡改
    assert_eq!(
        qwen35.supported_endpoints,
        vec![ModelEndpointKind::ChatCompletions]
    );

    let compat_view = snap
        .providers
        .iter()
        .find(|p| p.record.id == compat_id)
        .unwrap();

    let kimi = compat_view
        .models
        .iter()
        .find(|m| m.id == "kimi-k2.5")
        .unwrap();
    assert_eq!(kimi.provenance, ModelViewProvenance::PublicCatalog);
    assert!(
        kimi.detected_capabilities
            .contains(&ModelCapability::Vision)
    );
    assert_eq!(kimi.maker.as_deref(), Some("Kimi"));
    assert!(kimi.family.is_some());
    assert!(kimi.release_date.is_some());
    assert_eq!(
        kimi.supported_endpoints,
        vec![ModelEndpointKind::ChatCompletions]
    );

    let dsv4 = compat_view
        .models
        .iter()
        .find(|m| m.id == "deepseek-v4")
        .unwrap();
    assert!(matches!(
        dsv4.provenance,
        ModelViewProvenance::PublicCatalog | ModelViewProvenance::HeuristicRule
    ));
    assert!(dsv4.detected_capabilities.contains(&ModelCapability::Chat));
    assert_eq!(dsv4.maker.as_deref(), Some("DeepSeek"));
    assert!(dsv4.supported_endpoints.is_empty());

    let glm5 = compat_view.models.iter().find(|m| m.id == "glm-5").unwrap();
    assert_eq!(glm5.provenance, ModelViewProvenance::PublicCatalog);
    assert!(glm5.detected_capabilities.contains(&ModelCapability::Chat));
    assert!(
        glm5.detected_capabilities
            .contains(&ModelCapability::ToolUse)
    );
    assert_eq!(glm5.maker.as_deref(), Some("智谱"));
    assert!(glm5.family.is_some());
    assert!(glm5.release_date.is_some());
    assert!(glm5.supported_endpoints.is_empty());

    let mm4 = compat_view
        .models
        .iter()
        .find(|m| m.id == "minimax-m4")
        .unwrap();
    assert_eq!(mm4.provenance, ModelViewProvenance::PublicCatalog);
    assert!(mm4.detected_capabilities.contains(&ModelCapability::Vision));
    assert_eq!(mm4.maker.as_deref(), Some("MiniMax"));
    assert!(mm4.family.is_some());
    assert!(mm4.release_date.is_some());
    assert!(mm4.supported_endpoints.is_empty());

    // 铁证：读取快照（及 update_provider）后 SQLite ai_providers.models_json 逐字节未变！
    assert_eq!(query_models_json(&ds_id), ds_models_json_before);
    assert_eq!(query_models_json(&compat_id), compat_models_json_before);

    let upd_ds = update_provider(
        &db,
        &ds_id,
        UpdateProviderInput {
            name: "百炼主账号（改名）".into(),
            protocol: ProviderProtocolFamily::DashScope,
            vendor_id: Some("dashscope".into()),
            region_id: Some("cn_beijing".into()),
            gateway_preset: None,
            enabled: true,
            base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
            key_requirement: KeyRequirement::Required,
            key_action: KeyAction::Keep {},
            expected_registry_revision: snap.registry_revision,
        },
        1_700_000_002_000,
    )
    .unwrap();
    assert_eq!(
        upd_ds
            .data
            .models
            .iter()
            .find(|m| m.id == "qwen3.5-plus")
            .unwrap()
            .provenance,
        ModelViewProvenance::PublicCatalog
    );
    assert_eq!(
        query_models_json(&ds_id),
        ds_models_json_before,
        "update_provider 绝不能把叠加后的视图回写进 SQLite models_json"
    );

    // ② 用户手工设置 capability_overrides 时始终最高优先，且 SQLite 仍只存合法 ProviderModelEntry
    let ov_res = upsert_provider_model(
        &db,
        &compat_id,
        "kimi-k2.5",
        UpsertProviderModelInput {
            display_name: Some("手改纯文本 Kimi".into()),
            capability_overrides: Some(vec![ModelCapability::Chat]),
            expected_registry_revision: upd_ds.registry_revision,
        },
        1_700_000_003_000,
    )
    .unwrap();
    assert_eq!(
        ov_res.data.capability_overrides,
        Some(vec![ModelCapability::Chat])
    );
    let snap_after_ov = read_registry_snapshot(&db).unwrap();
    let kimi_ov = snap_after_ov
        .providers
        .iter()
        .find(|p| p.record.id == compat_id)
        .unwrap()
        .models
        .iter()
        .find(|m| m.id == "kimi-k2.5")
        .unwrap();
    assert_eq!(kimi_ov.provenance, ModelViewProvenance::UserOverride);
    assert_eq!(kimi_ov.effective_capabilities(), &[ModelCapability::Chat]);
    assert_eq!(
        kimi_ov.capability_overrides,
        Some(vec![ModelCapability::Chat])
    );
    assert_eq!(kimi_ov.display_name.as_deref(), Some("手改纯文本 Kimi"));
    assert_eq!(
        kimi_ov.supported_endpoints,
        vec![ModelEndpointKind::ChatCompletions]
    );
    let stored_after_ov = query_models_json(&compat_id);
    assert!(!stored_after_ov.contains("public_catalog"));
    assert!(!stored_after_ov.contains("\"maker\""));
    assert!(!stored_after_ov.contains("\"family\""));
    let parsed_entries: Vec<ProviderModelEntry> = serde_json::from_str(&stored_after_ov)
        .expect("models_json 必须始终兼容旧版 ProviderModelEntry");
    assert_eq!(parsed_entries.len(), 4);

    // merge_provider_models 写库路径同样只存原始 ProviderModelEntry，返回视图动态叠加
    let compat_rec = read_provider_record(&db, &compat_id).unwrap().unwrap();
    let merged = merge_provider_models(
        &db,
        &compat_id,
        &compat_rec.binding_scope,
        compat_rec.key_revision,
        &raw_compat_entries,
        false,
        1_700_000_004_000,
    )
    .unwrap();
    assert_eq!(
        merged
            .data
            .models
            .iter()
            .find(|m| m.id == "glm-5")
            .unwrap()
            .provenance,
        ModelViewProvenance::PublicCatalog
    );
    let stored_after_merge = query_models_json(&compat_id);
    assert!(!stored_after_merge.contains("public_catalog"));
    assert!(!stored_after_merge.contains("\"maker\""));
    let _: Vec<ProviderModelEntry> = serde_json::from_str(&stored_after_merge).unwrap();

    // ④ 活跃目录替换钩子：旧日期 / 同日期 / 非法日期均回退较新的内置快照；严格更新日期才生效
    let make_synced = |generated_at: &str| {
        let mut custom_models = BTreeMap::new();
        custom_models.insert(
            "deepseek-v4".to_owned(),
            CatalogModelRecord {
                n: Some("DeepSeek V4 Synced".to_owned()),
                f: Some("deepseek-v4".to_owned()),
                r: Some("2027-01-10".to_owned()),
                c: vec![
                    ModelCapability::Chat,
                    ModelCapability::ToolUse,
                    ModelCapability::Vision,
                ],
                ctx: Some(262_144),
                p: BTreeMap::new(),
            },
        );
        PublicModelCatalog::from_snapshot(
            PublicModelCatalogSnapshot {
                source: "models.dev".to_owned(),
                generated_at: generated_at.to_owned(),
                models: custom_models,
            },
            true,
        )
    };

    for non_newer in ["2020-01-01", builtin.generated_at(), "invalid-date"] {
        set_synced_public_model_catalog(Some(make_synced(non_newer)));
        let active = active_public_model_catalog();
        assert!(
            !active.is_synced(),
            "generated_at={non_newer} 不新于内置快照，必须保留内置快照"
        );
        assert_eq!(active.generated_at(), builtin.generated_at());
    }

    set_synced_public_model_catalog(Some(make_synced("2099-01-01")));
    let active_newer = active_public_model_catalog();
    assert!(active_newer.is_synced());
    assert_eq!(active_newer.generated_at(), "2099-01-01");

    let snap_synced = read_registry_snapshot(&db).unwrap();
    assert!(snap_synced.model_catalog_meta.is_synced);
    assert_eq!(snap_synced.model_catalog_meta.generated_at, "2099-01-01");
    let dsv4_synced = snap_synced
        .providers
        .iter()
        .find(|p| p.record.id == compat_id)
        .unwrap()
        .models
        .iter()
        .find(|m| m.id == "deepseek-v4")
        .unwrap();
    assert_eq!(dsv4_synced.provenance, ModelViewProvenance::PublicCatalog);
    assert!(
        dsv4_synced
            .detected_capabilities
            .contains(&ModelCapability::Vision)
    );
    assert_eq!(dsv4_synced.context_window, Some(262_144));
    assert_eq!(query_models_json(&compat_id), stored_after_merge);

    set_synced_public_model_catalog(None);
    assert!(!active_public_model_catalog().is_synced());
}

#[test]
fn local_gateway_magpie_and_one_api_enrich_coarse_chat_with_vision_while_ollama_remains_authoritative()
 {
    use moss_ai_protocol::capability::{
        ModelEndpointKind, parse_compat_model_entry, parse_ollama_show_capabilities,
    };
    use moss_ai_protocol::model_catalog::ModelViewProvenance;

    let coarse_kimi =
        parse_compat_model_entry(&json!({"id": "kimi-k2.6", "sub_type": "chat"}), false)
            .expect("解析 kimi-k2.6 粗粒度 chat 成功");
    let coarse_qwen35 =
        parse_compat_model_entry(&json!({"id": "qwen3.5-plus", "sub_type": "chat"}), false)
            .expect("解析 qwen3.5-plus 粗粒度 chat 成功");
    for entry in [&coarse_kimi, &coarse_qwen35] {
        assert_eq!(entry.provenance, CapabilityProvenance::UpstreamMetadata);
        assert!(entry.detected_capabilities.contains(&ModelCapability::Chat));
        assert!(
            entry
                .detected_capabilities
                .contains(&ModelCapability::ToolUse),
            "{} 启发式阶段已补 ToolUse（caps.len() > 1）",
            entry.id
        );
        assert!(
            !entry
                .detected_capabilities
                .contains(&ModelCapability::Vision),
            "{} 原始粗粒度条目尚未含 Vision",
            entry.id
        );
    }

    let ollama_show_qwen35 = parse_ollama_show_capabilities(
        "qwen3.5-plus",
        &json!({"capabilities": ["completion", "tools"]}),
    );
    assert_eq!(
        ollama_show_qwen35.provenance,
        CapabilityProvenance::UpstreamMetadata
    );
    assert_eq!(
        ollama_show_qwen35.detected_capabilities,
        vec![ModelCapability::Chat, ModelCapability::ToolUse]
    );

    let db = open_db();
    let magpie = create_provider(
        &db,
        CreateProviderInput {
            name: "本机 Magpie".into(),
            protocol: ProviderProtocolFamily::LocalGateway,
            vendor_id: None,
            region_id: None,
            gateway_preset: Some(LocalGatewayPreset::Magpie),
            enabled: true,
            base_url: "http://127.0.0.1:3425/v1".into(),
            key_requirement: KeyRequirement::Optional,
            api_key: None,
            expected_registry_revision: 0,
        },
        1_700_000_010_000,
    )
    .unwrap();
    let one_api = create_provider(
        &db,
        CreateProviderInput {
            name: "本机 One-API".into(),
            protocol: ProviderProtocolFamily::LocalGateway,
            vendor_id: None,
            region_id: None,
            gateway_preset: Some(LocalGatewayPreset::OneApi),
            enabled: true,
            base_url: "http://127.0.0.1:3000/v1".into(),
            key_requirement: KeyRequirement::Required,
            api_key: Some("sk-one-1".into()),
            expected_registry_revision: magpie.registry_revision,
        },
        1_700_000_011_000,
    )
    .unwrap();
    let ollama = create_provider(
        &db,
        CreateProviderInput {
            name: "本机 Ollama".into(),
            protocol: ProviderProtocolFamily::LocalGateway,
            vendor_id: None,
            region_id: None,
            gateway_preset: Some(LocalGatewayPreset::Ollama),
            enabled: true,
            base_url: "http://127.0.0.1:11434/v1".into(),
            key_requirement: KeyRequirement::Optional,
            api_key: None,
            expected_registry_revision: one_api.registry_revision,
        },
        1_700_000_012_000,
    )
    .unwrap();

    let magpie_id = magpie.data.record.id.clone();
    let one_api_id = one_api.data.record.id.clone();
    let ollama_id = ollama.data.record.id.clone();

    let coarse_pair = [coarse_kimi, coarse_qwen35];
    let magpie_merged = merge_provider_models(
        &db,
        &magpie_id,
        &magpie.data.record.binding_scope,
        magpie.data.record.key_revision,
        &coarse_pair,
        false,
        1_700_000_013_000,
    )
    .unwrap();
    let one_api_merged = merge_provider_models(
        &db,
        &one_api_id,
        &one_api.data.record.binding_scope,
        one_api.data.record.key_revision,
        &coarse_pair,
        false,
        1_700_000_014_000,
    )
    .unwrap();
    let ollama_merged = merge_provider_models(
        &db,
        &ollama_id,
        &ollama.data.record.binding_scope,
        ollama.data.record.key_revision,
        &[ollama_show_qwen35],
        false,
        1_700_000_015_000,
    )
    .unwrap();

    let snap = read_registry_snapshot(&db).unwrap();
    for (label, view) in [
        ("magpie_merge", &magpie_merged.data),
        ("one_api_merge", &one_api_merged.data),
        (
            "magpie_snap",
            snap.providers
                .iter()
                .find(|p| p.record.id == magpie_id)
                .unwrap(),
        ),
        (
            "one_api_snap",
            snap.providers
                .iter()
                .find(|p| p.record.id == one_api_id)
                .unwrap(),
        ),
    ] {
        for model_id in ["kimi-k2.6", "qwen3.5-plus"] {
            let m = view
                .models
                .iter()
                .find(|item| item.id == model_id)
                .unwrap_or_else(|| panic!("{label} missing {model_id}"));
            assert_eq!(
                m.provenance,
                ModelViewProvenance::PublicCatalog,
                "{label}/{model_id}"
            );
            assert!(
                m.detected_capabilities.contains(&ModelCapability::Vision),
                "{label}/{model_id} 应由公开目录补齐 Vision: {:?}",
                m.detected_capabilities
            );
            assert!(
                m.detected_capabilities.contains(&ModelCapability::ToolUse),
                "{label}/{model_id}"
            );
            assert_eq!(
                m.supported_endpoints,
                vec![ModelEndpointKind::ChatCompletions],
                "{label}/{model_id} 端点不得被篡改"
            );
        }
    }

    for (label, view) in [
        ("ollama_merge", &ollama_merged.data),
        (
            "ollama_snap",
            snap.providers
                .iter()
                .find(|p| p.record.id == ollama_id)
                .unwrap(),
        ),
    ] {
        let m = view
            .models
            .iter()
            .find(|item| item.id == "qwen3.5-plus")
            .unwrap();
        assert_eq!(
            m.provenance,
            ModelViewProvenance::UpstreamMetadata,
            "{label} Ollama /api/show 权威元数据不得被公开目录覆盖"
        );
        assert_eq!(
            m.detected_capabilities,
            vec![ModelCapability::Chat, ModelCapability::ToolUse],
            "{label} Ollama 本地纯文本量化版不得被强加 Vision"
        );
    }

    for pid in [&magpie_id, &one_api_id, &ollama_id] {
        let raw_json: String = db
            .test_connection()
            .query_row(
                "SELECT models_json FROM ai_providers WHERE id = ?1",
                [pid],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!raw_json.contains("public_catalog"));
        assert!(!raw_json.contains("\"vision\""));
    }
}

fn sample_valid_catalog_snapshot(
    generated_at: &str,
    entry_count: usize,
) -> moss_ai_protocol::model_catalog::PublicModelCatalogSnapshot {
    use moss_ai_protocol::model_catalog::{CatalogModelRecord, PublicModelCatalogSnapshot};

    let mut models = BTreeMap::new();
    for idx in 0..entry_count {
        models.insert(
            format!("test-model-{idx:03}"),
            CatalogModelRecord {
                n: Some(format!("Test Model {idx:03}")),
                f: Some("test-model".to_owned()),
                r: Some("2026-12-01".to_owned()),
                c: vec![ModelCapability::Chat, ModelCapability::ToolUse],
                ctx: Some(131_072),
                p: BTreeMap::new(),
            },
        );
    }
    PublicModelCatalogSnapshot {
        source: "models.dev".to_owned(),
        generated_at: generated_at.to_owned(),
        models,
    }
}

#[test]
fn model_catalog_auto_sync_setting_defaults_true_preserves_other_keys_and_fails_safe_on_bad_json() {
    use laser_runtime::provider_registry::{
        read_model_catalog_auto_sync, write_model_catalog_auto_sync,
    };
    use laser_runtime::settings_store;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let settings_file = settings_store::settings_path(root);

    // 1) 无 settings.json → 默认 true
    assert!(read_model_catalog_auto_sync(root));

    // 2) 已有其他设置键但缺 model_catalog_auto_sync → 默认 true
    std::fs::write(
        &settings_file,
        r#"{"voice":{"mode":"builtin","port":9880},"export":{"ask_each_time":true}}"#,
    )
    .unwrap();
    assert!(read_model_catalog_auto_sync(root));

    // 3) 写入 false / true → 原子写盘、完整保留其他键、无残留临时文件
    write_model_catalog_auto_sync(root, false).unwrap();
    assert!(!read_model_catalog_auto_sync(root));
    let map_after_false = settings_store::read_checked(&settings_file).unwrap();
    assert_eq!(map_after_false["model_catalog_auto_sync"], json!(false));
    assert_eq!(map_after_false["voice"]["mode"], json!("builtin"));
    assert_eq!(map_after_false["voice"]["port"], json!(9880));
    assert_eq!(map_after_false["export"]["ask_each_time"], json!(true));

    write_model_catalog_auto_sync(root, true).unwrap();
    assert!(read_model_catalog_auto_sync(root));
    let map_after_true = settings_store::read_checked(&settings_file).unwrap();
    assert_eq!(map_after_true["model_catalog_auto_sync"], json!(true));
    assert_eq!(map_after_true["voice"]["mode"], json!("builtin"));
    assert_eq!(map_after_true["export"]["ask_each_time"], json!(true));

    let entries: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(entries.len(), 1);

    // 4) 显式非布尔值（字符串/数字/对象）→ 安全返回 false，避免坏配置误触发自动联网
    for invalid in [
        r#"{"model_catalog_auto_sync":"yes"}"#,
        r#"{"model_catalog_auto_sync":1}"#,
        r#"{"model_catalog_auto_sync":null}"#,
        r#"{"model_catalog_auto_sync":{}}"#,
    ] {
        std::fs::write(&settings_file, invalid).unwrap();
        assert!(
            !read_model_catalog_auto_sync(root),
            "非布尔配置 {invalid} 必须返回 false"
        );
    }

    // 5) 损坏 JSON → 读取安全返回 false，写入拒绝覆盖损坏原文件
    std::fs::write(&settings_file, "{corrupt-json").unwrap();
    assert!(!read_model_catalog_auto_sync(root));
    let err = write_model_catalog_auto_sync(root, true).unwrap_err();
    assert_eq!(err, settings_store::CORRUPT_SETTINGS_ERROR);
    assert_eq!(
        std::fs::read_to_string(&settings_file).unwrap(),
        "{corrupt-json"
    );
}

#[test]
fn model_catalog_cache_atomic_save_reload_rejects_invalid_and_handles_304_window_and_builtin_precedence()
 {
    use laser_runtime::provider_registry::{
        CachedModelCatalogEnvelope, MODEL_CATALOG_AUTO_SYNC_INTERVAL_MS,
        MODEL_CATALOG_MAX_DOWNLOAD_BYTES, MODEL_CATALOG_MIN_VALID_ENTRIES, MODEL_CATALOG_SYNC_URL,
        active_public_model_catalog, load_cached_model_catalog_on_startup,
        model_catalog_cache_path, read_cached_model_catalog, read_model_catalog_sync_status,
        save_cached_model_catalog, set_synced_public_model_catalog,
        should_run_model_catalog_auto_sync, touch_model_catalog_last_checked,
        write_model_catalog_auto_sync,
    };
    use moss_ai_protocol::model_catalog::builtin_public_model_catalog;

    let _catalog_test_guard = SYNCED_CATALOG_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    struct ResetSyncedCatalogGuard;
    impl Drop for ResetSyncedCatalogGuard {
        fn drop(&mut self) {
            set_synced_public_model_catalog(None);
        }
    }
    let _reset_guard = ResetSyncedCatalogGuard;
    set_synced_public_model_catalog(None);

    assert_eq!(MODEL_CATALOG_SYNC_URL, "https://models.dev/api.json");
    assert_eq!(MODEL_CATALOG_MAX_DOWNLOAD_BYTES, 16 * 1024 * 1024);
    assert_eq!(MODEL_CATALOG_AUTO_SYNC_INTERVAL_MS, 24 * 60 * 60 * 1000);
    assert_eq!(MODEL_CATALOG_MIN_VALID_ENTRIES, 50);

    let builtin = builtin_public_model_catalog();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cache_path = model_catalog_cache_path(root);
    assert_eq!(cache_path, root.join("cache").join("model_catalog.json"));

    let t0: u64 = 1_700_000_000_000;

    // 1) 无缓存初始态：状态回退内置快照，304 touch 不创建空文件，24h 自动同步判据为 true
    assert_eq!(read_cached_model_catalog(root), None);
    assert_eq!(load_cached_model_catalog_on_startup(root), None);
    touch_model_catalog_last_checked(root, t0, Some("\"ignored\"".into())).unwrap();
    assert!(!cache_path.exists(), "无现有缓存时 touch 不得写入空文件");

    let initial_status = read_model_catalog_sync_status(root);
    assert!(initial_status.auto_sync_enabled);
    assert_eq!(initial_status.source, builtin.source());
    assert_eq!(initial_status.generated_at, builtin.generated_at());
    assert_eq!(initial_status.model_count, builtin.model_count());
    assert!(!initial_status.is_synced);
    assert_eq!(initial_status.last_checked_at_ms, None);
    assert_eq!(initial_status.last_synced_at_ms, None);
    assert!(!initial_status.has_etag);
    assert!(should_run_model_catalog_auto_sync(root, t0));

    // 2) 少于 50 条被拒绝，不落盘、不污染活跃目录
    let too_small = sample_valid_catalog_snapshot("2099-01-01", 49);
    assert!(save_cached_model_catalog(root, Some("\"etag-small\"".into()), t0, too_small).is_err());
    assert!(!cache_path.exists());
    assert!(!active_public_model_catalog().is_synced());

    // 3) 原子保存较新目录（基于真实内置快照改新日期）并完整重读，无残留临时文件
    let mut newer_snapshot = builtin.snapshot().clone();
    newer_snapshot.generated_at = "2099-02-03".to_owned();
    let applied = save_cached_model_catalog(
        root,
        Some("W/\"etag-v1\"".into()),
        t0,
        newer_snapshot.clone(),
    )
    .unwrap();
    assert!(applied, "新于内置快照的目录应立即生效");
    assert!(active_public_model_catalog().is_synced());
    assert_eq!(active_public_model_catalog().generated_at(), "2099-02-03");

    let cache_dir_files: Vec<_> = std::fs::read_dir(root.join("cache"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(cache_dir_files, vec!["model_catalog.json"]);

    let loaded = read_cached_model_catalog(root).expect("应成功重读保存的缓存");
    assert_eq!(
        loaded,
        CachedModelCatalogEnvelope {
            envelope_version: 1,
            etag: Some("W/\"etag-v1\"".into()),
            last_checked_at_ms: t0,
            last_synced_at_ms: t0,
            snapshot: newer_snapshot.clone(),
        }
    );

    let synced_status = read_model_catalog_sync_status(root);
    assert!(synced_status.auto_sync_enabled);
    assert!(synced_status.is_synced);
    assert_eq!(synced_status.generated_at, "2099-02-03");
    assert_eq!(synced_status.model_count, newer_snapshot.models.len());
    assert_eq!(synced_status.last_checked_at_ms, Some(t0));
    assert_eq!(synced_status.last_synced_at_ms, Some(t0));
    assert!(synced_status.has_etag);

    // 4) 尝试保存 <50 条或非法日期快照时，必须保留磁盘上的既有好缓存与内存活跃目录不被覆盖
    let bad_date_snap = sample_valid_catalog_snapshot("2099-02-30", 60);
    assert!(save_cached_model_catalog(root, None, t0 + 1000, bad_date_snap).is_err());
    assert!(
        save_cached_model_catalog(
            root,
            None,
            t0 + 1000,
            sample_valid_catalog_snapshot("2099-03-01", 12),
        )
        .is_err()
    );
    let still_good = read_cached_model_catalog(root).unwrap();
    assert_eq!(still_good.snapshot.generated_at, "2099-02-03");
    assert_eq!(still_good.last_synced_at_ms, t0);
    assert_eq!(active_public_model_catalog().generated_at(), "2099-02-03");

    // 5) 启动加载钩子：内存清空后调 load_cached_model_catalog_on_startup 自动恢复该同步目录
    set_synced_public_model_catalog(None);
    assert!(!active_public_model_catalog().is_synced());
    let startup_env = load_cached_model_catalog_on_startup(root).unwrap();
    assert_eq!(startup_env.snapshot.generated_at, "2099-02-03");
    assert!(active_public_model_catalog().is_synced());
    assert_eq!(active_public_model_catalog().generated_at(), "2099-02-03");

    // 6) 24 小时边界、时钟回拨自愈与 304 touch_model_catalog_last_checked 推进窗口
    assert!(!should_run_model_catalog_auto_sync(root, t0));
    assert!(
        should_run_model_catalog_auto_sync(root, t0.saturating_sub(5_000)),
        "系统时间回拨（last_checked_at_ms > now_ms）应立即判到期自愈，避免卡死自动同步"
    );
    assert!(!should_run_model_catalog_auto_sync(
        root,
        t0 + MODEL_CATALOG_AUTO_SYNC_INTERVAL_MS - 1
    ));
    assert!(should_run_model_catalog_auto_sync(
        root,
        t0 + MODEL_CATALOG_AUTO_SYNC_INTERVAL_MS
    ));

    let t_304 = t0 + MODEL_CATALOG_AUTO_SYNC_INTERVAL_MS + 500;
    // 304 响应未重复带 ETag 时应保留原 ETag 与 last_synced_at_ms
    touch_model_catalog_last_checked(root, t_304, None).unwrap();
    let after_304 = read_cached_model_catalog(root).unwrap();
    assert_eq!(after_304.last_synced_at_ms, t0);
    assert_eq!(after_304.last_checked_at_ms, t_304);
    assert_eq!(after_304.etag.as_deref(), Some("W/\"etag-v1\""));
    assert_eq!(after_304.snapshot, newer_snapshot);
    assert!(!should_run_model_catalog_auto_sync(root, t_304));
    assert!(!should_run_model_catalog_auto_sync(
        root,
        t_304 + MODEL_CATALOG_AUTO_SYNC_INTERVAL_MS - 1
    ));
    assert!(should_run_model_catalog_auto_sync(
        root,
        t_304 + MODEL_CATALOG_AUTO_SYNC_INTERVAL_MS
    ));

    // 304 响应带新 ETag 时应原子更新 ETag
    let t_304_new_etag = t_304 + MODEL_CATALOG_AUTO_SYNC_INTERVAL_MS;
    touch_model_catalog_last_checked(root, t_304_new_etag, Some("\"etag-v2\"".into())).unwrap();
    let after_304_v2 = read_cached_model_catalog(root).unwrap();
    assert_eq!(after_304_v2.last_synced_at_ms, t0);
    assert_eq!(after_304_v2.last_checked_at_ms, t_304_new_etag);
    assert_eq!(after_304_v2.etag.as_deref(), Some("\"etag-v2\""));

    // 关闭自动同步开关后，即使已超 24 小时也绝不触发自动同步
    let t_due = t_304_new_etag + MODEL_CATALOG_AUTO_SYNC_INTERVAL_MS + 10_000;
    assert!(should_run_model_catalog_auto_sync(root, t_due));
    write_model_catalog_auto_sync(root, false).unwrap();
    assert!(!should_run_model_catalog_auto_sync(root, t_due));
    assert!(!read_model_catalog_sync_status(root).auto_sync_enabled);
    write_model_catalog_auto_sync(root, true).unwrap();
    assert!(should_run_model_catalog_auto_sync(root, t_due));

    // 7) 较旧或同日期目录不覆盖较新的内置快照（save 返回 Ok(false)，startup 同样保持内置快照）
    for non_newer_date in ["2020-01-01", builtin.generated_at()] {
        let older_snap = sample_valid_catalog_snapshot(non_newer_date, 55);
        let took_effect =
            save_cached_model_catalog(root, Some("\"etag-old\"".into()), t_due, older_snap)
                .unwrap();
        assert!(
            !took_effect,
            "generated_at={non_newer_date} 不新于内置快照，save_cached_model_catalog 必须返回 false"
        );
        assert!(!active_public_model_catalog().is_synced());
        assert_eq!(
            active_public_model_catalog().generated_at(),
            builtin.generated_at()
        );

        let startup_older = load_cached_model_catalog_on_startup(root).unwrap();
        assert_eq!(startup_older.snapshot.generated_at, non_newer_date);
        assert!(
            !active_public_model_catalog().is_synced(),
            "启动加载较旧缓存不得覆盖较新的内置快照"
        );
        assert_eq!(
            active_public_model_catalog().generated_at(),
            builtin.generated_at()
        );
    }
}

#[test]
fn read_cached_model_catalog_silently_rejects_corrupt_oversized_bad_version_or_empty_records() {
    use laser_runtime::provider_registry::{
        MODEL_CATALOG_MAX_DOWNLOAD_BYTES, model_catalog_cache_path, read_cached_model_catalog,
        should_run_model_catalog_auto_sync,
    };

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cache_path = model_catalog_cache_path(root);
    std::fs::create_dir_all(cache_path.parent().unwrap()).unwrap();

    let valid_snap = sample_valid_catalog_snapshot("2099-05-01", 50);

    // 1) 空文件 / 截断坏 JSON / 含未知字段 / envelope_version != 1
    for bad_payload in [
        String::new(),
        "{broken".to_owned(),
        json!({
            "envelope_version": 2,
            "last_checked_at_ms": 1,
            "last_synced_at_ms": 1,
            "snapshot": valid_snap,
        })
        .to_string(),
        json!({
            "envelope_version": 1,
            "last_checked_at_ms": 1,
            "last_synced_at_ms": 1,
            "unexpected_field": true,
            "snapshot": valid_snap,
        })
        .to_string(),
        // ETag 含 CRLF 控制字符
        json!({
            "envelope_version": 1,
            "etag": "\"bad\r\ninject\"",
            "last_checked_at_ms": 1,
            "last_synced_at_ms": 1,
            "snapshot": valid_snap,
        })
        .to_string(),
    ] {
        std::fs::write(&cache_path, bad_payload).unwrap();
        assert_eq!(read_cached_model_catalog(root), None);
        assert!(should_run_model_catalog_auto_sync(root, 1_700_000_000_000));
    }

    // 2) 非法 generated_at（含多字节 UTF-8、不存在的日历日期）或条目少于 50 条
    for bad_date in [
        "not-a-date",
        "2026-02-30",
        "中文日期字符串超过十字节",
        "2026-12-22 garbage",
    ] {
        let mut snap = valid_snap.clone();
        snap.generated_at = bad_date.to_owned();
        let raw = json!({
            "envelope_version": 1,
            "last_checked_at_ms": 1,
            "last_synced_at_ms": 1,
            "snapshot": snap,
        })
        .to_string();
        std::fs::write(&cache_path, raw).unwrap();
        assert_eq!(
            read_cached_model_catalog(root),
            None,
            "非法日期 {bad_date} 必须被静默拒绝且不 panic"
        );
    }

    let small_snap = sample_valid_catalog_snapshot("2099-05-01", 10);
    std::fs::write(
        &cache_path,
        json!({
            "envelope_version": 1,
            "last_checked_at_ms": 1,
            "last_synced_at_ms": 1,
            "snapshot": small_snap,
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(read_cached_model_catalog(root), None);

    // 3) 空能力条目或非法模型发布日期
    let mut empty_cap_snap = valid_snap.clone();
    empty_cap_snap
        .models
        .get_mut("test-model-000")
        .unwrap()
        .c
        .clear();
    std::fs::write(
        &cache_path,
        json!({
            "envelope_version": 1,
            "last_checked_at_ms": 1,
            "last_synced_at_ms": 1,
            "snapshot": empty_cap_snap,
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(read_cached_model_catalog(root), None);

    let mut bad_release_snap = valid_snap;
    bad_release_snap.models.get_mut("test-model-000").unwrap().r = Some("2026-99-01".to_owned());
    std::fs::write(
        &cache_path,
        json!({
            "envelope_version": 1,
            "last_checked_at_ms": 1,
            "last_synced_at_ms": 1,
            "snapshot": bad_release_snap,
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(read_cached_model_catalog(root), None);

    // 4) 文件大小超过 16 MiB 上限 → 有界拦截返回 None
    {
        let f = std::fs::File::create(&cache_path).unwrap();
        f.set_len((MODEL_CATALOG_MAX_DOWNLOAD_BYTES as u64) + 1)
            .unwrap();
    }
    assert_eq!(read_cached_model_catalog(root), None);
}
