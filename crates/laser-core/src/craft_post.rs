//! 创作画板 AI 生图的确定性后处理（设计文档 `docs/integration/draw-ai-design.md` §1.2 / §2.2 / §2.3 / §2.6，DA-03a / DA-03b）。
//!
//! 只做纯算法：限尺寸解码、白边裁切、按落画布尺寸重采样、Otsu 二值化、去小孤岛与小针孔、
//! 镂空掉块统计、形态学加粗 / 变细 / 补断线、外扩切割框（可选顶部挂孔）。
//! 不联网、不读写文件；图片编码成数据 URL 由 `laser-api` 负责。
//! 二值结果约定 0 = 黑（出光 / 前景），255 = 白（不出光 / 背景），与现有光栅链路一致。

use std::fmt;
use std::io::Cursor;

use image::{GrayImage, ImageBuffer, ImageReader, Luma};
use imageproc::distance_transform::{Norm, euclidean_squared_distance_transform};
use imageproc::morphology::{dilate, erode, open};
use imageproc::region_labelling::{Connectivity, connected_components};
use laser_contracts::draw_ai::{
    CraftPostStats, DRAW_AI_CUT_FRAME_OFFSET_MM, DRAW_AI_HANG_HOLE_DIAMETER_MM,
    DRAW_AI_MAX_INPUT_LONG_SIDE_PX, DRAW_AI_MAX_MORPH_RADIUS_PX, DRAW_AI_MAX_OUTPUT_LONG_SIDE_PX,
};
use laser_contracts::geometry::{Paths, Point};

use crate::image::{crop, otsu_threshold, resize_area, resize_darkest, threshold};
use crate::image_job::flatten_on_white;
use crate::trace::{douglas_peucker, downsample_closed_path, trace_binary};

/// 非二值预设裁白边时视为“白”的灰度下限（AI 图的底色常是 245～254 的米白）。
/// 图片抖动、网点与变功率灰度清白底也用这条线（`image_job`）。
pub const NEAR_WHITE_LEVEL: u8 = 245;
/// 重采样时相对“落画布长边 × 每毫米像素数”的过采样倍数（§2.6 约 2 倍余量）。
pub const OVERSAMPLE: f64 = 2.0;
/// 默认去杂点面积（mm²）：约 0.45 mm 见方以下的黑点或白针孔视为噪点。
pub const DEFAULT_MIN_ISLAND_MM2: f64 = 0.2;
/// 裁白边时忽略的孤立小点面积上限（检测图像素）。只防单个噪点撑大边界，不会裁掉有意义的内容。
const TRIM_SPECK_MAX_PX: u32 = 4;
/// 裁白边检测图的最大长边；更大的图先缩小再找边界，省内存。
const TRIM_DETECT_MAX_LONG_PX: u32 = 1024;
/// 裁白边后四周保留的白边占长边比例（至少 2 像素），避免描边贴着图片边缘。
const TRIM_MARGIN_RATIO: f64 = 0.02;
/// 形态学操作前把输入当二值图读的分界：灰度大于此值算白。
const BINARY_MID_LEVEL: u8 = 127;
/// 切割外框工作栅格（含外扩与挂孔余量）的最大长边；外框不需要高分辨率，控制内存与耗时。
const CUT_FRAME_WORK_MAX_LONG_PX: u32 = 1024;
/// 工作栅格四周在外扩与挂孔之外再留的余量（mm）。
const CUT_FRAME_MARGIN_MM: f64 = 1.0;
/// 外框轮廓简化容差（mm，至少半个工作像素）。
const CUT_FRAME_SIMPLIFY_MM: f64 = 0.05;
/// 每条外框路径的节点上限（简化后仍超出时均匀抽稀）。
pub const CUT_FRAME_POINT_BUDGET: usize = 800;
/// 挂孔边缘离雕刻内容的最小距离（mm；外扩距离更大时取外扩距离）。
const HANG_HOLE_MIN_CLEARANCE_MM: f64 = 1.0;
/// 挂孔外侧的最小壁厚（mm；外扩距离更大时取外扩距离），太薄挂绳会拉断。
const HANG_HOLE_MIN_WALL_MM: f64 = 1.5;
/// 挂孔圆用多边形逼近时允许的弦高误差（mm）。
const HANG_HOLE_CHORD_TOLERANCE_MM: f64 = 0.02;

/// 后处理失败原因；`Display` 是给用户看的简短中文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CraftPostError {
    /// 参数不合法（内部调用错误，正常请求已在契约层校验）。
    InvalidOptions(&'static str),
    /// 不是能识别的 PNG / JPEG / WebP 图片。
    UnsupportedImage,
    /// 图片像素超过上限（先读头部判断，不解码）。
    ImageTooLarge { width: u32, height: u32 },
    /// 整张图是空白，没有可雕刻的内容。
    Blank,
    /// 变细或去杂点后没有剩下任何内容。
    NothingLeft,
}

impl fmt::Display for CraftPostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOptions(detail) => write!(f, "后处理参数不合法：{detail}"),
            Self::UnsupportedImage => f.write_str("图片格式无法识别，只支持 PNG、JPEG、WebP"),
            Self::ImageTooLarge { width, height } => write!(
                f,
                "图片太大（{width}×{height}），长边不能超过 {DRAW_AI_MAX_INPUT_LONG_SIDE_PX} 像素"
            ),
            Self::Blank => f.write_str("图片是空白的，没有可雕刻的内容"),
            Self::NothingLeft => {
                f.write_str("处理后没有剩下可雕刻的内容，请把变细程度或去杂点强度调小")
            }
        }
    }
}

impl std::error::Error for CraftPostError {}

/// 限尺寸解码：先读头部拿宽高，长边超过 [`DRAW_AI_MAX_INPUT_LONG_SIDE_PX`] 直接拒绝；
/// 只接受 PNG / JPEG / WebP；透明像素按白色（不出光）合成后转灰度。
pub fn decode_limited(bytes: &[u8]) -> Result<GrayImage, CraftPostError> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| CraftPostError::UnsupportedImage)?;
    match reader.format() {
        Some(image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::WebP) => {}
        _ => return Err(CraftPostError::UnsupportedImage),
    }
    let (width, height) = reader
        .into_dimensions()
        .map_err(|_| CraftPostError::UnsupportedImage)?;
    if width == 0 || height == 0 {
        return Err(CraftPostError::UnsupportedImage);
    }
    if width.max(height) > DRAW_AI_MAX_INPUT_LONG_SIDE_PX {
        return Err(CraftPostError::ImageTooLarge { width, height });
    }
    let decoded = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| CraftPostError::UnsupportedImage)?
        .decode()
        .map_err(|_| CraftPostError::UnsupportedImage)?;
    Ok(flatten_on_white(&decoded))
}

/// 一次清理的参数。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CleanOptions {
    /// 是否二值化（`CraftStylePreset::is_binary`）。
    pub binary: bool,
    /// 手动阈值；`None` 用 Otsu。只在二值化时生效。
    pub threshold: Option<u8>,
    /// 去杂点面积（输出图像素）；`None` 按 [`DEFAULT_MIN_ISLAND_MM2`] 换算。只在二值化时生效。
    pub min_area_px: Option<u32>,
    /// 计划落画布的长边（mm）。
    pub target_long_side_mm: f64,
    /// `image` 层每毫米像素数（由行距换算）。
    pub px_per_mm: f64,
}

impl CleanOptions {
    fn validate(&self) -> Result<(), CraftPostError> {
        if !self.target_long_side_mm.is_finite() || self.target_long_side_mm <= 0.0 {
            return Err(CraftPostError::InvalidOptions(
                "target_long_side_mm 必须是正数",
            ));
        }
        if !self.px_per_mm.is_finite() || !(1.0..=50.0).contains(&self.px_per_mm) {
            return Err(CraftPostError::InvalidOptions("px_per_mm 应在 1～50"));
        }
        Ok(())
    }
}

/// 一次清理的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct CleanOutput {
    /// 处理后的灰度图；二值化时只含 0 / 255。
    pub image: GrayImage,
    /// 实际使用的阈值（只在二值化时有值）。
    pub threshold_used: Option<u8>,
    /// 实际使用的去杂点面积（输出图像素，只在二值化时有值）。
    pub min_area_px_used: Option<u32>,
    /// 是否裁掉了白边。
    pub trimmed: bool,
    /// 原图像素不够：放到目标尺寸后低于每毫米像素数要求（§2.6 提示“分辨率不够”）。
    pub low_resolution: bool,
    pub stats: CraftPostStats,
}

/// AI 生图与本地重调共用的清理流程：裁白边 → 重采样 → （二值预设）二值化 → 去小孤岛与小针孔。
pub fn clean(gray: &GrayImage, options: CleanOptions) -> Result<CleanOutput, CraftPostError> {
    options.validate()?;
    if gray.width() == 0 || gray.height() == 0 {
        return Err(CraftPostError::Blank);
    }
    let threshold_used = options
        .binary
        .then(|| options.threshold.unwrap_or_else(|| binary_threshold(gray)));
    let content_level = threshold_used.unwrap_or(NEAR_WHITE_LEVEL);
    let bounds = content_bounds(gray, content_level).ok_or(CraftPostError::Blank)?;
    let full = Bounds {
        x: 0,
        y: 0,
        width: gray.width(),
        height: gray.height(),
    };
    let padded = bounds.padded(gray.width(), gray.height());
    let trimmed = padded != full;
    let cropped = if trimmed {
        crop(gray, padded.x, padded.y, padded.width, padded.height)
    } else {
        gray.clone()
    };

    let needed_long_px = options.target_long_side_mm * options.px_per_mm;
    let (out_w, out_h) = output_dimensions(cropped.width(), cropped.height(), needed_long_px);
    let low_resolution = f64::from(cropped.width().max(cropped.height())) < needed_long_px.floor();
    let resampled = if (out_w, out_h) == cropped.dimensions() {
        cropped
    } else {
        resize_area(&cropped, out_w, out_h)
    };

    let Some(level) = threshold_used else {
        return Ok(CleanOutput {
            image: resampled,
            threshold_used: None,
            min_area_px_used: None,
            trimmed,
            low_resolution,
            stats: CraftPostStats::default(),
        });
    };

    let mut binary = threshold(&resampled, level);
    let out_px_per_mm = f64::from(out_w.max(out_h)) / options.target_long_side_mm;
    let min_area = options
        .min_area_px
        .unwrap_or_else(|| default_min_area_px(out_px_per_mm));
    let removed_black = remove_small_components(&mut binary, Ink::Black, min_area);
    let removed_white = remove_small_components(&mut binary, Ink::White, min_area);
    let island_count = count_components(&binary, Ink::Black);
    if island_count == 0 {
        return Err(CraftPostError::Blank);
    }
    let dropout_count = count_dropouts(&binary);
    Ok(CleanOutput {
        image: binary,
        threshold_used: Some(level),
        min_area_px_used: Some(min_area),
        trimmed,
        low_resolution,
        stats: CraftPostStats {
            island_count,
            removed_island_count: removed_black + removed_white,
            dropout_count,
        },
    })
}

