//! 画板预览：光栅、描边与矢量（场景图形规划路线）三种模式。

use super::*;
use crate::sketch::{Bounds, bounds_of, touching};
use laser_contracts::geometry::Point;

#[cfg(test)]
pub(crate) fn generate_draw_artifacts(
    object: &serde_json::Map<String, serde_json::Value>,
    generated_root: Option<&std::path::Path>,
    library: &laser_contracts::MaterialLibrary,
    default_route: crate::engrave_route::EngraveRoute,
    known_air: laser_contracts::AirAssistCapability,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let resolved = ResolvedMaterialLibrary::from_library(std::sync::Arc::new(library.clone()));
    generate_draw_artifacts_with_caches(
        object,
        generated_root,
        DrawMaterialLibraries {
            general: &resolved,
            photo: &resolved,
        },
        default_route,
        known_air,
        GenerationCaches::default(),
    )
    .map(|generated| generated.artifacts)
}

/// 解析画板图像输入：兼容内联 `*_data_url`（Base64）与经 `/api/upload/raw` 上传后的受控文件引用 `*_file`。
/// 文件引用严格限制在允许目录内、白名单位图后缀（拒 `.svg`）且上限 20 MiB。
pub(super) fn resolve_draw_image_bytes(
    object: &serde_json::Map<String, serde_json::Value>,
    data_url_key: &str,
    file_key: &str,
    generated_root: Option<&std::path::Path>,
    allowed_roots: &[std::path::PathBuf],
) -> Result<Vec<u8>, String> {
    let data_url = object
        .get(data_url_key)
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let file_ref = object
        .get(file_key)
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (data_url, file_ref) {
        (Some(_), Some(_)) => Err(format!("{data_url_key} 与 {file_key} 不能同时提供")),
        (Some(raw), None) => {
            let data_part = raw.split_once(',').map_or(raw, |(_, b64)| b64);
            base64::engine::general_purpose::STANDARD
                .decode(data_part.trim())
                .map_err(|e| format!("Base64 解码失败: {e}"))
        }
        (None, Some(file)) => {
            read_draw_image_file_ref(file, file_key, generated_root, allowed_roots)
        }
        (None, None) => Err(format!("{data_url_key} 不能为空")),
    }
}

pub(super) fn read_draw_image_file_ref(
    file: &str,
    field: &str,
    generated_root: Option<&std::path::Path>,
    allowed_roots: &[std::path::PathBuf],
) -> Result<Vec<u8>, String> {
    let req_path = std::path::Path::new(file);
    let suffix = req_path
        .extension()
        .and_then(|v| v.to_str())
        .map(|v| format!(".{}", v.to_ascii_lowercase()))
        .unwrap_or_default();
    if !crate::files::IMAGE_UPLOAD_SUFFIXES.contains(&suffix.as_str()) {
        return Err(format!("{field} 仅支持已上传位图文件（不支持 {suffix}）"));
    }
    let mut roots = allowed_roots.to_vec();
    if let Some(gen_root) = generated_root
        && !roots.iter().any(|r| r == gen_root)
    {
        roots.push(gen_root.to_path_buf());
    }
    let resolved = resolve_preview_file(req_path, &roots)
        .map_err(|_| format!("{field} 指向的图片文件不存在或不在允许目录内"))?;
    let meta =
        std::fs::metadata(&resolved).map_err(|_| format!("{field} 指向的图片文件不可读取"))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(format!("{field} 指向的图片文件为空"));
    }
    if meta.len() > 20 * 1024 * 1024 {
        return Err(format!("{field} 指向的图片文件超出 20MB 限制"));
    }
    std::fs::read(&resolved).map_err(|e| format!("读取 {field} 失败: {e}"))
}

