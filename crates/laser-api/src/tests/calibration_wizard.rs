//! r40（2026-11-16）：首次标定向导的测试图案、随材料保存的填充 / 切割设置与工时自校准。
use super::*;
use crate::time_calibration::{
    JobTiming, MAX_SAMPLES, MAX_TARGETS, SETTINGS_KEY, apply_to_estimate, factor_from,
    record_job_timing, record_ratio, sample_ratio,
};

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

fn get(service: &ApiService, path: &str) -> serde_json::Value {
    parse_json_response(
        &service.handle_http(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes()),
    )
}

fn wizard_service(temp: &tempfile::TempDir) -> ApiService {
    let gen_dir = temp.path().join("gen");
    let runtime = temp.path().join("runtime");
    std::fs::create_dir_all(&gen_dir).unwrap();
    std::fs::create_dir_all(&runtime).unwrap();
    let mut settings = test_loopback_settings();
    settings.material_params_file = Some(temp.path().join("materials.json").display().to_string());
    ApiService::new(settings, laser_contracts::builtin_material_library())
        .with_runtime_path(runtime)
        .with_generated_root(gen_dir.clone())
        .with_preview_roots(vec![gen_dir])
}

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/fonts/geometry.ttf"
);

fn text_body(extra: serde_json::Value) -> serde_json::Value {
    let mut body = serde_json::json!({"text": "AB", "font_path": FONT, "material": "椴木",
        "thickness_mm": 3, "font_size_mm": 10, "text_fill": "fill"});
    body.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    body
}

const RASTER_REC: &str = "/api/ui/material-recommendation?material=%E6%A4%B4%E6%9C%A8&thickness_mm=3&laser_mode=engrave&engraving_mode=raster";
const CUT_REC: &str =
    "/api/ui/material-recommendation?material=%E6%A4%B4%E6%9C%A8&thickness_mm=3&laser_mode=cut";

#[test]
fn layer_options_are_saved_with_the_material_entry_validated_and_kept_on_param_edits() {
    let temp = tempfile::tempdir().unwrap();
    let service = wizard_service(&temp);
    // 旧条目没有图层设置：推荐里不带这两个键
    let before = get(&service, RASTER_REC);
    assert!(before["result"].get("fill_options").is_none(), "{before}");

    let saved = post_json(
        &service,
        "/api/material-lab/manage",
        &serde_json::json!({"action": "save_layer_options", "material": "椴木", "thickness_mm": 3,
            "laser_mode": "engrave", "engraving_mode": "raster",
            "fill_options": {"angle_deg": 45, "overscan_mm": 3, "bidirectional": false, "cross_hatch": null}}),
    );
    assert_eq!(saved["success"], true, "{saved}");
    assert_eq!(saved["result"]["thickness_key"], "3");
    assert_eq!(
        saved["result"]["fill_options"],
        serde_json::json!({"angle_deg": 45, "overscan_mm": 3, "bidirectional": false})
    );
    let rec = get(&service, RASTER_REC);
    assert_eq!(rec["result"]["fill_options"]["angle_deg"], 45, "{rec}");
    // 材料库文件里存在参数格的 extra 里（旧格式兼容，无需迁移）
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(temp.path().join("materials.json")).unwrap())
            .unwrap();
    assert_eq!(
        file["materials"]["椴木"]["thicknesses"]["3"]["engrave"]["raster"]["fill_options"]["overscan_mm"],
        3
    );

    // 改功率速度（不带 fill_options）不会丢掉图层设置；显式 null 才清除
    let edited = post_json(
        &service,
        "/api/material-lab/manage",
        &serde_json::json!({"action": "save", "material": "椴木", "thickness_mm": 3,
            "laser_mode": "engrave", "engraving_mode": "raster", "laser_max_power": 333, "feed_rate": 1600}),
    );
    assert_eq!(edited["success"], true, "{edited}");
    let rec = get(&service, RASTER_REC);
    assert_eq!(rec["result"]["laser_max_power"], 333);
    assert_eq!(rec["result"]["fill_options"]["angle_deg"], 45, "{rec}");

    // 机器级设置、错放的切割设置、超范围的值都拒绝
    for (body, why) in [
        (
            serde_json::json!({"fill_options": {"scan_offset_mm": 0.1}}),
            "scan offset is per machine",
        ),
        (
            serde_json::json!({"fill_options": {"acceleration_mm_s2": 800}}),
            "acceleration is per machine",
        ),
        (
            serde_json::json!({"fill_options": {"overscan_mm": 50}}),
            "overscan range",
        ),
        (
            serde_json::json!({"cut_options": {"kerf_mm": 0.1}}),
            "cut options on an engrave entry",
        ),
        (serde_json::json!({"fill_options": "fast"}), "not an object"),
    ] {
        let mut request = serde_json::json!({"action": "save_layer_options", "material": "椴木",
            "thickness_mm": 3, "laser_mode": "engrave", "engraving_mode": "raster"});
        request
            .as_object_mut()
            .unwrap()
            .extend(body.as_object().unwrap().clone());
        let (status, response) = post_status(&service, "/api/material-lab/manage", &request);
        assert_eq!(status, 400, "{why}: {response}");
    }

    // 切割条目：merge=true 只并入给出的键
    for patch in [
        serde_json::json!({"kerf_mm": 0.1}),
        serde_json::json!({"tab_count": 2}),
    ] {
        let response = post_json(
            &service,
            "/api/material-lab/manage",
            &serde_json::json!({"action": "save_layer_options", "material": "basswood", "thickness_mm": 3,
                "laser_mode": "cut", "cut_options": patch, "merge": true}),
        );
        assert_eq!(response["success"], true, "{response}");
    }
    let cut = get(&service, CUT_REC);
    assert_eq!(
        cut["result"]["cut_options"],
        serde_json::json!({"kerf_mm": 0.1, "tab_count": 2}),
        "{cut}"
    );

    // 条目不存在时提示先保存参数
    let (status, missing) = post_status(
        &service,
        "/api/material-lab/manage",
        &serde_json::json!({"action": "save_layer_options", "material": "椴木", "thickness_mm": 99,
            "laser_mode": "cut", "cut_options": {"kerf_mm": 0.1}}),
    );
    assert_eq!(status, 400);
    assert_eq!(
        missing["detail"]["error_code"], "material_entry_missing",
        "{missing}"
    );

    // 导入的库同样校验图层设置
    let (status, _) = post_status(
        &service,
        "/api/material-lab/manage",
        &serde_json::json!({"action": "import", "import_mode": "merge", "library_json": {
            "version": 1, "materials": {"新板": {"thicknesses": {"2": {"engrave": {"raster": {
                "laser_max_power": 300, "feed_rate": 1500, "travel_rate": 3000, "threshold": -1,
                "passes": 1, "pixel_size_mm": 0.1, "laser_min_power": 0,
                "fill_options": {"scan_offset_table": [[1000, 0.1]]}}}}}}}}}),
    );
    assert_eq!(status, 400);
}