/// 纯黑白输入缩小后的分界：一个输出像素里墨色占到约 1/4 就算黑，1 像素细线跨两格时也不会丢。
const BINARY_INPUT_LEVEL: u8 = 191;

/// 自动阈值：Otsu；图本来就是纯黑白时 Otsu 会落在 0 或 255 附近，缩小后被细线变成的灰点会全判成白，
/// 这时改用 [`BINARY_INPUT_LEVEL`]。
fn binary_threshold(gray: &GrayImage) -> u8 {
    let level = otsu_threshold(gray);
    if level <= 1 || level >= 254 {
        BINARY_INPUT_LEVEL
    } else {
        level
    }
}

/// 按物理面积换算的默认去杂点像素数（至少 2 像素）。
pub fn default_min_area_px(px_per_mm: f64) -> u32 {
    let px = DEFAULT_MIN_ISLAND_MM2 * px_per_mm * px_per_mm;
    if px.is_finite() {
        (px.ceil() as u32).max(2)
    } else {
        2
    }
}

/// 输出尺寸：长边取“需要像素 × 过采样”，不超过 [`DRAW_AI_MAX_OUTPUT_LONG_SIDE_PX`]；原图更小时不放大。
pub fn output_dimensions(width: u32, height: u32, needed_long_px: f64) -> (u32, u32) {
    let long = width.max(height);
    if long == 0 {
        return (width, height);
    }
    let wanted = (needed_long_px * OVERSAMPLE).ceil();
    let cap = f64::from(DRAW_AI_MAX_OUTPUT_LONG_SIDE_PX);
    let target = if wanted.is_finite() {
        wanted.min(cap)
    } else {
        cap
    };
    if f64::from(long) <= target {
        return (width, height);
    }
    let scale = target / f64::from(long);
    let scaled = |v: u32| ((f64::from(v) * scale).round() as u32).max(1);
    (scaled(width), scaled(height))
}

/// 二值图里的“墨色”：黑 = 前景孤岛，白 = 前景里的针孔（以及背景）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    Black,
    White,
}

impl Ink {
    fn value(self) -> u8 {
        match self {
            Self::Black => 0,
            Self::White => 255,
        }
    }

    fn other(self) -> u8 {
        255 - self.value()
    }

    /// 黑色前景按 8 连通（斜角相接算一块），白色按 4 连通，保证两者拓扑互补。
    fn connectivity(self) -> Connectivity {
        match self {
            Self::Black => Connectivity::Eight,
            Self::White => Connectivity::Four,
        }
    }
}

/// 统计二值图里某种颜色的连通块数。
pub fn count_components(binary: &GrayImage, ink: Ink) -> u32 {
    let labels = connected_components(binary, ink.connectivity(), Luma([ink.other()]));
    labels.as_raw().iter().copied().max().unwrap_or(0)
}

/// 某色连通块的标签图与每块的面积、是否接触图片边缘（下标即标签，0 是另一色）。
struct Components {
    labels: ImageBuffer<Luma<u32>, Vec<u32>>,
    area: Vec<u32>,
    touches_edge: Vec<bool>,
}

fn components(binary: &GrayImage, ink: Ink) -> Components {
    let (w, h) = binary.dimensions();
    let labels = connected_components(binary, ink.connectivity(), Luma([ink.other()]));
    let max_label = labels.as_raw().iter().copied().max().unwrap_or(0) as usize;
    let mut area = vec![0_u32; max_label + 1];
    let mut touches_edge = vec![false; max_label + 1];
    for (index, &label) in labels.as_raw().iter().enumerate() {
        if label == 0 {
            continue;
        }
        let label = label as usize;
        area[label] = area[label].saturating_add(1);
        let x = index as u32 % w;
        let y = index as u32 / w;
        if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
            touches_edge[label] = true;
        }
    }
    Components {
        labels,
        area,
        touches_edge,
    }
}

/// 把面积小于 `min_area_px` 的某色连通块涂成另一色，返回去掉的块数。
/// 白色时跳过接触图片边缘的块（那是背景，不是针孔）。
pub fn remove_small_components(binary: &mut GrayImage, ink: Ink, min_area_px: u32) -> u32 {
    if min_area_px <= 1 {
        return 0;
    }
    let found = components(binary, ink);
    let drop: Vec<bool> = (0..found.area.len())
        .map(|label| {
            label != 0
                && found.area[label] < min_area_px
                && !(ink == Ink::White && found.touches_edge[label])
        })
        .collect();
    let removed = drop.iter().filter(|&&d| d).count() as u32;
    if removed > 0 {
        let fill = ink.other();
        for (pixel, &label) in binary.iter_mut().zip(found.labels.as_raw()) {
            if drop[label as usize] {
                *pixel = fill;
            }
        }
    }
    removed
}

/// 沿剪影切割时会掉出来的内部块数：不接触图片边缘的白色 4 连通块（内孔，如字母 O 的中间）。
/// 每个内孔（连同其中再包着的前景）切下后都会掉出来。与 `trace_binary` 的 `is_hole` 轮廓一一对应，
/// 但用连通域标记，不受描摹的像素上限约束。
pub fn count_dropouts(binary: &GrayImage) -> u32 {
    let found = components(binary, Ink::White);
    found
        .touches_edge
        .iter()
        .skip(1)
        .filter(|&&edge| !edge)
        .count() as u32
}

/// 中心线骨架：短于此长度（mm）、一端悬空一端接在分叉上的小枝视为毛刺剪掉（参考 KDRAW 的剪枝）。
pub const CENTERLINE_SPUR_MM: f64 = 0.6;
/// 中心线折线简化容差（mm，至少 0.7 像素）。
const CENTERLINE_SIMPLIFY_MM: f64 = 0.05;
/// 中心线短于此长度（mm）的孤立小段视为噪点丢掉。
const CENTERLINE_MIN_PATH_MM: f64 = 0.3;
/// 中心线总节点上限，防止极端图片生成超大矢量。
pub const CENTERLINE_POINT_BUDGET: usize = 40_000;

/// 线稿中心线（DA-13，消除“粗线描边变双线”）：Zhang-Suen 细化成单像素骨架（思路同 LingDong-/skeleton-tracing，MIT），
/// 剪掉短毛刺，再按端点 / 分叉点把骨架拆成折线并简化。坐标为像素中心（与 `trace_binary` 一致），
/// 调用方按 `px_per_mm` 换成毫米。输入先按中灰分界当二值图读，黑色是线条。
pub fn centerline(gray: &GrayImage, px_per_mm: f64) -> Result<Paths, CraftPostError> {
    if !px_per_mm.is_finite() || px_per_mm <= 0.0 {
        return Err(CraftPostError::InvalidOptions("px_per_mm 必须是正数"));
    }
    let binary = threshold(gray, BINARY_MID_LEVEL);
    let (w, h) = binary.dimensions();
    if ink_bounds(&binary).is_none() {
        return Err(CraftPostError::Blank);
    }
    // 大面积实心块不是线稿，细化又慢又没意义：墨色超过一半直接拒绝
    let ink_pixels = binary.as_raw().iter().filter(|&&p| p == 0).count();
    if ink_pixels * 2 > binary.as_raw().len() {
        return Err(CraftPostError::InvalidOptions(
            "图里大块实心太多，不像线稿，不能转成单线矢量",
        ));
    }
    // 四周补 1 像素空白，邻域查询不越界
    let (gw, gh) = (w as usize + 2, h as usize + 2);
    let mut grid = vec![false; gw * gh];
    for (x, y, p) in binary.enumerate_pixels() {
        grid[(y as usize + 1) * gw + x as usize + 1] = p.0[0] == 0;
    }
    zhang_suen(&mut grid, gw, gh);
    let spur_px = (CENTERLINE_SPUR_MM * px_per_mm).max(2.0);
    prune_spurs(&mut grid, gw, gh, spur_px);
    let raw = skeleton_paths(&grid, gw, gh);
    let tolerance = (CENTERLINE_SIMPLIFY_MM * px_per_mm).max(0.7);
    let min_len = CENTERLINE_MIN_PATH_MM * px_per_mm;
    let mut paths = Vec::with_capacity(raw.len());
    let mut total = 0;
    for path in raw {
        let length: f64 = path
            .windows(2)
            .map(|p| (p[1].0 - p[0].0).hypot(p[1].1 - p[0].1))
            .sum();
        if path.len() < 2 || length < min_len {
            continue;
        }
        // 去掉补边的 1 像素偏移
        let shifted: Vec<Point> = path.iter().map(|&(x, y)| (x - 1.0, y - 1.0)).collect();
        let simplified = douglas_peucker(&shifted, tolerance)
            .map_err(|_| CraftPostError::InvalidOptions("中心线简化失败"))?;
        total += simplified.len();
        if total > CENTERLINE_POINT_BUDGET {
            return Err(CraftPostError::InvalidOptions(
                "线条太多太碎，转成单线矢量会过大，请保留为图片",
            ));
        }
        paths.push(simplified);
    }
    if paths.is_empty() {
        return Err(CraftPostError::NothingLeft);
    }
    Ok(paths)
}

const NEIGHBORS: [(isize, isize); 8] = [
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
];

fn neighbor_index(i: usize, gw: usize, (dx, dy): (isize, isize)) -> usize {
    (i as isize + dy * gw as isize + dx) as usize
}

/// Zhang-Suen 细化（两个子迭代交替，直到没有像素再被删）。`grid` 四周已有 1 像素空白。
fn zhang_suen(grid: &mut [bool], gw: usize, gh: usize) {
    loop {
        let mut changed = false;
        for step in 0..2 {
            let mut remove = Vec::new();
            for y in 1..gh - 1 {
                for x in 1..gw - 1 {
                    let i = y * gw + x;
                    if !grid[i] {
                        continue;
                    }
                    // P2..P9：上、右上、右、右下、下、左下、左、左上
                    let p: [bool; 8] =
                        std::array::from_fn(|k| grid[neighbor_index(i, gw, NEIGHBORS[k])]);
                    let b = p.iter().filter(|&&v| v).count();
                    if !(2..=6).contains(&b) {
                        continue;
                    }
                    let a = (0..8).filter(|&k| !p[k] && p[(k + 1) % 8]).count();
                    if a != 1 {
                        continue;
                    }
                    let (p2, p4, p6, p8) = (p[0], p[2], p[4], p[6]);
                    let ok = if step == 0 {
                        !(p2 && p4 && p6) && !(p4 && p6 && p8)
                    } else {
                        !(p2 && p4 && p8) && !(p2 && p6 && p8)
                    };
                    if ok {
                        remove.push(i);
                    }
                }
            }
            changed |= !remove.is_empty();
            for i in remove {
                grid[i] = false;
            }
        }
        if !changed {
            break;
        }
    }
}

