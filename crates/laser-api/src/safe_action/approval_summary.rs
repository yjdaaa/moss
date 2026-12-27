use super::*;

impl ApiService {
    /// 严格模式下 R3 倍率提高动作在创建审批前的绑定（2026-11-27，技术书 r73）：
    /// 必须命中正在运行的任务才创建审批，写入 `override_job_id` 与该任务的连接参数；
    /// 审批被桌面批准重放时，仍由 `handle_safe_action_with_override_job` 按执行当刻状态重新校验。
    pub(crate) fn bind_live_override_for_approval(
        &self,
        args: &laser_contracts::LaserSafeActionArgs,
        object: &mut serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), Vec<u8>> {
        let refuse = |message: String, code: &str| {
            http_json(
                400,
                failure(message, Some(serde_json::json!({"error_code": code}))),
            )
        };
        let host_opt = args
            .host
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                object
                    .get("network_host")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
            });
        let port_opt = args
            .port
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                object
                    .get("serial_port")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
            });
        let telnet_port = args.telnet_port.or_else(|| {
            object
                .get("network_telnet_port")
                .and_then(|v| v.as_i64())
                .and_then(|n| i32::try_from(n).ok())
        });
        let baudrate = args.baudrate.or_else(|| {
            object
                .get("baud")
                .and_then(|v| v.as_i64())
                .and_then(|n| i32::try_from(n).ok())
        });
        let mode_hint = args
            .connection_mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let active_mode_field_present = match mode_hint.as_deref() {
            Some("network") => host_opt.is_some(),
            Some("serial") => port_opt.is_some(),
            _ => host_opt.is_some() || port_opt.is_some(),
        };
        let explicit_spec = if active_mode_field_present {
            match laser_tools::resolve_connection_spec(
                port_opt,
                host_opt,
                baudrate,
                telnet_port,
                args.connection_mode.as_deref(),
            ) {
                Ok(spec) => Some(spec),
                Err(error) => return Err(refuse(error, "invalid_override_target")),
            }
        } else {
            None
        };
        let running_jobs: Vec<std::sync::Arc<ActiveJob>> = {
            let Ok(jobs) = self.active_jobs.lock() else {
                return Err(refuse(
                    "无法读取正在运行的设备任务，倍率未发送".to_owned(),
                    "no_active_job",
                ));
            };
            jobs.values()
                .filter(|j| !j.cancel.is_cancelled())
                .cloned()
                .collect()
        };
        if running_jobs.is_empty() {
            return Err(refuse(
                "当前没有正在运行的加工任务，倍率调节仅在加工运行中可用（未向设备发送）".to_owned(),
                "no_active_job",
            ));
        }
        let selected = if let Some(spec) = explicit_spec.as_ref() {
            let Some(job) = running_jobs
                .into_iter()
                .find(|j| spec.matches_target(&j.target))
            else {
                return Err(refuse(
                    format!(
                        "指定的设备（{}）没有正在运行的加工任务，倍率未发送，请检查目标设备",
                        spec.describe()
                    ),
                    "override_target_mismatch",
                ));
            };
            job
        } else if running_jobs.len() > 1 {
            return Err(refuse(
                "存在多个正在运行的设备任务，请指定要调节倍率的设备目标".to_owned(),
                "override_target_ambiguous",
            ));
        } else {
            running_jobs
                .into_iter()
                .next()
                .expect("non-empty running_jobs")
        };
        object.insert(
            "override_job_id".into(),
            serde_json::json!(selected.workflow_id),
        );
        let has_target = ["port", "serial_port", "network_host", "host"]
            .iter()
            .any(|key| {
                object
                    .get(*key)
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| !v.trim().is_empty())
            });
        if !has_target {
            match &selected.spec {
                Some(laser_device::ConnectionSpec::Tcp { host, port }) => {
                    object.insert("connection_mode".into(), serde_json::json!("network"));
                    object.insert("host".into(), serde_json::json!(host));
                    object.insert("telnet_port".into(), serde_json::json!(port));
                }
                Some(laser_device::ConnectionSpec::Serial { port, baud_rate }) => {
                    object.insert("connection_mode".into(), serde_json::json!("serial"));
                    object.insert("port".into(), serde_json::json!(port));
                    object.insert("baudrate".into(), serde_json::json!(baud_rate));
                }
                None => {}
            }
        }
        Ok(())
    }
}

