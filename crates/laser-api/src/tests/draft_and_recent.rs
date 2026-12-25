use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex, mpsc};

use super::*;

const ONE_PIXEL_PNG_B64: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

fn sqlite_test_service(
    temp: &tempfile::TempDir,
) -> (
    ApiService,
    Arc<Mutex<laser_runtime::RuntimeDb>>,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let uploads = temp.path().join("uploads");
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&uploads).unwrap();
    std::fs::create_dir_all(&gen_dir).unwrap();
    let db = Arc::new(Mutex::new(
        laser_runtime::RuntimeDb::open(temp.path().join("moss.db")).unwrap(),
    ));
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_db(db.clone())
    .with_upload_root(uploads.clone())
    .with_generated_root(gen_dir.clone())
    .with_preview_roots(vec![uploads.clone(), gen_dir.clone()])
    .with_transport_factory(fake_transport_factory(200_000));
    (service, db, uploads, gen_dir)
}

fn post_status(
    service: &ApiService,
    route: &str,
    body: &serde_json::Value,
) -> (u16, serde_json::Value) {
    post_with_ctx(
        service,
        route,
        body,
        laser_contracts::CallerContext::Desktop,
    )
}

fn upload_raw_file(service: &ApiService, filename: &str, bytes: &[u8]) -> serde_json::Value {
    let req_head = format!(
        "POST /api/upload/raw HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/octet-stream\r\nX-Upload-Filename: {filename}\r\nContent-Length: {}\r\n\r\n",
        bytes.len()
    );
    let mut raw = req_head.into_bytes();
    raw.extend_from_slice(bytes);
    parse_json_response(&service.handle_http(&raw))
}

fn small_gray_png_bytes(luma: u8) -> Vec<u8> {
    let img = image::GrayImage::from_pixel(16, 16, image::Luma([luma]));
    let mut buf = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut buf);
    img.write_to(&mut cursor, image::ImageFormat::Png).unwrap();
    buf
}

#[test]
fn draft_text_image_gcode_and_draw_replace_cleans_own_files_and_keeps_caches_and_uploads() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _db, uploads, gen_dir) = sqlite_test_service(&temp);

    // 1. 文字草稿创建与替换：旧记录和旧 .gcode / .png 被删，recent 默认不包含草稿
    let (st1, t1) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "第一版草稿",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true
        }),
    );
    assert_eq!(st1, 200, "{t1}");
    let t1_id = t1["result"]["workflow_id"].as_str().unwrap().to_owned();
    let t1_gcode = t1["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap()
        .to_owned();
    let t1_img = t1["result"]["artifacts"]["image_file"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(t1["result"]["draft"], true);
    assert_eq!(t1["result"]["display_name"], "第一版草稿");
    assert!(t1["result"]["input"].get("draft").is_none());
    assert!(gen_dir.join(&t1_gcode).exists());
    assert!(gen_dir.join(&t1_img).exists());

    let (st2, t2) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "第二版草稿",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true,
            "replace_draft_id": t1_id
        }),
    );
    assert_eq!(st2, 200, "{t2}");
    let t2_id = t2["result"]["workflow_id"].as_str().unwrap().to_owned();
    let t2_gcode = t2["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap()
        .to_owned();
    let t2_img = t2["result"]["artifacts"]["image_file"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(t1_id, t2_id);
    assert_eq!(t2["result"]["draft"], true);
    assert_eq!(t2["result"]["replaced_draft_id"], t1_id);
    assert!(
        !gen_dir.join(&t1_gcode).exists(),
        "旧文字草稿 .gcode 必须被清理"
    );
    assert!(
        !gen_dir.join(&t1_img).exists(),
        "旧文字草稿 .png 必须被清理"
    );
    assert!(gen_dir.join(&t2_gcode).exists());
    assert!(gen_dir.join(&t2_img).exists());
    let (old_st, _) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "status", "workflow_id": t1_id}),
    );
    assert_eq!(old_st, 404, "被替换的旧草稿记录必须从库中删除");

    // 2. 图片草稿替换：删旧 .gcode，但内容寻址缓存 img-src-* / img-pv-* 与用户上传原图绝不删
    let png_bytes = small_gray_png_bytes(40);
    let up_img = upload_raw_file(&service, "snow_peak.png", &png_bytes);
    assert_eq!(up_img["success"], true, "{up_img}");
    let saved_img = up_img["result"]["filename"].as_str().unwrap().to_owned();

    let (si1, img1) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": saved_img,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 30.0,
            "draft": true
        }),
    );
    assert_eq!(si1, 200, "{img1}");
    let img1_id = img1["result"]["workflow_id"].as_str().unwrap().to_owned();
    let img1_gcode = img1["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap()
        .to_owned();
    let img1_pv = img1["result"]["artifacts"]["image_file"]
        .as_str()
        .unwrap()
        .to_owned();
    let img1_src = img1["result"]["artifacts"]["source_image_file"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(img1_pv.starts_with("img-pv-"), "{img1_pv}");
    assert!(img1_src.starts_with("img-src-"), "{img1_src}");
    assert_eq!(img1["result"]["display_name"], "snow_peak.png");

    let (si2, img2) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": saved_img,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 40.0,
            "draft": true,
            "replace_draft_id": img1_id
        }),
    );
    assert_eq!(si2, 200, "{img2}");
    assert!(
        !gen_dir.join(&img1_gcode).exists(),
        "旧图片草稿 .gcode 应被清理"
    );
    assert!(
        gen_dir.join(&img1_pv).exists(),
        "内容寻址预览缓存 img-pv-* 绝不能删除"
    );
    assert!(
        gen_dir.join(&img1_src).exists(),
        "内容寻址原图缓存 img-src-* 绝不能删除"
    );
    assert!(
        uploads.join(&saved_img).exists(),
        "uploads/ 用户原图绝不能删除"
    );

    // 3. G-code 草稿替换：清理旧预览图 gc-*.png，保留用户上传的 .gcode 原文件
    let gcode_bytes = b"G21\nG90\nM4 S0\nG0 X0 Y0\nG1 X10 Y0 S200 F1000\nM5\n";
    let up_gc = upload_raw_file(&service, "my_bracket.gcode", gcode_bytes);
    assert_eq!(up_gc["success"], true, "{up_gc}");
    let saved_gc = up_gc["result"]["filename"].as_str().unwrap().to_owned();

    let (sg1, gc1) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "gcode",
            "gcode_file": saved_gc,
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true
        }),
    );
    assert_eq!(sg1, 200, "{gc1}");
    let gc1_id = gc1["result"]["workflow_id"].as_str().unwrap().to_owned();
    let gc1_pv = gc1["result"]["artifacts"]["image_file"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(gc1["result"]["display_name"], "my_bracket.gcode");

    let (sg2, gc2) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "gcode",
            "gcode_file": saved_gc,
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true,
            "replace_draft_id": gc1_id
        }),
    );
    assert_eq!(sg2, 200, "{gc2}");
    assert!(
        !gen_dir.join(&gc1_pv).exists(),
        "旧 G-code 草稿预览图 gc-*.png 应被清理"
    );
    assert!(
        uploads.join(&saved_gc).exists(),
        "用户上传的 G-code 原文件绝不能删除"
    );

    // 4. 画板草稿替换：删旧 .gcode 和 .scene.json，保留内容寻址原图 draw-src-*
    let (sd1, d1) = post_status(
        &service,
        "/api/draw/preview",
        &serde_json::json!({
            "image_data_url": ONE_PIXEL_PNG_B64,
            "material": "椴木",
            "thickness_mm": 3.0,
            "mode": "raster",
            "scene_json": {"type": "excalidraw", "version": 2},
            "name": "挂件草稿",
            "draft": true
        }),
    );
    assert_eq!(sd1, 200, "{d1}");
    let d1_id = d1["result"]["workflow_id"].as_str().unwrap().to_owned();
    let d1_gcode = d1["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap()
        .to_owned();
    let d1_scene = d1["result"]["artifacts"]["scene_file"]
        .as_str()
        .unwrap()
        .to_owned();
    let d1_src = d1["result"]["artifacts"]["image_file"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(d1_src.starts_with("draw-src-"), "{d1_src}");
    assert_eq!(d1["result"]["display_name"], "挂件草稿");
    assert_eq!(d1["result"]["origin"], "desktop");

    let (sd2, d2) = post_status(
        &service,
        "/api/draw/preview",
        &serde_json::json!({
            "image_data_url": ONE_PIXEL_PNG_B64,
            "material": "椴木",
            "thickness_mm": 3.0,
            "mode": "raster",
            "scene_json": {"type": "excalidraw", "version": 2},
            "draft": true,
            "replace_draft_id": d1_id
        }),
    );
    assert_eq!(sd2, 200, "{d2}");
    assert_eq!(d2["result"]["replaced_draft_id"], d1_id);
    assert_eq!(d2["result"]["display_name"], "画板作品");
    assert!(!gen_dir.join(&d1_gcode).exists(), "旧画板 .gcode 应被清理");
    assert!(
        !gen_dir.join(&d1_scene).exists(),
        "旧画板 .scene.json 应被清理"
    );
    assert!(
        gen_dir.join(&d1_src).exists(),
        "内容寻址画板底图 draw-src-* 绝不能删除"
    );

    // 5. 默认 recent 不包含任何未发送草稿；不传 draft 的普通预览行为不变并立刻可见
    let (sr, rec) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "recent"}),
    );
    assert_eq!(sr, 200, "{rec}");
    assert!(
        rec["result"]["workflows"].as_array().unwrap().is_empty(),
        "默认 recent 不能包含未发送草稿: {rec}"
    );

    let (sn, normal) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "普通预览",
            "material": "椴木",
            "thickness_mm": 3.0
        }),
    );
    assert_eq!(sn, 200, "{normal}");
    assert_eq!(normal["result"]["draft"], false);
    let normal_id = normal["result"]["workflow_id"].as_str().unwrap();

    let (_, rec_after) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "recent"}),
    );
    let ids: Vec<&str> = rec_after["result"]["workflows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["workflow_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![normal_id]);
}

