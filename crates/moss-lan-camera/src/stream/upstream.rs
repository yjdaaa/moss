use super::{
    BasicCredentials, CameraMjpegHub, MAX_CONSECUTIVE_CORRUPT_FRAMES, MAX_UPSTREAM_BYTES_PER_SEC,
    VOICE_BURST_GRACE_WINDOW, VOICE_BURST_HEADROOM, VoiceSnapshotHandle,
};
use crate::endpoint::{
    CameraError, CameraScheme, ValidatedCameraEndpoint, build_restricted_camera_client,
    map_reqwest_error,
};
use crate::multipart::{
    FrameQuality, MAX_FRAME_PIXELS, MAX_FRAME_SIDE_PX, MAX_JPEG_FRAME_BYTES, MultipartError,
    MultipartParser, ParsedFrame, VOICE_BURST_FRAME_COUNT, decode_verify_jpeg_with_quality,
    pick_sharpest_jpeg_with_quality, verify_jpeg_full_decode,
};
use crate::{VoiceCameraError, VoiceCameraFrame};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::watch;

#[allow(clippy::too_many_arguments)]
pub(super) fn run_upstream_worker(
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
pub(super) fn read_verified_jpeg_dimensions(bytes: &[u8]) -> Result<(u32, u32), &'static str> {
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
pub(super) fn run_voice_snapshot_worker(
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
