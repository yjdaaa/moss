use super::*;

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

fn verified_connection_value(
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

pub(crate) const DISCONNECTED_NON_WORKBENCH_MSG: &str = "设备已断开，请先在桌面工作台连接设备";

/// 串口枚举函数类型（见 [`ApiService::with_serial_port_lister`]）。
pub type SerialPortLister = std::sync::Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// r81 / r101 `/api/connection/check` 探测结论：区分明确连通（可附带柔和接入标记）、明确连不上与未完成完整握手（加工中 / 占用 / 待确认停机 / 关停）。
pub(crate) enum ConnectionProbeVerdict {
    Connected {
        spec: laser_device::ConnectionSpec,
        deferred_handshake: bool,
        session: Option<crate::service::PersistentTargetSession>,
        identity: Option<laser_device::DeviceIdentity>,
    },
    Disconnected,
    Indeterminate {
        target_key: Option<String>,
    },
}

/// 局域网扫描的候选地址（2026-11-09）：mDNS 广播到的设备 + 本网段开着 23 端口的设备。
/// 候选只是“可能是”，必须再经 [`laser_device::identify_controller`] 只读识别出 GRBL / FluidNC 才算找到。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControllerCandidate {
    pub ip: String,
    pub telnet_port: u16,
    /// mDNS 主机名（不含 `.local`）；网段扫描到的为空
    pub hostname: String,
    pub http_port: Option<u16>,
    /// `mdns` / `scan` / `mdns+scan`
    pub source: &'static str,
}

/// 候选地址收集函数类型（见 [`ApiService::with_controller_candidates`]；测试注入本机假设备，不扫真实网络）。
/// 每找到一个候选就调用一次 `emit`，扫描接口随即开始确认（边找边验）；函数返回即表示找完。
pub type ControllerCandidateFinder =
    std::sync::Arc<dyn Fn(&(dyn Fn(ControllerCandidate) + Sync)) + Send + Sync>;

/// 默认候选：mDNS 浏览（1 秒）与本网段 23 端口扫描同时进行，各自找到一个就交出一个。
pub(crate) fn find_controller_candidates(emit: &(dyn Fn(ControllerCandidate) + Sync)) {
    std::thread::scope(|scope| {
        scope.spawn(|| {
            laser_device::discover_controllers_with(
                std::time::Duration::from_millis(1000),
                |found| {
                    if !found.ip.contains(':') {
                        emit(ControllerCandidate {
                            ip: found.ip.clone(),
                            telnet_port: found.telnet_port.unwrap_or(23),
                            hostname: found.hostname.clone(),
                            http_port: found.http_port,
                            source: "mdns",
                        });
                    }
                },
            );
        });
        laser_device::scan_subnet_port_with(23, std::time::Duration::from_millis(300), &|ip| {
            emit(ControllerCandidate {
                ip: ip.to_string(),
                telnet_port: 23,
                hostname: String::new(),
                http_port: None,
                source: "scan",
            });
        });
    });
}

impl ApiService {
    /// n73 工作台最近一次握手成功的连接：`{mode, label, verified_at, fields}`，`fields` 是要补进工具参数的连接字段。
    pub fn verified_connection(&self) -> Option<serde_json::Value> {
        self.verified_connection
            .read()
            .ok()
            .and_then(|slot| slot.clone())
    }

    /// n73 记住一次握手成功的连接，并写进 `settings.json`（写不进去只影响重启后是否还记得）。
    pub fn remember_verified_connection(&self, spec: &laser_device::ConnectionSpec) {
        self.remember_verified_connection_with_limits(spec, None);
    }

    /// r66 记住握手成功的连接及其固件 X/Y 行程（未报行程时清空旧行程记录，避免换机残留）。
    pub fn remember_verified_connection_with_limits(
        &self,
        spec: &laser_device::ConnectionSpec,
        machine_limits: Option<&serde_json::Value>,
    ) {
        self.remember_verified_connection_with_capabilities(spec, machine_limits, None);
    }

    /// r95 记住握手成功的连接、固件行程与固件气泵三态能力。
    pub fn remember_verified_connection_with_capabilities(
        &self,
        spec: &laser_device::ConnectionSpec,
        machine_limits: Option<&serde_json::Value>,
        air_assist: Option<&serde_json::Value>,
    ) {
        let value = verified_connection_value(spec, unix_seconds(), machine_limits, air_assist);
        if let Ok(mut slot) = self.verified_connection.write() {
            *slot = Some(value.clone());
        }
        let _ = update_runtime_settings(self.runtime_path.as_deref(), |current| {
            current.insert("laser_verified_connection".into(), value);
        });
    }

    /// 判断请求中显式携带的连接目标是否与 `verified_connection` 一致；请求未显式带连接目标时视为匹配。
    fn request_matches_verified_connection(
        &self,
        request: &serde_json::Map<String, serde_json::Value>,
        record: &serde_json::Value,
    ) -> bool {
        let has = |keys: &[&str]| {
            keys.iter().any(|key| {
                request
                    .get(*key)
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| !v.trim().is_empty())
            })
        };
        let mode = request
            .get("connection_mode")
            .or_else(|| request.get("preferred_mode"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty());
        let explicit = match mode {
            Some(m) if m.eq_ignore_ascii_case("serial") => has(&["port", "serial_port"]),
            Some(_) => has(&["network_host", "host"]),
            None => has(&["port", "serial_port", "network_host", "host"]),
        };
        if !explicit {
            return mode.is_none();
        }
        let Ok(req_spec) = self.connection_spec_from_request(request) else {
            return false;
        };
        let Some(fields) = record.get("fields").and_then(|f| f.as_object()) else {
            return false;
        };
        let Ok(ver_spec) = self.connection_spec_from_request(fields) else {
            return false;
        };
        req_spec.canonical_target_key() == ver_spec.canonical_target_key()
    }

    /// r78 当前记住连接的规范目标键（与前端 `connectionTargetKey` 对齐）。
    pub(crate) fn verified_connection_target_key(&self) -> Option<String> {
        let record = self.verified_connection()?;
        let fields = record.get("fields")?.as_object()?;
        let spec = self.connection_spec_from_request(fields).ok()?;
        Some(crate::machine_profiles::connection_target_key(&spec))
    }

    /// C1-2：供 `/api/system/info` 透出当前已验证目标的只读能力摘要（气泵三态 + 固件行程/运动参数），
    /// 供浏览器刷新或忙碌柔和接入后台补握手完成后即时刷新前端本地能力缓存。
    pub(crate) fn verified_connection_capabilities_json(&self) -> Option<serde_json::Value> {
        let record = self.verified_connection()?;
        let fields = record.get("fields")?.as_object()?;
        let spec = self.connection_spec_from_request(fields).ok()?;
        let target_key = crate::machine_profiles::connection_target_key(&spec);
        let air_assist =
            air_assist_capability_json(parse_air_assist_capability_json(record.get("air_assist")));
        let machine_limits = record
            .get("machine_limits")
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let verified_at = record
            .get("verified_at")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        Some(serde_json::json!({
            "target_key": target_key,
            "verified_at": verified_at,
            "air_assist": air_assist,
            "machine_limits": machine_limits,
        }))
    }

    /// 当前进程已连通目标的默认工具连接字段（供语音 / MCP 在 `laser_connected=true` 且调用方未显式传目标时补全）：
    /// 优先取当前权威已连接目标 `ConnectedTargetState.spec`（保证忙碌柔和接入 `deferred_handshake` 切换机器期间语音急停也命中当前正在运行的机器，绝不误发到上一台旧 `verified_connection`），
    /// 无 `spec` 快照时再回退 `verified_connection.fields`。
    pub fn active_default_connection_fields(
        &self,
    ) -> Option<serde_json::Map<String, serde_json::Value>> {
        if !self.is_laser_connected() {
            return None;
        }
        if let Some(spec) = self.connected_target_snapshot().and_then(|s| s.spec) {
            return Some(connection_fields_for_spec(&spec));
        }
        self.verified_connection()
            .and_then(|record| record["fields"].as_object().cloned())
    }

    /// 激光雕刻机当前真实占用的全部串口集合（供小智 USB 配网防止 `espflash` 误探/复位任意激光机）：
    /// 1. 收集所有在途活动作业、待确认停机任务、启动预约、短 I/O 占用与保持中的串口长会话对应的串口；
    /// 2. 若激光已连接（`is_laser_connected()`，含忙碌柔和接入 `deferred_handshake`），再并入实时连接目标
    ///    （`connected_target_snapshot` / `active_default_connection_fields`）的串口；当前连着 Wi-Fi 时不追加；
    /// 3. 激光已明确断开且无在途 / 待确认任务时返回空集合，不封锁历史 `verified_connection` 串口。
    pub fn active_laser_serial_ports(&self) -> std::collections::BTreeSet<String> {
        let mut ports = std::collections::BTreeSet::new();
        let serial_from_spec = |spec: &laser_device::ConnectionSpec| -> Option<String> {
            match spec {
                laser_device::ConnectionSpec::Serial { port, .. } => {
                    let trimmed = port.trim();
                    (!trimmed.is_empty()).then(|| trimmed.to_owned())
                }
                laser_device::ConnectionSpec::Tcp { .. } => None,
            }
        };
        let serial_from_target = |target: &str| -> Option<String> {
            let trimmed = target.trim();
            if let Some(rest) = trimmed.strip_prefix("serial:") {
                let port = rest.split('@').next().unwrap_or(rest).trim();
                let port = port
                    .rsplit_once(':')
                    .filter(|(_, tail)| {
                        !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit())
                    })
                    .map(|(head, _)| head.trim())
                    .unwrap_or(port);
                return (!port.is_empty()).then(|| port.to_owned());
            }
            if let Some((port, baud)) = trimmed.rsplit_once('@')
                && !baud.is_empty()
                && baud.bytes().all(|b| b.is_ascii_digit())
            {
                let port = port.trim();
                return (!port.is_empty()).then(|| port.to_owned());
            }
            None
        };

        {
            let jobs = self
                .active_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for job in jobs.values() {
                if let Some(port) = job.spec.as_ref().and_then(serial_from_spec).or_else(|| {
                    (job.mode == "serial")
                        .then(|| serial_from_target(&job.target))
                        .flatten()
                }) {
                    ports.insert(port);
                }
            }
        }
        {
            let uncertain = self
                .uncertain_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for job in uncertain.values() {
                if let Some(port) = job.spec.as_ref().and_then(serial_from_spec).or_else(|| {
                    (job.mode == "serial")
                        .then(|| serial_from_target(&job.target))
                        .flatten()
                }) {
                    ports.insert(port);
                }
            }
        }
        {
            let launching = self
                .launching_workflows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for target in launching.active_targets.values() {
                if let Some(port) = serial_from_target(target) {
                    ports.insert(port);
                }
            }
        }
        {
            let short_io = self
                .short_io_targets
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for target in short_io.keys() {
                if let Some(port) = serial_from_target(target) {
                    ports.insert(port);
                }
            }
        }
        {
            let slot = self
                .persistent_session
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(session) = slot.as_ref()
                && let Some(port) = serial_from_target(&session.target_key)
                    .or_else(|| serial_from_target(&session.canonical_target))
            {
                ports.insert(port);
            }
        }

