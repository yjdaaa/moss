//! 工时自校准（r40，2026-11-16）：加工正常完成后比较“实际用时 / 预估用时”，按机器目标保留最近
//! [`MAX_SAMPLES`] 次比值，取中位数（限制在 [`FACTOR_RANGE`]）作为校准系数，乘到之后预览的工时估算上。
//!
//! - 只收正常完成的整件作业：取消、失败、急停、断点续雕、SD 脱机（含上传与校验时间）、空跑模式（`dry_run`）、
//!   实际用时不足 [`MIN_ACTUAL_SECONDS`] 秒或没有预估值的一律不计；单次比值超出 [`RATIO_SANITY`] 视为异常不计。
//! - 至少 [`MIN_SAMPLES`] 次才开始校准；原始估算保留在 `raw_estimated_seconds`，`estimated_seconds` /
//!   `estimated_minutes` 是校准后的值（各处显示的“预计用时”随之变准），`laser_seconds` 等分项保持原始值。
//! - 存在运行目录 `settings.json`：已登记的机器按“机器 + 连接方式”写进
//!   `laser_machines.machines.<id>.time_calibration.<kind>`（`{ratios: [...], updated_at}`，同样留最近
//!   [`MAX_SAMPLES`] 次），同时照旧写旧键 `laser_time_calibration`（最多 [`MAX_TARGETS`] 台）兼容旧读法；
//!   预览时先按机器 + 连接方式取，不够样本或未登记再回退旧键与 `latest_target`。
use super::*;

pub(crate) const SETTINGS_KEY: &str = "laser_time_calibration";
pub(crate) const MAX_SAMPLES: usize = 10;
pub(crate) const MIN_SAMPLES: usize = 2;
pub(crate) const MIN_ACTUAL_SECONDS: f64 = 20.0;
pub(crate) const FACTOR_RANGE: (f64, f64) = (0.5, 3.0);
pub(crate) const RATIO_SANITY: (f64, f64) = (0.2, 5.0);
pub(crate) const MAX_TARGETS: usize = 8;

/// 一次作业结束时的用时信息。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct JobTiming<'a> {
    pub status: &'a str,
    pub resumed: bool,
    pub sd_offline: bool,
    pub dry_run: bool,
    pub actual_seconds: f64,
    pub estimated_seconds: Option<f64>,
}

/// 这次作业能否作为校准样本：能则返回“实际 / 预估”比值，否则返回不计的原因代码。
pub(crate) fn sample_ratio(timing: &JobTiming<'_>) -> Result<f64, &'static str> {
    if timing.status != "completed" {
        return Err("not_completed");
    }
    if timing.resumed {
        return Err("resumed");
    }
    if timing.sd_offline {
        return Err("sd_offline");
    }
    if timing.dry_run {
        return Err("dry_run");
    }
    if !timing.actual_seconds.is_finite() || timing.actual_seconds < MIN_ACTUAL_SECONDS {
        return Err("too_short");
    }
    let Some(estimated) = timing
        .estimated_seconds
        .filter(|v| v.is_finite() && *v > 0.0)
    else {
        return Err("no_estimate");
    };
    let ratio = timing.actual_seconds / estimated;
    if !(RATIO_SANITY.0..=RATIO_SANITY.1).contains(&ratio) {
        return Err("outlier");
    }
    Ok(ratio)
}

/// 最近比值的中位数，限制在 [`FACTOR_RANGE`]；样本不足 [`MIN_SAMPLES`] 时为 `None`。
pub(crate) fn factor_from(ratios: &[f64]) -> Option<f64> {
    let mut sorted: Vec<f64> = ratios.iter().copied().filter(|r| r.is_finite()).collect();
    if sorted.len() < MIN_SAMPLES {
        return None;
    }
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    let median = if sorted.len().is_multiple_of(2) {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    } else {
        sorted[mid]
    };
    Some(median.clamp(FACTOR_RANGE.0, FACTOR_RANGE.1))
}

fn entry_ratios(entry: &serde_json::Value) -> Vec<f64> {
    entry
        .get("ratios")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_f64)
                .filter(|r| r.is_finite() && (RATIO_SANITY.0..=RATIO_SANITY.1).contains(r))
                .collect()
        })
        .unwrap_or_default()
}

