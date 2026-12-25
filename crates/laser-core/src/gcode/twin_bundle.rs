//! 规范二进制数字孪生刀路包（`MTPB` v1）：
//! 将光栅扫描行/像素掩码与矢量段以 4 字节对齐的紧凑小端序二进制流直出给前端 3D 数字孪生，
//! 浏览器 `ArrayBuffer` 零拷贝直建 `Float32Array` / `DataTexture` / WebGL VBO，免去数十 MB 文本解析与 GB 级堆分配。

use super::parse::for_each_word;
use super::preview::tessellate_arc;
use super::raster::{PreparedScanline, RasterWriterOptions};
use crate::raster::{FlatGrid, RasterPlan};

pub const MTPB_MAGIC: &[u8; 4] = b"MTPB";
pub const MTPB_VERSION: u32 = 1;
pub const MTPB_HEADER_BYTES: usize = 96;

pub const MTPB_FLAG_HAS_RASTER: u32 = 1 << 0;
pub const MTPB_FLAG_HAS_VECTOR: u32 = 1 << 1;
pub const MTPB_FLAG_USES_AIR_ASSIST: u32 = 1 << 2;

pub const MTPB_MASK_NONE: u32 = 0;
pub const MTPB_MASK_1BIT: u32 = 1;
pub const MTPB_MASK_U8: u32 = 2;

const DEFAULT_TRAVEL_RATE_MM_MIN: f64 = 3000.0;
const DEFAULT_FEED_RATE_MM_MIN: f64 = 1200.0;
const MAX_AUTO_RASTER_DIM: usize = 4096;
/// 单份 G-code 中圆弧拆分点预算；耗尽后余下的圆弧退化为首尾弦（与预览预算语义一致，但上限放宽以免漏掉大文件的圆弧范围）。
const TWIN_ARC_POINT_BUDGET: usize = 4_000_000;

#[inline]
const fn align4(n: usize) -> usize {
    (n + 3) & !3
}

#[inline]
fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

#[inline]
fn push_f32(out: &mut Vec<u8>, v: f32) {
    out.extend_from_slice(&v.to_le_bytes());
}

#[inline]
fn push_pad4(out: &mut Vec<u8>) {
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

/// 单条光栅物理扫描行元数据（用于 O(log H) 时间/行号定位与 GPU Shader Uniform 更新）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TwinRasterRow {
    pub y_mm: f32,
    pub x_start_mm: f32,
    pub x_end_mm: f32,
    pub cum_sec_start: f32,
    pub cum_sec_end: f32,
    /// 自底向上（`0` = `origin_y_mm`）的掩码行号，与 WebGL `DataTexture`（`flipY=false`）UV 原点一致。
    pub grid_row: u32,
    pub line_start: u32,
    pub line_end: u32,
    pub reverse: bool,
}

/// 光栅层二进制负载（1-bit 位打包或 8-bit 灰度掩码 + 逐行时间/行号表）。
#[derive(Debug, Clone, PartialEq)]
pub struct TwinRasterPayload {
    pub width: u32,
    pub height: u32,
    pub origin_x_mm: f32,
    pub origin_y_mm: f32,
    pub width_mm: f32,
    pub height_mm: f32,
    pub pixel_size_mm: f32,
    pub power_ratio: f32,
    pub feed_rate: f32,
    pub passes: u32,
    pub encoding: u32,
    pub mask_bytes: Vec<u8>,
    pub rows: Vec<TwinRasterRow>,
}

/// 矢量段 SoA（Structure-of-Arrays）紧凑负载。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TwinVectorPayload {
    pub count: u32,
    /// 长度为 `count * 6`：`[x0, y0, z0, x1, y1, z1, ...]`（CNC 毫米坐标）
    pub endpoints: Vec<f32>,
    pub cum_sec: Vec<f32>,
    pub cum_len: Vec<f32>,
    pub line_num: Vec<u32>,
    pub feed_rate: Vec<f32>,
    pub power_u8: Vec<u8>,
    /// `bit 0 = laser_on`, `bit 1 = is_g1`, `bits 2..3 = coolant (0/1=M7/2=M8)`, `bits 4..7 = layer (0..14, 15=none)`
    pub flags_u8: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TwinBundleHeader {
    pub total_lines: u32,
    pub laser_line_count: u32,
    pub uses_air_assist: bool,
    pub power_scale: f32,
    pub bounds: [f32; 6],
    pub total_length_mm: f32,
    pub rapid_length_mm: f32,
    pub cut_length_mm: f32,
    pub estimated_seconds: f32,
    pub cut_seconds: f32,
    pub rapid_seconds: f32,
}

/// 将已构建的头信息、可选光栅负载与可选矢量负载打包为 4 字节对齐的 `MTPB` v1 字节流。
pub fn serialize_twin_bundle(
    header: &TwinBundleHeader,
    raster: Option<&TwinRasterPayload>,
    vector: Option<&TwinVectorPayload>,
) -> Vec<u8> {
    let has_raster = raster.is_some_and(|r| r.width > 0 && r.height > 0 && !r.rows.is_empty());
    let has_vector = vector.is_some_and(|v| v.count > 0);
    let mut flags = 0_u32;
    if has_raster {
        flags |= MTPB_FLAG_HAS_RASTER;
    }
    if has_vector {
        flags |= MTPB_FLAG_HAS_VECTOR;
    }
    if header.uses_air_assist {
        flags |= MTPB_FLAG_USES_AIR_ASSIST;
    }

    let vec_count = if has_vector {
        vector.map_or(0, |v| v.count as usize)
    } else {
        0
    };
    let raster_bytes = if let Some(r) = raster.filter(|_| has_raster) {
        32 + r.rows.len() * 32 + align4(r.mask_bytes.len())
    } else {
        0
    };
    let vec_bytes = if vec_count > 0 {
        vec_count * (6 * 4 + 4 + 4 + 4 + 4) + align4(vec_count) * 2
    } else {
        0
    };

    let mut out = Vec::with_capacity(MTPB_HEADER_BYTES + raster_bytes + vec_bytes);
    out.extend_from_slice(MTPB_MAGIC);
    push_u32(&mut out, MTPB_VERSION);
    push_u32(&mut out, flags);
    push_u32(&mut out, header.total_lines);
    push_u32(&mut out, header.laser_line_count);
    push_f32(&mut out, header.power_scale);
    for &b in &header.bounds {
        push_f32(&mut out, b);
    }
    push_f32(&mut out, header.total_length_mm);
    push_f32(&mut out, header.rapid_length_mm);
    push_f32(&mut out, header.cut_length_mm);
    push_f32(&mut out, header.estimated_seconds);
    push_f32(&mut out, header.cut_seconds);
    push_f32(&mut out, header.rapid_seconds);
    push_u32(&mut out, vec_count as u32);
    if let Some(r) = raster.filter(|_| has_raster) {
        push_u32(&mut out, r.width);
        push_u32(&mut out, r.height);
        push_u32(&mut out, r.rows.len() as u32);
        push_u32(&mut out, r.encoding);
        push_u32(&mut out, r.mask_bytes.len() as u32);
    } else {
        push_u32(&mut out, 0);
        push_u32(&mut out, 0);
        push_u32(&mut out, 0);
        push_u32(&mut out, MTPB_MASK_NONE);
        push_u32(&mut out, 0);
    }
    debug_assert_eq!(out.len(), MTPB_HEADER_BYTES);

    if let Some(r) = raster.filter(|_| has_raster) {
        push_f32(&mut out, r.origin_x_mm);
        push_f32(&mut out, r.origin_y_mm);
        push_f32(&mut out, r.width_mm);
        push_f32(&mut out, r.height_mm);
        push_f32(&mut out, r.pixel_size_mm);
        push_f32(&mut out, r.power_ratio);
        push_f32(&mut out, r.feed_rate);
        push_f32(&mut out, r.passes as f32);
        for row in &r.rows {
            push_f32(&mut out, row.y_mm);
            push_f32(&mut out, row.x_start_mm);
            push_f32(&mut out, row.x_end_mm);
            push_f32(&mut out, row.cum_sec_start);
            push_f32(&mut out, row.cum_sec_end);
            push_u32(&mut out, row.grid_row);
            push_u32(&mut out, row.line_start);
            let packed_end = (row.line_end & 0x7fff_ffff) | (u32::from(row.reverse) << 31);
            push_u32(&mut out, packed_end);
        }
        out.extend_from_slice(&r.mask_bytes);
        push_pad4(&mut out);
    }

    if let Some(v) = vector.filter(|_| has_vector) {
        for &val in &v.endpoints {
            push_f32(&mut out, val);
        }
        for &val in &v.cum_sec {
            push_f32(&mut out, val);
        }
        for &val in &v.cum_len {
            push_f32(&mut out, val);
        }
        for &val in &v.line_num {
            push_u32(&mut out, val);
        }
        for &val in &v.feed_rate {
            push_f32(&mut out, val);
        }
        out.extend_from_slice(&v.power_u8);
        push_pad4(&mut out);
        out.extend_from_slice(&v.flags_u8);
        push_pad4(&mut out);
    }

    out
}

