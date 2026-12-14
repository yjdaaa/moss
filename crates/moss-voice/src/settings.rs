//! 语音中心设置（技术书 §9.4.2 / §9.4.3，实施清单 P4-01）。
//!
//! 存放在运行目录 `settings.json` 的 `voice` 对象中，读-改-写时保留其他键；顶层 `mcp_endpoint`
//! 仍是 MOSS 小智桥连接的官方接入点（官方与内置链路共用）。模型密钥**不**保存在这里：
//! 内置语音服务（NV5）的密钥存 SQLite `app_secrets`（名称见 [`builtin_secret_name`]），这里只存地址与模型名。
//!
//! 2026-11-17 起删除自建服务端链路：旧的 `"mode": "self_hosted"` 按内置链路读取，
//! 启动时由 [`migrate_legacy_self_hosted`] 改写文件并恢复备份的官方接入点。

mod home_transfer;
pub use crate::colab::BuiltinColab;
pub use home_transfer::{export_home_template, parse_home_template};

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::local_models::{ModelKind, ModelSpec};
use crate::models::{ProviderKind, Section};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceMode {
    /// 官方小智（默认，保持现状）
    #[default]
    Official,
    /// MOSS 内置语音服务（内置语音技术书，NV5）：设备 OTA 指向 MOSS，内置服务随 MOSS 启动。
    ///
    /// 2026-11-17 删除的自建链路（`self_hosted`）按内置链路读取：那时设备 OTA 已指向本机，
    /// 内置服务监听同样的 8000 / 8003 端口。
    #[serde(alias = "self_hosted")]
    Builtin,
}

impl VoiceMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Official => "official",
            Self::Builtin => "builtin",
        }
    }
}

fn default_builtin_ws_port() -> u16 {
    8000
}

fn default_builtin_http_port() -> u16 {
    8003
}

fn default_builtin_mqtt_port() -> u16 {
    1883
}

fn default_builtin_udp_port() -> u16 {
    8888
}

fn default_speed() -> f32 {
    1.0
}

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

fn default_speaker() -> i32 {
    50
}

fn default_vad_model() -> String {
    "silero_vad".into()
}

fn default_asr_model() -> String {
    "sense_voice".into()
}

fn default_tts_model() -> String {
    "kokoro".into()
}
fn default_kws_model() -> String {
    "kws_zipformer_zh".into()
}
fn default_on() -> bool {
    true
}
fn default_barge_in_ms() -> u32 {
    400
}

pub fn validate_barge_in_ms(ms: u64) -> Result<u32, String> {
    if (300..=600).contains(&ms) {
        Ok(ms as u32)
    } else {
        Err("插话时长须为 300 ~ 600 毫秒的整数".into())
    }
}

pub const DEFAULT_JEV_MODEL: &str = "typesafe/jev-1.14";
pub const LOCAL_LAYA_JEV_MODEL: &str = "laya_multilingual";
pub const LOCAL_ONEJEV_0_8B_MODEL: &str = "onejev_1_6_0_8b";
pub const LOCAL_ONEJEV_4B_MODEL: &str = "onejev_1_6_4b";
pub const LOCAL_ONEJEV_9B_MODEL: &str = "onejev_1_6_9b";
pub const LOCAL_JEV_MODEL_IDS: [&str; 4] = [
    LOCAL_ONEJEV_0_8B_MODEL,
    LOCAL_ONEJEV_4B_MODEL,
    LOCAL_ONEJEV_9B_MODEL,
    LOCAL_LAYA_JEV_MODEL,
];

pub fn default_jev_model() -> String {
    DEFAULT_JEV_MODEL.to_owned()
}

/// 将用户填写或旧配置中的本地 Jev 模型别名归一为内置模型 id；云端或未知模型返回 `None`。
pub fn canonical_local_jev_model(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("laya_multilingual")
        || trimmed.eq_ignore_ascii_case("laya/multilingual")
        || trimmed.eq_ignore_ascii_case("convaiinnovations/laya-multilingual")
        || trimmed.eq_ignore_ascii_case("local/laya-multilingual")
    {
        return Some(LOCAL_LAYA_JEV_MODEL);
    }
    if trimmed.eq_ignore_ascii_case("onejev_1_6_0_8b")
        || trimmed.eq_ignore_ascii_case("OmniJev/OneJev1.6-0.8B")
        || trimmed.eq_ignore_ascii_case("onejev1.6-0.8b")
        || trimmed.eq_ignore_ascii_case("onejev-1.6-0.8b")
        || trimmed.eq_ignore_ascii_case("local/onejev-1.6-0.8b")
    {
        return Some(LOCAL_ONEJEV_0_8B_MODEL);
    }
    if trimmed.eq_ignore_ascii_case("onejev_1_6_4b")
        || trimmed.eq_ignore_ascii_case("OmniJev/OneJev1.6-4B")
        || trimmed.eq_ignore_ascii_case("onejev1.6-4b")
        || trimmed.eq_ignore_ascii_case("onejev-1.6-4b")
        || trimmed.eq_ignore_ascii_case("local/onejev-1.6-4b")
    {
        return Some(LOCAL_ONEJEV_4B_MODEL);
    }
    if trimmed.eq_ignore_ascii_case("onejev_1_6_9b")
        || trimmed.eq_ignore_ascii_case("OmniJev/OneJev1.6-9B")
        || trimmed.eq_ignore_ascii_case("onejev1.6-9b")
        || trimmed.eq_ignore_ascii_case("onejev-1.6-9b")
        || trimmed.eq_ignore_ascii_case("local/onejev-1.6-9b")
    {
        return Some(LOCAL_ONEJEV_9B_MODEL);
    }
    None
}

pub fn is_local_laya_model(raw: &str) -> bool {
    canonical_local_jev_model(raw) == Some(LOCAL_LAYA_JEV_MODEL)
}

pub fn is_local_onejev_model(raw: &str) -> bool {
    matches!(
        canonical_local_jev_model(raw),
        Some(LOCAL_ONEJEV_0_8B_MODEL | LOCAL_ONEJEV_4B_MODEL | LOCAL_ONEJEV_9B_MODEL)
    )
}

pub fn is_local_jev_model(raw: &str) -> bool {
    canonical_local_jev_model(raw).is_some()
}

/// 发往本地 `127.0.0.1:18090/v1/systemone` 的上游模型字段名：Laya 需 `"multilingual"`，OneJev 兼容别名 `"jev-latest"`。
pub fn local_jev_upstream_model_name(raw: &str) -> &'static str {
    if is_local_laya_model(raw) {
        "multilingual"
    } else {
        "jev-latest"
    }
}

/// 校验 Jev 决策模型名：允许 OpenRouter Decisions 的 `typesafe/jev-*` 系列，或本地 `OneJev 1.6 (0.8B/4B/9B)` 与 `laya_multilingual`。
pub fn validate_jev_model(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if let Some(canonical) = canonical_local_jev_model(trimmed) {
        return Ok(canonical.to_owned());
    }
    let Some(suffix) = trimmed.strip_prefix("typesafe/jev-") else {
        return Err("Jev 模型须以 typesafe/jev- 开头，或选用本地 OneJev 1.6（0.8B/4B/9B）/ laya_multilingual".into());
    };
    if suffix.is_empty()
        || trimmed.len() > 64
        || suffix.contains("..")
        || !suffix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(
            "Jev 模型名称格式不正确（如 typesafe/jev-1.14、onejev_1_6_0_8b 或 laya_multilingual）"
                .into(),
        );
    }
    Ok(trimmed.to_owned())
}
pub fn normalize_hotwords(words: &[String]) -> Result<Vec<String>, String> {
    if words.len() > 64 {
        return Err("自定义热词最多 64 条".into());
    }
    let mut normalized = Vec::new();
    for word in words {
        if word.chars().any(char::is_control) {
            return Err("热词不能包含控制字符".into());
        }
        let word = word.trim();
        if word.is_empty() {
            continue;
        }
        if word.chars().count() > 32 {
            return Err("每条热词最多 32 个字符".into());
        }
        if !normalized.iter().any(|v| v == word) {
            normalized.push(word.to_owned());
        }
    }
    if normalized.iter().map(String::len).sum::<usize>() > 4096 {
        return Err("热词总长度超过 4096 字节".into());
    }
    Ok(normalized)
}

/// 顺序保留自定义词、材料名称和行业词；运行时只取有界集合，不写入数据库。
pub fn effective_hotwords(custom: &[String], materials: &[String]) -> Vec<String> {
    let industry = [
        "激光",
        "雕刻",
        "切割",
        "功率",
        "速度",
        "椴木",
        "亚克力",
        "牛皮纸",
        "急停",
        "停止",
        "原点",
        "毫米",
    ];
    let mut words = Vec::new();
    for word in custom
        .iter()
        .chain(materials.iter())
        .map(String::as_str)
        .chain(industry)
    {
        if words.len() >= 64 {
            break;
        }
        if word.is_empty()
            || word.chars().count() > 32
            || word.chars().any(char::is_control)
            || words.iter().any(|v| v == word)
        {
            continue;
        }
        words.push(word.to_owned());
    }
    words
}

pub const DEFAULT_PERSONA_STYLE: &str = "workshop";

pub fn default_persona_style() -> String {
    DEFAULT_PERSONA_STYLE.to_owned()
}

/// 内置说话角色编号（n59；名称与提示词在 `moss_voice_server::persona::BUILTINS`，两边由桌面端测试核对一致）。
/// n75（2026-11-08 用户决定）：7 个减为 4 个，旧编号见 [`canonical_persona_style`]。
pub const BUILTIN_PERSONA_IDS: &[&str] =
    &["workshop", "beginner_guide", "moss_station", "moss_deadpan"];

/// n75 已合并的旧角色编号 → 现在的编号（与 `moss_voice_server::persona::canonical_persona` 一致）。
pub fn canonical_persona_style(id: &str) -> &str {
    match id.trim() {
        "moss_briefing" | "moss_risk" => "moss_station",
        "moss_night" => "workshop",
        other => other,
    }
}

/// n75 旧设置迁移：并掉的角色换成合并后的角色；原来用“风险评估”角色的，打开“附把握和风险”开关。
pub fn migrate_personas(local: &mut BuiltinLocal) {
    if local.persona_style.trim() == "moss_risk" {
        local.persona_risk_notes = true;
    }
    let canonical = canonical_persona_style(&local.persona_style).to_owned();
    local.persona_style = canonical;
}
/// 用户自建角色最多条数、角色名与人设的字数上限。
pub const MAX_CUSTOM_PERSONAS: usize = 6;
pub const MAX_PERSONA_NAME_CHARS: usize = 12;
pub const MAX_PERSONA_PROMPT_CHARS: usize = 300;

/// 用户自建的说话角色：只决定名字、语气与说话方式，不改变工具权限，也不覆盖安全铁律（n59）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomPersona {
    /// `custom_` 加 1～16 位小写字母或数字，前端生成，改名不变
    pub id: String,
    pub name: String,
    pub prompt: String,
}

