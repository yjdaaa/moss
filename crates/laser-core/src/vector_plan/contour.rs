//! 沿轮廓填充：从边往里一圈圈走，放不下一圈的窄处沿中线走一道。
//!
//! 相邻几层都从同一个底子内缩出来，不拿上一层接着缩：层层累积会让顶点越来越多。但缩得越深，相邻边
//! 互相交叉越多、算得越慢（一千个点的齿轮直接从原始轮廓算要几十秒），所以隔几层把当前剩余区域化简后
//! 换成新底子；文字的笔画通常几层就填满，用不上。
//! 剩余区域里半宽不到 [`WIDE`] 个线距的地方不走圈（来回两边会叠在一起），改走一道中线，
//! 所以比线距还细的笔画也有一道，粗笔画中间不会留白线。

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::{FillRule, Unit, distance};
use crate::polygon::{Join, Shape, difference, normalize, offset};
use crate::safety::SafetyError;
use laser_contracts::geometry::Point;
use rayon::prelude::*;

/// 半宽至少这么多个线距才走一圈。
const WIDE: f64 = 0.75;

/// 中线离同层的圈或别的中线不到这么多个线距就不走，免得同一处刻两遍。
const CLEARANCE: f64 = 0.5;

/// 两边相距不超过这么多个线距才算窄处。
const NARROW: f64 = 1.6;

/// 短于这么多个线距的中线，只有离别的线远（见 [`ISOLATED`]）才走，否则只会在转接处叠出深点。
const MIN_LINE: f64 = 2.0;

/// 离最近的线超过这么多个线距就是没刻到：尖角、小分叉里的短中线不能省。
const ISOLATED: f64 = 1.0;

/// 圈的折线化简误差（mm）。
const RING_TOLERANCE_MM: f64 = 0.004;

/// 最多隔这么多层换一次底子。
const REBASE_LEVELS: u32 = 8;

/// 内缩计算量超过顶点数的这么多倍就提前换底子（边太密、缩得太深）。
const REBASE_WORK_RATIO: usize = 8;

/// 换底子时的化简误差是线距的几分之一：只让更深处的圈整体偏一点，圈与圈的间距不变。
const REBASE_TOLERANCE: f64 = 0.02;

/// 单次内缩的计算量上限：交点全在内存里，到这里约 200 MB。
const MAX_INSET_WORK: usize = 250_000;

/// 单个连通形状的计算量上限（估算的求交次数加取样点数）：形状之内没法并行，到这里约 4 秒。
const MAX_SHAPE_WORK: usize = 1_500_000;

/// 所有形状合计的计算量上限：形状之间并行。12 毫米的圆 400 个约 480 万。
const MAX_TOTAL_WORK: usize = 6_000_000;

/// 超过上面的上限；自动选填法时据此跳过沿轮廓填。
pub(super) const TOO_COMPLEX: SafetyError =
    SafetyError("图形太复杂，没法沿轮廓填，请把填充分组换成“一次填完”");

/// 一个连通形状的计算量。`total` 各形状共用，只会累加，所以超没超限与线程先后无关。
struct Budget<'a> {
    total: &'a AtomicUsize,
    shape: usize,
}

impl Budget<'_> {
    fn spend(&mut self, work: usize) -> Result<(), SafetyError> {
        self.shape += work;
        let total = self.total.fetch_add(work, Ordering::Relaxed) + work;
        if self.shape > MAX_SHAPE_WORK || total > MAX_TOTAL_WORK {
            return Err(TOO_COMPLEX);
        }
        Ok(())
    }
}

/// 沿轮廓填满 [`crate::polygon::normalize`] 过的区域，线距 `pitch`（mm）。最外圈离边半个线距，不需要再描边。
pub fn contour_fill(regions: &[Shape], pitch: f64) -> Result<Vec<Unit>, SafetyError> {
    if !pitch.is_finite() || pitch <= 0.0 {
        return Err(SafetyError("填充线距必须是大于 0 的数字"));
    }
    let total = AtomicUsize::new(0);
    let filled = regions
        .par_iter()
        .map(|shape| fill_shape(shape, pitch, &total))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(filled.into_iter().flatten().collect())
}

