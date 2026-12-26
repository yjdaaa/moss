use super::super::*;

impl ApiService {
    pub(super) fn route_static_and_preview(
        &self,
        method: &str,
        path: &str,
        route: &str,
    ) -> Option<RawHttpResponse> {
        if method != "GET" {
            return None;
        }
        let asset = if route == "/" || is_spa_route(route) {
            Some("index.html".to_owned())
        } else if let Some(path) = route.strip_prefix("/assets/") {
            safe_asset_path(path).map(|value| format!("assets/{value}"))
        } else if let Some(path) = route.strip_prefix("/vendor/") {
            safe_asset_path(path).map(|value| format!("vendor/{value}"))
        } else {
            None
        };
        if let Some(asset) = asset {
            return Some(match FrontendFixture::get(&asset) {
                Some(file) => {
                    http_bytes_wire(200, embedded_content_type(&asset), file.data.to_vec())
                }
                None if is_spa_route(route) => http_bytes_wire(
                    200,
                    "text/html; charset=utf-8",
                    FrontendFixture::get("index.html")
                        .map(|file| file.data.to_vec())
                        .unwrap_or_default(),
                ),
                None => RawHttpResponse::from_combined(http_json(404, failure("未找到路径", None))),
            });
        }
        if route == "/preview" {
            return Some(self.handle_preview_file(path));
        }
        if route == "/api/twin/bundle" {
            return Some(self.handle_twin_bundle(path));
        }
        None
    }

    /// 返回指定工作流的规范二进制数字孪生刀路包（`MTPB` v1，`application/octet-stream`）。
    /// 优先零磁盘读取直出进程内存 LRU 缓存，未命中时从受控目录流式读盘单遍编译并缓存。
    fn handle_twin_bundle(&self, path: &str) -> RawHttpResponse {
        const MAX_GCODE_BUNDLE_SOURCE_BYTES: u64 = 128 * 1024 * 1024;
        const TWIN_COMPILE_WAIT: std::time::Duration =
            std::time::Duration::from_millis(if cfg!(test) { 50 } else { 3000 });
        let query = path.split_once('?').map(|(_, value)| value).unwrap_or("");
        let workflow_id = query_param(query, "workflow_id")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        let Some(workflow_id) = workflow_id else {
            return RawHttpResponse::from_combined(http_json(
                400,
                failure("缺少 workflow_id 参数", None),
            ));
        };
        let Some(record) =
            self.load_record_payload(laser_runtime::RecordKind::Workflow, &workflow_id)
        else {
            return RawHttpResponse::from_combined(http_json(
                404,
                failure("找不到对应的 workflow 记录", None),
            ));
        };
        let gcode_file = record
            .get("artifacts")
            .and_then(|a| a.get("gcode_file"))
            .and_then(|v| v.as_str())
            .or_else(|| {
                record
                    .get("confirmation_snapshot")
                    .and_then(|c| c.get("gcode_file"))
                    .and_then(|v| v.as_str())
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let Some(gcode_file) = gcode_file else {
            return RawHttpResponse::from_combined(http_json(
                404,
                failure("该 workflow 没有关联的 G-code 刀路文件", None),
            ));
        };
        let mut gcode_sha = record
            .get("artifacts")
            .and_then(|a| a.get("gcode_sha256"))
            .and_then(|v| v.as_str())
            .or_else(|| {
                record
                    .get("confirmation_snapshot")
                    .and_then(|c| c.get("gcode_sha256"))
                    .and_then(|v| v.as_str())
            })
            .map(str::trim)
            .unwrap_or("")
            .to_owned();

        let resolve_power_scale = |rec: &serde_json::Value| {
            rec.get("artifacts")
                .and_then(|a| a.get("actual_params"))
                .and_then(|p| p.get("power_scale"))
                .or_else(|| {
                    rec.get("confirmation_snapshot")
                        .and_then(|c| c.get("params"))
                        .and_then(|p| p.get("power_scale"))
                })
                .or_else(|| rec.get("artifacts").and_then(|a| a.get("power_scale")))
                .or_else(|| rec.get("input").and_then(|i| i.get("power_scale")))
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(1000.0)
        };
        let mut power_scale = resolve_power_scale(&record);

        if let Some((cached, immutable)) =
            self.twin_bundle_cache
                .get(&gcode_file, &gcode_sha, power_scale)
        {
            let cache_control = if immutable {
                "private, max-age=3600, immutable"
            } else {
                "no-store"
            };
            return http_bytes_wire_with_cache(
                200,
                "application/octet-stream",
                None,
                cache_control,
                cached.as_ref().clone(),
            );
        }
        if gcode_sha.is_empty()
            && let Some(pending_bytes) =
                self.twin_bundle_cache.get_pending(&gcode_file, power_scale)
        {
            return http_bytes_wire_with_cache(
                200,
                "application/octet-stream",
                None,
                "no-store",
                pending_bytes.as_ref().clone(),
            );
        }

        // 缓存未命中才需要读取磁盘 `.gcode`：若该任务处于 `defer_gcode=true` 后台物化中，先等待其落盘冻结
        if let Err((status, body)) = self.ensure_gcode_materialized(&workflow_id) {
            return RawHttpResponse::from_combined(http_json(status, body));
        }
        if gcode_sha.is_empty()
            && let Some(refreshed) =
                self.load_record_payload(laser_runtime::RecordKind::Workflow, &workflow_id)
        {
            power_scale = resolve_power_scale(&refreshed);
            gcode_sha = refreshed
                .get("artifacts")
                .and_then(|a| a.get("gcode_sha256"))
                .and_then(|v| v.as_str())
                .or_else(|| {
                    refreshed
                        .get("confirmation_snapshot")
                        .and_then(|c| c.get("gcode_sha256"))
                        .and_then(|v| v.as_str())
                })
                .map(str::trim)
                .unwrap_or("")
                .to_owned();
            if let Some((cached, immutable)) =
                self.twin_bundle_cache
                    .get(&gcode_file, &gcode_sha, power_scale)
            {
                let cache_control = if immutable {
                    "private, max-age=3600, immutable"
                } else {
                    "no-store"
                };
                return http_bytes_wire_with_cache(
                    200,
                    "application/octet-stream",
                    None,
                    cache_control,
                    cached.as_ref().clone(),
                );
            }
        }

        // 未命中：每次最多读入 128 MiB，限制同时编译数，避免多线程并发撑爆内存。
        let Some(_compile_slot) = self
            .twin_bundle_cache
            .acquire_compile_slot(TWIN_COMPILE_WAIT)
        else {
            return RawHttpResponse::from_combined(http_json_with_headers(
                503,
                failure("孪生刀路正在编译，请稍后重试", None),
                &[("Retry-After", "2".to_owned())],
            ));
        };
        // 等待名额期间可能已有其他请求完成编译
        if let Some((cached, immutable)) =
            self.twin_bundle_cache
                .get(&gcode_file, &gcode_sha, power_scale)
        {
            let cache_control = if immutable {
                "private, max-age=3600, immutable"
            } else {
                "no-store"
            };
            return http_bytes_wire_with_cache(
                200,
                "application/octet-stream",
                None,
                cache_control,
                cached.as_ref().clone(),
            );
        }

        let resolved =
            match resolve_preview_file(std::path::Path::new(&gcode_file), &self.preview_roots) {
                Ok(p) => p,
                Err(error) => {
                    return RawHttpResponse::from_combined(http_json(404, failure(error, None)));
                }
            };
        let meta = match std::fs::metadata(&resolved) {
            Ok(m) => m,
            Err(_) => {
                return RawHttpResponse::from_combined(http_json(
                    404,
                    failure("G-code 刀路文件不存在", None),
                ));
            }
        };
        if meta.len() > MAX_GCODE_BUNDLE_SOURCE_BYTES {
            return RawHttpResponse::from_combined(http_json(
                400,
                failure("G-code 刀路文件过大，超出孪生解析上限", None),
            ));
        }
        let gcode_text = match std::fs::read_to_string(&resolved) {
            Ok(text) => text,
            Err(_) => {
                return RawHttpResponse::from_combined(http_json(
                    404,
                    failure("无法读取 G-code 刀路文件", None),
                ));
            }
        };

        // 强一致：冻结了 SHA-256 的任务必须与当前文件内容一致，否则文件在预览后被改动，
        // 绝不能以旧 SHA 为键缓存新内容（发送门禁会重算 SHA 并拒绝这份刀路）。
        if !gcode_sha.is_empty()
            && !crate::sha256_hex(gcode_text.as_bytes()).eq_ignore_ascii_case(&gcode_sha)
        {
            return RawHttpResponse::from_combined(http_json(
                409,
                failure(
                    "G-code 刀路文件已在预览后被改动，与冻结的 SHA-256 不一致，请重新生成预览",
                    None,
                ),
            ));
        }

        let layer_spans: Vec<(usize, usize)> = record
            .get("artifacts")
            .and_then(|a| a.get("layers"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        if let Some(pair) = item.get("lines").and_then(|v| v.as_array())
                            && pair.len() >= 2
                        {
                            let s = pair[0].as_u64()? as usize;
                            let e = pair[1].as_u64()? as usize;
                            return Some((s, e));
                        }
                        let s = item.get("start_line")?.as_u64()? as usize;
                        let e = item.get("end_line")?.as_u64()? as usize;
                        Some((s, e))
                    })
                    .collect()
            })
            .unwrap_or_default();

        let bundle = laser_core::gcode::encode_twin_bundle_from_gcode(
            &gcode_text,
            power_scale,
            &layer_spans,
        );
        let in_generated_root = self
            .generated_root
            .as_ref()
            .and_then(|root| std::fs::canonicalize(root).ok())
            .is_some_and(|gen_root| resolved.starts_with(&gen_root));
        let immutable = !gcode_sha.is_empty() && in_generated_root;
        if !gcode_sha.is_empty() {
            self.twin_bundle_cache.insert(
                gcode_file,
                gcode_sha.clone(),
                power_scale,
                bundle.clone(),
                immutable,
            );
        }
        let cache_control = if immutable {
            "private, max-age=3600, immutable"
        } else {
            "no-store"
        };
        http_bytes_wire_with_cache(200, "application/octet-stream", None, cache_control, bundle)
    }

