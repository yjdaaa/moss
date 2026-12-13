//! 创作画板 AI 生图的确定性后处理（设计文档 `docs/integration/draw-ai-design.md` §1.2 / §2.2 / §2.6，DA-03a）。
//!
//! 只做纯算法：限尺寸解码、白边裁切、按落画布尺寸重采样、Otsu 二值化、去小孤岛与小针孔。
//! 不联网、不读写文件；图片编码成数据 URL 由 `laser-api` 负责。
//! 二值结果约定 0 = 黑（出光 / 前景），255 = 白（不出光 / 背景），与现有光栅链路一致。

use std::fmt;
use std::io::Cursor;

use image::{GrayImage, ImageReader, Luma};
use imageproc::region_labelling::{Connectivity, connected_components};
use laser_contracts::draw_ai::{
    CraftPostStats, DRAW_AI_MAX_INPUT_LONG_SIDE_PX, DRAW_AI_MAX_OUTPUT_LONG_SIDE_PX,
};

use crate::image::{crop, otsu_threshold, resize_area, threshold};
use crate::image_job::flatten_on_white;

/// 非二值预设裁白边时视为“白”的灰度下限（AI 图的底色常是 245～254 的米白）。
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
        .then(|| options.threshold.unwrap_or_else(|| otsu_threshold(gray)));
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
    Ok(CleanOutput {
        image: binary,
        threshold_used: Some(level),
        min_area_px_used: Some(min_area),
        trimmed,
        low_resolution,
        stats: CraftPostStats {
            island_count,
            removed_island_count: removed_black + removed_white,
            dropout_count: 0,
        },
    })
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

/// 把面积小于 `min_area_px` 的某色连通块涂成另一色，返回去掉的块数。
/// 白色时跳过接触图片边缘的块（那是背景，不是针孔）。
pub fn remove_small_components(binary: &mut GrayImage, ink: Ink, min_area_px: u32) -> u32 {
    if min_area_px <= 1 {
        return 0;
    }
    let (w, h) = binary.dimensions();
    let labels = connected_components(&*binary, ink.connectivity(), Luma([ink.other()]));
    let label_raw = labels.as_raw();
    let max_label = label_raw.iter().copied().max().unwrap_or(0) as usize;
    if max_label == 0 {
        return 0;
    }
    let mut area = vec![0_u32; max_label + 1];
    let mut touches_edge = vec![false; max_label + 1];
    for (index, &label) in label_raw.iter().enumerate() {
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
    let drop: Vec<bool> = (0..=max_label)
        .map(|label| {
            label != 0 && area[label] < min_area_px && !(ink == Ink::White && touches_edge[label])
        })
        .collect();
    let removed = drop.iter().filter(|&&d| d).count() as u32;
    if removed > 0 {
        let fill = ink.other();
        for (pixel, &label) in binary.iter_mut().zip(label_raw) {
            if drop[label as usize] {
                *pixel = fill;
            }
        }
    }
    removed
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
        detect_owned = resize_area(gray, dw, dh);
        &detect_owned
    } else {
        gray
    };
    let mut mask = threshold(detect, level);
    remove_small_components(&mut mask, Ink::Black, TRIM_SPECK_MAX_PX + 1);
    let (dw, dh) = mask.dimensions();
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, pixel) in mask.enumerate_pixels() {
        if pixel.0[0] == 0 {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    if min_x == u32::MAX {
        return None;
    }
    if (dw, dh) == (w, h) {
        return Some(Bounds {
            x: min_x,
            y: min_y,
            width: max_x - min_x + 1,
            height: max_y - min_y + 1,
        });
    }
    let sx = f64::from(w) / f64::from(dw);
    let sy = f64::from(h) / f64::from(dh);
    let x0 = (f64::from(min_x) * sx).floor() as u32;
    let y0 = (f64::from(min_y) * sy).floor() as u32;
    let x1 = ((f64::from(max_x + 1) * sx).ceil() as u32).min(w);
    let y1 = ((f64::from(max_y + 1) * sy).ceil() as u32).min(h);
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
}
