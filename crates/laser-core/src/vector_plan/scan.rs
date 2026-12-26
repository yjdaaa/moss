//! 矢量扫描填充：扫描线与轮廓求交、分行分块，以及过扫描与双向扫描偏移。

use super::{DEFAULT_ACCELERATION_MM_S2, EPS, ScanBlock, ScanRow, Unit, close_contour, finite};
use crate::safety::SafetyError;
use laser_contracts::geometry::Point;

/// 单次填充的出光线段上限：再多说明尺寸或线距不合理（100 mm 见方、0.05 mm 线距约 2000 行）。
pub const MAX_FILL_SEGMENTS: usize = 400_000;

/// 自动过扫描下限与上限（mm）。
pub const MIN_AUTO_OVERSCAN_MM: f64 = 1.0;

pub const MAX_OVERSCAN_MM: f64 = 20.0;

/// 按速度与加速度算过扫描距离：加速到 `feed` 需要 v²/(2a)，限制在 [1, 20] mm，取 0.1 mm 整。
pub fn auto_overscan_mm(feed_mm_per_min: f64, acceleration_mm_s2: f64) -> f64 {
    let accel = if acceleration_mm_s2.is_finite() && acceleration_mm_s2 > 0.0 {
        acceleration_mm_s2
    } else {
        DEFAULT_ACCELERATION_MM_S2
    };
    let v = feed_mm_per_min.max(0.0) / 60.0;
    let d = v * v / (2.0 * accel);
    ((d * 10.0).ceil() / 10.0).clamp(MIN_AUTO_OVERSCAN_MM, MAX_OVERSCAN_MM)
}

/// 速度 → 偏移表最多几行。
pub const MAX_SCAN_OFFSET_ROWS: usize = 32;

/// 扫描偏移上限（mm）。
pub const MAX_SCAN_OFFSET_MM: f64 = 2.0;

/// 按“速度（mm/min）→ 双向扫描偏移（mm）”表在 `feed_mm_per_min` 处线性插值（2026-11-16，对齐 LightBurn
/// Scanning Offset Adjustment）：速度须严格递增（1 ~ 32 行），偏移 ±2 mm；低于首行或高于末行取端点值。
pub fn scan_offset_at(table: &[(f64, f64)], feed_mm_per_min: f64) -> Result<f64, SafetyError> {
    if table.is_empty() || table.len() > MAX_SCAN_OFFSET_ROWS {
        return Err(SafetyError("扫描偏移表须有 1 ~ 32 行"));
    }
    let valid_rows = table.iter().all(|&(speed, offset)| {
        speed.is_finite() && speed > 0.0 && offset.is_finite() && offset.abs() <= MAX_SCAN_OFFSET_MM
    });
    if !valid_rows || table.windows(2).any(|w| w[1].0 <= w[0].0) {
        return Err(SafetyError(
            "扫描偏移表的速度须为正数且从小到大不重复，偏移须在 -2 ~ 2 mm",
        ));
    }
    if !feed_mm_per_min.is_finite() {
        return Err(SafetyError("加工速度无效"));
    }
    let (first, last) = (table[0], table[table.len() - 1]);
    if feed_mm_per_min <= first.0 {
        return Ok(first.1);
    }
    if feed_mm_per_min >= last.0 {
        return Ok(last.1);
    }
    let k = table.partition_point(|row| row.0 <= feed_mm_per_min);
    let ((s0, o0), (s1, o1)) = (table[k - 1], table[k]);
    Ok(o0 + (o1 - o0) * (feed_mm_per_min - s0) / (s1 - s0))
}

/// 填充时怎么判断“在图形里面”。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillRule {
    /// 非零环绕（字体：内孔方向相反，所以不填）
    NonZero,
    /// 奇偶（画板图形各自独立填充时用）
    EvenOdd,
}

/// 填充分组（对齐 LightBurn Fill Grouping）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillGrouping {
    /// 一次填完：每行横穿所有图形，图形之间关光匀速滑过（LightBurn 默认，速度均匀）
    AllAtOnce,
    /// 逐块填充：每一笔 / 每一块单独蛇形扫完再去下一块（空白多、机器加速快时更省时）
    Individually,
    /// 沿轮廓填：从边往里一圈圈走，见 [`super::contour_fill`]
    Contour,
    /// 自动选最快：只出现在请求里，由 [`super::plan_fill`] 换成上面三种之一
    Auto,
}

