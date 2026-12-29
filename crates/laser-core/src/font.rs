use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::SystemTime;

use laser_contracts::geometry::{Paths, Point};
use ttf_parser::{Face, OutlineBuilder};

const FONT_CACHE_MAX_ENTRIES: usize = 16;
const FONT_CACHE_MAX_ENTRY_BYTES: usize = 64 * 1024 * 1024;
const FONT_CACHE_MAX_TOTAL_BYTES: usize = 128 * 1024 * 1024;

struct FontCacheEntry {
    len: u64,
    modified: Option<SystemTime>,
    bytes: Arc<[u8]>,
    last_used: AtomicU64,
}

#[derive(Default)]
struct FontCache {
    entries: HashMap<PathBuf, FontCacheEntry>,
    total_bytes: usize,
}

fn font_cache_clock() -> u64 {
    static CLOCK: AtomicU64 = AtomicU64::new(1);
    CLOCK.fetch_add(1, Ordering::Relaxed)
}

fn font_bytes_cache() -> &'static RwLock<FontCache> {
    static CACHE: OnceLock<RwLock<FontCache>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(FontCache::default()))
}

/// 读取并缓存合法字体文件字节：按路径索引并以 `(字节数, 修改时间)` 校验新鲜度，
/// 受单条目 64 MiB、总量 128 MiB / 16 项 LRU 预算约束，避免重复从磁盘读取 20~40 MB CJK 字体，
/// 同时防止损坏/超大文件常驻内存。
pub fn load_font_bytes(path: &Path) -> std::io::Result<Arc<[u8]>> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "font path is not a file",
        ));
    }
    let meta_len = meta.len();
    let modified = meta.modified().ok();
    if let Ok(guard) = font_bytes_cache().read()
        && let Some(entry) = guard.entries.get(path)
        && entry.len == meta_len
        && entry.modified == modified
    {
        entry.last_used.store(font_cache_clock(), Ordering::Relaxed);
        return Ok(Arc::clone(&entry.bytes));
    }
    let raw = std::fs::read(path)?;
    let bytes_len = raw.len();
    let bytes: Arc<[u8]> = raw.into();
    let cacheable = bytes_len as u64 == meta_len
        && bytes_len <= FONT_CACHE_MAX_ENTRY_BYTES
        && Face::parse(&bytes, 0).is_ok();
    if let Ok(mut guard) = font_bytes_cache().write() {
        // 无论新文件是否合法可缓存，先清理该路径已失效的旧条目，防止坏文件或超大文件残留占用预算
        if let Some(old) = guard.entries.remove(path) {
            guard.total_bytes = guard.total_bytes.saturating_sub(old.bytes.len());
        }
        if cacheable {
            while !guard.entries.is_empty()
                && (guard.entries.len() >= FONT_CACHE_MAX_ENTRIES
                    || guard.total_bytes.saturating_add(bytes_len) > FONT_CACHE_MAX_TOTAL_BYTES)
            {
                let Some(evict_key) = guard
                    .entries
                    .iter()
                    .min_by_key(|(_, entry)| entry.last_used.load(Ordering::Relaxed))
                    .map(|(k, _)| k.clone())
                else {
                    break;
                };
                if let Some(evicted) = guard.entries.remove(&evict_key) {
                    guard.total_bytes = guard.total_bytes.saturating_sub(evicted.bytes.len());
                }
            }
            guard.total_bytes = guard.total_bytes.saturating_add(bytes_len);
            guard.entries.insert(
                path.to_path_buf(),
                FontCacheEntry {
                    len: meta_len,
                    modified,
                    bytes: Arc::clone(&bytes),
                    last_used: AtomicU64::new(font_cache_clock()),
                },
            );
        }
    }
    Ok(bytes)
}

