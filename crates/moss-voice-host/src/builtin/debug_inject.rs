//! VA2 #4–#5 本机 AI 调试注入令牌管理与过程记录控制（位于第 4 层语音宿主 `moss-voice-host`）。
//!
//! 职责：
//! - 开关 `debug_text_inject_enabled` 开启时在 `<runtime>/debug/voice-debug.token`（权限 0600）生成 32 字节随机令牌，
//!   并在 `<runtime>/debug/voice-debug.json` 写入无密钥元数据（`host: "127.0.0.1"`、`port`、`issued_at`、`expires_at`）；
//! - 令牌在关闭开关或开启满 24 小时后立即作废并删除文件；
//! - 宿主独立持有唯一的 `127.0.0.1` 调试入口，与内置语音服务启停及官方/内置模式解耦，绝不断开已连接小智。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use moss_voice::CenterError;
use moss_voice_server::debug_api::{
    DEBUG_TOKEN_TTL_SECS, DEFAULT_DEBUG_PORT, ProcessTraceControl, ProcessTraceToggleResult,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::*;

pub const DEBUG_DIR_REL: &str = "debug";
pub const DEBUG_TOKEN_REL: &str = "debug/voice-debug.token";
pub const DEBUG_META_REL: &str = "debug/voice-debug.json";
pub const DEBUG_QUOTA_REL: &str = "debug/voice-debug-quota.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DebugMetaFile {
    host: String,
    port: Option<u16>,
    issued_at: u64,
    expires_at: u64,
    token_file: String,
}

#[derive(Debug, Clone, Default)]
pub(super) struct DebugInjectRuntime {
    pub(super) token: Option<String>,
    pub(super) generation: u64,
    pub(super) issued_at: u64,
    pub(super) expires_at: u64,
    pub(super) port: Option<u16>,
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
    let _ = fs::remove_file(runtime_dir.join(DEBUG_QUOTA_REL));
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

    pub(super) fn debug_quota_path(&self) -> PathBuf {
        self.host.runtime_root.path.join(DEBUG_QUOTA_REL)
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

    /// 供 `DebugApiGate` 在令牌满 24 小时过期时回调清理文件、关闭全部测试时间窗、停掉宿主监听器并刷新自环端口。
    fn make_on_expired_callback(
        &self,
        expected_token: String,
        expired_generation: u64,
    ) -> Arc<dyn Fn() + Send + Sync> {
        let weak = self.self_weak.clone();
        Arc::new(move || {
            let weak = weak.clone();
            let expected_token = expected_token.clone();
            // 异步派发到后台线程按规范锁序 `server -> debug_inject -> debug_listener` 清理，避免与持锁调用死锁
            let _ = std::thread::Builder::new()
                .name("moss-debug-expire-cleanup".into())
                .spawn(move || {
                    let Some(builtin) = weak.upgrade() else {
                        return;
                    };
                    builtin.revoke_debug_inject_after_expiry(
                        Some(expected_token.as_str()),
                        Some(expired_generation),
                        moss_voice_server::BenchWindowCloseReason::TokenExpired,
                        "调试令牌已失效",
                    );
                });
        })
    }

    /// 核对当前内存或磁盘上的调试令牌是否仍在 24 小时有效期内；过期则立即作废并清理。
    pub(super) fn sync_debug_inject_expiry(&self) -> Option<DebugInjectRuntime> {
        let now = unix_now_secs();
        let (expired_token, expired_gen) = {
            let mut guard = self
                .debug_inject
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(token) = guard.token.as_ref() {
                if guard.expires_at > now && !token.is_empty() {
                    return Some(guard.clone());
                }
                let expired = Some(token.clone());
                let gen_id = (guard.generation > 0).then_some(guard.generation);
                *guard = DebugInjectRuntime::default();
                (expired, gen_id)
            } else {
                // 内存中为空时，仅在 settings 开关仍开时尝试从磁盘恢复尚未过期的令牌（重启 MOSS 场景）
                if !self.settings().builtin_local.debug_text_inject_enabled {
                    return None;
                }
                let token = fs::read_to_string(self.debug_token_path())
                    .ok()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| s.len() >= 32);
                let meta = fs::read_to_string(self.debug_meta_path())
                    .ok()
                    .and_then(|s| serde_json::from_str::<DebugMetaFile>(&s).ok());
                if let (Some(token), Some(meta)) = (token, meta)
                    && meta.issued_at > 0
                    && meta.issued_at <= now
                    && meta.expires_at > now
                    && meta.expires_at.saturating_sub(meta.issued_at) <= DEBUG_TOKEN_TTL_SECS
                {
                    guard.token = Some(token);
                    guard.issued_at = meta.issued_at;
                    guard.expires_at = meta.expires_at;
                    guard.port = meta.port;
                    return Some(guard.clone());
                }
                (None, None)
            }
        };
        self.revoke_debug_inject_after_expiry(
            expired_token.as_deref(),
            expired_gen,
            moss_voice_server::BenchWindowCloseReason::TokenExpired,
            "调试令牌已失效",
        );
        None
    }

