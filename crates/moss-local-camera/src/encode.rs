//! 原始像素帧（BGRA / RGBA / BGR24 / NV12 / YUYV / UYVY / MJPEG）转 RGB、按 `max_edge` 等比缩放并编码 JPEG。

use std::time::Duration;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ImageFormat, RgbImage};

use crate::{CameraError, CapturedFrame, DEFAULT_MAX_EDGE, MAX_MAX_EDGE, MIN_MAX_EDGE};

/// 预热完成后连续采集并挑最清晰 1 帧的最大候选帧数。
pub const BURST_FRAME_COUNT: usize = 3;

/// 连拍候选帧之间的最小采样间隔（兼顾 3 帧覆盖 ~250 ms 与手抖/自动曝光收敛观测）。
pub const BURST_MIN_INTERVAL: Duration = Duration::from_millis(120);

/// 正常曝光平均亮度下限（低于此值视为极暗/未曝光帧）。
pub const EXPOSURE_MIN_LUMA: f64 = 20.0;

/// 正常曝光平均亮度上限（高于此值视为死白/过曝帧）。
pub const EXPOSURE_MAX_LUMA: f64 = 235.0;

/// 相邻候选帧平均亮度相对漂移阈值（超过 6% 认为自动曝光仍在收敛，舍弃更早帧）。
pub const EXPOSURE_DRIFT_RATIO: f64 = 0.06;

/// 拉普拉斯方差抽样计算的逻辑边长上限（像素），兼顾精度与单帧 < 1 ms 耗时。
const SHARPNESS_SAMPLE_MAX_EDGE: usize = 320;

/// 单帧清晰度与平均亮度质量指标（供 USB 与局域网 MJPEG 共同复用）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameQuality {
    pub sharpness: f64,
    pub mean_luma: f64,
}

const ZERO_FRAME_QUALITY: FrameQuality = FrameQuality {
    sharpness: 0.0,
    mean_luma: 0.0,
};

/// 单帧原始像素数据（已从系统缓冲区拷贝至自有内存，便于立即释放摄像头会话并灭灯后再编码）。
#[derive(Debug, Clone)]
pub struct RawFrame {
    pub width: u32,
    pub height: u32,
    pub format: RawPixelFormat,
}

/// 摄像头常见像素格式。
#[derive(Debug, Clone)]
pub enum RawPixelFormat {
    Bgra {
        data: Vec<u8>,
        stride: usize,
        top_down: bool,
    },
    Rgba {
        data: Vec<u8>,
        stride: usize,
    },
    Bgr24 {
        data: Vec<u8>,
        stride: usize,
        top_down: bool,
    },
    Nv12 {
        y_plane: Vec<u8>,
        y_stride: usize,
        uv_plane: Vec<u8>,
        uv_stride: usize,
        full_range: bool,
    },
    Yuyv {
        data: Vec<u8>,
        stride: usize,
        full_range: bool,
    },
    Uyvy {
        data: Vec<u8>,
        stride: usize,
        full_range: bool,
    },
    Jpeg {
        data: Vec<u8>,
    },
}

/// 归一化 `max_edge`：传入 0 时使用默认值（1280），其余夹紧到 `160..=4096`。
pub fn clamp_max_edge(max_edge: u32) -> u32 {
    if max_edge == 0 {
        DEFAULT_MAX_EDGE
    } else {
        max_edge.clamp(MIN_MAX_EDGE, MAX_MAX_EDGE)
    }
}

/// 计算等比缩放后的目标尺寸；原图已不超过 `max_edge` 时不放大。
pub fn scaled_dimensions(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    let limit = clamp_max_edge(max_edge);
    let longest = width.max(height);
    if longest == 0 || longest <= limit {
        return (width, height);
    }
    let scale = f64::from(limit) / f64::from(longest);
    let target_w = ((f64::from(width) * scale).round() as u32)
        .max(1)
        .min(limit);
    let target_h = ((f64::from(height) * scale).round() as u32)
        .max(1)
        .min(limit);
    (target_w, target_h)
}

fn validate_dimensions(width: u32, height: u32) -> Result<(usize, usize), CameraError> {
    if width == 0 || height == 0 {
        return Err(CameraError::CaptureFailed(
            "视频帧尺寸无效（宽高为 0）".into(),
        ));
    }
    // 防止异常驱动上报极大尺寸造成内存分配溢出（上限 16384x16384）
    if width > 16_384 || height > 16_384 {
        return Err(CameraError::CaptureFailed(format!(
            "视频帧尺寸超出安全上限：{width}x{height}"
        )));
    }
    Ok((width as usize, height as usize))
}

fn validate_packed_buffer(
    data_len: usize,
    width: usize,
    height: usize,
    stride: usize,
    min_row_bytes: usize,
    label: &str,
) -> Result<(), CameraError> {
    if stride < min_row_bytes {
        return Err(CameraError::CaptureFailed(format!(
            "{label} 行步长过小：{stride} < {min_row_bytes}（width={width}）"
        )));
    }
    let needed = stride
        .checked_mul(height - 1)
        .and_then(|v| v.checked_add(min_row_bytes))
        .ok_or_else(|| CameraError::CaptureFailed(format!("{label} 缓冲区尺寸溢出")))?;
    if data_len < needed {
        return Err(CameraError::CaptureFailed(format!(
            "{label} 缓冲区截断：{data_len} < {needed}"
        )));
    }
    Ok(())
}

/// 将 BGRA8 / BGRX32（支持 Windows 自底向上负步长帧）转为紧凑 RGB24 图像。
pub fn bgra_to_rgb(
    data: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    top_down: bool,
) -> Result<RgbImage, CameraError> {
    let (w, h) = validate_dimensions(width, height)?;
    let min_row = w
        .checked_mul(4)
        .ok_or_else(|| CameraError::CaptureFailed("BGRA 行宽溢出".into()))?;
    validate_packed_buffer(data.len(), w, h, stride, min_row, "BGRA")?;

    let mut rgb = vec![0u8; w * h * 3];
    for dst_y in 0..h {
        let src_y = if top_down { dst_y } else { h - 1 - dst_y };
        let src_row = &data[src_y * stride..src_y * stride + min_row];
        let dst_row = &mut rgb[dst_y * w * 3..(dst_y + 1) * w * 3];
        for (src_px, dst_px) in src_row
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst_row.as_chunks_mut::<3>().0.iter_mut())
        {
            dst_px[0] = src_px[2];
            dst_px[1] = src_px[1];
            dst_px[2] = src_px[0];
        }
    }
    RgbImage::from_raw(width, height, rgb)
        .ok_or_else(|| CameraError::CaptureFailed("构建 RGB 图像失败".into()))
}

/// 将 RGBA8 转为紧凑 RGB24 图像。
pub fn rgba_to_rgb(
    data: &[u8],
    width: u32,
    height: u32,
    stride: usize,
) -> Result<RgbImage, CameraError> {
    let (w, h) = validate_dimensions(width, height)?;
    let min_row = w
        .checked_mul(4)
        .ok_or_else(|| CameraError::CaptureFailed("RGBA 行宽溢出".into()))?;
    validate_packed_buffer(data.len(), w, h, stride, min_row, "RGBA")?;

    let mut rgb = vec![0u8; w * h * 3];
    for y in 0..h {
        let src_row = &data[y * stride..y * stride + min_row];
        let dst_row = &mut rgb[y * w * 3..(y + 1) * w * 3];
        for (src_px, dst_px) in src_row
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst_row.as_chunks_mut::<3>().0.iter_mut())
        {
            dst_px[0] = src_px[0];
            dst_px[1] = src_px[1];
            dst_px[2] = src_px[2];
        }
    }
    RgbImage::from_raw(width, height, rgb)
        .ok_or_else(|| CameraError::CaptureFailed("构建 RGB 图像失败".into()))
}

