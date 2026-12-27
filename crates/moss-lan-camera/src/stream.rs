//! 局域网 MJPEG 单活上游管理、最新帧缓存与桌面/手机下行订阅（Phase 2 / r118）。
//!
//! - 全局最多 1 条上游连接、1 条桌面观看连接、1 条已配对手机观看连接；
//! - 上游运行在独立单线程 Tokio runtime 中，支持异步即时取消、8 秒首帧截止、5 秒帧停滞断开与 16 MiB/s 持续超速断流；
//! - 下行使用 `[4 字节大端无符号长度][完整已校验 JPEG]` 连续二进制帧，桌面 ≤ 30 FPS、手机 ≤ 10 FPS，慢客户端直接跳旧帧，单帧写超时 2 秒。

use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::watch;

use super::endpoint::{
    CameraError, CameraScheme, ValidatedCameraEndpoint, build_restricted_camera_client,
    map_reqwest_error,
};
use super::multipart::{
    BURST_MIN_INTERVAL, FrameQuality, MAX_FRAME_PIXELS, MAX_FRAME_SIDE_PX, MAX_JPEG_FRAME_BYTES,
    MultipartError, MultipartParser, ParsedFrame, VOICE_BURST_FRAME_COUNT,
    decode_verify_jpeg_with_quality, pick_sharpest_jpeg, pick_sharpest_jpeg_with_quality,
    verify_jpeg_full_decode,
};
use super::{VoiceCameraError, VoiceCameraFrame};

pub(crate) const SESSION_TTL: Duration = Duration::from_secs(5);
pub(crate) const FIRST_FRAME_DEADLINE: Duration = Duration::from_secs(8);
pub(crate) const FRAME_STALL_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const VOICE_REUSE_STREAM_WAIT_CAP: Duration = Duration::from_secs(3);
pub(crate) const VOICE_BURST_GRACE_WINDOW: Duration = Duration::from_millis(600);
pub(crate) const VOICE_BURST_HEADROOM: Duration = Duration::from_millis(300);
pub const SLOW_CLIENT_WRITE_TIMEOUT: Duration = Duration::from_secs(2);
pub const DESKTOP_MIN_FRAME_INTERVAL: Duration = Duration::from_micros(33_333);
pub const LAN_MIN_FRAME_INTERVAL: Duration = Duration::from_millis(100);
pub(crate) const OLD_WORKER_RELEASE_WAIT: Duration = Duration::from_millis(1500);
pub(crate) const MAX_UPSTREAM_BYTES_PER_SEC: u64 = 16 * 1024 * 1024;
/// 流中偶发 Wi-Fi 丢包/截断 JPEG 帧的最大连续容忍次数（首帧永不容忍，非 JPEG / 超尺寸立即断流）。
pub(crate) const MAX_CONSECUTIVE_CORRUPT_FRAMES: u8 = 3;

#[derive(Debug, Clone)]
pub struct BasicCredentials {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone)]
pub struct SharedJpegFrame {
    pub seq: u64,
    pub bytes: Arc<Vec<u8>>,
}

#[derive(Debug, Clone)]
struct PendingSession {
    session_id: String,
    expected_revision: u64,
    share_lan: bool,
    share_epoch: u64,
    created_at: Instant,
}

#[derive(Debug, Clone)]
struct StartingSlot {
    ticket: u64,
    session_id: String,
    share_lan: bool,
    share_epoch: u64,
}

/// 已通过鉴权并消费一次性票据的桌面启动凭证（在释放 HTTP 并发槽后由 `complete_desktop_start` 阻塞等待首帧，修复 B1）。
pub struct ClaimedDesktopStart {
    hub: Arc<CameraMjpegHub>,
    ticket: u64,
    stop_epoch: u64,
    session_id: String,
    config_revision: u64,
    endpoint: ValidatedCameraEndpoint,
    credentials: Option<BasicCredentials>,
    completed: bool,
}

