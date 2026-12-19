use std::ops::Index;

use rayon::prelude::*;

use crate::safety::SafetyError;

/// 行优先连续扁平灰度/二值/分级网格，消除 `Vec<Vec<u8>>` 的逐行堆分配与指针追逐。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatGrid {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl FlatGrid {
    pub fn new(width: usize, height: usize, fill: u8) -> Self {
        Self {
            width,
            height,
            data: vec![fill; width.saturating_mul(height)],
        }
    }

    pub fn from_raw(width: usize, height: usize, data: Vec<u8>) -> Result<Self, &'static str> {
        if width.checked_mul(height) != Some(data.len()) {
            return Err("flat grid buffer length does not match dimensions");
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    pub fn from_rows(rows: &[Vec<u8>]) -> Result<Self, &'static str> {
        let height = rows.len();
        let width = rows.first().map_or(0, Vec::len);
        if rows.iter().any(|row| row.len() != width) {
            return Err("raster bitmap is ragged");
        }
        let mut data = Vec::with_capacity(width.saturating_mul(height));
        for row in rows {
            data.extend_from_slice(row);
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub fn row(&self, y: usize) -> &[u8] {
        let start = y * self.width;
        &self.data[start..start + self.width]
    }

    pub fn rows(&self) -> impl ExactSizeIterator<Item = &[u8]> {
        (0..self.height).map(|y| self.row(y))
    }

    pub fn to_rows(&self) -> Vec<Vec<u8>> {
        self.rows().map(|r| r.to_vec()).collect()
    }
}

impl Index<usize> for FlatGrid {
    type Output = [u8];

    fn index(&self, y: usize) -> &Self::Output {
        self.row(y)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DitherAlgorithm {
    Threshold,
    FloydSteinberg,
    Atkinson,
    SierraLite,
    /// Jarvis–Judice–Ninke（LightBurn 对照片的推荐算法，2026-11-16）
    JarvisJudiceNinke,
    Stucki,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RasterSegment {
    pub axis: &'static str,
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RasterPlan {
    pub horizontal: Vec<RasterSegment>,
    pub vertical: Vec<RasterSegment>,
    pub selected_axis: &'static str,
    pub output_strategy: &'static str,
}

fn distinct_scanline_count(segments: &[RasterSegment]) -> usize {
    // runs_horizontal / runs_vertical 按 line 单调递增产出，O(N) 计数无需 BTreeSet
    let mut count = 0usize;
    let mut prev: Option<usize> = None;
    for seg in segments {
        if prev != Some(seg.line) {
            count += 1;
            prev = Some(seg.line);
        }
    }
    count
}

fn select_output_strategy(
    selected: &[RasterSegment],
    output_strategy: &str,
) -> Result<&'static str, &'static str> {
    match output_strategy {
        "segment" => Ok("segment"),
        "scanline" => Ok("scanline"),
        "auto" => {
            let scanlines = distinct_scanline_count(selected);
            if scanlines > 0 && selected.len() >= scanlines * 2 {
                Ok("scanline")
            } else {
                Ok("segment")
            }
        }
        _ => Err("unknown raster output strategy"),
    }
}

pub fn raster_plan(bitmap: &[Vec<u8>], output_strategy: &str) -> Result<RasterPlan, &'static str> {
    raster_plan_with_direction(bitmap, "auto", output_strategy)
}

pub fn raster_plan_with_direction(
    bitmap: &[Vec<u8>],
    scan_direction: &str,
    output_strategy: &str,
) -> Result<RasterPlan, &'static str> {
    let width = bitmap.first().map_or(0, Vec::len);
    if bitmap.iter().any(|row| row.len() != width) {
        return Err("raster bitmap is ragged");
    }
    let (horizontal, vertical, selected_axis) = match scan_direction {
        "horizontal" => (runs_horizontal(bitmap), Vec::new(), "horizontal"),
        "vertical" => (Vec::new(), runs_vertical(bitmap), "vertical"),
        "auto" => {
            let horizontal = runs_horizontal(bitmap);
            let vertical = runs_vertical(bitmap);
            let axis = if !vertical.is_empty() && vertical.len() < horizontal.len() {
                "vertical"
            } else {
                "horizontal"
            };
            (horizontal, vertical, axis)
        }
        _ => return Err("unknown raster scan direction"),
    };
    let selected = if selected_axis == "vertical" {
        &vertical
    } else {
        &horizontal
    };
    let output_strategy = select_output_strategy(selected, output_strategy)?;
    Ok(RasterPlan {
        horizontal,
        vertical,
        selected_axis,
        output_strategy,
    })
}

/// 基于扁平网格生成光栅行程计划（仅按 `scan_direction` 扫所需轴向，大网格水平扫描走多核并行）。
pub fn raster_plan_flat(
    grid: &FlatGrid,
    scan_direction: &str,
    output_strategy: &str,
) -> Result<RasterPlan, &'static str> {
    if grid.width.checked_mul(grid.height) != Some(grid.data.len()) {
        return Err("raster bitmap is ragged");
    }
    let (horizontal, vertical, selected_axis) = match scan_direction {
        "horizontal" => (runs_horizontal_flat(grid), Vec::new(), "horizontal"),
        "vertical" => (Vec::new(), runs_vertical_flat(grid), "vertical"),
        "auto" => {
            let horizontal = runs_horizontal_flat(grid);
            let vertical = runs_vertical_flat(grid);
            let axis = if !vertical.is_empty() && vertical.len() < horizontal.len() {
                "vertical"
            } else {
                "horizontal"
            };
            (horizontal, vertical, axis)
        }
        _ => return Err("unknown raster scan direction"),
    };
    let selected = if selected_axis == "vertical" {
        &vertical
    } else {
        &horizontal
    };
    let output_strategy = select_output_strategy(selected, output_strategy)?;
    Ok(RasterPlan {
        horizontal,
        vertical,
        selected_axis,
        output_strategy,
    })
}

fn scan_row_runs(line: usize, row: &[u8], out: &mut Vec<RasterSegment>) {
    let mut x = 0usize;
    let w = row.len();
    while x < w {
        if row[x] != 0 {
            x += 1;
            continue;
        }
        let begin = x;
        x += 1;
        while x < w && row[x] == 0 {
            x += 1;
        }
        out.push(RasterSegment {
            axis: "horizontal",
            line,
            start: begin,
            end: x,
        });
    }
}

fn runs_horizontal_flat(grid: &FlatGrid) -> Vec<RasterSegment> {
    if grid.is_empty() {
        return Vec::new();
    }
    if grid.height >= 128 && grid.data.len() >= 65_536 {
        let per_row: Vec<Vec<RasterSegment>> = grid
            .data
            .par_chunks_exact(grid.width)
            .enumerate()
            .map(|(line, row)| {
                let mut segs = Vec::new();
                scan_row_runs(line, row, &mut segs);
                segs
            })
            .collect();
        let total: usize = per_row.iter().map(Vec::len).sum();
        let mut result = Vec::with_capacity(total);
        for segs in per_row {
            result.extend(segs);
        }
        return result;
    }
    let mut result = Vec::new();
    for (line, row) in grid.data.chunks_exact(grid.width).enumerate() {
        scan_row_runs(line, row, &mut result);
    }
    result
}

fn runs_vertical_flat(grid: &FlatGrid) -> Vec<RasterSegment> {
    if grid.is_empty() {
        return Vec::new();
    }
    let mut result = Vec::new();
    let w = grid.width;
    for line in 0..w {
        let mut y = 0usize;
        while y < grid.height {
            if grid.data[y * w + line] != 0 {
                y += 1;
                continue;
            }
            let begin = y;
            y += 1;
            while y < grid.height && grid.data[y * w + line] == 0 {
                y += 1;
            }
            result.push(RasterSegment {
                axis: "vertical",
                line,
                start: begin,
                end: y,
            });
        }
    }
    result
}

fn runs_horizontal(bitmap: &[Vec<u8>]) -> Vec<RasterSegment> {
    let mut result = Vec::new();
    for (line, row) in bitmap.iter().enumerate() {
        scan_row_runs(line, row, &mut result);
    }
    result
}

fn runs_vertical(bitmap: &[Vec<u8>]) -> Vec<RasterSegment> {
    let width = bitmap.first().map_or(0, Vec::len);
    let mut result = Vec::new();
    for line in 0..width {
        let mut start = None;
        for (index, value) in bitmap
            .iter()
            .map(|row| row[line])
            .chain(std::iter::once(255))
            .enumerate()
        {
            if value == 0 && start.is_none() {
                start = Some(index);
            }
            if value != 0
                && let Some(begin) = start.take()
            {
                result.push(RasterSegment {
                    axis: "vertical",
                    line,
                    start: begin,
                    end: index,
                });
            }
        }
    }
    result
}

/// 按原串行扫描顺序构造反向拉取表 `(src_dx, src_dy, weight)`，其中 `src_dy <= 0`，
/// 严格按 `(src_dy 升序, src_dx 升序)` 排序以保持每次 `.clamp(0.0, 255.0)` 顺序与原扩散完全逐位一致。
fn gather_kernel(algorithm: DitherAlgorithm) -> Vec<(isize, isize, f64)> {
    let mut taps: Vec<(isize, isize, f64)> = diffusion_kernel(algorithm)
        .iter()
        .map(|&(dx, dy, w)| (-dx, -dy, w))
        .collect();
    taps.sort_by_key(|&(sdx, sdy, _)| (sdy, sdx));
    taps
}

/// 扁平连续像素切片的精确波前并行误差扩散（零 `unsafe`，100% 逐位等价于原串行 `dither_f64`；
/// 支持直接读取 `&[u8]` 或 `&[f64]`，避免把 400 万 `u8` 先展开成 32 MB `Vec<f64>`）。
fn dither_slice_generic<T>(
    src: &[T],
    width: usize,
    height: usize,
    algorithm: DitherAlgorithm,
    threshold: f64,
) -> FlatGrid
where
    T: Copy + Into<f64> + Sync,
{
    if width == 0 || height == 0 {
        return FlatGrid::new(width, height, 255);
    }
    if algorithm == DitherAlgorithm::Threshold {
        let data: Vec<u8> = if src.len() >= 32_768 {
            src.par_iter()
                .map(|&v| if v.into() <= threshold { 0 } else { 255 })
                .collect()
        } else {
            src.iter()
                .map(|&v| if v.into() <= threshold { 0 } else { 255 })
                .collect()
        };
        return FlatGrid {
            width,
            height,
            data,
        };
    }

    // 小图走无同步单线程扁平扩散（同样 100% 逐位一致，零线程唤醒开销）
    let num_threads = rayon::current_num_threads().min(height / 8).max(1);
    if num_threads <= 1 || width * height < 32_768 {
        let mut work: Vec<f64> = src.iter().map(|&v| v.into()).collect();
        let kernel = diffusion_kernel(algorithm);
        let mut data = vec![0_u8; width * height];
        for y in 0..height {
            let row_off = y * width;
            for x in 0..width {
                let old = work[row_off + x];
                let new = if old < 128.0 { 0_u8 } else { 255_u8 };
                data[row_off + x] = new;
                let error = old - f64::from(new);
                for &(dx, dy, weight) in kernel {
                    let nx = x as isize + dx;
                    let ny = y as isize + dy;
                    if nx >= 0 && ny >= 0 && (nx as usize) < width && (ny as usize) < height {
                        let slot = &mut work[ny as usize * width + nx as usize];
                        *slot = (*slot + error * weight).clamp(0.0, 255.0);
                    }
                }
            }
        }
        return FlatGrid {
            width,
            height,
            data,
        };
    }

    // 无自旋、无原子等待的斜切块波前并行（Skewed Tile Wavefront，零 unsafe，100% 数学无死锁，
    // 任意高并发调用均不会在共享 Rayon 线程池内饿死，且与原串行 dither_f64 逐像素逐位一致）。
    // 在倾斜坐标 u = x + slope * y 中，所有扩散依赖均满足 y' <= y 且 u' <= u，
    // 按 (ty, tu) 矩形网格划分后，同波次 wave = ty + tu 内所有块互相 100% 独立且独占不同行带 ty。
    const TILE_H: usize = 32;
    const TILE_U: usize = 128;
    const MAX_DY: usize = 2;
    const MAX_HALO_L: usize = 6; // (MAX_DY + 1) * max_slope = 3 * 2 = 6
    const STRIDE: usize = TILE_U + MAX_HALO_L;

    let kernel = diffusion_kernel(algorithm);
    let dy_max = kernel
        .iter()
        .map(|&(_, dy, _)| dy as usize)
        .max()
        .unwrap_or(1);
    let slope = kernel
        .iter()
        .map(|&(dx, _, _)| dx.unsigned_abs())
        .max()
        .unwrap_or(1);
    let halo_l = (dy_max + 1) * slope;
    debug_assert!(dy_max <= MAX_DY && halo_l <= MAX_HALO_L && TILE_U > halo_l);

    // 预计算相对一维偏移 back_off = -(sdy * STRIDE + du) > 0，内层只需做减法避免二维乘法
    let taps: Vec<(usize, isize, isize, f64)> = gather_kernel(algorithm)
        .into_iter()
        .map(|(sdx, sdy, w)| {
            let du = sdx + (slope as isize) * sdy;
            let back = -(sdy * STRIDE as isize + du);
            debug_assert!(back > 0);
            (back as usize, sdx, sdy, w)
        })
        .collect();

    let ny = height.div_ceil(TILE_H);
    let u_total = width + slope * height.saturating_sub(1);
    let nu = u_total.div_ceil(TILE_U);
    let mut out_data = vec![0_u8; width * height];

    struct BandMeta {
        y0: usize,
        th: usize,
        tu_min: usize,
        tu_max: usize,
    }
    struct BandState<'a> {
        ty: usize,
        meta: BandMeta,
        out: &'a mut [u8],
        /// 上一块 `(ty, tu - 1)` 留下的最右 `halo_l` 列误差，直接供下一波 `(ty, tu)` 原地消费。
        right: [[f64; MAX_HALO_L]; TILE_H],
    }

    let mut metas: Vec<BandMeta> = Vec::with_capacity(ny);
    let mut band_u_bounds: Vec<(usize, usize)> = Vec::with_capacity(ny);
    let mut bottom_rows: Vec<Vec<f64>> = Vec::with_capacity(ny);
    for ty in 0..ny {
        let y0 = ty * TILE_H;
        let y1 = (y0 + TILE_H).min(height);
        let th = y1 - y0;
        let u_band_min = slope * y0;
        let u_band_max = slope * (y1 - 1) + width;
        let tu_min = u_band_min / TILE_U;
        let tu_max = (u_band_max - 1) / TILE_U;
        let u_base = tu_min * TILE_U;
        let u_len = (tu_max - tu_min + 1) * TILE_U;
        metas.push(BandMeta {
            y0,
            th,
            tu_min,
            tu_max,
        });
        band_u_bounds.push((u_base, u_len));
        // 最后一行带的底边不会被任何后续行带读取，跳过分配
        if ty + 1 < ny {
            bottom_rows.push(vec![0.0_f64; dy_max * u_len]);
        } else {
            bottom_rows.push(Vec::new());
        }
    }

    let mut bands: Vec<BandState<'_>> = out_data
        .chunks_mut(TILE_H * width)
        .enumerate()
        .zip(metas)
        .map(|((ty, out), meta)| BandState {
            ty,
            meta,
            out,
            right: [[0.0; MAX_HALO_L]; TILE_H],
        })
        .collect();

    let process_tile = |band: &mut BandState<'_>,
                        tu: usize,
                        prev_bottom: Option<(&[f64], usize, usize)>|
     -> (usize, usize, [[f64; TILE_U]; MAX_DY]) {
        let y0 = band.meta.y0;
        let th = band.meta.th;
        let u0 = tu * TILE_U;

        // 局部误差表全部常驻栈上 L1 缓存：(dy_max + TILE_H) × (halo_l + TILE_U) ≈ 36 KB
        let mut local_err = [0.0_f64; (MAX_DY + TILE_H) * STRIDE];

        // 1. 填充顶部光环（来自前一行带 ty - 1 已完成的底边 dy_max 行）
        if let Some((prev_buf, prev_u_base, prev_u_len)) = prev_bottom {
            for hr in 0..dy_max {
                let src_row = &prev_buf[hr * prev_u_len..(hr + 1) * prev_u_len];
                let dst_row = &mut local_err[hr * STRIDE..hr * STRIDE + halo_l + TILE_U];
                for (idx, slot) in dst_row.iter_mut().enumerate() {
                    let u_signed = u0 as isize + idx as isize - halo_l as isize;
                    if u_signed >= prev_u_base as isize {
                        let off = (u_signed as usize) - prev_u_base;
                        if off < prev_u_len {
                            *slot = src_row[off];
                        }
                    }
                }
            }
        }

        // 2. 填充左侧光环（来自本行带上一块 tu - 1 留下的 right 边界）
        if tu > band.meta.tu_min {
            for (r, right_row) in band.right.iter().enumerate().take(th) {
                let dst_off = (dy_max + r) * STRIDE;
                local_err[dst_off..dst_off + halo_l].copy_from_slice(&right_row[..halo_l]);
            }
        }

        // 3. 块内按行逐像素精确拉取误差并写出
        let safe_x_end = width.saturating_sub(slope);
        for r in 0..th {
            let y = y0 + r;
            let sy = slope * y;
            let c_start = sy.saturating_sub(u0).min(TILE_U);
            let c_end = (sy + width).saturating_sub(u0).min(TILE_U);
            let row_err_off = (dy_max + r) * STRIDE;
            let src_row = &src[y * width..(y + 1) * width];
            let out_row = &mut band.out[r * width..(r + 1) * width];

            if y >= dy_max && c_start < c_end {
                let x_first = u0 + c_start - sy;
                let x_last = u0 + c_end - 1 - sy;
                if x_first >= slope && x_last < safe_x_end {
                    // 内部快路径（>99% 像素）：按常用核编译期展开单维后向偏移，消除动态循环与越界检查
                    let mut x = x_first;
                    match algorithm {
                        DitherAlgorithm::FloydSteinberg => {
                            // 串行顺序对应 gather: (-1,-1,1/16), (0,-1,5/16), (+1,-1,3/16), (-1,0,7/16)
                            // slope = 1 => du = sdx + sdy: (-2,-1), (-1,-1), (0,-1), (-1,0)
                            const B0: usize = STRIDE + 2;
                            const B1: usize = STRIDE + 1;
                            const B2: usize = STRIDE;
                            const B3: usize = 1;
                            for c in c_start..c_end {
                                let cur_idx = row_err_off + halo_l + c;
                                let mut val: f64 = src_row[x].into();
                                val = (val + local_err[cur_idx - B0] * (1.0 / 16.0))
                                    .clamp(0.0, 255.0);
                                val = (val + local_err[cur_idx - B1] * (5.0 / 16.0))
                                    .clamp(0.0, 255.0);
                                val = (val + local_err[cur_idx - B2] * (3.0 / 16.0))
                                    .clamp(0.0, 255.0);
                                val = (val + local_err[cur_idx - B3] * (7.0 / 16.0))
                                    .clamp(0.0, 255.0);
                                let new = if val < 128.0 { 0_u8 } else { 255_u8 };
                                out_row[x] = new;
                                local_err[cur_idx] = val - f64::from(new);
                                x += 1;
                            }
                        }
                        DitherAlgorithm::JarvisJudiceNinke => {
                            // slope = 2; sdy=-2: sdx=-2..=2 -> back = 2*STRIDE + 4 - sdx
                            // sdy=-1: sdx=-2..=2 -> back = STRIDE + 2 - sdx; sdy=0: sdx=-2,-1 -> back = 2,1
                            const J_TAPS: [(usize, f64); 12] = [
                                (2 * STRIDE + 6, 1.0 / 48.0),
                                (2 * STRIDE + 5, 3.0 / 48.0),
                                (2 * STRIDE + 4, 5.0 / 48.0),
                                (2 * STRIDE + 3, 3.0 / 48.0),
                                (2 * STRIDE + 2, 1.0 / 48.0),
                                (STRIDE + 4, 3.0 / 48.0),
                                (STRIDE + 3, 5.0 / 48.0),
                                (STRIDE + 2, 7.0 / 48.0),
                                (STRIDE + 1, 5.0 / 48.0),
                                (STRIDE, 3.0 / 48.0),
                                (2, 5.0 / 48.0),
                                (1, 7.0 / 48.0),
                            ];
                            for c in c_start..c_end {
                                let cur_idx = row_err_off + halo_l + c;
                                let mut val: f64 = src_row[x].into();
                                for &(b, w) in &J_TAPS {
                                    val = (val + local_err[cur_idx - b] * w).clamp(0.0, 255.0);
                                }
                                let new = if val < 128.0 { 0_u8 } else { 255_u8 };
                                out_row[x] = new;
                                local_err[cur_idx] = val - f64::from(new);
                                x += 1;
                            }
                        }
                        _ => {
                            for c in c_start..c_end {
                                let mut val: f64 = src_row[x].into();
                                let cur_idx = row_err_off + halo_l + c;
                                for &(back_off, _sdx, _sdy, weight) in &taps {
                                    val = (val + local_err[cur_idx - back_off] * weight)
                                        .clamp(0.0, 255.0);
                                }
                                let new = if val < 128.0 { 0_u8 } else { 255_u8 };
                                out_row[x] = new;
                                local_err[cur_idx] = val - f64::from(new);
                                x += 1;
                            }
                        }
                    }
                    continue;
                }
            }

            // 边界路径：严格校验全局 (y + sdy, x + sdx) 越界
            for c in c_start..c_end {
                let x = u0 + c - sy;
                let mut val: f64 = src_row[x].into();
                let cur_idx = row_err_off + halo_l + c;
                for &(back_off, sdx, sdy, weight) in &taps {
                    let gx = x as isize + sdx;
                    let gy = y as isize + sdy;
                    if gx < 0 || gy < 0 || (gx as usize) >= width {
                        continue;
                    }
                    val = (val + local_err[cur_idx - back_off] * weight).clamp(0.0, 255.0);
                }
                let new = if val < 128.0 { 0_u8 } else { 255_u8 };
                out_row[x] = new;
                local_err[cur_idx] = val - f64::from(new);
            }
        }

        // 4. 原地更新本行带给下一块 (ty, tu + 1) 的左侧光环
        for (r, right_row) in band.right.iter_mut().enumerate().take(th) {
            let src_off = (dy_max + r) * STRIDE + TILE_U;
            right_row[..halo_l].copy_from_slice(&local_err[src_off..src_off + halo_l]);
        }

        // 5. 提取本块最底 dy_max 行给下一行带 ty + 1 使用
        let mut bottom_out = [[0.0_f64; TILE_U]; MAX_DY];
        if band.ty + 1 < ny {
            for (hr, dst) in bottom_out.iter_mut().enumerate().take(dy_max) {
                let src_off = (dy_max + th - dy_max + hr) * STRIDE + halo_l;
                dst.copy_from_slice(&local_err[src_off..src_off + TILE_U]);
            }
        }
        (band.ty, tu, bottom_out)
    };

    let total_waves = ny + nu - 1;
    let mut wave_bottoms: Vec<(usize, usize, [[f64; TILE_U]; MAX_DY])> = Vec::with_capacity(ny);

    for wave in 0..total_waves {
        let mut ty_lo = wave.saturating_sub(nu - 1);
        let mut ty_hi = wave.min(ny - 1);
        while ty_lo <= ty_hi && wave - ty_lo > bands[ty_lo].meta.tu_max {
            ty_lo += 1;
        }
        while ty_lo <= ty_hi && wave - ty_hi < bands[ty_hi].meta.tu_min {
            if ty_hi == 0 {
                ty_lo = 1;
                break;
            }
            ty_hi -= 1;
        }
        if ty_lo > ty_hi {
            continue;
        }
        let active = &mut bands[ty_lo..=ty_hi];
        let bottom_ref = &bottom_rows;
        let u_bounds_ref = &band_u_bounds;

        wave_bottoms.clear();
        if active.len() <= 2 {
            for band in active.iter_mut() {
                let tu = wave - band.ty;
                let prev = if band.ty > 0 {
                    let (pb, pl) = u_bounds_ref[band.ty - 1];
                    Some((bottom_ref[band.ty - 1].as_slice(), pb, pl))
                } else {
                    None
                };
                wave_bottoms.push(process_tile(band, tu, prev));
            }
        } else {
            active
                .par_iter_mut()
                .map(|band| {
                    let tu = wave - band.ty;
                    let prev = if band.ty > 0 {
                        let (pb, pl) = u_bounds_ref[band.ty - 1];
                        Some((bottom_ref[band.ty - 1].as_slice(), pb, pl))
                    } else {
                        None
                    };
                    process_tile(band, tu, prev)
                })
                .collect_into_vec(&mut wave_bottoms);
        }

        for &(ty, tu, ref block_bottom) in &wave_bottoms {
            if ty + 1 < ny {
                let (u_base, u_len) = band_u_bounds[ty];
                let off = tu * TILE_U - u_base;
                let dst_buf = &mut bottom_rows[ty];
                for (hr, row_vals) in block_bottom.iter().enumerate().take(dy_max) {
                    let dst_start = hr * u_len + off;
                    dst_buf[dst_start..dst_start + TILE_U].copy_from_slice(row_vals);
                }
            }
        }
    }

    FlatGrid {
        width,
        height,
        data: out_data,
    }
}

/// 扁平 `u8` 像素缓冲的精确波前并行抖动（直接读取 `GrayImage::as_raw()`，免 `Vec<Vec<f64>>` 分配）。
pub fn dither_u8_flat(
    src: &[u8],
    width: usize,
    height: usize,
    algorithm: DitherAlgorithm,
    threshold: f64,
) -> FlatGrid {
    dither_slice_generic(src, width, height, algorithm, threshold)
}

/// 蛇形误差扩散（2026-12-13 起照片抖动的默认走法，融合技术书 r107）：偶数行从左往右、奇数行从右往左，
/// 奇数行的扩散核左右镜像，减轻误差总往同一侧推出来的成串斜纹与竖纹；每次累加后仍把像素值截到 0–255，
/// 与 [`dither_u8_flat`] 相同。相邻两行方向相反，下一行要等上一行整行算完，所以单线程逐行扫描。
/// 阈值模式没有扩散，直接交给 [`dither_u8_flat`]。
pub fn dither_u8_flat_serpentine(
    src: &[u8],
    width: usize,
    height: usize,
    algorithm: DitherAlgorithm,
    threshold: f64,
) -> FlatGrid {
    if algorithm == DitherAlgorithm::Threshold || width == 0 || height == 0 {
        return dither_slice_generic(src, width, height, algorithm, threshold);
    }
    let kernel = diffusion_kernel(algorithm);
    let mut work: Vec<f64> = src.iter().map(|&v| f64::from(v)).collect();
    let mut data = vec![0_u8; width * height];
    for y in 0..height {
        let right_to_left = y % 2 == 1;
        for step in 0..width {
            let x = if right_to_left {
                width - 1 - step
            } else {
                step
            };
            let old = work[y * width + x];
            let new = if old < 128.0 { 0_u8 } else { 255_u8 };
            data[y * width + x] = new;
            let error = old - f64::from(new);
            for &(dx, dy, weight) in kernel {
                let dx = if right_to_left { -dx } else { dx };
                let nx = x as isize + dx;
                let ny = y + dy as usize;
                if nx < 0 || nx as usize >= width || ny >= height {
                    continue;
                }
                let slot = &mut work[ny * width + nx as usize];
                *slot = (*slot + error * weight).clamp(0.0, 255.0);
            }
        }
    }
    FlatGrid {
        width,
        height,
        data,
    }
}

/// 中间调伽马：`out = 255 × (v / 255)^gamma`，0 与 255 不变。`gamma > 1` 中间调变暗（多出光），
/// `gamma < 1` 中间调变亮（少出光）；`gamma == 1` 原样返回。材料变黑程度与功率不成正比，
/// 用它把中间调拉回来。`gamma` 须为有限正数。
pub fn apply_tone_gamma(src: &[u8], gamma: f64) -> Result<Vec<u8>, SafetyError> {
    if !gamma.is_finite() || gamma <= 0.0 {
        return Err(SafetyError("伽马须为有限正数"));
    }
    if (gamma - 1.0).abs() < 1e-12 {
        return Ok(src.to_vec());
    }
    let mut lut = [0_u8; 256];
    for (v, slot) in lut.iter_mut().enumerate() {
        *slot = (255.0 * (v as f64 / 255.0).powf(gamma))
            .round()
            .clamp(0.0, 255.0) as u8;
    }
    Ok(src.iter().map(|&v| lut[usize::from(v)]).collect())
}

pub fn dither(input: &[Vec<f32>], algorithm: DitherAlgorithm, threshold: f32) -> Vec<Vec<u8>> {
    let h = input.len();
    let w = input.first().map_or(0, Vec::len);
    let mut flat = Vec::with_capacity(w * h);
    for row in input {
        flat.extend(row.iter().map(|&v| f64::from(v)));
    }
    dither_slice_generic(&flat, w, h, algorithm, f64::from(threshold)).to_rows()
}

pub fn dither_f64(input: &[Vec<f64>], algorithm: DitherAlgorithm, threshold: f64) -> Vec<Vec<u8>> {
    let h = input.len();
    let w = input.first().map_or(0, Vec::len);
    let mut flat = Vec::with_capacity(w * h);
    for row in input {
        flat.extend_from_slice(row);
    }
    dither_slice_generic(&flat, w, h, algorithm, threshold).to_rows()
}

/// 误差扩散核 `(dx, dy, 权重)`；`Threshold` 没有扩散核。
/// Floyd–Steinberg、Sierra Lite、Jarvis、Stucki 的权重和为 1；Atkinson 按原算法只扩散 6/8 的误差。
pub fn diffusion_kernel(algorithm: DitherAlgorithm) -> &'static [(isize, isize, f64)] {
    match algorithm {
        DitherAlgorithm::Threshold => &[],
        DitherAlgorithm::FloydSteinberg => &[
            (1, 0, 7.0 / 16.0),
            (-1, 1, 3.0 / 16.0),
            (0, 1, 5.0 / 16.0),
            (1, 1, 1.0 / 16.0),
        ],
        DitherAlgorithm::Atkinson => &[
            (1, 0, 1.0 / 8.0),
            (2, 0, 1.0 / 8.0),
            (-1, 1, 1.0 / 8.0),
            (0, 1, 1.0 / 8.0),
            (1, 1, 1.0 / 8.0),
            (0, 2, 1.0 / 8.0),
        ],
        DitherAlgorithm::SierraLite => &[(1, 0, 2.0 / 4.0), (-1, 1, 1.0 / 4.0), (0, 1, 1.0 / 4.0)],
        DitherAlgorithm::JarvisJudiceNinke => &[
            (1, 0, 7.0 / 48.0),
            (2, 0, 5.0 / 48.0),
            (-2, 1, 3.0 / 48.0),
            (-1, 1, 5.0 / 48.0),
            (0, 1, 7.0 / 48.0),
            (1, 1, 5.0 / 48.0),
            (2, 1, 3.0 / 48.0),
            (-2, 2, 1.0 / 48.0),
            (-1, 2, 3.0 / 48.0),
            (0, 2, 5.0 / 48.0),
            (1, 2, 3.0 / 48.0),
            (2, 2, 1.0 / 48.0),
        ],
        DitherAlgorithm::Stucki => &[
            (1, 0, 8.0 / 42.0),
            (2, 0, 4.0 / 42.0),
            (-2, 1, 2.0 / 42.0),
            (-1, 1, 4.0 / 42.0),
            (0, 1, 8.0 / 42.0),
            (1, 1, 4.0 / 42.0),
            (2, 1, 2.0 / 42.0),
            (-2, 2, 1.0 / 42.0),
            (-1, 2, 2.0 / 42.0),
            (0, 2, 4.0 / 42.0),
            (1, 2, 2.0 / 42.0),
            (2, 2, 1.0 / 42.0),
        ],
    }
}

