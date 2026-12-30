//! 激光真机空跑模式（LB2 / LC，2026-11-28 用户决定）：
//!
//! 在发送预检与最底层传输出口（[`DryRunTransport`]）强制执行两条硬约束，前端、脚本、MCP、语音、工作台均无法绕过：
//! 1. **不出光**：所有 `S` 字（含 `M3`/`M4` 后、`G1`/`G2`/`G3` 内、单独 `S` 字及紧凑写法）改写为 `S0`，
//!    不带 `S` 的 `M3`/`M4` 补 `S0`，任务开头补 `G21 G94 G1 M5 S0 F<折算上限>`；
//! 2. **慢速上限**：所有 `F` 值钳在折算上限内，`G0` 改写为 `G1 F<折算上限> S0`；裸 `G53` 与复位后首条无模态坐标行补 `G1 F<折算上限> S0`；
//!    禁止会绕过 `F` 限速的 `G28`/`G30`（回预存位置，按快速速度运动；`G28.1`/`G30.1` 仅存位置不运动，放行）、
//!    `G93`（反时间进给模式）、`G20`（英制单位，25.4× 放大速度）以及外部文件里的固件脚本/宏执行指令
//!    （`$LocalFS/Run`、`$Macro`、`$RM`、`$N0=`/`$N1=`、外部 `$SD/Run`）。
//!    `$H` 回零按固件自设回零速度执行，保持放行。
//!
//! 关于实时进给倍率（0x90–0x94，GRBL/FluidNC 最高 200%）：
//! 实时倍率字节照常放行（便于 L2 空跑验证实时倍率链路），因此下发到控制器的 `F` 上限按最大进给倍率
//! 200% 折半（`effective_max_feed = max_feed_mm_min / 2`），确保即使控制器此前残留或运行中调至
//! 200% 进给倍率，物理进给速度仍严格不超过用户设定的 `dry_run_max_feed_mm_min`。
//! 急停（`0x18`）、`!`、`~`、`?` 与裸急停句柄不受任何影响。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{DeviceTransport, RealtimeCommand};

/// 默认空跑速度上限（mm/min）。
pub const DRY_RUN_DEFAULT_MAX_FEED_MM_MIN: u32 = 2000;
/// 允许配置的最低空跑速度上限（mm/min）。
pub const DRY_RUN_MIN_FEED_MM_MIN: u32 = 300;
/// 允许配置的最高空跑速度上限（mm/min）。
pub const DRY_RUN_MAX_FEED_MM_MIN: u32 = 5000;
/// 空跑开关开启后的自动关闭时长（60 分钟）。
pub const DRY_RUN_TTL_SECS: u64 = 60 * 60;
/// GRBL / FluidNC 进给倍率最高 200%：下发 `F` 按 2 折算，保证 200% 倍率下实际速度仍不超上限。
pub const DRY_RUN_FEED_OVERRIDE_DIVISOR: u32 = 2;

/// 校验空跑速度上限是否在允许区间 `300..=5000` 内。
pub fn validate_dry_run_max_feed(value: u32) -> Result<u32, String> {
    if (DRY_RUN_MIN_FEED_MM_MIN..=DRY_RUN_MAX_FEED_MM_MIN).contains(&value) {
        Ok(value)
    } else {
        Err(format!(
            "空跑速度上限必须在 {DRY_RUN_MIN_FEED_MM_MIN} ~ {DRY_RUN_MAX_FEED_MM_MIN} mm/min 之间，收到 {value}"
        ))
    }
}

/// 空跑模式下被禁止的指令类别（会绕过 `F` 限速或主机侧改写）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DryRunBlockedKind {
    /// `G28` / `G30` 回预存位置（按固件最大快速速度移动，不受 `F` 约束；`G28.1`/`G30.1` 放行）
    RapidHome,
    /// `G93` 反时间进给模式或 `G20` 英制单位（会使 `F` 脱离 `mm/min` 限速上限）
    SpeedModeBypass,
    /// 外部 G-code 直接调用固件本地/SD 文件或宏执行（`$SD/Run`、`$LocalFS/Run`、`$Macro`、`$RM`、`$N0=`/`$N1=`）
    FirmwareExecBypass,
}

/// 空跑拦截命中明细（供发送预检报错与传输层兜底日志共用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DryRunBlockedCommand {
    pub kind: DryRunBlockedKind,
    /// 规范化的指令名，如 `"G28"`、`"G30"`、`"G93"`、`"G20"`、`"$LocalFS/Run"`
    pub code: &'static str,
    /// 整文件预检时的 1-based 行号；传输层单行兜底时为 `None`
    pub line_number: Option<usize>,
    /// 触发拦截的原始行（已去首尾空白）
    pub original_line: String,
}

impl DryRunBlockedCommand {
    pub fn error_code(&self) -> &'static str {
        match self.kind {
            DryRunBlockedKind::RapidHome => "dry_run_rapid_home_blocked",
            DryRunBlockedKind::SpeedModeBypass => "dry_run_speed_mode_blocked",
            DryRunBlockedKind::FirmwareExecBypass => "dry_run_firmware_exec_blocked",
        }
    }

    pub fn user_message(&self) -> String {
        let base = match self.kind {
            DryRunBlockedKind::RapidHome => {
                "空跑模式下不支持 G28 / G30（会按机器最快速度移动），请去掉后重试".to_owned()
            }
            DryRunBlockedKind::SpeedModeBypass if self.code == "G93" => {
                "空跑模式下不支持 G93 反时间进给模式（会绕过 mm/min 限速），请改用 G94 后重试"
                    .to_owned()
            }
            DryRunBlockedKind::SpeedModeBypass => {
                "空跑模式下不支持 G20 英制单位（会按 25.4 倍放大进给速度），请改用 G21 毫米单位后重试"
                    .to_owned()
            }
            DryRunBlockedKind::FirmwareExecBypass if self.code == "CTRL" => {
                "空跑模式下不支持含控制字符（换行、退格等）的行，会让固件把一行拆开或擦掉改写结果，请去掉后重试"
                    .to_owned()
            }
            DryRunBlockedKind::FirmwareExecBypass if self.code == "BLOCK_DELETE" => {
                "空跑模式下不支持含块删除符 `/` 或行内 `%` 的行（固件会忽略它并把前后内容拼在一起），请去掉后重试"
                    .to_owned()
            }
            DryRunBlockedKind::FirmwareExecBypass if self.code == "$SYS" => {
                "空跑模式下不支持在 G-code 中调用 `$` 系统指令（会绕过主机侧不出光与限速改写），请去掉后重试"
                    .to_owned()
            }
            DryRunBlockedKind::FirmwareExecBypass => {
                format!(
                    "空跑模式下不支持在 G-code 中调用 {}（会绕过主机侧不出光与限速改写），请去掉后重试",
                    self.code
                )
            }
        };
        match self.line_number {
            Some(line_no) => format!("{base}（第 {line_no} 行：{}）", self.code),
            None => base,
        }
    }

    /// 传输层兜底替换后的无运动注释行（GRBL / FluidNC 会忽略注释并回复 `ok`）。
    pub fn blocked_comment(&self) -> String {
        // 这行直接写给固件、不经过 `validate_gcode_line`：只留可打印 ASCII。经典 GRBL 把 ≥0x80 的字节当扩展实时
        // 指令（`0x96` / `0x97` 是快移倍率 50% / 25%），中文代号的 UTF-8 尾字节会悄悄改掉倍率（2026-12-12）
        let code: String = self
            .code
            .chars()
            .filter(|c| c.is_ascii_graphic() || *c == ' ')
            .collect();
        format!("; dry-run blocked {code}")
    }
}

/// 传输层兜底拦截到违规指令时的告警回调（由上层接入 `ProcessTrace` 并附带来源标签）。
pub type DryRunBlockHandler = Arc<dyn Fn(&DryRunBlockedCommand) + Send + Sync>;
/// 可撤销的顺序写许可。急停、进给保持与状态查询始终走独立实时通道。
pub type DryRunWritePermit = Arc<dyn Fn() -> bool + Send + Sync>;

/// 生效中的空跑改写策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DryRunPolicy {
    /// 用户设定的物理速度上限（mm/min，300..=5000）。
    pub max_feed_mm_min: u32,
}

impl DryRunPolicy {
    pub fn new(max_feed_mm_min: u32) -> Self {
        Self {
            max_feed_mm_min: max_feed_mm_min
                .clamp(DRY_RUN_MIN_FEED_MM_MIN, DRY_RUN_MAX_FEED_MM_MIN),
        }
    }

    /// 折算 200% 最大进给倍率后的 G-code `F` 钳位上限（mm/min）。
    pub fn effective_max_feed_mm_min(&self) -> u32 {
        (self.max_feed_mm_min / DRY_RUN_FEED_OVERRIDE_DIVISOR).max(1)
    }

    /// 任务开头注入的关光、毫米单位、每分钟进给、线性模态与限速初始化行（无轴字不运动，消除上电默认 G0/残留 G20/G93）。
    pub fn preamble_line(&self) -> String {
        format!("G21 G94 G1 M5 S0 F{}", self.effective_max_feed_mm_min())
    }

    /// 按空跑规则改写单行 G-code（幂等；遇到 `G28`/`G30`/`G93`/`G20` 等禁止指令时替换为无运动注释）。
    pub fn rewrite_line(&self, line: &str) -> String {
        rewrite_gcode_line_for_dry_run(line, self.effective_max_feed_mm_min())
    }