/// 骨架像素的类别：按 8 邻域里 0→1 的跳变次数（交叉数）判断，楼梯形斜线上的拐角不会被误当成分叉。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SkelKind {
    Isolated,
    End,
    Line,
    Junction,
}

fn skel_kind(grid: &[bool], gw: usize, i: usize) -> SkelKind {
    let p: [bool; 8] = std::array::from_fn(|k| grid[neighbor_index(i, gw, NEIGHBORS[k])]);
    if !p.iter().any(|&v| v) {
        return SkelKind::Isolated;
    }
    let crossings = (0..8).filter(|&k| !p[k] && p[(k + 1) % 8]).count();
    match crossings {
        0 | 1 => SkelKind::End,
        2 => SkelKind::Line,
        _ => SkelKind::Junction,
    }
}

/// 邻居遍历顺序：先上下左右再斜角，沿楼梯形斜线走时不跳过像素。
const WALK_ORDER: [(isize, isize); 8] = [
    (0, -1),
    (1, 0),
    (0, 1),
    (-1, 0),
    (1, -1),
    (1, 1),
    (-1, 1),
    (-1, -1),
];

fn step_length(a: usize, b: usize, gw: usize) -> f64 {
    let d = (a as isize - b as isize).unsigned_abs();
    if d == 1 || d == gw {
        1.0
    } else {
        std::f64::consts::SQRT_2
    }
}

/// 剪毛刺：从每个端点沿骨架走，不到 `spur_px` 就挨到分叉点时删掉走过的这段（分叉点保留）。
/// 走到头没碰到分叉的是一整条短线（真实笔画），不剪。只剪一轮，避免把主干一点点啃短。
fn prune_spurs(grid: &mut [bool], gw: usize, gh: usize, spur_px: f64) {
    let endpoints: Vec<usize> = (gw..gw * (gh - 1))
        .filter(|&i| grid[i] && skel_kind(grid, gw, i) == SkelKind::End)
        .collect();
    let mut to_remove = Vec::new();
    for start in endpoints {
        let mut chain = vec![start];
        let mut current = start;
        let mut length = 0.0;
        loop {
            let candidates: Vec<usize> = WALK_ORDER
                .iter()
                .map(|&d| neighbor_index(current, gw, d))
                .filter(|&n| grid[n] && !chain.contains(&n))
                .collect();
            if candidates.is_empty() {
                break;
            }
            if candidates
                .iter()
                .any(|&n| skel_kind(grid, gw, n) == SkelKind::Junction)
            {
                if length < spur_px {
                    to_remove.extend(chain);
                }
                break;
            }
            let next = candidates[0];
            length += step_length(current, next, gw);
            if length >= spur_px {
                break;
            }
            chain.push(next);
            current = next;
        }
    }
    for i in to_remove {
        grid[i] = false;
    }
}

/// 骨架拆成折线：从端点与分叉点出发沿未走过的像素走到下一个端点 / 分叉点；剩下的闭环单独成条。
fn skeleton_paths(grid: &[bool], gw: usize, gh: usize) -> Vec<Vec<Point>> {
    let point = |i: usize| ((i % gw) as f64, (i / gw) as f64);
    let kinds: Vec<Option<SkelKind>> = (0..gw * gh)
        .map(|i| (grid[i] && i >= gw && i < gw * (gh - 1)).then(|| skel_kind(grid, gw, i)))
        .collect();
    let is_node = |i: usize| {
        matches!(
            kinds[i],
            Some(SkelKind::End | SkelKind::Junction | SkelKind::Isolated)
        )
    };
    let mut visited = vec![false; gw * gh];
    let mut used_links = std::collections::HashSet::new();
    let mut paths = Vec::new();
    let pixels: Vec<usize> = (0..gw * gh).filter(|&i| kinds[i].is_some()).collect();
    for &start in pixels.iter().filter(|&&i| is_node(i)) {
        if kinds[start] == Some(SkelKind::Isolated) {
            let (x, y) = point(start);
            paths.push(vec![(x, y), (x + 0.5, y)]);
            continue;
        }
        for d in WALK_ORDER {
            let first = neighbor_index(start, gw, d);
            if kinds[first].is_none()
                || used_links.contains(&(start, first))
                || (!is_node(first) && visited[first])
            {
                continue;
            }
            let mut path = vec![point(start)];
            let mut prev = start;
            let mut current = first;
            loop {
                path.push(point(current));
                if is_node(current) {
                    used_links.insert((current, prev));
                    break;
                }
                visited[current] = true;
                let next = WALK_ORDER
                    .iter()
                    .map(|&d| neighbor_index(current, gw, d))
                    .filter(|&n| kinds[n].is_some() && n != prev)
                    .filter(|&n| !(n == start && path.len() <= 3))
                    .find(|&n| !visited[n] || is_node(n));
                let Some(n) = next else { break };
                prev = current;
                current = n;
            }
            used_links.insert((start, first));
            paths.push(path);
        }
    }
    // 没有端点和分叉点的闭环（如字母 O 的骨架）
    for &start in &pixels {
        if visited[start] || is_node(start) {
            continue;
        }
        let mut path = vec![point(start)];
        visited[start] = true;
        let mut current = start;
        while let Some(n) = WALK_ORDER
            .iter()
            .map(|&d| neighbor_index(current, gw, d))
            .find(|&n| kinds[n].is_some() && !visited[n])
        {
            visited[n] = true;
            path.push(point(n));
            current = n;
        }
        path.push(point(start));
        paths.push(path);
    }
    paths
}

/// 是否已是黑白二值图（只含 0 / 255）。不是时本地微调会先按中灰分界转成黑白，调用方据此提示。
pub fn is_binary(gray: &GrayImage) -> bool {
    gray.as_raw().iter().all(|&p| p == 0 || p == 255)
}

/// 去杂点（§2.3 A 路「去杂点」）：按中灰分界当二值图读，去掉面积小于 `min_area_px` 的黑色孤岛并填平同样大小的白色针孔。
/// 尺寸不变、不裁边。`stats.removed_island_count` 是去掉的孤岛与针孔总数。
pub fn denoise(
    gray: &GrayImage,
    min_area_px: u32,
) -> Result<(GrayImage, CraftPostStats), CraftPostError> {
    let mut binary = threshold(gray, BINARY_MID_LEVEL);
    if ink_bounds(&binary).is_none() {
        return Err(CraftPostError::Blank);
    }
    let removed_black = remove_small_components(&mut binary, Ink::Black, min_area_px);
    let removed_white = remove_small_components(&mut binary, Ink::White, min_area_px);
    let island_count = count_components(&binary, Ink::Black);
    if island_count == 0 {
        return Err(CraftPostError::NothingLeft);
    }
    let stats = CraftPostStats {
        island_count,
        removed_island_count: removed_black + removed_white,
        dropout_count: count_dropouts(&binary),
    };
    Ok((binary, stats))
}

/// 位图形态学操作（§2.3 A 路）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MorphOp {
    /// 加粗线条：黑色膨胀。
    Thicken,
    /// 变细线条：黑色腐蚀。
    Thin,
    /// 补小断线：黑色闭运算（先膨胀再腐蚀）。
    CloseGaps,
}

/// 形态学操作结果。
#[derive(Debug, Clone, PartialEq)]
pub struct MorphOutput {
    /// 只含 0 / 255 的二值图。
    pub image: GrayImage,
    /// 加粗时内容离边缘不足半径，四周各补了这么多白边，避免被图片边缘截断；
    /// 调用方按新旧像素比例放大元素并保持中心不动。
    pub pad_px: u32,
    /// `removed_island_count` 是整块消失的原有线条数（只会在变细时出现）。
    pub stats: CraftPostStats,
}

/// 加粗 / 变细 / 补断线。输入先按中灰分界当二值图读，半径 1～[`DRAW_AI_MAX_MORPH_RADIUS_PX`] 像素，
/// 用欧氏距离，转角是圆的。
pub fn morph(gray: &GrayImage, op: MorphOp, radius_px: u8) -> Result<MorphOutput, CraftPostError> {
    if radius_px == 0 || radius_px > DRAW_AI_MAX_MORPH_RADIUS_PX {
        return Err(CraftPostError::InvalidOptions("radius_px 超出范围"));
    }
    let binary = threshold(gray, BINARY_MID_LEVEL);
    let Some(ink) = ink_bounds(&binary) else {
        return Err(CraftPostError::Blank);
    };
    let (w, h) = binary.dimensions();
    let room = ink
        .x
        .min(ink.y)
        .min(w - ink.x - ink.width)
        .min(h - ink.y - ink.height);
    // imageproc 算距离时不把图外当白：内容离边缘不足半径时，加粗会被截断、补断线会把边上窄白边填黑。
    // 加粗补边后保留（返回 pad_px 让调用方放大元素）；补断线补边算完再裁回原尺寸。
    // 补断线要在内容外留出比半径宽的白边，先膨胀后腐蚀时才有白色可以“长回来”
    let work_pad = match op {
        MorphOp::Thicken => u32::from(radius_px).saturating_sub(room),
        MorphOp::CloseGaps => (u32::from(radius_px) + 1).saturating_sub(room),
        MorphOp::Thin => 0,
    };
    let pad_px = if op == MorphOp::Thicken { work_pad } else { 0 };
    let source = if work_pad > 0 {
        let mut padded = GrayImage::from_pixel(
            binary.width() + 2 * work_pad,
            binary.height() + 2 * work_pad,
            Luma([255]),
        );
        image::imageops::replace(
            &mut padded,
            &binary,
            i64::from(work_pad),
            i64::from(work_pad),
        );
        padded
    } else {
        binary.clone()
    };
    // imageproc 以非零（白）为前景；本模块黑色是前景，所以对白色做相反的操作。
    let image = match op {
        MorphOp::Thicken => erode(&source, Norm::L2, radius_px),
        MorphOp::Thin => dilate(&source, Norm::L2, radius_px),
        MorphOp::CloseGaps => open(&source, Norm::L2, radius_px),
    };
    let image = if op == MorphOp::CloseGaps && work_pad > 0 {
        crop(&image, work_pad, work_pad, w, h)
    } else {
        image
    };
    let island_count = count_components(&image, Ink::Black);
    if island_count == 0 {
        return Err(CraftPostError::NothingLeft);
    }
    let removed_island_count = lost_islands(&binary, &image, pad_px);
    Ok(MorphOutput {
        stats: CraftPostStats {
            island_count,
            removed_island_count,
            dropout_count: count_dropouts(&image),
        },
        image,
        pad_px,
    })
}

/// 原图里一个黑像素都没留下的黑色连通块数。
fn lost_islands(before: &GrayImage, after: &GrayImage, pad_px: u32) -> u32 {
    let found = components(before, Ink::Black);
    let mut survived = vec![false; found.area.len()];
    for (x, y, label) in found.labels.enumerate_pixels() {
        let label = label.0[0] as usize;
        if label != 0 && after.get_pixel(x + pad_px, y + pad_px).0[0] == 0 {
            survived[label] = true;
        }
    }
    survived.iter().skip(1).filter(|&&kept| !kept).count() as u32
}

