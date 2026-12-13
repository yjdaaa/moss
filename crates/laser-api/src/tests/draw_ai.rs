//! `POST /api/draw/local-op`（创作画板本地微调，DA-04）路由测试。

use super::*;
use image::{GrayImage, Luma};

const ROUTE: &str = "/api/draw/local-op";

fn service_at(temp: &tempfile::TempDir) -> ApiService {
    ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
}

fn png_data_url(image: &GrayImage, format: image::ImageFormat) -> String {
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, format).unwrap();
    let mime = if format == image::ImageFormat::Png {
        "png"
    } else {
        "bmp"
    };
    format!(
        "data:image/{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(out.into_inner())
    )
}

/// 白底上一块 40×30 的黑色方块，外加一个 1 像素黑点。
fn square() -> GrayImage {
    let mut image = GrayImage::from_pixel(80, 60, Luma([255]));
    for y in 15..45 {
        for x in 20..60 {
            image.put_pixel(x, y, Luma([0]));
        }
    }
    image.put_pixel(5, 5, Luma([0]));
    image
}

fn post(
    service: &ApiService,
    body: serde_json::Value,
    caller: laser_contracts::CallerContext,
) -> (u16, serde_json::Value) {
    service.dispatch_json("POST", ROUTE, &body, caller)
}

fn request(action: serde_json::Value) -> serde_json::Value {
    let mut body = serde_json::json!({
        "image_data_url": png_data_url(&square(), image::ImageFormat::Png),
        "size": {"width_mm": 40.0, "height_mm": 30.0},
    });
    body.as_object_mut()
        .unwrap()
        .extend(action.as_object().unwrap().clone());
    body
}

fn decode_bitmap(result: &serde_json::Value) -> GrayImage {
    let url = result["bitmap"]["image_data_url"].as_str().unwrap();
    let payload = url.strip_prefix("data:image/png;base64,").unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload)
        .unwrap();
    image::load_from_memory(&bytes).unwrap().to_luma8()
}

fn black(image: &GrayImage) -> usize {
    image.as_raw().iter().filter(|&&p| p == 0).count()
}

#[test]
fn bitmap_actions_return_png_with_stats() {
    let temp = tempfile::tempdir().unwrap();
    let service = service_at(&temp);
    let desktop = laser_contracts::CallerContext::Desktop;

    let (status, body) = post(
        &service,
        request(serde_json::json!({"action": "denoise", "min_area_px": 3})),
        desktop.clone(),
    );
    assert_eq!(status, 200, "{body}");
    let result = &body["result"];
    assert_eq!(result["action"], "denoise");
    assert_eq!(result["stats"]["island_count"], 1);
    assert_eq!(result["stats"]["removed_island_count"], 1);
    assert!(result["cut_frame"].is_null());
    let image = decode_bitmap(result);
    assert_eq!((image.width(), image.height()), (80, 60));
    assert_eq!(result["bitmap"]["width_px"], 80);
    assert_eq!(black(&image), 40 * 30, "黑点去掉，主体不变");

    let (status, body) = post(
        &service,
        request(serde_json::json!({"action": "thicken", "radius_px": 2})),
        desktop.clone(),
    );
    assert_eq!(status, 200, "{body}");
    assert!(black(&decode_bitmap(&body["result"])) > 40 * 30);
    assert_eq!(body["result"]["warnings"], serde_json::json!([]));

    let (status, body) = post(
        &service,
        request(serde_json::json!({"action": "thin", "radius_px": 1})),
        desktop.clone(),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["stats"]["removed_island_count"], 1);
    assert_eq!(
        body["result"]["warnings"][0], "有 1 处细线变细后整条消失了",
        "1 像素黑点变细后消失并提示"
    );
}

