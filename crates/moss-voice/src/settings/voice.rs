use super::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceSettings {
    /// Third-party MCP: credentials are references only; writes use save_mcp_servers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<moss_mcp_client::ServerConfig>,
    #[serde(default)]
    pub mode: VoiceMode,
    /// 内置语音服务的设备连接（WebSocket）端口，默认 8000（内置语音技术书 V3）
    #[serde(default = "default_builtin_ws_port")]
    pub builtin_ws_port: u16,
    /// 内置语音服务的 OTA 端口，默认 8003
    #[serde(default = "default_builtin_http_port")]
    pub builtin_http_port: u16,
    /// n71 常连模式（MQTT 控制 + 加密 UDP 语音，小智开机即在线）：默认关，实验功能（2026-11-08 用户决定）
    #[serde(default)]
    pub builtin_mqtt_enabled: bool,
    /// n71 常连模式 MQTT 端口，默认 1883（不能用 8883：固件会改走 TLS）
    #[serde(default = "default_builtin_mqtt_port")]
    pub builtin_mqtt_port: u16,
    /// n71 常连模式语音 UDP 端口，默认 8888
    #[serde(default = "default_builtin_udp_port")]
    pub builtin_udp_port: u16,
    /// 内置语音服务的模型（不含密钥）
    #[serde(default, skip_serializing_if = "BuiltinModels::is_empty")]
    pub builtin_models: BuiltinModels,
    /// NV13 本机 Agent（默认关闭；开启与每次运行都要用户在电脑上确认）。
    #[serde(default)]
    pub builtin_agents: BuiltinAgents,
    /// NV15 inert Home Assistant settings, disabled until real authorization.
    #[serde(default)]
    pub builtin_home: BuiltinHomeAssistant,
    /// NV14: opt-in local music, no directory scanning while disabled.
    #[serde(default)]
    pub builtin_music: BuiltinMusic,
    /// NV12: vision is disabled for all existing and new installations.
    #[serde(default)]
    pub builtin_vision: BuiltinVision,
    /// n189 Jev 云端多供应商配置池（密钥独立存 `app_secrets`）
    #[serde(default, skip_serializing_if = "BuiltinJevCloud::is_empty")]
    pub builtin_jev: BuiltinJevCloud,
    /// NV11 plugins: independently disabled for all existing installations.
    #[serde(default)]
    pub builtin_plugins: BuiltinPlugins,
    /// NV10: opt-in memory summaries, disabled for existing installations.
    #[serde(default)]
    pub builtin_memory_enabled: bool,
    /// Private opt-in only; calibration is a separate fail-closed prerequisite.
    #[serde(default)]
    pub builtin_person_memory_enabled: bool,
    /// NV19: long-term context switches and current project, all off by default.
    #[serde(default)]
    pub builtin_context: BuiltinContext,
    /// 内置语音服务的本地模型开关（NV6）
    #[serde(default, skip_serializing_if = "BuiltinLocal::is_default")]
    pub builtin_local: BuiltinLocal,
    /// n80 Colab T4 专属联动（默认关闭；开启后只临时接管大模型、摄像头看图与克隆合成，关闭恢复原配置）
    #[serde(default, skip_serializing_if = "BuiltinColab::is_default")]
    pub builtin_colab: BuiltinColab,
    /// 每台小智设备的音量/亮度/屏幕主题偏好（重连时自动同步恢复）
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub builtin_device_prefs: std::collections::BTreeMap<String, DeviceHardwarePrefs>,
}

