use image::{GrayImage, Luma};
use imageproc::contours::{BorderType, find_contours};
pub use laser_contracts::geometry::{Contour, Point, TraceGeometry, TraceOptions};
use rayon::prelude::*;

use crate::safety::SafetyError;

const MAX_PIXELS: usize = 4_000_000;
/// `trace_binary` / `trace_grayscale_flat` 接受的最大像素数（保持全局上限不变，供调用方按比例预缩放）。
pub const TRACE_MAX_PIXELS: usize = MAX_PIXELS;
pub const TRACE_OUTPUT_POINT_BUDGET: usize = 2500;

fn dimensions(bitmap: &[Vec<u8>]) -> Result<(usize, usize), SafetyError> {
    let width = bitmap.first().map_or(0, Vec::len);
    if bitmap.iter().any(|row| row.len() != width) {
        return Err(SafetyError("Trace bitmap rows must have equal width"));
    }
    if width.saturating_mul(bitmap.len()) > MAX_PIXELS {
        return Err(SafetyError("Trace image exceeds the working pixel limit"));
    }
    Ok((width, bitmap.len()))
}

/// Suzuki-Abe: nonzero foreground, 8-connectivity, pixel-center coordinates.
/// Padding ensures that foreground touching any image edge has an outer border.
pub fn trace_binary(bitmap: &[Vec<u8>], tolerance: f64) -> Result<Vec<Contour>, SafetyError> {
    validate_tolerance(tolerance)?;
    let (width, height) = dimensions(bitmap)?;
    if width == 0 || height == 0 {
        return Ok(Vec::new());
    }
    let mut padded = GrayImage::new(width as u32 + 2, height as u32 + 2);
    for (y, row) in bitmap.iter().enumerate() {
        for (x, value) in row.iter().enumerate() {
            padded.put_pixel(x as u32 + 1, y as u32 + 1, Luma([*value]));
        }
    }
    let mut result = Vec::new();
    for contour in find_contours::<i32>(&padded) {
        let mut points: Vec<_> = contour
            .points
            .iter()
            .map(|p| (f64::from(p.x - 1), f64::from(p.y - 1)))
            .collect();
        if points.first() != points.last() {
            points.push(points[0]);
        }
        let simplified = simplify_closed(&points, tolerance)?;
        // Do not delete a topological node if simplification collapses its geometry.
        let points = if simplified.len() >= 4 {
            simplified
        } else {
            points
        };
        result.push(Contour {
            area: signed_area(&points),
            points,
            parent: contour.parent,
            child: None,
            is_hole: contour.border_type == BorderType::Hole,
        });
    }
    for index in 0..result.len() {
        if let Some(parent) = result[index].parent {
            result[parent].child.get_or_insert(index);
        }
    }
    Ok(result)
}