pub(crate) fn generate_draw_artifacts_with_caches(
    object: &serde_json::Map<String, serde_json::Value>,
    generated_root: Option<&std::path::Path>,
    materials: DrawMaterialLibraries<'_>,
    // 全局雕刻路线（r45）：请求没写 `mode` 时，矢量 → vector，转图片 → raster
    default_route: crate::engrave_route::EngraveRoute,
    known_air: laser_contracts::AirAssistCapability,
    caches: GenerationCaches<'_>,
) -> Result<GeneratedArtifacts, String> {
    let defer_gcode = parse_defer_gcode(object)?;
    if object.get("layers").is_some_and(|v| !v.is_null()) {
        return super::draw_layers::generate_draw_layers_artifacts(
            object,
            generated_root,
            materials,
            known_air,
            caches,
        )
        .map(|artifacts| GeneratedArtifacts {
            artifacts,
            pending_gcode: None,
        });
    }
    // 2026-11-16：工时按机器加速度估算（请求 `machine_motion`，缺省按默认值）
    let motion = parse_machine_motion(object)?;
    let origin = parse_pattern_origin(object)?;
    let has_image_data_url = object
        .get("image_data_url")
        .and_then(|value| value.as_str())
        .is_some_and(|s| !s.trim().is_empty());
    let has_image_file = object
        .get("image_file")
        .and_then(|value| value.as_str())
        .is_some_and(|s| !s.trim().is_empty());
    if !has_image_data_url && !has_image_file {
        return Err("image_data_url 不能为空".into());
    }
    if has_image_data_url && has_image_file {
        return Err("image_data_url 与 image_file 不能同时提供".into());
    }
    let material = object
        .get("material")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    validate_material_safety(material)?;
    let thickness = parse_float(object.get("thickness_mm"), "thickness_mm", 0.0)
        .map_err(|_| "thickness_mm 必须是大于 0 的数字")?;
    if material.is_empty() || !thickness.is_finite() || thickness <= 0.0 {
        return Err("thickness_mm 必须是大于 0 的数字".into());
    }

    let requested_mode =
        object
            .get("mode")
            .and_then(|v| v.as_str())
            .unwrap_or(match default_route {
                crate::engrave_route::EngraveRoute::Vector => "vector",
                crate::engrave_route::EngraveRoute::Image => "raster",
            });
    if !matches!(requested_mode, "vector" | "raster" | "outline") {
        return Err(format!(
            "mode 只能是 vector / raster / outline，收到 {requested_mode}"
        ));
    }
    // 2026-11-16：矢量模式直接用画板里的图形规划路线；场景里有插入的图片（矢量刻不了）或没带场景时改用光栅
    // 同日：`selected_element_ids` 只刻选中的图形（对齐 LightBurn“只加工选中图形”，不用选区原点）：
    // 排版仍按整幅画计算，选中的部分刻在它在整幅画里的位置，补刻 / 重刻能对上
    let selection: Option<std::collections::HashSet<String>> =
        match object.get("selected_element_ids") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::Array(ids)) => {
                let ids: Option<std::collections::HashSet<String>> = ids
                    .iter()
                    .map(|id| {
                        id.as_str()
                            .filter(|s| !s.is_empty() && s.len() <= 128)
                            .map(str::to_owned)
                    })
                    .collect();
                match ids {
                    Some(ids) if !ids.is_empty() && ids.len() <= 10_000 => Some(ids),
                    _ => return Err("selected_element_ids 必须是 1 ~ 10000 个非空字符串".into()),
                }
            }
            Some(_) => return Err("selected_element_ids 必须是字符串数组".into()),
        };
    if selection.is_some() && requested_mode != "vector" {
        return Err("只刻选中的图形需要“矢量”生成策略".into());
    }
    // 矢量刻法（r46）：按画布颜色（默认）/ 轮廓 / 填充
    let vector_style =
        crate::sketch::VectorStyle::parse(object.get("vector_style").and_then(|v| v.as_str()))?;
    // 切割（r47）：只在矢量刻法选“切割”时；其余画板任务都是雕刻，带切割设置直接拒绝
    let is_cut = requested_mode == "vector" && vector_style == crate::sketch::VectorStyle::Cut;
    if !is_cut
        && !matches!(
            object.get("cut_options"),
            None | Some(serde_json::Value::Null)
        )
    {
        return Err("cut_options（切割设置）只用于画板矢量刻法“切割”或工作台文字的外框切割".into());
    }
    let (sketch, layout_sketch) = if requested_mode == "vector" {
        match object.get("scene_json") {
            Some(scene) => {
                let font = &laser_core::font::find_system_font_for_text;
                let full = crate::sketch::sketch_from_scene(scene, font, vector_style)?;
                match &selection {
                    Some(ids) => {
                        let picked =
                            crate::sketch::sketch_part(scene, font, vector_style, &|element| {
                                crate::sketch::is_selected(element, ids)
                            })?;
                        if picked.has_image {
                            return Err("选中的图形里有插入的图片，矢量刻不了；请取消选中图片或改用光栅刻整幅".into());
                        }
                        if picked.is_empty() {
                            return Err(
                                "选中的图形里没有可刻的线条或填充（白色和透明的都不刻）".into()
                            );
                        }
                        (Some(picked), Some(full))
                    }
                    None => (Some(full), None),
                }
            }
            None if selection.is_some() => {
                return Err("只刻选中的图形需要画板场景数据".into());
            }
            None => (None, None),
        }
    } else {
        (None, None)
    };
    let vector_fallback = match (&sketch, requested_mode) {
        (_, mode) if mode != "vector" => None,
        (None, _) => Some("没有收到画板的矢量数据，已按光栅生成"),
        (Some(sketch), _) if sketch.has_image => {
            if is_cut {
                return Err(
                    "画板里有插入的图片，矢量切割无法处理位图；请先移除图片或切换为雕刻刻法".into(),
                );
            }
            Some("画板里有插入的图片，矢量模式刻不了图片，已按光栅生成")
        }
        (Some(sketch), _) if sketch.is_empty() => {
            return Err("画板里没有可刻的图形（白色和透明的都不刻）".into());
        }
        _ => None,
    };
    let mode = if requested_mode == "vector" && vector_fallback.is_some() {
        "raster"
    } else {
        requested_mode
    };
    // 矢量走线与轮廓描边用同一档材料参数；矢量“填充”刻法用填充（光栅）参数，同工作台文字实心填充（r46）
    let recommend_mode = match mode {
        "vector" if vector_style == crate::sketch::VectorStyle::Fill => "raster",
        "vector" => "outline",
        other => other,
    };

    let image_bytes = resolve_draw_image_bytes(
        object,
        "image_data_url",
        "image_file",
        generated_root,
        caches.image_roots,
    )?;

    let raw_sha256 = crate::sha256_bytes(&image_bytes);
    let fingerprint = hex::encode(raw_sha256);

    let root = generated_root.ok_or("生成目录未配置")?;
    std::fs::create_dir_all(root).map_err(|error| error.to_string())?;

    let id = next_artifact_id("draw");

    let img_name = format!("draw-src-{}.png", &fingerprint[..24]);
    let image_path = root.join(&img_name);
    crate::files::write_content_addressed_file(&image_path, &image_bytes)?;

    let scene_name = if let Some(scene) = object.get("scene_json") {
        let scene_path = root.join(format!("{id}.scene.json"));
        let scene_bytes = serde_json::to_vec_pretty(scene).map_err(|e| e.to_string())?;
        std::fs::write(&scene_path, scene_bytes).map_err(|error| error.to_string())?;
        format!("{id}.scene.json")
    } else {
        String::new()
    };

    // 纯矢量模式只需读图头宽高做比例换算，不解压缩整图也不跑 flatten_on_white（P0）；
    // 光栅与轮廓模式走 Stage 0 DAG 缓存，重复调参免重解码
    let (img_w, img_h, stage0) = if mode == "vector" {
        let (w, h) = decode_image_dimensions(&image_bytes)?;
        (w, h, None)
    } else {
        let (_, entry) =
            super::image_upload::resolve_stage0_for_bytes(&image_bytes, caches.raster_dag)?;
        (
            entry.flat_luma.width as u32,
            entry.flat_luma.height as u32,
            Some(entry),
        )
    };
    if img_w == 0 || img_h == 0 {
        return Err("图像尺寸为 0".into());
    }

    let active_materials = if mode == "raster" {
        materials.photo
    } else {
        materials.general
    };
    let (recommendation, rec_origin) = match active_materials.recommend(
        material,
        thickness,
        if is_cut { "cut" } else { "engrave" },
        if is_cut { None } else { Some(recommend_mode) },
        1000.0,
    ) {
        Some((rec, origin)) => (Some(rec), origin),
        None => (None, None),
    };
    // 切割必须有该厚度的切割参数，不能拿默认值去切
    if is_cut && recommendation.is_none() {
        return Err(format!(
            "材料库里还没有「{material} {thickness}mm」的切割参数，请先在材料实验室做切割标定并保存"
        ));
    }
    let power = recommendation
        .as_ref()
        .map(|r| r.params.laser_max_power)
        .unwrap_or(400);
    let feed_rate = recommendation
        .as_ref()
        .map(|r| r.params.feed_rate)
        .unwrap_or(1500);
    let rec_passes = recommendation
        .as_ref()
        .map(|r| r.params.passes.clamp(1, 5) as u32)
        .unwrap_or(1);
    let params = feedback::generation_params(object, power as f64, feed_rate as f64, rec_passes)?;
    let power = params.power as i32;
    let feed_rate = params.feed as i32;
    // 转图片（光栅）与工作台图片同一套：过扫描按速度自动、双向扫描偏移（r45）
    let raster_scan = if mode == "raster" {
        Some(super::image_upload::raster_scan_options(
            object,
            feed_rate as f64,
            &motion,
            recommendation.as_ref(),
        )?)
    } else {
        None
    };
    let raster_overscan = raster_scan
        .as_ref()
        .map_or(IMAGE_OVERSCAN_MM, |scan| scan.options.overscan_mm);

    // 成品尺寸：填了宽 / 高按填的尺寸（锁定比例，取能放进去的最大尺寸）；都没填优先用导入比例，旧图片请求按 0.1 mm/像素。
    // 2026-11-06 起按机器幅面（默认 100 mm，请求可传 work_area_*，上限 2000 mm）而不是 400 mm 画布限制；光栅模式宽度另留两侧过扫描
    let (area_w, area_h) = (
        parse_work_area_mm(object.get("work_area_width_mm"), "work_area_width_mm")?,
        parse_work_area_mm(object.get("work_area_height_mm"), "work_area_height_mm")?,
    );
    let usable_w = if mode == "outline" || mode == "vector" {
        area_w
    } else {
        area_w - 2.0 * raster_overscan
    };
    let width_given = optional_positive_mm(object.get("width_mm"), "width_mm")?;
    let height_given = optional_positive_mm(object.get("height_mm"), "height_mm")?;
    let image_frame = parse_image_frame(object)?;
    let native_mm = if let Some((w, h)) = image_frame
        && mode != "vector"
        && width_given.is_none()
        && height_given.is_none()
    {
        // 矢量回退已解析过场景，直接复用；其余图片路径只读比例。
        let unit = if let Some(sketch) = &sketch {
            sketch.vector_unit_mm
        } else {
            let parsed;
            let scene = match object.get("scene_json") {
                Some(serde_json::Value::String(raw)) => {
                    parsed = serde_json::from_str(raw)
                        .map_err(|e| format!("scene_json 解析失败: {e}"))?;
                    &parsed
                }
                Some(scene) => scene,
                None => &serde_json::Value::Null,
            };
            let elements = scene.get("elements").unwrap_or(scene).as_array();
            crate::sketch::imported_unit_mm(elements.map_or(&[], Vec::as_slice))?
        };
        unit.map(|u| (w * u, h * u))
    } else {
        None
    };
    let (mut width_mm, mut height_mm, mut draw_auto_fitted) = draw_target_size_mm(
        (img_w, img_h),
        native_mm,
        width_given,
        height_given,
        (usable_w, area_h),
        (area_w, area_h),
    )?;
    // 原尺寸排版结果（r70）：None = 没用；Some(false) = 1:1；Some(true) = 超出幅面已等比缩小
    let mut native_layout = native_mm.map(|_| draw_auto_fitted);
    let mut path_preview_name = format!("{id}.path.png");
    let fill_spacing = recommendation
        .as_ref()
        .map(|r| r.params.pixel_size_mm)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(DRAW_PIXEL_MM);
    let mut path_optimization = None;
    let mut vector_details = None;
    let mut raster_details = None;
    let mut cut_json = None;
    let mut precomputed_twin_bundle: Option<Vec<u8>> = None;
    let mut deferred_gcode: Option<laser_core::gcode::DeferredRasterGcode> = None;
    let mut raster_pattern_size: Option<(f64, f64)> = None;
    let (sync_gcode, estimate, burn_hull, reported_lines) = if let (Some(sketch), "vector") =
        (&sketch, mode)
    {
        let (fill_request, fill_from_material) = merge_layer_options(
            object.get("fill_options"),
            recommendation.as_ref().and_then(|r| {
                r.params
                    .layer_options(laser_contracts::MATERIAL_FILL_OPTIONS_KEY)
            }),
            laser_contracts::MATERIAL_FILL_OPTION_KEYS,
        );
        let mut fill = parse_fill_options(
            fill_request.as_ref(),
            feed_rate as f64,
            motion.overscan_accel(),
        )?;
        fill.from_material = fill_from_material;
        // 切割设置（r47）：请求没写的键取材料库切割条目随材料保存的值，同工作台文字外框切割
        let cut_setup = if is_cut {
            let (request, from_material) = merge_layer_options(
                object.get("cut_options"),
                recommendation.as_ref().and_then(|r| {
                    r.params
                        .layer_options(laser_contracts::MATERIAL_CUT_OPTIONS_KEY)
                }),
                laser_contracts::MATERIAL_CUT_OPTION_KEYS,
            );
            Some((parse_cut_options(request.as_ref())?, from_material))
        } else {
            None
        };
        let layout = layout_sketch.as_ref().unwrap_or(sketch);
        // 原尺寸（r70）：画板里有导入的 SVG / DXF 且宽、高都没填时，按导入比例 1:1，超出幅面等比缩小
        let native = (width_given.is_none() && height_given.is_none())
            .then_some(layout.vector_unit_mm)
            .flatten()
            .map(|unit| (unit, (area_w, area_h)));
        let writer = laser_core::gcode::WriterOptions {
            width_mm,
            height_mm,
            power,
            feed_rate,
            auto_close: false,
            laser_mode: "M4",
            power_scale: None,
        };
        let (engraved, cut_report, native_size) = plan_sketch(
            sketch,
            layout,
            &writer,
            &motion.profile,
            laser_core::vector_plan::FillOptions {
                spacing: fill_spacing,
                ..fill.options
            },
            &parse_path_options(object)?,
            cut_setup.as_ref().map(|(cut, _)| cut),
            native,
        )?;
        let planned = engraved.planned;
        if let Some((w, h, shrunk)) = native_size {
            (width_mm, height_mm) = (w, h);
            draw_auto_fitted = shrunk;
            native_layout = Some(shrunk);
        }
        if let Some((cut, from_material)) = &cut_setup {
            cut_json = Some(cut_options_json(cut, cut_report.as_ref(), from_material));
        }
        path_optimization = Some(planned.stats.clone());
        vector_details = Some((
            sketch
                .has_fills()
                .then(|| fill_options_json(&engraved.options, &fill, &engraved.candidates)),
            planned.removed_duplicates,
        ));
        let preview_scale = (1024.0 / width_mm.max(height_mm)).max(1.0);
        let preview_rgba = laser_core::gcode::preview_outline_rgba_with_options(
            &planned.paths,
            (width_mm * preview_scale).ceil() as u32,
            (height_mm * preview_scale).ceil() as u32,
            width_mm,
            height_mm,
            false,
        )?;
        save_fast_rgba_png(&preview_rgba, &root.join(&path_preview_name))?;
        let head_origin = pattern_head_origin(origin, width_mm, height_mm, 0.0);
        let bundle = laser_core::gcode::write_steps_with_analysis_at_head(
            &planned.steps,
            &laser_core::gcode::WriterOptions {
                width_mm,
                height_mm,
                ..writer
            },
            params.passes,
            head_origin,
            &motion.profile,
        )?;
        (
            Some(bundle.gcode),
            bundle.time_estimate,
            bundle.burn_hull,
            bundle.gcode_lines,
        )
    } else if mode == "outline" {
        // 轮廓雕刻：深色区域描边（与 Python 版相同的灰度描摹、简化与点数预算），按成品尺寸缩放
        let stage0 = stage0.as_ref().expect("非矢量模式已解码并合成灰度图");
        let simplify_factor = parse_float(
            object.get("vector_simplify_factor"),
            "vector_simplify_factor",
            3.0,
        )?;
        if !(0.25..=8.0).contains(&simplify_factor) {
            return Err("vector_simplify_factor 必须在 0.25 ~ 8 之间".into());
        }
        let traced = laser_core::trace::trace_grayscale_flat(
            &stage0.flat_luma.data,
            img_w as usize,
            img_h as usize,
            &laser_core::trace::TraceOptions {
                size_mm: width_mm.max(height_mm),
                width_mm: Some(width_mm),
                height_mm: Some(height_mm),
                lock_aspect_ratio: true,
                work_area_width_mm: area_w,
                work_area_height_mm: area_h,
                simplify_factor,
            },
        )
        .map_err(|e| e.to_string())?;
        if traced.paths.is_empty() {
            return Err("画板里没有可描边的深色图形，请改用光栅雕刻或加深线条".into());
        }
        let optimized =
            laser_core::path_opt::optimize_with_threshold(&traced.paths, width_mm.max(height_mm))
                .map_err(|e| e.to_string())?;
        let preview_scale = (1024.0 / width_mm.max(height_mm)).max(1.0);
        let outline_rgba = laser_core::gcode::preview_outline_rgba(
            &optimized.paths,
            (width_mm * preview_scale).ceil() as u32,
            (height_mm * preview_scale).ceil() as u32,
            width_mm,
            height_mm,
        )?;
        save_fast_rgba_png(&outline_rgba, &root.join(&path_preview_name))?;
        let head_origin = pattern_head_origin(origin, width_mm, height_mm, 0.0);
        let bundle = laser_core::gcode::write_outline_with_analysis_at_head(
            &optimized.paths,
            &laser_core::gcode::WriterOptions {
                width_mm,
                height_mm,
                power,
                feed_rate,
                auto_close: true,
                laser_mode: "M4",
                power_scale: None,
            },
            params.passes,
            head_origin,
            &motion.profile,
        )?;
        (
            Some(bundle.gcode),
            bundle.time_estimate,
            bundle.burn_hull,
            bundle.gcode_lines,
        )
    } else {
        // 转图片（2026-11-17 技术书 r45，与工作台图片同一套引擎）：按材料线距（可乘 line_interval_scale）重采样到
        // 成品尺寸，图片模式默认自动识别（画板线稿多为 Otsu 阈值，也可选 Jarvis 等抖动、灰度变功率），
        // 过扫描按速度自动、双向扫描偏移
        let scan = raster_scan.as_ref().expect("光栅模式已解析扫描设置");
        let number = |key: &str| crate::http::parse_optional_float(object.get(key), key);
        let machine_midtone_gamma = rec_origin.and_then(|o| o.midtone_gamma);
        let extras =
            super::image_upload::ImageModeExtras::parse(object, &number, machine_midtone_gamma)?;
        if extras.pass_through {
            return Err("画板转图片不支持直通（pass_through），请去掉".into());
        }
        let interval_scale = number("line_interval_scale")?;
        if let Some(scale) = interval_scale
            && !(0.5..=3.0).contains(&scale)
        {
            return Err("line_interval_scale（行间距倍数）须在 0.5 ~ 3 之间".into());
        }
        let threshold = match number("threshold")? {
            None => None,
            Some(v) if (0.0..=255.0).contains(&v) => Some(v.round() as u8),
            Some(_) => return Err("threshold 必须在 0 ~ 255 之间".into()),
        };
        let raster_options = laser_core::image_job::ImageRasterOptions {
            pixel_size_mm: fill_spacing * interval_scale.unwrap_or(1.0),
            width_mm: Some(width_mm),
            height_mm: Some(height_mm),
            work_area_width_mm: area_w,
            work_area_height_mm: area_h,
            scan_overscan_mm: scan.options.overscan_mm,
            mode: laser_core::image_job::ToneMode::parse(
                object.get("image_mode").and_then(|v| v.as_str()),
            )?,
            threshold,
            negative: extras.negative,
            halftone_cell_mm: extras.halftone_cell_mm,
            halftone_angle_deg: extras.halftone_angle_deg,
            gray_levels: extras.gray_levels,
            pass_through: false,
            midtone_gamma: extras.midtone_gamma,
        };
        let stage0 = stage0.as_ref().expect("光栅模式已解码并合成灰度图");
        let (spec, stage2) = super::image_upload::resolve_stage2_raster(
            raw_sha256,
            stage0,
            &raster_options,
            caches.raster_dag,
        )?;
        path_preview_name = stage2.preview_png_name.clone();
        crate::files::write_content_addressed_file(
            &root.join(&path_preview_name),
            &stage2.preview_png,
        )?;
        raster_pattern_size = Some((spec.width_mm, spec.height_mm));
        let head_origin = pattern_head_origin(
            origin,
            spec.width_mm,
            spec.height_mm,
            scan.options.overscan_mm,
        );
        let write_params = super::image_upload::RasterWriteParams {
            extras: &extras,
            scan,
            material,
            power,
            feed_rate,
            passes: params.passes,
            work_area: (area_w, area_h),
            origin_offset_mm: (0.0, 0.0),
            head_origin,
        };
        if defer_gcode {
            let (mut deferred, gray_power) = super::image_upload::prepare_stage2_raster_deferred(
                &spec,
                &stage2,
                &write_params,
                &motion.profile,
            )?;
            let meta = super::image_upload::RasterFieldMeta::from_stage2(&spec, &stage2, &extras);
            raster_details = Some((meta, extras, gray_power, interval_scale));
            precomputed_twin_bundle = deferred.twin_bundle.take();
            let est = deferred.time_estimate.clone();
            let hull = deferred.burn_hull.clone();
            let total_lines = deferred.total_lines;
            deferred_gcode = Some(deferred);
            (None, est, hull, total_lines)
        } else {
            let (bundle, gray_power) = super::image_upload::write_stage2_raster_with_analysis(
                &spec,
                &stage2,
                &write_params,
                &motion.profile,
            )?;
            let meta = super::image_upload::RasterFieldMeta::from_stage2(&spec, &stage2, &extras);
            raster_details = Some((meta, extras, gray_power, interval_scale));
            precomputed_twin_bundle = bundle.twin_bundle;
            (
                Some(bundle.gcode),
                bundle.time_estimate,
                bundle.burn_hull,
                bundle.gcode_lines,
            )
        }
    };

    let gcode_name = format!("{id}.gcode");
    let gcode_path = root.join(&gcode_name);
    let frame_hull_val = frame_hull_points_json(burn_hull.as_deref());
    let (gcode_lines, gcode_bytes_len, gcode_sha, pending_gcode) =
        if let Some(deferred) = deferred_gcode {
            if let (Some(cache), Some(twin_bytes)) = (caches.twin_bundle, precomputed_twin_bundle) {
                cache.insert_pending(gcode_name.clone(), 1000.0, twin_bytes);
            }
            let pending = crate::gcode_materializer::PendingGcodeJob {
                deferred,
                gcode_path,
                gcode_file: gcode_name.clone(),
                source_key: format!("draw:{}", &fingerprint[..24]),
                generation_seq: 0,
                material: material.to_owned(),
                thickness_mm: thickness,
                air_assist_notice: None,
                air_assist: None,
                is_draw: true,
            };
            (reported_lines, None, None, Some(pending))
        } else {
            let gcode_str = sync_gcode.expect("同步画板路径已产出 G-code");
            crate::files::write_file_atomic(&gcode_path, gcode_str.as_bytes())?;
            let gcode_lines = reported_lines;
            let gcode_sha = crate::sha256_hex(gcode_str.as_bytes());
            if let (Some(cache), Some(twin_bytes)) = (caches.twin_bundle, precomputed_twin_bundle) {
                cache.insert(
                    gcode_name.clone(),
                    gcode_sha.clone(),
                    1000.0,
                    twin_bytes,
                    true,
                );
            }
            (gcode_lines, Some(gcode_str.len()), Some(gcode_sha), None)
        };

    let mut res_map = serde_json::Map::new();
    res_map.insert("actual_params".into(), params.json());
    res_map.insert("image_file".into(), serde_json::Value::String(img_name));
    res_map.insert("gcode_file".into(), serde_json::Value::String(gcode_name));
    if let Some(sha) = gcode_sha {
        res_map.insert("gcode_sha256".into(), serde_json::Value::String(sha));
    } else {
        res_map.insert("gcode_materializing".into(), serde_json::json!(true));
    }
    res_map.insert("gcode_lines".into(), serde_json::json!(gcode_lines));
    if let Some(bytes_len) = gcode_bytes_len {
        res_map.insert("gcode_bytes".into(), serde_json::json!(bytes_len));
    }
    res_map.insert("scene_file".into(), serde_json::Value::String(scene_name));
    res_map.insert(
        "path_preview_file".into(),
        serde_json::Value::String(path_preview_name),
    );
    res_map.insert(
        "material".into(),
        serde_json::Value::String(material.to_string()),
    );
    res_map.insert("thickness_mm".into(), serde_json::json!(thickness));
    res_map.insert("width_mm".into(), serde_json::json!(width_mm));
    res_map.insert("height_mm".into(), serde_json::json!(height_mm));
    res_map.insert("auto_fitted".into(), serde_json::json!(draw_auto_fitted));
    if let Some(shrunk) = native_layout {
        res_map.insert("native_size".into(), serde_json::json!(true));
        res_map.insert(
            "fit_note".into(),
            serde_json::json!(if shrunk {
                format!(
                    "导入图形按原尺寸会超出机器幅面，已等比缩小到 {width_mm:.1} × {height_mm:.1} mm（四周留了余量，没有拉满行程）"
                )
            } else {
                format!(
                    "宽 / 高留空：导入图形按原尺寸 1:1 输出，成品 {width_mm:.1} × {height_mm:.1} mm"
                )
            }),
        );
    } else if draw_auto_fitted {
        res_map.insert(
            "fit_note".into(),
            serde_json::json!(format!(
                "画板按 0.1 mm/像素会超出机器幅面，已等比缩小到 {width_mm:.1} × {height_mm:.1} mm（四周留了余量，没有拉满行程）"
            )),
        );
    }
    res_map.insert("mode".into(), serde_json::Value::String(mode.to_string()));
    if let Some(note) = vector_fallback {
        res_map.insert("vector_note".into(), serde_json::json!(note));
    }
    if let (Some(ids), "vector") = (&selection, mode) {
        res_map.insert("selected_only".into(), serde_json::json!(true));
        res_map.insert(
            "selection_note".into(),
            serde_json::json!(format!("只刻选中的 {} 个图形，位置与整幅画一致", ids.len())),
        );
    }
    if let Some(stats) = path_optimization {
        res_map.insert("path_optimization".into(), serde_json::json!(stats));
    }
    if let Some((fill, removed)) = vector_details {
        res_map.insert("fill_options".into(), serde_json::json!(fill));
        res_map.insert("removed_duplicates".into(), serde_json::json!(removed));
    }
    if let (Some((meta, extras, gray_power, interval_scale)), Some(scan)) =
        (&raster_details, &raster_scan)
    {
        if let Some(scale) = interval_scale {
            res_map.insert("line_interval_scale".into(), serde_json::json!(scale));
        }
        super::image_upload::insert_raster_fields_meta(
            &mut res_map,
            meta,
            extras,
            scan,
            *gray_power,
        );
    }
    if mode == "vector" {
        res_map.insert(
            "vector_style".into(),
            serde_json::json!(vector_style.as_str()),
        );
    }
    res_map.insert(
        "laser_mode".into(),
        serde_json::json!(if is_cut { "cut" } else { "engrave" }),
    );
    if let Some(cut) = cut_json {
        res_map.insert("cut_options".into(), cut);
    }
    res_map.insert(
        "engrave_route".into(),
        serde_json::json!(if mode == "vector" { "vector" } else { "image" }),
    );
    res_map.insert("origin".into(), serde_json::json!(origin.as_str()));
    res_map.insert(
        "origin_note".into(),
        serde_json::json!(match origin {
            laser_core::engine::TextOrigin::Center => "开刻前把激光头移到图案中心",
            laser_core::engine::TextOrigin::LowerLeft => "开刻前把激光头移到图案左下角",
        }),
    );
    let (frame_w, frame_h) = match (origin, raster_pattern_size) {
        (laser_core::engine::TextOrigin::Center, Some(size)) => size,
        _ => (width_mm, height_mm),
    };
    let lower_left_extra_x = if mode == "outline" || mode == "vector" {
        0.0
    } else {
        2.0 * raster_overscan
    };
    res_map.insert(
        "frame_mm".into(),
        pattern_frame_mm(origin, frame_w, frame_h, lower_left_extra_x),
    );
    res_map.insert("frame_hull_mm".into(), frame_hull_val);
    res_map.insert(
        "time_estimate".into(),
        time_estimate_json(&estimate, &motion),
    );
    let speed_warning = if is_cut {
        cut_feed_exceeds_max_rate_warning(params.feed, &motion)
    } else {
        feed_exceeds_max_rate_warning(params.feed, &motion)
    };
    let mut warnings: Vec<String> = speed_warning.into_iter().collect();
    if raster_details.is_some()
        && let Some((warning, limit_meta)) = crate::link_capacity::evaluate_raster_link_warning(
            object,
            params.feed,
            gcode_lines,
            estimate.estimated_seconds,
        )
    {
        warnings.push(warning);
        res_map.insert("link_feed_limit".into(), limit_meta);
    }
    if !warnings.is_empty() {
        res_map.insert("warnings".into(), serde_json::json!(warnings));
    }
    if let Some(param_source) = active_materials.param_source_json(rec_origin) {
        res_map.insert("param_source".into(), param_source);
    }
    res_map.insert("fingerprint".into(), serde_json::Value::String(fingerprint));

    Ok(GeneratedArtifacts {
        artifacts: res_map,
        pending_gcode,
    })
}

