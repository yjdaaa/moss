//! 图片素材 → 雕刻位图（2026-11-06 修复：成品尺寸、机器幅面、透明背景与灰度）。
//!
//! 旧实现固定 0.1 mm/像素且用 128 硬阈值：2000 像素宽的照片会生成 200 mm 宽的任务（翼宿 V1 只有
//! 100 × 100 mm），照片糊成色块，透明 PNG 的背景被当成黑色整片出光。这里统一处理：
//! 1. 透明像素按白色（不出光）合成；
//! 2. 成品尺寸按用户给的宽 / 高（mm）确定，同时给宽高时按比例放进这个框；都没给时按材料像素间距
//!    换算原图尺寸，超出机器幅面就按比例缩到幅面内并标记 `auto_fitted`；显式尺寸超出幅面直接拒绝；
//! 3. 按材料像素间距重采样到雕刻网格；
//! 4. 照片类（中间灰度多）用 Floyd–Steinberg 抖动，线稿类用 Otsu 阈值；也可显式指定；
//! 5. 抖动、网点与变功率灰度把近白（灰度大于 [`NEAR_WHITE_LEVEL`]，反相后、中间调之前）当纯白，
//!    白底不出光；阈值、边缘与直通不处理。245 及以下的浅灰底仍按灰度出光。
//!
//! 2026-11-16（技术书 r38）对齐 LightBurn Image Mode：另可选 Jarvis / Stucki / Atkinson 误差扩散、
//! Ordered 有序抖动、Newsprint / Halftone 网点、Sketch 边缘、Grayscale 变功率，以及反相与直通（不重采样）。
//! 全部需显式选择，默认行为不变。

use image::{DynamicImage, GrayImage};
use rayon::prelude::*;

use crate::craft_post::NEAR_WHITE_LEVEL;
use crate::image::{resize, resize_area};
use crate::raster::{
    DitherAlgorithm, FlatGrid, apply_tone_gamma, dither_u8_flat, dither_u8_flat_serpentine,
    halftone_screen_u8_flat, ordered_dither_u8_flat, quantize_levels_u8_flat, sketch_edges_u8_flat,
};

/// 像素间距允许范围（mm）。小于 0.05 mm 超出 5 W 二极管光斑能力，大于 1 mm 已无图像意义。
pub const MIN_PIXEL_SIZE_MM: f64 = 0.05;
pub const MAX_PIXEL_SIZE_MM: f64 = 1.0;
/// 自动判定照片的阈值：中间灰度（40..=215）像素占比超过此值按照片抖动。
const PHOTO_MIDTONE_RATIO: f64 = 0.2;

/// 图片处理方式（2026-11-16 起对齐 LightBurn Image Mode；`auto` / `dither` / `threshold` 行为不变）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToneMode {
    Auto,
    /// Floyd–Steinberg 误差扩散（LightBurn Dither）
    Dither,
    Threshold,
    /// 8×8 Bayer 有序抖动
    Ordered,
    Atkinson,
    /// Jarvis–Judice–Ninke（LightBurn 对照片的推荐）
    Jarvis,
    Stucki,
    /// 逐像素网点（固定 45°、4 像素网格）
    Newsprint,
    /// 每格平均灰度画圆点（可调网格大小与角度）
    Halftone,
    /// 只刻明暗交界的边缘
    Sketch,
    /// 变功率灰度：按灰度在最小 / 最大功率间调 S 值
    Grayscale,
}

/// 可选值，顺序即界面与错误提示里的顺序。
pub const TONE_MODES: &[&str] = &[
    "auto",
    "dither",
    "threshold",
    "ordered",
    "atkinson",
    "jarvis",
    "stucki",
    "newsprint",
    "halftone",
    "sketch",
    "grayscale",
];

