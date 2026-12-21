//! 启动一次性先备份后事务的旧配置自动迁移（`Uninitialized` → 统一模型供应商账本）。
//!
//! 关键安全与原子性不变量：
//! 1. **严格锁序**：遵循全仓三级锁序：① `registry_write_lock` → ② `RuntimeDb` → ③ `settings_store`
//!    （`draw_ai_config_lock` 已退役）。调用方须按 ① → ② 先持有 [`super::registry_write_lock`]
//!    再锁 `RuntimeDb` 传入 `&RuntimeDb`；本函数内部绝不二次加锁 ①，仅按需在 ② 之内获取 ③
//!    （`settings_store::lock`）读取与原子备份 `settings.json`；
//! 2. **O(1) 幂等门禁**：仅在 `evaluate_registry_lifecycle(db)? == RegistryLifecycleState::Uninitialized`
//!    且存在可迁移云端/外部旧配置时执行；`RegistryActive` 直接跳过（0 读盘、0 写库），
//!    `CorruptedOrInconsistent` 直接返回 `Err` fail-closed；
//! 3. **先原子备份再写库**：若 `<settings_root>/settings.json` 存在，先原子备份到
//!    `<settings_root>/settings.json.pre-registry-bak`（若原始备份已存在则绝不覆盖；
//!    若创建/同步备份失败立即中止迁移并返回错误，绝不写库，保持 `Uninitialized`）；
//! 4. **单一事务原子提交**：在单次 `BEGIN IMMEDIATE` SQLite 事务内写入 `ai_registry_meta`、
//!    `ai_providers`、`ai_slots` 与 `app_secrets`，任意失败整笔回滚；
//! 5. **范围边界**：复用 `legacy_import.rs` 的解析与聚类助手（覆盖旧 HTTP + `doubao` + `edge` + `gpt_sovits`），
//!    绝不将本地推理引擎 `local_*` 或临时接管 `builtin_colab` 写入云端账本；仅在旧设置 `draw_ai.enabled == true`
//!    时绑定 `draw_image` / `draw_text` 槽（供应商记录照常创建）；未就绪槽位保持为 `Unbound`。

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use moss_ai_protocol::catalog::{requires_no_token_plan_for, validate_slot_admission};
use moss_ai_protocol::registry::{
    MAX_PROVIDERS, ModelSlotKind, ProviderProtocolFamily, RegistryLifecycleState, SlotBinding,
    SlotExtras, validate_model_id,
};
use moss_ai_protocol::url::is_openrouter_https_url;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::db::RuntimeDb;
use crate::settings_store::{self, CORRUPT_SETTINGS_ERROR};

use super::legacy_import::{
    CandidateBlueprint, LegacyVoiceProjection, cluster_and_fingerprint,
    effective_voice_entry_model, insert_candidate_provider_tx, scan_legacy_items,
};
use super::storage::{
    begin_immediate, bump_revision_tx, evaluate_registry_lifecycle,
    evaluate_registry_lifecycle_conn,
};
use super::verify::is_anonymous_access_allowed;
use super::{
    ProviderRegistryError, generate_random_hex, validate_and_normalize_slot_extras,
    validate_api_key,
};

/// 迁移前原子备份文件名（位于 `<settings_root>/settings.json.pre-registry-bak`）。
pub const LEGACY_SETTINGS_BACKUP_FILE_NAME: &str = "settings.json.pre-registry-bak";

/// 启动一次性自动迁移的结构化返回结果（不含任何密钥或本机完整路径）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutoMigrateOutcome {
    /// 账本已处于 `RegistryActive`（O(1) 幂等跳过，未读盘、未改库）。
    SkippedAlreadyInitialized {
        lifecycle: RegistryLifecycleState,
        registry_revision: u64,
    },
    /// 账本为 `Uninitialized`，但不存在可迁移的旧云端/外部配置（空配置或仅本地 `local_*` / Colab）。
    SkippedNoLegacyConfig,
    /// 已完成一次原子备份与单一 SQLite 事务迁移。
    Migrated {
        registry_revision: u64,
        created_providers: usize,
        bound_slots: Vec<ModelSlotKind>,
        backup_created: bool,
    },
}

struct PlannedSlotBinding {
    slot_kind: ModelSlotKind,
    candidate_idx: usize,
    model_id: String,
    extras: SlotExtras,
}

