//! 按连接目标保存的“跟机器走”后端档案与全局走边框形状（2026-11-28，技术书 r78）。
//!
//! - `laser_machine_profiles`：按 `target_key`（与前端 `connectionTargetKey` 同格式：`serial:<port>:<baud>` /
//!   `network:<host>:<port>`）分桶持久化到运行目录 `settings.json`，最多保留 16 个目标（按 `updated_at` 淘汰最旧）。
//!   存放用户手填且“跟机器走”的配置：手填行程（`manual_travel`）、手填运动参数（`manual_motion`）、
//!   双向扫描偏移校准（`scan_offset_mm` / `scan_offset_table`）。
//! - `laser_framing_shape`：全局走边框形状（`"box"` 默认 / `"hull"` 沿图形外轮廓），工作台、画板、
//!   AI 预览窗与语音 / MCP 按预览走边框共用同一份设置。
//! - **安全不变量（r65 / r68 / r78）**：手填行程只决定界面与 AI 生成/问答默认取值；发送前仍按当场从固件
//!   读回的行程执行 `check_job_fits_machine` 复核，手填值绝不绕过发送前固件检查。

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

pub(crate) const MACHINE_PROFILES_KEY: &str = "laser_machine_profiles";
pub(crate) const FRAMING_SHAPE_KEY: &str = "laser_framing_shape";
pub(crate) const MAX_MACHINE_PROFILES: usize = 16;
const MAX_CLEARED_TARGETS: usize = 64;

const MAX_XY_TRAVEL_MM: f64 = 2000.0;
const MAX_Z_TRAVEL_MM: f64 = 500.0;
const MAX_ACCEL_MM_S2: f64 = 100_000.0;
const MAX_RATE_MM_PER_MIN: f64 = 1_000_000.0;
const MAX_JUNCTION_DEVIATION_MM: f64 = 10.0;
const MAX_SCAN_OFFSET_MM: f64 = 2.0;

fn normalize_network_host(host: &str) -> String {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase()
}

fn format_network_target_host(host: &str) -> String {
    let bare = normalize_network_host(host);
    if bare.is_empty() {
        return bare;
    }
    if bare.contains(':') {
        format!("[{bare}]")
    } else {
        bare
    }
}

/// 连接规范 → 与前端 `connectionTargetKey` 一致的目标键：
/// - 串口：`serial:<port>:<baud>`（Windows `\\.\comN` / `comN` 规范为 `COMN`，macOS / Linux 路径保留大小写）
/// - 网络：`network:<host>:<port>`（主机名小写；IPv6 保留单层方括号 `network:[<ipv6>]:<port>`，与 RFC 3986 及 `laser_device::parse_tcp_host_port` 对齐）
pub(crate) fn connection_target_key(spec: &laser_device::ConnectionSpec) -> String {
    match spec {
        laser_device::ConnectionSpec::Serial { port, baud_rate } => {
            format!(
                "serial:{}:{baud_rate}",
                laser_device::normalize_serial_port(port)
            )
        }
        laser_device::ConnectionSpec::Tcp { host, port } => {
            format!("network:{}:{port}", format_network_target_host(host))
        }
    }
}

