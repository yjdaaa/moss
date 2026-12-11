//! HTTP API 端到端性能回归基准：覆盖上传、图片预览、多图层画板预览、文字外框切割与 12 并发吞吐。

use std::fs;
use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use base64::Engine;
use image::{DynamicImage, Rgb, RgbImage};
use laser_api::ApiService;
use laser_contracts::builtin_material_library;
use laser_runtime::{LaserSettings, RuntimeDb, SplitSqliteStore};

fn current_rss_mb() -> Option<f64> {
    let pid = std::process::id().to_string();
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid])
        .output()
        .ok()?;
    let kb: f64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
    Some(kb / 1024.0)
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn synthetic_photo_png(w: u32, h: u32) -> Vec<u8> {
    let mut img = RgbImage::new(w, h);
    let mut state: u64 = 0x1234_5678_9abc_def0;
    for y in 0..h {
        let fy = f64::from(y) / f64::from(h);
        for x in 0..w {
            let fx = f64::from(x) / f64::from(w);
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let noise = ((state & 0xff) as f64 / 255.0 - 0.5) * 40.0;
            let wave = ((fx * 18.0).sin() * (fy * 18.0).cos() * 0.5 + 0.5) * 180.0 + 35.0;
            let r = (wave + noise).clamp(0.0, 255.0) as u8;
            let g = (wave * 0.92 + fx * 30.0 + noise).clamp(0.0, 255.0) as u8;
            let b = (wave * 0.85 + fy * 30.0 + noise).clamp(0.0, 255.0) as u8;
            img.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode benchmark PNG");
    out
}

fn http_post(path: &str, body: &[u8]) -> Vec<u8> {
    let mut req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    req.extend_from_slice(body);
    req
}

fn http_post_raw_upload(filename: &str, body: &[u8]) -> Vec<u8> {
    let mut req = format!(
        "POST /api/upload/raw HTTP/1.1\r\nHost: 127.0.0.1:9666\r\nContent-Type: application/octet-stream\r\nX-Upload-Filename: {filename}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    req.extend_from_slice(body);
    req
}

fn http_get(path: &str) -> Vec<u8> {
    format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:9666\r\n\r\n").into_bytes()
}

fn read_http_response_from_tcp(stream: &mut TcpStream) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64 * 1024);
    let mut chunk = [0u8; 65536];
    let mut expected_total: Option<usize> = None;
    loop {
        let n = stream.read(&mut chunk).expect("tcp read");
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if expected_total.is_none()
            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
        {
            let head = String::from_utf8_lossy(&buf[..pos]);
            let cl = head
                .lines()
                .skip(1)
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.trim()
                        .eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            expected_total = Some(pos + 4 + cl);
        }
        if let Some(total) = expected_total
            && buf.len() >= total
        {
            break;
        }
    }
    buf
}

fn json_body(resp: &[u8]) -> serde_json::Value {
    let pos = resp
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("http header separator");
    serde_json::from_slice(&resp[pos + 4..]).expect("json body")
}

fn main() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let uploads = root.join("uploads");
    let generated = root.join("generated_assets");
    let previews = root.join("previews");
    fs::create_dir_all(&uploads).expect("uploads");
    fs::create_dir_all(&generated).expect("generated");
    fs::create_dir_all(&previews).expect("previews");

    let db_path = root.join("moss.sqlite");
    let write_db = RuntimeDb::open(&db_path).expect("open db");
    let read_db = write_db
        .open_readonly()
        .expect("open readonly db")
        .map(|db| Arc::new(Mutex::new(db)));
    let store = Arc::new(SplitSqliteStore::new(
        Arc::new(Mutex::new(write_db)),
        read_db,
    ));

    let settings = LaserSettings {
        default_connection_mode: "network".into(),
        engraving_mode: "raster".into(),
        web_host: "127.0.0.1".into(),
        web_port: 9666,
        material_params_file: None,
    };
    let service = Arc::new(
        ApiService::new(settings, builtin_material_library())
            .with_runtime_path(root.to_path_buf())
            .with_upload_root(uploads.clone())
            .with_generated_root(generated.clone())
            .with_preview_roots(vec![previews, generated, uploads])
            .with_store(store),
    );

    // 1. 1000x1000 照片上传 + 图片工作流预览 + G-code 下载
    let png1000 = synthetic_photo_png(1000, 1000);
    let b64_1000 = base64::engine::general_purpose::STANDARD.encode(&png1000);
    let upload_body = serde_json::to_vec(&serde_json::json!({
        "filename": "photo_1000.png",
        "content_base64": format!("data:image/png;base64,{b64_1000}")
    }))
    .expect("upload json");
    let upload_req = http_post("/api/upload", &upload_body);
    let t = Instant::now();
    let upload_resp = service.handle_http(&upload_req);
    let t_upload = ms(t);
    let uploaded_file = json_body(&upload_resp)["result"]["file_path"]
        .as_str()
        .expect("file_path")
        .to_owned();

    let wf_body = serde_json::to_vec(&serde_json::json!({
        "action": "preview",
        "source_type": "image",
        "image_file": uploaded_file,
        "material": "椴木",
        "thickness_mm": 3.0,
        "width_mm": 100.0,
        "height_mm": 100.0,
        "work_area_width_mm": 140.0,
        "work_area_height_mm": 140.0,
        "pixel_size_mm": 0.1,
        "image_mode": "dither"
    }))
    .expect("wf json");
    let wf_req = http_post("/api/workflow", &wf_body);
    let t = Instant::now();
    let wf_resp = service.handle_http(&wf_req);
    let t_wf = ms(t);
    let wf_json = json_body(&wf_resp);
    assert_eq!(wf_json["success"], true, "workflow failed: {wf_json}");
    let gcode_file = wf_json["result"]["artifacts"]["gcode_file"]
        .as_str()
        .expect("gcode_file")
        .to_owned();

    let get_req = http_get(&format!("/preview?path={gcode_file}"));
    let t = Instant::now();
    let get_resp = service.handle_http(&get_req);
    let t_get = ms(t);
    println!(
        "[API R1 1000x1000] upload={t_upload:.2}ms workflow_preview={t_wf:.2}ms get_gcode={t_get:.2}ms({:.2}MB)",
        get_resp.len() as f64 / 1e6,
    );

    // 1b. 2000x2000 照片（R2）上传 + Jarvis 工作流预览 + 真实回环 TCP 带 Origin 的 /preview 零拷贝拉取
    let png2000 = synthetic_photo_png(2000, 2000);
    let b64_2000 = base64::engine::general_purpose::STANDARD.encode(&png2000);
    let upload2_body = serde_json::to_vec(&serde_json::json!({
        "filename": "photo_2000.png",
        "content_base64": format!("data:image/png;base64,{b64_2000}")
    }))
    .expect("upload2 json");
    let upload2_req = http_post("/api/upload", &upload2_body);
    let t = Instant::now();
    let upload2_resp = service.handle_http(&upload2_req);
    let t_upload2 = ms(t);
    let uploaded2_file = json_body(&upload2_resp)["result"]["file_path"]
        .as_str()
        .expect("file_path r2")
        .to_owned();

    let wf2_body = serde_json::to_vec(&serde_json::json!({
        "action": "preview",
        "source_type": "image",
        "image_file": uploaded2_file,
        "material": "椴木",
        "thickness_mm": 3.0,
        "width_mm": 200.0,
        "height_mm": 200.0,
        "work_area_width_mm": 240.0,
        "work_area_height_mm": 240.0,
        "pixel_size_mm": 0.1,
        "image_mode": "jarvis"
    }))
    .expect("wf2 json");
    let wf2_req = http_post("/api/workflow", &wf2_body);
    let t = Instant::now();
    let wf2_resp = service.handle_http(&wf2_req);
    let t_wf2 = ms(t);
    let wf2_json = json_body(&wf2_resp);
    assert_eq!(wf2_json["success"], true, "workflow r2 failed: {wf2_json}");
    let gcode2_file = wf2_json["result"]["artifacts"]["gcode_file"]
        .as_str()
        .expect("gcode_file r2")
        .to_owned();
    let wf2_id = wf2_json["result"]["workflow_id"]
        .as_str()
        .expect("workflow_id r2")
        .to_owned();

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local_addr");
    let svc_srv = Arc::clone(&service);
    std::thread::spawn(move || {
        let _ = ApiService::serve(listener, svc_srv);
    });
    let mut tcp = TcpStream::connect(addr).expect("connect loopback");
    let tcp_req = format!(
        "GET /preview?path={gcode2_file} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        addr.port(),
        addr.port(),
    );
    let t = Instant::now();
    tcp.write_all(tcp_req.as_bytes()).expect("tcp write");
    let tcp_resp = read_http_response_from_tcp(&mut tcp);
    let t_tcp_get2 = ms(t);

    let mut tcp_bundle = TcpStream::connect(addr).expect("connect loopback bundle");
    let bundle_req = format!(
        "GET /api/twin/bundle?workflow_id={wf2_id} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        addr.port(),
        addr.port(),
    );
    let t = Instant::now();
    tcp_bundle
        .write_all(bundle_req.as_bytes())
        .expect("tcp write bundle");
    let bundle_resp = read_http_response_from_tcp(&mut tcp_bundle);
    let t_tcp_bundle2 = ms(t);
    let rss_after_r2 = current_rss_mb().unwrap_or(0.0);
    println!(
        "[API R2 2000x2000] upload={t_upload2:.2}ms workflow_preview={t_wf2:.2}ms tcp_cors_get_gcode={t_tcp_get2:.2}ms({:.2}MB) tcp_cors_twin_bundle={t_tcp_bundle2:.2}ms({:.2}MB) rss={rss_after_r2:.1}MB",
        tcp_resp.len() as f64 / 1e6,
        bundle_resp.len() as f64 / 1e6,
    );

    // 1c. 外部上传 G-code 单遍扫描预览（复用 1000x1000 生成的 ~10.7MB .gcode）
    let r1_gcode_bytes =
        fs::read(root.join("generated_assets").join(&gcode_file)).expect("read r1 gcode");
    let b64_gcode = base64::engine::general_purpose::STANDARD.encode(&r1_gcode_bytes);
    let up_gc_body = serde_json::to_vec(&serde_json::json!({
        "filename": "uploaded_r1.gcode",
        "content_base64": b64_gcode
    }))
    .expect("up gc json");
    let up_gc_resp = service.handle_http(&http_post("/api/upload", &up_gc_body));
    let up_gc_file = json_body(&up_gc_resp)["result"]["file_path"]
        .as_str()
        .expect("uploaded gcode file_path")
        .to_owned();
    let gc_wf_body = serde_json::to_vec(&serde_json::json!({
        "action": "preview",
        "source_type": "gcode",
        "gcode_file": up_gc_file,
        "material": "椴木",
        "thickness_mm": 3.0,
        "work_area_width_mm": 140.0,
        "work_area_height_mm": 140.0
    }))
    .expect("gc wf json");
    let t = Instant::now();
    let gc_wf_resp = service.handle_http(&http_post("/api/workflow", &gc_wf_body));
    let t_gc_wf = ms(t);
    let gc_wf_json = json_body(&gc_wf_resp);
    assert_eq!(
        gc_wf_json["success"], true,
        "gcode workflow failed: {gc_wf_json}"
    );
    println!(
        "[API Uploaded G-code 10MB] workflow_preview={t_gc_wf:.2}ms size={:.2}MB",
        r1_gcode_bytes.len() as f64 / 1e6,
    );

    // 2. 图片轮廓描边（合成图 + 真实 BMP 样例）
    let outline_body = serde_json::to_vec(&serde_json::json!({
        "action": "preview",
        "source_type": "image",
        "image_file": uploaded_file,
        "engraving_mode": "outline",
        "material": "椴木",
        "thickness_mm": 3.0,
        "width_mm": 100.0,
        "height_mm": 100.0,
        "work_area_width_mm": 140.0,
        "work_area_height_mm": 140.0
    }))
    .expect("outline json");
    let outline_req = http_post("/api/workflow", &outline_body);
    let t = Instant::now();
    let outline_resp = service.handle_http(&outline_req);
    let t_outline = ms(t);
    assert_eq!(json_body(&outline_resp)["success"], true);
    println!("[API O1 1000x1000 Outline] workflow_preview={t_outline:.2}ms");

    let bmp_fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/images/打标机大全刻字图案-01 (20)_爱给网_aigei_com.bmp");
    if let Ok(raw_bmp) = fs::read(&bmp_fixture) {
        let b64_bmp = base64::engine::general_purpose::STANDARD.encode(&raw_bmp);
        let up_bmp = serde_json::to_vec(&serde_json::json!({
            "filename": "real_fixture.bmp",
            "content_base64": format!("data:image/bmp;base64,{b64_bmp}")
        }))
        .expect("up bmp json");
        let up_bmp_resp = service.handle_http(&http_post("/api/upload", &up_bmp));
        let bmp_file = json_body(&up_bmp_resp)["result"]["file_path"]
            .as_str()
            .expect("bmp file_path")
            .to_owned();
        let bmp_outline_body = serde_json::to_vec(&serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": bmp_file,
            "engraving_mode": "outline",
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 100.0,
            "height_mm": 76.6,
            "work_area_width_mm": 150.0,
            "work_area_height_mm": 150.0
        }))
        .expect("bmp outline json");
        let t = Instant::now();
        let bmp_resp = service.handle_http(&http_post("/api/workflow", &bmp_outline_body));
        let t_bmp = ms(t);
        assert_eq!(json_body(&bmp_resp)["success"], true);
        println!("[API O1 Real BMP 1097x841] workflow_preview={t_bmp:.2}ms");
    }

    // 3. 画板纯矢量预览（200 图形 + 1000x1000 PNG data URL，测 3 次 JSON 解析与无用 PNG 解码）
    let mut elements = Vec::with_capacity(200);
    let mut ids = Vec::with_capacity(200);
    for i in 0..200 {
        let id = format!("el-{i}");
        ids.push(id.clone());
        let x = f64::from(i % 20) * 40.0;
        let y = f64::from(i / 20) * 40.0;
        elements.push(serde_json::json!({
            "id": id,
            "type": "rectangle",
            "x": x, "y": y, "width": 30.0, "height": 30.0,
            "strokeColor": "#1e1e1e", "backgroundColor": "#1e1e1e",
            "fillStyle": "solid", "isDeleted": false
        }));
    }
    let draw_body = serde_json::to_vec(&serde_json::json!({
        "image_data_url": format!("data:image/png;base64,{b64_1000}"),
        "scene_json": { "type": "excalidraw", "version": 2, "elements": elements },
        "material": "椴木",
        "thickness_mm": 3.0,
        "mode": "vector",
        "width_mm": 100.0,
        "height_mm": 100.0,
        "work_area_width_mm": 140.0,
        "work_area_height_mm": 140.0
    }))
    .expect("draw json");
    let draw_req = http_post("/api/draw/preview", &draw_body);
    let t = Instant::now();
    let draw_resp = service.handle_http(&draw_req);
    let t_draw = ms(t);
    assert_eq!(json_body(&draw_resp)["success"], true);
    println!(
        "[API Draw Vector] elapsed={t_draw:.2}ms req={:.2}MB resp={:.2}KB",
        draw_body.len() as f64 / 1e6,
        draw_resp.len() as f64 / 1e3,
    );

    // 4. 画板多图层（纯矢量雕刻层，测无用 image_data_url 全解码）
    let layers_body = serde_json::to_vec(&serde_json::json!({
        "image_data_url": format!("data:image/png;base64,{b64_1000}"),
        "scene_json": { "type": "excalidraw", "version": 2, "elements": elements },
        "material": "椴木",
        "thickness_mm": 3.0,
        "width_mm": 100.0,
        "height_mm": 100.0,
        "work_area_width_mm": 140.0,
        "work_area_height_mm": 140.0,
        "layers": {
            "version": 1,
            "items": [{ "kind": "engrave", "vector_style": "outline", "element_ids": ids }]
        }
    }))
    .expect("layers json");
    let layers_req = http_post("/api/draw/preview", &layers_body);
    let t = Instant::now();
    let layers_resp = service.handle_http(&layers_req);
    let t_layers = ms(t);
    assert_eq!(json_body(&layers_resp)["success"], true);
    println!(
        "[API Draw Layers] elapsed={t_layers:.2}ms req={:.2}MB resp={:.2}KB",
        layers_body.len() as f64 / 1e6,
        layers_resp.len() as f64 / 1e3,
    );

    // 4b. 画板多图层（Image 1000² + Engrave + Cut 三层混合，验证直连 IR 与 CompactLayerBody）
    let img_ids: Vec<String> = ids.iter().take(90).cloned().collect();
    let half_ids: Vec<String> = ids.iter().skip(90).take(100).cloned().collect();
    let cut_ids: Vec<String> = ids.iter().skip(190).take(10).cloned().collect();
    let mixed_layers_body = serde_json::to_vec(&serde_json::json!({
        "image_data_url": format!("data:image/png;base64,{b64_1000}"),
        "scene_json": { "type": "excalidraw", "version": 2, "elements": elements },
        "material": "椴木",
        "thickness_mm": 3.0,
        "width_mm": 100.0,
        "height_mm": 100.0,
        "work_area_width_mm": 140.0,
        "work_area_height_mm": 140.0,
        "image_mode": "dither",
        "layers": {
            "version": 1,
            "raster_image_data_url": format!("data:image/png;base64,{b64_1000}"),
            "raster_frame": { "x": 0.0, "y": 0.0, "width": 790.0, "height": 390.0 },
            "items": [
                { "kind": "image", "element_ids": img_ids },
                { "kind": "engrave", "vector_style": "outline", "element_ids": half_ids },
                { "kind": "cut", "element_ids": cut_ids }
            ]
        }
    }))
    .expect("mixed layers json");
    let mixed_layers_req = http_post("/api/draw/preview", &mixed_layers_body);
    let t = Instant::now();
    let mixed_layers_resp = service.handle_http(&mixed_layers_req);
    let t_mixed_layers = ms(t);
    let mixed_json = json_body(&mixed_layers_resp);
    assert_eq!(
        mixed_json["success"], true,
        "mixed layers failed: {mixed_json}"
    );
    println!(
        "[API Draw Mixed 3-Layer 1000x1000] elapsed={t_mixed_layers:.2}ms resp={:.2}KB lines={}",
        mixed_layers_resp.len() as f64 / 1e3,
        mixed_json["result"]["artifacts"]["gcode_lines"],
    );

    // 5. 文字 + border_cut 连续 10 次（测字体缓存与单次排版复用）
    let text_body = serde_json::to_vec(&serde_json::json!({
        "text": "MOSS 激光雕刻测试",
        "material": "椴木",
        "thickness_mm": 3.0,
        "width_mm": 80.0,
        "height_mm": 30.0,
        "work_area_width_mm": 140.0,
        "work_area_height_mm": 140.0,
        "engrave_route": "vector",
        "border": { "shape": "rounded", "cut": true }
    }))
    .expect("text json");
    let text_req = http_post("/api/text-task/generate", &text_body);
    let t = Instant::now();
    for _ in 0..10 {
        let resp = service.handle_http(&text_req);
        let parsed = json_body(&resp);
        assert_eq!(parsed["success"], true, "text failed: {parsed}");
    }
    let t_text10 = ms(t);
    println!(
        "[API Text+BorderCut 10x] total={t_text10:.2}ms avg={:.2}ms",
        t_text10 / 10.0
    );

    // 6. 12 线程并发吞吐（1000x1000 图片工作流预览，命中 Stage 2 DAG 缓存）
    let t = Instant::now();
    let ok: usize = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..12)
            .map(|_| {
                let svc = Arc::clone(&service);
                let req = &wf_req;
                scope.spawn(move || {
                    let resp = svc.handle_http(req);
                    usize::from(json_body(&resp)["success"] == true)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("join")).sum()
    });
    let t_12 = ms(t);
    println!(
        "[API Concurrency 12x R1] ok={ok}/12 total={t_12:.2}ms throughput={:.1} req/s (avg {:.1}ms/req)",
        12_000.0 / t_12,
        t_12 / 12.0,
    );

    // 7. P3 专项基准：原始二进制上传（/api/upload/raw）+ DAG Key2 调参命中（同步与 defer_gcode=true）+ 并发吞吐
    let raw_up1_req = http_post_raw_upload("photo_1000_raw.png", &png1000);
    let t = Instant::now();
    let raw_up1_resp = service.handle_http(&raw_up1_req);
    let t_raw_up1 = ms(t);
    let raw_file1 = json_body(&raw_up1_resp)["result"]["file_path"]
        .as_str()
        .expect("raw file_path r1")
        .to_owned();

    let raw_up2_req = http_post_raw_upload("photo_2000_raw.png", &png2000);
    let t = Instant::now();
    let raw_up2_resp = service.handle_http(&raw_up2_req);
    let t_raw_up2 = ms(t);
    let raw_file2 = json_body(&raw_up2_resp)["result"]["file_path"]
        .as_str()
        .expect("raw file_path r2")
        .to_owned();
    println!(
        "[API P3 RawUpload] R1_1000={t_raw_up1:.2}ms({:.2}MB) R2_2000={t_raw_up2:.2}ms({:.2}MB)",
        png1000.len() as f64 / 1e6,
        png2000.len() as f64 / 1e6,
    );

    // 调功率/速度/过扫描命中 Stage 2：同步落盘 vs defer_gcode=true（交互调参）
    let r1_tweak_sync = http_post(
        "/api/workflow",
        &serde_json::to_vec(&serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": raw_file1,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 100.0,
            "height_mm": 100.0,
            "work_area_width_mm": 140.0,
            "work_area_height_mm": 140.0,
            "pixel_size_mm": 0.1,
            "image_mode": "dither",
            "manual_params": { "power_percent": 65, "feed_rate": 2100, "passes": 1 }
        }))
        .expect("r1 tweak sync"),
    );
    let t = Instant::now();
    let r1_sync_resp = service.handle_http(&r1_tweak_sync);
    let t_r1_hit_sync = ms(t);
    assert_eq!(json_body(&r1_sync_resp)["success"], true);

    let r1_tweak_defer = http_post(
        "/api/workflow",
        &serde_json::to_vec(&serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": raw_file1,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 100.0,
            "height_mm": 100.0,
            "work_area_width_mm": 140.0,
            "work_area_height_mm": 140.0,
            "pixel_size_mm": 0.1,
            "image_mode": "dither",
            "manual_params": { "power_percent": 70, "feed_rate": 2200, "passes": 1 },
            "defer_gcode": true
        }))
        .expect("r1 tweak defer"),
    );
    let t = Instant::now();
    let r1_defer_resp = service.handle_http(&r1_tweak_defer);
    let t_r1_hit_defer = ms(t);
    let r1_defer_json = json_body(&r1_defer_resp);
    assert_eq!(r1_defer_json["success"], true);
    let r1_defer_wf = r1_defer_json["result"]["workflow_id"]
        .as_str()
        .expect("r1 defer wf");
    let t = Instant::now();
    let r1_bundle_resp = service.handle_http(&http_get(&format!(
        "/api/twin/bundle?workflow_id={r1_defer_wf}"
    )));
    let t_r1_defer_bundle = ms(t);
    assert!(r1_bundle_resp.windows(4).any(|w| w == b"MTPB"));

    let r2_tweak_sync = http_post(
        "/api/workflow",
        &serde_json::to_vec(&serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": raw_file2,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 200.0,
            "height_mm": 200.0,
            "work_area_width_mm": 240.0,
            "work_area_height_mm": 240.0,
            "pixel_size_mm": 0.1,
            "image_mode": "jarvis",
            "manual_params": { "power_percent": 65, "feed_rate": 2100, "passes": 1 }
        }))
        .expect("r2 tweak sync"),
    );
    let t = Instant::now();
    let r2_sync_resp = service.handle_http(&r2_tweak_sync);
    let t_r2_hit_sync = ms(t);
    assert_eq!(json_body(&r2_sync_resp)["success"], true);

    let r2_tweak_defer = http_post(
        "/api/workflow",
        &serde_json::to_vec(&serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": raw_file2,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 200.0,
            "height_mm": 200.0,
            "work_area_width_mm": 240.0,
            "work_area_height_mm": 240.0,
            "pixel_size_mm": 0.1,
            "image_mode": "jarvis",
            "manual_params": { "power_percent": 70, "feed_rate": 2200, "passes": 1 },
            "defer_gcode": true
        }))
        .expect("r2 tweak defer"),
    );
    let t = Instant::now();
    let r2_defer_resp = service.handle_http(&r2_tweak_defer);
    let t_r2_hit_defer = ms(t);
    let r2_defer_json = json_body(&r2_defer_resp);
    assert_eq!(r2_defer_json["success"], true);
    let r2_defer_wf = r2_defer_json["result"]["workflow_id"]
        .as_str()
        .expect("r2 defer wf");
    let t = Instant::now();
    let r2_bundle_resp = service.handle_http(&http_get(&format!(
        "/api/twin/bundle?workflow_id={r2_defer_wf}"
    )));
    let t_r2_defer_bundle = ms(t);
    assert!(r2_bundle_resp.windows(4).any(|w| w == b"MTPB"));

    println!(
        "[API P3 DAG-Hit R1 1000x1000] sync={t_r1_hit_sync:.2}ms defer_gcode={t_r1_hit_defer:.2}ms twin_bundle={t_r1_defer_bundle:.2}ms"
    );
    println!(
        "[API P3 DAG-Hit R2 2000x2000] sync={t_r2_hit_sync:.2}ms defer_gcode={t_r2_hit_defer:.2}ms twin_bundle={t_r2_defer_bundle:.2}ms"
    );

    // 7b. P3 12 线程并发 defer_gcode=true（命中 Stage 2 DAG 缓存）
    let t = Instant::now();
    let ok_defer: usize = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..12)
            .map(|_| {
                let svc = Arc::clone(&service);
                let req = &r1_tweak_defer;
                scope.spawn(move || {
                    let resp = svc.handle_http(req);
                    usize::from(json_body(&resp)["success"] == true)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("join")).sum()
    });
    let t_12_defer = ms(t);
    println!(
        "[API P3 Concurrency 12x R1 defer_gcode] ok={ok_defer}/12 total={t_12_defer:.2}ms throughput={:.1} req/s (avg {:.1}ms/req)",
        12_000.0 / t_12_defer,
        t_12_defer / 12.0,
    );
    if let Some(rss) = current_rss_mb() {
        println!("[API Bench RSS] final={rss:.1}MB");
    }
}
