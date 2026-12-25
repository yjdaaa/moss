use super::*;
use crate::safety::SafetyError;

fn square(x: f64, y: f64, size: f64, ccw: bool) -> Vec<Point> {
    let mut points = vec![
        (x, y),
        (x + size, y),
        (x + size, y + size),
        (x, y + size),
        (x, y),
    ];
    if !ccw {
        points.reverse();
    }
    points
}

fn fill(spacing: f64) -> FillOptions {
    FillOptions::new(spacing, FillRule::NonZero)
}

fn individually(spacing: f64) -> FillOptions {
    FillOptions {
        grouping: FillGrouping::Individually,
        ..fill(spacing)
    }
}

fn block(unit: &Unit) -> &ScanBlock {
    match unit {
        Unit::Scan(block) => block,
        other => panic!("{other:?}"),
    }
}

fn point(step: &Step) -> Point {
    match *step {
        Step::Travel(p) | Step::Coast(p) | Step::Burn(p) => p,
    }
}

#[test]
fn holes_are_not_filled_under_the_nonzero_rule() {
    // “口”：外框逆时针、内孔顺时针
    let contours = vec![square(0.0, 0.0, 10.0, true), square(3.0, 3.0, 4.0, false)];
    let units = scan_fill(&contours, &individually(1.0)).unwrap();
    let planned = plan(units.clone(), (0.0, 0.0), &PlanOptions::default()).unwrap();
    for path in &planned.paths {
        let (a, b) = (path[0], path[path.len() - 1]);
        if a.1 > 3.0 && a.1 < 7.0 {
            let (lo, hi) = (a.0.min(b.0), a.0.max(b.0));
            assert!(hi <= 3.0 + 1e-9 || lo >= 7.0 - 1e-9, "{a:?} {b:?}");
        }
    }
    // 孔把中间几行分成左右两块，上下各一块：共 4 块
    assert_eq!(units.len(), 4, "{units:?}");
    assert_eq!(
        units.iter().map(|u| block(u).rows()).sum::<usize>(),
        3 + 3 + 4 + 4
    );
    // 一次填完：一整块，孔所在的行每行两段
    let all = scan_fill(&contours, &fill(1.0)).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(block(&all[0]).rows(), 10);
    assert_eq!(block(&all[0]).spans(), 14);
}

#[test]
fn contours_without_a_repeated_end_point_are_still_filled() {
    // 字体轮廓常不重复首点：漏掉闭合边会交点成单、整片漏填
    let open_square = vec![vec![(0.0, 0.0), (5.0, 0.0), (5.0, 5.0), (0.0, 5.0)]];
    let units = scan_fill(&open_square, &fill(1.0)).unwrap();
    assert_eq!(block(&units[0]).spans(), 5);
}

#[test]
fn individual_blocks_are_finished_before_moving_to_the_next() {
    // 两个分开的方块（两个字）：各成一块，两块之间只空走一次
    let contours = vec![square(0.0, 0.0, 5.0, true), square(20.0, 0.0, 5.0, true)];
    let units = scan_fill(&contours, &individually(0.5)).unwrap();
    assert_eq!(units.len(), 2);
    let planned = plan(units, (0.0, 0.0), &PlanOptions::default()).unwrap();
    let long_travels = planned
        .steps
        .windows(2)
        .filter(|w| matches!(w[1], Step::Travel(_)) && distance(point(&w[0]), point(&w[1])) > 1.0)
        .count();
    assert_eq!(long_travels, 1, "{:?}", planned.steps);
}

#[test]
fn fill_all_at_once_sweeps_each_row_across_every_shape_with_overscan() {
    // LightBurn 默认：每行横穿两个方块，中间关光匀速滑过；两头各多走 2 mm 关光
    let contours = vec![square(0.0, 0.0, 5.0, true), square(20.0, 0.0, 5.0, true)];
    let options = FillOptions {
        overscan_mm: 2.0,
        ..fill(1.0)
    };
    let units = scan_fill(&contours, &options).unwrap();
    assert_eq!(units.len(), 1);
    let planned = plan(units, (-2.0, 0.0), &PlanOptions::default()).unwrap();
    // 每行：空走到 -2 → 滑到 0 → 出光到 5 → 滑到 20 → 出光到 25 → 滑到 27
    let first_row: Vec<Step> = planned.steps[..6].to_vec();
    assert_eq!(
        first_row,
        vec![
            Step::Travel((-2.0, 0.5)),
            Step::Coast((0.0, 0.5)),
            Step::Burn((5.0, 0.5)),
            Step::Coast((20.0, 0.5)),
            Step::Burn((25.0, 0.5)),
            Step::Coast((27.0, 0.5)),
        ]
    );
    // 下一行反向（双向蛇形），从右侧过扫描处开始
    assert_eq!(planned.steps[6], Step::Travel((27.0, 1.5)));
    assert_eq!(planned.steps[7], Step::Coast((25.0, 1.5)));
    // 出光长度不受过扫描影响
    assert!((burn_length(&planned.paths) - 5.0 * 10.0).abs() < 1e-9);
    assert_eq!(options.extension_mm(), (2.0, 0.0));
}

