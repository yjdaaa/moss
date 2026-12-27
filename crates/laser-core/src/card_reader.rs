//! 综合测试卡拍照读卡算法（融合技术书 r108 第 3 步）：
//! 纯函数模块，只读照片字节与测试卡布局，不连接设备、不写磁盘、不修改材料参数。
//!
//! 流程：
//! 1. 识别并拒绝 HEIC/HEIF 等不支持格式，解码并按长边 ≤ 2000 px 缩放，同时保留彩色与灰度；
//! 2. 多策略二值化（局部自适应阈值 + Otsu 兜底）+ 连通域二阶矩筛选实心近似正方形暗块，
//!    结合四角面积一致性、局域雅可比与左下角 1.5 mm 方向小方块分辨全部 8 种旋转/镜像姿态；
//! 3. `Projection::from_control_points` 求透视变换，校验倾斜角 / 边长比 / 有效分辨率，生成摆正 PNG；
//! 4. 在未出光区域（灰阶条第 0 级、四边边距、灰阶条与格子空隙、格间空隙）采样并稳健拟合二维光照平面，
//!    对每格与灰阶条每级中间 60% 区域测深浅、反光过曝比例与亮度标准差；
//! 5. 按规则推荐雕刻（`d ≥ 0.70`）与照片（`d ≥ 0.85`）参数，并拟合与 `apply_tone_gamma` 同向的中间调伽马。

use std::collections::HashSet;
use std::fmt;
use std::io::Cursor;

use image::imageops::FilterType;
use image::{DynamicImage, GrayImage, ImageFormat, ImageReader, Limits, Luma, Rgb, RgbImage};
use imageproc::geometric_transformations::{Interpolation, Projection, warp_into};
use imageproc::region_labelling::{Connectivity, connected_components};

use crate::image::otsu_threshold;
use crate::image_job::{MAX_MIDTONE_GAMMA, MIN_MIDTONE_GAMMA};
use crate::test_card::{FiducialCorner, FiducialMark, GrayStripLayout, SquareMark, TestCardLayout};

/// 读卡输入照片缩放后的最大边长（像素）。
const MAX_INPUT_EDGE_PX: u32 = 2000;
/// 读卡解码前单边尺寸硬上限（像素）与总像素硬上限（64 MP），防压缩炸弹耗尽内存。
const MAX_INPUT_DIM_PX: u32 = 12_000;
const MAX_INPUT_TOTAL_PIXELS: u64 = 64_000_000;
const MAX_DECODE_ALLOC_BYTES: u64 = 256 * 1024 * 1024;
/// 摆正后默认分辨率（像素 / mm），大图按最大边长封顶。
const DEFAULT_RECTIFIED_PX_PER_MM: f64 = 10.0;
const MAX_RECTIFIED_EDGE_PX: f64 = 1600.0;
/// 有效源分辨率下限（缩放后每 mm 像素数）。低于此值失败，低于警告线给提示。
const MIN_EFFECTIVE_PX_PER_MM: f64 = 3.0;
const WARN_EFFECTIVE_PX_PER_MM: f64 = 5.0;
/// 透视变形门限：四角偏离 90° 的最大角度、对边长度比、长宽比畸变。
const MAX_CORNER_ANGLE_DEV_DEG: f64 = 25.0;
const WARN_CORNER_ANGLE_DEV_DEG: f64 = 12.0;
const MAX_OPPOSITE_EDGE_RATIO: f64 = 1.65;
const WARN_OPPOSITE_EDGE_RATIO: f64 = 1.25;
const MAX_ASPECT_DISTORTION: f64 = 1.55;
/// 方向标记反投影位置误差上限（mm）。
const MAX_ORIENTATION_MARK_ERR_MM: f64 = 1.8;
/// 采样区域采用中间 60%（每侧内缩 20%）。
const SAMPLE_INSET_RATIO: f64 = 0.20;
/// 过曝反光判定阈值与比例门限。
const OVEREXPOSED_LUMA: u8 = 252;
const CELL_GLARE_RATIO_THRESHOLD: f64 = 0.15;
const BG_LOCAL_GLARE_RATIO_THRESHOLD: f64 = 0.25;
/// 背景光照不均警告门限（p90 - p10 相对背景中位数的比例）。
const BG_NONUNIFORM_WARN_RATIO: f64 = 0.15;
/// 格子“可能烧焦或不均匀”的归一化标准差门限（`std_dev / local_bg`）。
const CELL_UNEVEN_NORM_STD_THRESHOLD: f64 = 0.14;
/// 推荐深浅门槛。
pub const RASTER_MIN_DARKNESS: f64 = 0.70;
pub const PHOTO_MIN_DARKNESS: f64 = 0.85;
/// 灰阶条中间调搜索区间（0.50..=2.00，步长 0.01）。
const GAMMA_SEARCH_MIN_STEPS: usize = 50;
const GAMMA_SEARCH_MAX_STEPS: usize = 200;
const MIN_GRAY_STRIP_DYNAMIC_RANGE: f64 = 0.20;
const MAX_GRAY_STRIP_MONO_DROP: f64 = 0.05;

/// 读卡失败错误码（与 HTTP 400 `detail.error_code` 一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardReadErrorCode {
    ImageUnsupported,
    InvalidLayout,
    FiducialsNotFound,
    OrientationUnknown,
    Mirrored,
    TooSkewed,
    LowResolution,
}

impl CardReadErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ImageUnsupported => "card_image_unsupported",
            Self::InvalidLayout => "card_layout_invalid",
            Self::FiducialsNotFound => "card_fiducials_not_found",
            Self::OrientationUnknown => "card_orientation_unknown",
            Self::Mirrored => "card_mirrored",
            Self::TooSkewed => "card_too_skewed",
            Self::LowResolution => "card_low_resolution",
        }
    }
}

/// 读卡失败结构：携带稳定错误码与中文用户提示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardReadError {
    pub code: CardReadErrorCode,
    pub message: String,
}

impl CardReadError {
    fn new(code: CardReadErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for CardReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for CardReadError {}

/// 读卡所需的单格布局与加工参数（坐标以卡片左下角为原点，mm，y 向上）。
#[derive(Debug, Clone, PartialEq)]
pub struct CardCellSpec {
    pub cell_number: usize,
    pub x_mm: f64,
    pub y_mm: f64,
    pub size_mm: f64,
    pub power: i32,
    pub speed: i32,
    pub passes: i32,
}

/// 读卡所需的测试卡完整布局。
#[derive(Debug, Clone, PartialEq)]
pub struct CardLayoutSpec {
    pub width_mm: f64,
    pub height_mm: f64,
    pub fiducials: [FiducialMark; 4],
    pub orientation_mark: SquareMark,
    pub cells: Vec<CardCellSpec>,
    pub gray_strip: GrayStripLayout,
}

impl From<&TestCardLayout> for CardLayoutSpec {
    fn from(card: &TestCardLayout) -> Self {
        Self {
            width_mm: card.width_mm,
            height_mm: card.height_mm,
            fiducials: card.fiducials,
            orientation_mark: card.orientation_mark,
            cells: card
                .cells
                .iter()
                .enumerate()
                .map(|(index, cell)| CardCellSpec {
                    cell_number: index + 1,
                    x_mm: cell.x_mm,
                    y_mm: cell.y_mm,
                    size_mm: cell.size_mm,
                    power: cell.power,
                    speed: cell.speed,
                    passes: cell.passes.max(1),
                })
                .collect(),
            gray_strip: card.gray_strip.clone(),
        }
    }
}

/// 单个格子的读数结果。
#[derive(Debug, Clone, PartialEq)]
pub struct CellReading {
    pub cell_number: usize,
    pub power: i32,
    pub speed: i32,
    pub passes: i32,
    pub darkness: f64,
    pub std_dev: f64,
    pub uneven: bool,
    pub overexposed_ratio: f64,
}

/// 灰阶条单级的读数结果。
#[derive(Debug, Clone, PartialEq)]
pub struct GrayStepReading {
    pub index: usize,
    pub gray: u8,
    pub darkness: f64,
    pub overexposed_ratio: f64,
}

/// 推荐的通用雕刻参数。
#[derive(Debug, Clone, PartialEq)]
pub struct RecommendedParams {
    pub cell_number: usize,
    pub laser_max_power: i32,
    pub feed_rate: i32,
    pub passes: i32,
    pub darkness: f64,
    pub met_target: bool,
}

/// 推荐的照片雕刻参数（附可选中间调伽马）。
#[derive(Debug, Clone, PartialEq)]
pub struct PhotoRecommendation {
    pub cell_number: usize,
    pub laser_max_power: i32,
    pub feed_rate: i32,
    pub passes: i32,
    pub darkness: f64,
    pub met_target: bool,
    pub midtone_gamma: Option<f64>,
}

/// 读卡给出的雕刻与照片两组推荐。
#[derive(Debug, Clone, PartialEq)]
pub struct CardRecommendations {
    pub raster: RecommendedParams,
    pub photo: PhotoRecommendation,
}

/// 读卡置信度分级。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardReadConfidence {
    High,
    Medium,
    Low,
}

impl CardReadConfidence {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }
}

/// 读卡质量与置信说明。
#[derive(Debug, Clone, PartialEq)]
pub struct CardReadQuality {
    pub confidence: CardReadConfidence,
    pub summary: String,
    pub orientation_mark_error_mm: f64,
    pub max_angle_deviation_deg: f64,
    pub min_px_per_mm: f64,
    pub background_mean: f64,
    pub background_uniformity: f64,
    pub glare_detected: bool,
    pub midtone_fit_rmse: Option<f64>,
    pub midtone_note: String,
}

/// 读卡完整输出（纯内存，不含磁盘路径）。
#[derive(Debug, Clone, PartialEq)]
pub struct CardReadResult {
    pub rectified_png: Vec<u8>,
    pub rectified_width: u32,
    pub rectified_height: u32,
    pub rectified_px_per_mm: f64,
    pub cells: Vec<CellReading>,
    pub gray_strip: Vec<GrayStepReading>,
    pub recommendations: CardRecommendations,
    pub warnings: Vec<String>,
    pub quality: CardReadQuality,
}

/// 灰阶条中间调拟合结果。
#[derive(Debug, Clone, PartialEq)]
pub struct MidtoneFitOutcome {
    pub gamma: Option<f64>,
    pub rmse: Option<f64>,
    pub warning: Option<String>,
}

/// 已校验的卡片四角与方向标记中心（统一使用卡面 y 向下坐标 `(x_mm, height_mm - y_mm)`）。
struct ValidatedLayout {
    width_mm: f64,
    height_mm: f64,
    /// `[TL, TR, BR, BL]` 定位块中心（y 向下 mm）。
    fid_centers_down: [(f64, f64); 4],
    /// `[TL, TR, BR, BL]` 定位块原始结构。
    fid_marks: [FiducialMark; 4],
    fid_size_mm: f64,
    span_x_mm: f64,
    span_y_mm: f64,
    /// 方向小方块中心（y 向下 mm）与边长。
    om_center_down: (f64, f64),
    om_size_mm: f64,
}

impl CardLayoutSpec {
    fn validate(&self) -> Result<ValidatedLayout, CardReadError> {
        let invalid = |msg: &str| CardReadError::new(CardReadErrorCode::InvalidLayout, msg);
        if !self.width_mm.is_finite()
            || !self.height_mm.is_finite()
            || self.width_mm < 15.0
            || self.height_mm < 15.0
        {
            return Err(invalid("测试卡布局尺寸无效"));
        }
        if self.cells.is_empty() {
            return Err(invalid("测试卡布局缺少格子定义"));
        }
        for cell in &self.cells {
            if !cell.x_mm.is_finite()
                || !cell.y_mm.is_finite()
                || !cell.size_mm.is_finite()
                || cell.size_mm <= 0.0
                || cell.speed <= 0
                || cell.power < 0
                || cell.passes < 1
            {
                return Err(invalid("测试卡格子布局或参数无效"));
            }
        }
        if !self.orientation_mark.x_mm.is_finite()
            || !self.orientation_mark.y_mm.is_finite()
            || !self.orientation_mark.size_mm.is_finite()
            || self.orientation_mark.size_mm <= 0.0
        {
            return Err(invalid("测试卡方向标记布局无效"));
        }
        if self.gray_strip.steps.len() < 2
            || !self.gray_strip.x_mm.is_finite()
            || !self.gray_strip.y_mm.is_finite()
            || !self.gray_strip.step_width_mm.is_finite()
            || !self.gray_strip.height_mm.is_finite()
            || self.gray_strip.step_width_mm <= 0.0
            || self.gray_strip.height_mm <= 0.0
        {
            return Err(invalid("测试卡灰阶条布局无效"));
        }

        let mut tl = None;
        let mut tr = None;
        let mut br = None;
        let mut bl = None;
        for mark in self.fiducials {
            if !mark.x_mm.is_finite()
                || !mark.y_mm.is_finite()
                || !mark.size_mm.is_finite()
                || mark.size_mm <= 0.0
            {
                return Err(invalid("测试卡定位标记坐标无效"));
            }
            match mark.corner {
                FiducialCorner::TopLeft => tl = Some(mark),
                FiducialCorner::TopRight => tr = Some(mark),
                FiducialCorner::BottomRight => br = Some(mark),
                FiducialCorner::BottomLeft => bl = Some(mark),
            }
        }
        let (Some(tl), Some(tr), Some(br), Some(bl)) = (tl, tr, br, bl) else {
            return Err(invalid("测试卡布局缺少完整的四个角定位标记"));
        };
        let to_down = |x: f64, y: f64, size: f64| {
            let cx = x + size * 0.5;
            let cy = y + size * 0.5;
            (cx, self.height_mm - cy)
        };
        let c_tl = to_down(tl.x_mm, tl.y_mm, tl.size_mm);
        let c_tr = to_down(tr.x_mm, tr.y_mm, tr.size_mm);
        let c_br = to_down(br.x_mm, br.y_mm, br.size_mm);
        let c_bl = to_down(bl.x_mm, bl.y_mm, bl.size_mm);
        let span_x_mm = ((c_tr.0 - c_tl.0) + (c_br.0 - c_bl.0)) * 0.5;
        let span_y_mm = ((c_bl.1 - c_tl.1) + (c_br.1 - c_tr.1)) * 0.5;
        if span_x_mm < 10.0 || span_y_mm < 10.0 {
            return Err(invalid("测试卡四角定位标记间距过小"));
        }
        let fid_size_mm = (tl.size_mm + tr.size_mm + br.size_mm + bl.size_mm) * 0.25;
        let om_center_down = to_down(
            self.orientation_mark.x_mm,
            self.orientation_mark.y_mm,
            self.orientation_mark.size_mm,
        );
        Ok(ValidatedLayout {
            width_mm: self.width_mm,
            height_mm: self.height_mm,
            fid_centers_down: [c_tl, c_tr, c_br, c_bl],
            fid_marks: [tl, tr, br, bl],
            fid_size_mm,
            span_x_mm,
            span_y_mm,
            om_center_down,
            om_size_mm: self.orientation_mark.size_mm,
        })
    }
}