#[test]
fn draft_replace_rejects_sent_non_draft_busy_calibration_and_invalid_params() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _db, _uploads, gen_dir) = sqlite_test_service(&temp);

    // 1. 普通非草稿预览不可被 replace_draft_id 替换
    let (_, normal) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({"text": "正式预览", "material": "椴木", "thickness_mm": 3.0}),
    );
    let normal_id = normal["result"]["workflow_id"].as_str().unwrap().to_owned();
    let normal_gcode = normal["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, resp) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "篡改",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true,
            "replace_draft_id": normal_id
        }),
    );
    assert_eq!(st, 409, "{resp}");
    assert_eq!(resp["detail"]["error_code"], "workflow_id_conflict");
    assert!(gen_dir.join(&normal_gcode).exists(), "被拒后原产物必须完好");

    // 2. 已发送完成的草稿（已转正）不可被替换
    let (_, sent_draft) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "准备开刻",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true
        }),
    );
    let sent_id = sent_draft["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let sent_gcode = sent_draft["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap()
        .to_owned();
    let (cs_st, cs_resp) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": sent_id,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1"
        }),
    );
    assert_eq!(cs_st, 200, "{cs_resp}");
    assert_eq!(cs_resp["result"]["draft"], false);
    let completed = wait_for_status(&service, &sent_id, "completed");
    assert_eq!(completed["result"]["status"], "completed");

    let (st_done, resp_done) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "试图替换已刻完记录",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true,
            "replace_draft_id": sent_id
        }),
    );
    assert_eq!(st_done, 409, "{resp_done}");
    assert_eq!(resp_done["detail"]["error_code"], "workflow_id_conflict");
    assert!(gen_dir.join(&sent_gcode).exists());

    // 3. 已取消的草稿不可替换
    let (_, cancelled_draft) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "取消草稿",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true
        }),
    );
    let cancelled_id = cancelled_draft["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (cst, _) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "cancel", "workflow_id": cancelled_id}),
    );
    assert_eq!(cst, 200);
    let (st_c, resp_c) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "替换已取消草稿",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true,
            "replace_draft_id": cancelled_id
        }),
    );
    assert_eq!(st_c, 409, "{resp_c}");
    assert_eq!(resp_c["detail"]["error_code"], "workflow_id_conflict");

    // 4. 正在启动预约中的草稿返回 409 device_busy
    let (_, live_draft) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "启动中草稿",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true
        }),
    );
    let live_id = live_draft["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    service
        .launching_workflows
        .lock()
        .unwrap()
        .active
        .insert(live_id.clone(), laser_device::CancellationToken::default());
    let (st_busy, resp_busy) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "试图替换启动中草稿",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true,
            "replace_draft_id": live_id
        }),
    );
    service
        .launching_workflows
        .lock()
        .unwrap()
        .active
        .remove(&live_id);
    assert_eq!(st_busy, 409, "{resp_busy}");
    assert_eq!(resp_busy["detail"]["error_code"], "device_busy");

    // 5. 标定记录不可替换；不存在的草稿返回 404 draft_not_found
    let (_, cal) = post_status(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3.0, "rows": 2, "columns": 2}),
    );
    let cal_id = cal["result"]["calibration_id"].as_str().unwrap().to_owned();
    let (st_cal, resp_cal) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "替换标定",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true,
            "replace_draft_id": cal_id
        }),
    );
    assert_eq!(st_cal, 409, "{resp_cal}");
    assert_eq!(resp_cal["detail"]["error_code"], "workflow_id_conflict");

    let (st_missing, resp_missing) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "替换不存在草稿",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true,
            "replace_draft_id": "wf-does-not-exist"
        }),
    );
    assert_eq!(st_missing, 404, "{resp_missing}");
    assert_eq!(resp_missing["detail"]["error_code"], "draft_not_found");

    // 6. 未带 draft:true 传 replace_draft_id 返回 400 draft_required；类型非法返回 400
    let (st_req, resp_req) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "忘传 draft",
            "material": "椴木",
            "thickness_mm": 3.0,
            "replace_draft_id": live_id
        }),
    );
    assert_eq!(st_req, 400, "{resp_req}");
    assert_eq!(resp_req["detail"]["error_code"], "draft_required");

    let (st_bad_draft, resp_bad_draft) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "坏参数",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": "yes"
        }),
    );
    assert_eq!(st_bad_draft, 400, "{resp_bad_draft}");
    assert_eq!(
        resp_bad_draft["detail"]["error_code"],
        "invalid_draft_param"
    );

    // 7. 传旧 workflow_id 原地覆盖仍然按现有规则返回 409 workflow_id_conflict（绝不放开）
    let (st_old_wf, resp_old_wf) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "workflow_id": live_id,
            "text": "原地覆盖草稿",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true
        }),
    );
    assert_eq!(st_old_wf, 409, "{resp_old_wf}");
    assert_eq!(resp_old_wf["detail"]["error_code"], "workflow_id_conflict");
}

#[test]
fn draft_replace_preserves_artifact_referenced_by_another_record() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _db, _uploads, gen_dir) = sqlite_test_service(&temp);

    let (st1, d1) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "共享刀路",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true
        }),
    );
    assert_eq!(st1, 200, "{d1}");
    let d1_id = d1["result"]["workflow_id"].as_str().unwrap().to_owned();
    let shared_gcode = d1["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap()
        .to_owned();
    let unreferenced_png = d1["result"]["artifacts"]["image_file"]
        .as_str()
        .unwrap()
        .to_owned();

    // 另一条存活记录引用了旧草稿的 .gcode 文件，但没有引用它的 .png
    let other_rec = laser_runtime::StoredRecord {
        kind: laser_runtime::RecordKind::Workflow,
        id: "wf-referencing-peer".into(),
        status: Some("completed".into()),
        payload: serde_json::json!({
            "workflow_id": "wf-referencing-peer",
            "status": "completed",
            "source_type": "gcode",
            "artifacts": {
                "gcode_file": shared_gcode,
                "image_file": "peer-only.png"
            },
            "created_at": 1000,
            "updated_at": 1000
        }),
    };
    service
        .with_effective_store(|store| store.put(&other_rec))
        .unwrap();

    let (st2, d2) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "替换后新草稿",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true,
            "replace_draft_id": d1_id
        }),
    );
    assert_eq!(st2, 200, "{d2}");
    assert!(
        gen_dir.join(&shared_gcode).exists(),
        "被其他存活记录引用的旧产物文件绝不能删除"
    );
    assert!(
        !gen_dir.join(&unreferenced_png).exists(),
        "无人引用的旧产物文件应当正常清理"
    );
}

/// 确定性并发测试用 HookedStore：在指定 `get` 调用点注入同步钩子，完全不靠 sleep 碰运气。
struct HookedStore {
    inner: laser_runtime::MemoryStore,
    on_get: Mutex<Option<Arc<dyn Fn(&str) + Send + Sync>>>,
}

impl HookedStore {
    fn new() -> Self {
        Self {
            inner: laser_runtime::MemoryStore::new(),
            on_get: Mutex::new(None),
        }
    }
    fn set_on_get(&self, hook: impl Fn(&str) + Send + Sync + 'static) {
        *self.on_get.lock().unwrap() = Some(Arc::new(hook));
    }
    fn clear_on_get(&self) {
        *self.on_get.lock().unwrap() = None;
    }
}

impl laser_runtime::RuntimeStore for HookedStore {
    fn get(
        &self,
        kind: laser_runtime::RecordKind,
        id: &str,
    ) -> Result<Option<laser_runtime::StoredRecord>, laser_runtime::SchemaError> {
        let res = self.inner.get(kind, id);
        if kind == laser_runtime::RecordKind::Workflow {
            let hook = self.on_get.lock().unwrap().clone();
            if let Some(hook) = hook {
                hook(id);
            }
        }
        res
    }
    fn put(&self, record: &laser_runtime::StoredRecord) -> Result<(), laser_runtime::SchemaError> {
        self.inner.put(record)
    }
    fn set_status(
        &self,
        kind: laser_runtime::RecordKind,
        id: &str,
        status: &str,
        now: f64,
    ) -> Result<bool, laser_runtime::SchemaError> {
        self.inner.set_status(kind, id, status, now)
    }
    fn list_recent(
        &self,
        kind: laser_runtime::RecordKind,
        limit: usize,
    ) -> Result<Vec<laser_runtime::StoredRecord>, laser_runtime::SchemaError> {
        self.inner.list_recent(kind, limit)
    }
    fn save_feedback(
        &self,
        workflow_id: &str,
        feedback: &serde_json::Value,
    ) -> Result<bool, laser_runtime::SchemaError> {
        self.inner.save_feedback(workflow_id, feedback)
    }
    fn adopt_feedback(
        &self,
        workflow_id: &str,
        feedback: &serde_json::Value,
        preview: &laser_runtime::StoredRecord,
    ) -> Result<bool, laser_runtime::SchemaError> {
        self.inner.adopt_feedback(workflow_id, feedback, preview)
    }
    fn list_workflows(
        &self,
        query: &laser_runtime::store::WorkflowQuery,
    ) -> Result<Vec<laser_runtime::StoredRecord>, laser_runtime::SchemaError> {
        self.inner.list_workflows(query)
    }
    fn replace_draft(
        &self,
        old_id: &str,
        new_record: &laser_runtime::StoredRecord,
    ) -> Result<laser_runtime::store::ReplaceDraftOutcome, laser_runtime::SchemaError> {
        self.inner.replace_draft(old_id, new_record)
    }
    fn delete_draft_if_eligible(
        &self,
        draft_id: &str,
        max_updated_at: Option<f64>,
    ) -> Result<Option<laser_runtime::StoredRecord>, laser_runtime::SchemaError> {
        self.inner
            .delete_draft_if_eligible(draft_id, max_updated_at)
    }
    fn list_prunable_draft_ids(
        &self,
        cutoff_unix: f64,
        max_keep: usize,
        exclude_ids: &[String],
    ) -> Result<Vec<String>, laser_runtime::SchemaError> {
        self.inner
            .list_prunable_draft_ids(cutoff_unix, max_keep, exclude_ids)
    }
    fn has_expired_drafts(&self, cutoff_unix: f64) -> Result<bool, laser_runtime::SchemaError> {
        self.inner.has_expired_drafts(cutoff_unix)
    }
    fn count_prunable_drafts(&self) -> Result<usize, laser_runtime::SchemaError> {
        self.inner.count_prunable_drafts()
    }
    fn claim_draft_prune_window(&self, now_unix: u64, interval_secs: u64) -> bool {
        self.inner.claim_draft_prune_window(now_unix, interval_secs)
    }
    fn find_referenced_artifact_names(
        &self,
        candidates: &[String],
    ) -> Result<HashSet<String>, laser_runtime::SchemaError> {
        self.inner.find_referenced_artifact_names(candidates)
    }
}