#[test]
fn generation_falls_back_to_material_layer_defaults_and_echoes_the_source() {
    let temp = tempfile::tempdir().unwrap();
    let service = wizard_service(&temp);
    for (mode, extra) in [
        (
            serde_json::json!({"laser_mode": "engrave", "engraving_mode": "raster"}),
            serde_json::json!({"fill_options": {"angle_deg": 90, "overscan_mm": 0, "bidirectional": false}}),
        ),
        (
            serde_json::json!({"laser_mode": "cut"}),
            serde_json::json!({"cut_options": {"kerf_mm": 0.1, "tab_count": 2}}),
        ),
    ] {
        let mut body = serde_json::json!({"action": "save_layer_options", "material": "椴木", "thickness_mm": 3});
        let map = body.as_object_mut().unwrap();
        map.extend(mode.as_object().unwrap().clone());
        map.extend(extra.as_object().unwrap().clone());
        let saved = post_json(&service, "/api/material-lab/manage", &body);
        assert_eq!(saved["success"], true, "{saved}");
    }

    // 请求没带 fill_options：全部取材料库
    let plain = post_json(
        &service,
        "/api/text-task/generate",
        &text_body(serde_json::json!({})),
    );
    assert_eq!(plain["success"], true, "{plain}");
    let fill = &plain["result"]["artifacts"]["fill_options"];
    assert_eq!(fill["angle_deg"], 90.0, "{fill}");
    assert_eq!(fill["overscan_mm"], 0.0);
    assert_eq!(fill["overscan_auto"], false);
    assert_eq!(fill["bidirectional"], false);
    assert_eq!(
        fill["from_material"],
        serde_json::json!(["angle_deg", "bidirectional", "overscan_mm"])
    );

    // 请求写了的键优先，其余仍取材料库
    let mixed = post_json(
        &service,
        "/api/text-task/generate",
        &text_body(serde_json::json!({"fill_options": {"angle_deg": 0, "overscan_mm": "auto"}})),
    );
    let fill = &mixed["result"]["artifacts"]["fill_options"];
    assert_eq!(fill["angle_deg"], 0.0, "{fill}");
    assert_eq!(fill["overscan_auto"], true);
    assert_eq!(fill["bidirectional"], false);
    assert_eq!(fill["from_material"], serde_json::json!(["bidirectional"]));

    // 外框切割：切缝与桥位取材料库；请求改用桥位间距时材料库的桥位个数不再拼进来
    let cut_body = |extra: serde_json::Value| {
        text_body(
            serde_json::json!({"laser_mode": "cut", "engraving_mode": "cut", "text_fill": null}),
        )
        .as_object()
        .cloned()
        .map(|mut map| {
            map.remove("text_fill");
            map.extend(extra.as_object().unwrap().clone());
            serde_json::Value::Object(map)
        })
        .unwrap()
    };
    let cut = post_json(
        &service,
        "/api/text-task/generate",
        &cut_body(serde_json::json!({})),
    );
    assert_eq!(cut["success"], true, "{cut}");
    let options = &cut["result"]["artifacts"]["cut_options"];
    assert_eq!(options["kerf_mm"], 0.1, "{options}");
    assert_eq!(options["tab_mode"], "count");
    assert_eq!(options["tab_count"], 2);
    assert_eq!(
        options["from_material"],
        serde_json::json!(["kerf_mm", "tab_count"])
    );
    let spaced = post_json(
        &service,
        "/api/text-task/generate",
        &cut_body(serde_json::json!({"cut_options": {"tab_spacing_mm": 20}})),
    );
    assert_eq!(spaced["success"], true, "{spaced}");
    let options = &spaced["result"]["artifacts"]["cut_options"];
    assert_eq!(options["tab_mode"], "spacing", "{options}");
    assert_eq!(options["kerf_mm"], 0.1);
    assert_eq!(options["from_material"], serde_json::json!(["kerf_mm"]));

    // 描边雕刻不会拿到切割条目的设置
    let outline = post_json(
        &service,
        "/api/text-task/generate",
        &text_body(serde_json::json!({"text_fill": "outline"})),
    );
    assert_eq!(outline["success"], true, "{outline}");
    assert!(outline["result"]["artifacts"]["cut_options"].is_null());
}

