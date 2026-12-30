use std::collections::VecDeque;
use std::io::{BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(doc)]
use crate::DeviceConnection;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RealtimeCommand {
    EmergencyStop,
    FeedHold,
    Resume,
    JogCancel,
    StatusQuery,
    // 进给速度倍率控制 (Feed Override)
    FeedOvrReset,       // 0x90: 恢复 100%
    FeedOvrCoarsePlus,  // 0x91: +10%
    FeedOvrCoarseMinus, // 0x92: -10%
    FeedOvrFinePlus,    // 0x93: +1%
    FeedOvrFineMinus,   // 0x94: -1%
    // 激光/主轴功率倍率控制 (Spindle/Laser Power Override)
    SpindleOvrReset,       // 0x99: 恢复 100%
    SpindleOvrCoarsePlus,  // 0x9A: +10%
    SpindleOvrCoarseMinus, // 0x9B: -10%
    SpindleOvrFinePlus,    // 0x9C: +1%
    SpindleOvrFineMinus,   // 0x9D: -1%
    // 空程快速移动倍率控制 (Rapid Override)
    RapidOvrReset,  // 0x95: 恢复 100%
    RapidOvrMedium, // 0x96: 50%
    RapidOvrLow,    // 0x97: 25%
    // 辅助吹气实时控制 (Air Assist Toggle)
    AirAssistToggle, // 0xA0: 实时切换辅助吹气
}

impl RealtimeCommand {
    pub const fn byte(self) -> u8 {
        match self {
            Self::EmergencyStop => 0x18,
            Self::FeedHold => b'!',
            Self::Resume => b'~',
            Self::JogCancel => 0x85,
            Self::StatusQuery => b'?',
            Self::FeedOvrReset => 0x90,
            Self::FeedOvrCoarsePlus => 0x91,
            Self::FeedOvrCoarseMinus => 0x92,
            Self::FeedOvrFinePlus => 0x93,
            Self::FeedOvrFineMinus => 0x94,
            Self::SpindleOvrReset => 0x99,
            Self::SpindleOvrCoarsePlus => 0x9A,
            Self::SpindleOvrCoarseMinus => 0x9B,
            Self::SpindleOvrFinePlus => 0x9C,
            Self::SpindleOvrFineMinus => 0x9D,
            Self::RapidOvrReset => 0x95,
            Self::RapidOvrMedium => 0x96,
            Self::RapidOvrLow => 0x97,
            Self::AirAssistToggle => 0xA0,
        }
    }
}

pub trait DeviceTransport: Send + Sync {
    fn write_line(&self, line: &str) -> Result<(), String>;
    fn write_realtime(&self, command: RealtimeCommand) -> Result<(), String>;
    fn read_line(&self) -> Result<Option<String>, String>;
    /// 按给定截止时长读取一行；默认退回 `read_line()`，TCP / 串口传输按 `timeout` 临时收紧底层读超时。
    fn read_line_timeout(&self, _timeout: Duration) -> Result<Option<String>, String> {
        self.read_line()
    }
    fn raw_abort_handle(&self) -> Option<Box<dyn Fn() -> Result<(), String> + Send + Sync>> {
        None
    }
    /// 立即写出急停 `0x18` 并锁存该传输通道的顺序写入端，确保任何与首次 `0x18` 竞态漏过的顺序行之后必定紧跟补发一次 `0x18`，且后续 `write_line` 一律被拒。
    /// 绝不阻塞等待正在背压的顺序写锁。
    ///
    /// 所有生产与模拟传输（[`TcpGrbl`]、[`SerialGrbl`]、[`FakeGrbl`]）及全部包装层（`Box`、`Arc`、`DryRunTransport`、`laser-api` 共享/回退/待确认包装）均覆盖实现了顺序写锁存；
    /// 此处默认实现仅作为无状态测试桩的兜底回退（优先走 `raw_abort_handle`，否则调 `write_realtime(EmergencyStop)`，无状态桩自身不含锁存字段）。
    fn send_latched_emergency_stop(&self) -> Result<(), String> {
        if let Some(raw) = self.raw_abort_handle() {
            match raw() {
                Ok(()) => return Ok(()),
                Err(raw_err) => {
                    return self
                        .write_realtime(RealtimeCommand::EmergencyStop)
                        .map_err(|rt_err| format!("{raw_err}; {rt_err}"));
                }
            }
        }
        self.write_realtime(RealtimeCommand::EmergencyStop)
    }
    /// 传输层建议的字符计数窗口上限（字节）。默认取经典 GRBL 1.1 串口可用的 127 字节；
    /// 实际窗口还要经 [`DeviceConnection::effective_rx_window`] 按设备身份与 `Bf:` 观测收紧。
    fn default_rx_buffer_size(&self) -> usize {
        GRBL_CLASSIC_RX_WINDOW
    }
    /// 当前传输通道是否启用了空跑强制策略（不出光、限速）；开启时由底层与流控层同步执行。
    fn dry_run_policy(&self) -> Option<crate::DryRunPolicy> {
        None
    }
    /// 当前传输通道是否在建连包裹时即已锁存空跑策略（锁存后即使外部开关到期或关闭也永不退回真出光）。
    /// 默认返回 `false`（fail-closed）；仅 `DryRunTransport` 与各透明包装层显式返回/转发。
    fn is_dry_run_latched(&self) -> bool {
        false
    }
    /// 是否为借用在途活动作业或 `short_io_targets` 句柄的只写实时共享包装。
    /// 为 `true` 时 [`crate::await_transport_post_reset_banner`] 不争抢读取端，直接返回 [`crate::PostResetBannerOutcome::Shared`]。
    fn is_shared_realtime_only(&self) -> bool {
        false
    }
    /// 当前传输通道的顺序写端是否已被急停 `0x18` 永久锁存（锁存后不可归还到持久长连接槽位复用）。
    fn is_estop_latched(&self) -> bool {
        false
    }
    /// 底层 TCP 通道是否已观察到对端关闭/复位连接（如 Windows `WSAECONNRESET` 10054 / `WSAECONNABORTED` 10053 / Unix `ECONNRESET` / `EPIPE` / EOF）。
    fn is_peer_closed(&self) -> bool {
        false
    }
}

/// 经典 GRBL 1.1 串口 RX 环形缓冲 `RX_BUFFER_SIZE = 128`，环形结构实际只能存 127 字节；
/// 未确认设备容量前，字符计数窗口不得超过它（2026-11-05 修订）。
pub const GRBL_CLASSIC_RX_WINDOW: usize = 127;
/// 已通过 `$CD` 确认是 FluidNC、但尚未观测到空闲 `Bf:` 时的网络初始窗口：FluidNC `Channel` 通用 256 字节。
pub const FLUIDNC_CHANNEL_RX_WINDOW: usize = 256;
/// FluidNC 每个通道同一时刻只处理一行，其余字节进行队列，上限 `4 * maxLine` = 1020 字节；
/// 新的一行开始时队列已满就整行丢弃且不回错误（FluidNC `Channel.h` `_queue_limit`、
/// `Channel.cpp` `queue_push`）。Telnet 空闲时 `Bf:` 却报约 1200，不能照单全收（2026-11-09 核对源码）。
pub const FLUIDNC_LINE_QUEUE_LIMIT: usize = 4 * 255;
/// 字符计数窗口硬上限（字节），即使设备报告更大的空闲缓冲也不超过它：
/// 取 FluidNC 行队列上限再留 4 字节余量，未确认字节永远到不了整行丢弃的边界。
pub const MAX_RX_WINDOW: usize = FLUIDNC_LINE_QUEUE_LIMIT - 4;
/// 半行续接缓冲上限：设备持续输出不带换行的数据时丢弃，避免无界增长。
const MAX_PARTIAL_LINE_BYTES: usize = 64 * 1024;
/// 限制连续拼接半行的时间；单次阻塞读取仍受传输层读超时约束。
const LINE_READ_BUDGET: Duration = Duration::from_millis(500);

/// 对端关闭、复位或中止连接时，底层 I/O 在 Windows / Unix 上会返回 `ConnectionReset`（如 Windows 10054）
/// 或 `ConnectionAborted`（10053）等错误而非 `Ok(0)`；统一归类为对端已关链，避免上层把硬断连误当作读超时空转。
fn is_peer_closed_error(kind: std::io::ErrorKind) -> bool {
    matches!(
        kind,
        std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::NotConnected
            | std::io::ErrorKind::UnexpectedEof
    )
}

