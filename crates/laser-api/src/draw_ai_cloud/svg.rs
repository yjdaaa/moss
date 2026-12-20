//! 创作画板 AI 生图与改图的纯算法后处理：灰度清洗、PNG 编码、剪影/印章二值描摹、
//! 线稿单线中心线提取，以及文本模型回复中的 SVG / JSON 代码块提取与尺寸换算。

use base64::Engine as _;
use image::GrayImage;
use laser_contracts::draw_ai::{
    CraftStylePreset, DrawAiBitmap, DrawAiError, DrawAiErrorCode, DrawAiGenerateResult,
    DrawAiOutput, DrawAiSizeMm, DrawLayerTarget,
};
use laser_core::craft_post::{self, CleanOptions};

use super::invalid;

/// `simple_svg` 返回的 SVG 上限。
const SVG_MAX_BYTES: usize = 512 * 1024;
/// 保存给本地重调的原图长边（黑白预设才保存，存成灰度 PNG 控制体积，§2.6）。
const ORIGINAL_KEEP_LONG_PX: u32 = 1024;
/// 剪影 / 印章描成矢量时的简化容差（mm）。
const TRACE_SIMPLIFY_MM: f64 = 0.05;

/// 剥掉模型偶尔包裹在 JSON 外的单个 Markdown 代码块围栏。
pub(super) fn strip_json_code_fence(raw: &str) -> &str {
    let trimmed = raw.trim();
    let Some(after_open) = trimmed.strip_prefix("```") else {
        return trimmed;
    };
    let Some(newline) = after_open.find('\n') else {
        return trimmed;
    };
    let rest = &after_open[newline + 1..];
    match rest.trim_end().strip_suffix("```") {
        Some(inner) => inner.trim(),
        None => trimmed,
    }
}

/// 按预设后处理（§2.2），供生图与改图共用。`centerline` 只对线稿生效：提取单线中心线落矢量雕刻层（DA-13）。
pub(crate) fn post_process(
    preset: CraftStylePreset,
    gray: &GrayImage,
    target_long_side_mm: f64,
    px_per_mm: f64,
    centerline: bool,
) -> Result<DrawAiGenerateResult, DrawAiError> {
    let binary = preset.is_binary();
    let cleaned = craft_post::clean(
        gray,
        CleanOptions {
            binary,
            threshold: None,
            min_area_px: None,
            target_long_side_mm,
            px_per_mm,
        },
    )
    .map_err(|error| DrawAiError::new(DrawAiErrorCode::DrawAiInvalidOutput, error.to_string()))?;
    let (w, h) = cleaned.image.dimensions();
    let long = f64::from(w.max(h));
    let size = DrawAiSizeMm {
        width_mm: target_long_side_mm * f64::from(w) / long,
        height_mm: target_long_side_mm * f64::from(h) / long,
    };
    let mut warnings = Vec::new();
    if cleaned.low_resolution {
        warnings.push("模型给的图分辨率不够，按这个尺寸雕刻会有点糊".to_owned());
    }
    if cleaned.stats.removed_island_count > 0 {
        warnings.push(format!(
            "已去掉 {} 处杂点",
            cleaned.stats.removed_island_count
        ));
    }
    let centerline = centerline && preset == CraftStylePreset::LineArt;
    let layer = if centerline {
        DrawLayerTarget::Engrave
    } else {
        preset.default_layer()
    };
    if preset == CraftStylePreset::CutSilhouette && cleaned.stats.dropout_count > 0 {
        warnings.push(format!(
            "沿剪影切割时会掉出 {} 块内部（如字母 O 的中间），需要保留的话请改用雕刻",
            cleaned.stats.dropout_count
        ));
    }
    if preset == CraftStylePreset::CutSilhouette && cleaned.stats.island_count > 1 {
        warnings.push(format!(
            "剪影分成了 {} 块，切下来是分开的几件",
            cleaned.stats.island_count
        ));
    }
    let output = match layer {
        _ if centerline => DrawAiOutput::Svg {
            svg: centerline_svg(&cleaned.image, size)?,
        },
        DrawLayerTarget::Image => DrawAiOutput::Bitmap {
            bitmap: png_bitmap(&cleaned.image)?,
            original_data_url: if binary {
                Some(original_png(gray)?)
            } else {
                None
            },
        },
        DrawLayerTarget::Engrave | DrawLayerTarget::Cut => DrawAiOutput::Svg {
            svg: trace_to_svg(&cleaned.image, size)?,
        },
    };
    Ok(DrawAiGenerateResult {
        preset,
        layer,
        size,
        output,
        stats: cleaned.stats,
        model: String::new(),
        warnings,
    })
}