#[test]
fn wizard_patterns_are_generated_as_sendable_calibration_records_but_not_selectable() {
    let temp = tempfile::tempdir().unwrap();
    let service = wizard_service(&temp);
    let gcode_of = |record: &serde_json::Value| {
        std::fs::read_to_string(
            temp.path()
                .join("gen")
                .join(record["gcode_file"].as_str().unwrap()),
        )
        .unwrap()
    };

    let scan = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "test_type": "scan_offset",
            "speeds": [1000, 2000, 3000]}),
    );
    assert_eq!(scan["success"], true, "{scan}");
    let record = &scan["result"];
    assert_eq!(record["test_type"], "scan_offset");
    assert_eq!(record["wizard_pattern"], true);
    assert_eq!(record["next_actions"], serde_json::json!(["send"]));
    let cells = record["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 3);
    assert_eq!(cells[2]["speed"], 3000);
    assert_eq!(cells[0]["scan_offset_mm"], 0.0);
    // 速度越快自动过扫描越长
    assert!(cells[2]["overscan_mm"].as_f64() > cells[0]["overscan_mm"].as_f64());
    let gcode = gcode_of(record);
    use sha2::Digest;
    assert_eq!(
        record["gcode_sha256"],
        hex::encode(sha2::Sha256::digest(gcode.as_bytes()))
    );
    assert!(gcode.contains("F3000"));
    // 这种测试不能按格写回材料库
    let (status, rejected) = post_status(
        &service,
        "/api/material-lab/select-cell",
        &serde_json::json!({"calibration_id": record["calibration_id"], "cell_number": 1}),
    );
    assert_eq!(status, 400);
    assert_eq!(rejected["detail"]["error_code"], "pattern_not_selectable");

    // 过扫描检查：左块不过扫描、右块按当前设置（请求的固定 2.5 mm）
    let over = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "test_type": "overscan",
            "fill_options": {"overscan_mm": 2.5, "scan_offset_mm": 0.05}}),
    );
    assert_eq!(over["success"], true, "{over}");
    let cells = over["result"]["cells"].as_array().unwrap();
    assert_eq!(cells[0]["overscan_mm"], 0.0);
    assert_eq!(cells[1]["overscan_mm"], 2.5);
    assert_eq!(cells[1]["scan_offset_mm"], 0.05);
    assert_eq!(over["result"]["pattern"]["overscan_auto"], false);

    // 切缝：按材料库切割参数切一个 20 mm 方块，不做补偿
    let kerf = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "test_type": "kerf"}),
    );
    assert_eq!(kerf["success"], true, "{kerf}");
    let record = &kerf["result"];
    assert_eq!(record["laser_mode"], "cut");
    assert_eq!(record["square_mm"], 20.0);
    assert!(gcode_of(record).contains("G1 X20.000 Y20.000"));
    let (status, _) = post_status(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 99, "test_type": "kerf"}),
    );
    assert_eq!(status, 400, "no cut entry for that thickness");
    let (status, _) = post_status(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "test_type": "scan_offset",
            "speeds": [0]}),
    );
    assert_eq!(status, 400);
}

/// 所选厚度没有光栅参数时，测试图案的参数回退到最近厚度 / “表面通用”条目；记录标明取自哪一条，
/// 向导按它写回（2026-11-17 审查修复，技术书 r43），写到所选厚度会因条目不存在而失败。
#[test]
fn wizard_pattern_records_the_library_entry_its_params_came_from() {
    let temp = tempfile::tempdir().unwrap();
    let service = wizard_service(&temp);
    let overscan = |thickness: f64| {
        post_json(
            &service,
            "/api/material-lab/preview",
            &serde_json::json!({"material": "椴木", "thickness_mm": thickness, "test_type": "overscan"}),
        )
    };
    let exact = overscan(3.0);
    assert_eq!(exact["result"]["surface_entry"], false, "{exact}");
    assert_eq!(exact["result"]["matched_thickness_mm"], 3.0, "{exact}");

    let nearest = overscan(7.25);
    assert_eq!(nearest["success"], true, "{nearest}");
    assert_eq!(nearest["result"]["surface_entry"], false, "{nearest}");
    let matched = nearest["result"]["matched_thickness_mm"].as_f64().unwrap();
    assert!((matched - 7.25).abs() > 1e-9, "{nearest}");
    let save = |target: serde_json::Value| {
        let mut body = serde_json::json!({"action": "save_layer_options", "material": "椴木",
            "laser_mode": "engrave", "engraving_mode": "raster", "merge": true,
            "fill_options": {"overscan_mm": 3}});
        body.as_object_mut()
            .unwrap()
            .extend(target.as_object().unwrap().clone());
        post_status(&service, "/api/material-lab/manage", &body)
    };
    let (status, missing) = save(serde_json::json!({"thickness_mm": 7.25}));
    assert_eq!(status, 400);
    assert_eq!(missing["detail"]["error_code"], "material_entry_missing");
    let (status, saved) = save(serde_json::json!({"thickness_mm": matched}));
    assert_eq!(status, 200, "{saved}");

    // 有“表面通用”光栅条目时，没有该厚度光栅参数的请求回退到它
    let surface = post_json(
        &service,
        "/api/material-lab/manage",
        &serde_json::json!({"action": "save", "material": "椴木", "surface": true,
            "laser_mode": "engrave", "engraving_mode": "raster", "laser_max_power": 300,
            "feed_rate": 1500, "passes": 1, "pixel_size_mm": 0.1}),
    );
    assert_eq!(surface["success"], true, "{surface}");
    let from_surface = overscan(7.25);
    assert_eq!(
        from_surface["result"]["surface_entry"], true,
        "{from_surface}"
    );
    let (status, saved) = save(serde_json::json!({"surface": true}));
    assert_eq!(status, 200, "{saved}");
}

