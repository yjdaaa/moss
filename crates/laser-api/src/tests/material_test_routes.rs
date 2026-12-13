//! 材料测试（轴参数、风险顺序、标注）、线距测试与材料库表面条目 / 条目标题（2026-11-16，对齐 LightBurn）。
use super::*;

fn post_status(
    service: &ApiService,
    route: &str,
    body: &serde_json::Value,
) -> (u16, serde_json::Value) {
    let body = body.to_string();
    let request = format!(
        "POST {route} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    let raw = service.handle_http(request.as_bytes());
    let status = String::from_utf8_lossy(&raw[..12])
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap();
    (status, parse_json_response(&raw))
}

fn lab_service(temp: &tempfile::TempDir) -> ApiService {
    let gen_dir = temp.path().join("gen");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let mut settings = test_loopback_settings();
    settings.material_params_file = Some(temp.path().join("materials.json").display().to_string());
    ApiService::new(settings, laser_contracts::builtin_material_library())
        .with_generated_root(gen_dir.clone())
        .with_preview_roots(vec![gen_dir])
}

fn gcode_of(temp: &tempfile::TempDir, record: &serde_json::Value) -> String {
    let name = record["gcode_file"].as_str().unwrap();
    std::fs::read_to_string(temp.path().join("gen").join(name)).unwrap()
}

#[test]
fn default_preview_keeps_power_by_speed_axes_and_runs_lowest_risk_first() {
    let temp = tempfile::tempdir().unwrap();
    let service = lab_service(&temp);
    let res = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木", "thickness_mm": 3, "laser_mode": "engrave", "rows": 3, "columns": 3,
            "power_min": 100, "power_max": 500, "speed_min": 600, "speed_max": 1800
        }),
    );
    assert_eq!(res["success"], true, "{res}");
    let record = &res["result"];
    assert_eq!(record["test_type"], "matrix");
    assert_eq!(
        (record["x_axis"].as_str(), record["y_axis"].as_str()),
        (Some("power"), Some("speed"))
    );
    let legacy = laser_core::material::calibration_matrix(3, 3, 100, 500, 600, 1800, 1).unwrap();
    let cells = record["cells"].as_array().unwrap();
    for (cell, old) in cells.iter().zip(&legacy) {
        assert_eq!(cell["id"], old.id.as_str());
        assert_eq!(cell["power"], old.power);
        assert_eq!(cell["speed"], old.speed);
    }
    assert_eq!(record["power_min"], 100);
    assert_eq!(record["speed_max"], 1800);
    // 风险最低：最快的一行（C）里功率最低的那格先刻
    assert_eq!(record["run_order"], "risk");
    assert_eq!(record["run_sequence"][0], 7, "{record}");
    assert_eq!(cells[6]["run_index"], 1);
    assert_eq!(cells[2]["run_index"], 9, "A3 = slowest + strongest last");
    // 填充线距默认取材料推荐（与实际雕刻一致），选格时随之写回
    assert_eq!(cells[0]["line_interval_mm"], 0.1);
    assert_eq!(record["labels"]["enabled"], true);
    assert_eq!(cells[0]["x_label"], "10");
    assert!(
        record["width_mm"].as_f64().unwrap() > 44.0,
        "labels widen the job"
    );
    let gcode = gcode_of(&temp, record);
    assert!(gcode.contains("; Labels: S100 F1800"), "{}", &gcode[..400]);
    assert!(gcode.find("; Cell C1:").unwrap() < gcode.find("; Cell A3:").unwrap());
}

#[test]
fn grid_order_without_labels_reproduces_the_legacy_cut_matrix_byte_for_byte() {
    let temp = tempfile::tempdir().unwrap();
    let service = lab_service(&temp);
    let res = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木", "thickness_mm": 3, "laser_mode": "cut", "rows": 2, "columns": 3,
            "power_min": 400, "power_max": 800, "speed_min": 200, "speed_max": 400, "passes": 2,
            "run_order": "grid", "labels": false
        }),
    );
    assert_eq!(res["success"], true, "{res}");
    let record = &res["result"];
    let legacy = laser_core::material::calibration_matrix(2, 3, 400, 800, 200, 400, 2).unwrap();
    let expected =
        laser_core::material::build_calibration_gcode("椴木", "cut_contour", &legacy).unwrap();
    assert_eq!(gcode_of(&temp, record), expected);
    assert_eq!(
        (record["width_mm"].as_f64(), record["height_mm"].as_f64()),
        (Some(44.0), Some(28.0))
    );
    assert_eq!(record["cells"][1]["x_mm"], 16.0);
    assert!(
        record["cells"][0]["line_interval_mm"].is_null(),
        "cut has no scan interval"
    );
}

