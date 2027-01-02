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

    // 6. 综合测试卡预览：未连接该目标即使已登记，也退回 default（F6）；连接后再按目标命中 machine (co2)
    let disconnected_card = post_json(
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
    assert_eq!(disconnected_card["success"], true, "{disconnected_card}");
    assert_eq!(disconnected_card["result"]["laser_class"], "diode_low");
    assert_eq!(disconnected_card["result"]["laser_class_source"], "default");

    service.set_laser_connected_spec_with_deferred(&spec, false);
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

fn get_json_status(service: &ApiService, path: &str) -> (u16, serde_json::Value) {
    let raw =
        service.handle_http(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes());
    let status = String::from_utf8_lossy(&raw[..12])
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap();
    (status, parse_json_response(&raw))
}

fn register_test_machine(
    service: &ApiService,
    host: &str,
    port: u16,
    name: &str,
) -> crate::machine_registry::MachineSummary {
    let spec = laser_device::ConnectionSpec::Tcp {
        host: host.into(),
        port,
    };
    let identity = laser_device::DeviceIdentity {
        firmware: Some("FluidNC".into()),
        version: Some("v4.1.1".into()),
        machine_name: Some(name.into()),
    };
    let registered = service
        .register_machine_on_handshake(&spec, &identity)
        .expect("register test machine");
    service.set_laser_connected_spec(&spec);
    registered
}

#[test]
fn machine_materials_overlay_priority_clear_and_no_machine_parity() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    let service = lab_service(&temp).with_runtime_path(runtime_dir);
    let font_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/fonts/geometry.ttf"
    );

    // 通用库先给椴木 3mm raster 保存一条 fill_options，验证机器叠加只覆写功率/速度/遍数/线距、不丢图层设置
    let saved_opts = post_json(
        &service,
        "/api/material-lab/manage",
        &serde_json::json!({
            "action": "save_layer_options",
            "material": "椴木",
            "thickness_mm": 3,
            "laser_mode": "engrave",
            "engraving_mode": "raster",
            "fill_options": {"angle_deg": 45}
        }),
    );
    assert_eq!(saved_opts["success"], true, "{saved_opts}");

    // 1. 没登记机器时：推荐与预览均不带 param_source，使用通用库默认参数
    let rec_url = "/api/ui/material-recommendation?material=%E6%A4%B4%E6%9C%A8&thickness_mm=3&laser_mode=engrave&engraving_mode=raster";
    let (st, no_machine_rec) = get_json_status(&service, rec_url);
    assert_eq!(st, 200, "{no_machine_rec}");
    assert!(no_machine_rec["result"].get("param_source").is_none());
    let lib_power = no_machine_rec["result"]["laser_max_power"]
        .as_i64()
        .unwrap();
    let lib_feed = no_machine_rec["result"]["feed_rate"].as_i64().unwrap();

    let no_machine_text = post_json(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "A",
            "font_path": font_path,
            "material": "椴木",
            "thickness_mm": 3,
            "text_fill": "fill"
        }),
    );
    assert_eq!(no_machine_text["success"], true, "{no_machine_text}");
    assert!(
        no_machine_text["result"]["artifacts"]
            .get("param_source")
            .is_none()
    );
    assert_eq!(
        no_machine_text["result"]["artifacts"]["actual_params"]["laser_max_power"],
        lib_power as f64
    );

    // 2. 登记机器但尚未保存实测参数：输出值与通用库相同，param_source.kind=library
    let machine = register_test_machine(&service, "10.0.6.10", 23, "Bench-Overlay");
    let rec_target_url = format!("{rec_url}&target=10.0.6.10:23");
    let (st, empty_machine_rec) = get_json_status(&service, &rec_target_url);
    assert_eq!(st, 200, "{empty_machine_rec}");
    assert_eq!(empty_machine_rec["result"]["laser_max_power"], lib_power);
    assert_eq!(empty_machine_rec["result"]["feed_rate"], lib_feed);
    assert_eq!(
        empty_machine_rec["result"]["param_source"]["kind"],
        "library"
    );

    // 3. 写入机器实测参数：推荐、文字预览、矩阵、向导均切到机器值，并标明 param_source.kind=machine
    let (st, set_res) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({
            "action": "set_material_params",
            "target": "10.0.6.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "raster",
            "params": {
                "laser_max_power": 530,
                "feed_rate": 2100,
                "passes": 2,
                "line_interval_mm": 0.12
            },
            "source": "test_card"
        }),
    );
    assert_eq!(st, 200, "{set_res}");
    assert_eq!(set_res["result"]["key"], "椴木|3|raster");
    assert_eq!(set_res["result"]["machine"]["id"], machine.id);
    assert_eq!(set_res["result"]["library_updated"], false);

    let (st, rec_after) = get_json_status(&service, &rec_target_url);
    assert_eq!(st, 200, "{rec_after}");
    assert_eq!(rec_after["result"]["laser_max_power"], 530);
    assert_eq!(rec_after["result"]["feed_rate"], 2100);
    assert_eq!(rec_after["result"]["passes"], 2);
    assert_eq!(rec_after["result"]["fill_options"]["angle_deg"], 45);
    assert_eq!(rec_after["result"]["param_source"]["kind"], "machine");
    assert_eq!(
        rec_after["result"]["param_source"]["machine_name"],
        "Bench-Overlay"
    );
    assert_eq!(rec_after["result"]["param_source"]["source"], "test_card");
    assert!(
        rec_after["result"]["param_source"]["updated_at"]
            .as_u64()
            .unwrap()
            > 0
    );

    // 文字预览（自动命中请求指定的机器）
    let text_preview = post_json(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "A",
            "font_path": font_path,
            "material": "椴木",
            "thickness_mm": 3,
            "text_fill": "fill",
            "connection_mode": "network",
            "network_host": "10.0.6.10",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(text_preview["success"], true, "{text_preview}");
    let art = &text_preview["result"]["artifacts"];
    assert_eq!(art["actual_params"]["laser_max_power"], 530.0);
    assert_eq!(art["actual_params"]["feed_rate"], 2100.0);
    assert_eq!(art["actual_params"]["passes"], 2);
    assert_eq!(art["fill_options"]["angle_deg"], 45.0);
    assert_eq!(art["param_source"]["kind"], "machine");
    assert_eq!(art["param_source"]["machine_name"], "Bench-Overlay");

    // 标定矩阵缺省区间以机器实测值为中心（530 * 0.6 = 318，530 * 1.4 = 742）
    let matrix = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "rows": 3,
            "columns": 3,
            "connection_mode": "network",
            "network_host": "10.0.6.10",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(matrix["success"], true, "{matrix}");
    assert_eq!(matrix["result"]["power_min"], 318);
    assert_eq!(matrix["result"]["power_max"], 742);
    assert_eq!(matrix["result"]["fixed"]["line_interval_mm"], 0.12);
    assert_eq!(matrix["result"]["param_source"]["kind"], "machine");

    // 向导图案（overscan）同样以机器实测值生成
    let wizard = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "overscan",
            "connection_mode": "network",
            "network_host": "10.0.6.10",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(wizard["success"], true, "{wizard}");
    assert_eq!(wizard["result"]["power_min"], 530);
    assert_eq!(wizard["result"]["speed_min"], 2100);
    assert_eq!(wizard["result"]["param_source"]["kind"], "machine");

    // 4. 手填 manual_params 仍然最高优先（覆盖机器实测值）
    let manual_text = post_json(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "A",
            "font_path": font_path,
            "material": "椴木",
            "thickness_mm": 3,
            "text_fill": "fill",
            "manual_params": {"power_percent": 75, "feed_rate": 900, "passes": 1},
            "connection_mode": "network",
            "network_host": "10.0.6.10",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(manual_text["success"], true, "{manual_text}");
    assert_eq!(
        manual_text["result"]["artifacts"]["actual_params"]["laser_max_power"],
        750.0
    );
    assert_eq!(
        manual_text["result"]["artifacts"]["actual_params"]["feed_rate"],
        900.0
    );
    assert_eq!(
        manual_text["result"]["artifacts"]["actual_params"]["passes"],
        1
    );

    // 5. 清除机器实测后回到通用库
    let (st, cleared) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({
            "action": "clear_material_params",
            "target": "10.0.6.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "raster"
        }),
    );
    assert_eq!(st, 200, "{cleared}");
    assert_eq!(cleared["result"]["removed"], true);
    assert_eq!(
        cleared["result"]["machine"]["materials"],
        serde_json::json!({})
    );

    let (st, rec_cleared) = get_json_status(&service, &rec_target_url);
    assert_eq!(st, 200, "{rec_cleared}");
    assert_eq!(rec_cleared["result"]["laser_max_power"], lib_power);
    assert_eq!(rec_cleared["result"]["feed_rate"], lib_feed);
    assert_eq!(rec_cleared["result"]["param_source"]["kind"], "library");
}

#[test]
fn machine_materials_photo_midtone_gamma_and_raster_cache_invalidation() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    let uploads_dir = temp.path().join("uploads");
    let gen_dir = temp.path().join("gen");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    std::fs::create_dir_all(&uploads_dir).unwrap();
    std::fs::create_dir_all(&gen_dir).unwrap();

    // 生成一张 48x48 中间调渐变图（对 midtone_gamma 变化敏感）
    let mut grad = image::GrayImage::new(48, 48);
    for y in 0..48 {
        for x in 0..48 {
            let v = (40 + (x * 170) / 47) as u8;
            grad.put_pixel(x, y, image::Luma([v]));
        }
    }
    grad.save(uploads_dir.join("grad.png")).unwrap();

    let mut settings = test_loopback_settings();
    settings.material_params_file = Some(temp.path().join("materials.json").display().to_string());
    let service = ApiService::new(settings, laser_contracts::builtin_material_library())
        .with_runtime_path(runtime_dir)
        .with_upload_root(uploads_dir.clone())
        .with_generated_root(gen_dir.clone())
        .with_preview_roots(vec![uploads_dir, gen_dir.clone()]);

    register_test_machine(&service, "10.0.7.10", 23, "Bench-Photo");
    let conn = serde_json::json!({
        "connection_mode": "network",
        "network_host": "10.0.7.10",
        "network_telnet_port": 23
    });

    let preview_image = |extra: serde_json::Value| {
        let mut body = serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": "grad.png",
            "material": "椴木",
            "thickness_mm": 3,
            "width_mm": 12.0,
            "image_mode": "jarvis"
        });
        for (k, v) in conn.as_object().unwrap() {
            body[k] = v.clone();
        }
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        post_json(&service, "/api/workflow", &body)
    };
    let burned_pixels = |res: &serde_json::Value| {
        let file = res["result"]["artifacts"]["image_file"].as_str().unwrap();
        image::open(gen_dir.join(file))
            .unwrap()
            .to_luma8()
            .pixels()
            .filter(|p| p.0[0] < 128)
            .count()
    };

    // 1. 只设 raster（无 photo）时：图片生成回退用 raster，midtone_gamma 为默认 1.0
    let (st, _) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({
            "action": "set_material_params",
            "target": "10.0.7.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "raster",
            "params": {"laser_max_power": 480, "feed_rate": 1700, "passes": 1, "line_interval_mm": 0.1}
        }),
    );
    assert_eq!(st, 200);
    let from_raster = preview_image(serde_json::json!({}));
    assert_eq!(from_raster["success"], true, "{from_raster}");
    let art_r = &from_raster["result"]["artifacts"];
    assert_eq!(art_r["actual_params"]["laser_max_power"], 480.0);
    assert_eq!(art_r["actual_params"]["feed_rate"], 1700.0);
    assert_eq!(art_r["param_source"]["kind"], "machine");
    assert_eq!(art_r["midtone_gamma"], 1.0);
    assert_eq!(art_r["midtone_gamma_source"], "default");

    // 2. 设置 photo（含 midtone_gamma=1.4）：图片用 photo，文字填充仍用 raster
    let (st, _) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({
            "action": "set_material_params",
            "target": "10.0.7.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "photo",
            "params": {
                "laser_max_power": 360,
                "feed_rate": 2200,
                "passes": 1,
                "line_interval_mm": 0.1,
                "midtone_gamma": 1.4
            },
            "source": "test_card"
        }),
    );
    assert_eq!(st, 200);

    // 推荐接口：默认(General)查到 raster，purpose=photo 查到 photo + midtone_gamma
    let (_, rec_gen) = get_json_status(
        &service,
        "/api/ui/material-recommendation?material=%E6%A4%B4%E6%9C%A8&thickness_mm=3&laser_mode=engrave&engraving_mode=raster&target=10.0.7.10:23",
    );
    assert_eq!(rec_gen["result"]["laser_max_power"], 480);
    assert!(rec_gen["result"].get("midtone_gamma").is_none());
    let (_, rec_photo) = get_json_status(
        &service,
        "/api/ui/material-recommendation?material=%E6%A4%B4%E6%9C%A8&thickness_mm=3&laser_mode=engrave&engraving_mode=raster&purpose=photo&target=10.0.7.10:23",
    );
    assert_eq!(rec_photo["result"]["laser_max_power"], 360);
    assert_eq!(rec_photo["result"]["feed_rate"], 2200);
    assert_eq!(rec_photo["result"]["midtone_gamma"], 1.4);
    assert_eq!(rec_photo["result"]["param_source"]["kind"], "machine");

    let hits_before = service.raster_dag_cache.stage2_hits();
    let photo_1 = preview_image(serde_json::json!({}));
    assert_eq!(photo_1["success"], true, "{photo_1}");
    let art1 = &photo_1["result"]["artifacts"];
    assert_eq!(art1["actual_params"]["laser_max_power"], 360.0);
    assert_eq!(art1["actual_params"]["feed_rate"], 2200.0);
    assert_eq!(art1["midtone_gamma"], 1.4);
    assert_eq!(art1["midtone_gamma_source"], "machine");
    assert_eq!(art1["param_source"]["kind"], "machine");
    assert_eq!(service.raster_dag_cache.stage2_hits(), hits_before);

    // 同参数再跑一次：应命中 Stage 2 缓存
    let photo_1_cached = preview_image(serde_json::json!({}));
    assert_eq!(photo_1_cached["success"], true);
    assert_eq!(service.raster_dag_cache.stage2_hits(), hits_before + 1);

    // 3. 请求显式传 midtone_gamma 优先于机器值，来源为 request
    let photo_req = preview_image(serde_json::json!({"midtone_gamma": 0.6}));
    assert_eq!(photo_req["success"], true, "{photo_req}");
    assert_eq!(photo_req["result"]["artifacts"]["midtone_gamma"], 0.6);
    assert_eq!(
        photo_req["result"]["artifacts"]["midtone_gamma_source"],
        "request"
    );
    assert!(burned_pixels(&photo_req) < burned_pixels(&photo_1));

    // 4. 修改机器 photo 的 midtone_gamma 到 2.2：绝不能命中旧光栅缓存，且点阵更深
    let (st, _) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({
            "action": "set_material_params",
            "target": "10.0.7.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "photo",
            "params": {
                "laser_max_power": 360,
                "feed_rate": 2200,
                "passes": 1,
                "line_interval_mm": 0.1,
                "midtone_gamma": 2.2
            },
            "source": "test_card"
        }),
    );
    assert_eq!(st, 200);
    let hits_before_change = service.raster_dag_cache.stage2_hits();
    let photo_2 = preview_image(serde_json::json!({}));
    assert_eq!(photo_2["success"], true, "{photo_2}");
    assert_eq!(
        service.raster_dag_cache.stage2_hits(),
        hits_before_change,
        "修改机器 midtone_gamma 后不得命中旧 Stage 2 缓存"
    );
    assert_eq!(photo_2["result"]["artifacts"]["midtone_gamma"], 2.2);
    assert_eq!(
        photo_2["result"]["artifacts"]["midtone_gamma_source"],
        "machine"
    );
    assert_ne!(
        photo_1["result"]["artifacts"]["image_file"],
        photo_2["result"]["artifacts"]["image_file"]
    );
    assert!(burned_pixels(&photo_2) > burned_pixels(&photo_1));
}