/// 综合测试卡拍照读卡主入口。
pub fn read_test_card(
    image_bytes: &[u8],
    layout: &CardLayoutSpec,
) -> Result<CardReadResult, CardReadError> {
    let vlayout = layout.validate()?;
    let (rgb, gray) = decode_and_prepare(image_bytes)?;

    // 2. 找四角定位块与方向小方块
    let detection = detect_card_quad(&gray, &vlayout)?;

    // 3. 校验透视与分辨率，并生成摆正图
    let mut warnings = Vec::new();
    let geom = check_geometry(&detection.corners_px, &vlayout, &mut warnings)?;

    let rect_px_per_mm = DEFAULT_RECTIFIED_PX_PER_MM
        .min(MAX_RECTIFIED_EDGE_PX / vlayout.width_mm.max(vlayout.height_mm))
        .max(4.0);
    let rect_w = (vlayout.width_mm * rect_px_per_mm).round().max(16.0) as u32;
    let rect_h = (vlayout.height_mm * rect_px_per_mm).round().max(16.0) as u32;
    let dst_pts = [
        (
            (vlayout.fid_centers_down[0].0 * rect_px_per_mm) as f32,
            (vlayout.fid_centers_down[0].1 * rect_px_per_mm) as f32,
        ),
        (
            (vlayout.fid_centers_down[1].0 * rect_px_per_mm) as f32,
            (vlayout.fid_centers_down[1].1 * rect_px_per_mm) as f32,
        ),
        (
            (vlayout.fid_centers_down[2].0 * rect_px_per_mm) as f32,
            (vlayout.fid_centers_down[2].1 * rect_px_per_mm) as f32,
        ),
        (
            (vlayout.fid_centers_down[3].0 * rect_px_per_mm) as f32,
            (vlayout.fid_centers_down[3].1 * rect_px_per_mm) as f32,
        ),
    ];
    let src_pts = detection.corners_px.map(|(x, y)| (x as f32, y as f32));
    let rect_proj = Projection::from_control_points(src_pts, dst_pts).ok_or_else(|| {
        CardReadError::new(
            CardReadErrorCode::TooSkewed,
            "无法求解透视变换，请尽量正对测试卡重新拍摄",
        )
    })?;
    let mut rect_rgb = RgbImage::from_pixel(rect_w, rect_h, Rgb([255, 255, 255]));
    warp_into(
        &rgb,
        &rect_proj,
        Interpolation::Bilinear,
        Rgb([255, 255, 255]),
        &mut rect_rgb,
    );
    let mut rect_gray = GrayImage::from_pixel(rect_w, rect_h, Luma([255]));
    warp_into(
        &gray,
        &rect_proj,
        Interpolation::Bilinear,
        Luma([255]),
        &mut rect_gray,
    );

    let mut rectified_png = Vec::new();
    DynamicImage::ImageRgb8(rect_rgb)
        .write_to(&mut Cursor::new(&mut rectified_png), ImageFormat::Png)
        .map_err(|e| {
            CardReadError::new(
                CardReadErrorCode::ImageUnsupported,
                format!("编码摆正图失败: {e}"),
            )
        })?;

    // 4. 背景估计、光照均匀度、每格与灰阶条深浅测量
    let bg_model = estimate_background(&rect_gray, layout, &vlayout, rect_px_per_mm);
    if bg_model.median < 80.0 {
        warnings.push("照片整体偏暗，建议在光线充足处重新拍摄".into());
    }
    if bg_model.spread_ratio > BG_NONUNIFORM_WARN_RATIO {
        warnings.push(format!(
            "卡面光照不均（背景亮度差异约 {:.0}%），已按局部背景补偿，但仍建议在均匀光线下重拍",
            bg_model.spread_ratio * 100.0
        ));
    }

    let mut glare_detected = bg_model.localized_glare;
    let mut cells = Vec::with_capacity(layout.cells.len());
    for cell in &layout.cells {
        let stats = sample_rect_middle_60(
            &rect_gray,
            cell.x_mm,
            cell.y_mm,
            cell.size_mm,
            cell.size_mm,
            vlayout.height_mm,
            rect_px_per_mm,
        );
        let cx = cell.x_mm + cell.size_mm * 0.5;
        let cy = cell.y_mm + cell.size_mm * 0.5;
        let local_bg = bg_model.eval(cx, cy).max(1.0);
        let darkness = ((local_bg - stats.mean) / local_bg).clamp(0.0, 1.0);
        let norm_std = stats.std_dev / local_bg;
        let uneven = norm_std > CELL_UNEVEN_NORM_STD_THRESHOLD;
        if stats.overexposed_ratio >= CELL_GLARE_RATIO_THRESHOLD {
            glare_detected = true;
        }
        cells.push(CellReading {
            cell_number: cell.cell_number,
            power: cell.power,
            speed: cell.speed,
            passes: cell.passes,
            darkness,
            std_dev: stats.std_dev,
            uneven,
            overexposed_ratio: stats.overexposed_ratio,
        });
    }

    let mut gray_strip = Vec::with_capacity(layout.gray_strip.steps.len());
    for step in &layout.gray_strip.steps {
        let stats = sample_rect_middle_60(
            &rect_gray,
            step.x_mm,
            layout.gray_strip.y_mm,
            layout.gray_strip.step_width_mm,
            layout.gray_strip.height_mm,
            vlayout.height_mm,
            rect_px_per_mm,
        );
        let cx = step.x_mm + layout.gray_strip.step_width_mm * 0.5;
        let cy = layout.gray_strip.y_mm + layout.gray_strip.height_mm * 0.5;
        let local_bg = bg_model.eval(cx, cy).max(1.0);
        let darkness = ((local_bg - stats.mean) / local_bg).clamp(0.0, 1.0);
        // 第 0 级纯白不出光不按烧蚀区判反光，其余色阶若大面积过曝则判定存在反光
        if step.gray < 255 && stats.overexposed_ratio >= CELL_GLARE_RATIO_THRESHOLD {
            glare_detected = true;
        }
        gray_strip.push(GrayStepReading {
            index: step.index,
            gray: step.gray,
            darkness,
            overexposed_ratio: stats.overexposed_ratio,
        });
    }
    if glare_detected {
        warnings
            .push("检测到卡面存在强反光或过曝区域，读数可能偏浅，建议调整角度避开反光重拍".into());
    }
    if detection.orientation_mark_error_mm > 1.0 {
        warnings.push(format!(
            "方向标记对齐偏差较大（约 {:.2} mm），建议平放测试卡正拍以提高精度",
            detection.orientation_mark_error_mm
        ));
    }

    // 5. 推荐参数与中间调伽马
    let (raster_rec, raster_warn) = pick_recommendation(&cells, RASTER_MIN_DARKNESS, "雕刻");
    let (photo_base, photo_warn) = pick_recommendation(&cells, PHOTO_MIN_DARKNESS, "照片");
    if let Some(w) = raster_warn {
        warnings.push(w);
    }
    if let Some(w) = photo_warn {
        warnings.push(w);
    }

    let gray_pairs: Vec<(u8, f64)> = gray_strip.iter().map(|s| (s.gray, s.darkness)).collect();
    let midtone = fit_midtone_gamma(&gray_pairs);
    if let Some(w) = midtone.warning {
        warnings.push(w);
    }
    let midtone_note = format!(
        "中间调按灰阶条的功率 / 速度标定（功率 S{}、速度 {} mm/min）",
        layout.gray_strip.power, layout.gray_strip.speed
    );

    let recommendations = CardRecommendations {
        raster: raster_rec,
        photo: PhotoRecommendation {
            cell_number: photo_base.cell_number,
            laser_max_power: photo_base.laser_max_power,
            feed_rate: photo_base.feed_rate,
            passes: photo_base.passes,
            darkness: photo_base.darkness,
            met_target: photo_base.met_target,
            midtone_gamma: midtone.gamma,
        },
    };

    let confidence = classify_confidence(
        &warnings,
        detection.orientation_mark_error_mm,
        geom.max_angle_deviation_deg,
        bg_model.uniformity,
        glare_detected,
        recommendations.raster.met_target,
        recommendations.photo.met_target,
    );
    let summary = build_quality_summary(
        confidence,
        detection.orientation_mark_error_mm,
        bg_model.uniformity,
        glare_detected,
    );

    let quality = CardReadQuality {
        confidence,
        summary,
        orientation_mark_error_mm: detection.orientation_mark_error_mm,
        max_angle_deviation_deg: geom.max_angle_deviation_deg,
        min_px_per_mm: geom.min_px_per_mm,
        background_mean: bg_model.median,
        background_uniformity: bg_model.uniformity,
        glare_detected,
        midtone_fit_rmse: midtone.rmse,
        midtone_note,
    };

    Ok(CardReadResult {
        rectified_png,
        rectified_width: rect_w,
        rectified_height: rect_h,
        rectified_px_per_mm: rect_px_per_mm,
        cells,
        gray_strip,
        recommendations,
        warnings,
        quality,
    })
}

/// 识别 ISOBMFF `ftyp` 头里的 HEIC / HEIF 品牌标识。
pub fn is_heic_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || &bytes[4..8] != b"ftyp" {
        return false;
    }
    let box_len = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let limit = box_len.min(bytes.len()).min(64);
    const HEIC_BRANDS: [[u8; 4]; 10] = [
        *b"heic", *b"heix", *b"hevc", *b"hevx", *b"heim", *b"heis", *b"hevm", *b"hevs", *b"mif1",
        *b"msf1",
    ];
    let major = &bytes[8..12];
    if HEIC_BRANDS.iter().any(|b| b == major) {
        return true;
    }
    let mut off = 16usize;
    while off + 4 <= limit {
        let brand = &bytes[off..off + 4];
        if HEIC_BRANDS.iter().any(|b| b == brand) {
            return true;
        }
        off += 4;
    }
    false
}

/// 第 1 步：解码、限制长边 ≤ 2000 px、透明底展平到白色并生成灰度图。
fn decode_and_prepare(image_bytes: &[u8]) -> Result<(RgbImage, GrayImage), CardReadError> {
    if image_bytes.is_empty() {
        return Err(CardReadError::new(
            CardReadErrorCode::ImageUnsupported,
            "照片文件为空，请重新上传 JPG 或 PNG 照片",
        ));
    }
    if is_heic_bytes(image_bytes) {
        return Err(CardReadError::new(
            CardReadErrorCode::ImageUnsupported,
            "暂不支持 HEIC/HEIF 格式，请把照片存成 JPG 再传",
        ));
    }
    let (w, h) = ImageReader::new(Cursor::new(image_bytes))
        .with_guessed_format()
        .map_err(|_| {
            CardReadError::new(
                CardReadErrorCode::ImageUnsupported,
                "无法解析照片格式，请把照片存成 JPG 或 PNG 再传",
            )
        })?
        .into_dimensions()
        .map_err(|_| {
            CardReadError::new(
                CardReadErrorCode::ImageUnsupported,
                "无法解析照片格式，请把照片存成 JPG 或 PNG 再传",
            )
        })?;
    if w < 32 || h < 32 {
        return Err(CardReadError::new(
            CardReadErrorCode::LowResolution,
            "照片分辨率过低，请重新拍摄清晰的测试卡照片",
        ));
    }
    if w > MAX_INPUT_DIM_PX
        || h > MAX_INPUT_DIM_PX
        || u64::from(w) * u64::from(h) > MAX_INPUT_TOTAL_PIXELS
    {
        return Err(CardReadError::new(
            CardReadErrorCode::ImageUnsupported,
            "照片分辨率过大（单边不超过 12000 像素且总像素不超过 6400 万），请压缩后再传",
        ));
    }
    let mut reader = ImageReader::new(Cursor::new(image_bytes))
        .with_guessed_format()
        .map_err(|_| {
            CardReadError::new(
                CardReadErrorCode::ImageUnsupported,
                "无法解析照片格式，请把照片存成 JPG 或 PNG 再传",
            )
        })?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_INPUT_DIM_PX);
    limits.max_image_height = Some(MAX_INPUT_DIM_PX);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|_| {
        CardReadError::new(
            CardReadErrorCode::ImageUnsupported,
            "无法解析照片格式或尺寸超限，请把照片存成 JPG 或 PNG 再传",
        )
    })?;
    // 超大图（含 RGBA）先缩到 <= 2000px 再展平白底，避免给整张大图分配双份 RGBA/RGB 缓冲
    let max_side = w.max(h);
    let scaled = if max_side > MAX_INPUT_EDGE_PX {
        let scale = f64::from(MAX_INPUT_EDGE_PX) / f64::from(max_side);
        let nw = (f64::from(w) * scale).round().max(1.0) as u32;
        let nh = (f64::from(h) * scale).round().max(1.0) as u32;
        decoded.resize_exact(nw, nh, FilterType::Triangle)
    } else {
        decoded
    };
    let resized_rgb = flatten_to_rgb_on_white(&scaled);
    let gray = DynamicImage::ImageRgb8(resized_rgb.clone()).to_luma8();
    Ok((resized_rgb, gray))
}

fn flatten_to_rgb_on_white(img: &DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.to_rgb8();
    }
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut out = RgbImage::new(w, h);
    for (x, y, px) in rgba.enumerate_pixels() {
        let a = u16::from(px.0[3]);
        let inv = 255 - a;
        let blend = |c: u8| ((u16::from(c) * a + 255 * inv + 127) / 255) as u8;
        out.put_pixel(x, y, Rgb([blend(px.0[0]), blend(px.0[1]), blend(px.0[2])]));
    }
    out
}

/// 轻微 3×3 二项平滑（`[1,2,1; 2,4,2; 1,2,1] / 16`），仅用于定位块二值化抗噪，不用于深浅测量。
fn smooth_binomial_3x3(gray: &GrayImage) -> GrayImage {
    let (w, h) = gray.dimensions();
    if w < 3 || h < 3 {
        return gray.clone();
    }
    let raw = gray.as_raw();
    let wu = w as usize;
    let hu = h as usize;
    let mut out = vec![0_u8; wu * hu];
    for y in 0..hu {
        let ym = y.saturating_sub(1);
        let yp = (y + 1).min(hu - 1);
        let r0 = &raw[ym * wu..(ym + 1) * wu];
        let r1 = &raw[y * wu..(y + 1) * wu];
        let r2 = &raw[yp * wu..(yp + 1) * wu];
        let dst = &mut out[y * wu..(y + 1) * wu];
        for x in 0..wu {
            let xm = x.saturating_sub(1);
            let xp = (x + 1).min(wu - 1);
            let sum = u32::from(r0[xm])
                + 2 * u32::from(r0[x])
                + u32::from(r0[xp])
                + 2 * u32::from(r1[xm])
                + 4 * u32::from(r1[x])
                + 2 * u32::from(r1[xp])
                + u32::from(r2[xm])
                + 2 * u32::from(r2[x])
                + u32::from(r2[xp]);
            dst[x] = ((sum + 8) >> 4) as u8;
        }
    }
    GrayImage::from_raw(w, h, out).expect("smoothed image size matches")
}

/// 64 位积分图，用于任意窗口半径的局部自适应二值化（无溢出风险）。
struct IntegralImageU64 {
    width: usize,
    /// 尺寸 `(width + 1) × (height + 1)`。
    data: Vec<u64>,
}

impl IntegralImageU64 {
    fn build(gray: &GrayImage) -> Self {
        let width = gray.width() as usize;
        let height = gray.height() as usize;
        let stride = width + 1;
        let mut data = vec![0_u64; stride * (height + 1)];
        let raw = gray.as_raw();
        for y in 0..height {
            let mut row_sum = 0_u64;
            let src_off = y * width;
            let prev_off = y * stride;
            let curr_off = (y + 1) * stride;
            for x in 0..width {
                row_sum += u64::from(raw[src_off + x]);
                data[curr_off + x + 1] = data[prev_off + x + 1] + row_sum;
            }
        }
        Self { width, data }
    }