#[derive(Debug, Clone, PartialEq)]
pub struct GlyphOutline {
    pub glyph_id: u16,
    pub advance_units: u16,
    pub paths: Paths,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextLayout {
    pub paths: Paths,
    pub width: f64,
    pub height: f64,
    pub glyphs: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlignment {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextLayoutOptions {
    pub height_mm: f64,
    pub spacing_mm: f64,
    pub line_spacing_ratio: f64,
    pub max_width_mm: Option<f64>,
    pub alignment: TextAlignment,
}

impl Default for TextLayoutOptions {
    fn default() -> Self {
        Self {
            height_mm: 10.0,
            spacing_mm: 0.0,
            line_spacing_ratio: 0.18,
            max_width_mm: None,
            alignment: TextAlignment::Left,
        }
    }
}

pub const WINDOWS_FONT_FILENAMES: &[&str] = &[
    "simhei.ttf",
    "msyhbd.ttc",
    "msyh.ttc",
    "msyhl.ttc",
    "simsun.ttc",
    "deng.ttf",
    "simkai.ttf",
    "segoeui.ttf",
    "segoeuib.ttf",
    "arialbd.ttf",
    "arial.ttf",
    "tahoma.ttf",
];

pub const WINDOWS_FONT_CANDIDATES: &[&str] = &[
    r"C:\Windows\Fonts\simhei.ttf",
    r"C:\Windows\Fonts\msyhbd.ttc",
    r"C:\Windows\Fonts\msyh.ttc",
    r"C:\Windows\Fonts\simsun.ttc",
    r"C:\Windows\Fonts\segoeui.ttf",
    r"C:\Windows\Fonts\arial.ttf",
];
pub const MACOS_FONT_CANDIDATES: &[&str] = &[
    "/System/Library/Fonts/PingFang.ttc",
    "/System/Library/Fonts/Hiragino Sans GB.ttc",
    "/System/Library/Fonts/STHeiti Medium.ttc",
    "/System/Library/Fonts/STHeiti Light.ttc",
    "/System/Library/Fonts/Supplemental/Songti.ttc",
    "/System/Library/Fonts/Supplemental/STSong.ttf",
    "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
    "/Library/Fonts/Arial Unicode.ttf",
    "/System/Library/Fonts/Helvetica.ttc",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
];
pub const LINUX_FONT_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJKsc-Regular.otf",
    "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
];

/// 安卓自带字体（手机上单独用时由本机算刀路）。各厂商改自己的界面字体，但都保留 Noto CJK 兜底；
/// 后两个中文文件名是安卓 5～6 的旧名字。
pub const ANDROID_FONT_CANDIDATES: &[&str] = &[
    "/system/fonts/NotoSansCJK-Regular.ttc",
    "/system/fonts/NotoSansSC-Regular.otf",
    "/system/fonts/NotoSansHans-Regular.otf",
    "/system/fonts/DroidSansFallback.ttf",
    "/system/fonts/Roboto-Regular.ttf",
];

fn push_unique_path(list: &mut Vec<std::path::PathBuf>, candidate: std::path::PathBuf) {
    if !list.iter().any(|existing| existing == &candidate) {
        list.push(candidate);
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn windows_font_candidates_from_env(
    system_root: Option<&std::ffi::OsStr>,
    windir: Option<&std::ffi::OsStr>,
    local_app_data: Option<&std::ffi::OsStr>,
) -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    for root in [system_root, windir].into_iter().flatten() {
        if !root.is_empty() {
            push_unique_path(&mut dirs, Path::new(root).join("Fonts"));
        }
    }
    push_unique_path(&mut dirs, std::path::PathBuf::from(r"C:\Windows\Fonts"));
    if let Some(local) = local_app_data.filter(|v| !v.is_empty()) {
        push_unique_path(
            &mut dirs,
            Path::new(local)
                .join("Microsoft")
                .join("Windows")
                .join("Fonts"),
        );
    }
    let mut out = Vec::new();
    for file in WINDOWS_FONT_FILENAMES {
        for dir in &dirs {
            push_unique_path(&mut out, dir.join(file));
        }
    }
    for raw in WINDOWS_FONT_CANDIDATES {
        push_unique_path(&mut out, std::path::PathBuf::from(raw));
    }
    out
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn macos_font_candidates_with_assets(assets_v2_root: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let direct_pingfang = Path::new("/System/Library/Fonts/PingFang.ttc");
    if direct_pingfang.exists() {
        push_unique_path(&mut out, direct_pingfang.to_path_buf());
    }
    // macOS Sonoma / Sequoia 将 PingFang.ttc 移至 AssetsV2 动态字体包目录
    for bucket in [
        "com_apple_MobileAsset_Font8",
        "com_apple_MobileAsset_Font7",
        "com_apple_MobileAsset_Font6",
    ] {
        let dir = assets_v2_root.join(bucket);
        if let Ok(entries) = std::fs::read_dir(&dir) {
            let mut subdirs: Vec<_> = entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("asset"))
                .collect();
            subdirs.sort();
            for asset in subdirs {
                let pf = asset.join("AssetData").join("PingFang.ttc");
                if pf.is_file() {
                    push_unique_path(&mut out, pf);
                }
            }
        }
    }
    for raw in MACOS_FONT_CANDIDATES {
        push_unique_path(&mut out, std::path::PathBuf::from(raw));
    }
    out
}

pub fn system_font_candidates() -> Vec<std::path::PathBuf> {
    #[cfg(target_os = "windows")]
    {
        windows_font_candidates_from_env(
            std::env::var_os("SystemRoot").as_deref(),
            std::env::var_os("WINDIR").as_deref(),
            std::env::var_os("LOCALAPPDATA").as_deref(),
        )
    }
    #[cfg(target_os = "macos")]
    {
        static MACOS_CANDIDATES: OnceLock<Vec<PathBuf>> = OnceLock::new();
        MACOS_CANDIDATES
            .get_or_init(|| {
                macos_font_candidates_with_assets(Path::new("/System/Library/AssetsV2"))
            })
            .clone()
    }
    #[cfg(target_os = "android")]
    {
        ANDROID_FONT_CANDIDATES
            .iter()
            .map(std::path::PathBuf::from)
            .collect()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "android")))]
    {
        LINUX_FONT_CANDIDATES
            .iter()
            .map(std::path::PathBuf::from)
            .collect()
    }
}

