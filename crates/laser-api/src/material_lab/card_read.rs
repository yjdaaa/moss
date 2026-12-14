//! 材料实验室综合测试卡拍照读卡（`POST /api/material-lab/read-card`，融合技术书 r108 第 3 步）：
//! 只读取上传目录内的照片与已有 `test_type=card` 标定记录，落盘摆正 PNG 到生成目录并将最近一次读数
//! 追加存进该标定记录的 `card_reading`；不连接设备、不发送任何指令、不改材料库或机器参数。

use super::*;

use laser_core::card_reader::{CardCellSpec, CardLayoutSpec, read_test_card};
use laser_core::test_card::{
    FiducialCorner, FiducialMark, GrayStripLayout, GrayStripStep, SquareMark,
};

const MAX_CARD_IMAGE_BYTES: u64 = 25 * 1024 * 1024;

impl ApiService {
    /// 读取综合测试卡照片：校验路径与记录类型 → 透视摆正与量深浅 → 摆正图落盘 → 写回 `card_reading`。
    pub(crate) fn material_lab_read_card(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<serde_json::Value, (u16, serde_json::Value)> {
        let calibration_id = object
            .get("calibration_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        if calibration_id.is_empty() {
            return Err((400, failure("calibration_id 不能为空", None)));
        }
        let image_file = object
            .get("image_file")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        if image_file.is_empty() {
            return Err((400, failure("image_file 不能为空", None)));
        }

        let mut record = self.load_calibration(&calibration_id).ok_or_else(|| {
            (
                404,
                failure(
                    "未找到标定记录，请先生成测试卡",
                    Some(serde_json::json!({"error_code": "calibration_missing"})),
                ),
            )
        })?;
        if record.get("test_type").and_then(|v| v.as_str()) != Some("card") {
            return Err((
                400,
                failure(
                    "该标定记录不是综合测试卡（test_type=card），无法拍照读卡",
                    Some(serde_json::json!({"error_code": "not_a_test_card"})),
                ),
            ));
        }

        let card_layout = parse_card_layout_from_record(&record).map_err(|msg| {
            (
                400,
                failure(
                    msg,
                    Some(serde_json::json!({"error_code": "card_layout_invalid"})),
                ),
            )
        })?;

        let image_path = self.resolve_uploaded_card_image(&image_file)?;
        let image_bytes = std::fs::read(&image_path).map_err(|e| {
            (
                400,
                failure(
                    format!("读取测试卡照片失败: {e}"),
                    Some(serde_json::json!({"error_code": "image_read_failed"})),
                ),
            )
        })?;

        let reading = read_test_card(&image_bytes, &card_layout).map_err(|err| {
            (
                400,
                failure(
                    err.message,
                    Some(serde_json::json!({"error_code": err.code.as_str()})),
                ),
            )
        })?;

        // 摆正图落盘到生成目录（参照材料实验室 G-code 与预览图命名：cal-... 前缀 + 内容哈希后缀，
        // 既沿用 `/preview` 不可变缓存规则，又避免同一张卡重拍时命中旧图缓存）
        let gen_root = self
            .generated_root
            .as_deref()
            .or(self.upload_root.as_deref())
            .ok_or_else(|| (500, failure("生成目录未配置", None)))?;
        std::fs::create_dir_all(gen_root)
            .map_err(|e| (500, failure(format!("创建生成目录失败: {e}"), None)))?;
        let short_sha = &crate::sha256_hex(&reading.rectified_png)[..10];
        let rectified_name = format!("{calibration_id}-rectified-{short_sha}.png");
        let rectified_path = gen_root.join(&rectified_name);
        write_content_addressed_file(&rectified_path, &reading.rectified_png)
            .map_err(|e| (500, failure(format!("写入摆正图失败: {e}"), None)))?;

        let material = record
            .get("material")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned();
        let thickness_mm = record
            .get("thickness_mm")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let now = unix_seconds();

        let cells_json: Vec<serde_json::Value> = reading
            .cells
            .iter()
            .map(|c| {
                serde_json::json!({
                    "cell_number": c.cell_number,
                    "power": c.power,
                    "speed": c.speed,
                    "darkness": round4(c.darkness),
                    "uneven": c.uneven,
                })
            })
            .collect();
        let gray_json: Vec<serde_json::Value> = reading
            .gray_strip
            .iter()
            .map(|g| {
                serde_json::json!({
                    "index": g.index,
                    "gray": g.gray,
                    "darkness": round4(g.darkness),
                })
            })
            .collect();

        let raster = &reading.recommendations.raster;
        let photo = &reading.recommendations.photo;
        let mut photo_json = serde_json::json!({
            "cell_number": photo.cell_number,
            "laser_max_power": photo.laser_max_power,
            "feed_rate": photo.feed_rate,
            "passes": photo.passes,
            "darkness": round4(photo.darkness),
            "met_target": photo.met_target,
        });
        if let Some(gamma) = photo.midtone_gamma {
            photo_json["midtone_gamma"] = serde_json::json!(round2(gamma));
        }

        let q = &reading.quality;
        let mut quality_json = serde_json::json!({
            "confidence": q.confidence.as_str(),
            "summary": q.summary,
            "orientation_mark_error_mm": round3(q.orientation_mark_error_mm),
            "max_angle_deviation_deg": round2(q.max_angle_deviation_deg),
            "min_px_per_mm": round2(q.min_px_per_mm),
            "background_mean": round2(q.background_mean),
            "background_uniformity": round3(q.background_uniformity),
            "glare_detected": q.glare_detected,
            "midtone_note": q.midtone_note,
        });
        if let Some(rmse) = q.midtone_fit_rmse {
            quality_json["midtone_fit_rmse"] = serde_json::json!(round4(rmse));
        }

        let result = serde_json::json!({
            "calibration_id": calibration_id,
            "material": material,
            "thickness_mm": thickness_mm,
            "rectified_image_file": rectified_name,
            "rectified_image_url": format!("/preview?path={rectified_name}"),
            "source_image_file": image_file,
            "read_at": now,
            "cells": cells_json,
            "gray_strip": gray_json,
            "recommendations": {
                "raster": {
                    "cell_number": raster.cell_number,
                    "laser_max_power": raster.laser_max_power,
                    "feed_rate": raster.feed_rate,
                    "passes": raster.passes,
                    "darkness": round4(raster.darkness),
                    "met_target": raster.met_target,
                },
                "photo": photo_json,
            },
            "warnings": reading.warnings,
            "quality": quality_json,
        });

        // 仅写回最近一次读卡结果与更新时间，不动状态、冻结 SHA 或材料/机器参数
        if let Some(map) = record.as_object_mut() {
            map.insert("card_reading".into(), result.clone());
            map.insert("updated_at".into(), serde_json::json!(now));
        }
        self.save_calibration(&record)
            .map_err(|e| (500, failure(format!("保存读卡结果失败: {e}"), None)))?;

        Ok(result)
    }

    /// 严格把 `image_file` 限制为受控目录内的相对路径（`card-up-*` 允许从 `generated_root` 或 `upload_root` 读取，
    /// 其余仅限 `upload_root`），拒绝 `..`、绝对路径、盘符前缀与指向目录外的符号链接。
    fn resolve_uploaded_card_image(
        &self,
        image_file: &str,
    ) -> Result<std::path::PathBuf, (u16, serde_json::Value)> {
        let invalid_path = || {
            (
                400,
                failure(
                    "照片路径无效或越出上传目录",
                    Some(serde_json::json!({"error_code": "invalid_image_path"})),
                ),
            )
        };
        let safe_rel = validate_relative_upload_path(image_file).ok_or_else(invalid_path)?;
        let is_card_upload = std::path::Path::new(&safe_rel)
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.starts_with("card-up-"));
        let mut candidate_roots: Vec<&std::path::Path> = Vec::new();
        if is_card_upload && let Some(gen_root) = self.generated_root.as_deref() {
            candidate_roots.push(gen_root);
        }
        if let Some(upload_root) = self.upload_root.as_deref() {
            candidate_roots.push(upload_root);
        }
        if candidate_roots.is_empty() {
            return Err((500, failure("上传目录未配置", None)));
        }

        let mut found: Option<(std::path::PathBuf, std::fs::Metadata)> = None;
        for root in candidate_roots {
            let Ok(canonical_root) = std::fs::canonicalize(root) else {
                continue;
            };
            let candidate = root.join(&safe_rel);
            let meta = match std::fs::symlink_metadata(&candidate) {
                Ok(meta) => meta,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(invalid_path()),
            };
            let resolved = std::fs::canonicalize(&candidate).map_err(|_| invalid_path())?;
            if !resolved.starts_with(&canonical_root) {
                return Err(invalid_path());
            }
            let target_meta = if meta.file_type().is_symlink() {
                std::fs::metadata(&resolved).map_err(|_| invalid_path())?
            } else {
                meta
            };
            if !target_meta.is_file() {
                return Err(invalid_path());
            }
            found = Some((resolved, target_meta));
            break;
        }
        let Some((resolved, target_meta)) = found else {
            return Err((
                404,
                failure(
                    "找不到指定的上传照片文件",
                    Some(serde_json::json!({"error_code": "image_not_found"})),
                ),
            ));
        };

        let suffix = resolved
            .extension()
            .and_then(|v| v.to_str())
            .map(|v| format!(".{}", v.to_ascii_lowercase()))
            .unwrap_or_default();
        if matches!(suffix.as_str(), ".heic" | ".heif") {
            return Err((
                400,
                failure(
                    "暂不支持 HEIC/HEIF 格式，请把照片存成 JPG 再传",
                    Some(serde_json::json!({"error_code": "card_image_unsupported"})),
                ),
            ));
        }
        if !IMAGE_UPLOAD_SUFFIXES.contains(&suffix.as_str()) {
            return Err((
                400,
                failure(
                    "不支持该照片格式，请把照片存成 JPG 或 PNG 再传",
                    Some(serde_json::json!({"error_code": "card_image_unsupported"})),
                ),
            ));
        }
        if target_meta.len() > MAX_CARD_IMAGE_BYTES {
            return Err((
                400,
                failure(
                    "照片文件过大（超过 25 MB），请压缩后重传",
                    Some(serde_json::json!({"error_code": "card_image_unsupported"})),
                ),
            ));
        }
        Ok(resolved)
    }
}

