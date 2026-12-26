use super::*;

/// SD 脱机上传内容与对应 SHA-256。
/// - 空跑模式开启时（LB2 / LC）：按与流式发送完全一致的空跑策略改写全部行并在开头补 `G21 G94 G1 M5 S0 F<上限>`，重算上传 SHA-256；
/// - 否则标尺为 1000（`scale_factor == 1`）时原样上传已门禁校验的文件字节；
/// - 否则上传与流式发送完全相同的已校验并按设备 `$30` 换算 S 值后的行，避免固件按原值钳位成满功率。
pub(crate) fn sd_offline_upload_payload(
    original_bytes: Vec<u8>,
    original_sha: &str,
    prepared_lines: &[String],
    scale_factor: f64,
    dry_run_policy: Option<laser_device::DryRunPolicy>,
) -> (Vec<u8>, String) {
    if let Some(policy) = dry_run_policy {
        let rewritten = laser_device::rewrite_gcode_lines_for_dry_run(prepared_lines, policy);
        let mut text = String::new();
        for line in rewritten {
            text.push_str(&line);
            text.push('\n');
        }
        let sha = crate::sha256_hex(text.as_bytes());
        return (text.into_bytes(), sha);
    }
    if !scale_factor.is_finite() || scale_factor <= 0.0 || (scale_factor - 1.0).abs() < 1e-6 {
        return (original_bytes, original_sha.to_owned());
    }
    let mut text = String::new();
    for line in prepared_lines {
        text.push_str(&laser_device::rescale_gcode_line_s(line, scale_factor));
        text.push('\n');
    }
    let sha = crate::sha256_hex(text.as_bytes());
    (text.into_bytes(), sha)
}

/// 发送启动器：门禁通过后由 workflow 处理函数回调，负责真实连接、握手并启动后台作业。
/// 返回 `send_result` JSON；失败返回 (HTTP 状态码, 失败响应体)。
pub(crate) type SendLauncher<'a> =
    &'a dyn Fn(
        &str,
        std::path::PathBuf,
        &str,
        &serde_json::Map<String, serde_json::Value>,
    ) -> Result<serde_json::Value, (u16, serde_json::Value)>;

/// SD 脱机：固件没有返回文件哈希时拒绝 `$SD/Run`（无法确认机器端文件就是确认过的刀路）。
const SD_HASH_UNAVAILABLE: &str = "固件没有返回 SD 文件的哈希（未启用 HashFS），无法确认机器端文件与确认的刀路一致，已拒绝启动；请在固件中启用 HashFS，或改用逐行发送";

type SharedDeviceConnection =
    laser_device::DeviceConnection<std::sync::Arc<dyn laser_device::DeviceTransport>>;

struct VerifiedGcode {
    text: String,
    bytes: Vec<u8>,
    sha256: String,
    lines: Vec<String>,
}

struct SendLaunchPlan {
    spec: laser_device::ConnectionSpec,
    mode: &'static str,
    target: String,
    is_offline_sd: bool,
    sd_http_port: u16,
    start_from_line: usize,
}

struct SendPreflightGuard {
    active_jobs: ActiveJobs,
    uncertain_jobs: UncertainJobs,
    job: std::sync::Arc<ActiveJob>,
    spec: laser_device::ConnectionSpec,
    armed: bool,
}

impl Drop for SendPreflightGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if self.job.cancel.is_cancelled() {
            if let Ok(laser_device::PostResetBannerOutcome::Eof) =
                crate::jobs::send_emergency_stop_and_await_reset(self.job.transport.as_ref())
            {
                self.job
                    .progress
                    .connection_lost
                    .store(true, std::sync::atomic::Ordering::Release);
            }
            let uncertain_entry = UncertainJob::from_active(&self.job, Some(self.spec.clone()));
            let mut jobs = self
                .active_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut uncertain = self
                .uncertain_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            jobs.remove(&self.job.workflow_id);
            uncertain.retain(|_, old| {
                !laser_device::targets_match_canonical(&old.target, &uncertain_entry.target)
            });
            uncertain.insert(self.job.workflow_id.clone(), uncertain_entry);
        } else {
            let mut jobs = self
                .active_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            jobs.remove(&self.job.workflow_id);
        }
    }
}

/// 出光前已存好的“开始刻”记录：`before` 供线程没启动时还原，`payload` 即返回给调用方的记录。
pub(crate) struct SavedSendingRecord {
    before: laser_runtime::StoredRecord,
    payload: serde_json::Value,
}

struct SendPreflightOutcome {
    verified: VerifiedGcode,
    scale_factor: f64,
    origin_mpos: Option<(f64, f64, f64)>,
    current_mpos: Option<(f64, f64, f64)>,
    warnings: Vec<String>,
    has_air_commands: bool,
    air_assist_notice: Option<String>,
}

struct SendWorkerParams {
    kind: laser_runtime::RecordKind,
    workflow_id: String,
    launch_id: Option<String>,
    mode: &'static str,
    target: String,
    spec: laser_device::ConnectionSpec,
    is_offline_sd: bool,
    sd_http_port: u16,
    sd_upload_bytes: Vec<u8>,
    sd_upload_sha: String,
    lines: Vec<String>,
    scale_factor: f64,
    start_from_line: usize,
    origin_mpos: Option<(f64, f64, f64)>,
    current_mpos: Option<(f64, f64, f64)>,
    warnings: Vec<String>,
    air_assist_notice: Option<String>,
    raw_estimate: Option<f64>,
    runtime_path: Option<std::path::PathBuf>,
    object: serde_json::Map<String, serde_json::Value>,
    cancel: laser_device::CancellationToken,
    progress: std::sync::Arc<laser_device::JobProgress>,
    job: std::sync::Arc<ActiveJob>,
    voice_permit: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    on_terminal: Option<JobTerminalHook>,
    store: Option<std::sync::Arc<dyn laser_runtime::RuntimeStore + Send + Sync>>,
    /// 完整过程记录（n105，默认关）：加工开始、每 1% 进度与结束结果写进时间线
    process_trace: Option<laser_runtime::ProcessTrace>,
    /// LB4 过程记录来源标签与空跑模式标记（在启动发送时锁存，跨后台线程保持一致）
    trace_bench_source: Option<crate::process_trace::BenchTraceSource>,
    trace_dry_run: bool,
    bench_runs: crate::bench_run::BenchRuns,
    /// r112：记录该次发送是否处于空跑模式（锁存传输层策略，禁止空跑断点在关闭空跑后转真出光续雕）
    dry_run: bool,
    workflows:
        std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>>>,
    calibrations:
        std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>>>,
    active_jobs: ActiveJobs,
    uncertain_jobs: UncertainJobs,
    launching_workflows: LaunchReservations,
    launch_cv: std::sync::Arc<std::sync::Condvar>,
    manual_air_off_alerts: ManualAirOffAlerts,
    target_estop_epochs: TargetEstopEpochs,
    estop_epoch: u64,
    shutdown_requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
    event_sink: SharedLaserEventSink,
    recyclable_raw_transport: Option<std::sync::Arc<dyn laser_device::DeviceTransport>>,
    persistent_session: crate::service::PersistentSessionSlot,
    laser_connected: std::sync::Arc<std::sync::atomic::AtomicBool>,
    laser_connected_target:
        std::sync::Arc<std::sync::RwLock<Option<crate::service::ConnectedTargetState>>>,
    short_io_targets: ShortIoTargets,
    target_open_locks: TargetOpenLocks,
    guardian_wake: std::sync::Arc<crate::guardian::GuardianWake>,
    twin_event_wake: std::sync::Arc<crate::guardian::GuardianWake>,
}