impl ToneMode {
    pub fn parse(value: Option<&str>) -> Result<Self, String> {
        match value.map(str::trim).filter(|v| !v.is_empty()) {
            None | Some("auto") => Ok(Self::Auto),
            Some("dither") => Ok(Self::Dither),
            Some("threshold") => Ok(Self::Threshold),
            Some("ordered") => Ok(Self::Ordered),
            Some("atkinson") => Ok(Self::Atkinson),
            Some("jarvis") => Ok(Self::Jarvis),
            Some("stucki") => Ok(Self::Stucki),
            Some("newsprint") => Ok(Self::Newsprint),
            Some("halftone") => Ok(Self::Halftone),
            Some("sketch") => Ok(Self::Sketch),
            Some("grayscale") => Ok(Self::Grayscale),
            Some(other) => Err(format!(
                "image_mode 只能是 {}，收到 {other}",
                TONE_MODES.join(" / ")
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Dither => "dither",
            Self::Threshold => "threshold",
            Self::Ordered => "ordered",
            Self::Atkinson => "atkinson",
            Self::Jarvis => "jarvis",
            Self::Stucki => "stucki",
            Self::Newsprint => "newsprint",
            Self::Halftone => "halftone",
            Self::Sketch => "sketch",
            Self::Grayscale => "grayscale",
        }
    }
}

/// 网点默认每英寸网格数（LightBurn Cells per Inch 的常见取值），约 0.508 mm 一格。
pub const DEFAULT_HALFTONE_LPI: f64 = 50.0;
pub const DEFAULT_HALFTONE_ANGLE_DEG: f64 = 45.0;
/// 网点网格最小为 2 个像素、最大 10 mm。
pub const MAX_HALFTONE_CELL_MM: f64 = 10.0;
/// Newsprint 固定 45°、4 像素网格。
const NEWSPRINT_CELL_PX: f64 = 4.0;
const NEWSPRINT_ANGLE_DEG: f64 = 45.0;
/// 灰度模式级数范围与默认值：级数越多 S 值切换越频繁，G-code 越大。
pub const DEFAULT_GRAY_LEVELS: u8 = 16;
pub const MIN_GRAY_LEVELS: u8 = 2;
pub const MAX_GRAY_LEVELS: u8 = 64;
/// 中间调伽马允许范围（融合技术书 r107）：`1` 不改，`> 1` 中间调变深（多出光），`< 1` 变浅。
pub const MIN_MIDTONE_GAMMA: f64 = 0.4;
pub const MAX_MIDTONE_GAMMA: f64 = 2.5;

#[derive(Debug, Clone, PartialEq)]
pub struct ImageRasterOptions {
    pub pixel_size_mm: f64,
    pub width_mm: Option<f64>,
    pub height_mm: Option<f64>,
    pub work_area_width_mm: f64,
    pub work_area_height_mm: f64,
    /// 横向扫描每侧过扫描距离（mm）：栅格写出器把图像右移这么多、两端再各多走这么多，
    /// 所以图像宽度最多只能是 `幅面宽 - 2 × 过扫描`。
    pub scan_overscan_mm: f64,
    pub mode: ToneMode,
    /// 仅阈值模式使用；`None` 时用 Otsu 自动阈值
    pub threshold: Option<u8>,
    /// 反相（LightBurn Negative Image，适合石板、玻璃）：在重采样后、灰度处理前把明暗对调；
    /// 透明背景先按白色合成，反相后同样变成出光。
    pub negative: bool,
    /// 仅 halftone：网格边长（mm）；`None` 取 max(25.4 / 50 LPI, 4 × 像素间距)
    pub halftone_cell_mm: Option<f64>,
    /// 仅 halftone：网格角度（度，-90 ~ 90）
    pub halftone_angle_deg: f64,
    /// 仅 grayscale：灰度级数（含不出光的纯白级），2 ~ 64
    pub gray_levels: u8,
    /// 直通（LightBurn Pass-Through）：不重采样，按原图像素逐点雕刻，行间距 = 成品宽度 / 原图像素宽
    pub pass_through: bool,
    /// 中间调伽马（`MIN_MIDTONE_GAMMA ~ MAX_MIDTONE_GAMMA`，默认 1 不改）：在重采样与反相之后、
    /// 所有处理方式之前按 `255 × (v / 255)^gamma` 调整，`> 1` 中间调更深、多出光（融合技术书 r107）。
    pub midtone_gamma: f64,
}

impl ImageRasterOptions {
    /// 机器幅面与像素间距之外全部取默认（行为与 2026-11-16 之前一致）。
    pub fn new(pixel_size_mm: f64, work_area_width_mm: f64, work_area_height_mm: f64) -> Self {
        Self {
            pixel_size_mm,
            width_mm: None,
            height_mm: None,
            work_area_width_mm,
            work_area_height_mm,
            scan_overscan_mm: 0.0,
            mode: ToneMode::Auto,
            threshold: None,
            negative: false,
            halftone_cell_mm: None,
            halftone_angle_deg: DEFAULT_HALFTONE_ANGLE_DEG,
            gray_levels: DEFAULT_GRAY_LEVELS,
            pass_through: false,
            midtone_gamma: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PreparedRaster {
    /// 0 = 出光，255 = 空白；行优先扁平网格（灰度模式为“任一级出光”的位图）
    pub bitmap: FlatGrid,
    pub grid_width: u32,
    pub grid_height: u32,
    pub width_mm: f64,
    pub height_mm: f64,
    /// 实际行间距（mm）；直通模式由成品宽度 / 原图像素宽推出，其余等于请求的像素间距
    pub pixel_size_mm: f64,
    /// 未指定尺寸、原图换算后超出机器幅面而被等比缩小
    pub auto_fitted: bool,
    /// 实际使用的灰度处理（`auto` 已解析为 dither / threshold）
    pub mode: ToneMode,
    pub threshold: Option<u8>,
    /// 仅 grayscale：每像素灰度级（0 = 不出光，`gray_levels - 1` 最黑）
    pub levels: Option<FlatGrid>,
    pub gray_levels: Option<u8>,
    /// 仅 halftone：实际网格边长与角度
    pub halftone_cell_mm: Option<f64>,
    pub halftone_angle_deg: Option<f64>,
    pub negative: bool,
    pub pass_through: bool,
}

impl PreparedRaster {
    /// 实际将雕刻的图，用于预览（黑 = 出光；灰度模式按级数显示深浅）。
    pub fn preview(&self) -> GrayImage {
        match (&self.levels, self.gray_levels) {
            (Some(levels), Some(count)) => {
                let top = f64::from(count.max(2) - 1);
                let mut lut = [0_u8; 256];
                for (lv, slot) in lut.iter_mut().enumerate().take(usize::from(count.max(2))) {
                    *slot = (255.0 - f64::from(lv as u8) * 255.0 / top)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
                let data: Vec<u8> = levels.data.iter().map(|&lv| lut[usize::from(lv)]).collect();
                GrayImage::from_raw(self.grid_width, self.grid_height, data)
                    .expect("prepared grayscale levels match grid dimensions")
            }
            _ => GrayImage::from_raw(self.grid_width, self.grid_height, self.bitmap.data.clone())
                .expect("prepared binary bitmap matches grid dimensions"),
        }
    }

    /// 直接编码快速无损 PNG 预览字节：二值光栅输出 1-bit Gray1 PNG（体积缩小 ~6×、编码快 ~12×），
    /// 灰度模式输出快速 8-bit 灰度 PNG，省去中间 `GrayImage` 分配。
    pub fn encode_preview_png(&self) -> Result<Vec<u8>, String> {
        encode_preview_png_from_grids(
            &self.bitmap,
            self.levels.as_ref(),
            self.gray_levels,
            self.grid_width,
            self.grid_height,
        )
    }
}

/// 从已准备好的二值/灰度 `FlatGrid` 直接编码快速无损预览 PNG 字节（供 DAG 缓存 Stage 2 复用）。
pub fn encode_preview_png_from_grids(
    bitmap: &FlatGrid,
    levels: Option<&FlatGrid>,
    gray_levels: Option<u8>,
    grid_width: u32,
    grid_height: u32,
) -> Result<Vec<u8>, String> {
    let w = grid_width as usize;
    let h = grid_height as usize;
    let Some(pixels) = w.checked_mul(h) else {
        return Err("invalid preview dimensions".into());
    };
    if w == 0 || h == 0 {
        return Err("preview dimensions must be positive".into());
    }
    let mut out = Vec::with_capacity(pixels / 16 + 256);
    let mut encoder = png::Encoder::new(&mut out, grid_width, grid_height);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_compression(png::Compression::Fast);
    encoder.set_filter(png::Filter::NoFilter);
    match (levels, gray_levels) {
        (Some(levels), Some(count)) => {
            if levels.width != w || levels.height != h || levels.data.len() != pixels {
                return Err("grayscale levels dimensions do not match preview grid".into());
            }
            encoder.set_depth(png::BitDepth::Eight);
            let top = f64::from(count.max(2) - 1);
            let mut lut = [0_u8; 256];
            for (lv, slot) in lut.iter_mut().enumerate().take(usize::from(count.max(2))) {
                *slot = (255.0 - f64::from(lv as u8) * 255.0 / top)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
            let buf: Vec<u8> = levels.data.iter().map(|&lv| lut[usize::from(lv)]).collect();
            let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
            writer.write_image_data(&buf).map_err(|e| e.to_string())?;
        }
        _ => {
            if bitmap.width != w || bitmap.height != h || bitmap.data.len() != pixels {
                return Err("bitmap dimensions do not match preview grid".into());
            }
            encoder.set_depth(png::BitDepth::One);
            let row_bytes = w.div_ceil(8);
            let mut packed = vec![0_u8; row_bytes * h];
            let pack_row = |y: usize, dst: &mut [u8]| {
                let src_row = bitmap.row(y);
                for (byte_idx, dst_byte) in dst.iter_mut().enumerate() {
                    let base = byte_idx * 8;
                    let mut acc = 0_u8;
                    let rem = (w - base).min(8);
                    for bit in 0..rem {
                        if src_row[base + bit] != 0 {
                            acc |= 0x80 >> bit;
                        }
                    }
                    *dst_byte = acc;
                }
            };
            if h >= 128 && pixels >= 65_536 {
                packed
                    .par_chunks_exact_mut(row_bytes)
                    .enumerate()
                    .for_each(|(y, dst)| pack_row(y, dst));
            } else {
                for (y, dst) in packed.chunks_exact_mut(row_bytes).enumerate() {
                    pack_row(y, dst);
                }
            }
            let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
            writer
                .write_image_data(&packed)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(out)
}

/// 透明像素按白色（不出光）合成后转灰度。
pub fn flatten_on_white(image: &DynamicImage) -> GrayImage {
    match image {
        DynamicImage::ImageLuma8(gray) => gray.clone(),
        DynamicImage::ImageRgb8(rgb) => {
            let (w, h) = rgb.dimensions();
            let raw = rgb.as_raw();
            let pixels = (w as usize) * (h as usize);
            let mut out = vec![0_u8; pixels];
            let convert = |dst: &mut [u8], src: &[u8]| {
                let (chunks, _) = src.as_chunks::<3>();
                for (slot, px) in dst.iter_mut().zip(chunks) {
                    let luma = 0.299 * f64::from(px[0])
                        + 0.587 * f64::from(px[1])
                        + 0.114 * f64::from(px[2]);
                    *slot = luma.round().clamp(0.0, 255.0) as u8;
                }
            };
            if pixels >= 32_768 {
                let row_px = w as usize;
                out.par_chunks_exact_mut(row_px)
                    .zip(raw.par_chunks_exact(row_px * 3))
                    .for_each(|(dst, src)| convert(dst, src));
            } else {
                convert(&mut out, raw);
            }
            GrayImage::from_raw(w, h, out).expect("rgb flatten buffer matches dimensions")
        }
        DynamicImage::ImageLumaA8(la) => {
            let (w, h) = la.dimensions();
            let raw = la.as_raw();
            let pixels = (w as usize) * (h as usize);
            let mut out = vec![0_u8; pixels];
            let (chunks, _) = raw.as_chunks::<2>();
            for (slot, px) in out.iter_mut().zip(chunks) {
                let (l, a) = (px[0], px[1]);
                *slot = if a == 255 {
                    l
                } else if a == 0 {
                    255
                } else {
                    let alpha = f64::from(a) / 255.0;
                    (f64::from(l) * alpha + 255.0 * (1.0 - alpha))
                        .round()
                        .clamp(0.0, 255.0) as u8
                };
            }
            GrayImage::from_raw(w, h, out).expect("luma_a flatten buffer matches dimensions")
        }
        other => {
            let owned;
            let rgba = match other {
                DynamicImage::ImageRgba8(img) => img,
                _ => {
                    owned = other.to_rgba8();
                    &owned
                }
            };
            let (w, h) = rgba.dimensions();
            let raw = rgba.as_raw();
            let pixels = (w as usize) * (h as usize);
            let mut out = vec![0_u8; pixels];
            let convert = |dst: &mut [u8], src: &[u8]| {
                let (chunks, _) = src.as_chunks::<4>();
                for (slot, px) in dst.iter_mut().zip(chunks) {
                    let a = px[3];
                    *slot = if a == 0 {
                        255
                    } else if a == 255 {
                        (0.299 * f64::from(px[0])
                            + 0.587 * f64::from(px[1])
                            + 0.114 * f64::from(px[2]))
                        .round()
                        .clamp(0.0, 255.0) as u8
                    } else {
                        let alpha = f64::from(a) / 255.0;
                        let luma = 0.299 * f64::from(px[0])
                            + 0.587 * f64::from(px[1])
                            + 0.114 * f64::from(px[2]);
                        (luma * alpha + 255.0 * (1.0 - alpha))
                            .round()
                            .clamp(0.0, 255.0) as u8
                    };
                }
            };
            if pixels >= 32_768 {
                let row_px = w as usize;
                out.par_chunks_exact_mut(row_px)
                    .zip(raw.par_chunks_exact(row_px * 4))
                    .for_each(|(dst, src)| convert(dst, src));
            } else {
                convert(&mut out, raw);
            }
            GrayImage::from_raw(w, h, out).expect("rgba flatten buffer matches dimensions")
        }
    }
}

fn positive(value: Option<f64>, name: &str) -> Result<Option<f64>, String> {
    match value {
        None => Ok(None),
        Some(v) if v.is_finite() && v > 0.0 => Ok(Some(v)),
        Some(_) => Err(format!("{name} 必须是大于 0 的数字")),
    }
}

/// 计算成品尺寸（mm）与是否自动缩放；显式尺寸超出幅面返回错误。
/// 图片最大能刻多宽、多高：宽度两侧各让出一个过扫描。
fn usable_area(options: &ImageRasterOptions) -> (f64, f64) {
    (
        options.work_area_width_mm - 2.0 * options.scan_overscan_mm,
        options.work_area_height_mm,
    )
}

fn target_size(
    source_w: u32,
    source_h: u32,
    options: &ImageRasterOptions,
) -> Result<(f64, f64, bool), String> {
    let overscan = options.scan_overscan_mm;
    if !(overscan.is_finite() && overscan >= 0.0) {
        return Err("过扫描距离必须是不小于 0 的数字".into());
    }
    let (area_w, area_h) = usable_area(options);
    if !(area_w.is_finite() && area_w > 0.0 && area_h.is_finite() && area_h > 0.0) {
        return Err("机器幅面必须大于两侧过扫描余量".into());
    }
    let aspect = f64::from(source_h) / f64::from(source_w);
    let contain = |box_w: f64, box_h: f64| {
        if box_h / box_w >= aspect {
            (box_w, box_w * aspect)
        } else {
            (box_h / aspect, box_h)
        }
    };
    let explicit = match (
        positive(options.width_mm, "width_mm")?,
        positive(options.height_mm, "height_mm")?,
    ) {
        (Some(w), Some(h)) => Some(contain(w, h)),
        (Some(w), None) => Some((w, w * aspect)),
        (None, Some(h)) => Some((h / aspect, h)),
        (None, None) => None,
    };
    if let Some((w, h)) = explicit {
        if w > area_w + 1e-6 || h > area_h + 1e-6 {
            return Err(format!(
                "成品尺寸 {w:.1} × {h:.1} mm 超出机器幅面 {:.0} × {:.0} mm 可雕刻范围（宽度需留出两侧各 {overscan:.1} mm 过扫描，最大 {area_w:.1} × {area_h:.1} mm），请减小宽或高",
                options.work_area_width_mm, options.work_area_height_mm
            ));
        }
        return Ok((w, h, false));
    }
    let natural = (
        f64::from(source_w) * options.pixel_size_mm,
        f64::from(source_h) * options.pixel_size_mm,
    );
    if natural.0 <= area_w + 1e-6 && natural.1 <= area_h + 1e-6 {
        Ok((natural.0, natural.1, false))
    } else {
        let (w, h) = contain(area_w, area_h);
        Ok((w, h, true))
    }
}

/// 仅校验参数并计算成品物理尺寸与是否自动缩放（不做缩放重采样与抖动，供轮廓描边等只需尺寸的管线复用）。
pub fn compute_target_size(
    source_w: u32,
    source_h: u32,
    options: &ImageRasterOptions,
) -> Result<(f64, f64, bool), String> {
    if source_w == 0 || source_h == 0 {
        return Err("图片尺寸为 0".into());
    }
    let pixel = options.pixel_size_mm;
    if !(pixel.is_finite() && (MIN_PIXEL_SIZE_MM..=MAX_PIXEL_SIZE_MM).contains(&pixel)) {
        return Err(format!(
            "pixel_size_mm 必须在 {MIN_PIXEL_SIZE_MM} ~ {MAX_PIXEL_SIZE_MM} mm 之间"
        ));
    }
    if !(MIN_GRAY_LEVELS..=MAX_GRAY_LEVELS).contains(&options.gray_levels) {
        return Err(format!(
            "gray_levels 必须是 {MIN_GRAY_LEVELS} ~ {MAX_GRAY_LEVELS} 的整数"
        ));
    }
    let angle = options.halftone_angle_deg;
    if !(angle.is_finite() && (-90.0..=90.0).contains(&angle)) {
        return Err("halftone_angle_deg 必须在 -90 ~ 90 度之间".into());
    }
    target_size(source_w, source_h, options)
}

/// 光栅网格规格（Stage 0 → Stage 1 的 O(1) 纯数学尺寸解算结果）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RasterGridSpec {
    pub pixel_size_mm: f64,
    pub grid_width: u32,
    pub grid_height: u32,
    pub width_mm: f64,
    pub height_mm: f64,
    pub auto_fitted: bool,
}

/// 仅校验参数并解算出目标雕刻网格尺寸与实际行间距（供内容寻址 DAG 缓存构造 `Stage1Key`）。
pub fn resolve_raster_grid_spec(
    source_w: u32,
    source_h: u32,
    options: &ImageRasterOptions,
) -> Result<RasterGridSpec, String> {
    let (width_mm, height_mm, auto_fitted) = compute_target_size(source_w, source_h, options)?;
    if options.pass_through {
        let pixel = width_mm / f64::from(source_w);
        if !(pixel.is_finite() && (MIN_PIXEL_SIZE_MM..=MAX_PIXEL_SIZE_MM).contains(&pixel)) {
            return Err(format!(
                "直通模式的行间距 = 成品宽度 {width_mm:.1} mm ÷ 图片 {source_w} 像素 = {pixel:.3} mm，须在 {MIN_PIXEL_SIZE_MM} ~ {MAX_PIXEL_SIZE_MM} mm 之间；请调整成品尺寸或先缩放图片"
            ));
        }
        Ok(RasterGridSpec {
            pixel_size_mm: pixel,
            grid_width: source_w,
            grid_height: source_h,
            width_mm: f64::from(source_w) * pixel,
            height_mm: f64::from(source_h) * pixel,
            auto_fitted,
        })
    } else {
        let pixel = options.pixel_size_mm;
        // 四舍五入可能多出半个像素：占满幅面时就越界了，改成少一个像素
        let cells = |size: f64, limit: f64| {
            let count = (size / pixel).round();
            let fits = count * pixel <= limit + 1e-6;
            (if fits { count } else { count - 1.0 } as u32).max(1)
        };
        let (area_w, area_h) = usable_area(options);
        let grid_width = cells(width_mm, area_w);
        let grid_height = cells(height_mm, area_h);
        Ok(RasterGridSpec {
            pixel_size_mm: pixel,
            grid_width,
            grid_height,
            width_mm: f64::from(grid_width) * pixel,
            height_mm: f64::from(grid_height) * pixel,
            auto_fitted,
        })
    }
}

/// Stage 1：将已展平灰度源图重采样至 `(grid_w, grid_h)` 并按需反相，输出行优先 `FlatGrid`。
pub fn resample_raster_stage1(
    source: &FlatGrid,
    grid_w: u32,
    grid_h: u32,
    negative: bool,
) -> FlatGrid {
    let source_w = source.width as u32;
    let source_h = source.height as u32;
    let mut out = if grid_w == source_w && grid_h == source_h {
        source.data.clone()
    } else {
        let gray = GrayImage::from_raw(source_w, source_h, source.data.clone())
            .expect("stage0 FlatGrid matches dimensions");
        let resampled = if grid_w <= source_w && grid_h <= source_h {
            resize_area(&gray, grid_w, grid_h)
        } else {
            resize(&gray, grid_w, grid_h)
        };
        resampled.into_raw()
    };
    if negative {
        if out.len() >= 32_768 {
            out.par_iter_mut().for_each(|p| *p = 255 - *p);
        } else {
            for p in &mut out {
                *p = 255 - *p;
            }
        }
    }
    FlatGrid {
        width: grid_w as usize,
        height: grid_h as usize,
        data: out,
    }
}

fn midtone_ratio_raw(raw: &[u8]) -> f64 {
    if raw.is_empty() {
        return 0.0;
    }
    let mid = raw.iter().filter(|&&px| (40..=215).contains(&px)).count() as f64;
    mid / raw.len() as f64
}

fn otsu_threshold_raw(raw: &[u8]) -> u8 {
    let mut histogram = [0_u64; 256];
    for &px in raw {
        histogram[usize::from(px)] += 1;
    }
    let total = raw.len() as f64;
    let total_sum: f64 = histogram
        .iter()
        .enumerate()
        .map(|(value, count)| value as f64 * *count as f64)
        .sum();
    let mut background_count = 0.0;
    let mut background_sum = 0.0;
    let mut best = (-1.0, 128_u8);
    for (threshold, &bin) in histogram.iter().enumerate() {
        background_count += bin as f64;
        if background_count == 0.0 || background_count == total {
            continue;
        }
        background_sum += threshold as f64 * bin as f64;
        let foreground_count = total - background_count;
        let mean_background = background_sum / background_count;
        let mean_foreground = (total_sum - background_sum) / foreground_count;
        let between =
            background_count * foreground_count * (mean_background - mean_foreground).powi(2);
        if between > best.0 {
            best = (between, threshold as u8);
        }
    }
    best.1
}

/// Stage 2：在已重采样/反相的 `FlatGrid` 上执行色调转换（抖动 / 阈值 / 网点 / 边缘 / 灰度分级）。
pub fn prepare_raster_from_stage1(
    resampled: &FlatGrid,
    spec: &RasterGridSpec,
    options: &ImageRasterOptions,
) -> Result<PreparedRaster, String> {
    let pixel = spec.pixel_size_mm;
    let angle = options.halftone_angle_deg;
    let grid_w = spec.grid_width;
    let grid_h = spec.grid_height;
    if !(MIN_MIDTONE_GAMMA..=MAX_MIDTONE_GAMMA).contains(&options.midtone_gamma) {
        return Err(format!(
            "中间调须在 {MIN_MIDTONE_GAMMA} ~ {MAX_MIDTONE_GAMMA} 之间，当前 {}",
            options.midtone_gamma
        ));
    }
    let adjusted;
    let raw = if (options.midtone_gamma - 1.0).abs() < 1e-12 {
        resampled.data.as_slice()
    } else {
        adjusted =
            apply_tone_gamma(&resampled.data, options.midtone_gamma).map_err(|e| e.0.to_owned())?;
        adjusted.as_slice()
    };
    let mode = match options.mode {
        ToneMode::Auto if midtone_ratio_raw(raw) > PHOTO_MIDTONE_RATIO => ToneMode::Dither,
        ToneMode::Auto => ToneMode::Threshold,
        explicit => explicit,
    };
    let halftone_cell_mm = if mode == ToneMode::Halftone {
        let cell = options
            .halftone_cell_mm
            .unwrap_or_else(|| (25.4 / DEFAULT_HALFTONE_LPI).max(4.0 * pixel));
        if !(cell.is_finite() && cell >= 2.0 * pixel - 1e-9 && cell <= MAX_HALFTONE_CELL_MM) {
            return Err(format!(
                "网点网格须在 2 个像素（{:.2} mm）~ {MAX_HALFTONE_CELL_MM} mm 之间，当前 {cell:.3} mm",
                2.0 * pixel
            ));
        }
        Some(cell)
    } else {
        None
    };
    // 照片、扫描件的白底常是 246～254，抖动会撒出零星出光点、让机器每行扫满整幅，所以当纯白。
    // 阈值与边缘要看原始灰度，直通要求原样，这三种不处理；明暗按中间调之前的灰度判断。
    let whitened: Vec<u8>;
    let raw = if options.pass_through || matches!(mode, ToneMode::Threshold | ToneMode::Sketch) {
        raw
    } else {
        whitened = raw
            .iter()
            .zip(&resampled.data)
            .map(|(&tone, &source)| if source > NEAR_WHITE_LEVEL { 255 } else { tone })
            .collect();
        &whitened
    };
    let (w, h) = (grid_w as usize, grid_h as usize);
    let mut threshold = None;
    let mut levels = None;
    // 误差扩散一律蛇形扫描（2026-12-13 起，融合技术书 r107），减轻成串斜纹
    let diffuse = |algorithm| dither_u8_flat_serpentine(raw, w, h, algorithm, 128.0);
    let bitmap = match mode {
        ToneMode::Dither => diffuse(DitherAlgorithm::FloydSteinberg),
        ToneMode::Atkinson => diffuse(DitherAlgorithm::Atkinson),
        ToneMode::Jarvis => diffuse(DitherAlgorithm::JarvisJudiceNinke),
        ToneMode::Stucki => diffuse(DitherAlgorithm::Stucki),
        ToneMode::Ordered => ordered_dither_u8_flat(raw, w, h),
        ToneMode::Newsprint => {
            halftone_screen_u8_flat(raw, w, h, NEWSPRINT_CELL_PX, NEWSPRINT_ANGLE_DEG, false)
        }
        ToneMode::Halftone => halftone_screen_u8_flat(
            raw,
            w,
            h,
            halftone_cell_mm.unwrap_or(4.0 * pixel) / pixel,
            angle,
            true,
        ),
        ToneMode::Sketch => sketch_edges_u8_flat(raw, w, h),
        ToneMode::Grayscale => {
            let (quantized, bitmap) = quantize_levels_u8_flat(raw, w, h, options.gray_levels);
            levels = Some(quantized);
            bitmap
        }
        ToneMode::Threshold | ToneMode::Auto => {
            let value = options.threshold.unwrap_or_else(|| otsu_threshold_raw(raw));
            threshold = Some(value);
            dither_u8_flat(raw, w, h, DitherAlgorithm::Threshold, f64::from(value))
        }
    };
    Ok(PreparedRaster {
        bitmap,
        grid_width: grid_w,
        grid_height: grid_h,
        width_mm: spec.width_mm,
        height_mm: spec.height_mm,
        pixel_size_mm: pixel,
        auto_fitted: spec.auto_fitted,
        mode,
        threshold,
        gray_levels: levels.as_ref().map(|_| options.gray_levels),
        levels,
        halftone_cell_mm,
        halftone_angle_deg: halftone_cell_mm.map(|_| angle),
        negative: options.negative,
        pass_through: options.pass_through,
    })
}

pub fn prepare_raster(
    source: &GrayImage,
    options: &ImageRasterOptions,
) -> Result<PreparedRaster, String> {
    let (source_w, source_h) = source.dimensions();
    let spec = resolve_raster_grid_spec(source_w, source_h, options)?;
    let stage0 = FlatGrid {
        width: source_w as usize,
        height: source_h as usize,
        data: source.as_raw().to_vec(),
    };
    let stage1 =
        resample_raster_stage1(&stage0, spec.grid_width, spec.grid_height, options.negative);
    prepare_raster_from_stage1(&stage1, &spec, options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Luma, Rgba, RgbaImage};

    fn options() -> ImageRasterOptions {
        ImageRasterOptions::new(0.1, 100.0, 100.0)
    }

    fn burned(raster: &PreparedRaster) -> usize {
        raster.bitmap.data.iter().filter(|&&v| v == 0).count()
    }

    fn gradient_image() -> GrayImage {
        GrayImage::from_fn(200, 100, |x, _| Luma([(x * 255 / 199) as u8]))
    }

    #[test]
    fn every_new_mode_parses_round_trips_and_stays_binary() {
        for name in TONE_MODES {
            let mode = ToneMode::parse(Some(name)).unwrap();
            assert_eq!(mode.as_str(), *name);
            let raster =
                prepare_raster(&gradient_image(), &ImageRasterOptions { mode, ..options() })
                    .unwrap();
            assert!(raster.bitmap.data.iter().all(|&v| v == 0 || v == 255));
            assert_eq!(
                raster,
                prepare_raster(&gradient_image(), &ImageRasterOptions { mode, ..options() })
                    .unwrap(),
                "{name} 必须确定性"
            );
        }
        let err = ToneMode::parse(Some("bogus")).unwrap_err();
        assert!(err.contains("jarvis") && err.contains("grayscale"), "{err}");
    }

    #[test]
    fn negative_inverts_the_burn_pattern() {
        let square = black_square_on_white(100);
        let normal = prepare_raster(&square, &options()).unwrap();
        let negative = prepare_raster(
            &square,
            &ImageRasterOptions {
                negative: true,
                ..options()
            },
        )
        .unwrap();
        assert!(negative.negative);
        assert_eq!(burned(&normal) + burned(&negative), 100 * 100);
        for (a, b) in normal.bitmap.data.iter().zip(negative.bitmap.data.iter()) {
            assert_ne!(a, b, "反相后每个像素出光与否对调");
        }
    }

    const DARK: u8 = 40;

    /// 中间一块深色主体（120×120 里的 40..80），四周底色由 `background(x, y)` 给出。
    fn subject_on(background: impl Fn(u32, u32) -> u8) -> GrayImage {
        GrayImage::from_fn(120, 120, |x, y| {
            let inside = (40..80).contains(&x) && (40..80).contains(&y);
            Luma([if inside { DARK } else { background(x, y) }])
        })
    }

    /// 246 ~ 254 的近白噪声
    fn near_white_noise(x: u32, y: u32) -> u8 {
        246 + ((x * 37 + y * 101 + x * y) % 9) as u8
    }

    const TONED_MODES: [ToneMode; 8] = [
        ToneMode::Dither,
        ToneMode::Atkinson,
        ToneMode::Jarvis,
        ToneMode::Stucki,
        ToneMode::Ordered,
        ToneMode::Newsprint,
        ToneMode::Halftone,
        ToneMode::Grayscale,
    ];

    #[test]
    fn near_white_background_burns_nothing_and_leaves_the_subject_unchanged() {
        for mode in TONED_MODES {
            for negative in [false, true] {
                for midtone_gamma in [1.0, 2.5] {
                    let opts = ImageRasterOptions {
                        mode,
                        negative,
                        midtone_gamma,
                        gray_levels: MAX_GRAY_LEVELS,
                        ..options()
                    };
                    let run = |background: &dyn Fn(u32, u32) -> u8| {
                        let mut image = subject_on(background);
                        if negative {
                            image.pixels_mut().for_each(|p| p.0[0] = 255 - p.0[0]);
                        }
                        prepare_raster(&image, &opts).unwrap()
                    };
                    let noisy = run(&near_white_noise);
                    let label = format!("{mode:?} negative={negative} gamma={midtone_gamma}");
                    // 网点按格取平均、误差扩散会带出主体几个像素，离主体 8 像素外才算背景
                    let stray = noisy
                        .bitmap
                        .rows()
                        .enumerate()
                        .flat_map(|(y, row)| row.iter().enumerate().map(move |(x, v)| (x, y, *v)))
                        .filter(|&(x, y, v)| {
                            v == 0 && !((32..88).contains(&x) && (32..88).contains(&y))
                        })
                        .count();
                    assert_eq!(stray, 0, "{label}：近白底不应出光");
                    assert!(burned(&noisy) > 800, "{label}：主体要照常出光");
                    assert_eq!(noisy, run(&|_, _| 255), "{label}：应与纯白底逐点相同");
                }
            }
        }
    }

    #[test]
    fn near_white_cutoff_keeps_245_and_clears_246() {
        let flat = |level: u8, mode: ToneMode| {
            let image = GrayImage::from_pixel(200, 200, Luma([level]));
            let opts = ImageRasterOptions {
                mode,
                gray_levels: MAX_GRAY_LEVELS,
                ..options()
            };
            burned(&prepare_raster(&image, &opts).unwrap())
        };
        for mode in [ToneMode::Dither, ToneMode::Jarvis, ToneMode::Grayscale] {
            assert_eq!(flat(246, mode), 0, "{mode:?}");
            assert!(flat(245, mode) > 500, "{mode:?}：245 仍按浅灰处理");
        }
    }

    #[test]
    fn threshold_sketch_and_pass_through_still_see_the_raw_near_white() {
        let image = subject_on(near_white_noise);
        let raw = image.as_raw();
        let run = |change: ImageRasterOptions| prepare_raster(&image, &change).unwrap();
        let hard =
            |value: u8| dither_u8_flat(raw, 120, 120, DitherAlgorithm::Threshold, f64::from(value));
        // 阈值设在近白区间里：低于它的近白像素照旧出光
        let explicit = run(ImageRasterOptions {
            mode: ToneMode::Threshold,
            threshold: Some(250),
            ..options()
        });
        assert_eq!(explicit.bitmap, hard(250));
        assert!(burned(&explicit) > 40 * 40);
        // 自动识别成线稿、自动阈值
        let auto = run(options());
        assert_eq!(auto.mode, ToneMode::Threshold);
        assert_eq!(auto.threshold, Some(otsu_threshold_raw(raw)));
        assert_eq!(auto.bitmap, hard(otsu_threshold_raw(raw)));
        let sketch = run(ImageRasterOptions {
            mode: ToneMode::Sketch,
            ..options()
        });
        assert_eq!(sketch.bitmap, sketch_edges_u8_flat(raw, 120, 120));
        // 直通要求原样：近白照旧参与抖动
        let direct = run(ImageRasterOptions {
            mode: ToneMode::Dither,
            pass_through: true,
            ..options()
        });
        assert_eq!(
            direct.bitmap,
            dither_u8_flat_serpentine(raw, 120, 120, DitherAlgorithm::FloydSteinberg, 128.0)
        );
        assert!(
            burned(&direct)
                > burned(&run(ImageRasterOptions {
                    mode: ToneMode::Dither,
                    ..options()
                }))
        );
    }

    #[test]
    fn halftone_uses_requested_cell_and_validates_it() {
        let raster = prepare_raster(
            &gradient_image(),
            &ImageRasterOptions {
                mode: ToneMode::Halftone,
                halftone_cell_mm: Some(0.8),
                halftone_angle_deg: 30.0,
                ..options()
            },
        )
        .unwrap();
        assert_eq!(raster.halftone_cell_mm, Some(0.8));
        assert_eq!(raster.halftone_angle_deg, Some(30.0));
        let dark = |r: &PreparedRaster, cols: std::ops::Range<usize>| {
            r.bitmap
                .rows()
                .map(|row| row[cols.clone()].iter().filter(|&&v| v == 0).count())
                .sum::<usize>()
        };
        assert!(dark(&raster, 0..100) > dark(&raster, 100..200) * 2);
        // 默认网格：max(25.4/50, 4 × 0.1) = 0.508 mm
        let default = prepare_raster(
            &gradient_image(),
            &ImageRasterOptions {
                mode: ToneMode::Halftone,
                ..options()
            },
        )
        .unwrap();
        assert!((default.halftone_cell_mm.unwrap() - 0.508).abs() < 1e-9);
        for (cell, angle) in [(Some(0.15), 45.0), (Some(11.0), 45.0), (Some(0.8), 120.0)] {
            let err = prepare_raster(
                &gradient_image(),
                &ImageRasterOptions {
                    mode: ToneMode::Halftone,
                    halftone_cell_mm: cell,
                    halftone_angle_deg: angle,
                    ..options()
                },
            )
            .unwrap_err();
            assert!(
                err.contains("网点") || err.contains("halftone_angle_deg"),
                "{err}"
            );
        }
        // 其他模式不回显网点参数
        assert_eq!(
            prepare_raster(&gradient_image(), &options())
                .unwrap()
                .halftone_cell_mm,
            None
        );
    }

    #[test]
    fn grayscale_keeps_bounded_levels_and_previews_shades() {
        let raster = prepare_raster(
            &gradient_image(),
            &ImageRasterOptions {
                mode: ToneMode::Grayscale,
                gray_levels: 8,
                ..options()
            },
        )
        .unwrap();
        let levels = raster.levels.as_ref().unwrap();
        assert_eq!(raster.gray_levels, Some(8));
        assert!(levels.data.iter().all(|&l| l < 8));
        assert_eq!(levels[0][0], 7);
        assert_eq!(levels[0][199], 0);
        let preview = raster.preview();
        assert_eq!(preview.get_pixel(0, 0).0[0], 0);
        assert_eq!(preview.get_pixel(199, 0).0[0], 255);
        assert!((1..255).contains(&preview.get_pixel(100, 0).0[0]));
        for bad in [1, 65] {
            assert!(
                prepare_raster(
                    &gradient_image(),
                    &ImageRasterOptions {
                        mode: ToneMode::Grayscale,
                        gray_levels: bad,
                        ..options()
                    }
                )
                .is_err()
            );
        }
    }

    #[test]
    fn pass_through_keeps_source_pixels_and_derives_line_interval() {
        let source = GrayImage::from_fn(300, 150, |x, y| {
            Luma([if (x + y) % 2 == 0 { 0 } else { 255 }])
        });
        let raster = prepare_raster(
            &source,
            &ImageRasterOptions {
                pass_through: true,
                width_mm: Some(45.0),
                ..options()
            },
        )
        .unwrap();
        assert!(raster.pass_through);
        assert_eq!((raster.grid_width, raster.grid_height), (300, 150));
        assert!((raster.pixel_size_mm - 0.15).abs() < 1e-9);
        assert!((raster.height_mm - 22.5).abs() < 1e-9);
        // 已抖动的棋盘格原样保留（自动判为阈值，不再重采样或二次抖动）
        assert_eq!(burned(&raster), 300 * 150 / 2);
        let err = prepare_raster(
            &source,
            &ImageRasterOptions {
                pass_through: true,
                width_mm: Some(9.0),
                ..options()
            },
        )
        .unwrap_err();
        assert!(err.contains("直通模式"), "{err}");
    }

    fn black_square_on_white(size: u32) -> GrayImage {
        GrayImage::from_fn(size, size, |x, y| {
            let inside =
                (size / 4..size * 3 / 4).contains(&x) && (size / 4..size * 3 / 4).contains(&y);
            Luma([if inside { 0 } else { 255 }])
        })
    }

    #[test]
    fn oversized_source_without_size_is_fitted_into_the_machine() {
        // 2000 × 1000 px 按 0.1 mm 是 200 × 100 mm，必须缩到 100 × 50 mm
        let source = GrayImage::from_pixel(2000, 1000, Luma([255]));
        let raster = prepare_raster(&source, &options()).unwrap();
        assert!(raster.auto_fitted);
        assert_eq!((raster.grid_width, raster.grid_height), (1000, 500));
        assert!((raster.width_mm - 100.0).abs() < 1e-9 && (raster.height_mm - 50.0).abs() < 1e-9);
    }

    #[test]
    fn small_source_keeps_its_natural_size() {
        let raster = prepare_raster(&black_square_on_white(200), &options()).unwrap();
        assert!(!raster.auto_fitted);
        assert_eq!((raster.grid_width, raster.grid_height), (200, 200));
    }

    #[test]
    fn explicit_size_scales_with_aspect_and_rejects_oversize() {
        let source = GrayImage::from_pixel(400, 200, Luma([255]));
        let one_side = prepare_raster(
            &source,
            &ImageRasterOptions {
                width_mm: Some(60.0),
                ..options()
            },
        )
        .unwrap();
        assert_eq!((one_side.grid_width, one_side.grid_height), (600, 300));
        // 宽高都给：按比例放进 80 × 30 的框 → 60 × 30
        let boxed = prepare_raster(
            &source,
            &ImageRasterOptions {
                width_mm: Some(80.0),
                height_mm: Some(30.0),
                ..options()
            },
        )
        .unwrap();
        assert_eq!((boxed.grid_width, boxed.grid_height), (600, 300));
        let err = prepare_raster(
            &source,
            &ImageRasterOptions {
                width_mm: Some(150.0),
                ..options()
            },
        )
        .unwrap_err();
        assert!(err.contains("超出机器幅面"), "{err}");
        assert!(
            prepare_raster(
                &source,
                &ImageRasterOptions {
                    height_mm: Some(-1.0),
                    ..options()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn overscan_margin_shrinks_the_usable_width() {
        let source = GrayImage::from_pixel(2000, 500, Luma([255]));
        let fitted = prepare_raster(
            &source,
            &ImageRasterOptions {
                scan_overscan_mm: 1.0,
                ..options()
            },
        )
        .unwrap();
        assert!(fitted.auto_fitted);
        assert_eq!(
            fitted.grid_width, 980,
            "100 mm 幅面减两侧 1 mm 过扫描 → 98 mm"
        );
        let err = prepare_raster(
            &source,
            &ImageRasterOptions {
                scan_overscan_mm: 1.0,
                width_mm: Some(99.0),
                ..options()
            },
        )
        .unwrap_err();
        assert!(err.contains("过扫描"), "{err}");
        assert!(
            prepare_raster(
                &source,
                &ImageRasterOptions {
                    scan_overscan_mm: 1.0,
                    width_mm: Some(98.0),
                    ..options()
                }
            )
            .is_ok()
        );
    }

    #[test]
    fn material_pixel_size_sets_the_grid() {
        let source = GrayImage::from_pixel(500, 500, Luma([255]));
        let raster = prepare_raster(
            &source,
            &ImageRasterOptions {
                pixel_size_mm: 0.2,
                width_mm: Some(50.0),
                ..options()
            },
        )
        .unwrap();
        assert_eq!((raster.grid_width, raster.grid_height), (250, 250));
        assert!(
            prepare_raster(
                &source,
                &ImageRasterOptions {
                    pixel_size_mm: 0.01,
                    ..options()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn transparent_background_does_not_burn() {
        let mut rgba = RgbaImage::from_pixel(50, 50, Rgba([0, 0, 0, 0]));
        for x in 20..30 {
            for y in 20..30 {
                rgba.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
        let gray = flatten_on_white(&DynamicImage::ImageRgba8(rgba));
        assert_eq!(gray.get_pixel(0, 0).0[0], 255);
        assert_eq!(gray.get_pixel(25, 25).0[0], 0);
        let raster = prepare_raster(&gray, &options()).unwrap();
        let burned: usize = raster.bitmap.data.iter().filter(|&&v| v == 0).count();
        assert_eq!(burned, 100);
    }

    #[test]
    fn photos_are_dithered_and_line_art_is_thresholded() {
        let gradient = GrayImage::from_fn(200, 100, |x, _| Luma([(x * 255 / 199) as u8]));
        let photo = prepare_raster(&gradient, &options()).unwrap();
        assert_eq!(photo.mode, ToneMode::Dither);
        // 抖动保留灰度：左半明显比右半黑
        let dark = |range: std::ops::Range<usize>| {
            photo
                .bitmap
                .rows()
                .map(|row| row[range.clone()].iter().filter(|&&v| v == 0).count())
                .sum::<usize>()
        };
        assert!(dark(0..100) > dark(100..200) * 3);
        assert!(dark(100..200) > 0, "右半应仍有少量点，而不是硬阈值的全白");

        let line_art = prepare_raster(&black_square_on_white(200), &options()).unwrap();
        assert_eq!(line_art.mode, ToneMode::Threshold);
        assert!(line_art.threshold.is_some());

        let forced = prepare_raster(
            &gradient,
            &ImageRasterOptions {
                mode: ToneMode::Threshold,
                threshold: Some(100),
                ..options()
            },
        )
        .unwrap();
        assert_eq!(forced.threshold, Some(100));
        // 2026-11-16 起 sketch 等 LightBurn 模式合法，未知值仍拒绝
        assert!(ToneMode::parse(Some("sketch")).is_ok());
        assert!(ToneMode::parse(Some("pencil")).is_err());
    }

    #[test]
    fn encode_preview_png_roundtrips_pixel_for_pixel_for_binary_and_grayscale() {
        // 覆盖非 8 倍数宽度（13、257）与 8 倍数宽度（64），检验 1-bit PNG 位打包无偏移
        for &(w, h) in &[(13_u32, 19_u32), (64, 32), (257, 31)] {
            let img = GrayImage::from_fn(w, h, |x, y| Luma([((x * 13 + y * 29) % 256) as u8]));
            for mode in [ToneMode::Dither, ToneMode::Threshold, ToneMode::Grayscale] {
                let mut opts = ImageRasterOptions::new(0.2, 100.0, 100.0);
                opts.width_mm = Some(f64::from(w) * 0.2);
                opts.height_mm = Some(f64::from(h) * 0.2);
                opts.mode = mode;
                opts.pass_through = true;
                let prepared = prepare_raster(&img, &opts).unwrap();
                let encoded = prepared.encode_preview_png().unwrap();
                let decoded = image::load_from_memory(&encoded).unwrap().into_luma8();
                let expected = prepared.preview();
                assert_eq!(
                    decoded.dimensions(),
                    expected.dimensions(),
                    "dims mismatch for {w}x{h} {mode:?}"
                );
                assert_eq!(
                    decoded.as_raw(),
                    expected.as_raw(),
                    "1-bit/8-bit PNG 预览解码必须与 preview() 逐像素完全一致 ({w}x{h} {mode:?})"
                );
            }
        }
    }

    #[test]
    fn flatten_on_white_matches_reference_across_color_types_and_parallel_path() {
        // 256×200 = 51200 >= 32768 触发 rayon 并行路径
        let (w, h) = (256_u32, 200_u32);
        let rgb = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
        });
        let got_rgb = flatten_on_white(&DynamicImage::ImageRgb8(rgb.clone()));
        for y in 0..h {
            for x in 0..w {
                let p = rgb.get_pixel(x, y).0;
                let exp =
                    (0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2]))
                        .round()
                        .clamp(0.0, 255.0) as u8;
                assert_eq!(got_rgb.get_pixel(x, y).0[0], exp);
            }
        }

        let rgba = RgbaImage::from_fn(w, h, |x, y| {
            let a = match (x + y) % 4 {
                0 => 0,
                1 => 255,
                2 => 128,
                _ => 63,
            };
            Rgba([
                ((x * 3) % 256) as u8,
                ((y * 5) % 256) as u8,
                ((x ^ y) % 256) as u8,
                a,
            ])
        });
        let got_rgba = flatten_on_white(&DynamicImage::ImageRgba8(rgba.clone()));
        for y in 0..h {
            for x in 0..w {
                let p = rgba.get_pixel(x, y).0;
                let alpha = f64::from(p[3]) / 255.0;
                let luma =
                    0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2]);
                let exp = (luma * alpha + 255.0 * (1.0 - alpha))
                    .round()
                    .clamp(0.0, 255.0) as u8;
                assert_eq!(got_rgba.get_pixel(x, y).0[0], exp);
            }
        }

        let la = image::GrayAlphaImage::from_fn(64, 64, |x, y| {
            image::LumaA([((x * 7) % 256) as u8, ((y * 4) % 256) as u8])
        });
        let got_la = flatten_on_white(&DynamicImage::ImageLumaA8(la.clone()));
        for y in 0..64 {
            for x in 0..64 {
                let p = la.get_pixel(x, y).0;
                let alpha = f64::from(p[1]) / 255.0;
                let exp = (f64::from(p[0]) * alpha + 255.0 * (1.0 - alpha))
                    .round()
                    .clamp(0.0, 255.0) as u8;
                assert_eq!(got_la.get_pixel(x, y).0[0], exp);
            }
        }
    }

    #[test]
    fn encode_preview_png_returns_err_on_zero_or_mismatched_dimensions() {
        let mut prepared = prepare_raster(&black_square_on_white(16), &options()).unwrap();
        prepared.grid_width = 0;
        assert!(prepared.encode_preview_png().is_err());

        let mut mismatch = prepare_raster(&black_square_on_white(16), &options()).unwrap();
        mismatch.bitmap = FlatGrid::new(1, 1, 255);
        assert!(mismatch.encode_preview_png().is_err());
    }

    #[test]
    fn staged_stage1_stage2_matches_prepare_raster_across_modes() {
        let src = gradient_image();
        let stage0 = FlatGrid {
            width: src.width() as usize,
            height: src.height() as usize,
            data: src.as_raw().to_vec(),
        };
        for negative in [false, true] {
            for mode in [
                ToneMode::Auto,
                ToneMode::Dither,
                ToneMode::Threshold,
                ToneMode::Ordered,
                ToneMode::Jarvis,
                ToneMode::Halftone,
                ToneMode::Sketch,
                ToneMode::Grayscale,
            ] {
                let opts = ImageRasterOptions {
                    mode,
                    negative,
                    width_mm: Some(25.0),
                    height_mm: Some(12.5),
                    ..options()
                };
                let direct = prepare_raster(&src, &opts).unwrap();
                let spec = resolve_raster_grid_spec(src.width(), src.height(), &opts).unwrap();
                let s1 = resample_raster_stage1(
                    &stage0,
                    spec.grid_width,
                    spec.grid_height,
                    opts.negative,
                );
                let staged = prepare_raster_from_stage1(&s1, &spec, &opts).unwrap();
                assert_eq!(
                    staged, direct,
                    "staged pipeline mismatch for mode={mode:?}, negative={negative}"
                );
            }
        }
    }

    /// 可刻宽度不是像素的整数倍时少一个像素，不能四舍五入到幅面外面。
    #[test]
    fn full_bed_images_never_round_up_past_the_work_area() {
        for (overscan, pixel) in [(0.25, 0.2), (1.0, 0.3), (0.0, 0.1), (2.25, 0.07)] {
            let opts = ImageRasterOptions {
                scan_overscan_mm: overscan,
                ..ImageRasterOptions::new(pixel, 100.0, 100.0)
            };
            for (w, h) in [(4000, 400), (400, 4000)] {
                let spec = resolve_raster_grid_spec(w, h, &opts).unwrap();
                let (area_w, area_h) = usable_area(&opts);
                assert!(spec.width_mm <= area_w + 1e-6, "{spec:?}");
                assert!(spec.height_mm <= area_h + 1e-6, "{spec:?}");
                let spare = (area_w - spec.width_mm).min(area_h - spec.height_mm);
                assert!(spare < pixel, "最多少一个像素：{spec:?}");
            }
        }
    }
}