/// 画板矢量几何换算到成品尺寸（毫米，y 向下、左下角为激光头起点）并规划路线：
/// 先把有填充色的图形与文字扫描填满，再从填充结束处描所有轮廓与笔画（同 LightBurn 先 Fill 层后 Line 层）。
/// 留边与光栅导出一致（四周 16 个画板单位），等比放进成品尺寸并居中；有填充时四周再让出过扫描的距离，
/// 关光滑行也不越出成品范围（激光头起点在左下角，不往负方向走）。
/// 原尺寸排版的实际成品（2026-11-26 r70）：`(宽 mm, 高 mm, 是否因超出幅面等比缩小)`；没用原尺寸时为 `None`。
pub(super) type NativeSize = Option<(f64, f64, bool)>;

/// 画板坐标（y 向下）到成品毫米坐标（y 向下）的统一排版映射，单模式与多图层共用。
pub(super) struct LayoutTransform {
    pub bounds: (f64, f64, f64, f64),
    pub padding: f64,
    pub scale: f64,
    pub ox: f64,
    pub oy: f64,
    pub height_mm: f64,
    pub native_size: NativeSize,
}

impl LayoutTransform {
    pub fn compute(
        bounds: (f64, f64, f64, f64),
        (reach_x, reach_y): (f64, f64),
        width_mm: f64,
        height_mm: f64,
        native: Option<(f64, (f64, f64))>,
    ) -> Result<Self, String> {
        const PADDING: f64 = 16.0;
        let (x0, y0, x1, y1) = bounds;
        let padding = if native.is_some() { 0.0 } else { PADDING };
        let (frame_w, frame_h) = ((x1 - x0) + 2.0 * padding, (y1 - y0) + 2.0 * padding);
        let (width_mm, height_mm, scale, native_size) = match native {
            Some((unit, (area_w, area_h))) => {
                let (need_w, need_h) = (
                    frame_w * unit + 2.0 * reach_x,
                    frame_h * unit + 2.0 * reach_y,
                );
                if need_w <= area_w + 1e-9 && need_h <= area_h + 1e-9 {
                    (need_w, need_h, unit, Some(false))
                } else {
                    // 超出幅面：整体等比缩小到放得下（过扫描 / 引线余量不缩），且不拉满行程，四周各留余量（r71）
                    let axis = |avail: f64, frame: f64| {
                        if frame > 1e-9 {
                            avail / frame
                        } else {
                            f64::INFINITY
                        }
                    };
                    let room = |area: f64, reach: f64| {
                        (area - 2.0 * super::auto_fit_margin_mm(area)).max(area * 0.5) - 2.0 * reach
                    };
                    let s = axis(room(area_w, reach_x), frame_w)
                        .min(axis(room(area_h, reach_y), frame_h))
                        .min(unit);
                    if !s.is_finite() || s <= 0.0 {
                        return Err(
                            "机器幅面放不下过扫描 / 引线余量，请调小过扫描或换大幅面".into()
                        );
                    }
                    (
                        frame_w * s + 2.0 * reach_x,
                        frame_h * s + 2.0 * reach_y,
                        s,
                        Some(true),
                    )
                }
            }
            None => {
                let (inner_w, inner_h) = (width_mm - 2.0 * reach_x, height_mm - 2.0 * reach_y);
                if inner_w <= 0.0 || inner_h <= 0.0 {
                    return Err("成品尺寸太小，放不下过扫描，请加大尺寸或调小过扫描".into());
                }
                let scale = (inner_w / frame_w).min(inner_h / frame_h);
                (width_mm, height_mm, scale, None)
            }
        };
        if !scale.is_finite() || scale <= 0.0 {
            return Err("画板图形尺寸无效".into());
        }
        let (ox, oy) = (
            (width_mm - frame_w * scale) / 2.0,
            (height_mm - frame_h * scale) / 2.0,
        );
        let native_size: NativeSize = native_size.map(|shrunk| (width_mm, height_mm, shrunk));
        Ok(Self {
            bounds,
            padding,
            scale,
            ox,
            oy,
            height_mm,
            native_size,
        })
    }