#[test]
fn interval_and_passes_axes_write_the_chosen_interval_and_passes_back() {
    let temp = tempfile::tempdir().unwrap();
    let service = lab_service(&temp);
    let res = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木", "thickness_mm": 3, "laser_mode": "engrave", "rows": 3, "columns": 3,
            "x_axis": "interval", "y_axis": "passes", "interval_min_mm": 0.06, "interval_max_mm": 0.12,
            "passes_min": 1, "passes_max": 3, "power": 350, "speed": 1600
        }),
    );
    assert_eq!(res["success"], true, "{res}");
    let record = &res["result"];
    assert_eq!(record["axes"]["x"]["param"], "interval");
    assert_eq!(record["axes"]["y"]["unit"], "passes");
    let cells = record["cells"].as_array().unwrap();
    assert_eq!(cells[2]["line_interval_mm"], 0.12);
    assert_eq!(cells[6]["passes"], 3);
    assert!(
        cells
            .iter()
            .all(|c| c["power"] == 350 && c["speed"] == 1600)
    );
    assert_eq!(
        (record["power_min"].as_i64(), record["power_max"].as_i64()),
        (Some(350), Some(350))
    );
    // 风险最低：最宽线距 + 1 遍（A3）先刻
    assert_eq!(record["run_sequence"][0], 3);
    assert!(gcode_of(&temp, record).contains("interval=0.120"));

    let selected = post_json(
        &service,
        "/api/material-lab/select-cell",
        &serde_json::json!({
            "calibration_id": record["calibration_id"], "cell_number": 8, "title": "细线深雕"
        }),
    );
    assert_eq!(selected["success"], true, "{selected}");
    assert_eq!(
        selected["result"]["selected_cell"]["line_interval_mm"],
        0.09
    );
    assert_eq!(selected["result"]["selected_cell"]["passes"], 3);
    let raster = &selected["result"]["materials"]["materials"]["椴木"]["thicknesses"]["3"]["engrave"]
        ["raster"];
    assert_eq!(raster["pixel_size_mm"], 0.09, "{raster}");
    assert_eq!(raster["passes"], 3);
    assert_eq!(raster["title"], "细线深雕");
    assert_eq!(raster["source"], "calibration");
}

#[test]
fn interval_test_generates_one_labelled_row_and_saves_the_interval() {
    let temp = tempfile::tempdir().unwrap();
    let service = lab_service(&temp);
    // 默认 9 格线距测试宽 104 mm：未握手且未传 work_area_* 时按 100 mm 默认行程拦截；传入 ≥104 mm 幅面可正常生成
    let default_blocked = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木", "thickness_mm": 3, "laser_mode": "engrave", "engraving_mode": "raster",
            "test_type": "interval"
        }),
    );
    assert_eq!(default_blocked["success"], false, "{default_blocked}");
    let res = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木", "thickness_mm": 3, "laser_mode": "engrave", "engraving_mode": "raster",
            "test_type": "interval", "work_area_width_mm": 120
        }),
    );
    assert_eq!(res["success"], true, "{res}");
    let record = &res["result"];
    assert_eq!(record["test_type"], "interval");
    assert_eq!(
        (record["rows"].as_i64(), record["columns"].as_i64()),
        (Some(1), Some(9))
    );
    let cells = record["cells"].as_array().unwrap();
    assert_eq!(cells[0]["line_interval_mm"], 0.08);
    assert_eq!(cells[8]["line_interval_mm"], 0.16);
    assert_eq!(cells[0]["size_mm"], 8.0);
    assert_eq!(cells[2]["x_label"], "0.10");
    assert_eq!(record["run_sequence"][0], 9, "widest interval first");
    assert!(gcode_of(&temp, record).contains("; Labels:"));

    let selected = post_json(
        &service,
        "/api/material-lab/select-cell",
        &serde_json::json!({"calibration_id": record["calibration_id"], "cell_number": 4}),
    );
    assert_eq!(selected["success"], true, "{selected}");
    let raster = &selected["result"]["materials"]["materials"]["椴木"]["thicknesses"]["3"]["engrave"]
        ["raster"];
    assert_eq!(raster["pixel_size_mm"], 0.11, "{raster}");
    assert_eq!(raster["source"], "interval_test");
    assert!(raster["notes"].as_str().unwrap().contains("线距测试"));
}

#[test]
fn invalid_material_test_inputs_are_rejected_with_400() {
    let temp = tempfile::tempdir().unwrap();
    let service = lab_service(&temp);
    let base = serde_json::json!({"material": "椴木", "thickness_mm": 3, "laser_mode": "engrave"});
    let with = |extra: serde_json::Value| {
        let mut body = base.clone();
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        body
    };
    for (extra, code) in [
        (serde_json::json!({"x_axis": "focus"}), Some("invalid_axis")),
        (
            serde_json::json!({"x_axis": "speed", "y_axis": "speed"}),
            Some("invalid_axis"),
        ),
        (
            serde_json::json!({"x_axis": "interval", "laser_mode": "cut"}),
            Some("axis_not_supported"),
        ),
        (
            serde_json::json!({"y_axis": "interval", "engraving_mode": "outline"}),
            Some("axis_not_supported"),
        ),
        (
            serde_json::json!({"test_type": "interval", "laser_mode": "cut"}),
            Some("axis_not_supported"),
        ),
        (
            serde_json::json!({"test_type": "focus"}),
            Some("invalid_test_type"),
        ),
        (
            serde_json::json!({"test_type": "interval", "rows": 2}),
            None,
        ),
        (
            serde_json::json!({"test_type": "interval", "columns": 1}),
            None,
        ),
        (
            serde_json::json!({"x_axis": "interval", "interval_min_mm": 0.2, "interval_max_mm": 0.1}),
            None,
        ),
        (
            serde_json::json!({"x_axis": "interval", "interval_min_mm": 0.001}),
            None,
        ),
        (
            serde_json::json!({"x_axis": "passes", "passes_min": 1, "passes_max": 30}),
            None,
        ),
        (serde_json::json!({"run_order": "random"}), None),
        (serde_json::json!({"label_height_mm": 50}), None),
        (serde_json::json!({"label_power": 5000}), None),
        (serde_json::json!({"line_interval_mm": 0}), None),
        (serde_json::json!({"cell_size_mm": 0.2}), None),
        (
            serde_json::json!({"surface": true, "laser_mode": "cut"}),
            None,
        ),
    ] {
        let (status, body) =
            post_status(&service, "/api/material-lab/preview", &with(extra.clone()));
        assert_eq!(status, 400, "{extra} -> {body}");
        assert_eq!(body["success"], false);
        if let Some(code) = code {
            assert_eq!(body["detail"]["error_code"], code, "{extra} -> {body}");
        }
    }
}