#[test]
fn gray_input_is_binarized_with_a_warning_and_reprocess_reports_low_resolution() {
    let temp = tempfile::tempdir().unwrap();
    let service = service_at(&temp);
    let mut gray = square();
    gray.put_pixel(0, 59, Luma([200]));
    let body = serde_json::json!({
        "image_data_url": png_data_url(&gray, image::ImageFormat::Png),
        "size": {"width_mm": 40.0, "height_mm": 30.0},
        "action": "close_gaps",
        "radius_px": 1,
    });
    let (status, body) = post(&service, body, laser_contracts::CallerContext::Loopback);
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["result"]["warnings"][0],
        "原图不是纯黑白，已按中灰分界转成黑白再处理"
    );

    let (status, body) = post(
        &service,
        request(serde_json::json!({
            "action": "reprocess",
            "threshold": 128,
            "raster_px_per_mm": 20.0,
        })),
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(status, 200, "{body}");
    let image = decode_bitmap(&body["result"]);
    assert!(image.width() < 80, "重调会重新裁白边");
    assert_eq!(body["result"]["stats"]["island_count"], 1);
    assert_eq!(
        body["result"]["warnings"][0], "原图分辨率不够，按这个尺寸雕刻会有点糊",
        "40 mm × 20 px/mm 需要 800 像素，原图只有 80"
    );
}

#[test]
fn cut_frame_returns_closed_mm_paths_and_lan_callers_are_allowed() {
    let temp = tempfile::tempdir().unwrap();
    let service = service_at(&temp);
    let (status, body) = post(
        &service,
        request(serde_json::json!({
            "action": "add_cut_frame",
            "offset_mm": 2.0,
            "hang_hole_diameter_mm": 4.0,
        })),
        laser_contracts::CallerContext::Lan {
            pairing_id: "pair-1".into(),
        },
    );
    assert_eq!(status, 200, "局域网手机也能微调画布素材：{body}");
    let result = &body["result"];
    assert!(result["bitmap"].is_null());
    let paths = result["cut_frame"].as_array().unwrap();
    // 角落黑点离方块约 7.5 mm，超过两倍外扩，单独成块；挂孔挂在大块上
    assert_eq!(paths.len(), 3, "两块外框 + 挂孔");
    for path in paths {
        let points = path.as_array().unwrap();
        assert!(points.len() >= 4);
        assert_eq!(points.first(), points.last(), "闭合");
    }
    let xs: Vec<f64> = paths[0]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p[0].as_f64().unwrap())
        .collect();
    let max_x = xs.iter().copied().fold(f64::MIN, f64::max);
    // 方块右边在 30 mm，外扩 2 mm
    assert!((max_x - 32.0).abs() < 0.5, "外框右边 {max_x}");
    assert_eq!(
        result["warnings"],
        serde_json::json!(["内容分散，外框分成了 2 块，切下来是 2 个单独的件"])
    );
    let hole = paths[2].as_array().unwrap();
    let hole_x: f64 = hole.iter().map(|p| p[0].as_f64().unwrap()).sum::<f64>() / hole.len() as f64;
    assert!((hole_x - 20.0).abs() < 0.6, "挂孔在方块正上方：{hole_x}");
}

#[test]
fn invalid_requests_are_rejected_with_codes() {
    let temp = tempfile::tempdir().unwrap();
    let service = service_at(&temp);
    let desktop = laser_contracts::CallerContext::Desktop;
    let expect = |body: serde_json::Value, status: u16, code: &str| {
        let (got, reply) = post(&service, body, desktop.clone());
        assert_eq!(got, status, "{reply}");
        assert_eq!(reply["success"], false);
        assert_eq!(reply["detail"]["error_code"], code, "{reply}");
        assert!(reply["result"].as_str().is_some_and(|m| !m.is_empty()));
    };
    expect(
        request(serde_json::json!({"action": "repaint"})),
        400,
        "invalid_request",
    );
    expect(
        request(serde_json::json!({"action": "thicken", "radius_px": 0})),
        400,
        "invalid_request",
    );
    expect(
        request(serde_json::json!({"action": "add_cut_frame", "offset_mm": 50.0})),
        400,
        "invalid_request",
    );
    let mut not_data_url = request(serde_json::json!({"action": "denoise"}));
    not_data_url["image_data_url"] = serde_json::json!("https://example.invalid/a.png");
    expect(not_data_url, 400, "invalid_request");
    let mut bad_base64 = request(serde_json::json!({"action": "denoise"}));
    bad_base64["image_data_url"] = serde_json::json!("data:image/png;base64,@@@@");
    expect(bad_base64, 400, "invalid_request");
    let mut bmp = request(serde_json::json!({"action": "denoise"}));
    bmp["image_data_url"] = serde_json::json!(png_data_url(&square(), image::ImageFormat::Bmp));
    expect(bmp, 413, "image_too_large");
    let mut huge = request(serde_json::json!({"action": "denoise"}));
    huge["image_data_url"] = serde_json::json!(png_data_url(
        &GrayImage::from_pixel(
            laser_contracts::draw_ai::DRAW_AI_MAX_INPUT_LONG_SIDE_PX + 1,
            1,
            Luma([255])
        ),
        image::ImageFormat::Png
    ));
    expect(huge, 413, "image_too_large");
    let mut blank = request(serde_json::json!({"action": "denoise"}));
    blank["image_data_url"] = serde_json::json!(png_data_url(
        &GrayImage::from_pixel(20, 20, Luma([255])),
        image::ImageFormat::Png
    ));
    expect(blank, 400, "invalid_request");
    let (status, _) = service.dispatch_json(
        "POST",
        ROUTE,
        &serde_json::json!("not an object"),
        desktop.clone(),
    );
    assert_eq!(status, 400);
}

