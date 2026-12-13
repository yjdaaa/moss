//! 规范二进制数字孪生刀路包（`MTPB` v1）有界进程内存 LRU 缓存。
//!
//! 预览生成阶段（光栅直连 IR）与首次按需编译（`/api/twin/bundle`）共用此缓存，
//! 以 `(gcode_file, gcode_sha256, power_scale_bits)` 为强一致键，避免重复读盘与重复解析数十 MB 文本，
//! 同时防止同文件同哈希但不同 `power_scale`（如 S255 与 S1000）错误命中缓存，
//! 并通过 32 MiB 总预算与 16 MiB 单项上限严格封顶内存占用。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

const MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;
const MAX_SINGLE_ENTRY_BYTES: usize = 16 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 64;

fn power_scale_bits(power_scale: f64) -> u64 {
    let normalized = if power_scale.is_finite() && power_scale > 0.0 {
        power_scale
    } else {
        1000.0
    };
    normalized.to_bits()
}

struct CacheEntry {
    bytes: Arc<Vec<u8>>,
    immutable: bool,
    last_used: AtomicU64,
}

struct PendingCacheEntry {
    power_scale_bits: u64,
    entry: CacheEntry,
}

struct CacheState {
    entries: HashMap<(String, String, u64), CacheEntry>,
    /// 供 `defer_gcode=true` 在 `.gcode` 后台落盘冻结 `gcode_sha256` 之前直出预计算的 `MTPB` v1。
    pending: HashMap<String, PendingCacheEntry>,
    total_bytes: usize,
}

impl CacheState {
    fn total_entries(&self) -> usize {
        self.entries.len() + self.pending.len()
    }

    fn evict_to_fit(&mut self, incoming_len: usize) {
        while self.total_entries() > 0
            && (self.total_bytes + incoming_len > MAX_CACHE_BYTES
                || self.total_entries() >= MAX_CACHE_ENTRIES)
        {
            enum Oldest {
                Frozen((String, String, u64)),
                Pending(String),
            }
            let mut oldest: Option<(u64, Oldest)> = None;
            for (k, e) in &self.entries {
                let ts = e.last_used.load(Ordering::Relaxed);
                if oldest.as_ref().is_none_or(|(best, _)| ts < *best) {
                    oldest = Some((ts, Oldest::Frozen(k.clone())));
                }
            }
            for (k, p) in &self.pending {
                let ts = p.entry.last_used.load(Ordering::Relaxed);
                if oldest.as_ref().is_none_or(|(best, _)| ts < *best) {
                    oldest = Some((ts, Oldest::Pending(k.clone())));
                }
            }
            let Some((_, target)) = oldest else {
                break;
            };
            let removed = match target {
                Oldest::Frozen(k) => self.entries.remove(&k).map(|e| e.bytes.len()).unwrap_or(0),
                Oldest::Pending(k) => self
                    .pending
                    .remove(&k)
                    .map(|p| p.entry.bytes.len())
                    .unwrap_or(0),
            };
            self.total_bytes = self.total_bytes.saturating_sub(removed);
        }
    }
}

/// 同时进行的缓存未命中编译上限：每次未命中最多读入 128 MiB 源文本，
/// 不设限时 64 个 HTTP 线程可瞬间占用数 GiB 内存。
const MAX_CONCURRENT_COMPILES: usize = 2;

pub(crate) struct TwinBundleCache {
    tick: AtomicU64,
    state: RwLock<CacheState>,
    compiling: Mutex<usize>,
    compile_released: Condvar,
}

/// 持有期间占用一个编译名额，析构时归还并唤醒等待者。
pub(crate) struct CompileSlot<'a> {
    cache: &'a TwinBundleCache,
}