pub(super) fn png_bytes(image: &GrayImage) -> Result<Vec<u8>, DrawAiError> {
    let mut png = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|_| invalid("生成 PNG 失败"))?;
    Ok(png.into_inner())
}

pub(super) fn encode_png(image: &GrayImage) -> Result<String, DrawAiError> {
    Ok(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png_bytes(image)?)
    ))
}

fn png_bitmap(image: &GrayImage) -> Result<DrawAiBitmap, DrawAiError> {
    Ok(DrawAiBitmap {
        image_data_url: encode_png(image)?,
        width_px: image.width(),
        height_px: image.height(),
    })
}

/// 原图存成灰度 PNG，长边不超过 [`ORIGINAL_KEEP_LONG_PX`]（本地重调用，§2.2 / §2.6）。
fn original_png(gray: &GrayImage) -> Result<String, DrawAiError> {
    let (w, h) = gray.dimensions();
    let long = w.max(h);
    if long <= ORIGINAL_KEEP_LONG_PX {
        return encode_png(gray);
    }
    let scale = f64::from(ORIGINAL_KEEP_LONG_PX) / f64::from(long);
    let resized = laser_core::image::resize_area(
        gray,
        ((f64::from(w) * scale).round() as u32).max(1),
        ((f64::from(h) * scale).round() as u32).max(1),
    );
    encode_png(&resized)
}

/// 黑白图描成 SVG（mm 单位，`evenodd` 保留内孔），给剪影切割与印章用。
/// 像素总数超过 `laser_core::trace::TRACE_MAX_PIXELS`（如 2048×2048）时按比例缩小到上限内再描，
/// 并用实际描摹尺寸换算回毫米坐标，不放宽 `trace_binary` 全局上限。
fn trace_to_svg(binary: &GrayImage, size: DrawAiSizeMm) -> Result<String, DrawAiError> {
    let (w, h) = binary.dimensions();
    if w == 0
        || h == 0
        || !size.width_mm.is_finite()
        || !size.height_mm.is_finite()
        || size.width_mm <= 0.0
        || size.height_mm <= 0.0
    {
        return Err(DrawAiError::new(
            DrawAiErrorCode::DrawAiInvalidOutput,
            "图片里没有能描成矢量的内容",
        ));
    }
    let resized_holder: Option<GrayImage> =
        if (w as usize).saturating_mul(h as usize) > laser_core::trace::TRACE_MAX_PIXELS {
            let scale =
                (laser_core::trace::TRACE_MAX_PIXELS as f64 / (f64::from(w) * f64::from(h))).sqrt();
            let mut tw = ((f64::from(w) * scale).floor() as u32).max(1);
            let mut th = ((f64::from(h) * scale).floor() as u32).max(1);
            while (tw as usize).saturating_mul(th as usize) > laser_core::trace::TRACE_MAX_PIXELS {
                if tw >= th && tw > 1 {
                    tw -= 1;
                } else if th > 1 {
                    th -= 1;
                } else {
                    break;
                }
            }
            Some(laser_core::image::resize_area(binary, tw, th))
        } else {
            None
        };
    let (traced, was_resized) = match resized_holder.as_ref() {
        Some(img) => (img, true),
        None => (binary, false),
    };
    let px_per_mm_x = f64::from(traced.width()) / size.width_mm;
    let px_per_mm_y = f64::from(traced.height()) / size.height_mm;
    let bitmap: Vec<Vec<u8>> = traced
        .rows()
        .map(|row| {
            row.map(|p| {
                if was_resized {
                    if p.0[0] < 128 { 255 } else { 0 }
                } else {
                    255 - p.0[0]
                }
            })
            .collect()
        })
        .collect();
    let tolerance = (TRACE_SIMPLIFY_MM * px_per_mm_x.min(px_per_mm_y)).max(0.5);
    let contours = laser_core::trace::trace_binary(&bitmap, tolerance)
        .map_err(|_| DrawAiError::new(DrawAiErrorCode::DrawAiInvalidOutput, "图片描成矢量失败"))?;
    let mut d = String::new();
    for contour in contours.iter().filter(|c| c.points.len() >= 4) {
        for (i, (x, y)) in contour.points.iter().enumerate() {
            let (mx, my) = ((x + 0.5) / px_per_mm_x, (y + 0.5) / px_per_mm_y);
            d.push_str(&format!(
                "{}{:.3} {:.3} ",
                if i == 0 { "M" } else { "L" },
                mx,
                my
            ));
        }
        d.push_str("Z ");
    }
    if d.is_empty() {
        return Err(DrawAiError::new(
            DrawAiErrorCode::DrawAiInvalidOutput,
            "图片里没有能描成矢量的内容",
        ));
    }
    Ok(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w:.3}mm" height="{h:.3}mm" viewBox="0 0 {w:.3} {h:.3}"><path fill="#000000" fill-rule="evenodd" d="{d}"/></svg>"##,
        w = size.width_mm,
        h = size.height_mm,
        d = d.trim_end()
    ))
}

