use super::*;

#[test]
fn motion_extents_follow_modes_offsets_units_and_arcs() {
    // 生成任务的典型开头：G92 把当前位置设为原点，再走 0..80 × 0..20
    let job = "G21\nG90\nG92 X0 Y0 Z0\nM4 S0\nG0 X0 Y0\nG1 X80 Y0 S420\nG1 X80 Y20\nG0 X0 Y0\nM5";
    let e = motion_extents(job).unwrap().unwrap();
    assert_eq!((e.width(), e.height()), (80.0, 20.0));
    // 相对坐标与英寸
    let e = motion_extents("G91\nG1 X10 Y5\nG1 X10 Y5")
        .unwrap()
        .unwrap();
    assert_eq!((e.max_x, e.max_y), (20.0, 10.0));
    let e = motion_extents("G20\nG90\nG1 X2 Y1").unwrap().unwrap();
    assert!((e.max_x - 50.8).abs() < 1e-9 && (e.max_y - 25.4).abs() < 1e-9);
    // 中途 G92 改原点：之后的 X0 实际在开始点右侧 30 mm
    let e = motion_extents("G90\nG0 X30\nG92 X0\nG1 X100")
        .unwrap()
        .unwrap();
    assert_eq!(e.max_x, 130.0);
    // 负方向同样计入
    let e = motion_extents("G90\nG1 X-15 Y-5\nG1 X10 Y10")
        .unwrap()
        .unwrap();
    assert_eq!((e.width(), e.height()), (25.0, 15.0));
    // 逆时针半圆从 (10,0) 绕 (0,0) 到 (-10,0)，经过最高点 (0,10)
    let e = motion_extents("G90\nG0 X10 Y0\nG3 X-10 Y0 I-10 J0")
        .unwrap()
        .unwrap();
    assert!((e.max_y - 10.0).abs() < 1e-9 && e.min_y.abs() < 1e-9);
    // 顺时针同一半圆经过最低点 (0,-10)
    let e = motion_extents("G90\nG0 X10 Y0\nG2 X-10 Y0 I-10 J0")
        .unwrap()
        .unwrap();
    assert!((e.min_y + 10.0).abs() < 1e-9 && e.max_y.abs() < 1e-9);
    // 整圆
    let e = motion_extents("G90\nG0 X10 Y0\nG2 X10 Y0 I-10 J0")
        .unwrap()
        .unwrap();
    assert!((e.width() - 20.0).abs() < 1e-9 && (e.height() - 20.0).abs() < 1e-9);
    // 模态 G1 下只写坐标的行也算移动；注释里的坐标不算
    let e = motion_extents("G1 X5\nX40 ; X999\n(Y999) Y7")
        .unwrap()
        .unwrap();
    assert_eq!((e.max_x, e.max_y), (40.0, 7.0));
    assert_eq!(motion_extents("G21\nM5\n").unwrap(), None);
    assert!(motion_extents("G53 G0 X0 Y0").is_err());
    assert!(motion_extents("G28").is_err());
}

/// 2026-12-11：R 写法按固件公式求圆心。负 R（大于 180° 的弧）以前按弦中点为心估算，少算近一倍，可绕过行程复核。
#[test]
fn motion_extents_finds_true_center_for_r_arcs_and_rejects_other_planes() {
    let close = |a: f64, b: f64| (a - b).abs() < 1e-6;
    // R 等于半弦长：顺时针半圆从 (0,0) 经 (5,5) 到 (10,0)，与同一段 I/J 写法一致
    let r = motion_extents("G0 X0 Y0\nG2 X10 Y0 R5").unwrap().unwrap();
    let ij = motion_extents("G0 X0 Y0\nG2 X10 Y0 I5 J0")
        .unwrap()
        .unwrap();
    assert!(
        close(r.max_y, 5.0) && close(r.min_y, 0.0) && close(r.max_y, ij.max_y),
        "{r:?}"
    );
    // 逆时针同一半圆走下方
    let e = motion_extents("G0 X0 Y0\nG3 X10 Y0 R5").unwrap().unwrap();
    assert!(close(e.min_y, -5.0) && close(e.max_y, 0.0), "{e:?}");
    // 负 R 大弧：圆心 (5, 8.66)，顺时针绕远路经过最左、最上、最右点
    let e = motion_extents("G0 X0 Y0\nG2 X10 Y0 R-10").unwrap().unwrap();
    let cy = 75.0_f64.sqrt();
    assert!(close(e.min_x, -5.0) && close(e.max_x, 15.0), "{e:?}");
    assert!(close(e.max_y, cy + 10.0) && close(e.min_y, 0.0), "{e:?}");
    // 正 R 小弧：圆心 (5, -8.66)，只经过最上点附近的短弧，不再按弦中点 ±R 放大
    let e = motion_extents("G0 X0 Y0\nG2 X10 Y0 R10").unwrap().unwrap();
    assert!(close(e.min_x, 0.0) && close(e.max_x, 10.0), "{e:?}");
    assert!(close(e.max_y, 10.0 - cy) && close(e.min_y, 0.0), "{e:?}");
    // 英制单位同样换算
    let e = motion_extents("G20\nG0 X0 Y0\nG2 X1 Y0 R-1")
        .unwrap()
        .unwrap();
    assert!(close(e.max_y, (cy + 10.0) * 2.54), "{e:?}");
    // XZ / YZ 平面的圆弧会在 X 或 Y 方向鼓出端点之外：无法从文件计算
    assert!(motion_extents("G18\nG2 X10 Z0 I5 K0").is_err());
    assert!(motion_extents("G19 G3 Z5 J2 K0").is_err());
    assert!(motion_extents("G18\nG1 X10\nG17\nG2 X20 Y0 I5 J0").is_ok());
    // 非 XY 平面下的直线照常计算
    let e = motion_extents("G18\nG1 X12 Y3").unwrap().unwrap();
    assert_eq!((e.max_x, e.max_y), (12.0, 3.0));
}

#[test]
fn word_lexer_matches_firmware_for_spaced_words_so_travel_gate_sees_real_moves() {
    // 固件去掉空白后再解析：`G1 X 500 Y 400` 走到 X500 Y400，`M 3 S1000` 照样开激光
    let collect = |line: &str| {
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for_each_word(line, |l, v| a.push((l, v)));
        for_each_firmware_word(line, |l, v| b.push((l, v)));
        assert_eq!(a, b, "{line:?}");
        a
    };
    assert_eq!(
        collect("G1 X 500 Y 400"),
        vec![(b'G', 1.0), (b'X', 500.0), (b'Y', 400.0)]
    );
    assert_eq!(collect("M 3 S1000"), vec![(b'M', 3.0), (b'S', 1000.0)]);
    assert_eq!(collect("G1 X1 0"), vec![(b'G', 1.0), (b'X', 10.0)]);
    assert_eq!(
        collect("G1 X1(c)0 Y2"),
        vec![(b'G', 1.0), (b'X', 10.0), (b'Y', 2.0)]
    );
    assert_eq!(
        collect("G1X10Y-.5 ; X999"),
        vec![(b'G', 1.0), (b'X', 10.0), (b'Y', -0.5)]
    );
    assert!(collect("$J=G91 X10").is_empty());
    for line in [
        "G1 X1e5",
        "/G1 X5",
        "G1 X10-5 Y3",
        "%",
        "\u{3000}G1 X2",
        "G1 X-",
        "N10 G1 X5\r",
    ] {
        collect(line);
    }

    let e = motion_extents("G92 X0 Y0\nG1 X 500 Y 400\n")
        .unwrap()
        .unwrap();
    assert_eq!((e.width(), e.height()), (500.0, 400.0));
}

#[test]
fn motion_extents_rejects_coordinate_system_changes_after_origin_is_known() {
    // 文件头（第一次移动和 G92 之前）选坐标系按“原点即开始点”照常计算，如 LightBurn 的 `G54`
    let e = motion_extents("G00 G17 G40 G21 G54\nG1 X30 Y10")
        .unwrap()
        .unwrap();
    assert_eq!((e.width(), e.height()), (30.0, 10.0));
    for text in [
        "G1 X10\nG55\nG1 X10",
        "G92 X0 Y0\nG54\nG1 X10",
        "G92 X5\nG1 X10\nG92.1\nG1 X10",
        "G1 X10\nG92.2\nG1 X10",
        "G1 X10\nG59.1 X0",
    ] {
        assert!(motion_extents(text).is_err(), "{text:?}");
    }
    // G92.1 不得被当成 G92 设原点
    assert!(motion_extents("G1 X10\nG92.1 X0\nG1 X5").is_err());
    // 分词忽略 `$` 行，但点动与回零会真实移动
    assert!(motion_extents("G1 X10\n$J=G91 X500 F1000").is_err());
    assert!(motion_extents("  $h\nG1 X10").is_err());
    assert!(motion_extents("$32=1\nG1 X10").is_ok());
    // 默认拒绝（2026-12-12）：除不影响范围的纯数字设置外，其余 `$` 指令都算不出范围
    for text in [
        "$Settings/Erase\nG1 X10",
        "$WiFi/Disconnect\nG1 X10",
        "$Alarm/Send\nG1 X10",
        "$I\nG1 X10",
        "$MD=X\nG1 X10",
        "$ME\nG1 X10",
        "$+30=1\nG1 X10",
        "$30.0=1\nG1 X10",
        "$256=1\nG1 X10",
        "$022=0\nG1 X10",
    ] {
        assert!(motion_extents(text).is_err(), "{text:?}");
    }
    assert!(motion_extents("$30=1000\n$032=1\nG1 X10").is_ok());
    // 行中间的全角空格不当空白：`X\u{3000}20` 里的 X 读不到数字而作废（前端两个孪生解析器同口径）
    let e = motion_extents("G0 X10 Y5\nG1 X\u{3000}20 Y5")
        .unwrap()
        .unwrap();
    assert_eq!((e.max_x, e.max_y), (10.0, 5.0));
}

#[test]
fn raster_header_keeps_user_material_and_note_on_one_comment_line() {
    let bitmap = vec![vec![255, 0, 0, 255]];
    let plan = crate::raster::raster_plan(&bitmap, "scanline").unwrap();
    let mut options = raster_options_for_tests();
    options.material = Some("椴木\nG0 X900 Y900\rM3 S1000\u{2028}G1 X1".to_owned());
    options.safety_note = Some("ok\nM8".to_owned());
    let gcode = write_raster(&plan, 4, 1, &options).unwrap();
    assert!(gcode.contains("; Material: 椴木 G0 X900 Y900 M3 S1000 G1 X1; note: ok M8\n"));
    let e = motion_extents(&gcode).unwrap().unwrap();
    assert!(
        e.max_x < 100.0 && e.max_y < 100.0,
        "注释里的坐标不得变成运动"
    );
    assert!(
        !gcode
            .lines()
            .any(|line| line.starts_with("M8") || line.starts_with("G0 X900"))
    );
    assert_eq!(
        gcode_comment_text("普通材料"),
        std::borrow::Cow::Borrowed("普通材料")
    );
}
#[test]
fn modal_parser_and_estimator_cover_compact_words_arcs_and_pauses() {
    let text = "G21 G90 G94 M4 S100 F600\nG0X0Y0\nG1X10Y0\nG2 X0 Y10 I-5 J5 G4 P2\nM5";
    assert_eq!(parse_moves(text).len(), 2);
    let estimate = estimate_time(text, 1200.0);
    assert!(estimate.estimated_seconds > 2.0);
    assert!(estimate.laser_distance_mm > 0.0);

    // Test arc with R
    let text_r = "G21 G90 G94 M4 S100 F600\nG0 X0 Y0\nG2 X10 Y0 R5\nM5";
    let estimate_r = estimate_time(text_r, 1200.0);
    assert!(estimate_r.laser_distance_mm > 0.0);
}

#[test]
fn raster_writer_supports_scanline_and_segment() {
    let plan = crate::raster::RasterPlan {
        horizontal: vec![
            crate::raster::RasterSegment {
                axis: "horizontal",
                line: 0,
                start: 2,
                end: 8,
            },
            crate::raster::RasterSegment {
                axis: "horizontal",
                line: 1,
                start: 3,
                end: 7,
            },
        ],
        vertical: vec![],
        selected_axis: "horizontal",
        output_strategy: "scanline",
    };
    let options = RasterWriterOptions {
        pixel_size_mm: 0.1,
        overscan_mm: 1.0,
        work_area_width_mm: 100.0,
        work_area_height_mm: 100.0,
        power: 200,
        feed_rate: 1000,
        laser_mode: "M4",
        snake_scan: true,
        material: Some("basswood".into()),
        safety_note: Some("test".into()),
        power_scale: None,
        dot_width_mm: 0.0,
        scan_offset_mm: 0.0,
        origin_offset_mm: (0.0, 0.0),
        compact_modal: false,
    };
    let gcode = write_raster(&plan, 10, 2, &options).unwrap();
    assert!(gcode.contains("; Raster mode: black/white dithered scan"));
    assert!(gcode.contains("G1 X"));
    assert!(gcode.contains("M4 S0"));
    assert!(gcode.contains("M2"));

    let mut plan_seg = plan.clone();
    plan_seg.output_strategy = "segment";
    let gcode_seg = write_raster(&plan_seg, 10, 2, &options).unwrap();
    assert!(gcode_seg.contains("G1 X"));
}
#[test]
fn writer_is_stable() {
    assert_eq!(
        write_move(&Move {
            x: Some(1.0),
            y: Some(2.0),
            feed_rate: Some(600.0),
            power: Some(0.0),
            rapid: false
        }),
        "G1 X1.000 Y2.000 F600 S0"
    );
}

