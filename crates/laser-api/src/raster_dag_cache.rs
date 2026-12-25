//! 光栅图片处理三级内容寻址 DAG 内存缓存（统一严格字节预算真 LRU）。
//!
//! 三个阶段全部以强类型不可变 Key 索引，所有影响输出的字段均进入对应阶段 Key，杜绝参数串图：
//! - `Stage 0`（`raw_sha256`）：原始图片解码并展平白底后的灰度 `FlatGrid`（跳过重复读盘与 PNG/JPEG 解码）；
//! - `Stage 1`（`raw_sha256, grid_w, grid_h, negative`）：重采样与按需反相后的 `FlatGrid`；
//! - `Stage 2`（`Stage1Key, requested_mode, threshold, halftone_params, gray_levels, midtone_gamma, pass_through`）：
//!   二值/灰度图 + `RasterPlan` + 1-bit/8-bit 预览 PNG（调功率/速度/遍数/过扫描/双向偏移直命中 Stage 2）。
//!
//! 全表共享单把 `RwLock` + 原子递增 LRU 时钟：并发读取仅持共享读锁，写入时按全局最久未用跨阶段淘汰，
//! 总内存严格封顶于 `MAX_DAG_CACHE_BYTES`（默认 224 MiB）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use laser_core::image_job::{ImageRasterOptions, ToneMode};
use laser_core::raster::{FlatGrid, RasterPlan, RasterSegment};

/// 默认进程内 DAG 缓存总预算：224 MiB（处于 128–256 MiB 区间）。
pub(crate) const DEFAULT_DAG_CACHE_BYTES: usize = 224 * 1024 * 1024;
/// 单条缓存项上限：96 MiB（足以容纳 2000×2000 密集 Jarvis 的 `RasterPlan` + 位图 + 预览 PNG）。
pub(crate) const DEFAULT_DAG_SINGLE_ENTRY_BYTES: usize = 96 * 1024 * 1024;
/// 三个阶段合计最大条目数上限。
pub(crate) const DEFAULT_DAG_MAX_ENTRIES: usize = 256;
/// 内容寻址不可变文件（上传产物与 `-source.png`）路径到 SHA-256 的元数据校验索引上限。
const MAX_IMMUTABLE_FILE_DIGESTS: usize = 512;