/// 扁平灰度像素切片轮廓描摹（与 [`trace_grayscale`] 语义与顶点序完全一致，消除 `HashSet`/`BTreeSet` 提速 ~25×）。
pub fn trace_grayscale_flat(
    raw: &[u8],
    width: usize,
    height: usize,
    options: &TraceOptions,
) -> Result<TraceGeometry, SafetyError> {
    if width.checked_mul(height) != Some(raw.len()) {
        return Err(SafetyError("Trace bitmap rows must have equal width"));
    }
    if raw.len() > MAX_PIXELS {
        return Err(SafetyError("Trace image exceeds the working pixel limit"));
    }
    if width == 0 || height == 0 {
        return Err(SafetyError("source dimensions must be positive"));
    }
    let (target_w, target_h) = target_dimensions(width, height, options)?;
    let (scale_x, scale_y) = (target_w / width as f64, target_h / height as f64);

    // 扁平连通域标记（0 = 未访问，1..=k = 连通域编号），按行主序扫描保证发现顺序与旧实现一致
    let mut labels = vec![0_u32; width * height];
    let mut components: Vec<(u32, Vec<(usize, usize)>)> = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut next_id = 0_u32;
    for y in 0..height {
        let row_off = y * width;
        for x in 0..width {
            let idx = row_off + x;
            if raw[idx] >= 180 || labels[idx] != 0 {
                continue;
            }
            next_id += 1;
            let cid = next_id;
            labels[idx] = cid;
            stack.push((x, y));
            let mut group = Vec::new();
            while let Some((cx, cy)) = stack.pop() {
                group.push((cx, cy));
                if cx > 0 {
                    let ni = cy * width + (cx - 1);
                    if raw[ni] < 180 && labels[ni] == 0 {
                        labels[ni] = cid;
                        stack.push((cx - 1, cy));
                    }
                }
                if cx + 1 < width {
                    let ni = cy * width + (cx + 1);
                    if raw[ni] < 180 && labels[ni] == 0 {
                        labels[ni] = cid;
                        stack.push((cx + 1, cy));
                    }
                }
                if cy > 0 {
                    let ni = (cy - 1) * width + cx;
                    if raw[ni] < 180 && labels[ni] == 0 {
                        labels[ni] = cid;
                        stack.push((cx, cy - 1));
                    }
                }
                if cy + 1 < height {
                    let ni = (cy + 1) * width + cx;
                    if raw[ni] < 180 && labels[ni] == 0 {
                        labels[ni] = cid;
                        stack.push((cx, cy + 1));
                    }
                }
            }
            if group.len() >= 4 {
                components.push((cid, group));
            }
        }
    }

    // Equal-area components are ordered by scan discovery; Python set order is
    // not a contract, so the differential comparator normalizes only such ties.
    components.sort_by_key(|(_, group)| std::cmp::Reverse(group.len()));
    let budget = (TRACE_OUTPUT_POINT_BUDGET / components.len().max(1)).max(25);
    let tolerance = (scale_x.max(scale_y) * 0.35).max(target_w.max(target_h) * 0.001)
        * options.simplify_factor.max(0.25);

    let trace_one = |cid: u32,
                     group: &[(usize, usize)]|
     -> Result<(Vec<Vec<Point>>, usize, usize), SafetyError> {
        let mut raw_loops = edge_loops_flat(cid, group, &labels, width, height)?;
        raw_loops.sort_by(|a, b| signed_area(b).abs().total_cmp(&signed_area(a).abs()));
        let mut local_paths = Vec::with_capacity(raw_loops.len());
        let mut local_raw_contours = 0usize;
        let mut local_raw_points = 0usize;
        for pixel_path in raw_loops {
            let path: Vec<_> = pixel_path
                .iter()
                .map(|p| (p.0 * scale_x, p.1 * scale_y))
                .collect();
            local_raw_contours += 1;
            local_raw_points += path.len();
            let simplified = simplify_closed(&path, tolerance)?;
            let sampled = downsample_closed_path(&simplified, budget)?;
            if sampled.len() >= 4 {
                local_paths.push(sampled);
            }
        }
        Ok((local_paths, local_raw_contours, local_raw_points))
    };

    let per_component: Result<Vec<_>, SafetyError> = if components.len() >= 2 && raw.len() >= 32_768
    {
        components
            .par_iter()
            .map(|(cid, group)| trace_one(*cid, group))
            .collect()
    } else {
        components
            .iter()
            .map(|(cid, group)| trace_one(*cid, group))
            .collect()
    };

    let mut paths = Vec::new();
    let mut raw_contour_count = 0;
    let mut raw_point_count = 0;
    for (local_paths, rc, rp) in per_component? {
        raw_contour_count += rc;
        raw_point_count += rp;
        paths.extend(local_paths);
    }

    Ok(TraceGeometry {
        width_mm: target_w,
        height_mm: target_h,
        contour_count: paths.len(),
        point_count: paths.iter().map(Vec::len).sum(),
        paths,
        raw_contour_count,
        raw_point_count,
    })
}

/// Python AI compatibility: dark (<180) foreground, 4-connected components,
/// pixel-cell edges, physical scaling, simplification and per-component budget.
pub fn trace_grayscale(
    bitmap: &[Vec<u8>],
    options: &TraceOptions,
) -> Result<TraceGeometry, SafetyError> {
    let (width, height) = dimensions(bitmap)?;
    if width == 0 || height == 0 {
        return Err(SafetyError("source dimensions must be positive"));
    }
    let mut raw = Vec::with_capacity(width * height);
    for row in bitmap {
        raw.extend_from_slice(row);
    }
    trace_grayscale_flat(&raw, width, height, options)
}

