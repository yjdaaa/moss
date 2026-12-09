//! HTTP API 端到端性能回归基准：覆盖上传、图片预览、多图层画板预览、文字外框切割与 12 并发吞吐。

use std::fs;
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use base64::Engine;
use image::{DynamicImage, Rgb, RgbImage};
use laser_api::ApiService;
use laser_contracts::builtin_material_library;
use laser_runtime::{LaserSettings, RuntimeDb, SplitSqliteStore};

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

fn http_get(path: &str) -> Vec<u8> {
    format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:9666\r\n\r\n").into_bytes()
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

    // 2. 图片轮廓描边（测量 image_upload 是否白跑 prepare_raster）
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

    // 5. 文字 + border_cut 连续 3 次（测字体缓存与 3 次 TextTaskEngine）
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
    for _ in 0..3 {
        let resp = service.handle_http(&text_req);
        let parsed = json_body(&resp);
        assert_eq!(parsed["success"], true, "text failed: {parsed}");
    }
    let t_text3 = ms(t);
    println!(
        "[API Text+BorderCut 3x] total={t_text3:.2}ms avg={:.2}ms",
        t_text3 / 3.0
    );

    // 6. 12 线程并发吞吐（1000x1000 图片工作流预览）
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
}