    /// 固定锁序 `server -> debug_inject -> debug_listener`：
    /// - 若已有新令牌并发重开，绝不关新入口或删新文件，但仍精准取消旧代已登记的在途任务（不动新代）；
    /// - 否则在锁内关门禁、广播取消、关时间窗、发停监听信号、删文件并回写设置，子进程回收与等待放到释放 `server` 锁之后。
    pub(super) fn revoke_debug_inject_after_expiry(
        &self,
        expected_expired_token: Option<&str>,
        expected_expired_gen: Option<u64>,
        close_reason: moss_voice_server::BenchWindowCloseReason,
        close_detail: &str,
    ) {
        let stopped_gen = {
            let server_guard = self.server.lock().ok();
            let mut slot = self
                .debug_inject
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let still_stale = match (slot.token.as_deref(), expected_expired_token) {
                (None, _) => true,
                (Some(cur), Some(exp)) => cur == exp,
                (Some(_), None) => false,
            };
            if !still_stale {
                // 已有新令牌：不能动新代任务、监听或磁盘文件，但仍须精准取消旧代已登记任务
                if let Some(old_gen) = expected_expired_gen {
                    self.broadcast_cancel_ai_tests_for_generation(old_gen);
                }
                return;
            }
            *slot = DebugInjectRuntime::default();
            self.clear_debug_camera_view_grant();
            self.debug_gate.disable();
            self.broadcast_cancel_active_ai_tests();
            if let Some(server) = server_guard.as_ref().and_then(|g| g.as_ref()) {
                server.close_debug_bench_windows(close_reason, close_detail);
            }
            let stopped_gen = self.signal_stop_host_debug_listener();
            remove_debug_files(&self.host.runtime_root.path);
            let _ = moss_voice::settings::update_voice(&self.settings_file(), |s| {
                s.builtin_local.debug_text_inject_enabled = false;
                Ok(())
            });
            self.sync_live_voice_ports_for(server_guard.as_ref().and_then(|g| g.as_ref()));
            stopped_gen
        };
        self.clear_debug_tts_bench_cached_worker();
        self.wait_for_host_debug_listener_exit(stopped_gen);
        self.sync_live_voice_ports_current();
    }

