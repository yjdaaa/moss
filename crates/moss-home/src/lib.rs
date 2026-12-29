//! NV15 desktop coordinator. Every control consumes a dedicated, audited
//! approval. Only explicit per-device consent can replace a desktop decision.

mod policy;
pub use policy::HomeEdit;
pub mod home_backup_audit;
pub mod home_readonly;
// 白名单策略、审批后执行与 HTTPS 传输（原 laser-host 私有模块）
mod voice_home;

use crate::voice_home::{AllowedEntity, HomeAction, HomeCatalog, HomeControlPlan};
use crate::voice_home::{
    approved::{HomeControlTransport, dispatch_approved_with_active},
    https_transport::HttpsHomeTransport,
};
use laser_api::ApiService;
use laser_api::approval::{ApprovalService, NewApproval};
use laser_contracts::{
    ApprovalConnection, ApprovalKind, ApprovalSource, ApprovalStatus, CallerContext,
};
use laser_runtime::RuntimeDb;
use moss_voice::settings::BuiltinHomeAssistant;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

const GRANT: &str = "voice.homeassistant.voice_control_consent";
fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
#[derive(Clone)]
struct Pending {
    device: String,
    session: String,
    permit: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    approving: Arc<AtomicBool>,
    fingerprint: String,
    plan: HomeControlPlan,
}
/// 一次调用期间升级出的宿主句柄。
struct Host {
    api_service: Arc<ApiService>,
    db: Arc<Mutex<RuntimeDb>>,
}
pub struct HomeControlCoordinator {
    // 只持弱引用：宿主退出后协调器自动失效（返回 home_disabled），不延长宿主寿命。
    api: Weak<ApiService>,
    db: Weak<Mutex<RuntimeDb>>,
    settings_file: PathBuf,
    pending: Mutex<HashMap<String, Pending>>,
    send_fence: Mutex<()>,
    #[cfg(test)]
    test_fixture: Option<TestFixture>,
}
#[cfg(test)]
struct TestFixture {
    discovery: home_readonly::Discovery,
    transport: Mutex<Option<Box<dyn HomeControlTransport + Send>>>,
}
impl HomeControlCoordinator {
    /// `settings_file` 为运行目录下的 `settings.json`。
    pub fn attach(
        api: &Arc<ApiService>,
        db: &Arc<Mutex<RuntimeDb>>,
        settings_file: PathBuf,
    ) -> Arc<Self> {
        Arc::new(Self {
            api: Arc::downgrade(api),
            db: Arc::downgrade(db),
            settings_file,
            pending: Mutex::new(HashMap::new()),
            send_fence: Mutex::new(()),
            #[cfg(test)]
            test_fixture: None,
        })
    }
    fn host(&self) -> Option<Host> {
        Some(Host {
            api_service: self.api.upgrade()?,
            db: self.db.upgrade()?,
        })
    }
    /// Stop queued approval execution immediately, even if an earlier network
    /// request is waiting. Does not revoke the unrelated voice session permit.
    pub fn invalidate_pending(&self) -> Result<(), &'static str> {
        let mut pending = self.pending.lock().map_err(|_| "home_unavailable")?;
        for item in pending.values() {
            item.active.store(false, Ordering::Release);
        }
        pending.clear();
        Ok(())
    }
    pub fn invalidate_request(&self, id: &str) -> Result<(), &'static str> {
        let mut pending = self.pending.lock().map_err(|_| "home_unavailable")?;
        if let Some(item) = pending.remove(id) {
            item.active.store(false, Ordering::Release);
        }
        Ok(())
    }
    /// Serialize an explicit cancellation with the last permitted POST.
    /// If a POST already started, the approval remains consumed and cannot
    /// be retroactively declared unsent.
    pub fn fence_request_change<T>(
        &self,
        id: &str,
        change: impl FnOnce() -> T,
    ) -> Result<T, &'static str> {
        let _fence = self.send_fence.lock().map_err(|_| "home_unavailable")?;
        self.invalidate_request(id)?;
        Ok(change())
    }
    /// Linearize credential/config changes against the final permitted POST
    /// send. Already-in-flight sends cannot be recalled; their result must
    /// be revalidated and reported unknown on revocation.
    pub fn fence_sensitive_change<T>(&self, change: impl FnOnce() -> T) -> Result<T, &'static str> {
        let _fence = self.send_fence.lock().map_err(|_| "home_unavailable")?;
        self.invalidate_pending()?;
        Ok(change())
    }
    fn profile(&self) -> Result<(BuiltinHomeAssistant, u64, u64, String), &'static str> {
        let host = self.host().ok_or("home_disabled")?;
        let (config, policy) = moss_voice::settings::read_home_offline(&self.settings_file)
            .map_err(|_| "home_invalid")?;
        config.validate_offline().map_err(|_| "home_invalid")?;
        let db = host.db.lock().map_err(|_| "home_unavailable")?;
        let (present, credential) = db.home_token_status().map_err(|_| "home_unavailable")?;
        let grant = db
            .get_secret(GRANT)
            .map_err(|_| "home_unavailable")?
            .ok_or("home_disabled")?;
        let prefix = format!("{policy}:{credential}:");
        let nonce = grant
            .strip_prefix(&prefix)
            .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()));
        if !present
            || policy == 0
            || credential == 0
            || config.base_url.is_empty()
            || !config.entities.iter().any(|e| e.enabled)
            || nonce.is_none()
        {
            return Err("home_disabled");
        }
        Ok((config, policy, credential, grant))
    }
    /// 用户同意（GRANT）且地址、令牌、实体白名单齐全时开启；任一缺失即关闭。
    pub fn enabled(&self) -> bool {
        self.profile().is_ok()
    }
    pub fn consent(
        &self,
        enabled: bool,
        policy: u64,
        credential: u64,
        confirmed: bool,
    ) -> Result<(), &'static str> {
        let host = self.host().ok_or("home_disabled")?;
        if enabled && !confirmed {
            return Err("home_confirmation_required");
        }
        let _fence = self.send_fence.lock().map_err(|_| "home_unavailable")?;
        self.invalidate_pending()?;
        let (config, revision) = moss_voice::settings::read_home_offline(&self.settings_file)
            .map_err(|_| "home_invalid")?;
        config.validate_offline().map_err(|_| "home_invalid")?;
        let db = host.db.lock().map_err(|_| "home_unavailable")?;
        let (present, current) = db.home_token_status().map_err(|_| "home_unavailable")?;
        if revision != policy || current != credential {
            return Err("home_conflict");
        }
        if enabled {
            if !present
                || revision == 0
                || current == 0
                || config.base_url.is_empty()
                || !config.entities.iter().any(|e| e.enabled)
            {
                return Err("home_disabled");
            }
            let mut nonce = [0u8; 32];
            getrandom::fill(&mut nonce).map_err(|_| "home_unavailable")?;
            let nonce = nonce.iter().map(|v| format!("{v:02x}")).collect::<String>();
            db.set_home_control_consent_and_expire_approvals(
                &format!("{policy}:{credential}:{nonce}"),
                now(),
            )
            .map_err(|_| "home_unavailable")?;
        } else {
            db.revoke_home_control_consent_and_expire_approvals(now())
                .map_err(|_| "home_unavailable")?;
        }
        Ok(())
    }
    fn fingerprint(profile: &(BuiltinHomeAssistant, u64, u64, String)) -> String {
        format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(profile).expect("validated settings serialize"))
        )
    }
    fn catalog(
        config: &BuiltinHomeAssistant,
        discovery: &home_readonly::Discovery,
    ) -> Result<HomeCatalog, &'static str> {
        let states=discovery.entities.iter().map(|e|json!({"entity_id":e.entity_id,"state":e.state,"last_updated":e.last_updated,"attributes":e.attributes})).collect::<Vec<_>>();
        let mut groups =
            std::collections::BTreeMap::<String, serde_json::Map<String, Value>>::new();
        for entity in &discovery.entities {
            let domain = entity.entity_id.split_once('.').ok_or("home_invalid")?.0;
            for service in &entity.actions_available {
                groups
                    .entry(domain.into())
                    .or_default()
                    .insert(service.clone(), json!({}));
            }
        }
        let services = groups
            .into_iter()
            .map(|(domain, services)| json!({"domain":domain,"services":services}))
            .collect::<Vec<_>>();
        let allowlist = config
            .entities
            .iter()
            .map(|e| AllowedEntity {
                entity_id: e.entity_id.clone(),
                alias: e.alias.clone(),
                enabled: e.enabled,
                policy: e.policy,
                media: e
                    .media
                    .iter()
                    .map(|m| crate::voice_home::AllowedMedia {
                        id: m.id.clone(),
                        media_type: m.media_type.clone(),
                    })
                    .collect(),
            })
            .collect();
        HomeCatalog::from_snapshots(
            &serde_json::to_vec(&states).map_err(|_| "home_invalid")?,
            &serde_json::to_vec(&services).map_err(|_| "home_invalid")?,
            allowlist,
            discovery.policy_revision,
            discovery.credential_revision,
        )
        .map_err(|_| "home_invalid")
    }
    fn sync(
        &self,
        profile: &(BuiltinHomeAssistant, u64, u64, String),
    ) -> Result<(HomeCatalog, String), &'static str> {
        let host = self.host().ok_or("home_disabled")?;
        let token = host
            .db
            .lock()
            .map_err(|_| "home_unavailable")?
            .home_token_for_connection()
            .map_err(|_| "home_unavailable")?
            .ok_or("home_unauthorized")?;
        #[cfg(test)]
        if let Some(fixture) = &self.test_fixture {
            if fixture.discovery.policy_revision != profile.1
                || fixture.discovery.credential_revision != profile.2
                || self.profile()? != *profile
            {
                return Err("home_conflict");
            }
            return Ok((Self::catalog(&profile.0, &fixture.discovery)?, token));
        }
        // Do not send a second GET or expose an old snapshot if the token,
        // independent control grant or allowlist is revoked while GET is pending.
        let discovery =
            home_readonly::discover_guarded(&profile.0, &token, profile.1, profile.2, || {
                self.profile().is_ok_and(|current| current == *profile)
            })
            .map_err(|_| "home_unavailable")?;
        if self.profile()? != *profile {
            return Err("home_conflict");
        }
        Ok((Self::catalog(&profile.0, &discovery)?, token))
    }
    fn action(name: &str, args: &Value) -> Result<(HomeAction, Value), &'static str> {
        if name == "hass_play_music" {
            let id = args["library_id"]
                .as_str()
                .ok_or("home_invalid_parameters")?;
            return Ok((HomeAction::PlayMedia, json!({"library_id":id})));
        }
        if name != "hass_set_state" {
            return Err("home_invalid_parameters");
        }
        let action = match args["action"].as_str().unwrap_or("") {
            "turn_on" => HomeAction::TurnOn,
            "turn_off" => HomeAction::TurnOff,
            "set_temperature" => HomeAction::SetTemperature,
            "lock" => HomeAction::Lock,
            "unlock" => HomeAction::Unlock,
            "arm_home" => HomeAction::ArmHome,
            "arm_away" => HomeAction::ArmAway,
            "disarm" => HomeAction::Disarm,
            "open_cover" => HomeAction::OpenCover,
            "close_cover" => HomeAction::CloseCover,
            "stop_cover" => HomeAction::StopCover,
            _ => return Err("home_invalid_parameters"),
        };
        let mut params = args.as_object().cloned().ok_or("home_invalid_parameters")?;
        params.remove("entity");
        params.remove("action");
        Ok((action, Value::Object(params)))
    }
    pub fn prepare(
        &self,
        device: &str,
        session: &str,
        name: &str,
        args: &Value,
        targets: &[String],
        turn_valid: impl Fn(&str) -> bool,
    ) -> Result<Value, &'static str> {
        let host = self.host().ok_or("home_disabled")?;
        let context = CallerContext::Voice {
            device_id: device.into(),
            session_id: session.into(),
        };
        let permit = host
            .api_service
            .external_voice_permit(&context)
            .map_err(|_| "voice_session_revoked")?;
        let profile = self.profile()?;
        let fingerprint = Self::fingerprint(&profile);
        if !turn_valid(&fingerprint) {
            return Err("home_turn_cancelled");
        }
        let (catalog, token) = self.sync(&profile)?;
        let (action, params) = Self::action(name, args)?;
        let plan = catalog
            .plan(
                args["entity"].as_str().unwrap_or(""),
                action,
                &params,
                &permit,
            )
            .map_err(|_| "home_invalid_parameters")?;
        let direct = catalog.all_direct(targets)
            && catalog.all_direct(std::slice::from_ref(&plan.entity_id));
        let service = host
            .api_service
            .approvals()
            .cloned()
            .unwrap_or_else(|| Arc::new(ApprovalService::new(host.db.clone())));
        let item = Pending {
            device: device.into(),
            session: session.into(),
            permit,
            active: Arc::new(AtomicBool::new(true)),
            approving: Arc::new(AtomicBool::new(false)),
            fingerprint,
            plan,
        };
        let facts = item.plan.facts(direct);
        let decision = if direct {
            "设备策略放行"
        } else {
            "等待电脑批准"
        };
        let request = NewApproval {
            owner: Some(session.into()),
            voice_permit: Some(item.permit.clone()),
            kind: ApprovalKind::HomeControl,
            target_record: item.plan.entity_id.clone(),
            source: ApprovalSource::Voice,
            session_id: Some(device.into()),
            request_id: None,
            summary: format!(
                "家居动作 {} → {}，{decision}",
                item.plan.service_path, item.plan.entity_id
            ),
            facts: facts.clone(),
            connection: ApprovalConnection::Home {
                fingerprint: item.fingerprint.clone(),
            },
            request: facts,
            client: format!("voice:{device}"),
            removed_fields: vec![],
        };
        // Do not publish a stale card if configuration changed during discovery.
        let fence = self.send_fence.lock().map_err(|_| "home_unavailable")?;
        if self.profile()? != profile || !turn_valid(&item.fingerprint) {
            return Err("home_conflict");
        }
        if direct {
            let record = service
                .create_home_by_policy(request)
                .map_err(|_| "home_approval_failed")?;
            drop(fence);
            let result = self.execute(
                &host,
                &service,
                &item,
                &profile,
                &catalog,
                &token,
                &record.approval_id,
                None,
                || turn_valid(&item.fingerprint),
            );
            if result.is_err() {
                let _ = service.cancel_home_control(&record.approval_id, &record.digest);
            }
            return result;
        }
        let mut pending = self.pending.lock().map_err(|_| "home_unavailable")?;
        pending.retain(|id, item| {
            if item.approving.load(Ordering::Acquire) {
                return true;
            }
            let keep = item.permit.load(Ordering::Acquire)
                && item.active.load(Ordering::Acquire)
                && service
                    .get(id)
                    .is_ok_and(|r| r.status == ApprovalStatus::Pending && r.expires_at > now());
            if !keep {
                item.active.store(false, Ordering::Release);
            }
            keep
        });
        if pending.len() >= 64 {
            return Err("home_capacity");
        }
        let record = service
            .create(request)
            .map_err(|_| "home_approval_failed")?;
        pending.insert(record.approval_id.clone(), item);
        Ok(json!({"approval_required":true,"approval_id":record.approval_id,"status":"pending"}))
    }
    pub fn can_approve(&self, id: &str) -> bool {
        let Some(host) = self.host() else {
            return false;
        };
        let item = {
            let Ok(pending) = self.pending.lock() else {
                return false;
            };
            let Some(item) = pending.get(id).cloned() else {
                return false;
            };
            if item.approving.load(Ordering::Acquire) {
                return false;
            }
            item
        };
        let record_pending = host
            .api_service
            .approvals()
            .cloned()
            .unwrap_or_else(|| Arc::new(ApprovalService::new(host.db.clone())))
            .get(id)
            .is_ok_and(|r| r.status == ApprovalStatus::Pending && r.expires_at > now());
        if !record_pending {
            if !item.approving.load(Ordering::Acquire) {
                let _ = self.invalidate_request(id);
            }
            return false;
        }
        let Ok(profile) = self.profile() else {
            return false;
        };
        if !item.permit.load(Ordering::Acquire) || !item.active.load(Ordering::Acquire) {
            if !item.approving.load(Ordering::Acquire) {
                let _ = self.invalidate_request(id);
            }
            return false;
        }
        item.fingerprint == Self::fingerprint(&profile)
            && host
                .api_service
                .voice_session_allowed(&item.device, &item.session)
    }
    pub fn approve(&self, id: &str, digest: &str, confirmed: bool) -> Result<Value, &'static str> {
        if !confirmed {
            return Err("home_confirmation_required");
        }
        let host = self.host().ok_or("home_disabled")?;
        let service = host
            .api_service
            .approvals()
            .cloned()
            .unwrap_or_else(|| Arc::new(ApprovalService::new(host.db.clone())));
        let item = {
            let pending = self.pending.lock().map_err(|_| "home_unavailable")?;
            let Some(item) = pending.get(id).cloned() else {
                let _ = self.profile()?;
                return Err("home_approval_unavailable");
            };
            if item
                .approving
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return Err("home_conflict");
            }
            item
        };
        struct ApprovingGuard<'a> {
            coord: &'a HomeControlCoordinator,
            id: &'a str,
            approving: Arc<AtomicBool>,
            remove_on_drop: bool,
        }
        impl Drop for ApprovingGuard<'_> {
            fn drop(&mut self) {
                if self.remove_on_drop {
                    if let Ok(mut pending) = self.coord.pending.lock() {
                        pending.remove(self.id);
                    }
                } else {
                    self.approving.store(false, Ordering::Release);
                }
            }
        }
        let mut guard = ApprovingGuard {
            coord: self,
            id,
            approving: item.approving.clone(),
            remove_on_drop: false,
        };
        if !service
            .get(id)
            .is_ok_and(|r| r.status == ApprovalStatus::Pending && r.expires_at > now())
        {
            guard.remove_on_drop = true;
            item.active.store(false, Ordering::Release);
            let _ = self.profile()?;
            return Err("home_approval_unavailable");
        }
        let profile = self.profile()?;
        if !item.permit.load(Ordering::Acquire) || !item.active.load(Ordering::Acquire) {
            guard.remove_on_drop = true;
            item.active.store(false, Ordering::Release);
            return Err("home_conflict");
        }
        if Self::fingerprint(&profile) != item.fingerprint
            || !host
                .api_service
                .voice_session_allowed(&item.device, &item.session)
        {
            return Err("home_conflict");
        }
        let (catalog, token) = self.sync(&profile)?;
        catalog
            .revalidate_plan(&item.plan, &item.permit)
            .map_err(|_| "home_conflict")?;
        let result = self.execute(
            &host,
            &service,
            &item,
            &profile,
            &catalog,
            &token,
            id,
            Some(digest),
            || true,
        );
        guard.remove_on_drop = !service
            .get(id)
            .is_ok_and(|r| r.status == ApprovalStatus::Pending && r.expires_at > now());
        result
    }

    fn execute(
        &self,
        host: &Host,
        service: &ApprovalService,
        item: &Pending,
        profile: &(BuiltinHomeAssistant, u64, u64, String),
        catalog: &HomeCatalog,
        token: &str,
        id: &str,
        desktop_digest: Option<&str>,
        turn_valid: impl Fn() -> bool,
    ) -> Result<Value, &'static str> {
        #[cfg(not(test))]
        let mut network: Box<dyn HomeControlTransport> = Box::new(
            HttpsHomeTransport::new(&profile.0.base_url, token).map_err(|_| "home_invalid")?,
        );
        #[cfg(test)]
        let mut network: Box<dyn HomeControlTransport> = if let Some(fixture) = &self.test_fixture {
            fixture
                .transport
                .lock()
                .map_err(|_| "home_unavailable")?
                .take()
                .ok_or("home_test_transport_missing")?
        } else {
            Box::new(
                HttpsHomeTransport::new(&profile.0.base_url, token).map_err(|_| "home_invalid")?,
            )
        };
        let valid = || {
            self.profile().is_ok_and(|now| &now == profile)
                && turn_valid()
                && item.permit.load(Ordering::Acquire)
                && item.active.load(Ordering::Acquire)
                && host
                    .api_service
                    .voice_session_allowed(&item.device, &item.session)
        };
        struct Guarded<'a, F: Fn() -> bool> {
            network: &'a mut dyn HomeControlTransport,
            valid: F,
            send_fence: &'a Mutex<()>,
        }
        impl<F: Fn() -> bool> HomeControlTransport for Guarded<'_, F> {
            fn submit_once(&mut self, path: &str, body: &Value) -> Result<(), ()> {
                let _fence = self.send_fence.lock().map_err(|_| ())?;
                if !(self.valid)() {
                    return Err(());
                }
                self.network.submit_once(path, body)
            }
            fn read_target_state(
                &mut self,
                entity: &str,
                budget: std::time::Duration,
            ) -> Result<String, ()> {
                if !(self.valid)() {
                    return Err(());
                }
                let result = self.network.read_target_state(entity, budget);
                if !(self.valid)() {
                    return Err(());
                }
                result
            }
            fn read_target_snapshot(
                &mut self,
                entity: &str,
                budget: std::time::Duration,
            ) -> Result<(String, Value), ()> {
                if !(self.valid)() {
                    return Err(());
                }
                let result = self.network.read_target_snapshot(entity, budget);
                if !(self.valid)() {
                    return Err(());
                }
                result
            }
        }
        if !valid() {
            return Err("home_conflict");
        }
        let facts = item.plan.facts(desktop_digest.is_none());
        let current = laser_api::approval::approval_digest(
            ApprovalKind::HomeControl,
            &item.plan.entity_id,
            &facts,
            &ApprovalConnection::Home {
                fingerprint: item.fingerprint.clone(),
            },
        );
        if let Some(digest) = desktop_digest {
            service
                .approve(id, digest, &current)
                .map_err(|_| "home_approval_failed")?;
        } else if !service.get(id).is_ok_and(|record| record.digest == current) {
            return Err("home_conflict");
        }
        let result = dispatch_approved_with_active(
            service,
            id,
            &item.device,
            &item.fingerprint,
            catalog,
            &item.plan,
            &item.permit,
            &item.active,
            &mut Guarded {
                network: network.as_mut(),
                valid,
                send_fence: &self.send_fence,
            },
        );
        if result.is_err() {
            let _ = service.cancel_home_control(id, &current);
            return Err("home_result_unknown");
        }
        let record = service.get(id).map_err(|_| "home_result_unknown")?;
        Ok(json!({"approval_id":id,"status":record.status.as_str(),"outcome":record.outcome}))
    }
}

#[cfg(test)]
mod tests;