impl Drop for ClaimedDesktopStart {
    fn drop(&mut self) {
        if !self.completed {
            self.hub.release_starting_ticket(self.ticket);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamOwner {
    DesktopPreview,
    VoiceSnapshot,
}

struct VoiceSnapshotHandle {
    preempted: AtomicBool,
    stopped_all: AtomicBool,
    worker_done: AtomicBool,
    outcome: Mutex<Option<Result<VoiceCameraFrame, VoiceCameraError>>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StreamPhase {
    Connecting,
    Streaming,
    Failed(CameraError),
    Stopped,
}

struct ActiveStreamState {
    generation: u64,
    owner: StreamOwner,
    endpoint_sha256: String,
    revision: u64,
    session_id: String,
    share_lan: bool,
    phase: StreamPhase,
    latest_frame: Option<SharedJpegFrame>,
    frame_seq: u64,
    lan_viewers: usize,
    desktop_socket: Option<Arc<TcpStream>>,
    lan_viewer_socket: Option<Arc<TcpStream>>,
    cancel: Arc<AtomicBool>,
    cancel_tx: watch::Sender<bool>,
    worker_exited: bool,
    voice_snapshot: Option<Arc<VoiceSnapshotHandle>>,
}

#[derive(Default)]
struct HubInner {
    generation: u64,
    /// 每次 `stop_all` 单调递增：用于拦截正在释放锁等待旧上游退出的启动流程复活连接。
    stop_epoch: u64,
    /// 每次撤销配对令牌单调递增：同步作废待消费票据与启动中的 `share_lan` 授权（修复 I2）。
    share_revoke_epoch: u64,
    next_start_ticket: u64,
    /// 当前正在等待旧上游退出的唯一启动请求（支持 `stop_session` 精准取消、新会话抢占与撤销清分享）。
    starting: Option<StartingSlot>,
    pending_session: Option<PendingSession>,
    active: Option<ActiveStreamState>,
    /// 最近一次非手动停止的上游失败原因（按 `session_id` 一次性读取，供 `/stop` 返回真实断流原因）。
    last_failed: Option<(String, CameraError)>,
}

fn shutdown_sockets(sockets: Vec<Arc<TcpStream>>) {
    for sock in sockets {
        let _ = sock.shutdown(Shutdown::Both);
    }
}

/// 进程内唯一 MJPEG 代理枢纽：绝不持有激光设备锁、作业表锁或数据库锁。
#[derive(Default)]
pub struct CameraMjpegHub {
    inner: Mutex<HubInner>,
    cond: Condvar,
    /// 测试可覆盖首帧与帧停滞超时以加速边界单测（仅 `#[cfg(any(test, feature = "test-fixtures"))]` 暴露修改入口）。
    #[cfg(any(test, feature = "test-fixtures"))]
    test_timeouts: Mutex<Option<(Duration, Duration)>>,
    /// 测试观测 `ReuseDesktop` 抓拍已实际消费的帧序号（仅 `#[cfg(any(test, feature = "test-fixtures"))]` 编译，零生产开销）。
    #[cfg(any(test, feature = "test-fixtures"))]
    test_reuse_consumed_seq: std::sync::atomic::AtomicU64,
}

impl CameraMjpegHub {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn set_test_timeouts(&self, first_frame: Duration, stall: Duration) {
        if let Ok(mut guard) = self.test_timeouts.lock() {
            *guard = Some((first_frame, stall));
        }
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn install_busy_worker_for_test(&self, session_id: &str) -> u64 {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.generation = guard.generation.saturating_add(1);
        let stream_gen = guard.generation;
        let (cancel_tx, _rx) = watch::channel(false);
        guard.active = Some(ActiveStreamState {
            generation: stream_gen,
            owner: StreamOwner::DesktopPreview,
            endpoint_sha256: String::new(),
            revision: 0,
            session_id: session_id.to_owned(),
            share_lan: false,
            phase: StreamPhase::Streaming,
            latest_frame: None,
            frame_seq: 0,
            lan_viewers: 0,
            desktop_socket: None,
            lan_viewer_socket: None,
            cancel: Arc::new(AtomicBool::new(false)),
            cancel_tx,
            worker_exited: false,
            voice_snapshot: None,
        });
        stream_gen
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn active_generation_and_seq(&self) -> Option<(u64, u64)> {
        self.inner.lock().ok().and_then(|g| {
            g.active
                .as_ref()
                .filter(|a| a.phase == StreamPhase::Streaming && !a.worker_exited)
                .map(|a| (a.generation, a.frame_seq))
        })
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn reuse_snapshot_consumed_seq(&self) -> u64 {
        self.test_reuse_consumed_seq.load(Ordering::Acquire)
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn has_active_upstream(&self) -> bool {
        self.inner
            .lock()
            .ok()
            .is_some_and(|g| g.active.as_ref().is_some_and(|a| !a.worker_exited))
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn active_owner(&self) -> Option<StreamOwner> {
        self.inner.lock().ok().and_then(|g| {
            g.active
                .as_ref()
                .filter(|a| !a.worker_exited)
                .map(|a| a.owner)
        })
    }

    #[cfg(test)]
    pub(crate) fn is_starting_session(&self, session_id: &str) -> bool {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.starting.as_ref().map(|s| s.session_id == session_id))
            .unwrap_or(false)
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn finish_busy_worker_for_test(&self, stream_gen: u64) {
        self.mark_worker_finished(stream_gen, None);
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn finish_busy_worker_with_error_for_test(&self, stream_gen: u64, error: CameraError) {
        self.mark_worker_finished(stream_gen, Some(error));
    }

    fn release_starting_ticket(&self, ticket: u64) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.starting.as_ref().is_some_and(|s| s.ticket == ticket) {
            guard.starting = None;
            self.cond.notify_all();
        }
    }

    fn effective_timeouts(&self) -> (Duration, Duration) {
        #[cfg(any(test, feature = "test-fixtures"))]
        if let Ok(guard) = self.test_timeouts.lock()
            && let Some(pair) = *guard
        {
            return pair;
        }
        (FIRST_FRAME_DEADLINE, FRAME_STALL_TIMEOUT)
    }

    /// 创建一次性桌面预览会话票据（仅存内存，5 秒有效，绝不主动连接上游）。
    pub fn create_session(
        &self,
        expected_revision: u64,
        share_lan: bool,
    ) -> Result<(String, u64), CameraError> {
        let mut raw = [0u8; 24];
        getrandom::fill(&mut raw)
            .map_err(|_| CameraError::new(500, "camera_session_error", "生成摄像头会话失败"))?;
        let session_id = hex::encode(raw);
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let share_epoch = guard.share_revoke_epoch;
        guard.pending_session = Some(PendingSession {
            session_id: session_id.clone(),
            expected_revision,
            share_lan,
            share_epoch,
            created_at: Instant::now(),
        });
        Ok((session_id, SESSION_TTL.as_millis() as u64))
    }

    /// 阶段 1（非阻塞，在持有 HTTP 并发槽期间毫秒级完成）：校验并一次性消费票据、登记独立启动名额并立即触发旧上游取消（B1）。
    pub fn claim_desktop_start(
        self: &Arc<Self>,
        session_id: &str,
        config_revision: u64,
        endpoint: ValidatedCameraEndpoint,
        credentials: Option<BasicCredentials>,
    ) -> Result<ClaimedDesktopStart, CameraError> {
        let mut sockets_to_close = Vec::new();
        let claimed = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            // 1) 校验并一次性消费会话票据
            let Some(pending) = guard.pending_session.as_ref() else {
                return Err(CameraError::new(
                    410,
                    "camera_session_expired",
                    "预览会话已过期、已消费或已被替换，请重新点击连接",
                ));
            };
            if pending.session_id != session_id {
                return Err(CameraError::new(
                    410,
                    "camera_session_expired",
                    "预览会话已失效或已被替换，请重新点击连接",
                ));
            }
            if pending.created_at.elapsed() > SESSION_TTL {
                guard.pending_session = None;
                return Err(CameraError::new(
                    410,
                    "camera_session_expired",
                    "预览会话已超时失效，请重新点击连接",
                ));
            }
            let pending = guard.pending_session.take().unwrap();
            if pending.expected_revision != config_revision {
                return Err(CameraError::new(
                    409,
                    "camera_config_changed",
                    "摄像头配置已变更，请刷新后重新连接",
                ));
            }

            // 2) 登记本请求为唯一在途启动槽（自动作废更早等待者）并立即通知旧上游与旧下行退出
            let my_epoch = guard.stop_epoch;
            guard.next_start_ticket = guard.next_start_ticket.saturating_add(1);
            let my_ticket = guard.next_start_ticket;
            let effective_share =
                pending.share_lan && pending.share_epoch == guard.share_revoke_epoch;
            guard.starting = Some(StartingSlot {
                ticket: my_ticket,
                session_id: pending.session_id.clone(),
                share_lan: effective_share,
                share_epoch: guard.share_revoke_epoch,
            });
            if let Some(old) = guard.active.as_mut() {
                if let Some(ref snap) = old.voice_snapshot {
                    snap.preempted.store(true, Ordering::Release);
                }
                old.cancel.store(true, Ordering::Release);
                let _ = old.cancel_tx.send(true);
                old.share_lan = false;
                old.latest_frame = None;
                old.phase = StreamPhase::Stopped;
                if let Some(sock) = old.lan_viewer_socket.take() {
                    sockets_to_close.push(sock);
                }
                if let Some(sock) = old.desktop_socket.take() {
                    sockets_to_close.push(sock);
                }
            }
            self.cond.notify_all();

            ClaimedDesktopStart {
                hub: Arc::clone(self),
                ticket: my_ticket,
                stop_epoch: my_epoch,
                session_id: pending.session_id,
                config_revision,
                endpoint,
                credentials,
                completed: false,
            }
        };
        shutdown_sockets(sockets_to_close);
        Ok(claimed)
    }

    /// 阶段 2（已在 HTTP 接入层归还连接槽后执行）：等待旧上游退出、拉起唯一新上游并等待首张完整 JPEG（B1）。
    pub fn complete_desktop_start(
        self: &Arc<Self>,
        mut claimed: ClaimedDesktopStart,
    ) -> Result<(DesktopStreamGuard, SharedJpegFrame), CameraError> {
        let (first_frame_deadline, stall_timeout) = self.effective_timeouts();
        let my_ticket = claimed.ticket;
        let my_epoch = claimed.stop_epoch;
        let (stream_gen, cancel, cancel_rx) = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            if guard.active.as_ref().is_some_and(|a| !a.worker_exited) {
                let wait_until = Instant::now() + OLD_WORKER_RELEASE_WAIT;
                while guard.active.as_ref().is_some_and(|a| !a.worker_exited) {
                    if guard.stop_epoch != my_epoch
                        || !guard
                            .starting
                            .as_ref()
                            .is_some_and(|s| s.ticket == my_ticket)
                    {
                        claimed.completed = true;
                        return Err(CameraError::new(
                            410,
                            "camera_session_expired",
                            "视频连接已取消或配置已变更，请重新点击连接",
                        ));
                    }
                    let Some(rem) = wait_until.checked_duration_since(Instant::now()) else {
                        if guard
                            .starting
                            .as_ref()
                            .is_some_and(|s| s.ticket == my_ticket)
                        {
                            guard.starting = None;
                        }
                        claimed.completed = true;
                        return Err(CameraError::new(
                            429,
                            "camera_busy",
                            "上一个视频连接尚未释放完毕，请稍后再试",
                        ));
                    };
                    if rem.is_zero() {
                        if guard
                            .starting
                            .as_ref()
                            .is_some_and(|s| s.ticket == my_ticket)
                        {
                            guard.starting = None;
                        }
                        claimed.completed = true;
                        return Err(CameraError::new(
                            429,
                            "camera_busy",
                            "上一个视频连接尚未释放完毕，请稍后再试",
                        ));
                    }
                    let (next_guard, _) = self
                        .cond
                        .wait_timeout(guard, rem)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    guard = next_guard;
                }
            }

            if guard.stop_epoch != my_epoch
                || !guard
                    .starting
                    .as_ref()
                    .is_some_and(|s| s.ticket == my_ticket)
            {
                claimed.completed = true;
                return Err(CameraError::new(
                    410,
                    "camera_session_expired",
                    "视频连接已取消或配置已变更，请重新点击连接",
                ));
            }
            let slot = guard.starting.take().unwrap();
            claimed.completed = true;
            // 登记新上游前再次核验分享撤销代次，确保等待旧流退出期间若执行了撤销令牌，新连接绝不带旧分享授权（I2）
            let share_lan = slot.share_lan && slot.share_epoch == guard.share_revoke_epoch;

            guard.generation = guard.generation.saturating_add(1);
            let stream_gen = guard.generation;
            let cancel = Arc::new(AtomicBool::new(false));
            let (cancel_tx, cancel_rx) = watch::channel(false);
            guard.active = Some(ActiveStreamState {
                generation: stream_gen,
                owner: StreamOwner::DesktopPreview,
                endpoint_sha256: claimed.endpoint.endpoint_sha256.clone(),
                revision: claimed.config_revision,
                session_id: claimed.session_id.clone(),
                share_lan,
                phase: StreamPhase::Connecting,
                latest_frame: None,
                frame_seq: 0,
                lan_viewers: 0,
                desktop_socket: None,
                lan_viewer_socket: None,
                cancel: cancel.clone(),
                cancel_tx,
                worker_exited: false,
                voice_snapshot: None,
            });
            self.cond.notify_all();
            (stream_gen, cancel, cancel_rx)
        };

        // 4) 启动独立上游拉流线程（单线程 Tokio runtime，支持瞬时取消）
        let endpoint = claimed.endpoint.clone();
        let credentials = claimed.credentials.clone();
        let hub_clone = Arc::clone(self);
        let spawn_res = std::thread::Builder::new()
            .name("moss-cam-mjpeg".into())
            .spawn(move || {
                run_upstream_worker(
                    hub_clone,
                    stream_gen,
                    endpoint,
                    credentials,
                    cancel,
                    cancel_rx,
                    first_frame_deadline,
                    stall_timeout,
                );
            });
        if spawn_res.is_err() {
            self.mark_worker_finished(
                stream_gen,
                Some(CameraError::new(
                    502,
                    "camera_unreachable",
                    "无法启动局域网视频接收线程",
                )),
            );
            return Err(CameraError::new(
                502,
                "camera_unreachable",
                "无法启动局域网视频接收线程",
            ));
        }

        // 5) 等待第一张完整校验通过的 JPEG 帧（绝对截止时间）
        let deadline = Instant::now() + first_frame_deadline;
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            let Some(active) = guard.active.as_ref() else {
                return Err(CameraError::new(
                    410,
                    "camera_session_expired",
                    "视频连接已取消",
                ));
            };
            if active.generation != stream_gen {
                return Err(CameraError::new(
                    410,
                    "camera_session_expired",
                    "视频连接已被新会话替换",
                ));
            }
            match &active.phase {
                StreamPhase::Streaming => {
                    if let Some(frame) = active.latest_frame.clone() {
                        return Ok((
                            DesktopStreamGuard {
                                hub: Arc::clone(self),
                                generation: stream_gen,
                            },
                            frame,
                        ));
                    }
                }
                StreamPhase::Failed(err) => {
                    let err = err.clone();
                    return Err(err);
                }
                StreamPhase::Stopped => {
                    return Err(CameraError::new(
                        410,
                        "camera_session_expired",
                        "视频连接已停止",
                    ));
                }
                StreamPhase::Connecting => {}
            }
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                if let Some(active) = guard.active.as_mut()
                    && active.generation == stream_gen
                {
                    active.cancel.store(true, Ordering::Release);
                    let _ = active.cancel_tx.send(true);
                    active.phase = StreamPhase::Stopped;
                    active.share_lan = false;
                    active.latest_frame = None;
                }
                self.cond.notify_all();
                return Err(CameraError::new(
                    504,
                    "camera_timeout",
                    "等待摄像头首帧画面超时，请检查设备推流状态（ESP32-CAM 同时只允许一个观看端，请关闭浏览器中打开的视频页）",
                ));
            };
            if rem.is_zero() {
                if let Some(active) = guard.active.as_mut()
                    && active.generation == stream_gen
                {
                    active.cancel.store(true, Ordering::Release);
                    let _ = active.cancel_tx.send(true);
                    active.phase = StreamPhase::Stopped;
                    active.share_lan = false;
                    active.latest_frame = None;
                }
                self.cond.notify_all();
                return Err(CameraError::new(
                    504,
                    "camera_timeout",
                    "等待摄像头首帧画面超时，请检查设备推流状态（ESP32-CAM 同时只允许一个观看端，请关闭浏览器中打开的视频页）",
                ));
            }
            let (next_guard, _) = self
                .cond
                .wait_timeout(guard, rem)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard = next_guard;
        }
    }

    /// 供单测直接串行调用的便捷入口（内部走与生产完全一致的 claim + complete 两段流程）。
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn start_desktop_stream(
        self: &Arc<Self>,
        session_id: &str,
        config_revision: u64,
        endpoint: ValidatedCameraEndpoint,
        credentials: Option<BasicCredentials>,
    ) -> Result<(DesktopStreamGuard, SharedJpegFrame), CameraError> {
        let claimed =
            self.claim_desktop_start(session_id, config_revision, endpoint, credentials)?;
        self.complete_desktop_start(claimed)
    }

    /// 占用唯一手机观看名额（绝不启动上游；不提前克隆未复核首帧，首帧在写流前统一复核，修复 I1）。
    pub fn claim_lan_viewer(self: &Arc<Self>) -> Result<LanStreamGuard, CameraError> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(active) = guard.active.as_mut() else {
            return Err(CameraError::new(
                409,
                "camera_not_streaming",
                "电脑端当前没有正在播放的局域网视频流",
            ));
        };
        if active.owner != StreamOwner::DesktopPreview || active.phase != StreamPhase::Streaming {
            return Err(CameraError::new(
                409,
                "camera_not_streaming",
                "电脑端当前没有正在播放的局域网视频流",
            ));
        }
        if !active.share_lan {
            return Err(CameraError::new(
                403,
                "camera_sharing_disabled",
                "电脑端未开启「本次允许已配对手机观看」",
            ));
        }
        if active.lan_viewers >= 1 {
            return Err(CameraError::new(
                429,
                "camera_busy",
                "已有另一台已配对手机正在观看画面（首版最多支持 1 台手机旁观）",
            ));
        }
        if active.latest_frame.is_none() {
            return Err(CameraError::new(
                409,
                "camera_not_streaming",
                "电脑端尚未收到可分享的画面",
            ));
        }
        active.lan_viewers += 1;
        let stream_gen = active.generation;
        Ok(LanStreamGuard {
            hub: Arc::clone(self),
            generation: stream_gen,
        })
    }

    /// 登记桌面下行 socket 以便停流/隐藏时主动唤醒阻塞写（I3）。
    pub fn attach_desktop_socket(&self, generation: u64, sock: Arc<TcpStream>) -> bool {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(active) = guard.active.as_mut() else {
            return false;
        };
        if active.owner != StreamOwner::DesktopPreview
            || active.generation != generation
            || active.phase != StreamPhase::Streaming
        {
            return false;
        }
        active.desktop_socket = Some(sock);
        true
    }

    /// 登记手机下行 socket 以便撤销/停流/隐藏时主动关闭慢连接（I3）。
    pub fn attach_lan_viewer_socket(&self, generation: u64, sock: Arc<TcpStream>) -> bool {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(active) = guard.active.as_mut() else {
            return false;
        };
        if active.owner != StreamOwner::DesktopPreview
            || active.generation != generation
            || active.phase != StreamPhase::Streaming
            || !active.share_lan
        {
            return false;
        }
        active.lan_viewer_socket = Some(sock);
        true
    }

    /// 在真正写出 HTTP 200 与首帧前复核流态与分享权限，并即时提取最新帧（修复 I1 首帧竞态）。
    pub fn snapshot_frame_if_allowed(
        &self,
        generation: u64,
        require_lan_share: bool,
    ) -> Option<SharedJpegFrame> {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let active = guard.active.as_ref()?;
        if active.owner != StreamOwner::DesktopPreview
            || active.generation != generation
            || active.phase != StreamPhase::Streaming
        {
            return None;
        }
        if require_lan_share && !active.share_lan {
            return None;
        }
        active.latest_frame.clone()
    }

    /// 快速核对当前连接代次与分享权限是否仍有效（供整帧写循环和每帧发送前统一复核）。
    pub fn is_stream_allowed(&self, generation: u64, require_lan_share: bool) -> bool {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(active) = guard.active.as_ref() else {
            return false;
        };
        if active.owner != StreamOwner::DesktopPreview
            || active.generation != generation
            || active.phase != StreamPhase::Streaming
        {
            return false;
        }
        if require_lan_share && !active.share_lan {
            return false;
        }
        true
    }

    /// 等待指定代次的下一张更新帧（若会话已停止、被替换、或手机分享已关闭则返回 `None`）。
    pub fn wait_next_frame(
        &self,
        generation: u64,
        last_seq: u64,
        require_lan_share: bool,
        max_wait: Duration,
    ) -> FrameWaitOutcome {
        let deadline = Instant::now() + max_wait;
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            let Some(active) = guard.active.as_ref() else {
                return FrameWaitOutcome::Closed;
            };
            if active.generation != generation || active.phase != StreamPhase::Streaming {
                return FrameWaitOutcome::Closed;
            }
            if require_lan_share && !active.share_lan {
                return FrameWaitOutcome::Closed;
            }
            if let Some(frame) = active.latest_frame.as_ref()
                && frame.seq > last_seq
            {
                return FrameWaitOutcome::Frame(frame.clone());
            }
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                return FrameWaitOutcome::Tick;
            };
            if rem.is_zero() {
                return FrameWaitOutcome::Tick;
            }
            let (next_guard, _) = self
                .cond
                .wait_timeout(guard, rem)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard = next_guard;
        }
    }

    /// 停止指定会话 ID（绝不误停之后新建的其他会话），主动关闭活跃下行 socket（I3），
    /// 并一次性取出该会话的上游失败原因（若有）供前端提示真实断流理由。
    pub fn stop_session(&self, session_id: &str) -> (bool, Option<CameraError>) {
        let mut sockets_to_close = Vec::new();
        let (stopped, last_error) = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut stopped = false;
            if guard
                .pending_session
                .as_ref()
                .is_some_and(|p| p.session_id == session_id)
            {
                guard.pending_session = None;
                stopped = true;
            }
            if guard
                .starting
                .as_ref()
                .is_some_and(|s| s.session_id == session_id)
            {
                guard.starting = None;
                stopped = true;
                self.cond.notify_all();
            }
            if let Some(active) = guard.active.as_mut()
                && active.owner == StreamOwner::DesktopPreview
                && active.session_id == session_id
            {
                active.cancel.store(true, Ordering::Release);
                let _ = active.cancel_tx.send(true);
                active.share_lan = false;
                active.latest_frame = None;
                if let Some(sock) = active.lan_viewer_socket.take() {
                    sockets_to_close.push(sock);
                }
                if let Some(sock) = active.desktop_socket.take() {
                    sockets_to_close.push(sock);
                }
                if active.phase == StreamPhase::Connecting || active.phase == StreamPhase::Streaming
                {
                    active.phase = StreamPhase::Stopped;
                    stopped = true;
                }
                self.cond.notify_all();
            }
            let last_error = if guard
                .last_failed
                .as_ref()
                .is_some_and(|(sid, _)| sid == session_id)
            {
                guard.last_failed.take().map(|(_, err)| err)
            } else {
                None
            };
            (stopped, last_error)
        };
        shutdown_sockets(sockets_to_close);
        (stopped, last_error)
    }

    /// 立即停止所有待消费与活跃视频会话（配置保存/遗忘、托盘隐藏、进程退出共用；绝不阻塞），并主动关闭下行 socket（I3）。
    pub fn stop_all(&self) {
        let mut sockets_to_close = Vec::new();
        {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.stop_epoch = guard.stop_epoch.saturating_add(1);
            guard.pending_session = None;
            guard.starting = None;
            if let Some(active) = guard.active.as_mut() {
                if let Some(ref snap) = active.voice_snapshot {
                    snap.stopped_all.store(true, Ordering::Release);
                }
                active.cancel.store(true, Ordering::Release);
                let _ = active.cancel_tx.send(true);
                active.share_lan = false;
                active.latest_frame = None;
                if let Some(sock) = active.lan_viewer_socket.take() {
                    sockets_to_close.push(sock);
                }
                if let Some(sock) = active.desktop_socket.take() {
                    sockets_to_close.push(sock);
                }
                if active.phase == StreamPhase::Connecting || active.phase == StreamPhase::Streaming
                {
                    active.phase = StreamPhase::Stopped;
                }
            }
            self.cond.notify_all();
        }
        shutdown_sockets(sockets_to_close);
    }

    /// 立即切断当前手机旁观、主动关闭其下行 socket，并同步作废待消费票据与启动中的分享授权（修复 I2 / I3；不打断桌面观看）。
    pub fn kick_lan_viewers(&self) {
        let mut sockets_to_close = Vec::new();
        {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.share_revoke_epoch = guard.share_revoke_epoch.saturating_add(1);
            if let Some(pending) = guard.pending_session.as_mut() {
                pending.share_lan = false;
            }
            if let Some(starting) = guard.starting.as_mut() {
                starting.share_lan = false;
            }
            if let Some(active) = guard.active.as_mut() {
                active.share_lan = false;
                if let Some(sock) = active.lan_viewer_socket.take() {
                    sockets_to_close.push(sock);
                }
            }
            self.cond.notify_all();
        }
        shutdown_sockets(sockets_to_close);
    }

    /// 供状态检查与测试确认当前是否处于流式分享状态。
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn is_lan_sharing_active(&self) -> bool {
        self.inner
            .lock()
            .ok()
            .and_then(|g| {
                g.active.as_ref().map(|a| {
                    a.owner == StreamOwner::DesktopPreview
                        && a.phase == StreamPhase::Streaming
                        && a.share_lan
                })
            })
            .unwrap_or(false)
    }

    /// 进程内语音抓拍入口（最多连取 3 帧，用拉普拉斯方差挑最清晰 1 帧返回，零重编码）：
    /// - 桌面正在播放同一配置（`endpoint_sha256` 与 `revision` 一致）时，记录当前 `generation` 与 `frame_seq`，
    ///   通过 `wait_next_frame` 等待请求之后到达的新帧（首帧到达后在 600ms 宽限窗内最多补齐 3 帧挑最清晰，总上限 `min(budget, 3s)`），绝不返回旧缓存、绝不另开连接、退出绝不关流；
    /// - 桌面正在播放不同配置、正在切换建连或已有另一路抓拍时，直接返回 `Busy`，绝不踢掉桌面或手机；
    /// - 空闲时占用单活位（`owner = VoiceSnapshot, share_lan = false`）在首帧到达后最多再等 600ms 连取最多 3 帧挑最清晰后立即断开上游并释放单活位，
    ///   支持外部 `cancel`、停机与桌面开流即时抢占。
    pub fn voice_snapshot(
        self: &Arc<Self>,
        config_revision: u64,
        endpoint: ValidatedCameraEndpoint,
        credentials: Option<BasicCredentials>,
        budget: Duration,
        ext_cancel: &AtomicBool,
        shutdown_requested: &AtomicBool,
    ) -> Result<VoiceCameraFrame, VoiceCameraError> {
        enum SlotDecision {
            ReuseDesktop {
                generation: u64,
                baseline_seq: u64,
            },
            SpawnIdle {
                generation: u64,
                worker_cancel: Arc<AtomicBool>,
                cancel_tx: watch::Sender<bool>,
                cancel_rx: watch::Receiver<bool>,
                handle: Arc<VoiceSnapshotHandle>,
            },
        }

        let decision = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            if ext_cancel.load(Ordering::Acquire) || shutdown_requested.load(Ordering::Acquire) {
                return Err(VoiceCameraError::Cancelled);
            }
            if guard.starting.is_some() {
                return Err(VoiceCameraError::Busy);
            }

            // 若刚停止的旧连接工作线程正在毫秒级收尾（phase 已为 Stopped/Failed 但 worker_exited 尚未置位），
            // 短暂有界等待其完成套接字释放；期间若桌面发起新连接或调用方取消立即让路。
            if guard.active.as_ref().is_some_and(|a| {
                !a.worker_exited && matches!(a.phase, StreamPhase::Stopped | StreamPhase::Failed(_))
            }) {
                let wait_until = Instant::now() + budget.min(OLD_WORKER_RELEASE_WAIT);
                while guard.active.as_ref().is_some_and(|a| {
                    !a.worker_exited
                        && matches!(a.phase, StreamPhase::Stopped | StreamPhase::Failed(_))
                }) {
                    if ext_cancel.load(Ordering::Acquire)
                        || shutdown_requested.load(Ordering::Acquire)
                    {
                        return Err(VoiceCameraError::Cancelled);
                    }
                    if guard.starting.is_some() {
                        return Err(VoiceCameraError::Busy);
                    }
                    let Some(rem) = wait_until.checked_duration_since(Instant::now()) else {
                        return Err(VoiceCameraError::Busy);
                    };
                    if rem.is_zero() {
                        return Err(VoiceCameraError::Busy);
                    }
                    let (next_guard, _) = self
                        .cond
                        .wait_timeout(guard, rem.min(Duration::from_millis(20)))
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    guard = next_guard;
                }
            }

            if ext_cancel.load(Ordering::Acquire) || shutdown_requested.load(Ordering::Acquire) {
                return Err(VoiceCameraError::Cancelled);
            }
            if guard.starting.is_some() {
                return Err(VoiceCameraError::Busy);
            }

            if let Some(active) = guard.active.as_ref()
                && !active.worker_exited
            {
                match active.owner {
                    StreamOwner::VoiceSnapshot => return Err(VoiceCameraError::Busy),
                    StreamOwner::DesktopPreview => match active.phase {
                        StreamPhase::Streaming => {
                            if active.endpoint_sha256 == endpoint.endpoint_sha256
                                && active.revision == config_revision
                            {
                                SlotDecision::ReuseDesktop {
                                    generation: active.generation,
                                    baseline_seq: active.frame_seq,
                                }
                            } else {
                                return Err(VoiceCameraError::Busy);
                            }
                        }
                        StreamPhase::Connecting | StreamPhase::Stopped | StreamPhase::Failed(_) => {
                            return Err(VoiceCameraError::Busy);
                        }
                    },
                }
            } else {
                guard.generation = guard.generation.saturating_add(1);
                let snap_gen = guard.generation;
                let worker_cancel = Arc::new(AtomicBool::new(false));
                let (cancel_tx, cancel_rx) = watch::channel(false);
                let handle = Arc::new(VoiceSnapshotHandle {
                    preempted: AtomicBool::new(false),
                    stopped_all: AtomicBool::new(false),
                    worker_done: AtomicBool::new(false),
                    outcome: Mutex::new(None),
                });
                guard.active = Some(ActiveStreamState {
                    generation: snap_gen,
                    owner: StreamOwner::VoiceSnapshot,
                    endpoint_sha256: endpoint.endpoint_sha256.clone(),
                    revision: config_revision,
                    session_id: String::new(),
                    share_lan: false,
                    phase: StreamPhase::Connecting,
                    latest_frame: None,
                    frame_seq: 0,
                    lan_viewers: 0,
                    desktop_socket: None,
                    lan_viewer_socket: None,
                    cancel: Arc::clone(&worker_cancel),
                    cancel_tx: cancel_tx.clone(),
                    worker_exited: false,
                    voice_snapshot: Some(Arc::clone(&handle)),
                });
                self.cond.notify_all();
                SlotDecision::SpawnIdle {
                    generation: snap_gen,
                    worker_cancel,
                    cancel_tx,
                    cancel_rx,
                    handle,
                }
            }
        };

        match decision {
            SlotDecision::ReuseDesktop {
                generation,
                baseline_seq,
            } => {
                let wait_cap = budget.min(VOICE_REUSE_STREAM_WAIT_CAP);
                let start_at = Instant::now();
                let total_deadline = start_at + wait_cap;
                let burst_cap_deadline = start_at + wait_cap.saturating_sub(VOICE_BURST_HEADROOM);
                let mut last_seq = baseline_seq;
                #[cfg(any(test, feature = "test-fixtures"))]
                self.test_reuse_consumed_seq
                    .store(baseline_seq, Ordering::Release);
                let mut burst_deadline: Option<Instant> = None;
                let mut last_kept_at: Option<Instant> = None;
                let mut pending_skipped: Option<VoiceCameraFrame> = None;
                let mut frames: Vec<VoiceCameraFrame> = Vec::with_capacity(VOICE_BURST_FRAME_COUNT);

                while frames.len() < VOICE_BURST_FRAME_COUNT {
                    if ext_cancel.load(Ordering::Acquire)
                        || shutdown_requested.load(Ordering::Acquire)
                    {
                        return Err(VoiceCameraError::Cancelled);
                    }
                    let active_deadline = burst_deadline.unwrap_or(total_deadline);
                    let Some(rem) = active_deadline.checked_duration_since(Instant::now()) else {
                        if frames.is_empty() {
                            return Err(VoiceCameraError::Timeout);
                        }
                        break;
                    };
                    if rem.is_zero() {
                        if frames.is_empty() {
                            return Err(VoiceCameraError::Timeout);
                        }
                        break;
                    }
                    let slice = rem.min(Duration::from_millis(25));
                    match self.wait_next_frame(generation, last_seq, false, slice) {
                        FrameWaitOutcome::Frame(frame) => {
                            if ext_cancel.load(Ordering::Acquire)
                                || shutdown_requested.load(Ordering::Acquire)
                            {
                                return Err(VoiceCameraError::Cancelled);
                            }
                            last_seq = frame.seq;
                            match read_verified_jpeg_dimensions(&frame.bytes) {
                                Ok((width, height)) => {
                                    let now = Instant::now();
                                    let candidate = VoiceCameraFrame {
                                        jpeg_bytes: (*frame.bytes).clone(),
                                        width,
                                        height,
                                    };
                                    let b_deadline = *burst_deadline.get_or_insert_with(|| {
                                        (now + VOICE_BURST_GRACE_WINDOW).min(burst_cap_deadline)
                                    });
                                    if let Some(prev_at) = last_kept_at
                                        && now.duration_since(prev_at) < BURST_MIN_INTERVAL
                                        && b_deadline.saturating_duration_since(now)
                                            > BURST_MIN_INTERVAL
                                    {
                                        pending_skipped = Some(candidate);
                                        #[cfg(any(test, feature = "test-fixtures"))]
                                        self.test_reuse_consumed_seq
                                            .store(last_seq, Ordering::Release);
                                        continue;
                                    }
                                    last_kept_at = Some(now);
                                    pending_skipped = None;
                                    frames.push(candidate);
                                    #[cfg(any(test, feature = "test-fixtures"))]
                                    self.test_reuse_consumed_seq
                                        .store(last_seq, Ordering::Release);
                                    if now >= b_deadline {
                                        break;
                                    }
                                }
                                Err(_) => {
                                    if frames.is_empty() {
                                        return Err(VoiceCameraError::InvalidStream);
                                    }
                                    break;
                                }
                            }
                        }
                        FrameWaitOutcome::Tick => continue,
                        FrameWaitOutcome::Closed => {
                            if ext_cancel.load(Ordering::Acquire)
                                || shutdown_requested.load(Ordering::Acquire)
                            {
                                return Err(VoiceCameraError::Cancelled);
                            }
                            if !frames.is_empty() {
                                break;
                            }
                            return Err(self.classify_closed_desktop_generation(generation));
                        }
                    }
                }

                if frames.len() < VOICE_BURST_FRAME_COUNT
                    && let Some(tail) = pending_skipped.take()
                {
                    frames.push(tail);
                }

                if ext_cancel.load(Ordering::Acquire) || shutdown_requested.load(Ordering::Acquire)
                {
                    return Err(VoiceCameraError::Cancelled);
                }
                pick_sharpest_jpeg(frames).ok_or(VoiceCameraError::Timeout)
            }
            SlotDecision::SpawnIdle {
                generation,
                worker_cancel,
                cancel_tx,
                cancel_rx,
                handle,
            } => {
                let (first_frame_deadline, _) = self.effective_timeouts();
                let effective_budget = budget.min(first_frame_deadline);
                let hub_clone = Arc::clone(self);
                let worker_cancel_bg = Arc::clone(&worker_cancel);
                let handle_bg = Arc::clone(&handle);
                let spawn_res = std::thread::Builder::new()
                    .name("moss-cam-snap".into())
                    .spawn(move || {
                        run_voice_snapshot_worker(
                            hub_clone,
                            generation,
                            endpoint,
                            credentials,
                            worker_cancel_bg,
                            cancel_rx,
                            effective_budget,
                            handle_bg,
                        );
                    });
                if spawn_res.is_err() {
                    let mut guard = self
                        .inner
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if guard
                        .active
                        .as_ref()
                        .is_some_and(|a| a.generation == generation)
                    {
                        guard.active = None;
                    }
                    self.cond.notify_all();
                    return Err(VoiceCameraError::Unreachable);
                }

                let hard_deadline = Instant::now() + effective_budget + Duration::from_millis(250);
                let mut guard = self
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                while !handle.worker_done.load(Ordering::Acquire) {
                    if ext_cancel.load(Ordering::Acquire)
                        || shutdown_requested.load(Ordering::Acquire)
                    {
                        worker_cancel.store(true, Ordering::Release);
                        let _ = cancel_tx.send(true);
                        if let Some(active) = guard.active.as_mut()
                            && active.generation == generation
                        {
                            active.phase = StreamPhase::Stopped;
                        }
                        break;
                    }
                    let Some(rem) = hard_deadline.checked_duration_since(Instant::now()) else {
                        worker_cancel.store(true, Ordering::Release);
                        let _ = cancel_tx.send(true);
                        if let Some(active) = guard.active.as_mut()
                            && active.generation == generation
                        {
                            active.phase = StreamPhase::Stopped;
                        }
                        break;
                    };
                    if rem.is_zero() {
                        worker_cancel.store(true, Ordering::Release);
                        let _ = cancel_tx.send(true);
                        if let Some(active) = guard.active.as_mut()
                            && active.generation == generation
                        {
                            active.phase = StreamPhase::Stopped;
                        }
                        break;
                    }
                    let slice = rem.min(Duration::from_millis(20));
                    let (next_guard, _) = self
                        .cond
                        .wait_timeout(guard, slice)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    guard = next_guard;
                }

                if !handle.worker_done.load(Ordering::Acquire) {
                    let release_until = Instant::now() + OLD_WORKER_RELEASE_WAIT;
                    while !handle.worker_done.load(Ordering::Acquire) {
                        let Some(rem) = release_until.checked_duration_since(Instant::now()) else {
                            break;
                        };
                        if rem.is_zero() {
                            break;
                        }
                        let (next_guard, _) = self
                            .cond
                            .wait_timeout(guard, rem)
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        guard = next_guard;
                    }
                }
                drop(guard);

                if ext_cancel.load(Ordering::Acquire) || shutdown_requested.load(Ordering::Acquire)
                {
                    return Err(VoiceCameraError::Cancelled);
                }
                if handle.preempted.load(Ordering::Acquire) {
                    return Err(VoiceCameraError::Preempted);
                }
                if handle.stopped_all.load(Ordering::Acquire) {
                    return Err(VoiceCameraError::Cancelled);
                }
                match handle
                    .outcome
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take()
                {
                    Some(res) => res,
                    None => Err(VoiceCameraError::Timeout),
                }
            }
        }
    }