#[test]
fn process_trace_records_only_sizes_never_image_bodies() {
    let temp = tempfile::tempdir().unwrap();
    laser_runtime::settings_store::update(
        &laser_runtime::settings_store::settings_path(temp.path()),
        |map| {
            map.insert(
                laser_runtime::process_trace::SETTING_KEY.into(),
                serde_json::json!(true),
            );
            Ok(())
        },
    )
    .unwrap();
    let service = service_at(&temp);
    let body = request(serde_json::json!({"action": "thicken", "radius_px": 1}));
    let payload = body["image_data_url"]
        .as_str()
        .unwrap()
        .split_once(',')
        .unwrap()
        .1
        .to_owned();
    let (status, reply) = post(&service, body, laser_contracts::CallerContext::Desktop);
    assert_eq!(status, 200);
    let reply_payload = reply["result"]["bitmap"]["image_data_url"]
        .as_str()
        .unwrap()
        .split_once(',')
        .unwrap()
        .1
        .to_owned();
    service.process_trace().unwrap().flush();
    let trace_dir = temp.path().join(laser_runtime::process_trace::TRACE_DIR);
    let day = std::fs::read_dir(&trace_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let timeline =
        std::fs::read_to_string(day.join(laser_runtime::process_trace::TIMELINE_JSONL)).unwrap();
    let rows: Vec<serde_json::Value> = timeline
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|row: &serde_json::Value| row["route"] == ROUTE)
        .collect();
    assert_eq!(rows.len(), 2, "开始与结束各一步：{timeline}");
    assert!(rows[0]["request"]["body_bytes"].as_u64().unwrap() > 0);
    assert!(rows[1]["response"]["body_bytes"].as_u64().unwrap() > 0);
    assert!(
        rows[0]["step"]
            .as_str()
            .unwrap()
            .contains("画板本地微调图片")
    );
    assert!(!timeline.contains(&payload), "请求图片不进记录");
    assert!(!timeline.contains(&reply_payload), "结果图片不进记录");
    assert!(!day.join("laser-files").exists(), "不另存图片附件");
}

#[test]
fn local_op_refuses_when_too_many_are_in_flight() {
    let temp = tempfile::tempdir().unwrap();
    let service = service_at(&temp);
    service.draw_local_op_inflight.store(
        crate::draw_ai::LOCAL_OP_MAX_INFLIGHT,
        std::sync::atomic::Ordering::SeqCst,
    );
    let (status, body) = post(
        &service,
        request(serde_json::json!({"action": "denoise"})),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["detail"]["error_code"], "draw_ai_busy");
    service
        .draw_local_op_inflight
        .store(0, std::sync::atomic::Ordering::SeqCst);
    let (status, _) = post(
        &service,
        request(serde_json::json!({"action": "denoise"})),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(status, 200, "名额释放后照常处理");
    assert_eq!(
        service
            .draw_local_op_inflight
            .load(std::sync::atomic::Ordering::SeqCst),
        0,
        "处理完归还名额"
    );
}
