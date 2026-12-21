use std::time::{Duration, Instant};

use crate::{
    AirAssistCapability, ConnectionSpec, DeviceConnection, DeviceIdentity, DeviceState,
    DeviceTransport, MachineActivity, MachineFeatures, MachineLimits, RealtimeCommand,
    StatusReport, is_reset_banner, laser_off_on_alarm_warning, open_transport,
    parse_grbl_laser_mode, parse_grbl_settings_limits, parse_grbl_spindle_max, parse_status_report,
};

/// FluidNC Wi-Fi Telnet 超过 4 路并发客户端连接（外加 1 路 USB 串口）被固件立即挂断时的错误码与中文说明。
pub const CONTROLLER_CONNECTION_LIMIT_CODE: &str = "controller_connection_limit";
pub const CONTROLLER_CONNECTION_LIMIT_SUMMARY: &str = "控制器连接数已满（FluidNC Wi-Fi 最多同时连接 4 台设备，外加 1 台 USB 串口），请先断开其他闲置设备后再试";

/// 有效行程缺省值（mm，翼宿 V1.0 默认幅面，与工作台一致）。
pub const DEFAULT_WORK_AREA_MM: f64 = 100.0;

/// 单轴有效行程的取值来源（严格按“手填 → 固件 → 默认 100 mm”顺序）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TravelSource {
    Manual,
    Firmware,
    Default,
}

impl TravelSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Firmware => "firmware",
            Self::Default => "default",
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Manual => "手填",
            Self::Firmware => "固件",
            Self::Default => "默认",
        }
    }
}

/// 单轴有效行程与来源。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EffectiveAxisTravel {
    pub mm: f64,
    pub source: TravelSource,
}

/// 整理后的机器能力摘要（r77）：所有固件字段仅取真实读回值，读不到一律为 `None`（展示为“未知”），不猜。
#[derive(Debug, Clone, PartialEq)]
pub struct MachineCapabilities {
    pub x_travel: EffectiveAxisTravel,
    pub y_travel: EffectiveAxisTravel,
    pub firmware_x_travel_mm: Option<f64>,
    pub firmware_y_travel_mm: Option<f64>,
    pub homing_enabled: Option<bool>,
    pub soft_limits_enabled: Option<bool>,
    pub spindle_max_s: Option<f64>,
    pub laser_mode_enabled: Option<bool>,
    pub firmware_type: Option<String>,
    pub air_assist: AirAssistCapability,
}

fn format_cap_number(value: f64) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    if (rounded.fract()).abs() < 1e-6 {
        format!("{rounded:.0}")
    } else {
        format!("{rounded:.1}")
    }
}

fn format_bool_zh(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "已开启",
        Some(false) => "未开启",
        None => "未知",
    }
}

fn resolve_axis_travel(manual: Option<f64>, firmware: Option<f64>) -> EffectiveAxisTravel {
    if let Some(mm) = manual.filter(|v| v.is_finite() && *v > 0.0) {
        EffectiveAxisTravel {
            mm,
            source: TravelSource::Manual,
        }
    } else if let Some(mm) = firmware.filter(|v| v.is_finite() && *v > 0.0) {
        EffectiveAxisTravel {
            mm,
            source: TravelSource::Firmware,
        }
    } else {
        EffectiveAxisTravel {
            mm: DEFAULT_WORK_AREA_MM,
            source: TravelSource::Default,
        }
    }
}

fn format_firmware_type(
    identity: Option<&DeviceIdentity>,
    features: Option<&MachineFeatures>,
) -> Option<String> {
    if let Some(id) = identity {
        let fw = id
            .firmware
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let ver = id
            .version
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let head = match (fw, ver) {
            (Some(f), Some(v)) if f.contains(v) => Some(f.to_owned()),
            (Some(f), Some(v)) => Some(format!("{f} {v}")),
            (Some(f), None) => Some(f.to_owned()),
            (None, Some(v)) => Some(v.to_owned()),
            (None, None) => None,
        };
        if head.is_some() {
            return head;
        }
    }
    features.map(|_| "FluidNC".to_owned())
}

/// 根据本次探测结果与可选手填/记住行程整理机器能力摘要。
///
/// - 有效行程按“手填 → 固件 → 默认 100 mm”逐轴取值并标明来源；
/// - 回零（`$22` / `$CD`）、软限位（`$20` / `$CD`）、S 上限（`$30`）、激光模式（`$32`）、固件类型
///   仅以固件真实读回值为准，读不到一律保留 `None`（文案写“未知”）。
#[allow(clippy::too_many_arguments)]
pub fn build_machine_capabilities(
    manual_x_mm: Option<f64>,
    manual_y_mm: Option<f64>,
    firmware_limits: Option<&MachineLimits>,
    remembered_firmware_travel: (Option<f64>, Option<f64>),
    firmware_settings: &[String],
    features: Option<&MachineFeatures>,
    identity: Option<&DeviceIdentity>,
) -> MachineCapabilities {
    let fw_x = firmware_limits
        .and_then(|l| l.x_travel_mm)
        .or(remembered_firmware_travel.0)
        .filter(|v| v.is_finite() && *v > 0.0);
    let fw_y = firmware_limits
        .and_then(|l| l.y_travel_mm)
        .or(remembered_firmware_travel.1)
        .filter(|v| v.is_finite() && *v > 0.0);
    MachineCapabilities {
        x_travel: resolve_axis_travel(manual_x_mm, fw_x),
        y_travel: resolve_axis_travel(manual_y_mm, fw_y),
        firmware_x_travel_mm: fw_x,
        firmware_y_travel_mm: fw_y,
        homing_enabled: firmware_limits.and_then(|l| l.homing_enabled),
        soft_limits_enabled: firmware_limits.and_then(|l| l.soft_limits_enabled),
        spindle_max_s: parse_grbl_spindle_max(firmware_settings),
        laser_mode_enabled: parse_grbl_laser_mode(firmware_settings),
        firmware_type: format_firmware_type(identity, features),
        air_assist: features.map_or(AirAssistCapability::Unknown, |f| f.air_assist),
    }
}