/// 字体合集里该用第几套字形。Noto / 思源 CJK 合集把日文排在第一套，“直、骨、令”等字会刻成日文写法，
/// 所以挑名字带 `CJK SC` 的简体那套；其他字体用第一套。
pub fn preferred_face_index(data: &[u8]) -> u32 {
    let count = ttf_parser::fonts_in_collection(data).unwrap_or(1);
    (0..count)
        .find(|&index| {
            Face::parse(data, index).is_ok_and(|face| {
                face.names().into_iter().any(|name| {
                    name.name_id == ttf_parser::name_id::FAMILY
                        && name
                            .to_string()
                            .is_some_and(|family| family.contains("CJK SC"))
                })
            })
        })
        .unwrap_or(0)
}

pub(crate) fn select_font_from_candidates(
    candidates: &[std::path::PathBuf],
    text: Option<&str>,
) -> Option<std::path::PathBuf> {
    let required_chars: Vec<char> = text
        .unwrap_or("")
        .chars()
        .filter(|ch| !matches!(ch, '\n' | '\r'))
        .map(|ch| if ch == '\t' { ' ' } else { ch })
        .collect();
    let mut first_valid: Option<std::path::PathBuf> = None;

    for path in candidates {
        let Ok(bytes) = load_font_bytes(path) else {
            continue;
        };
        let Ok(face) = Face::parse(&bytes, 0) else {
            continue;
        };
        if first_valid.is_none() {
            first_valid = Some(path.clone());
        }
        if required_chars.is_empty()
            || required_chars
                .iter()
                .all(|&ch| face.glyph_index(ch).is_some())
        {
            return Some(path.clone());
        }
    }
    first_valid
}

pub fn find_system_font() -> Option<std::path::PathBuf> {
    let candidates = system_font_candidates();
    select_font_from_candidates(&candidates, None)
}

pub fn find_system_font_for_text(text: &str) -> Option<std::path::PathBuf> {
    let candidates = system_font_candidates();
    select_font_from_candidates(&candidates, Some(text))
}

struct Builder {
    paths: Paths,
    current: Vec<Point>,
    scale: f64,
    tolerance: f64,
}

impl Builder {
    fn new(scale: f64, tolerance: f64) -> Self {
        Self {
            paths: Vec::new(),
            current: Vec::new(),
            scale,
            tolerance,
        }
    }

    fn finish(mut self) -> Paths {
        for path in &mut self.paths {
            dedupe_path(path);
        }
        if self.current.len() > 1 {
            dedupe_path(&mut self.current);
            self.paths.push(std::mem::take(&mut self.current));
        }
        self.paths
    }
}

fn subdivide_quad(p0: Point, p1: Point, p2: Point, tol: f64, depth: usize, out: &mut Vec<Point>) {
    let chord = (p2.0 - p0.0).hypot(p2.1 - p0.1);
    let dist = if chord < 1e-6 {
        (p1.0 - p0.0).hypot(p1.1 - p0.1)
    } else {
        ((p2.1 - p0.1) * p1.0 - (p2.0 - p0.0) * p1.1 + p2.0 * p0.1 - p2.1 * p0.0).abs() / chord
    };
    if dist <= tol || depth >= 10 {
        out.push(p2);
    } else {
        let p01 = ((p0.0 + p1.0) * 0.5, (p0.1 + p1.1) * 0.5);
        let p12 = ((p1.0 + p2.0) * 0.5, (p1.1 + p2.1) * 0.5);
        let p012 = ((p01.0 + p12.0) * 0.5, (p01.1 + p12.1) * 0.5);
        subdivide_quad(p0, p01, p012, tol, depth + 1, out);
        subdivide_quad(p012, p12, p2, tol, depth + 1, out);
    }
}

