use super::*;

pub(super) fn build_terminal_send_outcome(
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

pub(super) fn finish_active_send_job(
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
                    generation: Default::default(),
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

impl ApiService {
    /// 出光之前把任务写成 `sending`（本次启动编号、目标、起始行）。读或写失败都返回 500，调用方不得启动线程。
    /// 必须持 [`crate::workflow::record_transition_guard_for`] 调用：取消请求在同一把锁下置位取消令牌并改写状态。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn save_sending_record(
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
    pub(super) fn restore_unlaunched_record(&self, saved: SavedSendingRecord) {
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
}