#[test]
fn machine_materials_custom_entry_not_in_library_does_not_leak_to_library_management() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    let service = lab_service(&temp).with_runtime_path(runtime_dir);
    let font_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/fonts/geometry.ttf"
    );

    register_test_machine(&service, "10.0.7.20", 23, "Bench-Custom");

    // 1. 通用库里不存在的新材料 "冷杉木" 4mm raster 和 椴木 7mm cut 只存到这台机器
    for body in [
        serde_json::json!({
            "action": "set_material_params",
            "target": "10.0.7.20:23",
            "material": "冷杉木",
            "thickness_mm": 4,
            "mode": "raster",
            "params": {"laser_max_power": 410, "feed_rate": 1650, "passes": 1, "line_interval_mm": 0.11}
        }),
        serde_json::json!({
            "action": "set_material_params",
            "target": "10.0.7.20:23",
            "material": "椴木",
            "thickness_mm": 7,
            "mode": "cut",
            "params": {"laser_max_power": 920, "feed_rate": 240, "passes": 3}
        }),
    ] {
        let (st, res) = post_status(&service, "/api/machines", &body);
        assert_eq!(st, 200, "{res}");
    }

    // 2. 该机器上推荐与生成均可用
    let (st, rec_new) = get_json_status(
        &service,
        "/api/ui/material-recommendation?material=%E5%86%B7%E6%9D%89%E6%9C%A8&thickness_mm=4&laser_mode=engrave&engraving_mode=raster&target=10.0.7.20:23",
    );
    assert_eq!(st, 200, "{rec_new}");
    assert_eq!(rec_new["result"]["material"], "冷杉木");
    assert_eq!(rec_new["result"]["laser_max_power"], 410);
    assert_eq!(rec_new["result"]["param_source"]["kind"], "machine");

    let text_cut = post_json(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "A",
            "font_path": font_path,
            "material": "basswood",
            "thickness_mm": 7,
            "laser_mode": "cut",
            "connection_mode": "network",
            "network_host": "10.0.7.20",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(text_cut["success"], true, "{text_cut}");
    assert_eq!(
        text_cut["result"]["artifacts"]["actual_params"]["laser_max_power"],
        920.0
    );
    assert_eq!(
        text_cut["result"]["artifacts"]["actual_params"]["feed_rate"],
        240.0
    );
    assert_eq!(
        text_cut["result"]["artifacts"]["actual_params"]["passes"],
        3
    );
    assert_eq!(
        text_cut["result"]["artifacts"]["param_source"]["kind"],
        "machine"
    );

    // 3. 通用库管理与导出不受影响：冷杉木与椴木 7mm 均不出现在通用库接口里
    let (_, options) = get_json_status(&service, "/api/ui/material-options");
    let mat_list = options["result"]["materials"].as_array().unwrap();
    assert!(!mat_list.iter().any(|m| m["name"] == "冷杉木"), "{options}");
    let basswood = mat_list.iter().find(|m| m["name"] == "椴木").unwrap();
    assert!(
        !basswood["thicknesses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t.as_f64() == Some(7.0)),
        "{basswood}"
    );
    let (_, exported) = get_json_status(&service, "/api/material-lab/export");
    assert!(
        exported["result"]["library"]["materials"]
            .get("冷杉木")
            .is_none(),
        "{exported}"
    );
    assert!(
        exported["result"]["library"]["materials"]["椴木"]["thicknesses"]
            .get("7")
            .is_none(),
        "{exported}"
    );
    let (_, bootstrap) = get_json_status(&service, "/v1/material-lab/bootstrap");
    assert!(
        bootstrap["result"]["materials"]["materials"]
            .get("冷杉木")
            .is_none(),
        "{bootstrap}"
    );

    // 没连这台机器时查不到冷杉木
    service.set_laser_connected(false);
    let (st, no_rec) = get_json_status(
        &service,
        "/api/ui/material-recommendation?material=%E5%86%B7%E6%9D%89%E6%9C%A8&thickness_mm=4&laser_mode=engrave&engraving_mode=raster",
    );
    assert_eq!(st, 400, "{no_rec}");
}

#[test]
fn machine_materials_api_validation_auth_404_and_also_update_library_atomicity() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    let db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open_memory().unwrap(),
    ));
    let service = lab_service(&temp)
        .with_runtime_path(runtime_dir)
        .with_runtime_db(db.clone());

    let valid_set = serde_json::json!({
        "action": "set_material_params",
        "target": "10.0.8.10:23",
        "material": "椴木",
        "thickness_mm": 3,
        "mode": "raster",
        "params": {"laser_max_power": 490, "feed_rate": 1600, "passes": 1}
    });

    // 1. 权限：局域网只读 / MCP 桥 / 网关被拒
    let (lan_st, lan_body) = service.dispatch_json(
        "POST",
        "/api/machines",
        &valid_set,
        laser_contracts::CallerContext::Lan {
            pairing_id: "pair-1".into(),
        },
    );
    assert_eq!(lan_st, 403, "{lan_body}");
    assert_eq!(lan_body["detail"]["error_code"], "lan_read_only");

    for ctx in [
        laser_contracts::CallerContext::McpBridge,
        laser_contracts::CallerContext::Gateway {
            session_id: "gw-1".into(),
        },
    ] {
        let (st, body) = service.dispatch_json("POST", "/api/machines", &valid_set, ctx);
        assert_eq!(st, 403, "{body}");
        assert_eq!(body["detail"]["error_code"], "machine_update_not_allowed");
    }

    // 2. 参数非法返回 400（早于 404）
    for bad in [
        serde_json::json!({"action": "set_material_params", "target": "", "material": "椴木", "thickness_mm": 3, "mode": "raster", "params": {"laser_max_power": 400, "feed_rate": 1200, "passes": 1}}),
        serde_json::json!({"action": "set_material_params", "target": "10.0.8.10:23", "material": "PVC板", "thickness_mm": 3, "mode": "raster", "params": {"laser_max_power": 400, "feed_rate": 1200, "passes": 1}}),
        serde_json::json!({"action": "set_material_params", "target": "10.0.8.10:23", "material": "木|板", "thickness_mm": 3, "mode": "raster", "params": {"laser_max_power": 400, "feed_rate": 1200, "passes": 1}}),
        serde_json::json!({"action": "set_material_params", "target": "10.0.8.10:23", "material": "椴木", "thickness_mm": 0, "mode": "raster", "params": {"laser_max_power": 400, "feed_rate": 1200, "passes": 1}}),
        serde_json::json!({"action": "set_material_params", "target": "10.0.8.10:23", "material": "椴木", "thickness_mm": "surface", "mode": "cut", "params": {"laser_max_power": 400, "feed_rate": 1200, "passes": 1}}),
        serde_json::json!({"action": "set_material_params", "target": "10.0.8.10:23", "material": "椴木", "thickness_mm": 3, "mode": "engrave", "params": {"laser_max_power": 400, "feed_rate": 1200, "passes": 1}}),
        serde_json::json!({"action": "set_material_params", "target": "10.0.8.10:23", "material": "椴木", "thickness_mm": 3, "mode": "raster", "params": {"laser_max_power": 1200, "feed_rate": 1200, "passes": 1}}),
        serde_json::json!({"action": "set_material_params", "target": "10.0.8.10:23", "material": "椴木", "thickness_mm": 3, "mode": "raster", "params": {"laser_max_power": 400, "feed_rate": 0, "passes": 1}}),
        serde_json::json!({"action": "set_material_params", "target": "10.0.8.10:23", "material": "椴木", "thickness_mm": 3, "mode": "raster", "params": {"laser_max_power": 400, "feed_rate": 1200, "passes": 0}}),
        serde_json::json!({"action": "set_material_params", "target": "10.0.8.10:23", "material": "椴木", "thickness_mm": 3, "mode": "raster", "params": {"laser_max_power": 400, "feed_rate": 1200, "passes": 1, "midtone_gamma": 1.2}}),
        serde_json::json!({"action": "set_material_params", "target": "10.0.8.10:23", "material": "椴木", "thickness_mm": 3, "mode": "photo", "params": {"laser_max_power": 400, "feed_rate": 1200, "passes": 1, "midtone_gamma": 3.5}}),
        serde_json::json!({"action": "set_material_params", "target": "10.0.8.10:23", "material": "椴木", "thickness_mm": 3, "mode": "raster", "params": {"laser_max_power": 400, "feed_rate": 1200, "passes": 1}, "source": "guess"}),
        serde_json::json!({"action": "set_material_params", "target": "10.0.8.10:23", "material": "椴木", "thickness_mm": 3, "mode": "raster", "params": {"laser_max_power": 400, "feed_rate": 1200, "passes": 1}, "also_update_library": "yes"}),
    ] {
        let (st, res) = post_status(&service, "/api/machines", &bad);
        assert_eq!(st, 400, "input={bad} -> {res}");
    }

    // 3. 未登记地址返回 404 machine_not_registered（且 also_update_library=true 时不写通用库）
    let mut missing_both = valid_set.clone();
    missing_both["also_update_library"] = serde_json::json!(true);
    let (st, missing_res) = post_status(&service, "/api/machines", &missing_both);
    assert_eq!(st, 404, "{missing_res}");
    assert_eq!(
        missing_res["detail"]["error_code"],
        "machine_not_registered"
    );
    assert_ne!(
        service.effective_material_library().unwrap().materials["椴木"].thicknesses["3"]
            .engrave
            .as_ref()
            .unwrap()
            .raster
            .as_ref()
            .unwrap()
            .laser_max_power,
        490
    );

    let (st, missing_clear) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({
            "action": "clear_material_params",
            "target": "10.0.8.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "raster"
        }),
    );
    assert_eq!(st, 404, "{missing_clear}");
    assert_eq!(
        missing_clear["detail"]["error_code"],
        "machine_not_registered"
    );

    // 4. 登记机器后，also_update_library=true 同时写机器与通用库，且 GET /api/machines 带 materials
    let m = register_test_machine(&service, "10.0.8.10", 23, "Bench-Both");
    let (st, saved) = post_status(&service, "/api/machines", &missing_both);
    assert_eq!(st, 200, "{saved}");
    assert_eq!(saved["result"]["library_updated"], true);
    assert_eq!(
        service.effective_material_library().unwrap().materials["椴木"].thicknesses["3"]
            .engrave
            .as_ref()
            .unwrap()
            .raster
            .as_ref()
            .unwrap()
            .laser_max_power,
        490
    );
    assert_eq!(
        db.lock()
            .unwrap()
            .export_material_library()
            .unwrap()
            .materials["椴木"]
            .thicknesses["3"]
            .engrave
            .as_ref()
            .unwrap()
            .raster
            .as_ref()
            .unwrap()
            .laser_max_power,
        490
    );
    let (_, list) = get_json_status(&service, "/api/machines");
    let entry = list["result"]["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == m.id)
        .unwrap();
    assert_eq!(entry["materials"]["椴木|3|raster"]["laser_max_power"], 490);

    // 5. 写通用库失败时整体报错 500，且机器名册不留半截
    std::fs::write(temp.path().join("materials.json"), "{corrupt").unwrap();
    let (st, failed_atomic) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({
            "action": "set_material_params",
            "target": "10.0.8.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "raster",
            "params": {"laser_max_power": 777, "feed_rate": 1999, "passes": 2},
            "also_update_library": true
        }),
    );
    assert_eq!(st, 500, "{failed_atomic}");
    let (_, list_after_fail) = get_json_status(&service, "/api/machines");
    assert_eq!(
        list_after_fail["result"]["machines"][0]["materials"]["椴木|3|raster"]["laser_max_power"],
        490,
        "写通用库失败时机器名册不得留下 777 半截"
    );

    // 6. 桌面会话开启后，无会话回环被拒，桌面会话放行
    let _ = service.desktop_session.set("session-mat".into());
    let (loop_st, loop_res) = service.dispatch_json(
        "POST",
        "/api/machines",
        &serde_json::json!({
            "action": "clear_material_params",
            "target": "10.0.8.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "raster"
        }),
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(loop_st, 403, "{loop_res}");
    assert_eq!(loop_res["detail"]["error_code"], "desktop_session_required");
    let (desk_st, desk_res) = service.dispatch_json(
        "POST",
        "/api/machines",
        &serde_json::json!({
            "action": "clear_material_params",
            "target": "10.0.8.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "raster"
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(desk_st, 200, "{desk_res}");
    assert_eq!(desk_res["result"]["removed"], true);
}

#[test]
fn material_lab_select_cell_save_to_library_machine_and_both() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    let service = lab_service(&temp).with_runtime_path(runtime_dir);

    let preview = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "laser_mode": "engrave",
            "engraving_mode": "raster",
            "rows": 3,
            "columns": 3,
            "power_min": 200,
            "power_max": 600,
            "speed_min": 1000,
            "speed_max": 2000
        }),
    );
    assert_eq!(preview["success"], true, "{preview}");
    let cal_id = preview["result"]["calibration_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 1. 非法 save_to 返回 400 invalid_save_to
    let (st, bad_save_to) = post_status(
        &service,
        "/api/material-lab/select-cell",
        &serde_json::json!({"calibration_id": cal_id, "cell_number": 1, "save_to": "cloud"}),
    );
    assert_eq!(st, 400, "{bad_save_to}");
    assert_eq!(bad_save_to["detail"]["error_code"], "invalid_save_to");

    // 2. 未登记机器时 save_to=machine 与 save_to=both 均 404 machine_not_registered，且不改通用库
    let orig_power =
        service.effective_material_library().unwrap().materials["椴木"].thicknesses["3"]
            .engrave
            .as_ref()
            .unwrap()
            .raster
            .as_ref()
            .unwrap()
            .laser_max_power;
    for mode in ["machine", "both"] {
        let (st, missing) = post_status(
            &service,
            "/api/material-lab/select-cell",
            &serde_json::json!({
                "calibration_id": cal_id,
                "cell_number": 9,
                "save_to": mode,
                "target": "10.0.9.99:23"
            }),
        );
        assert_eq!(st, 404, "{mode}: {missing}");
        assert_eq!(missing["detail"]["error_code"], "machine_not_registered");
    }
    assert_eq!(
        service.effective_material_library().unwrap().materials["椴木"].thicknesses["3"]
            .engrave
            .as_ref()
            .unwrap()
            .raster
            .as_ref()
            .unwrap()
            .laser_max_power,
        orig_power
    );

    // 3. 登记机器后：save_to=machine 只写机器（source=select_cell，带 calibration_id），不改通用库
    register_test_machine(&service, "10.0.9.10", 23, "Bench-Cell");
    let (st, to_machine) = post_status(
        &service,
        "/api/material-lab/select-cell",
        &serde_json::json!({
            "calibration_id": cal_id,
            "cell_number": 5,
            "save_to": "machine",
            "target": "10.0.9.10:23"
        }),
    );
    assert_eq!(st, 200, "{to_machine}");
    assert_eq!(to_machine["result"]["save_to"], "machine");
    assert_eq!(
        to_machine["result"]["machine"]["entry"]["laser_max_power"],
        400
    );
    assert_eq!(to_machine["result"]["machine"]["entry"]["feed_rate"], 1500);
    assert_eq!(
        to_machine["result"]["machine"]["entry"]["source"],
        "select_cell"
    );
    assert_eq!(
        to_machine["result"]["machine"]["entry"]["calibration_id"],
        cal_id
    );
    // 通用库未被改动
    assert_eq!(
        service.effective_material_library().unwrap().materials["椴木"].thicknesses["3"]
            .engrave
            .as_ref()
            .unwrap()
            .raster
            .as_ref()
            .unwrap()
            .laser_max_power,
        orig_power
    );

    // 4. save_to=both 同时写机器与通用库
    let (st, to_both) = post_status(
        &service,
        "/api/material-lab/select-cell",
        &serde_json::json!({
            "calibration_id": cal_id,
            "cell_number": 9,
            "save_to": "both",
            "target": "10.0.9.10:23"
        }),
    );
    assert_eq!(st, 200, "{to_both}");
    assert_eq!(to_both["result"]["save_to"], "both");
    assert_eq!(
        to_both["result"]["machine"]["entry"]["laser_max_power"],
        600
    );
    assert_eq!(to_both["result"]["machine"]["entry"]["feed_rate"], 2000);
    assert_eq!(
        to_both["result"]["machine"]["entry"]["source"],
        "select_cell"
    );
    assert_eq!(
        to_both["result"]["machine"]["entry"]["calibration_id"],
        cal_id
    );
    assert_eq!(
        service.effective_material_library().unwrap().materials["椴木"].thicknesses["3"]
            .engrave
            .as_ref()
            .unwrap()
            .raster
            .as_ref()
            .unwrap()
            .laser_max_power,
        600
    );

    // 5. 缺省 save_to（等价 library）：只写通用库，不动机器实测值
    let (st, to_lib) = post_status(
        &service,
        "/api/material-lab/select-cell",
        &serde_json::json!({
            "calibration_id": cal_id,
            "cell_number": 1
        }),
    );
    assert_eq!(st, 200, "{to_lib}");
    assert_eq!(
        service.effective_material_library().unwrap().materials["椴木"].thicknesses["3"]
            .engrave
            .as_ref()
            .unwrap()
            .raster
            .as_ref()
            .unwrap()
            .laser_max_power,
        200
    );
    let (_, list) = get_json_status(&service, "/api/machines");
    assert_eq!(
        list["result"]["machines"][0]["materials"]["椴木|3|raster"]["laser_max_power"], 600,
        "save_to=library 不应改写机器实测表"
    );
}

