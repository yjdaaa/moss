//! 原始像素帧（BGRA / RGBA / BGR24 / NV12 / YUYV / UYVY / MJPEG）转 RGB、按 `max_edge` 等比缩放并编码 JPEG。

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ImageFormat, RgbImage};

use crate::{CameraError, CapturedFrame, DEFAULT_MAX_EDGE, MAX_MAX_EDGE, MIN_MAX_EDGE};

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
}
