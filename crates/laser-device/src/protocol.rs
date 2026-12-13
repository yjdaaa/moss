use laser_contracts::{AirAssistCapability, AirAssistCommand};

/// FluidNC `$CD` 中单轴 `homing:` 段的解析结果（r66，未配置的字段保持 `None`）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AxisHoming {
    pub cycle: Option<i32>,
    pub mpos_mm: Option<f64>,
    pub positive_direction: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MachineLimits {
    pub x_travel_mm: Option<f64>,
    pub y_travel_mm: Option<f64>,
    pub z_travel_mm: Option<f64>,
    /// X/Y 最大速度（mm/min）：GRBL `$110/$111`，FluidNC `max_rate_mm_per_min`（2026-11-16，工时估算用）
    pub x_max_rate_mm_per_min: Option<f64>,
    pub y_max_rate_mm_per_min: Option<f64>,
    /// X/Y 加速度（mm/s²）：GRBL `$120/$121`，FluidNC `acceleration_mm_per_sec2`（工时估算与自动过扫描用）
    pub x_accel_mm_s2: Option<f64>,
    pub y_accel_mm_s2: Option<f64>,
    /// 转角偏差（mm）：GRBL `$11`，FluidNC `junction_deviation_mm`
    pub junction_deviation_mm: Option<f64>,
    /// 软限位开关：GRBL `$20=1/0`，FluidNC `axes.{x,y}.soft_limits`（全部已配 X/Y 轴开启才为 `true`，任一轴明确 `false` 为 `false`）
    pub soft_limits_enabled: Option<bool>,
    /// 回零开关：GRBL `$22=1/0`，FluidNC `axes.{x,y,z}` 是否存在有效 `homing:` 段
    pub homing_enabled: Option<bool>,
    /// GRBL `$23` 回零方向掩码（bit0=X, bit1=Y, bit2=Z；`0` 为正方向尽头，`1` 为负方向尽头）
    pub homing_dir_mask: Option<u8>,
}

impl MachineLimits {
    /// 按字段叠加覆盖：仅当 `preferred` 显式给出某项参数时才覆盖原值，避免 `$CD` 单轴配置擦掉 `$$` 的其余轴行程。
    pub fn merge_prefer(&mut self, preferred: &Self) {
        if preferred.x_travel_mm.is_some() {
            self.x_travel_mm = preferred.x_travel_mm;
        }
        if preferred.y_travel_mm.is_some() {
            self.y_travel_mm = preferred.y_travel_mm;
        }
        if preferred.z_travel_mm.is_some() {
            self.z_travel_mm = preferred.z_travel_mm;
        }
        if preferred.x_max_rate_mm_per_min.is_some() {
            self.x_max_rate_mm_per_min = preferred.x_max_rate_mm_per_min;
        }
        if preferred.y_max_rate_mm_per_min.is_some() {
            self.y_max_rate_mm_per_min = preferred.y_max_rate_mm_per_min;
        }
        if preferred.x_accel_mm_s2.is_some() {
            self.x_accel_mm_s2 = preferred.x_accel_mm_s2;
        }
        if preferred.y_accel_mm_s2.is_some() {
            self.y_accel_mm_s2 = preferred.y_accel_mm_s2;
        }
        if preferred.junction_deviation_mm.is_some() {
            self.junction_deviation_mm = preferred.junction_deviation_mm;
        }
        if preferred.soft_limits_enabled.is_some() {
            self.soft_limits_enabled = preferred.soft_limits_enabled;
        }
        if preferred.homing_enabled.is_some() {
            self.homing_enabled = preferred.homing_enabled;
        }
        if preferred.homing_dir_mask.is_some() {
            self.homing_dir_mask = preferred.homing_dir_mask;
        }
    }

