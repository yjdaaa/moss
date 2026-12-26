//! 光栅（逐行扫描）与灰度可变功率写出（并行定点字节格式化，与历史写出逐字节一致）。

use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

use crate::raster::{FlatGrid, RasterPlan};

/// 快速写出与 `format!("{v:.3}")` 逐字节一致的 3 位小数 ASCII；
/// 非半整数边缘走纯整数定点查表，半整数/`-0.000`/大数回退标准 `write_fmt` 保证全定义域 100% 逐字节等价。
#[inline]
pub(super) fn push_f64_3(buf: &mut Vec<u8>, v: f64) {
    if v.is_finite() && v.abs() < 1e12 {
        let scaled = v * 1000.0;
        let rounded = scaled.round();
        if (scaled - rounded).abs() < 0.4999 && !(v.is_sign_negative() && rounded == 0.0) {
            let mut milli = rounded as i64;
            if milli < 0 {
                buf.push(b'-');
                milli = -milli;
            }
            let int_part = (milli / 1000) as u64;
            let frac_part = (milli % 1000) as usize;
            push_u64(buf, int_part);
            buf.push(b'.');
            buf.push(b'0' + (frac_part / 100) as u8);
            buf.push(b'0' + ((frac_part / 10) % 10) as u8);
            buf.push(b'0' + (frac_part % 10) as u8);
            return;
        }
    }
    let _ = write!(buf, "{v:.3}");
}

/// 紧缩模态 v2 数值格式化：按与 `push_f64_3` 相同的 3 位小数舍入后剥离尾随零与多余小数点。
#[inline]
pub(super) fn push_f64_3_compact(buf: &mut Vec<u8>, v: f64) {
    let start = buf.len();
    push_f64_3(buf, v);
    if let Some(dot_rel) = buf[start..].iter().position(|&b| b == b'.') {
        let dot_idx = start + dot_rel;
        while buf.len() > dot_idx + 1 && buf.last() == Some(&b'0') {
            buf.pop();
        }
        if buf.len() == dot_idx + 1 {
            buf.pop();
        }
    }
    if &buf[start..] == b"-0" {
        buf.truncate(start);
        buf.push(b'0');
    }
}

#[inline]
fn push_coord(buf: &mut Vec<u8>, v: f64, compact: bool) {
    if compact {
        push_f64_3_compact(buf, v);
    } else {
        push_f64_3(buf, v);
    }
}