impl FillGrouping {
    pub fn parse(value: Option<&str>) -> Result<Self, String> {
        match value.map(str::trim).filter(|v| !v.is_empty()) {
            None | Some("all") => Ok(Self::AllAtOnce),
            Some("individual") => Ok(Self::Individually),
            Some("contour") => Ok(Self::Contour),
            Some("auto") => Ok(Self::Auto),
            Some(other) => Err(format!(
                "fill_grouping 只能是 all / individual / contour / auto，收到 {other}"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::AllAtOnce => "all",
            Self::Individually => "individual",
            Self::Contour => "contour",
            Self::Auto => "auto",
        }
    }
}

/// 扫描填充选项（见模块说明）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FillOptions {
    pub spacing: f64,
    pub rule: FillRule,
    pub grouping: FillGrouping,
    /// 扫描方向与 +x 轴的夹角（度，按调用方坐标系逆时针）
    pub angle_deg: f64,
    pub cross_hatch: bool,
    pub bidirectional: bool,
    pub overscan_mm: f64,
    pub scan_offset_mm: f64,
}

impl FillOptions {
    /// 默认：横扫、一次填完、双向、不过扫描、无偏移。
    pub fn new(spacing: f64, rule: FillRule) -> Self {
        Self {
            spacing,
            rule,
            grouping: FillGrouping::AllAtOnce,
            angle_deg: 0.0,
            cross_hatch: false,
            bidirectional: true,
            overscan_mm: 0.0,
            scan_offset_mm: 0.0,
        }
    }

    /// 换成 `grouping` 后实际生效的设置：沿轮廓填没有扫描线，过扫描、扫描偏移、交叉排线都不起作用。
    pub fn with_grouping(self, grouping: FillGrouping) -> Self {
        let options = Self { grouping, ..self };
        if grouping != FillGrouping::Contour {
            return options;
        }
        Self {
            cross_hatch: false,
            overscan_mm: 0.0,
            scan_offset_mm: 0.0,
            ..options
        }
    }

    /// 过扫描与偏移让扫描线越出图形的最大距离（x, y 分量，mm）：排版留边与幅面检查用。
    /// `Auto` 按扫描留边：选填法之前就要排好版，而且图案位置要与默认填法一致。
    pub fn extension_mm(&self) -> (f64, f64) {
        if self.grouping == FillGrouping::Contour {
            return (0.0, 0.0);
        }
        let reach = self.overscan_mm + self.scan_offset_mm.abs() / 2.0;
        let mut angles = vec![self.angle_deg];
        if self.cross_hatch {
            angles.push(self.angle_deg + 90.0);
        }
        angles.iter().fold((0.0_f64, 0.0_f64), |(x, y), angle| {
            let (sin, cos) = angle.to_radians().sin_cos();
            (x.max(reach * cos.abs()), y.max(reach * sin.abs()))
        })
    }
}

/// AET 活动边表的一条非水平局部边（保留原始端点、精确 dy 与边序，保证 0 ULP 与 NonZero 同 u 稳定等价）。
#[derive(Clone, Copy)]
struct ScanEdge {
    y_min: f64,
    y_max: f64,
    ax: f64,
    ay: f64,
    dx: f64,
    dy: f64,
    dir: i32,
    order: usize,
}

/// 一个扫描角度下的所有行（局部坐标），使用 AET 活动边表避免每行遍历全部轮廓边。
fn scan_rows(
    contours: &[Vec<Point>],
    options: &FillOptions,
    cos: f64,
    sin: f64,
) -> Result<Vec<ScanRow>, SafetyError> {
    // 转到扫描方向为 +u 的局部坐标：u = x·cos + y·sin，v = −x·sin + y·cos
    let mut edges: Vec<ScanEdge> = Vec::with_capacity(contours.iter().map(Vec::len).sum());
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    let mut edge_order = 0usize;
    for path in contours {
        if path.len() < 2 {
            for &(x, y) in path {
                let v = -x * sin + y * cos;
                low = low.min(v);
                high = high.max(v);
            }
            continue;
        }
        let mut prev_u = path[0].0 * cos + path[0].1 * sin;
        let mut prev_v = -path[0].0 * sin + path[0].1 * cos;
        low = low.min(prev_v);
        high = high.max(prev_v);
        for &(x, y) in &path[1..] {
            let u = x * cos + y * sin;
            let v = -x * sin + y * cos;
            low = low.min(v);
            high = high.max(v);
            let dy = v - prev_v;
            if dy != 0.0 {
                let (y_min, y_max, dir) = if v > prev_v {
                    (prev_v, v, 1)
                } else {
                    (v, prev_v, -1)
                };
                edges.push(ScanEdge {
                    y_min,
                    y_max,
                    ax: prev_u,
                    ay: prev_v,
                    dx: u - prev_u,
                    dy,
                    dir,
                    order: edge_order,
                });
                edge_order += 1;
            }
            prev_u = u;
            prev_v = v;
        }
    }
    if !low.is_finite() || !high.is_finite() || high - low <= EPS {
        return Ok(Vec::new());
    }
    let count = ((high - low) / options.spacing).ceil() as usize;
    if count > MAX_FILL_SEGMENTS {
        return Err(SafetyError("填充行数过多，请加大线距或缩小尺寸"));
    }

    edges.sort_unstable_by(|a, b| a.y_min.total_cmp(&b.y_min));
    let inside = |winding: i32| match options.rule {
        FillRule::NonZero => winding != 0,
        FillRule::EvenOdd => winding % 2 != 0,
    };

    let mut rows = Vec::with_capacity(count);
    let mut active: Vec<ScanEdge> = Vec::with_capacity(128);
    let mut crossings: Vec<(f64, i32, usize)> = Vec::with_capacity(128);
    let mut edge_idx = 0usize;
    let mut total = 0usize;

    for row in 0..count {
        let v = low + options.spacing * (row as f64 + 0.5);
        if v >= high {
            break;
        }
        while edge_idx < edges.len() && edges[edge_idx].y_min <= v {
            let e = edges[edge_idx];
            edge_idx += 1;
            if e.y_max > v {
                active.push(e);
            }
        }
        active.retain(|e| e.y_max > v);
        crossings.clear();
        for e in &active {
            let u = e.ax + ((v - e.ay) / e.dy) * e.dx;
            crossings.push((u, e.dir, e.order));
        }
        crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.2.cmp(&b.2)));

