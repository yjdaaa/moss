use super::*;

pub(super) fn read_root(settings_file: &Path) -> serde_json::Map<String, serde_json::Value> {
    laser_runtime::settings_store::read(settings_file)
}

/// 持 `settings_store` 写锁执行 `load -> mutate -> save`，避免并发子分区写入互相覆盖。
pub fn update_voice<R>(
    settings_file: &Path,
    mutate: impl FnOnce(&mut VoiceSettings) -> Result<R, String>,
) -> Result<R, String> {
    update_voice_with_jev_feedback(settings_file, |voice| mutate(voice).map(|out| (out, None)))
}

/// 持 `settings_store` 写锁更新顶层与 `voice` 字段时可选同步的顶层键。
#[derive(Debug, Default)]
pub struct RootVoiceUpdate {
    pub endpoint: Option<Option<String>>,
    pub extra_endpoints: Option<Vec<String>>,
    pub disabled_tools: Option<Vec<String>>,
    pub jev_feedback: Option<bool>,
}

/// 写回前严格解析已有 `voice` 子分区：缺省或 null 按默认值初始化；
/// 若已存在但反序列化失败则明确拒写，禁止拿空默认值静默覆盖整份语音配置。
pub(super) fn parse_voice_section_checked(
    root: &serde_json::Map<String, serde_json::Value>,
) -> Result<VoiceSettings, String> {
    match root.get("voice") {
        None | Some(serde_json::Value::Null) => Ok(VoiceSettings::new_install()),
        Some(value) => serde_json::from_value::<VoiceSettings>(value.clone())
            .map_err(|error| format!("语音配置 voice 分区格式已损坏，已拒绝覆盖写盘: {error}")),
    }
}

/// 持 `settings_store` 写锁读取最新 `settings.json` 与 `voice` 子分区，
/// 仅在锁内修改本次涉及的字段并写回，避免锁外读取的旧整份快照覆盖并发隐私/功能开关。
pub fn update_voice_with_root<R, E>(
    settings_file: &Path,
    mutate: impl FnOnce(
        &serde_json::Map<String, serde_json::Value>,
        &mut VoiceSettings,
    ) -> Result<(R, RootVoiceUpdate), E>,
    map_io_err: impl Fn(String) -> E,
) -> Result<R, E> {
    let lock = laser_runtime::settings_store::lock(settings_file);
    let mut root = lock.read_checked().map_err(&map_io_err)?;
    let mut voice = parse_voice_section_checked(&root).map_err(&map_io_err)?;
    // n75：写回前先迁移旧角色编号，避免把旧值原样写回
    migrate_personas(&mut voice.builtin_local);
    migrate_wait_cue(&mut voice.builtin_local);
    sync_barge_in(&mut voice.builtin_local);
    voice.builtin_models.sync_all();
    voice.builtin_vision.sync_profiles();
    voice.builtin_jev.sync_profiles();
    let (out, update) = mutate(&root, &mut voice)?;
    voice.builtin_models.sync_all();
    voice.builtin_vision.sync_profiles();
    voice.builtin_jev.sync_profiles();
    apply_voice_to_root(
        &mut root,
        &voice,
        update.endpoint.as_ref().map(|v| v.as_deref()),
        update.extra_endpoints.as_deref(),
        update.disabled_tools.as_deref(),
        update.jev_feedback,
    )
    .map_err(&map_io_err)?;
    lock.write(&root).map_err(map_io_err)?;
    Ok(out)
}

