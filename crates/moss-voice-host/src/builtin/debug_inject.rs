//! VA2 #4–#5 本机 AI 调试注入令牌管理与过程记录控制（位于第 4 层语音宿主 `moss-voice-host`）。
//!
//! 职责：
//! - 开关 `debug_text_inject_enabled` 开启时在 `<runtime>/debug/voice-debug.token`（权限 0600）生成 32 字节随机令牌，
//!   并在 `<runtime>/debug/voice-debug.json` 写入无密钥元数据（`host: "127.0.0.1"`、`port`、`issued_at`）；
//! - 令牌在关闭开关后立即作废并删除文件；
//! - 宿主独立持有唯一的 `127.0.0.1` 调试入口，与内置语音服务启停及官方/内置模式解耦，绝不断开已连接小智。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use moss_voice::CenterError;
use moss_voice_server::debug_api::{
    DEFAULT_DEBUG_PORT, ProcessTraceControl, ProcessTraceToggleResult,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::*;

pub const DEBUG_DIR_REL: &str = "debug";
pub const DEBUG_TOKEN_REL: &str = "debug/voice-debug.token";
pub const DEBUG_META_REL: &str = "debug/voice-debug.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DebugMetaFile {
    host: String,
    port: Option<u16>,
    issued_at: u64,
    // 只在升级时读取旧令牌的截止时间。
    #[serde(default, skip_serializing)]
    expires_at: Option<u64>,
    token_file: String,
}

/// 供 `moss-voice-server::debug_api` 开关过程记录归档的宿主实现。
pub(super) struct DesktopProcessTraceControl {
    pub(super) settings_file: PathBuf,
    pub(super) trace: Option<laser_runtime::ProcessTrace>,
}

impl ProcessTraceControl for DesktopProcessTraceControl {
    fn set_enabled(&self, enabled: bool) -> Result<ProcessTraceToggleResult, String> {
        let previous = laser_runtime::settings_store::update(&self.settings_file, |root| {
            // 未设置按开启处理（n213）
            let prev = laser_runtime::process_trace::enabled_from_settings(root);
            root.insert(
                laser_runtime::process_trace::SETTING_KEY.into(),
                Value::Bool(enabled),
            );
            Ok(prev)
        })?;
        let using_custom_dir = if let Some(trace) = self.trace.as_ref() {
            trace.invalidate();
            trace.directory_status().custom_dir.is_some()
        } else {
            false
        };
        Ok(ProcessTraceToggleResult {
            enabled,
            previous_enabled: previous,
            trace_dir_rel: laser_runtime::process_trace::TRACE_DIR.to_owned(),
            using_custom_dir,
        })
    }

    fn flush(&self) {
        if let Some(trace) = self.trace.as_ref() {
            trace.flush();
        }
    }
}

pub(super) fn unix_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn generate_random_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("生成调试令牌失败：{e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn is_link_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_type().is_symlink() || meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

pub(super) fn reject_symlink(path: &Path) -> Result<(), String> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && is_link_or_reparse(&meta)
    {
        return Err("拒绝访问符号链接路径".into());
    }
    Ok(())
}

pub(super) fn ensure_private_debug_dir(dir: &Path) -> Result<(), String> {
    reject_symlink(dir)?;
    if let Some(parent) = dir.parent() {
        reject_symlink(parent)?;
    }
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if is_link_or_reparse(&meta) {
                return Err("调试目录不能是符号链接".into());
            }
            if !meta.is_dir() {
                return Err("调试目录路径不是文件夹".into());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(dir).map_err(|err| format!("创建调试目录失败：{err}"))?;
        }
        Err(e) => return Err(format!("检查调试目录失败：{e}")),
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("设置调试目录权限 0700 失败：{e}"))?;
    }
    Ok(())
}

fn unique_debug_tmp(path: &Path) -> Result<PathBuf, String> {
    let mut rnd = [0u8; 8];
    getrandom::fill(&mut rnd).map_err(|e| format!("生成临时文件名失败：{e}"))?;
    let suffix = u64::from_le_bytes(rnd);
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("debug");
    Ok(path.with_file_name(format!(
        ".{file_name}.tmp.{}.{suffix:016x}",
        std::process::id()
    )))
}