/// 跨读超时保留半行的行读取器（2026-11-05 修订）。
///
/// `BufRead::read_line` 在读超时返回错误时，已从内部缓冲取出的字节只留在调用方传入的缓冲里；
/// 若每次调用都新建局部 `String`，Wi-Fi 抖动把一条 `ok` 拆成 `o` + 超时 + `k\n` 时前半截就丢了，
/// 流控的未确认计数永远对不上。这里把半行保存在读取器内，下次调用继续拼接。
pub struct LineReader<R> {
    inner: BufReader<R>,
    partial: Vec<u8>,
    dropping_oversized_line: bool,
    eof: bool,
}

impl<R: Read> LineReader<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner: BufReader::new(inner),
            partial: Vec::new(),
            dropping_oversized_line: false,
            eof: false,
        }
    }

    pub fn inner_mut(&mut self) -> &mut R {
        self.inner.get_mut()
    }

    /// `Ok(Some(line))`：完整一行（只去行尾 CR/LF，保留行首缩进）；`Ok(None)`：EOF；
    /// `Err`：读超时或单行超限丢弃错误，合法半行保留到下次调用。
    ///
    /// 2026-11-18：改用 `fill_buf` + `consume` 逐块限长，避免无 `\n` 洪流先写满内存或卡死上层截止计时。
    pub fn read_line(&mut self) -> Result<Option<String>, String> {
        self.read_line_with_budget(LINE_READ_BUDGET)
    }

    fn read_line_with_budget(&mut self, budget: Duration) -> Result<Option<String>, String> {
        if self.eof {
            return Ok(None);
        }
        let started = Instant::now();
        loop {
            if started.elapsed() >= budget {
                return Err("读取设备响应超时，已保留半行状态".into());
            }
            let chunk = match std::io::BufRead::fill_buf(&mut self.inner) {
                Ok(buf) => buf,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) if is_peer_closed_error(e.kind()) => {
                    self.eof = true;
                    &[]
                }
                Err(e) => return Err(e.to_string()),
            };
            if chunk.is_empty() {
                self.eof = true;
                if self.dropping_oversized_line {
                    self.dropping_oversized_line = false;
                    return Err(format!(
                        "设备输出超过 {MAX_PARTIAL_LINE_BYTES} 字节仍无换行，已丢弃"
                    ));
                }
                if self.partial.is_empty() {
                    return Ok(None);
                }
                // EOF 前最后一段没有换行：作为最后一行交出，下次调用再报 EOF
                return Ok(Some(Self::take_line(&mut self.partial)));
            }
            let newline_pos = chunk.iter().position(|&b| b == b'\n');
            if self.dropping_oversized_line {
                match newline_pos {
                    Some(pos) => {
                        std::io::BufRead::consume(&mut self.inner, pos + 1);
                        self.dropping_oversized_line = false;
                        continue;
                    }
                    None => {
                        let len = chunk.len();
                        std::io::BufRead::consume(&mut self.inner, len);
                        return Err(format!(
                            "设备输出超过 {MAX_PARTIAL_LINE_BYTES} 字节仍无换行，已丢弃"
                        ));
                    }
                }
            }
            match newline_pos {
                Some(pos) => {
                    let take = pos + 1;
                    if self.partial.len().saturating_add(take) > MAX_PARTIAL_LINE_BYTES {
                        std::io::BufRead::consume(&mut self.inner, take);
                        self.partial.clear();
                        return Err(format!(
                            "设备输出单行超过 {MAX_PARTIAL_LINE_BYTES} 字节，已丢弃"
                        ));
                    }
                    self.partial.extend_from_slice(&chunk[..take]);
                    std::io::BufRead::consume(&mut self.inner, take);
                    return Ok(Some(Self::take_line(&mut self.partial)));
                }
                None => {
                    let len = chunk.len();
                    if self.partial.len().saturating_add(len) > MAX_PARTIAL_LINE_BYTES {
                        std::io::BufRead::consume(&mut self.inner, len);
                        self.partial.clear();
                        self.dropping_oversized_line = true;
                        return Err(format!(
                            "设备输出超过 {MAX_PARTIAL_LINE_BYTES} 字节仍无换行，已丢弃"
                        ));
                    }
                    self.partial.extend_from_slice(chunk);
                    std::io::BufRead::consume(&mut self.inner, len);
                    continue;
                }
            }
        }
    }

    fn take_line(partial: &mut Vec<u8>) -> String {
        let bytes = std::mem::take(partial);
        // 只去行尾 CR/LF：$CD 返回的 YAML 依赖行首缩进表达层级，不能 trim 行首
        String::from_utf8_lossy(&bytes)
            .trim_end_matches(['\r', '\n'])
            .to_string()
    }
}

/// 顺序写入锁正忙且检测到急停期间刚有一行完成底层写出时，尝试拿锁补发第二个 `0x18` 的最大有界自旋时长。
/// 超时后立即返回（绝不阻塞在最长 5 秒的 TCP 写背压上拖延后续机器急停）；已在锁存前通过检查的在途写入会在 `after_write_under_lock` 自行补发第二个 `0x18`。
const ESTOP_FOLLOWUP_SPIN_BUDGET: Duration = Duration::from_millis(3);

#[derive(Default)]
struct SequentialEstopLatch {
    latched: std::sync::atomic::AtomicBool,
    seq_completed: std::sync::atomic::AtomicU64,
    followup_sent: std::sync::atomic::AtomicBool,
}

impl SequentialEstopLatch {
    fn is_latched(&self) -> bool {
        self.latched.load(std::sync::atomic::Ordering::Acquire)
    }

    fn check_before_write(&self) -> Result<(), String> {
        if self.latched.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("传输通道已锁存急停 0x18，拒绝继续写入顺序指令".into());
        }
        Ok(())
    }

    fn after_write_under_lock(&self, write_estop_on_writer: impl FnOnce()) {
        self.seq_completed
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.latched.load(std::sync::atomic::Ordering::SeqCst)
            && !self
                .followup_sent
                .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            write_estop_on_writer();
        }
    }

    fn prepare_estop(&self) -> u64 {
        let completed_before = self.seq_completed.load(std::sync::atomic::Ordering::SeqCst);
        self.followup_sent
            .store(false, std::sync::atomic::Ordering::SeqCst);
        completed_before
    }

    fn execute_estop<W>(
        &self,
        writer_mutex: &Mutex<W>,
        write_primary_estop: impl FnOnce() -> Result<(), String>,
        write_followup_estop: impl FnOnce(&mut W),
    ) -> Result<(), String> {
        let completed_before = self.prepare_estop();
        let res = write_primary_estop();
        self.latch_and_followup(writer_mutex, completed_before, write_followup_estop);
        res
    }

    fn latch_and_followup<W>(
        &self,
        writer_mutex: &Mutex<W>,
        completed_before: u64,
        write_estop: impl FnOnce(&mut W),
    ) {
        self.latched
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let try_acquire = || match writer_mutex.try_lock() {
            Ok(guard) => Some(guard),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        };
        let mut guard = try_acquire();
        if guard.is_none()
            && self.seq_completed.load(std::sync::atomic::Ordering::SeqCst) != completed_before
        {
            let deadline = Instant::now() + ESTOP_FOLLOWUP_SPIN_BUDGET;
            while Instant::now() < deadline {
                if self.followup_sent.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                if let Some(acquired) = try_acquire() {
                    guard = Some(acquired);
                    break;
                }
                // 严禁在 3ms 急停补发自旋内调用 yield_now()：macOS XNU 的 sched_yield() 会触发 10ms 优先级降权，Windows/Linux 也可能让出整段调度片，直接拖慢下一台机器 0x18。
                std::hint::spin_loop();
            }
        }
        if let Some(mut w) = guard
            && self.seq_completed.load(std::sync::atomic::Ordering::SeqCst) != completed_before
            && !self
                .followup_sent
                .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            write_estop(&mut w);
        }
    }
}

fn write_estop_bytes_and_flush(writer: &mut impl Write) {
    let _ = writer.write_all(&[0x18]);
    let _ = writer.flush();
}

pub struct TcpGrbl {
    reader: Mutex<LineReader<TcpStream>>,
    writer: Mutex<TcpStream>,
    realtime_writer: Mutex<TcpStream>,
    raw_abort_stream: Option<Arc<TcpStream>>,
    estop_latch: Arc<SequentialEstopLatch>,
    peer_closed: std::sync::atomic::AtomicBool,
}