    /// 闭区间 `[x0..=x1] × [y0..=y1]` 的像素和与像素数。
    fn rect_mean(&self, x0: usize, y0: usize, x1: usize, y1: usize) -> f64 {
        let stride = self.width + 1;
        let a = self.data[y0 * stride + x0];
        let b = self.data[y0 * stride + (x1 + 1)];
        let c = self.data[(y1 + 1) * stride + x0];
        let d = self.data[(y1 + 1) * stride + (x1 + 1)];
        let sum = d + a - b - c;
        let area = (x1 - x0 + 1) * (y1 - y0 + 1);
        sum as f64 / area.max(1) as f64
    }
}

/// 局部自适应二值化：暗块前景 = 255，亮背景 = 0。
fn binarize_local_adaptive(
    gray: &GrayImage,
    integral: &IntegralImageU64,
    radius: usize,
    min_delta: f64,
    rel_delta: f64,
) -> GrayImage {
    let w = gray.width() as usize;
    let h = gray.height() as usize;
    let raw = gray.as_raw();
    let mut out = vec![0_u8; w * h];
    for y in 0..h {
        let y0 = y.saturating_sub(radius);
        let y1 = (y + radius).min(h - 1);
        let row_off = y * w;
        for x in 0..w {
            let x0 = x.saturating_sub(radius);
            let x1 = (x + radius).min(w - 1);
            let mean = integral.rect_mean(x0, y0, x1, y1);
            let delta = min_delta.max(mean * rel_delta);
            if f64::from(raw[row_off + x]) + delta < mean {
                out[row_off + x] = 255;
            }
        }
    }
    GrayImage::from_raw(gray.width(), gray.height(), out).expect("binary size matches")
}

/// 全局 Otsu 二值化：暗块前景 = 255，亮背景 = 0。
fn binarize_otsu_dark(gray: &GrayImage) -> GrayImage {
    let thresh = otsu_threshold(gray);
    let out: Vec<u8> = gray
        .as_raw()
        .iter()
        .map(|&v| if v <= thresh { 255 } else { 0 })
        .collect();
    GrayImage::from_raw(gray.width(), gray.height(), out).expect("otsu binary size matches")
}

/// 连通暗块的几何特征（含二阶中心矩提取的旋转不变长宽比与实心度）。
#[derive(Debug, Clone)]
struct Blob {
    area: u32,
    cx: f64,
    cy: f64,
    bbox_fill: f64,
    axis_ratio: f64,
    moment_fill: f64,
    dark_center: bool,
}

fn extract_blobs(binary: &GrayImage) -> Vec<Blob> {
    let labels = connected_components(binary, Connectivity::Four, Luma([0_u8]));
    let w = binary.width() as usize;
    let h = binary.height() as usize;
    let label_raw = labels.as_raw();
    let max_label = label_raw.iter().copied().max().unwrap_or(0) as usize;
    if max_label == 0 {
        return Vec::new();
    }

    #[derive(Clone)]
    struct Acc {
        area: u32,
        min_x: u32,
        max_x: u32,
        min_y: u32,
        max_y: u32,
        sum_x: f64,
        sum_y: f64,
        sum_xx: f64,
        sum_yy: f64,
        sum_xy: f64,
    }

    let mut accs = vec![
        Acc {
            area: 0,
            min_x: u32::MAX,
            max_x: 0,
            min_y: u32::MAX,
            max_y: 0,
            sum_x: 0.0,
            sum_y: 0.0,
            sum_xx: 0.0,
            sum_yy: 0.0,
            sum_xy: 0.0,
        };
        max_label + 1
    ];

    for y in 0..h {
        let yf = y as f64;
        let row = &label_raw[y * w..(y + 1) * w];
        for (x, &lbl) in row.iter().enumerate() {
            if lbl == 0 {
                continue;
            }
            let xf = x as f64;
            let xu = x as u32;
            let yu = y as u32;
            let a = &mut accs[lbl as usize];
            a.area += 1;
            a.min_x = a.min_x.min(xu);
            a.max_x = a.max_x.max(xu);
            a.min_y = a.min_y.min(yu);
            a.max_y = a.max_y.max(yu);
            a.sum_x += xf;
            a.sum_y += yf;
            a.sum_xx += xf * xf;
            a.sum_yy += yf * yf;
            a.sum_xy += xf * yf;
        }
    }

    let bin_raw = binary.as_raw();
    let mut blobs = Vec::new();
    for a in accs.into_iter().skip(1) {
        if a.area < 4 {
            continue;
        }
        let n = f64::from(a.area);
        let cx = a.sum_x / n;
        let cy = a.sum_y / n;
        let bw = (a.max_x - a.min_x + 1) as f64;
        let bh = (a.max_y - a.min_y + 1) as f64;
        let bbox_fill = n / (bw * bh).max(1.0);
        // 离散格点方差补 1/12，使小尺寸实心方块的连续二阶矩严格等于 s^2 / 12
        let mu20 = (a.sum_xx / n - cx * cx).max(0.0) + (1.0 / 12.0);
        let mu02 = (a.sum_yy / n - cy * cy).max(0.0) + (1.0 / 12.0);
        let mu11 = a.sum_xy / n - cx * cy;
        let trace = mu20 + mu02;
        let disc = ((mu20 - mu02).powi(2) + 4.0 * mu11 * mu11).sqrt();
        let lam1 = (0.5 * (trace + disc)).max(1e-9);
        let lam2 = (0.5 * (trace - disc)).max(1e-9);
        let axis_ratio = (lam1 / lam2).sqrt();
        let moment_fill = n / (12.0 * (lam1 * lam2).sqrt()).max(1e-9);

        let ix = cx.round().clamp(0.0, (w - 1) as f64) as usize;
        let iy = cy.round().clamp(0.0, (h - 1) as f64) as usize;
        let mut dark_hits = 0usize;
        let mut total_hits = 0usize;
        for ny in iy.saturating_sub(1)..=(iy + 1).min(h - 1) {
            for nx in ix.saturating_sub(1)..=(ix + 1).min(w - 1) {
                total_hits += 1;
                if bin_raw[ny * w + nx] > 0 {
                    dark_hits += 1;
                }
            }
        }
        let dark_center = dark_hits * 2 >= total_hits;

        blobs.push(Blob {
            area: a.area,
            cx,
            cy,
            bbox_fill,
            axis_ratio,
            moment_fill,
            dark_center,
        });
    }
    blobs
}

/// 定位结果：`corners_px` 按 `[TL, TR, BR, BL]` 对应布局四角。
struct QuadDetection {
    corners_px: [(f64, f64); 4],
    orientation_mark_error_mm: f64,
    is_mirrored: bool,
    score: f64,
}

enum StrategyOutcome {
    Matched(QuadDetection),
    QuadWithoutOrientation,
    Nothing,
}

fn detect_card_quad(
    gray: &GrayImage,
    vlayout: &ValidatedLayout,
) -> Result<QuadDetection, CardReadError> {
    let smooth = smooth_binomial_3x3(gray);
    let integral = IntegralImageU64::build(&smooth);
    let min_dim = (gray.width().min(gray.height())) as usize;
    let r_large = (min_dim / 10).clamp(24, 150);
    let r_small = (min_dim / 22).clamp(14, 64);

    let binaries = [
        binarize_local_adaptive(&smooth, &integral, r_large, 14.0, 0.12),
        binarize_otsu_dark(&smooth),
        binarize_local_adaptive(&smooth, &integral, r_small, 10.0, 0.08),
    ];

    let mut saw_quad_without_orientation = false;
    let mut best_mirrored: Option<QuadDetection> = None;

    for binary in &binaries {
        match find_quad_in_binary(gray, binary, vlayout) {
            StrategyOutcome::Matched(det) if !det.is_mirrored => return Ok(det),
            StrategyOutcome::Matched(det) => {
                // 镜像拍摄直接记录；若后续策略也没有非镜像解，则返回 card_mirrored
                if best_mirrored.as_ref().is_none_or(|b| det.score > b.score) {
                    best_mirrored = Some(det);
                }
            }
            StrategyOutcome::QuadWithoutOrientation => {
                saw_quad_without_orientation = true;
            }
            StrategyOutcome::Nothing => {}
        }
    }

    if best_mirrored.is_some() {
        return Err(CardReadError::new(
            CardReadErrorCode::Mirrored,
            "照片可能被镜像，请关闭镜像或水平翻转后重新上传",
        ));
    }
    if saw_quad_without_orientation {
        return Err(CardReadError::new(
            CardReadErrorCode::OrientationUnknown,
            "找到了四个定位块但无法识别卡片朝向（未检出左下角方向标记），请确保四个角清晰完整",
        ));
    }
    Err(CardReadError::new(
        CardReadErrorCode::FiducialsNotFound,
        "没找到四个定位块，请把整张测试卡完整拍进画面并保持清晰对焦；卡片四周要露出一圈没烧过的底板，或垫一张浅色纸再拍",
    ))
}

fn find_quad_in_binary(
    gray: &GrayImage,
    binary: &GrayImage,
    vlayout: &ValidatedLayout,
) -> StrategyOutcome {
    let blobs = extract_blobs(binary);
    if blobs.len() < 4 {
        return StrategyOutcome::Nothing;
    }
    let img_area = f64::from(gray.width()) * f64::from(gray.height());
    let max_fid_area = (img_area * 0.05).max(100.0) as u32;

    let mut fid_cands: Vec<usize> = blobs
        .iter()
        .enumerate()
        .filter(|(_, b)| {
            b.area >= 36
                && b.area <= max_fid_area
                && b.axis_ratio <= 2.6
                && (0.58..=1.38).contains(&b.moment_fill)
                && b.bbox_fill >= 0.38
                && b.dark_center
        })
        .map(|(i, _)| i)
        .collect();
    if fid_cands.len() < 4 {
        return StrategyOutcome::Nothing;
    }

    let small_cands: Vec<usize> = blobs
        .iter()
        .enumerate()
        .filter(|(_, b)| {
            b.area >= 4
                && b.area <= max_fid_area
                && b.axis_ratio <= 2.8
                && (0.42..=1.55).contains(&b.moment_fill)
                && b.bbox_fill >= 0.32
        })
        .map(|(i, _)| i)
        .collect();

    // 按面积升序滑动窗口聚类：四角实心定位块在中等透视下（近大远小面积比 ≤ 5.5）落在同一窗口，
    // 借此先在相近尺寸簇中定位，再用全局凸包池兜底极端梯形透视。
    fid_cands.sort_by_key(|&i| blobs[i].area);

    let mut tested_quads: HashSet<[usize; 4]> = HashSet::new();
    let mut best_match: Option<QuadDetection> = None;
    let mut saw_clean_quad = false;

    // 返回这一池里是否有匹配上的四边形（外面据此决定要不要再试全局池，不在闭包外读 best_match）
    let mut test_pool = |pool: &[usize]| -> bool {
        let mut matched = false;
        if pool.len() < 4 {
            return matched;
        }
        let n = pool.len();
        for a in 0..n {
            for b in (a + 1)..n {
                for c in (b + 1)..n {
                    for d in (c + 1)..n {
                        let mut key = [pool[a], pool[b], pool[c], pool[d]];
                        key.sort_unstable();
                        if !tested_quads.insert(key) {
                            continue;
                        }
                        match evaluate_candidate_quad(key, &blobs, &small_cands, gray, vlayout) {
                            QuadEval::Matched(det) => {
                                matched = true;
                                let better = match &best_match {
                                    None => true,
                                    Some(prev) => {
                                        // 优先非镜像高分解；同为镜像或同为非镜像按分值比较
                                        (prev.is_mirrored && !det.is_mirrored)
                                            || (prev.is_mirrored == det.is_mirrored
                                                && det.score > prev.score)
                                    }
                                };
                                if better {
                                    best_match = Some(det);
                                }
                            }
                            QuadEval::ValidGeometryNoOrientation => {
                                saw_clean_quad = true;
                            }
                            QuadEval::Rejected => {}
                        }
                    }
                }
            }
        }
        matched
    };
    let mut any_matched = false;

    let mut prev_anchor_area = 0.0_f64;
    for start in 0..fid_cands.len() {
        let anchor_area = f64::from(blobs[fid_cands[start]].area);
        if start > 0 && anchor_area < prev_anchor_area * 1.08 {
            continue;
        }
        prev_anchor_area = anchor_area;
        let mut end = start;
        while end < fid_cands.len() && f64::from(blobs[fid_cands[end]].area) <= anchor_area * 5.5 {
            end += 1;
        }
        let group = &fid_cands[start..end];
        if group.len() < 4 {
            continue;
        }
        for pool in build_quad_pools(group, &blobs) {
            any_matched |= test_pool(&pool);
        }
    }

    // 补充全局凸包池：强透视下远端定位块面积按透视比例三次方缩小（可能超 5.5 倍），
    // 但四角仍在全部暗块的外凸包上；由单角局域雅可比校验确保不会误把格子当定位块。
    if !any_matched {
        for pool in build_quad_pools(&fid_cands, &blobs) {
            test_pool(&pool);
        }
    }

    if let Some(det) = best_match {
        StrategyOutcome::Matched(det)
    } else if saw_clean_quad {
        StrategyOutcome::QuadWithoutOrientation
    } else {
        StrategyOutcome::Nothing
    }
}

/// 从一个面积相近的暗块簇中抽取最可能包含四角定位块的候选顶点池（凸包 + 剥离一层外壳以抵御背景杂点）。
fn build_quad_pools(group: &[usize], blobs: &[Blob]) -> Vec<Vec<usize>> {
    if group.len() <= 12 {
        return vec![group.to_vec()];
    }
    let hull = convex_hull_indices(group, blobs);
    let mut pools = Vec::new();
    pools.push(cap_extreme_vertices(&hull, blobs, 12));
    // 若外围有 1~3 个桌面暗块干扰，剥掉最外凸包后再取内层凸包
    let hull_set: HashSet<usize> = hull.iter().copied().collect();
    let inner: Vec<usize> = group
        .iter()
        .copied()
        .filter(|i| !hull_set.contains(i))
        .collect();
    if inner.len() >= 4 {
        let inner_hull = convex_hull_indices(&inner, blobs);
        pools.push(cap_extreme_vertices(&inner_hull, blobs, 12));
    }
    pools
}