#[test]
fn draft_concurrent_replace_race_allows_only_one_winner_and_cleans_loser_files() {
    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let store = Arc::new(HookedStore::new());
    let service = Arc::new(
        ApiService::new(
            test_loopback_settings(),
            laser_contracts::builtin_material_library(),
        )
        .with_store(store.clone())
        .with_generated_root(gen_dir.clone())
        .with_preview_roots(vec![gen_dir.clone()]),
    );

    let (st0, init) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "初始草稿",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true
        }),
    );
    assert_eq!(st0, 200, "{init}");
    let init_id = init["result"]["workflow_id"].as_str().unwrap().to_owned();
    let init_gcode = init["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap()
        .to_owned();
    let init_png = init["result"]["artifacts"]["image_file"]
        .as_str()
        .unwrap()
        .to_owned();

    // 两个替换请求在各自通过前置校验后用 Barrier(2) 精确汇合，再同时生成并冲向提交临界区
    // 注意：不能在持有 transition 锁的 get 钩子里等另一个线程（同分片锁会互相阻塞），
    // 所以我们用 AtomicUsize 在两个线程分别进入 pre-check 时不做阻塞，改为在单独的 replace_draft 之前同步：
    // 这里直接用 Barrier(2) 在两条线程入口同步齐发，并用不同请求体确保各自产出独立文件。
    let start_barrier = Arc::new(Barrier::new(2));
    let mut handles = Vec::new();
    for label in ["并发替换甲", "并发替换乙"] {
        let svc = service.clone();
        let bar = start_barrier.clone();
        let target = init_id.clone();
        handles.push(std::thread::spawn(move || {
            bar.wait();
            post_status(
                &svc,
                "/api/text-task/generate",
                &serde_json::json!({
                    "text": label,
                    "material": "椴木",
                    "thickness_mm": 3.0,
                    "draft": true,
                    "replace_draft_id": target
                }),
            )
        }));
    }
    let results: Vec<(u16, serde_json::Value)> =
        handles.into_iter().map(|h| h.join().unwrap()).collect();
    let winners: Vec<_> = results.iter().filter(|(st, _)| *st == 200).collect();
    let losers: Vec<_> = results.iter().filter(|(st, _)| *st != 200).collect();
    assert_eq!(
        winners.len(),
        1,
        "并发替换同一草稿只能有一个成功: {results:?}"
    );
    assert_eq!(
        losers.len(),
        1,
        "并发替换同一草稿另一个必须失败: {results:?}"
    );
    assert_eq!(losers[0].0, 404, "{:?}", losers[0]);
    assert_eq!(losers[0].1["detail"]["error_code"], "draft_not_found");

    let winner_id = winners[0].1["result"]["workflow_id"].as_str().unwrap();
    let winner_gcode = winners[0].1["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap();
    let winner_png = winners[0].1["result"]["artifacts"]["image_file"]
        .as_str()
        .unwrap();

    // 库里只剩唯一胜出草稿，磁盘也只剩胜出草稿的 2 个文件（旧草稿与败者孤儿文件均已清理）
    use laser_runtime::RuntimeStore as _;
    let all = store
        .list_workflows(&laser_runtime::store::WorkflowQuery {
            limit: 50,
            include_drafts: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(all.len(), 1, "库里只能剩 1 条胜出草稿");
    assert_eq!(all[0].id, winner_id);
    assert!(!gen_dir.join(&init_gcode).exists());
    assert!(!gen_dir.join(&init_png).exists());
    let mut disk_files: Vec<String> = std::fs::read_dir(&gen_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    disk_files.sort();
    let mut expected_files = vec![winner_gcode.to_owned(), winner_png.to_owned()];
    expected_files.sort();
    assert_eq!(
        disk_files, expected_files,
        "败者刚生成的孤儿文件也必须被清理"
    );

    // 确定性提交临界区竞态：两条线程都已生成各自物理文件，在 commit_preview_record 入口用 Barrier(2) 精确汇合，
    // 100% 必走提交期并发路径并验证败者已写盘的新文件被彻底回收
    let current_draft_id = winner_id.to_owned();
    let commit_bar = Arc::new(Barrier::new(2));
    let mut commit_handles = Vec::new();
    for tag in ["alpha", "beta"] {
        let gcode_name = format!("text-race-{tag}.gcode");
        let png_name = format!("text-race-{tag}.png");
        std::fs::write(gen_dir.join(&gcode_name), format!("G21\n; {tag}\nM5\n")).unwrap();
        std::fs::write(gen_dir.join(&png_name), format!("png-{tag}")).unwrap();
        let new_id = format!("wf-race-{tag}");
        let rec = laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: new_id.clone(),
            status: Some("preview_ready".into()),
            payload: serde_json::json!({
                "workflow_id": new_id,
                "status": "preview_ready",
                "draft": true,
                "source_type": "text",
                "artifacts": {"gcode_file": gcode_name, "image_file": png_name},
                "created_at": unix_seconds(),
                "updated_at": unix_seconds()
            }),
        };
        let svc = service.clone();
        let bar = commit_bar.clone();
        let old_target = current_draft_id.clone();
        commit_handles.push(std::thread::spawn(move || {
            let opts = crate::workflow::DraftOptions {
                is_draft: true,
                replace_draft_id: Some(old_target),
            };
            bar.wait();
            svc.with_effective_store(|st| {
                crate::workflow::commit_preview_record(
                    st,
                    &rec,
                    crate::workflow::PreviewCommitContext {
                        jobs: &svc.active_jobs,
                        reservations: &svc.launching_workflows,
                        materializer: &svc.gcode_materializer,
                        twin_bundle_cache: &svc.twin_bundle_cache,
                        generated_root: svc.generated_root.as_deref(),
                        upload_root: svc.upload_root.as_deref(),
                        explicit_id: false,
                        draft_opts: &opts,
                        pending_commit: None,
                    },
                )
            })
        }));
    }
    let commit_results: Vec<_> = commit_handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .collect();
    let ok_commits: Vec<_> = commit_results
        .iter()
        .filter_map(|r| r.as_ref().ok())
        .collect();
    let err_commits: Vec<_> = commit_results
        .iter()
        .filter_map(|r| r.as_ref().err())
        .collect();
    assert_eq!(ok_commits.len(), 1, "{commit_results:?}");
    assert_eq!(err_commits.len(), 1, "{commit_results:?}");
    assert_eq!(err_commits[0].0, 404);
    assert_eq!(err_commits[0].1["detail"]["error_code"], "draft_not_found");
    let final_gcode = ok_commits[0]["artifacts"]["gcode_file"].as_str().unwrap();
    let final_png = ok_commits[0]["artifacts"]["image_file"].as_str().unwrap();
    let mut after_commit_files: Vec<String> = std::fs::read_dir(&gen_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    after_commit_files.sort();
    let mut expected_final = vec![final_gcode.to_owned(), final_png.to_owned()];
    expected_final.sort();
    assert_eq!(
        after_commit_files, expected_final,
        "提交期并发失败的线程已写盘的孤儿文件必须全部清理"
    );
}

#[test]
fn draft_race_confirm_send_vs_replace_never_engraves_unconfirmed_version() {
    // 场景 A：confirm_send 先拿到启动预约并转正，在打开设备连接处暂停；此时 replace 到达必须被 409 device_busy 拒绝，
    // 最终发往设备的是用户确认的原草稿 A 的精确刀路，绝不是 B。
    {
        let temp = tempfile::tempdir().unwrap();
        let gen_dir = temp.path().join("generated");
        std::fs::create_dir_all(&gen_dir).unwrap();
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let entered_tx = Arc::new(Mutex::new(Some(entered_tx)));
        let release_rx = Arc::new(Mutex::new(release_rx));
        let written_lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let inner_factory = recording_transport_factory(200_000, written_lines.clone());
        let blocking_factory: TransportFactory = Arc::new(move |spec| {
            if let Some(tx) = entered_tx.lock().unwrap().take() {
                let _ = tx.send(());
                let _ = release_rx.lock().unwrap().recv();
            }
            inner_factory(spec)
        });
        let db = Arc::new(Mutex::new(
            laser_runtime::RuntimeDb::open(temp.path().join("moss.db")).unwrap(),
        ));
        let service = Arc::new(
            ApiService::new(
                test_loopback_settings(),
                laser_contracts::builtin_material_library(),
            )
            .with_runtime_db(db)
            .with_generated_root(gen_dir.clone())
            .with_preview_roots(vec![gen_dir.clone()])
            .with_transport_factory(blocking_factory),
        );

        let (_, draft_a) = post_status(
            &service,
            "/api/text-task/generate",
            &serde_json::json!({
                "text": "CONFIRM_A",
                "material": "椴木",
                "thickness_mm": 3.0,
                "draft": true
            }),
        );
        let id_a = draft_a["result"]["workflow_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let gcode_a = draft_a["result"]["artifacts"]["gcode_file"]
            .as_str()
            .unwrap()
            .to_owned();
        let expected_lines_a: Vec<String> = laser_device::prepare_gcode_lines(
            &std::fs::read_to_string(gen_dir.join(&gcode_a)).unwrap(),
        )
        .unwrap()
        .lines;

        let svc_send = service.clone();
        let id_send = id_a.clone();
        let send_handle = std::thread::spawn(move || {
            post_status(
                &svc_send,
                "/api/workflow",
                &serde_json::json!({
                    "action": "confirm_send",
                    "workflow_id": id_send,
                    "confirmed": true,
                    "connection_mode": "network",
                    "network_host": "127.0.0.1"
                }),
            )
        });
        // 精确等到 confirm_send 已转正并进入建连窗口
        entered_rx.recv().unwrap();

        // 此时发来替换同一草稿的请求：必须被 409 device_busy 拦截，原文件不动
        let (rep_st, rep_resp) = post_status(
            &service,
            "/api/text-task/generate",
            &serde_json::json!({
                "text": "UNCONFIRMED_B",
                "material": "椴木",
                "thickness_mm": 3.0,
                "draft": true,
                "replace_draft_id": id_a
            }),
        );
        assert_eq!(rep_st, 409, "{rep_resp}");
        assert_eq!(rep_resp["detail"]["error_code"], "device_busy");
        assert!(
            gen_dir.join(&gcode_a).exists(),
            "开刻中的草稿文件绝不能被替换删掉"
        );

        release_tx.send(()).unwrap();
        let (cs_st, cs_resp) = send_handle.join().unwrap();
        assert_eq!(cs_st, 200, "{cs_resp}");
        assert_eq!(cs_resp["result"]["draft"], false);
        let done = wait_for_status(&service, &id_a, "completed");
        assert_eq!(done["result"]["status"], "completed");

        // 校验发给控制器的加工行逐行与原确认草稿 A 一致
        let sent_gcode_lines: Vec<String> = written_lines
            .lock()
            .unwrap()
            .iter()
            .filter(|l| !l.starts_with('$') && *l != "G4 P0")
            .map(|l| {
                // 去掉行号前缀 N<num> <line>
                if l.starts_with('N')
                    && let Some((_, rest)) = l.split_once(' ')
                {
                    rest.to_owned()
                } else {
                    (*l).clone()
                }
            })
            .collect();
        assert_eq!(
            sent_gcode_lines, expected_lines_a,
            "发往设备的刀路必须与用户确认的原草稿 A 完全一致"
        );
    }

    // 场景 B：confirm_send 刚完成第 1 次读取后被替换抢先提交，confirm_send 进入分片锁复核时
    // 旧草稿已被删 → 必须返回 404，0 次连接设备，绝不能误刻替换后的 B！
    {
        let temp = tempfile::tempdir().unwrap();
        let gen_dir = temp.path().join("generated");
        std::fs::create_dir_all(&gen_dir).unwrap();
        let store = Arc::new(HookedStore::new());
        let connect_calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = connect_calls.clone();
        let counting_factory: TransportFactory = Arc::new(move |spec| {
            calls_ref.fetch_add(1, Ordering::SeqCst);
            fake_transport_factory(200_000)(spec)
        });
        let service = Arc::new(
            ApiService::new(
                test_loopback_settings(),
                laser_contracts::builtin_material_library(),
            )
            .with_store(store.clone())
            .with_generated_root(gen_dir.clone())
            .with_preview_roots(vec![gen_dir.clone()])
            .with_transport_factory(counting_factory),
        );

        let (_, draft_a) = post_status(
            &service,
            "/api/text-task/generate",
            &serde_json::json!({
                "text": "OLD_A",
                "material": "椴木",
                "thickness_mm": 3.0,
                "draft": true
            }),
        );
        let id_a = draft_a["result"]["workflow_id"]
            .as_str()
            .unwrap()
            .to_owned();

        let (paused_tx, paused_rx) = mpsc::channel::<()>();
        let (resume_tx, resume_rx) = mpsc::channel::<()>();
        let armed = Arc::new(AtomicBool::new(true));
        let armed_in_hook = armed.clone();
        let paused_tx = Arc::new(Mutex::new(Some(paused_tx)));
        let resume_rx = Arc::new(Mutex::new(resume_rx));
        let watch_id = id_a.clone();
        // 仅拦截 confirm_send 的第 1 次 get（此时尚未持 transition 锁），让主线程完成 replace
        store.set_on_get(move |id| {
            if id == watch_id && armed_in_hook.swap(false, Ordering::SeqCst) {
                if let Some(tx) = paused_tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                let _ = resume_rx.lock().unwrap().recv();
            }
        });

        let svc_send = service.clone();
        let id_send = id_a.clone();
        let send_handle = std::thread::spawn(move || {
            post_status(
                &svc_send,
                "/api/workflow",
                &serde_json::json!({
                    "action": "confirm_send",
                    "workflow_id": id_send,
                    "confirmed": true,
                    "connection_mode": "network",
                    "network_host": "127.0.0.1"
                }),
            )
        });
        paused_rx.recv().unwrap();
        store.clear_on_get();

        let (rep_st, rep_resp) = post_status(
            &service,
            "/api/text-task/generate",
            &serde_json::json!({
                "text": "NEW_B",
                "material": "椴木",
                "thickness_mm": 3.0,
                "draft": true,
                "replace_draft_id": id_a
            }),
        );
        assert_eq!(rep_st, 200, "{rep_resp}");

        resume_tx.send(()).unwrap();
        let (cs_st, cs_resp) = send_handle.join().unwrap();
        assert_eq!(
            cs_st, 404,
            "草稿在开刻前已被替换时，旧 confirm_send 必须返回 404: {cs_resp}"
        );
        assert_eq!(
            connect_calls.load(Ordering::SeqCst),
            0,
            "被替换的旧草稿开刻绝不能连接设备或发送新草稿"
        );
    }

    // 场景 C：replace 已生成好新文件但尚未提交，confirm_send 抢先转正并开刻；
    // 随后 replace 进入提交临界区必须被 409 拒绝并清理自己刚写盘的孤儿文件，原草稿文件完好
    {
        let temp = tempfile::tempdir().unwrap();
        let (service, _db, _uploads, gen_dir) = sqlite_test_service(&temp);
        let (_, draft_a) = post_status(
            &service,
            "/api/text-task/generate",
            &serde_json::json!({
                "text": "SEND_FIRST_A",
                "material": "椴木",
                "thickness_mm": 3.0,
                "draft": true
            }),
        );
        let id_a = draft_a["result"]["workflow_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let gcode_a = draft_a["result"]["artifacts"]["gcode_file"]
            .as_str()
            .unwrap()
            .to_owned();

        // 模拟并发 replace 已通过前置检查并写出新文件，准备提交
        let orphan_gcode = "text-orphan-b.gcode";
        let orphan_png = "text-orphan-b.png";
        std::fs::write(gen_dir.join(orphan_gcode), "G21\n; B\nM5\n").unwrap();
        std::fs::write(gen_dir.join(orphan_png), b"png-b").unwrap();
        let pending_b = laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-late-replace-b".into(),
            status: Some("preview_ready".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-late-replace-b",
                "status": "preview_ready",
                "draft": true,
                "source_type": "text",
                "artifacts": {"gcode_file": orphan_gcode, "image_file": orphan_png},
                "created_at": unix_seconds(),
                "updated_at": unix_seconds()
            }),
        };

        // confirm_send 抢先转正并启动发送
        let (cs_st, cs_resp) = post_status(
            &service,
            "/api/workflow",
            &serde_json::json!({
                "action": "confirm_send",
                "workflow_id": id_a,
                "confirmed": true,
                "connection_mode": "network",
                "network_host": "127.0.0.1"
            }),
        );
        assert_eq!(cs_st, 200, "{cs_resp}");
        let _ = wait_for_status(&service, &id_a, "completed");

        // 迟到的 replace 提交被拒，且自动清理刚写盘的孤儿文件，不动已刻作品文件
        let opts = crate::workflow::DraftOptions {
            is_draft: true,
            replace_draft_id: Some(id_a.clone()),
        };
        let late_res = service.with_effective_store(|st| {
            crate::workflow::commit_preview_record(
                st,
                &pending_b,
                crate::workflow::PreviewCommitContext {
                    jobs: &service.active_jobs,
                    reservations: &service.launching_workflows,
                    materializer: &service.gcode_materializer,
                    twin_bundle_cache: &service.twin_bundle_cache,
                    generated_root: service.generated_root.as_deref(),
                    upload_root: service.upload_root.as_deref(),
                    explicit_id: false,
                    draft_opts: &opts,
                    pending_commit: None,
                },
            )
        });
        let (err_st, err_body) = late_res.unwrap_err();
        assert_eq!(err_st, 409, "{err_body}");
        assert!(
            matches!(
                err_body["detail"]["error_code"].as_str(),
                Some("device_busy" | "workflow_id_conflict")
            ),
            "{err_body}"
        );
        assert!(
            !gen_dir.join(orphan_gcode).exists(),
            "迟到替换的孤儿 .gcode 须清理"
        );
        assert!(
            !gen_dir.join(orphan_png).exists(),
            "迟到替换的孤儿 .png 须清理"
        );
        assert!(
            gen_dir.join(&gcode_a).exists(),
            "已开刻作品的物理文件绝不能被删"
        );
    }
}

#[test]
fn draft_confirm_send_promotes_enforces_sha256_and_protects_strict_mode_approval() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _db, _uploads, gen_dir) = sqlite_test_service(&temp);

    // 1. 篡改草稿物理 G-code 文件后，confirm_send 仍必须被物理 SHA-256 门禁拒绝
    let (_, tampered_draft) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "SHA检查",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true
        }),
    );
    let tampered_id = tampered_draft["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let tampered_gcode = tampered_draft["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap()
        .to_owned();
    std::fs::write(gen_dir.join(&tampered_gcode), "G21\nG0 X99 Y99\nM5\n").unwrap();

    let (bad_st, bad_resp) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": tampered_id,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1"
        }),
    );
    assert_eq!(bad_st, 400, "{bad_resp}");
    assert_eq!(bad_resp["detail"]["error_code"], "send_gate_rejected");

    // 2. 正常草稿在 confirm_send 后转正、成功发送并出现在 recent
    let (_, ok_draft) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "转正进最近",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true
        }),
    );
    let ok_id = ok_draft["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, rec_before) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "recent"}),
    );
    assert!(
        !rec_before["result"]["workflows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["workflow_id"] == ok_id),
        "转正前草稿不得出现在 recent"
    );

    let (send_st, send_resp) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": ok_id,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1"
        }),
    );
    assert_eq!(send_st, 200, "{send_resp}");
    assert_eq!(send_resp["result"]["draft"], false);
    assert!(send_resp["result"]["promoted_at"].as_u64().is_some());
    let _ = wait_for_status(&service, &ok_id, "completed");

    let (_, rec_after) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "recent"}),
    );
    assert!(
        rec_after["result"]["workflows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["workflow_id"] == ok_id && w["draft"] == false),
        "转正开刻后必须出现在 recent: {rec_after}"
    );

    // 3. 严格模式下非桌面端发起 confirm_send 返回 202 待审批时，草稿已转正，等待审批期间禁止被替换
    service.set_strict_mode(true);
    let (_, strict_draft) = post_with_ctx(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "严模式草稿",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true
        }),
        laser_contracts::CallerContext::Lan {
            pairing_id: "phone-1".into(),
        },
    );
    let strict_id = strict_draft["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (ap_st, ap_resp) = post_with_ctx(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": strict_id,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1"
        }),
        laser_contracts::CallerContext::Lan {
            pairing_id: "phone-1".into(),
        },
    );
    assert_eq!(ap_st, 202, "{ap_resp}");
    assert_eq!(ap_resp["result"]["status"], "approval_required");

    let (rep_st, rep_resp) = post_with_ctx(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "试图偷换待批草稿",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true,
            "replace_draft_id": strict_id
        }),
        laser_contracts::CallerContext::Lan {
            pairing_id: "phone-1".into(),
        },
    );
    assert_eq!(rep_st, 409, "{rep_resp}");
    assert_eq!(rep_resp["detail"]["error_code"], "workflow_id_conflict");
}