/// 将 BGR24（支持 Windows 自底向上帧）转为紧凑 RGB24 图像。
pub fn bgr24_to_rgb(
    data: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    top_down: bool,
) -> Result<RgbImage, CameraError> {
    let (w, h) = validate_dimensions(width, height)?;
    let min_row = w
        .checked_mul(3)
        .ok_or_else(|| CameraError::CaptureFailed("BGR24 行宽溢出".into()))?;
    validate_packed_buffer(data.len(), w, h, stride, min_row, "BGR24")?;

    let mut rgb = vec![0u8; w * h * 3];
    for dst_y in 0..h {
        let src_y = if top_down { dst_y } else { h - 1 - dst_y };
        let src_row = &data[src_y * stride..src_y * stride + min_row];
        let dst_row = &mut rgb[dst_y * w * 3..(dst_y + 1) * w * 3];
        for (src_px, dst_px) in src_row
            .as_chunks::<3>()
            .0
            .iter()
            .zip(dst_row.as_chunks_mut::<3>().0.iter_mut())
        {
            dst_px[0] = src_px[2];
            dst_px[1] = src_px[1];
            dst_px[2] = src_px[0];
        }
    }
    RgbImage::from_raw(width, height, rgb)
        .ok_or_else(|| CameraError::CaptureFailed("构建 RGB 图像失败".into()))
}

#[inline]
fn yuv_to_rgb_pixel(y: u8, u: u8, v: u8, full_range: bool) -> [u8; 3] {
    let d = i32::from(u) - 128;
    let e = i32::from(v) - 128;
    if full_range {
        let y_i = i32::from(y);
        let r = (y_i + ((359 * e + 128) >> 8)).clamp(0, 255) as u8;
        let g = (y_i - ((88 * d + 183 * e + 128) >> 8)).clamp(0, 255) as u8;
        let b = (y_i + ((454 * d + 128) >> 8)).clamp(0, 255) as u8;
        [r, g, b]
    } else {
        let c = (i32::from(y) - 16).max(0);
        let r = ((298 * c + 409 * e + 128) >> 8).clamp(0, 255) as u8;
        let g = ((298 * c - 100 * d - 208 * e + 128) >> 8).clamp(0, 255) as u8;
        let b = ((298 * c + 516 * d + 128) >> 8).clamp(0, 255) as u8;
        [r, g, b]
    }
}

/// 计算 NV12 2D 缓冲区中 Y 平面的真实行跨度（处理硬件表面 16/32 像素高度对齐，例如 1080 → 1088）。
///
/// 当 `total_buffer_bytes` 恰好符合 `stride * surface_rows * 3 / 2` 且 `surface_rows >= visible_height`
/// 时返回对齐后的 `surface_rows`，用于定位紧随其后的 UV 平面起点；否则回退 `visible_height`。
pub fn compute_nv12_y_plane_rows(
    visible_height: usize,
    stride: usize,
    total_buffer_bytes: Option<usize>,
) -> usize {
    let Some(total) = total_buffer_bytes else {
        return visible_height;
    };
    if visible_height == 0 || stride == 0 {
        return visible_height;
    }
    let denom = (stride as u128).saturating_mul(3);
    let numer = (total as u128).saturating_mul(2);
    if denom == 0 || !numer.is_multiple_of(denom) {
        return visible_height;
    }
    let Ok(surface_rows) = usize::try_from(numer / denom) else {
        return visible_height;
    };
    let uv_rows = visible_height.div_ceil(2);
    let required = surface_rows
        .checked_add(uv_rows)
        .and_then(|rows| rows.checked_mul(stride));
    if surface_rows >= visible_height && required.is_some_and(|need| need <= total) {
        surface_rows
    } else {
        visible_height
    }
}

/// 将半平面 NV12（Y + 交错 UV，支持 video range / full range）转为 RGB24 图像。
pub fn nv12_to_rgb(
    y_plane: &[u8],
    y_stride: usize,
    uv_plane: &[u8],
    uv_stride: usize,
    width: u32,
    height: u32,
    full_range: bool,
) -> Result<RgbImage, CameraError> {
    let (w, h) = validate_dimensions(width, height)?;
    validate_packed_buffer(y_plane.len(), w, h, y_stride, w, "NV12 Y 平面")?;
    let uv_rows = h.div_ceil(2);
    let uv_pairs = w.div_ceil(2);
    let min_uv_row = uv_pairs
        .checked_mul(2)
        .ok_or_else(|| CameraError::CaptureFailed("NV12 UV 行宽溢出".into()))?;
    validate_packed_buffer(
        uv_plane.len(),
        uv_pairs,
        uv_rows,
        uv_stride,
        min_uv_row,
        "NV12 UV 平面",
    )?;

    let mut rgb = vec![0u8; w * h * 3];
    for y in 0..h {
        let y_row = &y_plane[y * y_stride..y * y_stride + w];
        let uv_row_idx = (y / 2).min(uv_rows - 1);
        let uv_row = &uv_plane[uv_row_idx * uv_stride..uv_row_idx * uv_stride + min_uv_row];
        let dst_row = &mut rgb[y * w * 3..(y + 1) * w * 3];
        for (x, (&y_val, dst_px)) in y_row
            .iter()
            .zip(dst_row.as_chunks_mut::<3>().0.iter_mut())
            .enumerate()
        {
            let pair = (x / 2).min(uv_pairs - 1);
            *dst_px = yuv_to_rgb_pixel(y_val, uv_row[pair * 2], uv_row[pair * 2 + 1], full_range);
        }
    }
    RgbImage::from_raw(width, height, rgb)
        .ok_or_else(|| CameraError::CaptureFailed("构建 RGB 图像失败".into()))
}

fn packed_422_to_rgb(
    data: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    full_range: bool,
    uyvy_order: bool,
) -> Result<RgbImage, CameraError> {
    let label = if uyvy_order { "UYVY" } else { "YUYV" };
    let (w, h) = validate_dimensions(width, height)?;
    let pairs = w.div_ceil(2);
    let min_row = pairs
        .checked_mul(4)
        .ok_or_else(|| CameraError::CaptureFailed(format!("{label} 行宽溢出")))?;
    validate_packed_buffer(data.len(), w, h, stride, min_row, label)?;

    let mut rgb = vec![0u8; w * h * 3];
    for y in 0..h {
        let src_row = &data[y * stride..y * stride + min_row];
        let dst_row = &mut rgb[y * w * 3..(y + 1) * w * 3];
        for pair_idx in 0..pairs {
            let base = pair_idx * 4;
            let (y0, u, y1, v) = if uyvy_order {
                (
                    src_row[base + 1],
                    src_row[base],
                    src_row[base + 3],
                    src_row[base + 2],
                )
            } else {
                (
                    src_row[base],
                    src_row[base + 1],
                    src_row[base + 2],
                    src_row[base + 3],
                )
            };
            let x0 = pair_idx * 2;
            let px0 = yuv_to_rgb_pixel(y0, u, v, full_range);
            dst_row[x0 * 3] = px0[0];
            dst_row[x0 * 3 + 1] = px0[1];
            dst_row[x0 * 3 + 2] = px0[2];
            let x1 = x0 + 1;
            if x1 < w {
                let px1 = yuv_to_rgb_pixel(y1, u, v, full_range);
                dst_row[x1 * 3] = px1[0];
                dst_row[x1 * 3 + 1] = px1[1];
                dst_row[x1 * 3 + 2] = px1[2];
            }
        }
    }
    RgbImage::from_raw(width, height, rgb)
        .ok_or_else(|| CameraError::CaptureFailed("构建 RGB 图像失败".into()))
}

/// 将 YUYV / YUY2（`[Y0, U, Y1, V]`）转为 RGB24 图像。
pub fn yuyv_to_rgb(
    data: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    full_range: bool,
) -> Result<RgbImage, CameraError> {
    packed_422_to_rgb(data, width, height, stride, full_range, false)
}

/// 将 UYVY / `2vuy`（`[U, Y0, V, Y1]`）转为 RGB24 图像。
pub fn uyvy_to_rgb(
    data: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    full_range: bool,
) -> Result<RgbImage, CameraError> {
    packed_422_to_rgb(data, width, height, stride, full_range, true)
}

/// 将 RGB24 图像等比缩放到 `max_edge` 并编码为指定质量的 JPEG。
pub fn encode_rgb_to_jpeg(
    image: RgbImage,
    max_edge: u32,
    quality: u8,
) -> Result<CapturedFrame, CameraError> {
    let (src_w, src_h) = image.dimensions();
    if src_w == 0 || src_h == 0 {
        return Err(CameraError::CaptureFailed("图像尺寸为空".into()));
    }
    let (target_w, target_h) = scaled_dimensions(src_w, src_h, max_edge);
    let final_img = if target_w != src_w || target_h != src_h {
        image::imageops::resize(&image, target_w, target_h, FilterType::Triangle)
    } else {
        image
    };
    let clamped_quality = quality.clamp(1, 100);
    let mut jpeg_bytes = Vec::with_capacity((target_w as usize * target_h as usize) / 4);
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, clamped_quality);
    encoder
        .encode_image(&final_img)
        .map_err(|err| CameraError::CaptureFailed(format!("JPEG 编码失败：{err}")))?;
    Ok(CapturedFrame {
        jpeg_bytes,
        width: target_w,
        height: target_h,
    })
}