#[test]
fn surface_entries_and_titles_round_trip_through_save_recommend_and_delete() {
    let temp = tempfile::tempdir().unwrap();
    let db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open_memory().unwrap(),
    ));
    let service = lab_service(&temp).with_runtime_db(db.clone());
    let save = post_json(
        &service,
        "/api/material-lab/manage",
        &serde_json::json!({
            "action": "save", "material": "椴木", "surface": true, "laser_mode": "engrave",
            "engraving_mode": "raster", "laser_max_power": 260, "feed_rate": 2400,
            "pixel_size_mm": 0.08, "title": "  浅色照片  "
        }),
    );
    assert_eq!(save["success"], true, "{save}");
    let surface = &save["result"]["materials"]["materials"]["椴木"]["thicknesses"]["surface"];
    assert_eq!(
        surface["engrave"]["raster"]["title"], "浅色照片",
        "{surface}"
    );
    // SQLite 镜像也保留标题（存在 extra 列，无需迁移）
    let exported = db.lock().unwrap().export_material_library().unwrap();
    let cell = exported.materials["椴木"].thicknesses["surface"]
        .engrave
        .as_ref()
        .unwrap()
        .raster
        .clone()
        .unwrap();
    assert_eq!(cell.title(), Some("浅色照片"));

    // 椴木 3 mm 已有光栅参数 → 仍用同厚度；8 mm 没有 → 表面条目，而不是最近厚度
    let rec = |thickness: &str| {
        parse_json_response(&service.handle_http(
            format!("GET /api/ui/material-recommendation?material=%E6%A4%B4%E6%9C%A8&thickness_mm={thickness}&laser_mode=engrave&engraving_mode=raster HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes(),
        ))
    };
    assert_eq!(rec("3")["result"]["match"], "exact");
    let at_8 = rec("8");
    assert_eq!(at_8["result"]["match"], "surface", "{at_8}");
    assert_eq!(at_8["result"]["laser_max_power"], 260);
    assert_eq!(at_8["result"]["title"], "浅色照片");

    let options = parse_json_response(
        &service.handle_http(b"GET /api/ui/material-options HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    let basswood = options["result"]["materials"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "椴木")
        .unwrap()
        .clone();
    assert_eq!(basswood["surface"], true);
    assert!(
        basswood["thicknesses"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t.is_number())
    );

    // 切割不能存进表面条目；导入时表面条目带 cut 同样拒绝；标题超长拒绝
    let (status, _) = post_status(
        &service,
        "/api/material-lab/manage",
        &serde_json::json!({"action": "save", "material": "椴木", "surface": true, "laser_mode": "cut",
            "laser_max_power": 800, "feed_rate": 300}),
    );
    assert_eq!(status, 400);
    let (status, _) = post_status(
        &service,
        "/api/material-lab/manage",
        &serde_json::json!({"action": "import", "import_mode": "merge", "library_json": {
            "version": 1, "materials": {"新板": {"thicknesses": {"surface": {"cut": {
                "laser_max_power": 800, "feed_rate": 300, "travel_rate": 3000, "threshold": -1,
                "passes": 1, "pixel_size_mm": 0.1, "laser_min_power": 0}}}}}}}),
    );
    assert_eq!(status, 400);
    let (status, _) = post_status(
        &service,
        "/api/material-lab/manage",
        &serde_json::json!({"action": "save", "material": "椴木", "thickness_mm": 3,
            "laser_max_power": 300, "feed_rate": 1500, "title": "长".repeat(61)}),
    );
    assert_eq!(status, 400);

    // 旧库 JSON（无 surface / title）照常导入
    let legacy = post_json(
        &service,
        "/api/material-lab/manage",
        &serde_json::json!({"action": "import", "import_mode": "merge", "library_json": {
            "version": 1, "materials": {"旧板": {"thicknesses": {"2": {"engrave": {"raster": {
                "laser_max_power": 300, "feed_rate": 1500, "travel_rate": 3000, "threshold": -1,
                "passes": 1, "pixel_size_mm": 0.1, "laser_min_power": 0}}}}}}}}),
    );
    assert_eq!(legacy["success"], true, "{legacy}");

    // 删表面条目只删它，不误删整个材料
    let deleted = post_json(
        &service,
        "/api/material-lab/manage",
        &serde_json::json!({"action": "delete", "material": "椴木", "thickness_mm": "surface", "confirmed": true}),
    );
    assert_eq!(deleted["success"], true, "{deleted}");
    let basswood = &deleted["result"]["materials"]["materials"]["椴木"];
    assert!(basswood["thicknesses"]["surface"].is_null());
    assert!(basswood["thicknesses"]["3"].is_object());
}

fn rects_overlap(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> bool {
    let eps = 1e-6;
    a.0 < b.2 - eps && a.2 > b.0 + eps && a.1 < b.3 - eps && a.3 > b.1 + eps
}

fn rect_gap(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> f64 {
    let dx = (a.0 - b.2).max(b.0 - a.2).max(0.0);
    let dy = (a.1 - b.3).max(b.1 - a.3).max(0.0);
    dx.hypot(dy)
}

#[test]
fn test_card_preview_generates_complete_layout_valid_gcode_and_supports_send_and_select_cell() {
    let temp = tempfile::tempdir().unwrap();
    let service = lab_service(&temp).with_transport_factory(fake_transport_factory(200_000));

    let res = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "card"
        }),
    );
    assert_eq!(res["success"], true, "{res}");
    let record = &res["result"];
    assert_eq!(record["test_type"], "card");
    assert_eq!(record["laser_class"], "diode_low");
    assert_eq!(record["rows"], 5);
    assert_eq!(record["columns"], 5);
    assert_eq!(record["cell_count"], 25);
    // 椴木 3mm 推荐 (420, 1800)，diode_low 缺省 ±40%
    assert_eq!(record["power_min"], 252);
    assert_eq!(record["power_max"], 588);
    assert_eq!(record["speed_min"], 1080);
    assert_eq!(record["speed_max"], 2520);

    let card = &record["card_layout"];
    let width_mm = card["width_mm"].as_f64().unwrap();
    let height_mm = card["height_mm"].as_f64().unwrap();
    assert_eq!(record["width_mm"].as_f64().unwrap(), width_mm);
    assert_eq!(record["height_mm"].as_f64().unwrap(), height_mm);
    assert!(width_mm > 0.0 && width_mm <= 100.0, "width={width_mm}");
    assert!(height_mm > 0.0 && height_mm <= 100.0, "height={height_mm}");

    // 4 个四角定位标记 + 左下角方向标记：字段齐全、互不重叠、全在外框内
    let fiducials = card["fiducials"].as_array().unwrap();
    assert_eq!(fiducials.len(), 4);
    let corners: Vec<&str> = fiducials
        .iter()
        .map(|f| f["corner"].as_str().unwrap())
        .collect();
    assert_eq!(
        corners,
        vec!["bottom_left", "bottom_right", "top_left", "top_right"]
    );
    let mut mark_rects: Vec<(f64, f64, f64, f64)> = fiducials
        .iter()
        .map(|f| {
            let x = f["x_mm"].as_f64().unwrap();
            let y = f["y_mm"].as_f64().unwrap();
            let s = f["size_mm"].as_f64().unwrap();
            assert!((s - 4.0).abs() < 1e-9);
            assert!(x >= -1e-9 && y >= -1e-9);
            assert!(x + s <= width_mm + 1e-9 && y + s <= height_mm + 1e-9);
            (x, y, x + s, y + s)
        })
        .collect();
    let orient = &card["orientation_mark"];
    let ox = orient["x_mm"].as_f64().unwrap();
    let oy = orient["y_mm"].as_f64().unwrap();
    let os = orient["size_mm"].as_f64().unwrap();
    assert!((os - 1.5).abs() < 1e-9);
    let bl = fiducials[0].clone();
    assert!(
        (ox - (bl["x_mm"].as_f64().unwrap() + bl["size_mm"].as_f64().unwrap() + 1.0)).abs() < 1e-9,
        "方向标记应在左下角定位标记右侧间隔 1 mm: {orient}"
    );
    assert!(
        ox >= -1e-9 && oy >= -1e-9 && ox + os <= width_mm + 1e-9 && oy + os <= height_mm + 1e-9
    );
    mark_rects.push((ox, oy, ox + os, oy + os));
    for i in 0..mark_rects.len() {
        for j in (i + 1)..mark_rects.len() {
            assert!(
                !rects_overlap(mark_rects[i], mark_rects[j]),
                "定位标记与方向标记重叠: {:?} vs {:?}",
                mark_rects[i],
                mark_rects[j]
            );
        }
    }

    // 灰阶条：10 级、每级 6×6 mm、从白到黑单调递减、第 0 级 255、第 9 级 0
    let gray = &card["gray_strip"];
    let gx = gray["x_mm"].as_f64().unwrap();
    let gy = gray["y_mm"].as_f64().unwrap();
    let gw = gray["step_width_mm"].as_f64().unwrap();
    let gh = gray["height_mm"].as_f64().unwrap();
    assert!((gw - 6.0).abs() < 1e-9 && (gh - 6.0).abs() < 1e-9);
    assert_eq!(gray["power"].as_i64(), Some(420));
    assert_eq!(gray["speed"].as_i64(), Some(1800));
    assert!((gray["pixel_size_mm"].as_f64().unwrap() - 0.1).abs() < 1e-9);
    let gray_steps = gray["steps"].as_array().unwrap();
    assert_eq!(gray_steps.len(), 10);
    let grays: Vec<u64> = gray_steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            assert_eq!(s["index"].as_u64(), Some(i as u64));
            assert!((s["x_mm"].as_f64().unwrap() - (gx + i as f64 * 6.0)).abs() < 1e-3);
            s["gray"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(grays[0], 255);
    assert_eq!(grays[9], 0);
    assert!(
        grays.windows(2).all(|w| w[0] > w[1]),
        "灰阶值必须严格由白到黑单调递减: {grays:?}"
    );
    let gray_rect = (gx, gy, gx + 10.0 * gw, gy + gh);
    assert!(gray_rect.0 >= -1e-9 && gray_rect.1 >= -1e-9);
    assert!(gray_rect.2 <= width_mm + 1e-9 && gray_rect.3 <= height_mm + 1e-9);

    // 单元格与 matrix cells 同序同编号，且灰阶条在格子下方留 ≥ 4 mm，四角定位标记离格子与灰阶条 ≥ 3 mm
    let card_cells = card["cells"].as_array().unwrap();
    let top_cells = record["cells"].as_array().unwrap();
    assert_eq!(card_cells.len(), 25);
    assert_eq!(card_cells.len(), top_cells.len());
    for (cc, tc) in card_cells.iter().zip(top_cells) {
        assert_eq!(cc["cell_number"], tc["cell_number"]);
        assert_eq!(cc["x_mm"], tc["x_mm"]);
        assert_eq!(cc["y_mm"], tc["y_mm"]);
        assert_eq!(cc["size_mm"], tc["size_mm"]);
        assert_eq!(cc["power"], tc["power"]);
        assert_eq!(cc["speed"], tc["speed"]);
        let cx = cc["x_mm"].as_f64().unwrap();
        let cy = cc["y_mm"].as_f64().unwrap();
        let cs = cc["size_mm"].as_f64().unwrap();
        assert!(
            cy - (gy + gh) >= 4.0 - 1e-6,
            "灰阶条与格子之间至少留 4 mm 空隙: gray_top={}, cell_y={cy}",
            gy + gh
        );
        let cell_rect = (cx, cy, cx + cs, cy + cs);
        for &fid in &mark_rects[..4] {
            assert!(
                rect_gap(fid, cell_rect) >= 3.0 - 1e-6,
                "定位标记 {fid:?} 离格子 {cell_rect:?} 不足 3 mm"
            );
        }
    }
    for &fid in &mark_rects[..4] {
        assert!(
            rect_gap(fid, gray_rect) >= 3.0 - 1e-6,
            "定位标记 {fid:?} 离灰阶条 {gray_rect:?} 不足 3 mm"
        );
    }

    // 刀路检查：物理 SHA 一致、通过 prepare_gcode_lines、单一 G92、motion_extents <= 返回尺寸、S <= 本卡最大功率
    let gcode = gcode_of(&temp, record);
    assert_eq!(
        hex::encode(Sha256::digest(gcode.as_bytes())),
        record["gcode_sha256"].as_str().unwrap()
    );
    let prepared =
        laser_device::prepare_gcode_lines(&gcode).expect("刀路必须通过 prepare_gcode_lines");
    assert!(!prepared.lines.is_empty());

    let ext = laser_core::gcode::motion_extents(&gcode).unwrap().unwrap();
    assert!(ext.min_x >= -1e-9 && ext.min_y >= -1e-9, "{ext:?}");
    assert!(
        ext.max_x <= width_mm + 1e-9 && ext.max_y <= height_mm + 1e-9,
        "motion_extents {ext:?} 超出卡片尺寸 {width_mm}×{height_mm}"
    );

    let max_card_power = [
        record["power_max"].as_f64().unwrap(),
        gray["power"].as_f64().unwrap(),
        record["labels"]["power"].as_f64().unwrap_or(0.0),
    ]
    .into_iter()
    .fold(0.0_f64, f64::max);
    let mut g92_count = 0usize;
    let mut max_s = 0.0_f64;
    for line in &prepared.lines {
        laser_core::gcode::for_each_firmware_word(line, |letter, value| {
            if letter == b'G' && (value - 92.0).abs() < 1e-9 {
                g92_count += 1;
            }
            if letter == b'S' {
                max_s = max_s.max(value);
            }
        });
    }
    assert_eq!(g92_count, 1, "不得出现第二个改变原点的 G92");
    assert!(
        max_s <= max_card_power + 1e-9,
        "S={max_s} 超过本卡最大功率 {max_card_power}"
    );

    // 确认灰阶条第 0 级（纯白）区域内无任何出光段
    let gray_sec_start = gcode.find("; Gray strip:").unwrap();
    let gray_sec_end = gcode[gray_sec_start..]
        .find("; Run order:")
        .or_else(|| gcode[gray_sec_start..].find("; Cell "))
        .unwrap()
        + gray_sec_start;
    let mut cur_x = 0.0_f64;
    for line in gcode[gray_sec_start..gray_sec_end].lines() {
        let mut next_x = cur_x;
        let mut s_val = None;
        let mut is_g1 = false;
        laser_core::gcode::for_each_firmware_word(line, |letter, value| match letter {
            b'G' if (value - 1.0).abs() < 1e-9 => is_g1 = true,
            b'X' => next_x = value,
            b'S' => s_val = Some(value),
            _ => {}
        });
        if is_g1 && s_val.is_some_and(|s| s > 0.0) {
            let burn_lo = cur_x.min(next_x);
            assert!(
                burn_lo >= gx + 6.0 - 1e-3,
                "灰阶条第 0 级纯白区出现出光: {line} (cur_x={cur_x}, gx={gx})"
            );
        }
        cur_x = next_x;
    }

    // 加工顺序：先定位标记与标注，再灰阶条，再格子（低风险先刻）
    let p_fid = gcode.find("; Fiducials:").unwrap();
    let p_lbl = gcode.find("; Labels:").unwrap();
    let p_gray = gcode.find("; Gray strip:").unwrap();
    let p_cell = gcode.find("; Cell ").unwrap();
    assert!(p_fid < p_lbl && p_lbl < p_gray && p_gray < p_cell);

    // 可经现有 /api/material-lab/send 发送并完成
    let cal_id = record["calibration_id"].as_str().unwrap().to_owned();
    let sent = post_json(
        &service,
        "/api/material-lab/send",
        &serde_json::json!({
            "calibration_id": cal_id,
            "confirmed": true,
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(sent["success"], true, "{sent}");
    let start = std::time::Instant::now();
    let finished = loop {
        let status = post_json(
            &service,
            "/api/material-lab/status",
            &serde_json::json!({"calibration_id": cal_id}),
        );
        if status["result"]["status"] == "completed"
            || start.elapsed() > std::time::Duration::from_secs(5)
        {
            break status;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert_eq!(finished["result"]["status"], "completed", "{finished}");

    // select-cell 选中卡片内格子 #13（5×5 中间格）照常写回材料库
    let cell_13 = &card_cells[12];
    let expected_power = cell_13["power"].as_i64().unwrap();
    let expected_speed = cell_13["speed"].as_i64().unwrap();
    let selected = post_json(
        &service,
        "/api/material-lab/select-cell",
        &serde_json::json!({
            "calibration_id": cal_id,
            "cell_number": 13
        }),
    );
    assert_eq!(selected["success"], true, "{selected}");
    assert_eq!(selected["result"]["selected_cell"]["power"], expected_power);
    assert_eq!(selected["result"]["selected_cell"]["speed"], expected_speed);
    let saved_raster = &selected["result"]["materials"]["materials"]["椴木"]["thicknesses"]["3"]["engrave"]
        ["raster"];
    assert_eq!(saved_raster["laser_max_power"], expected_power);
    assert_eq!(saved_raster["feed_rate"], expected_speed);
    assert_eq!(saved_raster["source"], "calibration");
    assert!(
        saved_raster["notes"]
            .as_str()
            .unwrap()
            .contains("综合测试卡")
    );
}

#[test]
fn test_card_laser_class_ranges_explicit_overrides_max_rate_cap_and_validation() {
    let temp = tempfile::tempdir().unwrap();
    let service = lab_service(&temp);

    // 1. 三种 laser_class 缺省区间按推荐值 (椴木 420 / 1800) 倍率变化
    let low = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "test_type": "card", "laser_class": "diode_low"}),
    );
    assert_eq!(low["success"], true, "{low}");
    assert_eq!(low["result"]["laser_class"], "diode_low");
    assert_eq!(
        (
            low["result"]["power_min"].as_i64(),
            low["result"]["power_max"].as_i64(),
            low["result"]["speed_min"].as_i64(),
            low["result"]["speed_max"].as_i64(),
        ),
        (Some(252), Some(588), Some(1080), Some(2520))
    );

    let high = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "test_type": "card", "laser_class": "diode_high"}),
    );
    assert_eq!(high["success"], true, "{high}");
    assert_eq!(high["result"]["laser_class"], "diode_high");
    assert_eq!(
        (
            high["result"]["power_min"].as_i64(),
            high["result"]["power_max"].as_i64(),
            high["result"]["speed_min"].as_i64(),
            high["result"]["speed_max"].as_i64(),
        ),
        (Some(168), Some(420), Some(1800), Some(4500))
    );

    let co2 = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "test_type": "card", "laser_class": "co2"}),
    );
    assert_eq!(co2["success"], true, "{co2}");
    assert_eq!(co2["result"]["laser_class"], "co2");
    assert_eq!(
        (
            co2["result"]["power_min"].as_i64(),
            co2["result"]["power_max"].as_i64(),
            co2["result"]["speed_min"].as_i64(),
            co2["result"]["speed_max"].as_i64(),
        ),
        (Some(84), Some(294), Some(2700), Some(7200))
    );
    // CO2 刀路 S 值也不超过本卡最大功率且过扫描计入尺寸
    let co2_gcode = gcode_of(&temp, &co2["result"]);
    assert!(laser_device::prepare_gcode_lines(&co2_gcode).is_ok());
    let co2_ext = laser_core::gcode::motion_extents(&co2_gcode)
        .unwrap()
        .unwrap();
    assert!(co2_ext.min_x >= -1e-9 && co2_ext.min_y >= -1e-9);
    assert!(co2_ext.max_x <= co2["result"]["width_mm"].as_f64().unwrap() + 1e-9);
    assert!(co2_ext.max_y <= co2["result"]["height_mm"].as_f64().unwrap() + 1e-9);

    // 2. 显式区间优先于 laser_class 缺省，并支持自定义 rows / columns
    let explicit = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "card",
            "laser_class": "co2",
            "rows": 3,
            "columns": 4,
            "power_min": 120,
            "power_max": 360,
            "speed_min": 900,
            "speed_max": 2100
        }),
    );
    assert_eq!(explicit["success"], true, "{explicit}");
    assert_eq!(explicit["result"]["rows"], 3);
    assert_eq!(explicit["result"]["columns"], 4);
    assert_eq!(explicit["result"]["cell_count"], 12);
    assert_eq!(
        (
            explicit["result"]["power_min"].as_i64(),
            explicit["result"]["power_max"].as_i64(),
            explicit["result"]["speed_min"].as_i64(),
            explicit["result"]["speed_max"].as_i64(),
        ),
        (Some(120), Some(360), Some(900), Some(2100))
    );

    // 3. 速度上限不超过机器两轴最大速度中的较小值
    let capped = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "card",
            "laser_class": "co2",
            "machine_motion": {
                "x_max_rate_mm_per_min": 4000,
                "y_max_rate_mm_per_min": 3200
            }
        }),
    );
    assert_eq!(capped["success"], true, "{capped}");
    assert_eq!(capped["result"]["speed_max"], 3200);
    assert_eq!(capped["result"]["speed_min"], 2700);
    assert!(
        capped["result"]["card_layout"]["gray_strip"]["speed"]
            .as_i64()
            .unwrap()
            <= 3200
    );

    // 4. 非法 laser_class、超出机器幅面、非光栅模式均返回 400
    let (status, bad_class) = post_status(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "test_type": "card", "laser_class": "fiber"}),
    );
    assert_eq!(status, 400);
    assert_eq!(bad_class["detail"]["error_code"], "invalid_laser_class");

    let (status, non_str_class) = post_status(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "test_type": "card", "laser_class": 20}),
    );
    assert_eq!(status, 400);
    assert_eq!(non_str_class["detail"]["error_code"], "invalid_laser_class");

    let (status, too_small) = post_status(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "card",
            "work_area_width_mm": 50,
            "work_area_height_mm": 50
        }),
    );
    assert_eq!(status, 400);
    assert_eq!(too_small["success"], false);

    let (status, cut_card) = post_status(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "card",
            "laser_mode": "cut"
        }),
    );
    assert_eq!(status, 400);
    assert_eq!(cut_card["detail"]["error_code"], "axis_not_supported");

    // 5. 现有 matrix 响应不带 laser_class / card_layout（输出保持不变）
    let matrix = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "rows": 2, "columns": 2}),
    );
    assert_eq!(matrix["success"], true, "{matrix}");
    assert!(matrix["result"].get("laser_class").is_none());
    assert!(matrix["result"].get("laser_class_source").is_none());
    assert!(matrix["result"].get("card_layout").is_none());

    // 6. 关闭标注与最小 1×1 格子也保持完整布局与合法刀路
    let minimal = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "card",
            "rows": 1,
            "columns": 1,
            "labels": false
        }),
    );
    assert_eq!(minimal["success"], true, "{minimal}");
    assert_eq!(minimal["result"]["cell_count"], 1);
    assert_eq!(minimal["result"]["labels"]["enabled"], false);
    let min_gcode = gcode_of(&temp, &minimal["result"]);
    assert!(laser_device::prepare_gcode_lines(&min_gcode).is_ok());
    let min_ext = laser_core::gcode::motion_extents(&min_gcode)
        .unwrap()
        .unwrap();
    assert!(min_ext.min_x >= -1e-9 && min_ext.min_y >= -1e-9);
    assert!(min_ext.max_x <= minimal["result"]["width_mm"].as_f64().unwrap() + 1e-9);
    assert!(min_ext.max_y <= minimal["result"]["height_mm"].as_f64().unwrap() + 1e-9);
}

