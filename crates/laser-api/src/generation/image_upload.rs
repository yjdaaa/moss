//! 图片与 G-code 上传预览：图片模式（对齐 LightBurn Image Mode）与 G-code 文件解析出的轨迹预览。

use super::*;

/// 图片预览 `line_interval_scale`（行间距 = 材料推荐线距 × 倍数）的取值范围，前端质量预设用 1.5 / 1 / 0.8。
const IMAGE_INTERVAL_SCALE_RANGE: (f64, f64) = (0.5, 3.0);

/// 图片预览里对齐 LightBurn Image Mode 的可选字段（2026-11-16，技术书 r38）。
/// 值域在这里先校验；与像素间距相关的（网点网格、点宽补偿）在得到实际行间距后再查。
/// 2026-11-17（技术书 r45）创作画板转图片同样用它。
pub(super) struct ImageModeExtras {
    pub(super) negative: bool,
    pub(super) pass_through: bool,
    pub(super) halftone_cell_mm: Option<f64>,
    pub(super) halftone_angle_deg: f64,
    pub(super) gray_levels: u8,
    pub(super) gray_min_power_percent: f64,
    pub(super) dot_width_mm: f64,
    /// 中间调伽马（默认 1 不改；`> 1` 中间调更深，融合技术书 r107）
    pub(super) midtone_gamma: f64,
    /// 中间调伽马来源（r111：`"request"` | `"machine"` | `"default"`）
    pub(super) midtone_gamma_source: &'static str,
    /// 可选实验性紧缩模态 G-code v2 开关（默认 false，不影响默认逐字节输出；待真机实测评估）。
    pub(super) compact_modal: bool,
}

impl ImageModeExtras {
    pub(super) fn parse(
        object: &serde_json::Map<String, serde_json::Value>,
        number: &dyn Fn(&str) -> Result<Option<f64>, String>,
        machine_midtone_gamma: Option<f64>,
    ) -> Result<Self, String> {
        let flag = |key: &str| match object.get(key) {
            None | Some(serde_json::Value::Null) => Ok(false),
            Some(serde_json::Value::Bool(value)) => Ok(*value),
            Some(_) => Err(format!("{key} 必须是 true 或 false")),
        };
        let halftone_cell_mm = match (number("halftone_cell_mm")?, number("halftone_lpi")?) {
            (Some(_), Some(_)) => {
                return Err("halftone_cell_mm 与 halftone_lpi 只能给一个".into());
            }
            (Some(cell), None) if cell > 0.0 => Some(cell),
            (Some(_), None) => return Err("halftone_cell_mm 必须大于 0".into()),
            (None, Some(lpi)) if (2.54..=508.0).contains(&lpi) => Some(25.4 / lpi),
            (None, Some(_)) => return Err("halftone_lpi 必须在 2.54 ~ 508 之间".into()),
            (None, None) => None,
        };
        let gray_levels = match number("gray_levels")? {
            None => laser_core::image_job::DEFAULT_GRAY_LEVELS,
            Some(value)
                if value.fract() == 0.0
                    && (f64::from(laser_core::image_job::MIN_GRAY_LEVELS)
                        ..=f64::from(laser_core::image_job::MAX_GRAY_LEVELS))
                        .contains(&value) =>
            {
                value as u8
            }
            Some(_) => {
                return Err(format!(
                    "gray_levels 必须是 {} ~ {} 的整数",
                    laser_core::image_job::MIN_GRAY_LEVELS,
                    laser_core::image_job::MAX_GRAY_LEVELS
                ));
            }
        };
        let gray_min_power_percent = match number("gray_min_power_percent")? {
            None => 0.0,
            Some(value) if (0.0..100.0).contains(&value) => value,
            Some(_) => return Err("gray_min_power_percent 必须在 0 ~ 100 之间（不含 100）".into()),
        };
        let dot_width_mm = match number("dot_width_mm")? {
            None => 0.0,
            Some(value) if value >= 0.0 => value,
            Some(_) => return Err("dot_width_mm 不能为负数".into()),
        };
        let (midtone_gamma, midtone_gamma_source) = match number("midtone_gamma")? {
            Some(value)
                if (laser_core::image_job::MIN_MIDTONE_GAMMA
                    ..=laser_core::image_job::MAX_MIDTONE_GAMMA)
                    .contains(&value) =>
            {
                (value, "request")
            }
            Some(_) => {
                return Err(format!(
                    "midtone_gamma 必须在 {} ~ {} 之间",
                    laser_core::image_job::MIN_MIDTONE_GAMMA,
                    laser_core::image_job::MAX_MIDTONE_GAMMA
                ));
            }
            None => match machine_midtone_gamma.filter(|v| {
                v.is_finite()
                    && (laser_core::image_job::MIN_MIDTONE_GAMMA
                        ..=laser_core::image_job::MAX_MIDTONE_GAMMA)
                        .contains(v)
            }) {
                Some(value) => (value, "machine"),
                None => (1.0, "default"),
            },
        };
        Ok(Self {
            negative: flag("negative")?,
            pass_through: flag("pass_through")?,
            halftone_cell_mm,
            halftone_angle_deg: number("halftone_angle_deg")?
                .unwrap_or(laser_core::image_job::DEFAULT_HALFTONE_ANGLE_DEG),
            gray_levels,
            gray_min_power_percent,
            dot_width_mm,
            midtone_gamma,
            midtone_gamma_source,
            compact_modal: flag("compact_modal")?,
        })
    }
}

/// 位图扫描的过扫描、双向与扫描偏移（2026-11-17 技术书 r45，对齐 LightBurn 图片层）：读请求 `fill_options`
/// （没写的键取材料库光栅条目随材料保存的值），过扫描省略或 `auto` 时按速度与加速度自动算（下限 1 mm），
/// 扫描偏移可按速度查表；偏移的一半不能超过过扫描。
pub(super) fn raster_scan_options(
    object: &serde_json::Map<String, serde_json::Value>,
    feed_rate: f64,
    motion: &MachineMotion,
    recommendation: Option<&laser_core::material::Recommendation>,
) -> Result<ParsedFill, String> {
    let (request, from_material) = merge_layer_options(
        object.get("fill_options"),
        recommendation.and_then(|r| {
            r.params
                .layer_options(laser_contracts::MATERIAL_FILL_OPTIONS_KEY)
        }),
        laser_contracts::MATERIAL_FILL_OPTION_KEYS,
    );
    let mut parsed = parse_fill_options(request.as_ref(), feed_rate, motion.overscan_accel())?;
    parsed.from_material = from_material;
    let options = &parsed.options;
    if options.bidirectional && options.scan_offset_mm.abs() / 2.0 > options.overscan_mm + 1e-9 {
        return Err(format!(
            "扫描偏移的一半（{:.2} mm）不能超过过扫描（{:.2} mm），请加大过扫描或改成自动",
            options.scan_offset_mm.abs() / 2.0,
            options.overscan_mm
        ));
    }
    Ok(parsed)
}

