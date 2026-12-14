//! 机器名册（融合技术书 r108 / r109，2026-12-13）：按固件身份里的机器名自动认机器。
//!
//! - 同一台雕刻机不管 IP 变没变、用 USB 串口还是 Wi-Fi，都归到同一台 `machine_id` 名下；
//! - 机器名有效（非空且非 FluidNC 出厂默认名）时按 `identity.machine_name`（大小写与首尾空白不敏感）归并，
//!   否则按地址沿用或新建；
//! - 存在运行目录 `settings.json` 的 `laser_machines` 键下，最多保留 [`MAX_MACHINES`] 台，
//!   超出按 `updated_at` 淘汰最旧且不在用的。

use super::*;

pub(crate) const SETTINGS_KEY: &str = "laser_machines";
pub(crate) const MAX_MACHINES: usize = 16;
const MAX_ADDRESSES_PER_MACHINE: usize = 16;

/// 登记或查询后返回给路由的机器摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MachineSummary {
    pub id: String,
    pub display_name: String,
    pub kind: String,
}

/// 同地址换机检测结果（双方固件身份均有效且明确不同时返回）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MachineSwapInfo {
    pub previous_label: String,
    pub new_label: String,
}

/// 预检阶段补读 `$I` 固件身份的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PreflightIdentityOutcome {
    /// 无需读取或读取干净完成（含旧 GRBL 干净返回 `error:3` 且信道干净就绪）
    Ok,
    /// 读取期间收到取消或同目标急停纪元变化
    Cancelled,
    /// `$I` 无应答超时、返回半截后信道脏或状态非就绪（需在预检阶段干净失败）
    NotReady(String),
}

/// 握手后登记机器名册的完整结果（含同地址换机与旧档案清理状态）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MachineHandshakeRegistration {
    pub machine: MachineSummary,
    pub machine_swapped: bool,
    pub profile_cleared: bool,
    pub previous_label: Option<String>,
    pub new_label: Option<String>,
}

impl MachineHandshakeRegistration {
    pub(crate) fn swap_notice(&self) -> Option<String> {
        if !self.machine_swapped {
            return None;
        }
        let detail = match (self.previous_label.as_deref(), self.new_label.as_deref()) {
            (Some(prev), Some(next)) if !prev.is_empty() && !next.is_empty() => {
                format!("（原 {prev} → 新 {next}）")
            }
            _ => String::new(),
        };
        Some(format!("检测到同地址换了机器，已清旧档案{detail}"))
    }
}

impl MachineSummary {
    pub(crate) fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "display_name": self.display_name,
            "kind": self.kind,
        })
    }
}

/// 判断固件 `$I` 报出的机器名是否有效、可作为跨地址归并依据：
/// 非空，且不是 FluidNC 出厂默认这类通用名（不区分大小写包含 `default` 或 `test drive`）。
pub(crate) fn is_valid_machine_name(name: Option<&str>) -> bool {
    let Some(trimmed) = name.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let lower = trimmed.to_ascii_lowercase();
    !lower.contains("default") && !lower.contains("test drive")
}

fn normalized_machine_name(name: &str) -> String {
    name.trim().to_lowercase()
}

/// 按目标描述推断连接方式（`"serial"` / `"network"`）。
pub(crate) fn infer_target_kind(target: &str) -> &'static str {
    let trimmed = target.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("serial:") || lower.starts_with("serial://") {
        return "serial";
    }
    if lower.starts_with("network:") || lower.starts_with("tcp://") {
        return "network";
    }
    let canon = laser_device::canonicalize_target_key(trimmed);
    let stripped_win = canon.strip_prefix(r"\\.\").unwrap_or(&canon);
    let is_com = stripped_win.len() >= 4
        && stripped_win
            .get(..3)
            .is_some_and(|p| p.eq_ignore_ascii_case("com"))
        && stripped_win[3..].bytes().all(|b| b.is_ascii_digit());
    if canon.contains('@') || canon.starts_with('/') || is_com {
        "serial"
    } else {
        "network"
    }
}

fn normalized_kind(raw: Option<&str>, target: &str) -> String {
    match raw.map(str::trim) {
        Some("serial") => "serial".to_owned(),
        Some("network") => "network".to_owned(),
        _ => infer_target_kind(target).to_owned(),
    }
}

fn machine_identity_json(identity: &laser_device::DeviceIdentity) -> serde_json::Value {
    serde_json::json!({
        "firmware": identity.firmware,
        "version": identity.version,
        "machine_name": identity.machine_name.as_deref().map(str::trim).filter(|s| !s.is_empty()),
    })
}

fn parse_machine_id_seq(id: &str) -> Option<u64> {
    id.strip_prefix("m-")?.parse::<u64>().ok()
}

fn allocate_machine_id(
    root: &mut serde_json::Map<String, serde_json::Value>,
    machines: &serde_json::Map<String, serde_json::Value>,
) -> String {
    let max_existing = machines
        .keys()
        .filter_map(|k| parse_machine_id_seq(k))
        .max()
        .unwrap_or(0);
    let mut seq = root
        .get("next_id")
        .and_then(|v| v.as_u64())
        .unwrap_or(1)
        .max(max_existing.saturating_add(1))
        .max(1);
    while machines.contains_key(&format!("m-{seq}")) {
        seq = seq.saturating_add(1);
    }
    root.insert("next_id".into(), serde_json::json!(seq.saturating_add(1)));
    format!("m-{seq}")
}

fn find_id_by_valid_name(
    machines: &serde_json::Map<String, serde_json::Value>,
    name: &str,
) -> Option<String> {
    let wanted = normalized_machine_name(name);
    machines
        .iter()
        .filter_map(|(id, entry)| {
            let stored = entry
                .get("identity")
                .and_then(|v| v.get("machine_name"))
                .and_then(|v| v.as_str())?;
            if is_valid_machine_name(Some(stored)) && normalized_machine_name(stored) == wanted {
                let updated = entry
                    .get("updated_at")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                Some((updated, id.clone()))
            } else {
                None
            }
        })
        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)))
        .map(|(_, id)| id)
}

fn find_id_and_kind_by_address(
    machines: &serde_json::Map<String, serde_json::Value>,
    target: &str,
) -> Option<(String, String)> {
    let mut best: Option<(u64, String, String)> = None;
    for (id, entry) in machines {
        let Some(addresses) = entry.get("addresses").and_then(|v| v.as_array()) else {
            continue;
        };
        for addr in addresses {
            let Some(addr_target) = addr.get("target").and_then(|v| v.as_str()) else {
                continue;
            };
            if laser_device::targets_match_canonical(addr_target, target) {
                let seen = addr
                    .get("last_seen_at")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let kind = normalized_kind(addr.get("kind").and_then(|v| v.as_str()), addr_target);
                let replace = match &best {
                    None => true,
                    Some((best_seen, best_id, _)) => {
                        seen > *best_seen || (seen == *best_seen && id < best_id)
                    }
                };
                if replace {
                    best = Some((seen, id.clone(), kind));
                }
            }
        }
    }
    best.map(|(_, id, kind)| (id, kind))
}

fn remove_address_from_other_machines(
    machines: &mut serde_json::Map<String, serde_json::Value>,
    keep_id: &str,
    target: &str,
) {
    for (id, entry) in machines.iter_mut() {
        if id == keep_id {
            continue;
        }
        let Some(addresses) = entry.get_mut("addresses").and_then(|v| v.as_array_mut()) else {
            continue;
        };
        addresses.retain(|addr| {
            addr.get("target")
                .and_then(|v| v.as_str())
                .is_none_or(|t| !laser_device::targets_match_canonical(t, target))
        });
    }
}