fn write_debug_file_0600(
    dir: &Path,
    target_path: &Path,
    bytes: &[u8],
    label: &str,
) -> Result<(), String> {
    use std::io::Write;
    ensure_private_debug_dir(dir)?;
    reject_symlink(target_path)?;
    let tmp = unique_debug_tmp(target_path)?;
    let write_res: Result<(), String> = (|| {
        let mut opts = fs::OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&tmp)
            .map_err(|e| format!("创建{label}临时文件失败：{e}"))?;
        file.write_all(bytes)
            .map_err(|e| format!("写入{label}失败：{e}"))?;
        file.sync_all()
            .map_err(|e| format!("落盘{label}失败：{e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("设置{label}权限 0600 失败：{e}"))?;
        }
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, target_path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("替换{label}失败：{err}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(target_path, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("确认{label}权限 0600 失败：{e}"))?;
    }
    Ok(())
}

fn write_token_file_0600(dir: &Path, token_path: &Path, token: &str) -> Result<(), String> {
    write_debug_file_0600(dir, token_path, format!("{token}\n").as_bytes(), "调试令牌")
}

pub(super) fn write_debug_json_0600<T: Serialize>(
    dir: &Path,
    target_path: &Path,
    value: &T,
) -> Result<(), String> {
    let body =
        serde_json::to_string_pretty(value).map_err(|e| format!("序列化调试状态文件失败：{e}"))?;
    write_debug_file_0600(dir, target_path, body.as_bytes(), "调试状态文件")
}

fn write_meta_file(dir: &Path, meta_path: &Path, meta: &DebugMetaFile) -> Result<(), String> {
    write_debug_json_0600(dir, meta_path, meta)
}

fn remove_debug_files(runtime_dir: &Path) {
    let _ = fs::remove_file(runtime_dir.join(DEBUG_TOKEN_REL));
    let _ = fs::remove_file(runtime_dir.join(DEBUG_META_REL));
}

fn collect_live_voice_ports(
    server: Option<&VoiceServer>,
    debug_ports: impl IntoIterator<Item = u16>,
) -> Vec<u16> {
    let mut ports = Vec::new();
    if let Some(s) = server {
        for p in [
            Some(s.ws_port()),
            Some(s.http_port()),
            s.mqtt_ports().map(|m| m.port),
            s.mqtt_ports().map(|m| m.udp_port),
        ]
        .into_iter()
        .flatten()
        {
            if p > 0 && !ports.contains(&p) {
                ports.push(p);
            }
        }
    }
    for p in debug_ports {
        if p > 0 && !ports.contains(&p) {
            ports.push(p);
        }
    }
    ports
}

impl BuiltinVoice {
    pub(super) fn debug_dir(&self) -> PathBuf {
        self.host.runtime_root.path.join(DEBUG_DIR_REL)
    }

    pub(super) fn debug_token_path(&self) -> PathBuf {
        self.host.runtime_root.path.join(DEBUG_TOKEN_REL)
    }

    pub(super) fn debug_meta_path(&self) -> PathBuf {
        self.host.runtime_root.path.join(DEBUG_META_REL)
    }

    /// 同步当前运行中 `VoiceServer` 与宿主持有的调试入口全部实际监听端口到 `ApiService`，
    /// 供统一供应商账本自环端口 SSRF 拦截实时复核（docs/developer/safety/ai-providers.md §4.14 / I1）。
    /// 必须仅在持有 `self.server` 锁的前提下调用（未持锁时用 [`Self::sync_live_voice_ports_current`]），
    /// 保证「读取端口集合 + 写入 `api_service`」整体串行，防止旧监听退出用旧列表覆盖新端口。
    pub(super) fn sync_live_voice_ports_for(&self, server: Option<&VoiceServer>) {
        let debug_ports = self.all_live_host_debug_ports();
        let ports = collect_live_voice_ports(server, debug_ports);
        self.host.api_service.set_live_voice_ports(ports);
    }

    /// 获取 `self.server` 锁后按当前运行态原子重算并写入自环保护端口集合（供所有未持 `server` 锁的出口使用）。
    pub(super) fn sync_live_voice_ports_current(&self) {
        let server_guard = self
            .server
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.sync_live_voice_ports_for(server_guard.as_ref());
    }

    /// 供宿主调试监听器真正退出释放套接字时异步刷新自环拦截端口集合。
    /// 严格先拿 `server` 锁，再在锁内读取全部存活代次端口并写入 `api_service`，杜绝旧列表覆盖新端口。
    pub(super) fn make_on_listener_exit_callback(&self) -> Arc<dyn Fn() + Send + Sync> {
        let server_slot = self.server.clone();
        let listener_slot = self.debug_listener.clone();
        let live_ports_map = self.debug_listener_live_ports.clone();
        let api_service = self.host.api_service.clone();
        Arc::new(move || {
            let server_slot = server_slot.clone();
            let listener_slot = listener_slot.clone();
            let live_ports_map = live_ports_map.clone();
            let api_service = api_service.clone();
            let _ = std::thread::Builder::new()
                .name("moss-debug-port-sync".into())
                .spawn(move || {
                    let server_guard = server_slot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let mut debug_ports = Vec::new();
                    if let Ok(slot) = listener_slot.lock()
                        && let Some(handle) = slot.as_ref()
                        && !handle.is_stopped()
                    {
                        debug_ports.push(handle.port);
                    }
                    if let Ok(map) = live_ports_map.lock() {
                        for &p in map.values() {
                            if p > 0 && !debug_ports.contains(&p) {
                                debug_ports.push(p);
                            }
                        }
                    }
                    let ports = collect_live_voice_ports(server_guard.as_ref(), debug_ports);
                    api_service.set_live_voice_ports(ports);
                });
        })
    }

    pub(super) fn disable_debug_camera_view_in_memory(&self) {
        self.debug_camera_view_enabled
            .store(false, std::sync::atomic::Ordering::Release);
        self.debug_camera_view_epoch
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    pub(super) fn broadcast_cancel_active_camera_view_tests(&self) {
        if let Ok(list) = self.active_ai_test_cancels.lock() {
            for entry in list.iter() {
                if entry.camera_view_epoch.is_some() {
                    let _ = entry.tx.send(true);
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn register_active_ai_test_cancel_for(
        &self,
        auth: moss_voice_server::debug_api::DebugAuthGrant,
        tx: tokio::sync::watch::Sender<bool>,
    ) -> Result<super::ai_test::ActiveAiTestCancelGuard, super::ai_test::DebugApiReject> {
        let mut list = self
            .active_ai_test_cancels
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.verify_debug_auth_grant(auth)?;
        list.push(super::ai_test::ActiveAiTestCancelEntry {
            generation: auth.generation,
            camera_view_epoch: None,
            tx: tx.clone(),
        });
        Ok(super::ai_test::ActiveAiTestCancelGuard {
            builtin: self.self_weak.clone(),
            tx,
        })
    }

    /// 构造调试测试会话并在持有 `active_ai_test_cancels` 锁的前提下同步核对令牌代次与按需看照片开关。
    pub(super) fn begin_debug_test_session_for(
        self: &Arc<Self>,
        auth: moss_voice_server::debug_api::DebugAuthGrant,
        require_camera_view: bool,
        cancel_tx: tokio::sync::watch::Sender<bool>,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) -> Result<super::ai_test::DebugTestSession, super::ai_test::DebugApiReject> {
        self.verify_debug_auth_grant(auth)?;
        let busy_guard = self.try_acquire_ai_test_guard()?;
        self.check_no_active_laser_or_voice()?;
        let mut list = self
            .active_ai_test_cancels
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.verify_debug_auth_grant(auth)?;
        let camera_view_epoch = if require_camera_view {
            Some(self.active_debug_camera_view_epoch(Some(auth)).ok_or_else(|| {
                super::ai_test_senses::camera_view_disabled_reject(
                    "请求要求回传照片或送识图模型，但「允许 AI 测试看照片」开关未开启，已拒绝拍照",
                )
            })?)
        } else {
            None
        };
        list.push(super::ai_test::ActiveAiTestCancelEntry {
            generation: auth.generation,
            camera_view_epoch,
            tx: cancel_tx.clone(),
        });
        drop(list);
        Ok(super::ai_test::DebugTestSession {
            builtin: self.clone(),
            auth,
            camera_view_epoch,
            cancel_rx,
            _busy_guard: busy_guard,
            _active_cancel: super::ai_test::ActiveAiTestCancelGuard {
                builtin: self.self_weak.clone(),
                tx: cancel_tx,
            },
        })
    }

    pub(super) fn enable_debug_camera_view_in_memory(&self) {
        self.debug_camera_view_epoch
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.debug_camera_view_enabled
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// 处理 `local_save` 里的调试总开关与「允许 AI 测试看照片」开关热更新。
    /// 若补丁只含这两个键则返回 `Ok(Some(status))` 直接热生效；否则返回 `Ok(None)` 继续处理其余字段。
    pub(super) fn apply_debug_switch_patches(
        &self,
        patch: &Value,
    ) -> Result<Option<Value>, CenterError> {
        let invalid = |message: &str| CenterError::new("voice_settings_invalid", 400, message);
        let debug_inject_patch = match patch.get("debug_text_inject_enabled") {
            Some(v) => Some(
                v.as_bool()
                    .ok_or_else(|| invalid("本机 AI 调试注入开关取值不正确"))?,
            ),
            None => None,
        };
        let debug_camera_view_patch = match patch.get("debug_camera_view_enabled") {
            Some(v) => Some(
                v.as_bool()
                    .ok_or_else(|| invalid("允许 AI 测试看照片开关取值不正确"))?,
            ),
            None => None,
        };
        if debug_inject_patch == Some(false) && debug_camera_view_patch == Some(true) {
            return Err(CenterError::new(
                "debug_inject_disabled",
                403,
                "本机 AI 调试注入关闭时不能打开「允许 AI 测试看照片」",
            ));
        }
        if let Some(enabled) = debug_inject_patch {
            self.set_debug_text_inject_enabled(enabled)?;
        }
        if let Some(enabled) = debug_camera_view_patch {
            self.set_debug_camera_view_enabled(enabled)?;
        }
        if debug_inject_patch.is_some() || debug_camera_view_patch.is_some() {
            let only_debug_flags = patch.as_object().is_some_and(|obj| {
                obj.keys().all(|k| {
                    matches!(
                        k.as_str(),
                        "debug_text_inject_enabled" | "debug_camera_view_enabled"
                    )
                })
            });
            if only_debug_flags {
                let mut status = self.status();
                status["restarted"] = Value::Bool(false);
                status["hot_applied"] = Value::Bool(true);
                return Ok(Some(status));
            }
        }
        Ok(None)
    }

    /// 热切换「允许 AI 测试看照片」开关：依附于 `debug_text_inject_enabled`，
    /// 调试开关关着时禁止打开；关闭立即失效并取消在途看照片/识图测试，重启保持持久化状态。
    pub(super) fn set_debug_camera_view_enabled(&self, enabled: bool) -> Result<(), CenterError> {
        let _server_guard = self
            .server
            .lock()
            .map_err(|_| internal("内置语音服务状态锁失败"))?;
        if !enabled {
            self.disable_debug_camera_view_in_memory();
            self.broadcast_cancel_active_camera_view_tests();
            moss_voice::settings::update_voice(&self.settings_file(), |s| {
                s.builtin_local.debug_camera_view_enabled = false;
                Ok(())
            })
            .map_err(|msg| {
                CenterError::new(
                    "voice_settings_write_failed",
                    500,
                    format!(
                        "看照片已停用，但设置没保存，重启 MOSS 后会恢复打开，请再关一次：{msg}"
                    ),
                )
            })?;
            return Ok(());
        }
        if !self.debug_gate.is_enabled_valid()
            || !self.settings().builtin_local.debug_text_inject_enabled
        {
            return Err(CenterError::new(
                "debug_inject_disabled",
                403,
                "请先开启「允许本机 AI 调试注入」开关，再开启「允许 AI 测试看照片」",
            ));
        }
        if self
            .debug_camera_view_enabled
            .load(std::sync::atomic::Ordering::Acquire)
            && self.settings().builtin_local.debug_camera_view_enabled
        {
            return Ok(());
        }
        moss_voice::settings::update_voice(&self.settings_file(), |s| {
            s.builtin_local.debug_camera_view_enabled = true;
            Ok(())
        })
        .map_err(|msg| CenterError::new("voice_settings_write_failed", 500, msg))?;
        self.enable_debug_camera_view_in_memory();
        Ok(())
    }

    /// 热切换 `debug_text_inject_enabled`：开启生成 0600 随机令牌并启动宿主持有的 `127.0.0.1` 调试入口；
    /// 关闭立即作废令牌、联动关闭看照片开关、广播取消在途测试、关闭全部测试时间窗、删文件并在释放 `server` 锁后回收子进程与停监听。
    /// 整个过程不断开已连接小智，也绝不拿着 `server` 锁等模型加载结束。
    pub(super) fn set_debug_text_inject_enabled(&self, enabled: bool) -> Result<(), CenterError> {
        if !enabled {
            let (stopped_gen, write_err) = {
                let server_guard = self
                    .server
                    .lock()
                    .map_err(|_| internal("内置语音服务状态锁失败"))?;
                self.disable_debug_camera_view_in_memory();
                self.debug_gate.disable();
                self.broadcast_cancel_active_ai_tests();
                if let Some(server) = server_guard.as_ref() {
                    server.close_debug_bench_windows(
                        moss_voice_server::BenchWindowCloseReason::DebugDisabled,
                        "调试开关已关闭",
                    );
                }
                let stopped_gen = self.signal_stop_host_debug_listener();
                remove_debug_files(&self.host.runtime_root.path);
                let write_err = moss_voice::settings::update_voice(&self.settings_file(), |s| {
                    s.builtin_local.debug_text_inject_enabled = false;
                    s.builtin_local.debug_camera_view_enabled = false;
                    Ok(())
                })
                .err()
                .map(|msg| CenterError::new("voice_settings_write_failed", 500, msg));
                self.sync_live_voice_ports_for(server_guard.as_ref());
                (stopped_gen, write_err)
            };
            self.clear_debug_tts_bench_cached_worker();
            self.wait_for_host_debug_listener_exit(stopped_gen);
            self.sync_live_voice_ports_current();
            if let Some(err) = write_err {
                return Err(err);
            }
            return Ok(());
        }

        let server_guard = self
            .server
            .lock()
            .map_err(|_| internal("内置语音服务状态锁失败"))?;

        let issued_at = unix_now_secs();
        let token = generate_random_token().map_err(internal)?;
        let was_enabled = self.debug_gate.is_enabled_valid();
        if !was_enabled {
            self.disable_debug_camera_view_in_memory();
        } else {
            self.debug_camera_view_epoch
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        write_token_file_0600(&self.debug_dir(), &self.debug_token_path(), &token)
            .map_err(internal)?;

        let rollback_in_lock = |server_opt: Option<&VoiceServer>| -> Option<u64> {
            self.disable_debug_camera_view_in_memory();
            self.debug_gate.disable();
            self.broadcast_cancel_active_ai_tests();
            if let Some(server) = server_opt {
                server.close_debug_bench_windows(
                    moss_voice_server::BenchWindowCloseReason::DebugDisabled,
                    "调试开关开启回滚",
                );
            }
            let stopped_gen = self.signal_stop_host_debug_listener();
            remove_debug_files(&self.host.runtime_root.path);
            self.sync_live_voice_ports_for(server_opt);
            stopped_gen
        };

        let new_gen = self.debug_gate.enable(token, issued_at);
        // 重开开关时立即取消所有旧代已登记任务，确保旧代在途测试不再续跑
        self.broadcast_cancel_ai_tests_other_than(new_gen);
        if let Some(server) = server_guard.as_ref() {
            // 桌面主窗口重新开启调试开关视为用户重新授权：清除此前“立即结束测试”遗留的开窗拦截
            server.on_debug_enabled();
        }

        let preferred_port = if cfg!(test) { 0 } else { DEFAULT_DEBUG_PORT };
        let bound_port = match self.ensure_host_debug_listener(preferred_port) {
            Ok(port) => port,
            Err(msg) => {
                let stopped_gen = rollback_in_lock(server_guard.as_ref());
                drop(server_guard);
                self.clear_debug_tts_bench_cached_worker();
                self.wait_for_host_debug_listener_exit(stopped_gen);
                self.sync_live_voice_ports_current();
                return Err(CenterError::new("debug_api_start_failed", 500, msg));
            }
        };

        let meta = DebugMetaFile {
            host: "127.0.0.1".into(),
            port: Some(bound_port),
            issued_at,
            expires_at: None,
            token_file: DEBUG_TOKEN_REL.into(),
        };
        if let Err(err) = write_meta_file(&self.debug_dir(), &self.debug_meta_path(), &meta) {
            let stopped_gen = rollback_in_lock(server_guard.as_ref());
            drop(server_guard);
            self.clear_debug_tts_bench_cached_worker();
            self.wait_for_host_debug_listener_exit(stopped_gen);
            self.sync_live_voice_ports_current();
            return Err(internal(err));
        }
        if let Err(msg) = moss_voice::settings::update_voice(&self.settings_file(), |s| {
            s.builtin_local.debug_text_inject_enabled = true;
            if !was_enabled {
                s.builtin_local.debug_camera_view_enabled = false;
            }
            Ok(())
        }) {
            let stopped_gen = rollback_in_lock(server_guard.as_ref());
            drop(server_guard);
            self.clear_debug_tts_bench_cached_worker();
            self.wait_for_host_debug_listener_exit(stopped_gen);
            self.sync_live_voice_ports_current();
            return Err(CenterError::new("voice_settings_write_failed", 500, msg));
        }
        self.sync_live_voice_ports_for(server_guard.as_ref());
        Ok(())
    }

    /// 只有启动时才读取持久化授权。旧版已过期或不完整的凭据不能恢复。
    pub(super) fn restore_debug_api_on_startup(&self) {
        let local = self.settings().builtin_local;
        if !local.debug_text_inject_enabled {
            self.disable_debug_camera_view_in_memory();
            if local.debug_camera_view_enabled {
                let _ = moss_voice::settings::update_voice(&self.settings_file(), |s| {
                    s.builtin_local.debug_camera_view_enabled = false;
                    Ok(())
                });
            }
            return;
        }
        let now = unix_now_secs();
        let token = fs::read_to_string(self.debug_token_path())
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| s.len() >= 32);
        let meta = fs::read_to_string(self.debug_meta_path())
            .ok()
            .and_then(|s| serde_json::from_str::<DebugMetaFile>(&s).ok())
            .filter(|m| {
                m.issued_at > 0
                    && m.expires_at.is_none_or(|end| {
                        m.issued_at <= now && end > now && end - m.issued_at <= 86_400
                    })
            });
        let (Some(token), Some(mut meta)) = (token, meta) else {
            let _ = self.set_debug_text_inject_enabled(false);
            return;
        };
        self.debug_gate.enable(token, meta.issued_at);
        if local.debug_camera_view_enabled {
            self.enable_debug_camera_view_in_memory();
        } else {
            self.disable_debug_camera_view_in_memory();
        }
        let preferred_port = if cfg!(test) { 0 } else { DEFAULT_DEBUG_PORT };
        match self.ensure_host_debug_listener(preferred_port) {
            Ok(port) => {
                meta.port = Some(port);
                if let Err(error) =
                    write_meta_file(&self.debug_dir(), &self.debug_meta_path(), &meta)
                {
                    self.diagnostics.push_from(
                        moss_voice_server::DiagSource::Moss,
                        EventRecord::warn(
                            DiagCategory::Config,
                            format!("调试入口元数据更新失败：{error}"),
                        ),
                    );
                }
                self.sync_live_voice_ports_current();
            }
            Err(error) => {
                self.diagnostics.push_from(
                    moss_voice_server::DiagSource::Moss,
                    EventRecord::warn(
                        DiagCategory::Network,
                        format!("本机 AI 调试入口未能在启动时自动恢复：{error}"),
                    ),
                );
            }
        }
    }

    /// 桌面程序退出时：先在内存里关闭门禁与看照片开关（阻断一切在途请求登记），再广播取消与停监听，
    /// 同时保留磁盘上令牌、元数据与开关设置供下次启动恢复。
    pub(super) fn stop_debug_api_listener_for_shutdown(&self) {
        self.disable_debug_camera_view_in_memory();
        self.debug_gate.disable();
        self.stop_host_debug_listener();
        self.sync_live_voice_ports_current();
    }

    /// 桌面端状态视图（绝不包含令牌原文，仅提供相对路径与端口）。
    pub(super) fn debug_inject_status(&self) -> Value {
        let active = self.debug_gate.snapshot();
        let enabled = active.enabled;
        let port = if enabled {
            self.bound_host_debug_api_port()
        } else {
            None
        };
        let bench_windows = self
            .server
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(VoiceServer::bench_windows))
            .unwrap_or_default();
        let camera_view_enabled = self.is_debug_camera_view_enabled();
        json!({
            "enabled": enabled,
            "active": enabled && port.is_some(),
            "host": "127.0.0.1",
            "port": port,
            "issued_at": enabled.then_some(active.issued_at),
            "token_file_rel": DEBUG_TOKEN_REL,
            "meta_file_rel": DEBUG_META_REL,
            "camera_view_enabled": camera_view_enabled,
            "bench_windows": bench_windows,
        })
    }

    /// 供桌面端 UI（VA5）走与本机脚本完全相同的模拟注入逻辑，要求调试开关开启。
    pub(super) fn inject_text_for_device(
        &self,
        device_id: &str,
        text: &str,
    ) -> Result<Value, CenterError> {
        if !self.debug_gate.is_enabled_valid() {
            return Err(CenterError::new(
                "debug_inject_disabled",
                403,
                "请先在语音中心开启“允许本机 AI 调试注入”开关",
            ));
        }
        let server_guard = self
            .server
            .lock()
            .map_err(|_| internal("内置语音服务状态锁失败"))?;
        let server = server_guard
            .as_ref()
            .ok_or_else(|| CenterError::new("voice_builtin_stopped", 409, "内置语音服务未运行"))?;
        let ack = server
            .inject_text(device_id, text, true)
            .map_err(|err| CenterError::new(&err.code, err.http_status, err.message))?;
        serde_json::to_value(ack).map_err(|e| internal(format!("序列化注入结果失败：{e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin::init;

    #[test]
    fn startup_keeps_debug_switch_disabled_when_meta_missing_or_corrupted() {
        for case in ["missing", "corrupted_json", "zero_issued_at"] {
            let temp = tempfile::tempdir().unwrap();
            let start = || {
                let host =
                    laser_host::HostApplication::init_with_runtime_dir(Some(temp.path())).unwrap();
                init(Some(Arc::new(host))).0.unwrap()
            };

            {
                let builtin = start();
                builtin.set_debug_text_inject_enabled(true).unwrap();
                assert_eq!(builtin.status()["debug_inject"]["active"], true);
                builtin.shutdown();
            }

            let token_path = temp.path().join(DEBUG_TOKEN_REL);
            let meta_path = temp.path().join(DEBUG_META_REL);
            assert!(
                token_path.is_file(),
                "关闭进程后应保留磁盘令牌供正常重启恢复"
            );
            assert!(meta_path.is_file(), "关闭进程后应保留磁盘元数据");

            match case {
                "missing" => fs::remove_file(&meta_path).unwrap(),
                "corrupted_json" => fs::write(&meta_path, b"{not-valid-json").unwrap(),
                "zero_issued_at" => {
                    let bad = json!({
                        "host": "127.0.0.1",
                        "port": 18009,
                        "issued_at": 0,
                        "token_file": DEBUG_TOKEN_REL,
                    });
                    fs::write(&meta_path, serde_json::to_vec(&bad).unwrap()).unwrap();
                }
                _ => unreachable!(),
            }

            let restarted = start();
            let status = restarted.status();
            assert_eq!(
                status["debug_inject"]["enabled"], false,
                "元数据异常（{case}）重启后调试开关必须保持关闭"
            );
            assert_eq!(
                status["debug_inject"]["active"], false,
                "元数据异常（{case}）重启后调试监听不得启动"
            );
            assert!(
                restarted.bound_host_debug_api_port().is_none(),
                "元数据异常（{case}）重启后不得绑定调试端口"
            );
            assert!(
                !restarted.settings().builtin_local.debug_text_inject_enabled,
                "元数据异常（{case}）重启后 settings 中的开关状态应回写为关闭"
            );
            assert!(
                !token_path.exists() && !meta_path.exists(),
                "元数据异常（{case}）重启后应清理残留令牌与损坏元数据文件"
            );
            restarted.shutdown();
        }
    }
}
