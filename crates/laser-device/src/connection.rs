mod job;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

pub use job::{CancellationToken, JobProgress, JobWorker, rescale_gcode_line_s};

use crate::{
    DeviceTransport, FLUIDNC_CHANNEL_RX_WINDOW, GRBL_CLASSIC_RX_WINDOW, MAX_RX_WINDOW,
    MachineActivity, MachineFeatures, MachineLimits, RealtimeCommand, SdProgress, StatusReport,
    extract_device_explanation, is_reset_banner, parse_fluidnc_yaml, parse_grbl_settings_limits,
    parse_status_report, validate_gcode_line,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceState {
    Disconnected,
    Ready,
    Hold,
    Alarm,
    Lost,
}

/// `$RI` 设置的常规应答等待时间。
const AUTO_REPORT_ACK_TIMEOUT: Duration = Duration::from_secs(2);
/// `$RI` 应答超时后补发 `G4 P0` 同步时，收齐两个终止应答的额外时限。
const AUTO_REPORT_RESYNC_TIMEOUT: Duration = Duration::from_secs(3);

/// 字符计数流控窗口（2026-11-05 修订）。
///
/// `Bf:` 第二个数是**此刻剩余**的 RX 字节，不是总容量；任何时刻剩余值都不超过容量，
/// 所以观测到的最大剩余值是容量的安全下界，在顺序信道没有未确认字节时观测到的值就等于容量。
/// - `idle_confirmed`：窗口 = 最大剩余 − 1（经典 GRBL 空闲报 128、实际可存 127），可低于初始猜测；
/// - 只有发送中的观测：窗口 = max(初始猜测, 最大剩余 − 1)，只升不降；
/// - 始终不超过 `cap`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RxWindow {
    guess: usize,
    max_free_seen: Option<usize>,
    idle_confirmed: bool,
    cap: usize,
}

impl RxWindow {
    fn observe(&mut self, free: usize, idle: bool) {
        self.max_free_seen = Some(self.max_free_seen.map_or(free, |seen| seen.max(free)));
        self.idle_confirmed |= idle;
    }

    fn size(&self) -> usize {
        let observed = self.max_free_seen.map(|free| free.saturating_sub(1));
        let size = match observed {
            Some(observed) if self.idle_confirmed => observed,
            Some(observed) => self.guess.max(observed),
            None => self.guess,
        };
        size.min(self.cap)
    }
}

pub struct DeviceConnection<T: DeviceTransport> {
    pub transport: T,
    pub state: DeviceState,
    pub last_response_at: Instant,
    pub max_spindle_speed: Option<f64>,
    /// `$10` / `$Report/Status` 掩码：bit0 = MPos(1)/WPos(0)，bit1 = 附带 `Bf:` 缓冲字段。
    /// FluidNC 出厂默认 1，此时状态报告不带 `Bf:`，字符计数流控无法自适应。
    pub report_status_mask: Option<u32>,
    /// `$CD` 读到的 FluidNC 配置特性；`None` 表示不是 FluidNC 或未读取。
    pub features: Option<MachineFeatures>,
    /// 当前通道已通过 `$RI=<ms>` 开启固件自动上报的周期；0 表示未开启。
    pub auto_report_ms: u32,
    /// SD 脱机作业进行中：固件会丢弃本通道的顺序指令，只接受实时单字节。
    pub sd_job_active: bool,
    /// 最近一条固件附带的人类可读说明（`[MSG:INFO: ALARM: ...]` / `[MSG:ERR: ...]`），
    /// 用于给随后的 `ALARM:N` / `error:N` 补充原因。
    last_explanation: Option<String>,
    /// 流式发送或脱机监控期间绑定的实时进度槽位：收到 `<...>` 状态报告时自动同步最新坐标报文。
    progress_sink: Option<Arc<JobProgress>>,
    /// 顺序信道没有未确认字节时 `Bf:` 报告的最大剩余 RX 字节，即设备 RX 缓冲的真实容量；
    /// `None` 表示尚未观测到。由预检 `?` 与完成等待阶段记录，字符计数窗口据此确定。
    pub rx_capacity_observed: Option<usize>,
    /// 机器 X/Y 行程：握手 `$$` 的 `$130/$131`，FluidNC `$CD` 的 `max_travel_mm` 按字段覆盖合并。
    /// 发送前用来复核任务范围（2026-11-06）；都没有时为空，调用方跳过该项检查。
    pub travel_limits: MachineLimits,
    /// 最近一次状态报告里的机床坐标 `MPos`（用于断点续雕在 `0x18` 复位后精确重建 `G92` 偏移）。
    pub last_mpos: Option<(f64, f64, f64)>,
    /// 最近一次 `cancel()` 发送 `0x18` 前观测到的状态报告（用于评估规划器队列剩余深度）。
    pub last_cancel_report: Option<StatusReport>,
    /// 最近一次 `0x18` 发出后等待固件复位横幅的三态结果。
    pub last_post_reset_banner: Option<PostResetBannerOutcome>,
    /// `$CD` / `$RI` 超时且未能排空终止应答后置位，阻止后续顺序发送消费迟到的 `ok`。
    sequential_channel_dirty: bool,
    /// 最近一次 `$$` 握手已收到设置行、却没读到它的终止 `ok`（超时或中途插入 `ALARM:`）：
    /// 固件随后还会补发这条 `ok`，脏信道上按 `ok` 计数确认时不能把它当成后续指令的回执。
    handshake_settings_ok_pending: bool,
}