/// `TcpGrbl::connect` 默认建连超时，防止目标离线/丢包时无期限阻塞建连锁。
pub const DEFAULT_TCP_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

impl TcpGrbl {
    pub fn connect(address: &str) -> Result<Self, String> {
        Self::connect_timeout(address, DEFAULT_TCP_CONNECT_TIMEOUT)
    }

    pub fn connect_timeout(address: &str, connect_timeout: Duration) -> Result<Self, String> {
        let addrs = address
            .to_socket_addrs()
            .map_err(|e| format!("解析地址 {address} 失败: {e}"))?;
        Self::connect_addrs_timeout(addrs, address, connect_timeout)
    }

    fn connect_host_port_timeout(
        host: &str,
        port: u16,
        connect_timeout: Duration,
    ) -> Result<Self, String> {
        let host_clean = host.trim().trim_start_matches('[').trim_end_matches(']');
        let label = if host_clean.contains(':') {
            format!("[{host_clean}]:{port}")
        } else {
            format!("{host_clean}:{port}")
        };
        let addrs = (host_clean, port)
            .to_socket_addrs()
            .map_err(|e| format!("解析地址 {label} 失败: {e}"))?;
        Self::connect_addrs_timeout(addrs, &label, connect_timeout)
    }

    fn connect_addrs_timeout(
        addrs: impl Iterator<Item = std::net::SocketAddr>,
        label: &str,
        connect_timeout: Duration,
    ) -> Result<Self, String> {
        let timeout = connect_timeout.max(Duration::from_millis(1));
        let mut last_error = format!("地址 {label} 无法解析");
        for addr in addrs {
            match TcpStream::connect_timeout(&addr, timeout) {
                Ok(stream) => {
                    stream.set_nodelay(true).map_err(|e| e.to_string())?;
                    let _ = stream.set_read_timeout(Some(LINE_READ_BUDGET));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                    return Self::from_stream(stream);
                }
                Err(e) => last_error = format!("连接 {addr} 失败: {e}"),
            }
        }
        Err(last_error)
    }

    pub fn from_stream(stream: TcpStream) -> Result<Self, String> {
        let reader = stream.try_clone().map_err(|e| e.to_string())?;
        // 读取端显式设置超时，避免静默 peer 让 read_line 无限期阻塞（心跳失联兜底前提）
        let _ = reader.set_read_timeout(Some(Duration::from_millis(500)));
        let realtime = stream.try_clone().map_err(|e| e.to_string())?;
        let raw_abort = stream.try_clone().ok().map(Arc::new);
        Ok(Self {
            reader: Mutex::new(LineReader::new(reader)),
            writer: Mutex::new(stream),
            realtime_writer: Mutex::new(realtime),
            raw_abort_stream: raw_abort,
            estop_latch: Arc::new(SequentialEstopLatch::default()),
            peer_closed: std::sync::atomic::AtomicBool::new(false),
        })
    }

    fn record_io_err(&self, err: std::io::Error) -> String {
        if is_peer_closed_error(err.kind()) {
            self.peer_closed
                .store(true, std::sync::atomic::Ordering::Release);
        }
        err.to_string()
    }

    fn write_estop_now(&self) -> Result<(), String> {
        if let Some(raw) = self.raw_abort_stream.as_ref() {
            let mut s = raw.as_ref();
            if s.write_all(&[0x18]).is_ok() {
                return Ok(());
            }
        }
        let mut writer = self
            .realtime_writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        writer
            .write_all(&[0x18])
            .map_err(|e| self.record_io_err(e))?;
        writer.flush().map_err(|e| self.record_io_err(e))
    }
}

/// 控制器在字节流任意位置（包括 `;` 注释内）都会立即执行实时单字节，所以顺序信道按整行检查。
fn contains_realtime_byte(line: &str) -> bool {
    line.bytes().any(
        |byte| matches!(byte, 0x18 | b'!' | b'~' | 0x85 | b'?' | 0x90..=0x97 | 0x99..=0x9D | 0xA0),
    )
}

impl DeviceTransport for TcpGrbl {
    fn write_line(&self, line: &str) -> Result<(), String> {
        if contains_realtime_byte(line) {
            return Err("实时单字节禁止混入顺序 G-code 信道".into());
        }
        let mut writer = self
            .writer
            .lock()
            .map_err(|_| "TCP writer lock poisoned".to_string())?;
        self.estop_latch.check_before_write()?;
        let res = (|| {
            writer
                .write_all(line.as_bytes())
                .map_err(|e| self.record_io_err(e))?;
            writer.write_all(b"\n").map_err(|e| self.record_io_err(e))?;
            writer.flush().map_err(|e| self.record_io_err(e))
        })();
        self.estop_latch.after_write_under_lock(|| {
            let _ = writer.write_all(&[0x18]);
            let _ = writer.flush();
        });
        res
    }

    fn write_realtime(&self, command: RealtimeCommand) -> Result<(), String> {
        if command == RealtimeCommand::EmergencyStop {
            return self.write_estop_now();
        }
        // Direct non-queuing send via dedicated realtime writer stream
        let mut writer = self
            .realtime_writer
            .lock()
            .map_err(|_| "TCP realtime writer lock poisoned".to_string())?;
        writer
            .write_all(&[command.byte()])
            .map_err(|e| self.record_io_err(e))?;
        writer.flush().map_err(|e| self.record_io_err(e))
    }

    fn send_latched_emergency_stop(&self) -> Result<(), String> {
        self.estop_latch.execute_estop(
            &self.writer,
            || self.write_estop_now(),
            write_estop_bytes_and_flush,
        )
    }

    fn read_line(&self) -> Result<Option<String>, String> {
        let res = self
            .reader
            .lock()
            .map_err(|_| "TCP reader lock poisoned".to_string())?
            .read_line();
        if matches!(res, Ok(None)) {
            self.peer_closed
                .store(true, std::sync::atomic::Ordering::Release);
        }
        res
    }

    fn read_line_timeout(&self, timeout: Duration) -> Result<Option<String>, String> {
        let mut guard = self
            .reader
            .lock()
            .map_err(|_| "TCP reader lock poisoned".to_string())?;
        let effective = timeout.max(Duration::from_millis(1)).min(LINE_READ_BUDGET);
        let _ = guard.inner_mut().set_read_timeout(Some(effective));
        let res = guard.read_line_with_budget(effective);
        let _ = guard.inner_mut().set_read_timeout(Some(LINE_READ_BUDGET));
        if matches!(res, Ok(None)) {
            self.peer_closed
                .store(true, std::sync::atomic::Ordering::Release);
        }
        res
    }

    fn raw_abort_handle(&self) -> Option<Box<dyn Fn() -> Result<(), String> + Send + Sync>> {
        let stream = self.raw_abort_stream.clone()?;
        let latch = self.estop_latch.clone();
        Some(Box::new(move || {
            latch
                .latched
                .store(true, std::sync::atomic::Ordering::Release);
            let mut s = stream.as_ref();
            s.write_all(&[0x18]).map_err(|e| e.to_string())
        }))
    }

    fn default_rx_buffer_size(&self) -> usize {
        MAX_RX_WINDOW
    }

    fn is_estop_latched(&self) -> bool {
        self.estop_latch.is_latched()
    }

    fn is_peer_closed(&self) -> bool {
        self.peer_closed.load(std::sync::atomic::Ordering::Acquire)
    }
}

impl DeviceTransport for Box<dyn DeviceTransport> {
    fn write_line(&self, line: &str) -> Result<(), String> {
        (**self).write_line(line)
    }
    fn write_realtime(&self, command: RealtimeCommand) -> Result<(), String> {
        (**self).write_realtime(command)
    }
    fn read_line(&self) -> Result<Option<String>, String> {
        (**self).read_line()
    }
    fn read_line_timeout(&self, timeout: Duration) -> Result<Option<String>, String> {
        (**self).read_line_timeout(timeout)
    }
    fn raw_abort_handle(&self) -> Option<Box<dyn Fn() -> Result<(), String> + Send + Sync>> {
        (**self).raw_abort_handle()
    }
    fn send_latched_emergency_stop(&self) -> Result<(), String> {
        (**self).send_latched_emergency_stop()
    }
    fn default_rx_buffer_size(&self) -> usize {
        (**self).default_rx_buffer_size()
    }
    fn dry_run_policy(&self) -> Option<crate::DryRunPolicy> {
        (**self).dry_run_policy()
    }
    fn is_dry_run_latched(&self) -> bool {
        (**self).is_dry_run_latched()
    }
    fn is_shared_realtime_only(&self) -> bool {
        (**self).is_shared_realtime_only()
    }
    fn is_estop_latched(&self) -> bool {
        (**self).is_estop_latched()
    }
    fn is_peer_closed(&self) -> bool {
        (**self).is_peer_closed()
    }
}