fn convex_hull_indices(indices: &[usize], blobs: &[Blob]) -> Vec<usize> {
    let mut pts: Vec<usize> = indices.to_vec();
    pts.sort_by(|&a, &b| {
        blobs[a]
            .cx
            .total_cmp(&blobs[b].cx)
            .then_with(|| blobs[a].cy.total_cmp(&blobs[b].cy))
    });
    if pts.len() <= 3 {
        return pts;
    }
    let cross = |o: usize, a: usize, b: usize| -> f64 {
        (blobs[a].cx - blobs[o].cx) * (blobs[b].cy - blobs[o].cy)
            - (blobs[a].cy - blobs[o].cy) * (blobs[b].cx - blobs[o].cx)
    };
    let mut lower = Vec::new();
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper = Vec::new();
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

fn cap_extreme_vertices(indices: &[usize], blobs: &[Blob], limit: usize) -> Vec<usize> {
    if indices.len() <= limit {
        return indices.to_vec();
    }
    let mut picked = Vec::new();
    let mut seen = HashSet::new();
    for step in 0..16 {
        let angle = (step as f64) * std::f64::consts::PI / 8.0;
        let (dx, dy) = (angle.cos(), angle.sin());
        if let Some(&best) = indices.iter().max_by(|&&a, &&b| {
            let pa = blobs[a].cx * dx + blobs[a].cy * dy;
            let pb = blobs[b].cx * dx + blobs[b].cy * dy;
            pa.total_cmp(&pb)
        }) && seen.insert(best)
        {
            picked.push(best);
            if picked.len() >= limit {
                break;
            }
        }
    }
    picked
}

enum QuadEval {
    Matched(QuadDetection),
    ValidGeometryNoOrientation,
    Rejected,
}

fn evaluate_candidate_quad(
    quad_ids: [usize; 4],
    blobs: &[Blob],
    small_cands: &[usize],
    gray: &GrayImage,
    vlayout: &ValidatedLayout,
) -> QuadEval {
    // 1. 按图像坐标（y 向下）顺时针排列四个中心点，使有向面积 > 0（对应 TL -> TR -> BR -> BL）
    let mut ordered = quad_ids;
    let mx = ordered.iter().map(|&i| blobs[i].cx).sum::<f64>() * 0.25;
    let my = ordered.iter().map(|&i| blobs[i].cy).sum::<f64>() * 0.25;
    ordered.sort_by(|&a, &b| {
        let aa = (blobs[a].cy - my).atan2(blobs[a].cx - mx);
        let ab = (blobs[b].cy - my).atan2(blobs[b].cx - mx);
        aa.total_cmp(&ab)
    });
    let pts = ordered.map(|i| (blobs[i].cx, blobs[i].cy));
    let signed_area = quad_signed_area(&pts);
    if signed_area < 400.0 {
        return QuadEval::Rejected;
    }
    // 严格凸四边形检验
    for i in 0..4 {
        let p0 = pts[i];
        let p1 = pts[(i + 1) % 4];
        let p2 = pts[(i + 2) % 4];
        if cross_2d((p1.0 - p0.0, p1.1 - p0.1), (p2.0 - p1.0, p2.1 - p1.1)) <= 0.0 {
            return QuadEval::Rejected;
        }
    }

    // 2. 四角暗块平均面积与四边形面积之比必须匹配布局里的 (fid_size^2) / (span_x * span_y)
    let expected_area_ratio =
        (vlayout.fid_size_mm * vlayout.fid_size_mm) / (vlayout.span_x_mm * vlayout.span_y_mm);
    let mean_blob_area = ordered
        .iter()
        .map(|&i| f64::from(blobs[i].area))
        .sum::<f64>()
        * 0.25;
    let ratio_factor = (mean_blob_area / signed_area) / expected_area_ratio;
    if !(0.40..=2.20).contains(&ratio_factor) {
        return QuadEval::Rejected;
    }

    // 3. 粗几何约束（宽松容忍大透视，确保真实但偏斜过重的卡能走到 card_too_skewed 而不是误报找不到）
    let (max_angle_dev, max_edge_ratio) = quad_angle_and_edge_stats(&pts);
    if max_angle_dev > 55.0 || max_edge_ratio > 2.8 {
        return QuadEval::Rejected;
    }

    // 4. 遍历 8 种姿态（4 种旋转 × 是否镜像），结合局域雅可比校验与方向小方块匹配
    struct SymHit {
        corners_px: [(f64, f64); 4],
        is_mirrored: bool,
        om_err_mm: f64,
        has_blob: bool,
        contrast_ratio: f64,
        score: f64,
    }

    let mut any_valid_homography = false;
    let mut hits: Vec<SymHit> = Vec::new();
    let layout_pts_f32 = vlayout.fid_centers_down.map(|(x, y)| (x as f32, y as f32));
    let expected_aspect = vlayout.span_x_mm / vlayout.span_y_mm;

    for is_mirrored in [false, true] {
        for shift in 0..4 {
            let perm = if !is_mirrored {
                [
                    ordered[shift],
                    ordered[(shift + 1) % 4],
                    ordered[(shift + 2) % 4],
                    ordered[(shift + 3) % 4],
                ]
            } else {
                [
                    ordered[shift],
                    ordered[(shift + 3) % 4],
                    ordered[(shift + 2) % 4],
                    ordered[(shift + 1) % 4],
                ]
            };
            let img_pts = perm.map(|i| (blobs[i].cx, blobs[i].cy));
            let top_len = dist_2d(img_pts[0], img_pts[1]);
            let bot_len = dist_2d(img_pts[3], img_pts[2]);
            let left_len = dist_2d(img_pts[0], img_pts[3]);
            let right_len = dist_2d(img_pts[1], img_pts[2]);
            let obs_aspect = ((top_len + bot_len) * 0.5) / ((left_len + right_len) * 0.5).max(1e-6);
            let aspect_err = (obs_aspect / expected_aspect).max(expected_aspect / obs_aspect);
            if aspect_err > 2.2 {
                continue;
            }

            let img_pts_f32 = img_pts.map(|(x, y)| (x as f32, y as f32));
            let Some(proj) = Projection::from_control_points(layout_pts_f32, img_pts_f32) else {
                continue;
            };

            // 逐个角按局域透视雅可比检查定位块面积是否真的像 4×4 mm，彻底排除“3 定位块 + 1 格子”
            let mut fid_area_ok = true;
            let mut fid_area_err_sum = 0.0_f64;
            for k in 0..4 {
                let jac = local_jacobian_det(&proj, vlayout.fid_centers_down[k]);
                if !jac.is_finite() || jac <= 1e-3 {
                    fid_area_ok = false;
                    break;
                }
                let pred_area = vlayout.fid_size_mm * vlayout.fid_size_mm * jac;
                let ratio = f64::from(blobs[perm[k]].area) / pred_area;
                if !(0.45..=2.10).contains(&ratio) {
                    fid_area_ok = false;
                    break;
                }
                fid_area_err_sum += (ratio.ln()).abs();
            }
            if !fid_area_ok {
                continue;
            }
            any_valid_homography = true;

            // 在当前姿态下检测左下角方向小方块
            if let Some((has_blob, om_err_mm, contrast_ratio)) =
                check_orientation_mark_at(gray, &proj, vlayout, &perm, blobs, small_cands)
            {
                let area_fit_bonus = 1.0 / (1.0 + fid_area_err_sum);
                let err_bonus = 1.0 / (1.0 + om_err_mm);
                let blob_bonus = if has_blob { 2.0 } else { 1.0 };
                let score = blob_bonus
                    * contrast_ratio
                    * err_bonus
                    * area_fit_bonus
                    * (signed_area.sqrt() / 100.0).min(3.0);
                hits.push(SymHit {
                    corners_px: img_pts,
                    is_mirrored,
                    om_err_mm,
                    has_blob,
                    contrast_ratio,
                    score,
                });
            }
        }
    }

    if !any_valid_homography {
        return QuadEval::Rejected;
    }

    if hits.is_empty() {
        return QuadEval::ValidGeometryNoOrientation;
    }

    // 要求唯一明确的方向命中，防止多个角同时像方向标记导致误判
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    let best = &hits[0];
    if hits.len() >= 2 {
        let second = &hits[1];
        let clearly_better = (best.has_blob
            && !second.has_blob
            && best.contrast_ratio > 1.4 * second.contrast_ratio)
            || (best.score > 1.75 * second.score
                && best.contrast_ratio > 1.4 * second.contrast_ratio);
        if !clearly_better {
            return QuadEval::ValidGeometryNoOrientation;
        }
    }

    QuadEval::Matched(QuadDetection {
        corners_px: best.corners_px,
        orientation_mark_error_mm: best.om_err_mm,
        is_mirrored: best.is_mirrored,
        score: best.score,
    })
}

/// 在给定 `card_mm_down -> photo_px` 透视下，验证预测位置是否存在方向小方块。
fn check_orientation_mark_at(
    gray: &GrayImage,
    proj: &Projection,
    vlayout: &ValidatedLayout,
    fid_perm: &[usize; 4],
    blobs: &[Blob],
    small_cands: &[usize],
) -> Option<(bool, f64, f64)> {
    let om_down = vlayout.om_center_down;
    let pred_px = *proj * (om_down.0 as f32, om_down.1 as f32);
    let (pred_x, pred_y) = (f64::from(pred_px.0), f64::from(pred_px.1));
    let (w, h) = (f64::from(gray.width()), f64::from(gray.height()));
    if !(0.0..w).contains(&pred_x) || !(0.0..h).contains(&pred_y) {
        return None;
    }

    let jac = local_jacobian_det(proj, om_down);
    if !jac.is_finite() || jac <= 1e-3 {
        return None;
    }
    let local_px_per_mm = jac.sqrt();
    let pred_side = vlayout.om_size_mm * local_px_per_mm;
    let pred_area = pred_side * pred_side;

    // 采样方向标记内部与相邻空隙亮度，与左下定位块自身对比度比较
    let om_mean = sample_projected_square_mean(gray, proj, om_down, vlayout.om_size_mm * 0.65)?;
    let bl_down = vlayout.fid_centers_down[3];
    let bl_mean = sample_projected_square_mean(gray, proj, bl_down, vlayout.fid_size_mm * 0.60)?;
    // 方向标记右侧与上方 2.2 mm 处在 test_card 布局中永远是留白空隙
    let clear_right = (om_down.0 + vlayout.om_size_mm * 1.4, om_down.1);
    let clear_above = (om_down.0, om_down.1 - vlayout.fid_size_mm * 0.75);
    let bl_clear = (bl_down.0, bl_down.1 - vlayout.fid_size_mm * 0.90);
    let om_bg = match (
        sample_projected_square_mean(gray, proj, clear_right, 1.2),
        sample_projected_square_mean(gray, proj, clear_above, 1.2),
    ) {
        (Some(a), Some(b)) => (a + b) * 0.5,
        (Some(a), None) | (None, Some(a)) => a,
        (None, None) => return None,
    };
    let bl_bg = sample_projected_square_mean(gray, proj, bl_clear, 1.4).unwrap_or(om_bg);
    let fid_contrast = (bl_bg - bl_mean).max(1.0);
    let om_contrast = (om_bg - om_mean).max(0.0);
    let contrast_ratio = om_contrast / fid_contrast;

    // 1. 优先在二值化小连通域中找精准匹配（排除 4 个定位块自身）
    let bl_blob = &blobs[fid_perm[3]];
    let max_dist = (pred_side * 1.0)
        .max(vlayout.fid_size_mm * local_px_per_mm * 0.45)
        .max(4.0);
    let inv = proj.invert();
    let mut best_blob: Option<(f64, f64)> = None; // (dist, om_err_mm)
    for &idx in small_cands {
        if fid_perm.contains(&idx) {
            continue;
        }
        let b = &blobs[idx];
        let d = dist_2d((b.cx, b.cy), (pred_x, pred_y));
        if d > max_dist {
            continue;
        }
        let area_vs_bl = f64::from(b.area) / f64::from(bl_blob.area).max(1.0);
        let area_vs_pred = f64::from(b.area) / pred_area.max(1.0);
        // 理论面积比 = (1.5 / 4.0)^2 = 0.1406
        if !(0.04..=0.48).contains(&area_vs_bl) || !(0.20..=3.20).contains(&area_vs_pred) {
            continue;
        }
        let back = inv * (b.cx as f32, b.cy as f32);
        let err_mm = dist_2d((f64::from(back.0), f64::from(back.1)), om_down);
        if err_mm <= MAX_ORIENTATION_MARK_ERR_MM && best_blob.as_ref().is_none_or(|prev| d < prev.0)
        {
            best_blob = Some((d, err_mm));
        }
    }

    if let Some((_, err_mm)) = best_blob
        && om_contrast >= 10.0
        && contrast_ratio >= 0.25
    {
        return Some((true, err_mm, contrast_ratio));
    }

    // 2. 兜底：若轻微模糊让小方向块与左下定位块粘连，仅在强灰度对比下放行
    if om_contrast >= 18.0 && contrast_ratio >= 0.48 {
        return Some((false, 0.5, contrast_ratio));
    }
    None
}

fn sample_projected_square_mean(
    gray: &GrayImage,
    proj: &Projection,
    center_mm_down: (f64, f64),
    size_mm: f64,
) -> Option<f64> {
    let half = size_mm * 0.5;
    let w = gray.width() as i32;
    let h = gray.height() as i32;
    let mut sum = 0.0_f64;
    let mut count = 0usize;
    // 5×5 网格采样，既抗噪又不受像素尺寸大小影响
    for iy in 0..5 {
        let fy = -half + (f64::from(iy) + 0.5) * size_mm / 5.0;
        for ix in 0..5 {
            let fx = -half + (f64::from(ix) + 0.5) * size_mm / 5.0;
            let p = *proj
                * (
                    (center_mm_down.0 + fx) as f32,
                    (center_mm_down.1 + fy) as f32,
                );
            let px = p.0.round() as i32;
            let py = p.1.round() as i32;
            if px >= 0 && px < w && py >= 0 && py < h {
                sum += f64::from(gray.get_pixel(px as u32, py as u32).0[0]);
                count += 1;
            }
        }
    }
    (count >= 9).then_some(sum / count as f64)
}

fn local_jacobian_det(proj: &Projection, pt_mm: (f64, f64)) -> f64 {
    let eps = 0.25_f32;
    let (u, v) = (pt_mm.0 as f32, pt_mm.1 as f32);
    let px_p = *proj * (u + eps, v);
    let px_m = *proj * (u - eps, v);
    let py_p = *proj * (u, v + eps);
    let py_m = *proj * (u, v - eps);
    let denom = f64::from(2.0 * eps);
    let dx_du = f64::from(px_p.0 - px_m.0) / denom;
    let dy_du = f64::from(px_p.1 - px_m.1) / denom;
    let dx_dv = f64::from(py_p.0 - py_m.0) / denom;
    let dy_dv = f64::from(py_p.1 - py_m.1) / denom;
    (dx_du * dy_dv - dy_du * dx_dv).abs()
}

struct GeometryCheck {
    max_angle_deviation_deg: f64,
    min_px_per_mm: f64,
}

fn check_geometry(
    corners_px: &[(f64, f64); 4],
    vlayout: &ValidatedLayout,
    warnings: &mut Vec<String>,
) -> Result<GeometryCheck, CardReadError> {
    let top_px = dist_2d(corners_px[0], corners_px[1]);
    let bot_px = dist_2d(corners_px[3], corners_px[2]);
    let left_px = dist_2d(corners_px[0], corners_px[3]);
    let right_px = dist_2d(corners_px[1], corners_px[2]);

    let min_px_per_mm = [
        top_px / vlayout.span_x_mm,
        bot_px / vlayout.span_x_mm,
        left_px / vlayout.span_y_mm,
        right_px / vlayout.span_y_mm,
    ]
    .into_iter()
    .fold(f64::INFINITY, f64::min);

    let (max_angle_dev, max_edge_ratio) = quad_angle_and_edge_stats(corners_px);
    let obs_aspect = ((top_px + bot_px) * 0.5) / ((left_px + right_px) * 0.5).max(1e-6);
    let expected_aspect = vlayout.span_x_mm / vlayout.span_y_mm;
    let aspect_err = (obs_aspect / expected_aspect).max(expected_aspect / obs_aspect);

    if max_angle_dev > MAX_CORNER_ANGLE_DEV_DEG
        || max_edge_ratio > MAX_OPPOSITE_EDGE_RATIO
        || aspect_err > MAX_ASPECT_DISTORTION
    {
        return Err(CardReadError::new(
            CardReadErrorCode::TooSkewed,
            format!(
                "透视变形过大（角偏差 {:.1}°、对边比 {:.2}），请尽量正对测试卡重新拍摄",
                max_angle_dev, max_edge_ratio
            ),
        ));
    }
    if !min_px_per_mm.is_finite() || min_px_per_mm < MIN_EFFECTIVE_PX_PER_MM {
        return Err(CardReadError::new(
            CardReadErrorCode::LowResolution,
            format!(
                "测试卡在照片中太小（每毫米仅约 {:.1} 像素，至少需要 {:.0} 像素），请靠近一点重拍",
                min_px_per_mm.max(0.0),
                MIN_EFFECTIVE_PX_PER_MM
            ),
        ));
    }

    if max_angle_dev > WARN_CORNER_ANGLE_DEV_DEG || max_edge_ratio > WARN_OPPOSITE_EDGE_RATIO {
        warnings.push(format!(
            "拍摄角度偏斜（角偏差 {:.1}°），读数可能略有偏差，建议尽量正对测试卡重拍",
            max_angle_dev
        ));
    }
    if min_px_per_mm < WARN_EFFECTIVE_PX_PER_MM {
        warnings.push(format!(
            "测试卡在照片中占比较小（每毫米约 {:.1} 像素），建议靠近一点拍摄以提高读数精度",
            min_px_per_mm
        ));
    }

    Ok(GeometryCheck {
        max_angle_deviation_deg: max_angle_dev,
        min_px_per_mm,
    })
}

fn quad_signed_area(pts: &[(f64, f64); 4]) -> f64 {
    let mut sum = 0.0_f64;
    for i in 0..4 {
        let (x1, y1) = pts[i];
        let (x2, y2) = pts[(i + 1) % 4];
        sum += x1 * y2 - x2 * y1;
    }
    sum * 0.5
}

fn quad_angle_and_edge_stats(pts: &[(f64, f64); 4]) -> (f64, f64) {
    let mut max_angle_dev = 0.0_f64;
    for i in 0..4 {
        let prev = pts[(i + 3) % 4];
        let curr = pts[i];
        let next = pts[(i + 1) % 4];
        let v1 = (prev.0 - curr.0, prev.1 - curr.1);
        let v2 = (next.0 - curr.0, next.1 - curr.1);
        let len1 = (v1.0 * v1.0 + v1.1 * v1.1).sqrt();
        let len2 = (v2.0 * v2.0 + v2.1 * v2.1).sqrt();
        if len1 <= 1e-6 || len2 <= 1e-6 {
            return (90.0, f64::INFINITY);
        }
        let cos_a = ((v1.0 * v2.0 + v1.1 * v2.1) / (len1 * len2)).clamp(-1.0, 1.0);
        let angle_deg = cos_a.acos().to_degrees();
        max_angle_dev = max_angle_dev.max((angle_deg - 90.0).abs());
    }
    let e0 = dist_2d(pts[0], pts[1]);
    let e1 = dist_2d(pts[1], pts[2]);
    let e2 = dist_2d(pts[2], pts[3]);
    let e3 = dist_2d(pts[3], pts[0]);
    let horiz = e0.max(e2) / e0.min(e2).max(1e-6);
    let vert = e1.max(e3) / e1.min(e3).max(1e-6);
    (max_angle_dev, horiz.max(vert))
}

fn cross_2d(a: (f64, f64), b: (f64, f64)) -> f64 {
    a.0 * b.1 - a.1 * b.0
}

fn dist_2d(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// 二维线性光照平面背景模型：`B(x, y) = a * u + b * v + c`（`u, v` 为归一化坐标）。
struct BackgroundModel {
    a: f64,
    b: f64,
    c: f64,
    width_mm: f64,
    height_mm: f64,
    clamp_min: f64,
    clamp_max: f64,
    median: f64,
    spread_ratio: f64,
    uniformity: f64,
    localized_glare: bool,
}

impl BackgroundModel {
    fn eval(&self, x_mm: f64, y_mm: f64) -> f64 {
        let u = x_mm / self.width_mm - 0.5;
        let v = y_mm / self.height_mm - 0.5;
        (self.a * u + self.b * v + self.c).clamp(self.clamp_min, self.clamp_max)
    }
}

struct PatchSample {
    x_mm: f64,
    y_mm: f64,
    trimmed_mean: f64,
    overexposed_ratio: f64,
}

/// 采样卡面若干明确未出光区域（灰阶条第 0 级、四边留白边距、灰阶条上方空隙、格间空隙），
/// 稳健拟合二维光照平面并评估背景均匀度与局部反光。
fn estimate_background(
    rect_gray: &GrayImage,
    layout: &CardLayoutSpec,
    vlayout: &ValidatedLayout,
    px_per_mm: f64,
) -> BackgroundModel {
    let mut regions: Vec<(f64, f64, f64, f64)> = Vec::new(); // (x_mm, y_mm, w_mm, h_mm)
    let w = vlayout.width_mm;
    let h = vlayout.height_mm;
    let [tl, tr, br, bl] = vlayout.fid_marks;

    // 1. 灰阶条第 0 级（纯白不出光）
    if let Some(step0) = layout.gray_strip.steps.iter().find(|s| s.gray == 255) {
        let inset_x = layout.gray_strip.step_width_mm * SAMPLE_INSET_RATIO;
        let inset_y = layout.gray_strip.height_mm * SAMPLE_INSET_RATIO;
        regions.push((
            step0.x_mm + inset_x,
            layout.gray_strip.y_mm + inset_y,
            layout.gray_strip.step_width_mm * (1.0 - 2.0 * SAMPLE_INSET_RATIO),
            layout.gray_strip.height_mm * (1.0 - 2.0 * SAMPLE_INSET_RATIO),
        ));
    }

    // 2. 四角定位块之间的四条边距（避开定位块与方向小方块）
    let bot_x0 = layout.orientation_mark.x_mm + layout.orientation_mark.size_mm + 2.0;
    let bot_x1 = br.x_mm - 2.0;
    push_strip_patches(&mut regions, bot_x0, bot_x1, 0.5, bl.size_mm - 1.0, 3, true);

    let top_x0 = tl.x_mm + tl.size_mm + 2.0;
    let top_x1 = tr.x_mm - 2.0;
    push_strip_patches(
        &mut regions,
        top_x0,
        top_x1,
        tl.y_mm + 0.5,
        tl.size_mm - 1.0,
        3,
        true,
    );

    let left_y0 = bl.y_mm + bl.size_mm + 2.0;
    let left_y1 = tl.y_mm - 2.0;
    push_strip_patches(
        &mut regions,
        left_y0,
        left_y1,
        0.5,
        bl.size_mm - 1.0,
        3,
        false,
    );

    let right_y0 = br.y_mm + br.size_mm + 2.0;
    let right_y1 = tr.y_mm - 2.0;
    push_strip_patches(
        &mut regions,
        right_y0,
        right_y1,
        br.x_mm + 0.5,
        br.size_mm - 1.0,
        3,
        false,
    );

    // 3. 灰阶条上方与格子下方之间的空隙（test_card 固定 ≥ 4 mm，无标注）
    let min_cell_y = layout
        .cells
        .iter()
        .map(|c| c.y_mm)
        .fold(f64::INFINITY, f64::min);
    let gap_y0 = layout.gray_strip.y_mm + layout.gray_strip.height_mm + 0.7;
    let gap_y1 = min_cell_y - 0.7;
    if gap_y1 - gap_y0 >= 1.2 {
        let gx0 = layout.gray_strip.x_mm + 1.0;
        let gx1 = layout.gray_strip.x_mm
            + layout.gray_strip.steps.len() as f64 * layout.gray_strip.step_width_mm
            - 1.0;
        push_strip_patches(&mut regions, gx0, gx1, gap_y0, gap_y1 - gap_y0, 3, true);
    }

    // 4. 格子之间的空隙中心（收集去重后的列 x 与行 y，取相邻格之间的十字空隙）
    let mut xs: Vec<(f64, f64)> = layout.cells.iter().map(|c| (c.x_mm, c.size_mm)).collect();
    xs.sort_by(|a, b| a.0.total_cmp(&b.0));
    xs.dedup_by(|a, b| (a.0 - b.0).abs() < 0.2);
    let mut ys: Vec<(f64, f64)> = layout.cells.iter().map(|c| (c.y_mm, c.size_mm)).collect();
    ys.sort_by(|a, b| a.0.total_cmp(&b.0));
    ys.dedup_by(|a, b| (a.0 - b.0).abs() < 0.2);
    for wx in xs.windows(2) {
        let gx0 = wx[0].0 + wx[0].1 + 0.4;
        let gx1 = wx[1].0 - 0.4;
        if gx1 - gx0 < 1.0 {
            continue;
        }
        for wy in ys.windows(2) {
            let gy0 = wy[0].0 + wy[0].1 + 0.4;
            let gy1 = wy[1].0 - 0.4;
            if gy1 - gy0 >= 1.0 {
                regions.push((gx0, gy0, gx1 - gx0, gy1 - gy0));
            }
        }
    }

    let mut samples: Vec<PatchSample> = Vec::new();
    for (rx, ry, rw, rh) in regions {
        if let Some(s) = sample_patch_trimmed(rect_gray, rx, ry, rw, rh, h, px_per_mm) {
            samples.push(s);
        }
    }
    if samples.is_empty() {
        return BackgroundModel {
            a: 0.0,
            b: 0.0,
            c: 235.0,
            width_mm: w,
            height_mm: h,
            clamp_min: 1.0,
            clamp_max: 255.0,
            median: 235.0,
            spread_ratio: 0.0,
            uniformity: 1.0,
            localized_glare: false,
        };
    }

    let mut vals: Vec<f64> = samples.iter().map(|s| s.trimmed_mean).collect();
    vals.sort_by(f64::total_cmp);
    let median = percentile_sorted(&vals, 0.50);
    let p10 = percentile_sorted(&vals, 0.10);
    let p90 = percentile_sorted(&vals, 0.90);
    let spread_ratio = if median > 1.0 {
        (p90 - p10) / median
    } else {
        1.0
    };

    // 仅在存在局部过曝斑块（背景中位数本身未截顶，但某些背景块大片 ≥ 252 且显著亮于中位数）时判背景反光，
    // 避免把纯白底合成图误报为反光。
    let localized_glare = median < 245.0
        && samples.iter().any(|s| {
            s.overexposed_ratio >= BG_LOCAL_GLARE_RATIO_THRESHOLD && s.trimmed_mean >= median + 12.0
        });

    let (a, b, c) = fit_robust_plane(&samples, w, h, median);
    let min_v = vals.first().copied().unwrap_or(median).max(1.0);
    let max_v = vals.last().copied().unwrap_or(median).min(255.0);
    // 兼顾离散采样块极差与二维光照平面在卡面四角间的整体落差（对角线性渐变时采样点多在内部，平面落差更准确）
    let plane_span_ratio = if median > 1.0 {
        (a.abs() + b.abs()) / median
    } else {
        1.0
    };
    let effective_spread = spread_ratio.max(plane_span_ratio);
    let uniformity = (1.0 - effective_spread).clamp(0.0, 1.0);

    BackgroundModel {
        a,
        b,
        c,
        width_mm: w,
        height_mm: h,
        clamp_min: min_v,
        clamp_max: max_v.max(min_v),
        median,
        spread_ratio: effective_spread,
        uniformity,
        localized_glare,
    }
}

fn push_strip_patches(
    out: &mut Vec<(f64, f64, f64, f64)>,
    span_start: f64,
    span_end: f64,
    fixed_start: f64,
    fixed_thickness: f64,
    count: usize,
    horizontal: bool,
) {
    let span = span_end - span_start;
    if span < 3.0 || fixed_thickness < 1.0 || count == 0 {
        return;
    }
    let patch_len = (span / (count as f64 * 2.0)).clamp(1.5, 4.0);
    for i in 0..count {
        let frac = (i as f64 + 0.5) / count as f64;
        let center = span_start + span * frac;
        let p0 = (center - patch_len * 0.5).max(span_start);
        let p1 = (center + patch_len * 0.5).min(span_end);
        if p1 - p0 < 1.0 {
            continue;
        }
        if horizontal {
            out.push((p0, fixed_start, p1 - p0, fixed_thickness));
        } else {
            out.push((fixed_start, p0, fixed_thickness, p1 - p0));
        }
    }
}

fn sample_patch_trimmed(
    rect_gray: &GrayImage,
    x_mm: f64,
    y_mm: f64,
    w_mm: f64,
    h_mm: f64,
    card_height_mm: f64,
    px_per_mm: f64,
) -> Option<PatchSample> {
    let (px0, py0, px1, py1) = mm_rect_to_px_bounds(
        x_mm,
        y_mm,
        w_mm,
        h_mm,
        card_height_mm,
        px_per_mm,
        rect_gray.width(),
        rect_gray.height(),
    )?;
    let mut pixels = Vec::with_capacity(((px1 - px0) * (py1 - py0)) as usize);
    let mut over = 0usize;
    for y in py0..py1 {
        for x in px0..px1 {
            let v = rect_gray.get_pixel(x, y).0[0];
            if v >= OVEREXPOSED_LUMA {
                over += 1;
            }
            pixels.push(v);
        }
    }
    if pixels.len() < 4 {
        return None;
    }
    let total = pixels.len();
    pixels.sort_unstable();
    let trim = total / 10;
    let slice = &pixels[trim..(total - trim).max(trim + 1)];
    let trimmed_mean = slice.iter().map(|&v| f64::from(v)).sum::<f64>() / slice.len() as f64;
    Some(PatchSample {
        x_mm: x_mm + w_mm * 0.5,
        y_mm: y_mm + h_mm * 0.5,
        trimmed_mean,
        overexposed_ratio: over as f64 / total as f64,
    })
}

/// 迭代重加权最小二乘（Huber 风格）拟合 `B(u, v) = a*u + b*v + c`，既精确补偿线性亮度渐变，又抑制局部污点/反光点。
fn fit_robust_plane(
    samples: &[PatchSample],
    width_mm: f64,
    height_mm: f64,
    fallback_c: f64,
) -> (f64, f64, f64) {
    if samples.len() < 3 {
        return (0.0, 0.0, fallback_c);
    }
    let mut weights = vec![1.0_f64; samples.len()];
    let mut coeffs = (0.0, 0.0, fallback_c);
    for _iter in 0..3 {
        let Some(next) = solve_weighted_plane(samples, &weights, width_mm, height_mm) else {
            return (0.0, 0.0, fallback_c);
        };
        coeffs = next;
        let mut abs_res: Vec<f64> = samples
            .iter()
            .map(|s| {
                let u = s.x_mm / width_mm - 0.5;
                let v = s.y_mm / height_mm - 0.5;
                (s.trimmed_mean - (coeffs.0 * u + coeffs.1 * v + coeffs.2)).abs()
            })
            .collect();
        let mut sorted = abs_res.clone();
        sorted.sort_by(f64::total_cmp);
        let scale = (percentile_sorted(&sorted, 0.50) * 1.4826).max(3.0);
        let huber_k = 2.0 * scale;
        for (w_slot, r) in weights.iter_mut().zip(abs_res.drain(..)) {
            *w_slot = if r <= huber_k { 1.0 } else { huber_k / r };
        }
    }
    coeffs
}

fn solve_weighted_plane(
    samples: &[PatchSample],
    weights: &[f64],
    width_mm: f64,
    height_mm: f64,
) -> Option<(f64, f64, f64)> {
    let mut m = [[0.0_f64; 3]; 3];
    let mut rhs = [0.0_f64; 3];
    for (s, &wt) in samples.iter().zip(weights) {
        let u = s.x_mm / width_mm - 0.5;
        let v = s.y_mm / height_mm - 0.5;
        let f = [u, v, 1.0];
        for r in 0..3 {
            rhs[r] += wt * f[r] * s.trimmed_mean;
            for c in 0..3 {
                m[r][c] += wt * f[r] * f[c];
            }
        }
    }
    solve_3x3(m, rhs)
}

fn solve_3x3(a: [[f64; 3]; 3], b: [f64; 3]) -> Option<(f64, f64, f64)> {
    let det = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1])
        - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
        + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    if !det.is_finite() || det.abs() < 1e-9 {
        return None;
    }
    let det_col = |col: usize| {
        let mut m = a;
        for r in 0..3 {
            m[r][col] = b[r];
        }
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let x = det_col(0) / det;
    let y = det_col(1) / det;
    let z = det_col(2) / det;
    (x.is_finite() && y.is_finite() && z.is_finite()).then_some((x, y, z))
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let idx = p.clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
    let lo = idx.floor() as usize;
    let hi = idx.ceil() as usize;
    let frac = idx - lo as f64;
    sorted[lo] * (1.0 - frac) + sorted[hi] * frac
}

struct RectSampleStats {
    mean: f64,
    std_dev: f64,
    overexposed_ratio: f64,
}

fn sample_rect_middle_60(
    rect_gray: &GrayImage,
    x_mm: f64,
    y_mm: f64,
    w_mm: f64,
    h_mm: f64,
    card_height_mm: f64,
    px_per_mm: f64,
) -> RectSampleStats {
    let ix = w_mm * SAMPLE_INSET_RATIO;
    let iy = h_mm * SAMPLE_INSET_RATIO;
    let Some((px0, py0, px1, py1)) = mm_rect_to_px_bounds(
        x_mm + ix,
        y_mm + iy,
        w_mm * (1.0 - 2.0 * SAMPLE_INSET_RATIO),
        h_mm * (1.0 - 2.0 * SAMPLE_INSET_RATIO),
        card_height_mm,
        px_per_mm,
        rect_gray.width(),
        rect_gray.height(),
    ) else {
        return RectSampleStats {
            mean: 255.0,
            std_dev: 0.0,
            overexposed_ratio: 0.0,
        };
    };
    let mut sum = 0.0_f64;
    let mut sum_sq = 0.0_f64;
    let mut over = 0usize;
    let mut count = 0usize;
    for y in py0..py1 {
        for x in px0..px1 {
            let v = rect_gray.get_pixel(x, y).0[0];
            if v >= OVEREXPOSED_LUMA {
                over += 1;
            }
            let vf = f64::from(v);
            sum += vf;
            sum_sq += vf * vf;
            count += 1;
        }
    }
    if count == 0 {
        return RectSampleStats {
            mean: 255.0,
            std_dev: 0.0,
            overexposed_ratio: 0.0,
        };
    }
    let n = count as f64;
    let mean = sum / n;
    let var = (sum_sq / n - mean * mean).max(0.0);
    RectSampleStats {
        mean,
        std_dev: var.sqrt(),
        overexposed_ratio: over as f64 / n,
    }
}

fn mm_rect_to_px_bounds(
    x_mm: f64,
    y_mm: f64,
    w_mm: f64,
    h_mm: f64,
    card_height_mm: f64,
    px_per_mm: f64,
    img_w: u32,
    img_h: u32,
) -> Option<(u32, u32, u32, u32)> {
    if img_w == 0 || img_h == 0 || w_mm <= 0.0 || h_mm <= 0.0 {
        return None;
    }
    let fx0 = (x_mm * px_per_mm).floor();
    let fx1 = ((x_mm + w_mm) * px_per_mm).ceil();
    // 卡片坐标 y 向上，摆正图像坐标 y 向下
    let fy0 = ((card_height_mm - (y_mm + h_mm)) * px_per_mm).floor();
    let fy1 = ((card_height_mm - y_mm) * px_per_mm).ceil();
    let x0 = fx0.clamp(0.0, img_w as f64) as u32;
    let x1 = fx1.clamp(0.0, img_w as f64) as u32;
    let y0 = fy0.clamp(0.0, img_h as f64) as u32;
    let y1 = fy1.clamp(0.0, img_h as f64) as u32;
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

/// 按规则推荐参数：在 `darkness ≥ min_darkness && !uneven` 的格子里选 `power / speed` 最小
/// （精确交叉相乘比较，平局取 `speed` 更高、再取编号更小）；无达标格时回退选最深格并给警告。
fn pick_recommendation(
    cells: &[CellReading],
    min_darkness: f64,
    label: &str,
) -> (RecommendedParams, Option<String>) {
    let compare_energy = |a: &CellReading, b: &CellReading| {
        let lhs = i128::from(a.power) * i128::from(b.speed);
        let rhs = i128::from(b.power) * i128::from(a.speed);
        lhs.cmp(&rhs)
            .then_with(|| b.speed.cmp(&a.speed))
            .then_with(|| a.cell_number.cmp(&b.cell_number))
    };

    if let Some(best) = cells
        .iter()
        .filter(|c| c.darkness >= min_darkness && !c.uneven)
        .min_by(|a, b| compare_energy(a, b))
    {
        return (
            RecommendedParams {
                cell_number: best.cell_number,
                laser_max_power: best.power,
                feed_rate: best.speed,
                passes: best.passes,
                darkness: best.darkness,
                met_target: true,
            },
            None,
        );
    }

    let any_reached_darkness = cells.iter().any(|c| c.darkness >= min_darkness);
    // 均未达标：选最深的一格（同深度优先不烧焦、能量低、速度快）
    let deepest = cells
        .iter()
        .max_by(|a, b| {
            a.darkness
                .total_cmp(&b.darkness)
                .then_with(|| (!a.uneven).cmp(&(!b.uneven)))
                .then_with(|| compare_energy(b, a))
        })
        .expect("validated layout always has at least one cell");

    let warning = if any_reached_darkness {
        format!(
            "{label}：达到目标深浅（≥ {:.2}）的格子均疑似烧焦或不均匀，已回退选最深格 #{}，建议调整功率速度或检查材料表面后重烧",
            min_darkness, deepest.cell_number
        )
    } else {
        format!("{label}：整体偏浅，建议加大功率或降低速度重烧")
    };
    (
        RecommendedParams {
            cell_number: deepest.cell_number,
            laser_max_power: deepest.power,
            feed_rate: deepest.speed,
            passes: deepest.passes,
            darkness: deepest.darkness,
            met_target: false,
        },
        Some(warning),
    )
}

/// 由灰阶条各级的 `(gray_u8, measured_darkness)` 求解中间调伽马 `g`（与 `raster::apply_tone_gamma` 同向）：
/// - `t_i = 1 - gray_i / 255` 为设定深浅；
/// - `m_i = d_i / d_last` 为归一化实测响应，分段线性插值成 `m(t)`；
/// - 抖动前按 `255 × (v / 255)^g` 调整后，等效指令深浅为 `1 - (1 - t)^g`，
///   在 `0.50..=2.00` 以 `0.01` 步长最小化 `Σ (m(1 - (1 - t_i)^g) - t_i)^2`；
/// - 结果夹到 `MIN_MIDTONE_GAMMA..=MAX_MIDTONE_GAMMA`。
pub fn fit_midtone_gamma(steps: &[(u8, f64)]) -> MidtoneFitOutcome {
    if steps.len() < 3 {
        return MidtoneFitOutcome {
            gamma: None,
            rmse: None,
            warning: Some("灰阶条级数不足，无法计算中间调".into()),
        };
    }
    let mut pairs: Vec<(f64, f64)> = steps
        .iter()
        .map(|&(gray, d)| (1.0 - f64::from(gray) / 255.0, d.clamp(0.0, 1.0)))
        .collect();
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));

    let d_first = pairs.first().map(|p| p.1).unwrap_or(0.0);
    let d_last = pairs.last().map(|p| p.1).unwrap_or(0.0);
    let dynamic_range = d_last - d_first;
    if d_last < MIN_GRAY_STRIP_DYNAMIC_RANGE || dynamic_range < MIN_GRAY_STRIP_DYNAMIC_RANGE {
        return MidtoneFitOutcome {
            gamma: None,
            rmse: None,
            warning: Some(format!(
                "灰阶条动态范围过小（最黑级深浅 {:.2}、跨度 {:.2}），无法标定中间调",
                d_last, dynamic_range
            )),
        };
    }

    let normalized: Vec<(f64, f64)> = pairs
        .iter()
        .map(|&(t, d)| (t, (d / d_last).clamp(0.0, 1.0)))
        .collect();

    if normalized[0].1 > 0.25 {
        return MidtoneFitOutcome {
            gamma: None,
            rmse: None,
            warning: Some("灰阶条第 0 级（未出光基准）读数偏深，未计算中间调".into()),
        };
    }

    // 检查单调性：允许极微小采样抖动（≤ 0.05 且不超过 2 处），明显回落则拒给中间调
    let mut significant_drops = 0usize;
    let mut max_drop = 0.0_f64;
    for w in normalized.windows(2) {
        let drop = w[0].1 - w[1].1;
        if drop > max_drop {
            max_drop = drop;
        }
        if drop > 0.015 {
            significant_drops += 1;
        }
    }
    if max_drop > MAX_GRAY_STRIP_MONO_DROP || significant_drops > 2 {
        return MidtoneFitOutcome {
            gamma: None,
            rmse: None,
            warning: Some(format!(
                "灰阶条深浅未单调递增（最大回落 {:.2}），可能存在反光、污损或定位偏差，未计算中间调",
                max_drop
            )),
        };
    }

    // 构造严格非降的分段线性响应节点 (t_i, m_i)
    let mut knots: Vec<(f64, f64)> = Vec::with_capacity(normalized.len());
    let mut running_max = 0.0_f64;
    for &(t, m) in &normalized {
        running_max = running_max.max(m);
        knots.push((t, running_max));
    }

    let eval_m = |x: f64| -> f64 {
        let x = x.clamp(0.0, 1.0);
        if x <= knots[0].0 {
            return knots[0].1;
        }
        for w in knots.windows(2) {
            let (t0, m0) = w[0];
            let (t1, m1) = w[1];
            if x <= t1 {
                let span = t1 - t0;
                if span <= 1e-12 {
                    return m1;
                }
                return m0 + (m1 - m0) * ((x - t0) / span);
            }
        }
        knots.last().map(|k| k.1).unwrap_or(1.0)
    };

    let mut best_g = 1.0_f64;
    let mut best_sse = f64::INFINITY;
    for step in GAMMA_SEARCH_MIN_STEPS..=GAMMA_SEARCH_MAX_STEPS {
        let g = step as f64 / 100.0;
        let mut sse = 0.0_f64;
        for &(t, _) in &knots {
            let adjusted_t = 1.0 - (1.0 - t).clamp(0.0, 1.0).powf(g);
            let actual = eval_m(adjusted_t);
            let diff = actual - t;
            sse += diff * diff;
        }
        if sse < best_sse {
            best_sse = sse;
            best_g = g;
        }
    }

    let clamped = best_g.clamp(MIN_MIDTONE_GAMMA, MAX_MIDTONE_GAMMA);
    let rounded = (clamped * 100.0).round() / 100.0;
    let rmse = (best_sse / knots.len() as f64).sqrt();
    let warning = if (step_at_boundary(rounded)) && rmse > 0.12 {
        Some(format!(
            "灰阶条非线性较强，中间调已触及搜索边界 {rounded:.2}，建议微调照片功率后重测"
        ))
    } else {
        None
    };

    MidtoneFitOutcome {
        gamma: Some(rounded),
        rmse: Some(rmse),
        warning,
    }
}

