use super::*;

pub(super) fn read_and_verify_gcode(
    gcode_path: &std::path::Path,
    expected_sha: &str,
    start_from_line: usize,
) -> Result<VerifiedGcode, (u16, serde_json::Value)> {
    let text = std::fs::read_to_string(gcode_path)
        .map_err(|e| (500, failure(format!("读取 G-code 文件失败: {e}"), None)))?;
    let bytes = text.as_bytes().to_vec();
    let sha256 = crate::sha256_hex(&bytes);
    if !sha256.eq_ignore_ascii_case(expected_sha) {
        return Err((
            400,
            failure(
                "G-code SHA-256 与确认快照不一致，拒绝发送",
                Some(serde_json::json!({"error_code": "send_gate_rejected"})),
            ),
        ));
    }
    let prepared = laser_device::prepare_gcode_lines(&text).map_err(|e| {
        (
            400,
            failure(
                format!("G-code 发送前校验未通过: {e}"),
                Some(serde_json::json!({"error_code": "gcode_line_invalid"})),
            ),
        )
    })?;
    let lines = prepared.lines;
    if lines.is_empty() {
        return Err((
            400,
            failure(
                "G-code 文件为空，拒绝发送",
                Some(serde_json::json!({"error_code": "gcode_empty"})),
            ),
        ));
    }
    if start_from_line >= lines.len() {
        return Err((
            400,
            failure(
                format!("断点行号 {start_from_line} 超出总行数 {}", lines.len()),
                Some(serde_json::json!({"error_code": "invalid_resume_line"})),
            ),
        ));
    }
    Ok(VerifiedGcode {
        text,
        bytes,
        sha256,
        lines,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AirGatePolicy {
    /// MOSS 画板生成（`source_type == "draw"` / `layers` 及画板两点对位派生）：严格按固件能力门禁拒发。
    EnforceFirmwareGate,
    /// 用户上传的 G-code 工作流（`source_type == "gcode"` 且非画板派生）：照旧放行，仅在预览与确认处给出提示。
    AllowWithNotice,
}

impl AirGatePolicy {
    pub(crate) fn as_internal_tag(self) -> &'static str {
        match self {
            Self::EnforceFirmwareGate => "enforce_firmware_gate",
            Self::AllowWithNotice => "allow_with_notice",
        }
    }

    pub(crate) fn from_internal_tag(tag: Option<&str>) -> Self {
        match tag {
            Some("allow_with_notice") => Self::AllowWithNotice,
            _ => Self::EnforceFirmwareGate,
        }
    }
}

/// r96 ①：仅按工作流来源元数据判定气泵门禁策略，绝不按 G-code 文件文本内容猜测来源。
pub(crate) fn workflow_air_gate_policy(record: Option<&serde_json::Value>) -> AirGatePolicy {
    let Some(rec) = record else {
        return AirGatePolicy::EnforceFirmwareGate;
    };
    let origin_source = rec
        .get("registered_source_type")
        .and_then(|v| v.as_str())
        .or_else(|| rec.get("source_type").and_then(|v| v.as_str()))
        .unwrap_or("");
    if origin_source == "draw"
        || rec.get("draw_lab").is_some_and(|v| !v.is_null())
        || rec
            .get("input")
            .and_then(|v| v.get("layers"))
            .is_some_and(|v| !v.is_null())
    {
        return AirGatePolicy::EnforceFirmwareGate;
    }
    if origin_source == "gcode" {
        return AirGatePolicy::AllowWithNotice;
    }
    AirGatePolicy::EnforceFirmwareGate
}

/// 扫描刀路行中是否出现气泵开启字地址 `M7` / `M8`（剥注释后按与固件一致的去空白分词，`M9` 关冷却不触发能力准入拦截）。
pub(crate) fn gcode_air_commands<S: AsRef<str>>(lines: &[S]) -> (bool, bool) {
    let mut uses_m7 = false;
    let mut uses_m8 = false;
    for line in lines {
        laser_core::gcode::for_each_firmware_word(line.as_ref(), |letter, val| {
            if letter == b'M' {
                let code = val.round() as i32;
                if (val - f64::from(code)).abs() < 1e-4 {
                    match code {
                        7 => uses_m7 = true,
                        8 => uses_m8 = true,
                        _ => {}
                    }
                }
            }
        });
    }
    (uses_m7, uses_m8)
}

/// 用户上传 G-code 工作流的非阻断气泵提示文案（r96 ①）。
pub(crate) fn format_uploaded_gcode_air_notice(
    uses_m7: bool,
    uses_m8: bool,
    capability: laser_contracts::AirAssistCapability,
) -> Option<String> {
    use laser_contracts::{AirAssistCapability, AirAssistCommand};
    let cmds = match (uses_m7, uses_m8) {
        (true, true) => "M7/M8",
        (true, false) => "M7",
        (false, true) => "M8",
        (false, false) => return None,
    };
    match capability {
        AirAssistCapability::Unknown => Some(format!("文件含气泵指令 {cmds}，固件未报告气泵")),
        AirAssistCapability::Absent => Some(format!(
            "文件含气泵指令 {cmds}，固件配置（$CD）明确无气泵引脚（NO_PIN）"
        )),
        AirAssistCapability::Present {
            command: AirAssistCommand::M8,
        } => uses_m7.then(|| format!("文件含气泵指令 {cmds}，固件气泵接在 M8（flood_pin）")),
        AirAssistCapability::Present {
            command: AirAssistCommand::M7,
        } => uses_m8.then(|| format!("文件含气泵指令 {cmds}，固件气泵接在 M7（mist_pin）")),
    }
}

/// r95 / r96 发送预检气泵复核：排在行程复核之后、`$X` 解锁之前，按当场握手读回的固件气泵三态能力复核刀路 `M7`/`M8`。
/// 画板来源不符则拒发并提示重做连接检查或关掉气泵；上传 G-code 来源放行并给出 `air_assist_notice`。
fn check_air_assist_preflight(
    lines: &[String],
    capability: laser_contracts::AirAssistCapability,
    target: &str,
    policy: AirGatePolicy,
) -> Result<(bool, Option<String>), (u16, serde_json::Value)> {
    use laser_contracts::{AirAssistCapability, AirAssistCommand};
    let (uses_m7, uses_m8) = gcode_air_commands(lines);
    if !uses_m7 && !uses_m8 {
        return Ok((false, None));
    }
    if policy == AirGatePolicy::AllowWithNotice {
        return Ok((
            true,
            format_uploaded_gcode_air_notice(uses_m7, uses_m8, capability),
        ));
    }
    let reject = |msg: String| {
        Err((
            400,
            failure(
                format!("{msg}；请重新做一次连接检查，或把该层气泵关掉"),
                Some(serde_json::json!({
                    "error_code": "air_assist_unavailable",
                    "air_assist": crate::connection::air_assist_capability_json(capability),
                })),
            ),
        ))
    };
    match capability {
        AirAssistCapability::Absent => reject(format!(
            "刀路包含气泵开启指令，但当场握手读到固件配置（$CD）明确无气泵引脚（NO_PIN），已拒绝发送（{target}）"
        )),
        AirAssistCapability::Unknown => reject(format!(
            "刀路包含气泵开启指令，但当场握手未能从固件读到气泵引脚配置，已拒绝发送（{target}）"
        )),
        AirAssistCapability::Present {
            command: AirAssistCommand::M8,
        } if uses_m7 => reject(format!(
            "刀路使用了 M7 开启气泵，但当场握手读到固件气泵接在 M8（flood_pin），指令不符已拒绝发送（{target}）"
        )),
        AirAssistCapability::Present {
            command: AirAssistCommand::M7,
        } if uses_m8 => reject(format!(
            "刀路使用了 M8 开启气泵，但当场握手读到固件气泵接在 M7（mist_pin），指令不符已拒绝发送（{target}）"
        )),
        AirAssistCapability::Present { .. } => Ok((true, None)),
    }
}

/// 发送预检（先于 `$X` 解锁）：按当场握手读回的固件 X / Y 轴 `max_rate_mm_per_min` 复核物理刀路进给速度（r97）。
/// 真正使用 `M3` 恒功率且分轴速度分量超出固件轴最高速度时，直接 400 `feed_exceeds_max_rate` 拒发并提示在原软件降速重新导出；
/// `M4` 动态功率（含 MOSS 生成的雕刻与切割层）超速仅返回非阻断警告；固件最高速度未知时不拦截。
pub(crate) fn check_feed_rate_preflight(
    lines: &[String],
    limits: &laser_device::MachineLimits,
    target: &str,
) -> Result<Option<String>, (u16, serde_json::Value)> {
    if limits
        .x_max_rate_mm_per_min
        .filter(|v| v.is_finite() && *v > 0.0)
        .is_none()
        && limits
            .y_max_rate_mm_per_min
            .filter(|v| v.is_finite() && *v > 0.0)
            .is_none()
    {
        return Ok(None);
    }
    let scan = crate::generation::scan_gcode_active_laser_feeds(
        lines.iter().map(String::as_str),
        limits.x_max_rate_mm_per_min,
        limits.y_max_rate_mm_per_min,
    );
    if let Some(violation) = scan.m3_overspeed {
        let suggested = violation.suggested_max_feed_rate();
        return Err((
            400,
            failure(
                format!("{}（{target}）", violation.message()),
                Some(serde_json::json!({
                    "error_code": "feed_exceeds_max_rate",
                    "max_rate_mm_per_min": violation.allowed_feed_mm_per_min,
                    "suggested_max_feed_rate": suggested,
                })),
            ),
        ));
    }
    if let Some(max_rate) = crate::generation::effective_max_rate_mm_per_min(
        limits.x_max_rate_mm_per_min,
        limits.y_max_rate_mm_per_min,
    ) && let Some(m4_feed) = scan.max_m4_feed_mm_per_min
        && m4_feed > max_rate + 1e-6
    {
        let fmt = |v: f64| {
            if (v - v.round()).abs() < 1e-6 {
                format!("{v:.0}")
            } else {
                format!("{v}")
            }
        };
        return Ok(Some(format!(
            "进给速度 {} mm/min 超过固件最大速度 {} mm/min（M4 动态功率下固件会限速、用时变长）",
            fmt(m4_feed),
            fmt(max_rate),
        )));
    }
    Ok(None)
}

/// LC：空跑模式开启时，发送预检直接拒绝含 `G28`/`G30`（`G28.1`/`G30.1` 放行）、`G93`、`G20` 或外部固件文件/宏执行的刀路。
pub(super) fn check_dry_run_preflight_lines(
    lines: &[String],
) -> Result<(), (u16, serde_json::Value)> {
    laser_device::check_gcode_lines_for_dry_run(lines).map_err(|hit| {
        (
            400,
            failure(
                hit.user_message(),
                Some(serde_json::json!({
                    "error_code": hit.error_code(),
                    "command": hit.code,
                    "line_number": hit.line_number,
                })),
            ),
        )
    })
}

impl ApiService {
    pub(super) fn validate_send_launch_plan(
        &self,
        object: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<SendLaunchPlan, (u16, serde_json::Value)> {
        if let Some(material) = object
            .get("material")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
            && let Err(error) = validate_material_safety(material)
        {
            return Err((
                400,
                failure(
                    error,
                    Some(serde_json::json!({"error_code": "material_safety_blocked"})),
                ),
            ));
        }
        let spec = self.connection_spec_from_request(object).map_err(|e| {
            (
                400,
                failure(
                    format!("连接参数无效: {e}"),
                    Some(serde_json::json!({"error_code": "connection_params_invalid"})),
                ),
            )
        })?;
        let mode = spec.mode();
        let target = spec.canonical_target_key();
        let is_offline_sd = object
            .get("offline_sd")
            .and_then(|v| v.as_bool())
            .or_else(|| {
                object
                    .get("send_mode")
                    .and_then(|v| v.as_str())
                    .map(|s| s == "sd_offline")
            })
            .unwrap_or(false);
        // 网络脱机上传端口在打开设备前校验：不截断（65616 不能变成 80），无效直接 400（2026-11-05）。
        let sd_http_port = if is_offline_sd && mode == "network" {
            sd_offline_http_port(object).map_err(|error| {
                (
                    400,
                    failure(
                        error,
                        Some(serde_json::json!({"error_code": "sd_http_port_invalid"})),
                    ),
                )
            })?
        } else {
            80
        };
        let start_from_line = object
            .get("start_from_line")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        Ok(SendLaunchPlan {
            spec,
            mode,
            target,
            is_offline_sd,
            sd_http_port,
            start_from_line,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_send_preflight(
        device: &mut SharedDeviceConnection,
        gcode_path: &std::path::Path,
        expected_sha: &str,
        object: &serde_json::Map<String, serde_json::Value>,
        plan: &SendLaunchPlan,
        cancel: &laser_device::CancellationToken,
        progress: &laser_device::JobProgress,
        target_estop_epochs: &TargetEstopEpochs,
        estop_epoch: u64,
    ) -> Result<SendPreflightOutcome, (u16, serde_json::Value)> {
        use std::sync::atomic::Ordering;
        device
            .handshake_with_deadline_cancellable(std::time::Duration::from_secs(3), Some(cancel))
            .map_err(|e| {
                let status = if cancel.is_cancelled() { 409 } else { 400 };
                let code = if cancel.is_cancelled() {
                    "workflow_cancelled"
                } else {
                    "device_not_ready"
                };
                (
                    status,
                    failure(
                        format!("设备握手未通过 ({}): {e}", plan.target),
                        Some(serde_json::json!({"error_code": code})),
                    ),
                )
            })?;

        // FluidNC：读取 $CD 配置以感知自动宏 / 急停引脚 / planner；仅旧 GRBL error:3 静默跳过，复位/报警/断线一律中止预检
        if let Err(e) = device.load_features(std::time::Duration::from_secs(3)) {
            let status = if cancel.is_cancelled() { 409 } else { 400 };
            let code = if cancel.is_cancelled() {
                "workflow_cancelled"
            } else {
                "device_not_ready"
            };
            return Err((
                status,
                failure(
                    format!("设备 $CD 配置读取异常 ({}): {e}", plan.target),
                    Some(serde_json::json!({"error_code": code})),
                ),
            ));
        }
        // 先于 $X 解锁执行二次物理 SHA-256、空跑快速指令预检与行程复核，杜绝建连期间 TOCTOU 篡改刀路却提前触发 $X 移动（#4）
        let verified = read_and_verify_gcode(gcode_path, expected_sha, plan.start_from_line)?;
        if device.transport.dry_run_policy().is_some() {
            check_dry_run_preflight_lines(&verified.lines)?;
        }
        progress
            .total_lines
            .store(verified.lines.len(), Ordering::Relaxed);
        let stripped_joined = verified.lines.join("\n");
        if let Err(error) = check_job_fits_machine(&verified.text, &device.travel_limits)
            .and_then(|()| check_job_fits_machine(&stripped_joined, &device.travel_limits))
        {
            return Err((
                400,
                failure(
                    format!("{error}（{}）", plan.target),
                    Some(serde_json::json!({"error_code": "job_exceeds_travel"})),
                ),
            ));
        }
        let air_policy = AirGatePolicy::from_internal_tag(
            object.get("_air_gate_policy").and_then(|v| v.as_str()),
        );
        let (has_air_commands, air_assist_notice) = check_air_assist_preflight(
            &verified.lines,
            device.air_assist_capability(),
            &plan.target,
            air_policy,
        )?;
        if has_air_commands {
            progress.job_has_air_commands.store(true, Ordering::Release);
        }
        let feed_rate_warning =
            check_feed_rate_preflight(&verified.lines, &device.travel_limits, &plan.target)?;

        if cancel.is_cancelled()
            || crate::jobs::current_target_estop_epoch(target_estop_epochs, &plan.target)
                != estop_epoch
        {
            cancel.cancel();
            return Err((
                409,
                failure(
                    format!(
                        "解锁与就绪检查前收到急停/取消，未下发刀路 ({})",
                        plan.target
                    ),
                    Some(serde_json::json!({"error_code": "workflow_cancelled"})),
                ),
            ));
        }
        let preflight_res = if plan.start_from_line > 0 {
            device.verify_job_ready_for_resume_cancellable(
                std::time::Duration::from_secs(3),
                Some(cancel),
            )
        } else {
            device.verify_job_ready_adaptive_cancellable(
                std::time::Duration::from_secs(3),
                Some(cancel),
            )
        };
        let device_scale = preflight_res.map_err(|e| {
            let status = if cancel.is_cancelled() { 409 } else { 400 };
            let code = if cancel.is_cancelled() {
                "workflow_cancelled"
            } else {
                "device_preflight_failed"
            };
            (
                status,
                failure(
                    format!("加工前检查未通过 ({}): {e}", plan.target),
                    Some(serde_json::json!({"error_code": code})),
                ),
            )
        })?;
        let current_mpos = device.last_mpos;
        let origin_mpos = if plan.start_from_line == 0 {
            current_mpos
        } else {
            let recorded_origin = parse_mpos_value(object.get("_origin_mpos"));
            if recorded_origin.is_some() && current_mpos.is_none() {
                return Err((
                    400,
                    failure(
                        "原任务锁定了开工坐标 MPos，但当前设备未上报 MPos（请检查 $10 状态掩码），禁止盲目续雕",
                        Some(serde_json::json!({"error_code": "workflow_not_resumable"})),
                    ),
                ));
            }
            let plan_preview = build_resume_plan(
                &verified.lines[..plan.start_from_line],
                recorded_origin,
                current_mpos,
            );
            if plan_preview.requires_physical_origin
                && (recorded_origin.is_none() || current_mpos.is_none())
            {
                return Err((
                    400,
                    failure(
                        "续雕断点前包含 G92 偏移或 G91 增量定位，但缺少原任务开工 MPos 或当前 MPos，禁止盲目续雕",
                        Some(serde_json::json!({"error_code": "workflow_not_resumable"})),
                    ),
                ));
            }
            recorded_origin
        };
        let mut warnings = Vec::new();
        if let Some(w) = feed_rate_warning {
            warnings.push(w);
        }
        if let Some(w) = crate::generation::soft_limit_preflight_warning(&device.travel_limits) {
            warnings.push(w);
        }
        if let Some(w) = crate::generation::estimate_mpos_travel_warning(
            &verified.text,
            origin_mpos,
            &device.travel_limits,
            device.features.as_ref(),
        ) {
            warnings.push(w);
        }
        Ok(SendPreflightOutcome {
            verified,
            scale_factor: device_scale / 1000.0,
            origin_mpos,
            current_mpos,
            warnings,
            has_air_commands,
            air_assist_notice,
        })
    }

    /// 发送门禁允许解析 G-code 刀路的目录集合：预览根 + 生成目录 + 上传目录
    pub(crate) fn send_gcode_roots(&self) -> Vec<std::path::PathBuf> {
        let mut roots = self.preview_roots.clone();
        for extra in [self.generated_root.as_ref(), self.upload_root.as_ref()]
            .into_iter()
            .flatten()
        {
            if !roots.contains(extra) {
                roots.push(extra.clone());
            }
        }
        roots
    }
}

/// SD 脱机上传使用的 FluidNC HTTP 端口：`network_http_port`，其次 `http_port`，都缺省时为 80。
/// 给出的值必须是 1..=65535 的整数，否则拒绝（不截断、不回落到 80）。
pub(crate) fn sd_offline_http_port(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<u16, String> {
    let Some((key, value)) = ["network_http_port", "http_port"]
        .into_iter()
        .find_map(|key| {
            object
                .get(key)
                .filter(|value| !value.is_null())
                .map(|value| (key, value))
        })
    else {
        return Ok(80);
    };
    value
        .as_u64()
        .and_then(|raw| u16::try_from(raw).ok())
        .filter(|port| *port != 0)
        .ok_or_else(|| {
            format!("脱机上传端口 {key} 无效：{value}，必须是 1..=65535 的整数，未连接设备")
        })
}