fn subdivide_cubic(
    p0: Point,
    p1: Point,
    p2: Point,
    p3: Point,
    tol: f64,
    depth: usize,
    out: &mut Vec<Point>,
) {
    let chord = (p3.0 - p0.0).hypot(p3.1 - p0.1);
    let (d1, d2) = if chord < 1e-6 {
        (
            (p1.0 - p0.0).hypot(p1.1 - p0.1),
            (p2.0 - p0.0).hypot(p2.1 - p0.1),
        )
    } else {
        let a = p3.1 - p0.1;
        let b = -(p3.0 - p0.0);
        let c = p3.0 * p0.1 - p3.1 * p0.0;
        (
            (a * p1.0 + b * p1.1 + c).abs() / chord,
            (a * p2.0 + b * p2.1 + c).abs() / chord,
        )
    };
    if (d1 <= tol && d2 <= tol) || depth >= 10 {
        out.push(p3);
    } else {
        let p01 = ((p0.0 + p1.0) * 0.5, (p0.1 + p1.1) * 0.5);
        let p12 = ((p1.0 + p2.0) * 0.5, (p1.1 + p2.1) * 0.5);
        let p23 = ((p2.0 + p3.0) * 0.5, (p2.1 + p3.1) * 0.5);
        let p012 = ((p01.0 + p12.0) * 0.5, (p01.1 + p12.1) * 0.5);
        let p123 = ((p12.0 + p23.0) * 0.5, (p12.1 + p23.1) * 0.5);
        let p0123 = ((p012.0 + p123.0) * 0.5, (p012.1 + p123.1) * 0.5);
        subdivide_cubic(p0, p01, p012, p0123, tol, depth + 1, out);
        subdivide_cubic(p0123, p123, p23, p3, tol, depth + 1, out);
    }
}

impl OutlineBuilder for Builder {
    fn move_to(&mut self, x: f32, y: f32) {
        if self.current.len() > 1 {
            self.paths.push(std::mem::take(&mut self.current));
        }
        self.current
            .push((x as f64 * self.scale, -y as f64 * self.scale));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.current
            .push((x as f64 * self.scale, -y as f64 * self.scale));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let p0 = *self.current.last().unwrap_or(&(0.0, 0.0));
        let p1 = (x1 as f64 * self.scale, -y1 as f64 * self.scale);
        let p2 = (x as f64 * self.scale, -y as f64 * self.scale);
        subdivide_quad(p0, p1, p2, self.tolerance, 0, &mut self.current);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let p0 = *self.current.last().unwrap_or(&(0.0, 0.0));
        let p1 = (x1 as f64 * self.scale, -y1 as f64 * self.scale);
        let p2 = (x2 as f64 * self.scale, -y2 as f64 * self.scale);
        let p3 = (x as f64 * self.scale, -y as f64 * self.scale);
        subdivide_cubic(p0, p1, p2, p3, self.tolerance, 0, &mut self.current);
    }
    fn close(&mut self) {
        if let Some(first) = self.current.first().copied()
            && self.current.last().copied() != Some(first)
        {
            self.current.push(first);
        }
    }
}

fn dedupe_path(path: &mut Vec<Point>) {
    path.dedup_by(|a, b| (a.0 - b.0).hypot(a.1 - b.1) <= 0.01);
    if path.len() > 1 {
        let first = path[0];
        if path
            .last()
            .is_some_and(|last| (last.0 - first.0).hypot(last.1 - first.1) <= 0.01)
        {
            path.pop();
        }
    }
}

pub fn glyph_outline(
    data: &[u8],
    face_index: u32,
    ch: char,
    height_mm: f64,
) -> Result<GlyphOutline, &'static str> {
    if !height_mm.is_finite() || height_mm <= 0.0 {
        return Err("font height must be positive");
    }
    let face = Face::parse(data, face_index).map_err(|_| "invalid font")?;
    let glyph = face.glyph_index(ch).ok_or("glyph is missing")?;
    let scale = height_mm / f64::from(face.units_per_em());
    let mut builder = Builder::new(scale, 0.02);
    face.outline_glyph(glyph, &mut builder)
        .ok_or("glyph has no outline")?;
    Ok(GlyphOutline {
        glyph_id: glyph.0,
        advance_units: face.glyph_hor_advance(glyph).unwrap_or(0),
        paths: builder.finish(),
    })
}