#[inline]
pub(super) fn push_u64(buf: &mut Vec<u8>, mut n: u64) {
    if n < 10 {
        buf.push(b'0' + n as u8);
        return;
    }
    let mut tmp = [0_u8; 20];
    let mut i = 20;
    while n > 0 {
        i -= 1;
        tmp[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    buf.extend_from_slice(&tmp[i..]);
}

#[inline]
pub(super) fn push_i32(buf: &mut Vec<u8>, n: i32) {
    if n < 0 {
        buf.push(b'-');
        push_u64(buf, n.unsigned_abs() as u64);
    } else {
        push_u64(buf, n as u64);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RasterWriterOptions {
    pub pixel_size_mm: f64,
    pub overscan_mm: f64,
    pub work_area_width_mm: f64,
    pub work_area_height_mm: f64,
    pub power: i32,
    pub feed_rate: i32,
    pub laser_mode: &'static str,
    pub snake_scan: bool,
    pub material: Option<String>,
    pub safety_note: Option<String>,
    pub power_scale: Option<i32>,
    /// 点宽补偿（mm，LightBurn Dot Width Correction，2026-11-16）：每段出光两端各缩短一半，
    /// 抵消光斑直径让线段比像素更长；0 表示不补偿，必须小于行间距（`pixel_size_mm`）。
    pub dot_width_mm: f64,
    /// 双向扫描偏移（mm，LightBurn Scanning Offset，2026-11-17 技术书 r45）：蛇形扫描时每行逆着自己的
    /// 行进方向挪一半，来回两行的出光错位正好抵消（与矢量填充相同）；0 表示不补偿。
    /// 一半不能超过过扫描距离（出光段平移后不会越过起点）；行首行尾的关光滑行夹在幅面内。
    pub scan_offset_mm: f64,
    /// 图层排版偏移（mm，`(ox, oy)`，默认 `(0.0, 0.0)`）：所有写出的机器 X / Y 坐标平移该偏移量。
    pub origin_offset_mm: (f64, f64),
    /// 紧缩模态 G-code v2（实验开关，默认 `false`，留待真机实测评估）：
    /// 扫描行内首个 `G1` 之后省略重复 `G1` 前缀并剥离坐标小数尾随零；关闭时与历史输出逐字节一致。
    pub compact_modal: bool,
}

fn valid_dot_width(options: &RasterWriterOptions) -> bool {
    options.dot_width_mm.is_finite()
        && options.dot_width_mm >= 0.0
        && options.dot_width_mm < options.pixel_size_mm
}

fn valid_scan_offset(options: &RasterWriterOptions) -> bool {
    options.scan_offset_mm.is_finite()
        && options.scan_offset_mm.abs() <= 2.0
        && (!options.snake_scan || options.scan_offset_mm.abs() / 2.0 <= options.overscan_mm + 1e-9)
}

fn valid_origin_offset(options: &RasterWriterOptions) -> bool {
    options.origin_offset_mm.0.is_finite() && options.origin_offset_mm.1.is_finite()
}

/// 这一行整体平移多少（mm）：蛇形扫描时正向行往回挪半个偏移、反向行往前挪半个偏移。
fn row_shift(options: &RasterWriterOptions, reverse: bool) -> f64 {
    if !options.snake_scan || options.scan_offset_mm == 0.0 {
        0.0
    } else if reverse {
        options.scan_offset_mm / 2.0
    } else {
        -options.scan_offset_mm / 2.0
    }
}

/// 一行扫描的起止位置（mm，未加图层排版偏移）：出光段先平移再各让出一个过扫描，最后夹进幅面。
/// 夹取必须在平移之后，否则占满幅面的图会越过起点或右边界半个偏移。
fn scan_bounds(
    min_start: f64,
    max_end: f64,
    shift: f64,
    max_sweep_mm: f64,
    options: &RasterWriterOptions,
) -> (f64, f64) {
    (
        (min_start - options.overscan_mm + shift).max(0.0),
        (max_end + options.overscan_mm + shift).min(max_sweep_mm),
    )
}

fn validate_raster_options(
    grid_width: usize,
    grid_height: usize,
    options: &RasterWriterOptions,
) -> Result<i32, &'static str> {
    let scale = options.power_scale.unwrap_or(1000);
    if grid_width == 0
        || grid_height == 0
        || !options.pixel_size_mm.is_finite()
        || options.pixel_size_mm <= 0.0
        || !options.overscan_mm.is_finite()
        || options.overscan_mm < 0.0
        || !options.work_area_width_mm.is_finite()
        || options.work_area_width_mm <= 0.0
        || !options.work_area_height_mm.is_finite()
        || options.work_area_height_mm <= 0.0
        || options.power < 0
        || options.power > scale
        || options.feed_rate < 1
        || !valid_dot_width(options)
        || !valid_scan_offset(options)
        || !valid_origin_offset(options)
    {
        return Err("invalid raster writer options");
    }
    Ok(scale)
}

#[derive(Clone, Copy)]
struct MachineSegment {
    start_x_mm: f64,
    end_x_mm: f64,
    y_mm: f64,
    end_y_mm: f64,
}

/// 预处理好的单条光栅扫描线（供并行写字节与直连 IR 估算/凸包/行程复用，消除重复排序与文本重解析）。
pub(super) struct PreparedScanline {
    pub(super) is_vertical: bool,
    pub(super) fixed_coord: f64,
    pub(super) scan_start: f64,
    pub(super) scan_end: f64,
    pub(super) reverse: bool,
    /// `(start_pos, end_pos, power)` 已含 overscan、trim、shift 与 origin_offset（升序排列；`reverse=true` 时逆序走）。
    pub(super) runs: Vec<(f64, f64, i32)>,
}

/// 把 `RasterPlan` 转换为有序扫描行列表（对已按行升序的水平扫描直接 O(N) 分组，跳过 `O(N log N)` 重排序）。
pub(super) fn build_raster_scanlines(
    plan: &RasterPlan,
    grid_height: usize,
    options: &RasterWriterOptions,
    head_origin: Option<(f64, f64)>,
) -> Vec<PreparedScanline> {
    let trim = options.dot_width_mm / 2.0;
    let height_mm = grid_height as f64 * options.pixel_size_mm;
    let (ox, oy) = options.origin_offset_mm;
    let add_x = |v: f64| if ox == 0.0 { v } else { v + ox };
    let add_y = |v: f64| if oy == 0.0 { v } else { v + oy };
    let is_vertical = plan.selected_axis == "vertical";
    let add_sweep = |v: f64| if is_vertical { add_y(v) } else { add_x(v) };
    let add_fixed = |v: f64| if is_vertical { add_x(v) } else { add_y(v) };
    let max_sweep_mm = if is_vertical {
        let cap = match head_origin {
            Some((_, hy)) => {
                (hy + options.work_area_height_mm / 2.0).min(options.work_area_height_mm)
            }
            None => options.work_area_height_mm,
        };
        if oy == 0.0 { cap } else { (cap - oy).max(0.0) }
    } else {
        let cap = match head_origin {
            Some((hx, _)) => {
                (hx + options.work_area_width_mm / 2.0).min(options.work_area_width_mm)
            }
            None => options.work_area_width_mm,
        };
        if ox == 0.0 { cap } else { (cap - ox).max(0.0) }
    };

    let segments = if is_vertical {
        &plan.vertical
    } else {
        &plan.horizontal
    };
    if segments.is_empty() {
        return Vec::new();
    }

    // 快速检查：水平扫描通常严格按 line 升序（对应 y_mm 降序）且行内 start 升序，可直接逆序 O(N) 分组
    if !is_vertical {
        let already_ordered = segments
            .windows(2)
            .all(|w| w[0].line < w[1].line || (w[0].line == w[1].line && w[0].start <= w[1].start));
        if already_ordered {
            let mut row_ranges: Vec<(usize, usize)> = Vec::new();
            let mut i = 0usize;
            while i < segments.len() {
                let line = segments[i].line;
                let begin = i;
                i += 1;
                while i < segments.len() && segments[i].line == line {
                    i += 1;
                }
                row_ranges.push((begin, i));
            }
            // 若所有行 y_mm 严格递增（相邻差 >= 1e-6，常规光栅恒成立），直接单次分配并行构建 PreparedScanline
            let no_y_collision = row_ranges.len() <= 1
                || row_ranges.windows(2).all(|w| {
                    let y_hi = (height_mm
                        - options.pixel_size_mm
                        - segments[w[0].0].line as f64 * options.pixel_size_mm)
                        .max(0.0);
                    let y_lo = (height_mm
                        - options.pixel_size_mm
                        - segments[w[1].0].line as f64 * options.pixel_size_mm)
                        .max(0.0);
                    (y_hi - y_lo).abs() >= 1e-6
                });
            if no_y_collision {
                let build_row = |line_index: usize, begin: usize, end: usize| {
                    let line = segments[begin].line;
                    let y_mm =
                        (height_mm - options.pixel_size_mm - line as f64 * options.pixel_size_mm)
                            .max(0.0);
                    let reverse = options.snake_scan && line_index % 2 == 1;
                    let shift = row_shift(options, reverse);
                    let min_start =
                        segments[begin].start as f64 * options.pixel_size_mm + options.overscan_mm;
                    let mut max_end = f64::NEG_INFINITY;
                    let mut shifted = Vec::with_capacity(end - begin);
                    for seg in &segments[begin..end] {
                        let s = seg.start as f64 * options.pixel_size_mm + options.overscan_mm;
                        let e = seg.end as f64 * options.pixel_size_mm + options.overscan_mm;
                        if e > max_end {
                            max_end = e;
                        }
                        shifted.push((
                            add_sweep(s + trim + shift),
                            add_sweep(e - trim + shift),
                            options.power,
                        ));
                    }
                    let (scan_start, scan_end) =
                        scan_bounds(min_start, max_end, shift, max_sweep_mm, options);
                    PreparedScanline {
                        is_vertical: false,
                        fixed_coord: add_fixed(y_mm),
                        scan_start: add_sweep(scan_start),
                        scan_end: add_sweep(scan_end),
                        reverse,
                        runs: shifted,
                    }
                };
                if row_ranges.len() >= 64 && segments.len() >= 8_192 {
                    let total_rows = row_ranges.len();
                    return (0..total_rows)
                        .into_par_iter()
                        .map(|line_index| {
                            let (begin, end) = row_ranges[total_rows - 1 - line_index];
                            build_row(line_index, begin, end)
                        })
                        .collect();
                }
                return row_ranges
                    .iter()
                    .rev()
                    .enumerate()
                    .map(|(line_index, &(begin, end))| build_row(line_index, begin, end))
                    .collect();
            }
            // y_mm 升序对应 image line 降序；如果相邻两行因 (height_mm - pixel - orig_y).max(0.0) 钳制到同一 y_mm，需合并
            let mut groups: Vec<(f64, Vec<(f64, f64)>)> = Vec::with_capacity(row_ranges.len());
            for &(begin, end) in row_ranges.iter().rev() {
                let line = segments[begin].line;
                let y_mm =
                    (height_mm - options.pixel_size_mm - line as f64 * options.pixel_size_mm)
                        .max(0.0);
                if let Some((last_y, last_runs)) = groups.last_mut()
                    && (y_mm - *last_y).abs() < 1e-6
                {
                    for seg in &segments[begin..end] {
                        last_runs.push((
                            seg.start as f64 * options.pixel_size_mm + options.overscan_mm,
                            seg.end as f64 * options.pixel_size_mm + options.overscan_mm,
                        ));
                    }
                    last_runs.sort_by(|a, b| a.0.total_cmp(&b.0));
                    continue;
                }
                let mut runs = Vec::with_capacity(end - begin);
                for seg in &segments[begin..end] {
                    runs.push((
                        seg.start as f64 * options.pixel_size_mm + options.overscan_mm,
                        seg.end as f64 * options.pixel_size_mm + options.overscan_mm,
                    ));
                }
                groups.push((y_mm, runs));
            }
            return groups
                .into_iter()
                .enumerate()
                .map(|(line_index, (y_mm, runs))| {
                    let reverse = options.snake_scan && line_index % 2 == 1;
                    let min_start = runs.first().map_or(0.0, |r| r.0);
                    let max_end = runs.iter().map(|r| r.1).fold(f64::NEG_INFINITY, f64::max);
                    let shift = row_shift(options, reverse);
                    let (scan_start, scan_end) =
                        scan_bounds(min_start, max_end, shift, max_sweep_mm, options);
                    let shifted: Vec<(f64, f64, i32)> = runs
                        .into_iter()
                        .map(|(s, e)| {
                            (
                                add_sweep(s + trim + shift),
                                add_sweep(e - trim + shift),
                                options.power,
                            )
                        })
                        .collect();
                    PreparedScanline {
                        is_vertical: false,
                        fixed_coord: add_fixed(y_mm),
                        scan_start: add_sweep(scan_start),
                        scan_end: add_sweep(scan_end),
                        reverse,
                        runs: shifted,
                    }
                })
                .collect();
        }
    }

    let mut machine_segs: Vec<MachineSegment> = segments
        .iter()
        .map(|seg| {
            if is_vertical {
                let start_x_mm = seg.line as f64 * options.pixel_size_mm;
                let orig_y = seg.start as f64 * options.pixel_size_mm;
                let orig_end_y = seg.end as f64 * options.pixel_size_mm;
                MachineSegment {
                    start_x_mm,
                    end_x_mm: start_x_mm,
                    y_mm: (height_mm - orig_end_y).max(0.0),
                    end_y_mm: (height_mm - orig_y).max(0.0),
                }
            } else {
                let orig_y = seg.line as f64 * options.pixel_size_mm;
                let y_mm = (height_mm - options.pixel_size_mm - orig_y).max(0.0);
                MachineSegment {
                    start_x_mm: seg.start as f64 * options.pixel_size_mm,
                    end_x_mm: seg.end as f64 * options.pixel_size_mm,
                    y_mm,
                    end_y_mm: y_mm,
                }
            }
        })
        .collect();
    if is_vertical {
        machine_segs.sort_by(|a, b| {
            a.start_x_mm
                .total_cmp(&b.start_x_mm)
                .then_with(|| a.y_mm.total_cmp(&b.y_mm))
                .then_with(|| a.end_y_mm.total_cmp(&b.end_y_mm))
        });
    } else {
        machine_segs.sort_by(|a, b| {
            a.y_mm
                .total_cmp(&b.y_mm)
                .then_with(|| a.start_x_mm.total_cmp(&b.start_x_mm))
                .then_with(|| a.end_x_mm.total_cmp(&b.end_x_mm))
        });
    }

    let mut groups: Vec<Vec<MachineSegment>> = Vec::new();
    for seg in machine_segs {
        let key = if is_vertical {
            seg.start_x_mm
        } else {
            seg.y_mm
        };
        if let Some(last_group) = groups.last_mut() {
            let last_key = if is_vertical {
                last_group[0].start_x_mm
            } else {
                last_group[0].y_mm
            };
            if (key - last_key).abs() < 1e-6 {
                last_group.push(seg);
                continue;
            }
        }
        groups.push(vec![seg]);
    }

    groups
        .into_iter()
        .filter(|g| !g.is_empty())
        .enumerate()
        .map(|(line_index, line_segs)| {
            let reverse = options.snake_scan && line_index % 2 == 1;
            let fixed_coord = if is_vertical {
                line_segs[0].start_x_mm
            } else {
                line_segs[0].y_mm
            };
            let mut shifted_runs: Vec<(f64, f64)> = line_segs
                .iter()
                .map(|seg| {
                    if is_vertical {
                        (
                            seg.y_mm + options.overscan_mm,
                            seg.end_y_mm + options.overscan_mm,
                        )
                    } else {
                        (
                            seg.start_x_mm + options.overscan_mm,
                            seg.end_x_mm + options.overscan_mm,
                        )
                    }
                })
                .collect();
            shifted_runs.sort_by(|a, b| a.0.total_cmp(&b.0));
            let min_start = shifted_runs
                .iter()
                .map(|(s, _)| *s)
                .fold(f64::INFINITY, f64::min);
            let max_end = shifted_runs
                .iter()
                .map(|(_, e)| *e)
                .fold(f64::NEG_INFINITY, f64::max);
            let shift = row_shift(options, reverse);
            let (scan_start, scan_end) =
                scan_bounds(min_start, max_end, shift, max_sweep_mm, options);
            let runs: Vec<(f64, f64, i32)> = shifted_runs
                .into_iter()
                .map(|(s, e)| {
                    (
                        add_sweep(s + trim + shift),
                        add_sweep(e - trim + shift),
                        options.power,
                    )
                })
                .collect();
            PreparedScanline {
                is_vertical,
                fixed_coord: add_fixed(fixed_coord),
                scan_start: add_sweep(scan_start),
                scan_end: add_sweep(scan_end),
                reverse,
                runs,
            }
        })
        .collect()
}

fn append_binary_scanline_bytes(
    buf: &mut Vec<u8>,
    row: &PreparedScanline,
    feed_rate: i32,
    emit_first_feed: bool,
    compact_modal: bool,
) -> usize {
    let sweep_axis = if row.is_vertical { b'Y' } else { b'X' };
    let mut lines = 0usize;
    let mut need_feed = emit_first_feed;
    let mut emitted_g1 = false;
    let push_g1 = |buf: &mut Vec<u8>, emitted: &mut bool| {
        if !compact_modal || !*emitted {
            buf.extend_from_slice(b"G1 ");
            *emitted = true;
        }
    };
    if row.reverse {
        buf.extend_from_slice(b"G0 X");
        if row.is_vertical {
            push_coord(buf, row.fixed_coord, compact_modal);
            buf.extend_from_slice(b" Y");
            push_coord(buf, row.scan_end, compact_modal);
        } else {
            push_coord(buf, row.scan_end, compact_modal);
            buf.extend_from_slice(b" Y");
            push_coord(buf, row.fixed_coord, compact_modal);
        }
        buf.push(b'\n');
        lines += 1;
        for &(start_pos, end_pos, power) in row.runs.iter().rev() {
            push_g1(buf, &mut emitted_g1);
            buf.push(sweep_axis);
            push_coord(buf, end_pos, compact_modal);
            buf.extend_from_slice(b" S0");
            if need_feed {
                buf.extend_from_slice(b" F");
                push_i32(buf, feed_rate);
                need_feed = false;
            }
            buf.push(b'\n');

            push_g1(buf, &mut emitted_g1);
            buf.push(sweep_axis);
            push_coord(buf, start_pos, compact_modal);
            buf.extend_from_slice(b" S");
            push_i32(buf, power);
            buf.push(b'\n');
            lines += 2;
        }
        push_g1(buf, &mut emitted_g1);
        buf.push(sweep_axis);
        push_coord(buf, row.scan_start, compact_modal);
        buf.extend_from_slice(b" S0\n");
        lines += 1;
    } else {
        buf.extend_from_slice(b"G0 X");
        if row.is_vertical {
            push_coord(buf, row.fixed_coord, compact_modal);
            buf.extend_from_slice(b" Y");
            push_coord(buf, row.scan_start, compact_modal);
        } else {
            push_coord(buf, row.scan_start, compact_modal);
            buf.extend_from_slice(b" Y");
            push_coord(buf, row.fixed_coord, compact_modal);
        }
        buf.push(b'\n');
        lines += 1;
        for &(start_pos, end_pos, power) in &row.runs {
            push_g1(buf, &mut emitted_g1);
            buf.push(sweep_axis);
            push_coord(buf, start_pos, compact_modal);
            buf.extend_from_slice(b" S0");
            if need_feed {
                buf.extend_from_slice(b" F");
                push_i32(buf, feed_rate);
                need_feed = false;
            }
            buf.push(b'\n');

            push_g1(buf, &mut emitted_g1);
            buf.push(sweep_axis);
            push_coord(buf, end_pos, compact_modal);
            buf.extend_from_slice(b" S");
            push_i32(buf, power);
            buf.push(b'\n');
            lines += 2;
        }
        push_g1(buf, &mut emitted_g1);
        buf.push(sweep_axis);
        push_coord(buf, row.scan_end, compact_modal);
        buf.extend_from_slice(b" S0\n");
        lines += 1;
    }
    lines
}

fn append_grayscale_scanline_bytes(
    buf: &mut Vec<u8>,
    row: &PreparedScanline,
    feed_rate: i32,
    emit_first_feed: bool,
    compact_modal: bool,
) -> usize {
    let mut lines = 0usize;
    let mut need_feed = emit_first_feed;
    let mut emitted_g1 = false;
    let push_g1_x = |buf: &mut Vec<u8>, emitted: &mut bool| {
        if !compact_modal || !*emitted {
            buf.extend_from_slice(b"G1 X");
            *emitted = true;
        } else {
            buf.push(b'X');
        }
    };
    if row.reverse {
        buf.extend_from_slice(b"G0 X");
        push_coord(buf, row.scan_end, compact_modal);
        buf.extend_from_slice(b" Y");
        push_coord(buf, row.fixed_coord, compact_modal);
        buf.push(b'\n');
        lines += 1;
        let mut cursor = row.scan_end;
        for &(start, end, power) in row.runs.iter().rev() {
            if (cursor - end).abs() > 1e-9 {
                push_g1_x(buf, &mut emitted_g1);
                push_coord(buf, end, compact_modal);
                buf.extend_from_slice(b" S0");
                if need_feed {
                    buf.extend_from_slice(b" F");
                    push_i32(buf, feed_rate);
                    need_feed = false;
                }
                buf.push(b'\n');
                lines += 1;
            }
            push_g1_x(buf, &mut emitted_g1);
            push_coord(buf, start, compact_modal);
            buf.extend_from_slice(b" S");
            push_i32(buf, power);
            if need_feed {
                buf.extend_from_slice(b" F");
                push_i32(buf, feed_rate);
                need_feed = false;
            }
            buf.push(b'\n');
            lines += 1;
            cursor = start;
        }
        push_g1_x(buf, &mut emitted_g1);
        push_coord(buf, row.scan_start, compact_modal);
        buf.extend_from_slice(b" S0\n");
        lines += 1;
    } else {
        buf.extend_from_slice(b"G0 X");
        push_coord(buf, row.scan_start, compact_modal);
        buf.extend_from_slice(b" Y");
        push_coord(buf, row.fixed_coord, compact_modal);
        buf.push(b'\n');
        lines += 1;
        let mut cursor = row.scan_start;
        for &(start, end, power) in &row.runs {
            if (cursor - start).abs() > 1e-9 {
                push_g1_x(buf, &mut emitted_g1);
                push_coord(buf, start, compact_modal);
                buf.extend_from_slice(b" S0");
                if need_feed {
                    buf.extend_from_slice(b" F");
                    push_i32(buf, feed_rate);
                    need_feed = false;
                }
                buf.push(b'\n');
                lines += 1;
            }
            push_g1_x(buf, &mut emitted_g1);
            push_coord(buf, end, compact_modal);
            buf.extend_from_slice(b" S");
            push_i32(buf, power);
            if need_feed {
                buf.extend_from_slice(b" F");
                push_i32(buf, feed_rate);
                need_feed = false;
            }
            buf.push(b'\n');
            lines += 1;
            cursor = end;
        }
        push_g1_x(buf, &mut emitted_g1);
        push_coord(buf, row.scan_end, compact_modal);
        buf.extend_from_slice(b" S0\n");
        lines += 1;
    }
    lines
}

fn count_scanline_body_lines(scanlines: &[PreparedScanline], grayscale: bool) -> usize {
    if !grayscale {
        return scanlines.iter().map(|r| r.runs.len() * 2 + 2).sum();
    }
    let mut total = 0usize;
    for row in scanlines {
        total += 2; // G0 + 尾段 S0
        if row.reverse {
            let mut cursor = row.scan_end;
            for &(start, end, _) in row.runs.iter().rev() {
                if (cursor - end).abs() > 1e-9 {
                    total += 1;
                }
                total += 1;
                cursor = start;
            }
        } else {
            let mut cursor = row.scan_start;
            for &(start, end, _) in &row.runs {
                if (cursor - start).abs() > 1e-9 {
                    total += 1;
                }
                total += 1;
                cursor = end;
            }
        }
    }
    total
}

fn serialize_scanlines_parallel_cancellable(
    scanlines: &[PreparedScanline],
    feed_rate: i32,
    grayscale: bool,
    compact_modal: bool,
    cancel: Option<&AtomicBool>,
) -> Option<(Vec<u8>, usize)> {
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return None;
    }
    if scanlines.is_empty() {
        return Some((Vec::new(), 0));
    }
    let total_runs: usize = scanlines.iter().map(|r| r.runs.len()).sum();
    let per_run_cap = if compact_modal { 22 } else { 34 };
    if scanlines.len() >= 64 && total_runs >= 4_096 {
        let chunk_rows = (scanlines.len() / (rayon::current_num_threads() * 4)).clamp(8, 64);
        let chunks: Vec<Option<(Vec<u8>, usize)>> = scanlines
            .par_chunks(chunk_rows)
            .enumerate()
            .map(|(chunk_idx, chunk)| {
                if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                    return None;
                }
                let est_runs: usize = chunk.iter().map(|r| r.runs.len()).sum();
                let mut local = Vec::with_capacity(est_runs * per_run_cap + chunk.len() * 48);
                let mut local_lines = 0usize;
                for (offset, row) in chunk.iter().enumerate() {
                    if offset.is_multiple_of(8) && cancel.is_some_and(|c| c.load(Ordering::Acquire))
                    {
                        return None;
                    }
                    let is_first = chunk_idx == 0 && offset == 0;
                    local_lines += if grayscale {
                        append_grayscale_scanline_bytes(
                            &mut local,
                            row,
                            feed_rate,
                            is_first,
                            compact_modal,
                        )
                    } else {
                        append_binary_scanline_bytes(
                            &mut local,
                            row,
                            feed_rate,
                            is_first,
                            compact_modal,
                        )
                    };
                }
                Some((local, local_lines))
            })
            .collect();
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) || chunks.iter().any(Option::is_none) {
            return None;
        }
        let total_bytes: usize = chunks
            .iter()
            .filter_map(|c| c.as_ref().map(|(b, _)| b.len()))
            .sum();
        let total_lines: usize = chunks
            .iter()
            .filter_map(|c| c.as_ref().map(|(_, n)| *n))
            .sum();
        let mut out = Vec::with_capacity(total_bytes);
        for chunk in chunks.into_iter().flatten() {
            if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                return None;
            }
            out.extend_from_slice(&chunk.0);
        }
        return Some((out, total_lines));
    }

    let mut out = Vec::with_capacity(total_runs * per_run_cap + scanlines.len() * 48);
    let mut lines = 0usize;
    for (idx, row) in scanlines.iter().enumerate() {
        if idx.is_multiple_of(16) && cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            return None;
        }
        lines += if grayscale {
            append_grayscale_scanline_bytes(&mut out, row, feed_rate, idx == 0, compact_modal)
        } else {
            append_binary_scanline_bytes(&mut out, row, feed_rate, idx == 0, compact_modal)
        };
    }
    Some((out, lines))
}