fn find_candidate_for_source(candidates: &[CandidateBlueprint], source_tag: &str) -> Option<usize> {
    candidates
        .iter()
        .position(|c| c.sources.iter().any(|s| s == source_tag))
}

fn try_plan_slot(
    slot_kind: ModelSlotKind,
    candidate_idx: usize,
    cand: &CandidateBlueprint,
    raw_model_id: &str,
    extras: SlotExtras,
) -> Option<PlannedSlotBinding> {
    let model_id = validate_model_id(raw_model_id).ok()?;
    let normalized_extras =
        validate_and_normalize_slot_extras(slot_kind, cand.protocol, extras).ok()?;
    validate_slot_admission(slot_kind, cand.protocol, &cand.base_url, model_id).ok()?;

    if let Some(ref key) = cand.api_key {
        if cand.protocol == ProviderProtocolFamily::EdgeTts {
            return None;
        }
        let clean = validate_api_key(key).ok()?;
        if requires_no_token_plan_for(slot_kind, cand.protocol) && clean.starts_with("sk-sp-") {
            return None;
        }
    } else if !is_anonymous_access_allowed(
        cand.protocol,
        cand.key_requirement,
        &cand.binding_scope.canonical_origin,
        &cand.base_url,
    ) {
        return None;
    }

    Some(PlannedSlotBinding {
        slot_kind,
        candidate_idx,
        model_id: model_id.to_owned(),
        extras: normalized_extras,
    })
}