const BAYER_8X8: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// 扁平多核 8×8 Bayer 有序抖动（输入 0 = 黑）。
pub fn ordered_dither_u8_flat(src: &[u8], width: usize, height: usize) -> FlatGrid {
    if width == 0 || height == 0 {
        return FlatGrid::new(width, height, 255);
    }
    let mut data = vec![255_u8; width * height];
    let fill_row = |y: usize, dst: &mut [u8]| {
        let src_row = &src[y * width..(y + 1) * width];
        let bayer_row = &BAYER_8X8[y & 7];
        for (x, (&px, out)) in src_row.iter().zip(dst.iter_mut()).enumerate() {
            let darkness = 1.0 - f64::from(px) / 255.0;
            let level = (f64::from(bayer_row[x & 7]) + 0.5) / 64.0;
            *out = if darkness > level { 0 } else { 255 };
        }
    };
    if data.len() >= 32_768 {
        data.par_chunks_exact_mut(width)
            .enumerate()
            .for_each(|(y, row)| fill_row(y, row));
    } else {
        for (y, row) in data.chunks_exact_mut(width).enumerate() {
            fill_row(y, row);
        }
    }
    FlatGrid {
        width,
        height,
        data,
    }
}

/// 8×8 Bayer 有序抖动（LightBurn Ordered）：规则网格点阵，适合大面积纯色。输入 0 = 黑。
pub fn ordered_dither(input: &[Vec<f64>]) -> Vec<Vec<u8>> {
    input
        .iter()
        .enumerate()
        .map(|(y, row)| {
            row.iter()
                .enumerate()
                .map(|(x, v)| {
                    let darkness = 1.0 - (v / 255.0).clamp(0.0, 1.0);
                    let level = (f64::from(BAYER_8X8[y % 8][x % 8]) + 0.5) / 64.0;
                    if darkness > level { 0 } else { 255 }
                })
                .collect()
        })
        .collect()
}