/// 持 `settings_store` 写锁原子更新 `voice` 子分区与可选顶层 `jev_enabled`。
pub fn update_voice_with_jev_feedback<R>(
    settings_file: &Path,
    mutate: impl FnOnce(&mut VoiceSettings) -> Result<(R, Option<bool>), String>,
) -> Result<R, String> {
    let lock = laser_runtime::settings_store::lock(settings_file);
    let mut root = lock.read_checked()?;
    let mut voice = parse_voice_section_checked(&root)?;
    // n75：写回前先迁移旧角色编号，避免把旧值原样写回
    migrate_personas(&mut voice.builtin_local);
    migrate_wait_cue(&mut voice.builtin_local);
    sync_barge_in(&mut voice.builtin_local);
    voice.builtin_models.sync_all();
    voice.builtin_vision.sync_profiles();
    voice.builtin_jev.sync_profiles();
    let (out, jev_feedback) = mutate(&mut voice)?;
    voice.builtin_models.sync_all();
    voice.builtin_vision.sync_profiles();
    voice.builtin_jev.sync_profiles();
    apply_voice_to_root(&mut root, &voice, None, None, None, jev_feedback)?;
    lock.write(&root)?;
    Ok(out)
}

/// 读取语音设置；文件缺失、损坏或旧版本没有 `voice` 时返回默认值。
pub fn load(settings_file: &Path) -> VoiceSettings {
    let mut voice: VoiceSettings = match laser_runtime::settings_store::read_checked(settings_file)
    {
        Ok(root) => match root.get("voice") {
            // 全新安装（设置文件不存在，或旧版本从没写过语音设置）：用新安装默认组合（n111）
            None | Some(serde_json::Value::Null) => VoiceSettings::new_install(),
            // 已有语音设置但读不出来：保持原有行为退回默认值，不套用新安装组合
            Some(value) => serde_json::from_value(value.clone()).unwrap_or_default(),
        },
        // 设置文件损坏：不当成新安装
        Err(_) => VoiceSettings::default(),
    };
    migrate_personas(&mut voice.builtin_local);
    migrate_wait_cue(&mut voice.builtin_local);
    sync_barge_in(&mut voice.builtin_local);
    voice.builtin_models.sync_all();
    voice.builtin_vision.sync_profiles();
    voice.builtin_jev.sync_profiles();
    voice
}

/// 保存语音设置，保留 `settings.json` 中的其他键。
pub fn save(settings_file: &Path, voice: &VoiceSettings) -> Result<(), String> {
    save_all(settings_file, voice, None, None, None)
}