impl MachineCapabilities {
    pub fn homing_label(&self) -> &'static str {
        format_bool_zh(self.homing_enabled)
    }

    pub fn soft_limits_label(&self) -> &'static str {
        format_bool_zh(self.soft_limits_enabled)
    }

    pub fn laser_mode_label(&self) -> &'static str {
        format_bool_zh(self.laser_mode_enabled)
    }

    pub fn spindle_max_s_label(&self) -> String {
        self.spindle_max_s
            .map(format_cap_number)
            .unwrap_or_else(|| "未知".to_owned())
    }

    pub fn firmware_type_label(&self) -> &str {
        self.firmware_type.as_deref().unwrap_or("未知")
    }

    pub fn air_assist_label(&self) -> &'static str {
        self.air_assist.label_zh()
    }

    /// 供语音播报与 AI 直接复述的一句中文能力摘要。
    pub fn summary_zh(&self) -> String {
        let travel = if self.x_travel.source == self.y_travel.source {
            format!(
                "有效行程 {}×{} mm（{}）",
                format_cap_number(self.x_travel.mm),
                format_cap_number(self.y_travel.mm),
                self.x_travel.source.label_zh()
            )
        } else {
            format!(
                "有效行程 X {} mm（{}）、Y {} mm（{}）",
                format_cap_number(self.x_travel.mm),
                self.x_travel.source.label_zh(),
                format_cap_number(self.y_travel.mm),
                self.y_travel.source.label_zh()
            )
        };
        format!(
            "{travel}，回零{}，软限位{}，S 上限{}，激光模式{}，固件{}",
            self.homing_label(),
            self.soft_limits_label(),
            self.spindle_max_s_label(),
            self.laser_mode_label(),
            self.firmware_type_label(),
        )
    }
}

/// 握手探测报告：只发 `$$` / `$CD` / `$I` 读取固件设置与身份，不移动轴、不出光。
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeReport {
    pub mode: &'static str,
    pub target: String,
    pub connected: bool,
    pub laser_mode_ok: bool,
    pub firmware_settings: Vec<String>,
    pub machine_limits: Option<MachineLimits>,
    pub features: Option<MachineFeatures>,
    pub identity: Option<DeviceIdentity>,
    pub summary: String,
}

impl ProbeReport {
    pub fn air_assist_capability(&self) -> AirAssistCapability {
        self.features
            .as_ref()
            .map_or(AirAssistCapability::Unknown, |f| f.air_assist)
    }
}

/// 进程内枚举系统可用串口名（Windows 直接通过 Win32 SetupAPI / 注册表读取，不拉起外部终端子进程，也不打开串口句柄）。
pub fn available_serial_ports() -> Vec<String> {
    let mut ports: Vec<String> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|info| info.port_name)
        .filter(|name| !name.trim().is_empty())
        .collect();
    ports.sort();
    ports.dedup();
    ports
}

/// 打开连接并执行有界握手，返回人类可读的探测报告。
pub fn probe_device(spec: &ConnectionSpec, timeout: Duration) -> ProbeReport {
    let target = spec.describe();
    let mode = spec.mode();
    let label = if mode == "network" {
        "网络"
    } else {
        "串口"
    };
    let transport = match open_transport(spec, timeout) {
        Ok(t) => t,
        Err(error) => {
            return ProbeReport {
                mode,
                target,
                connected: false,
                laser_mode_ok: false,
                firmware_settings: Vec::new(),
                machine_limits: None,
                features: None,
                identity: None,
                summary: format!("{label} 连接失败: {error}"),
            };
        }
    };
    probe_opened_device(spec, transport, timeout)
}

/// 单字节实时 `?` 状态探测结果（不占用固件顺序 G-code 行队列，不产生 `ok`）。
#[derive(Debug, Clone, PartialEq)]
pub enum RealtimePollOutcome {
    Report(StatusReport),
    /// 对端关闭了连接；`before_grbl_output` 为 `true` 表示尚未返回任何 GRBL 横幅或 `<...>` 状态即被挂断（如 FluidNC Telnet 连接槽位已满）。
    Eof {
        before_grbl_output: bool,
    },
    Timeout,
    WriteError(String),
}

/// 在已打开的传输通道上发送一次单字节 `?` 并等待 `<...>` 状态报告。
pub fn query_realtime_status_once(
    transport: &dyn DeviceTransport,
    timeout: Duration,
) -> RealtimePollOutcome {
    if let Err(err) = transport.write_realtime(RealtimeCommand::StatusQuery) {
        if transport.is_peer_closed() {
            return RealtimePollOutcome::Eof {
                before_grbl_output: true,
            };
        }
        return RealtimePollOutcome::WriteError(err);
    }
    let started = Instant::now();
    let mut saw_grbl_output = false;
    while started.elapsed() < timeout {
        let rem = timeout
            .saturating_sub(started.elapsed())
            .max(Duration::from_millis(15));
        match transport.read_line_timeout(rem) {
            Ok(Some(line)) => {
                if let Some(report) = parse_status_report(&line) {
                    return RealtimePollOutcome::Report(report);
                }
                if is_reset_banner(&line) {
                    saw_grbl_output = true;
                }
            }
            Ok(None) => {
                return RealtimePollOutcome::Eof {
                    before_grbl_output: !saw_grbl_output,
                };
            }
            Err(_) => continue,
        }
    }
    RealtimePollOutcome::Timeout
}

/// 面向工作台持久长连接的接入探测结果（r101）：
/// - 先用单字节 `?` 探活：若控制器立即关闭 TCP（连接数已满）直接报 `controller_connection_limit`；
/// - 若另一台设备正在加工 / 点动 / 回零 / 暂停 / SD 脱机运行，跳过 `$$` / `$CD` / `$I` 顺序指令避免打扰，
///   置 `deferred_handshake = true` 并保留连接同步实时状态，待空闲时由后台补齐固件参数；
/// - 若机器空闲则完成完整 `$$` / `$CD` / `$I` 握手，仅在顺序信道排空干净时交回 `reusable_transport`。
pub struct SessionProbeOutcome {
    pub report: ProbeReport,
    pub live_status: Option<StatusReport>,
    pub deferred_handshake: bool,
    pub error_code: Option<&'static str>,
    pub reusable_transport: Option<Box<dyn DeviceTransport>>,
}