    /// 带模态状态感知的单行改写（供 `DryRunTransport` 使用）：
    /// `require_explicit_g1_on_axes` 为真时，若该行含轴坐标但没有显式 `G1`/`G2`/`G3`（例如控制器刚复位处于默认模态 `G0`），
    /// 自动补入 `G1 F<上限> S0`，防止裸坐标行以快速速度移动。
    fn rewrite_line_with_modal(
        &self,
        line: &str,
        require_explicit_g1_on_axes: bool,
    ) -> (String, bool) {
        let max_f = self.effective_max_feed_mm_min().max(1);
        match classify_dollar_system_line(line) {
            Some(DollarSystemLine::Jog { eq_idx }) => {
                let prefix = &line[..=eq_idx];
                let body = &line[eq_idx + 1..];
                let (rewritten, _) = rewrite_gcode_segment_inner(body, max_f, false, false);
                return (format!("{prefix}{rewritten}"), false);
            }
            Some(DollarSystemLine::Other) => {
                return (line.to_owned(), false);
            }
            None => {}
        }
        rewrite_gcode_segment_inner(line, max_f, true, require_explicit_g1_on_axes)
    }
}

/// 对外只读快照（供 `/api/system/info` 与 `/api/settings` 返回）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DryRunSnapshot {
    pub enabled: bool,
    pub max_feed_mm_min: u32,
    pub effective_max_feed_mm_min: u32,
    pub remaining_seconds: u64,
    pub expires_at: Option<u64>,
}

#[derive(Debug, Clone)]
struct DryRunInner {
    enabled: bool,
    max_feed_mm_min: u32,
    expires_at_unix: Option<u64>,
    expired_notice_pending: bool,
}

/// 空跑状态回滚点：用于在设置写盘失败时恢复调用前的开关、限速与到期时间。
#[derive(Debug, Clone)]
pub struct DryRunSavePoint(DryRunInner);

/// 进程内空跑模式运行时状态：默认关闭，开启后 60 分钟自动到期关闭，重启不继承开启状态。
#[derive(Debug)]
pub struct DryRunState {
    inner: Mutex<DryRunInner>,
}

impl Default for DryRunState {
    fn default() -> Self {
        Self::new(DRY_RUN_DEFAULT_MAX_FEED_MM_MIN)
    }
}

impl DryRunState {
    pub fn new(max_feed_mm_min: u32) -> Self {
        let clamped = max_feed_mm_min.clamp(DRY_RUN_MIN_FEED_MM_MIN, DRY_RUN_MAX_FEED_MM_MIN);
        Self {
            inner: Mutex::new(DryRunInner {
                enabled: false,
                max_feed_mm_min: clamped,
                expires_at_unix: None,
                expired_notice_pending: false,
            }),
        }
    }

    fn now_unix() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    fn snapshot_locked(inner: &mut DryRunInner, now_unix: u64) -> DryRunSnapshot {
        if inner.enabled {
            let remaining = inner
                .expires_at_unix
                .map(|exp| exp.saturating_sub(now_unix))
                .unwrap_or(0);
            if remaining == 0 {
                inner.enabled = false;
                inner.expires_at_unix = None;
                inner.expired_notice_pending = true;
            }
        }
        let policy = DryRunPolicy::new(inner.max_feed_mm_min);
        let remaining_seconds = if inner.enabled {
            inner
                .expires_at_unix
                .map(|exp| exp.saturating_sub(now_unix))
                .unwrap_or(0)
        } else {
            0
        };
        DryRunSnapshot {
            enabled: inner.enabled,
            max_feed_mm_min: policy.max_feed_mm_min,
            effective_max_feed_mm_min: policy.effective_max_feed_mm_min(),
            remaining_seconds,
            expires_at: if inner.enabled {
                inner.expires_at_unix
            } else {
                None
            },
        }
    }

    /// 开启空跑模式并刷新 60 分钟倒计时（可同时更新速度上限）。
    pub fn enable_at(
        &self,
        now_unix: u64,
        max_feed_mm_min: Option<u32>,
    ) -> Result<DryRunSnapshot, String> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(feed) = max_feed_mm_min {
            guard.max_feed_mm_min = validate_dry_run_max_feed(feed)?;
        }
        guard.enabled = true;
        guard.expires_at_unix = Some(now_unix.saturating_add(DRY_RUN_TTL_SECS));
        guard.expired_notice_pending = false;
        Ok(Self::snapshot_locked(&mut guard, now_unix))
    }

    pub fn enable(&self, max_feed_mm_min: Option<u32>) -> Result<DryRunSnapshot, String> {
        self.enable_at(Self::now_unix(), max_feed_mm_min)
    }

    /// 立即关闭空跑模式。
    pub fn disable(&self) -> DryRunSnapshot {
        let now = Self::now_unix();
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.enabled = false;
        guard.expires_at_unix = None;
        guard.expired_notice_pending = false;
        Self::snapshot_locked(&mut guard, now)
    }

    /// 仅更新速度上限（不改变开关与剩余时长）。
    pub fn set_max_feed(&self, max_feed_mm_min: u32) -> Result<DryRunSnapshot, String> {
        let validated = validate_dry_run_max_feed(max_feed_mm_min)?;
        let now = Self::now_unix();
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.max_feed_mm_min = validated;
        Ok(Self::snapshot_locked(&mut guard, now))
    }

    pub fn snapshot_at(&self, now_unix: u64) -> DryRunSnapshot {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self::snapshot_locked(&mut guard, now_unix)
    }

    pub fn snapshot_now(&self) -> DryRunSnapshot {
        self.snapshot_at(Self::now_unix())
    }

    /// 结算 60 分钟自动到期状态并消费待发到期提醒标记（即使传输层 `active_policy_now` 先一步结算到期，该标记也会保留至首次 `expire_if_due_*` 消费，绝不丢失单次告警）。
    pub fn expire_if_due_at(&self, now_unix: u64) -> (DryRunSnapshot, bool) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let snap = Self::snapshot_locked(&mut guard, now_unix);
        let notice = std::mem::take(&mut guard.expired_notice_pending);
        (snap, notice)
    }

    pub fn expire_if_due_now(&self) -> (DryRunSnapshot, bool) {
        self.expire_if_due_at(Self::now_unix())
    }

    pub fn active_policy_at(&self, now_unix: u64) -> Option<DryRunPolicy> {
        let snap = self.snapshot_at(now_unix);
        snap.enabled
            .then(|| DryRunPolicy::new(snap.max_feed_mm_min))
    }

    pub fn active_policy_now(&self) -> Option<DryRunPolicy> {
        self.active_policy_at(Self::now_unix())
    }

    pub fn save_point(&self) -> DryRunSavePoint {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        DryRunSavePoint(guard.clone())
    }

    pub fn restore(&self, point: DryRunSavePoint) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = point.0;
    }
}

/// 在传输层出口强制执行空跑改写与兜底拦截的包装器：
/// - 打开连接时若空跑已开启，则锁存该连接的空跑策略，防止任务中途到期或关开关导致激光突然开启；
/// - 打开连接后若空跑被开启，后续写入也会即时生效；
/// - 开关关闭后新打开的连接完全透传，不改写任何字节；
/// - 漏网的 `G28`/`G30`/`G93`/`G20` 或未改写固件文件/宏执行指令不下发运动，替换为 `; dry-run blocked <code>` 并触发告警回调；
/// - 实时字节（`0x18`/`!`/`~`/`?`/倍率）与裸急停句柄完全透传。
pub struct DryRunTransport<T> {
    inner: T,
    state: Arc<DryRunState>,
    latched: Option<DryRunPolicy>,
    on_blocked: Option<DryRunBlockHandler>,
    permit: Option<DryRunWritePermit>,
    modal_motion_safe: AtomicBool,
}

impl<T> DryRunTransport<T> {
    pub fn wrap(inner: T, state: Arc<DryRunState>) -> Self {
        let latched = state.active_policy_now();
        Self {
            inner,
            state,
            latched,
            on_blocked: None,
            permit: None,
            modal_motion_safe: AtomicBool::new(false),
        }
    }

    /// 供测试或固定策略场景直接构造常驻空跑传输层。
    pub fn with_policy(inner: T, policy: DryRunPolicy) -> Self {
        let state = Arc::new(DryRunState::new(policy.max_feed_mm_min));
        Self {
            inner,
            state,
            latched: Some(policy),
            on_blocked: None,
            permit: None,
            modal_motion_safe: AtomicBool::new(false),
        }
    }

    /// 绑定传输层兜底拦截告警回调（如写入 `ProcessTrace` 并附带来源标签）。
    pub fn with_block_handler(mut self, handler: DryRunBlockHandler) -> Self {
        self.on_blocked = Some(handler);
        self
    }

    pub fn with_write_permit(mut self, permit: Option<DryRunWritePermit>) -> Self {
        self.permit = permit;
        self
    }

