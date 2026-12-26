//! G-code 写出、解析、预览、走边框与工时估算。按职责分成子模块，对外路径仍是 `laser_core::gcode::*`。

mod estimate;
mod framing;
mod job;
mod parse;
mod preview;
mod raster;
mod twin_bundle;
mod writer;

pub use estimate::{
    DEFAULT_ACCELERATION_MM_S2, MotionProfile, estimate_rapid_move_raw, estimate_time,
    estimate_time_from_segments, estimate_time_seconds, estimate_time_with,
    summarize_time_estimate,
};
pub use framing::{
    MAX_FRAMING_OUTLINE_POINTS, burn_hull, convex_hull, generate_framing_gcode,
    generate_outline_framing_gcode, generate_paths_framing_gcode,
};
pub use job::{
    CompactLayerBody, LayerBody, LayerKind, LayerSpan, last_body_xy, write_layered_job,
    write_layered_job_compact, write_layered_job_compact_at_head,
    write_layered_job_compact_with_modal,
};
pub use laser_contracts::{AirAssistCapability, AirAssistCommand};
pub use parse::{
    MotionExtents, MotionSegment, detect_gcode_power_scale, for_each_firmware_word, for_each_word,
    gcode_comment_text, motion_extents, parse_moves, rescale_gcode_power, write_move,
};
pub use preview::{
    MAX_PREVIEW_ARC_POINTS, MAX_PREVIEW_ARC_SEGMENTS, PREVIEW_ARC_TOLERANCE_MM, PreviewToolpath,
    UploadedToolpathAnalysis, analyze_uploaded_gcode_toolpath, preview_layered_rgba,
    preview_outline, preview_outline_rgba, preview_outline_rgba_with_options, preview_toolpath,
};
pub use raster::{
    DeferredRasterGcode, RasterGcodeBundle, RasterLayerBodyBundle, RasterWriterOptions,
    prepare_grayscale_raster_deferred, prepare_grayscale_raster_deferred_at_head,
    prepare_raster_deferred, prepare_raster_deferred_at_head, write_grayscale_raster,
    write_grayscale_raster_body, write_grayscale_raster_body_flat, write_grayscale_raster_flat,
    write_grayscale_raster_flat_with_analysis, write_grayscale_raster_flat_with_analysis_at_head,
    write_grayscale_raster_layer_body_flat_with_analysis,
    write_grayscale_raster_layer_body_flat_with_analysis_at_head, write_raster, write_raster_body,
    write_raster_layer_body_with_analysis, write_raster_layer_body_with_analysis_at_head,
    write_raster_with_analysis, write_raster_with_analysis_at_head,
};
pub use twin_bundle::{
    MTPB_FLAG_HAS_RASTER, MTPB_FLAG_HAS_VECTOR, MTPB_FLAG_USES_AIR_ASSIST, MTPB_HEADER_BYTES,
    MTPB_MAGIC, MTPB_MASK_1BIT, MTPB_MASK_NONE, MTPB_MASK_U8, MTPB_VERSION, TwinBundleHeader,
    TwinRasterPayload, TwinRasterRow, TwinVectorPayload, encode_twin_bundle_from_gcode,
    serialize_twin_bundle,
};
pub use writer::{
    Step, VectorGcodeBundle, VectorLayerBodyBundle, write_outline, write_outline_body,
    write_outline_with_analysis, write_outline_with_analysis_at_head, write_steps,
    write_steps_body, write_steps_body_with_analysis, write_steps_with_analysis,
    write_steps_with_analysis_at_head,
};

/// 规范化激光头在图案坐标系中的起点（消除 `-0.000` 并校验有限数）。
#[inline]
pub fn normalize_head_origin(origin: (f64, f64)) -> Result<(f64, f64), &'static str> {
    if !origin.0.is_finite() || !origin.1.is_finite() {
        return Err("head origin coordinates must be finite");
    }
    let clean = |v: f64| if v.abs() < 5e-4 { 0.0 } else { v };
    Ok((clean(origin.0), clean(origin.1)))
}

#[inline]
pub(super) fn round_head_3(v: f64) -> f64 {
    let r = (v * 1000.0).round_ties_even() / 1000.0;
    if r == 0.0 { 0.0 } else { r }
}

/// 把开头的 `G92 X0 Y0 Z0` 改成激光头在图案坐标中的位置，并在结束前关光回到起点。
/// 支持单层结尾（`M5\nM2\n`）与多图层结尾（`M5 S0\nM9\nM2\n` / `M5 S0\nM2\n`），
/// 仅适用于绝对坐标 `G90` 生成的刀路（文字、图片、画板）。
pub fn place_at_head(gcode: &str, start_x: f64, start_y: f64) -> Result<String, String> {
    const ORIGIN: &str = "G92 X0 Y0 Z0";
    let (start_x, start_y) = normalize_head_origin((start_x, start_y))?;
    if !gcode.contains(ORIGIN) {
        return Err("生成的 G-code 缺少原点设定".into());
    }
    let placed = gcode.replacen(ORIGIN, &format!("G92 X{start_x:.3} Y{start_y:.3} Z0"), 1);
    for tail in ["M5\nM2\n", "M5 S0\nM9\nM2\n", "M5 S0\nM2\n"] {
        if let Some(body) = placed.strip_suffix(tail) {
            let off_prefix = tail.strip_suffix("M2\n").expect("tail ends with M2");
            return Ok(format!(
                "{body}{off_prefix}G0 X{start_x:.3} Y{start_y:.3}\nM2\n"
            ));
        }
    }
    Err("生成的 G-code 结尾格式异常".into())
}