/// 黑色像素的外接矩形；没有黑色返回 `None`。
fn ink_bounds(binary: &GrayImage) -> Option<Bounds> {
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, pixel) in binary.enumerate_pixels() {
        if pixel.0[0] == 0 {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    (min_x != u32::MAX).then(|| Bounds {
        x: min_x,
        y: min_y,
        width: max_x - min_x + 1,
        height: max_y - min_y + 1,
    })
}

/// 切割外框参数；尺寸是元素在画布上的物理大小。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CutFrameOptions {
    pub width_mm: f64,
    pub height_mm: f64,
    /// 外框离内容的距离。
    pub offset_mm: f64,
    /// 顶部挂孔直径；`None` 不开孔。
    pub hang_hole_diameter_mm: Option<f64>,
}

impl CutFrameOptions {
    fn validate(&self) -> Result<(), CraftPostError> {
        let positive = |v: f64| v.is_finite() && v > 0.0;
        if !positive(self.width_mm) || !positive(self.height_mm) {
            return Err(CraftPostError::InvalidOptions("元素尺寸必须是正数"));
        }
        let (lo, hi) = DRAW_AI_CUT_FRAME_OFFSET_MM;
        if !self.offset_mm.is_finite() || !(lo..=hi).contains(&self.offset_mm) {
            return Err(CraftPostError::InvalidOptions("offset_mm 超出范围"));
        }
        if let Some(d) = self.hang_hole_diameter_mm {
            let (lo, hi) = DRAW_AI_HANG_HOLE_DIAMETER_MM;
            if !d.is_finite() || !(lo..=hi).contains(&d) {
                return Err(CraftPostError::InvalidOptions(
                    "hang_hole_diameter_mm 超出范围",
                ));
            }
        }
        Ok(())
    }
}

/// 切割外框结果。
#[derive(Debug, Clone, PartialEq)]
pub struct CutFrameOutput {
    /// 闭合路径（mm，元素左上角为原点，y 向下，可以超出元素范围）：
    /// 先是各块外框（面积从大到小），有挂孔时最后一条是挂孔圆。
    pub paths: Paths,
    /// 外框分成几块：内容彼此离得比两倍外扩距离还远时会分开切。
    pub piece_count: u32,
    /// 挂孔圆心（mm，同上坐标系）。
    pub hang_hole_center_mm: Option<Point>,
}

/// 挂孔尺寸：孔边离内容至少 `clearance_mm`，孔外壁厚至少 `wall_mm`。
#[derive(Debug, Clone, Copy)]
struct HangHole {
    radius_mm: f64,
    clearance_mm: f64,
    wall_mm: f64,
}

impl HangHole {
    fn new(diameter_mm: f64, offset_mm: f64) -> Self {
        Self {
            radius_mm: diameter_mm / 2.0,
            clearance_mm: offset_mm.max(HANG_HOLE_MIN_CLEARANCE_MM),
            wall_mm: offset_mm.max(HANG_HOLE_MIN_WALL_MM),
        }
    }

    /// 挂耳最高点在内容最高点之上多远。
    fn top_reach_mm(self) -> f64 {
        self.clearance_mm + 2.0 * self.radius_mm + self.wall_mm
    }
}

/// 外扩切割框（§2.3）：内容（灰度 ≤ [`NEAR_WHITE_LEVEL`]）按欧氏距离外扩 `offset_mm`，
/// 用 `trace_binary` 取最外层轮廓（内部镂空不切），天然闭合。
/// 挂孔放在内容最高点正上方：孔边离内容 ≥ max(外扩, 1 mm)，挂耳圆把孔包住、壁厚 ≥ max(外扩, 1.5 mm)，
/// 且一定与外扩区域相连，不会多出一块。
pub fn cut_frame(
    gray: &GrayImage,
    options: CutFrameOptions,
) -> Result<CutFrameOutput, CraftPostError> {
    options.validate()?;
    let (w, h) = gray.dimensions();
    if w == 0 || h == 0 {
        return Err(CraftPostError::Blank);
    }
    let hole = options
        .hang_hole_diameter_mm
        .map(|d| HangHole::new(d, options.offset_mm));
    let reach_mm = options
        .offset_mm
        .max(hole.map_or(0.0, HangHole::top_reach_mm))
        + CUT_FRAME_MARGIN_MM;
    let source_ppm = (f64::from(w) / options.width_mm).max(f64::from(h) / options.height_mm);
    let long_mm = options.width_mm.max(options.height_mm) + 2.0 * reach_mm;
    let ppm = source_ppm.min(f64::from(CUT_FRAME_WORK_MAX_LONG_PX) / long_mm);
    let gw = ((options.width_mm * ppm).round() as u32).max(1);
    let gh = ((options.height_mm * ppm).round() as u32).max(1);
    // 缩小时区域里任一像素有内容就算有内容，外框只会更保守地包住内容。
    let grid = resize_darkest(&threshold(gray, NEAR_WHITE_LEVEL), gw, gh);
    if ink_bounds(&grid).is_none() {
        return Err(CraftPostError::Blank);
    }
    let pad = (reach_mm * ppm).ceil() as u32 + 3;
    let (fw, fh) = (gw + 2 * pad, gh + 2 * pad);
    let mut foreground = GrayImage::new(fw, fh);
    for (x, y, pixel) in grid.enumerate_pixels() {
        if pixel.0[0] == 0 {
            foreground.put_pixel(x + pad, y + pad, Luma([255]));
        }
    }
    let distance2 = euclidean_squared_distance_transform(&foreground);
    // 轮廓描摹取边界像素中心，加 0.5 像素补偿消除像素格向下取整偏差
    let offset_px = options.offset_mm * ppm + 0.5;
    // 外扩区域：0 = 区域内（按黑色 8 连通分块，与 trace_binary 一致），255 = 区域外。
    let mut inside = GrayImage::from_fn(fw, fh, |x, y| {
        Luma(
            [if distance2.get_pixel(x, y).0[0] <= offset_px * offset_px {
                0
            } else {
                255
            }],
        )
    });

    let hole_center_px = hole.map(|hole| {
        let lift = (hole.clearance_mm + hole.radius_mm) * ppm;
        // 从最高格子的上边缘（中心上方半格）再往上量，另留半格余量，保证孔边离内容 ≥ 承诺的距离
        let center_above =
            |(x, y): (u32, u32)| (f64::from(x + pad), f64::from(y + pad) - 1.0 - lift);
        // 优先挂在面积最大的一块上；若那里的孔会离别的内容太近，退回全图最高点（那里上方一定没有内容）。
        let pieces = components(&inside, Ink::Black);
        let largest = (1..pieces.area.len()).max_by_key(|&label| pieces.area[label]);
        let on_largest = largest
            .and_then(|label| {
                topmost_ink(&grid, |x, y| {
                    pieces.labels.get_pixel(x + pad, y + pad).0[0] as usize == label
                })
            })
            .map(center_above)
            .filter(|&(cx, cy)| {
                let (px, py) = (cx.round() as u32, cy.round().max(0.0) as u32);
                let needed = lift + 0.5;
                distance2.get_pixel(px.min(fw - 1), py.min(fh - 1)).0[0] >= needed * needed
            });
        let center = on_largest
            .or_else(|| topmost_ink(&grid, |_, _| true).map(center_above))
            .unwrap_or((f64::from(pad), f64::from(pad) - lift));
        let tab_radius = (hole.radius_mm + hole.wall_mm) * ppm + 1.0;
        paint_disc(&mut inside, center, tab_radius);
        // 挂耳与外扩区域之间补一段竖颈：低分辨率下取整误差也不会让挂耳脱开成单独一块
        paint_stem(
            &mut inside,
            center,
            tab_radius * 0.6,
            center.1 + tab_radius + 2.0 * lift,
        );
        center
    });

    let region: Vec<Vec<u8>> = inside
        .rows()
        .map(|row| row.map(|p| 255 - p.0[0]).collect())
        .collect();
    let tolerance_px = (CUT_FRAME_SIMPLIFY_MM * ppm).max(0.5);
    let contours = trace_binary(&region, tolerance_px)
        .map_err(|_| CraftPostError::InvalidOptions("切割外框描摹失败"))?;
    let mut outers: Vec<_> = contours
        .into_iter()
        .filter(|c| c.parent.is_none() && !c.is_hole)
        .collect();
    outers.sort_by(|a, b| b.area.abs().total_cmp(&a.area.abs()));

    // 工作栅格像素中心 → 元素坐标（mm）：统一按工作栅格比例 ppm 换算，
    // 元素区域按像素中心对齐 [0, width_mm] × [0, height_mm]，避免细扁图形取整 gw/gh 失配。
    let pad_f = f64::from(pad);
    let ox = pad_f + (f64::from(gw) - options.width_mm * ppm) * 0.5;
    let oy = pad_f + (f64::from(gh) - options.height_mm * ppm) * 0.5;
    let to_mm = |(x, y): Point| ((x - ox + 0.5) / ppm, (y - oy + 0.5) / ppm);
    let mut paths: Paths = Vec::with_capacity(outers.len() + 1);
    for contour in &outers {
        let points = downsample_closed_path(&contour.points, CUT_FRAME_POINT_BUDGET)
            .map_err(|_| CraftPostError::InvalidOptions("切割外框抽稀失败"))?;
        paths.push(points.into_iter().map(to_mm).collect());
    }
    let hang_hole_center_mm = hole.zip(hole_center_px).map(|(hole, center)| {
        let center_mm = to_mm(center);
        paths.push(circle(center_mm, hole.radius_mm));
        center_mm
    });
    Ok(CutFrameOutput {
        piece_count: outers.len() as u32,
        paths,
        hang_hole_center_mm,
    })
}

/// 选中的内容（`keep` 为真的黑色像素）里最高一行、离其水平中心最近的像素；没有返回 `None`。
fn topmost_ink(grid: &GrayImage, keep: impl Fn(u32, u32) -> bool) -> Option<(u32, u32)> {
    let is_ink = |x: u32, y: u32| grid.get_pixel(x, y).0[0] == 0 && keep(x, y);
    let (mut min_x, mut max_x, mut min_y) = (u32::MAX, 0, u32::MAX);
    for (x, y, _) in grid.enumerate_pixels() {
        if is_ink(x, y) {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
        }
    }
    if min_y == u32::MAX {
        return None;
    }
    let center2 = min_x + max_x;
    (min_x..=max_x)
        .filter(|&x| is_ink(x, min_y))
        .min_by_key(|&x| (2 * x).abs_diff(center2))
        .map(|x| (x, min_y))
}

