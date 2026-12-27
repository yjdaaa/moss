use super::*;

/// SD 脱机：固件没有返回文件哈希时拒绝 `$SD/Run`（无法确认机器端文件就是确认过的刀路）。
const SD_HASH_UNAVAILABLE: &str = "固件没有返回 SD 文件的哈希（未启用 HashFS），无法确认机器端文件与确认的刀路一致，已拒绝启动；请在固件中启用 HashFS，或改用逐行发送";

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

pub(super) fn run_send_worker(mut device: SharedDeviceConnection, mut params: SendWorkerParams) {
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