    pub fn point(&self, (x, y): (f64, f64)) -> (f64, f64) {
        (
            (x - self.bounds.0 + self.padding) * self.scale + self.ox,
            (y - self.bounds.1 + self.padding) * self.scale + self.oy,
        )
    }

    pub fn rect(&self, (x, y, w, h): (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
        let (x0, y0) = self.point((x, y));
        let (x1, y1) = self.point((x + w, y + h));
        (x0, y0, x1 - x0, y1 - y0)
    }
}

/// 一起填的一批图形（见 [`cluster_overlapping_fills`]）。
enum FillCluster {
    /// 不与别人重叠：第几个图形，照原轮廓填
    Single(usize),
    /// 重叠的几个图形并成的区域（`members` 为参与合并的填充组序号）
    Merged {
        members: Vec<usize>,
        shapes: Vec<laser_core::polygon::Shape>,
    },
}

/// 并查集：`root[i]` 总是指向本批里序号最小的图形。
fn root_of(root: &mut [usize], mut i: usize) -> usize {
    while root[i] != i {
        root[i] = root[root[i]];
        i = root[i];
    }
    i
}

/// 把 `batch` 里互相重叠的图形并成一组：对半分，两半各自查，再查两半之间。
fn join_overlaps_within(
    regions: &[Vec<laser_core::polygon::Shape>],
    batch: &[usize],
    root: &mut [usize],
) {
    if batch.len() > 1 {
        let (a, b) = batch.split_at(batch.len() / 2);
        join_overlaps_within(regions, a, root);
        join_overlaps_within(regions, b, root);
        join_overlaps_between(regions, a, b, root);
    }
}

/// 两批图形整批求一次交，有公共面积才继续对半细分。几千条互不相碰的细斜线外接框全都相交，
/// 逐对查要几十秒，整批查只要一次。
fn join_overlaps_between(
    regions: &[Vec<laser_core::polygon::Shape>],
    a: &[usize],
    b: &[usize],
    root: &mut [usize],
) {
    let first = root_of(root, a[0]);
    if a.iter().chain(b).all(|&i| root_of(root, i) == first) {
        return;
    }
    let together = |batch: &[usize]| -> Vec<laser_core::polygon::Shape> {
        batch.iter().flat_map(|&i| regions[i].clone()).collect()
    };
    if !laser_core::polygon::overlaps(&together(a), &together(b)) {
        return;
    }
    if let ([i], [j]) = (a, b) {
        let (i, j) = (root_of(root, *i), root_of(root, *j));
        root[i.max(j)] = i.min(j);
        return;
    }
    let (long, short) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let (head, tail) = long.split_at(long.len() / 2);
    join_overlaps_between(regions, head, short, root);
    join_overlaps_between(regions, tail, short, root);
}

/// 各自填会把重叠处刻两遍（颜色变深），所以有公共面积的图形（包括一个包住另一个）先求并集再填一次。
/// `regions` 是每个图形按自己的规则整理好的区域：直接把轮廓拼在一起按奇偶规则填，重叠处会变成空白。
fn cluster_overlapping_fills(regions: &[Vec<laser_core::polygon::Shape>]) -> Vec<FillCluster> {
    use laser_core::polygon::normalize;
    use laser_core::vector_plan::FillRule;
    let left = |i: usize| -> f64 {
        let points = regions[i].iter().flatten().flatten();
        points.map(|p| p.0).fold(f64::INFINITY, f64::min)
    };
    let mut order: Vec<usize> = (0..regions.len()).collect();
    order.sort_by(|&a, &b| left(a).total_cmp(&left(b)));
    let mut root: Vec<usize> = (0..regions.len()).collect();
    join_overlaps_within(regions, &order, &mut root);
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); regions.len()];
    for i in 0..regions.len() {
        members[root_of(&mut root, i)].push(i);
    }
    members
        .into_iter()
        .filter(|batch| !batch.is_empty())
        .map(|batch| match batch[..] {
            [only] => FillCluster::Single(only),
            _ => {
                let rings: Vec<Vec<Point>> = batch
                    .iter()
                    .flat_map(|&i| regions[i].iter().flatten().cloned())
                    .collect();
                FillCluster::Merged {
                    shapes: normalize(&rings, FillRule::NonZero),
                    members: batch,
                }
            }
        })
        .collect()
}

/// 同一条描边：坐标逐位相同（填满和描边用的是同一份点，换算也相同）。
fn ring_key(ring: &[Point]) -> Vec<(u64, u64)> {
    ring.iter()
        .map(|p| (p.0.to_bits(), p.1.to_bits()))
        .collect()
}

/// 扫描填充用的描边。填充已经合并的一组图形，沿合并后的边界只描有图形要求描的部分：落在内部的边已经填满，
/// 再描就是刻第二遍；没要描边的图形和白色留白的四周不会多出线，几个图形共用的边只描一次。
fn strokes_outside_merged_fills(
    clusters: &[FillCluster],
    edges: &[Option<usize>],
    closed: &[Vec<laser_core::vector_plan::Unit>],
    open: &[laser_core::vector_plan::Unit],
) -> Vec<laser_core::vector_plan::Unit> {
    use laser_core::polygon::{Join, boundary_along, clip_all_outside, offset};
    use laser_core::vector_plan::Unit;
    // 合并求出的顶点和原来的描边有取整误差
    const SLACK_MM: f64 = 0.001;
    let merged: Vec<(&[usize], &[laser_core::polygon::Shape])> = clusters
        .iter()
        .filter_map(|cluster| match cluster {
            FillCluster::Merged { members, shapes } => Some((&members[..], &shapes[..])),
            FillCluster::Single(_) => None,
        })
        .collect();
    let cluster_of: std::collections::HashMap<usize, usize> = merged
        .iter()
        .enumerate()
        .flat_map(|(cluster, (members, _))| members.iter().map(move |&member| (member, cluster)))
        .collect();
    let mut kept = Vec::new();
    let mut outlines: Vec<Vec<Vec<Point>>> = vec![Vec::new(); merged.len()];
    for (edge, units) in edges.iter().zip(closed) {
        match edge.and_then(|group| cluster_of.get(&group)) {
            Some(&cluster) => {
                outlines[cluster].extend(units.iter().filter_map(|unit| match unit {
                    Unit::Closed(path) if path.first() != path.last() => {
                        Some(path.iter().chain(path.first()).copied().collect())
                    }
                    Unit::Closed(path) | Unit::Open(path) => Some(path.clone()),
                    Unit::Scan(_) => None,
                }))
            }
            None => kept.extend(units.iter().cloned()),
        }
    }
    for ((_, shapes), outlines) in merged.into_iter().zip(outlines) {
        if outlines.is_empty() {
            continue;
        }
        kept.extend(
            boundary_along(shapes, &outlines, SLACK_MM)
                .into_iter()
                .map(|path| {
                    if path.first() == path.last() {
                        Unit::Closed(path)
                    } else {
                        Unit::Open(path)
                    }
                }),
        );
        // 来回描出来的毛刺没有面积，不在边界上，但露在外面，照刻
        let spurs = clip_all_outside(&outlines, &offset(shapes, SLACK_MM, Join::Miter));
        kept.extend(spurs.into_iter().map(Unit::Open));
    }
    kept.extend(open.iter().cloned());
    kept
}

/// 白色区域（[`crate::sketch::Eraser`]）从它盖住的内容里扣掉。
struct Erasers<'a> {
    items: Vec<(&'a crate::sketch::Eraser, Bounds)>,
    budget: crate::sketch::CoverBudget,
    /// 已经切出多少段
    pieces: std::cell::Cell<usize>,
}

/// 白色最多把画切成多少段：再多，后面的去重与排序会算很久。与导入图形的个数上限相同。
const MAX_COVER_PIECES: usize = 20_000;

impl<'a> Erasers<'a> {
    fn new(erasers: &'a [crate::sketch::Eraser]) -> Self {
        Self {
            items: erasers
                .iter()
                .map(|eraser| (eraser, bounds_of(eraser.area.iter().flatten().flatten())))
                .collect(),
            budget: Default::default(),
            pieces: Default::default(),
        }
    }

    /// 画在第 `index` 个图形上面、外接框又碰到它的白色区域。`count` 取这类图形排在白色下面的个数。
    fn above(
        &self,
        index: usize,
        bounds: Bounds,
        count: impl Fn(&crate::sketch::Below) -> usize,
    ) -> Result<Vec<laser_core::polygon::Shape>, String> {
        let above: Vec<_> = self
            .items
            .iter()
            .filter(|(eraser, area)| count(&eraser.below) > index && touching(*area, bounds))
            .flat_map(|(eraser, _)| eraser.area.iter().cloned())
            .collect();
        self.budget.spend(&above)?;
        Ok(above)
    }

    /// 第 `index` 个图形上面最低的那块白色是第几块；两个图形相同，就是中间没有隔着白色。
    fn lowest_above(
        &self,
        index: usize,
        count: impl Fn(&crate::sketch::Below) -> usize,
    ) -> Option<usize> {
        self.items
            .iter()
            .position(|(eraser, _)| count(&eraser.below) > index)
    }

    fn count_pieces(&self, pieces: usize) -> Result<(), String> {
        self.pieces.set(self.pieces.get() + pieces);
        if self.pieces.get() > MAX_COVER_PIECES {
            return Err(crate::sketch::TOO_MANY_COVERS.into());
        }
        Ok(())
    }

    /// 线条没被盖住的部分；没碰到白色时原样返回。压在白色边上的线露着一半，照刻；但线是填充图形的边时
    /// （`fill` 是它的区域），白色从里面贴着边盖住的那一段也要去掉，否则留白的地方多出一道框。
    fn clip(
        &self,
        index: usize,
        path: &[Point],
        fill: Option<&[laser_core::polygon::Shape]>,
        whole: impl Fn(Vec<Point>) -> laser_core::vector_plan::Unit,
        count: impl Fn(&crate::sketch::Below) -> usize,
    ) -> Result<Vec<laser_core::vector_plan::Unit>, String> {
        use laser_core::polygon::{Join, clip_outside, intersection, offset, overlaps};
        use laser_core::vector_plan::Unit;
        let length = |line: &[Point]| -> f64 {
            line.windows(2)
                .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
                .sum()
        };
        // 横竖直线的外接框没有宽度，放宽一点才能碰到白色
        const SLACK_MM: f64 = 0.001;
        let (lo, hi) = bounds_of(path.iter());
        let bounds = (
            (lo.0 - SLACK_MM, lo.1 - SLACK_MM),
            (hi.0 + SLACK_MM, hi.1 + SLACK_MM),
        );
        let above = self.above(index, bounds, count)?;
        let cover = match fill {
            _ if above.is_empty() => above,
            Some(fill) if !overlaps(fill, &above) => Vec::new(),
            Some(fill) => offset(&intersection(fill, &above), SLACK_MM, Join::Miter),
            None => above,
        };
        if cover.is_empty() {
            return Ok(vec![whole(path.to_vec())]);
        }
        let parts = clip_outside(path, &cover);
        self.count_pieces(parts.len())?;
        let kept: f64 = parts.iter().map(|part| length(part)).sum();
        if (length(path) - kept).abs() < 1e-3 {
            return Ok(vec![whole(path.to_vec())]);
        }
        Ok(parts
            .into_iter()
            .filter(|part| length(part) > 1e-3)
            .map(Unit::Open)
            .collect())
    }
}