fn upsert_machine_address(
    entry: &mut serde_json::Map<String, serde_json::Value>,
    target: &str,
    kind: &str,
    now: u64,
) {
    let mut addresses = entry
        .get("addresses")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let new_item = serde_json::json!({
        "target": target,
        "kind": kind,
        "last_seen_at": now,
    });
    if let Some(existing) = addresses.iter_mut().find(|addr| {
        addr.get("target")
            .and_then(|v| v.as_str())
            .is_some_and(|t| laser_device::targets_match_canonical(t, target))
    }) {
        *existing = new_item;
    } else {
        addresses.push(new_item);
    }
    while addresses.len() > MAX_ADDRESSES_PER_MACHINE {
        let drop_idx = addresses
            .iter()
            .enumerate()
            .filter(|(_, addr)| {
                addr.get("target")
                    .and_then(|v| v.as_str())
                    .is_none_or(|t| !laser_device::targets_match_canonical(t, target))
            })
            .min_by_key(|(_, addr)| {
                addr.get("last_seen_at")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0)
            })
            .map(|(idx, _)| idx);
        match drop_idx {
            Some(idx) => {
                addresses.remove(idx);
            }
            None => break,
        }
    }
    entry.insert("addresses".into(), serde_json::Value::Array(addresses));
}

fn machine_matches_any_target(entry: &serde_json::Value, targets: &[String]) -> bool {
    if targets.is_empty() {
        return false;
    }
    let Some(addresses) = entry.get("addresses").and_then(|v| v.as_array()) else {
        return false;
    };
    addresses.iter().any(|addr| {
        addr.get("target")
            .and_then(|v| v.as_str())
            .is_some_and(|t| {
                targets
                    .iter()
                    .any(|active| laser_device::targets_match_canonical(t, active))
            })
    })
}

fn evict_overflow_machines(
    machines: &mut serde_json::Map<String, serde_json::Value>,
    keep_id: &str,
    in_use_targets: &[String],
) {
    while machines.len() > MAX_MACHINES {
        let candidate = machines
            .iter()
            .filter(|(id, entry)| {
                id.as_str() != keep_id && !machine_matches_any_target(entry, in_use_targets)
            })
            .min_by(|(id_a, a), (id_b, b)| {
                let ts_a = a.get("updated_at").and_then(|v| v.as_u64()).unwrap_or(0);
                let ts_b = b.get("updated_at").and_then(|v| v.as_u64()).unwrap_or(0);
                ts_a.cmp(&ts_b).then_with(|| id_a.cmp(id_b))
            })
            .map(|(id, _)| id.clone())
            .or_else(|| {
                machines
                    .iter()
                    .filter(|(id, _)| id.as_str() != keep_id)
                    .min_by(|(id_a, a), (id_b, b)| {
                        let ts_a = a.get("updated_at").and_then(|v| v.as_u64()).unwrap_or(0);
                        let ts_b = b.get("updated_at").and_then(|v| v.as_u64()).unwrap_or(0);
                        ts_a.cmp(&ts_b).then_with(|| id_a.cmp(id_b))
                    })
                    .map(|(id, _)| id.clone())
            });
        match candidate {
            Some(id) => {
                machines.remove(&id);
            }
            None => break,
        }
    }
}

/// 写入激光器类型到机器名册时的错误分类。
#[derive(Debug)]
pub(crate) enum SetLaserClassError {
    NotRegistered,
    Storage(String),
}

/// 机器材料参数表的用途（r111）：与材料库模式一致，另加图片专用 `photo`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum MachineMaterialMode {
    Raster,
    Outline,
    Cut,
    Photo,
}

impl MachineMaterialMode {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "raster" => Some(Self::Raster),
            "outline" => Some(Self::Outline),
            "cut" => Some(Self::Cut),
            "photo" => Some(Self::Photo),
            _ => None,
        }
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Raster => "raster",
            Self::Outline => "outline",
            Self::Cut => "cut",
            Self::Photo => "photo",
        }
    }

    /// 映射到通用材料库槽位（`photo` 覆盖 `raster`）。
    pub(crate) const fn library_slot(self) -> &'static str {
        match self {
            Self::Raster | Self::Photo => "raster",
            Self::Outline => "outline",
            Self::Cut => "cut",
        }
    }

    pub(crate) const fn is_cut(self) -> bool {
        matches!(self, Self::Cut)
    }
}

/// 机器名册中单条材料实测参数值（功率按 0..=1000 标尺）。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MachineMaterialEntry {
    pub laser_max_power: i32,
    pub feed_rate: i32,
    pub passes: i32,
    pub line_interval_mm: Option<f64>,
    pub midtone_gamma: Option<f64>,
    pub source: String,
    pub calibration_id: Option<String>,
    pub updated_at: u64,
}

impl MachineMaterialEntry {
    pub(crate) fn validate(&self, mode: MachineMaterialMode) -> Result<(), String> {
        if !matches!(self.source.as_str(), "test_card" | "select_cell" | "manual") {
            return Err("source 只能是 test_card、select_cell 或 manual".into());
        }
        if let Some(gamma) = self.midtone_gamma {
            if mode != MachineMaterialMode::Photo {
                return Err("midtone_gamma 仅适用于 photo 用途".into());
            }
            if !gamma.is_finite()
                || !(laser_core::image_job::MIN_MIDTONE_GAMMA
                    ..=laser_core::image_job::MAX_MIDTONE_GAMMA)
                    .contains(&gamma)
            {
                return Err(format!(
                    "midtone_gamma 必须在 {} ~ {} 之间",
                    laser_core::image_job::MIN_MIDTONE_GAMMA,
                    laser_core::image_job::MAX_MIDTONE_GAMMA
                ));
            }
        }
        let cell = laser_contracts::ParamCell {
            laser_min_power: 0,
            laser_max_power: self.laser_max_power,
            feed_rate: self.feed_rate,
            travel_rate: 3000,
            threshold: -1,
            passes: self.passes,
            pixel_size_mm: self.line_interval_mm.unwrap_or(0.1),
            power_scale: Some(1000),
            source: Some(self.source.clone()),
            notes: None,
            updated_at: Some(self.updated_at as f64),
            extra: std::collections::BTreeMap::new(),
        };
        cell.validate(1000, 100)
            .map_err(|err| format!("材料参数超出允许范围: {err}"))
    }

    pub(crate) fn to_json(&self) -> serde_json::Value {
        let mut obj = serde_json::Map::new();
        obj.insert(
            "laser_max_power".into(),
            serde_json::json!(self.laser_max_power),
        );
        obj.insert("feed_rate".into(), serde_json::json!(self.feed_rate));
        obj.insert("passes".into(), serde_json::json!(self.passes));
        if let Some(interval) = self.line_interval_mm {
            obj.insert("line_interval_mm".into(), serde_json::json!(interval));
        }
        if let Some(gamma) = self.midtone_gamma {
            obj.insert("midtone_gamma".into(), serde_json::json!(gamma));
        }
        obj.insert("source".into(), serde_json::json!(self.source));
        if let Some(cal_id) = &self.calibration_id {
            obj.insert("calibration_id".into(), serde_json::json!(cal_id));
        }
        obj.insert("updated_at".into(), serde_json::json!(self.updated_at));
        serde_json::Value::Object(obj)
    }

    fn from_json(mode: MachineMaterialMode, value: &serde_json::Value) -> Option<Self> {
        let obj = value.as_object()?;
        let laser_max_power = parse_strict_i32(obj.get("laser_max_power")?).ok()?;
        let feed_rate = parse_strict_i32(obj.get("feed_rate")?).ok()?;
        let passes = parse_strict_i32(obj.get("passes")?).ok()?;
        let line_interval_mm = match obj.get("line_interval_mm") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => Some(v.as_f64().filter(|n| n.is_finite() && *n > 0.0)?),
        };
        let midtone_gamma = match obj.get("midtone_gamma") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => Some(v.as_f64().filter(|n| n.is_finite())?),
        };
        let source = obj
            .get("source")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("manual")
            .to_owned();
        let calibration_id = obj
            .get("calibration_id")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let updated_at = obj
            .get("updated_at")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let entry = Self {
            laser_max_power,
            feed_rate,
            passes,
            line_interval_mm,
            midtone_gamma,
            source,
            calibration_id,
            updated_at,
        };
        entry.validate(mode).ok()?;
        Some(entry)
    }
}

/// 从名册中解析出的机器材料条目（供叠加查找使用）。
#[derive(Debug, Clone)]
pub(crate) struct ParsedMachineMaterial {
    pub material: String,
    pub thickness_key: String,
    pub mode: MachineMaterialMode,
    pub entry: MachineMaterialEntry,
}

/// 写入或清除机器材料参数时的错误分类。
#[derive(Debug)]
pub(crate) enum MachineMaterialError {
    Invalid {
        message: String,
        code: Option<&'static str>,
    },
    NotRegistered,
    Storage(String),
}