#[test]
fn time_calibration_math_and_exclusion_rules() {
    let ok = JobTiming {
        status: "completed",
        resumed: false,
        sd_offline: false,
        dry_run: false,
        actual_seconds: 120.0,
        estimated_seconds: Some(100.0),
    };
    assert!((sample_ratio(&ok).unwrap() - 1.2).abs() < 1e-12);
    for (timing, reason) in [
        (
            JobTiming {
                status: "cancelled",
                ..ok.clone()
            },
            "not_completed",
        ),
        (
            JobTiming {
                status: "failed",
                ..ok.clone()
            },
            "not_completed",
        ),
        (
            JobTiming {
                resumed: true,
                ..ok.clone()
            },
            "resumed",
        ),
        (
            JobTiming {
                sd_offline: true,
                ..ok.clone()
            },
            "sd_offline",
        ),
        (
            JobTiming {
                dry_run: true,
                ..ok.clone()
            },
            "dry_run",
        ),
        (
            JobTiming {
                actual_seconds: 19.9,
                ..ok.clone()
            },
            "too_short",
        ),
        (
            JobTiming {
                estimated_seconds: None,
                ..ok.clone()
            },
            "no_estimate",
        ),
        (
            JobTiming {
                actual_seconds: 1000.0,
                ..ok.clone()
            },
            "outlier",
        ),
    ] {
        assert_eq!(sample_ratio(&timing), Err(reason));
    }

    // 中位数、样本不足、限幅
    assert_eq!(factor_from(&[1.2]), None);
    assert!((factor_from(&[1.1, 1.3]).unwrap() - 1.2).abs() < 1e-12);
    assert_eq!(
        factor_from(&[1.0, 4.0, 1.2]),
        Some(1.2),
        "median ignores one outlier"
    );
    assert_eq!(factor_from(&[0.3, 0.3, 0.3]), Some(0.5));
    assert_eq!(factor_from(&[4.0, 4.5]), Some(3.0));

    // 只留最近 N 次；目标数有上限，去掉最久没更新的
    let mut settings = serde_json::Map::new();
    for i in 0..(MAX_SAMPLES + 3) {
        record_ratio(&mut settings, "m1", 1.0 + i as f64 / 100.0, 100 + i as u64);
    }
    let ratios = settings[SETTINGS_KEY]["m1"]["ratios"].as_array().unwrap();
    assert_eq!(ratios.len(), MAX_SAMPLES);
    assert_eq!(ratios[0], 1.03);
    for t in 0..MAX_TARGETS {
        record_ratio(&mut settings, &format!("t{t}"), 1.0, 1000 + t as u64);
    }
    let store = settings[SETTINGS_KEY].as_object().unwrap();
    assert_eq!(store.len(), MAX_TARGETS);
    assert!(!store.contains_key("m1"), "oldest target dropped");

    // 套用校准保留原始值，重复套用不叠乘
    let mut estimate = serde_json::json!({"estimated_seconds": 100.0, "estimated_minutes": 1.67,
        "laser_seconds": 60.0, "model": "acceleration"});
    apply_to_estimate(&mut estimate, 1.2, 4);
    apply_to_estimate(&mut estimate, 1.2, 4);
    assert_eq!(estimate["raw_estimated_seconds"], 100.0);
    assert_eq!(estimate["estimated_seconds"], 120.0);
    assert_eq!(estimate["estimated_minutes"], 2.0);
    assert_eq!(estimate["laser_seconds"], 60.0);
    assert_eq!(
        estimate["calibration"],
        serde_json::json!({"factor": 1.2, "samples": 4, "source": "recent_jobs"})
    );

    // 局域网只读：清除校准算写操作
    assert!(is_reference_data_write(
        "POST",
        "/api/time-calibration",
        b"{\"action\":\"reset\"}"
    ));
    assert!(!is_reference_data_write(
        "GET",
        "/api/time-calibration",
        b""
    ));
}

