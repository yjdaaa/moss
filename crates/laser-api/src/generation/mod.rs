//! 预览生成：文字、画板、图片 / G-code 上传三条链路，共用的请求选项解析与幅面换算。

use super::*;

mod draw;
mod draw_layers;
mod image_upload;
mod options;
mod shapes;
mod text;

#[derive(Default, Clone, Copy)]
pub(crate) struct GenerationCaches<'a> {
    pub(crate) twin_bundle: Option<&'a crate::twin_bundle_cache::TwinBundleCache>,
    pub(crate) raster_dag: Option<&'a crate::raster_dag_cache::RasterDagCache>,
    pub(crate) image_roots: &'a [std::path::PathBuf],
}

pub(crate) struct GeneratedArtifacts {
    pub(crate) artifacts: serde_json::Map<String, serde_json::Value>,
    pub(crate) pending_gcode: Option<crate::gcode_materializer::PendingGcodeJob>,
}

/// 解析图片 / 画板请求的可选 `origin`（对刀起点）：
/// 省略、null 或空串默认为 `LowerLeft`（绝不跟随全局文字起点 `laser_text_origin`），
/// 非字符串或除 `center` / `lower_left` 外的任何值均返回 400。
pub(super) fn parse_pattern_origin(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<laser_core::engine::TextOrigin, String> {
    match object.get("origin") {
        None | Some(serde_json::Value::Null) => Ok(laser_core::engine::TextOrigin::LowerLeft),
        Some(serde_json::Value::String(s)) if s.trim().is_empty() => {
            Ok(laser_core::engine::TextOrigin::LowerLeft)
        }
        Some(serde_json::Value::String(s)) => laser_core::engine::TextOrigin::parse(Some(s)),
        Some(_) => Err("origin 只能是 center / lower_left".into()),
    }
}

/// 计算激光头在图案机器坐标系中的位置：
/// - `LowerLeft` → `None`（保持旧 `G92 X0 Y0 Z0` 与结尾格式逐字节一致）；
/// - `Center` → `Some((left_overscan_mm + width_mm / 2.0, height_mm / 2.0))`，
///   即用户看到的图案正中心（不含过扫描滑行区）。
pub(super) fn pattern_head_origin(
    origin: laser_core::engine::TextOrigin,
    width_mm: f64,
    height_mm: f64,
    left_overscan_mm: f64,
) -> Option<(f64, f64)> {
    match origin {
        laser_core::engine::TextOrigin::LowerLeft => None,
        laser_core::engine::TextOrigin::Center => {
            Some((left_overscan_mm + width_mm / 2.0, height_mm / 2.0))
        }
    }
}

/// 输出以激光头起点为零点的 `frame_mm`：
/// - `LowerLeft`：`0..width_mm + lower_left_extra_x`、`0..height_mm`（与旧输出逐字节一致）；
/// - `Center`：`-width_mm/2..+width_mm/2`、`-height_mm/2..+height_mm/2`（用户看到的图案范围，不含过扫描）。
pub(super) fn pattern_frame_mm(
    origin: laser_core::engine::TextOrigin,
    width_mm: f64,
    height_mm: f64,
    lower_left_extra_x: f64,
) -> serde_json::Value {
    match origin {
        laser_core::engine::TextOrigin::LowerLeft => serde_json::json!({
            "min_x": 0.0,
            "max_x": width_mm + lower_left_extra_x,
            "min_y": 0.0,
            "max_y": height_mm,
        }),
        laser_core::engine::TextOrigin::Center => serde_json::json!({
            "min_x": -width_mm / 2.0,
            "max_x": width_mm / 2.0,
            "min_y": -height_mm / 2.0,
            "max_y": height_mm / 2.0,
        }),
    }
}

/// 解析可选的后台延迟物化开关（`defer_gcode`，默认 `false`，非布尔报错 400）。
pub(super) fn parse_defer_gcode(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<bool, String> {
    match object.get("defer_gcode") {
        None | Some(serde_json::Value::Null) => Ok(false),
        Some(serde_json::Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err("defer_gcode 必须是 true 或 false".into()),
    }
}

#[cfg(test)]
pub(crate) use draw::generate_draw_artifacts;
pub(crate) use draw::generate_draw_artifacts_with_caches;
pub(crate) use image_upload::generate_image_or_gcode_artifacts_with_caches;
use options::{MachineMotion, ParsedFill, cut_options_json, fill_options_json, parse_path_options};
pub(crate) use options::{
    cut_feed_exceeds_max_rate_warning, effective_max_rate_mm_per_min,
    feed_exceeds_max_rate_warning, frame_hull_json, frame_hull_points_json, merge_layer_options,
    parse_cut_options, parse_feed_exceeds_max_rate_error, parse_fill_options, parse_machine_motion,
    parse_scan_offset_table, scan_gcode_active_laser_feeds, time_estimate_json,
};
pub(crate) use text::generate_text_artifacts;

/// 画板光栅每像素对应的物理尺寸与工作区上限（见 safety.md §4）。
const DRAW_PIXEL_MM: f64 = 0.1;

/// 图片任务默认机器幅面（翼宿 V1.0，`docs/laser/hardware-bom.md`）；请求可用 `work_area_width_mm` /
/// `work_area_height_mm` 传入连接检查读到的实际行程（上限 `MAX_WORK_AREA_MM`）。发送前另按固件行程复核。
pub(crate) const MACHINE_WORK_AREA_MM: f64 = laser_device::DEFAULT_WORK_AREA_MM;
const MAX_WORK_AREA_MM: f64 = 2000.0;

/// 解析可选的显式幅面覆盖（手填值）：省略或 null 返回 `Ok(None)`，显式给出则经 `(0, 2000]` 校验。
pub(crate) fn parse_optional_work_area_override(
    value: Option<&serde_json::Value>,
    field: &str,
) -> Result<Option<f64>, String> {
    match value {
        None | Some(serde_json::Value::Null) => Ok(None),
        other => parse_work_area_mm(other, field).map(Some),
    }
}

/// 解析画板 `work_area_width_mm` / `work_area_height_mm`：缺省或 null 用默认 100 mm；
/// 显式给出时必须是 `(0, 2000]` 内的有限数字，非数字、非正数、非有限数或超上限直接报错（HTTP 400），不静默回退。
pub(crate) fn parse_work_area_mm(
    value: Option<&serde_json::Value>,
    field: &str,
) -> Result<f64, String> {
    let number = match value {
        None | Some(serde_json::Value::Null) => return Ok(MACHINE_WORK_AREA_MM),
        Some(serde_json::Value::Number(num)) => num.as_f64().ok_or_else(|| {
            format!("{field} 必须是大于 0 且不超过 {MAX_WORK_AREA_MM:.0} mm 的有限数字")
        })?,
        Some(serde_json::Value::String(text)) => text.trim().parse::<f64>().map_err(|_| {
            format!("{field} 必须是大于 0 且不超过 {MAX_WORK_AREA_MM:.0} mm 的有限数字")
        })?,
        Some(_) => {
            return Err(format!(
                "{field} 必须是大于 0 且不超过 {MAX_WORK_AREA_MM:.0} mm 的有限数字"
            ));
        }
    };
    if !number.is_finite() || number <= 0.0 || number > MAX_WORK_AREA_MM {
        return Err(format!(
            "{field} 必须是大于 0 且不超过 {MAX_WORK_AREA_MM:.0} mm 的有限数字"
        ));
    }
    Ok(number)
}

/// 请求省略 `work_area_*` 时优先取握手记忆的固件行程（同样经过 `parse_work_area_mm` 上限校验），无记录时回退默认 100 mm。
pub(crate) fn parse_work_area_mm_or(
    value: Option<&serde_json::Value>,
    field: &str,
    remembered_mm: Option<f64>,
) -> Result<f64, String> {
    match value {
        None | Some(serde_json::Value::Null) => match remembered_mm {
            Some(rem) => parse_work_area_mm(Some(&serde_json::json!(rem)), field),
            None => Ok(MACHINE_WORK_AREA_MM),
        },
        other => parse_work_area_mm(other, field),
    }
}

/// 统计 G-code 非空行数（单遍零分配扫描，供前端工作台直接展示总行数而无需静默拉取数十 MB 全文）。
pub(super) fn gcode_line_count(text: &str) -> usize {
    text.lines().filter(|line| !line.trim().is_empty()).count()
}

/// 仅解析图片头读取宽高像素（不解压缩整图与不转 RGBA8，供纯矢量 / 多图层画板排版使用）。
pub(super) fn decode_image_dimensions(bytes: &[u8]) -> Result<(u32, u32), String> {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("图像加载失败: {e}"))?
        .into_dimensions()
        .map_err(|e| format!("图像加载失败: {e}"))
}

/// 解码并按照片自带的旋转标记（EXIF）摆正：手机竖拍的 JPEG 像素是横存的，
/// 浏览器缩略图会自动摆正，这里不摆正就会刻成躺着的。
pub(super) fn decode_upright(bytes: &[u8]) -> image::ImageResult<image::DynamicImage> {
    use image::ImageDecoder as _;
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()?
        .into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut decoded = image::DynamicImage::from_decoder(decoder)?;
    decoded.apply_orientation(orientation);
    Ok(decoded)
}

/// 为生成产物分配进程内唯一 ID（时间戳 + 纳秒 + PID + 单调序号，避免高并发或 Windows 粗粒度时钟文件名碰撞）。
pub(super) fn next_artifact_id(prefix: &str) -> String {
    static ARTIFACT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let seq = ARTIFACT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!(
        "{prefix}-{}-{nanos}-{}-{seq}",
        unix_seconds(),
        std::process::id()
    )
}

/// 快速编码灰度 `FlatGrid` 为无滤波 PNG 字节（供内容寻址原图快照原子落盘）。
pub(super) fn encode_fast_gray_png_bytes(
    grid: &laser_core::raster::FlatGrid,
) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let mut out = Vec::with_capacity(grid.data.len() / 2 + 256);
    let encoder =
        PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::NoFilter);
    encoder
        .write_image(
            &grid.data,
            grid.width as u32,
            grid.height as u32,
            image::ExtendedColorType::L8,
        )
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// 快速写 RGBA PNG（跳过逐行自适应滤波评估，视觉完全一致）。
pub(super) fn save_fast_rgba_png(
    img: &image::RgbaImage,
    path: &std::path::Path,
) -> Result<(), String> {
    use image::ImageEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let writer = std::io::BufWriter::new(file);
    let encoder = PngEncoder::new_with_quality(writer, CompressionType::Fast, FilterType::NoFilter);
    encoder
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| e.to_string())
}

