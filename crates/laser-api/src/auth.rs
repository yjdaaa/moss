use super::*;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone)]
pub struct PairChallenge {
    pub code: String,
    pub expires_at: u64,
}

const DAY: u64 = 86_400;
pub(crate) const LIFETIME: u64 = 90 * DAY;
const MAX_FAILURES: u32 = 20;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Phone {
    id: String,
    last_used_at: u64,
    // 同一天内精确更新内存中的淘汰顺序，不随其他手机配对一起刷盘。
    #[serde(skip)]
    recent: u64,
}

impl Phone {
    fn last_use(&self) -> u64 {
        self.recent.max(self.last_used_at)
    }
    fn active(&self, now: u64) -> bool {
        now.saturating_sub(self.last_use()) < LIFETIME
    }
}

#[derive(Debug, Default)]
struct PairState {
    challenge: Option<PairChallenge>,
    dynamic_failures: u32,
    static_pin_hash: Option<String>,
    expires_at: Option<u64>,
    window_end: u64,
    global_failures: u32,
    failures: HashMap<String, (u32, u64)>,
    tokens: HashMap<String, Phone>,
}

impl PairState {
    fn pin_active(&self, now: u64) -> bool {
        self.expires_at.is_some_and(|end| now < end)
    }

    fn paused_until(&self, now: u64) -> Option<u64> {
        (self.pin_active(now) && self.global_failures >= MAX_FAILURES && now < self.window_end)
            .then_some(self.window_end)
    }
}

#[derive(Debug)]
pub struct AuthManager {
    state: std::sync::Mutex<PairState>,
    runtime_path: Option<std::path::PathBuf>,
}

impl AuthManager {
    pub fn new() -> Self {
        Self {
            state: Default::default(),
            runtime_path: None,
        }
    }

    pub fn with_runtime_path(path: std::path::PathBuf) -> Self {
        Self::load_at(path, unix_seconds())
    }

    fn load_at(path: std::path::PathBuf, now: u64) -> Self {
        let file = laser_runtime::settings_store::settings_path(&path);
        let lock = laser_runtime::settings_store::lock(&file);
        let mut saved = match lock.read_checked() {
            Ok(map) => map,
            Err(error) => {
                laser_runtime::app_log::warn("laser-api", format!("无法加载手机配对设置：{error}"));
                return Self {
                    state: Default::default(),
                    runtime_path: Some(path),
                };
            }
        };
        let hash_ok = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        let mut state = PairState::default();
        let mut migrate = false;
        if let Some(hash) = saved
            .get("lan_static_pin_hash")
            .and_then(|v| v.as_str())
            .filter(|s| hash_ok(s))
        {
            state.expires_at = match saved.get("lan_static_pin_expires_at") {
                None => {
                    migrate = true;
                    Some(now + LIFETIME)
                }
                Some(value) => value.as_u64(),
            };
            state.static_pin_hash = Some(hash.to_ascii_lowercase());
        }
        if let Some(obj) = saved.get("lan_paired_tokens").and_then(|v| v.as_object()) {
            for (hash, value) in obj.iter().take(64) {
                if !hash_ok(hash) {
                    continue;
                }
                let phone: Phone = match value.as_str() {
                    Some(id) => {
                        migrate = true;
                        Phone {
                            id: id.to_owned(),
                            last_used_at: now,
                            recent: 0,
                        }
                    }
                    None => match serde_json::from_value(value.clone()) {
                        Ok(phone) => phone,
                        Err(_) => continue,
                    },
                };
                if !phone.id.is_empty() && phone.active(now) {
                    state.tokens.insert(hash.to_ascii_lowercase(), phone);
                }
            }
        }
        if migrate {
            let map = &mut saved;
            if let Some(end) = state.expires_at {
                map.insert("lan_static_pin_expires_at".into(), end.into());
            }
            map.insert("lan_paired_tokens".into(), serde_json::json!(state.tokens));
            if let Err(error) = lock.write(map) {
                laser_runtime::app_log::warn(
                    "laser-api",
                    format!("手机配对有效期迁移失败，暂停加载旧凭据：{error}"),
                );
                state = PairState::default();
            }
        }
        Self {
            state: std::sync::Mutex::new(state),
            runtime_path: Some(path),
        }
    }

