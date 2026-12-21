use super::*;

/// 单台小智设备的硬件偏好记忆（用于弥补固件音量/亮度设 0 重启回退为 10 等断电复位行为）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceHardwarePrefs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub talk_mode: Option<String>,
    /// n70 推送资源包时一并刷入的 MOSS 全屏画风包标记（`moss-screen-1:moss_hud`）；推送不带画风的包时清掉。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_pack: Option<String>,
    /// 2026-11-09 已推送、等设备整包下载完的资源包：画风标记，或 `none`（这次不带画风）；
    /// 下载完才转进 `screen_pack`，没下载就不冒充“已刷”。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_pack_pending: Option<String>,
    /// 上面这次推送的 Unix 秒（下载地址 30 分钟有效，过期界面提示重新推送）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_pack_pending_at: Option<u64>,
    /// 最近一次推送给这台的唤醒词：`custom`（自定义）或 `default`（你好小智），“一键刷入画风”沿用它
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_target: Option<String>,
    /// 最近一次“自动保持全屏画风”自动推送的 Unix 秒（每台一天最多自动推一次，失败也不反复重试）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_pack_auto_at: Option<u64>,
}

/// 推送时记下“等下载”的资源包；`marker` 为 `None` 表示这次不带全屏画风。
pub const SCREEN_PACK_NONE: &str = "none";

impl DeviceHardwarePrefs {
    /// 设备整包下载完：等下载的画风标记转为已装（不带画风的包会清掉已装标记）。返回是否有变化。
    pub fn confirm_assets_downloaded(&mut self) -> bool {
        let Some(pending) = self.screen_pack_pending.take() else {
            return false;
        };
        self.screen_pack_pending_at = None;
        self.screen_pack = (pending != SCREEN_PACK_NONE).then_some(pending);
        true
    }

    pub fn is_empty(&self) -> bool {
        self.volume.is_none()
            && self.brightness.is_none()
            && self.theme.is_none()
            && self.talk_mode.is_none()
            && self.screen_pack.is_none()
            && self.screen_pack_pending.is_none()
            && self.wake_target.is_none()
            && self.screen_pack_auto_at.is_none()
    }
}

pub fn validate_device_theme(raw: &str) -> Result<String, String> {
    match raw.trim() {
        "light" => Ok("light".into()),
        "dark" => Ok("dark".into()),
        _ => Err("屏幕主题只能是 light 或 dark".into()),
    }
}

pub fn validate_talk_mode(raw: &str) -> Result<String, String> {
    match raw.trim() {
        "click_to_talk" => Ok("click_to_talk".into()),
        "press_to_talk" => Ok("press_to_talk".into()),
        _ => Err("按键对话模式只能是 click_to_talk 或 press_to_talk".into()),
    }
}

/// 自然插话模式（n239，2026-12-21 用户决定）：
/// - `Auto`（默认）：跟随设备 `realtime` 拾音模式自动启用插话检测（非 `realtime` 模式不触发）；
/// - `Off`：强制关闭插话检测（供回声消除不佳的开发板手动关闭）。
///
/// 旧配置仅存 `barge_in: bool` 而缺 `barge_in_mode` 时，反序列化默认落到 `Auto`，
/// 从而将老配置里默认写入的 `barge_in: false` 自动迁为 `Auto`。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BargeInMode {
    #[default]
    Auto,
    Off,
}

impl BargeInMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Off => "off",
        }
    }

    pub fn is_auto(self) -> bool {
        matches!(self, Self::Auto)
    }

    pub fn from_bool(enabled: bool) -> Self {
        if enabled { Self::Auto } else { Self::Off }
    }
}

pub fn validate_barge_in_mode(raw: &str) -> Result<BargeInMode, String> {
    match raw.trim() {
        "auto" => Ok(BargeInMode::Auto),
        "off" => Ok(BargeInMode::Off),
        _ => Err("自然插话模式只能是 auto 或 off".into()),
    }
}

/// 保持兼容旧布尔字段 `barge_in` 与主字段 `barge_in_mode` 一致（`barge_in == (barge_in_mode == Auto)`）。
pub fn sync_barge_in(local: &mut BuiltinLocal) {
    local.barge_in = local.barge_in_mode.is_auto();
}

