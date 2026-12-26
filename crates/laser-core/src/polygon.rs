//! 多边形布尔运算与内缩外扩（mm）：`i_overlay` 的薄封装，先换成 64 位整数网格再算，结果环必定闭合。
//!
//! 坐标必须是有限数，由调用方先查：`i_overlay` 遇到 NaN 或无穷大会直接 panic。

use crate::cut::signed_area;
use crate::vector_plan::FillRule;
use i_overlay::core::fill_rule::FillRule as OverlayFillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::clip::FloatClip;
use i_overlay::float::overlay::{FloatOverlay, OverlayOptions};
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::stroke::offset::StrokeOffset;
use i_overlay::mesh::float::style::{LineCap, LineJoin, OutlineStyle, StrokeStyle};
use i_overlay::string::clip::ClipRule;
use laser_contracts::geometry::Point;

/// 一块连通区域：第一条环是外圈（面积为正），其余是孔（面积为负），区域都在边的左侧；首尾点不重复。
pub type Shape = Vec<Vec<Point>>;

/// 圆角连接的弦高误差（mm）。
const ARC_TOLERANCE_MM: f64 = 0.005;

/// 尖角连接允许的最小内角（弧度），更尖的角改成平切。
const MITER_MIN_ANGLE: f64 = 0.6;

/// 面积小于它的环当作数值碎屑丢掉（mm²）。
const MIN_AREA_MM2: f64 = 1e-6;

/// 重叠的平均宽度不到它（mm）不算重叠：G-code 坐标只有 3 位小数，更窄的是贴边图形的换算误差。
const MIN_OVERLAP_WIDTH_MM: f64 = 0.001;

/// 外扩时凸角、内缩时凹角怎么连接。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    Round,
    Miter,
}

type RawShape = Vec<Vec<[f64; 2]>>;

fn to_raw(rings: &[Vec<Point>]) -> RawShape {
    rings
        .iter()
        .map(|ring| ring.iter().map(|p| [p.0, p.1]).collect())
        .collect()
}

fn from_raw(shapes: Vec<RawShape>) -> Vec<Shape> {
    shapes
        .into_iter()
        .map(|shape| {
            shape
                .into_iter()
                .map(|ring| ring.into_iter().map(|[x, y]| (x, y)).collect())
                .collect()
        })
        .collect()
}

fn options() -> OverlayOptions<f64, i64> {
    let mut options = OverlayOptions::default();
    options.min_output_area = MIN_AREA_MM2;
    options
}

/// 一组环（可自交、可重叠）按填充规则整理成互不重叠的“外圈 + 孔”。
pub fn normalize(rings: &[Vec<Point>], rule: FillRule) -> Vec<Shape> {
    let rule = match rule {
        FillRule::NonZero => OverlayFillRule::NonZero,
        FillRule::EvenOdd => OverlayFillRule::EvenOdd,
    };
    from_raw(to_raw(rings).simplify_shape_custom_as::<i64>(rule, options(), Default::default()))
}

/// [`normalize`] 过的区域外扩 `distance_mm`（负值内缩），孔反向变化；扩到一起的合并，缩没的丢掉。
pub fn offset(shapes: &[Shape], distance_mm: f64, join: Join) -> Vec<Shape> {
    let join = match join {
        Join::Round => {
            let cos = (1.0 - ARC_TOLERANCE_MM / distance_mm.abs()).max(-1.0);
            LineJoin::Round(2.0 * cos.acos())
        }
        Join::Miter => LineJoin::Miter(MITER_MIN_ANGLE),
    };
    let raw: Vec<RawShape> = shapes.iter().map(|shape| to_raw(shape)).collect();
    from_raw(
        raw.outline_custom_as::<i64>(&OutlineStyle::new(distance_mm).line_join(join), options()),
    )
}

fn combine(a: &[Shape], b: &[Shape], rule: OverlayRule) -> Vec<Shape> {
    let raw = |shapes: &[Shape]| -> Vec<RawShape> { shapes.iter().map(|s| to_raw(s)).collect() };
    from_raw(
        FloatOverlay::<[f64; 2], i64>::from_subj_and_clip_custom(
            &raw(a),
            &raw(b),
            options(),
            Default::default(),
        )
        .overlay(rule, OverlayFillRule::NonZero),
    )
}

/// `a` 减去 `b`（两边都是 [`normalize`] 过的区域）。
pub fn difference(a: &[Shape], b: &[Shape]) -> Vec<Shape> {
    combine(a, b, OverlayRule::Difference)
}

/// `a` 与 `b` 的公共部分（两边都是 [`normalize`] 过的区域）。
pub fn intersection(a: &[Shape], b: &[Shape]) -> Vec<Shape> {
    combine(a, b, OverlayRule::Intersect)
}

