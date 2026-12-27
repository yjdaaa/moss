use std::io::Cursor;

use image::ImageReader;
use image::Limits;
use moss_local_camera::encode::{frame_quality_luma, select_best_frame_index};

use crate::VoiceCameraFrame;

use super::{
    FrameQuality, MAX_FRAME_PIXELS, MAX_FRAME_SIDE_PX, MAX_JPEG_FRAME_BYTES, MultipartError,
    ParsedFrame, ValidatedJpegFrame,
};

const MAX_DECODE_ALLOC_BYTES: u64 = 32 * 1024 * 1024;

fn jpeg_decode_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_FRAME_SIDE_PX);
    limits.max_image_height = Some(MAX_FRAME_SIDE_PX);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    limits
}

/// 校验单帧 JPEG 的体积、SOI/EOI 与头部分辨率/像素安全上限（区分致命超限与偶发传输损坏）。
pub(crate) fn validate_jpeg_header(bytes: Vec<u8>) -> Result<ParsedFrame, MultipartError> {
    if bytes.len() > MAX_JPEG_FRAME_BYTES {
        return Err(MultipartError::FrameTooLarge);
    }
    if bytes.len() < 4
        || bytes[0] != 0xFF
        || bytes[1] != 0xD8
        || bytes[bytes.len() - 2] != 0xFF
        || bytes[bytes.len() - 1] != 0xD9
    {
        return Ok(ParsedFrame::CorruptJpeg("单帧数据不是完整的 JPEG 图片"));
    }

    let limits = jpeg_decode_limits();
    let mut reader = ImageReader::with_format(Cursor::new(&bytes), image::ImageFormat::Jpeg);
    reader.limits(limits);
    let (width, height) = match reader.into_dimensions() {
        Ok(dims) => dims,
        Err(image::ImageError::Limits(_)) => {
            return Err(MultipartError::InvalidStream(
                "视频帧分辨率超出安全上限（长边 ≤ 4096 且像素 ≤ 400 万）",
            ));
        }
        Err(_) => {
            return Ok(ParsedFrame::CorruptJpeg("JPEG 图片头损坏或尺寸异常"));
        }
    };
    if width == 0
        || height == 0
        || width > MAX_FRAME_SIDE_PX
        || height > MAX_FRAME_SIDE_PX
        || (u64::from(width) * u64::from(height)) > MAX_FRAME_PIXELS
    {
        return Err(MultipartError::InvalidStream(
            "视频帧分辨率超出安全上限（长边 ≤ 4096 且像素 ≤ 400 万）",
        ));
    }

    Ok(ParsedFrame::HeaderValid(ValidatedJpegFrame {
        bytes,
        #[cfg(test)]
        width,
        #[cfg(test)]
        height,
    }))
}

/// 完整解码校验 JPEG 像素内容（用于首帧与所有真正发布下发给客户端的帧）。
pub fn verify_jpeg_full_decode(bytes: &[u8]) -> Result<(), &'static str> {
    let mut decoder = ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Jpeg);
    decoder.limits(jpeg_decode_limits());
    decoder
        .decode()
        .map(|_| ())
        .map_err(|_| "JPEG 图片内容损坏，无法解码")
}