/// 内置语音服务的本地模型开关与选用的模型（NV6；可选模型见技术书 §13.7）。
/// 模型文件在运行目录 `models/`，由辅助程序 `moss-voice-local` 运行。
/// 旧设置没有 `*_model` 字段，按 NV6 的默认模型（Silero、SenseVoice 2024、Kokoro v1.0）读取，行为不变。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuiltinLocal {
    /// 自然插话模式（n239）：默认 `auto`（仅设备 `realtime` 拾音时启用），`off` 为手动关闭。
    #[serde(default)]
    pub barge_in_mode: BargeInMode,
    /// 自然插话兼容旧布尔字段（默认 `true`，读写同步保持 `barge_in == (barge_in_mode == Auto)`；
    /// 旧配置缺 `barge_in_mode` 时按 `barge_in_mode` 默认值 `Auto` 自动迁移）。
    #[serde(default = "default_on")]
    pub barge_in: bool,
    #[serde(default = "default_barge_in_ms")]
    pub barge_in_ms: u32,
    /// NV8a 体验设置（也应用于云端识别）；停止快路径不可关闭。
    #[serde(default = "default_on")]
    pub read_only_shortcuts: bool,
    #[serde(default = "default_on")]
    pub asr_beam_search: bool,
    #[serde(default)]
    pub custom_hotwords: Vec<String>,
    /// 激光行业同音错词 0ms 自动纠偏（默认开）
    #[serde(default = "default_on")]
    pub asr_homophone_fix: bool,
    /// 用户自定义同音纠错规则（形如 `错词=正词`）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_asr_corrections: Vec<String>,
    /// n164 合成读音纠正（形如 `原文=读法`）：只改交给语音合成的文字，屏幕字幕与对话记录保持原文
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_tts_readings: Vec<String>,
    /// 当前说话角色：内置编号（见 `BUILTIN_PERSONA_IDS`）或自建角色编号；底层安全铁律不可覆盖
    #[serde(default = "default_persona_style")]
    pub persona_style: String,
    /// 用户补充的工坊背景说明（最多 300 字；所有角色共用）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub persona_prompt: String,
    /// 用户自建的说话角色（n59，最多 6 个）；`persona_style` 可指向其中一个
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_personas: Vec<CustomPersona>,
    /// n75 给加工建议时附上把握高低和主要风险（所有角色可用，默认关；原“MOSS 风险评估”角色）
    #[serde(default)]
    pub persona_risk_notes: bool,
    /// 生成激光雕刻预览及加工发送期间自动将画面同步到在线小智彩屏（默认开）
    #[serde(default = "default_on")]
    pub screen_preview_sync: bool,
    /// 小智彩屏卡片视觉画风（`"moss_hud"` 硬核太空舱 / `"goggle_bot"` 可爱护目镜小机器人；默认 `"moss_hud"`）
    #[serde(default = "default_screen_card_style")]
    pub screen_card_style: String,
    /// 自动保持全屏画风（2026-11-09 用户决定，默认关）：开启时由用户确认一次，之后 MOSS 发现在线彩屏小智
    /// 没装画风包（或包版本过旧）就在它空闲时自动推送，不再逐次确认；每台一天最多自动推一次
    #[serde(default)]
    pub screen_pack_auto_keep: bool,
    /// 自动允许局域网新小智设备连接（2026-11-26 n133 用户决定，默认关）：
    /// 开启后仅对之后首次连入的新设备直接登记为 `allowed` 并下发 token；存量 `pending` 仍需逐台确认，已撤销设备仍拒绝。
    #[serde(default)]
    pub auto_allow_devices: bool,
    /// 本机 AI 文字直通联调开关（2026-11-27 VA，默认关）：仅允许经过来源校验的桌面主窗口开启；
    /// 开启后在本机生成 24 小时有效的随机令牌文件并仅在 127.0.0.1 开放受限调试入口，模拟轮次禁止任何物理动作。
    #[serde(default)]
    pub debug_text_inject_enabled: bool,
    #[serde(default = "default_on")]
    pub job_done_announce: bool,
    /// 旁人说话不接话（2026-11-15 n100 / n101，默认开）：自动 / 实时拾音时允许大模型判断“这句不是对小智说的”
    /// 而不回应（说话中被插话时让暂停的回答接着说）；关掉则每句都回应
    #[serde(default = "default_on")]
    pub ignore_bystanders: bool,
    /// n81 保存语音对话记录（说了什么、调了什么工具、回了什么，落盘到本机 `voice_chat_logs`；2026-11-12 用户决定默认开，2026-12-04 n213 起不按条数删，只按 `settings.json` 顶层 `history_retention_days` 的保留时长到期）
    #[serde(default = "default_on")]
    pub chat_log_enabled: bool,
    /// 快速回答（默认开，2026-11-08 n73）：对认识的服务商请求关闭大模型思考，语音每轮少等数秒；
    /// 复述确认、审批与急停由代码把关，不依赖模型推理
    #[serde(default = "default_on")]
    pub llm_fast_reply: bool,
    /// 等待提示旧布尔字段（兼容旧设置文件；`false` 等同 `wait_cue_style = "off"`，写回时与 `wait_cue_style` 保持一致）
    #[serde(default = "default_on")]
    pub wait_cue: bool,
    /// 等待提示方式（n178，默认 `"tone"` 轻提示音；可选 `"tone"` / `"voice"` 说一句“我想想” / `"off"` 不提示）
    #[serde(default = "default_wait_cue_style")]
    pub wait_cue_style: String,
    /// 内置语音 Jev 信息筛选与提速总开关（默认关闭；开启后识别文本发往 OpenRouter Decisions 接口）
    #[serde(default)]
    pub jev_filter_enabled: bool,
    /// 选用的 OpenRouter Jev 决策模型（默认 `typesafe/jev-1.14`，可切换 `typesafe/jev-1.13` 等）
    #[serde(default = "default_jev_model")]
    pub jev_model: String,
    #[serde(default = "default_on")]
    pub jev_unfinished_hold: bool,
    /// 开关 B：口语只读状态快答分流（默认开，随总开关生效）
    #[serde(default = "default_on")]
    pub jev_fast_route: bool,
    /// 开关 C：工具组按需剪枝（默认开，随总开关生效）
    #[serde(default = "default_on")]
    pub jev_tool_prune: bool,
    /// 开关 D：长期记忆检索候选撞词过滤（默认开，随总开关生效）
    #[serde(default = "default_on")]
    pub jev_memory_filter: bool,
    /// 语音识别用本地模型（代替云端识别）
    #[serde(default)]
    pub asr: bool,
    /// 语音合成用本地模型（代替云端合成）
    #[serde(default)]
    pub tts: bool,
    #[serde(default)]
    pub managed_indextts: bool,
    /// 受管 GPT-SoVITS（n214）：选中的模型版本；与 `managed_indextts` 互斥，旧设置缺省为未启用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_gpt_sovits: Option<crate::managed_gpt_sovits::GptSovitsVariant>,
    /// 自动拾音的判停用本地模型（否则用能量判停）
    #[serde(default)]
    pub vad: bool,
    /// 选用的判停模型（`local_models::CATALOG` 中的 id）
    #[serde(default = "default_vad_model")]
    pub vad_model: String,
    #[serde(default = "default_asr_model")]
    pub asr_model: String,
    #[serde(default = "default_tts_model")]
    pub tts_model: String,
    /// 命令词抗噪（n101，默认关）：随本地判停检测停止 / 退出命令词，识别把短命令听错时按命令执行
    #[serde(default)]
    pub kws: bool,
    #[serde(default = "default_kws_model")]
    pub kws_model: String,
    /// 合成音色编号（多音色模型；单音色模型忽略）
    #[serde(default = "default_speaker")]
    pub tts_speaker: i32,
    #[serde(default = "default_speed")]
    pub tts_speed: f32,
    /// 模型下载镜像（发布地址前缀）；为空用官方地址。下载后一律校验 SHA-256
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<String>,
}