#[test]
fn time_calibration_is_persisted_per_machine_and_applied_to_new_previews() {
    let temp = tempfile::tempdir().unwrap();
    let service = wizard_service(&temp);
    let runtime = temp.path().join("runtime");
    let raw = post_json(
        &service,
        "/api/text-task/generate",
        &text_body(serde_json::json!({})),
    );
    let estimate = &raw["result"]["artifacts"]["time_estimate"];
    assert!(estimate.get("calibration").is_none(), "{estimate}");
    let raw_seconds = estimate["estimated_seconds"].as_f64().unwrap();

    // 不计的作业不写任何东西
    let skipped = record_job_timing(
        Some(&runtime),
        "laser.local:23",
        &JobTiming {
            status: "completed",
            resumed: true,
            sd_offline: false,
            dry_run: false,
            actual_seconds: 300.0,
            estimated_seconds: Some(200.0),
        },
    );
    assert_eq!(
        skipped,
        serde_json::json!({"recorded": false, "reason": "resumed"})
    );
    assert!(!read_runtime_settings(Some(&runtime)).contains_key(SETTINGS_KEY));

    // 一次样本还不够；两次后开始校准
    for (actual, expected_samples) in [(300.0, 1), (260.0, 2)] {
        let note = record_job_timing(
            Some(&runtime),
            "laser.local:23",
            &JobTiming {
                status: "completed",
                resumed: false,
                sd_offline: false,
                dry_run: false,
                actual_seconds: actual,
                estimated_seconds: Some(200.0),
            },
        );
        assert_eq!(note["recorded"], true, "{note}");
        assert_eq!(note["samples"], expected_samples);
    }
    let status = get(&service, "/api/time-calibration");
    assert_eq!(status["result"]["targets"][0]["target"], "laser.local:23");
    assert_eq!(status["result"]["targets"][0]["factor"], 1.4, "{status}");
    assert_eq!(status["result"]["targets"][0]["active"], true);

    // 指定这台机器的连接时套用它的系数；没给连接时用最近校准过的那台
    for extra in [
        serde_json::json!({"connection_mode": "network", "network_host": "laser.local", "network_telnet_port": 23}),
        serde_json::json!({}),
    ] {
        let calibrated = post_json(&service, "/api/text-task/generate", &text_body(extra));
        let estimate = &calibrated["result"]["artifacts"]["time_estimate"];
        assert_eq!(estimate["raw_estimated_seconds"], raw_seconds, "{estimate}");
        assert_eq!(estimate["calibration"]["factor"], 1.4);
        assert_eq!(estimate["calibration"]["samples"], 2);
        let seconds = estimate["estimated_seconds"].as_f64().unwrap();
        assert!((seconds - (raw_seconds * 1.4 * 10.0).round() / 10.0).abs() < 1e-9);
    }
    // 别的机器没有样本：不借用这台的系数
    let other = post_json(
        &service,
        "/api/text-task/generate",
        &text_body(
            serde_json::json!({"connection_mode": "network", "network_host": "other.local"}),
        ),
    );
    assert!(
        other["result"]["artifacts"]["time_estimate"]
            .get("calibration")
            .is_none()
    );
    // 标定矩阵预览同样套用
    let matrix = post_json(
        &service,
        "/api/material-lab/preview",
        &serde_json::json!({"material": "椴木", "thickness_mm": 3, "rows": 2, "columns": 2}),
    );
    assert_eq!(
        matrix["result"]["time_estimate"]["calibration"]["factor"],
        1.4
    );

    // 清除后不再校准
    let (code, reset) = post_status(
        &service,
        "/api/time-calibration",
        &serde_json::json!({"action": "reset", "target": "laser.local:23"}),
    );
    assert_eq!(code, 200, "{reset}");
    assert_eq!(reset["result"]["targets"], serde_json::json!([]));
    let after = post_json(
        &service,
        "/api/text-task/generate",
        &text_body(serde_json::json!({})),
    );
    assert!(
        after["result"]["artifacts"]["time_estimate"]
            .get("calibration")
            .is_none()
    );
    let (code, _) = post_status(
        &service,
        "/api/time-calibration",
        &serde_json::json!({"action": "wipe"}),
    );
    assert_eq!(code, 400);
}

#[test]
fn time_calibration_follows_registered_machine_across_ip_change_and_resets_cleanly() {
    let temp = tempfile::tempdir().unwrap();
    let service = wizard_service(&temp);
    let runtime = temp.path().join("runtime");

    let raw = post_json(
        &service,
        "/api/text-task/generate",
        &text_body(serde_json::json!({})),
    );
    let raw_seconds = raw["result"]["artifacts"]["time_estimate"]["estimated_seconds"]
        .as_f64()
        .unwrap();

    // 同一台机器先后用两个网络 IP 与一个串口登记进名册
    let identity = laser_device::DeviceIdentity {
        firmware: Some("FluidNC".into()),
        version: Some("v4.1.1".into()),
        machine_name: Some("Bench-Cal-Route".into()),
    };
    let old_net = laser_device::ConnectionSpec::Tcp {
        host: "10.0.0.10".into(),
        port: 23,
    };
    let new_net = laser_device::ConnectionSpec::Tcp {
        host: "10.0.0.20".into(),
        port: 23,
    };
    let usb = laser_device::ConnectionSpec::Serial {
        port: "COM6".into(),
        baud_rate: 115_200,
    };
    let m1 = service
        .register_machine_on_handshake(&old_net, &identity)
        .unwrap();
    let m2 = service
        .register_machine_on_handshake(&new_net, &identity)
        .unwrap();
    let m3 = service
        .register_machine_on_handshake(&usb, &identity)
        .unwrap();
    assert_eq!(m1.id, m2.id);
    assert_eq!(m1.id, m3.id);

    // 在旧 IP 完成 2 次作业
    for actual in [300.0, 260.0] {
        let note = record_job_timing(
            Some(&runtime),
            "10.0.0.10:23",
            &JobTiming {
                status: "completed",
                resumed: false,
                sd_offline: false,
                dry_run: false,
                actual_seconds: actual,
                estimated_seconds: Some(200.0),
            },
        );
        assert_eq!(note["recorded"], true, "{note}");
    }

    // 预览针对新 IP（从未在旧键上记过样本）时，按同一台机器 network 套用 1.4 系数
    let new_ip_preview = post_json(
        &service,
        "/api/text-task/generate",
        &text_body(serde_json::json!({
            "connection_mode": "network",
            "network_host": "10.0.0.20",
            "network_telnet_port": 23
        })),
    );
    let est = &new_ip_preview["result"]["artifacts"]["time_estimate"];
    assert_eq!(est["raw_estimated_seconds"], raw_seconds, "{est}");
    assert_eq!(est["calibration"]["factor"], 1.4, "{est}");
    assert_eq!(est["calibration"]["samples"], 2, "{est}");

    // 预览针对同一台机器的串口（serial 尚无样本）时不套用 network 校准
    let serial_preview = post_json(
        &service,
        "/api/text-task/generate",
        &text_body(serde_json::json!({
            "connection_mode": "serial",
            "port": "COM6",
            "baudrate": 115200
        })),
    );
    assert!(
        serial_preview["result"]["artifacts"]["time_estimate"]
            .get("calibration")
            .is_none(),
        "{serial_preview}"
    );

    // GET /api/time-calibration 保留旧字段、附带 machine 并投影到名下所有同连接方式地址
    let status = get(&service, "/api/time-calibration");
    let targets = status["result"]["targets"].as_array().unwrap();
    for expected_addr in ["10.0.0.10:23", "10.0.0.20:23"] {
        let item = targets
            .iter()
            .find(|t| t["target"] == expected_addr)
            .unwrap_or_else(|| panic!("应投影 {expected_addr}: {status}"));
        assert_eq!(item["factor"], 1.4);
        assert_eq!(item["machine"]["id"], m1.id);
        assert_eq!(item["machine"]["display_name"], "Bench-Cal-Route");
    }

    // 按新 IP 重置也能清掉该机器 network 校准
    let (code, _) = post_status(
        &service,
        "/api/time-calibration",
        &serde_json::json!({"action": "reset", "target": "10.0.0.20:23"}),
    );
    assert_eq!(code, 200);
    let after_reset = post_json(
        &service,
        "/api/text-task/generate",
        &text_body(serde_json::json!({
            "connection_mode": "network",
            "network_host": "10.0.0.20",
            "network_telnet_port": 23
        })),
    );
    assert!(
        after_reset["result"]["artifacts"]["time_estimate"]
            .get("calibration")
            .is_none(),
        "{after_reset}"
    );
}