#[test]
fn outline_writer_flips_y_and_preview_is_nonblank() {
    let paths = vec![vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]];
    let options = WriterOptions {
        width_mm: 20.0,
        height_mm: 20.0,
        power: 120,
        feed_rate: 600,
        auto_close: true,
        laser_mode: "M4",
        power_scale: None,
    };
    let output = write_outline(&paths, &options).unwrap();
    assert!(output.contains("G1 X10.000 Y20.000 S120 F600"));
    assert!(output.contains("G1 X0.000 Y20.000 S120\n"));
    let preview = preview_outline(&paths, 100, 100, 20.0, 20.0).unwrap();
    assert!(preview.pixels().any(|pixel| pixel.0[0] == 0));
}

#[test]
fn preview_with_huge_coordinates_finishes_quickly_and_stays_bounded() {
    // X1e12 让旧实现的单段步数饱和到 u32::MAX（约 43 亿次循环），预览接口会被拖死
    // （固件不认科学计数法，这里写成整数字面量）
    let moves =
        parse_moves("G0 X0 Y2\nG1 X1000000000000 Y2 S500\nG1 X1000000000000 Y-1000000000000\n");
    let path: Vec<_> = moves
        .iter()
        .map(|m| (m.x.unwrap_or(0.0), m.y.unwrap_or(0.0)))
        .collect();
    assert_eq!(path[1], (1e12, 2.0));
    let paths = vec![path];
    let started = std::time::Instant::now();
    let gray = preview_outline(&paths, 101, 101, 10.0, 10.0).unwrap();
    // 可见部分仍按原位置绘制：y=2mm 那条线穿过整幅画布
    assert_eq!(gray.get_pixel(50, 20).0[0], 0);
    assert_eq!(gray.get_pixel(100, 20).0[0], 0);
    assert_eq!(gray.get_pixel(50, 80).0[0], 255);
    let rgba = preview_outline_rgba_with_options(&paths, 800, 600, 10.0, 10.0, false).unwrap();
    assert_eq!(rgba.dimensions(), (800, 600));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "预览耗时 {:?}",
        started.elapsed()
    );
    // 完全落在画布外的超大线段直接跳过
    let outside = vec![vec![(-1e15, -1e15), (-1e12, -2e12)]];
    let blank = preview_outline(&outside, 50, 50, 10.0, 10.0).unwrap();
    assert!(blank.pixels().all(|p| p.0[0] == 255));
}

fn all_on_circle(points: &[(f64, f64)], center: (f64, f64), radius: f64) -> bool {
    points
        .iter()
        .all(|p| ((p.0 - center.0).hypot(p.1 - center.1) - radius).abs() < 1e-6)
}

#[test]
fn preview_toolpath_tessellates_quarter_arc_with_ij() {
    let tp = preview_toolpath("G21 G90\nG0 X10 Y0\nM4 S500\nG3 X0 Y10 I-10 J0 F600\nM5");
    assert_eq!(tp.arcs_simplified, 0);
    assert_eq!(tp.paths.len(), 1);
    let path = &tp.paths[0];
    assert_eq!(path[0], (10.0, 0.0));
    assert_eq!(*path.last().unwrap(), (0.0, 10.0));
    assert!(
        path.len() > 9,
        "四分之一圆至少按 10° 一段拆：{}",
        path.len()
    );
    assert!(all_on_circle(path, (0.0, 0.0), 10.0));
    // 逆时针：所有点都在第一象限
    assert!(path.iter().all(|p| p.0 >= -1e-9 && p.1 >= -1e-9));
    let (min_x, min_y, max_x, max_y) = tp.bounds.unwrap();
    assert!(min_x.abs() < 1e-9 && min_y.abs() < 1e-9);
    assert!((max_x - 10.0).abs() < 1e-9 && (max_y - 10.0).abs() < 1e-9);
    // 顺时针同一对端点走另外 270°
    let cw = preview_toolpath("G0 X10 Y0\nG2 X0 Y10 I-10 J0");
    let (min_x, min_y, ..) = cw.bounds.unwrap();
    assert!((min_x + 10.0).abs() < 0.05 && (min_y + 10.0).abs() < 0.05);
}

#[test]
fn preview_toolpath_draws_full_circle_and_respects_units_and_relative_moves() {
    let tp = preview_toolpath("G0 X10 Y0\nG2 X10 Y0 I-10 J0");
    let path = &tp.paths[0];
    assert!(all_on_circle(path, (0.0, 0.0), 10.0));
    assert_eq!(*path.last().unwrap(), (10.0, 0.0));
    let (min_x, min_y, max_x, max_y) = tp.bounds.unwrap();
    for (value, expected) in [(min_x, -10.0), (min_y, -10.0), (max_x, 10.0), (max_y, 10.0)] {
        assert!((value - expected).abs() < 0.05, "{value} vs {expected}");
    }
    // 英制 + 相对坐标：G91 下终点相对当前点，I/J 也按英寸换算
    let inch = preview_toolpath("G20 G91\nG0 X1\nG3 X-1 Y1 I-1 J0");
    let path = &inch.paths[0];
    assert!(all_on_circle(path, (0.0, 0.0), 25.4));
    let last = *path.last().unwrap();
    assert!(last.0.abs() < 1e-9 && (last.1 - 25.4).abs() < 1e-9);
    // 不写 G 的模态行也照常连线
    let modal = preview_toolpath("G1 X5 Y0\nX5 Y5\nX0 Y5");
    assert_eq!(
        modal.paths[0],
        vec![(0.0, 0.0), (5.0, 0.0), (5.0, 5.0), (0.0, 5.0)]
    );
}

#[test]
fn preview_toolpath_r_form_picks_short_or_long_arc() {
    let r = 50f64.sqrt();
    // G2 从 (0,0) 到 (10,0)：R>0 圆心在弦右侧 (5,-5)，走上方 90°；R<0 圆心 (5,5)，绕上方走 270°
    let short = preview_toolpath(&format!("G1 X0 Y0\nG2 X10 Y0 R{r}"));
    assert!(all_on_circle(&short.paths[0], (5.0, -5.0), r));
    let (_, min_y, _, max_y) = short.bounds.unwrap();
    assert!(min_y.abs() < 1e-9 && (max_y - (r - 5.0)).abs() < 0.05);
    let long = preview_toolpath(&format!("G1 X0 Y0\nG2 X10 Y0 R-{r}"));
    assert!(all_on_circle(&long.paths[0], (5.0, 5.0), r));
    let (_, min_y, _, max_y) = long.bounds.unwrap();
    assert!(min_y.abs() < 1e-9 && (max_y - (5.0 + r)).abs() < 0.05);
    assert!(
        long.paths[0].iter().all(|p| p.1 >= -1e-9),
        "长弧不经过圆心下方"
    );
    assert!(long.paths[0].len() > short.paths[0].len());
    // G3 + R>0：圆心在弦左侧 (5,5)，走下方 90°
    let ccw = preview_toolpath(&format!("G1 X0 Y0\nG3 X10 Y0 R{r}"));
    assert!(all_on_circle(&ccw.paths[0], (5.0, 5.0), r));
    assert!(ccw.paths[0].iter().all(|p| p.1 <= 1e-9));
    // 半径不够跨过弦、起终点重合的 R 圆弧无法定圆：只画首尾连线
    let invalid = preview_toolpath("G0 X0 Y0\nG2 X10 Y0 R2\nG2 X10 Y0 R3");
    assert_eq!(invalid.arcs_simplified, 2);
    assert_eq!(invalid.paths[0], vec![(0.0, 0.0), (10.0, 0.0), (10.0, 0.0)]);
}

#[test]
fn preview_toolpath_bounds_arc_work() {
    // 每个大圆都按单段上限拆分，超出整份文件的点数预算后只画首尾连线
    let mut text = String::from("G0 X1000000 Y0\n");
    for _ in 0..2000 {
        text.push_str("G2 X1000000 Y0 I-1000000 J0\n");
    }
    // 超大半径与非 XY 平面的圆弧同样退回连线
    text.push_str("G2 X0 Y0 I-1000000000 J0\nG18\nG2 X5 Y0 I1 J0\n");
    let started = std::time::Instant::now();
    let tp = preview_toolpath(&text);
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    let points: usize = tp.paths.iter().map(Vec::len).sum();
    assert!(points <= MAX_PREVIEW_ARC_POINTS + 2010, "点数 {points}");
    let tessellated = MAX_PREVIEW_ARC_POINTS / MAX_PREVIEW_ARC_SEGMENTS;
    assert_eq!(tp.arcs_simplified, 2000 - tessellated + 2);
    // 拆分结果仍可按画布裁剪出图
    let rgba = preview_outline_rgba_with_options(&tp.paths, 200, 200, 10.0, 10.0, false).unwrap();
    assert_eq!(rgba.dimensions(), (200, 200));
}

#[test]
fn preview_preserves_top_left_source_coordinates() {
    let paths = vec![vec![(0.0, 2.0), (10.0, 2.0)]];
    let preview = preview_outline(&paths, 101, 101, 10.0, 10.0).unwrap();
    assert_eq!(preview.get_pixel(50, 20).0[0], 0);
    assert_eq!(preview.get_pixel(50, 80).0[0], 255);
    let output = write_outline(
        &paths,
        &WriterOptions {
            width_mm: 10.0,
            height_mm: 10.0,
            power: 120,
            feed_rate: 600,
            auto_close: false,
            laser_mode: "M4",
            power_scale: None,
        },
    )
    .unwrap();
    assert!(output.contains("G1 X10.000 Y8.000"));
}

#[test]
fn gcode_power_scale_detection_and_rescaling_work() {
    let original = "\
; Generated by laser-core
; GRBL laser mode expected: $30=1000, $32=1
G21
G90
M4 S0
G1 X10.000 Y20.000 S1000 F600
G1 X15.000 Y25.000 S120 F600
M5
";
    assert_eq!(detect_gcode_power_scale(original), Some(1000.0));
    let rescaled = rescale_gcode_power(original, 1000.0, 255.0);
    assert!(rescaled.contains("; GRBL laser mode expected: $30=255, $32=1"));
    assert!(rescaled.contains("M4 S0"));
    assert!(rescaled.contains("G1 X10.000 Y20.000 S255 F600"));
    assert!(rescaled.contains("G1 X15.000 Y25.000 S31 F600"));
    assert_eq!(detect_gcode_power_scale(&rescaled), Some(255.0));
}