impl<T: DeviceTransport> DeviceConnection<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            state: DeviceState::Disconnected,
            last_response_at: Instant::now(),
            max_spindle_speed: None,
            report_status_mask: None,
            features: None,
            auto_report_ms: 0,
            sd_job_active: false,
            last_explanation: None,
            progress_sink: None,
            rx_capacity_observed: None,
            travel_limits: MachineLimits::default(),
            last_mpos: None,
            last_cancel_report: None,
            last_post_reset_banner: None,
            sequential_channel_dirty: false,
            handshake_settings_ok_pending: false,
        }
    }

    pub fn state(&self) -> DeviceState {
        self.state
    }

    /// 当前会话顺序信道是否已完整收齐终止应答、未锁存急停且未断连/复位（`$RI` 已关闭），可安全归还到持久长连接槽位复用。
    pub fn is_channel_clean_for_reuse(&self) -> bool {
        !self.sequential_channel_dirty
            && self.auto_report_ms == 0
            && !self.transport.is_estop_latched()
            && !matches!(self.state, DeviceState::Disconnected | DeviceState::Lost)
    }

    /// 最近一次 `$$` 握手的设置输出是否还欠一个终止 `ok`（见 `handshake_settings_ok_pending` 字段说明）。
    pub fn handshake_settings_ok_pending(&self) -> bool {
        self.handshake_settings_ok_pending
    }

    pub fn set_progress_sink(&mut self, sink: Option<Arc<JobProgress>>) {
        self.progress_sink = sink;
    }

    /// 当前会话实测的气泵能力（r95 ③）：仅在 `$CD` 成功读回时取 FluidNC 配置三态；
    /// 标准 GRBL（`$CD` 返回 `error:3`，`features = None`）或尚未读取时一律为 `Unknown`，不猜。
    pub fn air_assist_capability(&self) -> crate::AirAssistCapability {
        self.features
            .as_ref()
            .map_or(crate::AirAssistCapability::Unknown, |f| f.air_assist)
    }

    /// 底层顺序写出失败时标记通道已脏，并在未锁存急停时置为断连（防止半截写失败句柄被误判可复用归还长连接）。
    fn mark_write_failed(&mut self) {
        if !self.transport.is_estop_latched() {
            self.state = DeviceState::Disconnected;
        }
        self.sequential_channel_dirty = true;
    }

    /// 记录固件说明行；返回是否为说明行。
    fn note_line(&mut self, line: &str) -> bool {
        if let Some(text) = extract_device_explanation(line) {
            self.last_explanation = Some(text);
            return true;
        }
        false
    }

    /// 把 `ALARM:N` / `error:N` 与之前收到的说明行拼成一条错误信息。
    fn explain(&mut self, code_line: &str) -> String {
        match self.last_explanation.take() {
            Some(text) => format!("{code_line} ({text})"),
            None => code_line.to_string(),
        }
    }

    /// 状态报告是否带 `Bf:`：`$10` bit1。未知（非 GRBL 兼容设置）时返回 `None`。
    pub fn reports_buffer_state(&self) -> Option<bool> {
        self.report_status_mask.map(|mask| mask & 0b10 != 0)
    }

    /// 字符计数流控的当前窗口（字节，2026-11-05 修订）。
    ///
    /// - 已在顺序信道空闲时观测到 `Bf:`：窗口 = 观测到的最大剩余字节 − 1（经典 GRBL 空闲报 128、
    ///   环形缓冲只能存 127），不再叠加任何高于设备报告值的下限；
    /// - 尚未观测：经 `$CD` 确认是 FluidNC 时取 `min(传输层建议, 256)`，否则一律 `min(传输层建议, 127)`；
    /// - 固件不报 `Bf:`（`$10` 缺 bit1）时上限 256，其余情况硬上限 [`MAX_RX_WINDOW`]。
    pub fn effective_rx_window(&self, transport_default: usize) -> usize {
        self.rx_window(self.rx_window_guess(transport_default))
            .size()
    }

    /// 未观测到设备容量时的保守初始窗口。
    fn rx_window_guess(&self, transport_default: usize) -> usize {
        let limit = if self.features.is_some() {
            FLUIDNC_CHANNEL_RX_WINDOW
        } else {
            GRBL_CLASSIC_RX_WINDOW
        };
        transport_default.min(limit)
    }

    fn rx_window(&self, guess: usize) -> RxWindow {
        let cap = if self.reports_buffer_state() == Some(false) {
            FLUIDNC_CHANNEL_RX_WINDOW
        } else {
            MAX_RX_WINDOW
        };
        RxWindow {
            guess: guess.min(cap),
            max_free_seen: self.rx_capacity_observed,
            idle_confirmed: self.rx_capacity_observed.is_some(),
            cap,
        }
    }

    /// 顺序信道无未确认字节时收到的 `Bf:` 剩余值即 RX 缓冲容量，取历史最大值。
    fn record_idle_rx_free(&mut self, report: &StatusReport) {
        if let Some(free) = report.rx_buffer_free {
            self.rx_capacity_observed = Some(
                self.rx_capacity_observed
                    .map_or(free, |seen| seen.max(free)),
            );
        }
    }

    pub fn handshake(&mut self) -> Result<(), String> {
        self.handshake_with_deadline(Duration::from_secs(3))
            .map(|_| ())
    }

    /// 有界握手：消费完整 `$$` 响应直到终止 `ok`，避免旧 ACK 被下一条命令使用。
    /// 读超时视为"设备沉默"继续等待；EOF 视为断开。返回收到的设置行。
    ///
    /// USB 串口打开 ESP32 / Arduino 控制器时 DTR/RTS 电平跳变可能触发板卡软重启（约 0.8~1.5s 后才吐出
    /// `Grbl ...` 启动横幅，此前发出的首条 `$$` 会被引导程序丢弃）；而 FluidNC Telnet 建连也会先发欢迎横幅但
    /// 不会丢弃首条 `$$`（紧接着就会吐出 `$` 设置行）。因此：
    /// - 尚未收到 `$` 设置行时遇到欢迎/复位横幅只记标记，不立刻盲发第二条 `$$`（避免双份响应错位污染后续 ACK），
    ///   仅当横幅之后读超时仍未收到任何 `$` 设置行时才补发一次 `$$`；
    /// - 若已在输出 `$` 设置行中途收到复位横幅，则清空半截状态并补发一次 `$$`；
    /// - 只有真正收到了 `$` 设置行但 `$32!=1` 时才报激光模式门禁错误。
    pub fn handshake_with_deadline(&mut self, deadline: Duration) -> Result<Vec<String>, String> {
        self.handshake_with_deadline_cancellable(deadline, None)
    }

    pub fn handshake_with_deadline_cancellable(
        &mut self,
        deadline: Duration,
        cancel: Option<&CancellationToken>,
    ) -> Result<Vec<String>, String> {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err("用户取消，未执行握手".into());
        }
        self.state = DeviceState::Disconnected;
        self.max_spindle_speed = None;
        self.report_status_mask = None;
        self.features = None;
        self.rx_capacity_observed = None;
        self.travel_limits = MachineLimits::default();
        self.last_mpos = None;
        self.last_cancel_report = None;
        self.sequential_channel_dirty = false;
        self.handshake_settings_ok_pending = false;
        self.transport.write_line("$$")?;
        let start = Instant::now();
        let mut laser_mode = None;
        let mut settings = Vec::new();
        let mut got_settings = false;
        let mut saw_reset_banner = false;
        let mut retried_after_boot = false;
        let mut terminated = false;
        let mut saw_eof = false;
        loop {
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                self.sequential_channel_dirty = true;
                return Err("用户取消，停止握手".into());
            }
            if start.elapsed() > deadline {
                break;
            }
            match self.transport.read_line() {
                Ok(Some(line)) => {
                    self.last_response_at = Instant::now();
                    if self.note_line(&line) {
                        continue;
                    }
                    if is_reset_banner(&line) {
                        saw_reset_banner = true;
                        if got_settings && !retried_after_boot {
                            retried_after_boot = true;
                            laser_mode = None;
                            settings.clear();
                            got_settings = false;
                            self.max_spindle_speed = None;
                            self.report_status_mask = None;
                            self.transport.write_line("$$")?;
                        }
                        continue;
                    }
                    if line.starts_with('$') {
                        got_settings = true;
                        settings.push(line.clone());
                    }
                    if let Some(value) = line.strip_prefix("$32=") {
                        laser_mode = Some(value.trim() == "1");
                    }
                    if let Some(value) = line.strip_prefix("$30=") {
                        self.max_spindle_speed = value
                            .trim()
                            .parse::<f64>()
                            .ok()
                            .filter(|value| value.is_finite() && *value > 0.0);
                    }
                    if let Some(value) = line.strip_prefix("$10=") {
                        self.report_status_mask = value.trim().parse::<u32>().ok();
                    }
                    if line.trim().eq_ignore_ascii_case("ok") {
                        if got_settings {
                            terminated = true;
                            break;
                        }
                        continue;
                    }
                    if line.trim().starts_with("ALARM:") {
                        // 异步插入的 `ALARM:` 不终止 `$$`：不论它先于还是夹在设置行之间到达，`$$` 的输出与终止 `ok`
                        // 都还在后面，信道一律标脏，后续确认要先跳过那个 `ok`（2026-12-11）
                        self.sequential_channel_dirty = true;
                        self.handshake_settings_ok_pending = true;
                        self.state = DeviceState::Alarm;
                        return Err(self.explain(line.trim()));
                    }
                    if line.trim().to_ascii_lowercase().starts_with("error:") {
                        if got_settings {
                            // `error:` 本身就是 `$$` 的终止应答，不再欠 `ok`，但已读的半截设置输出让信道不可复用
                            self.sequential_channel_dirty = true;
                            self.handshake_settings_ok_pending = false;
                        }
                        self.state = DeviceState::Alarm;
                        return Err(self.explain(line.trim()));
                    }
                }
                Ok(None) => {
                    saw_eof = true;
                    break;
                }
                Err(_) => {
                    if saw_reset_banner && !got_settings && !retried_after_boot {
                        retried_after_boot = true;
                        self.transport.write_line("$$")?;
                    }
                    continue;
                }
            }
        }
        if saw_eof || !terminated {
            self.sequential_channel_dirty = true;
            self.handshake_settings_ok_pending = got_settings && !saw_eof;
        }
        if laser_mode != Some(true) {
            if got_settings {
                self.state = DeviceState::Alarm;
                return Err(
                    "$32=1 固件激光模式门禁未通过，控制器已进入 Alarm 态，拒绝发送".to_string(),
                );
            }
            self.state = DeviceState::Disconnected;
            return Err(format!(
                "{}ms 内未收到 GRBL 固件设置响应（若机器刚上电重启请稍候重试；若正在执行 SD 脱机作业，固件会丢弃顺序指令，请先急停）",
                deadline.as_millis()
            ));
        }
        if !terminated {
            if saw_eof {
                self.state = DeviceState::Disconnected;
            }
            return Err("固件设置响应不完整（缺少终止 ok），拒绝发送".into());
        }
        self.state = DeviceState::Ready;
        self.travel_limits = parse_grbl_settings_limits(&settings);
        Ok(settings)
    }

    /// 握手探测阶段发送只读 `$I` 读取固件版本与 FluidNC `Machine:` 名称（r66，不移动轴、不出光）。
    /// 旧模拟固件未响应或返回 `error:3` 时静默返回 `None`；若未收齐终止应答则标记 `sequential_channel_dirty`
    /// 或 `Disconnected`，避免未排空通道被复用到持久连接。
    pub fn query_identity(&mut self, timeout: Duration) -> Option<crate::DeviceIdentity> {
        self.query_identity_cancellable(timeout, None)
    }

    /// 可取消版本的 `$I` 固件身份查询（供发送与短作业预检阶段调用）。
    /// 取消时立刻中止读取并标记顺序信道为脏，避免调用方在未响应设备上阻塞。
    pub fn query_identity_cancellable(
        &mut self,
        timeout: Duration,
        cancel: Option<&CancellationToken>,
    ) -> Option<crate::DeviceIdentity> {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return None;
        }
        if self.transport.write_line("$I").is_err() {
            self.mark_write_failed();
            return None;
        }
        let deadline = Instant::now() + timeout.min(Duration::from_millis(800));
        let mut identity = crate::DeviceIdentity::default();
        let mut terminated = false;
        let mut saw_eof = false;
        while Instant::now() < deadline {
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                self.sequential_channel_dirty = true;
                return None;
            }
            let mut rem = deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(20));
            if cancel.is_some() {
                rem = rem.min(Duration::from_millis(50));
            }
            match self.transport.read_line_timeout(rem) {
                Ok(Some(line)) => {
                    self.last_response_at = Instant::now();
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    crate::parse_device_identity_line(trimmed, &mut identity);
                    if is_reset_banner(trimmed) && !trimmed.starts_with("[VER:") {
                        self.state = DeviceState::Lost;
                        self.sequential_channel_dirty = true;
                        break;
                    }
                    if trimmed.starts_with("ALARM:") {
                        self.state = DeviceState::Alarm;
                        continue;
                    }
                    if trimmed.eq_ignore_ascii_case("ok")
                        || trimmed.to_ascii_lowercase().starts_with("error:")
                    {
                        terminated = true;
                        break;
                    }
                }
                Ok(None) => {
                    saw_eof = true;
                    break;
                }
                Err(_) => continue,
            }
        }
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            self.sequential_channel_dirty = true;
            return None;
        }
        if saw_eof {
            self.state = DeviceState::Disconnected;
            self.sequential_channel_dirty = true;
        } else if !terminated && self.state != DeviceState::Lost {
            match self.drain_until_terminator(Duration::from_millis(120), Some(&mut identity)) {
                DrainResult::Terminated => {}
                DrainResult::Disconnected => {
                    self.state = DeviceState::Disconnected;
                    self.sequential_channel_dirty = true;
                }
                DrainResult::TimedOut => {
                    self.sequential_channel_dirty = true;
                }
            }
        }
        (!identity.is_empty()).then_some(identity)
    }

    /// 握手后读取 FluidNC `$CD` 配置并缓存到 `features`。仅旧 GRBL 返回 `error:3`（不支持 `$CD`）时
    /// 静默返回 `Ok(false)` 并保持 `features = None`；复位、报警、断线或超时均返回 `Err`，
    /// 按字段叠加合并行程上限，不擦除 `$$` 已报告的其余轴或运动参数。
    pub fn load_features(&mut self, timeout: Duration) -> Result<bool, String> {
        match self.fetch_fluidnc_config(timeout)? {
            Some((limits, features)) => {
                self.travel_limits.merge_prefer(&limits);
                self.features = Some(features);
                Ok(true)
            }
            None => {
                self.features = None;
                Ok(false)
            }
        }
    }

    /// 开启 FluidNC 本通道自动状态上报（`$RI=<ms>`，最小 50ms）。仅在已确认是 FluidNC
    /// （`features` 已加载）时发送；旧 GRBL 会返回 `error:3`，此时静默关闭该功能。
    /// 必须在流式发送开始前调用并消费掉它的 `ok`，避免 ack 计数错位。
    ///
    /// 2026-11-05 修订：`$RI` 的应答在 2 秒内未到时不再直接放行（迟到的 `ok` 会被当成首行 G-code 的 ack），
    /// 而是补发 `G4 P0`（不运动、不出光）同步，按顺序应答规则在限定时间内收齐 `$RI` 与 `G4 P0`
    /// 两个终止应答后才放行；收不齐则置 `Lost` 与失步标记并返回错误，调用方不得开始流式发送。
    pub fn enable_auto_report(&mut self, interval_ms: u32) -> Result<bool, String> {
        self.enable_auto_report_cancellable(interval_ms, None)
    }

    /// 可取消版 [`Self::enable_auto_report`]：发 `$RI`、等应答及补发 `G4 P0` 同步前均复查 `cancel`，
    /// 命中后立刻中止并交由调用方走实时急停收尾。
    pub fn enable_auto_report_cancellable(
        &mut self,
        interval_ms: u32,
        cancel: Option<&CancellationToken>,
    ) -> Result<bool, String> {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err("用户取消，停止开启自动上报".into());
        }
        if self.sequential_channel_dirty {
            return Err(
                "控制器顺序信道此前未完成响应排空（$CD/$RI 超时残留），拒绝开启自动上报并禁止发送，请重连设备"
                    .into(),
            );
        }
        if self.features.is_none() {
            return Ok(false);
        }
        let interval_ms = interval_ms.max(50);
        self.transport
            .write_line(&format!("$RI={interval_ms}"))
            .inspect_err(|_| self.mark_write_failed())?;
        // 顺序信道已写出 `$RI=...`，收齐全部应答前先置脏（取消/异常退出时 fail-closed 不归还长连接）
        self.sequential_channel_dirty = true;
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err("用户取消，停止开启自动上报".into());
        }
        let mut acks = Vec::new();
        self.collect_terminal_acks(&mut acks, 1, AUTO_REPORT_ACK_TIMEOUT, cancel)?;
        if acks.is_empty() {
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                return Err("用户取消，停止同步自动上报".into());
            }
            self.transport
                .write_line("G4 P0")
                .inspect_err(|_| self.mark_write_failed())?;
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                return Err("用户取消，停止等待自动上报同步".into());
            }
            self.collect_terminal_acks(&mut acks, 2, AUTO_REPORT_RESYNC_TIMEOUT, cancel)?;
            if acks.len() < 2 {
                if cancel.is_some_and(CancellationToken::is_cancelled) {
                    return Err("用户取消，停止等待自动上报同步".into());
                }
                // 无法判断收到的应答属于哪条命令：保守地认为自动上报可能已开启，同时锁定顺序信道，防止迟到 ok 污染后续任务
                self.auto_report_ms = interval_ms;
                self.state = DeviceState::Lost;
                self.sequential_channel_dirty = true;
                return Err(format!(
                    "$RI 自动上报设置在 {}ms 内未确认，G4 P0 同步也未在 {}ms 内收齐应答，ack 计数无法对齐；未开始发送任何 G-code",
                    AUTO_REPORT_ACK_TIMEOUT.as_millis(),
                    AUTO_REPORT_RESYNC_TIMEOUT.as_millis()
                ));
            }
        }
        self.sequential_channel_dirty = false;
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err("用户取消，停止开启自动上报".into());
        }
        let enabled = acks[0].is_ok();
        self.auto_report_ms = if enabled { interval_ms } else { 0 };
        if let Some(Err(line)) = acks.get(1) {
            return Err(format!(
                "同步指令 G4 P0 被固件拒绝（{line}），未开始发送任何 G-code"
            ));
        }
        Ok(enabled)
    }

    /// 读取顺序信道的终止应答（`ok` → `Ok(())`，`error:N` → `Err`）直到凑满 `want` 个或超时。
    /// 状态报告与说明行照常分类；复位横幅 / ALARM / 断开直接返回错误。
    fn collect_terminal_acks(
        &mut self,
        acks: &mut Vec<Result<(), String>>,
        want: usize,
        timeout: Duration,
        cancel: Option<&CancellationToken>,
    ) -> Result<(), String> {
        let start = Instant::now();
        while acks.len() < want && start.elapsed() < timeout {
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                return Err("用户取消，停止等待自动上报确认".into());
            }
            match self.transport.read_line() {
                Ok(Some(line)) => {
                    self.last_response_at = Instant::now();
                    let trimmed = line.trim();
                    if trimmed.eq_ignore_ascii_case("ok") {
                        acks.push(Ok(()));
                    } else if trimmed.to_ascii_lowercase().starts_with("error:") {
                        let message = self.explain(trimmed);
                        acks.push(Err(message));
                    } else if let Err(err) = self.classify_line(&line, "设置自动上报") {
                        self.sequential_channel_dirty = true;
                        return Err(err);
                    }
                }
                Ok(None) => {
                    self.state = DeviceState::Disconnected;
                    return Err("设置自动上报时连接断开".into());
                }
                Err(_) => continue,
            }
        }
        Ok(())
    }

    /// 关闭自动上报（`$RI=0`）。尽力在窗口内消费其终止应答，若仍未收齐则标记信道未排空。
    pub fn disable_auto_report(&mut self) {
        let _ = self.disable_auto_report_cancellable(None);
    }

    /// 可取消版 [`Self::disable_auto_report`]；未取消时返回 `true`，命中取消时跳过或中止并返回 `false`。
    /// 用于未进入流式发送前的尽力清理；流式正常收尾请用 [`Self::disable_auto_report_checked`]。
    pub fn disable_auto_report_cancellable(&mut self, cancel: Option<&CancellationToken>) -> bool {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return false;
        }
        if self.auto_report_ms == 0 {
            return true;
        }
        self.auto_report_ms = 0;
        if self.transport.write_line("$RI=0").is_ok() {
            let start = Instant::now();
            let mut got_term = false;
            let mut saw_eof = false;
            while start.elapsed() < Duration::from_millis(800) {
                if cancel.is_some_and(CancellationToken::is_cancelled) {
                    self.sequential_channel_dirty = true;
                    return false;
                }
                match self.transport.read_line() {
                    Ok(Some(line)) => {
                        let trimmed = line.trim();
                        if trimmed.eq_ignore_ascii_case("ok")
                            || trimmed.to_ascii_lowercase().starts_with("error:")
                        {
                            got_term = true;
                            break;
                        }
                        if trimmed.starts_with("ALARM:") {
                            self.state = DeviceState::Alarm;
                            continue;
                        }
                        if is_reset_banner(trimmed) {
                            self.state = DeviceState::Lost;
                            self.sequential_channel_dirty = true;
                            break;
                        }
                    }
                    Ok(None) => {
                        saw_eof = true;
                        break;
                    }
                    Err(_) => continue,
                }
            }
            if saw_eof {
                self.state = DeviceState::Disconnected;
                self.sequential_channel_dirty = true;
            } else if !got_term {
                self.sequential_channel_dirty = true;
            }
        } else {
            self.mark_write_failed();
        }
        !cancel.is_some_and(CancellationToken::is_cancelled)
    }

    /// 流式正常收尾专用：发送 `$RI=0` 并严格校验终止 `ok`。
    /// 收尾窗口内出现 `ALARM:`、固件 `error:`、复位横幅、阻断引脚、连接断开或 [`AUTO_REPORT_ACK_TIMEOUT`]
    /// 未应答均返回 `Err`（与开启时同一等待窗口，Wi-Fi 上 1 秒左右的迟到应答不误判失败），
    /// 绝不吞掉收尾期故障伪报 `completed`；命中 `cancel` 时返回 `Ok(false)` 交外层走实时急停。
    pub fn disable_auto_report_checked(
        &mut self,
        cancel: Option<&CancellationToken>,
    ) -> Result<bool, String> {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Ok(false);
        }
        if self.auto_report_ms == 0 {
            return Ok(true);
        }
        self.auto_report_ms = 0;
        self.transport
            .write_line("$RI=0")
            .inspect_err(|_| self.mark_write_failed())?;
        let start = Instant::now();
        while start.elapsed() < AUTO_REPORT_ACK_TIMEOUT {
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                return Ok(false);
            }
            match self.transport.read_line() {
                Ok(Some(line)) if line.trim().eq_ignore_ascii_case("ok") => {
                    self.last_response_at = Instant::now();
                    return Ok(true);
                }
                Ok(Some(line)) => {
                    let report = match self.classify_line(&line, "关闭自动上报") {
                        Ok(rep) => rep,
                        Err(err) => {
                            if !line.trim().to_ascii_lowercase().starts_with("error:") {
                                self.sequential_channel_dirty = true;
                            }
                            return Err(err);
                        }
                    };
                    if let Some(report) = report {
                        let blocking = report.blocking_pins();
                        if !blocking.is_empty() {
                            self.state = DeviceState::Alarm;
                            return Err(format!(
                                "关闭自动上报期间检测到阻断引脚触发：{}（{}）",
                                blocking.join("、"),
                                report.raw
                            ));
                        }
                        if matches!(
                            report.activity,
                            MachineActivity::Alarm
                                | MachineActivity::Sleep
                                | MachineActivity::Check
                                | MachineActivity::Unknown
                        ) {
                            self.state = DeviceState::Alarm;
                            return Err(format!(
                                "关闭自动上报期间控制器进入异常状态：{}，需要人工核验",
                                report.raw
                            ));
                        }
                    }
                }
                Ok(None) => {
                    self.state = DeviceState::Disconnected;
                    return Err("关闭自动上报期间设备连接断开，完成状态未知".into());
                }
                Err(_) => continue,
            }
        }
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Ok(false);
        }
        self.sequential_channel_dirty = true;
        self.state = DeviceState::Lost;
        Err("关闭自动上报（$RI=0）超时未收到 ok，执行结果未知".into())
    }

    /// 主动状态轮询的间隔：已开启自动上报时放宽到两倍上报周期作为兜底，否则用调用方给定值。
    fn poll_interval(&self, default: Duration) -> Duration {
        if self.auto_report_ms > 0 {
            Duration::from_millis(u64::from(self.auto_report_ms) * 2).max(default)
        } else {
            default
        }
    }
}

