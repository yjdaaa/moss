//! 公开模型能力目录本机原子缓存、24 小时自动同步判据与 `settings.json` 开关持久化。
//!
//! 职责与并发边界：
//! - 纯本地文件读写，零网络 I/O、零 SQLite schema 依赖；
//! - `<runtime_root>/cache/model_catalog.json` 经进程内专属 `Mutex<()>` 串行读写，写同目录随机临时文件 + `sync_all()` + 原子 `rename`；
//! - `settings.json::model_catalog_auto_sync` 走 `settings_store` 进程锁读写（默认 `true`；显式非布尔或损坏设置文件记录脱敏警告并返回 `false`，防止异常配置误触发联网）；
//! - `settings_store` 锁与缓存文件锁各自独立获取并立即释放，绝不嵌套，也不触碰 `registry_write_lock` 或 `RuntimeDb`。

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use chrono::NaiveDate;
use moss_ai_protocol::model_catalog::{
    MAX_CATALOG_MODELS, PublicModelCatalog, PublicModelCatalogSnapshot,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{app_log, settings_store};

use super::{active_public_model_catalog, generate_random_hex, set_synced_public_model_catalog};

/// 在线公开模型能力目录官方 JSON 地址。
pub const MODEL_CATALOG_SYNC_URL: &str = "https://models.dev/api.json";

/// 模型目录在线下载与本地缓存读取的最大字节上限（16 MiB）。
pub const MODEL_CATALOG_MAX_DOWNLOAD_BYTES: usize = 16 * 1024 * 1024;

/// 自动同步检查间隔（24 小时）。
pub const MODEL_CATALOG_AUTO_SYNC_INTERVAL_MS: u64 = 24 * 60 * 60 * 1000;

/// 有效目录最少模型条目数（防止异常空包或残包覆盖有效目录）。
pub const MODEL_CATALOG_MIN_VALID_ENTRIES: usize = 50;

const MODEL_CATALOG_CACHE_DIR: &str = "cache";
const MODEL_CATALOG_CACHE_FILE: &str = "model_catalog.json";
const MODEL_CATALOG_ENVELOPE_VERSION: u32 = 1;
const SETTINGS_KEY_MODEL_CATALOG_AUTO_SYNC: &str = "model_catalog_auto_sync";
const MAX_ETAG_BYTES: usize = 512;

/// `<runtime_root>/cache/model_catalog.json` 持久化信封（`envelope_version == 1`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CachedModelCatalogEnvelope {
    pub envelope_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    pub last_checked_at_ms: u64,
    pub last_synced_at_ms: u64,
    pub snapshot: PublicModelCatalogSnapshot,
}

/// 面向桌面端的模型能力目录同步状态汇总视图。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCatalogSyncStatus {
    pub auto_sync_enabled: bool,
    pub source: String,
    pub generated_at: String,
    pub model_count: usize,
    pub is_synced: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checked_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_synced_at_ms: Option<u64>,
    pub has_etag: bool,
}

fn model_catalog_cache_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// 返回运行目录下的模型能力目录缓存文件路径 `<runtime_root>/cache/model_catalog.json`。
pub fn model_catalog_cache_path(runtime_root: &Path) -> PathBuf {
    runtime_root
        .join(MODEL_CATALOG_CACHE_DIR)
        .join(MODEL_CATALOG_CACHE_FILE)
}

/// 在 `settings_store::lock` 下读取 `settings.json` 根键 `model_catalog_auto_sync`：
/// - 文件缺失、空白或键缺失返回默认 `true`；
/// - 显式布尔值原样返回；
/// - 显式非布尔或文件损坏记录脱敏警告并返回 `false`，避免坏配置误触发自动联网。
pub fn read_model_catalog_auto_sync(runtime_root: &Path) -> bool {
    let settings_file = settings_store::settings_path(runtime_root);
    let guard = settings_store::lock(&settings_file);
    match guard.read_checked() {
        Ok(map) => match map.get(SETTINGS_KEY_MODEL_CATALOG_AUTO_SYNC) {
            None => true,
            Some(Value::Bool(enabled)) => *enabled,
            Some(_) => {
                app_log::warn(
                    "model_catalog_cache",
                    "settings.json 中 model_catalog_auto_sync 不是布尔值，已按关闭自动同步处理",
                );
                false
            }
        },
        Err(_) => {
            app_log::warn(
                "model_catalog_cache",
                "读取 settings.json 失败或格式损坏，已按关闭模型目录自动同步处理",
            );
            false
        }
    }
}