fn read_and_verify_gcode(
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
fn check_dry_run_preflight_lines(lines: &[String]) -> Result<(), (u16, serde_json::Value)> {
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

fn execute_sd_offline_job(
    device: &mut SharedDeviceConnection,
    params: &SendWorkerParams,
    total: usize,
) -> Result<usize, String> {
    use std::sync::atomic::Ordering;
    // SD 离线加工流程：
    // 1. 唯一指纹文件名 /sd/moss_{workflow_id}_{short_sha}.gcode
    // 2. HTTP POST /upload 上传文件内容到机床 SD 卡
    // 3. 发送 $File/ShowHash 校验硬件计算的 SHA-256 物理一致性；固件不返回哈希（未启用 HashFS）时拒绝启动（2026-10-14 用户决定）
    // 4. 发送 $SD/Run 并进入 wait_until_sd_completed 监控
    let short_sha = if params.sd_upload_sha.len() >= 8 {
        &params.sd_upload_sha[..8]
    } else {
        &params.sd_upload_sha
    };
    let safe_wf_id = params
        .workflow_id
        .replace(|c: char| !c.is_ascii_alphanumeric() && c != '-', "_");
    let remote_filename = format!("moss_{safe_wf_id}_{short_sha}.gcode");
    let remote_path = format!("/sd/{remote_filename}");

    let upload_res = if params.mode == "network" {
        let host = params
            .object
            .get("network_host")
            .or_else(|| params.object.get("host"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if host.is_empty() {
            Err("脱机作业需要提供有效的主机 IP 地址".to_string())
        } else {
            laser_device::upload_gcode_to_fluidnc_sd(
                host,
                params.sd_http_port,
                &remote_filename,
                &params.sd_upload_bytes,
                std::time::Duration::from_secs(15),
            )
        }
    } else {
        Err("串口模式暂不支持自动网络传卡，请通过网络连接或手动拷贝至 SD 卡".to_string())
    };

    let verified = match upload_res {
        Err(e) => Err(format!("上传脱机文件失败: {e}")),
        Ok(()) => device
            .verify_sd_file_hash(
                &remote_path,
                &params.sd_upload_sha,
                std::time::Duration::from_secs(10),
            )
            .map_err(|e| format!("脱机文件硬件安全门禁校验失败: {e}")),
    };
    match verified {
        Err(e) => Err(e),
        Ok(false) => Err(SD_HASH_UNAVAILABLE.to_owned()),
        Ok(true) => {
            // 上传和哈希校验可能耗时很久；真正启动机器前必须再次检查急停纪元、撤销和取消。
            // 不论结果是否已经上传到 SD，都不能在授权失效或急停后发送 $SD/Run。
            if crate::jobs::current_target_estop_epoch(&params.target_estop_epochs, &params.target)
                != params.estop_epoch
            {
                params.cancel.cancel();
            }
            if params.cancel.is_cancelled() {
                let _ =
                    crate::jobs::send_emergency_stop_and_await_reset(params.job.transport.as_ref());
                Ok(0)
            } else if params
                .voice_permit
                .as_ref()
                .is_some_and(|permit| !permit.load(Ordering::Acquire))
            {
                Err("SD 启动前语音授权已撤销，未发送 $SD/Run".to_owned())
            } else {
                // 2026-11-09：$SD/Run 的 ok 要等整个文件跑完才回（FluidNC 推迟应答），
                // 发出后直接监控进度、取消与结束，不再“发一行等 ok”
                device
                    .run_sd_file_or_cancel(
                        &remote_path,
                        std::time::Duration::from_secs(7200),
                        Some(&params.progress),
                        Some(&params.cancel),
                    )
                    .map(|completed| {
                        if completed {
                            total
                        } else {
                            params.progress.lines_sent.load(Ordering::Relaxed)
                        }
                    })
                    .map_err(|e| format!("SD 脱机任务未完成: {e}"))
            }
        }
    }
}

fn execute_streaming_job(
    device: SharedDeviceConnection,
    params: &SendWorkerParams,
    lines: Vec<String>,
) -> (Result<usize, String>, bool) {
    if params.cancel.is_cancelled()
        || crate::jobs::current_target_estop_epoch(&params.target_estop_epochs, &params.target)
            != params.estop_epoch
    {
        params.cancel.cancel();
        let _ = crate::jobs::send_emergency_stop_and_await_reset(params.job.transport.as_ref());
        return (Ok(0), false);
    }
    let mut worker = laser_device::JobWorker::with_progress(
        device,
        params.cancel.clone(),
        params.progress.clone(),
    )
    .with_scale_factor(params.scale_factor);
    let res = if params.start_from_line > 0 {
        // 断点续雕：先同步下发从前缀刀路重建的模态头（G21/G90/G92 偏移/无光定位 G0/进给率 F/气泵 M7|M8|M9/M4 S0），
        // 避免 0x18 软复位清空模态后首条 G1 报 error:22、丢 M4 不出光或丢 G92 偏移撞错位；不计入刀路进度行。
        let plan = build_resume_plan(
            &lines[..params.start_from_line],
            params.origin_mpos,
            params.current_mpos,
        );
        for cmd in plan.preamble {
            if !params.cancel.is_cancelled() && matches!(cmd.as_str(), "M7" | "M8") {
                params.progress.note_first_job_line_written();
            }
            let acked = match worker
                .device
                .send_line_wait_ack_or_cancel(&cmd, Some(&params.cancel))
            {
                Ok(acked) => acked,
                Err(error) => {
                    if matches!(
                        worker.device.state(),
                        laser_device::DeviceState::Disconnected | laser_device::DeviceState::Lost
                    ) {
                        params
                            .progress
                            .connection_lost
                            .store(true, std::sync::atomic::Ordering::Release);
                    }
                    return (
                        Err(format!("断点续雕恢复模态指令 `{cmd}` 失败: {error}")),
                        false,
                    );
                }
            };
            params.progress.note_first_job_line_written();
            if !acked {
                // 模态头也可能已经移动激光头，先进给保持并等停稳，再复位。
                let cancel_res = worker.device.cancel();
                if matches!(
                    worker.device.state(),
                    laser_device::DeviceState::Disconnected | laser_device::DeviceState::Lost
                ) {
                    params
                        .progress
                        .connection_lost
                        .store(true, std::sync::atomic::Ordering::Release);
                }
                if let Err(err) = cancel_res {
                    return (Err(err), false);
                }
                return (Ok(0), false);
            }
        }
        let mut remaining = lines[params.start_from_line..].to_vec();
        apply_resume_modals_to_remaining(
            &mut remaining,
            plan.modal_spindle_s,
            plan.modal_arc_mode,
            plan.resume_in_cut_motion,
        );
        worker.send_lines(remaining)
    } else {
        worker.send_lines(lines)
    };
    if matches!(
        worker.device.state(),
        laser_device::DeviceState::Disconnected | laser_device::DeviceState::Lost
    ) {
        params
            .progress
            .connection_lost
            .store(true, std::sync::atomic::Ordering::Release);
    }
    let clean = worker.device.is_channel_clean_for_reuse();
    (res, clean)
}

fn build_terminal_send_outcome(
    params: &SendWorkerParams,
    sent_mode: &str,
    outcome: Result<usize, String>,
    total: usize,
) -> (&'static str, serde_json::Value, bool, bool) {
    use std::sync::atomic::Ordering;
    let confirmed_acked = match (&outcome, params.is_offline_sd) {
        (Ok(acked), false) => params.start_from_line.saturating_add(*acked).min(total),
        (Ok(acked), true) => (*acked).min(total),
        (Err(_), _) => params
            .progress
            .lines_sent
            .load(Ordering::Relaxed)
            .min(total),
    };
    let round_completed = params.progress.lines_completed.load(Ordering::Relaxed);
    let confirmed_completed = match (&outcome, params.is_offline_sd) {
        // 仅当本轮 JobWorker 确认了新完成行时才可加回 start_from_line；
        // 断点续雕后再次取消且无新完成行证明时，不得把上轮断点当成本轮已确认进度。
        (Ok(_), false) if round_completed > 0 => params
            .start_from_line
            .saturating_add(round_completed)
            .min(confirmed_acked),
        (Ok(acked), true) if !params.cancel.is_cancelled() => (*acked).min(total),
        _ => 0,
    };
    let last_status_report = params.progress.status_report();
    let elapsed_ms = params.job.started_at.elapsed().as_millis() as u64;
    let target = &params.target;

    let shutdown_interrupted = params.shutdown_requested.load(Ordering::Acquire);
    let mut fallback_estop_failed = false;
    let (status, mut send_result) = match outcome {
        Ok(_) if shutdown_interrupted => (
            "failed",
            serde_json::json!({
                "success": false,
                "running": false,
                "cancelled": true,
                "phase": "result_unknown",
                "can_resume": false,
                "resumable_from_line": 0,
                "resume_boundary_source": "shutdown",
                "mode": sent_mode,
                "target": target,
                "lines_sent": confirmed_acked,
                "lines_completed": 0,
                "total_lines": total,
                "elapsed_ms": elapsed_ms,
                "error": "服务正在关闭，已发急停中止在途任务，执行结果未知；请核实设备状态",
            }),
        ),
        Ok(_) if params.cancel.is_cancelled() => {
            let can_resume =
                !params.is_offline_sd && confirmed_completed > 0 && confirmed_completed < total;
            let error_msg = if can_resume {
                format!(
                    "用户急停/取消：已确认完成 {confirmed_completed}/{total} 行（已传输 ACK {confirmed_acked}/{total} 行，可从第 {} 行继续加工）",
                    confirmed_completed + 1
                )
            } else if confirmed_acked > 0 && !params.is_offline_sd {
                format!(
                    "用户急停/取消：已传输 {confirmed_acked}/{total} 行，但规划器/状态未能安全确认已完成行数，禁止盲目断点续雕，请重新发起确认发送"
                )
            } else if params.is_offline_sd {
                "SD 脱机任务已取消，请到设备旁确认".into()
            } else {
                "用户取消：已执行 ! → ? → 0x18 安全停机序列".into()
            };
            (
                "cancelled",
                serde_json::json!({
                    "success": false,
                    "running": false,
                    "cancelled": true,
                    "can_resume": can_resume,
                    "resumable_from_line": if can_resume { confirmed_completed } else { 0 },
                    "resume_boundary_source": if can_resume { "device_hold_ln" } else { "unproven" },
                    "mode": sent_mode,
                    "target": target,
                    "lines_sent": confirmed_acked,
                    "lines_completed": confirmed_completed,
                    "total_lines": total,
                    "elapsed_ms": elapsed_ms,
                    "error": error_msg,
                }),
            )
        }
        Ok(_) => (
            "completed",
            serde_json::json!({
                "success": true,
                "running": false,
                "phase": "completed",
                "mode": sent_mode,
                "target": target,
                "lines_sent": confirmed_acked,
                "lines_completed": confirmed_completed,
                "total_lines": total,
                "elapsed_ms": elapsed_ms,
            }),
        ),
        Err(error) => {
            let fallback_estop =
                crate::jobs::send_emergency_stop_and_await_reset(params.job.transport.as_ref());
            if matches!(
                fallback_estop,
                Ok(laser_device::PostResetBannerOutcome::Eof)
            ) {
                params
                    .progress
                    .connection_lost
                    .store(true, Ordering::Release);
            }
            let diagnostic = laser_device::diagnose_device_message(&error)
                .map(|d| format!(" ({d})"))
                .unwrap_or_default();
            let fallback_note = match fallback_estop {
                Ok(_) => "",
                Err(ref estop_err) => {
                    fallback_estop_failed = true;
                    laser_runtime::app_log::error(
                        "laser-api",
                        format!(
                            "workflow {} 急停 0x18 兜底失败: {estop_err}",
                            params.workflow_id
                        ),
                    );
                    "；且急停 0x18 兜底发送失败，请立刻按物理急停"
                }
            };
            let error_msg = format!("{error}{diagnostic}{fallback_note}");
            (
                "failed",
                serde_json::json!({
                    "success": false,
                    "running": false,
                    "cancelled": false,
                    "can_resume": false,
                    "resumable_from_line": 0,
                    "resume_boundary_source": "failed",
                    "mode": sent_mode,
                    "target": target,
                    "lines_sent": confirmed_acked,
                    "lines_completed": confirmed_completed,
                    "total_lines": total,
                    "elapsed_ms": elapsed_ms,
                    "error": error_msg,
                }),
            )
        }
    };
    let uses_air_assist = params.progress.uses_air_assist.load(Ordering::Acquire);
    let is_dry_run = params.dry_run || params.job.transport.dry_run_policy().is_some();
    let result_unknown =
        send_result.get("phase").and_then(|v| v.as_str()) == Some("result_unknown");
    if let Some(map) = send_result.as_object_mut() {
        if is_dry_run {
            map.insert("dry_run".into(), serde_json::json!(true));
        }
        if let Some(ref notice) = params.air_assist_notice {
            map.insert("air_assist_notice".into(), serde_json::json!(notice));
        }
        if uses_air_assist {
            map.insert("air_assist_used".into(), serde_json::json!(true));
            let connection_lost = params.progress.connection_lost.load(Ordering::Acquire);
            if crate::jobs::needs_manual_air_off_warning(
                uses_air_assist,
                status == "completed",
                connection_lost,
                result_unknown,
                fallback_estop_failed,
            ) {
                map.insert(
                    "air_assist_manual_off_required".into(),
                    serde_json::json!(true),
                );
                map.insert(
                    "manual_air_off_hint".into(),
                    serde_json::json!(crate::jobs::MANUAL_AIR_OFF_HINT),
                );
            }
        }
    }
    if let (Some(lid), Some(map)) = (&params.launch_id, send_result.as_object_mut()) {
        map.insert("launch_id".into(), serde_json::json!(lid));
    }
    if let (Some((mx, my, mz)), Some(map)) = (params.origin_mpos, send_result.as_object_mut())
        && status != "completed"
    {
        map.insert("origin_mpos".into(), serde_json::json!([mx, my, mz]));
    }
    if let (Some(raw), Some(map)) = (last_status_report, send_result.as_object_mut()) {
        map.insert("last_status_report".into(), serde_json::json!(raw));
    }
    if !params.warnings.is_empty()
        && let Some(map) = send_result.as_object_mut()
    {
        map.insert("warnings".into(), serde_json::json!(params.warnings));
    }
    if status == "completed" {
        let note = crate::time_calibration::record_job_timing(
            params.runtime_path.as_deref(),
            target,
            &crate::time_calibration::JobTiming {
                status,
                resumed: params.start_from_line > 0,
                sd_offline: params.is_offline_sd,
                dry_run: is_dry_run,
                actual_seconds: elapsed_ms as f64 / 1000.0,
                estimated_seconds: params.raw_estimate,
            },
        );
        if let Some(map) = send_result.as_object_mut() {
            map.insert("time_calibration".into(), note);
        }
    }
    (status, send_result, result_unknown, fallback_estop_failed)
}

fn finish_active_send_job(
    mut params: SendWorkerParams,
    status: &str,
    channel_clean: bool,
    result_unknown: bool,
    fallback_estop_failed: bool,
) {
    if status == "completed" {
        let recyclable = params.recyclable_raw_transport.take();
        if let Ok(mut jobs) = params.active_jobs.lock() {
            jobs.remove(&params.workflow_id);
        }
        drop(params.job);
        if channel_clean && let Some(raw) = recyclable {
            crate::service::recycle_clean_raw_transport(
                &params.persistent_session,
                &params.laser_connected,
                &params.laser_connected_target,
                &params.shutdown_requested,
                &params.active_jobs,
                &params.uncertain_jobs,
                &params.short_io_targets,
                &params.target_open_locks,
                &params.guardian_wake,
                &params.spec,
                raw,
            );
        }
    } else {
        // 底层连接先于任务句柄放开：急停等任务句柄放开后就会重开串口
        drop(params.recyclable_raw_transport.take());
        // cancelled/failed 都不能证明激光已物理停止；在同锁对内原子完成 active -> uncertain 迁移。
        let uncertain_entry = UncertainJob::from_active_with_outcome(
            &params.job,
            Some(params.spec),
            result_unknown,
            fallback_estop_failed,
        );
        let manual_air_off = uncertain_entry.manual_air_off_required();
        let replaced_uncertain = {
            let mut jobs = params
                .active_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut uncertain = params
                .uncertain_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            jobs.remove(&params.workflow_id);
            let mut old_entries = Vec::new();
            uncertain.retain(|_, old| {
                if laser_device::targets_match_canonical(&old.target, &uncertain_entry.target) {
                    old_entries.push(old.clone());
                    false
                } else {
                    true
                }
            });
            uncertain.insert(params.workflow_id.clone(), uncertain_entry);
            old_entries
        };
        if manual_air_off {
            let mut air_alerts = params
                .manual_air_off_alerts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            air_alerts.insert(
                params.target.clone(),
                crate::jobs::ManualAirOffAlert {
                    job_id: params.workflow_id.clone(),
                    target: params.target.clone(),
                    hint: crate::jobs::MANUAL_AIR_OFF_HINT.into(),
                    created_at: unix_seconds(),
                },
            );
        }
        drop(replaced_uncertain);
        drop(params.job);
    }
}

/// 加工进度记录线程守卫：离开作用域或显式 drop 时立刻唤醒并等待线程退出，
/// 避免异常退出漏线程，也保证 `job_progress` 绝不会排在 `job_end` 之后。
pub(crate) struct ProgressTraceGuard {
    stop: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for ProgressTraceGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.stop;
        {
            let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
            *done = true;
            cvar.notify_one();
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// 加工进度每过 1% 记一步（只在完整过程记录打开时起这个线程；n110 由 10% 改细）。
fn spawn_progress_trace(params: &SendWorkerParams, total: usize) -> Option<ProgressTraceGuard> {
    let trace = params.process_trace.clone().filter(|t| t.enabled())?;
    spawn_progress_trace_with_meta(
        trace,
        params.workflow_id.clone(),
        params.progress.clone(),
        total,
        params.start_from_line,
        std::time::Duration::from_millis(500),
        params.trace_bench_source,
        params.trace_dry_run,
    )
}

#[cfg(test)]
pub(crate) fn spawn_progress_trace_with(
    trace: laser_runtime::ProcessTrace,
    workflow_id: String,
    progress: std::sync::Arc<laser_device::JobProgress>,
    total: usize,
    start_from: usize,
    interval: std::time::Duration,
) -> Option<ProgressTraceGuard> {
    spawn_progress_trace_with_meta(
        trace,
        workflow_id,
        progress,
        total,
        start_from,
        interval,
        None,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn spawn_progress_trace_with_meta(
    trace: laser_runtime::ProcessTrace,
    workflow_id: String,
    progress: std::sync::Arc<laser_device::JobProgress>,
    total: usize,
    start_from: usize,
    interval: std::time::Duration,
    bench_source: Option<crate::process_trace::BenchTraceSource>,
    dry_run: bool,
) -> Option<ProgressTraceGuard> {
    if total == 0 {
        return None;
    }
    let stop = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    let stop_worker = stop.clone();
    let handle = std::thread::Builder::new()
        .name(format!("laser-trace-{workflow_id}"))
        .spawn(move || {
            use std::sync::atomic::Ordering;
            let began = std::time::Instant::now();
            // 续雕任务从已完成的档位起算，只记后续前进的档位；每 1% 记一步（n110 由 10% 改细）
            let mut reported = (start_from.min(total) * 100 / total).min(99);
            let (lock, cvar) = &*stop_worker;
            loop {
                {
                    let done = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if *done {
                        break;
                    }
                    let (done, _) = cvar
                        .wait_timeout(done, interval)
                        .unwrap_or_else(|e| e.into_inner());
                    if *done {
                        break;
                    }
                }
                // 加工过程中只有 lines_sent 实时增长（lines_completed 在收尾/取消时才写回），
                // 两者取大值按总行数换算 1%~99% 档位（100% 由结束那一步记）。
                let sent = progress.lines_sent.load(Ordering::Relaxed);
                let completed = progress.lines_completed.load(Ordering::Relaxed);
                let current = sent.max(completed).min(total);
                let percent = (current * 100 / total).min(99);
                if percent > reported {
                    reported = percent;
                    crate::process_trace::trace_job_step_with_meta(
                        Some(&trace),
                        &workflow_id,
                        "job_progress",
                        &format!(
                            "加工进度 {percent}%：已发送 {sent} / {total} 行（用时 {} 秒）",
                            began.elapsed().as_secs()
                        ),
                        serde_json::json!({
                            "percent": percent,
                            "lines_completed": completed,
                            "lines_sent": sent,
                            "total_lines": total,
                            "start_from_line": start_from,
                            "elapsed_ms": began.elapsed().as_millis() as u64,
                            "status_report": progress.status_report(),
                        }),
                        bench_source,
                        dry_run,
                    );
                }
            }
        })
        .ok()?;
    Some(ProgressTraceGuard {
        stop,
        handle: Some(handle),
    })
}

fn job_end_step(status: &str, send_result: &serde_json::Value) -> String {
    let lines = format!(
        "{} / {} 行",
        send_result["lines_completed"].as_u64().unwrap_or(0),
        send_result["total_lines"].as_u64().unwrap_or(0)
    );
    let seconds = send_result["elapsed_ms"].as_u64().unwrap_or(0) / 1000;
    if send_result["phase"].as_str() == Some("result_unknown") {
        return format!(
            "加工结果未知（停机状态待确认）：已发送 {} / {} 行，{}",
            send_result["lines_sent"].as_u64().unwrap_or(0),
            send_result["total_lines"].as_u64().unwrap_or(0),
            send_result["error"].as_str().unwrap_or("请核实设备状态")
        );
    }
    match status {
        "completed" => format!("加工完成：{lines}，用时 {seconds} 秒"),
        "cancelled" => format!("加工已取消：完成 {lines}，用时 {seconds} 秒"),
        _ => format!(
            "加工失败：完成 {lines}，{}",
            send_result["error"].as_str().unwrap_or("原因未知")
        ),
    }
}

fn run_send_worker(mut device: SharedDeviceConnection, mut params: SendWorkerParams) {
    use std::sync::atomic::Ordering;
    let total = params.lines.len();
    let sent_mode = if params.is_offline_sd {
        "sd_offline"
    } else {
        params.mode
    };
    crate::process_trace::trace_job_step_with_meta(
        params.process_trace.as_ref(),
        &params.workflow_id,
        "job_start",
        &format!(
            "开始加工：{} 行 G-code（{}，目标 {}{}）",
            total,
            if params.is_offline_sd {
                "脱机 SD 卡"
            } else {
                "逐行下发"
            },
            params.target,
            if params.start_from_line > 0 {
                format!("，从第 {} 行续雕", params.start_from_line + 1)
            } else {
                String::new()
            }
        ),
        serde_json::json!({
            "mode": sent_mode,
            "target": params.target,
            "total_lines": total,
            "start_from_line": params.start_from_line,
            "estimated_seconds": params.raw_estimate,
            "scale_factor": params.scale_factor,
        }),
        params.trace_bench_source,
        params.trace_dry_run,
    );
    let progress_trace = spawn_progress_trace(&params, total);
    if crate::jobs::current_target_estop_epoch(&params.target_estop_epochs, &params.target)
        != params.estop_epoch
    {
        params.cancel.cancel();
    }
    let (outcome, channel_clean) = if params
        .voice_permit
        .as_ref()
        .is_some_and(|permit| !permit.load(Ordering::Acquire))
    {
        (Err("语音授权已撤销，排队中的加工未执行".to_owned()), false)
    } else if params.is_offline_sd && params.cancel.is_cancelled() {
        let _ = crate::jobs::send_emergency_stop_and_await_reset(params.job.transport.as_ref());
        (Ok(0), false)
    } else if params.is_offline_sd {
        let result = execute_sd_offline_job(&mut device, &params, total);
        if matches!(
            device.state(),
            laser_device::DeviceState::Disconnected | laser_device::DeviceState::Lost
        ) || device.last_post_reset_banner == Some(laser_device::PostResetBannerOutcome::Eof)
        {
            params
                .progress
                .connection_lost
                .store(true, Ordering::Release);
        }
        let clean = device.is_channel_clean_for_reuse();
        drop(device);
        (result, clean)
    } else {
        let lines = std::mem::take(&mut params.lines);
        execute_streaming_job(device, &params, lines)
    };

    let (status, send_result, result_unknown, fallback_estop_failed) =
        build_terminal_send_outcome(&params, sent_mode, outcome, total);
    // 立即唤醒并回收进度线程（微秒级），保证 job_progress 不会晚到排在 job_end 之后
    drop(progress_trace);
    crate::process_trace::trace_job_step_with_meta(
        params.process_trace.as_ref(),
        &params.workflow_id,
        "job_end",
        &job_end_step(status, &send_result),
        serde_json::json!({"status": status, "send_result": send_result}),
        params.trace_bench_source,
        params.trace_dry_run,
    );
    if let Some(hook) = params.on_terminal.take() {
        hook(status, &send_result);
    }
    emit_laser_event(
        &params.event_sink,
        job_terminal_event(&params.workflow_id, status, &send_result),
    );
    let launch_reservations = params.launching_workflows.clone();
    let launch_cv = params.launch_cv.clone();
    let finished_wf_id = params.workflow_id.clone();
    let final_send_result_for_launch = send_result.clone();
    let saved = finalize_workflow_record(
        params.store.as_deref(),
        &params.workflows,
        &params.calibrations,
        &params.event_sink,
        params.kind,
        &params.workflow_id,
        status,
        send_result,
    );
    if params.trace_bench_source == Some(crate::process_trace::BenchTraceSource::Dryrun) {
        params.bench_runs.finish(&params.job, status, saved);
        if params.job.cancel.is_cancelled() {
            params.recyclable_raw_transport = None;
        }
    }
    crate::jobs::finish_launch_for_record(
        &launch_reservations,
        &launch_cv,
        &finished_wf_id,
        status,
        &final_send_result_for_launch,
    );
    let twin_event_wake = params.twin_event_wake.clone();
    finish_active_send_job(
        params,
        status,
        channel_clean,
        result_unknown,
        fallback_estop_failed,
    );
    twin_event_wake.notify();
}

impl ApiService {
    /// 真实发送：打开连接 → 有界握手（$32=1 门禁）→ 后台 JobWorker 逐行下发并等待 ok。
    /// 连接或握手失败时同步返回 400，workflow 保持可再次发送。
    pub(crate) fn launch_send_job(
        &self,
        workflow_id: &str,
        gcode_path: std::path::PathBuf,
        expected_sha: &str,
        object: &serde_json::Map<String, serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
    ) -> Result<serde_json::Value, (u16, serde_json::Value)> {
        self.launch_send_job_for(
            laser_runtime::RecordKind::Workflow,
            workflow_id,
            gcode_path,
            expected_sha,
            object,
            ctx,
        )
    }

    /// 与 `launch_send_job` 相同的真实下发链路，但终态写回指定记录类型
    /// （workflow 或标定矩阵 calibration）。作业注册表按记录 id 键控，
    /// 同一设备同时只允许一个在途作业。
    pub(crate) fn launch_send_job_for(
        &self,
        kind: laser_runtime::RecordKind,
        workflow_id: &str,
        gcode_path: std::path::PathBuf,
        expected_sha: &str,
        object: &serde_json::Map<String, serde_json::Value>,
        ctx: &laser_contracts::CallerContext,
    ) -> Result<serde_json::Value, (u16, serde_json::Value)> {
        if self.is_shutdown_requested() {
            return Err((
                503,
                failure(
                    "服务正在关闭，已拒绝新的加工发送请求",
                    Some(serde_json::json!({"error_code": "host_shutting_down"})),
                ),
            ));
        }
        let voice_permit = self.voice_permit(ctx)?;
        if let Some(rejected) = self.reject_disconnected_non_workbench(object, ctx) {
            return Err(rejected);
        }
        let mark_connected = self.is_manual_workbench_caller(ctx)
            || matches!(ctx, laser_contracts::CallerContext::Approval { .. });
        // 严格模式检查点（技术书 §6.2）：workflow confirm_send / send / resume、文字任务发送、
        // 标定矩阵发送都经过这里。严格模式关闭且不是审批执行时直接走原逻辑，不读取任何额外数据（A-40）。
        if !self.strict_mode() && !matches!(ctx, laser_contracts::CallerContext::Approval { .. }) {
            return self.launch_send_job_unchecked(
                kind,
                workflow_id,
                gcode_path,
                expected_sha,
                object,
                None,
                voice_permit,
                mark_connected,
            );
        }
        let (approval_kind, label) = match kind {
            laser_runtime::RecordKind::Calibration => (
                laser_contracts::ApprovalKind::CalibrationSend,
                "发送标定矩阵",
            ),
            _ => (
                laser_contracts::ApprovalKind::WorkflowConfirmSend,
                "发送加工任务",
            ),
        };
        let facts = self.send_digest_facts(kind, expected_sha, workflow_id, object);
        let summary = send_approval_summary(label, workflow_id, &facts);
        let authority = match self.require_r3_authority(
            ctx,
            approval::R3Action {
                kind: approval_kind,
                target_record: workflow_id,
                facts,
                request: object,
                summary,
            },
        ) {
            Ok(authority) => authority,
            Err((status, body)) => {
                if status == 202
                    && let Some(lid) = object.get("_launch_id").and_then(|v| v.as_str())
                    && let Some(aid) = body.pointer("/result/approval_id").and_then(|v| v.as_str())
                {
                    self.mark_launch_waiting_approval(lid, aid)?;
                }
                return Err((status, body));
            }
        };
        let result = (|| match &authority {
            approval::R3Authority::Approval(record) => match record.connection.as_ref() {
                Some(connection) => {
                    let effective = approval::object_with_connection(object, connection);
                    // 先记“发送中”，写库失败时立即拒发，杜绝未落库盲发（#6）
                    let service = match self.approvals.clone() {
                        Some(s) => s,
                        None => {
                            return Err(approval::error_response(
                                &approval::ApprovalError::Unavailable("审批服务不可用".into()),
                            ));
                        }
                    };
                    if let Err(error) = service.mark_running(&record.approval_id, workflow_id) {
                        return Err(approval::error_response(&error));
                    }
                    let approval_id = record.approval_id.clone();
                    let hook: Option<JobTerminalHook> = Some(Box::new(
                        move |status: &str, send_result: &serde_json::Value| {
                            service.record_job_result(&approval_id, status, send_result);
                        },
                    )
                        as JobTerminalHook);
                    self.launch_send_job_unchecked(
                        kind,
                        workflow_id,
                        gcode_path,
                        expected_sha,
                        &effective,
                        hook,
                        voice_permit,
                        mark_connected,
                    )
                }
                None => Err(approval::error_response(&approval::ApprovalError::Mismatch)),
            },
            _ => self.launch_send_job_unchecked(
                kind,
                workflow_id,
                gcode_path,
                expected_sha,
                object,
                None,
                voice_permit,
                mark_connected,
            ),
        })();
        // 成功时的结果由发送线程在作业结束时写回；这里只记录没能启动的情况
        if result.is_err() {
            self.finish_r3_authority(&authority, &result, Some(workflow_id));
        }
        result
    }

    /// 发送摘要要素：记录中的材料、厚度、参数 + 门禁核对过的 G-code SHA + 发送方式（技术书 §5.4）。
    /// 只读持久化存储，不碰内存表（调用方可能正持有内存表的锁）。
    pub(crate) fn send_digest_facts(
        &self,
        kind: laser_runtime::RecordKind,
        expected_sha: &str,
        record_id: &str,
        object: &serde_json::Map<String, serde_json::Value>,
    ) -> serde_json::Map<String, serde_json::Value> {
        let payload = self
            .store
            .as_ref()
            .and_then(|store| store.get(kind, record_id).ok().flatten())
            .map(|stored| stored.payload)
            .unwrap_or(serde_json::Value::Null);
        let mut facts = approval::record_digest_facts(&payload, object);
        facts.insert(
            "gcode_sha256".into(),
            serde_json::Value::String(expected_sha.trim().to_ascii_lowercase()),
        );
        facts
    }

    fn validate_send_launch_plan(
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

    fn reserve_send_launch(
        &self,
        workflow_id: &str,
        target: &str,
        launch_id: Option<&str>,
    ) -> Result<
        (
            laser_device::CancellationToken,
            Option<LaunchReservationGuard>,
        ),
        (u16, serde_json::Value),
    > {
        let jobs = self
            .active_jobs
            .lock()
            .map_err(|_| (500, failure("活动任务注册表不可用", None)))?;
        if let Some(job) = jobs.get(workflow_id).or_else(|| {
            jobs.values()
                .find(|job| laser_device::targets_match_canonical(&job.target, target))
        }) {
            return Err((
                409,
                failure(
                    format!(
                        "设备 {target} 正在执行 workflow {}，请等待完成或先取消",
                        job.workflow_id
                    ),
                    Some(serde_json::json!({"error_code": "device_busy"})),
                ),
            ));
        }
        let canonical_target = laser_device::canonicalize_target_key(target);
        let mut reservations = self
            .launching_workflows
            .lock()
            .map_err(|_| (500, failure("发送预约表不可用", None)))?;
        let launch_token = if let Some(lid) = launch_id {
            if let Some(rec) = reservations.launches.get(lid) {
                if rec.phase == crate::jobs::LaunchPhase::Voided
                    || rec.void_requested
                    || rec.cancel.is_cancelled()
                {
                    return Err(crate::jobs::launch_voided_error());
                }
                Some(rec.cancel.clone())
            } else {
                None
            }
        } else {
            None
        };
        if let Some(existing) = reservations.active.get(workflow_id).cloned() {
            reservations
                .active_targets
                .insert(workflow_id.to_owned(), canonical_target);
            Ok((existing, None))
        } else {
            let token = launch_token.unwrap_or_default();
            reservations
                .active
                .insert(workflow_id.to_owned(), token.clone());
            reservations
                .active_targets
                .insert(workflow_id.to_owned(), canonical_target);
            drop(reservations);
            drop(jobs);
            Ok((
                token,
                Some(LaunchReservationGuard {
                    reservations: self.launching_workflows.clone(),
                    workflow_id: workflow_id.to_owned(),
                }),
            ))
        }
    }

    fn open_and_register_send_job(
        &self,
        workflow_id: &str,
        plan: &SendLaunchPlan,
        initial_line_count: usize,
        cancel: &laser_device::CancellationToken,
        estop_epoch: u64,
    ) -> Result<
        (
            std::sync::Arc<dyn laser_device::DeviceTransport>,
            Option<std::sync::Arc<dyn laser_device::DeviceTransport>>,
            std::sync::Arc<laser_device::JobProgress>,
            std::sync::Arc<ActiveJob>,
            SendPreflightGuard,
        ),
        (u16, serde_json::Value),
    > {
        use std::sync::atomic::Ordering;
        // 按设备目标串行化“复查活动任务 -> 释放旧待确认停止句柄 -> 打开独占新句柄 -> 登记 ActiveJob”，
        // 杜绝同设备并发打开双句柄（串口 DTR 复位 / Telnet 顶号），统一锁序 target_open_mutex -> active_jobs -> uncertain_jobs。
        let open_mutex = target_open_mutex(&self.target_open_locks, &plan.target);
        let _open_guard = open_mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.is_shutdown_requested() {
            return Err((
                503,
                failure(
                    "服务正在关闭，已拒绝建立新的设备连接",
                    Some(serde_json::json!({"error_code": "host_shutting_down"})),
                ),
            ));
        }
        if cancel.is_cancelled()
            || crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, &plan.target)
                != estop_epoch
        {
            cancel.cancel();
            return Err((
                409,
                failure(
                    "预检前任务已被急停/取消，未下发刀路",
                    Some(serde_json::json!({"error_code": "workflow_cancelled"})),
                ),
            ));
        }
        {
            let jobs = self
                .active_jobs
                .lock()
                .map_err(|_| (500, failure("活动任务注册表不可用", None)))?;
            if let Some(busy) = jobs.get(workflow_id).or_else(|| {
                jobs.values()
                    .find(|j| laser_device::targets_match_canonical(&j.target, &plan.target))
            }) {
                return Err((
                    409,
                    failure(
                        format!(
                            "设备 {} 正在执行 workflow {}，请等待完成或先取消",
                            plan.target, busy.workflow_id
                        ),
                        Some(serde_json::json!({"error_code": "device_busy"})),
                    ),
                ));
            }
        }
        self.check_bench_target(&plan.target)
            .map_err(crate::access::BenchMotionRejection::into_http_error)?;
        release_uncertain_target_handle(&self.uncertain_jobs, &plan.target);
        if crate::jobs::short_io_contains(&self.short_io_targets, &plan.target) {
            return Err((
                409,
                failure(
                    format!(
                        "设备 {} 正在执行连接探测或状态查询，请稍后重试",
                        plan.target
                    ),
                    Some(serde_json::json!({"error_code": "device_busy"})),
                ),
            ));
        }
        let (opened, recyclable_raw) =
            self.open_or_checkout_device_transport(&plan.spec)
                .map_err(|e| {
                    let status = if self.is_shutdown_requested() {
                        503
                    } else {
                        400
                    };
                    let code = if self.is_shutdown_requested() {
                        "host_shutting_down"
                    } else {
                        "device_unreachable"
                    };
                    (
                        status,
                        failure(
                            format!("设备连接失败 ({}): {e}", plan.target),
                            Some(serde_json::json!({"error_code": code})),
                        ),
                    )
                })?;
        let transport: std::sync::Arc<dyn laser_device::DeviceTransport> =
            std::sync::Arc::from(opened);
        // 开连接后立刻登记 ActiveJob，覆盖握手 / $CD / $X / 二次哈希复核全预检窗口，使急停与退出可实时中止
        let progress = std::sync::Arc::new(laser_device::JobProgress::default());
        progress
            .total_lines
            .store(initial_line_count, Ordering::Relaxed);
        progress
            .lines_sent
            .store(plan.start_from_line, Ordering::Relaxed);
        progress
            .start_from_line
            .store(plan.start_from_line, Ordering::Relaxed);
        let job = std::sync::Arc::new(ActiveJob {
            workflow_id: workflow_id.to_owned(),
            mode: if plan.is_offline_sd {
                "sd_offline"
            } else {
                plan.mode
            },
            target: plan.target.clone(),
            cancel: cancel.clone(),
            progress: progress.clone(),
            transport: transport.clone(),
            started_at: std::time::Instant::now(),
            spec: Some(plan.spec.clone()),
        });
        {
            let mut jobs = self
                .active_jobs
                .lock()
                .map_err(|_| (500, failure("活动任务注册表不可用", None)))?;
            if self.is_shutdown_requested() {
                return Err((
                    503,
                    failure(
                        "服务正在关闭，已中止发码预检",
                        Some(serde_json::json!({"error_code": "host_shutting_down"})),
                    ),
                ));
            }
            if let Some(busy) = jobs.get(workflow_id).or_else(|| {
                jobs.values()
                    .find(|j| laser_device::targets_match_canonical(&j.target, &plan.target))
            }) {
                return Err((
                    409,
                    failure(
                        format!(
                            "设备 {} 正在执行 workflow {}，请等待完成或先取消",
                            plan.target, busy.workflow_id
                        ),
                        Some(serde_json::json!({"error_code": "device_busy"})),
                    ),
                ));
            }
            crate::access::verify_bench_transport_latched(
                crate::process_trace::current_bench_state(),
                &self.bench_runs,
                &job,
                if plan.start_from_line > 0 {
                    "resume"
                } else {
                    "send"
                },
                false,
            )
            .map_err(crate::access::BenchMotionRejection::into_http_error)?;
            jobs.insert(workflow_id.to_owned(), job.clone());
        }
        drop(_open_guard);
        let preflight_guard = SendPreflightGuard {
            active_jobs: self.active_jobs.clone(),
            uncertain_jobs: self.uncertain_jobs.clone(),
            job: job.clone(),
            spec: plan.spec.clone(),
            armed: true,
        };
        if cancel.is_cancelled()
            || crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, &plan.target)
                != estop_epoch
        {
            cancel.cancel();
            return Err((
                409,
                failure(
                    "登记连接后检测到并发急停/取消，已发送急停 0x18 并中止下发",
                    Some(serde_json::json!({"error_code": "workflow_cancelled"})),
                ),
            ));
        }
        Ok((transport, recyclable_raw, progress, job, preflight_guard))
    }

    #[allow(clippy::too_many_arguments)]
    fn run_send_preflight(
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

    fn clear_uncertain_for_launch(
        &self,
        target: &str,
        cancel: &laser_device::CancellationToken,
    ) -> Result<Vec<std::sync::Arc<UncertainJob>>, (u16, serde_json::Value)> {
        let jobs = self
            .active_jobs
            .lock()
            .map_err(|_| (500, failure("活动任务注册表不可用", None)))?;
        if cancel.is_cancelled() {
            return Err((
                409,
                failure(
                    "预检期间任务已被取消，未下发刀路",
                    Some(serde_json::json!({"error_code": "workflow_cancelled"})),
                ),
            ));
        }
        drop(jobs);
        let mut uncertain = self
            .uncertain_jobs
            .lock()
            .map_err(|_| (500, failure("待确认停止任务表不可用", None)))?;
        let mut dropped = Vec::new();
        uncertain.retain(|_, old| {
            if laser_device::targets_match_canonical(&old.target, target) {
                dropped.push(old.clone());
                false
            } else {
                true
            }
        });
        Ok(dropped)
    }

    /// 原有的真实下发链路（不含授权检查，只能经 [`Self::launch_send_job_for`] 调用）。
    #[allow(clippy::too_many_arguments)]
    fn launch_send_job_unchecked(
        &self,
        kind: laser_runtime::RecordKind,
        workflow_id: &str,
        gcode_path: std::path::PathBuf,
        expected_sha: &str,
        object: &serde_json::Map<String, serde_json::Value>,
        on_terminal: Option<JobTerminalHook>,
        voice_permit: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
        mark_connected: bool,
    ) -> Result<serde_json::Value, (u16, serde_json::Value)> {
        use std::sync::atomic::Ordering;
        let plan = self.validate_send_launch_plan(object)?;
        let estop_epoch = crate::jobs::launch_estop_epoch(
            &self.target_estop_epochs,
            &plan.target,
            laser_contracts::request_scope::received_at(),
        )
        .map_err(crate::jobs::EstoppedSinceRequest::into_error)?;
        let launch_id = object.get("_launch_id").and_then(|v| v.as_str());
        let (cancel, _owned_reservation) =
            self.reserve_send_launch(workflow_id, &plan.target, launch_id)?;
        if self.is_shutdown_requested() {
            return Err((
                503,
                failure(
                    "服务正在关闭，已拒绝建立新的发送任务",
                    Some(serde_json::json!({"error_code": "host_shutting_down"})),
                ),
            ));
        }
        if voice_permit
            .as_ref()
            .is_some_and(|permit| !permit.load(Ordering::Acquire))
        {
            return Err((
                403,
                failure(
                    "语音设备授权已撤销，未开始加工",
                    Some(serde_json::json!({"error_code":"voice_session_revoked"})),
                ),
            ));
        }
        if cancel.is_cancelled() {
            return Err((
                409,
                failure(
                    "任务已在启动前取消，未开始发送",
                    Some(serde_json::json!({"error_code": "workflow_cancelled"})),
                ),
            ));
        }
        if plan.start_from_line > 0 && plan.is_offline_sd {
            return Err((
                400,
                failure(
                    "SD 脱机作业由控制器整文件执行，不支持按行断点续雕，请重新发起确认发送",
                    Some(serde_json::json!({"error_code": "workflow_not_resumable"})),
                ),
            ));
        }
        let bench_state = crate::process_trace::current_bench_state();
        self.check_bench_motion_allowed(bench_state)
            .map_err(crate::access::BenchMotionRejection::into_http_error)?;
        let require_dry_run_from_resume =
            object.get("_require_dry_run").and_then(|v| v.as_bool()) == Some(true);
        let require_dry_run_from_request =
            object.get("require_dry_run").and_then(|v| v.as_bool()) == Some(true);
        let require_dry_run = require_dry_run_from_resume || require_dry_run_from_request;
        let dry_run_blocked_err = || {
            if require_dry_run_from_resume {
                (
                    400,
                    failure(
                        crate::workflow::DRY_RUN_RESUME_BLOCKED_MSG,
                        Some(serde_json::json!({
                            "error_code": crate::workflow::DRY_RUN_RESUME_BLOCKED_CODE
                        })),
                    ),
                )
            } else {
                (
                    400,
                    failure(
                        crate::workflow::DRY_RUN_REQUIRED_BLOCKED_MSG,
                        Some(serde_json::json!({
                            "error_code": crate::workflow::DRY_RUN_REQUIRED_BLOCKED_CODE
                        })),
                    ),
                )
            }
        };
        if require_dry_run && !self.is_dry_run_active() {
            return Err(dry_run_blocked_err());
        }
        // 开连接前先做一轮 G-code 读取、SHA-256 校验与行准备，避免不合格/已篡改任务触发设备打开与解锁
        let initial_verified =
            read_and_verify_gcode(&gcode_path, expected_sha, plan.start_from_line)?;
        if self.is_dry_run_active() {
            check_dry_run_preflight_lines(&initial_verified.lines)?;
        }
        let (transport, recyclable_raw, progress, job, mut preflight_guard) = self
            .open_and_register_send_job(
                workflow_id,
                &plan,
                initial_verified.lines.len(),
                &cancel,
                estop_epoch,
            )?;
        // r112 / 2026-12-26 防 TOCTOU：空跑续雕及带 require_dry_run=true 的空跑开刻/试刻，
        // 必须在建连并锁存 DryRunTransport 后、发送任何第一行（含握手）之前再次确认传输层已锁存空跑策略，
        // 避免校验到建连间隙空跑过期/关闭导致真出光。
        if require_dry_run && !transport.is_dry_run_latched() {
            return Err(dry_run_blocked_err());
        }
        let mut device = laser_device::DeviceConnection::new(transport.clone());
        device.set_progress_sink(Some(progress.clone()));
        let preflight = Self::run_send_preflight(
            &mut device,
            &gcode_path,
            expected_sha,
            object,
            &plan,
            &cancel,
            &progress,
            &self.target_estop_epochs,
            estop_epoch,
        )?;
        match self.preflight_query_and_register_identity(
            &mut device,
            &plan.spec,
            &cancel,
            estop_epoch,
        ) {
            crate::machine_registry::PreflightIdentityOutcome::Ok => {
                // 读完身份后名册已反映这台真实机器（含同址换机），按实际目标再核对一次预览绑定的机器
                if let Some(binding) = object.get(crate::materials::PREVIEW_MACHINE_BINDING_KEY) {
                    let bound = serde_json::json!({ "artifacts": { "machine_binding": binding } });
                    self.verify_preview_machine_binding(&bound, &plan.spec)?;
                }
            }
            crate::machine_registry::PreflightIdentityOutcome::Cancelled => {
                return Err((
                    409,
                    failure(
                        "预检读取机器身份期间收到急停/取消，未启动发送线程",
                        Some(serde_json::json!({"error_code": "workflow_cancelled"})),
                    ),
                ));
            }
            crate::machine_registry::PreflightIdentityOutcome::NotReady(msg) => {
                return Err((
                    400,
                    failure(
                        msg,
                        Some(serde_json::json!({"error_code": "device_not_ready"})),
                    ),
                ));
            }
        }
        if cancel.is_cancelled()
            || crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, &plan.target)
                != estop_epoch
        {
            cancel.cancel();
            return Err((
                409,
                failure(
                    "预检完成前收到急停/取消，未启动发送线程",
                    Some(serde_json::json!({"error_code": "workflow_cancelled"})),
                ),
            ));
        }
        if voice_permit
            .as_ref()
            .is_some_and(|permit| !permit.load(Ordering::Acquire))
        {
            return Err((
                403,
                failure(
                    "预检期间设备授权已撤销，未开始加工",
                    Some(serde_json::json!({"error_code":"voice_session_revoked"})),
                ),
            ));
        }
        if self.is_shutdown_requested() {
            return Err((
                503,
                failure(
                    "服务正在关闭，已终止启动",
                    Some(serde_json::json!({"error_code": "host_shutting_down"})),
                ),
            ));
        }
        let dry_run_policy = device.transport.dry_run_policy();
        // SD 脱机文件与流式发送使用同一功率标尺与空跑策略：空跑时改写为 S0 + 限速；
        // 设备 $30 不是 1000 时上传按标尺换算后的已校验行，并以实际上传字节的 SHA-256 做固件侧哈希门禁。
        let (sd_upload_bytes, sd_upload_sha) = sd_offline_upload_payload(
            preflight.verified.bytes,
            &preflight.verified.sha256,
            &preflight.verified.lines,
            preflight.scale_factor,
            dry_run_policy,
        );
        let cleared_uncertain = self.clear_uncertain_for_launch(&plan.target, &cancel)?;
        let preflight_warnings = preflight.warnings;
        let total = preflight.verified.lines.len();
        let mut initial_result = serde_json::json!({
            "success": true,
            "running": true,
            "mode": plan.mode,
            "target": plan.target,
            "lines_sent": plan.start_from_line,
            "total_lines": total,
            "resumed": plan.start_from_line > 0,
            "elapsed_ms": 0,
        });
        if let Some(map) = initial_result.as_object_mut() {
            if dry_run_policy.is_some() {
                map.insert("dry_run".into(), serde_json::json!(true));
            }
            if plan.start_from_line > 0 {
                map.insert(
                    "start_from_line".into(),
                    serde_json::json!(plan.start_from_line),
                );
            }
            if !preflight_warnings.is_empty() {
                map.insert("warnings".into(), serde_json::json!(preflight_warnings));
            }
            if preflight.has_air_commands {
                map.insert("air_assist_used".into(), serde_json::json!(true));
            }
            if let Some(notice) = preflight.air_assist_notice.as_ref() {
                map.insert("air_assist_notice".into(), serde_json::json!(notice));
            }
        }
        // 先存好“开始刻”，再出光（r147 修订）：从写库到发送线程启动全程持记录转换锁；
        // 存不下就在这里返回，线程不启动，设备收不到任何刀路行。
        let transition = crate::workflow::record_transition_guard_for(workflow_id);
        let saved = self.save_sending_record(
            kind,
            workflow_id,
            launch_id,
            &plan,
            initial_result,
            expected_sha,
            &cancel,
        )?;
        // 同一记录新的发送已落盘，旧的还原请求即使没有编号也不得再生效。
        self.pending_restores
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(workflow_id);
        // 原子提交点：与并发 `void` 在启动互斥锁下严格排他，作废先到则还原记录并拒发。
        if let Some(lid) = launch_id
            && let Err(voided) = self.commit_launch_started(lid, workflow_id, &job)
        {
            self.restore_unlaunched_record(saved);
            return Err(voided);
        }
        preflight_guard.armed = false;
        drop(cleared_uncertain);
        drop(transport);
        // 工时自校准（r40）：预览时的原始估算，作业正常完成后与实际用时比较（只读持久化存储，不碰内存表）
        let raw_estimate = self
            .store
            .as_ref()
            .and_then(|store| store.get(kind, workflow_id).ok().flatten())
            .and_then(|record| crate::time_calibration::record_raw_estimate(&record.payload));
        for warning in &preflight_warnings {
            emit_laser_event(
                &self.event_sink,
                LaserEvent {
                    level: LaserEventLevel::Warn,
                    text: format!("加工风险提醒（{}）：{warning}", plan.target),
                    hint: None,
                    detail: None,
                },
            );
        }
        let worker_params = SendWorkerParams {
            kind,
            workflow_id: workflow_id.to_owned(),
            launch_id: launch_id.map(str::to_owned),
            mode: plan.mode,
            target: plan.target.clone(),
            spec: plan.spec.clone(),
            is_offline_sd: plan.is_offline_sd,
            sd_http_port: plan.sd_http_port,
            sd_upload_bytes,
            sd_upload_sha,
            lines: preflight.verified.lines,
            scale_factor: preflight.scale_factor,
            start_from_line: plan.start_from_line,
            origin_mpos: preflight.origin_mpos,
            current_mpos: preflight.current_mpos,
            warnings: preflight_warnings.clone(),
            air_assist_notice: preflight.air_assist_notice.clone(),
            raw_estimate,
            runtime_path: self.runtime_path.clone(),
            object: object.clone(),
            cancel,
            progress,
            job,
            voice_permit,
            on_terminal,
            store: self.store.clone(),
            process_trace: self.process_trace().cloned(),
            trace_bench_source: crate::process_trace::current_bench_source(),
            bench_runs: self.bench_runs.clone(),
            trace_dry_run: dry_run_policy.is_some() || self.is_dry_run_active(),
            dry_run: dry_run_policy.is_some(),
            workflows: self.workflows.clone(),
            calibrations: self.calibrations.clone(),
            active_jobs: self.active_jobs.clone(),
            uncertain_jobs: self.uncertain_jobs.clone(),
            launching_workflows: self.launching_workflows.clone(),
            launch_cv: self.launch_cv.clone(),
            manual_air_off_alerts: self.manual_air_off_alerts.clone(),
            target_estop_epochs: self.target_estop_epochs.clone(),
            estop_epoch,
            shutdown_requested: self.shutdown_requested.clone(),
            event_sink: self.event_sink.clone(),
            recyclable_raw_transport: recyclable_raw,
            persistent_session: self.persistent_session.clone(),
            laser_connected: self.laser_connected.clone(),
            laser_connected_target: self.laser_connected_target.clone(),
            short_io_targets: self.short_io_targets.clone(),
            target_open_locks: self.target_open_locks.clone(),
            guardian_wake: self.guardian_wake.clone(),
            twin_event_wake: self.twin_event_wake.clone(),
        };
        let verified_limits_json = mark_connected
            .then(|| crate::connection::machine_limits_to_json(&device.travel_limits))
            .flatten();
        let verified_air_json = mark_connected
            .then(|| crate::connection::air_assist_capability_json(device.air_assist_capability()));
        // 握手与预检期间工作台可能已连上另一台机器：那时不覆盖它的连通态与记住的连接
        let other_target_connected = mark_connected && {
            let our_key = crate::machine_profiles::connection_target_key(&plan.spec);
            self.is_laser_connected()
                && self
                    .laser_connected_target
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .as_ref()
                    .is_some_and(|cur| cur.target_key != our_key)
        };
        if mark_connected && !other_target_connected {
            // 预检已完整通过，必须在启动后台发送线程前写入连通态与记住的能力：
            // 防止极快完结的 worker 在 `recycle_clean_raw_transport` 时读到旧的未连通/旧目标而丢弃持久句柄，
            // 也防止 worker 启动后立即失联却被父线程稍后反向覆写回已连接。
            self.set_laser_connected_spec(&plan.spec);
            self.remember_verified_connection_with_capabilities(
                &plan.spec,
                verified_limits_json.as_ref(),
                verified_air_json.as_ref(),
            );
        }
        let spawn_worker = || {
            #[cfg(test)]
            if self.fail_next_send_spawn.swap(false, Ordering::AcqRel) {
                return Err(std::io::Error::other("测试注入线程创建失败"));
            }
            std::thread::Builder::new()
                .name(format!("laser-send-{workflow_id}"))
                .spawn(move || run_send_worker(device, worker_params))
        };
        if let Err(e) = spawn_worker() {
            if let Ok(mut jobs) = self.active_jobs.lock() {
                jobs.remove(workflow_id);
            }
            if let Some(lid) = launch_id {
                self.rollback_launch_spawn_failed(
                    lid,
                    workflow_id,
                    &format!("无法启动发送线程: {e}"),
                );
            }
            self.restore_unlaunched_record(saved);
            return Err((500, failure(format!("无法启动发送线程: {e}"), None)));
        }
        drop(transition);
        self.notify_twin_events();
        Ok(saved.payload)
    }

    /// 出光之前把任务写成 `sending`（本次启动编号、目标、起始行）。读或写失败都返回 500，调用方不得启动线程。
    /// 必须持 [`crate::workflow::record_transition_guard_for`] 调用：取消请求在同一把锁下置位取消令牌并改写状态。
    #[allow(clippy::too_many_arguments)]
    fn save_sending_record(
        &self,
        kind: laser_runtime::RecordKind,
        record_id: &str,
        launch_id: Option<&str>,
        plan: &SendLaunchPlan,
        mut send_result: serde_json::Value,
        gcode_sha: &str,
        cancel: &laser_device::CancellationToken,
    ) -> Result<SavedSendingRecord, (u16, serde_json::Value)> {
        if cancel.is_cancelled() {
            return Err((
                409,
                failure(
                    "启动前任务已被取消，未下发刀路",
                    Some(serde_json::json!({"error_code": "workflow_cancelled"})),
                ),
            ));
        }
        let (label, error_code) = match kind {
            laser_runtime::RecordKind::Calibration => ("标定矩阵", "calibration_persist_failed"),
            laser_runtime::RecordKind::Workflow => ("workflow", "workflow_persist_failed"),
        };
        let not_saved = |reason: String| {
            (
                500,
                failure(
                    format!("保存 {label} 状态失败（{reason}），没有开始刻，设备未收到刀路"),
                    Some(serde_json::json!({"error_code": error_code})),
                ),
            )
        };
        let before = self
            .with_effective_store(|store| store.get(kind, record_id))
            .map_err(|error| not_saved(format!("{error:?}")))?
            .ok_or_else(|| not_saved("记录不存在".into()))?;
        let mut next = before.clone();
        next.status = Some("sending".into());
        let Some(map) = next.payload.as_object_mut() else {
            return Err(not_saved("记录内容损坏".into()));
        };
        if let Some(sr) = send_result.as_object_mut() {
            crate::jobs::begin_run_launch_ids(map.get("send_result"), sr, launch_id);
        }
        crate::workflow::apply_sending_state(map, send_result, gcode_sha);
        if kind == laser_runtime::RecordKind::Calibration {
            if let Some(m) = self.machine_summary_for_target(&plan.target) {
                map.insert("machine_id".into(), serde_json::json!(m.id));
                map.insert("machine_name".into(), serde_json::json!(m.display_name));
            } else if map
                .get("machine_name")
                .and_then(|v| v.as_str())
                .is_none_or(|s| s.trim().is_empty())
            {
                map.insert("machine_name".into(), serde_json::json!(plan.target));
            }
            map.insert("job_id".into(), serde_json::json!(record_id));
            map.insert(
                "probe".into(),
                serde_json::json!({"connected": true, "mode": plan.mode, "summary": "握手通过（$32=1），已开始逐行下发"}),
            );
        }
        self.with_effective_store(|store| store.put(&next))
            .map_err(|error| not_saved(format!("{error:?}")))?;
        Ok(SavedSendingRecord {
            before,
            payload: next.payload,
        })
    }

    /// 调用方持记录转换锁。只撤回本次启动写入、此后未再变化的字段。
    fn restore_unlaunched_record(&self, saved: SavedSendingRecord) {
        let before = &saved.before;
        let restored = self.with_effective_store(|store| {
            let Some(mut latest) = store.get(before.kind, &before.id)? else {
                return Ok(());
            };
            if latest.status.as_deref() != Some("sending")
                || latest.payload["status"] != "sending"
                || latest.payload["send_result"] != saved.payload["send_result"]
            {
                return Ok(());
            }
            let map = latest.payload.as_object_mut().expect("已核对发送状态");
            for (key, value) in saved.payload.as_object().expect("已保存发送状态") {
                if map.get(key) == Some(value) && before.payload.get(key) != Some(value) {
                    if let Some(old) = before.payload.get(key) {
                        map.insert(key.clone(), old.clone());
                    } else {
                        map.remove(key);
                    }
                }
            }
            latest.status = before.status.clone();
            store.put(&latest)
        });
        if let Err(error) = restored {
            laser_runtime::app_log::warn(
                "laser-api",
                format!(
                    "任务 {} 没有开始刻，还原失败，查询时重试: {error:?}",
                    before.id
                ),
            );
            self.pending_restores
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(before.id.clone(), saved);
        }
    }

    pub(crate) fn retry_unlaunched_restore(&self, id: &str) {
        let pending = || {
            self.pending_restores
                .lock()
                .unwrap_or_else(|p| p.into_inner())
        };
        if !pending().contains_key(id) {
            return;
        }
        let _transition = crate::workflow::record_transition_guard_for(id);
        let saved = pending().remove(id);
        if let Some(saved) = saved {
            self.restore_unlaunched_record(saved);
        }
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

/// 审批卡上的发送摘要（技术书 §9.5.2）：内容、材料、参数与发送方式；不含文件路径与设备地址。
fn send_approval_summary(
    label: &str,
    record_id: &str,
    facts: &serde_json::Map<String, serde_json::Value>,
) -> String {
    let mut parts = vec![format!("{label} {record_id}")];
    if let Some(material) = facts
        .get("material")
        .and_then(|v| v.as_str())
        .filter(|v| !v.trim().is_empty())
    {
        match facts.get("thickness_mm").and_then(|v| v.as_f64()) {
            Some(thickness) => parts.push(format!("{material} {thickness} mm")),
            None => parts.push(material.to_owned()),
        }
    }
    if let Some(params) = facts.get("params").and_then(|v| v.as_object()) {
        let mut items = Vec::new();
        for (key, label) in [
            ("power", "功率"),
            ("laser_max_power", "最大功率"),
            ("feed_rate", "速度"),
            ("passes", "遍数"),
        ] {
            if let Some(value) = params.get(key).filter(|v| !v.is_null()) {
                items.push(format!("{label} {value}"));
            }
        }
        if !items.is_empty() {
            parts.push(items.join("，"));
        }
    }
    if let Some(layers) = facts.get("layers").and_then(|v| v.as_array())
        && !layers.is_empty()
    {
        let mut layer_parts = Vec::new();
        for layer in layers {
            let layer_name = layer
                .get("label")
                .and_then(|v| v.as_str())
                .or_else(|| layer.get("kind").and_then(|v| v.as_str()))
                .unwrap_or("图层");
            let mut seg = layer_name.to_owned();
            if let Some(pct) = layer.get("power_percent").filter(|v| !v.is_null()) {
                seg.push_str(&format!(" 功率 {pct}%"));
            } else if let Some(p) = layer.get("power").filter(|v| !v.is_null()) {
                seg.push_str(&format!(" 功率 {p}"));
            }
            if let Some(f) = layer.get("feed_rate").filter(|v| !v.is_null()) {
                seg.push_str(&format!(" 速度 {f}"));
            }
            if let Some(passes) = layer.get("passes").filter(|v| !v.is_null()) {
                seg.push_str(&format!(" {passes} 遍"));
            }
            let air_on = layer.get("air").and_then(|v| v.as_bool()).unwrap_or(false);
            if air_on {
                if let Some(cmd) = layer.get("air_command").and_then(|v| v.as_str()) {
                    seg.push_str(&format!(" 气泵开({cmd})"));
                } else {
                    seg.push_str(" 气泵开");
                }
            } else {
                seg.push_str(" 气泵关");
            }
            layer_parts.push(seg);
        }
        parts.push(layer_parts.join(" → "));
    } else if let Some(air) = facts.get("air_assist").and_then(|v| v.as_object())
        && air.get("used").and_then(|v| v.as_bool()) == Some(true)
    {
        if let Some(cmd) = air.get("command").and_then(|v| v.as_str()) {
            parts.push(format!("气泵开({cmd})"));
        } else {
            parts.push("气泵开".into());
        }
    }
    if let Some(notice) = facts
        .get("air_assist_notice")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(notice.to_owned());
    }
    if let Some(mode) = facts.get("send_mode").and_then(|v| v.as_str()) {
        parts.push(if mode == "sd_offline" {
            "脱机 SD 卡加工".into()
        } else {
            "逐行发送".into()
        });
    }
    if let Some(line) = facts.get("start_from_line").and_then(|v| v.as_u64()) {
        parts.push(format!("从第 {line} 行继续"));
    }
    parts.join("；")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finished_dry_run_params(
        runtime: &std::path::Path,
        transport: std::sync::Arc<dyn laser_device::DeviceTransport>,
    ) -> SendWorkerParams {
        let cancel = laser_device::CancellationToken::default();
        let progress = std::sync::Arc::new(laser_device::JobProgress::default());
        progress
            .lines_completed
            .store(10, std::sync::atomic::Ordering::Release);
        let job = std::sync::Arc::new(ActiveJob {
            workflow_id: "wf-dry-cal".into(),
            mode: "network",
            target: "10.0.2.10:23".into(),
            progress: progress.clone(),
            cancel: cancel.clone(),
            transport,
            started_at: std::time::Instant::now() - std::time::Duration::from_secs(25),
            spec: None,
        });
        SendWorkerParams {
            kind: laser_runtime::RecordKind::Workflow,
            workflow_id: "wf-dry-cal".into(),
            launch_id: None,
            mode: "network",
            target: "10.0.2.10:23".into(),
            spec: laser_device::ConnectionSpec::Tcp {
                host: "10.0.2.10".into(),
                port: 23,
            },
            is_offline_sd: false,
            sd_http_port: 80,
            sd_upload_bytes: Vec::new(),
            sd_upload_sha: String::new(),
            lines: vec!["G0 X0 Y0".into(); 10],
            scale_factor: 1.0,
            start_from_line: 0,
            origin_mpos: None,
            current_mpos: None,
            warnings: Vec::new(),
            air_assist_notice: None,
            // 实际 25 秒、预估 10 秒：比值 2.5 落在 RATIO_SANITY (0.2..=5.0) 之内，若不排除空跑必被收录
            raw_estimate: Some(10.0),
            runtime_path: Some(runtime.to_path_buf()),
            object: serde_json::Map::new(),
            cancel,
            progress,
            job,
            voice_permit: None,
            on_terminal: None,
            store: None,
            process_trace: None,
            trace_bench_source: None,
            bench_runs: Default::default(),
            trace_dry_run: true,
            dry_run: true,
            workflows: Default::default(),
            calibrations: Default::default(),
            active_jobs: Default::default(),
            uncertain_jobs: Default::default(),
            launching_workflows: Default::default(),
            launch_cv: Default::default(),
            manual_air_off_alerts: Default::default(),
            target_estop_epochs: Default::default(),
            estop_epoch: 0,
            shutdown_requested: Default::default(),
            event_sink: Default::default(),
            recyclable_raw_transport: None,
            persistent_session: Default::default(),
            laser_connected: Default::default(),
            laser_connected_target: Default::default(),
            short_io_targets: Default::default(),
            target_open_locks: Default::default(),
            guardian_wake: std::sync::Arc::new(crate::guardian::GuardianWake::new()),
            twin_event_wake: std::sync::Arc::new(crate::guardian::GuardianWake::new()),
        }
    }

    /// 急停重开串口前只等任务句柄放开，所以底层连接不能比它晚放。
    #[test]
    fn raw_link_is_let_go_before_the_job_handle_when_a_job_does_not_finish() {
        struct Handle {
            raw: std::sync::Weak<dyn laser_device::DeviceTransport>,
            raw_still_held: std::sync::Arc<std::sync::Mutex<Option<bool>>>,
        }
        impl laser_device::DeviceTransport for Handle {
            fn write_line(&self, _line: &str) -> Result<(), String> {
                Ok(())
            }
            fn write_realtime(
                &self,
                _command: laser_device::RealtimeCommand,
            ) -> Result<(), String> {
                Ok(())
            }
            fn read_line(&self) -> Result<Option<String>, String> {
                Ok(None)
            }
        }
        impl Drop for Handle {
            fn drop(&mut self) {
                *self.raw_still_held.lock().unwrap() = Some(self.raw.strong_count() > 0);
            }
        }
        let raw: std::sync::Arc<dyn laser_device::DeviceTransport> =
            std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new()));
        let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
        let handle = std::sync::Arc::new(Handle {
            raw: std::sync::Arc::downgrade(&raw),
            raw_still_held: seen.clone(),
        });
        let mut params = finished_dry_run_params(std::path::Path::new(""), handle);
        params.recyclable_raw_transport = Some(raw);
        params
            .progress
            .connection_lost
            .store(true, std::sync::atomic::Ordering::Release);
        finish_active_send_job(params, "failed", false, false, false);
        assert_eq!(*seen.lock().unwrap(), Some(false));
    }

    #[test]
    fn completed_dry_run_job_never_records_time_calibration_sample() {
        let temp = tempfile::tempdir().unwrap();
        let runtime = temp.path().join("runtime");
        std::fs::create_dir_all(&runtime).unwrap();

        let fake: std::sync::Arc<dyn laser_device::DeviceTransport> =
            std::sync::Arc::new(laser_device::FakeGrbl::new(Vec::<String>::new()));
        let dry_state = std::sync::Arc::new(laser_device::DryRunState::new(1000));
        dry_state.enable(Some(1000)).unwrap();
        let dry_transport: std::sync::Arc<dyn laser_device::DeviceTransport> =
            std::sync::Arc::new(laser_device::DryRunTransport::wrap(fake, dry_state));
        let params = finished_dry_run_params(&runtime, dry_transport);

        let (status, send_result, _, _) =
            build_terminal_send_outcome(&params, "network", Ok(10), 10);
        assert_eq!(status, "completed");
        assert_eq!(send_result["dry_run"], true);
        assert_eq!(
            send_result["time_calibration"],
            serde_json::json!({"recorded": false, "reason": "dry_run"}),
            "空跑任务完工不得写入工时校准样本: {send_result}"
        );
        let settings = read_runtime_settings(Some(&runtime));
        assert!(
            !settings.contains_key(crate::time_calibration::SETTINGS_KEY),
            "空跑任务不得污染 settings.json 工时校准表: {settings:?}"
        );
    }
}
