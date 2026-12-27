//! 局域网 MJPEG 单活上游管理、最新帧缓存与桌面/手机下行订阅（Phase 2 / r118）。
//!
//! - 全局最多 1 条上游连接、1 条桌面观看连接、1 条已配对手机观看连接；
//! - 上游运行在独立单线程 Tokio runtime 中，支持异步即时取消、8 秒首帧截止、5 秒帧停滞断开与 16 MiB/s 持续超速断流；
//! - 下行使用 `[4 字节大端无符号长度][完整已校验 JPEG]` 连续二进制帧，桌面 ≤ 30 FPS、手机 ≤ 10 FPS，慢客户端直接跳旧帧，单帧写超时 2 秒。

mod desktop;
mod snapshot;
mod upstream;

use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::watch;

use super::{VoiceCameraError, VoiceCameraFrame};
use crate::endpoint::{CameraError, ValidatedCameraEndpoint};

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
