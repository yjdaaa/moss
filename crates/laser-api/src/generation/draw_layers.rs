//! 创作画板多图层单任务生成（S1：显式图层成员、统一排版、先雕后切合并写出）。

use super::draw::{LayoutTransform, plan_cut, plan_engrave};
use super::image_upload::{
    ImageModeExtras, RasterFieldMeta, RasterWriteParams, insert_raster_fields_meta,
    raster_scan_options, resolve_stage2_raster, stage2_preview_gray_image,
    write_stage2_raster_layer_body_with_analysis,
};
use super::*;
use crate::sketch::{SketchGeometry, VectorStyle, partition_explicit_layers};
use laser_contracts::{AirAssistCapability, AirAssistCommand};
use laser_core::gcode::{CompactLayerBody, LayerKind};
use serde_json::{Map, Value, json};

const CONFLICTING_TOP_KEYS: &[&str] = &[
    "mode",
    "vector_style",
    "laser_mode",
    "manual_params",
    "feedback_params",
    "feedback_border_cut_params",
    "selected_element_ids",
];

struct ParsedLayerSpec {
    kind: LayerKind,
    vector_style: VectorStyle,
    air: Option<AirAssistCommand>,
    element_ids: std::collections::HashSet<String>,
    raw_item: Map<String, Value>,
}

fn decode_data_url_bytes(raw: &str, field: &str) -> Result<Vec<u8>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{field} 不能为空"));
    }
    let data_part = trimmed.split_once(',').map_or(trimmed, |(_, b64)| b64);
    base64::engine::general_purpose::STANDARD
        .decode(data_part.trim())
        .map_err(|e| format!("{field} Base64 解码失败: {e}"))
}

fn parse_raster_frame(value: &Value) -> Result<(f64, f64, f64, f64), String> {
    let map = value
        .as_object()
        .ok_or("layers.raster_frame 必须是对象：{x, y, width, height}")?;
    if let Some(unknown) = map
        .keys()
        .find(|k| !matches!(k.as_str(), "x" | "y" | "width" | "height"))
    {
        return Err(format!("layers.raster_frame 不支持字段 {unknown}"));
    }
    let num = |key: &str| -> Result<f64, String> {
        map.get(key)
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("layers.raster_frame.{key} 必须是有限数字"))
    };
    let (x, y, w, h) = (num("x")?, num("y")?, num("width")?, num("height")?);
    if w <= 0.0 || h <= 0.0 {
        return Err("layers.raster_frame 的 width 和 height 必须大于 0".into());
    }
    Ok((x, y, w, h))
}

fn resolve_layer_air(
    kind: LayerKind,
    explicit_air: Option<bool>,
    known_air: AirAssistCapability,
) -> Result<Option<AirAssistCommand>, String> {
    match (explicit_air, known_air) {
        (Some(true), AirAssistCapability::Present { command }) => Ok(Some(command)),
        (Some(true), AirAssistCapability::Absent) => Err(format!(
            "air_assist_unavailable: {}图层请求开启气泵，但当前固件配置（$CD）明确无气泵引脚（NO_PIN），无法开启气泵",
            kind.label()
        )),
        (Some(true), AirAssistCapability::Unknown) => Err(format!(
            "air_assist_unavailable: {}图层请求开启气泵，但尚未从固件读到气泵引脚配置（标准 GRBL 未报告或尚未握手探测），无法开启气泵",
            kind.label()
        )),
        (Some(false), _) => Ok(None),
        (None, AirAssistCapability::Present { command }) if kind == LayerKind::Cut => {
            Ok(Some(command))
        }
        (None, _) => Ok(None),
    }
}

fn parse_layer_item(
    value: &Value,
    known_air: AirAssistCapability,
) -> Result<ParsedLayerSpec, String> {
    let item = value.as_object().ok_or("layers.items 的每一项必须是对象")?;
    if let Some(unknown) = item.keys().find(|k| {
        !matches!(
            k.as_str(),
            "kind"
                | "element_ids"
                | "vector_style"
                | "power_percent"
                | "feed_rate"
                | "passes"
                | "air"
        )
    }) {
        return Err(format!("layers.items 不支持字段 {unknown}"));
    }

    let kind = match item.get("kind").and_then(Value::as_str).map(str::trim) {
        Some("image") => LayerKind::Image,
        Some("engrave") => LayerKind::Engrave,
        Some("cut") => LayerKind::Cut,
        Some(other) => {
            return Err(format!(
                "layers.items[].kind 只能是 image / engrave / cut，收到 {other}"
            ));
        }
        None => return Err("layers.items[].kind 不能为空".into()),
    };

    let vector_style = match kind {
        LayerKind::Engrave => {
            let style = VectorStyle::parse(item.get("vector_style").and_then(Value::as_str))?;
            if style == VectorStyle::Cut {
                return Err(
                    "engrave（矢量雕刻）图层的 vector_style 只能是 canvas / outline / fill".into(),
                );
            }
            style
        }
        LayerKind::Image | LayerKind::Cut => {
            if item.get("vector_style").is_some_and(|v| !v.is_null()) {
                return Err("vector_style 只允许出现在 engrave（矢量雕刻）图层".into());
            }
            if kind == LayerKind::Cut {
                VectorStyle::Cut
            } else {
                VectorStyle::Canvas
            }
        }
    };

    let explicit_air = match item.get("air") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(flag)) => Some(*flag),
        Some(_) => return Err("layers.items[].air 必须是 true 或 false".into()),
    };
    let air = resolve_layer_air(kind, explicit_air, known_air)?;

    let raw_ids = item
        .get("element_ids")
        .and_then(Value::as_array)
        .ok_or("layers.items[].element_ids 必须是字符串数组")?;
    if raw_ids.len() > 10_000 {
        return Err("layers.items[].element_ids 最多 10000 个元素".into());
    }
    let mut element_ids = std::collections::HashSet::with_capacity(raw_ids.len());
    for entry in raw_ids {
        let id = entry
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .ok_or("layers.items[].element_ids 里的每项必须是 1 ~ 128 字节的非空字符串")?;
        element_ids.insert(id.to_owned());
    }

    // 即使该层稍后因无有效元素被忽略，也在入口统一校验参数范围
    let mut dummy = feedback::Params {
        power: 400.0,
        feed: 1500.0,
        passes: 1,
        scale: 1000.0,
    };
    feedback::apply_layer_param_overrides(&mut dummy, item)?;

    Ok(ParsedLayerSpec {
        kind,
        vector_style,
        air,
        element_ids,
        raw_item: item.clone(),
    })
}

