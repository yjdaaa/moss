use super::*;

#[derive(Debug, Clone)]
pub(crate) struct ConnectedTargetState {
    pub connected_at: std::time::Instant,
    pub target_key: String,
    pub spec: Option<laser_device::ConnectionSpec>,
    /// 串口目标在连接建立时是否出现在 `serial_port_lister` 枚举列表中（仅真机枚举串口才按列表消失判定物理拔线，避免误判自定义虚拟串口或测试桩）。
    pub serial_enumerated_at_connect: bool,
    /// 机器正忙时柔和接入（跳过了 `$$` / `$CD` / `$I`），待观测到 `<Idle>` 完成 `$32=1` 握手前保持为 `true`（权威状态，不随会话临时借出/重连丢失）。
    pub deferred_handshake: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LaserDisconnectNotice {
    pub target_key: String,
    pub summary: String,
    pub at_ms: u64,
}

pub(crate) struct PersistentTargetSession {
    pub target_key: String,
    pub canonical_target: String,
    /// 底层原始传输句柄（未包 `DryRunTransport`），借出给作业时按当次请求包裹 `DryRunTransport`，正常完成后原句柄归还。
    pub raw_transport: std::sync::Arc<dyn laser_device::DeviceTransport>,
    /// 机器正忙时柔和接入（跳过了 `$$` / `$CD` / `$I`），待后台巡检观测到 `<Idle>` 时自动补做一次完整握手。
    pub deferred_handshake: bool,
}

pub(crate) type PersistentSessionSlot =
    std::sync::Arc<std::sync::Mutex<Option<PersistentTargetSession>>>;

#[derive(Debug, Clone)]
pub(crate) struct LiveMachineStatus {
    pub target_key: String,
    pub mode: &'static str,
    pub report: laser_device::StatusReport,
    pub updated_at_ms: u64,
    pub deferred_handshake: bool,
}

pub(crate) type LiveMachineStatusSlot =
    std::sync::Arc<std::sync::RwLock<Option<LiveMachineStatus>>>;

fn status_activity_code(activity: laser_device::MachineActivity) -> &'static str {
    match activity {
        laser_device::MachineActivity::Idle => "idle",
        laser_device::MachineActivity::Busy => "busy",
        laser_device::MachineActivity::Held => "held",
        laser_device::MachineActivity::DoorOpen => "door",
        laser_device::MachineActivity::Alarm => "alarm",
        laser_device::MachineActivity::Sleep => "sleep",
        laser_device::MachineActivity::Check => "check",
        laser_device::MachineActivity::Unknown => "unknown",
    }
}

pub(crate) fn status_report_to_live_json(
    target_key: &str,
    mode: &str,
    report: &laser_device::StatusReport,
    updated_at_ms: u64,
    local_active: bool,
    local_workflow_id: Option<&str>,
    deferred_handshake: bool,
) -> serde_json::Value {
    let (sd_percent, sd_path) = match &report.sd {
        Some(laser_device::SdProgress::Running { percent, path }) => {
            (Some(*percent), Some(path.as_str()))
        }
        _ => (None, None),
    };
    serde_json::json!({
        "target_key": target_key,
        "mode": mode,
        "state": report.state,
        "activity": status_activity_code(report.activity),
        "busy": report.is_busy_or_held(),
        "non_idle": report.is_non_idle_activity(),
        "local_active": local_active,
        "local_workflow_id": local_workflow_id,
        "deferred_handshake": deferred_handshake,
        "label_zh": report.describe_activity_zh(),
        "mpos": report.mpos.map(|(x, y, z)| [x, y, z]),
        "wpos": report.wpos.map(|(x, y, z)| [x, y, z]),
        "wco": report.wco.map(|(x, y, z)| [x, y, z]),
        "feed_rate": report.feed_rate,
        "spindle_speed": report.spindle_speed,
        "overrides": report.overrides.map(|(f, r, s)| [f, r, s]),
        "pins": report.pins,
        "line_number": report.line_number,
        "sd_percent": sd_percent,
        "sd_path": sd_path,
        "raw": report.raw,
        "updated_at_ms": updated_at_ms,
    })
}

/// 复核“仍已连接且目标一致”，返回权威的 `deferred_handshake`。往 `persistent_session` 槽里停会话前必须持槽锁调用：
/// `set_laser_connected(false)` 等先清连通标记 / 目标、再取槽锁清会话；因此持槽锁时读到“已连接”，
/// 随后的清理必然排在本次写入之后，不会出现断开后槽里残留打开的串口 / Telnet 会话。
/// 锁序固定为 槽锁 → 目标读锁；目标写锁持有期间从不再取槽锁，无死锁。
pub(crate) fn connected_deferred_handshake(
    laser_connected: &std::sync::atomic::AtomicBool,
    laser_connected_target: &std::sync::RwLock<Option<ConnectedTargetState>>,
    target_key: &str,
) -> Option<bool> {
    if !laser_connected.load(std::sync::atomic::Ordering::Acquire) {
        return None;
    }
    laser_connected_target.read().ok().and_then(|slot| {
        slot.as_ref()
            .filter(|cur| cur.target_key == target_key)
            .map(|cur| cur.deferred_handshake)
    })
}

pub(crate) fn write_live_machine_status(
    slot: &LiveMachineStatusSlot,
    wake: &guardian::GuardianWake,
    target_key: &str,
    mode: &'static str,
    report: laser_device::StatusReport,
    deferred_handshake: bool,
) {
    if let Ok(mut live) = slot.write() {
        *live = Some(LiveMachineStatus {
            target_key: target_key.to_owned(),
            mode,
            report,
            updated_at_ms: unix_millis().max(1),
            deferred_handshake,
        });
    }
    wake.notify();
}

