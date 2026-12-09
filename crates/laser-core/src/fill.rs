use crate::safety::SafetyError;
use crate::trace::validate_points;
pub use laser_contracts::geometry::{FillResult, FillStrategy, Paths, Point};

const EPS: f64 = 1e-9;
const MAX_FILL_SEGMENTS: usize = 20_000;

pub fn apply_vector_fill(
    paths: &[Vec<Point>],
    spacing: f64,
    strategy: FillStrategy,
) -> Result<FillResult, SafetyError> {
    if !spacing.is_finite() || spacing <= 0.0 {
        return Err(SafetyError("Fill spacing must be finite and positive"));
    }
    for path in paths {
        validate_points(path)?;
    }
    let mut result = FillResult {
        paths: paths.to_vec(),
        fill_strategy: if strategy == FillStrategy::Auto {
            FillStrategy::None
        } else {
            strategy
        },
        fill_spacing_mm: spacing,
        fill_segment_count: 0,
        fill_warnings: Vec::new(),
    };
    if strategy == FillStrategy::Auto {
        result
            .fill_warnings
            .push("fill_strategy=auto resolved to none for MVP safety.".to_owned());
    }
    if matches!(strategy, FillStrategy::None | FillStrategy::Auto) {
        return Ok(result);
    }
    for (index, path) in paths.iter().enumerate() {
        if !simple_closed(path) {
            result.fill_warnings.push(format!(
                "Path {index} is not a supported simple closed polygon; skipped fill."
            ));
            continue;
        }
        let Some(segments) = hatch(path, spacing)? else {
            result.fill_warnings.push(format!(
                "Path {index} has unsupported scanline intersections; skipped fill."
            ));
            continue;
        };
        let filled = if strategy == FillStrategy::Hatch {
            segments
                .into_iter()
                .map(|(a, b)| vec![a, b])
                .collect::<Paths>()
        } else {
            let mut joined = Vec::new();
            for (index, (a, b)) in segments.into_iter().enumerate() {
                if index % 2 == 0 {
                    joined.extend([a, b]);
                } else {
                    joined.extend([b, a]);
                }
            }
            if joined.is_empty() {
                Vec::new()
            } else {
                vec![joined]
            }
        };
        result.fill_segment_count += filled
            .iter()
            .map(|p| p.len().saturating_sub(1))
            .sum::<usize>();
        if result.fill_segment_count > MAX_FILL_SEGMENTS {
            return Err(SafetyError("Fill output exceeds the segment limit"));
        }
        result.paths.extend(filled);
    }
    Ok(result)
}

pub fn fill_polygon(
    path: &[Point],
    spacing: f64,
    strategy: FillStrategy,
) -> Result<Paths, SafetyError> {
    let result = apply_vector_fill(&[path.to_vec()], spacing, strategy)?;
    Ok(result.paths.into_iter().skip(1).collect())
}

fn hatch(path: &[Point], spacing: f64) -> Result<Option<Vec<(Point, Point)>>, SafetyError> {
    #[derive(Clone, Copy)]
    struct HatchEdge {
        y_min: f64,
        y_max: f64,
        ax: f64,
        ay: f64,
        dx: f64,
        dy: f64,
    }

    let polygon = &path[..path.len() - 1];
    let low = polygon.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let high = polygon
        .iter()
        .map(|p| p.1)
        .fold(f64::NEG_INFINITY, f64::max);
    if !((high - low) / spacing).is_finite()
        || (high - low) / spacing > MAX_FILL_SEGMENTS as f64 + 1.0
    {
        return Err(SafetyError("Fill output exceeds the segment limit"));
    }

    let mut edges: Vec<HatchEdge> = Vec::with_capacity(polygon.len());
    for (a, b) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        if (a.1 - b.1).abs() <= EPS {
            continue;
        }
        edges.push(HatchEdge {
            y_min: a.1.min(b.1),
            y_max: a.1.max(b.1),
            ax: a.0,
            ay: a.1,
            dx: b.0 - a.0,
            dy: b.1 - a.1,
        });
    }
    edges.sort_unstable_by(|a, b| a.y_min.total_cmp(&b.y_min));

    let mut segments = Vec::new();
    let mut active: Vec<HatchEdge> = Vec::with_capacity(8);
    let mut intersections: Vec<f64> = Vec::with_capacity(8);
    let mut edge_idx = 0usize;
    let mut y = low + spacing;
    while y < high - EPS {
        while edge_idx < edges.len() && edges[edge_idx].y_min <= y {
            let e = edges[edge_idx];
            edge_idx += 1;
            if e.y_max > y {
                active.push(e);
            }
        }
        active.retain(|e| e.y_max > y);
        intersections.clear();
        for e in &active {
            let x = e.ax + (y - e.ay) / e.dy * e.dx;
            if !x.is_finite() {
                return Err(SafetyError("Fill intersection overflowed"));
            }
            intersections.push(x);
        }
        intersections.sort_unstable_by(f64::total_cmp);
        if intersections.len() != 2 {
            return Ok(None);
        }
        if intersections[1] - intersections[0] > EPS {
            segments.push(((intersections[0], y), (intersections[1], y)));
        }
        let next = y + spacing;
        if next <= y {
            return Err(SafetyError(
                "Fill spacing is too small for these coordinates",
            ));
        }
        y = next;
    }
    Ok(Some(segments))
}