fn plan_auto_migrate_slot_bindings(
    proj: &LegacyVoiceProjection,
    settings_map: &Map<String, Value>,
    candidates: &[CandidateBlueprint],
) -> Vec<PlannedSlotBinding> {
    let mut planned = Vec::new();

    // 1. draw_image & draw_text（仅当旧设置 draw_ai.enabled == true 时才绑定槽位；供应商记录照常创建）
    if let Some(ref draw) = proj.draw_ai
        && draw.enabled
        && let Some(idx) = find_candidate_for_source(candidates, "draw_ai")
    {
        let cand = &candidates[idx];
        let edit_model_id = {
            let trimmed = draw.edit_model.trim();
            (!trimmed.is_empty() && validate_model_id(trimmed).is_ok()).then(|| trimmed.to_owned())
        };
        let draw_image_extras = SlotExtras {
            edit_model_id,
            ..SlotExtras::default()
        };
        if let Some(binding) = try_plan_slot(
            ModelSlotKind::DrawImage,
            idx,
            cand,
            &draw.image_model,
            draw_image_extras,
        ) {
            planned.push(binding);
        }
        if let Some(binding) = try_plan_slot(
            ModelSlotKind::DrawText,
            idx,
            cand,
            &draw.svg_model,
            SlotExtras::default(),
        ) {
            planned.push(binding);
        }
    }

    // 2. voice_llm
    if let Some(aid) = proj.llm_active.as_deref()
        && let Some(prof) = proj.llm_profiles.iter().find(|p| p.id == aid)
        && let Some(idx) = find_candidate_for_source(candidates, &format!("voice.llm.{aid}"))
        && let Some(binding) = try_plan_slot(
            ModelSlotKind::VoiceLlm,
            idx,
            &candidates[idx],
            &prof.model,
            SlotExtras::default(),
        )
    {
        planned.push(binding);
    }

    // 3. voice_vision
    if let Some(aid) = proj.vision_active.as_deref()
        && let Some(prof) = proj.vision_profiles.iter().find(|p| p.id == aid)
        && let Some(idx) = find_candidate_for_source(candidates, &format!("voice.vision.{aid}"))
        && let Some(binding) = try_plan_slot(
            ModelSlotKind::VoiceVision,
            idx,
            &candidates[idx],
            &prof.model,
            SlotExtras::default(),
        )
    {
        planned.push(binding);
    }

    // 4. voice_tts（保留 voice / speed，且仅在 GptSovits 下携带 prompt_text）
    if let Some(aid) = proj.tts_active.as_deref()
        && let Some(prof) = proj.tts_profiles.iter().find(|p| p.id == aid)
        && let Some(idx) = find_candidate_for_source(candidates, &format!("voice.tts.{aid}"))
    {
        let cand = &candidates[idx];
        let effective_model = effective_voice_entry_model("tts", cand.protocol, &prof.model);
        let voice = {
            let trimmed = prof.voice.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        };
        let speed = prof
            .speed
            .filter(|s| s.is_finite() && (0.25..=4.0).contains(s));
        let prompt_text = if cand.protocol == ProviderProtocolFamily::GptSovits {
            let trimmed = prof.prompt_text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        } else {
            None
        };
        let extras = SlotExtras {
            voice,
            speed,
            edit_model_id: None,
            image_dialect: None,
            prompt_text,
        };
        if let Some(binding) =
            try_plan_slot(ModelSlotKind::VoiceTts, idx, cand, effective_model, extras)
        {
            planned.push(binding);
        }
    }

    // 5. voice_asr
    if let Some(aid) = proj.asr_active.as_deref()
        && let Some(prof) = proj.asr_profiles.iter().find(|p| p.id == aid)
        && let Some(idx) = find_candidate_for_source(candidates, &format!("voice.asr.{aid}"))
    {
        let cand = &candidates[idx];
        let effective_model = effective_voice_entry_model("asr", cand.protocol, &prof.model);
        if let Some(binding) = try_plan_slot(
            ModelSlotKind::VoiceAsr,
            idx,
            cand,
            effective_model,
            SlotExtras::default(),
        ) {
            planned.push(binding);
        }
    }

    // 6. voice_jev & laser_feedback（严守单一不变量：独立 jev_api_key 仅归属 OpenRouter，绝不误路由到 TypeSafe）
    if let Some(aid) = proj.jev_active.as_deref()
        && let Some(prof) = proj.jev_profiles.iter().find(|p| p.id == aid)
        && let Some(idx) = find_candidate_for_source(candidates, &format!("voice.jev.{aid}"))
    {
        let cand = &candidates[idx];
        let trimmed_model = prof.model.trim();
        let effective_model = if !trimmed_model.is_empty() {
            trimmed_model
        } else {
            match cand.protocol {
                ProviderProtocolFamily::OpenRouter => crate::jev_feedback::DEFAULT_JEV_MODEL,
                ProviderProtocolFamily::TypeSafe => crate::jev_feedback::DEFAULT_TYPESAFE_JEV_MODEL,
                _ => "",
            }
        };
        for slot_kind in [ModelSlotKind::LaserFeedback, ModelSlotKind::VoiceJev] {
            if let Some(binding) =
                try_plan_slot(slot_kind, idx, cand, effective_model, SlotExtras::default())
            {
                planned.push(binding);
            }
        }
    } else if proj.jev_profiles.is_empty()
        && let Some(idx) = find_candidate_for_source(candidates, "jev_api_key")
    {
        let top_endpoint = settings_map
            .get("jev_endpoint")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let endpoint_is_openrouter_or_default = top_endpoint.is_none_or(is_openrouter_https_url);
        if endpoint_is_openrouter_or_default {
            let cand = &candidates[idx];
            for slot_kind in [ModelSlotKind::LaserFeedback, ModelSlotKind::VoiceJev] {
                if let Some(binding) = try_plan_slot(
                    slot_kind,
                    idx,
                    cand,
                    crate::jev_feedback::DEFAULT_JEV_MODEL,
                    SlotExtras::default(),
                ) {
                    planned.push(binding);
                }
            }
        }
    }

    planned
}

fn open_exclusive_backup_file(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

#[cfg(unix)]
fn sync_parent_dir(dir: &Path) {
    if let Ok(handle) = File::open(dir) {
        let _ = handle.sync_all();
    }
}

#[cfg(not(unix))]
fn sync_parent_dir(_dir: &Path) {}

fn write_backup_exclusive_fallback(
    backup_path: &Path,
    raw_bytes: &[u8],
    settings_root: &Path,
) -> Result<bool, ProviderRegistryError> {
    match open_exclusive_backup_file(backup_path) {
        Ok(mut file) => {
            let res = file.write_all(raw_bytes).and_then(|()| file.sync_all());
            drop(file);
            if res.is_err() {
                let _ = std::fs::remove_file(backup_path);
                return Err(ProviderRegistryError::MigrationBackupFailed(
                    "写入或刷盘 settings.json 备份失败".into(),
                ));
            }
            sync_parent_dir(settings_root);
            Ok(true)
        }
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            if std::fs::symlink_metadata(backup_path).is_ok_and(|m| m.file_type().is_file()) {
                Ok(false)
            } else {
                Err(ProviderRegistryError::MigrationBackupFailed(
                    "原始备份目标已存在但不是常规文件".into(),
                ))
            }
        }
        Err(_) => Err(ProviderRegistryError::MigrationBackupFailed(
            "无法创建 settings.json 迁移前备份文件".into(),
        )),
    }
}