/// 读取顶层 `jev_enabled`（系统设置与加工反馈共用的 Jev 开关）。
pub fn jev_feedback_enabled(settings_file: &Path) -> bool {
    read_root(settings_file)
        .get("jev_enabled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// 一次原子写入 `voice` 与可选的顶层 `jev_enabled`（与系统设置的加工反馈开关保持同步）。
pub fn save_with_jev_feedback(
    settings_file: &Path,
    voice: &VoiceSettings,
    jev_feedback: Option<bool>,
) -> Result<(), String> {
    save_all_inner(settings_file, voice, None, None, None, jev_feedback)
}
/// 当前顶层 `mcp_endpoint`（MOSS 小智桥使用的地址）。
pub fn mcp_endpoint(settings_file: &Path) -> Option<String> {
    read_root(settings_file)
        .get("mcp_endpoint")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// 已删除的自建服务端链路在 `voice` 对象里留下的键（2026-11-17）：读取时忽略，迁移时删除。
pub(super) const LEGACY_SELF_HOSTED_KEYS: [&str; 7] = [
    "server_dir",
    "python",
    "args",
    "server_port",
    "self_hosted_mcp_endpoint",
    "official_mcp_endpoint",
    "endpoint_health_url",
];

/// 一次性迁移已删除的自建服务端链路（2026-11-17 用户决定）。桌面端在启动小智桥之前调用。
///
/// 只在 `voice.mode` 仍为 `"self_hosted"` 时改写文件：链路改为内置服务；旧 `voice` 对象里备份的
/// 官方接入点（`official_mcp_endpoint`，非空时）写回顶层 `mcp_endpoint`——与原来“切回官方时恢复备份”
/// 相同；没有备份时 `mcp_endpoint` 原样不动；再删掉自建链路专用的旧键。其他键全部保留。
/// 返回是否改写了文件；文件缺失或不需要迁移时返回 `Ok(false)`，文件损坏时返回错误且不覆盖。
pub fn migrate_legacy_self_hosted(settings_file: &Path) -> Result<bool, String> {
    let lock = laser_runtime::settings_store::lock(settings_file);
    let mut root = lock.read_checked()?;
    let Some(voice) = root
        .get_mut("voice")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return Ok(false);
    };
    if voice.get("mode").and_then(serde_json::Value::as_str) != Some("self_hosted") {
        return Ok(false);
    }
    voice.insert("mode".into(), serde_json::Value::String("builtin".into()));
    let text = |voice: &serde_json::Map<String, serde_json::Value>, key: &str| {
        voice
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let official = text(voice, "official_mcp_endpoint");
    let self_hosted = text(voice, "self_hosted_mcp_endpoint");
    for key in LEGACY_SELF_HOSTED_KEYS {
        voice.remove(key);
    }
    match official {
        Some(official) => {
            root.insert("mcp_endpoint".into(), serde_json::Value::String(official));
        }
        // 没有官方备份：顶层接入点若还是原来的自建接入点（那个服务端 MOSS 已不再启动），清掉，
        // 免得连接桥一直对着不存在的地址重试；用户另设的地址不动
        None => {
            let current = root
                .get("mcp_endpoint")
                .and_then(serde_json::Value::as_str)
                .map(str::trim);
            if self_hosted.is_some() && current == self_hosted.as_deref() {
                root.remove("mcp_endpoint");
            }
        }
    }
    lock.write(&root)?;
    Ok(true)
}

/// 附加接入点（顶层 `mcp_extra_endpoints`，NV8）。
pub fn extra_mcp_endpoints(settings_file: &Path) -> Vec<String> {
    string_list(&read_root(settings_file), "mcp_extra_endpoints")
}

/// 用户关闭的工具（顶层 `mcp_disabled_tools`，NV8；MOSS 后端启动时读取）。
pub fn disabled_tools(settings_file: &Path) -> Vec<String> {
    string_list(&read_root(settings_file), "mcp_disabled_tools")
}

pub(crate) fn string_list(
    root: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Vec<String> {
    root.get(key)
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// 一次写入 `voice` 与可选的顶层键（避免中途状态）：`endpoint` 为 `Some(None)` 时删除 `mcp_endpoint`；
/// 列表为空时删除对应的键。
pub fn save_all(
    settings_file: &Path,
    voice: &VoiceSettings,
    endpoint: Option<Option<&str>>,
    extra_endpoints: Option<&[String]>,
    disabled_tools: Option<&[String]>,
) -> Result<(), String> {
    save_all_inner(
        settings_file,
        voice,
        endpoint,
        extra_endpoints,
        disabled_tools,
        None,
    )
}

pub(super) fn apply_voice_to_root(
    root: &mut serde_json::Map<String, serde_json::Value>,
    voice: &VoiceSettings,
    endpoint: Option<Option<&str>>,
    extra_endpoints: Option<&[String]>,
    disabled_tools: Option<&[String]>,
    jev_feedback: Option<bool>,
) -> Result<(), String> {
    let external = root
        .get("voice")
        .and_then(|v| v.get("mcp_servers"))
        .cloned();
    let home = root
        .get("voice")
        .and_then(|v| v.get("builtin_home"))
        .cloned();
    let home_revision = root
        .get("voice")
        .and_then(|v| v.get("builtin_home_revision"))
        .cloned();
    let mut normalized = voice.clone();
    sync_barge_in(&mut normalized.builtin_local);
    normalized.builtin_models.sync_all();
    normalized.builtin_vision.sync_profiles();
    normalized.builtin_jev.sync_profiles();
    let mut updated = serde_json::to_value(&normalized).map_err(|error| error.to_string())?;
    let wait_style = effective_wait_cue_style(&normalized.builtin_local);
    if let Some(local_obj) = updated
        .get_mut("builtin_local")
        .and_then(serde_json::Value::as_object_mut)
    {
        local_obj.insert(
            "wait_cue".into(),
            serde_json::Value::Bool(wait_style != "off"),
        );
        local_obj.insert(
            "wait_cue_style".into(),
            serde_json::Value::String(wait_style.to_owned()),
        );
    }
    // Generic saves must not overwrite independently maintained MCP or Home
    // settings; in particular, a stale voice form cannot undo home revocation.
    if let Some(external) = external {
        updated["mcp_servers"] = external;
    } else if let Some(object) = updated.as_object_mut() {
        object.remove("mcp_servers");
    }
    // Only the version-checked home writer may introduce or modify HA settings.
    // A generic settings save must never enable HA on a fresh installation.
    updated["builtin_home"] = home.unwrap_or_else(|| {
        serde_json::json!({
            "enabled":false,"base_url":"","entities":[]
        })
    });
    if let Some(home_revision) = home_revision {
        updated["builtin_home_revision"] = home_revision;
    } else if let Some(object) = updated.as_object_mut() {
        object.remove("builtin_home_revision");
    }
    root.insert("voice".into(), updated);
    if let Some(endpoint) = endpoint {
        match endpoint.map(str::trim).filter(|value| !value.is_empty()) {
            Some(value) => {
                root.insert(
                    "mcp_endpoint".into(),
                    serde_json::Value::String(value.to_owned()),
                );
            }
            None => {
                root.remove("mcp_endpoint");
            }
        }
    }
    for (key, list) in [
        ("mcp_extra_endpoints", extra_endpoints),
        ("mcp_disabled_tools", disabled_tools),
    ] {
        match list {
            Some([]) => {
                root.remove(key);
            }
            Some(list) => {
                root.insert(key.into(), serde_json::json!(list));
            }
            None => {}
        }
    }
    if let Some(enabled) = jev_feedback {
        root.insert("jev_enabled".into(), serde_json::Value::Bool(enabled));
    }
    Ok(())
}

pub(super) fn save_all_inner(
    settings_file: &Path,
    voice: &VoiceSettings,
    endpoint: Option<Option<&str>>,
    extra_endpoints: Option<&[String]>,
    disabled_tools: Option<&[String]>,
    jev_feedback: Option<bool>,
) -> Result<(), String> {
    let lock = laser_runtime::settings_store::lock(settings_file);
    let mut root = lock.read_checked()?;
    parse_voice_section_checked(&root)?;
    apply_voice_to_root(
        &mut root,
        voice,
        endpoint,
        extra_endpoints,
        disabled_tools,
        jev_feedback,
    )?;
    lock.write(&root)
}

/// Strict MCP read: a damaged settings file must not silently become an empty server list.
pub fn read_mcp_servers(file: &Path) -> Result<Vec<moss_mcp_client::ServerConfig>, String> {
    let root = strict_root(file)?;
    let value = root
        .get("voice")
        .and_then(|v| v.get("mcp_servers"))
        .cloned()
        .unwrap_or_else(|| serde_json::json!([]));
    let servers = serde_json::from_value::<Vec<moss_mcp_client::ServerConfig>>(value)
        .map_err(|_| "第三方 MCP 配置格式不正确")?;
    moss_mcp_client::validate_servers(&servers).map_err(|error| error.to_string())?;
    Ok(servers)
}

pub(super) fn strict_root(
    file: &Path,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    laser_runtime::settings_store::read_checked(file)
}

/// Dedicated desktop write; preserves all other voice and root settings.
pub fn save_mcp_servers(
    file: &Path,
    servers: &[moss_mcp_client::ServerConfig],
) -> Result<(), String> {
    moss_mcp_client::validate_servers(servers).map_err(|error| error.to_string())?;
    let lock = laser_runtime::settings_store::lock(file);
    let mut root = lock.read_checked()?;
    let voice = root
        .entry("voice")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or("语音设置格式不正确")?;
    voice.insert(
        "mcp_servers".into(),
        serde_json::to_value(servers).map_err(|_| "第三方 MCP 配置格式不正确")?,
    );
    lock.write(&root)
}