/// 将原始视频帧转换、缩放并编码为 JPEG。
pub fn encode_raw_frame(
    frame: &RawFrame,
    max_edge: u32,
    quality: u8,
) -> Result<CapturedFrame, CameraError> {
    let rgb = match &frame.format {
        RawPixelFormat::Bgra {
            data,
            stride,
            top_down,
        } => bgra_to_rgb(data, frame.width, frame.height, *stride, *top_down)?,
        RawPixelFormat::Rgba { data, stride } => {
            rgba_to_rgb(data, frame.width, frame.height, *stride)?
        }
        RawPixelFormat::Bgr24 {
            data,
            stride,
            top_down,
        } => bgr24_to_rgb(data, frame.width, frame.height, *stride, *top_down)?,
        RawPixelFormat::Nv12 {
            y_plane,
            y_stride,
            uv_plane,
            uv_stride,
            full_range,
        } => nv12_to_rgb(
            y_plane,
            *y_stride,
            uv_plane,
            *uv_stride,
            frame.width,
            frame.height,
            *full_range,
        )?,
        RawPixelFormat::Yuyv {
            data,
            stride,
            full_range,
        } => yuyv_to_rgb(data, frame.width, frame.height, *stride, *full_range)?,
        RawPixelFormat::Uyvy {
            data,
            stride,
            full_range,
        } => uyvy_to_rgb(data, frame.width, frame.height, *stride, *full_range)?,
        RawPixelFormat::Jpeg { data } => {
            let decoded = image::load_from_memory_with_format(data, ImageFormat::Jpeg)
                .map_err(|err| CameraError::CaptureFailed(format!("MJPEG 帧解码失败：{err}")))?;
            decoded.to_rgb8()
        }
    };
    encode_rgb_to_jpeg(rgb, max_edge, quality)
}

#[inline]
fn sharpness_sample_step(len: usize) -> usize {
    let raw = len.div_ceil(SHARPNESS_SAMPLE_MAX_EDGE).max(1);
    // 强制使用奇数步长（1, 3, 5, ...），避免偶数步长在棋盘/细条纹上因奇偶相位锁死而漏检锐度。
    raw | 1
}

#[inline]
fn rgb_to_luma(r: u8, g: u8, b: u8) -> u8 {
    ((77 * u32::from(r) + 150 * u32::from(g) + 29 * u32::from(b) + 128) >> 8) as u8
}

/// 在同一次抽样遍历中计算灰度图像的 4-邻域离散拉普拉斯方差（清晰度）与平均亮度。
///
/// - 空图（宽或高为 0）返回 `(0.0, 0.0)`；
/// - 宽或高小于 3 时 `sharpness = 0.0`，但仍按步长采样计算 `mean_luma`；
/// - 宽和高均 `>= 3` 时仅遍历内部像素，对超大帧按奇数步长抽样并按行轮转起始列偏移，
///   将逻辑边长控制在 ≤ ~320 像素内，零大块分配且单帧耗时 < 1 ms；
/// - 使用 `f64` 累加防溢出，`sharpness` 夹紧到非负有限值。
pub fn frame_quality_luma(
    width: usize,
    height: usize,
    luma_at: impl Fn(usize, usize) -> u8,
) -> FrameQuality {
    if width == 0 || height == 0 {
        return ZERO_FRAME_QUALITY;
    }

    let step_x = sharpness_sample_step(width);
    let step_y = sharpness_sample_step(height);

    if width < 3 || height < 3 {
        let mut luma_sum = 0.0_f64;
        let mut count = 0_u64;
        let mut y = 0usize;
        while y < height {
            let mut x = 0usize;
            while x < width {
                luma_sum += f64::from(luma_at(x, y));
                count += 1;
                x += step_x;
            }
            y += step_y;
        }
        let mean_luma = if count > 0 {
            luma_sum / (count as f64)
        } else {
            0.0
        };
        return FrameQuality {
            sharpness: 0.0,
            mean_luma,
        };
    }

    let mut lap_sum = 0.0_f64;
    let mut lap_sum_sq = 0.0_f64;
    let mut luma_sum = 0.0_f64;
    let mut count = 0_u64;

    let mut y = 1usize;
    let mut row_idx = 0usize;
    while y + 1 < height {
        // 步长 > 1 时按行轮转起始列偏移，避免孤立竖直边缘恰好落入步长缝隙。
        let mut x = 1 + (row_idx % step_x);
        while x + 1 < width {
            let c_u8 = luma_at(x, y);
            let c = i32::from(c_u8);
            let up = i32::from(luma_at(x, y - 1));
            let down = i32::from(luma_at(x, y + 1));
            let left = i32::from(luma_at(x - 1, y));
            let right = i32::from(luma_at(x + 1, y));
            let lap = f64::from(4 * c - up - down - left - right);
            lap_sum += lap;
            lap_sum_sq += lap * lap;
            luma_sum += f64::from(c_u8);
            count += 1;
            x += step_x;
        }
        y += step_y;
        row_idx += 1;
    }

    if count == 0 {
        return ZERO_FRAME_QUALITY;
    }
    let n = count as f64;
    let mean_lap = lap_sum / n;
    let variance = (lap_sum_sq / n) - mean_lap * mean_lap;
    let sharpness = if variance.is_finite() {
        variance.max(0.0)
    } else {
        0.0
    };
    FrameQuality {
        sharpness,
        mean_luma: luma_sum / n,
    }
}

/// 使用标准 4-邻域离散拉普拉斯算子（`4*c - up - down - left - right`）计算灰度图像的清晰度方差。
///
/// 复用 [`frame_quality_luma`]；宽高小于 3 时返回 `0.0`。
pub fn laplacian_variance_luma(
    width: usize,
    height: usize,
    luma_at: impl Fn(usize, usize) -> u8,
) -> f64 {
    frame_quality_luma(width, height, luma_at).sharpness
}