fn union_bounds(
    a: Option<(f64, f64, f64, f64)>,
    b: Option<(f64, f64, f64, f64)>,
) -> Option<(f64, f64, f64, f64)> {
    match (a, b) {
        (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn power_percent_json(power: i32) -> Value {
    let pct = f64::from(power) / 10.0;
    if (pct - pct.round()).abs() < 1e-9 {
        json!(pct.round() as i32)
    } else {
        json!(pct)
    }
}

pub(super) fn generate_draw_layers_artifacts(
    object: &Map<String, Value>,
    generated_root: Option<&std::path::Path>,
    materials: DrawMaterialLibraries<'_>,
    known_air: AirAssistCapability,
    caches: GenerationCaches<'_>,
) -> Result<Map<String, Value>, String> {
    if ["air_assist_override", "air_override", "air_command"]
        .iter()
        .any(|key| object.get(*key).is_some_and(|v| !v.is_null()))
    {
        return Err(
            "air_assist_unavailable: 气泵开关与指令完全以固件读回配置为准，不支持手动指定或强制放行"
                .into(),
        );
    }
    if let Some(conflict_key) = CONFLICTING_TOP_KEYS
        .iter()
        .copied()
        .find(|key| object.get(*key).is_some_and(|v| !v.is_null()))
    {
        return Err(format!(
            "layers_conflict: 传入 layers 多图层设置时，不能同时传顶层 {conflict_key}"
        ));
    }

    let motion = parse_machine_motion(object)?;
    let origin = parse_pattern_origin(object)?;
    let has_image_data_url = object
        .get("image_data_url")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let has_image_file = object
        .get("image_file")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if !has_image_data_url && !has_image_file {
        return Err("image_data_url 不能为空".into());
    }
    if has_image_data_url && has_image_file {
        return Err("image_data_url 与 image_file 不能同时提供".into());
    }
    let material = object.get("material").and_then(Value::as_str).unwrap_or("");
    validate_material_safety(material)?;
    let thickness = parse_float(object.get("thickness_mm"), "thickness_mm", 0.0)
        .map_err(|_| "thickness_mm 必须是大于 0 的数字")?;
    if material.is_empty() || !thickness.is_finite() || thickness <= 0.0 {
        return Err("thickness_mm 必须是大于 0 的数字".into());
    }

    let scene_value: Value = match object.get("scene_json") {
        Some(Value::String(raw)) => {
            serde_json::from_str(raw).map_err(|e| format!("scene_json 解析失败: {e}"))?
        }
        Some(other) if !other.is_null() => other.clone(),
        _ => return Err("多图层预览必须提供 scene_json".into()),
    };

    let layers_obj = object
        .get("layers")
        .and_then(Value::as_object)
        .ok_or("layers 必须是对象")?;
    if ["air_assist_override", "air_override", "air_command"]
        .iter()
        .any(|key| layers_obj.get(*key).is_some_and(|v| !v.is_null()))
    {
        return Err(
            "air_assist_unavailable: 气泵开关与指令完全以固件读回配置为准，不支持手动指定或强制放行"
                .into(),
        );
    }
    if let Some(unknown) = layers_obj.keys().find(|k| {
        !matches!(
            k.as_str(),
            "version" | "items" | "raster_image_data_url" | "raster_image_file" | "raster_frame"
        )
    }) {
        return Err(format!("layers 不支持字段 {unknown}"));
    }
    if let Some(version) = layers_obj.get("version").filter(|v| !v.is_null())
        && version.as_i64() != Some(1)
    {
        return Err("layers.version 必须为整数 1".into());
    }

    let raster_url = match layers_obj.get("raster_image_data_url") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.as_str()),
        Some(_) => return Err("layers.raster_image_data_url 必须是非空字符串".into()),
    };
    let raster_file = match layers_obj.get("raster_image_file") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim()),
        Some(_) => return Err("layers.raster_image_file 必须是非空字符串".into()),
    };
    if raster_url.is_some() && raster_file.is_some() {
        return Err("layers.raster_image_data_url 与 layers.raster_image_file 不能同时提供".into());
    }
    let has_raster_source = raster_url.is_some() || raster_file.is_some();
    let raster_frame = match layers_obj.get("raster_frame") {
        None | Some(Value::Null) => None,
        Some(frame) => Some(parse_raster_frame(frame)?),
    };
    if has_raster_source != raster_frame.is_some() {
        return Err("layers.raster_image_data_url 与 layers.raster_frame 必须同时提供".into());
    }

    let items_arr = layers_obj
        .get("items")
        .and_then(Value::as_array)
        .ok_or("layers.items 必须是数组")?;
    if items_arr.is_empty() || items_arr.len() > 3 {
        return Err("layers.items 必须包含 1 ~ 3 个图层".into());
    }
    let mut specs = Vec::with_capacity(items_arr.len());
    let mut seen_kinds = std::collections::HashSet::new();
    for raw in items_arr {
        let spec = parse_layer_item(raw, known_air)?;
        if !seen_kinds.insert(spec.kind) {
            return Err(format!(
                "layers.items 里图层类型 {} 不能重复",
                spec.kind.as_str()
            ));
        }
        specs.push(spec);
    }
    specs.sort_by_key(|s| s.kind);

    let had_cut_spec = seen_kinds.contains(&LayerKind::Cut);
    if !had_cut_spec && object.get("cut_options").is_some_and(|v| !v.is_null()) {
        return Err("没有切割图层时不能传 cut_options".into());
    }
    if had_cut_spec && object.get("cut_options").is_some_and(|v| !v.is_null()) {
        parse_cut_options(object.get("cut_options"))?;
    }

    let assignments: Vec<(LayerKind, std::collections::HashSet<String>)> = specs
        .iter()
        .map(|s| (s.kind, s.element_ids.clone()))
        .collect();
    let partitioned = partition_explicit_layers(&scene_value, &assignments)?;

    let font = &laser_core::font::find_system_font_for_text;
    let mut active_image: Option<(ParsedLayerSpec, usize)> = None;
    let mut active_engrave: Option<(ParsedLayerSpec, usize, SketchGeometry)> = None;
    let mut active_cut: Option<(ParsedLayerSpec, usize, SketchGeometry)> = None;
    let mut ignored_labels: Vec<&'static str> = Vec::new();

    for (spec, (_, matched)) in specs.into_iter().zip(partitioned) {
        if matched.is_empty() {
            ignored_labels.push(spec.kind.label());
            continue;
        }
        let elem_count = matched.len();
        match spec.kind {
            LayerKind::Image => {
                active_image = Some((spec, elem_count));
            }
            LayerKind::Engrave => {
                // 别的图层与没归层的元素不在这层刻，但画在上面的白色照样盖住这层
                let ids: std::collections::HashSet<&str> = matched
                    .iter()
                    .filter_map(|element| element.get("id").and_then(Value::as_str))
                    .collect();
                let here = |element: &Value| match element.get("id").and_then(Value::as_str) {
                    Some(id) => ids.contains(id),
                    None => crate::sketch::is_selected(element, &spec.element_ids),
                };
                let sketch =
                    crate::sketch::sketch_part(&scene_value, font, spec.vector_style, &here)?;
                if sketch.is_empty() {
                    ignored_labels.push(spec.kind.label());
                } else {
                    active_engrave = Some((spec, elem_count, sketch));
                }
            }
            LayerKind::Cut => {
                let sub = json!({ "elements": matched });
                let sketch = crate::sketch::sketch_from_scene(&sub, font, VectorStyle::Cut)?;
                if sketch.is_empty() {
                    ignored_labels.push(spec.kind.label());
                } else {
                    active_cut = Some((spec, elem_count, sketch));
                }
            }
        }
    }

    if active_image.is_none() && active_engrave.is_none() && active_cut.is_none() {
        return Err("图层里没有可加工的图形，请先将画布元素放入图层".into());
    }

    let raster_decoded = if active_image.is_some() {
        let frame = raster_frame.ok_or(
            "图片雕刻层非空时必须同时提供 layers.raster_image_data_url 与 layers.raster_frame",
        )?;
        let bytes = if let Some(url) = raster_url {
            decode_data_url_bytes(url, "layers.raster_image_data_url")?
        } else if let Some(file) = raster_file {
            super::draw::read_draw_image_file_ref(
                file,
                "layers.raster_image_file",
                generated_root,
                caches.image_roots,
            )?
        } else {
            return Err(
                "图片雕刻层非空时必须同时提供 layers.raster_image_data_url 与 layers.raster_frame"
                    .into(),
            );
        };
        let (raster_raw_sha256, stage0) =
            super::image_upload::resolve_stage0_for_bytes(&bytes, caches.raster_dag)
                .map_err(|e| format!("图片雕刻层{e}"))?;
        if stage0.flat_luma.width == 0 || stage0.flat_luma.height == 0 {
            return Err("图片雕刻层图像尺寸为 0".into());
        }
        Some((bytes, raster_raw_sha256, stage0, frame))
    } else {
        None
    };

    let image_bytes = super::draw::resolve_draw_image_bytes(
        object,
        "image_data_url",
        "image_file",
        generated_root,
        caches.image_roots,
    )?;
    let fingerprint = crate::sha256_hex(&image_bytes);
    // 多图层只用整图宽高做排版比例，不解码像素也不做 flatten_on_white（P0）
    let (img_w, img_h) = decode_image_dimensions(&image_bytes)?;
    if img_w == 0 || img_h == 0 {
        return Err("图像尺寸为 0".into());
    }

    let (area_w, area_h) = (
        parse_work_area_mm(object.get("work_area_width_mm"), "work_area_width_mm")?,
        parse_work_area_mm(object.get("work_area_height_mm"), "work_area_height_mm")?,
    );
    let width_given = optional_positive_mm(object.get("width_mm"), "width_mm")?;
    let height_given = optional_positive_mm(object.get("height_mm"), "height_mm")?;
    let (mut width_mm, mut height_mm, mut draw_auto_fitted) = draw_target_size_mm(
        img_w,
        img_h,
        width_given,
        height_given,
        (area_w, area_h),
        (area_w, area_h),
    )?;

    let resolve_params = |rec: Option<&laser_core::material::Recommendation>,
                          raw: &Map<String, Value>|
     -> Result<feedback::Params, String> {
        let mut params = feedback::Params {
            power: f64::from(rec.map_or(400, |r| r.params.laser_max_power)),
            feed: f64::from(rec.map_or(1500, |r| r.params.feed_rate)),
            passes: rec.map_or(1, |r| r.params.passes.clamp(1, 5) as u32),
            scale: 1000.0,
        };
        feedback::apply_layer_param_overrides(&mut params, raw)?;
        Ok(params)
    };

    let image_setup = if let Some((spec, elem_count)) = &active_image {
        let (rec, rec_origin) =
            match materials
                .photo
                .recommend(material, thickness, "engrave", Some("raster"), 1000.0)
            {
                Some((r, o)) => (Some(r), o),
                None => (None, None),
            };
        let params = resolve_params(rec.as_ref(), &spec.raw_item)?;
        let scan = raster_scan_options(object, params.feed, &motion, rec.as_ref())?;
        let number = |key: &str| crate::http::parse_optional_float(object.get(key), key);
        let machine_midtone_gamma = rec_origin.and_then(|o| o.midtone_gamma);
        let extras = ImageModeExtras::parse(object, &number, machine_midtone_gamma)?;
        if extras.pass_through {
            return Err("画板图片雕刻层不支持直通（pass_through），请去掉".into());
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
        let base_spacing = rec
            .as_ref()
            .map(|r| r.params.pixel_size_mm)
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(DRAW_PIXEL_MM);
        let tone_mode = laser_core::image_job::ToneMode::parse(
            object.get("image_mode").and_then(Value::as_str),
        )?;
        let param_source = materials.photo.param_source_json(rec_origin);
        Some((
            *elem_count,
            params,
            scan,
            extras,
            interval_scale,
            threshold,
            base_spacing,
            tone_mode,
            param_source,
        ))
    } else {
        None
    };

    let engrave_setup = if let Some((spec, elem_count, sketch)) = &active_engrave {
        let rec_mode = if spec.vector_style == VectorStyle::Fill {
            "raster"
        } else {
            "outline"
        };
        let (rec, rec_origin) = match materials.general.recommend(
            material,
            thickness,
            "engrave",
            Some(rec_mode),
            1000.0,
        ) {
            Some((r, o)) => (Some(r), o),
            None => (None, None),
        };
        let params = resolve_params(rec.as_ref(), &spec.raw_item)?;
        let fill_spacing = rec
            .as_ref()
            .map(|r| r.params.pixel_size_mm)
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(DRAW_PIXEL_MM);
        let (fill_req, fill_from_mat) = merge_layer_options(
            object.get("fill_options"),
            rec.as_ref().and_then(|r| {
                r.params
                    .layer_options(laser_contracts::MATERIAL_FILL_OPTIONS_KEY)
            }),
            laser_contracts::MATERIAL_FILL_OPTION_KEYS,
        );
        let mut fill = parse_fill_options(fill_req.as_ref(), params.feed, motion.overscan_accel())?;
        fill.from_material = fill_from_mat;
        let param_source = materials.general.param_source_json(rec_origin);
        Some((
            spec.vector_style,
            *elem_count,
            sketch,
            params,
            fill_spacing,
            fill,
            param_source,
        ))
    } else {
        None
    };

    let cut_setup = if let Some((spec, elem_count, sketch)) = &active_cut {
        let (rec, rec_origin) = match materials
            .general
            .recommend(material, thickness, "cut", None, 1000.0)
        {
            Some((r, o)) => (Some(r), o),
            None => (None, None),
        };
        if rec.is_none() {
            return Err(format!(
                "材料库里还没有「{material} {thickness}mm」的切割参数，请先在材料实验室做切割标定并保存"
            ));
        }
        let params = resolve_params(rec.as_ref(), &spec.raw_item)?;
        let (cut_req, cut_from_mat) = merge_layer_options(
            object.get("cut_options"),
            rec.as_ref().and_then(|r| {
                r.params
                    .layer_options(laser_contracts::MATERIAL_CUT_OPTIONS_KEY)
            }),
            laser_contracts::MATERIAL_CUT_OPTION_KEYS,
        );
        let cut_opts = parse_cut_options(cut_req.as_ref())?;
        cut_opts.validate().map_err(|e| e.to_string())?;
        let param_source = materials.general.param_source_json(rec_origin);
        Some((
            *elem_count,
            sketch,
            params,
            cut_opts,
            cut_from_mat,
            param_source,
        ))
    } else {
        None
    };

    let mut bounds: Option<(f64, f64, f64, f64)> = None;
    if let Some((_, _, _, (fx, fy, fw, fh))) = &raster_decoded {
        bounds = union_bounds(bounds, Some((*fx, *fy, fx + fw, fy + fh)));
    }
    if let Some((_, _, sketch, _, _, _, _)) = &engrave_setup {
        bounds = union_bounds(bounds, sketch.bounds());
    }
    if let Some((_, sketch, _, _, _, _)) = &cut_setup {
        bounds = union_bounds(bounds, sketch.bounds());
    }
    let bounds = bounds.ok_or("图层里没有可排版的图形外框")?;

    let image_overscan = image_setup
        .as_ref()
        .map_or(0.0, |(_, _, scan, _, _, _, _, _, _)| {
            scan.options.overscan_mm
        });
    let (engrave_ext_x, engrave_ext_y) = engrave_setup.as_ref().map_or((0.0, 0.0), |s| {
        if s.2.has_fills() {
            s.5.options.extension_mm()
        } else {
            (0.0, 0.0)
        }
    });
    let cut_ext = cut_setup.as_ref().map_or(0.0, |(_, _, _, cut_opts, _, _)| {
        if cut_opts.is_active() {
            cut_opts.extension_mm()
        } else {
            0.0
        }
    });
    let reach = (
        image_overscan.max(engrave_ext_x).max(cut_ext),
        engrave_ext_y.max(cut_ext),
    );

    let imported_unit = engrave_setup
        .as_ref()
        .and_then(|s| s.2.vector_unit_mm)
        .or_else(|| cut_setup.as_ref().and_then(|s| s.1.vector_unit_mm));
    let native = (width_given.is_none() && height_given.is_none())
        .then_some(imported_unit)
        .flatten()
        .map(|unit| (unit, (area_w, area_h)));

    let layout = LayoutTransform::compute(bounds, reach, width_mm, height_mm, native)?;
    let mut native_layout: Option<bool> = None;
    if let Some((w, h, shrunk)) = layout.native_size {
        (width_mm, height_mm) = (w, h);
        draw_auto_fitted = shrunk;
        native_layout = Some(shrunk);
    }

    let path_options = parse_path_options(object)?;
    let head_origin = pattern_head_origin(origin, width_mm, height_mm, 0.0);
    let head_xy = head_origin.unwrap_or((0.0, 0.0));
    let mut current_start = (0.0, height_mm);
    let mut layer_bodies: Vec<CompactLayerBody> = Vec::with_capacity(3);
    let mut layer_meta: Vec<Map<String, Value>> = Vec::with_capacity(3);
    let mut warnings: Vec<String> = Vec::new();
    let mut cur_machine_xy = head_xy;
    let mut total_raw_timing = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
    let mut combined_hull_points: Vec<(f64, f64)> = Vec::new();

    let mut raster_preview_layer: Option<(image::GrayImage, (f64, f64, f64, f64))> = None;
    let mut raster_link_limit: Option<Value> = None;
    let mut raster_artifacts: Option<(
        RasterFieldMeta,
        ImageModeExtras,
        Option<(i32, i32)>,
        Option<f64>,
        ParsedFill,
    )> = None;

    let mut top_param_source: Option<Value> = None;
    let mut record_layer_param_source = |meta: &mut Map<String, Value>, ps: Option<Value>| {
        if let Some(ps) = ps {
            meta.insert("param_source".into(), ps.clone());
            let is_machine = ps.get("kind").and_then(Value::as_str) == Some("machine");
            let current_is_machine = top_param_source
                .as_ref()
                .and_then(|v| v.get("kind"))
                .and_then(Value::as_str)
                == Some("machine");
            if top_param_source.is_none() || (is_machine && !current_is_machine) {
                top_param_source = Some(ps);
            }
        }
    };

    if let (
        Some((
            elem_count,
            params,
            scan,
            extras,
            interval_scale,
            threshold,
            base_spacing,
            tone_mode,
            param_source,
        )),
        Some((_, raster_raw_sha256, stage0, frame)),
    ) = (image_setup, &raster_decoded)
    {
        let (rx_mm, ry_down_mm, rw_mm, rh_mm) = layout.rect(*frame);
        let overscan_mm = scan.options.overscan_mm;
        let rect_machine_y = (height_mm - (ry_down_mm + rh_mm)).max(0.0);
        let origin_offset_mm = ((rx_mm - overscan_mm).max(0.0), rect_machine_y);
        // 图片只能用它右边、上边剩下的幅面，贴边时像素取整才不会越界
        let room = |area: f64, offset: f64, needed: f64| (area - offset).max(needed).min(area);
        let raster_options = laser_core::image_job::ImageRasterOptions {
            pixel_size_mm: base_spacing * interval_scale.unwrap_or(1.0),
            width_mm: Some(rw_mm),
            height_mm: Some(rh_mm),
            work_area_width_mm: room(area_w, origin_offset_mm.0, rw_mm + 2.0 * overscan_mm),
            work_area_height_mm: room(area_h, origin_offset_mm.1, rh_mm),
            scan_overscan_mm: overscan_mm,
            mode: tone_mode,
            threshold,
            negative: extras.negative,
            halftone_cell_mm: extras.halftone_cell_mm,
            halftone_angle_deg: extras.halftone_angle_deg,
            gray_levels: extras.gray_levels,
            pass_through: false,
            midtone_gamma: extras.midtone_gamma,
        };
        // 复用三级内容寻址 DAG 缓存（Stage 0/1/2 + RasterPlan），调功率/速度/遍数或矢量层参数免重算位图
        let (spec, stage2) = resolve_stage2_raster(
            *raster_raw_sha256,
            stage0,
            &raster_options,
            caches.raster_dag,
        )?;
        let power = params.power as i32;
        let feed_rate = params.feed as i32;
        let write_params = RasterWriteParams {
            extras: &extras,
            scan: &scan,
            material,
            power,
            feed_rate,
            passes: params.passes,
            work_area: (area_w, area_h),
            origin_offset_mm,
            head_origin,
        };
        let (bundle, gray_power) = write_stage2_raster_layer_body_with_analysis(
            &spec,
            &stage2,
            &write_params,
            &motion.profile,
        )?;
        if bundle.code_lines == 0 {
            return Err("图片雕刻层没有可雕刻的深色像素，请检查图片或阈值设置".into());
        }
        cur_machine_xy = bundle.last_xy;
        current_start = (cur_machine_xy.0, height_mm - cur_machine_xy.1);
        total_raw_timing.0 += bundle.raw_timing.0;
        total_raw_timing.1 += bundle.raw_timing.1;
        total_raw_timing.2 += bundle.raw_timing.2;
        total_raw_timing.3 += bundle.raw_timing.3;
        combined_hull_points.extend(bundle.burn_hull_points);

        let est_secs = (bundle.time_estimate.estimated_seconds * 10.0).round() / 10.0;
        if let Some(w) = feed_exceeds_max_rate_warning(params.feed, &motion)
            && !warnings.contains(&w)
        {
            warnings.push(w);
        }
        if let Some((warning, limit_meta)) = crate::link_capacity::evaluate_raster_link_warning(
            object,
            params.feed,
            bundle.code_lines,
            bundle.time_estimate.estimated_seconds,
        ) {
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
            raster_link_limit = Some(limit_meta);
        }
        let meta = RasterFieldMeta::from_stage2(&spec, &stage2, &extras);
        raster_preview_layer = Some((
            stage2_preview_gray_image(&spec, &stage2),
            (
                rx_mm,
                (height_mm - rect_machine_y - spec.height_mm).max(0.0),
                spec.width_mm,
                spec.height_mm,
            ),
        ));
        raster_artifacts = Some((meta, extras, gray_power, interval_scale, scan));

        let image_air = active_image.as_ref().and_then(|(s, _)| s.air);
        let mut meta = Map::new();
        meta.insert("kind".into(), json!("image"));
        meta.insert("label".into(), json!("图片雕刻"));
        meta.insert("mode".into(), json!("raster"));
        meta.insert("elements".into(), json!(elem_count));
        meta.insert("power".into(), json!(power));
        meta.insert("power_scale".into(), json!(1000));
        meta.insert("power_percent".into(), power_percent_json(power));
        meta.insert("feed_rate".into(), json!(feed_rate));
        meta.insert("passes".into(), json!(params.passes));
        meta.insert("air".into(), json!(image_air.is_some()));
        meta.insert(
            "air_command".into(),
            json!(image_air.map(AirAssistCommand::as_str)),
        );
        meta.insert("laser_mode".into(), json!("M4"));
        meta.insert("estimated_seconds".into(), json!(est_secs));
        record_layer_param_source(&mut meta, param_source);
        layer_meta.push(meta);
        layer_bodies.push(
            CompactLayerBody::untrusted(
                LayerKind::Image,
                power,
                feed_rate,
                params.passes,
                "M4",
                image_air,
                bundle.body_bytes,
            )
            .trusted_from_writer(bundle.code_lines, bundle.ends_with_s0),
        );
    }

    let mut engrave_preview_paths = Vec::new();
    let mut engrave_extra: Option<(Option<Value>, usize, Value)> = None;
    if let Some((style, elem_count, sketch, params, fill_spacing, fill, param_source)) =
        engrave_setup
    {
        let mm = sketch.map(|p| layout.point(p));
        let effective_fill = laser_core::vector_plan::FillOptions {
            spacing: fill_spacing,
            ..fill.options
        };
        let power = params.power as i32;
        let feed_rate = params.feed as i32;
        let writer = laser_core::gcode::WriterOptions {
            width_mm,
            height_mm,
            power,
            feed_rate,
            auto_close: false,
            laser_mode: "M4",
            power_scale: None,
        };
        let engraved = plan_engrave(
            &mm,
            current_start,
            effective_fill,
            &path_options,
            &writer,
            &motion.profile,
        )?;
        let planned = engraved.planned;
        current_start = planned.exit().unwrap_or(current_start);
        let bundle = laser_core::gcode::write_steps_body_with_analysis(
            &planned.steps,
            &writer,
            params.passes,
            false,
            cur_machine_xy,
            &motion.profile,
        )
        .map_err(|e| e.to_string())?;
        cur_machine_xy = bundle.last_xy;
        total_raw_timing.0 += bundle.raw_timing.0;
        total_raw_timing.1 += bundle.raw_timing.1;
        total_raw_timing.2 += bundle.raw_timing.2;
        total_raw_timing.3 += bundle.raw_timing.3;
        combined_hull_points.extend(bundle.burn_hull_points);
        let est_secs = (bundle.time_estimate.estimated_seconds * 10.0).round() / 10.0;
        if let Some(w) = feed_exceeds_max_rate_warning(params.feed, &motion)
            && !warnings.contains(&w)
        {
            warnings.push(w);
        }
        engrave_preview_paths = planned.paths;
        engrave_extra = Some((
            sketch
                .has_fills()
                .then(|| fill_options_json(&engraved.options, &fill, &engraved.candidates)),
            planned.removed_duplicates,
            json!(planned.stats),
        ));

        let engrave_air = active_engrave.as_ref().and_then(|(s, _, _)| s.air);
        let mut meta = Map::new();
        meta.insert("kind".into(), json!("engrave"));
        meta.insert("label".into(), json!("矢量雕刻"));
        meta.insert("mode".into(), json!("vector"));
        meta.insert("vector_style".into(), json!(style.as_str()));
        meta.insert("elements".into(), json!(elem_count));
        meta.insert("power".into(), json!(power));
        meta.insert("power_scale".into(), json!(1000));
        meta.insert("power_percent".into(), power_percent_json(power));
        meta.insert("feed_rate".into(), json!(feed_rate));
        meta.insert("passes".into(), json!(params.passes));
        meta.insert("air".into(), json!(engrave_air.is_some()));
        meta.insert(
            "air_command".into(),
            json!(engrave_air.map(AirAssistCommand::as_str)),
        );
        meta.insert("laser_mode".into(), json!("M4"));
        meta.insert("estimated_seconds".into(), json!(est_secs));
        record_layer_param_source(&mut meta, param_source);
        layer_meta.push(meta);
        layer_bodies.push(
            CompactLayerBody::untrusted(
                LayerKind::Engrave,
                power,
                feed_rate,
                params.passes,
                "M4",
                engrave_air,
                bundle.body_bytes,
            )
            .trusted_from_writer(bundle.code_lines, bundle.ends_with_s0),
        );
    }

    let mut cut_preview_paths = Vec::new();
    let mut cut_json: Option<Value> = None;
    let has_cut = cut_setup.is_some();
    if let Some((elem_count, sketch, params, cut_opts, cut_from_mat, param_source)) = cut_setup {
        let mm = sketch.map(|p| layout.point(p));
        let (planned, cut_report) = plan_cut(&mm, current_start, &path_options, &cut_opts)?;
        let power = params.power as i32;
        let feed_rate = params.feed as i32;
        let bundle = laser_core::gcode::write_steps_body_with_analysis(
            &planned.steps,
            &laser_core::gcode::WriterOptions {
                width_mm,
                height_mm,
                power,
                feed_rate,
                auto_close: false,
                laser_mode: "M4",
                power_scale: None,
            },
            params.passes,
            false,
            cur_machine_xy,
            &motion.profile,
        )
        .map_err(|e| e.to_string())?;
        cur_machine_xy = bundle.last_xy;
        total_raw_timing.0 += bundle.raw_timing.0;
        total_raw_timing.1 += bundle.raw_timing.1;
        total_raw_timing.2 += bundle.raw_timing.2;
        total_raw_timing.3 += bundle.raw_timing.3;
        combined_hull_points.extend(bundle.burn_hull_points);
        let est_secs = (bundle.time_estimate.estimated_seconds * 10.0).round() / 10.0;
        if let Some(w) = cut_feed_exceeds_max_rate_warning(params.feed, &motion)
            && !warnings.contains(&w)
        {
            warnings.push(w);
        }
        let cut_val = cut_options_json(&cut_opts, cut_report.as_ref(), &cut_from_mat);
        cut_preview_paths = planned.paths;

        let cut_air = active_cut.as_ref().and_then(|(s, _, _)| s.air);
        let mut meta = Map::new();
        meta.insert("kind".into(), json!("cut"));
        meta.insert("label".into(), json!("切割"));
        meta.insert("mode".into(), json!("cut"));
        meta.insert("elements".into(), json!(elem_count));
        meta.insert("power".into(), json!(power));
        meta.insert("power_scale".into(), json!(1000));
        meta.insert("power_percent".into(), power_percent_json(power));
        meta.insert("feed_rate".into(), json!(feed_rate));
        meta.insert("passes".into(), json!(params.passes));
        meta.insert("air".into(), json!(cut_air.is_some()));
        meta.insert(
            "air_command".into(),
            json!(cut_air.map(AirAssistCommand::as_str)),
        );
        meta.insert("laser_mode".into(), json!("M4"));
        meta.insert("estimated_seconds".into(), json!(est_secs));
        meta.insert("cut_options".into(), cut_val.clone());
        record_layer_param_source(&mut meta, param_source);
        cut_json = Some(cut_val);
        layer_meta.push(meta);
        layer_bodies.push(
            CompactLayerBody::untrusted(
                LayerKind::Cut,
                power,
                feed_rate,
                params.passes,
                "M4",
                cut_air,
                bundle.body_bytes,
            )
            .trusted_from_writer(bundle.code_lines, bundle.ends_with_s0),
        );
    }

    let has_compact_modal = raster_artifacts
        .as_ref()
        .is_some_and(|(_, extras, _, _, _)| extras.compact_modal);
    let (gcode_str, spans, gcode_lines) = laser_core::gcode::write_layered_job_compact_at_head(
        &layer_bodies,
        Some(1000),
        has_compact_modal,
        head_origin,
    )
    .map_err(str::to_owned)?;
    if let Some((sx, sy)) = head_origin {
        let round_3 = |v: f64| {
            let r = (v * 1000.0).round_ties_even() / 1000.0;
            if r == 0.0 { 0.0 } else { r }
        };
        let (hx, hy) = (round_3(sx), round_3(sy));
        let ret =
            laser_core::gcode::estimate_rapid_move_raw(cur_machine_xy, (hx, hy), &motion.profile);
        total_raw_timing.0 += ret.0;
        total_raw_timing.1 += ret.1;
        total_raw_timing.2 += ret.2;
        total_raw_timing.3 += ret.3;
        for pt in &mut combined_hull_points {
            pt.0 -= hx;
            pt.1 -= hy;
        }
    }
    for (index, (meta, span)) in layer_meta.iter_mut().zip(spans.iter()).enumerate() {
        debug_assert_eq!(
            meta.get("kind").and_then(Value::as_str),
            Some(span.kind.as_str())
        );
        meta.insert("index".into(), json!(index + 1));
        meta.insert("lines".into(), json!([span.start_line, span.end_line]));
    }

    let root = generated_root.ok_or("生成目录未配置")?;
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let id = next_artifact_id("draw");

    let img_name = format!("{id}.png");
    std::fs::write(root.join(&img_name), &image_bytes).map_err(|e| e.to_string())?;

    let raster_img_name = if let Some((raster_bytes, _, _, _)) = &raster_decoded {
        let name = format!("{id}.raster.png");
        std::fs::write(root.join(&name), raster_bytes).map_err(|e| e.to_string())?;
        Some(name)
    } else {
        None
    };

    let scene_name = format!("{id}.scene.json");
    let scene_bytes = serde_json::to_vec_pretty(&scene_value).map_err(|e| e.to_string())?;
    std::fs::write(root.join(&scene_name), scene_bytes).map_err(|e| e.to_string())?;

    let path_preview_name = format!("{id}.path.png");
    let preview_scale = (1024.0 / width_mm.max(height_mm)).max(1.0);
    let layered_rgba = laser_core::gcode::preview_layered_rgba(
        raster_preview_layer
            .as_ref()
            .map(|(gray, rect)| (gray, *rect)),
        &engrave_preview_paths,
        &cut_preview_paths,
        (width_mm * preview_scale).ceil().max(1.0) as u32,
        (height_mm * preview_scale).ceil().max(1.0) as u32,
        width_mm,
        height_mm,
    )
    .map_err(str::to_owned)?;
    save_fast_rgba_png(&layered_rgba, &root.join(&path_preview_name))?;

    // 合并后的 G-code 文件只落盘一次、只计算一次 SHA-256，算完不再修改
    let gcode_name = format!("{id}.gcode");
    std::fs::write(root.join(&gcode_name), gcode_str.as_bytes()).map_err(|e| e.to_string())?;
    let gcode_sha = crate::sha256_hex(gcode_str.as_bytes());

    let estimate = laser_core::gcode::summarize_time_estimate(
        total_raw_timing.0,
        total_raw_timing.1,
        total_raw_timing.2,
        total_raw_timing.3,
    );
    let combined_hull = laser_core::gcode::convex_hull(combined_hull_points);

    let used_air_cmd = layer_bodies.iter().find_map(|l| l.air);
    let mut res_map = Map::new();
    res_map.insert("actual_params".into(), Value::Null);
    res_map.insert(
        "air_assist".into(),
        json!({
            "used": used_air_cmd.is_some(),
            "command": used_air_cmd.map(AirAssistCommand::as_str),
            "capability": crate::connection::air_assist_capability_json(known_air),
        }),
    );
    res_map.insert(
        "layers".into(),
        Value::Array(layer_meta.into_iter().map(Value::Object).collect()),
    );
    res_map.insert("image_file".into(), Value::String(img_name));
    if let Some(raster_name) = raster_img_name {
        res_map.insert("raster_image_file".into(), Value::String(raster_name));
    }
    res_map.insert("gcode_file".into(), Value::String(gcode_name));
    res_map.insert("gcode_sha256".into(), Value::String(gcode_sha));
    res_map.insert("gcode_lines".into(), json!(gcode_lines));
    res_map.insert("gcode_bytes".into(), json!(gcode_str.len()));
    res_map.insert("scene_file".into(), Value::String(scene_name));
    res_map.insert("path_preview_file".into(), Value::String(path_preview_name));
    res_map.insert("material".into(), Value::String(material.to_string()));
    res_map.insert("thickness_mm".into(), json!(thickness));
    res_map.insert("width_mm".into(), json!(width_mm));
    res_map.insert("height_mm".into(), json!(height_mm));
    res_map.insert("auto_fitted".into(), json!(draw_auto_fitted));
    if let Some(shrunk) = native_layout {
        res_map.insert("native_size".into(), json!(true));
        res_map.insert(
            "fit_note".into(),
            json!(if shrunk {
                format!(
                    "导入图形按原尺寸会超出机器幅面，已等比缩小到 {width_mm:.1} × {height_mm:.1} mm（四周留了余量，没有拉满行程）"
                )
            } else {
                format!("宽 / 高留空：导入图形按原尺寸 1:1 输出，成品 {width_mm:.1} × {height_mm:.1} mm")
            }),
        );
    } else if draw_auto_fitted {
        res_map.insert(
            "fit_note".into(),
            json!(format!(
                "画板按 0.1 mm/像素会超出机器幅面，已等比缩小到 {width_mm:.1} × {height_mm:.1} mm（四周留了余量，没有拉满行程）"
            )),
        );
    }
    res_map.insert("mode".into(), json!("layers"));
    if !ignored_labels.is_empty() {
        res_map.insert(
            "layer_note".into(),
            json!(format!("已忽略空图层：{}", ignored_labels.join("、"))),
        );
    }
    let has_engrave = engrave_extra.is_some();
    if let Some((fill_val, removed, stats)) = engrave_extra {
        res_map.insert("path_optimization".into(), stats);
        res_map.insert("fill_options".into(), json!(fill_val));
        res_map.insert("removed_duplicates".into(), json!(removed));
    }
    if let Some((meta, extras, gray_power, interval_scale, scan)) = &raster_artifacts {
        if let Some(scale) = interval_scale {
            res_map.insert("line_interval_scale".into(), json!(scale));
        }
        insert_raster_fields_meta(&mut res_map, meta, extras, scan, *gray_power);
    }
    res_map.insert(
        "laser_mode".into(),
        json!(if has_cut { "cut" } else { "engrave" }),
    );
    if let Some(cut) = cut_json {
        res_map.insert("cut_options".into(), cut);
    }
    res_map.insert(
        "engrave_route".into(),
        json!(if raster_artifacts.is_some() && !has_engrave && !has_cut {
            "image"
        } else {
            "vector"
        }),
    );
    res_map.insert("origin".into(), json!(origin.as_str()));
    res_map.insert(
        "origin_note".into(),
        json!(match origin {
            laser_core::engine::TextOrigin::Center => "开刻前把激光头移到图案中心",
            laser_core::engine::TextOrigin::LowerLeft => "开刻前把激光头移到图案左下角",
        }),
    );
    res_map.insert(
        "frame_mm".into(),
        pattern_frame_mm(origin, width_mm, height_mm, 0.0),
    );
    res_map.insert(
        "frame_hull_mm".into(),
        frame_hull_points_json(combined_hull.as_deref()),
    );
    res_map.insert(
        "time_estimate".into(),
        time_estimate_json(&estimate, &motion),
    );
    if let Some(limit_meta) = raster_link_limit {
        res_map.insert("link_feed_limit".into(), limit_meta);
    }
    if !warnings.is_empty() {
        res_map.insert("warnings".into(), json!(warnings));
    }
    if let Some(param_source) = top_param_source {
        res_map.insert("param_source".into(), param_source);
    }
    res_map.insert("fingerprint".into(), Value::String(fingerprint));

    Ok(res_map)
}