#[test]
fn machine_materials_follow_machine_across_ip_and_serial_change() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    let service = lab_service(&temp).with_runtime_path(runtime_dir);

    // 1. 机器 A 用旧 IP 登记并写入机器材料参数
    let m_old = register_test_machine(&service, "10.0.10.10", 23, "Bench-Mat-Follow");
    let (st, _) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({
            "action": "set_material_params",
            "target": "10.0.10.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "outline",
            "params": {"laser_max_power": 345, "feed_rate": 1850, "passes": 1},
            "source": "manual"
        }),
    );
    assert_eq!(st, 200);

    // 2. 同机器名换新 IP 与 USB 串口重新握手归并
    let m_new = register_test_machine(&service, "10.0.10.20", 23, "bench-mat-follow");
    assert_eq!(m_old.id, m_new.id);
    let serial_spec = laser_device::ConnectionSpec::Serial {
        port: "COM8".into(),
        baud_rate: 115_200,
    };
    let m_serial = service
        .register_machine_on_handshake(
            &serial_spec,
            &laser_device::DeviceIdentity {
                firmware: Some("FluidNC".into()),
                version: Some("v4.1.1".into()),
                machine_name: Some("Bench-Mat-Follow".into()),
            },
        )
        .unwrap();
    assert_eq!(m_old.id, m_serial.id);

    // 新 IP 与串口均查到同一份机器参数（各自连接后生效）
    for (spec, target) in [
        (
            laser_device::ConnectionSpec::Tcp {
                host: "10.0.10.20".into(),
                port: 23,
            },
            "10.0.10.20:23",
        ),
        (serial_spec.clone(), "COM8@115200"),
    ] {
        service.set_laser_connected_spec(&spec);
        let (st, rec) = get_json_status(
            &service,
            &format!(
                "/api/ui/material-recommendation?material=%E6%A4%B4%E6%9C%A8&thickness_mm=3&laser_mode=engrave&engraving_mode=outline&target={target}"
            ),
        );
        assert_eq!(st, 200, "{target}: {rec}");
        assert_eq!(rec["result"]["laser_max_power"], 345, "{target}: {rec}");
        assert_eq!(rec["result"]["feed_rate"], 1850, "{target}: {rec}");
        assert_eq!(rec["result"]["param_source"]["kind"], "machine");
        assert_eq!(
            rec["result"]["param_source"]["machine_name"],
            "Bench-Mat-Follow"
        );
    }

    // 3. 旧 IP 易主给另一台机器后，旧 IP 回到通用库，新 IP 仍保留机器 A 的参数
    let m_other = register_test_machine(&service, "10.0.10.10", 23, "Bench-Mat-Other");
    assert_ne!(m_other.id, m_old.id);
    let (_, rec_other) = get_json_status(
        &service,
        "/api/ui/material-recommendation?material=%E6%A4%B4%E6%9C%A8&thickness_mm=3&laser_mode=engrave&engraving_mode=outline&target=10.0.10.10:23",
    );
    assert_eq!(rec_other["result"]["param_source"]["kind"], "library");
    assert_ne!(rec_other["result"]["laser_max_power"], 345);
    service.set_laser_connected_spec(&laser_device::ConnectionSpec::Tcp {
        host: "10.0.10.20".into(),
        port: 23,
    });
    let (_, rec_still) = get_json_status(
        &service,
        "/api/ui/material-recommendation?material=%E6%A4%B4%E6%9C%A8&thickness_mm=3&laser_mode=engrave&engraving_mode=outline&target=10.0.10.20:23",
    );
    assert_eq!(rec_still["result"]["laser_max_power"], 345);
    assert_eq!(rec_still["result"]["param_source"]["kind"], "machine");
}