/// 图片横向扫描每侧过扫描（mm），尺寸换算会为它留出余量
const IMAGE_OVERSCAN_MM: f64 = 1.0;

/// 文字放进木牌时四周默认留边（mm）
const TEXT_BOARD_MARGIN_MM: f64 = 2.0;

/// 发送前按固件报告的机器行程复核任务范围（2026-11-06）。
/// 任务以开始时激光头所在位置为原点（生成的 G-code 以 `G92 X0 Y0` 开头），因此只比较刀路走过的
/// 宽、高是否超过 X/Y 行程——超过时无论从哪里开始都会撞到行程尽头，直接拒绝、不连接后续发送。
/// 固件没报告行程（`$130/$131` 与 `$CD` 都没有）时跳过本项，由 `soft_limit_preflight_warning` 提示风险。
/// 行程已知但文件含机床坐标、回参考点、点动 / 回零或中途切换坐标系、无法从文件得知范围时，只有固件
/// 软限位确认开启（`$20=1`）才交给软限位，未开启或状态未知一律拒发（2026-12-11）。
pub(crate) fn check_job_fits_machine(
    gcode: &str,
    limits: &laser_device::MachineLimits,
) -> Result<(), String> {
    if limits.x_travel_mm.is_none() && limits.y_travel_mm.is_none() {
        return Ok(());
    }
    let extents = match laser_core::gcode::motion_extents(gcode) {
        Ok(Some(extents)) => extents,
        Ok(None) => return Ok(()),
        Err(_) if limits.soft_limits_enabled == Some(true) => return Ok(()),
        Err(reason) => {
            let soft = if limits.soft_limits_enabled == Some(false) {
                "固件软限位未开启"
            } else {
                "固件软限位状态未知"
            };
            return Err(format!(
                "{reason}，且{soft}，越界无法被拦截，已拒绝发送；请去掉这类指令后重新生成预览，或在固件开启软限位（$20=1）"
            ));
        }
    };
    const TOLERANCE_MM: f64 = 0.01;
    let over = |size: f64, travel: Option<f64>| travel.is_some_and(|t| size > t + TOLERANCE_MM);
    if over(extents.width(), limits.x_travel_mm) || over(extents.height(), limits.y_travel_mm) {
        let fmt = |travel: Option<f64>| travel.map_or("未知".to_owned(), |t| format!("{t:.0}"));
        let mut excess = Vec::new();
        if let Some(tx) = limits.x_travel_mm
            && extents.width() > tx + TOLERANCE_MM
        {
            excess.push(format!("X 轴超出 {:.1} mm", extents.width() - tx));
        }
        if let Some(ty) = limits.y_travel_mm
            && extents.height() > ty + TOLERANCE_MM
        {
            excess.push(format!("Y 轴超出 {:.1} mm", extents.height() - ty));
        }
        return Err(format!(
            "任务范围 {:.1} × {:.1} mm 超出机器行程 {} × {} mm（{}），已拒绝发送；请缩小尺寸后重新生成预览",
            extents.width(),
            extents.height(),
            fmt(limits.x_travel_mm),
            fmt(limits.y_travel_mm),
            excess.join("，"),
        ));
    }
    Ok(())
}