/// 半径 `r` 的圆与边长 `cell`、同中心的正方形交集占正方形面积的比例（0..=1，随 r 单调增）。
/// 网点从圆点长到铺满整格，面积比例与灰度线性对应。
fn spot_area_fraction(r: f64, cell: f64) -> f64 {
    let s = cell / 2.0;
    if r <= 0.0 {
        return 0.0;
    }
    if r <= s {
        return std::f64::consts::PI * r * r / (cell * cell);
    }
    if r >= s * std::f64::consts::SQRT_2 {
        return 1.0;
    }
    let segment = r * r * (s / r).acos() - s * (r * r - s * s).sqrt();
    ((std::f64::consts::PI * r * r - 4.0 * segment) / (cell * cell)).clamp(0.0, 1.0)
}

/// 扁平多核网点加网：用扁平 2D 网格数组替代 `HashMap<(i64, i64), _>` 消除百万次哈希查找。
pub fn halftone_screen_u8_flat(
    src: &[u8],
    width: usize,
    height: usize,
    cell_px: f64,
    angle_deg: f64,
    average_cells: bool,
) -> FlatGrid {
    if width == 0 || height == 0 || !(cell_px.is_finite() && cell_px > 0.0 && angle_deg.is_finite())
    {
        return FlatGrid::new(width, height, 255);
    }
    let (sin, cos) = angle_deg.to_radians().sin_cos();

    let mut data = vec![255_u8; width * height];
    if !average_cells {
        let fill_row = |y: usize, dst: &mut [u8]| {
            let py = y as f64 + 0.5;
            let src_row = &src[y * width..(y + 1) * width];
            for (x, (&px_u8, out)) in src_row.iter().zip(dst.iter_mut()).enumerate() {
                let px = x as f64 + 0.5;
                let u = px * cos + py * sin;
                let v = -px * sin + py * cos;
                let i = (u / cell_px).floor();
                let j = (v / cell_px).floor();
                let du = u - (i + 0.5) * cell_px;
                let dv = v - (j + 0.5) * cell_px;
                let d = 1.0 - f64::from(px_u8) / 255.0;
                if d >= 1.0 - 1e-9 || spot_area_fraction((du * du + dv * dv).sqrt(), cell_px) < d {
                    *out = 0;
                }
            }
        };
        if data.len() >= 32_768 {
            data.par_chunks_exact_mut(width)
                .enumerate()
                .for_each(|(y, row)| fill_row(y, row));
        } else {
            for (y, row) in data.chunks_exact_mut(width).enumerate() {
                fill_row(y, row);
            }
        }
        return FlatGrid {
            width,
            height,
            data,
        };
    }

    // 计算四角投影边界；用有限性与安全上限校验防止极小 cell_px 导致整数溢出或越界
    const MAX_FLAT_CELLS: i128 = 4_000_000;
    const SAFE_CELL_COORD: f64 = 1_000_000_000.0;
    let corners = [
        (0.5_f64, 0.5_f64),
        (width as f64 - 0.5, 0.5),
        (0.5, height as f64 - 0.5),
        (width as f64 - 0.5, height as f64 - 0.5),
    ];
    let mut flat_bounds: Option<(i64, i64, i64, i64)> =
        Some((i64::MAX, i64::MIN, i64::MAX, i64::MIN));
    for (px, py) in corners {
        let fi = ((px * cos + py * sin) / cell_px).floor();
        let fj = ((-px * sin + py * cos) / cell_px).floor();
        if !(fi.is_finite()
            && fj.is_finite()
            && fi.abs() <= SAFE_CELL_COORD
            && fj.abs() <= SAFE_CELL_COORD)
        {
            flat_bounds = None;
            break;
        }
        let (i, j) = (fi as i64, fj as i64);
        if let Some((min_i, max_i, min_j, max_j)) = flat_bounds.as_mut() {
            *min_i = (*min_i).min(i);
            *max_i = (*max_i).max(i);
            *min_j = (*min_j).min(j);
            *max_j = (*max_j).max(j);
        }
    }

    let flat_grid_spec = flat_bounds.and_then(|(min_i, max_i, min_j, max_j)| {
        let min_i = min_i - 1;
        let max_i = max_i + 1;
        let min_j = min_j - 1;
        let max_j = max_j + 1;
        let span_i = i128::from(max_i) - i128::from(min_i) + 1;
        let span_j = i128::from(max_j) - i128::from(min_j) + 1;
        if span_i > 0 && span_j > 0 && span_i.saturating_mul(span_j) <= MAX_FLAT_CELLS {
            Some((min_i, min_j, span_i as usize, span_j as usize))
        } else {
            None
        }
    });

    if let Some((min_i, min_j, span_i, span_j)) = flat_grid_spec {
        let mut cells = vec![(0.0_f64, 0_u32); span_i * span_j];
        for y in 0..height {
            let py = y as f64 + 0.5;
            let row = &src[y * width..(y + 1) * width];
            for (x, &px_u8) in row.iter().enumerate() {
                let px = x as f64 + 0.5;
                let i = ((px * cos + py * sin) / cell_px).floor() as i64;
                let j = ((-px * sin + py * cos) / cell_px).floor() as i64;
                let idx = (j - min_j) as usize * span_i + (i - min_i) as usize;
                cells[idx].0 += 1.0 - f64::from(px_u8) / 255.0;
                cells[idx].1 += 1;
            }
        }
        let cell_avg: Vec<f64> = cells
            .into_iter()
            .map(|(sum, n)| if n > 0 { sum / f64::from(n) } else { 0.0 })
            .collect();
        let fill_row = |y: usize, dst: &mut [u8]| {
            let py = y as f64 + 0.5;
            for (x, out) in dst.iter_mut().enumerate() {
                let px = x as f64 + 0.5;
                let u = px * cos + py * sin;
                let v = -px * sin + py * cos;
                let i_f = (u / cell_px).floor();
                let j_f = (v / cell_px).floor();
                let du = u - (i_f + 0.5) * cell_px;
                let dv = v - (j_f + 0.5) * cell_px;
                let idx = (j_f as i64 - min_j) as usize * span_i + (i_f as i64 - min_i) as usize;
                let d = cell_avg[idx];
                if d >= 1.0 - 1e-9 || spot_area_fraction((du * du + dv * dv).sqrt(), cell_px) < d {
                    *out = 0;
                }
            }
        };
        if data.len() >= 32_768 {
            data.par_chunks_exact_mut(width)
                .enumerate()
                .for_each(|(y, row)| fill_row(y, row));
        } else {
            for (y, row) in data.chunks_exact_mut(width).enumerate() {
                fill_row(y, row);
            }
        }
        return FlatGrid {
            width,
            height,
            data,
        };
    }

    // 极端超密 cell 回退到 HashMap
    let mut cells: std::collections::HashMap<(i64, i64), (f64, u32)> =
        std::collections::HashMap::new();
    for y in 0..height {
        let py = y as f64 + 0.5;
        let row = &src[y * width..(y + 1) * width];
        for (x, &px_u8) in row.iter().enumerate() {
            let px = x as f64 + 0.5;
            let i = ((px * cos + py * sin) / cell_px).floor() as i64;
            let j = ((-px * sin + py * cos) / cell_px).floor() as i64;
            let entry = cells.entry((i, j)).or_insert((0.0, 0));
            entry.0 += 1.0 - f64::from(px_u8) / 255.0;
            entry.1 += 1;
        }
    }
    for y in 0..height {
        let py = y as f64 + 0.5;
        let dst = &mut data[y * width..(y + 1) * width];
        for (x, out) in dst.iter_mut().enumerate() {
            let px = x as f64 + 0.5;
            let u = px * cos + py * sin;
            let v = -px * sin + py * cos;
            let i_f = (u / cell_px).floor();
            let j_f = (v / cell_px).floor();
            let du = u - (i_f + 0.5) * cell_px;
            let dv = v - (j_f + 0.5) * cell_px;
            let d = cells
                .get(&(i_f as i64, j_f as i64))
                .map_or(0.0, |(sum, n)| sum / f64::from(*n));
            if d >= 1.0 - 1e-9 || spot_area_fraction((du * du + dv * dv).sqrt(), cell_px) < d {
                *out = 0;
            }
        }
    }
    FlatGrid {
        width,
        height,
        data,
    }
}