fn serialize_scanlines_parallel(
    scanlines: &[PreparedScanline],
    feed_rate: i32,
    grayscale: bool,
    compact_modal: bool,
) -> (Vec<u8>, usize) {
    serialize_scanlines_parallel_cancellable(scanlines, feed_rate, grayscale, compact_modal, None)
        .expect("uncancellable serialization cannot return None")
}

fn write_raster_segment_bytes(
    plan: &RasterPlan,
    grid_height: usize,
    options: &RasterWriterOptions,
) -> (Vec<u8>, usize) {
    let trim = options.dot_width_mm / 2.0;
    let height_mm = grid_height as f64 * options.pixel_size_mm;
    let (ox, oy) = options.origin_offset_mm;
    let add_x = |v: f64| if ox == 0.0 { v } else { v + ox };
    let add_y = |v: f64| if oy == 0.0 { v } else { v + oy };
    let is_vertical = plan.selected_axis == "vertical";
    let add_sweep = |v: f64| if is_vertical { add_y(v) } else { add_x(v) };
    let sweep_axis = if is_vertical { b'Y' } else { b'X' };
    let max_sweep_mm = if is_vertical {
        if oy == 0.0 {
            options.work_area_height_mm
        } else {
            options.work_area_height_mm - oy
        }
    } else if ox == 0.0 {
        options.work_area_width_mm
    } else {
        options.work_area_width_mm - ox
    };
    let segments = if is_vertical {
        &plan.vertical
    } else {
        &plan.horizontal
    };
    let mut buf = Vec::with_capacity(segments.len() * 80);
    let mut need_feed = true;
    let mut lines = 0usize;
    for seg in segments {
        let (fixed_coord, start_pos, end_pos) = if is_vertical {
            let x_coord = seg.line as f64 * options.pixel_size_mm;
            let orig_y = seg.start as f64 * options.pixel_size_mm;
            let orig_end_y = seg.end as f64 * options.pixel_size_mm;
            let machine_y = (height_mm - orig_end_y).max(0.0);
            let machine_end_y = (height_mm - orig_y).max(0.0);
            (
                x_coord,
                machine_y + options.overscan_mm,
                machine_end_y + options.overscan_mm,
            )
        } else {
            let orig_y = seg.line as f64 * options.pixel_size_mm;
            let y_coord = (height_mm - options.pixel_size_mm - orig_y).max(0.0);
            (
                y_coord,
                seg.start as f64 * options.pixel_size_mm + options.overscan_mm,
                seg.end as f64 * options.pixel_size_mm + options.overscan_mm,
            )
        };
        let overscan_start = (start_pos - options.overscan_mm).max(0.0);
        let overscan_end = (end_pos + options.overscan_mm).min(max_sweep_mm);
        let (start_pos, end_pos) = (start_pos + trim, end_pos - trim);

        buf.extend_from_slice(b"G0 X");
        if is_vertical {
            push_f64_3(&mut buf, add_x(fixed_coord));
            buf.extend_from_slice(b" Y");
            push_f64_3(&mut buf, add_y(overscan_start));
        } else {
            push_f64_3(&mut buf, add_x(overscan_start));
            buf.extend_from_slice(b" Y");
            push_f64_3(&mut buf, add_y(fixed_coord));
        }
        buf.push(b'\n');

        buf.extend_from_slice(b"G1 ");
        buf.push(sweep_axis);
        push_f64_3(&mut buf, add_sweep(start_pos));
        buf.extend_from_slice(b" S0");
        if need_feed {
            buf.extend_from_slice(b" F");
            push_i32(&mut buf, options.feed_rate);
            need_feed = false;
        }
        buf.push(b'\n');

        buf.extend_from_slice(b"G1 ");
        buf.push(sweep_axis);
        push_f64_3(&mut buf, add_sweep(end_pos));
        buf.extend_from_slice(b" S");
        push_i32(&mut buf, options.power);
        buf.push(b'\n');

        buf.extend_from_slice(b"G1 ");
        buf.push(sweep_axis);
        push_f64_3(&mut buf, add_sweep(overscan_end));
        buf.extend_from_slice(b" S0\n");
        lines += 4;
    }
    (buf, lines)
}

fn split_body_bytes(bytes: Vec<u8>) -> Vec<String> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let text = String::from_utf8(bytes).expect("gcode bytes are pure ASCII");
    text.lines().map(str::to_owned).collect()
}

/// 写出黑白栅格扫描的程序体（不含文件头 `G21..G0 F3000` 与文件尾 `M5/M2`）。
pub fn write_raster_body(
    plan: &RasterPlan,
    grid_width: usize,
    grid_height: usize,
    options: &RasterWriterOptions,
) -> Result<Vec<String>, &'static str> {
    validate_raster_options(grid_width, grid_height, options)?;
    let (body_bytes, _) = if plan.output_strategy == "scanline" {
        let scanlines = build_raster_scanlines(plan, grid_height, options, None);
        serialize_scanlines_parallel(&scanlines, options.feed_rate, false, options.compact_modal)
    } else {
        write_raster_segment_bytes(plan, grid_height, options)
    };
    Ok(split_body_bytes(body_bytes))
}

fn append_raster_header_bytes(
    buf: &mut Vec<u8>,
    scale: i32,
    options: &RasterWriterOptions,
    mode_comment: &str,
    include_g92: bool,
    head_origin: Option<(f64, f64)>,
) -> usize {
    let start = buf.len();
    let material_str =
        super::parse::gcode_comment_text(options.material.as_deref().unwrap_or("generic"));
    let note_str =
        super::parse::gcode_comment_text(options.safety_note.as_deref().unwrap_or("auto"));
    let _ = write!(
        buf,
        "; Generated by ai-laser-gcode-nc\n\
         ; GRBL laser mode expected: $30={scale}, $32=1\n\
         ; Material: {material_str}; note: {note_str}\n\
         {mode_comment}\n"
    );
    if options.compact_modal {
        buf.extend_from_slice(b"; Format: compact-modal-v2 (experimental)\n");
    }
    buf.extend_from_slice(b"G21\nG90\nG94\nG17\n");
    if include_g92 {
        match head_origin {
            None => buf.extend_from_slice(b"G92 X0 Y0 Z0\n"),
            Some((sx, sy)) => {
                let _ = writeln!(buf, "G92 X{sx:.3} Y{sy:.3} Z0");
            }
        }
    }
    let _ = write!(buf, "{} S0\nG0 F3000\n", options.laser_mode);
    std::str::from_utf8(&buf[start..])
        .expect("raster header is valid UTF-8")
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count()
}

