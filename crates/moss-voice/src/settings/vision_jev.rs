use super::*;

/// NV13: 本机 Claude Code / Codex 的工作目录与可执行文件（2026-10-15 起用户开启后可用）。
/// 只在严格模式下运行，权限模式只由桌面主窗口设置。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuiltinAgents {
    pub permission_mode: laser_runtime::agent_store::AgentPermissionMode,
    pub enabled: bool,
    pub workspace: String,
    pub codex_executable: String,
    pub claude_executable: String,
}

/// 视觉理解的一条已保存云端供应商配置（密钥独立存于 `app_secrets`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisionCloudProfile {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub url: String,
    pub model: String,
}

/// 视觉理解看图来源模式（n229 P1）：
/// - `Auto`（新配置打开隐私总开关后的默认）：优先已配置/已安装的专用视觉模型（本地 → 云端），均未配时自动继承 OpenAI 兼容对话大模型；
/// - `Dedicated`：明确指定专用视觉模型（本地或云端），绝不静默回退其他来源；
/// - `DialogLlm`：明确指定使用当前对话大模型看图。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisionSource {
    #[default]
    Auto,
    Dedicated,
    DialogLlm,
}

/// 语音多源看图的具体摄像头来源（n235）：小智自带、局域网 MJPEG、仅外置 USB 摄像头（严禁电脑内置摄像头）。
/// 注：`moss-voice-server` 正式依赖不引入 `moss-voice`（`moss-voice` 仅在 dev-dependencies，与 `PersonaConfig` 相同），
/// 故两端分别保持独立枚举，由 Phase 2 宿主做配置投影。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceCameraSource {
    Xiaozhi,
    Lan,
    Usb,
}

impl VoiceCameraSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Xiaozhi => "xiaozhi",
            Self::Lan => "lan",
            Self::Usb => "usb",
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Xiaozhi => "小智自带摄像头",
            Self::Lan => "局域网摄像头",
            Self::Usb => "外置 USB 摄像头",
        }
    }
}

/// 语音多源看图的默认选源策略（n235）：默认 `Ask`（单可用源直拍，多源口头询问）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceCameraDefault {
    #[default]
    Ask,
    Xiaozhi,
    Lan,
    Usb,
}

impl VoiceCameraDefault {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Xiaozhi => "xiaozhi",
            Self::Lan => "lan",
            Self::Usb => "usb",
        }
    }

    pub fn as_source(self) -> Option<VoiceCameraSource> {
        match self {
            Self::Ask => None,
            Self::Xiaozhi => Some(VoiceCameraSource::Xiaozhi),
            Self::Lan => Some(VoiceCameraSource::Lan),
            Self::Usb => Some(VoiceCameraSource::Usb),
        }
    }
}

/// n235 语音多源看图配置（挂载于 `BuiltinVision::voice_cameras`，全部 `#[serde(default)]` 兼容旧配置）。
/// - `lan_enabled` 与 `usb_enabled` 默认均为 `false`（关闭时保持零回归现状）；
/// - `usb_device_id` 仅允许用户显式选定的外置 USB 摄像头，严禁调用电脑内置或虚拟摄像头；
/// - `auto_fallback_unavailable` 默认 `false`（默认源不可用时一律口头反问用户，绝不擅自换源）；
/// - `allowed_devices` 为空表示允许所有已允许的小智设备，非空表示白名单设备 ID 列表。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuiltinVoiceCameras {
    /// 允许语音按需抓拍局域网 MJPEG 摄像头（默认关闭）。
    #[serde(default)]
    pub lan_enabled: bool,
    /// 允许语音按需抓拍已选定的外置 USB 摄像头（默认关闭；绝不调用电脑内置摄像头）。
    #[serde(default)]
    pub usb_enabled: bool,
    /// 用户在桌面端显式选定的外置 USB 摄像头设备标识（留空表示未选定）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub usb_device_id: String,
    /// 用户选定的外置 USB 摄像头展示名（仅作提示用，不含敏感硬件序列）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub usb_device_name: String,
    /// 多源默认选源模式（默认 `Ask`：单源直拍，多源口头询问）。
    #[serde(default)]
    pub default_source: VoiceCameraDefault,
    /// 高级开关：默认源明确不可用时，是否允许在选源阶段按 `priority_order` 自动改选首个可用源（默认 `false`）。
    #[serde(default)]
    pub auto_fallback_unavailable: bool,
    /// 仅在 `auto_fallback_unavailable == true` 时生效的选源优先级顺序。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub priority_order: Vec<VoiceCameraSource>,
    /// 允许调用主机摄像头（局域网 / 外置 USB）的小智设备 ID 白名单；空表示所有已允许的小智设备。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_devices: Vec<String>,
}

impl BuiltinVoiceCameras {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn any_host_camera_enabled(&self) -> bool {
        self.lan_enabled || self.usb_enabled
    }

