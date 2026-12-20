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
fn machine_capabilities_json(caps: &laser_device::MachineCapabilities) -> serde_json::Value {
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

pub(super) struct ProbeResultFacts<'a> {
    pub(super) preferred_mode: &'a str,
    pub(super) selected_mode: Option<&'a str>,
    pub(super) attempts: Vec<serde_json::Value>,
    pub(super) serial_connected: bool,
    pub(super) network_connected: bool,
    pub(super) probed_live: bool,
    pub(super) deferred_handshake: bool,
    pub(super) manual_x_mm: Option<f64>,
    pub(super) manual_y_mm: Option<f64>,
    /// 最近一次握手记住的固件 X/Y 行程（调用方在 `probed_live == true` 时已传 `(None, None)`）。
    pub(super) remembered_firmware_travel: (Option<f64>, Option<f64>),
    pub(super) remembered_air_assist: laser_contracts::AirAssistCapability,
    pub(super) firmware_settings: &'a [String],
    pub(super) machine_limits: Option<&'a laser_device::MachineLimits>,
    pub(super) machine_features: Option<&'a laser_device::MachineFeatures>,
    pub(super) device_identity: Option<&'a laser_device::DeviceIdentity>,
    pub(super) timeout_seconds: f64,
    pub(super) summary: &'a str,
    pub(super) live_status: serde_json::Value,
    pub(super) error_code: Option<&'a str>,
}