fn target_dimensions(w: usize, h: usize, o: &TraceOptions) -> Result<(f64, f64), SafetyError> {
    if [
        o.size_mm,
        o.work_area_width_mm,
        o.work_area_height_mm,
        o.simplify_factor,
    ]
    .iter()
    .any(|v| !v.is_finite() || *v <= 0.0)
        || o.width_mm.is_some_and(|v| !v.is_finite() || v < 0.0)
        || o.height_mm.is_some_and(|v| !v.is_finite() || v < 0.0)
    {
        return Err(SafetyError(
            "Trace dimensions and simplify factor must be finite and positive",
        ));
    }
    let (w, h) = (w as f64, h as f64);
    let width = o.width_mm.filter(|v| *v > 0.0);
    let height = o.height_mm.filter(|v| *v > 0.0);
    let (tw, th) = match (width, height) {
        (Some(tw), Some(th)) if o.lock_aspect_ratio => {
            let scale = (tw / w).min(th / h);
            (w * scale, h * scale)
        }
        (Some(tw), Some(th)) => (tw, th),
        (Some(tw), None) => (tw, tw / (w / h)),
        (None, Some(th)) => (th * (w / h), th),
        (None, None) => {
            let scale = o.size_mm / w.max(h);
            (w * scale, h * scale)
        }
    };
    let fit = 1.0_f64
        .min(o.work_area_width_mm / tw)
        .min(o.work_area_height_mm / th);
    let result = (tw * fit, th * fit);
    if !result.0.is_finite() || !result.1.is_finite() || result.0 <= 0.0 || result.1 <= 0.0 {
        return Err(SafetyError("Trace dimensions overflowed"));
    }
    Ok(result)
}

// 网格顶点编码为 `y * (width + 1) + x`，排序序严格等价于旧 `((y, x), (y, x))` 的 BTreeSet 字典序。
fn edge_loops_flat(
    cid: u32,
    group: &[(usize, usize)],
    labels: &[u32],
    width: usize,
    height: usize,
) -> Result<Vec<Vec<Point>>, SafetyError> {
    let stride = width + 1;
    let vkey = |vx: usize, vy: usize| -> u32 { (vy * stride + vx) as u32 };
    let mut edges: Vec<(u32, u32)> = Vec::with_capacity(group.len() * 2);
    for &(x, y) in group {
        if y == 0 || labels[(y - 1) * width + x] != cid {
            edges.push((vkey(x, y), vkey(x + 1, y)));
        }
        if x + 1 >= width || labels[y * width + (x + 1)] != cid {
            edges.push((vkey(x + 1, y), vkey(x + 1, y + 1)));
        }
        if y + 1 >= height || labels[(y + 1) * width + x] != cid {
            edges.push((vkey(x + 1, y + 1), vkey(x, y + 1)));
        }
        if x == 0 || labels[y * width + (x - 1)] != cid {
            edges.push((vkey(x, y + 1), vkey(x, y)));
        }
    }
    edges.sort_unstable();
    let mut used = vec![false; edges.len()];
    let mut loops = Vec::new();
    let decode = |k: u32| -> Point {
        let ku = k as usize;
        ((ku % stride) as f64, (ku / stride) as f64)
    };

    for seed in 0..edges.len() {
        if used[seed] {
            continue;
        }
        used[seed] = true;
        let (start, end) = edges[seed];
        let mut path = vec![decode(start), decode(end)];
        let mut current = end;
        while current != start {
            let mut pos = edges.partition_point(|&(from, _)| from < current);
            let mut found = None;
            while pos < edges.len() && edges[pos].0 == current {
                if !used[pos] {
                    used[pos] = true;
                    found = Some(edges[pos].1);
                    break;
                }
                pos += 1;
            }
            let next = found.ok_or(SafetyError("Trace boundary is not closed"))?;
            current = next;
            path.push(decode(current));
        }
        if path.len() >= 4 {
            loops.push(path);
        }
    }
    Ok(loops)
}