    pub fn has_xy_travel(&self) -> bool {
        self.x_travel_mm.is_some() || self.y_travel_mm.is_some()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MachineFeatures {
    /// `$CD` 的 `axes:` 段下实际配置的轴名（小写，如 `["x", "y", "z"]`）
    pub axes: Vec<String>,
    pub x_homing: Option<AxisHoming>,
    pub y_homing: Option<AxisHoming>,
    pub z_homing: Option<AxisHoming>,
    pub x_soft_limits: Option<bool>,
    pub y_soft_limits: Option<bool>,
    pub air_assist: AirAssistCapability,
    pub has_door: bool,
    pub speed_map: Option<String>,
    /// `control.estop_pin` / `control.fault_pin` 已接线：状态报告 `Pn:` 会出现 `E`/`F`，固件会阻止解锁与回零
    pub has_estop_or_fault_pin: bool,
    /// `macros.after_unlock` 非空：`$X` 返回 ok 后固件会继续自动执行一段 G-code
    pub has_after_unlock_macro: bool,
    /// `macros.after_homing` 非空：`$H` 完成后固件会继续自动执行一段 G-code
    pub has_after_homing_macro: bool,
    /// `macros.after_reset` 非空：复位后固件会自动执行一段 G-code
    pub has_after_reset_macro: bool,
    /// `planner_blocks`（FluidNC 默认 16，范围 10~120）
    pub planner_blocks: Option<u32>,
    /// `use_line_numbers: true` 时状态报告带 `Ln:`
    pub use_line_numbers: bool,
    /// `verbose_errors: true` 时 `error:N` 之前会先发一行 `[MSG:ERR: ...]`
    pub verbose_errors: bool,
    /// `start.must_home: true` 时上电即 `ALARM:14`，必须先 `$H`
    pub must_home: bool,
    /// 配置里有顶层 `Laser:` 主轴段
    pub has_laser: bool,
    /// `Laser.off_on_alarm`：报警时是否由固件关激光。FluidNC 默认 false（`Spindle.h`），没写这一项就是 `None`
    pub laser_off_on_alarm: Option<bool>,
    /// 配置里明确写了 `verbose_errors: false`（FluidNC 默认 true）：报错不再附 `[MSG:ERR: 原因]`
    pub verbose_errors_disabled: bool,
}

// ---------------------------------------------------------------------------
// FluidNC 协议解析工具：状态报告、复位横幅、注释剥离与行长限制
// ---------------------------------------------------------------------------

/// FluidNC `Channel::maxLine = 255`（含结尾 NUL），超出部分被固件**静默丢弃**且仍回 `ok`。
/// 上位机侧允许的最大行长（不含换行）。
pub const MAX_GCODE_LINE_BYTES: usize = 254;

/// 校验单行 G-code 的括号注释语法（`;` 行尾注释之前）：拒绝未闭合 `(`、多余 `)` 与嵌套 `((...))`。
/// FluidNC / GRBL 在遇到首个 `)` 时即结束括号注释，拒绝嵌套与未配对括号可消除上位机剥注释与 SD 原始上传之间的语义分歧。
fn check_gcode_parentheses(line: &str) -> Result<(), String> {
    let mut in_paren = false;
    for ch in line.chars() {
        if !in_paren {
            match ch {
                ';' => break,
                '(' => in_paren = true,
                ')' => return Err("括号注释未配对：出现多余的右括号 ')'".into()),
                _ => {}
            }
        } else {
            match ch {
                '(' => {
                    return Err(
                        "不支持嵌套括号注释 '('（固件在首个 ')' 即结束注释，请去掉内层括号）"
                            .into(),
                    );
                }
                ')' => in_paren = false,
                _ => {}
            }
        }
    }
    if in_paren {
        return Err("括号注释未闭合：缺少右括号 ')'".into());
    }
    Ok(())
}

/// 剥离 G-code 行内注释：括号外 `;` 之后的内容与不嵌套的 `( ... )` 括号注释，返回去除首尾空白与控制字符（`<= 0x20`）的指令部分。
pub fn strip_gcode_comments(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_paren = false;
    for ch in line.chars() {
        if !in_paren {
            match ch {
                ';' => break,
                '(' => in_paren = true,
                _ => out.push(ch),
            }
        } else if ch == ')' {
            in_paren = false;
        }
    }
    out.trim_matches(|c: char| c <= ' ' || c.is_whitespace())
        .to_string()
}

/// 发送前规整结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreparedGcode {
    /// 已剥离注释、去空行后的待发送行
    pub lines: Vec<String>,
    /// 原文件中被剥离过注释的行数
    pub comment_stripped_lines: usize,
    /// 原文件中的空行 / 纯注释行数（不发送）
    pub skipped_lines: usize,
}

/// 单行发送前校验：行长、ASCII 与括号配对。FluidNC 把所有 ≥0x80 的字节当实时字符走 UTF-8 解码而不进入行缓冲，
/// 因此非 ASCII 内容既不会被固件当作 G-code，也会让上位机字符计数与固件实际占用不一致；`0x7F`（DEL）与
/// `0x08` 在开启行编辑的 FluidNC 串口上会执行退格，能把改写后的 `S0` 擦回原值，一并拒绝（2026-12-12）。
pub fn validate_gcode_line(line: &str) -> Result<(), String> {
    if line.len() > MAX_GCODE_LINE_BYTES {
        return Err(format!(
            "行长 {} 字节超过固件上限 {MAX_GCODE_LINE_BYTES}（FluidNC 会静默截断并回 ok）",
            line.len()
        ));
    }
    if let Some(pos) = line
        .bytes()
        .position(|b| b >= 0x7f || (b < 0x20 && b != b'\t'))
    {
        return Err(format!(
            "第 {} 列含非 ASCII 或控制字符，固件不会将其当作 G-code",
            pos + 1
        ));
    }
    check_gcode_parentheses(line)?;
    Ok(())
}

/// 去注释后的行里出现块删除符 `/`，或在单独一行的 `%` 之外出现 `%`：GRBL 组行时直接丢掉 `/`（不支持块删除），
/// 把前后内容拼在一起，`/$20=0` 会以 `$20=0` 执行、`X5/00` 会按 `X500` 走；FluidNC 对两者的处理未经核实，
/// MOSS 生成的刀路与主机指令都不含这两个字符，一律拒绝（2026-12-12）。
pub fn block_delete_or_percent_reason(stripped_line: &str) -> Option<&'static str> {
    if stripped_line.contains('/') {
        return Some("含块删除符 `/`（固件会忽略它并把前后内容拼在一起）");
    }
    if stripped_line.contains('%') && stripped_line.trim() != "%" {
        return Some("行内含 `%`（只允许单独一行的程序起止符 `%`）");
    }
    None
}

/// 检测剥离注释后的 G-code 行是否内嵌了固件系统指令：刀路文件里以 `$` 或 `[` 开头的行一律拒绝（默认拒绝，2026-12-12）。
/// 已知的高危指令返回具体名称便于提示，其余（如 FluidNC 无 `=` 的 `$Settings/Erase`、`$WiFi/Disconnect`、
/// `$Alarm/Send`、刀路内嵌的 `$I`）统一按“$ 系统指令”拒绝，不再靠前缀黑名单逐个枚举。
fn detect_forbidden_embedded_system_command(stripped_line: &str) -> Option<&'static str> {
    let trimmed = stripped_line.trim_start_matches(|c: char| c <= ' ' || c.is_whitespace());
    if trimmed.starts_with('[') {
        return Some("[ESP...]");
    }
    if !trimmed.starts_with('$') {
        return None;
    }
    let mut compact = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if !(ch <= ' ' || ch.is_whitespace()) {
            compact.push(ch.to_ascii_lowercase());
        }
    }
    let body = compact.strip_prefix('$')?.trim_start_matches('/');
    let is_startup_write = body.starts_with("n=")
        || (body.starts_with('n')
            && body.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
            && body.contains('='));
    let is_rm_macro = body == "rm"
        || body.starts_with("rm=")
        || (body.starts_with("rm") && body.as_bytes().get(2).is_some_and(u8::is_ascii_digit));
    if body.starts_with("sd/run") {
        Some("$SD/Run")
    } else if body.starts_with("localfs/run") {
        Some("$LocalFS/Run")
    } else if body.starts_with("macro") {
        Some("$Macro")
    } else if is_rm_macro {
        Some("$RM")
    } else if is_startup_write {
        Some("$N")
    } else if body.starts_with('j') {
        Some("$J")
    } else if body.starts_with('h') {
        Some("$H")
    } else if body == "x" || body.starts_with("x=") {
        Some("$X")
    } else if body == "c" || body.starts_with("check") {
        Some("$C")
    } else if body == "slp" || body.starts_with("system/sleep") || body.starts_with("sleep") {
        Some("$SLP")
    } else if body == "md" || body.starts_with("motor/") || body.starts_with("motors/") {
        Some("$MD")
    } else if body.starts_with("nvx") || body.starts_with("nvs/") {
        Some("$NVX")
    } else if body.starts_with("esp") {
        Some("$ESP")
    } else if body.contains('=')
        || body.starts_with("axes/")
        || body.starts_with("stepping/")
        || body.starts_with("limits/")
        || body.starts_with("config/")
        || body.starts_with("control/")
        || body.starts_with("localfs/")
        || body.starts_with("sd/")
        || body.starts_with("file/")
        || body.starts_with("mcu/")
        || body.starts_with("system/")
        || body.starts_with("startup/")
        || body.starts_with("start/")
        || body.starts_with("rst")
        || body.starts_with("bye")
    {
        Some("固件安全设置/复位指令")
    } else {
        Some("$ 系统指令")
    }
}