impl Default for BuiltinLocal {
    fn default() -> Self {
        Self {
            barge_in_mode: BargeInMode::Auto,
            barge_in: true,
            barge_in_ms: default_barge_in_ms(),
            read_only_shortcuts: true,
            asr_beam_search: true,
            custom_hotwords: Vec::new(),
            asr_homophone_fix: true,
            custom_asr_corrections: Vec::new(),
            custom_tts_readings: Vec::new(),
            persona_style: default_persona_style(),
            persona_prompt: String::new(),
            custom_personas: Vec::new(),
            persona_risk_notes: false,
            screen_preview_sync: true,
            screen_card_style: default_screen_card_style(),
            screen_pack_auto_keep: false,
            auto_allow_devices: false,
            debug_text_inject_enabled: false,
            job_done_announce: true,
            ignore_bystanders: true,
            chat_log_enabled: true,
            llm_fast_reply: true,
            wait_cue: true,
            wait_cue_style: default_wait_cue_style(),
            jev_filter_enabled: false,
            jev_model: default_jev_model(),
            jev_unfinished_hold: true,
            jev_fast_route: true,
            jev_tool_prune: true,
            jev_memory_filter: true,
            asr: false,
            tts: false,
            managed_indextts: false,
            managed_gpt_sovits: None,
            vad: false,
            vad_model: default_vad_model(),
            asr_model: default_asr_model(),
            tts_model: default_tts_model(),
            kws: false,
            kws_model: default_kws_model(),
            tts_speaker: default_speaker(),
            tts_speed: default_speed(),
            mirror: None,
        }
    }
}

