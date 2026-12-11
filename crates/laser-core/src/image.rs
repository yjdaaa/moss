use std::path::Path;

use image::{GrayImage, ImageReader, Luma, imageops::FilterType};
use rayon::prelude::*;

pub fn decode_grayscale(path: impl AsRef<Path>) -> image::ImageResult<GrayImage> {
    Ok(ImageReader::open(path)?.decode()?.to_luma8())
}

pub fn invert(image: &mut GrayImage) {
    for pixel in image.pixels_mut() {
        pixel.0[0] = 255 - pixel.0[0];
    }
}

pub fn resize(image: &GrayImage, width: u32, height: u32) -> GrayImage {
    image::imageops::resize(image, width, height, FilterType::Triangle)
}

/// 可分离路径的值距 k+0.5 小于该阈值时按 2D 参考顺序重算。两种求和顺序的差异上界约为
/// 255 × (源宽 + 源高) × 机器精度（十万像素边长时约 1e-8），阈值留足余量。
const HALF_TIE_EPSILON: f64 = 1e-5;

/// 面积加权缩放（每个目标像素取其覆盖源像素按重叠面积加权的平均值，四舍五入）。
/// 先水平后垂直的可分离实现，结果与逐像素 2D 加权实现逐字节一致。
pub fn resize_area(image: &GrayImage, width: u32, height: u32) -> GrayImage {
    let (src_w, src_h) = image.dimensions();
    if width == 0 || height == 0 || src_w == 0 || src_h == 0 {
        return GrayImage::new(width, height);
    }
    if width == src_w && height == src_h {
        return image.clone();
    }
    let src_raw = image.as_raw();
    let src_w_usize = src_w as usize;
    let src_h_usize = src_h as usize;
    let src_w_f = f64::from(src_w);
    let src_h_f = f64::from(src_h);
    let dst_w_f = f64::from(width);
    let dst_h_f = f64::from(height);
    let dst_w_usize = width as usize;
    let dst_h_usize = height as usize;

    // 可分离面积重采样：先水平缩放到 dst_w × src_h，再垂直缩放到 dst_w × dst_h，
    // 数学上与 2D 面积加权平均等价，将大缩放比复杂度从 O(K²) 降为 O(2K)。
    let x_ranges: Vec<(f64, f64, usize, usize)> = (0..dst_w_usize)
        .map(|x| {
            let x0 = x as f64 * src_w_f / dst_w_f;
            let x1 = (x + 1) as f64 * src_w_f / dst_w_f;
            let ix0 = x0.floor() as usize;
            let ix1 = (x1.ceil() as usize).min(src_w_usize);
            (x0, x1, ix0, ix1)
        })
        .collect();

    let mut horiz = vec![0.0_f64; dst_w_usize * src_h_usize];
    let horiz_row = |sy: usize, dst_row: &mut [f64]| {
        let src_row = &src_raw[sy * src_w_usize..(sy + 1) * src_w_usize];
        for (x, &(x0, x1, ix0, ix1)) in x_ranges.iter().enumerate() {
            let mut sum = 0.0_f64;
            let mut weight = 0.0_f64;
            for (sx, &px) in src_row.iter().enumerate().take(ix1).skip(ix0) {
                let wx = (x1.min((sx + 1) as f64) - x0.max(sx as f64)).max(0.0);
                sum += f64::from(px) * wx;
                weight += wx;
            }
            dst_row[x] = sum / weight.max(f64::EPSILON);
        }
    };
    if horiz.len() >= 16_384 {
        horiz
            .par_chunks_exact_mut(dst_w_usize)
            .enumerate()
            .for_each(|(sy, row)| horiz_row(sy, row));
    } else {
        for (sy, row) in horiz.chunks_exact_mut(dst_w_usize).enumerate() {
            horiz_row(sy, row);
        }
    }

    let mut out = vec![0_u8; dst_w_usize * dst_h_usize];
    let vert_row = |y: usize, dst_row: &mut [u8]| {
        let y0 = y as f64 * src_h_f / dst_h_f;
        let y1 = (y + 1) as f64 * src_h_f / dst_h_f;
        let iy0 = y0.floor() as usize;
        let iy1 = (y1.ceil() as usize).min(src_h_usize);
        let mut total_w = 0.0_f64;
        let mut row_weights = Vec::with_capacity(iy1.saturating_sub(iy0));
        for sy in iy0..iy1 {
            let wy = (y1.min((sy + 1) as f64) - y0.max(sy as f64)).max(0.0);
            total_w += wy;
            row_weights.push((sy, wy));
        }
        let denom = total_w.max(f64::EPSILON);
        for (x, slot) in dst_row.iter_mut().enumerate() {
            let mut sum = 0.0_f64;
            for &(sy, wy) in &row_weights {
                sum += horiz[sy * dst_w_usize + x] * wy;
            }
            let mut value = sum / denom;
            // 可分离与 2D 逐像素加权只是浮点求和顺序不同（误差远小于 1e-6 灰阶），只在恰好落在
            // k+0.5 附近时会舍入到相邻灰阶；这类像素按原 2D 实现的运算顺序重算，保证与之逐字节一致。
            if (value - value.floor() - 0.5).abs() < HALF_TIE_EPSILON {
                let (x0, x1, ix0, ix1) = x_ranges[x];
                let mut total = 0.0_f64;
                let mut weight = 0.0_f64;
                for &(sy, wy) in &row_weights {
                    let src_row = &src_raw[sy * src_w_usize..(sy + 1) * src_w_usize];
                    for (sx, &px) in src_row.iter().enumerate().take(ix1).skip(ix0) {
                        let wx = (x1.min((sx + 1) as f64) - x0.max(sx as f64)).max(0.0);
                        let area = wx * wy;
                        total += f64::from(px) * area;
                        weight += area;
                    }
                }
                value = total / weight.max(f64::EPSILON);
            }
            *slot = (value.round() as u32).min(255) as u8;
        }
    };
    if out.len() >= 16_384 {
        out.par_chunks_exact_mut(dst_w_usize)
            .enumerate()
            .for_each(|(y, row)| vert_row(y, row));
    } else {
        for (y, row) in out.chunks_exact_mut(dst_w_usize).enumerate() {
            vert_row(y, row);
        }
    }
    GrayImage::from_raw(width, height, out).expect("resize_area buffer matches dimensions")
}

