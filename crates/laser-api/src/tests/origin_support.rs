use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

fn deterministic_gray_png_bytes(w: u32, h: u32) -> Vec<u8> {
    let mut img = image::GrayImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let v = if x < 4 || x >= w - 4 || y < 4 || y >= h - 4 {
                255
            } else if x < w / 2 && y < h / 2 {
                20
            } else if x >= w / 2 && y >= h / 2 {
                120
            } else if (x + y) % 3 == 0 {
                60
            } else {
                220
            };
            img.put_pixel(x, y, image::Luma([v]));
        }
    }
    let mut out = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut out);
    image::ImageEncoder::write_image(encoder, img.as_raw(), w, h, image::ExtendedColorType::L8)
        .expect("encode deterministic gray png");
    out
}

fn png_data_url(bytes: &[u8]) -> String {
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

fn sample_draw_scene() -> serde_json::Value {
    serde_json::json!({
        "elements": [
            {
                "id": "rect-fill",
                "type": "rectangle",
                "x": 10.0,
                "y": 10.0,
                "width": 60.0,
                "height": 40.0,
                "strokeColor": "#1e1e1e",
                "backgroundColor": "#1e1e1e",
                "strokeWidth": 1
            },
            {
                "id": "rect-outer",
                "type": "rectangle",
                "x": 0.0,
                "y": 0.0,
                "width": 100.0,
                "height": 80.0,
                "strokeColor": "#e03131",
                "backgroundColor": "transparent",
                "strokeWidth": 1
            }
        ]
    })
}

fn sample_layered_scene() -> serde_json::Value {
    serde_json::json!({
        "elements": [
            {
                "id": "img-layer",
                "type": "image",
                "x": 0.0,
                "y": 0.0,
                "width": 40.0,
                "height": 40.0
            },
            {
                "id": "eng-layer",
                "type": "rectangle",
                "x": 50.0,
                "y": 10.0,
                "width": 40.0,
                "height": 30.0,
                "strokeColor": "#1864ab",
                "backgroundColor": "#1864ab",
                "strokeWidth": 1
            },
            {
                "id": "cut-layer",
                "type": "rectangle",
                "x": 0.0,
                "y": 0.0,
                "width": 100.0,
                "height": 60.0,
                "strokeColor": "#e03131",
                "backgroundColor": "transparent",
                "strokeWidth": 1
            }
        ]
    })
}

#[derive(Debug, Clone, PartialEq)]
struct BurnSegment {
    start: (f64, f64),
    end: (f64, f64),
    power: f64,
    air_on: bool,
    line_index: usize,
}

#[derive(Debug)]
struct SimulatedGcode {
    final_pos: (f64, f64),
    final_laser_on: bool,
    final_air_on: bool,
    burn_segments: Vec<BurnSegment>,
    burn_bounds: Option<(f64, f64, f64, f64)>,
    motion_bounds: (f64, f64, f64, f64),
    pos_after_line: Vec<(f64, f64)>,
    rapid_with_laser_on: bool,
    burn_without_feed: bool,
    move_after_m2: bool,
}

/// 真实按 GRBL/FluidNC 语义逐行解析执行 G-code（跟踪 G20/G21、G90/G91、G92、M3/M4/M5、M7/M8/M9、S、F、G0/G1）：
/// - 每条 `G0` 移动时必须 `S=0` 或已 `M5`（哪怕处于 `M4` 动态模式，带 `S>0` 空走也判违规）；
/// - 关光/关气泵状态在执行 `M2`/`M30` 之前采样，避免被 `M2` 隐式复位掩盖漏写 `M5`/`M9`。
fn simulate_gcode_from<'a>(
    lines: impl IntoIterator<Item = &'a str>,
    initial_mpos: (f64, f64),
) -> SimulatedGcode {
    let (mut px, mut py) = initial_mpos;
    let (mut ox, mut oy) = (0.0_f64, 0.0_f64);
    let mut unit = 1.0_f64;
    let mut absolute = true;
    let mut motion = 0_i32;
    let mut spindle = 5_i32;
    let mut power = 0.0_f64;
    let mut air_on = false;
    let mut feed_rate: Option<f64> = None;
    let mut ended = false;
    let mut laser_on_before_m2: Option<bool> = None;
    let mut air_on_before_m2: Option<bool> = None;
    let mut rapid_with_laser_on = false;
    let mut burn_without_feed = false;
    let mut move_after_m2 = false;
    let mut burn_segments = Vec::new();
    let mut burn_bounds: Option<(f64, f64, f64, f64)> = None;
    let mut motion_bounds = (
        initial_mpos.0,
        initial_mpos.0,
        initial_mpos.1,
        initial_mpos.1,
    );
    let mut pos_after_line = Vec::new();

    for (line_index, line) in lines.into_iter().enumerate() {
        let mut any = false;
        let mut has_g92 = false;
        let mut has_g92_reset = false;
        let mut has_m2 = false;
        let mut x: Option<f64> = None;
        let mut y: Option<f64> = None;
        let mut has_z = false;
        laser_core::gcode::for_each_firmware_word(line, |letter, val| {
            any = true;
            match letter {
                b'G' => {
                    let r = val.round();
                    if (val - r).abs() < 1e-9 {
                        match r as i32 {
                            0..=3 => motion = r as i32,
                            20 => unit = 25.4,
                            21 => unit = 1.0,
                            90 => absolute = true,
                            91 => absolute = false,
                            92 => has_g92 = true,
                            _ => {}
                        }
                    } else if ((val * 10.0).round() as i32) == 921
                        || ((val * 10.0).round() as i32) == 922
                    {
                        has_g92_reset = true;
                    }
                }
                b'M' => {
                    let r = val.round() as i32;
                    if (val - f64::from(r)).abs() < 1e-9 {
                        match r {
                            2 | 30 => has_m2 = true,
                            3 => spindle = 3,
                            4 => spindle = 4,
                            5 => spindle = 5,
                            7 | 8 => air_on = true,
                            9 => air_on = false,
                            _ => {}
                        }
                    }
                }
                b'S' => power = val,
                b'F' if val > 0.0 => feed_rate = Some(val),
                b'X' => x = Some(val),
                b'Y' => y = Some(val),
                b'Z' => has_z = true,
                _ => {}
            }
        });
        if any {
            if has_g92_reset {
                ox = 0.0;
                oy = 0.0;
            } else if has_g92 {
                if let Some(vx) = x {
                    ox = px - vx * unit;
                }
                if let Some(vy) = y {
                    oy = py - vy * unit;
                }
                if x.is_none() && y.is_none() && !has_z {
                    ox = px;
                    oy = py;
                }
            } else if x.is_some() || y.is_some() {
                if ended {
                    move_after_m2 = true;
                }
                let nx = match x {
                    None => px,
                    Some(v) if absolute => ox + v * unit,
                    Some(v) => px + v * unit,
                };
                let ny = match y {
                    None => py,
                    Some(v) if absolute => oy + v * unit,
                    Some(v) => py + v * unit,
                };
                motion_bounds.0 = motion_bounds.0.min(nx);
                motion_bounds.1 = motion_bounds.1.max(nx);
                motion_bounds.2 = motion_bounds.2.min(ny);
                motion_bounds.3 = motion_bounds.3.max(ny);
                // 每条 G0 移动时必须 S=0 或已 M5，避免依赖控制器 M4 隐式关光
                if motion == 0 && spindle != 5 && power > 0.0 {
                    rapid_with_laser_on = true;
                }
                let len = (nx - px).hypot(ny - py);
                if len > 1e-9 {
                    let laser_on = power > 0.0 && (spindle == 3 || (spindle == 4 && motion != 0));
                    if laser_on {
                        if feed_rate.is_none() {
                            burn_without_feed = true;
                        }
                        burn_segments.push(BurnSegment {
                            start: (px, py),
                            end: (nx, ny),
                            power,
                            air_on,
                            line_index,
                        });
                        burn_bounds = Some(match burn_bounds {
                            None => (px.min(nx), px.max(nx), py.min(ny), py.max(ny)),
                            Some((x0, x1, y0, y1)) => (
                                x0.min(px).min(nx),
                                x1.max(px).max(nx),
                                y0.min(py).min(ny),
                                y1.max(py).max(ny),
                            ),
                        });
                    }
                }
                px = nx;
                py = ny;
            }
            if has_m2 {
                // 在执行 M2 之前取关光与关气泵状态，漏写 M5/M9 必被捕获
                if laser_on_before_m2.is_none() {
                    laser_on_before_m2 = Some(spindle != 5);
                    air_on_before_m2 = Some(air_on);
                }
                spindle = 5;
                power = 0.0;
                air_on = false;
                ended = true;
            }
        }
        pos_after_line.push((px, py));
    }

    SimulatedGcode {
        final_pos: (px, py),
        final_laser_on: laser_on_before_m2.unwrap_or(false) || spindle != 5,
        final_air_on: air_on_before_m2.unwrap_or(false) || air_on,
        burn_segments,
        burn_bounds,
        motion_bounds,
        pos_after_line,
        rapid_with_laser_on,
        burn_without_feed,
        move_after_m2,
    }
}

fn simulate_gcode(gcode: &str) -> SimulatedGcode {
    simulate_gcode_from(gcode.lines(), (0.0, 0.0))
}

