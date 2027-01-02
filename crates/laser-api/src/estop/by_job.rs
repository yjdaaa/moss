use super::*;

impl ApiService {
    /// 同编号可在多台机器上留下待确认记录。只停该编号涉及的机器。
    pub(crate) fn stop_duplicate_job(
        &self,
        id: &str,
        args: &laser_contracts::LaserSafeActionArgs,
    ) -> Option<laser_contracts::ToolCallResult> {
        let mut machines = Vec::new();
        {
            let active = self.active_jobs.lock().unwrap_or_else(|p| p.into_inner());
            let pending = self
                .uncertain_jobs
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let mut add = |target: &str, route| {
                let target = laser_device::canonicalize_target_key(target);
                if !machines.iter().any(|m: &EstopMachine| m.target == target) {
                    machines.push(EstopMachine { target, route });
                }
            };
            for job in active.values().filter(|j| j.workflow_id == id) {
                add(&job.target, EstopRoute::Running(job.clone()));
            }
            for job in pending.values().filter(|j| j.workflow_id == id) {
                add(&job.target, EstopRoute::Uncertain(job.clone()));
            }
        }
        (machines.len() > 1).then(|| self.stop_machines(args, machines, false).result)
    }

    pub(super) fn stop_machines(
        &self,
        args: &laser_contracts::LaserSafeActionArgs,
        machines: Vec<EstopMachine>,
        dialing: bool,
    ) -> EstopReply {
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
}

/// 按地址拨号写出的最终结果，记回同机待确认记录。只认这一次按下的最后一次结果。
pub(super) fn note_address_banner(
    io: &EstopIo,
    target: &str,
    result: &laser_contracts::ToolCallResult,
) {
    let Some(detail) = result.detail.as_deref() else {
        return;
    };
    let Some(raw) = detail.split("post_reset_banner=").nth(1) else {
        return;
    };
    let word = raw.split([',', ' ', '\n']).next().unwrap_or("");
    let outcome = match word {
        "banner" => laser_device::PostResetBannerOutcome::Banner,
        "timeout" => laser_device::PostResetBannerOutcome::Timeout,
        "eof" => laser_device::PostResetBannerOutcome::Eof,
        "shared" => laser_device::PostResetBannerOutcome::Shared,
        _ => return,
    };
    let pending = io
        .uncertain_jobs
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for job in pending.values() {
        if laser_device::targets_match_canonical(&job.target, target) {
            job.record_banner_outcome(outcome, Some(&io.manual_air_off_alerts));
        }
    }
}