#[test]
fn draft_supports_frame_registration_and_feedback_without_early_promotion() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _db, _uploads, _gen_dir) = sqlite_test_service(&temp);

    let (st, created) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "MOSS",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true
        }),
    );
    assert_eq!(st, 200, "{created}");
    let draft_id = created["result"]["workflow_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 1. 走边框对草稿可用，且不会提前转正
    let (fr_st, fr_resp) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "frame",
            "workflow_id": draft_id,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1"
        }),
    );
    assert_eq!(fr_st, 200, "{fr_resp}");
    let (_, after_frame) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "status", "workflow_id": draft_id}),
    );
    assert_eq!(
        after_frame["result"]["draft"], true,
        "走边框不能让草稿提前转正"
    );

    // 2. 两点对位对草稿可用，且原草稿保持草稿态不转正
    let (reg_st, reg_resp) = post_status(
        &service,
        "/api/registration/preview",
        &serde_json::json!({
            "workflow_id": draft_id,
            "design_points": [{"x": 0.0, "y": 0.0}, {"x": 20.0, "y": 0.0}],
            "measured_points": [{"x": 10.0, "y": 10.0}, {"x": 30.0, "y": 10.0}]
        }),
    );
    assert_eq!(reg_st, 200, "{reg_resp}");
    let (_, after_reg) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "status", "workflow_id": draft_id}),
    );
    assert_eq!(
        after_reg["result"]["draft"], true,
        "两点对位不能让原草稿提前转正"
    );

    // 3. 反馈与反馈采纳对草稿可用，且原草稿保持草稿态不转正
    let (fb_st, fb_resp) = post_status(
        &service,
        "/api/feedback",
        &serde_json::json!({
            "workflow_id": draft_id,
            "feedback_text": "刻得太浅了"
        }),
    );
    assert_eq!(fb_st, 200, "{fb_resp}");
    let fb_id = fb_resp["result"]["feedback_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (acc_st, acc_resp) = post_status(
        &service,
        "/api/feedback/accept",
        &serde_json::json!({
            "workflow_id": draft_id,
            "feedback_id": fb_id,
            "confirmed": true
        }),
    );
    assert_eq!(acc_st, 200, "{acc_resp}");
    assert!(acc_resp["result"]["adopted_workflow_id"].as_str().is_some());
    let (_, after_fb) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "status", "workflow_id": draft_id}),
    );
    assert_eq!(
        after_fb["result"]["draft"], true,
        "反馈采纳不能让原草稿提前转正"
    );
}