fn validate_relative_upload_path(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.chars().any(|c| c == '\0' || c.is_control())
        || raw.starts_with('/')
        || raw.starts_with('\\')
        || raw.contains(':')
    {
        return None;
    }
    let normalized = raw.replace('\\', "/");
    let path = std::path::Path::new(&normalized);
    if path.is_absolute() {
        return None;
    }
    let mut has_normal = false;
    for component in path.components() {
        match component {
            std::path::Component::Normal(_) => has_normal = true,
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir
            | std::path::Component::RootDir
            | std::path::Component::Prefix(_) => return None,
        }
    }
    has_normal.then_some(normalized)
}

fn parse_card_layout_from_record(record: &serde_json::Value) -> Result<CardLayoutSpec, String> {
    let layout = record
        .get("card_layout")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "标定记录缺少 card_layout 字段".to_owned())?;

    let req_f64 =
        |obj: &serde_json::Map<String, serde_json::Value>, key: &str| -> Result<f64, String> {
            obj.get(key)
                .and_then(serde_json::Value::as_f64)
                .filter(|v| v.is_finite())
                .ok_or_else(|| format!("card_layout 缺少有效数值 {key}"))
        };
    let req_i32 =
        |obj: &serde_json::Map<String, serde_json::Value>, key: &str| -> Result<i32, String> {
            obj.get(key)
                .and_then(serde_json::Value::as_i64)
                .and_then(|v| i32::try_from(v).ok())
                .ok_or_else(|| format!("card_layout 缺少有效整数 {key}"))
        };

    let width_mm = req_f64(layout, "width_mm")?;
    let height_mm = req_f64(layout, "height_mm")?;

    let fid_arr = layout
        .get("fiducials")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "card_layout 缺少 fiducials".to_owned())?;
    if fid_arr.len() != 4 {
        return Err("card_layout.fiducials 必须包含 4 个定位标记".into());
    }
    let mut fid_vec = Vec::with_capacity(4);
    for item in fid_arr {
        let obj = item
            .as_object()
            .ok_or_else(|| "fiducials 元素必须为对象".to_owned())?;
        let corner_str = obj
            .get("corner")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| "fiducials 缺少 corner".to_owned())?;
        let corner = FiducialCorner::parse(corner_str)
            .ok_or_else(|| format!("未知定位角标记: {corner_str}"))?;
        fid_vec.push(FiducialMark {
            corner,
            x_mm: req_f64(obj, "x_mm")?,
            y_mm: req_f64(obj, "y_mm")?,
            size_mm: req_f64(obj, "size_mm")?,
        });
    }
    let fiducials: [FiducialMark; 4] = fid_vec
        .try_into()
        .map_err(|_| "card_layout.fiducials 必须包含 4 个定位标记".to_owned())?;

    let om_obj = layout
        .get("orientation_mark")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "card_layout 缺少 orientation_mark".to_owned())?;
    let orientation_mark = SquareMark {
        x_mm: req_f64(om_obj, "x_mm")?,
        y_mm: req_f64(om_obj, "y_mm")?,
        size_mm: req_f64(om_obj, "size_mm")?,
    };

    // 顶层标定记录的 cells/passes 用于补齐每格 passes（card_layout.cells 不重复存 passes）
    let default_passes = record
        .get("passes")
        .and_then(serde_json::Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .filter(|&v| v >= 1)
        .unwrap_or(1);
    let top_cells = record.get("cells").and_then(serde_json::Value::as_array);
    let passes_for_cell = |cell_number: usize| -> i32 {
        top_cells
            .and_then(|arr| {
                arr.iter().find(|c| {
                    c.get("cell_number").and_then(serde_json::Value::as_u64)
                        == Some(cell_number as u64)
                })
            })
            .and_then(|c| c.get("passes"))
            .and_then(serde_json::Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .filter(|&v| v >= 1)
            .unwrap_or(default_passes)
    };

    let cells_arr = layout
        .get("cells")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "card_layout 缺少 cells".to_owned())?;
    let mut cells = Vec::with_capacity(cells_arr.len());
    for (idx, item) in cells_arr.iter().enumerate() {
        let obj = item
            .as_object()
            .ok_or_else(|| "card_layout.cells 元素必须为对象".to_owned())?;
        let cell_number = obj
            .get("cell_number")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .filter(|&v| v >= 1)
            .unwrap_or(idx + 1);
        let passes = obj
            .get("passes")
            .and_then(serde_json::Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .filter(|&v| v >= 1)
            .unwrap_or_else(|| passes_for_cell(cell_number));
        cells.push(CardCellSpec {
            cell_number,
            x_mm: req_f64(obj, "x_mm")?,
            y_mm: req_f64(obj, "y_mm")?,
            size_mm: req_f64(obj, "size_mm")?,
            power: req_i32(obj, "power")?,
            speed: req_i32(obj, "speed")?,
            passes,
        });
    }

    let gs_obj = layout
        .get("gray_strip")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "card_layout 缺少 gray_strip".to_owned())?;
    let steps_arr = gs_obj
        .get("steps")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "card_layout.gray_strip 缺少 steps".to_owned())?;
    let mut steps = Vec::with_capacity(steps_arr.len());
    for (idx, item) in steps_arr.iter().enumerate() {
        let obj = item
            .as_object()
            .ok_or_else(|| "gray_strip.steps 元素必须为对象".to_owned())?;
        let index = obj
            .get("index")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(idx);
        let gray_u64 = obj
            .get("gray")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| "gray_strip.steps 缺少 gray".to_owned())?;
        let gray = u8::try_from(gray_u64)
            .map_err(|_| format!("gray_strip.steps.gray 越界: {gray_u64}"))?;
        steps.push(GrayStripStep {
            index,
            gray,
            x_mm: req_f64(obj, "x_mm")?,
        });
    }
    let gray_strip = GrayStripLayout {
        x_mm: req_f64(gs_obj, "x_mm")?,
        y_mm: req_f64(gs_obj, "y_mm")?,
        step_width_mm: req_f64(gs_obj, "step_width_mm")?,
        height_mm: req_f64(gs_obj, "height_mm")?,
        power: req_i32(gs_obj, "power")?,
        speed: req_i32(gs_obj, "speed")?,
        pixel_size_mm: gs_obj
            .get("pixel_size_mm")
            .and_then(serde_json::Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(0.1),
        overscan_mm: gs_obj
            .get("overscan_mm")
            .and_then(serde_json::Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.0),
        steps,
    };

    Ok(CardLayoutSpec {
        width_mm,
        height_mm,
        fiducials,
        orientation_mark,
        cells,
        gray_strip,
    })
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}