    fn classify_closed_desktop_generation(&self, generation: u64) -> VoiceCameraError {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(active) = guard.active.as_ref() else {
            return VoiceCameraError::Cancelled;
        };
        if active.generation != generation {
            return VoiceCameraError::Busy;
        }
        match &active.phase {
            StreamPhase::Failed(err) => VoiceCameraError::from_camera_error(err),
            StreamPhase::Stopped => VoiceCameraError::Cancelled,
            StreamPhase::Connecting | StreamPhase::Streaming => VoiceCameraError::Unreachable,
        }
    }

    fn finish_voice_snapshot_worker(&self, generation: u64, handle: &VoiceSnapshotHandle) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        handle.worker_done.store(true, Ordering::Release);
        if guard
            .active
            .as_ref()
            .is_some_and(|a| a.generation == generation)
        {
            guard.active = None;
        }
        self.cond.notify_all();
    }

    fn cancel_generation(&self, generation: u64) {
        let mut sockets_to_close = Vec::new();
        {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(active) = guard.active.as_mut()
                && active.generation == generation
            {
                active.cancel.store(true, Ordering::Release);
                let _ = active.cancel_tx.send(true);
                active.share_lan = false;
                active.latest_frame = None;
                if let Some(sock) = active.lan_viewer_socket.take() {
                    sockets_to_close.push(sock);
                }
                if let Some(sock) = active.desktop_socket.take() {
                    sockets_to_close.push(sock);
                }
                if active.phase == StreamPhase::Connecting || active.phase == StreamPhase::Streaming
                {
                    active.phase = StreamPhase::Stopped;
                }
                self.cond.notify_all();
            }
        }
        shutdown_sockets(sockets_to_close);
    }

    fn release_lan_viewer(&self, generation: u64) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(active) = guard.active.as_mut()
            && active.generation == generation
        {
            active.lan_viewers = active.lan_viewers.saturating_sub(1);
            active.lan_viewer_socket = None;
            self.cond.notify_all();
        }
    }

    fn publish_frame(&self, generation: u64, bytes: Vec<u8>) -> bool {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(active) = guard.active.as_mut() else {
            return false;
        };
        if active.generation != generation || active.cancel.load(Ordering::Acquire) {
            return false;
        }
        active.frame_seq = active.frame_seq.saturating_add(1);
        active.latest_frame = Some(SharedJpegFrame {
            seq: active.frame_seq,
            bytes: Arc::new(bytes),
        });
        active.phase = StreamPhase::Streaming;
        self.cond.notify_all();
        true
    }

    fn mark_worker_finished(&self, generation: u64, error: Option<CameraError>) {
        let mut sockets_to_close = Vec::new();
        {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut failed_entry = None;
            if let Some(active) = guard.active.as_mut()
                && active.generation == generation
            {
                active.worker_exited = true;
                active.share_lan = false;
                active.latest_frame = None;
                if let Some(sock) = active.lan_viewer_socket.take() {
                    sockets_to_close.push(sock);
                }
                if let Some(sock) = active.desktop_socket.take() {
                    sockets_to_close.push(sock);
                }
                if active.phase != StreamPhase::Stopped {
                    active.phase = match error {
                        Some(err) => {
                            failed_entry = Some((active.session_id.clone(), err.clone()));
                            StreamPhase::Failed(err)
                        }
                        None => StreamPhase::Stopped,
                    };
                }
            }
            if let Some(entry) = failed_entry {
                guard.last_failed = Some(entry);
            }
            self.cond.notify_all();
        }
        shutdown_sockets(sockets_to_close);
    }
}