/// 线稿提取单线中心线，写成开放折线 SVG（mm 单位、只描边），落矢量雕刻层刻一遍（DA-13）。
fn centerline_svg(binary: &GrayImage, size: DrawAiSizeMm) -> Result<String, DrawAiError> {
    let px_per_mm = f64::from(binary.width()) / size.width_mm;
    let paths = craft_post::centerline(binary, px_per_mm).map_err(|error| {
        DrawAiError::new(DrawAiErrorCode::DrawAiInvalidOutput, error.to_string())
    })?;
    let mut d = String::new();
    for path in &paths {
        for (i, (x, y)) in path.iter().enumerate() {
            let (mx, my) = ((x + 0.5) / px_per_mm, (y + 0.5) / px_per_mm);
            d.push_str(&format!(
                "{}{:.3} {:.3} ",
                if i == 0 { "M" } else { "L" },
                mx,
                my
            ));
        }
    }
    Ok(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w:.3}mm" height="{h:.3}mm" viewBox="0 0 {w:.3} {h:.3}"><path fill="none" stroke="#000000" stroke-width="0.2" stroke-linecap="round" stroke-linejoin="round" d="{d}"/></svg>"##,
        w = size.width_mm,
        h = size.height_mm,
        d = d.trim_end()
    ))
}

fn is_svg_open_at(bytes: &[u8], pos: usize) -> bool {
    let Some(head) = bytes.get(pos..pos + 4) else {
        return false;
    };
    if !head.eq_ignore_ascii_case(b"<svg") {
        return false;
    }
    matches!(
        bytes.get(pos + 4),
        Some(b' ' | b'\t' | b'\r' | b'\n' | b'>')
    )
}

/// 从 `open_pos`（指向 `<`）扫描到对应标签闭合 `>`，跳过单双引号内的字符；返回 `(gt_pos, self_closing)`。
fn scan_tag_end(bytes: &[u8], open_pos: usize) -> Option<(usize, bool)> {
    let mut i = open_pos + 1;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            let mut prev = i;
            while prev > open_pos + 1 && bytes[prev - 1].is_ascii_whitespace() {
                prev -= 1;
            }
            let self_closing = prev > open_pos + 1 && bytes[prev - 1] == b'/';
            return Some((i, self_closing));
        }
        i += 1;
    }
    None
}

/// 若 `pos` 处是 `</svg>`（允许闭合前有空白），返回闭合 `>` 的字节索引。
fn match_svg_close_at(bytes: &[u8], pos: usize) -> Option<usize> {
    let head = bytes.get(pos..pos + 5)?;
    if !head.eq_ignore_ascii_case(b"</svg") {
        return None;
    }
    let mut i = pos + 5;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    (bytes.get(i) == Some(&b'>')).then_some(i)
}

/// 按 `<svg` / `</svg>` 嵌套深度从文本中提取第一段配对完整的外层 SVG。
/// 返回 `(found_any_open, Option<matched_svg>)`。
fn extract_balanced_svg(text: &str) -> (bool, Option<&str>) {
    let bytes = text.as_bytes();
    let mut found_open = false;
    let mut scan = 0;
    while scan < bytes.len() {
        let Some(rel) = bytes[scan..].iter().position(|&b| b == b'<') else {
            break;
        };
        let start = scan + rel;
        if !is_svg_open_at(bytes, start) {
            scan = start + 1;
            continue;
        }
        found_open = true;
        let Some((open_gt, self_closing)) = scan_tag_end(bytes, start) else {
            scan = start + 4;
            continue;
        };
        if self_closing {
            return (true, Some(text[start..=open_gt].trim()));
        }
        let mut depth: usize = 1;
        let mut cursor = open_gt + 1;
        while cursor < bytes.len() && depth > 0 {
            let Some(next_rel) = bytes[cursor..].iter().position(|&b| b == b'<') else {
                break;
            };
            let pos = cursor + next_rel;
            if is_svg_open_at(bytes, pos) {
                let Some((gt, sc)) = scan_tag_end(bytes, pos) else {
                    break;
                };
                if !sc {
                    depth += 1;
                }
                cursor = gt + 1;
            } else if let Some(close_gt) = match_svg_close_at(bytes, pos) {
                depth -= 1;
                cursor = close_gt + 1;
                if depth == 0 {
                    return (true, Some(text[start..cursor].trim()));
                }
            } else {
                cursor = pos + 1;
            }
        }
        // 前言顺口提到未闭合 `<svg>` 时，跳过它继续尝试后续真正的 `<svg` 起点
        scan = open_gt + 1;
    }
    (found_open, None)
}