/// 扁平多核素描边缘检测（Sobel 高通 + 直方图 Otsu）。
pub fn sketch_edges_u8_flat(src: &[u8], width: usize, height: usize) -> FlatGrid {
    const SKETCH_MIN_EDGE: u8 = 32;
    if width == 0 || height == 0 {
        return FlatGrid::new(width, height, 255);
    }
    let at = |x: isize, y: isize| -> f64 {
        let cx = x.clamp(0, width as isize - 1) as usize;
        let cy = y.clamp(0, height as isize - 1) as usize;
        f64::from(src[cy * width + cx])
    };
    let mut mag = vec![0_u8; width * height];
    let compute_row = |y: usize, dst: &mut [u8]| {
        let yi = y as isize;
        for (x, out) in dst.iter_mut().enumerate() {
            let xi = x as isize;
            let gx = at(xi + 1, yi - 1) + 2.0 * at(xi + 1, yi) + at(xi + 1, yi + 1)
                - at(xi - 1, yi - 1)
                - 2.0 * at(xi - 1, yi)
                - at(xi - 1, yi + 1);
            let gy = at(xi - 1, yi + 1) + 2.0 * at(xi, yi + 1) + at(xi + 1, yi + 1)
                - at(xi - 1, yi - 1)
                - 2.0 * at(xi, yi - 1)
                - at(xi + 1, yi - 1);
            *out = ((gx * gx + gy * gy).sqrt() / 4.0).round().clamp(0.0, 255.0) as u8;
        }
    };
    if mag.len() >= 32_768 {
        mag.par_chunks_exact_mut(width)
            .enumerate()
            .for_each(|(y, row)| compute_row(y, row));
    } else {
        for (y, row) in mag.chunks_exact_mut(width).enumerate() {
            compute_row(y, row);
        }
    }
    let mut histogram = [0_u64; 256];
    let mut any_edge = false;
    for &m in &mag {
        histogram[usize::from(m)] += 1;
        if m >= SKETCH_MIN_EDGE {
            any_edge = true;
        }
    }
    if !any_edge {
        return FlatGrid::new(width, height, 255);
    }
    let threshold = otsu_from_histogram(&histogram, mag.len()).max(SKETCH_MIN_EDGE);
    if mag.len() >= 32_768 {
        mag.par_iter_mut()
            .for_each(|m| *m = if *m > threshold { 0 } else { 255 });
    } else {
        for m in &mut mag {
            *m = if *m > threshold { 0 } else { 255 };
        }
    }
    FlatGrid {
        width,
        height,
        data: mag,
    }
}