/// 把一个比值记进 `settings.json` 的映射（就地修改）：
/// - 若该地址已登记到机器名册，写入 `laser_machines.machines.<id>.time_calibration.<kind>`（留最近 [`MAX_SAMPLES`] 次）；
/// - 同时照旧写入旧键 `laser_time_calibration`（同一目标只留最近 [`MAX_SAMPLES`] 次，超过 [`MAX_TARGETS`] 台淘汰最久没更新的）。
///
/// 返回生效处的当前样本数（已登记时返回该机器该连接方式的样本数，否则返回旧键样本数）。
pub(crate) fn record_ratio(
    settings: &mut serde_json::Map<String, serde_json::Value>,
    target: &str,
    ratio: f64,
    now: u64,
) -> usize {
    let rounded = (ratio * 10_000.0).round() / 10_000.0;
    let mut store = settings
        .get(SETTINGS_KEY)
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let mut ratios = store.get(target).map(entry_ratios).unwrap_or_default();
    ratios.push(rounded);
    if ratios.len() > MAX_SAMPLES {
        ratios.drain(..ratios.len() - MAX_SAMPLES);
    }
    let legacy_samples = ratios.len();
    store.insert(
        target.to_owned(),
        serde_json::json!({"ratios": ratios, "updated_at": now}),
    );
    while store.len() > MAX_TARGETS {
        let oldest = store
            .iter()
            .min_by_key(|(_, v)| v.get("updated_at").and_then(|t| t.as_u64()).unwrap_or(0))
            .map(|(k, _)| k.clone());
        match oldest {
            Some(key) => {
                store.remove(&key);
            }
            None => break,
        }
    }
    settings.insert(SETTINGS_KEY.into(), serde_json::Value::Object(store));

    if let Some(machine) = crate::machine_registry::find_machine_for_target(settings, target)
        && let Some(machine_obj) = settings
            .get_mut(crate::machine_registry::SETTINGS_KEY)
            .and_then(|v| v.get_mut("machines"))
            .and_then(|v| v.get_mut(&machine.id))
            .and_then(|v| v.as_object_mut())
    {
        let mut cal_by_kind = machine_obj
            .get("time_calibration")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        let mut machine_ratios = cal_by_kind
            .get(&machine.kind)
            .map(entry_ratios)
            .unwrap_or_default();
        machine_ratios.push(rounded);
        if machine_ratios.len() > MAX_SAMPLES {
            machine_ratios.drain(..machine_ratios.len() - MAX_SAMPLES);
        }
        let machine_samples = machine_ratios.len();
        cal_by_kind.insert(
            machine.kind,
            serde_json::json!({"ratios": machine_ratios, "updated_at": now}),
        );
        machine_obj.insert(
            "time_calibration".into(),
            serde_json::Value::Object(cal_by_kind),
        );
        let prev_updated = machine_obj
            .get("updated_at")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        if now > prev_updated {
            machine_obj.insert("updated_at".into(), serde_json::json!(now));
        }
        return machine_samples;
    }

    legacy_samples
}

fn legacy_entry_for_target<'a>(
    settings: &'a serde_json::Map<String, serde_json::Value>,
    target: &str,
) -> Option<&'a serde_json::Value> {
    let store = settings.get(SETTINGS_KEY)?.as_object()?;
    store.get(target).or_else(|| {
        store
            .iter()
            .find(|(k, _)| laser_device::targets_match_canonical(k, target))
            .map(|(_, v)| v)
    })
}

fn legacy_calibration_for(
    settings: &serde_json::Map<String, serde_json::Value>,
    target: &str,
) -> Option<(f64, usize)> {
    let entry = legacy_entry_for_target(settings, target)?;
    let ratios = entry_ratios(entry);
    factor_from(&ratios).map(|factor| (factor, ratios.len()))
}