/// r66（I1）：固件未完整报告 X/Y 行程时 `check_job_fits_machine` 照旧放行，但若软限位确认未开启或状态未知，
/// 生成风险提示带进发送结果（不阻断发送）。
pub(crate) fn soft_limit_preflight_warning(limits: &laser_device::MachineLimits) -> Option<String> {
    if limits.x_travel_mm.is_some() && limits.y_travel_mm.is_some() {
        return None;
    }
    match limits.soft_limits_enabled {
        Some(true) => None,
        Some(false) => Some("固件未报告行程且软限位未开启，越界不会被拦截".to_owned()),
        None => Some("固件未报告行程且软限位状态未知，越界可能不会被拦截".to_owned()),
    }
}

/// r66（I2）：仅在回零已开启、轴行程已知、机械坐标范围方向明确且拿到了起点 `MPos` 时，
/// 按 `起点 MPos + 刀路相对范围` 估算是否会撞到行程尽头；只返回警告，绝不拒绝发送。
pub(crate) fn estimate_mpos_travel_warning(
    gcode: &str,
    origin_mpos: Option<(f64, f64, f64)>,
    limits: &laser_device::MachineLimits,
    features: Option<&laser_device::MachineFeatures>,
) -> Option<String> {
    let (ox, oy, _) = origin_mpos?;
    let Ok(Some(extents)) = laser_core::gcode::motion_extents(gcode) else {
        return None;
    };
    const TOLERANCE_MM: f64 = 0.05;

    let axis_bounds = |axis: &'static str, origin: f64| -> Option<(f64, f64)> {
        let travel = match axis {
            "X" => limits.x_travel_mm,
            "Y" => limits.y_travel_mm,
            _ => None,
        }
        .filter(|t| t.is_finite() && *t > 0.0)?;
        if let Some(feat) = features {
            let homing = match axis {
                "X" => feat.x_homing.as_ref(),
                "Y" => feat.y_homing.as_ref(),
                _ => None,
            }?;
            if homing.cycle.unwrap_or(1) <= 0 {
                return None;
            }
            let mpos_mm = homing.mpos_mm?;
            let pos_dir = homing.positive_direction?;
            Some(if pos_dir {
                (mpos_mm - travel, mpos_mm)
            } else {
                (mpos_mm, mpos_mm + travel)
            })
        } else {
            if limits.homing_enabled != Some(true) {
                return None;
            }
            let mask = limits.homing_dir_mask?;
            let bit = if axis == "X" { 1u8 } else { 2u8 };
            let negative_home = (mask & bit) != 0;
            // 标准 GRBL 回零后机械坐标在 [-travel, 0] 内；仅当 $23 设为负向回零且当前 MPos 已处于正区间（HOMING_FORCE_SET_ORIGIN）时取 [0, travel]
            if negative_home && origin > TOLERANCE_MM {
                Some((0.0, travel))
            } else {
                Some((-travel, 0.0))
            }
        }
    };

    let mut overflow_parts = Vec::new();
    for (axis, neg_dir, pos_dir, origin, rel_min, rel_max) in [
        ("X", "左", "右", ox, extents.min_x, extents.max_x),
        ("Y", "下", "上", oy, extents.min_y, extents.max_y),
    ] {
        let Some((bound_min, bound_max)) = axis_bounds(axis, origin) else {
            continue;
        };
        let reach_min = origin + rel_min;
        let reach_max = origin + rel_max;
        let neg_short = (bound_min - reach_min).max(0.0);
        let pos_short = (reach_max - bound_max).max(0.0);
        if neg_short > TOLERANCE_MM || pos_short > TOLERANCE_MM {
            let mut shorts = Vec::new();
            if neg_short > TOLERANCE_MM {
                shorts.push(format!("向{neg_dir}差 {neg_short:.1} mm"));
            }
            if pos_short > TOLERANCE_MM {
                shorts.push(format!("向{pos_dir}差 {pos_short:.1} mm"));
            }
            overflow_parts.push(format!(
                "{axis} 轴预计走到 {reach_min:.1} ~ {reach_max:.1} mm（机械坐标范围 {bound_min:.0} ~ {bound_max:.0} mm，{}）",
                shorts.join("、")
            ));
        }
    }
    (!overflow_parts.is_empty()).then(|| {
        format!(
            "按当前机械坐标估算，{}，可能撞到行程尽头，请核对起点位置",
            overflow_parts.join("；")
        )
    })
}