/// 原子创建 `<settings_root>/settings.json.pre-registry-bak`（绝不覆盖已存在的原始备份）：
/// - 已存在常规文件：保留原备份并返回 `Ok(false)`；
/// - 不存在：先写入同目录随机临时文件并 `sync_all`，再用 `hard_link` 原子发布（`AlreadyExists` 绝不覆写）；
/// - 任意阶段失败均清理临时文件并返回 `Err(MigrationBackupFailed)`，绝不改库。
fn ensure_atomic_settings_backup(
    settings_root: &Path,
    raw_bytes: &[u8],
) -> Result<bool, ProviderRegistryError> {
    let backup_path = settings_root.join(LEGACY_SETTINGS_BACKUP_FILE_NAME);
    match std::fs::symlink_metadata(&backup_path) {
        Ok(meta) if meta.file_type().is_file() => return Ok(false),
        Ok(_) => {
            return Err(ProviderRegistryError::MigrationBackupFailed(
                "原始备份目标已存在但不是常规文件".into(),
            ));
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(_) => {
            return Err(ProviderRegistryError::MigrationBackupFailed(
                "无法检查 settings.json 备份文件状态".into(),
            ));
        }
    }

    let suffix = generate_random_hex(6)?;
    let tmp_name = format!(
        "{LEGACY_SETTINGS_BACKUP_FILE_NAME}.tmp-{}-{suffix}",
        std::process::id()
    );
    let tmp_path = settings_root.join(tmp_name);

    let mut tmp_file = open_exclusive_backup_file(&tmp_path).map_err(|_| {
        ProviderRegistryError::MigrationBackupFailed("无法创建迁移前备份临时文件".into())
    })?;
    if tmp_file
        .write_all(raw_bytes)
        .and_then(|()| tmp_file.sync_all())
        .is_err()
    {
        drop(tmp_file);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ProviderRegistryError::MigrationBackupFailed(
            "写入或刷盘迁移前备份临时文件失败".into(),
        ));
    }
    drop(tmp_file);

    match std::fs::hard_link(&tmp_path, &backup_path) {
        Ok(()) => {
            let _ = std::fs::remove_file(&tmp_path);
            sync_parent_dir(settings_root);
            Ok(true)
        }
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(&tmp_path);
            if std::fs::symlink_metadata(&backup_path).is_ok_and(|m| m.file_type().is_file()) {
                Ok(false)
            } else {
                Err(ProviderRegistryError::MigrationBackupFailed(
                    "原始备份目标已存在但不是常规文件".into(),
                ))
            }
        }
        Err(err) if err.kind() == io::ErrorKind::Unsupported => {
            let _ = std::fs::remove_file(&tmp_path);
            write_backup_exclusive_fallback(&backup_path, raw_bytes, settings_root)
        }
        Err(_) => {
            let _ = std::fs::remove_file(&tmp_path);
            Err(ProviderRegistryError::MigrationBackupFailed(
                "原子发布 settings.json 迁移前备份失败".into(),
            ))
        }
    }
}