    fn handle_preview_file(&self, path: &str) -> RawHttpResponse {
        let query = path.split_once('?').map(|(_, value)| value).unwrap_or("");
        let requested = query_param(query, "path").map(std::path::PathBuf::from);
        let Some(requested) = requested else {
            return RawHttpResponse::from_combined(http_json(404, failure("缺少 path", None)));
        };
        if let Some(ext) = requested.extension().and_then(|v| v.to_str())
            && (ext.eq_ignore_ascii_case("gcode") || ext.eq_ignore_ascii_case("nc"))
            && let Some(file_name) = requested.file_name().and_then(|v| v.to_str())
            && let Err((status, body)) = self.ensure_gcode_materialized_by_file(file_name)
        {
            return RawHttpResponse::from_combined(http_json(status, body));
        }
        let resolved = match resolve_preview_file(&requested, &self.preview_roots) {
            Ok(path) => path,
            Err(error) => {
                return RawHttpResponse::from_combined(http_json(404, failure(error, None)));
            }
        };
        let bytes = match std::fs::read(&resolved) {
            Ok(bytes) => bytes,
            Err(_) => {
                return RawHttpResponse::from_combined(http_json(404, failure("文件不存在", None)));
            }
        };
        let is_download = query_param(query, "download").is_some_and(|v| v == "1" || v == "true");
        let disposition = if is_download {
            let raw_name = requested
                .file_name()
                .and_then(|v| v.to_str())
                .unwrap_or("download");
            let safe_name: String = raw_name
                .chars()
                .filter(|c| !matches!(c, '"' | '\\' | '\r' | '\n') && !c.is_control())
                .collect();
            let fname = if safe_name.trim().is_empty() {
                "download"
            } else {
                safe_name.trim()
            };
            Some(format!("attachment; filename=\"{fname}\""))
        } else {
            None
        };
        let in_generated_root = self
            .generated_root
            .as_ref()
            .and_then(|root| std::fs::canonicalize(root).ok())
            .is_some_and(|gen_root| resolved.starts_with(&gen_root));
        let is_immutable_generated = !is_download
            && in_generated_root
            && resolved
                .file_name()
                .and_then(|v| v.to_str())
                .is_some_and(|name| {
                    name.starts_with("img-")
                        || name.starts_with("draw-")
                        || name.starts_with("text-")
                        || name.starts_with("gc-")
                        || name.starts_with("cal-")
                        || name.starts_with("reg-")
                });
        let cache_control = if is_immutable_generated {
            "private, max-age=3600, immutable"
        } else {
            "no-store"
        };
        http_bytes_wire_with_cache(
            200,
            content_type(&resolved),
            disposition.as_deref(),
            cache_control,
            bytes,
        )
    }