pub fn layout_text_file(
    path: impl AsRef<Path>,
    text: &str,
    height_mm: f64,
    spacing_mm: f64,
) -> Result<TextLayout, &'static str> {
    let data = load_font_bytes(path.as_ref()).map_err(|_| "font file cannot be read")?;
    layout_text(
        &data,
        preferred_face_index(&data),
        text,
        height_mm,
        spacing_mm,
    )
}

pub fn wrap_text_lines(
    face: &Face<'_>,
    text: &str,
    scale: f64,
    spacing_mm: f64,
    max_width_mm: Option<f64>,
) -> Vec<String> {
    let mut lines = Vec::new();
    for raw_line in text.split('\n') {
        let trimmed = raw_line.trim_end().replace('\t', " ");
        if trimmed.is_empty() {
            lines.push(String::new());
            continue;
        }
        if let Some(max_w) = max_width_mm
            && max_w > 0.0
        {
            let mut current_line = String::new();
            let mut current_w = 0.0;
            for ch in trimmed.chars() {
                let adv = face
                    .glyph_index(ch)
                    .and_then(|g| face.glyph_hor_advance(g))
                    .unwrap_or(0) as f64
                    * scale
                    + spacing_mm;
                if !current_line.is_empty() && current_w + adv > max_w {
                    lines.push(current_line);
                    current_line = ch.to_string();
                    current_w = adv;
                } else {
                    current_line.push(ch);
                    current_w += adv;
                }
            }
            if !current_line.is_empty() {
                lines.push(current_line);
            }
            continue;
        }
        lines.push(trimmed);
    }
    lines
}

pub fn layout_text_advanced(
    data: &[u8],
    face_index: u32,
    text: &str,
    options: &TextLayoutOptions,
) -> Result<TextLayout, &'static str> {
    if !options.height_mm.is_finite() || options.height_mm <= 0.0 {
        return Err("font height must be positive");
    }
    if !options.spacing_mm.is_finite() || options.spacing_mm < 0.0 {
        return Err("font spacing must be finite and nonnegative");
    }
    let face = Face::parse(data, face_index).map_err(|_| "invalid font")?;
    let scale = options.height_mm / f64::from(face.units_per_em());
    let em_line_height = (f64::from(face.ascender()) - f64::from(face.descender())
        + f64::from(face.line_gap()))
    .max(f64::from(face.units_per_em()))
        * scale;
    let line_height = em_line_height + options.height_mm * options.line_spacing_ratio;

    let lines = wrap_text_lines(&face, text, scale, options.spacing_mm, options.max_width_mm);
    let mut line_widths = Vec::new();
    for line in &lines {
        let mut lw = 0.0;
        for ch in line.chars() {
            if let Some(glyph) = face.glyph_index(ch) {
                lw += f64::from(face.glyph_hor_advance(glyph).unwrap_or(0)) * scale
                    + options.spacing_mm;
            }
        }
        line_widths.push(lw);
    }
    let max_line_width = line_widths.iter().copied().fold(0.0_f64, f64::max);

    let mut baseline = f64::from(face.ascender()) * scale;
    let mut paths = Vec::new();
    let mut glyphs = 0;

    for (line_idx, line) in lines.iter().enumerate() {
        let lw = line_widths[line_idx];
        let mut x = match options.alignment {
            TextAlignment::Left => 0.0,
            TextAlignment::Center => (max_line_width - lw) * 0.5,
            TextAlignment::Right => max_line_width - lw,
        };

        for ch in line.chars() {
            let glyph = face.glyph_index(ch).ok_or("glyph is missing")?;
            let mut builder = Builder::new(scale, 0.02);
            face.outline_glyph(glyph, &mut builder);
            for mut path in builder.finish() {
                for point in &mut path {
                    point.0 += x;
                    point.1 += baseline;
                }
                paths.push(path);
            }
            x += f64::from(face.glyph_hor_advance(glyph).unwrap_or(0)) * scale + options.spacing_mm;
            glyphs += 1;
        }
        baseline += line_height;
    }

    let min_x = paths.iter().flatten().map(|p| p.0).fold(0.0, f64::min);
    let min_y = paths.iter().flatten().map(|p| p.1).fold(0.0, f64::min);
    let max_x = paths
        .iter()
        .flatten()
        .map(|p| p.0)
        .fold(max_line_width, f64::max);
    let max_y = paths
        .iter()
        .flatten()
        .map(|p| p.1)
        .fold(line_height * lines.len().max(1) as f64, f64::max);

    for point in paths.iter_mut().flatten() {
        point.0 -= min_x;
        point.1 -= min_y;
    }

    Ok(TextLayout {
        paths,
        width: max_x - min_x,
        height: max_y - min_y,
        glyphs,
    })
}