        if !self.is_laser_connected() {
            return ports;
        }
        if let Some(snapshot) = self.connected_target_snapshot() {
            if let Some(spec) = snapshot.spec.as_ref() {
                if let Some(port) = serial_from_spec(spec) {
                    ports.insert(port);
                }
                return ports;
            }
            if let Some(port) = serial_from_target(&snapshot.target_key) {
                ports.insert(port);
                return ports;
            }
            if snapshot.target_key.starts_with("network:") {
                return ports;
            }
        }
        if let Some(fields) = self.active_default_connection_fields()
            && fields.get("connection_mode").and_then(|v| v.as_str()) == Some("serial")
            && let Some(port) = fields
                .get("port")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            ports.insert(port.to_owned());
        }
        ports
    }

    /// 当前是否已有可用的激光机连接目标（工作台当前已连接或握手记住的连接，或严格模式审批下 `.env` 合法默认连接）。
    /// 与 `require_r3_authority` 共用 `resolve_approval_target` 同源校验（过滤 `<...>` 占位符与越界端口/波特率），
    /// 绝不枚举系统串口，仅作零副作用只读判定，供 AI 预览提示词决定是否提醒用户先去电脑工作台连机器。
    pub(crate) fn has_configured_connection_with_env(
        &self,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> bool {
        if self.is_laser_connected()
            && (self.laser_connected_target_key().is_some()
                || self.verified_connection_target_key().is_some())
        {
            return true;
        }
        self.strict_mode()
            && crate::approval::resolve_approval_target(&serde_json::Map::new(), env).is_ok()
    }

    /// 是否为由人在界面手动操作的受信任工作台调用方（桌面主窗口、已配对局域网工作台，或未启用桌面会话时的本机回环工作台）。
    pub(crate) fn is_manual_workbench_caller(&self, ctx: &laser_contracts::CallerContext) -> bool {
        let workbench_identity = matches!(
            ctx,
            laser_contracts::CallerContext::Desktop | laser_contracts::CallerContext::Loopback
        ) || matches!(
            ctx,
            laser_contracts::CallerContext::Lan { pairing_id } if !pairing_id.is_empty()
        );
        workbench_identity
            && !(self.desktop_session.get().is_some()
                && matches!(ctx, laser_contracts::CallerContext::Loopback))
    }

    /// r99 ①：当 `laser_connected` 为 `false` 时，语音、小智 MCP、网关、无桌面会话的外部本机回环等非桌面手动发起方
    /// 不得回退使用已记住的 `laser_verified_connection`（或重放该已断开目标）打开设备连接。
    pub(crate) fn should_block_disconnected_non_workbench(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
    ) -> bool {
        if self.is_laser_connected()
            || self.is_manual_workbench_caller(ctx)
            || matches!(ctx, laser_contracts::CallerContext::Approval { .. })
        {
            return false;
        }
        if self.explicit_target_key_for_request(object).is_none() {
            return true;
        }
        self.verified_connection()
            .is_some_and(|rec| self.request_matches_verified_connection(object, &rec))
    }

    pub(crate) fn reject_disconnected_non_workbench(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
    ) -> Option<(u16, serde_json::Value)> {
        self.should_block_disconnected_non_workbench(object, ctx)
            .then(|| {
                (
                    409,
                    failure(
                        DISCONNECTED_NON_WORKBENCH_MSG,
                        Some(serde_json::json!({"error_code": "laser_not_connected"})),
                    ),
                )
            })
    }

    pub(crate) fn should_block_disconnected_safe_action(
        &self,
        args: &laser_contracts::LaserSafeActionArgs,
        ctx: &laser_contracts::CallerContext,
    ) -> bool {
        let Ok(serde_json::Value::Object(map)) = serde_json::to_value(args) else {
            return !self.is_laser_connected()
                && !self.is_manual_workbench_caller(ctx)
                && !matches!(ctx, laser_contracts::CallerContext::Approval { .. });
        };
        self.should_block_disconnected_non_workbench(&map, ctx)
    }

    pub fn has_configured_connection(&self) -> bool {
        self.has_configured_connection_with_env(&|name| std::env::var(name).ok())
    }

    /// 仅当请求显式点名了具体连接目标（串口号或网络主机）时解析出规范目标键；
    /// 绝不调用系统串口枚举猜测串口，也不回退到已握手目标。
    pub(crate) fn explicit_target_key_for_request(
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
        let mode = request
            .get("connection_mode")
            .or_else(|| request.get("preferred_mode"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty());
        let has_serial = has(&["port", "serial_port"]);
        let has_network = has(&["network_host", "host"]);
        let resolved_mode = match mode {
            Some(m) if m.eq_ignore_ascii_case("serial") => has_serial.then_some("serial"),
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
        }?;
        let mut normalized = request.clone();
        normalized.insert(
            "connection_mode".into(),
            serde_json::Value::String(resolved_mode.to_owned()),
        );
        self.connection_spec_from_request(&normalized)
            .ok()
            .map(|spec| crate::machine_profiles::connection_target_key(&spec))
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

fn target_key_matches_mode(key: &str, mode: Option<&str>) -> bool {
    match mode {
        None => true,
        Some("serial") => key.starts_with("serial:"),
        Some(_) => key.starts_with("network:"),
    }
}

impl ApiService {
    /// r78 / r81 / r112 解析本次请求对应的连接目标键：
    /// 1. 请求显式点名了串口 / 网络地址 → 按该目标；
    /// 2. 请求未点名具体目标但显式给了 `connection_mode` / `preferred_mode` → 仅允许回退到**同一模式**的已连 / 已记住目标，
    ///    模式不同视为未知机器（返回 `None`，防止跨通道借用另一台机器的行程、加速度、扫描偏移与材料参数）；
    /// 3. 请求未给 `connection_mode` 也未点名目标（语音 / MCP 老调用方）→ 优先已连目标，再回退已记住握手目标；
    /// 4. 既未点名目标又没有匹配的已连 / 已握手目标 → 返回 `None`（绝不枚举系统串口猜测其他机器档案）。
    pub(crate) fn resolve_target_key_for_request(
        &self,
        request: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<String> {
        if let Some(key) = self.explicit_target_key_for_request(request) {
            return Some(key);
        }
        let mode = requested_connection_mode(request);
        if let Some(key) = self
            .laser_connected_target_key()
            .filter(|k| target_key_matches_mode(k, mode))
        {
            return Some(key);
        }
        self.verified_connection_target_key()
            .filter(|k| target_key_matches_mode(k, mode))
    }

    /// 取与本次请求对应机器的已记住握手记录（固件行程 / 气泵能力）。
    /// 在 `request_matches_verified_connection` 之外再加一道：请求未点名目标、而当前已连接目标与记录目标不是同一台时
    /// （忙碌柔和接入 `deferred_handshake` 切到 B 机，记录仍是 A 机的握手），记录视为过期，不把 A 机行程 / 气泵套给 B 机；
    /// 机器能力以当前连接固件读回为准，读不到按未知处理。
    fn verified_record_for_request(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<serde_json::Value> {
        let record = self
            .verified_connection()
            .filter(|rec| self.request_matches_verified_connection(object, rec))?;
        if self.explicit_target_key_for_request(object).is_none()
            && let Some(connected) = self.laser_connected_target_key()
            && self.verified_connection_target_key().as_deref() != Some(connected.as_str())
        {
            return None;
        }
        Some(record)
    }

    /// 仅读取最近一次工作台握手记下的**固件** X/Y 行程（不含手填；供能力摘要忙态回退区分来源）。
    pub(crate) fn remembered_firmware_work_area(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
    ) -> (Option<f64>, Option<f64>) {
        let Some(record) = self.verified_record_for_request(object) else {
            return (None, None);
        };
        let lim = &record["machine_limits"];
        (
            lim.get("x_travel_mm").and_then(serde_json::Value::as_f64),
            lim.get("y_travel_mm").and_then(serde_json::Value::as_f64),
        )
    }

    /// r95 读取最近一次工作台握手记下的固件气泵能力（目标不匹配或未握手时一律为 `Unknown`，不猜）。
    pub(crate) fn remembered_air_assist(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
    ) -> laser_contracts::AirAssistCapability {
        let Some(record) = self.verified_record_for_request(object) else {
            return laser_contracts::AirAssistCapability::Unknown;
        };
        parse_air_assist_capability_json(record.get("air_assist"))
    }

    /// r66 / r78 读取当前目标的默认 X/Y 行程：逐轴按“手填（后端档案） → 固件（最近握手）”取值。
    pub(crate) fn remembered_work_area(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
    ) -> (Option<f64>, Option<f64>) {
        let profile = self
            .resolve_target_key_for_request(object)
            .and_then(|key| self.machine_profile_for_key(&key));
        let (fw_x, fw_y) = self.remembered_firmware_work_area(object);
        let man_x = profile.as_ref().and_then(|p| p.manual_travel.x_travel_mm);
        let man_y = profile.as_ref().and_then(|p| p.manual_travel.y_travel_mm);
        (man_x.or(fw_x), man_y.or(fw_y))
    }

    /// r66 / r78 生成请求缺省补齐：按“请求显式值 → 手填（后端机器档案） → 固件（最近握手） → 默认”
    /// 逐项补入 `work_area_*`、`machine_motion`（含加速度来源标记）与 `fill_options` 双向扫描偏移。
    pub(crate) fn with_remembered_work_area<'a>(
        &self,
        object: &'a serde_json::Map<String, serde_json::Value>,
    ) -> std::borrow::Cow<'a, serde_json::Map<String, serde_json::Value>> {
        let has_spoofed_internal = object.contains_key("_max_rate_origin")
            || object.contains_key("_firmware_x_max_rate_mm_per_min")
            || object.contains_key("_firmware_y_max_rate_mm_per_min");
        let profile = self
            .resolve_target_key_for_request(object)
            .and_then(|key| self.machine_profile_for_key(&key));
        let verified_limits = self
            .verified_record_for_request(object)
            .map(|rec| rec["machine_limits"].clone());
        if profile.is_none() && verified_limits.is_none() {
            if has_spoofed_internal {
                let mut cleaned = object.clone();
                cleaned.remove("_max_rate_origin");
                cleaned.remove("_firmware_x_max_rate_mm_per_min");
                cleaned.remove("_firmware_y_max_rate_mm_per_min");
                return std::borrow::Cow::Owned(cleaned);
            }
            return std::borrow::Cow::Borrowed(object);
        }
        let missing = |key: &str| matches!(object.get(key), None | Some(serde_json::Value::Null));

        // 1. 行程：请求显式 > 后端手填档案 > 固件握手
        let fw_w = verified_limits
            .as_ref()
            .and_then(|lim| lim.get("x_travel_mm"))
            .and_then(serde_json::Value::as_f64);
        let fw_h = verified_limits
            .as_ref()
            .and_then(|lim| lim.get("y_travel_mm"))
            .and_then(serde_json::Value::as_f64);
        let man_w = profile.as_ref().and_then(|p| p.manual_travel.x_travel_mm);
        let man_h = profile.as_ref().and_then(|p| p.manual_travel.y_travel_mm);
        let fill_w = missing("work_area_width_mm")
            .then_some(man_w.or(fw_w))
            .flatten();
        let fill_h = missing("work_area_height_mm")
            .then_some(man_h.or(fw_h))
            .flatten();

        // 2. 运动参数（工时估算 / 自动过扫描 / 剩余时间）：请求显式 > 后端手填运动 > 固件握手运动
        let mut merged_motion: Option<serde_json::Map<String, serde_json::Value>> = None;
        let mut accel_origin: Option<&'static str> = None;
        let mut max_rate_origin: Option<&'static str> = None;
        let mut remembered_fw_x_max_rate: Option<f64> = None;
        let mut remembered_fw_y_max_rate: Option<f64> = None;
        let motion_allows_fill = matches!(
            object.get("machine_motion"),
            None | Some(serde_json::Value::Null | serde_json::Value::Object(_))
        );
        if motion_allows_fill {
            let explicit_motion = object
                .get("machine_motion")
                .and_then(serde_json::Value::as_object);
            let explicit_has = |key: &str| {
                explicit_motion
                    .and_then(|m| m.get(key))
                    .is_some_and(|v| !v.is_null())
            };
            let mut next_motion = explicit_motion.cloned().unwrap_or_default();
            let mut motion_changed = false;

            let fw_pos = |key: &str| {
                verified_limits
                    .as_ref()
                    .and_then(|lim| lim.get(key))
                    .and_then(serde_json::Value::as_f64)
                    .filter(|v| v.is_finite() && *v > 0.0)
            };
            let manual_motion = profile.as_ref().map(|p| &p.manual_motion);

            // 加速度（X/Y 成组优先级：若请求未显式传任一轴，再按手填 → 固件补齐）
            if explicit_has("x_accel_mm_s2") || explicit_has("y_accel_mm_s2") {
                accel_origin = Some("request");
            } else {
                let man_ax = manual_motion.and_then(|m| m.x_accel_mm_s2);
                let man_ay = manual_motion.and_then(|m| m.y_accel_mm_s2);
                if man_ax.is_some() || man_ay.is_some() {
                    if let Some(v) = man_ax {
                        next_motion.insert("x_accel_mm_s2".into(), serde_json::json!(v));
                    }
                    if let Some(v) = man_ay {
                        next_motion.insert("y_accel_mm_s2".into(), serde_json::json!(v));
                    }
                    accel_origin = Some("manual");
                    motion_changed = true;
                } else {
                    let fw_ax = fw_pos("x_accel_mm_s2");
                    let fw_ay = fw_pos("y_accel_mm_s2");
                    if fw_ax.is_some() || fw_ay.is_some() {
                        if let Some(v) = fw_ax {
                            next_motion.insert("x_accel_mm_s2".into(), serde_json::json!(v));
                        }
                        if let Some(v) = fw_ay {
                            next_motion.insert("y_accel_mm_s2".into(), serde_json::json!(v));
                        }
                        accel_origin = Some("firmware");
                        motion_changed = true;
                    }
                }
            }

            let other_keys: [(&str, Option<f64>); 3] = [
                (
                    "x_max_rate_mm_per_min",
                    manual_motion.and_then(|m| m.x_max_rate_mm_per_min),
                ),
                (
                    "y_max_rate_mm_per_min",
                    manual_motion.and_then(|m| m.y_max_rate_mm_per_min),
                ),
                (
                    "junction_deviation_mm",
                    manual_motion.and_then(|m| m.junction_deviation_mm),
                ),
            ];
            let explicit_max_rate =
                explicit_has("x_max_rate_mm_per_min") || explicit_has("y_max_rate_mm_per_min");
            let fw_rx = fw_pos("x_max_rate_mm_per_min");
            let fw_ry = fw_pos("y_max_rate_mm_per_min");
            let man_rx = manual_motion.and_then(|m| m.x_max_rate_mm_per_min);
            let man_ry = manual_motion.and_then(|m| m.y_max_rate_mm_per_min);
            // r97 / R3-6：预览阶段真 M3 拦截只采信固件握手读回或后端已保存机器档案（固件优先于手填档案）；
            // 请求自带的 machine_motion 仅用于非阻断提示与工时估算，绝不触发拦截。
            let trusted_rx = fw_rx.or(man_rx);
            let trusted_ry = fw_ry.or(man_ry);
            if trusted_rx.is_some() || trusted_ry.is_some() {
                max_rate_origin = Some(if fw_rx.is_some() || fw_ry.is_some() {
                    "firmware"
                } else {
                    "trusted"
                });
                remembered_fw_x_max_rate = trusted_rx;
                remembered_fw_y_max_rate = trusted_ry;
            } else if explicit_max_rate {
                max_rate_origin = Some("request");
            }
            for (key, man_val) in other_keys {
                if !explicit_has(key)
                    && let Some(val) = man_val.or_else(|| fw_pos(key))
                {
                    next_motion.insert(key.into(), serde_json::json!(val));
                    motion_changed = true;
                }
            }
            if motion_changed {
                merged_motion = Some(next_motion);
            }
        }

        // 3. 双向扫描偏移校准：请求未显式传 scan_offset_mm / scan_offset_table 且未显式关闭双向时，补入后端档案
        let mut merged_fill: Option<serde_json::Map<String, serde_json::Value>> = None;
        if let Some(ref prof) = profile
            && (prof.scan_offset_mm.is_some() || !prof.scan_offset_table.is_empty())
            && matches!(
                object.get("fill_options"),
                None | Some(serde_json::Value::Null | serde_json::Value::Object(_))
            )
        {
            let explicit_fill = object
                .get("fill_options")
                .and_then(serde_json::Value::as_object);
            let explicit_bidirectional_off = explicit_fill
                .and_then(|m| m.get("bidirectional"))
                .and_then(serde_json::Value::as_bool)
                == Some(false);
            let explicit_offset_given = explicit_fill.is_some_and(|m| {
                m.get("scan_offset_mm").is_some_and(|v| !v.is_null())
                    || m.get("scan_offset_table").is_some_and(|v| !v.is_null())
            });
            if !explicit_bidirectional_off && !explicit_offset_given {
                let mut next_fill = explicit_fill.cloned().unwrap_or_default();
                if !prof.scan_offset_table.is_empty() {
                    next_fill.insert(
                        "scan_offset_table".into(),
                        serde_json::json!(prof.scan_offset_table),
                    );
                } else if let Some(offset) = prof.scan_offset_mm {
                    next_fill.insert("scan_offset_mm".into(), serde_json::json!(offset));
                }
                next_fill.insert(
                    "_scan_offset_origin".into(),
                    serde_json::Value::String("machine_profile".into()),
                );
                merged_fill = Some(next_fill);
            }
        }

        if !has_spoofed_internal
            && fill_w.is_none()
            && fill_h.is_none()
            && merged_motion.is_none()
            && merged_fill.is_none()
            && accel_origin.is_none()
            && max_rate_origin.is_none()
            && remembered_fw_x_max_rate.is_none()
            && remembered_fw_y_max_rate.is_none()
        {
            return std::borrow::Cow::Borrowed(object);
        }
        let mut cloned = object.clone();
        Self::apply_work_area_fields(
            &mut cloned,
            fill_w,
            fill_h,
            merged_motion,
            merged_fill,
            accel_origin,
            max_rate_origin,
            remembered_fw_x_max_rate,
            remembered_fw_y_max_rate,
        );
        std::borrow::Cow::Owned(cloned)
    }

    /// 原地补入记住的幅面、运动参数与扫描偏移（供画板大请求体调用，避免整份克隆数 MB `image_data_url` / `scene_json`）。
    pub(crate) fn apply_remembered_work_area(
        &self,
        object: &mut serde_json::Map<String, serde_json::Value>,
    ) {
        // 先只借用小字段（不含大块字段），覆盖全部连接目标别名，再原地写入补全结果
        let mut light = serde_json::Map::with_capacity(20);
        for key in [
            "work_area_width_mm",
            "work_area_height_mm",
            "machine_motion",
            "fill_options",
            "connection_mode",
            "preferred_mode",
            "port",
            "serial_port",
            "baudrate",
            "baud",
            "network_host",
            "host",
            "network_telnet_port",
            "telnet_port",
            "connection",
            "_max_rate_origin",
            "_firmware_x_max_rate_mm_per_min",
            "_firmware_y_max_rate_mm_per_min",
        ] {
            if let Some(val) = object.get(key) {
                light.insert(key.into(), val.clone());
            }
        }
        if let std::borrow::Cow::Owned(patched) = self.with_remembered_work_area(&light) {
            object.remove("_max_rate_origin");
            object.remove("_firmware_x_max_rate_mm_per_min");
            object.remove("_firmware_y_max_rate_mm_per_min");
            for key in [
                "work_area_width_mm",
                "work_area_height_mm",
                "machine_motion",
                "fill_options",
                "_acceleration_origin",
                "_max_rate_origin",
                "_firmware_x_max_rate_mm_per_min",
                "_firmware_y_max_rate_mm_per_min",
            ] {
                if let Some(val) = patched.get(key) {
                    object.insert(key.into(), val.clone());
                }
            }
        }
    }

    fn apply_work_area_fields(
        target: &mut serde_json::Map<String, serde_json::Value>,
        fill_w: Option<f64>,
        fill_h: Option<f64>,
        merged_motion: Option<serde_json::Map<String, serde_json::Value>>,
        merged_fill: Option<serde_json::Map<String, serde_json::Value>>,
        accel_origin: Option<&'static str>,
        max_rate_origin: Option<&'static str>,
        remembered_fw_x_max_rate: Option<f64>,
        remembered_fw_y_max_rate: Option<f64>,
    ) {
        target.remove("_max_rate_origin");
        target.remove("_firmware_x_max_rate_mm_per_min");
        target.remove("_firmware_y_max_rate_mm_per_min");
        if let Some(w) = fill_w {
            target.insert("work_area_width_mm".into(), serde_json::json!(w));
        }
        if let Some(h) = fill_h {
            target.insert("work_area_height_mm".into(), serde_json::json!(h));
        }
        if let Some(motion) = merged_motion {
            target.insert("machine_motion".into(), serde_json::Value::Object(motion));
        }
        if let Some(origin) = accel_origin {
            target.insert(
                "_acceleration_origin".into(),
                serde_json::Value::String(origin.into()),
            );
        }
        if let Some(origin) = max_rate_origin {
            target.insert(
                "_max_rate_origin".into(),
                serde_json::Value::String(origin.into()),
            );
        }
        if let Some(fw_rx) = remembered_fw_x_max_rate {
            target.insert(
                "_firmware_x_max_rate_mm_per_min".into(),
                serde_json::json!(fw_rx),
            );
        }
        if let Some(fw_ry) = remembered_fw_y_max_rate {
            target.insert(
                "_firmware_y_max_rate_mm_per_min".into(),
                serde_json::json!(fw_ry),
            );
        }
        if let Some(fill) = merged_fill {
            target.insert("fill_options".into(), serde_json::Value::Object(fill));
        }
    }

    /// 局域网扫描（2026-11-09 用户要求）：收集候选后逐台只读识别（`?` + `$I`），只返回按 GRBL / FluidNC
    /// 回应的设备；正在加工或待确认停机的目标不另开连接打扰，单独列出。
    pub(crate) fn discover_verified_controllers(&self) -> serde_json::Value {
        use std::sync::atomic::Ordering;
        const MAX_PROBE_WORKERS: usize = 8;
        if self.is_shutdown_requested() {
            return serde_json::json!({
                "controllers": [],
                "busy": [],
                "checked": 0,
                "not_controllers": 0,
                "hint": "服务正在关闭，已拒绝局域网设备扫描",
            });
        }
        struct DiscoveryInFlightGuard<'a>(&'a std::sync::atomic::AtomicBool);
        impl Drop for DiscoveryInFlightGuard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        if self
            .discovery_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return serde_json::json!({
                "controllers": [],
                "busy": [],
                "checked": 0,
                "not_controllers": 0,
                "hint": "已有局域网设备扫描正在进行，请稍后重试",
            });
        }
        let _discovery_guard = DiscoveryInFlightGuard(&self.discovery_in_flight);

        let busy_workflow_for = |target: &str| -> Option<String> {
            if let Ok(jobs) = self.active_jobs.lock()
                && let Some(job) = jobs
                    .values()
                    .find(|j| laser_device::targets_match_canonical(&j.target, target))
            {
                return Some(job.workflow_id.clone());
            }
            if let Ok(uncertain) = self.uncertain_jobs.lock()
                && let Some(job) = uncertain
                    .values()
                    .find(|j| laser_device::targets_match_canonical(&j.target, target))
            {
                return Some(job.workflow_id.clone());
            }
            if let Some(wf_id) = launching_workflow_for_target(&self.launching_workflows, target) {
                return Some(wf_id);
            }
            if crate::jobs::short_io_contains(&self.short_io_targets, target) {
                return Some("probing".to_owned());
            }
            None
        };

        enum ProbeOutcome {
            Done(String, Result<laser_device::ControllerIdentity, String>),
            Skipped {
                ip: String,
                telnet_port: u16,
                workflow_id: String,
            },
        }

        // 2026-11-09：边找边验——候选到达后交给固定小线程池（上限 8 线程）确认，防止并发请求打爆 OS 线程数
        let (candidate_tx, candidate_rx) = std::sync::mpsc::channel::<ControllerCandidate>();
        let finder = self.controller_candidates.clone();
        let finder_thread = std::thread::Builder::new()
            .name("moss-lan-finder".into())
            .spawn(move || {
                finder(&move |candidate| {
                    let _ = candidate_tx.send(candidate);
                });
            });
        let (work_tx, work_rx) = std::sync::mpsc::channel::<(String, ControllerCandidate)>();
        let work_rx = std::sync::Arc::new(std::sync::Mutex::new(work_rx));
        let (result_tx, result_rx) = std::sync::mpsc::channel::<ProbeOutcome>();
        let reply_timeout = self.discovery_reply_timeout;
        let mut workers = Vec::new();
        for _ in 0..MAX_PROBE_WORKERS {
            let work_rx = work_rx.clone();
            let result_tx = result_tx.clone();
            let busy = DiscoveryBusyTables {
                open_locks: self.target_open_locks.clone(),
                active_jobs: self.active_jobs.clone(),
                uncertain_jobs: self.uncertain_jobs.clone(),
                launching_workflows: self.launching_workflows.clone(),
                short_io_targets: self.short_io_targets.clone(),
            };
            let shutdown_flag = self.shutdown_requested.clone();
            if let Ok(handle) = std::thread::Builder::new()
                .name("moss-lan-probe".into())
                .spawn(move || {
                    loop {
                        let next = work_rx.lock().ok().and_then(|rx| rx.recv().ok());
                        let Some((key, candidate)) = next else {
                            break;
                        };
                        if shutdown_flag.load(Ordering::Acquire) {
                            break;
                        }
                        match probe_discovery_candidate(&busy, &candidate, reply_timeout) {
                            Err(workflow_id) => {
                                let _ = result_tx.send(ProbeOutcome::Skipped {
                                    ip: candidate.ip,
                                    telnet_port: candidate.telnet_port,
                                    workflow_id,
                                });
                            }
                            Ok(result) => {
                                let _ = result_tx.send(ProbeOutcome::Done(key, result));
                            }
                        }
                    }
                })
            {
                workers.push(handle);
            }
        }
        let mut seen: std::collections::BTreeMap<String, ControllerCandidate> = Default::default();
        let mut skipped = Vec::new();
        let mut inline_work = Vec::new();
        match finder_thread {
            Ok(handle) => {
                for candidate in candidate_rx {
                    let key = discovery_target(&candidate).describe();
                    if let Some(known) = seen.get_mut(&key) {
                        if known.hostname.is_empty() {
                            known.hostname = candidate.hostname.clone();
                        }
                        known.http_port = known.http_port.or(candidate.http_port);
                        if known.source != candidate.source {
                            known.source = "mdns+scan";
                        }
                        continue;
                    }
                    seen.insert(key.clone(), candidate.clone());
                    if let Some(workflow) = busy_workflow_for(&key) {
                        skipped.push(serde_json::json!({
                            "ip": candidate.ip, "telnet_port": candidate.telnet_port, "workflow_id": workflow,
                        }));
                        continue;
                    }
                    if workers.is_empty() {
                        inline_work.push((key, candidate));
                    } else {
                        let _ = work_tx.send((key, candidate));
                    }
                }
                let _ = handle.join();
            }
            Err(_) => {
                // 极端线程紧张时回退到当前线程收集候选，不触发 panic
                let collected = std::sync::Mutex::new(Vec::new());
                self.controller_candidates.as_ref()(&|candidate| {
                    if let Ok(mut list) = collected.lock() {
                        list.push(candidate);
                    }
                });
                for candidate in collected.into_inner().unwrap_or_default() {
                    let key = discovery_target(&candidate).describe();
                    if let Some(known) = seen.get_mut(&key) {
                        if known.hostname.is_empty() {
                            known.hostname = candidate.hostname.clone();
                        }
                        known.http_port = known.http_port.or(candidate.http_port);
                        if known.source != candidate.source {
                            known.source = "mdns+scan";
                        }
                        continue;
                    }
                    seen.insert(key.clone(), candidate.clone());
                    if let Some(workflow) = busy_workflow_for(&key) {
                        skipped.push(serde_json::json!({
                            "ip": candidate.ip, "telnet_port": candidate.telnet_port, "workflow_id": workflow,
                        }));
                        continue;
                    }
                    if workers.is_empty() {
                        inline_work.push((key, candidate));
                    } else {
                        let _ = work_tx.send((key, candidate));
                    }
                }
            }
        }
        drop(work_tx);
        for (key, candidate) in inline_work {
            if self.is_shutdown_requested() {
                break;
            }
            let busy = DiscoveryBusyTables {
                open_locks: self.target_open_locks.clone(),
                active_jobs: self.active_jobs.clone(),
                uncertain_jobs: self.uncertain_jobs.clone(),
                launching_workflows: self.launching_workflows.clone(),
                short_io_targets: self.short_io_targets.clone(),
            };
            match probe_discovery_candidate(&busy, &candidate, reply_timeout) {
                Err(workflow_id) => {
                    let _ = result_tx.send(ProbeOutcome::Skipped {
                        ip: candidate.ip,
                        telnet_port: candidate.telnet_port,
                        workflow_id,
                    });
                }
                Ok(result) => {
                    let _ = result_tx.send(ProbeOutcome::Done(key, result));
                }
            }
        }
        drop(result_tx);
        for worker in workers {
            let _ = worker.join();
        }
        let candidates: Vec<ControllerCandidate> = seen.values().cloned().collect();
        let mut probed: Vec<(
            ControllerCandidate,
            Result<laser_device::ControllerIdentity, String>,
        )> = Vec::new();
        for item in result_rx {
            match item {
                ProbeOutcome::Done(key, result) => {
                    if let Some(candidate) = seen.get(&key).cloned() {
                        probed.push((candidate, result));
                    }
                }
                ProbeOutcome::Skipped {
                    ip,
                    telnet_port,
                    workflow_id,
                } => skipped.push(serde_json::json!({
                    "ip": ip, "telnet_port": telnet_port, "workflow_id": workflow_id,
                })),
            }
        }
        let mut controllers = Vec::new();
        let mut not_controllers = 0usize;
        for (candidate, result) in probed {
            match result {
                Ok(identity) => controllers.push(serde_json::json!({
                    "ip": candidate.ip,
                    "telnet_port": candidate.telnet_port,
                    "hostname": candidate.hostname,
                    "http_port": candidate.http_port,
                    "source": candidate.source,
                    "firmware": identity.firmware,
                    "state": identity.state,
                    "machine": identity.machine,
                })),
                Err(_) => not_controllers += 1,
            }
        }
        let hint = if !controllers.is_empty() {
            String::new()
        } else if !skipped.is_empty() {
            "找到的雕刻机正在加工，未另开连接打扰；可直接用当前连接".to_owned()
        } else if candidates.is_empty() {
            let subnets: Vec<String> = laser_device::local_lan_ipv4()
                .iter()
                .map(|ip| {
                    let [a, b, c, _] = ip.octets();
                    format!("{a}.{b}.{c}.0/24")
                })
                .collect();
            if subnets.is_empty() {
                "没有找到可用的局域网网卡，也没收到 mDNS 广播：确认电脑已连上和雕刻机相同的网络"
                    .to_owned()
            } else {
                format!(
                    "在 {} 扫描了 23 端口并监听 mDNS 广播，没找到可能的控制器：确认雕刻机已开机、和电脑在同一网段（大网段只扫本机所在的这一段；FluidNC 可开启 $MDNS/Enable=ON，或直接填 IP）",
                    subnets.join("、")
                )
            }
        } else {
            format!(
                "检查了 {} 个地址，没有设备按 GRBL / FluidNC 回应",
                candidates.len()
            )
        };
        serde_json::json!({
            "controllers": controllers,
            "busy": skipped,
            "checked": candidates.len(),
            "not_controllers": not_controllers,
            "hint": hint,
        })
    }

    /// 从请求参数构造连接描述（串口留空时自动选择首个枚举到的系统串口）。
    pub(crate) fn connection_spec_from_request(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<laser_device::ConnectionSpec, String> {
        let mode = object
            .get("connection_mode")
            .or_else(|| object.get("preferred_mode"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(self.settings.default_connection_mode.as_str())
            .to_ascii_lowercase();
        if mode == "serial" {
            let mut port = object
                .get("port")
                .or_else(|| object.get("serial_port"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_owned();
            if port.is_empty() {
                port = (self.serial_port_lister)()
                    .into_iter()
                    .next()
                    .ok_or("未选择串口且未发现任何系统串口，请插入 USB 线并点击刷新")?;
            }
            let port = laser_device::normalize_serial_port(&port);
            let baud = parse_int(
                object.get("baudrate").or_else(|| object.get("baud")),
                "baudrate",
                115_200,
            )
            .map_err(|e| e.to_string())?;
            if !(1200..=4_000_000).contains(&baud) {
                return Err("baudrate 超出合法范围 (1200 ~ 4000000)".into());
            }
            Ok(laser_device::ConnectionSpec::Serial {
                port,
                baud_rate: baud as u32,
            })
        } else {
            let host = object
                .get("network_host")
                .or_else(|| object.get("host"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_ascii_lowercase();
            if host.is_empty() {
                return Err("请填写设备 host/IP".into());
            }
            let port = parse_int(
                object
                    .get("network_telnet_port")
                    .or_else(|| object.get("telnet_port")),
                "network_telnet_port",
                23,
            )
            .map_err(|e| e.to_string())?;
            if !(1..=65535).contains(&port) {
                return Err("network_telnet_port 超出合法范围".into());
            }
            Ok(laser_device::ConnectionSpec::Tcp {
                host,
                port: port as u16,
            })
        }
    }

    /// 握手探测：先用单字节 `?` 探活（另一台设备正在加工时不发 `$$`/`$CD` 以免打扰，连接数已满时直接提示），空闲时发 `$$`/`$CD`/`$I` 读取固件设置（不移动轴、不出光）。
    /// 默认仅探测指定的单一连接方式（绝不静默跨通道打开串口防 DTR 复位或串台）；
    /// 仅当显式传入 `auto_fallback=true` / `allow_fallback=true` 时才在失败后回退尝试另一通道。
    pub(crate) fn probe_connections(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
        retain_session: bool,
    ) -> (serde_json::Value, ConnectionProbeVerdict) {
        if self.is_shutdown_requested() {
            return (
                serde_json::json!({
                    "connected": false,
                    "error_code": "host_shutting_down",
                    "summary": "服务正在关闭，已拒绝建立连接探测",
                    "attempts": [],
                }),
                ConnectionProbeVerdict::Indeterminate { target_key: None },
            );
        }
        let mut verified: Option<laser_device::ConnectionSpec> = None;
        let mut verified_deferred = false;
        let mut verified_session: Option<crate::service::PersistentTargetSession> = None;
        let mut verified_live_status: Option<laser_device::StatusReport> = None;
        let mut top_error_code: Option<&'static str> = None;
        let mut indeterminate_target: Option<String> = None;
        let preferred = object
            .get("connection_mode")
            .or_else(|| object.get("preferred_mode"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(self.settings.default_connection_mode.as_str())
            .to_ascii_lowercase();
        let preferred = if preferred == "serial" {
            "serial"
        } else {
            "network"
        };
        let other = if preferred == "network" {
            "serial"
        } else {
            "network"
        };
        let timeout_secs = parse_float(object.get("network_timeout"), "network_timeout", 3.0)
            .unwrap_or(3.0)
            .clamp(0.5, 10.0);
        let timeout = std::time::Duration::from_secs_f64(timeout_secs);

        let mut attempts = Vec::new();
        let mut selected: Option<&str> = None;
        let mut serial_connected = false;
        let mut network_connected = false;
        let mut firmware_settings: Vec<String> = Vec::new();
        let mut machine_limits = None;
        let mut machine_features = None;
        let mut device_identity = None;
        let mut probed_live = false;
        let mut summary = String::new();

        let allow_fallback = parse_bool(
            object
                .get("auto_fallback")
                .or_else(|| object.get("allow_fallback")),
            false,
        );
        let modes: &[&str] = if allow_fallback {
            &[preferred, other]
        } else {
            std::slice::from_ref(&preferred)
        };

        for (index, &mode) in modes.iter().enumerate() {
            let mut request = object.clone();
            request.insert(
                "connection_mode".into(),
                serde_json::Value::String(mode.to_owned()),
            );
            let spec = match self.connection_spec_from_request(&request) {
                Ok(spec) => spec,
                Err(error) => {
                    // 回退模式参数缺失不算错误，只记录跳过原因
                    attempts.push(serde_json::json!({
                        "mode": mode, "target": "", "connected": false, "laser_mode_ok": false,
                        "summary": format!("{}: {error}", if index == 0 { "参数无效" } else { "未尝试" })
                    }));
                    if index == 0 {
                        summary = format!(
                            "{} 参数无效: {error}",
                            if mode == "network" {
                                "网络"
                            } else {
                                "串口"
                            }
                        );
                    }
                    continue;
                }
            };
            let target = spec.canonical_target_key();
            enum ProbeOpenOutcome {
                Active(String),
                Uncertain(String),
                Busy,
                /// 第三项：是否借用了工作台已有的长连接（而非本次新开）
                Opened(
                    std::sync::Arc<dyn laser_device::DeviceTransport>,
                    ShortIoGuard,
                    bool,
                ),
                OpenFailed(String),
            }
            // 统一锁序：target_open_mutex -> active_jobs -> uncertain_jobs -> short_io_targets；
            // 只读探测绝不剥离 UncertainJob 活句柄，打开连接后登记 ShortIoGuard 即释放打开锁，
            // 既防止并发双开串口/Telnet，又不阻断急停复用在途句柄写 0x18。
            let opened = {
                let open_mutex = target_open_mutex(&self.target_open_locks, &target);
                let _open_guard = open_mutex
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let active_wf = self.active_jobs.lock().ok().and_then(|jobs| {
                    jobs.values()
                        .find(|j| laser_device::targets_match_canonical(&j.target, &target))
                        .map(|j| j.workflow_id.clone())
                });
                if let Some(wf_id) = active_wf {
                    ProbeOpenOutcome::Active(wf_id)
                } else {
                    let uncertain_wf = self.uncertain_jobs.lock().ok().and_then(|uncertain| {
                        uncertain
                            .values()
                            .find(|j| laser_device::targets_match_canonical(&j.target, &target))
                            .map(|j| j.workflow_id.clone())
                    });
                    if let Some(wf_id) = uncertain_wf {
                        ProbeOpenOutcome::Uncertain(wf_id)
                    } else if let Some(wf_id) =
                        bound_launching_workflow_for_target(&self.launching_workflows, &target)
                    {
                        ProbeOpenOutcome::Active(wf_id)
                    } else if has_unbound_launching_workflow(&self.launching_workflows)
                        || crate::jobs::short_io_contains(&self.short_io_targets, &target)
                    {
                        ProbeOpenOutcome::Busy
                    } else if !self.has_custom_transport_factory
                        && let Some(existing) = self.take_persistent_session_matching(&target)
                    {
                        let transport_arc = existing.raw_transport;
                        let guard = register_short_io_target(
                            &self.short_io_targets,
                            &target,
                            transport_arc.clone(),
                        );
                        ProbeOpenOutcome::Opened(transport_arc, guard, true)
                    } else {
                        #[cfg(test)]
                        let open_res = if self.use_factory_in_probe {
                            (self.transport_factory)(&spec)
                        } else {
                            laser_device::open_transport(&spec, timeout)
                        };
                        #[cfg(not(test))]
                        let open_res = laser_device::open_transport(&spec, timeout);
                        match open_res {
                            Ok(t) => {
                                let transport_arc: std::sync::Arc<
                                    dyn laser_device::DeviceTransport,
                                > = std::sync::Arc::from(t);
                                let guard = register_short_io_target(
                                    &self.short_io_targets,
                                    &target,
                                    transport_arc.clone(),
                                );
                                ProbeOpenOutcome::Opened(transport_arc, guard, false)
                            }
                            Err(e) => ProbeOpenOutcome::OpenFailed(e),
                        }
                    }
                }
            };
            let report = match opened {
                ProbeOpenOutcome::Active(wf_id) => {
                    let busy_summary = format!("设备正在执行任务 {wf_id}");
                    attempts.push(serde_json::json!({
                        "mode": mode,
                        "target": target,
                        "connected": true,
                        "laser_mode_ok": true,
                        "summary": busy_summary,
                    }));
                    if mode == "serial" {
                        serial_connected = true;
                    } else {
                        network_connected = true;
                    }
                    selected = Some(mode);
                    summary = busy_summary;
                    indeterminate_target =
                        Some(crate::machine_profiles::connection_target_key(&spec));
                    break;
                }
                ProbeOpenOutcome::Uncertain(wf_id) => {
                    let pending_summary = format!(
                        "设备存在待确认停止的任务 {wf_id}，请先核实硬件停机或按急停后再探测"
                    );
                    attempts.push(serde_json::json!({
                        "mode": mode,
                        "target": target,
                        "connected": false,
                        "laser_mode_ok": false,
                        "summary": pending_summary,
                    }));
                    if index == 0 || summary.is_empty() {
                        summary = pending_summary;
                    }
                    indeterminate_target.get_or_insert_with(|| {
                        crate::machine_profiles::connection_target_key(&spec)
                    });
                    continue;
                }
                ProbeOpenOutcome::Busy => {
                    let busy_summary =
                        format!("设备 {target} 正在执行另一次连接探测或状态查询，请稍后重试");
                    attempts.push(serde_json::json!({
                        "mode": mode,
                        "target": target,
                        "connected": false,
                        "laser_mode_ok": false,
                        "summary": busy_summary,
                    }));
                    if index == 0 || summary.is_empty() {
                        summary = busy_summary;
                    }
                    indeterminate_target.get_or_insert_with(|| {
                        crate::machine_profiles::connection_target_key(&spec)
                    });
                    continue;
                }
                ProbeOpenOutcome::OpenFailed(error) => {
                    let label = if mode == "network" {
                        "网络"
                    } else {
                        "串口"
                    };
                    (
                        laser_device::ProbeReport {
                            mode: spec.mode(),
                            target: target.clone(),
                            connected: false,
                            laser_mode_ok: false,
                            firmware_settings: Vec::new(),
                            machine_limits: None,
                            features: None,
                            identity: None,
                            summary: format!("{label} 连接失败: {error}"),
                        },
                        None,
                        false,
                        None,
                        None,
                    )
                }
                ProbeOpenOutcome::Opened(transport_arc, short_io_guard, reused_session) => {
                    let outcome = laser_device::probe_opened_session_device(
                        &spec,
                        Box::new(transport_arc.clone()) as Box<dyn laser_device::DeviceTransport>,
                        timeout,
                    );
                    let laser_device::SessionProbeOutcome {
                        report,
                        live_status,
                        deferred_handshake,
                        error_code,
                        reusable_transport,
                    } = outcome;
                    let channel_clean = reusable_transport.is_some();
                    drop(reusable_transport);
                    // 非工作台探测（语音 / MCP 的“检查连接”）借用了工作台长连接时，探测成功也要保留并在收尾时归还，
                    // 不能顺手关掉——否则串口目标的掉线检测与实时状态会一直失效到下次重连（r101）
                    let can_keep = (retain_session || reused_session)
                        && channel_clean
                        && report.connected
                        && report.laser_mode_ok;
                    // 若保留长连接，释放 short_io_guard 占位并将底层裸句柄移交给 verified_session；
                    // 否则先释放本地 Arc，再由 short_io_guard 在锁内释放最后一个引用关闭 fd。
                    let kept_raw = if can_keep {
                        drop(short_io_guard);
                        Some(transport_arc)
                    } else {
                        drop(transport_arc);
                        drop(short_io_guard);
                        None
                    };
                    (
                        report,
                        live_status,
                        deferred_handshake,
                        error_code,
                        kept_raw,
                    )
                }
            };
            let (report, live_status, deferred_handshake, attempt_error_code, kept_raw) = report;
            let mut attempt_obj = serde_json::json!({
                "mode": mode,
                "target": report.target,
                "connected": report.connected,
                "laser_mode_ok": report.laser_mode_ok,
                "summary": report.summary,
            });
            if let Some(code) = attempt_error_code
                && let Some(map) = attempt_obj.as_object_mut()
            {
                map.insert("error_code".into(), serde_json::json!(code));
            }
            if deferred_handshake && let Some(map) = attempt_obj.as_object_mut() {
                map.insert("deferred_handshake".into(), serde_json::json!(true));
            }
            attempts.push(attempt_obj);
            if index == 0 || summary.is_empty() {
                summary = report.summary.clone();
                if top_error_code.is_none() {
                    top_error_code = attempt_error_code;
                }
            }
            if report.connected && report.laser_mode_ok {
                let target_key = crate::machine_profiles::connection_target_key(&spec);
                if let Some(ref st) = live_status {
                    self.update_live_machine_status(
                        &target_key,
                        spec.mode(),
                        st.clone(),
                        deferred_handshake,
                    );
                }
                verified = Some(spec.clone());
                verified_deferred = deferred_handshake;
                verified_live_status = live_status;
                verified_session = kept_raw.map(|raw| crate::service::PersistentTargetSession {
                    target_key,
                    canonical_target: target.clone(),
                    raw_transport: raw,
                    deferred_handshake,
                });
                top_error_code = None;
                if mode == "serial" {
                    serial_connected = true;
                } else {
                    network_connected = true;
                }
                selected = Some(mode);
                firmware_settings = report.firmware_settings.clone();
                machine_limits = report.machine_limits.clone();
                machine_features = report.features.clone();
                device_identity = report.identity.clone();
                probed_live = !deferred_handshake;
                summary = report.summary.clone();
                break;
            }
        }
        let connected = serial_connected || network_connected;
        let air_assist_cap = if probed_live {
            machine_features
                .as_ref()
                .map_or(laser_contracts::AirAssistCapability::Unknown, |feat| {
                    feat.air_assist
                })
        } else if connected {
            self.remembered_air_assist(object)
        } else {
            laser_contracts::AirAssistCapability::Unknown
        };
        let soft_limits_enabled = machine_limits
            .as_ref()
            .and_then(|lim| lim.soft_limits_enabled);
        let homing_enabled = machine_limits.as_ref().and_then(|lim| lim.homing_enabled);
        let capabilities = connected.then(|| {
            let explicit_x = crate::generation::parse_optional_work_area_override(
                object.get("work_area_width_mm"),
                "work_area_width_mm",
            )
            .ok()
            .flatten();
            let explicit_y = crate::generation::parse_optional_work_area_override(
                object.get("work_area_height_mm"),
                "work_area_height_mm",
            )
            .ok()
            .flatten();
            let profile_target = verified
                .as_ref()
                .map(crate::machine_profiles::connection_target_key)
                .or_else(|| indeterminate_target.clone())
                .or_else(|| self.resolve_target_key_for_request(object));
            let swap_detected = probed_live
                && verified
                    .as_ref()
                    .zip(device_identity.as_ref())
                    .is_some_and(|(spec, id)| self.is_machine_swap_for_target(spec, id));
            let profile = if swap_detected {
                None
            } else {
                profile_target
                    .as_deref()
                    .and_then(|key| self.machine_profile_for_key(key))
            };
            let manual_x =
                explicit_x.or_else(|| profile.as_ref().and_then(|p| p.manual_travel.x_travel_mm));
            let manual_y =
                explicit_y.or_else(|| profile.as_ref().and_then(|p| p.manual_travel.y_travel_mm));
            let remembered_fw = if probed_live {
                (None, None)
            } else {
                self.remembered_firmware_work_area(object)
            };
            let mut caps = laser_device::build_machine_capabilities(
                manual_x,
                manual_y,
                machine_limits.as_ref(),
                remembered_fw,
                &firmware_settings,
                machine_features.as_ref(),
                device_identity.as_ref(),
            );
            if !probed_live {
                caps.air_assist = air_assist_cap;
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
        let live_status_json = match (&verified, &verified_live_status) {
            (Some(spec), Some(st)) => crate::service::status_report_to_live_json(
                &crate::machine_profiles::connection_target_key(spec),
                spec.mode(),
                st,
                unix_millis().max(1),
                false,
                None,
                verified_deferred,
            ),
            _ => serde_json::Value::Null,
        };
        let mut result = serde_json::json!({
            "preferred_mode": preferred,
            "selected_mode": selected,
            "fallback_used": selected.is_some_and(|m| m != preferred),
            "attempts": attempts,
            "serial_connected": serial_connected,
            "network_connected": network_connected,
            "connected": connected,
            "firmware_settings": firmware_settings,
            "soft_limits_enabled": soft_limits_enabled,
            "homing_enabled": homing_enabled,
            "capabilities": capabilities_json,
            "capabilities_summary": capabilities_summary,
            "identity": device_identity.as_ref().map(|id| serde_json::json!({
                "firmware": id.firmware,
                "version": id.version,
                "machine_name": id.machine_name,
            })),
            "machine_limits": machine_limits.map(|lim| serde_json::json!({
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
            "features": machine_features.map(|feat| serde_json::json!({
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
            "timeout_seconds": timeout_secs,
            "summary": summary,
        });
        if verified_deferred && let Some(map) = result.as_object_mut() {
            map.insert("deferred_handshake".into(), serde_json::json!(true));
        }
        if !live_status_json.is_null()
            && let Some(map) = result.as_object_mut()
        {
            map.insert("live_status".into(), live_status_json);
        }
        if let Some(code) = top_error_code
            && let Some(map) = result.as_object_mut()
        {
            map.insert("error_code".into(), serde_json::json!(code));
        }
        // 不保留会话的调用方只可能拿到借来的工作台长连接：原样放回槽位（目标已不是本进程连接目标时由
        // `store_persistent_session` 拒收并随参数析构关闭）
        let verified_session = if retain_session {
            verified_session
        } else {
            if let Some(session) = verified_session {
                self.store_persistent_session(session);
            }
            None
        };
        let verdict = if let Some(spec) = verified {
            ConnectionProbeVerdict::Connected {
                spec,
                deferred_handshake: verified_deferred,
                session: verified_session,
                identity: device_identity,
            }
        } else if let Some(target_key) = indeterminate_target {
            ConnectionProbeVerdict::Indeterminate {
                target_key: Some(target_key),
            }
        } else {
            ConnectionProbeVerdict::Disconnected
        };
        (result, verdict)
    }

    /// 检查指定规范目标是否存在运行中任务、待确认停机任务或正在启动的任务预约（存在时禁止主动断开或抢开连接）。
    pub(crate) fn target_inflight_workflow(&self, canonical_target: &str) -> Option<String> {
        if let Ok(jobs) = self.active_jobs.lock()
            && let Some(job) = jobs
                .values()
                .find(|j| laser_device::targets_match_canonical(&j.target, canonical_target))
        {
            return Some(job.workflow_id.clone());
        }
        if let Ok(uncertain) = self.uncertain_jobs.lock()
            && let Some(job) = uncertain
                .values()
                .find(|j| laser_device::targets_match_canonical(&j.target, canonical_target))
        {
            return Some(job.workflow_id.clone());
        }
        launching_workflow_for_target(&self.launching_workflows, canonical_target)
    }

    /// 检查指定规范目标上的在途或待确认停机任务是否已明确检出物理/网络断连（`connection_lost`）。
    pub(crate) fn target_inflight_connection_lost(&self, canonical_target: &str) -> bool {
        use std::sync::atomic::Ordering;
        if let Ok(jobs) = self.active_jobs.lock()
            && jobs.values().any(|j| {
                laser_device::targets_match_canonical(&j.target, canonical_target)
                    && j.progress.connection_lost.load(Ordering::Acquire)
            })
        {
            return true;
        }
        if let Ok(uncertain) = self.uncertain_jobs.lock()
            && uncertain.values().any(|j| {
                laser_device::targets_match_canonical(&j.target, canonical_target)
                    && j.connection_lost.load(Ordering::Acquire)
            })
        {
            return true;
        }
        false
    }

    fn busy_target_presence_json(
        &self,
        canonical_target: &str,
        target_key: &str,
    ) -> serde_json::Value {
        if self.target_inflight_connection_lost(canonical_target) {
            let summary = "任务运行或停机确认期间设备连接已中断".to_owned();
            if self.record_laser_connection_lost(target_key, summary.clone()) {
                self.emit_event(LaserEvent {
                    level: LaserEventLevel::Warn,
                    text: format!("激光雕刻机连接已断开：{summary}"),
                    hint: Some(
                        "请先到设备旁确认机器停稳，排除断线原因后重新点击“连接设备”".to_owned(),
                    ),
                    detail: None,
                });
            }
            return serde_json::json!({
                "connected": false,
                "lost": true,
                "busy": true,
                "target_key": target_key,
                "summary": summary,
            });
        }
        serde_json::json!({
            "connected": serde_json::Value::Null,
            "lost": false,
            "busy": true,
            "target_key": target_key,
        })
    }

    fn current_connected_presence_json(&self) -> serde_json::Value {
        match self.connected_target_snapshot() {
            Some(cur) => serde_json::json!({
                "connected": true,
                "lost": false,
                "busy": false,
                "target_key": cur.target_key,
            }),
            None => serde_json::json!({
                "connected": false,
                "lost": false,
                "busy": false,
            }),
        }
    }

    /// 空闲期轻量连接在位巡检：
    /// - 串口模式：仅比对系统串口枚举列表（零端口打开、绝不触发 ESP32 DTR 硬件重启）；
    /// - 网络模式：仅在 `try_lock` 拿到打开锁且无活动/待确认/短连接占用时，用短超时做只读 `?` + `$I` 确认在线，单次失败后复核一次再判掉线（消除单包无线抖动误报）。
    pub(crate) fn check_connected_target_presence(&self) -> serde_json::Value {
        self.check_connected_target_presence_with_retry(std::time::Duration::from_millis(150))
    }

    pub(crate) fn check_connected_target_presence_with_retry(
        &self,
        tcp_retry_delay: std::time::Duration,
    ) -> serde_json::Value {
        if self.is_shutdown_requested() {
            return serde_json::json!({
                "connected": false,
                "lost": false,
                "busy": false,
            });
        }
        let Some(state) = self.connected_target_snapshot() else {
            return serde_json::json!({
                "connected": false,
                "lost": false,
                "busy": false,
            });
        };
        let target_key = state.target_key.clone();
        let Some(spec) = state.spec.as_ref() else {
            return serde_json::json!({
                "connected": true,
                "lost": false,
                "busy": false,
                "target_key": target_key,
            });
        };
        let canonical = spec.canonical_target_key();
        if self.target_inflight_workflow(&canonical).is_some()
            || crate::jobs::short_io_contains(&self.short_io_targets, &canonical)
        {
            return self.busy_target_presence_json(&canonical, &target_key);
        }

        match spec {
            laser_device::ConnectionSpec::Serial { port, .. } => {
                if state.serial_enumerated_at_connect {
                    let expected = laser_device::normalize_serial_port(port);
                    let still_present = (self.serial_port_lister)()
                        .into_iter()
                        .any(|p| laser_device::normalize_serial_port(&p) == expected);
                    if !still_present {
                        let summary = format!("USB 串口 {port} 已拔出或设备已断电");
                        if !self.record_laser_connection_lost(&target_key, summary.clone()) {
                            return self.current_connected_presence_json();
                        }
                        self.emit_event(LaserEvent {
                            level: LaserEventLevel::Warn,
                            text: format!("激光雕刻机连接已断开：{summary}"),
                            hint: Some(
                                "重新插好 USB 线并开机后，在设备连接面板点击“连接设备”".to_owned(),
                            ),
                            detail: None,
                        });
                        return serde_json::json!({
                            "connected": false,
                            "lost": true,
                            "busy": false,
                            "target_key": target_key,
                            "summary": summary,
                        });
                    }
                }
                if let Err(fault) =
                    self.poll_persistent_serial_presence_once(spec, &canonical, &target_key)
                {
                    let (fatal_summary, text, hint) = match fault {
                        SerialPresenceFault::Gate(summary) => (
                            summary.clone(),
                            format!("激光雕刻机门禁未通过，已断开连接：{summary}"),
                            "请确认控制器固件已开启 $32=1 激光模式后重新连接",
                        ),
                        SerialPresenceFault::LinkLost(summary) => (
                            summary.clone(),
                            format!("激光雕刻机连接已断开：{summary}"),
                            "重新插好 USB 线并开机后，在设备连接面板点击“连接设备”",
                        ),
                    };
                    if !self.record_laser_connection_lost(&target_key, fatal_summary.clone()) {
                        return self.current_connected_presence_json();
                    }
                    self.emit_event(LaserEvent {
                        level: LaserEventLevel::Warn,
                        text,
                        hint: Some(hint.to_owned()),
                        detail: None,
                    });
                    return serde_json::json!({
                        "connected": false,
                        "lost": true,
                        "busy": false,
                        "target_key": target_key,
                        "summary": fatal_summary,
                    });
                }
                serde_json::json!({
                    "connected": true,
                    "lost": false,
                    "busy": false,
                    "target_key": target_key,
                    "live_status": self.current_laser_live_status_json(false),
                })
            }
            laser_device::ConnectionSpec::Tcp { .. } => {
                let first = self.probe_tcp_target_presence_once(spec, &canonical, &target_key);
                let lost_reason = match first {
                    TcpPresenceAttempt::Online => {
                        return serde_json::json!({
                            "connected": true,
                            "lost": false,
                            "busy": false,
                            "target_key": target_key,
                            "live_status": self.current_laser_live_status_json(false),
                        });
                    }
                    TcpPresenceAttempt::Busy => {
                        return self.busy_target_presence_json(&canonical, &target_key);
                    }
                    TcpPresenceAttempt::Fatal(reason) => reason,
                    TcpPresenceAttempt::Failed(_) => {
                        if self.is_shutdown_requested() {
                            return serde_json::json!({
                                "connected": false,
                                "lost": false,
                                "busy": false,
                            });
                        }
                        if !tcp_retry_delay.is_zero() {
                            // 复核间隔必须等满：守护线程唤醒很频繁（连接态变化、句柄归还等都会 notify），
                            // 被唤醒只用来及时响应停机或目标切换，其余情况继续等完剩余时长，避免没等够就判定掉线
                            let deadline = std::time::Instant::now()
                                + tcp_retry_delay.min(std::time::Duration::from_secs(3));
                            loop {
                                let seq = self.guardian_wake.current_seq();
                                if self.is_shutdown_requested()
                                    || self
                                        .connected_target_snapshot()
                                        .is_none_or(|cur| cur.target_key != target_key)
                                {
                                    break;
                                }
                                let remaining =
                                    deadline.saturating_duration_since(std::time::Instant::now());
                                if remaining.is_zero() {
                                    break;
                                }
                                self.guardian_wake.wait_timeout_since(seq, Some(remaining));
                            }
                        }
                        if self.is_shutdown_requested() {
                            return serde_json::json!({
                                "connected": false,
                                "lost": false,
                                "busy": false,
                            });
                        }
                        let Some(cur) = self.connected_target_snapshot() else {
                            return self.current_connected_presence_json();
                        };
                        if cur.target_key != target_key {
                            return self.current_connected_presence_json();
                        }
                        match self.probe_tcp_target_presence_once(spec, &canonical, &target_key) {
                            TcpPresenceAttempt::Online => {
                                return serde_json::json!({
                                    "connected": true,
                                    "lost": false,
                                    "busy": false,
                                    "target_key": target_key,
                                    "live_status": self.current_laser_live_status_json(false),
                                });
                            }
                            TcpPresenceAttempt::Busy => {
                                return self.busy_target_presence_json(&canonical, &target_key);
                            }
                            TcpPresenceAttempt::Fatal(reason)
                            | TcpPresenceAttempt::Failed(reason) => reason,
                        }
                    }
                };

                // 若探测期间并发启动了新作业占用，按忙碌未知（或已确认断线）返回而不误标空闲掉线
                if self.target_inflight_workflow(&canonical).is_some() {
                    return self.busy_target_presence_json(&canonical, &target_key);
                }

                let summary = format!("网络连接已断开：{lost_reason}");
                if !self.record_laser_connection_lost(&target_key, summary.clone()) {
                    return self.current_connected_presence_json();
                }
                self.emit_event(LaserEvent {
                    level: LaserEventLevel::Warn,
                    text: format!("激光雕刻机连接已断开：{lost_reason}"),
                    hint: Some(
                        "确认雕刻机已开机且与电脑在同一局域网后，点击“连接设备”重新连接".to_owned(),
                    ),
                    detail: None,
                });
                serde_json::json!({
                    "connected": false,
                    "lost": true,
                    "busy": false,
                    "target_key": target_key,
                    "summary": summary,
                })
            }
        }
    }

    /// 机器忙碌期柔和接入后首次观测到 `<Idle>` 时，在已持有的持久连接上自动补做一次完整 `$$` / `$CD` / `$I` 握手并记下能力。
    /// 返回 `Ok(channel_clean)`；若检出 `$32!=1` 非激光模式门禁失败则返回 `Err(summary)` 供上层断开告警。
    pub(crate) fn finish_deferred_handshake_on_idle(
        &self,
        spec: &laser_device::ConnectionSpec,
        target_key: &str,
        session: &mut crate::service::PersistentTargetSession,
    ) -> Result<bool, String> {
        let (full_report, channel_clean) = laser_device::complete_deferred_handshake(
            spec,
            Box::new(session.raw_transport.clone()),
            std::time::Duration::from_millis(1800),
        );
        if full_report.connected && full_report.laser_mode_ok {
            let limits_json = full_report
                .machine_limits
                .as_ref()
                .and_then(machine_limits_to_json);
            let air_json = air_assist_capability_json(full_report.air_assist_capability());
            // 补握手要读约 2 秒；期间工作台可能已切到另一台机器并记下了它的连接。持连接目标读锁复核“仍是这台”
            // 再写记住的连接：工作台切换先写目标再记连接，读锁保证两者不会交错成“目标是 B、记住的是 A”。
            let still_current = {
                let target = self
                    .laser_connected_target
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let matches = self.is_laser_connected()
                    && target
                        .as_ref()
                        .is_some_and(|cur| cur.target_key == target_key);
                if matches {
                    self.remember_verified_connection_with_capabilities(
                        spec,
                        limits_json.as_ref(),
                        Some(&air_json),
                    );
                    if let Some(ref identity) = full_report.identity {
                        let _ = self.register_machine_on_handshake(spec, identity);
                    }
                }
                matches
            };
            if !still_current {
                // 已不是当前连接目标：不覆盖记住的连接，句柄交回上层后也会因目标不符被槽拒收关闭
                return Ok(false);
            }
            session.deferred_handshake = false;
            self.clear_live_deferred_handshake_flag(target_key);
            return Ok(channel_clean);
        }
        if !full_report.laser_mode_ok && full_report.summary.contains("$32=1") {
            return Err(full_report.summary);
        }
        Ok(channel_clean)
    }

    /// 串口持久长连接上的单字节 `?` 状态巡检：仅当 `persistent_session` 已握有已打开串口句柄时才发 `?` 读取，
    /// 绝不在后台调用 `SerialGrbl::open` 打开未连串口（零 DTR 脉冲）。
    fn poll_persistent_serial_presence_once(
        &self,
        spec: &laser_device::ConnectionSpec,
        canonical: &str,
        target_key: &str,
    ) -> Result<(), SerialPresenceFault> {
        let open_mutex = target_open_mutex(&self.target_open_locks, canonical);
        let Ok(_open_guard) = open_mutex.try_lock() else {
            return Ok(());
        };
        if self.target_inflight_workflow(canonical).is_some()
            || crate::jobs::short_io_contains(&self.short_io_targets, canonical)
        {
            return Ok(());
        }
        let Some(mut session) = self.take_persistent_session_matching(canonical) else {
            return Ok(());
        };
        session.deferred_handshake |= self.is_target_deferred_handshake(target_key);
        let short_io = register_short_io_target(
            &self.short_io_targets,
            canonical,
            session.raw_transport.clone(),
        );
        let poll = laser_device::query_realtime_status_once(
            session.raw_transport.as_ref(),
            std::time::Duration::from_millis(160),
        );
        if session.raw_transport.is_estop_latched() {
            drop(session);
            self.clear_live_machine_status_for_target(target_key);
            drop(short_io);
            return Ok(());
        }
        match poll {
            laser_device::RealtimePollOutcome::Report(report) => {
                self.update_live_machine_status(
                    target_key,
                    "serial",
                    report.clone(),
                    session.deferred_handshake,
                );
                let mut keep = true;
                if session.deferred_handshake && !report.is_non_idle_activity() {
                    match self.finish_deferred_handshake_on_idle(spec, target_key, &mut session) {
                        Ok(clean) => keep = clean,
                        Err(fatal) => {
                            drop(session);
                            self.clear_live_machine_status_for_target(target_key);
                            drop(short_io);
                            return Err(SerialPresenceFault::Gate(fatal));
                        }
                    }
                }
                if keep && !session.raw_transport.is_estop_latched() {
                    self.store_persistent_session(session);
                } else {
                    drop(session);
                    self.clear_live_machine_status_for_target(target_key);
                }
            }
            laser_device::RealtimePollOutcome::Timeout => {
                if !session.raw_transport.is_estop_latched() {
                    self.store_persistent_session(session);
                } else {
                    drop(session);
                    self.clear_live_machine_status_for_target(target_key);
                }
            }
            // 已持有的串口句柄读到 EOF / 写失败即链路已断（端口仍在枚举表里、或连接时未枚举也一样），
            // 不能只丢会话了事而继续报在线；与 TCP 分支一致按掉线处理。
            laser_device::RealtimePollOutcome::Eof { .. } => {
                drop(session);
                self.clear_live_machine_status_for_target(target_key);
                drop(short_io);
                return Err(SerialPresenceFault::LinkLost(
                    "串口被控制器端关闭（读取到 EOF）".to_owned(),
                ));
            }
            laser_device::RealtimePollOutcome::WriteError(err) => {
                drop(session);
                self.clear_live_machine_status_for_target(target_key);
                drop(short_io);
                return Err(SerialPresenceFault::LinkLost(format!(
                    "串口写入失败：{err}"
                )));
            }
        }
        drop(short_io);
        Ok(())
    }

    fn probe_tcp_target_presence_once(
        &self,
        spec: &laser_device::ConnectionSpec,
        canonical: &str,
        target_key: &str,
    ) -> TcpPresenceAttempt {
        // 整个短探活（持久句柄 `?` 或重连 `?`/`$I` + 释放 `short_io_targets`）全程持有 `target_open_mutex`：
        // - 急停 `0x18` 对 `target_open_mutex` 仅 `try_lock` 且无锁借用 `short_io_targets` 通道写出，完全不受影响；
        // - 正常发送 / 走边框 / 单次审批执行会在 `open_mutex.lock()` 平顺等待几十毫秒待探活收尾，绝不会在中途醒来撞上 `short_io_targets` 误报 `409 device_busy` 或烧毁单次 R3 审批。
        let open_mutex = target_open_mutex(&self.target_open_locks, canonical);
        let Ok(_open_guard) = open_mutex.try_lock() else {
            return TcpPresenceAttempt::Busy;
        };
        if self.target_inflight_workflow(canonical).is_some()
            || crate::jobs::short_io_contains(&self.short_io_targets, canonical)
        {
            return TcpPresenceAttempt::Busy;
        }
        let mut had_persistent_session = false;
        if let Some(mut session) = self.take_persistent_session_matching(canonical) {
            had_persistent_session = true;
            session.deferred_handshake |= self.is_target_deferred_handshake(target_key);
            let short_io = register_short_io_target(
                &self.short_io_targets,
                canonical,
                session.raw_transport.clone(),
            );
            let poll = laser_device::query_realtime_status_once(
                session.raw_transport.as_ref(),
                std::time::Duration::from_millis(160),
            );
            if session.raw_transport.is_estop_latched() {
                drop(session);
                self.clear_live_machine_status_for_target(target_key);
                drop(short_io);
            } else if let laser_device::RealtimePollOutcome::Report(report) = poll {
                self.update_live_machine_status(
                    target_key,
                    "network",
                    report.clone(),
                    session.deferred_handshake,
                );
                let mut keep = true;
                if session.deferred_handshake && !report.is_non_idle_activity() {
                    match self.finish_deferred_handshake_on_idle(spec, target_key, &mut session) {
                        Ok(clean) => keep = clean,
                        Err(fatal) => {
                            drop(session);
                            self.clear_live_machine_status_for_target(target_key);
                            drop(short_io);
                            return TcpPresenceAttempt::Fatal(fatal);
                        }
                    }
                }
                if keep && !session.raw_transport.is_estop_latched() {
                    self.store_persistent_session(session);
                } else {
                    let should_clear =
                        session.deferred_handshake || session.raw_transport.is_estop_latched();
                    drop(session);
                    if should_clear {
                        self.clear_live_machine_status_for_target(target_key);
                    }
                }
                drop(short_io);
                return TcpPresenceAttempt::Online;
            } else {
                drop(session);
                drop(short_io);
            }
        }

        let prev_deferred = self.is_target_deferred_handshake(target_key);
        let transport =
            match laser_device::open_transport(spec, std::time::Duration::from_millis(1200)) {
                Ok(transport) => {
                    let arc: std::sync::Arc<dyn laser_device::DeviceTransport> =
                        std::sync::Arc::from(transport);
                    arc
                }
                Err(err) => return TcpPresenceAttempt::Failed(err),
            };
        let short_io =
            register_short_io_target(&self.short_io_targets, canonical, transport.clone());
        match laser_device::query_realtime_status_once(
            transport.as_ref(),
            std::time::Duration::from_millis(100),
        ) {
            laser_device::RealtimePollOutcome::Report(report) => {
                if transport.is_estop_latched() {
                    drop(transport);
                    self.clear_live_machine_status_for_target(target_key);
                    drop(short_io);
                    return TcpPresenceAttempt::Online;
                }
                self.update_live_machine_status(
                    target_key,
                    "network",
                    report.clone(),
                    prev_deferred,
                );
                let mut session = crate::service::PersistentTargetSession {
                    target_key: target_key.to_owned(),
                    canonical_target: canonical.to_owned(),
                    raw_transport: transport,
                    deferred_handshake: prev_deferred,
                };
                let mut keep = !self.has_custom_transport_factory;
                if session.deferred_handshake && !report.is_non_idle_activity() {
                    match self.finish_deferred_handshake_on_idle(spec, target_key, &mut session) {
                        Ok(clean) => keep &= clean,
                        Err(fatal) => {
                            drop(session);
                            self.clear_live_machine_status_for_target(target_key);
                            drop(short_io);
                            return TcpPresenceAttempt::Fatal(fatal);
                        }
                    }
                }
                if keep && !session.raw_transport.is_estop_latched() {
                    self.store_persistent_session(session);
                } else {
                    drop(session);
                }
                drop(short_io);
                return TcpPresenceAttempt::Online;
            }
            // 新开连接尚未收到任何 GRBL 输出就被挂断，是 FluidNC Telnet 槽位已满（最多 4 路）的典型表现
            // （probe.rs 同样据此报 `controller_connection_limit`）：控制器仍在线只是暂时进不去，
            // 按忙碌/未知处理，不能累计成“连续两次失败 → 掉线”。
            // 若本轮刚丢掉了原持久会话（它自己已被对端关闭），无法区分槽位满与掉线，仍按失败走原重试判定。
            laser_device::RealtimePollOutcome::Eof {
                before_grbl_output: true,
            } if !had_persistent_session => {
                drop(transport);
                drop(short_io);
                return TcpPresenceAttempt::Busy;
            }
            laser_device::RealtimePollOutcome::Eof { .. }
            | laser_device::RealtimePollOutcome::WriteError(_) => {
                drop(transport);
                drop(short_io);
                return TcpPresenceAttempt::Failed("控制器关闭了网络连接".to_owned());
            }
            laser_device::RealtimePollOutcome::Timeout => {}
        }

        // 兼容未对裸 `?` 即时响应的行缓冲端点：发送一次只读 `$I` 并排空到终止符后保留连接。
        if transport.write_line("$I").is_err() {
            drop(transport);
            drop(short_io);
            return TcpPresenceAttempt::Failed("发送状态查询失败".to_owned());
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(750);
        let mut identity = laser_device::DeviceIdentity::default();
        let mut saw_status_or_banner = false;
        let mut latest_report = None;
        let mut terminated = false;
        let mut saw_eof = false;
        while std::time::Instant::now() < deadline {
            let rem = deadline
                .saturating_duration_since(std::time::Instant::now())
                .max(std::time::Duration::from_millis(20));
            match transport.read_line_timeout(rem) {
                Ok(Some(line)) => {
                    let trimmed = line.trim();
                    if let Some(rep) = laser_device::parse_status_report(trimmed) {
                        saw_status_or_banner = true;
                        latest_report = Some(rep);
                        continue;
                    }
                    if laser_device::is_reset_banner(trimmed) {
                        saw_status_or_banner = true;
                    }
                    laser_device::parse_device_identity_line(trimmed, &mut identity);
                    if trimmed.starts_with("ALARM:") {
                        saw_status_or_banner = true;
                        continue;
                    }
                    if trimmed.eq_ignore_ascii_case("ok")
                        || trimmed.to_ascii_lowercase().starts_with("error:")
                    {
                        terminated = true;
                        break;
                    }
                }
                Ok(None) => {
                    saw_eof = true;
                    break;
                }
                Err(_) => continue,
            }
        }
        if let Some(rep) = latest_report {
            self.update_live_machine_status(target_key, "network", rep, prev_deferred);
        }
        let online = saw_status_or_banner || !identity.is_empty();
        if online {
            if !self.has_custom_transport_factory
                && terminated
                && !saw_eof
                && !transport.is_estop_latched()
            {
                self.store_persistent_session(crate::service::PersistentTargetSession {
                    target_key: target_key.to_owned(),
                    canonical_target: canonical.to_owned(),
                    raw_transport: transport,
                    deferred_handshake: self.is_target_deferred_handshake(target_key),
                });
            } else {
                let was_latched = transport.is_estop_latched();
                drop(transport);
                if saw_eof || was_latched {
                    self.clear_live_machine_status_for_target(target_key);
                }
            }
            drop(short_io);
            TcpPresenceAttempt::Online
        } else {
            drop(transport);
            drop(short_io);
            TcpPresenceAttempt::Failed("控制器未响应状态查询".to_owned())
        }
    }
}

/// 串口持久句柄探活失败的两类原因：固件门禁不过，或链路本身已断。
enum SerialPresenceFault {
    Gate(String),
    LinkLost(String),
}

enum TcpPresenceAttempt {
    Online,
    Busy,
    Failed(String),
    Fatal(String),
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

/// 终态或发送中的 workflow 不允许再次下发（规格 §8：未确认/已终止任务绝不自动重发）。
#[cfg(windows)]
pub(crate) fn enumerate_system_serial_ports() -> Vec<String> {
    laser_device::available_serial_ports()
}

#[cfg(not(windows))]
pub(crate) fn enumerate_system_serial_ports() -> Vec<String> {
    let mut ports = laser_device::available_serial_ports();
    if let Ok(entries) = std::fs::read_dir("/dev") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("ttyUSB") || name.starts_with("ttyACM") || name.starts_with("cu.") {
                let full = format!("/dev/{name}");
                if !ports.contains(&full) {
                    ports.push(full);
                }
            }
        }
    }
    ports.sort();
    ports
}

/// 局域网候选对应的 Telnet 连接；键一律用 `describe()`（IPv6 带方括号），与任务登记表的目标同格式。
fn discovery_target(candidate: &ControllerCandidate) -> laser_device::ConnectionSpec {
    laser_device::ConnectionSpec::Tcp {
        host: candidate.ip.clone(),
        port: candidate.telnet_port,
    }
}

pub(crate) fn bound_launching_workflow_for_target(
    reservations: &crate::jobs::LaunchReservations,
    canonical_target: &str,
) -> Option<String> {
    let state = reservations.lock().ok()?;
    state
        .active_targets
        .iter()
        .find(|(_, tgt)| laser_device::targets_match_canonical(tgt, canonical_target))
        .map(|(wf_id, _)| wf_id.clone())
}

pub(crate) fn has_unbound_launching_workflow(
    reservations: &crate::jobs::LaunchReservations,
) -> bool {
    let Ok(state) = reservations.lock() else {
        return false;
    };
    state
        .active
        .keys()
        .any(|id| !state.active_targets.contains_key(id))
}

pub(crate) fn launching_workflow_for_target(
    reservations: &crate::jobs::LaunchReservations,
    canonical_target: &str,
) -> Option<String> {
    if let Some(wf_id) = bound_launching_workflow_for_target(reservations, canonical_target) {
        return Some(wf_id);
    }
    let state = reservations.lock().ok()?;
    state
        .active
        .keys()
        .find(|id| !state.active_targets.contains_key(*id))
        .cloned()
}

/// 扫描确认时要避让的占用表（与连接探测、发送、安全动作共用）。
pub(crate) struct DiscoveryBusyTables {
    pub(crate) open_locks: crate::jobs::TargetOpenLocks,
    pub(crate) active_jobs: ActiveJobs,
    pub(crate) uncertain_jobs: crate::jobs::UncertainJobs,
    pub(crate) launching_workflows: crate::jobs::LaunchReservations,
    pub(crate) short_io_targets: crate::jobs::ShortIoTargets,
}

/// 确认一个局域网候选是不是 GRBL / FluidNC。与连接探测同一锁序：持 `target_open_mutex` 复查
/// 活动任务 → 待确认任务 → 短连接占用，都空闲才开连接并登记 `ShortIoGuard`，随即释放打开锁再问询，
/// 杜绝和并发启动的发送或探测双开同一 Telnet 端口。设备被占用时返回 `Err(任务编号 / "probing")`。
pub(crate) fn probe_discovery_candidate(
    busy: &DiscoveryBusyTables,
    candidate: &ControllerCandidate,
    reply_timeout: std::time::Duration,
) -> Result<Result<laser_device::ControllerIdentity, String>, String> {
    let spec = discovery_target(candidate);
    let target = spec.canonical_target_key();
    let (transport, short_io) = {
        let open_mutex = target_open_mutex(&busy.open_locks, &target);
        let _open_guard = open_mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(workflow_id) = busy.active_jobs.lock().ok().and_then(|jobs| {
            jobs.values()
                .find(|j| laser_device::targets_match_canonical(&j.target, &target))
                .map(|j| j.workflow_id.clone())
        }) {
            return Err(workflow_id);
        }
        if let Some(workflow_id) = busy.uncertain_jobs.lock().ok().and_then(|uncertain| {
            uncertain
                .values()
                .find(|j| laser_device::targets_match_canonical(&j.target, &target))
                .map(|j| j.workflow_id.clone())
        }) {
            return Err(workflow_id);
        }
        if let Some(workflow_id) = launching_workflow_for_target(&busy.launching_workflows, &target)
        {
            return Err(workflow_id);
        }
        if crate::jobs::short_io_contains(&busy.short_io_targets, &target) {
            return Err("probing".to_owned());
        }
        let transport: std::sync::Arc<dyn laser_device::DeviceTransport> =
            match laser_device::open_transport(&spec, std::time::Duration::from_millis(800)) {
                Ok(transport) => std::sync::Arc::from(transport),
                Err(error) => return Ok(Err(error)),
            };
        let guard = register_short_io_target(&busy.short_io_targets, &target, transport.clone());
        (transport, guard)
    };
    let identity = laser_device::identify_grbl(transport.as_ref(), reply_timeout)
        .ok_or_else(|| "没有按 GRBL / FluidNC 回应".to_owned());
    // 先放掉本地句柄，再由守卫在占用表锁内释放最后一个引用，fd 关闭先于下一请求通过占位校验
    drop(transport);
    drop(short_io);
    Ok(identity)
}