pub(super) fn build_probe_result_json(facts: ProbeResultFacts<'_>) -> serde_json::Value {
    let connected = facts.serial_connected || facts.network_connected;
    let soft_limits_enabled = facts.machine_limits.and_then(|lim| lim.soft_limits_enabled);
    let homing_enabled = facts.machine_limits.and_then(|lim| lim.homing_enabled);
    let capabilities = connected.then(|| {
        let mut caps = laser_device::build_machine_capabilities(
            facts.manual_x_mm,
            facts.manual_y_mm,
            facts.machine_limits,
            facts.remembered_firmware_travel,
            facts.firmware_settings,
            facts.machine_features,
            facts.device_identity,
        );
        if !facts.probed_live {
            caps.air_assist = facts.remembered_air_assist;
        }
        caps
    });
    let capabilities_json = capabilities.as_ref().map(machine_capabilities_json);
    let capabilities_summary = capabilities
        .as_ref()
        .map(laser_device::MachineCapabilities::summary_zh);
    let homing_json = |h: &Option<laser_device::AxisHoming>| {
        h.as_ref().map(|cfg| {
            serde_json::json!({
                "cycle": cfg.cycle,
                "mpos_mm": cfg.mpos_mm,
                "positive_direction": cfg.positive_direction,
            })
        })
    };
    let mut result = serde_json::json!({
        "preferred_mode": facts.preferred_mode,
        "selected_mode": facts.selected_mode,
        "fallback_used": facts.selected_mode.is_some_and(|m| m != facts.preferred_mode),
        "attempts": facts.attempts,
        "serial_connected": facts.serial_connected,
        "network_connected": facts.network_connected,
        "connected": connected,
        "firmware_settings": facts.firmware_settings,
        "soft_limits_enabled": soft_limits_enabled,
        "homing_enabled": homing_enabled,
        "capabilities": capabilities_json,
        "capabilities_summary": capabilities_summary,
        "identity": facts.device_identity.map(|id| serde_json::json!({
            "firmware": id.firmware,
            "version": id.version,
            "machine_name": id.machine_name,
        })),
        "machine_limits": facts.machine_limits.map(|lim| serde_json::json!({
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
        })),
        "features": facts.machine_features.map(|feat| serde_json::json!({
            "axes": feat.axes,
            "has_air_assist": feat.air_assist.is_present(),
            "air_assist": air_assist_capability_json(feat.air_assist),
            "has_door": feat.has_door,
            "has_estop_or_fault_pin": feat.has_estop_or_fault_pin,
            "speed_map": feat.speed_map,
            "x_soft_limits": feat.x_soft_limits,
            "y_soft_limits": feat.y_soft_limits,
            "x_homing": homing_json(&feat.x_homing),
            "y_homing": homing_json(&feat.y_homing),
            "z_homing": homing_json(&feat.z_homing),
        })),
        "timeout_seconds": facts.timeout_seconds,
        "summary": facts.summary,
    });
    if facts.deferred_handshake
        && let Some(map) = result.as_object_mut()
    {
        map.insert("deferred_handshake".into(), serde_json::json!(true));
    }
    if !facts.live_status.is_null()
        && let Some(map) = result.as_object_mut()
    {
        map.insert("live_status".into(), facts.live_status);
    }
    if let Some(code) = facts.error_code
        && let Some(map) = result.as_object_mut()
    {
        map.insert("error_code".into(), serde_json::json!(code));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use laser_contracts::{AirAssistCapability, AirAssistCommand};

    #[test]
    fn live_probe_result_assembles_fallback_capabilities_and_overrides_remembered_air() {
        let settings = vec!["$30=1000".to_owned(), "$32=1".to_owned()];
        let limits = laser_device::MachineLimits {
            x_travel_mm: Some(300.0),
            y_travel_mm: Some(200.0),
            z_travel_mm: Some(50.0),
            x_max_rate_mm_per_min: Some(12000.0),
            y_max_rate_mm_per_min: Some(10000.0),
            x_accel_mm_s2: Some(1500.0),
            y_accel_mm_s2: Some(1200.0),
            junction_deviation_mm: Some(0.02),
            soft_limits_enabled: Some(true),
            homing_enabled: Some(true),
            homing_dir_mask: Some(3),
        };
        let features = laser_device::MachineFeatures {
            axes: vec!["x".to_owned(), "y".to_owned()],
            air_assist: AirAssistCapability::Present {
                command: AirAssistCommand::M8,
            },
            has_door: true,
            has_estop_or_fault_pin: false,
            speed_map: Some("0=0.0% 1000=100.0%".to_owned()),
            x_soft_limits: Some(true),
            y_soft_limits: Some(false),
            x_homing: Some(laser_device::AxisHoming {
                cycle: Some(2),
                mpos_mm: Some(0.0),
                positive_direction: Some(false),
            }),
            y_homing: Some(laser_device::AxisHoming {
                cycle: Some(1),
                mpos_mm: Some(200.0),
                positive_direction: Some(true),
            }),
            z_homing: None,
            ..Default::default()
        };
        let identity = laser_device::DeviceIdentity {
            firmware: Some("FluidNC".to_owned()),
            version: Some("v3.9.1".to_owned()),
            machine_name: Some("M1".to_owned()),
        };
        let result = build_probe_result_json(ProbeResultFacts {
            preferred_mode: "network",
            selected_mode: Some("serial"),
            attempts: vec![serde_json::json!({"mode": "serial", "connected": true})],
            serial_connected: true,
            network_connected: false,
            probed_live: true,
            deferred_handshake: false,
            manual_x_mm: Some(280.0),
            manual_y_mm: None,
            remembered_firmware_travel: (None, None),
            remembered_air_assist: AirAssistCapability::Absent,
            firmware_settings: &settings,
            machine_limits: Some(&limits),
            machine_features: Some(&features),
            device_identity: Some(&identity),
            timeout_seconds: 3.0,
            summary: "串口连接正常",
            live_status: serde_json::Value::Null,
            error_code: None,
        });

        let expected_summary = "有效行程 X 280 mm（手填）、Y 200 mm（固件），回零已开启，软限位已开启，S 上限1000，激光模式已开启，固件FluidNC v3.9.1";
        assert_eq!(
            result,
            serde_json::json!({
                "preferred_mode": "network",
                "selected_mode": "serial",
                "fallback_used": true,
                "attempts": [{"mode": "serial", "connected": true}],
                "serial_connected": true,
                "network_connected": false,
                "connected": true,
                "firmware_settings": ["$30=1000", "$32=1"],
                "soft_limits_enabled": true,
                "homing_enabled": true,
                "capabilities": {
                    "effective_travel_mm": {
                        "x": 280.0,
                        "x_source": "manual",
                        "x_source_label": "手填",
                        "y": 200.0,
                        "y_source": "firmware",
                        "y_source_label": "固件",
                    },
                    "firmware_travel_mm": {
                        "x": 300.0,
                        "y": 200.0,
                    },
                    "homing_enabled": true,
                    "homing_label": "已开启",
                    "soft_limits_enabled": true,
                    "soft_limits_label": "已开启",
                    "spindle_max_s": 1000.0,
                    "spindle_max_s_label": "1000",
                    "laser_mode_enabled": true,
                    "laser_mode_label": "已开启",
                    "firmware_type": "FluidNC v3.9.1",
                    "air_assist": {"state": "present", "command": "M8"},
                    "air_assist_label": "已配置（M8）",
                    "summary": expected_summary,
                },
                "capabilities_summary": expected_summary,
                "identity": {
                    "firmware": "FluidNC",
                    "version": "v3.9.1",
                    "machine_name": "M1",
                },
                "machine_limits": {
                    "x_travel_mm": 300.0,
                    "y_travel_mm": 200.0,
                    "z_travel_mm": 50.0,
                    "x_max_rate_mm_per_min": 12000.0,
                    "y_max_rate_mm_per_min": 10000.0,
                    "x_accel_mm_s2": 1500.0,
                    "y_accel_mm_s2": 1200.0,
                    "junction_deviation_mm": 0.02,
                    "soft_limits_enabled": true,
                    "homing_enabled": true,
                    "homing_dir_mask": 3,
                },
                "features": {
                    "axes": ["x", "y"],
                    "has_air_assist": true,
                    "air_assist": {"state": "present", "command": "M8"},
                    "has_door": true,
                    "has_estop_or_fault_pin": false,
                    "speed_map": "0=0.0% 1000=100.0%",
                    "x_soft_limits": true,
                    "y_soft_limits": false,
                    "x_homing": {
                        "cycle": 2,
                        "mpos_mm": 0.0,
                        "positive_direction": false,
                    },
                    "y_homing": {
                        "cycle": 1,
                        "mpos_mm": 200.0,
                        "positive_direction": true,
                    },
                    "z_homing": null,
                },
                "timeout_seconds": 3.0,
                "summary": "串口连接正常",
            })
        );
    }

    #[test]
    fn deferred_probe_result_keeps_remembered_air_and_inserts_deferred_and_live_status() {
        let result = build_probe_result_json(ProbeResultFacts {
            preferred_mode: "network",
            selected_mode: Some("network"),
            attempts: vec![serde_json::json!({"mode": "network", "connected": true})],
            serial_connected: false,
            network_connected: true,
            probed_live: false,
            deferred_handshake: true,
            manual_x_mm: None,
            manual_y_mm: None,
            remembered_firmware_travel: (Some(400.0), Some(350.0)),
            remembered_air_assist: AirAssistCapability::Present {
                command: AirAssistCommand::M7,
            },
            firmware_settings: &[],
            machine_limits: None,
            machine_features: None,
            device_identity: None,
            timeout_seconds: 3.0,
            summary: "机器运行中，已柔和接入",
            live_status: serde_json::json!({"state": "Run", "busy": true}),
            error_code: None,
        });

        assert_eq!(result["fallback_used"], false);
        assert_eq!(result["connected"], true);
        assert_eq!(result["capabilities"]["effective_travel_mm"]["x"], 400.0);
        assert_eq!(
            result["capabilities"]["effective_travel_mm"]["x_source"],
            "firmware"
        );
        assert_eq!(result["capabilities"]["effective_travel_mm"]["y"], 350.0);
        assert_eq!(
            result["capabilities"]["air_assist"],
            serde_json::json!({"state": "present", "command": "M7"})
        );
        assert_eq!(result["deferred_handshake"], true);
        assert_eq!(
            result["live_status"],
            serde_json::json!({"state": "Run", "busy": true})
        );
        assert!(result.get("error_code").is_none());
    }

    #[test]
    fn disconnected_probe_result_omits_capabilities_and_inserts_error_code_when_present() {
        let result = build_probe_result_json(ProbeResultFacts {
            preferred_mode: "serial",
            selected_mode: None,
            attempts: vec![serde_json::json!({"mode": "serial", "connected": false})],
            serial_connected: false,
            network_connected: false,
            probed_live: false,
            deferred_handshake: false,
            manual_x_mm: Some(260.0),
            manual_y_mm: Some(200.0),
            remembered_firmware_travel: (Some(300.0), Some(300.0)),
            remembered_air_assist: AirAssistCapability::Present {
                command: AirAssistCommand::M8,
            },
            firmware_settings: &[],
            machine_limits: None,
            machine_features: None,
            device_identity: None,
            timeout_seconds: 2.0,
            summary: "激光模式未开启",
            live_status: serde_json::Value::Null,
            error_code: Some("laser_mode_disabled"),
        });

        assert_eq!(result["connected"], false);
        assert_eq!(result["fallback_used"], false);
        assert!(result["capabilities"].is_null());
        assert!(result["capabilities_summary"].is_null());
        assert!(result["identity"].is_null());
        assert!(result["machine_limits"].is_null());
        assert!(result["features"].is_null());
        assert_eq!(result["error_code"], "laser_mode_disabled");
        assert!(result.get("deferred_handshake").is_none());
        assert!(result.get("live_status").is_none());
    }
}
