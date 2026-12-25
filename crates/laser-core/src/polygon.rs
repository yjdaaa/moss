//! 多边形布尔运算与内缩外扩（mm）：`i_overlay` 的薄封装，先换成 64 位整数网格再算，结果环必定闭合。
//!
//! 坐标必须是有限数，由调用方先查：`i_overlay` 遇到 NaN 或无穷大会直接 panic。

use crate::cut::signed_area;
use crate::vector_plan::FillRule;
use i_overlay::core::fill_rule::FillRule as OverlayFillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::overlay::{FloatOverlay, OverlayOptions};
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::style::{LineJoin, OutlineStyle};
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

/// 总面积（mm²，已扣掉孔）。
pub fn area(shapes: &[Shape]) -> f64 {
    shapes.iter().flatten().map(|ring| signed_area(ring)).sum()
}

/// 两组 [`normalize`] 过的区域有没有公共面积；只共边、共点不算。
pub fn overlaps(a: &[Shape], b: &[Shape]) -> bool {
    combine(a, b, OverlayRule::Intersect).iter().any(|shape| {
        let perimeter: f64 = shape
            .iter()
            .flat_map(|ring| ring.iter().zip(ring.iter().cycle().skip(1)))
            .map(|(p, q)| (q.0 - p.0).hypot(q.1 - p.1))
            .sum();
        2.0 * area(std::slice::from_ref(shape)) > MIN_OVERLAP_WIDTH_MM * perimeter
    })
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