/// 从挂耳圆心往下涂一段竖条（区域内 = 0），直到碰到已在区域内的像素或到 `max_y`。
fn paint_stem(inside: &mut GrayImage, center: Point, half_width: f64, max_y: f64) {
    let (w, h) = inside.dimensions();
    let x0 = ((center.0 - half_width).floor().max(0.0) as u32).min(w - 1);
    let x1 = ((center.0 + half_width).ceil().max(0.0) as u32).min(w - 1);
    let mid = (center.0.round().max(0.0) as u32).min(w - 1);
    let start = (center.1.round().max(0.0) as u32).min(h - 1);
    let end = (max_y.ceil().max(0.0) as u32).min(h - 1);
    for y in start..=end {
        let reached = inside.get_pixel(mid, y).0[0] == 0 && f64::from(y) > center.1 + half_width;
        for x in x0..=x1 {
            inside.put_pixel(x, y, Luma([0]));
        }
        if reached {
            break;
        }
    }
}

/// 在区域图上把圆盘涂成区域内（0）。
fn paint_disc(inside: &mut GrayImage, center: Point, radius: f64) {
    let (w, h) = inside.dimensions();
    let r2 = radius * radius;
    let clamp = |v: f64, max: u32| (v.max(0.0) as u32).min(max - 1);
    let (x0, x1) = (
        clamp((center.0 - radius).floor(), w),
        clamp((center.0 + radius).ceil(), w),
    );
    let (y0, y1) = (
        clamp((center.1 - radius).floor(), h),
        clamp((center.1 + radius).ceil(), h),
    );
    for y in y0..=y1 {
        for x in x0..=x1 {
            let dx = f64::from(x) - center.0;
            let dy = f64::from(y) - center.1;
            if dx * dx + dy * dy <= r2 {
                inside.put_pixel(x, y, Luma([0]));
            }
        }
    }
}

