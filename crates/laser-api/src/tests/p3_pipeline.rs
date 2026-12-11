use super::*;

fn sample_photo_png(w: u32, h: u32) -> Vec<u8> {
    let mut img = image::GrayImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let v = (((x * 7 + y * 13) % 255) as u8).saturating_add(((x ^ y) & 0x3f) as u8);
            img.put_pixel(x, y, image::Luma([v]));
        }
    }
    let mut out = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut out);
    image::ImageEncoder::write_image(encoder, img.as_raw(), w, h, image::ExtendedColorType::L8)
        .expect("encode sample png");
    out
}

fn http_post_raw_upload(
    filename_header: Option<&str>,
    content_type: &str,
    body: &[u8],
    extra_headers: &str,
) -> Vec<u8> {
    let mut head = format!(
        "POST /api/upload/raw HTTP/1.1\r\nHost: 127.0.0.1:8766\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(name) = filename_header {
        head.push_str(&format!("X-Upload-Filename: {name}\r\n"));
    }
    head.push_str(extra_headers);
    head.push_str("\r\n");
    let mut req = head.into_bytes();
    req.extend_from_slice(body);
    req
}

fn response_status_and_head(raw: &[u8]) -> (u16, String, Vec<u8>) {
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("http response separator");
    let head = String::from_utf8_lossy(&raw[..sep]).into_owned();
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    (status, head, raw[sep + 4..].to_vec())
}

fn p3_test_service() -> (tempfile::TempDir, ApiService) {
    let temp = tempfile::tempdir().expect("tempdir");
    let up = temp.path().join("uploads");
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&up).unwrap();
    std::fs::create_dir_all(&gen_dir).unwrap();
    let db = laser_runtime::RuntimeDb::open(temp.path().join("runtime.db")).unwrap();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(temp.path().to_path_buf())
    .with_upload_root(up.clone())
    .with_generated_root(gen_dir.clone())
    .with_preview_roots(vec![gen_dir, up])
    .with_runtime_db(std::sync::Arc::new(std::sync::Mutex::new(db)))
    .with_transport_factory(fake_transport_factory(20_000));
    (temp, service)
}

#[test]
fn p3_dag_cache_stage2_hit_and_parameter_isolation() {
    let (temp, service) = p3_test_service();
    let png = sample_photo_png(120, 120);
    let up_raw = http_post_raw_upload(Some("dag_test.png"), "application/octet-stream", &png, "");
    let up_json = parse_json_response(&service.handle_http(&up_raw));
    assert_eq!(up_json["success"], true, "{up_json}");
    let uploaded_file = up_json["result"]["file_path"].as_str().unwrap().to_owned();

    let preview_req = |extra: serde_json::Value| {
        let mut base = serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": uploaded_file,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 24.0,
            "height_mm": 24.0,
            "work_area_width_mm": 100.0,
            "work_area_height_mm": 100.0,
            "pixel_size_mm": 0.2,
            "image_mode": "dither"
        });
        if let (Some(dst), Some(src)) = (base.as_object_mut(), extra.as_object()) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        let (status, resp) = service.dispatch_json(
            "POST",
            "/api/workflow",
            &base,
            laser_contracts::CallerContext::Loopback,
        );
        assert_eq!(status, 200, "{resp}");
        resp["result"].clone()
    };

    let p1 = preview_req(serde_json::json!({}));
    // 调功率/速度/遍数/过扫描/双向偏移：必须命中 Stage 2（预览 PNG 与原图快照复用内容寻址文件），但产出新的 .gcode 与对应参数
    let p2 = preview_req(serde_json::json!({
        "manual_params": { "power_percent": 75, "feed_rate": 2400, "passes": 2 },
        "fill_options": { "overscan_mm": 3.0, "bidirectional": false }
    }));
    assert_eq!(
        p1["artifacts"]["image_file"], p2["artifacts"]["image_file"],
        "仅调功率/速度/遍数/扫描设置应命中 Stage 2 并复用内容寻址预览图"
    );
    assert_eq!(
        p1["artifacts"]["source_image_file"], p2["artifacts"]["source_image_file"],
        "同一原图应复用内容寻址 -source.png"
    );
    assert_ne!(
        p1["artifacts"]["gcode_file"], p2["artifacts"]["gcode_file"],
        "每次预览必须产出独立 .gcode 文件名"
    );
    assert_ne!(
        p1["artifacts"]["gcode_sha256"],
        p2["artifacts"]["gcode_sha256"]
    );
    let gcode2 = std::fs::read_to_string(
        temp.path()
            .join("generated")
            .join(p2["artifacts"]["gcode_file"].as_str().unwrap()),
    )
    .unwrap();
    assert!(gcode2.contains("S750"), "新功率应生效");
    assert!(gcode2.contains("F2400"), "新速度应生效");

    // 影响 Stage 1 / Stage 2 的参数必须严格区分 Key，绝不串图
    let p_neg = preview_req(serde_json::json!({ "negative": true }));
    assert_ne!(
        p1["artifacts"]["image_file"], p_neg["artifacts"]["image_file"],
        "negative 变更绝不能命中旧 Stage 2 预览图"
    );
    let p_thresh_a = preview_req(serde_json::json!({ "image_mode": "threshold", "threshold": 80 }));
    let p_thresh_b =
        preview_req(serde_json::json!({ "image_mode": "threshold", "threshold": 190 }));
    assert_ne!(
        p_thresh_a["artifacts"]["image_file"], p_thresh_b["artifacts"]["image_file"],
        "threshold 变更绝不能串图"
    );
    let p_gray_a = preview_req(serde_json::json!({ "image_mode": "grayscale", "gray_levels": 4 }));
    let p_gray_b = preview_req(serde_json::json!({ "image_mode": "grayscale", "gray_levels": 16 }));
    assert_ne!(
        p_gray_a["artifacts"]["image_file"], p_gray_b["artifacts"]["image_file"],
        "gray_levels 变更绝不能串图"
    );
    let p_half_a = preview_req(serde_json::json!({
        "image_mode": "halftone", "halftone_cell_mm": 0.8, "halftone_angle_deg": 45.0
    }));
    let p_half_b = preview_req(serde_json::json!({
        "image_mode": "halftone", "halftone_cell_mm": 0.8, "halftone_angle_deg": 15.0
    }));
    assert_ne!(
        p_half_a["artifacts"]["image_file"], p_half_b["artifacts"]["image_file"],
        "halftone_angle_deg 变更绝不能串图"
    );
}