fn machine_calibration_for(
    settings: &serde_json::Map<String, serde_json::Value>,
    target: &str,
) -> Option<(f64, usize)> {
    let machine = crate::machine_registry::find_machine_for_target(settings, target)?;
    let entry = settings
        .get(crate::machine_registry::SETTINGS_KEY)?
        .get("machines")?
        .get(&machine.id)?
        .get("time_calibration")?
        .get(&machine.kind)?;
    let ratios = entry_ratios(entry);
    factor_from(&ratios).map(|factor| (factor, ratios.len()))
}

/// 某台机器当前的校准：`(系数, 样本数)`；先按机器 + 连接方式取，不够样本或未登记再回退旧键。
pub(crate) fn calibration_for(
    settings: &serde_json::Map<String, serde_json::Value>,
    target: &str,
) -> Option<(f64, usize)> {
    machine_calibration_for(settings, target).or_else(|| legacy_calibration_for(settings, target))
}

/// 名册中最近更新且已有足够样本的校准（当预览未指定目标且旧键无记录或更旧时兜底）。
fn latest_machine_calibration(
    settings: &serde_json::Map<String, serde_json::Value>,
) -> Option<(u64, f64, usize)> {
    let machines = settings
        .get(crate::machine_registry::SETTINGS_KEY)?
        .get("machines")?
        .as_object()?;
    machines
        .values()
        .filter_map(|m| m.get("time_calibration").and_then(|v| v.as_object()))
        .flat_map(|by_kind| by_kind.values())
        .filter_map(|entry| {
            let ratios = entry_ratios(entry);
            let factor = factor_from(&ratios)?;
            let updated_at = entry
                .get("updated_at")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            Some((updated_at, factor, ratios.len()))
        })
        .max_by_key(|(updated_at, _, _)| *updated_at)
}

/// 最近更新的目标（预览时不知道要发给哪台机器、也没有记住的连接时用它）。
pub(crate) fn latest_target(
    settings: &serde_json::Map<String, serde_json::Value>,
) -> Option<String> {
    settings
        .get(SETTINGS_KEY)?
        .as_object()?
        .iter()
        .max_by_key(|(_, v)| v.get("updated_at").and_then(|t| t.as_u64()).unwrap_or(0))
        .map(|(k, _)| k.clone())
}

/// 把校准系数写进结果里的 `time_estimate`（就地修改）：保留原始值 `raw_estimated_seconds`，
/// `estimated_seconds` / `estimated_minutes` 改为校准后的值，另加 `calibration`。
/// 已经校准过的（带 `raw_estimated_seconds`）按原始值重算，不会叠乘。
pub(crate) fn apply_to_estimate(estimate: &mut serde_json::Value, factor: f64, samples: usize) {
    let Some(map) = estimate.as_object_mut() else {
        return;
    };
    let Some(raw) = map
        .get("raw_estimated_seconds")
        .or_else(|| map.get("estimated_seconds"))
        .and_then(|v| v.as_f64())
        .filter(|v| v.is_finite() && *v >= 0.0)
    else {
        return;
    };
    let seconds = raw * factor;
    map.insert("raw_estimated_seconds".into(), serde_json::json!(raw));
    map.insert(
        "estimated_seconds".into(),
        serde_json::json!((seconds * 10.0).round() / 10.0),
    );
    map.insert(
        "estimated_minutes".into(),
        serde_json::json!((seconds / 60.0 * 100.0).round() / 100.0),
    );
    map.insert(
        "calibration".into(),
        serde_json::json!({
            "factor": (factor * 1000.0).round() / 1000.0,
            "samples": samples,
            "source": "recent_jobs",
        }),
    );
}

/// 记录里预览时的原始工时估算（workflow 在 `artifacts.time_estimate`，标定记录在顶层 `time_estimate`）。
pub(crate) fn record_raw_estimate(payload: &serde_json::Value) -> Option<f64> {
    [
        &payload["artifacts"]["time_estimate"],
        &payload["time_estimate"],
    ]
    .into_iter()
    .find_map(|estimate| {
        estimate
            .get("raw_estimated_seconds")
            .or_else(|| estimate.get("estimated_seconds"))
            .and_then(|v| v.as_f64())
    })
    .filter(|v| v.is_finite() && *v > 0.0)
}