/// 启动一次性、先原子备份后单一 SQLite 事务的旧配置自动迁移。
///
/// 锁序归属（遵循全仓三级锁序：① `registry_write_lock` → ② `RuntimeDb` → ③ `settings_store`）：
/// - 调用方须先获取 ①（[`super::registry_write_lock`]）再锁 ②（`Mutex<RuntimeDb>`）传入 `&RuntimeDb`；
/// - 本函数内部不再二次加锁 ①，仅按需在锁内获取 ③（`settings_store::lock`）读取并原子备份 `settings.json`。
pub fn auto_migrate_legacy_to_registry(
    db: &RuntimeDb,
    settings_root: &Path,
    now_ms: i64,
) -> Result<AutoMigrateOutcome, ProviderRegistryError> {
    // 1. O(1) 生命周期门禁：损坏库 fail-closed；已初始化（RegistryActive）零读盘零写库跳过
    let meta = evaluate_registry_lifecycle(db)?;
    if meta.lifecycle != RegistryLifecycleState::Uninitialized {
        return Ok(AutoMigrateOutcome::SkippedAlreadyInitialized {
            lifecycle: meta.lifecycle,
            registry_revision: meta.registry_revision,
        });
    }

    let now_u64 = u64::try_from(now_ms).unwrap_or(0);
    let settings_file = settings_store::settings_path(settings_root);

    // 2. 持有 ③ settings_store 锁：确保解析快照与备份字节严格一致，不与并发设置保存竞态
    let _settings_guard = settings_store::lock(&settings_file);
    let (raw_settings_bytes, settings_map) = match std::fs::read(&settings_file) {
        Ok(bytes) if bytes.iter().all(u8::is_ascii_whitespace) => (Some(bytes), Map::new()),
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Object(map)) => (Some(bytes), map),
            _ => {
                return Err(ProviderRegistryError::CorruptedOrInconsistent(
                    CORRUPT_SETTINGS_ERROR.into(),
                ));
            }
        },
        Err(err) if err.kind() == io::ErrorKind::NotFound => (None, Map::new()),
        Err(_) => {
            return Err(ProviderRegistryError::MigrationBackupFailed(
                "读取 settings.json 失败".into(),
            ));
        }
    };

    // 3. 复用 legacy_import 解析与聚类助手扫描可迁移旧配置（自动排除 local_* 与 builtin_colab）
    let (proj, scanned) = scan_legacy_items(&db.connection, &settings_map)?;
    if scanned.is_empty() {
        return Ok(AutoMigrateOutcome::SkippedNoLegacyConfig);
    }
    let (_, candidates) = cluster_and_fingerprint(&proj, scanned);
    if candidates.is_empty() {
        return Ok(AutoMigrateOutcome::SkippedNoLegacyConfig);
    }
    if candidates.len() > MAX_PROVIDERS {
        return Err(ProviderRegistryError::ProviderLimitReached);
    }

    let planned_slots = plan_auto_migrate_slot_bindings(&proj, &settings_map, &candidates);

    // 4. 先原子备份 settings.json（若失败立即中止，绝不开启 SQLite 写事务，保持 Uninitialized 可读回退）
    let backup_created = match raw_settings_bytes.as_deref() {
        Some(bytes) => ensure_atomic_settings_backup(settings_root, bytes)?,
        None => false,
    };

    // 5. 单一 SQLite BEGIN IMMEDIATE 事务内原子创建供应商、写入范围密钥并绑定槽位（任意失败整笔回滚）
    let tx = begin_immediate(db)?;
    let tx_meta = evaluate_registry_lifecycle_conn(&tx)?;
    if tx_meta.lifecycle != RegistryLifecycleState::Uninitialized {
        return Ok(AutoMigrateOutcome::SkippedAlreadyInitialized {
            lifecycle: tx_meta.lifecycle,
            registry_revision: tx_meta.registry_revision,
        });
    }

    let next_revision = bump_revision_tx(&tx, tx_meta.registry_revision, now_u64)?;
    let mut created_ids = Vec::with_capacity(candidates.len());
    for cand in &candidates {
        let provider_id = insert_candidate_provider_tx(&tx, cand, now_u64)?;
        created_ids.push(provider_id);
    }

    let mut bound_slots = Vec::with_capacity(planned_slots.len());
    for plan in planned_slots {
        let provider_id = created_ids[plan.candidate_idx].clone();
        let binding = SlotBinding::RegistryRef {
            provider_id,
            model_id: plan.model_id,
            expected_binding_scope: candidates[plan.candidate_idx].binding_scope.clone(),
            extras: plan.extras,
            fallback: None,
        };
        let binding_json = serde_json::to_string(&binding).map_err(|_| {
            ProviderRegistryError::CorruptedOrInconsistent("槽位绑定序列化失败".into())
        })?;
        tx.execute(
            "INSERT INTO ai_slots(slot_kind, binding_json, updated_at_ms) VALUES(?1, ?2, ?3)
             ON CONFLICT(slot_kind) DO UPDATE SET binding_json = excluded.binding_json, updated_at_ms = excluded.updated_at_ms",
            params![plan.slot_kind.as_str(), binding_json, now_u64 as i64],
        )?;
        bound_slots.push(plan.slot_kind);
    }

    tx.commit()?;

    Ok(AutoMigrateOutcome::Migrated {
        registry_revision: next_revision,
        created_providers: created_ids.len(),
        bound_slots,
        backup_created,
    })
}
