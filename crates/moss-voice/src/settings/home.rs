use super::*;

/// NV15 desktop-authored Home Assistant allowlist, never a control channel.
/// Default disabled. No API tokens, network calls or credentials are stored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BuiltinHomeAssistant {
    pub enabled: bool,
    pub base_url: String,
    pub entities: Vec<BuiltinHomeEntity>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinHomeEntity {
    pub entity_id: String,
    pub alias: String,
    pub enabled: bool,
    #[serde(default)]
    pub policy: HomeApprovalPreference,
    /// 旧存档的 allow 从未获得直接执行授权。仅桌面策略写入可设置此标志。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct_confirmed: bool,
    #[serde(default)]
    pub media: Vec<BuiltinHomeMedia>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinHomeMedia {
    pub id: String,
    pub media_type: String,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeApprovalPreference {
    #[default]
    Ask,
    Allow,
}
impl BuiltinHomeAssistant {
    /// Checks inert settings only; NEVER authorizes real Home Assistant I/O.
    pub fn validate_offline(&self) -> Result<(), &'static str> {
        use std::collections::HashSet;
        if self.enabled {
            return Err("Home Assistant 真实认证和审批未通过，禁止启用");
        }
        if self.base_url.len() > 512 || self.base_url.chars().any(char::is_control) {
            return Err("Home Assistant URL 不符合安全格式");
        }
        if !self.base_url.is_empty() {
            let url =
                reqwest::Url::parse(&self.base_url).map_err(|_| "Home Assistant URL 格式错误")?;
            if url.scheme() != "https"
                || url.host_str().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
                || url.path() != "/"
            {
                return Err("必须填写不含账号、密码、参数和子路径的 HTTPS URL");
            }
        }
        if self.entities.len() > 128 {
            return Err("最多允许配置128个实体");
        }
        let mut ids = HashSet::new();
        let mut aliases = HashSet::new();
        for entry in &self.entities {
            let mut media_ids = HashSet::new();
            if entry.media.len() > 20
                || entry.media.iter().any(|m| {
                    entry.entity_id.split('.').next() != Some("media_player")
                        || !matches!(m.media_type.as_str(), "music" | "playlist")
                        || !m.id.starts_with("library_")
                        || m.id.len() > 100
                        || !m
                            .id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                        || !media_ids.insert(m.id.clone())
                })
            {
                return Err("音乐只接受 media_player 的本地 library_ 白名单，最多20项且不可重复");
            }
            let Some((domain, name)) = entry.entity_id.split_once('.') else {
                return Err("实体 ID 格式错误");
            };
            if !matches!(
                domain,
                "light"
                    | "switch"
                    | "climate"
                    | "lock"
                    | "alarm_control_panel"
                    | "cover"
                    | "media_player"
            ) || name.is_empty()
                || entry.entity_id.len() > 128
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            {
                return Err("实体 ID 不在允许的设备分类内");
            }
            let alias = entry.alias.trim().to_lowercase();
            if alias.is_empty()
                || alias.chars().count() > 64
                || alias.chars().any(char::is_control)
                || !ids.insert(entry.entity_id.to_ascii_lowercase())
                || !aliases.insert(alias)
            {
                return Err("设备 ID 或别名重复或格式无效");
            }
            if matches!(domain, "lock" | "alarm_control_panel" | "cover")
                && entry.policy == HomeApprovalPreference::Allow
            {
                return Err("门锁、报警和窗帘必须每次独立审批");
            }
        }
        // Reserve every legal Home Assistant entity-shaped name, including
        // IDs not yet selected or discovered by this desktop. Otherwise a
        // model request spelling an unlisted ID could accidentally target an
        // unrelated listed device through a user-defined alias.
        if self.entities.iter().any(|entry| {
            let alias = entry.alias.trim().to_lowercase();
            let looks_like_id = alias.split_once('.').is_some_and(|(domain, name)| {
                matches!(
                    domain,
                    "light"
                        | "switch"
                        | "climate"
                        | "lock"
                        | "alarm_control_panel"
                        | "cover"
                        | "media_player"
                ) && !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            });
            alias != entry.entity_id.to_ascii_lowercase() && (ids.contains(&alias) || looks_like_id)
        }) {
            return Err("设备别名不得伪装成其他 Home Assistant 实体 ID");
        }
        Ok(())
    }
}

/// NV15: isolated, versioned offline Home Assistant settings. Nothing here
/// authenticates to HA, exposes a token, or grants any device control.
pub(super) const HOME_REVISION_MAX: u64 = 9_007_199_254_740_991; // JS Number.MAX_SAFE_INTEGER

#[derive(Debug, PartialEq, Eq)]
pub enum HomeOfflineError {
    Invalid(&'static str),
    Conflict,
    Storage(String),
}

pub(super) fn home_snapshot(
    root: &serde_json::Map<String, serde_json::Value>,
) -> Result<(BuiltinHomeAssistant, u64), HomeOfflineError> {
    let Some(voice) = root.get("voice") else {
        return Ok((BuiltinHomeAssistant::default(), 0));
    };
    let voice = voice
        .as_object()
        .ok_or(HomeOfflineError::Invalid("语音配置格式无效"))?;
    let mut home = voice
        .get("builtin_home")
        .map(|value| {
            serde_json::from_value::<BuiltinHomeAssistant>(value.clone())
                .map_err(|_| HomeOfflineError::Invalid("Home Assistant 配置已损坏"))
        })
        .transpose()?
        .unwrap_or_default();
    let revision = match voice.get("builtin_home_revision") {
        None => 0,
        Some(value) => value
            .as_u64()
            .filter(|v| *v <= HOME_REVISION_MAX)
            .ok_or(HomeOfflineError::Invalid("Home Assistant 配置版本无效"))?,
    };
    for entity in &mut home.entities {
        if !entity.direct_confirmed {
            entity.policy = HomeApprovalPreference::Ask;
        }
    }
    home.validate_offline().map_err(HomeOfflineError::Invalid)?;
    Ok((home, revision))
}

/// Strict status read: unlike generic voice settings, corruption is never
/// silently translated to an empty, seemingly safe Home Assistant allowlist.
pub fn read_home_offline(file: &Path) -> Result<(BuiltinHomeAssistant, u64), HomeOfflineError> {
    let root = strict_root(file).map_err(HomeOfflineError::Storage)?;
    home_snapshot(&root)
}

/// Atomic optimistic-concurrency save under the shared settings write lock.
/// Stale desktop windows can neither resurrect removed entities nor overwrite
/// a later policy revision. Other voice sections and top-level keys survive.
pub fn save_home_offline(
    file: &Path,
    next: &BuiltinHomeAssistant,
    expected_revision: u64,
) -> Result<u64, HomeOfflineError> {
    next.validate_offline().map_err(HomeOfflineError::Invalid)?;
    let lock = laser_runtime::settings_store::lock(file);
    let mut root = lock.read_checked().map_err(HomeOfflineError::Storage)?;
    let (current, revision) = home_snapshot(&root)?;
    if revision != expected_revision {
        return Err(HomeOfflineError::Conflict);
    }
    if &current == next {
        return Ok(revision);
    }
    let updated_revision = revision
        .checked_add(1)
        .filter(|v| *v <= HOME_REVISION_MAX)
        .ok_or(HomeOfflineError::Invalid("Home Assistant 配置版本已达上限"))?;
    let voice = root.entry("voice").or_insert_with(|| serde_json::json!({}));
    let voice = voice
        .as_object_mut()
        .ok_or(HomeOfflineError::Invalid("语音配置格式无效"))?;
    voice.insert(
        "builtin_home".into(),
        serde_json::to_value(next)
            .map_err(|_| HomeOfflineError::Invalid("Home Assistant 配置序列化失败"))?,
    );
    voice.insert(
        "builtin_home_revision".into(),
        serde_json::json!(updated_revision),
    );
    lock.write(&root).map_err(HomeOfflineError::Storage)?;
    Ok(updated_revision)
}

/// NV15 portable Home profile format; never contains app_secrets, DPAPI
/// envelopes, approvals, client tokens, voice grants, or task history.
/// Importing is an inert *preview* until the credential is revoked and the
/// caller commits the version-checked new settings.
pub(super) const HOME_PORTABLE_FORMAT: &str = "moss-home-profile-v1";
pub(super) const MAX_HOME_BACKUP_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PortableHomeProfile {
    format: String,
    credentials: String,
    home: BuiltinHomeAssistant,
}

/// Serialize only a dedicated, validated, explicitly allowlisted schema.
/// No generic JSON settings fields or SQLite tables are copied.
pub fn export_home_portable(file: &Path) -> Result<String, HomeOfflineError> {
    let (home, _) = read_home_offline(file)?;
    // Migration transfers an inactive list, never a URL, media-library ID,
    // credential or an authorization snapshot from another machine.
    let safe = PortableHomeProfile {
        format: HOME_PORTABLE_FORMAT.into(),
        credentials: "reenter_on_restore".into(),
        home: home_transfer::sanitize(home),
    };
    let text = serde_json::to_string_pretty(&safe)
        .map_err(|_| HomeOfflineError::Invalid("安全备份生成失败"))?;
    if text.len() > MAX_HOME_BACKUP_BYTES {
        return Err(HomeOfflineError::Invalid("家居备份超过64KiB"));
    }
    Ok(text)
}

/// Parse an untrusted, potentially transferred JSON backup. Reject unknown
/// fields including token, ciphertext, grants and approvals. A restore never
/// auto-activates an entity or preserves automatic permission preferences.
pub fn validate_home_portable(data: &[u8]) -> Result<BuiltinHomeAssistant, HomeOfflineError> {
    if data.is_empty() || data.len() > MAX_HOME_BACKUP_BYTES {
        return Err(HomeOfflineError::Invalid("备份为空或超过64KiB"));
    }
    let safe: PortableHomeProfile = serde_json::from_slice(data)
        .map_err(|_| HomeOfflineError::Invalid("家居备份格式或字段无效"))?;
    if safe.format != HOME_PORTABLE_FORMAT || safe.credentials != "reenter_on_restore" {
        return Err(HomeOfflineError::Invalid("备份来源格式或凭据策略不受支持"));
    }
    safe.home
        .validate_offline()
        .map_err(HomeOfflineError::Invalid)?;
    // Older portable-v1 files might still carry a host URL or media IDs.
    // Treat imported data as untrusted, always sanitize again at restore.
    let config = home_transfer::sanitize(safe.home);
    config
        .validate_offline()
        .map_err(HomeOfflineError::Invalid)?;
    Ok(config)
}
