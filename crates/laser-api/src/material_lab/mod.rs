//! 材料实验室：标定矩阵的存取与最近材料任务查询；预览见 `preview`，发送与选格回填见 `dispatch`，综合测试卡读卡见 `card_read`。

use super::*;

mod card_read;
mod dispatch;
mod preview;

pub(crate) enum CalibrationChange<'a> {
    Create(&'a serde_json::Value),
    Selection(&'a serde_json::Value),
    Reading(&'a serde_json::Value),
}

impl ApiService {
    pub(crate) fn load_calibration(&self, calibration_id: &str) -> Option<serde_json::Value> {
        self.load_record_payload(laser_runtime::RecordKind::Calibration, calibration_id)
    }

    /// 标定的创建与局部更新都与发送、终态写入共用同一分片锁。
    pub(crate) fn write_calibration(
        &self,
        id: &str,
        change: CalibrationChange<'_>,
    ) -> Result<(), String> {
        let _guard = crate::workflow::record_transition_guard_for(id);
        self.with_effective_store(|store| {
            let kind = laser_runtime::RecordKind::Calibration;
            let latest = store.get(kind, id).map_err(|e| format!("{e:?}"))?;
            let record = match (latest, change) {
                (None, CalibrationChange::Create(payload)) => laser_runtime::StoredRecord {
                    kind,
                    id: id.into(),
                    status: Some("prepared".into()),
                    payload: payload.clone(),
                },
                (Some(_), CalibrationChange::Create(_)) => return Err("标定编号已存在".into()),
                (None, _) => return Err("标定记录不存在".into()),
                (Some(mut record), update) => {
                    let map = record.payload.as_object_mut().ok_or("标定记录损坏")?;
                    match update {
                        CalibrationChange::Selection(cell) => {
                            map.insert("selected_cell_number".into(), cell["cell_number"].clone());
                            map.insert("selected_cell".into(), cell.clone());
                        }
                        CalibrationChange::Reading(reading) => {
                            map.insert("card_reading".into(), reading.clone());
                        }
                        CalibrationChange::Create(_) => unreachable!(),
                    }
                    map.insert("updated_at".into(), serde_json::json!(unix_seconds()));
                    record
                }
            };
            store.put(&record).map_err(|e| format!("{e:?}"))
        })
    }

    /// 列出最近的标定记录轻量摘要（`GET /api/material-lab/calibrations`）：
    /// 按 `test_type` 过滤、按 `created_at`（回退 `updated_at`）降序且同秒按 `calibration_id` 降序，
    /// 不返回 G-code、单元格数组、排版或读卡明细等大块字段。
    pub(crate) fn list_recent_calibrations(
        &self,
        test_type_filter: Option<&str>,
        limit: usize,
    ) -> Vec<serde_json::Value> {
        let fetch_limit = limit.saturating_mul(10).clamp(50, 200);
        let mut records = if let Some(store) = self.store.as_ref() {
            store
                .list_recent(laser_runtime::RecordKind::Calibration, fetch_limit)
                .ok()
                .map(|items| items.into_iter().map(|r| r.payload).collect::<Vec<_>>())
                .unwrap_or_default()
        } else {
            self.calibrations
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .values()
                .cloned()
                .collect()
        };

        records.retain(|record| {
            let has_id = record
                .get("calibration_id")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());
            if !has_id {
                return false;
            }
            let Some(wanted) = test_type_filter else {
                return true;
            };
            let actual = record
                .get("test_type")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("matrix");
            actual.eq_ignore_ascii_case(wanted)
        });

        let sort_ts = |v: &serde_json::Value| -> u64 {
            v.get("created_at")
                .and_then(serde_json::Value::as_u64)
                .or_else(|| v.get("updated_at").and_then(serde_json::Value::as_u64))
                .unwrap_or(0)
        };
        records.sort_by(|a, b| {
            sort_ts(b).cmp(&sort_ts(a)).then_with(|| {
                let id_a = a
                    .get("calibration_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                let id_b = b
                    .get("calibration_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                id_b.cmp(id_a)
            })
        });
        records.truncate(limit);

        records
            .into_iter()
            .map(|record| {
                let calibration_id = record
                    .get("calibration_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                let material = record
                    .get("material")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                let thickness_mm = record
                    .get("thickness_mm")
                    .and_then(serde_json::Value::as_f64)
                    .filter(|v| v.is_finite())
                    .unwrap_or(0.0);
                let surface_entry = record
                    .get("surface_entry")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                let test_type = record
                    .get("test_type")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("matrix");
                let created_at = sort_ts(&record);
                let status = record
                    .get("status")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("prepared");
                let has_card_reading = record
                    .get("card_reading")
                    .is_some_and(serde_json::Value::is_object);
                let sent_target = record
                    .pointer("/send_result/target")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let resolved_machine = sent_target.and_then(|t| self.machine_summary_for_target(t));
                let machine_id = record
                    .get("machine_id")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .or_else(|| resolved_machine.as_ref().map(|m| m.id.clone()));
                let machine_name = record
                    .get("machine_name")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .or_else(|| resolved_machine.as_ref().map(|m| m.display_name.clone()))
                    .or_else(|| sent_target.map(str::to_owned));
                let mut item = serde_json::json!({
                    "calibration_id": calibration_id,
                    "material": material,
                    "thickness_mm": thickness_mm,
                    "surface_entry": surface_entry,
                    "test_type": test_type,
                    "created_at": created_at,
                    "status": status,
                    "has_card_reading": has_card_reading,
                });
                if let Some(obj) = item.as_object_mut() {
                    if let Some(id) = machine_id {
                        obj.insert("machine_id".into(), serde_json::json!(id));
                    }
                    if let Some(name) = machine_name {
                        obj.insert("machine_name".into(), serde_json::json!(name));
                    }
                }
                item
            })
            .collect()
    }

    pub fn find_recent_material_workflow(&self) -> Option<serde_json::Value> {
        let mut workflows = if let Some(store) = self.store.as_ref() {
            store
                .list_recent(laser_runtime::RecordKind::Workflow, 50)
                .ok()
                .map(|records| records.into_iter().map(|r| r.payload).collect::<Vec<_>>())
                .unwrap_or_default()
        } else {
            let mut list: Vec<serde_json::Value> = self
                .workflows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .values()
                .cloned()
                .collect();
            list.sort_by(|a, b| {
                let ts = |v: &serde_json::Value| {
                    v.get("updated_at")
                        .and_then(serde_json::Value::as_u64)
                        .or_else(|| v.get("created_at").and_then(serde_json::Value::as_u64))
                        .unwrap_or(0)
                };
                ts(b).cmp(&ts(a)).then_with(|| {
                    let id_a = a.get("workflow_id").and_then(|s| s.as_str()).unwrap_or("");
                    let id_b = b.get("workflow_id").and_then(|s| s.as_str()).unwrap_or("");
                    id_b.cmp(id_a)
                })
            });
            list
        };
        let effective_library = self.effective_material_library().ok()?;
        for wf in workflows.drain(..) {
            let input = wf.get("input").and_then(serde_json::Value::as_object);
            let artifacts = wf.get("artifacts").and_then(serde_json::Value::as_object);
            let material = input
                .and_then(|i| i.get("material"))
                .and_then(serde_json::Value::as_str)
                .or_else(|| {
                    artifacts
                        .and_then(|a| a.get("material"))
                        .and_then(serde_json::Value::as_str)
                })
                .map(str::trim);
            let thickness = input
                .and_then(|i| i.get("thickness_mm"))
                .and_then(serde_json::Value::as_f64)
                .or_else(|| {
                    artifacts
                        .and_then(|a| a.get("thickness_mm"))
                        .and_then(serde_json::Value::as_f64)
                });
            let (Some(mat), Some(thick)) = (material, thickness) else {
                continue;
            };
            if mat.is_empty() || !thick.is_finite() || thick <= 0.0 {
                continue;
            }

            let raw_laser_mode = input
                .and_then(|i| i.get("laser_mode"))
                .and_then(serde_json::Value::as_str)
                .or_else(|| {
                    artifacts
                        .and_then(|a| a.get("laser_mode"))
                        .and_then(serde_json::Value::as_str)
                })
                .unwrap_or("");
            let raw_engraving_mode = input
                .and_then(|i| i.get("engraving_mode"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let laser_mode = if raw_laser_mode.eq_ignore_ascii_case("cut")
                || raw_engraving_mode.eq_ignore_ascii_case("cut")
            {
                "cut"
            } else {
                "engrave"
            };
            let text_fill = artifacts
                .and_then(|a| a.get("text_fill"))
                .and_then(serde_json::Value::as_str)
                .or_else(|| {
                    input
                        .and_then(|i| i.get("text_fill"))
                        .and_then(serde_json::Value::as_str)
                });
            let draw_mode = artifacts
                .and_then(|a| a.get("mode"))
                .and_then(serde_json::Value::as_str)
                .or_else(|| {
                    input
                        .and_then(|i| i.get("mode"))
                        .and_then(serde_json::Value::as_str)
                });
            let engraving_mode = if laser_mode == "cut" {
                ""
            } else if matches!(text_fill, Some("outline" | "hatch"))
                || draw_mode == Some("outline")
                || raw_engraving_mode.eq_ignore_ascii_case("outline")
            {
                "outline"
            } else {
                "raster"
            };

            let actual = artifacts
                .and_then(|a| a.get("actual_params"))
                .and_then(serde_json::Value::as_object);
            let params = if let Some(actual) = actual
                && let Some(raw_max) = actual.get("laser_max_power").and_then(|v| v.as_f64())
                && let Some(raw_feed) = actual.get("feed_rate").and_then(|v| v.as_f64())
                && raw_max.is_finite()
                && raw_feed.is_finite()
                && raw_feed > 0.0
            {
                let scale = actual
                    .get("power_scale")
                    .and_then(|v| v.as_f64())
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .unwrap_or(1000.0);
                let ratio = if (scale - 1000.0).abs() > 1e-6 {
                    1000.0 / scale
                } else {
                    1.0
                };
                let raw_min = actual
                    .get("laser_min_power")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                let min_power = (raw_min * ratio).round().clamp(0.0, 1000.0) as i32;
                let max_power = (raw_max * ratio).round().clamp(0.0, 1000.0) as i32;
                let feed_rate = raw_feed.round().max(1.0) as i32;
                let travel_rate = actual
                    .get("travel_rate")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(3000)
                    .max(1) as i32;
                let threshold = artifacts
                    .and_then(|a| a.get("threshold"))
                    .and_then(|v| v.as_i64())
                    .or_else(|| actual.get("threshold").and_then(|v| v.as_i64()))
                    .unwrap_or(-1)
                    .clamp(-1, 255) as i32;
                let passes = actual
                    .get("passes")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(1)
                    .max(1) as i32;
                let pixel_size_mm = artifacts
                    .and_then(|a| a.get("pixel_size_mm"))
                    .and_then(|v| v.as_f64())
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .or_else(|| {
                        artifacts
                            .and_then(|a| a.get("raster"))
                            .and_then(|r| r.get("pixel_size_mm"))
                            .and_then(|v| v.as_f64())
                            .filter(|v| v.is_finite() && *v > 0.0)
                    })
                    .or_else(|| {
                        actual
                            .get("pixel_size_mm")
                            .and_then(|v| v.as_f64())
                            .filter(|v| v.is_finite() && *v > 0.0)
                    })
                    .unwrap_or(0.1);
                serde_json::json!({
                    "laser_min_power": min_power,
                    "laser_max_power": max_power,
                    "feed_rate": feed_rate,
                    "travel_rate": travel_rate,
                    "threshold": threshold,
                    "passes": passes,
                    "pixel_size_mm": pixel_size_mm
                })
            } else if let Some(rec) = laser_core::material::recommend_in_library(
                &effective_library,
                mat,
                thick,
                laser_mode,
                if laser_mode == "cut" {
                    None
                } else {
                    Some(engraving_mode)
                },
                1000.0,
            ) {
                serde_json::json!({
                    "laser_min_power": rec.params.laser_min_power,
                    "laser_max_power": rec.params.laser_max_power,
                    "feed_rate": rec.params.feed_rate,
                    "travel_rate": rec.params.travel_rate,
                    "threshold": rec.params.threshold,
                    "passes": rec.params.passes,
                    "pixel_size_mm": rec.params.pixel_size_mm
                })
            } else {
                continue;
            };

            return Some(serde_json::json!({
                "workflow_id": wf.get("workflow_id").and_then(serde_json::Value::as_str).unwrap_or(""),
                "material": mat,
                "thickness_mm": thick,
                "laser_mode": laser_mode,
                "engraving_mode": engraving_mode,
                "params": params
            }));
        }
        None
    }
}
