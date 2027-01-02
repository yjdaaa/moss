use super::*;

pub(super) fn wait_status_report<T: DeviceTransport>(
    device: &DeviceConnection<T>,
    timeout: Duration,
) -> Option<String> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        match device.transport.read_line() {
            Ok(Some(line)) if line.starts_with('<') => return Some(line),
            Ok(Some(_)) => continue,
            Ok(None) => return None,
            Err(_) => {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
    None
}

/// 兼容只需要信道结果的调用方。发送前明确拒绝也可能留下干净信道。
pub fn execute_laser_safe_action_reporting_channel(
    args: &LaserSafeActionArgs,
    opener: &TransportOpener,
    allowed: &dyn Fn() -> bool,
    cancel: Option<&laser_device::CancellationToken>,
    dispatched: Option<&std::sync::atomic::AtomicBool>,
    channel_clean: Option<&std::sync::atomic::AtomicBool>,
) -> ToolCallResult {
    if let Some(flag) = channel_clean {
        flag.store(false, std::sync::atomic::Ordering::Release);
    }
    let mut report = ActionChannelReport::default();
    let result =
        execute_laser_safe_action_observed(args, opener, allowed, cancel, dispatched, &mut report);
    if let Some(flag) = channel_clean {
        flag.store(report.clean, std::sync::atomic::Ordering::Release);
    }
    result
}

#[derive(Default)]
pub struct ActionChannelReport {
    pub clean: bool,
    pub rejected_status: Option<laser_device::StatusReport>,
}

pub(super) fn check_before_dispatch(
    device: &DeviceConnection<Box<dyn DeviceTransport>>,
    action: &str,
    target: &str,
    guarded: bool,
    allowed: &dyn Fn() -> bool,
    cancel: Option<&laser_device::CancellationToken>,
    channel: &mut ActionChannelReport,
) -> Result<(), ToolCallResult> {
    let rejection = if action == "home" && device.travel_limits.homing_enabled == Some(false) {
        ToolCallResult::with_detail(
            false,
            format!("固件未开启回零（$22=0），已拒绝机械回零 ({target})"),
            "homing_disabled",
        )
    } else if action == "unlock" && guarded {
        let report = match require_alarm(device.transport.as_ref(), cancel) {
            Ok(report) => report,
            Err(reason) => {
                // 新报警是明确的固件通知，不是失步，保留已有实时状态。
                channel.clean = matches!(reason, AlarmFailure::NewAlarm)
                    && device.is_channel_clean_for_reuse()
                    && !device.transport.is_peer_closed();
                return Err(changed(reason.message()));
            }
        };
        // 查询期间授权或急停纪元可能变化。allowed 也负责把纪元变化写入取消位。
        let permitted = allowed();
        if cancel.is_some_and(laser_device::CancellationToken::is_cancelled)
            || device.transport.is_estop_latched()
        {
            return Err(changed("操作已取消"));
        }
        let reason = if !permitted {
            "操作授权已失效，请重新确认"
        } else if report.sd.is_some() {
            "机器正在执行存储卡任务，请到机器旁核对"
        } else if report.state != "Alarm" {
            "机器当前没有报警"
        } else {
            return Ok(());
        };
        channel.rejected_status = Some(report);
        changed(reason)
    } else {
        return Ok(());
    };
    channel.clean = device.is_channel_clean_for_reuse() && !device.transport.is_peer_closed();
    Err(rejection)
}

fn changed(reason: &str) -> ToolCallResult {
    ToolCallResult::with_detail(false, format!("{reason}，未发送解锁指令"), "state_changed")
}

enum AlarmFailure {
    NewAlarm,
    Dirty,
    Cancelled,
    Disconnected,
    Timeout,
}

impl AlarmFailure {
    fn message(&self) -> &'static str {
        match self {
            Self::NewAlarm => "机器刚刚又报了警，请重新核对",
            Self::Dirty => "机器返回的状态无法核实，请重新连接",
            Self::Cancelled => "操作已取消",
            Self::Disconnected => "与机器的连接已中断，请重新连接",
            Self::Timeout => "机器没有及时回应，请检查连接",
        }
    }
}

/// 两个阶段都可跳过普通异步说明（None）。复位、错误与新报警必须先于通用方括号匹配。
fn classify_alarm_line(line: &str) -> Result<Option<laser_device::StatusReport>, AlarmFailure> {
    let line = line.trim();
    if laser_device::is_reset_banner(line)
        || line.starts_with("[MSG:ERR:")
        || line.starts_with("[MSG:FATAL:")
    {
        return Err(AlarmFailure::Dirty);
    }
    if line.starts_with("[MSG:INFO: ALARM:")
        || line
            .strip_prefix("ALARM:")
            .is_some_and(|code| !code.is_empty() && code.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(AlarmFailure::NewAlarm);
    }
    if line.is_empty() || line.starts_with('[') {
        return Ok(None);
    }
    laser_device::parse_status_report(line)
        .map(Some)
        .ok_or(AlarmFailure::Dirty)
}

/// 仅用于带凭证的解锁。排空与查询各限制行数，共用截止时间。
fn require_alarm(
    transport: &dyn DeviceTransport,
    cancel: Option<&laser_device::CancellationToken>,
) -> Result<laser_device::StatusReport, AlarmFailure> {
    const LIMIT: usize = 16;
    const QUIET: Duration = Duration::from_millis(3);
    let deadline = Instant::now() + Duration::from_millis(800);
    let remaining = || {
        if cancel.is_some_and(laser_device::CancellationToken::is_cancelled)
            || transport.is_estop_latched()
        {
            return Err(AlarmFailure::Cancelled);
        }
        if transport.is_peer_closed() {
            return Err(AlarmFailure::Disconnected);
        }
        deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(AlarmFailure::Timeout)
    };

    for n in 1..=LIMIT {
        let timeout = remaining()?.min(QUIET);
        let start = Instant::now();
        let result = transport.read_line_timeout(timeout);
        let waited = start.elapsed();
        match result {
            Ok(Some(line)) => {
                classify_alarm_line(&line)?;
            }
            Ok(None) => return Err(AlarmFailure::Disconnected),
            Err(_) => break,
        }
        // Windows 串口可能等到下一次主动上报才返回。该行仍须分类，但无需再等一次。
        if waited > QUIET {
            break;
        }
        if n == LIMIT {
            return Err(AlarmFailure::Dirty);
        }
    }

    remaining()?;
    transport
        .write_realtime(RealtimeCommand::StatusQuery)
        .map_err(|_| AlarmFailure::Disconnected)?;
    let mut skipped = 0;
    while skipped < LIMIT {
        match transport.read_line_timeout(remaining()?) {
            Ok(Some(line)) => {
                remaining()?;
                if let Some(report) = classify_alarm_line(&line)? {
                    return Ok(report);
                }
                skipped += 1;
            }
            Ok(None) => return Err(AlarmFailure::Disconnected),
            Err(_) => std::thread::yield_now(),
        }
    }
    Err(AlarmFailure::Dirty)
}