#[test]
fn unidirectional_scans_every_row_the_same_way() {
    let options = FillOptions {
        bidirectional: false,
        ..fill(1.0)
    };
    let units = scan_fill(&[square(0.0, 0.0, 4.0, true)], &options).unwrap();
    let planned = plan(units, (10.0, 10.0), &PlanOptions::default()).unwrap();
    for pair in planned.steps.chunks(2) {
        let (Step::Travel(a), Step::Burn(b)) = (pair[0], pair[1]) else {
            panic!("{pair:?}")
        };
        assert!(b.0 > a.0, "每行都从左往右出光：{a:?} → {b:?}");
    }
}

#[test]
fn scan_offset_shifts_forward_and_return_rows_against_their_travel() {
    let options = FillOptions {
        scan_offset_mm: 0.2,
        ..fill(1.0)
    };
    let units = scan_fill(&[square(0.0, 0.0, 4.0, true)], &options).unwrap();
    let planned = plan(units, (0.0, 0.0), &PlanOptions::default()).unwrap();
    // 第一行往右：整体左挪 0.1；第二行往左：整体右挪 0.1
    let expected = [(-0.1, 0.5), (3.9, 0.5), (4.1, 1.5), (0.1, 1.5)];
    for (step, want) in planned.steps.iter().zip(expected) {
        assert!(distance(point(step), want) < 1e-9, "{step:?} vs {want:?}");
    }
    assert!(matches!(planned.steps[2], Step::Travel(_)));
    assert!(matches!(planned.steps[3], Step::Burn(_)));
}

#[test]
fn scan_offset_table_interpolates_at_the_job_speed() {
    let table = [(1000.0, 0.05), (3000.0, 0.15), (6000.0, 0.3)];
    assert!((scan_offset_at(&table, 2000.0).unwrap() - 0.1).abs() < 1e-12);
    assert!((scan_offset_at(&table, 4500.0).unwrap() - 0.225).abs() < 1e-12);
    assert_eq!(scan_offset_at(&table, 3000.0).unwrap(), 0.15);
    // 两端取端点值
    assert_eq!(scan_offset_at(&table, 500.0).unwrap(), 0.05);
    assert_eq!(scan_offset_at(&table, 9000.0).unwrap(), 0.3);
    assert_eq!(scan_offset_at(&[(1500.0, -0.1)], 99.0).unwrap(), -0.1);
    // 无效表
    assert!(scan_offset_at(&[], 1000.0).is_err());
    assert!(scan_offset_at(&[(2000.0, 0.1), (1000.0, 0.2)], 1500.0).is_err());
    assert!(scan_offset_at(&[(1000.0, 0.1), (1000.0, 0.2)], 1500.0).is_err());
    assert!(scan_offset_at(&[(1000.0, 3.0)], 1500.0).is_err());
    assert!(scan_offset_at(&[(0.0, 0.1)], 1500.0).is_err());
    assert!(scan_offset_at(&vec![(1.0, 0.0); 33], 1.0).is_err());
}

#[test]
fn scan_angle_and_cross_hatch_rotate_the_lines() {
    let vertical = FillOptions {
        angle_deg: 90.0,
        ..fill(1.0)
    };
    let units = scan_fill(&[square(0.0, 0.0, 4.0, true)], &vertical).unwrap();
    let planned = plan(units, (0.0, 0.0), &PlanOptions::default()).unwrap();
    for path in &planned.paths {
        assert!((path[0].0 - path[1].0).abs() < 1e-9, "90° 竖扫：{path:?}");
    }
    let cross = FillOptions {
        cross_hatch: true,
        ..fill(1.0)
    };
    let units = scan_fill(&[square(0.0, 0.0, 4.0, true)], &cross).unwrap();
    assert_eq!(units.len(), 2, "交叉排线多一遍转 90° 的扫描");
    let planned = plan(units, (0.0, 0.0), &PlanOptions::default()).unwrap();
    assert!((burn_length(&planned.paths) - 32.0).abs() < 1e-6);
}