/// 计算原始视频帧的清晰度与平均亮度质量指标（非法/截断/无法解码帧安全返回零值）。
pub fn frame_quality_score(frame: &RawFrame) -> FrameQuality {
    match &frame.format {
        RawPixelFormat::Bgra {
            data,
            stride,
            top_down,
        } => {
            let Ok((w, h)) = validate_dimensions(frame.width, frame.height) else {
                return ZERO_FRAME_QUALITY;
            };
            let Some(min_row) = w.checked_mul(4) else {
                return ZERO_FRAME_QUALITY;
            };
            if validate_packed_buffer(data.len(), w, h, *stride, min_row, "BGRA").is_err() {
                return ZERO_FRAME_QUALITY;
            }
            let stride = *stride;
            let top_down = *top_down;
            frame_quality_luma(w, h, |x, y| {
                let src_y = if top_down { y } else { h - 1 - y };
                let off = src_y * stride + x * 4;
                rgb_to_luma(data[off + 2], data[off + 1], data[off])
            })
        }
        RawPixelFormat::Rgba { data, stride } => {
            let Ok((w, h)) = validate_dimensions(frame.width, frame.height) else {
                return ZERO_FRAME_QUALITY;
            };
            let Some(min_row) = w.checked_mul(4) else {
                return ZERO_FRAME_QUALITY;
            };
            if validate_packed_buffer(data.len(), w, h, *stride, min_row, "RGBA").is_err() {
                return ZERO_FRAME_QUALITY;
            }
            let stride = *stride;
            frame_quality_luma(w, h, |x, y| {
                let off = y * stride + x * 4;
                rgb_to_luma(data[off], data[off + 1], data[off + 2])
            })
        }
        RawPixelFormat::Bgr24 {
            data,
            stride,
            top_down,
        } => {
            let Ok((w, h)) = validate_dimensions(frame.width, frame.height) else {
                return ZERO_FRAME_QUALITY;
            };
            let Some(min_row) = w.checked_mul(3) else {
                return ZERO_FRAME_QUALITY;
            };
            if validate_packed_buffer(data.len(), w, h, *stride, min_row, "BGR24").is_err() {
                return ZERO_FRAME_QUALITY;
            }
            let stride = *stride;
            let top_down = *top_down;
            frame_quality_luma(w, h, |x, y| {
                let src_y = if top_down { y } else { h - 1 - y };
                let off = src_y * stride + x * 3;
                rgb_to_luma(data[off + 2], data[off + 1], data[off])
            })
        }
        RawPixelFormat::Nv12 {
            y_plane,
            y_stride,
            uv_plane,
            uv_stride,
            ..
        } => {
            let Ok((w, h)) = validate_dimensions(frame.width, frame.height) else {
                return ZERO_FRAME_QUALITY;
            };
            if validate_packed_buffer(y_plane.len(), w, h, *y_stride, w, "NV12 Y 平面").is_err() {
                return ZERO_FRAME_QUALITY;
            }
            let uv_rows = h.div_ceil(2);
            let uv_pairs = w.div_ceil(2);
            let Some(min_uv_row) = uv_pairs.checked_mul(2) else {
                return ZERO_FRAME_QUALITY;
            };
            if validate_packed_buffer(
                uv_plane.len(),
                uv_pairs,
                uv_rows,
                *uv_stride,
                min_uv_row,
                "NV12 UV 平面",
            )
            .is_err()
            {
                return ZERO_FRAME_QUALITY;
            }
            let y_stride = *y_stride;
            frame_quality_luma(w, h, |x, y| y_plane[y * y_stride + x])
        }
        RawPixelFormat::Yuyv { data, stride, .. } => {
            let Ok((w, h)) = validate_dimensions(frame.width, frame.height) else {
                return ZERO_FRAME_QUALITY;
            };
            let pairs = w.div_ceil(2);
            let Some(min_row) = pairs.checked_mul(4) else {
                return ZERO_FRAME_QUALITY;
            };
            if validate_packed_buffer(data.len(), w, h, *stride, min_row, "YUYV").is_err() {
                return ZERO_FRAME_QUALITY;
            }
            let stride = *stride;
            frame_quality_luma(w, h, |x, y| data[y * stride + x * 2])
        }
        RawPixelFormat::Uyvy { data, stride, .. } => {
            let Ok((w, h)) = validate_dimensions(frame.width, frame.height) else {
                return ZERO_FRAME_QUALITY;
            };
            let pairs = w.div_ceil(2);
            let Some(min_row) = pairs.checked_mul(4) else {
                return ZERO_FRAME_QUALITY;
            };
            if validate_packed_buffer(data.len(), w, h, *stride, min_row, "UYVY").is_err() {
                return ZERO_FRAME_QUALITY;
            }
            let stride = *stride;
            frame_quality_luma(w, h, |x, y| data[y * stride + x * 2 + 1])
        }
        RawPixelFormat::Jpeg { data } => {
            if data.is_empty() {
                return ZERO_FRAME_QUALITY;
            }
            let Ok(decoded) = image::load_from_memory_with_format(data, ImageFormat::Jpeg) else {
                return ZERO_FRAME_QUALITY;
            };
            let luma = decoded.to_luma8();
            let (jw, jh) = luma.dimensions();
            let Ok((w, h)) = validate_dimensions(jw, jh) else {
                return ZERO_FRAME_QUALITY;
            };
            let raw = luma.as_raw();
            if raw.len() < w.saturating_mul(h) {
                return ZERO_FRAME_QUALITY;
            }
            frame_quality_luma(w, h, |x, y| raw[y * w + x])
        }
    }
}

/// 计算原始视频帧的清晰度得分（拉普拉斯方差，越大越清晰；非法/截断/无法解码帧安全返回 `0.0`）。
pub fn frame_sharpness_score(frame: &RawFrame) -> f64 {
    frame_quality_score(frame).sharpness
}

/// 从按时间先后采集的候选帧质量列表中选出最优帧的原始下标（供 USB 与局域网 MJPEG 共同复用）。
///
/// 1. 为空返回 `None`，长度为 1 返回 `Some(0)`；
/// 2. 曝光范围过滤：保留 `EXPOSURE_MIN_LUMA <= mean_luma <= EXPOSURE_MAX_LUMA` 的候选下标；
///    若全被淘汰则回退全部下标；
/// 3. 曝光漂移过滤：在剩余有序候选中从后往前检查相邻亮度相对差
///    `|l[i] - l[i-1]| / max(l[i-1], 1.0) > EXPOSURE_DRIFT_RATIO`，若命中则仅保留下标 `>= i`
///    的后续稳定帧参与清晰度比拼（始终至少保留最后一帧）；
/// 4. 在最终候选中选 `sharpness` 最大（有限值，严格 `>` 更新，同分保留先到帧）的原始下标。
pub fn select_best_frame_index(qualities: &[FrameQuality]) -> Option<usize> {
    if qualities.is_empty() {
        return None;
    }
    if qualities.len() == 1 {
        return Some(0);
    }

    let mut candidates: Vec<usize> = qualities
        .iter()
        .enumerate()
        .filter_map(|(idx, q)| {
            (EXPOSURE_MIN_LUMA <= q.mean_luma && q.mean_luma <= EXPOSURE_MAX_LUMA).then_some(idx)
        })
        .collect();
    if candidates.is_empty() {
        candidates.extend(0..qualities.len());
    }

    let mut stable_start = 0usize;
    for pos in (1..candidates.len()).rev() {
        let prev_luma = qualities[candidates[pos - 1]].mean_luma;
        let curr_luma = qualities[candidates[pos]].mean_luma;
        let drift_ratio = (curr_luma - prev_luma).abs() / prev_luma.max(1.0);
        if drift_ratio > EXPOSURE_DRIFT_RATIO {
            stable_start = pos;
            break;
        }
    }
    let final_candidates = &candidates[stable_start..];

    let mut best_idx = final_candidates[0];
    let mut best_sharpness = if qualities[best_idx].sharpness.is_finite() {
        qualities[best_idx].sharpness
    } else {
        f64::NEG_INFINITY
    };
    for &idx in &final_candidates[1..] {
        let score = qualities[idx].sharpness;
        if score.is_finite() && score > best_sharpness {
            best_idx = idx;
            best_sharpness = score;
        }
    }
    Some(best_idx)
}