    pub(super) fn route_workflow_and_draw(
        &self,
        method: &str,
        path: &str,
        route: &str,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
        meta: &crate::routes::DispatchMeta<'_>,
        pre_parsed_body: Option<serde_json::Value>,
    ) -> Option<Vec<u8>> {
        match (method, route) {
            ("POST", "/api/workflow" | "/api/text-task/generate" | "/api/text-task/send") => {
                Some(self.handle_workflow_or_text_task(
                    route,
                    body,
                    ctx,
                    meta.short_job_watch,
                    pre_parsed_body,
                ))
            }
            ("POST", "/api/draw/preview") => {
                Some(self.handle_draw_preview(body, ctx, pre_parsed_body))
            }
            ("POST", "/api/draw/local-op") => Some(crate::draw_ai::handle_local_op(
                body,
                pre_parsed_body,
                &self.draw_local_op_inflight,
            )),
            ("GET", "/api/draw/ai-settings") => Some(self.handle_draw_ai_settings_get(ctx)),
            ("POST", "/api/draw/ai-cancel") => Some(self.handle_draw_ai_cancel(body, ctx)),
            ("POST", "/api/draw/ai-generate") => {
                Some(self.handle_draw_ai_generate(body, pre_parsed_body, ctx))
            }
            ("POST", "/api/draw/ai-parse-instruction") => {
                Some(self.handle_draw_ai_parse_instruction(body, pre_parsed_body, ctx))
            }
            ("POST", "/api/draw/ai-edit") => {
                Some(self.handle_draw_ai_edit(body, pre_parsed_body, ctx))
            }
            ("POST", "/api/upload") => Some(self.handle_upload(body, pre_parsed_body)),
            ("POST", "/api/upload/raw") => {
                Some(self.handle_upload_raw(path, body, meta.raw_upload_headers))
            }
            ("GET" | "POST", "/api/draw/state") => Some(self.handle_draw_state(method, body, ctx)),
            _ => None,
        }
    }