impl Drop for CompileSlot<'_> {
    fn drop(&mut self) {
        let mut active = self
            .cache
            .compiling
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *active = active.saturating_sub(1);
        self.cache.compile_released.notify_one();
    }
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
                pending: HashMap::new(),
                total_bytes: 0,
            }),
            compiling: Mutex::new(0),
            compile_released: Condvar::new(),
        }
    }

    /// 在 `wait` 内等待一个编译名额；超时返回 `None`（调用方应回 503 + `Retry-After`）。
    pub(crate) fn acquire_compile_slot(&self, wait: Duration) -> Option<CompileSlot<'_>> {
        let deadline = Instant::now() + wait;
        let mut active = self.compiling.lock().unwrap_or_else(|e| e.into_inner());
        while *active >= MAX_CONCURRENT_COMPILES {
            let remaining = deadline.checked_duration_since(Instant::now())?;
            let (guard, timeout) = self
                .compile_released
                .wait_timeout(active, remaining)
                .unwrap_or_else(|e| e.into_inner());
            active = guard;
            if timeout.timed_out() && *active >= MAX_CONCURRENT_COMPILES {
                return None;
            }
        }
        *active += 1;
        Some(CompileSlot { cache: self })
    }

    pub(crate) fn get(
        &self,
        gcode_file: &str,
        gcode_sha256: &str,
        power_scale: f64,
    ) -> Option<(Arc<Vec<u8>>, bool)> {
        if gcode_file.is_empty() || gcode_sha256.is_empty() {
            return None;
        }
        let guard = self.state.read().ok()?;
        let key = (
            gcode_file.to_owned(),
            gcode_sha256.to_owned(),
            power_scale_bits(power_scale),
        );
        let entry = guard.entries.get(&key)?;
        let now = self.tick.fetch_add(1, Ordering::Relaxed);
        entry.last_used.store(now, Ordering::Relaxed);
        Some((Arc::clone(&entry.bytes), entry.immutable))
    }

    /// 读取尚在后台物化中的预计算 `MTPB` 刀路包（响应必须配 `Cache-Control: no-store`）。
    pub(crate) fn get_pending(&self, gcode_file: &str, power_scale: f64) -> Option<Arc<Vec<u8>>> {
        if gcode_file.is_empty() {
            return None;
        }
        let guard = self.state.read().ok()?;
        let pending = guard.pending.get(gcode_file)?;
        if pending.power_scale_bits != power_scale_bits(power_scale) {
            return None;
        }
        let now = self.tick.fetch_add(1, Ordering::Relaxed);
        pending.entry.last_used.store(now, Ordering::Relaxed);
        Some(Arc::clone(&pending.entry.bytes))
    }

    /// 登记 `defer_gcode=true` 阶段尚未冻结 SHA 的预计算 `MTPB` 刀路包（受同一 32 MiB 真 LRU 预算管控）。
    pub(crate) fn insert_pending(&self, gcode_file: String, power_scale: f64, bytes: Vec<u8>) {
        if gcode_file.is_empty() || bytes.is_empty() || bytes.len() > MAX_SINGLE_ENTRY_BYTES {
            return;
        }
        let Ok(mut guard) = self.state.write() else {
            return;
        };
        if let Some(old) = guard.pending.remove(&gcode_file) {
            guard.total_bytes = guard.total_bytes.saturating_sub(old.entry.bytes.len());
        }
        let entry_len = bytes.len();
        guard.evict_to_fit(entry_len);
        let now = self.tick.fetch_add(1, Ordering::Relaxed);
        guard.total_bytes += entry_len;
        guard.pending.insert(
            gcode_file,
            PendingCacheEntry {
                power_scale_bits: power_scale_bits(power_scale),
                entry: CacheEntry {
                    bytes: Arc::new(bytes),
                    immutable: false,
                    last_used: AtomicU64::new(now),
                },
            },
        );
    }

    /// 后台落盘并冻结 `gcode_sha256` 后，将待冻结槽原子晋升为 `(gcode_file, gcode_sha256, power_scale_bits)` 不可变缓存项。
    pub(crate) fn promote_pending(&self, gcode_file: &str, gcode_sha256: String, immutable: bool) {
        if gcode_file.is_empty() || gcode_sha256.is_empty() {
            return;
        }
        let Ok(mut guard) = self.state.write() else {
            return;
        };
        let Some(PendingCacheEntry {
            power_scale_bits: scale_bits,
            mut entry,
        }) = guard.pending.remove(gcode_file)
        else {
            return;
        };
        let key = (gcode_file.to_owned(), gcode_sha256, scale_bits);
        if let Some(old) = guard.entries.remove(&key) {
            guard.total_bytes = guard.total_bytes.saturating_sub(old.bytes.len());
        }
        entry.immutable = immutable;
        entry
            .last_used
            .store(self.tick.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
        guard.entries.insert(key, entry);
    }

    pub(crate) fn remove_pending(&self, gcode_file: &str) {
        if gcode_file.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.state.write()
            && let Some(old) = guard.pending.remove(gcode_file)
        {
            guard.total_bytes = guard.total_bytes.saturating_sub(old.entry.bytes.len());
        }
    }

    pub(crate) fn insert(
        &self,
        gcode_file: String,
        gcode_sha256: String,
        power_scale: f64,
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
        let key = (gcode_file, gcode_sha256, power_scale_bits(power_scale));
        if let Some(old) = guard.entries.remove(&key) {
            guard.total_bytes = guard.total_bytes.saturating_sub(old.bytes.len());
        }
        let entry_len = bytes.len();
        guard.evict_to_fit(entry_len);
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
        cache.insert("a.gcode".into(), "sha-a".into(), 1000.0, a, true);
        cache.insert("b.gcode".into(), "sha-b".into(), 1000.0, b, false);
        assert_eq!(
            cache.get("a.gcode", "sha-a", 1000.0).map(|(_, imm)| imm),
            Some(true)
        );
        assert!(cache.get("a.gcode", "sha-a", 255.0).is_none());
        cache.insert("c.gcode".into(), "sha-c".into(), 1000.0, c, false);
        assert!(cache.get("a.gcode", "sha-a", 1000.0).is_some());
        assert!(cache.get("b.gcode", "sha-b", 1000.0).is_none());
        assert_eq!(
            cache.get("c.gcode", "sha-c", 1000.0).map(|(_, imm)| imm),
            Some(false)
        );
    }

    #[test]
    fn compile_slots_are_bounded_and_released_on_drop() {
        let cache = TwinBundleCache::new();
        let wait = Duration::from_millis(20);
        let a = cache.acquire_compile_slot(wait).expect("slot 1");
        let _b = cache.acquire_compile_slot(wait).expect("slot 2");
        assert!(cache.acquire_compile_slot(wait).is_none());
        drop(a);
        assert!(cache.acquire_compile_slot(wait).is_some());
    }

    #[test]
    fn rejects_empty_keys_and_oversized_entries() {
        let cache = TwinBundleCache::new();
        cache.insert("".into(), "sha".into(), 1000.0, vec![1, 2, 3], true);
        cache.insert("a.gcode".into(), "".into(), 1000.0, vec![1, 2, 3], true);
        cache.insert(
            "huge.gcode".into(),
            "sha-h".into(),
            1000.0,
            vec![0_u8; MAX_SINGLE_ENTRY_BYTES + 1],
            true,
        );
        assert!(cache.get("huge.gcode", "sha-h", 1000.0).is_none());
    }
}