#[test]
fn machine_materials_draw_single_and_multilayer_use_photo_and_general_overlays() {
    use base64::Engine as _;

    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    let service = lab_service(&temp).with_runtime_path(runtime_dir);
    register_test_machine(&service, "10.0.11.10", 23, "Bench-Draw");

    for body in [
        serde_json::json!({
            "action": "set_material_params",
            "target": "10.0.11.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "photo",
            "params": {"laser_max_power": 320, "feed_rate": 2400, "passes": 1, "line_interval_mm": 0.1, "midtone_gamma": 1.35},
            "source": "test_card"
        }),
        serde_json::json!({
            "action": "set_material_params",
            "target": "10.0.11.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "outline",
            "params": {"laser_max_power": 430, "feed_rate": 1750, "passes": 1},
            "source": "manual"
        }),
        serde_json::json!({
            "action": "set_material_params",
            "target": "10.0.11.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "cut",
            "params": {"laser_max_power": 880, "feed_rate": 290, "passes": 2},
            "source": "select_cell"
        }),
    ] {
        let (st, res) = post_status(&service, "/api/machines", &body);
        assert_eq!(st, 200, "{res}");
    }

    let mut img = image::GrayImage::new(24, 24);
    for y in 0..24 {
        for x in 0..24 {
            let v = if (4..20).contains(&x) && (4..20).contains(&y) {
                80
            } else {
                255
            };
            img.put_pixel(x, y, image::Luma([v]));
        }
    }
    let mut png_bytes = Vec::new();
    image::DynamicImage::ImageLuma8(img)
        .write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    let data_url = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&png_bytes)
    );

    // 1. 画板单模式光栅：使用机器 photo 参数与 midtone_gamma
    let single_raster = post_json(
        &service,
        "/api/draw/preview",
        &serde_json::json!({
            "image_data_url": data_url,
            "material": "椴木",
            "thickness_mm": 3.0,
            "mode": "raster",
            "width_mm": 20.0,
            "connection_mode": "network",
            "network_host": "10.0.11.10",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(single_raster["success"], true, "{single_raster}");
    let art_single = &single_raster["result"]["artifacts"];
    assert_eq!(art_single["actual_params"]["laser_max_power"], 320.0);
    assert_eq!(art_single["actual_params"]["feed_rate"], 2400.0);
    assert_eq!(art_single["midtone_gamma"], 1.35);
    assert_eq!(art_single["midtone_gamma_source"], "machine");
    assert_eq!(art_single["param_source"]["kind"], "machine");
    assert_eq!(art_single["param_source"]["machine_name"], "Bench-Draw");

    // 2. 画板多图层（未手填各层参数）：image 用 photo，engrave(outline) 用 outline，cut 用 cut
    let scene = serde_json::json!({
        "elements": [
            {"id": "img-1", "type": "image", "x": 10, "y": 10, "width": 40, "height": 40, "isDeleted": false},
            {"id": "eng-1", "type": "rectangle", "x": 60, "y": 10, "width": 30, "height": 30, "strokeColor": "#000000", "backgroundColor": "transparent", "isDeleted": false},
            {"id": "cut-1", "type": "rectangle", "x": 0, "y": 0, "width": 100, "height": 60, "strokeColor": "#000000", "backgroundColor": "transparent", "isDeleted": false}
        ]
    });
    let layered = post_json(
        &service,
        "/api/draw/preview",
        &serde_json::json!({
            "image_data_url": data_url,
            "scene_json": scene,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 60.0,
            "connection_mode": "network",
            "network_host": "10.0.11.10",
            "network_telnet_port": 23,
            "layers": {
                "version": 1,
                "raster_image_data_url": data_url,
                "raster_frame": {"x": 10, "y": 10, "width": 40, "height": 40},
                "items": [
                    {"kind": "image", "element_ids": ["img-1"]},
                    {"kind": "engrave", "element_ids": ["eng-1"], "vector_style": "outline"},
                    {"kind": "cut", "element_ids": ["cut-1"]}
                ]
            }
        }),
    );
    assert_eq!(layered["success"], true, "{layered}");
    let art_layers = &layered["result"]["artifacts"];
    assert_eq!(art_layers["param_source"]["kind"], "machine");
    assert_eq!(art_layers["midtone_gamma"], 1.35);
    assert_eq!(art_layers["midtone_gamma_source"], "machine");
    let items = art_layers["layers"].as_array().unwrap();
    assert_eq!(items.len(), 3, "{items:?}");
    assert_eq!(items[0]["kind"], "image");
    assert_eq!(items[0]["power"], 320);
    assert_eq!(items[0]["feed_rate"], 2400);
    assert_eq!(items[0]["param_source"]["kind"], "machine");
    assert_eq!(items[1]["kind"], "engrave");
    assert_eq!(items[1]["power"], 430);
    assert_eq!(items[1]["feed_rate"], 1750);
    assert_eq!(items[1]["param_source"]["kind"], "machine");
    assert_eq!(items[2]["kind"], "cut");
    assert_eq!(items[2]["power"], 880);
    assert_eq!(items[2]["feed_rate"], 290);
    assert_eq!(items[2]["passes"], 2);
    assert_eq!(items[2]["param_source"]["kind"], "machine");
}

/// 按 `card_layout` JSON 合成一张用于接口集成测试的 JPEG 照片（可指定旋转 90°、镜像或裁掉右下定位块）。
fn synthesize_card_jpeg_from_layout(
    card_layout: &serde_json::Value,
    rotate_90: bool,
    mirror_x: bool,
    drop_br_fiducial: bool,
) -> (Vec<u8>, Vec<f64>) {
    let px_per_mm = 8.0_f64;
    let margin = 48_u32;
    let width_mm = card_layout["width_mm"].as_f64().unwrap();
    let height_mm = card_layout["height_mm"].as_f64().unwrap();
    let base_bg = 232.0_f64;
    let w = (width_mm * px_per_mm).round() as u32 + margin * 2;
    let h = (height_mm * px_per_mm).round() as u32 + margin * 2;
    let mut img = image::GrayImage::from_pixel(w, h, image::Luma([base_bg as u8]));

    let mut fill = |x_mm: f64, y_mm: f64, w_mm: f64, h_mm: f64, darkness: f64| {
        let val = (base_bg * (1.0 - darkness.clamp(0.0, 1.0)))
            .round()
            .clamp(0.0, 255.0) as u8;
        let x0 = (f64::from(margin) + x_mm * px_per_mm).round().max(0.0) as u32;
        let x1 = (f64::from(margin) + (x_mm + w_mm) * px_per_mm)
            .round()
            .min(f64::from(w)) as u32;
        let y0 = (f64::from(margin) + (height_mm - (y_mm + h_mm)) * px_per_mm)
            .round()
            .max(0.0) as u32;
        let y1 = (f64::from(margin) + (height_mm - y_mm) * px_per_mm)
            .round()
            .min(f64::from(h)) as u32;
        for y in y0..y1 {
            for x in x0..x1 {
                img.put_pixel(x, y, image::Luma([val]));
            }
        }
    };

    for fid in card_layout["fiducials"].as_array().unwrap() {
        if drop_br_fiducial && fid["corner"].as_str() == Some("bottom_right") {
            continue;
        }
        fill(
            fid["x_mm"].as_f64().unwrap(),
            fid["y_mm"].as_f64().unwrap(),
            fid["size_mm"].as_f64().unwrap(),
            fid["size_mm"].as_f64().unwrap(),
            0.86,
        );
    }
    let om = &card_layout["orientation_mark"];
    fill(
        om["x_mm"].as_f64().unwrap(),
        om["y_mm"].as_f64().unwrap(),
        om["size_mm"].as_f64().unwrap(),
        om["size_mm"].as_f64().unwrap(),
        0.86,
    );

    let gs = &card_layout["gray_strip"];
    let gs_y = gs["y_mm"].as_f64().unwrap();
    let gs_sw = gs["step_width_mm"].as_f64().unwrap();
    let gs_h = gs["height_mm"].as_f64().unwrap();
    for step in gs["steps"].as_array().unwrap() {
        let gray = step["gray"].as_u64().unwrap() as f64;
        let t = 1.0 - gray / 255.0;
        let d = 0.88 * t.powf(0.7);
        fill(step["x_mm"].as_f64().unwrap(), gs_y, gs_sw, gs_h, d);
    }

    let cells = card_layout["cells"].as_array().unwrap();
    let energies: Vec<f64> = cells
        .iter()
        .map(|c| c["power"].as_f64().unwrap() / c["speed"].as_f64().unwrap())
        .collect();
    let e_min = energies.iter().copied().fold(f64::INFINITY, f64::min);
    let e_max = energies.iter().copied().fold(0.0_f64, f64::max);
    let mut true_darkness = Vec::with_capacity(cells.len());
    for (cell, e) in cells.iter().zip(energies.iter()) {
        let norm = ((e - e_min) / (e_max - e_min).max(1e-9)).clamp(0.0, 1.0);
        let d = 0.18 + 0.77 * norm.powf(0.75);
        true_darkness.push(d);
        let sz = cell["size_mm"].as_f64().unwrap();
        fill(
            cell["x_mm"].as_f64().unwrap(),
            cell["y_mm"].as_f64().unwrap(),
            sz,
            sz,
            d,
        );
    }

    if rotate_90 {
        img = image::imageops::rotate90(&img);
    }
    if mirror_x {
        img = image::imageops::flip_horizontal(&img);
    }

    let rgb = image::DynamicImage::ImageLuma8(img).to_rgb8();
    let mut bytes = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 88);
    enc.encode_image(&rgb).unwrap();
    (bytes, true_darkness)
}

#[test]
fn test_card_read_api_rejects_path_traversal_non_card_and_heic() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    let uploads_dir = temp.path().join("uploads");
    let gen_dir = temp.path().join("gen");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    std::fs::create_dir_all(&uploads_dir).unwrap();
    std::fs::create_dir_all(&gen_dir).unwrap();

    let mut settings = test_loopback_settings();
    settings.material_params_file = Some(temp.path().join("materials.json").display().to_string());
    let service = ApiService::new(settings, laser_contracts::builtin_material_library())
        .with_runtime_path(runtime_dir)
        .with_upload_root(uploads_dir.clone())
        .with_generated_root(gen_dir.clone())
        .with_preview_roots(vec![uploads_dir.clone(), gen_dir]);

    // 1. 分别生成普通矩阵与综合测试卡
    let matrix_rec = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "matrix",
            "rows": 3,
            "columns": 3
        }),
    );
    assert_eq!(matrix_rec["success"], true, "{matrix_rec}");
    let matrix_id = matrix_rec["result"]["calibration_id"].as_str().unwrap();

    let card_rec = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "card"
        }),
    );
    assert_eq!(card_rec["success"], true, "{card_rec}");
    let card_id = card_rec["result"]["calibration_id"].as_str().unwrap();
    let card_layout = &card_rec["result"]["card_layout"];

    let (valid_jpg, _) = synthesize_card_jpeg_from_layout(card_layout, false, false, false);
    let outside_jpg = temp.path().join("outside.jpg");
    std::fs::write(&outside_jpg, &valid_jpg).unwrap();
    std::fs::write(uploads_dir.join("inside.jpg"), &valid_jpg).unwrap();
    std::fs::write(uploads_dir.join("note.gcode"), b"G0 X0 Y0\n").unwrap();
    std::fs::write(
        uploads_dir.join("phone.heic"),
        b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00mif1heic",
    )
    .unwrap();
    std::fs::write(
        uploads_dir.join("disguised_heic.jpg"),
        b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00mif1heic",
    )
    .unwrap();

    // 2. 缺参、不存在与非 card 标定记录
    let (st, _) = post_status(
        &service,
        "/api/material-lab/read-card",
        &serde_json::json!({}),
    );
    assert_eq!(st, 400);

    let (st, missing) = post_status(
        &service,
        "/api/material-lab/read-card",
        &serde_json::json!({"calibration_id": "cal-nonexistent", "image_file": "inside.jpg"}),
    );
    assert_eq!(st, 404, "{missing}");
    assert_eq!(missing["detail"]["error_code"], "calibration_missing");

    let (st, non_card) = post_status(
        &service,
        "/api/material-lab/read-card",
        &serde_json::json!({"calibration_id": matrix_id, "image_file": "inside.jpg"}),
    );
    assert_eq!(st, 400, "{non_card}");
    assert_eq!(non_card["detail"]["error_code"], "not_a_test_card");

    // 3. 路径越界（..、反斜杠、绝对路径、盘符、符号链接越界）一律 400 invalid_image_path
    let abs_outside = outside_jpg.to_string_lossy().into_owned();
    let abs_inside = uploads_dir
        .join("inside.jpg")
        .to_string_lossy()
        .into_owned();
    for bad_path in [
        "../outside.jpg",
        "..\\outside.jpg",
        "sub/../../outside.jpg",
        "/etc/passwd",
        abs_outside.as_str(),
        abs_inside.as_str(),
        "C:\\outside.jpg",
    ] {
        let (st, res) = post_status(
            &service,
            "/api/material-lab/read-card",
            &serde_json::json!({"calibration_id": card_id, "image_file": bad_path}),
        );
        assert_eq!(st, 400, "path={bad_path} res={res}");
        assert_eq!(
            res["detail"]["error_code"], "invalid_image_path",
            "path={bad_path} res={res}"
        );
    }

    #[cfg(unix)]
    {
        let escape_link = uploads_dir.join("escape_link.jpg");
        std::os::unix::fs::symlink(&outside_jpg, &escape_link).unwrap();
        let (st, res) = post_status(
            &service,
            "/api/material-lab/read-card",
            &serde_json::json!({"calibration_id": card_id, "image_file": "escape_link.jpg"}),
        );
        assert_eq!(st, 400, "{res}");
        assert_eq!(res["detail"]["error_code"], "invalid_image_path");
    }

    // 4. 不存在文件 404、非图片与 HEIC 400 card_image_unsupported
    let (st, not_found) = post_status(
        &service,
        "/api/material-lab/read-card",
        &serde_json::json!({"calibration_id": card_id, "image_file": "missing.jpg"}),
    );
    assert_eq!(st, 404, "{not_found}");
    assert_eq!(not_found["detail"]["error_code"], "image_not_found");

    for heic_name in ["phone.heic", "disguised_heic.jpg"] {
        let (st, res) = post_status(
            &service,
            "/api/material-lab/read-card",
            &serde_json::json!({"calibration_id": card_id, "image_file": heic_name}),
        );
        assert_eq!(st, 400, "{heic_name}: {res}");
        assert_eq!(res["detail"]["error_code"], "card_image_unsupported");
        assert!(
            res["result"].as_str().unwrap().contains("JPG"),
            "{heic_name}: {res}"
        );
    }
    let (st, gcode_img) = post_status(
        &service,
        "/api/material-lab/read-card",
        &serde_json::json!({"calibration_id": card_id, "image_file": "note.gcode"}),
    );
    assert_eq!(st, 400, "{gcode_img}");
    assert_eq!(gcode_img["detail"]["error_code"], "card_image_unsupported");

    // 5. 镜像与裁掉定位块的错误码透传
    let (mirrored_jpg, _) = synthesize_card_jpeg_from_layout(card_layout, false, true, false);
    std::fs::write(uploads_dir.join("mirrored.jpg"), &mirrored_jpg).unwrap();
    let (st, mirrored_res) = post_status(
        &service,
        "/api/material-lab/read-card",
        &serde_json::json!({"calibration_id": card_id, "image_file": "mirrored.jpg"}),
    );
    assert_eq!(st, 400, "{mirrored_res}");
    assert_eq!(mirrored_res["detail"]["error_code"], "card_mirrored");

    let (cropped_jpg, _) = synthesize_card_jpeg_from_layout(card_layout, false, false, true);
    std::fs::write(uploads_dir.join("cropped.jpg"), &cropped_jpg).unwrap();
    let (st, cropped_res) = post_status(
        &service,
        "/api/material-lab/read-card",
        &serde_json::json!({"calibration_id": card_id, "image_file": "cropped.jpg"}),
    );
    assert_eq!(st, 400, "{cropped_res}");
    assert_eq!(
        cropped_res["detail"]["error_code"],
        "card_fiducials_not_found"
    );
}