fn simple_closed(path: &[Point]) -> bool {
    if path.len() < 4 || squared(path[0], path[path.len() - 1]) > EPS {
        return false;
    }
    let polygon = &path[..path.len() - 1];
    let mut unique = Vec::new();
    for point in polygon {
        if !unique.contains(point) {
            unique.push(*point);
        }
        if unique.len() == 3 {
            break;
        }
    }
    if unique.len() < 3 {
        return false;
    }
    for i in 0..polygon.len() {
        for j in i + 1..polygon.len() {
            if j == i + 1 || (i == 0 && j == polygon.len() - 1) {
                continue;
            }
            let (a, b, c, d) = (
                polygon[i],
                polygon[(i + 1) % polygon.len()],
                polygon[j],
                polygon[(j + 1) % polygon.len()],
            );
            if orientation(a, b, c) * orientation(a, b, d) < 0.0
                && orientation(c, d, a) * orientation(c, d, b) < 0.0
            {
                return false;
            }
        }
    }
    true
}
fn squared(a: Point, b: Point) -> f64 {
    (a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)
}
fn orientation(a: Point, b: Point, c: Point) -> f64 {
    (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn square() -> Vec<Point> {
        vec![
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 10.0),
            (0.0, 10.0),
            (0.0, 0.0),
        ]
    }
    #[test]
    fn hatch_zigzag_and_auto_match_python_rules() {
        let hatch = apply_vector_fill(&[square()], 2.0, FillStrategy::Hatch).unwrap();
        assert_eq!(hatch.fill_segment_count, 4);
        assert_eq!(hatch.paths[1], vec![(0.0, 2.0), (10.0, 2.0)]);
        let zigzag = apply_vector_fill(&[square()], 2.0, FillStrategy::Zigzag).unwrap();
        assert_eq!(zigzag.fill_segment_count, 7);
        assert_eq!(&zigzag.paths[1][2..4], &[(10.0, 4.0), (0.0, 4.0)]);
        let auto = apply_vector_fill(&[square()], 2.0, FillStrategy::Auto).unwrap();
        assert_eq!(auto.paths, vec![square()]);
        assert_eq!(auto.fill_strategy, FillStrategy::None);
        assert_eq!(auto.fill_warnings.len(), 1);
    }
    #[test]
    fn rejects_invalid_numeric_input_and_skips_self_intersections() {
        for spacing in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e-20] {
            assert!(apply_vector_fill(&[square()], spacing, FillStrategy::Hatch).is_err());
        }
        assert!(apply_vector_fill(&[vec![(f64::NAN, 0.0)]], 1.0, FillStrategy::None).is_err());
        let bow = vec![
            (0.0, 0.0),
            (10.0, 10.0),
            (0.0, 10.0),
            (10.0, 0.0),
            (0.0, 0.0),
        ];
        let result =
            apply_vector_fill(std::slice::from_ref(&bow), 2.0, FillStrategy::Hatch).unwrap();
        assert_eq!(result.paths, vec![bow]);
        assert_eq!(result.fill_warnings.len(), 1);
    }
    #[test]
    fn closure_uses_squared_distance_tolerance() {
        let mut path = square();
        *path.last_mut().unwrap() = (1e-5, 0.0);
        assert!(simple_closed(&path));
        *path.last_mut().unwrap() = (1e-3, 0.0);
        assert!(!simple_closed(&path));
    }

    #[test]
    fn aet_hatch_matches_naive_reference_on_convex_and_rejects_concave() {
        // 1. 32 边凸多边形：AET 扫描线应与朴素全边遍历逐段一致
        let mut poly: Vec<Point> = (0..32)
            .map(|k| {
                let a = f64::from(k) * std::f64::consts::TAU / 32.0;
                (10.0 + 7.5 * a.cos(), 10.0 + 5.25 * a.sin())
            })
            .collect();
        poly.push(poly[0]);
        let spacing = 0.37;
        let aet = hatch(&poly, spacing).unwrap().unwrap();
        let low = poly[..poly.len() - 1]
            .iter()
            .map(|p| p.1)
            .fold(f64::INFINITY, f64::min);
        let high = poly[..poly.len() - 1]
            .iter()
            .map(|p| p.1)
            .fold(f64::NEG_INFINITY, f64::max);
        let mut naive = Vec::new();
        let mut y = low + spacing;
        while y < high - EPS {
            let mut xs = Vec::new();
            for pair in poly.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                if (a.1 - b.1).abs() > EPS && ((a.1 <= y && b.1 > y) || (b.1 <= y && a.1 > y)) {
                    xs.push(a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0));
                }
            }
            xs.sort_by(f64::total_cmp);
            assert_eq!(xs.len(), 2);
            if xs[1] - xs[0] > EPS {
                naive.push(((xs[0], y), (xs[1], y)));
            }
            y += spacing;
        }
        assert_eq!(aet, naive, "AET hatch 结果必须与朴素扫描线逐段一致");

        // 2. 凹 U 形多边形产生 4 交点时保持旧语义返回 Ok(None)
        let u_shape = vec![
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 10.0),
            (7.0, 10.0),
            (7.0, 3.0),
            (3.0, 3.0),
            (3.0, 10.0),
            (0.0, 10.0),
            (0.0, 0.0),
        ];
        assert_eq!(hatch(&u_shape, 0.75).unwrap(), None);
    }
}