/// 可选的正数尺寸：缺省、null、空串或 0 表示“自动”。
fn optional_positive_mm(
    value: Option<&serde_json::Value>,
    field: &str,
) -> Result<Option<f64>, String> {
    let number = match value {
        None | Some(serde_json::Value::Null) => return Ok(None),
        Some(serde_json::Value::String(text)) if text.trim().is_empty() => return Ok(None),
        Some(serde_json::Value::String(text)) => text
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("{field} 必须是数字"))?,
        Some(other) => other
            .as_f64()
            .ok_or_else(|| format!("{field} 必须是数字"))?,
    };
    if !number.is_finite() || number < 0.0 {
        return Err(format!("{field} 必须是不小于 0 的数字"));
    }
    Ok((number > 0.0).then_some(number))
}

/// 自动缩小时每边留出的余量（2026-11-26 r71，用户“最好不要拉满行程，留点余空”）：该轴行程的 2%，至少 2 mm。
/// 只用于“放不下才等比缩小”；能放下的不因余量缩小，用户填的尺寸也不受影响。
pub(crate) fn auto_fit_margin_mm(axis_mm: f64) -> f64 {
    (axis_mm * 0.02).max(2.0)
}

fn parse_draw_frame(
    value: &serde_json::Value,
    field: &str,
) -> Result<(f64, f64, f64, f64), String> {
    let map = value
        .as_object()
        .ok_or_else(|| format!("{field} 必须是对象：{{x, y, width, height}}"))?;
    if let Some(unknown) = map
        .keys()
        .find(|k| !matches!(k.as_str(), "x" | "y" | "width" | "height"))
    {
        return Err(format!("{field} 不支持字段 {unknown}"));
    }
    let num = |key: &str| -> Result<f64, String> {
        map.get(key)
            .and_then(serde_json::Value::as_f64)
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("{field}.{key} 必须是有限数字"))
    };
    let (x, y, w, h) = (num("x")?, num("y")?, num("width")?, num("height")?);
    if w <= 0.0 || h <= 0.0 {
        return Err(format!("{field} 的 width 和 height 必须大于 0"));
    }
    Ok((x, y, w, h))
}

