use super::upstream::run_upstream_worker;
use super::{
    ActiveStreamState, BasicCredentials, CameraMjpegHub, ClaimedDesktopStart, DesktopStreamGuard,
    OLD_WORKER_RELEASE_WAIT, PendingSession, SESSION_TTL, SharedJpegFrame, StartingSlot,
    StreamOwner, StreamPhase, shutdown_sockets,
};
use crate::endpoint::{CameraError, ValidatedCameraEndpoint};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use tokio::sync::watch;

impl CameraMjpegHub {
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
}
