use super::super::*;
use crate::jobs::{EstopEpochTable, ManualAirOffAlert, UncertainJob, lock_estop_epochs};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

struct Scope<'a> {
    id: &'a str,
    key: Option<&'a String>,
    job: Option<&'a UncertainJob>,
    manual_air: bool,
    air: Vec<(&'a String, &'a ManualAirOffAlert)>,
}

impl<'a> Scope<'a> {
    fn list(
        jobs: &'a std::collections::HashMap<String, std::sync::Arc<UncertainJob>>,
        alerts: &'a BTreeMap<String, ManualAirOffAlert>,
    ) -> Vec<Self> {
        let mut scopes = Vec::new();
        for (key, job) in jobs {
            let air = alerts
                .iter()
                .filter(|(_, a)| laser_device::targets_match_canonical(&job.target, &a.target))
                .collect();
            scopes.push(Self {
                key: Some(key),
                id: &job.workflow_id,
                job: Some(job),
                manual_air: job.manual_air_off_required(),
                air,
            });
        }
        for (key, a) in alerts {
            if scopes.iter().any(|s| s.pairs(a)) {
                continue;
            }
            // 没有停机记录时，同编号同机的多条气泵提醒合成一个范围。
            if let Some(scope) = scopes.iter_mut().find(|s| {
                s.job.is_none()
                    && s.id == a.job_id
                    && s.air.first().is_some_and(|(_, item)| {
                        laser_device::targets_match_canonical(&item.target, &a.target)
                    })
            }) {
                scope.air.push((key, a));
            } else {
                scopes.push(Self {
                    key: None,
                    id: &a.job_id,
                    job: None,
                    manual_air: false,
                    air: vec![(key, a)],
                });
            }
        }
        scopes
    }
    fn pairs(&self, a: &ManualAirOffAlert) -> bool {
        if self.id != a.job_id {
            return false;
        }
        let same_machine = self
            .job
            .is_some_and(|j| laser_device::targets_match_canonical(&j.target, &a.target));
        same_machine || self.air.iter().any(|(_, item)| std::ptr::eq(*item, a))
    }
    fn recovered(&self) -> bool {
        self.job
            .and_then(|j| j.run.as_ref()?.recovered_at())
            .is_some()
            || self
                .air
                .iter()
                .any(|(_, a)| a.run.as_ref().and_then(|r| r.recovered_at()).is_some())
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
        let scopes = Scope::list(&uncertain, &air_alerts);
        for scope in &scopes {
            let (Some(job), Some(key)) = (scope.job, scope.key) else {
                continue;
            };
            let id = scope.id;
            let mut entry = serde_json::json!({"job_id": id, "target": job.target, "state": "unknown",
                "confirm_token": scope.token(&self.launch_generation, &lock_estop_epochs(&self.target_estop_epochs)),
                "clears_stop":true,"clears_air":scope.clears_air(),
            });
            if let Some(map) = entry.as_object_mut() {
                if let Some(at) = job.run.as_ref().and_then(|r| r.recovered_at()) {
                    map.insert("recovered".into(), true.into());
                    map.insert("started_at".into(), at.into());
                }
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
            targets.insert(format!("pending:{key}"), entry);
        }
        let manual_air_off_alerts: Vec<serde_json::Value> = air_alerts
            .values()
            .map(|alert| {
                let scope=scopes.iter().find(|s|s.pairs(alert)).expect("气泵确认范围");
                let mut value=serde_json::json!({
                    "job_id": alert.job_id,
                    "target": alert.target,
                    "manual_air_off_hint": alert.hint,
                    "created_at": alert.created_at,
                    "confirm_token":scope.token(&self.launch_generation,&lock_estop_epochs(&self.target_estop_epochs)),
                    "clears_stop":scope.job.is_some(), "clears_air":true,
                });
                if let Some(at)=alert.run.as_ref().and_then(|r|r.recovered_at()){
                    value["recovered"]=true.into();
                    value["started_at"]=at.into();
                }
                value
            })
            .collect();
        drop(scopes);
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
        let mut changed = Vec::new();
        let (dropped_job, air_off_acknowledged) = {
            let Ok(mut uncertain) = self.uncertain_jobs.lock() else {
                return http_json(500, failure("待确认停止任务表不可用", None));
            };
            let Ok(mut air) = self.manual_air_off_alerts.lock() else {
                return http_json(500, failure("手动关气泵提醒表不可用", None));
            };
            let expected = object.get("confirm_token");
            let epochs = lock_estop_epochs(&self.target_estop_epochs);
            let mut candidates = Scope::list(&uncertain, &air)
                .into_iter()
                .filter(|s| s.id == id);
            let selected = if let Some(token) = expected {
                candidates.find(|s| *token == s.token(&self.launch_generation, &epochs))
            } else {
                let first = candidates.next();
                if first.is_none() {
                    return http_json(
                        200,
                        success(
                            serde_json::json!({"acknowledged":false,"air_off_acknowledged":false}),
                        ),
                    );
                }
                first.filter(|s| !s.recovered() && candidates.next().is_none())
            };
            let Some(scope) = selected else {
                return http_json(
                    409,
                    failure(
                        "状态刚变了，请重新核对",
                        Some(serde_json::json!({"error_code":"state_changed"})),
                    ),
                );
            };
            let key = scope.key.cloned();
            let keys: Vec<_> = scope.air.into_iter().map(|(k, _)| k.clone()).collect();
            drop(candidates);
            for k in &keys {
                if let Some(run) = air.remove(k).and_then(|a| a.run) {
                    run.clear_air();
                    changed.push(run);
                }
            }
            let removed = key.and_then(|k| uncertain.remove(&k));
            if let Some(run) = removed.as_ref().and_then(|j| j.run.clone()) {
                run.clear_stop();
                changed.push(run);
            }
            for run in &changed {
                run.close_if_clear();
            }
            (removed, !keys.is_empty())
        };
        let mut once = Vec::new();
        for run in changed {
            if once.iter().any(|kept| std::sync::Arc::ptr_eq(kept, &run)) {
                continue;
            }
            once.push(run);
        }
        for run in once {
            run.enqueue();
        }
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
