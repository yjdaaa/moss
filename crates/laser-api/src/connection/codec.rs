const SAVED_MOTION_KEYS: &[&str] = &[
    "x_max_rate_mm_per_min",
    "y_max_rate_mm_per_min",
    "x_accel_mm_s2",
    "y_accel_mm_s2",
    "junction_deviation_mm",
];

pub(crate) fn air_assist_capability_json(
    cap: laser_contracts::AirAssistCapability,
) -> serde_json::Value {
    serde_json::json!({
        "state": cap.state_str(),
        "command": cap.command().map(laser_contracts::AirAssistCommand::as_str),
    })
}

pub(crate) fn machine_limits_to_json(
    lim: &laser_device::MachineLimits,
) -> Option<serde_json::Value> {
    (*lim != laser_device::MachineLimits::default()).then(|| {
        serde_json::json!({
            "x_travel_mm": lim.x_travel_mm,
            "y_travel_mm": lim.y_travel_mm,
            "z_travel_mm": lim.z_travel_mm,
            "x_max_rate_mm_per_min": lim.x_max_rate_mm_per_min,
            "y_max_rate_mm_per_min": lim.y_max_rate_mm_per_min,
            "x_accel_mm_s2": lim.x_accel_mm_s2,
            "y_accel_mm_s2": lim.y_accel_mm_s2,
            "junction_deviation_mm": lim.junction_deviation_mm,
            "soft_limits_enabled": lim.soft_limits_enabled,
            "homing_enabled": lim.homing_enabled,
            "homing_dir_mask": lim.homing_dir_mask,
        })
    })
}

pub(crate) fn parse_air_assist_capability_json(
    value: Option<&serde_json::Value>,
) -> laser_contracts::AirAssistCapability {
    let Some(obj) = value.and_then(serde_json::Value::as_object) else {
        return laser_contracts::AirAssistCapability::Unknown;
    };
    match obj.get("state").and_then(serde_json::Value::as_str) {
        Some("present") => obj
            .get("command")
            .and_then(serde_json::Value::as_str)
            .and_then(laser_contracts::AirAssistCommand::from_code)
            .map_or(laser_contracts::AirAssistCapability::Unknown, |command| {
                laser_contracts::AirAssistCapability::Present { command }
            }),
        Some("absent") => laser_contracts::AirAssistCapability::Absent,
        _ => laser_contracts::AirAssistCapability::Unknown,
    }
}

/// n73 握手成功的连接 → 记录：`fields` 同时带两套别名（串口 `port`/`baudrate`，网络 `host`/`network_host`、
/// `telnet_port`/`network_telnet_port`），各工具按自己认的字段名取用；
/// r66 同时持久化当次握手的固件 X/Y 行程与运动参数（`machine_limits`），供省略 `work_area_*` / `machine_motion` 的 AI/语音/MCP 生成路由取用；
/// r95 同时记住当次握手读回的气泵能力三态（`air_assist`），供画板生成阶段预检。
pub fn connection_fields_for_spec(
    spec: &laser_device::ConnectionSpec,
) -> serde_json::Map<String, serde_json::Value> {
    let mut map = serde_json::Map::new();
    match spec {
        laser_device::ConnectionSpec::Serial { port, baud_rate } => {
            map.insert("connection_mode".into(), serde_json::json!("serial"));
            map.insert("port".into(), serde_json::json!(port));
            map.insert("baudrate".into(), serde_json::json!(baud_rate));
        }
        laser_device::ConnectionSpec::Tcp { host, port } => {
            map.insert("connection_mode".into(), serde_json::json!("network"));
            map.insert("host".into(), serde_json::json!(host));
            map.insert("network_host".into(), serde_json::json!(host));
            map.insert("telnet_port".into(), serde_json::json!(port));
            map.insert("network_telnet_port".into(), serde_json::json!(port));
        }
    }
    map
}