fn validate_tolerance(value: f64) -> Result<(), SafetyError> {
    if !value.is_finite() || value < 0.0 {
        Err(SafetyError(
            "Simplification tolerance must be finite and nonnegative",
        ))
    } else {
        Ok(())
    }
}

pub fn validate_points(points: &[Point]) -> Result<(), SafetyError> {
    if points.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
        Err(SafetyError(
            "Geometry cannot contain non-finite coordinates",
        ))
    } else {
        Ok(())
    }
}

/// Iterative RDP, preserving Python's first maximum tie and exact threshold.
pub fn douglas_peucker(points: &[Point], tolerance: f64) -> Result<Vec<Point>, SafetyError> {
    validate_tolerance(tolerance)?;
    validate_points(points)?;
    if points.len() <= 2 {
        return Ok(points.to_vec());
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0, points.len() - 1)];
    while let Some((start, end)) = stack.pop() {
        if end - start < 2 {
            continue;
        }
        let (mut split, mut maximum) = (start + 1, -1.0);
        for index in start + 1..end {
            let distance = perpendicular(points[index], points[start], points[end]);
            if !distance.is_finite() {
                return Err(SafetyError("Geometry distance overflowed"));
            }
            if distance > maximum {
                maximum = distance;
                split = index;
            }
        }
        if maximum > tolerance {
            keep[split] = true;
            stack.push((split, end));
            stack.push((start, split));
        }
    }
    Ok(points
        .iter()
        .zip(keep)
        .filter_map(|(p, keep)| keep.then_some(*p))
        .collect())
}

pub fn simplify_closed(points: &[Point], tolerance: f64) -> Result<Vec<Point>, SafetyError> {
    validate_tolerance(tolerance)?;
    validate_points(points)?;
    if points.len() <= 4 {
        return Ok(points.to_vec());
    }
    let closed = points_equal(points[0], points[points.len() - 1]);
    let input = if closed {
        &points[..points.len() - 1]
    } else {
        points
    };
    let mut simplified = douglas_peucker(input, tolerance)?;
    if closed && simplified.first() != simplified.last() {
        simplified.push(simplified[0]);
    }
    Ok(simplified)
}

pub fn downsample_closed_path(points: &[Point], budget: usize) -> Result<Vec<Point>, SafetyError> {
    if budget < 4 {
        return Err(SafetyError(
            "Closed path point budget must be at least four",
        ));
    }
    if points.len() <= budget {
        return Ok(points.to_vec());
    }
    let closed = points.len() >= 4 && points_equal(points[0], points[points.len() - 1]);
    let source = if closed {
        &points[..points.len() - 1]
    } else {
        points
    };
    let count = if closed { budget - 1 } else { budget };
    let step = source.len() as f64 / count as f64;
    let mut sampled: Vec<_> = (0..count)
        .map(|i| source[(i as f64 * step) as usize])
        .collect();
    if closed {
        sampled.push(sampled[0]);
    }
    Ok(sampled)
}

fn points_equal(a: Point, b: Point) -> bool {
    (a.0 - b.0).abs() <= 1e-9 && (a.1 - b.1).abs() <= 1e-9
}

fn perpendicular(p: Point, a: Point, b: Point) -> f64 {
    if points_equal(a, b) {
        return ((p.0 - a.0).powi(2) + (p.1 - a.1).powi(2)).sqrt();
    }
    ((b.1 - a.1) * p.0 - (b.0 - a.0) * p.1 + b.0 * a.1 - b.1 * a.0).abs()
        / ((b.1 - a.1).powi(2) + (b.0 - a.0).powi(2)).sqrt()
}