/// 扁平灰度量化（同时直接返回分级与对应二值出光掩码）。
pub fn quantize_levels_u8_flat(
    src: &[u8],
    width: usize,
    height: usize,
    levels: u8,
) -> (FlatGrid, FlatGrid) {
    let top = f64::from(levels.max(2) - 1);
    let mut lut_level = [0_u8; 256];
    let mut lut_bin = [255_u8; 256];
    for (v, (lv, bin)) in lut_level.iter_mut().zip(lut_bin.iter_mut()).enumerate() {
        let q = ((1.0 - f64::from(v as u8) / 255.0) * top).round() as u8;
        *lv = q;
        *bin = if q > 0 { 0 } else { 255 };
    }
    let mut lvl_data = vec![0_u8; width * height];
    let mut bin_data = vec![255_u8; width * height];
    for ((&px, lv), bin) in src.iter().zip(lvl_data.iter_mut()).zip(bin_data.iter_mut()) {
        *lv = lut_level[usize::from(px)];
        *bin = lut_bin[usize::from(px)];
    }
    (
        FlatGrid {
            width,
            height,
            data: lvl_data,
        },
        FlatGrid {
            width,
            height,
            data: bin_data,
        },
    )
}

fn otsu_from_histogram(histogram: &[u64; 256], total_pixels: usize) -> u8 {
    let total = total_pixels as f64;
    let sum: f64 = histogram
        .iter()
        .enumerate()
        .map(|(i, n)| i as f64 * *n as f64)
        .sum();
    let mut weight_background = 0.0;
    let mut sum_background = 0.0;
    let mut best = (-1.0, 128_u8);
    for (threshold, &bin) in histogram.iter().enumerate() {
        weight_background += bin as f64;
        if weight_background == 0.0 || weight_background == total {
            continue;
        }
        sum_background += threshold as f64 * bin as f64;
        let mean_background = sum_background / weight_background;
        let mean_foreground = (sum - sum_background) / (total - weight_background);
        let variance = weight_background
            * (total - weight_background)
            * (mean_background - mean_foreground).powi(2);
        if variance > best.0 {
            best = (variance, threshold as u8);
        }
    }
    best.1
}