/// 将单遍光栅体拼装为完整（含多遍与可选激光头起点/回起点）的 G-code 字节流；
/// 同步写出与后台延迟物化共用本函数，保证输出 100% 逐字节一致。
fn assemble_raster_gcode_bytes(
    body_bytes: &[u8],
    scale: i32,
    options: &RasterWriterOptions,
    mode_comment: &str,
    passes: u32,
    head_origin: Option<(f64, f64)>,
    cancel: Option<&AtomicBool>,
) -> Option<Vec<u8>> {
    let passes = passes.max(1);
    let mut header_pass0 = Vec::with_capacity(380);
    append_raster_header_bytes(
        &mut header_pass0,
        scale,
        options,
        mode_comment,
        true,
        head_origin,
    );
    let tail_bytes: Vec<u8> = match head_origin {
        None => b"M5\nM2\n".to_vec(),
        Some((sx, sy)) => format!("M5\nG0 X{sx:.3} Y{sy:.3}\nM2\n").into_bytes(),
    };
    if passes <= 1 {
        let mut out = Vec::with_capacity(header_pass0.len() + body_bytes.len() + tail_bytes.len());
        out.extend_from_slice(&header_pass0);
        out.extend_from_slice(body_bytes);
        out.extend_from_slice(&tail_bytes);
        return Some(out);
    }
    let mut header_next = Vec::with_capacity(header_pass0.len());
    append_raster_header_bytes(
        &mut header_next,
        scale,
        options,
        mode_comment,
        false,
        head_origin,
    );
    let between_bytes: Vec<u8> = match head_origin {
        None => b"M5\nG90\nG0 X0 Y0\n".to_vec(),
        Some((sx, sy)) => format!("M5\nG90\nG0 X{sx:.3} Y{sy:.3}\n").into_bytes(),
    };
    let p = passes as usize;
    let cap = header_pass0.len()
        + (p - 1) * (header_next.len() + between_bytes.len())
        + p * (body_bytes.len() + 3)
        + tail_bytes.len();
    let mut out = Vec::with_capacity(cap);
    for pass in 0..passes {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            return None;
        }
        if pass == 0 {
            out.extend_from_slice(&header_pass0);
        } else {
            out.extend_from_slice(&between_bytes);
            out.extend_from_slice(&header_next);
        }
        out.extend_from_slice(body_bytes);
        out.extend_from_slice(b"M5\n");
    }
    out.extend_from_slice(&tail_bytes);
    Some(out)
}

pub fn write_raster(
    plan: &RasterPlan,
    grid_width: usize,
    grid_height: usize,
    options: &RasterWriterOptions,
) -> Result<String, &'static str> {
    let scale = validate_raster_options(grid_width, grid_height, options)?;
    let (body_bytes, _) = if plan.output_strategy == "scanline" {
        let scanlines = build_raster_scanlines(plan, grid_height, options, None);
        serialize_scanlines_parallel(&scanlines, options.feed_rate, false, options.compact_modal)
    } else {
        write_raster_segment_bytes(plan, grid_height, options)
    };
    let mut out = Vec::with_capacity(body_bytes.len() + 360);
    append_raster_header_bytes(
        &mut out,
        scale,
        options,
        "; Raster mode: black/white dithered scan",
        true,
        None,
    );
    out.extend_from_slice(&body_bytes);
    out.extend_from_slice(b"M5\nM2\n");
    Ok(String::from_utf8(out).expect("raster gcode is valid UTF-8"))
}

fn build_grayscale_scanlines_from_rows<'a, I>(
    rows: I,
    grid_width: usize,
    grid_height: usize,
    power_table: &[i32],
    options: &RasterWriterOptions,
    head_origin: Option<(f64, f64)>,
) -> Vec<PreparedScanline>
where
    I: IntoIterator<Item = (usize, &'a [u8])>,
{
    let pixel = options.pixel_size_mm;
    let height_mm = grid_height as f64 * pixel;
    let trim = options.dot_width_mm / 2.0;
    let (ox, oy) = options.origin_offset_mm;
    let add_x = |v: f64| if ox == 0.0 { v } else { v + ox };
    let add_y = |v: f64| if oy == 0.0 { v } else { v + oy };
    let sweep_cap = match head_origin {
        Some((hx, _)) => (hx + options.work_area_width_mm / 2.0).min(options.work_area_width_mm),
        None => options.work_area_width_mm,
    };
    let max_x_mm = if ox == 0.0 {
        sweep_cap
    } else {
        (sweep_cap - ox).max(0.0)
    };

    let mut scanlines = Vec::new();
    let mut emitted_lines = 0_usize;
    for (line, row) in rows {
        let mut runs: Vec<(f64, f64, i32)> = Vec::new();
        let mut x = 0;
        while x < grid_width {
            let power = power_table[usize::from(row[x])];
            let begin = x;
            while x < grid_width && power_table[usize::from(row[x])] == power {
                x += 1;
            }
            if power > 0 {
                runs.push((
                    begin as f64 * pixel + options.overscan_mm,
                    x as f64 * pixel + options.overscan_mm,
                    power,
                ));
            }
        }
        if runs.is_empty() {
            continue;
        }
        let reverse = options.snake_scan && emitted_lines % 2 == 1;
        emitted_lines += 1;
        let shift = row_shift(options, reverse);
        let (scan_start, scan_end) =
            scan_bounds(runs[0].0, runs[runs.len() - 1].1, shift, max_x_mm, options);
        if trim > 0.0 {
            for index in 0..runs.len() {
                let joined_before = index > 0 && (runs[index - 1].1 - runs[index].0).abs() < 1e-9;
                let joined_after =
                    index + 1 < runs.len() && (runs[index].1 - runs[index + 1].0).abs() < 1e-9;
                if !joined_before {
                    runs[index].0 += trim;
                }
                if !joined_after {
                    runs[index].1 -= trim;
                }
            }
        }
        let y = add_y((height_mm - pixel - line as f64 * pixel).max(0.0));
        for run in &mut runs {
            run.0 = add_x(run.0 + shift);
            run.1 = add_x(run.1 + shift);
        }
        scanlines.push(PreparedScanline {
            is_vertical: false,
            fixed_coord: y,
            scan_start: add_x(scan_start),
            scan_end: add_x(scan_end),
            reverse,
            runs,
        });
    }
    scanlines
}

fn validate_grayscale_flat_options(
    levels: &FlatGrid,
    power_table: &[i32],
    options: &RasterWriterOptions,
) -> Result<i32, &'static str> {
    if levels.is_empty() || levels.width.checked_mul(levels.height) != Some(levels.data.len()) {
        return Err("invalid grayscale raster writer options");
    }
    let scale = validate_raster_options(levels.width, levels.height, options)
        .map_err(|_| "invalid grayscale raster writer options")?;
    if power_table.first() != Some(&0)
        || power_table.iter().any(|p| *p < 0 || *p > options.power)
        || levels
            .data
            .iter()
            .any(|level| usize::from(*level) >= power_table.len())
    {
        return Err("invalid grayscale raster writer options");
    }
    Ok(scale)
}

pub(super) fn build_grayscale_scanlines_flat(
    levels: &FlatGrid,
    power_table: &[i32],
    options: &RasterWriterOptions,
    head_origin: Option<(f64, f64)>,
) -> Vec<PreparedScanline> {
    let rows = (0..levels.height)
        .rev()
        .map(|line| (line, levels.row(line)));
    build_grayscale_scanlines_from_rows(
        rows,
        levels.width,
        levels.height,
        power_table,
        options,
        head_origin,
    )
}

fn validate_grayscale_raster_options(
    levels: &[Vec<u8>],
    power_table: &[i32],
    options: &RasterWriterOptions,
) -> Result<(i32, usize), &'static str> {
    let grid_width = levels.first().map_or(0, Vec::len);
    if levels.is_empty() || grid_width == 0 || levels.iter().any(|row| row.len() != grid_width) {
        return Err("invalid grayscale raster writer options");
    }
    let scale = validate_raster_options(grid_width, levels.len(), options)
        .map_err(|_| "invalid grayscale raster writer options")?;
    if power_table.first() != Some(&0)
        || power_table.iter().any(|p| *p < 0 || *p > options.power)
        || levels
            .iter()
            .flatten()
            .any(|level| usize::from(*level) >= power_table.len())
    {
        return Err("invalid grayscale raster writer options");
    }
    Ok((scale, grid_width))
}

/// 写出扁平灰度可变功率栅格扫描的程序体（供多图层任务合并）。
pub fn write_grayscale_raster_body_flat(
    levels: &FlatGrid,
    power_table: &[i32],
    options: &RasterWriterOptions,
) -> Result<Vec<String>, &'static str> {
    validate_grayscale_flat_options(levels, power_table, options)?;
    let scanlines = build_grayscale_scanlines_flat(levels, power_table, options, None);
    let (bytes, _) =
        serialize_scanlines_parallel(&scanlines, options.feed_rate, true, options.compact_modal);
    Ok(split_body_bytes(bytes))
}

/// 写出扁平灰度可变功率栅格扫描完整 G-code。
pub fn write_grayscale_raster_flat(
    levels: &FlatGrid,
    power_table: &[i32],
    options: &RasterWriterOptions,
) -> Result<String, &'static str> {
    let scale = validate_grayscale_flat_options(levels, power_table, options)?;
    let scanlines = build_grayscale_scanlines_flat(levels, power_table, options, None);
    let (body_bytes, _) =
        serialize_scanlines_parallel(&scanlines, options.feed_rate, true, options.compact_modal);
    let mut out = Vec::with_capacity(body_bytes.len() + 380);
    let mode_comment = format!(
        "; Raster mode: grayscale variable power ({} levels)",
        power_table.len()
    );
    append_raster_header_bytes(&mut out, scale, options, &mode_comment, true, None);
    out.extend_from_slice(&body_bytes);
    out.extend_from_slice(b"M5\nM2\n");
    Ok(String::from_utf8(out).expect("grayscale raster gcode is valid UTF-8"))
}

/// 写出灰度可变功率栅格扫描的程序体（不含文件头 `G21..G0 F3000` 与文件尾 `M5/M2`）。
pub fn write_grayscale_raster_body(
    levels: &[Vec<u8>],
    power_table: &[i32],
    options: &RasterWriterOptions,
) -> Result<Vec<String>, &'static str> {
    let (_, grid_width) = validate_grayscale_raster_options(levels, power_table, options)?;
    let rows = levels
        .iter()
        .enumerate()
        .rev()
        .map(|(line, row)| (line, row.as_slice()));
    let scanlines = build_grayscale_scanlines_from_rows(
        rows,
        grid_width,
        levels.len(),
        power_table,
        options,
        None,
    );
    let (bytes, _) =
        serialize_scanlines_parallel(&scanlines, options.feed_rate, true, options.compact_modal);
    Ok(split_body_bytes(bytes))
}