fn run_full_handshake_on_device<T: DeviceTransport>(
    spec: &ConnectionSpec,
    device: &mut DeviceConnection<T>,
    timeout: Duration,
) -> Result<ProbeReport, String> {
    let target = spec.describe();
    let mode = spec.mode();
    let label = if mode == "network" {
        "网络"
    } else {
        "串口"
    };
    let settings = device.handshake_with_deadline(timeout)?;
    let fallback_limits = parse_grbl_settings_limits(&settings);
    // FluidNC：再读 $CD 拿 YAML 配置（宏、急停引脚、planner_blocks 等）；仅旧 GRBL 回 error:3 时静默跳过
    let (yaml_limits, features) = match device.fetch_fluidnc_config(timeout) {
        Ok(Some((limits, features))) => {
            device.features = Some(features.clone());
            (Some(limits), Some(features))
        }
        Ok(None) => (None, None),
        Err(error) => {
            let alarm = device.state() == DeviceState::Alarm;
            return Ok(ProbeReport {
                mode,
                target: target.clone(),
                connected: alarm,
                laser_mode_ok: false,
                firmware_settings: Vec::new(),
                machine_limits: None,
                features: None,
                identity: None,
                summary: if alarm {
                    format!("已连接 {target}，但读取 $CD 时触发报警: {error}")
                } else {
                    format!("{target} 读取 $CD 异常: {error}")
                },
            });
        }
    };
    let identity = device.query_identity(timeout);
    match device.state() {
        DeviceState::Ready => {}
        DeviceState::Alarm => {
            return Ok(ProbeReport {
                mode,
                target: target.clone(),
                connected: true,
                laser_mode_ok: false,
                firmware_settings: Vec::new(),
                machine_limits: None,
                features: None,
                identity,
                summary: format!("已连接 {target}，但读取 $I 时触发报警，请先排查并解锁"),
            });
        }
        DeviceState::Lost => {
            return Ok(ProbeReport {
                mode,
                target: target.clone(),
                connected: false,
                laser_mode_ok: false,
                firmware_settings: Vec::new(),
                machine_limits: None,
                features: None,
                identity: None,
                summary: format!("{target} 读取 $I 时控制器复位，握手未完成"),
            });
        }
        DeviceState::Disconnected | DeviceState::Hold => {
            return Ok(ProbeReport {
                mode,
                target: target.clone(),
                connected: false,
                laser_mode_ok: false,
                firmware_settings: Vec::new(),
                machine_limits: None,
                features: None,
                identity: None,
                summary: format!("{target} 读取 $I 时连接断开，握手未完成"),
            });
        }
    }
    let mut merged_limits = fallback_limits;
    if let Some(l) = yaml_limits {
        merged_limits.merge_prefer(&l);
    }
    let limits = (merged_limits != MachineLimits::default()).then_some(merged_limits);
    let mut summary = format!("{label} 握手成功 ({target})，固件 $32=1 激光模式就绪");
    if device.reports_buffer_state() == Some(false) {
        summary.push_str("；$10 未开启缓冲汇报（建议设 $10=3），发送窗口保持保守值（串口 127 字节，网络 FluidNC 不超过 256 字节）");
    }
    if let Some(f) = &features {
        if f.has_after_unlock_macro || f.has_after_homing_macro {
            summary.push_str("；配置了解锁/回零后自动宏，解锁与回零将等待宏执行完毕");
        }
        if f.must_home {
            summary.push_str("；start.must_home=true，上电后必须先回零");
        }
        if let Some(warning) = laser_off_on_alarm_warning(f) {
            summary.push('；');
            summary.push_str(warning);
        }
        if f.verbose_errors_disabled {
            summary.push_str("；config.yaml 关掉了 verbose_errors：固件报错不再附原因，遇到新错误码只能看到编号，建议改回 verbose_errors: true");
        }
    }
    Ok(ProbeReport {
        mode,
        target,
        connected: true,
        laser_mode_ok: true,
        firmware_settings: settings,
        machine_limits: limits,
        features,
        identity,
        summary,
    })
}

/// 在机器从忙碌回到 `<Idle>` 后，复用已持有的持久连接补做一次完整 `$$` / `$CD` / `$I` 握手，并返回顺序信道是否仍然干净可继续复用。
pub fn complete_deferred_handshake(
    spec: &ConnectionSpec,
    transport: Box<dyn DeviceTransport>,
    timeout: Duration,
) -> (ProbeReport, bool) {
    let target = spec.describe();
    let mode = spec.mode();
    let mut device = DeviceConnection::new(transport);
    match run_full_handshake_on_device(spec, &mut device, timeout) {
        Ok(report) => {
            let clean = report.connected && device.is_channel_clean_for_reuse();
            (report, clean)
        }
        Err(error) => {
            let alarm = device.state() == DeviceState::Alarm;
            let report = ProbeReport {
                mode,
                target: target.clone(),
                connected: alarm,
                laser_mode_ok: false,
                firmware_settings: Vec::new(),
                machine_limits: None,
                features: None,
                identity: None,
                summary: if alarm {
                    format!("已连接 {target}，但 {error}")
                } else {
                    format!("{target} 无 GRBL 响应: {error}")
                },
            };
            let clean = report.connected && device.is_channel_clean_for_reuse();
            (report, clean)
        }
    }
}

/// 对已打开的传输通道执行有界握手与 `$CD` 探测，便于上层在释放设备打开锁后再执行耗时 I/O。
pub fn probe_opened_device(
    spec: &ConnectionSpec,
    transport: Box<dyn DeviceTransport>,
    timeout: Duration,
) -> ProbeReport {
    complete_deferred_handshake(spec, transport, timeout).0
}