#[test]
fn planning_keeps_every_burn_and_shortens_travel() {
    // 一排打乱顺序的短线：规划后出光长度不变、空走明显变短
    let mut units = Vec::new();
    for i in [7, 2, 9, 0, 5, 3, 8, 1, 6, 4] {
        let x = f64::from(i) * 10.0;
        units.push(Unit::Open(vec![(x, 0.0), (x + 5.0, 0.0)]));
    }
    let planned = plan(units, (0.0, 0.0), &PlanOptions::default()).unwrap();
    assert!((burn_length(&planned.paths) - 50.0).abs() < 1e-9);
    assert!(
        planned.stats.travel_distance_after < planned.stats.travel_distance_before * 0.5,
        "{:?}",
        planned.stats
    );
    // 开放线段不被闭合
    assert!(planned.paths.iter().all(|path| path.len() == 2));
}

#[test]
fn closed_contours_start_at_the_nearest_corner() {
    let planned = plan(
        vec![Unit::Closed(square(10.0, 10.0, 5.0, true))],
        (16.0, 16.0),
        &PlanOptions::default(),
    )
    .unwrap();
    assert_eq!(planned.paths[0][0], (15.0, 15.0));
    assert_eq!(planned.paths[0].first(), planned.paths[0].last());

    // 一条边上加了个共线的中间点：它离得最近，但不是尖角，起刀点仍放在角上
    let mut with_mid = square(0.0, 0.0, 10.0, true);
    with_mid.insert(1, (5.0, 0.0));
    let corner = plan(
        vec![Unit::Closed(with_mid.clone())],
        (5.0, -1.0),
        &PlanOptions::default(),
    )
    .unwrap();
    assert!(
        [(0.0, 0.0), (10.0, 0.0)].contains(&corner.paths[0][0]),
        "{:?}",
        corner.paths[0]
    );
    let nearest = plan(
        vec![Unit::Closed(with_mid)],
        (5.0, -1.0),
        &PlanOptions {
            prefer_corners: false,
            ..PlanOptions::default()
        },
    )
    .unwrap();
    assert_eq!(nearest.paths[0][0], (5.0, 0.0));
}

#[test]
fn duplicate_lines_are_burned_once() {
    // 同一个方块画了两遍（一遍换了起点、反了方向），一条线段正反各一遍
    let mut rotated = square(0.0, 0.0, 5.0, false);
    rotated.pop();
    rotated.rotate_left(2);
    rotated.push(rotated[0]);
    let units = vec![
        Unit::Closed(square(0.0, 0.0, 5.0, true)),
        Unit::Closed(rotated),
        Unit::Open(vec![(10.0, 0.0), (20.0, 0.0)]),
        Unit::Open(vec![(20.0, 0.0), (10.0, 0.0)]),
    ];
    let planned = plan(units.clone(), (0.0, 0.0), &PlanOptions::default()).unwrap();
    assert_eq!(planned.removed_duplicates, 2);
    assert!((burn_length(&planned.paths) - 30.0).abs() < 1e-9);
    let kept = plan(
        units,
        (0.0, 0.0),
        &PlanOptions {
            remove_overlaps: false,
            ..PlanOptions::default()
        },
    )
    .unwrap();
    assert_eq!(kept.removed_duplicates, 0);
    assert!((burn_length(&kept.paths) - 60.0).abs() < 1e-9);
}

#[test]
fn cutting_finishes_inner_contours_before_the_outer_one() {
    // 外框离起点最近，但里面两个孔必须先切
    let units = vec![
        Unit::Closed(square(0.0, 0.0, 30.0, true)),
        Unit::Closed(square(5.0, 5.0, 5.0, true)),
        Unit::Closed(square(18.0, 18.0, 5.0, true)),
    ];
    let planned = plan(
        units,
        (0.0, 0.0),
        &PlanOptions {
            inside_first: true,
            ..PlanOptions::default()
        },
    )
    .unwrap();
    let outer_at = planned
        .paths
        .iter()
        .position(|path| path.iter().any(|p| p.0 == 30.0))
        .unwrap();
    assert_eq!(outer_at, 2, "{:?}", planned.paths);
}