#[derive(Debug, Clone)]
pub enum FrameWaitOutcome {
    Frame(SharedJpegFrame),
    Tick,
    Closed,
}

/// 桌面流连接守卫：桌面断开即自动取消同代次上游与全部旁观订阅。
pub struct DesktopStreamGuard {
    hub: Arc<CameraMjpegHub>,
    generation: u64,
}

impl DesktopStreamGuard {
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

impl Drop for DesktopStreamGuard {
    fn drop(&mut self) {
        self.hub.cancel_generation(self.generation);
    }
}

/// 手机订阅守卫：手机断开即释放唯一手机观看名额（不影响桌面流）。
pub struct LanStreamGuard {
    hub: Arc<CameraMjpegHub>,
    generation: u64,
}

impl LanStreamGuard {
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

impl Drop for LanStreamGuard {
    fn drop(&mut self) {
        self.hub.release_lan_viewer(self.generation);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_upstream_worker(
    hub: Arc<CameraMjpegHub>,
    generation: u64,
    endpoint: ValidatedCameraEndpoint,
    credentials: Option<BasicCredentials>,
    cancel: Arc<AtomicBool>,
    mut cancel_rx: watch::Receiver<bool>,
    first_frame_deadline: Duration,
    stall_timeout: Duration,
) {
    struct WorkerFinishGuard {
        hub: Arc<CameraMjpegHub>,
        generation: u64,
        error: Option<CameraError>,
    }
    impl Drop for WorkerFinishGuard {
        fn drop(&mut self) {
            self.hub
                .mark_worker_finished(self.generation, self.error.take());
        }
    }

    let mut finish_guard = WorkerFinishGuard {
        hub: Arc::clone(&hub),
        generation,
        error: None,
    };

    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        finish_guard.error = Some(CameraError::new(
            502,
            "camera_unreachable",
            "无法初始化局域网视频异步运行时",
        ));
        return;
    };

    let outcome = rt.block_on(upstream_loop(
        &hub,
        generation,
        endpoint,
        credentials,
        &cancel,
        &mut cancel_rx,
        first_frame_deadline,
        stall_timeout,
    ));
    if let Err(err) = outcome {
        finish_guard.error = Some(err);
    }
}

async fn wait_cancelled(cancel_rx: &mut watch::Receiver<bool>) {
    let _ = cancel_rx.wait_for(|v| *v).await;
}

/// 仅从已校验 JPEG 头部提取 `(width, height)`（零二次全图解码开销）。
pub(crate) fn read_verified_jpeg_dimensions(bytes: &[u8]) -> Result<(u32, u32), &'static str> {
    if bytes.len() > MAX_JPEG_FRAME_BYTES {
        return Err("摄像头单帧超过 2 MiB 上限");
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_FRAME_SIDE_PX);
    limits.max_image_height = Some(MAX_FRAME_SIDE_PX);
    limits.max_alloc = Some(32 * 1024 * 1024);
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Jpeg);
    reader.limits(limits);
    let (width, height) = reader
        .into_dimensions()
        .map_err(|_| "JPEG 图片头损坏或尺寸异常")?;
    if width == 0
        || height == 0
        || width > MAX_FRAME_SIDE_PX
        || height > MAX_FRAME_SIDE_PX
        || (u64::from(width) * u64::from(height)) > MAX_FRAME_PIXELS
    {
        return Err("视频帧分辨率超出安全上限");
    }
    Ok((width, height))
}

/// 桌面实时流与语音短命单帧抓拍共用的受限上游建连与响应头安全校验（禁代理、禁跳转、禁重试、严格 TLS、拒绝压缩编码）。
async fn open_verified_mjpeg_upstream(
    endpoint: &ValidatedCameraEndpoint,
    credentials: Option<BasicCredentials>,
    cancel: &AtomicBool,
    cancel_rx: &mut watch::Receiver<bool>,
    first_deadline: tokio::time::Instant,
) -> Result<Option<(reqwest::Client, reqwest::Response, MultipartParser)>, CameraError> {
    if cancel.load(Ordering::Acquire) {
        return Ok(None);
    }
    if credentials.is_some() && endpoint.scheme != CameraScheme::Https {
        return Err(CameraError::new(
            400,
            "camera_credentials_require_https",
            "明文 HTTP 视频流不允许携带登录凭据，请改用 HTTPS 或匿名访问",
        ));
    }
    let client = build_restricted_camera_client()?;
    let mut req = client.get(&endpoint.canonical_url);
    if let Some(creds) = credentials {
        req = req.basic_auth(creds.username, Some(creds.password));
    }

    let resp = tokio::select! {
        biased;
        _ = wait_cancelled(cancel_rx) => return Ok(None),
        res = tokio::time::timeout_at(first_deadline, req.send()) => {
            match res {
                Ok(Ok(r)) => r,
                Ok(Err(err)) => return Err(map_reqwest_error(&err)),
                Err(_) => {
                    return Err(CameraError::new(
                        504,
                        "camera_timeout",
                        "连接局域网摄像头超时（ESP32-CAM 同时只允许一个观看端，请关闭浏览器中打开的视频页）",
                    ));
                }
            }
        }
    };

    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        let msg = if endpoint.scheme == CameraScheme::Http {
            "该 HTTP 摄像头要求身份验证；当前明文 HTTP 仅支持匿名访问，请关闭设备密码或改用受信任的 HTTPS 端点"
        } else {
            "局域网摄像头拒绝访问或账号密码错误"
        };
        return Err(CameraError::new(502, "camera_auth_failed", msg));
    }
    if (300..400).contains(&status) {
        return Err(CameraError::new(
            502,
            "camera_invalid_stream",
            "局域网摄像头返回重定向，已按安全策略拒绝跟随",
        ));
    }
    if status != 200 {
        return Err(CameraError::new(
            502,
            "camera_unreachable",
            format!("局域网摄像头返回异常状态（HTTP {status}）"),
        ));
    }