/// 把 G-code 文本整理为可发送的行：校验括号配对、剥离注释、丢弃空行、校验每行长度与字符集。
/// 出错时报告原文件行号（从 1 起）。不修改磁盘文件，SHA 门禁仍针对原文件。
pub fn prepare_gcode_lines(text: &str) -> Result<PreparedGcode, String> {
    let mut prepared = PreparedGcode::default();
    for (index, raw) in text.lines().enumerate() {
        // 控制字符整行检查（含注释内）：SD 脱机原样上传文件字节，注释里的单独 `\r` 会被固件当换行执行后半截，
        // `0x7F` / `0x08` 在行编辑串口上会退格；只容许行尾一个 `\r`（`\r\n` 换行已由 `lines()` 去掉）
        let body = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(pos) = body
            .bytes()
            .position(|b| b == 0x7f || (b < 0x20 && b != b'\t'))
        {
            return Err(format!(
                "G-code 第 {} 行：第 {} 列含控制字符（0x{:02X}），固件可能把它当换行或退格，拒绝发送",
                index + 1,
                pos + 1,
                body.as_bytes()[pos]
            ));
        }
        check_gcode_parentheses(raw).map_err(|e| format!("G-code 第 {} 行：{e}", index + 1))?;
        let stripped = strip_gcode_comments(raw);
        if stripped.len() != raw.trim().len() {
            prepared.comment_stripped_lines += 1;
        }
        if stripped.is_empty() {
            prepared.skipped_lines += 1;
            continue;
        }
        validate_gcode_line(&stripped).map_err(|e| format!("G-code 第 {} 行：{e}", index + 1))?;
        if let Some(cmd) = detect_forbidden_embedded_system_command(&stripped) {
            return Err(format!(
                "G-code 第 {} 行：禁止在刀路文件中内嵌系统执行指令 {cmd}",
                index + 1
            ));
        }
        if let Some(reason) = block_delete_or_percent_reason(&stripped) {
            return Err(format!("G-code 第 {} 行：{reason}，拒绝发送", index + 1));
        }
        prepared.lines.push(stripped);
    }
    Ok(prepared)
}

/// 控制器复位/重启横幅。`Grbl ` 前缀来自 `$Start/Message`（用户可改）；
/// `[MSG:INFO: Restarting]` 是 `$Bye` / `[ESP444]` 重启前的最后一行；`[VER:` 只在 `$I` 出现，
/// 未主动查询时收到即视为固件在重发启动信息。
pub fn is_reset_banner(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("Grbl ")
        || trimmed.starts_with("[VER:")
        || trimmed.starts_with("[MSG:INFO: Restarting")
}

/// 固件在 `ALARM:N` / `error:N` 之前附带的人类可读说明行。
/// FluidNC：`[MSG:INFO: ALARM: Hard limit]` 先于 `ALARM:1`；`verbose_errors` 时 `[MSG:ERR: ...]` 先于 `error:N`。
pub fn extract_device_explanation(line: &str) -> Option<String> {
    let trimmed = line.trim();
    let body = trimmed
        .strip_prefix("[MSG:INFO: ALARM:")
        .or_else(|| trimmed.strip_prefix("[MSG:ERR:"))
        .or_else(|| trimmed.strip_prefix("[MSG:FATAL:"))?;
    let text = body.trim_end_matches(']').trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

/// SD 脱机作业进度字段。
#[derive(Debug, Clone, PartialEq)]
pub enum SdProgress {
    /// `SD:45.50,/sd/job.gcode`
    Running { percent: f64, path: String },
    /// 作业读完后的 `SD: job.gcode: Sent`（无逗号，含空格）
    Sent { name: String },
    /// 无法解析但存在 `SD:` 字段
    Unknown(String),
}

/// 状态报告分类，覆盖 FluidNC `state_name()` 全部取值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineActivity {
    Idle,
    /// `Run` / `Jog` / `Home` / `Starting`：正在动作，等待即可
    Busy,
    /// `Hold:0` / `Hold:1`
    Held,
    /// `Door:0..3`
    DoorOpen,
    Alarm,
    Sleep,
    Check,
    Unknown,
}

/// 解析后的 `<...>` 实时状态报告。
#[derive(Debug, Clone, PartialEq)]
pub struct StatusReport {
    pub state: String,
    pub activity: MachineActivity,
    /// `Pn:` 字段原文（如 `XYE`），无则为空
    pub pins: String,
    pub sd: Option<SdProgress>,
    /// `Bf:` 第二个数：串口/网络接收缓冲剩余字节
    pub rx_buffer_free: Option<usize>,
    /// `Bf:` 第一个数：规划器剩余块数
    pub planner_free: Option<usize>,
    /// `MPos:x,y,z` 机床坐标（mm）
    pub mpos: Option<(f64, f64, f64)>,
    /// `WPos:x,y,z` 工件坐标（mm）
    pub wpos: Option<(f64, f64, f64)>,
    /// `WCO:x,y,z` 工件坐标偏移（mm）
    pub wco: Option<(f64, f64, f64)>,
    /// `FS:feed,spindle` 或 `F:feed` 中的当前进给速度（mm/min）
    pub feed_rate: Option<f64>,
    /// `FS:feed,spindle` 中的当前激光功率 S 标尺值
    pub spindle_speed: Option<f64>,
    /// `Ov:feed,rapid,spindle` 当前倍率百分比（如 `(100, 100, 90)`）
    pub overrides: Option<(u32, u32, u32)>,
    /// `Ln:N` 当前正在执行的行号（`use_line_numbers: true` 时报告）
    pub line_number: Option<usize>,
    pub raw: String,
}

impl StatusReport {
    /// 会阻止解锁 / 回零 / 加工的引脚：`E` 急停、`F` 故障、`D` 门开。
    pub fn blocking_pins(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.pins.contains('E') {
            out.push("急停按钮 (E)");
        }
        if self.pins.contains('F') {
            out.push("故障输入 (F)");
        }
        if self.pins.contains('D') {
            out.push("安全门 (D)");
        }
        out
    }