/// 只接受内置角色编号（空串按默认处理）。
pub fn validate_persona_style(raw: &str) -> Result<String, String> {
    validate_active_persona(raw, &[])
}

/// 当前角色：内置编号，或本次自建角色列表里已有的编号。
pub fn validate_active_persona(raw: &str, custom: &[CustomPersona]) -> Result<String, String> {
    let id = canonical_persona_style(raw.trim());
    if id.is_empty() {
        return Ok(DEFAULT_PERSONA_STYLE.into());
    }
    if BUILTIN_PERSONA_IDS.contains(&id) || custom.iter().any(|role| role.id == id) {
        return Ok(id.to_owned());
    }
    Err("所选说话角色不存在".into())
}

fn valid_custom_persona_id(id: &str) -> bool {
    id.strip_prefix("custom_").is_some_and(|rest| {
        (1..=16).contains(&rest.len())
            && rest
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    })
}

fn persona_name_key(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// 校验并规整自建角色列表：名字不重复、不和内置角色重名，人设沿用补充说明的安全检查。
pub fn normalize_custom_personas(raw: &[CustomPersona]) -> Result<Vec<CustomPersona>, String> {
    if raw.len() > MAX_CUSTOM_PERSONAS {
        return Err(format!("自建角色最多 {MAX_CUSTOM_PERSONAS} 个"));
    }
    let mut out: Vec<CustomPersona> = Vec::with_capacity(raw.len());
    for role in raw {
        let id = role.id.trim();
        if !valid_custom_persona_id(id) {
            return Err("自建角色编号无效".into());
        }
        let name = role.name.trim();
        if name.is_empty() {
            return Err("自建角色需要名字".into());
        }
        if name.chars().count() > MAX_PERSONA_NAME_CHARS {
            return Err(format!("角色名最多 {MAX_PERSONA_NAME_CHARS} 个字"));
        }
        if name.chars().any(char::is_control) || contains_dangerous_gcode_or_grbl(name) {
            return Err("角色名不能包含控制字符或 G-code".into());
        }
        // Voice switching matches names on letters and digits only, ignoring case.
        let key = persona_name_key(name);
        if key.is_empty() {
            return Err("角色名需要包含文字或数字".into());
        }
        let prompt = normalize_persona_prompt(&role.prompt)
            .map_err(|e| e.replace("补充说明", "角色人设"))?;
        if prompt.is_empty() {
            return Err(format!("角色“{name}”需要写人设"));
        }
        if out.iter().any(|r| r.id == id) {
            return Err("自建角色编号重复".into());
        }
        if out.iter().any(|r| persona_name_key(&r.name) == key) {
            return Err(format!("角色名“{name}”和已有角色读起来一样"));
        }
        out.push(CustomPersona {
            id: id.to_owned(),
            name: name.to_owned(),
            prompt,
        });
    }
    Ok(out)
}

pub const DEFAULT_SCREEN_CARD_STYLE: &str = "moss_hud";

pub fn default_screen_card_style() -> String {
    DEFAULT_SCREEN_CARD_STYLE.to_owned()
}

pub const DEFAULT_WAIT_CUE_STYLE: &str = "tone";

pub fn default_wait_cue_style() -> String {
    DEFAULT_WAIT_CUE_STYLE.to_owned()
}

pub fn validate_wait_cue_style(raw: &str) -> Result<String, String> {
    match raw.trim() {
        "" | "tone" => Ok("tone".into()),
        "voice" => Ok("voice".into()),
        "off" => Ok("off".into()),
        _ => Err("等待提示方式只能是 tone、voice 或 off".into()),
    }
}

pub fn effective_wait_cue_style(local: &BuiltinLocal) -> &'static str {
    if !local.wait_cue {
        return "off";
    }
    match local.wait_cue_style.trim() {
        "voice" => "voice",
        "off" => "off",
        _ => "tone",
    }
}

/// n178 旧设置兼容迁移：旧配置 `wait_cue = false` 折算为 `wait_cue_style = "off"`，
/// 并保持 `wait_cue` 与 `wait_cue_style != "off"` 一致。
pub fn migrate_wait_cue(local: &mut BuiltinLocal) {
    let style = effective_wait_cue_style(local);
    local.wait_cue = style != "off";
    local.wait_cue_style = style.to_owned();
}

pub fn validate_screen_card_style(raw: &str) -> Result<String, String> {
    match raw.trim() {
        "" | "moss_hud" => Ok("moss_hud".into()),
        "goggle_bot" => Ok("goggle_bot".into()),
        _ => Err("屏幕卡片画风只能是 moss_hud 或 goggle_bot".into()),
    }
}
/// 运动 / 出光 G-code：整词（`G1`）或紧跟参数字母的紧凑写法（`G1X10`、`M3S1000`）都算。
const MOTION_GCODES: &[&str] = &[
    "G0", "G00", "G1", "G01", "G2", "G02", "G3", "G03", "G28", "M3", "M03", "M4", "M04", "M5",
    "M05",
];