pub fn resize_nearest(image: &GrayImage, grid_width: u32, grid_height: u32) -> GrayImage {
    if grid_width == 0 || grid_height == 0 || image.width() == 0 || image.height() == 0 {
        return GrayImage::new(grid_width, grid_height);
    }
    let (width, height) = (image.width(), image.height());
    GrayImage::from_fn(grid_width, grid_height, |x_index, y_index| {
        let source_y =
            ((y_index as u64 * height as u64) / grid_height as u64).min((height - 1) as u64) as u32;
        let source_x =
            ((x_index as u64 * width as u64) / grid_width as u64).min((width - 1) as u64) as u32;
        *image.get_pixel(source_x, source_y)
    })
}

pub fn resize_darkest(image: &GrayImage, grid_width: u32, grid_height: u32) -> GrayImage {
    if grid_width == 0 || grid_height == 0 || image.width() == 0 || image.height() == 0 {
        return GrayImage::new(grid_width, grid_height);
    }
    let (width, height) = (image.width(), image.height());
    GrayImage::from_fn(grid_width, grid_height, |x_index, y_index| {
        let y0 = ((y_index as u64 * height as u64) / grid_height as u64) as u32;
        let y1 = (((y_index + 1) as u64 * height as u64) / grid_height as u64).max((y0 + 1) as u64)
            as u32;
        let x0 = ((x_index as u64 * width as u64) / grid_width as u64) as u32;
        let x1 =
            (((x_index + 1) as u64 * width as u64) / grid_width as u64).max((x0 + 1) as u64) as u32;
        let mut darkest = 255_u8;
        for sy in y0..y1.min(height) {
            for sx in x0..x1.min(width) {
                let val = image.get_pixel(sx, sy).0[0];
                if val < darkest {
                    darkest = val;
                }
            }
        }
        Luma([darkest])
    })
}

pub fn adjust_brightness(image: &mut GrayImage, factor: f32) {
    if (factor - 1.0).abs() < 1e-4 {
        return;
    }
    for pixel in image.pixels_mut() {
        let val = (pixel.0[0] as f32 * factor).round().clamp(0.0, 255.0) as u8;
        pixel.0[0] = val;
    }
}

pub fn adjust_contrast(image: &mut GrayImage, factor: f32) {
    if (factor - 1.0).abs() < 1e-4 {
        return;
    }
    let sum: u64 = image.pixels().map(|p| p.0[0] as u64).sum();
    let count = (image.width() * image.height()) as f32;
    let mean = if count > 0.0 {
        sum as f32 / count
    } else {
        128.0
    };
    for pixel in image.pixels_mut() {
        let val = (mean + (pixel.0[0] as f32 - mean) * factor)
            .round()
            .clamp(0.0, 255.0) as u8;
        pixel.0[0] = val;
    }
}

pub fn crop_checked(
    image: &GrayImage,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Result<GrayImage, &'static str> {
    if width == 0
        || height == 0
        || x > image.width()
        || y > image.height()
        || width > image.width() - x
        || height > image.height() - y
    {
        return Err("crop rectangle is outside the image");
    }
    Ok(crop(image, x, y, width, height))
}

pub fn crop(image: &GrayImage, x: u32, y: u32, width: u32, height: u32) -> GrayImage {
    image::imageops::crop_imm(image, x, y, width, height).to_image()
}