    pub fn has_sd_job(&self) -> bool {
        matches!(
            self.sd,
            Some(SdProgress::Running { .. }) | Some(SdProgress::Unknown(_))
        )
    }

    /// 机器处于正在运动、暂停保持、安全门打开或 SD 脱机加工中（另一台设备接入时应跳过 `$$`/`$CD` 顺序握手以免打扰）。
    pub fn is_busy_or_held(&self) -> bool {
        matches!(
            self.activity,
            MachineActivity::Busy | MachineActivity::Held | MachineActivity::DoorOpen
        ) || self.has_sd_job()
    }

    /// 机器非空闲（含 `Run`/`Jog`/`Home`/`Hold`/`Door`/`Alarm`/`Sleep`/`Check` 或正在跑 SD 脱机任务）。
    pub fn is_non_idle_activity(&self) -> bool {
        self.activity != MachineActivity::Idle || self.has_sd_job()
    }

    pub fn describe_activity_zh(&self) -> String {
        if let Some(SdProgress::Running { percent, .. }) = &self.sd {
            return format!("正在执行 SD 脱机加工 ({percent:.0}%)");
        }
        match self.state.as_str() {
            "Run" => "正在加工".to_string(),
            "Jog" => "正在点动移头".to_string(),
            "Home" => "正在回零".to_string(),
            "Starting" => "正在启动".to_string(),
            s if s.starts_with("Hold") => "已暂停保持".to_string(),
            s if s.starts_with("Door") => "安全门已打开".to_string(),
            "Alarm" => "处于报警锁定".to_string(),
            "Check" => "处于校验模式".to_string(),
            "Sleep" => "处于休眠状态".to_string(),
            "Idle" if self.has_sd_job() => "正在执行 SD 脱机加工".to_string(),
            "Idle" => "空闲就绪".to_string(),
            other => format!("状态 {other}"),
        }
    }
}

fn parse_xyz_triplet(raw: &str) -> Option<(f64, f64, f64)> {
    let mut parts = raw.split(',');
    let x = parts.next()?.trim().parse::<f64>().ok()?;
    let y = parts.next()?.trim().parse::<f64>().ok()?;
    let z = parts
        .next()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .unwrap_or(0.0);
    (x.is_finite() && y.is_finite() && z.is_finite()).then_some((x, y, z))
}

/// 解析 `<State|MPos:..|Bf:15,1200|Pn:XE|SD:12.50,/sd/a.nc>`；非状态报告返回 `None`。
pub fn parse_status_report(line: &str) -> Option<StatusReport> {
    let inner = line.trim().strip_prefix('<')?.strip_suffix('>')?;
    let mut fields = inner.split('|');
    let state = fields.next().unwrap_or("").trim().to_string();
    let activity = match state.as_str() {
        "Idle" => MachineActivity::Idle,
        "Run" | "Jog" | "Home" | "Starting" => MachineActivity::Busy,
        "Alarm" => MachineActivity::Alarm,
        "Sleep" => MachineActivity::Sleep,
        "Check" => MachineActivity::Check,
        s if s.starts_with("Hold") => MachineActivity::Held,
        s if s.starts_with("Door") => MachineActivity::DoorOpen,
        _ => MachineActivity::Unknown,
    };
    let mut report = StatusReport {
        state,
        activity,
        pins: String::new(),
        sd: None,
        rx_buffer_free: None,
        planner_free: None,
        mpos: None,
        wpos: None,
        wco: None,
        feed_rate: None,
        spindle_speed: None,
        overrides: None,
        line_number: None,
        raw: line.trim().to_string(),
    };
    for field in fields {
        if let Some(pins) = field.strip_prefix("Pn:") {
            report.pins = pins.trim().to_string();
        } else if let Some(ln) = field.strip_prefix("Ln:") {
            report.line_number = ln.trim().parse::<usize>().ok().filter(|n| *n > 0);
        } else if let Some(mpos) = field.strip_prefix("MPos:") {
            report.mpos = parse_xyz_triplet(mpos);
        } else if let Some(wpos) = field.strip_prefix("WPos:") {
            report.wpos = parse_xyz_triplet(wpos);
        } else if let Some(wco) = field.strip_prefix("WCO:") {
            report.wco = parse_xyz_triplet(wco);
        } else if let Some(fs) = field.strip_prefix("FS:") {
            let mut parts = fs.split(',');
            report.feed_rate = parts
                .next()
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v >= 0.0);
            report.spindle_speed = parts
                .next()
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v >= 0.0);
        } else if let Some(f_only) = field.strip_prefix("F:") {
            report.feed_rate = f_only
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v >= 0.0);
        } else if let Some(ov) = field.strip_prefix("Ov:") {
            let mut parts = ov.split(',');
            if let (Some(f), Some(r), Some(s)) = (
                parts.next().and_then(|v| v.trim().parse::<u32>().ok()),
                parts.next().and_then(|v| v.trim().parse::<u32>().ok()),
                parts.next().and_then(|v| v.trim().parse::<u32>().ok()),
            ) {
                report.overrides = Some((f, r, s));
            }
        } else if let Some(bf) = field.strip_prefix("Bf:") {
            let mut parts = bf.split(',');
            report.planner_free = parts.next().and_then(|v| v.trim().parse().ok());
            report.rx_buffer_free = parts.next().and_then(|v| v.trim().parse().ok());
        } else if let Some(sd) = field.strip_prefix("SD:") {
            let sd = sd.trim();
            report.sd = Some(if let Some((pct, path)) = sd.split_once(',') {
                match pct.trim().parse::<f64>() {
                    Ok(percent) => SdProgress::Running {
                        percent,
                        path: path.trim().to_string(),
                    },
                    Err(_) => SdProgress::Unknown(sd.to_string()),
                }
            } else if let Some(name) = sd.strip_suffix(": Sent") {
                SdProgress::Sent {
                    name: name.trim().to_string(),
                }
            } else {
                SdProgress::Unknown(sd.to_string())
            });
        }
    }
    Some(report)
}

/// 解析 FluidNC YAML 配置文本，提取机械行程与外设引脚能力
/// 2026-11-09：FluidNC 的 `Laser.off_on_alarm` 默认关（`Spindle.h`），报警时固件不主动关激光；
/// M3 恒功率模式下停在原地也可能继续出光。配置了激光段却没开时给出提醒（只提醒，不拦截）。
pub fn laser_off_on_alarm_warning(features: &MachineFeatures) -> Option<&'static str> {
    (features.has_laser && features.laser_off_on_alarm != Some(true)).then_some(
        "config.yaml 的 Laser 段没有开启 off_on_alarm：报警时固件不会主动关激光，建议加上 off_on_alarm: true 后重启控制器",
    )
}

