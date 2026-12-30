//! 不指明机器的急停停哪几台，以及怎样向一台设备写出 `0x18`（2026-12-26 用户拍板，技术书 r146 / r147）。

use super::*;

/// 等各台回音的总时限：够一次建连（3 秒）加写出和等复位横幅；到点仍没回音的如实报告，不拖住其他台的结果。
const ESTOP_REPLY_BUDGET: std::time::Duration = std::time::Duration::from_secs(4);
/// 启动候选地址连不上时，在这段时间内反复去连。
const ESTOP_DIAL_WINDOW: std::time::Duration = std::time::Duration::from_secs(6);
const ESTOP_DIAL_PAUSE: std::time::Duration = std::time::Duration::from_millis(200);

/// `0x18` 写出去后，看这条由别的线程在读的连接是不是其实已经断开：刚断时第一次写往往也“成功”，
/// 读的那个线程随后才读到断线。`reported_lost` 是读的一方另外记下的断线。
fn died_after_write(
    link: &std::sync::Weak<dyn laser_device::DeviceTransport>,
    reported_lost: impl Fn() -> bool,
) -> bool {
    let deadline = std::time::Instant::now() + laser_device::POST_RESET_BANNER_WAIT_BUDGET;
    loop {
        if reported_lost() || link.upgrade().is_some_and(|link| link.is_peer_closed()) {
            return true;
        }
        if link.strong_count() == 0 || std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// 一台要停的设备，以及向它写 `0x18` 走哪条路。
#[derive(Clone)]
struct EstopMachine {
    target: String,
    route: EstopRoute,
}

#[derive(Clone)]
enum EstopRoute {
    /// 正在刻或走边框：走任务自己的实时通道
    Running(std::sync::Arc<ActiveJob>),
    /// 停机状态不明：走任务留下的通道，没有就重连
    Uncertain(std::sync::Arc<UncertainJob>),
    /// 只知道地址：先借已打开的连接，没有就新开一条
    Address(laser_device::ConnectionSpec),
}

/// 界面启动时要自动连接的那台，以及页面是什么时候打开的（没说就是 `None`，按很早打开处理）。
pub(crate) struct StartupCandidate {
    pub spec: laser_device::ConnectionSpec,
    pub opened_at: Option<std::time::Instant>,
}

/// 用户在 `since` 之后主动断开过、还没重新连上。
fn disconnected_since(
    disconnected_at: &std::sync::Mutex<Option<std::time::Instant>>,
    since: Option<std::time::Instant>,
) -> bool {
    disconnected_at
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_some_and(|at| since.is_none_or(|since| at >= since))
}

/// 一台设备的急停结果。`sent` 只表示 `0x18` 已写出，不等于已经停稳。
pub(crate) struct EstopOutcome {
    pub target: String,
    pub sent: bool,
    pub message: String,
}

/// 不指明机器的急停的回执：整体结论，加上逐台结果（没停住的排前面）。
pub(crate) struct EstopReply {
    pub result: laser_contracts::ToolCallResult,
    pub machines: Vec<EstopOutcome>,
}

impl EstopReply {
    fn refused(result: laser_contracts::ToolCallResult) -> Self {
        Self {
            result,
            machines: Vec::new(),
        }
    }

    fn from_machines(results: Vec<(String, laser_contracts::ToolCallResult)>) -> Self {
        let detail = match results.as_slice() {
            [(_, only)] => only.detail.clone(),
            _ => None,
        };
        let mut machines: Vec<EstopOutcome> = results
            .into_iter()
            .map(|(target, result)| EstopOutcome {
                message: if result.result.contains(&target) {
                    result.result
                } else {
                    format!("{target}：{}", result.result)
                },
                sent: result.success,
                target,
            })
            .collect();
        machines.sort_by_key(|machine| machine.sent);
        let summary = machines
            .iter()
            .map(|machine| machine.message.as_str())
            .collect::<Vec<_>>()
            .join("；");
        let mut result = if machines.iter().all(|machine| machine.sent) {
            laser_contracts::ToolCallResult::ok(summary)
        } else {
            laser_contracts::ToolCallResult::err(summary)
        };
        result.detail = detail;
        Self { result, machines }
    }
}

/// 各台同时执行，到 `deadline` 还没结果的记为 `None`：一台卡住既不耽误别的台写出，也不耽误它们的结果返回。
pub(crate) fn run_on_each<T, W>(
    works: Vec<W>,
    deadline: std::time::Instant,
    spawn: impl Fn(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
) -> Vec<Option<T>>
where
    T: Send + 'static,
    W: FnOnce() -> T + Clone + Send + 'static,
{
    let (reply_tx, replies) = std::sync::mpsc::channel();
    let mut results: Vec<Option<T>> = works.iter().map(|_| None).collect();
    let mut unspawned = Vec::new();
    for (index, work) in works.into_iter().enumerate() {
        let (tx, threaded) = (reply_tx.clone(), work.clone());
        let spawned = spawn(Box::new(move || {
            let _ = tx.send((index, threaded()));
        }));
        if spawned.is_err() {
            unspawned.push((index, work));
        }
    }
    drop(reply_tx);
    // 派不出线程的最后才在这里做：它要是卡住，别的台已经各自在写了
    for (index, work) in unspawned {
        results[index] = Some(work());
    }
    while let Ok((index, result)) =
        replies.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
    {
        results[index] = Some(result);
    }
    results
}

/// 请求里有没有指明机器：当前连接方式对应的地址（网口看 `host`，串口看 `port`）填了才算。
pub(crate) fn names_a_machine(args: &laser_contracts::LaserSafeActionArgs) -> bool {
    let filled = |value: &Option<String>| value.as_deref().is_some_and(|s| !s.trim().is_empty());
    match args
        .connection_mode
        .as_deref()
        .map(|mode| mode.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("network") => filled(&args.host),
        Some("serial") => filled(&args.port),
        _ => filled(&args.host) || filled(&args.port),
    }
}

impl ApiService {
    /// 不指明机器的急停要停哪几台，只在这里决定：所有相关设备全停——正在刻和走边框的、停机状态不明的、
    /// 正在建连的、正开着短连接的（握手、查状态、单条动作），加上现在连着的那台。
    /// 同一台只算一次，优先走任务自己的通道；局域网扫描顺路问到的不算，那可能是别人的机器。
    fn machines_to_stop(&self) -> Vec<EstopMachine> {
        let mut machines: Vec<EstopMachine> = Vec::new();
        let mut add = |target: &str, route: EstopRoute| {
            let target = laser_device::canonicalize_target_key(target);
            if !machines.iter().any(|machine| machine.target == target) {
                machines.push(EstopMachine { target, route });
            }
        };
        {
            // 三张表一起锁：任务从启动到运行、再到待确认停止的途中也一定看得到
            let running = self
                .active_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let uncertain = self
                .uncertain_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let launching = self
                .launching_workflows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for job in running.values() {
                add(&job.target, EstopRoute::Running(job.clone()));
            }
            for job in uncertain.values() {
                add(&job.target, EstopRoute::Uncertain(job.clone()));
            }
            for target in launching.active_targets.values() {
                if let Some(spec) = laser_device::ConnectionSpec::from_target_key(target) {
                    add(target, EstopRoute::Address(spec));
                }
            }
        }
        // 短连接先看、连着的后看：握手成功是先放掉短连接、再标记连着
        for (target, entry) in self
            .short_io_targets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
        {
            if !entry.scanning
                && let Some(spec) = laser_device::ConnectionSpec::from_target_key(target)
            {
                add(target, EstopRoute::Address(spec));
            }
        }
        if let Some(spec) = self.connected_spec() {
            add(&spec.canonical_target_key(), EstopRoute::Address(spec));
        }
        machines
    }

    /// 不指明机器的急停：先作废所有等着启动的请求，再同时停 [`Self::machines_to_stop`] 选出的每一台。
    /// 一台都没有时，按界面启动时要自动连接的地址（`candidate`）去连，连上就写；再没有才用 `.env` 默认设备。
    pub(crate) fn stop_without_target(
        &self,
        args: &laser_contracts::LaserSafeActionArgs,
        ctx: &laser_contracts::CallerContext,
        candidate: Option<StartupCandidate>,
    ) -> EstopReply {
        if !self.voice_caller_allowed(ctx) {
            return EstopReply::refused(voice_revoked_result());
        }
        if args.dry_run != Some(true) {
            crate::jobs::bump_untargeted_estop_epoch(&self.target_estop_epochs);
        }
        let mut machines = self.machines_to_stop();
        let mut dialing = false;
        if machines.is_empty() {
            let fallback = match candidate
                .filter(|page| !disconnected_since(&self.user_disconnected_at, page.opened_at))
            {
                Some(page) => {
                    dialing = true;
                    Ok(page.spec)
                }
                None => laser_tools::resolve_connection_spec(
                    args.port.as_deref(),
                    args.host.as_deref(),
                    args.baudrate,
                    args.telnet_port,
                    args.connection_mode.as_deref(),
                ),
            };
            match fallback {
                Ok(spec) => machines.push(EstopMachine {
                    target: spec.canonical_target_key(),
                    route: EstopRoute::Address(spec),
                }),
                Err(error) => {
                    return EstopReply::refused(laser_contracts::ToolCallResult::err(format!(
                        "没有正在刻或连着的设备，急停没有发出；无法确定设备: {error}"
                    )));
                }
            }
        }

        let io = self.estop_io();
        let give_up = laser_device::CancellationToken::default();
        let budget = if dialing {
            ESTOP_DIAL_WINDOW + ESTOP_REPLY_BUDGET
        } else {
            ESTOP_REPLY_BUDGET
        };
        let deadline = std::time::Instant::now() + budget;
        let targets: Vec<String> = machines.iter().map(|m| m.target.clone()).collect();
        // `machines` 整个交出去：这里再留一份，在刻任务的旧串口句柄就一直放不开
        let works = machines
            .into_iter()
            .map(|machine| {
                let (io, args, give_up) = (io.clone(), args.clone(), give_up.clone());
                move || io.stop_machine(&args, machine, dialing, &give_up)
            })
            .collect();
        let results = run_on_each(works, deadline, |work| {
            std::thread::Builder::new()
                .name("moss-estop".into())
                .spawn(work)
                .map(drop)
        });
        // 按启动地址去连只限这一次请求：到点还没连上的，之后连上也不再写
        if dialing {
            give_up.cancel();
        }
        EstopReply::from_machines(
            targets
                .into_iter()
                .zip(results)
                .map(|(target, result)| {
                    let result = result.unwrap_or_else(|| {
                        laser_contracts::ToolCallResult::err(
                            "设备没有回音，不能确认急停 0x18 已写出，请立刻按实体急停",
                        )
                    });
                    (target, result)
                })
                .collect(),
        )
    }

    pub(crate) fn estop_io(&self) -> EstopIo {
        EstopIo {
            active_jobs: self.active_jobs.clone(),
            uncertain_jobs: self.uncertain_jobs.clone(),
            launching_workflows: self.launching_workflows.clone(),
            estop_epochs: self.target_estop_epochs.clone(),
            open_locks: self.target_open_locks.clone(),
            short_io_targets: self.short_io_targets.clone(),
            manual_air_off_alerts: self.manual_air_off_alerts.clone(),
            persistent_session: self.persistent_session.clone(),
            live_machine_status: self.live_machine_status.clone(),
            twin_event_wake: self.twin_event_wake.clone(),
            guardian_wake: self.guardian_wake.clone(),
            laser_connected: self.laser_connected.clone(),
            laser_connected_target: self.laser_connected_target.clone(),
            shutdown_requested: self.shutdown_requested.clone(),
            user_disconnected_at: self.user_disconnected_at.clone(),
            factory: self.transport_factory.clone(),
            has_custom_factory: self.has_custom_transport_factory,
            dry_run: self.dry_run.clone(),
            block_handler: self.make_dry_run_block_handler(),
        }
    }
}

/// 写急停要用到的共享状态，不借用 [`ApiService`]：每台设备在自己的线程里写，请求先返回也会写完。
#[derive(Clone)]
pub(crate) struct EstopIo {
    active_jobs: ActiveJobs,
    uncertain_jobs: UncertainJobs,
    launching_workflows: LaunchReservations,
    estop_epochs: TargetEstopEpochs,
    open_locks: TargetOpenLocks,
    short_io_targets: ShortIoTargets,
    manual_air_off_alerts: ManualAirOffAlerts,
    persistent_session: crate::service::PersistentSessionSlot,
    live_machine_status: crate::service::LiveMachineStatusSlot,
    twin_event_wake: std::sync::Arc<crate::guardian::GuardianWake>,
    guardian_wake: std::sync::Arc<crate::guardian::GuardianWake>,
    laser_connected: std::sync::Arc<std::sync::atomic::AtomicBool>,
    laser_connected_target:
        std::sync::Arc<std::sync::RwLock<Option<crate::service::ConnectedTargetState>>>,
    shutdown_requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
    user_disconnected_at: std::sync::Arc<std::sync::Mutex<Option<std::time::Instant>>>,
    factory: TransportFactory,
    has_custom_factory: bool,
    dry_run: std::sync::Arc<laser_device::DryRunState>,
    block_handler: laser_device::DryRunBlockHandler,
}

/// 一次急停期间占用的句柄：短 I/O 占位，以及从长连接槽取出的空闲会话（写完还回去）；
/// `borrowed` 记下写 `0x18` 借的是哪条已打开的连接，新开的不记。
#[derive(Default)]
struct EstopLease {
    borrowed: std::sync::Mutex<Option<TransportRef>>,
    short_io: std::sync::Mutex<Option<ShortIoGuard>>,
    idle_session: std::sync::Mutex<
        Option<(
            laser_device::ConnectionSpec,
            std::sync::Arc<dyn laser_device::DeviceTransport>,
        )>,
    >,
}

impl EstopLease {
    fn borrow(&self, link: &std::sync::Arc<dyn laser_device::DeviceTransport>) {
        let mut borrowed = self.borrowed.lock().unwrap_or_else(|e| e.into_inner());
        *borrowed = Some(TransportRef::capture(link));
    }
}

impl EstopIo {
    fn stop_machine(
        &self,
        args: &laser_contracts::LaserSafeActionArgs,
        machine: EstopMachine,
        dialing: bool,
        give_up: &laser_device::CancellationToken,
    ) -> laser_contracts::ToolCallResult {
        let preview = args.dry_run == Some(true);
        let spec = &match machine.route {
            EstopRoute::Running(_) | EstopRoute::Uncertain(_) if preview => {
                return estop_preview_result("急停 0x18");
            }
            EstopRoute::Running(job) => return self.stop_running(job, "急停 0x18"),
            EstopRoute::Uncertain(job) => return self.stop_uncertain(&job, "急停 0x18"),
            EstopRoute::Address(spec) => spec,
        };
        let mut args = args.clone();
        apply_spec_to_safe_action(&mut args, spec);
        let started = std::time::Instant::now();
        let until = started + ESTOP_DIAL_WINDOW;
        loop {
            let result = self.stop_address(&args, Some(spec), give_up);
            let retry = dialing
                && !result.success
                && args.confirmed == Some(true)
                && std::time::Instant::now() + ESTOP_DIAL_PAUSE < until
                && !self
                    .shutdown_requested
                    .load(std::sync::atomic::Ordering::Acquire);
            if !retry {
                return result;
            }
            std::thread::sleep(ESTOP_DIAL_PAUSE);
            // 等着重连时用户主动断开了：不再去连
            if disconnected_since(&self.user_disconnected_at, Some(started)) {
                return result;
            }
        }
    }

    /// 停正在运行的任务：取消作业并立即从它的原通道写 `0x18`；原通道已断开就当场按任务自己的设备参数重连再写。
    /// 收下 `job` 的所有权：重连前要先放开自己手里的旧句柄。
    pub(crate) fn stop_running(
        &self,
        job: std::sync::Arc<ActiveJob>,
        label: &str,
    ) -> laser_contracts::ToolCallResult {
        crate::jobs::bump_target_estop_epoch(&self.estop_epochs, &job.target);
        crate::jobs::cancel_launching_workflows_for_target(&self.launching_workflows, &job.target);
        // 与 HTTP 取消同口径推进取消世代，阻止并发待启动续雕复用急停前快照
        let _ = mark_job_cancelled_in_memory(
            &self.active_jobs,
            &self.launching_workflows,
            &job.workflow_id,
        );
        job.cancel.cancel();
        let link = TransportRef::capture(&job.transport);
        let lost = || {
            job.progress
                .connection_lost
                .load(std::sync::atomic::Ordering::Acquire)
        };
        let broken = if lost() {
            "原连接已断开".to_owned()
        } else {
            match send_emergency_stop_transport(job.transport.as_ref()) {
                Err(error) => error,
                Ok(()) if died_after_write(&link.link, lost) => "原连接已被设备关闭".to_owned(),
                Ok(()) => {
                    return laser_contracts::ToolCallResult::ok(format!(
                        "{label} 已发送到任务的原设备通道（目标 {}），不代表实际停机，请确认硬件状态",
                        job.target
                    ));
                }
            }
        };
        // 先记下断线：发送线程随后转成“停机状态不明”时就不会带着这条连接过去
        job.progress
            .connection_lost
            .store(true, std::sync::atomic::Ordering::Release);
        let spec = job.spec.clone();
        drop(job);
        let failed = |reason: &str| {
            laser_contracts::ToolCallResult::err(format!(
                "作业取消已请求，但急停 0x18 发送失败：{broken}；{reason}"
            ))
        };
        let Some(spec) = spec else {
            return failed("没有重连参数，请使用实体急停");
        };
        let mut args = laser_contracts::LaserSafeActionArgs {
            action: "emergency_stop".into(),
            confirmed: Some(true),
            ..Default::default()
        };
        apply_spec_to_safe_action(&mut args, &spec);
        let dead = std::sync::Arc::new(DeadLinks::default());
        dead.add(link);
        let result = self.stop_address_avoiding(&args, Some(&spec), &Default::default(), &dead);
        if result.success {
            return result;
        }
        failed(&format!("重连后也没能写出：{}", result.result))
    }

    /// 停停机状态不明的任务：走它留下的通道，没有就重连后写 `0x18`。
    pub(crate) fn stop_uncertain(
        &self,
        job: &std::sync::Arc<UncertainJob>,
        label: &str,
    ) -> laser_contracts::ToolCallResult {
        job.cancel.cancel();
        let banner_outcome = match job.write_emergency_stop(
            &self.active_jobs,
            &self.launching_workflows,
            &self.estop_epochs,
            &self.factory,
            &self.open_locks,
            &self.short_io_targets,
            Some(&self.manual_air_off_alerts),
        ) {
            Ok(outcome) => outcome,
            Err(error) => {
                return laser_contracts::ToolCallResult::err(format!(
                    "作业取消已请求，但急停 0x18 发送失败：{error}"
                ));
            }
        };
        let mut msg = format!(
            "{label} 已发送到任务的原设备通道（目标 {}，此前任务结果未知），不代表实际停机，请确认硬件状态",
            job.target
        );
        if banner_outcome == laser_device::PostResetBannerOutcome::Eof {
            msg.push_str("；连接被设备关闭，0x18 可能未送达，请按实体急停");
        }
        laser_contracts::ToolCallResult::with_detail(
            true,
            msg,
            format!("post_reset_banner={}", banner_outcome.as_str()),
        )
    }

    /// 向 `args` 给出的地址写急停 / 软复位：有打开着的连接就借用，没有就新开，写出前不握手。
    pub(crate) fn stop_address(
        &self,
        args: &laser_contracts::LaserSafeActionArgs,
        spec: Option<&laser_device::ConnectionSpec>,
        give_up: &laser_device::CancellationToken,
    ) -> laser_contracts::ToolCallResult {
        self.stop_address_avoiding(args, spec, give_up, &Default::default())
    }

    /// 同 [`Self::stop_address`]，但不借用 `dead` 里的句柄；借来的连接其实也断了就记进去，同一次按下重连再写一次。
    fn stop_address_avoiding(
        &self,
        args: &laser_contracts::LaserSafeActionArgs,
        spec: Option<&laser_device::ConnectionSpec>,
        give_up: &laser_device::CancellationToken,
        dead: &std::sync::Arc<DeadLinks>,
    ) -> laser_contracts::ToolCallResult {
        let (mut result, died) = self.stop_address_once(args, spec, give_up, dead);
        if let Some(link) = died {
            dead.add(link);
            result = self.stop_address_once(args, spec, give_up, dead).0;
        }
        if let Some(spec) = spec {
            self.forget_dead_links(&spec.canonical_target_key(), dead);
        }
        result
    }

    /// 发送线程可能刚好把断掉的句柄带进了“停机状态不明”的记录，从那里也丢掉。
    fn forget_dead_links(&self, target: &str, dead: &DeadLinks) {
        let jobs: Vec<_> = self
            .uncertain_jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .filter(|job| laser_device::targets_match_canonical(&job.target, target))
            .cloned()
            .collect();
        for job in jobs {
            if let Some(link) = job.current_handle().filter(|link| dead.contains(link)) {
                job.discard_handle(&link);
            }
        }
    }

    /// 第二项：借用的那条已打开的连接，而它写不出去或对方已断开。
    fn stop_address_once(
        &self,
        args: &laser_contracts::LaserSafeActionArgs,
        spec: Option<&laser_device::ConnectionSpec>,
        give_up: &laser_device::CancellationToken,
        dead: &std::sync::Arc<DeadLinks>,
    ) -> (laser_contracts::ToolCallResult, Option<TransportRef>) {
        let lease = std::sync::Arc::new(EstopLease::default());
        let opener: laser_tools::TransportOpener = {
            let (io, lease) = (self.clone(), lease.clone());
            let (give_up, dead) = (give_up.clone(), dead.clone());
            std::sync::Arc::new(move |spec, timeout| {
                io.open(spec, timeout, &lease, &give_up, &dead)
            })
        };
        // 应答是否收干净：不干净的长连接不能还回去复用
        let channel_clean = std::sync::atomic::AtomicBool::new(false);
        let result = laser_tools::execute_laser_safe_action_reporting_channel(
            args,
            &opener,
            &|| true,
            None,
            None,
            Some(&channel_clean),
        );
        let mut recyclable = None;
        let banner = result.detail.as_deref().unwrap_or_default();
        let saw_eof = banner.contains("=eof");
        let shared = banner.contains("=shared");
        let idle_session = lease
            .idle_session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some((spec, raw)) = idle_session {
            let target_key = crate::machine_profiles::connection_target_key(&spec);
            let polled = (result.success
                && channel_clean.load(std::sync::atomic::Ordering::Acquire)
                && !saw_eof
                && !raw.is_estop_latched())
            .then(|| {
                laser_device::query_realtime_status_once(
                    raw.as_ref(),
                    std::time::Duration::from_millis(160),
                )
            })
            .filter(|_| !raw.is_estop_latched());
            match polled {
                Some(laser_device::RealtimePollOutcome::Report(report)) => {
                    let deferred = crate::service::connected_deferred_handshake(
                        &self.laser_connected,
                        &self.laser_connected_target,
                        &target_key,
                    )
                    .unwrap_or(false);
                    crate::service::write_live_machine_status(
                        &self.live_machine_status,
                        &self.twin_event_wake,
                        &target_key,
                        spec.mode(),
                        report,
                        deferred,
                    );
                    recyclable = Some((spec, raw));
                }
                Some(laser_device::RealtimePollOutcome::Timeout) => {
                    self.clear_live_status(&target_key);
                    recyclable = Some((spec, raw));
                }
                _ => self.clear_live_status(&target_key),
            }
        } else if let Some(spec) = spec {
            self.clear_live_status(&crate::machine_profiles::connection_target_key(spec));
        }
        let hold = lease
            .short_io
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        drop(hold);
        if let Some((spec, raw)) = recyclable {
            crate::service::recycle_clean_raw_transport(
                &self.persistent_session,
                &self.laser_connected,
                &self.laser_connected_target,
                &self.shutdown_requested,
                &self.active_jobs,
                &self.uncertain_jobs,
                &self.short_io_targets,
                &self.open_locks,
                &self.guardian_wake,
                &spec,
                raw,
            );
        }
        let died = lease
            .borrowed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .filter(|link| {
                !result.success || saw_eof || (shared && died_after_write(&link.link, || false))
            });
        (result, died)
    }

    fn clear_live_status(&self, target_key: &str) {
        crate::service::clear_live_machine_status(
            &self.live_machine_status,
            &self.twin_event_wake,
            target_key,
        );
    }

    /// 急停 / 软复位绝不阻塞等待 `target_open_mutex`（避免排在慢建连或横幅等待后面）：
    /// 先推进每目标急停纪元并取消同目标在途启动预约，再无锁查询活动作业、在途短连接与待确认任务；
    /// 拿不到打开锁时，网络目标另开回退通道并在写出 0x18 后重扫活动表，串口目标有界轮询在途句柄而不双开端口。
    fn open(
        &self,
        spec: &laser_device::ConnectionSpec,
        timeout: std::time::Duration,
        lease: &EstopLease,
        give_up: &laser_device::CancellationToken,
        dead: &DeadLinks,
    ) -> Result<Box<dyn laser_device::DeviceTransport>, String> {
        if give_up.is_cancelled() {
            return Err("本次急停已结束，未打开设备连接".to_owned());
        }
        let target_desc = spec.canonical_target_key();
        let mutex = target_open_mutex(&self.open_locks, &target_desc);
        crate::jobs::bump_target_estop_epoch(&self.estop_epochs, &target_desc);
        crate::jobs::cancel_launching_workflows_for_target(&self.launching_workflows, &target_desc);
        let try_borrow_existing =
            |allow_idle_persistent: bool| -> Option<Box<dyn laser_device::DeviceTransport>> {
                let active_hit = self
                    .active_jobs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .values()
                    .find(|j| {
                        laser_device::targets_match_canonical(&j.target, &target_desc)
                            && !dead.contains(&j.transport)
                    })
                    .cloned();
                if let Some(busy) = active_hit {
                    let _ = mark_job_cancelled_in_memory(
                        &self.active_jobs,
                        &self.launching_workflows,
                        &busy.workflow_id,
                    );
                    busy.cancel.cancel();
                    lease.borrow(&busy.transport);
                    return Some(Box::new(crate::jobs::SharedRealtimeOnlyTransport::new(
                        busy.transport.clone(),
                    ))
                        as Box<dyn laser_device::DeviceTransport>);
                }
                let short_io_hit = crate::jobs::short_io_get(&self.short_io_targets, &target_desc)
                    .filter(|entry| !dead.contains(&entry.transport));
                if let Some(entry) = short_io_hit {
                    lease.borrow(&entry.transport);
                    if let Some(uncertain) = self
                        .uncertain_jobs
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .values()
                        .find(|j| laser_device::targets_match_canonical(&j.target, &target_desc))
                        .cloned()
                    {
                        uncertain.cancel.cancel();
                    }
                    return Some(Box::new(
                        crate::jobs::SharedRealtimeOnlyTransport::with_short_io_stamp(
                            entry.transport,
                            entry.estop_written_at,
                        ),
                    )
                        as Box<dyn laser_device::DeviceTransport>);
                }
                let uncertain_hit = self
                    .uncertain_jobs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .values()
                    .find(|j| laser_device::targets_match_canonical(&j.target, &target_desc))
                    .cloned();
                if let Some(uncertain) = uncertain_hit {
                    uncertain.cancel.cancel();
                    if let Some(existing) = uncertain.current_handle().filter(|h| !dead.contains(h))
                    {
                        lease.borrow(&existing);
                        if let Some(wait_guard) = uncertain.try_claim_banner_wait() {
                            if let Some(guard) = crate::jobs::register_short_io_target_if_vacant(
                                &self.short_io_targets,
                                &target_desc,
                                existing.clone(),
                            ) {
                                *lease
                                    .short_io
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(guard);
                                return Some(Box::new(
                                    crate::jobs::UncertainBannerTrackingTransport {
                                        inner: existing,
                                        uncertain: uncertain.clone(),
                                        alerts: self.manual_air_off_alerts.clone(),
                                        _wait_guard: wait_guard,
                                    },
                                )
                                    as Box<dyn laser_device::DeviceTransport>);
                            }
                            drop(wait_guard);
                        }
                        return Some(Box::new(crate::jobs::SharedRealtimeOnlyTransport::new(
                            existing,
                        ))
                            as Box<dyn laser_device::DeviceTransport>);
                    }
                }
                if allow_idle_persistent && !self.has_custom_factory {
                    let taken = {
                        let mut p_guard = self
                            .persistent_session
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if p_guard.as_ref().is_some_and(|cur| {
                            laser_device::targets_match_canonical(
                                &cur.canonical_target,
                                &target_desc,
                            )
                        }) {
                            p_guard.take()
                        } else {
                            None
                        }
                    };
                    if let Some(session) = taken {
                        // 从 `persistent_session` 独占取出的长连接句柄（仅在持有 `target_open_mutex` 时取出，
                        // 本机无任何并发建连、活动任务或顺序写线程）：
                        // 急停直接走底层实时裸通道写 `0x18` 并等待复位横幅，不永久锁存顺序写端，
                        // 使旁观 USB 串口按急停后仍能刷新实时状态并保留已打开串口（无需重新开关串口触发 DTR）。
                        struct ExclusivePersistentRealtimeTransport(
                            std::sync::Arc<dyn laser_device::DeviceTransport>,
                        );
                        impl laser_device::DeviceTransport for ExclusivePersistentRealtimeTransport {
                            fn write_line(&self, line: &str) -> Result<(), String> {
                                self.0.write_line(line)
                            }
                            fn write_realtime(
                                &self,
                                command: laser_device::RealtimeCommand,
                            ) -> Result<(), String> {
                                self.0.write_realtime(command)
                            }
                            fn send_latched_emergency_stop(&self) -> Result<(), String> {
                                self.0
                                    .write_realtime(laser_device::RealtimeCommand::EmergencyStop)
                            }
                            fn read_line(&self) -> Result<Option<String>, String> {
                                self.0.read_line()
                            }
                            fn read_line_timeout(
                                &self,
                                timeout: std::time::Duration,
                            ) -> Result<Option<String>, String> {
                                self.0.read_line_timeout(timeout)
                            }
                            fn raw_abort_handle(
                                &self,
                            ) -> Option<Box<dyn Fn() -> Result<(), String> + Send + Sync>>
                            {
                                self.0.raw_abort_handle()
                            }
                            fn default_rx_buffer_size(&self) -> usize {
                                self.0.default_rx_buffer_size()
                            }
                            fn dry_run_policy(&self) -> Option<laser_device::DryRunPolicy> {
                                self.0.dry_run_policy()
                            }
                            fn is_dry_run_latched(&self) -> bool {
                                self.0.is_dry_run_latched()
                            }
                            fn is_shared_realtime_only(&self) -> bool {
                                self.0.is_shared_realtime_only()
                            }
                            fn is_estop_latched(&self) -> bool {
                                self.0.is_estop_latched()
                            }
                            fn serial_lifetime(&self) -> std::sync::Weak<()> {
                                self.0.serial_lifetime()
                            }
                            fn is_peer_closed(&self) -> bool {
                                self.0.is_peer_closed()
                            }
                        }

                        let existing = session.raw_transport;
                        lease.borrow(&existing);
                        let guard = crate::jobs::register_short_io_target(
                            &self.short_io_targets,
                            &target_desc,
                            existing.clone(),
                        );
                        *lease
                            .short_io
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(guard);
                        *lease
                            .idle_session
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                            Some((spec.clone(), existing.clone()));
                        return Some(Box::new(ExclusivePersistentRealtimeTransport(existing))
                            as Box<dyn laser_device::DeviceTransport>);
                    }
                }
                None
            };

        if let Some(borrowed) = try_borrow_existing(false) {
            return Ok(borrowed);
        }
        let mut try_open_guard = match mutex.try_lock() {
            Ok(guard) => Some(guard),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        };
        if let Some(borrowed) = try_borrow_existing(try_open_guard.is_some()) {
            return Ok(borrowed);
        }
        if try_open_guard.is_none() && matches!(spec, laser_device::ConnectionSpec::Serial { .. }) {
            let poll_budget = timeout
                .min(laser_device::DEFAULT_TCP_CONNECT_TIMEOUT)
                .max(std::time::Duration::from_millis(50));
            let deadline = std::time::Instant::now() + poll_budget;
            loop {
                if let Some(borrowed) = try_borrow_existing(false) {
                    return Ok(borrowed);
                }
                match mutex.try_lock() {
                    Ok(guard) => {
                        try_open_guard = Some(guard);
                        break;
                    }
                    Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                        try_open_guard = Some(poisoned.into_inner());
                        break;
                    }
                    Err(std::sync::TryLockError::WouldBlock) => {}
                }
                if std::time::Instant::now() >= deadline {
                    return Err(format!(
                        "等待串口 {target_desc} 在途建连释放或登记句柄超时，急停 0x18 未发出，请立刻按物理急停"
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            if let Some(borrowed) = try_borrow_existing(try_open_guard.is_some()) {
                return Ok(borrowed);
            }
        }
        if matches!(spec, laser_device::ConnectionSpec::Serial { .. }) {
            dead.wait_released(&target_desc, || self.forget_dead_links(&target_desc, dead))?;
        }
        let was_fallback = try_open_guard.is_none();
        let opened: Box<dyn laser_device::DeviceTransport> = Box::new(
            laser_device::DryRunTransport::wrap((self.factory)(spec)?, self.dry_run.clone())
                .with_block_handler(self.block_handler.clone()),
        );
        if give_up.is_cancelled() {
            return Err("本次急停已结束，未写出".to_owned());
        }
        let transport_arc: std::sync::Arc<dyn laser_device::DeviceTransport> =
            std::sync::Arc::from(opened);
        if let Some(guard) = crate::jobs::register_short_io_target_if_vacant(
            &self.short_io_targets,
            &target_desc,
            transport_arc.clone(),
        ) {
            *lease
                .short_io
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(guard);
        }
        drop(try_open_guard);
        if was_fallback {
            return Ok(Box::new(crate::jobs::FallbackEstopTransport {
                inner: transport_arc,
                active_jobs: self.active_jobs.clone(),
                launching_workflows: self.launching_workflows.clone(),
                target: target_desc,
            }) as Box<dyn laser_device::DeviceTransport>);
        }
        Ok(Box::new(transport_arc) as Box<dyn laser_device::DeviceTransport>)
    }
}

pub(crate) fn estop_preview_result(label: &str) -> laser_contracts::ToolCallResult {
    laser_contracts::ToolCallResult::ok(format!("仅预览：{label}；未向设备发送"))
}