fn status_item_from_entry(
    target: &str,
    entry: &serde_json::Value,
    machine: Option<(&str, &str)>,
) -> Option<serde_json::Value> {
    let ratios = entry_ratios(entry);
    if ratios.is_empty() {
        return None;
    }
    let factor = factor_from(&ratios);
    let mut item = serde_json::json!({
        "target": target,
        "samples": ratios.len(),
        "factor": factor.map(|f| (f * 1000.0).round() / 1000.0),
        "active": factor.is_some(),
        "updated_at": entry.get("updated_at").cloned().unwrap_or(serde_json::Value::Null),
    });
    if let Some((machine_id, display_name)) = machine
        && let Some(map) = item.as_object_mut()
    {
        map.insert(
            "machine".into(),
            serde_json::json!({
                "id": machine_id,
                "display_name": display_name,
            }),
        );
    }
    Some(item)
}

/// 组装 `GET /api/time-calibration` 的返回体（对齐 `link_capacity_status_from_settings`）：
/// 先遍历机器名册，把已登记机器按“机器 + 连接方式”的工时校准投影到名下全部同连接方式地址；
/// 再补齐旧表 `laser_time_calibration` 里尚未出现的目标。
pub(crate) fn time_calibration_status_from_settings(
    settings: &serde_json::Map<String, serde_json::Value>,
) -> serde_json::Value {
    let mut targets = Vec::new();
    let mut seen_targets = std::collections::HashSet::new();

    if let Some(machines) = settings
        .get(crate::machine_registry::SETTINGS_KEY)
        .and_then(|v| v.get("machines"))
        .and_then(|v| v.as_object())
    {
        let mut ordered_machines: Vec<(&String, &serde_json::Value)> = machines.iter().collect();
        ordered_machines.sort_by(|(id_a, a), (id_b, b)| {
            let ts_a = a.get("updated_at").and_then(|v| v.as_u64()).unwrap_or(0);
            let ts_b = b.get("updated_at").and_then(|v| v.as_u64()).unwrap_or(0);
            ts_b.cmp(&ts_a).then_with(|| id_a.cmp(id_b))
        });

        for (machine_id, machine_val) in ordered_machines {
            let display_name = machine_val
                .get("display_name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(machine_id.as_str());
            let mut addrs: Vec<(&str, &str, u64)> = machine_val
                .get("addresses")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|addr| {
                            let target = addr.get("target").and_then(|v| v.as_str())?;
                            let kind = addr
                                .get("kind")
                                .and_then(|v| v.as_str())
                                .filter(|k| matches!(*k, "serial" | "network"))
                                .unwrap_or_else(|| {
                                    crate::machine_registry::infer_target_kind(target)
                                });
                            let seen = addr
                                .get("last_seen_at")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0);
                            Some((target, kind, seen))
                        })
                        .collect()
                })
                .unwrap_or_default();
            addrs.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(b.0)));

            for (addr_target, kind, _) in addrs {
                let canon = laser_device::canonicalize_target_key(addr_target);
                if seen_targets.contains(&canon) {
                    continue;
                }
                let machine_entry = machine_val
                    .get("time_calibration")
                    .and_then(|v| v.get(kind));
                let legacy_entry = legacy_entry_for_target(settings, addr_target);
                let chosen = match (machine_entry, legacy_entry) {
                    (Some(m), Some(l)) => {
                        let m_ratios = entry_ratios(m);
                        let l_ratios = entry_ratios(l);
                        if factor_from(&m_ratios).is_some()
                            || (factor_from(&l_ratios).is_none() && !m_ratios.is_empty())
                        {
                            Some(m)
                        } else if !l_ratios.is_empty() {
                            Some(l)
                        } else {
                            None
                        }
                    }
                    (Some(m), None) => Some(m),
                    (None, Some(l)) => Some(l),
                    (None, None) => None,
                };
                if let Some(entry) = chosen
                    && let Some(item) =
                        status_item_from_entry(addr_target, entry, Some((machine_id, display_name)))
                {
                    targets.push(item);
                    seen_targets.insert(canon);
                }
            }
        }
    }

    if let Some(store) = settings.get(SETTINGS_KEY).and_then(|v| v.as_object()) {
        for (target, entry) in store {
            let canon = laser_device::canonicalize_target_key(target);
            if seen_targets.contains(&canon) {
                continue;
            }
            let machine_summary =
                crate::machine_registry::find_machine_for_target(settings, target);
            let machine_ref = machine_summary
                .as_ref()
                .map(|m| (m.id.as_str(), m.display_name.as_str()));
            if let Some(item) = status_item_from_entry(target, entry, machine_ref) {
                targets.push(item);
                seen_targets.insert(canon);
            }
        }
    }

    serde_json::json!({
        "targets": targets,
        "min_samples": MIN_SAMPLES,
        "max_samples": MAX_SAMPLES,
        "min_actual_seconds": MIN_ACTUAL_SECONDS,
        "factor_range": [FACTOR_RANGE.0, FACTOR_RANGE.1],
    })
}