fn parse_yaml_bool(val: &str) -> Option<bool> {
    if val.eq_ignore_ascii_case("true") {
        Some(true)
    } else if val.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

pub fn parse_fluidnc_yaml(yaml: &str) -> (MachineLimits, MachineFeatures) {
    let mut limits = MachineLimits::default();
    let mut features = MachineFeatures::default();
    let mut current_section = "";
    let mut current_axis = "";
    let mut axis_indent = 0usize;
    let mut current_axis_sub = "";
    let mut axis_sub_indent = 0usize;
    let mut top_soft_limits: Option<bool> = None;
    let mut saw_coolant_section = false;
    let mut flood_wired = false;
    let mut mist_wired = false;

    for line in yaml.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with('[')
            || trimmed.starts_with('<')
        {
            continue;
        }
        let indent = line.chars().take_while(|c| c.is_whitespace()).count();
        if indent == 0 && trimmed.ends_with(':') {
            current_section = trimmed.trim_end_matches(':').trim();
            current_axis = "";
            current_axis_sub = "";
            features.has_laser |= current_section.eq_ignore_ascii_case("laser");
            saw_coolant_section |= current_section.eq_ignore_ascii_case("coolant");
            continue;
        }
        if current_section == "axes" && trimmed.ends_with(':') {
            let raw_name = trimmed.trim_end_matches(':').trim();
            let axis_key = (indent <= 4)
                .then(|| match raw_name.to_ascii_lowercase().as_str() {
                    "x" => Some("x"),
                    "y" => Some("y"),
                    "z" => Some("z"),
                    "a" => Some("a"),
                    "b" => Some("b"),
                    "c" => Some("c"),
                    _ => None,
                })
                .flatten();
            if let Some(axis) = axis_key {
                if !features.axes.iter().any(|existing| existing == axis) {
                    features.axes.push(axis.to_string());
                }
                current_axis = axis;
                axis_indent = indent;
                current_axis_sub = "";
                axis_sub_indent = 0;
            } else if !current_axis.is_empty() && indent > axis_indent {
                if raw_name.eq_ignore_ascii_case("homing") {
                    current_axis_sub = "homing";
                    axis_sub_indent = indent;
                    match current_axis {
                        "x" => {
                            features.x_homing.get_or_insert_with(AxisHoming::default);
                        }
                        "y" => {
                            features.y_homing.get_or_insert_with(AxisHoming::default);
                        }
                        "z" => {
                            features.z_homing.get_or_insert_with(AxisHoming::default);
                        }
                        _ => {}
                    }
                } else if current_axis_sub.is_empty() || indent <= axis_sub_indent {
                    current_axis_sub = "other";
                    axis_sub_indent = indent;
                }
            } else if indent <= 2 || indent <= axis_indent {
                current_axis = "";
                current_axis_sub = "";
            }
            continue;
        }

        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            let clean_val = val
                .split('#')
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches(['"', '\'']);
            if current_section == "axes"
                && !current_axis.is_empty()
                && !current_axis_sub.is_empty()
                && indent <= axis_sub_indent
            {
                current_axis_sub = "";
            }
            let pin_wired = !clean_val.is_empty() && !clean_val.eq_ignore_ascii_case("no_pin");
            if current_section.eq_ignore_ascii_case("coolant") && indent > 0 {
                match key {
                    "flood_pin" => flood_wired |= pin_wired,
                    "mist_pin" => mist_wired |= pin_wired,
                    _ => {}
                }
                continue;
            }
            if current_section == "macros" {
                let has_body = !val.is_empty() && val != "\"\"" && val != "''";
                match key {
                    "after_unlock" => features.has_after_unlock_macro = has_body,
                    "after_homing" => features.has_after_homing_macro = has_body,
                    "after_reset" => features.has_after_reset_macro = has_body,
                    _ => {}
                }
                continue;
            }
            if current_section == "control" && matches!(key, "estop_pin" | "fault_pin") {
                features.has_estop_or_fault_pin |= pin_wired;
                continue;
            }
            if current_section == "start" && key == "must_home" {
                features.must_home = val.eq_ignore_ascii_case("true");
                continue;
            }
            if current_section.eq_ignore_ascii_case("laser") && key == "off_on_alarm" {
                features.laser_off_on_alarm = Some(val.eq_ignore_ascii_case("true"));
                continue;
            }
            if indent == 0 {
                match key {
                    "planner_blocks" => features.planner_blocks = val.parse().ok(),
                    "use_line_numbers" => {
                        features.use_line_numbers = val.eq_ignore_ascii_case("true")
                    }
                    "verbose_errors" => {
                        features.verbose_errors = val.eq_ignore_ascii_case("true");
                        features.verbose_errors_disabled = val.eq_ignore_ascii_case("false");
                    }
                    "soft_limits" => top_soft_limits = parse_yaml_bool(val),
                    _ => {}
                }
            }
            if current_section == "axes" && current_axis_sub == "homing" {
                let target = match current_axis {
                    "x" => features.x_homing.as_mut(),
                    "y" => features.y_homing.as_mut(),
                    "z" => features.z_homing.as_mut(),
                    _ => None,
                };
                if let Some(homing) = target {
                    match key {
                        "cycle" => homing.cycle = val.parse::<i32>().ok(),
                        "mpos_mm" => {
                            homing.mpos_mm = val.parse::<f64>().ok().filter(|n| n.is_finite())
                        }
                        "positive_direction" => homing.positive_direction = parse_yaml_bool(val),
                        _ => {}
                    }
                }
                continue;
            }
            if current_section == "axes" && current_axis_sub.is_empty() && key == "soft_limits" {
                if let Some(enabled) = parse_yaml_bool(val) {
                    match current_axis {
                        "x" => features.x_soft_limits = Some(enabled),
                        "y" => features.y_soft_limits = Some(enabled),
                        _ => {}
                    }
                }
                continue;
            }
            let positive = || {
                val.parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v > 0.0)
            };
            if key == "max_rate_mm_per_min" || key == "acceleration_mm_per_sec2" {
                let rate = key == "max_rate_mm_per_min";
                match (current_axis, rate) {
                    ("x", true) => limits.x_max_rate_mm_per_min = positive(),
                    ("y", true) => limits.y_max_rate_mm_per_min = positive(),
                    ("x", false) => limits.x_accel_mm_s2 = positive(),
                    ("y", false) => limits.y_accel_mm_s2 = positive(),
                    _ => {}
                }
                continue;
            }
            if key == "junction_deviation_mm" {
                limits.junction_deviation_mm = positive();
                continue;
            }
            if key == "max_travel_mm" {
                if let Some(num) = positive() {
                    match current_axis {
                        "x" => limits.x_travel_mm = Some(num),
                        "y" => limits.y_travel_mm = Some(num),
                        "z" => limits.z_travel_mm = Some(num),
                        _ => {}
                    }
                }
            } else if key == "speed_map" {
                let cleaned = clean_val.trim();
                if !cleaned.is_empty() {
                    features.speed_map = Some(cleaned.to_string());
                }
            } else if (key.contains("door") || key == "safety_door_pin") && pin_wired {
                features.has_door = true;
            }
        }
    }

    features.air_assist = if flood_wired {
        AirAssistCapability::Present {
            command: AirAssistCommand::M8,
        }
    } else if mist_wired {
        AirAssistCapability::Present {
            command: AirAssistCommand::M7,
        }
    } else if saw_coolant_section {
        AirAssistCapability::Absent
    } else {
        AirAssistCapability::Unknown
    };

    let has_x = features.axes.iter().any(|a| a == "x");
    let has_y = features.axes.iter().any(|a| a == "y");
    limits.soft_limits_enabled =
        if features.x_soft_limits == Some(false) || features.y_soft_limits == Some(false) {
            Some(false)
        } else if (has_x || has_y)
            && (!has_x || features.x_soft_limits == Some(true))
            && (!has_y || features.y_soft_limits == Some(true))
        {
            Some(true)
        } else {
            top_soft_limits
        };

    let axis_homed =
        |h: &Option<AxisHoming>| h.as_ref().is_some_and(|cfg| cfg.cycle.unwrap_or(1) > 0);
    limits.homing_enabled = if axis_homed(&features.x_homing)
        || axis_homed(&features.y_homing)
        || axis_homed(&features.z_homing)
    {
        Some(true)
    } else if !features.axes.is_empty() {
        Some(false)
    } else {
        None
    };

    (limits, features)
}