    pub fn issue_code(&self, now: u64) -> Result<PairChallenge, String> {
        let mut state = self.state.lock().map_err(|_| "auth state lock poisoned")?;
        let mut random = [0u8; 4];
        getrandom::fill(&mut random).map_err(|error| error.to_string())?;
        let number = u32::from_le_bytes(random) % 1_000_000;
        let mut code = format!("{number:06}");
        if state
            .static_pin_hash
            .as_ref()
            .is_some_and(|hash| *hash == crate::sha256_hex(code.as_bytes()))
        {
            code = format!("{:06}", (number + 1) % 1_000_000);
        }
        let challenge = PairChallenge {
            code,
            expires_at: now + 300,
        };
        state.challenge = Some(challenge.clone());
        state.dynamic_failures = 0;
        state.failures.clear();
        Ok(challenge)
    }

    pub fn set_static_pin(&self, pin: Option<&str>) -> Result<(), String> {
        self.set_static_pin_at(pin, unix_seconds())
    }

    fn set_static_pin_at(&self, pin: Option<&str>, now: u64) -> Result<(), String> {
        let next_hash = match pin.map(str::trim).filter(|s| !s.is_empty()) {
            None => None,
            Some(raw) if raw.len() == 6 && raw.bytes().all(|b| b.is_ascii_digit()) => {
                Some(crate::sha256_hex(raw.as_bytes()))
            }
            Some(_) => return Err("自定义配对码必须是 6 位数字".into()),
        };
        let mut state = self.state.lock().map_err(|_| "auth state lock poisoned")?;
        let expires = next_hash.as_ref().map(|_| now + LIFETIME);
        if let Some(path) = self.runtime_path.as_deref() {
            update_runtime_settings(Some(path), |map| {
                if let (Some(hash), Some(end)) = (&next_hash, expires) {
                    map.insert("lan_static_pin_hash".into(), hash.clone().into());
                    map.insert("lan_static_pin_expires_at".into(), end.into());
                } else {
                    map.remove("lan_static_pin_hash");
                    map.remove("lan_static_pin_expires_at");
                }
            })?;
        }
        if state
            .challenge
            .as_ref()
            .is_some_and(|c| Some(c.code.as_str()) == pin.map(str::trim))
        {
            state.challenge = None;
        }
        state.static_pin_hash = next_hash;
        state.expires_at = expires;
        state.global_failures = 0;
        state.window_end = 0;
        state.failures.clear();
        Ok(())
    }

    pub(crate) fn pin_status(&self, now: u64) -> (Option<u64>, Option<u64>) {
        self.state
            .lock()
            .map(|s| (s.expires_at, s.paused_until(now)))
            .unwrap_or_default()
    }

    pub fn has_static_pin(&self) -> bool {
        self.state
            .lock()
            .is_ok_and(|s| s.pin_active(unix_seconds()))
    }

    pub fn paired_count(&self) -> usize {
        let now = unix_seconds();
        self.state
            .lock()
            .map(|s| s.tokens.values().filter(|p| p.active(now)).count())
            .unwrap_or(0)
    }

    pub fn is_pairing_active(&self, id: &str) -> bool {
        self.is_pairing_active_at(id, unix_seconds())
    }
    fn is_pairing_active_at(&self, id: &str, now: u64) -> bool {
        !id.is_empty()
            && self
                .state
                .lock()
                .is_ok_and(|s| s.tokens.values().any(|p| p.id == id && p.active(now)))
    }

    #[cfg(test)]
    pub(crate) fn evict_pairing_for_test(&self, pairing_id: &str) {
        if let Ok(mut s) = self.state.lock() {
            s.tokens.retain(|_, phone| phone.id != pairing_id);
        }
    }