        let mut spans = Vec::new();
        let mut winding = 0;
        let mut start = 0.0;
        for &(u, dir, _) in &crossings {
            let was_inside = inside(winding);
            winding += match options.rule {
                FillRule::NonZero => dir,
                FillRule::EvenOdd => 1,
            };
            if !was_inside && inside(winding) {
                start = u;
            } else if was_inside && !inside(winding) && u > start + EPS {
                spans.push((start, u));
            }
        }
        total += spans.len();
        if total > MAX_FILL_SEGMENTS {
            return Err(SafetyError("填充线段过多，请加大线距或缩小尺寸"));
        }
        rows.push(ScanRow { v, spans });
    }
    Ok(rows)
}

/// 把逐行交段连成一块块竖向区块：上下相邻、彼此只与对方重叠的交段接成一块（字的每一笔各成一块）。
/// 利用每行交段严格按 `start` 升序且互不重叠的性质，用双指针在 `O(A + S)` 内完成区间重叠匹配。
fn split_blocks(rows: Vec<ScanRow>) -> Vec<Vec<ScanRow>> {
    let mut finished: Vec<Vec<ScanRow>> = Vec::new();
    // 进行中的区块与它最后一行的交段
    let mut active: Vec<(Vec<ScanRow>, (f64, f64))> = Vec::new();
    let mut active_order: Vec<usize> = Vec::new();
    let mut down_count: Vec<usize> = Vec::new();
    let mut down_target: Vec<usize> = Vec::new();
    let mut up_count: Vec<usize> = Vec::new();
    let mut claimed: Vec<bool> = Vec::new();

    for row in rows {
        let spans = row.spans;
        let a_len = active.len();
        let s_len = spans.len();

        active_order.clear();
        active_order.extend(0..a_len);
        active_order.sort_unstable_by(|&i, &j| active[i].1.0.total_cmp(&active[j].1.0));

        down_count.clear();
        down_count.resize(a_len, 0);
        down_target.clear();
        down_target.resize(a_len, 0);
        up_count.clear();
        up_count.resize(s_len, 0);

        let mut j_start = 0usize;
        for &i in &active_order {
            let a = active[i].1;
            while j_start < s_len && spans[j_start].1 <= a.0 + EPS {
                j_start += 1;
            }
            let mut j = j_start;
            while j < s_len && spans[j].0 < a.1 - EPS {
                if a.0 < spans[j].1 - EPS {
                    down_count[i] += 1;
                    down_target[i] = j;
                    up_count[j] += 1;
                }
                j += 1;
            }
        }

        claimed.clear();
        claimed.resize(s_len, false);
        let mut next: Vec<(Vec<ScanRow>, (f64, f64))> = Vec::with_capacity(s_len);
        for (i, (mut block, _)) in active.into_iter().enumerate() {
            if down_count[i] == 1 {
                let j = down_target[i];
                if up_count[j] == 1 {
                    claimed[j] = true;
                    block.push(ScanRow {
                        v: row.v,
                        spans: vec![spans[j]],
                    });
                    next.push((block, spans[j]));
                    continue;
                }
            }
            finished.push(block);
        }
        for (j, span) in spans.iter().enumerate() {
            if !claimed[j] {
                next.push((
                    vec![ScanRow {
                        v: row.v,
                        spans: vec![*span],
                    }],
                    *span,
                ));
            }
        }
        active = next;
    }
    finished.extend(active.into_iter().map(|(block, _)| block));
    finished
}