/// 灰度（变功率）栅格写出（LightBurn Grayscale，2026-11-16）：只做横向扫描线。
/// `levels[y][x]` 为灰度级（0 = 纯白不出光），`power_table[级]` 为该级的 S 值；同一行相邻、功率相同的像素
/// 合成一段 `G1 X… S…`，功率变化时直接换 S 不插空走。每段连续出光区两端按 `dot_width_mm` 各缩短一半。
/// 头尾、过扫描、蛇形换向与 [`write_raster`] 的 scanline 一致；所有 S 值必须在 `0..=power` 且不超过功率标尺。
pub fn write_grayscale_raster(
    levels: &[Vec<u8>],
    power_table: &[i32],
    options: &RasterWriterOptions,
) -> Result<String, &'static str> {
    let (scale, grid_width) = validate_grayscale_raster_options(levels, power_table, options)?;
    let rows = levels
        .iter()
        .enumerate()
        .rev()
        .map(|(line, row)| (line, row.as_slice()));
    let scanlines = build_grayscale_scanlines_from_rows(
        rows,
        grid_width,
        levels.len(),
        power_table,
        options,
        None,
    );
    let (body_bytes, _) =
        serialize_scanlines_parallel(&scanlines, options.feed_rate, true, options.compact_modal);
    let mut out = Vec::with_capacity(body_bytes.len() + 380);
    let mode_comment = format!(
        "; Raster mode: grayscale variable power ({} levels)",
        power_table.len()
    );
    append_raster_header_bytes(&mut out, scale, options, &mode_comment, true, None);
    out.extend_from_slice(&body_bytes);
    out.extend_from_slice(b"M5\nM2\n");
    Ok(String::from_utf8(out).expect("grayscale raster gcode is valid UTF-8"))
}

/// 光栅直连 IR 生成产物（一次完成并行 G-code 写出、精准工时估算、O(H) 出光凸包、行程包络与规范二进制孪生刀路包）。
pub struct RasterGcodeBundle {
    pub gcode: String,
    pub gcode_lines: usize,
    pub time_estimate: super::TimeEstimate,
    pub burn_hull: Option<Vec<(f64, f64)>>,
    pub extents: Option<super::MotionExtents>,
    pub twin_bundle: Option<Vec<u8>>,
}

/// 光栅层体直连 IR 产物（供多图层画板直接拼装，免百万 `Vec<String>`、免 `last_body_xy` 与文本重解析）。
pub struct RasterLayerBodyBundle {
    pub body_bytes: Vec<u8>,
    pub code_lines: usize,
    pub ends_with_s0: bool,
    pub last_xy: (f64, f64),
    pub time_estimate: super::TimeEstimate,
    pub raw_timing: (f64, f64, f64, f64),
    pub burn_hull_points: Vec<(f64, f64)>,
}

/// `analyze_scanlines` 的结构化直连分析结果。
pub(super) struct ScanlineAnalysis {
    pub(super) time_estimate: super::TimeEstimate,
    pub(super) raw_timing: (f64, f64, f64, f64),
    pub(super) hull_points: Vec<(f64, f64)>,
    pub(super) extents: Option<super::MotionExtents>,
    pub(super) last_xy: (f64, f64),
}