/// 先填满、再描边规划画板图形；`fill.grouping` 为 `Auto` 时按 `writer` 的速度与 `profile` 估时选填法。
/// 没有要填的图形时 `candidates` 为空、`options` 没有意义。
pub(super) fn plan_engrave(
    mm: &crate::sketch::SketchGeometry,
    start: laser_contracts::geometry::Point,
    fill: laser_core::vector_plan::FillOptions,
    path_options: &laser_core::vector_plan::PlanOptions,
    writer: &laser_core::gcode::WriterOptions,
    profile: &laser_core::gcode::MotionProfile,
) -> Result<laser_core::vector_plan::FillPlan, String> {
    use laser_core::polygon::{Shape, difference, normalize, overlaps};
    use laser_core::vector_plan::{
        FillGrouping, FillOptions, FillPlan, FillRule, Unit, contour_fill, plan_fill, plan_layers,
        scan_fill,
    };
    let groups: Vec<(&[Vec<Point>], FillRule)> = mm
        .filled_shapes
        .iter()
        .map(|shape| (std::slice::from_ref(shape), FillRule::EvenOdd))
        .chain(
            mm.filled_text
                .iter()
                .map(|glyphs| (glyphs.as_slice(), FillRule::NonZero)),
        )
        .collect();
    let finite = |points: &[Point]| points.iter().all(|p| p.0.is_finite() && p.1.is_finite());
    if !groups
        .iter()
        .flat_map(|(contours, _)| contours.iter())
        .chain(&mm.closed)
        .chain(&mm.open)
        .chain(mm.erasers.iter().flat_map(|e| e.area.iter().flatten()))
        .all(|path| finite(path))
    {
        return Err("画板图形含有无效坐标".into());
    }
    let erasers = Erasers::new(&mm.erasers);
    let whole: Vec<Vec<Shape>> = groups
        .iter()
        .map(|(contours, rule)| normalize(contours, *rule))
        .collect();
    // 每组的区域，以及有没有被白色挖掉一块（挖过的不能再照原轮廓填）
    let shapes = mm.filled_shapes.len();
    let below_group = |group: usize| {
        move |below: &crate::sketch::Below| {
            if group < shapes {
                below.filled_shapes
            } else {
                shapes + below.filled_text
            }
        }
    };
    let mut regions = Vec::with_capacity(groups.len());
    let mut erased = Vec::with_capacity(groups.len());
    for (i, region) in whole.iter().enumerate() {
        let bounds = bounds_of(groups[i].0.iter().flatten());
        let above = erasers.above(i, bounds, below_group(i))?;
        let covered = !above.is_empty() && overlaps(region, &above);
        erased.push(covered);
        regions.push(if covered {
            let left = difference(region, &above);
            erasers.count_pieces(left.len())?;
            left
        } else {
            region.clone()
        });
    }
    // 每条描边是哪组填充的边：坐标相同，而且中间没有隔着白色（白块上面另画的框不是下面那块的边）。
    // 压扁成一条线的图形没有面积可填，它的描边不算
    let mut by_ring: std::collections::HashMap<_, Vec<usize>> = std::collections::HashMap::new();
    for (i, (contours, _)) in groups.iter().enumerate() {
        if !whole[i].is_empty() {
            for ring in contours.iter() {
                by_ring.entry(ring_key(ring)).or_default().push(i);
            }
        }
    }
    let edges: Vec<Option<usize>> = mm
        .closed
        .iter()
        .enumerate()
        .map(|(i, ring)| {
            let layer = || erasers.lowest_above(i, |below| below.closed);
            by_ring
                .get(&ring_key(ring))?
                .iter()
                .copied()
                .find(|&group| {
                    !erased[group] || erasers.lowest_above(group, below_group(group)) == layer()
                })
        })
        .collect();
    let closed: Vec<Vec<Unit>> = mm
        .closed
        .iter()
        .enumerate()
        .map(|(i, ring)| {
            let fill = edges[i].map(|group| &whole[group][..]);
            erasers.clip(i, ring, fill, Unit::Closed, |below| below.closed)
        })
        .collect::<Result<_, _>>()?;
    let mut open: Vec<Unit> = Vec::new();
    for (i, line) in mm.open.iter().enumerate() {
        open.extend(erasers.clip(i, line, None, Unit::Open, |below| below.open)?);
    }
    // `skip_edges`：最外圈就是边，填满的图形不再描
    let strokes = |skip_edges: bool| -> Vec<Unit> {
        edges
            .iter()
            .zip(&closed)
            .filter(|(edge, _)| !skip_edges || edge.is_none())
            .flat_map(|(_, units)| units.iter().cloned())
            .chain(open.iter().cloned())
            .collect()
    };
    let all_strokes = strokes(false);
    if regions.iter().all(Vec::is_empty) && all_strokes.is_empty() {
        return Err("画板里要刻的图形全被白色盖住了：白色表示不刻".into());
    }
    if groups.is_empty() {
        return Ok(FillPlan {
            planned: plan_layers(vec![all_strokes], start, path_options)
                .map_err(|e| e.to_string())?,
            options: fill,
            candidates: Vec::new(),
        });
    }
    let clusters = cluster_overlapping_fills(&regions);
    let scan_strokes = strokes_outside_merged_fills(&clusters, &edges, &closed, &open);
    plan_fill(&fill, false, start, path_options, writer, profile, |fill| {
        if fill.grouping == FillGrouping::Contour {
            let areas: Vec<Shape> = clusters
                .iter()
                .flat_map(|cluster| match cluster {
                    FillCluster::Single(index) => regions[*index].iter(),
                    FillCluster::Merged { shapes, .. } => shapes.iter(),
                })
                .cloned()
                .collect();
            return Ok(vec![contour_fill(&areas, fill.spacing)?, strokes(true)]);
        }
        // 扫描角度按机器视角逆时针，画板坐标 y 向下时取反
        let options = |rule| FillOptions {
            rule,
            angle_deg: -fill.angle_deg,
            ..*fill
        };
        let mut fills = Vec::new();
        for cluster in &clusters {
            fills.extend(match cluster {
                FillCluster::Single(index) if erased[*index] => scan_fill(
                    &regions[*index]
                        .iter()
                        .flatten()
                        .cloned()
                        .collect::<Vec<_>>(),
                    &options(FillRule::NonZero),
                ),
                FillCluster::Single(index) => {
                    let (contours, rule) = groups[*index];
                    scan_fill(contours, &options(rule))
                }
                FillCluster::Merged { shapes, .. } => scan_fill(
                    &shapes.iter().flatten().cloned().collect::<Vec<_>>(),
                    &options(FillRule::NonZero),
                ),
            }?);
        }
        Ok(vec![fills, scan_strokes.clone()])
    })
    .map_err(|e| e.to_string())
}

fn plan_sketch(
    sketch: &crate::sketch::SketchGeometry,
    // 排版（缩放、居中、过扫描留边）按它算：只刻选中图形时是整幅画，否则就是 `sketch`
    layout: &crate::sketch::SketchGeometry,
    // 成品尺寸、功率与速度；用原尺寸时其中的宽高换成实际成品
    writer: &laser_core::gcode::WriterOptions,
    profile: &laser_core::gcode::MotionProfile,
    fill: laser_core::vector_plan::FillOptions,
    path_options: &laser_core::vector_plan::PlanOptions,
    // 切割刻法（r47）：先内后外切穿，切缝补偿按嵌套层数决定方向，规划后再加桥位、引线、过切
    cut: Option<&laser_core::cut::CutOptions>,
    // 原尺寸（2026-11-26 r70）：`(每画板单位 mm, 机器幅面)`；给了就忽略 `writer` 里的宽高，
    // 按这个比例 1:1 排版、不加四周留边，超出幅面时整体等比缩小
    native: Option<(f64, (f64, f64))>,
) -> Result<
    (
        laser_core::vector_plan::FillPlan,
        Option<laser_core::cut::CutReport>,
        NativeSize,
    ),
    String,
> {
    let bounds = layout.bounds().ok_or("画板里没有可刻的图形")?;
    let (reach_x, reach_y) = if let Some(cut) = cut {
        cut.validate().map_err(|e| e.to_string())?;
        let reach = if cut.is_active() {
            cut.extension_mm()
        } else {
            0.0
        };
        (reach, reach)
    } else if layout.has_fills() {
        fill.extension_mm()
    } else {
        (0.0, 0.0)
    };
    let transform = LayoutTransform::compute(
        bounds,
        (reach_x, reach_y),
        writer.width_mm,
        writer.height_mm,
        native,
    )?;
    let mm = sketch.map(|p| transform.point(p));
    let start = (0.0, transform.height_mm);
    if let Some(cut) = cut {
        let (planned, report) = plan_cut(&mm, start, path_options, cut)?;
        let plan = laser_core::vector_plan::FillPlan {
            planned,
            options: fill,
            candidates: Vec::new(),
        };
        return Ok((plan, report, transform.native_size));
    }
    // 激光头起点在左下角：y 向下坐标里是 (0, height)；规划内部自检出光总长度不变
    let writer = laser_core::gcode::WriterOptions {
        height_mm: transform.height_mm,
        ..writer.clone()
    };
    let planned = plan_engrave(&mm, start, fill, path_options, &writer, profile)?;
    Ok((planned, None, transform.native_size))
}

/// 点在多边形里（射线法，首尾点可重复）。
fn inside(p: laser_contracts::geometry::Point, ring: &[laser_contracts::geometry::Point]) -> bool {
    let n = ring.len();
    let mut hit = false;
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + 1) % n]);
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < a.0 + (p.1 - a.1) / (b.1 - a.1) * (b.0 - a.0) {
            hit = !hit;
        }
    }
    hit
}

/// 画板切割（r47）：闭合图形各自一组、同一段文字一组；每组被别的组的轮廓包了几层决定是零件外框（偶数层，
/// 切缝往外）还是孔（奇数层，切缝往孔里），切缝补偿按组做（文字组内按非零环绕合并、字里的孔自动反向）；
/// 开放线条沿线切。先内后外规划，出光长度自检后再加桥位、引线、过切（同工作台文字外框切割）。
pub(super) fn plan_cut(
    mm: &crate::sketch::SketchGeometry,
    start: laser_contracts::geometry::Point,
    path_options: &laser_core::vector_plan::PlanOptions,
    cut: &laser_core::cut::CutOptions,
) -> Result<
    (
        laser_core::vector_plan::Planned,
        Option<laser_core::cut::CutReport>,
    ),
    String,