pub(crate) fn safe_action_approval_summary(
    action: &str,
    facts: &serde_json::Map<String, serde_json::Value>,
) -> String {
    let label = match action {
        "unlock" => "解锁 $X",
        "home" => "回原点 $H",
        "set_origin" => "设置工作原点",
        "absolute_move" => "移动到绝对坐标",
        "relative_move" => "相对移动",
        "resume" => "继续走边框",
        other if other.contains("plus") || other.contains('+') => "提高进给或功率倍率",
        _ => "设备动作",
    };
    let coords: Vec<String> = ["x", "y", "z", "feed_rate", "power"]
        .iter()
        .filter_map(|key| facts.get(*key).map(|value| format!("{key}={value}")))
        .collect();
    if coords.is_empty() {
        format!("安全动作：{label}（{action}）")
    } else {
        format!("安全动作：{label}（{action}）；{}", coords.join("，"))
    }
}

pub(crate) fn framing_approval_summary(
    facts: &serde_json::Map<String, serde_json::Value>,
) -> String {
    let value = |key: &str, default: &str| {
        facts
            .get(key)
            .map(|v| v.to_string())
            .unwrap_or_else(|| default.to_owned())
    };
    let shape = facts
        .get("outline")
        .and_then(|v| v.as_array())
        .map_or("外接矩形".to_owned(), |points| {
            format!("沿图形外轮廓 {} 个点", points.len())
        });
    format!(
        "走边框（{shape}）：X {}..{}，Y {}..{} mm；速度 {}，功率 {}",
        value("min_x", "0"),
        value("max_x", "100"),
        value("min_y", "0"),
        value("max_y", "100"),
        value("feed_rate", "2000"),
        value("power", "0（不出光）"),
    )
}

/// 安全动作请求里显式给出的连接目标（与活动作业的 `target` 同一写法）；没给或解析不了为 `None`。
pub(crate) fn explicit_safe_action_target(
    args: &laser_contracts::LaserSafeActionArgs,
) -> Option<String> {
    let has_host = args.host.as_deref().is_some_and(|s| !s.trim().is_empty());
    let has_port = args.port.as_deref().is_some_and(|s| !s.trim().is_empty());
    if !has_host && !has_port {
        return None;
    }
    laser_tools::resolve_connection_spec(
        args.port.as_deref(),
        args.host.as_deref(),
        args.baudrate,
        args.telnet_port,
        args.connection_mode.as_deref(),
    )
    .ok()
    .map(|spec| spec.canonical_target_key())
}

pub(crate) fn apply_spec_to_safe_action(
    args: &mut laser_contracts::LaserSafeActionArgs,
    spec: &laser_device::ConnectionSpec,
) {
    let connection = match spec.clone() {
        laser_device::ConnectionSpec::Tcp { host, port } => {
            laser_contracts::ApprovalConnection::Network { host, port }
        }
        laser_device::ConnectionSpec::Serial { port, baud_rate } => {
            laser_contracts::ApprovalConnection::Serial { port, baud_rate }
        }
    };
    apply_connection_to_safe_action(args, &connection);
}

/// 用已确定的连接参数（审批保存的，或后端当前连着的）覆盖请求中的连接字段。
pub(crate) fn apply_connection_to_safe_action(
    args: &mut laser_contracts::LaserSafeActionArgs,
    connection: &laser_contracts::ApprovalConnection,
) {
    args.connection_mode = Some(connection.mode().to_owned());
    match connection {
        laser_contracts::ApprovalConnection::Home { .. } => {
            args.host = None;
            args.port = None;
            args.telnet_port = None;
        }
        laser_contracts::ApprovalConnection::Agent { .. } => {
            args.host = None;
            args.port = None;
            args.telnet_port = None;
        }
        laser_contracts::ApprovalConnection::External { .. } => {
            args.host = None;
            args.port = None;
        }
        laser_contracts::ApprovalConnection::Network { host, port } => {
            args.host = Some(host.clone());
            args.telnet_port = Some(i32::from(*port));
            args.port = None;
        }
        laser_contracts::ApprovalConnection::Serial { port, baud_rate } => {
            args.port = Some(port.clone());
            args.baudrate = i32::try_from(*baud_rate).ok();
            args.host = None;
        }
    }
}
