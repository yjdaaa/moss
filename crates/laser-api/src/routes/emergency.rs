use super::super::*;
use crate::jobs::{EstopEpochTable, ManualAirOffAlert, UncertainJob, lock_estop_epochs};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

struct Scope<'a> {
    id: &'a str,
    job: Option<&'a UncertainJob>,
    manual_air: bool,
    air: Vec<(&'a String, &'a ManualAirOffAlert)>,
}

impl<'a> Scope<'a> {
    fn new(
        id: &'a str,
        job: Option<&'a UncertainJob>,
        alerts: &'a BTreeMap<String, ManualAirOffAlert>,
    ) -> Self {
        let air = alerts
            .iter()
            .filter(|(target, alert)| {
                alert.job_id == id
                    || job.is_some_and(|j| laser_device::targets_match_canonical(&j.target, target))
            })
            .collect();
        Self {
            id,
            job,
            manual_air: job.is_some_and(UncertainJob::manual_air_off_required),
            air,
        }
    }

    fn clears_air(&self) -> bool {
        self.manual_air || !self.air.is_empty()
    }

    fn token(&self, host: &str, epochs: &EstopEpochTable) -> String {
        let job = self
            .job
            .map(|j| (j.generation.0, &j.target, epochs.count(&j.target)));
        let air: Vec<_> = self
            .air
            .iter()
            .map(|(key, a)| {
                (
                    key,
                    a.generation.0,
                    &a.job_id,
                    &a.target,
                    epochs.count(&a.target),
                )
            })
            .collect();
        let bytes = serde_json::to_vec(&(host, self.id, job, self.manual_air, air))
            .expect("待确认记录仅含字符串、布尔和整数");
        hex::encode(Sha256::digest(bytes))
    }
}

impl ApiService {
    pub(crate) fn unlock_token(&self, target: &str, epoch: u64) -> String {
        let mut hash = Sha256::new();
        hash.update(self.launch_generation.as_bytes());
        hash.update(epoch.to_be_bytes());
        hash.update(laser_device::canonicalize_target_key(target));
        hex::encode(hash.finalize())
    }

    pub(super) fn live_status_with_unlock(&self, redact: bool) -> serde_json::Value {
        let mut status = self.current_laser_live_status_json(redact);
        if status["state"] == "Alarm"
            && let Some(target) = status["target_key"].as_str()
        {
            let epoch = crate::jobs::current_target_estop_epoch(&self.target_estop_epochs, target);
            status["unlock_token"] = self.unlock_token(target, epoch).into();
        }
        status
    }