#[test]
fn layers_continue_from_where_the_previous_layer_ended() {
    let contours = vec![square(0.0, 0.0, 4.0, true)];
    let fills = scan_fill(&contours, &fill(1.0)).unwrap();
    let outline = vec![Unit::Closed(contours[0].clone())];
    let planned = plan_layers(vec![fills, outline], (0.0, 0.0), &PlanOptions::default()).unwrap();
    // 填充 4 行 + 轮廓 1 圈
    assert_eq!(planned.paths.len(), 5);
    assert!((burn_length(&planned.paths) - (16.0 + 16.0)).abs() < 1e-9);
    assert!(plan_layers(vec![Vec::new()], (0.0, 0.0), &PlanOptions::default()).is_err());
}

#[test]
fn auto_overscan_follows_speed_and_acceleration() {
    // 3000 mm/min = 50 mm/s，a = 1000 → 1.25 mm → 取整 1.3
    assert_eq!(auto_overscan_mm(3000.0, 1000.0), 1.3);
    // 慢速取下限 1 mm，极快取上限 20 mm
    assert_eq!(auto_overscan_mm(600.0, 1000.0), 1.0);
    assert_eq!(auto_overscan_mm(60_000.0, 100.0), 20.0);
    // 加速度无效时用默认 1000
    assert_eq!(auto_overscan_mm(3000.0, f64::NAN), 1.3);
}

#[test]
fn invalid_input_is_rejected() {
    assert!(plan(Vec::new(), (0.0, 0.0), &PlanOptions::default()).is_err());
    assert!(
        plan(
            vec![Unit::Open(vec![(f64::NAN, 0.0), (1.0, 0.0)])],
            (0.0, 0.0),
            &PlanOptions::default()
        )
        .is_err()
    );
    assert!(scan_fill(&[square(0.0, 0.0, 1.0, true)], &fill(0.0)).is_err());
    let too_far = FillOptions {
        overscan_mm: 50.0,
        ..fill(0.1)
    };
    assert!(scan_fill(&[square(0.0, 0.0, 1.0, true)], &too_far).is_err());
}

#[test]
fn option_a_planner_is_deterministic_with_containment_dedup_and_aabb_pruning() {
    let mut units = Vec::new();
    // 10x10 网格嵌套方框 + 故意加入的反向重复边，验证内孔先切、去重与确定性 2-opt
    for gy in 0..10 {
        for gx in 0..10 {
            let x0 = f64::from(gx) * 12.0;
            let y0 = f64::from(gy) * 12.0;
            units.push(Unit::Closed(square(x0, y0, 10.0, true)));
            units.push(Unit::Closed(square(x0 + 2.5, y0 + 2.5, 5.0, true)));
            units.push(Unit::Open(vec![(x0, y0), (x0 + 10.0, y0)]));
            units.push(Unit::Open(vec![(x0 + 10.0, y0), (x0, y0)]));
        }
    }
    let opts = PlanOptions {
        inside_first: true,
        prefer_corners: true,
        remove_overlaps: true,
    };
    let a = plan(units.clone(), (0.0, 0.0), &opts).unwrap();
    let b = plan(units, (0.0, 0.0), &opts).unwrap();
    assert_eq!(a.steps, b.steps, "确定性评估预算下多次规划结果必须完全一致");
    assert!(a.removed_duplicates >= 100, "重复开放边应被分桶去重");
}

fn contour(rings: &[Vec<Point>], pitch: f64) -> Vec<Unit> {
    contour_fill(&crate::polygon::normalize(rings, FillRule::NonZero), pitch).unwrap()
}

fn unit_points(unit: &Unit) -> &[Point] {
    match unit {
        Unit::Closed(points) | Unit::Open(points) => points,
        Unit::Scan(_) => panic!("沿轮廓填没有扫描行"),
    }
}

fn bar(length: f64, width: f64) -> Vec<Point> {
    vec![(0.0, 0.0), (length, 0.0), (length, width), (0.0, width)]
}

fn segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let square = dx * dx + dy * dy;
    let t = if square > 0.0 {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / square).clamp(0.0, 1.0)
    } else {
        0.0
    };
    distance(p, (a.0 + dx * t, a.1 + dy * t))
}