fn parse_image_frame(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<Option<(f64, f64)>, String> {
    object
        .get("image_frame")
        .filter(|v| !v.is_null())
        .map(|frame| parse_draw_frame(frame, "image_frame").map(|(_, _, w, h)| (w, h)))
        .transpose()
}

fn rotate_canvas_point(px: f64, py: f64, cx: f64, cy: f64, angle: f64) -> (f64, f64) {
    if angle.abs() < 1e-12 {
        return (px, py);
    }
    let (sin, cos) = angle.sin_cos();
    let (dx, dy) = (px - cx, py - cy);
    (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos)
}

/// 计算 `scene_json` 里参与加工的元素在画板坐标系下的外接宽高（排除已删除、完全透明与参考底图）。
/// 用于直接传 `scene_json` 但未附 `image_frame` 的光栅 / 轮廓请求；若场景中没有任何带几何尺寸的元素则返回 `None`。
pub(super) fn scene_canvas_bounds(elements: &[serde_json::Value]) -> Option<(f64, f64)> {
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    let mut found = false;

    for el in elements {
        if !crate::sketch::is_active_scene_element(el) {
            continue;
        }
        let x = el.get("x").and_then(serde_json::Value::as_f64);
        let y = el.get("y").and_then(serde_json::Value::as_f64);
        let angle = el
            .get("angle")
            .and_then(serde_json::Value::as_f64)
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);

        if let Some(points) = el.get("points").and_then(serde_json::Value::as_array)
            && !points.is_empty()
        {
            let ox = x.filter(|v| v.is_finite()).unwrap_or(0.0);
            let oy = y.filter(|v| v.is_finite()).unwrap_or(0.0);
            let mut pts = Vec::with_capacity(points.len());
            let (mut p_min_x, mut p_min_y, mut p_max_x, mut p_max_y) = (
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            );
            for pt in points {
                let Some(pair) = pt.as_array() else {
                    continue;
                };
                let (Some(dx), Some(dy)) = (
                    pair.first()
                        .and_then(serde_json::Value::as_f64)
                        .filter(|v| v.is_finite()),
                    pair.get(1)
                        .and_then(serde_json::Value::as_f64)
                        .filter(|v| v.is_finite()),
                ) else {
                    continue;
                };
                let (px, py) = (ox + dx, oy + dy);
                p_min_x = p_min_x.min(px);
                p_min_y = p_min_y.min(py);
                p_max_x = p_max_x.max(px);
                p_max_y = p_max_y.max(py);
                pts.push((px, py));
            }
            if !pts.is_empty() {
                let (cx, cy) = ((p_min_x + p_max_x) / 2.0, (p_min_y + p_max_y) / 2.0);
                for (px, py) in pts {
                    let (rx, ry) = rotate_canvas_point(px, py, cx, cy, angle);
                    min_x = min_x.min(rx);
                    min_y = min_y.min(ry);
                    max_x = max_x.max(rx);
                    max_y = max_y.max(ry);
                }
                found = true;
            }
            continue;
        }

        let (Some(raw_w), Some(raw_h)) = (
            el.get("width")
                .and_then(serde_json::Value::as_f64)
                .filter(|v| v.is_finite()),
            el.get("height")
                .and_then(serde_json::Value::as_f64)
                .filter(|v| v.is_finite()),
        ) else {
            continue;
        };
        if raw_w.abs() <= 0.0 && raw_h.abs() <= 0.0 {
            continue;
        }
        let ox = x.filter(|v| v.is_finite()).unwrap_or(0.0);
        let oy = y.filter(|v| v.is_finite()).unwrap_or(0.0);
        let x0 = if raw_w >= 0.0 { ox } else { ox + raw_w };
        let y0 = if raw_h >= 0.0 { oy } else { oy + raw_h };
        let (w, h) = (raw_w.abs(), raw_h.abs());
        let (cx, cy) = (x0 + w / 2.0, y0 + h / 2.0);
        for (px, py) in [(x0, y0), (x0 + w, y0), (x0 + w, y0 + h), (x0, y0 + h)] {
            let (rx, ry) = rotate_canvas_point(px, py, cx, cy, angle);
            min_x = min_x.min(rx);
            min_y = min_y.min(ry);
            max_x = max_x.max(rx);
            max_y = max_y.max(ry);
        }
        found = true;
    }

    if !found
        || !min_x.is_finite()
        || !min_y.is_finite()
        || !max_x.is_finite()
        || !max_y.is_finite()
    {
        return None;
    }
    let w = (max_x - min_x).max(1.0);
    let h = (max_y - min_y).max(1.0);
    Some((w, h))
}