/// 从标准 GRBL $$ 设置行中提取 X/Y 行程（$130 为 X 行程，$131 为 Y 行程），
/// `$110/$111` 最大速度、`$120/$121` 加速度、`$11` 转角偏差（2026-11-16），
/// 以及 `$20` 软限位、`$22` 回零开关、`$23` 回零方向掩码（2026-11-26 r66）
pub fn parse_grbl_settings_limits(settings: &[String]) -> MachineLimits {
    let mut limits = MachineLimits::default();
    for line in settings {
        let positive = |prefix: &str| {
            line.strip_prefix(prefix)
                .and_then(|val| val.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v > 0.0)
        };
        let flag_01 = |raw: &str| match raw.trim() {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        };
        for (prefix, slot) in [
            ("$110=", &mut limits.x_max_rate_mm_per_min),
            ("$111=", &mut limits.y_max_rate_mm_per_min),
            ("$120=", &mut limits.x_accel_mm_s2),
            ("$121=", &mut limits.y_accel_mm_s2),
            ("$11=", &mut limits.junction_deviation_mm),
        ] {
            if line.starts_with(prefix) {
                *slot = positive(prefix);
            }
        }
        if let Some(val) = line.strip_prefix("$20=") {
            limits.soft_limits_enabled = flag_01(val);
        } else if let Some(val) = line.strip_prefix("$22=") {
            limits.homing_enabled = flag_01(val);
        } else if let Some(val) = line.strip_prefix("$23=") {
            limits.homing_dir_mask = val.trim().parse::<u8>().ok();
        } else if let Some(val) = line.strip_prefix("$130=") {
            limits.x_travel_mm = val
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0);
        } else if let Some(val) = line.strip_prefix("$131=") {
            limits.y_travel_mm = val
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0);
        } else if let Some(val) = line.strip_prefix("$132=") {
            limits.z_travel_mm = val
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0);
        }
    }
    limits
}