    fn effective_policy(&self) -> Option<DryRunPolicy> {
        match (self.latched, self.state.active_policy_now()) {
            (Some(a), Some(b)) => Some(DryRunPolicy::new(a.max_feed_mm_min.min(b.max_feed_mm_min))),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }
}

impl<T: DeviceTransport> DeviceTransport for DryRunTransport<T> {
    fn write_line(&self, line: &str) -> Result<(), String> {
        if self.permit.as_ref().is_some_and(|permit| !permit()) {
            return Err("空跑授权已作废，拒绝继续写入".into());
        }
        if let Some(policy) = self.effective_policy() {
            if let Some(hit) = detect_dry_run_blocked_line_for_transport(line) {
                if let Some(handler) = &self.on_blocked {
                    handler(&hit);
                }
                return self.inner.write_line(&hit.blocked_comment());
            }
            let modal_safe = self.modal_motion_safe.load(Ordering::Acquire);
            let (rewritten, sets_safe_modal) = policy.rewrite_line_with_modal(line, !modal_safe);
            if sets_safe_modal {
                self.modal_motion_safe.store(true, Ordering::Release);
            }
            self.inner.write_line(&rewritten)
        } else {
            self.inner.write_line(line)
        }
    }

    fn write_realtime(&self, command: RealtimeCommand) -> Result<(), String> {
        if !matches!(
            command,
            RealtimeCommand::EmergencyStop
                | RealtimeCommand::StatusQuery
                | RealtimeCommand::FeedHold
                | RealtimeCommand::JogCancel
        ) && self.permit.as_ref().is_some_and(|permit| !permit())
        {
            return Err("空跑授权已作废，拒绝实时运动控制".into());
        }
        if matches!(command, RealtimeCommand::EmergencyStop) {
            self.modal_motion_safe.store(false, Ordering::Release);
        }
        self.inner.write_realtime(command)
    }

    fn read_line(&self) -> Result<Option<String>, String> {
        self.inner.read_line()
    }

    fn read_line_timeout(&self, timeout: std::time::Duration) -> Result<Option<String>, String> {
        self.inner.read_line_timeout(timeout)
    }

    fn raw_abort_handle(&self) -> Option<Box<dyn Fn() -> Result<(), String> + Send + Sync>> {
        self.inner.raw_abort_handle()
    }

    fn send_latched_emergency_stop(&self) -> Result<(), String> {
        self.modal_motion_safe.store(false, Ordering::Release);
        self.inner.send_latched_emergency_stop()
    }

    fn default_rx_buffer_size(&self) -> usize {
        self.inner.default_rx_buffer_size()
    }
    fn dry_run_policy(&self) -> Option<DryRunPolicy> {
        self.effective_policy()
    }
    fn is_dry_run_latched(&self) -> bool {
        self.latched.is_some()
    }
    fn is_shared_realtime_only(&self) -> bool {
        self.inner.is_shared_realtime_only()
    }
    fn is_estop_latched(&self) -> bool {
        self.inner.is_estop_latched()
    }
    fn serial_lifetime(&self) -> std::sync::Weak<()> {
        self.inner.serial_lifetime()
    }
    fn is_peer_closed(&self) -> bool {
        self.inner.is_peer_closed()
    }
}

/// 检测单行待发送 G-code（含文件预检场景）是否包含空跑模式禁止的指令：
/// - `G28` / `G30`（回预存位置，按快速速度移动；`G28.1`/`G30.1` 仅存位置不运动，放行）；
/// - `G93`（反时间进给模式）与 `G20`（英制单位）；
/// - `$` 系统指令默认拒绝，只放行 `$$`、`$CD`、`$I`、`$X` 与 `$H` / `$HX` / `$HY` / `$HZ` 回零（按固件自设回零速度执行）；
/// - `$J=` 点动正文内的上述禁止 G 指令；
/// - 正文含控制字符（内嵌换行、`0x7F`、`0x08` 等）的行。
pub fn detect_dry_run_blocked_line(line: &str) -> Option<DryRunBlockedCommand> {
    detect_dry_run_blocked_inner(line, false)
}

/// 传输层兜底检测：与 [`detect_dry_run_blocked_line`] 一致，仅放行 MOSS 自身经空跑改写后上传的
/// `$SD/Run=/sd/moss_...`（外部未改写路径仍拦截）。
pub fn detect_dry_run_blocked_line_for_transport(line: &str) -> Option<DryRunBlockedCommand> {
    detect_dry_run_blocked_inner(line, true)
}

/// 整份 G-code 行序列的空跑发送预检：发现首个禁止指令即返回带 1-based 行号的错误。
pub fn check_gcode_lines_for_dry_run(lines: &[String]) -> Result<(), DryRunBlockedCommand> {
    for (idx, line) in lines.iter().enumerate() {
        if let Some(mut hit) = detect_dry_run_blocked_line(line) {
            hit.line_number = Some(idx + 1);
            return Err(hit);
        }
    }
    Ok(())
}

enum DollarSystemLine {
    Jog { eq_idx: usize },
    Other,
}

/// 按固件去括号注释、去空白口径判断一行是否以 `$` 系统指令开头，并区分 `$J=` 点动与其他 `$` 系统指令。
fn classify_dollar_system_line(line: &str) -> Option<DollarSystemLine> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let skip_ws_and_comments = |mut idx: usize| -> usize {
        while idx < len {
            let b = bytes[idx];
            if b == b';' {
                return len;
            }
            if b <= b' ' {
                idx += 1;
            } else if b == b'(' {
                idx += 1;
                while idx < len && bytes[idx] != b')' {
                    idx += 1;
                }
                if idx < len {
                    idx += 1;
                }
            } else if b >= 0x80
                && let Some(ch) = line[idx..].chars().next()
                && ch.is_whitespace()
            {
                idx += ch.len_utf8();
            } else {
                break;
            }
        }
        idx
    };

    let dollar_idx = skip_ws_and_comments(0);
    if dollar_idx >= len || bytes[dollar_idx] != b'$' {
        return None;
    }
    let mut after_dollar = skip_ws_and_comments(dollar_idx + 1);
    while after_dollar < len && bytes[after_dollar] == b'/' {
        after_dollar = skip_ws_and_comments(after_dollar + 1);
    }
    if after_dollar < len && matches!(bytes[after_dollar], b'j' | b'J') {
        let after_j = skip_ws_and_comments(after_dollar + 1);
        if after_j < len && bytes[after_j] == b'=' {
            return Some(DollarSystemLine::Jog { eq_idx: after_j });
        }
    }
    Some(DollarSystemLine::Other)
}