enum IdleCheckError {
    Alarm(String),
    Fatal(String),
}

impl IdleCheckError {
    fn into_message(self) -> String {
        match self {
            Self::Alarm(msg) | Self::Fatal(msg) => msg,
        }
    }
}

enum DrainResult {
    Terminated,
    Disconnected,
    TimedOut,
}

impl<T: DeviceTransport> DeviceConnection<T> {
    fn drain_until_terminator(
        &mut self,
        timeout: Duration,
        mut identity_out: Option<&mut crate::DeviceIdentity>,
    ) -> DrainResult {
        let start = Instant::now();
        while start.elapsed() < timeout {
            match self.transport.read_line() {
                Ok(Some(line)) => {
                    self.last_response_at = Instant::now();
                    let trimmed = line.trim();
                    if let Some(ref mut id) = identity_out {
                        crate::parse_device_identity_line(trimmed, id);
                    }
                    if let Some(report) = parse_status_report(trimmed) {
                        self.sd_job_active = report.has_sd_job();
                        if let Some(mpos) = report.mpos {
                            self.last_mpos = Some(mpos);
                        }
                        continue;
                    }
                    if is_reset_banner(trimmed)
                        && !(identity_out.is_some() && trimmed.starts_with("[VER:"))
                    {
                        self.state = DeviceState::Lost;
                        self.sequential_channel_dirty = true;
                        return DrainResult::TimedOut;
                    }
                    if trimmed.starts_with("ALARM:") {
                        self.state = DeviceState::Alarm;
                        continue;
                    }
                    if trimmed.eq_ignore_ascii_case("ok")
                        || trimmed.to_ascii_lowercase().starts_with("error:")
                    {
                        return DrainResult::Terminated;
                    }
                }
                Ok(None) => return DrainResult::Disconnected,
                Err(_) => continue,
            }
        }
        DrainResult::TimedOut
    }
}