pub(super) struct RasterFieldMeta {
    pub(super) pixel_size_mm: f64,
    pub(super) mode: laser_core::image_job::ToneMode,
    pub(super) threshold: Option<u8>,
    pub(super) negative: bool,
    pub(super) pass_through: bool,
    pub(super) halftone_cell_mm: Option<f64>,
    pub(super) halftone_angle_deg: Option<f64>,
    pub(super) gray_levels: Option<u8>,
}

impl RasterFieldMeta {
    pub(super) fn from_stage2(
        spec: &laser_core::image_job::RasterGridSpec,
        stage2: &crate::raster_dag_cache::Stage2Entry,
        extras: &ImageModeExtras,
    ) -> Self {
        Self {
            pixel_size_mm: spec.pixel_size_mm,
            mode: stage2.resolved_mode,
            threshold: stage2.resolved_threshold,
            negative: extras.negative,
            pass_through: extras.pass_through,
            halftone_cell_mm: stage2.resolved_halftone_cell_mm,
            halftone_angle_deg: stage2.resolved_halftone_angle_deg,
            gray_levels: stage2.resolved_gray_levels,
        }
    }
}

pub(super) fn resolve_stage0_for_bytes(
    image_bytes: &[u8],
    dag_cache: Option<&crate::raster_dag_cache::RasterDagCache>,
) -> Result<([u8; 32], crate::raster_dag_cache::Stage0Entry), String> {
    use std::sync::Arc;
    use std::sync::atomic::AtomicU64;
    let raw_sha256 = crate::sha256_bytes(image_bytes);
    let key = crate::raster_dag_cache::Stage0Key { raw_sha256 };
    if let Some(entry) = dag_cache.and_then(|c| c.get_stage0(&key)) {
        return Ok((raw_sha256, entry));
    }
    let decoded =
        image::load_from_memory(image_bytes).map_err(|e| format!("解析图片格式失败: {e}"))?;
    let has_alpha = decoded.color().has_alpha();
    let is_png = image_bytes.starts_with(b"\x89PNG\r\n\x1a\n");
    let luma_img = laser_core::image_job::flatten_on_white(&decoded);
    let (w, h) = (luma_img.width() as usize, luma_img.height() as usize);
    let flat_luma = Arc::new(laser_core::raster::FlatGrid {
        width: w,
        height: h,
        data: luma_img.into_raw(),
    });
    let sha_hex = hex::encode(raw_sha256);
    let entry = crate::raster_dag_cache::Stage0Entry {
        flat_luma,
        has_alpha,
        is_png,
        source_png_name: format!("img-src-{}-source.png", &sha_hex[..24]),
        source_png_len: Arc::new(AtomicU64::new(0)),
    };
    if let Some(cache) = dag_cache {
        cache.insert_stage0(key, entry.clone());
    }
    Ok((raw_sha256, entry))
}

fn resolve_stage0_for_path(
    image_path: &std::path::Path,
    dag_cache: Option<&crate::raster_dag_cache::RasterDagCache>,
) -> Result<
    (
        [u8; 32],
        crate::raster_dag_cache::Stage0Entry,
        Option<Vec<u8>>,
    ),
    String,
> {
    if let Some(cache) = dag_cache
        && let Some(raw_sha256) = cache.lookup_immutable_file_digest(image_path)
        && let Some(entry) = cache.get_stage0(&crate::raster_dag_cache::Stage0Key { raw_sha256 })
    {
        return Ok((raw_sha256, entry, None));
    }
    let image_bytes = std::fs::read(image_path).map_err(|e| format!("读取素材失败: {e}"))?;
    let (raw_sha256, entry) = resolve_stage0_for_bytes(&image_bytes, dag_cache)?;
    // 对进程重启前已存在于 uploads/ 或 generated/ 的内容哈希托管文件，在首次读盘后回填不可变摘要索引，
    // 后续调参即可经 FileStamp 核验免读盘直命中 Stage 0/1/2
    if let Some(cache) = dag_cache
        && image_path
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(crate::files::is_immutable_managed_image_name)
    {
        cache.register_immutable_file(image_path, raw_sha256);
    }
    Ok((raw_sha256, entry, Some(image_bytes)))
}

pub(super) fn resolve_stage2_raster(
    raw_sha256: [u8; 32],
    stage0: &crate::raster_dag_cache::Stage0Entry,
    raster_options: &laser_core::image_job::ImageRasterOptions,
    dag_cache: Option<&crate::raster_dag_cache::RasterDagCache>,
) -> Result<
    (
        laser_core::image_job::RasterGridSpec,
        crate::raster_dag_cache::Stage2Entry,
    ),
    String,