pub(super) fn verified_connection_value(
    spec: &laser_device::ConnectionSpec,
    at: u64,
    machine_limits: Option<&serde_json::Value>,
    air_assist: Option<&serde_json::Value>,
) -> serde_json::Value {
    let saved_air = air_assist_capability_json(parse_air_assist_capability_json(air_assist));
    let saved_limits = machine_limits
        .and_then(|lim| {
            let pos = |key: &str| {
                lim.get(key)
                    .and_then(serde_json::Value::as_f64)
                    .filter(|v| v.is_finite() && *v > 0.0)
            };
            let x = pos("x_travel_mm");
            let y = pos("y_travel_mm");
            let mut map = serde_json::Map::new();
            if x.is_some() || y.is_some() {
                map.insert(
                    "x_travel_mm".into(),
                    x.map_or(serde_json::Value::Null, |v| serde_json::json!(v)),
                );
                map.insert(
                    "y_travel_mm".into(),
                    y.map_or(serde_json::Value::Null, |v| serde_json::json!(v)),
                );
            }
            for key in SAVED_MOTION_KEYS {
                if let Some(val) = pos(key) {
                    map.insert((*key).into(), serde_json::json!(val));
                }
            }
            (!map.is_empty()).then_some(serde_json::Value::Object(map))
        })
        .unwrap_or(serde_json::Value::Null);
    let fields = serde_json::Value::Object(connection_fields_for_spec(spec));
    match spec {
        laser_device::ConnectionSpec::Serial { port, baud_rate } => serde_json::json!({
            "mode": "serial",
            "label": format!("串口 {port}（{baud_rate}）"),
            "verified_at": at,
            "fields": fields,
            "machine_limits": saved_limits,
            "air_assist": saved_air,
        }),
        laser_device::ConnectionSpec::Tcp { host, port } => serde_json::json!({
            "mode": "network",
            "label": format!("网络 {host}:{port}"),
            "verified_at": at,
            "fields": fields,
            "machine_limits": saved_limits,
            "air_assist": saved_air,
        }),
    }
}

/// 设置文件里读回的记录必须是上面这种形状，否则忽略。
pub(crate) fn valid_verified_connection(value: &serde_json::Value) -> bool {
    let fields = &value["fields"];
    match fields["connection_mode"].as_str() {
        Some("serial") => fields["port"]
            .as_str()
            .is_some_and(|p| !p.trim().is_empty()),
        Some("network") => fields["network_host"]
            .as_str()
            .is_some_and(|h| !h.trim().is_empty()),
        _ => false,
    }
}

/// 提取请求显式声明的连接模式（`connection_mode` / `preferred_mode`）：
/// 显式给出时只返回 `"serial"` 或 `"network"`；未给出返回 `None`。
pub(crate) fn requested_connection_mode(
    request: &serde_json::Map<String, serde_json::Value>,
) -> Option<&'static str> {
    let raw = request
        .get("connection_mode")
        .or_else(|| request.get("preferred_mode"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())?;
    if raw.eq_ignore_ascii_case("serial") {
        Some("serial")
    } else {
        Some("network")
    }
}

pub(super) fn target_key_matches_mode(key: &str, mode: Option<&str>) -> bool {
    match mode {
        None => true,
        Some("serial") => key.starts_with("serial:"),
        Some(_) => key.starts_with("network:"),
    }
}

/// 将 `MachineCapabilities` 转为结构化 JSON（供 `/api/connection/check` 返回）。
pub(super) fn machine_capabilities_json(
    caps: &laser_device::MachineCapabilities,
) -> serde_json::Value {
    serde_json::json!({
        "effective_travel_mm": {
            "x": caps.x_travel.mm,
            "x_source": caps.x_travel.source.as_str(),
            "x_source_label": caps.x_travel.source.label_zh(),
            "y": caps.y_travel.mm,
            "y_source": caps.y_travel.source.as_str(),
            "y_source_label": caps.y_travel.source.label_zh(),
        },
        "firmware_travel_mm": {
            "x": caps.firmware_x_travel_mm,
            "y": caps.firmware_y_travel_mm,
        },
        "homing_enabled": caps.homing_enabled,
        "homing_label": caps.homing_label(),
        "soft_limits_enabled": caps.soft_limits_enabled,
        "soft_limits_label": caps.soft_limits_label(),
        "spindle_max_s": caps.spindle_max_s,
        "spindle_max_s_label": caps.spindle_max_s_label(),
        "laser_mode_enabled": caps.laser_mode_enabled,
        "laser_mode_label": caps.laser_mode_label(),
        "firmware_type": caps.firmware_type_label(),
        "air_assist": air_assist_capability_json(caps.air_assist),
        "air_assist_label": caps.air_assist_label(),
        "summary": caps.summary_zh(),
    })
}
