//! 画板宽高留空时的统一尺寸换算（2026-12-27 用户拍板：“板上多大就刻多大”，1 mm = 4 画板单位）。
//! 覆盖：同一幅 200×100 单位手画图形在矢量/光栅/轮廓/矢量回退光栅/多图层下的一致性、描边留白差异、
//! 照片、导入 SVG、超行程自动缩小、一维直线防零高、显式宽/高不变与无场景旧请求 0.1 mm/像素保持不变。

use super::*;
use serde_json::{Value, json};

fn make_bordered_png(width: u32, height: u32) -> String {
    let mut img = image::RgbaImage::from_pixel(width, height, image::Rgba([255, 255, 255, 255]));
    for x in 2..width.saturating_sub(2) {
        for y in 2..height.saturating_sub(2) {
            if x < 6 || x >= width - 6 || y < 6 || y >= height - 6 {
                img.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
            }
        }
    }
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

fn rect_element(id: &str, x: f64, y: f64, w: f64, h: f64) -> Value {
    json!({
        "id": id,
        "type": "rectangle",
        "x": x,
        "y": y,
        "width": w,
        "height": h,
        "angle": 0,
        "strokeColor": "#1e1e1e",
        "backgroundColor": "transparent",
        "strokeWidth": 2,
        "opacity": 100,
        "isDeleted": false
    })
}

fn photo_element(id: &str, x: f64, y: f64, w: f64, h: f64) -> Value {
    json!({
        "id": id,
        "type": "image",
        "fileId": format!("file-{id}"),
        "x": x,
        "y": y,
        "width": w,
        "height": h,
        "angle": 0,
        "opacity": 100,
        "isDeleted": false
    })
}

fn imported_svg_element(id: &str, w_mm: f64, h_mm: f64, unit_mm: f64) -> Value {
    json!({
        "id": id,
        "type": "image",
        "fileId": format!("svg-{id}"),
        "x": 0,
        "y": 0,
        "width": w_mm / unit_mm,
        "height": h_mm / unit_mm,
        "angle": 0,
        "opacity": 100,
        "isDeleted": false,
        "customData": {
            "moss_vector": {
                "version": 1,
                "canvas_mm_per_unit": unit_mm,
                "size": [w_mm, h_mm],
                "paths": [{
                    "rings": [[[0.0, 0.0], [w_mm, 0.0], [w_mm, h_mm], [0.0, h_mm], [0.0, 0.0]]],
                    "open": [],
                    "fill": false,
                    "stroke": true
                }]
            }
        }
    })
}

#[test]
fn hand_drawn_200x100_maps_to_50x25mm_across_vector_raster_outline_fallback_and_layers() {
    let temp = tempfile::tempdir().unwrap();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_generated_root(temp.path().to_path_buf());
    let png = make_bordered_png(808, 408);
    let scene = json!({ "elements": [rect_element("r1", 10.0, 20.0, 200.0, 100.0)] });

    let run = |req: &Value| -> Value {
        let res = post_json(&service, "/api/draw/preview", req);
        assert_eq!(res["success"], true, "{res}");
        res["result"]["artifacts"].clone()
    };

    // 1. 矢量轮廓：按几何中心线精确 50.0 × 25.0 mm
    let vec_art = run(&json!({
        "image_data_url": png,
        "scene_json": scene,
        "material": "椴木",
        "thickness_mm": 3.0,
        "mode": "vector",
        "vector_style": "outline"
    }));
    assert_eq!(vec_art["native_size"], true);
    assert_eq!(vec_art["auto_fitted"], false);
    assert!((vec_art["width_mm"].as_f64().unwrap() - 50.0).abs() < 0.01);
    assert!((vec_art["height_mm"].as_f64().unwrap() - 25.0).abs() < 0.01);
    let gcode =
        std::fs::read_to_string(temp.path().join(vec_art["gcode_file"].as_str().unwrap())).unwrap();
    let ext = laser_core::gcode::motion_extents(&gcode).unwrap().unwrap();
    assert!(
        (ext.width() - 50.0).abs() < 0.05 && (ext.height() - 25.0).abs() < 0.05,
        "{ext:?}"
    );

    // 2. 光栅与轮廓（前端带 image_frame，含 strokeWidth=2 两侧各 1 单位描边留白 → 202×102 单位 = 50.5×25.5 mm）
    for mode in ["raster", "outline"] {
        let framed = run(&json!({
            "image_data_url": png,
            "scene_json": scene,
            "image_frame": { "x": 9.0, "y": 19.0, "width": 202.0, "height": 102.0 },
            "material": "椴木",
            "thickness_mm": 3.0,
            "mode": mode
        }));
        assert_eq!(framed["native_size"], true, "{mode}");
        assert!(
            (framed["width_mm"].as_f64().unwrap() - 50.5).abs() < 0.01,
            "{mode}: {framed}"
        );
        assert!(
            (framed["height_mm"].as_f64().unwrap() - 25.5).abs() < 0.01,
            "{mode}: {framed}"
        );

        // 不带 image_frame 但带 scene_json：直接按场景元素几何范围 200×100 单位 → 50.0×25.0 mm
        let scene_only = run(&json!({
            "image_data_url": png,
            "scene_json": scene,
            "material": "椴木",
            "thickness_mm": 3.0,
            "mode": mode
        }));
        assert_eq!(scene_only["native_size"], true, "{mode}");
        assert!(
            (scene_only["width_mm"].as_f64().unwrap() - 50.0).abs() < 0.01,
            "{mode}: {scene_only}"
        );
        assert!(
            (scene_only["height_mm"].as_f64().unwrap() - 25.0).abs() < 0.01,
            "{mode}: {scene_only}"
        );
    }

    // 3. 矢量遇位图回退光栅：200×100 单位照片（无描边，image_frame = 200×100）→ 精确 50.0×25.0 mm
    let photo_scene = json!({ "elements": [photo_element("p1", 0.0, 0.0, 200.0, 100.0)] });
    let fallback = run(&json!({
        "image_data_url": png,
        "scene_json": photo_scene,
        "image_frame": { "x": 0.0, "y": 0.0, "width": 200.0, "height": 100.0 },
        "material": "椴木",
        "thickness_mm": 3.0,
        "mode": "vector",
        "vector_style": "outline"
    }));
    assert_eq!(fallback["mode"], "raster");
    assert_eq!(fallback["native_size"], true);
    assert!((fallback["width_mm"].as_f64().unwrap() - 50.0).abs() < 0.01);
    assert!((fallback["height_mm"].as_f64().unwrap() - 25.0).abs() < 0.01);

    // 4. 多图层：仅图片层 / 仅线条雕刻层 / 仅切割层 / 混合层全部按 0.25 mm/单位
    let img_layer = run(&json!({
        "image_data_url": png,
        "scene_json": photo_scene,
        "material": "椴木",
        "thickness_mm": 3.0,
        "layers": {
            "version": 1,
            "raster_image_data_url": png,
            "raster_frame": { "x": 0.0, "y": 0.0, "width": 200.0, "height": 100.0 },
            "items": [{ "kind": "image", "element_ids": ["p1"], "power_percent": 30, "feed_rate": 1800, "passes": 1 }]
        }
    }));
    assert_eq!(img_layer["native_size"], true);
    assert!(
        (img_layer["width_mm"].as_f64().unwrap() - 50.0).abs() < 0.01,
        "{img_layer}"
    );
    assert!(
        (img_layer["height_mm"].as_f64().unwrap() - 25.0).abs() < 0.01,
        "{img_layer}"
    );
    let overscan = img_layer["scan_options"]["overscan_mm"].as_f64().unwrap();
    assert!(
        (img_layer["frame_mm"]["max_x"].as_f64().unwrap() - (50.0 + 2.0 * overscan)).abs() < 0.01
    );

    let engrave_layer = run(&json!({
        "image_data_url": png,
        "scene_json": scene,
        "material": "椴木",
        "thickness_mm": 3.0,
        "layers": {
            "version": 1,
            "items": [{ "kind": "engrave", "vector_style": "outline", "element_ids": ["r1"], "power_percent": 40, "feed_rate": 1500, "passes": 1 }]
        }
    }));
    assert_eq!(engrave_layer["native_size"], true);
    assert!((engrave_layer["width_mm"].as_f64().unwrap() - 50.0).abs() < 0.01);
    assert!((engrave_layer["height_mm"].as_f64().unwrap() - 25.0).abs() < 0.01);

    let cut_layer = run(&json!({
        "image_data_url": png,
        "scene_json": scene,
        "material": "椴木",
        "thickness_mm": 3.0,
        "cut_options": { "kerf_mm": 0.0 },
        "layers": {
            "version": 1,
            "items": [{ "kind": "cut", "element_ids": ["r1"], "power_percent": 80, "feed_rate": 300, "passes": 1 }]
        }
    }));
    assert_eq!(cut_layer["native_size"], true);
    assert!((cut_layer["width_mm"].as_f64().unwrap() - 50.0).abs() < 0.01);
    assert!((cut_layer["height_mm"].as_f64().unwrap() - 25.0).abs() < 0.01);
}

#[test]
fn canvas_scale_handles_imported_svg_autofit_explicit_dims_1d_line_and_legacy_image_only() {
    let temp = tempfile::tempdir().unwrap();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_generated_root(temp.path().to_path_buf());
    let png = make_bordered_png(432, 232);

    let run = |req: &Value| -> Value {
        let res = post_json(&service, "/api/draw/preview", req);
        assert_eq!(res["success"], true, "{res}");
        res["result"]["artifacts"].clone()
    };

    // 1. 导入 SVG 仍用自带 canvas_mm_per_unit（默认 0.25 与自定义 0.125 与改前完全一致）
    let svg_custom = run(&json!({
        "image_data_url": png,
        "scene_json": { "elements": [imported_svg_element("s1", 40.0, 20.0, 0.125)] },
        "material": "椴木",
        "thickness_mm": 3.0,
        "mode": "vector",
        "vector_style": "outline"
    }));
    assert_eq!(svg_custom["native_size"], true);
    assert!((svg_custom["width_mm"].as_f64().unwrap() - 40.0).abs() < 0.01);
    assert!((svg_custom["height_mm"].as_f64().unwrap() - 20.0).abs() < 0.01);

    // 2. 超出默认 100×100 mm 机器范围自动缩小（800×400 单位 = 200×100 mm → 矢量/轮廓 96×48 mm，光栅扣 1 mm 过扫描 94×47 mm）
    let big_scene = json!({ "elements": [rect_element("big", 0.0, 0.0, 800.0, 400.0)] });
    let big_vec = run(&json!({
        "image_data_url": png,
        "scene_json": big_scene,
        "material": "椴木",
        "thickness_mm": 3.0,
        "mode": "vector",
        "vector_style": "outline"
    }));
    assert_eq!(big_vec["auto_fitted"], true);
    assert!((big_vec["width_mm"].as_f64().unwrap() - 96.0).abs() < 0.05);
    assert!((big_vec["height_mm"].as_f64().unwrap() - 48.0).abs() < 0.05);

    let big_raster = run(&json!({
        "image_data_url": png,
        "scene_json": big_scene,
        "image_frame": { "x": 0.0, "y": 0.0, "width": 800.0, "height": 400.0 },
        "fill_options": { "overscan_mm": 1.0 },
        "material": "椴木",
        "thickness_mm": 3.0,
        "mode": "raster"
    }));
    assert_eq!(big_raster["auto_fitted"], true);
    assert!((big_raster["width_mm"].as_f64().unwrap() - 94.0).abs() < 0.05);
    assert!((big_raster["height_mm"].as_f64().unwrap() - 47.0).abs() < 0.05);

    // 3. 填宽或填高保持旧算法不变；超行程显式尺寸仍拒绝（不放宽）
    let sized = run(&json!({
        "image_data_url": png,
        "scene_json": { "elements": [rect_element("r1", 0.0, 0.0, 200.0, 100.0)] },
        "material": "椴木",
        "thickness_mm": 3.0,
        "mode": "vector",
        "vector_style": "outline",
        "width_mm": 75.0
    }));
    assert!(sized.get("native_size").is_none());
    assert!((sized["width_mm"].as_f64().unwrap() - 75.0).abs() < 0.01);

    let over_travel = post_json(
        &service,
        "/api/draw/preview",
        &json!({
            "image_data_url": png,
            "scene_json": { "elements": [rect_element("r1", 0.0, 0.0, 200.0, 100.0)] },
            "material": "椴木",
            "thickness_mm": 3.0,
            "mode": "vector",
            "vector_style": "outline",
            "width_mm": 150.0
        }),
    );
    assert_eq!(over_travel["success"], false, "超行程显式尺寸必须继续拒绝");

    // 4. 纯一维水平直线（高度 0）在原尺寸下安全生成预览不报错
    let line_art = run(&json!({
        "image_data_url": png,
        "scene_json": { "elements": [{
            "id": "l1", "type": "line", "x": 0.0, "y": 0.0, "width": 200.0, "height": 0.0,
            "points": [[0.0, 0.0], [200.0, 0.0]], "angle": 0,
            "strokeColor": "#1e1e1e", "backgroundColor": "transparent", "strokeWidth": 2,
            "opacity": 100, "isDeleted": false
        }] },
        "material": "椴木",
        "thickness_mm": 3.0,
        "mode": "vector",
        "vector_style": "outline"
    }));
    assert!((line_art["width_mm"].as_f64().unwrap() - 50.0).abs() < 0.05);
    assert!(line_art["height_mm"].as_f64().unwrap() >= 0.1);

    // 5. 无 scene_json、无 image_frame 的旧图片接口请求保持 0.1 mm/像素，且不返回 canvas_mm_per_unit
    let legacy = run(&json!({
        "image_data_url": png,
        "material": "椴木",
        "thickness_mm": 3.0,
        "mode": "raster"
    }));
    assert!(legacy.get("native_size").is_none());
    assert!(legacy.get("canvas_mm_per_unit").is_none());
    assert!((legacy["width_mm"].as_f64().unwrap() - 43.2).abs() < 0.01);
    assert!((legacy["height_mm"].as_f64().unwrap() - 23.2).abs() < 0.01);
}

#[test]
fn canvas_mm_per_unit_matches_actual_gcode_pattern_scale_across_all_modes_and_status_restore() {
    let temp = tempfile::tempdir().unwrap();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_generated_root(temp.path().to_path_buf());
    let png = make_bordered_png(400, 200);
    let scene = json!({ "elements": [rect_element("r1", 10.0, 20.0, 200.0, 100.0)] });

    let run_full = |req: &Value| -> Value {
        let res = post_json(&service, "/api/draw/preview", req);
        assert_eq!(res["success"], true, "{res}");
        res["result"].clone()
    };
    let burn_extents = |art: &Value| {
        let gcode =
            std::fs::read_to_string(temp.path().join(art["gcode_file"].as_str().unwrap())).unwrap();
        // 只统计真正出光段（G1 且有效 S > 0）的起止点外框，排除 G0 空走与 G1 S0 过扫描滑行。
        let (mut cur_x, mut cur_y, mut cur_s) = (0.0_f64, 0.0_f64, 0.0_f64);
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
        );
        for raw in gcode.lines() {
            let line = raw.split(';').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let (mut is_g0, mut is_g1) = (false, false);
            let (mut nx, mut ny, mut ns) = (cur_x, cur_y, cur_s);
            for tok in line.split_whitespace() {
                let bytes = tok.as_bytes();
                if bytes.len() < 2 {
                    continue;
                }
                match bytes[0].to_ascii_uppercase() {
                    b'G' => {
                        if let Ok(code) = tok[1..].parse::<i32>() {
                            is_g0 = code == 0;
                            is_g1 = code == 1;
                        }
                    }
                    b'X' => {
                        if let Ok(v) = tok[1..].parse::<f64>() {
                            nx = v;
                        }
                    }
                    b'Y' => {
                        if let Ok(v) = tok[1..].parse::<f64>() {
                            ny = v;
                        }
                    }
                    b'S' => {
                        if let Ok(v) = tok[1..].parse::<f64>() {
                            ns = v;
                        }
                    }
                    b'M' => {
                        if matches!(tok[1..].parse::<i32>(), Ok(5)) {
                            ns = 0.0;
                        }
                    }
                    _ => {}
                }
            }
            if is_g1 && ns > 0.0 && ((nx - cur_x).abs() > 1e-9 || (ny - cur_y).abs() > 1e-9) {
                min_x = min_x.min(cur_x).min(nx);
                max_x = max_x.max(cur_x).max(nx);
                min_y = min_y.min(cur_y).min(ny);
                max_y = max_y.max(cur_y).max(ny);
            }
            if is_g0 || is_g1 {
                cur_x = nx;
                cur_y = ny;
            }
            cur_s = ns;
        }
        (max_x - min_x, max_y - min_y)
    };

    // 1. 矢量填充（overscan=3 mm）：总宽 56 mm（含两侧过扫描），但出光外框仍为 50×25 mm，canvas_mm_per_unit 严格等于 50/200 = 0.25
    let fill_rec = run_full(&json!({
        "image_data_url": png,
        "scene_json": scene,
        "material": "椴木",
        "thickness_mm": 3.0,
        "mode": "vector",
        "vector_style": "fill",
        "fill_options": { "overscan_mm": 3.0 }
    }));
    let fill_art = &fill_rec["artifacts"];
    assert!(
        (fill_art["width_mm"].as_f64().unwrap() - 56.0).abs() < 0.05,
        "{fill_art}"
    );
    let fill_unit = fill_art["canvas_mm_per_unit"].as_f64().unwrap();
    let (fill_w, fill_h) = burn_extents(fill_art);
    assert!((fill_unit - 0.25).abs() < 1e-6, "fill unit={fill_unit}");
    assert!(
        (fill_w / 200.0 - fill_unit).abs() < 0.002 && (fill_h / 100.0 - fill_unit).abs() < 0.002,
        "G-code 实际出光比例应等于 canvas_mm_per_unit: burn=({fill_w}, {fill_h}), unit={fill_unit}"
    );
    // 经 /api/workflow status 恢复上次预览时也必须保留 canvas_mm_per_unit
    let status_res = post_json(
        &service,
        "/api/workflow",
        &json!({ "action": "status", "workflow_id": fill_rec["workflow_id"] }),
    );
    assert_eq!(status_res["success"], true, "{status_res}");
    assert!(
        (status_res["result"]["artifacts"]["canvas_mm_per_unit"]
            .as_f64()
            .unwrap()
            - fill_unit)
            .abs()
            < 1e-9
    );

    // 2. 矢量切割引线（lead_in=2 mm）：总宽含两侧引线余量 54×29 mm，比例严格 0.25
    let cut_art = &run_full(&json!({
        "image_data_url": png,
        "scene_json": scene,
        "material": "椴木",
        "thickness_mm": 3.0,
        "mode": "vector",
        "vector_style": "cut",
        "cut_options": { "kerf_mm": 0.0, "lead_in_mm": 2.0, "lead_out_mm": 0.0 }
    }))["artifacts"];
    assert!(
        (cut_art["width_mm"].as_f64().unwrap() - 54.0).abs() < 0.05,
        "{cut_art}"
    );
    let cut_unit = cut_art["canvas_mm_per_unit"].as_f64().unwrap();
    assert!((cut_unit - 0.25).abs() < 1e-6);
    let (cut_w, cut_h) = burn_extents(cut_art);
    assert!(
        (cut_w - 50.0).abs() <= 2.05
            && cut_w >= 49.95
            && (cut_h - 25.0).abs() <= 2.05
            && cut_h >= 24.95,
        "切割出光含 2 mm 引线且矩形本体严格 50×25 mm: burn=({cut_w}, {cut_h})"
    );

    // 3. 光栅含描边留白（image_frame = 202×102，width_mm = 50.5）：canvas_mm_per_unit = 50.5 / 202 = 0.25
    let raster_art = &run_full(&json!({
        "image_data_url": make_bordered_png(808, 408),
        "scene_json": scene,
        "image_frame": { "x": 9.0, "y": 19.0, "width": 202.0, "height": 102.0 },
        "fill_options": { "overscan_mm": 2.0 },
        "material": "椴木",
        "thickness_mm": 3.0,
        "mode": "raster"
    }))["artifacts"];
    let raster_unit = raster_art["canvas_mm_per_unit"].as_f64().unwrap();
    assert!((raster_unit - 0.25).abs() < 1e-6, "{raster_art}");
    let (raster_w, _) = burn_extents(raster_art);
    // 边框图像素边距 2 px 内全黑：出光总宽 ≈ 50.5 × (800/808) ≈ 50.0 mm，与 200 × 0.25 吻合
    assert!(
        (raster_w / 200.0 - raster_unit).abs() < 0.01,
        "光栅出光比例应与 canvas_mm_per_unit 吻合: burn_w={raster_w}, unit={raster_unit}"
    );

    // 4. 多图层（雕刻填充含 3 mm 过扫描 + 切割）：canvas_mm_per_unit 严格等于 G-code 实际图案比例 0.25
    let layered_scene = json!({
        "elements": [
            rect_element("e1", 0.0, 0.0, 200.0, 100.0),
            rect_element("c1", 0.0, 0.0, 200.0, 100.0)
        ]
    });
    let layer_art = &run_full(&json!({
        "image_data_url": png,
        "scene_json": layered_scene,
        "material": "椴木",
        "thickness_mm": 3.0,
        "fill_options": { "overscan_mm": 3.0 },
        "cut_options": { "kerf_mm": 0.0 },
        "layers": {
            "version": 1,
            "items": [
                { "kind": "engrave", "vector_style": "fill", "element_ids": ["e1"], "power_percent": 40, "feed_rate": 1500, "passes": 1 },
                { "kind": "cut", "element_ids": ["c1"], "power_percent": 80, "feed_rate": 300, "passes": 1 }
            ]
        }
    }))["artifacts"];
    assert!(
        (layer_art["width_mm"].as_f64().unwrap() - 56.0).abs() < 0.05,
        "{layer_art}"
    );
    let layer_unit = layer_art["canvas_mm_per_unit"].as_f64().unwrap();
    let (layer_w, layer_h) = burn_extents(layer_art);
    assert!((layer_unit - 0.25).abs() < 1e-6);
    assert!(
        (layer_w / 200.0 - layer_unit).abs() < 0.002
            && (layer_h / 100.0 - layer_unit).abs() < 0.002,
        "多图层出光比例应等于 canvas_mm_per_unit: burn=({layer_w}, {layer_h}), unit={layer_unit}"
    );

    // 5. 超行程自动缩小（800×400 单位在 100×100 机器内）：canvas_mm_per_unit = 96 / 800 = 0.12 = G-code 出光宽 / 800
    let big_art = &run_full(&json!({
        "image_data_url": png,
        "scene_json": { "elements": [rect_element("big", 0.0, 0.0, 800.0, 400.0)] },
        "material": "椴木",
        "thickness_mm": 3.0,
        "mode": "vector",
        "vector_style": "outline"
    }))["artifacts"];
    assert_eq!(big_art["auto_fitted"], true);
    let big_unit = big_art["canvas_mm_per_unit"].as_f64().unwrap();
    let (big_w, _) = burn_extents(big_art);
    assert!((big_unit - 0.12).abs() < 1e-6);
    assert!(
        (big_w / 800.0 - big_unit).abs() < 0.001,
        "自动缩小后 G-code 实际比例应等于 canvas_mm_per_unit: burn_w={big_w}, unit={big_unit}"
    );

    // 6. 只填宽（width_mm=75，矢量含 16 单位留白）：canvas_mm_per_unit 严格等于 G-code 实际图案宽 / 200
    let sized_art = &run_full(&json!({
        "image_data_url": png,
        "scene_json": scene,
        "material": "椴木",
        "thickness_mm": 3.0,
        "mode": "vector",
        "vector_style": "outline",
        "width_mm": 75.0
    }))["artifacts"];
    let sized_unit = sized_art["canvas_mm_per_unit"].as_f64().unwrap();
    let (sized_w, sized_h) = burn_extents(sized_art);
    assert!(
        (sized_w / 200.0 - sized_unit).abs() < 0.001
            && (sized_h / 100.0 - sized_unit).abs() < 0.001,
        "手填宽后 G-code 实际比例应等于 canvas_mm_per_unit: burn=({sized_w}, {sized_h}), unit={sized_unit}"
    );
}