pub fn layout_text(
    data: &[u8],
    face_index: u32,
    text: &str,
    height_mm: f64,
    spacing_mm: f64,
) -> Result<TextLayout, &'static str> {
    layout_text_advanced(
        data,
        face_index,
        text,
        &TextLayoutOptions {
            height_mm,
            spacing_mm,
            line_spacing_ratio: 0.0,
            max_width_mm: None,
            alignment: TextAlignment::Left,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_font_and_dimensions_are_rejected() {
        assert!(glyph_outline(&[], 0, 'A', 10.0).is_err());
        assert!(layout_text(&[], 0, "A", 0.0, 1.0).is_err());
    }

    #[test]
    fn tabs_use_space_advance_before_wrapping() {
        let data = include_bytes!("../../../tests/fixtures/fonts/geometry.ttf");
        let face = Face::parse(data, 0).unwrap();
        for width in [None, Some(12.0)] {
            let lines = |text| wrap_text_lines(&face, text, 0.01, 0.0, width);
            assert_eq!(lines("A\tg\nA"), lines("A g\nA"));
        }
    }

    #[test]
    fn fixture_layout_moves_baselines_and_contains_all_glyphs() {
        let data = include_bytes!("../../../tests/fixtures/fonts/geometry.ttf");
        let single = layout_text(data, 0, "A", 10.0, 0.0).unwrap();
        let multiple = layout_text(data, 0, "A\ng", 10.0, 0.0).unwrap();
        assert_eq!(multiple.glyphs, 2);
        assert_eq!(single.height, 12.0);
        assert_eq!(multiple.height, 24.0);
        assert!(multiple.paths.last().unwrap().iter().all(|p| p.1 > 12.0));
        for p in multiple.paths.iter().flatten() {
            assert!((0.0..=multiple.width).contains(&p.0));
            assert!((0.0..=multiple.height).contains(&p.1));
        }
        for height in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(layout_text(data, 0, "A", height, 0.0).is_err());
        }
        for spacing in [-1.0, f64::NAN, f64::INFINITY] {
            assert!(layout_text(data, 0, "A", 10.0, spacing).is_err());
        }

        let centered = layout_text_advanced(
            data,
            0,
            "A\nAA",
            &TextLayoutOptions {
                height_mm: 10.0,
                spacing_mm: 0.0,
                line_spacing_ratio: 0.2,
                max_width_mm: None,
                alignment: TextAlignment::Center,
            },
        )
        .unwrap();
        assert_eq!(centered.glyphs, 3);

        let wrapped = layout_text_advanced(
            data,
            0,
            "AAAA",
            &TextLayoutOptions {
                height_mm: 10.0,
                spacing_mm: 0.0,
                line_spacing_ratio: 0.0,
                max_width_mm: Some(15.0),
                alignment: TextAlignment::Left,
            },
        )
        .unwrap();
        assert_eq!(wrapped.glyphs, 4);
    }

    /// 用几何测试字体拼一个字体合集，每套只有家族名不同。
    fn collection_with_families(families: &[&str]) -> Vec<u8> {
        let base = include_bytes!("../../../tests/fixtures/fonts/geometry.ttf");
        let u16_at = |at: usize| u16::from_be_bytes([base[at], base[at + 1]]);
        let u32_at = |at: usize| u32::from_be_bytes(base[at..at + 4].try_into().unwrap());
        let mut out = b"ttcf\0\x01\0\0".to_vec();
        out.extend((families.len() as u32).to_be_bytes());
        let offsets_at = out.len();
        out.resize(offsets_at + 4 * families.len(), 0);
        for (index, family) in families.iter().enumerate() {
            let utf16: Vec<u8> = family.encode_utf16().flat_map(u16::to_be_bytes).collect();
            let mut name = Vec::new();
            // 版本 0、1 条记录、字符串从 18 开始；记录：Windows / Unicode BMP / 英文 / 家族名
            for value in [0, 1, 18, 3, 1, 0x409, 1, utf16.len() as u16, 0] {
                name.extend(u16::to_be_bytes(value));
            }
            name.extend(&utf16);
            let mut tables: Vec<([u8; 4], Vec<u8>)> = (0..usize::from(u16_at(4)))
                .map(|table| 12 + 16 * table)
                .map(|at| {
                    let start = u32_at(at + 8) as usize;
                    let len = u32_at(at + 12) as usize;
                    (
                        base[at..at + 4].try_into().unwrap(),
                        base[start..start + len].to_vec(),
                    )
                })
                .filter(|(tag, _)| tag != b"name")
                .collect();
            tables.push((*b"name", name));
            tables.sort_by_key(|(tag, _)| *tag);

            let directory = out.len();
            out[offsets_at + 4 * index..offsets_at + 4 * index + 4]
                .copy_from_slice(&(directory as u32).to_be_bytes());
            out.extend(&base[..4]);
            out.extend((tables.len() as u16).to_be_bytes());
            out.extend([0; 6]);
            let mut data_at = directory + 12 + 16 * tables.len();
            for (tag, data) in &tables {
                out.extend(tag);
                out.extend([0; 4]);
                out.extend((data_at as u32).to_be_bytes());
                out.extend((data.len() as u32).to_be_bytes());
                data_at += data.len().next_multiple_of(4);
            }
            for (_, data) in &tables {
                out.extend(data);
                out.resize(out.len().next_multiple_of(4), 0);
            }
        }
        out
    }

    #[test]
    fn cjk_collections_use_the_simplified_chinese_face() {
        let noto = collection_with_families(&[
            "Noto Sans CJK JP",
            "Noto Sans CJK KR",
            "Noto Sans CJK SC",
            "Noto Sans CJK TC",
        ]);
        assert_eq!(preferred_face_index(&noto), 2);
        assert!(layout_text(&noto, 2, "A", 10.0, 0.0).is_ok());

        let other = collection_with_families(&["Heiti TC", "Heiti SC"]);
        assert_eq!(preferred_face_index(&other), 0, "其他合集不改原来的字形");
        let single = include_bytes!("../../../tests/fixtures/fonts/geometry.ttf");
        assert_eq!(preferred_face_index(single), 0);
    }

    #[test]
    fn cross_device_font_candidates_cover_custom_windir_macos_assets_v2_and_glyph_coverage() {
        let win_candidates = windows_font_candidates_from_env(
            Some(std::ffi::OsStr::new(r"D:\Windows")),
            None,
            Some(std::ffi::OsStr::new(r"D:\Users\demo\AppData\Local")),
        );
        // 期望路径按宿主分隔符拼接：Windows 上与 `D:\Windows\Fonts\simhei.ttf` 等字面量完全一致，
        // macOS / Linux 上 `join` 使用 `/`，避免测试因宿主平台而误报。
        let custom_fonts = Path::new(r"D:\Windows").join("Fonts");
        let user_fonts = Path::new(r"D:\Users\demo\AppData\Local")
            .join("Microsoft")
            .join("Windows")
            .join("Fonts");
        assert_eq!(
            win_candidates.first(),
            Some(&custom_fonts.join("simhei.ttf"))
        );
        assert!(
            win_candidates
                .iter()
                .any(|p| p == &custom_fonts.join("arial.ttf"))
        );
        assert!(
            win_candidates
                .iter()
                .any(|p| p == &user_fonts.join("msyh.ttc"))
        );
        #[cfg(windows)]
        assert_eq!(
            win_candidates.first().and_then(|p| p.to_str()),
            Some(r"D:\Windows\Fonts\simhei.ttf")
        );

        let mut stamp = [0u8; 8];
        getrandom::fill(&mut stamp).unwrap();
        let hex: String = stamp.iter().map(|b| format!("{b:02x}")).collect();
        let temp = std::env::temp_dir().join(format!("moss-font-test-{hex}"));
        let asset_pf = temp
            .join("com_apple_MobileAsset_Font7")
            .join("demo.asset")
            .join("AssetData")
            .join("PingFang.ttc");
        std::fs::create_dir_all(asset_pf.parent().unwrap()).unwrap();
        let fixture_bytes = include_bytes!("../../../tests/fixtures/fonts/geometry.ttf");
        std::fs::write(&asset_pf, fixture_bytes).unwrap();

        let mac_candidates = macos_font_candidates_with_assets(&temp);
        assert!(
            mac_candidates.iter().any(|p| p == &asset_pf),
            "macOS Sonoma/Sequoia AssetsV2 PingFang.ttc 应被发现"
        );

        let broken_font = temp.join("corrupted.ttf");
        std::fs::write(&broken_font, b"not-a-real-font").unwrap();
        let valid_font = temp.join("geometry.ttf");
        std::fs::write(&valid_font, fixture_bytes).unwrap();
        let candidates = vec![temp.join("missing.ttf"), broken_font, valid_font.clone()];

        assert_eq!(
            select_font_from_candidates(&candidates, Some("A")).as_ref(),
            Some(&valid_font)
        );
        assert_eq!(
            select_font_from_candidates(&candidates, Some("缺字兜底")).as_ref(),
            Some(&valid_font),
            "没有任何字体完整覆盖时仍应回退首个合法字体文件"
        );

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn load_font_bytes_caches_same_file_and_invalidates_on_change() {
        let mut stamp = [0u8; 8];
        getrandom::fill(&mut stamp).unwrap();
        let hex: String = stamp.iter().map(|b| format!("{b:02x}")).collect();
        let temp = std::env::temp_dir().join(format!("moss-font-cache-{hex}"));
        std::fs::create_dir_all(&temp).unwrap();
        let path = temp.join("sample.ttf");
        let original = include_bytes!("../../../tests/fixtures/fonts/geometry.ttf");
        std::fs::write(&path, original).unwrap();

        let first = load_font_bytes(&path).unwrap();
        let second = load_font_bytes(&path).unwrap();
        assert!(
            Arc::ptr_eq(&first, &second),
            "同合法字体未变化时应复用缓存 Arc 避免重复读盘"
        );
        assert_eq!(&*first, original);

        // 文件长度变化时必须自动失效、释放旧项并读取新字节
        let mut updated = original.to_vec();
        updated.extend_from_slice(&[0u8; 16]);
        std::fs::write(&path, &updated).unwrap();
        let third = load_font_bytes(&path).unwrap();
        assert!(!Arc::ptr_eq(&first, &third));
        assert_eq!(&*third, updated.as_slice());

        // 损坏/非字体文件不得常驻缓存
        let invalid = temp.join("broken.ttf");
        std::fs::write(&invalid, b"not-a-valid-ttf").unwrap();
        let bad1 = load_font_bytes(&invalid).unwrap();
        let bad2 = load_font_bytes(&invalid).unwrap();
        assert!(!Arc::ptr_eq(&bad1, &bad2), "非法字体不得驻留缓存");

        // 已缓存的合法路径被覆写为损坏文件后，必须清理旧缓存条目并随后重新加载恢复
        std::fs::write(&path, b"corrupted-font-bytes").unwrap();
        let corrupted = load_font_bytes(&path).unwrap();
        assert_eq!(&*corrupted, b"corrupted-font-bytes");
        std::fs::write(&path, original).unwrap();
        let restored = load_font_bytes(&path).unwrap();
        assert!(
            !Arc::ptr_eq(&third, &restored),
            "被损坏覆写淘汰后的旧 Arc 不得残留在缓存中"
        );

        // 真 LRU：热点字体持续命中后，插入超过 FONT_CACHE_MAX_ENTRIES 个新字体时不应被先逐出
        let hot_path = temp.join("hot-00.ttf");
        std::fs::write(&hot_path, original).unwrap();
        let hot_first = load_font_bytes(&hot_path).unwrap();
        let cold_path = temp.join("cold-01.ttf");
        std::fs::write(&cold_path, original).unwrap();
        let cold_first = load_font_bytes(&cold_path).unwrap();
        for idx in 0..FONT_CACHE_MAX_ENTRIES {
            // 每轮触碰 hot_path 刷新其 last_used
            let hit = load_font_bytes(&hot_path).unwrap();
            assert!(Arc::ptr_eq(&hot_first, &hit));
            let filler = temp.join(format!("filler-{idx:02}.ttf"));
            std::fs::write(&filler, original).unwrap();
            let _ = load_font_bytes(&filler).unwrap();
        }
        let hot_after = load_font_bytes(&hot_path).unwrap();
        assert!(
            Arc::ptr_eq(&hot_first, &hot_after),
            "真 LRU 应保留持续命中的热点字体"
        );
        let cold_after = load_font_bytes(&cold_path).unwrap();
        assert!(
            !Arc::ptr_eq(&cold_first, &cold_after),
            "最久未使用的冷字体应已被逐出"
        );

        let _ = std::fs::remove_dir_all(&temp);
    }
}