    // 遍历全部 Content-Encoding 头：拒绝不可解析或任何非 identity 编码（M2）
    for raw_val in resp.headers().get_all(reqwest::header::CONTENT_ENCODING) {
        let Ok(val) = raw_val.to_str() else {
            return Err(CameraError::new(
                502,
                "camera_invalid_stream",
                "视频流响应包含非法的 Content-Encoding 头",
            ));
        };
        for token in val.split(',') {
            let tok = token.trim();
            if !tok.is_empty() && !tok.eq_ignore_ascii_case("identity") {
                return Err(CameraError::new(
                    502,
                    "camera_invalid_stream",
                    "不支持压缩编码的视频流响应",
                ));
            }
        }
    }

    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let parser = MultipartParser::new(content_type).map_err(map_multipart_error)?;
    Ok(Some((client, resp, parser)))
}

#[allow(clippy::too_many_arguments)]
fn run_voice_snapshot_worker(
    hub: Arc<CameraMjpegHub>,
    generation: u64,
    endpoint: ValidatedCameraEndpoint,
    credentials: Option<BasicCredentials>,
    cancel: Arc<AtomicBool>,
    mut cancel_rx: watch::Receiver<bool>,
    deadline_budget: Duration,
    handle: Arc<VoiceSnapshotHandle>,
) {
    struct SnapshotFinishGuard {
        hub: Arc<CameraMjpegHub>,
        generation: u64,
        handle: Arc<VoiceSnapshotHandle>,
        outcome: Option<Result<VoiceCameraFrame, VoiceCameraError>>,
    }
    impl Drop for SnapshotFinishGuard {
        fn drop(&mut self) {
            if let Some(res) = self.outcome.take() {
                *self
                    .handle
                    .outcome
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(res);
            }
            self.hub
                .finish_voice_snapshot_worker(self.generation, &self.handle);
        }
    }

    let mut finish_guard = SnapshotFinishGuard {
        hub: Arc::clone(&hub),
        generation,
        handle: Arc::clone(&handle),
        outcome: None,
    };

    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        finish_guard.outcome = Some(Err(VoiceCameraError::Unreachable));
        return;
    };

    match rt.block_on(snapshot_once_async(
        endpoint,
        credentials,
        &cancel,
        &mut cancel_rx,
        deadline_budget,
    )) {
        Ok(Some(frame)) => {
            finish_guard.outcome = Some(Ok(frame));
        }
        Ok(None) => {
            finish_guard.outcome = Some(Err(VoiceCameraError::Cancelled));
        }
        Err(err) => {
            finish_guard.outcome = Some(Err(VoiceCameraError::from_camera_error(&err)));
        }
    }
}