impl BuiltinLocal {
    /// 当前是否选了受管克隆引擎（IndexTTS 或 GPT-SoVITS）作为语音合成。
    pub fn managed_clone_active(&self) -> bool {
        self.managed_indextts || self.managed_gpt_sovits.is_some()
    }

    /// 选中的受管克隆引擎是否已准备好（未选中时为 `false`）。
    pub fn managed_clone_prepared(&self, models_root: &Path) -> bool {
        match self.managed_gpt_sovits {
            Some(variant) => crate::managed_gpt_sovits::is_prepared(models_root, variant),
            None => self.managed_indextts && crate::managed_clone::is_prepared(models_root),
        }
    }

    /// 选中的受管克隆引擎标识（`indextts` / `gpt_sovits` / `gpt_sovits_v5`），供状态展示。
    pub fn managed_clone_engine(&self) -> Option<&'static str> {
        match self.managed_gpt_sovits {
            Some(variant) => Some(variant.id()),
            None => self.managed_indextts.then_some("indextts"),
        }
    }

    /// 新安装（`settings.json` 里还没有 `voice` 分区）时本地模型的默认组合（2026-11-24 n111 用户决定）：
    /// 判停 Silero v6.2 + 识别 Qwen3-ASR + 合成 Qwen3-TTS 1.7B（音色 0 Vivian，2026-11-25 n128 用户决定，
    /// 此前为 Kokoro v1.0）+ 命令词抗噪，判停与识别即整链实测（n99 / n101）里
    /// “车间噪声大 / 要听得最准”那一套；降噪与语义判停实测无提升，不开。模型要下载后才生效，
    /// 没下载时判停退回能量判停、识别与合成用已配置的云端（`local_parts` 只加载已安装的模型）。
    ///
    /// 只用于全新的 `voice` 分区：[`Default`] 不变——`builtin_local` 等于默认值时不写进设置文件，
    /// 改它会让没动过本地模型设置的老用户升级后被悄悄换掉。
    pub fn new_install() -> Self {
        Self {
            vad: true,
            vad_model: "silero_vad_v6".into(),
            asr: true,
            asr_model: "qwen3_asr_0_6b".into(),
            tts: true,
            tts_model: crate::local_models::QWEN3_TTS_1_7B_ID.into(),
            tts_speaker: 0,
            kws: true,
            kws_model: default_kws_model(),
            ..Self::default()
        }
    }

    pub fn any(&self) -> bool {
        self.asr || self.tts || self.vad || self.kws
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// 某类别打开了本地开关时选用的模型（开关关闭或模型 id 无效时为空）。
    pub fn selected(&self, kind: ModelKind) -> Option<&'static ModelSpec> {
        let (enabled, id) = match kind {
            ModelKind::Vad => (self.vad, self.vad_model.as_str()),
            ModelKind::Asr => (self.asr, self.asr_model.as_str()),
            ModelKind::Tts => (self.tts, self.tts_model.as_str()),
            ModelKind::Kws => (self.kws, self.kws_model.as_str()),
            ModelKind::Jev => {
                let canonical = canonical_local_jev_model(&self.jev_model);
                (
                    self.jev_filter_enabled && canonical.is_some(),
                    canonical.unwrap_or(self.jev_model.as_str()),
                )
            }
            ModelKind::Speaker | ModelKind::Vision | ModelKind::Font => return None,
        };
        enabled
            .then(|| crate::local_models::spec_of(id, kind))
            .flatten()
    }
}

/// 内置语音模型密钥在 `app_secrets` 中的名称（内置语音技术书 §6：`voice.<类别>.<名称>`）。
pub fn builtin_secret_name(section: Section) -> &'static str {
    match section {
        Section::Llm => "voice.llm.main",
        Section::Asr => "voice.asr.main",
        Section::Tts => "voice.tts.main",
    }
}