#[test]
fn sqlite_only_mode_persists_layer_options_and_title_edits() {
    let temp = tempfile::tempdir().unwrap();
    let gen_dir = temp.path().join("gen");
    let runtime = temp.path().join("runtime");
    std::fs::create_dir_all(&gen_dir).unwrap();
    std::fs::create_dir_all(&runtime).unwrap();
    let mut settings = test_loopback_settings();
    // 桌面默认不设 LASER_MATERIAL_PARAMS_FILE，纯走 SQLite
    settings.material_params_file = None;
    let db = std::sync::Arc::new(std::sync::Mutex::new(
        laser_runtime::RuntimeDb::open_memory().unwrap(),
    ));
    let service = ApiService::new(settings, laser_contracts::builtin_material_library())
        .with_runtime_path(runtime)
        .with_runtime_db(db)
        .with_generated_root(gen_dir.clone())
        .with_preview_roots(vec![gen_dir]);

    // 1. 纯 SQLite 下 save_layer_options 保存过扫描等 fill_options 后重读必须能读到
    let saved_fill = post_json(
        &service,
        "/api/material-lab/manage",
        &serde_json::json!({
            "action": "save_layer_options",
            "material": "椴木",
            "thickness_mm": 3,
            "laser_mode": "engrave",
            "engraving_mode": "raster",
            "fill_options": {"overscan_mm": 3.5, "angle_deg": 45}
        }),
    );
    assert_eq!(saved_fill["success"], true, "{saved_fill}");
    let rec_fill = get(&service, RASTER_REC);
    assert_eq!(
        rec_fill["result"]["fill_options"]["overscan_mm"], 3.5,
        "SQLite 模式下 fill_options.overscan_mm 不得静默丢写: {rec_fill}"
    );
    assert_eq!(
        rec_fill["result"]["fill_options"]["angle_deg"], 45,
        "{rec_fill}"
    );

    // 2. 纯 SQLite 下向导保存切缝补偿 cut_options 后重读必须能读到
    let saved_cut = post_json(
        &service,
        "/api/material-lab/manage",
        &serde_json::json!({
            "action": "save_layer_options",
            "material": "椴木",
            "thickness_mm": 3,
            "laser_mode": "cut",
            "merge": true,
            "cut_options": {"kerf_mm": 0.15}
        }),
    );
    assert_eq!(saved_cut["success"], true, "{saved_cut}");
    let rec_cut = get(&service, CUT_REC);
    assert_eq!(
        rec_cut["result"]["cut_options"]["kerf_mm"], 0.15,
        "SQLite 模式下 cut_options.kerf_mm 不得静默丢写: {rec_cut}"
    );

    // 3. 仅修改条目标题（功率/速度不变）同样必须写入 SQLite 并能重读
    let cut_power = rec_cut["result"]["laser_max_power"].as_i64().unwrap();
    let cut_feed = rec_cut["result"]["feed_rate"].as_i64().unwrap();
    let cut_passes = rec_cut["result"]["passes"].as_i64().unwrap();
    let saved_title = post_json(
        &service,
        "/api/material-lab/manage",
        &serde_json::json!({
            "action": "save",
            "material": "椴木",
            "thickness_mm": 3,
            "laser_mode": "cut",
            "laser_max_power": cut_power,
            "feed_rate": cut_feed,
            "passes": cut_passes,
            "title": "精切模板"
        }),
    );
    assert_eq!(saved_title["success"], true, "{saved_title}");
    let mat_list = post_json(
        &service,
        "/api/material-lab/manage",
        &serde_json::json!({"action": "export"}),
    );
    assert_eq!(
        mat_list["result"]["library"]["materials"]["椴木"]["thicknesses"]["3"]["cut"]["title"],
        "精切模板",
        "SQLite 模式下仅改 title 不得静默丢写: {mat_list}"
    );
    assert_eq!(
        mat_list["result"]["library"]["materials"]["椴木"]["thicknesses"]["3"]["cut"]["cut_options"]
            ["kerf_mm"],
        0.15,
        "仅改 title 后原有 cut_options 必须保留: {mat_list}"
    );
}

