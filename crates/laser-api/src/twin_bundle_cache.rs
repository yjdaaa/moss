//! 规范二进制数字孪生刀路包（`MTPB` v1）有界进程内存 LRU 缓存。
//!
//! 预览生成阶段（光栅直连 IR）与首次按需编译（`/api/twin/bundle`）共用此缓存，
//! 以 `(gcode_file, gcode_sha256)` 为强一致键，避免重复读盘与重复解析数十 MB 文本，
//! 同时通过 32 MiB 总预算与 16 MiB 单项上限严格封顶内存占用。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

const MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;
const MAX_SINGLE_ENTRY_BYTES: usize = 16 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 64;

struct CacheEntry {
    bytes: Arc<Vec<u8>>,
    immutable: bool,
    last_used: AtomicU64,
}

struct CacheState {
    entries: HashMap<(String, String), CacheEntry>,
    total_bytes: usize,
}

pub(crate) struct TwinBundleCache {
    tick: AtomicU64,
    state: RwLock<CacheState>,
}

impl Default for TwinBundleCache {
    fn default() -> Self {
        Self::new()
    }
}

impl TwinBundleCache {
    pub(crate) fn new() -> Self {
        Self {
            tick: AtomicU64::new(1),
            state: RwLock::new(CacheState {
                entries: HashMap::new(),
                total_bytes: 0,
            }),
        }
    }

    pub(crate) fn get(&self, gcode_file: &str, gcode_sha256: &str) -> Option<(Arc<Vec<u8>>, bool)> {
        if gcode_file.is_empty() || gcode_sha256.is_empty() {
            return None;
        }
        let guard = self.state.read().ok()?;
        let key = (gcode_file.to_owned(), gcode_sha256.to_owned());
        let entry = guard.entries.get(&key)?;
        let now = self.tick.fetch_add(1, Ordering::Relaxed);
        entry.last_used.store(now, Ordering::Relaxed);
        Some((Arc::clone(&entry.bytes), entry.immutable))
    }

    pub(crate) fn insert(
        &self,
        gcode_file: String,
        gcode_sha256: String,
        bytes: Vec<u8>,
        immutable: bool,
    ) {
        if gcode_file.is_empty()
            || gcode_sha256.is_empty()
            || bytes.is_empty()
            || bytes.len() > MAX_SINGLE_ENTRY_BYTES
        {
            return;
        }
        let Ok(mut guard) = self.state.write() else {
            return;
        };
        let key = (gcode_file, gcode_sha256);
        if let Some(old) = guard.entries.remove(&key) {
            guard.total_bytes = guard.total_bytes.saturating_sub(old.bytes.len());
        }
        let entry_len = bytes.len();
        while !guard.entries.is_empty()
            && (guard.total_bytes + entry_len > MAX_CACHE_BYTES
                || guard.entries.len() >= MAX_CACHE_ENTRIES)
        {
            let oldest_key = guard
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last_used.load(Ordering::Relaxed))
                .map(|(k, _)| k.clone());
            let Some(evict) = oldest_key else {
                break;
            };
            if let Some(removed) = guard.entries.remove(&evict) {
                guard.total_bytes = guard.total_bytes.saturating_sub(removed.bytes.len());
            }
        }
        let now = self.tick.fetch_add(1, Ordering::Relaxed);
        guard.total_bytes += entry_len;
        guard.entries.insert(
            key,
            CacheEntry {
                bytes: Arc::new(bytes),
                immutable,
                last_used: AtomicU64::new(now),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_evicts_least_recently_used_and_respects_budget() {
        let cache = TwinBundleCache::new();
        // 插入 3 条 12 MiB，总预算 32 MiB；先命中第 1 条再插第 3 条时应淘汰第 2 条
        let a = vec![1_u8; 12 * 1024 * 1024];
        let b = vec![2_u8; 12 * 1024 * 1024];
        let c = vec![3_u8; 12 * 1024 * 1024];
        cache.insert("a.gcode".into(), "sha-a".into(), a, true);
        cache.insert("b.gcode".into(), "sha-b".into(), b, false);
        assert_eq!(
            cache.get("a.gcode", "sha-a").map(|(_, imm)| imm),
            Some(true)
        );
        cache.insert("c.gcode".into(), "sha-c".into(), c, false);
        assert!(cache.get("a.gcode", "sha-a").is_some());
        assert!(cache.get("b.gcode", "sha-b").is_none());
        assert_eq!(
            cache.get("c.gcode", "sha-c").map(|(_, imm)| imm),
            Some(false)
        );
    }

    #[test]
    fn rejects_empty_keys_and_oversized_entries() {
        let cache = TwinBundleCache::new();
        cache.insert("".into(), "sha".into(), vec![1, 2, 3], true);
        cache.insert("a.gcode".into(), "".into(), vec![1, 2, 3], true);
        cache.insert(
            "huge.gcode".into(),
            "sha-h".into(),
            vec![0_u8; MAX_SINGLE_ENTRY_BYTES + 1],
            true,
        );
        assert!(cache.get("huge.gcode", "sha-h").is_none());
    }
}