fn contains_dangerous_gcode_or_grbl(text: &str) -> bool {
    let upper = text.to_ascii_uppercase();
    for token in upper.split(|c: char| !c.is_ascii_alphanumeric() && c != '$' && c != '=') {
        let motion = MOTION_GCODES.iter().any(|code| {
            token.strip_prefix(code).is_some_and(|rest| {
                rest.is_empty() || rest.starts_with(|c: char| c.is_ascii_alphabetic())
            })
        });
        if motion {
            return true;
        }
        if let Some(rest) = token.strip_prefix('$')
            && let Some((digits, _)) = rest.split_once('=')
            && !digits.is_empty()
            && digits.chars().all(|c| c.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

/// 校验用户补充的工坊背景提示（不能覆盖安全铁律，禁含控制字符与 G-code/GRBL 指令）。
pub fn normalize_persona_prompt(raw: &str) -> Result<String, String> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    if normalized.chars().any(|c| c.is_control() && c != '\n') {
        return Err("补充说明不能包含控制字符".into());
    }
    let trimmed = normalized.trim();
    if trimmed.chars().count() > 300 {
        return Err("补充说明最多 300 个字符".into());
    }
    if contains_dangerous_gcode_or_grbl(trimmed) {
        return Err("补充说明不能包含 G-code 或控制器 $n= 指令".into());
    }
    Ok(trimmed.to_owned())
}

/// 激光行业与本机设备高频 ASR 同音错词内置预设（0ms 本地替换，云端/本地识别均生效）。
pub const BUILTIN_ASR_CORRECTIONS: &[(&str, &str)] = &[
    ("段木", "椴木"),
    ("端木", "椴木"),
    ("断木", "椴木"),
    ("缎木", "椴木"),
    ("亚克立", "亚克力"),
    ("雅克力", "亚克力"),
    ("压克力", "亚克力"),
    ("一宿", "翼宿"),
    ("亦宿", "翼宿"),
    ("义宿", "翼宿"),
    ("异宿", "翼宿"),
    ("牛皮指", "牛皮纸"),
    ("胶合版", "胶合板"),
    ("走边筐", "走边框"),
    // 2026-11-15 整链实测里 SenseVoice / FireRed 的高频错字；“公寓”是正常词，只在后接“调到”时纠正；
    // 不收“工率”（会把“开工率”“加工率”改错）
    ("公率", "功率"),
    ("攻率", "功率"),
    ("公寓调到", "功率调到"),
    ("激光鸡", "激光机"),
];

const PROTECTED_STOP_WORDS: &[&str] = &[
    "停",
    "急停",
    "停止",
    "立刻停",
    "马上停",
    "快停",
    "取消",
    "停止加工",
    "暂停",
    "退出",
    "再见",
    "拜拜",
    "退下",
    "退一下",
    "关闭对话",
    "确认",
    "开始",
];

fn parse_correction_pair(raw: &str) -> Result<Option<(String, String)>, String> {
    if raw.chars().any(char::is_control) {
        return Err("同音纠错规则不能包含控制字符".into());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let split = trimmed
        .split_once('=')
        .or_else(|| trimmed.split_once("->"))
        .or_else(|| trimmed.split_once('→'))
        .or_else(|| trimmed.split_once('＝'));
    let Some((wrong_raw, right_raw)) = split else {
        return Err("每条同音纠错请按“错词=正词”填写（如 段木=椴木）".into());
    };
    let wrong = wrong_raw.trim();
    let right = right_raw.trim();
    if wrong.is_empty() || right.is_empty() {
        return Err("同音纠错的错词与正词都不能为空".into());
    }
    if wrong == right {
        return Err("同音纠错的错词与正词不能相同".into());
    }
    if wrong.contains('=') || right.contains('=') {
        return Err("单条同音纠错只能包含一个“=”分隔符".into());
    }
    if wrong.chars().count() > 24 || right.chars().count() > 24 {
        return Err("同音纠错单侧最多 24 个字符".into());
    }
    if PROTECTED_STOP_WORDS
        .iter()
        .any(|protected| wrong.eq_ignore_ascii_case(protected))
    {
        return Err(format!("安全保护词“{wrong}”不允许被同音纠错改写"));
    }
    if contains_dangerous_gcode_or_grbl(right) {
        return Err("同音纠错目标词不能包含 G-code 或控制器 $n= 指令".into());
    }
    Ok(Some((wrong.to_owned(), right.to_owned())))
}

pub fn normalize_asr_corrections(entries: &[String]) -> Result<Vec<String>, String> {
    if entries.len() > 64 {
        return Err("自定义同音纠错最多 64 条".into());
    }
    let mut pairs: Vec<(String, String)> = Vec::new();
    for entry in entries {
        let Some((wrong, right)) = parse_correction_pair(entry)? else {
            continue;
        };
        if let Some(existing) = pairs.iter_mut().find(|(w, _)| w == &wrong) {
            existing.1 = right;
        } else {
            pairs.push((wrong, right));
        }
    }
    let formatted: Vec<String> = pairs.into_iter().map(|(w, r)| format!("{w}={r}")).collect();
    if formatted.iter().map(String::len).sum::<usize>() > 4096 {
        return Err("同音纠错总长度超过 4096 字节".into());
    }
    Ok(formatted)
}

/// n164 解析一条合成读音纠正 `原文=读法`（也认 `->`、`→`、全角等号）；空行返回 `None`。
fn parse_reading_pair(raw: &str) -> Result<Option<(String, String)>, String> {
    if raw.chars().any(char::is_control) {
        return Err("读音纠正不能包含控制字符".into());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let split = trimmed
        .split_once('=')
        .or_else(|| trimmed.split_once("->"))
        .or_else(|| trimmed.split_once('→'))
        .or_else(|| trimmed.split_once('＝'));
    let Some((text_raw, reading_raw)) = split else {
        return Err("每条读音纠正请按“原文=读法”填写（如 G-code=G 代码）".into());
    };
    let (text, reading) = (text_raw.trim(), reading_raw.trim());
    if text.is_empty() || reading.is_empty() {
        return Err("读音纠正的原文与读法都不能为空".into());
    }
    if text == reading {
        return Err("读音纠正的原文与读法不能相同".into());
    }
    if text.contains('=') || reading.contains('=') {
        return Err("单条读音纠正只能包含一个“=”分隔符".into());
    }
    if text.chars().count() > 32 || reading.chars().count() > 32 {
        return Err("读音纠正单侧最多 32 个字符".into());
    }
    // 安全相关的话必须按原文念出来
    if text.contains("急停") || reading.contains("急停") || "急停".contains(text) {
        return Err("读音纠正不能改写“急停”".into());
    }
    Ok(Some((text.to_owned(), reading.to_owned())))
}

/// n164 校验并规范化合成读音纠正：最多 64 条、同一原文以后填的为准、总长不超过 4096 字节。
pub fn normalize_tts_readings(entries: &[String]) -> Result<Vec<String>, String> {
    if entries.len() > 64 {
        return Err("读音纠正最多 64 条".into());
    }
    let mut pairs: Vec<(String, String)> = Vec::new();
    for entry in entries {
        let Some((text, reading)) = parse_reading_pair(entry)? else {
            continue;
        };
        if let Some(existing) = pairs.iter_mut().find(|(t, _)| t == &text) {
            existing.1 = reading;
        } else {
            pairs.push((text, reading));
        }
    }
    let formatted: Vec<String> = pairs.into_iter().map(|(t, r)| format!("{t}={r}")).collect();
    if formatted.iter().map(String::len).sum::<usize>() > 4096 {
        return Err("读音纠正总长度超过 4096 字节".into());
    }
    Ok(formatted)
}

/// n164 运行时用的读音纠正表：按原文字数降序，长词先替换，免得短词截断长词。没有内置规则（没实测过的读法不猜）。
pub fn effective_tts_readings(custom: &[String]) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for item in custom {
        if let Ok(Some((t, r))) = parse_reading_pair(item)
            && !pairs.iter().any(|(et, _)| et == &t)
        {
            pairs.push((t, r));
        }
    }
    pairs.sort_by_key(|pair| std::cmp::Reverse(pair.0.chars().count()));
    pairs
}

/// 合并自定义纠错与内置激光行业同音词（自定义优先覆盖同错词），按错词字数降序排列避免短词截断长词。
pub fn effective_asr_corrections(
    include_builtin: bool,
    custom: &[String],
) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for item in custom {
        if let Ok(Some((w, r))) = parse_correction_pair(item)
            && !pairs.iter().any(|(ew, _)| ew == &w)
        {
            pairs.push((w, r));
        }
    }
    if include_builtin {
        for &(w, r) in BUILTIN_ASR_CORRECTIONS {
            if !pairs.iter().any(|(ew, _)| ew == w) {
                pairs.push((w.to_owned(), r.to_owned()));
            }
        }
    }
    pairs.sort_by_key(|pair| std::cmp::Reverse(pair.0.chars().count()));
    pairs
}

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

/// 内置语音服务的本地模型开关与选用的模型（NV6；可选模型见技术书 §13.7）。
/// 模型文件在运行目录 `models/`，由辅助程序 `moss-voice-local` 运行。
/// 旧设置没有 `*_model` 字段，按 NV6 的默认模型（Silero、SenseVoice 2024、Kokoro v1.0）读取，行为不变。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuiltinLocal {
    /// 仅设备 realtime + 设备端 AEC 可用；旧设置默认关闭。
    #[serde(default)]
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
            barge_in: false,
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

fn deserialize_present_bool<'de, D>(deserializer: D) -> Result<Option<bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    bool::deserialize(deserializer).map(Some)
}

fn default_lunar_offset() -> i32 {
    480
}

fn default_weather_auth() -> String {
    "api_key".into()
}

fn default_search_host() -> String {
    "https://api.tavily.com".into()
}

fn default_metaso_host() -> String {
    "https://metaso.cn".into()
}

#[derive(Deserialize)]
struct BuiltinPluginsWire {
    #[serde(default)]
    llm_web_search: bool,
    #[serde(default)]
    weather_enabled: bool,
    #[serde(default)]
    weather_host: String,
    #[serde(default)]
    weather_latitude: Option<f64>,
    #[serde(default)]
    weather_longitude: Option<f64>,
    #[serde(default = "default_weather_auth")]
    weather_auth: String,
    #[serde(default)]
    lunar_enabled: bool,
    #[serde(default, deserialize_with = "deserialize_present_bool")]
    lunar_timezone_custom: Option<bool>,
    #[serde(default = "default_lunar_offset")]
    lunar_utc_offset_minutes: i32,
    #[serde(default)]
    news_enabled: bool,
    #[serde(default)]
    news_sources: Vec<NewsSource>,
    #[serde(default)]
    search_enabled: bool,
    #[serde(default)]
    search_provider: SearchProvider,
    #[serde(default = "default_search_host")]
    search_host: String,
    #[serde(default = "default_metaso_host")]
    metaso_host: String,
    #[serde(default)]
    rag_enabled: bool,
    #[serde(default)]
    rag_host: String,
    #[serde(default)]
    rag_dataset_ids: Vec<String>,
}

impl From<BuiltinPluginsWire> for BuiltinPlugins {
    fn from(wire: BuiltinPluginsWire) -> Self {
        let lunar_timezone_custom = wire
            .lunar_timezone_custom
            .unwrap_or(wire.lunar_utc_offset_minutes != 480);
        Self {
            llm_web_search: wire.llm_web_search,
            weather_enabled: wire.weather_enabled,
            weather_host: wire.weather_host,
            weather_latitude: wire.weather_latitude,
            weather_longitude: wire.weather_longitude,
            weather_auth: wire.weather_auth,
            lunar_enabled: wire.lunar_enabled,
            lunar_timezone_custom,
            lunar_utc_offset_minutes: wire.lunar_utc_offset_minutes,
            news_enabled: wire.news_enabled,
            news_sources: wire.news_sources,
            search_enabled: wire.search_enabled,
            search_provider: wire.search_provider,
            search_host: wire.search_host,
            metaso_host: wire.metaso_host,
            rag_enabled: wire.rag_enabled,
            rag_host: wire.rag_host,
            rag_dataset_ids: wire.rag_dataset_ids,
        }
    }
}

/// NV11 opt-in information tools; API secrets live only in app_secrets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "BuiltinPluginsWire")]
pub struct BuiltinPlugins {
    pub llm_web_search: bool,
    pub weather_enabled: bool,
    pub weather_host: String,
    pub weather_latitude: Option<f64>,
    pub weather_longitude: Option<f64>,
    pub weather_auth: String,
    pub lunar_enabled: bool,
    pub lunar_timezone_custom: bool,
    pub lunar_utc_offset_minutes: i32,
    pub news_enabled: bool,
    pub news_sources: Vec<NewsSource>,
    pub search_enabled: bool,
    pub search_provider: SearchProvider,
    pub search_host: String,
    pub metaso_host: String,
    pub rag_enabled: bool,
    pub rag_host: String,
    pub rag_dataset_ids: Vec<String>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewsSourceKind {
    #[default]
    Rss,
    Newsnow,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchProvider {
    #[default]
    Tavily,
    Metaso,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewsSource {
    pub id: String,
    #[serde(default)]
    pub kind: NewsSourceKind,
    #[serde(default)]
    pub source_id: String,
    pub url: String,
}
impl Default for BuiltinPlugins {
    fn default() -> Self {
        Self {
            llm_web_search: false,
            weather_enabled: false,
            weather_host: String::new(),
            weather_latitude: None,
            weather_longitude: None,
            weather_auth: "api_key".into(),
            lunar_enabled: false,
            lunar_timezone_custom: false,
            lunar_utc_offset_minutes: 480,
            news_enabled: false,
            news_sources: vec![],
            search_enabled: false,
            search_host: "https://api.tavily.com".into(),
            search_provider: SearchProvider::Tavily,
            metaso_host: "https://metaso.cn".into(),
            rag_enabled: false,
            rag_host: String::new(),
            rag_dataset_ids: vec![],
        }
    }
}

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

fn default_jev_decisions_url() -> String {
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
    pub policy: HomeApprovalPreference,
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

fn read_root(settings_file: &Path) -> serde_json::Map<String, serde_json::Value> {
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
fn parse_voice_section_checked(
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
const LEGACY_SELF_HOSTED_KEYS: [&str; 7] = [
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

fn apply_voice_to_root(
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

fn save_all_inner(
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

fn strict_root(file: &Path) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    laser_runtime::settings_store::read_checked(file)
}

/// NV15: isolated, versioned offline Home Assistant settings. Nothing here
/// authenticates to HA, exposes a token, or grants any device control.
const HOME_REVISION_MAX: u64 = 9_007_199_254_740_991; // JS Number.MAX_SAFE_INTEGER

#[derive(Debug, PartialEq, Eq)]
pub enum HomeOfflineError {
    Invalid(&'static str),
    Conflict,
    Storage(String),
}

fn home_snapshot(
    root: &serde_json::Map<String, serde_json::Value>,
) -> Result<(BuiltinHomeAssistant, u64), HomeOfflineError> {
    let Some(voice) = root.get("voice") else {
        return Ok((BuiltinHomeAssistant::default(), 0));
    };
    let voice = voice
        .as_object()
        .ok_or(HomeOfflineError::Invalid("语音配置格式无效"))?;
    let home = voice
        .get("builtin_home")
        .map(|value| {
            serde_json::from_value::<BuiltinHomeAssistant>(value.clone())
                .map_err(|_| HomeOfflineError::Invalid("Home Assistant 配置已损坏"))
        })
        .transpose()?
        .unwrap_or_default();
    home.validate_offline().map_err(HomeOfflineError::Invalid)?;
    let revision = match voice.get("builtin_home_revision") {
        None => 0,
        Some(value) => value
            .as_u64()
            .filter(|v| *v <= HOME_REVISION_MAX)
            .ok_or(HomeOfflineError::Invalid("Home Assistant 配置版本无效"))?,
    };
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
const HOME_PORTABLE_FORMAT: &str = "moss-home-profile-v1";
const MAX_HOME_BACKUP_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PortableHomeProfile {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nv15_portable_profile_excludes_secrets_and_resets_all_authorizations() {
        let temp = tempfile::tempdir().unwrap();
        let origin = temp.path().join("origin.json");
        let destination = temp.path().join("restored.json");
        let fake_token = "NV15_ONLY_SYNTHETIC_SENSITIVE_MIGRATION_TOKEN_ABC";
        let initial = serde_json::json!({
            "voice": {
                "builtin_home_revision": 2,
                "builtin_home": {
                    "enabled":false,
                    "base_url":"https://ha.example.test:8123/",
                    "entities":[
                      {"entity_id":"light.desk","alias":"台灯","enabled":true,"policy":"allow","media":[]},
                      {"entity_id":"lock.front","alias":"前门","enabled":true,"policy":"ask","media":[]}
                    ]
                },
                "builtin_llm":{"key":fake_token},
                "mcp_servers":[{"authorization":fake_token}],
                "home_voice_grant":fake_token
            },
            "other_private_secret":fake_token
        });
        std::fs::write(&origin, initial.to_string()).unwrap();
        let backup = export_home_portable(&origin).unwrap();
        assert!(!backup.contains(fake_token));
        assert!(!backup.contains("builtin_llm") && !backup.contains("mcp_servers"));
        assert!(!backup.contains("other_private_secret") && !backup.contains("home_voice_grant"));
        assert!(!backup.contains("https://ha.example.test"));
        assert!(!backup.contains("ha.example.test"));
        assert!(!backup.contains("media_player_private_library_id"));
        assert!(backup.contains("reenter_on_restore"));
        let restored = validate_home_portable(backup.as_bytes()).unwrap();
        assert!(restored.base_url.is_empty());
        assert!(restored.entities.iter().all(|entry| entry.media.is_empty()));
        assert!(!restored.enabled);
        assert!(
            restored
                .entities
                .iter()
                .all(|e| !e.enabled && e.policy == HomeApprovalPreference::Ask)
        );
        assert_eq!(restored.entities.len(), 2);
        assert_eq!(save_home_offline(&destination, &restored, 0).unwrap(), 1);
        let (roundtrip, rev) = read_home_offline(&destination).unwrap();
        assert_eq!(rev, 1);
        assert_eq!(roundtrip, restored);
        assert!(
            !std::fs::read_to_string(&destination)
                .unwrap()
                .contains(fake_token)
        );
    }
    #[test]
    fn nv15_portable_profile_rejects_credentials_nested_or_old_schema() {
        let temp = tempfile::tempdir().unwrap();
        let cfg = temp.path().join("settings.json");
        let backup = export_home_portable(&cfg).unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&backup).unwrap();
        for field in [
            "token",
            "dpapi",
            "app_secrets",
            "approvals",
            "voice_control_consent",
        ] {
            value[field] = serde_json::json!("SYNTHETIC_CREDENTIAL");
            assert!(
                validate_home_portable(value.to_string().as_bytes()).is_err(),
                "{field}"
            );
            value.as_object_mut().unwrap().remove(field);
        }
        value["home"]["token"] = serde_json::json!("LEAK");
        assert!(validate_home_portable(value.to_string().as_bytes()).is_err());
        value["home"].as_object_mut().unwrap().remove("token");
        value["credentials"] = serde_json::json!("include");
        assert!(validate_home_portable(value.to_string().as_bytes()).is_err());
        value["credentials"] = serde_json::json!("reenter_on_restore");
        value["format"] = serde_json::json!("moss-home-profile-v0");
        assert!(validate_home_portable(value.to_string().as_bytes()).is_err());
        assert!(validate_home_portable(&vec![b'a'; 65537]).is_err());
        assert!(validate_home_portable(b"{}").is_err());
    }
    #[test]
    fn nv15_home_configuration_is_inert_default_denied_and_never_accepts_secret_fields() {
        assert!(!BuiltinHomeAssistant::default().enabled);
        assert!(BuiltinHomeAssistant::default().validate_offline().is_ok());
        let valid = BuiltinHomeAssistant {
            enabled: false,
            base_url: "https://ha.example.test:8123/".into(),
            entities: vec![BuiltinHomeEntity {
                entity_id: "light.desk".into(),
                alias: "书桌灯".into(),
                enabled: true,
                policy: HomeApprovalPreference::Ask,
                media: vec![],
            }],
        };
        assert!(valid.validate_offline().is_ok());
        {
            let enabled = true;
            let next = BuiltinHomeAssistant {
                enabled,
                ..valid.clone()
            };
            assert!(next.validate_offline().is_err());
        }
        for url in [
            "http://127.0.0.1:8123/",
            "https://user:secret@ha.example.test/",
            "https://ha.example.test/api/services/light/turn_on",
            "https://ha.example.test/?token=secret",
            "file:///C:/private",
            "https://ha.example.test/#authorization",
        ] {
            let next = BuiltinHomeAssistant {
                base_url: url.into(),
                ..valid.clone()
            };
            assert!(next.validate_offline().is_err(), "{url}");
        }
        let credential = serde_json::json!({
            "enabled":false,"base_url":"","entities":[],"token":"NV15_SHOULD_NOT_SAVE"
        });
        assert!(serde_json::from_value::<BuiltinHomeAssistant>(credential).is_err());
        let text = serde_json::to_string(&valid).unwrap();
        assert!(!text.contains("token") && !text.contains("password") && !text.contains("api_key"));
    }

    #[test]
    fn nv15_home_entity_allowlist_never_grants_dangerous_device_automatic_control() {
        let entry = BuiltinHomeEntity {
            entity_id: "lock.front".into(),
            alias: "门锁".into(),
            enabled: true,
            policy: HomeApprovalPreference::Allow,
            media: vec![],
        };
        let base = BuiltinHomeAssistant {
            enabled: false,
            base_url: String::new(),
            entities: vec![entry.clone()],
        };
        assert!(base.validate_offline().is_err());
        for id in ["alarm_control_panel.home", "cover.blinds"] {
            let next = BuiltinHomeAssistant {
                entities: vec![BuiltinHomeEntity {
                    entity_id: id.into(),
                    ..entry.clone()
                }],
                ..base.clone()
            };
            assert!(next.validate_offline().is_err());
        }
        for id in [
            "../../etc/passwd",
            "light.desk/../../secrets",
            "script.shell_command",
            "automation.turn_on",
            "light.desk?key=secret",
        ] {
            let next = BuiltinHomeAssistant {
                entities: vec![BuiltinHomeEntity {
                    entity_id: id.into(),
                    policy: HomeApprovalPreference::Ask,
                    ..entry.clone()
                }],
                ..base.clone()
            };
            assert!(next.validate_offline().is_err(), "{id}");
        }
        let duplicate = BuiltinHomeAssistant {
            entities: vec![
                BuiltinHomeEntity {
                    entity_id: "light.desk".into(),
                    alias: "台灯".into(),
                    enabled: true,
                    policy: HomeApprovalPreference::Ask,
                    media: vec![],
                },
                BuiltinHomeEntity {
                    entity_id: "switch.fan".into(),
                    alias: " 台灯 ".into(),
                    enabled: true,
                    policy: HomeApprovalPreference::Ask,
                    media: vec![],
                },
            ],
            ..base
        };
        assert!(duplicate.validate_offline().is_err());
    }

    #[test]
    fn nv15_saved_aliases_cannot_shadow_another_entity_id() {
        let first = BuiltinHomeEntity {
            entity_id: "light.desk".into(),
            alias: "台灯".into(),
            enabled: true,
            policy: HomeApprovalPreference::Ask,
            media: vec![],
        };
        let second = BuiltinHomeEntity {
            entity_id: "switch.fan".into(),
            alias: "风扇".into(),
            enabled: false,
            policy: HomeApprovalPreference::Ask,
            media: vec![],
        };
        let mut settings = BuiltinHomeAssistant {
            enabled: false,
            base_url: String::new(),
            entities: vec![first, second],
        };
        assert!(settings.validate_offline().is_ok());
        settings.entities[0].alias = " SWITCH.FAN ".into();
        assert!(settings.validate_offline().is_err());
        for alias in ["light.not_selected", "switch.future_device"] {
            settings.entities[0].alias = alias.into();
            assert!(settings.validate_offline().is_err(), "{alias}");
        }
        settings.entities[0].alias = "light.desk".into();
        assert!(
            settings.validate_offline().is_ok(),
            "own entity ID remains unambiguous"
        );
        settings.entities[1].enabled = true;
        assert!(settings.validate_offline().is_ok());
        settings.entities[1].entity_id = "light.DESK".into();
        assert!(
            settings.validate_offline().is_err(),
            "case-variant IDs are duplicates"
        );
    }
    #[test]
    fn nv15_generic_settings_cannot_introduce_ha_policy_on_fresh_install() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let mut generic = VoiceSettings::default();
        generic.builtin_home.enabled = true;
        generic.builtin_home.base_url = "https://unexpected.example.test/".into();
        save(&file, &generic).unwrap();
        let (saved, revision) = read_home_offline(&file).unwrap();
        assert_eq!(revision, 0);
        assert_eq!(saved, BuiltinHomeAssistant::default());
        assert!(!load(&file).builtin_home.enabled);
    }
    #[test]
    fn nv15_home_versioned_save_rejects_stale_overwrite_and_preserves_other_sections() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let (empty, revision) = read_home_offline(&file).unwrap();
        assert_eq!((empty, revision), (BuiltinHomeAssistant::default(), 0));

        let mut old_settings = VoiceSettings::default();
        old_settings.builtin_music.directory = "existing-music-setting".into();
        save(&file, &old_settings).unwrap();
        let mut home = BuiltinHomeAssistant {
            enabled: false,
            base_url: "https://ha.example.test:8123/".into(),
            entities: vec![BuiltinHomeEntity {
                entity_id: "light.desk".into(),
                alias: "台灯".into(),
                enabled: true,
                policy: HomeApprovalPreference::Ask,
                media: vec![],
            }],
        };
        assert_eq!(save_home_offline(&file, &home, 0), Ok(1));
        let unchanged = std::fs::read(&file).unwrap();
        assert_eq!(
            save_home_offline(&file, &home, 0),
            Err(HomeOfflineError::Conflict)
        );
        assert_eq!(std::fs::read(&file).unwrap(), unchanged);
        assert_eq!(save_home_offline(&file, &home, 1), Ok(1));
        assert_eq!(std::fs::read(&file).unwrap(), unchanged);

        home.entities.clear(); // A later desktop revokes the visible target.
        assert_eq!(save_home_offline(&file, &home, 1), Ok(2));
        assert_eq!(
            save_home_offline(&file, &BuiltinHomeAssistant::default(), 1),
            Err(HomeOfflineError::Conflict)
        );

        // Saving a stale whole voice object must not restore the entity.
        save(&file, &old_settings).unwrap();
        assert_eq!(read_home_offline(&file).unwrap(), (home, 2));
        assert_eq!(
            load(&file).builtin_music.directory,
            "existing-music-setting"
        );
        let root = strict_root(&file).unwrap();
        assert!(root["voice"].get("builtin_home_revision").is_some());
    }

    #[test]
    fn nv15_home_versioned_save_is_atomic_across_concurrent_desktop_writers() {
        use std::sync::{Arc, Barrier};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let gate = Arc::new(Barrier::new(3));
        let handles: Vec<_> = (0..2)
            .map(|n| {
                let file = file.clone();
                let gate = Arc::clone(&gate);
                std::thread::spawn(move || {
                    let next = BuiltinHomeAssistant {
                        enabled: false,
                        base_url: format!("https://ha{n}.example.test/"),
                        entities: vec![],
                    };
                    gate.wait();
                    save_home_offline(&file, &next, 0)
                })
            })
            .collect();
        gate.wait();
        let results: Vec<_> = handles
            .into_iter()
            .map(|join| join.join().unwrap())
            .collect();
        assert_eq!(results.iter().filter(|result| **result == Ok(1)).count(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|result| **result == Err(HomeOfflineError::Conflict))
                .count(),
            1
        );
        let (saved, revision) = read_home_offline(&file).unwrap();
        assert_eq!(revision, 1);
        assert!(saved.base_url.starts_with("https://ha"));
    }

    #[test]
    fn nv15_home_corrupt_revision_and_unsafe_settings_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(
            &file,
            r#"{"other":"keep","voice":{"builtin_home_revision":"bad"}}"#,
        )
        .unwrap();
        let before = std::fs::read(&file).unwrap();
        assert!(matches!(
            read_home_offline(&file),
            Err(HomeOfflineError::Invalid(_))
        ));
        assert!(matches!(
            save_home_offline(&file, &BuiltinHomeAssistant::default(), 0),
            Err(HomeOfflineError::Invalid(_))
        ));
        assert_eq!(std::fs::read(&file).unwrap(), before);

        std::fs::write(&file, r#"{"other":"keep","voice":{"builtin_home":{"enabled":true,"base_url":"","entities":[]}}}"#).unwrap();
        assert!(matches!(
            read_home_offline(&file),
            Err(HomeOfflineError::Invalid(_))
        ));
        assert!(matches!(
            save_home_offline(&file, &BuiltinHomeAssistant::default(), 0),
            Err(HomeOfflineError::Invalid(_))
        ));

        std::fs::write(&file, b"not-json").unwrap();
        assert!(matches!(
            read_home_offline(&file),
            Err(HomeOfflineError::Storage(_))
        ));
        assert!(matches!(
            save_home_offline(&file, &BuiltinHomeAssistant::default(), 0),
            Err(HomeOfflineError::Storage(_))
        ));
        assert_eq!(std::fs::read(&file).unwrap(), b"not-json");
    }

    #[test]
    fn new_install_picks_the_measured_combo_but_existing_users_keep_theirs() {
        let combo = BuiltinLocal::new_install();
        assert!(combo.vad && combo.asr && combo.tts && combo.kws);
        for (kind, id) in [
            (ModelKind::Vad, "silero_vad_v6"),
            (ModelKind::Asr, "qwen3_asr_0_6b"),
            (ModelKind::Tts, "qwen3_tts_1_7b"),
            (ModelKind::Kws, "kws_zipformer_zh"),
        ] {
            assert_eq!(combo.selected(kind).map(|spec| spec.id), Some(id));
        }
        assert_eq!(combo.tts_speaker, 0, "Qwen3-TTS 默认音色 0 Vivian");
        assert_eq!(
            BuiltinLocal::default().tts_model,
            "kokoro",
            "Default 不变，老用户没写进文件的合成模型仍是 Kokoro"
        );
        assert_ne!(
            combo,
            BuiltinLocal::default(),
            "不等于默认值，第一次保存就会写进设置文件"
        );
        assert!(
            !BuiltinLocal::default().any(),
            "Default 不变：老用户没写进文件的本地设置仍按全关读取"
        );

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        // 已有 voice 分区但从没改过本地模型（builtin_local 等于默认值时不写入文件）：保持全关
        std::fs::write(&file, br#"{"voice": {"mode": "builtin"}}"#).unwrap();
        assert_eq!(load(&file).builtin_local, BuiltinLocal::default());
        // 新安装第一次保存其他设置时，默认组合随之落盘，之后按文件读取
        std::fs::remove_file(&file).unwrap();
        update_voice(&file, |voice| {
            voice.mode = VoiceMode::Builtin;
            Ok(())
        })
        .unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(
            saved["voice"]["builtin_local"]["asr_model"],
            "qwen3_asr_0_6b"
        );
        assert_eq!(load(&file).builtin_local, BuiltinLocal::new_install());
    }

    #[test]
    fn old_settings_without_voice_load_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        // n111：全新安装（没有设置文件，或从没写过 voice 分区）用新安装默认组合
        assert_eq!(load(&file), VoiceSettings::new_install());
        std::fs::write(
            &file,
            br#"{"web_port": 9666, "mcp_endpoint": "wss://example.test/mcp/?token=t"}"#,
        )
        .unwrap();
        let voice = load(&file);
        assert_eq!(voice.mode, VoiceMode::Official);
        assert_eq!(voice.builtin_local, BuiltinLocal::new_install());
        // 设置文件损坏时不当成新安装
        std::fs::write(&file, b"{broken").unwrap();
        assert_eq!(load(&file), VoiceSettings::default());
        // voice 字段部分缺失也能读
        std::fs::write(&file, br#"{"voice": {"mode": "builtin"}}"#).unwrap();
        assert_eq!(load(&file).mode, VoiceMode::Builtin);
        assert!(load(&file).builtin_models.is_empty());
        assert_eq!(load(&file).builtin_local, BuiltinLocal::default());
        assert!(
            !load(&file).builtin_memory_enabled,
            "旧配置不能自动开启会话记忆"
        );
        assert!(
            !load(&file).builtin_person_memory_enabled,
            "旧配置不能自动开启按人记忆"
        );
        assert_eq!(
            load(&file).builtin_context,
            BuiltinContext::default(),
            "旧配置不能自动开启长期记忆检索或提取"
        );
        assert!(!load(&file).builtin_home.enabled);
        assert!(load(&file).builtin_home.entities.is_empty());
        assert!(!load(&file).builtin_music.enabled);
        assert!(load(&file).builtin_music.directory.is_empty());
        let plugins = load(&file).builtin_plugins;
        assert!(
            !plugins.weather_enabled
                && !plugins.lunar_enabled
                && !plugins.news_enabled
                && !plugins.search_enabled
                && !plugins.rag_enabled
        );
        assert!(plugins.news_sources.is_empty() && plugins.rag_dataset_ids.is_empty());
        // 2026-11-17 删除的自建链路：旧模式与旧键都不能让读取失败（不能退回默认值丢掉其他设置）
        std::fs::write(
            &file,
            br#"{"voice": {"mode": "self_hosted", "server_dir": "D:/srv", "python": "py", "args": ["app.py"], "server_port": 8100, "endpoint_health_url": "http://h/health?key=k", "builtin_http_port": 8013}}"#,
        )
        .unwrap();
        let voice = load(&file);
        assert_eq!(voice.mode, VoiceMode::Builtin);
        assert_eq!(voice.builtin_http_port, 8013, "其他设置照常读取");
    }

    /// 2026-11-17：自建链路删除后的一次性迁移——改为内置链路、恢复备份的官方接入点、删掉旧键、保留其他键。
    #[test]
    fn legacy_self_hosted_mode_migrates_to_builtin_and_restores_official_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        const OFFICIAL: &str = "wss://official.test/mcp/?token=official";
        const SELF_HOSTED: &str = "ws://127.0.0.1:8004/mcp_endpoint/mcp/?token=self";
        // 文件缺失：不需要迁移，也不创建文件
        assert_eq!(migrate_legacy_self_hosted(&file), Ok(false));
        assert!(!file.exists());

        std::fs::write(
            &file,
            serde_json::json!({
                "web_port": 9666,
                "mcp_endpoint": SELF_HOSTED,
                "mcp_extra_endpoints": ["wss://extra.test/mcp/?token=x"],
                "voice": {
                    "mode": "self_hosted",
                    "server_dir": "D:/srv",
                    "python": "py",
                    "args": ["app.py"],
                    "server_port": 8000,
                    "self_hosted_mcp_endpoint": SELF_HOSTED,
                    "official_mcp_endpoint": OFFICIAL,
                    "endpoint_health_url": "http://127.0.0.1:8004/mcp_endpoint/health?key=k",
                    "builtin_http_port": 8013,
                    "mcp_full_tool_list": true
                }
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(migrate_legacy_self_hosted(&file), Ok(true));
        let root: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(root["voice"]["mode"], "builtin");
        assert_eq!(
            root["mcp_endpoint"], OFFICIAL,
            "恢复切到自建前备份的官方接入点"
        );
        for key in LEGACY_SELF_HOSTED_KEYS {
            assert!(root["voice"].get(key).is_none(), "旧键 {key} 应删除");
        }
        assert_eq!(root["web_port"], 9666);
        assert_eq!(
            root["mcp_extra_endpoints"][0],
            "wss://extra.test/mcp/?token=x"
        );
        assert_eq!(root["voice"]["builtin_http_port"], 8013);
        let voice = load(&file);
        assert_eq!(voice.mode, VoiceMode::Builtin);
        assert_eq!(
            voice.builtin_http_port, 8013,
            "旧文件残留 mcp_full_tool_list 时应正常读取并保留其余设置"
        );
        // 已迁移：再调用不改文件
        let before = std::fs::read(&file).unwrap();
        assert_eq!(migrate_legacy_self_hosted(&file), Ok(false));
        assert_eq!(std::fs::read(&file).unwrap(), before);

        // 没有官方备份（或备份为空）：顶层接入点是用户另设的地址时原样不动
        for backup in [None, Some("  ")] {
            let mut voice = serde_json::json!({"mode": "self_hosted", "server_dir": "D:/srv"});
            if let Some(backup) = backup {
                voice["official_mcp_endpoint"] = backup.into();
            }
            std::fs::write(
                &file,
                serde_json::json!({"mcp_endpoint": SELF_HOSTED, "voice": voice}).to_string(),
            )
            .unwrap();
            assert_eq!(migrate_legacy_self_hosted(&file), Ok(true));
            let root: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
            assert_eq!(root["voice"]["mode"], "builtin");
            assert_eq!(root["mcp_endpoint"], SELF_HOSTED, "{backup:?}");
            assert!(root["voice"].get("server_dir").is_none());
            assert!(root["voice"].get("official_mcp_endpoint").is_none());
        }

        // 没有官方备份、顶层接入点还是原来的自建接入点：清掉（那个服务端已不再由 MOSS 启动）
        std::fs::write(
            &file,
            serde_json::json!({"mcp_endpoint": SELF_HOSTED, "voice": {
                "mode": "self_hosted", "self_hosted_mcp_endpoint": SELF_HOSTED}})
            .to_string(),
        )
        .unwrap();
        assert_eq!(migrate_legacy_self_hosted(&file), Ok(true));
        let root: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(root["voice"]["mode"], "builtin");
        assert!(root.get("mcp_endpoint").is_none(), "{root}");

        // 官方 / 内置链路的文件不动（即使带着旧键）
        for mode in ["official", "builtin"] {
            let text = serde_json::json!({"mcp_endpoint": OFFICIAL, "voice": {"mode": mode, "server_dir": "D:/srv"}}).to_string();
            std::fs::write(&file, &text).unwrap();
            assert_eq!(migrate_legacy_self_hosted(&file), Ok(false), "{mode}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        }

        // 文件损坏：报错且不覆盖
        std::fs::write(&file, b"{broken").unwrap();
        assert!(migrate_legacy_self_hosted(&file).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"{broken");
    }

    #[test]
    fn save_keeps_other_keys_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, br#"{"web_port": 9777, "export": {"dir": "X"}, "mcp_endpoint": "wss://official.test/?token=a"}"#).unwrap();
        let voice = VoiceSettings {
            mcp_servers: Vec::new(),
            mode: VoiceMode::Builtin,
            builtin_ws_port: 8100,
            builtin_http_port: 8103,
            builtin_mqtt_enabled: true,
            builtin_mqtt_port: 1884,
            builtin_udp_port: 8889,
            builtin_models: BuiltinModels {
                llm: Some(BuiltinProvider {
                    kind: ProviderKind::Openai,
                    url: "https://llm.test/v1".into(),
                    model: "m".into(),
                    voice: String::new(),
                    prompt_text: String::new(),
                    speed: 1.0,
                }),
                asr: None,
                tts: Some(BuiltinProvider {
                    kind: ProviderKind::Doubao,
                    url: "wss://tts.test/api/v3/tts/bidirection".into(),
                    model: "seed-tts-2.0".into(),
                    voice: "v".into(),
                    prompt_text: String::new(),
                    speed: 1.2,
                }),
                ..BuiltinModels::default()
            },
            builtin_plugins: BuiltinPlugins::default(),
            builtin_agents: BuiltinAgents::default(),
            builtin_home: BuiltinHomeAssistant::default(),
            builtin_music: BuiltinMusic::default(),
            builtin_vision: BuiltinVision::default(),
            builtin_jev: BuiltinJevCloud::default(),
            builtin_memory_enabled: false,
            builtin_person_memory_enabled: false,
            builtin_context: BuiltinContext::default(),
            builtin_local: BuiltinLocal {
                asr: true,
                mirror: Some("https://mirror.test/x".into()),
                ..BuiltinLocal::default()
            },
            builtin_colab: BuiltinColab::default(),
            builtin_device_prefs: std::collections::BTreeMap::new(),
        };
        save(&file, &voice).unwrap();
        let mut expected = voice.clone();
        expected.builtin_models.sync_all();
        assert_eq!(load(&file), expected);
        let root: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(root["web_port"], 9777);
        assert_eq!(root["export"]["dir"], "X");
        assert_eq!(
            mcp_endpoint(&file).as_deref(),
            Some("wss://official.test/?token=a")
        );
        let text = std::fs::read_to_string(&file).unwrap();
        // NV11 weather_auth may legitimately contain the literal "api_key" as an auth-mode label.
        // Assert that no actual credential field or secret value is serialized.
        assert!(
            !text.contains("\"api_key\":"),
            "设置不能包含原始 API 密钥字段"
        );
        assert!(!text.contains("sk-test-secret-value"), "设置不能包含密钥值");
        let saved: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(
            saved["voice"]["builtin_models"].get("asr").is_none(),
            "未配置的分区不写入"
        );
        assert!(
            saved["voice"]["builtin_models"]["llm"]
                .get("kind")
                .is_none(),
            "OpenAI 兼容不写 kind，旧版程序可读"
        );
        assert_eq!(saved["voice"]["builtin_models"]["tts"]["kind"], "doubao");
        assert_eq!(saved["voice"]["builtin_local"]["asr"], true);
        assert_eq!(saved["voice"]["builtin_local"]["asr_model"], "sense_voice");
        // NV6 保存的旧设置没有 *_model：按默认模型读取
        let old: BuiltinLocal =
            serde_json::from_value(serde_json::json!({"asr": true, "tts_speaker": 3})).unwrap();
        assert_eq!(
            (
                old.vad_model.as_str(),
                old.asr_model.as_str(),
                old.tts_model.as_str()
            ),
            ("silero_vad", "sense_voice", "kokoro")
        );
        assert_eq!(
            old.selected(ModelKind::Asr).map(|spec| spec.id),
            Some("sense_voice")
        );
        assert!(old.selected(ModelKind::Tts).is_none(), "开关关闭");

        save_all(
            &file,
            &voice,
            Some(Some("wss://official.test/?token=b")),
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            mcp_endpoint(&file).as_deref(),
            Some("wss://official.test/?token=b")
        );
        save_all(&file, &VoiceSettings::default(), Some(None), None, None).unwrap();
        assert_eq!(mcp_endpoint(&file), None);
        assert_eq!(load(&file), VoiceSettings::default());
        assert!(!dir.path().join("settings.json.tmp").exists());
    }

    #[test]
    fn barge_settings_default_and_bounds() {
        let old: BuiltinLocal = serde_json::from_str("{}").unwrap();
        assert!(!old.barge_in);
        assert!(old.wait_cue);
        assert_eq!(old.barge_in_ms, 400);
        for value in [300, 400, 600] {
            assert_eq!(validate_barge_in_ms(value).unwrap(), value as u32);
        }
        for value in [0, 299, 601, u64::MAX] {
            assert!(validate_barge_in_ms(value).is_err());
        }
        let enabled = BuiltinLocal {
            barge_in: true,
            barge_in_ms: 600,
            wait_cue: false,
            ..Default::default()
        };
        let value = serde_json::to_string(&enabled).unwrap();
        assert_eq!(
            serde_json::from_str::<BuiltinLocal>(&value).unwrap(),
            enabled
        );
    }

    #[test]
    fn jev_voice_filter_defaults_disabled_and_round_trips_subswitches() {
        let old: BuiltinLocal = serde_json::from_str("{}").unwrap();
        assert!(!old.jev_filter_enabled);
        assert_eq!(old.jev_model, DEFAULT_JEV_MODEL);
        assert!(
            old.jev_unfinished_hold
                && old.jev_fast_route
                && old.jev_tool_prune
                && old.jev_memory_filter
        );
        assert_eq!(
            validate_jev_model(" typesafe/jev-1.13 ").unwrap(),
            "typesafe/jev-1.13"
        );
        assert_eq!(
            validate_jev_model("laya_multilingual").unwrap(),
            LOCAL_LAYA_JEV_MODEL
        );
        assert_eq!(
            validate_jev_model("OmniJev/OneJev1.6-0.8B").unwrap(),
            LOCAL_ONEJEV_0_8B_MODEL
        );
        assert_eq!(
            validate_jev_model("onejev_1_6_4b").unwrap(),
            LOCAL_ONEJEV_4B_MODEL
        );
        assert_eq!(
            validate_jev_model("onejev1.6-9b").unwrap(),
            LOCAL_ONEJEV_9B_MODEL
        );
        assert_eq!(
            local_jev_upstream_model_name(LOCAL_LAYA_JEV_MODEL),
            "multilingual"
        );
        assert_eq!(
            local_jev_upstream_model_name(LOCAL_ONEJEV_0_8B_MODEL),
            "jev-latest"
        );
        assert!(validate_jev_model("openai/gpt-4o").is_err());
        assert!(validate_jev_model("typesafe/jev-../x").is_err());
        let custom = BuiltinLocal {
            jev_filter_enabled: true,
            jev_model: "typesafe/jev-1.13".into(),
            jev_tool_prune: true,
            jev_memory_filter: false,
            ..Default::default()
        };
        let text = serde_json::to_string(&custom).unwrap();
        assert_eq!(serde_json::from_str::<BuiltinLocal>(&text).unwrap(), custom);
    }

    #[test]
    fn search_provider_migration_keeps_tavily_and_separate_metaso_host() {
        let old: BuiltinPlugins = serde_json::from_value(
            serde_json::json!({"search_enabled":true,"search_host":"https://search.example.org"}),
        )
        .unwrap();
        assert_eq!(old.search_provider, SearchProvider::Tavily);
        assert_eq!(old.metaso_host, "https://metaso.cn");
        assert_eq!(old.search_host, "https://search.example.org");
        let metaso = BuiltinPlugins {
            search_provider: SearchProvider::Metaso,
            ..old
        };
        assert_eq!(
            serde_json::from_value::<BuiltinPlugins>(serde_json::to_value(&metaso).unwrap())
                .unwrap(),
            metaso
        );
        assert!(
            serde_json::from_value::<BuiltinPlugins>(
                serde_json::json!({"search_provider":"unknown"})
            )
            .is_err()
        );
        assert!(!BuiltinPlugins::default().search_enabled);
        assert!(!BuiltinPlugins::default().llm_web_search);
        assert!(!old.llm_web_search);
        let native_search = BuiltinPlugins {
            llm_web_search: true,
            ..BuiltinPlugins::default()
        };
        assert!(
            serde_json::from_value::<BuiltinPlugins>(serde_json::to_value(&native_search).unwrap())
                .unwrap()
                .llm_web_search
        );
    }

    #[test]
    fn chat_readiness_counts_installed_local_models() {
        let dir = tempfile::tempdir().unwrap();
        let models = dir.path().join("models");
        let cloud = |url: &str| BuiltinProvider {
            kind: ProviderKind::Openai,
            url: url.into(),
            model: "m".into(),
            voice: "v".into(),
            prompt_text: String::new(),
            speed: 1.0,
        };
        let mut voice = VoiceSettings::default();
        voice.builtin_models.llm = Some(cloud("https://llm.test/v1"));
        assert!(!voice.builtin_chat_ready(&models));
        voice.builtin_local.asr = true;
        voice.builtin_local.tts = true;
        assert!(
            !voice.builtin_chat_ready(&models),
            "开关打开但模型未安装不算可用"
        );
        let install = |id: &str| {
            let spec = crate::local_models::spec(id).unwrap();
            let root = crate::local_models::install_path(&models, spec);
            for item in spec.required {
                let path = root.join(item);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, b"x").unwrap();
            }
        };
        // 装好默认的 SenseVoice 与 Kokoro 所需文件
        install("sense_voice");
        install("kokoro");
        assert!(voice.builtin_chat_ready(&models));
        // 改选流式识别：未安装就不算可用；装好后可用
        voice.builtin_local.asr_model = "x_asr_streaming".into();
        assert!(!voice.builtin_section_ready(Section::Asr, &models));
        install("x_asr_streaming");
        assert!(voice.builtin_section_ready(Section::Asr, &models));
        assert_eq!(
            voice
                .builtin_local
                .selected(ModelKind::Asr)
                .map(|spec| spec.id),
            Some("x_asr_streaming")
        );
        // 无效或类别不符的模型 id 不算选中
        voice.builtin_local.tts_model = "ten_vad".into();
        assert!(voice.builtin_local.selected(ModelKind::Tts).is_none());
        assert!(!voice.builtin_section_ready(Section::Tts, &models));
        voice.builtin_local.tts_model = "kokoro".into();
        voice.builtin_models.llm = None;
        assert!(!voice.builtin_chat_ready(&models), "大模型只有云端");
        voice.builtin_models.llm = Some(cloud("https://llm.test/v1"));
        voice.builtin_local.tts = false;
        assert!(!voice.builtin_section_ready(Section::Tts, &models));
        voice.builtin_models.tts = Some(cloud("https://tts.test/v1/audio/speech"));
        assert!(voice.builtin_chat_ready(&models), "合成走云端");
    }

    #[test]
    fn managed_gpt_sovits_selection_is_backward_compatible_and_exclusive_of_readiness() {
        use crate::managed_gpt_sovits::GptSovitsVariant;
        // 旧设置没有这个字段：读出来是未启用，再保存也不写出
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(
            &file,
            r#"{"voice":{"builtin_local":{"tts":false,"managed_indextts":true}}}"#,
        )
        .unwrap();
        let loaded = load(&file);
        assert_eq!(loaded.builtin_local.managed_gpt_sovits, None);
        assert_eq!(
            loaded.builtin_local.managed_clone_engine(),
            Some("indextts")
        );
        save(&file, &loaded).unwrap();
        let raw = std::fs::read_to_string(&file).unwrap();
        assert!(!raw.contains("managed_gpt_sovits"), "{raw}");
        // 两个版本按固定标识读写
        for (id, variant) in [
            ("gpt_sovits", GptSovitsVariant::V2ProPlus),
            ("gpt_sovits_v5", GptSovitsVariant::V5),
        ] {
            std::fs::write(
                &file,
                format!(r#"{{"voice":{{"builtin_local":{{"managed_gpt_sovits":"{id}"}}}}}}"#),
            )
            .unwrap();
            let loaded = load(&file);
            assert_eq!(loaded.builtin_local.managed_gpt_sovits, Some(variant));
            assert_eq!(loaded.builtin_local.managed_clone_engine(), Some(id));
            assert!(loaded.builtin_local.managed_clone_active());
            // 没有准备好的环境时，合成分区不算可用
            let models = dir.path().join("models");
            assert!(!loaded.builtin_section_ready(Section::Tts, &models));
            assert!(!loaded.builtin_local.managed_clone_prepared(&models));
            save(&file, &loaded).unwrap();
            assert!(std::fs::read_to_string(&file).unwrap().contains(id));
        }
    }

    #[test]
    fn legacy_removed_addon_fields_are_ignored_on_load_and_dropped_on_save() {
        // n184 / n185：旧设置文件携带已移除的前端降噪与语义判停键值时照常读取不报错，再次保存后不再写出这些字段
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(
            &file,
            r#"{"voice":{"builtin_local":{"vad":true,"denoise":true,"denoise_model":"gtcrn","turn":true,"turn_model":"smart_turn_v3"}}}"#,
        )
        .unwrap();
        let loaded = load(&file);
        assert!(loaded.builtin_local.vad);
        save(&file, &loaded).unwrap();
        let saved_raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let local_obj = saved_raw["voice"]["builtin_local"].as_object().unwrap();
        assert_eq!(local_obj.get("vad"), Some(&serde_json::Value::Bool(true)));
        assert!(!local_obj.contains_key("denoise"));
        assert!(!local_obj.contains_key("denoise_model"));
        assert!(!local_obj.contains_key("turn"));
        assert!(!local_obj.contains_key("turn_model"));
    }

    #[test]
    fn update_voice_and_root_writes_serialize_concurrent_subsection_writes_and_reject_corrupt_json()
    {
        use std::sync::{Arc, Barrier};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, br#"{"web_port": 9666}"#).unwrap();

        let barrier = Arc::new(Barrier::new(5));
        let mut handles = Vec::new();

        {
            let file = file.clone();
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                for i in 0..20 {
                    update_voice(&file, |v| {
                        v.builtin_context.project_id = format!("p-{i}");
                        v.builtin_context.project_generation =
                            v.builtin_context.project_generation.wrapping_add(1);
                        Ok(())
                    })
                    .unwrap();
                }
            }));
        }
        {
            let file = file.clone();
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                for i in 0..20 {
                    update_voice(&file, |v| {
                        v.builtin_agents.workspace = format!("work-{i}");
                        Ok(())
                    })
                    .unwrap();
                }
            }));
        }
        {
            let file = file.clone();
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                for i in 0..20 {
                    update_voice(&file, |v| {
                        v.builtin_music.directory = format!("music-{i}");
                        v.builtin_person_memory_enabled = true;
                        Ok(())
                    })
                    .unwrap();
                }
            }));
        }
        {
            let file = file.clone();
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                for i in 0..20 {
                    // 桌面壳导出设置等顶层写入方直接走 settings_store，须与语音分区写入共用同一把锁
                    laser_runtime::settings_store::update(&file, |root| {
                        root.insert(
                            "export".into(),
                            serde_json::json!({"dir": format!("exp-{i}"), "ask_each_time": true}),
                        );
                        Ok(())
                    })
                    .unwrap();
                }
            }));
        }

        barrier.wait();
        for handle in handles {
            handle.join().unwrap();
        }

        let final_voice = load(&file);
        assert_eq!(final_voice.builtin_context.project_generation, 20);
        assert_eq!(final_voice.builtin_context.project_id, "p-19");
        assert_eq!(final_voice.builtin_agents.workspace, "work-19");
        assert_eq!(final_voice.builtin_music.directory, "music-19");
        assert!(final_voice.builtin_person_memory_enabled);
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(raw["web_port"], 9666);
        assert_eq!(raw["export"]["dir"], "exp-19");

        let corrupt = dir.path().join("corrupt.json");
        std::fs::write(&corrupt, b"{broken-json").unwrap();
        assert_eq!(
            laser_runtime::settings_store::update(&corrupt, |r| {
                r.insert("x".into(), serde_json::json!(1));
                Ok(())
            })
            .unwrap_err(),
            "settings.json 格式损坏，拒绝覆盖"
        );
        assert_eq!(
            update_voice(&corrupt, |v| {
                v.builtin_memory_enabled = true;
                Ok(())
            })
            .unwrap_err(),
            "settings.json 格式损坏，拒绝覆盖"
        );
        assert_eq!(
            save(&corrupt, &VoiceSettings::default()).unwrap_err(),
            "settings.json 格式损坏，拒绝覆盖"
        );
        assert_eq!(std::fs::read(&corrupt).unwrap(), b"{broken-json");

        // 顶层 JSON 合法但 voice 子分区已损坏：update_voice / update_voice_with_root / save 均必须拒绝覆盖写盘
        let bad_voice = dir.path().join("bad_voice.json");
        let original =
            br#"{"web_port":9666,"voice":{"mode":12345,"builtin_memory_enabled":"oops"}}"#;
        std::fs::write(&bad_voice, original).unwrap();
        let err = update_voice(&bad_voice, |v| {
            v.builtin_memory_enabled = true;
            Ok(())
        })
        .unwrap_err();
        assert!(err.contains("voice 分区格式已损坏"), "{err}");
        let err_root = update_voice_with_root(
            &bad_voice,
            |_, v| {
                v.builtin_memory_enabled = true;
                Ok::<_, String>(((), RootVoiceUpdate::default()))
            },
            |e| e,
        )
        .unwrap_err();
        assert!(err_root.contains("voice 分区格式已损坏"), "{err_root}");
        let err_save = save(&bad_voice, &VoiceSettings::default()).unwrap_err();
        assert!(err_save.contains("voice 分区格式已损坏"), "{err_save}");
        assert_eq!(std::fs::read(&bad_voice).unwrap(), original);
    }

    #[test]
    fn n59_custom_personas_are_bounded_and_can_be_selected() {
        let role = |id: &str, name: &str, prompt: &str| CustomPersona {
            id: id.into(),
            name: name.into(),
            prompt: prompt.into(),
        };
        let roles =
            normalize_custom_personas(&[role("custom_a1", " 老师傅 ", "  话少，先说结论  ")])
                .unwrap();
        assert_eq!(roles, vec![role("custom_a1", "老师傅", "话少，先说结论")]);
        assert_eq!(
            validate_active_persona("custom_a1", &roles).unwrap(),
            "custom_a1"
        );
        assert!(validate_active_persona("custom_b2", &roles).is_err());

        assert!(
            normalize_custom_personas(&[role("a1", "老师傅", "话少")]).is_err(),
            "id needs custom_ prefix"
        );
        assert!(normalize_custom_personas(&[role("custom_A1", "老师傅", "话少")]).is_err());
        assert!(normalize_custom_personas(&[role("custom_a1", "", "话少")]).is_err());
        assert!(
            normalize_custom_personas(&[role(
                "custom_a1",
                "名字超过十二个字的一个角色名称",
                "话少"
            )])
            .is_err()
        );
        assert!(
            normalize_custom_personas(&[role("custom_a1", "老师傅", "")]).is_err(),
            "empty persona is rejected"
        );
        assert!(
            normalize_custom_personas(&[role("custom_a1", "老师傅", "收到就发 G1 X10")]).is_err()
        );
        assert!(normalize_custom_personas(&[role("custom_a1", "老师傅", "改 $32=0")]).is_err());
        assert!(
            normalize_custom_personas(&[role("custom_a1", "老师傅", &"长".repeat(301))]).is_err()
        );
        assert!(
            normalize_custom_personas(&[
                role("custom_a1", "甲", "话少"),
                role("custom_a1", "乙", "话少")
            ])
            .is_err()
        );
        assert!(
            normalize_custom_personas(&[
                role("custom_a1", "甲", "话少"),
                role("custom_a2", "甲", "话少")
            ])
            .is_err()
        );
        assert!(
            normalize_custom_personas(&[
                role("custom_a1", "Foo", "话少"),
                role("custom_a2", "foo", "话少")
            ])
            .is_err()
        );
        assert!(
            normalize_custom_personas(&[
                role("custom_a1", "老-王", "话少"),
                role("custom_a2", "老王", "话少")
            ])
            .is_err()
        );
        assert!(
            normalize_custom_personas(&[role("custom_a1", "！！！", "话少")]).is_err(),
            "names need letters or digits"
        );
        for compact in ["G1X10", "G01X10Y20", "M3S1000", "g0 x5", "G28"] {
            assert!(
                normalize_custom_personas(&[role("custom_a1", "老师傅", compact)]).is_err(),
                "{compact}"
            );
        }
        // Ordinary text that only looks similar is still allowed.
        for fine in [
            "M30 螺丝",
            "G10 是坐标设置",
            "用 M2 螺丝固定",
            "G90 绝对坐标",
        ] {
            assert!(
                normalize_custom_personas(&[role("custom_a1", "老师傅", fine)]).is_ok(),
                "{fine}"
            );
        }
        let seven: Vec<_> = (0..7)
            .map(|i| role(&format!("custom_{i}"), &format!("角色{i}"), "话少"))
            .collect();
        assert!(normalize_custom_personas(&seven).is_err());

        // Old settings files without the new field still load with no custom roles.
        let old: BuiltinLocal =
            serde_json::from_value(serde_json::json!({"persona_style": "moss_station"})).unwrap();
        assert!(old.custom_personas.is_empty());
        assert_eq!(old.persona_style, "moss_station");
    }

    #[test]
    fn persona_and_asr_correction_rules_enforce_safety_bounds() {
        assert_eq!(
            validate_persona_style("moss_station").unwrap(),
            "moss_station"
        );
        assert_eq!(validate_persona_style("").unwrap(), "workshop");
        assert!(validate_persona_style("hacker").is_err());
        // n75：旧编号按合并后的角色接受
        assert_eq!(
            validate_persona_style("moss_briefing").unwrap(),
            "moss_station"
        );
        assert_eq!(validate_persona_style("moss_night").unwrap(), "workshop");
        let mut local = BuiltinLocal {
            persona_style: "moss_risk".into(),
            ..BuiltinLocal::default()
        };
        migrate_personas(&mut local);
        assert_eq!(local.persona_style, "moss_station");
        assert!(local.persona_risk_notes, "原风险评估角色迁移后打开风险开关");
        let mut night = BuiltinLocal {
            persona_style: "moss_night".into(),
            ..BuiltinLocal::default()
        };
        migrate_personas(&mut night);
        assert_eq!(night.persona_style, "workshop");
        assert!(!night.persona_risk_notes);
        assert!(validate_persona_style("custom_a1").is_err());

        assert_eq!(
            normalize_persona_prompt("  我有一台 5W 蓝光翼宿机  ").unwrap(),
            "我有一台 5W 蓝光翼宿机"
        );
        assert!(normalize_persona_prompt("直接发 G1 X10 Y10").is_err());
        assert!(normalize_persona_prompt("修改 $32=0").is_err());

        let rules = normalize_asr_corrections(&[
            " 段木 = 椴木 ".into(),
            "一宿->翼宿".into(),
            "段木=东北椴木".into(),
        ])
        .unwrap();
        assert_eq!(rules, vec!["段木=东北椴木", "一宿=翼宿"]);
        assert!(normalize_asr_corrections(&["急停=继续".into()]).is_err());
        assert!(normalize_asr_corrections(&["停=好".into()]).is_err());
        assert!(normalize_asr_corrections(&["测试=G0 X10".into()]).is_err());

        // n164 合成读音纠正：同一原文以后填的为准，长词排前；“急停”不许改写
        let readings = normalize_tts_readings(&[
            " G-code = G 代码 ".into(),
            "MOSS->摩斯".into(),
            "MOSS=莫斯".into(),
            "".into(),
        ])
        .unwrap();
        assert_eq!(readings, vec!["G-code=G 代码", "MOSS=莫斯"]);
        assert_eq!(
            effective_tts_readings(&readings)
                .first()
                .map(|p| p.0.as_str()),
            Some("G-code")
        );
        assert!(normalize_tts_readings(&["急停=继续".into()]).is_err());
        assert!(normalize_tts_readings(&["停下=急停".into()]).is_err());
        assert!(normalize_tts_readings(&["没有等号".into()]).is_err());
        assert!(normalize_tts_readings(&["同=同".into()]).is_err());
        assert!(normalize_tts_readings(&vec!["a=b".to_owned(); 65]).is_err());

        let merged = effective_asr_corrections(true, &rules);
        assert_eq!(
            merged.iter().find(|(w, _)| w == "段木").unwrap().1,
            "东北椴木"
        );
        assert!(merged.iter().any(|(w, r)| w == "亚克立" && r == "亚克力"));
        // 整链实测补充的纠错：“公寓”本身是正常词，只纠“公寓调到”；“切口”是激光行业词，不纠
        assert!(merged.iter().any(|(w, r)| w == "公率" && r == "功率"));
        assert!(merged.iter().any(|(w, _)| w == "公寓调到"));
        assert!(
            !merged
                .iter()
                .any(|(w, _)| w == "公寓" || w.contains("切口"))
        );
        // 纠错不能改坏正常词（审查修正：“工率”规则会把“开工率”“加工率”改错，已去掉）
        for normal in ["开工率", "加工率", "公寓楼", "切口很齐"] {
            assert!(
                !merged.iter().any(|(w, _)| normal.contains(w.as_str())),
                "{normal}"
            );
        }
        // 按错词长度降序：长规则先于短规则生效
        assert!(
            merged
                .windows(2)
                .all(|pair| pair[0].0.chars().count() >= pair[1].0.chars().count())
        );

        assert_eq!(
            validate_talk_mode("press_to_talk").unwrap(),
            "press_to_talk"
        );
        assert_eq!(
            validate_talk_mode("click_to_talk").unwrap(),
            "click_to_talk"
        );
        assert!(validate_talk_mode("hold").is_err());
        let mut prefs = DeviceHardwarePrefs::default();
        assert!(prefs.is_empty());
        prefs.talk_mode = Some("press_to_talk".into());
        assert!(!prefs.is_empty());
        // n70：只记了全屏画风包也算有偏好（重连握手要读到它），并且能存取
        let pack_only = DeviceHardwarePrefs {
            screen_pack: Some("moss-screen-1:goggle_bot".into()),
            ..DeviceHardwarePrefs::default()
        };
        assert!(!pack_only.is_empty());
        let round: DeviceHardwarePrefs =
            serde_json::from_value(serde_json::to_value(&pack_only).unwrap()).unwrap();
        assert_eq!(
            round.screen_pack.as_deref(),
            Some("moss-screen-1:goggle_bot")
        );
        let old_file: DeviceHardwarePrefs =
            serde_json::from_value(serde_json::json!({"volume": 40})).unwrap();
        assert_eq!(old_file.screen_pack, None, "旧设置文件没有这个字段");
        // 2026-11-09：推送后先“等下载”，整包下载完才算已装；不带画风的包下载完清掉已装标记
        let mut pushed = DeviceHardwarePrefs {
            screen_pack_pending: Some("moss-screen-1:moss_hud".into()),
            screen_pack_pending_at: Some(1_790_000_000),
            ..DeviceHardwarePrefs::default()
        };
        assert!(!pushed.is_empty());
        assert_eq!(pushed.screen_pack, None, "推送了还没下载，不算已刷");
        assert!(pushed.confirm_assets_downloaded());
        assert_eq!(
            pushed.screen_pack.as_deref(),
            Some("moss-screen-1:moss_hud")
        );
        assert_eq!(
            (
                pushed.screen_pack_pending.as_deref(),
                pushed.screen_pack_pending_at
            ),
            (None, None)
        );
        assert!(
            !pushed.confirm_assets_downloaded(),
            "没有等下载的推送时不变"
        );
        pushed.screen_pack_pending = Some(SCREEN_PACK_NONE.into());
        assert!(pushed.confirm_assets_downloaded());
        assert_eq!(pushed.screen_pack, None, "这次不带画风：装好后回到官方表情");
        assert_eq!(validate_screen_card_style("").unwrap(), "moss_hud");
        assert_eq!(
            validate_screen_card_style("goggle_bot").unwrap(),
            "goggle_bot"
        );
        assert!(validate_screen_card_style("neon").is_err());
    }

    #[test]
    fn n178_wait_cue_style_defaults_to_tone_migrates_legacy_false_and_validates() {
        let fresh: BuiltinLocal = serde_json::from_str("{}").unwrap();
        assert!(fresh.wait_cue);
        assert_eq!(fresh.wait_cue_style, "tone");
        assert_eq!(effective_wait_cue_style(&fresh), "tone");

        assert_eq!(validate_wait_cue_style("").unwrap(), "tone");
        assert_eq!(validate_wait_cue_style(" tone ").unwrap(), "tone");
        assert_eq!(validate_wait_cue_style("voice").unwrap(), "voice");
        assert_eq!(validate_wait_cue_style("off").unwrap(), "off");
        assert!(validate_wait_cue_style("beep").is_err());

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, r#"{"voice":{"builtin_local":{"wait_cue":false}}}"#).unwrap();
        let loaded = load(&file);
        assert!(!loaded.builtin_local.wait_cue);
        assert_eq!(loaded.builtin_local.wait_cue_style, "off");

        update_voice(&file, |_| Ok(())).unwrap();
        let raw_after_noop: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(raw_after_noop["voice"]["builtin_local"]["wait_cue"], false);
        assert_eq!(
            raw_after_noop["voice"]["builtin_local"]["wait_cue_style"],
            "off"
        );

        update_voice(&file, |v| {
            v.builtin_local.wait_cue_style = "voice".into();
            v.builtin_local.wait_cue = true;
            Ok(())
        })
        .unwrap();
        let voice_mode = load(&file);
        assert!(voice_mode.builtin_local.wait_cue);
        assert_eq!(voice_mode.builtin_local.wait_cue_style, "voice");
    }

    #[test]
    fn lunar_timezone_defaults_to_system_and_migrates_legacy_non_default_offset() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");

        // 1. 全新安装默认跟随系统时区（lunar_timezone_custom = false）
        let fresh = load(&file);
        assert!(!fresh.builtin_plugins.lunar_timezone_custom);

        // 2. 旧版未手动改过时区的配置（缺 lunar_timezone_custom 且为旧默认 480）读取为跟随系统时区
        std::fs::write(
            &file,
            r#"{"voice":{"builtin_plugins":{"lunar_enabled":true,"lunar_utc_offset_minutes":480}}}"#,
        )
        .unwrap();
        let untouched = load(&file);
        assert!(untouched.builtin_plugins.lunar_enabled);
        assert!(!untouched.builtin_plugins.lunar_timezone_custom);

        // 3. 旧版曾手动改过非 480 偏移的配置自动保留为手动指定时区，且经过 update_voice 无关写盘也不被抹回 false
        std::fs::write(
            &file,
            r#"{"voice":{"builtin_plugins":{"lunar_enabled":true,"lunar_utc_offset_minutes":-300}}}"#,
        )
        .unwrap();
        let migrated = load(&file);
        assert!(migrated.builtin_plugins.lunar_timezone_custom);
        assert_eq!(migrated.builtin_plugins.lunar_utc_offset_minutes, -300);
        update_voice(&file, |_| Ok(())).unwrap();
        let after_update = load(&file);
        assert!(after_update.builtin_plugins.lunar_timezone_custom);
        assert_eq!(after_update.builtin_plugins.lunar_utc_offset_minutes, -300);

        // 4. 新版显式手动指定北京 480 时严格按手动固定读取
        std::fs::write(
            &file,
            r#"{"voice":{"builtin_plugins":{"lunar_enabled":true,"lunar_timezone_custom":true,"lunar_utc_offset_minutes":480}}}"#,
        )
        .unwrap();
        let explicit_beijing = load(&file);
        assert!(explicit_beijing.builtin_plugins.lunar_timezone_custom);
        assert_eq!(
            explicit_beijing.builtin_plugins.lunar_utc_offset_minutes,
            480
        );
    }
}