/// 闭合圆形路径（首尾相同），节点数按弦高误差取 16～96。
fn circle(center: Point, radius: f64) -> Vec<Point> {
    let step = 2.0
        * (1.0 - HANG_HOLE_CHORD_TOLERANCE_MM / radius)
            .clamp(-1.0, 1.0)
            .acos();
    let n = if step > 0.0 {
        (std::f64::consts::TAU / step).ceil() as usize
    } else {
        96
    }
    .clamp(16, 96);
    let mut points: Vec<Point> = (0..n)
        .map(|i| {
            let a = std::f64::consts::TAU * i as f64 / n as f64;
            (center.0 + radius * a.cos(), center.1 + radius * a.sin())
        })
        .collect();
    points.push(points[0]);
    points
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Bounds {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl Bounds {
    fn padded(self, image_w: u32, image_h: u32) -> Self {
        let margin =
            ((f64::from(self.width.max(self.height)) * TRIM_MARGIN_RATIO).ceil() as u32).max(2);
        let x0 = self.x.saturating_sub(margin);
        let y0 = self.y.saturating_sub(margin);
        let x1 = (self.x + self.width + margin).min(image_w);
        let y1 = (self.y + self.height + margin).min(image_h);
        Self {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        }
    }
}

/// 内容边界：灰度 ≤ `level` 的像素算内容，忽略面积不超过 [`TRIM_SPECK_MAX_PX`] 的孤立小点。
/// 大图先缩到 [`TRIM_DETECT_MAX_LONG_PX`] 再找，边界按比例放回原图并向外取整。全白返回 `None`。
fn content_bounds(gray: &GrayImage, level: u8) -> Option<Bounds> {
    let (w, h) = gray.dimensions();
    let long = w.max(h);
    let detect_owned;
    let detect = if long > TRIM_DETECT_MAX_LONG_PX {
        let scale = f64::from(TRIM_DETECT_MAX_LONG_PX) / f64::from(long);
        let dw = ((f64::from(w) * scale).round() as u32).max(1);
        let dh = ((f64::from(h) * scale).round() as u32).max(1);
        // 取区域内最暗值缩小：1～2 像素的细线缩小后仍在，不会被当成白边裁掉
        detect_owned = resize_darkest(gray, dw, dh);
        &detect_owned
    } else {
        gray
    };
    let mut mask = threshold(detect, level);
    remove_small_components(&mut mask, Ink::Black, TRIM_SPECK_MAX_PX + 1);
    let (dw, dh) = mask.dimensions();
    let found = ink_bounds(&mask)?;
    if (dw, dh) == (w, h) {
        return Some(found);
    }
    let sx = f64::from(w) / f64::from(dw);
    let sy = f64::from(h) / f64::from(dh);
    let x0 = (f64::from(found.x) * sx).floor() as u32;
    let y0 = (f64::from(found.y) * sy).floor() as u32;
    let x1 = ((f64::from(found.x + found.width) * sx).ceil() as u32).min(w);
    let y1 = ((f64::from(found.y + found.height) * sy).ceil() as u32).min(h);
    Some(Bounds {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat, RgbaImage};

    fn white(w: u32, h: u32) -> GrayImage {
        GrayImage::from_pixel(w, h, Luma([255]))
    }

    fn fill_rect(img: &mut GrayImage, x: u32, y: u32, w: u32, h: u32, v: u8) {
        for yy in y..y + h {
            for xx in x..x + w {
                img.put_pixel(xx, yy, Luma([v]));
            }
        }
    }

    fn binary_opts() -> CleanOptions {
        CleanOptions {
            binary: true,
            threshold: None,
            min_area_px: None,
            target_long_side_mm: 50.0,
            px_per_mm: 10.0,
        }
    }

    fn encode(img: &DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    #[test]
    fn decode_limited_accepts_png_and_flattens_transparency_to_white() {
        let mut rgba = RgbaImage::from_pixel(8, 4, image::Rgba([0, 0, 0, 0]));
        rgba.put_pixel(1, 1, image::Rgba([0, 0, 0, 255]));
        let bytes = encode(&DynamicImage::ImageRgba8(rgba), ImageFormat::Png);
        let gray = decode_limited(&bytes).unwrap();
        assert_eq!(gray.dimensions(), (8, 4));
        assert_eq!(gray.get_pixel(0, 0).0[0], 255, "透明处按白色，不出光");
        assert_eq!(gray.get_pixel(1, 1).0[0], 0);
    }

    #[test]
    fn decode_limited_rejects_garbage_other_formats_and_oversize() {
        assert_eq!(
            decode_limited(b"not an image"),
            Err(CraftPostError::UnsupportedImage)
        );
        let bmp = encode(&DynamicImage::ImageLuma8(white(4, 4)), ImageFormat::Bmp);
        assert_eq!(decode_limited(&bmp), Err(CraftPostError::UnsupportedImage));
        let big = encode(
            &DynamicImage::ImageLuma8(white(DRAW_AI_MAX_INPUT_LONG_SIDE_PX + 1, 1)),
            ImageFormat::Png,
        );
        assert_eq!(
            decode_limited(&big),
            Err(CraftPostError::ImageTooLarge {
                width: DRAW_AI_MAX_INPUT_LONG_SIDE_PX + 1,
                height: 1
            })
        );
    }

    #[test]
    fn blank_and_empty_images_are_rejected() {
        assert_eq!(
            clean(&white(64, 64), binary_opts()),
            Err(CraftPostError::Blank)
        );
        let photo = CleanOptions {
            binary: false,
            ..binary_opts()
        };
        assert_eq!(
            clean(&GrayImage::from_pixel(64, 64, Luma([250])), photo),
            Err(CraftPostError::Blank),
            "米白底也算空白"
        );
        assert_eq!(
            clean(&GrayImage::new(0, 0), binary_opts()),
            Err(CraftPostError::Blank)
        );
    }

    #[test]
    fn invalid_options_are_rejected() {
        let mut img = white(16, 16);
        fill_rect(&mut img, 4, 4, 8, 8, 0);
        for bad in [
            CleanOptions {
                target_long_side_mm: 0.0,
                ..binary_opts()
            },
            CleanOptions {
                px_per_mm: f64::NAN,
                ..binary_opts()
            },
            CleanOptions {
                px_per_mm: 0.5,
                ..binary_opts()
            },
        ] {
            assert!(matches!(
                clean(&img, bad),
                Err(CraftPostError::InvalidOptions(_))
            ));
        }
    }

    #[test]
    fn all_black_image_is_kept_whole_without_trimming() {
        let out = clean(&GrayImage::from_pixel(40, 30, Luma([0])), binary_opts()).unwrap();
        assert!(!out.trimmed);
        assert_eq!(out.image.dimensions(), (40, 30));
        assert_eq!(out.stats.island_count, 1);
        assert!(out.image.as_raw().iter().all(|&p| p == 0));
    }

    #[test]
    fn trim_ignores_a_corner_speck_and_keeps_a_margin() {
        let mut img = white(200, 200);
        fill_rect(&mut img, 80, 60, 40, 50, 0);
        img.put_pixel(2, 2, Luma([0]));
        let out = clean(&img, binary_opts()).unwrap();
        assert!(out.trimmed);
        // 内容 40×50，长边 50 的 2% 取整为 1，保底 2 像素白边
        assert_eq!(out.image.dimensions(), (44, 54));
        assert_eq!(out.image.get_pixel(0, 0).0[0], 255);
        assert_eq!(out.image.get_pixel(2, 2).0[0], 0, "白边之内就是内容");
        assert_eq!(out.stats.island_count, 1);
    }

    #[test]
    fn trim_keeps_a_small_but_real_detail_far_from_the_main_shape() {
        let mut img = white(200, 200);
        fill_rect(&mut img, 100, 100, 60, 60, 0);
        // 3×3 = 9 像素的小圆点（如字母 i 的点），大于裁边忽略阈值
        fill_rect(&mut img, 10, 10, 3, 3, 0);
        let out = clean(
            &img,
            CleanOptions {
                min_area_px: Some(2),
                ..binary_opts()
            },
        )
        .unwrap();
        assert_eq!(out.stats.island_count, 2, "小点没有被裁掉也没有被当成杂点");
    }

    #[test]
    fn small_specks_and_pinholes_are_cleaned_by_default_area() {
        let mut img = white(300, 300);
        fill_rect(&mut img, 50, 50, 200, 200, 0);
        // 前景里 1 像素白针孔、背景里两个 2×2 黑点（不超过裁边忽略阈值，随白边一起裁掉）
        fill_rect(&mut img, 120, 120, 1, 1, 255);
        fill_rect(&mut img, 20, 280, 2, 2, 0);
        fill_rect(&mut img, 270, 20, 2, 2, 0);
        let out = clean(&img, binary_opts()).unwrap();
        // 裁边后 208 像素（200 + 两侧各 4），不放大，按 208 px / 50 mm 换算默认面积
        assert_eq!(out.image.dimensions(), (208, 208));
        assert_eq!(
            out.min_area_px_used,
            Some(default_min_area_px(208.0 / 50.0))
        );
        assert_eq!(out.stats.island_count, 1);
        assert_eq!(
            out.stats.removed_island_count, 1,
            "裁边已去掉外圈黑点，只剩针孔被填"
        );
        let black = out.image.as_raw().iter().filter(|&&p| p == 0).count();
        assert_eq!(black, 200 * 200, "针孔被填平，主体完整");
    }

    #[test]
    fn denoise_counts_specks_that_survive_trimming() {
        let mut img = white(100, 100);
        fill_rect(&mut img, 10, 10, 80, 80, 0);
        fill_rect(&mut img, 30, 30, 40, 40, 255);
        img.put_pixel(50, 50, Luma([0]));
        img.put_pixel(45, 55, Luma([0]));
        let out = clean(
            &img,
            CleanOptions {
                min_area_px: Some(3),
                ..binary_opts()
            },
        )
        .unwrap();
        assert_eq!(out.stats.island_count, 1);
        assert_eq!(out.stats.removed_island_count, 2);
        assert_eq!(
            count_components(&out.image, Ink::White),
            2,
            "环内大白洞保留（不接触边缘、面积远大于阈值），外部背景另算一块"
        );
    }

    #[test]
    fn manual_threshold_is_used_and_reported() {
        let mut img = white(60, 60);
        fill_rect(&mut img, 10, 10, 40, 40, 100);
        let dark_only = clean(
            &img,
            CleanOptions {
                threshold: Some(90),
                ..binary_opts()
            },
        );
        assert_eq!(
            dark_only,
            Err(CraftPostError::Blank),
            "阈值 90 以下没有像素"
        );
        let out = clean(
            &img,
            CleanOptions {
                threshold: Some(150),
                ..binary_opts()
            },
        )
        .unwrap();
        assert_eq!(out.threshold_used, Some(150));
        assert_eq!(out.stats.island_count, 1);
    }

    #[test]
    fn resample_downscales_to_needed_pixels_with_oversample_and_caps() {
        assert_eq!(output_dimensions(2000, 1000, 500.0), (1000, 500));
        assert_eq!(output_dimensions(400, 300, 500.0), (400, 300), "不放大");
        assert_eq!(
            output_dimensions(4000, 2000, 2000.0),
            (
                DRAW_AI_MAX_OUTPUT_LONG_SIDE_PX,
                DRAW_AI_MAX_OUTPUT_LONG_SIDE_PX / 2
            )
        );
        assert_eq!(
            output_dimensions(3000, 3, 100.0),
            (200, 1),
            "短边至少 1 像素"
        );
    }

    #[test]
    fn low_resolution_is_flagged_when_source_is_smaller_than_needed() {
        let mut small = white(120, 120);
        fill_rect(&mut small, 10, 10, 100, 100, 0);
        let out = clean(&small, binary_opts()).unwrap();
        assert!(
            out.low_resolution,
            "50 mm × 10 px/mm 需要 500 像素，原图只有约 104"
        );

        let mut big = white(1200, 1200);
        fill_rect(&mut big, 50, 50, 1100, 1100, 0);
        let out = clean(&big, binary_opts()).unwrap();
        assert!(!out.low_resolution);
        assert_eq!(out.image.width().max(out.image.height()), 1000);
    }

    #[test]
    fn photo_mode_trims_and_resamples_but_keeps_gray_levels() {
        let mut img = GrayImage::from_pixel(1600, 800, Luma([252]));
        for y in 100..700 {
            for x in 200..1400 {
                img.put_pixel(x, y, Luma([(x % 200) as u8]));
            }
        }
        let out = clean(
            &img,
            CleanOptions {
                binary: false,
                ..binary_opts()
            },
        )
        .unwrap();
        assert!(out.trimmed);
        assert_eq!(out.threshold_used, None);
        assert_eq!(out.stats, CraftPostStats::default());
        assert_eq!(out.image.width(), 1000, "裁边后约 1248 宽，缩到 1000");
        let distinct: std::collections::BTreeSet<u8> = out.image.as_raw().iter().copied().collect();
        assert!(distinct.len() > 10, "保留灰阶，不二值化");
    }

    #[test]
    fn large_image_trim_uses_downscaled_detection_but_bounds_cover_content() {
        let mut img = white(3000, 1500);
        fill_rect(&mut img, 1001, 401, 997, 599, 0);
        let out = clean(
            &img,
            CleanOptions {
                target_long_side_mm: 200.0,
                ..binary_opts()
            },
        )
        .unwrap();
        // 需要 200 × 10 × 2 = 4000 → 封顶 2048；裁边后约 1000 宽不再缩放
        assert!(out.image.width() >= 997 && out.image.width() <= 1050);
        let black = out.image.as_raw().iter().filter(|&&p| p == 0).count();
        assert_eq!(black, 997 * 599, "缩小检测后放回的边界没有裁到内容");
    }

    #[test]
    fn remove_small_components_skips_white_background_touching_edges() {
        let mut img = white(10, 10);
        fill_rect(&mut img, 3, 3, 4, 4, 0);
        let removed = remove_small_components(&mut img, Ink::White, 1000);
        assert_eq!(removed, 0, "接触边缘的白色是背景，不能当针孔填黑");
        assert_eq!(img.get_pixel(0, 0).0[0], 255);
        let removed = remove_small_components(&mut img, Ink::Black, 1000);
        assert_eq!(removed, 1);
        assert!(img.as_raw().iter().all(|&p| p == 255));
    }

    #[test]
    fn diagonal_black_pixels_count_as_one_island() {
        let mut img = white(6, 6);
        img.put_pixel(1, 1, Luma([0]));
        img.put_pixel(2, 2, Luma([0]));
        img.put_pixel(3, 3, Luma([0]));
        assert_eq!(count_components(&img, Ink::Black), 1);
    }

    #[test]
    fn default_min_area_scales_with_resolution() {
        assert_eq!(default_min_area_px(1.0), 2);
        assert_eq!(default_min_area_px(10.0), 20);
        assert_eq!(default_min_area_px(20.0), 80);
        assert_eq!(default_min_area_px(f64::INFINITY), 2);
    }

    #[test]
    fn clean_is_deterministic() {
        let mut img = white(300, 200);
        fill_rect(&mut img, 40, 30, 150, 120, 30);
        fill_rect(&mut img, 250, 150, 2, 2, 0);
        let a = clean(&img, binary_opts()).unwrap();
        let b = clean(&img, binary_opts()).unwrap();
        assert_eq!(a, b);
    }

    fn black_count(img: &GrayImage) -> usize {
        img.as_raw().iter().filter(|&&p| p == 0).count()
    }

    /// 圆环（字母 O）：外半径 `outer`、内半径 `inner`，像素中心落在环内涂黑。
    fn ring(img: &mut GrayImage, cx: f64, cy: f64, outer: f64, inner: f64) {
        for (x, y, p) in img.enumerate_pixels_mut() {
            let d = ((f64::from(x) + 0.5 - cx).powi(2) + (f64::from(y) + 0.5 - cy).powi(2)).sqrt();
            if d <= outer && d >= inner {
                *p = Luma([0]);
            }
        }
    }

    fn inside(polygon: &[Point], p: Point) -> bool {
        let mut hit = false;
        for edge in polygon.windows(2) {
            let (a, b) = (edge[0], edge[1]);
            if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 {
                hit = !hit;
            }
        }
        hit
    }

    fn bbox(points: &[Point]) -> (f64, f64, f64, f64) {
        points.iter().fold(
            (f64::MAX, f64::MAX, f64::MIN, f64::MIN),
            |(x0, y0, x1, y1), &(x, y)| (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
        )
    }

    /// 图片里每个黑像素中心在元素坐标里的位置（mm）。
    fn ink_points_mm(img: &GrayImage, width_mm: f64, height_mm: f64) -> Vec<Point> {
        let sx = width_mm / f64::from(img.width());
        let sy = height_mm / f64::from(img.height());
        img.enumerate_pixels()
            .filter(|(_, _, p)| p.0[0] == 0)
            .map(|(x, y, _)| ((f64::from(x) + 0.5) * sx, (f64::from(y) + 0.5) * sy))
            .collect()
    }

    fn frame_opts(width_mm: f64, height_mm: f64, offset_mm: f64) -> CutFrameOptions {
        CutFrameOptions {
            width_mm,
            height_mm,
            offset_mm,
            hang_hole_diameter_mm: None,
        }
    }

    #[test]
    fn letter_o_reports_one_dropout_matching_trace_holes() {
        let mut img = white(80, 80);
        ring(&mut img, 40.0, 40.0, 30.0, 18.0);
        assert_eq!(count_dropouts(&img), 1);
        let bitmap: Vec<Vec<u8>> = (0..img.height())
            .map(|y| {
                (0..img.width())
                    .map(|x| 255 - img.get_pixel(x, y).0[0])
                    .collect()
            })
            .collect();
        let holes = trace_binary(&bitmap, 0.5)
            .unwrap()
            .iter()
            .filter(|c| c.is_hole)
            .count();
        assert_eq!(holes, 1, "与 trace_binary 的 is_hole 计数一致");
        let out = clean(&img, binary_opts()).unwrap();
        assert_eq!(out.stats.dropout_count, 1, "清理结果也带上掉块数");

        let mut eight = white(60, 100);
        ring(&mut eight, 30.0, 28.0, 22.0, 12.0);
        ring(&mut eight, 30.0, 70.0, 22.0, 12.0);
        assert_eq!(count_dropouts(&eight), 2);

        let mut c_shape = img.clone();
        fill_rect(&mut c_shape, 55, 34, 25, 12, 255);
        assert_eq!(count_dropouts(&c_shape), 0, "开口的 C 中间连着背景，不会掉");
    }

    #[test]
    fn thicken_grows_a_hairline_with_round_radius() {
        let mut img = white(60, 60);
        fill_rect(&mut img, 30, 10, 1, 40, 0);
        let out = morph(&img, MorphOp::Thicken, 3).unwrap();
        assert_eq!(out.pad_px, 0, "离边缘够远不补边");
        assert_eq!(out.image.dimensions(), (60, 60));
        assert_eq!(out.image.get_pixel(33, 30).0[0], 0);
        assert_eq!(out.image.get_pixel(34, 30).0[0], 255);
        assert_eq!(out.image.get_pixel(27, 30).0[0], 0);
        assert_eq!(out.image.get_pixel(26, 30).0[0], 255);
        assert_eq!(out.stats.island_count, 1);
        assert_eq!(out.stats.removed_island_count, 0);
    }

    #[test]
    fn thicken_pads_instead_of_clipping_at_the_edge() {
        let mut img = white(40, 40);
        fill_rect(&mut img, 1, 10, 10, 10, 0);
        let out = morph(&img, MorphOp::Thicken, 4).unwrap();
        assert_eq!(out.pad_px, 3, "内容离左边 1 像素，半径 4，四周各补 3");
        assert_eq!(out.image.dimensions(), (46, 46));
        assert_eq!(out.image.get_pixel(0, 18).0[0], 0, "加粗部分没被截断");
        assert_eq!(out.image.get_pixel(0, 0).0[0], 255);
    }

    #[test]
    fn thin_drops_hairlines_and_reports_them() {
        let mut img = white(80, 80);
        fill_rect(&mut img, 10, 10, 30, 30, 0);
        fill_rect(&mut img, 60, 10, 2, 50, 0);
        let out = morph(&img, MorphOp::Thin, 2).unwrap();
        assert_eq!(out.stats.island_count, 1);
        assert_eq!(out.stats.removed_island_count, 1, "2 像素细线整条消失");
        assert_eq!(out.pad_px, 0);
        assert!(black_count(&out.image) < 30 * 30);

        let mut only_hairline = white(40, 40);
        fill_rect(&mut only_hairline, 10, 5, 2, 30, 0);
        assert_eq!(
            morph(&only_hairline, MorphOp::Thin, 2),
            Err(CraftPostError::NothingLeft)
        );
    }

    #[test]
    fn close_gaps_joins_a_small_break_without_growing_strokes() {
        let mut img = white(80, 40);
        fill_rect(&mut img, 10, 15, 28, 6, 0);
        fill_rect(&mut img, 41, 15, 28, 6, 0);
        assert_eq!(count_components(&img, Ink::Black), 2);
        let out = morph(&img, MorphOp::CloseGaps, 2).unwrap();
        assert_eq!(out.stats.island_count, 1, "3 像素断口被补上");
        assert_eq!(out.image.get_pixel(39, 18).0[0], 0);
        assert_eq!(out.image.get_pixel(20, 14).0[0], 255, "线条本身没变粗");
        assert_eq!(out.image.get_pixel(20, 21).0[0], 255);
    }

    #[test]
    fn morph_rejects_bad_radius_and_blank_and_binarizes_gray_input() {
        let mut img = white(20, 20);
        fill_rect(&mut img, 5, 5, 10, 10, 0);
        for bad in [0, DRAW_AI_MAX_MORPH_RADIUS_PX + 1] {
            assert!(matches!(
                morph(&img, MorphOp::Thicken, bad),
                Err(CraftPostError::InvalidOptions(_))
            ));
        }
        assert_eq!(
            morph(&white(20, 20), MorphOp::Thin, 1),
            Err(CraftPostError::Blank)
        );
        let mut gray = GrayImage::from_pixel(20, 20, Luma([200]));
        fill_rect(&mut gray, 5, 5, 10, 10, 60);
        let out = morph(&gray, MorphOp::Thicken, 1).unwrap();
        assert!(out.image.as_raw().iter().all(|&p| p == 0 || p == 255));
    }

    #[test]
    fn cut_frame_is_closed_encloses_content_at_offset_and_fits_budget() {
        let mut img = white(400, 400);
        ring(&mut img, 200.0, 200.0, 150.0, 90.0);
        let (wmm, hmm, offset) = (40.0, 40.0, 2.0);
        let out = cut_frame(&img, frame_opts(wmm, hmm, offset)).unwrap();
        assert_eq!(out.piece_count, 1);
        assert_eq!(out.paths.len(), 1, "只切外框，内孔不切");
        assert_eq!(out.hang_hole_center_mm, None);
        let frame = &out.paths[0];
        assert_eq!(frame.first(), frame.last(), "闭合");
        assert!(frame.len() >= 8 && frame.len() <= CUT_FRAME_POINT_BUDGET);
        for p in ink_points_mm(&img, wmm, hmm) {
            assert!(inside(frame, p), "内容点 {p:?} 在外框外");
        }
        // 圆环外径 15 mm，外框半径应约 17 mm（误差在工作栅格一两个像素内）
        for &(x, y) in frame {
            let r = ((x - 20.0).powi(2) + (y - 20.0).powi(2)).sqrt();
            assert!((r - 17.0).abs() < 0.3, "外框半径 {r}");
        }
    }

    #[test]
    fn cut_frame_hang_hole_sits_above_content_inside_one_piece() {
        let mut img = white(300, 200);
        fill_rect(&mut img, 50, 60, 200, 100, 0);
        let (wmm, hmm) = (30.0, 20.0);
        let out = cut_frame(
            &img,
            CutFrameOptions {
                hang_hole_diameter_mm: Some(4.0),
                ..frame_opts(wmm, hmm, 1.0)
            },
        )
        .unwrap();
        assert_eq!(out.piece_count, 1, "挂耳与外框连成一块");
        assert_eq!(out.paths.len(), 2);
        let (frame, hole) = (&out.paths[0], &out.paths[1]);
        assert_eq!(hole.first(), hole.last());
        let (cx, cy) = out.hang_hole_center_mm.unwrap();
        // 内容顶边 6 mm、水平中心 15 mm；孔边离内容 1 mm → 圆心 y = 6 - 1 - 2 = 3
        assert!((cx - 15.0).abs() < 0.2, "圆心 x {cx}");
        assert!((cy - 3.0).abs() < 0.2, "圆心 y {cy}");
        for &p in hole {
            assert!(inside(frame, p), "挂孔点 {p:?} 不在外框内");
        }
        let (_, hole_top, _, hole_bottom) = bbox(hole);
        assert!(hole_bottom <= 6.0 - 0.9, "孔不压内容");
        let (_, frame_top, _, _) = bbox(frame);
        assert!(
            hole_top - frame_top >= 1.4,
            "孔上方壁厚 ≥ 1.5 mm（容差一像素）"
        );
        for p in ink_points_mm(&img, wmm, hmm) {
            assert!(inside(frame, p));
        }
    }

    #[test]
    fn hang_hole_prefers_the_largest_piece_over_a_higher_stray_dot() {
        let mut img = white(400, 300);
        fill_rect(&mut img, 200, 100, 150, 150, 0);
        fill_rect(&mut img, 20, 10, 6, 6, 0);
        let (wmm, hmm) = (40.0, 30.0);
        let out = cut_frame(
            &img,
            CutFrameOptions {
                hang_hole_diameter_mm: Some(4.0),
                ..frame_opts(wmm, hmm, 1.0)
            },
        )
        .unwrap();
        assert_eq!(out.piece_count, 2);
        let (cx, cy) = out.hang_hole_center_mm.unwrap();
        // 大块顶边 10 mm、水平中心 27.5 mm → 圆心 (27.5, 10 - 1 - 2)
        assert!(
            (cx - 27.5).abs() < 0.3 && (cy - 7.0).abs() < 0.3,
            "({cx}, {cy})"
        );
        let hole = out.paths.last().unwrap();
        assert!(
            hole.iter().all(|&p| inside(&out.paths[0], p)),
            "孔在大块外框里"
        );

        // 小点正好压在大块上方的挂孔位置：退回全图最高点，孔仍不压任何内容
        let mut blocked = white(400, 300);
        fill_rect(&mut blocked, 200, 100, 150, 150, 0);
        fill_rect(&mut blocked, 272, 60, 6, 6, 0);
        let out = cut_frame(
            &blocked,
            CutFrameOptions {
                hang_hole_diameter_mm: Some(4.0),
                ..frame_opts(wmm, hmm, 1.0)
            },
        )
        .unwrap();
        let (cx, cy) = out.hang_hole_center_mm.unwrap();
        for (x, y) in ink_points_mm(&blocked, wmm, hmm) {
            let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
            assert!(d >= 2.0 + 0.9, "孔边离内容 {d}");
        }
    }

    #[test]
    fn cut_frame_splits_far_apart_content_into_pieces() {
        let mut img = white(400, 100);
        fill_rect(&mut img, 10, 30, 40, 40, 0);
        fill_rect(&mut img, 330, 30, 40, 40, 0);
        let out = cut_frame(&img, frame_opts(40.0, 10.0, 1.0)).unwrap();
        assert_eq!(out.piece_count, 2);
        assert_eq!(out.paths.len(), 2);
        let near = cut_frame(&img, frame_opts(40.0, 10.0, 15.0)).unwrap();
        assert_eq!(near.piece_count, 1, "外扩够大时连成一块");
    }

    #[test]
    fn cut_frame_follows_non_uniform_element_stretch() {
        let mut img = white(100, 100);
        fill_rect(&mut img, 25, 25, 50, 50, 0);
        let out = cut_frame(&img, frame_opts(60.0, 20.0, 1.0)).unwrap();
        let (x0, y0, x1, y1) = bbox(&out.paths[0]);
        // 内容在元素里占 15～45 mm × 5～15 mm，外扩 1 mm
        assert!(
            (x0 - 14.0).abs() < 0.3 && (x1 - 46.0).abs() < 0.3,
            "{x0} {x1}"
        );
        assert!(
            (y0 - 4.0).abs() < 0.3 && (y1 - 16.0).abs() < 0.3,
            "{y0} {y1}"
        );
    }

    #[test]
    fn cut_frame_rejects_bad_options_and_blank() {
        let mut img = white(50, 50);
        fill_rect(&mut img, 10, 10, 30, 30, 0);
        for bad in [
            frame_opts(0.0, 10.0, 1.0),
            frame_opts(10.0, f64::NAN, 1.0),
            frame_opts(10.0, 10.0, DRAW_AI_CUT_FRAME_OFFSET_MM.0 / 2.0),
            frame_opts(10.0, 10.0, DRAW_AI_CUT_FRAME_OFFSET_MM.1 + 1.0),
            CutFrameOptions {
                hang_hole_diameter_mm: Some(DRAW_AI_HANG_HOLE_DIAMETER_MM.0 / 2.0),
                ..frame_opts(10.0, 10.0, 1.0)
            },
        ] {
            assert!(matches!(
                cut_frame(&img, bad),
                Err(CraftPostError::InvalidOptions(_))
            ));
        }
        assert_eq!(
            cut_frame(&white(50, 50), frame_opts(10.0, 10.0, 1.0)),
            Err(CraftPostError::Blank)
        );
    }

    #[test]
    fn denoise_keeps_size_and_reports_removed_specks() {
        let mut img = white(60, 60);
        fill_rect(&mut img, 10, 10, 30, 30, 0);
        fill_rect(&mut img, 20, 20, 1, 1, 255);
        img.put_pixel(50, 50, Luma([0]));
        img.put_pixel(55, 5, Luma([0]));
        assert!(is_binary(&img));
        let (out, stats) = denoise(&img, 3).unwrap();
        assert_eq!(out.dimensions(), (60, 60), "不裁边");
        assert_eq!(stats.island_count, 1);
        assert_eq!(stats.removed_island_count, 3, "两个黑点加一个针孔");
        assert_eq!(black_count(&out), 30 * 30);

        let mut specks = white(20, 20);
        specks.put_pixel(5, 5, Luma([0]));
        assert_eq!(denoise(&specks, 4), Err(CraftPostError::NothingLeft));
        assert_eq!(denoise(&white(20, 20), 4), Err(CraftPostError::Blank));
        let gray = GrayImage::from_pixel(4, 4, Luma([100]));
        assert!(!is_binary(&gray));
    }

    fn total_points(paths: &Paths) -> usize {
        paths.iter().map(Vec::len).sum()
    }

    #[test]
    fn centerline_of_a_thick_stroke_is_one_path_through_its_middle() {
        let mut img = white(120, 60);
        fill_rect(&mut img, 10, 26, 100, 7, 0);
        let paths = centerline(&img, 10.0).unwrap();
        assert_eq!(
            paths.len(),
            1,
            "粗线只出一条中心线，不是两条描边：{paths:?}"
        );
        let path = &paths[0];
        assert!(path.len() <= 4, "直线简化后节点很少：{path:?}");
        for &(_, y) in path {
            assert!((y - 29.0).abs() <= 1.0, "沿线条中间走：{y}");
        }
        let xs: Vec<f64> = path.iter().map(|p| p.0).collect();
        let span = xs.iter().copied().fold(f64::MIN, f64::max)
            - xs.iter().copied().fold(f64::MAX, f64::min);
        assert!(span > 85.0, "几乎贯穿整条线：{span}");
    }

    #[test]
    fn centerline_prunes_short_spurs_but_keeps_real_branches() {
        let mut img = white(140, 80);
        fill_rect(&mut img, 10, 36, 120, 7, 0);
        // 3 像素的小凸起：骨架会长出一根短毛刺
        fill_rect(&mut img, 60, 33, 3, 3, 0);
        let paths = centerline(&img, 10.0).unwrap();
        assert_eq!(paths.len(), 1, "毛刺剪掉后仍是一条：{paths:?}");
        // 30 像素长的真实分叉（T 形）：保留，拆成 3 段
        let mut tee = white(140, 80);
        fill_rect(&mut tee, 10, 36, 120, 7, 0);
        fill_rect(&mut tee, 66, 5, 7, 34, 0);
        let paths = centerline(&tee, 10.0).unwrap();
        assert_eq!(paths.len(), 3, "T 形分成横的两段和竖的一段：{paths:?}");
        assert!(total_points(&paths) < 20);
    }

    #[test]
    fn centerline_keeps_diagonals_and_corners_as_single_strokes() {
        // 粗斜线：细化后是楼梯形，拐角像素不能被当成分叉
        let mut diag = white(120, 120);
        for (x, y, p) in diag.enumerate_pixels_mut() {
            let d = (f64::from(x) - f64::from(y)).abs() / std::f64::consts::SQRT_2;
            if d <= 3.0 && (10..110).contains(&x) {
                *p = Luma([0]);
            }
        }
        let paths = centerline(&diag, 10.0).unwrap();
        assert_eq!(paths.len(), 1, "粗斜线一条：{paths:?}");
        assert!(paths[0].len() <= 4, "斜直线简化后节点很少：{:?}", paths[0]);
        // L 形拐角
        let mut ell = white(100, 100);
        fill_rect(&mut ell, 20, 10, 7, 70, 0);
        fill_rect(&mut ell, 20, 73, 70, 7, 0);
        let paths = centerline(&ell, 10.0).unwrap();
        assert_eq!(paths.len(), 1, "L 形一笔：{paths:?}");
    }

    #[test]
    fn centerline_closes_rings_and_rejects_blank() {
        let mut img = white(100, 100);
        for (x, y, p) in img.enumerate_pixels_mut() {
            let d = ((f64::from(x) - 50.0).powi(2) + (f64::from(y) - 50.0).powi(2)).sqrt();
            if (30.0..=36.0).contains(&d) {
                *p = Luma([0]);
            }
        }
        let paths = centerline(&img, 10.0).unwrap();
        assert_eq!(paths.len(), 1, "圆环骨架是一个闭环：{}", paths.len());
        assert_eq!(paths[0].first(), paths[0].last(), "闭合");
        for &(x, y) in &paths[0] {
            let r = ((x - 49.5).powi(2) + (y - 49.5).powi(2)).sqrt();
            assert!((r - 33.0).abs() < 2.0, "沿环中线：{r}");
        }
        assert_eq!(centerline(&white(10, 10), 10.0), Err(CraftPostError::Blank));
        assert!(matches!(
            centerline(&img, 0.0),
            Err(CraftPostError::InvalidOptions(_))
        ));
    }

    #[test]
    fn big_image_trim_and_pure_binary_threshold_keep_hairlines() {
        // 审查发现：4096² 图缩小检测用面积平均会把 1 像素细边框当白边裁掉
        let mut img = white(4096, 4096);
        fill_rect(&mut img, 1800, 1800, 500, 500, 0);
        fill_rect(&mut img, 40, 40, 4000, 1, 0);
        fill_rect(&mut img, 40, 4040, 4000, 1, 0);
        let out = clean(
            &img,
            CleanOptions {
                target_long_side_mm: 400.0,
                ..binary_opts()
            },
        )
        .unwrap();
        assert!(
            out.image.width() > 1500,
            "细边框还在，没被裁掉：{:?}",
            out.image.dimensions()
        );
        // 纯黑白输入：Otsu 落在 0，缩小后细线全变白；改用中灰分界
        let mut lines = white(1024, 1024);
        fill_rect(&mut lines, 100, 100, 200, 200, 0);
        for i in 0..8 {
            fill_rect(&mut lines, 400 + i * 60, 50, 1, 900, 0);
        }
        let out = clean(
            &lines,
            CleanOptions {
                target_long_side_mm: 40.0,
                ..binary_opts()
            },
        )
        .unwrap();
        assert!(
            out.stats.island_count >= 9,
            "细线保留：{}",
            out.stats.island_count
        );
    }

    #[test]
    fn close_gaps_near_the_edge_does_not_fill_the_margin() {
        let mut img = white(100, 100);
        fill_rect(&mut img, 3, 10, 3, 80, 0);
        let out = morph(&img, MorphOp::CloseGaps, 8).unwrap();
        assert_eq!(out.image.dimensions(), (100, 100), "补断线不改尺寸");
        assert_eq!(out.pad_px, 0);
        let margin_black = (0..3)
            .flat_map(|x| (0..100).map(move |y| (x, y)))
            .filter(|&(x, y)| out.image.get_pixel(x, y).0[0] == 0)
            .count();
        assert_eq!(margin_black, 0, "线左边 3 像素宽的白边不被填黑");
    }

    #[test]
    fn hang_hole_keeps_its_clearance_even_on_huge_signs() {
        for (size_mm, offset) in [(40.0, 0.5), (600.0, 0.5)] {
            let mut img = white(400, 400);
            fill_rect(&mut img, 100, 100, 200, 200, 0);
            let out = cut_frame(
                &img,
                CutFrameOptions {
                    hang_hole_diameter_mm: Some(3.0),
                    ..frame_opts(size_mm, size_mm, offset)
                },
            )
            .unwrap();
            assert_eq!(out.piece_count, 1, "{size_mm} mm 挂耳连成一块");
            let (cx, cy) = out.hang_hole_center_mm.unwrap();
            let ink_top = size_mm / 4.0;
            let clearance = ink_top - (cy + 1.5);
            assert!(
                clearance >= 1.0 - 1e-6,
                "{size_mm} mm：孔边离内容 {clearance} mm，应 ≥ 1 mm"
            );
            assert!((cx - size_mm / 2.0).abs() < size_mm * 0.02);
        }
    }

    #[test]
    fn centerline_rejects_solid_blobs_quickly() {
        let mut img = white(400, 400);
        fill_rect(&mut img, 0, 0, 400, 300, 0);
        assert!(matches!(
            centerline(&img, 10.0),
            Err(CraftPostError::InvalidOptions(_))
        ));
    }

    #[test]
    fn large_cut_frame_stays_within_the_work_grid() {
        let mut img = white(2048, 2048);
        fill_rect(&mut img, 0, 0, 2048, 2048, 0);
        let out = cut_frame(
            &img,
            CutFrameOptions {
                hang_hole_diameter_mm: Some(10.0),
                ..frame_opts(5.0, 5.0, 20.0)
            },
        )
        .unwrap();
        assert_eq!(out.piece_count, 1);
        assert!(out.paths[0].len() <= CUT_FRAME_POINT_BUDGET);
    }

    #[test]
    fn g4_thin_strip_cut_frame_keeps_y_offset_and_hang_hole_wall_at_ppm() {
        // 500x0.25 mm 细条，offset_mm=2，挂孔直径 4 mm（wall_mm = max(2.0, 1.5) = 2.0 mm）
        let img = GrayImage::from_pixel(500, 4, Luma([0]));
        let out = cut_frame(
            &img,
            CutFrameOptions {
                hang_hole_diameter_mm: Some(4.0),
                ..frame_opts(500.0, 0.25, 2.0)
            },
        )
        .unwrap();
        assert_eq!(out.piece_count, 1, "挂耳应与外框连成一块");
        assert_eq!(out.paths.len(), 2);
        let (frame, hole) = (&out.paths[0], &out.paths[1]);
        let (_, frame_top, _, frame_bottom) = bbox(frame);
        let (cx, cy) = out.hang_hole_center_mm.unwrap();

        // 下边缘在主体底边 (0.25 mm) 下方外扩约 2 mm
        let bottom_expand = frame_bottom - 0.25;
        assert!(
            (bottom_expand - 2.0).abs() < 0.4,
            "细条 Y 向外扩应约 2 mm，实际 bottom_expand={bottom_expand:.3} mm (frame_bottom={frame_bottom:.3})"
        );
        // 挂孔所有顶点必须完全位于外框内，且挂孔上壁厚至少保留 wall_mm (2.0 mm)
        for &p in hole {
            assert!(
                inside(frame, p),
                "挂孔点 {p:?} 不得切穿挂耳（center=({cx:.3},{cy:.3}), frame_top={frame_top:.3}）"
            );
        }
        let (_, hole_top, _, _) = bbox(hole);
        let top_wall = hole_top - frame_top;
        assert!(
            top_wall >= 2.0 - 0.05,
            "挂孔上方壁厚应至少保留 wall_mm=2.0 mm，实际 {top_wall:.3} mm"
        );
        // 核验挂孔四周到外框任意边段的最小距离都至少保留 wall_mm（2.0 mm）
        let point_seg_dist = |p: Point, a: Point, b: Point| -> f64 {
            let (vx, vy) = (b.0 - a.0, b.1 - a.1);
            let len2 = vx * vx + vy * vy;
            let t = if len2 > 0.0 {
                (((p.0 - a.0) * vx + (p.1 - a.1) * vy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            ((p.0 - (a.0 + t * vx)).powi(2) + (p.1 - (a.1 + t * vy)).powi(2)).sqrt()
        };
        let min_center_to_wall = frame
            .windows(2)
            .map(|seg| point_seg_dist((cx, cy), seg[0], seg[1]))
            .fold(f64::INFINITY, f64::min);
        let min_wall = min_center_to_wall - 2.0;
        assert!(
            min_wall >= 2.0 - 0.15,
            "挂孔与挂耳外壁最小壁厚应至少保留 wall_mm=2.0 mm，实际 {min_wall:.3} mm"
        );
    }
}