/// 解析非矢量路径（光栅 / 轮廓 / 矢量回退光栅）的画板外框（画板单位）与留空时的真实毫米尺寸：
/// - 返回 `(canvas_extent, native_mm)`；
/// - `canvas_extent` 优先取前端 `image_frame`（含描边留白），其次取 `scene_json` 元素外框；两者皆无（纯图旧请求）为 `None`；
/// - 填了宽或高时仍返回 `canvas_extent`（供回传真实 `canvas_mm_per_unit`），但 `native_mm` 为 `None` 以保持显式尺寸算法不变。
pub(super) fn resolve_draw_canvas_sizing(
    object: &serde_json::Map<String, serde_json::Value>,
    sketch: Option<&crate::sketch::SketchGeometry>,
    image_frame: Option<(f64, f64)>,
    mode: &str,
    width_given: Option<f64>,
    height_given: Option<f64>,
) -> Result<(Option<(f64, f64)>, Option<(f64, f64)>), String> {
    if mode == "vector" {
        return Ok((None, None));
    }
    let parsed_scene: serde_json::Value;
    let elements: &[serde_json::Value] = match object.get("scene_json") {
        Some(serde_json::Value::String(raw)) => {
            parsed_scene =
                serde_json::from_str(raw).map_err(|e| format!("scene_json 解析失败: {e}"))?;
            parsed_scene
                .get("elements")
                .unwrap_or(&parsed_scene)
                .as_array()
                .map_or(&[], Vec::as_slice)
        }
        Some(scene) => scene
            .get("elements")
            .unwrap_or(scene)
            .as_array()
            .map_or(&[], Vec::as_slice),
        None => &[],
    };
    let extent = image_frame.or_else(|| scene_canvas_bounds(elements));
    if width_given.is_some() || height_given.is_some() {
        return Ok((extent, None));
    }
    let imported_unit = if let Some(sketch) = sketch {
        sketch.vector_unit_mm
    } else {
        crate::sketch::imported_unit_mm(elements)?
    };
    let Some((w, h)) = extent else {
        return Ok((None, None));
    };
    let unit = imported_unit.unwrap_or(crate::sketch::DEFAULT_VECTOR_UNIT_MM);
    Ok((Some((w, h)), Some((w * unit, h * unit))))
}