impl DeviceTransport for Arc<dyn DeviceTransport> {
    fn write_line(&self, line: &str) -> Result<(), String> {
        (**self).write_line(line)
    }
    fn write_realtime(&self, command: RealtimeCommand) -> Result<(), String> {
        (**self).write_realtime(command)
    }
    fn read_line(&self) -> Result<Option<String>, String> {
        (**self).read_line()
    }
    fn read_line_timeout(&self, timeout: Duration) -> Result<Option<String>, String> {
        (**self).read_line_timeout(timeout)
    }
    fn raw_abort_handle(&self) -> Option<Box<dyn Fn() -> Result<(), String> + Send + Sync>> {
        (**self).raw_abort_handle()
    }
    fn send_latched_emergency_stop(&self) -> Result<(), String> {
        (**self).send_latched_emergency_stop()
    }
    fn default_rx_buffer_size(&self) -> usize {
        (**self).default_rx_buffer_size()
    }
    fn dry_run_policy(&self) -> Option<crate::DryRunPolicy> {
        (**self).dry_run_policy()
    }
    fn is_dry_run_latched(&self) -> bool {
        (**self).is_dry_run_latched()
    }
    fn is_shared_realtime_only(&self) -> bool {
        (**self).is_shared_realtime_only()
    }
    fn is_estop_latched(&self) -> bool {
        (**self).is_estop_latched()
    }
    fn is_peer_closed(&self) -> bool {
        (**self).is_peer_closed()
    }
}

/// 串口 GRBL 传输：与 `TcpGrbl` 对等，顺序 G-code 写入与实时单字节写入使用独立的串口句柄克隆，
/// 保证背压时 `!` / `0x18` 不会被顺序写锁排挤。
pub struct SerialGrbl {
    reader: Mutex<LineReader<Box<dyn serialport::SerialPort>>>,
    writer: Mutex<Box<dyn serialport::SerialPort>>,
    realtime_writer: Mutex<Box<dyn serialport::SerialPort>>,
    raw_abort_port: Option<Arc<Mutex<Box<dyn serialport::SerialPort>>>>,
    estop_latch: Arc<SequentialEstopLatch>,
}

impl SerialGrbl {
    pub fn open(port_name: &str, baud_rate: u32) -> Result<Self, String> {
        if port_name.trim().is_empty() {
            return Err("串口名称不能为空".into());
        }
        let port = serialport::new(port_name, baud_rate)
            .dtr_on_open(false)
            .timeout(Duration::from_millis(500))
            .open()
            .map_err(|e| format!("打开串口 {port_name} 失败: {e}"))?;
        let reader = port.try_clone().map_err(|e| e.to_string())?;
        let realtime = port.try_clone().map_err(|e| e.to_string())?;
        let raw_abort = port.try_clone().ok().map(|p| Arc::new(Mutex::new(p)));
        // GRBL 上电/打开串口后会输出欢迎行，短暂等待后清空输入缓冲
        std::thread::sleep(Duration::from_millis(150));
        let _ = port.clear(serialport::ClearBuffer::Input);
        Ok(Self {
            reader: Mutex::new(LineReader::new(reader)),
            writer: Mutex::new(port),
            realtime_writer: Mutex::new(realtime),
            raw_abort_port: raw_abort,
            estop_latch: Arc::new(SequentialEstopLatch::default()),
        })
    }

    fn write_estop_now(&self) -> Result<(), String> {
        if let Some(raw) = self.raw_abort_port.as_ref() {
            let try_guard = match raw.try_lock() {
                Ok(guard) => Some(guard),
                Err(std::sync::TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) => None,
            };
            if let Some(mut guard) = try_guard
                && guard.write_all(&[0x18]).is_ok()
                && guard.flush().is_ok()
            {
                return Ok(());
            }
        }
        let mut writer = self
            .realtime_writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        writer.write_all(&[0x18]).map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())
    }
}

impl DeviceTransport for SerialGrbl {
    fn write_line(&self, line: &str) -> Result<(), String> {
        if contains_realtime_byte(line) {
            return Err("实时单字节禁止混入顺序 G-code 信道".into());
        }
        let mut writer = self
            .writer
            .lock()
            .map_err(|_| "串口 writer lock poisoned".to_string())?;
        self.estop_latch.check_before_write()?;
        let res = (|| {
            writer
                .write_all(line.as_bytes())
                .map_err(|e| e.to_string())?;
            writer.write_all(b"\n").map_err(|e| e.to_string())?;
            writer.flush().map_err(|e| e.to_string())
        })();
        self.estop_latch.after_write_under_lock(|| {
            let _ = writer.write_all(&[0x18]);
            let _ = writer.flush();
        });
        res
    }

    fn write_realtime(&self, command: RealtimeCommand) -> Result<(), String> {
        if command == RealtimeCommand::EmergencyStop {
            return self.write_estop_now();
        }
        let mut writer = self
            .realtime_writer
            .lock()
            .map_err(|_| "串口 realtime writer lock poisoned".to_string())?;
        writer
            .write_all(&[command.byte()])
            .map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())
    }

    fn send_latched_emergency_stop(&self) -> Result<(), String> {
        self.estop_latch.execute_estop(
            &self.writer,
            || self.write_estop_now(),
            write_estop_bytes_and_flush,
        )
    }

    fn read_line(&self) -> Result<Option<String>, String> {
        self.reader
            .lock()
            .map_err(|_| "串口 reader lock poisoned".to_string())?
            .read_line()
    }

    fn read_line_timeout(&self, timeout: Duration) -> Result<Option<String>, String> {
        let mut guard = self
            .reader
            .lock()
            .map_err(|_| "串口 reader lock poisoned".to_string())?;
        let effective = timeout.max(Duration::from_millis(1)).min(LINE_READ_BUDGET);
        // Windows 串口 `set_timeout` 会调用 `SetCommTimeouts` 同时改写整端口读写超时（含克隆出的实时急停写句柄），
        // 把超时缩到几毫秒可能导致横幅等待期间并发写出的第二个 `0x18` 写超时失败；因此仅在非 Windows 平台收紧底层串口读超时。
        #[cfg(not(windows))]
        let _ = guard.inner_mut().set_timeout(effective);
        let res = guard.read_line_with_budget(effective);
        #[cfg(not(windows))]
        let _ = guard.inner_mut().set_timeout(LINE_READ_BUDGET);
        res
    }

    fn raw_abort_handle(&self) -> Option<Box<dyn Fn() -> Result<(), String> + Send + Sync>> {
        let port = self.raw_abort_port.clone()?;
        let latch = self.estop_latch.clone();
        Some(Box::new(move || {
            latch
                .latched
                .store(true, std::sync::atomic::Ordering::Release);
            let mut guard = match port.try_lock() {
                Ok(guard) => guard,
                Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    return Err("串口急停句柄忙".to_string());
                }
            };
            guard.write_all(&[0x18]).map_err(|e| e.to_string())?;
            guard.flush().map_err(|e| e.to_string())
        }))
    }

    fn default_rx_buffer_size(&self) -> usize {
        GRBL_CLASSIC_RX_WINDOW
    }

    fn is_estop_latched(&self) -> bool {
        self.estop_latch.is_latched()
    }
}

/// 设备连接描述：由 HTTP 层从用户填写的连接参数构造。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionSpec {
    Tcp { host: String, port: u16 },
    Serial { port: String, baud_rate: u32 },
}