#[test]
fn preview_explicit_connection_mode_with_empty_port_never_borrows_other_channel_machine() {
    let temp = tempfile::tempdir().unwrap();
    let service = wizard_service(&temp);
    let net_spec = laser_device::ConnectionSpec::Tcp {
        host: "10.0.0.10".into(),
        port: 23,
    };
    let identity = laser_device::DeviceIdentity {
        firmware: Some("FluidNC".into()),
        version: Some("v4.1.1".into()),
        machine_name: Some("Wifi-Laser-A".into()),
    };
    let _machine = service
        .register_machine_on_handshake(&net_spec, &identity)
        .expect("register Wi-Fi machine");
    service.set_laser_connected_spec(&net_spec);
    service.remember_verified_connection(&net_spec);

    // 给已连的 Wi-Fi 机写入：1) 机器材料实测值；2) 机器档案（加速度 / 扫描偏移 / 手填行程）；3) 工时自校准样本
    let (st_mat, mat_res) = post_status(
        &service,
        "/api/machines",
        &serde_json::json!({
            "action": "set_material_params",
            "target": "10.0.0.10:23",
            "material": "椴木",
            "thickness_mm": 3,
            "mode": "raster",
            "params": {
                "laser_max_power": 777,
                "feed_rate": 1234,
                "passes": 2
            },
            "source": "test_card"
        }),
    );
    assert_eq!(st_mat, 200, "{mat_res}");

    let (st_prof, prof_res) = service.dispatch_json(
        "POST",
        "/api/settings",
        &serde_json::json!({
            "machine_profile_patch": {
                "target_key": "network:10.0.0.10:23",
                "manual_travel": { "x_travel_mm": 260, "y_travel_mm": 180 },
                "motion": { "acceleration_mm_s2": 350.0 },
                "scan_offset_mm": 0.25
            }
        }),
        laser_contracts::CallerContext::Desktop,
    );
    assert_eq!(st_prof, 200, "{prof_res}");

    crate::update_runtime_settings(service.runtime_path.as_deref(), |s| {
        record_ratio(s, "10.0.0.10:23", 1.6, 1000);
        record_ratio(s, "10.0.0.10:23", 1.6, 1001);
    })
    .unwrap();
    service.invalidate_runtime_settings_cache();

    // 1. 显式切到 connection_mode="serial" 但 port=""：绝不能借用 Wi-Fi 机的材料实测值、工时校准、加速度与扫描偏移
    let serial_empty_req = text_body(serde_json::json!({
        "connection_mode": "serial",
        "port": ""
    }));
    let serial_empty_obj = serial_empty_req.as_object().unwrap();
    assert_eq!(
        service.resolve_target_key_for_request(serial_empty_obj),
        None,
        "显式 serial 且 port 为空时不得回退到已连 Wi-Fi 机 target_key"
    );
    assert_eq!(
        service.machine_target_for_preview(serial_empty_obj),
        None,
        "显式 serial 且 port 为空时不得回退到已连 Wi-Fi 机 machine_target"
    );
    let enriched_serial = service.with_remembered_work_area(serial_empty_obj);
    assert!(
        enriched_serial.get("machine_motion").is_none(),
        "显式 serial 且 port 为空时不得套用 Wi-Fi 机加速度: {enriched_serial:?}"
    );
    assert!(
        enriched_serial.get("fill_options").is_none(),
        "显式 serial 且 port 为空时不得套用 Wi-Fi 机扫描偏移: {enriched_serial:?}"
    );

    let serial_preview = post_json(&service, "/api/text-task/generate", &serial_empty_req);
    assert_eq!(serial_preview["success"], true, "{serial_preview}");
    let serial_art = &serial_preview["result"]["artifacts"];
    assert_ne!(
        serial_art["param_source"]["kind"], "machine",
        "显式 serial 且 port 为空时 param_source 不得是 machine: {serial_art}"
    );
    assert_ne!(
        serial_art["actual_params"]["laser_max_power"], 777.0,
        "显式 serial 且 port 为空时不得套用 Wi-Fi 机材料实测功率: {serial_art}"
    );
    assert!(
        serial_art["time_estimate"].get("calibration").is_none(),
        "显式 serial 且 port 为空时不得套用 Wi-Fi 机工时校准: {serial_art}"
    );

    let serial_rec = get(
        &service,
        &format!("{RASTER_REC}&connection_mode=serial&port="),
    );
    assert_ne!(
        serial_rec["result"]["param_source"]["kind"], "machine",
        "材料推荐在显式 serial 且 port 为空时不得套用 Wi-Fi 机参数: {serial_rec}"
    );
    assert_ne!(serial_rec["result"]["laser_max_power"], 777, "{serial_rec}");

    // 2. 不带 connection_mode（语音 / MCP 老调用方）：仍回退到当前已连 Wi-Fi 机
    let legacy_req = text_body(serde_json::json!({}));
    let legacy_preview = post_json(&service, "/api/text-task/generate", &legacy_req);
    assert_eq!(legacy_preview["success"], true, "{legacy_preview}");
    let legacy_art = &legacy_preview["result"]["artifacts"];
    assert_eq!(
        legacy_art["param_source"]["kind"], "machine",
        "不带 connection_mode 仍应使用已连 Wi-Fi 机实测值: {legacy_art}"
    );
    assert_eq!(legacy_art["actual_params"]["laser_max_power"], 777.0);
    assert_eq!(legacy_art["time_estimate"]["calibration"]["factor"], 1.6);

    // 3. 带同一模式 connection_mode="network" 且 host=""：允许回退到同模式已连 Wi-Fi 机
    let same_mode_req = text_body(serde_json::json!({
        "connection_mode": "network",
        "network_host": ""
    }));
    let same_mode_preview = post_json(&service, "/api/text-task/generate", &same_mode_req);
    assert_eq!(same_mode_preview["success"], true, "{same_mode_preview}");
    assert_eq!(
        same_mode_preview["result"]["artifacts"]["param_source"]["kind"],
        "machine"
    );
    assert_eq!(
        same_mode_preview["result"]["artifacts"]["time_estimate"]["calibration"]["factor"],
        1.6
    );
}