fn decode_and_score_voice_frame(
    bytes: Vec<u8>,
) -> Result<(VoiceCameraFrame, FrameQuality), CameraError> {
    let (width, height, quality) = decode_verify_jpeg_with_quality(&bytes)
        .map_err(|msg| CameraError::new(502, "camera_invalid_stream", msg))?;
    Ok((
        VoiceCameraFrame {
            jpeg_bytes: bytes,
            width,
            height,
        },
        quality,
    ))
}

async fn snapshot_once_async(
    endpoint: ValidatedCameraEndpoint,
    credentials: Option<BasicCredentials>,
    cancel: &AtomicBool,
    cancel_rx: &mut watch::Receiver<bool>,
    deadline_budget: Duration,
) -> Result<Option<VoiceCameraFrame>, CameraError> {
    let start_at = tokio::time::Instant::now();
    let total_deadline = start_at + deadline_budget;
    let burst_cap_deadline = start_at + deadline_budget.saturating_sub(VOICE_BURST_HEADROOM);
    let Some((client, mut resp, mut parser)) =
        open_verified_mjpeg_upstream(&endpoint, credentials, cancel, cancel_rx, total_deadline)
            .await?
    else {
        return Ok(None);
    };

    let mut candidates: Vec<(VoiceCameraFrame, FrameQuality)> =
        Vec::with_capacity(VOICE_BURST_FRAME_COUNT);
    let mut burst_deadline: Option<tokio::time::Instant> = None;
    let mut rate_window_start = Instant::now();
    let mut rate_window_bytes: u64 = 0;
    let mut consecutive_over_rate: u8 = 0;

    'read_loop: loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(None);
        }
        if candidates.len() >= VOICE_BURST_FRAME_COUNT {
            break;
        }
        let read_deadline = burst_deadline.unwrap_or(total_deadline);
        if !candidates.is_empty() && tokio::time::Instant::now() >= read_deadline {
            break;
        }
        let chunk_opt = tokio::select! {
            biased;
            _ = wait_cancelled(cancel_rx) => return Ok(None),
            res = tokio::time::timeout_at(read_deadline, resp.chunk()) => {
                match res {
                    Ok(Ok(chunk)) => chunk,
                    Ok(Err(err)) => {
                        if cancel.load(Ordering::Acquire) {
                            return Ok(None);
                        }
                        if !candidates.is_empty() {
                            break 'read_loop;
                        }
                        return Err(map_reqwest_error(&err));
                    }
                    Err(_) => {
                        if cancel.load(Ordering::Acquire) {
                            return Ok(None);
                        }
                        if !candidates.is_empty() {
                            break 'read_loop;
                        }
                        return Err(CameraError::new(
                            504,
                            "camera_timeout",
                            "等待摄像头首帧画面超时",
                        ));
                    }
                }
            }
        };

        let Some(chunk) = chunk_opt else {
            let tail_outcomes = parser.finish_eof_outcomes().map_err(map_multipart_error)?;
            for item in tail_outcomes {
                match item {
                    ParsedFrame::HeaderValid(frame) => {
                        match decode_and_score_voice_frame(frame.bytes) {
                            Ok(scored) => {
                                candidates.push(scored);
                                if candidates.len() >= VOICE_BURST_FRAME_COUNT {
                                    break;
                                }
                            }
                            Err(err) => {
                                if candidates.is_empty() {
                                    return Err(err);
                                }
                                break;
                            }
                        }
                    }
                    ParsedFrame::CorruptJpeg(msg) => {
                        if candidates.is_empty() {
                            return Err(CameraError::new(502, "camera_invalid_stream", msg));
                        }
                        break;
                    }
                }
            }
            if candidates.is_empty() {
                return Err(CameraError::new(
                    502,
                    "camera_invalid_stream",
                    "摄像头未返回有效视频帧即结束连接",
                ));
            }
            break;
        };

        rate_window_bytes = rate_window_bytes.saturating_add(chunk.len() as u64);
        if rate_window_bytes > MAX_UPSTREAM_BYTES_PER_SEC * 2 {
            return Err(CameraError::new(
                502,
                "camera_invalid_stream",
                "上游视频瞬时码率超过安全上限，已断开",
            ));
        }
        let elapsed = rate_window_start.elapsed();
        if elapsed >= Duration::from_secs(1) {
            let bps = ((rate_window_bytes as f64) / elapsed.as_secs_f64()) as u64;
            if bps > MAX_UPSTREAM_BYTES_PER_SEC {
                consecutive_over_rate = consecutive_over_rate.saturating_add(1);
                if consecutive_over_rate >= 2 {
                    return Err(CameraError::new(
                        502,
                        "camera_invalid_stream",
                        "上游视频码率持续超过 16 MiB/s 安全上限，已断开",
                    ));
                }
            } else {
                consecutive_over_rate = 0;
            }
            rate_window_start = Instant::now();
            rate_window_bytes = 0;
        }

        let outcomes = parser.push_outcomes(&chunk).map_err(map_multipart_error)?;
        for item in outcomes {
            match item {
                ParsedFrame::CorruptJpeg(msg) => {
                    if candidates.is_empty() {
                        return Err(CameraError::new(502, "camera_invalid_stream", msg));
                    }
                    break 'read_loop;
                }
                ParsedFrame::HeaderValid(frame) => {
                    match decode_and_score_voice_frame(frame.bytes) {
                        Ok(scored) => {
                            let now = tokio::time::Instant::now();
                            let b_deadline = *burst_deadline.get_or_insert_with(|| {
                                (now + VOICE_BURST_GRACE_WINDOW).min(burst_cap_deadline)
                            });
                            candidates.push(scored);
                            if candidates.len() >= VOICE_BURST_FRAME_COUNT || now >= b_deadline {
                                break 'read_loop;
                            }
                        }
                        Err(err) => {
                            if candidates.is_empty() {
                                return Err(err);
                            }
                            break 'read_loop;
                        }
                    }
                }
            }
        }
        if parser.is_finished() {
            if candidates.is_empty() {
                return Err(CameraError::new(
                    502,
                    "camera_invalid_stream",
                    "视频流结束但未包含有效 JPEG 画面",
                ));
            }
            break;
        }
    }

    drop(resp);
    drop(client);

    if cancel.load(Ordering::Acquire) {
        return Ok(None);
    }
    Ok(pick_sharpest_jpeg_with_quality(candidates))
}