impl<T: DeviceTransport> DeviceConnection<T> {
    /// 自适应功率标尺检查：只要设备 $30 是合法有限正数即通过，并返回设备实际标尺（如 255.0、1000.0 等）。
    pub fn verify_job_ready_adaptive(&mut self, timeout: Duration) -> Result<f64, String> {
        self.verify_job_ready_adaptive_cancellable(timeout, None)
    }

    pub fn verify_job_ready_adaptive_cancellable(
        &mut self,
        timeout: Duration,
        cancel: Option<&CancellationToken>,
    ) -> Result<f64, String> {
        let scale = self
            .max_spindle_speed
            .ok_or_else(|| "固件未报告有效的 $30 功率标尺（缺少 $30 或非正数）".to_string())?;
        self.require_idle_typed(timeout, cancel)
            .map_err(IdleCheckError::into_message)?;
        Ok(scale)
    }

    /// 断点续雕预检：先做标准空闲检查；仅当控制器明确处于无阻断引脚的 `<Alarm>` 锁定态时，
    /// 才执行 `$X` 解锁（含等待 `after_unlock` 宏回到 Idle）再复核空闲与坐标；`Unknown` 等非 Alarm 态拒绝盲目解锁。
    pub fn verify_job_ready_for_resume(&mut self, timeout: Duration) -> Result<f64, String> {
        self.verify_job_ready_for_resume_cancellable(timeout, None)
    }

    pub fn verify_job_ready_for_resume_cancellable(
        &mut self,
        timeout: Duration,
        cancel: Option<&CancellationToken>,
    ) -> Result<f64, String> {
        let scale = self
            .max_spindle_speed
            .ok_or_else(|| "固件未报告有效的 $30 功率标尺（缺少 $30 或非正数）".to_string())?;
        match self.require_idle_typed(timeout, cancel) {
            Ok(()) => {
                // 已在 Idle 时发送 $X 为固件级空操作（立即回 ok），保持续雕契约一致
                self.send_line_wait_ack_cancellable("$X", cancel)?;
                Ok(scale)
            }
            Err(IdleCheckError::Alarm(_)) => {
                self.unlock_cancellable(cancel)?;
                self.require_idle_typed(timeout, cancel)
                    .map_err(IdleCheckError::into_message)?;
                Ok(scale)
            }
            Err(IdleCheckError::Fatal(err)) => Err(err),
        }
    }

    /// 发送 $CD 读取 FluidNC 的 YAML 配置文件并解析出机械行程与外设引脚；必须收到终止 `ok`。
    /// 仅旧 GRBL 返回 `error:3`（不支持 `$CD`）时返回 `Ok(None)`；复位、报警、断线、超时或其他错误均返回 `Err`。
    pub fn fetch_fluidnc_config(
        &mut self,
        timeout: Duration,
    ) -> Result<Option<(MachineLimits, MachineFeatures)>, String> {
        if self.sequential_channel_dirty {
            return Err("控制器顺序信道此前未排空，拒绝读取 $CD，请重连设备".into());
        }
        self.transport
            .write_line("$CD")
            .inspect_err(|_| self.mark_write_failed())?;
        let start = Instant::now();
        let mut yaml_lines = Vec::new();
        let mut terminated = false;
        let mut saw_eof = false;
        while start.elapsed() < timeout {
            match self.transport.read_line() {
                Ok(Some(line)) => {
                    self.last_response_at = Instant::now();
                    if line.trim().eq_ignore_ascii_case("ok") {
                        terminated = true;
                        break;
                    }
                    let lower = line.trim().to_ascii_lowercase();
                    if let Some(rest) = lower.strip_prefix("error:3")
                        && !rest.chars().next().is_some_and(|c| c.is_ascii_digit())
                    {
                        return Ok(None);
                    }
                    if lower.starts_with("error:") {
                        return Err(format!("读取 $CD 报错: {line}"));
                    }
                    if is_reset_banner(&line) {
                        self.state = DeviceState::Lost;
                        return Err(format!("读取 $CD 时控制器复位（{}）", line.trim()));
                    }
                    if line.trim().starts_with("ALARM:") {
                        self.sequential_channel_dirty = true;
                        self.state = DeviceState::Alarm;
                        return Err(self.explain(line.trim()));
                    }
                    if let Some(report) = parse_status_report(&line) {
                        self.sd_job_active = report.has_sd_job();
                        if let Some(mpos) = report.mpos {
                            self.last_mpos = Some(mpos);
                        }
                        continue;
                    }
                    yaml_lines.push(line);
                }
                Ok(None) => {
                    saw_eof = true;
                    break;
                }
                Err(_) => continue,
            }
        }
        if !terminated {
            if saw_eof {
                self.state = DeviceState::Disconnected;
                return Err(if yaml_lines.is_empty() {
                    "读取 $CD 时连接断开（未收到响应）".into()
                } else {
                    "读取 $CD 响应不完整（连接断开，缺少终止 ok）".into()
                });
            }
            match self.drain_until_terminator(Duration::from_millis(150), None) {
                DrainResult::Terminated => {
                    return Err("读取 $CD 超时（响应延迟已排空并丢弃，未使用半截配置）".into());
                }
                DrainResult::Disconnected => {
                    self.state = DeviceState::Disconnected;
                    return Err("读取 $CD 超时且连接已断开".into());
                }
                DrainResult::TimedOut => {
                    self.sequential_channel_dirty = true;
                    self.state = DeviceState::Lost;
                    return Err(
                        "读取 $CD 未收到终止 ok（顺序信道存在残留/失步风险，请重连设备）".into(),
                    );
                }
            }
        }
        let raw = yaml_lines.join("\n");
        Ok(Some(parse_fluidnc_yaml(&raw)))
    }