#[test]
fn abandoned_drafts_are_pruned_by_expiry_quota_and_lazy_recent_sweep() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _db, _uploads, gen_dir) = sqlite_test_service(&temp);

    // 造两条过期草稿（更新于 48 小时前），其中一条的文件被另一条已完成记录引用
    let now = unix_seconds();
    let expired_ts = now.saturating_sub(48 * 3600);
    std::fs::write(gen_dir.join("text-exp-1.gcode"), "G21\nM5\n").unwrap();
    std::fs::write(gen_dir.join("text-exp-1.png"), b"png1").unwrap();
    std::fs::write(gen_dir.join("text-exp-shared.gcode"), "G21\nM5\n").unwrap();
    std::fs::write(gen_dir.join("text-exp-shared.png"), b"png2").unwrap();
    std::fs::write(gen_dir.join("text-fresh.gcode"), "G21\nM5\n").unwrap();
    std::fs::write(gen_dir.join("text-formal.gcode"), "G21\nM5\n").unwrap();

    let records = [
        laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-exp-1".into(),
            status: Some("preview_ready".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-exp-1",
                "status": "preview_ready",
                "draft": true,
                "source_type": "text",
                "artifacts": {"gcode_file": "text-exp-1.gcode", "image_file": "text-exp-1.png"},
                "created_at": expired_ts,
                "updated_at": expired_ts
            }),
        },
        laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-exp-shared".into(),
            status: Some("preview_ready".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-exp-shared",
                "status": "preview_ready",
                "draft": true,
                "source_type": "text",
                "artifacts": {"gcode_file": "text-exp-shared.gcode", "image_file": "text-exp-shared.png"},
                "created_at": expired_ts,
                "updated_at": expired_ts
            }),
        },
        laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-peer-keep".into(),
            status: Some("completed".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-peer-keep",
                "status": "completed",
                "source_type": "gcode",
                "artifacts": {"gcode_file": "text-exp-shared.gcode"},
                "created_at": expired_ts,
                "updated_at": expired_ts
            }),
        },
        laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-fresh-draft".into(),
            status: Some("preview_ready".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-fresh-draft",
                "status": "preview_ready",
                "draft": true,
                "source_type": "text",
                "artifacts": {"gcode_file": "text-fresh.gcode"},
                "created_at": now,
                "updated_at": now
            }),
        },
        laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-old-formal".into(),
            status: Some("preview_ready".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-old-formal",
                "status": "preview_ready",
                "source_type": "text",
                "artifacts": {"gcode_file": "text-formal.gcode"},
                "created_at": expired_ts,
                "updated_at": expired_ts
            }),
        },
    ];
    service.with_effective_store(|store| {
        for rec in &records {
            store.put(rec).unwrap();
        }
    });

    // 首次 recent 自动触发过期草稿清理：清掉两条过期草稿，但保留引用文件和新鲜草稿与非草稿老记录
    let (st, rec) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "recent"}),
    );
    assert_eq!(st, 200, "{rec}");
    assert!(
        service
            .load_record_payload(laser_runtime::RecordKind::Workflow, "wf-exp-1")
            .is_none()
    );
    assert!(
        service
            .load_record_payload(laser_runtime::RecordKind::Workflow, "wf-exp-shared")
            .is_none()
    );
    assert!(
        service
            .load_record_payload(laser_runtime::RecordKind::Workflow, "wf-fresh-draft")
            .is_some()
    );
    assert!(
        service
            .load_record_payload(laser_runtime::RecordKind::Workflow, "wf-old-formal")
            .is_some()
    );
    assert!(!gen_dir.join("text-exp-1.gcode").exists());
    assert!(!gen_dir.join("text-exp-1.png").exists());
    assert!(
        gen_dir.join("text-exp-shared.gcode").exists(),
        "过期草稿清理同样绝不能删被存活记录引用的文件"
    );
    assert!(!gen_dir.join("text-exp-shared.png").exists());
    assert!(gen_dir.join("text-fresh.gcode").exists());
    assert!(gen_dir.join("text-formal.gcode").exists());

    // 配额上限清理：注入 5 条新鲜草稿，prune_expired_drafts_at(..., max_keep=2) 只保留最新 2 条
    for idx in 1..=5u64 {
        let fname = format!("text-cap-{idx}.gcode");
        std::fs::write(gen_dir.join(&fname), "G21\nM5\n").unwrap();
        let rec = laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: format!("wf-cap-{idx}"),
            status: Some("preview_ready".into()),
            payload: serde_json::json!({
                "workflow_id": format!("wf-cap-{idx}"),
                "status": "preview_ready",
                "draft": true,
                "source_type": "text",
                "artifacts": {"gcode_file": fname},
                "created_at": now + idx,
                "updated_at": now + idx
            }),
        };
        service
            .with_effective_store(|store| store.put(&rec))
            .unwrap();
    }
    let pruned = service.prune_expired_drafts_at(now + 10, 86_400, 2);
    // 原有 wf-fresh-draft (now) + wf-cap-1..5 共 6 条，保留最新 2 条（wf-cap-4、wf-cap-5），删 4 条
    assert_eq!(pruned, 4);
    assert!(
        service
            .load_record_payload(laser_runtime::RecordKind::Workflow, "wf-cap-5")
            .is_some()
    );
    assert!(
        service
            .load_record_payload(laser_runtime::RecordKind::Workflow, "wf-cap-4")
            .is_some()
    );
    assert!(
        service
            .load_record_payload(laser_runtime::RecordKind::Workflow, "wf-cap-1")
            .is_none()
    );
    assert!(!gen_dir.join("text-cap-1.gcode").exists());
}

#[test]
fn recent_filters_by_limit_status_origin_source_type_and_preserves_legacy_records() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _db, _uploads, _gen_dir) = sqlite_test_service(&temp);

    let seed = [
        // 无 draft、无 display_name 的老记录
        laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-legacy".into(),
            status: Some("completed".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-legacy",
                "status": "completed",
                "source_type": "text",
                "origin": "desktop",
                "input": {"text": "老木牌记录", "material": "椴木", "thickness_mm": 3.0},
                "created_at": 100,
                "updated_at": 100
            }),
        },
        laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-voice-done".into(),
            status: Some("completed".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-voice-done",
                "status": "completed",
                "draft": false,
                "source_type": "image",
                "origin": "voice",
                "input": {"image_file": "1735000000_a1b2c3d4e5_cat.jpg", "material": "椴木"},
                "created_at": 200,
                "updated_at": 200
            }),
        },
        laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-mcp-cancelled".into(),
            status: Some("cancelled".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-mcp-cancelled",
                "status": "cancelled",
                "draft": false,
                "source_type": "gcode",
                "origin": "mcp_bridge",
                "input": {"gcode_file": "1735000000_0123456789_gear.gcode", "material": "亚克力"},
                "created_at": 300,
                "updated_at": 300
            }),
        },
        laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-draw-failed".into(),
            status: Some("failed".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-draw-failed",
                "status": "failed",
                "draft": false,
                "source_type": "draw",
                "origin": "desktop",
                "input": {"name": "小猫钥匙扣", "material": "椴木"},
                "created_at": 400,
                "updated_at": 400
            }),
        },
        // 未发送草稿（preview_ready）
        laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-unsent-draft".into(),
            status: Some("preview_ready".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-unsent-draft",
                "status": "preview_ready",
                "draft": true,
                "source_type": "text",
                "origin": "desktop",
                "input": {"text": "未发送草稿"},
                "created_at": unix_seconds(),
                "updated_at": unix_seconds()
            }),
        },
        // 没发送过就被取消的草稿（draft 仍为 true，不得进默认 recent）
        laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-cancelled-draft".into(),
            status: Some("cancelled".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-cancelled-draft",
                "status": "cancelled",
                "draft": true,
                "source_type": "text",
                "origin": "desktop",
                "input": {"text": "取消的草稿"},
                "created_at": unix_seconds(),
                "updated_at": unix_seconds()
            }),
        },
    ];
    service.with_effective_store(|store| {
        for rec in &seed {
            store.put(rec).unwrap();
        }
    });

    // 1. 默认 recent：不含未发送草稿，老记录照旧返回并自动补 display_name
    let (st, all) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "recent"}),
    );
    assert_eq!(st, 200, "{all}");
    let list = all["result"]["workflows"].as_array().unwrap();
    let ids: Vec<&str> = list
        .iter()
        .map(|w| w["workflow_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec![
            "wf-draw-failed",
            "wf-mcp-cancelled",
            "wf-voice-done",
            "wf-legacy"
        ]
    );
    assert_eq!(all["result"]["limit"], 50);
    assert_eq!(all["result"]["has_more"], false);
    assert_eq!(list[0]["display_name"], "小猫钥匙扣");
    assert_eq!(list[1]["display_name"], "gear.gcode");
    assert_eq!(list[2]["display_name"], "cat.jpg");
    assert_eq!(list[3]["display_name"], "老木牌记录");

    // 2. limit + has_more
    let (st_lim, lim) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "recent", "limit": 2}),
    );
    assert_eq!(st_lim, 200, "{lim}");
    assert_eq!(lim["result"]["workflows"].as_array().unwrap().len(), 2);
    assert_eq!(lim["result"]["limit"], 2);
    assert_eq!(lim["result"]["has_more"], true);

    // 3. 按状态筛选（单值 & 数组，使用 status_filter；老字段 status 忽略）
    let (_, only_done) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "recent", "status_filter": "completed", "status": "running"}),
    );
    assert_eq!(
        only_done["result"]["workflows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["workflow_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["wf-voice-done", "wf-legacy"]
    );
    let (_, incomplete) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "recent", "status_filter": ["cancelled", "failed"]}),
    );
    assert_eq!(
        incomplete["result"]["workflows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["workflow_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["wf-draw-failed", "wf-mcp-cancelled"]
    );

    // 4. 按发起来源筛选（origin_filter 支持 xiaozhi/ai）与内容类型筛选（source_filter）；老字段 origin/source_type 忽略
    let (_, xiaozhi) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "recent", "origin_filter": "xiaozhi", "origin": "center"}),
    );
    assert_eq!(
        xiaozhi["result"]["workflows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["workflow_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["wf-mcp-cancelled", "wf-voice-done"]
    );
    let (_, draw_only) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "recent",
            "source_filter": "draw",
            "origin_filter": "desktop",
            "source_type": "text"
        }),
    );
    assert_eq!(
        draw_only["result"]["workflows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["workflow_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["wf-draw-failed"]
    );

    // 5. include_drafts: true 可显式包含草稿
    let (_, with_drafts) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "recent", "include_drafts": true}),
    );
    assert_eq!(
        with_drafts["result"]["workflows"].as_array().unwrap().len(),
        6
    );

    // 6. 非法 limit 回退默认 50 且仍返回 200；非法新筛选字段返回 400 invalid_recent_filter
    for bad_limit in [
        serde_json::json!(0),
        serde_json::json!(-5),
        serde_json::json!(201),
        serde_json::json!("10"),
        serde_json::json!(1.5),
    ] {
        let (st_bad, resp_bad) = post_status(
            &service,
            "/api/workflow",
            &serde_json::json!({"action": "recent", "limit": bad_limit}),
        );
        assert_eq!(st_bad, 200, "{bad_limit}: {resp_bad}");
        assert_eq!(resp_bad["result"]["limit"], 50);
    }
    for bad_filter in [
        serde_json::json!({"action": "recent", "status_filter": "unknown"}),
        serde_json::json!({"action": "recent", "status_filter": []}),
        serde_json::json!({"action": "recent", "origin_filter": "hacker"}),
        serde_json::json!({"action": "recent", "source_filter": "svg"}),
        serde_json::json!({"action": "recent", "include_drafts": "true"}),
    ] {
        let (st_bad, resp_bad) = post_status(&service, "/api/workflow", &bad_filter);
        assert_eq!(st_bad, 400, "{bad_filter}: {resp_bad}");
        assert_eq!(resp_bad["detail"]["error_code"], "invalid_recent_filter");
    }
}