#[allow(clippy::too_many_arguments)]
async fn upstream_loop(
    hub: &CameraMjpegHub,
    generation: u64,
    endpoint: ValidatedCameraEndpoint,
    credentials: Option<BasicCredentials>,
    cancel: &AtomicBool,
    cancel_rx: &mut watch::Receiver<bool>,
    first_frame_deadline: Duration,
    stall_timeout: Duration,
) -> Result<(), CameraError> {
    let first_deadline = tokio::time::Instant::now() + first_frame_deadline;
    let Some((_client, mut resp, mut parser)) =
        open_verified_mjpeg_upstream(&endpoint, credentials, cancel, cancel_rx, first_deadline)
            .await?
    else {
        return Ok(());
    };

    let mut received_first = false;
    let mut frame_deadline = first_deadline;
    let mut rate_window_start = Instant::now();
    let mut rate_window_bytes: u64 = 0;
    let mut consecutive_over_rate: u8 = 0;
    let mut consecutive_corrupt: u8 = 0;

    /// 按流到达顺序完整解码并发布一帧：首帧绝不容忍损坏；流中偶发 Wi-Fi 截断帧连续至多容忍 3 帧后仍 fail-closed。
    /// 每帧严格按流序判定，确保任意 TCP 分包合并或拆包方式下好坏帧计数与断流结果完全一致，并零重编码直通原 JPEG 字节。
    #[allow(clippy::too_many_arguments)]
    fn try_publish_verified(
        hub: &CameraMjpegHub,
        generation: u64,
        bytes: Vec<u8>,
        stall_timeout: Duration,
        received_first: &mut bool,
        frame_deadline: &mut tokio::time::Instant,
        consecutive_corrupt: &mut u8,
    ) -> Result<bool, CameraError> {
        if let Err(msg) = verify_jpeg_full_decode(&bytes) {
            if !*received_first {
                return Err(CameraError::new(502, "camera_invalid_stream", msg));
            }
            *consecutive_corrupt = consecutive_corrupt.saturating_add(1);
            if *consecutive_corrupt > MAX_CONSECUTIVE_CORRUPT_FRAMES {
                return Err(CameraError::new(502, "camera_invalid_stream", msg));
            }
            return Ok(true);
        }
        *consecutive_corrupt = 0;
        *received_first = true;
        *frame_deadline = tokio::time::Instant::now() + stall_timeout;
        Ok(hub.publish_frame(generation, bytes))
    }

    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        let chunk_opt = tokio::select! {
            biased;
            _ = wait_cancelled(cancel_rx) => return Ok(()),
            res = tokio::time::timeout_at(frame_deadline, resp.chunk()) => {
                match res {
                    Ok(Ok(chunk)) => chunk,
                    Ok(Err(err)) => return Err(map_reqwest_error(&err)),
                    Err(_) => {
                        return Err(CameraError::new(
                            504,
                            "camera_timeout",
                            if received_first {
                                "长时间未收到新画面，已自动断开局域网视频"
                            } else {
                                "等待摄像头首帧画面超时（ESP32-CAM 同时只允许一个观看端，请关闭浏览器中打开的视频页）"
                            },
                        ));
                    }
                }
            }
        };

        let Some(chunk) = chunk_opt else {
            let tail_outcomes = parser.finish_eof_outcomes().map_err(map_multipart_error)?;
            for item in tail_outcomes {
                match item {
                    ParsedFrame::HeaderValid(frame) => {
                        if !try_publish_verified(
                            hub,
                            generation,
                            frame.bytes,
                            stall_timeout,
                            &mut received_first,
                            &mut frame_deadline,
                            &mut consecutive_corrupt,
                        )? {
                            return Ok(());
                        }
                    }
                    ParsedFrame::CorruptJpeg(msg) => {
                        if !received_first {
                            return Err(CameraError::new(502, "camera_invalid_stream", msg));
                        }
                        consecutive_corrupt = consecutive_corrupt.saturating_add(1);
                        if consecutive_corrupt > MAX_CONSECUTIVE_CORRUPT_FRAMES {
                            return Err(CameraError::new(502, "camera_invalid_stream", msg));
                        }
                    }
                }
            }
            if !received_first {
                return Err(CameraError::new(
                    502,
                    "camera_invalid_stream",
                    "摄像头未返回有效视频帧即结束连接",
                ));
            }
            return Ok(());
        };

        // 持续带宽保护：单秒内突发超 32 MiB 或 > 16 MiB/s 连续 2 秒即断流
        rate_window_bytes = rate_window_bytes.saturating_add(chunk.len() as u64);
        if rate_window_bytes > MAX_UPSTREAM_BYTES_PER_SEC * 2 {
            return Err(CameraError::new(
                502,
                "camera_invalid_stream",
                "上游视频瞬时码率超过安全上限，已断开",
            ));
        }
        let elapsed = rate_window_start.elapsed();
        if elapsed >= Duration::from_secs(1) {
            let bps = ((rate_window_bytes as f64) / elapsed.as_secs_f64()) as u64;
            if bps > MAX_UPSTREAM_BYTES_PER_SEC {
                consecutive_over_rate = consecutive_over_rate.saturating_add(1);
                if consecutive_over_rate >= 2 {
                    return Err(CameraError::new(
                        502,
                        "camera_invalid_stream",
                        "上游视频码率持续超过 16 MiB/s 安全上限，已断开",
                    ));
                }
            } else {
                consecutive_over_rate = 0;
            }
            rate_window_start = Instant::now();
            rate_window_bytes = 0;
        }

        let outcomes = parser.push_outcomes(&chunk).map_err(map_multipart_error)?;
        for item in outcomes {
            match item {
                ParsedFrame::CorruptJpeg(msg) => {
                    if !received_first {
                        return Err(CameraError::new(502, "camera_invalid_stream", msg));
                    }
                    consecutive_corrupt = consecutive_corrupt.saturating_add(1);
                    if consecutive_corrupt > MAX_CONSECUTIVE_CORRUPT_FRAMES {
                        return Err(CameraError::new(502, "camera_invalid_stream", msg));
                    }
                }
                ParsedFrame::HeaderValid(frame) => {
                    if !try_publish_verified(
                        hub,
                        generation,
                        frame.bytes,
                        stall_timeout,
                        &mut received_first,
                        &mut frame_deadline,
                        &mut consecutive_corrupt,
                    )? {
                        return Ok(());
                    }
                }
            }
        }
        if parser.is_finished() {
            if !received_first {
                return Err(CameraError::new(
                    502,
                    "camera_invalid_stream",
                    "视频流结束但未包含有效 JPEG 画面",
                ));
            }
            return Ok(());
        }
    }
}

fn map_multipart_error(err: MultipartError) -> CameraError {
    match err {
        MultipartError::FrameTooLarge => CameraError::new(
            502,
            "camera_frame_too_large",
            "摄像头单帧超过 2 MiB 上限，已停止接收",
        ),
        MultipartError::InvalidStream(msg) => CameraError::new(502, "camera_invalid_stream", msg),
    }
}