/// 在 `settings_store::lock` 下原子写回 `settings.json` 根键 `model_catalog_auto_sync`，完整保留其余所有字段。
pub fn write_model_catalog_auto_sync(runtime_root: &Path, enabled: bool) -> Result<(), String> {
    let settings_file = settings_store::settings_path(runtime_root);
    settings_store::update(&settings_file, |root| {
        root.insert(
            SETTINGS_KEY_MODEL_CATALOG_AUTO_SYNC.to_owned(),
            Value::Bool(enabled),
        );
        Ok(())
    })
}

fn sanitize_optional_etag(raw: Option<String>) -> Option<String> {
    let trimmed = raw?.trim().to_owned();
    if trimmed.is_empty() || trimmed.len() > MAX_ETAG_BYTES || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    Some(trimmed)
}

fn is_valid_generated_at(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.len() < 10 || trimmed.len() > 64 || trimmed.chars().any(char::is_control) {
        return false;
    }
    let bytes = trimmed.as_bytes();
    if !bytes.is_ascii() {
        return false;
    }
    if NaiveDate::parse_from_str(&trimmed[..10], "%Y-%m-%d").is_err() {
        return false;
    }
    if bytes.len() > 10 {
        if !matches!(bytes[10], b'T' | b' ') {
            return false;
        }
        if bytes.len() == 11
            || !bytes[11..]
                .iter()
                .all(|ch| matches!(ch, b'0'..=b'9' | b':' | b'.' | b'+' | b'-' | b'Z' | b'z'))
        {
            return false;
        }
    }
    true
}

fn is_valid_release_date(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.len() != 10
        || !bytes[0..4].iter().all(u8::is_ascii_digit)
        || bytes[4] != b'-'
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || bytes[7] != b'-'
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let month = (bytes[5] - b'0') * 10 + (bytes[6] - b'0');
    let day = (bytes[8] - b'0') * 10 + (bytes[9] - b'0');
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

fn validate_catalog_snapshot(snapshot: &PublicModelCatalogSnapshot) -> Result<(), String> {
    let source = snapshot.source.trim();
    if source.is_empty() || source.len() > 64 || snapshot.source.chars().any(char::is_control) {
        return Err("公开模型目录 source 字段无效".to_owned());
    }
    if !is_valid_generated_at(&snapshot.generated_at) {
        return Err("公开模型目录 generated_at 日期格式非法".to_owned());
    }
    let count = snapshot.models.len();
    if count < MODEL_CATALOG_MIN_VALID_ENTRIES {
        return Err(format!(
            "公开模型目录有效条目数不足 {MODEL_CATALOG_MIN_VALID_ENTRIES} 条（实际 {count} 条），已拒绝覆盖缓存"
        ));
    }
    if count > MAX_CATALOG_MODELS {
        return Err(format!(
            "公开模型目录条目数超过上限 {MAX_CATALOG_MODELS}（实际 {count} 条）"
        ));
    }
    for (model_id, rec) in &snapshot.models {
        if model_id.is_empty()
            || model_id.len() > 160
            || model_id != model_id.trim()
            || model_id
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace())
        {
            return Err("公开模型目录包含空或非法模型键".to_owned());
        }
        if rec.c.is_empty() {
            return Err("公开模型目录包含空能力条目".to_owned());
        }
        if let Some(ref name) = rec.n
            && (name.trim().is_empty()
                || name.chars().count() > 120
                || name.chars().any(char::is_control))
        {
            return Err("公开模型目录包含非法模型显示名".to_owned());
        }
        if let Some(ref family) = rec.f
            && (family.trim().is_empty()
                || family.chars().count() > 80
                || family.chars().any(char::is_control))
        {
            return Err("公开模型目录包含非法模型家族字段".to_owned());
        }
        if let Some(ref release_date) = rec.r
            && !is_valid_release_date(release_date)
        {
            return Err("公开模型目录包含非法模型发布日期".to_owned());
        }
        if let Some(0) = rec.ctx {
            return Err("公开模型目录包含非法 0 上下文窗口".to_owned());
        }
        for (vendor, ov) in &rec.p {
            if vendor.is_empty()
                || vendor.len() > 64
                || vendor != vendor.trim()
                || vendor
                    .chars()
                    .any(|ch| ch.is_control() || ch.is_whitespace())
            {
                return Err("公开模型目录包含非法厂商覆盖键".to_owned());
            }
            if let Some(ref caps) = ov.c
                && caps.is_empty()
            {
                return Err("公开模型目录厂商覆盖包含空能力列表".to_owned());
            }
            if let Some(ref release_date) = ov.r
                && !is_valid_release_date(release_date)
            {
                return Err("公开模型目录厂商覆盖包含非法发布日期".to_owned());
            }
            if let Some(0) = ov.ctx {
                return Err("公开模型目录厂商覆盖包含非法 0 上下文窗口".to_owned());
            }
        }
    }
    Ok(())
}