/// 从连续采集的候选帧中挑出曝光稳定且清晰度最高的一帧。
///
/// - 为空返回 [`CameraError::CaptureFailed`]；
/// - 仅有 1 帧时直接返回，不额外计算质量；
/// - 多帧复用 [`frame_quality_score`] 与 [`select_best_frame_index`] 择优。
pub fn pick_sharpest_frame(mut frames: Vec<RawFrame>) -> Result<RawFrame, CameraError> {
    if frames.is_empty() {
        return Err(CameraError::CaptureFailed("未采集到可用视频帧".into()));
    }
    if frames.len() == 1 {
        return Ok(frames.swap_remove(0));
    }
    let qualities: Vec<FrameQuality> = frames.iter().map(frame_quality_score).collect();
    let best_idx = select_best_frame_index(&qualities).unwrap_or(0);
    Ok(frames.swap_remove(best_idx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DEFAULT_JPEG_QUALITY;

    fn assert_rgb_close(actual: [u8; 3], expected: [u8; 3], tolerance: u8) {
        for i in 0..3 {
            let diff = actual[i].abs_diff(expected[i]);
            assert!(
                diff <= tolerance,
                "channel {i} mismatch: actual={actual:?}, expected={expected:?}, diff={diff} > {tolerance}"
            );
        }
    }

    #[test]
    fn clamp_and_scale_dimensions_behave_as_expected() {
        assert_eq!(clamp_max_edge(0), DEFAULT_MAX_EDGE);
        assert_eq!(clamp_max_edge(50), MIN_MAX_EDGE);
        assert_eq!(clamp_max_edge(1280), 1280);
        assert_eq!(clamp_max_edge(99_999), MAX_MAX_EDGE);

        assert_eq!(scaled_dimensions(1920, 1080, 1280), (1280, 720));
        assert_eq!(scaled_dimensions(1080, 1920, 1280), (720, 1280));
        // 小于 max_edge 时保持原尺寸，不放大
        assert_eq!(scaled_dimensions(640, 480, 1280), (640, 480));
        assert_eq!(scaled_dimensions(800, 600, 100), (160, 120));
    }

    #[test]
    fn bgra_with_stride_padding_encodes_valid_jpeg() {
        let width = 16u32;
        let height = 16u32;
        // 含 8 字节行尾填充
        let stride = width as usize * 4 + 8;
        let mut data = vec![0xAAu8; stride * height as usize];
        // 纯橙红 RGB(240, 80, 20) -> BGRA(20, 80, 240, 255)
        for y in 0..height as usize {
            for x in 0..width as usize {
                let off = y * stride + x * 4;
                data[off] = 20;
                data[off + 1] = 80;
                data[off + 2] = 240;
                data[off + 3] = 255;
            }
        }
        let frame = RawFrame {
            width,
            height,
            format: RawPixelFormat::Bgra {
                data,
                stride,
                top_down: true,
            },
        };
        let encoded = encode_raw_frame(&frame, 1280, DEFAULT_JPEG_QUALITY).unwrap();
        assert_eq!(encoded.width, 16);
        assert_eq!(encoded.height, 16);
        assert!(encoded.jpeg_bytes.starts_with(&[0xFF, 0xD8, 0xFF]));

        let decoded = image::load_from_memory_with_format(&encoded.jpeg_bytes, ImageFormat::Jpeg)
            .unwrap()
            .to_rgb8();
        assert_rgb_close(decoded.get_pixel(8, 8).0, [240, 80, 20], 10);
    }

    #[test]
    fn bgra_bottom_up_flips_rows_correctly() {
        let width = 8u32;
        let height = 8u32;
        let stride = width as usize * 4;
        let mut data = vec![0u8; stride * height as usize];
        // 源缓冲区前 4 行（底部）填蓝色，后 4 行（顶部）填红色
        for y in 0..4 {
            for x in 0..width as usize {
                let off = y * stride + x * 4;
                data[off] = 250; // B
                data[off + 1] = 10; // G
                data[off + 2] = 10; // R
                data[off + 3] = 255;
            }
        }
        for y in 4..8 {
            for x in 0..width as usize {
                let off = y * stride + x * 4;
                data[off] = 10; // B
                data[off + 1] = 10; // G
                data[off + 2] = 250; // R
                data[off + 3] = 255;
            }
        }
        let rgb = bgra_to_rgb(&data, width, height, stride, false).unwrap();
        assert_eq!(rgb.get_pixel(0, 0).0, [250, 10, 10]); // 顶部应为红
        assert_eq!(rgb.get_pixel(0, 7).0, [10, 10, 250]); // 底部应为蓝
    }

    #[test]
    fn rgba_encodes_and_downscales_to_max_edge() {
        let width = 320u32;
        let height = 240u32;
        let stride = width as usize * 4 + 16;
        let mut data = vec![0u8; stride * height as usize];
        for y in 0..height as usize {
            for x in 0..width as usize {
                let off = y * stride + x * 4;
                data[off] = 30;
                data[off + 1] = 200;
                data[off + 2] = 90;
                data[off + 3] = 255;
            }
        }
        let frame = RawFrame {
            width,
            height,
            format: RawPixelFormat::Rgba { data, stride },
        };
        let encoded = encode_raw_frame(&frame, 160, DEFAULT_JPEG_QUALITY).unwrap();
        assert_eq!((encoded.width, encoded.height), (160, 120));
        let decoded = image::load_from_memory_with_format(&encoded.jpeg_bytes, ImageFormat::Jpeg)
            .unwrap()
            .to_rgb8();
        assert_eq!(decoded.dimensions(), (160, 120));
        assert_rgb_close(decoded.get_pixel(80, 60).0, [30, 200, 90], 10);
    }

    #[test]
    fn nv12_video_and_full_range_convert_cleanly() {
        let width = 16u32;
        let height = 16u32;
        let y_stride = 20usize;
        let uv_stride = 20usize;

        // video range 白色：Y=235, U=128, V=128
        let y_white = vec![235u8; y_stride * height as usize];
        let uv_neutral = vec![128u8; uv_stride * (height as usize / 2)];
        let rgb_white = nv12_to_rgb(
            &y_white,
            y_stride,
            &uv_neutral,
            uv_stride,
            width,
            height,
            false,
        )
        .unwrap();
        assert_rgb_close(rgb_white.get_pixel(4, 4).0, [255, 255, 255], 2);

        // video range 黑色：Y=16, U=128, V=128
        let y_black = vec![16u8; y_stride * height as usize];
        let rgb_black = nv12_to_rgb(
            &y_black,
            y_stride,
            &uv_neutral,
            uv_stride,
            width,
            height,
            false,
        )
        .unwrap();
        assert_rgb_close(rgb_black.get_pixel(4, 4).0, [0, 0, 0], 2);

        // full range 偏红：Y=76, U=85, V=255 -> 接近 RGB(255, 0, 0)
        let y_red = vec![76u8; y_stride * height as usize];
        let mut uv_red = vec![0u8; uv_stride * (height as usize / 2)];
        for row in 0..(height as usize / 2) {
            for pair in 0..(width as usize / 2) {
                uv_red[row * uv_stride + pair * 2] = 85;
                uv_red[row * uv_stride + pair * 2 + 1] = 255;
            }
        }
        let frame = RawFrame {
            width,
            height,
            format: RawPixelFormat::Nv12 {
                y_plane: y_red,
                y_stride,
                uv_plane: uv_red,
                uv_stride,
                full_range: true,
            },
        };
        let encoded = encode_raw_frame(&frame, 1280, DEFAULT_JPEG_QUALITY).unwrap();
        let decoded = image::load_from_memory_with_format(&encoded.jpeg_bytes, ImageFormat::Jpeg)
            .unwrap()
            .to_rgb8();
        assert_rgb_close(decoded.get_pixel(8, 8).0, [255, 0, 0], 12);
    }

    #[test]
    fn yuyv_and_uyvy_convert_cleanly() {
        let width = 16u32;
        let height = 8u32;
        let stride = width as usize * 2 + 4;

        // 绿色（video range 近似）：Y=145, U=54, V=34
        let mut yuyv = vec![0u8; stride * height as usize];
        let mut uyvy = vec![0u8; stride * height as usize];
        for y in 0..height as usize {
            for pair in 0..(width as usize / 2) {
                let off = y * stride + pair * 4;
                yuyv[off] = 145;
                yuyv[off + 1] = 54;
                yuyv[off + 2] = 145;
                yuyv[off + 3] = 34;

                uyvy[off] = 54;
                uyvy[off + 1] = 145;
                uyvy[off + 2] = 34;
                uyvy[off + 3] = 145;
            }
        }
        let rgb_yuyv = yuyv_to_rgb(&yuyv, width, height, stride, false).unwrap();
        let rgb_uyvy = uyvy_to_rgb(&uyvy, width, height, stride, false).unwrap();
        assert_eq!(rgb_yuyv.get_pixel(3, 3).0, rgb_uyvy.get_pixel(3, 3).0);
        // 绿色通道显著高于红蓝通道
        let px = rgb_yuyv.get_pixel(3, 3).0;
        assert!(
            px[1] > 230 && px[0] < 20 && px[2] < 20,
            "unexpected green pixel: {px:?}"
        );
    }

    #[test]
    fn truncated_and_zero_dimension_buffers_return_error_without_panicking() {
        assert!(matches!(
            bgra_to_rgb(&[0; 16], 0, 10, 40, true),
            Err(CameraError::CaptureFailed(_))
        ));
        assert!(matches!(
            bgra_to_rgb(&[0; 16], 10, 10, 40, true),
            Err(CameraError::CaptureFailed(_))
        ));
        assert!(matches!(
            nv12_to_rgb(&[0; 8], 4, &[0; 2], 4, 4, 4, false),
            Err(CameraError::CaptureFailed(_))
        ));
        assert!(matches!(
            yuyv_to_rgb(&[0; 4], 4, 2, 8, false),
            Err(CameraError::CaptureFailed(_))
        ));
    }

    #[test]
    fn bgr24_mjpeg_and_odd_dimensions_encode_cleanly() {
        // BGR24 bottom-up
        let w = 8u32;
        let h = 4u32;
        let stride = w as usize * 3;
        let mut bgr = vec![0u8; stride * h as usize];
        for x in 0..w as usize {
            // 底部行（src_y=0）为蓝色，顶部行（src_y=3）为红色
            bgr[x * 3] = 240;
            bgr[3 * stride + x * 3 + 2] = 240;
        }
        let rgb = bgr24_to_rgb(&bgr, w, h, stride, false).unwrap();
        assert_eq!(rgb.get_pixel(0, 0).0, [240, 0, 0]);
        assert_eq!(rgb.get_pixel(0, 3).0, [0, 0, 240]);

        // MJPEG 帧二次解码并按 max_edge 缩放
        let src_img = RgbImage::from_pixel(320, 200, image::Rgb([100, 150, 200]));
        let seed_jpeg = encode_rgb_to_jpeg(src_img, 4096, DEFAULT_JPEG_QUALITY)
            .unwrap()
            .jpeg_bytes;
        let reencoded = encode_raw_frame(
            &RawFrame {
                width: 320,
                height: 200,
                format: RawPixelFormat::Jpeg { data: seed_jpeg },
            },
            160,
            DEFAULT_JPEG_QUALITY,
        )
        .unwrap();
        assert_eq!((reencoded.width, reencoded.height), (160, 100));

        // 奇数宽高 NV12 / YUYV 不越界不 panic
        let odd_w = 15u32;
        let odd_h = 9u32;
        let y_odd = vec![128u8; odd_w as usize * odd_h as usize];
        let uv_odd = vec![128u8; (odd_w as usize).div_ceil(2) * 2 * (odd_h as usize).div_ceil(2)];
        let rgb_nv12 = nv12_to_rgb(
            &y_odd,
            odd_w as usize,
            &uv_odd,
            (odd_w as usize).div_ceil(2) * 2,
            odd_w,
            odd_h,
            true,
        )
        .unwrap();
        assert_eq!(rgb_nv12.dimensions(), (15, 9));

        let yuyv_stride = (odd_w as usize).div_ceil(2) * 4;
        let yuyv_odd = vec![128u8; yuyv_stride * odd_h as usize];
        let rgb_yuyv = yuyv_to_rgb(&yuyv_odd, odd_w, odd_h, yuyv_stride, true).unwrap();
        assert_eq!(rgb_yuyv.dimensions(), (15, 9));
    }

    #[test]
    fn nv12_y_plane_rows_handles_unpadded_and_16_aligned_surfaces() {
        // 标准无垂直填充 1920x1080
        assert_eq!(
            compute_nv12_y_plane_rows(1080, 1920, Some(1920 * 1080 * 3 / 2)),
            1080
        );
        // DXVA / 硬件 MFT 常见的 16 像素高度对齐 1920x1080 -> 1088 行
        assert_eq!(
            compute_nv12_y_plane_rows(1080, 1920, Some(1920 * 1088 * 3 / 2)),
            1088
        );
        // 无总长信息或含非整倍尾部字节时安全回退 visible_height
        assert_eq!(compute_nv12_y_plane_rows(1080, 1920, None), 1080);
        assert_eq!(
            compute_nv12_y_plane_rows(1080, 1920, Some(1920 * 1080 * 3 / 2 + 123)),
            1080
        );
    }

    fn make_sharp_luma(w: usize, h: usize, block: usize) -> Vec<u8> {
        let mut out = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                out[y * w + x] = if ((x / block) + (y / block)).is_multiple_of(2) {
                    240
                } else {
                    16
                };
            }
        }
        out
    }

    fn box_blur_luma(src: &[u8], w: usize, h: usize, radius: usize) -> Vec<u8> {
        let mut out = vec![0u8; w * h];
        for y in 0..h {
            let y0 = y.saturating_sub(radius);
            let y1 = (y + radius).min(h - 1);
            for x in 0..w {
                let x0 = x.saturating_sub(radius);
                let x1 = (x + radius).min(w - 1);
                let mut sum = 0u32;
                let mut count = 0u32;
                for yy in y0..=y1 {
                    for xx in x0..=x1 {
                        sum += u32::from(src[yy * w + xx]);
                        count += 1;
                    }
                }
                out[y * w + x] = (sum / count) as u8;
            }
        }
        out
    }

    fn luma_to_bgra_frame(luma: &[u8], w: u32, h: u32, stride: usize, top_down: bool) -> RawFrame {
        let wu = w as usize;
        let hu = h as usize;
        let mut data = vec![0x55u8; stride * hu];
        for y in 0..hu {
            let dst_y = if top_down { y } else { hu - 1 - y };
            for x in 0..wu {
                let v = luma[y * wu + x];
                let off = dst_y * stride + x * 4;
                data[off] = v;
                data[off + 1] = v;
                data[off + 2] = v;
                data[off + 3] = 255;
            }
        }
        RawFrame {
            width: w,
            height: h,
            format: RawPixelFormat::Bgra {
                data,
                stride,
                top_down,
            },
        }
    }

    fn luma_to_nv12_frame(luma: &[u8], w: u32, h: u32, y_stride: usize) -> RawFrame {
        let wu = w as usize;
        let hu = h as usize;
        let mut y_plane = vec![0u8; y_stride * hu];
        for y in 0..hu {
            y_plane[y * y_stride..y * y_stride + wu].copy_from_slice(&luma[y * wu..(y + 1) * wu]);
        }
        let uv_stride = wu.div_ceil(2) * 2 + 4;
        let uv_plane = vec![128u8; uv_stride * hu.div_ceil(2)];
        RawFrame {
            width: w,
            height: h,
            format: RawPixelFormat::Nv12 {
                y_plane,
                y_stride,
                uv_plane,
                uv_stride,
                full_range: true,
            },
        }
    }

    fn luma_to_yuyv_frame(luma: &[u8], w: u32, h: u32, stride: usize) -> RawFrame {
        let wu = w as usize;
        let hu = h as usize;
        let pairs = wu.div_ceil(2);
        let mut data = vec![0u8; stride * hu];
        for y in 0..hu {
            for p in 0..pairs {
                let x0 = p * 2;
                let y0 = luma[y * wu + x0];
                let y1 = if x0 + 1 < wu {
                    luma[y * wu + x0 + 1]
                } else {
                    y0
                };
                let off = y * stride + p * 4;
                data[off] = y0;
                data[off + 1] = 128;
                data[off + 2] = y1;
                data[off + 3] = 128;
            }
        }
        RawFrame {
            width: w,
            height: h,
            format: RawPixelFormat::Yuyv {
                data,
                stride,
                full_range: true,
            },
        }
    }

    fn luma_to_uyvy_frame(luma: &[u8], w: u32, h: u32, stride: usize) -> RawFrame {
        let wu = w as usize;
        let hu = h as usize;
        let pairs = wu.div_ceil(2);
        let mut data = vec![0u8; stride * hu];
        for y in 0..hu {
            for p in 0..pairs {
                let x0 = p * 2;
                let y0 = luma[y * wu + x0];
                let y1 = if x0 + 1 < wu {
                    luma[y * wu + x0 + 1]
                } else {
                    y0
                };
                let off = y * stride + p * 4;
                data[off] = 128;
                data[off + 1] = y0;
                data[off + 2] = 128;
                data[off + 3] = y1;
            }
        }
        RawFrame {
            width: w,
            height: h,
            format: RawPixelFormat::Uyvy {
                data,
                stride,
                full_range: true,
            },
        }
    }

    fn luma_to_jpeg_frame(luma: &[u8], w: u32, h: u32) -> RawFrame {
        let mut rgb = Vec::with_capacity(luma.len() * 3);
        for &v in luma {
            rgb.extend_from_slice(&[v, v, v]);
        }
        let img = RgbImage::from_raw(w, h, rgb).unwrap();
        let encoded = encode_rgb_to_jpeg(img, 4096, 92).unwrap();
        RawFrame {
            width: w,
            height: h,
            format: RawPixelFormat::Jpeg {
                data: encoded.jpeg_bytes,
            },
        }
    }

    #[test]
    fn laplacian_variance_handles_small_uniform_and_large_strided_frames() {
        // 宽高 < 3 返回 0.0
        assert_eq!(laplacian_variance_luma(0, 0, |_, _| 128), 0.0);
        assert_eq!(laplacian_variance_luma(2, 10, |_, _| 128), 0.0);
        assert_eq!(laplacian_variance_luma(10, 2, |_, _| 128), 0.0);

        // 纯色与平滑渐变方差接近 0
        assert_eq!(laplacian_variance_luma(64, 64, |_, _| 120), 0.0);
        let grad = laplacian_variance_luma(64, 64, |x, y| ((x + y) % 256) as u8);
        assert!(
            grad < 1e-6,
            "linear gradient should have ~0 variance: {grad}"
        );

        // 超大帧（1920x1080）走步长抽样：1px 棋盘与孤立竖直边缘均不漏检
        let sharp_1080p =
            laplacian_variance_luma(1920, 1080, |x, y| if (x + y) % 2 == 0 { 240 } else { 16 });
        let smooth_1080p = laplacian_variance_luma(1920, 1080, |x, _| ((x * 255) / 1920) as u8);
        assert!(
            sharp_1080p > 100_000.0 && sharp_1080p > smooth_1080p * 1000.0,
            "1080p sharp ({sharp_1080p}) should vastly exceed smooth ({smooth_1080p})"
        );

        let single_edge =
            laplacian_variance_luma(1920, 1080, |x, _| if x < 963 { 20 } else { 235 });
        assert!(
            single_edge > 10.0,
            "row-rotated sampling should detect single sharp vertical edge: {single_edge}"
        );
    }

    #[test]
    fn frame_sharpness_score_ranks_sharp_above_blurred_across_formats() {
        let w = 64u32;
        let h = 48u32;
        let sharp = make_sharp_luma(w as usize, h as usize, 4);
        let blurred = box_blur_luma(&sharp, w as usize, h as usize, 3);

        // BGRA（含行填充，正向与 Windows 自底向上负步长语义应得分一致）
        let bgra_stride = w as usize * 4 + 12;
        let bgra_sharp = luma_to_bgra_frame(&sharp, w, h, bgra_stride, true);
        let bgra_sharp_bottom_up = luma_to_bgra_frame(&sharp, w, h, bgra_stride, false);
        let bgra_blur = luma_to_bgra_frame(&blurred, w, h, bgra_stride, true);
        let s_bgra = frame_sharpness_score(&bgra_sharp);
        let s_bgra_bu = frame_sharpness_score(&bgra_sharp_bottom_up);
        let b_bgra = frame_sharpness_score(&bgra_blur);
        assert!(
            s_bgra > b_bgra * 10.0,
            "BGRA sharp ({s_bgra}) should be far higher than blurred ({b_bgra})"
        );
        assert!(
            (s_bgra - s_bgra_bu).abs() < 1e-6,
            "top_down vs bottom_up BGRA sharpness should match: {s_bgra} vs {s_bgra_bu}"
        );

        // RGBA 与 BGR24（含 bottom-up）
        let rgba_sharp = RawFrame {
            width: w,
            height: h,
            format: RawPixelFormat::Rgba {
                data: sharp.iter().flat_map(|&v| [v, v, v, 255]).collect(),
                stride: w as usize * 4,
            },
        };
        let bgr24_sharp = RawFrame {
            width: w,
            height: h,
            format: RawPixelFormat::Bgr24 {
                data: sharp.iter().flat_map(|&v| [v, v, v]).collect(),
                stride: w as usize * 3,
                top_down: false,
            },
        };
        assert!((frame_sharpness_score(&rgba_sharp) - s_bgra).abs() < 1e-6);
        assert!((frame_sharpness_score(&bgr24_sharp) - s_bgra).abs() < 1e-6);

        // NV12（直读 Y 平面，零色彩转换）
        let nv12_sharp = luma_to_nv12_frame(&sharp, w, h, w as usize + 8);
        let nv12_blur = luma_to_nv12_frame(&blurred, w, h, w as usize + 8);
        let s_nv12 = frame_sharpness_score(&nv12_sharp);
        let b_nv12 = frame_sharpness_score(&nv12_blur);
        assert!(
            s_nv12 > b_nv12 * 10.0,
            "NV12 sharp ({s_nv12}) should be far higher than blurred ({b_nv12})"
        );
        assert!((s_nv12 - s_bgra).abs() < 1e-6);

        // YUYV 与 UYVY（直读 Y 字节）
        let yuyv_stride = (w as usize).div_ceil(2) * 4 + 8;
        let yuyv_sharp = luma_to_yuyv_frame(&sharp, w, h, yuyv_stride);
        let yuyv_blur = luma_to_yuyv_frame(&blurred, w, h, yuyv_stride);
        let uyvy_sharp = luma_to_uyvy_frame(&sharp, w, h, yuyv_stride);
        let s_yuyv = frame_sharpness_score(&yuyv_sharp);
        let b_yuyv = frame_sharpness_score(&yuyv_blur);
        assert!(
            s_yuyv > b_yuyv * 10.0,
            "YUYV sharp ({s_yuyv}) should be far higher than blurred ({b_yuyv})"
        );
        assert!((frame_sharpness_score(&uyvy_sharp) - s_yuyv).abs() < 1e-6);

        // JPEG（解码转灰度后评分）
        let jpeg_sharp = luma_to_jpeg_frame(&sharp, w, h);
        let jpeg_blur = luma_to_jpeg_frame(&blurred, w, h);
        let s_jpeg = frame_sharpness_score(&jpeg_sharp);
        let b_jpeg = frame_sharpness_score(&jpeg_blur);
        assert!(
            s_jpeg > b_jpeg * 5.0,
            "JPEG sharp ({s_jpeg}) should be significantly higher than blurred ({b_jpeg})"
        );
    }

    #[test]
    fn frame_sharpness_score_returns_zero_safely_on_truncated_or_invalid_frames() {
        let bad_frames = [
            // BGRA 缓冲区截断（含 bottom-up）
            RawFrame {
                width: 64,
                height: 48,
                format: RawPixelFormat::Bgra {
                    data: vec![0u8; 32],
                    stride: 256,
                    top_down: false,
                },
            },
            // BGRA 步长小于行宽
            RawFrame {
                width: 64,
                height: 48,
                format: RawPixelFormat::Bgra {
                    data: vec![0u8; 64 * 48 * 4],
                    stride: 16,
                    top_down: true,
                },
            },
            // 0 宽高
            RawFrame {
                width: 0,
                height: 48,
                format: RawPixelFormat::Rgba {
                    data: vec![],
                    stride: 0,
                },
            },
            // BGR24 截断
            RawFrame {
                width: 32,
                height: 32,
                format: RawPixelFormat::Bgr24 {
                    data: vec![0u8; 10],
                    stride: 96,
                    top_down: false,
                },
            },
            // NV12 Y 平面截断
            RawFrame {
                width: 32,
                height: 32,
                format: RawPixelFormat::Nv12 {
                    y_plane: vec![0u8; 16],
                    y_stride: 32,
                    uv_plane: vec![128u8; 32 * 16],
                    uv_stride: 32,
                    full_range: false,
                },
            },
            // YUYV 截断
            RawFrame {
                width: 32,
                height: 32,
                format: RawPixelFormat::Yuyv {
                    data: vec![0u8; 8],
                    stride: 64,
                    full_range: false,
                },
            },
            // UYVY 步长不足
            RawFrame {
                width: 32,
                height: 32,
                format: RawPixelFormat::Uyvy {
                    data: vec![0u8; 32 * 64],
                    stride: 16,
                    full_range: false,
                },
            },
            // 非法 JPEG 字节
            RawFrame {
                width: 32,
                height: 32,
                format: RawPixelFormat::Jpeg {
                    data: b"not-a-valid-jpeg".to_vec(),
                },
            },
            // 空 JPEG
            RawFrame {
                width: 32,
                height: 32,
                format: RawPixelFormat::Jpeg { data: Vec::new() },
            },
        ];

        for (idx, frame) in bad_frames.iter().enumerate() {
            assert_eq!(
                frame_sharpness_score(frame),
                0.0,
                "invalid/truncated frame #{idx} must safely return 0.0"
            );
        }
    }

    #[test]
    fn pick_sharpest_frame_selects_best_handles_single_and_rejects_empty() {
        assert_eq!(BURST_FRAME_COUNT, 3);
        assert!(matches!(
            pick_sharpest_frame(Vec::new()),
            Err(CameraError::CaptureFailed(_))
        ));

        // 单帧直接返回（即使未做有效像素校验也不额外触发锐度计算或失败）
        let solo = RawFrame {
            width: 16,
            height: 16,
            format: RawPixelFormat::Jpeg {
                data: vec![1, 2, 3],
            },
        };
        let picked_solo = pick_sharpest_frame(vec![solo]).unwrap();
        assert_eq!((picked_solo.width, picked_solo.height), (16, 16));

        // [模糊, 最清晰, 较模糊] -> 准确挑出第 2 帧（用不同宽度 64/66/68 区分来源）
        let sharp_luma = make_sharp_luma(66, 48, 4);
        let heavily_blurred = box_blur_luma(&make_sharp_luma(64, 48, 4), 64, 48, 4);
        let mildly_blurred = box_blur_luma(&make_sharp_luma(68, 48, 4), 68, 48, 2);

        let frame_blur = luma_to_nv12_frame(&heavily_blurred, 64, 48, 64);
        let frame_sharp = luma_to_nv12_frame(&sharp_luma, 66, 48, 66);
        let frame_mild = luma_to_nv12_frame(&mildly_blurred, 68, 48, 68);

        assert!(frame_sharpness_score(&frame_sharp) > frame_sharpness_score(&frame_mild));
        assert!(frame_sharpness_score(&frame_mild) > frame_sharpness_score(&frame_blur));

        let best = pick_sharpest_frame(vec![frame_blur, frame_sharp, frame_mild]).unwrap();
        assert_eq!(
            best.width, 66,
            "should pick the 2nd (sharpest) frame out of [blurred, sharpest, mild]"
        );

        // 同分时严格 `>` 更新，稳定保留最先到达的帧
        let tie_a = luma_to_bgra_frame(&sharp_luma, 66, 48, 66 * 4, true);
        let tie_b = luma_to_bgra_frame(&sharp_luma, 66, 48, 66 * 4 + 16, true);
        let picked_tie = pick_sharpest_frame(vec![tie_a, tie_b]).unwrap();
        match picked_tie.format {
            RawPixelFormat::Bgra { stride, .. } => assert_eq!(stride, 66 * 4),
            other => panic!("unexpected format: {other:?}"),
        }
    }

    #[test]
    fn frame_quality_luma_handles_empty_tiny_and_normal_frames() {
        assert_eq!(frame_quality_luma(0, 0, |_, _| 128), ZERO_FRAME_QUALITY);
        assert_eq!(frame_quality_luma(0, 10, |_, _| 128), ZERO_FRAME_QUALITY);
        assert_eq!(frame_quality_luma(10, 0, |_, _| 128), ZERO_FRAME_QUALITY);

        // 宽高 < 3 但 >= 1：sharpness 为 0，仍准确计算平均亮度
        let tiny = frame_quality_luma(2, 10, |x, _| if x == 0 { 60 } else { 140 });
        assert_eq!(tiny.sharpness, 0.0);
        assert!((tiny.mean_luma - 100.0).abs() < 1e-6);

        // 正常尺寸一次遍历同时得清晰度与平均亮度
        let normal = frame_quality_luma(64, 48, |x, y| if (x + y) % 2 == 0 { 200 } else { 40 });
        assert!(normal.sharpness > 100_000.0);
        assert!((normal.mean_luma - 120.0).abs() < 1e-6);
    }

    #[test]
    fn select_best_frame_index_filters_extreme_exposure_and_ae_drift() {
        assert_eq!(select_best_frame_index(&[]), None);
        assert_eq!(
            select_best_frame_index(&[FrameQuality {
                sharpness: 0.0,
                mean_luma: 5.0
            }]),
            Some(0)
        );

        // ① 极暗（<20）与死白（>235）即使带噪点/高锐度也被剔除
        let with_extremes = [
            FrameQuality {
                sharpness: 8000.0,
                mean_luma: 12.0,
            },
            FrameQuality {
                sharpness: 200.0,
                mean_luma: 120.0,
            },
            FrameQuality {
                sharpness: 9500.0,
                mean_luma: 246.0,
            },
        ];
        assert_eq!(select_best_frame_index(&with_extremes), Some(1));

        // 全部极暗或全部死白时回退全量候选并正常返回最清晰帧
        let all_dark = [
            FrameQuality {
                sharpness: 30.0,
                mean_luma: 8.0,
            },
            FrameQuality {
                sharpness: 150.0,
                mean_luma: 8.0,
            },
            FrameQuality {
                sharpness: 70.0,
                mean_luma: 8.0,
            },
        ];
        assert_eq!(select_best_frame_index(&all_dark), Some(1));

        let all_blown = [
            FrameQuality {
                sharpness: 40.0,
                mean_luma: 248.0,
            },
            FrameQuality {
                sharpness: 10.0,
                mean_luma: 248.0,
            },
            FrameQuality {
                sharpness: 90.0,
                mean_luma: 248.0,
            },
        ];
        assert_eq!(select_best_frame_index(&all_blown), Some(2));

        // ② 曝光渐亮过渡 [luma=60 尖锐, 80, 100]（相对差 >6%）：选中后期收敛帧 100
        let ae_ramping = [
            FrameQuality {
                sharpness: 5000.0,
                mean_luma: 60.0,
            },
            FrameQuality {
                sharpness: 800.0,
                mean_luma: 80.0,
            },
            FrameQuality {
                sharpness: 300.0,
                mean_luma: 100.0,
            },
        ];
        assert_eq!(select_best_frame_index(&ae_ramping), Some(2));

        // 前段跳变、后段稳定 [60 尖锐, 100 较清晰, 102 略糊]：淘汰 60，在 [100, 102] 中选更清晰的 100
        let ae_settled_late = [
            FrameQuality {
                sharpness: 5000.0,
                mean_luma: 60.0,
            },
            FrameQuality {
                sharpness: 600.0,
                mean_luma: 100.0,
            },
            FrameQuality {
                sharpness: 250.0,
                mean_luma: 102.0,
            },
        ];
        assert_eq!(select_best_frame_index(&ae_settled_late), Some(1));

        // ③ 稳态下 [100 糊, 101 清晰, 100 糊]：精准挑出第 2 帧（101）
        let steady = [
            FrameQuality {
                sharpness: 40.0,
                mean_luma: 100.0,
            },
            FrameQuality {
                sharpness: 900.0,
                mean_luma: 101.0,
            },
            FrameQuality {
                sharpness: 60.0,
                mean_luma: 100.0,
            },
        ];
        assert_eq!(select_best_frame_index(&steady), Some(1));
    }

    #[test]
    fn pick_sharpest_frame_end_to_end_rejects_noisy_dark_and_blown_out_frames() {
        let h = 48u32;
        let hu = h as usize;
        // 极暗高噪点帧（宽 64）：像素在 0 / 18 间交替，平均亮度 9 < 20，但拉普拉斯方差高于柔和正常帧
        let dark_noisy: Vec<u8> = (0..(64 * hu))
            .map(|i| {
                let x = i % 64;
                let y = i / 64;
                if (x + y) % 2 == 0 { 18 } else { 0 }
            })
            .collect();
        // 正常曝光清晰度适中帧（宽 66）：像素在 110 / 140 间 4px 棋盘，平均亮度 125
        let normal_luma: Vec<u8> = (0..(66 * hu))
            .map(|i| {
                let x = i % 66;
                let y = i / 66;
                if ((x / 4) + (y / 4)).is_multiple_of(2) {
                    140
                } else {
                    110
                }
            })
            .collect();
        // 死白过曝帧（宽 68）：像素在 236 / 255 间交替，平均亮度 ~245.5 > 235
        let blown_noisy: Vec<u8> = (0..(68 * hu))
            .map(|i| {
                let x = i % 68;
                let y = i / 68;
                if (x + y) % 2 == 0 { 255 } else { 236 }
            })
            .collect();

        let f_dark = luma_to_nv12_frame(&dark_noisy, 64, h, 64);
        let f_normal = luma_to_nv12_frame(&normal_luma, 66, h, 66);
        let f_blown = luma_to_nv12_frame(&blown_noisy, 68, h, 68);

        let q_dark = frame_quality_score(&f_dark);
        let q_normal = frame_quality_score(&f_normal);
        let q_blown = frame_quality_score(&f_blown);
        assert!(q_dark.mean_luma < EXPOSURE_MIN_LUMA);
        assert!(q_blown.mean_luma > EXPOSURE_MAX_LUMA);
        assert!(q_dark.sharpness > q_normal.sharpness);
        assert!(q_blown.sharpness > q_normal.sharpness);

        let picked = pick_sharpest_frame(vec![f_dark, f_normal, f_blown]).unwrap();
        assert_eq!(
            picked.width, 66,
            "should reject dark-noisy and blown-out frames in favor of properly exposed frame"
        );
    }
}
