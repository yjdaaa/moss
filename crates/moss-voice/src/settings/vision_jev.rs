use super::*;

/// NV13: 本机 Claude Code / Codex 的工作目录与可执行文件（2026-10-15 起用户开启后可用）。
/// 每次运行都要桌面单独批准，且只在严格模式（`MOSS_FUSION_STRICT=1`）下运行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuiltinAgents {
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

/// NV12 independent opt-in vision configuration. Credentials live in SQLite app_secrets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuiltinVision {
    pub enabled: bool,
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