    /// 撤销所有已配对设备的长久连接 Token（在 state 锁内同步写盘，防止与并发配对互相覆盖）。
    pub fn revoke_all_tokens(&self) -> Result<usize, String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "auth state lock poisoned".to_owned())?;
        if let Some(path) = self.runtime_path.as_deref() {
            update_runtime_settings(Some(path), |current| {
                current.remove("lan_paired_tokens");
            })?;
        }
        let count = state.tokens.len();
        state.tokens.clear();
        Ok(count)
    }

    pub fn pair(
        &self,
        source_ip: &str,
        code: &str,
        now: u64,
    ) -> Result<(String, String), AuthError> {
        let mut state = self.state.lock().map_err(|_| AuthError::Internal)?;
        let code = code.trim();
        if let Some(&(count, end)) = state.failures.get(source_ip)
            && count >= 5
            && end > now
        {
            return Err(AuthError::Locked(end - now));
        }
        let paused = state.paused_until(now);
        let dynamic = state
            .challenge
            .as_ref()
            .is_some_and(|c| now < c.expires_at && c.code == code);
        let fixed = paused.is_none()
            && state.pin_active(now)
            && code.len() == 6
            && code.bytes().all(|b| b.is_ascii_digit())
            && state
                .static_pin_hash
                .as_ref()
                .is_some_and(|hash| *hash == crate::sha256_hex(code.as_bytes()));
        if !dynamic && !fixed {
            let challenge_active = state.challenge.as_ref().is_some_and(|c| now < c.expires_at);
            if challenge_active {
                state.dynamic_failures += 1;
                if state.dynamic_failures >= MAX_FAILURES {
                    state.challenge = None;
                }
            }
            if state.pin_active(now) && paused.is_none() {
                if now >= state.window_end {
                    state.window_end = now + 3600;
                    state.global_failures = 0;
                }
                state.global_failures += 1;
            }
            if paused.is_none() || challenge_active {
                let entry = state.failures.entry(source_ip.to_owned()).or_default();
                if entry.0 >= 5 {
                    entry.0 = 0;
                }
                entry.0 += 1;
                if entry.0 == 5 {
                    entry.1 = now + 900;
                }
            }
            if let Some(end) = state.paused_until(now) {
                return Err(AuthError::Locked(end - now));
            }
            return Err(AuthError::Invalid);
        }
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|_| AuthError::Internal)?;
        let token = base64::engine::general_purpose::STANDARD.encode(bytes);
        let hash = crate::sha256_hex(&bytes);
        let id = format!("pair-{}", &hash[..12]);
        let mut next = state.tokens.clone();
        next.retain(|_, p| p.active(now));
        if next.len() >= 64
            && let Some(old) = next
                .iter()
                .min_by_key(|(hash, p)| (p.last_use(), *hash))
                .map(|(hash, _)| hash.clone())
        {
            next.remove(&old);
        }
        next.insert(
            hash,
            Phone {
                id: id.clone(),
                last_used_at: now,
                recent: 0,
            },
        );
        if let Some(path) = self.runtime_path.as_deref() {
            update_runtime_settings(Some(path), |map| {
                map.insert("lan_paired_tokens".into(), serde_json::json!(next));
            })
            .map_err(|_| AuthError::Internal)?;
        }
        if dynamic {
            state.challenge = None;
        }
        state.failures.remove(source_ip);
        state.tokens = next;
        Ok((token, id))
    }

    pub fn authorize(&self, bearer: &str) -> Result<String, AuthError> {
        self.authorize_at(bearer, unix_seconds())
    }

    fn authorize_at(&self, bearer: &str, now: u64) -> Result<String, AuthError> {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(bearer)
            .map_err(|_| AuthError::Unauthorized)?;
        let hash = crate::sha256_hex(&raw);
        let mut state = self.state.lock().map_err(|_| AuthError::Internal)?;
        let phone = state
            .tokens
            .get_mut(&hash)
            .filter(|p| p.active(now))
            .ok_or(AuthError::Unauthorized)?;
        if now.saturating_sub(phone.last_used_at) >= DAY {
            if let Some(path) = self.runtime_path.as_deref() {
                // 撤销、配对和续期共用同一把锁；只改当前凭据的时间，绝不插回已删除的令牌。
                laser_runtime::settings_store::update(
                    &laser_runtime::settings_store::settings_path(path),
                    |map| {
                        let saved = map
                            .get_mut("lan_paired_tokens")
                            .and_then(|v| v.get_mut(&hash))
                            .and_then(|v| v.get_mut("last_used_at"))
                            .ok_or("找不到已配对设备")?;
                        *saved = now.into();
                        Ok(())
                    },
                )
                .map_err(|_| AuthError::Internal)?;
            }
            phone.last_used_at = now;
        }
        phone.recent = phone.recent.max(now);
        Ok(phone.id.clone())
    }
}

impl Default for AuthManager {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    Invalid,
    Locked(u64),
    Unauthorized,
    Internal,
}