/// 走刀的每一处都在区域里（容许 0.01 mm），不进孔、不切过凹角。
fn assert_inside(rings: &[Vec<Point>], units: &[Unit]) {
    let closed: Vec<Vec<Point>> = rings.iter().filter_map(|r| close_contour(r)).collect();
    for pair in units.iter().flat_map(|unit| unit_points(unit).windows(2)) {
        let count = (distance(pair[0], pair[1]) / 0.02).ceil() as usize;
        for i in 0..=count {
            let t = i as f64 / count as f64;
            let p = (
                pair[0].0 + (pair[1].0 - pair[0].0) * t,
                pair[0].1 + (pair[1].1 - pair[0].1) * t,
            );
            let crossings = closed.iter().filter(|r| point_in_polygon(p, r)).count();
            let edge = closed
                .iter()
                .flat_map(|r| r.windows(2))
                .map(|w| segment_distance(p, w[0], w[1]))
                .fold(f64::INFINITY, f64::min);
            assert!(crossings % 2 == 1 || edge <= 0.01, "{p:?} 离边 {edge}");
        }
    }
}

/// 竖线 `x` 与走刀的交点，从小到大。
fn heights_at(x: f64, units: &[Unit]) -> Vec<f64> {
    let mut hits: Vec<f64> = units
        .iter()
        .flat_map(|unit| unit_points(unit).windows(2))
        .filter(|w| (w[0].0 <= x) != (w[1].0 <= x))
        .map(|w| w[0].1 + (x - w[0].0) / (w[1].0 - w[0].0) * (w[1].1 - w[0].1))
        .collect();
    hits.sort_by(f64::total_cmp);
    hits
}

#[test]
fn contour_fill_leaves_no_gap_wider_than_the_pitch_in_strokes_of_any_width() {
    let pitch = 0.1;
    for hundredths in 5..=100 {
        let width = f64::from(hundredths) / 100.0;
        let strip = vec![bar(6.0, width)];
        let units = contour(&strip, pitch);
        assert_inside(&strip, &units);
        for x in [0.61, 1.7, 3.013, 5.3] {
            let lines = heights_at(x, &units);
            assert!(!lines.is_empty(), "{width} mm 宽的长条不能丢");
            let widest = lines.windows(2).map(|w| w[1] - w[0]).fold(0.0, f64::max);
            assert!(widest <= 1.3 * pitch, "{width} mm：{lines:?}");
            assert!(
                lines[0] <= 0.76 * pitch && width - lines[lines.len() - 1] <= 0.76 * pitch,
                "{width} mm 的边上没刻到：{lines:?}"
            );
        }
        if width < 1.4 * pitch {
            assert_eq!(units.len(), 1, "{width} mm 只走一道中线");
        }
    }
}

#[test]
fn contour_fill_stays_inside_sharp_wavy_and_holed_regions() {
    let polar = |count: usize, center: Point, radius: &dyn Fn(f64) -> f64| -> Vec<Point> {
        (0..count)
            .map(|i| {
                let angle = i as f64 / count as f64 * std::f64::consts::TAU;
                let r = radius(angle);
                (center.0 + r * angle.cos(), center.1 + r * angle.sin())
            })
            .collect()
    };
    // 尖角星：每个角不到 20°
    let star: Vec<Point> = (0..14)
        .map(|i| {
            let angle = f64::from(i) / 14.0 * std::f64::consts::TAU;
            let r = if i % 2 == 0 { 5.0 } else { 1.5 };
            (r * angle.cos(), r * angle.sin())
        })
        .collect();
    // 波浪外圈套一个偏心圆孔：最薄处不到一个线距，厚处够走十几圈（会换底子）
    let wavy = polar(300, (0.0, 0.0), &|a| 4.0 + 0.4 * (9.0 * a).sin());
    let mut hole = polar(200, (1.3, 0.0), &|_| 2.2);
    hole.reverse();
    for rings in [vec![star], vec![wavy, hole]] {
        for pitch in [0.05, 0.1, 0.3] {
            let units = contour(&rings, pitch);
            assert_inside(&rings, &units);
            // 出光总长 × 线距约等于面积
            let area = crate::polygon::area(&crate::polygon::normalize(&rings, FillRule::NonZero));
            let burned: f64 = units
                .iter()
                .flat_map(|u| unit_points(u).windows(2))
                .map(|w| distance(w[0], w[1]) * pitch)
                .sum();
            assert!(
                (burned / area - 1.0).abs() < 0.12,
                "{pitch}: {burned} / {area}"
            );
        }
    }
}