    /// 校验指定小智 `device_id` 是否在主机摄像头调用白名单内（空白名单表示放行全部已允许设备）。
    pub fn allows_device(&self, device_id: &str) -> bool {
        let mut has_non_empty = false;
        let target = device_id.trim();
        for entry in &self.allowed_devices {
            let trimmed = entry.trim();
            if trimmed.is_empty() {
                continue;
            }
            has_non_empty = true;
            if trimmed == target {
                return true;
            }
        }
        !has_non_empty
    }

    /// 返回去重后的优先级列表（保留原序）。
    pub fn effective_priority_order(&self) -> Vec<VoiceCameraSource> {
        let mut out = Vec::with_capacity(self.priority_order.len());
        for &source in &self.priority_order {
            if !out.contains(&source) {
                out.push(source);
            }
        }
        out
    }
}

/// NV12 independent opt-in vision configuration. Credentials live in SQLite app_secrets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuiltinVision {
    /// 旧版的视觉总开关（n252 起看图一直可用）：只在读旧设置时用一次，不再写回，见 [`Self::sync_profiles`]。
    #[serde(default, rename = "enabled", skip_serializing)]
    pub legacy_enabled: Option<bool>,
    /// 看图来源模式；缺失（旧配置或全新默认）由 [`Self::resolved_source`] 兼容推导。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<VisionSource>,
    pub url: String,
    pub model: String,
    /// 2026-10-16 用户要求：把照片交给“当前对话大模型”（多模态）看，而不是独立视觉模型。
    /// 默认关闭；开启后 `url` / `model` 与 `voice.vision.main` 密钥都不再使用，
    /// 改用 `builtin_models.llm` 的地址、模型名与 `voice.llm.main` 密钥。
    #[serde(default)]
    pub use_dialog_llm: bool,
    /// 2026-10-16：把视觉请求的这张照片留进该设备的对话上下文（多模态用户消息），
    /// 让后续追问可以直接引用。默认关闭；只在内存、随历史截断丢弃、不落盘。
    /// 要求当前对话模型本身支持看图，否则每轮请求都会失败。
    #[serde(default)]
    pub keep_in_history: bool,
    /// 本地视觉模型编号（`local_models::CATALOG` 中 `kind = vision`，如 `qwen3_vl_2b`；2026-11-08 n74）。
    /// 非空且未选“对话大模型看图”时照片只交给本机推理，不出电脑、不用密钥；空为云端视觉模型。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub local_model: String,
    /// n189 已保存的多套云端视觉供应商配置；顶层 `url` / `model` 始终镜像 `active_profile`。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<VisionCloudProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile: Option<String>,
    /// n235 语音多源看图配置（局域网 MJPEG / 仅外置 USB 摄像头；默认全关）。
    #[serde(default, skip_serializing_if = "BuiltinVoiceCameras::is_default")]
    pub voice_cameras: BuiltinVoiceCameras,
}

impl BuiltinVision {
    /// 统一的来源解析：显式 `source` 优先；旧配置缺省时按既有字段兼容迁移，全新未配默认为 `Auto`。
    pub fn resolved_source(&self) -> VisionSource {
        if let Some(source) = self.source {
            return source;
        }
        if self.use_dialog_llm {
            VisionSource::DialogLlm
        } else if !self.local_model.trim().is_empty()
            || !self.url.trim().is_empty()
            || !self.model.trim().is_empty()
            || !self.profiles.is_empty()
        {
            VisionSource::Dedicated
        } else {
            VisionSource::Auto
        }
    }

    pub fn sync_profiles(&mut self) {
        // 旧版关着视觉时，之前允许过的主机摄像头并没有在用；取消总开关不能让它们自己恢复，要用户重新打开
        if self.legacy_enabled.take() == Some(false) {
            self.voice_cameras.lan_enabled = false;
            self.voice_cameras.usb_enabled = false;
        }
        if let Some(source) = self.source {
            self.use_dialog_llm = source == VisionSource::DialogLlm;
        }
        if self.profiles.is_empty() {
            if !self.url.trim().is_empty() || !self.model.trim().is_empty() {
                self.profiles.push(VisionCloudProfile {
                    id: DEFAULT_PROFILE_ID.to_owned(),
                    name: String::new(),
                    url: self.url.clone(),
                    model: self.model.clone(),
                });
                self.active_profile = Some(DEFAULT_PROFILE_ID.to_owned());
            } else {
                self.active_profile = None;
            }
            return;
        }
        let mut seen = std::collections::HashSet::new();
        self.profiles
            .retain(|p| validate_profile_id(&p.id).is_ok() && seen.insert(p.id.clone()));
        self.profiles.truncate(MAX_CLOUD_PROFILES);
        let chosen = self
            .active_profile
            .as_deref()
            .and_then(|aid| self.profiles.iter().find(|p| p.id == aid))
            .or_else(|| self.profiles.first())
            .cloned();
        match chosen {
            Some(active) => {
                self.active_profile = Some(active.id);
                self.url = active.url;
                self.model = active.model;
            }
            None => {
                self.active_profile = None;
                self.url.clear();
                self.model.clear();
            }
        }
    }
}

