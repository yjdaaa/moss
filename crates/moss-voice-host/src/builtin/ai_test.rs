//! 宿主持有的唯一本机 AI 测试与调试 HTTP 入口（`127.0.0.1:18009`，独立于内置语音服务启停与官方/内置模式）。
//!
//! 分层与安全门禁：
//! - 位于第 4 层宿主 `moss-voice-host`，随桌面程序生命周期存在；语音服务启停或处于官方小智模式时入口保持可用；
//! - 严格绑定 `127.0.0.1`，所有路由经同一 `DebugApiGate` 中间件校验回环来源、精确端口 `Host`、禁 `Origin`、
//!   24 小时有效常量时间 Bearer 令牌与并发上限；
//! - 语音专属路由（`/debug/v1/devices*`、`bench-window`、`turns`、`process-trace`、`tts/*`）由 `moss-voice-server`
//!   交出并动态挂载；语音未启动时返回 503 `voice_service_not_running` + `next_step`。

use std::fs;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::time::Duration;

use axum::Router;
use moss_voice_server::debug_api::{
    VoiceHandleProvider, bind_loopback_listener, voice_routes, wrap_debug_router,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::*;

pub(super) const DEBUG_QUOTA_LIMIT: u32 = 100;
const DEBUG_QUOTA_SCHEMA_VERSION: u32 = 1;
pub(super) const QUOTA_REOPEN_NEXT_STEP: &str = "24 小时 100 次调试配额已用完或配额文件异常，请在 MOSS 桌面端「AI 中心 › AI 测试与验收」重新打开「允许本机 AI 调试注入」开关以重置配额。";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DebugQuotaFile {
    schema_version: u32,
    token_sha256: String,
    limit: u32,
    reserved: u32,
    issued_at: u64,
    expires_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct DebugQuotaSnapshot {
    pub(super) unit: &'static str,
    pub(super) limit: u32,
    pub(super) reserved: u32,
    pub(super) remaining: u32,
}

impl DebugQuotaSnapshot {
    pub(super) fn exhausted() -> Self {
        Self {
            unit: "upstream_requests",
            limit: DEBUG_QUOTA_LIMIT,
            reserved: DEBUG_QUOTA_LIMIT,
            remaining: 0,
        }
    }

    fn from_reserved(limit: u32, reserved: u32) -> Self {
        let clamped = reserved.min(limit);
        Self {
            unit: "upstream_requests",
            limit,
            reserved: clamped,
            remaining: limit.saturating_sub(clamped),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct DebugApiReject {
    pub(super) http_status: u16,
    pub(super) code: &'static str,
    pub(super) message: String,
    pub(super) next_step: String,
    pub(super) retryable: bool,
}

impl DebugApiReject {
    pub(super) fn new(
        http_status: u16,
        code: &'static str,
        message: impl Into<String>,
        next_step: impl Into<String>,
        retryable: bool,
    ) -> Self {
        Self {
            http_status,
            code,
            message: message.into(),
            next_step: next_step.into(),
            retryable,
        }
    }
}

pub(super) struct AiTestBusyGuard {
    flag: Arc<AtomicBool>,
}

impl Drop for AiTestBusyGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
    }
}

fn token_fingerprint_hex(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) struct DebugListenerHandle {
    pub(super) port: u16,
    stop_tx: tokio::sync::watch::Sender<bool>,
    expires_tx: tokio::sync::watch::Sender<u64>,
}

impl DebugListenerHandle {
    pub(super) fn update_expires_at(&self, expires_at: u64) {
        let _ = self.expires_tx.send(expires_at);
    }

    pub(super) fn signal_stop(&self) {
        let _ = self.stop_tx.send(true);
    }
}

struct ClearHostDebugPortOnDrop {
    flag: Arc<AtomicU16>,
    port: u16,
    on_exit: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Drop for ClearHostDebugPortOnDrop {
    fn drop(&mut self) {
        if self
            .flag
            .compare_exchange(self.port, 0, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
            && let Some(cb) = self.on_exit.take()
        {
            cb();
        }
    }
}

fn host_debug_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("moss-debug-api")
            .enable_all()
            .build()
            .expect("moss-debug-api tokio runtime")
    })
}

fn unix_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl BuiltinVoice {
    /// 构建宿主侧完整调试路由（当前挂载语音路由，后续阶段合入 manifest / ai/models / slot-test / chain-test）。
    fn build_host_debug_router(&self, actual_port: u16) -> Router {
        let server_slot = self.server.clone();
        let voice_provider: VoiceHandleProvider = Arc::new(move || {
            server_slot
                .lock()
                .ok()
                .and_then(|guard| guard.as_ref().map(VoiceServer::debug_voice_handle))
        });
        let routes = voice_routes(voice_provider);
        wrap_debug_router(routes, self.debug_gate.clone(), actual_port)
    }

    /// 宿主持有的调试入口实际仍处于监听状态的 OS 端口（直至监听器任务退出释放套接字才清零）。
    pub(super) fn bound_host_debug_api_port(&self) -> Option<u16> {
        if let Ok(slot) = self.debug_listener.lock()
            && let Some(handle) = slot.as_ref()
        {
            return Some(handle.port);
        }
        let live = self.debug_listener_live_port.load(Ordering::SeqCst);
        (live > 0).then_some(live)
    }

    /// 确保宿主持有的 `127.0.0.1` 调试监听正在运行；若已在运行则就地更新过期计时器并复用原端口。
    pub(super) fn ensure_host_debug_listener(
        &self,
        preferred_port: u16,
        expires_at: u64,
    ) -> Result<u16, String> {
        let mut slot = self
            .debug_listener
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(handle) = slot.as_ref() {
            handle.update_expires_at(expires_at);
            return Ok(handle.port);
        }

        let (std_listener, actual_port) = bind_loopback_listener(preferred_port)?;
        let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
        let (expires_tx, mut expires_rx) = tokio::sync::watch::channel(expires_at);
        let app = self.build_host_debug_router(actual_port);
        let gate = self.debug_gate.clone();
        let live_port_flag = self.debug_listener_live_port.clone();
        let on_exit = Some(self.make_on_listener_exit_callback());
        let diagnostics = self.diagnostics.clone();

        live_port_flag.store(actual_port, Ordering::SeqCst);
        host_debug_runtime().spawn(async move {
            let _guard = ClearHostDebugPortOnDrop {
                flag: live_port_flag,
                port: actual_port,
                on_exit,
            };
            match tokio::net::TcpListener::from_std(std_listener) {
                Ok(listener) => {
                    let expiry_gate = gate.clone();
                    let _ = axum::serve(
                        listener,
                        app.into_make_service_with_connect_info::<SocketAddr>(),
                    )
                    .with_graceful_shutdown(async move {
                        loop {
                            let target_exp = *expires_rx.borrow_and_update();
                            let wait_secs = target_exp.saturating_sub(unix_now_secs());
                            let sleep = tokio::time::sleep(Duration::from_secs(wait_secs));
                            tokio::pin!(sleep);
                            let mut backoff = false;
                            tokio::select! {
                                _ = async { let _ = stop_rx.wait_for(|stop| *stop).await; } => break,
                                changed = expires_rx.changed() => {
                                    if changed.is_err() {
                                        break;
                                    }
                                }
                                _ = &mut sleep => {
                                    if expiry_gate.check_expiry() {
                                        break;
                                    }
                                    backoff = true;
                                }
                            }
                            if backoff {
                                // 防止时钟回拨忙等
                                tokio::time::sleep(Duration::from_millis(200)).await;
                            }
                        }
                    })
                    .await;
                }
                Err(error) => diagnostics.push_from(
                    moss_voice_server::DiagSource::Moss,
                    EventRecord::error(DiagCategory::Network, "本机调试入口启动失败")
                        .detail(error.to_string()),
                ),
            }
        });

        *slot = Some(DebugListenerHandle {
            port: actual_port,
            stop_tx,
            expires_tx,
        });
        self.diagnostics.push_from(
            moss_voice_server::DiagSource::Moss,
            EventRecord::info(
                DiagCategory::Config,
                format!("本机 AI 测试与调试入口已开启（仅监听 127.0.0.1:{actual_port}）"),
            ),
        );
        Ok(actual_port)
    }

    /// 停止宿主持有的 `127.0.0.1` 调试监听，并短暂等待套接字释放（供禁用、过期与桌面退出使用）。
    pub(super) fn stop_host_debug_listener(&self) {
        if let Ok(mut slot) = self.debug_listener.lock()
            && let Some(handle) = slot.take()
        {
            handle.signal_stop();
        }
        let wait_until = std::time::Instant::now() + Duration::from_millis(500);
        while self.debug_listener_live_port.load(Ordering::SeqCst) != 0
            && std::time::Instant::now() < wait_until
        {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// 桌面主窗口重新开启调试开关时（签发新令牌）创建全新配额文件（0600 原子写、绑定令牌指纹）。
    pub(super) fn reset_debug_quota_file(
        &self,
        token: &str,
        issued_at: u64,
        expires_at: u64,
    ) -> Result<(), String> {
        let _guard = self
            .debug_quota_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let file = DebugQuotaFile {
            schema_version: DEBUG_QUOTA_SCHEMA_VERSION,
            token_sha256: token_fingerprint_hex(token),
            limit: DEBUG_QUOTA_LIMIT,
            reserved: 0,
            issued_at,
            expires_at,
        };
        write_debug_json_0600(&self.debug_dir(), &self.debug_quota_path(), &file)
    }

    /// 在持有 `debug_quota_lock` 的前提下严格读取并校验配额文件；缺失、符号链接、损坏或指纹不符一律返回 `None`。
    fn read_verified_quota_file_locked(&self, expected_token: &str) -> Option<DebugQuotaFile> {
        let path = self.debug_quota_path();
        if reject_symlink(&path).is_err() {
            return None;
        }
        if let Some(parent) = path.parent()
            && reject_symlink(parent).is_err()
        {
            return None;
        }
        let raw = fs::read_to_string(&path).ok()?;
        let parsed: DebugQuotaFile = serde_json::from_str(&raw).ok()?;
        if parsed.schema_version != DEBUG_QUOTA_SCHEMA_VERSION
            || parsed.limit != DEBUG_QUOTA_LIMIT
            || parsed.reserved > parsed.limit
        {
            return None;
        }
        let expected_fp = token_fingerprint_hex(expected_token);
        if parsed.token_sha256 != expected_fp {
            return None;
        }
        Some(parsed)
    }

    /// 读取当前令牌对应的配额只读快照；配额文件缺失、损坏或指纹不符时按已用完（remaining=0）处理，绝不当成 0 已用。
    pub(super) fn read_debug_quota_snapshot_for_token(&self, token: &str) -> DebugQuotaSnapshot {
        let _guard = self
            .debug_quota_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match self.read_verified_quota_file_locked(token) {
            Some(file) => DebugQuotaSnapshot::from_reserved(file.limit, file.reserved),
            None => DebugQuotaSnapshot::exhausted(),
        }
    }

    /// 在发出可能收费的上游请求**之前**原子预扣 `count` 次配额并同步落盘（0600 原子写）；
    /// 预扣永不退还；文件缺失、损坏、指纹不符、剩余不足或写盘失败时拒绝外发。
    pub(super) fn reserve_debug_quota(
        &self,
        count: u32,
    ) -> Result<DebugQuotaSnapshot, DebugApiReject> {
        let _guard = self
            .debug_quota_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.debug_gate.check_expiry() {
            return Err(DebugApiReject::new(
                401,
                "token_expired",
                "调试令牌已满 24 小时自动作废，请在桌面主窗口重新开启",
                "请在 MOSS 桌面端「AI 中心 › AI 测试与验收」重新开启「允许本机 AI 调试注入」。",
                false,
            ));
        }
        let gate_snap = self.debug_gate.snapshot();
        let Some(token) = gate_snap
            .enabled
            .then_some(gate_snap.token)
            .flatten()
            .filter(|t| !t.is_empty())
        else {
            return Err(DebugApiReject::new(
                403,
                "debug_disabled",
                "本机 AI 调试注入开关未开启",
                "请先在 MOSS 桌面端「AI 中心 › AI 测试与验收」开启「允许本机 AI 调试注入」。",
                false,
            ));
        };
        if count == 0 {
            return Ok(match self.read_verified_quota_file_locked(&token) {
                Some(file) => DebugQuotaSnapshot::from_reserved(file.limit, file.reserved),
                None => DebugQuotaSnapshot::exhausted(),
            });
        }
        let Some(mut file) = self.read_verified_quota_file_locked(&token) else {
            return Err(DebugApiReject::new(
                429,
                "quota_exhausted",
                "24 小时调试配额文件缺失、损坏或与当前令牌不匹配，按已用完拒绝外发",
                QUOTA_REOPEN_NEXT_STEP,
                false,
            ));
        };
        let Some(next_reserved) = file.reserved.checked_add(count) else {
            return Err(DebugApiReject::new(
                429,
                "quota_exhausted",
                "24 小时 100 次调试配额不足",
                QUOTA_REOPEN_NEXT_STEP,
                false,
            ));
        };
        if next_reserved > file.limit {
            return Err(DebugApiReject::new(
                429,
                "quota_exhausted",
                format!(
                    "24 小时调试配额不足（剩余 {}/{}，本次需预扣 {}）",
                    file.limit.saturating_sub(file.reserved),
                    file.limit,
                    count
                ),
                QUOTA_REOPEN_NEXT_STEP,
                false,
            ));
        }
        file.reserved = next_reserved;
        if let Err(err) = write_debug_json_0600(&self.debug_dir(), &self.debug_quota_path(), &file)
        {
            return Err(DebugApiReject::new(
                500,
                "quota_persist_failed",
                format!("调试配额落盘失败，已拒绝发出上游请求：{err}"),
                "检查运行目录磁盘空间与权限后重试。",
                false,
            ));
        }
        Ok(DebugQuotaSnapshot::from_reserved(file.limit, file.reserved))
    }

    /// 抢占调试入口全局单飞互斥锁（全入口同一时间只跑一个测试）。
    pub(super) fn try_acquire_ai_test_guard(&self) -> Result<AiTestBusyGuard, DebugApiReject> {
        if self
            .ai_test_busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(DebugApiReject::new(
                409,
                "test_busy",
                "已有另一项本机调试测试正在运行，请等待完成后重试",
                "等待当前测试结束后再发起下一次请求。",
                true,
            ));
        }
        Ok(AiTestBusyGuard {
            flag: self.ai_test_busy.clone(),
        })
    }

    /// 核查是否存在活动/未知激光任务或进行中的真实语音对话；任一成立立即 409 拒绝（0 外发、0 预扣）。
    pub(super) fn check_no_active_laser_or_voice(&self) -> Result<(), DebugApiReject> {
        match laser_host::voice_has_active_laser_job(&self.host.api_service) {
            Some(false) => {}
            Some(true) => {
                return Err(DebugApiReject::new(
                    409,
                    "laser_job_active",
                    "当前存在活动或待确认停机的激光加工任务，拒绝执行模型/语音调试测试",
                    "等待当前激光加工任务结束并在桌面确认停机后再试。",
                    false,
                ));
            }
            None => {
                return Err(DebugApiReject::new(
                    409,
                    "laser_job_active",
                    "无法读取激光加工任务状态，按保守安全策略拒绝执行调试测试",
                    "请确认 MOSS 后端状态正常且无激光任务后重试。",
                    false,
                ));
            }
        }
        if self.has_active_voice_turn() {
            return Err(DebugApiReject::new(
                409,
                "voice_turn_active",
                "当前有真实语音对话正在进行，请等待本轮对话结束后重试",
                "等待当前语音对话播报完毕后再试。",
                true,
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod stage1_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;

    fn read_debug_token(runtime_dir: &std::path::Path) -> String {
        std::fs::read_to_string(runtime_dir.join(DEBUG_TOKEN_REL))
            .unwrap()
            .trim()
            .to_owned()
    }

    fn blocking_client() -> reqwest::blocking::Client {
        reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap()
    }

    #[test]
    fn host_debug_listener_works_without_voice_service_enforces_exact_host_port_and_protects_loopback()
     {
        let temp = tempfile::tempdir().unwrap();
        let host = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin = init(Some(host.clone())).0.unwrap();

        // 1. 官方小智模式 / 语音服务未启动下打开调试开关：宿主监听器独立就绪
        let enabled = builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        assert_eq!(enabled["debug_inject"]["enabled"], true);
        assert_eq!(enabled["debug_inject"]["active"], true);
        let port = enabled["debug_inject"]["port"]
            .as_u64()
            .expect("语音未启动时宿主调试端口也必须已绑定") as u16;
        assert!(port > 0);
        assert!(
            host.api_service.forbid_loopback_ports().contains(&port),
            "宿主调试端口必须进入自环 SSRF 保护集合"
        );

        let token = read_debug_token(temp.path());
        let base = format!("http://127.0.0.1:{port}");
        let client = blocking_client();

        // 2. 语音未启动时，语音路由返回 503 voice_service_not_running + next_step
        for (method, path, body) in [
            ("GET", "/debug/v1/devices", None),
            ("GET", "/debug/v1/tts/models", None),
            (
                "POST",
                "/debug/v1/bench-window",
                Some(serde_json::json!({"device_id": "d1", "action": "open"})),
            ),
            (
                "POST",
                "/debug/v1/process-trace",
                Some(serde_json::json!({"enabled": false})),
            ),
            (
                "POST",
                "/debug/v1/tts/synthesize",
                Some(serde_json::json!({"model_id": "kokoro", "text": "你好"})),
            ),
        ] {
            let mut req = match method {
                "GET" => client.get(format!("{base}{path}")),
                _ => client.post(format!("{base}{path}")),
            }
            .header("Authorization", format!("Bearer {token}"));
            if let Some(b) = body {
                req = req.json(&b);
            }
            let res = req.send().unwrap();
            assert_eq!(res.status(), 503, "{method} {path} 应返回 503");
            let json: Value = res.json().unwrap();
            assert_eq!(json["error"], "voice_service_not_running");
            assert!(
                json["next_step"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty()),
                "503 响应必须附带 next_step"
            );
        }

        // 3. 精确端口 Host 校验：同回环不同端口或省略端口均 403 host_not_allowed
        let wrong_port = if port == 18009 { 18010 } else { 18009 };
        for bad_host in [format!("127.0.0.1:{wrong_port}"), "127.0.0.1".to_owned()] {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let raw = format!(
                "GET /debug/v1/devices HTTP/1.1\r\nHost: {bad_host}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(raw.as_bytes()).unwrap();
            let mut resp = String::new();
            stream.read_to_string(&mut resp).unwrap();
            assert!(
                resp.starts_with("HTTP/1.1 403"),
                "Host={bad_host} 应返回 403，实际：{resp}"
            );
            assert!(resp.contains("host_not_allowed"), "{resp}");
        }

        // 4. 启动再停止内置语音服务：调试入口不断开、端口不变，语音路由 503 -> 200 -> 503，自环端口始终受保护
        builtin.start().unwrap();
        let after_start = client
            .get(format!("{base}/debug/v1/devices"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .unwrap();
        assert_eq!(
            after_start.status(),
            200,
            "启动语音后原调试端口应立即提供语音路由"
        );
        assert!(
            host.api_service.forbid_loopback_ports().contains(&port),
            "语音运行中宿主调试端口持续受保护"
        );

        // 调试构建下调用真实 DesktopTtsBenchControl（/debug/v1/tts/models 与 /synthesize）不得触发 moss-voice block_on 断言
        let tts_models = client
            .get(format!("{base}/debug/v1/tts/models"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .unwrap();
        assert_eq!(tts_models.status(), 200);
        let tts_synth_missing = client
            .post(format!("{base}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"model_id": "nonexistent_tts", "text": "测试"}))
            .send()
            .unwrap();
        assert_eq!(tts_synth_missing.status(), 404);

        builtin.stop();
        let after_stop = client
            .get(format!("{base}/debug/v1/devices"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .unwrap();
        assert_eq!(
            after_stop.status(),
            503,
            "停止语音服务后原调试入口不断开，语音路由恢复返回 503"
        );
        assert_eq!(
            after_stop.json::<Value>().unwrap()["error"],
            "voice_service_not_running"
        );
        assert!(
            host.api_service.forbid_loopback_ports().contains(&port),
            "停止语音服务后宿主调试端口绝不能从自环保护列表清空"
        );

        // 5. 关闭调试开关后停止监听并解除自环端口占用
        builtin
            .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
            .unwrap();
        assert!(
            !host.api_service.forbid_loopback_ports().contains(&port),
            "关闭调试开关后应同步移除已释放的调试端口"
        );
        assert!(
            client
                .get(format!("{base}/debug/v1/devices"))
                .header("Authorization", format!("Bearer {token}"))
                .send()
                .is_err(),
            "关闭开关后原调试端口应已停止监听"
        );

        builtin.shutdown();
    }

    #[test]
    fn host_debug_listener_restores_token_across_restart_and_cleans_on_expiry() {
        let temp = tempfile::tempdir().unwrap();
        let client = blocking_client();

        // 第 1 次启动：开启调试开关并关闭宿主（模拟桌面重启）
        let token_before = {
            let host = Arc::new(
                laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
            );
            let builtin = init(Some(host)).0.unwrap();
            let enabled = builtin
                .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
                .unwrap();
            assert_eq!(enabled["debug_inject"]["active"], true);
            let tok = read_debug_token(temp.path());
            builtin.shutdown();
            tok
        };

        // shutdown 后令牌与元数据文件保留，供重启恢复
        assert!(temp.path().join(DEBUG_TOKEN_REL).is_file());
        assert!(temp.path().join(DEBUG_META_REL).is_file());

        // 第 2 次启动（未启动内置语音服务）：init 自动恢复原令牌并拉起监听
        let host2 = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin2 = init(Some(host2.clone())).0.unwrap();
        let st2 = builtin2.status();
        assert_eq!(st2["debug_inject"]["enabled"], true);
        assert_eq!(st2["debug_inject"]["active"], true);
        let port2 = st2["debug_inject"]["port"].as_u64().unwrap() as u16;
        assert!(host2.api_service.forbid_loopback_ports().contains(&port2));

        let res = client
            .get(format!("http://127.0.0.1:{port2}/debug/v1/devices"))
            .header("Authorization", format!("Bearer {token_before}"))
            .send()
            .unwrap();
        assert_eq!(res.status(), 503, "重启恢复的原令牌应通过鉴权并到达路由");

        // 模拟满 24 小时过期：状态同步立即清理开关、停止监听并删档
        builtin2.expire_debug_inject_for_test();
        let after_exp = builtin2.status();
        assert_eq!(after_exp["debug_inject"]["enabled"], false);
        assert_eq!(after_exp["debug_inject"]["active"], false);
        assert!(!temp.path().join(DEBUG_TOKEN_REL).exists());
        assert!(!temp.path().join(DEBUG_META_REL).exists());
        assert!(!host2.api_service.forbid_loopback_ports().contains(&port2));

        builtin2.shutdown();
    }

    fn spawn_counting_wav_tts_server() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_bg = hits.clone();
        let wav = moss_voice_providers::wav::encode_wav(&[1200, -1200, 800, -800], 16_000);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                hits_bg.fetch_add(1, Ordering::SeqCst);
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    wav.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&wav);
            }
        });
        (format!("http://{addr}/v1"), hits)
    }

    #[test]
    fn quota_persists_across_restart_fails_closed_on_tamper_and_caps_concurrent_and_100_requests() {
        use moss_ai_protocol::registry::{ModelSlotKind, ProviderProtocolFamily, SlotExtras};

        let temp = tempfile::tempdir().unwrap();
        let (tts_url, tts_hits) = spawn_counting_wav_tts_server();
        let client = blocking_client();

        // 1. 首次开启：配额文件为 0600，重启后不归零；重新开关才重置
        {
            let host = Arc::new(
                laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
            );
            let builtin = init(Some(host)).0.unwrap();
            let enabled = builtin
                .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
                .unwrap();
            assert_eq!(enabled["debug_inject"]["quota"]["limit"], 100);
            assert_eq!(enabled["debug_inject"]["quota"]["reserved"], 0);
            assert_eq!(enabled["debug_inject"]["quota"]["remaining"], 100);
            let quota_path = temp.path().join(DEBUG_QUOTA_REL);
            assert!(quota_path.is_file());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(&quota_path).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "配额文件权限必须为 0600");
            }
            let after_7 = builtin.reserve_debug_quota(7).unwrap();
            assert_eq!(after_7.reserved, 7);
            assert_eq!(after_7.remaining, 93);
            builtin.shutdown();
        }

        // 重启恢复：保留 reserved = 7，绝不清零
        let host2 = Arc::new(
            laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap(),
        );
        let builtin2 = init(Some(host2.clone())).0.unwrap();
        let st2 = builtin2.status();
        assert_eq!(st2["debug_inject"]["quota"]["reserved"], 7);
        assert_eq!(st2["debug_inject"]["quota"]["remaining"], 93);

        // 2. 删除 / 写坏 / 篡改指纹 -> 一律按已用完 429 拒绝，绝不当成 0
        let quota_path = temp.path().join(DEBUG_QUOTA_REL);
        let backup = fs::read(&quota_path).unwrap();

        fs::remove_file(&quota_path).unwrap();
        assert_eq!(
            builtin2.reserve_debug_quota(1).unwrap_err().code,
            "quota_exhausted"
        );
        assert_eq!(builtin2.status()["debug_inject"]["quota"]["remaining"], 0);

        fs::write(&quota_path, "{corrupt json").unwrap();
        assert_eq!(
            builtin2.reserve_debug_quota(1).unwrap_err().code,
            "quota_exhausted"
        );

        let mut wrong_fp: Value = serde_json::from_slice(&backup).unwrap();
        wrong_fp["token_sha256"] = Value::String("0".repeat(64));
        fs::write(&quota_path, serde_json::to_vec(&wrong_fp).unwrap()).unwrap();
        assert_eq!(
            builtin2.reserve_debug_quota(1).unwrap_err().code,
            "quota_exhausted"
        );

        // 3. 重新开开关（新令牌）才重置为 0/100
        builtin2
            .local_save(&serde_json::json!({"debug_text_inject_enabled": false}))
            .unwrap();
        assert!(!quota_path.exists(), "关开关必须清理配额文件");
        let reopened = builtin2
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        assert_eq!(reopened["debug_inject"]["quota"]["reserved"], 0);
        assert_eq!(reopened["debug_inject"]["quota"]["remaining"], 100);

        // 4. 并发 16 线程各预扣 10 次 -> 恰好 10 次成功、6 次 429，绝不超扣
        let mut threads = Vec::new();
        for _ in 0..16 {
            let b = builtin2.clone();
            threads.push(std::thread::spawn(move || {
                b.reserve_debug_quota(10).is_ok()
            }));
        }
        let ok_count = threads
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|ok| *ok)
            .count();
        assert_eq!(ok_count, 10, "并发预扣最多允许 10 × 10 = 100，绝不能超扣");
        assert_eq!(
            builtin2.reserve_debug_quota(1).unwrap_err().code,
            "quota_exhausted"
        );

        // 5. 真实 HTTP /debug/v1/tts/synthesize（云端假上游）：
        //    - 未传 accept_cost -> 403 cost_not_accepted，0 次外发，0 次预扣
        //    - 配额剩余 2 时连续发 3 次 accept_cost:true -> 前 2 次 200（外发 2 次），第 3 次 429 且总外发仍为 2（满 100 后 0 次外发）
        //    - EdgeTts 在 /debug/v1/tts/models 中 paid=false
        super::super::registry_bridge::test_bind_quick_slot(
            &host2,
            ModelSlotKind::VoiceTts,
            ProviderProtocolFamily::LocalGateway,
            &tts_url,
            Some("sk-tts-quota-test"),
            "tts-1",
            SlotExtras {
                voice: Some("alloy".into()),
                speed: Some(1.0),
                ..Default::default()
            },
        );
        let settings_file = builtin2.host.runtime_root.path.join("settings.json");
        let mut vs = moss_voice::settings::load(&settings_file);
        vs.builtin_local.tts = false;
        moss_voice::settings::save(&settings_file, &vs).unwrap();

        let re2 = builtin2
            .local_save(&serde_json::json!({"debug_text_inject_enabled": true}))
            .unwrap();
        let port = re2["debug_inject"]["port"].as_u64().unwrap() as u16;
        let token = read_debug_token(temp.path());
        builtin2.start().unwrap();

        // 先预扣 98 次，剩余 2 次
        assert_eq!(builtin2.reserve_debug_quota(98).unwrap().remaining, 2);

        let base = format!("http://127.0.0.1:{port}");
        // 未带 accept_cost -> 403 cost_not_accepted，0 外发，剩余仍为 2
        let no_cost = client
            .post(format!("{base}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"model_id": "cloud", "text": "你好"}))
            .send()
            .unwrap();
        assert_eq!(no_cost.status(), 403);
        assert_eq!(
            no_cost.json::<Value>().unwrap()["error"],
            "cost_not_accepted"
        );
        assert_eq!(tts_hits.load(Ordering::SeqCst), 0);
        assert_eq!(builtin2.status()["debug_inject"]["quota"]["remaining"], 2);

        // 带 accept_cost: true -> 第 99、100 次成功，第 101 次 429 且假上游计数停在 2（0 次额外外发）
        for round in 1..=2 {
            let ok_res = client
                .post(format!("{base}/debug/v1/tts/synthesize"))
                .header("Authorization", format!("Bearer {token}"))
                .json(
                    &serde_json::json!({"model_id": "cloud", "text": "你好", "accept_cost": true}),
                )
                .send()
                .unwrap();
            assert_eq!(ok_res.status(), 200, "第 {round} 次云端合成应成功");
        }
        assert_eq!(tts_hits.load(Ordering::SeqCst), 2);
        assert_eq!(builtin2.status()["debug_inject"]["quota"]["remaining"], 0);

        let over = client
            .post(format!("{base}/debug/v1/tts/synthesize"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&serde_json::json!({"model_id": "cloud", "text": "超额", "accept_cost": true}))
            .send()
            .unwrap();
        assert_eq!(over.status(), 429);
        assert_eq!(over.json::<Value>().unwrap()["error"], "quota_exhausted");
        assert_eq!(
            tts_hits.load(Ordering::SeqCst),
            2,
            "满 100 次后绝不能再向上游发任何请求"
        );

        // 切到 EdgeTts：/debug/v1/tts/models 标为 paid=false
        super::super::registry_bridge::test_bind_quick_slot(
            &host2,
            ModelSlotKind::VoiceTts,
            ProviderProtocolFamily::EdgeTts,
            "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
            None,
            "edge-tts",
            SlotExtras::default(),
        );
        let models_res: Value = client
            .get(format!("{base}/debug/v1/tts/models"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .unwrap()
            .json()
            .unwrap();
        let edge_entry = models_res["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "cloud")
            .expect("Edge 应列出");
        assert_eq!(edge_entry["paid"], false, "Edge TTS 不得误标为付费");

        builtin2.shutdown();
    }
}