/// 手填尺寸按导出像素比例放入指定框，超出可用范围直接拒绝。
/// 留空时用导入原尺寸或每像素 0.1 mm，超出时按扣掉过扫描的可用范围留边缩小。
pub(crate) fn draw_target_size_mm(
    (img_w, img_h): (u32, u32),
    native_mm: Option<(f64, f64)>,
    width: Option<f64>,
    height: Option<f64>,
    usable: (f64, f64),
    machine: (f64, f64),
) -> Result<(f64, f64, bool), String> {
    let (w, h) = (f64::from(img_w), f64::from(img_h));
    let (usable_w, usable_h) = usable;
    let mut auto_fitted = false;
    let (target_w, target_h) = match (width, height) {
        (Some(tw), Some(th)) => {
            let scale = (tw / w).min(th / h);
            (w * scale, h * scale)
        }
        (Some(tw), None) => (tw, tw * h / w),
        (None, Some(th)) => (th * w / h, th),
        (None, None) => {
            let (nw, nh) = native_mm.unwrap_or((w * DRAW_PIXEL_MM, h * DRAW_PIXEL_MM));
            if !nw.is_finite() || !nh.is_finite() {
                return Err("image_frame 换算的成品尺寸超出范围".into());
            }
            if nw > usable_w + 1e-9 || nh > usable_h + 1e-9 {
                auto_fitted = true;
                // 不拉满行程：四周各留 auto_fit_margin_mm（r71）
                let fit_w = (usable_w - 2.0 * auto_fit_margin_mm(machine.0)).max(usable_w * 0.5);
                let fit_h = (usable_h - 2.0 * auto_fit_margin_mm(machine.1)).max(usable_h * 0.5);
                let scale = (fit_w / nw).min(fit_h / nh);
                (nw * scale, nh * scale)
            } else {
                (nw, nh)
            }
        }
    };
    if target_w > usable_w + 1e-9 || target_h > usable_h + 1e-9 {
        return Err(format!(
            "成品尺寸 {target_w:.1} × {target_h:.1} mm 超出工作区（机器幅面 {:.0} × {:.0} mm，可放图案最大 {usable_w:.1} × {usable_h:.1} mm），请减小宽或高",
            machine.0, machine.1
        ));
    }
    if target_w < DRAW_PIXEL_MM || target_h < DRAW_PIXEL_MM {
        return Err("成品尺寸太小，宽和高都至少 0.1 mm".into());
    }
    Ok((target_w, target_h, auto_fitted))
}