    /// 消费一行状态类响应的公共处理：记录说明行、识别复位横幅、更新 SD 作业标记。
    /// 返回 `Some(report)` 表示这是状态报告；`Err` 表示遇到必须中止的行（复位 / ALARM / error）。
    fn classify_line(&mut self, line: &str, context: &str) -> Result<Option<StatusReport>, String> {
        self.last_response_at = Instant::now();
        if self.note_line(line) {
            return Ok(None);
        }
        if is_reset_banner(line) {
            self.state = DeviceState::Lost;
            self.sd_job_active = false;
            return Err(format!(
                "控制器在{context}时复位（{}），执行结果未知；禁止自动重发",
                line.trim()
            ));
        }
        if line.trim().starts_with("ALARM:") {
            self.state = DeviceState::Alarm;
            self.sd_job_active = false;
            // 保持以 ALARM:N 开头，便于 diagnose_device_message 继续按码翻译
            return Err(self.explain(line.trim()));
        }
        if line.trim().to_ascii_lowercase().starts_with("error:") {
            return Err(self.explain(line.trim()));
        }
        if let Some(report) = parse_status_report(line) {
            self.sd_job_active = report.has_sd_job();
            if let Some(mpos) = report.mpos {
                self.last_mpos = Some(mpos);
            }
            if let Some(prog) = &self.progress_sink {
                prog.record_status_report(&report.raw);
                // 暂停状态以控制器报告为准（2026-11-18）：门开或实体保持也算暂停，`~` 被忽略时不误显示“在走”
                match report.activity {
                    MachineActivity::Held | MachineActivity::DoorOpen => {
                        prog.paused
                            .store(true, std::sync::atomic::Ordering::Release);
                    }
                    MachineActivity::Busy | MachineActivity::Idle => {
                        prog.paused
                            .store(false, std::sync::atomic::Ordering::Release);
                    }
                    _ => {}
                }
            }
            return Ok(Some(report));
        }
        Ok(None)
    }

