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
        let report = require_alarm(device.transport.as_ref(), cancel)?;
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

/// 仅用于带凭证的解锁。排空旧状态与查询共用截止时间，持续上报或顺序信道有杂音时拒绝。
fn require_alarm(
    transport: &dyn DeviceTransport,
    cancel: Option<&laser_device::CancellationToken>,
) -> Result<laser_device::StatusReport, ToolCallResult> {
    let deadline = Instant::now() + Duration::from_millis(800);
    let remaining = || deadline.saturating_duration_since(Instant::now());
    let cancelled = || {
        cancel.is_some_and(laser_device::CancellationToken::is_cancelled)
            || transport.is_estop_latched()
    };
    let disconnected = || changed("与机器的连接已中断，请重新连接");
    let timeout = || changed("机器没有及时回应，请检查连接");
    let dirty = || changed("机器返回的状态无法核实，请重新连接");
    let mut drained = 0;
    loop {
        if cancelled() {
            return Err(changed("操作已取消"));
        }
        if drained >= 16 || remaining().is_zero() {
            return Err(dirty());
        }
        match transport.read_line_timeout(remaining().min(Duration::from_millis(3))) {
            Ok(Some(line)) if laser_device::parse_status_report(&line).is_some() => drained += 1,
            Ok(Some(_)) => return Err(dirty()),
            Ok(None) => return Err(disconnected()),
            Err(_) if transport.is_peer_closed() => return Err(disconnected()),
            Err(_) => break,
        }
    }
    if cancelled() {
        return Err(changed("操作已取消"));
    }
    if remaining().is_zero() {
        return Err(timeout());
    }
    transport
        .write_realtime(RealtimeCommand::StatusQuery)
        .map_err(|_| disconnected())?;
    while !remaining().is_zero() {
        if cancelled() {
            return Err(changed("操作已取消"));
        }
        match transport.read_line_timeout(remaining()) {
            Ok(Some(line)) => {
                if remaining().is_zero() {
                    return Err(timeout());
                }
                if transport.is_peer_closed() {
                    return Err(disconnected());
                }
                return laser_device::parse_status_report(&line).ok_or_else(dirty);
            }
            Ok(None) => return Err(disconnected()),
            Err(_) if transport.is_peer_closed() => return Err(disconnected()),
            Err(_) => std::thread::yield_now(),
        }
    }
    Err(timeout())
}