/// 网点加网。`cell_px` 为网格边长（像素），`angle_deg` 为网格角度。
/// `average_cells = true`（Halftone）：每格先求平均灰度，再画一个面积与之成比例的圆点；
/// `false`（Newsprint）：逐像素与网点阈值比较，网点随局部明暗变大变小。输入 0 = 黑，输出 0 = 出光。
pub fn halftone_screen(
    input: &[Vec<f64>],
    cell_px: f64,
    angle_deg: f64,
    average_cells: bool,
) -> Vec<Vec<u8>> {
    let h = input.len();
    let w = input.first().map_or(0, Vec::len);
    let mut output = vec![vec![255_u8; w]; h];
    if !(cell_px.is_finite() && cell_px > 0.0 && angle_deg.is_finite()) {
        return output;
    }
    let (sin, cos) = angle_deg.to_radians().sin_cos();
    let locate = |x: usize, y: usize| {
        let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
        let u = px * cos + py * sin;
        let v = -px * sin + py * cos;
        let (i, j) = ((u / cell_px).floor(), (v / cell_px).floor());
        let du = u - (i + 0.5) * cell_px;
        let dv = v - (j + 0.5) * cell_px;
        ((i as i64, j as i64), (du * du + dv * dv).sqrt())
    };
    let darkness = |value: f64| 1.0 - (value / 255.0).clamp(0.0, 1.0);
    let mut cells: std::collections::HashMap<(i64, i64), (f64, u32)> =
        std::collections::HashMap::new();
    if average_cells {
        for (y, row) in input.iter().enumerate() {
            for (x, value) in row.iter().enumerate() {
                let entry = cells.entry(locate(x, y).0).or_insert((0.0, 0));
                entry.0 += darkness(*value);
                entry.1 += 1;
            }
        }
    }
    for (y, row) in input.iter().enumerate() {
        for (x, value) in row.iter().enumerate() {
            let (key, distance) = locate(x, y);
            let d = if average_cells {
                cells.get(&key).map_or(0.0, |(sum, n)| sum / f64::from(*n))
            } else {
                darkness(*value)
            };
            if d >= 1.0 - 1e-9 || spot_area_fraction(distance, cell_px) < d {
                output[y][x] = 0;
            }
        }
    }
    output
}

/// 素描（LightBurn Sketch）：Sobel 高通，只在明暗交界处出光；平坦区域不出光。
/// 门限取梯度幅值的 Otsu 阈值，且不低于 `SKETCH_MIN_EDGE`（避免噪声满版出光）。
pub fn sketch_edges(input: &[Vec<f64>]) -> Vec<Vec<u8>> {
    const SKETCH_MIN_EDGE: u8 = 32;
    let h = input.len();
    let w = input.first().map_or(0, Vec::len);
    if w == 0 {
        return vec![Vec::new(); h];
    }
    let at = |x: isize, y: isize| -> f64 {
        let cx = x.clamp(0, w as isize - 1) as usize;
        let cy = y.clamp(0, h as isize - 1) as usize;
        input[cy][cx]
    };
    let magnitude: Vec<Vec<u8>> = (0..h as isize)
        .map(|y| {
            (0..w as isize)
                .map(|x| {
                    let gx = at(x + 1, y - 1) + 2.0 * at(x + 1, y) + at(x + 1, y + 1)
                        - at(x - 1, y - 1)
                        - 2.0 * at(x - 1, y)
                        - at(x - 1, y + 1);
                    let gy = at(x - 1, y + 1) + 2.0 * at(x, y + 1) + at(x + 1, y + 1)
                        - at(x - 1, y - 1)
                        - 2.0 * at(x, y - 1)
                        - at(x + 1, y - 1);
                    // 单边阶跃 0→255 的 Sobel 幅值为 4 × 255，归一化到 0..=255
                    ((gx * gx + gy * gy).sqrt() / 4.0).round().clamp(0.0, 255.0) as u8
                })
                .collect()
        })
        .collect();
    if magnitude.iter().flatten().all(|m| *m < SKETCH_MIN_EDGE) {
        return vec![vec![255; w]; h];
    }
    let threshold = otsu_threshold(&magnitude).max(SKETCH_MIN_EDGE);
    magnitude
        .iter()
        .map(|row| {
            row.iter()
                .map(|m| if *m > threshold { 0 } else { 255 })
                .collect()
        })
        .collect()
}

/// 灰度量化：0 = 纯白（不出光），`1..levels` 越大越黑。`levels` 至少为 2。
pub fn quantize_levels(input: &[Vec<f64>], levels: u8) -> Vec<Vec<u8>> {
    let top = f64::from(levels.max(2) - 1);
    input
        .iter()
        .map(|row| {
            row.iter()
                .map(|v| ((1.0 - (v / 255.0).clamp(0.0, 1.0)) * top).round() as u8)
                .collect()
        })
        .collect()
}

/// 每个灰度级对应的 S 值：级 0 为 0（不出光），级 `1..levels` 在 `min_power..=max_power` 间线性分布，
/// 最黑一级恰为 `max_power`。返回长度为 `levels` 的单调不减序列（要求 `min_power <= max_power`）。
pub fn grayscale_power_table(levels: u8, min_power: i32, max_power: i32) -> Vec<i32> {
    let levels = levels.max(2);
    let top = f64::from(levels - 1);
    (0..levels)
        .map(|k| {
            if k == 0 {
                0
            } else {
                let t = f64::from(k) / top;
                (f64::from(min_power) + f64::from(max_power - min_power) * t).round() as i32
            }
        })
        .collect()
}