    /// 发送前预检：`?` 一次，要求 Idle、无 SD 作业、无 E/F/D 阻断引脚。
    /// Run/Jog/Home 直接拒绝（不等待），Hold/Door/Alarm/Sleep/Check/Unknown 均拒绝并说明原因。
    fn require_idle_typed(
        &mut self,
        timeout: Duration,
        cancel: Option<&CancellationToken>,
    ) -> Result<(), IdleCheckError> {
        if self.sequential_channel_dirty {
            return Err(IdleCheckError::Fatal(
                "控制器顺序信道存在未排空残留（$CD/$RI 超时），拒绝执行任务，请重连设备".into(),
            ));
        }
        if matches!(
            self.state,
            DeviceState::Lost | DeviceState::Disconnected | DeviceState::Alarm
        ) {
            return Err(IdleCheckError::Fatal(
                "控制器在预检期间发生复位、报警或连接断开（状态异常），拒绝执行任务，请重连设备"
                    .into(),
            ));
        }
        self.transport
            .write_realtime(RealtimeCommand::StatusQuery)
            .map_err(IdleCheckError::Fatal)?;
        let start = Instant::now();
        while start.elapsed() < timeout {
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                return Err(IdleCheckError::Fatal("用户取消，停止等待控制器".into()));
            }
            match self.transport.read_line() {
                Ok(Some(line)) => {
                    let report = match self
                        .classify_line(&line, "预检")
                        .map_err(IdleCheckError::Fatal)?
                    {
                        Some(report) => report,
                        None => continue,
                    };
                    // 预检前所有顺序命令都已确认，此刻的 Bf: 剩余值就是 RX 缓冲容量
                    self.record_idle_rx_free(&report);
                    let blocking = report.blocking_pins();
                    if !blocking.is_empty() {
                        self.state = DeviceState::Alarm;
                        return Err(IdleCheckError::Fatal(format!(
                            "控制器输入引脚处于触发状态：{}（状态 {}），固件会拒绝解锁与运动，请先复位物理开关",
                            blocking.join("、"),
                            report.raw
                        )));
                    }
                    match report.activity {
                        MachineActivity::Idle if !report.has_sd_job() => {
                            self.state = DeviceState::Ready;
                            return Ok(());
                        }
                        MachineActivity::Idle => {
                            return Err(IdleCheckError::Fatal(format!(
                                "控制器正在执行 SD 脱机作业 ({})，拒绝启动新任务",
                                report.raw
                            )));
                        }
                        MachineActivity::Busy => {
                            return Err(IdleCheckError::Fatal(format!(
                                "控制器正在运行中 ({})，拒绝启动新任务",
                                report.raw
                            )));
                        }
                        MachineActivity::Held => {
                            self.state = DeviceState::Hold;
                            return Err(IdleCheckError::Fatal(format!(
                                "控制器处于进给保持 ({})，请先恢复或急停后再发送",
                                report.raw
                            )));
                        }
                        MachineActivity::DoorOpen => {
                            self.state = DeviceState::Hold;
                            return Err(IdleCheckError::Fatal(format!(
                                "安全门打开 ({})，请关门后再发送",
                                report.raw
                            )));
                        }
                        MachineActivity::Sleep => {
                            self.state = DeviceState::Alarm;
                            return Err(IdleCheckError::Fatal(format!(
                                "控制器处于休眠 ({})，需要复位唤醒",
                                report.raw
                            )));
                        }
                        MachineActivity::Check => {
                            self.state = DeviceState::Alarm;
                            return Err(IdleCheckError::Fatal(format!(
                                "控制器处于 G-code 检查模式 ({})，请先退出检查模式",
                                report.raw
                            )));
                        }
                        MachineActivity::Alarm => {
                            self.state = DeviceState::Alarm;
                            return Err(IdleCheckError::Alarm(format!(
                                "控制器尚未安全就绪：{}，需要解锁或人工核验",
                                report.raw
                            )));
                        }
                        MachineActivity::Unknown => {
                            self.state = DeviceState::Alarm;
                            return Err(IdleCheckError::Fatal(format!(
                                "控制器返回未知状态（{}），禁止自动解锁，请到设备旁人工核验",
                                report.raw
                            )));
                        }
                    }
                }
                Ok(None) => {
                    self.state = DeviceState::Disconnected;
                    return Err(IdleCheckError::Fatal(
                        "等待 Idle 时连接断开，执行结果未知".into(),
                    ));
                }
                Err(_) => continue,
            }
        }
        self.state = DeviceState::Lost;
        Err(IdleCheckError::Fatal(
            "未收到 Idle 状态，执行结果未知；禁止自动重发".into(),
        ))
    }

    /// 发送文件全部内容后，等待控制器清空规划器缓冲区并恢复 Idle 状态。
    /// Run / Jog / Home（含解锁、回零后的自动宏）持续等待；Hold / Door 也等待（用户可能恢复），
    /// Alarm / Sleep / Check 立即失败；支持取消与超时。
    /// 当控制器仍在执行长距离慢速切割（`<Run|...>` 的坐标或规划器块数持续变化）时，刷新无进展计时器，
    /// 避免 16~32 段慢切耗尽规划器缓冲超过 30 秒时被误判失联强行停机（硬上限 30 分钟兜底）。
    pub fn wait_until_idle(
        &mut self,
        timeout: Duration,
        cancel: Option<&CancellationToken>,
    ) -> Result<(), String> {
        match self.wait_until_idle_or_cancel(timeout, cancel)? {
            true => Ok(()),
            false => Err("用户取消，停止等待控制器".into()),
        }
    }

    /// 等待控制器回到 Idle：已确认空闲返回 `Ok(true)`，主动取消返回 `Ok(false)`；
    /// 读到的报警、复位、断线或超时一律作为 `Err` 返回，不与取消混淆。
    pub fn wait_until_idle_or_cancel(
        &mut self,
        timeout: Duration,
        cancel: Option<&CancellationToken>,
    ) -> Result<bool, String> {
        const MAX_ACTIVE_DRAIN: Duration = Duration::from_secs(1800);
        let start = Instant::now();
        let mut last_activity_at = start;
        let mut last_motion_sig: Option<(
            Option<(i64, i64, i64)>,
            Option<(i64, i64, i64)>,
            Option<usize>,
        )> = None;
        let hard_cap = timeout.max(MAX_ACTIVE_DRAIN);
        let mut last_poll = Instant::now();
        let interval = self.poll_interval(Duration::from_millis(200));
        self.transport
            .write_realtime(RealtimeCommand::StatusQuery)?;
        while last_activity_at.elapsed() < timeout && start.elapsed() < hard_cap {
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                return Ok(false);
            }
            if last_poll.elapsed() >= interval {
                let _ = self.transport.write_realtime(RealtimeCommand::StatusQuery);
                last_poll = Instant::now();
            }
            match self.transport.read_line() {
                Ok(Some(line)) => {
                    let report = match self.classify_line(&line, "等待完成")? {
                        Some(report) => report,
                        None => continue,
                    };
                    // 完成等待阶段同步指令已确认，顺序信道无未确认字节
                    self.record_idle_rx_free(&report);
                    match report.activity {
                        MachineActivity::Idle if !report.has_sd_job() => {
                            self.state = DeviceState::Ready;
                            return Ok(true);
                        }
                        MachineActivity::Idle | MachineActivity::Busy => {
                            let quantize = |p: (f64, f64, f64)| {
                                (
                                    (p.0 * 1000.0).round() as i64,
                                    (p.1 * 1000.0).round() as i64,
                                    (p.2 * 1000.0).round() as i64,
                                )
                            };
                            let sig = (
                                report.mpos.map(quantize),
                                report.wpos.map(quantize),
                                report.planner_free,
                            );
                            if (sig.0.is_some() || sig.1.is_some() || sig.2.is_some())
                                && let Some(prev) = last_motion_sig
                                && prev != sig
                            {
                                last_activity_at = Instant::now();
                            }
                            last_motion_sig = Some(sig);
                            std::thread::sleep(Duration::from_millis(10));
                            continue;
                        }
                        MachineActivity::Held | MachineActivity::DoorOpen => {
                            // 保持 / 门开是人为的暂停，控制器仍在回报：不算“无进展”，一直等到恢复
                            // （2026-11-18：走边框暂停去摆木板超过 30 秒曾被判超时并自动 0x18；硬上限 30 分钟兜底）
                            self.state = DeviceState::Hold;
                            last_activity_at = Instant::now();
                            std::thread::sleep(Duration::from_millis(50));
                            continue;
                        }
                        MachineActivity::Alarm
                        | MachineActivity::Sleep
                        | MachineActivity::Check
                        | MachineActivity::Unknown => {
                            self.state = DeviceState::Alarm;
                            return Err(format!(
                                "控制器进入异常状态：{}，需要人工核验",
                                report.raw
                            ));
                        }
                    }
                }
                Ok(None) => {
                    self.state = DeviceState::Disconnected;
                    return Err("等待 Idle 时连接断开，执行结果未知".into());
                }
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
            }
        }
        self.state = DeviceState::Lost;
        Err("等待控制器空闲超时，执行结果未知；禁止自动重发".into())
    }

    /// 校验 SD 卡上的文件 SHA-256 哈希值（发送 $File/ShowHash=<path> 并比对固件计算结果）。
    /// 返回 `Ok(true)` 表示固件返回了哈希并匹配；`Ok(false)` 表示固件未启用 HashFS（返回 ok 但无哈希），
    /// 调用方必须把"未做物理校验"明确告知用户；哈希不匹配或固件报错返回 `Err`。
    pub fn verify_sd_file_hash(
        &mut self,
        file_path: &str,
        expected_sha256: &str,
        timeout: Duration,
    ) -> Result<bool, String> {
        if self.sequential_channel_dirty {
            return Err("控制器顺序信道此前未排空，拒绝读取固件文件哈希，请重连设备".into());
        }
        self.transport
            .write_line(&format!("$File/ShowHash={file_path}"))
            .inspect_err(|_| self.mark_write_failed())?;
        let start = Instant::now();
        let mut got_hash: Option<String> = None;
        let mut terminated = false;
        // 2026-11-09：FluidNC 的 JSON 输出每满 100 个字符切一行（`JSONEncoder::add`），
        // `"value":"` 前缀占 46 个字符，64 位哈希必然被切成两行；Telnet 为原始分段，
        // 串口每段前加 `[JSON:`（`UartChannel::out`）。先拼起来再取值。
        let mut json = String::new();
        while start.elapsed() < timeout {
            match self.transport.read_line() {
                Ok(Some(line)) => {
                    self.last_response_at = Instant::now();
                    if self.note_line(&line) {
                        continue;
                    }
                    let trimmed = line.trim();
                    if !trimmed.eq_ignore_ascii_case("ok")
                        && !trimmed.to_ascii_lowercase().starts_with("error:")
                        && !trimmed.starts_with("ALARM:")
                        && !trimmed.starts_with("[MSG:")
                        && !trimmed.starts_with('<')
                    {
                        json.push_str(
                            line.strip_prefix("[JSON:")
                                .unwrap_or(&line)
                                .trim_end_matches(['\r', '\n']),
                        );
                    }
                    if trimmed.eq_ignore_ascii_case("ok") {
                        terminated = true;
                        break;
                    }
                    if is_reset_banner(&line) {
                        self.state = DeviceState::Lost;
                        return Err(format!(
                            "校验 SD 文件哈希时控制器复位（{}），拒绝执行",
                            trimmed
                        ));
                    }
                    if trimmed.starts_with("ALARM:") {
                        self.sequential_channel_dirty = true;
                        self.state = DeviceState::Alarm;
                        let msg = self.explain(trimmed);
                        return Err(format!("固件计算文件哈希期间触发报警: {msg}"));
                    }
                    if trimmed.to_ascii_lowercase().starts_with("error:") {
                        let msg = self.explain(trimmed);
                        return Err(format!("固件计算文件哈希失败: {msg}"));
                    }
                    if let Some(val_idx) = line.find("\"value\"")
                        && let Some(colon) = line[val_idx..].find(':')
                    {
                        let after = &line[val_idx + colon + 1..];
                        let cleaned = after
                            .trim_start_matches(|c: char| c.is_whitespace() || c == '"')
                            .split(['"', ',', '}'])
                            .next()
                            .unwrap_or("")
                            .trim();
                        if cleaned.len() == 64 && cleaned.bytes().all(|b| b.is_ascii_hexdigit()) {
                            got_hash = Some(cleaned.to_ascii_lowercase());
                        }
                    }
                }
                Ok(None) => {
                    self.state = DeviceState::Disconnected;
                    return Err("读取固件文件哈希期间设备连接断开，拒绝执行".into());
                }
                Err(_) => continue,
            }
        }
        if got_hash.is_none() {
            got_hash = sha256_from_hash_json(&json);
        }
        if !terminated {
            match self.drain_until_terminator(Duration::from_millis(150), None) {
                DrainResult::Terminated => {
                    return Err("读取固件文件哈希超时（已排空迟到终止符），拒绝执行".into());
                }
                DrainResult::Disconnected => {
                    self.state = DeviceState::Disconnected;
                    return Err("读取固件文件哈希超时且设备连接已断开，拒绝执行".into());
                }
                DrainResult::TimedOut => {
                    self.sequential_channel_dirty = true;
                    self.state = DeviceState::Lost;
                    return Err(
                        "读取固件文件哈希未收到终止 ok（顺序信道存在残留/失步风险），拒绝执行"
                            .into(),
                    );
                }
            }
        }
        match got_hash {
            Some(actual) if actual.eq_ignore_ascii_case(expected_sha256) => Ok(true),
            Some(actual) => Err(format!(
                "SD 卡文件 SHA-256 物理校验不匹配！预期 {expected_sha256}，固件计算返回 {actual}，拒绝执行"
            )),
            None => Ok(false),
        }
    }

    /// 等待 SD 卡脱机作业执行完成：
    /// 持续轮询 '?' 状态，解析形如 `<Run|...|SD:45.50,/sd/job.gcode|...>` 的进度并更新 progress；
    /// 文件读完后固件报 `SD: job.gcode: Sent`，此时进度置 100%，继续等到 Idle 且无 SD 字段才算完成。
    /// 期间本通道的顺序指令会被固件丢弃，只允许实时单字节；支持用户取消（! -> 0x18）。
    pub fn wait_until_sd_completed(
        &mut self,
        timeout: Duration,
        progress: Option<&Arc<JobProgress>>,
        cancel: Option<&CancellationToken>,
    ) -> Result<(), String> {
        self.wait_sd_job(timeout, progress, cancel, false)
    }

    /// 发 `$SD/Run=<path>` 并监控到作业结束（2026-11-09 按 FluidNC 源码修正）。
    ///
    /// FluidNC 的 `$SD/Run` 回的是推迟应答（`FileCommands.cpp` `runFile` 返回 `Error::Deferred`）：
    /// `ok` / `error:N` 要等整个文件跑完才回，期间本通道不再接收新行，实时字节照常。
    /// 因此不能用“发一行等 ok”——那会在整个作业期间既不更新进度、也看不到取消，暂停后永远等不到 ok。
    /// 这里发出后直接进入监控：看到 `SD:` 进度、运行态或推迟回来的 `ok` 才算已开始，之后回到空闲才完成；
    /// 发出后长时间空闲且没有任何开始迹象则报错。
    pub fn run_sd_file_and_wait(
        &mut self,
        remote_path: &str,
        timeout: Duration,
        progress: Option<&Arc<JobProgress>>,
        cancel: Option<&CancellationToken>,
    ) -> Result<(), String> {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err("用户取消，未启动 SD 脱机任务".into());
        }
        match self.run_sd_file_or_cancel(remote_path, timeout, progress, cancel)? {
            true => Ok(()),
            false => Err("用户取消，已停止 SD 脱机任务".into()),
        }
    }

    /// 已正常完成返回 true，主动取消返回 false，控制器异常或停机序列失败时返回错误。
    pub fn run_sd_file_or_cancel(
        &mut self,
        remote_path: &str,
        timeout: Duration,
        progress: Option<&Arc<JobProgress>>,
        cancel: Option<&CancellationToken>,
    ) -> Result<bool, String> {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Ok(false);
        }
        self.send_line(&format!("$SD/Run={remote_path}"))?;
        if let Some(p) = progress {
            p.note_first_job_line_written();
        }
        self.last_response_at = Instant::now();
        self.wait_sd_job_or_cancel(timeout, progress, cancel, true)
    }

    fn wait_sd_job(
        &mut self,
        timeout: Duration,
        progress: Option<&Arc<JobProgress>>,
        cancel: Option<&CancellationToken>,
        require_start: bool,
    ) -> Result<(), String> {
        match self.wait_sd_job_or_cancel(timeout, progress, cancel, require_start)? {
            true => Ok(()),
            false => Err("用户取消，已停止 SD 脱机任务".into()),
        }
    }

    fn wait_sd_job_or_cancel(
        &mut self,
        timeout: Duration,
        progress: Option<&Arc<JobProgress>>,
        cancel: Option<&CancellationToken>,
        require_start: bool,
    ) -> Result<bool, String> {
        /// 发出 `$SD/Run` 后这么久仍空闲且没有任何开始迹象，判定没有启动
        const START_GRACE: Duration = Duration::from_secs(5);
        if self.progress_sink.is_none()
            && let Some(p) = progress
        {
            self.progress_sink = Some((*p).clone());
        }
        let mut started = !require_start;
        let start = Instant::now();
        let mut last_poll = Instant::now();
        let interval = self.poll_interval(Duration::from_millis(500));
        self.sd_job_active = true;
        self.transport
            .write_realtime(RealtimeCommand::StatusQuery)?;
        let result = loop {
            if start.elapsed() >= timeout {
                self.state = DeviceState::Lost;
                break Err("等待 SD 任务完成超时".to_string());
            }
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                // 监控仍在运行，即使最近一份状态报告已没有 SD 字段。
                break self.cancel_with_sd_monitoring(true).map(|()| false);
            }
            if last_poll.elapsed() >= interval {
                let _ = self.transport.write_realtime(RealtimeCommand::StatusQuery);
                last_poll = Instant::now();
            }
            match self.transport.read_line() {
                Ok(Some(line)) => {
                    // 推迟应答：文件已跑完（或空文件），接下来回到空闲即完成
                    if line.trim().eq_ignore_ascii_case("ok") {
                        started = true;
                        let _ = self.transport.write_realtime(RealtimeCommand::StatusQuery);
                        last_poll = Instant::now();
                        continue;
                    }
                    let report = match self.classify_line(&line, "SD 执行") {
                        Ok(Some(report)) => report,
                        Ok(None) => continue,
                        Err(e) => break Err(e),
                    };
                    if let Some(prog) = progress {
                        prog.record_status_report(&report.raw);
                        let total = prog.total_lines.load(Ordering::Relaxed);
                        match &report.sd {
                            Some(SdProgress::Running { percent, .. }) => {
                                let sent = ((total as f64) * (percent / 100.0)).round() as usize;
                                prog.lines_sent.store(sent.min(total), Ordering::Relaxed);
                            }
                            Some(SdProgress::Sent { .. }) => {
                                prog.lines_sent.store(total, Ordering::Relaxed);
                            }
                            _ => {}
                        }
                    }
                    if report.has_sd_job() || report.activity == MachineActivity::Busy {
                        started = true;
                    }
                    match report.activity {
                        MachineActivity::Idle if !report.has_sd_job() && !started => {
                            if start.elapsed() >= START_GRACE {
                                break Err(
                                    "发出 $SD/Run 后控制器一直空闲，SD 任务没有开始（文件不存在或固件拒绝时会回 error）"
                                        .into(),
                                );
                            }
                            std::thread::sleep(Duration::from_millis(50));
                            continue;
                        }
                        MachineActivity::Idle if !report.has_sd_job() => {
                            if let Some(prog) = progress {
                                let total = prog.total_lines.load(Ordering::Relaxed);
                                prog.lines_sent.store(total, Ordering::Relaxed);
                            }
                            self.state = DeviceState::Ready;
                            break Ok(true);
                        }
                        MachineActivity::Idle | MachineActivity::Busy => {
                            std::thread::sleep(Duration::from_millis(50));
                            continue;
                        }
                        MachineActivity::Held | MachineActivity::DoorOpen => {
                            self.state = DeviceState::Hold;
                            std::thread::sleep(Duration::from_millis(50));
                            continue;
                        }
                        MachineActivity::Alarm
                        | MachineActivity::Sleep
                        | MachineActivity::Check
                        | MachineActivity::Unknown => {
                            self.state = DeviceState::Alarm;
                            break Err(format!("控制器在 SD 执行中进入异常状态：{}", report.raw));
                        }
                    }
                }
                Ok(None) => {
                    self.state = DeviceState::Disconnected;
                    break Err("等待 SD 任务完成时连接断开".into());
                }
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
            }
        };
        self.sd_job_active = false;
        result
    }

    pub fn send_line(&self, line: &str) -> Result<(), String> {
        if self.sequential_channel_dirty {
            return Err(
                "控制器顺序信道此前未排空（$CD/$RI 超时残留），拒绝发送，请重连设备".into(),
            );
        }
        if self.state != DeviceState::Ready {
            return Err(format!("设备未就绪（当前状态: {:?}）", self.state));
        }
        if self.sd_job_active {
            return Err("控制器正在执行 SD 脱机作业，固件会静默丢弃顺序指令；只允许急停/暂停/继续等实时命令".into());
        }
        validate_gcode_line(line)?;
        self.transport.write_line(job::note_unlock(self, line))
    }

    /// 发送一行并等待 `ok`/`error`。失联判定保持 500ms：若 500ms 内既无 ack 也无任何响应，
    /// 先发 `?` 心跳；心跳后再 500ms 仍无任何字节则判定失联。规划器满载导致 ack 延迟时，
    /// 状态报告 `<...>` 会持续刷新 last_response_at，因而长轨迹不会被误判失联。
    pub fn send_line_wait_ack(&mut self, line: &str) -> Result<(), String> {
        self.send_line_wait_ack_cancellable(line, None)
    }

    pub fn send_line_wait_ack_cancellable(
        &mut self,
        line: &str,
        cancel: Option<&CancellationToken>,
    ) -> Result<(), String> {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err("用户取消，停止发送".into());
        }
        match self.send_line_wait_ack_or_cancel(line, cancel)? {
            true => Ok(()),
            false => Err("用户取消，停止等待 ACK".into()),
        }
    }

    /// 已确认返回 true，主动取消返回 false。读到的报警、复位和断线仍作为错误返回。
    pub fn send_line_wait_ack_or_cancel(
        &mut self,
        line: &str,
        cancel: Option<&CancellationToken>,
    ) -> Result<bool, String> {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Ok(false);
        }
        self.send_line(line)?;
        self.last_response_at = Instant::now();
        let mut heartbeat_sent = false;
        loop {
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                return Ok(false);
            }
            let silent = self.last_response_at.elapsed();
            if silent > Duration::from_millis(500) {
                if heartbeat_sent {
                    self.state = DeviceState::Lost;
                    return Err("控制器连续 500ms 无响应，已判定失联，急停无法送达".to_string());
                }
                self.transport
                    .write_realtime(RealtimeCommand::StatusQuery)?;
                heartbeat_sent = true;
                self.last_response_at = Instant::now();
            }
            match self.transport.read_line() {
                Ok(Some(response)) if response.trim().eq_ignore_ascii_case("ok") => {
                    self.last_response_at = Instant::now();
                    return Ok(true);
                }
                Ok(Some(response)) => match self.classify_line(&response, "等待 ACK") {
                    Ok(_) => {
                        heartbeat_sent = false;
                        continue;
                    }
                    Err(e) => {
                        if !response.trim().to_ascii_lowercase().starts_with("error:") {
                            self.sequential_channel_dirty = true;
                        }
                        return Err(e);
                    }
                },
                Ok(None) => {
                    self.state = DeviceState::Disconnected;
                    return Err("设备连接在收到 ok/error 前断开".to_string());
                }
                Err(_) => continue,
            }
        }
    }

    /// 急停写出实时单字节 `0x18` 并锁存该底层传输通道（阻止后续普通顺序行，并为在途竞态行补发 `0x18`），绝不在其前面排队顺序 `M9`。
    /// GRBL 1.1 软复位会调用 `coolant_stop()` 关冷却/气泵；FluidNC 软复位是否立即关闭气泵引脚需实机核对。
    pub fn emergency_stop(&mut self) -> Result<(), String> {
        self.transport.send_latched_emergency_stop()?;
        self.state = DeviceState::Alarm;
        self.sd_job_active = false;
        self.auto_report_ms = 0;
        Ok(())
    }

    /// 主动取消作业：只走实时通道 `!` → `?` → `0x18`，不在 `0x18` 前插入顺序 `M9`（后续续雕或新任务文件头均带 `M9`）。
    /// GRBL 1.1 软复位会关闭冷却；FluidNC 软复位对气泵引脚的行为需实机核对。
    pub fn cancel(&mut self) -> Result<(), String> {
        self.cancel_with_sd_monitoring(self.sd_job_active)
    }

    fn cancel_with_sd_monitoring(&mut self, monitoring_sd: bool) -> Result<(), String> {
        // 1. 立即下发 '!' 进给保持
        let hold = self.transport.write_realtime(RealtimeCommand::FeedHold);
        // 2. 轮询 '?' 等待停稳，并在 0x18 清空队列前保留最后一份状态报告。
        let start = Instant::now();
        let timeout = Duration::from_millis(500);
        let mut pre_reset_report = None;
        let stopped = hold.and_then(|()| {
            loop {
                if start.elapsed() >= timeout {
                    break if monitoring_sd {
                        self.state = DeviceState::Lost;
                        Err("用户取消期间未能确认 SD 作业停稳，执行结果未知".to_owned())
                    } else {
                        Ok(())
                    };
                }
                if let Err(error) = self.transport.write_realtime(RealtimeCommand::StatusQuery) {
                    break Err(error);
                }
                match self.transport.read_line() {
                    Ok(Some(line)) => {
                        let parsed = match self.classify_line(&line, "等待取消停稳") {
                            Ok(report) => report,
                            Err(error) => break Err(error),
                        };
                        if let Some(report) = parsed {
                            if !monitoring_sd && let Some(mpos) = report.mpos {
                                self.last_mpos = Some(mpos);
                            }
                            let alarm = report.activity == MachineActivity::Alarm;
                            let blocking = report.blocking_pins();
                            let at_rest = report.state == "Hold:0"
                                || (report.activity == MachineActivity::Idle
                                    && !report.has_sd_job());
                            pre_reset_report = Some(report);
                            if alarm || !blocking.is_empty() {
                                self.state = DeviceState::Alarm;
                                break Err(if monitoring_sd {
                                    format!("控制器在等待 SD 取消停稳时报告报警：{line}")
                                } else {
                                    format!("控制器在等待取消停稳时报告报警或阻断：{line}")
                                });
                            }
                            if at_rest {
                                break Ok(());
                            }
                        }
                        if !monitoring_sd && line.contains("Hold:0") {
                            break Ok(());
                        }
                    }
                    Ok(None) => {
                        self.state = DeviceState::Disconnected;
                        break Err(if monitoring_sd {
                            "用户取消期间设备连接断开，SD 作业状态未知".to_owned()
                        } else {
                            "用户取消期间设备连接断开，作业状态未知".to_owned()
                        });
                    }
                    _ => {}
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        self.last_cancel_report = pre_reset_report;
        // 即使停稳过程中读到故障，也尽力写复位并保留原故障。
        let reset = self
            .transport
            .write_realtime(RealtimeCommand::EmergencyStop);
        self.auto_report_ms = 0;
        // FluidNC 在 Hold:0 且单槽 cmd_queue 已满时，pollChannels(nullptr) 每 50ms 才轮询一次实时字节；
        // 若写完 0x18 立即返回并在数毫秒内关闭旧 Telnet 连接，固件尚未读走 0x18 就会丢弃该通道，
        // 导致机器滞留在 Hold:0 且拒绝后续连接上的 $$。只要 0x18 已写出且未断线，均有界等待复位横幅回包（不覆盖 pre_reset_report）。
        if reset.is_ok() && self.state != DeviceState::Disconnected {
            let _ = self.await_post_reset_banner(POST_RESET_BANNER_WAIT_BUDGET);
        }
        if let Err(error) = stopped.and(reset) {
            // 保留明确的报警或断线状态，其他故障也必须阻断后续顺序指令。
            if matches!(self.state, DeviceState::Ready | DeviceState::Hold) {
                self.state = DeviceState::Lost;
            }
            return Err(error);
        }
        self.state = DeviceState::Alarm;
        self.sd_job_active = false;
        Ok(())
    }

    /// 写出 0x18 后在独占连接关闭前有界排空输出直到读到固件复位横幅（不改动 last_cancel_report 与 DeviceState）；
    /// 若等待期间读到 EOF，记录为 `PostResetBannerOutcome::Eof` 并向已绑定的 `JobProgress` 置位 `connection_lost`。
    pub fn await_post_reset_banner(&mut self, budget: Duration) -> PostResetBannerOutcome {
        let mut saw_any_line = false;
        let outcome = await_transport_post_reset_banner_inner(&self.transport, budget, |_| {
            saw_any_line = true;
        });
        if saw_any_line {
            self.last_response_at = Instant::now();
        }
        self.last_post_reset_banner = Some(outcome);
        if outcome == PostResetBannerOutcome::Eof
            && let Some(ref sink) = self.progress_sink
        {
            sink.connection_lost.store(true, Ordering::Release);
        }
        outcome
    }

    /// 解锁 `$X`：等 `ok`，再等到 Idle。FluidNC 在 `$X` 后会执行 `macros.after_unlock`
    /// （可能含运动），所以 ok 之后不能立刻当作就绪；`Pn:` 含 E/F 时固件会拒绝解锁。
    pub fn unlock(&mut self) -> Result<(), String> {
        self.unlock_cancellable(None)
    }

    pub fn unlock_cancellable(&mut self, cancel: Option<&CancellationToken>) -> Result<(), String> {
        self.recover_with_cancellable("$X", "解锁", Duration::from_secs(15), cancel)
    }

    /// 回零 `$H`：`Home` 状态视为忙碌持续等待；完成后还会执行 `macros.after_homing`。
    pub fn home(&mut self) -> Result<(), String> {
        self.home_cancellable(None)
    }

    pub fn home_cancellable(&mut self, cancel: Option<&CancellationToken>) -> Result<(), String> {
        if self.travel_limits.homing_enabled == Some(false) {
            return Err("固件未开启回零（$22=0），已拒绝发送 $H".into());
        }
        self.recover_with_cancellable("$H", "回零", Duration::from_secs(120), cancel)
    }

    fn recover_with_cancellable(
        &mut self,
        command: &str,
        label: &str,
        settle_timeout: Duration,
        cancel: Option<&CancellationToken>,
    ) -> Result<(), String> {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(format!("用户取消，未执行{label}"));
        }
        if self.sd_job_active {
            return Err(format!(
                "{label}拒绝执行：控制器正在执行 SD 脱机作业，请先急停"
            ));
        }
        self.state = DeviceState::Ready;
        if let Err(e) = self.send_line_wait_ack_cancellable(command, cancel) {
            if self.state == DeviceState::Ready {
                self.state = DeviceState::Alarm;
            }
            return Err(format!("{label} {command} 未被固件接受：{e}"));
        }
        let has_macro = self.features.as_ref().is_some_and(|f| match command {
            "$X" => f.has_after_unlock_macro,
            "$H" => f.has_after_homing_macro,
            _ => false,
        });
        let timeout = if has_macro {
            settle_timeout * 2
        } else {
            settle_timeout
        };
        self.wait_until_idle(timeout, cancel).map_err(|e| {
            if has_macro {
                format!("{label}后固件自动宏尚未结束或出错：{e}")
            } else {
                format!("{label}后控制器未回到 Idle：{e}")
            }
        })
    }
}

/// 从拼接后的 `$File/ShowHash` JSON（`{"signature":{"algorithm":"SHA2-256","value":"<HEX>"},...}`）
/// 取出 64 位十六进制哈希并转小写；没有或长度不对时为 None。
fn sha256_from_hash_json(json: &str) -> Option<String> {
    let after = &json[json.find("\"value\"")? + "\"value\"".len()..];
    let after = after
        .trim_start()
        .strip_prefix(':')?
        .trim_start()
        .strip_prefix('"')?;
    let value: String = after.chars().take_while(|c| *c != '"').collect();
    (value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| value.to_ascii_lowercase())
}

#[cfg(test)]
mod tests;

/// 写出 `0x18` 后释放连接前的复位横幅等待上限（覆盖 FluidNC `Hold:0` 满单槽 `cmd_queue` 时 50 ms 轮询节流；
/// 对支持 `read_line_timeout` 的 TCP / 串口传输按剩余截止时间收口，对未覆盖 `read_line_timeout` 的自定义传输上界为预算加一次读超时）。
pub const POST_RESET_BANNER_WAIT_BUDGET: Duration = Duration::from_millis(250);
/// 写出 `0x18` 后的最短保持时长（两个 FluidNC 50 ms 轮询周期），防止接收缓冲里早先残留的旧横幅提前结束等待。
pub const POST_RESET_MIN_HOLD: Duration = Duration::from_millis(100);

/// 写出 `0x18` 后在连接释放前等待固件复位横幅的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostResetBannerOutcome {
    /// 已读到复位横幅且满足最短保持时长。
    Banner,
    /// 截止时间内未读到复位横幅（连接未断）。
    Timeout,
    /// 等待期间对端关闭连接（EOF，视为连接丢失）。
    Eof,
    /// 借用在途活动作业或短 I/O 共享句柄写出 `0x18`（不争抢读取端，最短保持由句柄拥有方保证）。
    Shared,
}

impl PostResetBannerOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Banner => "banner",
            Self::Timeout => "timeout",
            Self::Eof => "eof",
            Self::Shared => "shared",
        }
    }
}