/// 直连光栅二进制包构建上下文（避免长参数列表）。
pub(super) struct RasterBundleContext<'a> {
    pub scanlines: &'a [PreparedScanline],
    pub options: &'a RasterWriterOptions,
    pub passes: u32,
    pub header_lines: usize,
    pub total_gcode_lines: usize,
    pub head_origin: Option<(f64, f64)>,
}

struct RasterMaskInput {
    width: usize,
    height: usize,
    encoding: u32,
    mask_bytes: Vec<u8>,
    default_power_ratio: f32,
    is_grayscale_writer: bool,
}

/// 从二值 `RasterPlan` 水平行程与预处理扫描线直接构建 `MTPB` v1 字节流（零文本解析，~0.15–0.5 ms）。
pub(super) fn encode_binary_raster_bundle_from_plan(
    plan: &RasterPlan,
    grid_width: usize,
    grid_height: usize,
    ctx: &RasterBundleContext<'_>,
) -> Option<Vec<u8>> {
    if grid_width == 0
        || grid_height == 0
        || grid_width > u32::MAX as usize
        || grid_height > u32::MAX as usize
        || ctx.scanlines.is_empty()
        || ctx.scanlines.iter().any(|s| s.is_vertical)
        || plan.selected_axis == "vertical"
    {
        return None;
    }
    let pixel_count = grid_width.checked_mul(grid_height)?;
    let mut mask = vec![0_u8; pixel_count.div_ceil(8)];
    for seg in &plan.horizontal {
        if seg.line >= grid_height {
            continue;
        }
        let dst_row = grid_height - 1 - seg.line;
        let row_off = dst_row * grid_width;
        let lo = seg.start.min(grid_width);
        let hi = seg.end.min(grid_width);
        for col in lo..hi {
            let idx = row_off + col;
            mask[idx >> 3] |= 1_u8 << (idx & 7);
        }
    }
    let scale = f64::from(ctx.options.power_scale.unwrap_or(1000).max(1));
    let default_power_ratio = (f64::from(ctx.options.power.max(0)) / scale).clamp(0.0, 1.0) as f32;
    encode_raster_rows_and_serialize(
        RasterMaskInput {
            width: grid_width,
            height: grid_height,
            encoding: MTPB_MASK_1BIT,
            mask_bytes: mask,
            default_power_ratio,
            is_grayscale_writer: false,
        },
        ctx,
    )
}

/// 从灰度 `FlatGrid` 与功率表直接构建 `MTPB` v1 字节流（8-bit 功率比例掩码）。
pub(super) fn encode_grayscale_raster_bundle_from_grid(
    grid: &FlatGrid,
    power_table: &[i32],
    ctx: &RasterBundleContext<'_>,
) -> Option<Vec<u8>> {
    if grid.width == 0
        || grid.height == 0
        || grid.width > u32::MAX as usize
        || grid.height > u32::MAX as usize
        || ctx.scanlines.is_empty()
        || ctx.scanlines.iter().any(|s| s.is_vertical)
    {
        return None;
    }
    let w = grid.width;
    let h = grid.height;
    let scale = f64::from(ctx.options.power_scale.unwrap_or(1000).max(1));
    let mut mask = vec![0_u8; w.checked_mul(h)?];
    for src_row in 0..h {
        let dst_row = h - 1 - src_row;
        let src_off = src_row * w;
        let dst_off = dst_row * w;
        for col in 0..w {
            let lvl = usize::from(grid.data[src_off + col]);
            let pwr = power_table.get(lvl).copied().unwrap_or(0).max(0);
            if pwr > 0 {
                let ratio = (f64::from(pwr) / scale).clamp(0.0, 1.0);
                mask[dst_off + col] = (ratio * 255.0).round().clamp(1.0, 255.0) as u8;
            }
        }
    }
    let default_power_ratio = (f64::from(ctx.options.power.max(0)) / scale).clamp(0.0, 1.0) as f32;
    encode_raster_rows_and_serialize(
        RasterMaskInput {
            width: w,
            height: h,
            encoding: MTPB_MASK_U8,
            mask_bytes: mask,
            default_power_ratio,
            is_grayscale_writer: true,
        },
        ctx,
    )
}

fn encode_raster_rows_and_serialize(
    mask_input: RasterMaskInput,
    ctx: &RasterBundleContext<'_>,
) -> Option<Vec<u8>> {
    let RasterMaskInput {
        width: w,
        height: h,
        encoding,
        mask_bytes,
        default_power_ratio,
        is_grayscale_writer,
    } = mask_input;
    let scanlines = ctx.scanlines;
    let options = ctx.options;
    let header_lines = ctx.header_lines;
    let total_gcode_lines = ctx.total_gcode_lines;
    let passes = ctx.passes.max(1);
    let scale = f64::from(options.power_scale.unwrap_or(1000).max(1));
    let feed = f64::from(options.feed_rate.max(1));
    let pixel = options.pixel_size_mm;
    let (hx, hy) = ctx.head_origin.map_or((0.0, 0.0), |(x, y)| {
        (super::round_head_3(x), super::round_head_3(y))
    });
    let origin_x = options.overscan_mm + options.origin_offset_mm.0 - hx;
    let origin_y = options.origin_offset_mm.1 - hy;
    let width_mm = w as f64 * pixel;
    let height_mm = h as f64 * pixel;

    let mut rows = Vec::with_capacity(scanlines.len() * passes as usize);
    let mut cur_x = 0.0_f64;
    let mut cur_y = 0.0_f64;
    let mut cum_sec = 0.0_f64;
    let mut cut_sec = 0.0_f64;
    let mut rapid_sec = 0.0_f64;
    let mut cut_len = 0.0_f64;
    let mut rapid_len = 0.0_f64;
    let mut laser_line_count = 0_u32;
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;

    let mut touch = |px: f64, py: f64| {
        if px < min_x {
            min_x = px;
        }
        if px > max_x {
            max_x = px;
        }
        if py < min_y {
            min_y = py;
        }
        if py > max_y {
            max_y = py;
        }
    };

    let mut line_cursor = header_lines as u32;
    for pass in 0..passes {
        if pass > 0 {
            // 与 feedback::repeat_generated 逐行对齐：上遍尾 M5(1) + 遍间 M5/G90/G0 X0 Y0(3) + 去掉 G92 的重复头(header_lines - 1)
            let ret_len = cur_x.hypot(cur_y);
            if ret_len > 1e-6 {
                let dt = ret_len / (DEFAULT_TRAVEL_RATE_MM_MIN / 60.0);
                rapid_len += ret_len;
                rapid_sec += dt;
                cum_sec += dt;
            }
            cur_x = 0.0;
            cur_y = 0.0;
            line_cursor = line_cursor.saturating_add(4 + header_lines.saturating_sub(1) as u32);
        }
        for sl in scanlines {
            let y_mm = sl.fixed_coord - hy;
            let (x_start, x_end) = if sl.reverse {
                (sl.scan_end - hx, sl.scan_start - hx)
            } else {
                (sl.scan_start - hx, sl.scan_end - hx)
            };
            touch(cur_x, cur_y);
            touch(x_start, y_mm);
            touch(x_end, y_mm);

            let rapid_d = (x_start - cur_x).hypot(y_mm - cur_y);
            if rapid_d > 1e-6 {
                let dt = rapid_d / (DEFAULT_TRAVEL_RATE_MM_MIN / 60.0);
                rapid_len += rapid_d;
                rapid_sec += dt;
                cum_sec += dt;
            }
            let row_sec_start = cum_sec;

            let row_burn_len: f64 = sl.runs.iter().map(|&(a, b, _)| (b - a).abs()).sum();
            let row_sweep_len = (x_end - x_start).abs();
            let row_coast_len = (row_sweep_len - row_burn_len).max(0.0);
            let row_burn_t = row_burn_len / (feed / 60.0);
            let row_coast_t = row_coast_len / (feed / 60.0);
            cut_len += row_burn_len;
            rapid_len += row_coast_len;
            cut_sec += row_burn_t;
            rapid_sec += row_coast_t;
            cum_sec += row_burn_t + row_coast_t;

            // 与 append_binary_scanline_bytes / append_grayscale_scanline_bytes 逐行精确对齐
            let row_lines = if is_grayscale_writer {
                let mut count = 2_usize; // G0 + 末尾回退 G1 S0
                if sl.reverse {
                    let mut cursor = sl.scan_end;
                    for &(start, end, _) in sl.runs.iter().rev() {
                        if (cursor - end).abs() > 1e-9 {
                            count += 1;
                        }
                        count += 1;
                        cursor = start;
                    }
                } else {
                    let mut cursor = sl.scan_start;
                    for &(start, end, _) in &sl.runs {
                        if (cursor - start).abs() > 1e-9 {
                            count += 1;
                        }
                        count += 1;
                        cursor = end;
                    }
                }
                count as u32
            } else {
                (sl.runs.len() * 2 + 2) as u32
            };
            let line_start = line_cursor + 1;
            let line_end = line_cursor + row_lines;
            line_cursor = line_end;
            laser_line_count = laser_line_count.saturating_add(sl.runs.len() as u32);

            let grid_row = ((y_mm - origin_y) / pixel)
                .round()
                .clamp(0.0, (h - 1) as f64) as u32;
            rows.push(TwinRasterRow {
                y_mm: y_mm as f32,
                x_start_mm: x_start as f32,
                x_end_mm: x_end as f32,
                cum_sec_start: row_sec_start as f32,
                cum_sec_end: cum_sec as f32,
                grid_row,
                line_start,
                line_end,
                reverse: sl.reverse,
            });
            cur_x = x_end;
            cur_y = y_mm;
        }
    }
    if ctx.head_origin.is_some() {
        touch(0.0, 0.0);
        let ret_len = cur_x.hypot(cur_y);
        if ret_len > 1e-6 {
            let dt = ret_len / (DEFAULT_TRAVEL_RATE_MM_MIN / 60.0);
            rapid_len += ret_len;
            rapid_sec += dt;
            cum_sec += dt;
        }
    }

    let bounds = if min_x.is_finite() {
        [
            min_x as f32,
            max_x as f32,
            min_y as f32,
            max_y as f32,
            0.0,
            0.0,
        ]
    } else {
        [0.0; 6]
    };

    let header = TwinBundleHeader {
        total_lines: total_gcode_lines.max(line_cursor as usize) as u32,
        laser_line_count,
        uses_air_assist: false,
        power_scale: scale as f32,
        bounds,
        total_length_mm: (cut_len + rapid_len) as f32,
        rapid_length_mm: rapid_len as f32,
        cut_length_mm: cut_len as f32,
        estimated_seconds: cum_sec as f32,
        cut_seconds: cut_sec as f32,
        rapid_seconds: rapid_sec as f32,
    };
    let raster = TwinRasterPayload {
        width: w as u32,
        height: h as u32,
        origin_x_mm: origin_x as f32,
        origin_y_mm: origin_y as f32,
        width_mm: width_mm as f32,
        height_mm: height_mm as f32,
        pixel_size_mm: pixel as f32,
        power_ratio: default_power_ratio,
        feed_rate: feed as f32,
        passes,
        encoding,
        mask_bytes,
        rows,
    };
    Some(serialize_twin_bundle(&header, Some(&raster), None))
}