/// 从 `PreparedScanline` 列表直接精确计算工时、原始未舍入计时、O(H) 出光凸包、行程包络与末坐标。
/// - `initial_xy`：本段开始前激光头所在的机器坐标；
/// - `head_origin`：单任务启用居中起刻时为 `Some((hx, hy))`，`extents` 与 `hull_points` 以该起点为零点、
///   遍间与任务结尾均回到 `(hx, hy)`；多图层层体传 `None`（由外层在汇总时统一减去起点与累加结尾回程）。
pub(super) fn analyze_scanlines(
    scanlines: &[PreparedScanline],
    feed_rate: i32,
    passes: u32,
    return_to_origin_between_passes: bool,
    initial_xy: (f64, f64),
    head_origin: Option<(f64, f64)>,
    profile: &super::MotionProfile,
) -> ScanlineAnalysis {
    let passes = passes.max(1);
    let positive = |v: f64, fallback: f64| {
        if v.is_finite() && v > 0.0 {
            v
        } else {
            fallback
        }
    };
    let ax = positive(profile.accel_x_mm_s2, super::DEFAULT_ACCELERATION_MM_S2);
    let ay = positive(profile.accel_y_mm_s2, super::DEFAULT_ACCELERATION_MM_S2);
    let rapid = positive(profile.rapid_mm_per_min, 3000.0);
    let jd = positive(profile.junction_deviation_mm, 0.01);

    let feed = f64::from(feed_rate).min(rapid);
    let mut extents = super::MotionExtents {
        min_x: 0.0,
        max_x: 0.0,
        min_y: 0.0,
        max_y: 0.0,
    };
    let mut moved = false;
    let mut hull_candidates: Vec<(f64, f64)> = Vec::with_capacity(scanlines.len() * 2);

    // 直接构造与 motion_segments 完全等价的紧凑运动段（跳过 200 万次字符扫描与字符串解析；
    // 光栅扫描每行内部共线且同速，可直接把一整条扫描线的共线出光/关光长度按精确梯形速度曲线解析求值！）
    let mut laser_s = 0.0_f64;
    let mut other_s = 0.0_f64;
    let mut laser_d = 0.0_f64;
    let mut other_d = 0.0_f64;

    let eff_accel = |dx: f64, dy: f64| -> (f64, (f64, f64)) {
        let chord = dx.hypot(dy);
        let u = if chord > 0.0 {
            (dx / chord, dy / chord)
        } else {
            (1.0, 0.0)
        };
        let lim = |a_axis: f64, comp: f64| {
            if comp.abs() > 1e-9 {
                a_axis / comp.abs()
            } else {
                f64::INFINITY
            }
        };
        let a = lim(ax, u.0).min(lim(ay, u.1));
        (if a.is_finite() { a } else { ax.min(ay) }, u)
    };
    let cap_vel = |rate_mm_min: f64, u: (f64, f64)| -> f64 {
        let lim = |a_axis: f64, comp: f64| {
            if comp.abs() > 1e-9 {
                a_axis / comp.abs()
            } else {
                f64::INFINITY
            }
        };
        let mut v = rate_mm_min / 60.0;
        if let Some(mx) = profile.max_rate_x_mm_per_min.filter(|m| *m > 0.0) {
            v = v.min(lim(mx / 60.0, u.0));
        }
        if let Some(my) = profile.max_rate_y_mm_per_min.filter(|m| *m > 0.0) {
            v = v.min(lim(my / 60.0, u.1));
        }
        v
    };

    // 关键定理：一条光栅扫描线内所有 G1 段若严格同向单调且同巡航速度 vc_scan（相邻共线段 cos_theta = -1 -> junction = INF！），
    // 只在“段首（接 G0）”与“段尾（接下一行 G0）”需要加减速！因此正常单调扫描线只需 1 个 G0 + 1 个聚合扫描宏段即可做精确规划器前后扫描；
    // 若该行因 scan_end 钳制发生 180° 折返，则自动展开该行真实 G1 子段进入规划器，保证 100% 精确等价。
    #[inline]
    fn round_3(v: f64) -> f64 {
        let r = (v * 1000.0).round_ties_even() / 1000.0;
        if r == 0.0 { 0.0 } else { r }
    }

    let (hx, hy) = head_origin.map_or((0.0, 0.0), |(x, y)| (round_3(x), round_3(y)));

    struct MacroSeg {
        dx: f64,
        dy: f64,
        length: f64,
        rate: f64,
        /// 仅用于聚合扫描行：行内总出光距离（仅计入 power > 0 且非零位移的段）
        laser_len: f64,
        /// 首段（入扫描起点到首出光段前）与尾段（末出光段后到扫描终点）的关光距离
        lead_non_laser: f64,
        tail_non_laser: f64,
        /// 若加速/减速段伸入有效出光区（如 overscan_mm == 0），回查对应扫描线逐 run 精确积分
        scanline_idx: Option<usize>,
        stop_before: bool,
    }

    let mut macros: Vec<MacroSeg> = Vec::with_capacity(scanlines.len() * 2 + 2);
    let mut cur_x = round_3(initial_xy.0);
    let mut cur_y = round_3(initial_xy.1);
    let mut first_move = true;
    let mut first_scan_origin: Option<(f64, f64)> = None;
    let mut first_was_rapid = false;

    for (row_idx, row) in scanlines.iter().enumerate() {
        let fixed_r = round_3(row.fixed_coord);
        let scan_start_r = round_3(row.scan_start);
        let scan_end_r = round_3(row.scan_end);
        let (gx, gy, end_x, end_y) = if row.is_vertical {
            if row.reverse {
                (fixed_r, scan_end_r, fixed_r, scan_start_r)
            } else {
                (fixed_r, scan_start_r, fixed_r, scan_end_r)
            }
        } else if row.reverse {
            (scan_end_r, fixed_r, scan_start_r, fixed_r)
        } else {
            (scan_start_r, fixed_r, scan_end_r, fixed_r)
        };
        if first_scan_origin.is_none() {
            first_scan_origin = Some((gx, gy));
        }

        moved = true;
        extents.min_x = extents.min_x.min(gx - hx).min(end_x - hx);
        extents.max_x = extents.max_x.max(gx - hx).max(end_x - hx);
        extents.min_y = extents.min_y.min(gy - hy).min(end_y - hy);
        extents.max_y = extents.max_y.max(gy - hy).max(end_y - hy);

        // O(H) 凸包与每段真实行程：把每个 run 坐标同步纳入 extents，
        // 仅对 power > 0 且 3 位小数舍入后非零位移的出光段计入凸包与出光距离（与 burn_hull 一致）。
        let mut first_burn: Option<f64> = None;
        let mut last_burn: Option<f64> = None;
        let mut burn_len = 0.0_f64;
        let mut monotone = scan_start_r <= scan_end_r;
        let mut prev_pos = scan_start_r;
        for &(s, e, p) in &row.runs {
            let sr = round_3(s);
            let er = round_3(e);
            if row.is_vertical {
                extents.min_y = extents.min_y.min(sr - hy).min(er - hy);
                extents.max_y = extents.max_y.max(sr - hy).max(er - hy);
            } else {
                extents.min_x = extents.min_x.min(sr - hx).min(er - hx);
                extents.max_x = extents.max_x.max(sr - hx).max(er - hx);
            }
            if sr < prev_pos || er < sr || er > scan_end_r {
                monotone = false;
            }
            prev_pos = er;
            let seg_len = (er - sr).abs();
            if p > 0 && seg_len > 0.0 {
                let lo = sr.min(er);
                let hi = sr.max(er);
                first_burn = Some(first_burn.map_or(lo, |cur| cur.min(lo)));
                last_burn = Some(last_burn.map_or(hi, |cur| cur.max(hi)));
                burn_len += seg_len;
            }
        }
        if let (Some(min_burn), Some(max_burn)) = (first_burn, last_burn) {
            if row.is_vertical {
                hull_candidates.push((fixed_r - hx, min_burn - hy));
                hull_candidates.push((fixed_r - hx, max_burn - hy));
            } else {
                hull_candidates.push((min_burn - hx, fixed_r - hy));
                hull_candidates.push((max_burn - hx, fixed_r - hy));
            }
        }

        // 1. G0 空移到扫描线起点
        let rdx = gx - cur_x;
        let rdy = gy - cur_y;
        let rlen = rdx.hypot(rdy);
        if rlen > 0.0 {
            if macros.is_empty() {
                first_was_rapid = true;
            }
            macros.push(MacroSeg {
                dx: rdx,
                dy: rdy,
                length: rlen,
                rate: rapid,
                laser_len: 0.0,
                lead_non_laser: rlen,
                tail_non_laser: 0.0,
                scanline_idx: None,
                stop_before: first_move, // M4 S0 触发首段 stop_before
            });
            first_move = false;
        }

        // 2. 扫描线运动：单调行聚合为单个宏段（快 ~500×）；存在截断折返的非单调行展开真实 G1 子段
        if feed > 0.0 {
            if monotone {
                let sdx = end_x - gx;
                let sdy = end_y - gy;
                let slen = sdx.hypot(sdy);
                if slen > 0.0 {
                    let (lead, tail) = if let (Some(min_b), Some(max_b)) = (first_burn, last_burn) {
                        if row.reverse {
                            (
                                (scan_end_r - max_b).max(0.0),
                                (min_b - scan_start_r).max(0.0),
                            )
                        } else {
                            (
                                (min_b - scan_start_r).max(0.0),
                                (scan_end_r - max_b).max(0.0),
                            )
                        }
                    } else {
                        (slen, 0.0)
                    };
                    macros.push(MacroSeg {
                        dx: sdx,
                        dy: sdy,
                        length: slen,
                        rate: feed,
                        laser_len: burn_len,
                        lead_non_laser: lead,
                        tail_non_laser: tail,
                        scanline_idx: (burn_len > 0.0).then_some(row_idx),
                        stop_before: first_move,
                    });
                    first_move = false;
                }
            } else {
                let mut push_sub = |from: f64, to: f64, lit: bool| {
                    let delta = to - from;
                    let len = delta.abs();
                    if len == 0.0 {
                        return;
                    }
                    let (dx, dy) = if row.is_vertical {
                        (0.0, delta)
                    } else {
                        (delta, 0.0)
                    };
                    macros.push(MacroSeg {
                        dx,
                        dy,
                        length: len,
                        rate: feed,
                        laser_len: if lit { len } else { 0.0 },
                        lead_non_laser: if lit { 0.0 } else { len },
                        tail_non_laser: 0.0,
                        scanline_idx: None,
                        stop_before: first_move,
                    });
                    first_move = false;
                };
                if row.reverse {
                    let mut pos = scan_end_r;
                    for &(s, e, p) in row.runs.iter().rev() {
                        let sr = round_3(s);
                        let er = round_3(e);
                        push_sub(pos, er, false);
                        push_sub(er, sr, p > 0);
                        pos = sr;
                    }
                    push_sub(pos, scan_start_r, false);
                } else {
                    let mut pos = scan_start_r;
                    for &(s, e, p) in &row.runs {
                        let sr = round_3(s);
                        let er = round_3(e);
                        push_sub(pos, sr, false);
                        push_sub(sr, er, p > 0);
                        pos = er;
                    }
                    push_sub(pos, scan_end_r, false);
                }
            }
        }
        cur_x = end_x;
        cur_y = end_y;
    }

    // 多遍雕刻：单任务每遍回起点 `(hx, hy)` 并带 M5/M4 停顿；
    // 多图层层内连续多遍不回原点，第 2 遍直接从末坐标 G0 走向首行起点。
    let one_pass_len = macros.len();
    if passes > 1 && one_pass_len > 0 {
        let mut all = Vec::with_capacity((one_pass_len + 1) * passes as usize + 1);
        if return_to_origin_between_passes {
            let ret_dx = hx - cur_x;
            let ret_dy = hy - cur_y;
            let ret_len = ret_dx.hypot(ret_dy);
            for pass_idx in 0..passes {
                for (j, m) in macros.iter().enumerate() {
                    all.push(MacroSeg {
                        stop_before: if pass_idx > 0 && j == 0 {
                            true
                        } else {
                            m.stop_before
                        },
                        ..*m
                    });
                }
                if pass_idx + 1 < passes && ret_len > 0.0 {
                    all.push(MacroSeg {
                        dx: ret_dx,
                        dy: ret_dy,
                        length: ret_len,
                        rate: rapid,
                        laser_len: 0.0,
                        lead_non_laser: ret_len,
                        tail_non_laser: 0.0,
                        scanline_idx: None,
                        stop_before: true, // M5 切换触发停顿
                    });
                }
            }
        } else {
            let (fx, fy) = first_scan_origin.unwrap_or((0.0, 0.0));
            let jump_dx = fx - cur_x;
            let jump_dy = fy - cur_y;
            let jump_len = jump_dx.hypot(jump_dy);
            for pass_idx in 0..passes {
                if pass_idx == 0 {
                    all.extend(macros.iter().map(|m| MacroSeg { ..*m }));
                } else {
                    if jump_len > 0.0 {
                        all.push(MacroSeg {
                            dx: jump_dx,
                            dy: jump_dy,
                            length: jump_len,
                            rate: rapid,
                            laser_len: 0.0,
                            lead_non_laser: jump_len,
                            tail_non_laser: 0.0,
                            scanline_idx: None,
                            stop_before: false,
                        });
                    }
                    let skip = usize::from(first_was_rapid);
                    for m in macros.iter().skip(skip) {
                        all.push(MacroSeg {
                            stop_before: false,
                            ..*m
                        });
                    }
                }
            }
        }
        macros = all;
    }
    if return_to_origin_between_passes && head_origin.is_some() && !macros.is_empty() {
        let ret_dx = hx - cur_x;
        let ret_dy = hy - cur_y;
        let ret_len = ret_dx.hypot(ret_dy);
        if ret_len > 0.0 {
            macros.push(MacroSeg {
                dx: ret_dx,
                dy: ret_dy,
                length: ret_len,
                rate: rapid,
                laser_len: 0.0,
                lead_non_laser: ret_len,
                tail_non_laser: 0.0,
                scanline_idx: None,
                stop_before: true,
            });
        }
    }

    // 跑与 estimate_time_with 完全相同的 GRBL 前后向梯形速度规划器
    let n = macros.len();
    let mut unit = Vec::with_capacity(n);
    let mut accel = Vec::with_capacity(n);
    let mut cruise = Vec::with_capacity(n);
    for seg in &macros {
        let (a, u) = eff_accel(seg.dx, seg.dy);
        let v = cap_vel(seg.rate, u);
        unit.push(u);
        accel.push(a);
        cruise.push(v);
    }
    let mut entry = vec![0.0_f64; n + 1];
    for i in 1..n {
        if macros[i].stop_before || macros[i].length == 0.0 || macros[i - 1].length == 0.0 {
            continue;
        }
        let (u0, u1) = (unit[i - 1], unit[i]);
        let cos_theta = -(u0.0 * u1.0 + u0.1 * u1.1);
        let junction = if cos_theta > 0.999_999 {
            0.0
        } else if cos_theta < -0.999_999 {
            f64::INFINITY
        } else {
            let sin_half = (0.5 * (1.0 - cos_theta)).sqrt();
            (accel[i].min(accel[i - 1]) * jd * sin_half / (1.0 - sin_half)).sqrt()
        };
        entry[i] = junction.min(cruise[i]).min(cruise[i - 1]);
    }
    if n > 0 && macros[0].stop_before {
        entry[0] = 0.0;
    }
    for i in (0..n).rev() {
        let reachable = (entry[i + 1].powi(2) + 2.0 * accel[i] * macros[i].length).sqrt();
        entry[i] = entry[i].min(reachable);
    }
    for i in 0..n {
        let reachable = (entry[i].powi(2) + 2.0 * accel[i] * macros[i].length).sqrt();
        entry[i + 1] = entry[i + 1].min(reachable);
    }

    // 沿每条扫描线的精确梯形/三角形速度曲线积分：把总时间精确切分给首尾过扫描与中间出光/空白
    let elapsed_up_to = |dist: f64, len: f64, v0: f64, v1: f64, vc: f64, a: f64| -> f64 {
        let s = dist.clamp(0.0, len);
        if s <= 0.0 {
            return 0.0;
        }
        let accel_d = (vc * vc - v0 * v0) / (2.0 * a);
        let decel_d = (vc * vc - v1 * v1) / (2.0 * a);
        if accel_d + decel_d <= len {
            let decel_start = len - decel_d;
            if s <= accel_d {
                ((v0 * v0 + 2.0 * a * s).sqrt() - v0) / a
            } else if s <= decel_start {
                (vc - v0) / a + (s - accel_d) / vc
            } else {
                let rem = (len - s).max(0.0);
                let v_at = (v1 * v1 + 2.0 * a * rem).sqrt();
                (vc - v0) / a + (decel_start - accel_d) / vc + (vc - v_at) / a
            }
        } else {
            let peak_sq = (2.0 * a * len + v0 * v0 + v1 * v1) / 2.0;
            let peak = peak_sq.sqrt();
            let accel_peak_d = ((peak_sq - v0 * v0) / (2.0 * a)).clamp(0.0, len);
            if s <= accel_peak_d {
                ((v0 * v0 + 2.0 * a * s).sqrt() - v0) / a
            } else {
                let rem = (len - s).max(0.0);
                let v_at = (v1 * v1 + 2.0 * a * rem).sqrt();
                (peak - v0) / a + (peak - v_at) / a
            }
        }
    };

    for (i, seg) in macros.iter().enumerate() {
        let (v0, v1, vc, a, len) = (entry[i], entry[i + 1], cruise[i], accel[i], seg.length);
        let accel_d = (vc * vc - v0 * v0) / (2.0 * a);
        let decel_d = (vc * vc - v1 * v1) / (2.0 * a);
        let total_t = if accel_d + decel_d <= len {
            (vc - v0) / a + (vc - v1) / a + (len - accel_d - decel_d) / vc
        } else {
            let peak = ((2.0 * a * len + v0 * v0 + v1 * v1) / 2.0).sqrt();
            (peak - v0) / a + (peak - v1) / a
        };
        if seg.laser_len <= 0.0 {
            other_s += total_t;
            other_d += len;
        } else {
            // 若加速段和减速段完全落在首尾关光过扫描区内，工作区全段匀速，出光时间与距离严格成正比（O(1) 零误差）；
            // 否则（如 overscan_mm == 0 或短扫描线）回查本行 runs 逐段沿精确速度曲线积分，保持 0.000 s 级等价。
            let t_laser = if accel_d + decel_d <= len
                && accel_d <= seg.lead_non_laser + 1e-9
                && decel_d <= seg.tail_non_laser + 1e-9
            {
                seg.laser_len / vc
            } else if let Some(row_idx) = seg.scanline_idx {
                let row = &scanlines[row_idx];
                let origin = if row.reverse {
                    round_3(row.scan_end)
                } else {
                    round_3(row.scan_start)
                };
                let mut acc_t = 0.0_f64;
                for &(s, e, p) in &row.runs {
                    if p <= 0 {
                        continue;
                    }
                    let sr = round_3(s);
                    let er = round_3(e);
                    let (d0, d1) = if row.reverse {
                        ((origin - er).max(0.0), (origin - sr).max(0.0))
                    } else {
                        ((sr - origin).max(0.0), (er - origin).max(0.0))
                    };
                    if d1 > d0 {
                        acc_t += elapsed_up_to(d1, len, v0, v1, vc, a)
                            - elapsed_up_to(d0, len, v0, v1, vc, a);
                    }
                }
                acc_t.clamp(0.0, total_t)
            } else {
                let t_lead = elapsed_up_to(seg.lead_non_laser, len, v0, v1, vc, a);
                let t_before_tail = elapsed_up_to(len - seg.tail_non_laser, len, v0, v1, vc, a);
                let inner_t = (t_before_tail - t_lead).max(0.0);
                let inner_len = (len - seg.lead_non_laser - seg.tail_non_laser).max(1e-9);
                inner_t * (seg.laser_len / inner_len).clamp(0.0, 1.0)
            };
            laser_s += t_laser;
            other_s += (total_t - t_laser).max(0.0);
            laser_d += seg.laser_len;
            other_d += (len - seg.laser_len).max(0.0);
        }
    }

    let total = laser_s + other_s;
    let time_estimate = super::TimeEstimate {
        estimated_seconds: (total * 10.0).round() / 10.0,
        estimated_minutes: (total / 60.0 * 100.0).round() / 100.0,
        laser_seconds: (laser_s * 10.0).round() / 10.0,
        non_laser_seconds: (other_s * 10.0).round() / 10.0,
        laser_distance_mm: (laser_d * 1000.0).round() / 1000.0,
        non_laser_distance_mm: (other_d * 1000.0).round() / 1000.0,
    };
    let hull_points = super::framing::raw_hull_extreme_points(hull_candidates);
    ScanlineAnalysis {
        time_estimate,
        raw_timing: (laser_s, other_s, laser_d, other_d),
        hull_points,
        extents: moved.then_some(extents),
        last_xy: (cur_x, cur_y),
    }
}