    /// 热切换 `debug_text_inject_enabled`：开启生成 0600 随机令牌并启动宿主持有的 `127.0.0.1` 调试入口；
    /// 关闭立即作废令牌、广播取消在途测试、关闭全部测试时间窗、删文件并在释放 `server` 锁后回收子进程与停监听。
    /// 整个过程不断开已连接小智，也绝不拿着 `server` 锁等模型加载结束。
    pub(super) fn set_debug_text_inject_enabled(&self, enabled: bool) -> Result<(), CenterError> {
        if !enabled {
            let (stopped_gen, write_err) = {
                let server_guard = self
                    .server
                    .lock()
                    .map_err(|_| internal("内置语音服务状态锁失败"))?;
                let mut slot = self
                    .debug_inject
                    .lock()
                    .map_err(|_| internal("本机调试状态锁失败"))?;
                self.clear_debug_camera_view_grant();
                self.debug_gate.disable();
                self.broadcast_cancel_active_ai_tests();
                if let Some(server) = server_guard.as_ref() {
                    server.close_debug_bench_windows(
                        moss_voice_server::BenchWindowCloseReason::DebugDisabled,
                        "调试开关已关闭",
                    );
                }
                let stopped_gen = self.signal_stop_host_debug_listener();
                *slot = DebugInjectRuntime::default();
                remove_debug_files(&self.host.runtime_root.path);
                let write_err = moss_voice::settings::update_voice(&self.settings_file(), |s| {
                    s.builtin_local.debug_text_inject_enabled = false;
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
        let mut slot = self
            .debug_inject
            .lock()
            .map_err(|_| internal("本机调试状态锁失败"))?;

        let issued_at = unix_now_secs();
        let expires_at = issued_at.saturating_add(DEBUG_TOKEN_TTL_SECS);
        let token = generate_random_token().map_err(internal)?;
        self.clear_debug_camera_view_grant();
        write_token_file_0600(&self.debug_dir(), &self.debug_token_path(), &token)
            .map_err(internal)?;
        if let Err(err) = self.reset_debug_quota_file(&token, issued_at, expires_at) {
            remove_debug_files(&self.host.runtime_root.path);
            return Err(internal(err));
        }

        let rollback_in_lock =
            |server_opt: Option<&VoiceServer>, slot: &mut DebugInjectRuntime| -> Option<u64> {
                self.clear_debug_camera_view_grant();
                self.debug_gate.disable();
                self.broadcast_cancel_active_ai_tests();
                if let Some(server) = server_opt {
                    server.close_debug_bench_windows(
                        moss_voice_server::BenchWindowCloseReason::DebugDisabled,
                        "调试开关开启回滚",
                    );
                }
                let stopped_gen = self.signal_stop_host_debug_listener();
                *slot = DebugInjectRuntime::default();
                remove_debug_files(&self.host.runtime_root.path);
                self.sync_live_voice_ports_for(server_opt);
                stopped_gen
            };

        let token_for_cb = token.clone();
        let new_gen = self.debug_gate.enable_with_on_expired(
            token.clone(),
            issued_at,
            expires_at,
            |gen_id| self.make_on_expired_callback(token_for_cb, gen_id),
        );
        // 重开开关时立即取消所有旧代已登记任务，确保旧代在途测试不再续跑
        self.broadcast_cancel_ai_tests_other_than(new_gen);
        if let Some(server) = server_guard.as_ref() {
            // 桌面主窗口重新开启调试开关视为用户重新授权：清除此前“立即结束测试”遗留的开窗拦截
            server.on_debug_enabled();
        }

        let preferred_port = if cfg!(test) { 0 } else { DEFAULT_DEBUG_PORT };
        let bound_port = match self.ensure_host_debug_listener(preferred_port, expires_at) {
            Ok(port) => port,
            Err(msg) => {
                let stopped_gen = rollback_in_lock(server_guard.as_ref(), &mut slot);
                drop(slot);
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
            expires_at,
            token_file: DEBUG_TOKEN_REL.into(),
        };
        if let Err(err) = write_meta_file(&self.debug_dir(), &self.debug_meta_path(), &meta) {
            let stopped_gen = rollback_in_lock(server_guard.as_ref(), &mut slot);
            drop(slot);
            drop(server_guard);
            self.clear_debug_tts_bench_cached_worker();
            self.wait_for_host_debug_listener_exit(stopped_gen);
            self.sync_live_voice_ports_current();
            return Err(internal(err));
        }
        slot.token = Some(token);
        slot.generation = new_gen;
        slot.issued_at = issued_at;
        slot.expires_at = expires_at;
        slot.port = Some(bound_port);
        if let Err(msg) = moss_voice::settings::update_voice(&self.settings_file(), |s| {
            s.builtin_local.debug_text_inject_enabled = true;
            Ok(())
        }) {
            let stopped_gen = rollback_in_lock(server_guard.as_ref(), &mut slot);
            drop(slot);
            drop(server_guard);
            self.clear_debug_tts_bench_cached_worker();
            self.wait_for_host_debug_listener_exit(stopped_gen);
            self.sync_live_voice_ports_current();
            return Err(CenterError::new("voice_settings_write_failed", 500, msg));
        }
        self.sync_live_voice_ports_for(server_guard.as_ref());
        Ok(())
    }

    /// 桌面宿主初始化（`init`）时，若调试开关仍处于 24 小时有效期内，自动恢复令牌并拉起宿主 `127.0.0.1` 调试入口
    /// （不依赖语音服务运行或内置/官方模式，且不重置配额）。
    pub(super) fn restore_debug_api_on_startup(&self) {
        let Some(active) = self.sync_debug_inject_expiry() else {
            return;
        };
        let Some(token) = active.token else {
            return;
        };
        let token_for_cb = token.clone();
        let restored_gen = self.debug_gate.enable_with_on_expired(
            token,
            active.issued_at,
            active.expires_at,
            |gen_id| self.make_on_expired_callback(token_for_cb, gen_id),
        );
        if let Ok(mut slot) = self.debug_inject.lock() {
            slot.generation = restored_gen;
        }
        let preferred_port = if cfg!(test) { 0 } else { DEFAULT_DEBUG_PORT };
        match self.ensure_host_debug_listener(preferred_port, active.expires_at) {
            Ok(port) => {
                if let Ok(mut slot) = self.debug_inject.lock() {
                    slot.port = Some(port);
                }
                let meta = DebugMetaFile {
                    host: "127.0.0.1".into(),
                    port: Some(port),
                    issued_at: active.issued_at,
                    expires_at: active.expires_at,
                    token_file: DEBUG_TOKEN_REL.into(),
                };
                let _ = write_meta_file(&self.debug_dir(), &self.debug_meta_path(), &meta);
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

    /// 桌面程序退出时：先在内存里关闭门禁（阻断一切在途请求登记或扣配额），再广播取消与停监听，
    /// 同时保留磁盘上未过期的令牌、元数据与配额文件供下次启动恢复。
    pub(super) fn stop_debug_api_listener_for_shutdown(&self) {
        self.clear_debug_camera_view_grant();
        self.debug_gate.disable();
        self.stop_host_debug_listener();
        self.sync_live_voice_ports_current();
    }

    /// 桌面端状态视图（绝不包含令牌原文，仅提供相对路径与端口/过期时间）。
    pub(super) fn debug_inject_status(&self) -> Value {
        let active = self.sync_debug_inject_expiry();
        let port = if active.is_some() {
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
        let enabled = active.is_some();
        let quota = active
            .as_ref()
            .and_then(|a| a.token.as_deref())
            .map(|token| self.read_debug_quota_snapshot_for_token(token));
        let camera_view_grant = self.debug_camera_view_grant_status();
        json!({
            "enabled": enabled,
            "active": enabled && port.is_some(),
            "host": "127.0.0.1",
            "port": port,
            "issued_at": active.as_ref().map(|a| a.issued_at),
            "expires_at": active.as_ref().map(|a| a.expires_at),
            "ttl_hours": DEBUG_TOKEN_TTL_SECS / 3600,
            "token_file_rel": DEBUG_TOKEN_REL,
            "meta_file_rel": DEBUG_META_REL,
            "quota": quota,
            "camera_view_grant": camera_view_grant,
            "bench_windows": bench_windows,
        })
    }

    /// 供桌面端 UI（VA5）走与本机脚本完全相同的模拟注入逻辑，要求调试开关开启且未过期。
    pub(super) fn inject_text_for_device(
        &self,
        device_id: &str,
        text: &str,
    ) -> Result<Value, CenterError> {
        if self.sync_debug_inject_expiry().is_none() {
            return Err(CenterError::new(
                "debug_inject_disabled",
                403,
                "请先在语音中心开启“允许本机 AI 调试注入”开关（开启后 24 小时有效）",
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

    /// 测试辅助：模拟 24 小时到期，验证自动作废逻辑。
    #[cfg(test)]
    pub(crate) fn expire_debug_inject_for_test(&self) {
        if let Ok(mut slot) = self.debug_inject.lock() {
            slot.expires_at = 1;
        }
        if let Ok(meta) = serde_json::to_string_pretty(&DebugMetaFile {
            host: "127.0.0.1".into(),
            port: None,
            issued_at: 1,
            expires_at: 1,
            token_file: DEBUG_TOKEN_REL.into(),
        }) {
            let _ = fs::write(self.debug_meta_path(), meta);
        }
    }
}