> {
    use std::sync::Arc;
    let src_w = stage0.flat_luma.width as u32;
    let src_h = stage0.flat_luma.height as u32;
    let spec = laser_core::image_job::resolve_raster_grid_spec(src_w, src_h, raster_options)?;
    let stage1_key = crate::raster_dag_cache::Stage1Key {
        raw_sha256,
        grid_w: spec.grid_width,
        grid_h: spec.grid_height,
        negative: raster_options.negative,
    };
    let stage2_key = crate::raster_dag_cache::Stage2Key::from_options(
        stage1_key,
        raster_options,
        spec.pixel_size_mm,
    );
    if let Some(hit) = dag_cache.and_then(|c| c.get_stage2(&stage2_key)) {
        return Ok((spec, hit));
    }

    let resampled = if let Some(hit) = dag_cache.and_then(|c| c.get_stage1(&stage1_key)) {
        hit.resampled
    } else {
        let grid =
            if spec.grid_width == src_w && spec.grid_height == src_h && !raster_options.negative {
                Arc::clone(&stage0.flat_luma)
            } else {
                Arc::new(laser_core::image_job::resample_raster_stage1(
                    &stage0.flat_luma,
                    spec.grid_width,
                    spec.grid_height,
                    raster_options.negative,
                ))
            };
        if let Some(cache) = dag_cache {
            cache.insert_stage1(
                stage1_key,
                crate::raster_dag_cache::Stage1Entry {
                    resampled: Arc::clone(&grid),
                },
            );
        }
        grid
    };

    let prepared =
        laser_core::image_job::prepare_raster_from_stage1(&resampled, &spec, raster_options)?;
    let raster_plan = if prepared.levels.is_none() {
        Some(Arc::new(
            laser_core::raster::raster_plan_flat(&prepared.bitmap, "horizontal", "scanline")
                .map_err(|e| e.to_string())?,
        ))
    } else {
        None
    };
    let preview_png = Arc::new(prepared.encode_preview_png()?);
    let preview_sha = crate::sha256_hex(&preview_png);
    let preview_png_name = format!("img-pv-{}.png", &preview_sha[..24]);
    let entry = crate::raster_dag_cache::Stage2Entry {
        bitmap: Arc::new(prepared.bitmap),
        levels: prepared.levels.map(Arc::new),
        resolved_mode: prepared.mode,
        resolved_threshold: prepared.threshold,
        resolved_gray_levels: prepared.gray_levels,
        resolved_halftone_cell_mm: prepared.halftone_cell_mm,
        resolved_halftone_angle_deg: prepared.halftone_angle_deg,
        raster_plan,
        preview_png,
        preview_png_name,
    };
    if let Some(cache) = dag_cache {
        cache.insert_stage2(stage2_key, entry.clone());
    }
    Ok((spec, entry))
}

pub(super) struct RasterWriteParams<'a> {
    pub(super) extras: &'a ImageModeExtras,
    pub(super) scan: &'a ParsedFill,
    pub(super) material: &'a str,
    pub(super) power: i32,
    pub(super) feed_rate: i32,
    pub(super) passes: u32,
    pub(super) work_area: (f64, f64),
    pub(super) origin_offset_mm: (f64, f64),
    pub(super) head_origin: Option<(f64, f64)>,
}

pub(super) fn prepare_raster_writer_from_spec(
    pixel_size_mm: f64,
    has_levels: bool,
    gray_levels: Option<u8>,
    params: &RasterWriteParams<'_>,
) -> Result<(laser_core::gcode::RasterWriterOptions, Option<(i32, i32)>), String> {
    if params.extras.dot_width_mm >= pixel_size_mm {
        return Err(format!(
            "dot_width_mm（点宽补偿）必须小于行间距 {pixel_size_mm:.3} mm，收到 {:.3} mm",
            params.extras.dot_width_mm
        ));
    }
    let bidirectional = params.scan.options.bidirectional;
    let writer_options = laser_core::gcode::RasterWriterOptions {
        pixel_size_mm,
        overscan_mm: params.scan.options.overscan_mm,
        work_area_width_mm: params.work_area.0,
        work_area_height_mm: params.work_area.1,
        power: params.power,
        feed_rate: params.feed_rate,
        laser_mode: "M4",
        snake_scan: bidirectional,
        material: Some(params.material.to_string()),
        safety_note: None,
        power_scale: None,
        dot_width_mm: params.extras.dot_width_mm,
        scan_offset_mm: if bidirectional {
            params.scan.options.scan_offset_mm
        } else {
            0.0
        },
        origin_offset_mm: params.origin_offset_mm,
        compact_modal: params.extras.compact_modal,
    };
    let gray_power = if has_levels && gray_levels.is_some() {
        let min_power = (params.extras.gray_min_power_percent * 10.0).round() as i32;
        if min_power >= params.power {
            return Err(format!(
                "gray_min_power_percent（灰度最小功率）{}% 必须小于本次最大功率 {:.1}%",
                params.extras.gray_min_power_percent,
                f64::from(params.power) / 10.0
            ));
        }
        Some((min_power, params.power))
    } else {
        None
    };
    Ok((writer_options, gray_power))
}