#[test]
fn test_card_read_api_succeeds_writes_rectified_png_and_card_reading_without_mutating_materials_or_machines()
 {
    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    let uploads_dir = temp.path().join("uploads");
    let gen_dir = temp.path().join("gen");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    std::fs::create_dir_all(&uploads_dir).unwrap();
    std::fs::create_dir_all(&gen_dir).unwrap();

    let mut settings = test_loopback_settings();
    settings.material_params_file = Some(temp.path().join("materials.json").display().to_string());
    let service = ApiService::new(settings, laser_contracts::builtin_material_library())
        .with_runtime_path(runtime_dir)
        .with_upload_root(uploads_dir.clone())
        .with_generated_root(gen_dir.clone())
        .with_preview_roots(vec![uploads_dir, gen_dir.clone()]);

    register_test_machine(&service, "10.0.12.10", 23, "Bench-CardRead");

    // 读卡前快照通用材料库与机器名册
    let (_, lib_before) = get_json_status(&service, "/api/material-lab/export");
    let (_, machines_before) = get_json_status(&service, "/api/machines");

    // 1. 生成综合测试卡
    let card_rec = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "card"
        }),
    );
    assert_eq!(card_rec["success"], true, "{card_rec}");
    let cal_id = card_rec["result"]["calibration_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let orig_sha = card_rec["result"]["gcode_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let card_layout = &card_rec["result"]["card_layout"];

    // 2. 合成旋转 90° 的照片并经现有 /api/upload 上传
    let (photo_bytes, true_darkness) =
        synthesize_card_jpeg_from_layout(card_layout, true, false, false);
    let uploaded = post_json(
        &service,
        "/api/upload",
        &serde_json::json!({
            "filename": "card_photo.jpg",
            "content_base64": base64::engine::general_purpose::STANDARD.encode(&photo_bytes)
        }),
    );
    assert_eq!(uploaded["success"], true, "{uploaded}");
    let image_file = uploaded["result"]["file_path"].as_str().unwrap().to_owned();

    // 3. 经 POST /api/material-lab/read-card 读卡（并验证局域网已配对客户端允许读卡）
    assert!(!is_reference_data_write(
        "POST",
        "/api/material-lab/read-card",
        b"{}"
    ));
    let (st, read_res) = service.dispatch_json(
        "POST",
        "/api/material-lab/read-card",
        &serde_json::json!({
            "calibration_id": cal_id,
            "image_file": image_file
        }),
        laser_contracts::CallerContext::Lan {
            pairing_id: "phone-pair-1".to_owned(),
        },
    );
    assert_eq!(st, 200, "{read_res}");
    assert_eq!(read_res["success"], true, "{read_res}");
    let r = &read_res["result"];
    assert_eq!(r["calibration_id"], cal_id);
    assert_eq!(r["material"], "椴木");
    assert_eq!(r["thickness_mm"], 3.0);

    // 摆正图已落盘到生成目录且可经 /preview 取回有效 PNG
    let rect_file = r["rectified_image_file"].as_str().unwrap();
    assert!(rect_file.starts_with(&cal_id), "{rect_file}");
    assert!(rect_file.ends_with(".png"), "{rect_file}");
    let rect_path = gen_dir.join(rect_file);
    assert!(rect_path.is_file(), "摆正图未落盘: {}", rect_path.display());
    let rect_png = std::fs::read(&rect_path).unwrap();
    assert!(rect_png.starts_with(b"\x89PNG\r\n\x1a\n"));
    let preview_req = format!("GET /preview?path={rect_file} HTTP/1.1\r\nHost: localhost\r\n\r\n");
    let preview_resp = service.handle_http(preview_req.as_bytes());
    let preview_head = String::from_utf8_lossy(&preview_resp[..preview_resp.len().min(200)]);
    assert!(
        preview_head.starts_with("HTTP/1.1 200 OK"),
        "{preview_head}"
    );
    assert!(
        preview_head.contains("Content-Type: image/png"),
        "{preview_head}"
    );

    // 每格深浅误差 ≤ 0.05、灰阶条 10 级、推荐与中间调齐全
    let cells = r["cells"].as_array().unwrap();
    assert_eq!(cells.len(), true_darkness.len());
    for (cell, &truth) in cells.iter().zip(true_darkness.iter()) {
        let got = cell["darkness"].as_f64().unwrap();
        assert!(
            (got - truth).abs() <= 0.05,
            "cell #{} got={got:.4} truth={truth:.4}",
            cell["cell_number"]
        );
        assert_eq!(cell["uneven"], false);
    }
    assert_eq!(r["gray_strip"].as_array().unwrap().len(), 10);
    assert!(
        r["recommendations"]["raster"]["laser_max_power"]
            .as_i64()
            .unwrap()
            > 0
    );
    assert!(
        r["recommendations"]["raster"]["feed_rate"]
            .as_i64()
            .unwrap()
            > 0
    );
    assert_eq!(r["recommendations"]["raster"]["passes"], 1);
    assert_eq!(r["recommendations"]["raster"]["met_target"], true);
    assert_eq!(r["recommendations"]["photo"]["met_target"], true);
    let gamma = r["recommendations"]["photo"]["midtone_gamma"]
        .as_f64()
        .expect("应返回 midtone_gamma");
    assert!((0.65..=0.75).contains(&gamma), "gamma={gamma}");
    assert!(
        r["quality"]["midtone_note"]
            .as_str()
            .unwrap()
            .contains("灰阶条的功率 / 速度")
    );

    // 4. card_reading 已写回标定记录，原有 status 与 gcode_sha256 不变
    let status = post_json(
        &service,
        "/api/material-lab/status",
        &serde_json::json!({"calibration_id": cal_id}),
    );
    assert_eq!(status["success"], true, "{status}");
    assert_eq!(status["result"]["status"], "prepared");
    assert_eq!(status["result"]["gcode_sha256"], orig_sha);
    assert_eq!(
        status["result"]["card_reading"]["rectified_image_file"],
        rect_file
    );

    // 4b. 用另一张照片重读同一标定记录时，card_reading 更新为最新一次结果
    let (photo_upright, _) = synthesize_card_jpeg_from_layout(card_layout, false, false, false);
    let uploaded2 = post_json(
        &service,
        "/api/upload",
        &serde_json::json!({
            "filename": "card_photo_2.jpg",
            "content_base64": base64::engine::general_purpose::STANDARD.encode(&photo_upright)
        }),
    );
    assert_eq!(uploaded2["success"], true, "{uploaded2}");
    let image_file2 = uploaded2["result"]["file_path"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st2, read_res2) = post_status(
        &service,
        "/api/material-lab/read-card",
        &serde_json::json!({
            "calibration_id": cal_id,
            "image_file": image_file2
        }),
    );
    assert_eq!(st2, 200, "{read_res2}");
    let status2 = post_json(
        &service,
        "/api/material-lab/status",
        &serde_json::json!({"calibration_id": cal_id}),
    );
    assert_eq!(
        status2["result"]["card_reading"]["source_image_file"],
        image_file2
    );

    // 5. 读卡绝不修改通用材料库与机器名册参数
    let (_, lib_after) = get_json_status(&service, "/api/material-lab/export");
    let (_, machines_after) = get_json_status(&service, "/api/machines");
    assert_eq!(lib_after, lib_before, "读卡不得修改通用材料库");
    assert_eq!(
        machines_after, machines_before,
        "读卡不得修改机器名册或机器材料参数"
    );
}

#[test]
fn test_card_read_api_outputs_met_target_false_when_cells_too_light() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    let uploads_dir = temp.path().join("uploads");
    let gen_dir = temp.path().join("gen");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    std::fs::create_dir_all(&uploads_dir).unwrap();
    std::fs::create_dir_all(&gen_dir).unwrap();

    let mut settings = test_loopback_settings();
    settings.material_params_file = Some(temp.path().join("materials.json").display().to_string());
    let service = ApiService::new(settings, laser_contracts::builtin_material_library())
        .with_runtime_path(runtime_dir)
        .with_upload_root(uploads_dir.clone())
        .with_generated_root(gen_dir.clone())
        .with_preview_roots(vec![uploads_dir.clone(), gen_dir]);

    let card_rec = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "card"
        }),
    );
    assert_eq!(card_rec["success"], true, "{card_rec}");
    let cal_id = card_rec["result"]["calibration_id"].as_str().unwrap();
    let card_layout = &card_rec["result"]["card_layout"];

    // 合成定位标记清晰但所有单元格偏浅（最高深浅约 0.45，远低于 0.70 / 0.85 门槛）的测试卡照片
    let width_mm = card_layout["width_mm"].as_f64().unwrap();
    let height_mm = card_layout["height_mm"].as_f64().unwrap();
    let px_per_mm = 10.0_f64;
    let margin_px = 50_u32;
    let card_w = (width_mm * px_per_mm).round() as u32;
    let card_h = (height_mm * px_per_mm).round() as u32;
    let bg = 215.0_f64;
    let mut img = image::GrayImage::from_pixel(
        card_w + margin_px * 2,
        card_h + margin_px * 2,
        image::Luma([bg as u8]),
    );
    let mut fill = |x_mm: f64, y_mm: f64, w_mm: f64, h_mm: f64, darkness: f64| {
        let luma = (bg * (1.0 - darkness.clamp(0.0, 1.0))).round() as u8;
        let x0 = margin_px + (x_mm * px_per_mm).floor() as u32;
        let x1 = margin_px + ((x_mm + w_mm) * px_per_mm).ceil() as u32;
        let y0 = margin_px + ((height_mm - (y_mm + h_mm)) * px_per_mm).floor() as u32;
        let y1 = margin_px + ((height_mm - y_mm) * px_per_mm).ceil() as u32;
        for py in y0..y1.min(img.height()) {
            for px in x0..x1.min(img.width()) {
                img.put_pixel(px, py, image::Luma([luma]));
            }
        }
    };
    for fid in card_layout["fiducials"].as_array().unwrap() {
        fill(
            fid["x_mm"].as_f64().unwrap(),
            fid["y_mm"].as_f64().unwrap(),
            fid["size_mm"].as_f64().unwrap(),
            fid["size_mm"].as_f64().unwrap(),
            0.86,
        );
    }
    let om = &card_layout["orientation_mark"];
    fill(
        om["x_mm"].as_f64().unwrap(),
        om["y_mm"].as_f64().unwrap(),
        om["size_mm"].as_f64().unwrap(),
        om["size_mm"].as_f64().unwrap(),
        0.86,
    );
    for (idx, cell) in card_layout["cells"].as_array().unwrap().iter().enumerate() {
        let sz = cell["size_mm"].as_f64().unwrap();
        let d = 0.12 + 0.30 * (idx as f64 / 24.0);
        fill(
            cell["x_mm"].as_f64().unwrap(),
            cell["y_mm"].as_f64().unwrap(),
            sz,
            sz,
            d,
        );
    }
    let rgb = image::DynamicImage::ImageLuma8(img).to_rgb8();
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 90)
        .encode_image(&rgb)
        .unwrap();
    std::fs::write(uploads_dir.join("light_card.jpg"), &bytes).unwrap();

    let (st, res) = post_status(
        &service,
        "/api/material-lab/read-card",
        &serde_json::json!({"calibration_id": cal_id, "image_file": "light_card.jpg"}),
    );
    assert_eq!(st, 200, "{res}");
    assert_eq!(
        res["result"]["recommendations"]["raster"]["met_target"],
        false
    );
    assert_eq!(
        res["result"]["recommendations"]["photo"]["met_target"],
        false
    );
}

