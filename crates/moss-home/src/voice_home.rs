//! Inert Home Assistant service plans. Only the audited coordinator can send them.
#[cfg(test)]
mod approval_mock;
pub(crate) mod approved;
#[cfg(test)]
mod control_mock;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) mod https_transport;
#[cfg(test)]
mod mock_http;
#[cfg(test)]
mod observe_mock;

use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicBool, Ordering},
};

use serde::Deserialize;
use serde_json::{Value, json};

const MAX_SCHEMA_BYTES: usize = 1024 * 1024;
const MAX_STATES: usize = 1000;
const MAX_SERVICES: usize = 2000;
const MAX_ENTITIES: usize = 128;
const MAX_ID_CHARS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HomeDeny {
    InvalidConfig,
    InvalidSchema,
    UnknownEntity,
    #[cfg(test)]
    Unauthorized,
    DuplicateAlias,
    ServiceUnavailable,
    InvalidParameters,
    #[cfg(test)]
    ApprovalRequired,
    Cancelled,
}

pub(crate) use moss_voice::settings::HomeApprovalPreference as HomePolicy;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AllowedMedia {
    pub id: String,
    pub media_type: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AllowedEntity {
    pub entity_id: String,
    pub alias: String,
    pub enabled: bool,
    pub policy: HomePolicy,
    #[serde(default)]
    pub media: Vec<AllowedMedia>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HomeAction {
    TurnOn,
    TurnOff,
    SetTemperature,
    Lock,
    Unlock,
    ArmHome,
    ArmAway,
    Disarm,
    OpenCover,
    CloseCover,
    StopCover,
    PlayMedia,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HomeState {
    pub entity_id: String,
    pub state: String,
    pub last_updated: String,
    pub attributes: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HomeControlPlan {
    pub action: HomeAction,
    pub arguments: Value,
    pub service_path: String,
    pub body: Value,
    pub entity_id: String,
    pub policy_revision: u64,
    pub credential_revision: u64,
    /// Only the dedicated HomeControl executor may consume an approval.
    /// Model/tool callers must never send this inert plan directly.
    pub requires_dedicated_approval: bool,
}

impl HomeControlPlan {
    pub(crate) fn facts(&self, direct: bool) -> serde_json::Map<String, Value> {
        let mut facts = json!({"path":self.service_path,"body":self.body,
            "policy":self.policy_revision,"credential":self.credential_revision});
        if direct {
            facts["approved_by"] = json!("policy");
        }
        facts.as_object().expect("object").clone()
    }
}

pub(crate) struct HomeCatalog {
    entities: HashMap<String, (AllowedEntity, HomeState)>,
    aliases: HashMap<String, String>,
    services: HashSet<(String, String)>,
    policy_revision: u64,
    credential_revision: u64,
}

fn domain_of(entity: &str) -> Option<&str> {
    let (domain, id) = entity.split_once('.')?;
    if !matches!(
        domain,
        "light" | "switch" | "climate" | "lock" | "alarm_control_panel" | "cover" | "media_player"
    ) || id.is_empty()
        || entity.len() > MAX_ID_CHARS
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return None;
    }
    Some(domain)
}

fn allowed_alias(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 64 && !name.chars().any(char::is_control)
}
fn safe_media(item: &AllowedMedia) -> bool {
    // Whitelisted local HA library identifiers only. No URL, path, templating,
    // arbitrary MIME or credential can be supplied by an LLM.
    matches!(item.media_type.as_str(), "music" | "playlist")
        && item.id.starts_with("library_")
        && item.id.len() <= 100
        && item
            .id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}
/// Never expose arbitrary HA attributes to LLM tools. Credentials, PINs,
/// access codes, nested templates and manufacturer metadata are dropped.
fn public_attributes(attributes: &serde_json::Map<String, Value>) -> Value {
    let mut safe = serde_json::Map::new();
    for (key, value) in attributes {
        match key.as_str() {
            "min_temp" | "max_temp" | "temperature" | "current_temperature" => {
                if value.as_f64().is_some_and(f64::is_finite) {
                    safe.insert(key.clone(), value.clone());
                }
            }
            "brightness" => {
                if value.as_u64().is_some_and(|v| v <= 255) {
                    safe.insert(key.clone(), value.clone());
                }
            }
            "unit_of_measurement"
                if value
                    .as_str()
                    .is_some_and(|v| v.len() <= 12 && !v.chars().any(char::is_control)) =>
            {
                safe.insert(key.clone(), value.clone());
            }
            _ => {}
        }
    }
    Value::Object(safe)
}

fn read_json(bytes: &[u8]) -> Result<Value, HomeDeny> {
    if bytes.is_empty() || bytes.len() > MAX_SCHEMA_BYTES {
        return Err(HomeDeny::InvalidSchema);
    }
    serde_json::from_slice(bytes).map_err(|_| HomeDeny::InvalidSchema)
}

impl HomeCatalog {
    /// Both JSON payloads must be obtained by the trusted desktop sync path.
    /// The allowlist is desktop-authored, NEVER generated by a model.
    pub(crate) fn from_snapshots(
        states_json: &[u8],
        services_json: &[u8],
        allowlist: Vec<AllowedEntity>,
        policy_revision: u64,
        credential_revision: u64,
    ) -> Result<Self, HomeDeny> {
        if policy_revision == 0 || credential_revision == 0 || allowlist.len() > MAX_ENTITIES {
            return Err(HomeDeny::InvalidConfig);
        }
        let states = read_json(states_json)?;
        let states = states.as_array().ok_or(HomeDeny::InvalidSchema)?;
        if states.len() > MAX_STATES {
            return Err(HomeDeny::InvalidSchema);
        }
        let mut present = HashMap::new();
        for record in states {
            let id = record
                .get("entity_id")
                .and_then(Value::as_str)
                .ok_or(HomeDeny::InvalidSchema)?;
            if domain_of(id).is_none() {
                continue;
            }
            let state = record
                .get("state")
                .and_then(Value::as_str)
                .ok_or(HomeDeny::InvalidSchema)?;
            let updated = record
                .get("last_updated")
                .and_then(Value::as_str)
                .ok_or(HomeDeny::InvalidSchema)?;
            let attributes = record
                .get("attributes")
                .and_then(Value::as_object)
                .ok_or(HomeDeny::InvalidSchema)?;
            if state.len() > 128
                || updated.len() > 64
                || state.chars().any(char::is_control)
                || present.contains_key(id)
            {
                return Err(HomeDeny::InvalidSchema);
            }
            present.insert(
                id.to_owned(),
                HomeState {
                    entity_id: id.to_owned(),
                    state: state.to_owned(),
                    last_updated: updated.to_owned(),
                    attributes: public_attributes(attributes),
                },
            );
        }
        let services = read_json(services_json)?;
        let services = services.as_array().ok_or(HomeDeny::InvalidSchema)?;
        if services.len() > MAX_SERVICES {
            return Err(HomeDeny::InvalidSchema);
        }
        let mut available = HashSet::new();
        for group in services {
            let domain = group
                .get("domain")
                .and_then(Value::as_str)
                .ok_or(HomeDeny::InvalidSchema)?;
            let listed = group
                .get("services")
                .and_then(Value::as_object)
                .ok_or(HomeDeny::InvalidSchema)?;
            if listed.len() > 100 {
                return Err(HomeDeny::InvalidSchema);
            }
            for service in listed.keys() {
                if service.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                    && service.len() <= 64
                {
                    available.insert((domain.to_owned(), service.to_owned()));
                }
            }
        }
        // Reserve every enabled entity ID before registering aliases, including
        // entities missing from this snapshot. An alias must never redirect a
        // literal entity ID to a different device.
        let selected_ids: HashMap<String, String> = allowlist
            .iter()
            .filter(|item| item.enabled)
            .map(|item| (item.entity_id.to_ascii_lowercase(), item.entity_id.clone()))
            .collect();
        let mut entities = HashMap::new();
        let mut aliases = HashMap::new();
        let mut ids = HashSet::new();
        for item in allowlist {
            let Some(domain) = domain_of(&item.entity_id) else {
                return Err(HomeDeny::InvalidConfig);
            };
            if !ids.insert(item.entity_id.to_ascii_lowercase())
                || !allowed_alias(&item.alias)
                || (matches!(domain, "lock" | "alarm_control_panel" | "cover")
                    && item.policy == HomePolicy::Allow)
                || (!item.media.is_empty() && domain != "media_player")
                || item.media.len() > 32
                || item.media.iter().any(|m| !safe_media(m))
            {
                return Err(HomeDeny::InvalidConfig);
            }
            if !item.enabled {
                continue;
            }
            let alias_key = item.alias.trim().to_lowercase();
            // Even a not-yet-listed entity ID must never be a voice alias
            // for another entity: a future HA sync could otherwise make an
            // explicitly requested device ID target the wrong device.
            if (domain_of(&alias_key).is_some() && alias_key != item.entity_id.to_ascii_lowercase())
                || selected_ids
                    .get(&alias_key)
                    .is_some_and(|id| id != &item.entity_id)
            {
                return Err(HomeDeny::DuplicateAlias);
            }
            if aliases.contains_key(&alias_key) {
                return Err(HomeDeny::DuplicateAlias);
            }
            aliases.insert(alias_key, item.entity_id.clone());
            if let Some(state) = present.get(&item.entity_id) {
                entities.insert(item.entity_id.clone(), (item, state.clone()));
            }
        }
        Ok(Self {
            entities,
            aliases,
            services: available,
            policy_revision,
            credential_revision,
        })
    }
    /// Repeat all current allowlist, service and parameter checks immediately
    /// before consuming a dedicated approval; revisions must also match.
    pub(crate) fn revalidate_plan(
        &self,
        previous: &HomeControlPlan,
        permit: &AtomicBool,
    ) -> Result<(), HomeDeny> {
        if !permit.load(Ordering::Acquire) {
            return Err(HomeDeny::Cancelled);
        }
        if previous.policy_revision != self.policy_revision
            || previous.credential_revision != self.credential_revision
        {
            return Err(HomeDeny::InvalidConfig);
        }
        let now = self.plan(
            &previous.entity_id,
            previous.action,
            &previous.arguments,
            permit,
        )?;
        if &now != previous {
            return Err(HomeDeny::InvalidConfig);
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn selected_count(&self) -> usize {
        self.entities.len()
    }
    pub(crate) fn lookup(&self, query: &str) -> Result<&HomeState, HomeDeny> {
        let key = query.trim().to_lowercase();
        let id = self
            .entities
            .get(query)
            .map(|_| query)
            .or_else(|| self.aliases.get(&key).map(String::as_str))
            .ok_or(HomeDeny::UnknownEntity)?;
        let state = &self.entities.get(id).ok_or(HomeDeny::UnknownEntity)?.1;
        Ok(state)
    }
    pub(crate) fn all_direct(&self, targets: &[String]) -> bool {
        !targets.is_empty()
            && targets.iter().all(|target| {
                self.lookup(target)
                    .ok()
                    .and_then(|state| self.entities.get(&state.entity_id))
                    .is_some_and(|(entry, _)| entry.enabled && entry.policy == HomePolicy::Allow)
            })
    }

    pub(crate) fn plan(
        &self,
        target: &str,
        action: HomeAction,
        parameters: &Value,
        permit: &AtomicBool,
    ) -> Result<HomeControlPlan, HomeDeny> {
        if !permit.load(Ordering::Acquire) {
            return Err(HomeDeny::Cancelled);
        }
        let state = self.lookup(target)?;
        if state.state == "unavailable" || state.state == "unknown" {
            return Err(HomeDeny::ServiceUnavailable);
        }
        let (entry, _) = self
            .entities
            .get(&state.entity_id)
            .ok_or(HomeDeny::UnknownEntity)?;
        let domain = domain_of(&state.entity_id).ok_or(HomeDeny::InvalidConfig)?;
        let service = match (domain, action) {
            ("light" | "switch", HomeAction::TurnOn) => "turn_on",
            ("light" | "switch", HomeAction::TurnOff) => "turn_off",
            ("climate", HomeAction::SetTemperature) => "set_temperature",
            ("lock", HomeAction::Lock) => "lock",
            ("lock", HomeAction::Unlock) => "unlock",
            ("alarm_control_panel", HomeAction::ArmHome) => "alarm_arm_home",
            ("alarm_control_panel", HomeAction::ArmAway) => "alarm_arm_away",
            ("alarm_control_panel", HomeAction::Disarm) => "alarm_disarm",
            ("cover", HomeAction::OpenCover) => "open_cover",
            ("cover", HomeAction::CloseCover) => "close_cover",
            ("cover", HomeAction::StopCover) => "stop_cover",
            ("media_player", HomeAction::PlayMedia) => "play_media",
            _ => return Err(HomeDeny::InvalidParameters),
        };
        if !self
            .services
            .contains(&(domain.to_owned(), service.to_owned()))
        {
            return Err(HomeDeny::ServiceUnavailable);
        }
        let args = parameters.as_object().ok_or(HomeDeny::InvalidParameters)?;
        let mut body = json!({"entity_id":state.entity_id});
        match action {
            HomeAction::TurnOn if domain == "light" => {
                if args.keys().any(|key| key != "brightness") {
                    return Err(HomeDeny::InvalidParameters);
                }
                if let Some(brightness) = args.get("brightness") {
                    let n = brightness.as_u64().ok_or(HomeDeny::InvalidParameters)?;
                    if n > 255 {
                        return Err(HomeDeny::InvalidParameters);
                    }
                    body["brightness"] = json!(n);
                }
            }
            HomeAction::SetTemperature => {
                if args.len() != 1 || !args.contains_key("temperature") {
                    return Err(HomeDeny::InvalidParameters);
                }
                let value = args["temperature"]
                    .as_f64()
                    .ok_or(HomeDeny::InvalidParameters)?;
                let min = state.attributes["min_temp"]
                    .as_f64()
                    .ok_or(HomeDeny::InvalidParameters)?;
                let max = state.attributes["max_temp"]
                    .as_f64()
                    .ok_or(HomeDeny::InvalidParameters)?;
                if !value.is_finite()
                    || !min.is_finite()
                    || !max.is_finite()
                    || min > max
                    || value < min
                    || value > max
                {
                    return Err(HomeDeny::InvalidParameters);
                }
                body["temperature"] = json!(value);
            }
            HomeAction::PlayMedia => {
                if args.len() != 1 || !args.contains_key("library_id") {
                    return Err(HomeDeny::InvalidParameters);
                }
                let id = args["library_id"]
                    .as_str()
                    .ok_or(HomeDeny::InvalidParameters)?;
                let saved = entry
                    .media
                    .iter()
                    .find(|media| media.id == id)
                    .ok_or(HomeDeny::InvalidParameters)?;
                body["media_content_id"] = json!(saved.id);
                body["media_content_type"] = json!(saved.media_type);
            }
            _ if !args.is_empty() => return Err(HomeDeny::InvalidParameters),
            _ => {}
        }
        if !permit.load(Ordering::Acquire) {
            return Err(HomeDeny::Cancelled);
        }
        Ok(HomeControlPlan {
            action,
            arguments: parameters.clone(),
            service_path: format!("/api/services/{domain}/{service}"),
            body,
            entity_id: state.entity_id.clone(),
            policy_revision: self.policy_revision,
            credential_revision: self.credential_revision,
            requires_dedicated_approval: true,
        })
    }
}

/// Deliberate deny-by-default mock-only executor stub. No POST exists and
/// user approval, even if confirmed elsewhere, must not bypass NV15-3.
#[cfg(test)]
pub(crate) fn execute_without_home_control_approval(
    _plan: &HomeControlPlan,
) -> Result<(), HomeDeny> {
    Err(HomeDeny::ApprovalRequired)
}

#[cfg(test)]
mod tests;