/// 矢量扫描填充（见模块说明）。轮廓会先补成闭合折线。
pub fn scan_fill(contours: &[Vec<Point>], options: &FillOptions) -> Result<Vec<Unit>, SafetyError> {
    if !options.spacing.is_finite() || options.spacing <= 0.0 {
        return Err(SafetyError("填充线距必须是大于 0 的数字"));
    }
    if !options.angle_deg.is_finite()
        || !options.overscan_mm.is_finite()
        || !(0.0..=MAX_OVERSCAN_MM).contains(&options.overscan_mm)
        || !options.scan_offset_mm.is_finite()
        || options.scan_offset_mm.abs() > 2.0
    {
        return Err(SafetyError(
            "扫描角度、过扫描（0 ~ 20 mm）或扫描偏移（±2 mm）无效",
        ));
    }
    if contours.iter().any(|path| !finite(path)) {
        return Err(SafetyError("填充轮廓含有无效坐标"));
    }
    // 扫描只看相邻两点组成的边：没有首尾相同的轮廓先补上闭合边，否则交点成单、整片漏填
    let closed: Vec<Vec<Point>> = contours
        .iter()
        .filter_map(|path| close_contour(path))
        .collect();
    let mut angles = vec![options.angle_deg];
    if options.cross_hatch {
        angles.push(options.angle_deg + 90.0);
    }
    let mut units = Vec::new();
    let mut total = 0usize;
    for angle in angles {
        let (sin, cos) = angle.to_radians().sin_cos();
        let rows: Vec<ScanRow> = scan_rows(&closed, options, cos, sin)?
            .into_iter()
            .filter(|row| !row.spans.is_empty())
            .collect();
        total += rows.iter().map(|row| row.spans.len()).sum::<usize>();
        if total > MAX_FILL_SEGMENTS {
            return Err(SafetyError("填充线段过多，请加大线距或缩小尺寸"));
        }
        let blocks = match options.grouping {
            FillGrouping::AllAtOnce if !rows.is_empty() => vec![rows],
            FillGrouping::AllAtOnce => Vec::new(),
            FillGrouping::Individually => split_blocks(rows),
            FillGrouping::Contour | FillGrouping::Auto => {
                return Err(SafetyError("扫描填充只有一次填完和逐块填充两种"));
            }
        };
        units.extend(blocks.into_iter().map(|rows| {
            Unit::Scan(ScanBlock {
                rows,
                cos,
                sin,
                bidirectional: options.bidirectional,
                overscan: options.overscan_mm,
                offset: options.scan_offset_mm,
            })
        }));
    }
    Ok(units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aet_scan_fill_matches_naive_reference_on_complex_polygons() {
        // 含外框、内孔、凹多边形与重叠区域的复合轮廓
        let contours = vec![
            vec![
                (0.0, 0.0),
                (40.0, 0.0),
                (40.0, 30.0),
                (20.0, 18.0),
                (0.0, 30.0),
                (0.0, 0.0),
            ],
            vec![
                (8.0, 4.0),
                (16.0, 4.0),
                (16.0, 14.0),
                (8.0, 14.0),
                (8.0, 4.0),
            ],
            vec![
                (22.0, 3.0),
                (34.0, 3.0),
                (34.0, 15.0),
                (22.0, 15.0),
                (22.0, 3.0),
            ],
        ];

        // 朴素全边扫描参考实现（与改造前一致）
        let naive_scan_rows =
            |closed: &[Vec<Point>], options: &FillOptions, cos: f64, sin: f64| -> Vec<ScanRow> {
                let to_local = |p: Point| (p.0 * cos + p.1 * sin, -p.0 * sin + p.1 * cos);
                let rotated: Vec<Vec<Point>> = closed
                    .iter()
                    .map(|p| p.iter().map(|&pt| to_local(pt)).collect())
                    .collect();
                let mut low = f64::INFINITY;
                let mut high = f64::NEG_INFINITY;
                for pt in rotated.iter().flatten() {
                    low = low.min(pt.1);
                    high = high.max(pt.1);
                }
                let count = ((high - low) / options.spacing).ceil() as usize;
                let inside = |winding: i32| match options.rule {
                    FillRule::NonZero => winding != 0,
                    FillRule::EvenOdd => winding % 2 != 0,
                };
                let mut rows = Vec::new();
                for row in 0..count {
                    let v = low + options.spacing * (row as f64 + 0.5);
                    if v >= high {
                        break;
                    }
                    let mut hits = Vec::new();
                    for poly in &rotated {
                        for pair in poly.windows(2) {
                            let (a, b) = (pair[0], pair[1]);
                            let (lo, hi) = if a.1 <= b.1 { (a.1, b.1) } else { (b.1, a.1) };
                            if v >= lo && v < hi {
                                let t = (v - a.1) / (b.1 - a.1);
                                let u = a.0 + t * (b.0 - a.0);
                                let dir = if b.1 > a.1 { 1 } else { -1 };
                                hits.push((u, dir));
                            }
                        }
                    }
                    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
                    let mut spans = Vec::new();
                    let mut winding = 0;
                    let mut start = 0.0;
                    for &(u, dir) in &hits {
                        let was_inside = inside(winding);
                        winding += match options.rule {
                            FillRule::NonZero => dir,
                            FillRule::EvenOdd => 1,
                        };
                        if !was_inside && inside(winding) {
                            start = u;
                        } else if was_inside && !inside(winding) && u > start + EPS {
                            spans.push((start, u));
                        }
                    }
                    if !spans.is_empty() {
                        rows.push(ScanRow { v, spans });
                    }
                }
                rows
            };

        for rule in [FillRule::EvenOdd, FillRule::NonZero] {
            for &angle in &[0.0_f64, 37.0, 90.0, 135.0] {
                let options = FillOptions {
                    spacing: 0.75,
                    rule,
                    angle_deg: angle,
                    ..FillOptions::new(0.75, rule)
                };
                let (sin, cos) = angle.to_radians().sin_cos();
                let got: Vec<ScanRow> = scan_rows(&contours, &options, cos, sin)
                    .unwrap()
                    .into_iter()
                    .filter(|r| !r.spans.is_empty())
                    .collect();
                let expected = naive_scan_rows(&contours, &options, cos, sin);
                assert_eq!(
                    got.len(),
                    expected.len(),
                    "row count mismatch rule={rule:?} angle={angle}"
                );
                for (gr, er) in got.iter().zip(expected.iter()) {
                    assert!((gr.v - er.v).abs() <= 1e-12);
                    assert_eq!(gr.spans.len(), er.spans.len());
                    for (gs, es) in gr.spans.iter().zip(er.spans.iter()) {
                        assert!(
                            (gs.0 - es.0).abs() <= 1e-9 && (gs.1 - es.1).abs() <= 1e-9,
                            "span mismatch rule={rule:?} angle={angle} got={gs:?} ref={es:?}"
                        );
                    }
                }
            }
        }

        // 审查回归：NonZero 下内孔下顶点恰好落在扫描线 v = 0.5 上，必须保持原边序不裂段
        let v_on_tip = vec![
            vec![
                (0.0, 0.0),
                (20.0, 0.0),
                (20.0, 10.0),
                (0.0, 10.0),
                (0.0, 0.0),
            ],
            vec![(10.0, 0.5), (14.0, 5.0), (6.0, 5.0), (10.0, 0.5)],
        ];
        let opts = FillOptions::new(1.0, FillRule::NonZero);
        let got_tip: Vec<ScanRow> = scan_rows(&v_on_tip, &opts, 1.0, 0.0)
            .unwrap()
            .into_iter()
            .filter(|r| !r.spans.is_empty())
            .collect();
        let ref_tip = naive_scan_rows(&v_on_tip, &opts, 1.0, 0.0);
        assert_eq!(got_tip.len(), ref_tip.len());
        for (gr, er) in got_tip.iter().zip(ref_tip.iter()) {
            assert_eq!(gr.spans.len(), er.spans.len());
            for (gs, es) in gr.spans.iter().zip(er.spans.iter()) {
                assert!((gs.0 - es.0).abs() <= 1e-12 && (gs.1 - es.1).abs() <= 1e-12);
            }
        }
    }
}