pub fn otsu_threshold(image: &GrayImage) -> u8 {
    let mut histogram = [0_u64; 256];
    for &px in image.as_raw() {
        histogram[usize::from(px)] += 1;
    }
    let total = image.width() as f64 * image.height() as f64;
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

pub fn threshold(image: &GrayImage, value: u8) -> GrayImage {
    GrayImage::from_fn(image.width(), image.height(), |x, y| {
        Luma([if image.get_pixel(x, y).0[0] > value {
            255
        } else {
            0
        }])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transforms_are_deterministic() {
        let image = GrayImage::from_fn(4, 2, |x, _| Luma([(x * 80) as u8]));
        assert_eq!(otsu_threshold(&image), otsu_threshold(&image));
        assert_eq!(resize_area(&image, 2, 1).dimensions(), (2, 1));
        assert_eq!(resize_nearest(&image, 2, 1).dimensions(), (2, 1));
        assert_eq!(resize_darkest(&image, 2, 1).dimensions(), (2, 1));
        assert_eq!(crop(&image, 1, 0, 2, 2).dimensions(), (2, 2));
        assert!(crop_checked(&image, 3, 0, 2, 1).is_err());
        let mut inverted = image.clone();
        invert(&mut inverted);
        assert_eq!(inverted.get_pixel(0, 0).0[0], 255);

        let mut bright = GrayImage::from_pixel(2, 2, Luma([100]));
        adjust_brightness(&mut bright, 1.5);
        assert_eq!(bright.get_pixel(0, 0).0[0], 150);

        let mut contrast = GrayImage::from_pixel(2, 2, Luma([100]));
        adjust_contrast(&mut contrast, 1.2);
        assert_eq!(contrast.get_pixel(0, 0).0[0], 100);
    }

    #[test]
    fn uniform_otsu_uses_python_default() {
        let image = GrayImage::from_pixel(2, 2, Luma([80]));
        assert_eq!(otsu_threshold(&image), 128);
    }

    /// P1 之前的逐像素 2D 面积加权实现（原样保留运算顺序），作为 `resize_area` 的逐字节参考。
    fn reference_resize_area_2d(image: &GrayImage, width: u32, height: u32) -> GrayImage {
        GrayImage::from_fn(width, height, |x, y| {
            let x0 = x as f64 * image.width() as f64 / width as f64;
            let x1 = (x + 1) as f64 * image.width() as f64 / width as f64;
            let y0 = y as f64 * image.height() as f64 / height as f64;
            let y1 = (y + 1) as f64 * image.height() as f64 / height as f64;
            let ix0 = x0.floor() as u32;
            let ix1 = (x1.ceil() as u32).min(image.width());
            let iy0 = y0.floor() as u32;
            let iy1 = (y1.ceil() as u32).min(image.height());
            let mut total = 0.0;
            let mut weight = 0.0;
            for sy in iy0..iy1 {
                let wy = (y1.min((sy + 1) as f64) - y0.max(sy as f64)).max(0.0);
                for sx in ix0..ix1 {
                    let wx = (x1.min((sx + 1) as f64) - x0.max(sx as f64)).max(0.0);
                    let area = wx * wy;
                    total += f64::from(image.get_pixel(sx, sy).0[0]) * area;
                    weight += area;
                }
            }
            Luma([(total / weight.max(f64::EPSILON)).round().clamp(0.0, 255.0) as u8])
        })
    }

    #[test]
    fn separable_resize_area_is_byte_identical_to_2d_reference() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let pattern = GrayImage::from_fn(137, 93, |x, y| {
            Luma([((x * 19 + y * 37 + (x ^ y) * 7) % 256) as u8])
        });
        let mut cases = vec![
            (pattern.clone(), 17, 13),
            (pattern.clone(), 64, 48),
            (pattern.clone(), 137, 93),
            (pattern, 210, 140),
        ];
        // 随机尺寸 × 三类内容：随机灰度、0/255 二值、127/128（大量恰为 k+0.5 的平均值，最易暴露舍入差异）
        for case in 0..60 {
            let (sw, sh) = ((next() % 160 + 1) as u32, (next() % 160 + 1) as u32);
            let (dw, dh) = ((next() % 70 + 1) as u32, (next() % 70 + 1) as u32);
            let src = GrayImage::from_fn(sw, sh, |_, _| {
                let r = next();
                Luma([match case % 3 {
                    0 => (r % 256) as u8,
                    1 => {
                        if r % 2 == 0 {
                            0
                        } else {
                            255
                        }
                    }
                    _ => 127 + (r % 2) as u8,
                }])
            });
            cases.push((src, dw, dh));
        }
        for (src, dw, dh) in &cases {
            let got = resize_area(src, *dw, *dh);
            let expected = reference_resize_area_2d(src, *dw, *dh);
            assert_eq!(
                got.as_raw(),
                expected.as_raw(),
                "resize_area {:?} -> {dw}x{dh} 与 2D 参考不一致",
                src.dimensions()
            );
        }
    }
}