impl ApiService {
    /// 预览针对哪台机器（连接描述）：请求里给了连接就用它，否则回退到当前连着的或记住的连接；
    /// 请求显式给了 `connection_mode` / `preferred_mode` 而对应字段为空时，只允许回退到**同一模式**的目标，
    /// 模式不同视为未知机器（返回 `None`），防止跨通道借用材料实测值、工时校准或通信上限。
    /// 工时自校准、通信上限（r108）与机器材料库（r111）共用。
    pub(crate) fn machine_target_for_preview(
        &self,
        request: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<String> {
        let has = |keys: &[&str]| {
            keys.iter().any(|key| {
                request
                    .get(*key)
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| !v.trim().is_empty())
            })
        };
        let requested_mode = crate::connection::requested_connection_mode(request);
        let has_serial = has(&["port", "serial_port"]);
        let has_network = has(&["network_host", "host"]);
        // 串口必须给了端口（不去枚举系统串口），网络必须给了主机
        let explicit_mode = match requested_mode {
            Some("serial") => has_serial.then_some("serial"),
            Some(_) => has_network.then_some("network"),
            None => match (has_serial, has_network) {
                (true, false) => Some("serial"),
                (false, true) => Some("network"),
                (true, true) => Some(
                    if self
                        .settings
                        .default_connection_mode
                        .eq_ignore_ascii_case("serial")
                    {
                        "serial"
                    } else {
                        "network"
                    },
                ),
                (false, false) => None,
            },
        };
        if let Some(mode) = explicit_mode {
            let mut normalized = request.clone();
            normalized.insert(
                "connection_mode".into(),
                serde_json::Value::String(mode.to_owned()),
            );
            if let Ok(spec) = self.connection_spec_from_request(&normalized) {
                return Some(spec.describe());
            }
        }
        let matches_mode = |spec: &laser_device::ConnectionSpec| match requested_mode {
            None => true,
            Some("serial") => matches!(spec, laser_device::ConnectionSpec::Serial { .. }),
            Some(_) => matches!(spec, laser_device::ConnectionSpec::Tcp { .. }),
        };
        if let Some(spec) = self
            .connected_target_snapshot()
            .and_then(|s| s.spec)
            .filter(matches_mode)
        {
            return Some(spec.describe());
        }
        if let Some(fields) = self
            .verified_connection()
            .and_then(|v| v.get("fields").and_then(|f| f.as_object()).cloned())
            && let Ok(spec) = self.connection_spec_from_request(&fields)
            && matches_mode(&spec)
        {
            return Some(spec.describe());
        }
        None
    }