/// 面向工作台持久会话的柔和接入探测（支持多设备同连同一台激光控制器）。
pub fn probe_opened_session_device(
    spec: &ConnectionSpec,
    transport: Box<dyn DeviceTransport>,
    timeout: Duration,
) -> SessionProbeOutcome {
    let target = spec.describe();
    let mode = spec.mode();
    let label = if mode == "network" {
        "网络"
    } else {
        "串口"
    };
    let precheck_budget = Duration::from_millis(160).min(timeout);
    let initial_status = match query_realtime_status_once(transport.as_ref(), precheck_budget) {
        RealtimePollOutcome::WriteError(err) => {
            return SessionProbeOutcome {
                report: ProbeReport {
                    mode,
                    target: target.clone(),
                    connected: false,
                    laser_mode_ok: false,
                    firmware_settings: Vec::new(),
                    machine_limits: None,
                    features: None,
                    identity: None,
                    summary: format!("{label} 连接已断开 ({target}): {err}"),
                },
                live_status: None,
                deferred_handshake: false,
                error_code: None,
                reusable_transport: None,
            };
        }
        RealtimePollOutcome::Eof { before_grbl_output } => {
            let is_tcp_limit = matches!(spec, ConnectionSpec::Tcp { .. }) && before_grbl_output;
            return SessionProbeOutcome {
                report: ProbeReport {
                    mode,
                    target: target.clone(),
                    connected: false,
                    laser_mode_ok: false,
                    firmware_settings: Vec::new(),
                    machine_limits: None,
                    features: None,
                    identity: None,
                    summary: if is_tcp_limit {
                        format!("{CONTROLLER_CONNECTION_LIMIT_SUMMARY} ({target})")
                    } else {
                        format!("{label} 连接被对端关闭 ({target})")
                    },
                },
                live_status: None,
                deferred_handshake: false,
                error_code: is_tcp_limit.then_some(CONTROLLER_CONNECTION_LIMIT_CODE),
                reusable_transport: None,
            };
        }
        RealtimePollOutcome::Report(status) if status.is_busy_or_held() => {
            let desc = status.describe_activity_zh();
            return SessionProbeOutcome {
                report: ProbeReport {
                    mode,
                    target: target.clone(),
                    connected: true,
                    laser_mode_ok: true,
                    firmware_settings: Vec::new(),
                    machine_limits: None,
                    features: None,
                    identity: None,
                    summary: format!("{label} 已接入 ({target})，激光机{desc}，已开启实时状态同步"),
                },
                live_status: Some(status),
                deferred_handshake: true,
                error_code: None,
                reusable_transport: Some(transport),
            };
        }
        RealtimePollOutcome::Report(status) => Some(status),
        RealtimePollOutcome::Timeout => None,
    };

    let mut device = DeviceConnection::new(transport);
    match run_full_handshake_on_device(spec, &mut device, timeout) {
        Ok(report) => {
            let live_status = (device.state() == DeviceState::Ready)
                .then_some(initial_status)
                .flatten();
            let reusable = (report.connected && device.is_channel_clean_for_reuse())
                .then_some(device.transport);
            SessionProbeOutcome {
                report,
                live_status,
                deferred_handshake: false,
                error_code: None,
                reusable_transport: reusable,
            }
        }
        Err(error) => {
            if error.to_ascii_lowercase().contains("error:8")
                && let RealtimePollOutcome::Report(status) =
                    query_realtime_status_once(&device.transport, Duration::from_millis(160))
            {
                if status.is_busy_or_held() {
                    let desc = status.describe_activity_zh();
                    return SessionProbeOutcome {
                        report: ProbeReport {
                            mode,
                            target: target.clone(),
                            connected: true,
                            laser_mode_ok: true,
                            firmware_settings: Vec::new(),
                            machine_limits: None,
                            features: None,
                            identity: None,
                            summary: format!(
                                "{label} 已接入 ({target})，激光机{desc}，已开启实时状态同步"
                            ),
                        },
                        live_status: Some(status),
                        deferred_handshake: true,
                        error_code: None,
                        reusable_transport: device
                            .is_channel_clean_for_reuse()
                            .then_some(device.transport),
                    };
                }
                if status.activity == MachineActivity::Alarm {
                    return SessionProbeOutcome {
                        report: ProbeReport {
                            mode,
                            target: target.clone(),
                            connected: true,
                            laser_mode_ok: false,
                            firmware_settings: Vec::new(),
                            machine_limits: None,
                            features: None,
                            identity: None,
                            summary: format!("已连接 {target}，控制器处于报警锁定 ({error})"),
                        },
                        live_status: Some(status),
                        deferred_handshake: false,
                        error_code: None,
                        reusable_transport: device
                            .is_channel_clean_for_reuse()
                            .then_some(device.transport),
                    };
                }
            }
            let alarm = device.state() == DeviceState::Alarm
                || initial_status
                    .as_ref()
                    .is_some_and(|s| s.activity == MachineActivity::Alarm);
            let report = ProbeReport {
                mode,
                target: target.clone(),
                connected: alarm,
                laser_mode_ok: false,
                firmware_settings: Vec::new(),
                machine_limits: None,
                features: None,
                identity: None,
                summary: if alarm {
                    format!("已连接 {target}，但 {error}")
                } else {
                    format!("{target} 无 GRBL 响应: {error}")
                },
            };
            let reusable = (report.connected && device.is_channel_clean_for_reuse())
                .then_some(device.transport);
            SessionProbeOutcome {
                report,
                live_status: initial_status,
                deferred_handshake: false,
                error_code: None,
                reusable_transport: reusable,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SerialGrbl;

    #[test]
    fn serial_open_on_missing_port_reports_error_and_probe_says_not_connected() {
        let bogus = if cfg!(windows) {
            "COM254"
        } else {
            "/dev/ttyMOSS_NOT_EXIST"
        };
        assert!(SerialGrbl::open(bogus, 115_200).is_err());
        assert!(SerialGrbl::open("", 115_200).is_err());
        let report = probe_device(
            &ConnectionSpec::Serial {
                port: bogus.into(),
                baud_rate: 115_200,
            },
            Duration::from_millis(500),
        );
        assert_eq!(report.mode, "serial");
        assert!(!report.connected);
        assert!(
            report.summary.contains("串口 连接失败"),
            "{}",
            report.summary
        );
    }

    #[test]
    fn tcp_probe_handshakes_with_loopback_grbl_and_rejects_spindle_mode() {
        use std::io::{BufRead, BufReader, Write};
        for (laser_mode, expect_ok) in [(1, true), (0, false)] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                if let Ok((stream, _)) = listener.accept() {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut writer = stream;
                    let mut line = String::new();
                    while reader.read_line(&mut line).is_ok() && !line.is_empty() {
                        match line.trim() {
                            "$$" => {
                                let _ = write!(writer, "$0=10\r\n$32={laser_mode}\r\nok\r\n");
                            }
                            "$CD" | "$I" => {
                                let _ = write!(writer, "error:3\r\n");
                            }
                            _ => {
                                let _ = write!(writer, "ok\r\n");
                            }
                        }
                        line.clear();
                    }
                }
            });
            let report = probe_device(
                &ConnectionSpec::Tcp {
                    host: "127.0.0.1".into(),
                    port,
                },
                Duration::from_secs(2),
            );
            assert_eq!(report.mode, "network");
            assert_eq!(report.laser_mode_ok, expect_ok, "{}", report.summary);
            if expect_ok {
                assert!(report.connected);
                assert!(report.firmware_settings.iter().any(|l| l == "$32=1"));
            } else {
                assert!(report.summary.contains("$32=1"), "{}", report.summary);
            }
        }
        // 无监听端口：连接失败而非挂起
        let dead = probe_device(
            &ConnectionSpec::Tcp {
                host: "127.0.0.1".into(),
                port: 1,
            },
            Duration::from_millis(500),
        );
        assert!(!dead.connected);
        assert!(dead.summary.contains("连接失败"), "{}", dead.summary);
    }

    #[test]
    fn probe_reads_cd_after_handshake_and_reports_features() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut writer = stream;
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok() && !line.is_empty() {
                    match line.trim() {
                        "$$" => {
                            let _ = write!(writer, "$10=1\r\n$30=1000\r\n$32=1\r\nok\r\n");
                        }
                        "$CD" => {
                            let _ = write!(
                                writer,
                                "macros:\r\n  after_unlock: G0 X0\r\naxes:\r\n  x:\r\n    max_travel_mm: 100\r\nok\r\n"
                            );
                        }
                        _ => {
                            let _ = write!(writer, "ok\r\n");
                        }
                    }
                    line.clear();
                }
            }
        });
        let report = probe_device(
            &ConnectionSpec::Tcp {
                host: "127.0.0.1".into(),
                port,
            },
            Duration::from_secs(2),
        );
        assert!(report.connected, "{}", report.summary);
        let f = report.features.expect("features from $CD");
        assert!(f.has_after_unlock_macro);
        assert_eq!(report.machine_limits.unwrap().x_travel_mm, Some(100.0));
        assert!(report.summary.contains("$10"), "{}", report.summary);
        assert!(report.summary.contains("自动宏"), "{}", report.summary);
    }

    #[test]
    fn probe_reads_dollar_i_identity_for_fluidnc_and_grbl() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut writer = stream;
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok() && !line.is_empty() {
                    match line.trim() {
                        "$$" => {
                            let _ = write!(writer, "$20=1\r\n$22=1\r\n$23=3\r\n$32=1\r\nok\r\n");
                        }
                        "$CD" => {
                            let _ = write!(
                                writer,
                                "axes:\r\n  x:\r\n    max_travel_mm: 300\r\n    soft_limits: true\r\n  y:\r\n    max_travel_mm: 200\r\n    soft_limits: true\r\nok\r\n"
                            );
                        }
                        "$I" => {
                            let _ = write!(
                                writer,
                                "[VER:4.1 FluidNC v4.1.1 (esp32-wifi) :g1234]\r\n[MSG:Machine: Yisu-3020]\r\nok\r\n"
                            );
                        }
                        _ => {
                            let _ = write!(writer, "ok\r\n");
                        }
                    }
                    line.clear();
                }
            }
        });
        let report = probe_device(
            &ConnectionSpec::Tcp {
                host: "127.0.0.1".into(),
                port,
            },
            Duration::from_secs(2),
        );
        assert!(report.connected, "{}", report.summary);
        assert_eq!(
            report.identity,
            Some(DeviceIdentity {
                firmware: Some("FluidNC".into()),
                version: Some("v4.1.1".into()),
                machine_name: Some("Yisu-3020".into()),
            })
        );
        let lim = report.machine_limits.expect("limits");
        assert_eq!(lim.soft_limits_enabled, Some(true));
        assert_eq!(lim.homing_dir_mask, Some(3));
    }

    #[test]
    fn machine_capabilities_resolve_sources_and_unknown_fields() {
        let limits = MachineLimits {
            x_travel_mm: Some(300.0),
            y_travel_mm: Some(200.0),
            homing_enabled: Some(true),
            soft_limits_enabled: Some(false),
            ..Default::default()
        };
        let settings = vec![
            "$20=0".into(),
            "$22=1".into(),
            "$30=1000".into(),
            "$32=1".into(),
        ];
        let identity = DeviceIdentity {
            firmware: Some("FluidNC".into()),
            version: Some("v4.1.1".into()),
            machine_name: Some("Yisu-3020".into()),
        };
        let full = build_machine_capabilities(
            Some(250.0),
            None,
            Some(&limits),
            (None, None),
            &settings,
            None,
            Some(&identity),
        );
        assert_eq!(full.x_travel.mm, 250.0);
        assert_eq!(full.x_travel.source, TravelSource::Manual);
        assert_eq!(full.y_travel.mm, 200.0);
        assert_eq!(full.y_travel.source, TravelSource::Firmware);
        assert_eq!(full.spindle_max_s, Some(1000.0));
        assert_eq!(full.laser_mode_enabled, Some(true));
        assert_eq!(full.firmware_type.as_deref(), Some("FluidNC v4.1.1"));
        let summary = full.summary_zh();
        assert!(
            summary.contains("有效行程 X 250 mm（手填）、Y 200 mm（固件）"),
            "{summary}"
        );
        assert!(summary.contains("回零已开启"), "{summary}");
        assert!(summary.contains("软限位未开启"), "{summary}");
        assert!(summary.contains("S 上限1000"), "{summary}");
        assert!(summary.contains("激光模式已开启"), "{summary}");
        assert!(summary.contains("固件FluidNC v4.1.1"), "{summary}");

        // 固件未报行程与各项设置时：行程回退默认 100 mm，其余全部写“未知”，绝不猜
        let empty = build_machine_capabilities(None, None, None, (None, None), &[], None, None);
        assert_eq!(empty.x_travel.mm, DEFAULT_WORK_AREA_MM);
        assert_eq!(empty.x_travel.source, TravelSource::Default);
        assert_eq!(empty.y_travel.mm, DEFAULT_WORK_AREA_MM);
        assert_eq!(empty.y_travel.source, TravelSource::Default);
        assert_eq!(empty.homing_label(), "未知");
        assert_eq!(empty.soft_limits_label(), "未知");
        assert_eq!(empty.spindle_max_s_label(), "未知");
        assert_eq!(empty.laser_mode_label(), "未知");
        assert_eq!(empty.firmware_type_label(), "未知");
        let empty_summary = empty.summary_zh();
        assert!(
            empty_summary.contains("有效行程 100×100 mm（默认）"),
            "{empty_summary}"
        );
        assert!(empty_summary.contains("回零未知"), "{empty_summary}");
        assert!(empty_summary.contains("软限位未知"), "{empty_summary}");
        assert!(empty_summary.contains("S 上限未知"), "{empty_summary}");
        assert!(empty_summary.contains("激光模式未知"), "{empty_summary}");
        assert!(empty_summary.contains("固件未知"), "{empty_summary}");
        assert_eq!(empty.air_assist, AirAssistCapability::Unknown);
        assert_eq!(empty.air_assist_label(), "未知");
    }

    #[test]
    fn probe_air_assist_capability_consistent_for_fluidnc_and_grbl() {
        use crate::AirAssistCommand;
        use std::io::{BufRead, BufReader, Write};
        for (cd_reply, expected) in [
            (
                "coolant:\r\n  flood_pin: gpio.22\r\nok\r\n",
                AirAssistCapability::Present {
                    command: AirAssistCommand::M8,
                },
            ),
            (
                "coolant:\r\n  mist_pin: gpio.23\r\nok\r\n",
                AirAssistCapability::Present {
                    command: AirAssistCommand::M7,
                },
            ),
            (
                "coolant:\r\n  flood_pin: NO_PIN\r\nok\r\n",
                AirAssistCapability::Absent,
            ),
            ("error:3\r\n", AirAssistCapability::Unknown),
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let cd = cd_reply.to_owned();
            std::thread::spawn(move || {
                if let Ok((stream, _)) = listener.accept() {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut writer = stream;
                    let mut line = String::new();
                    while reader.read_line(&mut line).is_ok() && !line.is_empty() {
                        match line.trim() {
                            "$$" => {
                                let _ = write!(writer, "$30=1000\r\n$32=1\r\nok\r\n");
                            }
                            "$CD" => {
                                let _ = write!(writer, "{cd}");
                            }
                            _ => {
                                let _ = write!(writer, "ok\r\n");
                            }
                        }
                        line.clear();
                    }
                }
            });
            let report = probe_device(
                &ConnectionSpec::Tcp {
                    host: "127.0.0.1".into(),
                    port,
                },
                Duration::from_secs(2),
            );
            assert!(report.connected, "{}", report.summary);
            assert_eq!(report.air_assist_capability(), expected);
            let caps = build_machine_capabilities(
                None,
                None,
                report.machine_limits.as_ref(),
                (None, None),
                &report.firmware_settings,
                report.features.as_ref(),
                report.identity.as_ref(),
            );
            assert_eq!(caps.air_assist, expected);
        }
    }

    #[test]
    fn session_probe_handles_busy_controller_without_sequential_commands_and_detects_connection_limit()
     {
        use crate::FakeGrbl;

        // 1) 另一台设备正在加工（Run）：只发单字节 `?`，零顺序指令打扰，立即接入并返回实时状态 + 可复用句柄
        let busy_fake = FakeGrbl::new([
            "Grbl 3.7 [FluidNC v3.7.8 (wifi) '$' for help]".to_owned(),
            "<Run|MPos:25.400,12.100,0.000|FS:1500,800>".to_owned(),
        ]);
        let spec = ConnectionSpec::Tcp {
            host: "127.0.0.1".into(),
            port: 23,
        };
        let outcome = probe_opened_session_device(
            &spec,
            Box::new(busy_fake.clone()),
            Duration::from_millis(600),
        );
        assert!(outcome.report.connected);
        assert!(outcome.report.laser_mode_ok);
        assert!(outcome.deferred_handshake);
        assert!(outcome.error_code.is_none());
        assert!(outcome.reusable_transport.is_some());
        assert_eq!(
            busy_fake.lines(),
            Vec::<String>::new(),
            "控制器忙碌期间绝不能发送 $$ / $CD / $I 干扰正在运行的雕刻"
        );
        assert_eq!(busy_fake.realtime(), vec![b'?']);
        let live = outcome.live_status.expect("live status");
        assert_eq!(live.state, "Run");
        assert_eq!(live.feed_rate, Some(1500.0));
        assert_eq!(live.spindle_speed, Some(800.0));

        // 2) 第 5 台 Wi-Fi 客户端接入被 FluidNC Telnet 立即挂断（EOF）：报 controller_connection_limit
        let full_fake = FakeGrbl::new(Vec::<String>::new());
        let limit_out =
            probe_opened_session_device(&spec, Box::new(full_fake), Duration::from_millis(500));
        assert!(!limit_out.report.connected);
        assert_eq!(limit_out.error_code, Some(CONTROLLER_CONNECTION_LIMIT_CODE));
        assert!(
            limit_out.report.summary.contains("控制器连接数已满"),
            "{}",
            limit_out.report.summary
        );
        assert!(limit_out.reusable_transport.is_none());

        // 2b) 真实回环 TCP：对端 accept 后未读任何字节直接丢弃连接（Windows 上发 `?` 后读端收到 WSAECONNRESET 10054），
        // 必须同样识别为 controller_connection_limit，绝不能把 RST 当成读超时吞掉
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let dropper = std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                drop(stream);
            }
        });
        let tcp_spec = ConnectionSpec::Tcp {
            host: "127.0.0.1".into(),
            port,
        };
        let tcp_transport =
            crate::open_transport(&tcp_spec, Duration::from_secs(1)).expect("connect loopback");
        let tcp_limit_out =
            probe_opened_session_device(&tcp_spec, tcp_transport, Duration::from_millis(500));
        let _ = dropper.join();
        assert!(
            !tcp_limit_out.report.connected,
            "{}",
            tcp_limit_out.report.summary
        );
        assert_eq!(
            tcp_limit_out.error_code,
            Some(CONTROLLER_CONNECTION_LIMIT_CODE),
            "{}",
            tcp_limit_out.report.summary
        );
        assert!(
            tcp_limit_out.report.summary.contains("控制器连接数已满"),
            "{}",
            tcp_limit_out.report.summary
        );
        assert!(tcp_limit_out.reusable_transport.is_none());

        // 3) 首次 `?` 超时进入 `$$` 握手，握手收到 ALARM:1 + error:8（无终止 ok，信道变脏）且复查 `?` 为 Alarm：
        // 报告 connected=true 提示报警，但绝不把脏顺序信道作为 reusable_transport 交回长连接槽位
        struct InitialPollTimeoutThenDirtyError8 {
            inner: FakeGrbl,
            polls: std::sync::atomic::AtomicUsize,
        }
        impl crate::DeviceTransport for InitialPollTimeoutThenDirtyError8 {
            fn write_line(&self, line: &str) -> Result<(), String> {
                self.inner.write_line(line)
            }
            fn write_realtime(&self, cmd: crate::RealtimeCommand) -> Result<(), String> {
                if cmd == crate::RealtimeCommand::StatusQuery {
                    self.polls.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                }
                self.inner.write_realtime(cmd)
            }
            fn read_line(&self) -> Result<Option<String>, String> {
                self.inner.read_line()
            }
            fn read_line_timeout(&self, _timeout: Duration) -> Result<Option<String>, String> {
                let poll_count = self.polls.load(std::sync::atomic::Ordering::Acquire);
                if poll_count == 1 && self.inner.lines().is_empty() {
                    return Err("timeout".into());
                }
                if poll_count >= 2 {
                    return Ok(Some("<Alarm|MPos:0.000,0.000,0.000|FS:0,0>".to_owned()));
                }
                self.inner.read_line()
            }
        }
        let dirty_fake = FakeGrbl::new(["$30=1000", "ALARM:1", "error:8"].map(str::to_owned));
        let dirty_out = probe_opened_session_device(
            &spec,
            Box::new(InitialPollTimeoutThenDirtyError8 {
                inner: dirty_fake,
                polls: std::sync::atomic::AtomicUsize::new(0),
            }),
            Duration::from_millis(500),
        );
        assert!(dirty_out.report.connected);
        assert!(!dirty_out.report.laser_mode_ok);
        assert!(
            dirty_out.reusable_transport.is_none(),
            "error:8 分支若顺序信道已脏（曾收到 ALARM 且缺终止 ok），严禁交回 reusable_transport"
        );
    }

    #[test]
    fn probe_fails_handshake_when_dollar_i_encounters_eof_reset_or_async_alarm() {
        use crate::FakeGrbl;

        let spec = ConnectionSpec::Tcp {
            host: "127.0.0.1".into(),
            port: 23,
        };

        // 1) $$ 与 $CD 成功，但 $I 阶段对端关闭连接（EOF）：必须报 connected=false、laser_mode_ok=false、不可复用
        let eof_during_id =
            FakeGrbl::new(["$30=1000", "$32=1", "ok", "error:3"].map(str::to_owned));
        let (eof_rep, eof_clean) =
            complete_deferred_handshake(&spec, Box::new(eof_during_id), Duration::from_millis(300));
        assert!(!eof_rep.connected, "{}", eof_rep.summary);
        assert!(!eof_rep.laser_mode_ok, "{}", eof_rep.summary);
        assert!(!eof_clean);

        // 2) $$ 与 $CD 成功，但 $I 阶段收到复位横幅（Lost）：必须报 connected=false、laser_mode_ok=false、不可复用
        let reset_during_id = FakeGrbl::new(
            [
                "$30=1000",
                "$32=1",
                "ok",
                "error:3",
                "Grbl 3.7 [FluidNC v3.7.8 '$' for help]",
            ]
            .map(str::to_owned),
        );
        let (reset_rep, reset_clean) = complete_deferred_handshake(
            &spec,
            Box::new(reset_during_id),
            Duration::from_millis(300),
        );
        assert!(!reset_rep.connected, "{}", reset_rep.summary);
        assert!(!reset_rep.laser_mode_ok, "{}", reset_rep.summary);
        assert!(!reset_clean);

        // 3) $$ 与 $CD 成功，但 $I 阶段收到异步 ALARM:1（即使随后带 [VER:...] 与 ok）：connected=true 但 laser_mode_ok=false
        struct IdleFirstThenQueue {
            inner: FakeGrbl,
            polled: std::sync::atomic::AtomicBool,
        }
        impl crate::DeviceTransport for IdleFirstThenQueue {
            fn write_line(&self, line: &str) -> Result<(), String> {
                self.inner.write_line(line)
            }
            fn write_realtime(&self, cmd: crate::RealtimeCommand) -> Result<(), String> {
                self.inner.write_realtime(cmd)
            }
            fn read_line(&self) -> Result<Option<String>, String> {
                match self.inner.read_line()? {
                    Some(line) => Ok(Some(line)),
                    None => {
                        std::thread::sleep(Duration::from_millis(15));
                        Err("timeout".into())
                    }
                }
            }
            fn read_line_timeout(&self, _timeout: Duration) -> Result<Option<String>, String> {
                if !self.polled.swap(true, std::sync::atomic::Ordering::AcqRel) {
                    return Ok(Some("<Idle|MPos:0,0,0>".to_owned()));
                }
                self.read_line()
            }
        }
        let alarm_ok_out = probe_opened_session_device(
            &spec,
            Box::new(IdleFirstThenQueue {
                inner: FakeGrbl::new(
                    [
                        "$30=1000",
                        "$32=1",
                        "ok",
                        "error:3",
                        "ALARM:1",
                        "[VER:3.7 FluidNC v3.7.17:]",
                        "ok",
                    ]
                    .map(str::to_owned),
                ),
                polled: std::sync::atomic::AtomicBool::new(false),
            }),
            Duration::from_millis(200),
        );
        assert!(alarm_ok_out.report.connected);
        assert!(
            !alarm_ok_out.report.laser_mode_ok,
            "$I 期间触发异步 ALARM 时不得报告 laser_mode_ok=true: {}",
            alarm_ok_out.report.summary
        );
        assert!(alarm_ok_out.report.identity.is_some());
        assert!(
            alarm_ok_out.live_status.is_none(),
            "$I 期间触发 ALARM 后不得保留握手前过期的 <Idle> 实时状态快照"
        );

        // 4) $I 阶段收到 ALARM:1 且未收到终止 ok（超时未排空）：laser_mode_ok=false 且严禁交回 reusable_transport
        let alarm_dirty_out = probe_opened_session_device(
            &spec,
            Box::new(IdleFirstThenQueue {
                inner: FakeGrbl::new(
                    ["$30=1000", "$32=1", "ok", "error:3", "ALARM:1"].map(str::to_owned),
                ),
                polled: std::sync::atomic::AtomicBool::new(false),
            }),
            Duration::from_millis(120),
        );
        assert!(alarm_dirty_out.report.connected);
        assert!(!alarm_dirty_out.report.laser_mode_ok);
        assert!(alarm_dirty_out.reusable_transport.is_none());

        // 5) 旧固件对 $I 仅静默超时（未断连、无复位、无报警）：握手仍成功，但因顺序信道未排空不交回 reusable_transport
        let silent_id_out = probe_opened_session_device(
            &spec,
            Box::new(IdleFirstThenQueue {
                inner: FakeGrbl::new(["$30=1000", "$32=1", "ok", "error:3"].map(str::to_owned)),
                polled: std::sync::atomic::AtomicBool::new(false),
            }),
            Duration::from_millis(120),
        );
        assert!(silent_id_out.report.connected);
        assert!(silent_id_out.report.laser_mode_ok);
        assert!(silent_id_out.reusable_transport.is_none());

        // 6) $I 主窗口刚超时后，迟到的正常 `[VER:...]` + `ok` 在 120ms 排空窗口内到达：不得误判为控制器复位（Lost），且排空后通道干净可复用
        struct LateDollarIdentityDrain {
            inner: FakeGrbl,
            saw_dollar_i: std::sync::atomic::AtomicBool,
            drain_phase: std::sync::atomic::AtomicBool,
        }
        impl crate::DeviceTransport for LateDollarIdentityDrain {
            fn write_line(&self, line: &str) -> Result<(), String> {
                if line == "$I" {
                    self.saw_dollar_i
                        .store(true, std::sync::atomic::Ordering::Release);
                }
                self.inner.write_line(line)
            }
            fn write_realtime(&self, cmd: crate::RealtimeCommand) -> Result<(), String> {
                self.inner.write_realtime(cmd)
            }
            fn read_line(&self) -> Result<Option<String>, String> {
                // drain_until_terminator 调用 read_line()：此时才吐出迟到的 `[VER:...]` 与终止 `ok`
                if self.saw_dollar_i.load(std::sync::atomic::Ordering::Acquire) {
                    self.drain_phase
                        .store(true, std::sync::atomic::Ordering::Release);
                }
                self.inner.read_line()
            }
            fn read_line_timeout(&self, wait: Duration) -> Result<Option<String>, String> {
                if self.saw_dollar_i.load(std::sync::atomic::Ordering::Acquire)
                    && !self.drain_phase.load(std::sync::atomic::Ordering::Acquire)
                {
                    std::thread::sleep(wait.min(Duration::from_millis(45)));
                    return Err("timeout".into());
                }
                self.inner.read_line()
            }
        }
        let (late_ver_rep, late_ver_clean) = complete_deferred_handshake(
            &spec,
            Box::new(LateDollarIdentityDrain {
                inner: FakeGrbl::new(
                    [
                        "$30=1000",
                        "$32=1",
                        "ok",
                        "error:3",
                        "[VER:3.7 FluidNC v3.7.17:]",
                        "ok",
                    ]
                    .map(str::to_owned),
                ),
                saw_dollar_i: std::sync::atomic::AtomicBool::new(false),
                drain_phase: std::sync::atomic::AtomicBool::new(false),
            }),
            Duration::from_millis(40),
        );
        assert!(
            late_ver_rep.connected && late_ver_rep.laser_mode_ok,
            "排空窗口内收到的 $I `[VER:...]` 应视为正常身份响应而非控制器复位: {}",
            late_ver_rep.summary
        );
        assert!(late_ver_rep.identity.is_some());
        assert!(
            late_ver_clean,
            "排空窗口内已收齐 $I 的终止 ok 时顺序信道应保持干净可复用"
        );
    }
}
