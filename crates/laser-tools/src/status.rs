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

/// 只限红条解锁。查询会阻塞，返回后必须再检查授权、急停纪元与取消位。
pub(super) fn require_alarm(
    transport: &dyn DeviceTransport,
    allowed: &dyn Fn() -> bool,
    cancel: Option<&laser_device::CancellationToken>,
) -> Result<(), ToolCallResult> {
    use laser_device::RealtimePollOutcome::*;
    let outcome = laser_device::query_realtime_status_once(transport, Duration::from_millis(800));
    let reason = match outcome {
        Report(report) if report.state == "Alarm" && report.sd.is_none() => {
            if allowed() && !cancel.is_some_and(laser_device::CancellationToken::is_cancelled) {
                return Ok(());
            }
            "操作已取消或授权已失效"
        }
        Report(_) => "机器已不在可解锁的报警状态",
        Timeout => "机器未在限时内返回状态",
        Eof { .. } | WriteError(_) => "无法读取机器状态，请检查连接",
    };
    Err(ToolCallResult::with_detail(
        false,
        format!("{reason}，未解除报警"),
        "state_changed",
    ))
}