/// 内缩一次的计算量：大约要求多少次交。相距在 `depth` 以内的边内缩后互相交叉，
/// 所以把边按 `depth` 分格，每格的边两两算一次。
fn inset_work(shapes: &[Shape], depth: f64) -> usize {
    let mut cells: HashMap<(i64, i64), usize> = HashMap::new();
    for ring in shapes.iter().flatten() {
        for (i, &a) in ring.iter().enumerate() {
            let middle = lerp(a, ring[(i + 1) % ring.len()], 0.5);
            *cells.entry(cell(middle, depth)).or_default() += 1;
        }
    }
    cells.values().map(|count| count * count).sum()
}

fn fill_shape(shape: &Shape, pitch: f64, total: &AtomicUsize) -> Result<Vec<Unit>, SafetyError> {
    let mut budget = Budget { total, shape: 0 };
    // 一开始也化简：点很密的圆（几百个点）不化简会慢几十倍
    let mut base = rebase(std::slice::from_ref(shape), pitch);
    let mut rings: Vec<Unit> = Vec::new();
    let mut lines: Vec<Unit> = Vec::new();
    let mut drawn = Near::new(CLEARANCE * pitch);
    // `level` 从当前底子数起
    let mut level = 0_u32;
    loop {
        let depth = f64::from(level) * pitch;
        let mut left = if level == 0 {
            base.clone()
        } else {
            offset(&base, -depth, Join::Round)
        };
        if left.is_empty() {
            break;
        }
        let mut core_depth = depth + WIDE * pitch;
        let mut work = inset_work(&base, core_depth);
        let points: usize = base.iter().flatten().map(Vec::len).sum();
        if level > 0 && (level >= REBASE_LEVELS || work > REBASE_WORK_RATIO * points) {
            base = rebase(&left, pitch);
            left = base.clone();
            level = 0;
            core_depth = WIDE * pitch;
            work = inset_work(&base, core_depth);
        }
        if work > MAX_INSET_WORK {
            return Err(TOO_COMPLEX);
        }
        budget.spend(work)?;
        let core = offset(&base, -core_depth, Join::Round);
        let grow = |distance: f64| {
            if core.is_empty() {
                Vec::new()
            } else {
                offset(&core, distance, Join::Miter)
            }
        };
        let level_rings: Vec<Vec<Point>> = grow((WIDE - 0.5) * pitch)
            .iter()
            .flatten()
            .map(|ring| simplify_ring(ring, RING_TOLERANCE_MM))
            .collect();
        let narrow = if core.is_empty() {
            left
        } else {
            // 多扩 0.02 个线距，免得数值误差在交界处留下细丝
            difference(&left, &grow((WIDE + 0.02) * pitch))
        };
        for part in &narrow {
            let (lo, hi) = bounds(&part[0]);
            if distance(lo, hi) < ISOLATED * pitch {
                continue;
            }
            let near_rings = rings_around(&level_rings, (lo, hi), pitch, &mut budget)?;
            for line in centre_lines(part, pitch, &near_rings, &drawn, &mut budget)? {
                drawn.add_path(&line);
                lines.push(Unit::Open(line));
            }
        }
        rings.extend(level_rings.into_iter().map(Unit::Closed));
        level += 1;
    }
    if rings.is_empty() && lines.is_empty() {
        // 整个形状还没两个线距大（小字号的标点）：描它的边，免得整块消失
        rings.extend(shape.iter().cloned().map(Unit::Closed));
    }
    rings.append(&mut lines);
    Ok(rings)
}

/// 化简后重新整理：化简可能让挨得很近的边碰到一起。
fn rebase(shapes: &[Shape], pitch: f64) -> Vec<Shape> {
    let rings: Vec<Vec<Point>> = shapes
        .iter()
        .flatten()
        .map(|ring| simplify_ring(ring, REBASE_TOLERANCE * pitch))
        .collect();
    normalize(&rings, FillRule::NonZero)
}