#[test]
fn display_name_rules_and_path_traversal_safety() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _db, _uploads, gen_dir) = sqlite_test_service(&temp);

    // 1. 文字：超长截断至 <=20 字并带省略号、折叠换行与剔除控制字符
    let (_, long_text) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "这是一段很长很长\n包含换行与\t空白的雕刻门牌文字一二三四五六七八九十",
            "material": "椴木",
            "thickness_mm": 3.0,
            "work_area_width_mm": 600.0,
            "work_area_height_mm": 200.0
        }),
    );
    assert_eq!(long_text["success"], true, "{long_text}");
    let dn = long_text["result"]["display_name"].as_str().unwrap();
    assert!(dn.chars().count() <= 20, "文字展示名应限长: {dn}");
    assert!(dn.ends_with('…'), "{dn}");
    assert!(!dn.chars().any(char::is_control), "{dn:?}");

    // 2. 上传文件名含路径穿越符号：存盘安全、display_name 剥离路径和时间戳哈希前缀
    let up_img = upload_raw_file(
        &service,
        "../../secret/my_mountain.png",
        &small_gray_png_bytes(80),
    );
    assert_eq!(up_img["success"], true, "{up_img}");
    let saved_img = up_img["result"]["filename"].as_str().unwrap().to_owned();
    let (_, img_prev) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": saved_img,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 20.0
        }),
    );
    assert_eq!(img_prev["success"], true, "{img_prev}");
    let img_dn = img_prev["result"]["display_name"].as_str().unwrap();
    assert_eq!(img_dn, "my_mountain.png");
    assert!(!img_dn.contains('/') && !img_dn.contains('\\') && !img_dn.contains(".."));

    let up_gc = upload_raw_file(
        &service,
        r"C:\Users\alice\..\..\evil\plate.gcode",
        b"G21\nG90\nM4 S0\nG0 X0 Y0\nG1 X5 Y0 S100 F1000\nM5\n",
    );
    assert_eq!(up_gc["success"], true, "{up_gc}");
    let saved_gc = up_gc["result"]["filename"].as_str().unwrap().to_owned();
    let (_, gc_prev) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "gcode",
            "gcode_file": saved_gc,
            "material": "椴木",
            "thickness_mm": 3.0
        }),
    );
    assert_eq!(gc_prev["success"], true, "{gc_prev}");
    assert_eq!(gc_prev["result"]["display_name"], "plate.gcode");

    // 3. 画板名字含路径穿越与控制字符：按用户输入清洗限长，绝不参与任何文件路径拼接
    let evil_name = format!("../../etc/passwd\r\n\x00\x1b{}", "长".repeat(80));
    let (st_draw, draw_prev) = post_status(
        &service,
        "/api/draw/preview",
        &serde_json::json!({
            "image_data_url": ONE_PIXEL_PNG_B64,
            "material": "椴木",
            "thickness_mm": 3.0,
            "mode": "raster",
            "name": evil_name
        }),
    );
    assert_eq!(st_draw, 200, "{draw_prev}");
    let draw_dn = draw_prev["result"]["display_name"].as_str().unwrap();
    assert!(draw_dn.chars().count() <= 48, "{draw_dn}");
    assert!(!draw_dn.chars().any(char::is_control), "{draw_dn:?}");
    let draw_gcode = draw_prev["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap();
    assert!(
        draw_gcode.starts_with("draw-") && !draw_gcode.contains("passwd"),
        "画板名字绝不能进入落盘文件名: {draw_gcode}"
    );
    assert!(gen_dir.join(draw_gcode).exists());

    // 非字符串 name 返回 400 invalid_name
    let (st_bad_name, bad_name) = post_status(
        &service,
        "/api/draw/preview",
        &serde_json::json!({
            "image_data_url": ONE_PIXEL_PNG_B64,
            "material": "椴木",
            "thickness_mm": 3.0,
            "mode": "raster",
            "name": 12345
        }),
    );
    assert_eq!(st_bad_name, 400, "{bad_name}");
    assert_eq!(bad_name["detail"]["error_code"], "invalid_name");

    // 4. 直接测试恶意老记录里的路径/控制字符文件名清洗边界
    for (raw, expected) in [
        ("1735123456_a1b2c3d4e5_logo.png", Some("logo.png")),
        ("../../etc/passwd", Some("passwd")),
        (
            r"..\..\secret\1735123456_0123456789_part.nc",
            Some("part.nc"),
        ),
        ("1735123456_0123456789_..", None),
        ("../../../..", None),
        ("dir/sub/", None),
        ("1735123456_0123456789_a\x00\x07\nb.png", Some("ab.png")),
        ("C:local.gcode", Some("local.gcode")),
    ] {
        assert_eq!(
            crate::files::extract_upload_display_name(raw, 48).as_deref(),
            expected,
            "raw={raw:?}"
        );
    }
}

#[test]
fn draft_defer_gcode_replace_and_symlink_protection_are_safe() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _db, _uploads, gen_dir) = sqlite_test_service(&temp);

    // 1. defer_gcode=true 光栅草稿替换：旧草稿取消物化且不留孤儿，新草稿可正常转正开刻
    let up_img = upload_raw_file(&service, "deferred_photo.png", &small_gray_png_bytes(60));
    assert_eq!(up_img["success"], true, "{up_img}");
    let saved_img = up_img["result"]["filename"].as_str().unwrap().to_owned();

    let (st1, d1) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": saved_img,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 20.0,
            "defer_gcode": true,
            "draft": true
        }),
    );
    assert_eq!(st1, 200, "{d1}");
    let d1_id = d1["result"]["workflow_id"].as_str().unwrap().to_owned();
    let d1_gcode = d1["result"]["artifacts"]["gcode_file"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st2, d2) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "preview",
            "source_type": "image",
            "image_file": saved_img,
            "material": "椴木",
            "thickness_mm": 3.0,
            "width_mm": 25.0,
            "defer_gcode": true,
            "draft": true,
            "replace_draft_id": d1_id
        }),
    );
    assert_eq!(st2, 200, "{d2}");
    let d2_id = d2["result"]["workflow_id"].as_str().unwrap().to_owned();

    // 确认开刻新草稿：自动等待后台落盘冻结、转正、通过物理 SHA-256 校验并完成发送
    let (cs_st, cs_resp) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": d2_id,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1"
        }),
    );
    assert_eq!(cs_st, 200, "{cs_resp}");
    assert_eq!(cs_resp["result"]["draft"], false);
    let done = wait_for_status(&service, &d2_id, "completed");
    assert_eq!(done["result"]["status"], "completed");
    assert!(
        !gen_dir.join(&d1_gcode).exists(),
        "被替换的延迟物化旧草稿不得留下孤儿 .gcode"
    );

    // 2. 符号链接与越界路径保护：绝不删除指向生成目录外的符号链接或目录外文件
    let outside_dir = temp.path().join("outside");
    std::fs::create_dir_all(&outside_dir).unwrap();
    let secret_file = outside_dir.join("keep.gcode");
    std::fs::write(&secret_file, "SECRET").unwrap();
    #[cfg(unix)]
    {
        let link_path = gen_dir.join("text-symlink-trap.gcode");
        std::os::unix::fs::symlink(&secret_file, &link_path).unwrap();
        let trap_rec = laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-symlink-trap".into(),
            status: Some("preview_ready".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-symlink-trap",
                "status": "preview_ready",
                "draft": true,
                "source_type": "text",
                "artifacts": {
                    "gcode_file": "text-symlink-trap.gcode",
                    "image_file": "../outside/keep.gcode"
                },
                "created_at": 10,
                "updated_at": 10
            }),
        };
        service
            .with_effective_store(|store| store.put(&trap_rec))
            .unwrap();
        let pruned = service.prune_expired_drafts_at(unix_seconds(), 60, 30);
        assert!(pruned >= 1);
        assert!(secret_file.exists(), "生成目录外的目标文件绝不能被删");
        assert!(
            std::fs::symlink_metadata(&link_path).is_ok(),
            "符号链接本身也绝不能被清理逻辑删除"
        );
    }
}

#[test]
fn legacy_status_and_recent_ignore_colliding_tool_params_and_invalid_limit() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _db, _uploads, _gen_dir) = sqlite_test_service(&temp);

    let (_, created) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "兼容参数测试",
            "material": "椴木",
            "thickness_mm": 3.0
        }),
    );
    assert_eq!(created["success"], true, "{created}");

    // 语音/MCP 转发的老调用可能顺手带上 origin:"center"、limit:"10"、status:"running"、source_type:"text"
    for action in ["status", "recent"] {
        let (st, resp) = post_status(
            &service,
            "/api/workflow",
            &serde_json::json!({
                "action": action,
                "origin": "center",
                "limit": "10",
                "status": "running",
                "source_type": "text"
            }),
        );
        assert_eq!(st, 200, "action={action} 必须兼容老参数不返回 400: {resp}");
        assert_eq!(resp["success"], true, "{resp}");
        assert_eq!(
            resp["result"]["workflows"].as_array().unwrap().len(),
            1,
            "action={action} 老参数不应误滤掉记录: {resp}"
        );
    }

    // status（无 workflow_id）完全忽略新筛选字段；recent 使用新字段名 origin_filter / status_filter / source_filter
    let (st_status_extra, status_resp) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "status",
            "origin_filter": "bogus",
            "status_filter": "bogus",
            "source_filter": "bogus",
            "limit": -99
        }),
    );
    assert_eq!(
        st_status_extra, 200,
        "无编号 status 不应解析筛选字段: {status_resp}"
    );

    let (st_recent_bad_limit, recent_bad_limit) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "recent",
            "limit": 999
        }),
    );
    assert_eq!(
        st_recent_bad_limit, 200,
        "recent 非法 limit 应回退默认 50: {recent_bad_limit}"
    );
    assert_eq!(recent_bad_limit["result"]["limit"], 50);
}