/// 从任意 G-code 文本单遍零分配编译规范二进制刀路包（`MTPB` v1）：
/// - 对纯水平光栅 G-code（含外部上传光栅或重启后缓存未命中）自动折叠为紧凑 `TwinRasterPayload`；
/// - 对矢量、切割、多图层与含圆弧/斜线 G-code 直接产出 4 字节对齐 SoA `TwinVectorPayload`。
///
/// `layer_spans` 为各层的 `(start_prepared_line, end_prepared_line)` 区间（可为空）。
pub fn encode_twin_bundle_from_gcode(
    gcode: &str,
    power_scale: f64,
    layer_spans: &[(usize, usize)],
) -> Vec<u8> {
    let scale = if power_scale.is_finite() && power_scale > 0.0 {
        power_scale
    } else {
        1000.0
    };

    let mut distance_abs = true;
    // 单位换算到 mm（G20 = 25.4）；与 `motion_extents` / `preview_toolpath` 一致，随 G20/G21 模态切换
    let mut unit = 1.0_f64;
    // 模态运动码 0..=3（G0/G1/G2/G3）；G2/G3 在 G17（XY）平面按弦高容差拆成折线
    let mut motion: u8 = 0;
    let mut xy_plane = true;
    let mut arc_budget = TWIN_ARC_POINT_BUDGET;
    // 主轴模式只由 M3/M4 开启；M5/M2/M30 关闭。单独的 `S>0` 绝不点亮激光（对齐 GRBL 与 `motion_segments`）
    let mut spindle: u8 = 0;
    let mut coolant: u8 = 0; // 0=none, 1=M7, 2=M8
    let mut uses_air_assist = false;
    let mut cur_power = 0.0_f64;
    let mut cur_feed = DEFAULT_FEED_RATE_MM_MIN;
    // 物理位置（相对开始点）；`G92` 只改工件原点偏移 (ox, oy, oz)，不改位置，与 `preview_toolpath` / `motion_extents` 同口径
    let mut x = 0.0_f64;
    let mut y = 0.0_f64;
    let mut z = 0.0_f64;
    let (mut ox, mut oy, mut oz) = (0.0_f64, 0.0_f64, 0.0_f64);

    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut min_z = f64::INFINITY;
    let mut max_z = f64::NEG_INFINITY;

    let mut total_len = 0.0_f64;
    let mut rapid_len = 0.0_f64;
    let mut cut_len = 0.0_f64;
    let mut total_sec = 0.0_f64;
    let mut cut_sec = 0.0_f64;
    let mut rapid_sec = 0.0_f64;
    let mut laser_line_count = 0_u32;
    let mut total_lines = 0_u32;
    let mut prepared_idx = 0_usize;
    let mut active_comment_layer: Option<usize> = None;

    // 预估容量，避免反复扩容
    let est_segs = (gcode.len() / 24).clamp(16, 4_000_000);
    let mut vec_payload = TwinVectorPayload {
        count: 0,
        endpoints: Vec::with_capacity(est_segs.min(262_144) * 6),
        cum_sec: Vec::with_capacity(est_segs.min(262_144)),
        cum_len: Vec::with_capacity(est_segs.min(262_144)),
        line_num: Vec::with_capacity(est_segs.min(262_144)),
        feed_rate: Vec::with_capacity(est_segs.min(262_144)),
        power_u8: Vec::with_capacity(est_segs.min(262_144)),
        flags_u8: Vec::with_capacity(est_segs.min(262_144)),
    };

    // 检测是否满足纯水平光栅条件（便于自动折叠为 GPU 光栅掩码）
    let mut raster_eligible = true;
    let mut burn_min_x = f64::INFINITY;
    let mut burn_max_x = f64::NEG_INFINITY;
    let mut burn_min_y = f64::INFINITY;
    let mut burn_max_y = f64::NEG_INFINITY;
    let mut first_burn_power_u8: Option<u8> = None;
    let mut uniform_burn_power = true;

    for raw_line in gcode.lines() {
        total_lines += 1;
        let trimmed = raw_line.trim();
        if trimmed.starts_with(';') && trimmed.len() > 7 {
            let after_semi = trimmed[1..].trim_start();
            if after_semi
                .get(..6)
                .is_some_and(|p| p.eq_ignore_ascii_case("LAYER "))
            {
                active_comment_layer = Some(active_comment_layer.map_or(0, |n| n + 1));
            }
        }

        let mut has_any_word = false;
        let mut is_g92 = false;
        let mut is_g92_reset = false;
        let mut has_g20 = false;
        let mut has_g21 = false;
        let mut word_x: Option<f64> = None;
        let mut word_y: Option<f64> = None;
        let mut word_z: Option<f64> = None;
        let mut word_i: Option<f64> = None;
        let mut word_j: Option<f64> = None;
        let mut word_r: Option<f64> = None;
        let mut word_f: Option<f64> = None;

        if !trimmed.starts_with('$') && !trimmed.starts_with('%') {
            for_each_word(raw_line, |letter, value| {
                if !value.is_finite() {
                    return;
                }
                has_any_word = true;
                match letter {
                    b'G' => {
                        let rounded = value.round();
                        if (value - rounded).abs() < 1e-9 {
                            match rounded as i32 {
                                0 => motion = 0,
                                1 => motion = 1,
                                2 => motion = 2,
                                3 => motion = 3,
                                17 => xy_plane = true,
                                18 | 19 => xy_plane = false,
                                20 => has_g20 = true,
                                21 => has_g21 = true,
                                90 => distance_abs = true,
                                91 => distance_abs = false,
                                92 => is_g92 = true,
                                _ => {}
                            }
                        } else {
                            let tenths = (value * 10.0).round();
                            if (value * 10.0 - tenths).abs() < 1e-6
                                && matches!(tenths as i32, 921 | 922)
                            {
                                is_g92_reset = true;
                            }
                        }
                    }
                    b'M' => {
                        let rounded = value.round();
                        if (value - rounded).abs() >= 1e-9 {
                            return;
                        }
                        let code = rounded as i32;
                        match code {
                            3 => spindle = 3,
                            4 => spindle = 4,
                            // M5 只关主轴；已编程的 S 值保留（GRBL 里之后再 M3/M4 会恢复它）
                            5 => spindle = 0,
                            2 | 30 => {
                                spindle = 0;
                                cur_power = 0.0;
                                coolant = 0;
                            }
                            7 => {
                                coolant = 1;
                                uses_air_assist = true;
                            }
                            8 => {
                                coolant = 2;
                                uses_air_assist = true;
                            }
                            9 => coolant = 0,
                            _ => {}
                        }
                    }
                    b'S' => cur_power = value.max(0.0),
                    b'F' if value > 0.0 => word_f = Some(value),
                    b'X' => word_x = Some(value),
                    b'Y' => word_y = Some(value),
                    b'Z' => word_z = Some(value),
                    b'I' => word_i = Some(value),
                    b'J' => word_j = Some(value),
                    b'R' => word_r = Some(value),
                    _ => {}
                }
            });
        }

        let current_prepared = if has_any_word {
            let cur = prepared_idx;
            prepared_idx += 1;
            Some(cur)
        } else {
            None
        };
        if !has_any_word {
            continue;
        }
        // 单位模式作用于整行（含同行的 F / 坐标 / I J R），所以在读完整行后再换算
        if has_g20 {
            unit = 25.4;
        }
        if has_g21 {
            unit = 1.0;
        }
        if let Some(f) = word_f {
            cur_feed = f * unit;
        }
        let is_arc = matches!(motion, 2 | 3);
        let motion_g1 = motion != 0;

        if is_g92_reset {
            (ox, oy, oz) = (0.0, 0.0, 0.0);
            continue;
        }
        if is_g92 {
            // G92 Xa：当前位置在新坐标系里记为 a（不论 G90/G91）；不带轴字时按预览口径把当前位置设为原点
            if let Some(v) = word_x {
                ox = x - v * unit;
            }
            if let Some(v) = word_y {
                oy = y - v * unit;
            }
            if let Some(v) = word_z {
                oz = z - v * unit;
            }
            if word_x.is_none() && word_y.is_none() && word_z.is_none() {
                (ox, oy, oz) = (x, y, z);
            }
            continue;
        }

        let target = |current: f64, origin: f64, value: Option<f64>| match value {
            Some(v) if distance_abs => origin + v * unit,
            Some(v) => current + v * unit,
            None => current,
        };
        let end_x = target(x, ox, word_x);
        let end_y = target(y, oy, word_y);
        let end_z = target(z, oz, word_z);

        // 仅给 I/J 的圆弧（终点省略）是固件接受的整圆写法，同样要画出来
        let arc_without_end = is_arc && (word_i.is_some() || word_j.is_some());
        if word_x.is_some() || word_y.is_some() || word_z.is_some() || arc_without_end {
            // G2/G3 在 G17 平面按预览同一套弦高容差拆成折线；半径无效 / 预算耗尽 / G18、G19 平面退化为首尾弦
            let waypoints = if is_arc && xy_plane {
                tessellate_arc(
                    (x, y),
                    (end_x, end_y),
                    motion == 3,
                    word_r.map(|r| r * unit),
                    (word_i.unwrap_or(0.0) * unit, word_j.unwrap_or(0.0) * unit),
                    &mut arc_budget,
                )
            } else {
                None
            };
            let seg_count = waypoints.as_ref().map_or(1, Vec::len);
            let start_z = z;
            let mut counted_line = false;
            for k in 0..seg_count {
                let (next_x, next_y) = match &waypoints {
                    Some(points) => points[k],
                    None => (end_x, end_y),
                };
                let next_z = if k + 1 == seg_count {
                    end_z
                } else {
                    start_z + (end_z - start_z) * (k + 1) as f64 / seg_count as f64
                };
                let dx = next_x - x;
                let dy = next_y - y;
                let dz = next_z - z;
                let len = (dx * dx + dy * dy + dz * dz).sqrt();
                if len > 1e-6 {
                    let is_cut = cur_power > 0.0 && (spindle == 3 || (spindle == 4 && motion_g1));
                    let power_ratio = if is_cut {
                        (cur_power / scale).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let eff_feed = if motion_g1 {
                        cur_feed
                    } else {
                        DEFAULT_TRAVEL_RATE_MM_MIN
                    };
                    let dt = len / (eff_feed.max(1.0) / 60.0);

                    min_x = min_x.min(x).min(next_x);
                    max_x = max_x.max(x).max(next_x);
                    min_y = min_y.min(y).min(next_y);
                    max_y = max_y.max(y).max(next_y);
                    min_z = min_z.min(z).min(next_z);
                    max_z = max_z.max(z).max(next_z);

                    total_len += len;
                    if is_cut {
                        cut_len += len;
                        cut_sec += dt;
                        if !counted_line {
                            laser_line_count = laser_line_count.saturating_add(1);
                            counted_line = true;
                        }
                        if is_arc || dy.abs() > 1e-4 || dz.abs() > 1e-4 || z.abs() > 1e-4 {
                            raster_eligible = false;
                        } else if raster_eligible {
                            burn_min_x = burn_min_x.min(x).min(next_x);
                            burn_max_x = burn_max_x.max(x).max(next_x);
                            burn_min_y = burn_min_y.min(y);
                            burn_max_y = burn_max_y.max(y);
                        }
                    } else {
                        rapid_len += len;
                        rapid_sec += dt;
                        if dz.abs() > 1e-4 {
                            raster_eligible = false;
                        }
                    }
                    total_sec += dt;

                    let pwr_u8 = if is_cut {
                        let q = (power_ratio * 255.0).round().clamp(1.0, 255.0) as u8;
                        if let Some(prev) = first_burn_power_u8 {
                            if prev != q {
                                uniform_burn_power = false;
                            }
                        } else {
                            first_burn_power_u8 = Some(q);
                        }
                        q
                    } else {
                        0
                    };

                    let layer_idx_nibble: u8 = if !layer_spans.is_empty() {
                        if let Some(p_idx) = current_prepared {
                            layer_spans
                                .iter()
                                .position(|&(s, e)| p_idx >= s && p_idx < e)
                                .unwrap_or_else(|| {
                                    if p_idx < layer_spans[0].0 {
                                        0
                                    } else {
                                        layer_spans.len() - 1
                                    }
                                })
                                .min(14) as u8
                        } else {
                            15
                        }
                    } else if let Some(c_idx) = active_comment_layer {
                        c_idx.min(14) as u8
                    } else {
                        15
                    };

                    let seg_flags = u8::from(is_cut)
                        | (u8::from(motion_g1) << 1)
                        | ((coolant & 0x03) << 2)
                        | ((layer_idx_nibble & 0x0f) << 4);

                    vec_payload.endpoints.extend_from_slice(&[
                        x as f32,
                        y as f32,
                        z as f32,
                        next_x as f32,
                        next_y as f32,
                        next_z as f32,
                    ]);
                    vec_payload.cum_sec.push(total_sec as f32);
                    vec_payload.cum_len.push(total_len as f32);
                    vec_payload.line_num.push(total_lines);
                    vec_payload.feed_rate.push(eff_feed as f32);
                    vec_payload.power_u8.push(pwr_u8);
                    vec_payload.flags_u8.push(seg_flags);
                    vec_payload.count += 1;
                }
                x = next_x;
                y = next_y;
                z = next_z;
            }
        }
    }

    let bounds = if min_x.is_finite() {
        [
            min_x as f32,
            max_x as f32,
            min_y as f32,
            max_y as f32,
            min_z as f32,
            max_z as f32,
        ]
    } else {
        [0.0; 6]
    };
    let header = TwinBundleHeader {
        total_lines,
        laser_line_count,
        uses_air_assist,
        power_scale: scale as f32,
        bounds,
        total_length_mm: total_len as f32,
        rapid_length_mm: rapid_len as f32,
        cut_length_mm: cut_len as f32,
        estimated_seconds: total_sec as f32,
        cut_seconds: cut_sec as f32,
        rapid_seconds: rapid_sec as f32,
    };

    // 纯水平高密度光栅自动折叠为紧凑位图掩码（免传输数百万矢量段）：
    // - 无 `; LAYER` 注释的常规光栅直接折叠；
    // - 来自受信任 `draw_layers` 的单层光栅（`layer_spans.len() == 1`）直接折叠；
    // - 外部上传且自带 `; LAYER` 注释的文件（`layer_spans.is_empty() && active_comment_layer.is_some()`）保留 packed 层号标记，
    //   便于前端按需回退文本提取图层徽章，同时绝不把不可信注释写入后端 `artifacts.layers`。
    if raster_eligible
        && laser_line_count >= 4_000
        && !uses_air_assist
        && layer_spans.len() <= 1
        && (active_comment_layer.is_none() || !layer_spans.is_empty())
        && let Some(raster) = try_fold_vector_into_raster(
            &vec_payload,
            (burn_min_x, burn_max_x, burn_min_y, burn_max_y),
            uniform_burn_power,
            first_burn_power_u8.unwrap_or(200),
        )
    {
        return serialize_twin_bundle(&header, Some(&raster), None);
    }

    serialize_twin_bundle(&header, None, Some(&vec_payload))
}

/// 从已排序去重的物理 Y 坐标序列估算无截断亚微米行距，并校验所有行都能精确吸附到整数网格行（防止 300 DPI 舍入裂纹或非等距矢量误折叠）。
fn estimate_exact_raster_pitch(sorted_ys: &[f64]) -> Option<f64> {
    let mut min_dy = f64::INFINITY;
    for win in sorted_ys.windows(2) {
        let dy = win[1] - win[0];
        if dy > 1e-4 && dy < min_dy {
            min_dy = dy;
        }
    }
    if !(min_dy.is_finite() && (0.02..=2.0).contains(&min_dy)) {
        return None;
    }
    // 300 DPI (0.084667mm) 写出 3 位小数后会交替出现 0.084 与 0.085：先平均单步行距，再用全跨度精化
    let mut sum_dy = 0.0_f64;
    let mut cnt_dy = 0_usize;
    let single_step_cap = min_dy * 1.35;
    for win in sorted_ys.windows(2) {
        let dy = win[1] - win[0];
        if dy > 1e-4 && dy <= single_step_cap {
            sum_dy += dy;
            cnt_dy += 1;
        }
    }
    if cnt_dy == 0 {
        return None;
    }
    let est_step = sum_dy / cnt_dy as f64;
    let y0 = sorted_ys[0];
    let span = sorted_ys[sorted_ys.len() - 1] - y0;
    let approx_steps = span / est_step;
    let rounded_steps = approx_steps.round();
    let refined = if rounded_steps >= 1.0 && (approx_steps - rounded_steps).abs() <= 0.25 {
        span / rounded_steps
    } else {
        est_step
    };
    let fits_grid = |pitch: f64| -> bool {
        if !(0.02..=2.0).contains(&pitch) {
            return false;
        }
        sorted_ys.iter().all(|&y| {
            let pos = (y - y0) / pitch;
            (pos - pos.round()).abs() <= 0.15
        })
    };
    if fits_grid(refined) {
        Some(refined)
    } else if fits_grid(est_step) {
        Some(est_step)
    } else {
        None
    }
}

/// 校验折叠行序是否严格符合「自底向上、每遍 `grid_row` 严格递增且多遍行表逐项一致」的 GPU 掩码前提；
/// 拒绝自顶向下扫描（会触发 Shader 倒烧）与同行被 `G0` 拆段（会虚增 `passes` 并在半程误判全图完工）。
fn verify_bottom_up_passes(rows: &[TwinRasterRow]) -> Option<u32> {
    if rows.len() < 16 {
        return None;
    }
    let mut pass_len: Option<usize> = None;
    let mut cur_start = 0_usize;
    let mut pass_count = 1_usize;
    for i in 1..rows.len() {
        let prev_gr = rows[i - 1].grid_row;
        let cur_gr = rows[i].grid_row;
        if cur_gr > prev_gr {
            continue;
        }
        if cur_gr == prev_gr {
            // 同行拆出多条（例如 G0 跳过白边）：不能用单张累积行索引准确表达
            return None;
        }
        // cur_gr < prev_gr：仅允许完整一遍结束后从首行重新开始下一遍
        let finished_len = i - cur_start;
        if finished_len < 16 || cur_gr != rows[0].grid_row {
            return None;
        }
        match pass_len {
            None => pass_len = Some(finished_len),
            Some(expected) if expected != finished_len => return None,
            Some(_) => {}
        }
        cur_start = i;
        pass_count += 1;
    }
    let last_len = rows.len() - cur_start;
    let expected_len = pass_len.unwrap_or(last_len);
    if expected_len < 16 || last_len != expected_len {
        return None;
    }
    for p in 1..pass_count {
        let off = p * expected_len;
        for k in 0..expected_len {
            if rows[off + k].grid_row != rows[k].grid_row {
                return None;
            }
        }
    }
    Some(pass_count as u32)
}

fn try_fold_vector_into_raster(
    v: &TwinVectorPayload,
    burn_bounds: (f64, f64, f64, f64),
    uniform_power: bool,
    first_power_u8: u8,
) -> Option<TwinRasterPayload> {
    let (bmin_x, bmax_x, bmin_y, bmax_y) = burn_bounds;
    if !(bmin_x.is_finite() && bmax_x > bmin_x && bmin_y.is_finite() && bmax_y > bmin_y) {
        return None;
    }
    let n = v.count as usize;
    // 提取每个物理行（同一 Y 上连续扫描）与行距
    let mut distinct_ys: Vec<f64> = Vec::with_capacity(2048);
    let mut last_y = f64::NAN;
    for i in 0..n {
        if (v.flags_u8[i] & 1) == 0 {
            continue;
        }
        let y = f64::from(v.endpoints[i * 6 + 1]);
        if !last_y.is_finite() || (y - last_y).abs() > 1e-4 {
            distinct_ys.push(y);
            last_y = y;
        }
    }
    if distinct_ys.len() < 16 {
        return None;
    }
    let mut sorted_ys = distinct_ys;
    sorted_ys.sort_by(f64::total_cmp);
    sorted_ys.dedup_by(|a, b| (*a - *b).abs() <= 1e-4);
    if sorted_ys.len() < 16 {
        return None;
    }
    let pixel = estimate_exact_raster_pitch(&sorted_ys)?;
    let grid_w = ((bmax_x - bmin_x) / pixel).ceil().max(1.0) as usize;
    let grid_h = ((bmax_y - bmin_y) / pixel).round().max(0.0) as usize + 1;
    if grid_w == 0 || grid_h == 0 || grid_w > MAX_AUTO_RASTER_DIM || grid_h > MAX_AUTO_RASTER_DIM {
        return None;
    }

    let encoding = if uniform_power {
        MTPB_MASK_1BIT
    } else {
        MTPB_MASK_U8
    };
    let mut mask = if encoding == MTPB_MASK_1BIT {
        vec![0_u8; (grid_w * grid_h).div_ceil(8)]
    } else {
        vec![0_u8; grid_w * grid_h]
    };

    let mut rows: Vec<TwinRasterRow> = Vec::with_capacity(sorted_ys.len());
    let mut cur_row: Option<(TwinRasterRow, bool)> = None;
    let mut main_feed = DEFAULT_FEED_RATE_MM_MIN as f32;

    for i in 0..n {
        let is_g1 = (v.flags_u8[i] & 2) != 0;
        let is_cut = (v.flags_u8[i] & 1) != 0;
        let x0 = v.endpoints[i * 6];
        let y0 = v.endpoints[i * 6 + 1];
        let x1 = v.endpoints[i * 6 + 3];
        let y1 = v.endpoints[i * 6 + 4];
        let prev_sec = if i > 0 { v.cum_sec[i - 1] } else { 0.0 };
        let sec = v.cum_sec[i];
        let line = v.line_num[i];

        if is_cut {
            main_feed = v.feed_rate[i];
            let gr = ((f64::from(y0) - bmin_y) / pixel)
                .round()
                .clamp(0.0, (grid_h - 1) as f64) as usize;
            let lo = ((f64::from(x0.min(x1)) - bmin_x) / pixel)
                .floor()
                .clamp(0.0, grid_w as f64) as usize;
            let hi = ((f64::from(x0.max(x1)) - bmin_x) / pixel)
                .ceil()
                .clamp(0.0, grid_w as f64) as usize;
            let row_off = gr * grid_w;
            if encoding == MTPB_MASK_1BIT {
                for col in lo..hi.min(grid_w) {
                    let idx = row_off + col;
                    mask[idx >> 3] |= 1_u8 << (idx & 7);
                }
            } else {
                let p = v.power_u8[i];
                for col in lo..hi.min(grid_w) {
                    let slot = &mut mask[row_off + col];
                    if p > *slot {
                        *slot = p;
                    }
                }
            }
        }

        if is_g1 && (y1 - y0).abs() <= 1e-4 {
            let gr = ((f64::from(y0) - bmin_y) / pixel)
                .round()
                .clamp(0.0, (grid_h - 1) as f64) as u32;
            match cur_row.as_mut() {
                Some((r, has_cut)) if (r.y_mm - y0).abs() <= 1e-4 => {
                    let prev_dir = r.x_end_mm - r.x_start_mm;
                    let seg_dir = x1 - x0;
                    if prev_dir * seg_dir < -1e-6 {
                        return None;
                    }
                    r.x_end_mm = x1;
                    r.cum_sec_end = sec;
                    r.line_end = line;
                    r.reverse = r.x_end_mm < r.x_start_mm;
                    *has_cut |= is_cut;
                }
                _ => {
                    if let Some((prev, prev_has_cut)) = cur_row.take()
                        && prev_has_cut
                    {
                        rows.push(prev);
                    }
                    cur_row = Some((
                        TwinRasterRow {
                            y_mm: y0,
                            x_start_mm: x0,
                            x_end_mm: x1,
                            cum_sec_start: prev_sec,
                            cum_sec_end: sec,
                            grid_row: gr,
                            line_start: line,
                            line_end: line,
                            reverse: x1 < x0,
                        },
                        is_cut,
                    ));
                }
            }
        } else if let Some((prev, prev_has_cut)) = cur_row.take()
            && prev_has_cut
        {
            rows.push(prev);
        }
    }
    if let Some((last, last_has_cut)) = cur_row.take()
        && last_has_cut
    {
        rows.push(last);
    }
    let passes = verify_bottom_up_passes(&rows)?;

    Some(TwinRasterPayload {
        width: grid_w as u32,
        height: grid_h as u32,
        origin_x_mm: bmin_x as f32,
        origin_y_mm: bmin_y as f32,
        width_mm: (grid_w as f64 * pixel) as f32,
        height_mm: (grid_h as f64 * pixel) as f32,
        pixel_size_mm: pixel as f32,
        power_ratio: f32::from(first_power_u8) / 255.0,
        feed_rate: main_feed,
        passes,
        encoding,
        mask_bytes: mask,
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gcode::{
        MotionProfile, write_grayscale_raster_flat_with_analysis, write_raster_with_analysis,
    };
    use crate::raster::raster_plan_flat;

    fn read_u32(bytes: &[u8], off: usize) -> u32 {
        u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
    }

    fn read_f32(bytes: &[u8], off: usize) -> f32 {
        f32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
    }

    #[test]
    fn binary_raster_direct_bundle_packs_1bit_mask_and_exact_row_lines() {
        let mut grid = FlatGrid::new(16, 8, 255);
        for y in 1..7 {
            for x in 2..14 {
                if (x + y) % 2 == 0 {
                    grid.data[y * 16 + x] = 0;
                }
            }
        }
        let plan = raster_plan_flat(&grid, "horizontal", "scanline").unwrap();
        let opts = RasterWriterOptions {
            pixel_size_mm: 0.1,
            overscan_mm: 2.0,
            work_area_width_mm: 100.0,
            work_area_height_mm: 100.0,
            power: 600,
            feed_rate: 1800,
            laser_mode: "M4",
            snake_scan: true,
            material: None,
            safety_note: None,
            power_scale: Some(1000),
            dot_width_mm: 0.0,
            scan_offset_mm: 0.0,
            origin_offset_mm: (0.0, 0.0),
            compact_modal: false,
        };
        let bundle = write_raster_with_analysis(&plan, 16, 8, &opts, 1, &MotionProfile::default())
            .expect("write raster");
        let bytes = bundle.twin_bundle.as_ref().expect("twin_bundle present");
        assert_eq!(&bytes[0..4], MTPB_MAGIC);
        assert_eq!(read_u32(bytes, 4), MTPB_VERSION);
        assert_eq!(
            read_u32(bytes, 8) & MTPB_FLAG_HAS_RASTER,
            MTPB_FLAG_HAS_RASTER
        );
        assert_eq!(read_u32(bytes, 8) & MTPB_FLAG_HAS_VECTOR, 0);
        assert_eq!(read_u32(bytes, 12), bundle.gcode_lines as u32);
        assert_eq!(read_u32(bytes, 76), 16);
        assert_eq!(read_u32(bytes, 80), 8);
        assert_eq!(read_u32(bytes, 84), 6); // 6 non-empty rows (y=1..7)
        assert_eq!(read_u32(bytes, 88), MTPB_MASK_1BIT);
        assert_eq!(read_u32(bytes, 92), (16 * 8) / 8);

        // 核对最后一行 line_end 紧邻末尾 M5 / M2 两行，行号零漂移
        let rows_off = MTPB_HEADER_BYTES + 32;
        let last_row_off = rows_off + 5 * 32;
        let last_line_end = read_u32(bytes, last_row_off + 28) & 0x7fff_ffff;
        assert_eq!(last_line_end + 2, bundle.gcode_lines as u32);

        // 核对掩码底行翻转映射：src_row = 6 (最底出光行) -> dst_row = 1
        let mask_off = rows_off + 6 * 32;
        let mask = &bytes[mask_off..mask_off + 16];
        for src_row in 0..8 {
            let dst_row = 7 - src_row;
            for col in 0..16 {
                let idx = dst_row * 16 + col;
                let bit = (mask[idx >> 3] >> (idx & 7)) & 1;
                let expected = u8::from(grid.data[src_row * 16 + col] == 0);
                assert_eq!(bit, expected, "mismatch at src_row={src_row} col={col}");
            }
        }
    }

    #[test]
    fn grayscale_raster_direct_bundle_has_exact_line_counts_for_adjacent_levels() {
        let mut levels = FlatGrid::new(8, 4, 0);
        // 连续不同灰度级，无白间隙（append_grayscale_scanline_bytes 省略中间 S0 行）
        for col in 1..7 {
            levels.data[8 + col] = (col % 3 + 1) as u8;
            levels.data[2 * 8 + col] = ((col + 1) % 3 + 1) as u8;
        }
        let power_table = [0, 200, 500, 800];
        let opts = RasterWriterOptions {
            pixel_size_mm: 0.1,
            overscan_mm: 1.0,
            work_area_width_mm: 100.0,
            work_area_height_mm: 100.0,
            power: 800,
            feed_rate: 1500,
            laser_mode: "M4",
            snake_scan: true,
            material: None,
            safety_note: None,
            power_scale: Some(1000),
            dot_width_mm: 0.0,
            scan_offset_mm: 0.0,
            origin_offset_mm: (0.0, 0.0),
            compact_modal: false,
        };
        let bundle = write_grayscale_raster_flat_with_analysis(
            &levels,
            &power_table,
            &opts,
            1,
            &MotionProfile::default(),
        )
        .expect("grayscale bundle");
        let bytes = bundle.twin_bundle.as_ref().expect("twin_bundle present");
        assert_eq!(read_u32(bytes, 88), MTPB_MASK_U8);
        assert_eq!(read_u32(bytes, 84), 2);
        let rows_off = MTPB_HEADER_BYTES + 32;
        let last_row_off = rows_off + 32;
        let last_line_end = read_u32(bytes, last_row_off + 28) & 0x7fff_ffff;
        assert_eq!(last_line_end + 2, bundle.gcode_lines as u32);
    }

    #[test]
    fn vector_gcode_encodes_soa_with_layers_and_air_assist() {
        let gcode = "\
; LAYER 1/2 engrave power=400/1000 feed=1200 passes=1 air=off
G21
G90
M4 S0
G0 X0 Y0
G1 X10 Y0 S400 F1200
; LAYER 2/2 cut power=900/1000 feed=300 passes=1 air=M8
M8
G1 X10 Y10 S900 F300
M9
M5
M2
";
        let bytes = encode_twin_bundle_from_gcode(gcode, 1000.0, &[]);
        assert_eq!(&bytes[0..4], MTPB_MAGIC);
        let flags = read_u32(&bytes, 8);
        assert_eq!(flags & MTPB_FLAG_HAS_RASTER, 0);
        assert_eq!(flags & MTPB_FLAG_HAS_VECTOR, MTPB_FLAG_HAS_VECTOR);
        assert_eq!(flags & MTPB_FLAG_USES_AIR_ASSIST, MTPB_FLAG_USES_AIR_ASSIST);
        assert_eq!(read_u32(&bytes, 72), 2); // 2 non-zero segments
        assert_eq!(read_u32(&bytes, 16), 2); // 2 laser cut lines
        assert!((read_f32(&bytes, 56) - 20.0).abs() < 1e-3); // cut_length_mm = 10 + 10
        // 检查 flags_u8 的 layer 与 coolant 编码
        let vec_off = MTPB_HEADER_BYTES;
        let flags_off = vec_off + 2 * (6 * 4 + 4 + 4 + 4 + 4) + align4(2);
        let f0 = bytes[flags_off];
        let f1 = bytes[flags_off + 1];
        assert_eq!(f0 & 1, 1); // cut
        assert_eq!((f0 >> 2) & 3, 0); // air off
        assert_eq!((f0 >> 4) & 0xf, 0); // layer 0
        assert_eq!(f1 & 1, 1); // cut
        assert_eq!((f1 >> 2) & 3, 2); // M8
        assert_eq!((f1 >> 4) & 0xf, 1); // layer 1
    }

    #[test]
    fn dense_horizontal_uploaded_raster_auto_folds_into_1bit_raster_bundle() {
        let mut gcode = String::from("G21\nG90\nM4 S0\n");
        for row in 0..80 {
            let y = row as f64 * 0.1;
            gcode.push_str(&format!("G0 X0.000 Y{y:.3}\n"));
            for col in 0..60 {
                let x0 = 2.0 + (col * 2) as f64 * 0.1;
                let x1 = x0 + 0.1;
                gcode.push_str(&format!("G1 X{x0:.3} S0 F2000\nG1 X{x1:.3} S500\n"));
            }
            gcode.push_str("G1 X16.000 S0\n");
        }
        gcode.push_str("M5\nM2\n");
        let bytes = encode_twin_bundle_from_gcode(&gcode, 1000.0, &[]);
        assert_eq!(&bytes[0..4], MTPB_MAGIC);
        let flags = read_u32(&bytes, 8);
        assert_eq!(flags & MTPB_FLAG_HAS_RASTER, MTPB_FLAG_HAS_RASTER);
        assert_eq!(flags & MTPB_FLAG_HAS_VECTOR, 0);
        assert_eq!(read_u32(&bytes, 84), 80); // 80 raster rows
        assert_eq!(read_u32(&bytes, 88), MTPB_MASK_1BIT);
        assert!(
            bytes.len() < 8_000,
            "folded raster bundle should be tiny, got {}",
            bytes.len()
        );
    }

    #[test]
    fn dense_300dpi_raster_auto_folds_without_blank_stripes() {
        // 300 DPI = 25.4/300 = 0.0846667mm：3位小数写出后交替出现 0.084/0.085，不能出现空行裂纹
        let pitch = 25.4 / 300.0;
        let row_count = 200_usize;
        let mut gcode = String::from(
            "; LAYER 1/1 image power=500/1000 feed=2000 passes=1 air=off\nG21\nG90\nM4 S0\n",
        );
        for row in 0..row_count {
            let y = row as f64 * pitch;
            gcode.push_str(&format!("G0 X0.000 Y{y:.3}\n"));
            for col in 0..25 {
                let x0 = 1.0 + (col * 2) as f64 * pitch;
                let x1 = x0 + pitch;
                gcode.push_str(&format!("G1 X{x0:.3} S0 F2000\nG1 X{x1:.3} S500\n"));
            }
            gcode.push_str("G1 X10.000 S0\n");
        }
        gcode.push_str("M5\nM2\n");
        // 受信任单层画板任务（带 1 条 layer_spans）：300 DPI 直接折叠且无空行裂纹
        let bytes = encode_twin_bundle_from_gcode(&gcode, 1000.0, &[(0, 100_000)]);
        let flags = read_u32(&bytes, 8);
        assert_eq!(flags & MTPB_FLAG_HAS_RASTER, MTPB_FLAG_HAS_RASTER);
        assert_eq!(flags & MTPB_FLAG_HAS_VECTOR, 0);
        assert_eq!(read_u32(&bytes, 80), row_count as u32); // grid_h == 200（无多余空行）
        assert_eq!(read_u32(&bytes, 84), row_count as u32); // 200 rows
        let rows_off = MTPB_HEADER_BYTES + 32;
        for row in 0..row_count {
            let gr = read_u32(&bytes, rows_off + row * 32 + 20);
            assert_eq!(gr, row as u32, "blank stripe or drift at row {row}");
        }
        let passes = read_f32(&bytes, MTPB_HEADER_BYTES + 28);
        assert_eq!(passes, 1.0);

        // 外部上传带 `; LAYER` 注释且无后端 `layer_spans` 时保留 packed 层号（供前端回退恢复徽章，不污染审批）
        let uploaded_bytes = encode_twin_bundle_from_gcode(&gcode, 1000.0, &[]);
        let up_flags = read_u32(&uploaded_bytes, 8);
        assert_eq!(up_flags & MTPB_FLAG_HAS_RASTER, 0);
        assert_eq!(up_flags & MTPB_FLAG_HAS_VECTOR, MTPB_FLAG_HAS_VECTOR);
    }

    #[test]
    fn top_down_and_g0_split_rasters_refuse_fold_to_preserve_accuracy() {
        // 1. 自顶向下扫描（LightBurn/LaserGRBL 常见顺序）：拒绝折叠，避免 Shader 倒烧
        let mut top_down = String::from("G21\nG90\nM4 S0\n");
        for row in (0..80).rev() {
            let y = row as f64 * 0.1;
            top_down.push_str(&format!("G0 X0.000 Y{y:.3}\n"));
            for col in 0..60 {
                let x0 = 2.0 + (col * 2) as f64 * 0.1;
                let x1 = x0 + 0.1;
                top_down.push_str(&format!("G1 X{x0:.3} S0 F2000\nG1 X{x1:.3} S500\n"));
            }
        }
        top_down.push_str("M5\nM2\n");
        let td_bytes = encode_twin_bundle_from_gcode(&top_down, 1000.0, &[]);
        let td_flags = read_u32(&td_bytes, 8);
        assert_eq!(td_flags & MTPB_FLAG_HAS_RASTER, 0);
        assert_eq!(td_flags & MTPB_FLAG_HAS_VECTOR, MTPB_FLAG_HAS_VECTOR);

        // 2. 同行被 G0 快速跳白拆成两段：拒绝折叠，避免虚增 passes=2 导致 50% 误判全图完工
        let mut split_g0 = String::from("G21\nG90\nM4 S0\n");
        for row in 0..80 {
            let y = row as f64 * 0.1;
            split_g0.push_str(&format!("G0 X0.000 Y{y:.3}\n"));
            for col in 0..30 {
                let x0 = 1.0 + (col * 2) as f64 * 0.1;
                let x1 = x0 + 0.1;
                split_g0.push_str(&format!("G1 X{x0:.3} S0 F2000\nG1 X{x1:.3} S500\n"));
            }
            split_g0.push_str("G0 X15.000\n");
            for col in 0..30 {
                let x0 = 16.0 + (col * 2) as f64 * 0.1;
                let x1 = x0 + 0.1;
                split_g0.push_str(&format!("G1 X{x0:.3} S0 F2000\nG1 X{x1:.3} S500\n"));
            }
        }
        split_g0.push_str("M5\nM2\n");
        let sp_bytes = encode_twin_bundle_from_gcode(&split_g0, 1000.0, &[]);
        let sp_flags = read_u32(&sp_bytes, 8);
        assert_eq!(sp_flags & MTPB_FLAG_HAS_RASTER, 0);
        assert_eq!(sp_flags & MTPB_FLAG_HAS_VECTOR, MTPB_FLAG_HAS_VECTOR);

        // 3. 标准自底向上 2 遍扫描：允许折叠且 passes 精确为 2
        let mut two_pass = String::from("G21\nG90\nM4 S0\n");
        for _pass in 0..2 {
            for row in 0..40 {
                let y = row as f64 * 0.1;
                two_pass.push_str(&format!("G0 X0.000 Y{y:.3}\n"));
                for col in 0..60 {
                    let x0 = 1.0 + (col * 2) as f64 * 0.1;
                    let x1 = x0 + 0.1;
                    two_pass.push_str(&format!("G1 X{x0:.3} S0 F2000\nG1 X{x1:.3} S500\n"));
                }
            }
        }
        two_pass.push_str("M5\nM2\n");
        let tp_bytes = encode_twin_bundle_from_gcode(&two_pass, 1000.0, &[]);
        let tp_flags = read_u32(&tp_bytes, 8);
        assert_eq!(tp_flags & MTPB_FLAG_HAS_RASTER, MTPB_FLAG_HAS_RASTER);
        assert_eq!(read_u32(&tp_bytes, 84), 80);
        assert_eq!(read_f32(&tp_bytes, MTPB_HEADER_BYTES + 28), 2.0);
    }

    // 头部字段偏移（见 `serialize_twin_bundle`）：bounds = [min_x, max_x, min_y, max_y, min_z, max_z]
    fn header_bounds(bytes: &[u8]) -> [f32; 6] {
        std::array::from_fn(|i| read_f32(bytes, 24 + i * 4))
    }

    #[test]
    fn inch_gcode_is_scaled_to_mm_for_bounds_length_and_time() {
        // F60 英寸/分 = 1524 mm/min = 25.4 mm/s：走 1 英寸应为 25.4 mm、1 秒
        let bytes = encode_twin_bundle_from_gcode(
            "G20 G90\nM4 S0\nG0 X0 Y0\nG1 X1 Y0 S500 F60\nM5\n",
            1000.0,
            &[],
        );
        let bounds = header_bounds(&bytes);
        assert!((bounds[1] - 25.4).abs() < 1e-3, "max_x={}", bounds[1]);
        assert!((read_f32(&bytes, 56) - 25.4).abs() < 1e-3, "cut_length");
        assert!((read_f32(&bytes, 64) - 1.0).abs() < 1e-3, "cut_seconds");

        // 相对模式 + G21 切回毫米：单位随模态切换，G20 在行内晚于坐标字也作用于整行
        let mixed = encode_twin_bundle_from_gcode(
            "G91\nM4 S0\nG1 X1 S500 F600 G20\nG21\nG1 X2\nM5\n",
            1000.0,
            &[],
        );
        assert!((read_f32(&mixed, 56) - 27.4).abs() < 1e-3, "25.4 + 2");
    }

    #[test]
    fn arcs_are_tessellated_instead_of_chords_and_full_circles_are_kept() {
        // 四分之一圆（G3，圆心 (0,0)，半径 10）：弧长 5π ≈ 15.708，包围盒 0..10
        let quarter = encode_twin_bundle_from_gcode(
            "G21 G90\nM4 S0\nG0 X10 Y0\nG3 X0 Y10 I-10 J0 S500 F600\nM5\n",
            1000.0,
            &[],
        );
        assert!(read_u32(&quarter, 72) > 4, "圆弧必须拆成多段而不是一条弦");
        let cut = read_f32(&quarter, 56);
        assert!((cut - 15.708).abs() < 0.05, "cut_length={cut}");
        let b = header_bounds(&quarter);
        assert!(b[0] > -0.05 && b[1] < 10.05 && b[2] > -0.05 && b[3] < 10.05);

        // 起终点重合的 G2 整圆：长度 20π，旧实现 len==0 被整段丢弃
        let circle = encode_twin_bundle_from_gcode(
            "G21 G90\nM4 S0\nG0 X10 Y0\nG2 X10 Y0 I-10 J0 S500 F600\nM5\n",
            1000.0,
            &[],
        );
        let cut = read_f32(&circle, 56);
        assert!((cut - 62.832).abs() < 0.1, "full circle cut_length={cut}");
        let b = header_bounds(&circle);
        assert!(
            b[0] < -9.95 && b[1] > 9.95 && b[2] < -9.95 && b[3] > 9.95,
            "{b:?}"
        );

        // 省略终点、只给 I 的整圆（固件接受）
        let i_only = encode_twin_bundle_from_gcode(
            "G21 G90\nM4 S0\nG0 X10 Y0\nG3 I-5 S500 F600\nM5\n",
            1000.0,
            &[],
        );
        let cut = read_f32(&i_only, 56);
        assert!(
            (cut - 31.416).abs() < 0.05,
            "I-only circle cut_length={cut}"
        );

        // R 写法半圆（R5，弦长 10）：弧长 5π
        let r_form = encode_twin_bundle_from_gcode(
            "G21 G90\nM4 S0\nG0 X0 Y0\nG2 X10 Y0 R5 S500 F600\nM5\n",
            1000.0,
            &[],
        );
        let cut = read_f32(&r_form, 56);
        assert!((cut - 15.708).abs() < 0.05, "R arc cut_length={cut}");

        // 英制圆弧：I/J/R 与终点同样换算（半径 1 英寸整圆 = 2π×25.4）
        let inch_circle = encode_twin_bundle_from_gcode(
            "G20 G90\nM4 S0\nG0 X1 Y0\nG2 X1 Y0 I-1 J0 S500 F60\nM5\n",
            1000.0,
            &[],
        );
        let cut = read_f32(&inch_circle, 56);
        assert!((cut - 159.57).abs() < 0.5, "inch circle cut_length={cut}");

        // 圆弧模态延续到后续只带坐标的行
        let modal = encode_twin_bundle_from_gcode(
            "G21 G90\nM4 S0\nG0 X10 Y0\nG3 X0 Y10 I-10 J0 S500 F600\nX-10 Y0 I0 J-10\nM5\n",
            1000.0,
            &[],
        );
        let cut = read_f32(&modal, 56);
        assert!((cut - 31.416).abs() < 0.1, "modal arc cut_length={cut}");
    }

    #[test]
    fn laser_arms_only_via_m3_m4_and_stays_off_after_m5() {
        // 没有 M3/M4：单独的 S>0 不点亮激光（GRBL 主轴默认关闭）
        let no_spindle =
            encode_twin_bundle_from_gcode("G21 G90\nG1 X10 Y0 S500 F600\n", 1000.0, &[]);
        assert_eq!(read_f32(&no_spindle, 56), 0.0, "cut_length");
        assert_eq!(read_u32(&no_spindle, 16), 0, "laser_line_count");
        assert_eq!(read_u32(&no_spindle, 72), 1);

        // M5 之后再写 `G1 ... S500` 不得重新点亮
        let after_m5 = encode_twin_bundle_from_gcode(
            "G21 G90\nM4 S0\nG1 X10 Y0 S500 F600\nM5\nG1 X20 Y0 S500\nG1 X30 Y0\n",
            1000.0,
            &[],
        );
        assert!(
            (read_f32(&after_m5, 56) - 10.0).abs() < 1e-3,
            "仅 M5 前的 10 mm 出光"
        );
        assert!(
            (read_f32(&after_m5, 52) - 20.0).abs() < 1e-3,
            "M5 后 20 mm 不出光"
        );
        assert_eq!(read_u32(&after_m5, 16), 1);

        // 再次 M4 才重新武装
        let rearm = encode_twin_bundle_from_gcode(
            "G21 G90\nM4 S0\nG1 X10 Y0 S500 F600\nM5\nG1 X20 Y0\nM4\nG1 X30 Y0\n",
            1000.0,
            &[],
        );
        assert!(
            (read_f32(&rearm, 56) - 20.0).abs() < 1e-3,
            "M4 重新武装后再出光 10 mm"
        );
    }

    #[test]
    fn twin_burn_length_agrees_with_motion_segments_for_straight_programs() {
        use crate::gcode::parse::motion_segments;
        let programs = [
            "G21 G90\nM4 S0\nG1 X10 Y0 S500 F600\nM5\nG1 X20 Y0 S500\nG0 X0 Y0\n",
            "G21 G90\nG1 X10 Y0 S500 F600\nG1 X10 Y10\n",
            "G21 G90\nM3 S400\nG0 X5 Y0\nG1 X5 Y5 F600\nM5\nG0 X0 Y0\n",
            "G21 G90\nM4 S0\nG0 X5 Y0\nG1 X10 Y0 S300 F600\nG0 X0 Y0 S0\nM4 S250\nG1 X0 Y10\n",
        ];
        for program in programs {
            let burn_from_segments: f64 = motion_segments(program, 3000.0)
                .iter()
                .filter(|seg| seg.laser)
                .map(|seg| seg.length)
                .sum();
            let bytes = encode_twin_bundle_from_gcode(program, 1000.0, &[]);
            let cut = f64::from(read_f32(&bytes, 56));
            assert!(
                (cut - burn_from_segments).abs() < 1e-3,
                "孪生出光长度 {cut} 与工时估算口径 {burn_from_segments} 不一致：{program:?}"
            );
        }
    }

    #[test]
    fn mid_file_g92_shifts_origin_like_preview_instead_of_teleporting() {
        use crate::gcode::parse::motion_segments;
        use crate::gcode::preview_toolpath;
        // 中途 G92 只改原点不移动：G92 X0 后 X5 是“当前位置 + 5”；G91 下的 G92 Y1 同样按绝对语义记当前位置
        let program = "G21 G90\nM4 S0\nG0 X10 Y2\nG92 X0\nG1 X5 S500 F600\nG91\nG92 Y1\nG1 Y3\nG90\nG1 X0 Y0\nM5\n";
        let bytes = encode_twin_bundle_from_gcode(program, 1000.0, &[]);
        let count = read_u32(&bytes, 72) as usize;
        let flags_off = MTPB_HEADER_BYTES + count * (6 * 4 + 4 * 4) + align4(count);
        let mut burn_points: Vec<(f64, f64)> = Vec::new();
        for seg in 0..count {
            if bytes[flags_off + seg] & 1 == 0 {
                continue;
            }
            let base = MTPB_HEADER_BYTES + seg * 24;
            let start = (
                f64::from(read_f32(&bytes, base)),
                f64::from(read_f32(&bytes, base + 4)),
            );
            let end = (
                f64::from(read_f32(&bytes, base + 12)),
                f64::from(read_f32(&bytes, base + 16)),
            );
            if burn_points.is_empty() {
                burn_points.push(start);
            }
            burn_points.push(end);
        }
        let expected = [(10.0, 2.0), (15.0, 2.0), (15.0, 5.0), (10.0, 1.0)];
        assert_eq!(burn_points, expected, "孪生几何必须与固件 G92 语义一致");

        let preview = preview_toolpath(program);
        assert_eq!(preview.paths, vec![expected.to_vec()], "孪生与预览同口径");

        let burn_from_segments: f64 = motion_segments(program, 3000.0)
            .iter()
            .filter(|seg| seg.laser)
            .map(|seg| seg.length)
            .sum();
        let cut = f64::from(read_f32(&bytes, 56));
        assert!(
            (cut - burn_from_segments).abs() < 1e-3,
            "孪生出光长度 {cut} 与工时估算口径 {burn_from_segments} 不一致"
        );
        let b = header_bounds(&bytes);
        assert_eq!((b[0], b[1], b[2], b[3]), (0.0, 15.0, 0.0, 5.0));
    }
}