fn is_canonical_host_moss_sd_path(path: &str) -> bool {
    let Some(name) = path.strip_prefix("/sd/moss_") else {
        return false;
    };
    !name.is_empty()
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn detect_dry_run_blocked_inner(
    line: &str,
    allow_moss_rewritten_sd_run: bool,
) -> Option<DryRunBlockedCommand> {
    let trimmed = line.trim();
    // 控制字符：正文内嵌的 `\n` / `\r` 会让固件把一行拆成两行（第二行躲过下面按首字符的判断），
    // `0x7F` / `0x08` 在行编辑串口上会退格擦掉改写结果；只容许行尾换行（2026-12-12）
    if line
        .trim_end_matches(['\r', '\n'])
        .bytes()
        .any(|b| b == 0x7f || (b < 0x20 && b != b'\t'))
    {
        return Some(DryRunBlockedCommand {
            kind: DryRunBlockedKind::FirmwareExecBypass,
            code: "CTRL",
            line_number: None,
            original_line: trimmed.to_owned(),
        });
    }
    let fw_trimmed = line.trim_matches(|c: char| c <= ' ' || c.is_whitespace());
    if fw_trimmed.is_empty() || fw_trimmed.starts_with(';') {
        return None;
    }
    match classify_dollar_system_line(line) {
        Some(DollarSystemLine::Jog { eq_idx }) => {
            return detect_gcode_segment_blocked(&line[eq_idx + 1..], trimmed);
        }
        Some(DollarSystemLine::Other) => {
            let stripped = crate::strip_gcode_comments(line);
            let canonical_exact = line.trim_matches(['\r', '\n']);
            return detect_dollar_exec_blocked(
                &stripped,
                trimmed,
                canonical_exact,
                allow_moss_rewritten_sd_run,
            );
        }
        None => {}
    }
    let stripped = crate::strip_gcode_comments(line);
    if stripped.starts_with('[') {
        return Some(DryRunBlockedCommand {
            kind: DryRunBlockedKind::FirmwareExecBypass,
            code: "[ESP]",
            line_number: None,
            original_line: trimmed.to_owned(),
        });
    }
    if crate::block_delete_or_percent_reason(&stripped).is_some() {
        return Some(DryRunBlockedCommand {
            kind: DryRunBlockedKind::FirmwareExecBypass,
            code: "BLOCK_DELETE",
            line_number: None,
            original_line: trimmed.to_owned(),
        });
    }
    detect_gcode_segment_blocked(fw_trimmed, trimmed)
}

fn detect_dollar_exec_blocked(
    stripped: &str,
    original_trimmed: &str,
    canonical_exact: &str,
    allow_moss_rewritten_sd_run: bool,
) -> Option<DryRunBlockedCommand> {
    // 传输层仅豁免主机自身下发的规范无注释无空白 `$SD/Run=/sd/moss_...`、`$File/ShowHash=/sd/moss_...` 与 `$RI=<digits>`
    if allow_moss_rewritten_sd_run && let Some((raw_lhs, raw_rhs)) = canonical_exact.split_once('=')
    {
        if raw_lhs.eq_ignore_ascii_case("$sd/run") && is_canonical_host_moss_sd_path(raw_rhs) {
            return None;
        }
        if raw_lhs.eq_ignore_ascii_case("$file/showhash") && is_canonical_host_moss_sd_path(raw_rhs)
        {
            return None;
        }
        if raw_lhs.eq_ignore_ascii_case("$ri")
            && !raw_rhs.is_empty()
            && raw_rhs.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
    }

    let mut compact = String::with_capacity(stripped.len());
    for ch in stripped.chars() {
        if !(ch <= ' ' || ch.is_whitespace()) {
            compact.push(ch.to_ascii_lowercase());
        }
    }
    let body = compact
        .strip_prefix('$')
        .unwrap_or(&compact)
        .trim_start_matches('/');
    let hit_code = if body.starts_with("sd/run") {
        Some("$SD/Run")
    } else if body.starts_with("localfs/run") {
        Some("$LocalFS/Run")
    } else if body.starts_with("macro") {
        Some("$Macro")
    } else if body == "rm"
        || body.starts_with("rm=")
        || (body.starts_with("rm") && body.as_bytes().get(2).is_some_and(u8::is_ascii_digit))
    {
        Some("$RM")
    } else if body.starts_with("n=")
        || (body.starts_with('n')
            && body.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
            && body.contains('='))
    {
        Some("$N")
    } else if body.starts_with("esp") {
        Some("$ESP")
    } else if body == "c" || body.starts_with("check") {
        Some("$C")
    } else if body == "slp" || body.starts_with("system/sleep") || body.starts_with("sleep") {
        Some("$SLP")
    } else if body == "md" || body.starts_with("motor/") || body.starts_with("motors/") {
        Some("$MD")
    } else if body.starts_with("nvx") || body.starts_with("nvs/") {
        Some("$NVX")
    } else if body.starts_with("rst") || body.starts_with("bye") || body.starts_with("mcu/") {
        Some("$RST/$Bye")
    } else if body.contains('=')
        || body.starts_with("axes/")
        || body.starts_with("stepping/")
        || body.starts_with("limits/")
        || body.starts_with("config/")
        || body.starts_with("control/")
        || body.starts_with("system/")
        || body.starts_with("startup/")
        || body.starts_with("start/")
        || body.starts_with("localfs/")
        || body.starts_with("sd/")
        || body.starts_with("file/")
    {
        Some("$Setting")
    } else if is_host_readonly_or_home_command(body) {
        None
    } else {
        // 默认拒绝（2026-12-12）：FluidNC 还有大量无 `=` 的长命令（`$Settings/Erase`、`$WiFi/Disconnect`、
        // `$Alarm/Send`、`$ME` 等），前缀黑名单枚举不全
        Some("$SYS")
    };

    hit_code.map(|code| DryRunBlockedCommand {
        kind: DryRunBlockedKind::FirmwareExecBypass,
        code,
        line_number: None,
        original_line: original_trimmed.to_owned(),
    })
}

/// 空跑期间放行的 `$` 指令白名单（`body` 为去注释、去空白、转小写、去掉 `$` 与前导 `/` 后的正文）：
/// 主机自己会发的 `$$` 设置查询、`$CD` 配置读取、`$I` 版本查询、`$X` 解锁，以及按固件回零速度执行的
/// `$H` / `$HX` / `$HY` 等回零。`$J=` 点动在上层单独改写；`$SD/Run` 等规范传输指令在上面按原文精确豁免。
fn is_host_readonly_or_home_command(body: &str) -> bool {
    matches!(body, "$" | "cd" | "i" | "x")
        || body.strip_prefix('h').is_some_and(|axes| {
            axes.bytes()
                .all(|b| matches!(b, b'x' | b'y' | b'z' | b'a' | b'b' | b'c'))
        })
}

fn split_semi_comment(segment: &str) -> (&str, Option<&str>) {
    let mut in_paren = false;
    for (idx, ch) in segment.char_indices() {
        match ch {
            '(' => in_paren = true,
            ')' => in_paren = false,
            ';' if !in_paren => {
                return (&segment[..idx], Some(&segment[idx..]));
            }
            _ => {}
        }
    }
    (segment, None)
}

/// 按固件口径读一个字地址后的数值（2026-12-11）：GRBL / FluidNC 解析前会剥掉全部空白与 `(...)` 注释，
/// 所以 `G2 8`、`S2 00`、`F1(c)0000` 在固件眼里是 `G28`、`S200`、`F10000`。从 `start`（字母之后）起跳过空白与
/// 括号注释，读可选正负号、数字与至多一个小数点，数字之间同样允许夹空白与注释；返回去掉夹杂内容的数值文本，
/// 以及数值最后一个字符之后的位置（不吞掉数值后面的空白，保持改写后的分隔不变）。没有数字时返回 `None`。
pub(crate) fn scan_word_value(text: &str, start: usize) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let skip = |mut idx: usize| -> usize {
        while idx < len {
            let b = bytes[idx];
            if b <= b' ' {
                idx += 1;
            } else if b == b'(' {
                idx += 1;
                while idx < len && bytes[idx] != b')' {
                    idx += 1;
                }
                if idx < len {
                    idx += 1;
                }
            } else {
                break;
            }
        }
        idx
    };
    let mut i = skip(start);
    let mut number = String::new();
    let mut end = start;
    if i < len && matches!(bytes[i], b'+' | b'-') {
        number.push(char::from(bytes[i]));
        i += 1;
        end = i;
        i = skip(i);
    }
    let mut saw_digit = false;
    let mut saw_dot = false;
    while i < len {
        let b = bytes[i];
        if b.is_ascii_digit() {
            saw_digit = true;
        } else if b == b'.' && !saw_dot {
            saw_dot = true;
        } else {
            break;
        }
        number.push(char::from(b));
        i += 1;
        end = i;
        i = skip(i);
    }
    saw_digit.then_some((number, end))
}

fn detect_gcode_segment_blocked(segment: &str, original: &str) -> Option<DryRunBlockedCommand> {
    let (code_part, _) = split_semi_comment(segment);
    let bytes = code_part.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut in_paren = false;

    while i < len {
        let ch = code_part[i..].chars().next().unwrap();
        if ch == '(' {
            in_paren = true;
            i += 1;
            continue;
        }
        if ch == ')' {
            in_paren = false;
            i += 1;
            continue;
        }
        if in_paren || !ch.is_ascii_alphabetic() {
            i += ch.len_utf8();
            continue;
        }

        let letter = ch.to_ascii_uppercase();
        i += 1;
        // 固件剥掉空白与括号注释后再读数：`G2 8`、`G2(c)8` 都是 G28
        let Some((number, end)) = scan_word_value(code_part, i) else {
            continue;
        };
        i = end;
        if letter != 'G' {
            continue;
        }
        let Ok(val) = number.parse::<f64>() else {
            continue;
        };
        if !val.is_finite() {
            continue;
        }
        // G28 / G30（含 G028 / G28.0 / G+28 / g28）会快速移动；G28.1 / G30.1 仅保存坐标不运动，差值 0.1 > 1e-6 自动放行
        if (val - 28.0).abs() < 1e-6 {
            return Some(DryRunBlockedCommand {
                kind: DryRunBlockedKind::RapidHome,
                code: "G28",
                line_number: None,
                original_line: original.to_owned(),
            });
        }
        if (val - 30.0).abs() < 1e-6 {
            return Some(DryRunBlockedCommand {
                kind: DryRunBlockedKind::RapidHome,
                code: "G30",
                line_number: None,
                original_line: original.to_owned(),
            });
        }
        if (val - 93.0).abs() < 1e-6 {
            return Some(DryRunBlockedCommand {
                kind: DryRunBlockedKind::SpeedModeBypass,
                code: "G93",
                line_number: None,
                original_line: original.to_owned(),
            });
        }
        if (val - 20.0).abs() < 1e-6 {
            return Some(DryRunBlockedCommand {
                kind: DryRunBlockedKind::SpeedModeBypass,
                code: "G20",
                line_number: None,
                original_line: original.to_owned(),
            });
        }
    }
    None
}

/// 按空跑硬约束改写单行 G-code（纯函数，幂等）：
/// - `G28`/`G30`（`G28.1`/`G30.1` 放行）、`G93`、`G20` 与非 MOSS 改写的固件文件/宏执行替换为无运动注释 `; dry-run blocked <code>`；
/// - `$` 系统指令（`$$`/`$CD`/`$I`/`$X`/`$H`/`$RI=`/MOSS 改写后的 `$SD/Run=/sd/moss_*` 等）原样保留；`$J=` 点动命令钳位 `F` 与 `S0`；
/// - 注释（`;...`、`(...)`）原样保留；
/// - 所有 `S` 字统一改成 `S0`；`M3`/`M4` 无 `S` 时补 `S0`；
/// - 所有 `F` 字钳位到 `<= effective_max_feed`；
/// - `G0`/`G00` 改写为 `G1`，无 `F` 时补 `F<effective_max_feed>`，无 `S` 时补 `S0`；
/// - 裸 `G53`（未同行指定 `G1`/`G2`/`G3`）自动补 `G1 F<effective_max_feed> S0`，防止继承默认 `G0` 快速移动。
pub fn rewrite_gcode_line_for_dry_run(line: &str, effective_max_feed: u32) -> String {
    if let Some(hit) = detect_dry_run_blocked_line_for_transport(line) {
        return hit.blocked_comment();
    }
    let max_f = effective_max_feed.max(1);
    match classify_dollar_system_line(line) {
        Some(DollarSystemLine::Jog { eq_idx }) => {
            let prefix = &line[..=eq_idx];
            let body = &line[eq_idx + 1..];
            let (rewritten, _) = rewrite_gcode_segment_inner(body, max_f, false, false);
            return format!("{prefix}{rewritten}");
        }
        Some(DollarSystemLine::Other) => {
            return line.to_owned();
        }
        None => {}
    }
    rewrite_gcode_segment_inner(line, max_f, true, false).0
}