fn bounds(points: &[Point]) -> (Point, Point) {
    points.iter().fold(
        (
            (f64::INFINITY, f64::INFINITY),
            (f64::NEG_INFINITY, f64::NEG_INFINITY),
        ),
        |(lo, hi), p| {
            (
                (lo.0.min(p.0), lo.1.min(p.1)),
                (hi.0.max(p.0), hi.1.max(p.1)),
            )
        },
    )
}

fn lerp(a: Point, b: Point, t: f64) -> Point {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// 已经走过的线：按 `radius` 分格的取样点。只用来查“附近有没有”，结果与哈希表顺序无关。
struct Near {
    radius: f64,
    cells: HashMap<(i64, i64), Vec<Point>>,
}

impl Near {
    fn new(radius: f64) -> Self {
        Self {
            radius,
            cells: HashMap::new(),
        }
    }

    /// 取样点间距 0.4 个半径，返回点数。
    fn add_segment(&mut self, a: Point, b: Point) -> usize {
        let count = (distance(a, b) / (0.4 * self.radius)).ceil().max(1.0) as usize;
        for i in 0..=count {
            let p = lerp(a, b, i as f64 / count as f64);
            self.cells.entry(cell(p, self.radius)).or_default().push(p);
        }
        count
    }

    fn add_path(&mut self, path: &[Point]) {
        for pair in path.windows(2) {
            self.add_segment(pair[0], pair[1]);
        }
    }

    fn hit(&self, p: Point) -> bool {
        self.within(p, self.radius)
    }

    fn within(&self, p: Point, reach: f64) -> bool {
        let corner = |sign: f64| (p.0 + sign * reach, p.1 + sign * reach);
        box_cells(corner(-1.0), corner(1.0), self.radius).any(|key| {
            self.cells
                .get(&key)
                .is_some_and(|points| points.iter().any(|&q| distance(p, q) < reach))
        })
    }
}

fn cell(p: Point, size: f64) -> (i64, i64) {
    ((p.0 / size).floor() as i64, (p.1 / size).floor() as i64)
}

fn neighbours((x, y): (i64, i64)) -> impl Iterator<Item = (i64, i64)> {
    (-1..=1).flat_map(move |dx| (-1..=1).map(move |dy| (x + dx, y + dy)))
}

/// 窄块外框附近的圈。只看同一层的圈：别层的圈离边的深度差半个线距以上，到不了这块的中线旁边。
fn rings_around(
    rings: &[Vec<Point>],
    (lo, hi): (Point, Point),
    pitch: f64,
    budget: &mut Budget<'_>,
) -> Result<Near, SafetyError> {
    let reach = ISOLATED * pitch;
    let (lo, hi) = ((lo.0 - reach, lo.1 - reach), (hi.0 + reach, hi.1 + reach));
    let mut near = Near::new(CLEARANCE * pitch);
    for pair in rings.iter().flat_map(|ring| ring.windows(2)) {
        let (a, b) = (pair[0], pair[1]);
        // 先裁到外框里：大图形一圈很长，窄块往往只占一个角
        let (mut from, mut to) = (0.0_f64, 1.0_f64);
        for (start, end, min, max) in [(a.0, b.0, lo.0, hi.0), (a.1, b.1, lo.1, hi.1)] {
            let delta = end - start;
            if delta == 0.0 {
                if start < min || start > max {
                    to = -1.0;
                }
            } else {
                let (s, t) = ((min - start) / delta, (max - start) / delta);
                from = from.max(s.min(t));
                to = to.min(s.max(t));
            }
        }
        if from <= to {
            budget.spend(near.add_segment(lerp(a, b, from), lerp(a, b, to)))?;
        }
    }
    Ok(near)
}

/// 窄块的边，按 `size` 分格，供短射线查找。
struct EdgeGrid {
    size: f64,
    edges: Vec<(Point, Point)>,
    cells: HashMap<(i64, i64), Vec<usize>>,
}

impl EdgeGrid {
    fn new(part: &Shape, size: f64, budget: &mut Budget<'_>) -> Result<Self, SafetyError> {
        let edges: Vec<(Point, Point)> = part
            .iter()
            .flat_map(|ring| {
                ring.iter()
                    .copied()
                    .zip(ring.iter().copied().cycle().skip(1))
            })
            .collect();
        let mut cells: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        for (index, &(a, b)) in edges.iter().enumerate() {
            // 每小段不超过一格，只会落进它外框占的几格
            let count = (distance(a, b) / size).ceil().max(1.0);
            budget.spend(count as usize)?;
            for i in 0..count as usize {
                let (p, q) = (
                    lerp(a, b, i as f64 / count),
                    lerp(a, b, (i + 1) as f64 / count),
                );
                for key in box_cells(p, q, size) {
                    cells.entry(key).or_default().push(index);
                }
            }
        }
        Ok(Self { size, edges, cells })
    }

    /// 从 `p` 沿单位向量 `n` 走多远碰到边；`reach` 以内没有就是 `None`。
    fn shoot(&self, p: Point, n: Point, reach: f64) -> Option<f64> {
        let end = (p.0 + n.0 * reach, p.1 + n.1 * reach);
        box_cells(p, end, self.size)
            .filter_map(|key| self.cells.get(&key))
            .flatten()
            .filter_map(|&index| {
                let (e, f) = self.edges[index];
                let (sx, sy) = (f.0 - e.0, f.1 - e.1);
                let (rx, ry) = (e.0 - p.0, e.1 - p.1);
                let den = n.0 * sy - n.1 * sx;
                if den.abs() < 1e-12 {
                    return None;
                }
                let t = (rx * sy - ry * sx) / den;
                let u = (rx * n.1 - ry * n.0) / den;
                (t > 1e-6 && t <= reach && (-1e-9..=1.0 + 1e-9).contains(&u)).then_some(t)
            })
            .min_by(f64::total_cmp)
    }
}

/// 线段外框（留一点数值余量）占的格子。
fn box_cells(p: Point, q: Point, size: f64) -> impl Iterator<Item = (i64, i64)> {
    const SLACK: f64 = 1e-6;
    let lo = cell((p.0.min(q.0) - SLACK, p.1.min(q.1) - SLACK), size);
    let hi = cell((p.0.max(q.0) + SLACK, p.1.max(q.1) + SLACK), size);
    (lo.0..=hi.0).flat_map(move |x| (lo.1..=hi.1).map(move |y| (x, y)))
}

/// 窄块的中线：沿它的边取样，向里打射线到对边，取中点；两边各走一次，同一处只留先走到的那道。
fn centre_lines(
    part: &Shape,
    pitch: f64,
    rings: &Near,
    drawn: &Near,
    budget: &mut Budget<'_>,
) -> Result<Vec<Vec<Point>>, SafetyError> {
    let near = CLEARANCE * pitch;
    let edges = EdgeGrid::new(part, NARROW * pitch, budget)?;
    // 本块已取的中点：(位置, 第几条环, 在环上走了多远)
    let mut kept: HashMap<(i64, i64), Vec<(Point, usize, f64)>> = HashMap::new();
    let mut lines: Vec<Vec<Point>> = Vec::new();
    for (ring_index, ring) in part.iter().enumerate() {
        let mut walked = 0.0;
        let mut current: Vec<Point> = Vec::new();
        for (i, &a) in ring.iter().enumerate() {
            let b = ring[(i + 1) % ring.len()];
            let length = distance(a, b);
            if length < 1e-9 {
                continue;
            }
            // 区域在边的左侧
            let inward = (-(b.1 - a.1) / length, (b.0 - a.0) / length);
            let count = (length / (0.25 * pitch)).ceil() as usize;
            budget.spend(count)?;
            for k in 0..count {
                let t = (k as f64 + 0.5) / count as f64;
                let from = lerp(a, b, t);
                let at = walked + t * length;
                let middle = edges
                    .shoot(from, inward, NARROW * pitch)
                    .map(|gap| (from.0 + inward.0 * gap / 2.0, from.1 + inward.1 * gap / 2.0));
                let accepted = middle.filter(|&m| {
                    // 紧跟着的前几个点本来就挨着，不算重复；边走了一段、中点却没动，是绕过尖角又往回走
                    let repeated = neighbours(cell(m, near)).any(|key| {
                        kept.get(&key).is_some_and(|points| {
                            points.iter().any(|&(q, ring, when)| {
                                distance(q, m) < near
                                    && (ring != ring_index
                                        || at - when > 3.0 * pitch
                                        || distance(q, m) < 0.4 * (at - when))
                            })
                        })
                    });
                    !repeated && !rings.hit(m) && !drawn.hit(m)
                });
                let Some(m) = accepted else {
                    lines.extend(Some(std::mem::take(&mut current)));
                    continue;
                };
                if current
                    .last()
                    .is_some_and(|&last| distance(last, m) > 1.5 * pitch)
                {
                    lines.push(std::mem::take(&mut current));
                }
                current.push(m);
                kept.entry(cell(m, near))
                    .or_default()
                    .push((m, ring_index, at));
            }
            walked += length;
        }
        lines.push(current);
    }
    let length = |line: &[Point]| -> f64 { line.windows(2).map(|w| distance(w[0], w[1])).sum() };
    let (mut chosen, mut short): (Vec<_>, Vec<_>) = lines
        .into_iter()
        .filter(|line| line.len() >= 2)
        .partition(|line| length(line) >= MIN_LINE * pitch);
    let mut own = Near::new(near);
    for line in &chosen {
        own.add_path(line);
    }
    short.sort_by(|a, b| length(b).total_cmp(&length(a)));
    for line in short {
        let reach = ISOLATED * pitch;
        if line
            .iter()
            .any(|&p| ![rings, drawn, &own].iter().any(|l| l.within(p, reach)))
        {
            own.add_path(&line);
            chosen.push(line);
        }
    }
    Ok(chosen
        .iter()
        .map(|line| simplify(line, 0.1 * pitch))
        .collect())
}

/// 首尾不重复的环化简后补成首尾相同；从首点和中间点拆成两半，各自化简。
fn simplify_ring(ring: &[Point], tolerance: f64) -> Vec<Point> {
    let mut closed = ring.to_vec();
    closed.push(ring[0]);
    if closed.len() <= 6 {
        return closed;
    }
    let middle = closed.len() / 2;
    let mut out = simplify(&closed[..=middle], tolerance);
    out.pop();
    out.extend(simplify(&closed[middle..], tolerance));
    out
}

/// Ramer–Douglas–Peucker 折线化简，两端不动。用显式栈：几万个点的环递归可能很深。
fn simplify(points: &[Point], tolerance: f64) -> Vec<Point> {
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0, points.len() - 1)];
    while let Some((first, last)) = stack.pop() {
        let (a, b) = (points[first], points[last]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let length = dx.hypot(dy);
        let (mut far, mut at) = (tolerance, None);
        for (i, &q) in points.iter().enumerate().take(last).skip(first + 1) {
            let d = if length < 1e-9 {
                distance(q, a)
            } else {
                ((q.0 - a.0) * dy - (q.1 - a.1) * dx).abs() / length
            };
            if d > far {
                (far, at) = (d, Some(i));
            }
        }
        if let Some(i) = at {
            keep[i] = true;
            stack.push((first, i));
            stack.push((i, last));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(&p, kept)| kept.then_some(p))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 边不多但总长惊人的细带：分格前就要扣计算量，否则先占掉几十 GB 内存才轮到后面的上限。
    #[test]
    fn long_edges_are_charged_before_the_grid_is_built() {
        let ribbon = vec![vec![
            (0.0, 0.0),
            (2000.0, 0.0),
            (2000.0, 0.002),
            (0.0, 0.002),
        ]];
        let total = AtomicUsize::new(MAX_TOTAL_WORK - 10_000);
        let mut budget = Budget {
            total: &total,
            shape: 0,
        };
        assert_eq!(
            EdgeGrid::new(&ribbon, 0.08, &mut budget).err(),
            Some(TOO_COMPLEX)
        );
    }
}