/// 单次完整解码校验 JPEG 像素内容，并同步由第 0 层 `moss_local_camera::encode::frame_quality_luma`
/// 计算 1px 4-邻域拉普拉斯锐度与平均亮度（严守 `MAX_JPEG_FRAME_BYTES` / `MAX_FRAME_SIDE_PX` /
/// `MAX_FRAME_PIXELS` / `MAX_DECODE_ALLOC_BYTES` 门禁，消除重复解码）。
pub fn decode_verify_jpeg_with_quality(
    bytes: &[u8],
) -> Result<(u32, u32, FrameQuality), &'static str> {
    if bytes.len() > MAX_JPEG_FRAME_BYTES {
        return Err("摄像头单帧超过 2 MiB 上限");
    }
    let mut dim_reader = ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Jpeg);
    dim_reader.limits(jpeg_decode_limits());
    let (hdr_w, hdr_h) = dim_reader
        .into_dimensions()
        .map_err(|_| "JPEG 图片头损坏或尺寸异常")?;
    if hdr_w == 0
        || hdr_h == 0
        || hdr_w > MAX_FRAME_SIDE_PX
        || hdr_h > MAX_FRAME_SIDE_PX
        || (u64::from(hdr_w) * u64::from(hdr_h)) > MAX_FRAME_PIXELS
    {
        return Err("视频帧分辨率超出安全上限");
    }

    let mut decoder = ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Jpeg);
    decoder.limits(jpeg_decode_limits());
    let decoded = decoder
        .decode()
        .map_err(|_| "JPEG 图片内容损坏，无法解码")?;
    let gray = decoded.into_luma8();
    let (width, height) = gray.dimensions();
    if width == 0
        || height == 0
        || width > MAX_FRAME_SIDE_PX
        || height > MAX_FRAME_SIDE_PX
        || (u64::from(width) * u64::from(height)) > MAX_FRAME_PIXELS
    {
        return Err("视频帧分辨率超出安全上限");
    }

    let w = width as usize;
    let h = height as usize;
    let raw = gray.as_raw();
    let quality = frame_quality_luma(w, h, |x, y| raw[y * w + x]);
    Ok((width, height, quality))
}

/// 复用第 0 层 `select_best_frame_index`（极暗/死白剔除 + 曝光漂移选稳定帧 + 1px 邻域拉普拉斯择优）
/// 选出最优帧，单帧直接返回零额外计算，保持零重编码直通原 `jpeg_bytes`。
pub(crate) fn pick_sharpest_jpeg_with_quality(
    mut candidates: Vec<(VoiceCameraFrame, FrameQuality)>,
) -> Option<VoiceCameraFrame> {
    if candidates.is_empty() {
        return None;
    }
    if candidates.len() == 1 {
        return candidates.pop().map(|(frame, _)| frame);
    }
    let qualities: Vec<FrameQuality> = candidates.iter().map(|(_, q)| *q).collect();
    let best_idx = select_best_frame_index(&qualities)?;
    if best_idx < candidates.len() {
        Some(candidates.swap_remove(best_idx).0)
    } else {
        candidates.into_iter().next().map(|(frame, _)| frame)
    }
}

fn jpeg_frame_quality(bytes: &[u8]) -> FrameQuality {
    decode_verify_jpeg_with_quality(bytes)
        .map(|(_, _, q)| q)
        .unwrap_or(FrameQuality {
            sharpness: 0.0,
            mean_luma: 0.0,
        })
}