#[test]
fn failed_confirm_send_rolls_back_draft_promotion_for_unreachable_sha_and_machine_mismatch() {
    // 1. 设备连不上失败后，草稿恢复为 draft=true、去掉 promoted_at、recent 不含它，且可继续 replace_draft_id
    {
        let temp = tempfile::tempdir().unwrap();
        let (mut service, _db, _uploads, _gen_dir) = sqlite_test_service(&temp);
        let failing_factory: TransportFactory =
            Arc::new(|_spec| Err("simulated connection refused".into()));
        service = service.with_transport_factory(failing_factory);

        let (_, d1) = post_status(
            &service,
            "/api/text-task/generate",
            &serde_json::json!({
                "text": "连不上回滚",
                "material": "椴木",
                "thickness_mm": 3.0,
                "draft": true
            }),
        );
        let d1_id = d1["result"]["workflow_id"].as_str().unwrap().to_owned();

        let (st, resp) = post_status(
            &service,
            "/api/workflow",
            &serde_json::json!({
                "action": "confirm_send",
                "workflow_id": d1_id,
                "confirmed": true,
                "connection_mode": "network",
                "network_host": "127.0.0.1"
            }),
        );
        assert_ne!(st, 200, "设备连不上必须失败: {resp}");
        let (_, after) = post_status(
            &service,
            "/api/workflow",
            &serde_json::json!({"action": "status", "workflow_id": d1_id}),
        );
        assert_eq!(
            after["result"]["draft"], true,
            "连不上失败后必须恢复为草稿: {after}"
        );
        assert!(
            after["result"].get("promoted_at").is_none(),
            "恢复后应去掉 promoted_at: {after}"
        );

        let (_, rec) = post_status(
            &service,
            "/api/workflow",
            &serde_json::json!({"action": "recent"}),
        );
        assert!(
            rec["result"]["workflows"].as_array().unwrap().is_empty(),
            "recent 不能出现回滚后的草稿: {rec}"
        );

        let (rep_st, rep_resp) = post_status(
            &service,
            "/api/text-task/generate",
            &serde_json::json!({
                "text": "回滚后继续替换",
                "material": "椴木",
                "thickness_mm": 3.0,
                "draft": true,
                "replace_draft_id": d1_id
            }),
        );
        assert_eq!(
            rep_st, 200,
            "回滚后的草稿应允许继续 replace_draft_id: {rep_resp}"
        );
    }

    // 2. 物理 SHA 被改失败后，草稿恢复为 draft=true、recent 不含它，且可继续 replace_draft_id
    {
        let temp = tempfile::tempdir().unwrap();
        let (service, _db, _uploads, gen_dir) = sqlite_test_service(&temp);
        let (_, d1) = post_status(
            &service,
            "/api/text-task/generate",
            &serde_json::json!({
                "text": "SHA回滚",
                "material": "椴木",
                "thickness_mm": 3.0,
                "draft": true
            }),
        );
        let d1_id = d1["result"]["workflow_id"].as_str().unwrap().to_owned();
        let d1_gcode = d1["result"]["artifacts"]["gcode_file"]
            .as_str()
            .unwrap()
            .to_owned();
        std::fs::write(gen_dir.join(&d1_gcode), "G21\nG0 X1 Y1\nM5\n").unwrap();

        let (st, resp) = post_status(
            &service,
            "/api/workflow",
            &serde_json::json!({
                "action": "confirm_send",
                "workflow_id": d1_id,
                "confirmed": true,
                "connection_mode": "network",
                "network_host": "127.0.0.1"
            }),
        );
        assert_eq!(st, 400, "{resp}");
        assert_eq!(resp["detail"]["error_code"], "send_gate_rejected");

        let (_, after) = post_status(
            &service,
            "/api/workflow",
            &serde_json::json!({"action": "status", "workflow_id": d1_id}),
        );
        assert_eq!(
            after["result"]["draft"], true,
            "SHA 不符失败后必须恢复为草稿: {after}"
        );
        assert!(after["result"].get("promoted_at").is_none());

        let (_, rec) = post_status(
            &service,
            "/api/workflow",
            &serde_json::json!({"action": "recent"}),
        );
        assert!(rec["result"]["workflows"].as_array().unwrap().is_empty());

        let (rep_st, rep_resp) = post_status(
            &service,
            "/api/text-task/generate",
            &serde_json::json!({
                "text": "重生成",
                "material": "椴木",
                "thickness_mm": 3.0,
                "draft": true,
                "replace_draft_id": d1_id
            }),
        );
        assert_eq!(rep_st, 200, "{rep_resp}");
    }

    // 3. 机器绑定不符（409 preview_machine_mismatch）失败后，草稿恢复为 draft=true、recent 不含它，且可继续 replace_draft_id
    {
        let temp = tempfile::tempdir().unwrap();
        let (mut service, _db, _uploads, _gen_dir) = sqlite_test_service(&temp);
        service = service.with_runtime_path(temp.path().to_path_buf());
        // 在 settings.json 登记两台不同机器，让预览绑定到 machine-A，开刻却指向 machine-B
        let settings_json = serde_json::json!({
            "laser_machines": {
                "next_id": 3,
                "machines": {
                    "m-a": {
                        "display_name": "机器A",
                        "identity": {"firmware": "FluidNC", "version": "3.7", "machine_name": "LaserA"},
                        "addresses": [{"target": "10.0.0.11:23", "kind": "network", "last_seen_at": 1000}],
                        "materials": {
                            "椴木|3|outline": {"laser_max_power": 420, "feed_rate": 1600, "passes": 1, "source": "manual", "updated_at": 1000}
                        },
                        "created_at": 1000,
                        "updated_at": 1000
                    },
                    "m-b": {
                        "display_name": "机器B",
                        "identity": {"firmware": "FluidNC", "version": "3.7", "machine_name": "LaserB"},
                        "addresses": [{"target": "10.0.0.12:23", "kind": "network", "last_seen_at": 1000}],
                        "materials": {},
                        "created_at": 1000,
                        "updated_at": 1000
                    }
                }
            }
        });
        std::fs::write(
            temp.path().join("settings.json"),
            serde_json::to_string_pretty(&settings_json).unwrap(),
        )
        .unwrap();
        service.invalidate_runtime_settings_cache();
        service.set_laser_connected_spec(&laser_device::ConnectionSpec::Tcp {
            host: "10.0.0.11".into(),
            port: 23,
        });

        let (st_p, d1) = post_status(
            &service,
            "/api/text-task/generate",
            &serde_json::json!({
                "text": "换机回滚",
                "material": "椴木",
                "thickness_mm": 3.0,
                "connection_mode": "network",
                "network_host": "10.0.0.11",
                "network_telnet_port": 23,
                "draft": true
            }),
        );
        assert_eq!(st_p, 200, "{d1}");
        assert!(
            d1["result"]["artifacts"]["machine_binding"].is_object(),
            "预览应命中机器A绑定: {d1}"
        );
        let d1_id = d1["result"]["workflow_id"].as_str().unwrap().to_owned();

        let (st_send, send_resp) = post_status(
            &service,
            "/api/workflow",
            &serde_json::json!({
                "action": "confirm_send",
                "workflow_id": d1_id,
                "confirmed": true,
                "connection_mode": "network",
                "network_host": "10.0.0.12",
                "network_telnet_port": 23
            }),
        );
        assert_eq!(st_send, 409, "{send_resp}");
        assert_eq!(
            send_resp["detail"]["error_code"],
            "preview_machine_mismatch"
        );

        let (_, after) = post_status(
            &service,
            "/api/workflow",
            &serde_json::json!({"action": "status", "workflow_id": d1_id}),
        );
        assert_eq!(
            after["result"]["draft"], true,
            "换机失败后必须恢复为草稿: {after}"
        );
        assert!(after["result"].get("promoted_at").is_none());

        let (_, rec) = post_status(
            &service,
            "/api/workflow",
            &serde_json::json!({"action": "recent"}),
        );
        assert!(rec["result"]["workflows"].as_array().unwrap().is_empty());

        let (rep_st, rep_resp) = post_status(
            &service,
            "/api/text-task/generate",
            &serde_json::json!({
                "text": "换机重做",
                "material": "椴木",
                "thickness_mm": 3.0,
                "draft": true,
                "replace_draft_id": d1_id
            }),
        );
        assert_eq!(rep_st, 200, "{rep_resp}");
    }
}

#[test]
fn draft_cancelled_while_connecting_is_restored_as_cancelled_draft() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _db, _uploads, _gen_dir) = sqlite_test_service(&temp);
    let (connecting_tx, connecting_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let connecting_tx = std::sync::Mutex::new(connecting_tx);
    let release_rx = std::sync::Mutex::new(release_rx);
    let factory: TransportFactory = Arc::new(move |_spec| {
        let _ = connecting_tx.lock().unwrap().send(());
        let _ = release_rx.lock().unwrap().recv();
        Err("simulated connection refused".into())
    });
    let service = service.with_transport_factory(factory);
    let (_, draft) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({"text": "连接途中取消", "material": "椴木", "thickness_mm": 3.0, "draft": true}),
    );
    let id = draft["result"]["workflow_id"].as_str().unwrap().to_owned();

    let send_status = std::thread::scope(|scope| {
        let send = scope.spawn(|| {
            post_status(
                &service,
                "/api/workflow",
                &serde_json::json!({"action": "confirm_send", "workflow_id": id, "confirmed": true,
                    "connection_mode": "network", "network_host": "127.0.0.1"}),
            )
            .0
        });
        connecting_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("开刻应当走到连接设备这一步");
        let (cancel_status, cancel) = post_status(
            &service,
            "/api/workflow",
            &serde_json::json!({"action": "cancel", "workflow_id": id}),
        );
        // 先放行再断言，断言失败时发送线程也能退出
        drop(release_tx);
        assert_eq!(cancel_status, 200, "{cancel}");
        send.join().unwrap()
    });
    assert_ne!(send_status, 200, "取消后不得开始发送");

    let (_, after) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "status", "workflow_id": id}),
    );
    assert_eq!(
        after["result"]["status"], "cancelled",
        "取消状态不能被改回可发送: {after}"
    );
    assert_eq!(
        after["result"]["draft"], true,
        "从没刻过，应恢复成草稿: {after}"
    );
    assert!(after["result"].get("promoted_at").is_none(), "{after}");
    let (_, recent) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "recent"}),
    );
    assert!(
        recent["result"]["workflows"].as_array().unwrap().is_empty(),
        "{recent}"
    );
    assert_eq!(
        service.prune_expired_drafts_at(unix_seconds() + 10, 1, 30),
        1,
        "过期后应能自动清理"
    );
}

#[test]
fn cancelled_unsent_draft_is_pruned_and_its_unreferenced_files_are_cleaned() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _db, _uploads, gen_dir) = sqlite_test_service(&temp);

    let now = unix_seconds();
    let expired_ts = now.saturating_sub(48 * 3600);
    std::fs::write(gen_dir.join("text-cancelled-draft.gcode"), "G21\nM5\n").unwrap();
    std::fs::write(gen_dir.join("text-cancelled-draft.png"), b"png").unwrap();
    std::fs::write(gen_dir.join("text-sent-cancelled.gcode"), "G21\nM5\n").unwrap();

    service.with_effective_store(|store| {
        // 1. 没发送过就被取消的过期草稿（draft=true, status=cancelled, 无 send_result）→ 应被清理
        store
            .put(&laser_runtime::StoredRecord {
                kind: laser_runtime::RecordKind::Workflow,
                id: "wf-cancelled-unsent-draft".into(),
                status: Some("cancelled".into()),
                payload: serde_json::json!({
                    "workflow_id": "wf-cancelled-unsent-draft",
                    "status": "cancelled",
                    "draft": true,
                    "source_type": "text",
                    "artifacts": {
                        "gcode_file": "text-cancelled-draft.gcode",
                        "image_file": "text-cancelled-draft.png"
                    },
                    "created_at": expired_ts,
                    "updated_at": expired_ts
                }),
            })
            .unwrap();
        // 2. 带 send_result 的取消记录（哪怕异常标了 draft=true 也不得被当成未发送草稿清理）
        store
            .put(&laser_runtime::StoredRecord {
                kind: laser_runtime::RecordKind::Workflow,
                id: "wf-cancelled-with-send-result".into(),
                status: Some("cancelled".into()),
                payload: serde_json::json!({
                    "workflow_id": "wf-cancelled-with-send-result",
                    "status": "cancelled",
                    "draft": true,
                    "source_type": "text",
                    "send_result": {"can_resume": true, "lines_completed": 10},
                    "artifacts": {"gcode_file": "text-sent-cancelled.gcode"},
                    "created_at": expired_ts,
                    "updated_at": expired_ts
                }),
            })
            .unwrap();
    });

    let pruned = service.prune_expired_drafts_at(now, laser_runtime::store::DRAFT_TTL_SECS, 30);
    assert_eq!(pruned, 1, "应只清理 1 条未发送的已取消草稿");
    assert!(
        service
            .load_record_payload(
                laser_runtime::RecordKind::Workflow,
                "wf-cancelled-unsent-draft"
            )
            .is_none(),
        "未发送的已取消草稿必须被回收"
    );
    assert!(!gen_dir.join("text-cancelled-draft.gcode").exists());
    assert!(!gen_dir.join("text-cancelled-draft.png").exists());
    assert!(
        service
            .load_record_payload(
                laser_runtime::RecordKind::Workflow,
                "wf-cancelled-with-send-result"
            )
            .is_some(),
        "含 send_result 的取消记录绝不能被清理"
    );
    assert!(gen_dir.join("text-sent-cancelled.gcode").exists());
}