    pub(super) fn handle_jobs_stop_targets(&self, ctx: &laser_contracts::CallerContext) -> Vec<u8> {
        // 顶栏急停不依赖 React 页面的生命周期，从后端读取精确任务和原连接目标。
        let Ok(running) = self.active_jobs.lock() else {
            return http_json(500, failure("设备任务表不可用", None));
        };
        let Ok(uncertain) = self.uncertain_jobs.lock() else {
            return http_json(500, failure("待确认停止任务表不可用", None));
        };
        let Ok(air_alerts) = self.manual_air_off_alerts.lock() else {
            return http_json(500, failure("手动关气泵提醒表不可用", None));
        };
        let mut targets = std::collections::BTreeMap::<String, serde_json::Value>::new();
        for (id, job) in uncertain.iter() {
            let scope = Scope::new(id, Some(job), &air_alerts);
            let mut entry = serde_json::json!({"job_id": id, "target": job.target, "state": "unknown",
                "confirm_token": scope.token(&self.launch_generation, &lock_estop_epochs(&self.target_estop_epochs)),
                "clears_stop":true,"clears_air":scope.clears_air(),
            });
            if let Some(map) = entry.as_object_mut() {
                if job.uses_air_assist {
                    map.insert("air_assist_used".into(), serde_json::json!(true));
                }
                if scope.manual_air {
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
            targets.insert(id.clone(), entry);
        }
        let manual_air_off_alerts: Vec<serde_json::Value> = air_alerts
            .values()
            .map(|alert| {
                let scope=Scope::new(&alert.job_id,uncertain.get(&alert.job_id).map(AsRef::as_ref),&air_alerts);
                serde_json::json!({
                    "job_id": alert.job_id,
                    "target": alert.target,
                    "manual_air_off_hint": alert.hint,
                    "created_at": alert.created_at,
                    "confirm_token":scope.token(&self.launch_generation,&lock_estop_epochs(&self.target_estop_epochs)),
                    "clears_stop":scope.job.is_some(), "clears_air":true,
                })
            })
            .collect();
        drop(air_alerts);
        drop(uncertain);
        for (id, job) in running.iter() {
            // 进度浮层（2026-11-02）：顶栏急停只用 job_id / state，这里额外带上只读进度字段
            // （workflow_id、phase、lines_sent、total_lines、elapsed_ms、mode），供全局浮层显示；
            // 只读查询，不改变门禁、不触发任何设备写入。
            let mut live = job.live_send_result();
            if let Some(map) = live.as_object_mut() {
                map.insert("job_id".into(), serde_json::json!(id));
                map.insert("workflow_id".into(), serde_json::json!(job.workflow_id));
                map.insert("state".into(), serde_json::json!("running"));
            }
            targets.insert(id.clone(), live);
        }
        http_json(
            200,
            success(serde_json::json!({
                "jobs": targets.into_values().collect::<Vec<_>>(),
                "air_assist_manual_off_required": !manual_air_off_alerts.is_empty(),
                "manual_air_off_alerts": manual_air_off_alerts,
                "can_acknowledge_stop": self.can_acknowledge_stop(ctx),
            })),
        )
    }

    pub(super) fn handle_jobs_acknowledge_stop(
        &self,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Vec<u8> {
        if !self.can_acknowledge_stop(ctx) {
            return http_json(
                403,
                failure(
                    "必须在界面由操作者现场核实后确认停机",
                    Some(serde_json::json!({ "error_code": "operator_confirmation_required" })),
                ),
            );
        }
        let object = match parse_json_object(body, 64 * 1024) {
            Ok(value) => value,
            Err(error) => return http_json(400, failure(error, None)),
        };
        let job_id = object
            .get("job_id")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let confirmed = parse_bool(object.get("confirmed"), false);
        let (Some(id), true) = (job_id, confirmed) else {
            return http_json(
                400,
                failure(
                    "请同时提供非空 job_id 与 confirmed=true 确认已现场核实停机",
                    None,
                ),
            );
        };
        // 顺序与列表一致。先比对再按同一份清单移除，锁外释放设备句柄。
        let (dropped_job, air_off_acknowledged) = {
            let Ok(mut uncertain) = self.uncertain_jobs.lock() else {
                return http_json(500, failure("待确认停止任务表不可用", None));
            };
            let Ok(mut air) = self.manual_air_off_alerts.lock() else {
                return http_json(500, failure("手动关气泵提醒表不可用", None));
            };
            let scope = Scope::new(id, uncertain.get(id).map(AsRef::as_ref), &air);
            let expected = object.get("confirm_token");
            let epochs = expected.map(|_| lock_estop_epochs(&self.target_estop_epochs));
            if let (Some(token), Some(epochs)) = (expected, epochs.as_ref())
                && (scope.job.is_none() && scope.air.is_empty()
                    || *token != scope.token(&self.launch_generation, epochs))
            {
                return http_json(
                    409,
                    failure(
                        "状态刚变了，请重新核对",
                        Some(serde_json::json!({"error_code":"state_changed"})),
                    ),
                );
            }
            let keys: Vec<_> = scope.air.into_iter().map(|(k, _)| k.clone()).collect();
            for key in &keys {
                air.remove(key);
            }
            (uncertain.remove(id), !keys.is_empty())
        };
        if let Some(job) = &dropped_job {
            self.bench_runs.acknowledged(job);
        }
        let removed = dropped_job.is_some();
        drop(dropped_job);
        http_json(
            200,
            success(serde_json::json!({
                "acknowledged": removed || air_off_acknowledged,
                "air_off_acknowledged": air_off_acknowledged,
            })),
        )
    }
}