    /// 给新生成结果里的 `time_estimate` 套上该机器的工时校准（没有足够样本时不改动）。
    pub(crate) fn apply_time_calibration(
        &self,
        estimate: Option<&mut serde_json::Value>,
        request: &serde_json::Map<String, serde_json::Value>,
    ) {
        let Some(estimate) = estimate else {
            return;
        };
        if self.runtime_path.is_none() {
            return;
        }
        let settings = read_runtime_settings(self.runtime_path.as_deref());
        if !settings.contains_key(SETTINGS_KEY)
            && !settings.contains_key(crate::machine_registry::SETTINGS_KEY)
        {
            return;
        }
        let resolved = if let Some(target) = self.machine_target_for_preview(request) {
            calibration_for(&settings, &target)
        } else if crate::connection::requested_connection_mode(request).is_some() {
            // 显式指定连接模式但未匹配到同模式机器：视为未知机器，不借用其他通道的工时校准
            None
        } else {
            let legacy_latest = latest_target(&settings).and_then(|target| {
                let updated = settings
                    .get(SETTINGS_KEY)
                    .and_then(|v| v.get(&target))
                    .and_then(|v| v.get("updated_at"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                calibration_for(&settings, &target).map(|(f, s)| (updated, f, s))
            });
            let machine_latest = latest_machine_calibration(&settings);
            match (machine_latest, legacy_latest) {
                (Some((m_ts, m_f, m_s)), Some((l_ts, l_f, l_s))) => {
                    if m_ts >= l_ts {
                        Some((m_f, m_s))
                    } else {
                        Some((l_f, l_s))
                    }
                }
                (Some((_, f, s)), None) | (None, Some((_, f, s))) => Some((f, s)),
                (None, None) => None,
            }
        };
        if let Some((factor, samples)) = resolved {
            apply_to_estimate(estimate, factor, samples);
        }
    }

    /// `GET /api/time-calibration`：各台机器的校准系数与样本数（只读，不含比值明细以外的数据）。
    pub(crate) fn time_calibration_status(&self) -> serde_json::Value {
        let settings = read_runtime_settings(self.runtime_path.as_deref());
        time_calibration_status_from_settings(&settings)
    }

    /// `POST /api/time-calibration {action:"reset", target?}`：清除某台（不给 target 时全部）机器的校准。
    pub(crate) fn reset_time_calibration(&self, target: Option<&str>) -> Result<(), String> {
        let res = update_runtime_settings(self.runtime_path.as_deref(), |settings| match target {
            Some(target) => {
                let mut targets_to_clear: Vec<String> = vec![target.to_owned()];
                if let Some(machine) =
                    crate::machine_registry::find_machine_for_target(settings, target)
                    && let Some(machine_obj) = settings
                        .get_mut(crate::machine_registry::SETTINGS_KEY)
                        .and_then(|v| v.get_mut("machines"))
                        .and_then(|v| v.get_mut(&machine.id))
                        .and_then(|v| v.as_object_mut())
                {
                    if let Some(addresses) = machine_obj.get("addresses").and_then(|v| v.as_array())
                    {
                        for addr in addresses {
                            let Some(addr_target) = addr.get("target").and_then(|v| v.as_str())
                            else {
                                continue;
                            };
                            let kind = addr
                                .get("kind")
                                .and_then(|v| v.as_str())
                                .filter(|k| matches!(*k, "serial" | "network"))
                                .unwrap_or_else(|| {
                                    crate::machine_registry::infer_target_kind(addr_target)
                                });
                            if kind == machine.kind {
                                targets_to_clear.push(addr_target.to_owned());
                            }
                        }
                    }
                    if let Some(cal_by_kind) = machine_obj
                        .get_mut("time_calibration")
                        .and_then(|v| v.as_object_mut())
                    {
                        cal_by_kind.remove(&machine.kind);
                        if cal_by_kind.is_empty() {
                            machine_obj.remove("time_calibration");
                        }
                    }
                }
                if let Some(store) = settings
                    .get_mut(SETTINGS_KEY)
                    .and_then(|v| v.as_object_mut())
                {
                    let matched: Vec<String> = store
                        .keys()
                        .filter(|k| {
                            targets_to_clear.iter().any(|needle| {
                                k.as_str() == needle.as_str()
                                    || laser_device::targets_match_canonical(k, needle)
                            })
                        })
                        .cloned()
                        .collect();
                    for key in matched {
                        store.remove(&key);
                    }
                }
            }
            None => {
                settings.remove(SETTINGS_KEY);
                if let Some(machines) = settings
                    .get_mut(crate::machine_registry::SETTINGS_KEY)
                    .and_then(|v| v.get_mut("machines"))
                    .and_then(|v| v.as_object_mut())
                {
                    for machine_val in machines.values_mut() {
                        if let Some(machine_obj) = machine_val.as_object_mut() {
                            machine_obj.remove("time_calibration");
                        }
                    }
                }
            }
        });
        if res.is_ok() {
            self.invalidate_runtime_settings_cache();
        }
        res
    }
}

/// 发送线程在作业结束时调用：符合条件就记一次样本，返回写进 `send_result.time_calibration` 的说明。
pub(crate) fn record_job_timing(
    runtime_path: Option<&std::path::Path>,
    target: &str,
    timing: &JobTiming<'_>,
) -> serde_json::Value {
    let ratio = match sample_ratio(timing) {
        Ok(ratio) => ratio,
        Err(reason) => return serde_json::json!({"recorded": false, "reason": reason}),
    };
    if runtime_path.is_none() {
        return serde_json::json!({"recorded": false, "reason": "no_runtime_dir"});
    }
    let mut samples = 0;
    let mut factor = None;
    let result = update_runtime_settings(runtime_path, |settings| {
        samples = record_ratio(settings, target, ratio, unix_seconds());
        factor = calibration_for(settings, target).map(|(f, _)| f);
    });
    match result {
        Ok(()) => serde_json::json!({
            "recorded": true,
            "ratio": (ratio * 1000.0).round() / 1000.0,
            "samples": samples,
            "factor": factor.map(|f| (f * 1000.0).round() / 1000.0),
        }),
        Err(_) => serde_json::json!({"recorded": false, "reason": "settings_write_failed"}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_time_calibration_merges_across_ip_separates_kind_and_falls_back_to_legacy() {
        let mut settings = serde_json::Map::new();
        let identity = laser_device::DeviceIdentity {
            firmware: Some("FluidNC".into()),
            version: Some("v4.1.1".into()),
            machine_name: Some("Bench-Cal".into()),
        };
        let m1 = crate::machine_registry::register_machine(
            &mut settings,
            "10.0.0.10:23",
            "network",
            &identity,
            100,
            &[],
        );
        let m1_new = crate::machine_registry::register_machine(
            &mut settings,
            "10.0.0.20:23",
            "network",
            &identity,
            200,
            &[],
        );
        let m1_serial = crate::machine_registry::register_machine(
            &mut settings,
            "COM5@115200",
            "serial",
            &identity,
            300,
            &[],
        );
        assert_eq!(m1.id, m1_new.id);
        assert_eq!(m1.id, m1_serial.id);

        // 旧 IP 记 1 个样本、新 IP 记 1 个样本：机器名下 network 凑够 2 个样本，旧键两边各只有 1 个
        assert_eq!(record_ratio(&mut settings, "10.0.0.10:23", 1.5, 1000), 1);
        assert_eq!(calibration_for(&settings, "10.0.0.10:23"), None);
        assert_eq!(record_ratio(&mut settings, "10.0.0.20:23", 1.3, 1100), 2);
        // 新旧网络地址都取到该机器 network 的中位数 1.4
        assert_eq!(calibration_for(&settings, "10.0.0.10:23"), Some((1.4, 2)));
        assert_eq!(calibration_for(&settings, "10.0.0.20:23"), Some((1.4, 2)));
        // 串口尚未记录样本，不借用网络样本
        assert_eq!(calibration_for(&settings, "COM5@115200"), None);

        // 写入超过 MAX_SAMPLES 只留最近 10 个
        for i in 0..12 {
            record_ratio(
                &mut settings,
                "10.0.0.20:23",
                1.0 + i as f64 * 0.05,
                2000 + i,
            );
        }
        let ratios =
            settings[crate::machine_registry::SETTINGS_KEY]["machines"][&m1.id]["time_calibration"]
                ["network"]["ratios"]
                .as_array()
                .unwrap();
        assert_eq!(ratios.len(), MAX_SAMPLES);

        // 未登记旧键数据仍可回退读取
        record_ratio(&mut settings, "10.0.0.88:23", 1.2, 3000);
        record_ratio(&mut settings, "10.0.0.88:23", 1.6, 3100);
        assert_eq!(calibration_for(&settings, "10.0.0.88:23"), Some((1.4, 2)));
    }
}
