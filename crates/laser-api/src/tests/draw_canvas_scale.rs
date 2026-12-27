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

    // 5. 无 scene_json、无 image_frame 的旧图片接口请求保持 0.1 mm/像素
    let legacy = run(&json!({
        "image_data_url": png,
        "material": "椴木",
        "thickness_mm": 3.0,
        "mode": "raster"
    }));
    assert!(legacy.get("native_size").is_none());
    assert!((legacy["width_mm"].as_f64().unwrap() - 43.2).abs() < 0.01);
    assert!((legacy["height_mm"].as_f64().unwrap() - 23.2).abs() < 0.01);
}