fn await_transport_post_reset_banner_inner(
    transport: &(impl DeviceTransport + ?Sized),
    budget: Duration,
    mut on_line: impl FnMut(&str),
) -> PostResetBannerOutcome {
    if transport.is_shared_realtime_only() {
        return PostResetBannerOutcome::Shared;
    }
    let started = Instant::now();
    let deadline = started + budget;
    let min_hold = budget.min(POST_RESET_MIN_HOLD);
    let mut saw_banner = false;
    loop {
        let now = Instant::now();
        if saw_banner && now.saturating_duration_since(started) >= min_hold {
            return PostResetBannerOutcome::Banner;
        }
        let target_instant = if saw_banner {
            started + min_hold
        } else {
            deadline
        };
        let Some(wait) = target_instant
            .checked_duration_since(now)
            .filter(|d| !d.is_zero())
        else {
            break;
        };
        let read_started = Instant::now();
        match transport.read_line_timeout(wait) {
            Ok(Some(line)) => {
                on_line(&line);
                if is_reset_banner(&line) {
                    saw_banner = true;
                }
            }
            Ok(None) => return PostResetBannerOutcome::Eof,
            Err(_) => {
                if read_started.elapsed() < Duration::from_millis(2)
                    && let Some(rem) = target_instant
                        .checked_duration_since(Instant::now())
                        .filter(|d| !d.is_zero())
                {
                    std::thread::sleep(rem.min(Duration::from_millis(5)));
                }
            }
        }
    }
    if saw_banner {
        PostResetBannerOutcome::Banner
    } else {
        PostResetBannerOutcome::Timeout
    }
}

/// 写出 `0x18` 后在独占传输句柄释放前有界排空输出直到读到固件复位横幅（且至少保持 `min(100ms, budget)`）。
/// 调用方必须独占 `transport` 读取端（禁止在另有活动读取线程的共享句柄上调用）。
pub fn await_transport_post_reset_banner(
    transport: &(impl DeviceTransport + ?Sized),
    budget: Duration,
) -> PostResetBannerOutcome {
    await_transport_post_reset_banner_inner(transport, budget, |_| {})
}