/// 写入机器材料参数时可选的“同时更新通用库”规格。
pub(crate) struct MachineLibrarySync<'a> {
    pub source: &'a str,
    pub notes: Option<&'a str>,
    pub title: Option<&'a str>,
}

/// 写入单条机器材料参数的入参。
pub(crate) struct SetMachineMaterialInput<'a> {
    pub target: &'a str,
    pub material: &'a str,
    pub thickness_key: &'a str,
    pub mode: MachineMaterialMode,
    pub entry: MachineMaterialEntry,
    pub library_sync: Option<MachineLibrarySync<'a>>,
}

/// 写入机器材料参数成功后的结构化结果。
pub(crate) struct SetMachineMaterialOutcome {
    pub summary: MachineSummary,
    pub key: String,
    pub entry: MachineMaterialEntry,
    pub machine_materials: serde_json::Value,
    pub machines: serde_json::Value,
    pub updated_library: Option<laser_contracts::MaterialLibrary>,
}

pub(crate) fn parse_strict_i32(value: &serde_json::Value) -> Result<i32, String> {
    if let Some(n) = value.as_i64() {
        return i32::try_from(n).map_err(|_| "整数超出范围".to_owned());
    }
    if let Some(f) = value.as_f64()
        && f.is_finite()
        && f.fract() == 0.0
        && f >= f64::from(i32::MIN)
        && f <= f64::from(i32::MAX)
    {
        return Ok(f as i32);
    }
    Err("必须是整数".to_owned())
}

pub(crate) fn parse_strict_f64(value: &serde_json::Value) -> Result<f64, String> {
    match value {
        serde_json::Value::Number(num) => num
            .as_f64()
            .filter(|v| v.is_finite())
            .ok_or_else(|| "必须是有限数字".to_owned()),
        _ => Err("必须是有限数字".to_owned()),
    }
}

/// 规范化机器材料键的厚度段（与材料库一致：`"surface"` 或正有限数字的 `f64::to_string()`）。
pub(crate) fn normalize_thickness_key_for_machine(
    thickness_value: Option<&serde_json::Value>,
    surface: bool,
    mode: MachineMaterialMode,
) -> Result<String, String> {
    let is_surface = surface
        || thickness_value
            .and_then(serde_json::Value::as_str)
            .is_some_and(|s| s.trim() == laser_contracts::SURFACE_THICKNESS_KEY);
    if is_surface {
        if mode.is_cut() {
            return Err("表面通用条目只能存雕刻参数，切割必须按真实厚度保存".into());
        }
        return Ok(laser_contracts::SURFACE_THICKNESS_KEY.to_owned());
    }
    let parsed = match thickness_value {
        Some(serde_json::Value::Number(n)) => n.as_f64(),
        Some(serde_json::Value::String(s)) => s.trim().parse::<f64>().ok(),
        _ => None,
    };
    match parsed.filter(|v| v.is_finite() && *v > 0.0) {
        Some(v) => Ok(v.to_string()),
        None => Err("thickness_mm 必须是大于 0 的数字".into()),
    }
}

pub(crate) fn machine_material_key(
    material: &str,
    thickness_key: &str,
    mode: MachineMaterialMode,
) -> String {
    format!("{material}|{thickness_key}|{}", mode.as_str())
}

pub(crate) fn parse_machine_material_key(
    key: &str,
) -> Option<(String, String, MachineMaterialMode)> {
    let (head, mode_raw) = key.rsplit_once('|')?;
    let (mat_raw, thick_raw) = head.rsplit_once('|')?;
    let material = mat_raw.trim();
    if material.is_empty() || material.contains('|') {
        return None;
    }
    let mode = MachineMaterialMode::parse(mode_raw)?;
    let thick = thick_raw.trim();
    if thick == laser_contracts::SURFACE_THICKNESS_KEY {
        if mode.is_cut() {
            return None;
        }
        return Some((material.to_owned(), thick.to_owned(), mode));
    }
    let value = thick
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)?;
    Some((material.to_owned(), value.to_string(), mode))
}

fn thickness_str_equivalent(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    if a == laser_contracts::SURFACE_THICKNESS_KEY || b == laser_contracts::SURFACE_THICKNESS_KEY {
        return false;
    }
    match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
        (Ok(va), Ok(vb)) if va.is_finite() && vb.is_finite() => (va - vb).abs() <= 1e-9,
        _ => false,
    }
}

fn remove_equivalent_material_keys(
    materials: &mut serde_json::Map<String, serde_json::Value>,
    material_names: &[&str],
    thickness_key: &str,
    mode: MachineMaterialMode,
) -> bool {
    let matched: Vec<String> = materials
        .keys()
        .filter(|k| {
            let Some((stored_mat, stored_thick, stored_mode)) = parse_machine_material_key(k)
            else {
                return false;
            };
            stored_mode == mode
                && thickness_str_equivalent(&stored_thick, thickness_key)
                && material_names
                    .iter()
                    .any(|cand| stored_mat.eq_ignore_ascii_case(cand))
        })
        .cloned()
        .collect();
    let removed = !matched.is_empty();
    for k in matched {
        materials.remove(&k);
    }
    removed
}