fn parse_g92_xy_line(line: &str) -> Option<(f64, f64)> {
    let rest = line.trim().strip_prefix("G92 ")?;
    let mut x = None;
    let mut y = None;
    for token in rest.split_whitespace() {
        if let Some(v) = token.strip_prefix('X').or_else(|| token.strip_prefix('x')) {
            x = v.parse::<f64>().ok();
        } else if let Some(v) = token.strip_prefix('Y').or_else(|| token.strip_prefix('y')) {
            y = v.parse::<f64>().ok();
        }
    }
    Some((x.unwrap_or(0.0), y.unwrap_or(0.0)))
}

/// 统一的多遍重复与激光头起点改写（仅用于 MOSS 自身生成的绝对坐标 `G90` 刀路，绝不用于上传 G-code）：
/// - `head_origin == None`：保持既有逐字节输出（`passes <= 1` 原样返回；`passes > 1` 按文件内 `G92` 原点遍间回起点，结尾 `M5\nM2\n`）；
/// - `head_origin == Some((sx, sy))`：首遍把 `G92 X0 Y0 Z0` 改写为 `G92 X{sx:.3} Y{sy:.3} Z0`，
///   遍间回到 `(sx, sy)`，最终关光并 `G0 X{sx:.3} Y{sy:.3}` 回到起点后再 `M2`。
pub fn repeat_at_head(
    program: &str,
    passes: u32,
    head_origin: Option<(f64, f64)>,
) -> Result<String, String> {
    let passes = passes.max(1);
    match head_origin {
        None => {
            if passes <= 1 {
                return Ok(program.to_owned());
            }
            let origin = program
                .lines()
                .find_map(parse_g92_xy_line)
                .unwrap_or((0.0, 0.0));
            let return_to_origin = if origin.0.abs() < 1e-6 && origin.1.abs() < 1e-6 {
                "M5\nG90\nG0 X0 Y0\n".to_owned()
            } else {
                format!("M5\nG90\nG0 X{:.3} Y{:.3}\n", origin.0, origin.1)
            };
            let mut result = String::with_capacity(program.len() * passes as usize + 64);
            for pass in 0..passes {
                if pass > 0 {
                    result.push_str(&return_to_origin);
                }
                for line in program.lines() {
                    if line.trim() == "M2" || (pass > 0 && line.trim().starts_with("G92 ")) {
                        continue;
                    }
                    result.push_str(line);
                    result.push('\n');
                }
            }
            result.push_str("M5\nM2\n");
            Ok(result)
        }
        Some(raw) => {
            if passes <= 1 {
                return place_at_head(program, raw.0, raw.1);
            }
            const ORIGIN: &str = "G92 X0 Y0 Z0";
            let (sx, sy) = normalize_head_origin(raw)?;
            if !program.contains(ORIGIN) {
                return Err("生成的 G-code 缺少原点设定".into());
            }
            let g92_line = format!("G92 X{sx:.3} Y{sy:.3} Z0");
            let return_between = format!("M5\nG90\nG0 X{sx:.3} Y{sy:.3}\n");
            let mut result = String::with_capacity(program.len() * passes as usize + 96);
            for pass in 0..passes {
                if pass > 0 {
                    result.push_str(&return_between);
                }
                let mut replaced_g92 = false;
                for line in program.lines() {
                    let trimmed = line.trim();
                    if trimmed == "M2" {
                        continue;
                    }
                    if pass > 0 && trimmed.starts_with("G92 ") {
                        continue;
                    }
                    if pass == 0 && !replaced_g92 && trimmed == ORIGIN {
                        result.push_str(&g92_line);
                        result.push('\n');
                        replaced_g92 = true;
                        continue;
                    }
                    result.push_str(line);
                    result.push('\n');
                }
            }
            result.push_str(&format!("M5\nG0 X{sx:.3} Y{sy:.3}\nM2\n"));
            Ok(result)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub feed_rate: Option<f64>,
    pub power: Option<f64>,
    pub rapid: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimeEstimate {
    pub estimated_seconds: f64,
    pub estimated_minutes: f64,
    pub laser_seconds: f64,
    pub non_laser_seconds: f64,
    pub laser_distance_mm: f64,
    pub non_laser_distance_mm: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WriterOptions {
    pub width_mm: f64,
    pub height_mm: f64,
    pub power: i32,
    pub feed_rate: i32,
    pub auto_close: bool,
    pub laser_mode: &'static str,
    pub power_scale: Option<i32>,
}

#[cfg(test)]
mod tests;
