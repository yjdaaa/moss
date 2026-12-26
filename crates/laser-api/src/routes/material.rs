use super::super::*;

impl ApiService {
    pub(super) fn route_material(
        &self,
        method: &str,
        path: &str,
        route: &str,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Option<Vec<u8>> {
        match (method, route) {
            ("GET", "/api/ui/material-recommendation") => {
                Some(self.handle_material_recommendation(path))
            }
            ("GET", "/api/material-lab/calibrations") => {
                Some(self.handle_material_lab_calibrations(path))
            }
            ("POST", "/api/material-lab/preview") => Some(self.handle_material_lab_preview(body)),
            ("POST", "/api/material-lab/read-card") => {
                Some(self.handle_material_lab_read_card(body))
            }
            ("POST", "/api/material-lab/send") => Some(self.handle_material_lab_send(body, ctx)),
            ("POST", "/api/material-lab/select-cell") => {
                Some(self.handle_material_lab_select_cell(body))
            }
            ("POST", "/api/material-lab/status") => Some(self.handle_material_lab_status(body)),
            ("POST", "/api/material-lab/manage") => Some(self.handle_material_lab_manage(body)),
            _ => None,
        }
    }

    fn handle_material_recommendation(&self, path: &str) -> Vec<u8> {
        let query = path.split_once('?').map(|(_, value)| value).unwrap_or("");
        let material = query_param(query, "material").unwrap_or_default();
        let thickness =
            query_param(query, "thickness_mm").and_then(|value| value.parse::<f64>().ok());
        let laser_mode = query_param(query, "laser_mode").unwrap_or_default();
        let engraving_mode = query_param(query, "engraving_mode");
        let Some(thickness_mm) = thickness.filter(|value| value.is_finite() && *value > 0.0) else {
            return http_json(400, failure("thickness_mm 必须是大于 0 的数字", None));
        };
        if material.trim().is_empty() || laser_mode.trim().is_empty() {
            return http_json(400, failure("material 和 laser_mode 不能为空", None));
        }
        let power_scale = query_param(query, "power_scale")
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(1000.0);
        let raw_purpose = query_param(query, "purpose")
            .map(|v| v.trim().to_ascii_lowercase())
            .filter(|v| !v.is_empty());
        let is_photo_engraving = engraving_mode
            .as_deref()
            .is_some_and(|m| m.trim().eq_ignore_ascii_case("photo"));
        let purpose = match raw_purpose.as_deref() {
            None | Some("general") => {
                if is_photo_engraving && laser_mode.trim().eq_ignore_ascii_case("engrave") {
                    MaterialPurpose::Photo
                } else {
                    MaterialPurpose::General
                }
            }
            Some("photo") => MaterialPurpose::Photo,
            Some(_) => {
                return http_json(400, failure("purpose 只能是 general 或 photo", None));
            }
        };
        let lookup_engraving_mode = if is_photo_engraving {
            Some("raster".to_owned())
        } else {
            engraving_mode
        };
        let mut req_map = serde_json::Map::new();
        for key in [
            "target",
            "connection_mode",
            "preferred_mode",
            "port",
            "serial_port",
            "baudrate",
            "baud",
            "network_host",
            "host",
            "network_telnet_port",
            "telnet_port",
        ] {
            if let Some(val) = query_param(query, key)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
            {
                req_map.insert(key.into(), serde_json::Value::String(val));
            }
        }
        let resolved = match self.material_library_for_request(&req_map, purpose) {
            Ok(lib) => lib,
            Err(error) => {
                return http_json(
                    500,
                    failure(
                        "读取材料库失败",
                        Some(serde_json::json!({ "error": error })),
                    ),
                );
            }
        };
        let Some((recommendation, origin)) = resolved.recommend(
            &material,
            thickness_mm,
            &laser_mode,
            lookup_engraving_mode.as_deref(),
            power_scale,
        ) else {
            return http_json(400, failure("读取材料推荐失败", None));
        };
        let match_name = if recommendation.surface {
            "surface"
        } else if (recommendation.requested_thickness_mm - recommendation.matched_thickness_mm)
            .abs()
            < 1e-9
        {
            "exact"
        } else {
            "nearest_thickness"
        };
        let mut result = serde_json::json!({
            "material": recommendation.material,
            "thickness_mm": recommendation.requested_thickness_mm,
            "matched_thickness_mm": recommendation.matched_thickness_mm,
            "match": match_name,
            "laser_mode": recommendation.laser_mode,
            "laser_max_power": recommendation.params.laser_max_power,
            "feed_rate": recommendation.params.feed_rate,
            "passes": recommendation.params.passes,
            "pixel_size_mm": recommendation.params.pixel_size_mm,
        });
        if let Some(title) = recommendation.params.title() {
            result["title"] = serde_json::Value::String(title.to_owned());
        }
        // r40：随条目保存的填充 / 切割设置，工作台与画板据此预填设置面板（没有就不带这两个键）
        for key in [
            laser_contracts::MATERIAL_FILL_OPTIONS_KEY,
            laser_contracts::MATERIAL_CUT_OPTIONS_KEY,
        ] {
            if let Some(options) = recommendation.params.layer_options(key) {
                result[key] = serde_json::Value::Object(options.clone());
            }
        }
        if let Some(mode) = recommendation.engraving_mode {
            result["engraving_mode"] = serde_json::Value::String(mode);
        }
        if let Some(param_source) = resolved.param_source_json(origin) {
            result["param_source"] = param_source;
        }
        if purpose == MaterialPurpose::Photo
            && let Some(gamma) = origin.and_then(|o| o.midtone_gamma)
        {
            result["midtone_gamma"] = serde_json::json!(gamma);
        }
        http_json(200, success(result))
    }

    fn handle_material_lab_calibrations(&self, path: &str) -> Vec<u8> {
        let query = path.split_once('?').map(|(_, value)| value).unwrap_or("");
        let test_type = match query_param(query, "test_type")
            .map(|v| v.trim().to_ascii_lowercase())
            .filter(|v| !v.is_empty())
        {
            None => None,
            Some(t)
                if matches!(
                    t.as_str(),
                    "matrix" | "interval" | "card" | "scan_offset" | "overscan" | "kerf"
                ) =>
            {
                Some(t)
            }
            Some(_) => {
                return http_json(
                    400,
                    failure(
                        "test_type 只能是 matrix、interval、card、scan_offset、overscan 或 kerf",
                        Some(serde_json::json!({"error_code": "invalid_test_type"})),
                    ),
                );
            }
        };
        let limit = match query_param(query, "limit")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
        {
            None => 10usize,
            Some(raw) => match raw.parse::<usize>() {
                Ok(n) if (1..=50).contains(&n) => n,
                _ => {
                    return http_json(
                        400,
                        failure(
                            "limit 必须是 1 到 50 之间的整数",
                            Some(serde_json::json!({"error_code": "invalid_limit"})),
                        ),
                    );
                }
            },
        };
        let calibrations = self.list_recent_calibrations(test_type.as_deref(), limit);
        http_json(
            200,
            success(serde_json::json!({ "calibrations": calibrations })),
        )
    }

    fn handle_material_lab_preview(&self, body: &[u8]) -> Vec<u8> {
        let mut object = match parse_json_object(body, 64 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        object.remove("_acceleration_origin");
        if let Some(fill) = object
            .get_mut("fill_options")
            .and_then(serde_json::Value::as_object_mut)
        {
            fill.remove("_scan_offset_origin");
        }
        match self.material_lab_preview(&object) {
            Ok(record) => http_json(200, success(record)),
            Err((status, body)) => http_json(status, body),
        }
    }

    fn handle_material_lab_read_card(&self, body: &[u8]) -> Vec<u8> {
        let mut object = match parse_json_object(body, 64 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        strip_identity_fields(&mut object);
        match self.material_lab_read_card(&object) {
            Ok(result) => http_json(200, success(result)),
            Err((status, body)) => http_json(status, body),
        }
    }

    fn handle_material_lab_send(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        let mut object = match parse_json_object(body, 64 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        strip_identity_fields(&mut object);
        object.remove("_require_dry_run");
        if !matches!(ctx, laser_contracts::CallerContext::Approval { .. }) {
            object.remove("_launch_id");
        }
        let mut launch_guard = if !matches!(ctx, laser_contracts::CallerContext::Approval { .. }) {
            match crate::jobs::extract_optional_launch_id(&object) {
                Ok(Some(lid)) => {
                    let cal_id = object
                        .get("calibration_id")
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    match self.begin_launch(&lid, cal_id, crate::jobs::LaunchPhase::Connecting) {
                        Ok(guard) => {
                            object.insert(
                                "_launch_id".into(),
                                serde_json::Value::String(guard.launch_id().to_owned()),
                            );
                            Some(guard)
                        }
                        Err((status, body)) => return http_json(status, body),
                    }
                }
                Ok(None) => None,
                Err((status, body)) => return http_json(status, body),
            }
        } else {
            None
        };
        let result = self.material_lab_send(&object, ctx);
        if let Some(ref mut guard) = launch_guard {
            guard.finish_from_result(&result);
        }
        match result {
            Ok(record) => http_json(200, success(record)),
            Err((status, body)) => http_json(status, body),
        }
    }

    fn handle_material_lab_select_cell(&self, body: &[u8]) -> Vec<u8> {
        let object = match parse_json_object(body, 64 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        match self.material_lab_select_cell(&object) {
            Ok(record) => http_json(200, success(record)),
            Err((status, body)) => http_json(status, body),
        }
    }

    fn handle_material_lab_status(&self, body: &[u8]) -> Vec<u8> {
        let object = match parse_json_object(body, 64 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        let calibration_id = object
            .get("calibration_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim();
        if calibration_id.is_empty() {
            return http_json(400, failure("calibration_id 不能为空", None));
        }
        let launch_view = match crate::jobs::extract_optional_launch_id(&object) {
            Ok(Some(lid)) => match self.launch_status_json(&lid, Some(calibration_id)) {
                Ok(view) => Some(view),
                Err((status, body)) => return http_json(status, body),
            },
            Ok(None) => None,
            Err((status, body)) => return http_json(status, body),
        };
        match self.load_calibration(calibration_id) {
            Some(mut record) => {
                if !crate::jobs::launch_view_finished(launch_view.as_ref()) {
                    overlay_live_progress(&mut record, &self.active_jobs, calibration_id);
                }
                if let (Some(view), Some(map)) = (launch_view, record.as_object_mut()) {
                    map.insert("launch".into(), view);
                }
                http_json(200, success(record))
            }
            None => http_json(404, failure("未找到标定矩阵", None)),
        }
    }

    fn handle_material_lab_manage(&self, body: &[u8]) -> Vec<u8> {
        let object = match parse_json_object(body, 64 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        handle_material_manage(
            &self.settings,
            self.runtime_db.as_ref(),
            &self.materials,
            &self.material_write_lock,
            &object,
        )
    }
}