/// 独立核对续雕程序：预期出光段与终点完全来自原刀路独立模拟结果，绝不调用 `build_resume_plan` 算预期。
fn assert_resume_matches_original(
    label: &str,
    orig_sim: &SimulatedGcode,
    resume_line: usize,
    origin_mpos: (f64, f64),
    resumed_lines: &[String],
    decel_mpos: (f64, f64),
) {
    let expected: Vec<&BurnSegment> = orig_sim
        .burn_segments
        .iter()
        .filter(|seg| seg.line_index >= resume_line)
        .collect();
    let resumed = simulate_gcode_from(resumed_lines.iter().map(String::as_str), decel_mpos);
    assert!(
        !resumed.rapid_with_laser_on,
        "{label} (line={resume_line}) 续雕过程 G0 必须 S=0 或已 M5"
    );
    assert!(
        !resumed.move_after_m2,
        "{label} (line={resume_line}) 续雕 M2 后不得移动"
    );
    assert!(
        !resumed.final_laser_on,
        "{label} (line={resume_line}) 续雕 M2 前必须已 M5 关光"
    );
    assert!(
        !resumed.final_air_on,
        "{label} (line={resume_line}) 续雕 M2 前必须已关气泵"
    );
    assert!(
        !resumed.burn_without_feed,
        "{label} (line={resume_line}) 续雕出光段缺少模态进给率 F"
    );
    assert!(
        (resumed.final_pos.0 - origin_mpos.0).abs() < 0.002
            && (resumed.final_pos.1 - origin_mpos.1).abs() < 0.002,
        "{label} (line={resume_line}) 续雕结束未回到起点 {origin_mpos:?}，实际 {:?}",
        resumed.final_pos
    );
    assert_eq!(
        resumed.burn_segments.len(),
        expected.len(),
        "{label} (line={resume_line}) 续雕出光段数与原刀路剩余段数不一致: resumed={}, expected={}",
        resumed.burn_segments.len(),
        expected.len()
    );
    for (idx, (exp, act)) in expected
        .iter()
        .zip(resumed.burn_segments.iter())
        .enumerate()
    {
        assert!(
            (exp.start.0 - act.start.0).abs() < 0.002
                && (exp.start.1 - act.start.1).abs() < 0.002
                && (exp.end.0 - act.end.0).abs() < 0.002
                && (exp.end.1 - act.end.1).abs() < 0.002
                && (exp.power - act.power).abs() < 1e-6
                && exp.air_on == act.air_on,
            "{label} (line={resume_line}) seg[{idx}] 续雕物理出光段偏离原刀路剩余段:\n  expected={exp:?}\n  actual  ={act:?}"
        );
    }
}

fn read_f32_le(bytes: &[u8], off: usize) -> f32 {
    f32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
}

fn build_origin_test_service(
    temp: &tempfile::TempDir,
    air: laser_contracts::AirAssistCapability,
) -> (ApiService, std::path::PathBuf, String) {
    let up = temp.path().join("uploads");
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&up).unwrap();
    std::fs::create_dir_all(&gen_dir).unwrap();
    let png = deterministic_gray_png_bytes(40, 30);
    std::fs::write(up.join("sample.png"), &png).unwrap();
    let data_url = png_data_url(&png);

    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_store(Arc::new(laser_runtime::MemoryStore::new()))
    .with_upload_root(up.clone())
    .with_generated_root(gen_dir.clone())
    .with_preview_roots(vec![gen_dir.clone(), up]);

    if let laser_contracts::AirAssistCapability::Present { command } = air {
        let air_json = crate::connection::air_assist_capability_json(
            laser_contracts::AirAssistCapability::Present { command },
        );
        service.remember_verified_connection_with_capabilities(
            &laser_device::ConnectionSpec::Tcp {
                host: "127.0.0.1".into(),
                port: 23,
            },
            None,
            Some(&air_json),
        );
    }
    (service, gen_dir, data_url)
}

/// 验收 4：不传 `origin` 的产物与改动前逐字节相同，显式 `origin="lower_left"` 与省略完全相同，
/// 且修改全局文字起点 `laser_text_origin="center"` 不影响照片与画板默认行为。
#[test]
fn no_origin_omitted_is_byte_identical_to_pre_change_baseline() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _gen_dir, data_url) =
        build_origin_test_service(&temp, laser_contracts::AirAssistCapability::Unknown);

    // 即使显式把全局文字起点切到 center，照片与画板不传 origin 仍必须保持左下角且逐字节一致
    let set_global = post_json(
        &service,
        "/api/text-origin",
        &serde_json::json!({"origin": "center"}),
    );
    assert_eq!(set_global["success"], true, "{set_global}");

    let baseline: [(&str, &str); 18] = [
        (
            "img_raster_bin_p1",
            "41478908fa8ffff38ba0bc171b6807e73056a497aab114d119b3bcbad3099f0d",
        ),
        (
            "img_raster_bin_p2",
            "8f1202850eab4b69b1964d3ec0fbf9f92ef9c4ed2426f7e811470805b1a64add",
        ),
        (
            "img_raster_gray_p1",
            "f645c9f08a072e9ef519f4a071a432e80a2b86bbb5a8767a8ef82ddb27d2186f",
        ),
        (
            "img_raster_gray_p2",
            "39d9bcbd22e842c1a6689cb813259115e75e91ee6a2b988665641be6f9e7be1b",
        ),
        (
            "img_pass_through_p1",
            "aaf6403c64576c1e9c8a56ada6cc49746703cf2b39146f2aca77197e1b7a4a01",
        ),
        (
            "img_pass_through_p2",
            "a148c51a936ea6850072f4102b903cfc59c8b1e3121d6d817bfe68dc327590eb",
        ),
        (
            "img_raster_deferred_p1",
            "41478908fa8ffff38ba0bc171b6807e73056a497aab114d119b3bcbad3099f0d",
        ),
        (
            "img_raster_deferred_p2",
            "8f1202850eab4b69b1964d3ec0fbf9f92ef9c4ed2426f7e811470805b1a64add",
        ),
        (
            "img_outline_p1",
            "311eddfd77afff898419e547034b855052a4dab0ae2a9e29c1410a35fcc36113",
        ),
        (
            "img_outline_p2",
            "a63899cceab0b625dd4cc945585c676b8bf3c0a3284b7af83d757ba930d8b6ca",
        ),
        (
            "draw_vector_p1",
            "620267a1376a31071a447c07a2d21f08744c44b5fdab92c52285432a511dc9e9",
        ),
        (
            "draw_vector_p2",
            "86e07cbcf3f0b000d22d16b4fd83524bbc6b55d04a8e2939d278d589f158de2b",
        ),
        (
            "draw_outline_p1",
            "311eddfd77afff898419e547034b855052a4dab0ae2a9e29c1410a35fcc36113",
        ),
        (
            "draw_outline_p2",
            "a63899cceab0b625dd4cc945585c676b8bf3c0a3284b7af83d757ba930d8b6ca",
        ),
        (
            "draw_raster_sync_p1",
            "f9bcb3edb8cc92b4de081145d2a10c50ff1f3bb31fba043c4b36d0670400a0f3",
        ),
        (
            "draw_raster_sync_p2",
            "f962f0f7df6158cae095e5ee1807128d65a643f6b78e7ac0b815e5f3bf3338bd",
        ),
        (
            "draw_raster_deferred_p1",
            "f9bcb3edb8cc92b4de081145d2a10c50ff1f3bb31fba043c4b36d0670400a0f3",
        ),
        (
            "draw_raster_deferred_p2",
            "f962f0f7df6158cae095e5ee1807128d65a643f6b78e7ac0b815e5f3bf3338bd",
        ),
    ];
    let layers_baseline: [(&str, &str); 2] = [
        (
            "draw_layers_p1",
            "f31f74f8402e7f930f192a5d66cf7bfac20eb8b2eef2c70606f72e59c925b444",
        ),
        (
            "draw_layers_p2",
            "a10e61a60374a06470177a36360ef9e4ad48f1f5c4304dab3684a1cbe27f4f9f",
        ),
    ];
    let expected: std::collections::HashMap<&str, &str> =
        baseline.into_iter().chain(layers_baseline).collect();

    for explicit_ll in [false, true] {
        let with_opt_ll = |mut body: serde_json::Value| {
            if explicit_ll {
                body["origin"] = serde_json::json!("lower_left");
            }
            body
        };
        let check = |key: &str, resp: serde_json::Value, is_deferred: bool| {
            assert_eq!(
                resp["success"], true,
                "{key} explicit_ll={explicit_ll}: {resp}"
            );
            let res = if is_deferred {
                let wf_id = resp["result"]["workflow_id"].as_str().unwrap().to_owned();
                service.ensure_gcode_materialized(&wf_id).unwrap();
                post_json(
                    &service,
                    "/api/workflow",
                    &serde_json::json!({"action": "status", "workflow_id": wf_id}),
                )
            } else {
                resp
            };
            let sha = res["result"]["artifacts"]["gcode_sha256"].as_str().unwrap();
            assert_eq!(
                sha, expected[key],
                "{key} (explicit_ll={explicit_ll}) 必须与改动前逐字节一致"
            );
            assert_eq!(res["result"]["artifacts"]["origin"], "lower_left");
        };

        for passes in [1_u32, 2] {
            check(
                &format!("img_raster_bin_p{passes}"),
                post_json(
                    &service,
                    "/api/workflow",
                    &with_opt_ll(serde_json::json!({
                        "action": "preview", "source_type": "image", "image_file": "sample.png",
                        "material": "椴木", "thickness_mm": 3.0, "width_mm": 20.0, "height_mm": 15.0,
                        "pixel_size_mm": 0.2, "image_mode": "dither",
                        "fill_options": {"overscan_mm": 1.0},
                        "manual_params": {"power_percent": 50, "feed_rate": 1800, "passes": passes}
                    })),
                ),
                false,
            );
            check(
                &format!("img_raster_gray_p{passes}"),
                post_json(
                    &service,
                    "/api/workflow",
                    &with_opt_ll(serde_json::json!({
                        "action": "preview", "source_type": "image", "image_file": "sample.png",
                        "material": "椴木", "thickness_mm": 3.0, "width_mm": 20.0, "height_mm": 15.0,
                        "pixel_size_mm": 0.2, "image_mode": "grayscale", "gray_levels": 8,
                        "fill_options": {"overscan_mm": 1.0},
                        "manual_params": {"power_percent": 50, "feed_rate": 1800, "passes": passes}
                    })),
                ),
                false,
            );
            check(
                &format!("img_pass_through_p{passes}"),
                post_json(
                    &service,
                    "/api/workflow",
                    &with_opt_ll(serde_json::json!({
                        "action": "preview", "source_type": "image", "image_file": "sample.png",
                        "material": "椴木", "thickness_mm": 3.0, "width_mm": 10.0,
                        "pass_through": true, "image_mode": "dither",
                        "fill_options": {"overscan_mm": 1.0},
                        "manual_params": {"power_percent": 50, "feed_rate": 1800, "passes": passes}
                    })),
                ),
                false,
            );
            check(
                &format!("img_raster_deferred_p{passes}"),
                post_json(
                    &service,
                    "/api/workflow",
                    &with_opt_ll(serde_json::json!({
                        "action": "preview", "source_type": "image", "image_file": "sample.png",
                        "material": "椴木", "thickness_mm": 3.0, "width_mm": 20.0, "height_mm": 15.0,
                        "pixel_size_mm": 0.2, "image_mode": "dither", "defer_gcode": true,
                        "fill_options": {"overscan_mm": 1.0},
                        "manual_params": {"power_percent": 50, "feed_rate": 1800, "passes": passes}
                    })),
                ),
                true,
            );
            check(
                &format!("img_outline_p{passes}"),
                post_json(
                    &service,
                    "/api/workflow",
                    &with_opt_ll(serde_json::json!({
                        "action": "preview", "source_type": "image", "image_file": "sample.png",
                        "material": "椴木", "thickness_mm": 3.0, "width_mm": 20.0, "height_mm": 15.0,
                        "engraving_mode": "outline",
                        "manual_params": {"power_percent": 50, "feed_rate": 1200, "passes": passes}
                    })),
                ),
                false,
            );
            check(
                &format!("draw_vector_p{passes}"),
                post_json(
                    &service,
                    "/api/draw/preview",
                    &with_opt_ll(serde_json::json!({
                        "image_data_url": data_url, "scene_json": sample_draw_scene(),
                        "material": "椴木", "thickness_mm": 3.0, "mode": "vector",
                        "width_mm": 40.0, "height_mm": 30.0,
                        "fill_options": {"overscan_mm": 1.0},
                        "manual_params": {"power_percent": 50, "feed_rate": 1500, "passes": passes}
                    })),
                ),
                false,
            );
            check(
                &format!("draw_outline_p{passes}"),
                post_json(
                    &service,
                    "/api/draw/preview",
                    &with_opt_ll(serde_json::json!({
                        "image_data_url": data_url,
                        "material": "椴木", "thickness_mm": 3.0, "mode": "outline",
                        "width_mm": 20.0, "height_mm": 15.0,
                        "manual_params": {"power_percent": 50, "feed_rate": 1200, "passes": passes}
                    })),
                ),
                false,
            );
            check(
                &format!("draw_raster_sync_p{passes}"),
                post_json(
                    &service,
                    "/api/draw/preview",
                    &with_opt_ll(serde_json::json!({
                        "image_data_url": data_url,
                        "material": "椴木", "thickness_mm": 3.0, "mode": "raster",
                        "width_mm": 20.0, "height_mm": 15.0,
                        "fill_options": {"overscan_mm": 1.0},
                        "manual_params": {"power_percent": 50, "feed_rate": 1800, "passes": passes}
                    })),
                ),
                false,
            );
            check(
                &format!("draw_raster_deferred_p{passes}"),
                post_json(
                    &service,
                    "/api/draw/preview",
                    &with_opt_ll(serde_json::json!({
                        "image_data_url": data_url,
                        "material": "椴木", "thickness_mm": 3.0, "mode": "raster",
                        "width_mm": 20.0, "height_mm": 15.0, "defer_gcode": true,
                        "fill_options": {"overscan_mm": 1.0},
                        "manual_params": {"power_percent": 50, "feed_rate": 1800, "passes": passes}
                    })),
                ),
                true,
            );
            check(
                &format!("draw_layers_p{passes}"),
                post_json(
                    &service,
                    "/api/draw/preview",
                    &with_opt_ll(serde_json::json!({
                        "image_data_url": data_url, "scene_json": sample_layered_scene(),
                        "material": "椴木", "thickness_mm": 3.0,
                        "width_mm": 50.0, "height_mm": 30.0,
                        "fill_options": {"overscan_mm": 1.0},
                        "layers": {
                            "version": 1,
                            "raster_image_data_url": data_url,
                            "raster_frame": {"x": 0.0, "y": 0.0, "width": 40.0, "height": 40.0},
                            "items": [
                                {"kind": "image", "element_ids": ["img-layer"], "power_percent": 40, "feed_rate": 1800, "passes": passes},
                                {"kind": "engrave", "element_ids": ["eng-layer"], "vector_style": "canvas", "power_percent": 50, "feed_rate": 1500, "passes": passes},
                                {"kind": "cut", "element_ids": ["cut-layer"], "power_percent": 90, "feed_rate": 400, "passes": passes}
                            ]
                        }
                    })),
                ),
                false,
            );
        }
    }
}