fn read_cached_model_catalog_locked(runtime_root: &Path) -> Option<CachedModelCatalogEnvelope> {
    let path = model_catalog_cache_path(runtime_root);
    let file = File::open(&path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let file_len = meta.len();
    if file_len == 0 || file_len > MODEL_CATALOG_MAX_DOWNLOAD_BYTES as u64 {
        return None;
    }
    let cap = usize::try_from(file_len)
        .ok()?
        .min(MODEL_CATALOG_MAX_DOWNLOAD_BYTES);
    let mut bytes = Vec::with_capacity(cap);
    let limit = (MODEL_CATALOG_MAX_DOWNLOAD_BYTES as u64) + 1;
    if file.take(limit).read_to_end(&mut bytes).is_err() {
        return None;
    }
    if bytes.is_empty() || bytes.len() > MODEL_CATALOG_MAX_DOWNLOAD_BYTES {
        return None;
    }
    let mut env: CachedModelCatalogEnvelope = serde_json::from_slice(&bytes).ok()?;
    if env.envelope_version != MODEL_CATALOG_ENVELOPE_VERSION {
        return None;
    }
    if let Some(ref raw_etag) = env.etag {
        let trimmed = raw_etag.trim();
        if trimmed.is_empty()
            || trimmed.len() > MAX_ETAG_BYTES
            || trimmed.chars().any(char::is_control)
        {
            return None;
        }
        if trimmed.len() != raw_etag.len() {
            env.etag = Some(trimmed.to_owned());
        }
    }
    validate_catalog_snapshot(&env.snapshot).ok()?;
    Some(env)
}

fn replace_file_with_retry(src: &Path, dst: &Path) -> io::Result<()> {
    let mut last_err = None;
    for attempt in 0..5 {
        match fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            Err(err) if attempt < 4 && err.kind() == io::ErrorKind::PermissionDenied => {
                last_err = Some(err);
                std::thread::sleep(Duration::from_millis(5 * (attempt + 1)));
            }
            Err(err) => return Err(err),
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("原子替换缓存文件失败")))
}

fn write_envelope_atomic_locked(
    runtime_root: &Path,
    envelope: &CachedModelCatalogEnvelope,
) -> Result<(), String> {
    let encoded =
        serde_json::to_vec(envelope).map_err(|e| format!("序列化模型目录缓存失败：{e}"))?;
    if encoded.len() > MODEL_CATALOG_MAX_DOWNLOAD_BYTES {
        return Err(format!(
            "模型目录缓存大小超过 {MODEL_CATALOG_MAX_DOWNLOAD_BYTES} 字节上限"
        ));
    }

    let cache_path = model_catalog_cache_path(runtime_root);
    let cache_dir = cache_path
        .parent()
        .ok_or_else(|| "模型目录缓存路径缺少父目录".to_owned())?;
    fs::create_dir_all(cache_dir).map_err(|e| format!("创建模型目录缓存目录失败：{e}"))?;

    let suffix = generate_random_hex(6).map_err(|e| e.user_message())?;
    let tmp_path = cache_dir.join(format!(
        ".{MODEL_CATALOG_CACHE_FILE}.tmp-{}-{suffix}",
        std::process::id()
    ));

    let mut tmp_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|e| format!("创建模型目录缓存临时文件失败：{e}"))?;

    if let Err(err) = tmp_file
        .write_all(&encoded)
        .and_then(|()| tmp_file.sync_all())
    {
        drop(tmp_file);
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("写入或刷盘模型目录缓存临时文件失败：{err}"));
    }
    // 改名前显式关闭写句柄，避免覆盖已存在目标文件时触发句柄占用冲突。
    drop(tmp_file);

    if let Err(err) = replace_file_with_retry(&tmp_path, &cache_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("原子替换模型目录缓存文件失败：{err}"));
    }
    Ok(())
}