/// 一步完成二值光栅层体（单块 `Vec<u8>`）并行写出与直连 IR 分析（多图层画板专用，免百万 `String` 与重解析）。
pub fn write_raster_layer_body_with_analysis(
    plan: &RasterPlan,
    grid_width: usize,
    grid_height: usize,
    options: &RasterWriterOptions,
    passes: u32,
    profile: &super::MotionProfile,
) -> Result<RasterLayerBodyBundle, &'static str> {
    write_raster_layer_body_with_analysis_at_head(
        plan,
        grid_width,
        grid_height,
        options,
        passes,
        None,
        profile,
    )
}

/// 同 [`write_raster_layer_body_with_analysis`]，支持多图层居中起刻的激光头初始位置与右边界钳制。
pub fn write_raster_layer_body_with_analysis_at_head(
    plan: &RasterPlan,
    grid_width: usize,
    grid_height: usize,
    options: &RasterWriterOptions,
    passes: u32,
    head_origin: Option<(f64, f64)>,
    profile: &super::MotionProfile,
) -> Result<RasterLayerBodyBundle, &'static str> {
    validate_raster_options(grid_width, grid_height, options)?;
    if plan.output_strategy != "scanline" {
        return Err("write_raster_layer_body_with_analysis only supports scanline strategy");
    }
    let head = head_origin.map(super::normalize_head_origin).transpose()?;
    let initial_xy = head.unwrap_or((0.0, 0.0));
    let scanlines = build_raster_scanlines(plan, grid_height, options, head);
    let (body_bytes, code_lines) =
        serialize_scanlines_parallel(&scanlines, options.feed_rate, false, options.compact_modal);
    // 多图层层体的 burn_hull_points 保留机器坐标，由外层拼装时与矢量/切割层一起统一减去起点
    let analysis = analyze_scanlines(
        &scanlines,
        options.feed_rate,
        passes,
        false,
        initial_xy,
        None,
        profile,
    );
    Ok(RasterLayerBodyBundle {
        body_bytes,
        code_lines,
        ends_with_s0: false, // 扫描行末行为 `G1 X... S0`，仍需 write_layered_job 与原行为一致追加 `S0\n`
        last_xy: analysis.last_xy,
        time_estimate: analysis.time_estimate,
        raw_timing: analysis.raw_timing,
        burn_hull_points: analysis.hull_points,
    })
}

/// 一步完成扁平灰度光栅层体（单块 `Vec<u8>`）并行写出与直连 IR 分析（多图层画板专用）。
pub fn write_grayscale_raster_layer_body_flat_with_analysis(
    levels: &FlatGrid,
    power_table: &[i32],
    options: &RasterWriterOptions,
    passes: u32,
    profile: &super::MotionProfile,
) -> Result<RasterLayerBodyBundle, &'static str> {
    write_grayscale_raster_layer_body_flat_with_analysis_at_head(
        levels,
        power_table,
        options,
        passes,
        None,
        profile,
    )
}

/// 同 [`write_grayscale_raster_layer_body_flat_with_analysis`]，支持多图层居中起刻。
pub fn write_grayscale_raster_layer_body_flat_with_analysis_at_head(
    levels: &FlatGrid,
    power_table: &[i32],
    options: &RasterWriterOptions,
    passes: u32,
    head_origin: Option<(f64, f64)>,
    profile: &super::MotionProfile,
) -> Result<RasterLayerBodyBundle, &'static str> {
    validate_grayscale_flat_options(levels, power_table, options)?;
    let head = head_origin.map(super::normalize_head_origin).transpose()?;
    let initial_xy = head.unwrap_or((0.0, 0.0));
    let scanlines = build_grayscale_scanlines_flat(levels, power_table, options, head);
    let (body_bytes, code_lines) =
        serialize_scanlines_parallel(&scanlines, options.feed_rate, true, options.compact_modal);
    let analysis = analyze_scanlines(
        &scanlines,
        options.feed_rate,
        passes,
        false,
        initial_xy,
        None,
        profile,
    );
    Ok(RasterLayerBodyBundle {
        body_bytes,
        code_lines,
        ends_with_s0: false,
        last_xy: analysis.last_xy,
        time_estimate: analysis.time_estimate,
        raw_timing: analysis.raw_timing,
        burn_hull_points: analysis.hull_points,
    })
}

/// 延迟物化光栅 IR 句柄（P3 `defer_gcode=true`）：
/// 请求线程只完成扫描线构建、精准工时、O(H) 凸包、行程包络与 `MTPB` v1 二进制孪生包，
/// 将数十 MB ASCII G-code 序列化推迟到可取消的后台物化池执行，且输出与同步路径逐字节一致。
pub struct DeferredRasterGcode {
    scanlines: Vec<PreparedScanline>,
    options: RasterWriterOptions,
    scale: i32,
    grayscale: bool,
    gray_levels_count: usize,
    passes: u32,
    head_origin: Option<(f64, f64)>,
    fallback_single_pass: Option<String>,
    pub single_pass_lines: usize,
    pub total_lines: usize,
    pub time_estimate: super::TimeEstimate,
    pub burn_hull: Option<Vec<(f64, f64)>>,
    pub extents: Option<super::MotionExtents>,
    pub twin_bundle: Option<Vec<u8>>,
}

impl DeferredRasterGcode {
    /// 将 IR 序列化为完整 G-code 字节流（含多遍重复与可选激光头起点，与同步路径逐字节一致）；
    /// 若期间 `cancel` 置位则尽早中止并返回 `None`。
    pub fn materialize_gcode_bytes(&self, cancel: &AtomicBool) -> Option<Vec<u8>> {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        if let Some(ref single) = self.fallback_single_pass {
            if self.passes <= 1 {
                return match self.head_origin {
                    None => Some(single.as_bytes().to_vec()),
                    Some((sx, sy)) => super::place_at_head(single, sx, sy)
                        .ok()
                        .map(String::into_bytes),
                };
            }
            let between_bytes: Vec<u8> = match self.head_origin {
                None => b"M5\nG90\nG0 X0 Y0\n".to_vec(),
                Some((sx, sy)) => format!("M5\nG90\nG0 X{sx:.3} Y{sy:.3}\n").into_bytes(),
            };
            let g92_line = self
                .head_origin
                .map(|(sx, sy)| format!("G92 X{sx:.3} Y{sy:.3} Z0"));
            let mut out = Vec::with_capacity(single.len() * self.passes as usize + 96);
            for pass in 0..self.passes {
                if cancel.load(Ordering::Acquire) {
                    return None;
                }
                if pass > 0 {
                    out.extend_from_slice(&between_bytes);
                }
                let mut replaced = false;
                for line in single.lines() {
                    let trimmed = line.trim();
                    if trimmed == "M2" || (pass > 0 && trimmed.starts_with("G92 ")) {
                        continue;
                    }
                    if pass == 0
                        && !replaced
                        && trimmed == "G92 X0 Y0 Z0"
                        && let Some(ref g92) = g92_line
                    {
                        out.extend_from_slice(g92.as_bytes());
                        out.push(b'\n');
                        replaced = true;
                        continue;
                    }
                    out.extend_from_slice(line.as_bytes());
                    out.push(b'\n');
                }
            }
            match self.head_origin {
                None => out.extend_from_slice(b"M5\nM2\n"),
                Some((sx, sy)) => {
                    let _ = write!(out, "M5\nG0 X{sx:.3} Y{sy:.3}\nM2\n");
                }
            }
            return Some(out);
        }
        let (body_bytes, _) = serialize_scanlines_parallel_cancellable(
            &self.scanlines,
            self.options.feed_rate,
            self.grayscale,
            self.options.compact_modal,
            Some(cancel),
        )?;
        let mode_comment = if self.grayscale {
            format!(
                "; Raster mode: grayscale variable power ({} levels)",
                self.gray_levels_count
            )
        } else {
            "; Raster mode: black/white dithered scan".to_owned()
        };
        assemble_raster_gcode_bytes(
            &body_bytes,
            self.scale,
            &self.options,
            &mode_comment,
            self.passes,
            self.head_origin,
            Some(cancel),
        )
    }
}

/// 仅构建二值光栅 IR、工时、O(H) 凸包、行程与 `MTPB` v1 孪生包，不立即序列化大体积 G-code 文本。
pub fn prepare_raster_deferred(
    plan: &RasterPlan,
    grid_width: usize,
    grid_height: usize,
    options: &RasterWriterOptions,
    passes: u32,
    profile: &super::MotionProfile,
) -> Result<DeferredRasterGcode, &'static str> {
    prepare_raster_deferred_at_head(
        plan,
        grid_width,
        grid_height,
        options,
        passes,
        None,
        profile,
    )
}

/// 同 [`prepare_raster_deferred`]，额外支持 `head_origin`（`None` = 左下角，与旧输出逐字节一致）。
pub fn prepare_raster_deferred_at_head(
    plan: &RasterPlan,
    grid_width: usize,
    grid_height: usize,
    options: &RasterWriterOptions,
    passes: u32,
    head_origin: Option<(f64, f64)>,
    profile: &super::MotionProfile,
) -> Result<DeferredRasterGcode, &'static str> {
    let scale = validate_raster_options(grid_width, grid_height, options)?;
    let head = head_origin.map(super::normalize_head_origin).transpose()?;
    let passes = passes.max(1);
    if plan.output_strategy != "scanline" {
        let single = write_raster(plan, grid_width, grid_height, options)?;
        let single_pass_lines = single.lines().filter(|l| !l.trim().is_empty()).count();
        let final_gcode = super::repeat_at_head(&single, passes, head)
            .map_err(|_| "failed to apply head origin to raster gcode")?;
        let total_lines = final_gcode.lines().filter(|l| !l.trim().is_empty()).count();
        let time_estimate = super::estimate_time_with(&final_gcode, profile);
        let burn_hull = super::burn_hull(&final_gcode);
        let extents = super::motion_extents(&final_gcode).ok().flatten();
        return Ok(DeferredRasterGcode {
            scanlines: Vec::new(),
            options: options.clone(),
            scale,
            grayscale: false,
            gray_levels_count: 0,
            passes,
            head_origin: head,
            fallback_single_pass: Some(single),
            single_pass_lines,
            total_lines,
            time_estimate,
            burn_hull,
            extents,
            twin_bundle: None,
        });
    }
    let scanlines = build_raster_scanlines(plan, grid_height, options, head);
    let body_lines = count_scanline_body_lines(&scanlines, false);
    let initial_xy = head.unwrap_or((0.0, 0.0));
    let analysis = analyze_scanlines(
        &scanlines,
        options.feed_rate,
        passes,
        true,
        initial_xy,
        head,
        profile,
    );
    let burn_hull = super::framing::convex_hull_from_points(analysis.hull_points);
    let (time_estimate, extents) = (analysis.time_estimate, analysis.extents);
    let mut header_probe = Vec::with_capacity(380);
    let header_lines = append_raster_header_bytes(
        &mut header_probe,
        scale,
        options,
        "; Raster mode: black/white dithered scan",
        true,
        head,
    );
    let tail_lines = if head.is_some() { 3 } else { 2 };
    let single_pass_lines = header_lines + body_lines + tail_lines;
    let total_lines = if passes <= 1 {
        single_pass_lines
    } else {
        let p = passes as usize;
        p * (header_lines + body_lines + 1) + (p - 1) * 2 + tail_lines
    };
    let twin_bundle = super::twin_bundle::encode_binary_raster_bundle_from_plan(
        plan,
        grid_width,
        grid_height,
        &super::twin_bundle::RasterBundleContext {
            scanlines: &scanlines,
            options,
            passes,
            header_lines,
            total_gcode_lines: total_lines,
            head_origin: head,
        },
    );
    Ok(DeferredRasterGcode {
        scanlines,
        options: options.clone(),
        scale,
        grayscale: false,
        gray_levels_count: 0,
        passes,
        head_origin: head,
        fallback_single_pass: None,
        single_pass_lines,
        total_lines,
        time_estimate,
        burn_hull,
        extents,
        twin_bundle,
    })
}