> {
    use laser_core::vector_plan::{PlanOptions, Unit, burn_paths, plan_layers};
    let groups: Vec<Vec<Vec<laser_contracts::geometry::Point>>> = mm
        .closed
        .iter()
        .map(|ring| vec![ring.clone()])
        .chain(mm.cut_text.iter().cloned())
        .filter(|group| !group.is_empty())
        .collect();
    let mut units: Vec<Unit> = Vec::new();
    let (mut before, mut after) = (0, 0);
    for (index, group) in groups.iter().enumerate() {
        if cut.kerf_mm == 0.0 {
            units.extend(group.iter().cloned().map(Unit::Closed));
            continue;
        }
        let first = &group[0];
        let probe = if first.len() >= 2 {
            (
                (first[0].0 + first[1].0) / 2.0,
                (first[0].1 + first[1].1) / 2.0,
            )
        } else {
            first[0]
        };
        let depth: usize = groups
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != index)
            .map(|(_, other)| other.iter().filter(|ring| inside(probe, ring)).count())
            .sum();
        let kerf = if depth.is_multiple_of(2) {
            cut.kerf_mm
        } else {
            -cut.kerf_mm
        };
        let offset = laser_core::cut::offset_contours(group, kerf).map_err(|e| e.to_string())?;
        before += offset.before;
        after += offset.after;
        units.extend(offset.contours.into_iter().map(Unit::Closed));
    }
    units.extend(mm.open.iter().cloned().map(Unit::Open));
    let mut planned = plan_layers(
        vec![units],
        start,
        &PlanOptions {
            inside_first: true,
            ..*path_options
        },
    )
    .map_err(|e| e.to_string())?;
    let mut report = if cut.needs_post_processing() {
        let (steps, report) =
            laser_core::cut::apply_cut_options(&planned.steps, cut).map_err(|e| e.to_string())?;
        planned.paths = burn_paths(&steps);
        planned.steps = steps;
        report
    } else {
        laser_core::cut::CutReport::default()
    };
    if cut.kerf_mm != 0.0 {
        report.kerf_contours = Some((before, after));
    }
    if report.contours == 0 {
        report.contours = groups.iter().map(Vec::len).sum();
    }
    Ok((planned, cut.is_active().then_some(report)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sketch::SketchGeometry;
    use laser_contracts::geometry::Point;
    use laser_core::vector_plan::{
        FillGrouping, FillOptions, FillPlan, FillRule, PlanOptions, Planned, burn_length,
        plan_layers, scan_fill,
    };

    fn square(x: f64, y: f64, size: f64) -> Vec<Point> {
        vec![
            (x, y),
            (x + size, y),
            (x + size, y + size),
            (x, y + size),
            (x, y),
        ]
    }

    fn fill_options() -> FillOptions {
        FillOptions::new(0.1, FillRule::EvenOdd)
    }

    fn engrave_with(sketch: &SketchGeometry, fill: FillOptions) -> FillPlan {
        try_engrave(sketch, fill).unwrap()
    }

    fn try_engrave(sketch: &SketchGeometry, fill: FillOptions) -> Result<FillPlan, String> {
        let writer = laser_core::gcode::WriterOptions {
            width_mm: 100.0,
            height_mm: 100.0,
            power: 400,
            feed_rate: 1800,
            auto_close: false,
            laser_mode: "M4",
            power_scale: None,
        };
        let slow = laser_core::gcode::MotionProfile {
            accel_x_mm_s2: 200.0,
            accel_y_mm_s2: 200.0,
            ..Default::default()
        };
        plan_engrave(
            sketch,
            (0.0, 0.0),
            fill,
            &PlanOptions::default(),
            &writer,
            &slow,
        )
    }

    fn engrave(sketch: &SketchGeometry) -> Planned {
        engrave_with(sketch, fill_options()).planned
    }

    fn filled(filled_shapes: Vec<Vec<Point>>, filled_text: Vec<Vec<Vec<Point>>>) -> SketchGeometry {
        SketchGeometry {
            filled_shapes,
            filled_text,
            ..SketchGeometry::default()
        }
    }

    fn assert_burn(sketch: &SketchGeometry, expected: f64) {
        let length = burn_length(&engrave(sketch).paths);
        assert!((length - expected).abs() < 1e-6, "{length} ≠ {expected}");
    }

    #[test]
    fn overlapping_fills_burn_the_shared_area_once() {
        assert_burn(
            &filled(vec![square(0.0, 0.0, 10.0), square(5.0, 0.0, 10.0)], vec![]),
            1500.0,
        );
        // 包住关系也只刻一遍
        assert_burn(
            &filled(vec![square(0.0, 0.0, 10.0), square(3.0, 3.0, 4.0)], vec![]),
            1000.0,
        );
        // 图形压住文字的一半：文字的孔（反向轮廓）露在外面的部分仍不填
        let mut hole = square(12.0, 2.0, 6.0);
        hole.reverse();
        assert_burn(
            &filled(
                vec![square(0.0, 0.0, 15.0)],
                vec![vec![square(10.0, 0.0, 10.0), hole]],
            ),
            10.0 * (225.0 + 100.0 - 50.0 - 18.0),
        );
        // 链式重叠（第一个和第三个不直接相碰）并成一块，旁边分开的图形照旧
        assert_burn(
            &filled(
                vec![
                    square(0.0, 0.0, 10.0),
                    square(40.0, 0.0, 3.0),
                    square(16.0, 0.0, 10.0),
                    square(8.0, 0.0, 10.0),
                ],
                vec![],
            ),
            10.0 * (260.0 + 9.0),
        );
        // 自交图形按奇偶规则：中间绕两圈的方块是空的，与别的图形合并后仍然是空的
        let mut twice = square(20.0, 0.0, 10.0);
        twice.extend(square(20.0, 0.0, 4.0));
        assert_burn(
            &filled(vec![twice, square(29.0, 0.0, 10.0)], vec![]),
            10.0 * (100.0 - 16.0 + 100.0 - 10.0),
        );
    }

    /// 外接框全都互相交叉的细斜线里只有一对真重叠：只并这一对。
    #[test]
    fn only_the_overlapping_pair_of_slanted_strips_is_merged() {
        use laser_core::polygon::normalize;
        let strip = |x: f64| {
            vec![
                (x, 0.0),
                (x + 0.05, 0.0),
                (x + 200.05, 200.0),
                (x + 200.0, 200.0),
            ]
        };
        let mut shapes: Vec<Vec<Point>> = (0..600).map(|i| strip(f64::from(i) * 0.1)).collect();
        shapes.push(strip(30.02));
        let regions: Vec<_> = shapes
            .iter()
            .map(|ring| normalize(std::slice::from_ref(ring), FillRule::EvenOdd))
            .collect();
        let clusters = cluster_overlapping_fills(&regions);
        let merged = clusters
            .iter()
            .filter(|c| matches!(c, FillCluster::Merged { .. }));
        assert_eq!((clusters.len(), merged.count()), (600, 1));
    }

    fn shape(kind: &str, frame: [f64; 4], stroke: &str, fill: &str) -> serde_json::Value {
        let [x, y, width, height] = frame;
        serde_json::json!({"type": kind, "x": x, "y": y, "width": width, "height": height,
            "strokeColor": stroke, "backgroundColor": fill, "strokeWidth": 1})
    }

    /// 按界面的刻法把场景规划成出光路径（1 个画板单位当 1 mm）。
    fn burn_scene(
        elements: serde_json::Value,
        style: crate::sketch::VectorStyle,
        grouping: FillGrouping,
    ) -> Vec<Vec<Point>> {
        let font = |_: &str| -> Option<std::path::PathBuf> {
            Some(
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../tests/fixtures/fonts/geometry.ttf"
                )
                .into(),
            )
        };
        let sketch = crate::sketch::sketch_from_scene(&elements, &font, style).unwrap();
        let fill = FillOptions {
            grouping,
            ..fill_options()
        };
        engrave_with(&sketch, fill).planned.paths
    }

    fn distance_to_burn(paths: &[Vec<Point>], p: Point) -> f64 {
        paths
            .iter()
            .flat_map(|path| path.windows(2))
            .map(|w| {
                let (d, r) = (
                    (w[1].0 - w[0].0, w[1].1 - w[0].1),
                    (p.0 - w[0].0, p.1 - w[0].1),
                );
                let square = d.0 * d.0 + d.1 * d.1;
                let t = if square > 0.0 {
                    ((r.0 * d.0 + r.1 * d.1) / square).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (r.0 - d.0 * t).hypot(r.1 - d.1 * t)
            })
            .fold(f64::INFINITY, f64::min)
    }

    const FILL_GROUPINGS: [FillGrouping; 3] = [
        FillGrouping::AllAtOnce,
        FillGrouping::Individually,
        FillGrouping::Contour,
    ];

    /// 2026-12-25 用户确认“白色表示不刻”：填充刻法下白图案在深底上留白，三种填法都一样。
    #[test]
    fn white_shapes_leave_a_blank_in_the_fill_below() {
        use crate::sketch::VectorStyle;
        for white in ["#ffffff", "#fff", "white", "#F8F9FAff"] {
            for grouping in FILL_GROUPINGS {
                for style in [VectorStyle::Fill, VectorStyle::Canvas] {
                    let paths = burn_scene(
                        serde_json::json!([
                            shape("rectangle", [0.0, 0.0, 20.0, 20.0], "#1e1e1e", "#1e1e1e"),
                            shape("rectangle", [5.0, 5.0, 10.0, 10.0], "transparent", white),
                            // 白图案上面再画的深色照刻
                            shape("rectangle", [9.0, 9.0, 2.0, 2.0], "transparent", "#1e1e1e"),
                        ]),
                        style,
                        grouping,
                    );
                    let context = format!("{white} {grouping:?} {style:?}");
                    assert!(distance_to_burn(&paths, (2.5, 10.0)) < 0.11, "{context}");
                    assert!(distance_to_burn(&paths, (10.0, 10.0)) < 0.11, "{context}");
                    assert!(distance_to_burn(&paths, (7.0, 10.0)) > 1.9, "{context}");
                }
            }
        }
        // 浅色但不是白色的照刻
        let pale = burn_scene(
            serde_json::json!([shape(
                "rectangle",
                [0.0, 0.0, 5.0, 5.0],
                "transparent",
                "#fff9db"
            )]),
            VectorStyle::Fill,
            FillGrouping::AllAtOnce,
        );
        assert!(distance_to_burn(&pale, (2.5, 2.5)) < 0.11);
    }

    #[test]
    fn white_covers_lines_and_white_text_and_strokes_cut_through_fills() {
        use crate::sketch::VectorStyle;
        for grouping in FILL_GROUPINGS {
            // 白块压住一条直线的中段和一个只描边的方框的一角；白块在下面时不影响上面的线
            let paths = burn_scene(
                serde_json::json!([
                    {"type": "line", "x": 0, "y": 5, "points": [[0, 0], [30, 0]], "strokeColor": "#000", "strokeWidth": 1},
                    shape("rectangle", [10.0, 0.0, 10.0, 10.0], "transparent", "#ffffff"),
                    {"type": "line", "x": 0, "y": 8, "points": [[0, 0], [30, 0]], "strokeColor": "#000", "strokeWidth": 1},
                ]),
                VectorStyle::Fill,
                grouping,
            );
            assert!(distance_to_burn(&paths, (5.0, 5.0)) < 1e-6);
            assert!(distance_to_burn(&paths, (25.0, 5.0)) < 1e-6);
            assert!(
                distance_to_burn(&paths, (15.0, 5.0)) > 2.9,
                "中段被白块盖住"
            );
            assert!(
                distance_to_burn(&paths, (15.0, 8.0)) < 1e-6,
                "画在白块上面的线照刻"
            );

            // 白线从深色块中间穿过，留出线宽那么宽的空白
            let paths = burn_scene(
                serde_json::json!([
                    shape("rectangle", [0.0, 0.0, 20.0, 10.0], "transparent", "#000000"),
                    {"type": "line", "x": 0, "y": 5, "points": [[0, 0], [20, 0]], "strokeColor": "#ffffff", "strokeWidth": 2},
                ]),
                VectorStyle::Fill,
                grouping,
            );
            assert!((0.9..1.1).contains(&distance_to_burn(&paths, (10.0, 5.0))));
            assert!(distance_to_burn(&paths, (10.0, 2.0)) < 0.11);
        }
        // 白字在深底上留白：出光面积少掉的正好是这几个字的面积
        let plate = shape(
            "rectangle",
            [0.0, 0.0, 40.0, 20.0],
            "transparent",
            "#000000",
        );
        let text = |color: &str| {
            serde_json::json!({"type": "text", "x": 5, "y": 5, "width": 30, "height": 10, "text": "AB",
                "fontSize": 10, "strokeColor": color, "strokeWidth": 1})
        };
        let length = |elements| {
            let style = VectorStyle::Canvas;
            burn_length(&burn_scene(elements, style, FillGrouping::Individually))
        };
        let (plain, knocked) = (
            length(serde_json::json!([plate])),
            length(serde_json::json!([plate, text("#ffffff")])),
        );
        let outline = length(serde_json::json!([
            serde_json::json!({"type": "rectangle", "x": 0, "y": 0, "width": 40, "height": 20,
                "strokeColor": "transparent", "backgroundColor": "transparent"}),
            text("#000000")
        ]));
        assert!(knocked < plain - 50.0, "{plain} {knocked}");
        assert!(plain - knocked < outline, "字的填充加描边比留白多一圈描边");
    }

    /// 白块与深色块共边：盖住的那半边连外框一起不刻，没盖住的边和紧挨着的邻居不受影响。
    #[test]
    fn white_sharing_an_edge_removes_the_covered_outline_only() {
        use crate::sketch::VectorStyle;
        let dark = || {
            shape(
                "rectangle",
                [0.0, 0.0, 40.0, 20.0],
                "transparent",
                "#000000",
            )
        };
        for grouping in FILL_GROUPINGS {
            let half = burn_scene(
                serde_json::json!([
                    dark(),
                    shape(
                        "rectangle",
                        [0.0, 0.0, 20.0, 20.0],
                        "transparent",
                        "#ffffff"
                    ),
                ]),
                VectorStyle::Fill,
                grouping,
            );
            for p in [(10.0, 0.0), (0.0, 10.0), (10.0, 20.0)] {
                assert!(
                    distance_to_burn(&half, p) > 9.0,
                    "{grouping:?} {p:?} 盖住的边不刻"
                );
            }
            assert!(distance_to_burn(&half, (30.0, 0.0)) < 0.06, "{grouping:?}");
            assert!(distance_to_burn(&half, (30.0, 10.0)) < 0.11, "{grouping:?}");

            // 白块只是挨着，深色块的边照刻
            let beside = burn_scene(
                serde_json::json!([
                    dark(),
                    shape(
                        "rectangle",
                        [40.0, 0.0, 20.0, 20.0],
                        "transparent",
                        "#ffffff"
                    ),
                ]),
                VectorStyle::Fill,
                grouping,
            );
            assert!(
                distance_to_burn(&beside, (40.0, 10.0)) < 0.06,
                "{grouping:?}"
            );
        }
    }

    /// 白块上面另画的框与下面的深色块坐标相同，也不能当成深色块的边省掉。
    #[test]
    fn an_outline_redrawn_above_the_white_is_kept() {
        let frame = [0.0, 0.0, 40.0, 20.0];
        for cover in [[0.0, 0.0, 20.0, 20.0], frame] {
            for grouping in FILL_GROUPINGS.into_iter().chain([FillGrouping::Auto]) {
                let paths = burn_scene(
                    serde_json::json!([
                        shape("rectangle", frame, "transparent", "#000000"),
                        shape("rectangle", cover, "transparent", "#ffffff"),
                        shape("rectangle", frame, "#000000", "transparent"),
                    ]),
                    crate::sketch::VectorStyle::Canvas,
                    grouping,
                );
                for p in [(10.0, 0.0), (0.0, 10.0), (10.0, 20.0)] {
                    assert!(
                        distance_to_burn(&paths, p) < 1e-6,
                        "{grouping:?} {cover:?} {p:?}"
                    );
                }
            }
        }
    }

    /// 白条把横线切成几十万小段时直接报错，不能拖垮后面的去重与排序。
    #[test]
    fn white_stripes_cannot_shred_lines_into_endless_pieces() {
        let stripe = |i: usize| {
            let x = i as f64 * 0.05;
            vec![(x, 0.0), (x + 0.02, 0.0), (x + 0.02, 90.0), (x, 90.0)]
        };
        let lines = 400;
        let sketch = SketchGeometry {
            open: (0..lines)
                .map(|i| vec![(0.0, i as f64 * 0.2), (90.0, i as f64 * 0.2)])
                .collect(),
            erasers: (0..1_000)
                .map(|i| crate::sketch::Eraser {
                    area: laser_core::polygon::normalize(&[stripe(i)], FillRule::NonZero),
                    below: crate::sketch::Below {
                        closed: 0,
                        open: lines,
                        filled_shapes: 0,
                        filled_text: 0,
                    },
                })
                .collect(),
            ..SketchGeometry::default()
        };
        let error = try_engrave(&sketch, fill_options()).unwrap_err();
        assert!(error.contains("算不过来"), "{error}");
    }

    /// 只刻选中的（或归在这一层的）：没选中的白色照样盖住，没选中的深色自己不刻。
    #[test]
    fn unselected_white_still_covers_and_unselected_dark_still_counts_as_background() {
        use crate::sketch::{VectorStyle, sketch_part};
        let scene = serde_json::json!([
            {"id": "bg", "type": "rectangle", "x": 0, "y": 0, "width": 40, "height": 40, "strokeColor": "transparent", "backgroundColor": "#000000"},
            {"id": "white", "type": "rectangle", "x": 10, "y": 10, "width": 20, "height": 20, "strokeColor": "transparent", "backgroundColor": "#ffffff"},
            {"id": "dot", "type": "rectangle", "x": 18, "y": 18, "width": 4, "height": 4, "strokeColor": "transparent", "backgroundColor": "#000000"},
        ]);
        let only = |id: &'static str, style| {
            sketch_part(&scene, &|_| None, style, &|element| element["id"] == id).unwrap()
        };
        let paths = engrave(&only("bg", VectorStyle::Fill)).paths;
        assert!(distance_to_burn(&paths, (5.0, 20.0)) < 0.11);
        assert!(
            distance_to_burn(&paths, (20.0, 20.0)) > 9.0,
            "白色挖的孔还在，没选中的点不刻"
        );
        let outline = only("white", VectorStyle::Outline);
        assert_eq!(outline.closed.len(), 1, "压在没选中的深底上，白图案照描");
    }

    /// 上千条白线与深色线互相交叉时直接报错，不能一直算下去。
    #[test]
    fn too_many_crossing_white_lines_are_refused() {
        let area = |i: usize| {
            let x = i as f64 * 0.004;
            let ring = vec![
                (x, 0.0),
                (x + 0.01, 0.0),
                (x + 90.0, 90.0),
                (x + 89.99, 90.0),
            ];
            laser_core::polygon::normalize(&[ring], FillRule::NonZero)
        };
        let count = 8_000;
        let mut sketch = filled((0..count).map(|i| area(i)[0][0].clone()).collect(), vec![]);
        sketch.erasers = (0..count)
            .map(|i| crate::sketch::Eraser {
                area: area(i),
                below: crate::sketch::Below {
                    closed: 0,
                    open: 0,
                    filled_shapes: count,
                    filled_text: 0,
                },
            })
            .collect();
        let error = try_engrave(&sketch, fill_options()).unwrap_err();
        assert!(error.contains("算不过来"), "{error}");
    }

    #[test]
    fn a_job_hidden_under_white_is_an_error_not_an_empty_program() {
        let sketch = crate::sketch::sketch_from_scene(
            &serde_json::json!([
                shape("rectangle", [2.0, 2.0, 5.0, 5.0], "transparent", "#000000"),
                shape(
                    "rectangle",
                    [0.0, 0.0, 10.0, 10.0],
                    "transparent",
                    "#ffffff"
                ),
            ]),
            &|_| None,
            crate::sketch::VectorStyle::Canvas,
        )
        .unwrap();
        for grouping in [
            FillGrouping::Auto,
            FillGrouping::Contour,
            FillGrouping::AllAtOnce,
        ] {
            let fill = FillOptions {
                grouping,
                ..fill_options()
            };
            let error = try_engrave(&sketch, fill).unwrap_err();
            assert!(error.contains("白色表示不刻"), "{error}");
        }
    }

    #[test]
    fn separate_fills_are_planned_exactly_as_before() {
        // 分开的、共边的、只碰一个角的都不算重叠
        let shapes = vec![
            square(0.0, 0.0, 10.0),
            square(10.0, 0.0, 10.0),
            square(20.0, 10.0, 5.0),
            square(40.0, 0.0, 3.0),
        ];
        let text = vec![square(50.0, 0.0, 5.0)];
        let mut units = Vec::new();
        for shape in &shapes {
            units.extend(scan_fill(std::slice::from_ref(shape), &fill_options()).unwrap());
        }
        units.extend(scan_fill(&text, &FillOptions::new(0.1, FillRule::NonZero)).unwrap());
        let expected =
            plan_layers(vec![units, Vec::new()], (0.0, 0.0), &PlanOptions::default()).unwrap();
        let planned = engrave(&filled(shapes, vec![text]));
        assert_eq!(planned.steps, expected.steps);
    }

    #[test]
    fn contour_fill_drops_strokes_that_are_the_fill_edges_and_keeps_the_rest() {
        let fill = |grouping| FillOptions {
            grouping,
            overscan_mm: 2.0,
            ..fill_options()
        };
        let line = vec![(0.0, 40.0), (50.0, 40.0)];
        let flat = vec![(60.0, 0.0), (70.0, 0.0), (60.0, 0.0)];
        let sketch = SketchGeometry {
            // 填满并描边的方块、只描边的方块、压扁成线的填充图形
            closed: vec![square(0.0, 0.0, 5.0), square(30.0, 0.0, 5.0), flat.clone()],
            open: vec![line.clone()],
            filled_shapes: vec![square(0.0, 0.0, 5.0), flat],
            ..SketchGeometry::default()
        };
        let plan = engrave_with(&sketch, fill(FillGrouping::Contour));
        let on_edge = |x: f64| {
            plan.planned.paths.iter().any(|path| {
                path.iter()
                    .all(|p| p.0 >= x - 1e-9 && p.0 <= x + 5.0 + 1e-9)
                    && path.iter().any(|p| (p.0 - x).abs() < 1e-9)
            })
        };
        assert!(!on_edge(0.0), "填满的方块不再描边");
        assert!(on_edge(30.0), "没填的方块照旧描");
        let mut reversed = line.clone();
        reversed.reverse();
        assert!(
            plan.planned.paths.contains(&line) || plan.planned.paths.contains(&reversed),
            "开放线条照旧描"
        );
        // 填充 25 圈（每圈 4 × (5 − (2k+1)·0.1)），加上只描边的方块与直线
        let rings: f64 = (0..25).map(|k| 4.0 * (4.9 - 0.2 * f64::from(k))).sum();
        let length = burn_length(&plan.planned.paths);
        assert!((length - (rings + 20.0 + 50.0)).abs() < 0.2, "{length}");
        assert_eq!(plan.options.overscan_mm, 0.0);
        assert!(plan.candidates.is_empty());

        let auto = engrave_with(&sketch, fill(FillGrouping::Auto));
        let seconds: Vec<f64> = auto
            .candidates
            .iter()
            .map(|c| c.estimated_seconds)
            .collect();
        assert_eq!(seconds.len(), 3);
        assert_eq!(auto.options.grouping, FillGrouping::Contour, "{seconds:?}");
        assert_eq!(auto.planned.steps, plan.planned.steps);
    }

    /// 来回描出来的毛刺没有面积，图形和别的合并填充后仍要刻出来。
    #[test]
    fn merged_fill_keeps_a_spur_that_sticks_out() {
        let spiked = vec![
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 10.0),
            (0.0, 10.0),
            (0.0, 5.0),
            (-6.0, 5.0),
            (0.0, 5.0),
            (0.0, 0.0),
        ];
        let other = square(5.0, 5.0, 10.0);
        let sketch = SketchGeometry {
            closed: vec![spiked.clone(), other.clone()],
            filled_shapes: vec![spiked, other],
            ..SketchGeometry::default()
        };
        let scan = FillOptions {
            grouping: FillGrouping::AllAtOnce,
            ..fill_options()
        };
        let reach = engrave_with(&sketch, scan)
            .planned
            .paths
            .iter()
            .flatten()
            .map(|p| p.0)
            .fold(f64::INFINITY, f64::min);
        assert!((reach + 6.0).abs() < 0.01, "毛刺最远只刻到 {reach}");
    }

    /// 几百个重叠图形里压一小块白：描边不能逐个图形累加着算，否则预览要等几十秒。
    #[test]
    fn hundreds_of_overlapping_fills_under_white_stay_fast() {
        let ellipse = |i: usize| -> Vec<Point> {
            (0..=64)
                .map(|k| {
                    let angle = (k % 64) as f64 * std::f64::consts::TAU / 64.0;
                    let (column, row) = ((i % 20) as f64, (i / 20) as f64);
                    (
                        column * 4.0 + 3.0 * angle.cos(),
                        row * 4.0 + 3.0 * angle.sin(),
                    )
                })
                .collect()
        };
        let shapes: Vec<Vec<Point>> = (0..400).map(ellipse).collect();
        let sketch = SketchGeometry {
            closed: shapes.clone(),
            filled_shapes: shapes,
            erasers: vec![crate::sketch::Eraser {
                area: laser_core::polygon::normalize(
                    &[square(0.0, 0.0, 1.0)],
                    laser_core::vector_plan::FillRule::NonZero,
                ),
                below: crate::sketch::Below {
                    closed: 400,
                    open: 0,
                    filled_shapes: 400,
                    filled_text: 0,
                },
            }],
            ..SketchGeometry::default()
        };
        let started = std::time::Instant::now();
        assert!(!engrave(&sketch).paths.is_empty());
        let took = started.elapsed();
        eprintln!("400 个图形加白块用时 {took:?}");
        assert!(took.as_secs() < 10, "400 个图形加白块用了 {took:?}");
    }

    /// 重叠图形只去掉落在内部的边：白块四周不多描一圈，没要描边的图形也不会被邻居带出描边，共用的边只描一次。
    #[test]
    fn merged_fill_keeps_white_gaps_and_unstroked_shapes_without_extra_outline() {
        use crate::sketch::VectorStyle;
        // 沿竖线 x、在 y_lo..y_hi 之间的出光总长（扫描线是横的，竖线只可能是描边）
        let vertical = |paths: &[Vec<Point>], x: f64, y_lo: f64, y_hi: f64| -> f64 {
            paths
                .iter()
                .flat_map(|path| path.windows(2))
                .filter(|w| (w[0].0 - x).abs() < 0.01 && (w[1].0 - x).abs() < 0.01)
                .map(|w| (w[0].1.max(w[1].1).min(y_hi) - w[0].1.min(w[1].1).max(y_lo)).max(0.0))
                .sum()
        };
        let both = [FillGrouping::AllAtOnce, FillGrouping::Individually];

        // 1. 重叠区里压一块白：留白四周不描边，两个图形的外边照描
        for grouping in both {
            let paths = burn_scene(
                serde_json::json!([
                    shape("rectangle", [0.0, 0.0, 20.0, 20.0], "#000000", "#111111"),
                    shape("rectangle", [6.0, 0.0, 20.0, 20.0], "#000000", "#111111"),
                    shape("rectangle", [10.0, 8.0, 5.0, 4.0], "transparent", "#ffffff"),
                ]),
                VectorStyle::Fill,
                grouping,
            );
            assert!(
                vertical(&paths, 10.0, 8.0, 12.0) < 0.1,
                "{grouping:?} 白块左边多描了"
            );
            assert!(
                vertical(&paths, 15.0, 8.0, 12.0) < 0.1,
                "{grouping:?} 白块右边多描了"
            );
            assert!((vertical(&paths, 0.0, 0.0, 20.0) - 20.0).abs() < 0.1);
            assert!((vertical(&paths, 26.0, 0.0, 20.0) - 20.0).abs() < 0.1);
            assert!(
                vertical(&paths, 6.0, 0.0, 20.0) < 0.1,
                "{grouping:?} 重叠内部的边"
            );
        }

        // 2. 画布刻法：没有描边的底板压着有描边的方块，底板外框不描，方块伸出底板的边照描
        for grouping in both {
            let paths = burn_scene(
                serde_json::json!([
                    shape(
                        "rectangle",
                        [0.0, 0.0, 20.0, 20.0],
                        "transparent",
                        "#111111"
                    ),
                    shape("rectangle", [15.0, 5.0, 10.0, 10.0], "#000000", "#111111"),
                ]),
                VectorStyle::Canvas,
                grouping,
            );
            assert!(
                vertical(&paths, 0.0, 0.0, 20.0) < 0.1,
                "{grouping:?} 底板没要描边"
            );
            assert!(
                vertical(&paths, 20.0, 0.0, 5.0) < 0.1,
                "{grouping:?} 底板没要描边"
            );
            assert!((vertical(&paths, 25.0, 5.0, 15.0) - 10.0).abs() < 0.1);
            assert!(
                vertical(&paths, 15.0, 5.0, 15.0) < 0.1,
                "{grouping:?} 压在底板里的边"
            );
        }

        // 3. 两个图形的外边有一段重合：只描一次
        let shared = burn_scene(
            serde_json::json!([
                shape("rectangle", [0.0, 0.0, 10.0, 10.0], "#000000", "#111111"),
                shape("rectangle", [0.0, 5.0, 10.0, 10.0], "#000000", "#111111"),
            ]),
            VectorStyle::Fill,
            FillGrouping::AllAtOnce,
        );
        let left = vertical(&shared, 0.0, 0.0, 15.0);
        assert!((left - 15.0).abs() < 0.1, "左边共 15 mm，实际描了 {left}");

        // 白块上再画一个方块，右边正好和白块左边齐平：方块要描边，这段照描
        let flush = burn_scene(
            serde_json::json!([
                shape("rectangle", [0.0, 0.0, 30.0, 20.0], "#000000", "#111111"),
                shape(
                    "rectangle",
                    [10.0, 5.0, 10.0, 10.0],
                    "transparent",
                    "#ffffff"
                ),
                shape("rectangle", [5.0, 5.0, 5.0, 10.0], "#000000", "#111111"),
            ]),
            VectorStyle::Fill,
            FillGrouping::AllAtOnce,
        );
        let right = vertical(&flush, 10.0, 5.0, 15.0);
        assert!((right - 10.0).abs() < 0.1, "齐平的边实际描了 {right}");

        // 4. 带孔的图形和别的图形重叠：自己的孔边照描
        let frame = |x: f64, y: f64, w: f64, h: f64| {
            vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)]
        };
        let (outer, mut hole) = (frame(0.0, 0.0, 20.0, 20.0), frame(4.0, 4.0, 6.0, 6.0));
        hole.reverse();
        let other = square(15.0, 5.0, 10.0);
        let sketch = SketchGeometry {
            closed: vec![outer.clone(), hole.clone(), other.clone()],
            filled_text: vec![vec![outer, hole], vec![other]],
            ..SketchGeometry::default()
        };
        let paths = engrave(&sketch).paths;
        assert!(
            (vertical(&paths, 4.0, 4.0, 10.0) - 6.0).abs() < 0.1,
            "孔的左边要描"
        );
        assert!(
            (vertical(&paths, 10.0, 4.0, 10.0) - 6.0).abs() < 0.1,
            "孔的右边要描"
        );
        assert!(vertical(&paths, 15.0, 5.0, 15.0) < 0.1, "重叠内部的边");
    }

    /// 补全 r138 ②：重叠且已合并填充的图形只描合并后的外边界（含孔），不描落在重叠区内部的边；
    /// 压在填充上且本身没有填充的线条/边框仍照刻，不重叠图形逐字节不变。
    #[test]
    fn merged_fill_strokes_outline_only_merged_boundary_and_holes() {
        use crate::sketch::VectorStyle;
        let has_vertical_segment = |paths: &[Vec<Point>], x: f64, y_lo: f64, y_hi: f64| -> bool {
            paths.iter().any(|path| {
                path.windows(2).any(|w| {
                    (w[0].0 - x).abs() < 1e-3
                        && (w[1].0 - x).abs() < 1e-3
                        && w[0].1.min(w[1].1) <= y_lo + 1e-3
                        && w[0].1.max(w[1].1) >= y_hi - 1e-3
                })
            })
        };

        // 1. 部分重叠（两矩形 [0..10, 0..10] 与 [5..15, 3..13]）：只描合并外框，内部 x=5 与 x=10 不再描
        for grouping in [FillGrouping::AllAtOnce, FillGrouping::Individually] {
            let paths = burn_scene(
                serde_json::json!([
                    shape("rectangle", [0.0, 0.0, 10.0, 10.0], "#000000", "#111111"),
                    shape("rectangle", [5.0, 3.0, 10.0, 10.0], "#000000", "#111111"),
                ]),
                VectorStyle::Fill,
                grouping,
            );
            assert!(
                has_vertical_segment(&paths, 0.0, 0.0, 10.0),
                "{grouping:?} 左侧外边应保留"
            );
            assert!(
                has_vertical_segment(&paths, 15.0, 3.0, 13.0),
                "{grouping:?} 右侧外边应保留"
            );
            assert!(
                !has_vertical_segment(&paths, 10.0, 4.0, 9.0),
                "{grouping:?} 矩形 A 落在重叠内部的右边不得再描"
            );
            assert!(
                !has_vertical_segment(&paths, 5.0, 4.0, 9.0),
                "{grouping:?} 矩形 B 落在重叠内部的左边不得再描"
            );
        }

        // 2. 一个包住另一个（[0..20, 0..20] 包住 [5..15, 5..15]）：内矩形轮廓不再描
        let nested = burn_scene(
            serde_json::json!([
                shape("rectangle", [0.0, 0.0, 20.0, 20.0], "#000000", "#111111"),
                shape("rectangle", [5.0, 5.0, 10.0, 10.0], "#000000", "#111111"),
            ]),
            VectorStyle::Fill,
            FillGrouping::AllAtOnce,
        );
        assert!(has_vertical_segment(&nested, 0.0, 0.0, 20.0));
        assert!(has_vertical_segment(&nested, 20.0, 0.0, 20.0));
        assert!(
            !has_vertical_segment(&nested, 5.0, 6.0, 14.0),
            "被包住的内矩形左边框不得再描"
        );
        assert!(
            !has_vertical_segment(&nested, 15.0, 6.0, 14.0),
            "被包住的内矩形右边框不得再描"
        );

        // 3. 三个相连且合围出孔（四条重叠长条围成带孔方框）：保留外框与内孔边，去掉接缝内部边
        let ring_four = burn_scene(
            serde_json::json!([
                shape("rectangle", [0.0, 0.0, 20.0, 5.0], "#000000", "#111111"),
                shape("rectangle", [15.0, 0.0, 5.0, 20.0], "#000000", "#111111"),
                shape("rectangle", [0.0, 15.0, 20.0, 5.0], "#000000", "#111111"),
                shape("rectangle", [0.0, 0.0, 5.0, 20.0], "#000000", "#111111"),
            ]),
            VectorStyle::Fill,
            FillGrouping::AllAtOnce,
        );
        assert!(
            has_vertical_segment(&ring_four, 0.0, 0.0, 20.0),
            "外框左边应保留"
        );
        assert!(
            has_vertical_segment(&ring_four, 5.0, 5.0, 15.0),
            "内孔左边应保留"
        );
        assert!(
            has_vertical_segment(&ring_four, 15.0, 5.0, 15.0),
            "内孔右边应保留"
        );
        assert!(
            !has_vertical_segment(&ring_four, 5.0, 0.5, 4.5),
            "左上角接缝内部边不得再描"
        );
        assert!(
            !has_vertical_segment(&ring_four, 15.0, 15.5, 19.5),
            "右下角接缝内部边不得再描"
        );

        // 三个顺序链式相连（A-B-C）
        let chain_three = burn_scene(
            serde_json::json!([
                shape("rectangle", [0.0, 0.0, 10.0, 10.0], "#000000", "#111111"),
                shape("rectangle", [6.0, 0.0, 10.0, 10.0], "#000000", "#111111"),
                shape("rectangle", [12.0, 0.0, 10.0, 10.0], "#000000", "#111111"),
            ]),
            VectorStyle::Fill,
            FillGrouping::AllAtOnce,
        );
        assert!(has_vertical_segment(&chain_three, 0.0, 0.0, 10.0));
        assert!(has_vertical_segment(&chain_three, 22.0, 0.0, 10.0));
        for inner_x in [6.0, 10.0, 12.0, 16.0] {
            assert!(
                !has_vertical_segment(&chain_three, inner_x, 1.0, 9.0),
                "三连重叠内部边 x={inner_x} 不得再描"
            );
        }

        // 4. 带白块隔开：底层 A 与顶层 B 中间被白块完全隔断时各自独立描边；白块盖在重叠上不刻白块内部
        let separated = burn_scene(
            serde_json::json!([
                shape("rectangle", [0.0, 0.0, 20.0, 20.0], "#000000", "#111111"),
                shape(
                    "rectangle",
                    [4.0, 4.0, 12.0, 12.0],
                    "transparent",
                    "#ffffff"
                ),
                shape("rectangle", [7.0, 7.0, 6.0, 6.0], "#000000", "#111111"),
            ]),
            VectorStyle::Fill,
            FillGrouping::AllAtOnce,
        );
        assert!(
            has_vertical_segment(&separated, 0.0, 0.0, 20.0),
            "底层外框保留"
        );
        assert!(
            has_vertical_segment(&separated, 7.0, 7.0, 13.0),
            "白块上的顶层独立方块描边保留"
        );
        assert!(
            distance_to_burn(&separated, (5.5, 10.0)) > 1.3,
            "白块隔断带保持留白"
        );

        // 5. 压在重叠填充上、本身没有填充的线条与边框（Canvas 模式下）照刻
        let with_user_line = burn_scene(
            serde_json::json!([
                shape("rectangle", [0.0, 0.0, 10.0, 10.0], "#000000", "#111111"),
                shape("rectangle", [5.0, 0.0, 10.0, 10.0], "#000000", "#111111"),
                {"type": "line", "x": 7, "y": 1, "points": [[0, 0], [0, 8]], "strokeColor": "#000000", "strokeWidth": 1},
                shape("rectangle", [6.0, 2.0, 3.0, 6.0], "#000000", "transparent"),
            ]),
            VectorStyle::Canvas,
            FillGrouping::AllAtOnce,
        );
        assert!(
            has_vertical_segment(&with_user_line, 7.0, 1.0, 9.0),
            "压在填充上的开放直线照刻"
        );
        assert!(
            has_vertical_segment(&with_user_line, 6.0, 2.0, 8.0),
            "压在填充上的无填充线框照刻"
        );
        assert!(
            !has_vertical_segment(&with_user_line, 5.0, 1.0, 9.0),
            "重叠填充内部边不描"
        );
        assert!(
            !has_vertical_segment(&with_user_line, 10.0, 1.0, 9.0),
            "重叠填充内部边不描"
        );

        // 6. 不重叠的带描边填充图形：输出步骤与直接按单块规划逐字节（步进）一致
        let s1 = square(0.0, 0.0, 10.0);
        let s2 = square(20.0, 0.0, 10.0);
        let sketch = SketchGeometry {
            closed: vec![s1.clone(), s2.clone()],
            filled_shapes: vec![s1.clone(), s2.clone()],
            ..SketchGeometry::default()
        };
        let mut expected_fills = scan_fill(std::slice::from_ref(&s1), &fill_options()).unwrap();
        expected_fills.extend(scan_fill(std::slice::from_ref(&s2), &fill_options()).unwrap());
        let expected_strokes = vec![
            laser_core::vector_plan::Unit::Closed(s1),
            laser_core::vector_plan::Unit::Closed(s2),
        ];
        let expected_planned = plan_layers(
            vec![expected_fills, expected_strokes],
            (0.0, 0.0),
            &PlanOptions::default(),
        )
        .unwrap();
        let actual_planned = engrave(&sketch);
        assert_eq!(
            actual_planned.steps, expected_planned.steps,
            "不重叠图形刀路必须逐字节不变"
        );
    }
}
