use super::*;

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

pub(super) fn valid_custom_persona_id(id: &str) -> bool {
    id.strip_prefix("custom_").is_some_and(|rest| {
        (1..=16).contains(&rest.len())
            && rest
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    })
}

pub(super) fn persona_name_key(name: &str) -> String {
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
pub(super) const MOTION_GCODES: &[&str] = &[
    "G0", "G00", "G1", "G01", "G2", "G02", "G3", "G03", "G28", "M3", "M03", "M4", "M04", "M5",
    "M05",
];

pub(super) fn contains_dangerous_gcode_or_grbl(text: &str) -> bool {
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