#[test]
fn contour_fill_keeps_dots_smaller_than_the_pitch() {
    let dot = vec![vec![(1.0, 1.0), (1.08, 1.0), (1.08, 1.08), (1.0, 1.08)]];
    let units = contour(&dot, 0.1);
    assert_eq!(units.len(), 1, "{units:?}");
    assert_inside(&dot, &units);
}

/// 细长尖角和不到两个线距长的小碎块也要刻到（2 mm 高的小字全是这种地方），只许漏掉尖头一点点。
#[test]
fn contour_fill_reaches_sharp_tips_and_short_stubs() {
    let pitch = 0.1;
    let wedge = vec![(0.0, 0.0), (3.0, 0.0), (0.0, 0.9)];
    let stub = vec![(0.0, 0.0), (0.16, 0.0), (0.16, 0.07), (0.0, 0.07)];
    let arrow = vec![(0.0, 0.0), (0.5, 0.17), (0.0, 0.34), (0.12, 0.17)];
    for shape in [wedge, stub, arrow] {
        let rings = vec![shape];
        let units = contour(&rings, pitch);
        assert_inside(&rings, &units);
        let hi = rings[0]
            .iter()
            .fold((0.0, 0.0), |m: Point, p| (m.0.max(p.0), m.1.max(p.1)));
        let outline = close_contour(&rings[0]).unwrap();
        let (mut inside, mut missed) = (0, 0);
        for i in 0..(hi.0 / 0.01) as usize {
            for j in 0..(hi.1 / 0.01) as usize {
                let p = (0.005 + i as f64 * 0.01, 0.005 + j as f64 * 0.01);
                if !point_in_polygon(p, &outline) {
                    continue;
                }
                inside += 1;
                let nearest = units
                    .iter()
                    .flat_map(|u| unit_points(u).windows(2))
                    .map(|w| segment_distance(p, w[0], w[1]))
                    .fold(f64::INFINITY, f64::min);
                missed += usize::from(nearest > pitch);
            }
        }
        assert!(
            missed * 30 <= inside,
            "{rings:?}：{inside} 处里有 {missed} 处没刻到"
        );
    }
}

/// 几个分开的小图形，中间隔着大片空白（像一行稀疏的字）。
fn sparse() -> Vec<Vec<Point>> {
    (0..4)
        .flat_map(|i| {
            let x = f64::from(i) * 25.0;
            [
                square(x, 0.0, 6.0, true),
                square(x + 1.0, 1.0, 4.0, false),
                square(x + 8.0, 5.5, 0.4, true),
            ]
        })
        .collect()
}

/// 慢机器（200 mm/s²）上规划：填充加描边，沿轮廓填时不描边。
fn plan_on_slow_machine(
    rings: &[Vec<Point>],
    requested: &FillOptions,
    keep_lines: bool,
) -> Result<FillPlan, SafetyError> {
    let writer = crate::gcode::WriterOptions {
        width_mm: 200.0,
        height_mm: 50.0,
        power: 400,
        feed_rate: 1800,
        auto_close: false,
        laser_mode: "M4",
        power_scale: None,
    };
    let slow = crate::gcode::MotionProfile {
        rapid_mm_per_min: 2000.0,
        accel_x_mm_s2: 200.0,
        accel_y_mm_s2: 200.0,
        ..Default::default()
    };
    let start = (0.0, writer.height_mm);
    let plan = plan_fill(
        requested,
        keep_lines,
        start,
        &PlanOptions::default(),
        &writer,
        &slow,
        |options| {
            if options.grouping == FillGrouping::Contour {
                let regions = crate::polygon::normalize(rings, options.rule);
                return Ok(vec![contour_fill(&regions, options.spacing)?]);
            }
            let strokes = rings.iter().cloned().map(Unit::Closed).collect();
            Ok(vec![scan_fill(rings, options)?, strokes])
        },
    )?;
    if let Some(chosen) = plan
        .candidates
        .iter()
        .find(|c| c.grouping == plan.options.grouping)
    {
        // 候选秒数就是写成 G-code 后产品显示的秒数
        let gcode = crate::gcode::write_steps(&plan.planned.steps, &writer).unwrap();
        let shown = crate::gcode::estimate_time_with(&gcode, &slow).estimated_seconds;
        assert!((shown - chosen.estimated_seconds).abs() <= 0.11, "{shown}");
    }
    Ok(plan)
}

