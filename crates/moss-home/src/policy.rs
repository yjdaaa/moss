//! Only the origin-checked desktop home_save command accepts these edits.
use super::{HomeControlCoordinator, now};
use moss_voice::settings::{
    BuiltinHomeAssistant, HomeApprovalPreference, HomeOfflineError, read_home_offline,
    save_home_offline,
};
use std::collections::HashSet;

#[derive(serde::Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum HomeEdit {
    Devices {
        settings: BuiltinHomeAssistant,
        expected_revision: u64,
    },
    Policy {
        entity_ids: Vec<String>,
        policy: HomeApprovalPreference,
        confirmed: bool,
        expected_revision: u64,
        expected_credential_revision: u64,
    },
}

impl HomeControlCoordinator {
    pub fn save_settings(&self, change: HomeEdit) -> Result<(), HomeOfflineError> {
        use HomeOfflineError::{Conflict, Invalid, Storage};
        let unavailable = || Storage("家居授权不可用".into());
        let _fence = self.send_fence.lock().map_err(|_| unavailable())?;
        let host = self.host().ok_or_else(unavailable)?;
        let db = host.db.lock().map_err(|_| unavailable())?;
        let (mut current, revision) = read_home_offline(&self.settings_file)?;
        let credential = match change {
            HomeEdit::Devices {
                mut settings,
                expected_revision,
            } => {
                if revision != expected_revision {
                    return Err(Conflict);
                }
                settings.validate_offline().map_err(Invalid)?;
                // Full saves cannot manufacture confirmation or promote Ask.
                for item in &mut settings.entities {
                    let previous = current.entities.iter().find(|old| {
                        settings.base_url == current.base_url && old.entity_id == item.entity_id
                    });
                    item.direct_confirmed = previous.is_some_and(|old| old.direct_confirmed);
                    if item.policy == HomeApprovalPreference::Allow
                        && previous.is_none_or(|old| old.policy != HomeApprovalPreference::Allow)
                    {
                        return Err(Invalid("请在设备行单独确认直接执行"));
                    }
                }
                current = settings;
                None
            }
            HomeEdit::Policy {
                entity_ids,
                policy,
                confirmed,
                expected_revision,
                expected_credential_revision,
            } => {
                let (_, credential) = db.home_token_status().map_err(|_| unavailable())?;
                if revision != expected_revision || credential != expected_credential_revision {
                    return Err(Conflict);
                }
                let mut targets = entity_ids.iter().collect::<HashSet<_>>();
                if targets.is_empty() || targets.len() != entity_ids.len() {
                    return Err(Invalid("设备不能为空或重复"));
                }
                for item in &mut current.entities {
                    if !targets.remove(&item.entity_id) {
                        continue;
                    }
                    if policy == HomeApprovalPreference::Allow && !item.direct_confirmed {
                        if !confirmed {
                            return Err(Invalid("首次直接执行需要确认"));
                        }
                        item.direct_confirmed = true;
                    }
                    item.policy = policy;
                }
                if !targets.is_empty() {
                    return Err(Invalid("请先保存所选设备"));
                }
                Some(credential)
            }
        };
        let next = save_home_offline(&self.settings_file, &current, revision)?;
        // Never take pending while holding db (approval cleanup reads the DB).
        let result = if let Some(credential) = credential {
            db.advance_home_policy(revision, next, credential, now())
        } else {
            db.revoke_home_policy_grants_and_expire_approvals(now())
                .map(|_| ())
        };
        drop(db);
        self.invalidate_pending().map_err(|_| unavailable())?;
        result.map_err(|_| unavailable())
    }
}