/// 总面积（mm²，已扣掉孔）。
pub fn area(shapes: &[Shape]) -> f64 {
    shapes.iter().flatten().map(|ring| signed_area(ring)).sum()
}

/// 两组 [`normalize`] 过的区域有没有公共面积；只共边、共点不算。
pub fn overlaps(a: &[Shape], b: &[Shape]) -> bool {
    intersection(a, b).iter().any(|shape| {
        let perimeter: f64 = shape
            .iter()
            .flat_map(|ring| ring.iter().zip(ring.iter().cycle().skip(1)))
            .map(|(p, q)| (q.0 - p.0).hypot(q.1 - p.1))
            .sum();
        2.0 * area(std::slice::from_ref(shape)) > MIN_OVERLAP_WIDTH_MM * perimeter
    })
}

/// 宽 `width` 的圆头线条占的区域；`closed` 时首尾相连。
pub fn stroke(path: &[Point], closed: bool, width: f64) -> Vec<Shape> {
    let step = std::f64::consts::PI / 12.0;
    let style = StrokeStyle::new(width)
        .line_join(LineJoin::Round(step))
        .start_cap(LineCap::Round(step))
        .end_cap(LineCap::Round(step));
    let raw: Vec<[f64; 2]> = path.iter().map(|p| [p.0, p.1]).collect();
    from_raw(raw.stroke_custom_as::<i64>(style, closed, options()))
}

/// 折线落在 `area`（[`normalize`] 过的区域）外面的各段；正好压在边上的保留。
pub fn clip_outside(line: &[Point], area: &[Shape]) -> Vec<Vec<Point>> {
    clip_all_outside(&[line.to_vec()], area)
}

/// [`clip_outside`] 的整批版本：几百条线对同一块大区域，只求一次交。
pub fn clip_all_outside(lines: &[Vec<Point>], area: &[Shape]) -> Vec<Vec<Point>> {
    let raw = to_raw(lines);
    let area: Vec<RawShape> = area.iter().map(|shape| to_raw(shape)).collect();
    let rule = ClipRule {
        invert: true,
        boundary_included: false,
    };
    raw.clip_by_as::<i64>(&area, OverlayFillRule::NonZero, rule)
        .into_iter()
        .map(|part| part.into_iter().map(|[x, y]| (x, y)).collect())
        .collect()
}