impl VoiceSettings {
    /// 全新的语音设置：其余同默认值，本地模型用新安装默认组合（[`BuiltinLocal::new_install`]，n111）。
    pub fn new_install() -> Self {
        Self {
            builtin_local: BuiltinLocal::new_install(),
            ..Self::default()
        }
    }
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            mode: VoiceMode::Official,
            mcp_servers: Vec::new(),
            builtin_ws_port: default_builtin_ws_port(),
            builtin_http_port: default_builtin_http_port(),
            builtin_mqtt_enabled: false,
            builtin_mqtt_port: default_builtin_mqtt_port(),
            builtin_udp_port: default_builtin_udp_port(),
            builtin_models: BuiltinModels::default(),
            builtin_plugins: BuiltinPlugins::default(),
            builtin_agents: BuiltinAgents::default(),
            builtin_home: BuiltinHomeAssistant::default(),
            builtin_music: BuiltinMusic::default(),
            builtin_vision: BuiltinVision::default(),
            builtin_jev: BuiltinJevCloud::default(),
            builtin_memory_enabled: false,
            builtin_person_memory_enabled: false,
            builtin_context: BuiltinContext::default(),
            builtin_local: BuiltinLocal::default(),
            builtin_colab: BuiltinColab::default(),
            builtin_device_prefs: std::collections::BTreeMap::new(),
        }
    }
}

impl VoiceSettings {
    /// 某个分区实际是否可用：本地开关打开且模型已安装，或云端已配置（大模型只有云端）。
    pub fn builtin_section_ready(&self, section: Section, models_root: &Path) -> bool {
        self.builtin_section_ready_with_colab(section, models_root, false)
    }

    /// 同 [`Self::builtin_section_ready`]，另计入已开启且配好密钥的 Colab T4 联动（接管大模型与合成）。
    pub fn builtin_section_ready_with_colab(
        &self,
        section: Section,
        models_root: &Path,
        colab_key_set: bool,
    ) -> bool {
        let colab_on = self.builtin_colab.active(colab_key_set);
        let local = |kind| {
            self.builtin_local.selected(kind).is_some_and(|spec| {
                crate::local_models::installed(models_root, spec)
                    && !crate::local_models::runtime_missing(models_root, spec)
            })
        };
        match section {
            Section::Llm => colab_on || self.builtin_models.llm.is_some(),
            Section::Asr => local(ModelKind::Asr) || self.builtin_models.asr.is_some(),
            Section::Tts => {
                colab_on
                    || if self.builtin_local.managed_clone_active() {
                        self.builtin_local.managed_clone_prepared(models_root)
                    } else {
                        local(ModelKind::Tts) || self.builtin_models.tts.is_some()
                    }
            }
        }
    }

    /// 三个分区都可用时内置服务以对话模式运行。
    pub fn builtin_chat_ready(&self, models_root: &Path) -> bool {
        self.builtin_chat_ready_with_colab(models_root, false)
    }

    /// 同 [`Self::builtin_chat_ready`]，另计入已开启且配好密钥的 Colab T4 联动。
    pub fn builtin_chat_ready_with_colab(&self, models_root: &Path, colab_key_set: bool) -> bool {
        Section::ALL.into_iter().all(|section| {
            self.builtin_section_ready_with_colab(section, models_root, colab_key_set)
        })
    }

    /// 按 [`crate::local_models::ModelManager`]（含覆盖目录与历史回退目录）判断分区是否可用。
    pub fn builtin_section_ready_in(
        &self,
        section: Section,
        models: &crate::local_models::ModelManager,
        colab_key_set: bool,
    ) -> bool {
        let colab_on = self.builtin_colab.active(colab_key_set);
        let local = |kind| {
            self.builtin_local.selected(kind).is_some_and(|spec| {
                models.path_if_installed(spec.id).is_some()
                    && !crate::local_models::runtime_missing(models.root_for(spec.id), spec)
            })
        };
        match section {
            Section::Llm => colab_on || self.builtin_models.llm.is_some(),
            Section::Asr => local(ModelKind::Asr) || self.builtin_models.asr.is_some(),
            Section::Tts => {
                colab_on
                    || if self.builtin_local.managed_clone_active() {
                        self.builtin_local.managed_clone_prepared(models.root())
                    } else {
                        local(ModelKind::Tts) || self.builtin_models.tts.is_some()
                    }
            }
        }
    }

    /// 按 [`crate::local_models::ModelManager`]（含覆盖目录与历史回退目录）判断对话三分区是否齐全。
    pub fn builtin_chat_ready_in(
        &self,
        models: &crate::local_models::ModelManager,
        colab_key_set: bool,
    ) -> bool {
        Section::ALL
            .into_iter()
            .all(|section| self.builtin_section_ready_in(section, models, colab_key_set))
    }
}