/// 验收 1：全矩阵（图片光栅/灰度/直通/延迟/轮廓 × 画板矢量/轮廓/光栅/延迟/多图层(有无气泵)）×
/// 两种起点 × 单遍/多遍 × 有无过扫描，通过真实 G-code 解析器验证出光平移等价、回起点关光、
/// 无多余出光、边框与凸包一致、延迟落盘与同步逐字节一致、MTPB 孪生包边界一致。
#[test]
fn all_write_paths_origin_matrix_verified_by_gcode_parser() {
    let temp = tempfile::tempdir().unwrap();
    let (service, gen_dir, data_url) = build_origin_test_service(
        &temp,
        laser_contracts::AirAssistCapability::Present {
            command: laser_contracts::AirAssistCommand::M8,
        },
    );

    struct PathCase {
        name: String,
        route: &'static str,
        body: serde_json::Value,
        deferred: bool,
        expected_shift: (f64, f64),
        check_twin_bundle: bool,
    }

    let mut cases: Vec<PathCase> = Vec::new();
    for passes in [1_u32, 2] {
        for overscan in [0.0_f64, 2.0] {
            // 图片光栅（二值同步）
            cases.push(PathCase {
                name: format!("img_raster_bin_p{passes}_os{overscan}"),
                route: "/api/workflow",
                body: serde_json::json!({
                    "action": "preview", "source_type": "image", "image_file": "sample.png",
                    "material": "椴木", "thickness_mm": 3.0, "width_mm": 20.0, "height_mm": 15.0,
                    "pixel_size_mm": 0.2, "image_mode": "dither",
                    "fill_options": {"overscan_mm": overscan},
                    "manual_params": {"power_percent": 50, "feed_rate": 1800, "passes": passes}
                }),
                deferred: false,
                expected_shift: (overscan + 10.0, 7.5),
                check_twin_bundle: true,
            });
            // 图片光栅（灰度同步）
            cases.push(PathCase {
                name: format!("img_raster_gray_p{passes}_os{overscan}"),
                route: "/api/workflow",
                body: serde_json::json!({
                    "action": "preview", "source_type": "image", "image_file": "sample.png",
                    "material": "椴木", "thickness_mm": 3.0, "width_mm": 20.0, "height_mm": 15.0,
                    "pixel_size_mm": 0.2, "image_mode": "grayscale", "gray_levels": 8,
                    "fill_options": {"overscan_mm": overscan},
                    "manual_params": {"power_percent": 50, "feed_rate": 1800, "passes": passes}
                }),
                deferred: false,
                expected_shift: (overscan + 10.0, 7.5),
                check_twin_bundle: true,
            });
            // 图片直通
            cases.push(PathCase {
                name: format!("img_pass_through_p{passes}_os{overscan}"),
                route: "/api/workflow",
                body: serde_json::json!({
                    "action": "preview", "source_type": "image", "image_file": "sample.png",
                    "material": "椴木", "thickness_mm": 3.0, "width_mm": 10.0,
                    "pass_through": true, "image_mode": "dither",
                    "fill_options": {"overscan_mm": overscan},
                    "manual_params": {"power_percent": 50, "feed_rate": 1800, "passes": passes}
                }),
                deferred: false,
                expected_shift: (overscan + 5.0, 3.75),
                check_twin_bundle: true,
            });
            // 图片延迟落盘
            cases.push(PathCase {
                name: format!("img_raster_deferred_p{passes}_os{overscan}"),
                route: "/api/workflow",
                body: serde_json::json!({
                    "action": "preview", "source_type": "image", "image_file": "sample.png",
                    "material": "椴木", "thickness_mm": 3.0, "width_mm": 20.0, "height_mm": 15.0,
                    "pixel_size_mm": 0.2, "image_mode": "dither", "defer_gcode": true,
                    "fill_options": {"overscan_mm": overscan},
                    "manual_params": {"power_percent": 50, "feed_rate": 1800, "passes": passes}
                }),
                deferred: true,
                expected_shift: (overscan + 10.0, 7.5),
                check_twin_bundle: true,
            });
            // 画板矢量
            cases.push(PathCase {
                name: format!("draw_vector_p{passes}_os{overscan}"),
                route: "/api/draw/preview",
                body: serde_json::json!({
                    "image_data_url": data_url, "scene_json": sample_draw_scene(),
                    "material": "椴木", "thickness_mm": 3.0, "mode": "vector",
                    "width_mm": 40.0, "height_mm": 30.0,
                    "fill_options": {"overscan_mm": overscan},
                    "manual_params": {"power_percent": 50, "feed_rate": 1500, "passes": passes}
                }),
                deferred: false,
                expected_shift: (20.0, 15.0),
                check_twin_bundle: false,
            });
            // 画板光栅（同步 + 延迟）
            for deferred in [false, true] {
                cases.push(PathCase {
                    name: format!(
                        "draw_raster_{}_p{passes}_os{overscan}",
                        if deferred { "def" } else { "sync" }
                    ),
                    route: "/api/draw/preview",
                    body: serde_json::json!({
                        "image_data_url": data_url,
                        "material": "椴木", "thickness_mm": 3.0, "mode": "raster",
                        "width_mm": 20.0, "height_mm": 15.0, "defer_gcode": deferred,
                        "fill_options": {"overscan_mm": overscan},
                        "manual_params": {"power_percent": 50, "feed_rate": 1800, "passes": passes}
                    }),
                    deferred,
                    expected_shift: (overscan + 10.0, 7.5),
                    check_twin_bundle: true,
                });
            }
            // 画板多图层（关气泵 + 开 M8 气泵）
            for air in [false, true] {
                cases.push(PathCase {
                    name: format!("draw_layers_air{air}_p{passes}_os{overscan}"),
                    route: "/api/draw/preview",
                    body: serde_json::json!({
                        "image_data_url": data_url, "scene_json": sample_layered_scene(),
                        "material": "椴木", "thickness_mm": 3.0,
                        "width_mm": 50.0, "height_mm": 30.0,
                        "fill_options": {"overscan_mm": overscan},
                        "layers": {
                            "version": 1,
                            "raster_image_data_url": data_url,
                            "raster_frame": {"x": 0.0, "y": 0.0, "width": 40.0, "height": 40.0},
                            "items": [
                                {"kind": "image", "element_ids": ["img-layer"], "power_percent": 40, "feed_rate": 1800, "passes": passes, "air": false},
                                {"kind": "engrave", "element_ids": ["eng-layer"], "vector_style": "canvas", "power_percent": 50, "feed_rate": 1500, "passes": passes, "air": false},
                                {"kind": "cut", "element_ids": ["cut-layer"], "power_percent": 90, "feed_rate": 400, "passes": passes, "air": air}
                            ]
                        }
                    }),
                    deferred: false,
                    expected_shift: (20.0, 15.0),
                    check_twin_bundle: false,
                });
            }
        }
        // 图片轮廓 & 画板轮廓（无过扫描）
        cases.push(PathCase {
            name: format!("img_outline_p{passes}"),
            route: "/api/workflow",
            body: serde_json::json!({
                "action": "preview", "source_type": "image", "image_file": "sample.png",
                "material": "椴木", "thickness_mm": 3.0, "width_mm": 20.0, "height_mm": 15.0,
                "engraving_mode": "outline",
                "manual_params": {"power_percent": 50, "feed_rate": 1200, "passes": passes}
            }),
            deferred: false,
            expected_shift: (10.0, 7.5),
            check_twin_bundle: false,
        });
        cases.push(PathCase {
            name: format!("draw_outline_p{passes}"),
            route: "/api/draw/preview",
            body: serde_json::json!({
                "image_data_url": data_url,
                "material": "椴木", "thickness_mm": 3.0, "mode": "outline",
                "width_mm": 20.0, "height_mm": 15.0,
                "manual_params": {"power_percent": 50, "feed_rate": 1200, "passes": passes}
            }),
            deferred: false,
            expected_shift: (10.0, 7.5),
            check_twin_bundle: false,
        });
    }

    // 同步 vs 延迟物化 center 逐字节对照映射
    let mut center_shas: std::collections::HashMap<String, String> = Default::default();

    for case in &cases {
        let run_for = |origin: &str| {
            let mut body = case.body.clone();
            body["origin"] = serde_json::json!(origin);
            let resp = post_json(&service, case.route, &body);
            assert_eq!(resp["success"], true, "{} ({origin}): {resp}", case.name);
            let wf_id = resp["result"]["workflow_id"].as_str().unwrap().to_owned();
            let final_rec = if case.deferred {
                assert_eq!(
                    resp["result"]["artifacts"]["gcode_materializing"], true,
                    "{} ({origin})",
                    case.name
                );
                service.ensure_gcode_materialized(&wf_id).unwrap();
                post_json(
                    &service,
                    "/api/workflow",
                    &serde_json::json!({"action": "status", "workflow_id": wf_id}),
                )
            } else {
                resp
            };
            let artifacts = &final_rec["result"]["artifacts"];
            assert_eq!(artifacts["origin"], origin, "{}", case.name);
            let gcode_file = artifacts["gcode_file"].as_str().unwrap();
            let gcode_bytes = std::fs::read(gen_dir.join(gcode_file)).unwrap();
            let disk_sha = crate::sha256_hex(&gcode_bytes);
            assert_eq!(
                artifacts["gcode_sha256"].as_str().unwrap(),
                disk_sha,
                "{} ({origin}): 冻结 SHA-256 必须等于落盘文件",
                case.name
            );
            let gcode = String::from_utf8(gcode_bytes).unwrap();
            let non_empty_lines = gcode.lines().filter(|l| !l.trim().is_empty()).count();
            assert_eq!(
                artifacts["gcode_lines"].as_u64().unwrap() as usize,
                non_empty_lines,
                "{} ({origin}): gcode_lines 必须等于实际非空行数",
                case.name
            );
            let sim = simulate_gcode(&gcode);
            assert!(
                !sim.rapid_with_laser_on,
                "{} ({origin}) 快速空走不得出光",
                case.name
            );
            assert!(
                !sim.move_after_m2,
                "{} ({origin}) M2 后不得有移动",
                case.name
            );
            assert!(
                !sim.final_laser_on,
                "{} ({origin}) 结束时必须关光",
                case.name
            );
            assert!(
                !sim.final_air_on,
                "{} ({origin}) 结束时必须关气泵",
                case.name
            );
            assert!(
                !sim.burn_segments.is_empty(),
                "{} ({origin}) 必须有出光段",
                case.name
            );
            if origin == "center" {
                assert!(
                    sim.final_pos.0.abs() < 0.002 && sim.final_pos.1.abs() < 0.002,
                    "{} (center) 结束时必须回到起点 (0,0)，实际 {:?}",
                    case.name,
                    sim.final_pos
                );
            }

            // 核对 frame_mm 包含全部出光范围；center 下 frame_mm 严格关于 (0,0) 对称
            let frame = &artifacts["frame_mm"];
            let f_min_x = frame["min_x"].as_f64().unwrap();
            let f_max_x = frame["max_x"].as_f64().unwrap();
            let f_min_y = frame["min_y"].as_f64().unwrap();
            let f_max_y = frame["max_y"].as_f64().unwrap();
            let (bx0, bx1, by0, by1) = sim.burn_bounds.unwrap();
            assert!(
                bx0 >= f_min_x - 0.02
                    && bx1 <= f_max_x + 0.02
                    && by0 >= f_min_y - 0.02
                    && by1 <= f_max_y + 0.02,
                "{} ({origin}) 出光范围 ({bx0:.3}..{bx1:.3}, {by0:.3}..{by1:.3}) 超出 frame_mm ({f_min_x:.3}..{f_max_x:.3}, {f_min_y:.3}..{f_max_y:.3})",
                case.name
            );
            if origin == "center" {
                assert!(
                    (f_min_x + f_max_x).abs() < 1e-6 && (f_min_y + f_max_y).abs() < 1e-6,
                    "{} (center) frame_mm 必须以激光头为中心对称: {frame}",
                    case.name
                );
            }

            // 核对 frame_hull_mm 与真实 burn_hull(&gcode) 一致
            let parsed_hull = laser_core::gcode::burn_hull(&gcode);
            let art_hull = artifacts["frame_hull_mm"].as_array();
            match (&parsed_hull, art_hull) {
                (Some(expected_pts), Some(actual_pts)) => {
                    assert_eq!(
                        expected_pts.len(),
                        actual_pts.len(),
                        "{} ({origin})",
                        case.name
                    );
                    for (e, a) in expected_pts.iter().zip(actual_pts.iter()) {
                        let ax = a[0].as_f64().unwrap();
                        let ay = a[1].as_f64().unwrap();
                        assert!(
                            (e.0 - ax).abs() < 0.01 && (e.1 - ay).abs() < 0.01,
                            "{} ({origin}) hull 点偏差: expected={e:?}, actual=({ax},{ay})",
                            case.name
                        );
                    }
                }
                (None, None) => {}
                other => panic!("{} ({origin}) hull 存在性不一致: {other:?}", case.name),
            }

            // 核对直连工时估算与解析 G-code 估算一致
            let parsed_est = laser_core::gcode::estimate_time_with(
                &gcode,
                &laser_core::gcode::MotionProfile::default(),
            );
            let reported_sec = artifacts["time_estimate"]["estimated_seconds"]
                .as_f64()
                .unwrap();
            assert!(
                (reported_sec - parsed_est.estimated_seconds).abs() <= 0.15,
                "{} ({origin}) 工时估算偏差: reported={reported_sec}, parsed={}",
                case.name,
                parsed_est.estimated_seconds
            );

            // 核对 motion_extents 与模拟器运动包络一致
            let ext = laser_core::gcode::motion_extents(&gcode).unwrap().unwrap();
            assert!(
                (ext.min_x - sim.motion_bounds.0).abs() < 0.002
                    && (ext.max_x - sim.motion_bounds.1).abs() < 0.002
                    && (ext.min_y - sim.motion_bounds.2).abs() < 0.002
                    && (ext.max_y - sim.motion_bounds.3).abs() < 0.002,
                "{} ({origin}) motion_extents 与模拟不一致: ext={ext:?}, sim={:?}",
                case.name,
                sim.motion_bounds
            );

            // 核对 MTPB 孪生包（缓存直出 vs 从 G-code 重编译）边界一致
            if case.check_twin_bundle {
                let req = format!(
                    "GET /api/twin/bundle?workflow_id={wf_id} HTTP/1.1\r\nHost: localhost\r\n\r\n"
                );
                let raw = service.handle_http(req.as_bytes());
                let sep = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
                let direct_mtpb = &raw[sep + 4..];
                assert_eq!(&direct_mtpb[0..4], b"MTPB", "{} ({origin})", case.name);
                let parsed_mtpb =
                    laser_core::gcode::encode_twin_bundle_from_gcode(&gcode, 1000.0, &[]);
                for i in 0..4 {
                    let a = read_f32_le(direct_mtpb, 24 + i * 4);
                    let b = read_f32_le(&parsed_mtpb, 24 + i * 4);
                    assert!(
                        (a - b).abs() < 0.05,
                        "{} ({origin}) MTPB bound[{i}] direct={a} parsed={b}",
                        case.name
                    );
                }
            }

            (sim, disk_sha)
        };

        let (sim_ll, _sha_ll) = run_for("lower_left");
        let (sim_c, sha_c) = run_for("center");
        center_shas.insert(case.name.clone(), sha_c);

        // 两种起点的出光图形必须完全相同，只差精确平移 (-expected_shift.0, -expected_shift.1)
        assert_eq!(
            sim_ll.burn_segments.len(),
            sim_c.burn_segments.len(),
            "{}: 出光段数必须相同",
            case.name
        );
        let (sx, sy) = case.expected_shift;
        for (idx, (ll, c)) in sim_ll
            .burn_segments
            .iter()
            .zip(sim_c.burn_segments.iter())
            .enumerate()
        {
            assert!(
                ((ll.start.0 - c.start.0) - sx).abs() < 0.002
                    && ((ll.start.1 - c.start.1) - sy).abs() < 0.002
                    && ((ll.end.0 - c.end.0) - sx).abs() < 0.002
                    && ((ll.end.1 - c.end.1) - sy).abs() < 0.002
                    && (ll.power - c.power).abs() < 1e-6
                    && ll.air_on == c.air_on,
                "{} seg[{idx}] 平移不等价: ll={ll:?}, c={c:?}, expected_shift=({sx},{sy})",
                case.name
            );
        }
    }

    // 确认同步与延迟物化在 center 下也逐字节相同
    for passes in [1_u32, 2] {
        for overscan in [0.0_f64, 2.0] {
            assert_eq!(
                center_shas[&format!("img_raster_bin_p{passes}_os{overscan}")],
                center_shas[&format!("img_raster_deferred_p{passes}_os{overscan}")],
                "图片 center 同步与延迟物化必须逐字节相同"
            );
            assert_eq!(
                center_shas[&format!("draw_raster_sync_p{passes}_os{overscan}")],
                center_shas[&format!("draw_raster_def_p{passes}_os{overscan}")],
                "画板 center 同步与延迟物化必须逐字节相同"
            );
        }
    }
}