/// 从已校验 JPEG 候选帧列表中挑出综合曝光与锐度最优的一帧（单帧零解码直接返回；零重编码）。
pub(crate) fn pick_sharpest_jpeg(frames: Vec<VoiceCameraFrame>) -> Option<VoiceCameraFrame> {
    let mut iter = frames.into_iter();
    let first = iter.next()?;
    if iter.len() == 0 {
        return Some(first);
    }
    let mut candidates = Vec::with_capacity(iter.len() + 1);
    let q0 = jpeg_frame_quality(&first.jpeg_bytes);
    candidates.push((first, q0));
    for frame in iter {
        let q = jpeg_frame_quality(&frame.jpeg_bytes);
        candidates.push((frame, q));
    }
    pick_sharpest_jpeg_with_quality(candidates)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, Luma, Rgb, RgbImage};

    fn encode_gray_jpeg(img: &GrayImage) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
        out.into_inner()
    }

    fn make_checkerboard_gray(width: u32, height: u32, block: u32) -> GrayImage {
        GrayImage::from_fn(width, height, |x, y| {
            let v = if ((x / block) + (y / block)).is_multiple_of(2) {
                240
            } else {
                16
            };
            Luma([v])
        })
    }

    fn box_blur_gray(src: &GrayImage, radius: i32) -> GrayImage {
        let (w, h) = src.dimensions();
        GrayImage::from_fn(w, h, |x, y| {
            let mut acc = 0u32;
            let mut cnt = 0u32;
            for dy in -radius..=radius {
                let ny = (y as i32 + dy).clamp(0, h as i32 - 1) as u32;
                for dx in -radius..=radius {
                    let nx = (x as i32 + dx).clamp(0, w as i32 - 1) as u32;
                    acc += u32::from(src.get_pixel(nx, ny).0[0]);
                    cnt += 1;
                }
            }
            Luma([(acc / cnt) as u8])
        })
    }

    #[test]
    fn decode_verify_jpeg_with_quality_handles_1280_even_grid_and_rejects_bad_inputs() {
        let sharp_img = make_checkerboard_gray(96, 72, 8);
        let medium_img = box_blur_gray(&sharp_img, 2);
        let blurry_img = box_blur_gray(&sharp_img, 6);
        let solid_img = GrayImage::from_pixel(96, 72, Luma([128]));

        let (w, h, q_sharp) =
            decode_verify_jpeg_with_quality(&encode_gray_jpeg(&sharp_img)).unwrap();
        assert_eq!((w, h), (96, 72));
        let (_, _, q_medium) =
            decode_verify_jpeg_with_quality(&encode_gray_jpeg(&medium_img)).unwrap();
        let (_, _, q_blurry) =
            decode_verify_jpeg_with_quality(&encode_gray_jpeg(&blurry_img)).unwrap();
        let (_, _, q_solid) =
            decode_verify_jpeg_with_quality(&encode_gray_jpeg(&solid_img)).unwrap();

        assert!(
            q_sharp.sharpness > q_medium.sharpness * 3.0,
            "expected sharp ({}) >> medium ({})",
            q_sharp.sharpness,
            q_medium.sharpness
        );
        assert!(
            q_medium.sharpness > q_blurry.sharpness * 2.0,
            "expected medium ({}) > blurry ({})",
            q_medium.sharpness,
            q_blurry.sharpness
        );
        assert_eq!(q_solid.sharpness, 0.0);
        assert!((q_solid.mean_luma - 128.0).abs() < 2.0);

        // 1280x720 偶数宽度 + 周期 4 细条纹（旧偶步长 step=4 会发生相位混叠漏检，现复用奇数步长+行偏置 1px 算子稳健检出）
        let hd_stripe_sharp = GrayImage::from_fn(1280, 720, |x, _y| {
            let v = if (x % 4) < 2 { 235 } else { 20 };
            Luma([v])
        });
        let hd_stripe_blur = box_blur_gray(&hd_stripe_sharp, 5);
        let (_, _, q_hd_sharp) =
            decode_verify_jpeg_with_quality(&encode_gray_jpeg(&hd_stripe_sharp)).unwrap();
        let (_, _, q_hd_blur) =
            decode_verify_jpeg_with_quality(&encode_gray_jpeg(&hd_stripe_blur)).unwrap();
        assert!(
            q_hd_sharp.sharpness > 500.0 && q_hd_sharp.sharpness > q_hd_blur.sharpness * 4.0,
            "1280-wide period-4 stripes must score sharply without step-4 grid aliasing: sharp={}, blur={}",
            q_hd_sharp.sharpness,
            q_hd_blur.sharpness
        );

        // 宽高 < 3 时 decode 合法但 sharpness == 0.0 且保留 mean_luma
        let tiny = encode_gray_jpeg(&GrayImage::from_pixel(2, 16, Luma([100])));
        let (tw, th, q_tiny) = decode_verify_jpeg_with_quality(&tiny).unwrap();
        assert_eq!((tw, th), (2, 16));
        assert_eq!(q_tiny.sharpness, 0.0);
        assert!((q_tiny.mean_luma - 100.0).abs() < 3.0);

        // 损坏数据与超安全尺寸均报错
        assert!(decode_verify_jpeg_with_quality(b"not-a-jpeg").is_err());
        let mut oversize_buf = Cursor::new(Vec::new());
        RgbImage::from_pixel(4200, 16, Rgb([50, 60, 70]))
            .write_to(&mut oversize_buf, image::ImageFormat::Jpeg)
            .unwrap();
        assert!(decode_verify_jpeg_with_quality(&oversize_buf.into_inner()).is_err());
    }

    #[test]
    fn pick_sharpest_jpeg_filters_dark_and_exposure_drift_and_keeps_tie_order() {
        assert!(pick_sharpest_jpeg(Vec::new()).is_none());
        assert!(pick_sharpest_jpeg_with_quality(Vec::new()).is_none());

        let sharp_img = make_checkerboard_gray(80, 60, 8);
        let medium_img = box_blur_gray(&sharp_img, 2);
        let blurry_img = box_blur_gray(&sharp_img, 6);

        let f_blurry = VoiceCameraFrame {
            jpeg_bytes: encode_gray_jpeg(&blurry_img),
            width: 80,
            height: 60,
        };
        let f_sharpest = VoiceCameraFrame {
            jpeg_bytes: encode_gray_jpeg(&sharp_img),
            width: 80,
            height: 60,
        };
        let f_medium = VoiceCameraFrame {
            jpeg_bytes: encode_gray_jpeg(&medium_img),
            width: 80,
            height: 60,
        };

        // 单帧直接原样返回
        let single = pick_sharpest_jpeg(vec![f_blurry.clone()]).unwrap();
        assert_eq!(single, f_blurry);

        // 三帧 [模糊, 最清晰, 较模糊] 精准挑中第 2 帧
        let picked = pick_sharpest_jpeg(vec![f_blurry.clone(), f_sharpest.clone(), f_medium])
            .expect("must pick");
        assert_eq!(picked, f_sharpest);

        // 极暗噪点帧（mean_luma < 20，即使局部噪点拉普拉斯方差更高）必须被剔除，选中正常亮度帧
        let dark_noisy_img = GrayImage::from_fn(80, 60, |x, y| {
            let v = if x.is_multiple_of(6) && y.is_multiple_of(6) {
                250
            } else {
                2
            };
            Luma([v])
        });
        let dark_bytes = encode_gray_jpeg(&dark_noisy_img);
        let (_, _, q_dark) = decode_verify_jpeg_with_quality(&dark_bytes).unwrap();
        assert!(
            q_dark.mean_luma < 20.0 && q_dark.sharpness > 0.0,
            "expected underexposed noisy frame, got {q_dark:?}"
        );
        let f_dark = VoiceCameraFrame {
            jpeg_bytes: dark_bytes,
            width: 80,
            height: 60,
        };
        let normal_picked = pick_sharpest_jpeg(vec![f_dark, f_blurry.clone()]).unwrap();
        assert_eq!(normal_picked, f_blurry);

        // 同分（均为正常曝光纯色帧，sharpness == 0.0 且亮度漂移 <= 6%）保留先到达的第 1 帧
        let tie_first = VoiceCameraFrame {
            jpeg_bytes: encode_gray_jpeg(&GrayImage::from_pixel(32, 32, Luma([120]))),
            width: 32,
            height: 32,
        };
        let tie_second = VoiceCameraFrame {
            jpeg_bytes: encode_gray_jpeg(&GrayImage::from_pixel(32, 32, Luma([122]))),
            width: 32,
            height: 32,
        };
        assert_ne!(tie_first.jpeg_bytes, tie_second.jpeg_bytes);
        let tie_winner = pick_sharpest_jpeg(vec![tie_first.clone(), tie_second]).unwrap();
        assert_eq!(tie_winner, tie_first);
    }
}