/// 仅构建灰度光栅 IR、工时、O(H) 凸包、行程与 `MTPB` v1 孪生包，不立即序列化大体积 G-code 文本。
pub fn prepare_grayscale_raster_deferred(
    levels: &FlatGrid,
    power_table: &[i32],
    options: &RasterWriterOptions,
    passes: u32,
    profile: &super::MotionProfile,
) -> Result<DeferredRasterGcode, &'static str> {
    prepare_grayscale_raster_deferred_at_head(levels, power_table, options, passes, None, profile)
}

/// 同 [`prepare_grayscale_raster_deferred`]，额外支持 `head_origin`。
pub fn prepare_grayscale_raster_deferred_at_head(
    levels: &FlatGrid,
    power_table: &[i32],
    options: &RasterWriterOptions,
    passes: u32,
    head_origin: Option<(f64, f64)>,
    profile: &super::MotionProfile,
) -> Result<DeferredRasterGcode, &'static str> {
    let scale = validate_grayscale_flat_options(levels, power_table, options)?;
    let head = head_origin.map(super::normalize_head_origin).transpose()?;
    let passes = passes.max(1);
    let scanlines = build_grayscale_scanlines_flat(levels, power_table, options, head);
    let body_lines = count_scanline_body_lines(&scanlines, true);
    let initial_xy = head.unwrap_or((0.0, 0.0));
    let analysis = analyze_scanlines(
        &scanlines,
        options.feed_rate,
        passes,
        true,
        initial_xy,
        head,
        profile,
    );
    let burn_hull = super::framing::convex_hull_from_points(analysis.hull_points);
    let (time_estimate, extents) = (analysis.time_estimate, analysis.extents);
    let mut header_probe = Vec::with_capacity(380);
    let mode_comment = format!(
        "; Raster mode: grayscale variable power ({} levels)",
        power_table.len()
    );
    let header_lines =
        append_raster_header_bytes(&mut header_probe, scale, options, &mode_comment, true, head);
    let tail_lines = if head.is_some() { 3 } else { 2 };
    let single_pass_lines = header_lines + body_lines + tail_lines;
    let total_lines = if passes <= 1 {
        single_pass_lines
    } else {
        let p = passes as usize;
        p * (header_lines + body_lines + 1) + (p - 1) * 2 + tail_lines
    };
    let twin_bundle = super::twin_bundle::encode_grayscale_raster_bundle_from_grid(
        levels,
        power_table,
        &super::twin_bundle::RasterBundleContext {
            scanlines: &scanlines,
            options,
            passes,
            header_lines,
            total_gcode_lines: total_lines,
            head_origin: head,
        },
    );
    Ok(DeferredRasterGcode {
        scanlines,
        options: options.clone(),
        scale,
        grayscale: true,
        gray_levels_count: power_table.len(),
        passes,
        head_origin: head,
        fallback_single_pass: None,
        single_pass_lines,
        total_lines,
        time_estimate,
        burn_hull,
        extents,
        twin_bundle,
    })
}

/// 一步完成二值光栅 G-code 并行写出与直连 IR 分析（工时、O(H) 凸包、行程、非空行数；返回单遍 G-code 供旧调用方复遍）。
pub fn write_raster_with_analysis(
    plan: &RasterPlan,
    grid_width: usize,
    grid_height: usize,
    options: &RasterWriterOptions,
    passes: u32,
    profile: &super::MotionProfile,
) -> Result<RasterGcodeBundle, &'static str> {
    write_raster_with_analysis_inner(
        plan,
        grid_width,
        grid_height,
        options,
        passes,
        None,
        false,
        profile,
    )
}

/// 一步完成二值光栅多遍完整 G-code 写出（含可选激光头起点与回起点）及直连 IR 分析，与延迟物化逐字节一致。
pub fn write_raster_with_analysis_at_head(
    plan: &RasterPlan,
    grid_width: usize,
    grid_height: usize,
    options: &RasterWriterOptions,
    passes: u32,
    head_origin: Option<(f64, f64)>,
    profile: &super::MotionProfile,
) -> Result<RasterGcodeBundle, &'static str> {
    write_raster_with_analysis_inner(
        plan,
        grid_width,
        grid_height,
        options,
        passes,
        head_origin,
        true,
        profile,
    )
}

#[allow(clippy::too_many_arguments)]
fn write_raster_with_analysis_inner(
    plan: &RasterPlan,
    grid_width: usize,
    grid_height: usize,
    options: &RasterWriterOptions,
    passes: u32,
    head_origin: Option<(f64, f64)>,
    materialize_all_passes: bool,
    profile: &super::MotionProfile,
) -> Result<RasterGcodeBundle, &'static str> {
    let scale = validate_raster_options(grid_width, grid_height, options)?;
    let head = head_origin.map(super::normalize_head_origin).transpose()?;
    let passes = passes.max(1);
    if plan.output_strategy != "scanline" {
        let single = write_raster(plan, grid_width, grid_height, options)?;
        let repeated = super::repeat_at_head(&single, passes, head)
            .map_err(|_| "failed to apply head origin to raster gcode")?;
        let time_estimate = super::estimate_time_with(&repeated, profile);
        let burn_hull = super::burn_hull(&repeated);
        let extents = super::motion_extents(&repeated).ok().flatten();
        let gcode = if materialize_all_passes {
            repeated
        } else {
            single
        };
        let gcode_lines = gcode.lines().filter(|l| !l.trim().is_empty()).count();
        return Ok(RasterGcodeBundle {
            gcode,
            gcode_lines,
            time_estimate,
            burn_hull,
            extents,
            twin_bundle: None,
        });
    }
    let scanlines = build_raster_scanlines(plan, grid_height, options, head);
    let (body_bytes, body_lines) =
        serialize_scanlines_parallel(&scanlines, options.feed_rate, false, options.compact_modal);
    let initial_xy = head.unwrap_or((0.0, 0.0));
    let analysis = analyze_scanlines(
        &scanlines,
        options.feed_rate,
        passes,
        true,
        initial_xy,
        head,
        profile,
    );
    let burn_hull = super::framing::convex_hull_from_points(analysis.hull_points);
    let (time_estimate, extents) = (analysis.time_estimate, analysis.extents);
    let mode_comment = "; Raster mode: black/white dithered scan";
    let mut header_probe = Vec::with_capacity(360);
    let header_lines =
        append_raster_header_bytes(&mut header_probe, scale, options, mode_comment, true, head);
    let tail_lines = if head.is_some() { 3 } else { 2 };
    let single_pass_lines = header_lines + body_lines + tail_lines;
    let total_repeated_lines = if passes <= 1 {
        single_pass_lines
    } else {
        let p = passes as usize;
        p * (header_lines + body_lines + 1) + (p - 1) * 2 + tail_lines
    };
    let emit_passes = if materialize_all_passes { passes } else { 1 };
    let out = assemble_raster_gcode_bytes(
        &body_bytes,
        scale,
        options,
        mode_comment,
        emit_passes,
        head,
        None,
    )
    .expect("uncancellable assembly cannot return None");
    let twin_bundle = super::twin_bundle::encode_binary_raster_bundle_from_plan(
        plan,
        grid_width,
        grid_height,
        &super::twin_bundle::RasterBundleContext {
            scanlines: &scanlines,
            options,
            passes,
            header_lines,
            total_gcode_lines: total_repeated_lines,
            head_origin: head,
        },
    );
    let gcode = String::from_utf8(out).expect("raster gcode is valid UTF-8");
    Ok(RasterGcodeBundle {
        gcode,
        gcode_lines: if materialize_all_passes {
            total_repeated_lines
        } else {
            single_pass_lines
        },
        time_estimate,
        burn_hull,
        extents,
        twin_bundle,
    })
}

/// 一步完成扁平灰度光栅 G-code 并行写出与直连 IR 分析（工时、O(H) 凸包、行程、非空行数；返回单遍 G-code 供旧调用方复遍）。
pub fn write_grayscale_raster_flat_with_analysis(
    levels: &FlatGrid,
    power_table: &[i32],
    options: &RasterWriterOptions,
    passes: u32,
    profile: &super::MotionProfile,
) -> Result<RasterGcodeBundle, &'static str> {
    write_grayscale_raster_flat_with_analysis_inner(
        levels,
        power_table,
        options,
        passes,
        None,
        false,
        profile,
    )
}

/// 一步完成扁平灰度光栅多遍完整 G-code 写出（含可选激光头起点与回起点）及直连 IR 分析，与延迟物化逐字节一致。
pub fn write_grayscale_raster_flat_with_analysis_at_head(
    levels: &FlatGrid,
    power_table: &[i32],
    options: &RasterWriterOptions,
    passes: u32,
    head_origin: Option<(f64, f64)>,
    profile: &super::MotionProfile,
) -> Result<RasterGcodeBundle, &'static str> {
    write_grayscale_raster_flat_with_analysis_inner(
        levels,
        power_table,
        options,
        passes,
        head_origin,
        true,
        profile,
    )
}

#[allow(clippy::too_many_arguments)]
fn write_grayscale_raster_flat_with_analysis_inner(
    levels: &FlatGrid,
    power_table: &[i32],
    options: &RasterWriterOptions,
    passes: u32,
    head_origin: Option<(f64, f64)>,
    materialize_all_passes: bool,
    profile: &super::MotionProfile,
) -> Result<RasterGcodeBundle, &'static str> {
    let scale = validate_grayscale_flat_options(levels, power_table, options)?;
    let head = head_origin.map(super::normalize_head_origin).transpose()?;
    let passes = passes.max(1);
    let scanlines = build_grayscale_scanlines_flat(levels, power_table, options, head);
    let (body_bytes, body_lines) =
        serialize_scanlines_parallel(&scanlines, options.feed_rate, true, options.compact_modal);
    let initial_xy = head.unwrap_or((0.0, 0.0));
    let analysis = analyze_scanlines(
        &scanlines,
        options.feed_rate,
        passes,
        true,
        initial_xy,
        head,
        profile,
    );
    let burn_hull = super::framing::convex_hull_from_points(analysis.hull_points);
    let (time_estimate, extents) = (analysis.time_estimate, analysis.extents);
    let mode_comment = format!(
        "; Raster mode: grayscale variable power ({} levels)",
        power_table.len()
    );
    let mut header_probe = Vec::with_capacity(380);
    let header_lines =
        append_raster_header_bytes(&mut header_probe, scale, options, &mode_comment, true, head);
    let tail_lines = if head.is_some() { 3 } else { 2 };
    let single_pass_lines = header_lines + body_lines + tail_lines;
    let total_repeated_lines = if passes <= 1 {
        single_pass_lines
    } else {
        let p = passes as usize;
        p * (header_lines + body_lines + 1) + (p - 1) * 2 + tail_lines
    };
    let emit_passes = if materialize_all_passes { passes } else { 1 };
    let out = assemble_raster_gcode_bytes(
        &body_bytes,
        scale,
        options,
        &mode_comment,
        emit_passes,
        head,
        None,
    )
    .expect("uncancellable assembly cannot return None");
    let twin_bundle = super::twin_bundle::encode_grayscale_raster_bundle_from_grid(
        levels,
        power_table,
        &super::twin_bundle::RasterBundleContext {
            scanlines: &scanlines,
            options,
            passes,
            header_lines,
            total_gcode_lines: total_repeated_lines,
            head_origin: head,
        },
    );
    let gcode = String::from_utf8(out).expect("grayscale raster gcode is valid UTF-8");
    Ok(RasterGcodeBundle {
        gcode,
        gcode_lines: if materialize_all_passes {
            total_repeated_lines
        } else {
            single_pass_lines
        },
        time_estimate,
        burn_hull,
        extents,
        twin_bundle,
    })
}