fn auto() -> FillOptions {
    FillOptions {
        grouping: FillGrouping::Auto,
        overscan_mm: 2.3,
        ..fill(0.1)
    }
}

#[test]
fn auto_grouping_picks_the_fastest_candidate_and_is_repeatable() {
    let dense: Vec<Vec<Point>> = (0..36)
        .map(|i| square(f64::from(i % 6) * 2.4, f64::from(i / 6) * 2.4, 2.0, true))
        .collect();
    for (rings, expected) in [
        (sparse(), FillGrouping::Contour),
        (dense, FillGrouping::AllAtOnce),
    ] {
        let plan = plan_on_slow_machine(&rings, &auto(), false).unwrap();
        let order: Vec<&str> = plan
            .candidates
            .iter()
            .map(|c| c.grouping.as_str())
            .collect();
        assert_eq!(order, ["all", "individual", "contour"]);
        assert_eq!(plan.options.grouping, expected, "{:?}", plan.candidates);
        let seconds = |g| {
            let found = plan.candidates.iter().find(|c| c.grouping == g);
            found.unwrap().estimated_seconds
        };
        assert!(
            plan.candidates
                .iter()
                .all(|c| seconds(expected) <= c.estimated_seconds)
        );
        // 结果就是直接指定那种填法的结果
        let direct = plan_on_slow_machine(&rings, &auto().with_grouping(expected), false).unwrap();
        assert_eq!(direct.planned, plan.planned);
        assert_eq!(direct.options, plan.options);
        // 换线程数重算，逐步相同
        let single = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap()
            .install(|| plan_on_slow_machine(&rings, &auto(), false))
            .unwrap();
        assert_eq!(single, plan);
    }
}

#[test]
fn auto_grouping_never_replaces_hatching_with_contours() {
    let crossed = FillOptions {
        cross_hatch: true,
        ..auto()
    };
    for (options, keep_lines) in [(auto(), true), (crossed, false)] {
        let plan = plan_on_slow_machine(&sparse(), &options, keep_lines).unwrap();
        assert_eq!(plan.candidates.len(), 2, "{:?}", plan.candidates);
        assert_ne!(plan.options.grouping, FillGrouping::Contour);
        assert_eq!(plan.options.cross_hatch, options.cross_hatch);
    }
}

#[test]
fn contour_grouping_ignores_scan_settings() {
    let options = FillOptions {
        scan_offset_mm: 0.4,
        cross_hatch: true,
        ..auto()
    };
    let contour = options.with_grouping(FillGrouping::Contour);
    assert_eq!((contour.overscan_mm, contour.scan_offset_mm), (0.0, 0.0));
    assert!(!contour.cross_hatch);
    // 还没换算过的请求也不留边；自动选时版面与默认填法一致
    let raw = FillOptions {
        grouping: FillGrouping::Contour,
        ..options
    };
    assert_eq!(raw.extension_mm(), (0.0, 0.0));
    let all = options.with_grouping(FillGrouping::AllAtOnce);
    assert_eq!(options.extension_mm(), all.extension_mm());
}

#[test]
fn auto_grouping_skips_contours_when_the_shape_is_too_complex() {
    // 一条边上三万个 0.01 mm 高的细齿
    let mut teeth: Vec<Point> = (0..30_000)
        .map(|i| (f64::from(i) * 0.005, f64::from(i % 2) * 0.01))
        .collect();
    teeth.extend([(150.0, 5.0), (0.0, 5.0)]);
    let plan = plan_on_slow_machine(std::slice::from_ref(&teeth), &auto(), false).unwrap();
    assert_eq!(plan.candidates.len(), 2);
    let error = plan_on_slow_machine(
        &[teeth],
        &auto().with_grouping(FillGrouping::Contour),
        false,
    )
    .unwrap_err();
    assert!(error.0.contains("一次填完"), "{error}");
}

#[test]
fn grouping_names_round_trip_and_unknown_values_list_all_four() {
    for name in ["all", "individual", "contour", "auto"] {
        assert_eq!(FillGrouping::parse(Some(name)).unwrap().as_str(), name);
    }
    let error = FillGrouping::parse(Some("zigzag")).unwrap_err();
    assert!(
        error.contains("all / individual / contour / auto"),
        "{error}"
    );
    assert!(contour_fill(&[], 0.0).is_err());
}