/// 要求 2 与约束：非法 `origin` 返回 400；上传外部 G-code 请求 `origin="center"` 明确拒绝 400。
#[test]
fn invalid_origin_and_uploaded_gcode_center_rejected_400() {
    let temp = tempfile::tempdir().unwrap();
    let (service, gen_dir, data_url) =
        build_origin_test_service(&temp, laser_contracts::AirAssistCapability::Unknown);
    std::fs::write(
        gen_dir.join("external.gcode"),
        "G21\nG90\nM4 S0\nG0 X0 Y0\nG1 X10 Y10 S300 F1200\nM5\nM2\n",
    )
    .unwrap();

    for bad in [
        serde_json::json!("top_left"),
        serde_json::json!("CENTER"),
        serde_json::json!(123),
        serde_json::json!(true),
        serde_json::json!(["center"]),
    ] {
        // 图片预览
        let r = post_json(
            &service,
            "/api/workflow",
            &serde_json::json!({
                "action": "preview", "source_type": "image", "image_file": "sample.png",
                "material": "椴木", "thickness_mm": 3.0, "origin": bad
            }),
        );
        assert_eq!(r["success"], false, "image bad origin {bad}: {r}");

        // 画板单层
        let r = post_json(
            &service,
            "/api/draw/preview",
            &serde_json::json!({
                "image_data_url": data_url, "material": "椴木", "thickness_mm": 3.0,
                "mode": "raster", "origin": bad
            }),
        );
        assert_eq!(r["success"], false, "draw bad origin {bad}: {r}");

        // 画板多图层
        let r = post_json(
            &service,
            "/api/draw/preview",
            &serde_json::json!({
                "image_data_url": data_url, "scene_json": sample_layered_scene(),
                "material": "椴木", "thickness_mm": 3.0, "origin": bad,
                "layers": {
                    "version": 1,
                    "items": [{"kind": "engrave", "element_ids": ["eng-layer"], "vector_style": "outline"}]
                }
            }),
        );
        assert_eq!(r["success"], false, "draw layers bad origin {bad}: {r}");

        // 文字
        let r = post_json(
            &service,
            "/api/text-task/generate",
            &serde_json::json!({
                "text": "Hi", "material": "椴木", "thickness_mm": 3.0, "origin": bad
            }),
        );
        assert_eq!(r["success"], false, "text bad origin {bad}: {r}");
    }

    // 外部上传 G-code 不能安全支持中心起刻：必须明确拒绝，绝不悄悄退回左下角
    let gcode_center = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "preview", "source_type": "gcode", "gcode_file": "external.gcode",
            "material": "椴木", "thickness_mm": 3.0, "origin": "center"
        }),
    );
    assert_eq!(gcode_center["success"], false, "{gcode_center}");
    assert!(
        gcode_center["result"]
            .as_str()
            .unwrap_or("")
            .contains("中心起刻"),
        "{gcode_center}"
    );
}

