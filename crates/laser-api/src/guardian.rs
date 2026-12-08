use super::*;

pub(crate) struct GuardianWake {
    seq: std::sync::Mutex<u64>,
    cv: std::sync::Condvar,
}

impl GuardianWake {
    pub(crate) fn new() -> Self {
        Self {
            seq: std::sync::Mutex::new(0),
            cv: std::sync::Condvar::new(),
        }
    }

    pub(crate) fn current_seq(&self) -> u64 {
        *self
            .seq
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn notify(&self) {
        let mut guard = self
            .seq
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = guard.wrapping_add(1);
        drop(guard);
        self.cv.notify_all();
    }

    pub(crate) fn wait_timeout_since(&self, seen_seq: u64, timeout: Option<std::time::Duration>) {
        let guard = self
            .seq
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *guard != seen_seq {
            return;
        }
        match timeout {
            Some(dur) if dur.is_zero() => {}
            Some(dur) => {
                let _ = self
                    .cv
                    .wait_timeout_while(guard, dur, |cur| *cur == seen_seq);
            }
            None => {
                drop(self.cv.wait_while(guard, |cur| *cur == seen_seq));
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct GuardianConfig {
    /// 已连接激光机时的空闲在位巡检周期（默认 10 秒）。
    pub presence_interval: std::time::Duration,
    /// Wi-Fi 网络模式单次探活失败后的复核间隔（连续两次失败才判掉线，防单包无线抖动误报；默认 1.5 秒）。
    pub tcp_retry_delay: std::time::Duration,
    /// 过程记录所在磁盘剩余空间缓存刷新周期（默认 60 秒）。
    pub disk_check_interval: std::time::Duration,
    /// 跨天 / 长时挂机空闲垃圾回收周期（默认 6 小时；自然日跨天时也会触发一次）。
    pub maintenance_interval: std::time::Duration,
}

impl Default for GuardianConfig {
    fn default() -> Self {
        Self {
            presence_interval: std::time::Duration::from_secs(10),
            tcp_retry_delay: std::time::Duration::from_millis(1500),
            disk_check_interval: std::time::Duration::from_secs(60),
            maintenance_interval: std::time::Duration::from_secs(6 * 3600),
        }
    }
}

fn min_sleep(slot: &mut Option<std::time::Duration>, candidate: std::time::Duration) {
    *slot = Some(match *slot {
        Some(prev) => prev.min(candidate),
        None => candidate,
    });
}

impl ApiService {
    pub(crate) fn notify_background_guardian(&self) {
        self.guardian_wake.notify();
    }

    pub(crate) fn bind_approval_wake_hook(&self) {
        if let Some(approvals) = self.approvals.as_ref() {
            let wake = self.guardian_wake.clone();
            approvals.bind_wake_hook(std::sync::Arc::new(move || wake.notify()));
        }
    }

    /// 刷新过程记录目录的剩余磁盘低空间缓存（30 秒内 `ProcessTrace::disk_status` 自带底层读数缓存）。
    pub(crate) fn refresh_low_disk_cache(&self) -> bool {
        let low = self
            .process_trace
            .as_ref()
            .is_some_and(|trace| trace.disk_status().low);
        self.low_disk_cached
            .store(low, std::sync::atomic::Ordering::Release);
        low
    }

    pub(crate) fn is_process_trace_low_disk(&self) -> Option<bool> {
        self.process_trace.as_ref()?;
        Some(
            self.low_disk_cached
                .load(std::sync::atomic::Ordering::Acquire),
        )
    }

    pub(crate) fn has_any_inflight_activity(&self) -> bool {
        self.active_jobs.lock().is_ok_and(|jobs| !jobs.is_empty())
            || self
                .uncertain_jobs
                .lock()
                .is_ok_and(|jobs| !jobs.is_empty())
            || self
                .launching_workflows
                .lock()
                .is_ok_and(|state| !state.active.is_empty())
            || self
                .short_io_targets
                .lock()
                .is_ok_and(|targets| !targets.is_empty())
    }

    /// 长时挂机空闲期自动执行一次与进程启动一致的数据库定额清理、对话保留期清理、7 天孤儿生成文件回收与过程记录到期清理。
    /// 分段短持锁并把文件系统目录扫描与删除放在无数据库锁状态下执行，避免阻塞内置语音急停授权查询（`voice_session_allowed`）；若中途出现设备活动，立即中断让路返回 `false`。
    pub(crate) fn run_idle_maintenance(&self) -> bool {
        if self.is_shutdown_requested() || self.has_any_inflight_activity() {
            return false;
        }
        if let Some(db_mutex) = self.runtime_db.as_ref() {
            let retention_days = match self.process_trace() {
                Some(trace) => trace.retention_days(),
                None => self.runtime_path.as_deref().map_or(0, |dir| {
                    laser_runtime::process_trace::read_settings_or_safe_default(dir).1
                }),
            };
            let generated_dirs = self.collect_prunable_generated_dirs();
            let dir_refs: Vec<&std::path::Path> = generated_dirs
                .iter()
                .map(std::path::PathBuf::as_path)
                .collect();
            let now_secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);

            if let Ok(db) = db_mutex.lock() {
                let _ = db.prune_historical_records(now_secs);
            }
            if self.is_shutdown_requested() || self.has_any_inflight_activity() {
                return false;
            }
            if let Some(cutoff_ms) = laser_runtime::retention::cutoff_ms_now(retention_days)
                && let Ok(db) = db_mutex.lock()
            {
                let _ = db.prune_voice_chat_logs_before(cutoff_ms);
            }
            if self.is_shutdown_requested() || self.has_any_inflight_activity() {
                return false;
            }
            if !dir_refs.is_empty() {
                let referenced = match self.read_db.as_ref() {
                    Some(ro_mutex) => ro_mutex
                        .lock()
                        .ok()
                        .and_then(|ro| ro.collect_referenced_artifact_names().ok()),
                    None => db_mutex
                        .lock()
                        .ok()
                        .and_then(|db| db.collect_referenced_artifact_names().ok()),
                };
                if let Some(referenced) = referenced {
                    if self.is_shutdown_requested() || self.has_any_inflight_activity() {
                        return false;
                    }
                    let _ = laser_runtime::RuntimeDb::prune_orphan_generated_files_with_refs(
                        &dir_refs,
                        &referenced,
                        now_secs,
                    );
                }
            }
        }
        if let Some(trace) = self.process_trace() {
            trace.sweep();
        }
        self.refresh_low_disk_cache();
        true
    }

    fn collect_prunable_generated_dirs(&self) -> Vec<std::path::PathBuf> {
        let upload_canon = self
            .upload_root
            .as_ref()
            .and_then(|p| std::fs::canonicalize(p).ok());
        let is_upload_dir = |candidate: &std::path::Path| -> bool {
            if self
                .upload_root
                .as_deref()
                .is_some_and(|up| up == candidate)
            {
                return true;
            }
            if candidate
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("uploads"))
            {
                return true;
            }
            if let (Some(up_c), Ok(cand_c)) =
                (upload_canon.as_ref(), std::fs::canonicalize(candidate))
                && up_c == &cand_c
            {
                return true;
            }
            false
        };
        let mut dirs = Vec::new();
        for cand in self.generated_root.iter().chain(self.preview_roots.iter()) {
            if !is_upload_dir(cand) && !dirs.contains(cand) {
                dirs.push(cand.clone());
            }
        }
        dirs
    }

    /// 幂等启动 `ApiService` 专属后台守护线程 `moss-bg-guardian`：
    /// 仅持有 `Weak<ApiService>`，无事时睡在 `Condvar` 上零空转；当 `ApiService` 释放或 `shutdown_requested` 置位时立即唤醒退出。
    pub fn spawn_background_guardian(service: &std::sync::Arc<Self>) {
        service.bind_approval_wake_hook();
        if service
            .guardian_started
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            service.notify_background_guardian();
            return;
        }
        service.refresh_low_disk_cache();
        let weak = std::sync::Arc::downgrade(service);
        let wake = service.guardian_wake.clone();
        let shutdown = service.shutdown_requested.clone();
        let cfg = service.guardian_config;
        let spawned = std::thread::Builder::new()
            .name("moss-bg-guardian".into())
            .spawn(move || guardian_loop(weak, wake, shutdown, cfg));
        if spawned.is_err() {
            service
                .guardian_started
                .store(false, std::sync::atomic::Ordering::Release);
        }
    }
}

fn guardian_loop(
    weak: std::sync::Weak<ApiService>,
    wake: std::sync::Arc<GuardianWake>,
    shutdown: std::sync::Arc<std::sync::atomic::AtomicBool>,
    cfg: GuardianConfig,
) {
    let mut was_connected = false;
    let mut last_presence_at: Option<std::time::Instant> = None;
    let mut last_disk_at: Option<std::time::Instant> = None;
    let mut last_maint_at = std::time::Instant::now();
    let (mut last_maint_day, _) = laser_runtime::retention::local_day_and_until_next_midnight();

    loop {
        if shutdown.load(std::sync::atomic::Ordering::Acquire) {
            break;
        }
        let seen_seq = wake.current_seq();
        let Some(service) = weak.upgrade() else {
            break;
        };
        if service.is_shutdown_requested() {
            break;
        }

        let mut next_sleep: Option<std::time::Duration> = None;

        // 1. 激光机空闲期掉线与多设备实时状态自动巡检（仅在已连接时激活周期；未连接时零轮询）
        if service.is_laser_connected() {
            let effective_presence_interval =
                if service.live_machine_status_is_non_idle_or_deferred() {
                    cfg.presence_interval
                        .min(std::time::Duration::from_millis(450))
                } else if service.has_persistent_session() {
                    cfg.presence_interval
                        .min(std::time::Duration::from_millis(1500))
                } else {
                    cfg.presence_interval
                };
            if !was_connected {
                was_connected = true;
                last_presence_at = Some(std::time::Instant::now());
                min_sleep(&mut next_sleep, effective_presence_interval);
            } else {
                let elapsed = last_presence_at
                    .map(|at| at.elapsed())
                    .unwrap_or(effective_presence_interval);
                if elapsed >= effective_presence_interval {
                    let _ = service.check_connected_target_presence_with_retry(cfg.tcp_retry_delay);
                    if service.is_shutdown_requested() {
                        break;
                    }
                    last_presence_at = Some(std::time::Instant::now());
                    was_connected = service.is_laser_connected();
                    if was_connected {
                        let next_interval = if service.live_machine_status_is_non_idle_or_deferred()
                        {
                            cfg.presence_interval
                                .min(std::time::Duration::from_millis(450))
                        } else if service.has_persistent_session() {
                            cfg.presence_interval
                                .min(std::time::Duration::from_millis(1500))
                        } else {
                            cfg.presence_interval
                        };
                        min_sleep(&mut next_sleep, next_interval);
                    }
                } else {
                    min_sleep(&mut next_sleep, effective_presence_interval - elapsed);
                }
            }
        } else {
            was_connected = false;
            last_presence_at = None;
        }

        // 2. 真机空跑 60 分钟到期主动结算与诊断事件留痕
        let dry_snap = service.dry_run_snapshot();
        if dry_snap.enabled {
            min_sleep(
                &mut next_sleep,
                std::time::Duration::from_secs(dry_snap.remaining_seconds.max(1)),
            );
        }

        // 3. 严格模式审批单（approvals）到期自动落库与审计（无未结审批时返回 None 不空转）
        if let Some(approvals) = service.approvals.as_ref()
            && let Ok((_, Some(delay))) = approvals.expire_due_and_next_delay()
        {
            min_sleep(&mut next_sleep, delay);
        }

        // 4. 过程记录磁盘低空间缓存刷新与跨天/长时挂机空闲垃圾回收
        if service.process_trace.is_some() {
            let elapsed_disk = last_disk_at
                .map(|at| at.elapsed())
                .unwrap_or(cfg.disk_check_interval);
            if elapsed_disk >= cfg.disk_check_interval {
                service.refresh_low_disk_cache();
                last_disk_at = Some(std::time::Instant::now());
                min_sleep(&mut next_sleep, cfg.disk_check_interval);
            } else {
                min_sleep(&mut next_sleep, cfg.disk_check_interval - elapsed_disk);
            }
        }
        if service.runtime_db.is_some() || service.process_trace.is_some() {
            let (today_local, until_midnight) =
                laser_runtime::retention::local_day_and_until_next_midnight();
            let elapsed_maint = last_maint_at.elapsed();
            if elapsed_maint >= cfg.maintenance_interval || today_local != last_maint_day {
                if service.run_idle_maintenance() {
                    last_maint_at = std::time::Instant::now();
                    last_maint_day = today_local;
                    min_sleep(
                        &mut next_sleep,
                        cfg.maintenance_interval.min(until_midnight),
                    );
                } else {
                    // 当前设备忙：推迟一个短周期再重试，绝不与加工抢资源
                    min_sleep(&mut next_sleep, cfg.disk_check_interval);
                }
            } else {
                min_sleep(
                    &mut next_sleep,
                    (cfg.maintenance_interval - elapsed_maint).min(until_midnight),
                );
            }
        }

        // 睡眠前必须释放强引用 Arc<ApiService>，确保外部全部释放时 Drop 能立刻唤醒退出
        drop(service);
        wake.wait_timeout_since(seen_seq, next_sleep);
    }
}