/// 校验并规范化客户端提交的 `target_key`（只接受 `serial:<port>:<baud>` 或 `network:<host>:<port>`）。
pub(crate) fn validate_target_key(raw: &str) -> Result<String, String> {
    let key = raw.trim();
    if key.is_empty() || key.len() > 256 || key.chars().any(char::is_control) {
        return Err("target_key 不能为空且不能包含控制字符".into());
    }
    if let Some(rest) = key.strip_prefix("serial:") {
        let Some((port, baud)) = rest.rsplit_once(':') else {
            return Err("serial target_key 格式须为 serial:<port>:<baud>".into());
        };
        let norm_port = laser_device::normalize_serial_port(port);
        let Some(parsed_baud) = baud.parse::<u32>().ok().filter(|&b| b > 0) else {
            return Err("serial target_key 格式须为 serial:<port>:<baud>".into());
        };
        if norm_port.is_empty() {
            return Err("serial target_key 格式须为 serial:<port>:<baud>".into());
        }
        return Ok(format!("serial:{norm_port}:{parsed_baud}"));
    }
    if let Some(rest) = key.strip_prefix("network:") {
        let rest = rest.trim();
        if rest.starts_with('[') {
            let Some(close_idx) = rest.rfind(']') else {
                return Err("network target_key 格式须为 network:<host>:<port>".into());
            };
            let inner = &rest[1..close_idx];
            let after = &rest[close_idx + 1..];
            let Some(port) = after.strip_prefix(':') else {
                return Err("network target_key 格式须为 network:<host>:<port>".into());
            };
            let Some(parsed_port) = port.parse::<u16>().ok().filter(|&p| p > 0) else {
                return Err("network target_key 格式须为 network:<host>:<port>".into());
            };
            let norm_host = normalize_network_host(inner);
            if norm_host.is_empty()
                || norm_host.contains('[')
                || norm_host.contains(']')
                || norm_host.chars().any(char::is_whitespace)
            {
                return Err("network target_key 格式须为 network:<host>:<port>".into());
            }
            return Ok(format!(
                "network:{}:{parsed_port}",
                format_network_target_host(&norm_host)
            ));
        }
        let Some((host, port)) = rest.rsplit_once(':') else {
            return Err("network target_key 格式须为 network:<host>:<port>".into());
        };
        let norm_host = normalize_network_host(host);
        let Some(parsed_port) = port.parse::<u16>().ok().filter(|&p| p > 0) else {
            return Err("network target_key 格式须为 network:<host>:<port>".into());
        };
        if norm_host.is_empty() || norm_host.chars().any(char::is_whitespace) {
            return Err("network target_key 格式须为 network:<host>:<port>".into());
        }
        if norm_host.contains(':') {
            // 兼容旧 settings.json 遗留的去括号 IPv6+端口键（如 `network:fe80::1:23`），
            // 同时拒绝无端口 IPv6（如 `network:fe80::1`）把末段误拆为端口。
            let ipv6_candidate = norm_host.split('%').next().unwrap_or(&norm_host);
            if ipv6_candidate.parse::<std::net::Ipv6Addr>().is_err() {
                return Err("network target_key 格式须为 network:<host>:<port>".into());
            }
        }
        return Ok(format!(
            "network:{}:{parsed_port}",
            format_network_target_host(&norm_host)
        ));
    }
    Err("target_key 必须以 serial: 或 network: 开头".into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum FramingShape {
    #[default]
    Box,
    Hull,
}

impl FramingShape {
    pub(crate) fn parse(value: &str) -> Result<Self, String> {
        match value.trim() {
            "box" => Ok(Self::Box),
            "hull" => Ok(Self::Hull),
            other => Err(format!(
                "laser_framing_shape 只能是 box / hull，收到 {other}"
            )),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Box => "box",
            Self::Hull => "hull",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ManualTravel {
    pub(crate) x_travel_mm: Option<f64>,
    pub(crate) y_travel_mm: Option<f64>,
    pub(crate) z_travel_mm: Option<f64>,
}

impl ManualTravel {
    pub(crate) fn is_empty(&self) -> bool {
        self.x_travel_mm.is_none() && self.y_travel_mm.is_none() && self.z_travel_mm.is_none()
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut map = Map::new();
        if let Some(v) = self.x_travel_mm {
            map.insert("x_travel_mm".into(), json!(v));
        }
        if let Some(v) = self.y_travel_mm {
            map.insert("y_travel_mm".into(), json!(v));
        }
        if let Some(v) = self.z_travel_mm {
            map.insert("z_travel_mm".into(), json!(v));
        }
        Value::Object(map)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ManualMotion {
    pub(crate) x_accel_mm_s2: Option<f64>,
    pub(crate) y_accel_mm_s2: Option<f64>,
    pub(crate) x_max_rate_mm_per_min: Option<f64>,
    pub(crate) y_max_rate_mm_per_min: Option<f64>,
    pub(crate) junction_deviation_mm: Option<f64>,
}

impl ManualMotion {
    pub(crate) fn is_empty(&self) -> bool {
        self.x_accel_mm_s2.is_none()
            && self.y_accel_mm_s2.is_none()
            && self.x_max_rate_mm_per_min.is_none()
            && self.y_max_rate_mm_per_min.is_none()
            && self.junction_deviation_mm.is_none()
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut map = Map::new();
        if let Some(v) = self.x_accel_mm_s2 {
            map.insert("x_accel_mm_s2".into(), json!(v));
        }
        if let Some(v) = self.y_accel_mm_s2 {
            map.insert("y_accel_mm_s2".into(), json!(v));
        }
        if let Some(v) = self.x_max_rate_mm_per_min {
            map.insert("x_max_rate_mm_per_min".into(), json!(v));
        }
        if let Some(v) = self.y_max_rate_mm_per_min {
            map.insert("y_max_rate_mm_per_min".into(), json!(v));
        }
        if let Some(v) = self.junction_deviation_mm {
            map.insert("junction_deviation_mm".into(), json!(v));
        }
        Value::Object(map)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct MachineProfile {
    pub(crate) manual_travel: ManualTravel,
    pub(crate) manual_motion: ManualMotion,
    pub(crate) scan_offset_mm: Option<f64>,
    pub(crate) scan_offset_table: Vec<[f64; 2]>,
    pub(crate) updated_at: u64,
}

impl MachineProfile {
    pub(crate) fn is_empty(&self) -> bool {
        self.manual_travel.is_empty()
            && self.manual_motion.is_empty()
            && self.scan_offset_mm.is_none()
            && self.scan_offset_table.is_empty()
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut map = Map::new();
        if !self.manual_travel.is_empty() {
            map.insert("manual_travel".into(), self.manual_travel.to_json());
        }
        if !self.manual_motion.is_empty() {
            map.insert("manual_motion".into(), self.manual_motion.to_json());
        }
        if let Some(offset) = self.scan_offset_mm {
            map.insert("scan_offset_mm".into(), json!(offset));
        }
        if !self.scan_offset_table.is_empty() {
            map.insert("scan_offset_table".into(), json!(self.scan_offset_table));
        }
        map.insert("updated_at".into(), json!(self.updated_at));
        Value::Object(map)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct MachineProfileStore {
    pub(crate) targets: BTreeMap<String, MachineProfile>,
    /// r81 已显式清空过的目标键（持久化到 settings.json，不对外暴露），防止其他可写客户端旧本地存储通过迁移复活已清空配置。
    pub(crate) cleared_targets: Vec<String>,
}

fn parse_pos_limit(value: &Value, field: &str, max: f64) -> Result<Option<f64>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let num = value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<f64>().ok()));
    match num {
        Some(v) if v.is_finite() && v > 0.0 && v <= max => Ok(Some(v)),
        _ => Err(format!("{field} 必须是 (0, {max}] 之间的有限数字")),
    }
}

fn parse_scan_offset_field(value: &Value) -> Result<Option<f64>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let num = value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<f64>().ok()));
    match num {
        Some(v) if v.is_finite() && v.abs() <= MAX_SCAN_OFFSET_MM => {
            if v.abs() <= 1e-9 {
                Ok(None)
            } else {
                Ok(Some(v))
            }
        }
        _ => Err(format!(
            "scan_offset_mm 须在 -{MAX_SCAN_OFFSET_MM} ~ {MAX_SCAN_OFFSET_MM} mm"
        )),
    }
}

fn apply_travel_patch(travel: &mut ManualTravel, value: &Value) -> Result<(), String> {
    if value.is_null() {
        *travel = ManualTravel::default();
        return Ok(());
    }
    let Some(map) = value.as_object() else {
        return Err("manual_travel 必须是对象或 null".into());
    };
    if let Some(v) = map.get("x_travel_mm").or_else(|| map.get("x")) {
        travel.x_travel_mm = parse_pos_limit(v, "manual_travel.x_travel_mm", MAX_XY_TRAVEL_MM)?;
    }
    if let Some(v) = map.get("y_travel_mm").or_else(|| map.get("y")) {
        travel.y_travel_mm = parse_pos_limit(v, "manual_travel.y_travel_mm", MAX_XY_TRAVEL_MM)?;
    }
    if let Some(v) = map.get("z_travel_mm").or_else(|| map.get("z")) {
        travel.z_travel_mm = parse_pos_limit(v, "manual_travel.z_travel_mm", MAX_Z_TRAVEL_MM)?;
    }
    Ok(())
}

fn apply_motion_patch(motion: &mut ManualMotion, value: &Value) -> Result<(), String> {
    if value.is_null() {
        *motion = ManualMotion::default();
        return Ok(());
    }
    let Some(map) = value.as_object() else {
        return Err("manual_motion 必须是对象或 null".into());
    };
    if let Some(v) = map.get("acceleration_mm_s2") {
        let accel = parse_pos_limit(v, "manual_motion.acceleration_mm_s2", MAX_ACCEL_MM_S2)?;
        motion.x_accel_mm_s2 = accel;
        motion.y_accel_mm_s2 = accel;
    }
    if let Some(v) = map.get("x_accel_mm_s2") {
        motion.x_accel_mm_s2 = parse_pos_limit(v, "manual_motion.x_accel_mm_s2", MAX_ACCEL_MM_S2)?;
    }
    if let Some(v) = map.get("y_accel_mm_s2") {
        motion.y_accel_mm_s2 = parse_pos_limit(v, "manual_motion.y_accel_mm_s2", MAX_ACCEL_MM_S2)?;
    }
    if let Some(v) = map.get("x_max_rate_mm_per_min") {
        motion.x_max_rate_mm_per_min = parse_pos_limit(
            v,
            "manual_motion.x_max_rate_mm_per_min",
            MAX_RATE_MM_PER_MIN,
        )?;
    }
    if let Some(v) = map.get("y_max_rate_mm_per_min") {
        motion.y_max_rate_mm_per_min = parse_pos_limit(
            v,
            "manual_motion.y_max_rate_mm_per_min",
            MAX_RATE_MM_PER_MIN,
        )?;
    }
    if let Some(v) = map.get("junction_deviation_mm") {
        motion.junction_deviation_mm = parse_pos_limit(
            v,
            "manual_motion.junction_deviation_mm",
            MAX_JUNCTION_DEVIATION_MM,
        )?;
    }
    Ok(())
}

fn next_updated_at(targets: &BTreeMap<String, MachineProfile>) -> u64 {
    let mut ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(1);
    for entry in targets.values() {
        if entry.updated_at >= ts {
            ts = entry.updated_at.saturating_add(1);
        }
    }
    ts
}

fn prune_targets(targets: &mut BTreeMap<String, MachineProfile>) {
    while targets.len() > MAX_MACHINE_PROFILES {
        let Some(oldest_key) = targets
            .iter()
            .min_by(|(ka, va), (kb, vb)| va.updated_at.cmp(&vb.updated_at).then_with(|| ka.cmp(kb)))
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        targets.remove(&oldest_key);
    }
}

/// 宽松解析单个目标档案（用于从 `settings.json` 加载或旧浏览器本地数据一次性迁移）。
fn parse_profile_lenient(raw: &Value) -> Option<MachineProfile> {
    let map = raw.as_object()?;
    let mut profile = MachineProfile {
        updated_at: map.get("updated_at").and_then(Value::as_u64).unwrap_or(0),
        ..Default::default()
    };
    if let Some(travel_val) = map.get("manual_travel").and_then(Value::as_object) {
        if let Some(v) = travel_val
            .get("x_travel_mm")
            .or_else(|| travel_val.get("x"))
            && let Ok(parsed) = parse_pos_limit(v, "x_travel_mm", MAX_XY_TRAVEL_MM)
        {
            profile.manual_travel.x_travel_mm = parsed;
        }
        if let Some(v) = travel_val
            .get("y_travel_mm")
            .or_else(|| travel_val.get("y"))
            && let Ok(parsed) = parse_pos_limit(v, "y_travel_mm", MAX_XY_TRAVEL_MM)
        {
            profile.manual_travel.y_travel_mm = parsed;
        }
        if let Some(v) = travel_val
            .get("z_travel_mm")
            .or_else(|| travel_val.get("z"))
            && let Ok(parsed) = parse_pos_limit(v, "z_travel_mm", MAX_Z_TRAVEL_MM)
        {
            profile.manual_travel.z_travel_mm = parsed;
        }
    }
    if let Some(motion_val) = map.get("manual_motion").and_then(Value::as_object) {
        if let Some(v) = motion_val.get("acceleration_mm_s2")
            && let Ok(Some(accel)) = parse_pos_limit(v, "acceleration_mm_s2", MAX_ACCEL_MM_S2)
        {
            profile.manual_motion.x_accel_mm_s2 = Some(accel);
            profile.manual_motion.y_accel_mm_s2 = Some(accel);
        }
        if let Some(v) = motion_val.get("x_accel_mm_s2")
            && let Ok(parsed) = parse_pos_limit(v, "x_accel_mm_s2", MAX_ACCEL_MM_S2)
        {
            profile.manual_motion.x_accel_mm_s2 = parsed;
        }
        if let Some(v) = motion_val.get("y_accel_mm_s2")
            && let Ok(parsed) = parse_pos_limit(v, "y_accel_mm_s2", MAX_ACCEL_MM_S2)
        {
            profile.manual_motion.y_accel_mm_s2 = parsed;
        }
        if let Some(v) = motion_val.get("x_max_rate_mm_per_min")
            && let Ok(parsed) = parse_pos_limit(v, "x_max_rate_mm_per_min", MAX_RATE_MM_PER_MIN)
        {
            profile.manual_motion.x_max_rate_mm_per_min = parsed;
        }
        if let Some(v) = motion_val.get("y_max_rate_mm_per_min")
            && let Ok(parsed) = parse_pos_limit(v, "y_max_rate_mm_per_min", MAX_RATE_MM_PER_MIN)
        {
            profile.manual_motion.y_max_rate_mm_per_min = parsed;
        }
        if let Some(v) = motion_val.get("junction_deviation_mm")
            && let Ok(parsed) =
                parse_pos_limit(v, "junction_deviation_mm", MAX_JUNCTION_DEVIATION_MM)
        {
            profile.manual_motion.junction_deviation_mm = parsed;
        }
    }
    if let Some(v) = map.get("scan_offset_mm")
        && let Ok(parsed) = parse_scan_offset_field(v)
    {
        profile.scan_offset_mm = parsed;
    }
    if let Some(v) = map.get("scan_offset_table")
        && let Ok(Some(rows)) = crate::generation::parse_scan_offset_table(Some(v))
    {
        profile.scan_offset_table = rows.into_iter().map(|(s, o)| [s, o]).collect();
    }
    (!profile.is_empty()).then_some(profile)
}

/// 合并等价键下的两份档案：按字段覆盖（`newer` 同字段优先，仅 `older` 有的字段保留），`updated_at` 取较大值。
fn merge_profiles(older: MachineProfile, newer: MachineProfile) -> MachineProfile {
    MachineProfile {
        manual_travel: ManualTravel {
            x_travel_mm: newer
                .manual_travel
                .x_travel_mm
                .or(older.manual_travel.x_travel_mm),
            y_travel_mm: newer
                .manual_travel
                .y_travel_mm
                .or(older.manual_travel.y_travel_mm),
            z_travel_mm: newer
                .manual_travel
                .z_travel_mm
                .or(older.manual_travel.z_travel_mm),
        },
        manual_motion: ManualMotion {
            x_accel_mm_s2: newer
                .manual_motion
                .x_accel_mm_s2
                .or(older.manual_motion.x_accel_mm_s2),
            y_accel_mm_s2: newer
                .manual_motion
                .y_accel_mm_s2
                .or(older.manual_motion.y_accel_mm_s2),
            x_max_rate_mm_per_min: newer
                .manual_motion
                .x_max_rate_mm_per_min
                .or(older.manual_motion.x_max_rate_mm_per_min),
            y_max_rate_mm_per_min: newer
                .manual_motion
                .y_max_rate_mm_per_min
                .or(older.manual_motion.y_max_rate_mm_per_min),
            junction_deviation_mm: newer
                .manual_motion
                .junction_deviation_mm
                .or(older.manual_motion.junction_deviation_mm),
        },
        scan_offset_mm: newer.scan_offset_mm.or(older.scan_offset_mm),
        scan_offset_table: if !newer.scan_offset_table.is_empty() {
            newer.scan_offset_table
        } else {
            older.scan_offset_table
        },
        updated_at: newer.updated_at.max(older.updated_at),
    }
}

/// 将任意含未规范化等价键的 `targets` JSON 对象折合为规范键映射：
/// 按 `(updated_at 升序, 是否已规范键, 原始键字典序)` 顺序逐条折合，确保较新者（同时间戳时规范键优先）在同字段胜出且结果与遍历顺序无关。
fn collect_merged_targets(targets_obj: &Map<String, Value>) -> BTreeMap<String, MachineProfile> {
    let mut parsed: Vec<(u64, bool, String, String, MachineProfile)> = Vec::new();
    for (raw_key, raw_entry) in targets_obj {
        let Ok(canonical_key) = validate_target_key(raw_key) else {
            continue;
        };
        let Some(profile) = parse_profile_lenient(raw_entry) else {
            continue;
        };
        let is_canonical = raw_key.trim() == canonical_key;
        parsed.push((
            profile.updated_at,
            is_canonical,
            raw_key.clone(),
            canonical_key,
            profile,
        ));
    }
    parsed.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    let mut merged = BTreeMap::new();
    for (_, _, _, key, profile) in parsed {
        match merged.remove(&key) {
            Some(existing) => {
                merged.insert(key, merge_profiles(existing, profile));
            }
            None => {
                merged.insert(key, profile);
            }
        }
    }
    merged
}

impl MachineProfileStore {
    fn mark_cleared(&mut self, key: &str) {
        self.cleared_targets.retain(|k| k != key);
        self.cleared_targets.push(key.to_owned());
        if self.cleared_targets.len() > MAX_CLEARED_TARGETS {
            let excess = self.cleared_targets.len() - MAX_CLEARED_TARGETS;
            self.cleared_targets.drain(0..excess);
        }
    }

    fn unmark_cleared(&mut self, key: &str) {
        self.cleared_targets.retain(|k| k != key);
    }

    /// 从 `settings.json` 的 `laser_machine_profiles` 加载（旧文件无该键或损坏项时静默跳过；等价键按较新者优先逐字段合并）。
    pub(crate) fn from_settings_value(value: Option<&Value>) -> Self {
        let Some(root) = value.and_then(Value::as_object) else {
            return Self::default();
        };
        let mut targets = root
            .get("targets")
            .and_then(Value::as_object)
            .map(collect_merged_targets)
            .unwrap_or_default();
        prune_targets(&mut targets);
        let mut cleared_targets = Vec::new();
        if let Some(cleared_arr) = root.get("cleared_targets").and_then(Value::as_array) {
            for raw in cleared_arr {
                let Some(raw_key) = raw.as_str() else {
                    continue;
                };
                let Ok(key) = validate_target_key(raw_key) else {
                    continue;
                };
                if targets.contains_key(&key) {
                    continue;
                }
                cleared_targets.retain(|k| k != &key);
                cleared_targets.push(key);
            }
            if cleared_targets.len() > MAX_CLEARED_TARGETS {
                let excess = cleared_targets.len() - MAX_CLEARED_TARGETS;
                cleared_targets.drain(0..excess);
            }
        }
        Self {
            targets,
            cleared_targets,
        }
    }

    /// 对外 API 展示的机器档案 JSON（仅暴露当前有效 `targets`，不含内部清空墓碑列表）。
    pub(crate) fn to_json(&self) -> Value {
        let mut targets = Map::new();
        for (key, profile) in &self.targets {
            if !profile.is_empty() {
                targets.insert(key.clone(), profile.to_json());
            }
        }
        json!({ "targets": targets })
    }

    /// 持久化到 `settings.json` 的完整机器档案 JSON（包含已清空目标记录，重启后仍阻止旧本地迁移回写）。
    pub(crate) fn to_storage_json(&self) -> Value {
        let mut root = self.to_json();
        if !self.cleared_targets.is_empty()
            && let Some(map) = root.as_object_mut()
        {
            map.insert("cleared_targets".into(), json!(self.cleared_targets));
        }
        root
    }

    pub(crate) fn get(&self, target_key: &str) -> Option<&MachineProfile> {
        validate_target_key(target_key)
            .ok()
            .and_then(|canonical| self.targets.get(&canonical))
            .or_else(|| self.targets.get(target_key))
            .or_else(|| {
                self.targets
                    .iter()
                    .find(|(k, _)| laser_device::targets_match_canonical(k, target_key))
                    .map(|(_, v)| v)
            })
    }

    /// 清空指定连接目标的手填档案（含规范等价键）并记录清空墓碑，防止旧客户端迁移复活；返回是否清掉了既有档案。
    pub(crate) fn clear_target(&mut self, raw_key: &str) -> bool {
        let Ok(key) = validate_target_key(raw_key) else {
            return false;
        };
        let mut removed = self.targets.remove(&key).is_some();
        let equiv_keys: Vec<String> = self
            .targets
            .keys()
            .filter(|k| laser_device::targets_match_canonical(k, &key))
            .cloned()
            .collect();
        for old_key in equiv_keys {
            if self.targets.remove(&old_key).is_some() {
                removed = true;
            }
        }
        self.mark_cleared(&key);
        removed
    }

    /// 严格校验并增量更新单个目标的档案；某目标所有字段都清空时自动删除该目标条目并记录已清空。
    pub(crate) fn apply_patch(&mut self, patch: &Map<String, Value>) -> Result<(), String> {
        let Some(raw_key) = patch.get("target_key").and_then(Value::as_str) else {
            return Err("machine_profile_patch 缺少 target_key".into());
        };
        let key = validate_target_key(raw_key)?;
        if patch.get("clear").and_then(Value::as_bool) == Some(true) {
            self.targets.remove(&key);
            self.mark_cleared(&key);
            return Ok(());
        }
        let mut entry = self.targets.get(&key).cloned().unwrap_or_default();
        if let Some(v) = patch.get("manual_travel") {
            apply_travel_patch(&mut entry.manual_travel, v)?;
        }
        if let Some(v) = patch.get("manual_motion") {
            apply_motion_patch(&mut entry.manual_motion, v)?;
        }
        if let Some(v) = patch.get("scan_offset_mm") {
            entry.scan_offset_mm = parse_scan_offset_field(v)?;
        }
        if let Some(v) = patch.get("scan_offset_table") {
            let rows = crate::generation::parse_scan_offset_table(Some(v))?;
            entry.scan_offset_table = rows
                .unwrap_or_default()
                .into_iter()
                .map(|(s, o)| [s, o])
                .collect();
        }
        if entry.is_empty() {
            self.targets.remove(&key);
            self.mark_cleared(&key);
        } else {
            self.unmark_cleared(&key);
            entry.updated_at = next_updated_at(&self.targets);
            self.targets.insert(key, entry);
            prune_targets(&mut self.targets);
        }
        Ok(())
    }

    /// 一次性迁移前端历史手填值（r81 修正）：
    /// 仅在后端从未建立过（且未清空过）该目标档案时迁入；后端已有该目标或曾清空过时一律跳过，
    /// 避免另一可写客户端的旧 `localStorage` 把已清空的子字段或整机档案复活。
    pub(crate) fn merge_migration(&mut self, migrate: &Map<String, Value>) -> Result<bool, String> {
        let Some(targets_val) = migrate.get("targets") else {
            return Ok(false);
        };
        let Some(targets_obj) = targets_val.as_object() else {
            return Err("machine_profiles_migrate.targets 必须是对象".into());
        };
        let mut incoming: Vec<(String, MachineProfile)> =
            collect_merged_targets(targets_obj).into_iter().collect();
        // 新近更新的旧目标优先迁入（满 16 个时不淘汰后端已有目标）
        incoming.sort_by(|a, b| {
            b.1.updated_at
                .cmp(&a.1.updated_at)
                .then_with(|| a.0.cmp(&b.0))
        });

        let mut changed = false;
        for (key, mut src) in incoming {
            if self.targets.contains_key(&key) || self.cleared_targets.iter().any(|k| k == &key) {
                continue;
            }
            if self.targets.len() < MAX_MACHINE_PROFILES {
                if src.updated_at == 0 {
                    src.updated_at = next_updated_at(&self.targets);
                }
                self.targets.insert(key, src);
                changed = true;
            }
        }
        Ok(changed)
    }
}

impl crate::ApiService {
    pub(crate) fn machine_profiles_json(&self) -> Value {
        self.machine_profiles
            .read()
            .map(|store| store.to_json())
            .unwrap_or_else(|_| json!({ "targets": {} }))
    }

    pub(crate) fn machine_profile_for_key(&self, target_key: &str) -> Option<MachineProfile> {
        self.machine_profiles
            .read()
            .ok()
            .and_then(|store| store.get(target_key).cloned())
    }

    pub(crate) fn framing_shape(&self) -> FramingShape {
        self.framing_shape
            .read()
            .ok()
            .and_then(|slot| *slot)
            .unwrap_or(FramingShape::Box)
    }

    pub(crate) fn framing_shape_configured(&self) -> bool {
        self.framing_shape
            .read()
            .ok()
            .is_some_and(|slot| slot.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_key_normalization_matches_transport_and_merges_legacy_equivalent_keys() {
        // Windows 风格 comN / \\.\comN 统一大写并剥前缀；macOS/Linux 路径保留大小写；网络主机小写并剥 IPv6 方括号
        assert_eq!(
            validate_target_key(r"serial:\\.\com10:115200").unwrap(),
            "serial:COM10:115200"
        );
        assert_eq!(
            validate_target_key("serial:com3:115200").unwrap(),
            "serial:COM3:115200"
        );
        assert_eq!(
            validate_target_key("serial:/dev/cu.usbserial-AbC:115200").unwrap(),
            "serial:/dev/cu.usbserial-AbC:115200"
        );
        assert_eq!(
            validate_target_key("network:[FE80::1]:23").unwrap(),
            "network:[fe80::1]:23"
        );
        assert_eq!(
            validate_target_key("network:FluidNC.LOCAL:23").unwrap(),
            "network:fluidnc.local:23"
        );

        assert_eq!(
            connection_target_key(&laser_device::ConnectionSpec::Serial {
                port: r"\\.\com5".into(),
                baud_rate: 115200,
            }),
            "serial:COM5:115200"
        );
        assert_eq!(
            connection_target_key(&laser_device::ConnectionSpec::Tcp {
                host: "[FE80::1]".into(),
                port: 23,
            }),
            "network:[fe80::1]:23"
        );

        // apply_patch 用等价但未规范化键写入时合并到同一个规范键，不裂变出多条档案
        let mut store = MachineProfileStore::default();
        store
            .apply_patch(
                json!({
                    "target_key": r"serial:\\.\com5:115200",
                    "manual_travel": { "x_travel_mm": 300, "y_travel_mm": 200 }
                })
                .as_object()
                .unwrap(),
            )
            .unwrap();
        store
            .apply_patch(
                json!({
                    "target_key": "serial:com5:115200",
                    "scan_offset_mm": 0.12
                })
                .as_object()
                .unwrap(),
            )
            .unwrap();
        assert_eq!(store.targets.len(), 1, "等价键不得裂变出两条档案");
        let prof = store.targets.get("serial:COM5:115200").unwrap();
        assert_eq!(prof.manual_travel.x_travel_mm, Some(300.0));
        assert_eq!(prof.manual_travel.y_travel_mm, Some(200.0));
        assert_eq!(prof.scan_offset_mm, Some(0.12));

        // 加载旧 settings.json 时等价键按字段合并：同字段较新者胜出，仅旧键有的字段保留
        let legacy = json!({
            "targets": {
                "serial:com5:115200": {
                    "manual_travel": { "x_travel_mm": 220, "y_travel_mm": 180 },
                    "scan_offset_mm": 0.08,
                    "updated_at": 100
                },
                r"serial:\\.\COM5:115200": {
                    "manual_travel": { "x_travel_mm": 320 },
                    "manual_motion": { "x_accel_mm_s2": 1500, "y_accel_mm_s2": 1500 },
                    "updated_at": 200
                },
                "network:[FE80::1]:23": {
                    "scan_offset_mm": 0.05,
                    "updated_at": 150
                },
                "network:fe80::1:23": {
                    "manual_travel": { "x_travel_mm": 400 },
                    "updated_at": 50
                }
            }
        });
        let loaded = MachineProfileStore::from_settings_value(Some(&legacy));
        assert_eq!(
            loaded.targets.len(),
            2,
            "旧 settings 的等价键加载时必须合并"
        );
        let com5 = loaded.targets.get("serial:COM5:115200").unwrap();
        assert_eq!(
            com5.manual_travel.x_travel_mm,
            Some(320.0),
            "同字段以 updated_at 较新者为准"
        );
        assert_eq!(
            com5.manual_travel.y_travel_mm,
            Some(180.0),
            "仅旧键有的字段应保留"
        );
        assert_eq!(com5.manual_motion.x_accel_mm_s2, Some(1500.0));
        assert_eq!(com5.scan_offset_mm, Some(0.08));
        assert_eq!(com5.updated_at, 200);

        let ipv6 = loaded.targets.get("network:[fe80::1]:23").unwrap();
        assert_eq!(ipv6.scan_offset_mm, Some(0.05));
        assert_eq!(ipv6.manual_travel.x_travel_mm, Some(400.0));
        assert_eq!(ipv6.updated_at, 150);
    }

    #[test]
    fn ipv6_target_key_keeps_single_brackets_and_matches_laser_device() {
        let spec_bracketed = laser_device::ConnectionSpec::Tcp {
            host: "[FE80::1]".into(),
            port: 23,
        };
        let spec_bare = laser_device::ConnectionSpec::Tcp {
            host: "FE80::1".into(),
            port: 23,
        };
        let key_bracketed = connection_target_key(&spec_bracketed);
        let key_bare = connection_target_key(&spec_bare);
        assert_eq!(key_bracketed, "network:[fe80::1]:23");
        assert_eq!(key_bare, "network:[fe80::1]:23");
        assert_eq!(
            validate_target_key("network:[FE80::1]:23").unwrap(),
            "network:[fe80::1]:23"
        );
        assert_eq!(
            validate_target_key("network:[[FE80::1]]:23").unwrap(),
            "network:[fe80::1]:23"
        );
        assert!(
            validate_target_key("network:fe80::1").is_err(),
            "无端口无括号的 IPv6 不能把末段拆成端口"
        );
        assert!(
            laser_device::targets_match_canonical(&key_bracketed, &spec_bracketed.describe()),
            "目标键必须与 laser_device::canonicalize_target_key 对齐"
        );
    }
}
