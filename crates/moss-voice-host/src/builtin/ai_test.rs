//! 宿主持有的唯一本机 AI 测试与调试 HTTP 入口（`127.0.0.1:18009`，独立于内置语音服务启停与官方/内置模式）。
//!
//! 分层与安全门禁：
//! - 位于第 4 层宿主 `moss-voice-host`，随桌面程序生命周期存在；语音服务启停或处于官方小智模式时入口保持可用；
//! - 严格绑定 `127.0.0.1`，所有路由经同一 `DebugApiGate` 中间件校验回环来源、精确端口 `Host`、禁 `Origin`、
//!   24 小时有效常量时间 Bearer 令牌与并发上限；
//! - 语音专属路由（`/debug/v1/devices*`、`bench-window`、`turns`、`process-trace`、`tts/*`）由 `moss-voice-server`
//!   交出并动态挂载；语音未启动时返回 503 `voice_service_not_running` + `next_step`。

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

use axum::Router;
use moss_voice_server::debug_api::{
    VoiceHandleProvider, bind_loopback_listener, voice_routes, wrap_debug_router,
};

use super::*;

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
}
