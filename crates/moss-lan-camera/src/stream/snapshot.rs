use super::upstream::{read_verified_jpeg_dimensions, run_voice_snapshot_worker};
use super::{
    ActiveStreamState, BasicCredentials, CameraMjpegHub, FrameWaitOutcome, OLD_WORKER_RELEASE_WAIT,
    StreamOwner, StreamPhase, VOICE_BURST_GRACE_WINDOW, VOICE_BURST_HEADROOM,
    VOICE_REUSE_STREAM_WAIT_CAP, VoiceSnapshotHandle,
};
use crate::endpoint::ValidatedCameraEndpoint;
use crate::multipart::{BURST_MIN_INTERVAL, VOICE_BURST_FRAME_COUNT, pick_sharpest_jpeg};
use crate::{VoiceCameraError, VoiceCameraFrame};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

impl CameraMjpegHub {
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
}