pub fn otsu_threshold(input: &[Vec<u8>]) -> u8 {
    let mut histogram = [0_u64; 256];
    let mut total = 0usize;
    for value in input.iter().flatten() {
        histogram[*value as usize] += 1;
        total += 1;
    }
    otsu_from_histogram(&histogram, total)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pseudo_photo(width: usize, height: usize) -> Vec<u8> {
        let mut state: u32 = 0x2545_f491;
        (0..width * height)
            .map(|i| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                let (x, y) = (i % width, i / width);
                let base = (x * 255 / width.max(1) + y * 97 / height.max(1)) % 256;
                ((base as u32 + (state & 31)) % 256) as u8
            })
            .collect()
    }

    #[test]
    fn serpentine_first_row_matches_left_to_right_dither() {
        // 第 0 行两种走法都从左往右；单行图逐位一致，阈值模式不受影响
        let src = pseudo_photo(301, 1);
        for algorithm in [
            DitherAlgorithm::FloydSteinberg,
            DitherAlgorithm::JarvisJudiceNinke,
            DitherAlgorithm::Atkinson,
            DitherAlgorithm::Stucki,
            DitherAlgorithm::Threshold,
        ] {
            assert_eq!(
                dither_u8_flat_serpentine(&src, 301, 1, algorithm, 128.0),
                dither_u8_flat(&src, 301, 1, algorithm, 128.0),
                "{algorithm:?}"
            );
        }
        let photo = pseudo_photo(120, 90);
        assert_eq!(
            dither_u8_flat_serpentine(&photo, 120, 90, DitherAlgorithm::Threshold, 100.0),
            dither_u8_flat(&photo, 120, 90, DitherAlgorithm::Threshold, 100.0)
        );
    }

    #[test]
    fn serpentine_scans_odd_rows_right_to_left_with_mirrored_kernel() {
        // 2×2 全 100 灰、Floyd–Steinberg 手算：第 0 行两种走法相同得 [0, 255]；
        // 第 1 行从左往右得 [0, 0]，蛇形从右往左时右下先算、误差镜像推到左下，得 [255, 0]
        let src = [100_u8; 4];
        let fs = DitherAlgorithm::FloydSteinberg;
        assert_eq!(dither_u8_flat(&src, 2, 2, fs, 128.0).data, [0, 255, 0, 0]);
        assert_eq!(
            dither_u8_flat_serpentine(&src, 2, 2, fs, 128.0).data,
            [0, 255, 255, 0]
        );
    }

    #[test]
    fn serpentine_keeps_burn_density_close_to_gray_level() {
        // 平涂灰：出光点占比应接近 1 - v/255
        let (w, h) = (128, 128);
        for algorithm in [
            DitherAlgorithm::FloydSteinberg,
            DitherAlgorithm::JarvisJudiceNinke,
        ] {
            for v in [6_u8, 24, 64, 128, 192, 232, 250] {
                let src = vec![v; w * h];
                let out = dither_u8_flat_serpentine(&src, w, h, algorithm, 128.0);
                let burned = out.data.iter().filter(|&&p| p == 0).count() as f64 / (w * h) as f64;
                let expected = 1.0 - f64::from(v) / 255.0;
                assert!(
                    (burned - expected).abs() < 0.01,
                    "{algorithm:?} 灰度 {v}：出光占比 {burned:.4}，应接近 {expected:.4}"
                );
            }
        }
    }

    #[test]
    fn tone_gamma_keeps_endpoints_and_moves_midtones() {
        let ramp: Vec<u8> = (0..=255).collect();
        assert_eq!(apply_tone_gamma(&ramp, 1.0).unwrap(), ramp);
        let darker = apply_tone_gamma(&ramp, 2.0).unwrap();
        let lighter = apply_tone_gamma(&ramp, 0.5).unwrap();
        for out in [&darker, &lighter] {
            assert_eq!((out[0], out[255]), (0, 255));
            assert!(out.windows(2).all(|p| p[0] <= p[1]), "必须单调不减");
        }
        assert_eq!(darker[128], 64); // 255 × (128/255)² ≈ 64.25
        assert_eq!(lighter[64], 128); // 255 × (64/255)^0.5 ≈ 127.75
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(apply_tone_gamma(&ramp, bad).is_err());
        }
    }
    #[test]
    fn all_dither_algorithms_are_binary_and_deterministic() {
        let input = vec![vec![0.0, 64.0, 128.0, 255.0]; 4];
        for algorithm in [
            DitherAlgorithm::Threshold,
            DitherAlgorithm::FloydSteinberg,
            DitherAlgorithm::Atkinson,
            DitherAlgorithm::SierraLite,
            DitherAlgorithm::JarvisJudiceNinke,
            DitherAlgorithm::Stucki,
        ] {
            let first = dither(&input, algorithm, 128.0);
            assert_eq!(first, dither(&input, algorithm, 128.0));
            assert!(first.iter().flatten().all(|v| *v == 0 || *v == 255));
        }
    }
    #[test]
    fn otsu_separates_two_clusters() {
        let input = vec![vec![10, 10, 20, 240, 250, 250]];
        assert!((20..=240).contains(&otsu_threshold(&input)));
    }

    #[test]
    fn raster_runs_are_exclusive_and_strategy_is_deterministic() {
        let bitmap = vec![vec![255, 0, 0, 255], vec![255, 0, 255, 255]];
        let plan = raster_plan(&bitmap, "auto").unwrap();
        assert_eq!(plan.horizontal[0].start..plan.horizontal[0].end, 1..3);
        assert_eq!(plan.vertical[0].line, 1);
        assert_eq!(plan.vertical[0].start..plan.vertical[0].end, 0..2);
        assert_eq!(plan.selected_axis, "horizontal");
    }

    fn gradient(w: usize, h: usize) -> Vec<Vec<f64>> {
        (0..h)
            .map(|_| (0..w).map(|x| 255.0 * x as f64 / (w - 1) as f64).collect())
            .collect()
    }

    fn burned(bitmap: &[Vec<u8>], cols: std::ops::Range<usize>) -> usize {
        bitmap
            .iter()
            .map(|row| row[cols.clone()].iter().filter(|v| **v == 0).count())
            .sum()
    }

    #[test]
    fn diffusion_kernels_are_normalized_and_forward_only() {
        for algorithm in [
            DitherAlgorithm::FloydSteinberg,
            DitherAlgorithm::SierraLite,
            DitherAlgorithm::JarvisJudiceNinke,
            DitherAlgorithm::Stucki,
        ] {
            let kernel = diffusion_kernel(algorithm);
            let sum: f64 = kernel.iter().map(|(_, _, w)| w).sum();
            assert!((sum - 1.0).abs() < 1e-12, "{algorithm:?} 权重和 {sum}");
            // 只能扩散到尚未处理的像素：同一行右侧或下面的行
            assert!(kernel.iter().all(|(dx, dy, _)| *dy > 0 || *dx > 0));
        }
        assert_eq!(
            diffusion_kernel(DitherAlgorithm::JarvisJudiceNinke).len(),
            12
        );
        assert_eq!(diffusion_kernel(DitherAlgorithm::Stucki).len(), 12);
        assert!(diffusion_kernel(DitherAlgorithm::Threshold).is_empty());
    }

    #[test]
    fn jarvis_and_stucki_keep_mean_tone_and_follow_the_gradient() {
        let flat = vec![vec![128.0; 64]; 64];
        for algorithm in [DitherAlgorithm::JarvisJudiceNinke, DitherAlgorithm::Stucki] {
            let out = dither_f64(&flat, algorithm, 128.0);
            let ratio = burned(&out, 0..64) as f64 / (64.0 * 64.0);
            assert!(
                (0.4..0.6).contains(&ratio),
                "{algorithm:?} 出光占比 {ratio}"
            );
            let dark = dither_f64(&gradient(64, 16), algorithm, 128.0);
            assert!(burned(&dark, 0..32) > burned(&dark, 32..64) * 2);
        }
    }

    #[test]
    fn ordered_halftone_newsprint_and_sketch_are_binary_and_deterministic() {
        let input = gradient(60, 40);
        let run = || {
            [
                ordered_dither(&input),
                halftone_screen(&input, 6.0, 45.0, true),
                halftone_screen(&input, 4.0, 45.0, false),
                sketch_edges(&input),
            ]
        };
        let outputs = run();
        assert_eq!(outputs, run());
        for out in &outputs {
            assert_eq!((out.len(), out[0].len()), (40, 60));
            assert!(out.iter().flatten().all(|v| *v == 0 || *v == 255));
        }
    }

    #[test]
    fn halftone_dot_density_increases_with_darkness() {
        let mut previous = 0;
        for gray in [250.0, 200.0, 150.0, 100.0, 50.0, 0.0] {
            let flat = vec![vec![gray; 80]; 80];
            let count = burned(&halftone_screen(&flat, 8.0, 22.5, true), 0..80);
            assert!(
                count >= previous,
                "灰度 {gray} 出光 {count} < 更亮时 {previous}"
            );
            previous = count;
        }
        assert_eq!(previous, 80 * 80, "纯黑铺满");
        let white = vec![vec![255.0; 40]; 40];
        assert_eq!(burned(&halftone_screen(&white, 8.0, 45.0, true), 0..40), 0);
        // 面积比例接近灰度：50% 灰约一半出光
        let half = vec![vec![127.5; 96]; 96];
        let ratio = burned(&halftone_screen(&half, 8.0, 0.0, true), 0..96) as f64 / (96.0 * 96.0);
        assert!((0.4..0.6).contains(&ratio), "{ratio}");
        // 逐像素网点（Newsprint）同样左黑右白
        let news = halftone_screen(&gradient(80, 40), 4.0, 45.0, false);
        assert!(burned(&news, 0..40) > burned(&news, 40..80) * 2);
    }

    #[test]
    fn spot_area_fraction_is_monotone_and_reaches_full_cell() {
        let mut last = 0.0;
        for step in 0..=100 {
            let f = spot_area_fraction(step as f64 * 0.08, 8.0);
            assert!(f >= last - 1e-12);
            last = f;
        }
        assert!((last - 1.0).abs() < 1e-12);
    }

    #[test]
    fn sketch_burns_only_edges() {
        let flat = vec![vec![90.0; 30]; 30];
        assert_eq!(burned(&sketch_edges(&flat), 0..30), 0, "平坦区域不出光");
        let step: Vec<Vec<f64>> = (0..30)
            .map(|_| (0..30).map(|x| if x < 15 { 0.0 } else { 255.0 }).collect())
            .collect();
        let out = sketch_edges(&step);
        assert!(burned(&out, 13..17) >= 30, "交界处出光");
        assert_eq!(
            burned(&out, 0..12) + burned(&out, 18..30),
            0,
            "两侧大块不出光"
        );
    }

    #[test]
    fn grayscale_levels_are_bounded_and_power_is_monotone() {
        let q = quantize_levels(&gradient(256, 1), 16);
        assert!(q.iter().flatten().all(|v| *v < 16));
        assert_eq!(q[0][0], 15, "最黑为最高级");
        assert_eq!(q[0][255], 0, "纯白不出光");
        assert!(q[0].windows(2).all(|p| p[0] >= p[1]), "越亮级数越低");
        let table = grayscale_power_table(16, 100, 800);
        assert_eq!(table.len(), 16);
        assert_eq!((table[0], table[1], table[15]), (0, 147, 800));
        assert!(table.windows(2).all(|p| p[0] <= p[1]));
        assert!(table[1..].iter().all(|p| (100..=800).contains(p)));
        assert_eq!(grayscale_power_table(2, 0, 500), vec![0, 500]);
    }

    #[test]
    fn wavefront_parallel_dither_and_flat_modes_match_serial_reference_pixel_for_pixel() {
        // 257x193 = 49,601 像素（超过 32,768 并行阈值，且宽高均非 64/8 整数倍，充分覆盖边界与环形槽复用）
        let (w, h) = (257usize, 193usize);
        let mut raw = Vec::with_capacity(w * h);
        let mut rows = Vec::with_capacity(h);
        for y in 0..h {
            let mut row = Vec::with_capacity(w);
            for x in 0..w {
                let hash = ((x * 73 + y * 139) ^ (x * y)) & 63;
                let v = (((x * 255) / (w - 1) + (y * 255) / (h - 1)) / 2)
                    .saturating_add(hash)
                    .saturating_sub(32)
                    .min(255) as u8;
                raw.push(v);
                row.push(f64::from(v));
            }
            rows.push(row);
        }

        // 参考串行误差扩散实现（与旧 dither_f64 完全一致）
        let serial_ref = |algorithm: DitherAlgorithm| -> Vec<Vec<u8>> {
            let mut work = rows.clone();
            let kernel = diffusion_kernel(algorithm);
            let mut out = vec![vec![0_u8; w]; h];
            for y in 0..h {
                for x in 0..w {
                    let old = work[y][x];
                    let new = if old < 128.0 { 0 } else { 255 };
                    out[y][x] = new;
                    let err = old - f64::from(new);
                    for &(dx, dy, weight) in kernel {
                        let nx = x as isize + dx;
                        let ny = y as isize + dy;
                        if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                            let v = &mut work[ny as usize][nx as usize];
                            *v = (*v + err * weight).clamp(0.0, 255.0);
                        }
                    }
                }
            }
            out
        };

        for alg in [
            DitherAlgorithm::FloydSteinberg,
            DitherAlgorithm::Atkinson,
            DitherAlgorithm::SierraLite,
            DitherAlgorithm::JarvisJudiceNinke,
            DitherAlgorithm::Stucki,
        ] {
            let expected = serial_ref(alg);
            let parallel = dither_u8_flat(&raw, w, h, alg, 128.0);
            assert_eq!(
                parallel.to_rows(),
                expected,
                "波前并行 {alg:?} 必须与串行参考实现 100% 逐像素一致"
            );
            // 同步校验水平行程规划跳过垂直扫描时与旧版水平行程一致
            let plan_flat = raster_plan_flat(&parallel, "horizontal", "scanline").unwrap();
            let plan_rows =
                raster_plan_with_direction(&expected, "horizontal", "scanline").unwrap();
            assert_eq!(plan_flat, plan_rows);
            assert!(plan_flat.vertical.is_empty());
        }

        assert_eq!(
            ordered_dither_u8_flat(&raw, w, h).to_rows(),
            ordered_dither(&rows)
        );
        assert_eq!(
            halftone_screen_u8_flat(&raw, w, h, 5.5, 37.5, true).to_rows(),
            halftone_screen(&rows, 5.5, 37.5, true)
        );
        assert_eq!(
            halftone_screen_u8_flat(&raw, w, h, 4.0, 45.0, false).to_rows(),
            halftone_screen(&rows, 4.0, 45.0, false)
        );
        assert_eq!(
            sketch_edges_u8_flat(&raw, w, h).to_rows(),
            sketch_edges(&rows)
        );
        let (lv, bin) = quantize_levels_u8_flat(&raw, w, h, 16);
        let expected_lv = quantize_levels(&rows, 16);
        assert_eq!(lv.to_rows(), expected_lv);
        assert!(
            bin.data
                .iter()
                .zip(lv.data.iter())
                .all(|(&b, &l)| b == if l > 0 { 0 } else { 255 })
        );
    }

    #[test]
    fn wavefront_dither_concurrent_stress_has_no_deadlock_and_is_deterministic() {
        let w = 257;
        let h = 193;
        let raw: Vec<u8> = (0..w * h)
            .map(|i| (((i * 37) ^ (i >> 3)) & 255) as u8)
            .collect();
        let algorithms = [
            DitherAlgorithm::FloydSteinberg,
            DitherAlgorithm::Atkinson,
            DitherAlgorithm::SierraLite,
            DitherAlgorithm::JarvisJudiceNinke,
            DitherAlgorithm::Stucki,
        ];
        let baselines: Vec<FlatGrid> = algorithms
            .iter()
            .map(|&alg| dither_u8_flat(&raw, w, h, alg, 128.0))
            .collect();

        // 12 线程同时并发调用，验证斜切块波前在共享 Rayon 线程池下绝无死锁且逐位确定
        std::thread::scope(|s| {
            for tid in 0..12 {
                let raw_ref = &raw;
                let alg = algorithms[tid % algorithms.len()];
                let expected = &baselines[tid % algorithms.len()];
                s.spawn(move || {
                    for _ in 0..3 {
                        let got = dither_u8_flat(raw_ref, w, h, alg, 128.0);
                        assert_eq!(&got, expected);
                    }
                });
            }
        });
    }

    #[test]
    fn halftone_flat_matches_exact_division_and_handles_tiny_cell_px() {
        // 审查回归：cell_px = 2.54, angle = 0, x = 63 时 63.5 / 2.54 == 25.0，不能因倒数乘法退化到 24
        let (w, h) = (80, 12);
        let raw: Vec<u8> = (0..w * h).map(|i| ((i * 19 + 5) % 256) as u8).collect();
        let rows: Vec<Vec<f64>> = raw
            .chunks_exact(w)
            .map(|r| r.iter().map(|&v| f64::from(v)).collect())
            .collect();
        for avg in [true, false] {
            assert_eq!(
                halftone_screen_u8_flat(&raw, w, h, 2.54, 0.0, avg).to_rows(),
                halftone_screen(&rows, 2.54, 0.0, avg),
                "halftone cell_px=2.54 必须与原版 0 ULP 逐像素一致 (avg={avg})"
            );
        }

        // 极小 cell_px 不得在边界计算中整数溢出或越界 panic
        let tiny = [100_u8; 16];
        let _ = halftone_screen_u8_flat(&tiny, 4, 4, 1e-20, 15.0, true);
        let _ = halftone_screen_u8_flat(&tiny, 4, 4, 1e-310, 0.0, true);
    }
}