/// `shapes`（[`normalize`] 过的区域）的边界里有 `lines` 压着的部分，相距不超过 `slack_mm` 就算压着；
/// 几条线压着同一段也只出一次。整圈都压着时返回首尾相同的闭合环，否则是开放的各段。
pub fn boundary_along(shapes: &[Shape], lines: &[Vec<Point>], slack_mm: f64) -> Vec<Vec<Point>> {
    type Segment = (Point, Point);
    let left = |s: &Segment| s.0.0.min(s.1.0);
    let right = |s: &Segment| s.0.0.max(s.1.0);
    let mut strokes: Vec<Segment> = lines
        .iter()
        .flat_map(|line| line.windows(2).map(|w| (w[0], w[1])))
        .collect();
    strokes.sort_by(|a, b| left(a).total_cmp(&left(b)));

    // 每个环首尾相接后的顶点，以及各顶点离起点的路程
    let rings: Vec<(Vec<Point>, Vec<f64>)> = shapes
        .iter()
        .flatten()
        .map(|ring| {
            let mut points = ring.clone();
            points.extend(ring.first().copied());
            let mut at = 0.0;
            let mut offsets = vec![0.0];
            for w in points.windows(2) {
                at += (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
                offsets.push(at);
            }
            (points, offsets)
        })
        .collect();
    let mut edges: Vec<(usize, usize, Segment)> = Vec::new();
    for (ring, (points, _)) in rings.iter().enumerate() {
        edges.extend(
            points
                .windows(2)
                .enumerate()
                .map(|(i, w)| (ring, i, (w[0], w[1]))),
        );
    }
    edges.sort_by(|a, b| left(&a.2).total_cmp(&left(&b.2)));

    // 从左往右扫，只和横向碰得到的线段比；记下每个环被压着的路程区间
    let mut covered: Vec<Vec<(f64, f64)>> = vec![Vec::new(); rings.len()];
    let mut active: Vec<Segment> = Vec::new();
    let mut waiting = strokes.into_iter().peekable();
    for (ring, index, edge) in edges {
        let (from, to) = edge;
        while let Some(stroke) = waiting.next_if(|s| left(s) <= right(&edge) + slack_mm) {
            active.push(stroke);
        }
        active.retain(|s| right(s) >= left(&edge) - slack_mm);
        let (start, end) = (rings[ring].1[index], rings[ring].1[index + 1]);
        let length = end - start;
        if length <= 0.0 {
            continue;
        }
        let dir = ((to.0 - from.0) / length, (to.1 - from.1) / length);
        // 沿这条边的路程，以及离这条边多远
        let locate = |p: Point| {
            let (dx, dy) = (p.0 - from.0, p.1 - from.1);
            (dx * dir.0 + dy * dir.1, dx * dir.1 - dy * dir.0)
        };
        for &(p, q) in &active {
            let (mut p, mut q) = (locate(p), locate(q));
            if p.0 > q.0 {
                std::mem::swap(&mut p, &mut q);
            }
            let (lo, hi) = (p.0.max(0.0), q.0.min(length));
            if hi <= lo {
                continue;
            }
            let away = |t: f64| p.1 + (q.1 - p.1) * (t - p.0) / (q.0 - p.0);
            if away(lo).abs() <= slack_mm && away(hi).abs() <= slack_mm {
                covered[ring].push((start + lo, start + hi));
            }
        }
    }

    let gap = 2.0 * slack_mm;
    let mut runs = Vec::new();
    for ((points, offsets), mut spans) in rings.iter().zip(covered) {
        let total = offsets[offsets.len() - 1];
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f64, f64)> = Vec::new();
        for (lo, hi) in spans {
            match merged.last_mut() {
                Some(last) if lo <= last.1 + gap => last.1 = last.1.max(hi),
                _ => merged.push((lo, hi)),
            }
        }
        // 跨过环起点的一段接成一条
        if let (Some(&first), Some(&last)) = (merged.first(), merged.last())
            && first.0 <= gap
            && last.1 >= total - gap
        {
            if merged.len() == 1 {
                runs.push(points.clone());
                continue;
            }
            merged.pop();
            merged[0] = (last.0, first.1 + total);
        }
        let vertex = |i: usize| {
            let lap = offsets.len() - 1;
            (points[i % lap], offsets[i % lap] + total * (i / lap) as f64)
        };
        let point_at = |at: f64| {
            let at = if at > total { at - total } else { at };
            let i = offsets
                .partition_point(|&offset| offset <= at)
                .clamp(1, offsets.len() - 1);
            let part = (at - offsets[i - 1]) / (offsets[i] - offsets[i - 1]);
            let (a, b) = (points[i - 1], points[i]);
            (a.0 + (b.0 - a.0) * part, a.1 + (b.1 - a.1) * part)
        };
        for (lo, hi) in merged.into_iter().filter(|(lo, hi)| hi - lo > gap) {
            let mut run = vec![point_at(lo)];
            let next = offsets.partition_point(|&offset| offset <= lo);
            run.extend(
                (next..)
                    .map(vertex)
                    .take_while(|(_, offset)| *offset < hi)
                    .map(|(point, _)| point),
            );
            run.push(point_at(hi));
            runs.push(run);
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Vec<Point> {
        vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)]
    }

    fn solid(ring: Vec<Point>) -> Vec<Shape> {
        normalize(&[ring], FillRule::NonZero)
    }

    #[test]
    fn normalize_follows_the_fill_rule_and_orients_holes() {
        let nested = [rect(0.0, 0.0, 10.0, 10.0), rect(3.0, 3.0, 4.0, 4.0)];
        assert_eq!(normalize(&nested, FillRule::NonZero).len(), 1);
        assert!((area(&normalize(&nested, FillRule::NonZero)) - 100.0).abs() < 1e-9);

        let ring = normalize(&nested, FillRule::EvenOdd);
        assert_eq!((ring.len(), ring[0].len()), (1, 2));
        assert!(signed_area(&ring[0][0]) > 0.0);
        assert!(signed_area(&ring[0][1]) < 0.0);
        assert!((area(&ring) - 84.0).abs() < 1e-9);
    }

    #[test]
    fn round_inset_then_miter_outset_restores_sharp_corners() {
        // 内角 36.9° 的直角三角形，大于斜接下限 0.6 弧度（34.4°）
        let triangle = solid(vec![(0.0, 0.0), (8.0, 0.0), (0.0, 6.0)]);
        let inset = offset(&triangle, -0.2, Join::Round);
        // 内缩后的面积 = 原面积 − 周长 × 0.2 + 0.2² × Σcot(内角 / 2)
        let cot = 1.0 + 2.0 + 3.0;
        assert!((area(&inset) - (24.0 - 24.0 * 0.2 + 0.04 * cot)).abs() < 1e-6);
        let back = offset(&inset, 0.2, Join::Miter);
        assert!((area(&back) - 24.0).abs() < 1e-6, "{back:?}");
        // 圆角连接的弦高误差不超过 0.005 mm
        let grown = offset(&solid(rect(0.0, 0.0, 10.0, 10.0)), 1.0, Join::Round);
        for w in grown[0][0].windows(2) {
            let mid = ((w[0].0 + w[1].0) / 2.0, (w[0].1 + w[1].1) / 2.0);
            let outside = |v: f64| (-v).max(v - 10.0).max(0.0);
            let reach = outside(mid.0).hypot(outside(mid.1));
            assert!((0.995 - 1e-6..=1.0 + 1e-6).contains(&reach), "{reach}");
        }
    }

    #[test]
    fn strokes_have_the_given_width_and_lines_are_clipped_outside() {
        let band = stroke(&[(0.0, 0.0), (10.0, 0.0)], false, 2.0);
        assert!((area(&band) - (20.0 + std::f64::consts::PI)).abs() < 0.05);
        let ring = stroke(&rect(0.0, 0.0, 10.0, 10.0), true, 1.0);
        assert_eq!(ring[0].len(), 2, "闭合线条中间是空的");

        let block = solid(rect(3.0, -1.0, 4.0, 2.0));
        let mut parts = clip_outside(&[(0.0, 0.0), (10.0, 0.0)], &block);
        parts.sort_by(|a, b| a[0].0.total_cmp(&b[0].0));
        let spans: Vec<(f64, f64)> = parts
            .iter()
            .map(|p| {
                let xs = p.iter().map(|p| p.0);
                (
                    xs.clone().fold(f64::INFINITY, f64::min),
                    xs.fold(f64::NEG_INFINITY, f64::max),
                )
            })
            .collect();
        assert_eq!(spans.len(), 2, "{parts:?}");
        for (got, want) in spans.iter().zip([(0.0, 3.0), (7.0, 10.0)]) {
            assert!((got.0 - want.0).abs() < 1e-6 && (got.1 - want.1).abs() < 1e-6);
        }
        assert!(clip_outside(&[(4.0, 0.0), (6.0, 0.0)], &block).is_empty());
        let edge = clip_outside(&[(3.0, -1.0), (7.0, -1.0)], &block);
        assert_eq!(edge.len(), 1, "压在边上的线保留：{edge:?}");
    }

    #[test]
    fn boundary_along_keeps_only_the_traced_part_once_and_joins_across_the_ring_start() {
        let block = solid(rect(0.0, 0.0, 10.0, 10.0));
        let length = |line: &[Point]| -> f64 {
            line.windows(2)
                .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
                .sum()
        };
        let mut outline = rect(0.0, 0.0, 10.0, 10.0);
        outline.push(outline[0]);
        let whole = boundary_along(&block, &[outline.clone(), outline.clone()], 0.001);
        assert_eq!(whole.len(), 1);
        assert_eq!(whole[0].first(), whole[0].last(), "整圈压着时是闭合环");
        assert!(
            (length(&whole[0]) - 40.0).abs() < 1e-6,
            "两条重复的线只出一次"
        );

        // 每个角各绕一次：环从哪个角起都要接成一条，不能在起点断开
        let corners = rect(0.0, 0.0, 10.0, 10.0);
        for i in 0..4 {
            let [before, corner, after] = [i + 3, i, i + 1].map(|k| corners[k % 4]);
            let half = |p: Point| ((corner.0 + p.0) / 2.0, (corner.1 + p.1) / 2.0);
            let runs = boundary_along(&block, &[vec![half(before), corner, half(after)]], 0.001);
            assert_eq!(runs.len(), 1, "{corner:?}: {runs:?}");
            assert_eq!(runs[0].len(), 3, "{corner:?}: {runs:?}");
            assert!((length(&runs[0]) - 10.0).abs() < 1e-6);
        }

        // 横穿而过、离边 0.01 mm 的平行线都不算压着
        let crossing = vec![(-5.0, 5.0), (15.0, 5.0)];
        let nearby = vec![(0.0, -0.01), (10.0, -0.01)];
        assert!(boundary_along(&block, &[crossing, nearby], 0.001).is_empty());
    }

    #[test]
    fn difference_cuts_a_hole_and_overlap_ignores_shared_borders() {
        let big = solid(rect(0.0, 0.0, 10.0, 10.0));
        let small = solid(rect(3.0, 3.0, 4.0, 4.0));
        let cut = difference(&big, &small);
        assert_eq!((cut.len(), cut[0].len()), (1, 2));
        assert!((area(&cut) - 84.0).abs() < 1e-9);

        assert!(overlaps(&big, &small));
        assert!(!overlaps(&cut, &small), "小方块正好落在孔里");
        assert!(!overlaps(&big, &solid(rect(10.0, 0.0, 5.0, 5.0))), "共边");
        assert!(!overlaps(&big, &solid(rect(10.0, 10.0, 5.0, 5.0))), "共点");
        assert!(
            !overlaps(&big, &solid(rect(10.0 - 1e-7, 0.0, 5.0, 10.0))),
            "换算误差造成的细缝"
        );
        assert!(overlaps(&big, &solid(rect(9.99, 0.0, 5.0, 10.0))));
    }
}