fn step_at_boundary(gamma: f64) -> bool {
    let min_g = GAMMA_SEARCH_MIN_STEPS as f64 / 100.0;
    let max_g = GAMMA_SEARCH_MAX_STEPS as f64 / 100.0;
    (gamma - min_g).abs() < 1e-6 || (gamma - max_g).abs() < 1e-6
}

fn classify_confidence(
    warnings: &[String],
    om_err_mm: f64,
    max_angle_dev_deg: f64,
    bg_uniformity: f64,
    glare_detected: bool,
    raster_met: bool,
    photo_met: bool,
) -> CardReadConfidence {
    if glare_detected
        || bg_uniformity < 0.70
        || om_err_mm > 1.2
        || max_angle_dev_deg > 18.0
        || (!raster_met && !photo_met)
    {
        CardReadConfidence::Low
    } else if warnings.is_empty()
        && om_err_mm <= 0.5
        && max_angle_dev_deg <= 10.0
        && bg_uniformity >= 0.85
    {
        CardReadConfidence::High
    } else {
        CardReadConfidence::Medium
    }
}

fn build_quality_summary(
    confidence: CardReadConfidence,
    om_err_mm: f64,
    bg_uniformity: f64,
    glare_detected: bool,
) -> String {
    match confidence {
        CardReadConfidence::High => format!(
            "定位误差约 {:.2} mm，背景均匀度 {:.0}%，读卡结果可信度高",
            om_err_mm,
            bg_uniformity * 100.0
        ),
        CardReadConfidence::Medium => format!(
            "定位误差约 {:.2} mm，背景均匀度 {:.0}%，读卡可用但建议留意警告项",
            om_err_mm,
            bg_uniformity * 100.0
        ),
        CardReadConfidence::Low => {
            if glare_detected {
                format!(
                    "存在明显反光（定位误差 {:.2} mm，背景均匀度 {:.0}%），读卡可信度较低，建议避开反光重拍",
                    om_err_mm,
                    bg_uniformity * 100.0
                )
            } else {
                format!(
                    "定位误差约 {:.2} mm，背景均匀度 {:.0}%，读卡可信度较低，建议均匀光线正对重拍",
                    om_err_mm,
                    bg_uniformity * 100.0
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::{
        MaterialTestSpec, TestAxis, TestLabels, layout_material_test, material_test_cells,
    };
    use crate::test_card::{
        CARD_DEFAULT_CELL_GAP_MM, CARD_DEFAULT_CELL_SIZE_MM, CARD_DEFAULT_LABEL_HEIGHT_MM,
        layout_test_card,
    };
    use image::GenericImageView;
    use image::codecs::jpeg::JpegEncoder;

    fn sample_test_card() -> TestCardLayout {
        let mut spec = MaterialTestSpec::power_speed(5, 5, (252, 588), (1080, 2520), 1);
        spec.cell_size_mm = CARD_DEFAULT_CELL_SIZE_MM;
        spec.gap_mm = CARD_DEFAULT_CELL_GAP_MM;
        spec.fixed_interval_mm = Some(0.1);
        let cells = material_test_cells(&spec).unwrap();
        let label_spec = TestLabels {
            height_mm: CARD_DEFAULT_LABEL_HEIGHT_MM,
            power: 252,
            speed: 2520,
        };
        let matrix =
            layout_material_test(cells, TestAxis::Power, TestAxis::Speed, Some(&label_spec))
                .unwrap();
        layout_test_card(matrix, 420, 1800, 0.1, 1.5).unwrap()
    }

    struct SynthOptions {
        px_per_mm: f64,
        margin_px: u32,
        /// 卡片白底在定位块外侧的实体板材留边（mm），模拟真实木板/纸板比雕刻区略大。
        card_border_mm: f64,
        base_bg: f64,
        outer_bg: u8,
        /// 四角偏移 `(dx, dy)`（顺时针 TL, TR, BR, BL），用于施加透视变形。
        corner_offsets: [(f32, f32); 4],
        /// 旋转角度：0 / 90 / 180 / 270（顺时针）。
        rotate_deg: u16,
        /// 是否水平镜像。
        mirror_x: bool,
        /// 是否垂直镜像。
        mirror_y: bool,
        /// 是否省略方向小方块。
        omit_orientation_mark: bool,
        /// 是否裁掉右下定位块。
        crop_bottom_right_fiducial: bool,
        /// 亮度渐变幅度（从左上到右下乘数从 `1 + g/2` 降到 `1 - g/2`）。
        gradient_drop: f64,
        /// 均匀加性噪声幅度（±noise_amp）。
        noise_amp: f64,
        /// 是否施加 3×3 轻微模糊。
        blur: bool,
        /// 可选反光斑块（卡片 mm 坐标 `(x0, y0, x1, y1)`，区域亮度推至 255）。
        glare_rect_mm: Option<(f64, f64, f64, f64)>,
        /// 指定某格（1-based）绘制高方差烧焦斑纹。
        scorched_cell: Option<usize>,
        /// JPEG 质量（None 时编码 PNG）。
        jpeg_quality: Option<u8>,
    }

    impl Default for SynthOptions {
        fn default() -> Self {
            Self {
                px_per_mm: 10.0,
                margin_px: 80,
                card_border_mm: 4.0,
                base_bg: 232.0,
                outer_bg: 232,
                corner_offsets: [(0.0, 0.0); 4],
                rotate_deg: 0,
                mirror_x: false,
                mirror_y: false,
                omit_orientation_mark: false,
                crop_bottom_right_fiducial: false,
                gradient_drop: 0.0,
                noise_amp: 0.0,
                blur: false,
                glare_rect_mm: None,
                scorched_cell: None,
                jpeg_quality: Some(88),
            }
        }
    }

    fn fill_mm_rect(
        img: &mut GrayImage,
        card_h_mm: f64,
        px_per_mm: f64,
        margin: u32,
        x_mm: f64,
        y_mm: f64,
        w_mm: f64,
        h_mm: f64,
        val: u8,
    ) {
        let x0 = (f64::from(margin) + x_mm * px_per_mm).round().max(0.0) as u32;
        let x1 = (f64::from(margin) + (x_mm + w_mm) * px_per_mm)
            .round()
            .min(f64::from(img.width())) as u32;
        let y0 = (f64::from(margin) + (card_h_mm - (y_mm + h_mm)) * px_per_mm)
            .round()
            .max(0.0) as u32;
        let y1 = (f64::from(margin) + (card_h_mm - y_mm) * px_per_mm)
            .round()
            .min(f64::from(img.height())) as u32;
        for y in y0..y1 {
            for x in x0..x1 {
                img.put_pixel(x, y, Luma([val]));
            }
        }
    }

    fn draw_line(img: &mut GrayImage, x0: f64, y0: f64, x1: f64, y1: f64, val: u8) {
        let steps = ((x1 - x0).abs().max((y1 - y0).abs()).ceil() as usize).max(1);
        let w = img.width() as i32;
        let h = img.height() as i32;
        for i in 0..=steps {
            let t = i as f64 / steps as f64;
            let px = (x0 + (x1 - x0) * t).round() as i32;
            let py = (y0 + (y1 - y0) * t).round() as i32;
            if px >= 0 && px < w && py >= 0 && py < h {
                img.put_pixel(px as u32, py as u32, Luma([val]));
            }
        }
    }

    fn synthesize_card_photo(
        card: &TestCardLayout,
        cell_darkness: &[f64],
        gray_darkness: &[f64],
        opts: &SynthOptions,
    ) -> Vec<u8> {
        let card_w_px = (card.width_mm * opts.px_per_mm).round() as u32;
        let card_h_px = (card.height_mm * opts.px_per_mm).round() as u32;
        let w = card_w_px + opts.margin_px * 2;
        let h = card_h_px + opts.margin_px * 2;
        let mut canvas = GrayImage::from_pixel(w, h, Luma([opts.outer_bg]));
        // 卡片底面（含外侧实体板材留边）
        let bg_u8 = opts.base_bg.round().clamp(1.0, 255.0) as u8;
        fill_mm_rect(
            &mut canvas,
            card.height_mm,
            opts.px_per_mm,
            opts.margin_px,
            -opts.card_border_mm,
            -opts.card_border_mm,
            card.width_mm + 2.0 * opts.card_border_mm,
            card.height_mm + 2.0 * opts.card_border_mm,
            bg_u8,
        );

        let dark_to_luma = |d: f64| -> u8 {
            (opts.base_bg * (1.0 - d.clamp(0.0, 1.0)))
                .round()
                .clamp(0.0, 255.0) as u8
        };

        // 四角定位块（深浅 0.85）
        for mark in &card.fiducials {
            if opts.crop_bottom_right_fiducial && mark.corner == FiducialCorner::BottomRight {
                continue;
            }
            fill_mm_rect(
                &mut canvas,
                card.height_mm,
                opts.px_per_mm,
                opts.margin_px,
                mark.x_mm,
                mark.y_mm,
                mark.size_mm,
                mark.size_mm,
                dark_to_luma(0.85),
            );
        }
        // 左下方向小方块
        if !opts.omit_orientation_mark {
            fill_mm_rect(
                &mut canvas,
                card.height_mm,
                opts.px_per_mm,
                opts.margin_px,
                card.orientation_mark.x_mm,
                card.orientation_mark.y_mm,
                card.orientation_mark.size_mm,
                card.orientation_mark.size_mm,
                dark_to_luma(0.85),
            );
        }
        // 单线标注
        let label_luma = dark_to_luma(0.55);
        for stroke in &card.labels {
            for seg in stroke.windows(2) {
                let x0 = f64::from(opts.margin_px) + seg[0].0 * opts.px_per_mm;
                let y0 = f64::from(opts.margin_px) + (card.height_mm - seg[0].1) * opts.px_per_mm;
                let x1 = f64::from(opts.margin_px) + seg[1].0 * opts.px_per_mm;
                let y1 = f64::from(opts.margin_px) + (card.height_mm - seg[1].1) * opts.px_per_mm;
                draw_line(&mut canvas, x0, y0, x1, y1, label_luma);
            }
        }
        // 灰阶条
        for (step, &d) in card.gray_strip.steps.iter().zip(gray_darkness.iter()) {
            fill_mm_rect(
                &mut canvas,
                card.height_mm,
                opts.px_per_mm,
                opts.margin_px,
                step.x_mm,
                card.gray_strip.y_mm,
                card.gray_strip.step_width_mm,
                card.gray_strip.height_mm,
                dark_to_luma(d),
            );
        }
        // 格子
        for (idx, (cell, &d)) in card.cells.iter().zip(cell_darkness.iter()).enumerate() {
            fill_mm_rect(
                &mut canvas,
                card.height_mm,
                opts.px_per_mm,
                opts.margin_px,
                cell.x_mm,
                cell.y_mm,
                cell.size_mm,
                cell.size_mm,
                dark_to_luma(d),
            );
            if opts.scorched_cell == Some(idx + 1) {
                // 在该格内绘制高方差烧焦条纹（极黑 + 灰白交替，均值仍深但标准差显著偏大）
                let x0 = (f64::from(opts.margin_px) + cell.x_mm * opts.px_per_mm).round() as u32;
                let x1 = (f64::from(opts.margin_px) + (cell.x_mm + cell.size_mm) * opts.px_per_mm)
                    .round() as u32;
                let y0 = (f64::from(opts.margin_px)
                    + (card.height_mm - (cell.y_mm + cell.size_mm)) * opts.px_per_mm)
                    .round() as u32;
                let y1 = (f64::from(opts.margin_px) + (card.height_mm - cell.y_mm) * opts.px_per_mm)
                    .round() as u32;
                for y in y0..y1 {
                    for x in x0..x1 {
                        let stripe = ((x / 4 + y / 4) % 2) == 0;
                        let v = if stripe { 5_u8 } else { 150_u8 };
                        canvas.put_pixel(x, y, Luma([v]));
                    }
                }
            }
        }
        // 可选反光斑块
        if let Some((gx0, gy0, gx1, gy1)) = opts.glare_rect_mm {
            fill_mm_rect(
                &mut canvas,
                card.height_mm,
                opts.px_per_mm,
                opts.margin_px,
                gx0,
                gy0,
                gx1 - gx0,
                gy1 - gy0,
                255,
            );
        }

        // 透视变形
        let m = opts.margin_px as f32;
        let cw = card_w_px as f32;
        let ch = card_h_px as f32;
        let src_quad = [(m, m), (m + cw, m), (m + cw, m + ch), (m, m + ch)];
        let dst_quad = [
            (
                src_quad[0].0 + opts.corner_offsets[0].0,
                src_quad[0].1 + opts.corner_offsets[0].1,
            ),
            (
                src_quad[1].0 + opts.corner_offsets[1].0,
                src_quad[1].1 + opts.corner_offsets[1].1,
            ),
            (
                src_quad[2].0 + opts.corner_offsets[2].0,
                src_quad[2].1 + opts.corner_offsets[2].1,
            ),
            (
                src_quad[3].0 + opts.corner_offsets[3].0,
                src_quad[3].1 + opts.corner_offsets[3].1,
            ),
        ];
        let mut warped = if opts
            .corner_offsets
            .iter()
            .any(|&(dx, dy)| dx != 0.0 || dy != 0.0)
        {
            let proj = Projection::from_control_points(src_quad, dst_quad).unwrap();
            let mut out = GrayImage::from_pixel(w, h, Luma([opts.outer_bg]));
            warp_into(
                &canvas,
                &proj,
                Interpolation::Bilinear,
                Luma([opts.outer_bg]),
                &mut out,
            );
            out
        } else {
            canvas
        };

        // 亮度渐变（对角方向乘性光照渐变）
        if opts.gradient_drop.abs() > 1e-6 {
            let wf = warped.width().max(1) as f64;
            let hf = warped.height().max(1) as f64;
            for (x, y, px) in warped.enumerate_pixels_mut() {
                let t = (f64::from(x) / wf + f64::from(y) / hf) * 0.5;
                let factor = (1.0 + opts.gradient_drop * 0.5) - opts.gradient_drop * t;
                px.0[0] = (f64::from(px.0[0]) * factor).round().clamp(0.0, 255.0) as u8;
            }
        }

        // 旋转 & 镜像
        warped = match opts.rotate_deg % 360 {
            90 => image::imageops::rotate90(&warped),
            180 => image::imageops::rotate180(&warped),
            270 => image::imageops::rotate270(&warped),
            _ => warped,
        };
        if opts.mirror_x {
            warped = image::imageops::flip_horizontal(&warped);
        }
        if opts.mirror_y {
            warped = image::imageops::flip_vertical(&warped);
        }

        // 轻微模糊
        if opts.blur {
            warped = smooth_binomial_3x3(&warped);
        }

        // 确定性伪随机加性噪声
        if opts.noise_amp > 0.0 {
            let mut seed = 0x51a7_9e37_79b9_7f4a_u64;
            for px in warped.pixels_mut() {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let u = ((seed & 0xffff) as f64 / 65535.0) * 2.0 - 1.0;
                let val = (f64::from(px.0[0]) + u * opts.noise_amp)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                px.0[0] = val;
            }
        }

        let mut bytes = Vec::new();
        let dyn_img = DynamicImage::ImageLuma8(warped);
        if let Some(q) = opts.jpeg_quality {
            let rgb = dyn_img.to_rgb8();
            let mut enc = JpegEncoder::new_with_quality(&mut bytes, q);
            enc.encode_image(&rgb).unwrap();
        } else {
            dyn_img
                .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
                .unwrap();
        }
        bytes
    }

    fn realistic_cell_darkness(card: &TestCardLayout) -> Vec<f64> {
        let energies: Vec<f64> = card
            .cells
            .iter()
            .map(|c| f64::from(c.power) / f64::from(c.speed))
            .collect();
        let e_min = energies.iter().copied().fold(f64::INFINITY, f64::min);
        let e_max = energies.iter().copied().fold(0.0_f64, f64::max);
        energies
            .into_iter()
            .map(|e| {
                let norm = ((e - e_min) / (e_max - e_min).max(1e-9)).clamp(0.0, 1.0);
                // S 形饱和响应：覆盖 0.16..0.95，同时产生多格 ≥ 0.70 与 ≥ 0.85
                0.16 + 0.79 * norm.powf(0.75)
            })
            .collect()
    }

    fn theoretical_gamma_for_curve<F: Fn(f64) -> f64>(curve: F) -> f64 {
        let steps: Vec<(u8, f64)> = (0..10)
            .map(|i| {
                let gray = crate::test_card::gray_strip_level(i);
                let t = 1.0 - f64::from(gray) / 255.0;
                (gray, curve(t))
            })
            .collect();
        fit_midtone_gamma(&steps).gamma.unwrap()
    }

    #[test]
    fn synthetic_photos_with_perspective_rotation_gradient_noise_blur_jpeg_read_accurately() {
        let card = sample_test_card();
        let layout = CardLayoutSpec::from(&card);
        let true_cells = realistic_cell_darkness(&card);
        // 已知非线性响应 m(t) = t^0.7（最黑级实际深浅 0.88）
        let true_gray: Vec<f64> = card
            .gray_strip
            .steps
            .iter()
            .map(|s| {
                let t = 1.0 - f64::from(s.gray) / 255.0;
                0.88 * t.powf(0.7)
            })
            .collect();
        let theory_gamma = theoretical_gamma_for_curve(|t| 0.88 * t.powf(0.7));
        assert!(
            theory_gamma < 1.0,
            "m=t^0.7 偏深，补偿伽马必须 < 1（实际 {theory_gamma}）"
        );

        // 用真实值按规则算出的理论推荐格子
        let true_readings: Vec<CellReading> = card
            .cells
            .iter()
            .zip(true_cells.iter())
            .enumerate()
            .map(|(i, (c, &d))| CellReading {
                cell_number: i + 1,
                power: c.power,
                speed: c.speed,
                passes: c.passes.max(1),
                darkness: d,
                std_dev: 0.0,
                uneven: false,
                overexposed_ratio: 0.0,
            })
            .collect();
        let (expected_raster, _) = pick_recommendation(&true_readings, RASTER_MIN_DARKNESS, "雕刻");
        let (expected_photo, _) = pick_recommendation(&true_readings, PHOTO_MIN_DARKNESS, "照片");

        for &rot in &[0_u16, 90, 180, 270] {
            let photo = synthesize_card_photo(
                &card,
                &true_cells,
                &true_gray,
                &SynthOptions {
                    corner_offsets: [(24.0, 16.0), (-20.0, 28.0), (26.0, -22.0), (-16.0, -20.0)],
                    rotate_deg: rot,
                    gradient_drop: 0.24,
                    noise_amp: 8.0,
                    blur: true,
                    jpeg_quality: Some(85),
                    ..SynthOptions::default()
                },
            );
            let res = read_test_card(&photo, &layout)
                .unwrap_or_else(|e| panic!("旋转 {rot}° 读卡失败: {e}"));

            let max_cell_err = res
                .cells
                .iter()
                .zip(true_cells.iter())
                .map(|(r, &t)| (r.darkness - t).abs())
                .fold(0.0_f64, f64::max);
            assert!(
                max_cell_err <= 0.05,
                "rot={rot}° 最大格深浅误差 {max_cell_err:.4} 超过 0.05"
            );
            assert_eq!(
                res.recommendations.raster.cell_number, expected_raster.cell_number,
                "rot={rot}° 雕刻推荐格不符"
            );
            assert_eq!(
                res.recommendations.photo.cell_number, expected_photo.cell_number,
                "rot={rot}° 照片推荐格不符"
            );
            let gamma = res
                .recommendations
                .photo
                .midtone_gamma
                .expect("应解出中间调伽马");
            let gamma_err = (gamma - theory_gamma).abs();
            eprintln!(
                "[synth rot={rot:3}°] max_cell_err={max_cell_err:.4} gamma={gamma:.2} (theory={theory_gamma:.2}, err={gamma_err:.3}) om_err={:.3}mm bg_uni={:.3}",
                res.quality.orientation_mark_error_mm, res.quality.background_uniformity
            );
            assert!(
                gamma_err <= 0.05,
                "rot={rot}° 伽马 {gamma:.2} 与理论值 {theory_gamma:.2} 误差 {gamma_err:.3} > 0.05"
            );
            assert!(
                res.warnings.iter().any(|w| w.contains("光照不均")),
                "24% 亮度渐变应给出光照不均警告: {:?}",
                res.warnings
            );
            assert!(
                res.quality.midtone_note.contains("灰阶条的功率 / 速度"),
                "{}",
                res.quality.midtone_note
            );
            // 摆正图应为有效 PNG 且尺寸匹配
            let decoded_rect = image::load_from_memory(&res.rectified_png).unwrap();
            assert_eq!(
                decoded_rect.dimensions(),
                (res.rectified_width, res.rectified_height)
            );
        }
    }

    #[test]
    fn midtone_gamma_matches_exact_inverse_curve_direction_for_both_gt1_and_lt1() {
        let card = sample_test_card();
        let layout = CardLayoutSpec::from(&card);
        let true_cells = realistic_cell_darkness(&card);

        // m(t) = 1 - (1 - t)^(1/g0) 的精确逆变换就是 apply_tone_gamma(g0)
        for &g0 in &[0.65_f64, 1.0, 1.45] {
            let true_gray: Vec<f64> = card
                .gray_strip
                .steps
                .iter()
                .map(|s| {
                    let t = 1.0 - f64::from(s.gray) / 255.0;
                    0.90 * (1.0 - (1.0 - t).powf(1.0 / g0))
                })
                .collect();
            let photo = synthesize_card_photo(
                &card,
                &true_cells,
                &true_gray,
                &SynthOptions {
                    corner_offsets: [(14.0, 10.0), (-12.0, 16.0), (15.0, -14.0), (-10.0, -12.0)],
                    noise_amp: 5.0,
                    blur: true,
                    jpeg_quality: Some(88),
                    ..SynthOptions::default()
                },
            );
            let res = read_test_card(&photo, &layout).unwrap();
            let gamma = res.recommendations.photo.midtone_gamma.unwrap();
            assert!(
                (gamma - g0).abs() <= 0.05,
                "目标 g0={g0:.2}，测得 gamma={gamma:.2}"
            );
        }
    }

    #[test]
    fn mirrored_photo_is_rejected_with_card_mirrored() {
        let card = sample_test_card();
        let layout = CardLayoutSpec::from(&card);
        let true_cells = realistic_cell_darkness(&card);
        let true_gray: Vec<f64> = (0..10).map(|i| i as f64 / 9.0 * 0.9).collect();

        for (mx, my, rot) in [(true, false, 0), (false, true, 0), (true, false, 90)] {
            let photo = synthesize_card_photo(
                &card,
                &true_cells,
                &true_gray,
                &SynthOptions {
                    mirror_x: mx,
                    mirror_y: my,
                    rotate_deg: rot,
                    corner_offsets: [(12.0, 8.0), (-10.0, 14.0), (10.0, -12.0), (-8.0, -10.0)],
                    ..SynthOptions::default()
                },
            );
            let err = read_test_card(&photo, &layout).unwrap_err();
            assert_eq!(
                err.code,
                CardReadErrorCode::Mirrored,
                "mx={mx} my={my} rot={rot}: {err}"
            );
            assert!(err.message.contains("镜像"), "{err}");
        }
    }

    #[test]
    fn cropped_fiducial_reports_card_fiducials_not_found() {
        let card = sample_test_card();
        let layout = CardLayoutSpec::from(&card);
        let true_cells = realistic_cell_darkness(&card);
        let true_gray: Vec<f64> = (0..10).map(|i| i as f64 / 9.0 * 0.9).collect();

        let photo = synthesize_card_photo(
            &card,
            &true_cells,
            &true_gray,
            &SynthOptions {
                crop_bottom_right_fiducial: true,
                ..SynthOptions::default()
            },
        );
        let err = read_test_card(&photo, &layout).unwrap_err();
        assert_eq!(err.code, CardReadErrorCode::FiducialsNotFound, "{err}");
    }

    #[test]
    fn missing_orientation_mark_reports_card_orientation_unknown() {
        let card = sample_test_card();
        let layout = CardLayoutSpec::from(&card);
        let true_cells = realistic_cell_darkness(&card);
        let true_gray: Vec<f64> = (0..10).map(|i| i as f64 / 9.0 * 0.9).collect();

        let photo = synthesize_card_photo(
            &card,
            &true_cells,
            &true_gray,
            &SynthOptions {
                omit_orientation_mark: true,
                ..SynthOptions::default()
            },
        );
        let err = read_test_card(&photo, &layout).unwrap_err();
        assert_eq!(err.code, CardReadErrorCode::OrientationUnknown, "{err}");
    }

    #[test]
    fn strong_glare_emits_glare_warning() {
        let card = sample_test_card();
        let layout = CardLayoutSpec::from(&card);
        let true_cells = realistic_cell_darkness(&card);
        let true_gray: Vec<f64> = (0..10).map(|i| i as f64 / 9.0 * 0.9).collect();

        // 在中心 4 个格子区域叠加强反光斑块（亮度 255）
        let c = &card.cells[12];
        let photo = synthesize_card_photo(
            &card,
            &true_cells,
            &true_gray,
            &SynthOptions {
                glare_rect_mm: Some((c.x_mm - 2.0, c.y_mm - 2.0, c.x_mm + 14.0, c.y_mm + 14.0)),
                ..SynthOptions::default()
            },
        );
        let res = read_test_card(&photo, &layout).unwrap();
        assert!(res.quality.glare_detected, "应检测到反光");
        assert!(
            res.warnings.iter().any(|w| w.contains("反光")),
            "应给出反光警告: {:?}",
            res.warnings
        );
    }

    #[test]
    fn excessive_skew_and_low_resolution_fail_explicitly() {
        let card = sample_test_card();
        let layout = CardLayoutSpec::from(&card);
        let true_cells = realistic_cell_darkness(&card);
        let true_gray: Vec<f64> = (0..10).map(|i| i as f64 / 9.0 * 0.9).collect();

        // 严重梯形透视（顶边大幅收窄）
        let skewed = synthesize_card_photo(
            &card,
            &true_cells,
            &true_gray,
            &SynthOptions {
                margin_px: 120,
                corner_offsets: [(190.0, 90.0), (-190.0, 90.0), (20.0, 0.0), (-20.0, 0.0)],
                ..SynthOptions::default()
            },
        );
        let err = read_test_card(&skewed, &layout).unwrap_err();
        assert_eq!(err.code, CardReadErrorCode::TooSkewed, "{err}");

        // 低分辨率（每 mm 仅 2.2 像素，低于 3 px/mm 下限）
        let tiny = synthesize_card_photo(
            &card,
            &true_cells,
            &true_gray,
            &SynthOptions {
                px_per_mm: 2.2,
                margin_px: 20,
                jpeg_quality: None,
                ..SynthOptions::default()
            },
        );
        let err_low = read_test_card(&tiny, &layout).unwrap_err();
        assert_eq!(err_low.code, CardReadErrorCode::LowResolution, "{err_low}");
    }

    #[test]
    fn heic_bytes_report_unsupported_with_jpg_hint() {
        let card = sample_test_card();
        let layout = CardLayoutSpec::from(&card);
        let heic = b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00mif1heic";
        let err = read_test_card(heic, &layout).unwrap_err();
        assert_eq!(err.code, CardReadErrorCode::ImageUnsupported);
        assert!(err.message.contains("JPG"), "{err}");
    }

    #[test]
    fn scorched_cell_is_flagged_uneven_and_skipped_in_recommendation() {
        let card = sample_test_card();
        let layout = CardLayoutSpec::from(&card);
        let true_cells = realistic_cell_darkness(&card);
        let true_gray: Vec<f64> = (0..10).map(|i| i as f64 / 9.0 * 0.9).collect();

        // 先找出正常情况下照片推荐会选的格子编号，然后让该格“烧焦不均匀”
        let clean_photo =
            synthesize_card_photo(&card, &true_cells, &true_gray, &SynthOptions::default());
        let clean_res = read_test_card(&clean_photo, &layout).unwrap();
        let winner = clean_res.recommendations.photo.cell_number;

        let scorched_photo = synthesize_card_photo(
            &card,
            &true_cells,
            &true_gray,
            &SynthOptions {
                scorched_cell: Some(winner),
                ..SynthOptions::default()
            },
        );
        let scorched_res = read_test_card(&scorched_photo, &layout).unwrap();
        assert!(
            scorched_res.cells[winner - 1].uneven,
            "烧焦格 #{winner} 应标为 uneven"
        );
        assert_ne!(
            scorched_res.recommendations.photo.cell_number, winner,
            "推荐应跳过标为 uneven 的烧焦格"
        );
    }

    #[test]
    fn overall_too_light_falls_back_to_darkest_with_warning_and_non_monotonic_gray_skips_gamma() {
        let card = sample_test_card();
        let layout = CardLayoutSpec::from(&card);
        // 全部偏浅（最高仅 0.45）
        let light_cells: Vec<f64> = (0..card.cells.len())
            .map(|i| 0.10 + 0.35 * (i as f64 / (card.cells.len() - 1) as f64))
            .collect();
        // 明显不单调的灰阶条
        let bad_gray = vec![0.0, 0.15, 0.35, 0.20, 0.45, 0.55, 0.30, 0.65, 0.75, 0.85];

        let photo = synthesize_card_photo(&card, &light_cells, &bad_gray, &SynthOptions::default());
        let res = read_test_card(&photo, &layout).unwrap();
        assert!(!res.recommendations.raster.met_target);
        assert!(!res.recommendations.photo.met_target);
        assert_eq!(res.recommendations.raster.cell_number, card.cells.len());
        assert_eq!(res.recommendations.photo.cell_number, card.cells.len());
        assert!(
            res.warnings
                .iter()
                .any(|w| w.contains("整体偏浅，建议加大功率或降低速度重烧")),
            "{:?}",
            res.warnings
        );
        assert_eq!(res.recommendations.photo.midtone_gamma, None);
        assert!(
            res.warnings.iter().any(|w| w.contains("单调")),
            "{:?}",
            res.warnings
        );
    }

    #[test]
    fn dark_tabletop_and_large_photo_over_2000px_still_read_cleanly() {
        let card = sample_test_card();
        let layout = CardLayoutSpec::from(&card);
        let true_cells = realistic_cell_darkness(&card);
        let true_gray: Vec<f64> = (0..10).map(|i| i as f64 / 9.0 * 0.9).collect();

        // 暗桌面（外围 45）+ 超 2000 px 大图
        let photo = synthesize_card_photo(
            &card,
            &true_cells,
            &true_gray,
            &SynthOptions {
                px_per_mm: 24.0,
                margin_px: 150,
                outer_bg: 45,
                jpeg_quality: Some(90),
                ..SynthOptions::default()
            },
        );
        let res = read_test_card(&photo, &layout).unwrap();
        let max_err = res
            .cells
            .iter()
            .zip(true_cells.iter())
            .map(|(r, &t)| (r.darkness - t).abs())
            .fold(0.0_f64, f64::max);
        assert!(max_err <= 0.05, "暗桌面大图最大误差 {max_err:.4}");
    }

    #[test]
    fn recommendation_breaks_energy_ties_by_higher_speed() {
        let cells = vec![
            CellReading {
                cell_number: 1,
                power: 400,
                speed: 2000, // ratio = 0.20
                passes: 1,
                darkness: 0.75,
                std_dev: 4.0,
                uneven: false,
                overexposed_ratio: 0.0,
            },
            CellReading {
                cell_number: 2,
                power: 500,
                speed: 2500, // ratio = 0.20，速度更快
                passes: 1,
                darkness: 0.72,
                std_dev: 4.0,
                uneven: false,
                overexposed_ratio: 0.0,
            },
        ];
        let (rec, warn) = pick_recommendation(&cells, RASTER_MIN_DARKNESS, "雕刻");
        assert!(warn.is_none());
        assert_eq!(rec.cell_number, 2);
        assert_eq!(rec.feed_rate, 2500);
    }

    #[test]
    fn f12_decode_enforces_dimension_and_pixel_limits_and_resizes_rgba_before_flatten() {
        use image::ImageEncoder;
        let encode_luma_png = |w: u32, h: u32| -> Vec<u8> {
            let mut buf = Vec::new();
            let raw = vec![240u8; (w as usize) * (h as usize)];
            image::codecs::png::PngEncoder::new(&mut buf)
                .write_image(&raw, w, h, image::ExtendedColorType::L8)
                .unwrap();
            buf
        };

        // 1. 单边超 12000 px（12001 × 32）必须在解码前以 ImageUnsupported 拒绝
        let wide_png = encode_luma_png(12_001, 32);
        let err_wide = decode_and_prepare(&wide_png).expect_err("单边 > 12000 必须拒收");
        assert_eq!(err_wide.code, CardReadErrorCode::ImageUnsupported);

        // 2. 总像素超 64 MP（8001 × 8001 = 64.016 MP，单边均 <= 12000）必须以 ImageUnsupported 拒绝
        let huge_png = encode_luma_png(8_001, 8_001);
        let err_huge = decode_and_prepare(&huge_png).expect_err("总像素 > 64MP 必须拒收");
        assert_eq!(err_huge.code, CardReadErrorCode::ImageUnsupported);

        // 3. 大尺寸透明底 RGBA（2400 × 1200）正常缩放到 2000 × 1000 并展平到白底
        let mut rgba_buf = Vec::new();
        let mut rgba = image::RgbaImage::from_pixel(2400, 1200, image::Rgba([0, 0, 0, 0]));
        for y in 400..800 {
            for x in 800..1600 {
                rgba.put_pixel(x, y, image::Rgba([20, 40, 60, 255]));
            }
        }
        image::codecs::png::PngEncoder::new(&mut rgba_buf)
            .write_image(rgba.as_raw(), 2400, 1200, image::ExtendedColorType::Rgba8)
            .unwrap();
        let (rgb, gray) = decode_and_prepare(&rgba_buf).expect("合法大 RGBA 应正常解码缩放");
        assert_eq!(rgb.dimensions(), (2000, 1000));
        assert_eq!(gray.dimensions(), (2000, 1000));
        assert_eq!(
            rgb.get_pixel(10, 10).0,
            [255, 255, 255],
            "透明底应展平为纯白"
        );
        assert!(rgb.get_pixel(1000, 500).0[0] < 40, "不透明深色块应保留");
    }
}