impl ConnectionSpec {
    pub fn mode(&self) -> &'static str {
        match self {
            Self::Tcp { .. } => "network",
            Self::Serial { .. } => "serial",
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Self::Tcp { host, port } => {
                let clean = host.trim().trim_start_matches('[').trim_end_matches(']');
                if clean.contains(':') {
                    format!("[{clean}]:{port}")
                } else {
                    format!("{clean}:{port}")
                }
            }
            Self::Serial { port, baud_rate } => format!("{port}@{baud_rate}"),
        }
    }

    /// 规范化设备目标键（主机名与 IPv6 转小写并补齐括号/端口，Windows `comN` / `\\.\comN` 统一为 `COMN@<baud>`）。
    pub fn canonical_target_key(&self) -> String {
        match self {
            Self::Tcp { host, port } => {
                let clean = host
                    .trim()
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .to_ascii_lowercase();
                if clean.contains(':') {
                    format!("[{clean}]:{port}")
                } else {
                    format!("{clean}:{port}")
                }
            }
            Self::Serial { port, baud_rate } => {
                format!("{}@{baud_rate}", normalize_serial_port(port))
            }
        }
    }

    /// 从登记的设备键（`host:port`、`COM3@115200` 等）还原连接参数；串口没写波特率时认不出来。
    pub fn from_target_key(key: &str) -> Option<Self> {
        match normalize_connection_target(key)? {
            NormalizedTarget::Tcp { host, port } => Some(Self::Tcp { host, port }),
            NormalizedTarget::Serial { port, baud_rate } => Some(Self::Serial {
                port,
                baud_rate: baud_rate?,
            }),
        }
    }

    pub fn matches_target(&self, recorded: &str) -> bool {
        // 旧版将 IPv6 地址与端口直接拼接。只接受当前明确目标的同一旧格式，不猜端口边界。
        if let Self::Tcp { host, port } = self
            && host.contains(':')
            && recorded
                .trim()
                .eq_ignore_ascii_case(&format!("{host}:{port}"))
        {
            return true;
        }
        let Some(parsed) = normalize_connection_target(recorded) else {
            return false;
        };
        match (self, parsed) {
            (
                Self::Tcp { host, port },
                NormalizedTarget::Tcp {
                    host: rec_host,
                    port: rec_port,
                },
            ) => host.eq_ignore_ascii_case(&rec_host) && *port == rec_port,
            (
                Self::Serial { port, baud_rate },
                NormalizedTarget::Serial {
                    port: rec_port,
                    baud_rate: rec_baud,
                },
            ) => {
                normalize_serial_port(port) == rec_port && rec_baud.is_none_or(|b| b == *baud_rate)
            }
            _ => false,
        }
    }
}

/// 解析历史或规范设备标识（如 `127.0.0.1:23`、`tcp://127.0.0.1:23`、`COM3@115200`、`serial:COM3:115200`）
/// 为结构化目标，无法识别或非法格式返回 `None`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NormalizedTarget {
    Tcp {
        host: String,
        port: u16,
    },
    Serial {
        port: String,
        baud_rate: Option<u32>,
    },
}

pub fn normalize_serial_port(port: &str) -> String {
    let trimmed = port.trim();
    let stripped = trimmed.strip_prefix(r"\\.\").unwrap_or(trimmed);
    if is_windows_com_port(stripped) {
        return format!("COM{}", &stripped[3..]);
    }
    trimmed.to_owned()
}

fn is_windows_com_port(raw: &str) -> bool {
    raw.len() >= 4
        && raw
            .get(..3)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("com"))
        && raw[3..].bytes().all(|b| b.is_ascii_digit())
}

fn parse_tcp_host_port(raw: &str) -> Option<(String, u16)> {
    let body = raw.trim().trim_end_matches('/');
    if body.is_empty() || body.chars().any(char::is_whitespace) {
        return None;
    }
    if let Some(rest) = body.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        if host.is_empty() {
            return None;
        }
        if after.is_empty() {
            return Some((host.to_ascii_lowercase(), 23));
        }
        let port = after
            .strip_prefix(':')?
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)?;
        return Some((host.to_ascii_lowercase(), port));
    }
    if let Some((host, port_str)) = body.rsplit_once(':') {
        if host.is_empty() || host.contains(':') || host.contains('/') {
            return None;
        }
        let port = port_str.parse::<u16>().ok().filter(|&p| p > 0)?;
        return Some((host.to_ascii_lowercase(), port));
    }
    if body.contains('/') {
        return None;
    }
    Some((body.to_ascii_lowercase(), 23))
}

pub fn normalize_connection_target(raw: &str) -> Option<NormalizedTarget> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("tcp://") {
        let (host, port) = parse_tcp_host_port(&trimmed[6..])?;
        return Some(NormalizedTarget::Tcp { host, port });
    }
    if lower.starts_with("network:") {
        let (host, port) = parse_tcp_host_port(&trimmed[8..])?;
        return Some(NormalizedTarget::Tcp { host, port });
    }
    if lower.starts_with("serial://") || lower.starts_with("serial:") {
        let rest = if lower.starts_with("serial://") {
            trimmed[9..].trim()
        } else {
            trimmed[7..].trim()
        };
        if rest.is_empty() {
            return None;
        }
        if let Some((port_part, baud_part)) =
            rest.rsplit_once('@').or_else(|| rest.rsplit_once(':'))
        {
            let baud = baud_part
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|b| (1200..=4_000_000).contains(b))?;
            let port = normalize_serial_port(port_part);
            if port.is_empty() {
                return None;
            }
            return Some(NormalizedTarget::Serial {
                port,
                baud_rate: Some(baud),
            });
        }
        return Some(NormalizedTarget::Serial {
            port: normalize_serial_port(rest),
            baud_rate: None,
        });
    }
    if lower.contains("://") {
        return None;
    }
    if let Some((port_part, baud_part)) = trimmed.rsplit_once('@') {
        let baud = baud_part
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|b| (1200..=4_000_000).contains(b))?;
        let port = normalize_serial_port(port_part);
        if port.is_empty() {
            return None;
        }
        return Some(NormalizedTarget::Serial {
            port,
            baud_rate: Some(baud),
        });
    }
    let stripped_win = trimmed.strip_prefix(r"\\.\").unwrap_or(trimmed);
    if is_windows_com_port(stripped_win) || trimmed.starts_with('/') {
        return Some(NormalizedTarget::Serial {
            port: normalize_serial_port(trimmed),
            baud_rate: None,
        });
    }
    let (host, port) = parse_tcp_host_port(trimmed)?;
    Some(NormalizedTarget::Tcp { host, port })
}

/// 将任意目标描述字符串规范化为统一键（主机名与 IPv6 转小写、缺省端口补 `23`、Windows 串口名统一 `COMN`），
/// 供急停纪元、每目标打开锁、`active_jobs` / `uncertain_jobs` / `short_io_targets` 统一键控与比对。
pub fn canonicalize_target_key(raw: &str) -> String {
    match normalize_connection_target(raw) {
        Some(NormalizedTarget::Tcp { host, port }) => {
            if host.contains(':') {
                format!("[{host}]:{port}")
            } else {
                format!("{host}:{port}")
            }
        }
        Some(NormalizedTarget::Serial {
            port,
            baud_rate: Some(baud),
        }) => format!("{port}@{baud}"),
        Some(NormalizedTarget::Serial {
            port,
            baud_rate: None,
        }) => port,
        None => raw.trim().to_ascii_lowercase(),
    }
}

pub fn targets_match_canonical(a: &str, b: &str) -> bool {
    canonicalize_target_key(a) == canonicalize_target_key(b)
}