fn rewrite_gcode_segment_inner(
    segment: &str,
    max_f: u32,
    allow_g1_injection: bool,
    require_explicit_g1_on_axes: bool,
) -> (String, bool) {
    // 分离行尾 `;` 注释，避免改写注释文本，同时将补加的 G1/F/S0 放在注释之前
    let (code_part, trailing_comment) = split_semi_comment(segment);

    let bytes = code_part.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut out = String::with_capacity(code_part.len() + 24);
    let mut in_paren = false;
    let mut saw_s = false;
    let mut saw_f = false;
    let mut rewrote_g0 = false;
    let mut has_m3_or_m4 = false;
    let mut has_g53 = false;
    let mut has_explicit_safe_motion = false;
    let mut has_non_motion_coord_g = false;
    let mut has_axis_word = false;

    while i < len {
        let ch = code_part[i..].chars().next().unwrap();
        if ch == '(' {
            in_paren = true;
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == ')' {
            in_paren = false;
            out.push(ch);
            i += 1;
            continue;
        }
        if in_paren || !ch.is_ascii_alphabetic() {
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        let letter = ch.to_ascii_uppercase();
        let word_start = i;
        i += 1;
        // GRBL/FluidNC 剥掉空白与括号注释后再读数（允许前导正负号）：`F1 0000` 是 F10000、`S2 00` 是 S200，
        // 被替换的字连同夹在数字中间的空白与注释一起换掉，原样保留的字照抄原文
        let Some((number, end)) = scan_word_value(code_part, i) else {
            // 非合法字地址（回退到紧跟字母处原样输出）
            out.push(ch);
            continue;
        };
        i = end;
        let parsed = number.parse::<f64>();

        match letter {
            'S' => {
                saw_s = true;
                out.push('S');
                out.push('0');
            }
            'M' => {
                if let Ok(val) = parsed {
                    let code = val.round() as i64;
                    if (val - code as f64).abs() < 1e-6 && (code == 3 || code == 4) {
                        has_m3_or_m4 = true;
                    }
                }
                out.push_str(&code_part[word_start..i]);
            }
            'G' => {
                if let Ok(val) = parsed
                    && val.is_finite()
                {
                    if val.abs() < 1e-6 {
                        rewrote_g0 = true;
                        out.push_str("G1");
                        continue;
                    }
                    if (val - 53.0).abs() < 1e-6 {
                        has_g53 = true;
                    } else if (val - 1.0).abs() < 1e-6
                        || (val - 2.0).abs() < 1e-6
                        || (val - 3.0).abs() < 1e-6
                        || ((38.0..39.0).contains(&val))
                    {
                        has_explicit_safe_motion = true;
                    } else if (val - 4.0).abs() < 1e-6
                        || (val - 10.0).abs() < 1e-6
                        || (val - 28.1).abs() < 1e-6
                        || (val - 30.1).abs() < 1e-6
                        || (val - 92.0).abs() < 1e-6
                    {
                        has_non_motion_coord_g = true;
                    }
                }
                out.push_str(&code_part[word_start..i]);
            }
            'F' => {
                saw_f = true;
                match parsed {
                    Ok(val) if val.is_finite() && val > 0.0 && val <= max_f as f64 => {
                        out.push_str(&code_part[word_start..i]);
                    }
                    _ => {
                        out.push('F');
                        out.push_str(&max_f.to_string());
                    }
                }
            }
            'X' | 'Y' | 'Z' | 'A' | 'B' | 'C' => {
                has_axis_word = true;
                out.push_str(&code_part[word_start..i]);
            }
            _ => {
                out.push_str(&code_part[word_start..i]);
            }
        }
    }

    let trailing_ws_len = out.len() - out.trim_end_matches([' ', '\t']).len();
    let trailing_ws = out[out.len() - trailing_ws_len..].to_owned();
    out.truncate(out.len() - trailing_ws_len);

    let needs_injected_g1 = allow_g1_injection
        && !rewrote_g0
        && !has_explicit_safe_motion
        && !has_non_motion_coord_g
        && (has_g53 || (require_explicit_g1_on_axes && has_axis_word));

    if needs_injected_g1 {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str("G1");
    }

    if rewrote_g0 || needs_injected_g1 {
        if !saw_f {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push('F');
            out.push_str(&max_f.to_string());
        }
        if !saw_s {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str("S0");
        }
    } else if has_m3_or_m4 && !saw_s {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str("S0");
    }

    if let Some(comment) = trailing_comment {
        if trailing_ws.is_empty() {
            out.push(' ');
        } else {
            out.push_str(&trailing_ws);
        }
        out.push_str(comment);
    }

    let sets_safe_motion_modal = rewrote_g0 || has_explicit_safe_motion || needs_injected_g1;
    (out, sets_safe_motion_modal)
}

/// 批量改写 G-code 行序列（用于 SD 脱机上传等整文件出口）：开头强制补 `G21 G94 G1 M5 S0 F<上限>`，逐行改写。
pub fn rewrite_gcode_lines_for_dry_run(lines: &[String], policy: DryRunPolicy) -> Vec<String> {
    let mut out = Vec::with_capacity(lines.len() + 1);
    out.push(policy.preamble_line());
    for line in lines {
        out.push(policy.rewrite_line(line));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DeviceConnection, FakeGrbl, JobWorker};

    #[test]
    fn rewrites_all_spindle_s_values_to_zero() {
        let p = DryRunPolicy::new(2000); // effective F max = 1000
        assert_eq!(p.effective_max_feed_mm_min(), 1000);
        assert_eq!(p.rewrite_line("M3 S500"), "M3 S0");
        assert_eq!(p.rewrite_line("M4 S1000"), "M4 S0");
        assert_eq!(p.rewrite_line("M03"), "M03 S0");
        assert_eq!(p.rewrite_line("M4"), "M4 S0");
        assert_eq!(p.rewrite_line("G1 X10 Y20 S800 F900"), "G1 X10 Y20 S0 F900");
        assert_eq!(
            p.rewrite_line("G2 X5 Y5 I2 J0 S300 F800"),
            "G2 X5 Y5 I2 J0 S0 F800"
        );
        assert_eq!(
            p.rewrite_line("G3 X5 Y5 I2 J0 S+450 F500"),
            "G3 X5 Y5 I2 J0 S0 F500"
        );
        assert_eq!(p.rewrite_line("S650"), "S0");
        assert_eq!(p.rewrite_line("G1X10S500F3000"), "G1X10S0F1000");
        assert_eq!(
            p.rewrite_line("N12 G1 X10 S 400 F 2500"),
            "N12 G1 X10 S0 F1000"
        );
    }

    #[test]
    fn rewrites_g0_and_clamps_feed_to_override_safe_limit() {
        let p = DryRunPolicy::new(2000); // effective = 1000
        assert_eq!(p.rewrite_line("G0 X10 Y20"), "G1 X10 Y20 F1000 S0");
        // 矢量刀路两条轮廓之间的空走自带 S0
        assert_eq!(p.rewrite_line("G0 X10 Y20 S0"), "G1 X10 Y20 S0 F1000");
        assert_eq!(p.rewrite_line("G00 X10 Y20 F6000"), "G1 X10 Y20 F1000 S0");
        assert_eq!(p.rewrite_line("G0 X10 Y20 F500"), "G1 X10 Y20 F500 S0");
        assert_eq!(p.rewrite_line("G0"), "G1 F1000 S0");
        assert_eq!(p.rewrite_line("N5 G0 X10 Y20"), "N5 G1 X10 Y20 F1000 S0");
        assert_eq!(p.rewrite_line("G53 G0 X0 Y0"), "G53 G1 X0 Y0 F1000 S0");
        // 裸 G53 不带 G0/G1 时同样强制补 G1 F<上限> S0，防止继承默认模态 G0 快速移动
        assert_eq!(p.rewrite_line("G53 X0 Y0"), "G53 X0 Y0 G1 F1000 S0");
        assert_eq!(p.rewrite_line("G53 G1 X0 Y0 F600"), "G53 G1 X0 Y0 F600");
        assert_eq!(p.rewrite_line("G1 X10 F3000"), "G1 X10 F1000");
        assert_eq!(p.rewrite_line("G1 X10 F600"), "G1 X10 F600");
        // 系统指令原样保留（含 $H 回零），仅 $J= 点动限速关光
        assert_eq!(p.rewrite_line("$$"), "$$");
        assert_eq!(p.rewrite_line("$CD"), "$CD");
        assert_eq!(p.rewrite_line("$H"), "$H");
        assert_eq!(p.rewrite_line("$RI=200"), "$RI=200");
        assert_eq!(
            p.rewrite_line("$SD/Run=/sd/moss_wf1_deadbeef.gcode"),
            "$SD/Run=/sd/moss_wf1_deadbeef.gcode"
        );
        assert_eq!(p.rewrite_line("$J=G91 X5 F4000 S200"), "$J=G91 X5 F1000 S0");
        assert_eq!(p.rewrite_line("$J=G53 X5 F4000"), "$J=G53 X5 F1000");
        // 幂等性
        let once = p.rewrite_line("N7 G0 X20 Y15 F3000 S800");
        assert_eq!(once, "N7 G1 X20 Y15 F1000 S0");
        assert_eq!(p.rewrite_line(&once), once);
        // 注释不误改
        assert_eq!(
            p.rewrite_line("G1 X10 S500 F3000 ; keep S500 F3000"),
            "G1 X10 S0 F1000 ; keep S500 F3000"
        );
    }

    /// 2026-12-11：固件剥掉空白与括号注释后再读数。数字中间夹空格或注释时，空跑拦截与改写必须按同一读法，
    /// 否则 `G2 8` 当 G2 放过却被固件执行成 G28，`F1 0000` 当 F1 放过却被固件读成 F10000。
    #[test]
    fn dry_run_reads_numbers_split_by_spaces_or_comments_like_firmware() {
        let p = DryRunPolicy::new(2000); // effective = 1000
        for line in ["G2 8", "G2(c)8 X0", "G 3 0", "g2 8.0"] {
            let hit =
                detect_dry_run_blocked_line(line).unwrap_or_else(|| panic!("{line} 应被拦截"));
            assert_eq!(hit.kind, DryRunBlockedKind::RapidHome, "{line}");
            assert!(
                p.rewrite_line(line).starts_with("; dry-run blocked"),
                "{line}"
            );
        }
        assert!(detect_dry_run_blocked_line("G9 3").is_some());
        assert!(detect_dry_run_blocked_line("G2 0").is_some());
        // G28.1 拆开写仍放行
        assert!(detect_dry_run_blocked_line("G2 8.1").is_none());
        assert_eq!(p.rewrite_line("G1 X10 F1 0000"), "G1 X10 F1000");
        assert_eq!(p.rewrite_line("G1 X10 F5(c)000 S1 00"), "G1 X10 F1000 S0");
        assert_eq!(p.rewrite_line("M4 S2 00"), "M4 S0");
        assert_eq!(p.rewrite_line("G1 X1 0 F600"), "G1 X1 0 F600");
        assert_eq!(p.rewrite_line("G 0 X10"), "G1 X10 F1000 S0");
    }

    #[test]
    fn blocks_g28_g30_and_speed_mode_bypasses_while_allowing_g28_1_g30_1() {
        let p = DryRunPolicy::new(2000);
        // G28 / G30 各种写法：大写、带坐标、前导零、小数 .0、小写、行内注释、行尾注释、N 行号、$J= 内
        for (line, expected_code) in [
            ("G28", "G28"),
            ("G30", "G30"),
            ("G28 X0 Y0", "G28"),
            ("G30 X10 Y20 Z0", "G30"),
            ("G028", "G28"),
            ("G28.0 X5", "G28"),
            ("G30.0", "G30"),
            ("g28", "G28"),
            ("g30 x0 y0", "G30"),
            ("G 28 X0", "G28"),
            ("G+30", "G30"),
            ("(go home) G28 X0 Y0 ; trailing", "G28"),
            ("N15 G28", "G28"),
            ("G91 G28 Z0", "G28"),
            ("$J=G28 X0 F500", "G28"),
        ] {
            let hit = detect_dry_run_blocked_line(line)
                .unwrap_or_else(|| panic!("应拦截 `{line}` 但未拦截"));
            assert_eq!(hit.kind, DryRunBlockedKind::RapidHome, "line={line}");
            assert_eq!(hit.code, expected_code, "line={line}");
            assert_eq!(hit.error_code(), "dry_run_rapid_home_blocked");
            assert_eq!(
                p.rewrite_line(line),
                format!("; dry-run blocked {expected_code}"),
                "line={line}"
            );
        }

        // G28.1 / G30.1 仅存储预存坐标，不运动 -> 放行；注释里的 G28/G30 放行；$H 回零放行
        for allowed in [
            "G28.1",
            "g28.1",
            "G30.1",
            "G28.1 ; store home",
            "(G28) G1 X10 F500",
            "G1 X10 F500 ; G30",
            "; G28 X0 Y0",
            "$H",
        ] {
            assert_eq!(
                detect_dry_run_blocked_line(allowed),
                None,
                "应放行 `{allowed}`"
            );
        }

        // G93（反时间进给）、G20（英制单位）与外部固件文件/宏执行均拦下
        for (line, expected_kind, expected_code) in [
            ("G93 G1 X50 F60", DryRunBlockedKind::SpeedModeBypass, "G93"),
            ("g20", DryRunBlockedKind::SpeedModeBypass, "G20"),
            (
                "$LocalFS/Run=/macro.gcode",
                DryRunBlockedKind::FirmwareExecBypass,
                "$LocalFS/Run",
            ),
            (
                "$SD/Run=/sd/external.gcode",
                DryRunBlockedKind::FirmwareExecBypass,
                "$SD/Run",
            ),
            (
                "$Macros/Run=0",
                DryRunBlockedKind::FirmwareExecBypass,
                "$Macro",
            ),
            ("$N0=G0 X100", DryRunBlockedKind::FirmwareExecBypass, "$N"),
        ] {
            let hit = detect_dry_run_blocked_line(line)
                .unwrap_or_else(|| panic!("应拦截 `{line}` 但未拦截"));
            assert_eq!(hit.kind, expected_kind, "line={line}");
            assert_eq!(hit.code, expected_code, "line={line}");
            assert_eq!(
                p.rewrite_line(line),
                format!("; dry-run blocked {expected_code}"),
                "line={line}"
            );
        }

        // 整文件预检报告精确 1-based 行号与提示文案
        let err = check_gcode_lines_for_dry_run(&[
            "G21".into(),
            "G90".into(),
            "g28 x0 y0".into(),
            "G1 X10 F500".into(),
        ])
        .unwrap_err();
        assert_eq!(err.line_number, Some(3));
        assert_eq!(err.error_code(), "dry_run_rapid_home_blocked");
        assert!(err.user_message().contains("G28 / G30"));
        assert!(err.user_message().contains("第 3 行"));
    }

    #[test]
    fn dry_run_state_expires_after_ttl_and_validates_feed_bounds() {
        assert!(validate_dry_run_max_feed(299).is_err());
        assert!(validate_dry_run_max_feed(5001).is_err());
        assert_eq!(validate_dry_run_max_feed(300), Ok(300));
        assert_eq!(validate_dry_run_max_feed(5000), Ok(5000));

        let state = DryRunState::default();
        assert!(!state.snapshot_at(1000).enabled);
        let on = state.enable_at(1000, Some(1600)).unwrap();
        assert!(on.enabled);
        assert_eq!(on.max_feed_mm_min, 1600);
        assert_eq!(on.effective_max_feed_mm_min, 800);
        assert_eq!(on.remaining_seconds, DRY_RUN_TTL_SECS);
        assert_eq!(on.expires_at, Some(1000 + DRY_RUN_TTL_SECS));

        // 59 分钟后仍开启
        let mid = state.snapshot_at(1000 + DRY_RUN_TTL_SECS - 60);
        assert!(mid.enabled);
        assert_eq!(mid.remaining_seconds, 60);

        // 60 分钟整自动关闭
        let expired = state.snapshot_at(1000 + DRY_RUN_TTL_SECS);
        assert!(!expired.enabled);
        assert_eq!(expired.remaining_seconds, 0);
        assert_eq!(expired.expires_at, None);
    }

    #[test]
    fn transport_enforces_dry_run_preserves_estop_and_restores_when_disabled() {
        let state = Arc::new(DryRunState::default());
        state.enable(Some(2000)).unwrap();

        // 开启期间打开的连接：流式任务开头补 G21 G94 G1 M5 S0 F1000、所有 S 变 S0、G0 限速、急停直通实时信道
        let fake_on = FakeGrbl::new([
            "$32=1".to_string(),
            "ok".to_string(),
            "ok".to_string(), // G21 G94 G1 M5 S0 F1000 preamble
            "ok".to_string(), // M4 S0
            "ok".to_string(), // G1 X10 F1000 S0
            "ok".to_string(), // G1 X20 S0 F1000
            "ok".to_string(), // M5
            "ok".to_string(), // G4 P0
            "<Idle|MPos:0,0,0>".to_string(),
        ]);
        let wrapped = DryRunTransport::wrap(fake_on.clone(), state.clone());
        let mut dev = DeviceConnection::new(wrapped);
        dev.handshake().unwrap();
        let mut worker = JobWorker::new(dev, crate::CancellationToken::default());
        worker
            .send_lines(vec![
                "M4 S800".into(),
                "G0 X10".into(),
                "G1 X20 S900 F4000".into(),
                "M5".into(),
            ])
            .unwrap();
        let sent = fake_on.lines();
        assert_eq!(sent[0], "$$");
        assert_eq!(sent[1], "G21 G94 G1 M5 S0 F1000");
        assert_eq!(sent[2], "M4 S0");
        assert_eq!(sent[3], "G1 X10 F1000 S0");
        assert_eq!(sent[4], "G1 X20 S0 F1000");
        assert_eq!(sent[5], "M5");

        // 传输层兜底：直接写入 G28 / G30 不会下发运动，替换为无运动注释并触发告警回调；裸坐标行补 G1；G92 不误补 G1
        let blocked_events = Arc::new(Mutex::new(Vec::<DryRunBlockedCommand>::new()));
        let sink = blocked_events.clone();
        let fake_guard = FakeGrbl::new(vec!["ok".to_string(); 5]);
        let wrapped_guard = DryRunTransport::wrap(fake_guard.clone(), state.clone())
            .with_block_handler(Arc::new(move |hit| {
                sink.lock().unwrap().push(hit.clone());
            }));
        wrapped_guard.write_line("G28 X0 Y0").unwrap();
        wrapped_guard.write_line("g30").unwrap();
        wrapped_guard.write_line("G92 X0 Y0").unwrap();
        wrapped_guard.write_line("X10 Y20").unwrap();
        wrapped_guard.write_line("X30 Y40").unwrap();
        assert_eq!(
            fake_guard.lines(),
            vec![
                "; dry-run blocked G28",
                "; dry-run blocked G30",
                "G92 X0 Y0",
                "X10 Y20 G1 F1000 S0",
                "X30 Y40",
            ]
        );
        let hits = blocked_events.lock().unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].code, "G28");
        assert_eq!(hits[1].code, "G30");

        // 急停 0x18 仍直通实时通道
        let wrapped_estop = DryRunTransport::wrap(fake_on.clone(), state.clone());
        wrapped_estop
            .write_realtime(RealtimeCommand::EmergencyStop)
            .unwrap();
        assert!(fake_on.realtime().contains(&0x18));

        // 关闭开关后新连接恢复原样
        state.disable();
        let fake_off = FakeGrbl::new(["ok".to_string(), "ok".to_string()]);
        let wrapped_off = DryRunTransport::wrap(fake_off.clone(), state.clone());
        wrapped_off.write_line("M4 S800").unwrap();
        wrapped_off.write_line("G0 X10 F4000").unwrap();
        assert_eq!(fake_off.lines(), vec!["M4 S800", "G0 X10 F4000"]);
    }

    #[test]
    fn dry_run_preserves_air_assist_m7_m8_m9_commands() {
        let lines = vec![
            "G21".to_string(),
            "G90".to_string(),
            "M9".to_string(),
            "M4 S0".to_string(),
            "M8".to_string(),
            "G0 X10 Y10".to_string(),
            "G1 X20 Y10 F600 S750".to_string(),
            "S0".to_string(),
            "M9".to_string(),
            "M7".to_string(),
            "G1 X20 Y20 F500 S600".to_string(),
            "M5 S0".to_string(),
            "M9".to_string(),
            "M2".to_string(),
        ];
        let rewritten = rewrite_gcode_lines_for_dry_run(
            &lines,
            DryRunPolicy {
                max_feed_mm_min: 1000,
            },
        );
        let coolant_seq: Vec<&str> = rewritten
            .iter()
            .map(String::as_str)
            .filter(|l| matches!(*l, "M7" | "M8" | "M9"))
            .collect();
        assert_eq!(
            coolant_seq,
            vec!["M9", "M8", "M9", "M7", "M9"],
            "空跑改写必须原样保留 M7/M8/M9 气泵开关序列: {rewritten:?}"
        );
        assert!(
            rewritten
                .iter()
                .all(|l| !l.contains("S750") && !l.contains("S600")),
            "空跑改写仍须将全部激光功率强制置零: {rewritten:?}"
        );

        let state = Arc::new(DryRunState::new(1000));
        state.enable(Some(1000)).unwrap();
        let fake = FakeGrbl::new(vec!["ok".to_string(); 5]);
        let wrapped = DryRunTransport::wrap(fake.clone(), state);
        wrapped.write_line("M9").unwrap();
        wrapped.write_line("M8").unwrap();
        wrapped.write_line("G1 X10 Y10 F600 S800").unwrap();
        wrapped.write_line("M7").unwrap();
        wrapped.write_line("M9").unwrap();
        assert_eq!(
            fake.lines(),
            vec!["M9", "M8", "G1 X10 Y10 F500 S0", "M7", "M9"]
        );
    }

    #[test]
    fn dry_run_expire_if_due_fires_transition_flag_exactly_once() {
        let state = DryRunState::new(1600);
        assert!(!state.expire_if_due_at(1000).1);
        state.enable_at(1000, Some(1600)).unwrap();
        let (mid_snap, mid_expired) = state.expire_if_due_at(1000 + DRY_RUN_TTL_SECS - 1);
        assert!(mid_snap.enabled);
        assert!(!mid_expired);

        let (due_snap, due_expired) = state.expire_if_due_at(1000 + DRY_RUN_TTL_SECS);
        assert!(!due_snap.enabled);
        assert!(due_expired, "首次跨越 60 分钟到期点应报告状态翻转");

        let (after_snap, after_expired) = state.expire_if_due_at(1000 + DRY_RUN_TTL_SECS + 5);
        assert!(!after_snap.enabled);
        assert!(!after_expired, "已到期关闭后再次结算不得重复触发到期事件");

        // 即使传输层 active_policy_at 先一步观察到满 60 分钟到期，待消费提醒标记也不得被吞掉
        state.enable_at(2000, Some(1600)).unwrap();
        assert!(state.active_policy_at(2000 + DRY_RUN_TTL_SECS).is_none());
        let (_, consumed_after_policy) = state.expire_if_due_at(2000 + DRY_RUN_TTL_SECS + 1);
        assert!(
            consumed_after_policy,
            "传输层先一步结算到期不得吞掉守护线程的单次到期提醒"
        );
        assert!(!state.expire_if_due_at(2000 + DRY_RUN_TTL_SECS + 2).1);
    }

    #[test]
    fn dry_run_dollar_commands_are_whitelisted_and_control_bytes_blocked() {
        // 默认拒绝：FluidNC 无 `=` 长命令与刀路内嵌 `$I` 之外的未知 `$` 指令都拦截
        for line in [
            "$Settings/Erase",
            "$GCode/Check",
            "$WiFi/Disconnect",
            "$Alarm/Disable",
            "$Alarm/Send",
            "$ME",
            "$MD=X",
            "$ (c) Settings / Erase",
            "$G",
            "$#",
        ] {
            let hit = detect_dry_run_blocked_line_for_transport(line)
                .unwrap_or_else(|| panic!("{line} 必须在空跑传输层被拦截"));
            assert_eq!(hit.kind, DryRunBlockedKind::FirmwareExecBypass, "{line}");
            assert!(
                detect_dry_run_blocked_line(line).is_some(),
                "{line} 必须在空跑文件预检被拦截"
            );
        }
        // 主机自己会发的指令照常放行
        for line in ["$$", "$CD", "$I", "$X", "$H", "$HX", "$HXY", "$ / I", "$cd"] {
            assert!(
                detect_dry_run_blocked_line_for_transport(line).is_none(),
                "{line} 是主机自身指令，不得拦截"
            );
        }
        for line in [
            "$SD/Run=/sd/moss_a.gcode",
            "$File/ShowHash=/sd/moss_a.gcode",
            "$RI=200",
        ] {
            assert!(
                detect_dry_run_blocked_line_for_transport(line).is_none(),
                "{line} 是传输层规范指令，不得拦截"
            );
            assert!(
                detect_dry_run_blocked_line(line).is_some(),
                "{line} 出现在刀路文件里仍须拦截"
            );
        }
        // 控制字符：内嵌换行会让第二行躲过检查，DEL / 退格会擦掉改写后的 S0
        for line in [
            "G1 X10 ; ok\nM3 S1000",
            "G1 X10\rM3 S1000",
            "M3 S500\u{7f}999",
            "M3 S500\u{8}9",
        ] {
            let hit = detect_dry_run_blocked_line_for_transport(line)
                .unwrap_or_else(|| panic!("{line:?} 含控制字符必须拦截"));
            assert_eq!(hit.code, "CTRL", "{line:?}");
        }
        // 块删除符 `/` 与行内 `%`：固件丢掉 `/` 后 `/$20=0`、`F9/000` 会绕过空跑改写
        for line in [
            "/$20=0",
            "/$J=G91 X500 F9000",
            "G1 X10 F9/000 S0",
            "G1 X5%00",
        ] {
            let hit = detect_dry_run_blocked_line_for_transport(line)
                .unwrap_or_else(|| panic!("{line} 含 / 或行内 % 必须拦截"));
            assert_eq!(hit.code, "BLOCK_DELETE", "{line}");
        }
        // 工作台带机械坐标保护的移头点动 `$J=G53 G91 ...` 不拦截，只改写限速
        assert!(detect_dry_run_blocked_line_for_transport("$J=G53 G91 X5 F4000").is_none());
        assert!(detect_dry_run_blocked_line("$J=G53 G91 X5 F4000").is_none());
        // 拦截后写给固件的注释必须是纯 ASCII（经典 GRBL 把 ≥0x80 字节当实时倍率指令）
        for line in [
            "G1 X10\rM3 S1",
            "/$20=0",
            "$Settings/Erase",
            "(c) [ESP700]/sd/a.nc",
        ] {
            let hit = detect_dry_run_blocked_line_for_transport(line).unwrap();
            assert!(
                hit.blocked_comment().is_ascii(),
                "{line} -> {}",
                hit.blocked_comment()
            );
            assert!(!hit.user_message().is_empty());
        }
        assert!(detect_dry_run_blocked_line_for_transport("G1 X10 F500\r\n").is_none());
        assert!(detect_dry_run_blocked_line_for_transport("G1\tX10").is_none());
    }

    #[test]
    fn dry_run_handles_comment_prefixed_jog_and_blocks_obfuscated_dollar_exec() {
        let rewritten =
            rewrite_gcode_line_for_dry_run("(lead; note) $ J = G91 X10 F9000 S800", 500);
        assert_eq!(rewritten, "(lead; note) $ J = G91 X10 F500 S0");
        assert_eq!(
            rewrite_gcode_line_for_dry_run("$/J=G91 X10 F9000 S800", 500),
            "$/J=G91 X10 F500 S0"
        );
        assert_eq!(
            rewrite_gcode_line_for_dry_run("$//J=G91 X10 F9000 S800", 500),
            "$//J=G91 X10 F500 S0"
        );
        assert_eq!(
            rewrite_gcode_line_for_dry_run("(lead; ok) $ / (c) / J = G91 X10 F9000 S800", 500),
            "(lead; ok) $ / (c) / J = G91 X10 F500 S0"
        );
        // 首个 `)` 即闭合括号注释（对齐固件非嵌套规则）
        assert_eq!(
            rewrite_gcode_line_for_dry_run("(a (b) G1 X10 F9000 S800", 500),
            "(a (b) G1 X10 F500 S0"
        );
        assert_eq!(
            detect_dry_run_blocked_line("(a (b) G28 X0")
                .expect("非嵌套括号后的 G28 必须被空跑拦截")
                .code,
            "G28"
        );

        for (jog_line, expected_code) in [
            ("(c) $J=G20 X1 F1000", "G20"),
            ("(c) $ J = G28 X0", "G28"),
            ("$/J=G20 G91 X10 F9000 S800", "G20"),
            ("$//J=G20 G91 X10 F9000 S800", "G20"),
            ("$/J=G28 X0", "G28"),
            ("$///J=G30 X0", "G30"),
        ] {
            let hit = detect_dry_run_blocked_line(jog_line)
                .unwrap_or_else(|| panic!("{jog_line} 必须被空跑预检拦截"));
            assert_eq!(hit.code, expected_code, "{jog_line}");
            let tr_hit = detect_dry_run_blocked_line_for_transport(jog_line)
                .unwrap_or_else(|| panic!("{jog_line} 必须被传输层拦截"));
            assert_eq!(tr_hit.code, expected_code, "{jog_line}");
        }

        for obfuscated in [
            "(c) $SD/Run=/sd/evil.nc",
            "$/SD/Run=/sd/evil.nc",
            "$//SD/Run=/sd/evil.nc",
            "(c) $SD/Run=(c)/sd/moss_spoof.nc",
            "$ S D / R u n = /sd/moss_spoof.nc",
            "$SD/Run=/sd/moss_../evil.nc",
            "$File/ShowHash=/sd/moss_../evil.nc",
            "$/RI=200",
            "(c) $RI=200",
            "(c) $LocalFS/Run=/a.nc",
            "$//LocalFS/Format",
            "(c) $Macro1",
            "(c) $ RM = 2",
            "(c) $ R M 1",
            "(c) $RM\t1",
            "(c) $ N 2 = G1 X50 S1000",
            "$020=0",
            "$+20=0",
            "$20.0=0",
            "$032=0",
            "$030=1",
            "$100=800",
            "$//axes/x/soft_limits=false",
            "$Control/SafetyDoorPin=NO_PIN",
            "$PWM/Hz=1000",
            "$Stepping/Engine=RMT",
            "$NVX",
            "$C",
            "$SLP",
            "$MD",
            "$/MD",
            "$//Motor/Disable",
            "$\x0bNVX",
            "$\x0bSLP",
            "$\x01LocalFS/Format",
            "$\u{3000}NVX",
            "\x01$RI=200",
            "  $RI=200",
            "$File/ShowHash=/sd/moss_a.gcode ; trailing",
            "$ESP220/sd/evil.nc",
            "[ESP220]/sd/evil.nc",
            "[ESP700]/sd/evil.nc",
            "\x01[ESP700]/sd/evil.nc",
            "\x07[ESP444]RESTART",
            "[ESP401]P=20 T=I V=0",
            "[ESP444]RESTART",
            "[ESP215]",
            "[ESP710]FORMAT",
            "(note; ok) [ESP700]/sd/evil.nc",
        ] {
            assert!(
                detect_dry_run_blocked_line(obfuscated).is_some(),
                "预检必须拦截混淆系统指令: {obfuscated:?}"
            );
            assert!(
                detect_dry_run_blocked_line_for_transport(obfuscated).is_some(),
                "传输层同样必须拦截混淆系统指令（含伪装 /sd/moss_ 与控制字节前缀）: {obfuscated:?}"
            );
        }

        // 文件预检（allow_moss_rewritten_sd_run=false）严禁放行内嵌 $SD/Run / $File/ShowHash / $RI
        for host_only_cmd in [
            "$SD/Run=/sd/moss_dryrun.gcode",
            "$File/ShowHash=/sd/moss_dryrun.gcode",
            "$RI=200",
            "$RI=0",
        ] {
            assert!(
                detect_dry_run_blocked_line(host_only_cmd).is_some(),
                "文件预检不得放行主机内部指令: {host_only_cmd}"
            );
            assert!(
                detect_dry_run_blocked_line_for_transport(host_only_cmd).is_none(),
                "传输层必须豁免主机自身下发的规范无注释指令: {host_only_cmd}"
            );
        }
    }

    #[test]
    fn dry_run_transport_allows_end_to_end_fluidnc_sd_sequence_and_blocks_under_numbered_wire() {
        use std::time::Duration;

        let blocked_hits: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let hits_sink = blocked_hits.clone();
        let expected_sha = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let fake = FakeGrbl::new(
            [
                "$30=1000",
                "$32=1",
                "ok",
                "axes:",
                "  x:",
                "use_line_numbers: true",
                "ok",
                "[VER:3.7 FluidNC v3.7.17:]",
                "ok",
                "ok", // $RI=200
                &format!(
                    "{{\"signature\":{{\"algorithm\":\"SHA2-256\",\"value\":\"{expected_sha}\"}}}}"
                ),
                "ok", // $File/ShowHash
                "<Run|MPos:1,0,0|SD:50.00,/sd/moss_wf1_01234567.gcode>",
                "ok", // deferred $SD/Run ok
                "<Idle|MPos:10,0,0>",
                "ok", // $RI=0
            ]
            .map(str::to_owned),
        );
        let transport = DryRunTransport::with_policy(fake.clone(), DryRunPolicy::new(1600))
            .with_block_handler(Arc::new(move |hit| {
                hits_sink.lock().unwrap().push(hit.code.to_owned());
            }));
        let mut dev = DeviceConnection::new(transport);
        dev.handshake().expect("handshake under DryRunTransport");
        assert_eq!(dev.load_features(Duration::from_millis(200)), Ok(true));
        assert!(dev.query_identity(Duration::from_millis(200)).is_some());
        assert_eq!(dev.enable_auto_report(200), Ok(true));
        assert_eq!(
            dev.verify_sd_file_hash(
                "/sd/moss_wf1_01234567.gcode",
                expected_sha,
                Duration::from_millis(300),
            ),
            Ok(true)
        );
        assert_eq!(
            dev.run_sd_file_or_cancel(
                "/sd/moss_wf1_01234567.gcode",
                Duration::from_secs(2),
                None,
                None,
            ),
            Ok(true)
        );
        assert_eq!(dev.disable_auto_report_checked(None), Ok(true));
        assert!(
            blocked_hits.lock().unwrap().is_empty(),
            "主机自身下发的 $$ / $CD / $I / $RI / $File/ShowHash / $SD/Run 严禁被空跑传输层误拦"
        );

        // use_line_numbers: true + scale_factor != 1.0 下，漏进 JobWorker 的 [ESP...] 与 (c) $... 严禁被包上 `N1 ` 绕过 DryRunTransport
        let blocked_worker_hits: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let worker_sink = blocked_worker_hits.clone();
        let fake_stream = FakeGrbl::new(
            [
                "ok", // $RI=200
                "ok", // preamble
                "ok", // blocked [ESP]
                "ok", // blocked $SD/Run
                "ok", // rewritten G1
                "ok", // G4 P0
                "<Idle|MPos:10,10,0>",
                "ok", // $RI=0
            ]
            .map(str::to_owned),
        );
        let tr_stream = DryRunTransport::with_policy(fake_stream.clone(), DryRunPolicy::new(1000))
            .with_block_handler(Arc::new(move |hit| {
                worker_sink.lock().unwrap().push(hit.code.to_owned());
            }));
        let mut dev_stream = DeviceConnection::new(tr_stream);
        dev_stream.state = crate::DeviceState::Ready;
        dev_stream.features = Some(crate::MachineFeatures {
            use_line_numbers: true,
            ..Default::default()
        });
        let mut worker = JobWorker::new(dev_stream, crate::CancellationToken::default())
            .with_scale_factor(0.255);
        let sent = worker
            .send_lines(vec![
                "[ESP700]/sd/S1000.nc".to_owned(),
                "(c) $SD/Run=/sd/evil.nc".to_owned(),
                "G1 X10 Y10 F3000 S800".to_owned(),
            ])
            .expect("dry-run fallback replaces blocked lines with harmless comments");
        assert_eq!(sent, 3);
        assert_eq!(
            *blocked_worker_hits.lock().unwrap(),
            vec!["[ESP]".to_owned(), "$SD/Run".to_owned()],
            "use_line_numbers=true 时不得给系统命令前插 N 行号掩盖传输层兜底拦截"
        );
        let wire = fake_stream.lines();
        assert!(
            wire.iter().any(|l| l == "; dry-run blocked [ESP]"),
            "{wire:?}"
        );
        assert!(
            wire.iter().any(|l| l == "; dry-run blocked $SD/Run"),
            "{wire:?}"
        );
        assert!(
            !wire
                .iter()
                .any(|l| l.contains("[ESP700]") || l.contains("evil.nc")),
            "被拦截的系统命令原文绝不能落到物理传输层: {wire:?}"
        );
    }
}