/// 有界读取并校验 `<runtime_root>/cache/model_catalog.json`（上限 16 MiB，`envelope_version == 1`，
/// 校验日期与非空有效条目；缺失、超限或格式损坏均静默返回 `None`）。
pub fn read_cached_model_catalog(runtime_root: &Path) -> Option<CachedModelCatalogEnvelope> {
    let _guard = model_catalog_cache_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    read_cached_model_catalog_locked(runtime_root)
}

/// 启动时从本地缓存恢复公开模型目录（纯本地读盘，零联网）：
/// 若本地缓存有效则调用 [`set_synced_public_model_catalog`]，当内置快照更新时自动保持较新的内置快照。
pub fn load_cached_model_catalog_on_startup(
    runtime_root: &Path,
) -> Option<CachedModelCatalogEnvelope> {
    let _guard = model_catalog_cache_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let env = read_cached_model_catalog_locked(runtime_root)?;
    set_synced_public_model_catalog(Some(PublicModelCatalog::from_snapshot(
        env.snapshot.clone(),
        true,
    )));
    Some(env)
}

/// 校验并原子保存新同步的公开模型目录到 `<runtime_root>/cache/model_catalog.json`，
/// 随后更新全局活跃目录并返回该同步版本是否实际生效（即 `generated_at` 新于内置快照）。
pub fn save_cached_model_catalog(
    runtime_root: &Path,
    etag: Option<String>,
    now_ms: u64,
    snapshot: PublicModelCatalogSnapshot,
) -> Result<bool, String> {
    validate_catalog_snapshot(&snapshot)?;
    let envelope = CachedModelCatalogEnvelope {
        envelope_version: MODEL_CATALOG_ENVELOPE_VERSION,
        etag: sanitize_optional_etag(etag),
        last_checked_at_ms: now_ms,
        last_synced_at_ms: now_ms,
        snapshot: snapshot.clone(),
    };
    let _guard = model_catalog_cache_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    write_envelope_atomic_locked(runtime_root, &envelope)?;
    set_synced_public_model_catalog(Some(PublicModelCatalog::from_snapshot(snapshot, true)));
    Ok(active_public_model_catalog().is_synced())
}

/// `304 Not Modified` 时保留现有缓存 `snapshot` 与 `last_synced_at_ms`，仅原子更新 `last_checked_at_ms`
/// 及可选新 `etag`；若无有效现有缓存文件则不写入空文件，直接返回 `Ok(())`。
pub fn touch_model_catalog_last_checked(
    runtime_root: &Path,
    now_ms: u64,
    etag: Option<String>,
) -> Result<(), String> {
    let _guard = model_catalog_cache_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(mut env) = read_cached_model_catalog_locked(runtime_root) else {
        return Ok(());
    };
    env.last_checked_at_ms = now_ms;
    if let Some(next_etag) = sanitize_optional_etag(etag) {
        env.etag = Some(next_etag);
    }
    write_envelope_atomic_locked(runtime_root, &env)
}

/// 判断当前时刻是否应执行 24 小时模型目录自动同步：
/// `read_model_catalog_auto_sync` 为 `true`，且无有效缓存检查时间、系统时间回拨（`last_checked_at_ms > now_ms`）
/// 或距离上次检查已满 24 小时。
pub fn should_run_model_catalog_auto_sync(runtime_root: &Path, now_ms: u64) -> bool {
    if !read_model_catalog_auto_sync(runtime_root) {
        return false;
    }
    match read_cached_model_catalog(runtime_root) {
        None => true,
        Some(env) => {
            env.last_checked_at_ms > now_ms
                || now_ms - env.last_checked_at_ms >= MODEL_CATALOG_AUTO_SYNC_INTERVAL_MS
        }
    }
}

/// 汇总当前全局活跃目录元信息、本地缓存检查/同步时间戳、ETag 状态与自动同步开关。
pub fn read_model_catalog_sync_status(runtime_root: &Path) -> ModelCatalogSyncStatus {
    let auto_sync_enabled = read_model_catalog_auto_sync(runtime_root);
    let cached = read_cached_model_catalog(runtime_root);
    let meta = active_public_model_catalog().meta();
    let (last_checked_at_ms, last_synced_at_ms, has_etag) = match cached {
        Some(env) => (
            Some(env.last_checked_at_ms),
            Some(env.last_synced_at_ms),
            env.etag.is_some(),
        ),
        None => (None, None, false),
    };
    ModelCatalogSyncStatus {
        auto_sync_enabled,
        source: meta.source,
        generated_at: meta.generated_at,
        model_count: meta.model_count,
        is_synced: meta.is_synced,
        last_checked_at_ms,
        last_synced_at_ms,
        has_etag,
    }
}