/// 验收 2：满幅贴边（含半像素取整、扫描偏移与多图层贴边）从中心起刻四个方向均不越界；
/// 行程不够或激光头位置不够时明确写出差多少毫米。
#[test]
fn full_bed_edge_flush_center_origin_and_travel_shortage_reporting() {
    let temp = tempfile::tempdir().unwrap();
    let up = temp.path().join("uploads");
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&up).unwrap();
    std::fs::create_dir_all(&gen_dir).unwrap();
    let solid_black = {
        let img = image::GrayImage::from_pixel(200, 200, image::Luma([0]));
        let mut out = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut out);
        image::ImageEncoder::write_image(
            encoder,
            img.as_raw(),
            200,
            200,
            image::ExtendedColorType::L8,
        )
        .unwrap();
        out
    };
    std::fs::write(up.join("full_black.png"), &solid_black).unwrap();
    let solid_url = png_data_url(&solid_black);

    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_store(Arc::new(laser_runtime::MemoryStore::new()))
    .with_upload_root(up.clone())
    .with_generated_root(gen_dir.clone())
    .with_preview_roots(vec![gen_dir.clone(), up]);

    let limits_100 = laser_device::MachineLimits {
        x_travel_mm: Some(100.0),
        y_travel_mm: Some(100.0),
        homing_enabled: Some(true),
        ..Default::default()
    };
    let fluid_0_100 = laser_device::MachineFeatures {
        axes: vec!["x".into(), "y".into()],
        x_homing: Some(laser_device::AxisHoming {
            cycle: Some(2),
            mpos_mm: Some(0.0),
            positive_direction: Some(false),
        }),
        y_homing: Some(laser_device::AxisHoming {
            cycle: Some(1),
            mpos_mm: Some(0.0),
            positive_direction: Some(false),
        }),
        ..Default::default()
    };

    // 1. 满幅照片（非整除线距 + 扫描偏移 ±0.3 mm，二值/灰度）：四向均在 [-50, +50] 内
    let mut full_image_gcode = String::new();
    for mode in ["threshold", "grayscale"] {
        for offset in [0.3_f64, -0.3] {
            for scale in [1.0_f64, 2.9] {
                let r = post_json(
                    &service,
                    "/api/workflow",
                    &serde_json::json!({
                        "action": "preview", "source_type": "image", "image_file": "full_black.png",
                        "material": "椴木", "thickness_mm": 3.0, "image_mode": mode,
                        "width_mm": 98.0, "height_mm": 100.0,
                        "work_area_width_mm": 100.0, "work_area_height_mm": 100.0,
                        "line_interval_scale": scale,
                        "fill_options": {"overscan_mm": 1.0, "scan_offset_mm": offset},
                        "origin": "center"
                    }),
                );
                assert_eq!(r["success"], true, "{mode} {offset} {scale}: {r}");
                let gcode = std::fs::read_to_string(
                    gen_dir.join(r["result"]["artifacts"]["gcode_file"].as_str().unwrap()),
                )
                .unwrap();
                let ext = laser_core::gcode::motion_extents(&gcode).unwrap().unwrap();
                assert!(
                    ext.min_x >= -50.001
                        && ext.max_x <= 50.001
                        && ext.min_y >= -50.001
                        && ext.max_y <= 50.001,
                    "{mode} {offset} {scale}: 满幅居中起刻四向不得超 ±50 mm: {ext:?}"
                );
                crate::generation::check_job_fits_machine(&gcode, &limits_100).unwrap();
                assert_eq!(
                    crate::generation::estimate_mpos_travel_warning(
                        &gcode,
                        Some((50.0, 50.0, 0.0)),
                        &limits_100,
                        Some(&fluid_0_100),
                    ),
                    None,
                    "{mode} {offset} {scale}: 激光头在台面正中 (50,50) 不应越界"
                );
                full_image_gcode = gcode;
            }
        }
    }

    // 2. 满幅画板多图层贴边（与主分支 b941cc95 相同场景 + origin="center"）：四向均不越界
    let edge_scene = serde_json::json!({"elements": [
        {"id": "left", "type": "rectangle", "x": 0, "y": 0, "width": 40000, "height": 100000, "strokeColor": "#1e1e1e", "backgroundColor": "transparent", "strokeWidth": 1},
        {"id": "img-1", "type": "image", "x": 50000, "y": 0, "width": 50000, "height": 100000},
    ]});
    for interval in [1.0, 1.3, 2.3, 2.9] {
        let r = post_json(
            &service,
            "/api/draw/preview",
            &serde_json::json!({
                "image_data_url": solid_url, "scene_json": edge_scene,
                "material": "椴木", "thickness_mm": 3.0, "width_mm": 100.0, "height_mm": 100.0,
                "work_area_width_mm": 100, "work_area_height_mm": 100,
                "line_interval_scale": interval, "origin": "center",
                "fill_options": {"overscan_mm": 0.25, "scan_offset_mm": 0.45},
                "layers": {
                    "version": 1,
                    "raster_image_data_url": solid_url,
                    "raster_frame": {"x": 50000, "y": 0, "width": 50000, "height": 100000},
                    "items": [
                        {"kind": "engrave", "element_ids": ["left"], "vector_style": "canvas"},
                        {"kind": "image", "element_ids": ["img-1"]}
                    ]
                }
            }),
        );
        assert_eq!(r["success"], true, "edge layered interval={interval}: {r}");
        let gcode = std::fs::read_to_string(
            gen_dir.join(r["result"]["artifacts"]["gcode_file"].as_str().unwrap()),
        )
        .unwrap();
        let ext = laser_core::gcode::motion_extents(&gcode).unwrap().unwrap();
        assert!(
            ext.min_x >= -50.001
                && ext.max_x <= 50.001
                && ext.min_y >= -50.001
                && ext.max_y <= 50.001,
            "edge layered interval={interval}: 四向不得超 ±50 mm: {ext:?}"
        );
        crate::generation::check_job_fits_machine(&gcode, &limits_100).unwrap();
    }

    // 3. 机器实际行程小于刀路：check_job_fits_machine 必须拒绝，并写清超出多少毫米
    let smaller = laser_device::MachineLimits {
        x_travel_mm: Some(80.0),
        y_travel_mm: Some(90.0),
        ..Default::default()
    };
    let err = crate::generation::check_job_fits_machine(&full_image_gcode, &smaller).unwrap_err();
    assert!(
        err.contains("X 轴超出") && err.contains("Y 轴超出"),
        "行程不足必须写清各轴差多少: {err}"
    );

    // 4. 激光头放在离左边只有 15 mm 处（MPos=(15, 80)）：estimate_mpos_travel_warning 必须写清方向与差多少毫米
    let warn = crate::generation::estimate_mpos_travel_warning(
        &full_image_gcode,
        Some((15.0, 80.0, 0.0)),
        &limits_100,
        Some(&fluid_0_100),
    )
    .expect("位置不够必须报告越界与差额");
    assert!(
        warn.contains("向左差") && warn.contains("向上差"),
        "应明确指出方向与差多少毫米: {warn}"
    );
}