/// 从 GRBL `$$` 设置行中提取 `$30`（最大主轴/激光功率 S 上限），未报或非正数返回 `None`。
pub fn parse_grbl_spindle_max(settings: &[String]) -> Option<f64> {
    settings.iter().rev().find_map(|line| {
        line.trim()
            .strip_prefix("$30=")
            .and_then(|val| val.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
    })
}

/// 从 GRBL `$$` 设置行中提取 `$32`（激光模式开关），仅 `1` / `0` 有效，其余返回 `None`。
pub fn parse_grbl_laser_mode(settings: &[String]) -> Option<bool> {
    settings
        .iter()
        .rev()
        .find_map(|line| match line.trim().strip_prefix("$32=")?.trim() {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_fluidnc_yaml_and_grbl_limits_extract_limits_and_features() {
        let yaml = r#"
axes:
  x:
    steps_per_mm: 80.000
    max_rate_mm_per_min: 6000.000
    acceleration_mm_per_sec2: 800.000
    max_travel_mm: 300.000
    homing:
      cycle: 2
    motor0:
      limit_neg_pin: gpio.17
  y:
    steps_per_mm: 80.000
    acceleration_mm_per_sec2: 600.000
    max_travel_mm: 200.000
  z:
    max_travel_mm: 50.000
laser:
  speed_map: 0=0% 1000=100%
coolant:
  flood_pin: gpio.22
control:
  safety_door_pin: gpio.35
"#;
        let (limits, features) = parse_fluidnc_yaml(yaml);
        assert_eq!(limits.x_travel_mm, Some(300.0));
        assert_eq!(limits.y_travel_mm, Some(200.0));
        assert_eq!(limits.z_travel_mm, Some(50.0));
        assert_eq!(limits.x_max_rate_mm_per_min, Some(6000.0));
        assert_eq!(limits.x_accel_mm_s2, Some(800.0));
        assert_eq!(limits.y_accel_mm_s2, Some(600.0));
        assert_eq!(features.axes, vec!["x", "y", "z"]);
        assert_eq!(features.speed_map.as_deref(), Some("0=0% 1000=100%"));
        assert_eq!(
            features.air_assist,
            AirAssistCapability::Present {
                command: AirAssistCommand::M8,
            }
        );
        assert!(features.has_door);

        let two_axis_yaml = "axes:\n  x:\n    motor0:\n      limit_neg_pin: gpio.17\n  y:\n    homing:\n      cycle: 1\n";
        let (_, two_axis_features) = parse_fluidnc_yaml(two_axis_yaml);
        assert_eq!(two_axis_features.axes, vec!["x", "y"]);
        assert_eq!(
            two_axis_features.air_assist,
            AirAssistCapability::Unknown,
            "未读到 coolant 段时必须按 Unknown 处理，不猜 Absent"
        );

        let (_, mist_features) =
            parse_fluidnc_yaml("coolant:\n  mist_pin: gpio.23:high\n  flood_pin: NO_PIN\n");
        assert_eq!(
            mist_features.air_assist,
            AirAssistCapability::Present {
                command: AirAssistCommand::M7,
            }
        );
        let (_, both_features) =
            parse_fluidnc_yaml("coolant:\n  mist_pin: gpio.23\n  flood_pin: gpio.22\n");
        assert_eq!(
            both_features.air_assist,
            AirAssistCapability::Present {
                command: AirAssistCommand::M8,
            }
        );
        let (_, nopin_features) =
            parse_fluidnc_yaml("coolant:\n  flood_pin: NO_PIN # unused\n  mist_pin: NO_PIN\n");
        assert_eq!(nopin_features.air_assist, AirAssistCapability::Absent);
        let (_, empty_coolant_features) = parse_fluidnc_yaml("coolant:\n  delay_ms: 0\n");
        assert_eq!(
            empty_coolant_features.air_assist,
            AirAssistCapability::Absent
        );
        let (_, msg_only_features) =
            parse_fluidnc_yaml("[MSG:INFO: FluidNC v4.1]\n[MSG:DBG: foo: bar]\n");
        assert_eq!(
            msg_only_features.air_assist,
            AirAssistCapability::Unknown,
            "[MSG:...] 说明行绝不能被误判为 Absent"
        );
        let (_, heuristic_rejected) = parse_fluidnc_yaml(
            "user_outputs:\n  air_assist_pin: gpio.22\n  flood_pin: gpio.23\n  mist_pin: gpio.25\n",
        );
        assert_eq!(
            heuristic_rejected.air_assist,
            AirAssistCapability::Unknown,
            "非 coolant 段的 flood_pin/mist_pin 或自定义 air_assist 键不得猜测为气泵能力"
        );
        let (_, coolant_air_key_ignored) =
            parse_fluidnc_yaml("coolant:\n  air_assist_pin: gpio.22\n  flood_pin: NO_PIN\n");
        assert_eq!(
            coolant_air_key_ignored.air_assist,
            AirAssistCapability::Absent,
            "coolant 段只认官方 flood_pin / mist_pin"
        );
        let (_, empty_features) = parse_fluidnc_yaml("   \n# comment only\n");
        assert_eq!(empty_features.air_assist, AirAssistCapability::Unknown);

        let grbl_settings = vec![
            "$130=280.000".to_string(),
            "$131=180.000".to_string(),
            "$132=45.000".to_string(),
            "$11=0.010".to_string(),
            "$110=5000.000".to_string(),
            "$111=4000.000".to_string(),
            "$120=1500.000".to_string(),
            "$121=1200.000".to_string(),
            "$1=25".to_string(),
        ];
        let grbl_limits = parse_grbl_settings_limits(&grbl_settings);
        assert_eq!(grbl_limits.x_max_rate_mm_per_min, Some(5000.0));
        assert_eq!(grbl_limits.y_max_rate_mm_per_min, Some(4000.0));
        assert_eq!(grbl_limits.x_accel_mm_s2, Some(1500.0));
        assert_eq!(grbl_limits.y_accel_mm_s2, Some(1200.0));
        assert_eq!(grbl_limits.junction_deviation_mm, Some(0.01));
        assert_eq!(grbl_limits.x_travel_mm, Some(280.0));
        assert_eq!(grbl_limits.y_travel_mm, Some(180.0));
        assert_eq!(grbl_limits.z_travel_mm, Some(45.0));
    }

    #[test]
    fn parse_grbl_and_fluidnc_soft_limits_and_homing_settings() {
        let grbl_on = parse_grbl_settings_limits(&[
            "$20=1".to_string(),
            "$22=1".to_string(),
            "$23=3".to_string(),
        ]);
        assert_eq!(grbl_on.soft_limits_enabled, Some(true));
        assert_eq!(grbl_on.homing_enabled, Some(true));
        assert_eq!(grbl_on.homing_dir_mask, Some(3));

        let grbl_off = parse_grbl_settings_limits(&[
            "$20=0".to_string(),
            "$22=0".to_string(),
            "$23=0".to_string(),
        ]);
        assert_eq!(grbl_off.soft_limits_enabled, Some(false));
        assert_eq!(grbl_off.homing_enabled, Some(false));
        assert_eq!(grbl_off.homing_dir_mask, Some(0));

        let fluid_yaml = r#"
axes:
  x:
    max_travel_mm: 300.0
    soft_limits: true
    homing:
      cycle: 2
      mpos_mm: 0.0
      positive_direction: true
    motor0:
      limit_pos_pin: gpio.17
  y:
    max_travel_mm: 200.0
    soft_limits: false
    homing:
      cycle: 1
      mpos_mm: -200.0
      positive_direction: false
"#;
        let (limits, features) = parse_fluidnc_yaml(fluid_yaml);
        assert_eq!(
            limits.soft_limits_enabled,
            Some(false),
            "任一 X/Y 轴关闭软限位即视为未开启"
        );
        assert_eq!(limits.homing_enabled, Some(true));
        assert_eq!(
            features.x_homing,
            Some(AxisHoming {
                cycle: Some(2),
                mpos_mm: Some(0.0),
                positive_direction: Some(true),
            })
        );
        assert_eq!(
            features.y_homing,
            Some(AxisHoming {
                cycle: Some(1),
                mpos_mm: Some(-200.0),
                positive_direction: Some(false),
            })
        );

        let no_homing_yaml = "axes:\n  x:\n    max_travel_mm: 100.0\n    soft_limits: true\n  y:\n    max_travel_mm: 100.0\n    soft_limits: true\n";
        let (no_home_limits, _) = parse_fluidnc_yaml(no_homing_yaml);
        assert_eq!(no_home_limits.soft_limits_enabled, Some(true));
        assert_eq!(no_home_limits.homing_enabled, Some(false));
    }

    /// 2026-11-09：FluidNC `Laser.off_on_alarm` 默认 false，配置了激光段却没开时握手摘要给出提醒。
    #[test]
    fn laser_off_on_alarm_is_read_from_config_and_warned_when_off() {
        let missing = "Laser:\n  pwm_hz: 5000\n  speed_map: 0=0% 1000=100%\n";
        let (_, features) = parse_fluidnc_yaml(missing);
        assert!(features.has_laser);
        assert_eq!(features.laser_off_on_alarm, None);
        assert!(
            laser_off_on_alarm_warning(&features)
                .unwrap()
                .contains("off_on_alarm: true")
        );

        let off = "laser:\n  off_on_alarm: false\n";
        let (_, features) = parse_fluidnc_yaml(off);
        assert_eq!(features.laser_off_on_alarm, Some(false), "段名大小写都认");
        assert!(laser_off_on_alarm_warning(&features).is_some());

        let on = "Laser:\n  off_on_alarm: true\n";
        let (_, features) = parse_fluidnc_yaml(on);
        assert_eq!(features.laser_off_on_alarm, Some(true));
        assert!(laser_off_on_alarm_warning(&features).is_none());

        let (_, features) =
            parse_fluidnc_yaml("verbose_errors: false\nPWM:\n  output_pin: gpio.17\n");
        assert!(
            features.verbose_errors_disabled,
            "明确关掉 verbose_errors 要提醒"
        );
        let (_, features) = parse_fluidnc_yaml("Laser:\n  off_on_alarm: true\n");
        assert!(
            !features.verbose_errors_disabled,
            "没写这一项按固件默认（开）处理，不提醒"
        );
        let (_, features) = parse_fluidnc_yaml("PWM:\n  output_pin: gpio.17\n");
        assert!(!features.has_laser);
        assert!(
            laser_off_on_alarm_warning(&features).is_none(),
            "不是激光主轴不提醒"
        );
    }

    // -----------------------------------------------------------------------
    // FluidNC 适配：状态词 / 引脚 / 行长 / 注释 / SD 完成串 / 说明行 / $10 窗口 / $CD / $RI
    // -----------------------------------------------------------------------

    #[test]
    fn status_report_parser_covers_fluidnc_states_pins_buffer_and_sd() {
        let r =
            parse_status_report("<Home|MPos:0,0,0|Bf:15,1200|Pn:XE|SD:12.50,/sd/a.nc>").unwrap();
        assert_eq!(r.activity, MachineActivity::Busy);
        assert_eq!(r.pins, "XE");
        assert_eq!(r.blocking_pins(), vec!["急停按钮 (E)"]);
        assert_eq!(r.planner_free, Some(15));
        assert_eq!(r.rx_buffer_free, Some(1200));
        assert_eq!(
            r.sd,
            Some(SdProgress::Running {
                percent: 12.5,
                path: "/sd/a.nc".into()
            })
        );
        assert!(r.has_sd_job());

        let sent = parse_status_report("<Idle|MPos:0,0,0|SD: a.nc: Sent>").unwrap();
        assert_eq!(
            sent.sd,
            Some(SdProgress::Sent {
                name: "a.nc".into()
            })
        );
        assert!(!sent.has_sd_job(), "Sent 不是运行中");

        for (line, act) in [
            ("<Idle>", MachineActivity::Idle),
            ("<Run>", MachineActivity::Busy),
            ("<Jog>", MachineActivity::Busy),
            ("<Starting>", MachineActivity::Busy),
            ("<Hold:0>", MachineActivity::Held),
            ("<Hold:1>", MachineActivity::Held),
            ("<Door:1>", MachineActivity::DoorOpen),
            ("<Alarm>", MachineActivity::Alarm),
            ("<Sleep>", MachineActivity::Sleep),
            ("<Check>", MachineActivity::Check),
        ] {
            assert_eq!(parse_status_report(line).unwrap().activity, act, "{line}");
        }
        assert!(parse_status_report("ok").is_none());
        assert!(parse_status_report("[MSG:INFO: x]").is_none());

        let live = parse_status_report(
            "<Run|MPos:42.500,18.250,0.000|WCO:10.000,5.000,0.000|FS:1200,850|Ov:100,100,90>",
        )
        .unwrap();
        assert_eq!(live.mpos, Some((42.5, 18.25, 0.0)));
        assert_eq!(live.wco, Some((10.0, 5.0, 0.0)));
        assert_eq!(live.feed_rate, Some(1200.0));
        assert_eq!(live.spindle_speed, Some(850.0));
        assert_eq!(live.overrides, Some((100, 100, 90)));
        assert!(live.is_busy_or_held());
        assert!(live.is_non_idle_activity());
        assert_eq!(live.describe_activity_zh(), "正在加工");
    }

    #[test]
    fn fluidnc_yaml_exposes_macros_estop_and_planner_fields() {
        let yaml = "control:\n  estop_pin: gpio.4:low\n  fault_pin: NO_PIN\nmacros:\n  after_unlock: G0 X0 Y0\n  after_homing:\n  after_reset: \"\"\nstart:\n  must_home: true\nplanner_blocks: 32\nuse_line_numbers: true\nverbose_errors: true\n";
        let (_, f) = parse_fluidnc_yaml(yaml);
        assert!(f.has_estop_or_fault_pin);
        assert!(f.has_after_unlock_macro);
        assert!(!f.has_after_homing_macro);
        assert!(!f.has_after_reset_macro);
        assert!(f.must_home);
        assert_eq!(f.planner_blocks, Some(32));
        assert!(f.use_line_numbers && f.verbose_errors);
    }

    #[test]
    fn speed_map_strips_surrounding_quotes_and_trailing_comments() {
        let (_, dbl) = parse_fluidnc_yaml(
            "Laser:\n  pwm_hz: 5000\n  speed_map: \"0=0.00% 1000=100.00%\" # FluidNC default\n",
        );
        assert_eq!(dbl.speed_map.as_deref(), Some("0=0.00% 1000=100.00%"));

        let (_, sgl) = parse_fluidnc_yaml("Laser:\n  speed_map: '0=0.0% 500=50.0% 1000=100.0%'\n");
        assert_eq!(
            sgl.speed_map.as_deref(),
            Some("0=0.0% 500=50.0% 1000=100.0%")
        );

        let (_, empty) = parse_fluidnc_yaml("Laser:\n  speed_map: \"\"\n");
        assert_eq!(empty.speed_map, None);
    }
}