pub(super) fn default_jev_decisions_url() -> String {
    crate::models::DEFAULT_JEV_DECISIONS_URL.to_owned()
}

/// Jev 决策服务的一条已保存云端供应商配置（密钥独立存于 `app_secrets`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JevCloudProfile {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default = "default_jev_decisions_url")]
    pub url: String,
    pub model: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuiltinJevCloud {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<JevCloudProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile: Option<String>,
}

impl BuiltinJevCloud {
    pub fn is_empty(&self) -> bool {
        self.profiles.is_empty() && self.active_profile.is_none()
    }

    pub fn active(&self) -> Option<&JevCloudProfile> {
        self.active_profile
            .as_deref()
            .and_then(|aid| self.profiles.iter().find(|p| p.id == aid))
            .or_else(|| self.profiles.first())
    }

    pub fn sync_profiles(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.profiles
            .retain(|p| validate_profile_id(&p.id).is_ok() && seen.insert(p.id.clone()));
        self.profiles.truncate(MAX_CLOUD_PROFILES);
        let chosen_id = self
            .active_profile
            .as_deref()
            .and_then(|aid| self.profiles.iter().find(|p| p.id == aid))
            .or_else(|| self.profiles.first())
            .map(|p| p.id.clone());
        self.active_profile = chosen_id;
    }
}

/// NV19: long-term context. Retrieval and extraction are separately opt-in and off for every
/// existing and new installation. The current project is chosen in the private window; its
/// generation changes on every switch so in-flight work for the old project is discarded.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuiltinContext {
    pub retrieval: bool,
    pub extraction: bool,
    pub project_id: String,
    pub project_name: String,
    pub project_generation: u64,
}

/// NV14: local music stays disabled for all existing installations.
/// The directory is an explicitly selected local path; never probe user home.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuiltinMusic {
    pub enabled: bool,
    pub directory: String,
}

#[cfg(test)]
mod voice_cameras_tests {
    use super::*;

    #[test]
    fn old_builtin_vision_json_deserializes_with_default_voice_cameras_and_omits_when_default() {
        let legacy: BuiltinVision = serde_json::from_str(
            r#"{"enabled":true,"url":"https://example.test/v1","model":"vl"}"#,
        )
        .unwrap();
        assert_eq!(legacy.voice_cameras, BuiltinVoiceCameras::default());
        assert!(!legacy.voice_cameras.lan_enabled);
        assert!(!legacy.voice_cameras.usb_enabled);
        assert_eq!(legacy.voice_cameras.default_source, VoiceCameraDefault::Ask);
        assert!(!legacy.voice_cameras.auto_fallback_unavailable);
        assert!(legacy.voice_cameras.priority_order.is_empty());
        assert!(legacy.voice_cameras.allowed_devices.is_empty());

        let serialized = serde_json::to_value(&legacy).unwrap();
        assert!(
            serialized.get("voice_cameras").is_none(),
            "默认 voice_cameras 应省略序列化以兼容既有 settings.json：{serialized}"
        );
    }

    #[test]
    fn builtin_voice_cameras_roundtrip_and_helpers() {
        let mut cfg = BuiltinVoiceCameras {
            lan_enabled: true,
            usb_enabled: true,
            usb_device_id: "usb-ext-1".into(),
            usb_device_name: "外置 USB 摄像头 A".into(),
            default_source: VoiceCameraDefault::Usb,
            auto_fallback_unavailable: false,
            priority_order: vec![
                VoiceCameraSource::Usb,
                VoiceCameraSource::Lan,
                VoiceCameraSource::Usb,
            ],
            allowed_devices: vec!["dev-1".into(), "  ".into()],
        };
        assert!(cfg.any_host_camera_enabled());
        assert!(cfg.allows_device("dev-1"));
        assert!(!cfg.allows_device("dev-2"));
        assert_eq!(
            cfg.effective_priority_order(),
            vec![VoiceCameraSource::Usb, VoiceCameraSource::Lan]
        );
        assert_eq!(cfg.default_source.as_source(), Some(VoiceCameraSource::Usb));

        let json_val = serde_json::to_value(&cfg).unwrap();
        assert_eq!(json_val["default_source"], "usb");
        assert_eq!(json_val["priority_order"][0], "usb");
        let parsed: BuiltinVoiceCameras = serde_json::from_value(json_val).unwrap();
        assert_eq!(parsed, cfg);

        cfg.allowed_devices.clear();
        assert!(cfg.allows_device("any-device"));
    }
}