/// 提取 Markdown fenced code block（```` ```svg ```` / ```` ```xml ```` / ```` ``` ````）正文列表。
fn extract_svg_fenced_blocks(content: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let mut offset = 0usize;
    let mut in_block: Option<(bool, usize)> = None;
    for raw_line in content.split_inclusive('\n') {
        let line_start = offset;
        offset += raw_line.len();
        let trimmed = raw_line.trim();
        if let Some((eligible, body_start)) = in_block {
            if trimmed.starts_with("```") {
                if eligible && line_start >= body_start {
                    blocks.push(&content[body_start..line_start]);
                }
                in_block = None;
            }
        } else if let Some(rest) = trimmed.strip_prefix("```") {
            let lang = rest
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let eligible = matches!(lang.as_str(), "" | "svg" | "xml");
            in_block = Some((eligible, offset));
        }
    }
    blocks
}

/// 从模型回复里取出唯一一段 `<svg …</svg>`；优先从 fenced code block（svg / xml / 无语言）提取，
/// 并按 `<svg` / `</svg>` 嵌套深度配对外层闭合；前端仍会走「导入 SVG」同一套清洗（§2.5）。
pub(super) fn extract_svg(content: &str) -> Result<String, DrawAiError> {
    let invalid_output =
        |message: &str| DrawAiError::new(DrawAiErrorCode::DrawAiInvalidOutput, message);
    let mut saw_open = false;
    for block in extract_svg_fenced_blocks(content) {
        let (opened, matched) = extract_balanced_svg(block);
        saw_open |= opened;
        if let Some(svg) = matched {
            if svg.len() > SVG_MAX_BYTES {
                return Err(invalid_output("模型返回的 SVG 太大"));
            }
            return Ok(svg.to_owned());
        }
    }
    let (opened, matched) = extract_balanced_svg(content);
    saw_open |= opened;
    let svg = match matched {
        Some(value) => value.to_owned(),
        None if saw_open => return Err(invalid_output("模型返回的 SVG 不完整")),
        None => return Err(invalid_output("模型没有返回 SVG，换个描述再试")),
    };
    if svg.len() > SVG_MAX_BYTES {
        return Err(invalid_output("模型返回的 SVG 太大"));
    }
    Ok(svg)
}