pub(crate) fn clear_live_machine_status(
    slot: &LiveMachineStatusSlot,
    wake: &guardian::GuardianWake,
    expected_target_key: &str,
) {
    let mut changed = false;
    if let Ok(mut live) = slot.write()
        && live
            .as_ref()
            .is_some_and(|cur| cur.target_key == expected_target_key)
    {
        *live = None;
        changed = true;
    }
    if changed {
        wake.notify();
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn recycle_clean_raw_transport(
    persistent_session: &PersistentSessionSlot,
    laser_connected: &std::sync::atomic::AtomicBool,
    laser_connected_target: &std::sync::RwLock<Option<ConnectedTargetState>>,
    shutdown_requested: &std::sync::atomic::AtomicBool,
    active_jobs: &ActiveJobs,
    uncertain_jobs: &UncertainJobs,
    short_io_targets: &ShortIoTargets,
    open_locks: &TargetOpenLocks,
    guardian_wake: &guardian::GuardianWake,
    spec: &laser_device::ConnectionSpec,
    raw_transport: std::sync::Arc<dyn laser_device::DeviceTransport>,
) {
    if raw_transport.is_estop_latched()
        || shutdown_requested.load(std::sync::atomic::Ordering::Acquire)
        || !laser_connected.load(std::sync::atomic::Ordering::Acquire)
    {
        return;
    }
    let target_key = crate::machine_profiles::connection_target_key(spec);
    if !laser_connected_target.read().ok().is_some_and(|slot| {
        slot.as_ref()
            .is_some_and(|cur| cur.target_key == target_key)
    }) {
        return;
    }
    let canonical = spec.canonical_target_key();
    let open_mutex = crate::jobs::target_open_mutex(open_locks, &canonical);
    let Ok(_open_guard) = open_mutex.try_lock() else {
        return;
    };
    if shutdown_requested.load(std::sync::atomic::Ordering::Acquire)
        || !laser_connected.load(std::sync::atomic::Ordering::Acquire)
    {
        return;
    }
    if active_jobs.lock().ok().is_some_and(|jobs| {
        jobs.values()
            .any(|j| laser_device::targets_match_canonical(&j.target, &canonical))
    }) {
        return;
    }
    if uncertain_jobs.lock().ok().is_some_and(|jobs| {
        jobs.values()
            .any(|j| laser_device::targets_match_canonical(&j.target, &canonical))
    }) {
        return;
    }
    if crate::jobs::short_io_contains(short_io_targets, &canonical) {
        return;
    }
    let replaced = {
        let mut slot = persistent_session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.is_some() || raw_transport.is_estop_latched() {
            return;
        }
        // 持槽锁复核：前面的检查与此处之间若已完整执行过断开，不得再把会话停进槽里
        let Some(deferred_handshake) =
            connected_deferred_handshake(laser_connected, laser_connected_target, &target_key)
        else {
            return;
        };
        if shutdown_requested.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        slot.replace(PersistentTargetSession {
            target_key,
            canonical_target: canonical,
            raw_transport,
            deferred_handshake,
        })
    };
    drop(replaced);
    guardian_wake.notify();
}

impl ApiService {
    pub fn new(
        settings: laser_runtime::LaserSettings,
        materials: laser_contracts::MaterialLibrary,
    ) -> Self {
        Self {
            settings,
            materials,
            upload_root: None,
            preview_roots: Vec::new(),
            auth: None,
            workflows: std::sync::Arc::new(
                std::sync::Mutex::new(std::collections::BTreeMap::new()),
            ),
            calibrations: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::BTreeMap::new(),
            )),
            store: None,
            stop_writer: None,
            runtime_db: None,
            read_db: None,
            generated_root: None,
            actual_port: std::sync::Arc::new(std::sync::atomic::AtomicU16::new(0)),
            runtime_path: None,
            process_trace: None,
            active_jobs: Default::default(),
            uncertain_jobs: Default::default(),
            manual_air_off_alerts: Default::default(),
            #[cfg(test)]
            fail_next_send_spawn: Default::default(),
            pending_restores: Default::default(),
            launch_generation: {
                let mut nonce = [0; 16];
                getrandom::fill(&mut nonce).expect("无法生成开刻服务代次");
                hex::encode(nonce)
            },
            launching_workflows: Default::default(),
            launch_cv: std::sync::Arc::new(std::sync::Condvar::new()),
            target_open_locks: std::sync::Arc::new(std::sync::Mutex::new(HashMap::new())),
            target_estop_epochs: Default::default(),
            bench_runs: Default::default(),
            short_io_targets: std::sync::Arc::new(std::sync::Mutex::new(HashMap::new())),
            material_write_lock: std::sync::Mutex::new(()),
            feedback_adoption: std::sync::Mutex::new(()),
            draw_state_lock: std::sync::Mutex::new(()),
            draw_state_memory: std::sync::Mutex::new(Default::default()),
            transport_factory: default_transport_factory(),
            has_custom_transport_factory: false,
            #[cfg(test)]
            use_factory_in_probe: false,
            extra_allowed_origins: Vec::new(),
            serial_port_lister: std::sync::Arc::new(enumerate_system_serial_ports),
            controller_candidates: std::sync::Arc::new(find_controller_candidates),
            event_sink: Default::default(),
            discovery_reply_timeout: std::time::Duration::from_millis(1500),
            discovery_in_flight: std::sync::atomic::AtomicBool::new(false),
            strict_mode: std::sync::atomic::AtomicBool::new(false),
            approvals: None,
            desktop_session: std::sync::OnceLock::new(),
            agent_runs: std::sync::OnceLock::new(),
            external_tools: std::sync::OnceLock::new(),
            disabled_tools: std::sync::RwLock::new(std::collections::BTreeSet::new()),
            verified_connection: std::sync::RwLock::new(None),
            machine_profiles: std::sync::RwLock::new(Default::default()),
            framing_shape: std::sync::RwLock::new(None),
            voice_sessions: Default::default(),
            shutdown_requested: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            mcp_telemetry: laser_contracts::global_mcp_telemetry_arc(),
            voice_telemetry: laser_contracts::global_voice_telemetry_arc(),
            dry_run: std::sync::Arc::new(laser_device::DryRunState::default()),
            laser_connected: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            laser_connected_target: std::sync::Arc::new(std::sync::RwLock::new(None)),
            last_laser_disconnect: std::sync::RwLock::new(None),
            user_disconnected_at: Default::default(),
            persistent_session: std::sync::Arc::new(std::sync::Mutex::new(None)),
            live_machine_status: std::sync::Arc::new(std::sync::RwLock::new(None)),
            low_disk_cached: std::sync::atomic::AtomicBool::new(false),
            twin_bundle_cache: std::sync::Arc::new(twin_bundle_cache::TwinBundleCache::new()),
            raster_dag_cache: raster_dag_cache::RasterDagCache::new(),
            gcode_materializer: gcode_materializer::GcodeMaterializer::new(),
            runtime_settings_cache: std::sync::RwLock::new(None),
            material_library_cache: std::sync::RwLock::new(None),
            twin_event_wake: std::sync::Arc::new(guardian::GuardianWake::new()),
            active_sse_streams: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            guardian_wake: std::sync::Arc::new(guardian::GuardianWake::new()),
            guardian_started: std::sync::atomic::AtomicBool::new(false),
            guardian_config: guardian::GuardianConfig::default(),
            ai_runtime: std::sync::OnceLock::new(),
            ai_image_permits: std::sync::Arc::new(ai_tasks::SlowPermitPool::new(
                ai_tasks::DRAW_AI_IMAGE_MAX,
            )),
            ai_text_permits: std::sync::Arc::new(ai_tasks::SlowPermitPool::new(
                ai_tasks::DRAW_AI_TEXT_MAX,
            )),
            ai_probe_permits: std::sync::Arc::new(ai_tasks::SlowPermitPool::new(
                ai_tasks::PROVIDER_ADMIN_PROBE_MAX,
            )),
            model_catalog_sync_permits: std::sync::Arc::new(ai_tasks::SlowPermitPool::new(1)),
            model_catalog_auto_sync_started: std::sync::atomic::AtomicBool::new(false),
            model_catalog_sync_wake: std::sync::Arc::new(guardian::GuardianWake::new()),
            ai_tasks: std::sync::Arc::new(ai_tasks::AiTaskRegistry::default()),
            active_http_conns: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            draw_local_op_inflight: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            camera_config_lock: std::sync::Mutex::new(()),
            camera_mjpeg: camera::new_camera_mjpeg_hub(),
            camera_network_policy: camera::default_camera_network_policy(),
            live_voice_ports: std::sync::RwLock::new(Vec::new()),
            registry_sync_notifier: std::sync::RwLock::new(None),
            voice_slot_probe_runner: std::sync::RwLock::new(None),
            voice_sync_state: std::sync::Mutex::new(
                laser_runtime::provider_registry::RegistrySyncOutcome::initial(),
            ),
            #[cfg(test)]
            jev_endpoint_override: None,
            #[cfg(test)]
            draw_ai_timeout_override: None,
            #[cfg(test)]
            draw_ai_poll_interval_override_ms: None,
            #[cfg(test)]
            model_catalog_sync_url_override: None,
            #[cfg(test)]
            model_catalog_sync_date_override: None,
            #[cfg(test)]
            model_catalog_auto_sync_delay_override: None,
        }
    }

    /// 注入语音热同步通知器（由 `moss-voice-host` 初始化时登记；`laser-api` 保持对语音域零依赖）。
    pub fn set_registry_sync_notifier(
        &self,
        notifier: std::sync::Arc<dyn laser_runtime::provider_registry::RegistrySyncNotifier>,
    ) {
        if let Ok(mut slot) = self.registry_sync_notifier.write() {
            *slot = Some(notifier);
        }
    }

    /// 注入语音四槽真测。无语音模式不调用，对应测试返回 `voice_probe_unavailable` 且不发网。
    pub fn set_voice_slot_probe_runner(
        &self,
        runner: std::sync::Arc<dyn laser_runtime::provider_registry::VoiceSlotProbeRunner>,
    ) {
        if let Ok(mut slot) = self.voice_slot_probe_runner.write() {
            *slot = Some(runner);
        }
    }

    /// 供后台合并同步线程单调回写最终语音热同步状态：
    /// 绝不以旧修订号覆盖新修订号，也绝不以同一修订号的 `"pending"` 覆盖已落地的最终态。
    pub fn update_voice_sync_state(
        &self,
        outcome: laser_runtime::provider_registry::RegistrySyncOutcome,
    ) {
        if let Ok(mut guard) = self.voice_sync_state.lock() {
            if outcome.saved_registry_revision < guard.saved_registry_revision {
                return;
            }
            if outcome.saved_registry_revision == guard.saved_registry_revision
                && outcome.applied_mode == "pending"
                && guard.applied_mode != "pending"
            {
                return;
            }
            *guard = outcome;
        }
    }

    /// 锁外触发语音热同步并更新最新同步快照（调用前必须已释放全部 DB / 账本锁）。
    pub(crate) fn notify_registry_changed(
        &self,
        saved_revision: u64,
    ) -> laser_runtime::provider_registry::RegistrySyncOutcome {
        let notifier = self
            .registry_sync_notifier
            .read()
            .ok()
            .and_then(|g| g.clone());
        let outcome = match notifier {
            Some(n) => n.notify_registry_changed(saved_revision),
            None => {
                laser_runtime::provider_registry::RegistrySyncOutcome::not_running(saved_revision)
            }
        };
        self.update_voice_sync_state(outcome.clone());
        outcome
    }

    pub fn voice_sync_snapshot(&self) -> laser_runtime::provider_registry::RegistrySyncOutcome {
        self.voice_sync_state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| laser_runtime::provider_registry::RegistrySyncOutcome::initial())
    }

    pub(crate) fn ai_runtime(&self) -> Result<&tokio::runtime::Runtime, String> {
        if let Some(rt) = self.ai_runtime.get() {
            return Ok(rt);
        }
        let built = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("moss-ai-async")
            .build()
            .map_err(|_| "初始化异步 AI 运行时失败".to_owned())?;
        let _ = self.ai_runtime.set(built);
        self.ai_runtime
            .get()
            .ok_or_else(|| "异步 AI 运行时不可用".to_owned())
    }

    #[cfg(test)]
    pub(crate) fn active_http_conns_count(&self) -> usize {
        self.active_http_conns
            .load(std::sync::atomic::Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn with_guardian_config(mut self, cfg: guardian::GuardianConfig) -> Self {
        self.guardian_config = cfg;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_camera_network_policy(
        mut self,
        policy: moss_lan_camera::CameraNetworkPolicy,
    ) -> Self {
        self.camera_network_policy = policy;
        self
    }

    #[cfg(test)]
    pub(crate) fn camera_mjpeg_hub(&self) -> &std::sync::Arc<moss_lan_camera::CameraMjpegHub> {
        &self.camera_mjpeg
    }

    /// LB2 当前真机空跑模式快照（自动结算 60 分钟到期；首次跨过到期点时单次写入诊断提醒）。
    pub fn dry_run_snapshot(&self) -> laser_device::DryRunSnapshot {
        let (snap, just_expired) = self.dry_run.expire_if_due_now();
        if just_expired {
            self.bench_runs.invalidate("dry_run_closed");
            self.emit_event(LaserEvent {
                level: LaserEventLevel::Warn,
                text: format!(
                    "真机空跑模式已满 60 分钟自动关闭（原限速 {} mm/min），后续发送将恢复正常出光功率",
                    snap.max_feed_mm_min
                ),
                hint: Some("若仍需不出光空跑测试，可在语音中心重新开启真机空跑".to_owned()),
                detail: None,
            });
        }
        snap
    }

    pub fn is_dry_run_active(&self) -> bool {
        self.dry_run_snapshot().enabled
    }

    /// 当前进程内工作台最近一次激光机连接握手是否在线（重启后默认 false，主动断开或掉线后归 false）。
    pub fn is_laser_connected(&self) -> bool {
        self.laser_connected
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// 当前已连接的激光机规范目标键（未连接时返回 `None`）。
    pub fn laser_connected_target_key(&self) -> Option<String> {
        if !self.is_laser_connected() {
            return None;
        }
        self.laser_connected_target
            .read()
            .ok()
            .and_then(|slot| slot.as_ref().map(|s| s.target_key.clone()))
    }

    pub(crate) fn connected_target_snapshot(&self) -> Option<ConnectedTargetState> {
        if !self.is_laser_connected() {
            return None;
        }
        self.laser_connected_target.read().ok()?.clone()
    }

    /// 判断指定连接目标是否正是本进程当前已连接的激光机（支持规范目标等价匹配）。
    pub(crate) fn is_target_currently_connected(&self, target: &str) -> bool {
        let Some(snap) = self.connected_target_snapshot() else {
            return false;
        };
        if let Some(spec) = snap.spec.as_ref() {
            laser_device::targets_match_canonical(&spec.describe(), target)
        } else {
            laser_device::targets_match_canonical(&snap.target_key, target)
        }
    }

    pub(crate) fn last_laser_disconnect(&self) -> Option<LaserDisconnectNotice> {
        self.last_laser_disconnect.read().ok()?.clone()
    }

    pub(crate) fn mark_user_disconnected(&self, at: Option<std::time::Instant>) {
        *self
            .user_disconnected_at
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = at;
    }

    fn clear_last_laser_disconnect(&self) {
        if let Ok(mut slot) = self.last_laser_disconnect.write() {
            *slot = None;
        }
    }

    pub(crate) fn clear_persistent_session_and_live_status(&self) {
        let dropped = self
            .persistent_session
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        drop(dropped);
        if let Ok(mut live) = self.live_machine_status.write() {
            *live = None;
        }
        self.notify_twin_events();
    }

    pub(crate) fn clear_persistent_session_for_target(&self, expected_target_key: &str) {
        let dropped = self.persistent_session.lock().ok().and_then(|mut slot| {
            if slot
                .as_ref()
                .is_some_and(|cur| cur.target_key == expected_target_key)
            {
                slot.take()
            } else {
                None
            }
        });
        drop(dropped);
        let mut changed = false;
        if let Ok(mut live) = self.live_machine_status.write()
            && live
                .as_ref()
                .is_some_and(|cur| cur.target_key == expected_target_key)
        {
            *live = None;
            changed = true;
        }
        if changed {
            self.notify_twin_events();
        }
    }

    pub(crate) fn take_persistent_session_matching(
        &self,
        canonical_target: &str,
    ) -> Option<PersistentTargetSession> {
        let mut slot = self
            .persistent_session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.as_ref().is_some_and(|cur| {
            laser_device::targets_match_canonical(&cur.canonical_target, canonical_target)
        }) {
            slot.take()
        } else {
            None
        }
    }

    pub(crate) fn clear_live_machine_status_for_target(&self, expected_target_key: &str) {
        clear_live_machine_status(
            &self.live_machine_status,
            &self.twin_event_wake,
            expected_target_key,
        );
    }

    pub(crate) fn store_persistent_session(&self, mut session: PersistentTargetSession) {
        if session.raw_transport.is_estop_latched()
            || self.is_shutdown_requested()
            || !self.is_laser_connected()
        {
            return;
        }
        let replaced = {
            let mut slot = self
                .persistent_session
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // 持槽锁复核：上面的检查与此处之间若已完整执行过 `set_laser_connected(false)`，
            // 不得再把打开的会话停进槽里（会话随参数在锁外析构关闭）。
            let Some(deferred_handshake) = connected_deferred_handshake(
                &self.laser_connected,
                &self.laser_connected_target,
                &session.target_key,
            ) else {
                return;
            };
            if self.is_shutdown_requested() || session.raw_transport.is_estop_latched() {
                return;
            }
            session.deferred_handshake = deferred_handshake;
            slot.replace(session)
        };
        drop(replaced);
    }

    pub(crate) fn has_persistent_session(&self) -> bool {
        self.persistent_session
            .lock()
            .is_ok_and(|slot| slot.is_some())
    }

    pub(crate) fn update_live_machine_status(
        &self,
        target_key: &str,
        mode: &'static str,
        report: laser_device::StatusReport,
        deferred_handshake: bool,
    ) {
        write_live_machine_status(
            &self.live_machine_status,
            &self.twin_event_wake,
            target_key,
            mode,
            report,
            deferred_handshake,
        );
    }

    pub(crate) fn notify_twin_events(&self) {
        self.twin_event_wake.notify();
    }

    pub(crate) fn read_runtime_settings_cached(
        &self,
    ) -> std::sync::Arc<serde_json::Map<String, serde_json::Value>> {
        crate::settings::read_runtime_settings_cached(
            self.runtime_path.as_deref(),
            &self.runtime_settings_cache,
        )
    }

    pub(crate) fn invalidate_runtime_settings_cache(&self) {
        if let Ok(mut guard) = self.runtime_settings_cache.write() {
            *guard = None;
        }
    }

    pub(crate) fn is_target_deferred_handshake(&self, target_key: &str) -> bool {
        if !self.is_laser_connected() {
            return false;
        }
        self.laser_connected_target.read().ok().is_some_and(|slot| {
            slot.as_ref()
                .is_some_and(|cur| cur.target_key == target_key && cur.deferred_handshake)
        })
    }

    pub(crate) fn clear_live_deferred_handshake_flag(&self, target_key: &str) {
        if let Ok(mut target) = self.laser_connected_target.write()
            && let Some(cur) = target.as_mut()
            && cur.target_key == target_key
        {
            cur.deferred_handshake = false;
        }
        if let Ok(mut live) = self.live_machine_status.write()
            && let Some(cur) = live.as_mut()
            && cur.target_key == target_key
        {
            cur.deferred_handshake = false;
        }
    }

    pub(crate) fn live_machine_status_is_non_idle_or_deferred(&self) -> bool {
        let Some(conn_state) = self.connected_target_snapshot() else {
            return false;
        };
        if conn_state.deferred_handshake {
            return true;
        }
        let target_key = conn_state.target_key.as_str();
        self.live_machine_status.read().ok().is_some_and(|slot| {
            slot.as_ref().is_some_and(|cur| {
                cur.target_key == target_key
                    && (cur.deferred_handshake || cur.report.is_non_idle_activity())
            })
        })
    }

    pub(crate) fn current_laser_live_status_json(&self, redact: bool) -> serde_json::Value {
        if redact || !self.is_laser_connected() {
            return serde_json::Value::Null;
        }
        let Some(conn_state) = self.connected_target_snapshot() else {
            return serde_json::Value::Null;
        };
        let target_key = conn_state.target_key.as_str();
        let canonical = conn_state
            .spec
            .as_ref()
            .map(laser_device::ConnectionSpec::canonical_target_key);
        let default_mode = conn_state
            .spec
            .as_ref()
            .map_or("network", laser_device::ConnectionSpec::mode);

        // 本机当前正在向该目标执行活动任务时，直接从内存 JobProgress 投影实时坐标与状态（零设备 I/O）。
        if let Some(ref canon) = canonical
            && let Ok(jobs) = self.active_jobs.lock()
            && let Some(job) = jobs
                .values()
                .find(|j| laser_device::targets_match_canonical(&j.target, canon))
        {
            let wf_id = job.workflow_id.clone();
            let job_mode = job.mode;
            let raw_opt = job.progress.status_report();
            let updated_ms = job
                .progress
                .updated_at_millis
                .load(std::sync::atomic::Ordering::Relaxed)
                .max(1);
            drop(jobs);
            if let Some(raw) = raw_opt
                && let Some(report) = laser_device::parse_status_report(&raw)
            {
                return status_report_to_live_json(
                    target_key,
                    job_mode,
                    &report,
                    updated_ms,
                    true,
                    Some(&wf_id),
                    false,
                );
            }
            return serde_json::json!({
                "target_key": target_key,
                "mode": job_mode,
                "state": "Run",
                "activity": "busy",
                "busy": true,
                "non_idle": true,
                "local_active": true,
                "local_workflow_id": wf_id,
                "deferred_handshake": false,
                "label_zh": "正在加工",
                "mpos": serde_json::Value::Null,
                "wpos": serde_json::Value::Null,
                "wco": serde_json::Value::Null,
                "feed_rate": serde_json::Value::Null,
                "spindle_speed": serde_json::Value::Null,
                "overrides": serde_json::Value::Null,
                "pins": "",
                "line_number": serde_json::Value::Null,
                "sd_percent": serde_json::Value::Null,
                "sd_path": serde_json::Value::Null,
                "raw": serde_json::Value::Null,
                "updated_at_ms": unix_millis().max(1),
            });
        }

        if let Ok(live_guard) = self.live_machine_status.read()
            && let Some(live) = live_guard.as_ref()
            && live.target_key == target_key
        {
            return status_report_to_live_json(
                target_key,
                if live.mode.is_empty() {
                    default_mode
                } else {
                    live.mode
                },
                &live.report,
                live.updated_at_ms,
                false,
                None,
                live.deferred_handshake || conn_state.deferred_handshake,
            );
        }
        serde_json::Value::Null
    }

    pub(crate) fn set_laser_connected(&self, connected: bool) {
        self.clear_last_laser_disconnect();
        if let Ok(mut target) = self.laser_connected_target.write() {
            if !connected {
                *target = None;
            }
            self.laser_connected
                .store(connected, std::sync::atomic::Ordering::Release);
        } else {
            self.laser_connected
                .store(connected, std::sync::atomic::Ordering::Release);
        }
        if !connected {
            self.clear_persistent_session_and_live_status();
        }
        self.notify_background_guardian();
    }

    #[cfg(test)]
    pub(crate) fn set_laser_connected_target(&self, target_key: String) {
        self.clear_last_laser_disconnect();
        if let Ok(mut target) = self.laser_connected_target.write() {
            *target = Some(ConnectedTargetState {
                connected_at: std::time::Instant::now(),
                target_key,
                spec: None,
                serial_enumerated_at_connect: false,
                deferred_handshake: false,
            });
            self.laser_connected
                .store(true, std::sync::atomic::Ordering::Release);
        } else {
            self.laser_connected
                .store(true, std::sync::atomic::Ordering::Release);
        }
        self.notify_background_guardian();
    }

    pub(crate) fn set_laser_connected_spec(&self, spec: &laser_device::ConnectionSpec) {
        self.set_laser_connected_spec_with_deferred(spec, false);
    }

    pub(crate) fn set_laser_connected_spec_with_deferred(
        &self,
        spec: &laser_device::ConnectionSpec,
        deferred_handshake: bool,
    ) {
        let target_key = crate::machine_profiles::connection_target_key(spec);
        let serial_enumerated_at_connect = match spec {
            laser_device::ConnectionSpec::Serial { port, .. } => {
                let norm = laser_device::normalize_serial_port(port);
                (self.serial_port_lister)()
                    .into_iter()
                    .any(|p| laser_device::normalize_serial_port(&p) == norm)
            }
            laser_device::ConnectionSpec::Tcp { .. } => false,
        };
        self.clear_last_laser_disconnect();
        self.mark_user_disconnected(None);
        let mut previous_target = None;
        if let Ok(mut target) = self.laser_connected_target.write() {
            previous_target = target
                .as_ref()
                .map(|prev| prev.target_key.clone())
                .filter(|prev| *prev != target_key);
            *target = Some(ConnectedTargetState {
                connected_at: std::time::Instant::now(),
                target_key: target_key.clone(),
                spec: Some(spec.clone()),
                serial_enumerated_at_connect,
                deferred_handshake,
            });
            self.laser_connected
                .store(true, std::sync::atomic::Ordering::Release);
        } else {
            self.laser_connected
                .store(true, std::sync::atomic::Ordering::Release);
        }
        if !deferred_handshake
            && let Ok(mut live) = self.live_machine_status.write()
            && let Some(cur) = live.as_mut()
            && cur.target_key == target_key
        {
            cur.deferred_handshake = false;
        }
        // 发送 / 安全动作直接切到另一台目标时，槽里旧目标的长连接已不会再被借用或巡检（槽只存本进程已连接目标），
        // 必须在此释放，否则旧串口一直被占、新目标的干净句柄也停不进槽。锁序：目标写锁已释放后再取槽锁。
        if let Some(previous) = previous_target {
            self.drop_persistent_session_unless_target(&target_key);
            self.clear_live_machine_status_for_target(&previous);
        }
        self.notify_background_guardian();
    }

    /// 释放槽里不属于 `keep_target_key` 的长连接会话（会话在锁外析构关闭）。
    fn drop_persistent_session_unless_target(&self, keep_target_key: &str) {
        let dropped = self.persistent_session.lock().ok().and_then(|mut slot| {
            if slot
                .as_ref()
                .is_some_and(|cur| cur.target_key != keep_target_key)
            {
                slot.take()
            } else {
                None
            }
        });
        drop(dropped);
    }

    /// 工作台切换到另一连接目标时清空旧目标的连通标记，避免拿上一台机器的连通态给新目标放行空跑。
    pub(crate) fn clear_laser_connected_if_different_target(&self, next_target_key: &str) {
        let mut cleared = false;
        if let Ok(mut slot) = self.laser_connected_target.write()
            && slot
                .as_ref()
                .is_some_and(|prev| prev.target_key != next_target_key)
        {
            *slot = None;
            self.laser_connected
                .store(false, std::sync::atomic::Ordering::Release);
            cleared = true;
        }
        if cleared {
            self.clear_persistent_session_and_live_status();
            self.clear_last_laser_disconnect();
            self.notify_background_guardian();
        }
    }

    /// 在线巡检发现指定目标被动掉线时按目标键 CAS 清零并记录掉线原因与毫秒时间戳，避免巡检途中用户已切到新目标而被误清。
    pub(crate) fn record_laser_connection_lost(
        &self,
        expected_target_key: &str,
        summary: String,
    ) -> bool {
        let mut matched = false;
        if let Ok(mut slot) = self.laser_connected_target.write()
            && slot
                .as_ref()
                .is_some_and(|cur| cur.target_key == expected_target_key)
        {
            *slot = None;
            self.laser_connected
                .store(false, std::sync::atomic::Ordering::Release);
            matched = true;
        }
        if !matched {
            return false;
        }
        self.clear_persistent_session_for_target(expected_target_key);
        if let Ok(mut disc) = self.last_laser_disconnect.write() {
            *disc = Some(LaserDisconnectNotice {
                target_key: expected_target_key.to_owned(),
                summary,
                at_ms: unix_millis().max(1),
            });
        }
        self.notify_background_guardian();
        true
    }

    /// 注入隔离的 MCP 遥测实例（默认使用进程级全局单例）。
    pub fn with_mcp_telemetry(
        mut self,
        telemetry: std::sync::Arc<laser_contracts::McpTelemetry>,
    ) -> Self {
        self.mcp_telemetry = telemetry;
        self
    }

    /// 注入隔离的语音会话遥测实例（默认使用进程级全局单例）。
    pub fn with_voice_telemetry(
        mut self,
        telemetry: std::sync::Arc<laser_contracts::VoiceTelemetry>,
    ) -> Self {
        self.voice_telemetry = telemetry;
        self
    }

    pub fn mcp_telemetry(&self) -> &std::sync::Arc<laser_contracts::McpTelemetry> {
        &self.mcp_telemetry
    }

    pub fn voice_telemetry(&self) -> &std::sync::Arc<laser_contracts::VoiceTelemetry> {
        &self.voice_telemetry
    }

    /// 严格模式开关（来自 `MOSS_FUSION_STRICT`，见 [`laser_runtime::config::fusion_strict_from_env`]）。
    pub fn with_strict_mode(self, strict: bool) -> Self {
        self.strict_mode
            .store(strict, std::sync::atomic::Ordering::SeqCst);
        self
    }

    pub fn strict_mode(&self) -> bool {
        self.strict_mode.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// 运行中切换严格模式（语音中心的严格模式开关，写 `.env` 后即时生效，n27）。
    pub fn set_strict_mode(&self, strict: bool) {
        self.strict_mode
            .store(strict, std::sync::atomic::Ordering::SeqCst);
    }

    /// 用户是否关闭了工具 `name`（NV8）。
    pub fn tool_disabled(&self, name: &str) -> bool {
        laser_contracts::tool_can_be_disabled(name)
            && self
                .disabled_tools
                .read()
                .map(|set| set.contains(name))
                .unwrap_or(false)
    }

    /// 当前关闭的工具（按名称排序）。
    pub fn disabled_tools(&self) -> Vec<String> {
        self.disabled_tools
            .read()
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// 运行中替换关闭的工具列表（语音中心写入 `settings.json` 后调用）。不能关闭的工具与空名会被忽略。
    pub fn set_disabled_tools<I: IntoIterator<Item = String>>(&self, names: I) {
        let names = names
            .into_iter()
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty() && laser_contracts::tool_can_be_disabled(name))
            .collect();
        if let Ok(mut set) = self.disabled_tools.write() {
            *set = names;
        }
    }

    /// 替换审批服务（测试注入固定时钟用）；生产环境由 [`Self::with_runtime_db`] 自动创建。
    pub fn with_approval_service(
        mut self,
        service: std::sync::Arc<approval::ApprovalService>,
    ) -> Self {
        self.approvals = Some(service);
        self.bind_approval_wake_hook();
        self
    }

    pub fn approvals(&self) -> Option<&std::sync::Arc<approval::ApprovalService>> {
        self.approvals.as_ref()
    }

    /// 进程启动时调用：所有 pending / approved 审批一律过期（技术书 §5.5、A-32）。
    pub fn recover_approvals_after_restart(&self) -> usize {
        match self
            .approvals
            .as_ref()
            .map(|service| service.recover_after_restart())
        {
            Some(Ok(count)) => count,
            Some(Err(error)) => {
                laser_runtime::app_log::warn(
                    "laser-api",
                    format!("启动时处理遗留审批失败: {}", error.message()),
                );
                0
            }
            None => 0,
        }
    }

    /// 替换局域网扫描的候选地址来源（测试用本机假设备，不扫真实网络）。
    pub fn with_controller_candidates(mut self, finder: ControllerCandidateFinder) -> Self {
        self.controller_candidates = finder;
        self
    }

    /// 调整局域网扫描等每台设备回应的时限（测试在满负载下放宽；收齐回应即返回，不会因此变慢）。
    pub fn with_discovery_reply_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.discovery_reply_timeout = timeout;
        self
    }

    pub fn with_serial_port_lister(mut self, lister: SerialPortLister) -> Self {
        self.serial_port_lister = lister;
        self
    }

    /// 额外允许的浏览器来源（来自 `MOSS_ALLOWED_ORIGINS`，见 [`laser_runtime::config::parse_allowed_origins`]）。
    pub fn with_allowed_origins(mut self, origins: Vec<String>) -> Self {
        self.extra_allowed_origins = origins;
        self
    }

    pub fn with_transport_factory(mut self, factory: TransportFactory) -> Self {
        self.transport_factory = factory;
        self.has_custom_transport_factory = true;
        #[cfg(test)]
        {
            self.use_factory_in_probe = false;
        }
        self
    }

    #[cfg(test)]
    pub(crate) fn with_persistent_transport_factory(mut self, factory: TransportFactory) -> Self {
        self.transport_factory = factory;
        self.has_custom_transport_factory = false;
        self.use_factory_in_probe = true;
        self
    }

    /// 绑定宿主退出的原子关停标记。置位后拒收新作业，急停和软复位仍可建连。
    pub fn with_shutdown_flag(
        mut self,
        flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Self {
        self.shutdown_requested = flag;
        self
    }

    pub fn request_shutdown(&self) {
        self.shutdown_requested
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.ai_tasks.cancel_all();
        self.camera_mjpeg.stop_all();
        self.notify_background_guardian();
        self.notify_twin_events();
    }

    pub fn is_shutdown_requested(&self) -> bool {
        self.shutdown_requested
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// LC：构造空跑传输层兜底拦截告警处理器（锁存当前请求来源标签与过程记录器，跨后台发送线程生效）。
    pub(crate) fn make_dry_run_block_handler(&self) -> laser_device::DryRunBlockHandler {
        let trace = self.process_trace().cloned();
        let bench_source = crate::process_trace::current_bench_source();
        let event_sink = self.event_sink.clone();
        std::sync::Arc::new(move |hit: &laser_device::DryRunBlockedCommand| {
            let source_label = bench_source.map(|s| s.source_key()).unwrap_or("local");
            laser_runtime::app_log::warn(
                "laser-api",
                format!(
                    "[dry-run][source={source_label}] 传输层兜底拦截 {}（已替换为 {}）：{}",
                    hit.code,
                    hit.blocked_comment(),
                    hit.original_line
                ),
            );
            crate::process_trace::trace_dry_run_blocked_with_meta(
                trace.as_ref(),
                hit,
                bench_source,
            );
            emit_laser_event(
                &event_sink,
                LaserEvent {
                    level: LaserEventLevel::Warn,
                    text: format!(
                        "空跑传输层兜底拦截高风险指令 {}（已替换为无运动注释）",
                        hit.code
                    ),
                    hint: None,
                    detail: Some(format!(
                        "error_code={} code={} source={source_label} replacement={}",
                        hit.error_code(),
                        hit.code,
                        hit.blocked_comment()
                    )),
                },
            );
        })
    }

    /// 优先借用当前目标已保持的持久长连接（避免重复打开串口触发 CH340 DTR 复位或占用额外 Telnet 槽位），
    /// 无现成持久句柄时走 `transport_factory` 新建；返回包裹了当次 `DryRunTransport` 的传输句柄与可回收底层裸句柄。
    pub(crate) fn open_or_checkout_device_transport(
        &self,
        spec: &laser_device::ConnectionSpec,
    ) -> Result<
        (
            Box<dyn laser_device::DeviceTransport>,
            Option<std::sync::Arc<dyn laser_device::DeviceTransport>>,
        ),
        String,
    > {
        if self.is_shutdown_requested() {
            return Err("服务正在关闭，已拒绝建立新的设备连接".to_owned());
        }
        if !self.has_custom_transport_factory
            && let Some(session) =
                self.take_persistent_session_matching(&spec.canonical_target_key())
        {
            if self.is_shutdown_requested() {
                return Err("建立设备连接期间服务进入关闭流程，已拒绝继续使用连接".to_owned());
            }
            let raw = session.raw_transport;
            let wrapped = Box::new(
                laser_device::DryRunTransport::wrap(
                    Box::new(raw.clone()) as Box<dyn laser_device::DeviceTransport>,
                    self.dry_run.clone(),
                )
                .with_block_handler(self.make_dry_run_block_handler())
                .with_write_permit(self.bench_runs.write_permit()),
            );
            return Ok((wrapped, Some(raw)));
        }
        let transport = (self.transport_factory)(spec)?;
        if self.is_shutdown_requested() {
            // 新连接尚未写过指令，直接释放，避免打断控制器自己的 SD 任务。
            return Err("建立设备连接期间服务进入关闭流程，已拒绝继续使用新连接".to_owned());
        }
        if self.has_custom_transport_factory {
            return Ok((
                Box::new(
                    laser_device::DryRunTransport::wrap(transport, self.dry_run.clone())
                        .with_block_handler(self.make_dry_run_block_handler())
                        .with_write_permit(self.bench_runs.write_permit()),
                ),
                None,
            ));
        }
        let raw: std::sync::Arc<dyn laser_device::DeviceTransport> =
            std::sync::Arc::from(transport);
        let wrapped = Box::new(
            laser_device::DryRunTransport::wrap(
                Box::new(raw.clone()) as Box<dyn laser_device::DeviceTransport>,
                self.dry_run.clone(),
            )
            .with_block_handler(self.make_dry_run_block_handler())
            .with_write_permit(self.bench_runs.write_permit()),
        );
        Ok((wrapped, Some(raw)))
    }

    #[cfg(test)]
    pub(crate) fn open_device_transport(
        &self,
        spec: &laser_device::ConnectionSpec,
    ) -> Result<Box<dyn laser_device::DeviceTransport>, String> {
        self.open_or_checkout_device_transport(spec)
            .map(|(wrapped, _)| wrapped)
    }

    pub fn with_runtime_path(mut self, runtime_path: std::path::PathBuf) -> Self {
        let runtime_settings = read_runtime_settings(Some(&runtime_path));
        // LB2：空跑开关本身每次启动固定默认关闭；仅恢复用户上次保存的速度上限（校验 300..=5000）
        if let Some(saved_feed) = runtime_settings
            .get("dry_run_max_feed_mm_min")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
        {
            let _ = self.dry_run.set_max_feed(saved_feed);
        }
        if let Some(saved) = runtime_settings
            .get("laser_verified_connection")
            .filter(|value| valid_verified_connection(value))
            && let Ok(mut slot) = self.verified_connection.write()
        {
            *slot = Some(saved.clone());
        }
        if let Ok(mut slot) = self.machine_profiles.write() {
            *slot = crate::machine_profiles::MachineProfileStore::from_settings_value(
                runtime_settings.get(crate::machine_profiles::MACHINE_PROFILES_KEY),
            );
        }
        if let Some(shape) = runtime_settings
            .get(crate::machine_profiles::FRAMING_SHAPE_KEY)
            .and_then(serde_json::Value::as_str)
            .and_then(|s| crate::machine_profiles::FramingShape::parse(s).ok())
            && let Ok(mut slot) = self.framing_shape.write()
        {
            *slot = Some(shape);
        }
        let disabled = runtime_settings
            .get("mcp_disabled_tools")
            .and_then(serde_json::Value::as_array)
            .map(|names| {
                names
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        self.set_disabled_tools(disabled);
        self.process_trace = Some(laser_runtime::ProcessTrace::new(runtime_path.clone()));
        self.runtime_path = Some(runtime_path);
        self.refresh_low_disk_cache();
        self
    }

    /// 完整过程记录器（有运行目录时才有；开关关着时写入调用什么也不做）。
    pub fn process_trace(&self) -> Option<&laser_runtime::ProcessTrace> {
        self.process_trace.as_ref()
    }

    pub fn set_actual_port(&self, port: u16) {
        self.actual_port
            .store(port, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn get_actual_port(&self) -> u16 {
        let port = self.actual_port.load(std::sync::atomic::Ordering::SeqCst);
        if port == 0 {
            self.settings.web_port
        } else {
            port
        }
    }

    pub fn with_upload_root(mut self, upload_root: std::path::PathBuf) -> Self {
        self.upload_root = Some(upload_root);
        self
    }

    pub fn with_preview_roots(mut self, preview_roots: Vec<std::path::PathBuf>) -> Self {
        self.preview_roots = preview_roots;
        self
    }

    pub fn preview_roots(&self) -> &[std::path::PathBuf] {
        &self.preview_roots
    }

    pub fn with_auth(mut self, auth: std::sync::Arc<AuthManager>) -> Self {
        self.auth = Some(auth);
        self
    }

    pub fn with_store(
        mut self,
        store: std::sync::Arc<dyn laser_runtime::RuntimeStore + Send + Sync>,
    ) -> Self {
        self.store = Some(store);
        self
    }

    pub fn with_runtime_db(
        mut self,
        runtime_db: std::sync::Arc<std::sync::Mutex<laser_runtime::RuntimeDb>>,
    ) -> Self {
        let read_db = runtime_db
            .lock()
            .ok()
            .and_then(|guard| guard.open_readonly().ok().flatten())
            .map(|ro| std::sync::Arc::new(std::sync::Mutex::new(ro)));
        self.restore_stops(&runtime_db);
        self.runtime_db = Some(runtime_db.clone());
        self.read_db = read_db.clone();
        if self.approvals.is_none() {
            self.approvals = Some(std::sync::Arc::new(
                approval::ApprovalService::new(runtime_db.clone()).with_read_db(read_db.clone()),
            ));
        }
        self.bind_approval_wake_hook();
        self.with_store(std::sync::Arc::new(laser_runtime::SplitSqliteStore::new(
            runtime_db, read_db,
        )))
    }
    pub fn with_generated_root(mut self, generated_root: std::path::PathBuf) -> Self {
        self.generated_root = Some(generated_root);
        self
    }
}
