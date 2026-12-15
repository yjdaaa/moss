use super::*;

/// 内置语音服务的一个模型提供方。地址已规范化：OpenAI 兼容时大模型为基础地址、识别 / 合成为完整地址；
/// 豆包流式（NV7）为 `wss://` 地址，`model` 为资源 ID。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuiltinProvider {
    /// 接口类型；旧版设置没有此字段，按 OpenAI 兼容读取
    #[serde(default, skip_serializing_if = "ProviderKind::is_openai")]
    pub kind: ProviderKind,
    pub url: String,
    pub model: String,
    /// 合成音色（只用于语音合成；自建克隆模式下存参考音频路径）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice: String,
    /// 自建声音克隆参考音频对应的原话台词（仅 `gpt_sovits` 使用，可留空）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt_text: String,
    /// 合成语速（只用于语音合成）
    #[serde(default = "default_speed")]
    pub speed: f32,
}

/// 每个云端环节最多保存的供应商配置条数。
pub const MAX_CLOUD_PROFILES: usize = 16;
/// 旧版单槽配置自动迁移生成的默认条目编号。
pub const DEFAULT_PROFILE_ID: &str = "default";

/// 校验并规范化供应商配置条目 ID（仅允许 `1..=48` 位 ASCII 字母、数字、`_`、`-`）。
pub fn validate_profile_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 48 {
        return Err("供应商配置编号长度须在 1 ~ 48 字节之间".into());
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("供应商配置编号只能包含字母、数字、下划线或连字符".into());
    }
    Ok(trimmed.to_owned())
}

/// 规范化用户手填的供应商显示备注名（可留空，留空时界面按厂商与模型自动显示；最多 40 个字符，禁控制字符）。
pub fn normalize_profile_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.chars().any(char::is_control) {
        return Err("供应商名称不能包含控制字符".into());
    }
    if trimmed.chars().count() > 40 {
        return Err("供应商名称最多 40 个字符".into());
    }
    Ok(trimmed.to_owned())
}

pub fn builtin_profile_secret_name(section: Section, profile_id: &str) -> String {
    format!("voice.{}.profile.{profile_id}", section.as_str())
}

pub fn tts_profile_key_origin_secret_name(profile_id: &str) -> String {
    format!("voice.tts.key_origin.{profile_id}")
}

pub fn vision_profile_secret_name(profile_id: &str) -> String {
    format!("voice.vision.profile.{profile_id}")
}

pub fn jev_profile_secret_name(profile_id: &str) -> String {
    format!("voice.jev.profile.{profile_id}")
}

/// 内置语音服务某个分区（`llm` / `asr` / `tts`）的一条已保存云端供应商配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudProviderProfile {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(flatten)]
    pub provider: BuiltinProvider,
}

/// 内置语音服务的三个模型（NV5 / n189 多供应商支持）。
/// 顶层 `llm` / `asr` / `tts` 始终镜像当前激活条目，供下游运行与测评链路直接读取。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BuiltinModels {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm: Option<BuiltinProvider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asr: Option<BuiltinProvider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tts: Option<BuiltinProvider>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub llm_profiles: Vec<CloudProviderProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_active: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asr_profiles: Vec<CloudProviderProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asr_active: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tts_profiles: Vec<CloudProviderProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tts_active: Option<String>,
}

impl BuiltinModels {
    pub fn is_empty(&self) -> bool {
        self.llm.is_none()
            && self.asr.is_none()
            && self.tts.is_none()
            && self.llm_profiles.is_empty()
            && self.asr_profiles.is_empty()
            && self.tts_profiles.is_empty()
    }

    pub fn get(&self, section: Section) -> Option<&BuiltinProvider> {
        match section {
            Section::Llm => self.llm.as_ref(),
            Section::Asr => self.asr.as_ref(),
            Section::Tts => self.tts.as_ref(),
        }
    }

    pub fn set(&mut self, section: Section, provider: Option<BuiltinProvider>) {
        match section {
            Section::Llm => self.llm = provider,
            Section::Asr => self.asr = provider,
            Section::Tts => self.tts = provider,
        }
    }

    pub fn profiles(&self, section: Section) -> &[CloudProviderProfile] {
        match section {
            Section::Llm => &self.llm_profiles,
            Section::Asr => &self.asr_profiles,
            Section::Tts => &self.tts_profiles,
        }
    }

    pub fn profiles_mut(&mut self, section: Section) -> &mut Vec<CloudProviderProfile> {
        match section {
            Section::Llm => &mut self.llm_profiles,
            Section::Asr => &mut self.asr_profiles,
            Section::Tts => &mut self.tts_profiles,
        }
    }

    pub fn active_id(&self, section: Section) -> Option<&str> {
        match section {
            Section::Llm => self.llm_active.as_deref(),
            Section::Asr => self.asr_active.as_deref(),
            Section::Tts => self.tts_active.as_deref(),
        }
    }

    pub fn set_active_id(&mut self, section: Section, id: Option<String>) {
        match section {
            Section::Llm => self.llm_active = id,
            Section::Asr => self.asr_active = id,
            Section::Tts => self.tts_active = id,
        }
    }

    /// 确保给定分区的 `profiles`、`active_id` 与顶层镜像 `llm/asr/tts` 保持一致（含旧单槽迁移）。
    pub fn sync_section(&mut self, section: Section) {
        if self.profiles(section).is_empty() {
            if let Some(legacy) = self.get(section).cloned() {
                self.profiles_mut(section).push(CloudProviderProfile {
                    id: DEFAULT_PROFILE_ID.to_owned(),
                    name: String::new(),
                    provider: legacy,
                });
                self.set_active_id(section, Some(DEFAULT_PROFILE_ID.to_owned()));
            } else {
                self.set_active_id(section, None);
            }
            return;
        }
        let mut seen = std::collections::HashSet::new();
        self.profiles_mut(section)
            .retain(|p| validate_profile_id(&p.id).is_ok() && seen.insert(p.id.clone()));
        self.profiles_mut(section).truncate(MAX_CLOUD_PROFILES);
        if self.profiles(section).is_empty() {
            self.set_active_id(section, None);
            self.set(section, None);
            return;
        }
        let chosen = self
            .active_id(section)
            .and_then(|aid| self.profiles(section).iter().find(|p| p.id == aid))
            .or_else(|| self.profiles(section).first())
            .cloned();
        match chosen {
            Some(active) => {
                self.set_active_id(section, Some(active.id));
                self.set(section, Some(active.provider));
            }
            None => {
                self.set_active_id(section, None);
                self.set(section, None);
            }
        }
    }

    pub fn sync_all(&mut self) {
        for section in Section::ALL {
            self.sync_section(section);
        }
    }

    pub fn complete(&self) -> bool {
        self.llm.is_some() && self.asr.is_some() && self.tts.is_some()
    }
}