#[test]
fn raster_writer_omits_redundant_m5_and_inherits_modal_feed_rate() {
    let bitmap = vec![vec![0, 0, 255, 0], vec![255, 0, 0, 255]];
    let plan = crate::raster::raster_plan(&bitmap, "scanline").unwrap();
    let options = RasterWriterOptions {
        pixel_size_mm: 0.1,
        overscan_mm: 1.0,
        work_area_width_mm: 100.0,
        work_area_height_mm: 100.0,
        power: 800,
        feed_rate: 3000,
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
    let gcode = write_raster(&plan, 4, 2, &options).unwrap();
    // 验证：中间各行换向处不含 M5，整个 G-code 仅在结束时出现一次 M5
    let m5_count = gcode.lines().filter(|l| l.trim() == "M5").count();
    assert_eq!(
        m5_count, 1,
        "M5 should only appear once at the very end of the job"
    );
    // 验证：F3000 仅在首条 G1 出现，后续 G1 模态继承不再输出 F3000
    let f_count = gcode.lines().filter(|l| l.contains("F3000")).count();
    // 开头有 G0 F3000，以及首个 G1 带 F3000，共 2 次
    assert_eq!(
        f_count, 2,
        "F3000 should only be output on initial G0 and first modal G1"
    );
}

#[test]
fn framing_gcode_generates_correct_box() {
    let gcode = generate_framing_gcode(10.0, 20.0, 50.0, 60.0, 1500, 1).unwrap();
    assert!(gcode.contains("G0 X10.000 Y20.000 F3000"));
    assert!(gcode.contains("M4 S1"));
    assert!(gcode.contains("G1 X50.000 Y20.000 F1500"));
    assert!(gcode.contains("G1 X50.000 Y60.000"));
    assert!(gcode.contains("G1 X10.000 Y60.000"));
    assert!(gcode.contains("G1 X10.000 Y20.000"));
    assert!(gcode.contains("M5 S0"));
    assert!(gcode.contains("M2"));

    let paths = vec![vec![(10.0, 10.0), (30.0, 40.0)]];
    let paths_gcode = generate_paths_framing_gcode(&paths, 100.0, 1200, 0).unwrap();
    assert!(paths_gcode.contains("G1 X30.000"));
    assert!(!paths_gcode.contains("M4 S"));
}

fn raster_options_for_tests() -> RasterWriterOptions {
    RasterWriterOptions {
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
    }
}

#[test]
fn dot_width_correction_shortens_each_run_and_rejects_width_not_below_interval() {
    let bitmap = vec![vec![255, 0, 0, 0, 255, 0, 255]];
    let plan = crate::raster::raster_plan(&bitmap, "scanline").unwrap();
    let plain = write_raster(&plan, 7, 1, &raster_options_for_tests()).unwrap();
    // 不补偿：第一段 X1.1→1.4，第二段 X1.5→1.6
    assert!(plain.contains("G1 X1.100 S0") && plain.contains("G1 X1.400 S800"));
    let corrected = write_raster(
        &plan,
        7,
        1,
        &RasterWriterOptions {
            dot_width_mm: 0.04,
            scan_offset_mm: 0.0,
            ..raster_options_for_tests()
        },
    )
    .unwrap();
    // 两端各缩 0.02 mm：1.12→1.38、1.52→1.58；过扫描范围不变
    for expected in [
        "G1 X1.120 S0",
        "G1 X1.380 S800",
        "G1 X1.520 S0",
        "G1 X1.580 S800",
        "G0 X0.100 Y0.000",
        "G1 X2.600 S0",
    ] {
        assert!(corrected.contains(expected), "缺 {expected}:\n{corrected}");
    }
    let mut segment = plan.clone();
    segment.output_strategy = "segment";
    let seg = write_raster(
        &segment,
        7,
        1,
        &RasterWriterOptions {
            dot_width_mm: 0.04,
            scan_offset_mm: 0.0,
            ..raster_options_for_tests()
        },
    )
    .unwrap();
    assert!(seg.contains("G1 X1.120 S0") && seg.contains("G1 X1.380 S800"));
    for bad in [0.1, 0.2, -0.01, f64::NAN] {
        let options = RasterWriterOptions {
            dot_width_mm: bad,
            scan_offset_mm: 0.0,
            ..raster_options_for_tests()
        };
        assert!(write_raster(&plan, 7, 1, &options).is_err(), "{bad}");
        assert!(write_grayscale_raster(&[vec![0, 1]], &[0, 500], &options).is_err());
    }
}

#[test]
fn grayscale_writer_varies_power_per_run_and_stays_in_bounds() {
    // 两行：下面一行先刻（机器 Y 自下而上），第二条扫描线反向
    let levels = vec![vec![0, 3, 3, 1, 0, 2], vec![2, 2, 0, 0, 3, 0]];
    let table = crate::raster::grayscale_power_table(4, 200, 800);
    assert_eq!(table, vec![0, 400, 600, 800]);
    let gcode = write_grayscale_raster(&levels, &table, &raster_options_for_tests()).unwrap();
    assert!(gcode.contains("; Raster mode: grayscale variable power (4 levels)"));
    assert!(gcode.contains("; GRBL laser mode expected: $30=1000, $32=1"));
    let body: Vec<&str> = gcode
        .lines()
        .skip_while(|l| !l.starts_with("G0 X"))
        .collect();
    assert_eq!(
        body,
        vec![
            // 图像第 2 行（y = 0）正向：X1.0~1.2 S600，空白，X1.4~1.5 S800
            "G0 X0.000 Y0.000",
            "G1 X1.000 S0 F1500",
            "G1 X1.200 S600",
            "G1 X1.400 S0",
            "G1 X1.500 S800",
            "G1 X2.500 S0",
            // 图像第 1 行（y = 0.1）反向；相邻不同功率直接换 S，不插空走
            "G0 X2.600 Y0.100",
            "G1 X1.600 S0",
            "G1 X1.500 S600",
            "G1 X1.400 S0",
            "G1 X1.300 S400",
            "G1 X1.100 S800",
            "G1 X0.100 S0",
            "M5",
            "M2",
        ]
    );
    let powers: Vec<i32> = gcode
        .lines()
        .filter_map(|l| l.split_whitespace().find_map(|t| t.strip_prefix('S')))
        .filter_map(|s| s.parse().ok())
        .collect();
    assert!(powers.iter().all(|p| (0..=800).contains(p)));

    // 点宽补偿只缩连续出光区的外端
    let trimmed = write_grayscale_raster(
        &[vec![0, 3, 1, 0]],
        &table,
        &RasterWriterOptions {
            dot_width_mm: 0.02,
            scan_offset_mm: 0.0,
            ..raster_options_for_tests()
        },
    )
    .unwrap();
    for expected in ["G1 X1.110 S0", "G1 X1.200 S800", "G1 X1.290 S400"] {
        assert!(trimmed.contains(expected), "缺 {expected}:\n{trimmed}");
    }
    // 功率表超出本次最大功率、级数越界、全白
    assert!(
        write_grayscale_raster(&levels, &[0, 400, 600, 900], &raster_options_for_tests()).is_err()
    );
    assert!(write_grayscale_raster(&levels, &[0, 400], &raster_options_for_tests()).is_err());
    let blank = write_grayscale_raster(&[vec![0, 0]], &table, &raster_options_for_tests()).unwrap();
    assert!(!blank.lines().any(|l| l.starts_with("G1 ")), "{blank}");
}

#[test]
fn write_raster_vertical_and_nan_options_never_panic() {
    let bitmap = vec![vec![0, 255], vec![0, 0], vec![0, 255], vec![255, 0]];
    let mut plan = crate::raster::raster_plan(&bitmap, "scanline").unwrap();
    plan.selected_axis = "vertical";
    let mut options = RasterWriterOptions {
        pixel_size_mm: 0.5,
        overscan_mm: 1.0,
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
    let gcode = write_raster(&plan, 2, 4, &options).unwrap();
    assert!(gcode.contains("G0 X0.000 Y"), "{gcode}");
    assert!(gcode.contains("G1 Y1.500 S0 F1800"), "{gcode}");
    assert!(gcode.contains("G0 X0.500 Y"), "{gcode}");

    options.overscan_mm = f64::NAN;
    assert!(write_raster(&plan, 2, 4, &options).is_err());
}

#[test]
fn acceleration_aware_estimate_is_slower_for_short_back_and_forth_rows() {
    // 一行 100 mm 长直线：加减速只占两头，与匀速估算接近
    let long = "G21 G90 M4 S0\nG1 X100 Y0 S500 F6000\nM5";
    // 快移 6000 mm/min（GRBL 里加工速度也不能超过它）
    let flat = estimate_time(long, 6000.0);
    let profile = MotionProfile {
        rapid_mm_per_min: 6000.0,
        ..MotionProfile::default()
    };
    let planned = estimate_time_with(long, &profile);
    assert!((flat.estimated_seconds - 1.0).abs() < 0.05, "{flat:?}");
    // 100 mm/s、a=1000：加速与减速各 0.1 s、各 5 mm，巡航 90 mm 0.9 s，共 1.1 s
    assert!(
        (planned.estimated_seconds - 1.1).abs() < 0.05,
        "{planned:?}"
    );

    // 100 行 2 mm 的来回扫描：每行都要掉头停住，匀速估算严重偏短
    let mut rows = String::from("G21 G90 M4 S0\n");
    for i in 0..100 {
        let x = if i % 2 == 0 { 2 } else { 0 };
        rows.push_str(&format!(
            "G1 X{x} Y{} S500 F6000\nG0 Y{}\n",
            i as f64 * 0.1,
            (i + 1) as f64 * 0.1
        ));
    }
    rows.push_str("M5\n");
    let flat = estimate_time(&rows, 6000.0);
    let planned = estimate_time_with(&rows, &profile);
    assert!(
        planned.estimated_seconds > flat.estimated_seconds * 2.0,
        "{flat:?} vs {planned:?}"
    );
    // 出光距离两者相同
    assert_eq!(flat.laser_distance_mm, planned.laser_distance_mm);

    // 加速度越大越快；轴最大速度封顶会变慢
    let fast = estimate_time_with(
        &rows,
        &MotionProfile {
            accel_x_mm_s2: 5000.0,
            accel_y_mm_s2: 5000.0,
            ..profile
        },
    );
    assert!(fast.estimated_seconds < planned.estimated_seconds);
    let capped = estimate_time_with(
        long,
        &MotionProfile {
            max_rate_x_mm_per_min: Some(3000.0),
            ..profile
        },
    );
    assert!(
        capped.estimated_seconds > estimate_time_with(long, &profile).estimated_seconds * 1.5,
        "{capped:?}"
    );

    // 直线上连续的共线小段不减速；90° 转角要减速
    let straight = "G21 G90 M4 S0\nG1 X50 Y0 S500 F6000\nG1 X100 Y0\nM5";
    assert!((estimate_time_with(straight, &profile).estimated_seconds - 1.1).abs() < 0.05);
    let corner = "G21 G90 M4 S0\nG1 X50 Y0 S500 F6000\nG1 X50 Y50\nM5";
    assert!(estimate_time_with(corner, &profile).estimated_seconds > 1.15);

    // 停顿照算
    let dwell = "G21 G90 M4 S0\nG4 P2\nM5";
    assert_eq!(estimate_time_with(dwell, &profile).estimated_seconds, 2.0);
}

#[test]
fn burn_hull_follows_lit_moves_only_and_outline_framing_closes() {
    // 一个三角形出光，两头还有关光的过扫描滑行：凸包只取出光点，以激光头起点为原点（G92）
    let text = "G21\nG90\nG92 X10 Y10 Z0\nM4 S0\nG0 X-5 Y0\nG1 X0 Y0 S0 F1000\nG1 X20 Y0 S500\nG1 X10 Y15 S500\nG1 X0 Y0 S500\nG1 X-5 Y0 S0\nM5\nM2\n";
    let hull = burn_hull(text).unwrap();
    assert_eq!(hull.len(), 3, "{hull:?}");
    for corner in [(-10.0, -10.0), (10.0, -10.0), (0.0, 5.0)] {
        assert!(
            hull.iter()
                .any(|p| (p.0 - corner.0).abs() < 1e-9 && (p.1 - corner.1).abs() < 1e-9),
            "{hull:?} 缺 {corner:?}"
        );
    }
    // 圆弧只知道端点：不给轮廓，退回矩形
    assert!(burn_hull("G21\nM4 S0\nG1 X10 Y0 S500 F600\nG2 X0 Y0 I-5 J0\nM5").is_none());
    assert!(
        burn_hull("G21\nM4 S0\nG1 X10 Y0 S500 F600\nM5").is_none(),
        "一条线没有面积"
    );

    let framing = generate_outline_framing_gcode(&hull, 2000, 0).unwrap();
    let moves: Vec<&str> = framing.lines().filter(|l| l.starts_with("G1 ")).collect();
    assert_eq!(moves.len(), 3, "{framing}");
    assert!(moves[0].contains("F2000"));
    assert!(!framing.contains("M4"), "功率 0 不出光");
    assert!(framing.trim_end().ends_with("G0 X0 Y0 F3000\nM2"));
    let lit = generate_outline_framing_gcode(&hull, 2000, 10).unwrap();
    assert!(lit.contains("M4 S10"));
    assert!(generate_outline_framing_gcode(&hull[..2], 2000, 0).is_err());
    assert!(
        generate_outline_framing_gcode(&[(0.0, 0.0), (f64::NAN, 1.0), (1.0, 1.0)], 2000, 0)
            .is_err()
    );
}

#[test]
fn steps_write_travel_coast_and_burn_with_flipped_y() {
    let options = WriterOptions {
        width_mm: 10.0,
        height_mm: 10.0,
        power: 500,
        feed_rate: 1200,
        auto_close: false,
        laser_mode: "M4",
        power_scale: None,
    };
    let gcode = write_steps(
        &[
            Step::Travel((-1.0, 2.0)),
            Step::Coast((0.0, 2.0)),
            Step::Burn((5.0, 2.0)),
            Step::Coast((6.0, 2.0)),
            Step::Travel((6.0, 3.0)),
            Step::Burn((1.0, 3.0)),
        ],
        &options,
    )
    .unwrap();
    let body: Vec<&str> = gcode
        .lines()
        .skip_while(|l| !l.starts_with("G0 F3000"))
        .skip(1)
        .collect();
    assert_eq!(
        body,
        vec![
            "G0 X-1.000 Y8.000",
            "G1 X0.000 Y8.000 S0 F1200",
            "G1 X5.000 Y8.000 S500",
            "G1 X6.000 Y8.000 S0",
            "G0 X6.000 Y7.000",
            "G1 X1.000 Y7.000 S500",
            "S0",
            "M5",
            "M2",
        ]
    );
    assert!(write_steps(&[Step::Burn((f64::NAN, 0.0))], &options).is_err());
}

/// 2026-11-17（技术书 r45）：位图双向扫描偏移——蛇形扫描时正向行往回、反向行往前各挪一半；
/// 一半超过过扫描时拒绝。
#[test]
fn raster_scan_offset_shifts_alternate_rows_against_travel() {
    let bitmap = vec![vec![0_u8, 0, 0, 0], vec![0, 0, 0, 0]];
    let plan =
        crate::raster::raster_plan_with_direction(&bitmap, "horizontal", "scanline").unwrap();
    let options = |offset: f64| RasterWriterOptions {
        pixel_size_mm: 1.0,
        overscan_mm: 1.0,
        work_area_width_mm: 10.0,
        work_area_height_mm: 10.0,
        power: 500,
        feed_rate: 1000,
        laser_mode: "M4",
        snake_scan: true,
        material: None,
        safety_note: None,
        power_scale: None,
        dot_width_mm: 0.0,
        scan_offset_mm: offset,
        origin_offset_mm: (0.0, 0.0),
        compact_modal: false,
    };
    let burns = |gcode: &str| -> Vec<String> {
        gcode
            .lines()
            .filter(|l| l.starts_with("G1 ") && l.contains(" S500"))
            .map(str::to_owned)
            .collect()
    };
    let plain = burns(&write_raster(&plan, 4, 2, &options(0.0)).unwrap());
    let shifted = burns(&write_raster(&plan, 4, 2, &options(0.4)).unwrap());
    // 正向行终点 5.000 → 4.800，反向行终点 1.000 → 1.200
    assert_eq!(plain, ["G1 X5.000 S500", "G1 X1.000 S500"]);
    assert_eq!(shifted, ["G1 X4.800 S500", "G1 X1.200 S500"]);
    assert!(write_raster(&plan, 4, 2, &options(2.2)).is_err());
}

/// 图案占满幅面时，扫描偏移只缩短行首行尾的关光滑行：不写负坐标、不超幅面，出光坐标照样错开半个偏移。
#[test]
fn raster_scan_offset_never_leaves_the_work_area() {
    use crate::raster::{FlatGrid, grayscale_power_table, raster_plan_flat};

    let options = |offset: f64| RasterWriterOptions {
        pixel_size_mm: 1.0,
        overscan_mm: 3.0,
        work_area_width_mm: 100.0,
        work_area_height_mm: 100.0,
        power: 500,
        feed_rate: 1000,
        laser_mode: "M4",
        snake_scan: true,
        material: None,
        safety_note: None,
        power_scale: None,
        dot_width_mm: 0.0,
        scan_offset_mm: offset,
        origin_offset_mm: (0.0, 0.0),
        compact_modal: false,
    };
    let moves = |options: &RasterWriterOptions| -> Vec<String> {
        let plan = raster_plan_flat(&FlatGrid::new(94, 2, 0), "horizontal", "scanline").unwrap();
        write_raster_body(&plan, 94, 2, options).unwrap()
    };
    assert_eq!(
        moves(&options(0.3)),
        [
            "G0 X0.000 Y0.000",
            "G1 X2.850 S0 F1000",
            "G1 X96.850 S500",
            "G1 X99.850 S0",
            "G0 X100.000 Y1.000",
            "G1 X97.150 S0",
            "G1 X3.150 S500",
            "G1 X0.150 S0",
        ]
    );
    // 单向扫描没有来回错位，偏移不起作用
    let one_way = |offset: f64| RasterWriterOptions {
        snake_scan: false,
        ..options(offset)
    };
    assert_eq!(moves(&one_way(0.3)), moves(&one_way(0.0)));

    let profile = MotionProfile::default();
    let table = grayscale_power_table(4, 100, 500);
    // (出光起止 x, 功率)，按写出顺序
    let burns = |gcode: &str| -> Vec<(f64, f64)> {
        let mut at = (0.0, 0.0);
        let mut out = Vec::new();
        for m in parse_moves(gcode) {
            let to = (m.x.unwrap_or(at.0), m.y.unwrap_or(at.1));
            if m.power.unwrap_or(0.0) > 0.0 {
                out.push(if to.1 == at.1 {
                    (at.0, to.0)
                } else {
                    (at.1, to.1)
                });
            }
            at = to;
        }
        out
    };
    for offset in [0.3, -0.3] {
        for origin in [(0.0, 0.0), (10.0, 20.0)] {
            for axis in ["horizontal", "vertical", "merged", "grayscale"] {
                let label = format!("{axis} offset={offset} origin={origin:?}");
                let vertical = axis == "vertical";
                let free = 94 - if vertical { origin.1 } else { origin.0 } as usize;
                let (w, h) = if vertical { (3, free) } else { (free, 3) };
                let write = |scan_offset_mm: f64| -> RasterGcodeBundle {
                    let options = RasterWriterOptions {
                        scan_offset_mm,
                        origin_offset_mm: origin,
                        ..options(0.0)
                    };
                    if axis == "grayscale" {
                        let levels = FlatGrid::new(w, h, 2);
                        return write_grayscale_raster_flat_with_analysis(
                            &levels, &table, &options, 1, &profile,
                        )
                        .unwrap();
                    }
                    let direction = if vertical { "vertical" } else { "horizontal" };
                    let plan =
                        raster_plan_flat(&FlatGrid::new(w, h, 0), direction, "scanline").unwrap();
                    // 网格高度报少一行时最下两行落到同一个 Y，走同 Y 合并的分支
                    let grid_height = if axis == "merged" { h - 1 } else { h };
                    write_raster_with_analysis(&plan, w, grid_height, &options, 1, &profile)
                        .unwrap()
                };
                let shifted = write(offset);
                let extents = motion_extents(&shifted.gcode).unwrap().unwrap();
                assert!(
                    extents.min_x >= 0.0 && extents.min_y >= 0.0,
                    "{label}: {extents:?}"
                );
                let reach = if vertical {
                    extents.max_y
                } else {
                    extents.max_x
                };
                assert_eq!(reach, 100.0, "{label}");
                assert_eq!(shifted.extents, Some(extents), "{label}：分析与文本要一致");
                let reference = estimate_time_with(&shifted.gcode, &profile);
                assert!(
                    (shifted.time_estimate.estimated_seconds - reference.estimated_seconds).abs()
                        <= 0.1 + 1e-9,
                    "{label}"
                );

                let plain = burns(&write(0.0).gcode);
                let moved = burns(&shifted.gcode);
                assert_eq!(plain.len(), moved.len(), "{label}");
                for (a, b) in plain.iter().zip(&moved) {
                    let against_travel = -offset / 2.0 * (a.1 - a.0).signum();
                    assert!(
                        (b.0 - a.0 - against_travel).abs() < 1e-9
                            && (b.1 - a.1 - against_travel).abs() < 1e-9,
                        "{label}: {a:?} → {b:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn p1_fast_f64_3_and_fast_writers_match_format_reference_byte_for_byte() {
    let cases = [
        0.0_f64,
        -0.0,
        -0.0001,
        -0.00049,
        -0.00051,
        0.0005,
        0.0015,
        0.0025,
        0.1235,
        12.3455,
        999.9999,
        1_000_000.125,
        1e7 + 0.125,
        -123.4567,
        -999.9996,
    ];
    for v in cases {
        let mut buf = Vec::new();
        super::raster::push_f64_3(&mut buf, v);
        let got = String::from_utf8(buf).unwrap();
        let expected = format!("{v:.3}");
        assert_eq!(
            got, expected,
            "push_f64_3 必须与 format!(\"{{v:.3}}\") 逐字节一致 (v={v})"
        );
    }

    // 灰度 flat 写出必须与旧 Vec<Vec<u8>> 写出逐字节 100% 相同
    let w = 64;
    let h = 48;
    let mut flat = Vec::with_capacity(w * h);
    let mut rows = Vec::with_capacity(h);
    for y in 0..h {
        let mut r = Vec::with_capacity(w);
        for x in 0..w {
            let lv = if (x + y * 3) % 7 == 0 {
                0_u8
            } else {
                ((x * 5 + y * 3) % 16) as u8
            };
            r.push(lv);
            flat.push(lv);
        }
        rows.push(r);
    }
    let grid = crate::raster::FlatGrid::from_raw(w, h, flat).unwrap();
    let table: Vec<i32> = (0..16).map(|i| i * 60).collect();
    let opts = RasterWriterOptions {
        pixel_size_mm: 0.125,
        overscan_mm: 1.5,
        work_area_width_mm: 100.0,
        work_area_height_mm: 100.0,
        power: 900,
        feed_rate: 2400,
        laser_mode: "M4",
        snake_scan: true,
        material: Some("basswood".into()),
        safety_note: Some("check".into()),
        power_scale: Some(1000),
        dot_width_mm: 0.04,
        scan_offset_mm: 0.2,
        origin_offset_mm: (3.25, 4.75),
        compact_modal: false,
    };
    let g_rows = write_grayscale_raster(&rows, &table, &opts).unwrap();
    let g_flat = write_grayscale_raster_flat(&grid, &table, &opts).unwrap();
    assert_eq!(g_flat, g_rows);
    let b_rows = write_grayscale_raster_body(&rows, &table, &opts).unwrap();
    let b_flat = write_grayscale_raster_body_flat(&grid, &table, &opts).unwrap();
    assert_eq!(b_flat, b_rows);
}

#[test]
fn p1_direct_ir_analysis_matches_text_reparse_across_modes_and_overscan() {
    let repeat_like_api = |program: &str, passes: u32| -> String {
        if passes <= 1 {
            return program.to_owned();
        }
        let mut out = String::new();
        for pass in 0..passes {
            if pass > 0 {
                out.push_str("M5\nG90\nG0 X0 Y0\n");
            }
            for line in program.lines() {
                if line.trim() == "M2" || (pass > 0 && line.trim().starts_with("G92 ")) {
                    continue;
                }
                out.push_str(line);
                out.push('\n');
            }
        }
        out.push_str("M5\nM2\n");
        out
    };

    let assert_bundle_matches =
        |bundle: &RasterGcodeBundle, passes: u32, profile: &MotionProfile, label: &str| {
            let repeated = repeat_like_api(&bundle.gcode, passes);
            let ref_est = estimate_time_with(&repeated, profile);
            let ref_hull = burn_hull(&bundle.gcode);
            let ref_ext = motion_extents(&bundle.gcode).unwrap();
            let ref_lines = bundle
                .gcode
                .lines()
                .filter(|l| !l.trim().is_empty())
                .count();

            assert_eq!(
                bundle.gcode_lines, ref_lines,
                "{label}: gcode_lines mismatch"
            );
            assert!(
                (bundle.time_estimate.estimated_seconds - ref_est.estimated_seconds).abs()
                    <= 0.1 + 1e-9,
                "{label}: estimated_seconds got={} ref={}",
                bundle.time_estimate.estimated_seconds,
                ref_est.estimated_seconds
            );
            assert!(
                (bundle.time_estimate.laser_seconds - ref_est.laser_seconds).abs() <= 0.1 + 1e-9,
                "{label}: laser_seconds got={} ref={}",
                bundle.time_estimate.laser_seconds,
                ref_est.laser_seconds
            );
            assert!(
                (bundle.time_estimate.non_laser_seconds - ref_est.non_laser_seconds).abs()
                    <= 0.1 + 1e-9,
                "{label}: non_laser_seconds got={} ref={}",
                bundle.time_estimate.non_laser_seconds,
                ref_est.non_laser_seconds
            );
            assert!(
                (bundle.time_estimate.laser_distance_mm - ref_est.laser_distance_mm).abs() <= 0.01,
                "{label}: laser_distance_mm got={} ref={}",
                bundle.time_estimate.laser_distance_mm,
                ref_est.laser_distance_mm
            );
            assert!(
                (bundle.time_estimate.non_laser_distance_mm - ref_est.non_laser_distance_mm).abs()
                    <= 0.01,
                "{label}: non_laser_distance_mm got={} ref={}",
                bundle.time_estimate.non_laser_distance_mm,
                ref_est.non_laser_distance_mm
            );
            match (&bundle.burn_hull, &ref_hull) {
                (None, None) => {}
                (Some(a), Some(b)) => {
                    assert_eq!(a.len(), b.len(), "{label}: hull len mismatch");
                    for (pa, pb) in a.iter().zip(b.iter()) {
                        assert!(
                            (pa.0 - pb.0).abs() <= 1e-6 && (pa.1 - pb.1).abs() <= 1e-6,
                            "{label}: hull vertex mismatch got={pa:?} ref={pb:?}"
                        );
                    }
                }
                (a, b) => panic!("{label}: hull presence mismatch got={a:?} ref={b:?}"),
            }
            match (bundle.extents, ref_ext) {
                (None, None) => {}
                (Some(a), Some(b)) => {
                    assert!((a.min_x - b.min_x).abs() <= 1e-6, "{label}: min_x");
                    assert!((a.max_x - b.max_x).abs() <= 1e-6, "{label}: max_x");
                    assert!((a.min_y - b.min_y).abs() <= 1e-6, "{label}: min_y");
                    assert!((a.max_y - b.max_y).abs() <= 1e-6, "{label}: max_y");
                }
                (a, b) => panic!("{label}: extents mismatch got={a:?} ref={b:?}"),
            }
        };

    let profile = MotionProfile {
        rapid_mm_per_min: 3000.0,
        accel_x_mm_s2: 500.0,
        accel_y_mm_s2: 400.0,
        max_rate_x_mm_per_min: Some(4000.0),
        max_rate_y_mm_per_min: Some(3000.0),
        junction_deviation_mm: 0.01,
    };

    // 构造 80×50 非对称噪声图案
    let (w, h) = (80, 50);
    let mut bin_data = vec![255_u8; w * h];
    let mut gray_data = vec![0_u8; w * h];
    for y in 4..46 {
        for x in 5..72 {
            if ((x * 17 + y * 31) ^ (x * y)) % 5 < 2 {
                bin_data[y * w + x] = 0;
                gray_data[y * w + x] = ((x + y) % 15 + 1) as u8;
            }
        }
    }
    let bin_grid = crate::raster::FlatGrid::from_raw(w, h, bin_data).unwrap();
    let gray_grid = crate::raster::FlatGrid::from_raw(w, h, gray_data).unwrap();
    let plan_h = crate::raster::raster_plan_flat(&bin_grid, "horizontal", "scanline").unwrap();
    let plan_v = crate::raster::raster_plan_flat(&bin_grid, "vertical", "scanline").unwrap();

    let base_opts = RasterWriterOptions {
        pixel_size_mm: 0.25,
        overscan_mm: 2.0,
        work_area_width_mm: 100.0,
        work_area_height_mm: 100.0,
        power: 500,
        feed_rate: 1800,
        laser_mode: "M4",
        snake_scan: true,
        material: Some("basswood".into()),
        safety_note: Some("line1\n; line2".into()),
        power_scale: Some(1000),
        dot_width_mm: 0.05,
        scan_offset_mm: 0.1,
        origin_offset_mm: (2.5, 1.5),
        compact_modal: false,
    };

    // 1. 标准水平蛇形 + 多行 safety_note
    let b1 = write_raster_with_analysis(&plan_h, w, h, &base_opts, 1, &profile).unwrap();
    assert_bundle_matches(&b1, 1, &profile, "binary-h-overscan2-p1");

    // 2. overscan_mm = 0（加速/减速段伸入出光工作区）+ 2 遍雕刻
    let opts_zero_os = RasterWriterOptions {
        overscan_mm: 0.0,
        scan_offset_mm: 0.0,
        origin_offset_mm: (0.0, 0.0),
        feed_rate: 3000,
        ..base_opts.clone()
    };
    let b2 = write_raster_with_analysis(&plan_h, w, h, &opts_zero_os, 2, &profile).unwrap();
    assert_bundle_matches(&b2, 2, &profile, "binary-h-overscan0-p2");

    // 3. 垂直轴 + 非整数步长 0.083333
    let opts_v = RasterWriterOptions {
        pixel_size_mm: 1.0 / 12.0,
        overscan_mm: 0.5,
        dot_width_mm: 0.0,
        scan_offset_mm: 0.0,
        origin_offset_mm: (1.111, 2.222),
        ..base_opts.clone()
    };
    let b3 = write_raster_with_analysis(&plan_v, w, h, &opts_v, 1, &profile).unwrap();
    assert_bundle_matches(&b3, 1, &profile, "binary-v-noninteger-p1");

    // 4. power == 0 边界：必须无出光凸包且 laser_seconds == 0
    let opts_zero_power = RasterWriterOptions {
        power: 0,
        ..opts_zero_os.clone()
    };
    let b4 = write_raster_with_analysis(&plan_h, w, h, &opts_zero_power, 1, &profile).unwrap();
    assert_eq!(b4.burn_hull, None);
    assert_eq!(b4.time_estimate.laser_seconds, 0.0);
    assert_eq!(b4.time_estimate.laser_distance_mm, 0.0);
    assert_bundle_matches(&b4, 1, &profile, "binary-zero-power");

    // 5. 灰度变功率：overscan = 0 + 2 遍 & overscan = 2 + 1 遍
    let power_table: Vec<i32> = (0..16).map(|i| i * 30).collect();
    let g1 = write_grayscale_raster_flat_with_analysis(
        &gray_grid,
        &power_table,
        &base_opts,
        1,
        &profile,
    )
    .unwrap();
    assert_bundle_matches(&g1, 1, &profile, "grayscale-overscan2-p1");

    let g2 = write_grayscale_raster_flat_with_analysis(
        &gray_grid,
        &power_table,
        &opts_zero_os,
        2,
        &profile,
    )
    .unwrap();
    assert_bundle_matches(&g2, 2, &profile, "grayscale-overscan0-p2");

    // 6. 审查回归：scan_end 被 work_area 截断触发 180° 折返时，extents 与工时必须精确反映真实出界坐标与折返停顿
    let full_row = crate::raster::FlatGrid::new(100, 2, 0);
    let plan_clamp = crate::raster::raster_plan_flat(&full_row, "horizontal", "scanline").unwrap();
    let opts_clamp = RasterWriterOptions {
        pixel_size_mm: 1.0,
        overscan_mm: 3.0,
        work_area_width_mm: 100.0,
        work_area_height_mm: 100.0,
        power: 500,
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
    let b_clamp =
        write_raster_with_analysis(&plan_clamp, 100, 2, &opts_clamp, 1, &profile).unwrap();
    assert!((b_clamp.extents.unwrap().max_x - 103.0).abs() < 1e-6);
    assert_bundle_matches(&b_clamp, 1, &profile, "binary-clamped-reversal");

    // 7. 审查回归：dot_width 接近 pixel_size 使 3 位小数舍入后起终点重合时，burn_hull 必须为 None；
    //    以及 .xxx5 半偶数坐标（dot_width = 0.025 -> trim = 0.0125）必须与文本解析完全一致
    let single_dot = crate::raster::FlatGrid::new(1, 1, 0);
    let plan_dot = crate::raster::raster_plan_flat(&single_dot, "horizontal", "scanline").unwrap();
    let opts_zero_len = RasterWriterOptions {
        pixel_size_mm: 0.05,
        dot_width_mm: 0.0496,
        overscan_mm: 1.0,
        ..opts_clamp.clone()
    };
    let b_zero_len =
        write_raster_with_analysis(&plan_dot, 1, 1, &opts_zero_len, 1, &profile).unwrap();
    assert_eq!(b_zero_len.burn_hull, None);
    assert_bundle_matches(&b_zero_len, 1, &profile, "binary-zero-len-run");

    let opts_half_even = RasterWriterOptions {
        pixel_size_mm: 0.125,
        dot_width_mm: 0.025,
        overscan_mm: 0.5,
        ..opts_clamp
    };
    let b_half = write_raster_with_analysis(&plan_dot, 1, 1, &opts_half_even, 1, &profile).unwrap();
    assert_bundle_matches(&b_half, 1, &profile, "binary-ties-to-even");
}

#[test]
fn p1_burn_hull_arc_detection_handles_lowercase_full_circle_and_comments() {
    // 小写 i/j 整圆必须返回 None（退回外接矩形走边框）
    let lowercase_circle = "G21 G90 M4 F1000\nG0 X10 Y10\nG2 X10 Y10 i5 j0 S500\nM5\n";
    assert_eq!(burn_hull(lowercase_circle), None);

    // 零位移圆弧带含 I/J/R 的注释或零半径 I0 J0，不得误杀正常直线凸包
    let commented_degenerate = "G21 G90 M4 F1000\n\
                                G0 X0 Y0\n\
                                G1 X10 Y0 S500\n\
                                G1 X10 Y10 S500\n\
                                G1 X0 Y10 S500\n\
                                G2 X0 Y10 ; INCH RETURN\n\
                                G2 X0 Y10 I0 J0\n\
                                M5\n";
    let hull = burn_hull(commented_degenerate).expect("注释与零半径退化圆弧不应触发 None");
    assert_eq!(hull.len(), 4);
}

#[test]
fn p1_zero_alloc_parser_handles_signs_exponents_leading_dot_and_comments() {
    let gcode = "G21 G90 M4 S500 F1200\n\
                 G0 X+1.5 Y-.25 ; trailing comment X999\n\
                 (inline X-500) G1 X.5 Y1e1 S250\n\
                 G1 X12.3456789012345 Y-2.5e-1\n\
                 M5\n";
    let moves = parse_moves(gcode);
    assert_eq!(moves.len(), 3);
    assert!((moves[0].x.unwrap() - 1.5).abs() < 1e-12);
    assert!((moves[0].y.unwrap() + 0.25).abs() < 1e-12);
    assert!((moves[1].x.unwrap() - 0.5).abs() < 1e-12);
    // 与固件同口径：数字里没有科学计数法，`Y1e1` 是 Y1 加一个 E1 词，`Y-2.5e-1` 是 Y-2.5 加 E-1
    assert!((moves[1].y.unwrap() - 1.0).abs() < 1e-12);
    assert!((moves[2].x.unwrap() - 12.345_678_901_234_5).abs() < 1e-12);
    assert!((moves[2].y.unwrap() + 2.5).abs() < 1e-12);

    let ext = motion_extents(gcode).unwrap().unwrap();
    assert!((ext.min_x - 0.0).abs() < 1e-9);
    assert!((ext.max_x - 12.345_678_901_234_5).abs() < 1e-9);
    assert!((ext.min_y + 2.5).abs() < 1e-9);
    assert!((ext.max_y - 1.0).abs() < 1e-9);
}

#[test]
fn p1_parallel_preview_outline_rgba_renders_clean_background_and_dark_stroke() {
    // 触发 rayon 并行路径（w * h = 320 * 240 = 76800 >= 65536）
    let square = vec![vec![
        (10.0, 10.0),
        (90.0, 10.0),
        (90.0, 90.0),
        (10.0, 90.0),
        (10.0, 10.0),
    ]];
    let img = preview_outline_rgba(&square, 320, 240, 100.0, 100.0).unwrap();
    assert_eq!(img.dimensions(), (320, 240));
    // 远离开路径的角落必须是纯透明背景
    assert_eq!(img.get_pixel(0, 0).0[3], 0);
    assert_eq!(img.get_pixel(160, 120).0[3], 0);
    // 路径覆盖区应存在明显深色不透明像素
    let opaque_count = img.pixels().filter(|p| p.0[3] >= 200).count();
    assert!(opaque_count > 500, "并行轮廓预览应渲染出完整轮廓线条");
}

#[test]
fn option_a_single_axis_full_circle_arc_detected_by_hull_and_motion_segments() {
    // 仅带单轴 I 或单轴 J 的合法 GRBL/FluidNC 整圆：burn_hull 必须安全返回 None，
    // 且 motion_segments / estimate_time 必须计入整圆周长 2*PI*r
    let single_i = "G21 G90 M4 F1000\n\
                    G0 X0 Y0\n\
                    G1 X10 Y0 S500\n\
                    G1 X10 Y10 S500\n\
                    G1 X0 Y10 S500\n\
                    G2 X0 Y10 I20 S500\n\
                    M5\n";
    assert_eq!(burn_hull(single_i), None);
    let segs_i = super::parse::motion_segments(single_i, 3000.0);
    let arc_i = segs_i.last().expect("arc segment");
    let expected_i = std::f64::consts::TAU * 20.0;
    assert!(
        (arc_i.length - expected_i).abs() < 1e-6,
        "单轴 I 整圆弧长应为 {expected_i}，实际 {}",
        arc_i.length
    );

    let single_j = "G21 G90 M4 F1000\nG0 X5 Y5\nG3 X5 Y5 J-15 S500\nM5\n";
    assert_eq!(burn_hull(single_j), None);
    let segs_j = super::parse::motion_segments(single_j, 3000.0);
    let arc_j = segs_j.last().expect("arc segment");
    let expected_j = std::f64::consts::TAU * 15.0;
    assert!(
        (arc_j.length - expected_j).abs() < 1e-6,
        "单轴 J 整圆弧长应为 {expected_j}，实际 {}",
        arc_j.length
    );
}

#[test]
fn option_a_layered_compact_and_direct_ir_vector_outline_match_text_reference() {
    use crate::vector_plan::{PlanOptions, Unit, plan};
    use laser_contracts::AirAssistCommand;

    let profile = MotionProfile::default();
    let square = vec![
        (5.0, 5.0),
        (25.0, 5.0),
        (25.0, 25.0),
        (5.0, 25.0),
        (5.0, 5.0),
    ];
    let diag = vec![(8.0, 8.0), (22.0, 22.0)];
    let planned = plan(
        vec![Unit::Closed(square.clone()), Unit::Open(diag.clone())],
        (0.0, 0.0),
        &PlanOptions::default(),
    )
    .unwrap();
    let wopts = WriterOptions {
        width_mm: 40.0,
        height_mm: 40.0,
        power: 650,
        feed_rate: 1800,
        auto_close: false,
        laser_mode: "M4",
        power_scale: None,
    };

    // 1. write_steps_with_analysis（1 pass & 2 passes）
    for passes in [1u32, 2u32] {
        let bundle = write_steps_with_analysis(&planned.steps, &wopts, passes, &profile).unwrap();
        let legacy = write_steps(&planned.steps, &wopts).unwrap();
        assert_eq!(
            bundle.gcode, legacy,
            "write_steps_with_analysis 必须逐字节一致"
        );
        assert_eq!(
            bundle.gcode_lines,
            legacy.lines().filter(|l| !l.trim().is_empty()).count()
        );
        if passes == 1 {
            let ref_est = estimate_time_with(&legacy, &profile);
            assert!(
                (bundle.time_estimate.estimated_seconds - ref_est.estimated_seconds).abs() <= 0.1,
                "steps est {} vs {}",
                bundle.time_estimate.estimated_seconds,
                ref_est.estimated_seconds
            );
            assert_eq!(bundle.burn_hull, burn_hull(&legacy));
        }
    }

    // 2. write_outline_with_analysis
    let outline_opts = WriterOptions {
        auto_close: true,
        ..wopts
    };
    let outline_paths = vec![square.clone(), diag];
    let ob = write_outline_with_analysis(&outline_paths, &outline_opts, 1, &profile).unwrap();
    let o_legacy = write_outline(&outline_paths, &outline_opts).unwrap();
    assert_eq!(ob.gcode, o_legacy);
    let o_est = estimate_time_with(&o_legacy, &profile);
    assert!((ob.time_estimate.estimated_seconds - o_est.estimated_seconds).abs() <= 0.1);
    assert_eq!(ob.burn_hull, burn_hull(&o_legacy));

    // 3. write_layered_job_compact vs write_layered_job（含 Step::Coast 末尾、passes > 1 与 M7/M8）
    let coast_steps = vec![
        Step::Travel((2.0, 2.0)),
        Step::Burn((12.0, 2.0)),
        Step::Coast((14.0, 2.0)),
    ];
    let body_a =
        write_steps_body_with_analysis(&planned.steps, &wopts, 2, false, (0.0, 0.0), &profile)
            .unwrap();
    let body_b =
        write_steps_body_with_analysis(&coast_steps, &wopts, 1, false, body_a.last_xy, &profile)
            .unwrap();
    assert!(body_a.ends_with_s0);
    assert!(
        !body_b.ends_with_s0,
        "Step::Coast 末尾为 G1 ... S0 而非独立 S0 行"
    );

    let body_a_text = String::from_utf8(body_a.body_bytes.clone()).unwrap();
    let body_b_text = String::from_utf8(body_b.body_bytes.clone()).unwrap();
    let legacy_layers = vec![
        LayerBody {
            kind: LayerKind::Engrave,
            power: 650,
            feed_rate: 1800,
            passes: 2,
            laser_mode: "M4",
            air: Some(AirAssistCommand::M8),
            body: body_a_text.lines().map(str::to_owned).collect(),
        },
        LayerBody {
            kind: LayerKind::Cut,
            power: 900,
            feed_rate: 500,
            passes: 1,
            laser_mode: "M4",
            air: Some(AirAssistCommand::M7),
            body: body_b_text.lines().map(str::to_owned).collect(),
        },
    ];
    let compact_layers = vec![
        CompactLayerBody::untrusted(
            LayerKind::Engrave,
            650,
            1800,
            2,
            "M4",
            Some(AirAssistCommand::M8),
            body_a.body_bytes,
        )
        .trusted_from_writer(body_a.code_lines, body_a.ends_with_s0),
        CompactLayerBody::untrusted(
            LayerKind::Cut,
            900,
            500,
            1,
            "M4",
            Some(AirAssistCommand::M7),
            body_b.body_bytes,
        )
        .trusted_from_writer(body_b.code_lines, body_b.ends_with_s0),
    ];
    let (legacy_gc, legacy_meta) = write_layered_job(&legacy_layers, Some(1000)).unwrap();
    let (compact_gc, compact_meta, compact_lines) =
        write_layered_job_compact(&compact_layers, Some(1000)).unwrap();
    assert_eq!(
        compact_gc, legacy_gc,
        "CompactLayerBody 输出必须与旧版逐字节一致"
    );
    assert_eq!(compact_meta, legacy_meta);
    assert_eq!(
        compact_lines,
        legacy_gc.lines().filter(|l| !l.trim().is_empty()).count()
    );
}

#[test]
fn option_a_uploaded_gcode_single_pass_and_firmware_word_lexer_match_reference() {
    let gcode = "$30=1000\n\
                 G21 G90 M4 F1500\n\
                 G0 X5 Y5\n\
                 G4 S1.5\n\
                 G4 P0.5\n\
                 G1 X25 Y5 S500\n\
                 G2 X25 Y25 I0 J10 S500\n\
                 G91\n\
                 G1 X-10 Y0 S400\n\
                 G90\n\
                 G92 X0 Y0\n\
                 G1 X10 Y10 S300\n\
                 M5\n";
    let profile = MotionProfile::default();
    let single = analyze_uploaded_gcode_toolpath(gcode, &profile);
    let ref_tp = preview_toolpath(gcode);
    let ref_est = estimate_time_with(gcode, &profile);
    let ref_lines = gcode.lines().filter(|l| !l.trim().is_empty()).count();

    assert_eq!(single.non_empty_lines, ref_lines);
    assert_eq!(single.toolpath.paths, ref_tp.paths);
    assert_eq!(single.toolpath.bounds, ref_tp.bounds);
    assert_eq!(single.toolpath.arcs_simplified, ref_tp.arcs_simplified);
    assert_eq!(
        single.time_estimate.estimated_seconds,
        ref_est.estimated_seconds
    );
    assert_eq!(
        single.time_estimate.laser_distance_mm,
        ref_est.laser_distance_mm
    );

    // 验证固件级零分配词法器与 FluidNC 首个 ')' 非嵌套注释、括号内 ';'、超 64 位前导零与超长小数防绕过语义
    let collect_fw = |line: &str| {
        let mut out = Vec::new();
        for_each_firmware_word(line, |l, v| out.push((l as char, v)));
        out
    };
    assert_eq!(
        collect_fw("m (note ; ok) 3 F 3 0 0 0 ; M8"),
        vec![('M', 3.0), ('F', 3000.0)],
        "括号内的分号不得截断后续 M3/F 指令"
    );
    assert_eq!(
        collect_fw("(a (b) M3 S1000 F9000 G1 X10"),
        vec![
            ('M', 3.0),
            ('S', 1000.0),
            ('F', 9000.0),
            ('G', 1.0),
            ('X', 10.0)
        ],
        "必须对齐 FluidNC 首个 ')' 即结束括号注释（不嵌套），防止绕过 M3/M8 门禁"
    );
    let long_m8 = format!("M{}8", "0".repeat(80));
    assert_eq!(collect_fw(&long_m8), vec![('M', 8.0)]);
    let long_m3_f = format!(
        "M{}3 S1000 F{}9000.{}5",
        "0".repeat(70),
        "0".repeat(70),
        "0".repeat(70)
    );
    assert_eq!(
        collect_fw(&long_m3_f),
        vec![('M', 3.0), ('S', 1000.0), ('F', 9000.0)]
    );
    assert!(
        collect_fw("  \u{3000}$110=3000 M8").is_empty(),
        "$ 系统设置行（含前导空白）必须被忽略"
    );

    // 兄弟 for_each_word 也须遵循括号内 ';' 不截断与首个 ')' 结束
    let mut w = Vec::new();
    for_each_word("(note ; ok) (a (b) G1 X10 Y20 ; X999", |l, v| {
        w.push((l as char, v));
    });
    assert_eq!(w, vec![('G', 1.0), ('X', 10.0), ('Y', 20.0)]);
}

#[test]
fn option_a_layered_collinear_and_large_hull_layers_preserve_exact_combined_hull() {
    use laser_contracts::AirAssistCommand;

    let profile = MotionProfile::default();
    let wopts = WriterOptions {
        width_mm: 120.0,
        height_mm: 40.0,
        power: 600,
        feed_rate: 1500,
        auto_close: false,
        laser_mode: "M4",
        power_scale: None,
    };

    // 1. 单条直线切割层（共线，<3 点）+ 小方框雕刻层：合并凸包必须覆盖整条 100 mm 直线
    let line_steps = vec![Step::Travel((0.0, 0.0)), Step::Burn((100.0, 0.0))];
    let box_steps = vec![
        Step::Travel((10.0, 10.0)),
        Step::Burn((20.0, 10.0)),
        Step::Burn((20.0, 20.0)),
        Step::Burn((10.0, 20.0)),
        Step::Burn((10.0, 10.0)),
    ];
    let b_line =
        write_steps_body_with_analysis(&line_steps, &wopts, 1, false, (0.0, 0.0), &profile)
            .unwrap();
    let b_box =
        write_steps_body_with_analysis(&box_steps, &wopts, 1, false, b_line.last_xy, &profile)
            .unwrap();
    assert_eq!(
        b_line.burn_hull_points.len(),
        2,
        "共线单层必须无损保留首尾两个端点"
    );

    let mut combined_pts = b_line.burn_hull_points.clone();
    combined_pts.extend_from_slice(&b_box.burn_hull_points);
    let combined_hull = convex_hull(combined_pts).expect("直线+方框合并凸包非空");

    let (layered_gc, _, _) = write_layered_job_compact(
        &[
            CompactLayerBody::untrusted(
                LayerKind::Cut,
                600,
                1500,
                1,
                "M4",
                Some(AirAssistCommand::M8),
                b_line.body_bytes,
            )
            .trusted_from_writer(b_line.code_lines, b_line.ends_with_s0),
            CompactLayerBody::untrusted(
                LayerKind::Engrave,
                600,
                1500,
                1,
                "M4",
                None,
                b_box.body_bytes.clone(),
            )
            .trusted_from_writer(b_box.code_lines, b_box.ends_with_s0),
        ],
        Some(1000),
    )
    .unwrap();
    let ref_hull = burn_hull(&layered_gc).expect("物理 G-code 凸包非空");
    assert_eq!(
        combined_hull, ref_hull,
        "合并共线层后的直连凸包必须与物理 G-code burn_hull 完全一致"
    );
    let max_x = combined_hull
        .iter()
        .map(|p| p.0)
        .fold(f64::NEG_INFINITY, f64::max);
    assert!(
        (max_x - 100.0).abs() < 1e-6,
        "合并凸包不得丢弃 100mm 直线层，实际 max_x={max_x}"
    );

    // 2. 300 顶点圆弧近似层（> MAX_FRAMING_OUTLINE_POINTS=256）+ 内层小方框：
    //    单层不得因超 256 提前返回空而整层消失，合并后必须与物理 G-code burn_hull 完全一致
    let mut circle_steps = Vec::with_capacity(302);
    for k in 0..=300 {
        let a = f64::from(k) * std::f64::consts::TAU / 300.0;
        let pt = (50.0 + 40.0 * a.cos(), 50.0 + 40.0 * a.sin());
        if k == 0 {
            circle_steps.push(Step::Travel(pt));
        } else {
            circle_steps.push(Step::Burn(pt));
        }
    }
    let b_circle = write_steps_body_with_analysis(
        &circle_steps,
        &WriterOptions {
            width_mm: 100.0,
            height_mm: 100.0,
            ..wopts
        },
        1,
        false,
        (0.0, 0.0),
        &profile,
    )
    .unwrap();
    assert!(
        b_circle.burn_hull_points.len() > MAX_FRAMING_OUTLINE_POINTS,
        "单层极值提取不得提前截断或丢弃超 256 顶点的凸包"
    );
    let mut c2 = b_circle.burn_hull_points.clone();
    c2.extend_from_slice(&b_box.burn_hull_points);
    let combined_circle = convex_hull(c2);
    let (circle_gc, _, _) = write_layered_job_compact(
        &[
            CompactLayerBody::untrusted(
                LayerKind::Cut,
                600,
                1500,
                1,
                "M4",
                None,
                b_circle.body_bytes,
            )
            .trusted_from_writer(b_circle.code_lines, b_circle.ends_with_s0),
            CompactLayerBody::untrusted(
                LayerKind::Engrave,
                600,
                1500,
                1,
                "M4",
                None,
                b_box.body_bytes.clone(),
            )
            .trusted_from_writer(b_box.code_lines, b_box.ends_with_s0),
        ],
        Some(1000),
    )
    .unwrap();
    assert_eq!(
        combined_circle,
        burn_hull(&circle_gc),
        "超 256 顶点图层合并后的最终凸包/退回结果必须与 burn_hull 完全一致"
    );
}

#[test]
fn compact_modal_v2_roundtrips_extents_time_hull_moves_and_shrinks_payload() {
    use crate::raster::{FlatGrid, grayscale_power_table, raster_plan_flat};
    let (w, h) = (80usize, 40usize);
    let mut bmp = FlatGrid::new(w, h, 255);
    let mut levels = FlatGrid::new(w, h, 0);
    for y in 4..h - 4 {
        for x in 4..w - 4 {
            if (x + y) % 3 == 0 || (x % 5 == 0 && y % 2 == 0) {
                bmp.data[y * w + x] = 0;
            }
            levels.data[y * w + x] = ((x * 3 + y * 5) % 8) as u8;
        }
    }
    let plan = raster_plan_flat(&bmp, "horizontal", "scanline").unwrap();
    let profile = MotionProfile::default();
    let base_opts = RasterWriterOptions {
        pixel_size_mm: 0.1,
        overscan_mm: 1.5,
        work_area_width_mm: 100.0,
        work_area_height_mm: 100.0,
        power: 650,
        feed_rate: 2400,
        laser_mode: "M4",
        snake_scan: true,
        material: Some("椴木".into()),
        safety_note: None,
        power_scale: Some(1000),
        dot_width_mm: 0.02,
        scan_offset_mm: 0.1,
        origin_offset_mm: (1.0, 2.0),
        compact_modal: false,
    };
    let compact_opts = RasterWriterOptions {
        compact_modal: true,
        ..base_opts.clone()
    };

    // 1. 二值光栅标准模式 vs 紧缩模态 v2
    let std_bin = write_raster_with_analysis(&plan, w, h, &base_opts, 1, &profile).unwrap();
    let cmp_bin = write_raster_with_analysis(&plan, w, h, &compact_opts, 1, &profile).unwrap();
    assert!(
        cmp_bin.gcode.len() < std_bin.gcode.len() * 80 / 100,
        "紧缩模态 v2 体积应显著小于标准输出: {} vs {}",
        cmp_bin.gcode.len(),
        std_bin.gcode.len()
    );
    assert!(cmp_bin.gcode.contains("; Format: compact-modal-v2"));
    assert!(!std_bin.gcode.contains("compact-modal-v2"));
    assert!(
        cmp_bin
            .gcode
            .lines()
            .filter(|l| !l.trim_start().starts_with(';'))
            .all(|l| l.is_ascii() && l.len() <= 254),
        "紧缩模态每条可执行指令行必须满足 ASCII 且 <= 254 字节"
    );
    assert_eq!(
        motion_extents(&cmp_bin.gcode).unwrap(),
        motion_extents(&std_bin.gcode).unwrap(),
        "紧缩模态运动范围必须与标准输出完全一致"
    );
    assert_eq!(
        burn_hull(&cmp_bin.gcode),
        burn_hull(&std_bin.gcode),
        "紧缩模态出光凸包必须与标准输出完全一致"
    );
    assert_eq!(
        estimate_time_with(&cmp_bin.gcode, &profile),
        estimate_time_with(&std_bin.gcode, &profile),
        "紧缩模态工时估算必须与标准输出完全一致"
    );
    assert_eq!(
        parse_moves(&cmp_bin.gcode),
        parse_moves(&std_bin.gcode),
        "parse_moves 对紧缩模态与标准输出必须产出完全一致的运动序列"
    );
    let cmp_twin = encode_twin_bundle_from_gcode(&cmp_bin.gcode, 1000.0, &[]);
    assert_eq!(&cmp_twin[0..4], MTPB_MAGIC);

    // 2. 灰度光栅标准模式 vs 紧缩模态 v2
    let table = grayscale_power_table(8, 100, 650);
    let std_gray =
        write_grayscale_raster_flat_with_analysis(&levels, &table, &base_opts, 1, &profile)
            .unwrap();
    let cmp_gray =
        write_grayscale_raster_flat_with_analysis(&levels, &table, &compact_opts, 1, &profile)
            .unwrap();
    assert!(cmp_gray.gcode.len() < std_gray.gcode.len() * 80 / 100);
    assert_eq!(
        motion_extents(&cmp_gray.gcode).unwrap(),
        motion_extents(&std_gray.gcode).unwrap()
    );
    assert_eq!(burn_hull(&cmp_gray.gcode), burn_hull(&std_gray.gcode));
    assert_eq!(
        estimate_time_with(&cmp_gray.gcode, &profile),
        estimate_time_with(&std_gray.gcode, &profile)
    );
    assert_eq!(parse_moves(&cmp_gray.gcode), parse_moves(&std_gray.gcode));
}

#[test]
fn deferred_raster_gcode_matches_sync_output_byte_for_byte_and_honors_cancel() {
    use crate::raster::{FlatGrid, grayscale_power_table, raster_plan_flat};
    use std::sync::atomic::AtomicBool;

    let repeat_ref = |program: &str, passes: u32| -> String {
        if passes <= 1 {
            return program.to_owned();
        }
        let mut out = String::new();
        for pass in 0..passes {
            if pass > 0 {
                out.push_str("M5\nG90\nG0 X0 Y0\n");
            }
            for line in program.lines() {
                if line.trim() == "M2" || (pass > 0 && line.trim().starts_with("G92 ")) {
                    continue;
                }
                out.push_str(line);
                out.push('\n');
            }
        }
        out.push_str("M5\nM2\n");
        out
    };

    let (w, h) = (32usize, 20usize);
    let mut bmp = FlatGrid::new(w, h, 255);
    let mut levels = FlatGrid::new(w, h, 0);
    for y in 2..h - 2 {
        for x in 2..w - 2 {
            if (x * 7 + y * 11) % 3 == 0 {
                bmp.data[y * w + x] = 0;
            }
            levels.data[y * w + x] = ((x + y) % 6) as u8;
        }
    }
    let plan = raster_plan_flat(&bmp, "horizontal", "scanline").unwrap();
    let table = grayscale_power_table(6, 80, 500);
    let profile = MotionProfile::default();
    let no_cancel = AtomicBool::new(false);
    let cancelled = AtomicBool::new(true);

    for compact_modal in [false, true] {
        let opts = RasterWriterOptions {
            pixel_size_mm: 0.1,
            overscan_mm: 1.0,
            work_area_width_mm: 100.0,
            work_area_height_mm: 100.0,
            power: 500,
            feed_rate: 1800,
            laser_mode: "M4",
            snake_scan: true,
            material: Some("椴木".into()),
            safety_note: None,
            power_scale: Some(1000),
            dot_width_mm: 0.0,
            scan_offset_mm: 0.0,
            origin_offset_mm: (0.0, 0.0),
            compact_modal,
        };
        for passes in [1_u32, 2, 3] {
            let sync_bin =
                write_raster_with_analysis(&plan, w, h, &opts, passes, &profile).unwrap();
            let def_bin = prepare_raster_deferred(&plan, w, h, &opts, passes, &profile).unwrap();
            assert_eq!(def_bin.time_estimate, sync_bin.time_estimate);
            assert_eq!(def_bin.burn_hull, sync_bin.burn_hull);
            assert_eq!(def_bin.extents, sync_bin.extents);
            assert_eq!(def_bin.twin_bundle, sync_bin.twin_bundle);
            let mat_bin =
                String::from_utf8(def_bin.materialize_gcode_bytes(&no_cancel).unwrap()).unwrap();
            let expected_bin = repeat_ref(&sync_bin.gcode, passes);
            assert_eq!(
                mat_bin, expected_bin,
                "二值延迟物化必须与同步路径逐字节一致 (passes={passes}, compact={compact_modal})"
            );
            assert_eq!(
                def_bin.total_lines,
                expected_bin
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .count()
            );
            assert!(def_bin.materialize_gcode_bytes(&cancelled).is_none());

            let sync_gray =
                write_grayscale_raster_flat_with_analysis(&levels, &table, &opts, passes, &profile)
                    .unwrap();
            let def_gray =
                prepare_grayscale_raster_deferred(&levels, &table, &opts, passes, &profile)
                    .unwrap();
            assert_eq!(def_gray.time_estimate, sync_gray.time_estimate);
            assert_eq!(def_gray.burn_hull, sync_gray.burn_hull);
            assert_eq!(def_gray.twin_bundle, sync_gray.twin_bundle);
            let mat_gray =
                String::from_utf8(def_gray.materialize_gcode_bytes(&no_cancel).unwrap()).unwrap();
            let expected_gray = repeat_ref(&sync_gray.gcode, passes);
            assert_eq!(
                mat_gray, expected_gray,
                "灰度延迟物化必须与同步路径逐字节一致 (passes={passes}, compact={compact_modal})"
            );
            assert_eq!(
                def_gray.total_lines,
                expected_gray
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .count()
            );
            assert!(def_gray.materialize_gcode_bytes(&cancelled).is_none());
        }
    }
}

#[test]
fn omitted_xy_full_circle_g18_k_arc_comment_dollar_and_g20_g92_reset_consistency() {
    use super::framing::burn_hull;
    use super::twin_bundle::encode_twin_bundle_from_gcode;

    // 1) G17 省略 X/Y 的整圆（起点 (20,20)，圆心偏移 I10 -> 圆心 (30,20)，范围 X:[20,40] Y:[10,30]）
    let full_circle = "G21 G90 G17 M3 S800 F600\nG0 X20 Y20\nG2 I10\nM5\n";
    let ext = motion_extents(full_circle)
        .expect("G17 省略 X/Y 的 I/J 整圆应能精确计算包络")
        .expect("non-empty extents");
    assert!((ext.min_x - 0.0).abs() < 1e-6);
    assert!((ext.max_x - 40.0).abs() < 1e-6);
    let circle_only = "G92 X20 Y20\nG17 G2 I10 F600\n";
    let ext_only = motion_extents(circle_only).unwrap().unwrap();
    assert!((ext_only.min_x - 0.0).abs() < 1e-6);
    assert!((ext_only.max_x - 20.0).abs() < 1e-6);
    assert!((ext_only.min_y - -10.0).abs() < 1e-6);
    assert!((ext_only.max_y - 10.0).abs() < 1e-6);
    assert!(
        burn_hull(full_circle).is_none(),
        "出光圆弧在 burn_hull 中必须返回 None 退回安全矩形包络"
    );

    // 2) G18 / G19 仅带 K 偏移的整圆：motion_extents 必须拒绝，burn_hull 返回 None
    let g18_k_only = "G21 G90 G18 M3 S800 F600\nG2 K10\nM5\n";
    let g18_err = motion_extents(g18_k_only).unwrap_err();
    assert!(g18_err.contains("G18"), "{g18_err}");
    assert!(burn_hull(g18_k_only).is_none());

    // 3) 带前导括号注释（含分号）、多斜杠、GRBL 浮点设置号混淆及 [ESP...] 系统执行/限位/脉冲当量修改指令均须在 motion_extents 拒算
    for sys_line in [
        "(note; ok) $ J = G91 X500 F1000",
        "$/J=G91 X500 F1000",
        "$//J=G91 X500 F1000",
        "(c) $H",
        "$//HX",
        "$X",
        "$C",
        "$SLP",
        "$NVX",
        "$MD",
        "$/MD",
        "$//Motor/Disable",
        "$ESP220/sd/other.gcode",
        "(c) $SD/Run=/sd/other.gcode",
        "(c) $/SD/Run=/sd/other.gcode",
        "$//SD/Run=/sd/other.gcode",
        "$///LocalFS/Run=/a.gcode",
        "$RM 1",
        "$RM\t1",
        "(c) $ R M 1",
        "(c) $20=0",
        "$020=0",
        "$+20=0",
        "$20.0=0",
        "$20.9=0",
        "$-236=0",
        "$276=0",
        "$356=1",
        "$386=99999",
        "$100=1",
        "$101=1",
        "$102=1",
        "$130=99999",
        "$+130.0=99999",
        "$axes/x/soft_limits=false",
        "$/axes/x/soft_limits=false",
        "$//axes/x/soft_limits=false",
        "$Stepping/Engine=RMT",
        "$Control/SafetyDoorPin=NO_PIN",
        "$Config/Filename=other.yaml",
        "(c) $Limits/Soft=false",
        "[ESP220]/sd/other.gcode",
        "[ESP700]/sd/X500.gcode",
        "(note; ok) [ESP401]P=130 T=F V=99999",
        "[ESP444]RESTART",
        "[ESP710]FORMAT",
    ] {
        let err = motion_extents(&format!("G21\n{sys_line}\nG1 X10 Y10\n")).unwrap_err();
        assert!(err.contains("第 2 行"), "{sys_line} -> {err}");
    }
    assert!(motion_extents("$32=1\n$032=1\n$30=1000\nG1 X10 Y10\n").is_ok());

    // 4) G20 英制单位 + G92 偏移 + G92.1 复位 + 省略终点整圆在 preview / analyze / estimate / burn_hull / twin_bundle 全链路一致
    let g20_square = "G20 G90 M4 F10\n\
                      G0 X1 Y1\n\
                      G92 X0 Y0\n\
                      G1 X1 Y0 S600\n\
                      G1 X1 Y1 S600\n\
                      G1 X0 Y1 S600\n\
                      G1 X0 Y0 S600\n\
                      M5\n";
    let hull = burn_hull(g20_square).expect("G20 直线方块凸包");
    let hull_min_x = hull.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let hull_max_x = hull.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
    let hull_min_y = hull.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let hull_max_y = hull.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    assert!((hull_min_x - 25.4).abs() < 1e-6, "{hull:?}");
    assert!((hull_max_x - 50.8).abs() < 1e-6, "{hull:?}");
    assert!((hull_min_y - 25.4).abs() < 1e-6, "{hull:?}");
    assert!((hull_max_y - 50.8).abs() < 1e-6, "{hull:?}");

    let g20_with_reset_and_arc = "G20 G90 M4 S800 F20\n\
                                  G0 X1 Y0\n\
                                  G92 X0 Y0\n\
                                  G1 X1 Y0\n\
                                  G92.1\n\
                                  G1 X1 Y0\n\
                                  G2 I0.5\n\
                                  M5\n";
    let profile = MotionProfile::default();
    let analyzed = analyze_uploaded_gcode_toolpath(g20_with_reset_and_arc, &profile);
    let ref_tp = preview_toolpath(g20_with_reset_and_arc);
    let ref_est = estimate_time_with(g20_with_reset_and_arc, &profile);
    assert_eq!(analyzed.toolpath.paths, ref_tp.paths);
    assert_eq!(analyzed.toolpath.bounds, ref_tp.bounds);
    assert_eq!(
        analyzed.time_estimate.estimated_seconds,
        ref_est.estimated_seconds
    );
    assert!(
        (analyzed.time_estimate.laser_distance_mm - (25.4 + 25.4 + std::f64::consts::TAU * 12.7))
            .abs()
            < 0.5,
        "G20 出光总路程应为两段 1 英寸直线加半径 0.5 英寸整圆周长: {}",
        analyzed.time_estimate.laser_distance_mm
    );
    let bundle = encode_twin_bundle_from_gcode(g20_with_reset_and_arc, 1000.0, &[]);
    assert_eq!(&bundle[..4], b"MTPB");
    let bundle_rapid_mm = f32::from_le_bytes(bundle[52..56].try_into().unwrap()) as f64;
    let bundle_cut_mm = f32::from_le_bytes(bundle[56..60].try_into().unwrap()) as f64;
    assert!(
        (bundle_rapid_mm - 25.4).abs() < 0.05,
        "M4 下的 G0 X1 Y0 应计为 25.4mm 空移: {bundle_rapid_mm}"
    );
    assert!(
        (bundle_cut_mm - analyzed.time_estimate.laser_distance_mm).abs() < 0.5,
        "twin_bundle 出光距离应与 analyze_uploaded_gcode_toolpath 一致: bundle={bundle_cut_mm}, analyzed={}",
        analyzed.time_estimate.laser_distance_mm
    );
}

#[test]
fn g92_with_only_z_keeps_xy_origin_across_extents_preview_hull_and_segments() {
    // 只带 Z 的 `G92 Z0` 不动 XY 原点：先走到 X-100，再 `G92 Z0`，最后 X300 仍是相对开始点的 300
    let job = "G21 G90\nG0 X-100\nG92 Z0\nG0 X300\n";
    let e = motion_extents(job).unwrap().unwrap();
    assert_eq!(
        (e.min_x, e.max_x),
        (-100.0, 300.0),
        "范围必须是 400 宽，不得少算"
    );
    let preview = super::preview::preview_toolpath(job);
    let (min_x, _, max_x, _) = preview.bounds.unwrap();
    assert_eq!((min_x, max_x), (-100.0, 300.0), "预览与范围同口径");

    // 走边框外包：出光区域在 (50..60, 50..60)，不得因 `G92 Z0` 被平移到 (100..110, 100..110)
    let burn =
        "G21 G90\nG0 X50 Y50\nG92 Z0\nM4 S500 F600\nG1 X60 Y50\nG1 X60 Y60\nG1 X50 Y60\nM5\n";
    let hull = super::framing::burn_hull(burn).expect("出光直线有外包");
    for (x, y) in &hull {
        assert!(
            (50.0..=60.0).contains(x) && (50.0..=60.0).contains(y),
            "外包点 ({x}, {y}) 越出实际出光区域"
        );
    }

    // 工时估算：`G92 Z0` 后 G1 X60 只走 10 mm
    let segs =
        super::parse::motion_segments("G21 G90\nG0 X50 Y50\nG92 Z0\nG1 X60 Y50 F600\n", 3000.0);
    let last = segs.last().unwrap();
    assert!(
        (last.length - 10.0).abs() < 1e-9,
        "G92 Z0 后的段长应为 10: {}",
        last.length
    );

    // X、Y、Z 都没给的 `G92` 仍按“当前位置为原点”处理（与孪生同口径）
    let e = motion_extents("G21 G90\nG0 X50\nG92\nG0 X10\n")
        .unwrap()
        .unwrap();
    assert_eq!(e.max_x, 60.0);
}

#[test]
fn block_delete_slash_and_inline_percent_make_extents_unknown() {
    // GRBL 组行时丢掉 `/`：`X5/00` 实为 X500，分词无法同口径还原，必须算不出范围而不是少算成 X5
    for text in ["G1 X5/00", "/G1 X500", "G1 X5%00", "/$20=0\nG1 X10"] {
        assert!(motion_extents(text).is_err(), "{text:?}");
    }
    // 单独一行的程序起止符 `%` 照常
    let e = motion_extents("%\nG1 X10 Y5\n%\n").unwrap().unwrap();
    assert_eq!((e.max_x, e.max_y), (10.0, 5.0));
}

#[test]
fn contours_are_joined_by_g0_with_s0_and_only_the_last_one_ends_with_a_bare_s0() {
    let options = WriterOptions {
        width_mm: 10.0,
        height_mm: 10.0,
        power: 500,
        feed_rate: 1200,
        auto_close: false,
        laser_mode: "M4",
        power_scale: None,
    };
    let paths = vec![
        vec![(0.0, 0.0), (5.0, 0.0)],
        vec![(1.0, 2.0), (6.0, 2.0)],
        vec![(2.0, 4.0), (7.0, 4.0)],
    ];
    let steps: Vec<Step> = paths
        .iter()
        .flat_map(|p| [Step::Travel(p[0]), Step::Burn(p[1])])
        .collect();
    let expected = [
        "G0 X0.000 Y10.000",
        "G1 X5.000 Y10.000 S500 F1200",
        "G0 X1.000 Y8.000 S0",
        "G1 X6.000 Y8.000 S500",
        "G0 X2.000 Y6.000 S0",
        "G1 X7.000 Y6.000 S500",
        "S0",
    ];
    assert_eq!(write_steps_body(&steps, &options).unwrap(), expected);
    assert_eq!(write_outline_body(&paths, &options).unwrap(), expected);

    let profile = MotionProfile::default();
    let body =
        write_steps_body_with_analysis(&steps, &options, 1, false, (0.0, 0.0), &profile).unwrap();
    assert_eq!(
        std::str::from_utf8(&body.body_bytes)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        expected
    );
    assert!(body.ends_with_s0);
    assert_eq!(body.code_lines, expected.len());

    let outline = write_outline_with_analysis(&paths, &options, 1, &profile).unwrap();
    assert_eq!(outline.gcode, write_outline(&paths, &options).unwrap());
    assert_eq!(outline.gcode_lines, outline.gcode.lines().count());

    // M3 恒定功率下按 S 与主轴判断出光：轮廓之间的空走仍须算关光
    let m3 = write_outline(
        &paths,
        &WriterOptions {
            laser_mode: "M3",
            ..options
        },
    )
    .unwrap();
    let lit: f64 = super::parse::motion_segments(&m3, 3000.0)
        .iter()
        .filter(|s| s.laser)
        .map(|s| s.length)
        .sum();
    assert!((lit - 15.0).abs() < 1e-9, "{lit}");
}

#[test]
fn place_at_head_and_at_head_writers_match_parsed_extents_hull_time_and_twin() {
    use std::sync::atomic::AtomicBool;
    let no_cancel = AtomicBool::new(false);
    let profile = MotionProfile::default();

    // 1. 矢量与轮廓 _at_head：单遍/多遍均满足直连工时/凸包/行数与解析结果一致，且结束关光回起点 (0,0)
    let paths = vec![
        vec![(2.0, 2.0), (18.0, 2.0), (18.0, 8.0), (2.0, 8.0)],
        vec![(5.0, 4.0), (15.0, 6.0)],
    ];
    let steps = vec![
        Step::Travel((2.0, 2.0)),
        Step::Burn((18.0, 2.0)),
        Step::Burn((18.0, 8.0)),
        Step::Burn((2.0, 8.0)),
        Step::Burn((2.0, 2.0)),
    ];
    let wopts = WriterOptions {
        width_mm: 20.0,
        height_mm: 10.0,
        power: 450,
        feed_rate: 1200,
        auto_close: true,
        laser_mode: "M4",
        power_scale: Some(1000),
    };
    let head = Some((10.0, 5.0));
    for passes in [1_u32, 2, 3] {
        let sb = write_steps_with_analysis_at_head(&steps, &wopts, passes, head, &profile).unwrap();
        assert_eq!(sb.time_estimate, estimate_time_with(&sb.gcode, &profile));
        assert_eq!(sb.burn_hull, burn_hull(&sb.gcode));
        assert_eq!(
            sb.gcode_lines,
            sb.gcode.lines().filter(|l| !l.trim().is_empty()).count()
        );
        let ext = motion_extents(&sb.gcode).unwrap().unwrap();
        assert!((ext.min_x - (-8.0)).abs() < 1e-3 && (ext.max_x - 8.0).abs() < 1e-3);
        assert!((ext.min_y - (-3.0)).abs() < 1e-3 && (ext.max_y - 3.0).abs() < 1e-3);
        assert!(sb.gcode.ends_with("M5\nG0 X10.000 Y5.000\nM2\n"));

        let ob =
            write_outline_with_analysis_at_head(&paths, &wopts, passes, head, &profile).unwrap();
        assert_eq!(ob.time_estimate, estimate_time_with(&ob.gcode, &profile));
        assert_eq!(ob.burn_hull, burn_hull(&ob.gcode));
        assert_eq!(
            ob.gcode_lines,
            ob.gcode.lines().filter(|l| !l.trim().is_empty()).count()
        );
        assert!(ob.gcode.ends_with("M5\nG0 X10.000 Y5.000\nM2\n"));
    }

    // 2. 二值与灰度光栅（同步 vs 延迟物化）：逐字节等价 + 直连分析/凸包/行程/MTPB 与解析一致
    let (w, h) = (40_usize, 20_usize);
    let mut bin = crate::raster::FlatGrid::new(w, h, 255);
    let mut gray = crate::raster::FlatGrid::new(w, h, 0);
    for y in 2..h - 2 {
        for x in 4..w - 4 {
            if (x + y) % 2 == 0 {
                bin.data[y * w + x] = 0;
                gray.data[y * w + x] = ((x + y) % 3 + 1) as u8;
            }
        }
    }
    let plan = crate::raster::raster_plan_flat(&bin, "horizontal", "scanline").unwrap();
    let table = [0, 200, 400, 600];
    for overscan_mm in [0.0_f64, 1.5] {
        let opts = RasterWriterOptions {
            pixel_size_mm: 0.2,
            overscan_mm,
            work_area_width_mm: 100.0,
            work_area_height_mm: 100.0,
            power: 600,
            feed_rate: 1800,
            laser_mode: "M4",
            snake_scan: true,
            material: Some("椴木".into()),
            safety_note: None,
            power_scale: Some(1000),
            dot_width_mm: 0.0,
            scan_offset_mm: 0.0,
            origin_offset_mm: (0.0, 0.0),
            compact_modal: false,
        };
        let cx = overscan_mm + (w as f64 * opts.pixel_size_mm) / 2.0;
        let cy = (h as f64 * opts.pixel_size_mm) / 2.0;
        let head = Some((cx, cy));
        for passes in [1_u32, 2] {
            let sync_b =
                write_raster_with_analysis_at_head(&plan, w, h, &opts, passes, head, &profile)
                    .unwrap();
            let def_b = prepare_raster_deferred_at_head(&plan, w, h, &opts, passes, head, &profile)
                .unwrap();
            let mat_b =
                String::from_utf8(def_b.materialize_gcode_bytes(&no_cancel).unwrap()).unwrap();
            assert_eq!(sync_b.gcode, mat_b);
            assert_eq!(sync_b.gcode_lines, def_b.total_lines);
            assert_eq!(
                sync_b.gcode_lines,
                sync_b
                    .gcode
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .count()
            );
            assert_eq!(sync_b.time_estimate, def_b.time_estimate);
            assert_eq!(
                sync_b.time_estimate,
                estimate_time_with(&sync_b.gcode, &profile)
            );
            assert_eq!(sync_b.burn_hull, def_b.burn_hull);
            assert_eq!(sync_b.burn_hull, burn_hull(&sync_b.gcode));
            assert_eq!(sync_b.extents, motion_extents(&sync_b.gcode).unwrap());
            assert_eq!(sync_b.twin_bundle, def_b.twin_bundle);

            // 检查直出 MTPB 边界与文本编译一致（中心起刻对称覆盖负正坐标）
            let direct_mtpb = sync_b.twin_bundle.as_ref().unwrap();
            let parsed_mtpb = encode_twin_bundle_from_gcode(&sync_b.gcode, 1000.0, &[]);
            let read_f32 = |bytes: &[u8], off: usize| {
                f32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
            };
            for i in 0..4 {
                let a = read_f32(direct_mtpb, 24 + i * 4);
                let b = read_f32(&parsed_mtpb, 24 + i * 4);
                assert!(
                    (a - b).abs() < 0.05,
                    "MTPB bound[{i}] mismatch: direct={a}, parsed={b}"
                );
            }

            let sync_g = write_grayscale_raster_flat_with_analysis_at_head(
                &gray, &table, &opts, passes, head, &profile,
            )
            .unwrap();
            let def_g = prepare_grayscale_raster_deferred_at_head(
                &gray, &table, &opts, passes, head, &profile,
            )
            .unwrap();
            let mat_g =
                String::from_utf8(def_g.materialize_gcode_bytes(&no_cancel).unwrap()).unwrap();
            assert_eq!(sync_g.gcode, mat_g);
            assert_eq!(sync_g.gcode_lines, def_g.total_lines);
            assert_eq!(
                sync_g.time_estimate,
                estimate_time_with(&sync_g.gcode, &profile)
            );
            assert_eq!(sync_g.burn_hull, burn_hull(&sync_g.gcode));
            assert_eq!(sync_g.extents, motion_extents(&sync_g.gcode).unwrap());
        }
    }

    // 3. 多图层（含/不含气泵）居中起刻：结尾顺序必须是 M5 S0 -> [M9] -> G0 X.. Y.. -> M2，且图层行区间不变
    let layer_body =
        write_steps_body_with_analysis(&steps, &wopts, 1, false, (10.0, 5.0), &profile).unwrap();
    for air in [None, Some(AirAssistCommand::M8)] {
        let layers = vec![
            CompactLayerBody::untrusted(
                LayerKind::Cut,
                450,
                1200,
                2,
                "M4",
                air,
                layer_body.body_bytes.clone(),
            )
            .trusted_from_writer(layer_body.code_lines, layer_body.ends_with_s0),
        ];
        let (ll_gcode, ll_spans, ll_lines) =
            write_layered_job_compact_at_head(&layers, Some(1000), false, None).unwrap();
        let (c_gcode, c_spans, c_lines) =
            write_layered_job_compact_at_head(&layers, Some(1000), false, Some((10.0, 5.0)))
                .unwrap();
        assert_eq!(ll_spans, c_spans, "图层剥注释行号区间不能因居中起刻漂移");
        assert_eq!(c_lines, ll_lines + 1);
        assert_eq!(
            c_lines,
            c_gcode.lines().filter(|l| !l.trim().is_empty()).count()
        );
        let expected_tail = if air.is_some() {
            "M5 S0\nM9\nG0 X10.000 Y5.000\nM2\n"
        } else {
            "M5 S0\nG0 X10.000 Y5.000\nM2\n"
        };
        assert!(c_gcode.ends_with(expected_tail), "{c_gcode}");
        assert!(c_gcode.contains("G92 X10.000 Y5.000 Z0\n"));
        let _ = ll_gcode;
    }

    // 4. 满幅非整除像素 + scan_offset 居中起刻：右侧过扫描受 centered cap 钳制，四向均不超 ±50 mm
    let full_w = 337_usize;
    let full_h = 4_usize;
    let full_bin = crate::raster::FlatGrid::new(full_w, full_h, 0);
    let full_plan = crate::raster::raster_plan_flat(&full_bin, "horizontal", "scanline").unwrap();
    let full_opts = RasterWriterOptions {
        pixel_size_mm: 0.29,
        overscan_mm: 1.0,
        work_area_width_mm: 100.0,
        work_area_height_mm: 100.0,
        power: 500,
        feed_rate: 1800,
        laser_mode: "M4",
        snake_scan: true,
        material: None,
        safety_note: None,
        power_scale: Some(1000),
        dot_width_mm: 0.0,
        scan_offset_mm: 0.3,
        origin_offset_mm: (0.0, 0.0),
        compact_modal: false,
    };
    let head_x = 1.0 + (full_w as f64 * 0.29) / 2.0;
    let head_y = (full_h as f64 * 0.29) / 2.0;
    let full_bundle = write_raster_with_analysis_at_head(
        &full_plan,
        full_w,
        full_h,
        &full_opts,
        1,
        Some((head_x, head_y)),
        &profile,
    )
    .unwrap();
    let ext = motion_extents(&full_bundle.gcode).unwrap().unwrap();
    assert!(
        ext.min_x >= -50.001 && ext.max_x <= 50.001 && ext.min_y >= -50.001 && ext.max_y <= 50.001,
        "满幅居中起刻四向都不得超半幅: {ext:?}"
    );
}