#[test]
fn draft_rollback_race_with_replace_and_second_confirm_send_stays_safe() {
    // 确定性验证：confirm_send 失败进入回滚守卫期间（_launch_guard 仍持有）：
    // - 并发 replace_draft_id 必须被 409 device_busy 拦住，绝不趁回滚窗口偷换；
    // - 并发第二次 confirm_send 必须被 409 device_busy 拦住；
    // - 一旦第一次 confirm_send 完成回滚并释放 _launch_guard，后续再次 confirm_send 或 replace_draft_id 均正常恢复可用。
    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let (entered_tx, entered_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let entered_tx = Arc::new(Mutex::new(Some(entered_tx)));
    let release_rx = Arc::new(Mutex::new(release_rx));
    let fail_first = Arc::new(AtomicBool::new(true));
    let fail_flag = fail_first.clone();
    let factory: TransportFactory = Arc::new(move |spec| {
        if fail_flag.swap(false, Ordering::SeqCst) {
            if let Some(tx) = entered_tx.lock().unwrap().take() {
                let _ = tx.send(());
            }
            let _ = release_rx.lock().unwrap().recv();
            return Err("first attempt unreachable".into());
        }
        fake_transport_factory(200_000)(spec)
    });
    let db = Arc::new(Mutex::new(
        laser_runtime::RuntimeDb::open(temp.path().join("moss.db")).unwrap(),
    ));
    let service = Arc::new(
        ApiService::new(
            test_loopback_settings(),
            laser_contracts::builtin_material_library(),
        )
        .with_runtime_db(db)
        .with_generated_root(gen_dir.clone())
        .with_preview_roots(vec![gen_dir.clone()])
        .with_transport_factory(factory),
    );

    let (_, draft) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "回滚并发",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true
        }),
    );
    let wf_id = draft["result"]["workflow_id"].as_str().unwrap().to_owned();

    // 线程 1 发起首次 confirm_send，会在 transport_factory 阻塞并随后返回失败触发 RAII 回滚
    let svc1 = service.clone();
    let id1 = wf_id.clone();
    let t1 = std::thread::spawn(move || {
        post_status(
            &svc1,
            "/api/workflow",
            &serde_json::json!({
                "action": "confirm_send",
                "workflow_id": id1,
                "confirmed": true,
                "connection_mode": "network",
                "network_host": "127.0.0.1"
            }),
        )
    });
    entered_rx.recv().unwrap();

    // 1. 仍在首次开刻/回滚窗口内：并发 replace_draft_id 必遭 409 device_busy 拒绝
    let (rep_busy_st, rep_busy) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "并发替换",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true,
            "replace_draft_id": wf_id
        }),
    );
    assert_eq!(rep_busy_st, 409, "{rep_busy}");
    assert_eq!(rep_busy["detail"]["error_code"], "device_busy");

    // 2. 仍在首次开刻/回滚窗口内：并发第二次 confirm_send 必遭 409 device_busy 拒绝
    let (cs_busy_st, cs_busy) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf_id,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1"
        }),
    );
    assert_eq!(cs_busy_st, 409, "{cs_busy}");
    assert_eq!(cs_busy["detail"]["error_code"], "device_busy");

    // 放行线程 1：失败并触发 RAII 回滚，完成后草稿恢复为 draft=true 且无 promoted_at
    release_tx.send(()).unwrap();
    let (first_st, _) = t1.join().unwrap();
    assert_ne!(first_st, 200);
    let (_, after_rollback) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "status", "workflow_id": wf_id}),
    );
    assert_eq!(after_rollback["result"]["draft"], true);
    assert!(after_rollback["result"].get("promoted_at").is_none());

    // 3. 回滚完成后再次 confirm_send 成功转正并完成加工
    let (second_st, second_resp) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({
            "action": "confirm_send",
            "workflow_id": wf_id,
            "confirmed": true,
            "connection_mode": "network",
            "network_host": "127.0.0.1"
        }),
    );
    assert_eq!(second_st, 200, "{second_resp}");
    assert_eq!(second_resp["result"]["draft"], false);
    let done = wait_for_status(&service, &wf_id, "completed");
    assert_eq!(done["result"]["status"], "completed");
}

#[test]
fn cancel_during_large_db_artifact_scan_sets_cancel_without_waiting_for_scan() {
    use laser_runtime::RuntimeStore as _;

    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("generated");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let db_path = temp.path().join("large_scan.db");
    let db = laser_runtime::RuntimeDb::open(&db_path).unwrap();

    // 构造 5000 条记录的真实磁盘 WAL SQLite 大库
    {
        let pad = "p".repeat(4_800);
        db.with_transaction(|tx_db| -> Result<(), laser_runtime::SchemaError> {
            let st = laser_runtime::SqliteStore::new(tx_db);
            for i in 0..5000u64 {
                let id = format!("wf-bulk-{i:05}");
                let payload = serde_json::json!({
                    "workflow_id": id,
                    "status": "completed",
                    "draft": false,
                    "source_type": "text",
                    "artifacts": {"gcode_file": format!("bulk-{i:05}.gcode"), "pad": pad},
                    "created_at": 100 + i,
                    "updated_at": 100 + i
                });
                st.put(&laser_runtime::StoredRecord {
                    kind: laser_runtime::RecordKind::Workflow,
                    id,
                    status: Some("completed".into()),
                    payload,
                })?;
            }
            Ok(())
        })
        .unwrap();
    }

    let read_db = db.open_readonly().unwrap().map(|r| Arc::new(Mutex::new(r)));
    let write_db = Arc::new(Mutex::new(db));
    let split = Arc::new(laser_runtime::SplitSqliteStore::new(
        write_db.clone(),
        read_db,
    ));

    // 写入一条正在发送的任务与一条已完成的任务
    split
        .put(&laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-active-cancel".into(),
            status: Some("sending".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-active-cancel",
                "status": "sending",
                "draft": false,
                "source_type": "text",
                "created_at": 9000,
                "updated_at": 9000
            }),
        })
        .unwrap();
    split
        .put(&laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: "wf-already-completed".into(),
            status: Some("completed".into()),
            payload: serde_json::json!({
                "workflow_id": "wf-already-completed",
                "status": "completed",
                "draft": false,
                "source_type": "text",
                "created_at": 9001,
                "updated_at": 9001
            }),
        })
        .unwrap();

    let service = Arc::new(
        ApiService::new(
            test_loopback_settings(),
            laser_contracts::builtin_material_library(),
        )
        .with_store(split.clone())
        .with_generated_root(gen_dir.clone())
        .with_preview_roots(vec![gen_dir]),
    );

    // 登记一个真实在途作业句柄，检验 cancel 立刻置位取消令牌并发出 FeedHold (!)
    let grbl = Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new()));
    let cancel_token = laser_device::CancellationToken::default();
    let active_job = Arc::new(crate::jobs::ActiveJob {
        workflow_id: "wf-active-cancel".into(),
        target: "127.0.0.1:23".into(),
        mode: "network",
        cancel: cancel_token.clone(),
        progress: Arc::new(laser_device::JobProgress::default()),
        transport: grbl.clone(),
        started_at: std::time::Instant::now(),
        spec: None,
    });
    service
        .active_jobs
        .lock()
        .unwrap()
        .insert("wf-active-cancel".into(), active_job);

    // 在独立 scan_db 扫描第 100 行时确定性冻结（此时持 scan_db 锁和活游标），直到主线程完成取消才放行
    let (scan_entered_tx, scan_entered_rx) = mpsc::channel::<()>();
    let (scan_release_tx, scan_release_rx) = mpsc::channel::<()>();
    let entered_slot = Arc::new(Mutex::new(Some(scan_entered_tx)));
    let release_slot = Arc::new(Mutex::new(scan_release_rx));
    split.set_scan_row_hook_for_test(Some(Arc::new(move || {
        if let Some(tx) = entered_slot.lock().unwrap().take() {
            let _ = tx.send(());
            let _ = release_slot.lock().unwrap().recv();
        }
    })));

    let scan_store = split.clone();
    let scan_thread = std::thread::spawn(move || {
        scan_store
            .find_referenced_artifact_names(&[
                "draft-old.gcode".to_owned(),
                "draft-old.png".to_owned(),
            ])
            .unwrap()
    });

    // 确定性等到引用扫描已在大库查询中途冻结（持有 scan_db 锁和读事务）
    scan_entered_rx.recv().unwrap();

    // 关键因果证明：在完全不放行扫描线程的前提下，cancel 必须独立完成读库、置取消令牌、发 !、落库并返回 200
    let (cancel_done_tx, cancel_done_rx) = mpsc::channel();
    let svc_cancel = service.clone();
    let cancel_thread = std::thread::spawn(move || {
        let res = post_status(
            &svc_cancel,
            "/api/workflow",
            &serde_json::json!({"action": "cancel", "workflow_id": "wf-active-cancel"}),
        );
        let _ = cancel_done_tx.send(res);
    });
    let (cancel_st, cancel_resp) = cancel_done_rx
        .recv_timeout(std::time::Duration::from_secs(3))
        .expect("引用扫描期间 cancel 绝不能阻塞等待扫描线程释放锁");
    cancel_thread.join().unwrap();
    assert_eq!(cancel_st, 200, "{cancel_resp}");
    assert!(
        cancel_token.is_cancelled(),
        "扫描冻结期间取消标记必须已立即置位"
    );
    assert!(
        grbl.realtime().contains(&b'!'),
        "扫描冻结期间必须已立即发出实时 FeedHold (!)"
    );

    // 同一扫描冻结窗口内：“已完成的不能改成已取消”规则同样照常生效且不阻塞
    let (done_st, done_resp) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "cancel", "workflow_id": "wf-already-completed"}),
    );
    assert_eq!(done_st, 400, "{done_resp}");
    assert_eq!(done_resp["detail"]["error_code"], "workflow_completed");

    // 最后放行并回收扫描线程，清理测试钩子
    scan_release_tx.send(()).unwrap();
    let scan_refs = scan_thread.join().unwrap();
    assert!(scan_refs.is_empty());
    split.set_scan_row_hook_for_test(None);
}

#[test]
fn draft_prune_is_throttled_to_ten_minutes_unless_new_draft_exceeds_quota() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _db, _uploads, gen_dir) = sqlite_test_service(&temp);

    // 1. 首次 recent 消费掉本周期（10 分钟）清理窗口
    let (st, _) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "recent"}),
    );
    assert_eq!(st, 200);

    // 在 10 分钟窗口内再注入一条过期草稿：普通 recent 与单条 replace 不会反复触发过期扫描
    let now = unix_seconds();
    let old_ts = now.saturating_sub(48 * 3600);
    service
        .with_effective_store(|store| {
            store.put(&laser_runtime::StoredRecord {
                kind: laser_runtime::RecordKind::Workflow,
                id: "wf-throttled-old".into(),
                status: Some("preview_ready".into()),
                payload: serde_json::json!({
                    "workflow_id": "wf-throttled-old",
                    "status": "preview_ready",
                    "draft": true,
                    "source_type": "text",
                    "created_at": old_ts,
                    "updated_at": old_ts
                }),
            })
        })
        .unwrap();

    let (st2, _) = post_status(
        &service,
        "/api/workflow",
        &serde_json::json!({"action": "recent"}),
    );
    assert_eq!(st2, 200);
    assert!(
        service
            .load_record_payload(laser_runtime::RecordKind::Workflow, "wf-throttled-old")
            .is_some(),
        "10 分钟限频窗口内再次 recent 不应反复触发清理"
    );

    // 2. 新建草稿使草稿总数超过 MAX_RETAINED_DRAFTS (30) 时，即使在 10 分钟窗口内也立即触发清理
    service.with_effective_store(|store| {
        for idx in 1..=laser_runtime::store::MAX_RETAINED_DRAFTS {
            let fname = format!("text-quota-{idx}.gcode");
            std::fs::write(gen_dir.join(&fname), "G21\nM5\n").unwrap();
            store
                .put(&laser_runtime::StoredRecord {
                    kind: laser_runtime::RecordKind::Workflow,
                    id: format!("wf-quota-{idx:02}"),
                    status: Some("preview_ready".into()),
                    payload: serde_json::json!({
                        "workflow_id": format!("wf-quota-{idx:02}"),
                        "status": "preview_ready",
                        "draft": true,
                        "source_type": "text",
                        "artifacts": {"gcode_file": fname},
                        "created_at": now + idx as u64,
                        "updated_at": now + idx as u64
                    }),
                })
                .unwrap();
        }
    });

    // 再新建 1 条草稿（无 replace_draft_id），总数 > 30 → 立刻触发清理，过期草稿与超额最旧草稿均被清掉
    let (st_new, created) = post_status(
        &service,
        "/api/text-task/generate",
        &serde_json::json!({
            "text": "超限触发",
            "material": "椴木",
            "thickness_mm": 3.0,
            "draft": true
        }),
    );
    assert_eq!(st_new, 200, "{created}");
    assert!(
        service
            .load_record_payload(laser_runtime::RecordKind::Workflow, "wf-throttled-old")
            .is_none(),
        "超额新建草稿时应立即触发清理并回收过期草稿"
    );
    let remaining = service
        .with_effective_store(|store| store.count_prunable_drafts())
        .unwrap();
    assert!(
        remaining <= laser_runtime::store::MAX_RETAINED_DRAFTS,
        "超额清理后剩余草稿应不超过上限 30: remaining={remaining}"
    );
}