#[test]
fn test_material_lab_calibrations_list_filters_sorts_limits_and_allows_paired_lan() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    let uploads_dir = temp.path().join("uploads");
    let gen_dir = temp.path().join("gen");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    std::fs::create_dir_all(&uploads_dir).unwrap();
    std::fs::create_dir_all(&gen_dir).unwrap();

    let db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open(runtime_dir.join("runtime.db")).unwrap(),
    ));
    let auth = std::sync::Arc::new(crate::AuthManager::new());
    let challenge = auth.issue_code(crate::unix_seconds()).unwrap();
    let (lan_token, _) = auth
        .pair("192.168.1.99", &challenge.code, crate::unix_seconds())
        .unwrap();

    let mut settings = test_loopback_settings();
    settings.material_params_file = Some(temp.path().join("materials.json").display().to_string());
    let service = ApiService::new(settings, laser_contracts::builtin_material_library())
        .with_runtime_path(runtime_dir)
        .with_store(db.clone())
        .with_runtime_db(db)
        .with_auth(auth)
        .with_upload_root(uploads_dir.clone())
        .with_generated_root(gen_dir.clone())
        .with_preview_roots(vec![uploads_dir.clone(), gen_dir]);

    // 1. 无记录时返回空数组
    let (st, empty_res) = get_json_status(
        &service,
        "/api/material-lab/calibrations?test_type=card&limit=10",
    );
    assert_eq!(st, 200, "{empty_res}");
    assert_eq!(empty_res["success"], true);
    assert_eq!(empty_res["result"]["calibrations"], serde_json::json!([]));

    // 2. 混合生成普通矩阵、线距测试与 3 张综合测试卡（含 1 张表面通用）
    let matrix_res = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "test_type": "matrix", "rows": 2, "columns": 2}),
    );
    assert_eq!(matrix_res["success"], true, "{matrix_res}");

    let interval_res = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "test_type": "interval", "columns": 3}),
    );
    assert_eq!(interval_res["success"], true, "{interval_res}");

    let card1 = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "test_type": "card"}),
    );
    let card2 = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "牛皮纸", "thickness_mm": 1, "surface": true, "test_type": "card"}),
    );
    let card3 = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 5, "test_type": "card"}),
    );
    for r in [&card1, &card2, &card3] {
        assert_eq!(r["success"], true, "{r}");
    }
    let id1 = card1["result"]["calibration_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let id2 = card2["result"]["calibration_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let id3 = card3["result"]["calibration_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 对 card1 执行一次读卡，验证 has_card_reading 会变成 true
    let (jpg, _) =
        synthesize_card_jpeg_from_layout(&card1["result"]["card_layout"], false, false, false);
    std::fs::write(uploads_dir.join("card1.jpg"), &jpg).unwrap();
    let (st, read_res) = post_status(
        &service,
        "/api/material-lab/read-card",
        &serde_json::json!({"calibration_id": id1, "image_file": "card1.jpg"}),
    );
    assert_eq!(st, 200, "{read_res}");

    // 3. test_type=card 只返回 3 张综合测试卡、按最新在前倒序、不含重字段
    let (st, list_res) = get_json_status(
        &service,
        "/api/material-lab/calibrations?test_type=card&limit=10",
    );
    assert_eq!(st, 200, "{list_res}");
    let items = list_res["result"]["calibrations"].as_array().unwrap();
    assert_eq!(items.len(), 3, "{list_res}");
    let ids: Vec<&str> = items
        .iter()
        .map(|it| it["calibration_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![id3.as_str(), id2.as_str(), id1.as_str()]);

    // 检查摘要字段完备且不含 G-code / 布局 / cells / card_reading
    assert_eq!(items[0]["material"], "椴木");
    assert_eq!(items[0]["thickness_mm"], 5.0);
    assert_eq!(items[0]["surface_entry"], false);
    assert_eq!(items[0]["test_type"], "card");
    assert_eq!(items[0]["status"], "prepared");
    assert_eq!(items[0]["has_card_reading"], false);
    assert!(items[0]["created_at"].as_u64().unwrap() > 0);
    for heavy_key in [
        "gcode_file",
        "gcode_sha256",
        "cells",
        "card_layout",
        "card_reading",
        "confirmation_snapshot",
    ] {
        assert!(
            items[0].get(heavy_key).is_none(),
            "摘要不得包含大字段 {heavy_key}"
        );
    }
    assert_eq!(items[1]["surface_entry"], true);
    assert_eq!(items[2]["has_card_reading"], true);

    // 4. limit 截断上限与省略 test_type 返回全部类型
    let (st, lim_res) = get_json_status(
        &service,
        "/api/material-lab/calibrations?test_type=card&limit=2",
    );
    assert_eq!(st, 200, "{lim_res}");
    let lim_items = lim_res["result"]["calibrations"].as_array().unwrap();
    assert_eq!(lim_items.len(), 2);
    assert_eq!(lim_items[0]["calibration_id"], id3);
    assert_eq!(lim_items[1]["calibration_id"], id2);

    let (st, all_res) = get_json_status(&service, "/api/material-lab/calibrations");
    assert_eq!(st, 200, "{all_res}");
    assert_eq!(
        all_res["result"]["calibrations"].as_array().unwrap().len(),
        5
    );

    // 5. 非法参数返回 400
    let (st, bad_type) =
        get_json_status(&service, "/api/material-lab/calibrations?test_type=unknown");
    assert_eq!(st, 400, "{bad_type}");
    assert_eq!(bad_type["detail"]["error_code"], "invalid_test_type");

    for bad_lim in ["0", "51", "abc"] {
        let (st, res) = get_json_status(
            &service,
            &format!("/api/material-lab/calibrations?limit={bad_lim}"),
        );
        assert_eq!(st, 400, "limit={bad_lim}: {res}");
        assert_eq!(res["detail"]["error_code"], "invalid_limit");
    }

    // 6. 局域网鉴权：未配对 401，已配对 Bearer 可读
    let unauth_req = b"GET /api/material-lab/calibrations?test_type=card&limit=10 HTTP/1.1\r\nHost: 192.168.1.10:9666\r\n\r\n";
    let unauth_resp = service.handle_http_from(unauth_req, false, "192.168.1.99", None);
    assert!(
        String::from_utf8_lossy(&unauth_resp).starts_with("HTTP/1.1 401"),
        "未鉴权局域网请求应返回 401"
    );

    let lan_req = format!(
        "GET /api/material-lab/calibrations?test_type=card&limit=10 HTTP/1.1\r\nHost: 192.168.1.10:9666\r\nAuthorization: Bearer {lan_token}\r\n\r\n"
    );
    let lan_resp = service.handle_http_from(lan_req.as_bytes(), false, "192.168.1.99", None);
    let lan_text = String::from_utf8_lossy(&lan_resp);
    assert!(lan_text.starts_with("HTTP/1.1 200 OK"), "{lan_text}");
    assert!(lan_text.contains(&id3), "{lan_text}");
}

#[test]
fn test_material_lab_calibrations_list_memory_fallback_without_store() {
    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("gen");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_generated_root(gen_dir);

    let (st, empty) = get_json_status(&service, "/api/material-lab/calibrations?test_type=card");
    assert_eq!(st, 200, "{empty}");
    assert_eq!(empty["result"]["calibrations"], serde_json::json!([]));

    let c1 = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "test_type": "card"}),
    );
    assert_eq!(c1["success"], true, "{c1}");
    let (st, list) = get_json_status(&service, "/api/material-lab/calibrations?test_type=card");
    assert_eq!(st, 200, "{list}");
    assert_eq!(list["result"]["calibrations"].as_array().unwrap().len(), 1);
    assert_eq!(
        list["result"]["calibrations"][0]["calibration_id"],
        c1["result"]["calibration_id"]
    );
}

#[test]
fn f3_machine_partial_thickness_mode_falls_back_to_library_with_accurate_param_source() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    let service = lab_service(&temp).with_runtime_path(runtime_dir);

    // 通用库建立一种只有 3 mm 的新材料（raster/outline/cut 齐全）
    for (laser_mode, engraving_mode, power, feed) in [
        ("engrave", Some("raster"), 410, 1800),
        ("engrave", Some("outline"), 360, 1600),
        ("cut", None, 820, 300),
    ] {
        let mut body = serde_json::json!({
            "action": "save",
            "material": "枫木板",
            "thickness_mm": 3,
            "laser_mode": laser_mode,
            "laser_max_power": power,
            "feed_rate": feed,
            "passes": 1
        });
        if let Some(em) = engraving_mode {
            body["engraving_mode"] = serde_json::json!(em);
        }
        let saved = post_json(&service, "/api/material-lab/manage", &body);
        assert_eq!(saved["success"], true, "{saved}");
    }

    let spec = laser_device::ConnectionSpec::Tcp {
        host: "10.0.14.10".into(),
        port: 23,
    };
    let _m = register_test_machine(&service, "10.0.14.10", 23, "Bench-Partial");
    service.set_laser_connected_spec(&spec);

    // 机器只存 5 mm raster 与 7 mm cut
    for (thick, mode, power, feed) in [(5.0, "raster", 520, 1500), (7.0, "cut", 900, 220)] {
        let (st, res) = post_status(
            &service,
            "/api/machines",
            &serde_json::json!({
                "action": "set_material_params",
                "target": "10.0.14.10:23",
                "material": "枫木板",
                "thickness_mm": thick,
                "mode": mode,
                "params": {"laser_max_power": power, "feed_rate": feed, "passes": 1},
                "source": "manual"
            }),
        );
        assert_eq!(st, 200, "{res}");
    }

    // 1. 5 mm outline：回退通用库最近厚度 3 mm，且 param_source 标 library（不 400）
    let (st_out, rec_out) = get_json_status(
        &service,
        "/api/ui/material-recommendation?material=%E6%9E%AB%E6%9C%A8%E6%9D%BF&thickness_mm=5&laser_mode=engrave&engraving_mode=outline&target=10.0.14.10:23",
    );
    assert_eq!(st_out, 200, "5mm outline 不应 400: {rec_out}");
    assert_eq!(rec_out["result"]["matched_thickness_mm"], 3.0);
    assert_eq!(rec_out["result"]["laser_max_power"], 360);
    assert_eq!(rec_out["result"]["param_source"]["kind"], "library");

    // 2. 7 mm raster：跳过只有 cut 的 7 mm，命中机器的 5 mm raster 并标 machine；7 mm outline 命中通用库 3 mm 并标 library
    let (st_7r, rec_7r) = get_json_status(
        &service,
        "/api/ui/material-recommendation?material=%E6%9E%AB%E6%9C%A8%E6%9D%BF&thickness_mm=7&laser_mode=engrave&engraving_mode=raster&target=10.0.14.10:23",
    );
    assert_eq!(st_7r, 200, "7mm raster 不应 400: {rec_7r}");
    assert_eq!(rec_7r["result"]["matched_thickness_mm"], 5.0);
    assert_eq!(rec_7r["result"]["laser_max_power"], 520);
    assert_eq!(rec_7r["result"]["param_source"]["kind"], "machine");

    let (st_7o, rec_7o) = get_json_status(
        &service,
        "/api/ui/material-recommendation?material=%E6%9E%AB%E6%9C%A8%E6%9D%BF&thickness_mm=7&laser_mode=engrave&engraving_mode=outline&target=10.0.14.10:23",
    );
    assert_eq!(st_7o, 200, "7mm outline 不应 400: {rec_7o}");
    assert_eq!(rec_7o["result"]["matched_thickness_mm"], 3.0);
    assert_eq!(rec_7o["result"]["laser_max_power"], 360);
    assert_eq!(rec_7o["result"]["param_source"]["kind"], "library");

    // 3. 5 mm cut：仍严格要求精确厚度 -> 404/400 无推荐
    let (st_5c, _) = get_json_status(
        &service,
        "/api/ui/material-recommendation?material=%E6%9E%AB%E6%9C%A8%E6%9D%BF&thickness_mm=5&laser_mode=cut&target=10.0.14.10:23",
    );
    assert_ne!(st_5c, 200, "切割不得跨厚度回退");
}