/// 验收 3：用 FakeGrbl 实跑照片和画板（含多图层气泵）各一次从中心起刻、取消后续雕，
/// 验证续雕重建的 G92 偏移、无光预定位坐标、气泵恢复与剩余行衔接完全准确。
#[test]
fn fake_grbl_center_origin_cancel_and_resume_image_and_draw() {
    struct ResumeFakeTransport {
        lines: Arc<std::sync::Mutex<Vec<String>>>,
        realtime: Arc<std::sync::Mutex<Vec<u8>>>,
        responses: Arc<std::sync::Mutex<std::collections::VecDeque<String>>>,
        mpos: Arc<std::sync::Mutex<String>>,
        hold_ln: Arc<AtomicUsize>,
        cancel_gate: Option<Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>>,
        trigger_after_n: usize,
        sent_n_count: Arc<AtomicUsize>,
    }

    impl laser_device::DeviceTransport for ResumeFakeTransport {
        fn write_line(&self, line: &str) -> Result<(), String> {
            self.lines.lock().unwrap().push(line.to_owned());
            let mut q = self.responses.lock().unwrap();
            if line == "$$" {
                for l in [
                    "$10=3",
                    "$20=0",
                    "$22=0",
                    "$30=1000",
                    "$32=1",
                    "$130=200.000",
                    "$131=200.000",
                    "ok",
                ] {
                    q.push_back(l.into());
                }
            } else if line == "$CD" {
                for l in [
                    "axes:",
                    "  x:",
                    "    max_travel_mm: 200.0",
                    "  y:",
                    "    max_travel_mm: 200.0",
                    "coolant:",
                    "  flood_pin: gpio.2",
                    "use_line_numbers: true",
                    "ok",
                ] {
                    q.push_back(l.into());
                }
            } else if line == "$I" {
                q.push_back("[VER:3.9.FluidNC:]".into());
                q.push_back("[OPT:V,15,128]".into());
                q.push_back("ok".into());
            } else {
                let mut hold_ack = false;
                if line.starts_with('N') {
                    let n = self.sent_n_count.fetch_add(1, Ordering::AcqRel) + 1;
                    if n >= self.trigger_after_n {
                        hold_ack = true;
                        if let Some(ref gate) = self.cancel_gate
                            && n == self.trigger_after_n
                        {
                            let (lk, cv) = &**gate;
                            *lk.lock().unwrap() = true;
                            cv.notify_all();
                        }
                    }
                }
                if !hold_ack {
                    q.push_back("ok".into());
                }
            }
            drop(q);
            Ok(())
        }
        fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
            let byte = cmd.byte();
            self.realtime.lock().unwrap().push(byte);
            let mut q = self.responses.lock().unwrap();
            match byte {
                b'?' => {
                    let ln = self.hold_ln.load(Ordering::Acquire);
                    let pos = self.mpos.lock().unwrap().clone();
                    if ln > 0 {
                        q.push_back(format!("<Hold:0|MPos:{pos}|Ln:{ln}|Bf:15,128>"));
                    } else {
                        q.push_back(format!("<Idle|MPos:{pos}|Bf:15,128>"));
                    }
                }
                0x18 => {
                    self.hold_ln.store(0, Ordering::Release);
                    q.push_back("Grbl 3.9 ['$' for help]".into());
                }
                _ => {}
            }
            Ok(())
        }
        fn read_line(&self) -> Result<Option<String>, String> {
            if let Some(line) = self.responses.lock().unwrap().pop_front() {
                return Ok(Some(line));
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            Err("timed out".into())
        }
    }

    // 1. 端到端 FakeGrbl 取消后续雕（多遍照片 × 含遍间返回/结束返回；多图层画板含 M8 气泵 × 含气泵层内/结束返回），
    //    以及逐行全断点独立核对：预期一律由原刀路独立模拟器算出，绝不调用 build_resume_plan 算预期。
    let e2e_cases: [(&str, &str, serde_json::Value, (f64, f64)); 2] = [
        (
            "image_multipass_center",
            "/api/workflow",
            serde_json::json!({
                "action": "preview", "source_type": "image", "image_file": "sample.png",
                "material": "椴木", "thickness_mm": 3.0, "width_mm": 12.0, "height_mm": 9.0,
                "pixel_size_mm": 1.0, "image_mode": "threshold", "origin": "center",
                "fill_options": {"overscan_mm": 1.0},
                "manual_params": {"power_percent": 50, "feed_rate": 1800, "passes": 2}
            }),
            (100.0_f64, 80.0_f64),
        ),
        (
            "draw_layered_multipass_center",
            "/api/draw/preview",
            serde_json::json!({
                "image_data_url": "__DATA_URL__", "scene_json": sample_layered_scene(),
                "material": "椴木", "thickness_mm": 3.0,
                "width_mm": 20.0, "height_mm": 12.0, "pixel_size_mm": 1.0, "origin": "center",
                "fill_options": {"overscan_mm": 1.0},
                "layers": {
                    "version": 1,
                    "raster_image_data_url": "__DATA_URL__",
                    "raster_frame": {"x": 0.0, "y": 0.0, "width": 40.0, "height": 40.0},
                    "items": [
                        {"kind": "image", "element_ids": ["img-layer"], "power_percent": 40, "feed_rate": 1800, "passes": 2, "air": false},
                        {"kind": "engrave", "element_ids": ["eng-layer"], "vector_style": "canvas", "power_percent": 50, "feed_rate": 1500, "passes": 2, "air": false},
                        {"kind": "cut", "element_ids": ["cut-layer"], "power_percent": 90, "feed_rate": 400, "passes": 2, "air": true}
                    ]
                }
            }),
            (120.0_f64, 90.0_f64),
        ),
    ];

    for (kind_label, route, extra_body, origin_mpos) in e2e_cases {
        // 先生成一次居中起刻刀路，做独立全量模拟并找出遍间返回/气泵层/结束返回行号
        let probe_temp = tempfile::tempdir().unwrap();
        let (probe_service, probe_gen_dir, probe_data_url) = build_origin_test_service(
            &probe_temp,
            laser_contracts::AirAssistCapability::Present {
                command: laser_contracts::AirAssistCommand::M8,
            },
        );
        let mut probe_body = extra_body.clone();
        if probe_body["image_data_url"].as_str() == Some("__DATA_URL__") {
            probe_body["image_data_url"] = serde_json::json!(probe_data_url);
            if probe_body
                .get("layers")
                .is_some_and(serde_json::Value::is_object)
            {
                probe_body["layers"]["raster_image_data_url"] = serde_json::json!(probe_data_url);
            }
        }
        let probe_preview = post_json(&probe_service, route, &probe_body);
        assert_eq!(
            probe_preview["success"], true,
            "{kind_label}: {probe_preview}"
        );
        let probe_gcode_file = probe_preview["result"]["artifacts"]["gcode_file"]
            .as_str()
            .unwrap();
        let gcode_text = std::fs::read_to_string(probe_gen_dir.join(probe_gcode_file)).unwrap();
        let prepared = laser_device::prepare_gcode_lines(&gcode_text)
            .unwrap()
            .lines;
        let orig_sim = simulate_gcode_from(prepared.iter().map(String::as_str), origin_mpos);
        assert!(
            !orig_sim.burn_segments.is_empty(),
            "{kind_label} 必须有出光段"
        );
        assert!(
            !orig_sim.rapid_with_laser_on
                && !orig_sim.final_laser_on
                && !orig_sim.final_air_on
                && !orig_sim.burn_without_feed
                && (orig_sim.final_pos.0 - origin_mpos.0).abs() < 0.002
                && (orig_sim.final_pos.1 - origin_mpos.1).abs() < 0.002,
            "{kind_label} 原刀路独立模拟异常: {orig_sim:?}"
        );

        // 定位结束返回行（M2 之前的 G0 X.. Y..）
        let m2_idx = prepared
            .iter()
            .rposition(|l| l.trim() == "M2")
            .expect("必须有 M2");
        let final_return_idx = m2_idx - 1;
        assert!(
            prepared[final_return_idx].starts_with("G0 X"),
            "{kind_label} M2 前一行必须是居中回起点 G0: {:?}",
            &prepared[prepared.len().saturating_sub(5)..]
        );

        // 选出端到端 FakeGrbl 必测断点（均满足 break_line <= prepared.len() - 2）
        let mut e2e_breakpoints: Vec<(&str, usize)> = Vec::new();
        if kind_label == "image_multipass_center" {
            // 找出遍间返回（pass 1 结束后、pass 2 开始前的 G0 X.. Y..）
            let g92_line = prepared
                .iter()
                .find(|l| l.starts_with("G92 "))
                .expect("必须有 G92");
            let return_g0_target = g92_line
                .strip_prefix("G92 ")
                .unwrap()
                .strip_suffix(" Z0")
                .unwrap();
            let return_g0 = format!("G0 {return_g0_target}");
            let between_return_idx = prepared[..final_return_idx]
                .iter()
                .position(|l| l.trim() == return_g0)
                .unwrap_or_else(|| panic!("{kind_label} 2 遍刀路必须包含遍间回起点 `{return_g0}`"));
            let first_burn_line = orig_sim.burn_segments[0].line_index;
            e2e_breakpoints.push(("pass1_burn", first_burn_line + 1));
            e2e_breakpoints.push(("between_pass_return", between_return_idx));
            e2e_breakpoints.push(("final_return", final_return_idx));
        } else {
            let m8_idx = prepared
                .iter()
                .position(|l| l.trim() == "M8")
                .expect("多图层必须含 M8 开气泵层");
            let cut_burn_line = orig_sim
                .burn_segments
                .iter()
                .find(|s| s.air_on && s.line_index > m8_idx)
                .expect("必须含气泵开启的切割出光段")
                .line_index;
            e2e_breakpoints.push(("cut_layer_with_m8", cut_burn_line));
            e2e_breakpoints.push(("final_return", final_return_idx));
        }

        // A. 逐行全断点测试：在 1..prepared.len() 的每一行断开（覆盖开头、出光中、遍间返回途中、气泵层、结束返回途中与 M2 前）
        for break_line in 1..prepared.len() {
            let break_mpos = orig_sim.pos_after_line[break_line - 1];
            // 注入非零减速滑行偏移，强制验证 G92 重建与 G0 预定位
            let decel_mpos = (break_mpos.0 + 1.37, break_mpos.1 - 0.83);
            let plan = crate::resume::build_resume_plan(
                &prepared[..break_line],
                Some((origin_mpos.0, origin_mpos.1, 0.0)),
                Some((decel_mpos.0, decel_mpos.1, 0.0)),
            );
            let mut remaining = prepared[break_line..].to_vec();
            crate::resume::apply_resume_modals_to_remaining(
                &mut remaining,
                plan.modal_spindle_s,
                plan.modal_arc_mode,
                plan.resume_in_cut_motion,
            );
            let mut resumed_program = plan.preamble;
            resumed_program.extend(remaining);
            assert_resume_matches_original(
                &format!("{kind_label}/every_line"),
                &orig_sim,
                break_line,
                origin_mpos,
                &resumed_program,
                decel_mpos,
            );
        }

        // B. 端到端 FakeGrbl HTTP confirm_send -> cancel -> resume：直接核对 run2 发给设备的真实行流
        for (phase_tag, break_line) in e2e_breakpoints {
            assert!(
                break_line >= 1 && break_line + 2 <= prepared.len(),
                "{kind_label}/{phase_tag}: break_line={break_line}, total={}",
                prepared.len()
            );
            let break_mpos = orig_sim.pos_after_line[break_line - 1];
            let decel_mpos = (break_mpos.0 + 1.25, break_mpos.1 - 0.75);

            let temp = tempfile::tempdir().unwrap();
            let (base_service, _gen_dir, data_url) = build_origin_test_service(
                &temp,
                laser_contracts::AirAssistCapability::Present {
                    command: laser_contracts::AirAssistCommand::M8,
                },
            );
            let mut body = extra_body.clone();
            if body["image_data_url"].as_str() == Some("__DATA_URL__") {
                body["image_data_url"] = serde_json::json!(data_url);
                if body.get("layers").is_some_and(serde_json::Value::is_object) {
                    body["layers"]["raster_image_data_url"] = serde_json::json!(data_url);
                }
            }

            let run1_lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
            let run2_lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
            let open_count = Arc::new(AtomicUsize::new(0));
            let cancel_gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
            let hold_ln_run1 = Arc::new(AtomicUsize::new(0));
            let mpos_run1 = Arc::new(std::sync::Mutex::new(format!(
                "{:.3},{:.3},0.000",
                origin_mpos.0, origin_mpos.1
            )));
            let decel_mpos_str = format!("{:.3},{:.3},0.000", decel_mpos.0, decel_mpos.1);

            let r1_l = run1_lines.clone();
            let r2_l = run2_lines.clone();
            let oc = open_count.clone();
            let cg = cancel_gate.clone();
            let h1 = hold_ln_run1.clone();
            let m1 = mpos_run1.clone();
            let decel_clone = decel_mpos_str.clone();
            let trigger_n = break_line + 2;
            let service = base_service.with_transport_factory(Arc::new(move |_| {
                let idx = oc.fetch_add(1, Ordering::AcqRel);
                if idx == 0 {
                    Ok(Box::new(ResumeFakeTransport {
                        lines: r1_l.clone(),
                        realtime: Arc::new(std::sync::Mutex::new(Vec::new())),
                        responses: Arc::new(std::sync::Mutex::new(Default::default())),
                        mpos: m1.clone(),
                        hold_ln: h1.clone(),
                        cancel_gate: Some(cg.clone()),
                        trigger_after_n: trigger_n,
                        sent_n_count: Arc::new(AtomicUsize::new(0)),
                    }))
                } else {
                    Ok(Box::new(ResumeFakeTransport {
                        lines: r2_l.clone(),
                        realtime: Arc::new(std::sync::Mutex::new(Vec::new())),
                        responses: Arc::new(std::sync::Mutex::new(Default::default())),
                        mpos: Arc::new(std::sync::Mutex::new(decel_clone.clone())),
                        hold_ln: Arc::new(AtomicUsize::new(0)),
                        cancel_gate: None,
                        trigger_after_n: usize::MAX,
                        sent_n_count: Arc::new(AtomicUsize::new(0)),
                    }))
                }
            }));

            let preview = post_json(&service, route, &body);
            assert_eq!(
                preview["success"], true,
                "{kind_label}/{phase_tag}: {preview}"
            );
            let wf_id = preview["result"]["workflow_id"]
                .as_str()
                .unwrap()
                .to_owned();

            let send_resp = post_json(
                &service,
                "/api/workflow",
                &serde_json::json!({
                    "action": "confirm_send", "workflow_id": wf_id, "confirmed": true,
                    "connection_mode": "network", "network_host": "127.0.0.1", "network_telnet_port": 23
                }),
            );
            assert_eq!(
                send_resp["success"], true,
                "{kind_label}/{phase_tag} send: {send_resp}"
            );
            {
                let (lk, cv) = &*cancel_gate;
                let guard = lk.lock().unwrap();
                let (ready, _) = cv
                    .wait_timeout_while(guard, std::time::Duration::from_secs(5), |flag| !*flag)
                    .unwrap();
                assert!(
                    *ready,
                    "{kind_label}/{phase_tag} 发送线程未在 5s 内写入到 N{trigger_n}"
                );
            }
            hold_ln_run1.store(break_line + 1, Ordering::Release);
            *mpos_run1.lock().unwrap() = decel_mpos_str.clone();
            let cancel_resp = post_json(
                &service,
                "/api/workflow",
                &serde_json::json!({"action": "cancel", "workflow_id": wf_id}),
            );
            assert_eq!(
                cancel_resp["success"], true,
                "{kind_label}/{phase_tag} cancel: {cancel_resp}"
            );

            let mut resumable_from = None;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                let st = post_json(
                    &service,
                    "/api/workflow",
                    &serde_json::json!({"action": "status", "workflow_id": wf_id}),
                );
                let sr = &st["result"]["send_result"];
                if st["result"]["status"] == "cancelled"
                    && sr["running"] == false
                    && sr["can_resume"] == true
                {
                    resumable_from = sr["resumable_from_line"].as_u64().map(|v| v as usize);
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            let resume_line = resumable_from.unwrap_or_else(|| {
                let st = post_json(
                    &service,
                    "/api/workflow",
                    &serde_json::json!({"action": "status", "workflow_id": wf_id}),
                );
                panic!("{kind_label}/{phase_tag} 未进入可续雕状态: {st}")
            });
            assert_eq!(
                resume_line, break_line,
                "{kind_label}/{phase_tag} 断点行必须等于 Ln-1"
            );

            let resume_resp = post_json(
                &service,
                "/api/workflow",
                &serde_json::json!({
                    "action": "resume", "workflow_id": wf_id, "confirmed": true,
                    "connection_mode": "network", "network_host": "127.0.0.1", "network_telnet_port": 23
                }),
            );
            assert_eq!(
                resume_resp["success"], true,
                "{kind_label}/{phase_tag} resume: {resume_resp}"
            );

            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let mut completed = false;
            while std::time::Instant::now() < deadline {
                let st = post_json(
                    &service,
                    "/api/workflow",
                    &serde_json::json!({"action": "status", "workflow_id": wf_id}),
                );
                if st["result"]["status"] == "completed" {
                    completed = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            assert!(completed, "{kind_label}/{phase_tag} 续雕未在超时内完成");

            // 直接用独立模拟器核对 FakeGrbl 在 run2 实际收到的完整指令流（与原刀路剩余出光段与终点比对）
            let sent_run2 = run2_lines.lock().unwrap().clone();
            assert_resume_matches_original(
                &format!("{kind_label}/e2e/{phase_tag}"),
                &orig_sim,
                resume_line,
                origin_mpos,
                &sent_run2,
                decel_mpos,
            );
            let _ = run1_lines;
        }
    }
}

/// 下游全闭环：居中起刻的走边框（矩形 + 凸包）、两点对位、反馈重生成、草稿替换与老记录兼容。
#[test]
fn center_origin_downstream_framing_registration_feedback_draft_and_legacy_records() {
    let temp = tempfile::tempdir().unwrap();
    let (base_service, gen_dir, data_url) =
        build_origin_test_service(&temp, laser_contracts::AirAssistCapability::Unknown);

    // 1. 走边框（矩形 + 橡皮筋凸包）：使用 FakeGrbl 验证负坐标边框与回 (0,0)
    let framing_lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let fl_ref = framing_lines.clone();
    let service = base_service.with_transport_factory(Arc::new(move |_| {
        struct FramingFake(
            Arc<std::sync::Mutex<Vec<String>>>,
            std::sync::Mutex<std::collections::VecDeque<String>>,
        );
        impl laser_device::DeviceTransport for FramingFake {
            fn write_line(&self, line: &str) -> Result<(), String> {
                self.0.lock().unwrap().push(line.to_owned());
                let mut q = self.1.lock().unwrap();
                if line == "$$" {
                    for l in [
                        "$10=3",
                        "$30=1000",
                        "$32=1",
                        "$130=100.0",
                        "$131=100.0",
                        "ok",
                    ] {
                        q.push_back(l.into());
                    }
                } else if line == "$CD" {
                    q.push_back("error:3".into());
                } else if line == "$I" {
                    q.push_back("[VER:1.1h:]".into());
                    q.push_back("ok".into());
                } else {
                    q.push_back("ok".into());
                }
                Ok(())
            }
            fn write_realtime(&self, cmd: laser_device::RealtimeCommand) -> Result<(), String> {
                if cmd.byte() == b'?' {
                    self.1
                        .lock()
                        .unwrap()
                        .push_back("<Idle|MPos:50.000,50.000,0.000|Bf:15,128>".into());
                }
                Ok(())
            }
            fn read_line(&self) -> Result<Option<String>, String> {
                Ok(self.1.lock().unwrap().pop_front())
            }
        }
        Ok(Box::new(FramingFake(
            fl_ref.clone(),
            std::sync::Mutex::new(Default::default()),
        )))
    }));

    let img_center = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "preview", "source_type": "image", "image_file": "sample.png",
            "material": "椴木", "thickness_mm": 3.0, "width_mm": 20.0, "height_mm": 15.0,
            "pixel_size_mm": 0.2, "image_mode": "dither", "origin": "center",
            "fill_options": {"overscan_mm": 1.0}
        }),
    );
    assert_eq!(img_center["success"], true, "{img_center}");
    let img_wf_id = img_center["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let frame_resp = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "frame", "workflow_id": img_wf_id, "confirmed": true,
            "connection_mode": "network", "network_host": "127.0.0.1", "network_telnet_port": 23
        }),
    );
    assert_eq!(
        frame_resp["success"], true,
        "居中照片走边框失败: {frame_resp}"
    );
    let sent_frame = framing_lines.lock().unwrap().clone();
    assert!(
        sent_frame.iter().any(|l| l.contains("X-10.000 Y-7.500"))
            && sent_frame.iter().any(|l| l.contains("X10.000 Y7.500"))
            && sent_frame.iter().any(|l| l.contains("G0 X0 Y0")),
        "居中走边框必须覆盖 [-10,10]×[-7.5,7.5] 并回起点: {sent_frame:?}"
    );

    // 2. 两点对位：居中照片与居中画板经 90° 旋转对位后生成新刀路，原中心点精确映射到变换后位置
    let reg = post_json(
        &service,
        "/api/registration/preview",
        &serde_json::json!({
            "workflow_id": img_wf_id,
            "design_points": [{"x": -10.0, "y": -7.5}, {"x": 10.0, "y": -7.5}],
            "measured_points": [{"x": 0.0, "y": 0.0}, {"x": 0.0, "y": 20.0}],
            "allow_scale": false
        }),
    );
    assert_eq!(reg["success"], true, "居中照片两点对位失败: {reg}");
    assert_eq!(reg["result"]["artifacts"]["origin"], "registration_mark_2");
    let reg_gcode = std::fs::read_to_string(
        gen_dir.join(reg["result"]["artifacts"]["gcode_file"].as_str().unwrap()),
    )
    .unwrap();
    let reg_sim = simulate_gcode(&reg_gcode);
    assert!(!reg_sim.burn_segments.is_empty());

    // 3. 反馈重生成：居中照片/画板采纳反馈后保持 center；无 origin 的老记录即使全局文字起点=center 仍按 lower_left 重生成
    post_json(
        &service,
        "/api/text-origin",
        &serde_json::json!({"origin": "center"}),
    );
    let draw_center = post_json(
        &service,
        "/api/draw/preview",
        &serde_json::json!({
            "image_data_url": data_url, "scene_json": sample_draw_scene(),
            "material": "椴木", "thickness_mm": 3.0, "mode": "vector",
            "width_mm": 40.0, "height_mm": 30.0, "origin": "center"
        }),
    );
    assert_eq!(draw_center["success"], true, "{draw_center}");
    let draw_wf_id = draw_center["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let fb = post_json(
        &service,
        "/api/feedback",
        &serde_json::json!({"workflow_id": draw_wf_id, "feedback_text": "太浅了"}),
    );
    assert_eq!(fb["success"], true, "{fb}");
    let fb_id = fb["result"]["feedback_id"].as_str().unwrap().to_owned();
    let adopted = post_json(
        &service,
        "/api/feedback/accept",
        &serde_json::json!({"workflow_id": draw_wf_id, "feedback_id": fb_id, "confirmed": true}),
    );
    assert_eq!(adopted["success"], true, "{adopted}");
    let new_wf_id = adopted["result"]["adopted_workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let new_wf = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "status", "workflow_id": new_wf_id}),
    );
    assert_eq!(
        new_wf["result"]["artifacts"]["origin"], "center",
        "居中画板反馈重生成必须保持 center: {new_wf}"
    );
    assert_eq!(
        new_wf["result"]["artifacts"]["frame_mm"],
        draw_center["result"]["artifacts"]["frame_mm"]
    );

    // 构造一条没有 origin 字段的老图片记录（同时测 status/recent 读出 lower_left 与反馈重生成保持 lower_left）
    let legacy_img = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "preview", "source_type": "image", "image_file": "sample.png",
            "material": "椴木", "thickness_mm": 3.0, "width_mm": 20.0, "height_mm": 15.0
        }),
    );
    let legacy_id = legacy_img["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut stored_legacy = service
        .store
        .as_ref()
        .unwrap()
        .get(laser_runtime::RecordKind::Workflow, &legacy_id)
        .unwrap()
        .unwrap();
    stored_legacy.payload["artifacts"]
        .as_object_mut()
        .unwrap()
        .remove("origin");
    stored_legacy.payload["input"]
        .as_object_mut()
        .unwrap()
        .remove("origin");
    service.store.as_ref().unwrap().put(&stored_legacy).unwrap();
    let legacy_status = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "status", "workflow_id": legacy_id}),
    );
    assert_eq!(
        legacy_status["result"]["artifacts"]["origin"], "lower_left",
        "老记录缺失 origin 必须按 lower_left 读"
    );
    let legacy_fb = post_json(
        &service,
        "/api/feedback",
        &serde_json::json!({"workflow_id": legacy_id, "feedback_text": "太浅了"}),
    );
    let legacy_fb_id = legacy_fb["result"]["feedback_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let legacy_adopt = post_json(
        &service,
        "/api/feedback/accept",
        &serde_json::json!({"workflow_id": legacy_id, "feedback_id": legacy_fb_id, "confirmed": true}),
    );
    assert_eq!(legacy_adopt["success"], true, "{legacy_adopt}");
    let legacy_regen_id = legacy_adopt["result"]["adopted_workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let legacy_regen = post_json(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "status", "workflow_id": legacy_regen_id}),
    );
    assert_eq!(
        legacy_regen["result"]["artifacts"]["origin"], "lower_left",
        "老图片记录反馈重生成即使全局文字为 center 也必须保持 lower_left: {legacy_regen}"
    );

    // 4. 草稿替换：lower_left 草稿替换为 center 草稿，新草稿生效且旧草稿独有 G-code 文件被清理
    let d1 = post_json(
        &service,
        "/api/draw/preview",
        &serde_json::json!({
            "image_data_url": data_url, "scene_json": sample_draw_scene(),
            "material": "椴木", "thickness_mm": 3.0, "mode": "vector",
            "width_mm": 40.0, "height_mm": 30.0, "draft": true, "origin": "lower_left"
        }),
    );
    assert_eq!(d1["success"], true, "{d1}");
    let d1_id = d1["result"]["workflow_id"].as_str().unwrap().to_owned();
    let d1_gcode = d1["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(gen_dir.join(&d1_gcode).exists());
    let d2 = post_json(
        &service,
        "/api/draw/preview",
        &serde_json::json!({
            "image_data_url": data_url, "scene_json": sample_draw_scene(),
            "material": "椴木", "thickness_mm": 3.0, "mode": "vector",
            "width_mm": 40.0, "height_mm": 30.0, "draft": true,
            "replace_draft_id": d1_id, "origin": "center"
        }),
    );
    assert_eq!(d2["success"], true, "{d2}");
    assert_eq!(d2["result"]["replaced_draft_id"], d1_id);
    assert_eq!(d2["result"]["artifacts"]["origin"], "center");
    assert_eq!(d2["result"]["artifacts"]["frame_mm"]["min_x"], -20.0);
    assert!(
        !gen_dir.join(&d1_gcode).exists(),
        "被替换草稿的旧 G-code 应已清理"
    );
}