/// 按 SVG 的 `viewBox` 宽高比定落画布尺寸；读不到按正方形。
pub(super) fn svg_size(svg: &str, long_side_mm: f64) -> DrawAiSizeMm {
    let ratio = svg
        .to_ascii_lowercase()
        .find("viewbox=")
        .and_then(|at| {
            let rest = svg.get(at + "viewbox=".len()..)?;
            let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let inner = rest[quote.len_utf8()..].split(quote).next()?;
            let nums: Vec<f64> = inner
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|s| !s.is_empty())
                .filter_map(|s| s.parse().ok())
                .collect();
            (nums.len() == 4 && nums[2] > 0.0 && nums[3] > 0.0).then(|| nums[2] / nums[3])
        })
        .filter(|r: &f64| r.is_finite() && *r > 0.0)
        .unwrap_or(1.0);
    if ratio >= 1.0 {
        DrawAiSizeMm {
            width_mm: long_side_mm,
            height_mm: long_side_mm / ratio,
        }
    } else {
        DrawAiSizeMm {
            width_mm: long_side_mm * ratio,
            height_mm: long_side_mm,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_extraction_and_size() {
        let svg = extract_svg(
            "Here:\n```svg\n<svg viewBox=\"0 0 200 100\"><path d=\"M0 0\"/></svg>\n```",
        )
        .unwrap();
        assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"));
        let size = svg_size(&svg, 50.0);
        assert_eq!((size.width_mm, size.height_mm), (50.0, 25.0));
        let tall = svg_size("<svg viewBox='0,0,10,40'></svg>", 40.0);
        assert_eq!((tall.width_mm, tall.height_mm), (10.0, 40.0));
        // 审查发现：模型回弯引号时按字节切片会崩；现在按正方形兜底
        let curly = svg_size("<svg viewBox=\u{201c}0 0 200 100\u{201d}></svg>", 30.0);
        assert_eq!((curly.width_mm, curly.height_mm), (30.0, 30.0));
        let two = extract_svg("A: <svg><path/></svg> B: <svg><rect/></svg>").unwrap();
        assert_eq!(two, "<svg><path/></svg>", "只取第一段");
        assert_eq!(svg_size("<svg></svg>", 30.0).width_mm, 30.0);
        assert!(extract_svg("no svg here").is_err());
        assert!(extract_svg("<svg>never closed").is_err());
    }

    #[test]
    fn g1_2048_square_silhouette_traces_to_svg_with_accurate_mm_size() {
        // 2048x2048 = 4_194_304 > trace::MAX_PIXELS (4_000_000)
        let mut img = GrayImage::from_pixel(2048, 2048, image::Luma([255]));
        for y in 256..1792 {
            for x in 256..1792 {
                img.put_pixel(x, y, image::Luma([0]));
            }
        }
        let size = DrawAiSizeMm {
            width_mm: 50.0,
            height_mm: 50.0,
        };
        let svg = trace_to_svg(&img, size).expect("2048x2048 剪影应按比例缩小后成功描成 SVG");
        assert!(svg.contains(r#"width="50.000mm""#), "{svg}");
        assert!(svg.contains(r#"height="50.000mm""#), "{svg}");
        assert!(svg.contains(r#"viewBox="0 0 50.000 50.000""#), "{svg}");

        // 验证描出的外框坐标近似落在 [6.25, 43.75] mm 区间（256/2048*50 ~ 1792/2048*50）
        let d_start = svg.find(r#"d=""#).unwrap() + 3;
        let d_end = svg[d_start..].find('"').unwrap() + d_start;
        let nums: Vec<f64> = svg[d_start..d_end]
            .split(|c: char| !matches!(c, '0'..='9' | '.' | '-'))
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<f64>().ok())
            .collect();
        assert!(nums.len() >= 8, "至少应有 4 个顶点：{nums:?}");
        let xs: Vec<f64> = nums.iter().step_by(2).copied().collect();
        let ys: Vec<f64> = nums.iter().skip(1).step_by(2).copied().collect();
        let min_x = xs.iter().copied().fold(f64::INFINITY, f64::min);
        let max_x = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let min_y = ys.iter().copied().fold(f64::INFINITY, f64::min);
        let max_y = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        assert!(
            (min_x - 6.25).abs() < 0.3 && (max_x - 43.75).abs() < 0.3,
            "X 范围应贴近 [6.25, 43.75] mm，实际 [{min_x:.3}, {max_x:.3}]"
        );
        assert!(
            (min_y - 6.25).abs() < 0.3 && (max_y - 43.75).abs() < 0.3,
            "Y 范围应贴近 [6.25, 43.75] mm，实际 [{min_y:.3}, {max_y:.3}]"
        );
    }

    #[test]
    fn g7_extract_svg_handles_preamble_mention_fenced_blocks_and_nested_svg() {
        // 1. 正常输出
        let normal =
            extract_svg(r#"<svg viewBox="0 0 40 40"><circle cx="20" cy="20" r="10"/></svg>"#)
                .unwrap();
        assert_eq!(
            normal,
            r#"<svg viewBox="0 0 40 40"><circle cx="20" cy="20" r="10"/></svg>"#
        );

        // 2. 前言提到 <svg> 或 <svg></svg>，正文在 fenced code block（svg / xml / 无语言）里
        let preamble_fenced = "好的，我为你生成了 <svg></svg> 标牌，标签 <svg-demo> 不要误认：\n```xml\n<svg viewBox=\"0 0 50 50\"><rect width=\"50\" height=\"50\"/></svg>\n```";
        assert_eq!(
            extract_svg(preamble_fenced).unwrap(),
            r#"<svg viewBox="0 0 50 50"><rect width="50" height="50"/></svg>"#
        );

        // 3. 无 fenced block，但前言里顺口提到了未闭合的 `<svg>` 与 `<svgx>`
        let preamble_plain = "下面是用 `<svg>` 和 <svgx> 写的图形：\n<svg viewBox=\"0 0 20 20\"><path d=\"M0 0 L20 20\"/></svg>";
        assert_eq!(
            extract_svg(preamble_plain).unwrap(),
            r#"<svg viewBox="0 0 20 20"><path d="M0 0 L20 20"/></svg>"#
        );

        // 4. 嵌套 <svg> 必须匹配到最外层 </svg>
        let nested = r#"<svg viewBox="0 0 60 60"><svg x="10" y="10" width="20" height="20"><rect width="20" height="20"/></svg><path d="M0 0 L60 60"/></svg>"#;
        assert_eq!(extract_svg(nested).unwrap(), nested);
    }
}