#[inline]
fn canonical_f64_bits(value: f64) -> u64 {
    if value == 0.0 {
        0.0_f64.to_bits()
    } else {
        value.to_bits()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Stage0Key {
    pub raw_sha256: [u8; 32],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Stage1Key {
    pub raw_sha256: [u8; 32],
    pub grid_w: u32,
    pub grid_h: u32,
    pub negative: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Stage2Key {
    pub stage1: Stage1Key,
    pub requested_mode: ToneMode,
    pub threshold: Option<u8>,
    pub halftone_cell_mm_bits: Option<u64>,
    pub halftone_angle_deg_bits: Option<u64>,
    pub halftone_pixel_mm_bits: Option<u64>,
    pub gray_levels: Option<u8>,
    /// 中间调伽马对所有处理方式都生效，必须进键（融合技术书 r107）
    pub midtone_gamma_bits: u64,
    /// 直通不把近白当纯白，网格恰好等于原图时与普通抖动的点阵不同，必须进键
    pub pass_through: bool,
}

impl Stage2Key {
    /// 从 Stage1Key、完整光栅选项与实际像素间距构造不可变强类型 Stage 2 键。
    pub(crate) fn from_options(
        stage1: Stage1Key,
        options: &ImageRasterOptions,
        pixel_size_mm: f64,
    ) -> Self {
        let threshold = if matches!(options.mode, ToneMode::Threshold | ToneMode::Auto) {
            options.threshold
        } else {
            None
        };
        let (halftone_cell_mm_bits, halftone_angle_deg_bits, halftone_pixel_mm_bits) =
            if options.mode == ToneMode::Halftone {
                (
                    options.halftone_cell_mm.map(canonical_f64_bits),
                    Some(canonical_f64_bits(options.halftone_angle_deg)),
                    Some(canonical_f64_bits(pixel_size_mm)),
                )
            } else {
                (None, None, None)
            };
        let gray_levels = if options.mode == ToneMode::Grayscale {
            Some(options.gray_levels)
        } else {
            None
        };
        Self {
            stage1,
            requested_mode: options.mode,
            threshold,
            halftone_cell_mm_bits,
            halftone_angle_deg_bits,
            halftone_pixel_mm_bits,
            gray_levels,
            midtone_gamma_bits: canonical_f64_bits(options.midtone_gamma),
            pass_through: options.pass_through,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Stage0Entry {
    pub flat_luma: Arc<FlatGrid>,
    pub has_alpha: bool,
    pub is_png: bool,
    pub source_png_name: String,
    /// 已落盘的 `-source.png` 字节长度（0 表示尚未落盘或尚未记录）。
    pub source_png_len: Arc<AtomicU64>,
}

#[derive(Clone)]
pub(crate) struct Stage1Entry {
    pub resampled: Arc<FlatGrid>,
}

#[derive(Clone)]
pub(crate) struct Stage2Entry {
    pub bitmap: Arc<FlatGrid>,
    pub levels: Option<Arc<FlatGrid>>,
    pub resolved_mode: ToneMode,
    pub resolved_threshold: Option<u8>,
    pub resolved_gray_levels: Option<u8>,
    pub resolved_halftone_cell_mm: Option<f64>,
    pub resolved_halftone_angle_deg: Option<f64>,
    pub raster_plan: Option<Arc<RasterPlan>>,
    pub preview_png: Arc<Vec<u8>>,
    pub preview_png_name: String,
}

impl Stage0Entry {
    fn approx_bytes(&self) -> usize {
        self.flat_luma.data.len() + self.source_png_name.len() + 64
    }
}

impl Stage1Entry {
    fn approx_bytes(&self) -> usize {
        self.resampled.data.len() + 64
    }
}

impl Stage2Entry {
    fn approx_bytes(&self) -> usize {
        let levels_bytes = self.levels.as_ref().map_or(0, |g| g.data.len());
        let plan_bytes = self.raster_plan.as_ref().map_or(0, |plan| {
            (plan.horizontal.len() + plan.vertical.len()) * std::mem::size_of::<RasterSegment>()
        });
        self.bitmap.data.len()
            + levels_bytes
            + plan_bytes
            + self.preview_png.len()
            + self.preview_png_name.len()
            + 128
    }
}

struct CachedItem<T> {
    value: T,
    bytes: usize,
    last_used: AtomicU64,
}

/// 文件指纹采样的头、尾字节数：长度与 mtime 相同的原地覆盖写（mtime 粒度内、或 Windows 上无 inode 可比）
/// 仍能被头尾内容区分；只读最多 8 KiB，远低于整文件读盘重算 SHA-256 的成本。
const STAMP_SAMPLE_BYTES: u64 = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    mtime: Option<SystemTime>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    /// 非 Unix（Windows）没有 inode：创建时间可区分“删除后重建 / 原子改名替换”的新文件。
    #[cfg(not(unix))]
    created: Option<SystemTime>,
    /// 头尾采样内容的 SHA-256。
    sample: [u8; 32],
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let sample = sample_digest(path, meta.len())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(FileStamp {
            len: meta.len(),
            mtime: meta.modified().ok(),
            dev: meta.dev(),
            ino: meta.ino(),
            sample,
        })
    }
    #[cfg(not(unix))]
    {
        Some(FileStamp {
            len: meta.len(),
            mtime: meta.modified().ok(),
            created: meta.created().ok(),
            sample,
        })
    }
}

/// 读文件头尾各至多 [`STAMP_SAMPLE_BYTES`] 字节求 SHA-256（短文件即整文件）；读失败返回 `None`（按未命中处理）。
fn sample_digest(path: &Path, len: u64) -> Option<[u8; 32]> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let head_len = len.min(STAMP_SAMPLE_BYTES);
    let tail_start = len.saturating_sub(STAMP_SAMPLE_BYTES).max(head_len);
    let mut buf = Vec::with_capacity((head_len + (len - tail_start)) as usize);
    (&mut file).take(head_len).read_to_end(&mut buf).ok()?;
    if tail_start < len {
        file.seek(SeekFrom::Start(tail_start)).ok()?;
        file.take(len - tail_start).read_to_end(&mut buf).ok()?;
    }
    Some(crate::sha256_bytes(&buf))
}

struct FileDigestRecord {
    stamp: FileStamp,
    raw_sha256: [u8; 32],
    last_used: AtomicU64,
}

enum EvictCandidate {
    Stage0(Stage0Key),
    Stage1(Stage1Key),
    Stage2(Stage2Key),
}

struct DagState {
    stage0: HashMap<Stage0Key, CachedItem<Stage0Entry>>,
    stage1: HashMap<Stage1Key, CachedItem<Stage1Entry>>,
    stage2: HashMap<Stage2Key, CachedItem<Stage2Entry>>,
    total_bytes: usize,
}

impl DagState {
    fn entry_count(&self) -> usize {
        self.stage0.len() + self.stage1.len() + self.stage2.len()
    }

    fn evict_one_oldest(&mut self) -> bool {
        let mut oldest: Option<(u64, EvictCandidate)> = None;
        for (k, item) in &self.stage0 {
            let ts = item.last_used.load(Ordering::Relaxed);
            if oldest.as_ref().is_none_or(|(best, _)| ts < *best) {
                oldest = Some((ts, EvictCandidate::Stage0(*k)));
            }
        }
        for (k, item) in &self.stage1 {
            let ts = item.last_used.load(Ordering::Relaxed);
            if oldest.as_ref().is_none_or(|(best, _)| ts < *best) {
                oldest = Some((ts, EvictCandidate::Stage1(*k)));
            }
        }
        for (k, item) in &self.stage2 {
            let ts = item.last_used.load(Ordering::Relaxed);
            if oldest.as_ref().is_none_or(|(best, _)| ts < *best) {
                oldest = Some((ts, EvictCandidate::Stage2(k.clone())));
            }
        }
        let Some((_, candidate)) = oldest else {
            return false;
        };
        let removed_bytes = match candidate {
            EvictCandidate::Stage0(k) => self.stage0.remove(&k).map(|i| i.bytes).unwrap_or(0),
            EvictCandidate::Stage1(k) => self.stage1.remove(&k).map(|i| i.bytes).unwrap_or(0),
            EvictCandidate::Stage2(k) => self.stage2.remove(&k).map(|i| i.bytes).unwrap_or(0),
        };
        self.total_bytes = self.total_bytes.saturating_sub(removed_bytes);
        true
    }

    fn evict_to_fit(&mut self, incoming_bytes: usize, max_bytes: usize, max_entries: usize) {
        while self.entry_count() > 0
            && (self.total_bytes + incoming_bytes > max_bytes || self.entry_count() >= max_entries)
        {
            if !self.evict_one_oldest() {
                break;
            }
        }
    }
}

pub(crate) struct RasterDagCache {
    max_bytes: usize,
    max_single_entry_bytes: usize,
    max_entries: usize,
    tick: AtomicU64,
    #[cfg(test)]
    stage2_hits: AtomicU64,
    state: RwLock<DagState>,
    immutable_file_digests: RwLock<HashMap<PathBuf, FileDigestRecord>>,
}

impl Default for RasterDagCache {
    fn default() -> Self {
        Self::new()
    }
}

impl RasterDagCache {
    pub(crate) fn new() -> Self {
        Self::with_limits(
            DEFAULT_DAG_CACHE_BYTES,
            DEFAULT_DAG_SINGLE_ENTRY_BYTES,
            DEFAULT_DAG_MAX_ENTRIES,
        )
    }

    pub(crate) fn with_limits(
        max_bytes: usize,
        max_single_entry_bytes: usize,
        max_entries: usize,
    ) -> Self {
        Self {
            max_bytes,
            max_single_entry_bytes,
            max_entries: max_entries.max(1),
            tick: AtomicU64::new(1),
            #[cfg(test)]
            stage2_hits: AtomicU64::new(0),
            state: RwLock::new(DagState {
                stage0: HashMap::new(),
                stage1: HashMap::new(),
                stage2: HashMap::new(),
                total_bytes: 0,
            }),
            immutable_file_digests: RwLock::new(HashMap::new()),
        }
    }

    #[inline]
    fn next_tick(&self) -> u64 {
        self.tick.fetch_add(1, Ordering::Relaxed)
    }

    /// 为内容寻址不可变文件（上传产物、`img-src-*-source.png`）登记路径与 `raw_sha256`；
    /// 后续查询会核验实时 `FileStamp`，文件被外部修改时自动失效并退回完整读盘校验。
    pub(crate) fn register_immutable_file(&self, path: &Path, raw_sha256: [u8; 32]) {
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let Some(stamp) = file_stamp(&canonical) else {
            return;
        };
        let Ok(mut map) = self.immutable_file_digests.write() else {
            return;
        };
        if !map.contains_key(&canonical) && map.len() >= MAX_IMMUTABLE_FILE_DIGESTS {
            let oldest = map
                .iter()
                .min_by_key(|(_, rec)| rec.last_used.load(Ordering::Relaxed))
                .map(|(k, _)| k.clone());
            if let Some(evict) = oldest {
                map.remove(&evict);
            }
        }
        map.insert(
            canonical,
            FileDigestRecord {
                stamp,
                raw_sha256,
                last_used: AtomicU64::new(self.next_tick()),
            },
        );
    }

    /// 查询已登记不可变文件的 `raw_sha256`（须匹配当前磁盘 `FileStamp`）。
    pub(crate) fn lookup_immutable_file_digest(&self, canonical_path: &Path) -> Option<[u8; 32]> {
        let current = file_stamp(canonical_path)?;
        let map = self.immutable_file_digests.read().ok()?;
        let rec = map.get(canonical_path)?;
        if rec.stamp == current {
            rec.last_used.store(self.next_tick(), Ordering::Relaxed);
            Some(rec.raw_sha256)
        } else {
            None
        }
    }

    pub(crate) fn get_stage0(&self, key: &Stage0Key) -> Option<Stage0Entry> {
        let guard = self.state.read().ok()?;
        let item = guard.stage0.get(key)?;
        item.last_used.store(self.next_tick(), Ordering::Relaxed);
        Some(item.value.clone())
    }

    pub(crate) fn insert_stage0(&self, key: Stage0Key, value: Stage0Entry) {
        let bytes = value.approx_bytes();
        if bytes > self.max_single_entry_bytes || bytes > self.max_bytes {
            return;
        }
        let Ok(mut guard) = self.state.write() else {
            return;
        };
        if let Some(old) = guard.stage0.remove(&key) {
            guard.total_bytes = guard.total_bytes.saturating_sub(old.bytes);
        }
        guard.evict_to_fit(bytes, self.max_bytes, self.max_entries);
        guard.total_bytes += bytes;
        guard.stage0.insert(
            key,
            CachedItem {
                value,
                bytes,
                last_used: AtomicU64::new(self.next_tick()),
            },
        );
    }

    pub(crate) fn get_stage1(&self, key: &Stage1Key) -> Option<Stage1Entry> {
        let guard = self.state.read().ok()?;
        let item = guard.stage1.get(key)?;
        item.last_used.store(self.next_tick(), Ordering::Relaxed);
        Some(item.value.clone())
    }

    pub(crate) fn insert_stage1(&self, key: Stage1Key, value: Stage1Entry) {
        let bytes = value.approx_bytes();
        if bytes > self.max_single_entry_bytes || bytes > self.max_bytes {
            return;
        }
        let Ok(mut guard) = self.state.write() else {
            return;
        };
        if let Some(old) = guard.stage1.remove(&key) {
            guard.total_bytes = guard.total_bytes.saturating_sub(old.bytes);
        }
        guard.evict_to_fit(bytes, self.max_bytes, self.max_entries);
        guard.total_bytes += bytes;
        guard.stage1.insert(
            key,
            CachedItem {
                value,
                bytes,
                last_used: AtomicU64::new(self.next_tick()),
            },
        );
    }

    pub(crate) fn get_stage2(&self, key: &Stage2Key) -> Option<Stage2Entry> {
        let guard = self.state.read().ok()?;
        let item = guard.stage2.get(key)?;
        item.last_used.store(self.next_tick(), Ordering::Relaxed);
        #[cfg(test)]
        self.stage2_hits.fetch_add(1, Ordering::Relaxed);
        Some(item.value.clone())
    }

    pub(crate) fn insert_stage2(&self, key: Stage2Key, value: Stage2Entry) {
        let bytes = value.approx_bytes();
        if bytes > self.max_single_entry_bytes || bytes > self.max_bytes {
            return;
        }
        let Ok(mut guard) = self.state.write() else {
            return;
        };
        if let Some(old) = guard.stage2.remove(&key) {
            guard.total_bytes = guard.total_bytes.saturating_sub(old.bytes);
        }
        guard.evict_to_fit(bytes, self.max_bytes, self.max_entries);
        guard.total_bytes += bytes;
        guard.stage2.insert(
            key,
            CachedItem {
                value,
                bytes,
                last_used: AtomicU64::new(self.next_tick()),
            },
        );
    }

    #[cfg(test)]
    pub(crate) fn total_bytes(&self) -> usize {
        self.state.read().map(|g| g.total_bytes).unwrap_or(0)
    }

    #[cfg(test)]
    pub(crate) fn stage2_hits(&self) -> u64 {
        self.stage2_hits.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_stage0(fill: u8, side: usize) -> Stage0Entry {
        Stage0Entry {
            flat_luma: Arc::new(FlatGrid::new(side, side, fill)),
            has_alpha: false,
            is_png: true,
            source_png_name: format!("img-src-{fill:024x}-source.png"),
            source_png_len: Arc::new(AtomicU64::new(1024)),
        }
    }

    #[test]
    fn true_lru_evicts_least_recently_used_across_stages_and_respects_budget() {
        let budget = 22_000;
        let cache = RasterDagCache::with_limits(budget, budget, 32);
        let k_a = Stage0Key {
            raw_sha256: [1; 32],
        };
        let k_b = Stage0Key {
            raw_sha256: [2; 32],
        };
        let k_c = Stage1Key {
            raw_sha256: [3; 32],
            grid_w: 100,
            grid_h: 100,
            negative: false,
        };
        // 每条 100x100 ≈ 10_088 B；插入 A、B 后总占用约 20_176 B（<= 22_000 B）
        cache.insert_stage0(k_a, sample_stage0(10, 100));
        cache.insert_stage0(k_b, sample_stage0(20, 100));
        // 读取 A 刷新其最近使用时间，随后插入 Stage1 的 C 应淘汰 B 而保留 A 与 C
        assert!(cache.get_stage0(&k_a).is_some());
        cache.insert_stage1(
            k_c,
            Stage1Entry {
                resampled: Arc::new(FlatGrid::new(100, 100, 30)),
            },
        );
        assert!(cache.get_stage0(&k_a).is_some(), "最近访问的 A 不应被淘汰");
        assert!(cache.get_stage0(&k_b).is_none(), "最久未用的 B 应被淘汰");
        assert!(cache.get_stage1(&k_c).is_some(), "新插入的 Stage1 C 应保留");
        assert!(
            cache.total_bytes() <= budget,
            "总占用 {} 不得超过预算 {budget}",
            cache.total_bytes()
        );
    }

    #[test]
    fn stage2_key_distinguishes_all_output_affecting_parameters() {
        let base_s1 = Stage1Key {
            raw_sha256: [7; 32],
            grid_w: 200,
            grid_h: 200,
            negative: false,
        };
        let mut opt_a = ImageRasterOptions {
            mode: ToneMode::Threshold,
            threshold: Some(120),
            ..ImageRasterOptions::new(0.1, 100.0, 100.0)
        };
        let mut opt_b = opt_a.clone();
        opt_b.threshold = Some(140);
        assert_ne!(
            Stage2Key::from_options(base_s1, &opt_a, 0.1),
            Stage2Key::from_options(base_s1, &opt_b, 0.1),
            "threshold 变更必须区分 Stage2Key"
        );

        let neg_s1 = Stage1Key {
            negative: true,
            ..base_s1
        };
        assert_ne!(
            Stage2Key::from_options(base_s1, &opt_a, 0.1),
            Stage2Key::from_options(neg_s1, &opt_a, 0.1),
            "negative 变更必须区分 Stage2Key"
        );

        opt_a.mode = ToneMode::Halftone;
        opt_a.halftone_cell_mm = Some(0.8);
        opt_a.halftone_angle_deg = 45.0;
        let mut opt_angle = opt_a.clone();
        opt_angle.halftone_angle_deg = 30.0;
        assert_ne!(
            Stage2Key::from_options(base_s1, &opt_a, 0.1),
            Stage2Key::from_options(base_s1, &opt_angle, 0.1),
            "halftone_angle_deg 变更必须区分 Stage2Key"
        );
        assert_ne!(
            Stage2Key::from_options(base_s1, &opt_a, 0.1),
            Stage2Key::from_options(base_s1, &opt_a, 0.15),
            "Halftone 模式下 pixel_size_mm 变更必须区分 Stage2Key"
        );

        let mut opt_gray1 = ImageRasterOptions {
            mode: ToneMode::Grayscale,
            gray_levels: 8,
            ..ImageRasterOptions::new(0.1, 100.0, 100.0)
        };
        let mut opt_gray2 = opt_gray1.clone();
        opt_gray2.gray_levels = 16;
        assert_ne!(
            Stage2Key::from_options(base_s1, &opt_gray1, 0.1),
            Stage2Key::from_options(base_s1, &opt_gray2, 0.1),
            "gray_levels 变更必须区分 Stage2Key"
        );

        // 仅变更与 Stage2 无关的像素间距（非 Halftone）且相同 grid_w/grid_h 时应保持同一键
        opt_gray1.mode = ToneMode::Jarvis;
        opt_gray2.mode = ToneMode::Jarvis;
        assert_eq!(
            Stage2Key::from_options(base_s1, &opt_gray1, 0.1),
            Stage2Key::from_options(base_s1, &opt_gray2, 0.1),
            "Jarvis 模式下无关的 gray_levels 不应分裂缓存"
        );

        // 中间调伽马对所有处理方式都生效：改了必须换键，阈值模式也一样
        let mut opt_mid = opt_gray1.clone();
        opt_mid.midtone_gamma = 1.3;
        assert_ne!(
            Stage2Key::from_options(base_s1, &opt_gray1, 0.1),
            Stage2Key::from_options(base_s1, &opt_mid, 0.1),
            "midtone_gamma 变更必须区分 Stage2Key"
        );
        let mut opt_b_mid = opt_b.clone();
        opt_b_mid.midtone_gamma = 0.7;
        assert_eq!(opt_b.mode, ToneMode::Threshold);
        assert_ne!(
            Stage2Key::from_options(base_s1, &opt_b, 0.1),
            Stage2Key::from_options(base_s1, &opt_b_mid, 0.1),
            "阈值模式下 midtone_gamma 变更同样必须区分 Stage2Key"
        );
    }

    #[test]
    fn immutable_file_digest_invalidates_when_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("1700000000_0123456789_pic.png");
        std::fs::write(&file, b"first-bytes").unwrap();
        let cache = RasterDagCache::new();
        let sha1 = [0xAA; 32];
        cache.register_immutable_file(&file, sha1);
        let canonical = std::fs::canonicalize(&file).unwrap();
        assert_eq!(cache.lookup_immutable_file_digest(&canonical), Some(sha1));

        std::fs::write(&file, b"modified-different-length-bytes").unwrap();
        assert_eq!(
            cache.lookup_immutable_file_digest(&canonical),
            None,
            "文件长度变更后必须失效并退回读盘重算 SHA-256"
        );
    }

    /// 同长度、同 mtime 的原地覆盖写（mtime 粒度内连续写，或 Windows 上无 inode 可比）也必须失效，不得串图。
    #[test]
    fn immutable_file_digest_invalidates_on_same_length_rewrite_with_same_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let cache = RasterDagCache::new();
        for (len, flip_at) in [(64usize, 0usize), (64, 63), (20_000, 100), (20_000, 19_999)] {
            let file = dir
                .path()
                .join(format!("1700000000_0123456789_{len}_{flip_at}.png"));
            let original: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            std::fs::write(&file, &original).unwrap();
            let sha = [0x5A; 32];
            cache.register_immutable_file(&file, sha);
            let canonical = std::fs::canonicalize(&file).unwrap();
            assert_eq!(cache.lookup_immutable_file_digest(&canonical), Some(sha));
            let mtime = std::fs::metadata(&file).unwrap().modified().unwrap();

            let mut rewritten = original.clone();
            rewritten[flip_at] ^= 0xFF;
            std::fs::write(&file, &rewritten).unwrap();
            std::fs::File::options()
                .write(true)
                .open(&file)
                .unwrap()
                .set_modified(mtime)
                .unwrap();
            let meta = std::fs::metadata(&file).unwrap();
            assert_eq!(meta.len(), len as u64);
            assert_eq!(meta.modified().unwrap(), mtime);
            assert_eq!(
                cache.lookup_immutable_file_digest(&canonical),
                None,
                "len={len} flip_at={flip_at}：同长度同 mtime 覆盖写后命中了旧摘要"
            );
        }
    }
}