    fn handle_workflow_or_text_task(
        &self,
        route: &str,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
        short_job_watch: Option<&std::sync::Arc<ShortJobWatch>>,
        pre_parsed_body: Option<serde_json::Value>,
    ) -> Vec<u8> {
        let mut object = match take_or_parse_json_object(body, 64 * 1024, pre_parsed_body) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        if matches!(route, "/api/text-task/generate" | "/api/workflow")
            && (object.contains_key("feedback_params")
                || object.contains_key("feedback_border_cut_params"))
        {
            return http_json(
                400,
                failure(
                    "feedback_params / feedback_border_cut_params 为内部字段，请通过已保存反馈确认采用",
                    None,
                ),
            );
        }
        strip_identity_fields(&mut object);
        // 新预览记下发起方（服务端按调用身份填写，客户端自带的值一律丢弃）；
        // 桌面端据此把 AI（语音 / 小智 / 网关）生成的任务弹出预览窗（2026-11-06）
        object.remove("_origin");
        object.remove("_origin_mpos");
        object.remove("_air_gate_policy");
        object.remove("_require_dry_run");
        if !matches!(ctx, laser_contracts::CallerContext::Approval { .. }) {
            object.remove("_launch_id");
        }
        object.remove("_artifacts");
        object.remove("_acceleration_origin");
        if let Some(fill) = object
            .get_mut("fill_options")
            .and_then(serde_json::Value::as_object_mut)
        {
            fill.remove("_scan_offset_origin");
        }
        let creates_preview = route == "/api/text-task/generate"
            || (route == "/api/workflow"
                && matches!(
                    object.get("action").and_then(|v| v.as_str()),
                    Some("preview" | "plan" | "create")
                ));
        let draft_opts = if creates_preview {
            match crate::workflow::parse_draft_options(&mut object) {
                Ok(opts) => opts,
                Err((status, body)) => return http_json(status, body),
            }
        } else {
            crate::workflow::DraftOptions::default()
        };
        if creates_preview {
            object.insert(
                "_origin".into(),
                serde_json::Value::String(ctx.label().to_owned()),
            );
        }
        if creates_preview
            && let Some(req_wf_id) = object
                .get("workflow_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        {
            let _transition = crate::workflow::record_transition_guard_for(&req_wf_id);
            if let Some((status, msg, code)) = self.with_effective_store(|store| {
                crate::workflow::preview_workflow_id_conflict(
                    store,
                    &self.active_jobs,
                    &self.launching_workflows,
                    &req_wf_id,
                )
            }) {
                return http_json(
                    status,
                    failure(msg, Some(serde_json::json!({"error_code": code}))),
                );
            }
        }
        if creates_preview && let Some(old_draft_id) = draft_opts.replace_draft_id.as_deref() {
            let _transition = crate::workflow::record_transition_guard_for(old_draft_id);
            if let Err((status, body)) = self.with_effective_store(|store| {
                crate::workflow::validate_replaceable_draft(
                    store,
                    &self.active_jobs,
                    &self.launching_workflows,
                    old_draft_id,
                )
            }) {
                return http_json(status, body);
            }
        }
        let mut pending_gcode_job: Option<crate::gcode_materializer::PendingGcodeJob> = None;
        if route == "/api/text-task/generate" {
            let effective_library =
                match self.material_library_for_request(&object, MaterialPurpose::General) {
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
            let mut generation_input = self.with_remembered_work_area(&object);
            if self.link_capacity_for_request(&object).is_some()
                || generation_input.contains_key(crate::link_capacity::INTERNAL_KEY)
            {
                self.inject_link_capacity_for_request(&object, generation_input.to_mut());
            }
            match generate_text_artifacts(
                &generation_input,
                self.generated_root
                    .as_deref()
                    .or(self.upload_root.as_deref()),
                &effective_library,
                self.engrave_route(),
                self.text_origin(),
            ) {
                Ok(mut artifacts) => {
                    self.apply_time_calibration(artifacts.get_mut("time_estimate"), &object);
                    if let Some(binding) = effective_library.machine_binding_if_used(&artifacts) {
                        artifacts.insert("machine_binding".into(), binding);
                    }
                    object.insert("_artifacts".into(), serde_json::Value::Object(artifacts));
                }
                Err(error) => {
                    if let Some((msg, body)) =
                        crate::generation::parse_feed_exceeds_max_rate_error(&error)
                    {
                        self.trace_generation_failed(route, ctx.label(), &object, msg);
                        return http_json(400, body);
                    }
                    self.trace_generation_failed(route, ctx.label(), &object, &error);
                    return http_json(400, failure(error, None));
                }
            }
        } else if route == "/api/workflow" {
            let action = object.get("action").and_then(|v| v.as_str()).unwrap_or("");
            // 按预览走边框（2026-11-18）：不进 workflow 状态机，走边框完不改记录状态
            if action == "frame" {
                return self.workflow_frame(&object, ctx, short_job_watch);
            }
            // 走边框途中 AI 调了 cancel（2026-11-18）：只有语音 / 小智 / 网关发来、唯一的活动作业是走边框、
            // 且这份预览确实在等待发送（不在启动或发送中）时，停的是走边框、预览保留——
            // 用户说“取消”是想让激光头别走了，不能把预览作废了而激光头还在走。其余一律照常取消。
            if action == "cancel"
                && matches!(
                    ctx,
                    laser_contracts::CallerContext::Voice { .. }
                        | laser_contracts::CallerContext::McpBridge
                        | laser_contracts::CallerContext::Gateway { .. }
                )
                && let Some(framing_id) = self.framing_to_stop_for_cancel(&object)
            {
                let stop_args = laser_contracts::LaserSafeActionArgs {
                    action: "stop_framing".into(),
                    ..Default::default()
                };
                let stopped =
                    self.control_framing("stop_framing", &stop_args, Some(&framing_id), false);
                return http_json(
                    if stopped.success { 200 } else { 400 },
                    serde_json::json!({
                        "success": stopped.success,
                        "result": format!("{}（预览保留，没有作废）", stopped.result),
                        "detail": {"framing_stopped": framing_id},
                    }),
                );
            }
            if action == "cancel"
                && let Some(wf_id) = object
                    .get("workflow_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                self.gcode_materializer
                    .cancel_workflow(wf_id, &self.twin_bundle_cache);
            }
            if action == "preview" || action == "create" || action == "plan" {
                let mut latest_upload_meta: Option<crate::files::LatestUploadedImage> = None;
                if let Some(image_val) = object.get("image").filter(|v| !v.is_null()) {
                    let image_key = image_val
                        .as_str()
                        .map(str::trim)
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if image_key != "latest_upload" {
                        return http_json(
                            400,
                            failure(
                                "image 参数仅支持 latest_upload（只能使用已上传到 MOSS 上传目录的图片，不接受任意路径）",
                                Some(serde_json::json!({ "error_code": "invalid_image_source" })),
                            ),
                        );
                    }
                    let Some(upload_root) = self.upload_root.as_deref() else {
                        return http_json(
                            400,
                            failure(
                                "上传目录未配置，请先在电脑或手机上传图片后再试",
                                Some(serde_json::json!({ "error_code": "no_uploaded_image" })),
                            ),
                        );
                    };
                    match crate::files::find_latest_uploaded_image(
                        upload_root,
                        unix_seconds(),
                        crate::files::LATEST_UPLOAD_MAX_AGE_SECS,
                    ) {
                        Ok(found) => {
                            object.insert(
                                "source_type".into(),
                                serde_json::Value::String("image".into()),
                            );
                            object.insert(
                                "image_file".into(),
                                serde_json::Value::String(found.filename.clone()),
                            );
                            latest_upload_meta = Some(found);
                        }
                        Err(crate::files::LatestUploadError::NotFound) => {
                            return http_json(
                                400,
                                failure(
                                    "还没有上传过图片，请先在电脑或手机上传图片后再试",
                                    Some(serde_json::json!({ "error_code": "no_uploaded_image" })),
                                ),
                            );
                        }
                        Err(crate::files::LatestUploadError::Expired {
                            display_name,
                            age_seconds,
                            ..
                        }) => {
                            let age_text = crate::files::format_uploaded_age_zh(age_seconds);
                            return http_json(
                                400,
                                failure(
                                    format!(
                                        "最近上传的图片「{display_name}」上传于 {age_text}（已超过 30 分钟），为避免刻错旧图，请先在电脑或手机重新上传图片"
                                    ),
                                    Some(serde_json::json!({
                                        "error_code": "uploaded_image_expired",
                                        "display_name": display_name,
                                        "age_seconds": age_seconds,
                                    })),
                                ),
                            );
                        }
                    }
                }
                let source_type = object
                    .get("source_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if source_type == "image" || source_type == "gcode" {
                    let purpose = if source_type == "image" {
                        MaterialPurpose::Photo
                    } else {
                        MaterialPurpose::General
                    };
                    let effective_library =
                        match self.material_library_for_request(&object, purpose) {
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
                    let mut generation_input = self.with_remembered_work_area(&object);
                    // r108：这台机器实测的通信上限只由后端注入，客户端带来的同名内部字段一律丢弃
                    if self.link_capacity_for_request(&object).is_some()
                        || generation_input.contains_key(crate::link_capacity::INTERNAL_KEY)
                    {
                        self.inject_link_capacity_for_request(&object, generation_input.to_mut());
                    }
                    let uploaded_gcode_known_air =
                        (source_type == "gcode").then(|| self.remembered_air_assist(&object));
                    let generation_seq = self.gcode_materializer.next_generation_seq();
                    match generate_image_or_gcode_artifacts_with_caches(
                        &generation_input,
                        self.upload_root.as_deref(),
                        self.generated_root.as_deref(),
                        &self.preview_roots,
                        &effective_library,
                        uploaded_gcode_known_air,
                        GenerationCaches {
                            twin_bundle: Some(&self.twin_bundle_cache),
                            raster_dag: Some(&self.raster_dag_cache),
                            image_roots: &self.preview_roots,
                        },
                    ) {
                        Ok(Some(generated)) => {
                            let mut artifacts = generated.artifacts;
                            pending_gcode_job = generated.pending_gcode.map(|job| {
                                self.scope_pending_gcode_job(
                                    job,
                                    &object,
                                    ctx.label(),
                                    generation_seq,
                                )
                            });
                            self.apply_time_calibration(
                                artifacts.get_mut("time_estimate"),
                                &object,
                            );
                            if let Some(binding) =
                                effective_library.machine_binding_if_used(&artifacts)
                            {
                                artifacts.insert("machine_binding".into(), binding);
                            }
                            if let Some(found) = latest_upload_meta {
                                artifacts.insert(
                                    "uploaded_image".into(),
                                    serde_json::json!({
                                        "file": found.filename,
                                        "display_name": found.display_name,
                                        "uploaded_at": found.uploaded_at,
                                        "age_seconds": found.age_seconds,
                                        "uploaded_ago": crate::files::format_uploaded_age_zh(found.age_seconds),
                                    }),
                                );
                            }
                            object
                                .insert("_artifacts".into(), serde_json::Value::Object(artifacts));
                        }
                        Ok(None) => {}
                        Err(error) => {
                            if let Some((msg, body)) =
                                crate::generation::parse_feed_exceeds_max_rate_error(&error)
                            {
                                self.trace_generation_failed(route, ctx.label(), &object, msg);
                                return http_json(400, body);
                            }
                            self.trace_generation_failed(route, ctx.label(), &object, &error);
                            return http_json(400, failure(error, None));
                        }
                    }
                }
            }
        }
        // 发送/续雕门禁前置：收到带 `launch_id` 的请求先于任何等待登记启动状态（r147），
        // 再阻塞等待 `defer_gcode=true` 后台物化原子落盘并冻结 SHA-256，
        // 随后由既有 `build_send_preflight` + `authorize_send` 重读物理文件重算 SHA-256 执行全部发送门禁
        let requires_materialized_gcode = route == "/api/text-task/send"
            || (route == "/api/workflow"
                && matches!(
                    object.get("action").and_then(|v| v.as_str()),
                    Some("confirm_send" | "send" | "resume")
                ));
        let target_wf_id_for_launch = object
            .get("workflow_id")
            .or_else(|| object.get("task_id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if let Some(id) = &target_wf_id_for_launch {
            self.retry_unlaunched_restore(id);
        }
        let mut launch_guard: Option<crate::jobs::LaunchRequestGuard> = None;
        if requires_materialized_gcode
            && !matches!(ctx, laser_contracts::CallerContext::Approval { .. })
        {
            match crate::jobs::extract_optional_launch_id(&object) {
                Ok(Some(lid)) => {
                    match self.begin_launch(
                        &lid,
                        target_wf_id_for_launch.clone(),
                        crate::jobs::LaunchPhase::Materializing,
                    ) {
                        Ok(guard) => {
                            object.insert(
                                "_launch_id".into(),
                                serde_json::Value::String(guard.launch_id().to_owned()),
                            );
                            launch_guard = Some(guard);
                        }
                        Err((status, body)) => return http_json(status, body),
                    }
                }
                Ok(None) => {}
                Err((status, body)) => return http_json(status, body),
            }
        }
        if requires_materialized_gcode
            && let Some(target_wf_id) = target_wf_id_for_launch.as_deref()
            && let Err((status, body)) = self.ensure_gcode_materialized_cancellable(
                target_wf_id,
                launch_guard.as_ref().map(|g| g.cancel_token()),
            )
        {
            let reply = http_json(status, body);
            if let Some(ref mut g) = launch_guard {
                g.finish_from_http_response(&reply);
            }
            return reply;
        }
        if let Some(ref mut g) = launch_guard
            && let Err((status, body)) = g.transition_to_connecting()
        {
            let reply = http_json(status, body);
            g.finish_from_http_response(&reply);
            return reply;
        }
        let launch_view = if route == "/api/workflow"
            && object.get("action").and_then(|v| v.as_str()) == Some("status")
        {
            match crate::jobs::extract_optional_launch_id(&object) {
                Ok(Some(lid)) => {
                    match self.launch_status_json(&lid, target_wf_id_for_launch.as_deref()) {
                        Ok(view) => Some(view),
                        Err((status, body)) => return http_json(status, body),
                    }
                }
                Ok(None) => None,
                Err((status, body)) => return http_json(status, body),
            }
        } else {
            None
        };
        let send_roots = self.send_gcode_roots();
        let requested_spec =
            if let Some(rejected) = self.reject_disconnected_non_workbench(&object, ctx) {
                Err(rejected)
            } else {
                self.connection_spec_from_request(&object).map_err(|e| {
                    (
                        400,
                        failure(
                            format!("连接参数无效: {e}"),
                            Some(serde_json::json!({"error_code": "connection_params_invalid"})),
                        ),
                    )
                })
            };
        let launcher =
            |workflow_id: &str,
             gcode_path: std::path::PathBuf,
             expected_sha: &str,
             request: &serde_json::Map<String, serde_json::Value>| {
                self.launch_send_job(workflow_id, gcode_path, expected_sha, request, ctx)
            };
        let pending_commit =
            pending_gcode_job.map(|job| crate::workflow::PendingMaterializationCommit {
                materializer: &self.gcode_materializer,
                job: Some(job),
                target: self.materialize_store_target(),
            });
        let verify_machine_binding =
            |record: &serde_json::Value, spec: &laser_device::ConnectionSpec| {
                self.verify_preview_machine_binding(record, spec)
            };
        let dry_run_active = self.is_dry_run_active();
        let response = self.with_effective_store(|store| {
            handle_workflow_store_request(
                store,
                route,
                &object,
                crate::workflow::WorkflowStoreRequestContext {
                    send_roots: &send_roots,
                    generated_root: self.generated_root.as_deref(),
                    upload_root: self.upload_root.as_deref(),
                    jobs: &self.active_jobs,
                    reservations: &self.launching_workflows,
                    materializer: &self.gcode_materializer,
                    twin_bundle_cache: &self.twin_bundle_cache,
                    requested_spec: &requested_spec,
                    launch: &launcher,
                    verify_machine_binding: &verify_machine_binding,
                    draft_opts: &draft_opts,
                    pending_commit,
                    dry_run_active,
                    launch_view,
                },
            )
        });
        if let Some(ref mut g) = launch_guard {
            g.finish_from_http_response(&response);
        }
        // 完整过程记录（默认关）：生成了预览产物的请求记下参数、发起方与产物
        if creates_preview && let Some(artifacts) = object.get("_artifacts") {
            if let Some(error) = crate::process_trace::response_failure(&response) {
                // 产物生成了但预览没保存（编号冲突等）：记失败，不冒充一次成功的生成
                self.trace_generation_failed(route, ctx.label(), &object, &error);
                return response;
            }
            let workflow_id = crate::process_trace::response_workflow_id(&response);
            self.trace_generation(
                route,
                ctx.label(),
                workflow_id.as_deref(),
                &object,
                artifacts,
            );
        }
        response
    }

    /// 给延迟物化任务补上取代作用域与生成序号：只有同一发起方、同一目标机器、同一素材的较新预览才取代旧预览，
    /// 另一台机器（或另一发起方）的预览互不取消；新旧按生成开始的先后判断。
    fn scope_pending_gcode_job(
        &self,
        mut job: crate::gcode_materializer::PendingGcodeJob,
        object: &serde_json::Map<String, serde_json::Value>,
        origin: &str,
        generation_seq: u64,
    ) -> crate::gcode_materializer::PendingGcodeJob {
        if !job.source_key.is_empty() {
            let target = self
                .resolve_target_key_for_request(object)
                .unwrap_or_default();
            job.source_key = format!("{origin}|{target}|{}", job.source_key);
        }
        job.generation_seq = generation_seq;
        job
    }

    fn handle_draw_preview(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
        pre_parsed_body: Option<serde_json::Value>,
    ) -> Vec<u8> {
        let mut object = match take_or_parse_json_object(body, 20 * 1024 * 1024, pre_parsed_body) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        if object.contains_key("feedback_params")
            || object.contains_key("feedback_border_cut_params")
        {
            return http_json(
                400,
                failure(
                    "feedback_params / feedback_border_cut_params 为内部字段，请通过已保存反馈确认采用",
                    None,
                ),
            );
        }
        strip_identity_fields(&mut object);
        object.remove("_origin");
        object.remove("_acceleration_origin");
        if let Some(fill) = object
            .get_mut("fill_options")
            .and_then(serde_json::Value::as_object_mut)
        {
            fill.remove("_scan_offset_origin");
        }
        let draft_opts = match crate::workflow::parse_draft_options(&mut object) {
            Ok(opts) => opts,
            Err((status, body)) => return http_json(status, body),
        };
        let draw_name = match crate::workflow::parse_draw_name(&mut object) {
            Ok(name) => name,
            Err((status, body)) => return http_json(status, body),
        };
        if let Some(old_draft_id) = draft_opts.replace_draft_id.as_deref() {
            let _transition = crate::workflow::record_transition_guard_for(old_draft_id);
            if let Err((status, body)) = self.with_effective_store(|store| {
                crate::workflow::validate_replaceable_draft(
                    store,
                    &self.active_jobs,
                    &self.launching_workflows,
                    old_draft_id,
                )
            }) {
                return http_json(status, body);
            }
        }
        let general_library =
            match self.material_library_for_request(&object, MaterialPurpose::General) {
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
        let photo_library = match self.material_library_for_request(&object, MaterialPurpose::Photo)
        {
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
        // 先构造不含大块载荷（image_data_url / scene_json / raster_image_data_url）的轻量 input 快照，
        // 避免克隆数 MB 画板场景存入 SQLite 与回传响应（scene_json 已独立落盘为 artifacts.scene_file）
        let mut input = serde_json::Map::with_capacity(object.len());
        for (key, val) in &object {
            if matches!(key.as_str(), "image_data_url" | "scene_json") {
                continue;
            }
            if key == "layers"
                && let Some(layers_map) = val.as_object()
            {
                let mut clean_layers = serde_json::Map::with_capacity(layers_map.len());
                for (lk, lv) in layers_map {
                    if lk != "raster_image_data_url" {
                        clean_layers.insert(lk.clone(), lv.clone());
                    }
                }
                input.insert(key.clone(), serde_json::Value::Object(clean_layers));
            } else {
                input.insert(key.clone(), val.clone());
            }
        }
        if let Some(ref clean_name) = draw_name {
            input.insert("name".into(), serde_json::Value::String(clean_name.clone()));
        }
        self.apply_remembered_work_area(&mut object);
        self.inject_link_capacity_for_request(&object.clone(), &mut object);
        let known_air = self.remembered_air_assist(&object);
        let mut draw_image_roots = self.preview_roots.clone();
        for extra in [self.generated_root.as_ref(), self.upload_root.as_ref()]
            .into_iter()
            .flatten()
        {
            if !draw_image_roots.contains(extra) {
                draw_image_roots.push(extra.clone());
            }
        }
        let generation_seq = self.gcode_materializer.next_generation_seq();
        let generated = match generate_draw_artifacts_with_caches(
            &object,
            self.generated_root
                .as_deref()
                .or(self.upload_root.as_deref()),
            DrawMaterialLibraries {
                general: &general_library,
                photo: &photo_library,
            },
            self.engrave_route(),
            known_air,
            GenerationCaches {
                twin_bundle: Some(&self.twin_bundle_cache),
                raster_dag: Some(&self.raster_dag_cache),
                image_roots: &draw_image_roots,
            },
        ) {
            Ok(a) => a,
            Err(error) => {
                if let Some(msg) = error.strip_prefix("layers_conflict: ") {
                    self.trace_generation_failed("/api/draw/preview", "draw", &object, msg);
                    return http_json(
                        400,
                        failure(
                            msg,
                            Some(serde_json::json!({ "error_code": "layers_conflict" })),
                        ),
                    );
                }
                if let Some(msg) = error.strip_prefix("air_assist_unavailable: ") {
                    self.trace_generation_failed("/api/draw/preview", "draw", &object, msg);
                    return http_json(
                        400,
                        failure(
                            msg,
                            Some(serde_json::json!({
                                "error_code": "air_assist_unavailable",
                                "air_assist": crate::connection::air_assist_capability_json(known_air),
                            })),
                        ),
                    );
                }
                if let Some((msg, body)) =
                    crate::generation::parse_feed_exceeds_max_rate_error(&error)
                {
                    self.trace_generation_failed("/api/draw/preview", "draw", &object, msg);
                    return http_json(400, body);
                }
                self.trace_generation_failed("/api/draw/preview", "draw", &object, &error);
                return http_json(400, failure(error, None));
            }
        };
        let mut artifacts = generated.artifacts;
        let pending_gcode = generated
            .pending_gcode
            .map(|job| self.scope_pending_gcode_job(job, &object, "draw", generation_seq));
        self.apply_time_calibration(artifacts.get_mut("time_estimate"), &object);
        let machine_binding = general_library
            .machine_binding_if_used(&artifacts)
            .or_else(|| photo_library.machine_binding_if_used(&artifacts));
        if let Some(binding) = machine_binding.clone() {
            artifacts.insert("machine_binding".into(), binding);
        }
        let workflow_id = format!("draw-{}", next_workflow_id());
        let material = artifacts
            .get("material")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let thickness_mm = artifacts
            .get("thickness_mm")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let gcode_name = artifacts
            .get("gcode_file")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let gcode_sha = artifacts
            .get("gcode_sha256")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let gcode_materializing = artifacts
            .get("gcode_materializing")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mut confirmation_snapshot = if !gcode_materializing && !gcode_sha.is_empty() {
            serde_json::json!({
                "gcode_file": gcode_name,
                "gcode_sha256": gcode_sha,
                "material": material,
                "thickness_mm": thickness_mm,
                "air_assist": artifacts.get("air_assist").cloned().unwrap_or(serde_json::Value::Null),
            })
        } else {
            serde_json::Value::Null
        };
        if let (Some(binding), Some(snap)) =
            (machine_binding, confirmation_snapshot.as_object_mut())
        {
            snap.insert("machine_binding".into(), binding);
        }
        let now = unix_seconds();
        let mut record = serde_json::json!({
            "workflow_id": workflow_id,
            "status": "preview_ready",
            "draft": draft_opts.is_draft,
            "source_type": "draw",
            "origin": ctx.label(),
            "input": input,
            "material": material,
            "thickness_mm": thickness_mm,
            "artifacts": artifacts,
            "confirmation_snapshot": confirmation_snapshot,
            "next_actions": ["status", "cancel", "confirm_send"],
            "created_at": now,
            "updated_at": now
        });
        if let Some(clean_name) = draw_name {
            record["display_name"] = serde_json::Value::String(clean_name);
        } else {
            crate::workflow::ensure_workflow_display_name(&mut record);
        }
        feedback::add_draw_view(&mut record);
        let stored = laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: workflow_id.clone(),
            status: Some("preview_ready".into()),
            payload: record,
        };
        let pending_commit = pending_gcode.map(|mut job| {
            job.air_assist = stored
                .payload
                .get("artifacts")
                .and_then(|a| a.get("air_assist"))
                .cloned();
            crate::workflow::PendingMaterializationCommit {
                materializer: &self.gcode_materializer,
                job: Some(job),
                target: self.materialize_store_target(),
            }
        });
        let committed = match self.with_effective_store(|store| {
            crate::workflow::commit_preview_record(
                store,
                &stored,
                crate::workflow::PreviewCommitContext {
                    jobs: &self.active_jobs,
                    reservations: &self.launching_workflows,
                    materializer: &self.gcode_materializer,
                    twin_bundle_cache: &self.twin_bundle_cache,
                    generated_root: self.generated_root.as_deref(),
                    upload_root: self.upload_root.as_deref(),
                    explicit_id: false,
                    draft_opts: &draft_opts,
                    pending_commit,
                },
            )
        }) {
            Ok(committed) => committed,
            Err((status, body)) => {
                if let Some(err) = body.get("result").and_then(|v| v.as_str()) {
                    self.trace_generation_failed("/api/draw/preview", "draw", &object, err);
                }
                return http_json(status, body);
            }
        };
        self.trace_generation(
            "/api/draw/preview",
            "draw",
            Some(&workflow_id),
            &object,
            &committed["artifacts"],
        );
        http_json(200, success(committed))
    }

    fn upload_result_http_response(
        &self,
        filename: &str,
        result: Result<(UploadResult, [u8; 32]), String>,
    ) -> Vec<u8> {
        match result {
            Ok((upload, raw_sha256)) => {
                self.raster_dag_cache
                    .register_immutable_file(&upload.path, raw_sha256);
                http_json(
                    200,
                    success(serde_json::json!({
                        "file_path": upload.filename.clone(),
                        "preview_url": format!("/preview?path={}", upload.filename),
                        "filename": upload.filename,
                        "size": upload.size,
                        "suffix": upload.suffix,
                    })),
                )
            }
            Err(error) => {
                let detail = if error == "不支持上传该文件类型" {
                    let basename = filename.rsplit(['\\', '/']).next().unwrap_or(filename);
                    let cleaned = basename
                        .replace(['<', '>', ':', '"', '|', '?', '*'], "_")
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect::<String>();
                    Some(serde_json::json!({
                        "filename": if cleaned.is_empty() { "upload" } else { &cleaned },
                        "allowed": [
                            ".bmp", ".gcode", ".gif", ".jpeg", ".jpg", ".nc", ".png", ".webp"
                        ]
                    }))
                } else {
                    None
                };
                http_json(400, failure(error, detail))
            }
        }
    }

    fn handle_upload(&self, body: &[u8], pre_parsed_body: Option<serde_json::Value>) -> Vec<u8> {
        let object = match take_or_parse_json_object(body, 20 * 1024 * 1024, pre_parsed_body) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        let Some(root) = self.upload_root.as_ref() else {
            return http_json(500, failure("上传目录未配置", None));
        };
        let filename = object
            .get("filename")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let encoded = object
            .get("content_base64")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        self.upload_result_http_response(
            filename,
            save_upload_with_sha(filename, encoded, root, unix_seconds()),
        )
    }

    /// 原始二进制上传（`POST /api/upload/raw`）：免 Base64 膨胀与大 JSON 解析，
    /// 强制 `Content-Type: application/octet-stream`（防简单跨站请求）并沿用与 `/api/upload` 相同的后缀白名单、20 MiB 上限与鉴权门禁。
    fn handle_upload_raw(
        &self,
        path: &str,
        body: &[u8],
        raw_headers: Option<&crate::routes::RawUploadHeaders>,
    ) -> Vec<u8> {
        let content_type = raw_headers
            .and_then(|h| h.content_type.as_deref())
            .unwrap_or("")
            .trim();
        let media_type = content_type.split(';').next().unwrap_or("").trim();
        if !media_type.eq_ignore_ascii_case("application/octet-stream") {
            return http_json(
                400,
                failure(
                    "二进制上传必须使用 Content-Type: application/octet-stream",
                    None,
                ),
            );
        }
        let query = path.split_once('?').map(|(_, q)| q).unwrap_or("");
        let purpose = query_param(query, "purpose")
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        if !purpose.is_empty() && purpose != "draw" && purpose != "card" {
            return http_json(
                400,
                failure(format!("不支持的上传用途 purpose={purpose}"), None),
            );
        }
        let is_draw_purpose = purpose == "draw";
        let is_card_purpose = purpose == "card";
        // 画板内部导图（?purpose=draw）与测试卡读卡照片（?purpose=card）均落入 generated_assets/ 并加专用前缀，
        // 避免顶替 uploads/ 里用户主动上传的语音“最近图片（latest_upload）”。
        let (root, name_prefix) = if is_draw_purpose || is_card_purpose {
            let Some(root) = self.generated_root.as_ref().or(self.upload_root.as_ref()) else {
                return http_json(500, failure("上传目录未配置", None));
            };
            (
                root,
                if is_card_purpose {
                    "card-up-"
                } else {
                    "draw-up-"
                },
            )
        } else {
            let Some(root) = self.upload_root.as_ref() else {
                return http_json(500, failure("上传目录未配置", None));
            };
            (root, "")
        };
        let header_filename = raw_headers
            .and_then(|h| h.filename.as_deref())
            .map(crate::http::percent_decode)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let filename = header_filename
            .or_else(|| {
                query_param(query, "filename")
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_default();
        if filename.is_empty() {
            return http_json(
                400,
                failure(
                    "缺少上传文件名（请通过 X-Upload-Filename 请求头传递）",
                    None,
                ),
            );
        }
        if is_draw_purpose || is_card_purpose {
            let basename = filename.rsplit(['\\', '/']).next().unwrap_or(&filename);
            let cleaned: String = basename
                .replace(['<', '>', ':', '"', '|', '?', '*'], "_")
                .chars()
                .filter(|c| !c.is_control())
                .collect();
            let ext = std::path::Path::new(&cleaned)
                .extension()
                .and_then(|v| v.to_str())
                .map(|v| format!(".{}", v.to_ascii_lowercase()))
                .unwrap_or_default();
            if is_card_purpose {
                if matches!(ext.as_str(), ".heic" | ".heif") {
                    return http_json(
                        400,
                        failure(
                            "暂不支持 HEIC/HEIF 格式，请把照片存成 JPG 再传",
                            Some(serde_json::json!({ "error_code": "card_image_unsupported" })),
                        ),
                    );
                }
                if !IMAGE_UPLOAD_SUFFIXES.contains(&ext.as_str()) {
                    return http_json(
                        400,
                        failure(
                            "读卡照片仅支持 JPG 或 PNG 格式，请把照片存成 JPG 再传",
                            Some(serde_json::json!({
                                "error_code": "card_image_unsupported",
                                "allowed": IMAGE_UPLOAD_SUFFIXES,
                            })),
                        ),
                    );
                }
            } else if !IMAGE_UPLOAD_SUFFIXES.contains(&ext.as_str()) {
                return http_json(
                    400,
                    failure(
                        "画板素材上传仅支持位图格式",
                        Some(serde_json::json!({ "allowed": IMAGE_UPLOAD_SUFFIXES })),
                    ),
                );
            }
        }
        self.upload_result_http_response(
            &filename,
            save_upload_bytes_with_sha_and_prefix(
                &filename,
                body,
                root,
                unix_seconds(),
                name_prefix,
            ),
        )
    }

    fn handle_draw_state(
        &self,
        method: &str,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        if !matches!(
            ctx,
            laser_contracts::CallerContext::Desktop | laser_contracts::CallerContext::Loopback
        ) {
            return http_json(403, failure("画板状态只能在本机界面访问", None));
        }
        if method == "GET" {
            return match self.read_draw_state() {
                Ok((record, exists)) => http_json(200, success(record.to_response_json(exists))),
                Err(error) => http_json(500, failure(error, None)),
            };
        }
        if method == "POST" {
            let object = match parse_json_object(body, 8 * 1024 * 1024) {
                Ok(value) => value,
                Err(error) => return http_json(400, failure(error, None)),
            };
            return match self.update_draw_state(&object) {
                Ok((record, exists)) => http_json(200, success(record.to_response_json(exists))),
                Err((status, error)) => http_json(status, failure(error, None)),
            };
        }
        http_json(405, failure("方法不支持", None))
    }
}