#[test]
fn test_card_respects_saved_machine_profile_max_rate_automatically() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    let service = lab_service(&temp).with_runtime_path(runtime_dir);
    let save_profile = post_json(
        &service,
        "/api/settings",
        &serde_json::json!({
            "machine_profile_patch": {
                "target_key": "network:10.0.0.20:23",
                "manual_motion": {
                    "x_max_rate_mm_per_min": 3500,
                    "y_max_rate_mm_per_min": 2800
                }
            }
        }),
    );
    assert_eq!(save_profile["success"], true, "{save_profile}");
    let res = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "card",
            "laser_class": "co2",
            "connection_mode": "network",
            "network_host": "10.0.0.20",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(res["success"], true, "{res}");
    assert_eq!(res["result"]["speed_max"], 2800);
    assert_eq!(res["result"]["speed_min"], 2700);
    assert!(
        res["result"]["card_layout"]["gray_strip"]["speed"]
            .as_i64()
            .unwrap()
            <= 2800
    );
    assert_eq!(res["result"]["laser_class"], "co2");
    assert_eq!(res["result"]["laser_class_source"], "request");
}

#[test]
fn machines_set_laser_class_validation_auth_and_test_card_resolution() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    let service = lab_service(&temp).with_runtime_path(runtime_dir);

    // 1. 局域网只读客户端被拒（is_reference_data_write + dispatch）
    assert!(is_reference_data_write(
        "POST",
        "/api/machines",
        br#"{"action":"set_laser_class","target":"10.0.5.10:23","laser_class":"co2"}"#
    ));
    assert!(!is_reference_data_write("GET", "/api/machines", b""));
    let (lan_status, lan_body) = service.dispatch_json(
        "POST",
        "/api/machines",
        &serde_json::json!({
            "action": "set_laser_class",
            "target": "10.0.5.10:23",
            "laser_class": "co2"
        }),
        laser_contracts::CallerContext::Lan {
            pairing_id: "pair-readonly".to_owned(),
        },
    );
    assert_eq!(lan_status, 403, "{lan_body}");
    assert_eq!(lan_body["detail"]["error_code"], "lan_read_only");

    // 非工作台身份（MCP 桥 / 网关）同样被拒
    for ctx in [
        laser_contracts::CallerContext::McpBridge,
        laser_contracts::CallerContext::Gateway {
            session_id: "gw-1".to_owned(),
        },
    ] {
        let (st, body) = service.dispatch_json(
            "POST",
            "/api/machines",
            &serde_json::json!({
                "action": "set_laser_class",
                "target": "10.0.5.10:23",
                "laser_class": "co2"
            }),
            ctx,
        );
        assert_eq!(st, 403, "{body}");
        assert_eq!(body["detail"]["error_code"], "machine_update_not_allowed");
    }

    // 2. 非法 action / 空 target / 非法 laser_class 返回 400
    let (st, bad_action) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({"action": "delete", "target": "10.0.5.10:23", "laser_class": "co2"}),
    );
    assert_eq!(st, 400, "{bad_action}");
    let (st, empty_target) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({"action": "set_laser_class", "target": "  ", "laser_class": "co2"}),
    );
    assert_eq!(st, 400, "{empty_target}");
    for bad_value in [
        serde_json::json!("fiber"),
        serde_json::json!(""),
        serde_json::json!(20),
        serde_json::Value::Null,
    ] {
        let (st, bad_class) = post_status(
            &service,
            "/api/machines",
            &serde_json::json!({
                "action": "set_laser_class",
                "target": "10.0.5.10:23",
                "laser_class": bad_value
            }),
        );
        assert_eq!(st, 400, "{bad_class}");
        assert_eq!(bad_class["detail"]["error_code"], "invalid_laser_class");
    }

    // 3. 未登记的地址返回 404 machine_not_registered
    let (st, missing) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({
            "action": "set_laser_class",
            "target": "10.0.5.99:23",
            "laser_class": "co2"
        }),
    );
    assert_eq!(st, 404, "{missing}");
    assert_eq!(missing["detail"]["error_code"], "machine_not_registered");

    // 4. 登记机器后写入并由 GET /api/machines 读回
    let spec = laser_device::ConnectionSpec::Tcp {
        host: "10.0.5.10".into(),
        port: 23,
    };
    let identity = laser_device::DeviceIdentity {
        firmware: Some("FluidNC".into()),
        version: Some("v4.1.1".into()),
        machine_name: Some("Bench-Card-A".into()),
    };
    let registered = service
        .register_machine_on_handshake(&spec, &identity)
        .expect("register machine");
    let (st, saved) = service.dispatch_json(
        "POST",
        "/api/machines",
        &serde_json::json!({
            "action": "set_laser_class",
            "target": "10.0.5.10:23",
            "laser_class": "co2"
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st, 200, "{saved}");
    assert_eq!(saved["result"]["machine"]["id"], registered.id);
    assert_eq!(saved["result"]["machine"]["laser_class"], "co2");

    let (st, list) = service.dispatch_json(
        "GET",
        "/api/machines",
        &serde_json::Value::Null,
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st, 200, "{list}");
    assert_eq!(list["result"]["machines"][0]["id"], registered.id);
    assert_eq!(list["result"]["machines"][0]["laser_class"], "co2");

    // 5. 综合测试卡预览：未登记地址且未传 laser_class -> default (diode_low)
    let fallback_card = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "card",
            "connection_mode": "network",
            "network_host": "10.0.5.99",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(fallback_card["success"], true, "{fallback_card}");
    assert_eq!(fallback_card["result"]["laser_class"], "diode_low");
    assert_eq!(fallback_card["result"]["laser_class_source"], "default");
    assert_eq!(fallback_card["result"]["power_min"], 252);
    assert_eq!(fallback_card["result"]["power_max"], 588);

    // 6. 综合测试卡预览：未传 laser_class，按目标命中已登记机器 -> machine (co2)
    let machine_card = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "card",
            "connection_mode": "network",
            "network_host": "10.0.5.10",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(machine_card["success"], true, "{machine_card}");
    assert_eq!(machine_card["result"]["laser_class"], "co2");
    assert_eq!(machine_card["result"]["laser_class_source"], "machine");
    assert_eq!(machine_card["result"]["power_min"], 84);
    assert_eq!(machine_card["result"]["power_max"], 294);
    assert_eq!(machine_card["result"]["speed_min"], 2700);
    assert_eq!(machine_card["result"]["speed_max"], 7200);

    // 7. 请求没给连接字段时，按当前已连接目标仍命中机器名册里的 laser_class
    service.set_laser_connected_spec_with_deferred(&spec, false);
    let connected_card = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "card"
        }),
    );
    assert_eq!(connected_card["success"], true, "{connected_card}");
    assert_eq!(connected_card["result"]["laser_class"], "co2");
    assert_eq!(connected_card["result"]["laser_class_source"], "machine");

    // 8. 显式传入 laser_class 优先于机器名册，来源为 request
    let override_card = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "card",
            "laser_class": "diode_high"
        }),
    );
    assert_eq!(override_card["success"], true, "{override_card}");
    assert_eq!(override_card["result"]["laser_class"], "diode_high");
    assert_eq!(override_card["result"]["laser_class_source"], "request");
    assert_eq!(override_card["result"]["power_min"], 168);
    assert_eq!(override_card["result"]["power_max"], 420);
    assert_eq!(override_card["result"]["speed_min"], 1800);
    assert_eq!(override_card["result"]["speed_max"], 4500);

    // 9. 桌面会话启用时，不带会话的本机回环被拒，桌面会话放行
    let _ = service
        .desktop_session
        .set("secret-session-token".to_owned());
    let (loop_st, loop_body) = service.dispatch_json(
        "POST",
        "/api/machines",
        &serde_json::json!({
            "action": "set_laser_class",
            "target": "10.0.5.10:23",
            "laser_class": "diode_low"
        }),
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(loop_st, 403, "{loop_body}");
    assert_eq!(
        loop_body["detail"]["error_code"],
        "desktop_session_required"
    );

    let (desk_st, desk_body) = service.dispatch_json(
        "POST",
        "/api/machines",
        &serde_json::json!({
            "action": "set_laser_class",
            "target": "10.0.5.10:23",
            "laser_class": "diode_low"
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(desk_st, 200, "{desk_body}");
    assert_eq!(desk_body["result"]["machine"]["laser_class"], "diode_low");
}