/// 按连接描述打开传输层（TCP 使用带超时的连接；串口按指定波特率打开）。
pub fn open_transport(
    spec: &ConnectionSpec,
    connect_timeout: Duration,
) -> Result<Box<dyn DeviceTransport>, String> {
    match spec {
        ConnectionSpec::Tcp { host, port } => Ok(Box::new(TcpGrbl::connect_host_port_timeout(
            host,
            *port,
            connect_timeout,
        )?)),
        ConnectionSpec::Serial { port, baud_rate } => {
            Ok(Box::new(SerialGrbl::open(port, *baud_rate)?))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeWireEvent {
    Line(String),
    Realtime(u8),
}

#[derive(Clone)]
pub struct FakeGrbl {
    lines: Arc<Mutex<Vec<String>>>,
    realtime: Arc<Mutex<Vec<u8>>>,
    realtime_events: Arc<Mutex<Vec<(u8, Instant)>>>,
    wire_events: Arc<Mutex<Vec<FakeWireEvent>>>,
    writer_lock: Arc<Mutex<()>>,
    estop_latch: Arc<SequentialEstopLatch>,
    pub(crate) responses: Arc<Mutex<VecDeque<String>>>,
    artificial_backpressure: Arc<Mutex<Option<Duration>>>,
}

impl FakeGrbl {
    pub fn new(responses: impl IntoIterator<Item = String>) -> Self {
        Self {
            lines: Arc::new(Mutex::new(Vec::new())),
            realtime: Arc::new(Mutex::new(Vec::new())),
            realtime_events: Arc::new(Mutex::new(Vec::new())),
            wire_events: Arc::new(Mutex::new(Vec::new())),
            writer_lock: Arc::new(Mutex::new(())),
            estop_latch: Arc::new(SequentialEstopLatch::default()),
            responses: Arc::new(Mutex::new(responses.into_iter().collect())),
            artificial_backpressure: Arc::new(Mutex::new(None)),
        }
    }

    pub fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }

    pub fn realtime(&self) -> Vec<u8> {
        self.realtime.lock().unwrap().clone()
    }

    pub fn realtime_events(&self) -> Vec<(u8, Instant)> {
        self.realtime_events.lock().unwrap().clone()
    }

    pub fn wire_events(&self) -> Vec<FakeWireEvent> {
        self.wire_events.lock().unwrap().clone()
    }

    pub fn set_backpressure(&self, delay: Duration) {
        *self.artificial_backpressure.lock().unwrap() = Some(delay);
    }

    fn record_estop_byte(&self) {
        self.realtime.lock().unwrap().push(0x18);
        self.realtime_events
            .lock()
            .unwrap()
            .push((0x18, Instant::now()));
        self.wire_events
            .lock()
            .unwrap()
            .push(FakeWireEvent::Realtime(0x18));
    }
}

impl DeviceTransport for FakeGrbl {
    fn write_line(&self, line: &str) -> Result<(), String> {
        if contains_realtime_byte(line) {
            return Err("实时单字节禁止混入顺序 G-code 信道".into());
        }
        let _writer_guard = self
            .writer_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.estop_latch.check_before_write()?;
        let delay = *self.artificial_backpressure.lock().unwrap();
        if let Some(d) = delay {
            std::thread::sleep(d);
        }
        self.lines.lock().unwrap().push(line.to_string());
        self.wire_events
            .lock()
            .unwrap()
            .push(FakeWireEvent::Line(line.to_string()));
        self.estop_latch.after_write_under_lock(|| {
            self.record_estop_byte();
        });
        Ok(())
    }

    fn write_realtime(&self, command: RealtimeCommand) -> Result<(), String> {
        // Preemptive channel: separate lock, never blocked by lines lock
        self.realtime.lock().unwrap().push(command.byte());
        self.realtime_events
            .lock()
            .unwrap()
            .push((command.byte(), Instant::now()));
        self.wire_events
            .lock()
            .unwrap()
            .push(FakeWireEvent::Realtime(command.byte()));
        Ok(())
    }

    fn send_latched_emergency_stop(&self) -> Result<(), String> {
        self.estop_latch.execute_estop(
            &self.writer_lock,
            || {
                self.record_estop_byte();
                Ok(())
            },
            |()| self.record_estop_byte(),
        )
    }

    fn read_line(&self) -> Result<Option<String>, String> {
        Ok(self.responses.lock().unwrap().pop_front())
    }

    fn raw_abort_handle(&self) -> Option<Box<dyn Fn() -> Result<(), String> + Send + Sync>> {
        let rt = self.realtime.clone();
        let ev = self.realtime_events.clone();
        let wire = self.wire_events.clone();
        let latch = self.estop_latch.clone();
        Some(Box::new(move || {
            latch
                .latched
                .store(true, std::sync::atomic::Ordering::Release);
            rt.lock().unwrap().push(0x18);
            ev.lock().unwrap().push((0x18, Instant::now()));
            wire.lock().unwrap().push(FakeWireEvent::Realtime(0x18));
            Ok(())
        }))
    }

    fn is_estop_latched(&self) -> bool {
        self.estop_latch.is_latched()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realtime_bytes_in_comments_are_rejected_on_sequential_channel() {
        for line in ["G0 X10 ; check!", "G1 X1 ;?", "M5 ; resume ~"] {
            assert!(contains_realtime_byte(line), "{line}");
        }
        for line in ["G0 X10 ; plain comment", "$$", "$RI=200"] {
            assert!(!contains_realtime_byte(line), "{line}");
        }
    }

    #[test]
    fn tcp_realtime_write_bypasses_blocked_sequential_writer() {
        use std::io::Read;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut first = [0u8; 1];
            socket.read_exact(&mut first).unwrap();
            first[0]
        });
        let grbl = Arc::new(TcpGrbl::connect(&address.to_string()).unwrap());
        // 模拟顺序流因下位机背压长期持有顺序写锁
        let held_sequential_writer = grbl.writer.lock().unwrap();
        let realtime = grbl.clone();
        let started = Instant::now();
        let abort =
            std::thread::spawn(move || realtime.write_realtime(RealtimeCommand::EmergencyStop));
        assert!(abort.join().unwrap().is_ok());
        assert!(
            started.elapsed() < Duration::from_millis(100),
            "0x18 must not wait on the sequential writer lock"
        );
        drop(held_sequential_writer);
        assert_eq!(server.join().unwrap(), 0x18);
    }

    #[test]
    fn tcp_read_line_times_out_instead_of_blocking_forever() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            // 静默 peer：保持连接但永不回应
            std::thread::sleep(Duration::from_millis(1500));
            drop(socket);
        });
        let grbl = TcpGrbl::connect(&address.to_string()).unwrap();
        let started = Instant::now();
        let result = grbl.read_line();
        assert!(
            result.is_err(),
            "silent peer must surface a timeout error, got {result:?}"
        );
        assert!(started.elapsed() < Duration::from_millis(1200));
        server.join().unwrap();
    }

    #[test]
    fn raw_abort_handle_executes_synchronously() {
        let fake = FakeGrbl::new(["$32=1".to_string()]);
        let handle = fake.raw_abort_handle().unwrap();
        handle().unwrap();
        assert_eq!(fake.realtime(), vec![0x18]);
    }

    // ---- 2026-11-05：读超时半行续接 ----

    /// 按脚本逐段吐出字节或 IO 错误，脚本耗尽后 EOF。
    struct ScriptedReader(VecDeque<Result<&'static [u8], std::io::ErrorKind>>);
    impl Read for ScriptedReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.0.pop_front() {
                None => Ok(0),
                Some(Err(kind)) => Err(std::io::Error::new(kind, "scripted timeout")),
                Some(Ok(bytes)) => {
                    buf[..bytes.len()].copy_from_slice(bytes);
                    Ok(bytes.len())
                }
            }
        }
    }

    #[test]
    fn line_reader_bounds_slow_partial_line_and_keeps_it_for_next_read() {
        struct DelayedChunks(VecDeque<(Duration, &'static [u8])>);

        impl Read for DelayedChunks {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let Some((delay, chunk)) = self.0.pop_front() else {
                    return Ok(0);
                };
                std::thread::sleep(delay);
                buf[..chunk.len()].copy_from_slice(chunk);
                Ok(chunk.len())
            }
        }

        let mut reader = LineReader::new(DelayedChunks(VecDeque::from([
            (Duration::from_millis(80), b"o".as_slice()),
            (Duration::ZERO, b"k\n".as_slice()),
        ])));
        assert!(
            reader
                .read_line_with_budget(Duration::from_millis(30))
                .is_err()
        );
        assert_eq!(reader.partial, b"o");
        assert_eq!(reader.read_line().unwrap().as_deref(), Some("ok"));
    }

    #[test]
    fn line_reader_keeps_partial_line_across_read_timeout() {
        use std::io::ErrorKind::{TimedOut, WouldBlock};
        let script = [
            Ok(&b"o"[..]),
            Err(TimedOut),
            Ok(&b"k\r\n<Idle|Bf:15,"[..]),
            Err(WouldBlock),
            Ok(&b"128>\n  indented: 1\ntail"[..]),
        ];
        let mut reader = LineReader::new(ScriptedReader(script.into_iter().collect()));
        assert!(reader.read_line().is_err(), "第一次读到半行后超时应报错");
        assert_eq!(reader.read_line().unwrap().as_deref(), Some("ok"));
        assert!(reader.read_line().is_err());
        assert_eq!(
            reader.read_line().unwrap().as_deref(),
            Some("<Idle|Bf:15,128>")
        );
        assert_eq!(
            reader.read_line().unwrap().as_deref(),
            Some("  indented: 1")
        );
        // EOF 前无换行的尾巴作为最后一行交出，随后报 EOF
        assert_eq!(reader.read_line().unwrap().as_deref(), Some("tail"));
        assert_eq!(reader.read_line().unwrap(), None);
    }

    #[test]
    fn line_reader_treats_peer_reset_and_abort_as_eof_preserving_partial_tail() {
        use std::io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset};

        let mut reset_empty =
            LineReader::new(ScriptedReader(VecDeque::from([Err(ConnectionReset)])));
        assert_eq!(reset_empty.read_line().unwrap(), None);
        assert_eq!(reset_empty.read_line().unwrap(), None);

        let mut abort_with_tail = LineReader::new(ScriptedReader(VecDeque::from([
            Ok(&b"last-chunk"[..]),
            Err(ConnectionAborted),
        ])));
        assert_eq!(
            abort_with_tail.read_line().unwrap().as_deref(),
            Some("last-chunk")
        );
        assert_eq!(abort_with_tail.read_line().unwrap(), None);

        let mut broken_pipe = LineReader::new(ScriptedReader(VecDeque::from([Err(BrokenPipe)])));
        assert_eq!(broken_pipe.read_line().unwrap(), None);
    }

    #[test]
    fn tcp_read_line_completes_ok_split_by_read_timeout() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.write_all(b"o").unwrap();
            socket.flush().unwrap();
            // 间隔超过 500ms 读超时，模拟 Wi-Fi 抖动把 ok 拆成两段
            std::thread::sleep(Duration::from_millis(800));
            socket.write_all(b"k\r\n").unwrap();
            socket.flush().unwrap();
            std::thread::sleep(Duration::from_millis(300));
        });
        let grbl = TcpGrbl::connect(&address.to_string()).unwrap();
        assert!(
            grbl.read_line().is_err(),
            "半行之后的读超时应报错而不是交出半行"
        );
        let mut completed = None;
        for _ in 0..4 {
            match grbl.read_line() {
                Ok(line) => {
                    completed = line;
                    break;
                }
                Err(_) => continue,
            }
        }
        assert_eq!(completed.as_deref(), Some("ok"));
        server.join().unwrap();
    }

    #[test]
    fn line_reader_drops_unbounded_no_newline_flood_and_recovers_on_next_newline() {
        struct EndlessFloodReader {
            remaining: usize,
            tail: &'static [u8],
            tail_pos: usize,
        }
        impl Read for EndlessFloodReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.remaining > 0 {
                    let n = buf.len().min(self.remaining);
                    buf[..n].fill(b'A');
                    self.remaining -= n;
                    return Ok(n);
                }
                if self.tail_pos < self.tail.len() {
                    let n = buf.len().min(self.tail.len() - self.tail_pos);
                    buf[..n].copy_from_slice(&self.tail[self.tail_pos..self.tail_pos + n]);
                    self.tail_pos += n;
                    return Ok(n);
                }
                Ok(0)
            }
        }

        // 1. 超过 64 KiB 无换行且无超时：必须立即报错返回而非无限攒内存或阻塞，并在换行后恢复读取下一行
        let flood = EndlessFloodReader {
            remaining: MAX_PARTIAL_LINE_BYTES + 20_000,
            tail: b"\nok\r\n",
            tail_pos: 0,
        };
        let mut reader = LineReader::new(flood);
        let first_err = reader.read_line().unwrap_err();
        assert!(
            first_err.contains("字节"),
            "超限无换行输入必须立即报错丢弃: {first_err}"
        );
        assert!(reader.partial.is_empty(), "超限丢弃后半行缓存必须清空");
        // 丢弃完残余垃圾直到 '\n' 后，下一行 ok 必须完整读出
        loop {
            match reader.read_line() {
                Ok(line) => {
                    assert_eq!(line.as_deref(), Some("ok"));
                    break;
                }
                Err(err) => assert!(err.contains("已丢弃"), "{err}"),
            }
        }
        assert_eq!(reader.read_line().unwrap(), None);

        // 2. 上层截止计时测试：无限无换行洪流不能卡死 handshake / 设备读取循环
        struct InfiniteNoNewline;
        impl Read for InfiniteNoNewline {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                buf.fill(b'X');
                Ok(buf.len())
            }
        }
        let mut flood_reader = LineReader::new(InfiniteNoNewline);
        let err = flood_reader.read_line().unwrap_err();
        assert!(err.contains("已丢弃"), "{err}");
    }

    #[test]
    fn ipv6_target_description_round_trips_for_resume() {
        let spec = ConnectionSpec::Tcp {
            host: "2001:db8::1".into(),
            port: 2301,
        };
        assert_eq!(spec.describe(), "[2001:db8::1]:2301");
        assert!(spec.matches_target(&spec.describe()));
        assert!(spec.matches_target("2001:db8::1:2301"));
        assert!(!spec.matches_target("[2001:db8::1]:2302"));
        assert!(!spec.matches_target("[2001:db8::2]:2301"));
    }

    #[test]
    fn normalize_and_match_target_covers_tcp_serial_and_rejects_mismatches() {
        let tcp = ConnectionSpec::Tcp {
            host: "127.0.0.1".into(),
            port: 23,
        };
        assert!(tcp.matches_target("127.0.0.1:23"));
        assert!(tcp.matches_target("tcp://127.0.0.1:23"));
        assert!(tcp.matches_target("TCP://127.0.0.1"));
        assert!(!tcp.matches_target("127.0.0.1:24"));
        assert!(!tcp.matches_target("192.168.1.99:23"));
        assert!(!tcp.matches_target("COM3@115200"));
        assert!(!tcp.matches_target("invalid://target"));
        assert!(!tcp.matches_target(""));

        let serial = ConnectionSpec::Serial {
            port: "COM3".into(),
            baud_rate: 115_200,
        };
        assert!(serial.matches_target("COM3@115200"));
        assert!(serial.matches_target("com3@115200"));
        assert!(serial.matches_target("serial:COM3:115200"));
        assert!(serial.matches_target("COM3"));
        assert!(!serial.matches_target("COM3@9600"));
        assert!(!serial.matches_target("COM4@115200"));
        assert!(!serial.matches_target("127.0.0.1:23"));
    }

    #[test]
    fn tcp_connect_timeout_and_read_line_timeout_bound_blocking_duration() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let srv = std::thread::spawn(move || {
            let (_socket, _) = listener.accept().unwrap();
            std::thread::sleep(Duration::from_millis(400));
        });
        let grbl = TcpGrbl::connect_timeout(&address.to_string(), Duration::from_millis(200))
            .expect("connect_timeout loopback");
        let started = Instant::now();
        let res = grbl.read_line_timeout(Duration::from_millis(80));
        assert!(res.is_err(), "silent peer must time out: {res:?}");
        assert!(
            started.elapsed() < Duration::from_millis(250),
            "read_line_timeout(80ms) must not fall back to 500ms socket timeout"
        );
        drop(grbl);
        srv.join().unwrap();

        // 已关闭的回环端口带超时建连立即返回中文错误，不挂起
        let closed_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_addr = closed_listener.local_addr().unwrap();
        drop(closed_listener);
        assert_err_contains(
            TcpGrbl::connect_timeout(&closed_addr.to_string(), Duration::from_millis(120)),
            "失败",
        );
    }

    fn assert_err_contains<T>(res: Result<T, String>, needle: &str) {
        let err = res.err().expect("expected error");
        assert!(err.contains(needle), "{err}");
    }

    #[test]
    fn canonicalize_target_key_unifies_host_case_default_port_ipv6_and_windows_com() {
        assert_eq!(
            crate::canonicalize_target_key("MyLaser.Local:23"),
            "mylaser.local:23"
        );
        assert_eq!(
            crate::canonicalize_target_key("  MYLASER.LOCAL "),
            "mylaser.local:23"
        );
        assert_eq!(
            crate::canonicalize_target_key("tcp://MyLaser.Local:23/"),
            "mylaser.local:23"
        );
        assert_eq!(
            crate::canonicalize_target_key("network:MyLaser.Local:23"),
            "mylaser.local:23"
        );
        assert!(crate::targets_match_canonical(
            "MyLaser.local:23",
            "mylaser.local"
        ));
        assert!(!crate::targets_match_canonical(
            "MyLaser.local:23",
            "mylaser.local:2323"
        ));

        assert_eq!(
            crate::canonicalize_target_key("[FE80::1]:23"),
            "[fe80::1]:23"
        );
        assert!(crate::targets_match_canonical("[FE80::1]:23", "[fe80::1]"));

        assert_eq!(crate::canonicalize_target_key("com8@115200"), "COM8@115200");
        assert_eq!(
            crate::canonicalize_target_key(r"\\.\com8@115200"),
            "COM8@115200"
        );
        assert_eq!(
            crate::canonicalize_target_key("serial:com8:115200"),
            "COM8@115200"
        );
        assert!(crate::targets_match_canonical(
            r"\\.\com8@115200",
            "COM8@115200"
        ));
        assert!(!crate::targets_match_canonical("com8@115200", "COM8@9600"));
        assert_eq!(
            crate::canonicalize_target_key("/dev/ttyUSB0@115200"),
            "/dev/ttyUSB0@115200"
        );
    }

    #[test]
    fn estop_latch_appends_followup_0x18_after_racing_line_without_delaying_first_0x18() {
        use std::net::TcpListener;

        // 1) FakeGrbl：顺序写线程已通过上层取消检查并进入 80ms 背压写入 `$X` 时，
        //    并发急停立即发出第 1 个 0x18（不等待顺序写锁），`$X` 写完释放锁前必定紧跟补发第 2 个 0x18，且后续普通行被锁存拒绝。
        let fake = FakeGrbl::new(["ok", "ok"].map(str::to_owned));
        fake.set_backpressure(Duration::from_millis(80));
        let fake_writer = fake.clone();
        let writer_thread = std::thread::spawn(move || fake_writer.write_line("$X"));
        std::thread::sleep(Duration::from_millis(15));

        let t0 = Instant::now();
        fake.send_latched_emergency_stop()
            .expect("latched emergency stop");
        let estop_elapsed = t0.elapsed();
        assert!(
            estop_elapsed < Duration::from_millis(45),
            "第一次 0x18 绝不能被正在背压的顺序写锁延迟，实际耗时 {estop_elapsed:?}"
        );
        writer_thread
            .join()
            .expect("join racing writer")
            .expect("in-flight line completes");

        assert!(
            fake.write_line("G1 X10 Y10 F1200").is_err(),
            "急停锁存后必须拒绝任何后续普通顺序行"
        );
        assert_eq!(
            fake.wire_events(),
            vec![
                crate::FakeWireEvent::Realtime(0x18),
                crate::FakeWireEvent::Line("$X".into()),
                crate::FakeWireEvent::Realtime(0x18),
            ],
            "任何竞态漏过的顺序行之后必须紧跟补发 0x18"
        );

        // 2) TcpGrbl 真实回环 socket：顺序写完成后在释放锁窗口内与急停交错，或急停后再次调用 write_line，线序同样保证末尾为 0x18 且后续行被拒
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local_addr");
        let srv = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            let mut received = Vec::new();
            sock.read_to_end(&mut received).expect("read_to_end");
            received
        });
        let tcp = Arc::new(TcpGrbl::connect(&addr.to_string()).expect("connect loopback"));
        tcp.write_line("$I").expect("pre-estop line");
        tcp.send_latched_emergency_stop()
            .expect("tcp latched estop");
        let err = tcp
            .write_line("$X")
            .expect_err("post-estop write_line on TcpGrbl must be rejected");
        assert!(err.contains("锁存"), "{err}");
        drop(tcp);
        let wire_bytes = srv.join().expect("join server");
        assert_eq!(wire_bytes, b"$I\n\x18", "锁存后的 $X 绝不能写入底层 TCP 流");
    }

    #[test]
    fn latch_followup_spin_returns_within_10ms_and_never_delays_second_machine_0x18() {
        use std::net::TcpListener;

        let listener1 = TcpListener::bind("127.0.0.1:0").expect("bind loopback 1");
        let addr1 = listener1.local_addr().expect("local_addr 1");
        let srv1 = std::thread::spawn(move || {
            let (mut sock, _) = listener1.accept().expect("accept 1");
            let mut first = [0u8; 1];
            sock.read_exact(&mut first).expect("read first 0x18");
            assert_eq!(first, [0x18]);
            let mut rest = Vec::new();
            let _ = sock.read_to_end(&mut rest);
        });

        let listener2 = TcpListener::bind("127.0.0.1:0").expect("bind loopback 2");
        let addr2 = listener2.local_addr().expect("local_addr 2");
        let (m2_tx, m2_rx) = std::sync::mpsc::channel();
        let srv2 = std::thread::spawn(move || {
            let (mut sock, _) = listener2.accept().expect("accept 2");
            let mut b = [0u8; 1];
            while sock.read_exact(&mut b).is_ok() {
                m2_tx.send((b[0], Instant::now())).unwrap();
            }
        });

        let tcp1 = Arc::new(TcpGrbl::connect(&addr1.to_string()).expect("connect 1"));
        let tcp2 = Arc::new(TcpGrbl::connect(&addr2.to_string()).expect("connect 2"));

        // L2：毒化 realtime_writer 锁，确认普通 write_realtime(EmergencyStop) 仍优先走无锁裸句柄 / 毒锁恢复
        let tcp1_poison = tcp1.clone();
        let _ = std::thread::spawn(move || {
            let _g = tcp1_poison.realtime_writer.lock().unwrap();
            panic!("poison realtime_writer");
        })
        .join();
        tcp1.write_realtime(RealtimeCommand::EmergencyStop)
            .expect("write_realtime(EmergencyStop) must bypass poisoned realtime_writer");

        // M1：第 1 台机器顺序写入锁在全部尝试期间一直被占用，且 seq_completed != completed_before 触发补发自旋分支。
        // 10 秒只防实现退化成阻塞等锁时测试挂死。
        let tcp1_holder = tcp1.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _held_writer = tcp1_holder.writer.lock().unwrap();
            locked_tx.send(()).unwrap();
            let _ = release_rx.recv_timeout(Duration::from_secs(10));
        });
        locked_rx.recv().unwrap();

        tcp1.estop_latch
            .seq_completed
            .store(1, std::sync::atomic::Ordering::SeqCst);
        assert!(
            ESTOP_FOLLOWUP_SPIN_BUDGET <= Duration::from_millis(3),
            "补发自旋上限不得放宽"
        );

        // 系统调度只会让个别几次变慢，实现变慢则次次都慢，所以取多次尝试里有一次达标为准，时限本身不放宽。
        // 不依赖时间的要求（不等写锁、第 2 台收到 0x18）每次都必须满足。
        let mut timings = Vec::new();
        let within_limits = (0..40).any(|attempt| {
            if attempt > 0 {
                // 让出一次时间片，避免连着几次都落在同一段系统繁忙里
                std::thread::sleep(Duration::from_millis(5));
            }
            let t0 = Instant::now();
            tcp1.estop_latch
                .latch_and_followup(&tcp1.writer, 0, write_estop_bytes_and_flush);
            let spin_elapsed = t0.elapsed();
            // 紧接着顺序给第 2 台机器发急停 0x18，绝不被第 1 台的写锁拖延
            tcp2.send_latched_emergency_stop()
                .expect("machine 2 latched estop");
            let (m2_byte, m2_at) = m2_rx
                .recv_timeout(Duration::from_secs(1))
                .expect("machine 2 received 0x18");
            assert_eq!(m2_byte, 0x18);
            assert!(
                matches!(
                    tcp1.writer.try_lock(),
                    Err(std::sync::TryLockError::WouldBlock)
                ),
                "补发与第 2 台急停必须在第 1 台写锁仍被占用时完成，不得等它释放"
            );
            let m2_elapsed = m2_at.duration_since(t0);
            timings.push((spin_elapsed, m2_elapsed));
            spin_elapsed < Duration::from_millis(10) && m2_elapsed < Duration::from_millis(15)
        });
        assert!(
            within_limits,
            "补发自旋须在 10ms 内返回、第 2 台机器须在 15ms 内收到 0x18，各次（自旋，第 2 台）耗时 {timings:?}"
        );

        let _ = release_tx.send(());
        holder.join().unwrap();
        drop(tcp1);
        drop(tcp2);
        srv1.join().unwrap();
        srv2.join().unwrap();
    }
}