#[test]
fn f6_disconnected_machine_falls_back_to_library_and_default_laser_class() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    let service = lab_service(&temp).with_runtime_path(runtime_dir);
    let font_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/fonts/geometry.ttf"
    );

    let spec_a = laser_device::ConnectionSpec::Tcp {
        host: "10.0.15.10".into(),
        port: 23,
    };
    let spec_b = laser_device::ConnectionSpec::Tcp {
        host: "10.0.15.20".into(),
        port: 23,
    };
    let _ma = register_test_machine(&service, "10.0.15.10", 23, "Bench-Disc-A");
    let _mb = register_test_machine(&service, "10.0.15.20", 23, "Bench-Disc-B");
    service.set_laser_connected_spec(&spec_a);
    service.remember_verified_connection(&spec_a);

    let (st, _) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({
            "action": "set_material_params",
            "target": "10.0.15.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "raster",
            "params": {"laser_max_power": 666, "feed_rate": 1666, "passes": 1},
            "source": "test_card"
        }),
    );
    assert_eq!(st, 200);
    let (st_lc, _) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({
            "action": "set_laser_class",
            "target": "10.0.15.10:23",
            "laser_class": "co2"
        }),
    );
    assert_eq!(st_lc, 200);

    // 1. 已连接 A 时：推荐、文字预览与测试卡均使用 A 的实测值与 co2
    let (st, rec_conn) = get_json_status(
        &service,
        "/api/ui/material-recommendation?material=%E6%A4%B4%E6%9C%A8&thickness_mm=3&laser_mode=engrave&engraving_mode=raster&target=10.0.15.10:23",
    );
    assert_eq!(st, 200, "{rec_conn}");
    assert_eq!(rec_conn["result"]["laser_max_power"], 666);
    assert_eq!(rec_conn["result"]["param_source"]["kind"], "machine");

    // 2. 断开连接（verified_connection 仍指向 A）：推荐、文字预览与测试卡均回退通用库 / default
    service.set_laser_connected(false);
    let (st, rec_disc) = get_json_status(
        &service,
        "/api/ui/material-recommendation?material=%E6%A4%B4%E6%9C%A8&thickness_mm=3&laser_mode=engrave&engraving_mode=raster&target=10.0.15.10:23",
    );
    assert_eq!(st, 200, "{rec_disc}");
    assert_ne!(
        rec_disc["result"]["laser_max_power"], 666,
        "未连机器时不得叠加旧机器实测功率: {rec_disc}"
    );
    assert_eq!(rec_disc["result"]["param_source"]["kind"], "library");

    let text_disc = post_json(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "A",
            "font_path": font_path,
            "material": "椴木",
            "thickness_mm": 3,
            "text_fill": "fill"
        }),
    );
    assert_eq!(text_disc["success"], true, "{text_disc}");
    assert_ne!(
        text_disc["result"]["artifacts"]["actual_params"]["laser_max_power"], 666.0,
        "已断开时不得回退 verified_connection 套用旧机器参数: {text_disc}"
    );
    assert_eq!(
        text_disc["result"]["artifacts"]["param_source"]["kind"],
        "library"
    );

    let card_disc = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "椴木",
            "thickness_mm": 3,
            "test_type": "card",
            "connection_mode": "network",
            "network_host": "10.0.15.10",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(card_disc["success"], true, "{card_disc}");
    assert_eq!(card_disc["result"]["laser_class"], "diode_low");
    assert_eq!(card_disc["result"]["laser_class_source"], "default");

    // 3. 当前连着 B，却查询 target=A：A 未连接，仍用通用库并标 library
    service.set_laser_connected_spec(&spec_b);
    let (st, rec_other) = get_json_status(
        &service,
        "/api/ui/material-recommendation?material=%E6%A4%B4%E6%9C%A8&thickness_mm=3&laser_mode=engrave&engraving_mode=raster&target=10.0.15.10:23",
    );
    assert_eq!(st, 200, "{rec_other}");
    assert_ne!(rec_other["result"]["laser_max_power"], 666);
    assert_eq!(rec_other["result"]["param_source"]["kind"], "library");
}

#[test]
fn f2_same_address_swap_detected_in_preflight_identity_blocks_bound_preview_without_writing_job() {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    // 同一地址上的控制器：`$I` 回报的机器名由测试切换（模拟没点“连接检查”就把串口 / IP 换接到另一台机器）
    struct SwapGrbl {
        rx: Mutex<VecDeque<String>>,
        name: Arc<Mutex<String>>,
        written: Arc<Mutex<Vec<String>>>,
    }
    impl laser_device::DeviceTransport for SwapGrbl {
        fn write_line(&self, line: &str) -> Result<(), String> {
            self.written.lock().unwrap().push(line.trim().to_owned());
            let mut q = self.rx.lock().unwrap();
            match line.trim() {
                "$$" => {
                    for s in ["$30=1000", "$32=1", "$130=300.0", "$131=200.0", "ok"] {
                        q.push_back(s.to_owned());
                    }
                }
                "$CD" => q.push_back("error:3".to_owned()),
                "$I" => {
                    let name = self.name.lock().unwrap().clone();
                    q.push_back("[VER:3.7 FluidNC v4.1.1:]".to_owned());
                    q.push_back(format!("[MSG:Machine: {name}]"));
                    q.push_back("ok".to_owned());
                }
                _ => q.push_back("ok".to_owned()),
            }
            Ok(())
        }
        fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            if cmd == laser_device::RealtimeCommand::StatusQuery {
                self.rx
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0.000,0.000,0.000|Bf:15,128>".to_owned());
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            Ok(self.rx.lock().unwrap().pop_front())
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    let device_name = Arc::new(Mutex::new("Bench-Swap-A".to_owned()));
    let written = Arc::new(Mutex::new(Vec::<String>::new()));
    let (name_for_factory, written_for_factory) = (device_name.clone(), written.clone());
    let service = lab_service(&temp)
        .with_runtime_path(runtime_dir)
        .with_transport_factory(Arc::new(move |_spec| {
            Ok(Box::new(SwapGrbl {
                rx: Mutex::new(VecDeque::new()),
                name: name_for_factory.clone(),
                written: written_for_factory.clone(),
            }) as Box<dyn laser_device::DeviceTransport>)
        }));
    let font_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/fonts/geometry.ttf"
    );

    let m_a = register_test_machine(&service, "10.0.17.10", 23, "Bench-Swap-A");
    let (st, _) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({
            "action": "set_material_params",
            "target": "10.0.17.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "raster",
            "params": {"laser_max_power": 510, "feed_rate": 1700, "passes": 1},
            "source": "test_card"
        }),
    );
    assert_eq!(st, 200);

    // 连着机器 A 生成预览：绑定 A
    let preview = post_json(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "A",
            "font_path": font_path,
            "material": "椴木",
            "thickness_mm": 3,
            "text_fill": "fill"
        }),
    );
    assert_eq!(preview["success"], true, "{preview}");
    assert_eq!(
        preview["result"]["artifacts"]["machine_binding"]["machine_id"], m_a.id,
        "{preview}"
    );
    let wf = preview["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 断开后同一地址换接了机器 B（名册里该地址仍属 A，入口核对会放行），直接开刻：
    // 预检新建连读 `$I` 发现换机后必须按真实机器再核对，拒发且不写任何刀路行
    service.set_laser_connected(false);
    *device_name.lock().unwrap() = "Bench-Swap-B".to_owned();
    written.lock().unwrap().clear();
    let (st_swap, res_swap) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "10.0.17.10",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(st_swap, 409, "{res_swap}");
    assert_eq!(
        res_swap["detail"]["error_code"], "preview_machine_mismatch",
        "{res_swap}"
    );
    let lines = written.lock().unwrap().clone();
    assert!(lines.iter().any(|l| l == "$I"), "预检应读身份: {lines:?}");
    assert!(
        !lines
            .iter()
            .any(|l| l.starts_with("G1") || l.starts_with("M3") || l.starts_with("M4")),
        "换机被拒时不得写出任何刀路行: {lines:?}"
    );
    // 预览记录不被作废：换回机器 A 并重新握手登记（相当于点“连接检查”）后仍可正常发送。
    // 没重新握手时名册里这个地址属于 B，入口核对按 B 拒绝——不握手无法知道换回来的是 A，保守拒绝是对的。
    *device_name.lock().unwrap() = "Bench-Swap-A".to_owned();
    let (st_stale, _) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "10.0.17.10",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(st_stale, 409, "未重新握手前名册仍记着 B，应保守拒绝");
    let m_a_again = register_test_machine(&service, "10.0.17.10", 23, "Bench-Swap-A");
    assert_eq!(m_a_again.id, m_a.id, "按机器名归并回原机器 A");
    let (st_back, res_back) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "10.0.17.10",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(st_back, 200, "换回原机器应能正常发送: {res_back}");
    let _ = wait_for_status(&service, &wf, "completed");
}