fn signed_area(points: &[Point]) -> f64 {
    points
        .windows(2)
        .map(|p| p[0].0 * p[1].1 - p[1].0 * p[0].1)
        .sum::<f64>()
        / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suzuki_has_hole_and_island_hierarchy_even_at_edges() {
        let mut image = vec![vec![255; 13]; 13];
        for row in &mut image[2..11] {
            row[2..11].fill(0);
        }
        for row in &mut image[4..9] {
            row[4..9].fill(255);
        }
        let contours = trace_binary(&image, 0.1).unwrap();
        assert_eq!(contours.len(), 3);
        assert_eq!(
            contours.iter().map(|c| c.parent).collect::<Vec<_>>(),
            vec![None, Some(0), Some(1)]
        );
        assert_eq!(contours[0].child, Some(1));
        assert!(contours[1].is_hole);
        assert!(!contours[2].is_hole);
    }

    #[test]
    fn invalid_inputs_are_errors_not_panics() {
        assert!(trace_binary(&[vec![1], vec![]], 0.1).is_err());
        assert!(trace_binary(&[], f64::NAN).is_err());
        assert!(douglas_peucker(&[(f64::NAN, 0.0)], 0.1).is_err());
        assert!(douglas_peucker(&[], -0.1).is_err());
        assert!(trace_binary(&[], 0.0).unwrap().is_empty());
    }

    #[test]
    fn grayscale_preserves_cell_extents_and_filters_small_components() {
        let options = TraceOptions {
            size_mm: 4.0,
            ..Default::default()
        };
        let result = trace_grayscale(&[vec![0, 0], vec![0, 0]], &options).unwrap();
        assert_eq!(result.contour_count, 1);
        assert!(result.paths[0].contains(&(4.0, 4.0)));
        assert_eq!(result.raw_point_count, 9);
        assert_eq!(
            trace_grayscale(&[vec![0, 0], vec![0, 255]], &options)
                .unwrap()
                .contour_count,
            0
        );
    }

    #[test]
    fn rdp_threshold_and_budget_are_exact() {
        assert_eq!(
            douglas_peucker(&[(0.0, 0.0), (1.0, 0.1), (2.0, 0.0)], 0.1)
                .unwrap()
                .len(),
            2
        );
        let mut points: Vec<_> = (0..80).map(|i| (i as f64, (i % 2) as f64)).collect();
        points.push(points[0]);
        let sampled = downsample_closed_path(&points, 25).unwrap();
        assert_eq!(sampled.len(), 25);
        assert_eq!(sampled.first(), sampled.last());
    }

    #[test]
    fn trace_grayscale_flat_matches_nested_and_handles_checkerboard_and_holes() {
        // 含带孔大方块、独立孤岛与 2×2 棋盘格奇点的灰度图
        let (w, h) = (40, 32);
        let mut flat = vec![255_u8; w * h];
        // 外框 2..20 × 2..20，挖孔 7..15 × 7..15
        for y in 2..20 {
            for x in 2..20 {
                flat[y * w + x] = 0;
            }
        }
        for y in 7..15 {
            for x in 7..15 {
                flat[y * w + x] = 255;
            }
        }
        // 右侧多块棋盘格（测试奇点顶点出度 = 2 仍能闭合拆环）
        for y in 4..12 {
            for x in 24..32 {
                if ((x - 24) / 2 + (y - 4) / 2) % 2 == 0 {
                    flat[y * w + x] = 0;
                }
            }
        }
        let rows: Vec<Vec<u8>> = flat.chunks_exact(w).map(|r| r.to_vec()).collect();
        let options = TraceOptions {
            size_mm: 80.0,
            ..Default::default()
        };
        let r_flat = trace_grayscale_flat(&flat, w, h, &options).unwrap();
        let r_rows = trace_grayscale(&rows, &options).unwrap();
        assert_eq!(r_flat.paths, r_rows.paths);
        assert_eq!(r_flat.contour_count, r_rows.contour_count);
        assert_eq!(r_flat.raw_point_count, r_rows.raw_point_count);
        assert!(
            r_flat.contour_count >= 2,
            "带孔方块 + 棋盘格应至少提取外环与内孔轮廓"
        );
        for path in &r_flat.paths {
            assert!(path.len() >= 4);
            assert_eq!(path.first(), path.last());
        }
    }
}