#[test]
fn p3_raw_upload_security_and_draw_file_ref() {
    let (temp, service) = p3_test_service();
    let png = sample_photo_png(64, 64);

    // 1. 合法二进制上传 + URL 编码中文文件名 + 物理字节逐字节一致
    let req = http_post_raw_upload(
        Some("%E6%B5%8B%E8%AF%95%E5%9B%BE.png"),
        "application/octet-stream",
        &png,
        "",
    );
    let (status, _, body) = response_status_and_head(&service.handle_http(&req));
    assert_eq!(status, 200);
    let val: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(val["success"], true, "{val}");
    let saved_name = val["result"]["file_path"].as_str().unwrap().to_owned();
    assert!(saved_name.ends_with(".png"));
    assert_eq!(
        std::fs::read(temp.path().join("uploads").join(&saved_name)).unwrap(),
        png
    );

    // 2. 错误 Content-Type 拒绝（防简单跨站请求）
    let bad_ct = http_post_raw_upload(Some("a.png"), "text/plain", &png, "");
    let (st, _, _) = response_status_and_head(&service.handle_http(&bad_ct));
    assert_eq!(st, 400);

    // 3. 禁止后缀（.svg / .exe / .json）严格拒绝并返回 allowed 列表
    for bad_name in ["evil.svg", "run.exe", "cfg.json"] {
        let bad_req = http_post_raw_upload(Some(bad_name), "application/octet-stream", &png, "");
        let (st, _, body) = response_status_and_head(&service.handle_http(&bad_req));
        assert_eq!(st, 400, "{bad_name}");
        let j: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(j["detail"]["allowed"].is_array(), "{j}");
    }

    // 4. .gcode 含 NUL 字节拒绝
    let bad_gcode = http_post_raw_upload(
        Some("bad.gcode"),
        "application/octet-stream",
        b"G0 X0 Y0\0M2\n",
        "",
    );
    let (st, _, _) = response_status_and_head(&service.handle_http(&bad_gcode));
    assert_eq!(st, 400);

    // 5. OPTIONS 预检暴露 X-Upload-Filename；非回环无 Bearer 返回 401
    let opt_resp = service.handle_http_from(
        b"OPTIONS /api/upload/raw HTTP/1.1\r\nHost: 127.0.0.1:8766\r\n\r\n",
        true,
        "127.0.0.1",
        None,
    );
    let opt_text = String::from_utf8_lossy(&opt_resp);
    assert!(opt_text.starts_with("HTTP/1.1 200 OK"));
    let cors_head =
        String::from_utf8_lossy(&crate::http::http_options(Some("http://127.0.0.1:8766")))
            .into_owned();
    assert!(
        cors_head.contains("X-Upload-Filename"),
        "CORS 预检必须允许 X-Upload-Filename: {cors_head}"
    );
    let unauth_raw = service.handle_http_from(&req, false, "198.51.100.50", None);
    let (unauth_st, _, _) = response_status_and_head(&unauth_raw);
    assert_eq!(unauth_st, 401, "非回环无 Bearer 必须 401");

    // 6. /api/draw/preview 支持 image_file 资源引用（单层与多图层），并拒绝路径穿越与 .svg
    let (draw_st, draw_resp) = service.dispatch_json(
        "POST",
        "/api/draw/preview",
        &serde_json::json!({
            "image_file": saved_name,
            "material": "椴木",
            "thickness_mm": 3.0,
            "mode": "raster",
            "width_mm": 20.0,
            "height_mm": 20.0,
            "work_area_width_mm": 100.0,
            "work_area_height_mm": 100.0
        }),
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(draw_st, 200, "{draw_resp}");
    assert_eq!(draw_resp["success"], true);
    assert_eq!(
        draw_resp["result"]["artifacts"]["gcode_sha256"]
            .as_str()
            .unwrap()
            .len(),
        64
    );

    // 多图层支持 layers.raster_image_file
    let (layer_st, layer_resp) = service.dispatch_json(
        "POST",
        "/api/draw/preview",
        &serde_json::json!({
            "image_file": saved_name,
            "scene_json": {
                "type": "excalidraw",
                "version": 2,
                "elements": [{
                    "id": "img-1",
                    "type": "image",
                    "x": 0, "y": 0, "width": 64, "height": 64,
                    "isDeleted": false
                }]
            },
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 20.0,
            "height_mm": 20.0,
            "work_area_width_mm": 100.0,
            "work_area_height_mm": 100.0,
            "layers": {
                "version": 1,
                "raster_image_file": saved_name,
                "raster_frame": { "x": 0.0, "y": 0.0, "width": 64.0, "height": 64.0 },
                "items": [{ "kind": "image", "element_ids": ["img-1"] }]
            }
        }),
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(layer_st, 200, "{layer_resp}");
    assert_eq!(layer_resp["success"], true);

    // 路径穿越与禁止后缀被拒绝
    for evil in ["../outside.png", "bad.svg", "x.gcode"] {
        let (st, _) = service.dispatch_json(
            "POST",
            "/api/draw/preview",
            &serde_json::json!({
                "image_file": evil,
                "material": "椴木",
                "thickness_mm": 3.0,
                "mode": "raster"
            }),
            laser_contracts::CallerContext::Loopback,
        );
        assert_eq!(st, 400, "非法 image_file {evil} 必须返回 400");
    }
}

#[test]
fn p3_defer_gcode_opt_in_and_all_safety_gates() {
    let (temp, service) = p3_test_service();

    let png = sample_photo_png(100, 100);
    let up = http_post_raw_upload(Some("defer.png"), "application/octet-stream", &png, "");
    let up_json = parse_json_response(&service.handle_http(&up));
    let image_file = up_json["result"]["file_path"].as_str().unwrap().to_owned();

    // 0. 非布尔 defer_gcode 报 400
    let (bad_st, _) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": image_file,
            "material": "椴木",
            "thickness_mm": 3.0,
            "defer_gcode": "yes"
        }),
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(bad_st, 400);

    // 1. 默认（省略 defer_gcode）同步落盘并立即返回冻结 64 位 SHA-256
    let (sync_st, sync_resp) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": image_file,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 20.0,
            "height_mm": 20.0,
            "pixel_size_mm": 0.2,
            "image_mode": "dither"
        }),
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(sync_st, 200, "{sync_resp}");
    let sync_sha = sync_resp["result"]["artifacts"]["gcode_sha256"]
        .as_str()
        .expect("默认同步路径必须立即返回冻结 gcode_sha256")
        .to_owned();
    assert_eq!(sync_sha.len(), 64);
    assert_eq!(
        sync_resp["result"]["confirmation_snapshot"]["gcode_sha256"].as_str(),
        Some(sync_sha.as_str())
    );

    // 2. defer_gcode=true：立即返回（无 gcode_sha256、gcode_materializing=true），
    //    /api/twin/bundle 立即可直出 MTPB v1；/preview?download=1 强制阻塞等到落盘并匹配真实 SHA-256
    let (def_st, def_resp) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": image_file,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 20.0,
            "height_mm": 20.0,
            "pixel_size_mm": 0.2,
            "image_mode": "dither",
            "defer_gcode": true
        }),
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(def_st, 200, "{def_resp}");
    let wf_id = def_resp["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let gcode_file = def_resp["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(def_resp["result"]["artifacts"]["gcode_materializing"], true);
    assert!(def_resp["result"]["artifacts"]["gcode_sha256"].is_null());
    assert!(def_resp["result"]["confirmation_snapshot"].is_null());

    // /api/twin/bundle 立即返回 MTPB v1
    let bundle_req = format!(
        "GET /api/twin/bundle?workflow_id={wf_id} HTTP/1.1\r\nHost: 127.0.0.1:8766\r\n\r\n"
    );
    let (b_st, _, b_bytes) = response_status_and_head(&service.handle_http(bundle_req.as_bytes()));
    assert_eq!(b_st, 200);
    assert_eq!(&b_bytes[..4], b"MTPB");

    // /preview?path=*.gcode&download=1 阻塞等到落盘并返回与同步输出逐字节一致的物理内容
    let dl_req = format!(
        "GET /preview?path={gcode_file}&download=1 HTTP/1.1\r\nHost: 127.0.0.1:8766\r\n\r\n"
    );
    let (dl_st, _, dl_bytes) = response_status_and_head(&service.handle_http(dl_req.as_bytes()));
    assert_eq!(dl_st, 200);
    let actual_dl_sha = crate::sha256_hex(&dl_bytes);
    assert_eq!(
        actual_dl_sha, sync_sha,
        "defer_gcode 异步落盘内容必须与同步预览逐字节一致"
    );

    // 3. 走边框（action=frame）门禁：等待落盘并校验物理 SHA-256
    let (fr_st, fr_resp) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "frame",
            "workflow_id": wf_id,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(fr_st, 200, "走边框门禁应通过: {fr_resp}");

    // 4. 两点对位（/api/registration/preview）门禁：对 defer_gcode 任务等待落盘并通过物理 SHA-256 校验
    let (reg_st, reg_resp) = service.dispatch_json(
        "POST",
        "/api/registration/preview",
        &serde_json::json!({
            "workflow_id": wf_id,
            "design_points": [{"x": 0.0, "y": 0.0}, {"x": 20.0, "y": 0.0}],
            "measured_points": [{"x": 10.0, "y": 10.0}, {"x": 30.0, "y": 10.0}],
            "allow_scale": false
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(reg_st, 200, "两点对位门禁应通过: {reg_resp}");

    // 5. 篡改已落盘物理文件后，confirm_send 必须严格拦截（safety.md §3 零松动）
    let (tamper_st, tamper_preview) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": image_file,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 20.0,
            "height_mm": 20.0,
            "pixel_size_mm": 0.2,
            "image_mode": "dither",
            "defer_gcode": true
        }),
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(tamper_st, 200);
    let tamper_wf = tamper_preview["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let tamper_file = tamper_preview["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap()
        .to_owned();
    service
        .ensure_gcode_materialized(&tamper_wf)
        .expect("materialize tamper target");
    std::fs::write(
        temp.path().join("generated").join(&tamper_file),
        b"G21\nG90\nG1 X10 S999 F1000\nM5\nM2\n",
    )
    .unwrap();
    let (rej_st, rej_resp) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": tamper_wf,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(rej_st, 400, "篡改落盘文件必须被发送门禁拦截: {rej_resp}");
    assert_eq!(rej_resp["detail"]["error_code"], "send_gate_rejected");

    // 6. 严格模式审批创建 + 桌面批准（对刚返回的 defer_gcode=true 任务立即触发）
    service.set_strict_mode(true);
    let (st_def, def_strict) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": image_file,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 20.0,
            "height_mm": 20.0,
            "pixel_size_mm": 0.2,
            "image_mode": "dither",
            "defer_gcode": true
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_def, 200);
    let strict_wf = def_strict["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (ap_st, ap_resp) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": strict_wf,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
        laser_contracts::CallerContext::Lan {
            pairing_id: "pair-p3".into(),
        },
    );
    assert_eq!(ap_st, 202, "严格模式应阻塞等待冻结后创建审批: {ap_resp}");
    let approval_id = ap_resp["result"]["approval_id"]
        .as_str()
        .expect("approval_id")
        .to_owned();
    let (list_st, list_resp) = service.dispatch_json(
        "GET",
        "/v1/approvals?status=pending",
        &serde_json::Value::Null,
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(list_st, 200, "{list_resp}");
    let approval_digest = list_resp["result"]["approvals"]
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .find(|item| item["approval_id"].as_str() == Some(approval_id.as_str()))
        })
        .and_then(|item| item["digest"].as_str())
        .expect("desktop pending approval digest")
        .to_owned();
    let (exec_st, exec_resp) = service.dispatch_json(
        "POST",
        &format!("/v1/approvals/{approval_id}/approve"),
        &serde_json::json!({ "digest": approval_digest }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(
        exec_st, 200,
        "桌面批准应校验真实 SHA-256 并通过: {exec_resp}"
    );

    // 7. 连续覆盖预览 + 取消，确认零残留 .tmp 孤儿文件
    let mut last_wf = String::new();
    for power in [35, 45, 55, 65] {
        let (st, r) = service.dispatch_json(
            "POST",
            "/api/workflow",
            &serde_json::json!({
                "action": "preview",
                "source_type": "image",
                "image_file": image_file,
                "material": "椴木",
                "thickness_mm": 3.0,
                "width_mm": 20.0,
                "height_mm": 20.0,
                "pixel_size_mm": 0.2,
                "image_mode": "dither",
                "manual_params": { "power_percent": power },
                "defer_gcode": true
            }),
            laser_contracts::CallerContext::Desktop,
        );
        assert_eq!(st, 200);
        last_wf = r["result"]["workflow_id"].as_str().unwrap().to_owned();
    }
    let _ = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({ "action": "cancel", "workflow_id": last_wf }),
        laser_contracts::CallerContext::Desktop,
    );
    // 等待已提交任务落稳后检查目录中零 .tmp 残留
    std::thread::sleep(std::time::Duration::from_millis(80));
    let tmp_orphans: Vec<_> = std::fs::read_dir(temp.path().join("generated"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(
        tmp_orphans.is_empty(),
        "不应遗留任何临时 .tmp 孤儿文件: {tmp_orphans:?}"
    );
}

#[test]
fn p3_material_library_cache_invalidation_and_sharded_locks() {
    let (_temp, service) = p3_test_service();

    // 1. 热路径复用同一 Arc<MaterialLibrary>（零磁盘/SQLite 重读）
    let lib1 = service.effective_material_library().unwrap();
    let lib2 = service.effective_material_library().unwrap();
    assert!(
        std::sync::Arc::ptr_eq(&lib1, &lib2),
        "无写入时 effective_material_library 应零 I/O 复用同一 Arc 实例"
    );

    // 2. 通过材料库 API 写入新材料后必须即时失效并返回新版本
    let (save_st, save_resp) = service.dispatch_json(
        "POST",
        "/api/material-lab/manage",
        &serde_json::json!({
            "action": "save",
            "material": "P3测试胡桃木",
            "thickness_mm": 4.0,
            "laser_mode": "engrave",
            "engraving_mode": "raster",
            "laser_min_power": 0,
            "laser_max_power": 520,
            "feed_rate": 2100,
            "travel_rate": 3000,
            "passes": 1,
            "pixel_size_mm": 0.1,
            "threshold": -1
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(save_st, 200, "{save_resp}");
    let lib3 = service.effective_material_library().unwrap();
    assert!(
        !std::sync::Arc::ptr_eq(&lib1, &lib3),
        "写入材料库后缓存必须即时失效"
    );
    assert!(
        lib3.materials.contains_key("P3测试胡桃木"),
        "失效后应立即读到最新写入的材料"
    );

    // 删除该材料后缓存再次即时失效
    let (del_st, del_resp) = service.dispatch_json(
        "POST",
        "/api/material-lab/manage",
        &serde_json::json!({
            "action": "delete",
            "material": "P3测试胡桃木",
            "thickness_mm": 4.0,
            "confirmed": true
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(del_st, 200, "{del_resp}");
    let lib4 = service.effective_material_library().unwrap();
    assert!(!lib4.materials.contains_key("P3测试胡桃木"));

    // 3. 分片锁并发性：不同 workflow_id 可同时持锁；全局关停屏障与分片锁互斥
    let g_a = crate::workflow::record_transition_guard_for("wf-shard-alpha-1");
    let barrier_acquired = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = std::sync::Arc::clone(&barrier_acquired);
    let handle = std::thread::spawn(move || {
        // 找一个与 wf-shard-alpha-1 不同分片的 id 并发拿锁
        let _g_b = crate::workflow::record_transition_guard_for("wf-shard-beta-9999");
        flag.store(true, std::sync::atomic::Ordering::Release);
    });
    handle.join().unwrap();
    assert!(
        barrier_acquired.load(std::sync::atomic::Ordering::Acquire),
        "不同分片 workflow_id 不应互相阻塞"
    );
    drop(g_a);

    // 全局关停写屏障正常获取与释放
    let _global = crate::record_transition_guard();
}

#[test]
fn p3_compact_modal_v2_opt_in_end_to_end_and_default_unchanged() {
    let (temp, service) = p3_test_service();
    let png = sample_photo_png(80, 80);
    let up = http_post_raw_upload(Some("modal.png"), "application/octet-stream", &png, "");
    let up_json = parse_json_response(&service.handle_http(&up));
    let image_file = up_json["result"]["file_path"].as_str().unwrap().to_owned();

    let (st_default, r_default) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": image_file,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 16.0,
            "height_mm": 16.0,
            "pixel_size_mm": 0.2,
            "image_mode": "dither"
        }),
        laser_contracts::CallerContext::Loopback,
    );
    let (st_false, r_false) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": image_file,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 16.0,
            "height_mm": 16.0,
            "pixel_size_mm": 0.2,
            "image_mode": "dither",
            "compact_modal": false
        }),
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(st_default, 200);
    assert_eq!(st_false, 200);
    assert_eq!(
        r_default["result"]["artifacts"]["gcode_sha256"],
        r_false["result"]["artifacts"]["gcode_sha256"],
        "省略与显式 compact_modal=false 必须逐字节一致"
    );
    assert!(r_default["result"]["artifacts"]["compact_modal"].is_null());

    let (st_v2, r_v2) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": image_file,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 16.0,
            "height_mm": 16.0,
            "pixel_size_mm": 0.2,
            "image_mode": "dither",
            "compact_modal": true
        }),
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(st_v2, 200, "{r_v2}");
    assert_eq!(r_v2["result"]["artifacts"]["compact_modal"], true);
    let default_bytes = r_default["result"]["artifacts"]["gcode_bytes"]
        .as_u64()
        .unwrap();
    let v2_bytes = r_v2["result"]["artifacts"]["gcode_bytes"].as_u64().unwrap();
    assert!(
        v2_bytes < default_bytes,
        "compact_modal=true 应明显缩小体积 ({v2_bytes} vs {default_bytes})"
    );
    let v2_file = r_v2["result"]["artifacts"]["gcode_file"].as_str().unwrap();
    let v2_text = std::fs::read_to_string(temp.path().join("generated").join(v2_file)).unwrap();
    assert!(v2_text.contains("; Format: compact-modal-v2 (experimental)"));
    // 通过真实 confirm_send 安全门禁（物理 SHA-256 + 行安全检查 + 行程检查）
    let (send_st, send_resp) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": r_v2["result"]["workflow_id"],
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1",
            "network_telnet_port": 23
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(
        send_st, 200,
        "compact_modal=true 应顺利通过发送门禁: {send_resp}"
    );
}

#[test]
fn p3_raw_upload_purpose_draw_isolated_from_latest_upload() {
    let (temp, service) = p3_test_service();
    let user_png = sample_photo_png(48, 48);
    let draw_png = sample_photo_png(64, 64);

    // 1. 用户通过正常入口上传真实照片（落入 uploads/）
    let user_req = http_post_raw_upload(
        Some("user-photo.png"),
        "application/octet-stream",
        &user_png,
        "",
    );
    let (st_user, _, body_user) = response_status_and_head(&service.handle_http(&user_req));
    assert_eq!(st_user, 200);
    let user_json: serde_json::Value = serde_json::from_slice(&body_user).unwrap();
    let user_file = user_json["result"]["file_path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(temp.path().join("uploads").join(&user_file).is_file());

    // 2. 画板内部导图走 ?purpose=draw（落入 generated/ 且带 draw-up- 前缀）
    let mut draw_head = format!(
        "POST /api/upload/raw?purpose=draw HTTP/1.1\r\nHost: 127.0.0.1:8766\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nX-Upload-Filename: draw-canvas.png\r\n\r\n",
        draw_png.len()
    )
    .into_bytes();
    draw_head.extend_from_slice(&draw_png);
    let (st_draw, _, body_draw) = response_status_and_head(&service.handle_http(&draw_head));
    assert_eq!(st_draw, 200);
    let draw_json: serde_json::Value = serde_json::from_slice(&body_draw).unwrap();
    let draw_file = draw_json["result"]["file_path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        draw_file.starts_with("draw-up-"),
        "purpose=draw 保存文件名应带 draw-up- 前缀: {draw_file}"
    );
    assert!(temp.path().join("generated").join(&draw_file).is_file());
    assert!(!temp.path().join("uploads").join(&draw_file).exists());

    // 3. 语音/MCP 使用 latest_upload 时仍必须命中用户真实照片，而非画板临时图
    let latest = crate::files::find_latest_uploaded_image(
        &temp.path().join("uploads"),
        unix_seconds(),
        crate::files::LATEST_UPLOAD_MAX_AGE_SECS,
    )
    .expect("latest upload must exist");
    assert_eq!(latest.filename, user_file);

    // 4. 即使防御性在 uploads/ 目录出现 draw-up- 文件，find_latest_uploaded_image 也必须跳过
    std::fs::write(
        temp.path()
            .join("uploads")
            .join("draw-up-9999999999_0123456789_canvas.png"),
        &draw_png,
    )
    .unwrap();
    let latest_after = crate::files::find_latest_uploaded_image(
        &temp.path().join("uploads"),
        unix_seconds(),
        crate::files::LATEST_UPLOAD_MAX_AGE_SECS,
    )
    .expect("latest upload must still resolve to user photo");
    assert_eq!(latest_after.filename, user_file);

    // 5. purpose=draw 拒绝非位图后缀（.gcode）与未知 purpose
    let gcode_bytes = b"G21\nG90\nM2\n";
    let mut bad_ext = format!(
        "POST /api/upload/raw?purpose=draw HTTP/1.1\r\nHost: 127.0.0.1:8766\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nX-Upload-Filename: test.gcode\r\n\r\n",
        gcode_bytes.len()
    )
    .into_bytes();
    bad_ext.extend_from_slice(gcode_bytes);
    let (st_bad_ext, _, _) = response_status_and_head(&service.handle_http(&bad_ext));
    assert_eq!(st_bad_ext, 400, "purpose=draw 不得接受 .gcode 文件");

    let mut bad_purpose = format!(
        "POST /api/upload/raw?purpose=evil HTTP/1.1\r\nHost: 127.0.0.1:8766\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nX-Upload-Filename: ok.png\r\n\r\n",
        draw_png.len()
    )
    .into_bytes();
    bad_purpose.extend_from_slice(&draw_png);
    let (st_bad_purpose, _, _) = response_status_and_head(&service.handle_http(&bad_purpose));
    assert_eq!(st_bad_purpose, 400, "未知 purpose 必须拒绝");

    // 6. 画板预览可直接引用 draw-up-* 文件
    let (prev_st, prev_resp) = service.dispatch_json(
        "POST",
        "/api/draw/preview",
        &serde_json::json!({
            "image_file": draw_file,
            "material": "椴木",
            "thickness_mm": 3.0,
            "mode": "raster",
            "width_mm": 16.0,
            "height_mm": 16.0
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(
        prev_st, 200,
        "draw-up-* 应可被画板预览正常解析: {prev_resp}"
    );
}

#[test]
fn p3_draw_multilayer_validation_compact_modal_and_dag_cache() {
    let (temp, service) = p3_test_service();
    let png = sample_photo_png(64, 64);
    let mut draw_head = format!(
        "POST /api/upload/raw?purpose=draw HTTP/1.1\r\nHost: 127.0.0.1:8766\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nX-Upload-Filename: layer-raster.png\r\n\r\n",
        png.len()
    )
    .into_bytes();
    draw_head.extend_from_slice(&png);
    let (st_up, _, body_up) = response_status_and_head(&service.handle_http(&draw_head));
    assert_eq!(st_up, 200);
    let up_json: serde_json::Value = serde_json::from_slice(&body_up).unwrap();
    let raster_file = up_json["result"]["file_path"].as_str().unwrap().to_owned();

    let scene = serde_json::json!({
        "type": "excalidraw",
        "version": 2,
        "elements": [
            {
                "id": "bmp-1",
                "type": "image",
                "x": 0.0,
                "y": 0.0,
                "width": 100.0,
                "height": 100.0,
                "angle": 0.0,
                "isDeleted": false
            },
            {
                "id": "rect-1",
                "type": "rectangle",
                "x": 0.0,
                "y": 0.0,
                "width": 100.0,
                "height": 100.0,
                "angle": 0.0,
                "strokeColor": "#000000",
                "backgroundColor": "transparent",
                "isDeleted": false
            }
        ]
    });

    // 1. 多图层同样必须严格校验 defer_gcode 类型（非 bool 返 400）
    let (st_bad, resp_bad) = service.dispatch_json(
        "POST",
        "/api/draw/preview",
        &serde_json::json!({
            "image_file": raster_file,
            "scene_json": scene,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 25.0,
            "height_mm": 25.0,
            "defer_gcode": "yes",
            "layers": {
                "version": 1,
                "raster_image_file": raster_file,
                "raster_frame": { "x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0 },
                "items": [
                    { "kind": "image", "element_ids": ["bmp-1"] },
                    { "kind": "engrave", "element_ids": ["rect-1"], "vector_style": "outline" }
                ]
            }
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(
        st_bad, 400,
        "多图层非布尔 defer_gcode 必须返 400: {resp_bad}"
    );

    // 2. 多图层开启 compact_modal=true 时写入实验性头注释并复用 Stage 2 DAG 缓存
    let (st_ok1, resp_ok1) = service.dispatch_json(
        "POST",
        "/api/draw/preview",
        &serde_json::json!({
            "image_file": raster_file,
            "scene_json": scene,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 25.0,
            "height_mm": 25.0,
            "compact_modal": true,
            "layers": {
                "version": 1,
                "raster_image_file": raster_file,
                "raster_frame": { "x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0 },
                "items": [
                    { "kind": "image", "element_ids": ["bmp-1"], "power_percent": 50 },
                    { "kind": "engrave", "element_ids": ["rect-1"], "vector_style": "outline" }
                ]
            }
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_ok1, 200, "多图层 compact_modal 预览应成功: {resp_ok1}");
    let gcode_file = resp_ok1["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap();
    let gcode_text =
        std::fs::read_to_string(temp.path().join("generated").join(gcode_file)).unwrap();
    assert!(
        gcode_text.contains("; Format: compact-modal-v2 (experimental)"),
        "多图层 compact_modal=true 必须携带实验性格式头注释"
    );

    let hits_before = service.raster_dag_cache.stage2_hits();
    let (st_ok2, resp_ok2) = service.dispatch_json(
        "POST",
        "/api/draw/preview",
        &serde_json::json!({
            "image_file": raster_file,
            "scene_json": scene,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 25.0,
            "height_mm": 25.0,
            "compact_modal": false,
            "layers": {
                "version": 1,
                "raster_image_file": raster_file,
                "raster_frame": { "x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0 },
                "items": [
                    { "kind": "image", "element_ids": ["bmp-1"], "power_percent": 75 },
                    { "kind": "engrave", "element_ids": ["rect-1"], "vector_style": "outline" }
                ]
            }
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_ok2, 200, "多图层调功率二次预览应成功: {resp_ok2}");
    let hits_after = service.raster_dag_cache.stage2_hits();
    assert!(
        hits_after > hits_before,
        "多图层调功率应命中 Stage 2 DAG 缓存 (before={hits_before}, after={hits_after})"
    );
    let gcode_file2 = resp_ok2["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap();
    let gcode_text2 =
        std::fs::read_to_string(temp.path().join("generated").join(gcode_file2)).unwrap();
    assert!(
        !gcode_text2.contains("; Format: compact-modal-v2 (experimental)"),
        "compact_modal=false 不得写入实验性头注释"
    );
}

#[test]
fn p3_materializer_shutdown_cancels_instead_of_inline_writing() {
    let (temp, service) = p3_test_service();
    let png = sample_photo_png(48, 48);
    let up = http_post_raw_upload(Some("shut.png"), "application/octet-stream", &png, "");
    let up_json = parse_json_response(&service.handle_http(&up));
    let image_file = up_json["result"]["file_path"].as_str().unwrap().to_owned();

    // 主动进入关停态后，新提交的 defer_gcode 任务绝不可回落为内联写盘
    service.gcode_materializer.shutdown();
    let (st, resp) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": image_file,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 16.0,
            "height_mm": 16.0,
            "pixel_size_mm": 0.2,
            "image_mode": "dither",
            "defer_gcode": true
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st, 200, "{resp}");
    let wf_id = resp["result"]["workflow_id"].as_str().unwrap();
    let gcode_file = resp["result"]["artifacts"]["gcode_file"].as_str().unwrap();
    let wait_res = service.ensure_gcode_materialized(wf_id);
    assert!(
        matches!(wait_res, Err((409, _))),
        "关停后新延迟任务应被取消并返回 409，而非内联写盘: {wait_res:?}"
    );
    assert!(
        !temp.path().join("generated").join(gcode_file).exists(),
        "关停期被取消的任务不得落盘写入 .gcode 文件"
    );
}

/// `defer_gcode=true` 预览的 G-code 附件在后台落盘后按冻结 SHA-256 校验补存（过程记录），内容与冻结值一致。
#[test]
fn p3_deferred_gcode_trace_attachment_is_copied_after_materialization_with_frozen_sha() {
    let (temp, service) = p3_test_service();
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
    service.process_trace().unwrap().invalidate();

    let png = sample_photo_png(80, 80);
    let up = http_post_raw_upload(Some("trace.png"), "application/octet-stream", &png, "");
    let up_json = parse_json_response(&service.handle_http(&up));
    let image_file = up_json["result"]["file_path"].as_str().unwrap().to_owned();
    let (st, resp) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": image_file,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 16.0,
            "height_mm": 16.0,
            "pixel_size_mm": 0.2,
            "image_mode": "dither",
            "defer_gcode": true
        }),
        laser_contracts::CallerContext::Loopback,
    );
    assert_eq!(st, 200, "{resp}");
    let wf_id = resp["result"]["workflow_id"].as_str().unwrap().to_owned();
    let gcode_file = resp["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap()
        .to_owned();
    service
        .ensure_gcode_materialized(&wf_id)
        .expect("materialized");
    let (_, status) = service.dispatch_json(
        "POST",
        "/api/workflow",
        &serde_json::json!({"action": "status", "workflow_id": wf_id}),
        laser_contracts::CallerContext::Loopback,
    );
    let frozen = status["result"]["artifacts"]["gcode_sha256"]
        .as_str()
        .expect("frozen sha")
        .to_owned();

    let trace = service.process_trace().unwrap();
    let rows = |trace: &laser_runtime::ProcessTrace| -> Vec<serde_json::Value> {
        trace.flush();
        let Ok(mut days) = std::fs::read_dir(trace.dir()) else {
            return Vec::new();
        };
        let Some(Ok(day)) = days.next() else {
            return Vec::new();
        };
        std::fs::read_to_string(
            day.path()
                .join(laser_runtime::process_trace::TIMELINE_JSONL),
        )
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let attachment = loop {
        if let Some(row) = rows(trace)
            .into_iter()
            .find(|row| row["kind"] == "generate_attachment" && row["name"] == gcode_file)
        {
            break row;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "后台落盘后应补存 G-code 附件：{:?}",
            rows(trace)
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert_eq!(attachment["gcode_sha256"], frozen.as_str());
    trace.flush();
    let saved = trace.dir().join(attachment["saved"].as_str().unwrap());
    assert_eq!(
        crate::sha256_hex(&std::fs::read(&saved).unwrap()),
        frozen,
        "附件内容必须与冻结 SHA-256 一致"
    );
    let generate = rows(trace)
        .into_iter()
        .find(|row| row["kind"] == "generate" && row["workflow_id"] == wf_id.as_str())
        .expect("generate row");
    let entry = generate["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["field"] == "gcode_file")
        .cloned()
        .unwrap();
    assert!(
        entry["saved"].is_null(),
        "生成时尚未落盘，不得记成已保存: {entry}"
    );
    assert!(
        rows(trace)
            .iter()
            .all(|row| !(row["kind"] == "attachment_failed" && row["name"] == gcode_file)),
        "成功补存不应再记失败"
    );
}