#[test]
fn f2_preview_machine_binding_blocks_cross_machine_send_and_allows_same_machine_or_library() {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct SimpleOkGrbl {
        rx: Mutex<VecDeque<String>>,
    }
    impl laser_device::DeviceTransport for SimpleOkGrbl {
        fn write_line(&self, line: &str) -> Result<(), String> {
            let mut q = self.rx.lock().unwrap();
            match line.trim() {
                "$$" => {
                    for s in ["$30=1000", "$32=1", "$130=300.0", "$131=200.0", "ok"] {
                        q.push_back(s.to_owned());
                    }
                }
                "$CD" | "$I" => q.push_back("error:3".to_owned()),
                _ => q.push_back("ok".to_owned()),
            }
            Ok(())
        }
        fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            if cmd == laser_device::RealtimeCommand::StatusQuery {
                self.rx
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0.000,0.000,0.000|Bf:15,128>".to_owned());
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            Ok(self.rx.lock().unwrap().pop_front())
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    let service = lab_service(&temp)
        .with_runtime_path(runtime_dir)
        .with_transport_factory(std::sync::Arc::new(|_spec| {
            Ok(Box::new(SimpleOkGrbl {
                rx: Mutex::new(VecDeque::new()),
            }) as Box<dyn laser_device::DeviceTransport>)
        }));
    let font_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/fonts/geometry.ttf"
    );

    let spec_a = laser_device::ConnectionSpec::Tcp {
        host: "10.0.16.10".into(),
        port: 23,
    };
    let spec_a_alt = laser_device::ConnectionSpec::Tcp {
        host: "10.0.16.11".into(),
        port: 23,
    };
    let spec_b = laser_device::ConnectionSpec::Tcp {
        host: "10.0.16.20".into(),
        port: 23,
    };

    let m_a = register_test_machine(&service, "10.0.16.10", 23, "Bench-Bind-A");
    let m_a_alt = register_test_machine(&service, "10.0.16.11", 23, "Bench-Bind-A");
    assert_eq!(
        m_a.id, m_a_alt.id,
        "同机器名不同 IP 应归并为同一 machine_id"
    );
    let m_b = register_test_machine(&service, "10.0.16.20", 23, "Bench-Bind-B");
    assert_ne!(m_a.id, m_b.id);

    // 给机器 A 存实测材料参数（椴木 3mm raster）和激光器类型（co2）
    let (st, _) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({
            "action": "set_material_params",
            "target": "10.0.16.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "raster",
            "params": {"laser_max_power": 510, "feed_rate": 1700, "passes": 1},
            "source": "test_card"
        }),
    );
    assert_eq!(st, 200);
    let (st, _) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({
            "action": "set_laser_class",
            "target": "10.0.16.10:23",
            "laser_class": "co2"
        }),
    );
    assert_eq!(st, 200);

    // 1. 连着机器 A 生成文字预览 -> artifacts 与 confirmation_snapshot 记录 machine_binding
    service.set_laser_connected_spec(&spec_a);
    let preview_a = post_json(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "A",
            "font_path": font_path,
            "material": "椴木",
            "thickness_mm": 3,
            "text_fill": "fill"
        }),
    );
    assert_eq!(preview_a["success"], true, "{preview_a}");
    let wf_a = preview_a["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let expected_binding = serde_json::json!({
        "target": "10.0.16.10:23",
        "machine_id": m_a.id,
        "display_name": "Bench-Bind-A"
    });
    assert_eq!(
        preview_a["result"]["artifacts"]["machine_binding"], expected_binding,
        "{preview_a}"
    );
    assert_eq!(
        preview_a["result"]["confirmation_snapshot"]["machine_binding"], expected_binding,
        "{preview_a}"
    );

    // 发到机器 B -> 409 preview_machine_mismatch
    service.set_laser_connected_spec(&spec_b);
    let (st_mis, res_mis) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf_a,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "10.0.16.20",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(st_mis, 409, "{res_mis}");
    assert_eq!(
        res_mis["detail"]["error_code"], "preview_machine_mismatch",
        "{res_mis}"
    );
    assert_eq!(
        res_mis["result"],
        "这份预览按「Bench-Bind-A」的实测参数生成，现在连的是「Bench-Bind-B」，请重新生成预览"
    );

    // 换到同一台机器 A 的另一个 IP（同一 machine_id） -> 放行！
    service.set_laser_connected_spec(&spec_a_alt);
    let (st_same, res_same) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf_a,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "10.0.16.11",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(st_same, 200, "同 machine_id 换 IP 不得拦: {res_same}");
    let _ = wait_for_status(&service, &wf_a, "completed");

    // 2. 测试卡仅用到了机器 A 的 laser_class（亚克力没有机器实测材料参数，但 laser_class_source == machine）
    service.set_laser_connected_spec(&spec_a);
    let card_a = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({
            "material": "亚克力",
            "thickness_mm": 3,
            "test_type": "card"
        }),
    );
    assert_eq!(card_a["success"], true, "{card_a}");
    assert_eq!(card_a["result"]["laser_class_source"], "machine");
    assert_eq!(
        card_a["result"]["artifacts"]["machine_binding"], expected_binding,
        "{card_a}"
    );
    let cal_id = card_a["result"]["calibration_id"]
        .as_str()
        .unwrap()
        .to_owned();
    service.set_laser_connected_spec(&spec_b);
    let (st_card_mis, res_card_mis) = post_status(
        &service,
        "/api/material-lab/send",
        &serde_json::json!({
            "calibration_id": cal_id,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "10.0.16.20",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(st_card_mis, 409, "{res_card_mis}");
    assert_eq!(
        res_card_mis["detail"]["error_code"], "preview_machine_mismatch",
        "{res_card_mis}"
    );
    assert_eq!(
        res_card_mis["result"],
        "这份预览按「Bench-Bind-A」的实测参数生成，现在连的是「Bench-Bind-B」，请重新生成预览"
    );

    // 3. 未用机器专属数据的预览（未连接生成通用库预览）不受影响，发到 B 正常放行
    service.set_laser_connected(false);
    let preview_lib = post_json(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "A",
            "font_path": font_path,
            "material": "椴木",
            "thickness_mm": 3,
            "text_fill": "fill"
        }),
    );
    assert_eq!(preview_lib["success"], true, "{preview_lib}");
    assert!(
        preview_lib["result"]["artifacts"]
            .get("machine_binding")
            .is_none(),
        "未用机器专属数据时不应写 machine_binding: {preview_lib}"
    );
    let wf_lib = preview_lib["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    service.set_laser_connected_spec(&spec_b);
    let (st_lib, res_lib) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf_lib,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "10.0.16.20",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(st_lib, 200, "通用库预览不受跨机限制: {res_lib}");
    let _ = wait_for_status(&service, &wf_lib, "completed");
}

#[test]
fn f5_card_machine_id_summary_and_select_cell_mismatch_confirm() {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct CardSendGrbl {
        rx: Mutex<VecDeque<String>>,
    }
    impl laser_device::DeviceTransport for CardSendGrbl {
        fn write_line(&self, line: &str) -> Result<(), String> {
            let mut q = self.rx.lock().unwrap();
            match line.trim() {
                "$$" => {
                    for s in ["$30=1000", "$32=1", "$130=300.0", "$131=200.0", "ok"] {
                        q.push_back(s.to_owned());
                    }
                }
                "$CD" | "$I" => q.push_back("error:3".to_owned()),
                _ => q.push_back("ok".to_owned()),
            }
            Ok(())
        }
        fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            if cmd == laser_device::RealtimeCommand::StatusQuery {
                self.rx
                    .lock()
                    .unwrap()
                    .push_back("<Idle|MPos:0.000,0.000,0.000|Bf:15,128>".to_owned());
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            Ok(self.rx.lock().unwrap().pop_front())
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    let service = lab_service(&temp)
        .with_runtime_path(runtime_dir)
        .with_transport_factory(std::sync::Arc::new(|_spec| {
            Ok(Box::new(CardSendGrbl {
                rx: Mutex::new(VecDeque::new()),
            }) as Box<dyn laser_device::DeviceTransport>)
        }));

    let spec_a = laser_device::ConnectionSpec::Tcp {
        host: "10.0.17.10".into(),
        port: 23,
    };
    let m_a = register_test_machine(&service, "10.0.17.10", 23, "Bench-Card-A");
    let m_b = register_test_machine(&service, "10.0.17.20", 23, "Bench-Card-B");
    assert_ne!(m_a.id, m_b.id);

    // 1. 连着机器 A 预览测试卡 -> 记录带 machine_id / machine_name，calibrations 摘要带 machine_name
    service.set_laser_connected_spec(&spec_a);
    let card_a = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "test_type": "card"}),
    );
    assert_eq!(card_a["success"], true, "{card_a}");
    assert_eq!(card_a["result"]["machine_id"], m_a.id);
    assert_eq!(card_a["result"]["machine_name"], "Bench-Card-A");
    let cal_a = card_a["result"]["calibration_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st_list, list) = get_json_status(
        &service,
        "/api/material-lab/calibrations?test_type=card&limit=10",
    );
    assert_eq!(st_list, 200, "{list}");
    let item_a = list["result"]["calibrations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|it| it["calibration_id"] == cal_a)
        .unwrap();
    assert_eq!(item_a["machine_id"], m_a.id, "{item_a}");
    assert_eq!(item_a["machine_name"], "Bench-Card-A", "{item_a}");

    // 2. select-cell 试图存到机器 B（save_to=machine）-> 409 card_machine_mismatch
    let (st_mis, res_mis) = post_status(
        &service,
        "/api/material-lab/select-cell",
        &serde_json::json!({
            "calibration_id": cal_a,
            "cell_number": 1,
            "save_to": "machine",
            "target": "10.0.17.20:23"
        }),
    );
    assert_eq!(st_mis, 409, "{res_mis}");
    assert_eq!(
        res_mis["detail"]["error_code"], "card_machine_mismatch",
        "{res_mis}"
    );
    assert_eq!(
        res_mis["result"],
        "这张卡是在「Bench-Card-A」上烧的，确定存到「Bench-Card-B」？"
    );

    // 3. 带 confirm_other_machine=true 重发 -> 200 成功存进 B
    let (st_ok, res_ok) = post_status(
        &service,
        "/api/material-lab/select-cell",
        &serde_json::json!({
            "calibration_id": cal_a,
            "cell_number": 1,
            "save_to": "machine",
            "target": "10.0.17.20:23",
            "confirm_other_machine": true
        }),
    );
    assert_eq!(st_ok, 200, "{res_ok}");
    assert_eq!(res_ok["result"]["machine"]["id"], m_b.id);

    // 4. 预览时未连接，发送给 A 时补写 machine_id / machine_name -> 之后存到 B 同样返回 409
    service.set_laser_connected(false);
    let card_disc = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "test_type": "card"}),
    );
    let cal_disc = card_disc["result"]["calibration_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(card_disc["result"].get("machine_id").is_none());

    service.set_laser_connected_spec(&spec_a);
    let (st_send, res_send) = post_status(
        &service,
        "/api/material-lab/send",
        &serde_json::json!({
            "calibration_id": cal_disc,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "10.0.17.10",
            "network_telnet_port": 23
        }),
    );
    assert_eq!(st_send, 200, "{res_send}");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while service.active_job_count() > 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let (st_list2, list2) = get_json_status(
        &service,
        "/api/material-lab/calibrations?test_type=card&limit=10",
    );
    assert_eq!(st_list2, 200, "{list2}");
    let item_disc = list2["result"]["calibrations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|it| it["calibration_id"] == cal_disc)
        .unwrap();
    assert_eq!(item_disc["machine_name"], "Bench-Card-A", "{item_disc}");

    let (st_mis2, res_mis2) = post_status(
        &service,
        "/api/material-lab/select-cell",
        &serde_json::json!({
            "calibration_id": cal_disc,
            "cell_number": 1,
            "save_to": "both",
            "target": "10.0.17.20:23"
        }),
    );
    assert_eq!(st_mis2, 409, "{res_mis2}");
    assert_eq!(res_mis2["detail"]["error_code"], "card_machine_mismatch");
}

#[test]
fn f7_upload_raw_purpose_card_isolates_from_latest_upload_and_rejects_heic() {
    let temp = tempfile::tempdir().unwrap();
    let runtime_dir = temp.path().join("runtime");
    let upload_root = temp.path().join("uploads");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    std::fs::create_dir_all(&upload_root).unwrap();
    let service = lab_service(&temp)
        .with_runtime_path(runtime_dir)
        .with_upload_root(upload_root.clone());

    // 生成测试卡并合成真图
    let card = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "test_type": "card"}),
    );
    assert_eq!(card["success"], true, "{card}");
    let cal_id = card["result"]["calibration_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (card_jpg, _) =
        synthesize_card_jpeg_from_layout(&card["result"]["card_layout"], false, false, false);

    // 1. 先上传一张普通用户图片
    let raw_req = |url: &str, filename: &str, bytes: &[u8]| -> (u16, serde_json::Value) {
        let mut req = format!(
            "POST {url} HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nContent-Type: application/octet-stream\r\nX-Upload-Filename: {filename}\r\nContent-Length: {}\r\n\r\n",
            bytes.len()
        )
        .into_bytes();
        req.extend_from_slice(bytes);
        let raw = service.handle_http(&req);
        let head =
            String::from_utf8_lossy(&raw[..raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap()]);
        let status: u16 = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        (status, parse_json_response(&raw))
    };

    let (st_user, user_up) = raw_req("/api/upload/raw", "user-photo.jpg", &card_jpg);
    assert_eq!(st_user, 200, "{user_up}");
    let user_file = user_up["result"]["filename"].as_str().unwrap().to_owned();

    // 2. 用 ?purpose=card 上传测试卡照片：带 card-up- 前缀、不污染 latest_upload、读卡接口能正常解析
    let (st_card, card_up) = raw_req("/api/upload/raw?purpose=card", "card-snap.jpg", &card_jpg);
    assert_eq!(st_card, 200, "{card_up}");
    let card_file = card_up["result"]["filename"].as_str().unwrap().to_owned();
    assert!(
        card_file.starts_with("card-up-"),
        "purpose=card 文件名应带 card-up- 前缀: {card_file}"
    );

    let latest =
        crate::files::find_latest_uploaded_image(&upload_root, crate::unix_seconds() + 10, 1800)
            .expect("应仍返回用户主动上传的照片");
    assert_eq!(latest.filename, user_file);

    // 防御性测试：即便 uploads/ 里出现 card-up- 文件，find_latest_uploaded_image 也要跳过
    std::fs::write(upload_root.join("card-up-9999999999-test.jpg"), &card_jpg).unwrap();
    let latest_after =
        crate::files::find_latest_uploaded_image(&upload_root, crate::unix_seconds() + 10, 1800)
            .unwrap();
    assert_eq!(latest_after.filename, user_file);

    // 读卡接口能解析 purpose=card 上传的文件
    let (st_read, read_res) = post_status(
        &service,
        "/api/material-lab/read-card",
        &serde_json::json!({
            "calibration_id": cal_id,
            "image_file": card_file
        }),
    );
    assert_eq!(
        st_read, 200,
        "read-card 必须能解析 purpose=card 照片: {read_res}"
    );

    // 3. purpose=card 遇 .heic / .heif 返回 400 card_image_unsupported + “请把照片存成 JPG 再传”
    for name in ["IMG_0001.heic", "IMG_0002.HEIF"] {
        let (st_heic, heic_res) = raw_req("/api/upload/raw?purpose=card", name, b"fake-heic");
        assert_eq!(st_heic, 400, "{name}: {heic_res}");
        assert_eq!(
            heic_res["detail"]["error_code"], "card_image_unsupported",
            "{name}: {heic_res}"
        );
        assert!(
            heic_res["result"]
                .as_str()
                .unwrap_or_default()
                .contains("请把照片存成 JPG 再传"),
            "{name}: {heic_res}"
        );
    }
}