pub(crate) fn next_workflow_id() -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("wf-{}-{seq}", unix_seconds())
}

#[cfg(test)]
mod decode_dimensions_tests {
    use super::decode_image_dimensions;

    fn valid_png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(8, 4, image::Rgba([10, 20, 30, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    /// 仅读图头：头部合法但像素数据损坏时仍能取到宽高（文档 §3.2 如实声明不校验像素数据）；
    /// 完整解码才会暴露损坏，无法识别的字节则在头部阶段就被拒绝。
    #[test]
    fn header_only_decode_accepts_corrupt_body_but_full_decode_rejects_it() {
        let png = valid_png();
        // 头部（含 IDAT 块头）完好，压缩的像素数据只留 1 字节、IEND 缺失
        let idat = png.windows(4).position(|w| w == b"IDAT").unwrap();
        let truncated = &png[..idat + 5];
        assert_eq!(decode_image_dimensions(truncated).unwrap(), (8, 4));
        assert!(image::load_from_memory(truncated).is_err());
        assert!(decode_image_dimensions(b"definitely not an image").is_err());
        assert_eq!(decode_image_dimensions(&png).unwrap(), (8, 4));
    }
}

#[cfg(test)]
mod decode_upright_tests {
    use super::decode_upright;

    /// 40×20 的 JPEG，左半黑右半白；`orientation` 非空时插入只含旋转标记的 EXIF 段。
    fn jpeg(orientation: Option<u8>) -> Vec<u8> {
        let img =
            image::GrayImage::from_fn(40, 20, |x, _| image::Luma([if x < 20 { 0 } else { 255 }]));
        let mut out = Vec::new();
        image::DynamicImage::ImageLuma8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut out),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        if let Some(value) = orientation {
            let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
            exif.extend_from_slice(&[value, 0, 0, 0, 0, 0, 0]);
            let len = u16::try_from(exif.len() + 2).unwrap().to_be_bytes();
            let mut segment = vec![0xff, 0xe1, len[0], len[1]];
            segment.extend(exif);
            out.splice(2..2, segment);
        }
        out
    }

    #[test]
    fn phone_portrait_photo_is_rotated_upright_before_engraving() {
        // 标记 6：显示时要顺时针转 90°，左半黑转到上半
        let upright = decode_upright(&jpeg(Some(6))).unwrap().to_luma8();
        assert_eq!(upright.dimensions(), (20, 40));
        assert!(upright.get_pixel(10, 5).0[0] < 40);
        assert!(upright.get_pixel(10, 35).0[0] > 215);

        let plain = decode_upright(&jpeg(None)).unwrap().to_luma8();
        assert_eq!(plain.dimensions(), (40, 20));
        assert!(plain.get_pixel(5, 10).0[0] < 40);
    }
}