/// 按地址查询已登记机器摘要及其全部合法 `materials` 条目（供叠加查找使用）。
pub(crate) fn find_machine_materials_for_target(
    settings: &serde_json::Map<String, serde_json::Value>,
    target_describe: &str,
) -> Option<(MachineSummary, Vec<ParsedMachineMaterial>)> {
    let machines = settings.get(SETTINGS_KEY)?.get("machines")?.as_object()?;
    let (id, kind) = find_id_and_kind_by_address(machines, target_describe)?;
    let entry = machines.get(&id)?;
    let display_name = entry
        .get("display_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(target_describe)
        .to_owned();
    let parsed = entry
        .get("materials")
        .and_then(|v| v.as_object())
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| {
                    let (material, thickness_key, mode) = parse_machine_material_key(k)?;
                    let entry = MachineMaterialEntry::from_json(mode, v)?;
                    Some(ParsedMachineMaterial {
                        material,
                        thickness_key,
                        mode,
                        entry,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some((
        MachineSummary {
            id,
            display_name,
            kind,
        },
        parsed,
    ))
}

/// 就地给已登记机器写入一条材料实测参数；地址未登记返回 `None`。
pub(crate) fn set_machine_material_in_settings(
    settings: &mut serde_json::Map<String, serde_json::Value>,
    target_describe: &str,
    canonical_material: &str,
    raw_material: &str,
    thickness_key: &str,
    mode: MachineMaterialMode,
    entry: &MachineMaterialEntry,
    now: u64,
) -> Option<(MachineSummary, String, serde_json::Value)> {
    let machines = settings
        .get_mut(SETTINGS_KEY)?
        .get_mut("machines")?
        .as_object_mut()?;
    let (id, kind) = find_id_and_kind_by_address(machines, target_describe)?;
    let machine_obj = machines.get_mut(&id)?.as_object_mut()?;
    let mut materials = machine_obj
        .get("materials")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let candidates = [canonical_material, raw_material];
    remove_equivalent_material_keys(&mut materials, &candidates, thickness_key, mode);
    let key = machine_material_key(canonical_material, thickness_key, mode);
    materials.insert(key.clone(), entry.to_json());
    let materials_val = serde_json::Value::Object(materials);
    machine_obj.insert("materials".into(), materials_val.clone());
    let prev_updated = machine_obj
        .get("updated_at")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if now > prev_updated {
        machine_obj.insert("updated_at".into(), serde_json::json!(now));
    }
    let display_name = machine_obj
        .get("display_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(target_describe)
        .to_owned();
    Some((
        MachineSummary {
            id,
            display_name,
            kind,
        },
        key,
        materials_val,
    ))
}

/// 就地清除已登记机器的一条材料实测参数；地址未登记返回 `None`。
pub(crate) fn clear_machine_material_in_settings(
    settings: &mut serde_json::Map<String, serde_json::Value>,
    target_describe: &str,
    canonical_material: &str,
    raw_material: &str,
    thickness_key: &str,
    mode: MachineMaterialMode,
    now: u64,
) -> Option<(MachineSummary, String, bool, serde_json::Value)> {
    let machines = settings
        .get_mut(SETTINGS_KEY)?
        .get_mut("machines")?
        .as_object_mut()?;
    let (id, kind) = find_id_and_kind_by_address(machines, target_describe)?;
    let machine_obj = machines.get_mut(&id)?.as_object_mut()?;
    let mut materials = machine_obj
        .get("materials")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let candidates = [canonical_material, raw_material];
    let removed = remove_equivalent_material_keys(&mut materials, &candidates, thickness_key, mode);
    let key = machine_material_key(canonical_material, thickness_key, mode);
    let materials_val = serde_json::Value::Object(materials.clone());
    if materials.is_empty() {
        machine_obj.remove("materials");
    } else {
        machine_obj.insert("materials".into(), materials_val.clone());
    }
    if removed {
        let prev_updated = machine_obj
            .get("updated_at")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        if now > prev_updated {
            machine_obj.insert("updated_at".into(), serde_json::json!(now));
        }
    }
    let display_name = machine_obj
        .get("display_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(target_describe)
        .to_owned();
    Some((
        MachineSummary {
            id,
            display_name,
            kind,
        },
        key,
        removed,
        materials_val,
    ))
}

/// 按地址查询已登记机器保存的激光器类型（未登记或未设置时返回 `None`）。
pub(crate) fn find_machine_laser_class(
    settings: &serde_json::Map<String, serde_json::Value>,
    target_describe: &str,
) -> Option<laser_core::test_card::LaserClass> {
    let machines = settings.get(SETTINGS_KEY)?.get("machines")?.as_object()?;
    let (id, _) = find_id_and_kind_by_address(machines, target_describe)?;
    let raw = machines.get(&id)?.get("laser_class")?.as_str()?;
    laser_core::test_card::LaserClass::parse(raw)
}

/// 按地址给已登记的机器写入激光器类型（就地修改 `settings` 映射；地址未登记返回 `None`）。
pub(crate) fn set_machine_laser_class(
    settings: &mut serde_json::Map<String, serde_json::Value>,
    target_describe: &str,
    laser_class: laser_core::test_card::LaserClass,
    now: u64,
) -> Option<MachineSummary> {
    let machines = settings
        .get_mut(SETTINGS_KEY)?
        .get_mut("machines")?
        .as_object_mut()?;
    let (id, kind) = find_id_and_kind_by_address(machines, target_describe)?;
    let entry = machines.get_mut(&id)?.as_object_mut()?;
    entry.insert(
        "laser_class".into(),
        serde_json::json!(laser_class.as_str()),
    );
    let prev_updated = entry
        .get("updated_at")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if now > prev_updated {
        entry.insert("updated_at".into(), serde_json::json!(now));
    }
    let display_name = entry
        .get("display_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(target_describe)
        .to_owned();
    Some(MachineSummary {
        id,
        display_name,
        kind,
    })
}

/// 按地址查找已登记的机器摘要（大小写与端口规范化复用 `targets_match_canonical`）。
pub(crate) fn find_machine_for_target(
    settings: &serde_json::Map<String, serde_json::Value>,
    target_describe: &str,
) -> Option<MachineSummary> {
    let machines = settings.get(SETTINGS_KEY)?.get("machines")?.as_object()?;
    let (id, kind) = find_id_and_kind_by_address(machines, target_describe)?;
    let display_name = machines
        .get(&id)?
        .get("display_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(target_describe)
        .to_owned();
    Some(MachineSummary {
        id,
        display_name,
        kind,
    })
}

fn format_identity_label(
    name: Option<&str>,
    firmware: Option<&str>,
    version: Option<&str>,
    fallback: &str,
) -> String {
    if let Some(n) = name.map(str::trim).filter(|s| !s.is_empty()) {
        return n.to_owned();
    }
    let fw = firmware.map(str::trim).filter(|s| !s.is_empty());
    let ver = version.map(str::trim).filter(|s| !s.is_empty());
    match (fw, ver) {
        (Some(f), Some(v)) if !v.contains(f) => format!("{f} {v}"),
        (Some(_), Some(v)) => v.to_owned(),
        (Some(f), None) => f.to_owned(),
        (None, Some(v)) => v.to_owned(),
        (None, None) => fallback.to_owned(),
    }
}

/// 检测某地址在握手时是否换了另一台机器（C1-7）：
/// - 仅当机器名册里该地址已有登记、且原记录与本次握手的固件身份均有效并明确不同时才判定为换机；
/// - 双方都有有效机器名时比较规范化机器名；否则仅当双方都有非空固件名且固件族不同（如 GRBL ↔ FluidNC）才判换机；
/// - 同机升级版本、偶发未报 `Machine:` 行、或任一侧无有效身份一律不判换机，防止误清手填档案。
pub(crate) fn detect_same_address_machine_swap(
    settings: &serde_json::Map<String, serde_json::Value>,
    target: &str,
    identity: &laser_device::DeviceIdentity,
) -> Option<MachineSwapInfo> {
    if identity.is_empty() {
        return None;
    }
    let machines = settings.get(SETTINGS_KEY)?.get("machines")?.as_object()?;
    let (prev_id, _) = find_id_and_kind_by_address(machines, target)?;
    let prev_entry = machines.get(&prev_id)?;
    let prev_id_obj = prev_entry.get("identity")?.as_object()?;

    let non_empty_val = |key: &str| {
        prev_id_obj
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let prev_fw = non_empty_val("firmware");
    let prev_ver = non_empty_val("version");
    let prev_raw_name = non_empty_val("machine_name");
    let prev_valid_name = prev_raw_name.filter(|n| is_valid_machine_name(Some(n)));
    let prev_placeholder_name = prev_raw_name.filter(|n| !is_valid_machine_name(Some(n)));

    let inc_fw = identity
        .firmware
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let inc_ver = identity
        .version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let inc_raw_name = identity
        .machine_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let inc_valid_name = inc_raw_name.filter(|n| is_valid_machine_name(Some(n)));
    let inc_placeholder_name = inc_raw_name.filter(|n| !is_valid_machine_name(Some(n)));

    let prev_has_valid = prev_fw.is_some() || prev_ver.is_some() || prev_raw_name.is_some();
    let inc_has_valid = inc_fw.is_some() || inc_ver.is_some() || inc_raw_name.is_some();
    if !prev_has_valid || !inc_has_valid {
        return None;
    }

    let swapped = match (prev_valid_name, inc_valid_name) {
        (Some(prev_n), Some(inc_n)) => {
            normalized_machine_name(prev_n) != normalized_machine_name(inc_n)
        }
        // 一侧是有效机器名、另一侧明确上报了占位名（非空但无效，如 Default / Test Drive）→ 判定换机；
        // 只有一侧完全没上报机器名时才退回固件族比较。
        (Some(_), None) if inc_placeholder_name.is_some() => true,
        (None, Some(_)) if prev_placeholder_name.is_some() => true,
        _ => match (prev_fw, inc_fw) {
            (Some(pf), Some(inf)) => !pf.eq_ignore_ascii_case(inf),
            _ => false,
        },
    };
    if !swapped {
        return None;
    }

    let prev_display = prev_entry
        .get("display_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let previous_label = format_identity_label(
        prev_valid_name.or(prev_placeholder_name).or(prev_display),
        prev_fw,
        prev_ver,
        &prev_id,
    );
    let new_label = format_identity_label(
        inc_valid_name.or(inc_placeholder_name),
        inc_fw,
        inc_ver,
        target,
    );
    Some(MachineSwapInfo {
        previous_label,
        new_label,
    })
}

/// 握手读到身份后把该地址登记或归并到机器名册（就地修改 `settings` 映射）。
pub(crate) fn register_machine(
    settings: &mut serde_json::Map<String, serde_json::Value>,
    target: &str,
    kind: &str,
    identity: &laser_device::DeviceIdentity,
    now: u64,
    in_use_targets: &[String],
) -> MachineSummary {
    let is_swapped = detect_same_address_machine_swap(settings, target, identity).is_some();
    let mut root = settings
        .get(SETTINGS_KEY)
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let mut machines = root
        .get("machines")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let kind_norm = normalized_kind(Some(kind), target);
    let valid_name = identity
        .machine_name
        .as_deref()
        .map(str::trim)
        .filter(|name| is_valid_machine_name(Some(name)));

    let (machine_id, display_name) = if let Some(name) = valid_name {
        let id = match find_id_by_valid_name(&machines, name) {
            Some(existing_id) => existing_id,
            None => {
                let new_id = allocate_machine_id(&mut root, &machines);
                machines.insert(
                    new_id.clone(),
                    serde_json::json!({
                        "display_name": name,
                        "identity": machine_identity_json(identity),
                        "addresses": [],
                        "created_at": now,
                        "updated_at": now,
                    }),
                );
                new_id
            }
        };
        remove_address_from_other_machines(&mut machines, &id, target);
        let mut display = name.to_owned();
        if let Some(entry) = machines.get_mut(&id).and_then(|v| v.as_object_mut()) {
            display = entry
                .get("display_name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(name)
                .to_owned();
            entry.insert("display_name".into(), serde_json::json!(display));
            entry.insert("identity".into(), machine_identity_json(identity));
            upsert_machine_address(entry, target, &kind_norm, now);
            entry.insert("updated_at".into(), serde_json::json!(now));
        }
        (id, display)
    } else {
        let existing_id = if is_swapped {
            None
        } else {
            find_id_and_kind_by_address(&machines, target).map(|(id, _)| id)
        };
        let id = match existing_id {
            Some(id) => id,
            None => {
                let new_id = allocate_machine_id(&mut root, &machines);
                machines.insert(
                    new_id.clone(),
                    serde_json::json!({
                        "display_name": target,
                        "identity": machine_identity_json(identity),
                        "addresses": [],
                        "created_at": now,
                        "updated_at": now,
                    }),
                );
                new_id
            }
        };
        if is_swapped {
            remove_address_from_other_machines(&mut machines, &id, target);
        }
        let mut display = target.to_owned();
        if let Some(entry) = machines.get_mut(&id).and_then(|v| v.as_object_mut()) {
            display = entry
                .get("display_name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(target)
                .to_owned();
            let mut next_identity = machine_identity_json(identity);
            // 原机器已有有效机器名、本次同固件但完全未报 Machine 行时，保留原机器名避免丢失归并键
            let inc_has_machine_name = identity
                .machine_name
                .as_deref()
                .map(str::trim)
                .is_some_and(|s| !s.is_empty());
            if !inc_has_machine_name
                && let Some(prev_id) = entry.get("identity")
                && let Some(prev_name) = prev_id.get("machine_name").and_then(|v| v.as_str())
                && is_valid_machine_name(Some(prev_name))
                && prev_id.get("firmware").and_then(|v| v.as_str()) == identity.firmware.as_deref()
                && let Some(obj) = next_identity.as_object_mut()
            {
                obj.insert("machine_name".into(), serde_json::json!(prev_name));
            }
            entry.insert("identity".into(), next_identity);
            upsert_machine_address(entry, target, &kind_norm, now);
            entry.insert("updated_at".into(), serde_json::json!(now));
        }
        (id, display)
    };

    evict_overflow_machines(&mut machines, &machine_id, in_use_targets);
    root.insert("machines".into(), serde_json::Value::Object(machines));
    settings.insert(SETTINGS_KEY.into(), serde_json::Value::Object(root));

    MachineSummary {
        id: machine_id,
        display_name,
        kind: kind_norm,
    }
}

/// 列出名册中全部机器（按 `updated_at` 降序），供 `GET /api/machines` 返回。
pub(crate) fn list_machines_json(
    settings: &serde_json::Map<String, serde_json::Value>,
) -> serde_json::Value {
    let mut items: Vec<(u64, String, serde_json::Value)> = settings
        .get(SETTINGS_KEY)
        .and_then(|v| v.get("machines"))
        .and_then(|v| v.as_object())
        .map(|machines| {
            machines
                .iter()
                .map(|(id, entry)| {
                    let updated = entry
                        .get("updated_at")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    let mut obj = serde_json::Map::new();
                    obj.insert("id".into(), serde_json::json!(id));
                    obj.insert(
                        "display_name".into(),
                        entry
                            .get("display_name")
                            .cloned()
                            .unwrap_or_else(|| serde_json::json!("")),
                    );
                    obj.insert(
                        "identity".into(),
                        entry
                            .get("identity")
                            .cloned()
                            .unwrap_or(serde_json::Value::Null),
                    );
                    obj.insert(
                        "addresses".into(),
                        entry
                            .get("addresses")
                            .cloned()
                            .unwrap_or_else(|| serde_json::json!([])),
                    );
                    if let Some(lc) = entry.get("link_capacity") {
                        obj.insert("link_capacity".into(), lc.clone());
                    }
                    if let Some(tc) = entry.get("time_calibration") {
                        obj.insert("time_calibration".into(), tc.clone());
                    }
                    if let Some(laser_class) = entry
                        .get("laser_class")
                        .and_then(|v| v.as_str())
                        .and_then(laser_core::test_card::LaserClass::parse)
                    {
                        obj.insert(
                            "laser_class".into(),
                            serde_json::json!(laser_class.as_str()),
                        );
                    }
                    obj.insert(
                        "materials".into(),
                        entry
                            .get("materials")
                            .and_then(|v| v.as_object())
                            .map(|m| serde_json::Value::Object(m.clone()))
                            .unwrap_or_else(|| serde_json::json!({})),
                    );
                    obj.insert(
                        "created_at".into(),
                        entry
                            .get("created_at")
                            .cloned()
                            .unwrap_or_else(|| serde_json::json!(0)),
                    );
                    obj.insert(
                        "updated_at".into(),
                        entry
                            .get("updated_at")
                            .cloned()
                            .unwrap_or_else(|| serde_json::json!(0)),
                    );
                    (updated, id.clone(), serde_json::Value::Object(obj))
                })
                .collect()
        })
        .unwrap_or_default();
    items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let list: Vec<serde_json::Value> = items.into_iter().map(|(_, _, v)| v).collect();
    serde_json::json!({ "machines": list })
}

impl ApiService {
    /// 收集当前正在使用（已连接、记住的连接、运行中或待确认停止任务）的目标描述，供名册淘汰时避让。
    fn active_machine_targets(&self) -> Vec<String> {
        let mut targets = Vec::new();
        if let Some(spec) = self.connected_target_snapshot().and_then(|s| s.spec) {
            targets.push(spec.describe());
        }
        if let Some(fields) = self
            .verified_connection()
            .and_then(|v| v.get("fields").and_then(|f| f.as_object()).cloned())
            && let Ok(spec) = self.connection_spec_from_request(&fields)
        {
            targets.push(spec.describe());
        }
        if let Ok(jobs) = self.active_jobs.lock() {
            for job in jobs.values() {
                targets.push(job.target.clone());
            }
        }
        if let Ok(uncertain) = self.uncertain_jobs.lock() {
            for job in uncertain.values() {
                targets.push(job.target.clone());
            }
        }
        targets
    }

    /// 按连接描述查询已登记的机器编号与连接方式（`machine_id`, `"serial"|"network"`）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn machine_for_target(&self, target_describe: &str) -> Option<(String, String)> {
        let summary = self.machine_summary_for_target(target_describe)?;
        Some((summary.id, summary.kind))
    }

    /// 按连接描述只读查询已登记的机器摘要。
    pub(crate) fn machine_summary_for_target(
        &self,
        target_describe: &str,
    ) -> Option<MachineSummary> {
        self.runtime_path.as_ref()?;
        let settings = read_runtime_settings(self.runtime_path.as_deref());
        find_machine_for_target(&settings, target_describe)
    }

    /// 只读判断某地址读到的固件身份是否与机器名册里上次登记的属于另一台机器。
    pub(crate) fn is_machine_swap_for_target(
        &self,
        spec: &laser_device::ConnectionSpec,
        identity: &laser_device::DeviceIdentity,
    ) -> bool {
        if identity.is_empty() || self.runtime_path.is_none() {
            return false;
        }
        let settings = read_runtime_settings(self.runtime_path.as_deref());
        detect_same_address_machine_swap(&settings, &spec.describe(), identity).is_some()
    }

    /// 握手成功且读到身份后登记进机器名册；若同地址换了另一台机器（双方身份有效且不同），
    /// 同时由后端清理该 `target_key` 的 `laser_machine_profiles`（手填行程 / 加速度 / 扫描偏移）并持久化墓碑。
    pub(crate) fn register_machine_on_handshake_detailed(
        &self,
        spec: &laser_device::ConnectionSpec,
        identity: &laser_device::DeviceIdentity,
    ) -> Option<MachineHandshakeRegistration> {
        if identity.is_empty() || self.runtime_path.is_none() {
            return None;
        }
        let target = spec.describe();
        let target_key = crate::machine_profiles::connection_target_key(spec);
        let kind = spec.mode();
        let now = unix_seconds();
        let in_use = self.active_machine_targets();
        let mut outcome: Option<MachineHandshakeRegistration> = None;
        match update_runtime_settings(self.runtime_path.as_deref(), |settings| {
            let swap = detect_same_address_machine_swap(settings, &target, identity);
            let machine = register_machine(settings, &target, kind, identity, now, &in_use);
            let mut profile_cleared = false;
            if swap.is_some() {
                let mut profiles =
                    crate::machine_profiles::MachineProfileStore::from_settings_value(
                        settings.get(crate::machine_profiles::MACHINE_PROFILES_KEY),
                    );
                profiles.clear_target(&target_key);
                settings.insert(
                    crate::machine_profiles::MACHINE_PROFILES_KEY.into(),
                    profiles.to_storage_json(),
                );
                profile_cleared = true;
            }
            outcome = Some(MachineHandshakeRegistration {
                machine,
                machine_swapped: swap.is_some(),
                profile_cleared,
                previous_label: swap.as_ref().map(|s| s.previous_label.clone()),
                new_label: swap.as_ref().map(|s| s.new_label.clone()),
            });
        }) {
            Ok(()) => {
                if let Some(ref reg) = outcome
                    && reg.profile_cleared
                    && let Ok(mut slot) = self.machine_profiles.write()
                {
                    slot.clear_target(&target_key);
                }
                self.invalidate_runtime_settings_cache();
                outcome
            }
            Err(err) => {
                laser_runtime::app_log::warn(
                    "laser-api",
                    format!("机器名册登记写入失败 ({target}): {err}"),
                );
                None
            }
        }
    }

    /// 握手成功且读到身份后登记进机器名册，返回登记后的机器摘要（无运行目录或写盘失败时返回 `None`）。
    pub(crate) fn register_machine_on_handshake(
        &self,
        spec: &laser_device::ConnectionSpec,
        identity: &laser_device::DeviceIdentity,
    ) -> Option<MachineSummary> {
        self.register_machine_on_handshake_detailed(spec, identity)
            .map(|reg| reg.machine)
    }

    /// 判断预检阶段是否需要补读 `$I` 固件身份：
    /// - 无运行目录时不读；
    /// - 该地址尚未在机器名册中登记，**或**本进程当前不是连着这个目标（未连接或已连着别的目标，即本次是新建连），都要读；
    /// - 已连着同一已登记目标的连续操作不重复读。
    pub(crate) fn should_query_identity_on_preflight(
        &self,
        spec: &laser_device::ConnectionSpec,
    ) -> bool {
        if self.runtime_path.is_none() {
            return false;
        }
        if self.machine_for_target(&spec.describe()).is_none() {
            return true;
        }
        if !self.is_laser_connected() {
            return true;
        }
        let our_key = crate::machine_profiles::connection_target_key(spec);
        self.laser_connected_target_key().as_deref() != Some(our_key.as_str())
    }

    /// 预检阶段在 `$$`/`$CD` 之后、解除预检守卫与通知“开始”之前补读固件身份（`$I`）并登记进机器名册：
    /// - 支持取消与急停纪元检测；
    /// - 读完若顺序信道不干净或设备状态非就绪，返回 `NotReady` 让预检干净失败（不打 `0x18`、不置 failed、不进 uncertain_jobs）；
    /// - 读到有效身份时走 `register_machine_on_handshake_detailed`（含同址换机检测与清旧档案）。
    pub(crate) fn preflight_query_and_register_identity<T: laser_device::DeviceTransport>(
        &self,
        device: &mut laser_device::DeviceConnection<T>,
        spec: &laser_device::ConnectionSpec,
        cancel: &laser_device::CancellationToken,
        estop_epoch: u64,
    ) -> PreflightIdentityOutcome {
        if !self.should_query_identity_on_preflight(spec) {
            return PreflightIdentityOutcome::Ok;
        }
        let target = spec.describe();
        if cancel.is_cancelled()
            || crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, &target)
                != estop_epoch
        {
            cancel.cancel();
            return PreflightIdentityOutcome::Cancelled;
        }
        let identity =
            device.query_identity_cancellable(std::time::Duration::from_millis(500), Some(cancel));
        if cancel.is_cancelled()
            || crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, &target)
                != estop_epoch
        {
            cancel.cancel();
            return PreflightIdentityOutcome::Cancelled;
        }
        if !device.is_channel_clean_for_reuse()
            || device.state() != laser_device::DeviceState::Ready
        {
            return PreflightIdentityOutcome::NotReady(
                "读取机器身份没有应答，请重新连接设备后再试".into(),
            );
        }
        if let Some(identity) = identity {
            let _ = self.register_machine_on_handshake_detailed(spec, &identity);
        }
        PreflightIdentityOutcome::Ok
    }

    /// 按连接描述查询已登记机器保存的激光器类型（未登记或未设置返回 `None`）。
    pub(crate) fn machine_laser_class_for_target(
        &self,
        target_describe: &str,
    ) -> Option<laser_core::test_card::LaserClass> {
        self.runtime_path.as_ref()?;
        let settings = read_runtime_settings(self.runtime_path.as_deref());
        find_machine_laser_class(&settings, target_describe)
    }

    /// `POST /api/machines {action:"set_laser_class", target, laser_class}`：给已登记机器写入激光器类型。
    pub(crate) fn set_machine_laser_class(
        &self,
        target_describe: &str,
        laser_class: laser_core::test_card::LaserClass,
    ) -> Result<serde_json::Value, SetLaserClassError> {
        let Some(runtime_path) = self.runtime_path.as_deref() else {
            return Err(SetLaserClassError::NotRegistered);
        };
        let settings_file = laser_runtime::settings_store::settings_path(runtime_path);
        let lock = laser_runtime::settings_store::lock(&settings_file);
        let mut root = lock.read_checked().map_err(SetLaserClassError::Storage)?;
        let now = unix_seconds();
        let Some(summary) = set_machine_laser_class(&mut root, target_describe, laser_class, now)
        else {
            return Err(SetLaserClassError::NotRegistered);
        };
        lock.write(&root).map_err(SetLaserClassError::Storage)?;
        self.invalidate_runtime_settings_cache();
        let list = list_machines_json(&root);
        Ok(serde_json::json!({
            "machine": {
                "id": summary.id,
                "display_name": summary.display_name,
                "kind": summary.kind,
                "laser_class": laser_class.as_str(),
            },
            "machines": list["machines"],
        }))
    }

    /// `GET /api/machines`：列出已登记的雕刻机名册（只读）。
    pub(crate) fn machines_status(&self) -> serde_json::Value {
        let settings = read_runtime_settings(self.runtime_path.as_deref());
        list_machines_json(&settings)
    }

    /// 写入已登记机器的单条材料实测参数；当 `library_sync` 为 `Some` 时同步写入通用材料库，
    /// 任一步骤失败整体报错且不留半截（锁序固定：`material_write_lock` → `settings_store::lock`）。
    pub(crate) fn set_machine_material_params(
        &self,
        input: SetMachineMaterialInput<'_>,
    ) -> Result<SetMachineMaterialOutcome, MachineMaterialError> {
        let target = input.target.trim();
        if target.is_empty() {
            return Err(MachineMaterialError::Invalid {
                message: "target 不能为空".into(),
                code: None,
            });
        }
        let raw_material = input.material.trim();
        if raw_material.is_empty() {
            return Err(MachineMaterialError::Invalid {
                message: "material 不能为空".into(),
                code: None,
            });
        }
        if raw_material.contains('|') {
            return Err(MachineMaterialError::Invalid {
                message: "material 名称不能包含 |".into(),
                code: None,
            });
        }
        if let Err(err) = validate_material_safety(raw_material) {
            return Err(MachineMaterialError::Invalid {
                message: err,
                code: Some("material_safety_blocked"),
            });
        }
        if let Err(err) = input.entry.validate(input.mode) {
            return Err(MachineMaterialError::Invalid {
                message: err,
                code: None,
            });
        }

        let _mat_guard = input.library_sync.as_ref().map(|_| {
            self.material_write_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        });

        let Some(runtime_path) = self.runtime_path.as_deref() else {
            return Err(MachineMaterialError::NotRegistered);
        };
        let settings_file = laser_runtime::settings_store::settings_path(runtime_path);
        let lock = laser_runtime::settings_store::lock(&settings_file);
        let mut root = lock.read_checked().map_err(MachineMaterialError::Storage)?;
        if find_machine_for_target(&root, target).is_none() {
            return Err(MachineMaterialError::NotRegistered);
        }

        // 先按通用库解析规范材料名（如别名 "basswood" → "椴木"）；若需同步写通用库，则在此完成写入，
        // 写通用库失败时绝不触碰 settings.json，杜绝留半截。
        let (canonical_material, previous_library, updated_library) =
            if let Some(sync_spec) = input.library_sync {
                let prev = load_effective_material_library(
                    &self.settings,
                    self.runtime_db.as_ref(),
                    &self.materials,
                )
                .map_err(MachineMaterialError::Storage)?;
                let mut next = prev.clone();
                let canonical = apply_single_save_to_library(
                    &mut next,
                    &MaterialLibrarySingleSave {
                        material: raw_material,
                        thickness_key: input.thickness_key,
                        mode: input.mode,
                        laser_max_power: input.entry.laser_max_power,
                        feed_rate: input.entry.feed_rate,
                        passes: input.entry.passes,
                        pixel_size_mm: input.entry.line_interval_mm,
                        source: sync_spec.source,
                        notes: sync_spec.notes,
                        title: sync_spec.title,
                    },
                )
                .map_err(|message| MachineMaterialError::Invalid {
                    message,
                    code: None,
                })?;
                persist_material_library(&self.settings, self.runtime_db.as_ref(), &next, || {
                    sync_library_to_db(self.runtime_db.as_ref(), &next)
                })
                .map_err(MachineMaterialError::Storage)?;
                (canonical, Some(prev), Some(next))
            } else {
                let canonical = self
                    .effective_material_library()
                    .ok()
                    .map(|lib| canonical_material_name_in_library(&lib, raw_material))
                    .unwrap_or_else(|| raw_material.to_owned());
                (canonical, None, None)
            };

        let now = unix_seconds();
        let mut entry = input.entry;
        entry.updated_at = now;
        let Some((summary, key, machine_materials)) = set_machine_material_in_settings(
            &mut root,
            target,
            &canonical_material,
            raw_material,
            input.thickness_key,
            input.mode,
            &entry,
            now,
        ) else {
            return Err(MachineMaterialError::NotRegistered);
        };
        if let Err(err) = lock.write(&root) {
            if let Some(prev) = previous_library {
                let _ = persist_material_library(
                    &self.settings,
                    self.runtime_db.as_ref(),
                    &prev,
                    || replace_library_in_db(self.runtime_db.as_ref(), &prev),
                );
            }
            return Err(MachineMaterialError::Storage(err));
        }
        self.invalidate_runtime_settings_cache();
        crate::materials::bump_material_file_write_generation();
        let list = list_machines_json(&root);
        Ok(SetMachineMaterialOutcome {
            summary,
            key,
            entry,
            machine_materials,
            machines: list["machines"].clone(),
            updated_library,
        })
    }

    /// 清除已登记机器的单条材料实测参数，回到通用推荐。
    pub(crate) fn clear_machine_material_params(
        &self,
        target: &str,
        material: &str,
        thickness_key: &str,
        mode: MachineMaterialMode,
    ) -> Result<serde_json::Value, MachineMaterialError> {
        let target = target.trim();
        if target.is_empty() {
            return Err(MachineMaterialError::Invalid {
                message: "target 不能为空".into(),
                code: None,
            });
        }
        let raw_material = material.trim();
        if raw_material.is_empty() {
            return Err(MachineMaterialError::Invalid {
                message: "material 不能为空".into(),
                code: None,
            });
        }
        if raw_material.contains('|') {
            return Err(MachineMaterialError::Invalid {
                message: "material 名称不能包含 |".into(),
                code: None,
            });
        }
        let Some(runtime_path) = self.runtime_path.as_deref() else {
            return Err(MachineMaterialError::NotRegistered);
        };
        let settings_file = laser_runtime::settings_store::settings_path(runtime_path);
        let lock = laser_runtime::settings_store::lock(&settings_file);
        let mut root = lock.read_checked().map_err(MachineMaterialError::Storage)?;
        let canonical = self
            .effective_material_library()
            .ok()
            .map(|lib| canonical_material_name_in_library(&lib, raw_material))
            .unwrap_or_else(|| raw_material.to_owned());
        let now = unix_seconds();
        let Some((summary, key, removed, machine_materials)) = clear_machine_material_in_settings(
            &mut root,
            target,
            &canonical,
            raw_material,
            thickness_key,
            mode,
            now,
        ) else {
            return Err(MachineMaterialError::NotRegistered);
        };
        if removed {
            lock.write(&root).map_err(MachineMaterialError::Storage)?;
            self.invalidate_runtime_settings_cache();
            crate::materials::bump_material_file_write_generation();
        }
        let list = list_machines_json(&root);
        Ok(serde_json::json!({
            "machine": {
                "id": summary.id,
                "display_name": summary.display_name,
                "kind": summary.kind,
                "materials": machine_materials,
            },
            "key": key,
            "removed": removed,
            "machines": list["machines"],
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id_with_name(name: Option<&str>) -> laser_device::DeviceIdentity {
        laser_device::DeviceIdentity {
            firmware: Some("FluidNC".into()),
            version: Some("v4.1.1".into()),
            machine_name: name.map(str::to_owned),
        }
    }

    #[test]
    fn machine_name_validity_rejects_empty_and_default_names() {
        assert!(!is_valid_machine_name(None));
        assert!(!is_valid_machine_name(Some("")));
        assert!(!is_valid_machine_name(Some("   ")));
        assert!(!is_valid_machine_name(Some("Default")));
        assert!(!is_valid_machine_name(Some("FluidNC Default Machine")));
        assert!(!is_valid_machine_name(Some("Test Drive")));
        assert!(!is_valid_machine_name(Some("ESP32 test drive - No Motors")));
        assert!(is_valid_machine_name(Some("Workshop-3020")));
        assert!(is_valid_machine_name(Some("  Laser-A1  ")));
        assert!(is_valid_machine_name(Some("雕刻机一号")));
    }

    #[test]
    fn same_machine_name_merges_across_ip_and_serial_and_moves_reassigned_address() {
        let mut settings = serde_json::Map::new();
        // 1. 同一台机器用旧 IP、大小写不同机器名的新 IP、以及 USB 串口连上来，归到同一 machine_id
        let m1 = register_machine(
            &mut settings,
            "10.0.0.10:23",
            "network",
            &id_with_name(Some("Bench-Alpha")),
            100,
            &[],
        );
        let m1_new_ip = register_machine(
            &mut settings,
            "10.0.0.20:23",
            "network",
            &id_with_name(Some("  bench-alpha  ")),
            200,
            &[],
        );
        let m1_serial = register_machine(
            &mut settings,
            "COM4@115200",
            "serial",
            &id_with_name(Some("Bench-Alpha")),
            300,
            &[],
        );
        assert_eq!(m1.id, m1_new_ip.id);
        assert_eq!(m1.id, m1_serial.id);
        assert_eq!(m1_serial.kind, "serial");
        assert_eq!(
            find_machine_for_target(&settings, "10.0.0.10:23")
                .unwrap()
                .id,
            m1.id
        );
        assert_eq!(
            find_machine_for_target(&settings, "10.0.0.20:23")
                .unwrap()
                .id,
            m1.id
        );
        assert_eq!(
            find_machine_for_target(&settings, "com4@115200")
                .unwrap()
                .id,
            m1.id
        );
        assert_eq!(
            find_machine_for_target(&settings, "com4@115200")
                .unwrap()
                .kind,
            "serial"
        );

        // 2. 旧 IP 被另一台机器 B 接管：地址从 A 移到 B，A 仍保留新 IP 与串口
        let m2 = register_machine(
            &mut settings,
            "10.0.0.10:23",
            "network",
            &id_with_name(Some("Bench-Beta")),
            400,
            &[],
        );
        assert_ne!(m2.id, m1.id);
        assert_eq!(
            find_machine_for_target(&settings, "10.0.0.10:23")
                .unwrap()
                .id,
            m2.id
        );
        assert_eq!(
            find_machine_for_target(&settings, "10.0.0.20:23")
                .unwrap()
                .id,
            m1.id
        );
        let m1_addrs = settings[SETTINGS_KEY]["machines"][&m1.id]["addresses"]
            .as_array()
            .unwrap();
        assert_eq!(m1_addrs.len(), 2, "{m1_addrs:?}");
        assert!(
            !m1_addrs
                .iter()
                .any(|a| a["target"].as_str() == Some("10.0.0.10:23")),
            "被移走的地址不得残留在旧机器名下"
        );

        // 3. 把 B 的另一个地址（或 B 再次接管 A 的新 IP）并入已有机器 B
        let m2_moved = register_machine(
            &mut settings,
            "10.0.0.20:23",
            "network",
            &id_with_name(Some("Bench-Beta")),
            500,
            &[],
        );
        assert_eq!(m2_moved.id, m2.id);
        assert_eq!(
            find_machine_for_target(&settings, "10.0.0.20:23")
                .unwrap()
                .id,
            m2.id
        );
    }

    #[test]
    fn unnamed_or_default_named_machines_match_by_address() {
        let mut settings = serde_json::Map::new();
        let a = register_machine(
            &mut settings,
            "10.0.0.30:23",
            "network",
            &id_with_name(Some("FluidNC Default")),
            100,
            &[],
        );
        assert_eq!(a.display_name, "10.0.0.30:23");
        // 同地址再次连接（无 machine_name）沿用同一台
        let a_again = register_machine(
            &mut settings,
            "10.0.0.30:23",
            "network",
            &id_with_name(None),
            200,
            &[],
        );
        assert_eq!(a_again.id, a.id);
        assert_eq!(a_again.display_name, "10.0.0.30:23");

        // 另一地址的无名机器不合并，新建独立条目
        let b = register_machine(
            &mut settings,
            "10.0.0.31:23",
            "network",
            &id_with_name(Some("Test Drive")),
            300,
            &[],
        );
        assert_ne!(b.id, a.id);
        assert_eq!(b.display_name, "10.0.0.31:23");
    }

    #[test]
    fn eviction_caps_at_max_machines_and_skips_in_use_targets() {
        let mut settings = serde_json::Map::new();
        let pinned_target = "10.0.1.0:23".to_owned();
        let first = register_machine(
            &mut settings,
            &pinned_target,
            "network",
            &id_with_name(Some("Pinned-0")),
            10,
            &[],
        );
        let second = register_machine(
            &mut settings,
            "10.0.1.1:23",
            "network",
            &id_with_name(Some("Oldest-Unused-1")),
            20,
            &[],
        );
        for i in 2..=MAX_MACHINES {
            register_machine(
                &mut settings,
                &format!("10.0.1.{i}:23"),
                "network",
                &id_with_name(Some(&format!("Unit-{i}"))),
                100 + i as u64,
                std::slice::from_ref(&pinned_target),
            );
        }
        let machines = settings[SETTINGS_KEY]["machines"].as_object().unwrap();
        assert_eq!(machines.len(), MAX_MACHINES);
        assert!(
            machines.contains_key(&first.id),
            "最旧但在用的机器不得被淘汰"
        );
        assert!(
            !machines.contains_key(&second.id),
            "应淘汰最旧且不在用的机器"
        );
    }

    #[test]
    fn laser_class_roundtrips_and_survives_machine_remerge() {
        let mut settings = serde_json::Map::new();
        // 未登记地址返回 None
        assert!(
            set_machine_laser_class(
                &mut settings,
                "10.0.2.1:23",
                laser_core::test_card::LaserClass::Co2,
                100
            )
            .is_none()
        );
        assert_eq!(find_machine_laser_class(&settings, "10.0.2.1:23"), None);

        let m1 = register_machine(
            &mut settings,
            "10.0.2.1:23",
            "network",
            &id_with_name(Some("Bench-Laser")),
            100,
            &[],
        );
        let updated = set_machine_laser_class(
            &mut settings,
            "10.0.2.1:23",
            laser_core::test_card::LaserClass::DiodeHigh,
            150,
        )
        .expect("registered machine should accept laser_class");
        assert_eq!(updated.id, m1.id);
        assert_eq!(
            find_machine_laser_class(&settings, "10.0.2.1:23"),
            Some(laser_core::test_card::LaserClass::DiodeHigh)
        );

        // 同一台机器换 IP 重新握手归并后，laser_class 跟随机器保留，且 GET 列表带出该字段
        let merged = register_machine(
            &mut settings,
            "10.0.2.9:23",
            "network",
            &id_with_name(Some("Bench-Laser")),
            200,
            &[],
        );
        assert_eq!(merged.id, m1.id);
        assert_eq!(
            find_machine_laser_class(&settings, "10.0.2.9:23"),
            Some(laser_core::test_card::LaserClass::DiodeHigh)
        );
        let listed = list_machines_json(&settings);
        let first_machine = &listed["machines"][0];
        assert_eq!(first_machine["id"], m1.id);
        assert_eq!(first_machine["laser_class"], "diode_high");
    }

    #[test]
    fn same_address_swap_between_valid_name_and_placeholder_both_directions() {
        let mut settings = serde_json::Map::new();
        let named = id_with_name(Some("Bench-Alpha"));
        let placeholder_default = id_with_name(Some("Default"));
        let placeholder_test_drive = id_with_name(Some("Test Drive"));
        let unnamed = id_with_name(None);

        // 方向 1：有效机器名 -> 同固件但明确报出厂占位名（Default / Test Drive）必须判换机，且不得覆写原机器名
        let m_alpha = register_machine(&mut settings, "10.0.9.10:23", "network", &named, 100, &[]);
        let swap_to_default =
            detect_same_address_machine_swap(&settings, "10.0.9.10:23", &placeholder_default);
        assert!(
            swap_to_default.is_some(),
            "有效机器名换成明确上报 Default 的机器必须判换机"
        );
        let m_default = register_machine(
            &mut settings,
            "10.0.9.10:23",
            "network",
            &placeholder_default,
            200,
            &[],
        );
        assert_ne!(
            m_default.id, m_alpha.id,
            "换成占位名机器应建新条目，不得覆盖原机器"
        );
        assert_eq!(
            settings[SETTINGS_KEY]["machines"][&m_alpha.id]["identity"]["machine_name"].as_str(),
            Some("Bench-Alpha"),
            "原机器的 identity.machine_name 不得被覆写成 Default"
        );

        // 方向 2：占位名机器（Test Drive）-> 同固件但明确报有效机器名必须判换机
        let m_td = register_machine(
            &mut settings,
            "10.0.9.20:23",
            "network",
            &placeholder_test_drive,
            300,
            &[],
        );
        let swap_to_named = detect_same_address_machine_swap(&settings, "10.0.9.20:23", &named);
        assert!(
            swap_to_named.is_some(),
            "占位名机器换成有效机器名必须判换机"
        );
        let m_named_again =
            register_machine(&mut settings, "10.0.9.20:23", "network", &named, 400, &[]);
        assert_eq!(
            m_named_again.id, m_alpha.id,
            "有效机器名应归并回原 Bench-Alpha"
        );
        assert_ne!(m_named_again.id, m_td.id);

        // 对照：完全没上报 machine_name（None）仍不判换机并保留原有效名
        assert!(
            detect_same_address_machine_swap(&settings, "10.0.9.20:23", &unnamed).is_none(),
            "偶发未报 Machine 行不得误判换机"
        );
        let m_kept = register_machine(&mut settings, "10.0.9.20:23", "network", &unnamed, 500, &[]);
        assert_eq!(m_kept.id, m_alpha.id);
        assert_eq!(
            settings[SETTINGS_KEY]["machines"][&m_alpha.id]["identity"]["machine_name"].as_str(),
            Some("Bench-Alpha"),
            "未报 Machine 行时应保留原有效名"
        );
    }
}