#[test]
fn time_calibration_status_projects_registered_machine_addresses_and_reset_clears_all_same_kind() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = dir.path().join("runtime");
    std::fs::create_dir_all(&runtime).unwrap();
    let service = ApiService::new(
        test_loopback_settings(),
        laser_contracts::builtin_material_library(),
    )
    .with_runtime_path(runtime.clone());

    let identity = laser_device::DeviceIdentity {
        firmware: Some("FluidNC".into()),
        version: Some("v4.1.1".into()),
        machine_name: Some("Bench-Status-Proj".into()),
    };
    let old_net = laser_device::ConnectionSpec::Tcp {
        host: "10.0.1.10".into(),
        port: 23,
    };
    let new_net = laser_device::ConnectionSpec::Tcp {
        host: "10.0.1.20".into(),
        port: 23,
    };
    let usb = laser_device::ConnectionSpec::Serial {
        port: "COM8".into(),
        baud_rate: 115200,
    };
    let m1 = service
        .register_machine_on_handshake(&old_net, &identity)
        .unwrap();
    let m2 = service
        .register_machine_on_handshake(&new_net, &identity)
        .unwrap();
    let m3 = service
        .register_machine_on_handshake(&usb, &identity)
        .unwrap();
    assert_eq!(m1.id, m2.id);
    assert_eq!(m1.id, m3.id);

    // 仅在旧 IP 上完成 2 次正常作业（新 IP 从未出现在旧表 laser_time_calibration）
    for actual in [300.0, 260.0] {
        let note = record_job_timing(
            Some(&runtime),
            "10.0.1.10:23",
            &JobTiming {
                status: "completed",
                resumed: false,
                sd_offline: false,
                dry_run: false,
                actual_seconds: actual,
                estimated_seconds: Some(200.0),
            },
        );
        assert_eq!(note["recorded"], true, "{note}");
    }
    // 另写一台未登记在机器名册里的旧表目标
    for actual in [240.0, 240.0] {
        let note = record_job_timing(
            Some(&runtime),
            "10.0.1.99:23",
            &JobTiming {
                status: "completed",
                resumed: false,
                sd_offline: false,
                dry_run: false,
                actual_seconds: actual,
                estimated_seconds: Some(200.0),
            },
        );
        assert_eq!(note["recorded"], true, "{note}");
    }

    let status = get(&service, "/api/time-calibration");
    let targets = status["result"]["targets"].as_array().unwrap();
    let new_ip_entry = targets
        .iter()
        .find(|item| item["target"] == "10.0.1.20:23")
        .unwrap_or_else(|| panic!("换 IP 后的新地址必须从机器名册投影到状态列表: {status}"));
    assert_eq!(new_ip_entry["factor"], 1.4);
    assert_eq!(new_ip_entry["samples"], 2);
    assert_eq!(new_ip_entry["active"], true);
    assert_eq!(new_ip_entry["machine"]["id"], m1.id);
    assert_eq!(new_ip_entry["machine"]["display_name"], "Bench-Status-Proj");

    assert!(
        targets.iter().any(|item| item["target"] == "10.0.1.10:23"),
        "旧 IP 仍在名下且有效: {status}"
    );
    assert!(
        targets
            .iter()
            .any(|item| item["target"] == "10.0.1.99:23" && item["factor"] == 1.2),
        "未登记的旧表目标必须保留回退展示: {status}"
    );
    assert!(
        !targets.iter().any(|item| item["target"] == "COM8@115200"),
        "同机串口无样本不得借用网络校准: {status}"
    );

    // 按新 IP 重置：必须同时清掉名册 network 校准与名下旧 IP 在旧表里的残留
    let (code, reset_resp) = post_status(
        &service,
        "/api/time-calibration",
        &serde_json::json!({"action": "reset", "target": "10.0.1.20:23"}),
    );
    assert_eq!(code, 200, "{reset_resp}");
    let after_targets = reset_resp["result"]["targets"].as_array().unwrap();
    assert!(
        !after_targets
            .iter()
            .any(|item| item["target"] == "10.0.1.20:23" || item["target"] == "10.0.1.10:23"),
        "按新 IP 重置后该机器同连接方式新旧 IP 校准均须清空: {reset_resp}"
    );
    assert!(
        after_targets
            .iter()
            .any(|item| item["target"] == "10.0.1.99:23"),
        "无关目标不得被误删: {reset_resp}"
    );
}