/// 从 Stage 2 DAG 缓存条目构建多图层合成所需的灰度预览图（复用缓存二值/分级网格）。
pub(super) fn stage2_preview_gray_image(
    spec: &laser_core::image_job::RasterGridSpec,
    stage2: &crate::raster_dag_cache::Stage2Entry,
) -> image::GrayImage {
    match (stage2.levels.as_deref(), stage2.resolved_gray_levels) {
        (Some(levels), Some(count)) => {
            let top = f64::from(count.max(2) - 1);
            let mut lut = [0_u8; 256];
            for (lv, slot) in lut.iter_mut().enumerate().take(usize::from(count.max(2))) {
                *slot = (255.0 - f64::from(lv as u8) * 255.0 / top)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
            let data: Vec<u8> = levels.data.iter().map(|&lv| lut[usize::from(lv)]).collect();
            image::GrayImage::from_raw(spec.grid_width, spec.grid_height, data)
                .expect("stage2 grayscale levels match grid dimensions")
        }
        _ => image::GrayImage::from_raw(
            spec.grid_width,
            spec.grid_height,
            stage2.bitmap.data.clone(),
        )
        .expect("stage2 binary bitmap matches grid dimensions"),
    }
}

/// 从 Stage 2 DAG 缓存条目写出紧凑位图层程序体并直连 IR 分析（供多图层画板任务复用 Stage 1/2 缓存与 `RasterPlan`）。
pub(super) fn write_stage2_raster_layer_body_with_analysis(
    spec: &laser_core::image_job::RasterGridSpec,
    stage2: &crate::raster_dag_cache::Stage2Entry,
    write_params: &RasterWriteParams<'_>,
    profile: &laser_core::gcode::MotionProfile,
) -> Result<(laser_core::gcode::RasterLayerBodyBundle, Option<(i32, i32)>), String> {
    let (writer_options, gray_power) = prepare_raster_writer_from_spec(
        spec.pixel_size_mm,
        stage2.levels.is_some(),
        stage2.resolved_gray_levels,
        write_params,
    )?;
    if let (Some(levels), Some(count), Some((min_power, _))) = (
        stage2.levels.as_deref(),
        stage2.resolved_gray_levels,
        gray_power,
    ) {
        let table = laser_core::raster::grayscale_power_table(count, min_power, write_params.power);
        let bundle =
            laser_core::gcode::write_grayscale_raster_layer_body_flat_with_analysis_at_head(
                levels,
                &table,
                &writer_options,
                write_params.passes,
                write_params.head_origin,
                profile,
            )
            .map_err(|e| e.to_string())?;
        Ok((bundle, gray_power))
    } else {
        let owned_plan;
        let plan = match stage2.raster_plan.as_deref() {
            Some(cached) => cached,
            None => {
                owned_plan =
                    laser_core::raster::raster_plan_flat(&stage2.bitmap, "horizontal", "scanline")
                        .map_err(|e| e.to_string())?;
                &owned_plan
            }
        };
        let bundle = laser_core::gcode::write_raster_layer_body_with_analysis_at_head(
            plan,
            spec.grid_width as usize,
            spec.grid_height as usize,
            &writer_options,
            write_params.passes,
            write_params.head_origin,
            profile,
        )
        .map_err(|e| e.to_string())?;
        Ok((bundle, None))
    }
}

/// 从 Stage 2 DAG 缓存条目并行写位图 G-code 并直连 IR 分析（复用缓存 `RasterPlan` / `levels`，零重复规划）。
pub(super) fn write_stage2_raster_with_analysis(
    spec: &laser_core::image_job::RasterGridSpec,
    stage2: &crate::raster_dag_cache::Stage2Entry,
    write_params: &RasterWriteParams<'_>,
    profile: &laser_core::gcode::MotionProfile,
) -> Result<(laser_core::gcode::RasterGcodeBundle, Option<(i32, i32)>), String> {
    let (writer_options, gray_power) = prepare_raster_writer_from_spec(
        spec.pixel_size_mm,
        stage2.levels.is_some(),
        stage2.resolved_gray_levels,
        write_params,
    )?;
    if let (Some(levels), Some(count), Some((min_power, _))) = (
        stage2.levels.as_deref(),
        stage2.resolved_gray_levels,
        gray_power,
    ) {
        let table = laser_core::raster::grayscale_power_table(count, min_power, write_params.power);
        let bundle = laser_core::gcode::write_grayscale_raster_flat_with_analysis_at_head(
            levels,
            &table,
            &writer_options,
            write_params.passes,
            write_params.head_origin,
            profile,
        )
        .map_err(|e| e.to_string())?;
        Ok((bundle, gray_power))
    } else {
        let owned_plan;
        let plan = match stage2.raster_plan.as_deref() {
            Some(cached) => cached,
            None => {
                owned_plan =
                    laser_core::raster::raster_plan_flat(&stage2.bitmap, "horizontal", "scanline")
                        .map_err(|e| e.to_string())?;
                &owned_plan
            }
        };
        let bundle = laser_core::gcode::write_raster_with_analysis_at_head(
            plan,
            spec.grid_width as usize,
            spec.grid_height as usize,
            &writer_options,
            write_params.passes,
            write_params.head_origin,
            profile,
        )
        .map_err(|e| e.to_string())?;
        Ok((bundle, None))
    }
}

/// 从 Stage 2 DAG 缓存条目仅构建延迟物化句柄（跳过几十 MB 文本序列化，同步产出工时、凸包与 `MTPB` v1）。
pub(super) fn prepare_stage2_raster_deferred(
    spec: &laser_core::image_job::RasterGridSpec,
    stage2: &crate::raster_dag_cache::Stage2Entry,
    write_params: &RasterWriteParams<'_>,
    profile: &laser_core::gcode::MotionProfile,
) -> Result<(laser_core::gcode::DeferredRasterGcode, Option<(i32, i32)>), String> {
    let (writer_options, gray_power) = prepare_raster_writer_from_spec(
        spec.pixel_size_mm,
        stage2.levels.is_some(),
        stage2.resolved_gray_levels,
        write_params,
    )?;
    if let (Some(levels), Some(count), Some((min_power, _))) = (
        stage2.levels.as_deref(),
        stage2.resolved_gray_levels,
        gray_power,
    ) {
        let table = laser_core::raster::grayscale_power_table(count, min_power, write_params.power);
        let deferred = laser_core::gcode::prepare_grayscale_raster_deferred_at_head(
            levels,
            &table,
            &writer_options,
            write_params.passes,
            write_params.head_origin,
            profile,
        )
        .map_err(|e| e.to_string())?;
        Ok((deferred, gray_power))
    } else {
        let owned_plan;
        let plan = match stage2.raster_plan.as_deref() {
            Some(cached) => cached,
            None => {
                owned_plan =
                    laser_core::raster::raster_plan_flat(&stage2.bitmap, "horizontal", "scanline")
                        .map_err(|e| e.to_string())?;
                &owned_plan
            }
        };
        let deferred = laser_core::gcode::prepare_raster_deferred_at_head(
            plan,
            spec.grid_width as usize,
            spec.grid_height as usize,
            &writer_options,
            write_params.passes,
            write_params.head_origin,
            profile,
        )
        .map_err(|e| e.to_string())?;
        Ok((deferred, None))
    }
}

/// 回显位图的转换方式与扫描设置（工作台图片与画板转图片共用）。
pub(super) fn insert_raster_fields_meta(
    res: &mut serde_json::Map<String, serde_json::Value>,
    meta: &RasterFieldMeta,
    extras: &ImageModeExtras,
    scan: &ParsedFill,
    gray_power: Option<(i32, i32)>,
) {
    res.insert(
        "pixel_size_mm".into(),
        serde_json::json!(meta.pixel_size_mm),
    );
    res.insert("image_mode".into(), serde_json::json!(meta.mode.as_str()));
    if let Some(value) = meta.threshold {
        res.insert("threshold".into(), serde_json::json!(value));
    }
    res.insert("negative".into(), serde_json::json!(meta.negative));
    res.insert("pass_through".into(), serde_json::json!(meta.pass_through));
    res.insert(
        "dot_width_mm".into(),
        serde_json::json!(extras.dot_width_mm),
    );
    res.insert(
        "midtone_gamma".into(),
        serde_json::json!(extras.midtone_gamma),
    );
    res.insert(
        "midtone_gamma_source".into(),
        serde_json::json!(extras.midtone_gamma_source),
    );
    if extras.compact_modal {
        res.insert("compact_modal".into(), serde_json::json!(true));
    }
    if let (Some(cell), Some(angle)) = (meta.halftone_cell_mm, meta.halftone_angle_deg) {
        res.insert("halftone_cell_mm".into(), serde_json::json!(cell));
        res.insert("halftone_lpi".into(), serde_json::json!(25.4 / cell));
        res.insert("halftone_angle_deg".into(), serde_json::json!(angle));
    }
    if let (Some(count), Some((min_power, max_power))) = (meta.gray_levels, gray_power) {
        res.insert("gray_levels".into(), serde_json::json!(count));
        res.insert("gray_min_power".into(), serde_json::json!(min_power));
        res.insert("gray_max_power".into(), serde_json::json!(max_power));
        res.insert(
            "gray_min_power_percent".into(),
            serde_json::json!(extras.gray_min_power_percent),
        );
    }
    res.insert(
        "scan_options".into(),
        serde_json::json!({
            "overscan_mm": scan.options.overscan_mm,
            "overscan_auto": scan.auto,
            "bidirectional": scan.options.bidirectional,
            "scan_offset_mm": if scan.options.bidirectional { scan.options.scan_offset_mm } else { 0.0 },
            "scan_offset_origin": scan.scan_offset_origin,
            "scan_offset_table": scan.offset_table,
            "from_material": scan.from_material,
        }),
    );
}

pub(crate) fn generate_image_or_gcode_artifacts_with_caches(
    object: &serde_json::Map<String, serde_json::Value>,
    upload_root: Option<&std::path::Path>,
    generated_root: Option<&std::path::Path>,
    preview_roots: &[std::path::PathBuf],
    materials: &ResolvedMaterialLibrary,
    uploaded_gcode_known_air: Option<laser_contracts::AirAssistCapability>,
    caches: GenerationCaches<'_>,
) -> Result<Option<GeneratedArtifacts>, String> {
    // 2026-11-16：工时按机器加速度估算（请求 `machine_motion`，缺省按默认值）
    let motion = parse_machine_motion(object)?;
    let defer_gcode = parse_defer_gcode(object)?;
    let origin = parse_pattern_origin(object)?;
    let source_type = object
        .get("source_type")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let material = object
        .get("material")
        .and_then(|v| v.as_str())
        .unwrap_or("椴木");
    let thickness = parse_float(object.get("thickness_mm"), "thickness_mm", 3.0).unwrap_or(3.0);

    let root = generated_root
        .or(upload_root)
        .ok_or("生成与上传目录未配置")?;
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;

    if source_type == "image" {
        let image_file = object
            .get("image_file")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if image_file.is_empty() {
            return Err("未指定图片素材路径".into());
        }

        let mut allowed_roots = preview_roots.to_vec();
        if let Some(up) = upload_root
            && !allowed_roots.iter().any(|existing| existing == up)
        {
            allowed_roots.push(up.to_path_buf());
        }
        let image_path = resolve_preview_file(std::path::Path::new(image_file), &allowed_roots)
            .map_err(|_| "找不到指定的素材图片文件".to_string())?;

        // Stage 0：命中不可变上传摘要与 Stage 0 DAG 缓存时零读盘、零 PNG 解码与展平
        let (raw_sha256, stage0, raw_image_bytes) =
            resolve_stage0_for_path(&image_path, caches.raster_dag)?;
        let src_w = stage0.flat_luma.width as u32;
        let src_h = stage0.flat_luma.height as u32;
        if src_w == 0 || src_h == 0 {
            return Err("图片尺寸为 0".into());
        }

        let laser_mode = object
            .get("laser_mode")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("engrave");
        let engraving_mode = object
            .get("engraving_mode")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("raster");
        let is_cut =
            laser_mode.eq_ignore_ascii_case("cut") || engraving_mode.eq_ignore_ascii_case("cut");
        let is_outline = is_cut || engraving_mode.eq_ignore_ascii_case("outline");
        let (recommendation, rec_origin) = match materials.recommend(
            material,
            thickness,
            if is_cut { "cut" } else { laser_mode },
            if is_cut {
                None
            } else {
                Some(if is_outline {
                    "outline"
                } else {
                    engraving_mode
                })
            },
            1000.0,
        ) {
            Some((rec, origin)) => (Some(rec), origin),
            None => (None, None),
        };
        let power = recommendation
            .as_ref()
            .map(|r| r.params.laser_max_power)
            .unwrap_or(400);
        let feed_rate = recommendation
            .as_ref()
            .map(|r| r.params.feed_rate)
            .unwrap_or(1500);
        let material_pixel = recommendation
            .as_ref()
            .map(|r| r.params.pixel_size_mm)
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(0.1);
        let rec_passes = recommendation
            .as_ref()
            .map(|r| r.params.passes.clamp(1, 5) as u32)
            .unwrap_or(1);
        let params =
            feedback::generation_params(object, power as f64, feed_rate as f64, rec_passes)?;
        let power = params.power as i32;
        let feed_rate = params.feed as i32;
        // 过扫描按速度自动、双向扫描偏移（r45）；矢量轮廓提取不使用光栅过扫描
        let scan = raster_scan_options(object, feed_rate as f64, &motion, recommendation.as_ref())?;
        let overscan_mm = if is_outline {
            0.0
        } else {
            scan.options.overscan_mm
        };

        // 成品尺寸、机器幅面、材料像素间距与灰度处理（laser_core::image_job）
        let optional_number = |key: &str| crate::http::parse_optional_float(object.get(key), key);
        let threshold = match optional_number("threshold")? {
            None => None,
            Some(v) if (0.0..=255.0).contains(&v) => Some(v.round() as u8),
            Some(_) => return Err("threshold 必须在 0 ~ 255 之间".into()),
        };
        // 2026-11-16（技术书 r38）对齐 LightBurn Image Mode 的可选项，全部缺省时与旧行为一致；
        // r111：图片位图模式且请求未显式传 midtone_gamma 时，回退到该机器 photo 实测的 midtone_gamma
        let machine_midtone_gamma = if is_outline || is_cut {
            None
        } else {
            rec_origin.and_then(|o| o.midtone_gamma)
        };
        let extras = ImageModeExtras::parse(object, &optional_number, machine_midtone_gamma)?;
        // 2026-11-16（技术书 r41）质量预设“快速 / 均衡 / 精细”：行间距 = 材料推荐线距 × line_interval_scale
        let interval_scale = optional_number("line_interval_scale")?;
        let base_pixel_mm = match (optional_number("pixel_size_mm")?, interval_scale) {
            (Some(_), Some(_)) => {
                return Err("pixel_size_mm 与 line_interval_scale 只能给一个".into());
            }
            (Some(pixel), None) => pixel,
            (None, Some(scale))
                if (IMAGE_INTERVAL_SCALE_RANGE.0..=IMAGE_INTERVAL_SCALE_RANGE.1)
                    .contains(&scale) =>
            {
                material_pixel * scale
            }
            (None, Some(_)) => {
                return Err(format!(
                    "line_interval_scale（行间距倍数）须在 {} ~ {} 之间",
                    IMAGE_INTERVAL_SCALE_RANGE.0, IMAGE_INTERVAL_SCALE_RANGE.1
                ));
            }
            (None, None) => material_pixel,
        };
        let work_area_width_mm =
            parse_work_area_mm(object.get("work_area_width_mm"), "work_area_width_mm")?;
        let work_area_height_mm =
            parse_work_area_mm(object.get("work_area_height_mm"), "work_area_height_mm")?;
        let raster_options = laser_core::image_job::ImageRasterOptions {
            pixel_size_mm: base_pixel_mm,
            width_mm: optional_number("width_mm")?,
            height_mm: optional_number("height_mm")?,
            work_area_width_mm,
            work_area_height_mm,
            scan_overscan_mm: overscan_mm,
            mode: laser_core::image_job::ToneMode::parse(
                object.get("image_mode").and_then(|v| v.as_str()),
            )?,
            threshold,
            negative: extras.negative,
            halftone_cell_mm: extras.halftone_cell_mm,
            halftone_angle_deg: extras.halftone_angle_deg,
            gray_levels: extras.gray_levels,
            pass_through: extras.pass_through,
            midtone_gamma: extras.midtone_gamma,
        };
        let id = next_artifact_id("img");
        let gcode_name = format!("{id}.gcode");
        let gcode_path = root.join(&gcode_name);
        let (
            sync_gcode,
            deferred_gcode,
            img_name,
            gray_power,
            width_mm,
            height_mm,
            auto_fitted,
            raster_meta,
            precomputed_analysis,
            precomputed_twin_bundle,
        ) = if is_outline {
            // 轮廓描边仅需目标物理尺寸，跳过光栅缩放与抖动（P0）
            let (width_mm, height_mm, auto_fitted) =
                laser_core::image_job::compute_target_size(src_w, src_h, &raster_options)?;
            let img_w = stage0.flat_luma.width;
            let img_h = stage0.flat_luma.height;
            let inverted;
            let trace_raw: &[u8] = if extras.negative {
                inverted = stage0
                    .flat_luma
                    .data
                    .iter()
                    .map(|&p| 255 - p)
                    .collect::<Vec<_>>();
                &inverted
            } else {
                &stage0.flat_luma.data
            };
            let traced = laser_core::trace::trace_grayscale_flat(
                trace_raw,
                img_w,
                img_h,
                &laser_core::trace::TraceOptions {
                    size_mm: width_mm.max(height_mm),
                    width_mm: Some(width_mm),
                    height_mm: Some(height_mm),
                    lock_aspect_ratio: true,
                    work_area_width_mm,
                    work_area_height_mm,
                    simplify_factor: 3.0,
                },
            )
            .map_err(|e| e.to_string())?;
            if traced.paths.is_empty() {
                return Err("图片里没有可提取的深色轮廓，请改用位图逐行扫描或加深线条".into());
            }
            let optimized = laser_core::path_opt::optimize_with_threshold(
                &traced.paths,
                width_mm.max(height_mm),
            )
            .map_err(|e| e.to_string())?;
            let preview_scale = (1024.0 / width_mm.max(height_mm)).max(1.0);
            let outline_img = laser_core::gcode::preview_outline_rgba(
                &optimized.paths,
                (width_mm * preview_scale).ceil() as u32,
                (height_mm * preview_scale).ceil() as u32,
                width_mm,
                height_mm,
            )
            .map_err(|e| e.to_string())?;
            let outline_img_name = format!("{id}.png");
            save_fast_rgba_png(&outline_img, &root.join(&outline_img_name))?;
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
            )
            .map_err(|e| e.to_string())?;
            (
                Some(bundle.gcode),
                None,
                outline_img_name,
                None,
                width_mm,
                height_mm,
                auto_fitted,
                None,
                Some((bundle.time_estimate, bundle.burn_hull, bundle.gcode_lines)),
                None,
            )
        } else {
            // Stage 1 + Stage 2 内容寻址 DAG 缓存：调功率/速度/遍数/过扫描/双向偏移直命中 Stage 2
            let (spec, stage2) =
                resolve_stage2_raster(raw_sha256, &stage0, &raster_options, caches.raster_dag)?;
            let head_origin =
                pattern_head_origin(origin, spec.width_mm, spec.height_mm, overscan_mm);
            let write_params = RasterWriteParams {
                extras: &extras,
                scan: &scan,
                material,
                power,
                feed_rate,
                passes: params.passes,
                work_area: (
                    raster_options.work_area_width_mm,
                    raster_options.work_area_height_mm,
                ),
                origin_offset_mm: (0.0, 0.0),
                head_origin,
            };
            // 预览图按内容寻址原子落盘（已存在且字节数一致则零磁盘写入，并获浏览器长缓存）
            let preview_name = stage2.preview_png_name.clone();
            crate::files::write_content_addressed_file(
                &root.join(&preview_name),
                &stage2.preview_png,
            )?;
            let meta = RasterFieldMeta::from_stage2(&spec, &stage2, &extras);
            if defer_gcode {
                let (mut deferred, gray) =
                    prepare_stage2_raster_deferred(&spec, &stage2, &write_params, &motion.profile)?;
                let twin_bundle = deferred.twin_bundle.take();
                let est = deferred.time_estimate.clone();
                let hull = deferred.burn_hull.clone();
                let total_lines = deferred.total_lines;
                (
                    None,
                    Some(deferred),
                    preview_name,
                    gray,
                    spec.width_mm,
                    spec.height_mm,
                    spec.auto_fitted,
                    Some(meta),
                    Some((est, hull, total_lines)),
                    twin_bundle,
                )
            } else {
                let (bundle, gray) = write_stage2_raster_with_analysis(
                    &spec,
                    &stage2,
                    &write_params,
                    &motion.profile,
                )?;
                (
                    Some(bundle.gcode),
                    None,
                    preview_name,
                    gray,
                    spec.width_mm,
                    spec.height_mm,
                    spec.auto_fitted,
                    Some(meta),
                    Some((bundle.time_estimate, bundle.burn_hull, bundle.gcode_lines)),
                    bundle.twin_bundle,
                )
            }
        };

        // 原图快照按内容寻址命名（`img-src-<sha24>-source.png`），供“采用反馈建议重新生成”使用：
        // 首次写入无透明 PNG 时保持原始字节逐字节一致；再次预览同一素材且目标已落盘时跳过重复写盘
        let source_name = stage0.source_png_name.clone();
        let source_path = root.join(&source_name);
        let known_src_len = stage0
            .source_png_len
            .load(std::sync::atomic::Ordering::Relaxed);
        let source_exists = known_src_len > 0
            && std::fs::metadata(&source_path)
                .is_ok_and(|meta| meta.is_file() && meta.len() == known_src_len);
        if !source_exists {
            if !stage0.has_alpha && stage0.is_png {
                let bytes = match raw_image_bytes {
                    Some(b) => b,
                    None => std::fs::read(&image_path).map_err(|e| format!("读取素材失败: {e}"))?,
                };
                crate::files::write_content_addressed_file(&source_path, &bytes)?;
                stage0
                    .source_png_len
                    .store(bytes.len() as u64, std::sync::atomic::Ordering::Relaxed);
                if let Some(cache) = caches.raster_dag {
                    cache.register_immutable_file(&source_path, raw_sha256);
                }
            } else {
                let encoded_png = encode_fast_gray_png_bytes(&stage0.flat_luma)?;
                crate::files::write_content_addressed_file(&source_path, &encoded_png)?;
                stage0.source_png_len.store(
                    encoded_png.len() as u64,
                    std::sync::atomic::Ordering::Relaxed,
                );
                if let Some(cache) = caches.raster_dag {
                    cache.register_immutable_file(&source_path, crate::sha256_bytes(&encoded_png));
                }
            }
        }

        let (estimate, frame_hull_val, gcode_lines, gcode_bytes_len, gcode_sha, pending_gcode) =
            if let Some(deferred) = deferred_gcode {
                let (est, hull, total_lines) =
                    precomputed_analysis.expect("延迟物化路径已预计算工时、凸包与总行数");
                if let (Some(cache), Some(twin_bytes)) =
                    (caches.twin_bundle, precomputed_twin_bundle)
                {
                    cache.insert_pending(gcode_name.clone(), 1000.0, twin_bytes);
                }
                let pending = crate::gcode_materializer::PendingGcodeJob {
                    deferred,
                    gcode_path,
                    gcode_file: gcode_name.clone(),
                    source_key: format!("img:{image_file}"),
                    generation_seq: 0,
                    material: material.to_owned(),
                    thickness_mm: thickness,
                    air_assist_notice: None,
                    air_assist: None,
                    is_draw: false,
                };
                (
                    est,
                    frame_hull_points_json(hull.as_deref()),
                    total_lines,
                    None,
                    None,
                    Some(pending),
                )
            } else {
                let gcode_str = sync_gcode.expect("同步路径已产出 G-code");
                crate::files::write_file_atomic(&gcode_path, gcode_str.as_bytes())?;
                let (est, hull_val, lines) = match precomputed_analysis {
                    Some((est, hull, total_lines)) => {
                        (est, frame_hull_points_json(hull.as_deref()), total_lines)
                    }
                    None => (
                        laser_core::gcode::estimate_time_with(&gcode_str, &motion.profile),
                        frame_hull_json(&gcode_str),
                        gcode_line_count(&gcode_str),
                    ),
                };
                let sha = crate::sha256_hex(gcode_str.as_bytes());
                if let (Some(cache), Some(twin_bytes)) =
                    (caches.twin_bundle, precomputed_twin_bundle)
                {
                    cache.insert(gcode_name.clone(), sha.clone(), 1000.0, twin_bytes, true);
                }
                (est, hull_val, lines, Some(gcode_str.len()), Some(sha), None)
            };

        let mut res = serde_json::Map::new();
        res.insert("actual_params".into(), params.json());
        if is_cut {
            res.insert("laser_mode".into(), serde_json::json!("cut"));
        }
        res.insert(
            "engraving_mode".into(),
            serde_json::json!(if is_cut {
                "cut"
            } else if is_outline {
                "outline"
            } else {
                "raster"
            }),
        );
        res.insert("image_file".into(), serde_json::Value::String(img_name));
        res.insert("gcode_file".into(), serde_json::Value::String(gcode_name));
        if let Some(sha) = gcode_sha {
            res.insert("gcode_sha256".into(), serde_json::Value::String(sha));
        } else {
            res.insert("gcode_materializing".into(), serde_json::json!(true));
        }
        res.insert("gcode_lines".into(), serde_json::json!(gcode_lines));
        if let Some(bytes_len) = gcode_bytes_len {
            res.insert("gcode_bytes".into(), serde_json::json!(bytes_len));
        }
        res.insert(
            "material".into(),
            serde_json::Value::String(material.to_string()),
        );
        res.insert("thickness_mm".into(), serde_json::json!(thickness));
        res.insert("width_mm".into(), serde_json::json!(width_mm));
        res.insert("height_mm".into(), serde_json::json!(height_mm));
        res.insert(
            "source_image_file".into(),
            serde_json::Value::String(source_name),
        );
        if let Some(ref meta) = raster_meta {
            if let Some(scale) = interval_scale {
                res.insert("line_interval_scale".into(), serde_json::json!(scale));
            }
            insert_raster_fields_meta(&mut res, meta, &extras, &scan, gray_power);
        } else {
            res.insert("negative".into(), serde_json::json!(extras.negative));
        }
        res.insert("auto_fitted".into(), serde_json::json!(auto_fitted));
        // 图片任务支持 lower_left（默认，与旧行为一致）和 center（激光头对准用户看到的图片正中心，不含过扫描）
        res.insert("origin".into(), serde_json::json!(origin.as_str()));
        res.insert(
            "origin_note".into(),
            serde_json::json!(match origin {
                laser_core::engine::TextOrigin::Center => "开刻前把激光头移到图片中心",
                laser_core::engine::TextOrigin::LowerLeft => "开刻前把激光头移到图片左下角",
            }),
        );
        res.insert(
            "frame_mm".into(),
            pattern_frame_mm(origin, width_mm, height_mm, 2.0 * overscan_mm),
        );
        res.insert("frame_hull_mm".into(), frame_hull_val);
        if auto_fitted {
            res.insert("fit_note".into(), serde_json::json!(format!(
                "原图按 {:.2} mm/像素会超出机器幅面，已等比缩小到 {width_mm:.1} × {height_mm:.1} mm",
                raster_options.pixel_size_mm
            )));
        }
        res.insert(
            "time_estimate".into(),
            time_estimate_json(&estimate, &motion),
        );
        let speed_warning = if is_cut {
            cut_feed_exceeds_max_rate_warning(params.feed, &motion)
        } else {
            feed_exceeds_max_rate_warning(params.feed, &motion)
        };
        let mut warnings: Vec<String> = speed_warning.into_iter().collect();
        // r108：位图扫描每段像素一行，这台机器通信送不过来时提示并给建议速度（不改本次速度）
        if raster_meta.is_some()
            && let Some((warning, limit_meta)) = crate::link_capacity::evaluate_raster_link_warning(
                object,
                params.feed,
                gcode_lines,
                estimate.estimated_seconds,
            )
        {
            warnings.push(warning);
            res.insert("link_feed_limit".into(), limit_meta);
        }
        if !warnings.is_empty() {
            res.insert("warnings".into(), serde_json::json!(warnings));
        }
        if let Some(param_source) = materials.param_source_json(rec_origin) {
            res.insert("param_source".into(), param_source);
        }
        return Ok(Some(GeneratedArtifacts {
            artifacts: res,
            pending_gcode,
        }));
    } else if source_type == "gcode" {
        if origin == laser_core::engine::TextOrigin::Center {
            return Err("上传的 G-code 刀路起点由文件本身决定，不支持改为中心起刻".into());
        }
        let gcode_file = object
            .get("gcode_file")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if gcode_file.is_empty() {
            return Err("未指定 G-code 刀路路径".into());
        }

        let mut gcode_roots = preview_roots.to_vec();
        for extra in [generated_root, upload_root].into_iter().flatten() {
            let buf = extra.to_path_buf();
            if !gcode_roots.contains(&buf) {
                gcode_roots.push(buf);
            }
        }
        let gcode_path = resolve_gcode_file(std::path::Path::new(gcode_file), &gcode_roots)
            .map_err(|_| "找不到指定的 G-code 刀路文件".to_string())?;

        let gcode_bytes =
            std::fs::read(&gcode_path).map_err(|e| format!("读取刀路文件失败: {e}"))?;
        let gcode_str = String::from_utf8_lossy(&gcode_bytes);
        let feed_scan = scan_gcode_active_laser_feeds(
            gcode_str.lines(),
            motion.firmware_max_rate_x_mm_per_min,
            motion.firmware_max_rate_y_mm_per_min,
        );
        if let Some(violation) = feed_scan.m3_overspeed {
            return Err(violation.prefixed_error());
        }

        let fingerprint = crate::sha256_hex(&gcode_bytes);

        // 单遍零分配解析：同步产出轨迹预览、精准工时与非空行数（气泵 M7/M8 已由上方零分配 feed_scan 顺带收集）
        let analyzed =
            laser_core::gcode::analyze_uploaded_gcode_toolpath(&gcode_str, &motion.profile);
        let estimate = analyzed.time_estimate;
        let gcode_lines = analyzed.non_empty_lines;
        let mut paths = analyzed.toolpath.paths;
        let (min_x, min_y, max_x, max_y) =
            analyzed.toolpath.bounds.unwrap_or((0.0, 0.0, 50.0, 50.0));

        let width_mm = (max_x - min_x).max(1.0);
        let height_mm = (max_y - min_y).max(1.0);

        // G-code 机器坐标 Y 轴向上，图像坐标 Y 轴向下：翻转后用户看到的即工件正面视角。
        // 解析出的轨迹已包含刀路里显式写出的闭合段，因此不再自动补画首尾闭合线。
        for path in &mut paths {
            for point in path.iter_mut() {
                point.0 -= min_x;
                point.1 = max_y - point.1;
            }
        }

        let id = next_artifact_id("gc");
        let preview_path = root.join(format!("{id}.png"));
        let preview_img = laser_core::gcode::preview_outline_rgba_with_options(
            &paths, 800, 600, width_mm, height_mm, false,
        )
        .map_err(|e| e.to_string())?;
        save_fast_rgba_png(&preview_img, &preview_path)?;

        let img_name = format!("{id}.png");
        let gcode_name = gcode_path
            .file_name()
            .and_then(|v| v.to_str())
            .unwrap_or(gcode_file)
            .to_string();

        let mut res = serde_json::Map::new();
        res.insert("image_file".into(), serde_json::Value::String(img_name));
        res.insert("gcode_file".into(), serde_json::Value::String(gcode_name));
        res.insert(
            "gcode_sha256".into(),
            serde_json::Value::String(fingerprint),
        );
        res.insert("gcode_lines".into(), serde_json::json!(gcode_lines));
        res.insert("gcode_bytes".into(), serde_json::json!(gcode_bytes.len()));
        res.insert(
            "material".into(),
            serde_json::Value::String(material.to_string()),
        );
        res.insert("thickness_mm".into(), serde_json::json!(thickness));
        res.insert("width_mm".into(), serde_json::json!(width_mm));
        res.insert("height_mm".into(), serde_json::json!(height_mm));
        res.insert(
            "time_estimate".into(),
            time_estimate_json(&estimate, &motion),
        );
        let max_any_feed = match (
            feed_scan.max_m3_feed_mm_per_min,
            feed_scan.max_m4_feed_mm_per_min,
        ) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        if let Some(feed_for_warn) = max_any_feed
            && let Some(warning) = feed_exceeds_max_rate_warning(feed_for_warn, &motion)
        {
            res.insert("warnings".into(), serde_json::json!([warning]));
        }
        if let Some(known_air) = uploaded_gcode_known_air
            && let Some(notice) = crate::send::format_uploaded_gcode_air_notice(
                feed_scan.uses_m7,
                feed_scan.uses_m8,
                known_air,
            )
        {
            res.insert(
                "air_assist_notice".into(),
                serde_json::Value::String(notice),
            );
        }
        return Ok(Some(GeneratedArtifacts {
            artifacts: res,
            pending_gcode: None,
        }));
    }

    Ok(None)
}
